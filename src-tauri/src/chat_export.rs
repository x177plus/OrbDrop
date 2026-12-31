//! 单会话本地归档 / 导出（优化清单 6d 首版）。
//!
//! 只导出**一个会话**在本机保留的内容：消息（文字 / 图片元数据）与文件传输记录元数据。
//! 不内嵌图片或文件本体，也不改动任何原始聊天数据与磁盘文件；导出文件里逐项标出本机
//! 对应的图片 / 文件是否仍可用（`attachmentState` / `localFileState`），避免让人误以为
//! 拿到的是完整备份。
//!
//! 输出两种格式：
//! - **JSON**：结构化、可读可校验（字段英文 camelCase，时间为 RFC 3339 UTC）；
//! - **HTML**：自包含单文件，可直接用浏览器打开阅读 / 打印（所有用户文本都转义）。
//!
//! 数据来源与界面一致：一对一读 `ChatStore` 的快照（OrbDrop 消息与 LocalSend 消息合在一起
//! 按 `at` 稳定排序），群发按 `batchId` 从各台会话的副本去重提取，群聊读 `GroupStore` 的视图
//! 并按 `(at, from, seq)` 排序；文件消息记录都来自各台会话落盘的 `files`。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use chrono::{SecondsFormat, TimeZone, Utc};
use serde::{Deserialize, Serialize};

use crate::chat::{
    self, ChatBatch, ChatFileMsg, ChatFileTarget, ChatMessageView, ChatQuote, Delivery,
};
use crate::config;
use crate::group::{GroupMsgView, GroupView};
use crate::state::AppState;

/// JSON 输出里的格式标识；外部工具据此识别这是 OrbDrop 的会话导出。
pub const EXPORT_FORMAT: &str = "orbdrop-chat-export";
/// 导出文档结构的版本号（字段增删改时递增）。
pub const EXPORT_FORMAT_VERSION: u32 = 1;

/// 移动端临时导出的落点（`<数据目录>/export/chats`）与保留时长。
const MOBILE_EXPORT_DIR: &str = "export";
const MOBILE_EXPORT_SUBDIR: &str = "chats";
const MOBILE_EXPORT_MAX_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// 一份会话导出文档。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatExport {
    pub format: String,
    pub format_version: u32,
    pub app_version: String,
    pub exported_at: String,
    pub exported_at_ms: u64,
    /// 始终为 `false`：本导出不内嵌图片或文件本体。
    pub attachments_included: bool,
    pub conversation: ExportedConversation,
    pub messages: Vec<ExportedMessage>,
    pub files: Vec<ExportedFile>,
    pub counts: ExportCounts,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportCounts {
    pub messages: usize,
    pub files: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportedConversation {
    /// `direct` / `broadcast` / `group`。
    pub mode: String,
    /// 一对一 = 对端设备 id；群发 = 名单 id；群聊 = 群 id。
    pub id: String,
    /// 界面上的标题（一对一 = 设备显示名；群发/群聊带类型前缀）。
    pub title: String,
    /// 原始会话名（一对一 = 对端显示名；群发/群聊 = 名单/群名，可能为空）。
    pub name: String,
    pub participants: Vec<ExportedParticipant>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportedParticipant {
    pub id: String,
    pub name: String,
    pub is_self: bool,
}

/// 一条消息（文字或图片消息元数据）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportedMessage {
    pub id: String,
    /// `text` / `image`。
    pub kind: String,
    pub from_me: bool,
    /// 发送方设备 id（本机发出的 = 本机 id；群里为实际发送方）。
    pub from_id: String,
    /// 发送方显示名（本机发出的 = 本机设备名；对端优先备注）。
    pub from_name: String,
    pub text: String,
    pub at: u64,
    /// RFC 3339 UTC 时间（由 `at` 换算）。
    pub time: String,
    /// 一对一消息的送达状态（`sending` / `sent` / `read` / `queued` / `received` /
    /// `synced` / `failed`）；群消息见 `deliveries` / `readCount`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery: Option<String>,
    /// 发送侧的目标设备（群发的每台副本都带着它）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub targets: Vec<String>,
    /// 这条是走哪个群发发出去的（`null` = 不是群发消息）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote: Option<ChatQuote>,
    /// 群消息的发送方序号（1 起）；一对一为 `null`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<u64>,
    /// 群消息的已读成员数；一对一为 `null`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_count: Option<u32>,
    /// 群消息本机发出时的逐成员投递状态（成员 id → 状态）；群发时汇总各台副本的逐台状态；
    /// 收来的 / 一对一为 `null`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deliveries: Option<BTreeMap<String, String>>,
    /// 是否图片消息（与落盘字段一致）。
    pub image: bool,
    /// 图片显示名（文字消息为空串）。
    pub name: String,
    /// 图片字节数（文字消息为 0）。
    pub size: u64,
    /// 图片本机内容文件的状态：`none`（文字消息）/ `present`（本机有原图但未包含）/
    /// `missing`（本机原图已不可用）。
    pub attachment_state: String,
    /// 本机内容文件路径（快照现算；空串 = 没有 / 不可用）。图片本体未包含在导出里。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub local_path: String,
}

/// 一条文件传输记录（元数据）。同样不包含文件本体。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportedFile {
    pub id: String,
    pub at: u64,
    pub time: String,
    pub from_me: bool,
    /// `outgoing`（本机发出）/ `incoming`（本机收到）。
    pub direction: String,
    pub name: String,
    pub is_dir: bool,
    pub peer_id: String,
    /// 显示用大小串（`文件夹` / `8.2 MB`）。
    pub size: String,
    pub targets: u32,
    pub failed: u32,
    pub pct: u32,
    pub sending: bool,
    /// 发送侧推送批次卡 id（`push://batch` 用）。
    pub batch_id: String,
    /// 属于哪份群发名单（空 = 不是群发那条发的）。
    pub chat_batch_id: String,
    /// 属于哪个群（空 = 不是发到群里的）。
    pub group_id: String,
    pub per_targets: Vec<ChatFileTarget>,
    pub invite_id: String,
    pub upload: bool,
    pub invite_state: String,
    pub received: u64,
    pub bytes: u64,
    pub count: u32,
    /// 本机上这一项的路径（空 = 还没有 / 不知道）。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub local_path: String,
    /// 本机文件状态：`present`（仍在但未包含）/ `missing`（路径已记下但文件不存在）/
    /// `unknown`（没有路径或尚未落盘）。
    pub local_file_state: String,
}

/// 构建导出所需的会话上下文（从 `AppState` 取出，测试可自行构造）。
#[derive(Debug, Clone, Default)]
pub struct ExportContext {
    pub own_id: String,
    pub own_name: String,
    /// 设备备注（优先于设备名 / 历史名）。
    pub remarks: HashMap<String, String>,
    /// 设备表里的名字（`device id → name`）。
    pub device_names: HashMap<String, String>,
    pub app_version: String,
}

impl ExportContext {
    /// 从运行中的状态取一份上下文（只读，不碰聊天库）。
    pub fn from_state(state: &AppState) -> Self {
        let (own_id, own_name, remarks) = {
            let cfg = state.config.lock();
            (
                cfg.device_id.clone(),
                cfg.device_name.clone(),
                cfg.device_remarks.clone(),
            )
        };
        let mut device_names: HashMap<String, String> = {
            let peers = state.peers.lock();
            peers
                .iter()
                .filter(|p| !p.name.trim().is_empty())
                .map(|p| (p.id.clone(), p.name.clone()))
                .collect()
        };
        // LocalSend 对端不进 state.peers，但会话标题与文件名要能用上它的 alias。
        for peer in state.localsend.snapshot() {
            if !peer.id.is_empty() && !peer.alias.trim().is_empty() {
                device_names.entry(peer.id).or_insert(peer.alias);
            }
        }
        Self {
            own_id,
            own_name,
            remarks,
            device_names,
            app_version: env!("CARGO_PKG_VERSION").to_string(),
        }
    }
}

/// `chat_export` 命令的返回。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatExportResult {
    /// 实际写入的文件路径。
    pub path: String,
    /// 文件名（移动端「保存到手机」用它作显示名）。
    pub file_name: String,
    /// 实际格式：`json` / `html`。
    pub format: String,
    pub message_count: usize,
    pub file_count: usize,
}

// ── 纯构建 ──────────────────────────────────────────────────────────────────

/// 是否简体中文（与前端 `normalizeLocale` 同一口径）：`zh` / `zh-Hans*` / `zh-CN` / `zh-SG`
/// 等归简体；`zh-TW*` / `zh-HK*` / `zh-MO*` / `zh-Hant*` 归繁體，不算简体；其余语言不算。
fn is_zh_cn(lang: &str) -> bool {
    let raw = lang.trim().replace('_', "-").to_ascii_lowercase();
    if raw.is_empty() {
        return false;
    }
    if raw == "zh-hant"
        || raw.starts_with("zh-hant-")
        || raw == "zh-tw"
        || raw.starts_with("zh-tw-")
        || raw == "zh-hk"
        || raw.starts_with("zh-hk-")
        || raw == "zh-mo"
        || raw.starts_with("zh-mo-")
    {
        return false;
    }
    raw == "zh" || raw.starts_with("zh-")
}

fn iso_time(ms: u64) -> String {
    let clamped = ms.min(i64::MAX as u64) as i64;
    match Utc.timestamp_millis_opt(clamped).single() {
        Some(dt) => dt.to_rfc3339_opts(SecondsFormat::Millis, true),
        None => String::new(),
    }
}

fn delivery_key(delivery: Delivery) -> &'static str {
    match delivery {
        Delivery::Sending => "sending",
        Delivery::Sent => "sent",
        Delivery::Read => "read",
        Delivery::Queued => "queued",
        Delivery::Received => "received",
        Delivery::Synced => "synced",
        Delivery::Failed => "failed",
    }
}

fn path_available(path: &str) -> bool {
    let path = path.trim();
    !path.is_empty() && Path::new(path).exists()
}

fn remark<'a>(ctx: &'a ExportContext, id: &str) -> Option<&'a str> {
    ctx.remarks
        .get(id)
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
}

/// 设备短名：备注优先 → 设备表里的名字（占位名 = id 时不算）→ 记录里的历史名 → id。
/// 与前端 `peerShortName` / `deviceNameOf` 同一套优先顺序。
fn peer_short_name(ctx: &ExportContext, peer_id: &str, fallback: Option<&str>) -> String {
    if let Some(r) = remark(ctx, peer_id) {
        return r.to_string();
    }
    let known = ctx
        .device_names
        .get(peer_id)
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());
    if let Some(k) = known {
        if k != peer_id {
            return k.to_string();
        }
    }
    if let Some(f) = fallback.map(str::trim).filter(|s| !s.is_empty()) {
        return f.to_string();
    }
    known
        .map(|s| s.to_string())
        .unwrap_or_else(|| peer_id.to_string())
}

fn last_inbound_name(messages: &[ChatMessageView]) -> Option<String> {
    messages.iter().rev().find_map(|m| {
        if m.from_me {
            return None;
        }
        let name = m.from_name.trim();
        (!name.is_empty()).then(|| name.to_string())
    })
}

fn inbound_sender_name(ctx: &ExportContext, peer_id: &str, stored_name: &str) -> String {
    if let Some(r) = remark(ctx, peer_id) {
        return r.to_string();
    }
    let stored = stored_name.trim();
    if !stored.is_empty() {
        return stored.to_string();
    }
    peer_short_name(ctx, peer_id, None)
}

fn group_sender_name(ctx: &ExportContext, sender_id: &str, stored_name: &str) -> String {
    if let Some(r) = remark(ctx, sender_id) {
        return r.to_string();
    }
    let stored = stored_name.trim();
    if !stored.is_empty() {
        return stored.to_string();
    }
    peer_short_name(ctx, sender_id, None)
}

/// 名册 / 标题里的成员名：备注优先 → 设备表真名 → 名册名（占位 id 不算）→ id。
fn member_name(ctx: &ExportContext, id: &str, roster_name: &str) -> String {
    if let Some(r) = remark(ctx, id) {
        return r.to_string();
    }
    let known = ctx
        .device_names
        .get(id)
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());
    if let Some(k) = known {
        if k != id {
            return k.to_string();
        }
    }
    let roster = roster_name.trim();
    if !roster.is_empty() && roster != id {
        return roster.to_string();
    }
    if let Some(k) = known {
        return k.to_string();
    }
    if !roster.is_empty() {
        return roster.to_string();
    }
    id.to_string()
}

fn broadcast_title(name: &str, lang: &str) -> String {
    let name = name.trim();
    if is_zh_cn(lang) {
        format!(
            "群发 · {}",
            if name.is_empty() { "未命名群发" } else { name }
        )
    } else {
        format!(
            "Broadcast · {}",
            if name.is_empty() {
                "Untitled broadcast"
            } else {
                name
            }
        )
    }
}

fn group_title(group: &GroupView, ctx: &ExportContext, lang: &str) -> String {
    let name = group.name.trim();
    let names: Vec<String> = group
        .members
        .iter()
        .map(|m| member_name(ctx, &m.id, &m.name))
        .collect();
    if is_zh_cn(lang) {
        if !name.is_empty() {
            format!("群聊 · {name}")
        } else if names.is_empty() {
            "群聊".to_string()
        } else {
            names.join("、")
        }
    } else if !name.is_empty() {
        format!("Group · {name}")
    } else if names.is_empty() {
        "Group chat".to_string()
    } else {
        names.join(", ")
    }
}

fn direct_message(ctx: &ExportContext, m: &ChatMessageView, peer_id: &str) -> ExportedMessage {
    let from_id = if m.from_me {
        ctx.own_id.clone()
    } else {
        peer_id.to_string()
    };
    let from_name = if m.from_me {
        ctx.own_name.clone()
    } else {
        inbound_sender_name(ctx, peer_id, &m.from_name)
    };
    let attachment_state = if m.image {
        if path_available(&m.path) {
            "present"
        } else {
            "missing"
        }
    } else {
        "none"
    };
    ExportedMessage {
        id: m.id.clone(),
        kind: if m.image { "image" } else { "text" }.to_string(),
        from_me: m.from_me,
        from_id,
        from_name,
        text: m.text.clone(),
        at: m.at,
        time: iso_time(m.at),
        delivery: Some(delivery_key(m.delivery).to_string()),
        targets: m.targets.clone(),
        batch_id: m.batch_id.clone(),
        quote: m.quote.clone(),
        seq: None,
        read_count: None,
        deliveries: None,
        image: m.image,
        name: m.name.clone(),
        size: m.size,
        attachment_state: attachment_state.to_string(),
        local_path: m.path.clone(),
    }
}

fn group_message(ctx: &ExportContext, m: &GroupMsgView) -> ExportedMessage {
    let from_me = m.from_me || m.from == ctx.own_id;
    let from_name = if from_me {
        ctx.own_name.clone()
    } else {
        group_sender_name(ctx, &m.from, &m.from_name)
    };
    let deliveries = if m.delivery.is_empty() {
        None
    } else {
        Some(
            m.delivery
                .iter()
                .map(|(id, state)| (id.clone(), delivery_key(*state).to_string()))
                .collect::<BTreeMap<_, _>>(),
        )
    };
    let attachment_state = if m.image {
        if path_available(&m.path) {
            "present"
        } else {
            "missing"
        }
    } else {
        "none"
    };
    ExportedMessage {
        id: m.id.clone(),
        kind: if m.image { "image" } else { "text" }.to_string(),
        from_me,
        from_id: m.from.clone(),
        from_name,
        text: m.text.clone(),
        at: m.at,
        time: iso_time(m.at),
        delivery: None,
        targets: Vec::new(),
        batch_id: None,
        quote: m.quote.clone(),
        seq: Some(m.seq),
        read_count: Some(m.read_count),
        deliveries,
        image: m.image,
        name: m.name.clone(),
        size: m.size,
        attachment_state: attachment_state.to_string(),
        local_path: m.path.clone(),
    }
}

fn export_file(f: &ChatFileMsg) -> ExportedFile {
    let local_path = f.path.trim().to_string();
    let local_file_state = if local_path.is_empty() {
        "unknown"
    } else if Path::new(&local_path).exists() {
        "present"
    } else {
        "missing"
    };
    ExportedFile {
        id: f.id.clone(),
        at: f.at,
        time: iso_time(f.at),
        from_me: f.from_me,
        direction: if f.from_me {
            "outgoing"
        } else {
            "incoming"
        }
        .to_string(),
        name: f.name.clone(),
        is_dir: f.is_dir,
        peer_id: f.peer_id.clone(),
        size: f.size.clone(),
        targets: f.targets,
        failed: f.failed,
        pct: f.pct,
        sending: f.sending,
        batch_id: f.batch_id.clone(),
        chat_batch_id: f.chat_batch_id.clone(),
        group_id: f.group_id.clone(),
        per_targets: f.per_targets.clone(),
        invite_id: f.invite_id.clone(),
        upload: f.upload,
        invite_state: f.invite_state.clone(),
        received: f.received,
        bytes: f.bytes,
        count: f.count,
        local_path,
        local_file_state: local_file_state.to_string(),
    }
}

fn finish_export(
    ctx: &ExportContext,
    mode: &str,
    id: &str,
    title: String,
    name: String,
    participants: Vec<ExportedParticipant>,
    messages: Vec<ExportedMessage>,
    files: Vec<ExportedFile>,
    now_ms: u64,
) -> ChatExport {
    ChatExport {
        format: EXPORT_FORMAT.to_string(),
        format_version: EXPORT_FORMAT_VERSION,
        app_version: ctx.app_version.clone(),
        exported_at: iso_time(now_ms),
        exported_at_ms: now_ms,
        attachments_included: false,
        conversation: ExportedConversation {
            mode: mode.to_string(),
            id: id.to_string(),
            title,
            name,
            participants,
        },
        counts: ExportCounts {
            messages: messages.len(),
            files: files.len(),
        },
        messages,
        files,
    }
}

/// 从一份会话快照 + 群视图构建导出文档（纯计算；不写盘、不改原数据）。
pub fn build_export(
    ctx: &ExportContext,
    snapshot: &chat::Snapshot,
    groups: &[GroupView],
    mode: &str,
    id: &str,
    now_ms: u64,
    lang: &str,
) -> Result<ChatExport, String> {
    let id = id.trim();
    if id.is_empty() {
        return Err("会话 id 为空".to_string());
    }
    match mode {
        "direct" => build_direct(ctx, snapshot, id, now_ms),
        "broadcast" => build_broadcast(ctx, snapshot, id, now_ms, lang),
        "group" => build_group(ctx, snapshot, groups, id, now_ms, lang),
        other => Err(format!("未知的会话类型：{other}")),
    }
}

fn build_direct(
    ctx: &ExportContext,
    snapshot: &chat::Snapshot,
    id: &str,
    now_ms: u64,
) -> Result<ChatExport, String> {
    let convo = snapshot.convos.iter().find(|c| c.peer_id == id);
    let source_messages: &[ChatMessageView] = convo.map(|c| c.messages.as_slice()).unwrap_or(&[]);
    let source_files: &[ChatFileMsg] = convo.map(|c| c.files.as_slice()).unwrap_or(&[]);
    let last_name = last_inbound_name(source_messages);
    let peer_name = peer_short_name(ctx, id, last_name.as_deref());
    let mut messages: Vec<ExportedMessage> = source_messages
        .iter()
        .map(|m| direct_message(ctx, m, id))
        .collect();
    // 与界面时间线一致：按 `at` 稳定排序（同一毫秒保持落盘顺序）。
    messages.sort_by(|a, b| a.at.cmp(&b.at));
    let mut files: Vec<ExportedFile> = source_files.iter().map(export_file).collect();
    files.sort_by(|a, b| a.at.cmp(&b.at));
    let participants = vec![
        ExportedParticipant {
            id: ctx.own_id.clone(),
            name: ctx.own_name.clone(),
            is_self: true,
        },
        ExportedParticipant {
            id: id.to_string(),
            name: peer_name.clone(),
            is_self: false,
        },
    ];
    Ok(finish_export(
        ctx,
        "direct",
        id,
        peer_name.clone(),
        peer_name,
        participants,
        messages,
        files,
        now_ms,
    ))
}

fn build_broadcast(
    ctx: &ExportContext,
    snapshot: &chat::Snapshot,
    id: &str,
    now_ms: u64,
    lang: &str,
) -> Result<ChatExport, String> {
    let batch: &ChatBatch = snapshot
        .batches
        .iter()
        .find(|b| b.id == id)
        .ok_or_else(|| "群发名单不存在或已删除".to_string())?;

    // 与前端 `threadTexts` 一致：扫所有会话里本机发出的、属于这份名单的副本，按消息 id 去重。
    // 各台副本的送达状态先汇总成 `id → 目标设备 → 状态`，导出里保留完整的逐台投递结果。
    let mut copy_deliveries: HashMap<String, BTreeMap<String, String>> = HashMap::new();
    for convo in &snapshot.convos {
        for m in &convo.messages {
            if !m.from_me || m.batch_id.as_deref() != Some(batch.id.as_str()) {
                continue;
            }
            copy_deliveries
                .entry(m.id.clone())
                .or_default()
                .insert(convo.peer_id.clone(), delivery_key(m.delivery).to_string());
        }
    }
    let mut seen_messages = HashSet::new();
    let mut messages = Vec::new();
    for convo in &snapshot.convos {
        for m in &convo.messages {
            if !m.from_me || m.batch_id.as_deref() != Some(batch.id.as_str()) {
                continue;
            }
            if !seen_messages.insert(m.id.clone()) {
                continue;
            }
            let mut exported = direct_message(ctx, m, &convo.peer_id);
            if let Some(per_target) = copy_deliveries.get(&m.id) {
                if !per_target.is_empty() {
                    exported.deliveries = Some(per_target.clone());
                }
            }
            messages.push(exported);
        }
    }
    messages.sort_by(|a, b| a.at.cmp(&b.at));

    // 与前端 `threadItems` 一致：按 `chatBatchId` 取本机发出的文件记录，按 id 去重。
    let mut seen_files = HashSet::new();
    let mut files = Vec::new();
    for convo in &snapshot.convos {
        for f in &convo.files {
            if !f.from_me || f.chat_batch_id != batch.id {
                continue;
            }
            if !seen_files.insert(f.id.clone()) {
                continue;
            }
            files.push(export_file(f));
        }
    }
    files.sort_by(|a, b| a.at.cmp(&b.at));

    let mut participants = vec![ExportedParticipant {
        id: ctx.own_id.clone(),
        name: ctx.own_name.clone(),
        is_self: true,
    }];
    for member in &batch.members {
        if member == &ctx.own_id || participants.iter().any(|p| &p.id == member) {
            continue;
        }
        participants.push(ExportedParticipant {
            id: member.clone(),
            name: peer_short_name(ctx, member, None),
            is_self: false,
        });
    }

    Ok(finish_export(
        ctx,
        "broadcast",
        &batch.id,
        broadcast_title(&batch.name, lang),
        batch.name.trim().to_string(),
        participants,
        messages,
        files,
        now_ms,
    ))
}

fn build_group(
    ctx: &ExportContext,
    snapshot: &chat::Snapshot,
    groups: &[GroupView],
    id: &str,
    now_ms: u64,
    lang: &str,
) -> Result<ChatExport, String> {
    let group = groups
        .iter()
        .find(|g| g.id == id)
        .ok_or_else(|| "群聊不存在或已退出".to_string())?;

    let mut messages: Vec<ExportedMessage> = group
        .messages
        .iter()
        .map(|m| group_message(ctx, m))
        .collect();
    // 与后端 `group::sort_key` / 前端 `byTime` 同一规则：(at, 发送方 id, seq)。
    messages.sort_by(|a, b| {
        a.at.cmp(&b.at)
            .then_with(|| a.from_id.cmp(&b.from_id))
            .then_with(|| a.seq.unwrap_or(0).cmp(&b.seq.unwrap_or(0)))
    });

    let mut seen_files = HashSet::new();
    let mut files = Vec::new();
    for convo in &snapshot.convos {
        for f in &convo.files {
            if f.group_id != group.id {
                continue;
            }
            if !seen_files.insert(f.id.clone()) {
                continue;
            }
            files.push(export_file(f));
        }
    }
    files.sort_by(|a, b| a.at.cmp(&b.at));

    let mut participants = vec![ExportedParticipant {
        id: ctx.own_id.clone(),
        name: ctx.own_name.clone(),
        is_self: true,
    }];
    for member in &group.members {
        if member.id == ctx.own_id || participants.iter().any(|p| p.id == member.id) {
            continue;
        }
        participants.push(ExportedParticipant {
            id: member.id.clone(),
            name: member_name(ctx, &member.id, &member.name),
            is_self: false,
        });
    }

    Ok(finish_export(
        ctx,
        "group",
        &group.id,
        group_title(group, ctx, lang),
        group.name.trim().to_string(),
        participants,
        messages,
        files,
        now_ms,
    ))
}

// ── 序列化 ──────────────────────────────────────────────────────────────────

/// 格式化导出格式标识：显式 `format` 优先，否则按路径扩展名判断（`.html`/`.htm` → HTML，
/// 其余 → JSON；没有扩展名也是 JSON）。只接受 `json` / `html` / `htm`。
pub fn normalize_format(format: Option<&str>, path: Option<&str>) -> Result<&'static str, String> {
    if let Some(raw) = format.map(str::trim).filter(|s| !s.is_empty()) {
        return match raw.to_ascii_lowercase().as_str() {
            "json" => Ok("json"),
            "html" | "htm" => Ok("html"),
            _ => Err(format!("不支持的导出格式：{raw}（只支持 JSON / HTML）")),
        };
    }
    if let Some(path) = path {
        let ext = Path::new(path)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if ext == "html" || ext == "htm" {
            return Ok("html");
        }
    }
    Ok("json")
}

/// 导出 JSON（缩进、UTF-8、末尾换行）。
pub fn render_json(doc: &ChatExport) -> Result<Vec<u8>, String> {
    let mut text =
        serde_json::to_string_pretty(doc).map_err(|e| format!("生成导出内容失败：{e}"))?;
    text.push('\n');
    Ok(text.into_bytes())
}

/// 把一段文本按 HTML 规则转义（五类特殊字符全部转义）。
fn push_escaped(out: &mut String, text: &str) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
}

struct HtmlLabels {
    lang_attr: &'static str,
    chat_history: &'static str,
    mode_direct: &'static str,
    mode_broadcast: &'static str,
    mode_group: &'static str,
    meta_type: &'static str,
    meta_name: &'static str,
    meta_id: &'static str,
    meta_participants: &'static str,
    meta_exported_at: &'static str,
    meta_app_version: &'static str,
    meta_format_version: &'static str,
    notice_title: &'static str,
    notice_body: &'static str,
    messages: &'static str,
    files: &'static str,
    empty_messages: &'static str,
    empty_files: &'static str,
    me: &'static str,
    image_label: &'static str,
    dir_label: &'static str,
    upload_label: &'static str,
    direction_out: &'static str,
    direction_in: &'static str,
    attachment_present: &'static str,
    attachment_missing: &'static str,
    file_present: &'static str,
    file_missing: &'static str,
    file_unknown: &'static str,
    status_sending: &'static str,
    status_sent: &'static str,
    status_done: &'static str,
    status_partial_failed: &'static str,
    status_waiting: &'static str,
    status_receiving: &'static str,
    status_received: &'static str,
    status_rejected: &'static str,
    status_failed: &'static str,
    status_cancelled: &'static str,
    read_label: &'static str,
    d_sending: &'static str,
    d_sent: &'static str,
    d_read: &'static str,
    d_queued: &'static str,
    d_received: &'static str,
    d_synced: &'static str,
    d_failed: &'static str,
    footer: &'static str,
}

fn html_labels(lang: &str) -> HtmlLabels {
    if !is_zh_cn(lang) {
        HtmlLabels {
            lang_attr: "en",
            chat_history: "Chat history",
            mode_direct: "One-to-one",
            mode_broadcast: "Broadcast",
            mode_group: "Group chat",
            meta_type: "Conversation type",
            meta_name: "Name",
            meta_id: "Conversation ID",
            meta_participants: "Participants",
            meta_exported_at: "Exported at",
            meta_app_version: "OrbDrop version",
            meta_format_version: "Export format version",
            notice_title: "Attachments not included",
            notice_body: "This export contains message text and file-record metadata only; images and file contents are not included. Items marked “missing on this device” mean the local image or file is no longer available.",
            messages: "Messages",
            files: "File transfers",
            empty_messages: "No messages in this conversation.",
            empty_files: "No file transfer records in this conversation.",
            me: "Me",
            image_label: "[Image]",
            dir_label: "Folder",
            upload_label: "Shared-folder upload",
            direction_out: "Sent",
            direction_in: "Received",
            attachment_present: "Available on this device (not included)",
            attachment_missing: "Missing on this device",
            file_present: "Available on this device (not included)",
            file_missing: "Missing on this device",
            file_unknown: "Location unknown",
            status_sending: "Sending",
            status_sent: "Sent",
            status_done: "Completed",
            status_partial_failed: "Not fully delivered (failed",
            status_waiting: "Waiting for approval",
            status_receiving: "Receiving",
            status_received: "Received",
            status_rejected: "Declined",
            status_failed: "Failed",
            status_cancelled: "Cancelled",
            read_label: "Read",
            d_sending: "Sending",
            d_sent: "Sent",
            d_read: "Read",
            d_queued: "Queued",
            d_received: "Received",
            d_synced: "Synced",
            d_failed: "Failed",
            footer: "Exported by OrbDrop. Attachments are not included; this is not a full backup or restore file.",
        }
    } else {
        HtmlLabels {
            lang_attr: "zh-CN",
            chat_history: "聊天记录",
            mode_direct: "一对一",
            mode_broadcast: "群发",
            mode_group: "群聊",
            meta_type: "会话类型",
            meta_name: "会话名称",
            meta_id: "会话 ID",
            meta_participants: "参与者",
            meta_exported_at: "导出时间",
            meta_app_version: "OrbDrop 版本",
            meta_format_version: "导出格式版本",
            notice_title: "附件未包含",
            notice_body: "本导出只包含消息文字与文件记录元数据，图片和文件本体均未包含。标为「本机已缺失」的图片或文件，表示本机对应的文件已不可用。",
            messages: "消息",
            files: "文件传输记录",
            empty_messages: "这个会话里没有消息。",
            empty_files: "这个会话里没有文件传输记录。",
            me: "我",
            image_label: "[图片]",
            dir_label: "文件夹",
            upload_label: "写入共享项",
            direction_out: "发送",
            direction_in: "接收",
            attachment_present: "本机可用（未包含）",
            attachment_missing: "本机已缺失",
            file_present: "本机可用（未包含）",
            file_missing: "本机已缺失",
            file_unknown: "位置未知",
            status_sending: "发送中",
            status_sent: "已发送",
            status_done: "已完成",
            status_partial_failed: "未完全送达（失败",
            status_waiting: "等待接收",
            status_receiving: "接收中",
            status_received: "已接收",
            status_rejected: "已拒绝",
            status_failed: "失败",
            status_cancelled: "已取消",
            read_label: "已读",
            d_sending: "发送中",
            d_sent: "已发送",
            d_read: "已读",
            d_queued: "等待发送",
            d_received: "已接收",
            d_synced: "已同步",
            d_failed: "未送达",
            footer: "由 OrbDrop 导出。不含附件本体，不是完整备份 / 恢复文件。",
        }
    }
}

impl HtmlLabels {
    fn mode(&self, mode: &str) -> &'static str {
        match mode {
            "broadcast" => self.mode_broadcast,
            "group" => self.mode_group,
            _ => self.mode_direct,
        }
    }

    fn delivery(&self, key: &str) -> String {
        let text = match key {
            "sending" => self.d_sending,
            "sent" => self.d_sent,
            "read" => self.d_read,
            "queued" => self.d_queued,
            "received" => self.d_received,
            "synced" => self.d_synced,
            "failed" => self.d_failed,
            other => return other.to_string(),
        };
        text.to_string()
    }
}

fn message_status_text(labels: &HtmlLabels, m: &ExportedMessage) -> Option<String> {
    if let Some(delivery) = &m.delivery {
        return Some(labels.delivery(delivery));
    }
    if m.from_me {
        if let Some(deliveries) = &m.deliveries {
            if !deliveries.is_empty() {
                return Some(format!(
                    "{} {}/{}",
                    labels.read_label,
                    m.read_count.unwrap_or(0),
                    deliveries.len()
                ));
            }
        }
    }
    None
}

fn file_status_text(labels: &HtmlLabels, f: &ExportedFile) -> String {
    if f.from_me {
        if f.sending {
            return format!("{} {}%", labels.status_sending, f.pct);
        }
        if f.failed > 0 {
            return if f.targets > 0 {
                format!(
                    "{} {}/{})",
                    labels.status_partial_failed, f.failed, f.targets
                )
            } else {
                labels.status_failed.to_string()
            };
        }
        if f.targets > 0 {
            return labels.status_sent.to_string();
        }
        return labels.status_done.to_string();
    }
    match f.invite_state.as_str() {
        "pending" => labels.status_waiting.to_string(),
        "accepted" => format!("{} {}%", labels.status_receiving, f.pct),
        "received" => labels.status_received.to_string(),
        "rejected" => labels.status_rejected.to_string(),
        "failed" => labels.status_failed.to_string(),
        "cancelled" => labels.status_cancelled.to_string(),
        "" => String::new(),
        other => other.to_string(),
    }
}

const HTML_STYLE: &str = r#"
*{box-sizing:border-box}
html{color-scheme:light}
body{margin:0;background:#f5f6f8;color:#1f2328;font-family:-apple-system,BlinkMacSystemFont,"Segoe UI","Microsoft YaHei","PingFang SC",sans-serif;line-height:1.55}
.page{max-width:920px;margin:0 auto;padding:28px 18px 48px}
.head h1{margin:0 0 6px;font-size:24px;word-break:break-word}
.sub{margin:0;color:#57606a;font-size:13px}
.meta{margin:18px 0;background:#fff;border:1px solid #d8dee4;border-radius:10px;padding:14px 16px}
.meta dl{display:grid;grid-template-columns:max-content 1fr;gap:6px 14px;margin:0;font-size:13px}
.meta dt{color:#57606a}
.meta dd{margin:0;word-break:break-word}
.notice{margin:0 0 20px;padding:12px 14px;border:1px solid #d4a72c;background:#fff8c5;border-radius:10px;font-size:13px}
.notice p{margin:4px 0 0}
h2{font-size:16px;margin:24px 0 10px}
.count{font-weight:400;color:#57606a;margin-left:6px;font-size:13px}
.empty{color:#57606a;font-size:13px;padding:10px 0}
.msg,.file{background:#fff;border:1px solid #d8dee4;border-radius:10px;padding:10px 12px;margin:8px 0}
.msg.me{border-color:#9ecbff;background:#f6faff}
.msg-top,.file-meta{display:flex;flex-wrap:wrap;gap:8px;align-items:baseline;font-size:12px;color:#57606a}
.sender,.file-name{color:#1f2328;font-weight:600;font-size:14px;word-break:break-word}
.badge,.tag{display:inline-block;font-size:11px;color:#57606a;background:#eaeef2;border-radius:999px;padding:1px 6px;font-weight:400}
.state{color:#57606a}
.text{margin-top:6px;white-space:pre-wrap;word-break:break-word}
.quote{margin:6px 0 0;padding:6px 10px;border-left:3px solid #d0d7de;background:#f6f8fa;color:#57606a;font-size:13px;white-space:pre-wrap;word-break:break-word}
.image{margin-top:6px;padding:8px 10px;border:1px dashed #d0d7de;border-radius:8px;font-size:13px;color:#57606a;word-break:break-word}
.file-name{margin-bottom:4px}
.file-meta code{font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;font-size:11px;word-break:break-all}
.missing{color:#cf222e}
footer{margin-top:28px;color:#57606a;font-size:12px;border-top:1px solid #d8dee4;padding-top:12px}
@media (max-width:560px){.page{padding:18px 12px 36px}.meta dl{grid-template-columns:1fr;gap:2px}.meta dt{margin-top:6px}}
"#;

/// 导出成自包含 HTML（人类可读；所有用户文本均经 HTML 转义）。
pub fn render_html(doc: &ChatExport, lang: &str) -> String {
    let l = html_labels(lang);
    let mut out = String::with_capacity(4096 + doc.messages.len() * 360 + doc.files.len() * 260);
    out.push_str("<!doctype html>\n<html lang=\"");
    out.push_str(l.lang_attr);
    out.push_str("\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<title>");
    push_escaped(&mut out, &doc.conversation.title);
    out.push_str(" · ");
    out.push_str(l.chat_history);
    out.push_str("</title>\n<style>");
    out.push_str(HTML_STYLE);
    out.push_str("</style>\n</head>\n<body>\n<main class=\"page\">\n<header class=\"head\">\n<h1>");
    push_escaped(&mut out, &doc.conversation.title);
    out.push_str("</h1>\n<p class=\"sub\">");
    out.push_str(l.mode(&doc.conversation.mode));
    let _ = write!(
        out,
        " · {} {} · {} {}</p>\n</header>\n",
        l.messages, doc.counts.messages, l.files, doc.counts.files
    );

    out.push_str("<section class=\"meta\"><dl>\n");
    push_meta_row(&mut out, l.meta_type, l.mode(&doc.conversation.mode));
    push_meta_row(&mut out, l.meta_name, &doc.conversation.name);
    push_meta_row(&mut out, l.meta_id, &doc.conversation.id);
    let mut participants = String::new();
    for (i, p) in doc.conversation.participants.iter().enumerate() {
        if i > 0 {
            participants.push_str(", ");
        }
        participants.push_str(&p.name);
        if p.is_self {
            participants.push(' ');
            participants.push('(');
            participants.push_str(l.me);
            participants.push(')');
        }
    }
    push_meta_row(&mut out, l.meta_participants, &participants);
    push_meta_row(&mut out, l.meta_exported_at, &doc.exported_at);
    push_meta_row(&mut out, l.meta_app_version, &doc.app_version);
    let _ = writeln!(
        out,
        "  <dt>{}</dt><dd>{}</dd>\n</dl></section>",
        l.meta_format_version, doc.format_version
    );

    out.push_str("<section class=\"notice\"><strong>");
    out.push_str(l.notice_title);
    out.push_str("</strong><p>");
    out.push_str(l.notice_body);
    out.push_str("</p></section>\n");

    let _ = writeln!(out, "<section>\n<h2>{} <span class=\"count\">{}</span></h2>", l.messages, doc.messages.len());
    if doc.messages.is_empty() {
        let _ = writeln!(out, "<p class=\"empty\">{}</p>", l.empty_messages);
    } else {
        for m in &doc.messages {
            out.push_str("<article class=\"msg");
            if m.from_me {
                out.push_str(" me");
            }
            out.push_str("\">\n<div class=\"msg-top\"><span class=\"sender\">");
            push_escaped(&mut out, &m.from_name);
            out.push_str("</span>");
            if m.from_me {
                let _ = write!(out, "<span class=\"badge\">{}</span>", l.me);
            }
            out.push_str("<time>");
            push_escaped(&mut out, if m.time.is_empty() { "—" } else { &m.time });
            out.push_str("</time>");
            if let Some(status) = message_status_text(&l, m) {
                if !status.is_empty() {
                    out.push_str("<span class=\"state\">");
                    push_escaped(&mut out, &status);
                    out.push_str("</span>");
                }
            }
            out.push_str("</div>\n");
            if let Some(q) = &m.quote {
                out.push_str("<blockquote class=\"quote\">");
                if !q.from_me && !q.from_name.trim().is_empty() {
                    push_escaped(&mut out, &q.from_name);
                    out.push_str(": ");
                }
                push_escaped(&mut out, &q.text);
                out.push_str("</blockquote>\n");
            }
            if m.image {
                out.push_str("<div class=\"image\">");
                out.push_str(l.image_label);
                out.push(' ');
                push_escaped(&mut out, if m.name.is_empty() { "—" } else { &m.name });
                if m.size > 0 {
                    let _ = write!(out, " · {} B", m.size);
                }
                out.push_str(" · ");
                let (state_text, missing) = match m.attachment_state.as_str() {
                    "present" => (l.attachment_present, false),
                    _ => (l.attachment_missing, true),
                };
                out.push_str("<span class=\"");
                out.push_str(if missing { "missing" } else { "state" });
                out.push_str("\">");
                out.push_str(state_text);
                out.push_str("</span></div>\n");
            } else if !m.text.is_empty() {
                out.push_str("<div class=\"text\">");
                push_escaped(&mut out, &m.text);
                out.push_str("</div>\n");
            }
            out.push_str("</article>\n");
        }
    }
    out.push_str("</section>\n");

    let _ = writeln!(out, "<section>\n<h2>{} <span class=\"count\">{}</span></h2>", l.files, doc.files.len());
    if doc.files.is_empty() {
        let _ = writeln!(out, "<p class=\"empty\">{}</p>", l.empty_files);
    } else {
        for f in &doc.files {
            out.push_str("<article class=\"file\">\n<div class=\"file-name\">");
            push_escaped(&mut out, &f.name);
            if f.is_dir {
                let _ = write!(out, " <span class=\"tag\">{}</span>", l.dir_label);
            }
            if f.upload {
                let _ = write!(out, " <span class=\"tag\">{}</span>", l.upload_label);
            }
            out.push_str("</div>\n<div class=\"file-meta\">");
            let _ = write!(
                out,
                "<span>{}</span>",
                if f.from_me { l.direction_out } else { l.direction_in }
            );
            out.push_str("<span>");
            push_escaped(&mut out, &f.size);
            if f.bytes > 0 {
                let _ = write!(out, " · {} B", f.bytes);
            }
            out.push_str("</span><time>");
            push_escaped(&mut out, if f.time.is_empty() { "—" } else { &f.time });
            out.push_str("</time>");
            let status = file_status_text(&l, f);
            if !status.is_empty() {
                out.push_str("<span class=\"state\">");
                push_escaped(&mut out, &status);
                out.push_str("</span>");
            }
            let (state_text, missing) = match f.local_file_state.as_str() {
                "present" => (l.file_present, false),
                "missing" => (l.file_missing, true),
                _ => (l.file_unknown, false),
            };
            out.push_str("<span class=\"");
            out.push_str(if missing { "missing" } else { "state" });
            out.push_str("\">");
            out.push_str(state_text);
            out.push_str("</span>");
            if !f.local_path.is_empty() {
                out.push_str("<code>");
                push_escaped(&mut out, &f.local_path);
                out.push_str("</code>");
            }
            out.push_str("</div>\n</article>\n");
        }
    }
    out.push_str("</section>\n<footer>");
    push_escaped(&mut out, &format!("{} · {}", l.footer, doc.app_version));
    out.push_str("</footer>\n</main>\n</body>\n</html>\n");
    out
}

fn push_meta_row(out: &mut String, label: &str, value: &str) {
    out.push_str("  <dt>");
    push_escaped(out, label);
    out.push_str("</dt><dd>");
    push_escaped(out, value);
    out.push_str("</dd>\n");
}

// ── 写盘 ────────────────────────────────────────────────────────────────────

fn safe_file_stem(title: &str) -> String {
    let mut out = String::new();
    for ch in title.chars() {
        if ch.is_control() {
            continue;
        }
        let replaced = match ch {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            other => other,
        };
        out.push(replaced);
        if out.chars().count() >= 60 {
            break;
        }
    }
    let trimmed = out
        .trim_matches(|c: char| c.is_whitespace() || c == '.')
        .to_string();
    if trimmed.is_empty() {
        "chat-history".to_string()
    } else {
        trimmed
    }
}

fn export_file_name(title: &str, format: &str, now_ms: u64) -> String {
    let stamp = Utc
        .timestamp_millis_opt(now_ms.min(i64::MAX as u64) as i64)
        .single()
        .map(|dt| dt.format("%Y%m%d-%H%M%S").to_string())
        .unwrap_or_else(|| now_ms.to_string());
    format!(
        "OrbDrop-{}-{}.{}",
        safe_file_stem(title),
        stamp,
        if format == "html" { "html" } else { "json" }
    )
}

fn unique_file_name(dir: &Path, name: &str) -> String {
    if !dir.join(name).exists() {
        return name.to_string();
    }
    let path = Path::new(name);
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("chat-history");
    let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("json");
    for n in 2..1000u32 {
        let candidate = format!("{stem}-{n}.{ext}");
        if !dir.join(&candidate).exists() {
            return candidate;
        }
    }
    format!("{stem}-{}.{}", std::process::id(), ext)
}

fn mobile_export_dir() -> PathBuf {
    config::data_dir()
        .join(MOBILE_EXPORT_DIR)
        .join(MOBILE_EXPORT_SUBDIR)
}

fn sweep_mobile_exports(dir: &Path) {
    let now = SystemTime::now();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let Ok(modified) = meta.modified() else {
            continue;
        };
        let expired = now
            .duration_since(modified)
            .map(|age| age > MOBILE_EXPORT_MAX_AGE)
            .unwrap_or(false);
        if expired {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// 防止用户把导出文件写进 OrbDrop 自己的聊天记录目录（覆盖原始数据）。
fn inside_chat_vault(target: &Path) -> bool {
    let vault = config::data_dir().join("chat-vault");
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let vault = canon(&vault);
    // 比对父目录（校验目标时它一定存在，能拿到与 vault 同一种规范化前缀；Windows 上是 `\\?\C:\…`）。
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let parent = canon(parent);
    parent == vault || parent.starts_with(&vault)
}

fn validate_target(path: &Path) -> Result<(), String> {
    if path.as_os_str().is_empty() {
        return Err("导出路径为空".to_string());
    }
    if path.is_dir() {
        return Err(format!("导出路径是一个文件夹：{}", path.display()));
    }
    if path.file_name().is_none() {
        return Err(format!("导出路径缺少文件名：{}", path.display()));
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if !parent.is_dir() {
        return Err(format!("保存目录不存在：{}", parent.display()));
    }
    if inside_chat_vault(path) {
        return Err("不能把导出文件写进 OrbDrop 的聊天记录目录".to_string());
    }
    Ok(())
}

/// 生成导出内容并写入目标路径：
/// - `target` 有值 = 写到用户选定的路径（桌面保存对话框）；
/// - `target` 为空 = 写到 `<数据目录>/export/chats/`（移动端后备，随后由原生保存到系统）。
pub fn export_chat(
    ctx: &ExportContext,
    snapshot: &chat::Snapshot,
    groups: &[GroupView],
    mode: &str,
    id: &str,
    target: Option<&str>,
    format: Option<&str>,
    lang: &str,
    now_ms: u64,
) -> Result<ChatExportResult, String> {
    let doc = build_export(ctx, snapshot, groups, mode, id, now_ms, lang)?;
    let resolved_format = normalize_format(format, target)?;
    let bytes = match resolved_format {
        "html" => render_html(&doc, lang).into_bytes(),
        _ => render_json(&doc)?,
    };

    let (path, file_name) = match target.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => {
            let path = PathBuf::from(raw);
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            (path, name)
        }
        None => {
            let dir = mobile_export_dir();
            std::fs::create_dir_all(&dir)
                .map_err(|e| format!("创建导出目录失败（{}）：{e}", dir.display()))?;
            sweep_mobile_exports(&dir);
            let name = unique_file_name(
                &dir,
                &export_file_name(&doc.conversation.title, resolved_format, now_ms),
            );
            (dir.join(&name), name)
        }
    };

    validate_target(&path)?;
    config::write_atomic(&path, &bytes)
        .map_err(|e| format!("写入导出文件失败（{}）：{e}", path.display()))?;

    Ok(ChatExportResult {
        path: path.to_string_lossy().to_string(),
        file_name,
        format: resolved_format.to_string(),
        message_count: doc.messages.len(),
        file_count: doc.files.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::{ChatMessage, Delivery};
    use crate::group::Member;
    use std::sync::Arc;

    fn context() -> ExportContext {
        ExportContext {
            own_id: "me".into(),
            own_name: "我的电脑".into(),
            remarks: HashMap::from([("peer-a".to_string(), "客厅电脑".to_string())]),
            device_names: HashMap::from([
                ("peer-a".to_string(), "Peer-A".to_string()),
                ("peer-b".to_string(), "Peer-B".to_string()),
                ("peer-empty".to_string(), "空会话设备".to_string()),
            ]),
            app_version: "0.3.8".into(),
        }
    }

    fn msg(
        id: &str,
        from_me: bool,
        from_name: &str,
        text: &str,
        at: u64,
        delivery: Delivery,
        batch_id: Option<&str>,
    ) -> ChatMessage {
        ChatMessage {
            id: id.into(),
            from_me,
            from_name: from_name.into(),
            text: text.into(),
            at,
            delivery,
            targets: if from_me {
                vec!["peer-a".into()]
            } else {
                Vec::new()
            },
            batch_id: batch_id.map(|s| s.to_string()),
            quote: None,
            image: false,
            name: String::new(),
            size: 0,
        }
    }

    fn view(msg: ChatMessage, path: &str) -> ChatMessageView {
        ChatMessageView {
            msg,
            path: path.into(),
        }
    }

    fn file_msg(
        id: &str,
        from_me: bool,
        name: &str,
        at: u64,
        path: &str,
        group_id: &str,
        chat_batch_id: &str,
    ) -> ChatFileMsg {
        ChatFileMsg {
            id: id.into(),
            at,
            from_me,
            name: name.into(),
            is_dir: false,
            peer_id: if from_me { String::new() } else { "peer-a".into() },
            size: "1.5 MB".into(),
            targets: 2,
            failed: 1,
            pct: 50,
            sending: false,
            batch_id: "push-1".into(),
            chat_batch_id: chat_batch_id.into(),
            group_id: group_id.into(),
            per_targets: vec![
                ChatFileTarget {
                    peer_id: "peer-a".into(),
                    invite_id: "inv-1".into(),
                    state: "done".into(),
                },
                ChatFileTarget {
                    peer_id: "peer-b".into(),
                    invite_id: "inv-2".into(),
                    state: "failed".into(),
                },
            ],
            invite_id: "inv-1".into(),
            upload: false,
            invite_state: if from_me {
                String::new()
            } else {
                "pending".into()
            },
            received: 10,
            bytes: 20,
            path: path.into(),
            count: 1,
            live: false,
            quote: None,
        }
    }

    fn convo(peer_id: &str, messages: Vec<ChatMessageView>, files: Vec<ChatFileMsg>) -> crate::chat::PeerConvoView {
        crate::chat::PeerConvoView {
            peer_id: peer_id.into(),
            messages,
            files,
            read_at: 0,
            unread: 0,
        }
    }

    #[test]
    fn direct_export_keeps_order_fields_and_marks_missing_attachments() {
        let dir = crate::test_support::TestDir::new("chat_export_direct");
        let image_file = dir.join("图片-1.png");
        std::fs::write(&image_file, b"PNG!").unwrap();
        let doc_file = dir.join("报告.pdf");
        std::fs::write(&doc_file, b"%PDF").unwrap();

        let mut quoted = msg(
            "m2",
            true,
            "",
            "第二条",
            200,
            Delivery::Sent,
            Some("batch-1"),
        );
        quoted.targets = vec!["peer-a".into(), "peer-b".into()];
        quoted.quote = Some(ChatQuote {
            id: "m1".into(),
            text: "你好".into(),
            from_me: false,
            from_name: "Peer-A".into(),
        });
        let mut image_msg = msg("m3", true, "", "", 300, Delivery::Sent, None);
        image_msg.image = true;
        image_msg.name = "图片-1.png".into();
        image_msg.size = 4;
        let mut missing_image = msg("m4", false, "Peer-A", "", 400, Delivery::Received, None);
        missing_image.image = true;
        missing_image.name = "缺.png".into();
        missing_image.size = 9;

        // 故意不按时间排：导出必须按 `at` 稳定排好。
        let snapshot = chat::Snapshot {
            convos: vec![convo(
                "peer-a",
                vec![
                    view(image_msg, &image_file.to_string_lossy()),
                    view(msg("m1", false, "Peer-A", "你好", 100, Delivery::Received, None), ""),
                    view(missing_image, &dir.join("does-not-exist.png").to_string_lossy()),
                    view(quoted, ""),
                ],
                vec![
                    file_msg(
                        "f2",
                        false,
                        "收到的.zip",
                        250,
                        &dir.join("gone.zip").to_string_lossy(),
                        "",
                        "",
                    ),
                    file_msg("f1", true, "报告.pdf", 150, &doc_file.to_string_lossy(), "", ""),
                    file_msg("f3", true, "未知.bin", 350, "", "", ""),
                ],
            )],
            batches: Vec::new(),
            unread: 0,
        };

        let doc = build_export(&context(), &snapshot, &[], "direct", "peer-a", 1_700_000_000_000, "zh-CN")
            .expect("direct export");
        assert_eq!(doc.format, EXPORT_FORMAT);
        assert_eq!(doc.format_version, EXPORT_FORMAT_VERSION);
        assert_eq!(doc.app_version, "0.3.8");
        assert_eq!(doc.exported_at_ms, 1_700_000_000_000);
        assert!(doc.exported_at.starts_with("2023-11-14T"));
        assert!(!doc.attachments_included);
        assert_eq!(doc.conversation.mode, "direct");
        assert_eq!(doc.conversation.id, "peer-a");
        assert_eq!(doc.conversation.title, "客厅电脑");
        assert_eq!(doc.conversation.name, "客厅电脑");
        assert_eq!(doc.conversation.participants[0].name, "我的电脑");
        assert!(doc.conversation.participants[0].is_self);
        assert_eq!(doc.conversation.participants[1].name, "客厅电脑");

        assert_eq!(doc.counts.messages, 4);
        assert_eq!(doc.counts.files, 3);
        let ids: Vec<&str> = doc.messages.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["m1", "m2", "m3", "m4"], "按时间稳定排序");

        let m1 = &doc.messages[0];
        assert_eq!(m1.from_id, "peer-a");
        assert_eq!(m1.from_name, "客厅电脑", "备注优先于消息里的历史名");
        assert_eq!(m1.delivery.as_deref(), Some("received"));
        assert_eq!(m1.kind, "text");
        assert_eq!(m1.attachment_state, "none");

        let m2 = &doc.messages[1];
        assert_eq!(m2.kind, "text");
        assert!(m2.from_me);
        assert_eq!(m2.from_id, "me");
        assert_eq!(m2.from_name, "我的电脑");
        assert_eq!(m2.delivery.as_deref(), Some("sent"));
        assert_eq!(m2.batch_id.as_deref(), Some("batch-1"));
        assert_eq!(m2.targets, vec!["peer-a", "peer-b"]);
        let quote = m2.quote.as_ref().expect("引用块保留");
        assert_eq!(quote.text, "你好");
        assert_eq!(quote.from_name, "Peer-A");

        let m3 = &doc.messages[2];
        assert_eq!(m3.kind, "image");
        assert!(m3.image);
        assert_eq!(m3.attachment_state, "present");
        assert_eq!(m3.local_path, image_file.to_string_lossy());
        assert_eq!(m3.name, "图片-1.png");
        assert_eq!(m3.size, 4);

        let m4 = &doc.messages[3];
        assert_eq!(m4.attachment_state, "missing", "原图不在盘上要如实标出");
        assert!(m4.local_path.contains("does-not-exist.png"));

        let fids: Vec<&str> = doc.files.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(fids, vec!["f1", "f2", "f3"]);
        let f1 = &doc.files[0];
        assert_eq!(f1.direction, "outgoing");
        assert_eq!(f1.name, "报告.pdf");
        assert_eq!(f1.size, "1.5 MB");
        assert_eq!(f1.targets, 2);
        assert_eq!(f1.failed, 1);
        assert_eq!(f1.pct, 50);
        assert_eq!(f1.batch_id, "push-1");
        assert_eq!(f1.per_targets.len(), 2);
        assert_eq!(f1.local_file_state, "present");
        let f2 = &doc.files[1];
        assert_eq!(f2.direction, "incoming");
        assert_eq!(f2.invite_state, "pending");
        assert_eq!(f2.local_file_state, "missing");
        let f3 = &doc.files[2];
        assert_eq!(f3.local_file_state, "unknown");

        // JSON 输出可解析、键名为 camelCase，且明确 attachmentsIncluded=false。
        let json = render_json(&doc).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&json).unwrap();
        assert_eq!(value["format"], EXPORT_FORMAT);
        assert_eq!(value["attachmentsIncluded"], false);
        assert_eq!(value["counts"]["messages"], 4);
        assert_eq!(value["conversation"]["title"], "客厅电脑");
        assert_eq!(value["messages"][2]["attachmentState"], "present");
        assert_eq!(value["files"][1]["localFileState"], "missing");

        // 写盘导出：目标文件生成且可解析；原聊天记录/原文件一个字节都不动。
        let before_blob = std::fs::read(&image_file).unwrap();
        let before_doc = std::fs::read(&doc_file).unwrap();
        let target = dir.join("导出.json");
        let result = export_chat(
            &context(),
            &snapshot,
            &[],
            "direct",
            "peer-a",
            Some(&target.to_string_lossy()),
            Some("json"),
            "zh-CN",
            1_700_000_000_000,
        )
        .unwrap();
        assert_eq!(result.format, "json");
        assert_eq!(result.message_count, 4);
        assert_eq!(result.file_count, 3);
        assert_eq!(result.file_name, "导出.json");
        let written: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&target).unwrap()).unwrap();
        assert_eq!(written["messages"].as_array().unwrap().len(), 4);
        assert_eq!(std::fs::read(&image_file).unwrap(), before_blob);
        assert_eq!(std::fs::read(&doc_file).unwrap(), before_doc);
        assert_eq!(
            snapshot.convos[0].messages.len(),
            4,
            "内存里的快照未被动过"
        );
    }

    #[test]
    fn empty_direct_export_is_valid() {
        let snapshot = chat::Snapshot {
            convos: Vec::new(),
            batches: Vec::new(),
            unread: 0,
        };
        let doc = build_export(&context(), &snapshot, &[], "direct", "peer-empty", 1000, "zh-CN")
            .expect("空会话也能导出");
        assert_eq!(doc.conversation.title, "空会话设备");
        assert!(doc.messages.is_empty());
        assert!(doc.files.is_empty());
        assert_eq!(doc.counts.messages, 0);
        assert_eq!(doc.counts.files, 0);
        assert!(!doc.attachments_included);
    }

    #[test]
    fn empty_id_and_unknown_mode_are_rejected() {
        let snapshot = chat::Snapshot {
            convos: Vec::new(),
            batches: Vec::new(),
            unread: 0,
        };
        assert!(build_export(&context(), &snapshot, &[], "direct", "   ", 0, "zh-CN").is_err());
        assert!(build_export(&context(), &snapshot, &[], "unknown", "x", 0, "zh-CN").is_err());
    }

    #[test]
    fn broadcast_export_dedups_copies_and_keeps_only_own_batch_items() {
        let snapshot = chat::Snapshot {
            convos: vec![
                convo(
                    "peer-a",
                    vec![
                        view(
                            msg("m2", true, "", "第二条", 200, Delivery::Sent, Some("batch-1")),
                            "",
                        ),
                        view(
                            msg("m1", true, "", "第一条", 100, Delivery::Read, Some("batch-1")),
                            "",
                        ),
                        view(
                            msg("m3", true, "", "别的群发", 300, Delivery::Sent, Some("batch-other")),
                            "",
                        ),
                        view(
                            msg("m4", false, "Peer-A", "回复", 400, Delivery::Received, None),
                            "",
                        ),
                    ],
                    vec![
                        file_msg("f1", true, "报告.pdf", 150, "/tmp/report.pdf", "", "batch-1"),
                        file_msg("f2", true, "别的.zip", 250, "", "", "batch-other"),
                        file_msg("f3", false, "收到.bin", 350, "", "", "batch-1"),
                    ],
                ),
                convo(
                    "peer-b",
                    vec![
                        // 同一消息 id 的另一台副本：按 id 去重，只留一份。
                        view(
                            msg("m1", true, "", "第一条", 100, Delivery::Sent, Some("batch-1")),
                            "",
                        ),
                    ],
                    vec![file_msg("f1", true, "报告.pdf", 150, "/tmp/report.pdf", "", "batch-1")],
                ),
            ],
            batches: vec![ChatBatch {
                id: "batch-1".into(),
                name: "团队".into(),
                members: vec!["peer-a".into(), "peer-b".into()],
            }],
            unread: 0,
        };
        let doc = build_export(&context(), &snapshot, &[], "broadcast", "batch-1", 5000, "zh-CN")
            .expect("broadcast export");
        assert_eq!(doc.conversation.mode, "broadcast");
        assert_eq!(doc.conversation.title, "群发 · 团队");
        assert_eq!(doc.conversation.name, "团队");
        let ids: Vec<&str> = doc.messages.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["m1", "m2"], "只留本机发出、属于这份名单的消息并去重");
        assert_eq!(doc.messages[0].delivery.as_deref(), Some("read"));
        let per_target = doc.messages[0].deliveries.as_ref().expect("群发逐台状态");
        assert_eq!(per_target.get("peer-a").map(String::as_str), Some("read"));
        assert_eq!(per_target.get("peer-b").map(String::as_str), Some("sent"));
        let fids: Vec<&str> = doc.files.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(fids, vec!["f1"], "文件记录同样只看本机发出并去重");
        let names: Vec<&str> = doc
            .conversation
            .participants
            .iter()
            .map(|p| p.name.as_str())
            .collect();
        assert_eq!(names, vec!["我的电脑", "客厅电脑", "Peer-B"]);
        assert!(build_export(&context(), &snapshot, &[], "broadcast", "nope", 0, "zh-CN").is_err());
    }

    #[test]
    fn group_export_orders_by_at_from_seq_and_filters_files() {
        let dir = crate::test_support::TestDir::new("chat_export_group");
        let image = dir.join("群图.png");
        std::fs::write(&image, b"IMG").unwrap();

        let mut own_image = GroupMsgView {
            id: "g3".into(),
            from: "me".into(),
            from_name: String::new(),
            text: String::new(),
            at: 200,
            seq: 1,
            from_me: true,
            delivery: HashMap::from([
                ("peer-a".to_string(), Delivery::Sent),
                ("peer-b".to_string(), Delivery::Read),
            ]),
            read_count: 1,
            image: true,
            name: "群图.png".into(),
            size: 3,
            path: image.to_string_lossy().to_string(),
            quote: None,
        };
        own_image.quote = Some(ChatQuote {
            id: "g1".into(),
            text: "你好".into(),
            from_me: false,
            from_name: "Alice".into(),
        });
        let group = GroupView {
            id: "g1".into(),
            name: String::new(),
            rev: 1,
            created_by: "me".into(),
            members: vec![
                Member {
                    id: "peer-a".into(),
                    name: "Alice".into(),
                    pubkey: String::new(),
                },
                Member {
                    id: "peer-b".into(),
                    name: "Bob".into(),
                    pubkey: String::new(),
                },
            ],
            declined: Vec::new(),
            messages: vec![
                // 故意乱序：导出应按 (at, from, seq) 排。
                own_image,
                GroupMsgView {
                    id: "g2".into(),
                    from: "peer-b".into(),
                    from_name: "Bob".into(),
                    text: "B 先说".into(),
                    at: 100,
                    seq: 1,
                    from_me: false,
                    delivery: HashMap::new(),
                    read_count: 0,
                    image: false,
                    name: String::new(),
                    size: 0,
                    path: String::new(),
                    quote: None,
                },
                GroupMsgView {
                    id: "g1".into(),
                    from: "peer-a".into(),
                    from_name: "Alice".into(),
                    text: "A 先说".into(),
                    at: 100,
                    seq: 1,
                    from_me: false,
                    delivery: HashMap::new(),
                    read_count: 0,
                    image: false,
                    name: String::new(),
                    size: 0,
                    path: String::new(),
                    quote: None,
                },
            ],
            read_pos: None,
            unread: 0,
            missing: 0,
        };
        let snapshot = chat::Snapshot {
            convos: vec![
                convo(
                    "peer-a",
                    Vec::new(),
                    vec![
                        file_msg("gf1", true, "群文件.zip", 150, &dir.join("gf1.zip").to_string_lossy(), "g1", ""),
                        file_msg("other", true, "别群.zip", 151, "", "g2", ""),
                    ],
                ),
                convo(
                    "peer-b",
                    Vec::new(),
                    vec![file_msg("gf1", true, "群文件.zip", 150, "", "g1", "")],
                ),
            ],
            batches: Vec::new(),
            unread: 0,
        };
        let doc = build_export(&context(), &snapshot, &[group.clone()], "group", "g1", 9000, "zh-CN")
            .expect("group export");
        assert_eq!(doc.conversation.mode, "group");
        // 标题 / 发言人与界面同一口径：备注优先 → 设备表真名 → 名册名。
        assert_eq!(doc.conversation.title, "客厅电脑、Peer-B");
        assert_eq!(doc.conversation.name, "");
        let ids: Vec<&str> = doc.messages.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["g1", "g2", "g3"], "按 (at, from, seq) 排序");
        assert_eq!(doc.messages[0].from_name, "客厅电脑", "备注优先");
        assert_eq!(doc.messages[1].from_name, "Bob", "无备注时保留消息里的发送方名");
        let g3 = &doc.messages[2];
        assert_eq!(g3.from_id, "me");
        assert_eq!(g3.from_name, "我的电脑");
        assert_eq!(g3.seq, Some(1));
        assert_eq!(g3.read_count, Some(1));
        let deliveries = g3.deliveries.as_ref().expect("群消息逐成员状态");
        assert_eq!(deliveries.get("peer-a").map(String::as_str), Some("sent"));
        assert_eq!(deliveries.get("peer-b").map(String::as_str), Some("read"));
        assert_eq!(g3.attachment_state, "present");
        assert_eq!(g3.quote.as_ref().unwrap().text, "你好");
        let fids: Vec<&str> = doc.files.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(fids, vec!["gf1"], "只留这个群的文件记录并去重");
        assert_eq!(doc.files[0].local_file_state, "missing");

        let en = build_export(&context(), &snapshot, &[group.clone()], "group", "g1", 9000, "en").unwrap();
        assert_eq!(en.conversation.title, "客厅电脑, Peer-B");
        let tw = build_export(&context(), &snapshot, &[group.clone()], "group", "g1", 9000, "zh-TW").unwrap();
        assert_eq!(tw.conversation.title, "客厅电脑, Peer-B");
        let ja = build_export(&context(), &snapshot, &[group], "group", "g1", 9000, "ja").unwrap();
        assert_eq!(ja.conversation.title, "客厅电脑, Peer-B");
    }

    #[test]
    fn html_export_escapes_user_content_and_marks_missing_attachments() {
        let dir = crate::test_support::TestDir::new("chat_export_html");
        let snapshot = chat::Snapshot {
            convos: vec![convo(
                "peer-a",
                vec![
                    view(
                        msg(
                            "m1",
                            false,
                            "Peer-A",
                            "<script>alert(\"x\")</script>\n第二行 & <b>",
                            100,
                            Delivery::Received,
                            None,
                        ),
                        "",
                    ),
                    view(
                        {
                            let mut m = msg("m2", true, "", "", 200, Delivery::Sent, None);
                            m.image = true;
                            m.name = "a&b<.png".into();
                            m.size = 5;
                            m
                        },
                        &dir.join("missing.png").to_string_lossy(),
                    ),
                ],
                vec![file_msg(
                    "f1",
                    true,
                    "报告&<x>.pdf",
                    150,
                    &dir.join("gone.pdf").to_string_lossy(),
                    "",
                    "",
                )],
            )],
            batches: Vec::new(),
            unread: 0,
        };
        let doc = build_export(&context(), &snapshot, &[], "direct", "peer-a", 1000, "zh-CN").unwrap();
        let html = render_html(&doc, "zh-CN");
        assert!(html.starts_with("<!doctype html>"));
        assert!(html.contains("<html lang=\"zh-CN\">"));
        assert!(html.contains("附件未包含"));
        assert!(html.contains("本机已缺失"));
        assert!(
            html.contains("&lt;script&gt;alert(&quot;x&quot;)&lt;/script&gt;"),
            "消息正文要转义"
        );
        assert!(!html.contains("<script>"), "不能出现未转义的脚本标签");
        assert!(html.contains("a&amp;b&lt;.png"));
        assert!(html.contains("报告&amp;&lt;x&gt;.pdf"));
        assert!(html.contains("客厅电脑"));
        assert!(html.contains("不是完整备份"));

        let en = render_html(&doc, "en");
        assert!(en.contains("<html lang=\"en\">"));
        assert!(en.contains("Attachments not included"));
        assert!(en.contains("Missing on this device"));
        assert!(en.contains("not a full backup"));

        // 非简体语言（繁體、日语、德语等）统一回退英文标签，绝不显示简体中文。
        for lang in ["zh-TW", "zh-Hant", "zh-HK", "zh-MO", "ja", "de"] {
            let html = render_html(&doc, lang);
            assert!(html.contains("<html lang=\"en\">"), "{lang}");
            assert!(html.contains("Attachments not included"), "{lang}");
            assert!(html.contains("Missing on this device"), "{lang}");
            assert!(!html.contains("附件未包含"), "{lang}");
            assert!(!html.contains("不是完整备份"), "{lang}");
        }
    }

    #[test]
    fn export_labels_only_use_chinese_for_simplified_chinese() {
        for lang in ["zh-CN", "zh-Hans", "zh-Hans-CN", "zh", "zh-SG", "zh_CN"] {
            assert!(is_zh_cn(lang), "{lang} 应视为简体中文");
            let labels = html_labels(lang);
            assert_eq!(labels.lang_attr, "zh-CN", "{lang}");
            assert_eq!(labels.chat_history, "聊天记录", "{lang}");
            assert_eq!(broadcast_title("团队", lang), "群发 · 团队", "{lang}");
            assert_eq!(broadcast_title("  ", lang), "群发 · 未命名群发", "{lang}");
        }
        for lang in [
            "en",
            "en-US",
            "zh-TW",
            "zh-Hant",
            "zh-Hant-TW",
            "zh-Hant-CN",
            "zh-HK",
            "zh-MO",
            "ja",
            "de",
            "fr",
            "",
            "   ",
        ] {
            assert!(!is_zh_cn(lang), "{lang} 不应视为简体中文");
            let labels = html_labels(lang);
            assert_eq!(labels.lang_attr, "en", "{lang}");
            assert_eq!(labels.chat_history, "Chat history", "{lang}");
            assert_eq!(broadcast_title("团队", lang), "Broadcast · 团队", "{lang}");
            assert_eq!(broadcast_title("", lang), "Broadcast · Untitled broadcast", "{lang}");
        }
    }

    #[test]
    fn format_and_filename_helpers_are_safe_and_predictable() {
        assert_eq!(normalize_format(Some("JSON"), None).unwrap(), "json");
        assert_eq!(normalize_format(Some("html"), None).unwrap(), "html");
        assert_eq!(normalize_format(Some("htm"), None).unwrap(), "html");
        assert_eq!(normalize_format(None, Some("C:/tmp/a.HTM")).unwrap(), "html");
        assert_eq!(normalize_format(None, Some("C:/tmp/a.json")).unwrap(), "json");
        assert_eq!(normalize_format(None, Some("C:/tmp/a")).unwrap(), "json");
        assert!(normalize_format(Some("pdf"), None).is_err());

        let stem = safe_file_stem("../a/b:c*?\"<>|\u{0007}  ");
        assert!(!stem.contains('/') && !stem.contains('\\') && !stem.contains(':'));
        assert!(!stem.contains('*') && !stem.contains('?') && !stem.contains('"'));
        assert!(!stem.contains('<') && !stem.contains('>') && !stem.contains('|'));
        assert!(!stem.contains('\u{0007}'));
        assert_eq!(safe_file_stem("   ...   "), "chat-history");
        let long = safe_file_stem(&"很长的名字".repeat(40));
        assert!(long.chars().count() <= 60);

        let name = export_file_name("客厅/电脑", "json", 1_700_000_000_000);
        assert!(name.starts_with("OrbDrop-客厅_电脑-"));
        assert!(name.ends_with(".json"));
        assert!(!name.contains('/'));
        let html_name = export_file_name("", "html", 1_700_000_000_000);
        assert!(html_name.starts_with("OrbDrop-chat-history-"));
        assert!(html_name.ends_with(".html"));
    }

    #[test]
    fn export_chat_rejects_bad_targets_with_readable_errors() {
        let dir = crate::test_support::TestDir::new("chat_export_bad_target");
        let snapshot = chat::Snapshot {
            convos: Vec::new(),
            batches: Vec::new(),
            unread: 0,
        };
        let as_dir = dir.to_string_lossy().to_string();
        let err = export_chat(
            &context(),
            &snapshot,
            &[],
            "direct",
            "peer-empty",
            Some(&as_dir),
            Some("json"),
            "zh-CN",
            1000,
        )
        .unwrap_err();
        assert!(err.contains("文件夹"), "{err}");

        let missing_parent = dir.join("nope").join("out.json");
        let err = export_chat(
            &context(),
            &snapshot,
            &[],
            "direct",
            "peer-empty",
            Some(&missing_parent.to_string_lossy()),
            Some("json"),
            "zh-CN",
            1000,
        )
        .unwrap_err();
        assert!(err.contains("保存目录不存在"), "{err}");

        let err = export_chat(
            &context(),
            &snapshot,
            &[],
            "direct",
            "peer-empty",
            Some("x.json"),
            Some("xml"),
            "zh-CN",
            1000,
        )
        .unwrap_err();
        assert!(err.contains("不支持的导出格式"), "{err}");
    }

    /// `ExportContext::from_state` 只读现有状态，不改动聊天库；顺带确认状态构造路径能编译。
    #[test]
    fn export_context_reads_state_without_touching_chat_store() {
        let dir = crate::test_support::TestDir::new("chat_export_ctx");
        let mut config = config::Config::default();
        config.device_name = "测试机".into();
        config
            .device_remarks
            .insert("peer-a".into(), "备注 A".into());
        let state = Arc::new(AppState::new(config, dir.join("config.toml")));
        let ctx = ExportContext::from_state(&state);
        assert_eq!(ctx.own_id, state.config.lock().device_id);
        assert_eq!(ctx.own_name, "测试机");
        assert_eq!(ctx.remarks.get("peer-a").map(String::as_str), Some("备注 A"));
        assert_eq!(ctx.app_version, env!("CARGO_PKG_VERSION"));
    }
}
