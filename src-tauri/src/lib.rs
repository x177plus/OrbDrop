#[cfg(desktop)]
pub mod autostart;
// bc 不能门控：pair.rs / server::proxy / routes_pair.rs 这些共享协议路径也用它的
// DAV_USER 常量与 profile 预写（后者在非 Win/mac 上因 locate_exe 返回 None 而自然空转）。
pub mod bc;
/// 会话里图片消息的**内容**（`<数据目录>/chat-vault/blobs/`）：消息本体只留元数据，
/// 字节单独一份文件；文件本身是封装格式（见 `envelope`）。
pub mod blobs;
pub mod chat;
/// 单会话本地归档 / 导出（JSON / HTML，不含附件本体）。
pub mod chat_export;
/// 系统剪贴板（安卓上的写剪贴板；桌面端没有这条命令，见模块注释）。
pub mod clipboard;
/// 长连接设备之间的剪贴板同步（申请制、当前文本/图片、不存历史）。
pub mod clipboard_sync;
pub mod config;
pub mod credential;
pub mod discover;
pub mod drag;
/// 会话数据的防随手查看封装（**不是加密**，见模块注释）。
pub mod envelope;
// 模块两端都编：桌面端自绘选择框用的 `fs_drives` / `fs_list` 在模块内按 desktop 门控、只在桌面登记；
// 而 `path_picks` 安卓端「重发文件消息」也要用，登记处不再带 `cfg(desktop)`。
pub mod fs_browse;
/// Windows 防火墙放行（N-06）：按程序路径检测/添加规则（非 Windows 空操作）。
pub mod firewall;
pub mod group;
pub mod group_identity;
#[cfg(desktop)]
pub mod hit_region;
/// 后端自己那几处原生文案（托盘 / 通知栏）的语言解析与翻译，见模块头。
pub mod i18n;
/// 对端自报标识符（设备 id / 共享项 id）的形态校验：它们会被当成本地路径段与 URL 路径段用。
pub mod ids;
/// 收件目录里的一项：删除本地副本（桌面右键 / 安卓长按同一个落点）。
pub mod inbox;
pub mod link;
/// 实况照片（Live Photo / Motion Photo）识别与静态主图提取。
pub mod live;
/// 接收端保存到相册时的实况容器转换（Google Motion Photo V2 / 小米 HyperOS 兼容）。
pub mod live_convert;
pub mod localsend;
pub mod log;
pub mod mirror;
/// 单测共用的临时目录守卫（与 `tests/common/mod.rs` 同一份源码；只在测试构建里存在）。
#[cfg(test)]
#[path = "../tests/common/mod.rs"]
mod test_support;
/// 移动端专属命令（收件目录列举/删除）：只在 Android 构建里登记。
#[cfg(mobile)]
pub mod mobile;
/// 把内部文件变成原样的文件再交给系统（会话图片要先解封装、按真实扩展名落一份）：
/// 「保存到手机」在安卓侧用，`open_path` 两端都用 —— 见模块头。
mod export;
pub mod net;
// 收到消息时手机通知栏里那一条（F-108）：桌面端是空操作，模块本身两平台都有
// （收消息那条路是共用的，调用点不该被 `cfg` 切成两半）。
pub mod notify;
#[cfg(desktop)]
pub mod orb_window;
pub mod pair;
pub mod pake;
/// 粘贴进来的图片：字节 → 暂存文件（会话里"发图片"走推送那条路，只认本机真实路径）。
pub mod paste;
pub mod peer_fs;
pub mod relay;
#[cfg(desktop)]
pub mod resource;
pub mod sas;
/// 全局显隐快捷键（F-03）：托盘/设置之外的窗口外入口。
#[cfg(desktop)]
pub mod shortcut;
pub mod server;
pub mod share;
pub mod state;
/// 表情包：本机收藏 + ChineseBQB / 斗图啦数据源。
pub mod stickers;
/// IPv4 网段（CIDR）判定与自报（F-107 §5）。
pub mod subnet;
pub mod system_settings;
#[cfg(mobile)]
pub mod sheet_scrim;
pub mod task;
pub mod transfer;
#[cfg(desktop)]
pub mod tray;
#[cfg(desktop)]
pub mod tray_card;
pub mod unsendable;
pub mod update;
pub mod ws;

use std::collections::HashSet;
#[cfg(test)]
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
#[cfg(desktop)]
use tauri::WebviewWindow;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_opener::OpenerExt;
use tokio::sync::mpsc;
use tracing::{debug, error, info, warn};

use config::{AppSettings, BlockedPeer, DownloadMode, OrbShape, PeerDevice, ShareItem, SharePeerGrant};
#[cfg(desktop)]
use config::{BcTarget, OrbPos, PickerFavorite};
use state::{AppState, LinkIntent};

// ---------------------------------------------------------------------------
// Tauri command payloads
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShareItemDto {
    pub id: String,
    pub name: String,
    pub path: String,
    pub created_at: String,
    pub broadcast_enabled: bool,
    /// 是否向远程面（/tree、/file、/s/、DAV、上传落点）开放点开头的隐藏项。
    pub include_hidden: bool,
    /// 是否允许对端写回这个共享项（上传、删除、WebDAV/BC 保存）。
    pub allow_write_back: bool,
    /// 指定设备范围：`null` = 所有长连接设备；数组 = 仅这些设备（每台自带写回 / 隐藏权限）。
    pub peer_access: Option<Vec<SharePeerGrant>>,
    /// 真去问文件系统，不按路径猜 —— 老前端那条 `shareIsDir`（"没有扩展名就算目录"）
    /// 会把 `D:\MyFolder.v2` 当文件，图标与展开箭头跟着错。
    pub is_dir: bool,
    /// 这一项此刻在磁盘上是否可达。路径被删 / 盘没挂载时是 `false`；
    /// 此时 `is_dir` / `size` / `item_count` 都只是中性兜底，界面应显示「路径不可用」。
    pub available: bool,
    /// 文件大小；目录永远是 `None`（那是递归遍历，不在列清单这条路上做）。
    pub size: Option<u64>,
    /// 目录的**直接**子项数；文件永远是 `None`。卡片副标题就显示它。
    pub item_count: Option<u64>,
    /// 共享项自身的修改时间（RFC3339；读不到为 `None`）。
    pub modified: Option<String>,
}

/// 共享项在文件系统上的样子。卡片副标题那两个数（「N 项」/ 大小）只能问文件系统，
/// 所以一次问清、一起带出去。
#[derive(Debug, Clone)]
struct ShareProbe {
    /// 路径此刻可达（metadata 成功）。不可达时另外两项只是中性兜底。
    available: bool,
    is_dir: bool,
    size: Option<u64>,
    item_count: Option<u64>,
    modified: Option<String>,
}

/// 问一次文件系统（同步；调用方负责放到阻塞线程上）。
#[cfg(test)]
fn probe_share(path: &Path) -> ShareProbe {
    probe_share_with_hidden(path, false)
}

fn probe_share_with_hidden(path: &Path, include_hidden: bool) -> ShareProbe {
    let Ok(meta) = std::fs::metadata(path) else {
        // 被删 / 无权限：连类型都不猜，两个数都给 `None`；`available=false`
        // 让界面说「路径不可用」，但**不自动下架** —— 用户可能把路径重新建回来。
        return ShareProbe {
            available: false,
            is_dir: false,
            size: None,
            item_count: None,
            modified: None,
        };
    };
    let modified = meta
        .modified()
        .ok()
        .map(|t| chrono::DateTime::<chrono::Utc>::from(t).to_rfc3339());
    if meta.is_dir() {
        ShareProbe {
            available: true,
            is_dir: true,
            size: None,
            item_count: count_children(path, include_hidden),
            modified,
        }
    } else {
        ShareProbe {
            available: true,
            is_dir: false,
            size: Some(meta.len()),
            item_count: None,
            modified,
        }
    }
}

/// 目录的直接子项数。**跳过 `.` 开头的项**：展开共享项走的是 `/tree`，那里也只有这一条过滤
/// —— 两个数对不上，用户会以为列表漏了东西。
///
/// 中途读错（权限、掉盘）返回 `None`：少一个数比报一个错的数好（同 `fs_browse::list_dir`
/// "静默少几项比报错更坏" 的另一面 —— 这里能安全地说"不知道"）。
fn count_children(path: &Path, include_hidden: bool) -> Option<u64> {
    let dir = std::fs::read_dir(path).ok()?;
    let mut n = 0u64;
    for entry in dir {
        let Ok(entry) = entry else { return None };
        if include_hidden || !entry.file_name().to_string_lossy().starts_with('.') {
            n += 1;
        }
    }
    Some(n)
}

impl ShareItemDto {
    fn new(s: &ShareItem, probe: ShareProbe) -> Self {
        Self {
            id: s.id.clone(),
            name: s.name.clone(),
            path: s.path.to_string_lossy().to_string(),
            created_at: s.created_at.to_rfc3339(),
            broadcast_enabled: s.broadcast_enabled,
            include_hidden: s.include_hidden,
            allow_write_back: s.allow_write_back,
            peer_access: s.peer_access.clone(),
            is_dir: probe.is_dir,
            available: probe.available,
            size: probe.size,
            item_count: probe.item_count,
            modified: probe.modified,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToggleBroadcastRequest {
    pub share_id: String,
    pub enabled: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetShareAccessRequest {
    pub share_id: String,
    /// `None` = 所有设备（使用共享项级 `allow_write_back` / `include_hidden`）；
    /// `Some` = 仅指定设备（每台自带两项权限）。
    #[serde(default)]
    pub peer_access: Option<Vec<SharePeerGrant>>,
    pub allow_write_back: bool,
    pub include_hidden: bool,
}

/// 设备视角下的一条共享项变更（`set_device_share_access` 的一项）。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceShareAccessChange {
    pub share_id: String,
    pub visible: bool,
    pub allow_write_back: bool,
    pub include_hidden: bool,
}

/// 设备页「共享权限」一次提交：只列出真正改动的共享项，整批原子生效。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetDeviceShareAccessRequest {
    pub peer_id: String,
    #[serde(default)]
    pub changes: Vec<DeviceShareAccessChange>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateSettingsRequest {
    pub port: u16,
    /// 唯一的落盘目录：手动下载与推送接收都写这里（见 `config::Config::download_dir`）。
    pub download_dir: String,
    /// 与前端 `AppSettings.downloadMode` 同一套字面量（`Direct` / `AskEachTime`）。
    pub download_mode: DownloadMode,
    /// 已配对但**当前没有长连接**的设备推送是否也免确认自动收（设置里的「已配对设备自动接收」，
    /// **默认关**）。`None` = 老界面没带这一项，保持原值 —— 不能在保存别的设置时把它悄悄关掉。
    #[serde(default)]
    pub auto_accept_paired: Option<bool>,
    pub device_name: String,
    /// 界面语言（具体语言：`en` / `zh-CN`）。`None` = 老界面没带这一项，保持原值；
    /// 旧值 `auto` 会解析成系统语言后落盘。
    #[serde(default)]
    pub language: Option<String>,
    pub auto_start: bool,
    /// 推送接收是否再放一层 `<发送方名>/`（设置里的「推送按发送方分目录」，默认开，S-12）。
    /// 缺省用配置的缺省（**开**）而不是 `bool::default()`（关）：老界面不带这个字段时，
    /// 不该把用户的落盘形状悄悄改掉。
    #[serde(default = "config::default_device_subdir")]
    pub device_subdir: bool,
    /// BeyondCompare 可执行文件路径；空串 = 自动探测。
    #[serde(default)]
    pub bc_exe_path: String,
    /// 折叠态悬浮形态（设置里的「悬浮形态」）。见 `config::OrbShape`。
    #[serde(default)]
    pub orb_shape: OrbShape,
    /// 是否显示悬浮窗（设置里的「显示悬浮窗」，默认开）。`None` = 老界面没带这一项，
    /// 保持原值（不能在保存别的设置时把纯托盘模式悄悄关掉）。
    #[serde(default)]
    pub show_orb: Option<bool>,
    /// 新添加的目录/文件默认开播（设置里的「添加后自动共享」，默认关）。缺省 `false`：
    /// 字段缺失 = 沿用 `Config` 的缺省（关），不是替用户打开。
    #[serde(default)]
    pub auto_broadcast_new: bool,
    /// 是否在本地候选之后联网用斗图啦补足（设置里的「联网补足表情」，默认关）。
    /// `None` = 老界面没带这一项，保持原值。
    #[serde(default)]
    pub sticker_suggest_enabled: Option<bool>,
    /// 是否允许本机为群聊中转消息（设置里的「允许中转」那颗开关管的第二条路，默认开）。
    /// 缺省用配置的缺省（**开**）而不是 `bool::default()`（关）：老界面不带这个字段时，
    /// 不该把用户已经开着的开关悄悄关掉。
    #[serde(default = "config::default_relay_enabled")]
    pub group_relay: bool,
    /// 是否允许本机替其它设备中转字节（设置里的「允许中转」，默认开，F-106）。缺省同
    /// `group_relay`：**开**。
    #[serde(default = "config::default_relay_enabled")]
    pub allow_relay: bool,
    /// 记住并自动复用跨网段中转（设置里的「记住并自动复用跨网段中转」，默认开，F-107/S-10）。
    /// 缺省用配置的缺省（**开**）而不是 `bool::default()`（关）：字段缺失不该替用户把它关掉。
    #[serde(default = "config::default_relay_memory")]
    pub relay_memory: bool,
    /// 接收推送的并发数（设置里的「传输并发数」）。缺省 4，取值域由
    /// `config::clamp_transfer_workers` 夹住（手改配置文件也不会越界）。
    #[serde(default = "config::default_transfer_workers")]
    pub transfer_workers: u32,
    /// 大文件分块大小（MB，设置里的「分块大小」）。缺省 4。
    #[serde(default = "config::default_transfer_block_mb")]
    pub transfer_block_mb: u32,
    /// 是否启用 LocalSend v2.2 兼容（设置里的「支持 LocalSend 协议」，默认关）。
    /// `None` = 老界面没带这一项，保持原值（不能在保存别的设置时把它悄悄关掉）。
    #[serde(default)]
    pub localsend_enabled: Option<bool>,
    /// 共享项回收站开关（默认开）。`None` = 老界面没带这一项，保持原值。
    #[serde(default)]
    pub share_trash_enabled: Option<bool>,
    /// 回收站总容量上限（MB）。`None` = 保持原值。
    #[serde(default)]
    pub share_trash_max_mb: Option<u64>,
    /// 回收站最大条数。`None` = 保持原值。
    #[serde(default)]
    pub share_trash_max_entries: Option<u32>,
    /// 回收站保留天数（0 = 永久）。`None` = 保持原值。
    #[serde(default)]
    pub share_trash_retention_days: Option<u32>,
}

// ---------------------------------------------------------------------------
// Share commands (unchanged from P0)
// ---------------------------------------------------------------------------

#[tauri::command]
async fn add_share(path: String, state: State<'_, Arc<AppState>>) -> Result<ShareItemDto, String> {
    add_share_impl(state.inner(), path).await
}

/// `add_share` 的全部动作，命令层只做参数解包。抽出来是因为 tauri 命令要 `State`，集成测试
/// 里造不出来 —— 而"新加的共享项开不开播"这条规则值得直接驱动一遍（见 `tests/share_visibility.rs`）。
pub async fn add_share_impl(state: &Arc<AppState>, path: String) -> Result<ShareItemDto, String> {
    let p = PathBuf::from(&path);
    if !p.exists() {
        return Err(format!("路径不存在: {path}"));
    }
    // 镜像里的东西不能当共享项（见 `unsendable::is_mirror_path`）：那里放的是**占位符**，
    // 对端拿到的是一个读不出内容的空壳；而且它自己都没法被 watcher 挂上。
    if crate::unsendable::is_mirror_path(&p, &crate::mirror::root()) {
        return Err("镜像目录（拖放用的本地占位符）不能添加为共享项".into());
    }
    // 数据目录里的东西一律不行：`credentials.dat`（全部设备 token）、`identity.pem`、`config.toml`
    // 都在里面。它们不只是"不该被分享" —— 一条共享项加上一次推送就等于把本机凭据交给对端。
    if crate::unsendable::is_own_data_path(&p, &crate::config::data_dir()) {
        return Err("OrbDrop 自己的数据目录不能共享（里面是本机的设置与凭据）".into());
    }
    // **同一条路径只登记一次**（F-21）：拖回卡片、选择框里又挑到同一项、同一个目录换个写法
    // （结尾多个 `\`、大小写不同）都落到这里。已经登记过就**原样返回那一项** —— id 不变、
    // 名字（可能被改过）不动、广播开关不重置、不重新挂 watcher（重复挂会多出一条 watcher）。
    // 界面靠"回来的 id 是不是本来就有的"区分「已添加」与「已在共享项里」（见 `App.addShares`）。
    let existing = config::find_share_by_path(&state.config.lock().shares, &p).cloned();
    if let Some(existing) = existing {
        info!(path, "share already registered");
        return share_dto(&existing).await;
    }
    let mut item = ShareItem::new(p);
    // 新登记的共享项按设置里的「添加后自动共享」定初值（`Config::auto_broadcast_new`，默认关）。
    // **只作用于新条目**：已经在列表里的那条在上面就早返回了，开关不会被这里翻动 —— 用户自己
    // 设过的开关不会因为设置改动而被翻回来。
    item.broadcast_enabled = state.config.lock().auto_broadcast_new;
    let dto = share_dto(&item).await?;
    // 查重与插入在**同一次持锁**里完成（`config::register_share`）：一批登记是并发来的
    // （`Promise.all`），分成"查一次、再插一次"两步的话，两条一样的路径会在两次持锁之间漏过去。
    let (created, share) = {
        let mut config = state.config.lock();
        let (created, share) = config::register_share(&mut config.shares, item);
        if created {
            config::save_config_at(&state.config_path, &config).map_err(|e| e.to_string())?;
        }
        (created, share)
    };
    if !created {
        info!(path, "share already registered");
        return share_dto(&share).await;
    }
    // Watch the new share
    share::watcher::watch_share(state, &share.id, share.path);
    notify_shares_changed(state);
    info!(path, "share added");
    Ok(dto)
}

/// 共享项 → 给界面的那一份：与 `list_shares` 是同一份（`isDir` / 大小 / 子项数都由后端
/// 问一次文件系统得来），所以返回值就是「本机」标签页与卡片马上要显示的那一项。
async fn share_dto(item: &ShareItem) -> Result<ShareItemDto, String> {
    let probe_path = item.path.clone();
    let include_hidden = item.include_hidden;
    let probe = tauri::async_runtime::spawn_blocking(move || {
        probe_share_with_hidden(&probe_path, include_hidden)
    })
    .await
    .map_err(|e| format!("读取共享项失败：{e}"))?;
    Ok(ShareItemDto::new(item, probe))
}

/// 选择框「常用」列表（F-50）：用户右键目录攒出来的快捷入口，随配置持久化。
#[cfg(desktop)]
#[tauri::command]
fn list_picker_favorites(state: State<'_, Arc<AppState>>) -> Vec<PickerFavorite> {
    state.config.lock().picker_favorites.clone()
}

/// 整份写回「常用」（界面给的就是它此刻显示的那份）；返回后端规整过的那份（去重后），
/// 界面以后端为准。**写完立刻落盘**：这几条是用户手动的选择，不能在退出时才写。
#[cfg(desktop)]
#[tauri::command]
fn set_picker_favorites(
    items: Vec<PickerFavorite>,
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<PickerFavorite>, String> {
    let mut config = state.config.lock();
    let stored = config.set_picker_favorites(items);
    config::save_config_at(&state.config_path, &config).map_err(|e| e.to_string())?;
    Ok(stored)
}

/// 共享项清单。**必须 async**：每一项都要问一次文件系统（目录要数一层），而同步命令跑在
/// 主线程上 —— 一个挂在掉线映射盘上的共享项能让整个界面僵住（同 `fs_browse::fs_drives`）。
#[tauri::command]
async fn list_shares(state: State<'_, Arc<AppState>>) -> Result<Vec<ShareItemDto>, String> {
    // 先锁一下配置把清单抄出来就放锁：`MutexGuard` 不是 `Send`，抱着它进不了阻塞线程。
    let shares = state.config.lock().shares.clone();
    tauri::async_runtime::spawn_blocking(move || {
        shares
            .iter()
            .map(|s| ShareItemDto::new(s, probe_share_with_hidden(&s.path, s.include_hidden)))
            .collect()
    })
    .await
    .map_err(|e| format!("读取共享项失败：{e}"))
}

fn remove_share_record(state: &Arc<AppState>, share_id: &str) -> Result<String, String> {
    let name = {
        let mut config = state.config.lock();
        let idx = config
            .shares
            .iter()
            .position(|s| s.id == share_id)
            .ok_or_else(|| format!("共享项不存在: {share_id}"))?;
        let name = config.shares[idx].name.clone();
        let removed = config.shares.remove(idx);
        if let Err(error) = config::save_config_at(&state.config_path, &config) {
            // 内存里已经拿掉了，但落盘失败：放回去，别让下一次列表与磁盘对不上。
            config.shares.insert(idx, removed);
            return Err(error.to_string());
        }
        name
    };
    share::watcher::unwatch_share(state, share_id);
    state.history.remove_share(share_id);
    notify_shares_changed(state);
    info!(share_id, "share removed");
    Ok(name)
}

#[tauri::command]
fn remove_share(share_id: String, state: State<'_, Arc<AppState>>) -> Result<(), String> {
    remove_share_record(state.inner(), &share_id)?;
    Ok(())
}

/// 删除本机共享项里的一个**文件或目录**（本机页右键「删除文件 / 删除文件夹」）。
///
/// 文件与目录都删（目录递归）；共享项根一律拒绝 —— 根是用户整项共享的落点，
/// 误点一次会丢掉整棵树，根级操作仍只由「移除共享项」负责。
/// 路径先归一化再校验，绝对路径/UNC/盘符/`..` 由 [`crate::server::safe_relative_share_path`]
/// 挡在 `join` 之前；落盘动作放阻塞线程池（掉线的映射盘/慢盘不能把界面卡住）。
/// 删除成功后**立即记一条 `deleted`**：watcher 300ms 后也会记一条，同一路径同一 actor
/// 在合并窗口内会并成一条，不会出现两条删除记录。
#[tauri::command]
async fn delete_share_entry(
    share_id: String,
    path_in_share: String,
    state: State<'_, Arc<AppState>>,
) -> Result<(), String> {
    delete_share_entry_impl(state.inner(), share_id, path_in_share).await
}

/// `delete_share_entry` 的实现（命令只解 `State`；集成测试直接驱动这一段）。
pub(crate) async fn delete_share_entry_impl(
    state: &Arc<AppState>,
    share_id: String,
    path_in_share: String,
) -> Result<(), String> {
    if !crate::ids::is_segment(&share_id) {
        return Err("共享项 id 不合法".to_string());
    }
    let rel = crate::server::normalized_share_path(&path_in_share);
    if rel.is_empty() {
        return Err("不能删除共享项根".to_string());
    }
    if !crate::server::safe_relative_share_path(&rel) {
        return Err("路径不合法".to_string());
    }
    let (root, local_id, local_name) = {
        let config = state.config.lock();
        let share = config
            .shares
            .iter()
            .find(|s| s.id == share_id)
            .ok_or_else(|| format!("共享项不存在: {share_id}"))?;
        (
            share.path.clone(),
            config.device_id.clone(),
            config.device_name.clone(),
        )
    };

    let state = state.clone();
    let sid = share_id.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let root = root
            .canonicalize()
            .map_err(|e| format!("共享项目录不可用：{e}"))?;
        let target = root.join(&rel);
        let canonical = target
            .canonicalize()
            .map_err(|_| "文件不存在或已被移动".to_string())?;
        if !canonical.starts_with(&root) {
            return Err("路径越界".to_string());
        }
        // 检查的是**这一条路径本身**而不是 canonicalize 之后的目标：符号链接要被当作
        // 一个文件删掉（删链接，不删它指向的东西）；canonicalize 只用来做越界检查。
        let meta = std::fs::symlink_metadata(&target)
            .map_err(|e| format!("读取文件信息失败：{e}"))?;
        let is_dir = meta.is_dir();
        // 先摘掉这条路径的短时归属：watcher 可能在本线程删完文件的同时醒来，留着对端
        // 上一次写入的归属就会把这次本机删除记成"对端删的"。
        state.history.forget_attribution(&sid, &rel);
        // 破坏性操作前先留快照：回收站 I/O 异常直接阻断删除；容量超限等规则跳过并放行。
        match crate::share::trash::snapshot_for_share(
            &state,
            &sid,
            &rel,
            &target,
            "delete",
            "local",
            &local_id,
            &local_name,
            true,
        ) {
            Ok(crate::share::trash::SnapshotOutcome::Taken { moved: true, .. }) => {
                // 旧内容已直接 rename 进回收站：原位置已空，无需再删。
            }
            Ok(_) => {
                let removed = if is_dir {
                    std::fs::remove_dir_all(&target)
                } else {
                    std::fs::remove_file(&target)
                };
                removed.map_err(|e| format!("删除失败：{e}"))?;
            }
            Err(e) => return Err(format!("回收站快照失败，已取消删除：{e}")),
        }
        state
            .history
            .record_local(&sid, &rel, "deleted", None, is_dir, &local_id, &local_name);
        info!(share = %sid, path = %rel, is_dir, "共享项条目已删除");
        Ok(())
    })
    .await
    .map_err(|e| format!("删除任务失败：{e}"))?
}

/// 读本机共享项里的一层目录（安卓「本机」页展开目录树用）。
///
/// **为什么不走 `/tree`**：安卓 release WebView 的 `usesCleartextTraffic=false`（见
/// `gen/android/app/build.gradle.kts`），页面从 `https://tauri.localhost` 发往
/// `http://127.0.0.1` 的 `fetch` 会被明文/混合内容策略拦下，前端只拿得到
/// `TypeError: Failed to fetch`。本机文件本来就有 IPC 这条更直接的路，与 `peer_tree`
/// 对称；`/tree` 仍留着给桌面端与对端。
///
/// 可见性不在这里判：本机 UI 对自己的共享项永远全量可见（`Caller::Local`）。
#[tauri::command]
async fn local_tree(
    share_id: String,
    path: String,
    state: State<'_, Arc<AppState>>,
) -> Result<serde_json::Value, String> {
    if !crate::ids::is_segment(&share_id) {
        return Err("共享项 id 不合法".to_string());
    }
    let (share_root, include_hidden) = {
        let config = state.config.lock();
        config
            .shares
            .iter()
            .find(|s| s.id == share_id)
            .map(|s| (s.path.clone(), s.include_hidden))
            .ok_or_else(|| format!("共享项不存在：{share_id}"))?
    };
    let entries = crate::server::list_entries(&share_root, &path, include_hidden)
        .await
        .map_err(|(_, message)| message)?;
    Ok(serde_json::json!({ "entries": entries }))
}

#[tauri::command]
fn rename_share(
    share_id: String,
    name: String,
    state: State<'_, Arc<AppState>>,
) -> Result<(), String> {
    let mut config = state.config.lock();
    let share = config
        .shares
        .iter_mut()
        .find(|s| s.id == share_id)
        .ok_or_else(|| format!("共享项不存在: {share_id}"))?;
    share.name = name;
    config::save_config_at(&state.config_path, &config).map_err(|e| e.to_string())?;
    drop(config);
    notify_shares_changed(state.inner());
    Ok(())
}

/// 共享项清单变化（新增/移除/改名/开播/排序）后，通知当前处于长连接的对端重新拉 /shares，
/// 否则对端设备标签里的列表要等下一次手动刷新才会更新（F-22「实时出现」）。
pub(crate) fn notify_shares_changed(state: &AppState) {
    for peer_id in state.ws.connected_peers() {
        ws::send_to_peer(state, &peer_id, ws::events::WsEvent::SharesChanged);
    }
}

/// 按界面给的顺序重排本机共享项（`LocalTab` 的拖拽手柄 / 右键上移下移）。
///
/// 列表顺序就是 `config.shares` 的数组顺序：落盘后通知长连接对端重新拉 `/shares`，
/// 对端看到的顺序立即跟着共享方走。
#[tauri::command]
fn reorder_shares(
    share_ids: Vec<String>,
    state: State<'_, Arc<AppState>>,
) -> Result<(), String> {
    let mut config = state.config.lock();
    let current: Vec<String> = config.shares.iter().map(|s| s.id.clone()).collect();
    if current == share_ids {
        return Ok(());
    }
    let previous = config.shares.clone();
    config::reorder_shares(&mut config.shares, &share_ids)?;
    if let Err(error) = config::save_config_at(&state.config_path, &config) {
        // 落盘失败：内存里的顺序退回去，别让界面显示与磁盘各说各的。
        config.shares = previous;
        return Err(error.to_string());
    }
    drop(config);
    notify_shares_changed(state.inner());
    info!("shares reordered");
    Ok(())
}

#[tauri::command]
fn toggle_broadcast(
    req: ToggleBroadcastRequest,
    state: State<'_, Arc<AppState>>,
) -> Result<(), String> {
    let mut config = state.config.lock();
    let share = config
        .shares
        .iter_mut()
        .find(|s| s.id == req.share_id)
        .ok_or_else(|| format!("共享项不存在: {}", req.share_id))?;
    share.broadcast_enabled = req.enabled;
    config::save_config_at(&state.config_path, &config).map_err(|e| e.to_string())?;
    drop(config);
    notify_shares_changed(state.inner());
    info!(
        share_id = req.share_id,
        enabled = req.enabled,
        "broadcast toggled"
    );
    Ok(())
}

/// 整份写回共享项的「共享范围 + 权限」：共享设置弹窗每一下改动都走这条命令原子提交。
///
/// - `peer_access = None`：所有长连接设备，统一用 `allow_write_back` / `include_hidden`；
/// - `peer_access = Some(list)`：仅列表里的设备可见，每台用自己的两项权限；`Some([])` 合法
///   （指定设备模式下一台都没选 = 谁都看不到）。
///
/// **不看 `broadcast_enabled`**：未广播时照样可以保存这些设置，下次开启广播时生效；
/// 广播开关本身只由 `toggle_broadcast` 改。
#[tauri::command]
fn set_share_access(
    req: SetShareAccessRequest,
    state: State<'_, Arc<AppState>>,
) -> Result<(), String> {
    // 先把传入的授权规整好再动配置：中途校验失败不能留下半截内存状态。
    let peer_access = match req.peer_access {
        None => None,
        Some(grants) => {
            let mut out: Vec<SharePeerGrant> = Vec::with_capacity(grants.len());
            for grant in grants {
                if !crate::ids::is_segment(&grant.peer_id) {
                    return Err(format!("设备标识不合法: {}", grant.peer_id));
                }
                if out.iter().any(|g| g.peer_id == grant.peer_id) {
                    continue; // 同一台设备只留第一条
                }
                out.push(SharePeerGrant {
                    peer_id: grant.peer_id,
                    allow_write_back: grant.allow_write_back,
                    include_hidden: grant.include_hidden,
                });
            }
            Some(out)
        }
    };
    let scoped = peer_access.is_some();
    let mut config = state.config.lock();
    let share = config
        .shares
        .iter_mut()
        .find(|s| s.id == req.share_id)
        .ok_or_else(|| format!("共享项不存在: {}", req.share_id))?;
    let previous = (
        share.peer_access.clone(),
        share.allow_write_back,
        share.include_hidden,
    );
    share.peer_access = peer_access;
    share.allow_write_back = req.allow_write_back;
    share.include_hidden = req.include_hidden;
    if let Err(error) = config::save_config_at(&state.config_path, &config) {
        let share = config
            .shares
            .iter_mut()
            .find(|s| s.id == req.share_id)
            .expect("刚改过的共享项还在");
        share.peer_access = previous.0;
        share.allow_write_back = previous.1;
        share.include_hidden = previous.2;
        return Err(error.to_string());
    }
    drop(config);
    notify_shares_changed(state.inner());
    info!(
        share_id = req.share_id,
        scoped,
        write_back = req.allow_write_back,
        include_hidden = req.include_hidden,
        "share access updated"
    );
    Ok(())
}

/// 从设备视角批量修改共享项权限（设备页右键「共享权限…」/ 移动端设备操作表）。
///
/// - 只动请求里列出的共享项、每项只动这一台设备的授权；整批校验后一次落盘，失败回滚。
/// - 某共享项当前是「所有设备」（`peer_access = None`）时，只有该设备的生效结果真的变化
///   （取消可见，或写回/隐藏与共享项级默认不同）才把它材料化成「仅指定设备」：当前所有
///   已配对 OrbDrop 设备沿用共享项级默认，目标设备用请求里的权限。与「所有设备」一致时
///   不产生改动，保持 `None`。
/// - 未广播的共享项照样可改，开启广播后才生效；广播开关本身不在这里改。
#[tauri::command]
fn set_device_share_access(
    req: SetDeviceShareAccessRequest,
    state: State<'_, Arc<AppState>>,
) -> Result<(), String> {
    let state = state.inner().clone();
    set_device_share_access_impl(&state, req)
}

fn set_device_share_access_impl(
    state: &Arc<AppState>,
    req: SetDeviceShareAccessRequest,
) -> Result<(), String> {
    if !crate::ids::is_segment(&req.peer_id) {
        return Err(format!("设备标识不合法: {}", req.peer_id));
    }
    // 与 `list_devices` 同一口径：已配对 = 地址簿/设备行标记 或 凭据库里有这台；
    // 拉黑的设备不在设备页里，也不允许在这里被授予共享权限。
    let runtime_peers = state.peers.lock().clone();
    let credentials = crate::credential::load_credentials().ok();
    let mut config = state.config.lock();
    let blocked: HashSet<String> = config.blocked_peers.iter().map(|b| b.id.clone()).collect();
    let mut paired_ids: Vec<String> = Vec::new();
    let mut seen_peers: HashSet<String> = HashSet::new();
    for peer in &runtime_peers {
        if peer.id.is_empty() || !crate::ids::is_segment(&peer.id) || blocked.contains(&peer.id) {
            continue;
        }
        let paired = match &credentials {
            Some(map) => peer.paired || map.contains_key(&peer.id),
            None => peer.paired,
        };
        if paired && seen_peers.insert(peer.id.clone()) {
            paired_ids.push(peer.id.clone());
        }
    }
    if !paired_ids.iter().any(|id| id == &req.peer_id) {
        return Err(format!("设备未配对或不可见: {}", req.peer_id));
    }
    if req.changes.is_empty() {
        return Ok(());
    }
    let mut seen_shares: HashSet<String> = HashSet::new();
    for change in &req.changes {
        if !seen_shares.insert(change.share_id.clone()) {
            return Err(format!("重复的共享项: {}", change.share_id));
        }
        if !config.shares.iter().any(|share| share.id == change.share_id) {
            return Err(format!("共享项不存在: {}", change.share_id));
        }
    }
    let previous = config.shares.clone();
    let mut changed = 0usize;
    for change in &req.changes {
        let share = config
            .shares
            .iter_mut()
            .find(|share| share.id == change.share_id)
            .expect("共享项已在上面校验存在");
        if share.apply_device_access(
            &req.peer_id,
            change.visible,
            change.allow_write_back,
            change.include_hidden,
            &paired_ids,
        ) {
            changed += 1;
        }
    }
    if changed == 0 {
        return Ok(());
    }
    if let Err(error) = config::save_config_at(&state.config_path, &config) {
        config.shares = previous;
        return Err(error.to_string());
    }
    drop(config);
    notify_shares_changed(state);
    info!(
        peer_id = %req.peer_id,
        changed,
        "device share access updated"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// Settings commands
// ---------------------------------------------------------------------------

#[tauri::command]
fn get_settings(state: State<'_, Arc<AppState>>) -> Result<AppSettings, String> {
    Ok(state.config.lock().settings())
}

// ---------------------------------------------------------------------------
// Windows 防火墙放行（N-06）
// ---------------------------------------------------------------------------

/// 当前 exe 是否已有按程序路径的入站放行规则，以及首次运行提示该不该弹。
///
/// PowerShell 查询放到阻塞线程，避免占住运行时；检测失败时 `error` 非空、`needsPrompt`
/// 为 false（不把“查不出来”误报成“未放行”去弹窗）。
#[tauri::command]
async fn firewall_status(
    state: State<'_, Arc<AppState>>,
) -> Result<firewall::FirewallStatus, String> {
    let dismissed = state.config.lock().firewall_prompted_exe.clone();
    Ok(
        match tokio::task::spawn_blocking(move || firewall::status(dismissed.as_deref())).await {
            Ok(status) => status,
            Err(e) => firewall::error_status(format!("防火墙状态检查失败：{e}")),
        },
    )
}

/// 用户点了「允许访问」：经 UAC 提权按当前程序路径添加入站放行规则，返回最新状态。
#[tauri::command]
async fn firewall_allow(
    state: State<'_, Arc<AppState>>,
) -> Result<firewall::FirewallStatus, String> {
    let dismissed = state.config.lock().firewall_prompted_exe.clone();
    tokio::task::spawn_blocking(move || firewall::allow(dismissed.as_deref()))
        .await
        .map_err(|e| format!("防火墙授权任务失败：{e}"))?
}

/// 首次运行提示点了「稍后」：只记住当前 exe 路径，之后不再自动弹；
/// 设置页仍保留状态与「允许访问」按钮。
#[tauri::command]
async fn firewall_dismiss(
    state: State<'_, Arc<AppState>>,
) -> Result<firewall::FirewallStatus, String> {
    if !firewall::is_supported() {
        return Ok(firewall::unsupported_status());
    }
    let exe = firewall::current_exe_path().ok_or_else(|| "读取当前程序路径失败".to_string())?;
    {
        let mut config = state.config.lock();
        let old = config.firewall_prompted_exe.clone();
        config.firewall_prompted_exe = Some(exe.clone());
        if let Err(e) = config::save_config_at(&state.config_path, &config) {
            config.firewall_prompted_exe = old;
            return Err(format!("保存配置失败：{e}"));
        }
    }
    tokio::task::spawn_blocking(move || firewall::status(Some(&exe)))
        .await
        .map_err(|e| format!("防火墙状态检查失败：{e}"))
}

fn localsend_status_json(state: &AppState) -> serde_json::Value {
    let status = state
        .localsend
        .status(crate::localsend::enabled(state), state.is_online());
    serde_json::to_value(status).unwrap_or(serde_json::Value::Null)
}

/// LocalSend 兼容面的运行时状态（设置页状态行；也由 `localsend://status` 事件推）。
#[tauri::command]
fn localsend_status(state: State<'_, Arc<AppState>>) -> serde_json::Value {
    localsend_status_json(state.inner())
}

/// 立即开/关 LocalSend 兼容（设置页那颗开关，**不等「保存设置」**）。
///
/// 与其它设置项分开，是因为它带运行时状态：53317 被占用要回落、端口空出要自动接管、
/// 发现可能起不来。开关只表达用户意图；状态由 `localsend://status` 单独推。
///
/// 返回最新状态。写盘失败时把内存里的值回滚并返回 Err（前端把开关弹回去）；
/// 功能降级/离线**不是** Err —— 那只是状态行里的一档。
#[tauri::command]
fn set_localsend_enabled(
    enabled: bool,
    state: State<'_, Arc<AppState>>,
) -> Result<serde_json::Value, String> {
    {
        let mut config = state.config.lock();
        if config.localsend_enabled != enabled {
            config.localsend_enabled = enabled;
            if let Err(e) = config::save_config_at(&state.config_path, &config) {
                config.localsend_enabled = !enabled;
                return Err(e.to_string());
            }
        }
    }
    if enabled {
        // 已经开着也 restart：这就是状态行「重试」按钮走的那一条。
        crate::localsend::restart(state.inner());
    } else {
        crate::localsend::stop(state.inner());
    }
    Ok(localsend_status_json(state.inner()))
}

/// 设置页「重试」：只叫醒后台 guard 补一拍，**不**重启兼容层（在途传输不断）。
///
/// 不返回状态：guard 可能立刻改状态，命令回包里那份旧快照会把事件推来的新值覆盖掉。
/// 界面等 `localsend://status` 就行。
#[tauri::command]
fn localsend_retry(state: State<'_, Arc<AppState>>) {
    crate::localsend::retry_now(state.inner());
}

/// 切换界面语言：**立即落盘**并让托管文案（托盘）跟着换。
///
/// 与其它设置项分开，是因为语言在设置页里是"选了就生效"的一档（不必等「保存」）：
/// 前端选完立刻换界面，托盘菜单也在同一刻换字；用户在别处取消编辑不该把语言也退回去。
#[tauri::command]
fn set_language(
    preference: String,
    state: State<'_, Arc<AppState>>,
    app: AppHandle,
) -> Result<AppSettings, String> {
    #[cfg(mobile)]
    let _ = &app; // 移动端没有托盘：语言只影响后端通知文案，`app` 只是命令签名的一部分。
    let language = i18n::canonical_preference(&preference);
    let settings = {
        let mut config = state.config.lock();
        config.language = language.clone();
        config::save_config_at(&state.config_path, &config).map_err(|e| e.to_string())?;
        config.settings()
    };
    i18n::set_preference(&language);
    #[cfg(desktop)]
    tray::refresh_language(&app);
    info!(language = %language, "界面语言已切换");
    Ok(settings)
}

/// 全局显隐快捷键的当前状态（设置页显示"已生效 / 被占用"）。
#[cfg(desktop)]
#[tauri::command]
fn get_shortcut_status(state: State<'_, Arc<AppState>>) -> shortcut::ShortcutStatus {
    shortcut::status(state.inner())
}

/// 改全局显隐快捷键（空串 = 禁用）：先注册成功再落盘，失败保留旧键。
#[cfg(desktop)]
#[tauri::command]
async fn set_toggle_shortcut(
    shortcut: String,
    state: State<'_, Arc<AppState>>,
    app: AppHandle,
) -> Result<AppSettings, String> {
    crate::shortcut::set(&app, state.inner(), &shortcut)
}

/// 录制新键前先卸下旧键（否则按下旧组合会直接触发面板切换，录制框收不到）。
#[cfg(desktop)]
#[tauri::command]
fn begin_shortcut_capture(
    state: State<'_, Arc<AppState>>,
    app: AppHandle,
) -> Result<(), String> {
    crate::shortcut::begin_capture(&app, state.inner())
}

/// 结束录制：`shortcut = Some(...)` 保存新键，`None` 取消并恢复旧键。
#[cfg(desktop)]
#[tauri::command]
async fn end_shortcut_capture(
    shortcut: Option<String>,
    state: State<'_, Arc<AppState>>,
    app: AppHandle,
) -> Result<AppSettings, String> {
    crate::shortcut::end_capture(&app, state.inner(), shortcut)
}

#[tauri::command]
async fn update_settings(
    req: UpdateSettingsRequest,
    state: State<'_, Arc<AppState>>,
    app: AppHandle,
) -> Result<AppSettings, String> {
    let (old_port, old_name);
    let old_allow_relay;
    let old_localsend;
    let new_localsend;
    let language = req.language.as_deref().map(i18n::canonical_preference);
    #[cfg(desktop)]
    let old_autostart;
    {
        let mut config = state.config.lock();
        old_port = config.port;
        old_name = config.device_name.clone();
        old_allow_relay = config.allow_relay;
        old_localsend = config.localsend_enabled;
        new_localsend = req.localsend_enabled.unwrap_or(old_localsend);
        #[cfg(desktop)]
        {
            old_autostart = config.auto_start;
        }
        config.port = req.port;
        config.download_dir = PathBuf::from(&req.download_dir);
        config.download_mode = config::clamp_download_mode(req.download_mode);
        config.device_subdir = req.device_subdir;
        if let Some(auto) = req.auto_accept_paired {
            config.auto_accept_paired = auto;
        }
        config.device_name = req.device_name.clone();
        if let Some(lang) = &language {
            config.language = lang.clone();
        }
        config.auto_start = req.auto_start;
        config.bc_exe_path =
            Some(PathBuf::from(req.bc_exe_path.trim())).filter(|p| !p.as_os_str().is_empty());
        config.orb_shape = req.orb_shape;
        if let Some(show_orb) = req.show_orb {
            config.show_orb = show_orb;
        }
        config.auto_broadcast_new = req.auto_broadcast_new;
        if let Some(enabled) = req.sticker_suggest_enabled {
            config.sticker_suggest_enabled = enabled;
        }
        config.group_relay = req.group_relay;
        config.allow_relay = req.allow_relay;
        config.localsend_enabled = new_localsend;
        config.relay_memory = req.relay_memory;
        config.transfer_workers = config::clamp_transfer_workers(req.transfer_workers);
        config.transfer_block_mb = config::clamp_transfer_block_mb(req.transfer_block_mb);
        if let Some(enabled) = req.share_trash_enabled {
            config.share_trash_enabled = enabled;
        }
        if let Some(mb) = req.share_trash_max_mb {
            config.share_trash_max_mb = config::clamp_share_trash_max_mb(mb);
        }
        if let Some(entries) = req.share_trash_max_entries {
            config.share_trash_max_entries = config::clamp_share_trash_max_entries(entries);
        }
        if let Some(days) = req.share_trash_retention_days {
            config.share_trash_retention_days = config::clamp_share_trash_retention_days(days);
        }
        config::save_config_at(&state.config_path, &config).map_err(|e| e.to_string())?;
    }

    // 语言：落盘之后才换后端文案（托盘菜单就地改字，不重建图标）。
    if let Some(lang) = language.as_deref() {
        i18n::set_preference(lang);
        #[cfg(desktop)]
        tray::refresh_language(&app);
    }

    // Autostart change
    #[cfg(desktop)]
    if req.auto_start != old_autostart {
        if req.auto_start {
            let _ = autostart::enable_autostart();
        } else {
            let _ = autostart::disable_autostart();
        }
    }

    let name_changed = req.device_name != old_name;
    let port_changed = req.port != old_port;
    let localsend_changed = new_localsend != old_localsend;

    // LocalSend 是一个独立的可选面：开关变化、或设备名变化（公告里的 alias 变了）都要
    // 重新起停。端口变化由下面那段 HTTP 重启流程负责（先停、换端口、再起）。
    if !port_changed && (localsend_changed || name_changed) {
        if new_localsend {
            crate::localsend::restart(state.inner());
        } else {
            crate::localsend::stop(state.inner());
        }
    }

    // 关掉「允许为其它设备中转」→ **立刻收掉**本机正替别人转的每一条。
    // 开关是用户意图：已经开出去的端点不能继续占本机上行带宽（开着的那几条 TCP
    // 也要断，否则"关了开关还在替人搬字节"）。
    if old_allow_relay && !req.allow_relay {
        crate::relay::close_all(state.inner());
    }
    // 开关本身也在 mDNS TXT 里自报（F-107：同段的观察者零请求就知道本机愿不愿意中转），
    // 所以它一变就重播一次广播 —— 否则对端要等自己的 5s 探活才知道，而没配对的同段设备
    // 根本不会探本机（它们只读 TXT）。
    if old_allow_relay != req.allow_relay && state.is_online() {
        register_mdns(state.inner(), bound_port(state.inner()));
    }

    // Device name changed（端口没动）→ 重注册 mDNS（丢掉旧 daemon、按新参数再注册一个）。
    // 播的是**实际**绑定端口，不是配置端口：配置端口被占时服务器会顺延到 +1..+10，
    // 播配置值等于给对端一个没人听的地址。
    // 离线时**不**重新注册：现在的状态就是"没有广播"（`set_online` 已经把 daemon 丢掉了），
    // 重注册等于替用户改回在线。
    if name_changed && !port_changed && state.is_online() {
        register_mdns(state.inner(), bound_port(state.inner()));
    }

    // Port changed → 重启 HTTP 服务器，**再按重启后实际绑定的端口重播 mDNS**。
    // 两件事必须成对：只重启不重播的话，广播里留着旧端口，而对端是拿广播里的端口当
    // 拨号目标的（5s 探活不刷新端口），它会一直拨一个没人听的地址 —— 直到本机重启，
    // 或用户切一次「离线→在线」（那条路会用 `bound_port` 重注册）。
    if port_changed {
        let arc_state = state.inner().clone();
        let _ = tokio::spawn(async move {
            // UDP 公告里播的是 HTTP 端口：先停，等新端口绑定后再起，别让对端拿旧端口拨。
            crate::localsend::stop(&arc_state);
            server::stop_server(&arc_state).await;
            match server::ensure_server(arc_state.clone()).await {
                Ok(port) => {
                    // `ensure_server` 自己已经记了 `HTTP server started`（带实际端口）；
                    // 这里不再重复一条。
                    // 广播跟着重启后的端口走（配置端口还被占的话会再顺延一次）；
                    // 离线时照旧不播。
                    if arc_state.is_online() {
                        register_mdns(&arc_state, port);
                    }
                    crate::localsend::start_if_enabled(&arc_state);
                    let _ = app.emit(ws::events::ui::SERVER_STARTED, port);
                }
                Err(e) => {
                    error!("HTTP server restart failed: {e}");
                    let _ = app.emit(ws::events::ui::SERVER_ERROR, e);
                }
            }
        });
    }

    Ok(state.config.lock().settings())
}

// ---------------------------------------------------------------------------
// BeyondCompare 集成（F-41 ~ F-43）
// ---------------------------------------------------------------------------

/// `slot_for` = 右键菜单里那一项是文件还是文件夹（前端给 `"file"` / `"folder"`）：
/// BC 按类型取槽，我们也按类型取，好让菜单里那行与真正要比的那一档**一致**。
/// 没有上下文（启动、设置面板）时传 `null`。
#[cfg(desktop)]
#[tauri::command]
fn bc_status(slot_for: Option<String>, state: State<'_, Arc<AppState>>) -> bc::BcStatusDto {
    let prefer = match slot_for.as_deref() {
        Some("file") => Some(bc::ShellSlot::File),
        Some("folder") => Some(bc::ShellSlot::Folder),
        _ => None,
    };
    bc::status(state.inner(), prefer)
}

#[cfg(desktop)]
#[tauri::command]
fn bc_set_left(
    target: BcTarget,
    state: State<'_, Arc<AppState>>,
) -> Result<bc::BcStatusDto, String> {
    bc::set_left(state.inner(), &target)?;
    // 刚写完两个槽都是这一项：读哪一档都一样，给 `None`（文件夹槽优先）
    Ok(bc::status(state.inner(), None))
}

/// 与左侧比对：左边读槽里的**原文**，右边是右键这一项 —— 本机共享项给本地路径，
/// 对端共享项给 `profile:<ip:port>?<shareId>/<路径>`（顺手写好 WebDAV profile）。
#[cfg(desktop)]
#[tauri::command]
fn bc_compare_with_left(target: BcTarget, state: State<'_, Arc<AppState>>) -> Result<(), String> {
    bc::compare_with_left(state.inner(), &target)
}

// ---------------------------------------------------------------------------
// Server / Device commands
// ---------------------------------------------------------------------------

#[tauri::command]
fn get_actual_port(state: State<'_, Arc<AppState>>) -> u16 {
    state.server_port.load(std::sync::atomic::Ordering::SeqCst)
}

/// 本机内网地址（左下角「端口 · IP」用）。
///
/// 多网卡（有线 + 无线 + VPN）时会返回好几个：`primary` 是界面显示的那一个，
/// `all` 供悬停提示把其余几个列全 —— 只显示第一个是必须的（footer 装不下），
/// 但"我还有别的地址"这件事得让人看得见，否则跨网段手动添加时会对不上号。
#[derive(Debug, Serialize)]
struct LocalAddresses {
    primary: Option<String>,
    all: Vec<String>,
}

#[tauri::command]
fn local_addresses() -> LocalAddresses {
    let all = server::local_ipv4_addresses();
    LocalAddresses {
        primary: all.first().cloned(),
        all,
    }
}

/// 某条共享项的**免配对下载链接**（右键「复制下载链接」）。
///
/// 只有开着广播开关的共享项才给链接 —— 与公开路由 `/s/<id>` 的 gate 是同一个字段
/// （`broadcast_enabled`），关掉开关链接立刻失效，不需要另存一份令牌。
///
/// 地址取首选内网 IPv4（与左下角「IP:端口」同一来源），协议用 **http**：主端口默认只服务
/// 回环明文，但共享链接是唯一例外（`net::dispatch_conn` 只放行 `/s/*`），于是另一台设备的
/// 浏览器打开就直接下载，不会先弹自签证书警告。
///
/// URL 最后一段带上下载文件名（目录是 `<名字>.zip`）：有些浏览器/下载器只按路径最后一段
/// 取名，`Content-Disposition` 会被它们忽略；带一段名字后两边都能得到正确的文件名。
#[tauri::command]
fn share_download_url(
    share_id: String,
    path: Option<String>,
    name: Option<String>,
    is_dir: Option<bool>,
    state: State<'_, Arc<AppState>>,
) -> Result<String, String> {
    let share = state
        .config
        .lock()
        .shares
        .iter()
        .find(|s| s.id == share_id && s.broadcast_enabled)
        .cloned()
        .ok_or_else(|| "共享项不存在或未开启广播".to_string())?;
    // 免配对链接不认设备，会绕过「仅指定设备」的范围：该模式下不提供。
    if share.peer_access.is_some() {
        return Err("仅共享给指定设备时不提供免配对下载链接".to_string());
    }
    // 前端树节点用 `/` 分隔，这里统一一下；空串 = 共享项根。
    let rel = path.unwrap_or_default().replace('\\', "/");
    if !crate::server::safe_relative_share_path(&rel) {
        return Err("共享项内路径非法".to_string());
    }
    let display_name = name
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| share.name.clone());
    let download_name =
        crate::server::share_download_name(&display_name, is_dir.unwrap_or(false));
    // URL 最后一段只是兜底文件名；分隔符/`..` 不能落进路径段（`path_segments_mut` 会编码
    // 它们，但浏览器解码后可能又当成路径）。其余字符（中文、空格、`#`）交给 `url` 编码。
    let mut url_name = download_name.replace(['/', '\\'], "_");
    if url_name == "." || url_name == ".." {
        url_name = "_".to_string();
    }
    let ip = crate::server::local_ipv4_addresses()
        .into_iter()
        .next()
        .ok_or_else(|| "本机没有可用的内网地址（先连上局域网）".to_string())?;
    let port = state.server_port.load(std::sync::atomic::Ordering::SeqCst);
    if port == 0 {
        return Err("HTTP 服务尚未启动".to_string());
    }
    share_download_url_at(&ip, port, &share.id, &rel, &url_name)
}

/// `share_download_url` 的纯函数部分：地址、端口、共享项 id、相对路径与兜底文件名 → URL。
///
/// `path` 走 `query_pairs_mut`，兜底文件名走 `path_segments_mut`（而不是手拼）：中文、空格、
/// `#`/`&` 这些字符都由 `url` 按各自规则编码，服务端再原样解码/忽略。
pub(crate) fn share_download_url_at(
    ip: &str,
    port: u16,
    share_id: &str,
    rel: &str,
    tail: &str,
) -> Result<String, String> {
    let mut url = url::Url::parse(&format!("http://{ip}:{port}"))
        .map_err(|e| format!("生成本机地址失败：{e}"))?;
    url.set_path(&crate::server::share_link_path(share_id));
    if !tail.is_empty() {
        url.path_segments_mut()
            .map_err(|_| "生成下载文件名失败".to_string())?
            .push(tail);
    }
    if !rel.is_empty() {
        url.query_pairs_mut().append_pair("path", rel);
    }
    Ok(url.into())
}

/// 一条 LocalSend 发现行是否应该藏掉：本机已经用 OrbDrop 身份认识这台设备。
///
/// 两条判据见调用点：`ls-<证书指纹>` 命中已知 OrbDrop 指纹（主），或同一个 `ip:port`
/// （老版本对端没报 `fp` 时的兜底）。
fn is_duplicate_localsend_row(
    row: &serde_json::Value,
    peers: &[PeerDevice],
    duplicate_localsend_ids: &HashSet<String>,
) -> bool {
    let id = row.get("id").and_then(|v| v.as_str()).unwrap_or_default();
    if duplicate_localsend_ids.contains(id) {
        return true;
    }
    let ip = row.get("ip").and_then(|v| v.as_str()).unwrap_or_default();
    let port = row.get("port").and_then(|v| v.as_u64()).unwrap_or(0) as u16;
    peers
        .iter()
        .any(|p| p.ip == ip && p.port == port && p.port != 0)
}

#[tauri::command]
fn list_devices(state: State<'_, Arc<AppState>>) -> Vec<serde_json::Value> {
    merged_device_rows(state.inner())
}

/// `list_devices` 的实现：OrbDrop 设备表 + LocalSend 发现行（去重后）合并成界面看到的行。
///
/// 抽出来是为了能在单测里用真实 `AppState` 验跨协议去重，而不是只测判据函数。
fn merged_device_rows(state: &AppState) -> Vec<serde_json::Value> {
    // 两份快照各自锁一次、不嵌套：设备表与配置表是两把独立的锁，嵌套着取是白送一个
    // 死锁面（两处顺序不同就够）。设备表本身很小（一屏设备数），拷一份不值一提。
    let peers = state.peers.lock().clone();
    let (remarks, observed_fingerprints, localsend_on, blocked) = {
        let config = state.config.lock();
        (
            config.device_remarks.clone(),
            config.observed_fingerprints.clone(),
            config.localsend_enabled,
            config
                .blocked_peers
                .iter()
                .map(|b| b.id.clone())
                .collect::<HashSet<String>>(),
        )
    };
    // 读一次凭据库就够：`verified` 是"已配对且指纹已钉住"，界面用它决定状态点实心/空心。
    // 读失败时不要把已配对设备全画成"未验证"——退回 `paired`，避免一次瞬时抖动让满屏变空心。
    let credentials = crate::credential::load_credentials();

    // 跨协议去重：同一台机器既跑 OrbDrop 又开着 LocalSend 时，两张发现表各有一行。
    // LocalSend 行的 id 是**握手证书指纹**的派生（`ls-<hex>`），而本机从三条路知道
    // 对端 OrbDrop 身份的证书指纹：mDNS TXT 的 `fp`（本次启动刚看见）、凭据库
    // （已配对）、`observed_fingerprints`（未配对但核实过）。命中任一即同一台设备。
    //
    // 只取**当前设备表里有的 id**：观察指纹表按 knownPeers 存，可能留着已经没有行的旧
    // id；用它去藏 LocalSend 行会把一台真实可见的设备直接藏没。
    let mut orbdrop_fingerprints: HashSet<String> = HashSet::new();
    for p in &peers {
        if let Some(fp) = state.mdns_fingerprint_of(&p.id) {
            orbdrop_fingerprints.insert(fp);
        }
        if let Some(fp) = observed_fingerprints.get(&p.id) {
            orbdrop_fingerprints.insert(fp.trim().to_ascii_lowercase());
        }
        if let Ok(map) = &credentials {
            if let Some(c) = map.get(&p.id) {
                orbdrop_fingerprints.insert(c.fingerprint.trim().to_ascii_lowercase());
            }
        }
    }
    orbdrop_fingerprints.retain(|fp| !fp.is_empty());
    let duplicate_localsend_ids: HashSet<String> = orbdrop_fingerprints
        .iter()
        .map(|fp| crate::localsend::id_for_fingerprint(fp))
        .collect();

    let mut rows: Vec<serde_json::Value> = peers
        .iter()
        .filter(|p| !blocked.contains(&p.id))
        .map(|p| {
            let connected = state.ws.has_connection(&p.id);
            // 关系以**凭据库**为准（与 `AppState::is_paired` 同一条规则）：行上的 `paired`
            // 可能被清扫/旧版本覆盖写弄丢，但 token 还在 —— 那时界面仍应显示「已配对」，
            // 而不是把一台长连接还活着的设备画成「未配对」。凭据读失败时退回行上的标记。
            let paired = match &credentials {
                Ok(map) => p.paired || map.contains_key(&p.id),
                Err(_) => p.paired,
            };
            let verified = connected
                || match &credentials {
                    Ok(map) => {
                        paired && map.get(&p.id).is_some_and(|c| !c.fingerprint.is_empty())
                    }
                    Err(_) => paired,
                };
            serde_json::json!({
                "id": p.id,
                "name": p.name,
                "ip": p.ip,
                "port": p.port,
                "online": p.online,
                "paired": paired,
                // 协议面：LocalSend 行由下面的独立表合并进来；OrbDrop 行显式标出来，
                // 旧前端不读这个字段时按默认 `orbdrop` 处理。
                "transport": "orbdrop",
                // 「看得见但连不上」（F-106）：记录还在（对端在喊），但探活没成 —— 界面据此把这一行
                // 留在列表里，并在用户**发起连接**时补一句"这张网可能把单播隔开了"；**不是**一个状态档
                // （那一行照常画「未绑定」/「离线」）。`online` 的定义不动（探活成功 = 真连得上）。
                "seen": state.is_seen(&p.id),
                // 此刻是不是经别人中转（F-106）：**不上界面**（用户要求，两端都不写「经 X 中转」），
                // 只留给前端 `unicastBlocked` 那条判据 —— 它区分"拨的是借来的中转端点"与"直连不通"。
                "relayVia": p.relay_via(),
                // Real WS link state — "长连接" in the UI follows this, not `online`
                // (a peer can answer HTTP push invites without any WS session).
                "connected": connected,
                // 已配对且证书指纹已钉住（或这条长连接已经证明过）：界面用它决定状态点的
                // 实心/空心。未配对、已配对但指纹为空的老记录都是 false。
                "verified": verified,
                // 没连着的时候"为什么"：重连中 / 等对端上线 / 已停止（对端断开过、token 失效…）。
                // 界面把它显示成人话，用户才知道该等、该点「连接」、还是该重新配对。
                "linkState": state.ws.link_state(&p.id),
                // 本机给这台设备起的备注（F-101）：只存在本机，**不参与任何对外报文** ——
                // 界面把它拼成显示名「备注(设备名)」（前端 `deviceDisplayName`）。
                "remark": remarks.get(&p.id),
            })
        })
        .collect();

    // LocalSend 行是**临时观察值**，单独一张表；这里只做展示层合并。同一台设备
    // 同时被 mDNS 和 LocalSend 看到时（一台 OrbDrop 实例既播 `_orbdrop` 又播
    // `_localsend`），只保留 OrbDrop 行 —— 它有 id/配对/长连接，信息更全。
    //
    // 两条判据：
    // 1. 同一个 `ip:port`（老版本对端没在 TXT 里报 `fp` 时的兜底）；
    // 2. **证书指纹相同**：LocalSend 公告里的 `fingerprint` 就是 OrbDrop 的 TLS
    //    身份，`ls-<fp>` 命中本机已知的任何一枚 OrbDrop 指纹 = 同一台机器。这是
    //    主判据 —— 两条协议的监听端口本来就不一样（53317 vs 主端口），单看端点
    //    永远合不上。
    if localsend_on {
        for row in state.localsend.rows(&remarks) {
            if row
                .get("id")
                .and_then(|v| v.as_str())
                .is_some_and(|id| blocked.contains(id))
            {
                continue;
            }
            if is_duplicate_localsend_row(&row, &peers, &duplicate_localsend_ids) {
                continue;
            }
            rows.push(row);
        }
    }
    rows
}

/// F-107：本机的中转记忆（网段级策略 + 各自的池 + 设备级链路）。
///
/// 界面「设置 → 高级」拿它列出「目标网段 → 中转网段 → 池 + 最后成功时间」，并支持逐条清除
/// —— 记忆落了盘，就该让用户看得见、删得掉。
#[tauri::command]
fn relay_memory(state: State<'_, Arc<AppState>>) -> Vec<serde_json::Value> {
    state.relay_routes_json()
}

/// F-107：清掉中转记忆。`target_cidr` 给了就只清那一条网段级策略（连同挂在它上面的设备级
/// 链路），不给就全清。返回清掉的条数。
#[tauri::command]
fn clear_relay_memory(target_cidr: Option<String>, state: State<'_, Arc<AppState>>) -> usize {
    state.clear_relay_memory(target_cidr.as_deref())
}

/// F-106/F-107：本机此刻替别人开着的中转端点（设置里显示「正在替 N 台设备中转」并一键收掉）。
#[tauri::command]
fn relay_status(state: State<'_, Arc<AppState>>) -> serde_json::Value {
    let active: Vec<serde_json::Value> = state
        .relays
        .snapshot()
        .into_iter()
        .map(|(requester, target, port)| {
            serde_json::json!({ "requester": requester, "target": target, "port": port })
        })
        .collect();
    serde_json::json!({
        "active": active.len(),
        "entries": active,
        // 本机此刻看到的中转池（哪一段里有谁愿意中转）——排障用。
        "pools": state.pool_json(),
    })
}

/// F-106：立刻收掉本机替别人开着的全部中转（"一键收掉"，不改开关）。
#[tauri::command]
fn close_relays(state: State<'_, Arc<AppState>>) -> usize {
    let n = state.relays.active();
    crate::relay::close_all(state.inner());
    n
}

/// F-106 / S-09：本机替别人中转的**累计流量**（字节，收发两方向之和）与连接数。
///
/// 设置里只显示这一个数（"替别人搬了多少"）—— 中转方的代价就是上行带宽。它是落了盘的记录
/// （`Config::relay_bytes_total` / `relay_conns_total`），重启接着算。
#[tauri::command]
fn relay_traffic(state: State<'_, Arc<AppState>>) -> serde_json::Value {
    state.relay_traffic_json()
}

/// 写一台设备的备注（F-101）。空串 / 纯空白 = 清除；返回真正存下去的值（`null` = 已清除），
/// 界面以后端为准（超长会被截断，见 `config::REMARK_MAX_CHARS`）。
///
/// **纯本机动作**：不广播、不发 HTTP、不看在线状态 —— 未绑定与离线的设备照样能改备注
/// （设备右键菜单里这一项因此不受任何状态分档影响）。写完立刻落盘并广播 `devices://changed`，
/// 让设备行、标签栏、会话标题一起换成新显示名。
#[tauri::command]
fn set_device_remark(
    peer_id: String,
    remark: String,
    state: State<'_, Arc<AppState>>,
) -> Result<Option<String>, String> {
    let stored = {
        let mut config = state.config.lock();
        let stored = config.set_device_remark(&peer_id, &remark);
        config::save_config_at(&state.config_path, &config).map_err(|e| e.to_string())?;
        stored
    };
    state.emit_devices_changed();
    info!(peer_id, set = stored.is_some(), "device remark updated");
    Ok(stored)
}

/// 本机给设备起的**备注**（F-101）：`设备 id → 备注`，整份读一次。
///
/// 为什么要单独开一条命令（`list_devices` 的每一行里也带着 `remark`）：**备注不跟着设备行走**。
/// 没有那一行的设备（未配对、也不在地址簿：那一行只活在内存里，重启即忘 / 还没被观察到）
/// 在会话列表里照样要显示成用户起的那个备注，而那时前端手上只有"记录里对端自报的名字"
/// —— 于是"备注优先"这条设计在**离线且没有行**的时候整条失效（真机反馈：会话里显示成了
/// 设备名而不是备注）。备注是**本机的用户数据**（`config.toml` 的 `deviceRemarks`，键是设备 id），
/// 与"此刻有没有那一行"无关，所以按 id 单独给一份。
#[tauri::command]
fn list_device_remarks(
    state: State<'_, Arc<AppState>>,
) -> std::collections::HashMap<String, String> {
    state.config.lock().device_remarks.clone()
}

/// 已拉黑的设备（F-71）：设置页「已拉黑设备」用。带出本机备注，方便辨认被改了名的设备。
#[tauri::command]
fn list_blocked_devices(state: State<'_, Arc<AppState>>) -> Vec<serde_json::Value> {
    let config = state.config.lock();
    let mut rows: Vec<serde_json::Value> = config
        .blocked_peers
        .iter()
        .map(|b| {
            serde_json::json!({
                "id": b.id,
                "name": b.name,
                "remark": config.device_remarks.get(&b.id),
                "ip": b.ip,
                "port": b.port,
                "transport": if b.transport.eq_ignore_ascii_case("localsend") { "localsend" } else { "orbdrop" },
                "blockedAt": b.blocked_at,
            })
        })
        .collect();
    rows.sort_by(|a, b| {
        let an = a["name"].as_str().unwrap_or_default().to_lowercase();
        let bn = b["name"].as_str().unwrap_or_default().to_lowercase();
        an.cmp(&bn)
    });
    rows
}

/// 拉黑一台设备（F-71）：撤销本机给它的配对凭据、断开链路、删除设备行，并把它写进
/// 持久化拒绝名单。之后它的发现、配对/连接请求、消息、推送与中转请求一律被拒；
/// 要恢复只能到设置页「已拉黑设备」里解除（重新发现后需要重新配对）。
fn block_peer_impl(state: &Arc<AppState>, peer_id: &str) -> Result<(), String> {
    let id = peer_id.trim().to_string();
    if id.is_empty() {
        return Err("设备标识为空".into());
    }
    if id == state.config.lock().device_id {
        return Err("不能拉黑本机".into());
    }
    let previous = {
        state
            .config
            .lock()
            .blocked_peers
            .iter()
            .find(|b| b.id == id)
            .cloned()
    };
    let orb = state.get_peer(&id);
    let ls = state.localsend.get(&id);
    let transport = if orb.is_some() {
        "orbdrop".to_string()
    } else if ls.is_some() {
        "localsend".to_string()
    } else {
        previous
            .as_ref()
            .map(|b| b.transport.clone())
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| "orbdrop".to_string())
    };
    let name = orb
        .as_ref()
        .map(|p| p.name.clone())
        .or_else(|| ls.as_ref().map(|p| p.alias.clone()))
        .or_else(|| previous.as_ref().map(|b| b.name.clone()))
        .unwrap_or_else(|| id.clone());
    let (ip, port) = orb
        .as_ref()
        .map(|p| (p.ip.clone(), p.port))
        .or_else(|| ls.as_ref().map(|p| (p.ip.clone(), p.port)))
        .or_else(|| previous.as_ref().map(|b| (b.ip.clone(), b.port)))
        .unwrap_or_default();

    // 先读旧凭据再撤销：拉黑后本机不再认它对端的任何请求，但为了对端仍显示
    // 「离线 + 配对状态不变」，要把旧 token 的哈希和证书指纹留在黑名单里，
    // 入站时才能把它的请求伪装成「本机离线」503（而不是 401 需配对）。
    let stored_credential = credential::load_credentials()
        .map_err(|e| e.to_string())?
        .get(&id)
        .cloned();
    let token_hash = stored_credential
        .as_ref()
        .filter(|c| !c.token.is_empty())
        .map(|c| credential::token_digest(&c.token))
        .or_else(|| previous.as_ref().map(|b| b.token_hash.clone()))
        .unwrap_or_default();
    let observed_fingerprint = {
        let config = state.config.lock();
        config.observed_fingerprints.get(&id).cloned()
    };
    let fingerprint = stored_credential
        .as_ref()
        .map(|c| c.fingerprint.trim().to_ascii_lowercase())
        .filter(|fp| !fp.is_empty())
        .or_else(|| {
            observed_fingerprint
                .as_deref()
                .map(str::trim)
                .filter(|fp| !fp.is_empty())
                .map(str::to_ascii_lowercase)
        })
        .or_else(|| state.mdns_fingerprint_of(&id))
        .or_else(|| previous.as_ref().map(|b| b.fingerprint.clone()))
        .unwrap_or_default();
    // 先撤销凭据：这一步失败就原样返回，别把设备清了却留下还能用的 token。
    if stored_credential.is_some() {
        credential::remove_peer(&id).map_err(|e| e.to_string())?;
    }
    {
        let mut config = state.config.lock();
        config.block_peer(BlockedPeer {
            id: id.clone(),
            name,
            ip,
            port,
            transport,
            token_hash,
            fingerprint,
            blocked_at: String::new(),
        });
        config.peers.retain(|p| p.id != id);
        config.clipboard_sync_peers.retain(|p| p != &id);
        config.known_peers.remove(&id);
        config.observed_fingerprints.remove(&id);
        config.relay_links.remove(&id);
        for route in &mut config.relay_routes {
            route.via_devices.retain(|v| v != &id);
            route.via_paired.retain(|v| v != &id);
            route.via_addrs.retain(|d| d.id != id);
        }
        // 拉黑后关系就此结束：把该设备从所有共享项的指定设备授权里摘掉（免得解禁后幽灵授权）。
        for share in &mut config.shares {
            if let Some(grants) = &mut share.peer_access {
                grants.retain(|grant| grant.peer_id != id);
            }
        }
        config::save_config_at(&state.config_path, &config).map_err(|e| e.to_string())?;
    }
    state.purge_blocked_peer_runtime(&id);
    crate::pair::cancel_peer_invites(state, &id, "对方已被拉黑");
    crate::link::cancel_incoming_for_peer(state, &id, "对方已被拉黑");
    crate::clipboard_sync::forget_peer(state, &id);
    let pending_invites: Vec<String> = state
        .push
        .inbound
        .lock()
        .iter()
        .filter(|(_, inv)| inv.sender.id == id)
        .map(|(invite_id, _)| invite_id.clone())
        .collect();
    for invite_id in pending_invites {
        crate::transfer::reject_invite_with(state, &invite_id, "对方已被拉黑");
    }
    for invite_id in state.push.waiting_invites_of(&id) {
        let _ = crate::transfer::cancel_push(state, &invite_id);
    }
    crate::chat::flush_queued(state, &id);
    notify_shares_changed(state);
    crate::bc::provision_profiles(state);
    crate::state::refresh_trust(state);
    state.emit_devices_changed();
    info!(peer_id = %id, "device blocked");
    Ok(())
}

#[tauri::command]
fn block_peer(peer_id: String, state: State<'_, Arc<AppState>>) -> Result<(), String> {
    block_peer_impl(state.inner(), &peer_id)
}

/// 解除拉黑（F-71）：只把它从拒绝名单移除。已配对的凭据在拉黑时已经撤销，重新出现后
/// 需要重新配对；如果记得最后地址，会立刻补一行未绑定设备并触发一次探活。
fn unblock_peer_impl(state: &Arc<AppState>, peer_id: &str) -> Result<(), String> {
    let id = peer_id.trim().to_string();
    let entry = {
        let mut config = state.config.lock();
        let entry = config.unblock_peer(&id);
        if entry.is_some() {
            config::save_config_at(&state.config_path, &config).map_err(|e| e.to_string())?;
        }
        entry
    };
    let Some(entry) = entry else {
        return Ok(());
    };
    if !entry.transport.eq_ignore_ascii_case("localsend") && crate::ids::is_segment(&entry.id) {
        let row = PeerDevice {
            id: entry.id.clone(),
            name: if entry.name.trim().is_empty() {
                entry.id.clone()
            } else {
                entry.name.clone()
            },
            ip: entry.ip.clone(),
            port: entry.port,
            online: false,
            paired: false,
            ..Default::default()
        };
        state.upsert_peer(&row);
        if !entry.ip.trim().is_empty() && entry.port != 0 {
            let st = state.clone();
            crate::task::spawn("probe after unblock", async move {
                crate::state::probe_peers_once(&st).await;
            });
        }
    } else {
        state.emit_devices_changed();
    }
    info!(peer_id = %id, "device unblocked");
    Ok(())
}

#[tauri::command]
fn unblock_peer(peer_id: String, state: State<'_, Arc<AppState>>) -> Result<(), String> {
    unblock_peer_impl(state.inner(), &peer_id)
}

#[tauri::command]
async fn start_http_server(state: State<'_, Arc<AppState>>) -> Result<u16, String> {
    let arc_state = state.inner().clone();
    server::ensure_server(arc_state).await
}

/// 界面回到前台时通知后端（移动端 `visibilitychange` / Android `MainActivity.onResume`）。
///
/// 与移动端窗口事件（`WindowEvent::Resumed` / `Focused(true)`）汇到同一个幂等入口：
/// 立刻探活并唤醒记着长连接设备的拨号循环（见 `ws::resume_on_foreground`）。
/// 重复触发由那里的防抖窗口合并，所以多条触发路径并存是安全的。
#[cfg(mobile)]
#[tauri::command]
fn app_foreground(state: State<'_, Arc<AppState>>) {
    ws::resume_on_foreground(state.inner());
}

// ---------------------------------------------------------------------------
// 本机「在线 / 离线」（面板右上角状态框）
// ---------------------------------------------------------------------------

/// 本机实际在听的 HTTP 端口：被占用时服务器从配置端口往上试到 +10，所以两者可能不同
/// （mDNS 记录里播的必须是**实际**端口，否则对端拿到一个没人听的地址）。
///
/// 规则只有一份（`AppState::listening_port`）—— 判"一个来源地址是不是我自己"用的
/// 也是它，两处各算各的迟早会分叉。
fn bound_port(state: &AppState) -> u16 {
    state.listening_port()
}

/// 本机切到「离线」后，所有**对外**动作一律挡在门口。
///
/// 不是安全边界，是**诚实**：这些动作都要对端能回连本机（WS 升级、HTTP 回执、探活），
/// 而离线时本机对一切入站请求回 503 —— 放出去只会卡到超时、或者更糟，在对端留下一个
/// "本机在线"的假象。错误文案直接告诉用户切回「在线」。
fn ensure_online(state: &AppState) -> Result<(), String> {
    if state.is_online() {
        Ok(())
    } else {
        Err("本机处于「离线」，先在上方状态框切回「在线」".to_string())
    }
}

/// 切到「离线」时要做的本机副作用（**唯一入口**：`apply_online(false)`；集成测试也用它）。
///
/// 四件事：① 注销 mDNS 广播（对端发现不到本机）；② 掐掉全部长连接与拨号循环；③ **收掉本机
/// 替别人开着的中转端点** —— 离线 = 隐身，对所有设备都不可见，中转不能例外（端点在 `relay`
/// 里是个裸 TCP 监听，不归 HTTP 那层管，只有这里收得掉；`relay::serve` 另有一道 `is_online`
/// 兜底）；④ 把现有设备行标成离线（显示层，切回在线后 5s 探活会纠正回来）。
pub fn apply_offline(arc: &Arc<AppState>) {
    // 离线 = 两个协议一起隐身：先关 LocalSend 的 UDP 组播与在途会话，再注销 mDNS。
    // 顺序不关键，但 LocalSend 必须**真的关 socket**，不能只是不再发公告。
    crate::localsend::stop(arc);
    unregister_mdns(arc);
    arc.ws.drop_all();
    crate::relay::close_all(arc);
    // "刚听到过"那一档也一起清掉：离线 = 隐身，这一刻设备列表就该是"谁都不在线"，
    // 而这一档是**本机在线上**才成立的知识 —— 留着它，切回在线之后会有一批行靠 60s 内
    // 的旧证据"凭空"在线（探活还没敲过它们）。切回在线由探活重新建立。
    arc.clear_all_heard();
    let ids: Vec<String> = arc.peers.lock().iter().map(|p| p.id.clone()).collect();
    for id in ids {
        arc.set_peer_online(&id, false);
    }
}

/// 重新挂上 mDNS 广播：设备名/端口改了之后要重注册，切回「在线」时也要。
///
/// 注册的记录里带着端口与设备名，所以每次都是"丢掉旧 daemon、按新参数再注册一个"。
fn register_mdns(state: &Arc<AppState>, port: u16) {
    register_mdns_scoped(state, port, discover::Scope::current());
}

/// `register_mdns` 的可指定作用域版本（单测要固定用 LAN，不能受 `ORBDROP_ALLOW_MULTI` 影响）。
fn register_mdns_scoped(state: &Arc<AppState>, port: u16, scope: discover::Scope) {
    // 测量模式不进入局域网发现/广播。
    if config::measure_mode() {
        return;
    }
    // 旧的那一份**先撤下来**：改名/换端口都是"替换"，不是"再加一条"。而且必须
    // 注销 + 关掉 daemon（`discover::release`），只丢句柄的话旧记录会一直挂在网上 ——
    // 对端每次解析到它，就把旧名字写回设备行一次。
    release_mdns(state);
    let (device_name, device_id, allow_relay) = {
        let cfg = state.config.lock();
        (
            cfg.device_name.clone(),
            cfg.device_id.clone(),
            cfg.allow_relay,
        )
    };
    // 注册失败时保持"没有注册"（`None`）：留着一个空的注册等于以为自己在网上。
    *state.mdns_reg.lock() = discover::register(port, &device_name, &device_id, allow_relay, scope);
}

/// 撤下当前 mDNS 注册（换注册、切「离线」共用）。
///
/// 注销必须按**注册那一刻的全名**点名（存在 `mdns_reg` 里）：按当前配置拼出来的全名在
/// 改过名之后已经不是线上那一条了。注销会立刻发一条 TTL=0 的告别包，而不是等对端缓存
/// 自然过期（TXT 的 TTL 有 75 分钟）。
fn release_mdns(state: &Arc<AppState>) {
    let Some(reg) = state.mdns_reg.lock().take() else {
        return;
    };
    info!(fullname = %reg.fullname, "mDNS service released");
    discover::release(reg);
}

/// 注销 mDNS 广播（离线 = 隐身）。
///
/// 与"换注册"共用 `release_mdns`：注销要点名到注册那一刻的全名，并且**关掉** daemon
/// （`ServiceDaemon` 没有 `Drop`，只丢句柄等于没注销 —— 对端缓存里那条记录要等到 TTL
/// 过期才消失，而且旧记录会一直答 query）。
fn unregister_mdns(state: &Arc<AppState>) {
    release_mdns(state);
}

/// 切本机「在线 / 离线」（面板右上角状态框、托盘右键菜单两个入口共用这一份实现）。
///
/// **离线 = 隐身**，三件事一起做：注销 mDNS 广播（对端发现不到本机）、掐掉全部长连接与
/// 拨号循环、由 `server::presence_middleware` 拒收一切入站请求（对端的 5s 探活因此把它
/// 判成离线）。**其余一律不动**：配对关系、token、共享项、地址簿里的长连接记忆全保留，
/// 所以切回「在线」就是"重新广播 + 按记忆把链路接回来"（F-16 那条路）。
///
/// 状态落盘（`Config::online`）：用户选了离线就一直离线，重启也是。
///
/// **必须是唯一入口**：副作用有 mDNS 注销、断链、落盘三样，多一份实现就必然漏一样。
/// 命令（前端）与托盘菜单都走这里；状态没变时早退，所以重复调用是安全的。
pub(crate) fn apply_online(
    arc: &Arc<AppState>,
    app: &AppHandle,
    online: bool,
) -> Result<bool, String> {
    if arc.is_online() == online {
        return Ok(online);
    }
    arc.set_local_online(online);

    if online {
        register_mdns(arc, bound_port(arc));
        crate::localsend::start_if_enabled(arc);
        ws::restore_links_on_startup(arc);
        // 离线期间对端收不到任何东西（本机整个路由回 503），够不着的那些消息在排队：
        // 切回在线就把它们发出去（"在途"的那些不退 —— 它们是真的在飞）。
        chat::flush_all_queued(arc);
        transfer::flush_all_queued_pushes(arc);
    } else {
        apply_offline(arc);
    }

    arc.emit_devices_changed();
    let _ = app.emit(
        ws::events::ui::LOCAL_ONLINE,
        serde_json::json!({ "online": online }),
    );
    info!(online, "local presence changed");
    Ok(online)
}

#[tauri::command]
fn set_online(
    online: bool,
    state: State<'_, Arc<AppState>>,
    app: AppHandle,
) -> Result<bool, String> {
    apply_online(state.inner(), &app, online)
}

#[tauri::command]
fn get_peer_token(peer_id: String) -> Result<Option<String>, String> {
    credential::get_peer_token(&peer_id).map_err(|e| e.to_string())
}

/// F-15：设备凭据状态（只给摘要，不把明文 token 送到界面）。
/// `tokenDigest` 是 SHA-256 前 16 位；`fingerprint` 是本机钉住的对端证书指纹。
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct PeerCredentialStatus {
    paired: bool,
    token_digest: String,
    fingerprint: String,
}

#[tauri::command]
fn peer_credential_status(peer_id: String) -> Result<PeerCredentialStatus, String> {
    let token = credential::get_peer_token(&peer_id).map_err(|e| e.to_string())?;
    let fingerprint = credential::get_peer_fingerprint(&peer_id)
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
    let token_digest = token
        .as_deref()
        .map(credential::token_digest)
        .map(|d| d.chars().take(16).collect::<String>())
        .unwrap_or_default();
    Ok(PeerCredentialStatus {
        paired: token.is_some(),
        token_digest,
        fingerprint,
    })
}

/// 用户点「连接」（F-16）：**先问对端一句**（同意制，见 `crate::link`），得到同意才拨号。
///
/// 返回 `ConnectOutcome`（前端按它决定要不要挂"等待对方同意"的卡片）：
/// - `asked`：请求已挂在对方通知里等它点头，本机不等在这儿 —— 结果走
///   `link://request_result` 事件回来（那边同意后本机自己拨号）。
/// - `dialing`：**已经没有可问的人**（对端不在网上 / 是老版本）或链路本来就在：直接拨号，
///   与旧行为一致。
///
/// 无论哪一条，本机「断开」的暂停都当场结束：按钮已经按了，这一台不该再拿"本机暂停"
/// 挡着自己（`link::request` 在同意后会写 `Wanted`；`dialing` 这一支在这里写）。
///
/// **保持 async**：请求与拨号任务都要在运行时上跑。
#[tauri::command]
async fn connect_peer(
    peer_id: String,
    state: State<'_, Arc<AppState>>,
) -> Result<ConnectOutcome, String> {
    ensure_online(&state)?;
    if state.is_blocked(&peer_id) {
        return Err("对方已被拉黑，请先在设置中解除拉黑".into());
    }
    let Some(peer) = state.get_peer(&peer_id) else {
        return Err("设备不存在".to_string());
    };
    // 长连接只与**已配对**的设备建立（`dial_now` 里同一道关）：未绑定的设备得先配对。
    if !peer.paired {
        return Err(format!("还没有与「{}」配对", peer.name));
    }
    if state.ws.has_connection(&peer_id) {
        return Ok(ConnectOutcome::Dialing);
    }
    // 本机的暂停先结束（内存 + 地址簿），再问对端。
    state.ws.resume(&peer_id);

    // 对端不在网上（探活就判"离线"）、或**手上没有任何能拨的地址**（直连地址与借来的中转
    // 端点都没有）→ 没人能点头：退回直接拨号，让拨号循环去等它上线。
    if !peer.online || !peer.dialable() {
        state.set_link_intent(&peer_id, LinkIntent::Wanted);
        ws::ensure_link_now(state.inner(), &peer_id);
        return Ok(ConnectOutcome::Dialing);
    }

    link::request(state.inner(), &peer_id)?;
    Ok(ConnectOutcome::Asked)
}

/// 「连接」这件动作的两种开局（前端只认这两种：挂卡片 / 直接等链路）。
///
/// 卡片由 `link://request_sent` / `link://request_result` 两条事件驱动（与配对邀请同一套），
/// 所以这里不带 requestId —— 界面不该同时从两个地方拼同一件事。
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
enum ConnectOutcome {
    /// 请求已经发出去、挂在对方通知里等它点头（结果走 `link://request_result`）。
    Asked,
    /// 本机正在拨号（对端不在网上 / 老版本 / 链路本来就在）：与旧行为一致。
    Dialing,
}

/// 接收方：用户点了「接受」——放行对方的这一次拨号（并结束本机对它的「断开」暂停）。
#[tauri::command]
fn accept_link_request(
    request_id: String,
    state: State<'_, Arc<AppState>>,
) -> Result<String, String> {
    let peer = link::accept(state.inner(), &request_id)?;
    info!(peer = %peer, "link request accepted, waiting for the peer to dial");
    Ok(peer)
}

/// 接收方：用户点了「拒绝」——给发起方一个明确的"不"。
#[tauri::command]
fn reject_link_request(request_id: String, state: State<'_, Arc<AppState>>) {
    link::reject(state.inner(), &request_id);
}

/// 发起方：用户点了「取消」——不再等这一次结果，并（尽力）把对方那条通知撤掉。
#[tauri::command]
fn cancel_link_request(request_id: String, state: State<'_, Arc<AppState>>) -> Result<(), String> {
    link::cancel(state.inner(), &request_id)
}

/// Drop the long connection and keep it down (auto-connect stays off) until the
/// user here reconnects, or the peer asks to connect with its own 「连接」 and
/// this user accepts the resulting `/link/request` confirmation.
///
/// 「断开」的意图也跨重启有效，而且**两个方向都要**：本机不主动拨（`auto_connect`
/// 清零），也拒绝对端的自动重拨（`paused` 落盘 —— 这一半要是只留在内存里，重启后
/// 对端照旧记着这次长连接，它一看见本机上线就拨过来、本机一收，双方又回到「长连接」，
/// 用户按的这一下等于没按）。
#[tauri::command]
fn disconnect_peer(peer_id: String, state: State<'_, Arc<AppState>>) -> Result<(), String> {
    if state.get_peer(&peer_id).is_none() {
        return Err("设备不存在".to_string());
    }
    state.ws.pause(&peer_id);
    state.set_link_intent(&peer_id, LinkIntent::Paused);
    // `ws.pause` 会直接 abort 拨号任务（来不及走会话收尾），这里显式清理剪贴板同步的
    // 待处理申请与去重基线，避免旧的“对方正在申请”把下一次申请挡住。
    crate::clipboard_sync::on_link_down(&state, &peer_id);
    state.emit_devices_changed();
    // 立刻告诉对端（失败由 WS 心跳兜底）：对端不用等 90 秒才发现这条链路没了。
    crate::link::notify_peer_paused(state.inner(), &peer_id);
    Ok(())
}

// ---------------------------------------------------------------------------
// Device management commands (F-11, F-14, F-71)
// ---------------------------------------------------------------------------

/// 手动添加设备（F-11）时，留空端口要探的端口个数：与 S-06 的端口段一致
/// （`3890` 起 10 个 —— 对端启动时默认端口被占会顺延到 `+1..+9`，只探 3890 会在那种
/// 机器上"添加不上"）。
const MANUAL_PORT_SCAN: u16 = 10;

/// Add a device manually by IP:port. Probes /pair/info to get identity.
///
/// 本机这一半是"存一行"；**对方那一半**由 [`notify_manual_add`] 补上（同一件事的两侧：
/// 同网段时 mDNS 会让两边互相看见，跨网段只剩这一条单播）。
///
/// `port == 0` = 用户没填端口：从默认端口起探 `MANUAL_PORT_SCAN` 个（见 `manual_peer`）。
#[tauri::command]
 async fn add_peer(
     ip: String,
     port: u16,
     state: State<'_, Arc<AppState>>,
 ) -> Result<PeerDevice, String> {
     // 离线 = 隐身：手动添加也要探测对端并发 hello，离线时一律挡住，避免在对端留下
     // "本机在线"的假象。与配对/推送/连接共用同一道门。
     ensure_online(&state)?;
     let own_id = state.config.lock().device_id.clone();
    let (port, info) = manual_peer(&ip, port, &own_id).await?;
    let id = info["id"].as_str().unwrap_or("").to_string();
    if state.is_blocked(&id) {
        return Err("这台设备已被拉黑，请先在设置中解除拉黑".into());
    }
    let name = info["name"].as_str().unwrap_or(&ip).to_string();
    let peer = PeerDevice {
        id,
        name,
        ip,
        port,
        online: true,
        paired: false,
        ..Default::default()
    };
    state.add_peer_book(peer.clone());
    // 手动添加这一跳刚做过 TLS 握手：把对端证书指纹记成未配对设备的身份锚。
    // 换 IP 时靠它判断“回来的还是不是那一台”。
    crate::state::remember_peer_fingerprint(state.inner(), &peer.id, &peer.ip);
    // 另一半（F-11）：到对方那个地址上自报一次，让它也建一行（见 `notify_manual_add`）。
    // 甩到后台：最坏要等满 1.5s 超时，而"添加"在本机已经成立，不该被它拖住。
    crate::task::spawn(
        "manual add hello",
        notify_manual_add(state.inner().clone(), peer.clone()),
    );
    Ok(peer)
}

/// 手动添加成功之后的另一半（F-11）：到对方那个地址上自报一次身份，让对方也有一行。
///
/// 手动添加是**手动版的 mDNS** —— 同网段时两边本来就互相看得见（收到一条公告各建一行），
/// 而 mDNS 跨不过路由：跨网段那台"添加得上，却只有本机看得见对方"。这一跳把另一半补上：
/// 对方的设备列表里出现本机（未绑定、在线），它才有地方输本机屏幕上那 6 位配对码
/// （没有这一行时，跨网段那台连配对都发起不了 —— `pair_confirm` 要求设备行已存在）。
/// **只建行、不建关系**：配对 / 长连接 / 共享 / 推送同意制一条都不动，关系照旧要双方主动。
///
/// 已有凭据就带上：`/pair/hello` 对"自称已配对设备"要求出示 token（与推送邀请同一道关，
/// 重新添加一台已配对设备的地址时走的就是这一档）。**best-effort**：对端是老版本（没有这条
/// 路由 → 404）、此刻隐身（503）、离线或被防火墙挡住，都只是"对方那边没有这一行"。
async fn notify_manual_add(state: Arc<AppState>, peer: PeerDevice) {
    // 取锁顺序：`listening_port` 自己会锁 config（`server_port == 0` 那一支），不能套在外面。
    let own_port = bound_port(&state);
    let (own_id, own_name) = {
        let config = state.config.lock();
        (config.device_id.clone(), config.device_name.clone())
    };
    let url = format!("{}/pair/hello", net::peer_base(&peer.ip, peer.port));
    let client = net::dial_client_timeout(
        &peer.ip,
        &peer.dial_pin(),
        std::time::Duration::from_millis(1500),
    );
    let mut req = client.post(&url).json(&serde_json::json!({
        "peerId": own_id,
        "peerName": own_name,
        "port": own_port,
    }));
    if let Ok(Some(token)) = credential::get_peer_token(&peer.id) {
        req = req.bearer_auth(token);
    }
    match req.send().await {
        Ok(resp) if resp.status().is_success() => {
            info!(peer = %peer.id, "peer told about the manual add")
        }
        // 404 = 对端还是老版本（没有这条路由）；503 = 它此刻隐身。都不是错误。
        Ok(resp) => {
            info!(peer = %peer.id, status = %resp.status(), "peer did not register this device")
        }
        Err(e) => info!(peer = %peer.id, "peer unreachable for the manual-add hello: {e}"),
    }
}

/// 在 `ip` 上找到那台设备：返回**它答话的端口**与 `/pair/info` 的回话。
///
/// - 给了端口（≠ 0）：只问那一个，问不到就报错（错在端口上，说清楚是哪一个）。
/// - 留空（0）：从 `config::default_port()` 起探 `MANUAL_PORT_SCAN` 个端口段。
///
/// 十个端口**并发**探：串行最坏情况是十次连接超时（用户只能看到"点了没反应"），并发后
/// 一轮就是一次超时的时间。答话的端口里取**最小的那个** —— S-06 是"从默认端口往上找第一个
/// 空闲的"，所以对端真实监听的端口就是这一段里最小的那个活着的（上面的顺延规则）。
///
/// **本机自己那一台要跳过**（`own_id`）：跨网段手动添加时用户完全可能把自己那台的 IP 粘进来
/// （从 footer 复制 `IP:端口` 那条路就是这么用的），而扫描时本机在默认端口上一定答话 ——
/// 不跳过就会"添加了自己"，设备列表里多一行自己，后面所有关系判定都跟着乱。
async fn manual_peer(
    ip: &str,
    port: u16,
    own_id: &str,
) -> Result<(u16, serde_json::Value), String> {
    manual_peer_from(ip, port, crate::config::default_port(), own_id).await
}

/// [`manual_peer`] 的实体：扫描起点单独给（测试要在一个自己的端口段上跑，不然会撞上开发者
/// 正在跑的那份实例 —— 那台设备也答 `/pair/info`）。
async fn manual_peer_from(
    ip: &str,
    port: u16,
    base: u16,
    own_id: &str,
) -> Result<(u16, serde_json::Value), String> {
    let ports = manual_scan_ports(port, base);
    let client = net::client_builder()
        .timeout(std::time::Duration::from_millis(1500))
        .build()
        .map_err(|e| format!("HTTP 客户端建不起来: {e}"))?;
    let answers =
        futures_util::future::join_all(ports.iter().map(|p| probe_pair_info(&client, ip, *p)))
            .await;
    let mut self_only = false;
    for (p, answer) in ports.iter().zip(answers) {
        let Some(info) = answer else { continue };
        if info["id"].as_str() == Some(own_id) {
            self_only = true;
            continue;
        }
        return Ok((*p, info));
    }
    if self_only {
        return Err(format!("{ip} 上是本机自己：手动添加填的是本机自己的地址"));
    }
    Err(match ports.as_slice() {
        [only] => format!("无法连接 {ip}:{only}（对方没启动 / 端口不对 / 被防火墙挡住）"),
        _ => format!(
            "无法连接 {ip}（已试 {}~{} 这 {} 个端口：对方没启动 / 端口不对 / 被防火墙挡住）",
            ports[0],
            ports[ports.len() - 1],
            ports.len()
        ),
    })
}

/// 手动添加要探的端口表：`port != 0` 就是那一个，`0` 就是 `base` 起 `MANUAL_PORT_SCAN` 个
/// （升序，答话时取最小的那个）。
fn manual_scan_ports(port: u16, base: u16) -> Vec<u16> {
    if port != 0 {
        return vec![port];
    }
    (0..MANUAL_PORT_SCAN)
        .map(|i| base.saturating_add(i))
        .collect()
}

/// 问一次 `ip:port` 的 `/pair/info`：**HTTP 200 + 合法 JSON** 才算"有人答话"。
///
/// 中间那道 `error_for_status` 不能省：一段里开着别的 HTTP 服务时，它可能回 404/500/一坨
/// 别的东西 —— 那都不算"这里有一台 OrbDrop"。
async fn probe_pair_info(
    client: &reqwest::Client,
    ip: &str,
    port: u16,
) -> Option<serde_json::Value> {
    let url = format!("{}/pair/info", net::peer_base(ip, port));
    let resp = client
        .get(&url)
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?;
    // 这一段里可能开着任何服务（不一定是 OrbDrop）：回话体积按 `/pair/info` 的上限截断。
    net::read_json_capped(resp, net::PAIR_INFO_BODY_MAX).await.ok()
}

/// 解除配对（F-14）：**先清本机**（这是本机动作，对端在不在网上都不该挡在这里），
/// 再尽力通知对端 —— 那条通知放到后台跑，调用方不等它。
///
/// 走 HTTP 而不是 WS 事件：解除的那一刻链路可能已经断了，而且 WS 事件是**排队**
/// 发送的，紧接着的 `drop_peer` 会把还没写出去的它一起丢掉 —— 对端就一直停在
/// "已配对"（用户实际遇到的）。HTTP 不依赖长连接，谁拨的号也不影响。
///
/// **通知不挡在本机动作前面**：对端离线时那次 POST 要等到超时（3s）才回来，挡在前面
/// 就是"点了解除配对，界面／凭据要愣好几秒才认"（离线设备必现）。token 在删除前读出来
/// 就够了 —— 值就是两端共有的那一份，本机删掉自己那份不影响这次发送。
///
/// 本机只清 token 与配对标记、**保留设备行**：对方还在网络上看得见，就该继续
/// 以"未绑定"出现在列表里（离线时前端自然不显示）。
pub async fn unpair_peer(state: &Arc<AppState>, peer_id: &str) -> Result<(), String> {
    let peer = state
        .get_peer(peer_id)
        .ok_or_else(|| "设备不存在".to_string())?;

    // 通知对端要用的三样东西（token 必须在本机删除之前读出来）。
    // body 里的 peerId 是**本机自己的 id**：对端要解除的是"调用方这台设备"
    // （与 WS 事件 `Unpair { peer_id: 本机 id }` 的语义一致）。远端调用时身份
    // 由 token 反解、这个字段只是冗余；同机回环调用没有 token 可解，就靠它。
    // 指纹要在删除凭据**之前**读出来：删完就只剩"没有关系"了，而这条通知要带着
    // 旧 token 走，必须按旧指纹钉住（未见过的通道不发 token）。
    let old_fingerprint = credential::get_peer_fingerprint(peer_id).ok().flatten();
    let notice = if peer.ip.is_empty() || peer.port == 0 {
        None
    } else {
        credential::get_peer_token(peer_id)
            .ok()
            .flatten()
            .map(|token| {
                let url = format!("{}/unpair", net::peer_base(peer.dial().0, peer.dial().1));
                let own_id = state.config.lock().device_id.clone();
                let pin = match old_fingerprint.as_deref() {
                    Some(fp) if !fp.is_empty() => net::DialPin::Fingerprint(fp.to_string()),
                    _ if peer.paired => net::DialPin::Deny,
                    _ => net::DialPin::Tofu,
                };
                (url, token, own_id, peer.dial().0.to_string(), pin)
            })
    };
    credential::remove_peer(peer_id).map_err(|e| e.to_string())?;
    state.ws.drop_peer(peer_id);
    state.unpair(peer_id);
    // 关系没了，指定设备授权里的这一条也该摘掉：它已不可能通过鉴权，留着只会在下次配对时
    // 悄悄恢复旧权限。
    {
        let mut config = state.config.lock();
        let mut changed = false;
        for share in &mut config.shares {
            if let Some(grants) = &mut share.peer_access {
                let before = grants.len();
                grants.retain(|grant| grant.peer_id != peer_id);
                if grants.len() != before {
                    changed = true;
                }
            }
        }
        if changed {
            if let Err(error) = config::save_config_at(&state.config_path, &config) {
                warn!(%peer_id, %error, "解除配对后清理共享授权落盘失败");
            }
        }
        drop(config);
        if changed {
            notify_shares_changed(state);
        }
    }

    // 关系没了，BC 里那条指向它的 WebDAV profile 也就没用了（token 已作废）：按当前
    // 在册设备刷新一遍 —— prune 只删我们自己写下且已失效的条目（见 `bc::prune_webdav_profiles`）。
    #[cfg(desktop)]
    bc::provision_profiles(state);
    // 指纹也一起忘掉：这一段关系结束了，地址再被别人拿到时不该还拿着旧指纹去比对
    // （那条地址现在是"没见过的对端"，走 TOFU 重新认）。
    if let Ok(ip) = peer.ip.parse() {
        match old_fingerprint.as_deref() {
            Some(fp) if !fp.is_empty() => net::trust().unpin_fingerprint(ip, fp),
            _ => net::trust().unpin(ip),
        }
    }
    state::refresh_trust(state);

    // 本机这一侧已经解除完毕（上面全是本地动作），通知对端是**尽力而为**的后话：
    // 谁也不能保证它此刻在网上，最坏要等满 3s 超时 —— 所以在这里甩出去，不让它
    // 拖住用户看到的"已解除"。
    if let Some((url, token, own_id, host, pin)) = notice {
        crate::task::spawn(
            "unpair notice",
            notify_unpair(peer_id.to_string(), url, token, own_id, host, pin),
        );
    }
    Ok(())
}

/// 告诉对端"这段关系到此为止"（`POST /unpair`）：成功与否只落一条日志。
///
/// 与 `unpair_peer` 分开放，是因为调用方**不**等它（见那里的注释）。发不出去不等于
/// 白做：对端下次拿旧 token 来拨号/请求时会吃 401，界面上就是「需重新配对」。
async fn notify_unpair(
    peer_id: String,
    url: String,
    token: String,
    own_id: String,
    host: String,
    pin: net::DialPin,
) {
    let client = net::dial_client_timeout(&host, &pin, std::time::Duration::from_secs(3));
    match client
        .post(&url)
        .bearer_auth(&token)
        .json(&serde_json::json!({ "peerId": own_id }))
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => info!(%peer_id, "peer notified of unpair"),
        Ok(resp) => warn!(%peer_id, status = %resp.status(), "peer did not accept unpair"),
        Err(e) => warn!(%peer_id, "peer unreachable for unpair: {e}"),
    }
}

#[tauri::command]
async fn remove_peer(peer_id: String, state: State<'_, Arc<AppState>>) -> Result<(), String> {
    if state.localsend.remove(&peer_id) {
        state.emit_devices_changed();
        return Ok(());
    }
    unpair_peer(state.inner(), &peer_id).await
}

/// 忘掉一台**未配对**设备：只清本机记录（设备行 / 地址 / 备注 / 观察指纹），不通知对端。
///
/// 已配对的设备必须先「解除配对」—— 只清本机记录会让对端还认着本机，而本机这里
/// 已经没有它（最糟的半清状态）。返回的错误文案直接展示给用户。
#[tauri::command]
fn forget_peer(peer_id: String, state: State<'_, Arc<AppState>>) -> Result<(), String> {
    if state.localsend.remove(&peer_id) {
        state.emit_devices_changed();
        return Ok(());
    }
    if state.forget_peer(&peer_id) {
        Ok(())
    } else {
        Err("这台设备仍在配对关系中：请先「解除配对」".into())
    }
}

/// 一键清空本机**全部**配对凭据（F-15）：用户不必（也不该）去翻文件或系统凭据管理器。
///
/// 三处一起清，少一处就等于没清干净：
/// 1. 凭据文件（`%LOCALAPPDATA%\OrbDrop\credentials.dat`）—— 全部设备的 token 与对端
///    证书指纹都在里面，删它就全清（`credential::wipe`）；
/// 2. 地址簿里的配对标记与地址行 —— 设备行留着（还在网上看得见就继续以"未绑定"列出，
///    见 F-14），只是关系回到未配对；
/// 3. 本机写进 Beyond Compare 的 WebDAV profile —— 那是 token 的**第二份拷贝**，
///    清凭据不清它，BC 里就还躺着一份能连上对端的密码。token 没了，`provision_profiles`
///    会把我们自己写下的条目全部剪掉（只删用户名是 `OrbDrop` 的那些）。
///
/// 只清本机：不逐个通知对端（那要 N 次 HTTP，对端离线时"清空"会被网络卡住）。
/// 对端的反应与"本机凭据被外部清掉"完全一样：它下次请求 401 → 「需重新配对」。
pub fn wipe_all_credentials(state: &Arc<AppState>) -> Result<usize, String> {
    let ids: Vec<String> = state.peers.lock().iter().map(|p| p.id.clone()).collect();

    // 先清凭据：失败就原样退出，别把地址簿清了却留下还能用的 token
    // （用户点了"清空"却发现对端还认我们 —— 那是最糟的半清状态）。
    credential::wipe().map_err(|e| e.to_string())?;
    for id in &ids {
        state.ws.drop_peer(id);
        state.unpair(id);
    }
    // 观察指纹也是"认识过谁"的一部分：全清之后不该还留着旧身份的锚。
    state.clear_observed_fingerprints();
    #[cfg(desktop)]
    bc::provision_profiles(state);
    // macOS 的左侧比较位里有可能是 `profile:<ip:port>?…`（对端共享项）：profile 已被剪掉，
    // 槽也一起清，免得下一次右键比较还指着一个空位置。
    #[cfg(target_os = "macos")]
    bc::clear_slot();
    // 凭据全清了，钉住的指纹也就没有归属了：Trust 表跟着清空，地址上的对端从此按
    // "没见过的身份"重新认（那正是"清空后重新配对"该有的样子）。
    state::refresh_trust(state);
    info!(peers = ids.len(), "wiped all pairing credentials");
    Ok(ids.len())
}

#[tauri::command]
async fn wipe_credentials(state: State<'_, Arc<AppState>>) -> Result<usize, String> {
    wipe_all_credentials(state.inner())
}

// ---------------------------------------------------------------------------
// Pairing commands (F-12)
// ---------------------------------------------------------------------------

/// Initiate pairing with a peer (F-12): issue a 6-digit code *on this machine*
/// and return it for display. The other side reads it off our screen and enters
/// it there; its `POST /pair` lands here, where the code is verified and the
/// token exchanged. Codes live 2 minutes and are single-use.
#[tauri::command]
fn pair_start(peer_id: String, state: State<'_, Arc<AppState>>) -> Result<String, String> {
    ensure_online(&state)?;
    if state.get_peer(&peer_id).is_none() {
        return Err("设备不存在".to_string());
    }
    Ok(state.pair.create_code())
}

/// Confirm pairing with a code shown on the peer's screen.
///
/// 6 位码只作为 **SPAKE2 口令**参与交换，不上网、不能离线枚举；两端确认值一致才落库。
/// 失败时对端不会拿到 token，本机也不会钉任何指纹。
#[tauri::command]
async fn pair_confirm(
    peer_id: String,
    code: String,
    state: State<'_, Arc<AppState>>,
) -> Result<String, String> {
    ensure_online(&state)?;
    let code = code.trim().to_string();
    if code.len() != 6 || !code.chars().all(|c| c.is_ascii_digit()) {
        return Err("请输入 6 位数字配对码".to_string());
    }
    let peer = state
        .get_peer(&peer_id)
        .ok_or_else(|| "设备不存在".to_string())?;
    let own_id = state.config.lock().device_id.clone();
    let own_name = state.config.lock().device_name.clone();

    // 配对成功之前**不动**旧指纹/旧凭据：失败（输错码、网络断、PAKE 不通过）不能把
    // 一段好好的关系弄成"已配对但没有指纹"的 Deny 状态。下面这次探测与 PAKE 用的是
    // 专用信任表（`Trust::new()`），旧 pin 本来也挡不住它们；成功时
    // `commit_pairing_with_fingerprint` 会写回权威指纹并 `refresh_trust`。
    let (host, port) = peer.dial();
    let base = net::peer_base(host, port);

    // 专用 client + 专用信任表：第一次请求（`/pair/info`）必然是新握手，`observed_at`
    // 只记录这条 client 看到的证书。**不要**用全局 `net::client()` / 全局 `Trust`：
    // 池里的旧连接不会再握手，`observed` 也可能被并发的探活/别的配对覆盖。
    let probe_trust = Arc::new(net::Trust::new());
    let client = net::client_builder_with_trust(probe_trust.clone())
        .build()
        .map_err(|e| format!("创建连接失败: {e}"))?;
    let probe = client
        .get(format!("{base}/pair/info"))
        .timeout(std::time::Duration::from_secs(5))
        .send()
        .await
        .map_err(|e| format!("联系不上「{}」：{e}", peer.name))?;
    if !probe.status().is_success() {
        return Err(format!("「{}」此刻不在线", peer.name));
    }
    let peer_fp = probe_trust
        .observed_at(host)
        .filter(|fp| !fp.is_empty())
        .ok_or_else(|| "没有取得对端证书指纹（这条连接不是 TLS？）".to_string())?;
    let own_fp = net::local_fingerprint()?;
    let session = uuid::Uuid::new_v4().to_string();

    // Our own HTTP port: the peer we post to may be the side that dials the WS
    // link (smaller device id) and it has no other way to learn our address.
    let own_port = bound_port(&state);
    let payload = crate::pake::run_client(
        &client, &base, &session, &own_id, &own_name, own_port, &peer_id, &code, &own_fp, &peer_fp,
    )
    .await?;

    // Store token under the peer's actual id + mark paired （与邀请那条路共用同一段落库：
    // 凭据、地址簿、BC profile 预写、界面事件）。
    let peer_name = payload.peer_name.clone();
    pair::commit_pairing_with_fingerprint(
        state.inner(),
        pair::PairedPeer {
            id: payload.peer_id,
            name: payload.peer_name,
            ip: peer.ip.clone(),
            port: peer.port,
            // 这条连接实际看到的证书，不是回执里那句自报。
            fingerprint: peer_fp.clone(),
        },
        &payload.token,
        None,
        // PAKE 的 AAD 已经把它绑进确认值；直接钉，不再让全局 observed 覆盖。
        &peer_fp,
    )?;

    // 配对只确立"已配对"关系：长连接等用户自己点「连接」再建（不再自动拨号）。
    Ok(peer_name)
}

// ---------------------------------------------------------------------------
// Pairing invite commands (F-12 免配对码那条路)
// ---------------------------------------------------------------------------

/// 发起配对邀请：对端在它自己的通知里点「接收」即可完成配对，不需要任何人输入配对码。
/// 返回邀请 id；对方接受与否走 `pair://completed` / `pair://invite_failed` 事件回来。
#[tauri::command]
async fn pair_invite(
    peer_id: String,
    state: State<'_, Arc<AppState>>,
) -> Result<pair::PairInviteStart, String> {
    ensure_online(&state)?;
    pair::invite_peer(state.inner().clone(), &peer_id).await
}

/// 撤回一条还没被处理的配对邀请（用户点了「取消」）：对端界面上那条通知跟着撤掉。
#[tauri::command]
async fn cancel_pair_invite(
    invite_id: String,
    state: State<'_, Arc<AppState>>,
) -> Result<(), String> {
    pair::withdraw_invite_remote(state.inner().clone(), &invite_id).await
}

/// 接收方：在通知里点「接收」——交换 token、两边都变「已配对」。返回对方设备名。
///
/// **同步命令是安全的**：它只做内存/文件写（凭据、地址簿、BC profile），不起后台任务。
#[tauri::command]
fn accept_pair_invite(
    invite_id: String,
    state: State<'_, Arc<AppState>>,
) -> Result<String, String> {
    pair::accept_invite(state.inner(), &invite_id)
}

/// 接收方：在通知里点「拒绝」。
#[tauri::command]
fn reject_pair_invite(invite_id: String, state: State<'_, Arc<AppState>>) {
    pair::reject_invite(state.inner(), &invite_id);
}

// ---------------------------------------------------------------------------
// Push commands (F-50 ~ F-54)
// ---------------------------------------------------------------------------

/// 推送本机文件/目录（用户在文件选择框里挑的，可多选）给**一台或多台**设备（F-50）。
///
/// 目标可以是任何在线设备：长连接、已配对未连、未绑定都能推（未绑定走 HTTP 邀请）。
/// 一次选择只开一次文件选择框；多选的文件合并成**每台一条**推送：对端只弹一张卡、
/// 只同意一次、一条进度。
///
/// 一次操作 = 一批：清单只建一次，每台各有一条独立的邀请（接收侧与单台推送完全一致）；
/// 不在网上的那几台**就地失败、不排队**（F-53），但一台都派不出去时整体报错
/// （界面弹一条提示，不建卡片 —— 与原来单台那条路一模一样）。
///
/// 返回整批快照；界面的卡片由 `push://batch` 事件推进（同一个 `batchId`，按它合并）。
///
/// `at` = 这批文件在**会话时间线**上的位置（发送方的墙上时间，epoch 毫秒）。只有"输入框里
/// 文字与图片交错着一次发出去"那条路会点名给它：一条消息里图片夹在前后两段文字中间，两端
/// 都要按这个顺序排（见 `stores/chat.svelte.ts` 的 `sendComposer`）。**没人点名时（普通推送）
/// 由后端当场取现在** —— 与文本消息同一个口径。
///
/// `names` = 与 `paths` **逐位对齐**的覆盖名（F-119，空串 = 这一项不改名），可以整个省掉。
/// 它只换"对端落盘用的那个名字"，本机读字节仍走 `paths` 那一条 —— 安卓「＋」里的「应用」
/// 就是靠它把 `/data/app/…/base.apk` 发成 `应用名_versionName(versionCode)_包名.apk`
/// （见 `transfer::manifest_for_named_paths`）。
///
/// `staticOnly`（可选，默认 false）= 关闭「发送实况照片」时发送**非图片原路径普通文件**的
/// 静态独占模式：后端在构建清单后与每次实际打开读取前都按文件头嗅探重新确认源文件仍明确为
/// `not_image`（非空且无图片魔数）；任何图片候选（live/still/unknown）或无法确认都会拒绝
/// 发送并返回错误。该标志随任务落盘，重启恢复/离线重投前再次校验。普通文件/开启实况/
/// LocalSend 不传或传 false。
#[tauri::command]
async fn push_paths(
    paths: Vec<String>,
    peer_ids: Vec<String>,
    names: Option<Vec<String>>,
    at: Option<u64>,
    live: Option<bool>,
    static_only: Option<bool>,
    group_id: Option<String>,
    quote: Option<chat::ChatQuote>,
    state: State<'_, Arc<AppState>>,
) -> Result<transfer::push_job::BatchView, String> {
    ensure_online(&state)?;
    transfer::push_paths_ext(
        state.inner().clone(),
        paths,
        peer_ids,
        names,
        at,
        live.unwrap_or(false),
        static_only.unwrap_or(false),
        group_id.unwrap_or_default(),
        quote,
    )
    .await
}

/// 把本机文件/目录**上传到对端的一个共享项目录**。
///
/// 与 `push_paths` 共用清单/批次/续传/取消，区别只有一个：接收方把文件落到
/// `<共享项>/<path>/<清单路径>`，而不是下载目录。目标设备必须已配对（上传面只认已配对设备），
/// 共享项必须仍开着广播；两端都必须是支持 `/push/upload/invite` 的版本，否则发送方会拿到
/// 一条"对端版本过旧"的原话。
///
/// `path` 是共享项内相对目录（`""` = 根），由后端先做一次词法校验（逐段、不许 `..`），
/// 真正的落地边界在接收方那一侧再核（它只认自己配置里的共享项）。
#[tauri::command]
async fn upload_to_share(
    peer_id: String,
    share_id: String,
    path: String,
    share_name: Option<String>,
    paths: Vec<String>,
    names: Option<Vec<String>>,
    state: State<'_, Arc<AppState>>,
) -> Result<transfer::push_job::BatchView, String> {
    ensure_online(&state)?;
    let dest = transfer::UploadDest {
        share_id,
        path,
        share_name: share_name.unwrap_or_default(),
        silent: false,
        base_rev: None,
        expect_path: None,
    };
    transfer::upload_to_share(state.inner().clone(), peer_id, dest, paths, names).await
}

/// 把剪贴板里的图片字节落成一个**暂存文件**，返回它的绝对路径（见 `paste`）。
///
/// 字节走 **base64 字符串**而不是 `Vec<u8>`：`invoke` 的载荷是 JSON，`Vec<u8>` 得摊成一串
/// 数字（一张 5 MB 的截图就是 20 MB 的 JSON 文本），base64 只多三分之一且是一个字符串。
///
/// 会话里发图片走的是推送，而推送只认本机真实路径 —— 这一步就是那中间的一跳。暂存落在系统
/// 临时目录（不是自家数据目录：那棵子树会被 `push_paths` 当成本机凭据拒掉）。
#[tauri::command]
fn save_pasted_image(data: String, ext: String) -> Result<String, String> {
    paste::save_base64(&data, &ext)
}

/// 一张落盘的图片 → `data:` URL：会话里画缩略图、点开看大图都用它。
#[tauri::command]
fn read_image_data_url(path: String) -> Result<String, String> {
    paste::preview_data_url(&path)
}

/// 批量四态探测本机文件（Live / 普通静态图 / 明确不是图片 / 无法确认），返回与 `paths`
/// 逐位对齐的结果。
///
/// 契约（`crate::live::LiveProbe`，JSON 字段 camelCase）：
/// - `{"state":"live","kind":"motionV1"|"motionV2"|"mpf"|"appendedMp4"}`；
/// - `{"state":"still"}`：结构完整的普通静态图片；
/// - `{"state":"not_image"}`：内容没有图片魔数（PDF/ZIP/DOCX/文本/普通二进制等），可直接按普通
///   文件发送，不阻断正常文档传输；
/// - `{"state":"unknown","reason":"<code>"}`：读不到/非文件/超限/空文件/截断或损坏/
///   JPEG 完整但尾部带无法识别的追加数据等。
///
/// 判定只按实际内容，不依赖文件名扩展名。单个文件失败不会让整条命令失败（该项为 `unknown`）；
/// 任务本身启动失败（IPC reject）时由前端同样按无法确认处理。明确非图片只读有限文件头
/// （不读完整、不占解析并发闸）；图片候选/封装才在阻塞池 + 解析并发闸内按上限读完整。
#[tauri::command]
async fn live_probe(paths: Vec<String>) -> Result<Vec<crate::live::LiveProbe>, String> {
    crate::live::probe_paths(paths).await
}

/// vivo 双文件实况（JPEG + 同目录同 stem `.mp4`，两边尾部 livephoto ID 配对）→ 合成标准
/// 单文件 JPEG+MP4 暂存副本，返回 `{ path, size }`（camelCase）。
///
/// 只有确认是 vivo 配对、MP4 严格校验通过且两边 ID 一致时才返回 `Some`；普通图片/单文件
/// 实况/缺兄弟 MP4/ID 不一致/损坏/任何失败一律 `None`，不 reject、不打断插入。原 JPG 的
/// `live_probe` 语义不变（仍为 `unknown("unconfirmed_trailer")`）。落点在 `paste::paste_dir()`，
/// 与 `live_prepare_static` 共用 7 天龄限清理与离线队列/聊天记录引用保护。
#[tauri::command]
async fn live_materialize_paired(path: String) -> Option<crate::live::LivePaired> {
    crate::live::run_parse(move || crate::live::materialize_vivo_pair(Path::new(&path)))
        .await
        .ok()
        .flatten()
}

/// 需要发给对端的静态图结果：`extracted = true` 时 `path` 是新落盘的静态 JPEG。
///
/// 提取失败（不是实况 / 解析失败 / 元数据无法安全移除 / 落盘失败）一律返回 `Err` 中文错误，
/// **绝不把原路径回传** —— 原文件含追加视频，当成静态图发出去会把整份 Live 容器发给对端。
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveStaticResult {
    pub path: String,
    pub size: u64,
    pub extracted: bool,
}

fn live_static_result(
    path: &str,
    save: impl FnOnce(&[u8]) -> Result<String, String>,
) -> Result<LiveStaticResult, String> {
    let src = Path::new(path);
    let bytes = crate::live::extract_static_path(src)?;
    let out = save(&bytes).map_err(|e| format!("静态主图落盘失败：{e}"))?;
    Ok(LiveStaticResult {
        path: out,
        size: bytes.len() as u64,
        extracted: true,
    })
}

/// 取一张实况照片的静态主图（去掉追加视频与动态元数据段、保留 EXIF 与原始 JPEG 质量）。
/// 失败返回 `Err`（不回退原文件路径）；走阻塞池 + 并发闸。
#[tauri::command]
async fn live_extract_static(path: String) -> Result<LiveStaticResult, String> {
    crate::live::run_parse(move || live_static_result(&path, |bytes| paste::save(bytes, "jpg")))
        .await?
}

/// `live_prepare_static` 的原子结果：`path` 是新落盘的独立发送文件，`sourceLive` 表示源文件
/// 按 Live 严格提取了静态主图（`false` = 源本来已是静态图，字节原样拷贝）。
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LivePreparedStatic {
    pub path: String,
    pub size: u64,
    pub source_live: bool,
}

/// 一次读盘并锁定「将真正发送的字节」：
/// - 源是 Live → 严格静态主图提取（扩展 XMP 等无法安全处理 → Err）；
/// - 源是普通静态图 → 本次读到的同一份字节写入独立暂存文件（不转码）；
/// - `unknown` / `not_image` / 读取失败 / 写盘失败 → Err，绝不返回原路径或未经确认的字节。
fn live_prepare_static_result(
    path: &str,
    save: impl FnOnce(&[u8], &str) -> Result<String, String>,
) -> Result<LivePreparedStatic, String> {
    let prepared = crate::live::prepare_static_path(Path::new(path))?;
    let out = save(&prepared.bytes, prepared.ext)
        .map_err(|e| format!("静态发送文件落盘失败：{e}"))?;
    if out.is_empty() || out == path {
        return Err("静态发送文件落盘失败：产出路径非法".into());
    }
    Ok(LivePreparedStatic {
        path: out,
        size: prepared.bytes.len() as u64,
        source_live: prepared.source_live,
    })
}

/// 关闭「发送实况照片」时原子化准备静态发送文件（`live_prepare_static`）：一次读取并解析
/// 源文件（不看扩展名/草稿缓存），把将发送的静态字节写入独立暂存文件并返回
/// `{ path, size, sourceLive }`。暂存目录与 `live_extract_static` 相同，离线队列引用受启动
/// 清理保护（未完成队列路径不会按龄回收）；源文件上限 64 MiB；走阻塞池 + 并发闸。
#[tauri::command]
async fn live_prepare_static(path: String) -> Result<LivePreparedStatic, String> {
    crate::live::run_parse(move || live_prepare_static_result(&path, paste::save_staged)).await?
}

/// 一张实况照片追加的 MP4 → `data:video/mp4;base64,...`（只取真实 MP4 段，不含厂商尾部）。
///
/// 只对明确识别的 Live 容器生效；视频段超上限 / 不是实况 / 解析失败返回清晰错误。
/// 结果按 path + mtime + size 做小容量缓存（条数 + 总字节双预算），重播不重复读盘与 base64。
#[tauri::command]
async fn live_video_data_url(path: String) -> Result<String, String> {
    crate::live::run_parse(move || crate::live::video_data_url(Path::new(&path))).await?
}

/// 一张实况照片的静态主图 → `data:image/jpeg;base64,...`。
///
/// 复用 `live_extract_static` 的提取规则（保留 EXIF、去掉追加 MP4 与动态 XMP/MPF）；
/// 整份实况文件可以超过 12 MB 预览上限，只有提取后的主图受单独上限约束。
#[tauri::command]
async fn live_still_data_url(path: String) -> Result<String, String> {
    crate::live::run_parse(move || crate::live::still_data_url(Path::new(&path))).await?
}

/// 图片缩略图（列表气泡 / 输入框芯片用）→ `{ url, live }`。
///
/// Live 照片只提取静态主图并缩小为小图，不再把整份含视频的文件 base64 进 IPC；普通
/// JPEG/PNG 也生成小图，避免列表反复解码大图。`live` 字段供旧版图片消息自动识别实况。
#[tauri::command]
async fn image_thumb_data_url(path: String) -> Result<crate::live::ImageThumb, String> {
    crate::live::run_thumb(move || crate::live::thumb_data_url(Path::new(&path))).await?
}

/// 看大图用的显示尺寸预览（JPEG/PNG/Live 静态主图按需缩到最长边 1024）→ data URL。
///
/// 与 `read_image_data_url` 的原图字节不同：打开大图不再把整份原图/静态主图塞进 WebView。
#[tauri::command]
async fn image_preview_data_url(path: String) -> Result<String, String> {
    crate::live::run_thumb(move || crate::live::preview_data_url(Path::new(&path))).await?
}

/// 发送方取消一整批推送：逐台走 `cancel_push`（两个阶段为什么都要通知对端，见那里）。
#[tauri::command]
async fn cancel_push_batch(
    batch_id: String,
    state: State<'_, Arc<AppState>>,
) -> Result<(), String> {
    transfer::cancel_push_batch(&state, &batch_id)
}

/// 接收方点「同意接收」：起下载任务。
///
/// **必须是 async 命令**：下载任务要在运行时上跑。写成同步命令的话它跑在主线程上 —— 那里
/// 没有 reactor，任务会被丢掉（用户侧："点了同意，两边都停在 0%"）。`task::spawn` 现在有
/// 兜底（退到 Tauri 的全局运行时），但异步命令才是这里最自然的上下文。
///
/// `root` = 这次接收的落盘根目录：界面在「每次选择位置」（`DownloadMode::AskEachTime`）下问过
/// 用户就带上，否则 `None`（用设置里的下载目录）。已配对且长连接在线（或开着「自动接收」）
/// 那条路不问、也就恒为 `None`。
#[tauri::command]
async fn accept_push(
    invite_id: String,
    root: Option<String>,
    state: State<'_, Arc<AppState>>,
) -> Result<(), String> {
    let root = root.map(PathBuf::from);
    if state.localsend.sessions.has_pending(&invite_id) {
        return state
            .localsend
            .sessions
            .accept_pending(state.inner(), &invite_id, root);
    }
    // 上传到共享项不再走这条命令：`/push/upload/invite` 在接收侧自动收下（同名覆盖）。
    transfer::accept_invite(state.inner().clone(), &invite_id, root, None)
}

#[tauri::command]
fn reject_push(invite_id: String, state: State<'_, Arc<AppState>>) -> Result<(), String> {
    if state.localsend.sessions.reject_pending(&invite_id) {
        return Ok(());
    }
    transfer::reject_invite(&state, &invite_id);
    Ok(())
}

/// 发送方取消：要顺带把撤销告诉对端（没有长连接时是 `POST /push/report`）—— 同样需要运行时。
#[tauri::command]
async fn cancel_push(invite_id: String, state: State<'_, Arc<AppState>>) -> Result<(), String> {
    transfer::cancel_push(&state, &invite_id)
}

/// 接收方取消：要回执发送方（同样可能走 `POST /push/report`）—— 同样需要运行时。
#[tauri::command]
async fn cancel_receive(invite_id: String, state: State<'_, Arc<AppState>>) -> Result<(), String> {
    if state.localsend.sessions.cancel_by_invite(&invite_id) {
        crate::ws::emit_ui(
            &state,
            ws::events::ui::PUSH_DONE,
            &serde_json::json!({
                "inviteId": invite_id,
                "status": "cancelled",
                "transport": "localsend",
            }),
        );
        return Ok(());
    }
    if state.localsend.sessions.reject_pending(&invite_id) {
        return Ok(());
    }
    transfer::cancel_receive(&state, &invite_id);
    Ok(())
}

/// 暂停 / 继续一次**会话里正在接收**的推送（界面点那条文件气泡右侧的圆环）。
///
/// 与 `set_browse_download_paused` 同一个闸门、同一套语义：`true` = 找到了正在跑的那条接收
/// 并改了闸门；`false` = 它已经收尾（完成 / 失败 / 取消），界面据此把那圈退回。暂停只让接收
/// 循环在下一块之前停住，**不删 `.orbdrop-part`、不重置已落盘的内容**；继续就是同一条任务
/// 接着拉。闸门只活在内存里（`AppState::receive_downloads`），进程重启后接收按续传记录自己跑。
#[tauri::command]
fn set_push_receive_paused(
    invite_id: String,
    paused: bool,
    state: State<'_, Arc<AppState>>,
) -> Result<bool, String> {
    let control = state.receive_downloads.lock().get(&invite_id).cloned();
    match control {
        Some(control) => {
            control.set_paused(paused);
            Ok(true)
        }
        None => Ok(false),
    }
}

// ---------------------------------------------------------------------------
// 会话（聊天）
// ---------------------------------------------------------------------------

/// 会话的整份状态（**一对一 + 群**）。面板打开时拉一次，之后由 `chat://changed` 推进
/// （载荷是同一个形状）。
#[tauri::command]
fn chat_snapshot(state: State<'_, Arc<AppState>>) -> group::Snapshot {
    group::snapshot(&state)
}

/// `chat_send` 的返回：这条消息的 id + 它挂在哪份群发名单上 + 整份状态。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatSendView {
    pub id: String,
    /// `None` = 一对一发的；否则是那份群发名单的 id。
    pub batch_id: Option<String>,
    pub snapshot: group::Snapshot,
}

/// 发一条文本消息给一台或多台设备；返回整份会话快照 + 这条消息的 id。
///
/// 一台设备存一份副本（**同一个消息 id**，各带各的送达状态）：群发给 B、C 之后，「与 B」
/// 「与 C」两条会话各自带着这条消息（1:1 是"与这台设备的完整往来"），"群发 · 名字"那条则是
/// "我发给这几台的记录"（按副本上的 `batchId` 筛）。
/// **对端永远只收到一条普通消息**（它不知道也不需要在某个"群"里），回复各自回到与发送方的 1:1。
///
/// `batch_id` = 从哪个群发里发的（空 = 一次新的群发：按成员集合复用已有名单，没有就新建）。
/// 落账与逐台投递都在 `chat::send_text`（集成测试与这里共用同一条路）。
///
/// `at` = 这条消息在会话时间线上的位置（发送方的墙上时间，epoch 毫秒）。只有"输入框里文字与
/// 图片交错着一次发出去"那条路会点名给它（见 `stores/chat.svelte.ts` 的 `sendComposer`）：
/// 那时前后两段文字的先后是被图片隔开的，得由界面统一编号；不点名就当场取现在。
#[tauri::command]
fn chat_send(
    peer_ids: Vec<String>,
    text: String,
    batch_id: Option<String>,
    at: Option<u64>,
    quote: Option<chat::ChatQuote>,
    state: State<'_, Arc<AppState>>,
) -> Result<ChatSendView, String> {
    ensure_online(&state)?;
    let text = text.trim().to_string();
    if text.is_empty() {
        return Err("消息为空".to_string());
    }
    if text.len() > group::MAX_TEXT_BYTES {
        return Err(format!(
            "消息过长（上限 {} KB）",
            group::MAX_TEXT_BYTES / 1024
        ));
    }
    // 去重 + 只认本机设备表里有的 id（设备刚被移除时界面可能还捏着它）；拉黑的设备跳过。
    let mut targets: Vec<String> = Vec::new();
    let mut blocked_any = false;
    for id in peer_ids {
        if state.is_blocked(&id) {
            blocked_any = true;
            continue;
        }
        if state.get_peer(&id).is_none() || targets.contains(&id) {
            continue;
        }
        targets.push(id);
    }
    if targets.is_empty() {
        return Err(if blocked_any {
            "对方已被拉黑，无法发送消息".to_string()
        } else {
            "收件人不存在".to_string()
        });
    }
    let result = chat::send_text_quoted(
        &state,
        &targets,
        &text,
        batch_id.as_deref(),
        at,
        quote,
    );
    group::emit(&state);
    Ok(ChatSendView {
        id: result.id,
        batch_id: result.batch_id,
        snapshot: group::snapshot(&state),
    })
}

/// 发一张**图片消息**给一台或多台设备（输入框里粘一张图就是走这一条）。
///
/// 与 `chat_send`（文字）同一个口径：每台各存一份副本、逐台记送达状态、够不着的排队等它上线，
/// 区别只在内容换成那张图 —— **图片是消息内容，不是推送文件**：对端直接就能看，没有
/// "接收 / 同意"那一步，也不进"传输中"那本账。
///
/// `path` 是本机那份**暂存**图片（粘贴那一刻就落下的，见 `paste`）；这一条命令把字节读进来，
/// 落成会话内容（`blobs`）再发出去。`name` 是显示名（只用来取扩展名），`size` 由后端按读到的
/// 字节算。超过上限（`blobs::MAX_IMAGE_BYTES`）当场拒绝，**不改走推送** —— 那会弹出
/// "对方要不要接收"，正是这个需求要去掉的东西。
///
/// `at` 同 `chat_send`：输入区"图文混排"一次发三条时由界面统一编号。
#[tauri::command]
fn chat_send_image(
    peer_ids: Vec<String>,
    path: String,
    name: String,
    at: Option<u64>,
    batch_id: Option<String>,
    quote: Option<chat::ChatQuote>,
    state: State<'_, Arc<AppState>>,
) -> Result<ChatSendView, String> {
    ensure_online(&state)?;
    let bytes = std::fs::read(&path).map_err(|e| format!("读不到那张图（{path}）：{e}"))?;
    // 去重 + 只认本机设备表里有的 id（与 `chat_send` 同一套）；拉黑的设备跳过。
    let mut targets: Vec<String> = Vec::new();
    let mut blocked_any = false;
    for id in peer_ids {
        if state.is_blocked(&id) {
            blocked_any = true;
            continue;
        }
        if state.get_peer(&id).is_none() || targets.contains(&id) {
            continue;
        }
        targets.push(id);
    }
    if targets.is_empty() {
        return Err(if blocked_any {
            "对方已被拉黑，无法发送消息".to_string()
        } else {
            "收件人不存在".to_string()
        });
    }
    let result = chat::send_image_quoted(
        &state,
        &targets,
        &name,
        &bytes,
        at,
        batch_id.as_deref(),
        quote,
    )?;
    group::emit(&state);
    Ok(ChatSendView {
        id: result.id,
        batch_id: result.batch_id,
        snapshot: group::snapshot(&state),
    })
}

/// 发一条 LocalSend 文本消息（**只走 LocalSend 协议**，不碰 OrbDrop 的 `chat_send`）。
///
/// 线上形状与官方客户端一致：单文件 + `text/plain` + 正文在 `preview`。命令先把这条
/// 记进 `localsend_messages`（`Sending`）让会话立刻出现，再由后台任务发
/// `prepare-upload`：`204` = 已送达，`200` = 第三方当文件收（降级上传 `.txt`），
/// 其余失败落 `Failed`。LocalSend 没有离线队列，所以对端不在线时直接拒绝。
#[tauri::command]
fn localsend_send_text(
    peer_id: String,
    text: String,
    at: Option<u64>,
    state: State<'_, Arc<AppState>>,
) -> Result<ChatSendView, String> {
    ensure_online(&state)?;
    if state.is_blocked(&peer_id) {
        return Err("对方已被拉黑，无法发送消息".to_string());
    }
    if !crate::localsend::enabled(&state) {
        return Err("LocalSend 兼容未开启".to_string());
    }
    let text = text.trim().to_string();
    if text.is_empty() {
        return Err("消息为空".to_string());
    }
    if text.len() > crate::localsend::server::MAX_PREVIEW_BYTES {
        return Err(format!(
            "消息过长（LocalSend 文本上限 {} KB）",
            crate::localsend::server::MAX_PREVIEW_BYTES / 1024
        ));
    }
    let peer = state
        .localsend
        .get(&peer_id)
        .ok_or_else(|| "LocalSend 设备不存在".to_string())?;
    if !peer.alive() || peer.ip.is_empty() || peer.port == 0 {
        return Err(format!("「{}」不在 LocalSend 网上，消息未发送", peer.alias));
    }

    let id = format!("ls:{}", uuid::Uuid::new_v4());
    let at = at.unwrap_or_else(chat::now_ms);
    state.chat.record_localsend_outbound(
        &id,
        &peer_id,
        text.as_str(),
        at,
        chat::Delivery::Sending,
    );
    group::emit(&state);

    let task_state = state.inner().clone();
    let task_peer = peer.clone();
    let task_peer_id = peer_id.clone();
    let task_id = id.clone();
    let task_text = text.clone();
    // 同一台设备只有一个 LocalSend 会话槽：排队逐条发，否则第二条 `prepare-upload`
    // 立刻吃 409（对端显示 "Blocked by another session"），这条就永久「未送达」。
    state.localsend.enqueue_outbound(
        &peer_id,
        Box::pin(async move {
            let delivery = match crate::localsend::client::send_text(
                &task_state,
                &task_peer,
                &task_text,
            )
            .await
            {
                Ok(()) => chat::Delivery::Sent,
                Err(e) => {
                    tracing::warn!(peer = %task_peer.alias, %e, "LocalSend 文本消息发送失败");
                    chat::Delivery::Failed
                }
            };
            task_state
                .chat
                .set_localsend_delivery(&task_peer_id, &task_id, delivery);
            group::emit(&task_state);
        }),
    );

    Ok(ChatSendView {
        id,
        batch_id: None,
        snapshot: group::snapshot(&state),
    })
}

/// 发一张 LocalSend **图片消息**：本机会话里是图片气泡 + `发送中/已送达/未送达`，
/// 线上仍是 LocalSend 文件传输（协议没有图片消息类型）。**不建 PushJob/批次卡**，所以
/// 界面没有停止按钮，与 OrbDrop 的会话图片消息一致。
#[tauri::command]
fn localsend_send_image(
    peer_id: String,
    path: String,
    name: String,
    at: Option<u64>,
    state: State<'_, Arc<AppState>>,
) -> Result<ChatSendView, String> {
    ensure_online(&state)?;
    if state.is_blocked(&peer_id) {
        return Err("对方已被拉黑，无法发送消息".to_string());
    }
    if !crate::localsend::enabled(&state) {
        return Err("LocalSend 兼容未开启".to_string());
    }
    let name = name.trim().to_string();
    if name.is_empty() || crate::paste::image_ext_of(&name).is_none() {
        return Err("图片文件名不可用".to_string());
    }
    let peer = state
        .localsend
        .get(&peer_id)
        .ok_or_else(|| "LocalSend 设备不存在".to_string())?;
    if !peer.alive() || peer.ip.is_empty() || peer.port == 0 {
        return Err(format!("「{}」不在 LocalSend 网上，图片未发送", peer.alias));
    }
    let bytes = std::fs::read(&path).map_err(|e| format!("读不到这张图（{path}）：{e}"))?;
    if bytes.is_empty() {
        return Err("图片内容为空".to_string());
    }
    if bytes.len() as u64 > crate::blobs::MAX_IMAGE_BYTES {
        return Err(format!(
            "这张图超过了会话图片上限（{} MB）",
            crate::blobs::MAX_IMAGE_BYTES / (1024 * 1024)
        ));
    }

    // 消息 id 必须能当 blobs 文件名（`blobs::safe_id`）：只留字母/数字/`-`/`_`。
    let id = format!("lsimg-{}", uuid::Uuid::new_v4());
    crate::blobs::save_in(state.chat.blobs_root(), &id, &name, &bytes)?;
    let at = at.unwrap_or_else(chat::now_ms);
    state.chat.record_localsend_outbound(
        &id,
        &peer_id,
        crate::blobs::Content::image(&name, bytes.len() as u64),
        at,
        chat::Delivery::Sending,
    );
    group::emit(&state);

    let task_state = state.inner().clone();
    let task_peer = peer.clone();
    let task_peer_id = peer_id.clone();
    let task_id = id.clone();
    let task_name = name.clone();
    // 与文本共用同一条 lane：混合草稿里的文字/图片按框里的顺序逐条发。
    state.localsend.enqueue_outbound(
        &peer_id,
        Box::pin(async move {
            let delivery = match crate::localsend::client::send_image(
                &task_state,
                &task_peer,
                &task_name,
                &bytes,
            )
            .await
            {
                Ok(()) => chat::Delivery::Sent,
                Err(e) => {
                    tracing::warn!(peer = %task_peer.alias, %e, "LocalSend 图片消息发送失败");
                    chat::Delivery::Failed
                }
            };
            task_state
                .chat
                .set_localsend_delivery(&task_peer_id, &task_id, delivery);
            group::emit(&task_state);
        }),
    );

    Ok(ChatSendView {
        id,
        batch_id: None,
        snapshot: group::snapshot(&state),
    })
}

/// 界面读过这些设备的会话：推进本地已读水位，并给对端回一条已读回执。
#[tauri::command]
fn chat_mark_read(peer_ids: Vec<String>, state: State<'_, Arc<AppState>>) -> group::Snapshot {
    chat::mark_read(&state, &peer_ids);
    chat::mark_localsend_read(&state, &peer_ids);
    group::emit(&state);
    group::snapshot(&state)
}

/// 发送侧那张卡的**初值**：界面挂载时拉一次（`push://batch` 只管"变化"，重启后那些恢复出来的
/// 卡只能靠它拿到 —— 与 `chat_snapshot` 同一个路数：初值靠拉、变化靠推）。
#[tauri::command]
fn push_batches(state: State<'_, Arc<AppState>>) -> Vec<transfer::push_job::BatchView> {
    state.push.all_batch_views()
}

/// 会话（聊天）命令的返回里那一小截：这份群发名单的 id + 整份快照。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchRef {
    pub id: String,
    pub snapshot: group::Snapshot,
}

/// 「这批设备」用哪份群发名单：点名了 `id` 就用它（并把成员更新成这次选的这几台），
/// 没点名就按成员集合复用一份、都没有再新建（名字留空，随后由 `chat_batch_rename` 命名）。
///
/// 两条路都走它：**新建群发**（不点名 → 复用/新建）与会话里的**「编辑收件人」**（点名 →
/// 成员当场落定，不必等到下次发送）。`id` 已经不在名单里（另一边删掉了）时按"没点名"走。
#[tauri::command]
fn chat_batch_ensure(
    members: Vec<String>,
    id: Option<String>,
    state: State<'_, Arc<AppState>>,
) -> BatchRef {
    let id = state.chat.resolve_batch(id.as_deref(), &members);
    group::emit(&state);
    BatchRef {
        id,
        snapshot: group::snapshot(&state),
    }
}

/// 改群发的名字（新建时命名 / 会话里的「编辑收件人与群发名称」）。名字留空 = 「群发 · 未命名群发」。
#[tauri::command]
fn chat_batch_rename(id: String, name: String, state: State<'_, Arc<AppState>>) -> group::Snapshot {
    state.chat.rename_batch(&id, &name);
    group::emit(&state);
    group::snapshot(&state)
}

/// 删掉一份群发名单（会话菜单里的「删除群发」）。**消息一条不动**：它们本来就在各台会话里。
#[tauri::command]
fn chat_batch_delete(id: String, state: State<'_, Arc<AppState>>) -> group::Snapshot {
    state.chat.delete_batch(&id);
    group::emit(&state);
    group::snapshot(&state)
}

/// 清空与一台设备的聊天记录（会话菜单里的「清空聊天记录」）。
#[tauri::command]
fn chat_clear(peer_id: String, state: State<'_, Arc<AppState>>) -> group::Snapshot {
    state.chat.clear_peer(&peer_id);
    group::emit(&state);
    group::snapshot(&state)
}

/// 导出单个会话的本地记录（优化清单 6d）：后端按 `mode` + `id` 从当前会话快照生成 JSON / HTML
/// 并写入目标路径；`path` 为空时写到应用数据目录的临时导出区（安卓由原生 `save_to_phone`
/// 再复制进系统共享存储）。
///
/// 只读现有会话数据，不改动任何原始聊天记录与文件；不内嵌图片 / 文件本体，逐项标出本机
/// 附件是否仍可用。
#[tauri::command]
fn chat_export(
    mode: String,
    id: String,
    path: Option<String>,
    format: Option<String>,
    lang: Option<String>,
    state: State<'_, Arc<AppState>>,
) -> Result<chat_export::ChatExportResult, String> {
    let ctx = chat_export::ExportContext::from_state(state.inner());
    let own_id = ctx.own_id.clone();
    let snapshot = state.chat.snapshot();
    let groups = state.groups.views(&own_id);
    let lang = lang
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| state.config.lock().language.clone());
    chat_export::export_chat(
        &ctx,
        &snapshot,
        &groups,
        &mode,
        &id,
        path.as_deref(),
        format.as_deref(),
        &lang,
        chat::now_ms(),
    )
}

/// 把一台设备的**文件消息记录**整份落盘（`chat::ChatFileMsg`）。
///
/// 界面是这些记录的实时作者（进度、邀请状态都在它手上），只在"能定下来的时刻"（刚发出 /
/// 刚收到 / 接受或拒绝 / 收完或失败 / 整批走完）把该设备那份整列表交回来 —— 所以这条命令
/// **不推 `chat://changed`**：界面手上已经有这份数据，推一份回去没有任何人要读。
#[tauri::command]
fn chat_files_set(
    peer_id: String,
    files: Vec<chat::ChatFileMsg>,
    state: State<'_, Arc<AppState>>,
) -> group::Snapshot {
    state.chat.set_files(&peer_id, files);
    group::snapshot(&state)
}

// ---------------------------------------------------------------------------
// 群聊（共享群）
// ---------------------------------------------------------------------------
//
// 与「群发」的区别：群发是**一批收件人**（对端只看到一条普通私聊，成员之间互不可见）；
// 群聊是**一个共享的群**（名册 + 群消息，群里任何一台发的消息所有成员都能看到）。
// 群成员**不需要配对**（D6=b）：名册里只有 id 与名字，投递走长连接优先、HTTP 兜底。

/// 群聊命令的返回里那一小截：这个群（或这条消息）的 id + 整份状态。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupRef {
    pub id: String,
    pub snapshot: group::Snapshot,
}

/// 新建一个共享群聊：名册当场定下来并广播给每个成员。
///
/// 对方收到名册 = 界面上一张**邀请卡**，点了「加入」才算进群（未知群的第一份名册要人确认）。
#[tauri::command]
fn group_create(
    members: Vec<String>,
    name: String,
    state: State<'_, Arc<AppState>>,
) -> Result<GroupRef, String> {
    if state.groups.group_count() >= group::MAX_GROUPS {
        return Err(format!(
            "群数量已达上限（{} 个），请先退出一个群",
            group::MAX_GROUPS
        ));
    }
    let id =
        group::create(&state, &members, &name).ok_or_else(|| "至少要选一台设备".to_string())?;
    group::emit(&state);
    Ok(GroupRef {
        id,
        snapshot: group::snapshot(&state),
    })
}

/// 改群名 / 加减成员：名册版本 +1 后广播（对等的 LWW：任何成员都能改，冲突留一个胜者）。
#[tauri::command]
fn group_edit(
    id: String,
    members: Vec<String>,
    name: String,
    state: State<'_, Arc<AppState>>,
) -> Result<group::Snapshot, String> {
    if !group::edit(&state, &id, &members, &name) {
        return Err("群聊不存在".to_string());
    }
    group::emit(&state);
    Ok(group::snapshot(&state))
}

/// 在群里发一条文本（每台各一份；够不着的排队等它上线）。
///
/// `at` = 点名这条消息在时间线上的位置（输入区"图文混排"的每一段会点名，见 `chat_send`）。
#[tauri::command]
fn group_send(
    id: String,
    text: String,
    at: Option<u64>,
    quote: Option<chat::ChatQuote>,
    state: State<'_, Arc<AppState>>,
) -> Result<GroupRef, String> {
    ensure_online(&state)?;
    let text = text.trim().to_string();
    if text.is_empty() {
        return Err("消息为空".to_string());
    }
    let msg_id = group::send_text_quoted(&state, &id, &text, at, quote)
        .ok_or_else(|| "本机不在这个群里".to_string())?;
    Ok(GroupRef {
        id: msg_id,
        snapshot: group::snapshot(&state),
    })
}

/// 在群里发一张**图片消息**（输入框里粘一张图就是走这一条）。
///
/// 与 `group_send` 同一个口径（每台各投一份、够不着的排队等它上线），区别只在内容换成那张图：
/// **图片是消息内容，不是文件** —— 群里的每个成员直接就能看，没有"接收 / 同意"那一步。
///
/// `path` 是本机那份**暂存**图片；后端把字节读进来、落成会话内容（`blobs`）再发出去。
/// 超过上限（`blobs::MAX_IMAGE_BYTES`）当场拒绝，不改走推送。
#[tauri::command]
fn group_send_image(
    id: String,
    path: String,
    name: String,
    at: Option<u64>,
    quote: Option<chat::ChatQuote>,
    state: State<'_, Arc<AppState>>,
) -> Result<GroupRef, String> {
    ensure_online(&state)?;
    let bytes = std::fs::read(&path).map_err(|e| format!("读不到那张图（{path}）：{e}"))?;
    let msg_id = group::send_image_quoted(&state, &id, &name, &bytes, at, quote)?
        .ok_or_else(|| "本机不在这个群里".to_string())?;
    Ok(GroupRef {
        id: msg_id,
        snapshot: group::snapshot(&state),
    })
}

/// 界面读过这个群：推进本地读位，并给每个成员回一条**逐发送者水位**的已读回执。
#[tauri::command]
fn group_mark_read(id: String, state: State<'_, Arc<AppState>>) -> group::Snapshot {
    group::mark_read(&state, &id);
    group::snapshot(&state)
}

/// 打开群会话时拉一次："我缺的那些，向能连上的成员要一遍"（补拉）。
///
/// 拿回来的东西**不是这一条命令的返回**：它由那一跳异步落账，落完照常推 `chat://changed`。
/// 所以这里只负责"叫一次"（自带闸门与冷却，重复调是安全的），返回当前这份状态。
#[tauri::command]
fn group_sync(id: String, state: State<'_, Arc<AppState>>) -> group::Snapshot {
    group::sync_group(&state, &id);
    group::snapshot(&state)
}

/// 用户点了邀请卡上的「加入」。
#[tauri::command]
fn group_join(id: String, state: State<'_, Arc<AppState>>) -> Result<group::Snapshot, String> {
    if state.groups.group_count() >= group::MAX_GROUPS {
        return Err(format!(
            "群数量已达上限（{} 个），请先退出一个群",
            group::MAX_GROUPS
        ));
    }
    if !group::accept(&state, &id) {
        return Err("邀请已经不在列表里了".to_string());
    }
    group::emit(&state);
    Ok(group::snapshot(&state))
}

/// 用户点了「不加入」：记住这个决定，之后这个群的事件直接忽略。
#[tauri::command]
fn group_dismiss(id: String, state: State<'_, Arc<AppState>>) -> group::Snapshot {
    group::dismiss(&state, &id);
    group::emit(&state);
    group::snapshot(&state)
}

/// 退出群聊：本地删掉，并把"没有本机了"的名册广播给其他成员。
#[tauri::command]
fn group_leave(id: String, state: State<'_, Arc<AppState>>) -> Result<group::Snapshot, String> {
    if !group::leave(&state, &id) {
        return Err("群聊不存在".to_string());
    }
    group::emit(&state);
    Ok(group::snapshot(&state))
}

/// 清空这个群的本地聊天记录（**不退群**）：名册/成员关系不动，之后的新消息照常收。
#[tauri::command]
fn group_clear_history(
    id: String,
    state: State<'_, Arc<AppState>>,
) -> Result<group::Snapshot, String> {
    if !group::clear_history(&state, &id) {
        return Err("群聊不存在".to_string());
    }
    group::emit(&state);
    Ok(group::snapshot(&state))
}

// ---------------------------------------------------------------------------
// 对端浏览（前端不再直连对端）
// ---------------------------------------------------------------------------

/// 调对端某个端点要用的地址、token、以及**刚拨的那个地址**（第三项是给"把这次见到的
/// 指纹钉住"用的 —— 钉的必须是**实际拨到的主机**：走中转时那是中转端点的字面量，与
/// 它自己的地址各占一个键位，见 `net::relay_host`）。
///
/// 一处拼地址 = 一处改协议：到对端的那一跳是 TLS + 自签证书，而 WebView 既不会认我们的
/// 证书、也不该让它认。所以对端浏览整体挪进后端（认证、指纹校验、token 只有一份实现）。
fn peer_endpoint(
    state: &AppState,
    peer_id: &str,
    path: &str,
) -> Result<(String, String, String), String> {
    let peer = state
        .get_peer(peer_id)
        .ok_or_else(|| "设备不在列表中".to_string())?;
    if peer.ip.is_empty() || peer.port == 0 {
        return Err(format!(
            "「{}」的地址未知（还没被发现或还没上线）",
            peer.name
        ));
    }
    let token = credential::get_peer_token(peer_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "未配对，无法读取对方的共享项".to_string())?;
    let (host, port) = peer.dial();
    Ok((
        format!("{}{path}", net::peer_base(host, port)),
        token,
        host.to_string(),
    ))
}

/// 调对端失败时给界面看的话。**指纹不一致要单独说**：它不是"它没开机"，重试也没用
/// （用户得去重新配对），跟「离线」混在一起会让人一直等一台永远连不上的设备。
fn peer_call_error(err: &reqwest::Error) -> String {
    if net::is_identity_rejected(err) {
        "对端证书与本机记住的不一致（它换过机器？）：需要重新配对".to_string()
    } else {
        format!("联系不上对端：{err}")
    }
}

/// 读对端"广播给本机"的共享项清单（对端标签页的数据源）。
#[tauri::command]
async fn peer_shares(
    peer_id: String,
    state: State<'_, Arc<AppState>>,
) -> Result<serde_json::Value, String> {
    let (url, token, ip) = peer_endpoint(state.inner(), &peer_id, "/shares")?;
    let pin = state
        .get_peer(&peer_id)
        .map(|p| p.dial_pin())
        .unwrap_or(net::DialPin::Tofu);
    let response = net::dial_client(&ip, &pin)
        .get(&url)
        .bearer_auth(&token)
        .send()
        .await
        .map_err(|e| peer_call_error(&e))?;
    if !response.status().is_success() {
        return Err(format!("读取失败: HTTP {}", response.status().as_u16()));
    }
    let mut body: serde_json::Value =
        net::read_json_capped(response, peer_fs::PEER_JSON_BODY_MAX)
            .await
            .map_err(|e| format!("响应异常: {e}"))?;
    // 对端 `/shares` 里的 id 是对端自报的，本机会拿它当**镜像目录名**与 BC 的路径段用；
    // 形态不合法的项在这里就丢掉（只丢那一行，不整份失败）：拖拽与比较里它本来也不可能
    // 正常工作，留在列表里只会让用户拖一次、报一次错。
    if let Some(items) = body.get_mut("shares").and_then(|v| v.as_array_mut()) {
        let before = items.len();
        items.retain(|item| {
            item.get("id")
                .and_then(|v| v.as_str())
                .is_some_and(crate::ids::is_segment)
        });
        let dropped = before - items.len();
        if dropped > 0 {
            warn!(%peer_id, dropped, "对端共享项清单里有标识不合法的项，已忽略");
        }
    }
    state::remember_peer_fingerprint(state.inner(), &peer_id, &ip);
    Ok(body)
}

/// 读对端某个共享项里的一层目录（对端标签页展开树用）。
#[tauri::command]
async fn peer_tree(
    peer_id: String,
    share_id: String,
    path: String,
    state: State<'_, Arc<AppState>>,
) -> Result<serde_json::Value, String> {
    let query = format!(
        "/tree?share={}&path={}",
        urlencode(&share_id),
        urlencode(&path)
    );
    let (url, token, ip) = peer_endpoint(state.inner(), &peer_id, &query)?;
    let pin = state
        .get_peer(&peer_id)
        .map(|p| p.dial_pin())
        .unwrap_or(net::DialPin::Tofu);
    let response = net::dial_client(&ip, &pin)
        .get(&url)
        .bearer_auth(&token)
        .send()
        .await
        .map_err(|e| peer_call_error(&e))?;
    if !response.status().is_success() {
        return Err(format!("读取失败: HTTP {}", response.status().as_u16()));
    }
    let body: serde_json::Value =
        net::read_json_capped(response, peer_fs::PEER_JSON_BODY_MAX)
            .await
            .map_err(|e| format!("响应异常: {e}"))?;
    state::remember_peer_fingerprint(state.inner(), &peer_id, &ip);
    Ok(body)
}

/// 删除对端共享项里的一个**文件或目录**（设备页右键「删除文件 / 删除文件夹」）。
///
/// 走对端的 `DELETE /entry`（带 token 的认证面）：对端接受文件与目录（目录递归删除），
/// 共享项根会被它拒绝。对端在删除前登记归属，所以它自己的更新记录里这条 `deleted` 会写成
/// "本机删除"，本机右键「更新记录」向它查询时就能看到。
///
/// 成功后把本地「打开过的工作副本」登记摘掉：远端文件已经不在了，自动写回不该再拿一份
/// 本地副本往那个路径上传（那会让删除突然"复活"）。本地副本文件本身不动 —— 用户可能还
/// 开着它；要不要留由用户自己决定。
#[tauri::command]
async fn delete_peer_entry(
    peer_id: String,
    share_id: String,
    path_in_share: String,
    state: State<'_, Arc<AppState>>,
) -> Result<(), String> {
    if !crate::ids::is_segment(&peer_id) {
        return Err("设备 id 不合法".to_string());
    }
    if !crate::ids::is_segment(&share_id) {
        return Err("共享项 id 不合法".to_string());
    }
    let rel = crate::server::normalized_share_path(&path_in_share);
    if rel.is_empty() {
        return Err("不能删除共享项根".to_string());
    }
    if !crate::server::safe_relative_share_path(&rel) {
        return Err("路径不合法".to_string());
    }

    let query = format!(
        "/entry?share={}&path={}",
        urlencode(&share_id),
        urlencode(&rel)
    );
    let (url, token, ip) = peer_endpoint(state.inner(), &peer_id, &query)?;
    let pin = state
        .get_peer(&peer_id)
        .map(|p| p.dial_pin())
        .unwrap_or(net::DialPin::Tofu);
    let response = net::dial_client(&ip, &pin)
        .delete(&url)
        .bearer_auth(&token)
        .send()
        .await
        .map_err(|e| peer_call_error(&e))?;
    let status = response.status();
    if !status.is_success() {
        let body = net::read_text_capped(response, net::CONTROL_BODY_MAX)
            .await
            .unwrap_or_default();
        return Err(format!(
            "删除对端文件失败: HTTP {status}{}",
            if body.trim().is_empty() {
                String::new()
            } else {
                format!("（{}）", body.trim())
            }
        ));
    }
    state::remember_peer_fingerprint(state.inner(), &peer_id, &ip);
    crate::mirror::writeback::forget_opened_under(&peer_id, &share_id, &rel);
    info!(peer = %peer_id, share = %share_id, path = %rel, "对端共享项条目已删除");
    Ok(())
}

// ---------------------------------------------------------------------------
// Download commands (F-40 / F-44)
// ---------------------------------------------------------------------------

/// 对端文件坐标（`peer_fs` 只认这个结构）：远端下载按它一段段要字节。
fn peer_file_of(
    peer: &crate::config::PeerDevice,
    share_id: &str,
    path_in_share: &str,
    token: &str,
) -> peer_fs::PeerFile {
    peer_fs::PeerFile {
        base: net::peer_base(peer.dial().0, peer.dial().1),
        token: token.to_string(),
        share_id: share_id.to_string(),
        path: path_in_share.to_string(),
    }
}

/// 对端给的文件名必须能直接落成 `<下载目录>/<这个名字>`。
///
/// **只校验、不改名**：合法名字（含中文、空格、开头点）原样保留；绝对路径、UNC、盘符、
/// ADS 冒号、`..`、结尾点/空格、Windows 保留设备名一律拒绝。这个名字来自对端 `/shares`
/// 的显示名或 `/tree` 的文件名，绝不能直接交给 `Path::join` —— 带盘符/绝对路径的
/// `join` 会清空下载目录这个基址（P0：任意路径写入）。
fn safe_download_name(raw: &str) -> Result<String, String> {
    if raw.is_empty() || raw == "." || raw == ".." || raw.contains('\0') {
        return Err("对端给的文件名不合法".to_string());
    }
    // 单段普通名字：`/`、`\`（Windows）、绝对路径、盘符、UNC 前缀都会在这里被拆出
    // 不止一个组件或前缀组件。Unix 上的反斜杠只是普通字符，不受影响。
    let mut components = Path::new(raw).components();
    match (components.next(), components.next()) {
        (Some(std::path::Component::Normal(_)), None) => {}
        _ => return Err(format!("对端给的文件名不合法：{raw}")),
    }
    #[cfg(windows)]
    {
        // `Path` 的组件解析在不同 Windows 版本/写法上不完全一致，这里再把 Windows 自己的
        // 非法字符与保留名钉一遍（`foo:bar`、`CON`、`x. `）。
        if raw.contains(':')
            || raw.ends_with('.')
            || raw.ends_with(' ')
            || crate::transfer::resume::is_reserved_device_name(raw)
        {
            return Err(format!("对端给的文件名本机无法落盘：{raw}"));
        }
    }
    Ok(raw.to_string())
}

/// 浏览下载的一次进度 / 终局事件（移动端「浏览」那一行下面的进度条读它）。
///
/// **只发不管**：事件发不出去（窗口全关了、没人监听）不该影响下载本身，所以返回值一律丢掉；
/// 命令自己的 `Result` 才是失败出口。
fn emit_browse_download(
    app: &AppHandle,
    peer_id: &str,
    share_id: &str,
    path: &str,
    name: &str,
    status: &str,
    received: u64,
    dest: Option<&str>,
    error: Option<&str>,
) {
    let _ = app.emit(
        ws::events::ui::BROWSE_DOWNLOAD,
        serde_json::json!({
            "peerId": peer_id,
            "shareId": share_id,
            "path": path,
            "name": name,
            "status": status,
            "received": received,
            "dest": dest,
            "error": error,
        }),
    );
}

/// Download a file from a remote peer (P1 remote browsing download).
///
/// 返回落盘路径；**用户在保存框里取消时返回 `None`**（「每次选择位置」那一档）——
/// 界面据此当"什么都没发生"，不弹提示、不当失败。
#[tauri::command]
async fn download_from_peer(
    peer_id: String,
    share_id: String,
    path_in_share: String,
    // 共享项直接指向一个文件时 path_in_share 为空，文件名只能由调用方（对端界面）给出。
    file_name: Option<String>,
    state: State<'_, Arc<AppState>>,
    app: AppHandle,
) -> Result<Option<String>, String> {
    let (download_dir, mode) = {
        let cfg = state.config.lock();
        (cfg.download_dir.clone(), config::clamp_download_mode(cfg.download_mode))
    };
    let peer = state
        .get_peer(&peer_id)
        .ok_or_else(|| "设备不在列表中".to_string())?;
    let token = credential::get_peer_token(&peer_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "未配对".to_string())?;
    let raw_name = Path::new(&path_in_share)
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .or(file_name)
        .unwrap_or_else(|| "download".into());
    let file_name = safe_download_name(&raw_name)?;
    // 落盘位置遵循 S-02 下载模式，与「本机共享项下载」同一套规则。
    let target_dir = match mode {
        DownloadMode::AskEachTime => {
            use tauri_plugin_dialog::DialogExt;
            match app
                .dialog()
                .file()
                .set_file_name(&file_name)
                .blocking_save_file()
                .map(|p| PathBuf::from(p.to_string()))
            {
                Some(p) => p,
                // 取消 = 不落盘（从前是"退回下载目录照下"：用户点了取消却还是拿到一份副本）。
                None => return Ok(None),
            }
        }
        DownloadMode::Direct => config::unique_path(&download_dir, &file_name),
    };
    // 最后一道闸：Direct 档的落点必须就是下载目录的直接子项。`safe_download_name` 已经
    // 保证名字是单段，这里再防一次未来调用点把 `unique_path` 换掉。
    if mode == DownloadMode::Direct && target_dir.parent() != Some(download_dir.as_path()) {
        return Err("下载落点不在下载目录内".to_string());
    }
    let file_ref = peer_file_of(&peer, &share_id, &path_in_share, &token);
    let client = peer_fs::client_for(state.inner(), &peer_id)?;
    let dest = target_dir.to_string_lossy().to_string();
    // 暂停闸在第一条事件之前登记：界面看到「下载中」时，点圆环必须能立刻找到它。
    // 同一个文件只允许一条在跑（键与 `browse://download` 同一套坐标）；重复的那条
    // 说清楚而不是悄悄叠一份 `.orbdrop-part`。
    let control_key = crate::transfer::browse_dl::key(&peer_id, &share_id, &path_in_share);
    let control = Arc::new(crate::transfer::browse_dl::DownloadControl::default());
    {
        let mut running = state.browse_downloads.lock();
        if running.contains_key(&control_key) {
            return Err("这个文件正在下载".to_string());
        }
        running.insert(control_key.clone(), control.clone());
    }
    // 保存框那一档在用户点「保存」之后才发第一条：取消时界面不该先跳出一行"下载中"。
    emit_browse_download(
        &app,
        &peer_id,
        &share_id,
        &path_in_share,
        &file_name,
        "progress",
        0,
        None,
        None,
    );
    let progress_app = app.clone();
    let progress_peer = peer_id.clone();
    let progress_share = share_id.clone();
    let progress_path = path_in_share.clone();
    let progress_name = file_name.clone();
    let bytes = stream_peer_file_with_progress(
        &client,
        &file_ref,
        &target_dir,
        Some(control.as_ref()),
        move |received| {
            emit_browse_download(
                &progress_app,
                &progress_peer,
                &progress_share,
                &progress_path,
                &progress_name,
                "progress",
                received,
                None,
                None,
            );
        },
    )
    .await;
    // 命令结束（成功或失败）就把闸门摘掉：暂停中的那条也是命令自己还在等，不存在
    // "人走了、表里留一个永远不醒的控制块"。
    state.browse_downloads.lock().remove(&control_key);
    let bytes = match bytes {
        Ok(bytes) => bytes,
        Err(e) => {
            emit_browse_download(
                &app,
                &peer_id,
                &share_id,
                &path_in_share,
                &file_name,
                "error",
                0,
                None,
                Some(&e),
            );
            return Err(e);
        }
    };
    info!(target = %target_dir.display(), bytes, "file downloaded");
    state.inbox.record_file(
        &target_dir,
        target_dir.parent().unwrap_or(Path::new("")),
        &peer.name,
        &peer_id,
        &format!("peer-{}", uuid::Uuid::new_v4()),
        "peer",
    );
    emit_browse_download(
        &app,
        &peer_id,
        &share_id,
        &path_in_share,
        &file_name,
        "done",
        bytes,
        Some(&dest),
        None,
    );
    Ok(Some(dest))
}

/// 把对端一项落成**稳定工作副本**（打开与自动刷新共用）。
///
/// Windows/macOS/Linux 直接走 `mirror::place_with_meta`：同一个身份永远同一个路径；macOS /
/// Linux 的 `peer_stage::open_item` 自己按远端 rev 决定复用还是重下。Android/其它平台走
/// `stage_peer_file_for_open` 的 `work/` 路径，`refresh = true` 时强制重新下载。
#[allow(clippy::too_many_arguments)]
pub(crate) async fn open_work_copy_for(
    state: &Arc<AppState>,
    app: &AppHandle,
    peer_id: &str,
    share_id: &str,
    path_in_share: &str,
    file_name: &str,
    is_dir: bool,
    refresh: bool,
    force_dirty: bool,
) -> Result<crate::mirror::PlacedItem, String> {
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    {
        let _ = (app, refresh);
        let item = crate::mirror::MirroredItem {
            peer_id: peer_id.to_string(),
            share_id: share_id.to_string(),
            path: path_in_share.to_string(),
            name: file_name.to_string(),
            is_dir,
        };
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            // macOS / Linux 没有目录占位符：目录“打开”仍走拖出的整份暂存（独立槽），
            // 返回文件管理器能打开的真实目录；写回面只登记文件。
            if is_dir {
                return crate::mirror::place_with_meta(state, &item, false).await;
            }
        }
        if force_dirty {
            crate::mirror::place_with_meta_force(state, &item, true).await
        } else {
            crate::mirror::place_with_meta(state, &item, true).await
        }
    }

    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        let peer = state
            .get_peer(peer_id)
            .ok_or_else(|| "设备不在列表中".to_string())?;
        let token = credential::get_peer_token(peer_id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "未配对".to_string())?;
        let client = peer_fs::client_for(state.as_ref(), peer_id)?;
        let (base, _) = peer_fs::coords(state, peer_id)?;
        let meta = peer_fs::probe_entry(&client, &base, &token, share_id, path_in_share).await?;
        let actual_is_dir = meta.as_ref().map(|m| m.is_dir).unwrap_or(is_dir);
        if actual_is_dir {
            return Err("当前平台只能直接打开文件；目录请先下载".to_string());
        }
        let (size, mtime, mtime_ms, rev) = meta
            .as_ref()
            .map(|m| (Some(m.size), m.mtime, m.mtime_ms, m.rev.clone()))
            .unwrap_or((None, None, None, None));
        let file = peer_file_of(&peer, share_id, path_in_share, &token);
        stage_peer_file_for_open(
            state,
            app,
            peer_id,
            share_id,
            path_in_share,
            file_name,
            size,
            mtime,
            mtime_ms,
            rev,
            refresh,
            &client,
            &file,
        )
        .await
    }
}

/// 自动任务：远端版本变了，把同一个本地工作副本刷新成新内容。
///
/// 调用方必须先确认本地没有未写回修改（`writeback::local_changed`）；这里再查一次，
/// 因为下载/落位期间用户可能刚好保存。
pub(crate) async fn refresh_opened_copy(
    state: Arc<AppState>,
    app: AppHandle,
    opened: &crate::mirror::writeback::OpenedCopy,
    force: bool,
) -> Result<(), WritebackFailure> {
    if !force && crate::mirror::writeback::local_changed(opened) {
        return Err(WritebackFailure::conflict(
            "本地副本在刷新前又有修改；先写回或保留两份，不能用远端内容覆盖",
        ));
    }
    // 与手动/自动写回共用同一把“同项只跑一条”的锁：刷新替换本地文件时，写回不能
    // 同时读它；写回在跑时，刷新等下一拍。
    let _flight = crate::mirror::writeback::begin_writeback(
        &opened.peer_id,
        &opened.share_id,
        &opened.path,
    )
    .ok_or_else(|| WritebackFailure::busy("这个文件正在写回，刷新稍后再试"))?;
    let name = crate::mirror::writeback::display_name(opened);
    let placed = open_work_copy_for(
        &state,
        &app,
        &opened.peer_id,
        &opened.share_id,
        &opened.path,
        &name,
        false,
        true,
        force,
    )
    .await
    .map_err(WritebackFailure::failed)?;
    crate::mirror::writeback::record_refreshed(
        &opened.peer_id,
        &opened.share_id,
        &opened.path,
        &placed,
    );
    Ok(())
}

/// 打开对端的一项：返回**本机可以直接交给系统默认程序**的真实路径。
///
/// 返回的是**稳定工作副本**：同一个远端项永远对应同一个本地路径，远端版本变化时原地刷新，
/// 不再按版本哈希换槽。
///
/// - Windows：CFAPI 占位符（`mirror::place`）——起开零字节，目标读哪一段才从对端拉哪一段；
///   目录交给资源管理器按需枚举。占位符身份里带远端 `rev`，重新打开时据此判断是否需要刷新。
/// - macOS / Linux：`mirror::peer_stage::open_item` 把整项落到
///   `<镜像根>/<peer>/<share>/work/<相对路径>`（没有 CFAPI 的公开等价物）；同一版本复用，
///   版本变了原地替换。Linux 的拖出也走同一份暂存（起拖前整份落盘）。
/// - Android / 其它：落到同一个 `work/` 路径，复用现有的流式下载与 `browse://download`
///   进度；同一版本再次打开直接复用。这些平台没有"目录占位符"的概念，目录要求先下载。
///
/// 打开后的本地保存由 `mirror::auto` 自动写回；对端变化在本地无修改时自动刷新同一路径。
/// 返回路径而不是在这里直接 `open_path`：前端要统一报"打开失败"的原话。路径校验与落点
/// 安全都在这一层（对端给的 id/名字不可信）。
#[tauri::command]
async fn open_peer_file(
    peer_id: String,
    share_id: String,
    path_in_share: String,
    name: Option<String>,
    is_dir: Option<bool>,
    state: State<'_, Arc<AppState>>,
    app: AppHandle,
) -> Result<String, String> {
    if !crate::ids::is_segment(&peer_id) {
        return Err("设备 id 不合法".to_string());
    }
    if !crate::ids::is_segment(&share_id) {
        return Err("共享项 id 不合法".to_string());
    }
    if !crate::server::safe_relative_share_path(&path_in_share) {
        return Err("路径不合法".to_string());
    }
    let raw_name = Path::new(&path_in_share)
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .filter(|n| !n.is_empty())
        .or(name)
        .unwrap_or_else(|| "打开".into());
    let file_name = safe_download_name(&raw_name)?;
    let is_dir = is_dir.unwrap_or(false);

    // 本地副本已经改过、还没写回：再走一次 place 会按对端旧内容重建（Windows 同名重建、
    // Android 换槽重下），把编辑静默吃掉。先拦住，让用户写回或把修改另存。
    if !is_dir {
        if let Some(opened) =
            crate::mirror::writeback::find_opened(&peer_id, &share_id, &path_in_share)
        {
            if crate::mirror::writeback::local_changed(&opened) {
                return Err(
                    "本地副本还有未写回的修改；自动写回完成前不能重新打开；如需立即写回请右键「强制写回」"
                        .to_string(),
                );
            }
        }
    }

    let placed = open_work_copy_for(
        &state,
        &app,
        &peer_id,
        &share_id,
        &path_in_share,
        &file_name,
        is_dir,
        false,
        false,
    )
    .await?;

    if !placed.is_dir {
        crate::mirror::writeback::record_opened(&peer_id, &share_id, &path_in_share, &placed);
    }
    Ok(placed.path.to_string_lossy().into_owned())
}

/// 返回对端一项在本机工作副本**所在的文件夹**（右键「打开所在文件夹」）。
///
/// 已经打开/登记过的文件直接用登记里的本地路径，不因"有未写回修改"拒绝 —— 我们只是
/// 打开目录；没有登记时才走一次 `open_work_copy_for`（Windows 是 CFAPI 占位符，几乎零成本；
/// macOS/Android 会暂存整份，与「打开」同一代价）。这条命令**不登记为已打开**，不参与
/// 自动写回，也不改变已有的写回基线。
#[tauri::command]
async fn open_peer_folder(
    peer_id: String,
    share_id: String,
    path_in_share: String,
    name: Option<String>,
    state: State<'_, Arc<AppState>>,
    app: AppHandle,
) -> Result<String, String> {
    if !crate::ids::is_segment(&peer_id) {
        return Err("设备 id 不合法".to_string());
    }
    if !crate::ids::is_segment(&share_id) {
        return Err("共享项 id 不合法".to_string());
    }
    if !crate::server::safe_relative_share_path(&path_in_share) {
        return Err("路径不合法".to_string());
    }
    if let Some(opened) =
        crate::mirror::writeback::find_opened(&peer_id, &share_id, &path_in_share)
    {
        if let Some(parent) = opened.local.parent() {
            return Ok(parent.to_string_lossy().into_owned());
        }
    }
    let raw_name = Path::new(&path_in_share)
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .filter(|n| !n.is_empty())
        .or(name)
        .unwrap_or_else(|| "打开".into());
    let file_name = safe_download_name(&raw_name)?;
    let placed = open_work_copy_for(
        &state,
        &app,
        &peer_id,
        &share_id,
        &path_in_share,
        &file_name,
        false,
        false,
        false,
    )
    .await?;
    let parent = placed
        .path
        .parent()
        .ok_or_else(|| "无法定位本地副本所在的文件夹".to_string())?;
    Ok(parent.to_string_lossy().into_owned())
}

/// 非 Windows/macOS/Linux 的「打开」：把一项流式落成**稳定工作副本**
/// `<镜像根>/<peer>/<share>/work/<相对路径>`。
///
/// 同一远端版本复用现成文件；远端变了（或 `refresh = true`）才重新下载。下载先写同目录的
/// `.orbdrop-part`，校验长度后原子改名，失败不会在最终路径留下半截文件。`work` 子树由
/// 写回登记保护，`mirror::sweep` 不会按 TTL 把它回收。
#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
#[allow(clippy::too_many_arguments)]
async fn stage_peer_file_for_open(
    state: &Arc<AppState>,
    app: &AppHandle,
    peer_id: &str,
    share_id: &str,
    path_in_share: &str,
    file_name: &str,
    size: Option<u64>,
    mtime: Option<i64>,
    mtime_ms: Option<i64>,
    rev: Option<String>,
    refresh: bool,
    client: &reqwest::Client,
    file: &peer_fs::PeerFile,
) -> Result<crate::mirror::PlacedItem, String> {
    let root = crate::mirror::root().join(peer_id).join(share_id);
    let work_root = root.join("work");
    let target = crate::mirror::writeback::stable_local_path(
        peer_id,
        share_id,
        path_in_share,
        file_name,
    )?;
    if let Some(parent) = target.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| format!("建工作副本目录失败: {e}"))?;
    }

    // 同一个远端版本就复用现成的工作副本；远端版本变了（或调用方要求刷新）才重新下载。
    // 这里不判断本地是否脏——`open_peer_file` 已经在更外层拦住了“有未写回修改”的重新打开。
    let same_version = crate::mirror::writeback::find_opened(peer_id, share_id, path_in_share)
        .is_some_and(|opened| {
            target.exists()
                && !crate::mirror::writeback::local_changed(&opened)
                && match (rev.as_deref(), opened.rev.as_deref()) {
                    (Some(remote), Some(base)) => remote == base,
                    // 任一侧不知道版本：重新下载，不能把旧内容当成最新。
                    _ => false,
                }
        });
    if same_version && !refresh {
        let (local_size, local_mtime_ms) =
            crate::mirror::writeback::local_snapshot(&target);
        return Ok(crate::mirror::PlacedItem {
            path: target,
            size: local_size.or(size),
            mtime: local_mtime_ms.map(|ms| ms / 1000).or(mtime),
            mtime_ms: local_mtime_ms.or(mtime_ms),
            rev,
            is_dir: false,
        });
    }

    let temp = target
        .parent()
        .unwrap_or(&work_root)
        .join(format!(".{file_name}.orbdrop-part"));
    let existed_before = target.exists();
    let before = crate::mirror::writeback::local_snapshot(&target);
    let control_key = crate::transfer::browse_dl::key(peer_id, share_id, path_in_share);
    let control = Arc::new(crate::transfer::browse_dl::DownloadControl::default());
    {
        let mut running = state.browse_downloads.lock();
        if running.contains_key(&control_key) {
            return Err("这个文件正在下载".to_string());
        }
        running.insert(control_key.clone(), control.clone());
    }
    let progress_app = app.clone();
    let progress_peer = peer_id.to_string();
    let progress_share = share_id.to_string();
    let progress_path = path_in_share.to_string();
    let progress_name = file_name.to_string();
    let bytes = stream_peer_file_with_progress(
        client,
        file,
        &temp,
        Some(control.as_ref()),
        move |received| {
            emit_browse_download(
                &progress_app,
                &progress_peer,
                &progress_share,
                &progress_path,
                &progress_name,
                "progress",
                received,
                None,
                None,
            );
        },
    )
    .await;
    state.browse_downloads.lock().remove(&control_key);

    let bytes = match bytes {
        Ok(bytes) => bytes,
        Err(e) => {
            let _ = tokio::fs::remove_file(&temp).await;
            emit_browse_download(
                app,
                peer_id,
                share_id,
                path_in_share,
                file_name,
                "error",
                0,
                None,
                Some(&e),
            );
            return Err(e);
        }
    };
    if existed_before {
        let after = crate::mirror::writeback::local_snapshot(&target);
        if after != before {
            let _ = tokio::fs::remove_file(&temp).await;
            return Err("本地工作副本在刷新期间被修改；已保留本地内容，未覆盖".into());
        }
    }
    crate::mirror::replace_file_in_place(&temp, &target).await?;
    // 保护点是写回登记；这里记账只是让 sweep 对 `work` 顶层目录有一个本地时间参照。
    crate::mirror::note_placed(&work_root, b"work-copy");
    let dest = target.to_string_lossy().into_owned();
    emit_browse_download(
        app,
        peer_id,
        share_id,
        path_in_share,
        file_name,
        "done",
        bytes,
        Some(&dest),
        None,
    );
    info!(target = %dest, bytes, "peer file staged for open (stable work copy)");
    Ok(crate::mirror::PlacedItem {
        path: target,
        size,
        mtime,
        mtime_ms,
        rev,
        is_dir: false,
    })
}

/// 写回失败的档位：自动任务据此决定"重试 / 等用户处理 / 不再跟"。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WritebackFailureKind {
    /// 对端在打开后变了（或目标变成目录）：自动任务不要再试，等用户「强制写回」。
    Conflict,
    /// 这一份本地副本/路径已经不可用：自动任务直接丢掉跟踪。
    Gone,
    /// 同项已有一条写回在跑：稍后再试，不报错给用户。
    Busy,
    /// 网络/对端暂时不可用等：自动任务退避重试。
    Failed,
}

#[derive(Debug)]
pub(crate) struct WritebackFailure {
    pub(crate) kind: WritebackFailureKind,
    pub(crate) message: String,
}

impl WritebackFailure {
    fn conflict(message: impl Into<String>) -> Self {
        Self {
            kind: WritebackFailureKind::Conflict,
            message: message.into(),
        }
    }
    fn gone(message: impl Into<String>) -> Self {
        Self {
            kind: WritebackFailureKind::Gone,
            message: message.into(),
        }
    }
    fn busy(message: impl Into<String>) -> Self {
        Self {
            kind: WritebackFailureKind::Busy,
            message: message.into(),
        }
    }
    fn failed(message: impl Into<String>) -> Self {
        Self {
            kind: WritebackFailureKind::Failed,
            message: message.into(),
        }
    }
}

/// 写回目标：普通项按远端相对路径拆父目录 + 原名；单文件共享项根（`path == ""`）
/// 没有父目录，上传目标就是共享根文件本身，名字取本地工作副本的文件名。
fn writeback_target(
    remote_path: &str,
    opened: &crate::mirror::writeback::OpenedCopy,
) -> Result<(String, String), WritebackFailure> {
    if remote_path.is_empty() {
        let name = opened
            .local
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.is_empty())
            .ok_or_else(|| WritebackFailure::gone("本地工作副本没有文件名"))?;
        Ok((String::new(), name))
    } else {
        crate::mirror::writeback::remote_target(remote_path).map_err(WritebackFailure::gone)
    }
}

/// 把「打开」得到的本地副本写回对端原来的那一项（**覆盖原文件**）。
///
/// 自动轮询与右键菜单共用这一条：
/// 1. 从 `mirror::writeback` 找回打开时登记的本地副本与**对端元数据快照**；副本被回收、
///    被删、或路径已被另一项复用都会拒绝（不猜）。
/// 2. 重新问一次对端这一项的大小/时间戳：和打开时不一致 = 对端已经改过，拒绝写回，
///    避免把别人的改动盖掉；用户明确点「强制写回」时跳过这项核对（目录仍然拒绝）。
/// 3. 走现有的「上传到共享项」链路（单文件、同名覆盖、断点续传）；它是唯一有权把字节写进
///    对端真实磁盘的入口。上传源在镜像根里，清单那两道"镜像/数据目录不能推送"的闸门对这
///    一份登记过的副本放行；其它任何路径仍然拒绝。
/// 4. **等这一批真的走完**（最多 30 分钟；通知卡能取消）。成功后才把对端新元数据与"上传
///    时那一份本地快照"写回登记：这样重复编辑可以继续写，而写回期间又被改过的本地副本
///    仍会被识别为"有未写回修改"，不会在重新打开时被静默覆盖。
///
/// 单文件共享项（`path == ""`）也走这条路：上传目标用 `dest.path == ""` 表示“共享根
/// 就是那个文件”，接收端整份原子替换；清单名取本地工作副本的文件名，条件提交仍然绑定
/// 到这一项。
pub(crate) async fn perform_writeback(
    state: Arc<AppState>,
    peer_id: String,
    share_id: String,
    path_in_share: String,
    share_name: Option<String>,
    force: bool,
    silent: bool,
) -> Result<(), WritebackFailure> {
    ensure_online(&state).map_err(WritebackFailure::failed)?;
    if !crate::ids::is_segment(&peer_id) {
        return Err(WritebackFailure::gone("设备 id 不合法"));
    }
    if !crate::ids::is_segment(&share_id) {
        return Err(WritebackFailure::gone("共享项 id 不合法"));
    }
    if !crate::server::safe_relative_share_path(&path_in_share) {
        return Err(WritebackFailure::gone("路径不合法"));
    }
    let remote_path = path_in_share
        .replace('\\', "/")
        .trim_matches('/')
        .to_string();
    let opened = crate::mirror::writeback::find_opened(&peer_id, &share_id, &remote_path)
        .ok_or_else(|| {
            WritebackFailure::gone(
                "这个文件还没有通过「打开」建立本地副本（或副本已被回收）；请重新打开后再写回",
            )
        })?;
    let (parent, name) = writeback_target(&remote_path, &opened)?;
    let share_name = share_name.unwrap_or_else(|| name.clone());
    // 同项只跑一条：两条上传同时写同一个远端文件，最后谁赢看运气。
    let _flight = crate::mirror::writeback::begin_writeback(&peer_id, &share_id, &remote_path)
        .ok_or_else(|| WritebackFailure::busy("这个文件正在写回，请等这一条结束"))?;

    // 冲突判据用**打开那一刻**的远端 rev。`force` 是用户明确点的「强制写回」：跳过前置
    // 核对，接收端也不会做条件提交；仍然要求对端这一项不是目录。
    let (base, token) = peer_fs::coords(&state, &peer_id).map_err(WritebackFailure::failed)?;
    let client =
        peer_fs::client_for(state.as_ref(), &peer_id).map_err(WritebackFailure::failed)?;
    let pre = peer_fs::probe_entry(&client, &base, &token, &share_id, &remote_path).await;
    let mut base_rev = opened.rev.clone();
    match &pre {
        Ok(Some(meta)) if meta.is_dir => {
            return Err(WritebackFailure::conflict("对端这一项是目录，不能写回"));
        }
        // 单文件共享项根问不到（`/stat` 404）：文件已被删除或改名。旧对端没有 `/stat`
        // 也会走到这里，但它同样没有上传路由；按冲突停下，别让自动任务无限重试。
        Ok(None) if remote_path.is_empty() && !force => {
            return Err(WritebackFailure::conflict(
                "对端共享根文件已被删除或改名；本次没有写回",
            ));
        }
        Ok(Some(meta)) if !force => {
            let same = match (opened.rev.as_deref(), meta.rev.as_deref()) {
                (Some(before), Some(now)) => before == now,
                // 老对端/当时没问到 rev：退回大小 + 毫秒时间戳。
                _ => {
                    opened.size.map_or(true, |before| before == meta.size)
                        && opened.mtime_ms.map_or(true, |before| {
                            meta.mtime_ms.map_or(true, |now| before == now)
                        })
                }
            };
            if !same {
                return Err(WritebackFailure::conflict(
                    "对端文件在打开后已变化；为避免覆盖对方的改动，本次没有写回。要用本地副本强制覆盖，请用「强制写回」",
                ));
            }
            if base_rev.is_none() {
                base_rev = meta.rev.clone();
            }
        }
        Ok(_) => {}
        Err(e) if !force => return Err(WritebackFailure::failed(e)),
        Err(_) => {} // 强制写回不等探测结果；真正的写入失败会由上传批次报出来
    }

    // 上传的是**发起这一刻的稳定快照**，不是编辑器还在写的原路径：否则读块期间用户
    // 再保存一次，对端会收到一份半新半旧的文件。基线仍取原文件的快照（不是副本的
    // 复制时间），这样传输期间的新编辑会被下一轮识别成“还没写回”。
    let local_for_stage = opened.local.clone();
    let (snapshot, uploaded_local) =
        tokio::task::spawn_blocking(move || {
            crate::mirror::writeback::stage_snapshot(&local_for_stage)
        })
        .await
        .map_err(|e| WritebackFailure::failed(format!("写回快照任务失败: {e}")))?
        .map_err(WritebackFailure::failed)?;
    /// 无论成功/失败/提前返回，都清掉 staging 槽。
    struct StagingGuard(PathBuf);
    impl Drop for StagingGuard {
        fn drop(&mut self) {
            crate::mirror::writeback::cleanup_staging(&self.0);
        }
    }
    let _staging = StagingGuard(snapshot.clone());

    let (base_rev, expect_path) = if force {
        (None, None)
    } else {
        // 条件绑定的是**清单路径**（= 这次上传里那个文件名），不是共享项内的完整路径：
        // 接收端按 `expect_path` 找清单里唯一那一项，落点由 `dest.path` 决定。
        let expect = base_rev.as_ref().map(|_| name.clone());
        (base_rev, expect)
    };
    let dest = transfer::UploadDest {
        share_id: share_id.clone(),
        path: parent,
        share_name,
        silent,
        base_rev,
        expect_path,
    };
    let batch = transfer::upload_to_share_from_mirror(
        state.clone(),
        peer_id.clone(),
        dest.clone(),
        snapshot,
        name,
    )
    .await
    .map_err(WritebackFailure::failed)?;

    // 等这一批走到终态：界面那张通知卡仍是唯一进度来源；这里只负责"真的写完了没有"。
    // 成功才重设基线；失败/取消/拒绝都保留旧登记，用户可以再点一次。
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30 * 60);
    let view = loop {
        if let Some(view) = state.push.batch_snapshot(&batch.batch_id) {
            if view.waiting == 0 {
                break view;
            }
        } else {
            return Err(WritebackFailure::failed(
                "写回批次状态丢失；请到会话通知里确认结果",
            ));
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(WritebackFailure::failed(
                "等待对端完成写入超时（30 分钟）；请到会话通知里取消或重试",
            ));
        }
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    };
    if view.failed > 0 || view.done == 0 {
        let reason = view
            .targets
            .iter()
            .find(|target| target.state != "done")
            .and_then(|target| target.error.clone())
            .unwrap_or_else(|| "对端未完成写入".to_string());
        // 接收端的条件提交拒绝会带统一标记；没有标记也可能是在传输期间目标被改
        // 导致它最终失败 —— 用一次探测把“确实是版本冲突”与“网络/磁盘失败”分开。
        if reason.contains(crate::mirror::writeback::CONFLICT_MARKER) {
            return Err(WritebackFailure::conflict(reason));
        }
        if !force {
            if let Ok(Some(meta)) = peer_fs::probe_entry(
                &client,
                &base,
                &token,
                &share_id,
                &remote_path,
            )
            .await
            {
                if let (Some(before), Some(now)) =
                    (dest.base_rev.as_deref(), meta.rev.as_deref())
                {
                    if before != now {
                        return Err(WritebackFailure::conflict(
                            "对端文件在写回期间已变化；本次没有覆盖，请重新打开或强制写回",
                        ));
                    }
                }
            }
        }
        return Err(WritebackFailure::failed(reason));
    }

    // 成功：对端的 rev 已经变了。拿新值当下一轮的冲突基线；问不到就删登记（下一次重新打开）。
    let fresh = peer_fs::probe_entry(&client, &base, &token, &share_id, &remote_path)
        .await
        .ok()
        .flatten();
    match fresh {
        Some(meta) if !meta.is_dir => crate::mirror::writeback::settle_opened(
            &peer_id,
            &share_id,
            &remote_path,
            meta.rev.clone(),
            Some(meta.size),
            meta.mtime_ms,
            uploaded_local.0,
            uploaded_local.1,
        ),
        _ => {
            // 写回已经成功，只是这次探测没回来：保留登记，把本地基线更新成上传快照，
            // rev 留空让自动任务在链路恢复后重新探测。不要 `forget` —— 那会让用户
            // 正在编辑的本地副本失去跟踪。
            crate::mirror::writeback::settle_opened(
                &peer_id,
                &share_id,
                &remote_path,
                None,
                None,
                None,
                uploaded_local.0,
                uploaded_local.1,
            );
        }
    }
    Ok(())
}

/// 手动写回命令（右键「强制写回」）。核心见 [`perform_writeback`]。
#[tauri::command]
async fn writeback_peer_file(
    peer_id: String,
    share_id: String,
    path_in_share: String,
    share_name: Option<String>,
    force: Option<bool>,
    state: State<'_, Arc<AppState>>,
) -> Result<(), String> {
    perform_writeback(
        state.inner().clone(),
        peer_id,
        share_id,
        path_in_share,
        share_name,
        force.unwrap_or(false),
        false,
    )
    .await
    .map_err(|failure| failure.message)
}

// ---------------------------------------------------------------------------
// 共享项回收站（**只登记为本机 Tauri 命令**：不上传、不同步、没有 HTTP/WebDAV/WS 路由）
// ---------------------------------------------------------------------------

/// `share_trash_list` 的同步核心（命令只解 `State`；测试直接驱动这一段）。
///
/// 每个共享项根的 `share_exists / share_available` 与 canonicalize 结果只算一次，
/// 复用于该共享项下的全部条目（避免条目多时逐条 canonicalize 造成卡顿）。
fn build_share_trash_list(
    state: &AppState,
    share_id: Option<String>,
    rel_path: Option<String>,
) -> crate::share::trash::TrashList {
    use crate::share::trash::{TrashFilter, TrashItem, TrashLimits, TrashList};

    struct ShareRootState {
        root: PathBuf,
        parent_available: bool,
        canon_dir: Option<PathBuf>,
    }

    let (limits, share_states) = {
        let config = state.config.lock();
        let share_states: std::collections::HashMap<String, ShareRootState> = config
            .shares
            .iter()
            .map(|s| {
                let canon_dir = std::fs::canonicalize(&s.path)
                    .ok()
                    .filter(|p| p.is_dir());
                (
                    s.id.clone(),
                    ShareRootState {
                        parent_available: s.path.parent().map_or(false, |p| p.is_dir()),
                        canon_dir,
                        root: s.path.clone(),
                    },
                )
            })
            .collect();
        (TrashLimits::from_config(&config), share_states)
    };
    let now = crate::chat::now_ms() as i64;
    // 共享项用量：该共享项的全部条目（不受 relPath 过滤影响）。
    let (share_bytes, share_count) = if let Some(sid) = &share_id {
        let filter = TrashFilter {
            share_id: Some(sid.clone()),
            rel_path: None,
        };
        let (_, bytes, count) = state.trash.list(&filter, &limits, now);
        (Some(bytes), Some(count))
    } else {
        (None, None)
    };
    let filter = TrashFilter {
        share_id: share_id.clone(),
        rel_path,
    };
    let (entries, total_bytes, total_count) = state.trash.list(&filter, &limits, now);
    let items: Vec<TrashItem> = entries
        .into_iter()
        .map(|entry| {
            let share_state = share_states.get(&entry.share_id);
            let share_exists = share_state.is_some();
            let rel_is_empty = entry.rel_path.is_empty();
            let rel = crate::server::normalized_share_path(&entry.rel_path);
            let share_available = share_state.map_or(false, |info| {
                if rel_is_empty {
                    info.parent_available
                } else {
                    info.canon_dir.is_some()
                }
            });
            let target_exists = if share_available {
                if let Some(info) = share_state {
                    if rel_is_empty {
                        info.root.exists()
                    } else if !crate::server::safe_relative_share_path(&rel) || rel.is_empty() {
                        false
                    } else if let Some(root_canon) = &info.canon_dir {
                        let mut target = root_canon.clone();
                        for part in rel.split('/') {
                            target.push(part);
                        }
                        std::fs::symlink_metadata(&target).is_ok()
                    } else {
                        false
                    }
                } else {
                    false
                }
            } else {
                false
            };
            let payload_path = state
                .trash
                .payload_path(&entry)
                .to_string_lossy()
                .to_string();
            TrashItem {
                entry,
                share_exists,
                share_available,
                target_exists,
                payload_path,
            }
        })
        .collect();
    TrashList {
        entries: items,
        total_bytes,
        total_count,
        share_bytes,
        share_count,
        max_bytes: limits.max_bytes,
        max_entries: limits.max_entries,
        retention_days: limits.retention_days,
        enabled: limits.enabled,
    }
}

/// 列出共享项回收站。`share_id` / `rel_path` 可选过滤（后者精确匹配共享项内相对路径）。
#[tauri::command]
async fn share_trash_list(
    share_id: Option<String>,
    rel_path: Option<String>,
    state: State<'_, Arc<AppState>>,
) -> Result<crate::share::trash::TrashList, String> {
    let share_id = share_id.filter(|s| !s.is_empty());
    let rel_path = rel_path.filter(|s| !s.is_empty());
    if let Some(sid) = &share_id {
        if !crate::ids::is_segment(sid) {
            return Err("共享项 id 不合法".to_string());
        }
    }
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        build_share_trash_list(&state, share_id, rel_path)
    })
    .await
    .map_err(|e| format!("读取回收站失败：{e}"))
}

/// 本机删除前的探测：大小、是否放得下、是否会留快照（确认框提前提示用）。
#[tauri::command]
async fn share_trash_probe(
    share_id: String,
    path_in_share: String,
    state: State<'_, Arc<AppState>>,
) -> Result<crate::share::trash::TrashProbe, String> {
    if !crate::ids::is_segment(&share_id) {
        return Err("共享项 id 不合法".to_string());
    }
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        crate::share::trash::probe_share_target(&state, &share_id, &path_in_share)
    })
    .await
    .map_err(|e| format!("探测失败：{e}"))?
}

/// 恢复一条快照到原位置。原位置已存在且未带 `overwrite` 时返回冲突，让前端确认后重试。
#[tauri::command]
async fn share_trash_restore(
    id: String,
    overwrite: Option<bool>,
    state: State<'_, Arc<AppState>>,
) -> Result<crate::share::trash::RestoreOutcome, String> {
    share_trash_restore_impl(state.inner(), id, overwrite.unwrap_or(false)).await
}

/// `share_trash_restore` 的实现（命令只解 `State`；集成测试直接驱动这一段）。
pub(crate) async fn share_trash_restore_impl(
    state: &Arc<AppState>,
    id: String,
    overwrite: bool,
) -> Result<crate::share::trash::RestoreOutcome, String> {
    let state = state.clone();
    tauri::async_runtime::spawn_blocking(move || {
        use crate::share::trash::{RestoreContext, RestoreOutcome, TrashLimits};
        let entry = state
            .trash
            .get(&id)
            .ok_or_else(|| "回收站条目不存在".to_string())?;
        let (share_root, share_name, local_id, local_name, limits) = {
            let config = state.config.lock();
            let share = config
                .shares
                .iter()
                .find(|s| s.id == entry.share_id)
                .ok_or_else(|| "共享项已移除，只能另存为".to_string())?;
            (
                share.path.clone(),
                share.name.clone(),
                config.device_id.clone(),
                config.device_name.clone(),
                TrashLimits::from_config(&config),
            )
        };
        let ctx = RestoreContext {
            share_root,
            share_name,
            actor_id: local_id.clone(),
            actor_name: local_name.clone(),
            limits,
            now: crate::chat::now_ms() as i64,
        };
        let outcome = state.trash.restore(&id, overwrite, &ctx)?;
        if let RestoreOutcome::Restored { .. } = &outcome {
            // 恢复成功后在更新记录追加一条本地 `restored`（watcher 也会看到文件回来）。
            state.history.record_local(
                &entry.share_id,
                &entry.rel_path,
                "restored",
                Some(entry.size),
                entry.is_dir,
                &local_id,
                &local_name,
            );
        }
        Ok(outcome)
    })
    .await
    .map_err(|e| format!("恢复失败：{e}"))?
}

/// 删除回收站里的一条快照。
#[tauri::command]
async fn share_trash_delete(id: String, state: State<'_, Arc<AppState>>) -> Result<(), String> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || state.trash.delete_entry(&id))
        .await
        .map_err(|e| format!("删除失败：{e}"))?
}

/// 清空回收站（`share_id = None` 清全部；否则只清该共享项）。
#[tauri::command]
async fn share_trash_clear(
    share_id: Option<String>,
    state: State<'_, Arc<AppState>>,
) -> Result<usize, String> {
    let share_id = share_id.filter(|s| !s.is_empty());
    if let Some(sid) = &share_id {
        if !crate::ids::is_segment(sid) {
            return Err("共享项 id 不合法".to_string());
        }
    }
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || state.trash.clear(share_id.as_deref()))
        .await
        .map_err(|e| format!("清空失败：{e}"))?
}

/// 「另存为」：把快照内容复制到用户选择的路径（文件给完整目标文件路径；目录给目标父目录），
/// 成功后保留回收站条目。
#[tauri::command]
async fn share_trash_export(
    id: String,
    dest: String,
    state: State<'_, Arc<AppState>>,
) -> Result<String, String> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        state.trash.export_copy(&id, Path::new(&dest))
    })
    .await
    .map_err(|e| format!("另存失败：{e}"))?
}

/// 移动端「另存到手机」：把目录快照打包成数据目录下的 ZIP，交给 `save_file_to_phone`。
#[tauri::command]
async fn share_trash_export_zip(
    id: String,
    state: State<'_, Arc<AppState>>,
) -> Result<String, String> {
    let state = state.inner().clone();
    let entry = state
        .trash
        .get(&id)
        .ok_or_else(|| "回收站条目不存在".to_string())?;
    let raw_name = entry
        .rel_path
        .rsplit('/')
        .next()
        .filter(|n| !n.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| {
            if entry.share_name.trim().is_empty() {
                "共享项".to_string()
            } else {
                entry.share_name.clone()
            }
        });
    let safe: String = raw_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ' ') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let safe = safe.trim().trim_matches('.').to_string();
    let stem = if safe.is_empty() {
        "share-trash".to_string()
    } else {
        safe
    };
    let short = &id[..id.len().min(8)];
    let out = state
        .trash
        .root()
        .join("export")
        .join(format!("{stem}-{short}.zip"));
    state.trash.export_zip(&id, &out).await
}

/// 读取共享项的更新记录。
///
/// - `peer_id = None`：本机共享项，直接读共享项设备（本机）的历史。
/// - `peer_id = Some`：对端共享项，向共享项设备查询；`mine` 由对方按本次调用方算好。
#[tauri::command]
async fn share_update_history(
    peer_id: Option<String>,
    share_id: String,
    path_in_share: String,
    is_dir: Option<bool>,
    limit: Option<usize>,
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<crate::share::history::HistoryView>, String> {
    if !crate::ids::is_segment(&share_id) {
        return Err("共享项 id 不合法".to_string());
    }
    if !crate::server::safe_relative_share_path(&path_in_share) {
        return Err("路径不合法".to_string());
    }
    let is_dir = is_dir.unwrap_or(false);
    let limit = limit
        .unwrap_or(200)
        .clamp(1, crate::share::history::MAX_QUERY_LIMIT);
    if let Some(peer_id) = peer_id {
        if !crate::ids::is_segment(&peer_id) {
            return Err("设备 id 不合法".to_string());
        }
        let (base, token) = peer_fs::coords(&state, &peer_id)?;
        let client = peer_fs::client_for(state.as_ref(), &peer_id)?;
        return peer_fs::fetch_history(
            &client,
            &base,
            &token,
            &share_id,
            &path_in_share,
            is_dir,
            limit,
        )
        .await;
    }
    let exists = state
        .config
        .lock()
        .shares
        .iter()
        .any(|share| share.id == share_id);
    if !exists {
        return Err("共享项不存在".to_string());
    }
    let entries = if is_dir {
        state.history.query_dir(&share_id, &path_in_share, limit)
    } else {
        state.history.query_file(&share_id, &path_in_share, limit)
    };
    Ok(entries
        .iter()
        .map(|entry| crate::share::history::HistoryView::from_entry(entry, state.own_id()))
        .collect())
}

/// 暂停 / 继续一次「浏览」下载（界面点那一圈进度环）。
///
/// `true` = 找到了正在跑的那条命令并改了闸门；`false` = 它已经结束（完成 / 失败 / 界面
/// 丢过状态再点）。暂停只让流在下一块之后停住，**不删除 `.orbdrop-part`、不重置 offset**，
/// 继续就是同一条命令往下跑。
#[tauri::command]
async fn set_browse_download_paused(
    peer_id: String,
    share_id: String,
    path_in_share: String,
    paused: bool,
    state: State<'_, Arc<AppState>>,
) -> Result<bool, String> {
    let key = crate::transfer::browse_dl::key(&peer_id, &share_id, &path_in_share);
    let control = state.browse_downloads.lock().get(&key).cloned();
    match control {
        Some(control) => {
            control.set_paused(paused);
            Ok(true)
        }
        None => Ok(false),
    }
}

/// 把对端共享项里的一个文件**流式**写到 `target`：先写 `<name>.orbdrop-part`、写完再原子改名。
///
/// 为什么不是"`resp.bytes()` 读到内存再写盘"（曾经就是这么写的）：一个 4GB 的蓝光原盘就是
/// 4GB 常驻内存，内存不够时表现为"下载失败"甚至进程被杀。现在按 `peer_fs::READ_CHUNK`
/// （4MB，与镜像水合同一条粒度）一段段要、顺着写，内存只与一块挂钩。
///
/// 返回落盘的字节数。失败时**不留残骸**：`.part` 会被删掉（这条路上没有续传记录，
/// 留着一个"半成品"只会在下载目录里堆着）。
///
/// `pub`：它被集成测试直接调（这条路上过"整份进内存"的坑，得有东西钉着）。
pub async fn stream_peer_file(
    client: &reqwest::Client,
    file: &peer_fs::PeerFile,
    target: &std::path::Path,
) -> Result<u64, String> {
    stream_peer_file_with_progress(client, file, target, None, |_| {}).await
}

/// 浏览下载的进度节流：与推送那条路同一个 200ms（`REPORT_INTERVAL`）—— 一个 GB 级
/// 文件按 4MB 一块会到每秒上千块，不节流的话事件会把 WebView 压满，界面反而卡。
const DOWNLOAD_PROGRESS_INTERVAL: std::time::Duration = std::time::Duration::from_millis(200);

/// 与 [`stream_peer_file`] 同一条流，只是每收一段把**已落盘字节数**交给 `on_progress`。
///
/// 回调只拿到字节数，不认识设备/共享项：调用方（`download_from_peer`）把它拼成
/// `browse://download` 事件。这样这条流本身仍可被测试直接调，不依赖 Tauri。
async fn stream_peer_file_with_progress<F>(
    client: &reqwest::Client,
    file: &peer_fs::PeerFile,
    target: &std::path::Path,
    control: Option<&crate::transfer::browse_dl::DownloadControl>,
    on_progress: F,
) -> Result<u64, String>
where
    F: Fn(u64) + Send,
{
    if let Some(parent) = target.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| format!("建目录失败: {e}"))?;
    }
    let part = target.with_file_name(format!(
        "{}.orbdrop-part",
        target
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "download".into())
    ));
    let mut out = match tokio::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&part)
        .await
    {
        Ok(f) => f,
        Err(e) => return Err(format!("建临时文件失败: {e}")),
    };

    let mut offset: u64 = 0;
    let mut last_report: Option<std::time::Instant> = None;
    let mut result: Result<(), String> = Ok(());
    {
        use tokio::io::AsyncWriteExt as _;
        loop {
            // 界面点了暂停就停在这里：不丢 `.orbdrop-part`、也不动已写字节，继续后
            // 从当前 `offset` 接着要下一块。
            if let Some(control) = control {
                control.wait_if_paused().await;
            }
            let want = peer_fs::READ_CHUNK;
            match peer_fs::fetch_file_range(client, file, offset, want).await {
                Ok(bytes) => {
                    if bytes.is_empty() {
                        break;
                    }
                    if let Err(e) = out.write_all(&bytes).await {
                        result = Err(format!("写入失败: {e}"));
                        break;
                    }
                    offset += bytes.len() as u64;
                    // 进度按时间节流；第一条（`last_report == None`）一定发，界面点下去马上
                    // 能看到那一行在动。终局的字节数由调用方在落盘/改名之后单独发。
                    let now = std::time::Instant::now();
                    if last_report.map_or(true, |t| {
                        now.duration_since(t) >= DOWNLOAD_PROGRESS_INTERVAL
                    }) {
                        last_report = Some(now);
                        on_progress(offset);
                    }
                    // 短读 = 到文件末尾（服务端按 `len` 截断，见 `peer_fs::fetch_file_range`）。
                    if (bytes.len() as u64) < want {
                        break;
                    }
                }
                Err(e) => {
                    result = Err(e);
                    break;
                }
            }
        }
        if result.is_ok() {
            if let Err(e) = out.flush().await {
                result = Err(format!("落盘失败: {e}"));
            } else if let Err(e) = out.sync_all().await {
                result = Err(format!("落盘失败: {e}"));
            }
        }
    }
    drop(out);

    if let Err(e) = result {
        let _ = tokio::fs::remove_file(&part).await;
        return Err(e);
    }
    if let Err(e) = tokio::fs::rename(&part, target).await {
        // 改名失败同样要清残骸：目标被别的进程占着（Windows 上很常见）或目标是个目录时
        // 都会走到这里，而这之后没人再管这个 `.orbdrop-part` 了 —— 留着它只会在下载目录里
        // 越积越多（文件已经收全但顶着临时名，用户看不见、也不会去删）。
        let _ = tokio::fs::remove_file(&part).await;
        return Err(format!("改名失败: {e}"));
    }
    Ok(offset)
}

/// 返回落盘路径；**用户在保存框里取消时返回 `None`**（「每次选择位置」那一档，见
/// `download_from_peer`）。与那条命令是同一套口径 —— 同一个设置、同一个行为。
#[tauri::command]
async fn download_file(
    share_id: String,
    path_in_share: String,
    state: State<'_, Arc<AppState>>,
    app: AppHandle,
) -> Result<Option<String>, String> {
    let (share, download_dir, mode) = {
        let config = state.config.lock();
        let share = config
            .shares
            .iter()
            .find(|s| s.id == share_id)
            .ok_or_else(|| format!("共享项不存在: {share_id}"))?
            .clone();
        (share, config.download_dir.clone(), config::clamp_download_mode(config.download_mode))
    };

    // 空路径（或只有目录）时退成**共享项自己的名字**：那正是"共享项根就是一个文件"那一档，
    // 旧写法退成 "download" —— 扩展名都没了，用户拿到一个打不开的文件。
    let raw_name = Path::new(&path_in_share)
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| share.name.clone());
    let file_name = safe_download_name(&raw_name)?;

    let target_dir = match mode {
        DownloadMode::AskEachTime => {
            use tauri_plugin_dialog::DialogExt;
            match app
                .dialog()
                .file()
                .set_file_name(&file_name)
                .blocking_save_file()
                .map(|p| PathBuf::from(p.to_string()))
            {
                Some(p) => p,
                // 取消 = 不落盘（见 `download_from_peer`：同一个口径）。
                None => return Ok(None),
            }
        }
        DownloadMode::Direct => config::unique_path(&download_dir, &file_name),
    };
    if mode == DownloadMode::Direct && target_dir.parent() != Some(download_dir.as_path()) {
        return Err("下载落点不在下载目录内".to_string());
    }

    let port = state.server_port.load(std::sync::atomic::Ordering::SeqCst);
    if port == 0 {
        return Err("HTTP 服务未运行".into());
    }

    let url = format!(
        "http://127.0.0.1:{port}/file?share={share_id}&path={}",
        urlencode(&path_in_share)
    );

    let resp = reqwest::get(&url).await.map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("下载失败: HTTP {}", resp.status()));
    }
    let bytes = resp.bytes().await.map_err(|e| e.to_string())?;
    if let Some(parent) = target_dir.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| e.to_string())?;
    }
    tokio::fs::write(&target_dir, &bytes)
        .await
        .map_err(|e| e.to_string())?;
    state.inbox.record_file(
        &target_dir,
        target_dir.parent().unwrap_or(Path::new("")),
        "",
        "",
        &format!("local-{}", uuid::Uuid::new_v4()),
        "local-share",
    );
    info!(target = %target_dir.display(), "file downloaded");
    Ok(Some(target_dir.to_string_lossy().to_string()))
}

/// 下载一份副本并在文件管理器里高亮它；用户在保存框里取消 → `None`（什么都不做）。
#[tauri::command]
async fn download_and_open(
    share_id: String,
    path_in_share: String,
    state: State<'_, Arc<AppState>>,
    app: AppHandle,
) -> Result<Option<String>, String> {
    let Some(path) = download_file(share_id, path_in_share, state, app.clone()).await? else {
        return Ok(None);
    };
    if let Err(e) = app.opener().reveal_item_in_dir(&path) {
        error!("Failed to reveal item: {e}");
    }
    Ok(Some(path))
}

/// 用系统默认方式打开一个路径：目录就落在文件管理器里。收完推送那条通知上的「打开目录」
/// 走这里（`dest` 是落盘那层 `<落盘目录>/<发送方名>`，是个目录）。
///
/// 路径已被移走/删掉时 `open_path` 会真的报错（先做一次 `metadata()` 探活）—— 不当成
/// 静默成功：界面要据此把那条通知**留住**，否则"东西落在哪"就随着气泡一起没了。
///
/// 不用 `reveal_item_in_dir`：那是"在父目录里高亮这一项"（还要再点一下才进去），
/// 而这里按的就是"打开目录"。
///
/// 移动端是**另一份定义**（下面那一条）：收件落在应用私有目录里，`file://` 递不出去
/// （安卓 7 起直接抛 `FileUriExposedException`），那边要的是 FileProvider 的 `content://`，
/// 而且 `.apk` 还得落到系统安装器上（F-109）。
///
/// `name` = 界面上的显示名（会话里那张图的名字）：会话图片要先解封装、按它给副本起名，
/// 见 [`open_target`]。
#[cfg(not(mobile))]
#[tauri::command]
async fn open_path(path: String, name: Option<String>, app: AppHandle) -> Result<(), String> {
    let target = open_target(path, name, &app).await?;
    app.opener()
        .open_path(target.to_string_lossy().into_owned(), None::<&str>)
        .map_err(|e| e.to_string())
}

/// 交给系统之前先处理掉会话图片的那层封装（见 `export::prepare_open`）：`chat-vault/blobs/
/// <id>.bin` 直接递出去只会得到一个打不开的 `.bin`。副本落在应用缓存目录 —— 系统程序可能
/// 在命令返回之后才去读它，不能像「保存到手机」那样用完就删。普通文件/目录原样返回。
///
/// `name` 缺省时退回路径的文件名（`<id>.bin`）：扩展名仍会被文件头里的真实格式换掉，
/// 只是文件名没那么好认。
async fn open_target(
    path: String,
    name: Option<String>,
    app: &AppHandle,
) -> Result<PathBuf, String> {
    let cache = app
        .path()
        .app_cache_dir()
        .map_err(|e| format!("找不到缓存目录：{e}"))?;
    let temp_root = cache.join("open");
    tauri::async_runtime::spawn_blocking(move || {
        crate::export::prepare_open(Path::new(&path), name.as_deref(), &temp_root)
    })
    .await
    .map_err(|e| format!("打开失败：{e}"))?
}

/// 移动端的 `open_path`（同一条命令；上面那份说明里除了"打开方式"都还适用）。
///
/// `content://`（FileProvider，根声明在 `res/xml/file_paths.xml`）+ 按扩展名给的 MIME：
/// **`.apk` 那一档因此落到系统安装器上 —— 收到 APK 点一下就直接装**（F-109）。
#[cfg(mobile)]
#[tauri::command]
async fn open_path(path: String, name: Option<String>, app: AppHandle) -> Result<(), String> {
    let target = open_target(path, name, &app).await?;
    mobile::open_file(target.to_string_lossy().into_owned()).await
}

/// 安卓：把一份应用私有目录里的文件复制进系统共享存储（相册 / 音乐 / 下载），让别的应用
/// 看得见它 —— 收件里的图片/视频「只能在本应用里看」的那一档就是它解决的。
///
/// Android 10+ 直接写 MediaStore（`Pictures|Movies|Music|Download` 下的 `OrbDrop/`，
/// 重名排成 `名字 (1).ext`），不需要任何权限；9 及以下开系统的「保存到」对话框（SAF），
/// 用户取消回 `{saved:false}`（**不是错误**）。`name` 是界面上的显示名（会话图片的路径是
/// `chat-vault/blobs/<id>.bin`，不能用它当名字）。机制与取舍见 `mobile::save_file_to_phone`
/// 与 `ExportFilePlugin.kt`。
#[cfg(mobile)]
#[tauri::command]
async fn save_file_to_phone(
    path: String,
    name: Option<String>,
    app: AppHandle,
) -> Result<mobile::SavedFile, String> {
    let cache_root = app.path().app_cache_dir().ok();
    mobile::save_file_to_phone(path, name, cache_root).await
}

/// 安卓：把输入法剪贴板塞进输入框的那个图片 URI（`content://`）拷成一份暂存文件，
/// 返回它的路径与字节数。
///
/// `content://` 在 WebView 的 JS 里读不出来（它属于 ContentResolver），而会话里发图片走的是
/// 推送 —— 推送只认本机真实路径。所以这一跳必须回原生，见 `mobile::resolve_image_uri`。
#[cfg(mobile)]
#[tauri::command]
async fn resolve_image_uri(uri: String) -> Result<mobile::PickedImage, String> {
    mobile::resolve_image_uri(uri).await
}

/// 安卓：开一次系统选择器（图片 / 文件，可多选），把选中的几项拷成应用缓存里的暂存文件，
/// 返回它们的路径 / 真实名字 / 大小。
///
/// 桌面端那颗「＋」开的是自绘的本机文件浏览器（`fs_browse` 那几条命令只在桌面端登记），安卓上
/// 没有对等物：分区存储下非媒体文件拿不到可读路径，只能走 SAF 的 URI 读授权 —— 而推送与
/// 会话图片都只认本机真实路径，所以 URI 必须在原生那一侧换成文件。取消回空表（**不是**错误）。
/// `kind` 多一档 `"folder"`（整棵目录树，见下）；机制与取舍见 `mobile::pick_files`。
#[cfg(mobile)]
#[tauri::command]
async fn pick_files(kind: String) -> Result<Vec<mobile::PickedFile>, String> {
    mobile::pick_files(kind).await
}

/// 安卓：取出系统分享（相册图片 / 文件管理器文件）送进来的 URI，原样拷成应用缓存里的暂存文件。
///
/// 与 `pick_files` 返回同一种 `PickedFile`；分享 URI 的读授权只跟那一次 Intent 走，所以由
/// `MainActivity` 的 `window.__orbdropShare` 通知界面后立刻调用。机制见 `mobile::take_shared_files`。
#[cfg(mobile)]
#[tauri::command]
async fn take_shared_files() -> Result<Vec<mobile::PickedFile>, String> {
    mobile::take_shared_files().await
}

/// 安卓：列出设备上已安装的应用（F-119）—— 会话里那颗「＋」的「应用」那一项就是它。
///
/// 每一项带着自己的 `base.apk` 路径与**拼好并净化过的落盘名**；发送时把两者分别交给
/// `push_paths` 的 `paths` 与 `names`（源文件一个字节都不动，见
/// `transfer::manifest_for_named_paths`）。机制与取舍见 `mobile::list_installed_apps`。
#[cfg(mobile)]
#[tauri::command]
async fn list_installed_apps() -> Result<Vec<mobile::InstalledApp>, String> {
    mobile::list_installed_apps().await
}

/// 安卓：取一个应用的图标（`data:image/png;base64,…`，F-119）—— 表里**每一行**按需取一张。
///
/// 与 `list_installed_apps` 分开是为了"表先出来、图标随后补"：见 `mobile::app_icon`。
#[cfg(mobile)]
#[tauri::command]
async fn app_icon(package_name: String) -> Result<String, String> {
    mobile::app_icon(package_name).await
}

// ---------------------------------------------------------------------------
// 拖拽下载（把树里的任意文件/目录拖到资源管理器里落盘）
// ---------------------------------------------------------------------------

/// 登记一次拖拽意图（界面按下鼠标动起来就调它）。本机共享项当场返回可拖的票据，
/// 对端共享项返回"还在准备"的票据并开始在后台下到暂存目录 ——
/// 拖放循环要跟着按住的主键走，所以下载只能赶在起拖之前先跑起来。
///
/// **保持 async**：对端项要在后台拉元数据/内容，这活儿得在运行时上跑。
#[cfg(desktop)]
#[tauri::command]
async fn prepare_drag_out(
    app: AppHandle,
    req: drag::DragOutRequest,
    state: State<'_, Arc<AppState>>,
) -> Result<drag::DragTicket, String> {
    // 会话里的封装图片要解出来落一份留在缓存里的真实文件（见 `export::prepare_drag_image`）：
    // 原生拖放交出去的是路径，目标程序可能在命令返回之后才去读它。
    let cache = app
        .path()
        .app_cache_dir()
        .map_err(|e| format!("找不到缓存目录：{e}"))?;
    let drag_root = cache.join("drag");
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || state.drag.prepare(&state, &req, &drag_root))
        .await
        .map_err(|e| format!("拖拽准备失败：{e}"))?
}

/// 起拖：等暂存备好后在主线程跑 OLE 拖放（阻塞到用户松手）。返回时拖放已经结束。
#[cfg(desktop)]
#[tauri::command]
async fn start_drag_out(
    app: AppHandle,
    ticket: String,
    state: State<'_, Arc<AppState>>,
) -> Result<(), String> {
    drag::start(app, state.inner().clone(), ticket).await
}

fn urlencode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Server lifecycle
// ---------------------------------------------------------------------------

/// 运行平台（界面据此换文案：资源管理器 / Finder、Ctrl+V / ⌘V、BC 示例路径）。
///
/// 用编译期常量而不是 `navigator.platform`：WebView 在 macOS 上也可以伪装 UA，
/// 而这里要回答的是「这个二进制是为哪个系统编的」，只有 `cfg!` 知道。
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeInfo {
    /// `windows` / `macos` / `linux` / `android` / `ios`
    pub os: &'static str,
    /// `x86_64` / `aarch64` / …
    pub arch: &'static str,
    /// 桌面壳（悬浮球、托盘、原生拖放）还是移动壳。
    pub desktop: bool,
}

#[tauri::command]
fn runtime_info() -> RuntimeInfo {
    RuntimeInfo {
        os: std::env::consts::OS,
        arch: std::env::consts::ARCH,
        desktop: cfg!(desktop),
    }
}

#[tauri::command]
fn get_app_state(state: State<'_, Arc<AppState>>) -> Result<String, String> {
    let s = state.config.lock();
    Ok(format!(
        "device_id={}, peers={}, port={}",
        s.device_id,
        s.peers.len(),
        s.port
    ))
}

// ---------------------------------------------------------------------------
// 悬浮球窗口几何（展开方向 / 夹取）
// ---------------------------------------------------------------------------

/// 悬浮球所在显示器的工作区（物理像素），用于决定面板往哪边展开。
#[cfg(desktop)]
#[tauri::command]
fn orb_screen_metrics(window: WebviewWindow) -> Result<orb_window::ScreenMetrics, String> {
    orb_window::metrics(&window)
}

/// 把悬浮球窗口叫到前台并聚焦（`orb_window::raise`）。
///
/// 全局热键那条路只在"窗口被藏起来/最小化"时才叫回窗口；窗口可见、用户正在别的程序里时
/// 它只发事件。界面在这一次按键要落到会话上时显式要一下前台 —— 不然面板展开了，键盘
/// 还在原来那个程序里（输入区那一下 focus 只是文档内的）。
#[cfg(desktop)]
#[tauri::command]
fn orb_focus(window: WebviewWindow) -> Result<(), String> {
    orb_window::raise(&window)
}

/// 纯托盘模式：把主窗口隐藏到托盘（Windows 托盘仍然常驻）。
///
/// 隐藏期间看门狗不会把窗口误叫回来；托盘菜单/左键、托盘悬停卡片、全局热键与第二份
/// 实例都会通过 `orb_window::raise` 再次显示它（`raise` 会清掉隐藏标记）。
#[cfg(desktop)]
#[tauri::command]
fn hide_to_tray(window: WebviewWindow) -> Result<(), String> {
    orb_window::hide_for_tray(&window)
}

/// 一次性移动 + 缩放悬浮球窗口（物理像素）。
#[cfg(desktop)]
#[tauri::command]
fn orb_set_rect(window: WebviewWindow, x: i32, y: i32, w: i32, h: i32) -> Result<(), String> {
    orb_window::set_rect(&window, orb_window::Rect { x, y, w, h })
}

/// 开始拖动悬浮球窗口：先按按下点校正抓取锚点，再当场把拖动交给 OS。
///
/// 校正与起拖必须在同一次调用里完成（OS 是在起拖那一刻把窗口钉在指针上的，中间多一趟往返，
/// 指针就又走了一段）—— 见 `orb_window::drag_start`。
#[cfg(desktop)]
#[tauri::command]
fn orb_drag_start(window: WebviewWindow, press_x: f64, press_y: f64) -> Result<(), String> {
    orb_window::drag_start(&window, press_x, press_y)
}

/// 鼠标主键是否仍按着：拖动悬浮球时页面收不到 mouseup，贴边落位得靠它等松手。
#[cfg(desktop)]
#[tauri::command]
fn orb_mouse_down() -> bool {
    orb_window::mouse_down()
}

/// 窗口里「吃点击」的那几块（CSS px，窗口左上角为原点）。
///
/// 窗口比看得见的那件东西大一圈（四周是 `--shadow` 的余量），而透明像素在 Windows 上照样算
/// 命中 —— 余量里那一下点击会被我们的窗口吃掉，压在下面的东西收不到。所以由界面报「当前该吃
/// 指针的是哪几个盒子」，后端按指针位置开关整窗的 `WS_EX_TRANSPARENT`（见 `hit_region`）。
#[cfg(desktop)]
#[tauri::command]
fn orb_set_hit_region(
    window: WebviewWindow,
    rects: Vec<hit_region::RegionRect>,
) -> Result<(), String> {
    hit_region::set_region(&window, rects)
}

/// 记录悬浮体**本体中心**（球心 / 卡片白底中心；物理像素）：下次启动复原到同一位置（F-74）。
///
/// 由界面在**几何落定之后**调用（拖动松手 → 吸附判定跑完 → 窗口不再动），见 App.svelte
/// `rememberOrbCenter`；松手那一刻记下的是自由落点，贴边还会再挪一次窗口。位置没变就不落盘。
#[cfg(desktop)]
#[tauri::command]
fn orb_save_center(x: i32, y: i32, state: State<'_, Arc<AppState>>) -> Result<(), String> {
    let mut config = state.config.lock();
    if config.orb_center == Some(OrbPos { x, y }) {
        return Ok(());
    }
    config.orb_center = Some(OrbPos { x, y });
    config::save_config_at(&state.config_path, &config).map_err(|e| e.to_string())
}

/// 启动落位：有记录就回到记录的位置，没记录（首启 / 配置丢了）就放到默认落位。
///
/// 两种都在 `setup` 里做完、赶在首帧之前：窗口是按 tauri.conf 的 `center: true` 建的，
/// 等界面起来再挪会看到球从屏幕中央跳过去。落位之后界面还会对同一个矩形重跑一次吸附
/// 判定，复原贴边形态（吸附幂等，默认落位则因为余量大于阈值而不吸附）。
///
/// 记的是**本体中心**，窗口左上角 = 中心 − `collapsed_center_inset`（跟随形态与 DPI）。
/// 老配置存的是窗口左上角（`orbPos`）：这里顺手换算成本体中心并落盘，迁移只做一次。
#[cfg(desktop)]
fn place_orb_on_startup(app: &AppHandle) {
    let Some(win) = app.get_webview_window("main") else {
        warn!("未找到 main 窗口，跳过悬浮球落位");
        return;
    };
    let (shape, saved) = {
        let state = app.state::<Arc<AppState>>();
        let mut config = state.config.lock();
        let center = match config.orb_center {
            Some(c) => Some(c),
            // 老配置（`orbPos` = 窗口左上角）：换算成本体中心，并当场落盘完成迁移
            None => match config.orb_pos.take() {
                Some(legacy) => {
                    let sf = win.scale_factor().unwrap_or(1.0);
                    let c = config::orb_center_from_legacy(legacy, config.orb_shape, sf);
                    config.orb_center = Some(c);
                    if let Err(e) = config::save_config_at(&state.config_path, &config) {
                        warn!("迁移悬浮球落位（orbPos → orbCenter）落盘失败: {e}");
                    } else {
                        info!(x = c.x, y = c.y, "已把悬浮球落位从窗口左上角迁到本体中心");
                    }
                    Some(c)
                }
                None => None,
            },
        };
        (config.orb_shape, center)
    };
    // 折叠态尺寸先按形态定下来：tauri.conf 里只写了圆球那一档（90×90），圆角矩形悬浮框是
    // 236×162。等界面起来再改尺寸，悬浮框会先以 90×90 露出半张卡再跳大。
    let (width, height) = collapsed_logical(&app.config(), shape);
    if let Err(e) = win.set_size(tauri::LogicalSize::new(width, height)) {
        warn!("按形态设置折叠态窗口尺寸失败: {e}");
    }
    let (x, y) = match saved {
        Some(center) => {
            let sf = win.scale_factor().unwrap_or(1.0);
            let origin = config::orb_window_origin(center, shape, sf);
            // 判活按**窗口左上角**，不能按记下的本体中心：贴边收起时本体大半在屏幕外
            // （1920 屏、贴右的卡片中心在 1961），拿中心当窗口左上角会把合法贴边误判成
            // "上次那块显示器没了"，于是每次重启都退回屏幕中央。
            //
            // 贴边记录的窗口左上角换算出来会比真实窗口更靠屏外（本体偏移与未贴边不同），
            // 但**看得见的那一条**分毫不差：卡片右贴时它正好露出左端 `RECT_DOCK_W` 那一条，
            // 界面起来后的那次吸附会把窗口搬到贴边位、位置不变。
            if !orb_window::visible_on_some_monitor(&win, origin.x, origin.y) {
                // 上次那块显示器没了 / 分辨率变小：留在居中，否则球落到屏幕外、用户拖不回来
                // （透明无边框窗口没有标题栏）
                warn!(
                    x = center.x,
                    y = center.y,
                    "上次的悬浮球位置已不在任何显示器上，保持居中"
                );
                return;
            }
            (origin.x, origin.y)
        }
        None => match orb_window::default_pos(&win, width) {
            Ok(p) => p,
            Err(e) => {
                warn!("算默认悬浮球落位失败，保持居中: {e}");
                return;
            }
        },
    };
    match win.set_position(tauri::PhysicalPosition::new(x, y)) {
        Ok(()) if saved.is_some() => debug!(x, y, "已复原悬浮球位置"),
        Ok(()) => info!(x, y, "首启：悬浮球放在默认落位（右上 1/3，靠边不吸附）"),
        Err(e) => warn!("悬浮球落位失败: {e}"),
    }
}

/// 看门狗线程的代号：`Exit` 时 +1，跑着的那一份看到代号变了就自己退场
/// （与 `tray.rs` 那个闪动线程同一个套路：不 join、不阻塞退出）。
#[cfg(desktop)]
static ORB_WATCHDOG_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// 悬浮球窗口看门狗（桌面端）：把"窗口没了但进程还在"这一类事故从**不可恢复**变成**自己回来**。
///
/// **为什么非要有它**：全仓没有第二处会在运行时把窗口叫回来（`show`/`unminimize`/`set_focus`
/// 只在单实例那条分支里出现过一次），而这几件事都发生在运行中：
///
/// - 窗口被系统藏起来或被最小化（"显示桌面"、别的程序的系统动作、会话切换）——
///   tao 自己那份"可见"缓存察觉不到，前端的 `holdOrb` 之类状态更是无从知道；
/// - 窗口落在**没有任何显示器覆盖**的坐标上：拔掉显示器、分辨率变小、远控工具（UU 远程等在
///   被控端没有物理屏时会自动建虚拟屏）临时插进来的虚拟屏随后又撤掉 —— 启动那一次兜底
///   （`place_orb_on_startup`）只管启动那一刻，而这里的日志里"上次的悬浮球位置已不在任何
///   显示器上"实测出现过几十次，说明这种拓扑变化在这台机器上很常见；
/// - 显示器拓扑/缩放变了：tao 会按系统建议矩形**自己**搬窗口（`WM_DPICHANGED`），而前端
///   只在自己动手那一刻现读 `scaleFactor`，手上那份几何（吸附偏移、展开方向、命中区域）就过时了。
///
/// 用户看到的现象是同一件事："置顶窗口和主界面都不见了，托盘还在"（托盘图标由资源管理器画，
/// 跟本进程状态无关），而透明无边框窗口没有标题栏可以拖回来 —— 只能靠这里。
///
/// 空闲时（状态正常、拓扑没变）这个线程只做几次 `IsWindowVisible`/`GetMonitorInfo` 级别的查询，
/// 不碰窗口 —— 不影响 N-04（空闲近 0 CPU）。
#[cfg(desktop)]
fn start_orb_watchdog(app: tauri::AppHandle) {
    use std::sync::atomic::Ordering;

    let gen = ORB_WATCHDOG_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    let spawned = std::thread::Builder::new()
        .name("orb-watchdog".into())
        .spawn(move || {
            // 拓扑指纹的初值在第一次拍里取（那一刻窗口一定已经在，`setup` 里排在落位之后）
            let mut last: Option<u64> = None;
            loop {
                std::thread::sleep(orb_window::WATCHDOG_TICK);
                if ORB_WATCHDOG_GEN.load(Ordering::SeqCst) != gen {
                    return; // 退出（或又起了一份）：自己退场
                }
                let Some(win) = app.get_webview_window("main") else {
                    continue; // 窗口还没建好 / 正在退出：下一拍再看
                };

                // 纯托盘模式下窗口是我们故意藏到托盘的：跳过「不可见就救回」和拓扑重排，
                // 否则看门狗每 2 秒就会把主窗口重新叫出来。
                if orb_window::is_tray_hidden() {
                    last = Some(orb_window::topology_fingerprint(&win));
                    continue;
                }

                let mut rescue = false;

                // 1) OS 眼里的真实状态：不可见或被最小化 → 叫回台面
                let (visible, minimized) = orb_window::os_state(&win);
                if !visible || minimized {
                    warn!(
                        visible,
                        minimized, "看门狗：悬浮球窗口被藏起或最小化，叫回台面"
                    );
                    if let Err(e) = orb_window::raise(&win) {
                        warn!("看门狗叫回窗口失败: {e}");
                    }
                    rescue = true;
                }

                // 2) 落在所有显示器之外 → 搬回最近的工作区
                match orb_window::clamp_into_work_area(&win) {
                    Ok(true) => {
                        warn!("看门狗：悬浮球窗口已不在任何显示器上，搬回最近的工作区");
                        rescue = true;
                    }
                    Ok(false) => {}
                    Err(e) => warn!("看门狗查询窗口位置失败: {e}"),
                }

                // 3) 拓扑/缩放变了 → 界面那份几何过时了，要它重排一次
                let fp = orb_window::topology_fingerprint(&win);
                match last {
                    Some(prev) if prev == fp => {}
                    Some(_) => {
                        info!("看门狗：显示器拓扑或缩放变了，要求界面重排几何");
                        rescue = true;
                    }
                    None => {}
                }
                last = Some(fp);

                // 救过就顺手逼一次重画：透明窗口"什么都没画"时 OS 侧一切正常，
                // 没有任何状态可以判据 —— 这一下是唯一不看运气就能把它逼回来的手段。
                if rescue {
                    orb_window::force_repaint(&win);
                    if let Err(e) = app.emit(ws::events::ui::ORB_RECOVER, ()) {
                        warn!("看门狗：通知界面重排几何失败: {e}");
                    }
                }
            }
        });
    match spawned {
        Ok(_) => info!(
            "悬浮球看门狗已启动（每 {:.0}s 一拍）",
            orb_window::WATCHDOG_TICK.as_secs_f64()
        ),
        Err(e) => warn!("悬浮球看门狗线程起不来: {e}"),
    }
}

/// 折叠态窗口的标称尺寸（逻辑像素，宽 × 高）。
///
/// 圆球取 tauri.conf 里 main 窗口的 `width`/`height`（90×90）；圆角矩形悬浮框是**定尺**
/// 236×162 —— 它由卡片 176 + 右侧分页点那 30（间距 10 + 列宽 20）+ 四周阴影/角标余量拼出来，
/// 前端在 `src/lib/orbShape.ts` 的 `rectLayout` 里算同一个尺寸。**两处必须逐值一致**：
/// 这里只用来定首启的默认落位与首帧尺寸，界面起来后会按自己那份重设一次。
#[cfg(desktop)]
fn collapsed_logical(config: &tauri::Config, shape: OrbShape) -> (f64, f64) {
    match shape {
        OrbShape::Rect => (236.0, 162.0),
        OrbShape::Circle => {
            let win = config.app.windows.iter().find(|w| w.label == "main");
            (
                win.map(|w| w.width).unwrap_or(90.0),
                win.map(|w| w.height).unwrap_or(90.0),
            )
        }
    }
}

// ---------------------------------------------------------------------------
// App setup
// ---------------------------------------------------------------------------

/// 测量实例的运行时状态摘要（`<数据目录>/measure-state.json`）。
///
/// 除会话加载校验外，还暴露能力标记、实例标识与监听地址，供资源脚本在所有自动场景启动后
/// 统一确认测量模式已生效且只监听回环。
fn measure_state_json(state: &AppState, listen: Option<(&str, u16)>) -> serde_json::Value {
    let snapshot = state.chat.snapshot();
    let mut value = serde_json::json!({
        "measureMode": true,
        "capability": config::MEASURE_CAPABILITY,
        "instanceId": state.own_id(),
        "pid": std::process::id(),
        "version": env!("CARGO_PKG_VERSION"),
        "conversations": snapshot.convos.len(),
        "messages": snapshot.convos.iter().map(|c| c.messages.len()).sum::<usize>(),
        "unread": snapshot.unread,
    });
    if let Some((host, port)) = listen {
        value["listenAddress"] = serde_json::Value::String(host.to_string());
        value["port"] = serde_json::Value::from(port);
    }
    value
}

/// 仅测量模式写 `measure-state.json`：启动时写会话摘要，服务监听成功后补写实际端口与回环地址。
fn write_measure_state(state: &AppState, listen: Option<(&str, u16)>) {
    if !config::measure_mode() {
        return;
    }
    let Some(dir) = state.config_path.parent() else {
        return;
    };
    let summary = measure_state_json(state, listen).to_string();
    if let Err(e) = std::fs::write(dir.join("measure-state.json"), summary) {
        warn!("测量模式状态摘要写入失败: {e}");
    }
}

fn setup_server_task(app: &AppHandle) {
    let handle = app.clone();
    let state_arc = handle.state::<Arc<AppState>>().inner().clone();

    std::thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new().expect("Failed to create server tokio runtime");
        rt.block_on(async move {
            let arc_state = state_arc.clone();
            let measure_mode = config::measure_mode();
            match server::ensure_server(arc_state.clone()).await {
                Ok(port) => {
                    // 测量模式只监听回环（`server::start_server` 强制 127.0.0.1）；
                    // 把实际端口与回环地址写进状态文件，供脚本在启动后统一核验。
                    if measure_mode {
                        write_measure_state(&arc_state, Some(("127.0.0.1", port)));
                    }
                    // 服务启动的那一行由 `server::ensure_server` 记（带实际绑定端口）；
                    // 这里重复一条只会让每次启动多一行一模一样的日志。
                    // 上次退出时是「离线」就照旧不广播（`Config::online` 跨重启有效）：
                    // 服务器照常起（切回在线要立刻可用），只是不进 mDNS。
                    if arc_state.is_online() && !measure_mode {
                        register_mdns(&arc_state, port);
                    }
                    // 服务已经起来了：把凭据库里钉住的指纹灌进 TLS 校验器读的那份表。
                    // 必须赶在 mDNS 发现/探活/长连接恢复之前 —— 那几条路一拨号就要校验。
                    state::refresh_trust(&arc_state);
                    let _ = handle.emit(ws::events::ui::SERVER_STARTED, port);
                    if !measure_mode {
                        crate::localsend::start_if_enabled(&arc_state);
                    }

                    // Spawn mDNS scanner. 测量模式用 Off：不广播、不浏览、不监听 UDP。
                    let (mdns_tx, mut mdns_rx) = mpsc::channel::<discover::PeerEvent>(64);
                    let own_id = arc_state.config.lock().device_id.clone();
                    let scope = if measure_mode {
                        discover::Scope::Off
                    } else {
                        discover::Scope::current()
                    };
                    tokio::spawn(discover::scan(mdns_tx.clone(), own_id, scope));
                    // mDNS 被路由器/ROM 过滤时的同网段 UDP 广播兜底，事件走同一个通道。
                    tokio::spawn(discover::udp::run(arc_state.clone(), mdns_tx, scope));

                    // 推送批次走完之后要在宽限期到了才真丢（留给"回执还在路上 / 链路回来才对账"
                    // 的纠正，见 `push_job::SETTLED_GRACE`）—— 这里负责到点收掉。
                    {
                        let sweeper = arc_state.clone();
                        tokio::spawn(async move {
                            loop {
                                tokio::time::sleep(std::time::Duration::from_secs(60)).await;
                                sweeper.push.sweep_settled_batches();
                            }
                        });
                    }

                    // Forward mDNS events to the state + UI.
                    let s2 = arc_state.clone();
                    tokio::spawn(async move {
                        use discover::PeerEvent;
                        while let Some(event) = mdns_rx.recv().await {
                            // 离线 = 隐身：本机不参与局域网。发现结果一概不登记（也不按
                            // "对端回来了"接回长连接）—— 离线期间设备列表就该是"谁都不在线"
                            // （`set_online` 已经把现有行标记成离线），切回在线后由 5s 探活
                            // 与 mDNS 重新解析纠正。
                            if !s2.is_online() {
                                continue;
                            }
                            match event {
                                PeerEvent::Online {
                                    id,
                                    name,
                                    ip,
                                    port,
                                    nets,
                                    relay,
                                    fingerprint,
                                } => {
                                    // 拉黑（F-71）：被拒设备发来的 mDNS 公告一概忽略，
                                    // 不建行、不标 seen、不接回长连接、不补发消息。
                                    if s2.is_blocked(&id) {
                                        debug!(peer_id = %id, "忽略已拉黑设备的 mDNS 公告");
                                        continue;
                                    }
                                    // 「它在喊」这件事先记下（F-106）：探活成不成是另一回事 ——
                                    // 列表要靠这一档把"在同一网段、但被 AP 隔开"的设备显示出来。
                                    // 「第一次看见它」（下面那个接回/flush 的触发判据）。
                                    let was_seen = s2.is_seen(&id);
                                    s2.note_seen(&id);
                                    // 跨协议去重：TXT 里的证书指纹只用来把同一台机器的
                                    // `_localsend` 行藏掉，不进任何信任表（见字段说明）。
                                    s2.note_mdns_fingerprint(&id, &fingerprint);
                                    // F-107：TXT 里自报的网段与中转能力。零请求就拿到了 ——
                                    // 之后 5s 探活那一拍会用活回话把这两项刷新（网卡换了 TXT
                                    // 不会重播，活回话才是权威）。
                                    s2.note_peer_nets(&id, &nets);
                                    if relay {
                                        s2.set_relay_capable(&id, true);
                                    }
                                    let is_paired = credential::has_peer(&id);
                                    // Already paired in our records → keep the flag.
                                    let paired = is_paired || {
                                        let peers = s2.peers.lock();
                                        peers.iter().any(|p| p.id == id && p.paired)
                                    };
                                    // ⚠️ **mDNS 记录只说"看得见"，不说"连得上"**：`online` 是
                                    // "5s 探活成功 = 真够得着"（DTO 与界面那颗点都这么读它）。
                                    // 这里以前写 `online: true`，于是"同段但被 AP 隔离"的设备
                                    // ——mDNS 看得见、单播全灭——会一直顶着"在线"的绿灯：而它
                                    // 其实一条消息都收不到（`seen` 那一档才是这时的真相）。
                                    // `upsert_peer` 对已有的行是 `||`（只增不减），所以这里给
                                    // `false` 不会把链路/中转刚证实的在线状态打回去。
                                    s2.upsert_peer(&PeerDevice {
                                        id: id.clone(),
                                        name,
                                        ip: ip.to_string(),
                                        port,
                                        online: false,
                                        paired,
                                        // 发现条目不带长连接意图：这一行只是观察值，意图由
                                        // `AppState::set_link_intent` 一处写（`upsert_peer`
                                        // 也不合并这两个字段，别在这里覆盖）。
                                        ..Default::default()
                                    });
                                    // mDNS is often the only source of a paired
                                    // peer's address (the credential store keeps
                                    // no address) — but it only fills the address
                                    // in: the link comes from a 「连接」 click or
                                    // from `restore_links_on_startup` on boot（或
                                    // 由下面这条"重新出现"的证据触发）。
                                    if !was_seen {
                                        ws::redial_if_remembered(&s2, &id);
                                    }
                                    // 刚才这一行还可能只是"把地址补上了"（之前地址簿里没有它，
                                    // 所以够不着只能排队）—— 现在有地址了，把排队的消息发出去。
                                    crate::chat::flush_queued(&s2, &id);

                                    // 一个地址上只能有一个身份：对端被重置过（数据目录
                                    // 清了 → 换了 device id）时，本机为旧 id 存的那一行
                                    // 还指着这个地址 —— 收拾掉它，别让同一台设备在列表里
                                    // 留两行（旧行"已绑定"、新行"未绑定"）。
                                    for stale_id in s2.stale_ids_at(&ip.to_string(), port, &id) {
                                        state::reconcile_stale_identity(&s2, &stale_id).await;
                                    }
                                }
                                PeerEvent::Offline(id) => {
                                    // 记录被撤（告别包 / TTL 过期）：不再"看得见"。
                                    s2.clear_seen(&id);
                                    // **记录没了不等于它不可达**：告别包/TTL 过期只说明"这条
                                    // mDNS 记录不在了"，而对端可能正在跟本机说话（组播被 Wi-Fi
                                    // 过滤、跨段、它刚换过网卡）。可达性交给 5s 探活去判，这里
                                    // 至多按"刚听到过"那一档收口 —— 少了这一条，一台正在收发的
                                    // 设备会被一次记录过期画成离线（见 `AppState::heard`）。
                                    s2.set_peer_offline_unless_heard(&id);
                                }
                            }
                        }
                    });

                    // Watch existing shares.
                    share::watcher::watch_all_shares(&arc_state);

                    // 恢复上次关机时的长连接（F-16）：地址簿里记着"还连着"的设备自动
                    // 拨回来——用户不用重新点一遍「连接」。
                    if !measure_mode {
                        ws::restore_links_on_startup(&arc_state);
                    }

                    // 上次关机/强杀时还走在 HTTP 那一跳上的消息：那次尝试已经随进程没了 —— 退回落定的档，
                    // 再给每一台欠着的设备叫一次补发（对端一回应就会收到）。
                    chat::requeue_inflight(&arc_state);
                    chat::flush_all_queued(&arc_state);

                    // 上次关机/强杀时**没收完的那几条推送**：对端还持有那条推送的话，
                    // 自己接着收（块位图与 `.part` 都还在盘上，见 `transfer::resume_pending`）。
                    transfer::resume_pending(&arc_state);
                    // 发送端那一半：上次没走完的**发出去**的推送捡回来（job + 卡片）——
                    // 这样"两端都重启过"时，对面来要块照样要得到（见 `push_job::restore_outbound`）。
                    transfer::push_job::restore_outbound(&arc_state);
                    // 上次关机时还排队等对端上线的文件推送：对端已在线（或马上被探活发现）
                    // 就补发；源文件在关机期间变了则在这里按"源已变化"取消。
                    transfer::flush_all_queued_pushes(&arc_state);

                    // Liveness backstop: mDNS only reports a departure when the peer
                    // sends goodbye or its records expire (up to ~2 min), and a
                    // re-registration under the same instance name may not be
                    // re-resolved at all. Probing the peer's public identity
                    // endpoint both demotes dead peers and promotes returned ones,
                    // so the device list reflects reachability within seconds.
                    // Peers with a live WS link need no probe.
                    //
                    // 探活认的是**身份**，不是"这个地址上有人答话"：同一个地址换过
                    // device id（对端清过数据）时必须认出来，否则旧行会永远"在线"，
                    // 与它真正的新身份并排显示成两行（见 `state::probe_step`）。
                    let probe_state = arc_state.clone();
                    let probe_enabled = !measure_mode;
                    tokio::spawn(async move {
                        loop {
                            // **启动即跑第一拍**（之后每 5s 一拍）。放在 `sleep` 之后的话，
                            // 地址簿里那份落盘的 `online` 就会当满 5 秒的"真相"：真在网的设备
                            // 先画成离线，要到第一拍探活才纠正 —— 用户看到的就是"启动后某台
                            // 离线、过几秒又在线"。真相只该由这一拍给（`AppState::new` 已经把
                            // 落盘值一律降级成离线，两者是同一件事的两半）。
                            //
                            // 离线（隐身）期间不发探活：本机对入站一律 503，探活只会把
                            // 一个"能回话的对端"反复标成在线，与状态框自相矛盾。
                            if probe_enabled && probe_state.is_online() {
                                state::probe_peers_once(&probe_state).await;
                                // 没传完的那些接收任务：这一拍顺手看一眼（退避台阶在
                                // `resume::attempt_due` 里把关，"够不着"就只是跳过）。
                                transfer::resume_pending(&probe_state);
                                // 发出去、可对面一直没来续传的那些：过了窗口就按"放弃"收尾
                                // （发送端这一半的 TTL，见 `push_out::OUTBOUND_TTL_SECS`）。
                                transfer::push_job::sweep_outbound(&probe_state);
                            }
                            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                        }
                    });

                    // 本机网卡地址变了（插网线、开/关热点、切 Wi-Fi、VPN 起来）→ 通知界面
                    // 重拉左下角「端口 · IP」。**后端只负责"发现变化"**：值仍由界面自己拉
                    // （一份真相，不来回传），所以载荷是空的。
                    //
                    // mDNS 那一半不用这里管：`enable_addr_auto` 的 daemon 自己每 5s 查一次
                    // 网卡列表（mdns-sd 的 `check_ip_changes`），新网卡当场把服务播上去、
                    // 消失的网卡把地址撤掉。
                    let addr_state = arc_state.clone();
                    tokio::spawn(async move {
                        let mut last = server::local_ipv4_addresses();
                        loop {
                            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                            let now = server::local_ipv4_addresses();
                            if now != last {
                                info!(was = ?last, now = ?now, "本机网卡地址变化");
                                last = now;
                                ws::emit_ui(
                                    &addr_state,
                                    ws::events::ui::LOCAL_ADDRESSES,
                                    &serde_json::json!({}),
                                );
                            }
                        }
                    });

                    // Apply autostart per saved config.
                    #[cfg(desktop)]
                    if !measure_mode && arc_state.config.lock().auto_start {
                        let _ = autostart::enable_autostart();
                    }

                    // 群聊补拉的**兜底节拍**：链路上线、对端被判在线、消息跳号都会立刻触发
                    // 一次，但"跨网段时对手握消息的那个中间节点"未必会有这些事件（它可能
                    // 一直在网、只是本机与它之间没有新消息）。每 60s 扫一遍，让每个成员各向
                    // 自己的邻居要一次 —— 缺的那一段就是靠这一拍顺着链路传过来的。
                    //
                    // 每（群，设备）自带 3s 冷却与轮数上限（`group::sync_gate_open`），
                    // 所以重复触发不会变成刷接口。
                    let sync_state = arc_state.clone();
                    let sync_enabled = !measure_mode;
                    tokio::spawn(async move {
                        loop {
                            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
                            if !sync_enabled || !sync_state.is_online() {
                                continue;
                            }
                            group::sync_all(&sync_state);
                        }
                    });
                }
                Err(e) => {
                    error!("Failed to start HTTP server: {e}");
                    let _ = handle.emit(ws::events::ui::SERVER_ERROR, e);
                }
            }
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
            }
        });
    });
}

/// 按落盘配置把应用状态建起来：读配置 → 起本机身份 → 升级凭据格式 → 建 `AppState`。
///
/// **两端调用时机不同**：桌面端在 `Builder` 之前调用（数据目录是普通 known folder，随手
/// 可得）；移动端必须等 Tauri 起来之后 —— Android 上应用私有目录只有 Tauri 的平台插件
/// 知道（`dirs` 在 Android 上没有可用实现，会一路退到应用写不进去的 `/data/local/tmp`），
/// 见 `run()` 里 `ORBDROP_DATA_DIR` 那一段。
fn boot_state() -> Arc<AppState> {
    // 日志目录挂在数据目录下（`log::init_log` 内部取 `config::data_dir`），所以这一步必须
    // 排在数据目录确定之后 —— 移动端正是这个原因把 `boot_state` 推迟到 `setup()` 里。
    log::init_log();

    // fd 上限要在起任何监听之前抬好；放在 `init_log` 之后，启动那条 `info!` 才进得了日志
    // （macOS 默认软上限只有 256，见 `resource` 与 docs/macos.md §1.3）。
    #[cfg(desktop)]
    resource::prepare_process();

    let mut config = config::load_config();
    let config_path = config::config_file_path();
    // 语言没有「跟随系统」这一档：旧配置的 `auto` 在这里解析成具体系统语言并写回一次，
    // 之后设置里显示的就是那个语言，系统语言再变也不会偷偷改掉。
    let language = i18n::canonical_preference(&config.language);
    if config.language != language {
        let previous = config.language.clone();
        config.language = language;
        if let Err(e) = config::save_config_at(&config_path, &config) {
            warn!(previous, "语言配置迁移写盘失败（本次仍按解析结果运行）: {e}");
        }
    }
    // 托盘 / 通知栏的原生文案从这里开始按配置语言出字（读不到即英语）。
    i18n::init(&config.language);

    // 启动第一行就写清"用什么配置起的"：出问题时（尤其 release 没有控制台）
    // 这行决定了能不能判断到没到 Tauri/服务那一步。
    info!(
        version = env!("CARGO_PKG_VERSION"),
        config = %config_path.display(),
        device_id = %config.device_id,
        device_name = %config.device_name,
        language = %config.language,
        port = config.port,
        peers = config.peers.len(),
        shares = config.shares.len(),
        "OrbDrop 启动"
    );

    // 本机身份（自签证书 + 私钥）要在服务起来之前就位：没有它就没有 TLS，而对端之间的
    // 一切流量都走 TLS。失败是致命的第一步 —— 宁可在这里报清楚，也不要等到某次拨号
    // 才冒出一句"连接失败"。
    if let Err(e) = net::init() {
        error!("本机身份不可用（TLS 无法启用）: {e}");
    }
    // 本机的证书指纹绝不属于任何一台对端（来源是那条把本机自己的监听端点当对端地址的路，
    // 见 `credential::drop_own_fingerprint`）：启动时清一次，坏记录不该留到某次连线才发作。
    match net::load_or_create_identity() {
        // 身份都读不出来 = 上面已经报过错了，这里没什么可比的。
        Err(_) => {}
        Ok(identity) => match credential::drop_own_fingerprint(&identity.fingerprint) {
            Ok(0) => {}
            Ok(n) => info!(peers = n, "已抹掉钉在本机自己证书上的对端指纹"),
            Err(e) => warn!("清理本机指纹的记录失败（继续按原样用）: {e}"),
        },
    }

    // P1 写出的凭据文件是"头部 + base64 正文 + 署名"的明文遮挡，P2 是裸的 id→token 映射；
    // 现在每条记录还要带对端证书指纹。老文件照样读得回来，但只在启动时改写一次
    // （读路径绝不改用户的东西）。改不动不是致命错误：老格式的读兼容一直在，下次启动重来。
    match credential::upgrade_vault_format() {
        Ok(Some(peers)) => info!(peers, "已把凭据文件改写成当前格式"),
        Ok(None) => {}
        Err(e) => warn!("凭据文件格式改写失败（继续按老格式读）: {e}"),
    }

    let state = Arc::new(AppState::new(config, config_path));
    // 测量模式：把加载后的会话汇总、能力标记与实例标识写到临时数据目录，供资源脚本
    // 校验造数被正确读入并确认测量模式已生效（监听信息在服务起来后补写）。
    if config::measure_mode() {
        write_measure_state(&state, None);
    }
    // 移动端：修掉"平台兜底"留下的下载目录与设备名（见 `mobile` 里那两个函数的说明）。
    #[cfg(mobile)]
    {
        mobile::repair_download_dir(&state);
        mobile::repair_device_name(&state);
    }
    state
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default();

    // 单实例：第二份进程由插件负责收敛，**不能**让它自己静默退出 ——
    // 那在用户侧就是"启动一下就闪退"，而且什么提示都没有。这里把它变成
    // "把已在运行的实例叫到台面上来"（悬浮球面板直接展开）。
    //
    // 例外：`ORBDROP_ALLOW_MULTI=1` 时不挂这个插件 —— 一台机器上多开几份当"几台设备"
    // 是联调最省事的路子（真机验证"群发"至少要三个实例：A 发给 B、C）。多开时**每份
    // 必须有自己的 `ORBDROP_DATA_DIR` 和端口**：单实例锁按应用标识符取（插件在 Windows
    // 上开的是 `{identifier}-sim` 命名互斥体），同一个 exe 天然共享它，所以只能靠这个开关。
    #[cfg(desktop)]
    let single_instance = std::env::var_os("ORBDROP_ALLOW_MULTI").is_none();
    #[cfg(desktop)]
    let builder = {
        if single_instance {
            builder.plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
                info!("另一实例被启动：把本实例调到前台并展开面板");
                // 主面板即将打开：托盘悬停卡片先收掉（不抢焦点、不等前端）。
                tray_card::hide_card(app);
                if let Some(win) = app.get_webview_window("main") {
                    // 置顶 / 显示 / 不最小化 / 前台：与托盘那一档共用同一个 helper
                    // （这里的"显示"必须真的能显示 —— tao 缓存说可见时 `show()` 是空操作，
                    // 而窗口可能是被系统藏起来的，见 `orb_window::raise`）。
                    if let Err(e) = orb_window::raise(&win) {
                        warn!("单实例：叫回悬浮球窗口失败: {e}");
                    }
                    let _ = win.emit(ws::events::ui::ORB_SHOW, ());
                }
                // 用户明确又拉了一次应用：让更新调度器按"回前台"那一档判断要不要复查
                // （距上次成功不足 1 小时就不查，见 `update::wake`）。
                if !config::measure_mode() {
                    update::wake();
                }
            }))
        } else {
            warn!("ORBDROP_ALLOW_MULTI 已设置：跳过单实例约束（本机多开，各自的数据目录/端口必须分开）");
            // 同机多开的实例默认只在回环上广播（`discover::Scope::current`）：它们彼此
            // 看得见，但不会出现在局域网其他用户的设备列表里。需要跨机发现时显式设
            // `ORBDROP_MDNS_SCOPE=lan`。
            builder
        }
    };

    let builder = builder
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_dialog::init());

    // 全局显隐快捷键（F-03）：插件负责系统级注册，处理函数只按一次（按下）转发给界面。
    // 注册本身在 `setup` 里按配置做（见 `shortcut::setup`），这里先把手势接上。
    #[cfg(desktop)]
    let builder = builder.plugin(
        tauri_plugin_global_shortcut::Builder::new()
            .with_handler(|app, _shortcut, event| {
                if matches!(
                    event.state,
                    tauri_plugin_global_shortcut::ShortcutState::Pressed
                ) {
                    shortcut::on_pressed(app);
                }
            })
            .build(),
    );

    // 收到消息的通知（F-108）：只有手机有通知栏。注册得在 `setup` 之前 —— 句柄在那一刻
    // 才拿得到，而收消息可能在 `setup` 之后任何一刻发生。
    #[cfg(mobile)]
    let builder = builder.plugin(notify::plugin());

    // 「用系统应用打开一个文件」在安卓上得自己递（`content://` + MIME），TAURI 那个 opener 插件
    // 的移动端分支是坏的 —— 见 `mobile::open_file`。
    #[cfg(mobile)]
    let builder = builder.plugin(mobile::open_plugin());

    // 「保存到手机」：私有目录里的文件别的应用看不见（相册、微信的挑图器都碰不到它），
    // 复制一份进系统媒体库 / 下载 —— 见 `mobile::save_file_to_phone`。
    #[cfg(mobile)]
    let builder = builder.plugin(mobile::export_plugin());

    // 「粘贴进来的那张图」：输入法剪贴板往输入框里插的是一个 `content://`，JS 读不出来，
    // 得请原生那一跳拷成暂存文件（会话里发图片走推送，只认本机路径）—— 见 `mobile::resolve_image_uri`。
    #[cfg(mobile)]
    let builder = builder.plugin(mobile::paste_plugin());

    // 会话里那颗「＋」（F-118）：桌面端开的是自绘的本机文件浏览器，安卓上没有对等物
    // （分区存储不给"按路径列共享存储"）—— 换成系统选择器，选中的 URI 由原生拷成暂存文件，
    // 界面拿到的是一条能直接进推送 / 会话图片的路径。见 `mobile::pick_files`。
    #[cfg(mobile)]
    let builder = builder.plugin(mobile::pick_plugin());

    // 系统分享目标（相册 / 文件管理器「分享到 OrbDrop」）：`MainActivity` 收下 URI 并通知界面，
    // 界面调 `take_shared_files` 由原生拷成暂存文件。见 `mobile::take_shared_files`。
    #[cfg(mobile)]
    let builder = builder.plugin(mobile::share_plugin());

    // 安卓作为共享方：按需申请「所有文件访问」，并从真实路径里选共享项（见 `mobile::share_storage_plugin`）。
    // 权限只是能力；真正共享哪些路径由用户在移动端「本机」段里自己选，后端共享链路一个字不改。
    #[cfg(mobile)]
    let builder = builder.plugin(mobile::share_storage_plugin());

    // 「发送应用」（F-119）：会话里那颗「＋」的第三项要列设备上已安装的应用（各自的 base.apk）。
    // 列表由原生查（包可见性靠清单里的 `<queries>`），名字（`应用名_版本号(版本名)_包名.apk`）
    // 与净化在 Rust 这一侧拼 —— 与接收侧落盘那道闸门同一份判据。见 `mobile::list_installed_apps`。
    #[cfg(mobile)]
    let builder = builder.plugin(mobile::apps_plugin());

    // 引擎太低（WebView 低于下限）时兜底页上那个「去应用商店更新 WebView」按钮：那种状态下前端是死的，
    // 浮层只能发一次 `market://` 导航，由这个插件的导航钩子接住换成系统 Intent —— 见 `mobile::store_plugin`。
    #[cfg(mobile)]
    let builder = builder.plugin(mobile::store_plugin());

    // 「让应用在后台活着」所需的系统那一层（F-87）：电池优化白名单、ROM 的自启动/后台活动页。
    // 那一层是 ROM 私有的，应用改不了只能引导 —— 见 `system_settings` 的模块注释。
    #[cfg(mobile)]
    let builder = builder.plugin(system_settings::plugin());

    // 底板遮罩打开时，让状态栏露出的**窗口底色**跟着变暗：WebView 按系统栏 inset 缩过边，
    // CSS 的 `.scrim` 只能盖到 WebView 边界，盖不到那一条。见 `sheet_scrim`。
    #[cfg(mobile)]
    let builder = builder.plugin(sheet_scrim::plugin());

    // 写系统剪贴板：Android WebView 的 `navigator.clipboard.writeText` 永远拒绝写入
    // （`NotAllowedError: Write permission denied.`），只能回原生 —— 见 `clipboard` 的模块注释。
    #[cfg(mobile)]
    let builder = builder.plugin(clipboard::plugin());

    // 界面（Activity / WebView）还在不在：安卓把 Activity 销毁之后，Rust 叫 Kotlin 那条路
    // （wry 的 `dispatch`）会 panic，而 release 档 `panic = "abort"` 是整个进程倒地 ——
    // 见 `notify::set_ui_alive`。这里只记账，判断在发通知那一步。
    #[cfg(mobile)]
    let builder = builder.on_window_event(|window, event| match event {
        tauri::WindowEvent::Destroyed => {
            notify::set_ui_alive(false);
            crate::clipboard_sync::set_mobile_foreground(false);
        }
        tauri::WindowEvent::Suspended => {
            // 安卓切到后台：暂停剪贴板轮询（后台读也会被系统拒绝，只会刷日志/耗电）。
            crate::clipboard_sync::set_mobile_foreground(false);
        }
        // 界面又回来了（换配置重建、从最近任务点回来）：通知/剪贴板这条路跟着恢复。
        tauri::WindowEvent::Resumed => {
            notify::set_ui_alive(true);
            crate::clipboard_sync::set_mobile_foreground(true);
            // 回到前台：立刻探活并唤醒记着长连接设备的拨号循环（不等 5s 定时探活 /
            // 15s 待命轮询）；`Resumed` 与 `Focused(true)` 可能前后脚到达，由内部防抖合并。
            if let Some(state) = window.app_handle().try_state::<Arc<AppState>>() {
                ws::resume_on_foreground(state.inner());
            }
            // 回到前台：更新调度器按"距上次成功 ≥1 小时"决定要不要复查。
            if !config::measure_mode() {
                update::wake();
            }
        }
        tauri::WindowEvent::Focused(true) => {
            // 窗口拿到焦点说明界面确实在：补一次存活标记，防止 Activity 重建路径漏掉 Resumed。
            notify::set_ui_alive(true);
            crate::clipboard_sync::set_mobile_foreground(true);
            // 与 Resumed / 前端可见性通知前后脚到达的情况由 `resume_on_foreground` 防抖去重。
            if let Some(state) = window.app_handle().try_state::<Arc<AppState>>() {
                ws::resume_on_foreground(state.inner());
            }
        }
        _ => {}
    });

    // macOS：悬浮球窗口没有标题栏，但 `⌘W` / 菜单里的「关闭窗口」仍然会走到这里。
    // Linux：窗口管理器仍可能发来 CloseRequested（Alt+F4 / 任务栏关闭）。
    // 直接销毁窗口的话，托盘还在、`get_webview_window("main")` 却永远拿不到东西了 ——
    // 用户从此只能退出重开。所以关窗只隐藏，退出走托盘菜单 / `⌘Q`。
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let builder = builder.on_window_event(|window, event| {
        if let tauri::WindowEvent::CloseRequested { api, .. } = event {
            api.prevent_close();
            // 与纯托盘模式共用“主动隐藏”标记，否则看门狗每 2 秒会把刚隐藏的
            // 窗口重新 raise 回来（macos.md §2 的“⌘W 只隐藏”就失效了）。
            crate::orb_window::mark_tray_hidden(true);
            if let Err(e) = window.hide() {
                crate::orb_window::mark_tray_hidden(false);
                warn!("关闭窗口隐藏到托盘失败: {e}");
            }
        }
    });

    // 桌面端：数据目录随时可得，状态在这里就建好，命令与 setup 都能直接用。
    #[cfg(desktop)]
    let builder = builder.manage(boot_state());

    builder
        .invoke_handler(tauri::generate_handler![
            add_share,
            #[cfg(mobile)]
            app_foreground,
            inbox::delete_inbox_entry,
            list_shares,
            remove_share,
            delete_share_entry,
            local_tree,
            rename_share,
            reorder_shares,
            toggle_broadcast,
            set_share_access,
            set_device_share_access,
            get_settings,
            firewall_status,
            firewall_allow,
            firewall_dismiss,
            localsend_status,
            set_localsend_enabled,
            localsend_retry,
            set_language,
            #[cfg(desktop)]
            get_shortcut_status,
            #[cfg(desktop)]
            set_toggle_shortcut,
            #[cfg(desktop)]
            begin_shortcut_capture,
            #[cfg(desktop)]
            end_shortcut_capture,
            update_settings,
            #[cfg(desktop)]
            bc_status,
            #[cfg(desktop)]
            bc_set_left,
            #[cfg(desktop)]
            bc_compare_with_left,
            get_actual_port,
            local_addresses,
            share_download_url,
            list_devices,
            list_device_remarks,
            set_device_remark,
            list_blocked_devices,
            block_peer,
            unblock_peer,
            relay_memory,
            clear_relay_memory,
            relay_status,
            close_relays,
            relay_traffic,
            add_peer,
            remove_peer,
            forget_peer,
            pair_start,
            pair_confirm,
            pair_invite,
            cancel_pair_invite,
            accept_pair_invite,
            reject_pair_invite,
            get_peer_token,
            peer_credential_status,
            peer_shares,
            peer_tree,
            delete_peer_entry,
            connect_peer,
            disconnect_peer,
            accept_link_request,
            reject_link_request,
            cancel_link_request,
            clipboard_sync::clipboard_sync_snapshot,
            clipboard_sync::clipboard_sync_request,
            clipboard_sync::clipboard_sync_accept,
            clipboard_sync::clipboard_sync_reject,
            clipboard_sync::clipboard_sync_cancel,
            clipboard_sync::clipboard_sync_disable,
            wipe_credentials,
            #[cfg(desktop)]
            fs_browse::fs_drives,
            #[cfg(desktop)]
            fs_browse::fs_list,
            // 安卓端「重发文件消息」也要按源路径现查一次显示元数据（路径在应用缓存/共享存储里）。
            fs_browse::path_picks,
            #[cfg(desktop)]
            list_picker_favorites,
            #[cfg(desktop)]
            set_picker_favorites,
            push_paths,
            upload_to_share,
            push_batches,
            save_pasted_image,
            read_image_data_url,
            live_probe,
            live_materialize_paired,
            live_extract_static,
            live_prepare_static,
            live_video_data_url,
            live_still_data_url,
            image_thumb_data_url,
            image_preview_data_url,
            stickers::sticker_list,
            stickers::sticker_add,
            stickers::sticker_remove,
            stickers::sticker_touch,
            stickers::sticker_bqb_sync,
            stickers::sticker_search_local,
            stickers::sticker_search_remote,
            stickers::sticker_fetch,
            cancel_push_batch,
            accept_push,
            reject_push,
            cancel_push,
            cancel_receive,
            set_push_receive_paused,
            chat_snapshot,
            chat_send,
            chat_send_image,
            localsend_send_text,
            localsend_send_image,
            chat_mark_read,
            chat_batch_ensure,
            chat_batch_rename,
            chat_batch_delete,
            chat_clear,
            chat_files_set,
            chat_export,
            group_create,
            group_edit,
            group_send,
            group_send_image,
            group_mark_read,
            group_sync,
            group_join,
            group_dismiss,
            group_leave,
            group_clear_history,
            download_from_peer,
            open_peer_file,
            open_peer_folder,
            writeback_peer_file,
            share_update_history,
            share_trash_list,
            share_trash_probe,
            share_trash_restore,
            share_trash_delete,
            share_trash_clear,
            share_trash_export,
            share_trash_export_zip,
            set_browse_download_paused,
            download_file,
            inbox::list_inbox,
            #[cfg(mobile)]
            inbox::list_inbox_children,
            #[cfg(mobile)]
            resolve_image_uri,
            #[cfg(mobile)]
            save_file_to_phone,
            #[cfg(mobile)]
            pick_files,
            #[cfg(mobile)]
            take_shared_files,
            #[cfg(mobile)]
            list_installed_apps,
            #[cfg(mobile)]
            app_icon,
            // 安卓作为共享方：所有文件访问的状态 / 授权页 / 共享存储根 / 目录列表。
            // 选完的路径直接交给上面那组跨端共享命令（`add_share` / `list_shares` / `toggle_broadcast`），
            // 桌面端看到的仍是同一套 `/shares`、`/tree`、`/file`、`/dav`。
            #[cfg(mobile)]
            mobile::android_share_state,
            #[cfg(mobile)]
            mobile::android_share_request,
            #[cfg(mobile)]
            mobile::android_share_roots,
            #[cfg(mobile)]
            mobile::android_share_list,
            // 「让应用在后台活着」所需的系统那一层（F-87）：读回电池优化白名单在不在、把用户送到
            // ROM 的自启动页与「后台耗电管理」页；外加通知这一层的自查与跳转（F-108 的横幅那一半）。
            // 全是"读状态 + 跳系统页"，没有业务逻辑 —— 只有安卓有实体，见 `system_settings`。
            #[cfg(mobile)]
            system_settings::keepalive_state,
            #[cfg(mobile)]
            system_settings::request_ignore_battery_optimizations,
            #[cfg(mobile)]
            system_settings::open_autostart_settings,
            #[cfg(mobile)]
            system_settings::open_background_power_settings,
            #[cfg(mobile)]
            system_settings::keepalive_guided,
            #[cfg(mobile)]
            system_settings::mark_keepalive_guided,
            #[cfg(mobile)]
            system_settings::keepalive_enabled,
            #[cfg(mobile)]
            system_settings::set_keepalive_enabled,
            // 底板遮罩打开时窗口底色（状态栏露出的那一层）一起变暗 —— 见 `sheet_scrim`。
            #[cfg(mobile)]
            sheet_scrim::set_sheet_scrim,
            // 写系统剪贴板（安卓 WebView 的 Web 剪贴板 API 不可用，见 `clipboard`）。
            #[cfg(mobile)]
            clipboard::copy_text,
            #[cfg(mobile)]
            notify::notification_state,
            #[cfg(mobile)]
            notify::open_notification_settings,
            #[cfg(mobile)]
            notify::open_message_channel_settings,
            download_and_open,
            open_path,
            #[cfg(desktop)]
            prepare_drag_out,
            #[cfg(desktop)]
            start_drag_out,
            start_http_server,
            set_online,
            get_app_state,
            runtime_info,
            #[cfg(desktop)]
            orb_screen_metrics,
            #[cfg(desktop)]
            orb_focus,
            #[cfg(desktop)]
            hide_to_tray,
            #[cfg(desktop)]
            orb_set_rect,
            #[cfg(desktop)]
            orb_drag_start,
            #[cfg(desktop)]
            orb_mouse_down,
            #[cfg(desktop)]
            orb_set_hit_region,
            #[cfg(desktop)]
            orb_save_center,
            // 托盘上有事等处理吗（未读消息 / 通知 / 群邀请）：界面说一声，托盘据此挂红点 + 闪动。
            #[cfg(desktop)]
            tray::tray_set_alert,
            // 托盘 tooltip 的一行通知摘要（未读 / 群邀请 / 待处理通知）；空串清空回落在线/离线。
            #[cfg(desktop)]
            tray::tray_set_summary,
            // 托盘悬停通知卡片（Windows）：结构化载荷 / 状态读取 / 卡片交互回传。
            #[cfg(desktop)]
            tray_card::tray_set_card,
            #[cfg(desktop)]
            tray_card::tray_card_state,
            #[cfg(desktop)]
            tray_card::tray_card_hover,
            #[cfg(desktop)]
            tray_card::tray_card_hide,
            #[cfg(desktop)]
            tray_card::tray_card_open,
            #[cfg(desktop)]
            tray_card::tray_card_ready,
            // 自更新（桌面端 + 安卓端同一套，见 `src/update/`）。
            update::update_state,
            update::update_check,
            update::update_dismiss,
            update::update_apply,
        ])
        .setup(|app| {
            // 移动端：应用私有目录只有 Tauri 的平台插件知道，所以状态推迟到这里建 —— 先把
            // 目录经 `config::data_dir` 的既有覆盖口固定下来，再走同一条 `boot_state`。
            #[cfg(mobile)]
            {
                let private_dir = app.path().app_data_dir();
                if let Ok(dir) = &private_dir {
                    // 再落一层同名叶子：`app_data_dir` 在 Android 上是应用数据根
                    // （`/data/user/0/<包名>`），Android 自己会在那里放 `files/`、`cache/`、
                    // `shared_prefs/` —— 我们的 `config.toml`/`identity.pem`/`logs/` 不该跟它们
                    // 混在一起。加这一层后与桌面 `%LOCALAPPDATA%\OrbDrop` 同构。
                    std::env::set_var("ORBDROP_DATA_DIR", dir.join("OrbDrop"));
                }
                // 顺序要紧：`boot_state` 第一件事就是 `log::init_log`，所以"数据目录落在哪"
                // 这行只能在它之后记 —— 之前记还没有 subscriber，等于白记。
                let state = boot_state();
                match &private_dir {
                    Ok(dir) => info!(dir = %dir.display(), "数据目录（应用私有）"),
                    // 拿不到不是致命错误：退到临时目录照样能跑，只是不持久。
                    Err(e) => error!("拿不到应用私有目录，数据将落在临时目录（不持久）: {e}"),
                }
                app.manage(state);
            }

            // Store the AppHandle so WS events can be emitted.
            let state_arc = app.state::<Arc<AppState>>();
            *state_arc.app_handle.lock() = Some(app.handle().clone());

            // 自更新：填本机版本、清上次更新留下的残渣、安排一次静默检查（延迟 8 秒）。
            // 放在这里而不是更早：两条平台路径的状态都已经建好（上面 desktop 的
            // `boot_state` / mobile 的私有目录那条），`update` 里要读配置也读得到。
            // 测量模式禁掉自动更新，避免采样实例访问公网。
            if config::measure_mode() {
                info!("测量模式：隔离后台任务（自动更新/发现/镜像/快捷键/粘贴清理均跳过）");
            } else {
                update::init(app.handle());
            }

            // 剪贴板同步轮询（只读/写系统剪贴板，不落盘内容）；测量模式不启动。
            if !config::measure_mode() {
                crate::clipboard_sync::start_watcher(state_arc.inner().clone());
            }

            // 透明无边框窗口在 Win11 上会带一条系统绘制的 1px 边框（沿 OS 圆角露在面板外，
            // 每次改窗口尺寸重画 → 表现为窗口最外缘闪烁的线），启动时抹掉。
            #[cfg(desktop)]
            {
                match app.get_webview_window("main") {
                    Some(win) => {
                        match orb_window::strip_os_frame(&win) {
                            Ok(()) => debug!("已抹掉系统窗口边框与系统圆角"),
                            Err(e) => warn!("抹掉系统窗口边框失败: {e}"),
                        }
                        // Windows：关掉 WebView2 原生浏览器快捷键（Ctrl+F 查找栏、Ctrl+P、Ctrl+R/F5、
                        // 缩放、开发者工具等）；文本编辑快捷键保留。失败只记日志，不拦启动。
                        #[cfg(windows)]
                        match orb_window::disable_browser_accelerator_keys(&win) {
                            Ok(()) => debug!("已关闭 WebView2 浏览器快捷键（保留文本编辑快捷键）"),
                            Err(e) => warn!("关闭 WebView2 浏览器快捷键失败: {e}"),
                        }
                    }
                    None => warn!("未找到 main 窗口，跳过系统边框处理"),
                }

                // macOS：不占 Dock / 菜单栏，悬浮窗在所有空间（含别人的全屏空间）可见。
                // 失败只记日志：窗口已经出来了，最坏情况是它只在本桌面可见，不该拦住启动。
                #[cfg(target_os = "macos")]
                match orb_window::setup_macos(app) {
                    Ok(()) => info!("macOS 窗口外壳已就绪（Accessory + 全空间浮层）"),
                    Err(e) => warn!("macOS 窗口外壳设置失败: {e}"),
                }

                // 窗口不在任务栏露面了，托盘是唯一的窗口外入口 —— 菜单得在这里就位，
                // 晚一步（比如等前端起来再挂）用户手上就有个没有出口的进程。
                match tray::setup(app.handle()) {
                    Ok(()) => info!("托盘菜单已就绪（右键可退出）"),
                    Err(e) => warn!("托盘菜单挂载失败: {e}"),
                }

                // 全局显隐快捷键：与托盘同一批窗口外入口。注册失败不拦启动 ——
                // 设置页会显示"未生效"，用户换一个组合即可（见 `shortcut::status`）。
                // 测量模式不占用系统全局热键。
                if config::measure_mode() {
                    info!("测量模式：跳过全局快捷键注册");
                } else if let Err(e) = shortcut::setup(app.handle()) {
                    warn!("全局显隐快捷键未生效: {e}");
                }
            }

            // 悬浮球回到上次的位置；没有记录（首启）就放到默认落位（右上 1/3）
            #[cfg(desktop)]
            place_orb_on_startup(app.handle());

            // 纯托盘模式（设置里关闭了悬浮窗）：启动时直接把主窗口藏到托盘，只留托盘入口；
            // 之后通过托盘菜单/左键、托盘悬停卡片、全局快捷键或第二份实例展开面板。
            #[cfg(desktop)]
            {
                let hidden_for_tray = app
                    .try_state::<Arc<AppState>>()
                    .map(|state| !state.config.lock().show_orb)
                    .unwrap_or(false);
                if hidden_for_tray {
                    if let Some(win) = app.get_webview_window("main") {
                        match orb_window::hide_for_tray(&win) {
                            Ok(()) => info!("纯托盘模式：启动时隐藏主窗口，仅保留托盘入口"),
                            Err(e) => warn!("纯托盘模式：启动隐藏主窗口失败: {e}"),
                        }
                    }
                }
            }

            // 运行中的兜底：窗口被系统藏起来 / 被最小化 / 落在所有显示器之外 / 显示器拓扑变了，
            // 都得有人把它叫回来（上面那次落位只管启动那一刻，见 `start_orb_watchdog`）。
            #[cfg(desktop)]
            start_orb_watchdog(app.handle().clone());

            // 粘贴图片的暂存目录：清掉上次留下的过期文件（草稿只活在内存里，进程一退，
            // 那些还没发出去的图就只剩这一个回收时机了，见 `paste::MAX_AGE`）。
            // 离线队列仍引用着的路径（实况静态提取产物可能等对端上线超过 7 天）要排除。
            // 测量模式跳过：采样实例不能清理普通实例的暂存目录（`paste_dir` 也做实例隔离）。
            if !config::measure_mode() {
                let protected = app
                    .try_state::<Arc<AppState>>()
                    .map(|state| {
                        // 未完成队列引用的暂存路径 + 已持久化聊天文件消息引用的暂存路径
                        // （发送侧历史气泡的预览/打开/重发都还指着它们）一并保护。
                        let mut paths = state.push.out.referenced_paths();
                        paths.extend(state.chat.referenced_paths());
                        paths
                    })
                    .unwrap_or_default();
                paste::sweep_protecting(&protected);
            }
            // 会话里图片消息的**内容**：清掉没人引用的（消息被裁剪、写了一半进程没了、
            // 旧版本留下的，见 `blobs`）。这一条要排在状态建好之后 —— 它要读两份账本。
            if let Some(state) = app.try_state::<Arc<AppState>>() {
                chat::sweep_blobs(&state);
            }

            // 镜像（桌面拖对端项 + 移动端「打开」的缓存槽）：
            // 测量模式跳过注册/连接 CFAPI 同步根、镜像回收与写回清理 —— 同步根注册是
            // 系统级持久状态，采样进程被强制结束时无法保证注销，会残留并污染后续运行。
            if !config::measure_mode() {
                // 先把（桌面）provider 接上 —— 上次退出时如果有未写回副本没导出成功，镜像树与
                // 注册会被保留下来；先连接，后面的 sweep/prune 才能读到这些占位符并保住登记。
                // 失败只记日志 —— 拖放那条路会当场把原因报给用户。
                #[cfg(desktop)]
                {
                    mirror::ensure_ready(state_arc.inner().clone());
                }
                mirror::sweep();
                // 镜像回收之后再清一次写回登记：本地副本确实不在的才删。运行期不删
                // （编辑器原子保存会短暂让路径消失）。
                mirror::writeback::prune_missing();
                mirror::start_sweeper();
            }
            // 更新记录内存合并、2s 落一次盘：watcher 可能一秒内改几千个文件，不能每条都写盘。
            {
                let history_state = state_arc.inner().clone();
                crate::task::spawn("share history flush", async move {
                    loop {
                        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                        history_state.history.flush_if_dirty();
                    }
                });
            }
            // 共享项回收站：启动时惰性清理过期条目（容量/过期清理不阻塞启动）。
            {
                let trash_state = state_arc.inner().clone();
                crate::task::spawn("share trash cleanup", async move {
                    let _ = tauri::async_runtime::spawn_blocking(move || {
                        let limits = crate::share::trash::TrashLimits::from_config(
                            &trash_state.config.lock(),
                        );
                        trash_state
                            .trash
                            .cleanup(&limits, crate::chat::now_ms() as i64);
                    })
                    .await;
                });
            }

            setup_server_task(app.handle());
            // 自动写回要等本机 HTTP 服务起来（对端来拉字节），排在 setup_server_task 之后；
            // 启动时如果有上次留下的脏副本，轮询会在安静窗口后自动补写。
            // 测量模式不启动自动写回。
            if !config::measure_mode() {
                mirror::auto::start(state_arc.inner().clone(), app.handle().clone());
            }

            // 尽早把 BC 的 profile 文件立起来（含所有已配对设备）：
            // BC 只在启动时登记 profile 文件，晚了就得等它重启才认。
            #[cfg(desktop)]
            {
                let written = bc::provision_profiles(&state_arc);
                // 没有已配对设备时 `written == 0`：这一跑什么都没写，不是事件。
                if written > 0 {
                    info!(written, "启动预写 BeyondCompare profile 完成");
                }

                // `setup_server_task` 是异步起的：上面这一跑的时候 `server_port` 可能还是 0，
                // 于是只写了骨架、没写 profile（真机 BC 5.2.6 踩到：文件里没有条目 ->
                // 「配置文件找不到 / 文件夹不可用」）。等端口真的落下来再补一次，保证
                // BC 在应用之后启动时 profile 已经在了。
                //
                // 这段在 Windows 也跑：`provision_profiles` 是幂等的，端口已就绪时第二次
                // 调用只做复核、不重写文件；第一次若跑在端口之前，它把缺的 profile 补上。
                // 不改变 Windows 的目录/命名规则。
                let state = state_arc.inner().clone();
                tauri::async_runtime::spawn(async move {
                    for _ in 0..30 {
                        if state
                            .server_port
                            .load(std::sync::atomic::Ordering::SeqCst)
                            != 0
                        {
                            break;
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                    }
                    let written = bc::provision_profiles(&state);
                    if written > 0 {
                        info!(written, "服务起来后补写 BeyondCompare profile 完成");
                    }
                });
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app, event| {
            // macOS：用户再次双击 .app（或在 Finder 里点它）时，LaunchServices 不会起第二个
            // 进程，而是给已经在跑的那个送 `applicationShouldHandleReopen`。单实例插件收不到
            // 这一跳，得在这里把悬浮球叫回台面 —— 不然「再点一次没反应」就是必然。
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen { .. } = event {
                tray_card::hide_card(app);
                if let Some(win) = app.get_webview_window("main") {
                    if let Err(e) = orb_window::raise(&win) {
                        warn!("Reopen 叫回悬浮球失败: {e}");
                    }
                }
                if let Err(e) = app.emit(ws::events::ui::ORB_SHOW, ()) {
                    warn!("Reopen 的展开事件发不出去: {e}");
                }
                if !config::measure_mode() {
                    update::wake();
                }
            }

            // 退出时松开镜像连接。**注册留着**：注册一次长期存在（注销是 O(N)，实测 10,100 个
            // 占位符 1.9 s），下次启动 `mirror::ensure_ready` 只做连接；注销属于卸载路径。
            if let tauri::RunEvent::Exit = event {
                // 退出前发 mDNS 告别包（TTL=0）：不注销的话对端要把这台设备当"还在网上"
                // 一直留到 PTR TTL（4500s）。调试/联调实例尤其明显 —— 它们用的是临时数据
                // 目录，下次启动就换 id，旧行只会越积越多。
                let state = app.state::<Arc<AppState>>();
                state.history.flush_if_dirty();
                release_mdns(state.inner());
                // 看门狗跟着退场（它每一拍都会查窗口，退出后那些查询没有意义）
                #[cfg(desktop)]
                ORB_WATCHDOG_GEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                // 测量模式没有注册同步根，也不做镜像回收。
                #[cfg(desktop)]
                if !config::measure_mode() {
                    mirror::shutdown();
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 单文件共享项根没有父目录：写回目标的名字必须取工作副本文件名，不能是空串。
    #[test]
    fn writeback_target_uses_the_copy_name_for_a_single_file_share_root() {
        let opened = crate::mirror::writeback::OpenedCopy {
            peer_id: "peer".into(),
            share_id: "share".into(),
            path: String::new(),
            local: std::path::PathBuf::from("mirror/work/report.pdf"),
            rev: Some("7-18f".into()),
            size: Some(7),
            mtime_ms: None,
            local_size: Some(7),
            local_mtime_ms: None,
            dirty: false,
        };
        assert_eq!(
            writeback_target("", &opened).unwrap(),
            (String::new(), "report.pdf".to_string())
        );

        let opened = crate::mirror::writeback::OpenedCopy {
            path: "dir/a.txt".into(),
            ..opened
        };
        assert_eq!(
            writeback_target("dir/a.txt", &opened).unwrap(),
            ("dir".to_string(), "a.txt".to_string())
        );
    }

    /// 测量状态摘要要带上脚本校验所需的字段：测量模式标识、能力标记、实例标识与回环监听信息。
    #[test]
    fn measure_state_reports_capability_instance_and_listen_address() {
        let dir = crate::test_support::TestDir::new("measure_state");
        std::fs::create_dir_all(&dir).unwrap();
        let state = Arc::new(AppState::new(
            crate::config::test_config(),
            dir.join("config.toml"),
        ));
        let expected_id = state.own_id().to_string();
        let boot = measure_state_json(&state, None);
        assert_eq!(boot["measureMode"], true);
        assert_eq!(boot["capability"], config::MEASURE_CAPABILITY);
        assert_eq!(boot["instanceId"], expected_id);
        assert_eq!(boot["pid"], std::process::id());
        assert!(boot.get("listenAddress").is_none());

        let listening = measure_state_json(&state, Some(("127.0.0.1", 43210)));
        assert_eq!(listening["listenAddress"], "127.0.0.1");
        assert_eq!(listening["port"], 43210);
    }

    /// F-71：拉黑会移除设备行并持久化拒绝名单；解除拉黑后按最后已知地址补回未绑定行。
    #[test]
    fn block_and_unblock_peer_round_trip() {
        let dir = crate::test_support::TestDir::new("block_cmd");
        std::fs::create_dir_all(&dir).unwrap();
        let state = Arc::new(AppState::new(
            crate::config::test_config(),
            dir.join("config.toml"),
        ));
        let token = "ab".repeat(32);
        let fingerprint = "cd".repeat(32);
        crate::credential::set_peer_credential("blocked-peer", &token, &fingerprint).unwrap();
        state.add_peer_book(PeerDevice {
            id: "blocked-peer".into(),
            name: "爱打扰的设备".into(),
            ip: "10.0.0.9".into(),
            port: 3890,
            online: true,
            paired: true,
            ..Default::default()
        });
        assert!(state.get_peer("blocked-peer").is_some());

        block_peer_impl(&state, "blocked-peer").expect("block");
        assert!(state.is_blocked("blocked-peer"));
        assert!(state.get_peer("blocked-peer").is_none(), "设备行已移除");
        assert!(state.config.lock().known_peers.get("blocked-peer").is_none());
        let entry = state
            .config
            .lock()
            .blocked_peers
            .iter()
            .find(|b| b.id == "blocked-peer")
            .cloned()
            .expect("拒绝名单已落配置");
        assert_eq!((entry.name.as_str(), entry.ip.as_str()), ("爱打扰的设备", "10.0.0.9"));
        assert_eq!(
            entry.token_hash,
            crate::credential::token_digest(&token),
            "拉黑要记住旧 token 的哈希，才能把入站请求伪装成本机离线"
        );
        assert_eq!(entry.fingerprint, fingerprint, "拉黑要记住旧证书指纹");
        assert!(!crate::credential::has_peer("blocked-peer"), "本机凭据已撤销");
        assert_eq!(
            state
                .blocked_peer_for_identity(Some(&token), None)
                .as_deref(),
            Some("blocked-peer"),
            "旧 token 仍可被识别为拉黑设备"
        );
        assert_eq!(
            state
                .blocked_peer_for_identity(None, Some(&fingerprint))
                .as_deref(),
            Some("blocked-peer"),
            "无 token 的探活凭证书指纹也能识别"
        );

        unblock_peer_impl(&state, "blocked-peer").expect("unblock");
        assert!(!state.is_blocked("blocked-peer"));
        assert!(
            state
                .blocked_peer_for_identity(Some(&token), Some(&fingerprint))
                .is_none(),
            "解除拉黑后不再伪装离线：对端探活会拿到 pairedAs=null，自动降级为未匹配"
        );
        let row = state.get_peer("blocked-peer").expect("解除后补回一行");
        assert_eq!(row.name, "爱打扰的设备");
        assert!(!row.paired, "解除拉黑不会恢复旧配对关系");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 设备视角批量授权：`None` 材料化为当前所有已配对设备（目标用请求权限、其他沿用共享项默认），
    /// `Some` 只追加/更新目标并保留既有授权；一次落盘后内存与磁盘一致。
    #[test]
    fn set_device_share_access_materializes_and_preserves_other_grants() {
        let dir = crate::test_support::TestDir::new("device_share_access_cmd");
        std::fs::create_dir_all(&dir).unwrap();
        let mut share_all = ShareItem::new(dir.join("all"));
        share_all.id = "share-all".into();
        share_all.allow_write_back = true;
        share_all.include_hidden = false;
        let mut share_scoped = ShareItem::new(dir.join("scoped"));
        share_scoped.id = "share-scoped".into();
        share_scoped.peer_access = Some(vec![SharePeerGrant {
            peer_id: "peer-b".into(),
            allow_write_back: false,
            include_hidden: true,
        }]);
        let config = crate::config::Config {
            device_id: "own-device".into(),
            shares: vec![share_all, share_scoped],
            ..Default::default()
        };
        let state = Arc::new(AppState::new(config, dir.join("config.toml")));
        for (id, paired) in [("peer-a", true), ("peer-b", true), ("peer-c", false)] {
            state.add_peer_book(PeerDevice {
                id: id.into(),
                name: id.into(),
                paired,
                ..Default::default()
            });
        }
        let req = SetDeviceShareAccessRequest {
            peer_id: "peer-a".into(),
            changes: vec![
                DeviceShareAccessChange {
                    share_id: "share-all".into(),
                    visible: true,
                    allow_write_back: false,
                    include_hidden: true,
                },
                DeviceShareAccessChange {
                    share_id: "share-scoped".into(),
                    visible: true,
                    allow_write_back: true,
                    include_hidden: false,
                },
            ],
        };
        set_device_share_access_impl(&state, req).expect("apply device share access");

        let saved = crate::config::load_config_at(&state.config_path);
        let all = saved.shares.iter().find(|s| s.id == "share-all").unwrap();
        let grants = all.peer_access.as_ref().expect("材料化为仅指定设备");
        assert!(!grants.iter().any(|g| g.peer_id == "peer-c"), "未配对设备不进授权表");
        let a = grants.iter().find(|g| g.peer_id == "peer-a").unwrap();
        let b = grants.iter().find(|g| g.peer_id == "peer-b").unwrap();
        assert!(!a.allow_write_back && a.include_hidden, "目标设备使用请求里的权限");
        assert!(b.allow_write_back && !b.include_hidden, "其他已配对设备沿用共享项默认");

        let scoped = saved.shares.iter().find(|s| s.id == "share-scoped").unwrap();
        let grants = scoped.peer_access.as_ref().unwrap();
        let b = grants.iter().find(|g| g.peer_id == "peer-b").unwrap();
        let a = grants.iter().find(|g| g.peer_id == "peer-a").unwrap();
        assert!(!b.allow_write_back && b.include_hidden, "其他设备的原有授权原样保留");
        assert!(a.allow_write_back && !a.include_hidden);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 设备视角的命令校验与幂等：未配对/不可见设备拒绝；未知共享项整批不生效；与「所有设备」
    /// 一致的提交保持 `None`，不悄悄改成指定设备；只有一台设备时取消可见得到 `Some([])`。
    #[test]
    fn set_device_share_access_rejects_invalid_and_is_idempotent() {
        let dir = crate::test_support::TestDir::new("device_share_access_guards");
        std::fs::create_dir_all(&dir).unwrap();
        let mut share = ShareItem::new(dir.join("share"));
        share.id = "share-1".into();
        share.allow_write_back = true;
        share.include_hidden = false;
        let config = crate::config::Config {
            device_id: "own-device".into(),
            shares: vec![share],
            ..Default::default()
        };
        let state = Arc::new(AppState::new(config, dir.join("config.toml")));
        state.add_peer_book(PeerDevice {
            id: "peer-a".into(),
            name: "A".into(),
            paired: true,
            ..Default::default()
        });
        state.add_peer_book(PeerDevice {
            id: "peer-unpaired".into(),
            name: "U".into(),
            paired: false,
            ..Default::default()
        });

        let unpaired = SetDeviceShareAccessRequest {
            peer_id: "peer-unpaired".into(),
            changes: vec![DeviceShareAccessChange {
                share_id: "share-1".into(),
                visible: false,
                allow_write_back: false,
                include_hidden: false,
            }],
        };
        assert!(set_device_share_access_impl(&state, unpaired).is_err());

        let unknown = SetDeviceShareAccessRequest {
            peer_id: "peer-a".into(),
            changes: vec![
                DeviceShareAccessChange {
                    share_id: "share-1".into(),
                    visible: false,
                    allow_write_back: false,
                    include_hidden: false,
                },
                DeviceShareAccessChange {
                    share_id: "missing".into(),
                    visible: false,
                    allow_write_back: false,
                    include_hidden: false,
                },
            ],
        };
        assert!(set_device_share_access_impl(&state, unknown).is_err());
        assert_eq!(
            state.config.lock().shares[0].peer_access, None,
            "整批校验失败不能留下半截修改"
        );

        let noop = SetDeviceShareAccessRequest {
            peer_id: "peer-a".into(),
            changes: vec![DeviceShareAccessChange {
                share_id: "share-1".into(),
                visible: true,
                allow_write_back: true,
                include_hidden: false,
            }],
        };
        set_device_share_access_impl(&state, noop).expect("noop");
        assert_eq!(state.config.lock().shares[0].peer_access, None);

        let hide_only = SetDeviceShareAccessRequest {
            peer_id: "peer-a".into(),
            changes: vec![DeviceShareAccessChange {
                share_id: "share-1".into(),
                visible: false,
                allow_write_back: true,
                include_hidden: false,
            }],
        };
        set_device_share_access_impl(&state, hide_only).expect("hide");
        assert_eq!(state.config.lock().shares[0].peer_access, Some(vec![]));
        let saved = crate::config::load_config_at(&state.config_path);
        assert_eq!(saved.shares[0].peer_access, Some(vec![]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 同一台机器既跑 OrbDrop 又开着 LocalSend：两条发现结果只能剩 OrbDrop 一行。
    ///
    /// 两条协议的监听端口本来就不一样（LocalSend 53317 / OrbDrop 主端口），所以单靠
    /// `ip:port` 合不上；主判据是 LocalSend 握手证书指纹 == OrbDrop 身份证书指纹。
    #[test]
    fn a_localsend_row_is_hidden_behind_the_same_orbdrop_device() {
        let fingerprint = "ab".repeat(32);
        let peer = PeerDevice {
            id: "peer-a".into(),
            name: "PC-A".into(),
            ip: "192.168.1.9".into(),
            port: 3890,
            online: true,
            paired: true,
            ..Default::default()
        };
        let duplicate_ids = HashSet::from([crate::localsend::id_for_fingerprint(&fingerprint)]);
        let same_device = serde_json::json!({
            "id": crate::localsend::id_for_fingerprint(&fingerprint),
            "ip": "192.168.1.9",
            "port": 53317,
        });
        assert!(
            is_duplicate_localsend_row(&same_device, &[peer.clone()], &duplicate_ids),
            "同一枚证书指纹 = 同一台设备，端口不同也要合掉"
        );

        // 老版本对端没在 TXT 里报 `fp`：端点相同的兜底仍然成立。
        let same_endpoint =
            serde_json::json!({ "id": "ls-other", "ip": "192.168.1.9", "port": 3890 });
        assert!(is_duplicate_localsend_row(
            &same_endpoint,
            &[peer.clone()],
            &HashSet::new()
        ));

        // 另一台只开了 LocalSend 的机器：保留它。
        let other = serde_json::json!({ "id": "ls-other", "ip": "192.168.1.10", "port": 53317 });
        assert!(!is_duplicate_localsend_row(&other, &[peer], &duplicate_ids));
    }

    /// 真实设备表走一遍：同一台机器的 OrbDrop 行与 LocalSend 行只留 OrbDrop；
    /// 只开了 LocalSend 的邻居照旧出现。
    #[test]
    fn device_list_keeps_one_row_per_machine_across_protocols() {
        let dir = crate::test_support::TestDir::new("dedupe_lib");
        std::fs::create_dir_all(&dir).unwrap();
        let state = Arc::new(AppState::new(
            crate::config::Config {
                device_id: "own-dedupe".into(),
                device_name: "OWN".into(),
                ..Default::default()
            },
            dir.join("config.toml"),
        ));
        state.config.lock().localsend_enabled = true;
        state.upsert_peer(&PeerDevice {
            id: "peer-a".into(),
            name: "PC-A".into(),
            ip: "192.168.1.9".into(),
            port: 3890,
            online: true,
            ..Default::default()
        });
        let fingerprint = "cd".repeat(32);
        state.note_mdns_fingerprint("peer-a", &fingerprint);

        let now = std::time::Instant::now();
        let add_localsend = |fp: &str, ip: &str| {
            state.localsend.upsert(crate::localsend::LocalSendPeer {
                id: crate::localsend::id_for_fingerprint(fp),
                fingerprint: fp.to_string(),
                alias: "PC".into(),
                device_model: None,
                device_type: None,
                ip: ip.to_string(),
                port: 53317,
                protocol: "https".into(),
                download: false,
                online: true,
                seen_at: now,
                last_seen: now,
                certified: true,
            });
        };
        // 同一台机器：证书指纹与 mDNS TXT 相同，端口不同。
        add_localsend(&fingerprint, "192.168.1.9");
        // 另一台只开 LocalSend 的邻居。
        let neighbor = "ef".repeat(32);
        add_localsend(&neighbor, "192.168.1.10");

        let rows = merged_device_rows(&state);
        assert!(
            rows.iter()
                .any(|r| r["id"] == "peer-a" && r["transport"] == "orbdrop"),
            "OrbDrop 行必须在"
        );
        let ls: Vec<_> = rows
            .iter()
            .filter(|r| r["transport"] == "localsend")
            .collect();
        assert_eq!(ls.len(), 1, "同一台机器只剩 OrbDrop 行：{rows:?}");
        assert_eq!(
            ls[0]["id"],
            crate::localsend::id_for_fingerprint(&neighbor),
            "留下的应是不在任何 OrbDrop 设备上的那一行"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 一个临时共享项根：`a.txt` + `sub/` + 一个 `.hidden`（后者 `/tree` 与计数都跳过）。
    ///
    /// **每个调用各拿一个目录**：只按 pid 取名字的话，同进程里两个用它的用例并行跑会互相
    /// `remove_dir_all`（实测：`probe_share` 那两个用例会偶发少看到文件）。
    fn fixture_dir() -> crate::test_support::TestDir {
        let dir = crate::test_support::TestDir::new("probe");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("a.txt"), b"hello world").unwrap(); // 11 字节
        std::fs::write(dir.join(".hidden"), b"x").unwrap();
        dir
    }

    /// 对端给的文件名只接受**单个普通组件**：合法名字原样保留，绝对/UNC/盘符/`..`/ADS/
    /// Windows 保留名一律拒绝。这条是 P0 下载落盘路径逃逸的回归。
    #[test]
    fn peer_download_names_cannot_escape_the_download_dir() {
        for good in ["report.txt", "中文 文件.pdf", ".hidden", "a.b.c", "v1.2"] {
            assert_eq!(safe_download_name(good), Ok(good.to_string()));
        }
        for bad in ["", ".", "..", "a/b", "/etc/passwd", "a\0b"] {
            assert!(
                safe_download_name(bad).is_err(),
                "必须拒绝越界文件名: {bad:?}"
            );
        }
        #[cfg(windows)]
        for bad in [
            "a\\b",
            "C:\\Windows\\Temp\\pwn.exe",
            "..\\..\\Users\\Public\\pwn.exe",
            "\\\\server\\share\\pwn.exe",
            "a:b",
            "CON",
            "NUL.txt",
            "COM1",
            "x. ",
            "x.",
        ] {
            assert!(
                safe_download_name(bad).is_err(),
                "Windows 越界/保留名/结尾点空格必须拒绝: {bad:?}"
            );
        }
        #[cfg(unix)]
        for ok in [
            "12:30.log",
            "C:foo",
            "a\\b",
            "C:\\Windows\\Temp\\pwn.exe",
            "\\\\server\\share\\pwn.exe",
        ] {
            assert_eq!(
                safe_download_name(ok),
                Ok(ok.to_string()),
                "Unix 上这些是合法文件名，不能被误伤"
            );
        }
    }

    /// 卡片副标题的那两个数：目录给**直接**子项数（跳过 `.` 开头的项，与 `/tree` 展开后
    /// 看到的行数一致），文件给大小；两者互斥，拿不到时是 `None`（界面退回「文件夹 / 文件」）。
    #[test]
    fn probe_share_counts_one_level_and_sizes_files() {
        let dir = fixture_dir();
        let share = ShareItem::new(dir.pathbuf());

        let probe = probe_share(&share.path);
        assert!(probe.available);
        assert!(probe.is_dir);
        assert_eq!(probe.item_count, Some(2), "a.txt + sub；.hidden 不计入");
        assert_eq!(probe.size, None, "目录不给大小：那是递归遍历");

        let file_probe = probe_share(&dir.join("a.txt"));
        assert!(file_probe.available);
        assert!(!file_probe.is_dir);
        assert_eq!(file_probe.size, Some(11));
        assert_eq!(file_probe.item_count, None, "文件不给子项数");

        let gone = probe_share(&dir.join("no-such-entry"));
        assert_eq!(
            (gone.available, gone.is_dir, gone.size, gone.item_count),
            (false, false, None, None),
            "路径没了：标成不可达，不猜类型；仍保留共享项"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 共享根被删除后**保留共享项**，只把它标成不可用；重新创建路径后恢复可用。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn missing_share_root_stays_in_the_list_and_recovers() {
        let base = fixture_dir();
        let share = ShareItem::new(base.pathbuf());
        let mut config = crate::config::test_config();
        config.shares.push(share.clone());
        let config_path = crate::test_support::TestFile::new("availability_cfg", "config.toml");
        let state = Arc::new(AppState::new(config, config_path.pathbuf()));
        crate::share::watcher::watch_share(&state, &share.id, share.path.clone());

        std::fs::remove_dir_all(&base).unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(2600)).await;
        assert!(
            state.config.lock().shares.iter().any(|s| s.id == share.id),
            "共享根没了也不能把共享项从本机列表删掉"
        );
        assert!(!probe_share(&share.path).available, "应标记为路径不可用");

        std::fs::create_dir_all(&base).unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(2600)).await;
        assert!(probe_share(&share.path).available, "重建路径后应恢复可用");

        crate::share::watcher::unwatch_share(&state, &share.id);
        let _ = std::fs::remove_dir_all(&base);
        let _ = std::fs::remove_file(&config_path);
    }

    /// 字段名是前端能看到的一切（`ShareItem.isDir` / `itemCount` / `size`）：改错了整张卡
    /// 会退化成「文件」，而且不报错。
    #[test]
    fn share_item_dto_keeps_its_wire_field_names() {
        let dir = fixture_dir();
        let share = ShareItem::new(dir.pathbuf());
        let json =
            serde_json::to_value(ShareItemDto::new(&share, probe_share(&share.path))).unwrap();
        assert_eq!(json["isDir"], true);
        assert_eq!(json["available"], true);
        assert_eq!(json["allowWriteBack"], true, "新共享项默认允许对端写回");
        assert_eq!(json["itemCount"], 2);
        assert!(json["size"].is_null(), "目录的大小是 null，不是 0");

        let missing = ShareItem::new(dir.join("no-such-entry"));
        let gone = serde_json::to_value(ShareItemDto::new(
            &missing,
            probe_share(&missing.path),
        ))
        .unwrap();
        assert_eq!(gone["available"], false);
        assert_eq!(gone["isDir"], false, "不可达时不要猜成文件");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 单文件共享项根的完整写回：A 打开 B 的共享根文件（手工登记工作副本）→
    /// `perform_writeback` → B 的共享文件被整份替换 → 历史 actor 是 A。
    ///
    /// 这条用例会改 `ORBDROP_DATA_DIR`（写回登记/历史/凭据都在里面），所以**默认 ignore**，
    /// 只允许单独跑：
    /// `cargo test --lib single_file_share_writeback_end_to_end -- --ignored --test-threads=1`
    #[ignore = "manual e2e: sets ORBDROP_DATA_DIR; run alone with --ignored --test-threads=1"]
    #[tokio::test]
    async fn single_file_share_writeback_end_to_end() {
        fn free_port() -> u16 {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind ephemeral");
            listener.local_addr().expect("local_addr").port()
        }

        crate::net::install_crypto_provider();
        let data_dir = crate::test_support::TestDir::new("sf_writeback_data");
        // 写回登记、历史、凭据、chat-vault 都走 data_dir；这条用例单独跑，结束时还原。
        std::env::set_var("ORBDROP_DATA_DIR", data_dir.path());

        let root = crate::test_support::TestDir::new("sf_writeback_root");
        let share_dir = root.join("share");
        std::fs::create_dir_all(&share_dir).unwrap();
        let share_file = share_dir.join("report.txt");
        std::fs::write(&share_file, b"old content").unwrap();
        let save_dir = root.join("save");
        std::fs::create_dir_all(&save_dir).unwrap();
        let (port_a, port_b) = (free_port(), free_port());
        let mut cfg_a = crate::config::test_config();
        cfg_a.download_dir = save_dir.clone();
        let mut cfg_b = crate::config::test_config();
        cfg_b.download_dir = save_dir.clone();
        let state_a = Arc::new(AppState::new(cfg_a, root.join("a.toml")));
        let state_b = Arc::new(AppState::new(cfg_b, root.join("b.toml")));
        let port_a = crate::server::start_server_loopback(state_a.clone(), port_a)
            .await
            .expect("A server");
        let port_b = crate::server::start_server_loopback(state_b.clone(), port_b)
            .await
            .expect("B server");

        let a_id = state_a.config.lock().device_id.clone();
        let b_id = state_b.config.lock().device_id.clone();
        const TOKEN: &str = "f0e1d2c3b4a5968778695a4b3c2d1e0f";
        crate::credential::set_peer(&b_id, TOKEN).unwrap();
        crate::credential::set_peer(&a_id, TOKEN).unwrap();
        for (state, peer_id, peer_name, port) in [
            (state_a.clone(), b_id.clone(), "PC-SF-B", port_b),
            (state_b.clone(), a_id.clone(), "PC-SF-A", port_a),
        ] {
            state.add_peer_book(PeerDevice {
                id: peer_id,
                name: peer_name.into(),
                ip: "127.0.0.1".into(),
                port,
                online: true,
                paired: true,
                auto_connect: false,
                paused: false,
                relay: None,
            });
        }

        let mut share = ShareItem::new(share_file.clone());
        share.broadcast_enabled = true;
        let share_id = share.id.clone();
        state_b.config.lock().shares.push(share);
        crate::share::watcher::watch_share(&state_b, &share_id, share_file.clone());

        crate::ws::ensure_link_now(&state_a, &b_id);
        assert!(
            wait_until_async(|| {
                let (a, b) = (state_a.clone(), state_b.clone());
                let (a_id, b_id) = (a_id.clone(), b_id.clone());
                async move {
                    a.ws.has_connection(&b_id) && b.ws.has_connection(&a_id)
                }
            })
            .await,
            "长连接没建立"
        );

        // 模拟 open_peer_file：工作副本 + 登记（真实打开链路里的同一份账）。
        let meta = std::fs::metadata(&share_file).unwrap();
        let work = crate::mirror::root()
            .join(&b_id)
            .join(&share_id)
            .join("work")
            .join("report.txt");
        std::fs::create_dir_all(work.parent().unwrap()).unwrap();
        std::fs::write(&work, b"edited on A").unwrap();
        let mtime_ms = meta
            .modified()
            .unwrap()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        crate::mirror::writeback::record_opened(
            &b_id,
            &share_id,
            "",
            &crate::mirror::PlacedItem {
                path: work.clone(),
                size: Some(meta.len()),
                mtime: Some(mtime_ms / 1000),
                mtime_ms: Some(mtime_ms),
                rev: Some(crate::server::rev_for_metadata(&meta)),
                is_dir: false,
            },
        );

        crate::perform_writeback(
            state_a.clone(),
            b_id.clone(),
            share_id.clone(),
            String::new(),
            None,
            false,
            false,
        )
        .await
        .expect("单文件共享项写回");

        assert_eq!(
            std::fs::read(&share_file).unwrap(),
            b"edited on A",
            "共享根文件必须被整份替换"
        );
        assert_eq!(
            std::fs::read_dir(&share_dir)
                .unwrap()
                .filter_map(|e| e.ok())
                .count(),
            1,
            "共享根旁边不能多出子文件/目录"
        );
        wait_until_async(|| {
            let state = state_b.clone();
            let share_id = share_id.clone();
            let a_id = a_id.clone();
            async move {
                state
                    .history
                    .query_file(&share_id, "", 10)
                    .iter()
                    .any(|entry| entry.actor_id == a_id && entry.source == "upload")
            }
        })
        .await;
        assert!(
            state_b
                .history
                .query_file(&share_id, "", 10)
                .iter()
                .any(|entry| entry.actor_id == a_id && entry.source == "upload"),
            "写回必须记到 A 名下"
        );

        crate::server::stop_server(&state_a).await;
        crate::server::stop_server(&state_b).await;
        crate::credential::remove_peer(&a_id).ok();
        crate::credential::remove_peer(&b_id).ok();
        std::env::remove_var("ORBDROP_DATA_DIR");
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&data_dir);
    }

    /// 手动添加（F-11）：**留空端口**时要在端口段里找到真正答话的那一台，且**跳过本机自己**。
    ///
    /// 搭法照着真实场景：本机先占住起点（`BASE`），对端随后起来、按 S-06 顺延到 `BASE+1`。
    /// 于是"留空端口的添加"必须**跳过 BASE 上那个自己**、找到 `+1` 上的对端 —— 只探起点、
    /// 或者把本机自己也当成对端，都会在这里失败。
    ///
    /// ⚠️ 拨的地址用**本机的内网地址**，不用 `127.0.0.1`：指纹表的键是**地址**（`net::Trust`
    /// 的 `pinned: HashMap<IpAddr, _>`），而同一进程里别的用例早就在 `127.0.0.1` 上钉过别的
    /// 证书（它们用的身份文件与这里不是同一份）—— 用回环就会在 TLS 那一跳被判"指纹不一致"，
    /// 假红。内网地址没有这个污染面。拿不到内网地址（纯离线）就跳过：这条路需要真的握手。
    #[tokio::test]
    async fn manual_add_without_a_port_finds_the_peer_and_skips_itself() {
        const BASE: u16 = 4890;
        let Some(lan) = local_lan_ip() else {
            eprintln!("这台机器没有内网地址（纯离线）：跳过");
            return;
        };
        let lan = lan.to_string();
        let own_dir = crate::test_support::TestDir::new("add_own");
        let peer_dir = crate::test_support::TestDir::new("add_peer");
        std::fs::create_dir_all(&own_dir).unwrap();
        std::fs::create_dir_all(&peer_dir).unwrap();
        // 身份用 `test_config`：这一条**故意绑 0.0.0.0**（它要拨本机的内网地址，见上面那段
        // 说明），所以它是测试里唯一会把监听放到局域网上的地方 —— 名字中立、id 各取各的，
        // 对端看到的只是一台 `orbdrop-test`，不会与真机撞名。
        let own = Arc::new(AppState::new(
            crate::config::test_config(),
            own_dir.join("config.toml"),
        ));
        let peer = Arc::new(AppState::new(
            crate::config::test_config(),
            peer_dir.join("config.toml"),
        ));
        let own_id = own.config.lock().device_id.clone();
        let peer_id = peer.config.lock().device_id.clone();

        let own_port = crate::server::start_server(own.clone(), BASE)
            .await
            .unwrap();
        assert_eq!(own_port, BASE, "本机占住起点");
        let peer_port = crate::server::start_server(peer.clone(), BASE)
            .await
            .unwrap();
        assert_eq!(peer_port, BASE + 1, "对端起在起点上：按 S-06 顺延到 +1");

        // 两个服务器都要**真的答话**了再扫：扫描每一步只等 1.5s（真机上够，满载的测试进程里
        // 不够），先等它起来，这条用例才不会在并行跑时假红。
        let client = crate::net::client();
        for port in [own_port, peer_port] {
            let url = format!("{}/pair/info", crate::net::peer_base(&lan, port));
            let ok = wait_until_async(|| {
                let (client, url) = (client.clone(), url.clone());
                async move {
                    client
                        .get(&url)
                        .send()
                        .await
                        .map(|r| r.status().is_success())
                        .unwrap_or(false)
                }
            })
            .await;
            assert!(ok, "服务器还没起在 {lan}:{port} 上");
        }

        let (found, info) = manual_peer_from(&lan, 0, BASE, &own_id).await.unwrap();
        assert_eq!(
            found,
            BASE + 1,
            "留空端口要扫到真正答话的那一台（自己的那一个跳过）"
        );
        assert_eq!(
            info["id"].as_str(),
            Some(peer_id.as_str()),
            "找到的是对端，不是本机"
        );
        assert_eq!(
            info["port"].as_u64(),
            Some(u64::from(BASE + 1)),
            "回话里是它实际的端口"
        );

        // 明确指到自己头上：报错要说清"是本机自己"，而不是"连不上"（用户才知道错在哪）。
        let self_err = manual_peer_from(&lan, BASE, BASE, &own_id)
            .await
            .unwrap_err();
        assert!(
            self_err.contains("本机自己"),
            "是把本机自己填进来的：{self_err}"
        );

        // 明确给了对端端口就只问那一个。
        assert_eq!(
            manual_peer_from(&lan, BASE + 1, BASE, &own_id)
                .await
                .unwrap()
                .0,
            BASE + 1
        );

        crate::server::stop_server(&own).await;
        crate::server::stop_server(&peer).await;
        let _ = std::fs::remove_dir_all(&own_dir);
        let _ = std::fs::remove_dir_all(&peer_dir);
    }

    /// 手动添加的另一半（F-11）：本机添加对端之后，**对端的设备表里也要有本机这一行**。
    ///
    /// 跨网段那台"添加得上、却只有本机看得见对方"时，它连配对都发起不了（`pair_confirm`
    /// 要求设备行已存在）—— 这条自报补的就是那一半。这里走**真 TLS + 真 HTTP**：路由名、
    /// 字段名、来源地址的算法、以及"对端真的建了一行"只有打过去才知道。地址用**本机的内网
    /// 地址**（理由同 `manual_add_without_a_port_finds_the_peer_and_skips_itself`：回环上那枚
    /// 指纹会被别的用例污染）。
    #[tokio::test]
    async fn a_manual_add_shows_up_on_the_peer_as_an_unbound_row() {
        const BASE: u16 = 4900;
        let Some(lan) = local_lan_ip() else {
            eprintln!("这台机器没有内网地址（纯离线）：跳过");
            return;
        };
        let lan = lan.to_string();
        let own_dir = crate::test_support::TestDir::new("hello_own");
        let peer_dir = crate::test_support::TestDir::new("hello_peer");
        std::fs::create_dir_all(&own_dir).unwrap();
        std::fs::create_dir_all(&peer_dir).unwrap();
        let own = Arc::new(AppState::new(
            crate::config::test_config(),
            own_dir.join("config.toml"),
        ));
        let peer = Arc::new(AppState::new(
            crate::config::test_config(),
            peer_dir.join("config.toml"),
        ));
        let own_id = own.config.lock().device_id.clone();
        let peer_id = peer.config.lock().device_id.clone();

        let own_port = crate::server::start_server(own.clone(), BASE)
            .await
            .unwrap();
        let peer_port = crate::server::start_server(peer.clone(), BASE + 1)
            .await
            .unwrap();
        let client = crate::net::client();
        for port in [own_port, peer_port] {
            let url = format!("{}/pair/info", crate::net::peer_base(&lan, port));
            let ok = wait_until_async(|| {
                let (client, url) = (client.clone(), url.clone());
                async move {
                    client
                        .get(&url)
                        .send()
                        .await
                        .map(|r| r.status().is_success())
                        .unwrap_or(false)
                }
            })
            .await;
            assert!(ok, "服务器还没起在 {lan}:{port} 上");
        }

        // 真机那一步是 `add_peer`：先把对端记进本机地址簿（这一步本机自己那一半就成立了）。
        let target = crate::config::PeerDevice {
            id: peer_id.clone(),
            name: "PC-B".into(),
            ip: lan.clone(),
            port: peer_port,
            online: true,
            paired: false,
            ..Default::default()
        };
        own.add_peer_book(target.clone());

        // 然后是另一半：直接 await（不经过 `crate::task::spawn`）—— 测试里不等后台任务。
        notify_manual_add(own.clone(), target).await;

        let row = peer.get_peer(&own_id).expect("对端设备表里要有本机这一行");
        assert!(!row.paired, "只建行、不建关系");
        assert!(row.online, "刚打过招呼：这一行是活的");
        assert_eq!(row.ip, lan, "地址取对端观察到的 TCP 来源");
        assert_eq!(row.port, own_port, "端口取本机自报的那个（实际在听的那个）");
        // 关系确实没被顺手建立：本机这一侧那一行也还是未绑定。
        assert!(!own.get_peer(&peer_id).unwrap().paired);

        crate::server::stop_server(&own).await;
        crate::server::stop_server(&peer).await;
        let _ = std::fs::remove_dir_all(&own_dir);
        let _ = std::fs::remove_dir_all(&peer_dir);
    }

    /// 本机在局域网上的出口地址（拿不到 = 这台机器没有可用网卡，用它拨号的那几条用例跳过）。
    fn local_lan_ip() -> Option<std::net::IpAddr> {
        let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
        socket.connect("192.0.2.1:9").ok()?;
        let ip = socket.local_addr().ok()?.ip();
        (!ip.is_loopback()).then_some(ip)
    }

    /// 等一个**异步**条件成立（最多 20 秒）。返回是否等到了。
    async fn wait_until_async<F, Fut>(mut f: F) -> bool
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = bool>,
    {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while std::time::Instant::now() < deadline {
            if f().await {
                return true;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        false
    }

    /// 浏览 `_orbdrop._tcp` 若干秒，返回解析到的**服务全名**。
    ///
    /// 每一轮都新建一个 daemon（空缓存）：看到的只能是**此刻真在应答**的那些记录，
    /// 不带任何历史缓存 —— 这是"旧的还在不在网上"唯一诚实的问法。
    async fn browse_fullnames(secs: u64) -> Vec<String> {
        let daemon = match mdns_sd::ServiceDaemon::new() {
            Ok(d) => d,
            Err(e) => {
                eprintln!("mDNS 用不了（跳过）: {e}");
                return Vec::new();
            }
        };
        let rx = match daemon.browse("_orbdrop._tcp.local.") {
            Ok(r) => r,
            Err(e) => {
                eprintln!("mDNS 浏览起不来（跳过）: {e}");
                return Vec::new();
            }
        };
        let mut seen = Vec::new();
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(secs);
        loop {
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            if left.is_zero() {
                break;
            }
            match tokio::time::timeout(left, rx.recv_async()).await {
                Ok(Ok(mdns_sd::ServiceEvent::ServiceResolved(info))) => {
                    seen.push(info.get_fullname().to_string());
                }
                Ok(Ok(_)) => {}
                _ => break,
            }
        }
        let _ = daemon.shutdown();
        seen
    }

    /// **改设备名之后，旧的那条 mDNS 记录必须从网上消失**。
    ///
    /// 这条用例只能是真组播：`ServiceDaemon` **没有 `Drop`**，只把句柄丢掉的话线程还活着、
    /// 注册还在，对端每次解析到它就把旧名字写回设备行一次 —— 表现正是"我改了名字，别人看到
    /// 的还是旧名"。同理 `Registration` 也必须是"注册那一刻的全名"（改过名之后按配置拼出来
    /// 的串已经指不到线上那一条了）。
    #[tokio::test]
    async fn renaming_releases_the_previous_mdns_registration() {
        let dir = crate::test_support::TestDir::new("mdns");
        std::fs::create_dir_all(&dir).unwrap();
        let state = Arc::new(AppState::new(
            crate::config::Config::default(),
            dir.join("config.toml"),
        ));
        let tag = uuid::Uuid::new_v4().to_string()[..8].to_string();
        let old = format!("mdns-old-{tag}");
        let new = format!("mdns-new-{tag}");

        state.config.lock().device_name = old.clone();
        register_mdns_scoped(&state, 3611, discover::Scope::Lan);
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        let before = browse_fullnames(5).await;
        if !before.iter().any(|f| f.contains(&old)) {
            // 这台机器播不出去（没有可用的非回环网卡之类的）：组播这条路验不了，不硬断言。
            eprintln!("mDNS 广播在这台机器上没成（旧名没被解析到），跳过：{before:?}");
            release_mdns(&state);
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }

        // 改名 → 重注册（`update_settings` 走的就是这两句）。
        state.config.lock().device_name = new.clone();
        register_mdns_scoped(&state, 3611, discover::Scope::Lan);
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;

        let after = browse_fullnames(5).await;
        assert!(
            after.iter().any(|f| f.contains(&new)),
            "新名字要在网上：{after:?}"
        );
        assert!(
            !after.iter().any(|f| f.contains(&old)),
            "旧名字必须已经被撤下（注销 + 关掉 daemon）：{after:?}"
        );

        release_mdns(&state);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 改名失败（目标被占着 / 目标是个目录）**也要把 `.orbdrop-part` 清掉**。
    ///
    /// 收全了才改名，所以走到这条分支时临时文件里已经是完整数据 —— 可它顶着临时名躺在用户的
    /// 下载目录里，没人会去认它、更不会去删：每失败一次堆一个。对端是个只说 5 字节的桩
    /// （小于一个 `READ_CHUNK`，一轮就够），目标给一个**已存在的目录**让 `rename` 必失败。
    #[tokio::test]
    async fn a_failed_rename_does_not_leave_the_part_file_behind() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let stub = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let _ = sock.read(&mut buf).await; // 桩不看请求内容
            sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello")
                .await
                .unwrap();
        });

        let dir = crate::test_support::TestDir::new("stream_part");
        std::fs::create_dir_all(dir.join("occupied")).unwrap();
        let file = crate::peer_fs::PeerFile {
            base: format!("http://127.0.0.1:{port}"),
            token: "t".into(),
            share_id: "s".into(),
            path: "a.bin".into(),
        };

        // `reqwest::Client::new()` 会急切建默认 TLS 配置；没有进程级 provider 就直接 panic
        // （"No provider set"）。生产入口都装过，单元测试要自己装一次。
        crate::net::install_crypto_provider();
        let err = stream_peer_file(&reqwest::Client::new(), &file, &dir.join("occupied"))
            .await
            .expect_err("目标是个目录时改名必须失败");
        assert!(err.contains("改名失败"), "错误信息要说清: {err}");
        assert!(
            !dir.join("occupied.orbdrop-part").exists(),
            "改名失败后不能把临时文件留在下载目录里"
        );
        assert!(dir.join("occupied").is_dir(), "目标本身不能被动过");

        // 只 abort 不 await：桩要是没被连上（比如这条路在建连接之前就失败了），`await` 会
        // 永远等在那个 `accept()` 上，把用例吊死。
        stub.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 浏览下载的进度回调要拿到**已落盘字节数**（移动端「浏览」那一行下面的进度条靠它）。
    /// 桩只回 5 字节（短读即 EOF）：至少回调一次，最后一次就是落盘的字节数。
    #[tokio::test]
    async fn stream_peer_file_reports_progress() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        crate::net::install_crypto_provider();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let stub = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let _ = sock.read(&mut buf).await;
            sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello")
                .await
                .unwrap();
        });

        let dir = crate::test_support::TestDir::new("stream_progress");
        std::fs::create_dir_all(&dir).unwrap();
        let file = crate::peer_fs::PeerFile {
            base: format!("http://127.0.0.1:{port}"),
            token: "t".into(),
            share_id: "s".into(),
            path: "a.bin".into(),
        };

        let seen = Arc::new(std::sync::Mutex::new(Vec::<u64>::new()));
        let sink = seen.clone();
        let bytes = stream_peer_file_with_progress(
            &reqwest::Client::new(),
            &file,
            &dir.join("a.bin"),
            None,
            move |received| sink.lock().unwrap().push(received),
        )
        .await
        .expect("进度回调这条路应当能落盘");
        assert_eq!(bytes, 5);
        let seen = seen.lock().unwrap();
        assert_eq!(
            seen.last().copied(),
            Some(5),
            "最后一次进度应当是落盘字节数：{seen:?}"
        );

        stub.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 暂停闸：还没继续之前**一个字节都不向对端要**，继续之后才发请求并落盘。
    ///
    /// 这正是界面圆环的语义：暂停不是取消（临时文件与 offset 都留着），只是把流停住。
    #[tokio::test]
    async fn stream_peer_file_waits_while_paused() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        crate::net::install_crypto_provider();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (hit_tx, mut hit_rx) = tokio::sync::mpsc::channel::<()>(1);
        let stub = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let _ = sock.read(&mut buf).await;
            let _ = hit_tx.send(()).await;
            sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello")
                .await
                .unwrap();
        });

        let dir = crate::test_support::TestDir::new("pause");
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("a.bin");
        let task_target = target.clone();
        let file = crate::peer_fs::PeerFile {
            base: format!("http://127.0.0.1:{port}"),
            token: "t".into(),
            share_id: "s".into(),
            path: "a.bin".into(),
        };
        let control = Arc::new(crate::transfer::browse_dl::DownloadControl::default());
        control.set_paused(true);
        let task_control = control.clone();
        let task = tokio::spawn(async move {
            stream_peer_file_with_progress(
                &reqwest::Client::new(),
                &file,
                &task_target,
                Some(task_control.as_ref()),
                |_| {},
            )
            .await
        });

        // 给任务一点时间走到闸门前：它这时已经建好 `.orbdrop-part`，但还没连对端。
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        assert!(hit_rx.try_recv().is_err(), "暂停中不应向对端要任何字节");

        control.set_paused(false);
        let bytes = task.await.unwrap().expect("继续之后应当接着落盘");
        assert_eq!(bytes, 5);
        assert_eq!(std::fs::read(&target).unwrap(), b"hello");
        assert!(hit_rx.try_recv().is_ok(), "继续之后应当真的发出 /file 请求");

        stub.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// P0-01：`live_extract_static` 失败返回 Err（绝不回传原路径）；落盘失败也显式报错。
    #[test]
    fn live_static_result_never_falls_back_to_original_path() {
        use std::cell::Cell;

        let dir = crate::test_support::TestDir::new("live_static_contract");
        // 最小可解析 JPEG（无 XMP/EXIF）：SOI + SOS + 熵数据 + EOI。
        let jpeg: Vec<u8> = vec![
            0xFF, 0xD8, 0xFF, 0xDA, 0x00, 0x08, 0x01, 0x01, 0x00, 0x00, 0x3F, 0x00, 0x12, 0x34,
            0xFF, 0xD9,
        ];
        let plain = dir.join("plain.jpg");
        std::fs::write(&plain, &jpeg).unwrap();
        let called = Cell::new(false);
        let err = live_static_result(&plain.to_string_lossy(), |_| {
            called.set(true);
            Ok("unused.jpg".to_string())
        })
        .unwrap_err();
        assert!(err.contains("不是可识别的实况照片"), "{err}");
        assert!(!called.get(), "提取失败不应调用落盘");

        // 合法结构的最小 Live（无 XMP；ftyp + 有效 moov + mdat）。
        fn boxed(typ: &[u8; 4], body: &[u8]) -> Vec<u8> {
            let mut out = Vec::new();
            out.extend_from_slice(&((8 + body.len()) as u32).to_be_bytes());
            out.extend_from_slice(typ);
            out.extend_from_slice(body);
            out
        }
        let mut hdlr = vec![0u8; 24];
        hdlr[8..12].copy_from_slice(b"vide");
        let mdia = boxed(
            b"mdia",
            &[boxed(b"hdlr", &hdlr), boxed(b"mdhd", &[0u8; 24])].concat(),
        );
        let trak = boxed(b"trak", &[boxed(b"tkhd", &[0u8; 20]), mdia].concat());
        let moov = boxed(b"moov", &[boxed(b"mvhd", &[0u8; 100]), trak].concat());
        let mut video = Vec::new();
        video.extend_from_slice(&16u32.to_be_bytes());
        video.extend_from_slice(b"ftyp");
        video.extend_from_slice(b"isom");
        video.extend_from_slice(&0u32.to_be_bytes());
        video.extend_from_slice(&moov);
        video.extend_from_slice(&16u32.to_be_bytes());
        video.extend_from_slice(b"mdat");
        video.extend_from_slice(&[0x33; 8]);
        let mut live = jpeg.clone();
        live.extend_from_slice(&video);
        let live_path = dir.join("live.jpg");
        std::fs::write(&live_path, &live).unwrap();

        let ok = live_static_result(&live_path.to_string_lossy(), |bytes| {
            assert_eq!(bytes, &jpeg[..], "无动态元数据的静态图就是原 JPEG");
            Ok("out-static.jpg".to_string())
        })
        .expect("合法 Live 应成功");
        assert_eq!(ok.path, "out-static.jpg");
        assert!(ok.extracted);
        assert_eq!(ok.size, jpeg.len() as u64);

        // 落盘失败必须 Err，绝不回退原路径。
        let err = live_static_result(&live_path.to_string_lossy(), |_| {
            Err("disk full".to_string())
        })
        .unwrap_err();
        assert!(err.contains("静态主图落盘失败"), "{err}");
        assert!(err.contains("disk full"), "{err}");
    }

    /// P0-N01-B：`live_prepare_static` 一次读取并锁定将要发送的字节：
    /// still 原样拷贝、live 提取静态主图、源在探测后被替换为 Live 时必须重新提取（不返回原路径）；
    /// unknown / not_image / 扩展 XMP / 写盘失败都 Err。
    #[test]
    fn live_prepare_static_is_atomic_and_never_returns_source_path() {
        let dir = crate::test_support::TestDir::new("live_prepare_static");
        // 最小可解析 JPEG（无 XMP/EXIF）：SOI + SOS + 熵数据 + EOI。
        let jpeg: Vec<u8> = vec![
            0xFF, 0xD8, 0xFF, 0xDA, 0x00, 0x08, 0x01, 0x01, 0x00, 0x00, 0x3F, 0x00, 0x12, 0x34,
            0xFF, 0xD9,
        ];
        fn boxed(typ: &[u8; 4], body: &[u8]) -> Vec<u8> {
            let mut out = Vec::new();
            out.extend_from_slice(&((8 + body.len()) as u32).to_be_bytes());
            out.extend_from_slice(typ);
            out.extend_from_slice(body);
            out
        }
        // 最小合法追加视频（Probe 模式只要求 ftyp + moov + 非空 mdat）。
        let video = {
            let mut hdlr = vec![0u8; 24];
            hdlr[8..12].copy_from_slice(b"vide");
            let mdia = boxed(
                b"mdia",
                &[boxed(b"hdlr", &hdlr), boxed(b"mdhd", &[0u8; 24])].concat(),
            );
            let mut tkhd = vec![0u8; 20];
            tkhd[12..16].copy_from_slice(&1u32.to_be_bytes());
            let trak = boxed(b"trak", &[boxed(b"tkhd", &tkhd), mdia].concat());
            let moov = boxed(b"moov", &[boxed(b"mvhd", &[0u8; 100]), trak].concat());
            let mut out = Vec::new();
            out.extend_from_slice(&16u32.to_be_bytes());
            out.extend_from_slice(b"ftyp");
            out.extend_from_slice(b"isom");
            out.extend_from_slice(&0u32.to_be_bytes());
            out.extend_from_slice(&moov);
            out.extend_from_slice(&16u32.to_be_bytes());
            out.extend_from_slice(b"mdat");
            out.extend_from_slice(&[0x33; 8]);
            out
        };
        let live_with_xmp = |xmp_header: &[u8], xmp_xml: &[u8]| -> Vec<u8> {
            let mut payload = xmp_header.to_vec();
            payload.extend_from_slice(xmp_xml);
            let mut seg = vec![0xFF, 0xE1];
            seg.extend_from_slice(&((payload.len() + 2) as u16).to_be_bytes());
            seg.extend_from_slice(&payload);
            let mut out = vec![0xFF, 0xD8];
            out.extend_from_slice(&seg);
            out.extend_from_slice(&jpeg[2..]);
            out.extend_from_slice(&video);
            out
        };
        let xmp = format!(
            r#"<rdf:Description GCamera:MicroVideo="1" GCamera:MicroVideoOffset="{}" />"#,
            video.len()
        );
        let live = live_with_xmp(b"http://ns.adobe.com/xap/1.0/\0", xmp.as_bytes());

        // still：把读到的同一份字节写入独立暂存文件，不转码。
        let still_path = dir.join("still.jpg");
        std::fs::write(&still_path, &jpeg).unwrap();
        let ok = live_prepare_static_result(&still_path.to_string_lossy(), paste::save_staged)
            .expect("still 应成功");
        assert!(!ok.source_live);
        assert_ne!(ok.path, still_path.to_string_lossy());
        assert_eq!(ok.size, jpeg.len() as u64);
        assert_eq!(std::fs::read(&ok.path).unwrap(), jpeg, "暂存文件字节必须与源一致");
        let _ = std::fs::remove_file(&ok.path);

        // live：严格提取静态主图（去追加视频/动态 XMP）。
        let live_path = dir.join("live.jpg");
        std::fs::write(&live_path, &live).unwrap();
        let ok = live_prepare_static_result(&live_path.to_string_lossy(), |bytes, ext| {
            assert_eq!(bytes, &jpeg[..], "Live 必须只保留静态主图");
            assert_eq!(ext, "jpg");
            Ok("out-live.jpg".to_string())
        })
        .expect("Live 应成功");
        assert!(ok.source_live);
        assert_eq!(ok.size, jpeg.len() as u64);

        // TOCTOU：同一路径先为 still，随后被替换为 Live；必须重新读取并提取静态主图，
        // 写独立暂存文件且绝不返回原路径/原字节。
        let race_path = dir.join("race.jpg");
        std::fs::write(&race_path, &jpeg).unwrap();
        std::fs::write(&race_path, &live).unwrap();
        let ok = live_prepare_static_result(&race_path.to_string_lossy(), paste::save_staged)
            .expect("替换为 Live 后应提取静态主图并落盘");
        assert!(ok.source_live);
        assert_ne!(ok.path, race_path.to_string_lossy());
        assert_eq!(ok.size, jpeg.len() as u64);
        assert_eq!(std::fs::read(&ok.path).unwrap(), jpeg);
        let _ = std::fs::remove_file(&ok.path);

        // not_image / unknown / 扩展 XMP Live → Err，且不调用落盘。
        let doc_path = dir.join("doc.pdf");
        std::fs::write(&doc_path, b"%PDF-1.7 document").unwrap();
        let mut wrote = false;
        let err = live_prepare_static_result(&doc_path.to_string_lossy(), |_, _| {
            wrote = true;
            Ok("unused.jpg".to_string())
        })
        .unwrap_err();
        assert!(err.contains("不是图片文件"), "{err}");
        assert!(!wrote, "not_image 不应落盘");

        let truncated_path = dir.join("truncated.jpg");
        std::fs::write(&truncated_path, &live[..live.len() - 8]).unwrap();
        let err = live_prepare_static_result(&truncated_path.to_string_lossy(), |_, _| {
            panic!("unknown 不应落盘")
        })
        .unwrap_err();
        assert!(err.contains("无法确认"), "{err}");

        let ext_xmp = live_with_xmp(
            b"http://ns.adobe.com/xmp/extension/\0",
            b"0123456789ABCDEF0123456789ABCDEF\0\0\0\0\0\0\0\0<x:xmpmeta>MotionPhoto</x:xmpmeta>",
        );
        let ext_path = dir.join("ext.jpg");
        std::fs::write(&ext_path, &ext_xmp).unwrap();
        let err = live_prepare_static_result(&ext_path.to_string_lossy(), |_, _| {
            panic!("扩展 XMP 不应落盘")
        })
        .unwrap_err();
        assert!(err.contains("扩展 XMP"), "{err}");

        // 写盘失败 / 产出路径等于源路径 → Err。
        let err = live_prepare_static_result(&still_path.to_string_lossy(), |_, _| {
            Err("disk full".to_string())
        })
        .unwrap_err();
        assert!(err.contains("静态发送文件落盘失败"), "{err}");
        assert!(err.contains("disk full"), "{err}");
        let err = live_prepare_static_result(&still_path.to_string_lossy(), |_, _| {
            Ok(still_path.to_string_lossy().to_string())
        })
        .unwrap_err();
        assert!(err.contains("产出路径非法"), "{err}");
    }

    #[tokio::test]
    async fn local_delete_share_entry_snapshots_and_blocks_on_io_error() {
        let dir = crate::test_support::TestDir::new("local_delete_trash");
        let share_root = dir.join("share");
        std::fs::create_dir_all(&share_root).unwrap();
        std::fs::write(share_root.join("a.txt"), b"keep me").unwrap();
        let mut config = crate::config::test_config();
        let share = ShareItem::new(share_root.clone());
        let share_id = share.id.clone();
        config.shares.push(share);
        let state = Arc::new(AppState::new(config, dir.join("config.toml")));

        delete_share_entry_impl(&state, share_id.clone(), "a.txt".to_string())
            .await
            .unwrap();
        assert!(!share_root.join("a.txt").exists());
        let limits = crate::share::trash::TrashLimits::from_config(&state.config.lock());
        let filter = crate::share::trash::TrashFilter {
            share_id: Some(share_id.clone()),
            rel_path: Some("a.txt".into()),
        };
        let (entries, _, count) = state
            .trash
            .list(&filter, &limits, crate::chat::now_ms() as i64);
        assert_eq!(count, 1);
        assert_eq!(entries[0].op, "delete");
        assert_eq!(entries[0].source, "local");
        assert_eq!(entries[0].actor_id, state.config.lock().device_id);

        // 回收站 I/O 异常：阻断删除，原文件仍在。
        std::fs::write(share_root.join("b.txt"), b"must stay").unwrap();
        let entries_dir = state.trash.root().join("entries");
        let _ = std::fs::remove_dir_all(&entries_dir);
        std::fs::create_dir_all(state.trash.root()).unwrap();
        std::fs::write(&entries_dir, b"block").unwrap();
        let err = delete_share_entry_impl(&state, share_id.clone(), "b.txt".to_string())
            .await
            .unwrap_err();
        assert!(err.contains("回收站"), "{err}");
        assert_eq!(std::fs::read(share_root.join("b.txt")).unwrap(), b"must stay");
    }

    #[tokio::test]
    async fn share_trash_restore_records_local_restored_history_and_rejects_removed_share() {
        let dir = crate::test_support::TestDir::new("restore_history");
        let share_root = dir.join("share");
        std::fs::create_dir_all(&share_root).unwrap();
        std::fs::write(share_root.join("a.txt"), b"restore me").unwrap();
        let mut config = crate::config::test_config();
        let share = ShareItem::new(share_root.clone());
        let share_id = share.id.clone();
        config.shares.push(share);
        let state = Arc::new(AppState::new(config, dir.join("config.toml")));

        delete_share_entry_impl(&state, share_id.clone(), "a.txt".to_string())
            .await
            .unwrap();
        let limits = crate::share::trash::TrashLimits::from_config(&state.config.lock());
        let filter = crate::share::trash::TrashFilter {
            share_id: Some(share_id.clone()),
            rel_path: None,
        };
        let (entries, _, _) = state
            .trash
            .list(&filter, &limits, crate::chat::now_ms() as i64);
        let entry_id = entries[0].id.clone();

        let outcome = share_trash_restore_impl(&state, entry_id, false)
            .await
            .unwrap();
        assert!(matches!(
            outcome,
            crate::share::trash::RestoreOutcome::Restored { .. }
        ));
        assert_eq!(std::fs::read(share_root.join("a.txt")).unwrap(), b"restore me");
        let history = state.history.query_file(&share_id, "a.txt", 10);
        assert_eq!(history[0].kind, "restored", "恢复成功应追加 restored");
        assert_eq!(history[0].source, "local");

        // 共享项已移除：仍可列出条目，但恢复拒绝（只能另存为）。
        std::fs::write(share_root.join("b.txt"), b"orphan").unwrap();
        delete_share_entry_impl(&state, share_id.clone(), "b.txt".to_string())
            .await
            .unwrap();
        let (entries, _, _) = state
            .trash
            .list(&filter, &limits, crate::chat::now_ms() as i64);
        let orphan_id = entries[0].id.clone();
        state.config.lock().shares.retain(|s| s.id != share_id);
        let err = share_trash_restore_impl(&state, orphan_id.clone(), false)
            .await
            .unwrap_err();
        assert!(err.contains("共享项已移除"), "{err}");
        let (entries, _, count) = state
            .trash
            .list(
                &crate::share::trash::TrashFilter::default(),
                &limits,
                crate::chat::now_ms() as i64,
            );
        assert_eq!(count, 1, "共享项移除后条目仍保留可列出");
        assert_eq!(entries[0].share_id, share_id);
        // 另存为仍可用（保留条目）。
        let out = dir.join("saved.txt");
        let saved = state
            .trash
            .export_copy(&orphan_id, &out)
            .unwrap();
        assert_eq!(saved, out.to_string_lossy());
        assert_eq!(std::fs::read(&out).unwrap(), b"orphan");
    }

    #[tokio::test]
    async fn share_trash_list_precomputes_share_state_and_marks_removed_share() {
        let dir = crate::test_support::TestDir::new("trash_list_state");
        let share_root = dir.join("share");
        std::fs::create_dir_all(&share_root).unwrap();
        std::fs::write(share_root.join("a.txt"), b"a").unwrap();
        std::fs::write(share_root.join("b.txt"), b"b").unwrap();
        let mut config = crate::config::test_config();
        let share = ShareItem::new(share_root.clone());
        let share_id = share.id.clone();
        config.shares.push(share);
        let state = Arc::new(AppState::new(config, dir.join("config.toml")));

        delete_share_entry_impl(&state, share_id.clone(), "a.txt".to_string())
            .await
            .unwrap();
        delete_share_entry_impl(&state, share_id.clone(), "b.txt".to_string())
            .await
            .unwrap();
        // 重新放回 a.txt：同一共享项的条目应分别反映 target_exists。
        std::fs::write(share_root.join("a.txt"), b"back").unwrap();

        let list = build_share_trash_list(&state, Some(share_id.clone()), None);
        assert_eq!(list.entries.len(), 2);
        assert!(
            list.entries
                .iter()
                .all(|item| item.share_exists && item.share_available)
        );
        let by_path = |rel: &str| {
            list.entries
                .iter()
                .find(|item| item.entry.rel_path == rel)
                .unwrap()
        };
        assert!(by_path("a.txt").target_exists);
        assert!(!by_path("b.txt").target_exists);
        assert_eq!(list.share_count, Some(2));
        assert_eq!(list.share_bytes, Some(2));

        // 共享项移除后条目仍可列出，但共享项状态为不存在/不可用。
        state.config.lock().shares.retain(|s| s.id != share_id);
        let list = build_share_trash_list(&state, None, None);
        assert_eq!(list.entries.len(), 2);
        assert!(list
            .entries
            .iter()
            .all(|item| !item.share_exists && !item.share_available && !item.target_exists));
    }
}
