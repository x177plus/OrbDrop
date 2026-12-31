use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use axum::body::Body;
use axum::extract::{Extension, Path as UrlPath, Request, State};
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use futures_util::TryStreamExt;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt, SeekFrom};
use tokio_util::io::{ReaderStream, StreamReader};
use tracing::{debug, error, warn};

use crate::server::auth::Caller;
use crate::state::AppState;

/// LOCK 请求体很小（一份 `<D:lockinfo>` 几 KB），超过这个尺寸直接 413。
const LOCK_BODY_LIMIT: usize = 64 * 1024;
/// 没带 `Timeout` 或 `Timeout: Infinite` 时给的默认锁租期。
const DEFAULT_LOCK_SECS: u64 = 3600;
/// 单个锁允许的最长租期（服务端有权把 Infinite 收成有限时间）。
const MAX_LOCK_SECS: u64 = 7 * 24 * 3600;
/// 本进程同时存在的 WebDAV 锁上限（正常客户端同时只有个位数）。
const MAX_LOCKS: usize = 1024;

/// 路径归一：去掉空段与 `.`、统一 `/`（保留原始大小写，用于响应里的 lockroot href）。
fn normalize_rel(rel: &str) -> String {
    rel.split(['/', '\\'])
        .filter(|part| !part.is_empty() && *part != ".")
        .collect::<Vec<_>>()
        .join("/")
}

/// 比较用的路径键：Windows / macOS 的共享项文件系统不区分大小写。
fn rel_key(normalized: &str) -> String {
    if cfg!(any(windows, target_os = "macos")) {
        normalized.to_lowercase()
    } else {
        normalized.to_string()
    }
}

/// `lock_key` 是否覆盖 `target_key`：同路径，或无限深度锁的祖先目录。
fn lock_covers(lock_key: &str, depth_infinity: bool, target_key: &str) -> bool {
    if lock_key == target_key {
        return true;
    }
    if !depth_infinity {
        return false;
    }
    if lock_key.is_empty() {
        return true;
    }
    target_key.len() > lock_key.len()
        && target_key.starts_with(lock_key)
        && target_key.as_bytes().get(lock_key.len()) == Some(&b'/')
}

/// `path_key` 是否等于或位于 `base_key` 子树内。
fn path_under(path_key: &str, base_key: &str) -> bool {
    base_key.is_empty()
        || path_key == base_key
        || (path_key.len() > base_key.len()
            && path_key.starts_with(base_key)
            && path_key.as_bytes().get(base_key.len()) == Some(&b'/'))
}

/// 两把独占写锁的作用域是否重叠。
fn locks_overlap(a_key: &str, a_inf: bool, b_key: &str, b_inf: bool) -> bool {
    lock_covers(a_key, a_inf, b_key) || lock_covers(b_key, b_inf, a_key)
}

/// 一把 WebDAV class 2 写锁（RFC 4918 独占写锁）。
#[derive(Debug, Clone)]
pub struct DavLock {
    pub share_id: String,
    /// 归一后的相对路径（保留原始大小写），用于 lockroot href。
    pub path: String,
    /// 比较键（Windows/macOS 上小写化）。
    key: String,
    /// `Depth: infinity` 的目录锁覆盖整棵子树；文件锁永远是 `false`。
    pub depth_infinity: bool,
    pub is_collection: bool,
    pub token: String,
    pub owner: Option<String>,
    pub expires_at: Instant,
}

impl DavLock {
    pub fn remaining_secs(&self) -> u64 {
        let d = self.expires_at.saturating_duration_since(Instant::now());
        if d.is_zero() {
            0
        } else {
            // 向上取整：刚授予的 `Second-120` 不能因为过去了几微秒就回显成 119。
            d.as_secs() + u64::from(d.subsec_nanos() > 0)
        }
    }
}

/// 进程内 WebDAV 锁表。锁不落盘：服务重启后锁自然失效（符合 RFC 4918 的服务器重启语义）。
#[derive(Default)]
pub struct DavLockStore {
    inner: parking_lot::Mutex<Vec<DavLock>>,
}

impl DavLockStore {
    fn sweep_locked(list: &mut Vec<DavLock>, now: Instant) {
        list.retain(|lock| lock.expires_at > now);
    }

    /// 覆盖某个路径的全部活跃锁（供写操作校验 token 与 PROPFIND lockdiscovery 使用）。
    pub fn covering(&self, share_id: &str, rel: &str) -> Vec<DavLock> {
        let key = rel_key(&normalize_rel(rel));
        let now = Instant::now();
        let mut list = self.inner.lock();
        Self::sweep_locked(&mut list, now);
        list.iter()
            .filter(|lock| {
                lock.share_id == share_id && lock_covers(&lock.key, lock.depth_infinity, &key)
            })
            .cloned()
            .collect()
    }

    /// 某个写操作必须提交的全部锁 token：目标自身/祖先锁，以及（删除/覆盖目录时）子树内的锁。
    pub fn required_tokens(&self, share_id: &str, rel: &str, subtree: bool) -> Vec<String> {
        let key = rel_key(&normalize_rel(rel));
        let now = Instant::now();
        let mut list = self.inner.lock();
        Self::sweep_locked(&mut list, now);
        let mut out = Vec::new();
        for lock in list.iter() {
            if lock.share_id != share_id {
                continue;
            }
            if lock_covers(&lock.key, lock.depth_infinity, &key)
                || (subtree && path_under(&lock.key, &key))
            {
                out.push(lock.token.clone());
            }
        }
        out
    }

    fn acquire(
        &self,
        share_id: &str,
        rel: &str,
        depth_infinity: bool,
        is_collection: bool,
        owner: Option<String>,
        timeout_secs: u64,
    ) -> Result<DavLock, (StatusCode, String)> {
        let path = normalize_rel(rel);
        let key = rel_key(&path);
        let now = Instant::now();
        let mut list = self.inner.lock();
        Self::sweep_locked(&mut list, now);
        if list.len() >= MAX_LOCKS {
            return Err((
                StatusCode::INSUFFICIENT_STORAGE,
                "WebDAV 锁数量已达上限".to_string(),
            ));
        }
        if list.iter().any(|existing| {
            existing.share_id == share_id
                && locks_overlap(
                    &existing.key,
                    existing.depth_infinity,
                    &key,
                    depth_infinity,
                )
        }) {
            return Err((StatusCode::LOCKED, "资源已被其它 WebDAV 锁占用".into()));
        }
        let lock = DavLock {
            share_id: share_id.to_string(),
            path,
            key,
            depth_infinity,
            is_collection,
            token: format!("opaquelocktoken:{}", uuid::Uuid::new_v4()),
            owner,
            expires_at: now + Duration::from_secs(timeout_secs),
        };
        list.push(lock.clone());
        Ok(lock)
    }

    fn refresh(
        &self,
        share_id: &str,
        rel: &str,
        token: &str,
        timeout_secs: u64,
    ) -> Option<DavLock> {
        let key = rel_key(&normalize_rel(rel));
        let now = Instant::now();
        let mut list = self.inner.lock();
        Self::sweep_locked(&mut list, now);
        let lock = list.iter_mut().find(|lock| {
            lock.share_id == share_id
                && lock.key == key
                && lock.token.eq_ignore_ascii_case(token)
        })?;
        lock.expires_at = now + Duration::from_secs(timeout_secs);
        Some(lock.clone())
    }

    fn unlock(&self, share_id: &str, rel: &str, token: &str) -> bool {
        let key = rel_key(&normalize_rel(rel));
        let now = Instant::now();
        let mut list = self.inner.lock();
        Self::sweep_locked(&mut list, now);
        let before = list.len();
        list.retain(|lock| {
            !(lock.share_id == share_id
                && lock.key == key
                && lock.token.eq_ignore_ascii_case(token))
        });
        list.len() != before
    }

    /// LOCK 新建资源失败时回滚刚插入的锁。
    fn release_token(&self, share_id: &str, token: &str) -> bool {
        let mut list = self.inner.lock();
        let before = list.len();
        list.retain(|lock| !(lock.share_id == share_id && lock.token == token));
        list.len() != before
    }

    fn remove_subtree(&self, share_id: &str, rel: &str) {
        let key = rel_key(&normalize_rel(rel));
        let mut list = self.inner.lock();
        list.retain(|lock| !(lock.share_id == share_id && path_under(&lock.key, &key)));
    }

    fn move_locks(&self, share_id: &str, from_rel: &str, to_rel: &str) {
        let from_path = normalize_rel(from_rel);
        let to_path = normalize_rel(to_rel);
        let from_key = rel_key(&from_path);
        let to_key = rel_key(&to_path);
        if from_key == to_key {
            return;
        }
        let now = Instant::now();
        let mut list = self.inner.lock();
        Self::sweep_locked(&mut list, now);
        // 目标位置原有资源被覆盖：旧锁随旧资源消失；源锁跟着资源搬到新路径。
        list.retain(|lock| {
            !(lock.share_id == share_id && path_under(&lock.key, &to_key))
        });
        for lock in list.iter_mut() {
            if lock.share_id == share_id && path_under(&lock.key, &from_key) {
                let tail = if lock.key == from_key {
                    String::new()
                } else {
                    lock.key[from_key.len()..].to_string()
                };
                lock.key = format!("{to_key}{tail}");
                lock.path = format!("{to_path}{tail}");
            }
        }
    }
}

/// WebDAV 面（F-41 ~ F-43）：Beyond Compare 直连本机的共享项。
///
/// 路径命名空间 `/dav/<shareId>/<相对路径>`：用 **shareId** 而不是共享项名字——名字带空格/
/// 中文/重名，而且会和 `/shares`、`/tree` 这些 REST 路由抢前缀；id 是 UUID，天然 URL 安全。
///
/// 认证复用同一套中间件：`Authorization: Basic base64("x:<token>")`（BC 只支持 Basic，
/// 见 `auth.rs` 的挑战头），或回环地址（本机 UI / 本机的 BC）。
///
/// BC 5.2 实测行为（别改坏）：
/// - 先发一次**不带凭据**的 `HEAD/OPTIONS`，收到 `401 + WWW-Authenticate` 后才带 profile 里的凭据重试；
/// - `PROPFIND` 先 `Depth: 0`（路径**不带**尾斜杠，判断目标是文件还是目录），再 `Depth: 1`（列一层）；
/// - 目录的 `GET` 不能回 405（它会用 GET 探目录），所以这里回 200 + HTML 列表。
pub async fn dav_share_root(
    State(state): State<Arc<AppState>>,
    Extension(caller): Extension<Caller>,
    UrlPath(share_id): UrlPath<String>,
    req: Request<Body>,
) -> Response {
    dispatch(state, caller, share_id, String::new(), req).await
}

pub async fn dav_share_sub(
    State(state): State<Arc<AppState>>,
    Extension(caller): Extension<Caller>,
    UrlPath((share_id, path)): UrlPath<(String, String)>,
    req: Request<Body>,
) -> Response {
    dispatch(state, caller, share_id, path, req).await
}

async fn dispatch(
    state: Arc<AppState>,
    caller: Caller,
    share_id: String,
    rel_path: String,
    req: Request<Body>,
) -> Response {
    // 不可见与不存在都回 404：不向对端泄露「本机有这么个共享项」。
    let share = {
        let config = state.config.lock();
        config
            .shares
            .iter()
            .find(|s| s.id == share_id && caller.sees_share(&state, s))
            .cloned()
    };
    let Some(share) = share else {
        return (StatusCode::NOT_FOUND, "Share not found").into_response();
    };
    let Some(access) = caller.access_to(&state, &share) else {
        return (StatusCode::NOT_FOUND, "Share not found").into_response();
    };
    if !crate::server::safe_relative_share_path(&rel_path) {
        return (StatusCode::FORBIDDEN, "Path access denied").into_response();
    }
    if !crate::server::share_rel_path_visible(&rel_path, access.include_hidden) {
        return (StatusCode::NOT_FOUND, "Path not found").into_response();
    }
    // 只读权限：对端可以浏览/下载，但不能写入、删除、改名、复制或加写锁；
    // 本机回环（文件管理器/Beyond Compare 自己）的 `access.allow_write_back` 恒为 true。
    if !access.allow_write_back
        && matches!(
            req.method().as_str(),
            "PUT" | "DELETE" | "MKCOL" | "MOVE" | "COPY" | "LOCK" | "UNLOCK"
        )
    {
        return (StatusCode::FORBIDDEN, "共享项为只读，已关闭写回").into_response();
    }

    let target = match resolve_within(&share.path, &rel_path).await {
        Ok(t) => t,
        Err(status) => return (status, "Path access denied").into_response(),
    };

    let method = req.method().clone();
    let headers = req.headers().clone();
    // `.`/`./`/空串都指向共享项根；`resolve_within` 会把 `.` 直接跳过。只按字符串是否为空
    // 判断会漏掉 `.`，而 `DELETE /dav/<id>/.` 会在 `remove_dir_all` 里删掉整个共享根。
    let root_request = is_share_root_path(&rel_path);
    // 写/删/建目录前登记归属：watcher 300ms 内就会看到这些路径。
    if !root_request
        && matches!(method.as_str(), "PUT" | "DELETE" | "MKCOL")
    {
        attribute_peer(&state, &caller, &share_id, &rel_path);
    }
    let result = match method.as_str() {
        "OPTIONS" => Ok(options_response()),
        "PROPFIND" => {
            propfind_response(
                &share_id,
                &rel_path,
                &target,
                &headers,
                access.include_hidden,
                &state.dav_locks,
            )
            .await
        }
        "GET" | "HEAD" => {
            read_response(
                &target,
                &headers,
                method == Method::HEAD,
                access.include_hidden,
            )
            .await
        }
        "PUT" if root_request => Err((
            StatusCode::FORBIDDEN,
            "不能对共享项根执行该操作".to_string(),
        )),
        "PUT" => {
            if let Err(e) = ensure_write_lock(&state.dav_locks, &share_id, &rel_path, &headers, false) {
                Err(e)
            } else {
                write_response(&state, &caller, &share_id, &rel_path, &target, req).await
            }
        }
        // 共享项根是用户磁盘上的真实目录：删掉/移走/整树复制都会造成不可恢复的
        // 数据丢失。根级操作只能由本机界面（`remove_share` 等）发起，DAV 面一律拒绝。
        "DELETE" | "MOVE" | "COPY" if root_request => Err((
            StatusCode::FORBIDDEN,
            "不能对共享项根执行该操作".to_string(),
        )),
        "DELETE" => {
            if let Err(e) = ensure_write_lock(&state.dav_locks, &share_id, &rel_path, &headers, true) {
                Err(e)
            } else {
                let result =
                    delete_response(&state, &caller, &share_id, &rel_path, &target, &headers).await;
                if result.is_ok() {
                    state.dav_locks.remove_subtree(&share_id, &rel_path);
                }
                result
            }
        }
        "MKCOL" => {
            if let Err(e) = ensure_write_lock(&state.dav_locks, &share_id, &rel_path, &headers, false) {
                Err(e)
            } else {
                mkcol_response(&target, &headers).await
            }
        }
        "MOVE" => {
            move_response(
                &state,
                &caller,
                &share_id,
                &rel_path,
                &share.path,
                &target,
                &headers,
                false,
                access.include_hidden,
                &state.dav_locks,
            )
            .await
        }
        "COPY" => {
            move_response(
                &state,
                &caller,
                &share_id,
                &rel_path,
                &share.path,
                &target,
                &headers,
                true,
                access.include_hidden,
                &state.dav_locks,
            )
            .await
        }
        "LOCK" => {
            lock_handler(
                &state,
                &caller,
                &share_id,
                &rel_path,
                &target,
                &headers,
                req,
            )
            .await
        }
        "UNLOCK" => unlock_handler(&state, &share_id, &rel_path, &headers),
        "PROPPATCH" => Ok(propstat_response(
            &share_id,
            &rel_path,
            StatusCode::FORBIDDEN,
            "Property updates are not supported",
        )),
        other => {
            warn!(method = other, "WebDAV 收到不支持的方法");
            Ok((
                StatusCode::METHOD_NOT_ALLOWED,
                [(header::ALLOW, ALLOW_METHODS)],
                format!("{other} is not supported"),
            )
                .into_response())
        }
    };

    match result {
        Ok(resp) => resp,
        Err((status, msg)) => {
            debug!(?status, msg, "WebDAV 请求失败");
            (status, msg).into_response()
        }
    }
}

const ALLOW_METHODS: &str =
    "OPTIONS, GET, HEAD, PUT, DELETE, PROPFIND, PROPPATCH, MKCOL, MOVE, COPY, LOCK, UNLOCK";

/// 对端通过 WebDAV 写/删/移动时，在 watcher 看到之前登记归属。
pub(crate) fn attribute_peer(state: &AppState, caller: &Caller, share_id: &str, path: &str) {
    let Caller::Peer(peer_id) = caller else {
        return; // 本机回环 DAV 由 watcher 默认记成本机
    };
    let name = state
        .get_peer(peer_id)
        .map(|peer| peer.name)
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| peer_id.clone());
    state.history.attribute(
        share_id,
        path,
        peer_id,
        &name,
        "dav",
        crate::share::history::ATTRIBUTION_TTL,
    );
}

/// 写入/删除路径的操作者归属：对端 = 设备 id + 当前显示名，本机回环 = 本机设备。
/// 返回 `(actor_id, actor_name)`；回收站快照与更新记录共用这一套口径。
pub(crate) fn caller_actor(state: &AppState, caller: &Caller) -> (String, String) {
    match caller {
        Caller::Peer(peer_id) => {
            let name = state
                .get_peer(peer_id)
                .map(|peer| peer.name)
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| peer_id.clone());
            (peer_id.clone(), name)
        }
        Caller::Local => {
            let config = state.config.lock();
            (config.device_id.clone(), config.device_name.clone())
        }
    }
}

/// 快照失败统一转成 HTTP 错误；成功返回快照结果（调用方按 `moved` 决定后续动作）。
pub(crate) fn trash_snapshot(
    state: &AppState,
    caller: &Caller,
    share_id: &str,
    rel_path: &str,
    target: &Path,
    op: &str,
    peer_source: &str,
    allow_rename: bool,
) -> Result<crate::share::trash::SnapshotOutcome, (StatusCode, String)> {
    let (actor_id, actor_name) = caller_actor(state, caller);
    let source = if matches!(caller, Caller::Peer(_)) {
        peer_source
    } else {
        "local"
    };
    crate::share::trash::snapshot_for_share(
        state,
        share_id,
        rel_path,
        target,
        op,
        source,
        &actor_id,
        &actor_name,
        allow_rename,
    )
    .map_err(|e| {
        error!(share = %share_id, path = %rel_path, error = %e, "回收站快照失败，已阻断原操作");
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("回收站快照失败：{e}"),
        )
    })
}

// ---------------------------------------------------------------------------
// LOCK / UNLOCK（WebDAV class 2，RFC 4918 独占写锁）
// ---------------------------------------------------------------------------

/// 收集 `If` / `Lock-Token` 头里的 `opaquelocktoken:` 令牌（接受带/不带尖括号两种写法）。
fn collect_lock_tokens(raw: &str, out: &mut HashSet<String>) {
    const PREFIX: &str = "opaquelocktoken:";
    let lower = raw.to_ascii_lowercase();
    let mut from = 0usize;
    while let Some(rel) = lower[from..].find(PREFIX) {
        let start = from + rel;
        let tail = &lower[start..];
        let end = tail
            .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, ':' | '-' | '_' | '.')))
            .unwrap_or(tail.len());
        if end > PREFIX.len() {
            out.insert(tail[..end].to_string());
        }
        from = start + end.max(1);
    }
}

fn extract_lock_tokens(headers: &HeaderMap) -> HashSet<String> {
    let mut out = HashSet::new();
    for name in ["if", "lock-token"] {
        for value in headers.get_all(name) {
            if let Ok(raw) = value.to_str() {
                collect_lock_tokens(raw, &mut out);
            }
        }
    }
    out
}

fn ensure_write_lock(
    store: &DavLockStore,
    share_id: &str,
    rel: &str,
    headers: &HeaderMap,
    subtree: bool,
) -> Result<(), (StatusCode, String)> {
    let required = store.required_tokens(share_id, rel, subtree);
    if required.is_empty() {
        return Ok(());
    }
    let supplied = extract_lock_tokens(headers);
    if required.iter().all(|token| supplied.contains(token)) {
        Ok(())
    } else {
        Err((
            StatusCode::LOCKED,
            "资源被 WebDAV 锁保护，缺少有效的锁令牌".to_string(),
        ))
    }
}

fn parse_timeout_secs(headers: &HeaderMap) -> u64 {
    let Some(raw) = headers.get("timeout").and_then(|v| v.to_str().ok()) else {
        return DEFAULT_LOCK_SECS;
    };
    for part in raw.split(',') {
        let part = part.trim();
        if let Some(rest) = part
            .strip_prefix("Second-")
            .or_else(|| part.strip_prefix("second-"))
        {
            if let Ok(secs) = rest.trim().parse::<u64>() {
                return secs.clamp(1, MAX_LOCK_SECS);
            }
        }
    }
    // 没写、写坏了或写 Infinite：服务端有权收成一个有限租期。
    DEFAULT_LOCK_SECS
}

fn parse_lock_depth(headers: &HeaderMap) -> Result<bool, (StatusCode, String)> {
    match headers
        .get("depth")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
    {
        None => Ok(true), // RFC 4918：LOCK 省略 Depth 等价于 infinity
        Some("0") => Ok(false),
        Some(v) if v.eq_ignore_ascii_case("infinity") => Ok(true),
        Some(_) => Err((
            StatusCode::BAD_REQUEST,
            "LOCK 的 Depth 只支持 0 或 infinity".to_string(),
        )),
    }
}

/// 解析 `LOCK` 请求体。
///
/// 返回 `Ok(None)` = 空正文（刷新已有锁）；`Ok(Some(owner))` = 新建独占写锁。
fn parse_lockinfo(text: &str) -> Result<Option<Option<String>>, (StatusCode, String)> {
    use quick_xml::events::Event;

    if text.trim().is_empty() {
        return Ok(None);
    }
    let mut reader = quick_xml::Reader::from_str(text);
    reader.config_mut().trim_text(false);
    let mut saw_lockinfo = false;
    let mut exclusive = false;
    let mut write = false;
    let mut owner_depth = 0usize;
    let mut owner_text = String::new();
    loop {
        let event = reader.read_event().map_err(|e| {
            (
                StatusCode::BAD_REQUEST,
                format!("LOCK 请求体 XML 解析失败: {e}"),
            )
        })?;
        match event {
            Event::Start(e) => {
                let name = local_name(e.name().as_ref());
                match name.as_str() {
                    "lockinfo" => saw_lockinfo = true,
                    "exclusive" => exclusive = true,
                    "write" => write = true,
                    "owner" => owner_depth += 1,
                    _ => {}
                }
            }
            Event::Empty(e) => {
                let name = local_name(e.name().as_ref());
                match name.as_str() {
                    "exclusive" => exclusive = true,
                    "write" => write = true,
                    _ => {}
                }
            }
            Event::End(e) => {
                if local_name(e.name().as_ref()) == "owner" {
                    owner_depth = owner_depth.saturating_sub(1);
                }
            }
            Event::Text(e) if owner_depth > 0 => {
                if let Ok(text) = e.unescape() {
                    owner_text.push_str(&text);
                }
            }
            Event::CData(e) if owner_depth > 0 => {
                owner_text.push_str(&String::from_utf8_lossy(e.as_ref()));
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if !saw_lockinfo || !exclusive || !write {
        return Err((
            StatusCode::BAD_REQUEST,
            "只支持独占写锁（lockscope=exclusive, locktype=write）".to_string(),
        ));
    }
    let owner = owner_text.trim();
    let owner = if owner.is_empty() {
        None
    } else {
        Some(owner.chars().take(512).collect())
    };
    Ok(Some(owner))
}

fn local_name(raw: &[u8]) -> String {
    let name = String::from_utf8_lossy(raw);
    name.rsplit(':')
        .next()
        .unwrap_or(&name)
        .to_ascii_lowercase()
}

fn activelock_xml(lock: &DavLock) -> String {
    let mut out = String::from("<D:activelock>");
    out.push_str("<D:locktype><D:write/></D:locktype>");
    out.push_str("<D:lockscope><D:exclusive/></D:lockscope>");
    out.push_str(&format!(
        "<D:depth>{}</D:depth>",
        if lock.depth_infinity { "infinity" } else { "0" }
    ));
    if let Some(owner) = &lock.owner {
        out.push_str(&format!("<D:owner>{}</D:owner>", xml_escape(owner)));
    }
    out.push_str(&format!(
        "<D:timeout>Second-{}</D:timeout>",
        lock.remaining_secs().max(1)
    ));
    out.push_str(&format!(
        "<D:locktoken><D:href>{}</D:href></D:locktoken>",
        xml_escape(&lock.token)
    ));
    out.push_str(&format!(
        "<D:lockroot><D:href>{}</D:href></D:lockroot>",
        xml_escape(&href_of(&lock.share_id, &lock.path, lock.is_collection))
    ));
    out.push_str("</D:activelock>");
    out
}

fn lock_response(lock: &DavLock, status: StatusCode) -> Result<Response, (StatusCode, String)> {
    let body = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<D:prop xmlns:D=\"DAV:\"><D:lockdiscovery>{}</D:lockdiscovery></D:prop>",
        activelock_xml(lock)
    );
    let mut resp = Response::new(Body::from(body));
    *resp.status_mut() = status;
    let headers = resp.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        "application/xml; charset=\"utf-8\"".parse().unwrap(),
    );
    if let Ok(value) = format!("<{}>", lock.token).parse() {
        headers.insert("lock-token", value);
    }
    if let Ok(value) = format!("Second-{}", lock.remaining_secs().max(1)).parse() {
        headers.insert("timeout", value);
    }
    Ok(resp)
}

async fn lock_handler(
    state: &Arc<AppState>,
    caller: &Caller,
    share_id: &str,
    rel_path: &str,
    target: &Path,
    headers: &HeaderMap,
    req: Request<Body>,
) -> Result<Response, (StatusCode, String)> {
    let timeout_secs = parse_timeout_secs(headers);
    let body = axum::body::to_bytes(req.into_body(), LOCK_BODY_LIMIT)
        .await
        .map_err(|_| {
            (
                StatusCode::PAYLOAD_TOO_LARGE,
                "LOCK 请求体过大".to_string(),
            )
        })?;
    let text = std::str::from_utf8(&body).map_err(|_| {
        (
            StatusCode::BAD_REQUEST,
            "LOCK 请求体不是合法 UTF-8".to_string(),
        )
    })?;
    let Some(owner) = parse_lockinfo(text)? else {
        // 空正文 = 刷新已有锁：必须用 If 头带上那把锁的令牌。
        let tokens = extract_lock_tokens(headers);
        let refreshed = tokens
            .iter()
            .find_map(|token| state.dav_locks.refresh(share_id, rel_path, token, timeout_secs));
        let Some(lock) = refreshed else {
            return Err((
                StatusCode::PRECONDITION_FAILED,
                "刷新锁需要有效的 If 锁令牌，且必须发在锁根路径上".to_string(),
            ));
        };
        return lock_response(&lock, StatusCode::OK);
    };

    let depth_infinity = parse_lock_depth(headers)?;
    let meta = tokio::fs::symlink_metadata(target).await.ok();
    if let Some(meta) = &meta {
        if crate::unsendable::is_link(&meta.file_type()) {
            return Err((
                StatusCode::FORBIDDEN,
                "符号链接不作为 DAV 项暴露".to_string(),
            ));
        }
    }
    check_preconditions(headers, target).await?;
    let created = meta.is_none();
    let is_collection = meta.as_ref().is_some_and(|m| m.is_dir());
    let lock = state.dav_locks.acquire(
        share_id,
        rel_path,
        depth_infinity && is_collection,
        is_collection,
        owner,
        timeout_secs,
    )?;
    if created {
        let create_result: Result<(), (StatusCode, String)> = async {
            let _lease = acquire_lease(target)?;
            if let Some(parent) = target.parent() {
                if !tokio::fs::try_exists(parent).await.unwrap_or(false) {
                    tokio::fs::create_dir_all(parent).await.map_err(|e| {
                        (StatusCode::CONFLICT, format!("创建父目录失败: {e}"))
                    })?;
                }
            }
            tokio::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(target)
                .await
                .map_err(|e| {
                    (StatusCode::FORBIDDEN, format!("创建锁占位文件失败: {e}"))
                })?;
            Ok(())
        }
        .await;
        if let Err(e) = create_result {
            state.dav_locks.release_token(share_id, &lock.token);
            return Err(e);
        }
        attribute_peer(state, caller, share_id, rel_path);
    }
    lock_response(
        &lock,
        if created {
            StatusCode::CREATED
        } else {
            StatusCode::OK
        },
    )
}

fn unlock_handler(
    state: &Arc<AppState>,
    share_id: &str,
    rel_path: &str,
    headers: &HeaderMap,
) -> Result<Response, (StatusCode, String)> {
    let mut tokens = HashSet::new();
    for value in headers.get_all("lock-token") {
        if let Ok(raw) = value.to_str() {
            collect_lock_tokens(raw, &mut tokens);
        }
    }
    if tokens.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            "UNLOCK 缺少 Lock-Token 头".to_string(),
        ));
    }
    if tokens
        .iter()
        .any(|token| state.dav_locks.unlock(share_id, rel_path, token))
    {
        Ok(StatusCode::NO_CONTENT.into_response())
    } else {
        Err((
            StatusCode::CONFLICT,
            "锁令牌不匹配、已过期或不属于该路径".to_string(),
        ))
    }
}

/// `PUT` 的请求体上限（`Content-Length` 预检 + 流上硬截断都用它）。
///
/// 取 64MiB：与本仓现有"单个请求体"最大的那一档 `MANIFEST_BODY_LIMIT`（`server/mod.rs`，
/// `/push/invite` 等清单路由）同档。依据是不能按传输粒度来卡 —— 推送分块走的是
/// `transfer_block_mb`（默认几 MB）/ `BUNDLE_MAX_BYTES`（8MiB），而 BC 的"保存"是**整份
/// PUT 回来**（没有分块、没有续传），几十 MB 的日志/镜像保存一次是日常操作，卡在几 MB
/// 会把正常写回打死。64MiB 之上已超出"人在 BC 里点一次保存"的规模，正是这条要挡的
/// "写满共享方磁盘"。
const PUT_BODY_LIMIT: u64 = 64 << 20;

// ---------------------------------------------------------------------------
// 路径解析（共享项根目录内的相对路径 → 绝对路径，且不可逃逸）
// ---------------------------------------------------------------------------

/// 这条 URL 路径是不是共享项根本身：空串、`/`、`.`、`./` 这类归一后没有实际组件。
///
/// `..` 本身是非法的（`resolve_within` 会拒），不在这里归一；这里只把 `.` 与空段归掉。
/// 不能用 `trim_matches('/')` 代替，`.` 会原样留下。
fn is_share_root_path(rel: &str) -> bool {
    rel.split(['/', '\\'])
        .all(|part| part.is_empty() || part == ".")
}

/// 把 URL 里的相对路径解析到共享项根目录下。
///
/// 目标允许尚不存在（PUT / MKCOL）：此时逐级向上找最近的已存在祖先做 canonicalize 校验——
/// 直接 canonicalize 不存在的路径会失败，而只做字符串前缀比较挡不住 `link -> ..` 这类符号链接逃逸。
async fn resolve_within(root: &Path, rel: &str) -> Result<PathBuf, StatusCode> {
    let root_canon = tokio::fs::canonicalize(root).await.map_err(|e| {
        error!("共享项根目录无法解析 {root:?}: {e}");
        StatusCode::INTERNAL_SERVER_ERROR
    })?;

    let mut candidate = root_canon.clone();
    for part in rel.split(['/', '\\']) {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." || part.contains('\0') || (cfg!(windows) && part.contains(':')) {
            return Err(StatusCode::FORBIDDEN);
        }
        candidate.push(part);
        // 路径上任何一段是符号链接/junction 都拒绝（包括指向共享根内部的链接）：
        // 否则 COPY 会递归跟随链接，把根外文件带进来或无限回环。
        if let Ok(meta) = tokio::fs::symlink_metadata(&candidate).await {
            if crate::unsendable::is_link(&meta.file_type()) {
                return Err(StatusCode::FORBIDDEN);
            }
        }
    }

    let mut probe = candidate.as_path();
    let existing = loop {
        if tokio::fs::try_exists(probe).await.unwrap_or(false) {
            break probe;
        }
        match probe.parent() {
            Some(parent) => probe = parent,
            None => return Err(StatusCode::FORBIDDEN),
        }
    };
    let existing_canon = tokio::fs::canonicalize(existing).await.map_err(|e| {
        error!("路径无法解析 {existing:?}: {e}");
        StatusCode::FORBIDDEN
    })?;
    if !existing_canon.starts_with(&root_canon) {
        return Err(StatusCode::FORBIDDEN);
    }

    Ok(candidate)
}

// ---------------------------------------------------------------------------
// OPTIONS / PROPFIND
// ---------------------------------------------------------------------------

fn options_response() -> Response {
    (
        StatusCode::OK,
        [
            (header::HeaderName::from_static("dav"), "1,2"),
            (header::HeaderName::from_static("ms-author-via"), "DAV"),
            (header::ALLOW, ALLOW_METHODS),
            (header::CONTENT_LENGTH, "0"),
        ],
    )
        .into_response()
}

#[derive(Debug, PartialEq, Eq)]
enum Depth {
    Zero,
    One,
}

fn parse_depth(headers: &HeaderMap) -> Depth {
    match headers.get("depth").and_then(|v| v.to_str().ok()) {
        Some("0") => Depth::Zero,
        // infinity 按 1 处理：目录树是惰性展开的，逐层 PROPFIND 才是我们支持的语义。
        _ => Depth::One,
    }
}

fn etag_for(meta: &std::fs::Metadata) -> String {
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("\"{:x}-{:x}\"", meta.len(), mtime)
}

fn http_date(time: SystemTime) -> String {
    let dt: DateTime<Utc> = time.into();
    dt.format("%a, %d %b %Y %H:%M:%S GMT").to_string()
}

fn iso_date(time: SystemTime) -> String {
    let dt: DateTime<Utc> = time.into();
    dt.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// href：共享项根目录用 `/dav/<shareId>/`，子项逐段百分号编码（保留 `/`）。
fn href_of(share_id: &str, rel: &str, is_dir: bool) -> String {
    let mut href = String::from("/dav/");
    href.push_str(share_id);
    href.push('/');
    if !rel.is_empty() {
        href.push_str(&percent_encode_path(rel));
    }
    if is_dir && !href.ends_with('/') {
        href.push('/');
    }
    href
}

fn percent_encode_path(rel: &str) -> String {
    let mut out = String::new();
    for b in rel.replace('\\', "/").bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
    out
}

async fn response_element(
    share_id: &str,
    rel: &str,
    path: &Path,
    locks: &DavLockStore,
) -> Result<String, (StatusCode, String)> {
    let meta = tokio::fs::symlink_metadata(path)
        .await
        .map_err(|e| (StatusCode::NOT_FOUND, format!("读取元数据失败: {e}")))?;
    if crate::unsendable::is_link(&meta.file_type()) {
        return Err((StatusCode::NOT_FOUND, "符号链接不作为 DAV 项暴露".into()));
    }
    let name = path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| share_id.to_string());
    let mut props = format!("<D:displayname>{}</D:displayname>", xml_escape(&name));
    if meta.is_dir() {
        props.push_str("<D:resourcetype><D:collection/></D:resourcetype>");
        props.push_str("<D:getcontentlength>0</D:getcontentlength>");
    } else {
        props.push_str("<D:resourcetype/>");
        props.push_str(&format!(
            "<D:getcontentlength>{}</D:getcontentlength>",
            meta.len()
        ));
        props.push_str("<D:getcontenttype>application/octet-stream</D:getcontenttype>");
    }
    if let Ok(modified) = meta.modified() {
        props.push_str(&format!(
            "<D:getlastmodified>{}</D:getlastmodified>",
            http_date(modified)
        ));
        props.push_str(&format!(
            "<D:creationdate>{}</D:creationdate>",
            iso_date(modified)
        ));
    }
    props.push_str(&format!(
        "<D:getetag>{}</D:getetag>",
        xml_escape(&etag_for(&meta))
    ));
    props.push_str(
        "<D:supportedlock><D:lockentry><D:lockscope><D:exclusive/></D:lockscope><D:locktype><D:write/></D:locktype></D:lockentry></D:supportedlock>",
    );
    let active = locks.covering(share_id, rel);
    let active_xml: String = active.iter().map(activelock_xml).collect();
    props.push_str(&format!("<D:lockdiscovery>{active_xml}</D:lockdiscovery>"));

    Ok(format!(
        "<D:response><D:href>{}</D:href><D:propstat><D:prop>{}</D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>",
        xml_escape(&href_of(share_id, rel, meta.is_dir())),
        props
    ))
}

async fn propfind_response(
    share_id: &str,
    rel: &str,
    target: &Path,
    headers: &HeaderMap,
    include_hidden: bool,
    locks: &DavLockStore,
) -> Result<Response, (StatusCode, String)> {
    let meta = tokio::fs::symlink_metadata(target)
        .await
        .map_err(|e| (StatusCode::NOT_FOUND, format!("读取元数据失败: {e}")))?;
    if crate::unsendable::is_link(&meta.file_type()) {
        return Err((StatusCode::FORBIDDEN, "符号链接不作为 DAV 项暴露".into()));
    }

    let mut body = String::from(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<D:multistatus xmlns:D=\"DAV:\">",
    );
    body.push_str(&response_element(share_id, rel, target, locks).await?);

    if meta.is_dir() && parse_depth(headers) == Depth::One {
        let mut listed = 0usize;
        let mut entries = tokio::fs::read_dir(target)
            .await
            .map_err(|e| (StatusCode::FORBIDDEN, format!("无权访问: {e}")))?;
        while let Some(entry) = entries.next_entry().await.map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("读取目录失败: {e}"),
            )
        })? {
            let file_type = entry.file_type().await.map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("读取目录项失败: {e}"),
                )
            })?;
            if crate::unsendable::is_link(&file_type) {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if crate::server::is_internal_temp_component(&name)
                || (!include_hidden && crate::server::is_hidden_component(&name))
            {
                continue;
            }
            if listed >= crate::server::MAX_DIR_LIST_ENTRIES {
                return Err((
                    StatusCode::INSUFFICIENT_STORAGE,
                    format!(
                        "目录条目超过上限 {} 项，请进入子目录浏览",
                        crate::server::MAX_DIR_LIST_ENTRIES
                    ),
                ));
            }
            listed += 1;
            let child_rel = if rel.is_empty() {
                name
            } else {
                format!("{}/{name}", rel.trim_end_matches('/'))
            };
            match response_element(share_id, &child_rel, &entry.path(), locks).await {
                Ok(el) => body.push_str(&el),
                // 单个子项读不到元数据（并发删除、无权限）不该让整个 PROPFIND 失败。
                Err((_, msg)) => debug!(child = %child_rel, msg, "PROPFIND 跳过子项"),
            }
        }
    }

    body.push_str("</D:multistatus>");
    Ok((
        StatusCode::MULTI_STATUS,
        [(header::CONTENT_TYPE, "application/xml; charset=\"utf-8\"")],
        body,
    )
        .into_response())
}

/// PROPPATCH 一律拒（返回 403 的 multistatus）：共享项只做读写，不存自定义属性。
fn propstat_response(share_id: &str, rel: &str, code: StatusCode, reason: &str) -> Response {
    let body = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<D:multistatus xmlns:D=\"DAV:\"><D:response><D:href>{}</D:href><D:propstat><D:prop/><D:status>HTTP/1.1 {} {}</D:status></D:propstat></D:response></D:multistatus>",
        xml_escape(&href_of(share_id, rel, false)),
        code.as_u16(),
        reason
    );
    (
        StatusCode::MULTI_STATUS,
        [(header::CONTENT_TYPE, "application/xml; charset=\"utf-8\"")],
        body,
    )
        .into_response()
}

// ---------------------------------------------------------------------------
// GET / HEAD（含 Range）
// ---------------------------------------------------------------------------

async fn read_response(
    target: &Path,
    headers: &HeaderMap,
    head_only: bool,
    include_hidden: bool,
) -> Result<Response, (StatusCode, String)> {
    let meta = tokio::fs::symlink_metadata(target)
        .await
        .map_err(|_| (StatusCode::NOT_FOUND, "Not found".to_string()))?;
    if crate::unsendable::is_link(&meta.file_type()) {
        return Err((StatusCode::FORBIDDEN, "符号链接不作为 DAV 项暴露".to_string()));
    }

    if meta.is_dir() {
        let mut names: Vec<String> = Vec::new();
        let mut entries = tokio::fs::read_dir(target)
            .await
            .map_err(|e| (StatusCode::FORBIDDEN, format!("无权访问: {e}")))?;
        while let Some(entry) = entries.next_entry().await.map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("读取目录失败: {e}"),
            )
        })? {
            let file_type = entry.file_type().await.map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("读取目录项失败: {e}"),
                )
            })?;
            if crate::unsendable::is_link(&file_type) {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if crate::server::is_internal_temp_component(&name)
                || (!include_hidden && crate::server::is_hidden_component(&name))
            {
                continue;
            }
            if names.len() >= crate::server::MAX_DIR_LIST_ENTRIES {
                return Err((
                    StatusCode::INSUFFICIENT_STORAGE,
                    format!(
                        "目录条目超过上限 {} 项，请进入子目录浏览",
                        crate::server::MAX_DIR_LIST_ENTRIES
                    ),
                ));
            }
            names.push(name);
        }
        names.sort();
        let items: String = names
            .iter()
            .map(|n| {
                format!(
                    "<li><a href=\"{}\">{}</a></li>",
                    percent_encode_path(n),
                    xml_escape(n)
                )
            })
            .collect();
        let body = format!("<html><body><h1>Index</h1><ul>{items}</ul></body></html>");
        let len = body.len();
        let mut resp = if head_only {
            Response::new(Body::empty())
        } else {
            Response::new(Body::from(body))
        };
        *resp.status_mut() = StatusCode::OK;
        let h = resp.headers_mut();
        h.insert(
            header::CONTENT_TYPE,
            "text/html; charset=utf-8".parse().unwrap(),
        );
        h.insert(header::CONTENT_LENGTH, len.to_string().parse().unwrap());
        h.insert(
            header::HeaderName::from_static("dav"),
            "1,2".parse().unwrap(),
        );
        return Ok(resp);
    }

    let mut file = tokio::fs::File::open(target)
        .await
        .map_err(|e| (StatusCode::NOT_FOUND, format!("打开失败: {e}")))?;
    // 打开之后再取元数据：同一文件描述符保证 size/ETag/Range 与实际读到的字节一致，
    // 不会在 stat 与 open 之间被并发 PUT 的原子替换切成半截/错长度。
    let meta = file
        .metadata()
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("元数据读取失败: {e}")))?;
    if !meta.is_file() {
        return Err((StatusCode::NOT_FOUND, "Not found".to_string()));
    }
    let total = meta.len();
    let (start, end) = match parse_range(headers, total) {
        ByteRange::Full => (0, total.saturating_sub(1)),
        ByteRange::Partial(start, end) => (start, end),
        ByteRange::Unsatisfiable => {
            let mut resp = Response::new(Body::empty());
            *resp.status_mut() = StatusCode::RANGE_NOT_SATISFIABLE;
            let h = resp.headers_mut();
            h.insert(
                header::CONTENT_RANGE,
                format!("bytes */{total}").parse().unwrap(),
            );
            h.insert(header::CONTENT_LENGTH, "0".parse().unwrap());
            return Ok(resp);
        }
    };

    if start > 0 {
        file.seek(SeekFrom::Start(start))
            .await
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("定位失败: {e}")))?;
    }
    let len = end.saturating_sub(start) + 1;
    // 空文件那一档：`total == 0` 时 `parse_range` 给的是 `(0, 0)`（`last` 是 `saturating_sub(1)`），
    // 直接套 `end - start + 1` 会算出 **1** —— 响应头声明 1 字节、正文 0 字节。按 HTTP 规范读的
    // 客户端（curl、BC 保存一个被清空的文件、任意 DAV 客户端）会当场报"传输提前结束"。
    let len = if total == 0 { 0 } else { len };

    let body = if head_only {
        Body::empty()
    } else {
        Body::from_stream(ReaderStream::new(file.take(len)))
    };
    let mut resp = Response::new(body);
    let partial = start > 0 || end + 1 < total;
    *resp.status_mut() = if partial {
        StatusCode::PARTIAL_CONTENT
    } else {
        StatusCode::OK
    };
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        "application/octet-stream".parse().unwrap(),
    );
    h.insert(header::CONTENT_LENGTH, len.to_string().parse().unwrap());
    h.insert(header::ACCEPT_RANGES, "bytes".parse().unwrap());
    h.insert(header::ETAG, etag_for(&meta).parse().unwrap());
    if let Ok(modified) = meta.modified() {
        h.insert(header::LAST_MODIFIED, http_date(modified).parse().unwrap());
    }
    if partial {
        h.insert(
            header::CONTENT_RANGE,
            format!("bytes {start}-{end}/{total}").parse().unwrap(),
        );
    }
    Ok(resp)
}

/// 单段 Range 的解析结果。
#[derive(Debug, PartialEq, Eq)]
enum ByteRange {
    Full,
    Partial(u64, u64),
    /// 语法合法但落在文件范围外：按 HTTP 规范回 416 + `Content-Range: bytes */总长`。
    Unsatisfiable,
}

/// 单段 Range（`bytes=a-b` / `bytes=a-` / `bytes=-n`）。
///
/// 没有 Range 头或语法不合法时按整文件返回（HTTP 允许忽略非法 Range）；语法合法但
/// 字节范围落在文件外（含对空文件请求任意 Range）返回 [`ByteRange::Unsatisfiable`]。
fn parse_range(headers: &HeaderMap, total: u64) -> ByteRange {
    let last = total.saturating_sub(1);
    let Some(spec) = headers.get(header::RANGE).and_then(|v| v.to_str().ok()) else {
        return ByteRange::Full;
    };
    let Some(rest) = spec.trim().strip_prefix("bytes=") else {
        return ByteRange::Full;
    };
    // 只支持单段；多段按第一节处理（现代客户端很少用多段，行为与旧实现一致）。
    let first = rest.split(',').next().unwrap_or("").trim();
    let Some((a, b)) = first.split_once('-') else {
        return ByteRange::Full;
    };
    if a.is_empty() {
        return match b.parse::<u64>() {
            Ok(0) => ByteRange::Unsatisfiable,
            Ok(n) => {
                if total == 0 {
                    ByteRange::Unsatisfiable
                } else {
                    ByteRange::Partial(total.saturating_sub(n.min(total)), last)
                }
            }
            Err(_) => ByteRange::Full,
        };
    }
    let Ok(start) = a.parse::<u64>() else {
        return ByteRange::Full;
    };
    if total == 0 || start > last {
        return ByteRange::Unsatisfiable;
    }
    let end = match b.parse::<u64>() {
        Ok(e) => e.min(last),
        Err(_) => last,
    };
    if end < start {
        return ByteRange::Full;
    }
    ByteRange::Partial(start, end)
}

// ---------------------------------------------------------------------------
// PUT / MKCOL / DELETE / MOVE / COPY
// ---------------------------------------------------------------------------

/// 一个 PUT 落在哪：先写同目录的随机隐藏临时文件，写完再原子改名。
///
/// 必须**同目录**：跨卷 `rename` 会失败，而共享项目录与系统临时目录不保证在同一个卷上。
/// 名字不能复用用户可见的 `<目标名>.orbdrop-part`：那会撞到用户自己的同名文件，还会因为
/// 两个请求持不同 TargetLease 而互相截断。
fn part_path(target: &Path) -> PathBuf {
    target.with_file_name(format!(".orbdrop-put-{}.part", uuid::Uuid::new_v4()))
}

fn acquire_lease(
    path: &Path,
) -> Result<crate::transfer::target_lock::TargetLease, (StatusCode, String)> {
    crate::transfer::target_lock::TargetLease::try_acquire(path).ok_or((
        StatusCode::CONFLICT,
        "同一文件或目录正在被另一条写操作占用，稍后重试".into(),
    ))
}

fn etag_token_eq(a: &str, b: &str) -> bool {
    let strip = |s: &str| {
        let s = s.trim();
        let s = s.strip_prefix("W/").unwrap_or(s);
        s.trim_matches('"').to_string()
    };
    strip(a) == strip(b)
}

fn etag_list_matches(raw: &str, current: Option<&str>) -> bool {
    let Some(current) = current else {
        return false;
    };
    raw.split(',').map(str::trim).any(|part| {
        if part == "*" {
            true
        } else {
            etag_token_eq(part, current)
        }
    })
}

fn parse_http_date_secs(raw: &str) -> Option<i64> {
    let raw = raw.trim();
    chrono::DateTime::parse_from_rfc2822(raw)
        .or_else(|_| chrono::DateTime::parse_from_str(raw, "%a, %d %b %Y %H:%M:%S GMT"))
        .ok()
        .map(|dt| dt.timestamp())
}

/// 通用 WebDAV 条件写检查：`If-Match` / `If-None-Match` / `If-Unmodified-Since`。
async fn check_preconditions(
    headers: &HeaderMap,
    target: &Path,
) -> Result<(), (StatusCode, String)> {
    let meta = tokio::fs::symlink_metadata(target).await.ok();
    let current_etag = meta.as_ref().map(etag_for);

    if let Some(raw) = headers.get(header::IF_MATCH).and_then(|v| v.to_str().ok()) {
        if meta.is_none() || !etag_list_matches(raw, current_etag.as_deref()) {
            return Err((
                StatusCode::PRECONDITION_FAILED,
                "If-Match 条件不满足".into(),
            ));
        }
    }
    if let Some(raw) = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
    {
        if meta.is_some() && etag_list_matches(raw, current_etag.as_deref()) {
            return Err((
                StatusCode::PRECONDITION_FAILED,
                "If-None-Match 条件不满足".into(),
            ));
        }
    }
    if let Some(raw) = headers
        .get(header::IF_UNMODIFIED_SINCE)
        .and_then(|v| v.to_str().ok())
    {
        if let (Some(meta), Some(limit)) = (&meta, parse_http_date_secs(raw)) {
            if let Ok(modified) = meta.modified() {
                let modified = modified
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                if modified > limit {
                    return Err((
                        StatusCode::PRECONDITION_FAILED,
                        "If-Unmodified-Since 条件不满足".into(),
                    ));
                }
            }
        }
    }
    Ok(())
}

/// `PUT` 写回：**原子替换** + 有界。
///
/// 旧写法 `File::create(target)` 是就地把请求体写进最终路径：那会当场截断用户的原文件，
/// 写到一半断流（BC 取消保存、连接掉了、进程被杀）就**永久损坏原文件**，还在共享目录里
/// 留一个半截文件顶着真名。现在一律先写 `<name>.orbdrop-part`，**写成功才改名覆盖** ——
/// 目标路径上只有两种状态：原样不动，或是整份新内容。
async fn write_response(
    state: &Arc<AppState>,
    caller: &Caller,
    share_id: &str,
    rel_path: &str,
    target: &Path,
    req: Request<Body>,
) -> Result<Response, (StatusCode, String)> {
    // 同一目标/目录只允许一个写者：不只看目标路径，目录级移动/删除也与树内写入互斥。
    let _target_lease = acquire_lease(target)?;
    check_preconditions(req.headers(), target).await?;
    let target_meta = tokio::fs::symlink_metadata(target).await.ok();
    if let Some(meta) = &target_meta {
        if crate::unsendable::is_link(&meta.file_type()) {
            return Err((StatusCode::FORBIDDEN, "目标是符号链接".into()));
        }
        if meta.is_dir() {
            return Err((StatusCode::METHOD_NOT_ALLOWED, "目标是目录".into()));
        }
    }
    // 体积预检：`Content-Length` 摆在那儿就先拒，不必先读一遍再拒（BC 保存超大文件时立刻
    // 拿到明确原因，而不是等传完才 413）。放在建父目录之前 —— 被拒的请求不该在磁盘上留痕。
    if let Some(len) = req
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
    {
        if len > PUT_BODY_LIMIT {
            return Err((
                StatusCode::PAYLOAD_TOO_LARGE,
                format!("请求体过大: {len} 字节，上限 {PUT_BODY_LIMIT} 字节"),
            ));
        }
    }
    // 新建：父目录不存在就建（F-42「新建」要能直接落盘，不能要求调用方先 MKCOL）。
    if let Some(parent) = target.parent() {
        if !tokio::fs::try_exists(parent).await.unwrap_or(false) {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| (StatusCode::CONFLICT, format!("创建父目录失败: {e}")))?;
        }
    }
    let existed = target_meta.is_some();

    let stream = req
        .into_body()
        .into_data_stream()
        .map_err(|e| std::io::Error::other(e.to_string()));
    let reader = StreamReader::new(stream);
    let part = part_path(target);
    // 建不出临时文件 = 这一层目录不可写：与旧写法（`File::create(target)` 失败）同码同文案。
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&part)
        .await
        .map_err(|e| (StatusCode::FORBIDDEN, format!("写入失败: {e}")))?;
    // 兜底：`Content-Length` 是调用方自己写的，可缺失也可撒谎（这条路由直接吃 body 流，
    // 绕过 axum 提取器那一档上限），真正卡住体积的是这里的 `take`。读 `PUT_BODY_LIMIT + 1`
    // 而不是正好 `PUT_BODY_LIMIT`：正好截断会把"刚好多一点"的写回**当成成功**，用户拿到
    // 一个被砍掉尾巴的文件 —— 那比直接拒掉更坏。
    let written = match tokio::io::copy(&mut reader.take(PUT_BODY_LIMIT + 1), &mut file).await {
        Ok(n) => n,
        Err(e) => {
            drop(file);
            let _ = tokio::fs::remove_file(&part).await;
            return Err((StatusCode::INTERNAL_SERVER_ERROR, format!("写入失败: {e}")));
        }
    };
    if written > PUT_BODY_LIMIT {
        drop(file);
        let _ = tokio::fs::remove_file(&part).await;
        return Err((
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("请求体过大: 超过 {PUT_BODY_LIMIT} 字节"),
        ));
    }
    if let Err(e) = file.flush().await {
        drop(file);
        let _ = tokio::fs::remove_file(&part).await;
        return Err((StatusCode::INTERNAL_SERVER_ERROR, format!("刷盘失败: {e}")));
    }
    if let Err(e) = file.sync_all().await {
        drop(file);
        let _ = tokio::fs::remove_file(&part).await;
        return Err((StatusCode::INTERNAL_SERVER_ERROR, format!("刷盘失败: {e}")));
    }
    // Windows 上打开着的文件删不掉（改名也会被占用打扰），先放句柄再改名/清残骸。
    drop(file);
    // 覆盖已有文件前先留快照（此时上传体已经完整落盘到 .part，只差最后一步覆盖）。
    let mut trash_moved: Option<String> = None;
    if existed {
        if let crate::share::trash::SnapshotOutcome::Taken { entry_id, moved } =
            trash_snapshot(state, caller, share_id, rel_path, target, "overwrite", "dav", true)?
        {
            if moved {
                trash_moved = Some(entry_id);
            }
        }
    }
    if let Err(e) = tokio::fs::rename(&part, target).await {
        let _ = tokio::fs::remove_file(&part).await;
        if let Some(entry_id) = &trash_moved {
            state.trash.rollback(entry_id, target);
        }
        return Err((StatusCode::FORBIDDEN, format!("落盘失败: {e}")));
    }

    Ok(if existed {
        debug!(bytes = written, path = ?target, "WebDAV 覆盖写回");
        StatusCode::NO_CONTENT.into_response()
    } else {
        debug!(bytes = written, path = ?target, "WebDAV 新建写回");
        StatusCode::CREATED.into_response()
    })
}

async fn mkcol_response(
    target: &Path,
    headers: &HeaderMap,
) -> Result<Response, (StatusCode, String)> {
    let _lease = acquire_lease(target)?;
    check_preconditions(headers, target).await?;
    if tokio::fs::symlink_metadata(target).await.is_ok() {
        return Err((StatusCode::METHOD_NOT_ALLOWED, "已存在".into()));
    }
    tokio::fs::create_dir(target)
        .await
        .map_err(|e| (StatusCode::CONFLICT, format!("建目录失败: {e}")))?;
    Ok(StatusCode::CREATED.into_response())
}

async fn delete_response(
    state: &Arc<AppState>,
    caller: &Caller,
    share_id: &str,
    rel_path: &str,
    target: &Path,
    headers: &HeaderMap,
) -> Result<Response, (StatusCode, String)> {
    let _lease = acquire_lease(target)?;
    check_preconditions(headers, target).await?;
    let meta = tokio::fs::symlink_metadata(target)
        .await
        .map_err(|_| (StatusCode::NOT_FOUND, "Not found".to_string()))?;
    if crate::unsendable::is_link(&meta.file_type()) {
        return Err((StatusCode::FORBIDDEN, "不能通过 DAV 删除符号链接".into()));
    }
    // 破坏性删除前先留快照；回收站 I/O 异常会阻断这次删除。
    match trash_snapshot(state, caller, share_id, rel_path, target, "delete", "dav", true)? {
        crate::share::trash::SnapshotOutcome::Taken { moved: true, .. } => {
            return Ok(StatusCode::NO_CONTENT.into_response());
        }
        _ => {}
    }
    let result = if meta.is_dir() {
        tokio::fs::remove_dir_all(target).await
    } else {
        tokio::fs::remove_file(target).await
    };
    result.map_err(|e| (StatusCode::FORBIDDEN, format!("删除失败: {e}")))?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// MOVE / COPY：Destination 头可以是绝对 URI 或绝对路径，都解析回同一命名空间。
#[allow(clippy::too_many_arguments)]
async fn move_response(
    state: &Arc<AppState>,
    caller: &Caller,
    share_id: &str,
    source_rel: &str,
    root: &Path,
    target: &Path,
    headers: &HeaderMap,
    copy: bool,
    include_hidden: bool,
    locks: &DavLockStore,
) -> Result<Response, (StatusCode, String)> {
    let _source_lease = acquire_lease(target)?;
    check_preconditions(headers, target).await?;
    let src_meta = tokio::fs::symlink_metadata(target)
        .await
        .map_err(|_| (StatusCode::NOT_FOUND, "Not found".into()))?;
    if crate::unsendable::is_link(&src_meta.file_type()) {
        return Err((StatusCode::FORBIDDEN, "不能通过 DAV 操作符号链接".into()));
    }
    let dest_header = headers
        .get("destination")
        .and_then(|v| v.to_str().ok())
        .ok_or((StatusCode::BAD_REQUEST, "缺少 Destination 头".to_string()))?;
    let dest_rel = destination_relative(share_id, dest_header).ok_or((
        StatusCode::BAD_GATEWAY,
        "Destination 不在本共享项内".to_string(),
    ))?;
    if !crate::server::share_rel_path_visible(&dest_rel, include_hidden) {
        return Err((StatusCode::NOT_FOUND, "目标路径不可用".to_string()));
    }
    if dest_rel.trim_matches(|c| c == '/' || c == '\\').is_empty() {
        return Err((
            StatusCode::FORBIDDEN,
            "不能对共享项根执行该操作".to_string(),
        ));
    }
    let dest = resolve_within(root, &dest_rel)
        .await
        .map_err(|status| (status, "目标路径不可用".to_string()))?;
    // 锁校验：MOVE 要带源锁令牌；MOVE/COPY 的目标（包括覆盖目录里的子项）都要带目标锁令牌。
    if !copy {
        ensure_write_lock(locks, share_id, source_rel, headers, true)?;
    }
    ensure_write_lock(locks, share_id, &dest_rel, headers, true)?;
    // 目录移动/复制会触发子路径的 watcher 事件：登记的是前缀，`HistoryStore` 会按前缀匹配。
    attribute_peer(state, caller, share_id, source_rel);
    attribute_peer(state, caller, share_id, &dest_rel);
    let overwrite = !matches!(
        headers
            .get("overwrite")
            .and_then(|v| v.to_str().ok())
            .map(str::trim),
        Some(v) if v.eq_ignore_ascii_case("F")
    );
    let dest_meta = tokio::fs::symlink_metadata(&dest).await.ok();
    let existed = dest_meta.is_some();
    if let Some(meta) = &dest_meta {
        if crate::unsendable::is_link(&meta.file_type()) {
            return Err((StatusCode::FORBIDDEN, "目标路径是符号链接".into()));
        }
    }
    if existed && !overwrite {
        return Err((StatusCode::PRECONDITION_FAILED, "目标已存在".into()));
    }

    // 源与目标指向同一个文件（Windows 上大小写不同的同名路径就是这一档）：
    // 旧实现会先删目标再 rename，等于把唯一的源删掉。这里改为直接 rename；
    // COPY 到自身没有意义，按已完成处理。
    let same_file = if existed {
        match (
            tokio::fs::canonicalize(target).await.ok(),
            tokio::fs::canonicalize(&dest).await.ok(),
        ) {
            (Some(a), Some(b)) => a == b,
            _ => false,
        }
    } else {
        false
    };
    let _dest_lease = if same_file || target == dest {
        None
    } else {
        Some(acquire_lease(&dest)?)
    };
    if same_file {
        if copy || target == dest {
            return Ok(StatusCode::NO_CONTENT.into_response());
        }
        return match tokio::fs::rename(target, &dest).await {
            Ok(()) => Ok(StatusCode::NO_CONTENT.into_response()),
            Err(e) => Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("重命名失败: {e}"),
            )),
        };
    }

    // 源与目标互为祖先时，任何“先删目标/边复制边递归”的做法都会毁掉源或无限递归。
    let target_abs = canonical_for_compare(target).await;
    let dest_abs = canonical_for_compare(&dest).await;
    if dest_abs == target_abs
        || target_abs.starts_with(&dest_abs)
        || dest_abs.starts_with(&target_abs)
    {
        return Err((StatusCode::CONFLICT, "源与目标路径重叠".to_string()));
    }

    if let Some(existing) = &dest_meta {
        if existing.is_dir() != src_meta.is_dir() {
            return Err((StatusCode::CONFLICT, "文件与目录类型冲突".to_string()));
        }
    }

    if let Some(parent) = dest.parent() {
        if !tokio::fs::try_exists(parent).await.unwrap_or(false) {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| (StatusCode::CONFLICT, format!("创建父目录失败: {e}")))?;
        }
    }

    // 覆盖已有目标前先留快照（只留被覆盖的目标，不动源）。这里用复制快照（allow_rename = false），
    // 让下面的备份/还原逻辑保持原样；I/O 错误阻断覆盖。
    if existed {
        let _ = trash_snapshot(
            state,
            caller,
            share_id,
            &dest_rel,
            &dest,
            "overwrite",
            "dav",
            false,
        )?;
    }

    // 覆盖时不先摧毁目标：先把它挪到同目录备份位，操作成功后再删；失败则还原。
    let backup = existed.then(|| replace_backup_path(&dest));
    if let Some(backup) = &backup {
        tokio::fs::rename(&dest, backup).await.map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("备份目标失败: {e}"),
            )
        })?;
    }

    let result = if copy {
        copy_recursive(target, &dest, include_hidden).await
    } else {
        tokio::fs::rename(target, &dest)
            .await
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("移动失败: {e}")))
    };

    match result {
        Ok(()) => {
            if let Some(backup) = &backup {
                remove_any(backup).await;
            }
            if !copy {
                locks.move_locks(share_id, source_rel, &dest_rel);
            }
            Ok(if existed {
                StatusCode::NO_CONTENT.into_response()
            } else {
                StatusCode::CREATED.into_response()
            })
        }
        Err(e) => {
            if let Some(backup) = &backup {
                remove_any(&dest).await;
                let _ = tokio::fs::rename(backup, &dest).await;
            }
            Err(e)
        }
    }
}

/// 把路径规范成可比较的形式：存在的部分走 `canonicalize`，不存在的尾巴原样拼回去。
///
/// **不能只用 `std::path::absolute`**：在 Windows 上 `resolve_within` 返回的是
/// `\\?\C:\...`（canonicalize 的前缀），而 `absolute(普通路径)` 是 `C:\...`；两者
/// `starts_with` 互不匹配，COPY 到自己子目录的检查会漏掉 → 递归复制到栈溢出。
async fn canonical_for_compare(path: &Path) -> PathBuf {
    if let Ok(p) = tokio::fs::canonicalize(path).await {
        return p;
    }
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    let mut cur = path;
    loop {
        let Some(parent) = cur.parent() else {
            return path.to_path_buf();
        };
        if let Some(name) = cur.file_name() {
            tail.push(name.to_os_string());
        }
        cur = parent;
        if tokio::fs::try_exists(cur).await.unwrap_or(false) {
            break;
        }
    }
    let mut out = tokio::fs::canonicalize(cur)
        .await
        .unwrap_or_else(|_| cur.to_path_buf());
    for name in tail.iter().rev() {
        out.push(name);
    }
    out
}

/// 覆盖替换时的同目录备份名。必须唯一，避免并发请求互相踩。
fn replace_backup_path(dest: &Path) -> PathBuf {
    let stamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let name = dest
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "target".into());
    dest.with_file_name(format!(
        ".{name}.orbdrop-replace-{}-{stamp}",
        std::process::id()
    ))
}

async fn remove_any(path: &Path) {
    let Ok(meta) = tokio::fs::symlink_metadata(path).await else {
        return;
    };
    if crate::unsendable::is_link(&meta.file_type()) {
        let _ = tokio::fs::remove_file(path).await;
    } else if meta.is_dir() {
        let _ = tokio::fs::remove_dir_all(path).await;
    } else {
        let _ = tokio::fs::remove_file(path).await;
    }
}

async fn copy_recursive(
    src: &Path,
    dest: &Path,
    include_hidden: bool,
) -> Result<(), (StatusCode, String)> {
    let meta = tokio::fs::symlink_metadata(src)
        .await
        .map_err(|e| (StatusCode::NOT_FOUND, format!("读取源失败: {e}")))?;
    if crate::unsendable::is_link(&meta.file_type()) {
        return Err((StatusCode::FORBIDDEN, "不能复制符号链接".into()));
    }
    if meta.is_dir() {
        tokio::fs::create_dir_all(dest)
            .await
            .map_err(|e| (StatusCode::CONFLICT, format!("建目录失败: {e}")))?;
        let mut entries = tokio::fs::read_dir(src)
            .await
            .map_err(|e| (StatusCode::FORBIDDEN, format!("读取源目录失败: {e}")))?;
        while let Some(entry) = entries.next_entry().await.map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("读取源目录失败: {e}"),
            )
        })? {
            let file_type = entry.file_type().await.map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("读取源目录项失败: {e}"),
                )
            })?;
            if crate::unsendable::is_link(&file_type) {
                continue;
            }
            let name = entry.file_name();
            let name_lossy = name.to_string_lossy();
            if crate::server::is_internal_temp_component(&name_lossy)
                || (!include_hidden && crate::server::is_hidden_component(&name_lossy))
            {
                continue;
            }
            let child_dest = dest.join(name);
            Box::pin(copy_recursive(&entry.path(), &child_dest, include_hidden)).await?;
        }
        Ok(())
    } else {
        tokio::fs::copy(src, dest)
            .await
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("复制失败: {e}")))?;
        Ok(())
    }
}

/// 从 Destination 头里剥出「本共享项内的相对路径」。
fn destination_relative(share_id: &str, raw: &str) -> Option<String> {
    let after_scheme = match raw.find("://") {
        Some(i) => match raw[i + 3..].find('/') {
            Some(j) => &raw[i + 3 + j..],
            None => return None,
        },
        None => raw,
    };
    let path = after_scheme.split(['?', '#']).next()?;
    let prefix = format!("/dav/{share_id}");
    let rest = path.strip_prefix(&prefix)?.trim_start_matches('/');
    let mut out = String::new();
    for segment in rest.split('/') {
        if segment.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push('/');
        }
        out.push_str(&percent_decode(segment)?);
    }
    Some(out)
}

fn percent_decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// 仅供测试：HTTP 层走回环会变成 `Caller::Local`，对端可见性只能在单元层面构造。
#[cfg(test)]
async fn dispatch_for_test(
    state: Arc<AppState>,
    caller: Caller,
    share_id: &str,
    rel_path: &str,
    method: Method,
) -> StatusCode {
    let req = Request::builder()
        .method(method)
        .uri(format!("/dav/{share_id}/{rel_path}"))
        .body(Body::empty())
        .unwrap();
    dispatch(
        state,
        caller,
        share_id.to_string(),
        rel_path.to_string(),
        req,
    )
    .await
    .status()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ShareItem;
    use reqwest::{Client, Method as HttpMethod, StatusCode as HttpStatus};

    /// 旧测试直接驱动 PUT/DELETE 处理函数：给一个不含目标共享项的临时状态，
    /// 回收站查不到共享项会按规则跳过（不影响这些用例原本要验的写回/锁行为）。
    async fn write_plain(
        target: &Path,
        req: Request<Body>,
    ) -> Result<Response, (StatusCode, String)> {
        let dir = crate::test_support::TestDir::new("dav_put_plain");
        let state = Arc::new(AppState::new(
            crate::config::test_config(),
            dir.join("config.toml"),
        ));
        write_response(&state, &Caller::Local, "no-share", "x", target, req).await
    }

    async fn delete_plain(
        target: &Path,
        headers: &HeaderMap,
    ) -> Result<Response, (StatusCode, String)> {
        let dir = crate::test_support::TestDir::new("dav_del_plain");
        let state = Arc::new(AppState::new(
            crate::config::test_config(),
            dir.join("config.toml"),
        ));
        delete_response(&state, &Caller::Local, "no-share", "x", target, headers).await
    }

    fn fixture_root() -> crate::test_support::TestDir {
        let dir = crate::test_support::TestDir::new("dav_test");
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("hello.txt"), b"hello world").unwrap();
        std::fs::write(dir.join("sub").join("nested.txt"), b"nested content").unwrap();
        dir
    }

    fn local_state_with_share(path: impl AsRef<std::path::Path>) -> (Arc<AppState>, String) {
        let mut config = crate::config::test_config();
        let share = ShareItem::new(path.as_ref().to_path_buf());
        let share_id = share.id.clone();
        config.shares.push(share);
        let cfg = crate::test_support::TestFile::new("dav_cfg", "config.toml");
        let state = AppState::new(config, cfg.pathbuf());
        state.hold_test_dir(cfg.guard());
        (Arc::new(state), share_id)
    }

    /// `.`/`./` 归一后就是共享项根：不能借 `DELETE` 删掉整个共享根，也不能借 `PUT`
    /// 覆盖“共享项根就是一个文件”的那一份。
    #[tokio::test]
    async fn dot_path_cannot_delete_or_overwrite_the_share_root() {
        let root = fixture_root();
        let (state, share_id) = local_state_with_share(root.clone());

        for rel in [".", "./", ".//"] {
            let status = dispatch_for_test(
                state.clone(),
                Caller::Local,
                &share_id,
                rel,
                Method::DELETE,
            )
            .await;
            assert_eq!(status, StatusCode::FORBIDDEN, "DELETE {rel:?} 必须拒绝");
            assert!(root.join("hello.txt").exists(), "共享根必须还在");
        }

        // 共享项根是文件时，`PUT /.` 旧实现会覆盖它。
        let file = root.join("shared.txt");
        std::fs::write(&file, b"original").unwrap();
        let (file_state, file_share_id) = local_state_with_share(file.clone());
        for rel in [".", "./"] {
            let status = dispatch_for_test(
                file_state.clone(),
                Caller::Local,
                &file_share_id,
                rel,
                Method::PUT,
            )
            .await;
            assert_eq!(status, StatusCode::FORBIDDEN, "PUT {rel:?} 必须拒绝");
            assert_eq!(std::fs::read(&file).unwrap(), b"original");
        }

        let _ = std::fs::remove_dir_all(&root);
    }

    /// 只读共享项：对端仍能 PROPFIND/GET，但所有写方法（PUT/DELETE/MKCOL/MOVE/COPY/LOCK）
    /// 在方法分派前就被 403 挡下，文件原样不动；本机回环不受此限制。
    #[tokio::test]
    async fn readonly_share_blocks_remote_webdav_writes_but_allows_reads() {
        let root = fixture_root();
        let (state, share_id) = local_state_with_share(root.clone());
        {
            let mut config = state.config.lock();
            let share = config.shares.iter_mut().find(|s| s.id == share_id).unwrap();
            share.broadcast_enabled = true;
            share.allow_write_back = false;
        }
        let (tx, _rx) = tokio::sync::mpsc::channel::<crate::ws::events::WsEvent>(8);
        state.ws.register("peer-ro", tx);

        let status = dispatch_for_test(
            state.clone(),
            Caller::Peer("peer-ro".into()),
            &share_id,
            "hello.txt",
            Method::GET,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "只读仍允许读取");
        let status = dispatch_for_test(
            state.clone(),
            Caller::Peer("peer-ro".into()),
            &share_id,
            "",
            Method::from_bytes(b"PROPFIND").unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::MULTI_STATUS, "只读仍允许列目录");

        for method in ["PUT", "DELETE", "MKCOL", "MOVE", "COPY", "LOCK"] {
            let status = dispatch_for_test(
                state.clone(),
                Caller::Peer("peer-ro".into()),
                &share_id,
                "hello.txt",
                Method::from_bytes(method.as_bytes()).unwrap(),
            )
            .await;
            assert_eq!(
                status,
                StatusCode::FORBIDDEN,
                "只读共享项必须拒绝对端 {method}"
            );
        }
        assert_eq!(
            std::fs::read(root.join("hello.txt")).unwrap(),
            b"hello world",
            "被拒绝的写请求不能改动文件"
        );

        // 共享方自己（本机回环）仍可写：只读策略只约束对端。
        state.config.lock().shares[0].allow_write_back = true;
        let status = dispatch_for_test(
            state.clone(),
            Caller::Local,
            &share_id,
            "hello.txt",
            Method::PUT,
        )
        .await;
        assert_ne!(status, StatusCode::FORBIDDEN);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn dot_and_empty_segments_are_the_share_root() {
        for yes in ["", "/", ".", "./", ".//", "/./"] {
            assert!(is_share_root_path(yes), "{yes:?} 应视为根");
        }
        for no in ["a", "a/", "sub/.", "..", "a/..", "a/b"] {
            assert!(!is_share_root_path(no), "{no:?} 不是根");
        }
    }

    /// 每个测试用自己的端口段：并行跑时若都从同一个基址往上探，会互相抢端口，
    /// 表现为偶发 `IncompleteMessage`（请求落在一个正在关停的监听上）。
    ///
    /// 绑 `0.0.0.0`（`start_server`）而不是回环：这一组里有三条用例要**拨本机的内网地址**，
    /// 模拟"BC 从另一台设备过来"（见 `local_lan_ip`）—— 绑回环就拨不到了。
    async fn serve(base_port: u16) -> (Arc<AppState>, u16, PathBuf, String) {
        let root = fixture_root();
        let mut config = crate::config::test_config();
        let share = ShareItem::new(root.pathbuf());
        let share_id = share.id.clone();
        config.shares.push(share);
        let cfg = crate::test_support::TestFile::new("dav_cfg", "config.toml");
        let app = AppState::new(config, cfg.pathbuf());
        app.hold_test_dir(cfg.guard());
        app.hold_test_dir(root.clone());
        let state = Arc::new(app);
        let port = crate::server::start_server(state.clone(), base_port)
            .await
            .expect("server start");
        (state, port, root.pathbuf(), share_id)
    }

    fn propfind() -> HttpMethod {
        HttpMethod::from_bytes(b"PROPFIND").unwrap()
    }

    fn destination(path: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::HeaderName::from_static("destination"),
            header::HeaderValue::from_str(&format!("/dav/s{path}")).unwrap(),
        );
        headers
    }

    /// MOVE/COPY 的源与目标重叠时必须拒绝，且**不能先删目标**（旧实现会把源/兄弟文件
    /// 一起删掉）。这是 P0-4 的核心回归用例。
    #[tokio::test]
    async fn move_and_copy_refuse_overlapping_paths_without_deleting_data() {
        let root = fixture_root();
        let hello = root.join("hello.txt");
        let cfg = crate::test_support::TestFile::new("dav_cfg", "config.toml");
        let state = Arc::new(AppState::new(
            crate::config::test_config(),
            cfg.pathbuf(),
        ));
        let caller = Caller::Local;

        // 自身 MOVE：无操作，文件必须还在。
        let status = Box::pin(async {
            move_response(
                &state,
                &caller,
                "s",
                "hello.txt",
                &root,
                &hello,
                &destination("/hello.txt"),
                false,
                false,
                &state.dav_locks,
            )
            .await
        })
        .await
        .unwrap()
        .status();
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(std::fs::read(&hello).unwrap(), b"hello world");

        // 文件移到它的祖先目录：拒绝，源与子目录都还在。
        let nested = root.join("sub").join("nested.txt");
        let status = Box::pin(async {
            move_response(
                &state,
                &caller,
                "s",
                "sub/nested.txt",
                &root,
                &nested,
                &destination("/sub"),
                false,
                false,
                &state.dav_locks,
            )
            .await
        })
        .await
        .unwrap_err()
        .0;
        assert_eq!(status, StatusCode::CONFLICT);
        assert!(nested.exists() && root.join("sub").exists());

        // COPY 到自己的子目录：拒绝，且不产生递归副本。
        let status = Box::pin(async {
            move_response(
                &state,
                &caller,
                "s",
                "sub",
                &root,
                &root.join("sub"),
                &destination("/sub/copy"),
                true,
                false,
                &state.dav_locks,
            )
            .await
        })
        .await
        .unwrap_err()
        .0;
        assert_eq!(status, StatusCode::CONFLICT);
        assert!(!root.join("sub").join("copy").exists());

        let _ = std::fs::remove_dir_all(root);
    }

    /// 本机在局域网上的地址：用一次不发包的 UDP connect 让内核挑出出口网卡。
    fn local_lan_ip() -> Option<std::net::IpAddr> {
        let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
        socket.connect("192.0.2.1:9").ok()?;
        let ip = socket.local_addr().ok()?.ip();
        if ip.is_loopback() {
            None
        } else {
            Some(ip)
        }
    }

    /// BC 的 WebDAV 客户端先**裸发**一次请求，必须收到带 `WWW-Authenticate: Basic` 的 401，
    /// 它才会拿 profile 里的账号密码重试；只回 401 不带挑战头，BC 直接判定连接失败。
    /// （回环地址走 `Caller::Local` 免认证，所以这条必须走本机局域网地址；而对端那一跳现在
    /// 是 TLS —— 用本机那份自签身份按 TOFU 认下来，见 `net::PinnedVerifier`。）
    #[tokio::test]
    async fn non_loopback_dav_requests_get_a_basic_challenge() {
        let (state, port, root, share_id) = serve(4100).await;
        let Some(ip) = local_lan_ip() else {
            // 没有局域网出口（离线机器）：跳过，别把环境问题当成功能问题
            crate::server::stop_server(&state).await;
            let _ = std::fs::remove_dir_all(root);
            return;
        };

        let client = crate::net::client();
        let resp = client
            .get(format!("https://{ip}:{port}/dav/{share_id}/"))
            .send()
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            HttpStatus::UNAUTHORIZED,
            "非回环必须要求认证"
        );
        let challenge = resp
            .headers()
            .get("www-authenticate")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default();
        assert!(
            challenge.starts_with("Basic"),
            "BC 只支持 Basic，挑战头必须声明它，实际是 {challenge:?}"
        );

        // 裸 URL（不带凭据）也要走同一条路：BC 的第一次探测正是这种请求
        let resp = client
            .request(propfind(), format!("https://{ip}:{port}/dav/{share_id}/"))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), HttpStatus::UNAUTHORIZED);

        crate::server::stop_server(&state).await;
        let _ = std::fs::remove_dir_all(root);
    }

    /// **局域网上的明文请求一律连不上**：同一个端口上明文只服务回环（`net::dispatch_conn`）。
    /// 这条是"加密不是可选的"那半句的实现保证 —— 少了它，任何客户端都能退回明文。
    #[tokio::test]
    async fn plaintext_from_the_lan_is_dropped() {
        let (state, port, root, share_id) = serve(4105).await;
        let Some(ip) = local_lan_ip() else {
            crate::server::stop_server(&state).await;
            let _ = std::fs::remove_dir_all(root);
            return;
        };

        // 系统代理会让 `Client::new()` 把这些请求塞给代理，测的就不是“局域网直连”了。
        let plain = Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .get(format!("http://{ip}:{port}/dav/{share_id}/"))
            .timeout(std::time::Duration::from_secs(5))
            .send()
            .await;
        assert!(
            plain.is_err(),
            "局域网地址上的明文请求必须被丢掉，实际拿到 {plain:?}"
        );

        crate::server::stop_server(&state).await;
        let _ = std::fs::remove_dir_all(root);
    }

    /// BC 真实形状的凭据（非回环 + Basic + 我们写进 profile 的账号）必须能过认证：
    /// 账号是 `bc::DAV_USER`，密码是该设备的 token。用户名不参与鉴权，但 token 必须对得上。
    #[tokio::test]
    async fn app_profile_credentials_authenticate_over_the_lan() {
        let Some(ip) = local_lan_ip() else {
            return; // 没有局域网出口（离线机器）：跳过
        };
        let (state, port, root, share_id) = serve(4120).await;
        // BC 只看得见"开着广播 + 当刻长连接"的设备侧共享项，这里把两个条件都摆齐。
        state.config.lock().shares[0].broadcast_enabled = true;
        let (tx, _rx) = tokio::sync::mpsc::channel(crate::ws::EVENT_QUEUE_CAPACITY);
        state.ws.register("dav-peer", tx);

        let token = format!("dav-tok-{}", uuid::Uuid::new_v4());
        crate::credential::set_peer("dav-peer", &token).unwrap();

        let client = crate::net::client();
        let url = format!("https://{ip}:{port}/dav/{share_id}/");
        let ok = client
            .get(&url)
            .basic_auth(crate::bc::DAV_USER, Some(&token))
            .send()
            .await
            .unwrap();
        assert!(
            ok.status().is_success(),
            "profile 里的账号密码必须能认证，实际 {}",
            ok.status()
        );

        let bad = client
            .get(&url)
            .basic_auth(crate::bc::DAV_USER, Some("wrong-token"))
            .send()
            .await
            .unwrap();
        assert_eq!(
            bad.status(),
            HttpStatus::UNAUTHORIZED,
            "token 对不上就得 401"
        );

        crate::credential::remove_peer("dav-peer").ok();
        crate::server::stop_server(&state).await;
        let _ = std::fs::remove_dir_all(root);
    }

    /// BC 先看 OPTIONS 的 DAV 能力声明，再看 PROPFIND 的属性：这两样缺一个，
    /// 远端目录在 BC 里就是"加载不了"（实测：BC 5.2 走的正是这套）。
    #[tokio::test]
    async fn options_advertises_dav_and_propfind_reports_properties() {
        let (state, port, root, share_id) = serve(4110).await;
        let client = Client::new();
        let url = format!("http://127.0.0.1:{port}/dav/{share_id}/");

        let resp = client
            .request(HttpMethod::OPTIONS, &url)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), HttpStatus::OK);
        let dav = resp
            .headers()
            .get("dav")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_string();
        assert!(
            dav.contains("1,2"),
            "OPTIONS 必须声明 DAV class 1,2（支持独占写锁）：status={} headers={:?}",
            resp.status(),
            resp.headers()
        );
        let allow = resp
            .headers()
            .get(header::ALLOW)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default();
        assert!(
            allow.contains("LOCK") && allow.contains("UNLOCK"),
            "Allow 必须列出 LOCK/UNLOCK：{allow:?}"
        );

        let resp = client
            .request(propfind(), &url)
            .header("Depth", "1")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), HttpStatus::MULTI_STATUS);
        let body = resp.text().await.unwrap();
        assert!(
            body.contains("<D:collection/>"),
            "目录要报成 collection: {body}"
        );
        assert!(
            body.contains("<D:getlastmodified>"),
            "缺 getlastmodified: {body}"
        );
        assert!(body.contains("hello.txt"));
        assert!(body.contains("sub/"), "子目录 href 要以 / 结尾: {body}");
        assert!(body.contains("<D:getcontentlength>11</D:getcontentlength>"));

        // Depth: 0 只报自己：BC 靠它（且路径不带尾斜杠）判断这一层是文件还是目录。
        let resp = client
            .request(
                propfind(),
                format!("http://127.0.0.1:{port}/dav/{share_id}/sub"),
            )
            .header("Depth", "0")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), HttpStatus::MULTI_STATUS);
        let body = resp.text().await.unwrap();
        assert!(body.contains("<D:collection/>"));
        assert!(!body.contains("nested.txt"), "Depth 0 不该带子项: {body}");

        crate::server::stop_server(&state).await;
        let _ = std::fs::remove_dir_all(root);
    }

    /// 写回的三种动作（新建 / 覆盖 / 删除）都要真落到共享方磁盘上，
    /// 且新文件落在还不存在的子目录里也要能写（BC 保存新建文件时不一定先 MKCOL）。
    #[tokio::test]
    async fn a_put_on_a_target_locked_by_a_receive_is_refused() {
        let (_state, port, root, share_id) = serve(4121).await;
        let target = root.canonicalize().unwrap().join("locked.txt");
        let _lease = crate::transfer::target_lock::TargetLease::try_acquire(&target)
            .expect("先拿到写租约，模拟一条正在接收的推送");
        let url = format!("http://127.0.0.1:{port}/dav/{share_id}/locked.txt");
        let resp = Client::new()
            .put(&url)
            .body("must not interleave")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), HttpStatus::CONFLICT);
        assert!(!target.exists(), "被拒的 PUT 不应在磁盘上留下文件");
    }

    #[tokio::test]
    async fn put_get_range_and_delete_touch_real_files() {
        let (state, port, root, share_id) = serve(4120).await;
        let client = Client::new();
        let file_url = format!("http://127.0.0.1:{port}/dav/{share_id}/newdir/a.txt");

        let resp = client.put(&file_url).body("written").send().await.unwrap();
        assert_eq!(resp.status(), HttpStatus::CREATED);
        assert_eq!(
            std::fs::read_to_string(root.join("newdir/a.txt")).unwrap(),
            "written"
        );

        let resp = client.get(&file_url).send().await.unwrap();
        assert_eq!(resp.status(), HttpStatus::OK);
        assert_eq!(resp.text().await.unwrap(), "written");

        let resp = client
            .get(&file_url)
            .header("Range", "bytes=0-2")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), HttpStatus::PARTIAL_CONTENT);
        assert_eq!(resp.headers()["content-range"], "bytes 0-2/7");
        assert_eq!(resp.text().await.unwrap(), "wri");

        let resp = client
            .get(&file_url)
            .header("Range", "bytes=99-")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), HttpStatus::RANGE_NOT_SATISFIABLE);
        assert_eq!(resp.headers()["content-range"], "bytes */7");

        // 覆盖写回：文件已存在 → 204，内容换新。
        let resp = client
            .put(&file_url)
            .body("rewritten")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), HttpStatus::NO_CONTENT);
        assert_eq!(
            std::fs::read_to_string(root.join("newdir/a.txt")).unwrap(),
            "rewritten"
        );

        let resp = client
            .delete(format!("http://127.0.0.1:{port}/dav/{share_id}/newdir"))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), HttpStatus::NO_CONTENT);
        assert!(!root.join("newdir").exists(), "目录删除要递归");

        crate::server::stop_server(&state).await;
        let _ = std::fs::remove_dir_all(root);
    }

    /// **空文件**：GET/HEAD 都必须是「0 字节」，不能声明 1 字节（P1-8）。
    ///
    /// `parse_range` 对 `total == 0` 给的是 `(0, 0)`，旧写法 `end - start + 1` 于是算出 1 ——
    /// 响应头写 1、正文 0，客户端（curl 直接 `transfer closed with 1 bytes remaining to read`）
    /// 与 BC（保存一个被清空的文件）都会读失败。空文件很常见（`.gitkeep`、刚 truncate 的写回）。
    #[tokio::test]
    async fn an_empty_file_is_served_as_zero_bytes() {
        let (state, port, root, share_id) = serve(4140).await;
        let client = Client::new();
        let url = format!("http://127.0.0.1:{port}/dav/{share_id}/empty.txt");

        let put = client.put(&url).body("").send().await.unwrap();
        assert_eq!(put.status(), HttpStatus::CREATED);
        assert_eq!(std::fs::metadata(root.join("empty.txt")).unwrap().len(), 0);

        let get = client.get(&url).send().await.unwrap();
        assert_eq!(get.status(), HttpStatus::OK);
        assert_eq!(
            get.headers()["content-length"],
            "0",
            "声明 1 字节就是错的：正文只有 0 字节，客户端会当传输提前结束"
        );
        assert_eq!(get.text().await.unwrap(), "");

        let head = client.head(&url).send().await.unwrap();
        assert_eq!(head.status(), HttpStatus::OK);
        assert_eq!(head.headers()["content-length"], "0");

        // 非空文件照旧（别把空文件那条修到别的档上）。
        let big = format!("http://127.0.0.1:{port}/dav/{share_id}/one.txt");
        client.put(&big).body("x").send().await.unwrap();
        let one = client.get(&big).send().await.unwrap();
        assert_eq!(one.headers()["content-length"], "1");

        crate::server::stop_server(&state).await;
        let _ = std::fs::remove_dir_all(root);
    }

    /// MKCOL / COPY / MOVE：BC 在对端建目录、复制到另一侧、重命名都靠这三个方法。
    #[tokio::test]
    async fn mkcol_copy_and_move_stay_inside_the_share() {
        let (state, port, root, share_id) = serve(4130).await;
        let client = Client::new();
        let mkcol = HttpMethod::from_bytes(b"MKCOL").unwrap();
        let dir_url = format!("http://127.0.0.1:{port}/dav/{share_id}/mk");

        let resp = client
            .request(mkcol.clone(), &dir_url)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), HttpStatus::CREATED);
        let resp = client.request(mkcol, &dir_url).send().await.unwrap();
        assert_eq!(
            resp.status(),
            HttpStatus::METHOD_NOT_ALLOWED,
            "重复 MKCOL 要报错"
        );

        let src = format!("http://127.0.0.1:{port}/dav/{share_id}/mk/src.txt");
        client.put(&src).body("payload").send().await.unwrap();

        let copy_dest = format!("http://127.0.0.1:{port}/dav/{share_id}/copied.txt");
        let resp = client
            .request(HttpMethod::from_bytes(b"COPY").unwrap(), &src)
            .header("Destination", &copy_dest)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), HttpStatus::CREATED);
        assert_eq!(
            std::fs::read_to_string(root.join("copied.txt")).unwrap(),
            "payload"
        );

        let move_dest = format!("http://127.0.0.1:{port}/dav/{share_id}/moved.txt");
        let resp = client
            .request(HttpMethod::from_bytes(b"MOVE").unwrap(), &src)
            .header("Destination", &move_dest)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), HttpStatus::CREATED);
        assert_eq!(
            client.get(&src).send().await.unwrap().status(),
            HttpStatus::NOT_FOUND
        );
        assert_eq!(
            client.get(&move_dest).send().await.unwrap().status(),
            HttpStatus::OK
        );

        crate::server::stop_server(&state).await;
        let _ = std::fs::remove_dir_all(root);
    }

    /// 越界路径与「不可见共享项」都必须回 404/403：不泄露本机有什么、更不泄露本机有什么文件。
    #[tokio::test]
    async fn rejects_traversal_and_shares_the_caller_cannot_see() {
        let (state, port, root, share_id) = serve(4140).await;
        let client = Client::new();

        let resp = client
            .get(format!(
                "http://127.0.0.1:{port}/dav/{share_id}/..%2F..%2Fsecret.txt"
            ))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), HttpStatus::FORBIDDEN);

        // 对端看得见的前提是「开播 + 此刻长连接」；这里两者都不成立 → 与不存在同款 404。
        let hidden = dispatch_for_test(
            state.clone(),
            Caller::Peer("ghost-peer".into()),
            &share_id,
            "",
            Method::GET,
        )
        .await;
        assert_eq!(hidden, StatusCode::NOT_FOUND);

        crate::server::stop_server(&state).await;
        let _ = std::fs::remove_dir_all(root);
    }

    /// 拼一个 PUT 请求（`dispatch` 之下的这一层直接吃 body 流，测试也直接在函数层调）。
    fn put_request(body: Body, content_length: Option<u64>) -> Request<Body> {
        let mut builder = Request::builder().method(Method::PUT).uri("/dav/x/a.txt");
        if let Some(len) = content_length {
            builder = builder.header(header::CONTENT_LENGTH, len.to_string());
        }
        builder.body(body).unwrap()
    }

    /// **PUT 的体积上限**：`Content-Length` 说超了就当场拒（413），原文件逐字不动。
    ///
    /// 旧写法在这条路由上没有任何上限（上限只挂在 `/push/*`），而这个处理函数直接吃
    /// `req.into_body().into_data_stream()`，绕过提取器那一档 → 对端可以把共享方磁盘写满。
    /// 这里 body 是空的、只有声明，所以**不该发生任何真实读写**：既能验证"预检在用声明的
    /// 长度"，也能验证"被拒的请求一个字节都不落盘"。
    #[tokio::test]
    async fn an_over_long_put_is_refused_before_anything_is_written() {
        let root = fixture_root();
        let target = root.join("hello.txt");
        let before = std::fs::read(&target).unwrap();

        let err = write_plain(
            &target,
            put_request(Body::empty(), Some(PUT_BODY_LIMIT + 1)),
        )
        .await
        .unwrap_err();
        assert_eq!(err.0, StatusCode::PAYLOAD_TOO_LARGE);
        assert!(
            err.1.contains("过大") && err.1.contains("上限"),
            "拒绝原因要说清为什么、上限是多少: {}",
            err.1
        );
        assert_eq!(
            std::fs::read(&target).unwrap(),
            before,
            "原文件必须逐字不变"
        );
        assert!(!part_path(&target).exists(), "被拒的写回不该留下临时文件");

        // 边界：正好等于上限的声明要放行（判据是 `>`，别把"等于"也一起拒了）。
        let fresh = root.join("edge.txt");
        let resp = write_plain(&fresh, put_request(Body::from("ok"), Some(PUT_BODY_LIMIT)))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CREATED);
        assert_eq!(std::fs::read_to_string(&fresh).unwrap(), "ok");

        let _ = std::fs::remove_dir_all(root);
    }

    /// **兜底那一道**：`Content-Length` 可以缺失、也可以撒谎，所以流本身也要有界。
    ///
    /// 用的是"没有声明长度、真的往上传超限数据"的流；写超了就整体作废 —— 目标路径上既没有
    /// 半截文件，也没有临时文件。注意判据必须是"写出 `PUT_BODY_LIMIT` 字节就算超"：写成
    /// `take(PUT_BODY_LIMIT)` 会把超限的写回**当成成功**并交出被砍掉尾巴的文件，这条用例会挂。
    #[tokio::test]
    async fn a_stream_without_content_length_is_capped_too() {
        let root = fixture_root();
        let target = root.join("streamed.bin");

        // 懒生成：一次只有一块（1MiB）在内存里，总量 65MiB > 上限。
        let chunks =
            (0..65).map(|_| Ok::<_, std::io::Error>(axum::body::Bytes::from(vec![b'x'; 1 << 20])));
        let body = Body::from_stream(futures_util::stream::iter(chunks));

        let err = write_plain(&target, put_request(body, None))
            .await
            .unwrap_err();
        assert_eq!(err.0, StatusCode::PAYLOAD_TOO_LARGE);
        assert!(!target.exists(), "超限的写回不能在目标路径上留下任何东西");
        assert!(
            !part_path(&target).exists(),
            "超限的写回必须把临时文件也清掉"
        );

        let _ = std::fs::remove_dir_all(root);
    }

    /// **覆盖写到一半断流 → 原文件内容不变**（本次修的核心可观察结果）。
    ///
    /// 旧写法 `File::create(target)` 在这条路上会当场截断原文件，断在哪里就烂在哪里，还留
    /// 一个半截文件顶着真名；现在是"写临时文件 → 成功才改名"，失败分支把临时文件删掉。
    #[tokio::test]
    async fn an_interrupted_overwrite_leaves_the_original_file_intact() {
        let root = fixture_root();
        let target = root.join("hello.txt");
        let before = std::fs::read(&target).unwrap();

        let body = Body::from_stream(futures_util::stream::iter(vec![
            Ok(axum::body::Bytes::from_static(b"half of a new file")),
            Err(std::io::Error::other("对端断开")),
        ]));
        let err = write_plain(&target, put_request(body, Some(64)))
            .await
            .unwrap_err();
        // 与旧写法同一个状态码与文案（这条不是本次要改的行为）。
        assert_eq!(err.0, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(
            std::fs::read(&target).unwrap(),
            before,
            "原文件必须逐字不变"
        );

        let leftovers: Vec<String> = std::fs::read_dir(&root)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
            .filter(|n| n.ends_with(".orbdrop-part"))
            .collect();
        assert!(leftovers.is_empty(), "断流后残留了临时文件: {leftovers:?}");

        let _ = std::fs::remove_dir_all(root);
    }

    /// 失败分支的落点：`write_response` 不覆盖目录（405，与旧写法一致）——
    /// 顺手钉住"原子改名这一改没把这条判断挪走"。
    #[tokio::test]
    async fn a_put_onto_a_directory_is_still_method_not_allowed() {
        let root = fixture_root();
        let err = write_plain(&root.join("sub"), put_request(Body::from("x"), Some(1)))
            .await
            .unwrap_err();
        assert_eq!(err.0, StatusCode::METHOD_NOT_ALLOWED);
        assert!(root.join("sub").is_dir(), "目录必须原样还在");

        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn hidden_dav_paths_require_share_opt_in() {
        let root = fixture_root();
        std::fs::write(root.join(".env"), b"SECRET=1").unwrap();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(root.join(".git").join("config"), b"[core]").unwrap();
        let (state, share_id) = local_state_with_share(root.clone());
        let caller = Caller::Local;

        for (rel, method) in [
            (".env", Method::GET),
            (".env", Method::PUT),
            (
                ".git/config",
                Method::from_bytes(b"PROPFIND").unwrap(),
            ),
        ] {
            let status = dispatch_for_test(
                state.clone(),
                caller.clone(),
                &share_id,
                rel,
                method.clone(),
            )
            .await;
            assert_eq!(
                status,
                StatusCode::NOT_FOUND,
                "默认不向 DAV 暴露隐藏路径: {method} {rel}"
            );
        }
        assert_eq!(std::fs::read(root.join(".env")).unwrap(), b"SECRET=1");

        let propfind = |depth: &'static str| {
            Request::builder()
                .method(Method::from_bytes(b"PROPFIND").unwrap())
                .uri(format!("/dav/{share_id}/"))
                .header("depth", depth)
                .body(Body::empty())
                .unwrap()
        };
        let resp = dispatch(
            state.clone(),
            caller.clone(),
            share_id.clone(),
            String::new(),
            propfind("1"),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::MULTI_STATUS);
        let xml = String::from_utf8_lossy(
            &axum::body::to_bytes(resp.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .to_string();
        assert!(xml.contains("hello.txt"), "普通项应出现: {xml}");
        assert!(
            !xml.contains(".env") && !xml.contains(".git"),
            "默认 PROPFIND 不应列出隐藏项: {xml}"
        );

        state.config.lock().shares[0].include_hidden = true;
        let status = dispatch_for_test(
            state.clone(),
            caller.clone(),
            &share_id,
            ".env",
            Method::GET,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let resp = dispatch(
            state.clone(),
            caller.clone(),
            share_id.clone(),
            String::new(),
            propfind("1"),
        )
        .await;
        let xml = String::from_utf8_lossy(
            &axum::body::to_bytes(resp.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .to_string();
        assert!(
            xml.contains(".env") && xml.contains(".git"),
            "开启后 PROPFIND 应列出隐藏项: {xml}"
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn copy_and_propfind_skip_links_and_reject_linked_paths() {
        let root = fixture_root();
        let outside = crate::test_support::TestDir::new("dav_outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret.txt"), b"outside secret").unwrap();
        let src = root.join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("inside.txt"), b"inside").unwrap();
        let link = src.join("link");
        if !crate::unsendable::make_link_for_test(&link, &outside) {
            eprintln!("这台机器造不出目录链接，跳过链接复制回归");
            let _ = std::fs::remove_dir_all(&root);
            let _ = std::fs::remove_dir_all(&outside);
            return;
        }

        // copy_recursive 必须跳过链接：不能把 outside/secret.txt 带进目标，也不能回环。
        let dest = root.join("copy");
        copy_recursive(&src, &dest, false).await.expect("复制普通目录");
        assert!(dest.join("inside.txt").exists());
        assert!(!dest.join("link").exists(), "链接不得被复制");

        let (state, share_id) = local_state_with_share(root.clone());
        let req = Request::builder()
            .method(Method::from_bytes(b"PROPFIND").unwrap())
            .uri(format!("/dav/{share_id}/src"))
            .header("depth", "1")
            .body(Body::empty())
            .unwrap();
        let resp = dispatch(
            state.clone(),
            Caller::Local,
            share_id.clone(),
            "src".to_string(),
            req,
        )
        .await;
        assert_eq!(resp.status(), StatusCode::MULTI_STATUS);
        let xml = String::from_utf8_lossy(
            &axum::body::to_bytes(resp.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .to_string();
        assert!(xml.contains("inside.txt"), "普通项应列出: {xml}");
        assert!(!xml.contains("link"), "PROPFIND 不得跟随/列出链接: {xml}");

        let status = dispatch_for_test(
            state,
            Caller::Local,
            &share_id,
            "src/link/secret.txt",
            Method::GET,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "经链接访问必须拒绝");

        let _ = std::fs::remove_dir(&link).or_else(|_| std::fs::remove_file(&link));
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&outside);
    }

    #[tokio::test]
    async fn put_respects_preconditions_keeps_orbdrop_part_and_respects_locks() {
        let root = fixture_root();
        let target = root.join("hello.txt");
        let sentinel = root.join("hello.txt.orbdrop-part");
        std::fs::write(&sentinel, b"user sentinel").unwrap();
        let old_etag = etag_for(&std::fs::metadata(&target).unwrap());

        let put = |headers: &[(&'static str, String)], body: &'static [u8]| {
            let mut builder = Request::builder().method(Method::PUT);
            for (k, v) in headers {
                builder = builder.header(*k, v);
            }
            builder.body(Body::from(body)).unwrap()
        };

        let wrong = put(&[("if-match", "\"wrong\"".into())], b"bad write");
        let err = write_plain(&target, wrong).await.unwrap_err();
        assert_eq!(err.0, StatusCode::PRECONDITION_FAILED);
        assert_eq!(std::fs::read(&target).unwrap(), b"hello world");
        assert_eq!(
            std::fs::read(&sentinel).unwrap(),
            b"user sentinel",
            "PUT 不能覆盖用户自己的 .orbdrop-part 文件"
        );

        let good = put(&[("if-match", old_etag.clone())], b"new content");
        let resp = write_plain(&target, good).await.unwrap();
        assert_eq!(resp.status(), StatusCode::NO_CONTENT);
        assert_eq!(std::fs::read(&target).unwrap(), b"new content");
        assert_eq!(std::fs::read(&sentinel).unwrap(), b"user sentinel");
        let leftovers: Vec<String> = std::fs::read_dir(&root)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(".orbdrop-put-"))
            .collect();
        assert!(leftovers.is_empty(), "成功落盘后不得残留临时文件: {leftovers:?}");

        let existing_none_match = put(&[("if-none-match", "*".into())], b"x");
        let err = write_plain(&target, existing_none_match).await.unwrap_err();
        assert_eq!(err.0, StatusCode::PRECONDITION_FAILED);

        let brand_new = root.join("brand-new.txt");
        let create = put(&[("if-none-match", "*".into())], b"fresh");
        let resp = write_plain(&brand_new, create).await.unwrap();
        assert_eq!(resp.status(), StatusCode::CREATED);
        assert_eq!(std::fs::read(&brand_new).unwrap(), b"fresh");

        // 目录/文件级租约：PUT/DELETE/MOVE/MKCOL 共用，且互相树形冲突。
        let _lease = acquire_lease(&target).unwrap();
        let err = delete_plain(&target, &HeaderMap::new()).await.unwrap_err();
        assert_eq!(err.0, StatusCode::CONFLICT);
        let err = mkcol_response(&target, &HeaderMap::new()).await.unwrap_err();
        assert_eq!(err.0, StatusCode::CONFLICT);
        drop(_lease);

        let mut bad_headers = HeaderMap::new();
        bad_headers.insert(header::IF_MATCH, "\"bad\"".parse().unwrap());
        let err = delete_plain(&target, &bad_headers).await.unwrap_err();
        assert_eq!(err.0, StatusCode::PRECONDITION_FAILED);
        assert!(target.exists());

        let current_etag = etag_for(&std::fs::metadata(&target).unwrap());
        let mut ok_headers = HeaderMap::new();
        ok_headers.insert(header::IF_MATCH, current_etag.parse().unwrap());
        let resp = delete_plain(&target, &ok_headers).await.unwrap();
        assert_eq!(resp.status(), StatusCode::NO_CONTENT);
        assert!(!target.exists());

        let _ = std::fs::remove_dir_all(&root);
    }

    fn lock_method() -> HttpMethod {
        HttpMethod::from_bytes(b"LOCK").unwrap()
    }

    fn unlock_method() -> HttpMethod {
        HttpMethod::from_bytes(b"UNLOCK").unwrap()
    }

    fn lockinfo() -> &'static str {
        r#"<?xml version="1.0" encoding="utf-8" ?>
<D:lockinfo xmlns:D="DAV:">
  <D:lockscope><D:exclusive/></D:lockscope>
  <D:locktype><D:write/></D:locktype>
  <D:owner><D:href>mailto:test@example.com</D:href></D:owner>
</D:lockinfo>"#
    }

    /// LOCK / UNLOCK 的完整生命周期：独占写锁 → 无令牌写被 423 拒 → 带 If 令牌写成功 →
    /// 刷新 → PROPFIND 能报 lockdiscovery/supportedlock → UNLOCK 解锁。
    #[tokio::test]
    async fn lock_and_unlock_guard_writes_and_report_in_propfind() {
        let (state, port, root, share_id) = serve(4170).await;
        let client = Client::new();
        let file_url = format!("http://127.0.0.1:{port}/dav/{share_id}/hello.txt");

        let locked = client
            .request(lock_method(), &file_url)
            .header("Depth", "0")
            .header("Timeout", "Second-120")
            .body(lockinfo())
            .send()
            .await
            .unwrap();
        assert_eq!(
            locked.status(),
            HttpStatus::OK,
            "已存在的文件 LOCK 应回 200"
        );
        assert_eq!(locked.headers().get("timeout").unwrap(), "Second-120");
        let lock_token = locked
            .headers()
            .get("lock-token")
            .expect("LOCK 响应必须带 Lock-Token 头")
            .to_str()
            .unwrap()
            .to_string();
        assert!(
            lock_token.starts_with("<opaquelocktoken:") && lock_token.ends_with('>'),
            "Lock-Token 形状不对: {lock_token}"
        );
        let body = locked.text().await.unwrap();
        assert!(body.contains("<D:activelock>"), "{body}");
        assert!(
            body.contains("<D:locktoken><D:href>opaquelocktoken:"),
            "{body}"
        );
        assert!(
            body.contains(&format!("/dav/{share_id}/hello.txt")),
            "lockroot 要指向被锁的资源: {body}"
        );
        assert!(
            body.contains("<D:owner>mailto:test@example.com</D:owner>"),
            "{body}"
        );

        // PROPFIND 同时给出 class 2 的两个活属性（BC 请求时会索要它们）。
        let pf = client
            .request(propfind(), &file_url)
            .header("Depth", "0")
            .send()
            .await
            .unwrap();
        assert_eq!(pf.status(), HttpStatus::MULTI_STATUS);
        let pf_body = pf.text().await.unwrap();
        assert!(
            pf_body.contains("<D:supportedlock>"),
            "缺 supportedlock: {pf_body}"
        );
        assert!(
            pf_body.contains("<D:lockdiscovery><D:activelock>")
                && pf_body.contains("opaquelocktoken:"),
            "缺 lockdiscovery 当前锁: {pf_body}"
        );

        // 没有锁令牌（或错令牌）的写操作必须 423，且不能改动磁盘。
        let blocked = client.put(&file_url).body("blocked").send().await.unwrap();
        assert_eq!(blocked.status(), HttpStatus::LOCKED);
        let wrong = client
            .put(&file_url)
            .header("If", "(<opaquelocktoken:not-the-token>)")
            .body("blocked")
            .send()
            .await
            .unwrap();
        assert_eq!(wrong.status(), HttpStatus::LOCKED);
        assert_eq!(
            std::fs::read_to_string(root.join("hello.txt")).unwrap(),
            "hello world"
        );
        let del_blocked = client.delete(&file_url).send().await.unwrap();
        assert_eq!(del_blocked.status(), HttpStatus::LOCKED);

        // 正确的 If 令牌放行 PUT。
        let ok_write = client
            .put(&file_url)
            .header("If", format!("({lock_token})"))
            .body("locked write")
            .send()
            .await
            .unwrap();
        assert_eq!(ok_write.status(), HttpStatus::NO_CONTENT);
        assert_eq!(
            std::fs::read_to_string(root.join("hello.txt")).unwrap(),
            "locked write"
        );

        // 同一路径不能再拿第二把独占锁；祖先把整棵子树锁住也与文件锁重叠。
        let second = client
            .request(lock_method(), &file_url)
            .header("Depth", "0")
            .body(lockinfo())
            .send()
            .await
            .unwrap();
        assert_eq!(second.status(), HttpStatus::LOCKED, "重复 LOCK 必须冲突");
        let parent = client
            .request(
                lock_method(),
                format!("http://127.0.0.1:{port}/dav/{share_id}/"),
            )
            .header("Depth", "infinity")
            .body(lockinfo())
            .send()
            .await
            .unwrap();
        assert_eq!(parent.status(), HttpStatus::LOCKED, "父目录无限深度锁必须冲突");

        // 空正文 + If 令牌 = 刷新，新租期生效且令牌不变。
        let refreshed = client
            .request(lock_method(), &file_url)
            .header("If", format!("({lock_token})"))
            .header("Timeout", "Second-60")
            .body("")
            .send()
            .await
            .unwrap();
        assert_eq!(refreshed.status(), HttpStatus::OK, "刷新锁应回 200");
        assert_eq!(refreshed.headers().get("timeout").unwrap(), "Second-60");
        let refreshed_body = refreshed.text().await.unwrap();
        assert!(refreshed_body.contains(&lock_token.trim_matches(['<', '>'])));

        // UNLOCK：缺头 400、错令牌 409、正确令牌 204；之后无令牌 PUT 恢复可用。
        let missing = client
            .request(unlock_method(), &file_url)
            .send()
            .await
            .unwrap();
        assert_eq!(missing.status(), HttpStatus::BAD_REQUEST);
        let bad_unlock = client
            .request(unlock_method(), &file_url)
            .header("Lock-Token", "<opaquelocktoken:wrong>")
            .send()
            .await
            .unwrap();
        assert_eq!(bad_unlock.status(), HttpStatus::CONFLICT);
        let unlocked = client
            .request(unlock_method(), &file_url)
            .header("Lock-Token", &lock_token)
            .send()
            .await
            .unwrap();
        assert_eq!(unlocked.status(), HttpStatus::NO_CONTENT);
        let after_unlock = client
            .put(&file_url)
            .body("after unlock")
            .send()
            .await
            .unwrap();
        assert_eq!(after_unlock.status(), HttpStatus::NO_CONTENT);
        assert_eq!(
            std::fs::read_to_string(root.join("hello.txt")).unwrap(),
            "after unlock"
        );

        crate::server::stop_server(&state).await;
        let _ = std::fs::remove_dir_all(root);
    }

    /// 目录无限深度锁覆盖整棵子树；Depth 0 的目录锁不拦子项；LOCK 不存在的路径会像
    /// RFC 4918 那样创建一个空资源；删除目录时锁随子树一起消失。
    #[tokio::test]
    async fn directory_locks_and_lock_created_resources_follow_rfc_4918() {
        let (state, port, root, share_id) = serve(4180).await;
        let client = Client::new();
        let sub_url = format!("http://127.0.0.1:{port}/dav/{share_id}/sub");
        let sub_child = format!("http://127.0.0.1:{port}/dav/{share_id}/sub/new.txt");

        let locked = client
            .request(lock_method(), &sub_url)
            .header("Depth", "infinity")
            .body(lockinfo())
            .send()
            .await
            .unwrap();
        assert_eq!(locked.status(), HttpStatus::OK);
        let token = locked
            .headers()
            .get("lock-token")
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();

        // 无令牌在锁住目录里新建文件 → 423；带令牌 → 201；锁外路径不受影响。
        assert_eq!(
            client.put(&sub_child).body("x").send().await.unwrap().status(),
            HttpStatus::LOCKED
        );
        let inside = client
            .put(&sub_child)
            .header("If", format!("({token})"))
            .body("inside")
            .send()
            .await
            .unwrap();
        assert_eq!(inside.status(), HttpStatus::CREATED);
        let outside = client
            .put(format!("http://127.0.0.1:{port}/dav/{share_id}/outside.txt"))
            .body("out")
            .send()
            .await
            .unwrap();
        assert_eq!(outside.status(), HttpStatus::CREATED);

        // 删除被无限深度锁覆盖的目录：无令牌 423、带令牌 204，且子树上的锁一起清掉。
        assert_eq!(
            client.delete(&sub_url).send().await.unwrap().status(),
            HttpStatus::LOCKED
        );
        let deleted = client
            .delete(&sub_url)
            .header("If", format!("({token})"))
            .send()
            .await
            .unwrap();
        assert_eq!(deleted.status(), HttpStatus::NO_CONTENT);
        assert!(!root.join("sub").exists());
        assert!(
            state.dav_locks.covering(&share_id, "sub").is_empty(),
            "删除目录后其上的锁不应残留"
        );

        // Depth 0 的目录锁只锁目录自身，不拦子项写入。
        let d0_url = format!("http://127.0.0.1:{port}/dav/{share_id}/d0");
        let mkcol = client
            .request(HttpMethod::from_bytes(b"MKCOL").unwrap(), &d0_url)
            .send()
            .await
            .unwrap();
        assert_eq!(mkcol.status(), HttpStatus::CREATED);
        let d0_lock = client
            .request(lock_method(), &d0_url)
            .header("Depth", "0")
            .body(lockinfo())
            .send()
            .await
            .unwrap();
        assert_eq!(d0_lock.status(), HttpStatus::OK);
        let d0_token = d0_lock
            .headers()
            .get("lock-token")
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        let d0_child = client
            .put(format!("http://127.0.0.1:{port}/dav/{share_id}/d0/child.txt"))
            .body("child")
            .send()
            .await
            .unwrap();
        assert_eq!(
            d0_child.status(),
            HttpStatus::CREATED,
            "Depth 0 目录锁不该覆盖子项"
        );
        assert_eq!(
            client
                .request(unlock_method(), &d0_url)
                .header("Lock-Token", &d0_token)
                .send()
                .await
                .unwrap()
                .status(),
            HttpStatus::NO_CONTENT
        );

        // LOCK 一个不存在的路径：201 + 创建空占位文件；带令牌 PUT 后变成正常内容。
        let fresh_url = format!("http://127.0.0.1:{port}/dav/{share_id}/fresh.txt");
        let created = client
            .request(lock_method(), &fresh_url)
            .header("Depth", "0")
            .body(lockinfo())
            .send()
            .await
            .unwrap();
        assert_eq!(created.status(), HttpStatus::CREATED);
        assert!(root.join("fresh.txt").exists());
        assert_eq!(std::fs::metadata(root.join("fresh.txt")).unwrap().len(), 0);
        let fresh_token = created
            .headers()
            .get("lock-token")
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        assert_eq!(
            client.put(&fresh_url).body("blocked").send().await.unwrap().status(),
            HttpStatus::LOCKED
        );
        let put = client
            .put(&fresh_url)
            .header("If", format!("({fresh_token})"))
            .body("fresh data")
            .send()
            .await
            .unwrap();
        assert_eq!(put.status(), HttpStatus::NO_CONTENT);
        assert_eq!(std::fs::read_to_string(root.join("fresh.txt")).unwrap(), "fresh data");

        crate::server::stop_server(&state).await;
        let _ = std::fs::remove_dir_all(root);
    }

    /// MOVE 需要源锁令牌；移动成功后锁跟着资源走，旧路径不再受锁保护。
    #[tokio::test]
    async fn move_requires_lock_token_and_moves_the_lock_with_the_resource() {
        let (state, port, root, share_id) = serve(4190).await;
        let client = Client::new();
        let src_url = format!("http://127.0.0.1:{port}/dav/{share_id}/hello.txt");
        let dst_url = format!("http://127.0.0.1:{port}/dav/{share_id}/moved.txt");

        let locked = client
            .request(lock_method(), &src_url)
            .header("Depth", "0")
            .body(lockinfo())
            .send()
            .await
            .unwrap();
        assert_eq!(locked.status(), HttpStatus::OK);
        let token = locked
            .headers()
            .get("lock-token")
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();

        let move_method = HttpMethod::from_bytes(b"MOVE").unwrap();
        let blocked = client
            .request(move_method.clone(), &src_url)
            .header("Destination", &dst_url)
            .send()
            .await
            .unwrap();
        assert_eq!(blocked.status(), HttpStatus::LOCKED, "MOVE 源被锁时无令牌必须拒");
        assert!(root.join("hello.txt").exists() && !root.join("moved.txt").exists());

        let moved = client
            .request(move_method, &src_url)
            .header("Destination", &dst_url)
            .header("If", format!("({token})"))
            .send()
            .await
            .unwrap();
        assert_eq!(moved.status(), HttpStatus::CREATED);

        // 锁搬到了新路径：新路径无令牌写 423、带令牌可写；旧路径反而不再被锁。
        assert_eq!(
            client.put(&dst_url).body("x").send().await.unwrap().status(),
            HttpStatus::LOCKED
        );
        assert_eq!(
            client
                .put(&dst_url)
                .header("If", format!("({token})"))
                .body("moved write")
                .send()
                .await
                .unwrap()
                .status(),
            HttpStatus::NO_CONTENT
        );
        assert_eq!(
            client.put(&src_url).body("new file").send().await.unwrap().status(),
            HttpStatus::CREATED
        );
        assert_eq!(
            client
                .request(unlock_method(), &dst_url)
                .header("Lock-Token", &token)
                .send()
                .await
                .unwrap()
                .status(),
            HttpStatus::NO_CONTENT
        );

        crate::server::stop_server(&state).await;
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn lock_store_sweeps_expired_locks_and_refuses_overlap() {
        let store = DavLockStore::default();
        let lock = store
            .acquire("s", "a.txt", false, false, None, 60)
            .unwrap();
        assert_eq!(store.covering("s", "a.txt").len(), 1);
        assert_eq!(store.covering("s", "a.txt").len(), 1);
        assert!(
            store.acquire("s", "a.txt", false, false, None, 60).is_err(),
            "同路径第二把独占锁必须冲突"
        );
        assert!(
            store.acquire("s", "", true, true, None, 60).is_err(),
            "父目录无限深度锁与子文件锁重叠"
        );
        // 过期后自动清掉：覆盖查询为空，原令牌也不能再 UNLOCK。
        store.inner.lock()[0].expires_at = Instant::now() - Duration::from_secs(1);
        assert!(store.covering("s", "a.txt").is_empty());
        assert!(!store.unlock("s", "a.txt", &lock.token));
        assert!(store
            .acquire("s", "a.txt", false, false, None, 60)
            .is_ok());
    }

    fn trash_list(state: &Arc<AppState>, share_id: &str, rel: Option<&str>) -> (Vec<crate::share::trash::TrashEntry>, u64, usize) {
        let limits = crate::share::trash::TrashLimits::from_config(&state.config.lock());
        let filter = crate::share::trash::TrashFilter {
            share_id: Some(share_id.to_string()),
            rel_path: rel.map(str::to_string),
        };
        let (entries, bytes, _) = state
            .trash
            .list(&filter, &limits, crate::chat::now_ms() as i64);
        let count = entries.len();
        (entries, bytes, count)
    }

    #[tokio::test]
    async fn trash_snapshots_dav_put_delete_and_move_copy_overwrites() {
        let root = fixture_root();
        let (state, share_id) = local_state_with_share(root.clone());
        let hello = root.join("hello.txt");
        let old_len = std::fs::read(&hello).unwrap().len() as u64;

        // PUT 覆盖已有文件：旧内容留底。
        let resp = write_response(
            &state,
            &Caller::Local,
            &share_id,
            "hello.txt",
            &hello,
            put_request(Body::from("new hello"), None),
        )
        .await
        .unwrap();
        assert_eq!(resp.status(), StatusCode::NO_CONTENT);
        assert_eq!(std::fs::read(&hello).unwrap(), b"new hello");
        let (entries, _, count) = trash_list(&state, &share_id, Some("hello.txt"));
        assert_eq!(count, 1, "PUT 覆盖应留一条快照");
        assert_eq!(entries[0].op, "overwrite");
        assert_eq!(entries[0].size, old_len);
        assert_eq!(entries[0].source, "local");

        // DELETE：每次留底（即使刚才 overwrite 过也不会被合并）。
        let resp = delete_response(
            &state,
            &Caller::Local,
            &share_id,
            "hello.txt",
            &hello,
            &HeaderMap::new(),
        )
        .await
        .unwrap();
        assert_eq!(resp.status(), StatusCode::NO_CONTENT);
        assert!(!hello.exists());
        let (entries, _, count) = trash_list(&state, &share_id, Some("hello.txt"));
        assert_eq!(count, 2);
        assert_eq!(entries[0].op, "delete");
        assert_eq!(entries[0].size, b"new hello".len() as u64);

        // MOVE 覆盖已有目标：只留被覆盖的目标，不动源。
        let dest = root.join("sub").join("nested.txt");
        let before_dest = std::fs::read(&dest).unwrap();
        let src = root.join("moved.txt");
        std::fs::write(&src, b"source content").unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            header::HeaderName::from_static("destination"),
            format!("/dav/{share_id}/sub/nested.txt").parse().unwrap(),
        );
        let resp = move_response(
            &state,
            &Caller::Local,
            &share_id,
            "moved.txt",
            &root,
            &src,
            &headers,
            false,
            true,
            &state.dav_locks,
        )
        .await
        .unwrap();
        assert_eq!(resp.status(), StatusCode::NO_CONTENT);
        assert_eq!(std::fs::read(&dest).unwrap(), b"source content");
        let (entries, _, count) = trash_list(&state, &share_id, Some("sub/nested.txt"));
        assert_eq!(count, 1);
        assert_eq!(entries[0].op, "overwrite");
        assert_eq!(entries[0].size, before_dest.len() as u64);

        // COPY 覆盖已有目标：同样只留被覆盖的目标。
        let dest2 = root.join("copy-target.txt");
        std::fs::write(&dest2, b"old copy target").unwrap();
        let src2 = root.join("copy-src.txt");
        std::fs::write(&src2, b"copy source").unwrap();
        let mut headers2 = HeaderMap::new();
        headers2.insert(
            header::HeaderName::from_static("destination"),
            format!("/dav/{share_id}/copy-target.txt").parse().unwrap(),
        );
        let resp = move_response(
            &state,
            &Caller::Local,
            &share_id,
            "copy-src.txt",
            &root,
            &src2,
            &headers2,
            true,
            true,
            &state.dav_locks,
        )
        .await
        .unwrap();
        assert_eq!(resp.status(), StatusCode::NO_CONTENT);
        assert_eq!(std::fs::read(&dest2).unwrap(), b"copy source");
        assert!(src2.exists(), "COPY 不动源");
        let (entries, _, count) = trash_list(&state, &share_id, Some("copy-target.txt"));
        assert_eq!(count, 1);
        assert_eq!(entries[0].size, b"old copy target".len() as u64);

        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn trash_io_error_blocks_dav_overwrite_and_delete() {
        let root = fixture_root();
        let (state, share_id) = local_state_with_share(root.clone());
        let entries = state.trash.root().join("entries");
        if entries.exists() {
            let _ = std::fs::remove_dir_all(&entries);
        }
        std::fs::create_dir_all(state.trash.root()).unwrap();
        std::fs::write(&entries, b"block").unwrap();
        let hello = root.join("hello.txt");

        let err = write_response(
            &state,
            &Caller::Local,
            &share_id,
            "hello.txt",
            &hello,
            put_request(Body::from("new"), None),
        )
        .await
        .unwrap_err();
        assert_eq!(err.0, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(std::fs::read(&hello).unwrap(), b"hello world", "快照失败不得覆盖");

        let err = delete_response(
            &state,
            &Caller::Local,
            &share_id,
            "hello.txt",
            &hello,
            &HeaderMap::new(),
        )
        .await
        .unwrap_err();
        assert_eq!(err.0, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(std::fs::read(&hello).unwrap(), b"hello world", "快照失败不得删除");

        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn trash_records_peer_actor_and_dav_source() {
        let root = fixture_root();
        let (state, share_id) = local_state_with_share(root.clone());
        let hello = root.join("hello.txt");
        let resp = delete_response(
            &state,
            &Caller::Peer("peer-9".into()),
            &share_id,
            "hello.txt",
            &hello,
            &HeaderMap::new(),
        )
        .await
        .unwrap();
        assert_eq!(resp.status(), StatusCode::NO_CONTENT);
        let (entries, _, count) = trash_list(&state, &share_id, Some("hello.txt"));
        assert_eq!(count, 1);
        assert_eq!(entries[0].actor_id, "peer-9");
        assert_eq!(entries[0].source, "dav");
        let _ = std::fs::remove_dir_all(root);
    }
}
