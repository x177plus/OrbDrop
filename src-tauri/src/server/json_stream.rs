//! 大 JSON 请求体的流式解析。
//!
//! `axum::Json<T>` 会先把整个请求体 `Bytes` 缓冲进内存，再用 `serde_json` 从切片反序列化：
//! 64 MiB 的清单在解析峰值会同时占着原始字节与目标结构两份内存。这里把请求体流按有界
//! 通道送到 `spawn_blocking` 里的 `serde_json::Deserializer::from_reader`，边收边解析，
//! 不再保留整份原始 JSON。同时仍按 `limit` 做字节上限（`Content-Length` 预检 + 流上硬截断），
//! 保持 413/415/400 的语义与 `Json` 提取器一致。

use std::io;
use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::Request;
use axum::http::{header, HeaderMap, StatusCode};
use futures_util::StreamExt;
use parking_lot::Mutex;
use serde::de::DeserializeOwned;

/// 反序列化阶段提前触发的「清单上限」错误前缀。
///
/// `serde::de::Error::custom` 只能传字符串，而这类超限在原实现里是 handler 校验后返回 413；
/// 这里用前缀把 413 与普通 JSON 语法/类型错误（400）区分开。
pub(crate) const LIMIT_ERROR_PREFIX: &str = "ORBDROP_LIMIT:";

pub(crate) fn limit_error(reason: impl Into<String>) -> String {
    format!("{LIMIT_ERROR_PREFIX}{}", reason.into())
}

#[derive(Debug, Clone)]
enum ReadFailure {
    TooLarge,
    Body(String),
}

struct ChannelReader {
    rx: tokio::sync::mpsc::Receiver<Result<Bytes, ReadFailure>>,
    current: Bytes,
    pos: usize,
    failure: Arc<Mutex<Option<ReadFailure>>>,
}

impl ChannelReader {
    fn new(
        rx: tokio::sync::mpsc::Receiver<Result<Bytes, ReadFailure>>,
        failure: Arc<Mutex<Option<ReadFailure>>>,
    ) -> Self {
        Self {
            rx,
            current: Bytes::new(),
            pos: 0,
            failure,
        }
    }
}

impl io::Read for ChannelReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        loop {
            if self.pos < self.current.len() {
                let n = (self.current.len() - self.pos).min(out.len());
                out[..n].copy_from_slice(&self.current[self.pos..self.pos + n]);
                self.pos += n;
                return Ok(n);
            }
            match self.rx.blocking_recv() {
                Some(Ok(chunk)) => {
                    if chunk.is_empty() {
                        continue;
                    }
                    self.current = chunk;
                    self.pos = 0;
                }
                Some(Err(failure)) => {
                    *self.failure.lock() = Some(failure);
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "request body stream failed",
                    ));
                }
                None => return Ok(0),
            }
        }
    }
}

fn is_json_content_type(headers: &HeaderMap) -> bool {
    let Some(raw) = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    let mime = raw.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    mime == "application/json"
        || (mime.starts_with("application/") && mime.ends_with("+json"))
}

/// 从请求体流式解析一个 JSON 值（上限 `limit` 字节）。
///
/// 请求体读取失败、JSON 语法/类型错误 → 400；清单上限前缀 → 413；超过字节上限 → 413；
/// 缺少 `Content-Type: application/json` → 415。
pub(crate) async fn parse_json_body<T>(
    req: Request<Body>,
    limit: usize,
) -> Result<T, (StatusCode, String)>
where
    T: DeserializeOwned + Send + 'static,
{
    let headers = req.headers();
    if !is_json_content_type(headers) {
        return Err((
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Expected request with `Content-Type: application/json`".to_string(),
        ));
    }
    if let Some(len) = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
    {
        if len > limit as u64 {
            return Err((
                StatusCode::PAYLOAD_TOO_LARGE,
                format!("请求体过大：{len} 字节，上限 {limit} 字节"),
            ));
        }
    }

    // 有界通道：一边从请求体读 chunk，一边由阻塞线程里的 serde_json 消费；读得比解析快时
    // 通道满就反压，峰值内存只跟通道容量与目标结构有关，不再有整份原始 JSON 缓冲。
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, ReadFailure>>(8);
    let feed = tokio::spawn(async move {
        let mut stream = req.into_body().into_data_stream();
        let mut seen = 0usize;
        loop {
            tokio::select! {
                biased;
                _ = tx.closed() => return,
                item = stream.next() => match item {
                    None => return,
                    Some(Ok(chunk)) => {
                        seen = seen.saturating_add(chunk.len());
                        if seen > limit {
                            let _ = tx.send(Err(ReadFailure::TooLarge)).await;
                            return;
                        }
                        if tx.send(Ok(chunk)).await.is_err() {
                            return;
                        }
                    }
                    Some(Err(e)) => {
                        let _ = tx
                            .send(Err(ReadFailure::Body(format!("读取请求体失败: {e}"))))
                            .await;
                        return;
                    }
                },
            }
        }
    });

    let failure = Arc::new(Mutex::new(None::<ReadFailure>));
    let reader_failure = failure.clone();
    let parse = tokio::task::spawn_blocking(move || -> Result<T, serde_json::Error> {
        let mut reader = ChannelReader::new(rx, reader_failure);
        let mut de = serde_json::Deserializer::from_reader(&mut reader);
        let value = T::deserialize(&mut de)?;
        de.end()?;
        Ok(value)
    });

    let joined = parse.await;
    // 解析提前失败 / 成功后都收掉喂流任务，不能把一条悬挂的请求体读到天荒地老。
    feed.abort();
    let _ = feed.await;

    let parsed = match joined {
        Ok(result) => result,
        Err(e) => {
            return Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("JSON 解析任务失败: {e}"),
            ))
        }
    };
    match parsed {
        Ok(value) => Ok(value),
        Err(err) => {
            if let Some(failure) = failure.lock().take() {
                return match failure {
                    ReadFailure::TooLarge => Err((
                        StatusCode::PAYLOAD_TOO_LARGE,
                        format!("请求体过大：超过 {limit} 字节上限"),
                    )),
                    ReadFailure::Body(msg) => Err((StatusCode::BAD_REQUEST, msg)),
                };
            }
            let text = err.to_string();
            if let Some(at) = text.find(LIMIT_ERROR_PREFIX) {
                let raw = text[at + LIMIT_ERROR_PREFIX.len()..].trim();
                // serde_json 会在自定义错误后追加 ` at line L column C`；回给对端的原因里去掉。
                let reason = raw
                    .split(" at line ")
                    .next()
                    .unwrap_or(raw)
                    .trim()
                    .to_string();
                return Err((StatusCode::PAYLOAD_TOO_LARGE, reason));
            }
            Err((
                StatusCode::BAD_REQUEST,
                format!("Failed to deserialize the JSON body into the target type: {text}"),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Debug, serde::Serialize, Deserialize, PartialEq)]
    struct Demo {
        a: u32,
        text: String,
    }

    fn json_req(body: Body) -> Request {
        Request::builder()
            .method("POST")
            .uri("/")
            .header(header::CONTENT_TYPE, "application/json; charset=utf-8")
            .body(body)
            .unwrap()
    }

    #[tokio::test]
    async fn streams_a_chunked_json_body_without_buffering_the_whole_payload() {
        let text = "x".repeat(200_000);
        let json = serde_json::to_vec(&Demo {
            a: 7,
            text: text.clone(),
        })
        .unwrap();
        assert!(json.len() > 200_000);
        let chunks: Vec<Result<Bytes, std::io::Error>> = json
            .chunks(4096)
            .map(|c| Ok(Bytes::copy_from_slice(c)))
            .collect();
        let body = Body::from_stream(futures_util::stream::iter(chunks));
        let parsed: Demo = parse_json_body(json_req(body), 512 * 1024)
            .await
            .expect("分块流式 JSON 应能解析");
        assert_eq!(parsed.a, 7);
        assert_eq!(parsed.text, text);
    }

    #[tokio::test]
    async fn content_type_and_syntax_errors_keep_their_status_codes() {
        let no_ct = Request::builder()
            .method("POST")
            .uri("/")
            .body(Body::from(r#"{"a":1,"text":"x"}"#))
            .unwrap();
        let err = parse_json_body::<Demo>(no_ct, 1024).await.unwrap_err();
        assert_eq!(err.0, StatusCode::UNSUPPORTED_MEDIA_TYPE);

        let err = parse_json_body::<Demo>(
            json_req(Body::from(r#"{"a":1,"text":"x"} trailing"#)),
            1024,
        )
        .await
        .unwrap_err();
        assert_eq!(err.0, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn oversized_bodies_are_refused_by_length_or_stream_limit() {
        // Content-Length 预检：body 根本不被读取。
        let req = Request::builder()
            .method("POST")
            .uri("/")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::CONTENT_LENGTH, "999")
            .body(Body::empty())
            .unwrap();
        let err = parse_json_body::<Demo>(req, 100).await.unwrap_err();
        assert_eq!(err.0, StatusCode::PAYLOAD_TOO_LARGE);

        // 没有 Content-Length / 声称值不可信：由流上累计字节硬截断。
        let stalled_tail = futures_util::stream::iter(vec![
            Ok::<Bytes, std::io::Error>(Bytes::from_static(br#"{"a":1,"text":""#)),
            Ok(Bytes::from_static(b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")),
        ])
        .chain(futures_util::stream::pending());
        let req = Request::builder()
            .method("POST")
            .uri("/")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from_stream(stalled_tail))
            .unwrap();
        let err = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            parse_json_body::<Demo>(req, 20),
        )
        .await
        .expect("超过上限应立即返回，不能等 body 结束")
        .unwrap_err();
        assert_eq!(err.0, StatusCode::PAYLOAD_TOO_LARGE);
        assert!(err.1.contains("超过"), "{}", err.1);
    }

    #[tokio::test]
    async fn body_stream_error_is_a_bad_request() {
        let broken = futures_util::stream::once(async {
            Err::<Bytes, std::io::Error>(std::io::Error::other("boom"))
        });
        let req = Request::builder()
            .method("POST")
            .uri("/")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from_stream(broken))
            .unwrap();
        let err = parse_json_body::<Demo>(req, 1024).await.unwrap_err();
        assert_eq!(err.0, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn limit_marker_maps_to_413_and_is_stripped_from_the_message() {
        #[allow(dead_code)]
        #[derive(Debug, Deserialize)]
        struct Limited {
            #[serde(deserialize_with = "reject")]
            value: usize,
        }
        fn reject<'de, D>(d: D) -> Result<usize, D::Error>
        where
            D: serde::Deserializer<'de>,
        {
            use serde::de::Error as _;
            let _ = usize::deserialize(d)?;
            Err(D::Error::custom(limit_error("数量超过上限")))
        }

        let err = parse_json_body::<Limited>(
            json_req(Body::from(r#"{"value":1}"#)),
            1024,
        )
        .await
        .unwrap_err();
        assert_eq!(err.0, StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(err.1, "数量超过上限");
        assert!(!err.1.contains(LIMIT_ERROR_PREFIX));
    }
}
