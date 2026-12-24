//! 对端共享项的 HTTP 访问：元数据（`/tree`、`/stat`）与文件字节（`/file`）。
//!
//! 从 `drag.rs` 抽出来，因为拖放的两条路（暂存转存 / CFAPI 镜像）与目录树遍历三处都要用同一份。
//! 这里只做"问对端"这一件事，不认识任何本地落盘形态 —— 调用方决定字节往哪去。
//!
//! 到对端的一切都要过 TLS 并按钉住的指纹校验身份（`net::client_builder`），随手
//! `Client::new()` 会在自签证书上直接失败。

use std::sync::Arc;
use std::time::Duration;

use tracing::debug;

use crate::state::AppState;

/// 一个远端文件在服务端的坐标。
#[derive(Debug, Clone)]
pub struct PeerFile {
    /// `http://ip:port`
    pub base: String,
    pub token: String,
    pub share_id: String,
    /// 共享项内相对路径（`/` 分隔）
    pub path: String,
}

/// 对端一次 `/file` 要多少字节。资源管理器可能要一整块（比如 100MB），流允许"少给一点"，
/// 所以切成小块，内存不会被文件大小牵着走；提前转存与镜像水合都按这个粒度拉。
pub const READ_CHUNK: u64 = 4 * 1024 * 1024;

/// 对端元数据 JSON 的体积极限（`/tree` / `/stat` / `/shares`）。
///
/// 取 64 MiB：正常目录远小于它，但"一个几万项的目录"也不该因为这次上限而被拒；对端想回
/// 一个无限长的 JSON 时，`read_json_capped` 仍会在分配前拒掉。`/shares` 与 `/stat` 的
/// 正常回话只有几百字节。
pub const PEER_JSON_BODY_MAX: usize = 64 * 1024 * 1024;

/// 问**某一台对端**用的 HTTP 客户端（元数据与内容共用）。
///
/// 必须按目标设备建信任表（`net::DialPin`）：全局表按 IP 聚合指纹，同一地址上另一台
/// 已配对设备的证书也能通过校验，随后这枚 token 就发给了它。同一个 `(地址, 指纹)`
/// 在 `net` 那边有缓存，所以每个区间回调都调它也不会重新握手。
pub fn client_for(state: &AppState, peer_id: &str) -> Result<reqwest::Client, String> {
    let peer = state
        .get_peer(peer_id)
        .ok_or_else(|| "设备不在列表中".to_string())?;
    Ok(crate::net::dial_client_with_timeouts(
        peer.dial().0,
        &peer.dial_pin(),
        Duration::from_secs(5),
        Duration::from_secs(30),
    ))
}

/// 解析某个对端的基地址与 token（"能不能问它"这一步）。
///
/// 拖放与镜像两条路都要它；失败信息是给用户看的，所以要分得清"设备不在列表"与"未配对"。
pub fn coords(state: &Arc<AppState>, peer_id: &str) -> Result<(String, String), String> {
    let peer = state
        .get_peer(peer_id)
        .ok_or_else(|| "设备不在列表中".to_string())?;
    let token = crate::credential::get_peer_token(peer_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "未配对，无法读取对方的共享项".to_string())?;
    Ok((crate::net::peer_base(peer.dial().0, peer.dial().1), token))
}

/// 对端 `/tree` 回 400 = "这不是目录"（区别于"共享项不可见/不存在"的 404）。
///
/// 用它把"走目录走错了"识别出来，好退化成"拖这一个文件"而不是把用户卡住。
pub const NOT_A_DIRECTORY: &str = "对端说它不是目录";

/// 向对端要一段文件字节（`GET /file?offset=&len=`）。
///
/// 服务端按 `len` 截断，所以**拿回来的比要的少 = 已经到文件末尾**：按需流与提前转存
/// 都靠这条判结束，短读不是错误。
pub async fn fetch_file_range(
    client: &reqwest::Client,
    file: &PeerFile,
    offset: u64,
    want: u64,
) -> Result<Vec<u8>, String> {
    let url = format!("{}/file", file.base);
    let resp = client
        .get(&url)
        .query(&[
            ("share", file.share_id.as_str()),
            ("path", file.path.as_str()),
            ("offset", &offset.to_string()),
            ("len", &want.to_string()),
        ])
        .bearer_auth(&file.token)
        .send()
        .await
        .map_err(|e| {
            format!(
                "读取对端文件失败（share={} path={:?}）: {e}",
                file.share_id, file.path
            )
        })?;
    if !resp.status().is_success() {
        let status = resp.status();
        // 把 share/path 与**响应体**都带上：403 只有两种来源，体里分得清清楚楚 ——
        // "Path access denied" = 路径解析不了（对端旧版本拖着"共享项根是文件"那一档时，
        // path 是空串、对端 `share_root.join("")` 多一个结尾分隔符）；
        // "Path traversal denied" = 越界。光看状态码没法区分是谁的错。
        let body = crate::net::read_text_capped(resp, crate::net::CONTROL_BODY_MAX)
            .await
            .unwrap_or_default();
        return Err(format!(
            "读取对端文件失败: HTTP {status}（share={} path={:?}）: {}",
            file.share_id,
            file.path,
            body.trim()
        ));
    }
    // 服务端按 `len` 截断，但这条客户端不能信它：对端可以回任意长度。只读 `want` 字节，
    // 超出立刻失败（否则一次 4 MiB 请求能被回成几 GB，`bytes()` 直接吃内存）。
    let max = want.min(usize::MAX as u64) as usize;
    crate::net::read_body_capped(resp, max)
        .await
        .map_err(|e| format!("读取对端文件中断: {e}"))
}

/// 对端一条目录项。
#[derive(Debug, Clone)]
pub struct TreeEntry {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified: String,
}

/// 对端一项的元数据。
#[derive(Debug, Clone)]
pub struct Stat {
    pub is_dir: bool,
    pub size: u64,
    pub modified: String,
    /// 对端报的版本标识；老对端没有 `/stat` 时为 `None`。
    pub rev: Option<String>,
    pub mtime_ms: Option<i64>,
}

pub async fn fetch_tree(
    client: &reqwest::Client,
    base: &str,
    token: &str,
    share_id: &str,
    path: &str,
) -> Result<Vec<TreeEntry>, String> {
    let url = format!("{base}/tree");
    let resp = client
        .get(&url)
        .query(&[("share", share_id), ("path", path)])
        .bearer_auth(token)
        .send()
        .await
        .map_err(|e| format!("读取对端目录失败 ({url}): {e}"))?;
    if !resp.status().is_success() {
        if resp.status() == reqwest::StatusCode::BAD_REQUEST {
            return Err(format!("读取对端目录失败: {NOT_A_DIRECTORY}（{path}）"));
        }
        return Err(format!(
            "读取对端目录失败: HTTP {}（{path}）",
            resp.status()
        ));
    }
    let body: serde_json::Value =
        crate::net::read_json_capped(resp, PEER_JSON_BODY_MAX)
            .await
            .map_err(|e| format!("解析目录失败: {e}"))?;
    let entries = body
        .get("entries")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "对端目录响应异常".to_string())?;
    Ok(entries
        .iter()
        .map(|entry| TreeEntry {
            name: entry
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string(),
            is_dir: entry
                .get("isDir")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            size: entry.get("size").and_then(|v| v.as_u64()).unwrap_or(0),
            modified: entry
                .get("modified")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string(),
        })
        .collect())
}

pub async fn fetch_stat(
    client: &reqwest::Client,
    base: &str,
    token: &str,
    share_id: &str,
    path: &str,
) -> Result<Stat, String> {
    let url = format!("{base}/stat");
    let resp = client
        .get(&url)
        .query(&[("share", share_id), ("path", path)])
        .bearer_auth(token)
        .send()
        .await
        .map_err(|e| format!("读取对端文件信息失败 ({url}): {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("读取对端文件信息失败: HTTP {}", resp.status()));
    }
    let value: serde_json::Value =
        crate::net::read_json_capped(resp, PEER_JSON_BODY_MAX)
            .await
            .map_err(|e| format!("解析文件信息失败: {e}"))?;
    Ok(Stat {
        is_dir: value
            .get("isDir")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        size: value.get("size").and_then(|v| v.as_u64()).unwrap_or(0),
        modified: value
            .get("modified")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string(),
        rev: value
            .get("rev")
            .and_then(|v| v.as_str())
            .filter(|rev| !rev.is_empty())
            .map(str::to_string),
        mtime_ms: value.get("modifiedMs").and_then(|v| v.as_i64()),
    })
}

/// 一项的元数据（`/stat` 或列父目录得来的都归到这里）。
#[derive(Debug, Clone)]
pub struct EntryMeta {
    pub is_dir: bool,
    pub size: u64,
    pub mtime: Option<i64>,
    /// 毫秒级时间戳（新对端的 `/stat` 有；老对端退回秒级 `mtime`）。
    pub mtime_ms: Option<i64>,
    /// 条件写回用的版本标识（新对端才有）。
    pub rev: Option<String>,
}

/// 问对端"这一项是什么、多大、什么时候改的"。
///
/// 优先 `/stat`（对端是新版本时一次请求搞定）；对端是老版本（没有 `/stat`）就退回
/// **列父目录**再挑出那一条 —— `/tree` 哪个版本都有。两条都不行返回 `None`，
/// 调用方按"大小未知"处理。
pub async fn probe_entry(
    client: &reqwest::Client,
    base: &str,
    token: &str,
    share_id: &str,
    path: &str,
) -> Result<Option<EntryMeta>, String> {
    let stat_err = match fetch_stat(client, base, token, share_id, path).await {
        Ok(stat) => {
            return Ok(Some(EntryMeta {
                is_dir: stat.is_dir,
                size: stat.size,
                mtime: parse_rfc3339_secs(&stat.modified),
                mtime_ms: stat.mtime_ms,
                rev: stat.rev,
            }))
        }
        Err(e) => e,
    };
    let (parent, leaf) = match path.rsplit_once('/') {
        Some((parent, leaf)) => (parent, leaf),
        None => ("", path),
    };
    if leaf.is_empty() {
        // 共享项根：没有"父目录"可列。**404** = 对端是老版本（没有 `/stat`），只能按
        // 调用方的判断走，大小未知 —— 描述符里不写 FD_FILESIZE，内容照样读到流末尾为止。
        // 其余错误（连接断开/500/401）要如实上抛：单文件共享项的写回靠"根项 404"判断
        // 文件已被删除，不能把一次网络抖动误判成删除。
        if stat_err.contains("HTTP 404") {
            // 这是**调用方预期的分支**（老对端没有 `/stat`，或根项已不存在），不是错误；
            // 自动写回会按 `rev` 判断是否该停掉死循环。日志留 debug 并带坐标，
            // 否则一个陈旧镜像项会按轮询节拍刷 WARN。
            debug!(%stat_err, %share_id, %path, "对端根项不可 stat，按调用方判断（大小未知）");
            return Ok(None);
        }
        return Err(stat_err);
    }
    // 退回"列父目录再挑出那一条"（`/tree` 哪个版本都有）。挑不到就说明这一项压根不在，
    // 这时候必须报错 —— 比如越界路径（`../x`）：不能让拖拽"看着成功了"，到最后复制才失败。
    let entries = fetch_tree(client, base, token, share_id, parent)
        .await
        .map_err(|e| format!("{stat_err}；退回列父目录也失败：{e}"))?;
    match entries.iter().find(|e| e.name == leaf) {
        Some(entry) => {
            let mtime = parse_rfc3339_secs(&entry.modified);
            Ok(Some(EntryMeta {
                is_dir: entry.is_dir,
                size: entry.size,
                mtime,
                mtime_ms: mtime.map(|secs| secs.saturating_mul(1000)),
                rev: None,
            }))
        }
        None => Err(format!("对端没有这一项：{path}")),
    }
}

pub fn join_slash(base: &str, name: &str) -> String {
    if base.is_empty() {
        name.to_string()
    } else {
        format!("{base}/{name}")
    }
}

/// 问共享项设备要一项/一个目录的更新记录。
///
/// `mine` 由共享项设备按**这次请求的调用方**算好：对端看到的“本机”就是它自己写的那些。
pub async fn fetch_history(
    client: &reqwest::Client,
    base: &str,
    token: &str,
    share_id: &str,
    path: &str,
    is_dir: bool,
    limit: usize,
) -> Result<Vec<crate::share::history::HistoryView>, String> {
    let url = format!("{base}/history");
    let resp = client
        .get(&url)
        .query(&[
            ("share", share_id),
            ("path", path),
            ("dir", if is_dir { "1" } else { "0" }),
            ("limit", &limit.to_string()),
        ])
        .bearer_auth(token)
        .send()
        .await
        .map_err(|e| format!("读取对端更新记录失败: {e}"))?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body = crate::net::read_text_capped(resp, crate::net::CONTROL_BODY_MAX)
            .await
            .unwrap_or_default();
        return Err(format!(
            "读取对端更新记录失败: HTTP {status}{}",
            if body.trim().is_empty() {
                String::new()
            } else {
                format!("（{}）", body.trim())
            }
        ));
    }
    let value: serde_json::Value = crate::net::read_json_capped(resp, PEER_JSON_BODY_MAX)
        .await
        .map_err(|e| format!("解析更新记录失败: {e}"))?;
    let entries = value
        .get("entries")
        .cloned()
        .ok_or_else(|| "对端更新记录响应异常".to_string())?;
    serde_json::from_value(entries).map_err(|e| format!("更新记录格式异常: {e}"))
}

pub fn parse_rfc3339_secs(text: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|t| t.timestamp())
}

/// 一段路径名：剔掉本机不接受的字符与结尾的空格/点（对端可能是 macOS，名字里会有 `:`）。
/// 整体非法（空、`.`、`..`）返回 None。
pub fn plain_component(name: &str) -> Option<String> {
    if name.is_empty() {
        return None;
    }
    let cleaned: String = name
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let cleaned = cleaned.trim_end_matches([' ', '.']);
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        return None;
    }
    Some(cleaned.to_string())
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_component_cleans_and_rejects() {
        assert_eq!(plain_component("12:30.log"), Some("12_30.log".to_string()));
        assert_eq!(plain_component("尾 点. "), Some("尾 点".to_string()));
        assert_eq!(
            plain_component("a\\b"),
            Some("a_b".to_string()),
            "反斜杠是分隔符，不能当名字"
        );
        assert_eq!(plain_component(""), None);
        assert_eq!(plain_component("."), None);
        assert_eq!(plain_component(".."), None);
        assert_eq!(plain_component("   "), None);
    }

    #[test]
    fn rfc3339_round_trip_to_secs() {
        assert_eq!(
            parse_rfc3339_secs("2026-09-16T12:00:00+00:00"),
            Some(1_789_560_000)
        );
        assert_eq!(parse_rfc3339_secs(""), None);
    }

    #[test]
    fn join_slash_keeps_the_root_empty() {
        assert_eq!(join_slash("", "a.txt"), "a.txt");
        assert_eq!(join_slash("sub", "a.txt"), "sub/a.txt");
    }
}
