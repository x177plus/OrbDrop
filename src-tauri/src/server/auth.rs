use std::net::SocketAddr;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use parking_lot::Mutex;
use tracing::{debug, info};

use crate::config::{ShareAccess, ShareItem};
use crate::state::AppState;
use crate::ws::session::peer_id_from_token;

/// 谁在调用本机的 HTTP 接口。
///
/// 由 `auth_middleware` 解析并塞进 request extensions，供各 handler 取用
/// （`/shares` 过滤、`/tree` `/file` 鉴权都依赖它）。
#[derive(Debug, Clone)]
pub enum Caller {
    /// 本机 UI：回环地址过来的请求。本机走同一套 HTTP 协议浏览自己的共享项，
    /// 因此对本机永远全量可见。
    Local,
    /// 某个已配对对端，值是它的 device id。
    Peer(String),
}

impl Caller {
    /// 本机回环 UI。`/shares` 对本机保留失效项（本地列表要显示「路径不可用」），
    /// 对端只下发路径可达的项。
    pub fn is_local(&self) -> bool {
        matches!(self, Caller::Local)
    }

    /// 调用方对某个共享项的有效权限；`None` = 不可见 / 不可访问（与 404 同口径）。
    ///
    /// 对端要访问共享项必须同时满足：
    /// ① 该共享项开着广播；② 该对端**此刻**处于长连接；③ 该对端在共享范围内
    /// （`peer_access == None` 时所有长连接设备都在范围内，旧行为；否则只认列表里的设备）。
    /// 权限（写回 / 隐藏文件）跟着设备走，见 [`ShareItem::peer_access_for`]。
    ///
    /// 动态判定，而不是「开播那一刻的长连接设备快照」：对端建立/断开长连接、共享方改范围时，
    /// 可见范围立刻跟着变，不需要谁去回填历史共享项。
    pub fn access_to(&self, state: &AppState, share: &ShareItem) -> Option<ShareAccess> {
        match self {
            // 本机回环：对自己的共享项永远全量可见、写回不受策略限制；隐藏文件沿用共享项级设置。
            Caller::Local => Some(ShareAccess {
                allow_write_back: true,
                include_hidden: share.include_hidden,
            }),
            Caller::Peer(peer_id) => {
                if !share.broadcast_enabled || !state.ws.has_connection(peer_id) {
                    return None;
                }
                share.peer_access_for(peer_id)
            }
        }
    }

    /// 共享项可见性（F-22 / F-25）：`access_to` 的布尔形态。
    pub fn sees_share(&self, state: &AppState, share: &ShareItem) -> bool {
        self.access_to(state, share).is_some()
    }
}

/// Auth middleware: identify the caller and reject unauthenticated remote requests.
///
/// - Loopback → `Caller::Local`（本机 UI 的协议自验路径）。
/// - 其它来源必须带 `Bearer <token>`（或 WebDAV 的 `Basic x:<token>`），
///   且 token 必须能反解成某个已配对对端 → `Caller::Peer(id)`。
pub async fn auth_middleware(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    request: Request<Body>,
    next: Next,
) -> Response {
    // Loopback bypass: local UI fetches /shares /tree /file directly.
    //
    // **但要过 Origin 这道门**：回环 = "本机自己的界面"，而网页的请求也会从回环发出
    // （页面在 127.0.0.1 上、或浏览器按回环连本机端口）。带**外来** Origin 的回环请求一律
    // 不认 —— 否则任何网页都能无凭据读走 /shares、/tree、/file，甚至 PUT/DELETE /dav
    // 改写共享文件（详见 `server::is_trusted_origin`）。无 Origin 的（curl、本机进程、
    // 我们自己 Rust 侧的 loopback 调用、BC）照旧按本机 UI 处理。
    if addr.ip().is_loopback() {
        let foreign_origin = request
            .headers()
            .get(axum::http::header::ORIGIN)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|origin| !crate::server::is_trusted_origin(origin));
        if !foreign_origin {
            return next.run(with_caller(request, Caller::Local)).await;
        }
        debug!(
            origin = %request
                .headers()
                .get(axum::http::header::ORIGIN)
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default(),
            "回环请求带了外来 Origin：按远端处理（要凭据）"
        );
    }

    let cert_fp = request
        .extensions()
        .get::<crate::net::ClientCertFingerprint>()
        .and_then(|c| c.0.clone());
    let headers = request.headers();
    let auth_header = match headers.get("Authorization").and_then(|v| v.to_str().ok()) {
        Some(h) => h,
        None => {
            if state
                .blocked_peer_for_identity(None, cert_fp.as_deref())
                .is_some()
            {
                return offline();
            }
            return unauthorized("Missing Authorization header");
        }
    };

    let mut basic_user: Option<String> = None;
    let token: String = if let Some(t) = auth_header.strip_prefix("Bearer ") {
        t.to_string()
    } else if let Some(t) = auth_header.strip_prefix("Basic ") {
        // Basic auth fallback for WebDAV (BC uses Basic): `"<用户名>:<token>"` base64 编码。
        // 用户名不参与鉴权，只当作"发起方是谁"记录下来（见 `note_dav_caller`）。
        match base64_decode_basic(t) {
            Ok(decoded) => match split_basic(&decoded) {
                Some((user, token)) => {
                    basic_user = Some(user.to_string());
                    token.to_string()
                }
                None => return unauthorized("Invalid Basic auth format"),
            },
            Err(_) => return unauthorized("Invalid Basic auth encoding"),
        }
    } else {
        return unauthorized("Unsupported auth scheme");
    };

    // 拉黑设备从对端看来应当只是「本机离线」：旧 token 已不在凭据库，但仍留在
    // 黑名单的哈希里。必须在 401 之前认出来并回与隐身相同的 503，否则对端会把
    // 它当作「需配对」——那就暴露了拉黑。
    if let Some(peer_id) = state.blocked_peer_for_identity(Some(&token), cert_fp.as_deref()) {
        debug!(%peer_id, "已拉黑设备的请求按本机离线回 503");
        return offline();
    }
    // token → 对端 id：这一步既完成鉴权，也确定了「谁在看」。
    // 未配对（token 不在凭据库）一律 401——没有身份就没有可见范围可言。
    match peer_id_from_token(&state, &token) {
        Some(peer_id) => {
            if state.is_blocked(&peer_id) {
                debug!(%peer_id, "已拉黑设备的请求按本机离线回 503");
                return offline();
            }
            if let Some(user) = basic_user {
                note_dav_caller(&peer_id, &user);
            }
            next.run(with_caller(request, Caller::Peer(peer_id))).await
        }
        None => unauthorized("Invalid token"),
    }
}

/// 「谁经 DAV 面连进来了」要留在日志里（N-11 排障）：BC 那条路用的是本应用写进 profile 的
/// 账号（`bc::DAV_USER`），所以这一行就是"本应用替用户发起的连接"的凭据。
///
/// 每台设备在本进程只记一行：BC 浏览一个目录就会连发十几个 PROPFIND/GET，逐条记等于把
/// 日志刷爆，而"发起方是谁"这个事实只需要出现一次。
fn note_dav_caller(peer_id: &str, user: &str) {
    static SEEN: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let mut seen = SEEN.lock();
    if seen.iter().any(|id| id == peer_id) {
        return;
    }
    seen.push(peer_id.to_string());
    info!(%peer_id, user, "WebDAV 请求已认证：发起方用的是本应用写下的 BC profile");
}

/// 拉黑设备的入站请求统一伪装成「本机离线」，与 `presence_middleware` 隐身时同一响应。
pub(crate) fn offline() -> Response {
    (StatusCode::SERVICE_UNAVAILABLE, "Offline").into_response()
}

/// 从 Authorization 头取 Bearer / Basic 里的 token。给中间件在鉴权前识别
/// 「这是不是黑名单里的旧 token」用；空 token 返回 `None`。
pub(crate) fn request_auth_token(headers: &HeaderMap) -> Option<String> {
    let raw = headers
        .get("Authorization")
        .and_then(|v| v.to_str().ok())?;
    if let Some(t) = raw.strip_prefix("Bearer ") {
        return (!t.is_empty()).then(|| t.to_string());
    }
    if let Some(t) = raw.strip_prefix("Basic ") {
        let decoded = base64_decode_basic(t).ok()?;
        let (_, token) = split_basic(&decoded)?;
        return Some(token.to_string());
    }
    None
}

/// 401 必须带 `WWW-Authenticate: Basic`：Beyond Compare 的 WebDAV 客户端先发一次不带凭据的
/// 请求（实测先 HEAD/OPTIONS 裸探），收到挑战后才用 profile 里存的账号密码重试——
/// 只回 401 不带挑战头，BC 会直接判定连接失败。
fn unauthorized(msg: &str) -> Response {
    (
        StatusCode::UNAUTHORIZED,
        [(
            axum::http::header::WWW_AUTHENTICATE,
            "Basic realm=\"OrbDrop\"",
        )],
        msg.to_string(),
    )
        .into_response()
}

fn with_caller(mut request: Request<Body>, caller: Caller) -> Request<Body> {
    request.extensions_mut().insert(caller);
    request
}

fn base64_decode_basic(input: &str) -> Result<String, String> {
    use base64::Engine;
    let engine = base64::engine::general_purpose::STANDARD;
    let bytes = engine.decode(input).map_err(|e| e.to_string())?;
    String::from_utf8(bytes).map_err(|e| e.to_string())
}

/// 拆开已解码的 Basic 凭据：`<用户名>:<token>`。
///
/// token 取**第一个**冒号之后的部分：用户名是我们自己挑的（BC profile 里的 `OrbDrop`），
/// 万一它含冒号，`split(':').nth(1)` 会取到用户名里的第二段去当 token —— 那是错的。
/// 空 token 直接判格式错误，省得拿空串去查凭据库。
fn split_basic(decoded: &str) -> Option<(&str, &str)> {
    let (user, token) = decoded.split_once(':')?;
    (!token.is_empty()).then_some((user, token))
}

/// `Authorization: Bearer <token>` 里那枚 token（没有这个头 / 不是 Bearer / 非 UTF-8 → `None`）。
///
/// 公开面上那几条"自称是本机已配对设备就必须出示凭据"的路都要它：`/chat/*`、`/push/*`
/// 与 `/pair/hello`。原来这条小工具在 `routes_chat` 与 `routes_push` 各抄了一份。
pub(crate) fn bearer_token(headers: &HeaderMap) -> Option<String> {
    headers
        .get("Authorization")?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .map(|t| t.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic_credentials_split_on_the_first_colon() {
        assert_eq!(split_basic("x:tok"), Some(("x", "tok")));
        assert_eq!(
            split_basic("OrbDrop:deadbeef"),
            Some(("OrbDrop", "deadbeef"))
        );
        assert_eq!(split_basic("weird:user:tok"), Some(("weird", "user:tok")));
        assert_eq!(split_basic("no-colon"), None, "没有分隔符 = 格式错误");
        assert_eq!(split_basic("OrbDrop:"), None, "空 token 不该拿去查凭据库");
    }
}
