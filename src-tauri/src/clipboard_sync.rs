//! 长连接设备之间的**剪贴板同步**。
//!
//! 设计约束：
//! - 只对已配对且**长连接在线**的 OrbDrop 设备生效；LocalSend / 群发没有单台对端，不参与。
//! - 开启需要对方同意（60 秒申请单，与长连接请求同一种体验）；同意后按设备持久化，
//!   任一方关闭都会同步撤销。
//! - **只同步当前这一份**文本或图片：不落盘、不写历史、不写日志正文。
//! - 文本上限 256 KiB；图片上限 8 MiB，超过时先缩放，无透明通道再转 JPEG（质量 85），
//!   仍超限则跳过（不阻塞长连接）。
//! - 与系统里其它剪贴板工具共存：最近的已发送/已写入/已观察到的内容哈希（内存，15 秒）
//!   防止回环；写入远端内容后立刻重读剪贴板作为基线；本机刚变化时优先本机（local wins）；
//!   轮询间隔 350ms（移动端 650ms），图片最短 1 秒发送一次。**不依赖**私有剪贴板标记，
//!   所以其它工具剥离标记也不会绕开去重。
//!
//! 协议走现有 WS 长连接（`WsEvent::ClipboardSync*`）：
//! `Request → Response`；链路建立时双方各发一次 `State` 对账；关闭方发 `State(false)`；
//! 内容走 `Data`（最新一份，尽力而为，不排队、不补发）。

use std::collections::{HashMap, VecDeque};
use std::io::Cursor;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine;
use parking_lot::Mutex;
use serde::Serialize;
use sha2::{Digest, Sha256};
use tracing::{debug, info, warn};

use crate::clipboard::{self, ClipContent};
use crate::state::AppState;
use crate::ws;
use crate::ws::events::{ui, WsEvent};

/// 申请单在对方屏幕上停多久。
pub const REQUEST_TTL: Duration = Duration::from_secs(60);
/// 发起方等回执的兜底时限。
const OUTGOING_TTL: Duration = Duration::from_secs(70);
/// 文本大小的硬上限（UTF-8 字节）。
pub const MAX_TEXT_BYTES: usize = 256 * 1024;
/// 图片编码后的硬上限（8 MiB；与聊天图片上限同一档）。
pub const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;
/// 图片解码上限（防解压炸弹）；超过的剪贴板图片不同步。
const MAX_IMAGE_DIM: u32 = 8192;
const MAX_IMAGE_PIXELS: u64 = 40_000_000;
/// 用来防回环的最近内容哈希保留多久。
const RECENT_TTL: Duration = Duration::from_secs(15);
const RECENT_MAX: usize = 48;
/// 桌面轮询间隔 / 移动端轮询间隔。
#[cfg(mobile)]
const POLL_INTERVAL: Duration = Duration::from_millis(650);
#[cfg(not(mobile))]
const POLL_INTERVAL: Duration = Duration::from_millis(350);
/// 剪贴板图片发送的最短间隔（连续截图不会把链路灌满）。
const IMAGE_SEND_INTERVAL: Duration = Duration::from_secs(1);

/// 给前端的状态快照；缺省（不在表里）= `off`。
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PeerSyncState {
    pub peer_id: String,
    /// `requesting` | `incoming` | `on`
    pub state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

#[derive(Clone)]
struct PendingIncoming {
    request_id: String,
    peer_id: String,
    peer_name: String,
}

struct OutgoingRequest {
    peer_id: String,
    peer_name: String,
    started: Instant,
}

struct Runtime {
    /// 有无连接可同步的基线。第一次看到可用设备时只记基线，不发送旧剪贴板。
    armed: bool,
    last_sig: Option<String>,
    recent: VecDeque<(String, Instant)>,
    last_image_sent: Option<Instant>,
    /// 收到远端图片后短暂不把本机剪贴板的「新图」再广播（别的同步工具可能立刻重编码写回，
    /// 像素哈希会变；没有这一档会在两套工具之间来回抖）。
    ignore_image_until: Option<Instant>,
}

impl Default for Runtime {
    fn default() -> Self {
        Self {
            armed: false,
            last_sig: None,
            recent: VecDeque::new(),
            last_image_sent: None,
            ignore_image_until: None,
        }
    }
}

pub struct ClipboardSyncState {
    incoming: Mutex<Vec<PendingIncoming>>,
    outgoing: Mutex<HashMap<String, OutgoingRequest>>,
    runtime: Mutex<Runtime>,
    watcher_started: AtomicBool,
}

/// 安卓只有前台应用能读剪贴板（Android 10+）。后台时不再每 650ms 调一次原生读取，
/// 避免系统每拍都记一条 `ClipboardService: Denying …`，也省电；桌面写过来的内容照常写入。
#[cfg(mobile)]
static MOBILE_FOREGROUND: AtomicBool = AtomicBool::new(true);

#[cfg(mobile)]
pub fn set_mobile_foreground(foreground: bool) {
    MOBILE_FOREGROUND.store(foreground, Ordering::Relaxed);
}

#[cfg(mobile)]
fn mobile_foreground() -> bool {
    MOBILE_FOREGROUND.load(Ordering::Relaxed)
}

impl Default for ClipboardSyncState {
    fn default() -> Self {
        Self {
            incoming: Mutex::new(Vec::new()),
            outgoing: Mutex::new(HashMap::new()),
            runtime: Mutex::new(Runtime::default()),
            watcher_started: AtomicBool::new(false),
        }
    }
}

impl ClipboardSyncState {
    pub fn new() -> Self {
        Self::default()
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn normalize_text_for_hash(text: &str) -> String {
    // Windows 剪贴板的换行可能从 \n 变成 \r\n；只用于去重，不改写实际同步的文本。
    text.replace("\r\n", "\n").replace('\r', "\n")
}

fn text_sig(text: &str) -> String {
    format!("T:{}", sha256_hex(normalize_text_for_hash(text).as_bytes()))
}

fn image_sig(width: u32, height: u32, rgba: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(width.to_le_bytes());
    h.update(height.to_le_bytes());
    h.update(rgba);
    let digest = h.finalize();
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("I:{hex}")
}

fn sig_of_content(content: &ClipContent) -> String {
    match content {
        ClipContent::Text(t) => text_sig(t),
        ClipContent::Image {
            width,
            height,
            rgba,
        } => image_sig(*width, *height, rgba),
    }
}

fn prune_recent(rt: &mut Runtime, now: Instant) {
    while rt
        .recent
        .front()
        .is_some_and(|(_, at)| now.duration_since(*at) > RECENT_TTL)
    {
        rt.recent.pop_front();
    }
    while rt.recent.len() > RECENT_MAX {
        rt.recent.pop_front();
    }
}

fn recent_contains(rt: &Runtime, sig: &str) -> bool {
    rt.recent.iter().any(|(s, _)| s == sig)
}

fn remember(rt: &mut Runtime, sig: &str, now: Instant) {
    rt.recent.retain(|(s, _)| s != sig);
    rt.recent.push_back((sig.to_string(), now));
    prune_recent(rt, now);
}

pub fn emit_changed(state: &AppState) {
    ws::emit_ui(state, ui::CLIPBOARD_CHANGED, &serde_json::json!({}));
}

fn enabled_in_config(state: &AppState, peer_id: &str) -> bool {
    state.config.lock().clipboard_sync_enabled(peer_id)
}

fn set_enabled(state: &AppState, peer_id: &str, enabled: bool) -> bool {
    let changed = {
        let mut config = state.config.lock();
        let changed = config.set_clipboard_sync(peer_id, enabled);
        if changed {
            if let Err(e) = crate::config::save_config_at(&state.config_path, &config) {
                warn!(%peer_id, error = %e, "剪贴板同步同意落盘失败");
            }
        }
        changed
    };
    if changed {
        if enabled {
            // 重新开启后只同步“开启之后的新变化”：下一次看到剪贴板只记基线，不把旧内容发过去。
            let mut rt = state.clipboard_sync.runtime.lock();
            rt.armed = false;
            rt.last_sig = None;
        }
        emit_changed(state);
    }
    changed
}

/// 当前已同意且链路在线的设备。
fn active_peers(state: &AppState) -> Vec<String> {
    let ids = state.config.lock().clipboard_sync_peers.clone();
    ids.into_iter()
        .filter(|id| {
            !state.is_blocked(id) && state.is_paired(id) && state.ws.has_connection(id)
        })
        .collect()
}

/// 前端快照：只包含非 `off` 的设备（其余按 `off` 处理）。
pub fn snapshot(state: &Arc<AppState>) -> Vec<PeerSyncState> {
    let enabled: Vec<String> = state.config.lock().clipboard_sync_peers.clone();
    let incoming = state.clipboard_sync.incoming.lock().clone();
    let outgoing: HashMap<String, OutgoingRequest> = state
        .clipboard_sync
        .outgoing
        .lock()
        .iter()
        .map(|(id, req)| (id.clone(), OutgoingRequest {
            peer_id: req.peer_id.clone(),
            peer_name: req.peer_name.clone(),
            started: req.started,
        }))
        .collect();
    let mut out: HashMap<String, PeerSyncState> = HashMap::new();
    for id in enabled {
        if !id.is_empty() {
            out.insert(
                id.clone(),
                PeerSyncState {
                    peer_id: id,
                    state: "on".into(),
                    request_id: None,
                },
            );
        }
    }
    for (request_id, req) in &outgoing {
        out.entry(req.peer_id.clone()).or_insert(PeerSyncState {
            peer_id: req.peer_id.clone(),
            state: "requesting".into(),
            request_id: Some(request_id.clone()),
        });
    }
    for req in &incoming {
        out.insert(
            req.peer_id.clone(),
            PeerSyncState {
                peer_id: req.peer_id.clone(),
                state: "incoming".into(),
                request_id: Some(req.request_id.clone()),
            },
        );
    }
    let mut list: Vec<PeerSyncState> = out.into_values().collect();
    list.sort_by(|a, b| a.peer_id.cmp(&b.peer_id));
    list
}

fn peer_name(state: &AppState, peer_id: &str) -> String {
    state
        .get_peer(peer_id)
        .map(|p| p.name)
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| peer_id.to_string())
}

/// 本机发起申请（只在长连接在线时可用）。
pub fn request(state: &Arc<AppState>, peer_id: &str) -> Result<(), String> {
    let peer = state
        .get_peer(peer_id)
        .ok_or_else(|| "设备不存在".to_string())?;
    if !peer.paired {
        return Err(format!("还没有与「{}」配对", peer.name));
    }
    if state.is_blocked(peer_id) {
        return Err("这台设备已被拉黑".into());
    }
    if !state.ws.has_connection(peer_id) {
        return Err("只有长连接在线的设备才能申请剪贴板同步".into());
    }
    if enabled_in_config(state, peer_id) {
        return Ok(());
    }
    if state
        .clipboard_sync
        .outgoing
        .lock()
        .values()
        .any(|r| r.peer_id == peer_id)
    {
        return Ok(());
    }
    if state
        .clipboard_sync
        .incoming
        .lock()
        .iter()
        .any(|r| r.peer_id == peer_id)
    {
        return Err("对方已经发起剪贴板同步申请，请在通知里处理".into());
    }
    let request_id = uuid::Uuid::new_v4().to_string();
    state.clipboard_sync.outgoing.lock().insert(
        request_id.clone(),
        OutgoingRequest {
            peer_id: peer_id.to_string(),
            peer_name: peer.name.clone(),
            started: Instant::now(),
        },
    );
    emit_changed(state);
    if !state.ws.send(
        peer_id,
        WsEvent::ClipboardSyncRequest {
            request_id: request_id.clone(),
        },
    ) {
        state.clipboard_sync.outgoing.lock().remove(&request_id);
        emit_changed(state);
        return Err("设备不在线，申请没发出去".into());
    }
    schedule_outgoing_timeout(state, request_id, peer_id.to_string());
    Ok(())
}

fn schedule_outgoing_timeout(state: &Arc<AppState>, request_id: String, peer_id: String) {
    let st = state.clone();
    crate::task::spawn("clipboard sync request timeout", async move {
        tokio::time::sleep(OUTGOING_TTL).await;
        let removed = st
            .clipboard_sync
            .outgoing
            .lock()
            .get(&request_id)
            .is_some_and(|r| r.peer_id == peer_id);
        if !removed {
            return;
        }
        // 再确认一次没有刚被处理：take 掉后发结果。
        let req = st.clipboard_sync.outgoing.lock().remove(&request_id);
        if let Some(req) = req.filter(|r| r.peer_id == peer_id) {
            emit_changed(&st);
            ws::emit_ui(
                &st,
                ui::CLIPBOARD_REQUEST_RESULT,
                &serde_json::json!({
                    "requestId": request_id,
                    "peerId": req.peer_id,
                    "outcome": "denied",
                    "reason": "超时未处理",
                }),
            );
            let _ = st.ws.send(
                &peer_id,
                WsEvent::ClipboardSyncResponse {
                    request_id,
                    accepted: false,
                    reason: Some("对方未处理".into()),
                },
            );
        }
    });
}

fn schedule_incoming_timeout(state: &Arc<AppState>, request_id: String, peer_id: String) {
    let st = state.clone();
    crate::task::spawn("clipboard sync incoming timeout", async move {
        tokio::time::sleep(REQUEST_TTL).await;
        let Some(pos) = st
            .clipboard_sync
            .incoming
            .lock()
            .iter()
            .position(|r| r.request_id == request_id)
        else {
            return;
        };
        let req = {
            let mut list = st.clipboard_sync.incoming.lock();
            let Some(pos2) = list.iter().position(|r| r.request_id == request_id) else {
                return;
            };
            list.remove(pos2)
        };
        let _ = pos;
        emit_changed(&st);
        ws::emit_ui(
            &st,
            ui::CLIPBOARD_REQUEST_CLOSED,
            &serde_json::json!({
                "requestId": req.request_id,
                "reason": "超时未处理",
            }),
        );
        let _ = st.ws.send(
            &peer_id,
            WsEvent::ClipboardSyncResponse {
                request_id: req.request_id,
                accepted: false,
                reason: Some("超时未处理".into()),
            },
        );
    });
}

pub fn accept(state: &Arc<AppState>, request_id: &str) -> Result<String, String> {
    let req = {
        let mut list = state.clipboard_sync.incoming.lock();
        let pos = list
            .iter()
            .position(|r| r.request_id == request_id)
            .ok_or_else(|| "剪贴板同步申请不存在或已作废".to_string())?;
        list.remove(pos)
    };
    if !state.is_paired(&req.peer_id) || !state.ws.has_connection(&req.peer_id) {
        emit_changed(state);
        return Err(format!("「{}」已不在线，申请未生效", req.peer_name));
    }
    set_enabled(state, &req.peer_id, true);
    let _ = state.ws.send(
        &req.peer_id,
        WsEvent::ClipboardSyncResponse {
            request_id: request_id.to_string(),
            accepted: true,
            reason: None,
        },
    );
    let _ = state.ws.send(
        &req.peer_id,
        WsEvent::ClipboardSyncState { enabled: true },
    );
    emit_changed(state);
    info!(peer_id = %req.peer_id, request_id, "clipboard sync accepted");
    Ok(req.peer_name)
}

pub fn reject(state: &Arc<AppState>, request_id: &str) {
    let req = {
        let mut list = state.clipboard_sync.incoming.lock();
        let Some(pos) = list.iter().position(|r| r.request_id == request_id) else {
            return;
        };
        list.remove(pos)
    };
    close_incoming_locally(state, &req, "对方拒绝了剪贴板同步申请", true);
}

fn close_incoming_locally(
    state: &AppState,
    req: &PendingIncoming,
    reason: &str,
    notify_peer: bool,
) {
    emit_changed(state);
    ws::emit_ui(
        state,
        ui::CLIPBOARD_REQUEST_CLOSED,
        &serde_json::json!({ "requestId": req.request_id, "reason": reason }),
    );
    if notify_peer {
        let _ = state.ws.send(
            &req.peer_id,
            WsEvent::ClipboardSyncResponse {
                request_id: req.request_id.clone(),
                accepted: false,
                reason: Some(reason.to_string()),
            },
        );
    }
}

/// 本机取消自己发出的申请。
pub fn cancel(state: &Arc<AppState>, peer_id: &str) -> Result<(), String> {
    let request_id = {
        let mut outgoing = state.clipboard_sync.outgoing.lock();
        let found = outgoing
            .iter()
            .find(|(_, r)| r.peer_id == peer_id)
            .map(|(id, _)| id.clone());
        if let Some(id) = &found {
            outgoing.remove(id);
        }
        found
    };
    if let Some(id) = request_id {
        let _ = state.ws.send(
            peer_id,
            WsEvent::ClipboardSyncResponse {
                request_id: id,
                accepted: false,
                reason: Some("对方已取消".into()),
            },
        );
        emit_changed(state);
    }
    Ok(())
}

/// 本机关闭与某台设备的剪贴板同步（也用于设置页管理）。
pub fn disable(state: &AppState, peer_id: &str) {
    set_enabled(state, peer_id, false);
    let removed_outgoing: Vec<String> = {
        let mut outgoing = state.clipboard_sync.outgoing.lock();
        let ids: Vec<String> = outgoing
            .iter()
            .filter(|(_, r)| r.peer_id == peer_id)
            .map(|(id, _)| id.clone())
            .collect();
        for id in &ids {
            outgoing.remove(id);
        }
        ids
    };
    for id in removed_outgoing {
        let _ = state.ws.send(
            peer_id,
            WsEvent::ClipboardSyncResponse {
                request_id: id,
                accepted: false,
                reason: Some("对方关闭了同步".into()),
            },
        );
    }
    let incoming_removed: Vec<PendingIncoming> = {
        let mut list = state.clipboard_sync.incoming.lock();
        let (hit, rest): (Vec<_>, Vec<_>) = list.drain(..).partition(|r| r.peer_id == peer_id);
        *list = rest;
        hit
    };
    for req in incoming_removed {
        ws::emit_ui(
            state,
            ui::CLIPBOARD_REQUEST_CLOSED,
            &serde_json::json!({ "requestId": req.request_id, "reason": "已关闭剪贴板同步" }),
        );
        let _ = state.ws.send(
            peer_id,
            WsEvent::ClipboardSyncResponse {
                request_id: req.request_id,
                accepted: false,
                reason: Some("对方关闭了同步".into()),
            },
        );
    }
    let _ = state.ws.send(
        peer_id,
        WsEvent::ClipboardSyncState { enabled: false },
    );
    emit_changed(state);
}

pub fn forget_peer(state: &AppState, peer_id: &str) {
    set_enabled(state, peer_id, false);
    let removed_outgoing: Vec<String> = {
        let mut outgoing = state.clipboard_sync.outgoing.lock();
        let ids: Vec<String> = outgoing
            .iter()
            .filter(|(_, r)| r.peer_id == peer_id)
            .map(|(id, _)| id.clone())
            .collect();
        for id in &ids {
            outgoing.remove(id);
        }
        ids
    };
    for id in removed_outgoing {
        ws::emit_ui(
            state,
            ui::CLIPBOARD_REQUEST_RESULT,
            &serde_json::json!({
                "requestId": id,
                "peerId": peer_id,
                "outcome": "denied",
                "reason": "设备已移除",
            }),
        );
    }
    let incoming: Vec<PendingIncoming> = {
        let mut list = state.clipboard_sync.incoming.lock();
        let (hit, rest): (Vec<_>, Vec<_>) = list.drain(..).partition(|r| r.peer_id == peer_id);
        *list = rest;
        hit
    };
    for req in incoming {
        close_incoming_locally(state, &req, "设备已移除", false);
    }
    emit_changed(state);
}

pub fn on_link_up(state: &AppState, peer_id: &str) {
    let enabled = enabled_in_config(state, peer_id);
    let _ = state.ws.send(
        peer_id,
        WsEvent::ClipboardSyncState { enabled },
    );
}

pub fn on_link_down(state: &AppState, peer_id: &str) {
    let outgoing: Vec<String> = {
        let mut outgoing = state.clipboard_sync.outgoing.lock();
        let ids: Vec<String> = outgoing
            .iter()
            .filter(|(_, r)| r.peer_id == peer_id)
            .map(|(id, _)| id.clone())
            .collect();
        for id in &ids {
            outgoing.remove(id);
        }
        ids
    };
    for id in outgoing {
        emit_changed(state);
        ws::emit_ui(
            state,
            ui::CLIPBOARD_REQUEST_RESULT,
            &serde_json::json!({
                "requestId": id,
                "peerId": peer_id,
                "outcome": "denied",
                "reason": "连接已断开",
            }),
        );
    }
    let incoming: Vec<PendingIncoming> = {
        let mut list = state.clipboard_sync.incoming.lock();
        let (hit, rest): (Vec<_>, Vec<_>) = list.drain(..).partition(|r| r.peer_id == peer_id);
        *list = rest;
        hit
    };
    for req in incoming {
        close_incoming_locally(state, &req, "连接已断开", false);
    }
    // 所有已开启的长连接都断了才重置基线（若还有别的在线设备，下一次剪贴板变化照常发它）。
    if active_peers(state).is_empty() {
        let mut rt = state.clipboard_sync.runtime.lock();
        rt.armed = false;
        rt.last_sig = None;
        drop(rt);
    }
    emit_changed(state);
}

// ---------------------------------------------------------------------------
// 入站事件
// ---------------------------------------------------------------------------

const MAX_INCOMING: usize = 16;

pub async fn handle_request(state: &Arc<AppState>, peer_id: &str, request_id: &str) {
    if request_id.trim().is_empty() || request_id.len() > 128 {
        return;
    }
    if !state.is_paired(peer_id)
        || state.is_blocked(peer_id)
        || !state.ws.has_connection(peer_id)
    {
        let _ = state.ws.send(
            peer_id,
            WsEvent::ClipboardSyncResponse {
                request_id: request_id.to_string(),
                accepted: false,
                reason: Some("当前设备不能开启剪贴板同步".into()),
            },
        );
        return;
    }
    if enabled_in_config(state, peer_id) {
        let _ = state.ws.send(
            peer_id,
            WsEvent::ClipboardSyncResponse {
                request_id: request_id.to_string(),
                accepted: true,
                reason: None,
            },
        );
        return;
    }
    // 双方同时点申请：自动接受对方这条，另做一条本机同意的记录，避免两边互相等。
    let glare = state
        .clipboard_sync
        .outgoing
        .lock()
        .iter()
        .find(|(_, r)| r.peer_id == peer_id)
        .map(|(id, _)| id.clone());
    if let Some(own_id) = glare {
        state.clipboard_sync.outgoing.lock().remove(&own_id);
        set_enabled(state, peer_id, true);
        let _ = state.ws.send(
            peer_id,
            WsEvent::ClipboardSyncResponse {
                request_id: request_id.to_string(),
                accepted: true,
                reason: None,
            },
        );
        let _ = state.ws.send(peer_id, WsEvent::ClipboardSyncState { enabled: true });
        emit_changed(state);
        if !own_id.is_empty() {
            emit_request_result(state, &own_id, peer_id, "granted", "");
        }
        return;
    }
    {
        let mut list = state.clipboard_sync.incoming.lock();
        if list.iter().any(|r| r.request_id == request_id) {
            return;
        }
        if list.len() >= MAX_INCOMING {
            drop(list);
            let _ = state.ws.send(
                peer_id,
                WsEvent::ClipboardSyncResponse {
                    request_id: request_id.to_string(),
                    accepted: false,
                    reason: Some("本机待处理的同步申请已满".into()),
                },
            );
            return;
        }
        list.push(PendingIncoming {
            request_id: request_id.to_string(),
            peer_id: peer_id.to_string(),
            peer_name: peer_name(state, peer_id),
        });
    }
    emit_changed(state);
    ws::emit_ui(
        state,
        ui::CLIPBOARD_REQUEST,
        &serde_json::json!({
            "requestId": request_id,
            "peerId": peer_id,
            "peerName": peer_name(state, peer_id),
        }),
    );
    schedule_incoming_timeout(state, request_id.to_string(), peer_id.to_string());
}

fn emit_request_result(
    state: &Arc<AppState>,
    request_id: &str,
    peer_id: &str,
    outcome: &str,
    reason: &str,
) {
    ws::emit_ui(
        state,
        ui::CLIPBOARD_REQUEST_RESULT,
        &serde_json::json!({
            "requestId": request_id,
            "peerId": peer_id,
            "outcome": outcome,
            "reason": reason,
        }),
    );
}

fn close_incoming_by_id(state: &Arc<AppState>, peer_id: &str, request_id: &str, reason: &str) {
    let req = {
        let mut list = state.clipboard_sync.incoming.lock();
        let pos = list
            .iter()
            .position(|r| r.request_id == request_id && r.peer_id == peer_id);
        pos.map(|p| list.remove(p))
    };
    if let Some(req) = req {
        close_incoming_locally(state, &req, reason, false);
    }
}

pub async fn handle_response(
    state: &Arc<AppState>,
    peer_id: &str,
    request_id: &str,
    accepted: bool,
    reason: Option<String>,
) {
    let req = {
        let mut outgoing = state.clipboard_sync.outgoing.lock();
        let matches = outgoing
            .get(request_id)
            .is_some_and(|r| r.peer_id == peer_id);
        if matches {
            outgoing.remove(request_id)
        } else {
            None
        }
    };
    let Some(req) = req else {
        // 不是我们发出的申请（很可能是对方取消了自己刚发来的申请）。
        if !accepted {
            close_incoming_by_id(
                state,
                peer_id,
                request_id,
                reason.as_deref().unwrap_or("对方取消了申请"),
            );
        }
        return;
    };
    if accepted {
        set_enabled(state, &req.peer_id, true);
        emit_changed(state);
        emit_request_result(state, request_id, &req.peer_id, "granted", "");
        info!(peer_id = %req.peer_id, request_id, "clipboard sync granted by peer");
    } else {
        emit_changed(state);
        let why = reason.unwrap_or_else(|| "对方拒绝".into());
        emit_request_result(state, request_id, &req.peer_id, "denied", &why);
    }
}

pub async fn handle_state(state: &Arc<AppState>, peer_id: &str, enabled: bool) {
    if enabled {
        if !enabled_in_config(state, peer_id) {
            // 对方以为还开着，本机没有同意记录：回一份 false，让对方也清掉，避免单向同步。
            let _ = state.ws.send(peer_id, WsEvent::ClipboardSyncState { enabled: false });
        }
        return;
    }
    let had = enabled_in_config(state, peer_id);
    if had {
        set_enabled(state, peer_id, false);
        info!(%peer_id, "peer disabled clipboard sync");
    }
    // 对端关闭时，本机对它的待处理申请全部作废。
    let outgoing_removed: Vec<String> = {
        let mut outgoing = state.clipboard_sync.outgoing.lock();
        let ids: Vec<String> = outgoing
            .iter()
            .filter(|(_, r)| r.peer_id == peer_id)
            .map(|(id, _)| id.clone())
            .collect();
        for id in &ids {
            outgoing.remove(id);
        }
        ids
    };
    for id in &outgoing_removed {
        emit_request_result(state, id, peer_id, "denied", "对方关闭了剪贴板同步");
    }
    let incoming: Vec<PendingIncoming> = {
        let mut list = state.clipboard_sync.incoming.lock();
        let (hit, rest): (Vec<_>, Vec<_>) = list.drain(..).partition(|r| r.peer_id == peer_id);
        *list = rest;
        hit
    };
    for req in incoming {
        close_incoming_locally(state, &req, "对方关闭了剪贴板同步", false);
    }
    if had || !outgoing_removed.is_empty() {
        emit_changed(state);
    }
}

pub async fn handle_data(
    state: &Arc<AppState>,
    peer_id: &str,
    _id: &str,
    kind: &str,
    text: Option<String>,
    mime: Option<String>,
    data: Option<String>,
) {
    if !enabled_in_config(state, peer_id)
        || !state.is_paired(peer_id)
        || !state.ws.has_connection(peer_id)
        || state.is_blocked(peer_id)
    {
        return;
    }
    let content = match kind {
        "text" => {
            let Some(text) = text else { return };
            if text.is_empty() || text.len() > MAX_TEXT_BYTES {
                return;
            }
            ClipContent::Text(text)
        }
        "image" => {
            let Some(b64) = data else { return };
            let Some(mime) = mime else { return };
            if !matches!(mime.as_str(), "image/png" | "image/jpeg") {
                return;
            }
            // base64 上限：8 MiB 原文约 11.2 MiB。
            if b64.len() > (MAX_IMAGE_BYTES / 3 + 1) * 4 + 8 {
                return;
            }
            let decoded = tokio::task::spawn_blocking(move || decode_image_base64(&b64))
                .await
                .unwrap_or_else(|_| Err("图片解码线程失败".into()));
            let Ok((width, height, rgba)) = decoded else {
                debug!(%peer_id, "clipboard sync image rejected");
                return;
            };
            ClipContent::Image {
                width,
                height,
                rgba,
            }
        }
        _ => return,
    };
    let sig = sig_of_content(&content);
    // 注意：这一段在 async 任务里（WS 会话），安卓的 `run_mobile_plugin_async` 只能 await，
    // 不能像以前那样用 `run_blocking` 把负责读 WS 的 Tokio worker 堵死。
    let current = clipboard::read_now_async().await.ok().flatten();
    let current_sig = current.as_ref().map(sig_of_content);
    let now = Instant::now();
    {
        let mut rt = state.clipboard_sync.runtime.lock();
        prune_recent(&mut rt, now);
        if recent_contains(&rt, &sig) || current_sig.as_deref() == Some(sig.as_str()) {
            return;
        }
        // 用户/别的工具刚刚改了本机剪贴板：本机更新，优先保留本机这一份。
        if rt.armed
            && current_sig.is_some()
            && current_sig != rt.last_sig
            && !recent_contains(&rt, current_sig.as_deref().unwrap_or(""))
        {
            // 本机先变了：保留本机这份。不要改 `last_sig`，让 watcher 下一拍把它广播出去。
            return;
        }
    }
    let write = match &content {
        ClipContent::Text(t) => clipboard::write_text_async(t).await,
        ClipContent::Image {
            width,
            height,
            rgba,
        } => clipboard::write_image_rgba_async(*width, *height, rgba).await,
    };
    if let Err(e) = write {
        warn!(%peer_id, error = %e, "write synced clipboard failed");
        return;
    }
    // 写完后立刻重读一次，把真实落地内容作为基线，防止 watcher 把自己写的内容再广播回去。
    let after = clipboard::read_now_async().await.ok().flatten();
    let after_sig = after.as_ref().map(sig_of_content);
    {
        let mut rt = state.clipboard_sync.runtime.lock();
        rt.armed = true;
        rt.last_sig = after_sig.or_else(|| Some(sig.clone()));
        remember(&mut rt, &sig, now);
        if let Some(a) = rt.last_sig.clone() {
            remember(&mut rt, &a, now);
        }
        if matches!(content, ClipContent::Image { .. }) {
            rt.ignore_image_until = Some(now + Duration::from_millis(1000));
        }
    }
    info!(%peer_id, kind = kind, "clipboard sync applied");
}

fn decode_image_base64(b64: &str) -> Result<(u32, u32, Vec<u8>), String> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64.as_bytes())
        .map_err(|e| format!("base64: {e}"))?;
    if bytes.is_empty() || bytes.len() > MAX_IMAGE_BYTES {
        return Err("图片超出大小限制".into());
    }
    let format = image::guess_format(&bytes).map_err(|e| format!("format: {e}"))?;
    if !matches!(format, image::ImageFormat::Png | image::ImageFormat::Jpeg) {
        return Err("图片格式不支持".into());
    }
    let mut reader = image::ImageReader::new(Cursor::new(&bytes));
    reader.set_format(format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIM);
    limits.max_image_height = Some(MAX_IMAGE_DIM);
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    let img = reader.decode().map_err(|e| format!("decode: {e}"))?.to_rgba8();
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 || w as u64 * h as u64 > MAX_IMAGE_PIXELS {
        return Err("图片尺寸超出限制".into());
    }
    Ok((w, h, img.into_raw()))
}

#[derive(Debug, Clone)]
pub struct EncodedClipImage {
    pub mime: &'static str,
    pub bytes: Vec<u8>,
}

fn encode_png(img: &image::RgbaImage) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let enc = image::codecs::png::PngEncoder::new_with_quality(
        &mut out,
        image::codecs::png::CompressionType::Fast,
        image::codecs::png::FilterType::Adaptive,
    );
    image::ImageEncoder::write_image(
        enc,
        img.as_raw(),
        img.width(),
        img.height(),
        image::ExtendedColorType::Rgba8,
    )
    .map_err(|e| format!("png encode: {e}"))?;
    Ok(out)
}

fn encode_jpeg(img: &image::RgbaImage) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let rgb = image::DynamicImage::ImageRgba8(img.clone()).to_rgb8();
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 85);
    enc.encode_image(&rgb).map_err(|e| format!("jpeg encode: {e}"))?;
    Ok(out)
}

fn has_alpha(img: &image::RgbaImage) -> bool {
    img.as_raw().chunks_exact(4).any(|p| p[3] < 250)
}

fn resize_to_long_side(img: &image::RgbaImage, long: u32) -> image::RgbaImage {
    let (w, h) = img.dimensions();
    let max = w.max(h);
    if max <= long {
        return img.clone();
    }
    let scale = long as f64 / max as f64;
    let nw = ((w as f64 * scale).round() as u32).max(1);
    let nh = ((h as f64 * scale).round() as u32).max(1);
    image::imageops::resize(img, nw, nh, image::imageops::FilterType::CatmullRom)
}

/// 把剪贴板图片压到 8 MiB 以内：PNG 优先；超限后缩放，无透明通道再转 JPEG 85。
pub fn encode_clip_image(width: u32, height: u32, rgba: &[u8]) -> Option<EncodedClipImage> {
    if width == 0 || height == 0 || width > MAX_IMAGE_DIM || height > MAX_IMAGE_DIM {
        return None;
    }
    if width as u64 * height as u64 > MAX_IMAGE_PIXELS {
        return None;
    }
    let img = image::RgbaImage::from_raw(width, height, rgba.to_vec())?;
    let alpha = has_alpha(&img);
    // 超大截图不要一上来就按 8K 编 PNG（会白占 CPU/内存）；先收一档到 4096 再逐级降。
    let mut candidate = resize_to_long_side(&img, 4096);
    for long in [4096, 2560, 1920, 1280, 960] {
        if long < 4096 {
            candidate = resize_to_long_side(&img, long);
        }
        if !alpha {
            let jpg = encode_jpeg(&candidate).ok();
            if let Some(bytes) = jpg.as_ref().filter(|b| b.len() <= MAX_IMAGE_BYTES) {
                // 原图 PNG 不超限时仍保留 PNG；只有 PNG 超限才用 JPEG。
                let png = encode_png(&candidate).ok();
                if let Some(p) = png.filter(|p| p.len() <= MAX_IMAGE_BYTES) {
                    return Some(EncodedClipImage {
                        mime: "image/png",
                        bytes: p,
                    });
                }
                return Some(EncodedClipImage {
                    mime: "image/jpeg",
                    bytes: bytes.clone(),
                });
            }
        } else if let Ok(png) = encode_png(&candidate) {
            if png.len() <= MAX_IMAGE_BYTES {
                return Some(EncodedClipImage {
                    mime: "image/png",
                    bytes: png,
                });
            }
        }
    }
    None
}

/// 把一个剪贴板内容打包成 WS 事件；超限/编码失败返回 `None`。
pub fn payload_for_content(content: &ClipContent) -> Option<WsEvent> {
    let id = uuid::Uuid::new_v4().to_string();
    match content {
        ClipContent::Text(text) => {
            if text.is_empty() || text.len() > MAX_TEXT_BYTES {
                None
            } else {
                Some(WsEvent::ClipboardSyncData {
                    id,
                    kind: "text".into(),
                    text: Some(text.clone()),
                    mime: None,
                    data: None,
                })
            }
        }
        ClipContent::Image {
            width,
            height,
            rgba,
        } => {
            let encoded = encode_clip_image(*width, *height, rgba)?;
            let b64 = base64::engine::general_purpose::STANDARD.encode(&encoded.bytes);
            Some(WsEvent::ClipboardSyncData {
                id,
                kind: "image".into(),
                text: None,
                mime: Some(encoded.mime.to_string()),
                data: Some(b64),
            })
        }
    }
}

/// 返回 `None` = 内容被跳过（超限/不支持），`Some(n)` = 实际投递给 n 台设备。
fn send_to_active(state: &Arc<AppState>, content: &ClipContent) -> Option<usize> {
    let active = active_peers(state);
    if active.is_empty() {
        return Some(0);
    }
    let Some(event) = payload_for_content(content) else {
        info!("clipboard sync: content skipped (too large or unsupported)");
        return None;
    };
    let kind = match content {
        ClipContent::Text(_) => "text",
        ClipContent::Image { .. } => "image",
    };
    let mut sent = 0usize;
    for peer in active {
        if state.ws.send(&peer, event.clone()) {
            sent += 1;
        }
    }
    // 只记类型和数量，不记内容。
    if sent > 0 {
        info!(kind, peers = sent, "clipboard sync sent");
    } else {
        warn!(kind, "clipboard sync: no WS session accepted the content, will retry");
    }
    Some(sent)
}

/// 当前剪贴板为空 / 只有本机不认识的格式：记为“已建立基线”，下一次有内容必须发送。
fn note_empty_clipboard(rt: &mut Runtime) {
    rt.armed = true;
    rt.last_sig = None;
}

/// 判定这一拍是否要发送，并推进基线/去重状态。
fn watch_should_send(rt: &mut Runtime, content: &ClipContent, sig: &str, now: Instant) -> bool {
    prune_recent(rt, now);
    if !rt.armed {
        rt.armed = true;
        rt.last_sig = Some(sig.to_string());
        false
    } else if rt.last_sig.as_deref() == Some(sig) {
        false
    } else if recent_contains(rt, sig) {
        rt.last_sig = Some(sig.to_string());
        false
    } else if matches!(content, ClipContent::Image { .. })
        && (rt.ignore_image_until.is_some_and(|t| now < t)
            || rt
                .last_image_sent
                .is_some_and(|t| now.duration_since(t) < IMAGE_SEND_INTERVAL))
    {
        rt.last_sig = Some(sig.to_string());
        false
    } else {
        rt.last_sig = Some(sig.to_string());
        remember(rt, sig, now);
        if matches!(content, ClipContent::Image { .. }) {
            rt.last_image_sent = Some(now);
        }
        true
    }
}

async fn watch_loop(state: Arc<AppState>) {
    loop {
        tokio::time::sleep(POLL_INTERVAL).await;
        #[cfg(mobile)]
        if !mobile_foreground() {
            continue;
        }
        let active = active_peers(&state);
        if active.is_empty() {
            let mut rt = state.clipboard_sync.runtime.lock();
            rt.armed = false;
            rt.last_sig = None;
            drop(rt);
            continue;
        }
        let content = match clipboard::read_now_async().await {
            Ok(Some(c)) => c,
            Ok(None) => {
                // 剪贴板为空或只有本机不认识的格式（文件复制等）：也算“已经看见过基线”，
                // 否则接下来第一次复制会被误当成建链前的旧内容吞掉、永远不发。
                let mut rt = state.clipboard_sync.runtime.lock();
                note_empty_clipboard(&mut rt);
                drop(rt);
                continue;
            }
            Err(e) => {
                debug!(error = %e, "clipboard sync read failed");
                continue;
            }
        };
        let sig = sig_of_content(&content);
        let now = Instant::now();
        let should_send = {
            let mut rt = state.clipboard_sync.runtime.lock();
            watch_should_send(&mut rt, &content, &sig, now)
        };
        if should_send {
            match send_to_active(&state, &content) {
                // 有 active_peers 但 WS 发送失败（会话刚死还没清理）：不要把它记成已发送，
                // 下一拍重试，直到真正投递或链路被清掉。
                Some(0) => {
                    let mut rt = state.clipboard_sync.runtime.lock();
                    rt.last_sig = None;
                    rt.recent.retain(|(s, _)| s != &sig);
                }
                _ => {}
            }
        }
    }
}

/// 启动剪贴板轮询任务（整个进程只启一次）。应用 setup 时调用。
pub fn start_watcher(state: Arc<AppState>) {
    if state.clipboard_sync.watcher_started.swap(true, Ordering::SeqCst) {
        return;
    }
    crate::task::spawn("clipboard sync watcher", watch_loop(state));
}

// ---------------------------------------------------------------------------
// Tauri 命令（给前端图标 / 设置页用）
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn clipboard_sync_snapshot(state: tauri::State<'_, Arc<AppState>>) -> Vec<PeerSyncState> {
    snapshot(&state)
}

#[tauri::command]
pub fn clipboard_sync_request(
    peer_id: String,
    state: tauri::State<'_, Arc<AppState>>,
) -> Result<(), String> {
    request(&state, &peer_id)
}

#[tauri::command]
pub fn clipboard_sync_accept(
    request_id: String,
    state: tauri::State<'_, Arc<AppState>>,
) -> Result<String, String> {
    accept(&state, &request_id)
}

#[tauri::command]
pub fn clipboard_sync_reject(
    request_id: String,
    state: tauri::State<'_, Arc<AppState>>,
) -> Result<(), String> {
    reject(&state, &request_id);
    Ok(())
}

#[tauri::command]
pub fn clipboard_sync_cancel(
    peer_id: String,
    state: tauri::State<'_, Arc<AppState>>,
) -> Result<(), String> {
    cancel(&state, &peer_id)
}

#[tauri::command]
pub fn clipboard_sync_disable(
    peer_id: String,
    state: tauri::State<'_, Arc<AppState>>,
) -> Result<(), String> {
    disable(&state, &peer_id);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_signature_normalizes_newlines() {
        assert_eq!(text_sig("a\r\nb"), text_sig("a\nb"));
        assert_ne!(text_sig("a\nb"), text_sig("ab"));
    }

    #[test]
    fn small_image_encodes_as_png_under_limit() {
        let mut rgba = vec![0u8; 64 * 64 * 4];
        for (i, px) in rgba.chunks_exact_mut(4).enumerate() {
            px[0] = (i % 255) as u8;
            px[1] = ((i * 3) % 255) as u8;
            px[2] = ((i * 7) % 255) as u8;
            px[3] = 255;
        }
        let enc = encode_clip_image(64, 64, &rgba).expect("encode");
        assert!(enc.bytes.len() <= MAX_IMAGE_BYTES);
        assert!(matches!(enc.mime, "image/png" | "image/jpeg"));
        let (w, h, decoded) = decode_image_base64(
            &base64::engine::general_purpose::STANDARD.encode(&enc.bytes),
        )
        .expect("decode");
        assert_eq!((w, h), (64, 64));
        assert_eq!(decoded.len(), rgba.len());
    }

    #[test]
    fn oversized_dimensions_rejected() {
        assert!(encode_clip_image(10000, 10, &vec![0; 10000 * 10 * 4]).is_none());
        assert!(decode_image_base64("not-base64").is_err());
    }

    #[test]
    fn first_copy_after_empty_clipboard_is_not_swallowed() {
        let mut rt = Runtime::default();
        let text = ClipContent::Text("hello".into());
        let sig = sig_of_content(&text);
        // 建链时 Clipboard 为空：第一次看到的空内容也要算基线已建立。
        note_empty_clipboard(&mut rt);
        assert!(watch_should_send(&mut rt, &text, &sig, Instant::now()));
        // 同一份内容不会连续发第二次。
        assert!(!watch_should_send(&mut rt, &text, &sig, Instant::now()));
    }

    #[test]
    fn initial_non_empty_clipboard_is_baseline_only() {
        let mut rt = Runtime::default();
        let text = ClipContent::Text("old".into());
        let sig = sig_of_content(&text);
        assert!(!watch_should_send(&mut rt, &text, &sig, Instant::now()));
        let next = ClipContent::Text("new".into());
        let next_sig = sig_of_content(&next);
        assert!(watch_should_send(&mut rt, &next, &next_sig, Instant::now()));
    }

    #[tokio::test]
    async fn request_grant_disable_roundtrip() {
        let dir = crate::test_support::TestDir::new("clipboard_sync_state");
        let mut cfg = crate::config::test_config();
        cfg.device_id = "own".into();
        let st = crate::state::AppState::new(cfg, dir.join("config.toml"));
        st.add_peer_book(crate::config::PeerDevice {
            id: "peer-a".into(),
            name: "Alice".into(),
            paired: true,
            ..Default::default()
        });
        st.hold_test_dir(dir);
        let st = Arc::new(st);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        st.ws.register("peer-a", tx);

        request(&st, "peer-a").expect("request");
        let request_id = match rx.recv().await.expect("event") {
            WsEvent::ClipboardSyncRequest { request_id } => request_id,
            other => panic!("unexpected event: {other:?}"),
        };
        assert_eq!(snapshot(&st)[0].state, "requesting");

        handle_response(&st, "peer-a", &request_id, true, None).await;
        assert!(enabled_in_config(&st, "peer-a"));
        assert_eq!(snapshot(&st)[0].state, "on");
        // 对端重连/重启后发来的 false 会清掉本机记录，避免单向同步。
        handle_state(&st, "peer-a", false).await;
        assert!(!enabled_in_config(&st, "peer-a"));
        assert!(snapshot(&st).is_empty());
    }

    #[tokio::test]
    async fn incoming_request_accept_persists_and_replies() {
        let dir = crate::test_support::TestDir::new("clipboard_sync_incoming");
        let mut cfg = crate::config::test_config();
        cfg.device_id = "own".into();
        let st = crate::state::AppState::new(cfg, dir.join("config.toml"));
        st.add_peer_book(crate::config::PeerDevice {
            id: "peer-b".into(),
            name: "Bob".into(),
            paired: true,
            ..Default::default()
        });
        st.hold_test_dir(dir);
        let st = Arc::new(st);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        st.ws.register("peer-b", tx);

        handle_request(&st, "peer-b", "req-1").await;
        assert_eq!(snapshot(&st)[0].state, "incoming");
        let name = accept(&st, "req-1").expect("accept");
        assert_eq!(name, "Bob");
        assert!(enabled_in_config(&st, "peer-b"));
        let mut events = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            events.push(ev);
        }
        assert!(events.iter().any(|e| matches!(e, WsEvent::ClipboardSyncResponse { accepted: true, .. })));
        assert!(events.iter().any(|e| matches!(e, WsEvent::ClipboardSyncState { enabled: true })));
    }
}
