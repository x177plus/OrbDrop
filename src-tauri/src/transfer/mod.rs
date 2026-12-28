pub mod browse_dl;
pub mod download;
pub mod push_job;
pub mod push_out;
pub mod resume;
pub mod stream;
pub mod stream_send;
pub mod target_lock;
pub mod watch;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// 全进程同时真正在跑的接收会话上限。
///
/// 每个会话内部还会按 `transfer_workers`（1..=8）并行拉块；如果不限制会话数，多台设备
/// 同时推大目录时连接/句柄/磁盘队列会相乘。超出的会话在 `download::spawn` 里排队等位。
pub(crate) const MAX_RECEIVE_SESSIONS: usize = 2;

/// 同一对端只允许一条接收会话（按 `peer_id` 串行），避免一台设备同时塞多个批次。
const MAX_RECEIVE_PER_PEER: usize = 1;

static RECEIVE_GLOBAL: LazyLock<Arc<Semaphore>> =
    LazyLock::new(|| Arc::new(Semaphore::new(MAX_RECEIVE_SESSIONS)));
static RECEIVE_PER_PEER: LazyLock<parking_lot::Mutex<HashMap<String, Arc<Semaphore>>>> =
    LazyLock::new(|| parking_lot::Mutex::new(HashMap::new()));

/// 一次接收会话持有的槽位：同对端 1 个 + 全局 1 个。
pub(crate) struct ReceiveSlots {
    _peer: OwnedSemaphorePermit,
    _global: OwnedSemaphorePermit,
}

/// 等待并占用接收槽位。先拿对端槽再拿全局槽，释放由 RAII 自动完成。
pub(crate) async fn acquire_receive_slots(peer_id: &str) -> ReceiveSlots {
    let peer_sem = {
        let mut guard = RECEIVE_PER_PEER.lock();
        guard
            .entry(peer_id.to_string())
            .or_insert_with(|| Arc::new(Semaphore::new(MAX_RECEIVE_PER_PEER)))
            .clone()
    };
    let peer = peer_sem
        .acquire_owned()
        .await
        .expect("receive peer semaphore closed");
    let global = RECEIVE_GLOBAL
        .clone()
        .acquire_owned()
        .await
        .expect("receive global semaphore closed");
    ReceiveSlots {
        _peer: peer,
        _global: global,
    }
}

use tracing::{debug, info, warn};

use crate::credential;
use crate::state::AppState;
use crate::ws;
use crate::ws::events::{FileEntry, PeerInfo, WsEvent};

use push_job::{InboundInvite, PushJob, PushStatus};

/// 一条邀请在接收方屏幕上停留多久：到点自动拒绝。
///
/// **只对老对端（不带 `await1`，见 `push_job::CAP_AWAIT`）有效**：它们那条 HTTP 邀请是
/// **挂着等同步响应**的，本机这边没人管的话，发送方会一直挂在那条请求上 —— 两边状态必须
/// 同时作废。带 `await1` 的对端走"投递即回 + 决定走报告"，这条邀请**没有时钟**：
/// 卡片留到用户点、或发送方撤销为止（守卫在 [`schedule_invite_timeout`] 里）。
pub const INVITE_TTL: Duration = Duration::from_secs(60);

/// 接收端撞上 `410` 时给用户的那句话（两条数据面共用一份，不许各写各的）。
///
/// **不能写「发送方已取消」**：`410` 只说明"对端这会儿没有这条 job 了"（`download_target` 答
/// `Missing`），而撤销、收尾、**它那台重启过**、它自己把这条判失败 —— 这四件事在线上长得一模
/// 一样。特别是"两端都重启过"那条路：接收端会自动来续传（见 `resume_pending`），撞上的正是
/// 它，写成"已取消"就是一句假话（用户会以为对面点了取消，其实对面只是关了一次应用）。
pub const SENDER_GONE: &str = "发送方已不再提供这份文件（它可能重启过，也可能已取消）";

/// 老对端那条 HTTP 邀请请求的**网络**时限（不是"等用户"的时限）。
///
/// 比 `INVITE_TTL` 多一点余量，让"对方没点、自动作废"这条正常路径能走到回执，而不是本机
/// 先断在网上。带 `await1` 的对端投递即回，这条线根本碰不到（它等的是回执通道那一条）。
const HTTP_INVITE_TIMEOUT: Duration = Duration::from_secs(75);

// ---------------------------------------------------------------------------
// 上传到共享项（`/push/upload/invite`）
// ---------------------------------------------------------------------------

/// 一次上传的目标：共享项 id + 共享项内相对目录（`/` 分隔，`""` = 共享项根）。
///
/// **和普通推送的区别只在落点**：字节仍然由发送方提供、接收方按块拉取（`/push/stream`），
/// 断点续传/每块 SHA-256/原子改名/取消全部复用。接收方在同意卡上看到的 dest 就是它。
///
/// `share_name` 只用于**上传方**那张卡片的标题（接收方以本机配置里的名字为准，不信任
/// 报文里的字符串）；老对端不认识这个字段时 serde 默认忽略。
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadDest {
    pub share_id: String,
    pub path: String,
    #[serde(default)]
    pub share_name: String,
    /// 自动写回等后台同步：发送/接收两侧都不弹通知卡，只留失败/冲突提示。
    #[serde(default)]
    pub silent: bool,
    /// 写回的条件提交：只有当前远端 `rev` 与它一致才允许原子改名。
    ///
    /// 普通上传为 `None`（无条件覆盖，语义不变）；写回把它设为打开副本时记下的版本。
    /// 接收端在 `finalize` 里以它为准，发送端上传前那次 `/stat` 只用于提前提示。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_rev: Option<String>,
    /// 这份前置条件属于共享项里的哪一项（清单路径，`/` 分隔）。
    ///
    /// 接收端用它把 `base_rev` 绑到唯一一个落点；对不上就拒绝整条邀请，避免把前置条件
    /// 当成探测共享项里其他路径的工具。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect_path: Option<String>,
}

/// 上传到共享项时的同名冲突策略（只对 `dest.is_some()` 的邀请有意义）。
///
/// `/push/upload/invite` 自动收下时**恒为 `Overwrite`**：写权限由「配对 + 长连接 + 开播」
/// 授予，语义与 `/dav` 的 `PUT` 一致（资源管理器里的覆盖）。`Skip` / `Rename` 保留为传输
/// 引擎能力（单测覆盖），但不再是上传入口的默认档。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UploadConflict {
    /// 同名文件跳过（并入现有目录）。
    #[default]
    Skip,
    /// 原子替换同名文件。
    Overwrite,
    /// 排成 `名字 (1).ext`，不覆盖任何东西。
    Rename,
}

/// 一次上传实际落到哪里。
///
/// - `Dir`：普通共享项目录（`dest.path` 是共享项内的目录）；
/// - `RootFile`：**单文件共享项**的根（`dest.path == ""` 且共享根本身是文件）。
///   写入目标就是 `share.path` 本身；多文件清单、子路径一律拒绝。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UploadTarget {
    Dir(PathBuf),
    RootFile(PathBuf),
}

/// 找到共享项并返回它（上传面只认**开着广播**、且允许该设备写回的共享项）。
///
/// 长连接由调用方保证：`/push/upload/invite` 在受理前已经验过 `ws.has_connection(caller)`
/// （共享项只对长连接设备可见，与 `/dav` 同一口径）。这里不重复查，是因为**续传**也走它 ——
/// 传到一半长连接抖一下不该把已经开始的落盘判死。共享项关掉广播、把设备移出范围或把该设备
/// 设为只读 = 邀请与续传都必须当场失败。
fn upload_share(
    state: &AppState,
    dest: &UploadDest,
    peer_id: &str,
) -> Result<(crate::config::ShareItem, crate::config::ShareAccess), String> {
    if !crate::ids::is_segment(&dest.share_id) {
        return Err("上传目标不合法".into());
    }
    let share = {
        let config = state.config.lock();
        config
            .shares
            .iter()
            .find(|s| s.id == dest.share_id && s.broadcast_enabled)
            .cloned()
    };
    let share = share.ok_or_else(|| "共享项不存在或已关闭广播".to_string())?;
    let access = share
        .peer_access_for(peer_id)
        .ok_or_else(|| "共享项不存在或不在共享范围内".to_string())?;
    if !access.allow_write_back {
        return Err("共享项为只读，已关闭写回".to_string());
    }
    Ok((share, access))
}

/// 把 `dest.path` 解析成共享项内的真实上传目标。
///
/// - `dest.path` 归一后为空、且共享根本身是**文件**：`RootFile(share.path canonical)`。
///   **不创建任何目录** —— 目标就是那个文件，父目录必须已存在。
/// - 其余：按目录解析（见 [`resolve_upload_dir`]）。
pub fn resolve_upload_target(
    state: &AppState,
    dest: &UploadDest,
    peer_id: &str,
) -> Result<UploadTarget, String> {
    let (share, access) = upload_share(state, dest, peer_id)?;
    let root = share
        .path
        .canonicalize()
        .map_err(|e| format!("共享项目录不可用: {e}"))?;
    if !crate::server::safe_relative_share_path(&dest.path) {
        return Err("上传目录不合法".into());
    }
    if !crate::server::share_rel_path_visible(&dest.path, access.include_hidden) {
        return Err("共享项未开启「包含隐藏文件」，不能访问隐藏路径".into());
    }
    let rel = crate::server::normalized_share_path(&dest.path);
    if rel.is_empty() && root.is_file() {
        return Ok(UploadTarget::RootFile(root));
    }
    if !root.is_dir() {
        return Err("共享项不是一个目录".into());
    }
    let mut dir = root.clone();
    for part in rel.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        // `safe_relative_share_path` 已经挡了 `..` 与 Windows 的非法段；这里再逐段走一遍，
        // 是为了拼出真实路径时不经过 `PathBuf::push` 的前缀语义。
        dir.push(part);
    }
    let mut probe = dir.as_path();
    let existing = loop {
        if probe.exists() {
            break probe;
        }
        probe = probe
            .parent()
            .ok_or_else(|| "上传目录不合法".to_string())?;
    };
    let existing_canon = existing
        .canonicalize()
        .map_err(|e| format!("上传目录不可用: {e}"))?;
    if !existing_canon.starts_with(&root) {
        return Err("上传目录越出共享项".into());
    }
    if dir.exists() && !dir.is_dir() {
        return Err("上传目标不是目录".into());
    }
    Ok(UploadTarget::Dir(dir))
}

/// 把 `dest.path` 解析成共享项内的真实目录（**不创建**，写入方自己建）。
///
/// 逐段校验与 `/dav` 的 `resolve_within` 同一套口径：段里不许 `..`/`:`/结尾点或空格/
/// 保留设备名；目标允许尚不存在，但对**最近已存在祖先**做 canonicalize，确认它仍在共享根内
/// （防共享项里的符号链接把写入带出磁盘边界）。
///
/// 单文件共享项的根不是目录：它走 [`resolve_upload_target`] 的 `RootFile`，
/// 这里明确拒绝。
pub fn resolve_upload_dir(
    state: &AppState,
    dest: &UploadDest,
    peer_id: &str,
) -> Result<PathBuf, String> {
    match resolve_upload_target(state, dest, peer_id)? {
        UploadTarget::Dir(dir) => Ok(dir),
        UploadTarget::RootFile(_) => Err("共享项不是一个目录".into()),
    }
}

/// 在 `base` 下面逐段建出 `target` 的父目录，**不跟随符号链接**。
///
/// 上传清单里的相对路径是发送方给的：如果共享项里某一层是链接，`create_dir_all` 会跟过去，
/// 把文件写到共享项外面。这里每段都用 `symlink_metadata` 判"真目录"，链接一律拒绝。
pub fn create_dirs_within(base: &Path, target: &Path) -> Result<(), String> {
    let rel = target
        .strip_prefix(base)
        .map_err(|_| "落点越界".to_string())?;
    let mut cur = base.to_path_buf();
    for part in rel.components() {
        cur.push(part);
        match std::fs::symlink_metadata(&cur) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => return Err(format!("落点不是目录: {}", cur.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                std::fs::create_dir(&cur).map_err(|e| format!("建目录失败: {e}"))?;
            }
            Err(e) => return Err(format!("落点不可用: {e}")),
        }
    }
    Ok(())
}

/// 邀请到达时的轻量校验：共享项存在、开着广播、该设备在范围内且有写回权、目标路径合法。
/// 返回共享项显示名。
pub fn validate_upload_dest(
    state: &AppState,
    dest: &UploadDest,
    peer_id: &str,
) -> Result<String, String> {
    let (share, _) = upload_share(state, dest, peer_id)?;
    resolve_upload_target(state, dest, peer_id)?;
    Ok(share.name)
}

/// 逐段建出上传目录，**不跟随符号链接**（共享项是用户的真实磁盘，别让一次上传沿着
/// 已有链接写到共享项外面）。返回最终目录。
///
/// 与 `resolve_upload_target` 的分工：那个只校验（邀请到达时用），这个在同意接收/重启续传时
/// 真正建目录。每段都用 `symlink_metadata` 判"这是不是一个真目录"——链接（含 junction）
/// 一律拒绝，而不是 `create_dir_all` 跟过去。
///
/// 单文件共享项根（`RootFile`）没有目录要建：返回文件的父目录，父目录必须已经存在。
pub fn ensure_upload_dir(
    state: &AppState,
    dest: &UploadDest,
    peer_id: &str,
) -> Result<PathBuf, String> {
    let dir = match resolve_upload_target(state, dest, peer_id)? {
        UploadTarget::RootFile(file) => {
            return file
                .parent()
                .map(Path::to_path_buf)
                .ok_or_else(|| "上传目标没有父目录".to_string());
        }
        UploadTarget::Dir(dir) => dir,
    };
    let (share, _) = upload_share(state, dest, peer_id)?;
    let root = share
        .path
        .canonicalize()
        .map_err(|e| format!("共享项目录不可用: {e}"))?;
    let rel = dir
        .strip_prefix(&root)
        .map_err(|_| "上传目录越出共享项".to_string())?;
    let mut cur = root.clone();
    for part in rel.components() {
        cur.push(part);
        match std::fs::symlink_metadata(&cur) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => return Err(format!("上传目标不是目录: {}", cur.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                std::fs::create_dir(&cur).map_err(|e| format!("建目录失败: {e}"))?;
            }
            Err(e) => return Err(format!("上传目录不可用: {e}")),
        }
    }
    // 建完再核一次最终落点仍在共享根内（防建目录过程中某一层被换成链接）。
    let final_canon = dir
        .canonicalize()
        .map_err(|e| format!("上传目录不可用: {e}"))?;
    if !final_canon.starts_with(&root) {
        return Err("上传目录越出共享项".into());
    }
    Ok(dir)
}

/// 在同意卡那一刻把冲突策略落到清单上：
///
/// - `skip`：同名已存在的项**从清单里去掉**，计入 `skipped_*`（发送方收到 done 时会看到
///   “跳过 N 项”）；
/// - `overwrite`：落点保持清单路径，每个文件仍是 `.part` → 原子改名；
/// - `rename`：同名项改成 `名字 (1).ext`，映射记在 `resolved`（清单路径保持不变 —— 它是
///   `/push/stream` 的白名单键）。
///
/// **单文件上传也先归一成清单**：上传面永远按清单走，后面两条引擎都不必再分别处理
/// “单文件只有名字”那一档。
fn resolve_upload_conflicts(
    invite: &mut InboundInvite,
    dir: &Path,
    policy: UploadConflict,
) -> Result<(), String> {
    if !invite.is_dir {
        invite.files = invite.manifest();
        invite.is_dir = true;
    }
    let mut kept: Vec<FileEntry> = Vec::with_capacity(invite.files.len());
    let mut resolved: HashMap<String, String> = HashMap::new();
    // 同一批里已经预定出去的名字（`a.txt` 要改名成 `a (1).txt`，而清单里本来就有
    // `a (1).txt` —— 不先把它们记下来，两个文件会抢同一个落点）。
    let mut reserved: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
    invite.skipped_files = 0;
    invite.skipped_bytes = 0;

    let entries = std::mem::take(&mut invite.files);
    for entry in entries {
        let target = resume::safe_join(dir, &entry.path)
            .ok_or_else(|| format!("非法路径: {}", entry.path))?;
        // 父链里已有的段必须是真目录：某一层是同名文件或链接时，后面 `create_dir` 会失败，
        // 而失败会被当成"这一轮没成"无限重试 —— 在同意这一刻就说清楚。
        if let Some(parent) = target.parent() {
            check_dir_chain(dir, parent)?;
        }
        let exists = target.exists() || reserved.contains(&target);
        match policy {
            UploadConflict::Skip if exists => {
                invite.skipped_files += 1;
                invite.skipped_bytes = invite.skipped_bytes.saturating_add(entry.size);
                continue;
            }
            UploadConflict::Overwrite if target.is_dir() => {
                return Err(format!(
                    "同名落点是目录，不能覆盖（{}）；请改用「跳过」或「自动改名」",
                    entry.path
                ));
            }
            UploadConflict::Rename if exists => {
                let parent = target
                    .parent()
                    .ok_or_else(|| format!("非法路径: {}", entry.path))?;
                let name = target
                    .file_name()
                    .and_then(|n| n.to_str())
                    .ok_or_else(|| format!("非法文件名: {}", entry.path))?;
                let unique = unique_upload_path(parent, name, &reserved);
                let rel = unique
                    .strip_prefix(dir)
                    .map_err(|_| "上传落点越界".to_string())?
                    .to_string_lossy()
                    .replace('\\', "/");
                resolved.insert(entry.path.clone(), rel);
                reserved.insert(unique);
            }
            _ => {
                reserved.insert(target);
            }
        }
        kept.push(entry);
    }
    invite.files = kept;
    invite.resolved = resolved;
    Ok(())
}

/// 校验 `target` 的父链：**已经存在的段必须是真目录**（链接/同名文件都拒绝）；不存在的段
/// 留给 `create_dirs_within` 逐段创建。
fn check_dir_chain(base: &Path, target: &Path) -> Result<(), String> {
    let rel = target
        .strip_prefix(base)
        .map_err(|_| "落点越界".to_string())?;
    let mut cur = base.to_path_buf();
    for part in rel.components() {
        cur.push(part);
        match std::fs::symlink_metadata(&cur) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => return Err(format!("落点路径不是目录: {}", cur.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(format!("落点不可用: {e}")),
        }
    }
    Ok(())
}

/// `名字 (1).ext` 的分配：与 `config::unique_path` 同一套命名，但把**同一批里已经预定的
/// 落点**也算进去（`unique_path` 只看磁盘，两个并发/同批的重名会撞）。
fn unique_upload_path(parent: &Path, name: &str, reserved: &std::collections::HashSet<PathBuf>) -> PathBuf {
    let first = parent.join(name);
    if !first.exists() && !reserved.contains(&first) {
        return first;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => (stem.to_string(), format!(".{ext}")),
        _ => (name.to_string(), String::new()),
    };
    for i in 1..9999 {
        let candidate = parent.join(format!("{stem} ({i}){ext}"));
        if !candidate.exists() && !reserved.contains(&candidate) {
            return candidate;
        }
    }
    parent.join(format!("{stem} (9999){ext}"))
}

// ---------------------------------------------------------------------------
// Source manifest
// ---------------------------------------------------------------------------

/// 一份待推送的源：清单 + **每条清单路径对应的本机绝对路径**（F-50 / F-52）。
///
/// 清单里的相对路径**就是落盘后的样子**（`A.txt` / `D/…` / `甲目录/…` + `散文件.txt`），
/// 对端只把它接到 `<下载目录>/<发送方名>/` 后面；`sources` 是本机侧的翻译表。
/// 多选推送之所以能落成"多文件就是多文件"，靠的就是这两件事：发送方在生成时就决定了
/// 每条路径的顶层名字（各源自己的名字），对端不需要再猜、也不再套"推送名"那一层。
#[derive(Clone)]
pub struct PushSource {
    /// 只用于显示（通知/卡片里"推的是什么"）；**不参与落盘路径**。
    pub name: String,
    pub files: Vec<FileEntry>,
    /// 清单相对路径 → 本机绝对路径（与 `files` 一一对应）。
    ///
    /// 是**表**而不是列表：下载端点每次请求都要按路径找一条（见 `download_target`），
    /// 列表就是每请求一次线性扫描 —— 2 万文件的目录配 2 万次请求，累计约 2×10⁸ 次
    /// 字符串比较。路径在清单里唯一（同名去重保证了这一点），所以键不会撞。
    pub sources: HashMap<String, PathBuf>,
    pub total: u64,
    /// 清单是否**权威**（下载端点按清单取文件）。单文件推送是唯一的例外：
    /// 对端只有一条名字，没有清单。
    pub is_dir: bool,
    /// 用户这次选中了几项（1 = 单文件/单目录；>1 = 多选）。
    pub count: usize,
    /// 清单里**被跳过的项数**（链接、读不到的项）。>0 时界面必须说出来 —— 清单少了东西却
    /// 不说，用户会以为"就这些"然后推漏（同一份道理见 `fs_browse::list_dir`）。
    pub skipped: usize,
}

/// 把用户选中的一批文件/目录整理成推送清单。
///
/// **清单里的路径就是"对端落盘后的样子"**：每个源以**自己的名字**当顶层路径 ——
/// 单文件的 `A.txt`、单目录的 `D/…`、多选的 `甲目录/…` + `散文件.txt`；对端只把它们
/// 原样落到 `<下载目录>/<发送方名>/` 下面。**没有"推送名子目录"这一层**：
/// `A.txt/A.txt`、`3 项/a.txt` 那种都是多余嵌套 —— 直接传多文件就是多文件，不是在目录里。
///
/// `name` 只剩下显示用途（通知/卡片里"推的是什么"）：单源 = 它自己，
/// 多源 = 这批源的共同父目录名，跨目录/跨盘取不到就用「N 项」。
///
/// 每项可以带一个**覆盖名**（`Option<String>`，F-119）：清单里写什么名字、本机从哪条路径
/// 读字节，本来就是两件事（`files` 是"告诉对端的样子"，`sources` 是"本机的翻译表"）——
/// 覆盖名只是把前者换成调用方给的串，**源路径一个字节都不动**。第一个用它的场合是
/// "发送应用"：源是设备上某个 `/data/app/…/base.apk`（只读、不可能改名，也不可能拷一份
/// 出来），而对端看到的应当是 `应用名_versionName(versionCode)_包名.apk`（见
/// [`resume::apk_file_name`]）。
///
/// 覆盖名一律先过 [`resume::sanitize_file_name`]：它是**别的应用给的字符串**，而对端落盘
/// 那关遇到非法字符是整次接收判失败（理由见那个函数自己）。净化后为空则退回源自己的名字。
pub async fn manifest_for_named_paths(
    items: &[(PathBuf, Option<String>)],
) -> Result<PushSource, String> {
    manifest_for_named_paths_trusting(items, None).await
}

/// 写回源与登记路径的比较：Windows 大小写不敏感，其它平台逐字节。
///
/// 两侧都来自本机（登记表 + 调用方传入的同一个 canonical 路径），不做 canonicalize，
/// 避免在清单走查里多一次逐段解析。
fn same_path(a: &Path, b: &Path) -> bool {
    #[cfg(windows)]
    {
        a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy())
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}

/// 写回源放行的两道闸门：镜像目录与数据目录。
///
/// `trusted` 只对**登记表交回来的那一份镜像副本**为 true（调用方已确认路径完全相等且
/// canonical 落在镜像根下）。其余路径一律按原规则拒绝。
fn data_dir_source_allowed(
    path: &Path,
    trusted: bool,
    own_data_dir: &Path,
    mirror_root: &Path,
) -> Result<(), String> {
    if crate::unsendable::is_mirror_path(path, mirror_root) && !trusted {
        return Err("镜像目录（拖放用的本地占位符）不能发送".into());
    }
    // 数据目录**整棵子树**都不行：只挡"数据目录本身"会漏掉 `credentials.dat` 这类
    // （见 `unsendable::is_own_data_path`），那等于直接把本机凭据推给对端。
    // 写回是唯一例外，而且只放行登记表交回来的那一份副本（`trusted`）。
    if crate::unsendable::is_own_data_path(path, own_data_dir) && !trusted {
        return Err("OrbDrop 自己的数据目录不能发送（里面是本机的设置与凭据）".into());
    }
    Ok(())
}

/// 规范化受限目录根：根不存在返回 `Ok(None)`（不存在就不可能有真实文件落在它下面）；
/// 其他规范化失败（权限/路径异常）保守返回 Err，无法证明源不在受限目录时拒绝。
fn resolve_guard_root(root: &Path) -> Result<Option<PathBuf>, String> {
    match std::fs::canonicalize(root) {
        Ok(path) => Ok(Some(path)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("无法确认受限目录的实际位置：{e}")),
    }
}

/// 发送源的实际路径归属校验：解析规范路径（覆盖父目录符号链接/junction/路径别名），
/// 按真实落点复检镜像目录/数据目录与系统保留名；无法规范化或归属有歧义时保守拒绝。
/// 返回规范化后的真实路径，调用方后续应直接打开该路径，避免校验/打开错位。
fn check_send_source_real_path(
    path: &Path,
    base: &str,
    trusted: bool,
    own_data_dir: &Path,
    mirror_root: &Path,
) -> Result<PathBuf, String> {
    let real = std::fs::canonicalize(path)
        .map_err(|e| format!("「{base}」的实际路径无法确认，不能作为发送源：{e}"))?;
    let real_meta = std::fs::symlink_metadata(&real)
        .map_err(|e| format!("「{base}」的实际路径无法确认，不能作为发送源：{e}"))?;
    if crate::unsendable::is_link(&real_meta.file_type()) {
        return Err(format!("「{base}」是一个链接，不能作为发送源"));
    }
    if !trusted {
        let real_base = file_name_of(&real);
        if crate::unsendable::is_system_name(
            &real_base,
            crate::unsendable::sits_in_volume_root(&real),
        ) {
            return Err(format!("「{real_base}」是系统自己的目录/文件，不能发送"));
        }
        let own_real = resolve_guard_root(own_data_dir)?;
        let mirror_real = resolve_guard_root(mirror_root)?;
        // 镜像先报（镜像本身在数据目录里面，提示要能对上用户刚拖回来的东西）。
        for root in [Some(mirror_root), mirror_real.as_deref()]
            .into_iter()
            .flatten()
        {
            if crate::unsendable::is_mirror_path(&real, root) {
                return Err("镜像目录（拖放用的本地占位符）不能发送".into());
            }
        }
        for root in [Some(own_data_dir), own_real.as_deref()]
            .into_iter()
            .flatten()
        {
            if crate::unsendable::is_own_data_path(&real, root) {
                return Err("OrbDrop 自己的数据目录不能发送（里面是本机的设置与凭据）".into());
            }
        }
    }
    Ok(real)
}

fn check_send_source_meta_impl(
    path: &Path,
    meta: &std::fs::Metadata,
    trusted: bool,
    own_data_dir: &Path,
    mirror_root: &Path,
) -> Result<PathBuf, String> {
    let base = file_name_of(path);
    if crate::unsendable::is_link(&meta.file_type()) {
        return Err(format!("「{base}」是一个链接，不能作为发送源"));
    }
    if crate::unsendable::is_system_name(&base, crate::unsendable::sits_in_volume_root(path)) {
        return Err(format!("「{base}」是系统自己的目录/文件，不能发送"));
    }
    data_dir_source_allowed(path, trusted, own_data_dir, mirror_root)?;
    check_send_source_real_path(path, &base, trusted, own_data_dir, mirror_root)
}

/// 发送源公共闸门（manifest 走查与 `live_prepare_static` / `live_extract_static` 的静态
/// 暂存共用同一份判据）：链接、系统保留名、镜像目录、OrbDrop 数据目录一律拒绝，并按
/// **实际规范路径**复检（父目录经符号链接/junction/路径别名指向受限目录同样拒绝，路径
/// 无法规范化/归属有歧义时保守拒绝）；`trusted` 只对登记表交回来的写回副本为 true。
pub(crate) fn check_send_source_meta_with(
    path: &Path,
    meta: &std::fs::Metadata,
    trusted: bool,
    own_data_dir: &Path,
    mirror_root: &Path,
) -> Result<(), String> {
    check_send_source_meta_impl(path, meta, trusted, own_data_dir, mirror_root).map(|_| ())
}

/// 同步版发送源校验（静态暂存等阻塞上下文用）：按同一套发送源闸门判定（含实际路径归属），
/// 且必须是普通文件（目录/链接/特殊文件都不能作为静态暂存源）；返回规范化后的真实路径，
/// 调用方应直接打开该路径。缺失/读不到沿用 Live 解析的中文错误口径。
pub(crate) fn check_send_source_path(path: &Path) -> Result<PathBuf, String> {
    check_send_source_path_with(path, &crate::config::data_dir(), &crate::mirror::root())
}

/// [`check_send_source_path`] 的可注入根目录版本（单测用临时目录覆盖数据目录/镜像根）。
pub(crate) fn check_send_source_path_with(
    path: &Path,
    own_data_dir: &Path,
    mirror_root: &Path,
) -> Result<PathBuf, String> {
    let name = file_name_of(path);
    let meta = std::fs::symlink_metadata(path).map_err(|e| format!("读不到「{name}」：{e}"))?;
    let real = check_send_source_meta_impl(path, &meta, false, own_data_dir, mirror_root)?;
    if !meta.is_file() {
        return Err(format!("「{name}」不是文件"));
    }
    if !std::fs::metadata(&real).is_ok_and(|m| m.is_file()) {
        return Err(format!("「{name}」不是文件"));
    }
    Ok(real)
}

/// static_only（静态独占发送）模式下的内容确认：只依据文件头嗅探，必须明确是 `not_image`
/// （非空且没有图片魔数）。图片候选（live/still/unknown）与读不到/空文件一律拒绝发送。
pub(crate) fn static_only_check_header(
    name: &str,
    probe: crate::live::HeaderProbe,
) -> Result<(), String> {
    match probe {
        crate::live::HeaderProbe::NotImage => Ok(()),
        crate::live::HeaderProbe::Candidate => Err(format!(
            "「{name}」是图片（或图片封装），关闭实况时静态独占发送只允许普通文件"
        )),
        crate::live::HeaderProbe::Unknown(reason) => Err(format!(
            "「{name}」的内容无法确认不是图片（{reason}），静态独占发送已拒绝"
        )),
    }
}

/// 路径版 static_only 元数据校验：只读文件头（不读完整文件）。
pub(crate) fn static_only_check_path(path: &Path) -> Result<(), String> {
    let name = file_name_of(path);
    static_only_check_header(&name, crate::live::sniff_header_path(path))
}

/// 一批清单源全部必须由内容确认是 `not_image`；任一失败整批拒绝。
fn validate_static_only_sources(sources: &HashMap<String, PathBuf>) -> Result<(), String> {
    for abs in sources.values() {
        static_only_check_path(abs)?;
    }
    Ok(())
}

/// 从已打开的文件读取有限前缀。static_only 发送前校验与打开的文件句柄绑定，避免"先校验
/// 路径、再重新打开"之间源被替换；调用方读完后需自行 seek 到目标偏移。
pub(crate) async fn read_header_prefix(
    file: &mut tokio::fs::File,
) -> std::io::Result<Vec<u8>> {
    use tokio::io::AsyncReadExt;
    let mut prefix = vec![0u8; crate::live::PROBE_HEADER_BYTES];
    let mut filled = 0usize;
    while filled < prefix.len() {
        let n = file.read(&mut prefix[filled..]).await?;
        if n == 0 {
            break;
        }
        filled += n;
    }
    prefix.truncate(filled);
    Ok(prefix)
}

/// 同 [`manifest_for_named_paths`]，但允许 `trusted_source` 这一个**完全相等**的路径
/// 来自镜像/数据目录（写回专用）。其余路径的闸门一个不少。
async fn manifest_for_named_paths_trusting(
    items: &[(PathBuf, Option<String>)],
    trusted_source: Option<&Path>,
) -> Result<PushSource, String> {
    if items.is_empty() {
        return Err("没有可发送的文件".into());
    }

    let name = if items.len() == 1 {
        // 单源：清单名**就是**那条路径（见 `is_dir` 那段），所以覆盖名要在这里就给出去 ——
        // 对端"只认名字与大小"那条单文件路拿的正是它。
        let (path, rename) = &items[0];
        let trusted = trusted_source.is_some_and(|trusted| same_path(trusted, path));
        if trusted {
            // 写回：名字是**对端已存在的原名**，只过了 `safe_join` 口径的校验；
            // 不能再过一遍会吃掉前导点的跨平台净化（`.gitignore` → `gitignore`）。
            rename
                .clone()
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| file_name_of(path))
        } else {
            shown_name_of(path, rename.as_deref())
        }
    } else {
        common_parent_name(&items.iter().map(|(p, _)| p).collect::<Vec<_>>())
            .unwrap_or_else(|| format!("{} 项", items.len()))
    };

    let mut files: Vec<FileEntry> = Vec::new();
    let mut sources: HashMap<String, PathBuf> = HashMap::new();
    let mut total = 0u64;
    let mut skipped = 0usize;
    let mut used: Vec<String> = Vec::new();
    let mut single_file = false;
    // 算一次：`data_dir()` 要读环境变量，别在走查里每个文件项都问一遍。
    let own_data_dir = crate::config::data_dir();

    for (path, rename) in items {
        // 下面这几道闸门看的是**源自己**的名字与路径（要读的就是它），覆盖名不参与判定 ——
        // 覆盖名只决定"对端看到什么"，不该因为它是另一个字符串就放行一个本来不能推的源。
        // 顶层源是用户**明确点的**：链接/系统目录/自家数据目录一律**当场报错**，不静默跳过 ——
        // 静默跳到最后一个文件都不剩，用户只会看到一句"没有可推送的文件"，根本不知道自己
        // 做错了什么。（走查里遇到的那些才跳过 + 计数：那是清单少一项，不是选错了源。）
        // 用 `symlink_metadata`：必须分辨"这一项本身是链接"，`metadata` 会跟过去看目标。
        let meta = tokio::fs::symlink_metadata(path)
            .await
            .map_err(|e| format!("无法访问 {}: {e}", path.display()))?;
        let trusted = trusted_source.is_some_and(|trusted| same_path(trusted, path));
        check_send_source_meta_with(path, &meta, trusted, &own_data_dir, &crate::mirror::root())?;
        // 同名去重：`C:\a\报告.txt` 与 `D:\b\报告.txt` 不能在清单里撞成同一条路径
        // （Windows 的文件名比较本来就大小写不敏感，比对时照此办理）。
        // 去重比的是**对端看到的名字**：覆盖名（下面 `shown`）才是写进清单的那一个。
        let shown = if trusted {
            // 见上面单源那段的解释：写回名是远端原名，保留前导点/合法字符。
            rename
                .clone()
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| file_name_of(path))
        } else {
            shown_name_of(path, rename.as_deref())
        };
        let mut prefix = shown.clone();
        let mut n = 2;
        while used.iter().any(|u| u.eq_ignore_ascii_case(&prefix)) {
            prefix = dedupe_name(&shown, n);
            n += 1;
        }
        used.push(prefix.clone());

        if meta.is_file() {
            single_file = items.len() == 1;
            files.push(FileEntry {
                path: prefix.clone(),
                size: meta.len(),
                mtime: stream::mtime_secs(&meta),
            });
            // 清单里存**已经解析过的绝对路径**：下载端点每次请求都要拿它开文件，而
            // `canonicalize` 在 Windows 上是逐段解析（20 万次请求就是白白烧掉的时间）。
            // 解析失败（清单建好前被删/ACL 挡住）退回原路径：这条文件照样进清单，
            // 真取不到时由下载端点如实报"文件不存在"，而不是在这里静默把它抹掉。
            let abs = tokio::fs::canonicalize(path)
                .await
                .unwrap_or_else(|_| path.clone());
            sources.insert(prefix, abs);
            total += meta.len();
        } else {
            let (sub, sub_total, sub_skipped) = collect_dir_manifest(path).await?;
            skipped += sub_skipped;
            // 目录**只解析根一次**：走查交回来的相对路径都是 `read_dir` 亲眼见过的条目，
            // 逐条再 `canonicalize` 一遍（2 万条 = 2 万次逐段解析）换不到任何东西。
            let root = tokio::fs::canonicalize(path)
                .await
                .unwrap_or_else(|_| path.clone());
            for f in sub {
                let rel = format!("{prefix}/{}", f.path);
                sources.insert(rel.clone(), root.join(&f.path));
                files.push(FileEntry {
                    path: rel,
                    size: f.size,
                    mtime: f.mtime,
                });
            }
            total += sub_total;
        }
    }

    Ok(PushSource {
        name,
        files,
        sources,
        total,
        // 单文件推送没有清单可言（对端只有一条名字，见 `spawn_download`）——
        // 这就是 `is_dir` 的真正含义：**清单是否权威**。
        is_dir: !single_file,
        count: items.len(),
        skipped,
    })
}

/// 没有覆盖名的那条路（桌面端选择框、拖进会话、镜像……语义见
/// [`manifest_for_named_paths`]）。
pub async fn manifest_for_paths(paths: &[PathBuf]) -> Result<PushSource, String> {
    let items: Vec<(PathBuf, Option<String>)> = paths.iter().map(|p| (p.clone(), None)).collect();
    manifest_for_named_paths(&items).await
}

/// 一项在清单里叫什么：有覆盖名就用它（先净化），没有就是源自己的名字。
///
/// 净化后为空（名字整份都是非法字符）也算"没有覆盖名"—— 空名字不是名字，退回源名至少
/// 还能落到盘上，而不是在清单里留一条谁都打不开的路径。
fn shown_name_of(path: &Path, rename: Option<&str>) -> String {
    match rename.map(resume::sanitize_file_name) {
        Some(shown) if !shown.is_empty() => shown,
        _ => file_name_of(path),
    }
}

pub(crate) fn file_name_of(path: &Path) -> String {
    path.file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "未命名".into())
}

/// 同名源的去重名：编号插在扩展名**前面**（`报告.txt` → `报告 (2).txt`），
/// 扩展名保持不变 —— 对端落盘后仍然是"同一种文件"。
fn dedupe_name(base: &str, n: usize) -> String {
    match base.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => format!("{stem} ({n}).{ext}"),
        _ => format!("{base} ({n})"),
    }
}

/// 这批路径的共同父目录名（都同一个父目录才算；跨盘/跨目录返回 None）。
fn common_parent_name(paths: &[&PathBuf]) -> Option<String> {
    let first = paths.first()?.parent()?;
    if paths.iter().skip(1).any(|p| p.parent() != Some(first)) {
        return None;
    }
    first.file_name().map(|s| s.to_string_lossy().to_string())
}

/// 一个目录下的**非空文件**清单（相对该目录，'/' 分隔）+ 总字节 + **跳过的项数**。
///
/// 跳过谁、为什么不整条失败：
/// - **链接**（符号链接/junction）：会回环（`%LOCALAPPDATA%\Application Data` 指向自己的
///   父目录，几百层地重复同一棵树），也会把同一份内容按两条路径列两遍；
/// - **读不到的项**（ACL 拒绝、正好被删、网络盘中途掉线）：一个子目录挡不住整批。
///
/// 这两类都**计数**回报给界面 —— 清单少了东西却不说，用户会以为"就这些"然后推漏（这就是
/// `list_dir` 那条"静默少几项比报错更坏"的另一面）。计数的是**项**：一个链接、一个读不到的
/// 目录各算一项，不是它里面有多少个文件。
///
/// 系统自己的名字（`System Volume Information`、`pagefile.sys`…）**不进这个计数**：选择框
/// 里本来就不列它们，用户没指望过；推 `C:\` 时天天弹一句"跳过了 20 项"只会把真话淹掉。
/// 顶层源撞上它们则是另一回事 —— 那是用户明确点的，`manifest_for_paths` 当场报错。
///
/// **根目录自己**读不到仍然整条失败：那是用户点的那个源，界面得说出"这个目录读不了"。
async fn collect_dir_manifest(dir: &Path) -> Result<(Vec<FileEntry>, u64, usize), String> {
    let mut files = Vec::new();
    let mut total = 0u64;
    let mut skipped = 0usize;
    let own_data_dir = crate::config::data_dir();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let mut rd = match tokio::fs::read_dir(&current).await {
            Ok(rd) => rd,
            Err(e) if current == dir => return Err(format!("读取目录失败: {e}")),
            Err(_) => {
                skipped += 1;
                continue;
            }
        };
        // 这一层先收在局部，成功了再并进总表：中途列举失败 = 这一层整个不可信，已经收到的
        // 那半份宁可全丢（当作整层跳过）—— 交出一份"少了一半"的清单正是上面要防的事。
        let mut local: Vec<FileEntry> = Vec::new();
        let mut local_total = 0u64;
        let mut subdirs: Vec<PathBuf> = Vec::new();
        let mut intact = true;
        loop {
            let entry = match rd.next_entry().await {
                Ok(Some(entry)) => entry,
                Ok(None) => break,
                Err(_) => {
                    intact = false;
                    break;
                }
            };
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            let Ok(ft) = entry.file_type().await else {
                skipped += 1;
                continue;
            };
            if crate::unsendable::is_link(&ft)
                || crate::unsendable::is_own_data_path(&path, &own_data_dir)
            {
                skipped += 1;
                continue;
            }
            if crate::unsendable::is_system_name(
                &name,
                crate::unsendable::sits_in_volume_root(&path),
            ) {
                continue;
            }
            if ft.is_dir() {
                subdirs.push(path);
                continue;
            }
            let Ok(meta) = entry.metadata().await else {
                skipped += 1;
                continue;
            };
            let rel = path
                .strip_prefix(dir)
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            local_total += meta.len();
            local.push(FileEntry {
                path: rel,
                size: meta.len(),
                mtime: stream::mtime_secs(&meta),
            });
        }
        if !intact {
            skipped += 1;
            continue;
        }
        files.extend(local);
        total += local_total;
        stack.extend(subdirs);
    }
    Ok((files, total, skipped))
}

// ---------------------------------------------------------------------------
// Sender side
// ---------------------------------------------------------------------------

/// 发送方：把本机一批文件/目录推给**一台或多台**设备（F-50）。
///
/// 一次操作 = 一批，只多两件事，其余与单台推送完全一致：
/// - **清单只建一次**（目录只走一遍，各台拿到的清单与同名去重编号一模一样）；
/// - 每台各有一条独立的邀请/job —— 接收侧因此毫无差别（已配对不问同意、未绑定弹卡等点头、
///   一直等（对方点头前不设时钟，见 `watch` 与 `push_job::CAP_AWAIT`）、双向取消、断点续传全部照旧），
///   批次只多一张聚合卡片 + **失败隔离**
///   （一台送不到不影响其余几台；但一台都送不到时整批就地失败，等价于单台那条 F-53）。
///
/// 通道按对端状态逐台选（`docs/p1-implementation.md` §7）：
/// - 长连接 → WS 事件 `push_invite`；其余在线设备（已配对未连、未绑定）→ HTTP `POST /push/invite`。
///
/// 返回整批快照；界面同时还会收到 `push://batch` —— 同一份数据，界面按 `batchId` 合并。
///
/// `at` = 这批文件在**会话时间线**上的位置（发送方的墙上时间）。只有"输入框里文字与图片
/// 交错着一次发出去"那条路会点名给它（见 `chat::send_text` 的同名参数）：接收方那条文件消息
/// 的 `at` 就是它 —— 不带过去的话，对端只能拿"邀请到达的那一刻"当位置，夹在前后两段文字
/// 中间的那张图就会掉到后面去。不点名 = 当场取现在。
///
/// `names` = 与 `paths` **逐位对齐**的覆盖名（F-119，空串 = 这一项不改名），可以整个省掉。
/// 它只改"对端看到的那个名字"，本机读字节仍走 `paths` 那一条 —— 见
/// [`manifest_for_named_paths`] 那段。唯一的调用方是安卓那颗「＋」的「应用」那一项：源是
/// 设备上某个 `/data/app/…/base.apk`，而它落盘后该叫
/// `应用名_versionName(versionCode)_包名.apk`。
pub async fn push_paths(
    state: Arc<AppState>,
    paths: Vec<String>,
    peer_ids: Vec<String>,
    names: Option<Vec<String>>,
    at: Option<u64>,
    live: bool,
    static_only: bool,
) -> Result<push_job::BatchView, String> {
    push_paths_with_dest(
        state,
        paths,
        peer_ids,
        names,
        at,
        None,
        None,
        live,
        static_only,
        String::new(),
        None,
    )
    .await
}

/// 与 [`push_paths`] 相同，额外带上群聊归属与引用回复快照（由界面 `push_paths` 命令使用）。
#[allow(clippy::too_many_arguments)]
pub async fn push_paths_ext(
    state: Arc<AppState>,
    paths: Vec<String>,
    peer_ids: Vec<String>,
    names: Option<Vec<String>>,
    at: Option<u64>,
    live: bool,
    static_only: bool,
    group_id: String,
    quote: Option<crate::chat::ChatQuote>,
) -> Result<push_job::BatchView, String> {
    push_paths_with_dest(
        state,
        paths,
        peer_ids,
        names,
        at,
        None,
        None,
        live,
        static_only,
        group_id,
        quote,
    )
    .await
}

/// 发送方：把本机一批文件/目录**上传到对端的一个共享项目录**。
///
/// 与普通推送共用同一份清单/批次/续传/取消，只多一个 `dest`：接收方把文件落到
/// `<共享项>/<dest.path>/<清单路径>`，而不是下载目录。目标设备必须已配对（上传面只认
/// 已配对设备）；数据面仍是接收方主动来拉（`/push/stream`），所以大文件/断点续传/每块
/// SHA-256 全部照旧。
pub async fn upload_to_share(
    state: Arc<AppState>,
    peer_id: String,
    dest: UploadDest,
    paths: Vec<String>,
    names: Option<Vec<String>>,
) -> Result<push_job::BatchView, String> {
    if dest.share_id.is_empty() || !crate::ids::is_segment(&dest.share_id) {
        return Err("共享项 id 不合法".into());
    }
    if !crate::server::safe_relative_share_path(&dest.path) {
        return Err("上传目录不合法".into());
    }
    push_paths_with_dest(
        state,
        paths,
        vec![peer_id],
        names,
        None,
        Some(dest),
        None,
        false,
        false,
        String::new(),
        None,
    )
    .await
}

/// 写回专用：只允许**一个**已经登记过的本地副本作为源，上传到对端共享项里的父目录，
/// 用对端原名覆盖。
///
/// `local` 必须来自 `mirror::writeback::find_opened`（写回命令已经校验），调用方不要把
/// 任意路径传进来；这个 `trusted_source` 会让清单那两道"镜像/数据目录不能推送"的闸门
/// 对这一份放行。名字仍要过同一套跨平台净化 —— 写回命令已经先拒绝会被改名的项。
pub async fn upload_to_share_from_mirror(
    state: Arc<AppState>,
    peer_id: String,
    dest: UploadDest,
    local: PathBuf,
    name: String,
) -> Result<push_job::BatchView, String> {
    if dest.share_id.is_empty() || !crate::ids::is_segment(&dest.share_id) {
        return Err("共享项 id 不合法".into());
    }
    if !crate::server::safe_relative_share_path(&dest.path) {
        return Err("上传目录不合法".into());
    }
    // 不止信调用方：真正读字节之前再确认一次这是镜像根下的普通文件。登记表本身已做过
    // 同样的检查，这里是第二道（`upload_to_share_from_mirror` 是 pub，不能被误用成
    // "任意数据目录文件都能上传"）。
    let local = tokio::fs::canonicalize(&local)
        .await
        .map_err(|e| format!("写回源不可用: {e}"))?;
    // 可接受的源：镜像里的工作副本、退出前抢救出来的 pending、以及本轮上传的 staging 快照。
    // 不把整个 `<数据目录>/writeback` 放进来：登记文件本身不该出现在上传源里。
    let mut trusted = false;
    for root in [
        crate::mirror::root(),
        crate::mirror::writeback::pending_root(),
        crate::mirror::writeback::staging_root(),
    ] {
        if let Ok(root) = tokio::fs::canonicalize(&root).await {
            if crate::unsendable::is_equal_or_under(&local, &root) {
                trusted = true;
                break;
            }
        }
    }
    if !trusted {
        return Err("写回源必须是本机镜像/待写回目录里的副本".into());
    }
    let meta = tokio::fs::symlink_metadata(&local)
        .await
        .map_err(|e| format!("写回源不可用: {e}"))?;
    if !meta.is_file() || crate::unsendable::is_link(&meta.file_type()) {
        return Err("写回源不是普通文件".into());
    }
    push_paths_with_dest(
        state,
        vec![local.to_string_lossy().into_owned()],
        vec![peer_id],
        Some(vec![name]),
        None,
        Some(dest),
        Some(local),
        false,
        false,
        String::new(),
        None,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn push_paths_with_dest(
    state: Arc<AppState>,
    paths: Vec<String>,
    peer_ids: Vec<String>,
    names: Option<Vec<String>>,
    at: Option<u64>,
    dest: Option<UploadDest>,
    // 仅写回用：这一份本地副本已经过登记表校验，允许从镜像/数据目录读字节。
    trusted_source: Option<PathBuf>,
    // 这批是不是实况照片（Live Photo）：随邀请/排队/快照一路传递。
    live: bool,
    // 关闭实况且发送非图片原路径普通文件时的静态独占发送模式：随任务落盘，并在每次实际
    // 发送/重投前按内容重新确认源文件仍明确不是图片（图片候选/无法确认一律拒绝发送）。
    static_only: bool,
    // 群聊归属（空 = 非群文件推送）与引用回复快照：随邀请/排队/快照一路传递。
    group_id: String,
    quote: Option<crate::chat::ChatQuote>,
) -> Result<push_job::BatchView, String> {
    let group_id = group_id.trim().to_string();
    let quote = crate::chat::clean_quote(quote);
    // 逐位对齐是**调用方的契约**：长度对不上说明界面把两条表拼错了，与其按错位的名字发出去
    // （对端落盘的文件名全是别人的），不如当场拒绝。
    let names = names.unwrap_or_default();
    if !names.is_empty() && names.len() != paths.len() {
        return Err(format!(
            "改名表与文件数对不上（内部错误）：{} 个名字 vs {} 个文件",
            names.len(),
            paths.len()
        ));
    }
    let items: Vec<(PathBuf, Option<String>)> = paths
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let rename = names.get(i).filter(|n| !n.is_empty()).cloned();
            (PathBuf::from(p), rename)
        })
        .collect();
    let at = at.unwrap_or_else(crate::chat::now_ms);
    // 同一台设备勾两次只发一条（保持勾选顺序）。
    let mut ids: Vec<String> = Vec::new();
    for id in peer_ids {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    if ids.is_empty() {
        return Err("没有选择目标设备".into());
    }
    if dest.is_some() {
        // 上传面只认已配对的 OrbDrop 设备：未配对设备没有可信身份，也不该拿到共享项 id。
        for id in &ids {
            let Some(peer) = state.get_peer(id) else {
                return Err("上传目标必须是 OrbDrop 设备".into());
            };
            if !state.is_paired(&peer.id) {
                return Err(format!("「{}」还没配对，不能上传到它的共享项", peer.name));
            }
        }
    }

    let roots: Vec<PathBuf> = items.iter().map(|(p, _)| p.clone()).collect();
    let source =
        manifest_for_named_paths_trusting(&items, trusted_source.as_deref()).await?;
    if source.files.is_empty() {
        return Err("没有可发送的文件".into());
    }
    // 静态独占发送：构建清单只做了 stat/名称校验，真正内容必须在建任务/发邀请前按文件头
    // 确认全部源都是非图片；图片候选（live/still/unknown）或读不到直接整批拒绝。
    if static_only {
        validate_static_only_sources(&source.sources)?;
    }

    let (device_id, self_name) = {
        let config = state.config.lock();
        (config.device_id.clone(), config.device_name.clone())
    };
    let server_port = state.server_port.load(std::sync::atomic::Ordering::SeqCst);
    let batch_id = uuid::Uuid::new_v4().to_string();

    // 先给每台定一行：OrbDrop 普通推送的离线目标**先排队等它上线**（`Queued`，源文件一变就取消），
    // 在线的进 `pending` 去发邀请；上传到共享项 / LocalSend 离线仍是就地失败。
    let mut targets: Vec<push_job::BatchTarget> = Vec::new();
    let mut pending: Vec<(crate::config::PeerDevice, String)> = Vec::new();
    let mut local_pending: Vec<(crate::localsend::LocalSendPeer, String)> = Vec::new();
    let mut queued_count = 0usize;
    let mut first_reason: Option<String> = None;
    for peer_id in &ids {
        if state.is_blocked(peer_id) {
            let name = state
                .get_peer(peer_id)
                .map(|p| p.name)
                .or_else(|| state.localsend.get(peer_id).map(|p| p.alias))
                .unwrap_or_else(|| peer_id.clone());
            let reason = format!("「{name}」已被拉黑，文件未发送");
            first_reason.get_or_insert(reason.clone());
            targets.push(push_job::BatchTarget {
                peer_id: peer_id.clone(),
                peer_name: name,
                invite_id: String::new(),
                transport: crate::config::PeerTransport::OrbDrop,
                paired: false,
                state: push_job::TargetState::Failed,
                received: 0,
                error: Some(reason),
            });
            continue;
        }
        if let Some(peer) = state.get_peer(peer_id) {
            if !peer.online || peer.ip.is_empty() || peer.port == 0 {
                if dest.is_none() {
                    // 文件推送排队：清单/源路径/位置都跟着 job 落盘，对端上线后重新校验源再发邀请。
                    let invite_id = uuid::Uuid::new_v4().to_string();
                    let job = PushJob::new(
                        invite_id.clone(),
                        batch_id.clone(),
                        peer.id.clone(),
                        peer.name.clone(),
                        source.name.clone(),
                        source.is_dir,
                        source.sources.clone(),
                        state.is_paired(&peer.id),
                        None,
                        source.files.clone(),
                        items.clone(),
                        at,
                        true,
                        live,
                        static_only,
                        group_id.clone(),
                        quote.clone(),
                    );
                    state.push.out.save_job(push_job::out_job_of(&job, false));
                    state.push.insert_job(job);
                    targets.push(push_job::BatchTarget {
                        peer_id: peer.id.clone(),
                        peer_name: peer.name.clone(),
                        invite_id,
                        transport: crate::config::PeerTransport::OrbDrop,
                        paired: state.is_paired(&peer.id),
                        state: push_job::TargetState::Queued,
                        received: 0,
                        error: None,
                    });
                    queued_count += 1;
                    continue;
                }
                let reason = format!("「{}」不在网上，文件未发送", peer.name);
                first_reason.get_or_insert(reason.clone());
                targets.push(push_job::BatchTarget {
                    peer_id: peer.id.clone(),
                    peer_name: peer.name.clone(),
                    invite_id: String::new(),
                    transport: crate::config::PeerTransport::OrbDrop,
                    paired: state.is_paired(&peer.id),
                    state: push_job::TargetState::Failed,
                    received: 0,
                    error: Some(reason),
                });
                continue;
            }
            let invite_id = uuid::Uuid::new_v4().to_string();
            let job = PushJob::new(
                invite_id.clone(),
                batch_id.clone(),
                peer.id.clone(),
                peer.name.clone(),
                source.name.clone(),
                source.is_dir,
                source.sources.clone(),
                state.is_paired(&peer.id),
                dest.clone(),
                source.files.clone(),
                items.clone(),
                at,
                false,
                live,
                static_only,
                group_id.clone(),
                quote.clone(),
            );
            // **这条从这一刻起就该被接手**：先落盘再进内存（`accepted = false` —— 等对面真的开始拉，
            // 由 `update_status` 升级成 `true`，见 `push_out::OutJob::accepted`）。
            // 一次发送只在"建"与"对面开始拉"这两个时刻动盘，进度不写。
            state.push.out.save_job(push_job::out_job_of(&job, false));
            state.push.insert_job(job);
            targets.push(push_job::BatchTarget {
                peer_id: peer.id.clone(),
                peer_name: peer.name.clone(),
                invite_id: invite_id.clone(),
                transport: crate::config::PeerTransport::OrbDrop,
                paired: state.is_paired(&peer.id),
                state: push_job::TargetState::Invited,
                received: 0,
                error: None,
            });
            pending.push((peer, invite_id));
        } else if let Some(peer) = state.localsend.get(peer_id) {
            if !peer.alive() || peer.ip.is_empty() || peer.port == 0 {
                let reason = format!("「{}」不在 LocalSend 网上，文件未发送", peer.alias);
                first_reason.get_or_insert(reason.clone());
                targets.push(push_job::BatchTarget {
                    peer_id: peer.id.clone(),
                    peer_name: peer.alias.clone(),
                    invite_id: String::new(),
                    transport: crate::config::PeerTransport::LocalSend,
                    paired: false,
                    state: push_job::TargetState::Failed,
                    received: 0,
                    error: Some(reason),
                });
                continue;
            }
            let invite_id = uuid::Uuid::new_v4().to_string();
            targets.push(push_job::BatchTarget {
                peer_id: peer.id.clone(),
                peer_name: peer.alias.clone(),
                invite_id: invite_id.clone(),
                transport: crate::config::PeerTransport::LocalSend,
                paired: false,
                state: push_job::TargetState::Invited,
                received: 0,
                error: None,
            });
            local_pending.push((peer, invite_id));
        } else {
            let reason = format!("设备不存在: {peer_id}");
            first_reason.get_or_insert(reason.clone());
            targets.push(push_job::BatchTarget {
                peer_id: peer_id.clone(),
                peer_name: peer_id.clone(),
                invite_id: String::new(),
                transport: crate::config::PeerTransport::OrbDrop,
                paired: false,
                state: push_job::TargetState::Failed,
                received: 0,
                error: Some(reason),
            });
        }
    }

    if pending.is_empty() && local_pending.is_empty() && queued_count == 0 {
        // 一台都派不出去（上传到共享项 / LocalSend 离线 / 设备不存在）：界面弹一条提示，不建卡片。
        // 单台时沿用原来那句原话，多台时给一句能概括的。
        return Err(if ids.len() == 1 {
            first_reason.unwrap_or_else(|| "文件未发送".into())
        } else {
            format!(
                "所选 {} 台设备都收不了（不在网上或设备不存在），文件未发送",
                ids.len()
            )
        });
    }

    let batch = push_job::PushBatch {
        id: batch_id.clone(),
        name: source.name.clone(),
        count: source.count,
        skipped: source.skipped,
        live,
        per_target_total: source.total,
        dest: dest.clone(),
        roots: roots
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect(),
        root_names: items
            .iter()
            .map(|(_, rename)| rename.clone().unwrap_or_default())
            .collect(),
        group_id: group_id.clone(),
        quote: quote.clone(),
        targets,
        last_emit: Instant::now(),
    };
    // 卡片也落一份（含**用户这次点的那几项** `roots`：重启后要按它把源监视挂回去）。
    // LocalSend-only 的批次没有可恢复的 job（`out_batch_of` 会过滤掉全部目标），不写空批次。
    let out_batch = push_job::out_batch_of(&batch, &roots);
    if !out_batch.targets.is_empty() {
        state.push.out.save_batch(out_batch);
    }
    let view = state.push.insert_batch(batch);
    if let Ok(value) = serde_json::to_value(&view) {
        ws::emit_ui(&state, ws::events::ui::PUSH_BATCH, &value);
    }

    for (peer, invite_id) in pending {
        let event = WsEvent::PushInvite {
            invite_id: invite_id.clone(),
            sender: PeerInfo {
                id: device_id.clone(),
                name: self_name.clone(),
            },
            name: source.name.clone(),
            size: source.total,
            is_dir: source.is_dir,
            count: source.count,
            files: source.files.clone(),
            caps: vec![
                push_job::CAP_STREAM.to_string(),
                push_job::CAP_AWAIT.to_string(),
            ],
            at,
            live,
            group_id: group_id.clone(),
            quote: quote.clone(),
        };
        spawn_invite_delivery(state.clone(), peer, invite_id, event, server_port, dest.clone());
    }

    // LocalSend 目标：没有 `PushJob`（协议不支持续传），只建批次行；由客户端推字节并推进
    // 同一张批次卡。失败只落自己那一行。
    //
    // **走 per-device lane**：接收端只有一个上传会话槽，直接 spawn 会和同一台设备的
    // 文本/图片、以及另一次文件推送撞 409。取消令牌在**排队前**就登记，排队期间点取消
    // 也能收掉（`cancel_push` 只认这张表）。
    for (peer, invite_id) in local_pending {
        let lane_id = peer.id.clone();
        let job_state = state.clone();
        let source = source.clone();
        let batch_id = batch_id.clone();
        let cancel = tokio_util::sync::CancellationToken::new();
        state
            .localsend
            .register_outbound(invite_id.clone(), cancel.clone());
        state.localsend.enqueue_outbound(
            &lane_id,
            Box::pin(async move {
                let job_invite = invite_id;
                if cancel.is_cancelled() {
                    job_state.localsend.unregister_outbound(&job_invite);
                    push_job::batch_set(
                        &job_state,
                        &job_invite,
                        push_job::TargetState::Cancelled,
                        None,
                        Some("已取消".to_string()),
                        true,
                    );
                    return;
                }
                if let Err(e) = crate::localsend::client::send_files(
                    job_state.clone(),
                    peer,
                    batch_id,
                    job_invite.clone(),
                    source,
                    cancel,
                )
                .await
                {
                    push_job::batch_set(
                        &job_state,
                        &job_invite,
                        push_job::TargetState::Failed,
                        None,
                        Some(e),
                        true,
                    );
                }
            }),
        );
    }

    // 这批里有**OrbDrop**台在等对方点头（`Invited`）→ 盯住这次推的源：源一变，这批当场作废。
    // LocalSend 目标不走源监视（它没有可续的 job，客户端自己会失败）。
    // 写回（`trusted_source`）不挂：源是镜像里的副本，接收端来拉时会触发占位符水合，
    // 那种读/元数据刷新在 `notify` 眼里可能像"源变了"，把一趟正常写回误取消。
    if trusted_source.is_none() && state.push.batch_needs_watch(&batch_id) {
        watch::watch_sources(&state, &batch_id, &roots);
    }

    Ok(view)
}

/// 把一条邀请送出去：长连接走 WS，其余在线设备走 HTTP `POST /push/invite`。
///
/// 一台一条任务：任何一台的失败都只落在它自己那一行上（`batch_set(.., Failed, ..)`），
/// 牵不动整批 —— 推 5 台、其中 1 台掉线，另外 4 台照走。
fn spawn_invite_delivery(
    state: Arc<AppState>,
    peer: crate::config::PeerDevice,
    invite_id: String,
    event: WsEvent,
    server_port: u16,
    upload: Option<UploadDest>,
) {
    let peer_id = peer.id.clone();
    let peer_name = peer.name.clone();
    if state.is_blocked(&peer_id) {
        fail_invite(&state, &invite_id, "对方已被拉黑，文件未发送");
        return;
    }
    crate::task::spawn("push invite", async move {
        // 发送前（WS/HTTP 共用同一条事件序列化）按**当前实际身份确认状态**清洗群上下文：
        // 已配对（WS 长连接/HTTP 带 token 认证均以 `is_paired` 为准）且群名册校验通过才保留
        // groupId 与群引用；未配对或成员失效一律降级为普通设备会话。首次投递与离线重投都走
        // 这里，防止任何出口把群引用发给未确认目标。
        let paired = state.is_paired(&peer_id);
        let event = sanitize_outbound_invite(&state, &peer_id, event, paired);
        // 上传**只走 HTTP 新路由**：老对端的 WS 事件解析不认识上传语义，而且新路由对
        // 老版本自然是 404 —— 发送方据此报"对端版本不支持"，不会静默落到下载目录。
        if upload.is_none() && state.ws.has_connection(&peer_id) {
            if state.ws.send(&peer_id, event) {
                // 长连接那条路本来就是异步的（决定走 `push_response`）。**没有时钟**：
                // 对端一直不点头就一直等着（它带 `await1` 时两边都没有时钟；老对端自己
                // 那边会 60 秒作废，或者由它的回答/对账把话带回来）。
                debug!(%invite_id, %peer_id, "invite sent over the long connection; waiting for the decision");
            } else if upload.is_none() && requeue_push_invite(&state, &invite_id) {
                debug!(%invite_id, %peer_id, "长连接写不进去，推送已排回等待队列");
            } else {
                fail_invite(&state, &invite_id, "对方离线");
            }
            return;
        }
        let endpoint = if upload.is_some() {
            "/push/upload/invite"
        } else {
            "/push/invite"
        };
        match deliver_invite_http(&peer, server_port, &event, paired, endpoint, upload.as_ref()).await {
            Ok(d) if d.pending => {
                // `await1` 的对端：**投递即算送达**。它那边一条卡片挂着等用户点，
                // 那道决定稍后从回执通道回来（`push_response`）。本机这张卡就一直写
                // 「等待对方同意」—— 这正是要的：不点就一直等。
                info!(%invite_id, %peer_id, "invite delivered; the peer is waiting for its user (await1)");
            }
            Ok(d) if d.accepted => {
                info!(%invite_id, %peer_id, "invite auto-accepted by a paired peer");
                state.push.update_status(&invite_id, PushStatus::Accepted);
                ws::emit_ui(
                    &state,
                    ws::events::ui::PUSH_RESPONSE,
                    &serde_json::json!({
                        "inviteId": invite_id,
                        "accepted": true,
                    }),
                );
            }
            Ok(d) => {
                let why = refusal_reason(&peer_name, &d);
                info!(%invite_id, %peer_id, legacy = d.reason.is_none(), %why, "invite refused synchronously");
                state.push.remove_job(&invite_id);
                push_job::batch_set(
                    &state,
                    &invite_id,
                    push_job::TargetState::Rejected,
                    None,
                    Some(why.clone()),
                    true,
                );
                ws::emit_ui(
                    &state,
                    ws::events::ui::PUSH_RESPONSE,
                    &serde_json::json!({
                        "inviteId": invite_id,
                        "accepted": false,
                        "reason": why,
                    }),
                );
                ws::emit_ui(
                    &state,
                    ws::events::ui::PUSH_DONE,
                    &serde_json::json!({
                        "inviteId": invite_id,
                        "status": "failed",
                        "reason": why,
                    }),
                );
            }
            Err(failure) => {
                let retryable = matches!(failure, InviteFailure::Unreachable(_));
                if retryable
                    && upload.is_none()
                    && requeue_push_invite(&state, &invite_id)
                {
                    debug!(%invite_id, %peer_id, "对端够不着，推送已排回等待队列");
                } else {
                    fail_invite(&state, &invite_id, &failure.message());
                }
            }
        }
    });
}

/// 出站 `PushInvite` 的群上下文清洗（WS 事件与 HTTP 请求体共用同一份序列化结构）。
///
/// `identity_confirmed` 由调用方按当前实际传输身份给出（`state.is_paired(peer)`：WS 会话与
/// HTTP token 认证都以配对关系为准）；未确认或群名册校验失败时清空 `group_id` 与群引用。
fn sanitize_outbound_invite(
    state: &AppState,
    peer_id: &str,
    mut event: WsEvent,
    identity_confirmed: bool,
) -> WsEvent {
    if let WsEvent::PushInvite {
        group_id, quote, ..
    } = &mut event
    {
        let (clean_group, clean_quote) = trusted_group_scope(
            state,
            group_id,
            peer_id,
            identity_confirmed,
            quote.clone(),
        );
        *group_id = clean_group;
        *quote = clean_quote;
    }
    event
}

/// 邀请没送到的两类：够不着（普通推送排回队列等对端上线）/ 明确拒绝或协议不认（不重试）。
enum InviteFailure {
    Unreachable(String),
    Rejected(String),
}

impl InviteFailure {
    fn message(self) -> String {
        match self {
            InviteFailure::Unreachable(m) | InviteFailure::Rejected(m) => m,
        }
    }
}

/// 把一条已发出邀请的目标退回到「等待发送」队列（对端离线 / 长连接刚好断开 / HTTP 5xx）。
///
/// 只处理还停在 `Invited` 的目标：取消、已接受或被对端拒绝的不该退回来。
/// job 还在（接收方还没拿到邀请）；失败的那条路径（如 HTTP 4xx）不会走到这里。
fn requeue_push_invite(state: &AppState, invite_id: &str) -> bool {
    let Some(target) = state.push.target_of_invite(invite_id) else {
        return false;
    };
    if target.state != push_job::TargetState::Invited {
        return false;
    }
    // 老版本恢复出来的 job 没有源清单（那时还没有排队这一档）：校验不了源就别排进队列。
    let Some(job) = state.push.job(invite_id) else {
        return false;
    };
    if job.manifest.is_empty() || job.items.is_empty() {
        return false;
    }
    state.push.update_status(invite_id, PushStatus::Queued);
    push_job::batch_set(
        state,
        invite_id,
        push_job::TargetState::Queued,
        None,
        None,
        true,
    );
    true
}

/// 邀请没能送到（对方不在网上/请求失败）：清掉 job 并把这一台标成失败。
fn fail_invite(state: &AppState, invite_id: &str, reason: &str) {
    state.push.remove_job(invite_id);
    push_job::batch_set(
        state,
        invite_id,
        push_job::TargetState::Failed,
        None,
        Some(reason.to_string()),
        true,
    );
    ws::emit_ui(
        state,
        ws::events::ui::PUSH_DONE,
        &serde_json::json!({
            "inviteId": invite_id,
            "status": "failed",
            "reason": reason,
        }),
    );
}

/// 一条邀请在远端是什么结局（`POST /push/invite` 的响应体）。
///
/// 三档要分得清：
/// - `pending` —— 送到了、对方记下了，正在等它的用户点（`await1` 对端）。**发送方继续等**，
///   不是拒绝；
/// - `accepted` —— 对方**免同意**直接收（已配对设备）；
/// - 其余 —— 对方明确拒绝 / 收不下，`reason` 是它给的原话。
#[derive(serde::Deserialize)]
struct InviteDecision {
    accepted: bool,
    /// 邀请已送达、等对方用户决定（见 `push_job::CAP_AWAIT`）。老对端不带 → false。
    #[serde(default)]
    pending: bool,
    #[serde(default)]
    reason: Option<String>,
}

/// 那条**同步**的 `accepted:false` 该怎么说。
///
/// **对端没回 `pending` 就说明它不认识 `await1`**（见 `push_job::CAP_AWAIT`）：带这个位
/// 的对端永远不会在这条同步响应上拒绝（拒绝走回执通道），所以只要在这儿收到 `accepted:false`，
/// 对面就是老版本。而老版本那句 `accepted:false` **分不出"用户点了拒绝"与"60 秒到点自动作废"**
/// （它不带 `reason`）—— 所以别替它编一个"对方拒绝"，如实说清"对面是老版本、它按老规矩办"，
/// 让人知道**升级对端**才是那条路（P1-13 的同一类毛病：说错原因比不说不清更坏）。
fn refusal_reason(peer_name: &str, decision: &InviteDecision) -> String {
    decision.reason.clone().unwrap_or_else(|| {
        format!("「{peer_name}」是老版本：它不支持一直等，邀请 60 秒没人处理就会自动作废")
    })
}

/// 把邀请 POST 到对端的 `/push/invite`。返回对端给的那道决定。
///
/// 请求体就是 WS 那条路的 `push_invite` 事件（同一个序列化结构，多带一个 `port`）——
/// 两条通道说的是同一套协议，接收方只有一份解析代码。`port` 是本机**服务端口**：
/// 这个 HTTP 请求的源端口是一次性的，对端要回执（进度/完成）得发回真正的服务端口。
///
/// **响应不再是"最终决定"**：带 `await1` 的对端（新版本）只回一句"送到了、等着呢"
/// （`pending`），它那边的用户点完才把决定通过 `/push/report` 发回来；老对端才会一直
/// 挂着这条请求，把用户点的结果当同步响应当场回（那条路上 `HTTP_INVITE_TIMEOUT` 是
/// 网络时限，不是"等用户"的时限）。
async fn deliver_invite_http(
    peer: &crate::config::PeerDevice,
    server_port: u16,
    event: &WsEvent,
    paired: bool,
    endpoint: &str,
    upload: Option<&UploadDest>,
) -> Result<InviteDecision, InviteFailure> {
    let mut body = serde_json::to_value(event)
        .map_err(|e| InviteFailure::Rejected(format!("邀请序列化失败: {e}")))?;
    body["port"] = serde_json::json!(server_port);
    if let Some(dest) = upload {
        body["dest"] = serde_json::to_value(dest)
            .map_err(|e| InviteFailure::Rejected(format!("上传目标序列化失败: {e}")))?;
    }

    let url = format!(
        "{}{endpoint}",
        crate::net::peer_base(peer.dial().0, peer.dial().1)
    );
    let mut req = crate::net::dial_client(
        peer.dial().0,
        &crate::credential::dial_pin(&peer.id, paired),
    )
    .post(&url)
    .timeout(HTTP_INVITE_TIMEOUT)
    .json(&body);
    if paired {
        if let Ok(Some(token)) = credential::get_peer_token(&peer.id) {
            req = req.bearer_auth(token);
        }
    }

    let resp = req.send().await.map_err(|e| {
        let msg = format!("联系不上「{}」：{e}", peer.name);
        // 指纹不符 / 证书被换：重试不会变好，不能排进离线队列里空转。
        if crate::net::is_identity_rejected(&e) {
            InviteFailure::Rejected(msg)
        } else {
            InviteFailure::Unreachable(msg)
        }
    })?;
    if !resp.status().is_success() {
        // 上传走的是新路由：404 只有一种解释 —— 对面还是老版本，别把这条说成"对方拒绝"。
        // 共享项不可用那一档接收方回 409（见 handler），它的原话在 body 里。
        if upload.is_some() {
            if resp.status() == reqwest::StatusCode::NOT_FOUND {
                return Err(InviteFailure::Rejected(format!(
                    "「{}」不支持上传到共享项（对方版本过旧，请升级后重试）",
                    peer.name
                )));
            }
            let status = resp.status();
            let reason = resp.text().await.unwrap_or_default();
            let reason = reason.trim();
            return Err(InviteFailure::Rejected(if reason.is_empty() {
                format!(
                    "「{}」拒绝了这次上传（HTTP {}）",
                    peer.name,
                    status.as_u16()
                )
            } else {
                format!("「{}」拒绝了这次上传：{reason}", peer.name)
            }));
        }
        let status = resp.status();
        let msg = format!(
            "「{}」没能接收这次发送（HTTP {}）",
            peer.name,
            status.as_u16()
        );
        // 5xx（含对端隐身时 presence 回 503）/ 超时 / 限流 = 此刻够不着，排回队列等它上线；
        // 其余 4xx 是明确拒绝或不认请求，重试不会变好。
        return Err(if status.is_server_error()
            || status == reqwest::StatusCode::REQUEST_TIMEOUT
            || status == reqwest::StatusCode::TOO_MANY_REQUESTS
        {
            InviteFailure::Unreachable(msg)
        } else {
            InviteFailure::Rejected(msg)
        });
    }
    let decision: InviteDecision =
        crate::net::read_json_capped(resp, crate::net::CONTROL_BODY_MAX)
            .await
            .map_err(|e| InviteFailure::Rejected(format!("「{}」的回应无法解析：{e}", peer.name)))?;
    Ok(decision)
}

/// 发送方：取消一条推送（F-54）。
///
/// 对端必须知道，两个阶段各有各的理由：
/// - 邀请还挂着（对方还没点）→ 那条邀请卡必须撤掉，否则它一直挂在对面通知列表里，
///   点「接收」才发现早就没了；
/// - 已经在传 → 下载端点会当场断流、下一次请求拿到 410，收手更快。
pub fn cancel_push(state: &AppState, invite_id: &str) -> Result<(), String> {
    // LocalSend 目标没有 `PushJob`：它的取消令牌在 LocalSendState 里。
    if state.localsend.outbound_cancel(invite_id).is_some() {
        crate::localsend::client::cancel(state, invite_id);
        push_job::batch_set(
            state,
            invite_id,
            push_job::TargetState::Cancelled,
            None,
            Some("已取消".to_string()),
            true,
        );
        return Ok(());
    }
    cancel_push_with(state, invite_id, "已取消", "发送方已取消")
}

/// 同上，但两句原因各写各的：`card` 是本机卡片那一行，`wire` 是回给对端那句话
/// （源变化那条路要用它说清"为什么"——见 `transfer::watch`）。
fn cancel_push_with(
    state: &AppState,
    invite_id: &str,
    card: &str,
    wire: &str,
) -> Result<(), String> {
    let job = state
        .push
        .job(invite_id)
        .ok_or_else(|| "文件发送不存在".to_string())?;
    // 排队中的目标还没把邀请发给对端：只在本机撤掉，别凭空给对端发一条它不认识的取消。
    let queued = state
        .push
        .target_of_invite(invite_id)
        .is_some_and(|t| t.state == push_job::TargetState::Queued);
    state.push.remove_job(invite_id);
    push_job::batch_set(
        state,
        invite_id,
        push_job::TargetState::Cancelled,
        None,
        Some(card.to_string()),
        true,
    );
    if !queued {
        notify_peer(
            state,
            &job.peer_id,
            WsEvent::PushDone {
                invite_id: invite_id.to_string(),
                status: "cancelled".into(),
                reason: Some(wire.to_string()),
            },
        );
    }
    ws::emit_ui(
        state,
        ws::events::ui::PUSH_DONE,
        &serde_json::json!({
            "inviteId": invite_id,
            "status": "cancelled",
        }),
    );
    Ok(())
}

/// 发送方：取消一整批推送 —— 每台各撤一条（两个阶段各自的理由见 `cancel_push`）。
///
/// 单台的失败（对端已经不在网上、这条早就结束了）**不该挡住其余几台的取消**，
/// 所以逐台各自尽力、结果不带出来。
pub fn cancel_push_batch(state: &AppState, batch_id: &str) -> Result<(), String> {
    cancel_push_batch_with(state, batch_id, "已取消", "发送方已取消")
}

/// 同上，换成自己的那两句话（源文件/目录变了时用它，见 `transfer::watch`）。
pub fn cancel_push_batch_with(
    state: &AppState,
    batch_id: &str,
    card: &str,
    wire: &str,
) -> Result<(), String> {
    let targets = state
        .push
        .batch_targets(batch_id)
        .ok_or_else(|| "文件发送不存在".to_string())?;
    for target in targets {
        if target.transport == crate::config::PeerTransport::LocalSend {
            crate::localsend::client::cancel(state, &target.invite_id);
            push_job::batch_set(
                state,
                &target.invite_id,
                push_job::TargetState::Cancelled,
                None,
                Some(card.to_string()),
                true,
            );
        } else if target.state.is_waiting() {
            let _ = cancel_push_with(state, &target.invite_id, card, wire);
        }
    }
    Ok(())
}

/// 发送方给对端捎一条推送状态（目前只有「取消」）：长连接走 WS，否则 POST 它的 `/push/report`。
///
/// 地址取自地址簿 —— 发送方手里没有对端的回调地址，但推送本来就要求对端在线（有地址）。
pub fn notify_peer(state: &AppState, peer_id: &str, event: WsEvent) {
    let callback = state
        .get_peer(peer_id)
        .and_then(|p| (!p.ip.is_empty() && p.port != 0).then(|| (p.ip.clone(), p.port)));
    push_job::report_to_sender(state, peer_id, &callback, event);
}

// ---------------------------------------------------------------------------
// 离线文件推送队列：对端上线后校验源并自动重发邀请
// ---------------------------------------------------------------------------

/// 文件邀请/续传/离线队列重投前的群归属与群引用清洗：
///
/// - `group_id` 为空 = 普通设备会话邀请：只清洗引用（保留合法的 1:1 文件引用）；
/// - `group_id` 非空时，只有身份已确认来源（WS 会话身份 / 已验证配对 token：由调用方以
///   `identity_confirmed` 传入）且本机群名册校验通过（群存在、本机仍在群、`other_id` 是当前
///   成员）才保留 `group_id` 与引用；否则 `group_id` 清空（降级为普通设备会话）且群引用
///   一并清除，不把群消息引用带进 1:1 会话。
pub(crate) fn trusted_group_scope(
    state: &AppState,
    group_id: &str,
    other_id: &str,
    identity_confirmed: bool,
    quote: Option<crate::chat::ChatQuote>,
) -> (String, Option<crate::chat::ChatQuote>) {
    let group_id = group_id.trim();
    if group_id.is_empty() {
        return (String::new(), crate::chat::clean_quote(quote));
    }
    if identity_confirmed && crate::group::group_membership_ok(state, group_id, other_id) {
        return (group_id.to_string(), crate::chat::clean_quote(quote));
    }
    warn!(
        group = %group_id,
        other = %other_id,
        identity_confirmed,
        "文件邀请的群归属校验失败，降级为普通设备会话并清除群引用"
    );
    (String::new(), None)
}

/// 这台设备此刻能不能收推送（与 `push_paths_with_dest` 建批次时的在线判据一致；本机隐身不算）。
fn peer_ready_for_push(state: &AppState, peer_id: &str) -> bool {
    state.is_online()
        && !state.is_blocked(peer_id)
        && state
            .get_peer(peer_id)
            .is_some_and(|p| p.online && !p.ip.is_empty() && p.port != 0)
}

/// 现场重建的清单与排队时那份一致吗（路径 / 大小 / 修改时刻 / 解析后的源路径）。
fn same_manifest(fresh: &PushSource, job: &PushJob) -> bool {
    if fresh.is_dir != job.is_dir || fresh.name != job.name {
        return false;
    }
    if fresh.files.len() != job.manifest.len() || fresh.sources.len() != job.sources.len() {
        return false;
    }
    let old: HashMap<&str, (u64, i64)> = job
        .manifest
        .iter()
        .map(|f| (f.path.as_str(), (f.size, f.mtime)))
        .collect();
    if old.len() != job.manifest.len() {
        return false;
    }
    if fresh
        .files
        .iter()
        .any(|f| old.get(f.path.as_str()) != Some(&(f.size, f.mtime)))
    {
        return false;
    }
    fresh
        .sources
        .iter()
        .all(|(rel, abs)| job.sources.get(rel) == Some(abs))
}

/// 对端上线后、发邀请前，重新走一遍源清单并和入队时那份比对：任何文件被改 / 删 / 改名 /
/// 新增（目录）都对不上 → 这条排队推送取消（调用方落「源文件已变化，本机已取消」）。
async fn validate_queued_job(job: &PushJob) -> Result<PushSource, String> {
    if job.items.is_empty() || job.manifest.is_empty() {
        return Err("排队的文件发送缺少清单".into());
    }
    // 静态独占发送：重投前不仅要比对 size/mtime，还要按内容重新确认源仍明确不是图片
    // （入队后/重启期间被替换成 Live JPEG 等图片候选时拒绝发送）。
    if job.static_only {
        validate_static_only_sources(&job.sources)?;
    }
    let fresh = manifest_for_named_paths(&job.items).await?;
    if !same_manifest(&fresh, job) {
        return Err("源文件已变化".into());
    }
    if job.static_only {
        validate_static_only_sources(&fresh.sources)?;
    }
    Ok(fresh)
}

/// 对端上线了：把排队等它的推送按源校验一遍，没变的重新发出邀请，源变了的取消这一批。
///
/// 与 `chat::flush_queued` 同一套触发点（5s 探活判在线、WS 接上、入站自报地址、反向中转
/// 路由、本机切回在线、启动）和同一套单飞闸门（`begin_flush` / `end_flush`）：探活每一拍
/// 都会叫，重复叫是安全的，同一台设备同时只有一条补发在跑。
pub fn flush_queued_pushes(state: &Arc<AppState>, peer_id: &str) {
    if !peer_ready_for_push(state, peer_id) || !state.push.has_queued_for(peer_id) {
        return;
    }
    if !state.push.begin_flush(peer_id) {
        return;
    }
    let state = state.clone();
    let peer_id = peer_id.to_string();
    crate::task::spawn("push queue flush", async move {
        loop {
            if peer_ready_for_push(&state, &peer_id) {
                flush_peer_queued_once(&state, &peer_id).await;
            }
            // 这一轮在飞时又有人叫过（多半是"对端刚上线"）：再走一轮，拿新证据重试。
            if !state.push.end_flush(&peer_id) {
                break;
            }
        }
    });
}

/// 还欠着推送目标（排队中）的每一台设备各叫一次补发（启动 / 本机切回在线 / 路由更新）。
pub fn flush_all_queued_pushes(state: &Arc<AppState>) {
    for peer_id in state.push.peers_with_queued() {
        flush_queued_pushes(state, &peer_id);
    }
}

async fn flush_peer_queued_once(state: &Arc<AppState>, peer_id: &str) {
    let batches = state.push.queued_batches_for(peer_id);
    for (batch_id, invite_ids) in batches {
        // 同批目标共用一份清单：取任意一条 job 校验源即可。
        let Some(job) = invite_ids.iter().find_map(|id| state.push.job(id)) else {
            continue;
        };
        let fresh = match validate_queued_job(&job).await {
            Ok(fresh) => fresh,
            Err(reason) => {
                debug!(%batch_id, %reason, "排队推送的源已变化，取消这一批");
                let _ = cancel_push_batch_with(
                    state,
                    &batch_id,
                    "源文件已变化，本机已取消",
                    "源文件已变化，对方已取消",
                );
                continue;
            }
        };
        if !peer_ready_for_push(state, peer_id) {
            return;
        }
        let Some(peer) = state.get_peer(peer_id) else {
            return;
        };
        let (device_id, self_name) = {
            let config = state.config.lock();
            (config.device_id.clone(), config.device_name.clone())
        };
        let server_port = state.listening_port();
        for invite_id in invite_ids {
            // 校验期间用户可能把这一台取消了：只处理还停在「排队」里的。
            let Some(target) = state.push.target_of_invite(&invite_id) else {
                continue;
            };
            if target.state != push_job::TargetState::Queued {
                continue;
            }
            let Some(job) = state.push.job(&invite_id) else {
                continue;
            };
            // 离线队列重投前同样校验群归属：队列排队期间群可能已解散/本机或目标已不在群里，
            // 此时按当前真实身份确认状态（是否已配对；WS/HTTP 实际认证都以此为准）清空
            // groupId + 群引用（降级为普通设备会话），不把文件归到过期群线。
            let (group_id, quote) = trusted_group_scope(
                state,
                &job.group_id,
                peer_id,
                state.is_paired(peer_id),
                job.quote.clone(),
            );
            state.push.update_status(&invite_id, PushStatus::Invited);
            push_job::batch_set(
                state,
                &invite_id,
                push_job::TargetState::Invited,
                None,
                None,
                true,
            );
            let event = WsEvent::PushInvite {
                invite_id: invite_id.clone(),
                sender: PeerInfo {
                    id: device_id.clone(),
                    name: self_name.clone(),
                },
                name: fresh.name.clone(),
                size: fresh.total,
                is_dir: fresh.is_dir,
                count: fresh.count,
                files: fresh.files.clone(),
                caps: vec![
                    push_job::CAP_STREAM.to_string(),
                    push_job::CAP_AWAIT.to_string(),
                ],
                at: job.at,
                live: job.live,
                group_id,
                quote,
            };
            spawn_invite_delivery(
                state.clone(),
                peer.clone(),
                invite_id,
                event,
                server_port,
                job.dest.clone(),
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Receiver side
// ---------------------------------------------------------------------------

/// 接收方：邀请到点没被处理就自动拒绝（**只服务老对端**）。
///
/// 老对端的 HTTP 邀请挂着等同步响应，本机这边没人管的话它会一直挂着 —— 两边状态必须同时
/// 作废。带 `await1` 的对端（见 `push_job::CAP_AWAIT`）在等一条**报告**，两边都没有时钟：
/// 这条函数对它直接返回，卡片留到用户点、或发送方撤销为止（这就是"一直等"）。
pub fn schedule_invite_timeout(state: Arc<AppState>, invite_id: String) {
    if state.push.invite_supports_await(&invite_id) {
        return;
    }
    crate::task::spawn("push invite decision timeout", async move {
        tokio::time::sleep(INVITE_TTL).await;
        // 只取仍未被接受的 pending 邀请：用户刚好在临界点点了同意时，
        // accepted 已先一步置位，定时器绝不能把进行中的接收当“超时未处理”抢走。
        let Some(invite) = state.push.take_pending_invite(&invite_id) else {
            return;
        };
        info!(%invite_id, "invite expired, auto-rejecting");
        reject_shared(&state, invite, "超时未处理");
    });
}

/// 接收方：同意一条邀请 → 开始拉取（F-52）。
///
/// `root` = 这次接收的落盘根目录：`None` 用设置里的下载目录。只有界面在「每次选择位置」
/// （`DownloadMode::AskEachTime`）下替用户问过目录时才带它 —— 自动接收（已配对 + 长连接
/// 在线，或已配对且开着「已配对设备自动接收」）走的是 `None`。传进来就**先验一次**
/// （必须绝对路径、能建出来），
/// 不合格当场返回错误、这条邀请**原样留着**（卡片还在，用户能换个目录再点一次），也不放行发送方。
///
/// `conflict` = **上传到共享项**时的同名冲突策略（普通推送忽略它）。`/push/upload/invite`
/// 自动收下时恒传 `Overwrite`（与资源管理器一致）；参数保留给传输引擎与单元测试。
/// 上传的落点由共享项决定，`root` 不参与。
pub fn accept_invite(
    state: Arc<AppState>,
    invite_id: &str,
    root: Option<std::path::PathBuf>,
    conflict: Option<UploadConflict>,
) -> Result<(), String> {
    // 落盘那一层由设置决定（S-12）：在拿 inbound 锁**之前**读，锁序单一，不跟自己打结。
    let device_subdir = state.config.lock().device_subdir;
    let (mut invite, sender_id) = {
        let inbound = state.push.inbound.lock();
        let inv = inbound
            .get(invite_id)
            .ok_or_else(|| "文件发送不存在或已超时".to_string())?;
        // 重复点击/重复触发「接收」已经是同一条活动接收：直接成功返回，不重新校验、
        // 不再次 put_pending、不启动第二条下载（否则第二条会失败并把第一条从 inbound 清掉）。
        if inv.accepted {
            return Ok(());
        }
        // 下载要连的地址：邀请带来的地址，或现从地址簿里补一个 —— 补不上就不能开始
        // （缺了它只会空转到天荒地老），也就还没到"放行"的时候。
        let callback = inv
            .callback
            .clone()
            .or_else(|| {
                state
                    .get_peer(&inv.sender.id)
                    .and_then(|p| (!p.ip.is_empty() && p.port != 0).then(|| (p.ip.clone(), p.port)))
            })
            .ok_or_else(|| "发送方地址未知，无法接收".to_string())?;
        (
            InboundInvite {
                invite_id: inv.invite_id.clone(),
                sender: inv.sender.clone(),
                name: inv.name.clone(),
                size: inv.size,
                is_dir: inv.is_dir,
                count: inv.count,
                live: inv.live,
                group_id: inv.group_id.clone(),
                quote: inv.quote.clone(),
                files: inv.files.clone(),
                caps: inv.caps.clone(),
                dest: inv.dest.clone(),
                conflict: inv.conflict,
                resolved: inv.resolved.clone(),
                skipped_files: inv.skipped_files,
                skipped_bytes: inv.skipped_bytes,
                // 上传的落点由共享项决定，绝不让 `root` 顶掉它。
                root: if inv.dest.is_some() { None } else { root.clone() },
                callback: Some(callback),
                responder: None,
                accepted: true,
            },
            inv.sender.id.clone(),
        )
    };

    if let Some(dest) = invite.dest.clone() {
        // 共享项目录：逐段校验 + 建目录（不跟随链接），建完 `resolve_upload_conflicts` 才有东西可查。
        // 单文件共享项根不是目录：目标就是那个文件本身，只允许一个清单项，不做改名/跳过。
        let target = resolve_upload_target(&state, &dest, &sender_id)?;
        if matches!(&target, UploadTarget::Dir(_)) {
            let (_share, access) = upload_share(&state, &dest, &sender_id)?;
            if !access.include_hidden {
                if let Some(hidden) = invite
                    .files
                    .iter()
                    .find(|file| crate::server::share_path_has_hidden_component(&file.path))
                {
                    return Err(format!(
                        "共享项未开启「包含隐藏文件」，不能写入隐藏路径：{}",
                        hidden.path
                    ));
                }
            }
        }
        let dir = ensure_upload_dir(&state, &dest, &sender_id)?;
        let policy = conflict.unwrap_or_default();
        match target {
            UploadTarget::RootFile(_) => {
                if !invite.is_dir {
                    invite.files = invite.manifest();
                    invite.is_dir = true;
                }
                if invite.files.len() != 1 {
                    return Err("单文件共享项只能写回一个文件".into());
                }
                invite.resolved.clear();
                invite.skipped_files = 0;
                invite.skipped_bytes = 0;
            }
            UploadTarget::Dir(_) => resolve_upload_conflicts(&mut invite, &dir, policy)?,
        }
        invite.conflict = policy;
        invite.root = None;
        // 写回的条件提交必须绑定到清单里**唯一**一项；否则一份邀请可以拿别人的
        // `baseRev` 去探测共享项里的其他路径。
        if let Some(expected) = dest.expect_path.as_deref() {
            if dest.base_rev.is_none() {
                return Err("写回前置条件缺少版本".into());
            }
            if !crate::server::safe_relative_share_path(expected) {
                return Err("写回前置路径不合法".into());
            }
            let hits = invite
                .files
                .iter()
                .filter(|file| file.path == expected)
                .count();
            if hits != 1 {
                return Err("写回前置条件没有唯一匹配的清单项".into());
            }
        }
    } else if let Some(base) = root.as_deref() {
        // 目录选择框给的一定是绝对路径；不是就不接（相对路径会挂在进程当前目录上，
        // 落哪儿全凭启动方式，谁也不想要这种"接收方"）。
        if !base.is_absolute() {
            return Err("落盘目录必须是绝对路径".into());
        }
        // 就地验一次可写（不存在的建出来、拔掉的盘/只读目录当场报错）：失败时**什么都别动**，
        // 用户换一个目录重按「接收」即可 —— 比"收了一半才发现写不进去"强。
        let dir = resume::landing_dir(base, &invite.sender.name, device_subdir);
        std::fs::create_dir_all(&dir).map_err(|e| format!("落盘目录不可用：{e}"))?;
    }

    // 放行发送方；但**保留**这条邀请：下载循环拿它当"没被取消"的标志。
    // 标记 accepted 与拿 responder 必须在同一把锁里完成：并发第二次 accept 或 60 秒
    // 定时器只会有一个拿到受理权。
    {
        let mut inbound = state.push.inbound.lock();
        let Some(inv) = inbound.get_mut(invite_id) else {
            return Err("文件发送已被取消".into());
        };
        if inv.accepted {
            return Ok(());
        }
        inv.accepted = true;
        if let Some(tx) = inv.responder.take() {
            let _ = tx.send(true);
        }
    }

    // **从这一刻起这条接收该被接手**：落一份待续传任务 —— 进程之后被杀/关掉，下次启动
    // 自己接着收（见 `resume_pending`）。写在放行之后、起下载之前：没点头的邀请不该在重启
    // 之后自己开始收，那等于替用户点了一次同意。
    state.push.resume.put_pending(invite.to_pending());
    push_job::spawn_download(state, invite, sender_id);
    Ok(())
}

/// 接收方：拒绝一条邀请 —— 界面上的按钮走这里。
pub fn reject_invite(state: &AppState, invite_id: &str) {
    reject_invite_with(state, invite_id, "对方拒绝");
}

/// 同上，但把原因带到本机那条通知上。
///
/// 自动放行（已绑定设备）失败时用它：那种场合**没有人"拒绝"**，是本机收不下
/// （地址未知之类）—— 原因照实说，别让用户以为对面点了拒绝。
pub fn reject_invite_with(state: &AppState, invite_id: &str, reason: &str) {
    // 明确不要这条：待续传任务一并作废（预检那条路不会记任务，这里是兜底 —— 万一
    // 放行之后又走到拒绝，重启后不该再自己开始收）。
    state.push.resume.drop_pending(invite_id);
    let Some(mut invite) = state.push.take_invite(invite_id) else {
        return;
    };
    if let Some(tx) = invite.responder.take() {
        let _ = tx.send(false);
    }
    reject_shared(state, invite, reason);
}

/// 拒绝的共同出口：回执 + 本机通知列表撤掉这张卡。
fn reject_shared(state: &AppState, invite: InboundInvite, reason: &str) {
    let response = WsEvent::PushResponse {
        invite_id: invite.invite_id.clone(),
        accepted: false,
        reason: Some(reason.to_string()),
    };
    if invite.supports_await() {
        // 等报告那一版（`await1`）：这条决定只能从回执通道走 —— 长连接在就先走它，
        // 否则 POST 对方的 `/push/report`。**未绑定设备没有长连接**，HTTP 这一跳是它唯一的路。
        push_job::report_to_sender(state, &invite.sender.id, &invite.callback, response);
    } else if state.ws.has_connection(&invite.sender.id) {
        // 老对端：长连接上照旧回一条（HTTP 那条路的决定是它自己那条同步响应）。
        ws::send_to_peer(state, &invite.sender.id, response);
    }
    ws::emit_ui(
        state,
        ws::events::ui::PUSH_RESPONSE,
        &serde_json::json!({
            "inviteId": invite.invite_id,
            "accepted": false,
            "reason": reason,
        }),
    );
    // 拒绝也是个结局：发送方那边可能还是靠对账（`PushAsk`）补上的，这里把真话说出去。
    state.push.record_outcome(
        &invite.invite_id,
        &invite.sender.id,
        "rejected",
        0,
        Some(reason.to_string()),
    );
}

/// 老协议那条路写下的**半截文件**的清理入口：算好落盘根，剩下的交给 `push_job::discard_legacy`。
///
/// 落盘根用 `resume::landing_dir(<根>, <对端名>, <设置里的那层>)` —— 与下载循环是**同一份输入**
/// （那次邀请的根 / 对端自报的名字 / 设置），差一样删的就不是它写的那个位置。
///
/// `files` = (清单里的相对路径, 总大小)：只有"本机写过、还没写完"的那几个会被删（判据在
/// `discard_legacy` 里，别在这里改口径）。
fn discard_legacy_receive(
    state: &AppState,
    invite_id: &str,
    sender_name: &str,
    root: Option<&std::path::Path>,
    files: &[(&str, u64)],
) {
    let (download_dir, device_subdir) = {
        let config = state.config.lock();
        (config.download_dir.clone(), config.device_subdir)
    };
    let base = resume::landing_dir(
        root.unwrap_or(download_dir.as_path()),
        sender_name,
        device_subdir,
    );
    push_job::discard_legacy(state, invite_id, &base, files, None);
}

/// 接收方：取消正在进行的接收（**新协议**那份按文件身份存的块位图留着，用户手动重推一次仍省得下）。
///
/// **老协议**那条路不一样：它那份记录按**邀请 id** 存、半截文件又写在最终路径上，取消之后这条
/// 邀请不会再被接手（下面第一行的 `drop_pending`）、重推一次又是新 id —— 留着就是一对
/// "永远没人清"的记录 + 假文件，所以一并收掉（见 `push_job::discard_legacy`）。
///
/// **但不再自动接着拉**（`resume_pending` 的名单里把它去掉）：自动续传的前提是"用户没喊停"，
/// 而这里正是用户喊停的那一下 —— 关掉应用是"可能想停"，点这颗按钮是"就是要停"。
pub fn cancel_receive(state: &AppState, invite_id: &str) {
    state.push.resume.drop_pending(invite_id);
    // 暂停中的那条：先摘表、再放开闸门 —— worker 正等在 `wait_for` 上，不放它就永远醒不过来
    // （表摘了、任务还在，比留着更难查）。醒来后它会看到邀请已被取走，照常走清理。
    if let Some(control) = state.receive_downloads.lock().remove(invite_id) {
        control.set_paused(false);
    }
    let Some(invite) = state.push.take_invite(invite_id) else {
        return;
    };
    // 老协议那条路的收尾清理（邀请此刻已经在手里，落盘根与清单都从它推）。
    let manifest = invite.manifest();
    let sizes: Vec<(&str, u64)> = manifest.iter().map(|f| (f.path.as_str(), f.size)).collect();
    if invite.dest.is_none() {
        // 上传走新协议，`.part` 由 `sweep_stale` / 位图管理；不要拿下载目录去套。
        discard_legacy_receive(
            state,
            invite_id,
            &invite.sender.name,
            invite.root.as_deref(),
            &sizes,
        );
    }
    // 下载循环发现邀请没了就会收手；这里替它把话带到发送方 ——
    // 否则对面永远停在"正在传输"，那条 job 没有超时兜底。
    push_job::report_to_sender(
        state,
        &invite.sender.id,
        &invite.callback,
        WsEvent::PushDone {
            invite_id: invite.invite_id.clone(),
            status: "failed".into(),
            reason: Some("接收方已取消".into()),
        },
    );
    ws::emit_ui(
        state,
        ws::events::ui::PUSH_DONE,
        &serde_json::json!({
            "inviteId": invite.invite_id,
            "status": "cancelled",
        }),
    );
    // 这条 `PushDone` 走的是"尽力而为"的回执路（链路断了就没了），对账时也要答得出来。
    state.push.record_outcome(
        &invite.invite_id,
        &invite.sender.id,
        "cancelled",
        0,
        Some("接收方已取消".into()),
    );
    // 取消 = 那条还没传完的推送要能接着传，所以那些还没落盘的进度必须现在就落地
    // （见 `ResumeStore::flush`）：新协议的块位图靠它，老的续传记录则刚被上面那条清理收掉了。
    state.push.resume.flush();
    warn!(%invite_id, "receive cancelled; 老协议的半截文件与记录已收掉，块位图留着");
}

// ---------------------------------------------------------------------------
// 自动续传：进程重启之后接着收
// ---------------------------------------------------------------------------

/// 每一拍（启动时 + 每 5s 一拍）看一遍还没传完的接收任务，按退避台阶接着收。
///
/// 判据与纪律：
/// - **这一轮还在跑**（邀请还在 `inbound` 里）→ 跳过。它同时是 TTL 的豁免：真的在传的那条
///   不该被 7 天窗口砍掉（"有进展"由 `touch_pending` 在文件收尾时刷新）。
/// - **过期**（7 天没进展）→ 终态收尾并说清原因；文件级位图留着（用户手动重推仍接着传）。
/// - **没到退避台阶** → 跳过（够不着对端时就是靠它"先放着不管"，见 `RETRY_BACKOFF`）。
/// - 其余 → 重建邀请（`PendingInbound::to_invite`）、挂回 `inbound`、走同一条
///   `spawn_download`：新数据面按**文件身份**接手块位图、老数据面按**同一个邀请 id**接手
///   offset —— 两条路都不必重传已经落盘的那些字节。位图已经满了的那些文件连网都不用上
///   （`run` 的收尾兜底直接把 `.part` 改名落位）。
///
/// 幂等、随时可叫：那一拍本来就只是"看一遍名单"（退避在 `attempt_due` 里把关）。
pub fn resume_pending(state: &Arc<AppState>) {
    let now = resume::now_secs();
    // 任务删了但退避记账还在（内存里的一点点残留，顺手扫掉）。
    state.push.resume.prune_attempts();
    for rec in state.push.resume.pending_entries() {
        if state.push.inbound.lock().contains_key(&rec.invite_id) {
            continue;
        }
        if rec.expired(now) {
            // 这条待续传任务到此为止。老协议那条路的**半截文件与记录一并收掉**：邀请早就不在
            // `inbound` 里了（这条任务一直在退避重试、没跑起来），所以落盘根与清单得从这条任务
            // 自己推 —— 输入与下载循环用的是同一套（那次邀请的根 + 对端名 + 设置），
            // 见 `discard_legacy_receive`。不这么做，这对记录 + 最终路径上的半截文件就没人清了。
            let files: Vec<(&str, u64)> = rec
                .files
                .iter()
                .map(|f| (f.path.as_str(), f.size))
                .collect();
            if rec.dest.is_none() {
                discard_legacy_receive(
                    state,
                    &rec.invite_id,
                    &rec.sender_name,
                    rec.root.as_deref().map(std::path::Path::new),
                    &files,
                );
            } else {
                // 上传的残留是共享项里的 `.part`（按文件身份），与邀请 id 记录无关。
                state.push.resume.clear(&rec.invite_id);
            }
            push_job::fail_download(
                state,
                &rec.sender_id,
                &rec.callback,
                &rec.invite_id,
                format!(
                    "等了 {} 天也没传完，已放弃（发送方一直没出现）",
                    resume::PENDING_TTL_SECS / 86400
                ),
            );
            continue;
        }
        if !state.push.resume.attempt_due(&rec.invite_id) {
            continue;
        }
        state.push.resume.note_attempt(&rec.invite_id);
        // 离线重投前同样校验群归属：群已不存在、本机已退群、发送方已不是成员或身份未确认
        // （未配对来源）→ 清空 groupId 与群引用（降级为普通设备会话），不把续传文件写进群聊天线。
        let identity_confirmed = state.is_paired(&rec.sender_id);
        let (group_id, quote) = trusted_group_scope(
            state,
            &rec.group_id,
            &rec.sender_id,
            identity_confirmed,
            rec.quote.clone(),
        );
        // 挂回 `inbound`：它同时是"这一轮在跑"的标志（`cancel_receive` 也靠它叫停）。
        let mut pending = rec.to_invite();
        pending.group_id = group_id.clone();
        pending.quote = quote.clone();
        match state.push.insert_invite(pending) {
            push_job::InsertInviteResult::Inserted => {
                debug!(invite = %rec.invite_id, sender = %rec.sender_id, "接着收这条没传完的推送");
                let mut running = rec.to_invite();
                running.group_id = group_id;
                running.quote = quote;
                push_job::spawn_download(state.clone(), running, rec.sender_id.clone());
            }
            push_job::InsertInviteResult::Duplicate => {
                debug!(invite = %rec.invite_id, "续传邀请已在 inbound 中，跳过重复启动");
            }
            push_job::InsertInviteResult::Rejected => {
                debug!(invite = %rec.invite_id, "入站表已满且全是活动接收，稍后再续传");
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 对账：回执丢了怎么办（`PushAsk` / `PushState`）
// ---------------------------------------------------------------------------

/// 发送方：把本机发出去的、**还没落终态**的邀请问一遍对端。
///
/// 调用点与文本消息的"排队补发"（`chat::flush_queued`）是同一批，理由也一样：
/// **链路在的时候不主动对账，回执丢了就永远对不上账**。回执（进度/完成/拒绝）是"一次、
/// 尽力而为"的 —— 长连接断在"检查有没有会话"与"真的发出去"之间、或那一跳 HTTP 补发失败，
/// 发送方那一台就会一直停在「等待」（带 `await1` 的对端没有时钟，见 `push_job::CAP_AWAIT`），
/// 而对面其实早就拒了、或者早就收完了。
///
/// 幂等 + 节流（`PushStore::ask_due`），所以每 5 秒一拍地叫它不会刷屏；没有待对账的邀请
/// 就什么都不做（连闸门都不动）。只走长连接：对账的前提就是"链路在"。
pub fn reconcile(state: &Arc<AppState>, peer_id: &str) {
    if !state.ws.has_connection(peer_id) {
        return;
    }
    let invite_ids = state.push.waiting_invites_of(peer_id);
    if invite_ids.is_empty() || !state.push.ask_due(peer_id) {
        return;
    }
    let ask_id = uuid::Uuid::new_v4().to_string();
    debug!(%peer_id, count = invite_ids.len(), %ask_id, "推送对账：问对端这些邀请的结果");
    if !state
        .ws
        .send(peer_id, WsEvent::PushAsk { ask_id, invite_ids })
    {
        debug!(%peer_id, "推送对账：问不出去（会话刚断），等下一拍");
    }
}

/// 接收方：如实回答一条对账（`PushAsk`）—— 本机还拿着的答 `waiting`，
/// 处理过的按结局答，没见过的答 `unknown`（= 那条邀请根本没送到）。
pub fn answer_ask(state: &AppState, peer_id: &str, ask_id: &str, invite_ids: &[String]) -> WsEvent {
    let states = invite_ids
        .iter()
        .map(|id| state.push.answer_invite_state(id, peer_id))
        .collect::<Vec<_>>();
    debug!(%peer_id, %ask_id, count = invite_ids.len(), "推送对账：答对端");
    WsEvent::PushState {
        ask_id: ask_id.to_string(),
        states,
    }
}

/// 发送方：把对账的答案落到批次上 —— 这就是"回执丢了"的补漏。
///
/// 只认**属于这台设备**的邀请（答案里塞了别人的 id 就记一句、不落账）。落到批次上的写法
/// 与真实回执完全同路（`batch_set`），所以"本机推测的失败"能被对端的成功纠正，
/// 而"用户取消 / 对端拒绝"这些明确意图改不动（见 `push_job::late_success`）。
pub fn apply_push_states(
    state: &AppState,
    peer_id: &str,
    ask_id: &str,
    states: &[push_job::PushInviteStateWire],
) {
    use push_job::{batch_set, PushStatus, TargetState};
    for s in states {
        let Some(target) = state.push.target_of_invite(&s.invite_id) else {
            // 批次已经收起（整批走完就丢了）或者这条不属于本机发出去的推送。
            continue;
        };
        if target.peer_id != peer_id {
            warn!(%peer_id, invite_id = %s.invite_id, "对账答案里混进了别的设备的邀请，忽略");
            continue;
        }
        match s.state.as_str() {
            "done" => {
                state.push.remove_job(&s.invite_id);
                batch_set(state, &s.invite_id, TargetState::Done, None, None, true);
            }
            "failed" => {
                state.push.remove_job(&s.invite_id);
                batch_set(
                    state,
                    &s.invite_id,
                    TargetState::Failed,
                    None,
                    Some(s.reason.clone().unwrap_or_else(|| "对端接收失败".into())),
                    true,
                );
            }
            "rejected" => {
                state.push.remove_job(&s.invite_id);
                batch_set(
                    state,
                    &s.invite_id,
                    TargetState::Rejected,
                    None,
                    // 用对端给的原因：同样是 `rejected`，"对方拒绝"和"超时未处理"是两件事，
                    // 卡片上那句话该说准（`reject_shared` 两种都走这一档）。
                    Some(
                        s.reason
                            .clone()
                            .unwrap_or_else(|| "对方拒绝了这次发送".into()),
                    ),
                    true,
                );
            }
            "cancelled" => {
                state.push.remove_job(&s.invite_id);
                batch_set(
                    state,
                    &s.invite_id,
                    TargetState::Failed,
                    None,
                    Some("对方取消了接收".into()),
                    true,
                );
            }
            "waiting" => {
                // 对端还拿着这条邀请：未绑定的是"等它点同意"（界面别改口），已配对的它自己
                // 就开收了 —— 那就是"传输中"，卡片该从「等待开始」挪到进度那一档。
                // 已有进度（Downloading/Completed）时不能被对账的 waiting 回答打回 Accepted。
                let job_invited = state
                    .push
                    .job(&s.invite_id)
                    .is_some_and(|job| matches!(job.status, PushStatus::Invited));
                if job_invited {
                    state.push.update_status(&s.invite_id, PushStatus::Accepted);
                }
                if target.paired {
                    batch_set(
                        state,
                        &s.invite_id,
                        TargetState::Sending,
                        Some(s.received),
                        None,
                        false,
                    );
                }
            }
            // 对端没有这条邀请（本机没见过 / 记录已过期）：它根本没送到 —— 当场收手，
            // 不必一直等着（带 `await1` 的对端没有时钟，凭证就在这条回答里）。
            // 发送方随后重试时对端会正常收到。
            other => {
                debug!(invite_id = %s.invite_id, state = %other, "对账：对端没有这条邀请");
                state.push.remove_job(&s.invite_id);
                batch_set(
                    state,
                    &s.invite_id,
                    TargetState::Failed,
                    None,
                    Some("对端没有这条邀请（没送达）".into()),
                    true,
                );
            }
        }
    }
    debug!(%peer_id, %ask_id, "推送对账答案已落账");
}

// ---------------------------------------------------------------------------
// tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::mpsc;

    fn temp_dir(tag: &str) -> crate::test_support::TestDir {
        crate::test_support::TestDir::new(&format!("manifest_{tag}"))
    }

    /// root 可以无视 `chmod 000`；在 root（例如 WSL 默认用户）下这两个权限用例测不到拒绝。
    #[cfg(unix)]
    fn running_as_root() -> bool {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata("/proc/self")
            .map(|m| m.uid() == 0)
            .unwrap_or(false)
    }

    /// 镜像/数据目录这两个闸门只有**登记过的那一份写回源**能过；普通文件照旧放行，
    /// 未登记的镜像路径照旧拒绝。
    #[test]
    fn only_a_trusted_mirror_copy_bypasses_the_data_dir_guards() {
        let root = temp_dir("guard");
        let mirror = root.join("mirror");
        let copy = mirror.join("peer").join("share").join("a.txt");
        assert!(data_dir_source_allowed(&copy, false, &root, &mirror).is_err());
        assert!(
            data_dir_source_allowed(&copy, true, &root, &mirror).is_ok(),
            "登记过的镜像副本是写回的唯一例外"
        );

        let normal_root = temp_dir("guard_normal");
        let normal = normal_root.join("a.txt");
        assert!(data_dir_source_allowed(&normal, false, &root, &mirror).is_ok());

        std::fs::remove_dir_all(&root).unwrap();
        std::fs::remove_dir_all(normal.parent().unwrap()).unwrap();
    }

    /// 一台有共享项（`share-1`，指向 `<temp>/share`）的 AppState。
    fn upload_state(tag: &str) -> (Arc<AppState>, PathBuf) {
        let dir = temp_dir(tag);
        let share = dir.join("share");
        std::fs::create_dir_all(&share).unwrap();
        let app = AppState::new(crate::config::test_config(), dir.join("config.toml"));
        app.hold_test_dir(dir.clone());
        let state = Arc::new(app);
        state.config.lock().shares.push(crate::config::ShareItem {
            id: "share-1".into(),
            name: "共享项".into(),
            path: share,
            created_at: chrono::Utc::now(),
            broadcast_enabled: true,
            include_hidden: false,
            allow_write_back: true,
            peer_access: None,
        });
        (state, dir.pathbuf())
    }

    fn upload_dest(path: &str) -> UploadDest {
        UploadDest {
            share_id: "share-1".into(),
            path: path.into(),
            share_name: String::new(),
            silent: false,
            base_rev: None,
            expect_path: None,
        }
    }

    fn upload_invite(files: Vec<FileEntry>, dest_path: &str) -> InboundInvite {
        InboundInvite {
            invite_id: "inv-upload".into(),
            sender: PeerInfo {
                id: "peer-a".into(),
                name: "PC-A".into(),
            },
            name: files.first().map(|f| f.path.clone()).unwrap_or_default(),
            size: files.iter().map(|f| f.size).sum(),
            is_dir: true,
            count: files.len(),
            live: false,
            group_id: String::new(),
            quote: None,
            files,
            caps: vec![push_job::CAP_STREAM.to_string()],
            dest: Some(upload_dest(dest_path)),
            conflict: UploadConflict::default(),
            resolved: HashMap::new(),
            skipped_files: 0,
            skipped_bytes: 0,
            root: None,
            callback: None,
            responder: None,
            accepted: false,
        }
    }

    /// 上传目录只许在共享项里面：`..` 直接拒，不存在的子目录逐段建出来。
    #[test]
    fn upload_dir_cannot_escape_the_share() {
        let (state, dir) = upload_state("upload_escape");
        assert!(resolve_upload_dir(&state, &upload_dest("../outside"), "peer-t").is_err());
        assert!(resolve_upload_dir(&state, &upload_dest("ok/../outside"), "peer-t").is_err());

        let made = ensure_upload_dir(&state, &upload_dest("sub/dir"), "peer-t").unwrap();
        assert!(made.is_dir(), "不存在的目标目录要逐段建出来");
        assert!(made.starts_with(dir.join("share").canonicalize().unwrap()));

        // 同名文件挡在路径上：不能把它当成目录继续建。
        std::fs::write(dir.join("share").join("blocked"), b"x").unwrap();
        assert!(ensure_upload_dir(&state, &upload_dest("blocked"), "peer-t").is_err());

        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// 上传落点按设备鉴权：范围外设备不可见、只读设备不能上传、含隐藏按设备生效。
    #[test]
    fn upload_respects_per_device_scope_write_back_and_hidden() {
        let (state, dir) = upload_state("upload_scope");
        state.config.lock().shares[0].peer_access = Some(vec![
            crate::config::SharePeerGrant {
                peer_id: "peer-w".into(),
                allow_write_back: true,
                include_hidden: false,
            },
            crate::config::SharePeerGrant {
                peer_id: "peer-r".into(),
                allow_write_back: false,
                include_hidden: false,
            },
        ]);
        let root = upload_dest("");
        assert!(validate_upload_dest(&state, &root, "peer-w").is_ok());
        let err = validate_upload_dest(&state, &root, "peer-r").unwrap_err();
        assert!(err.contains("只读"), "只读设备要明确报只读: {err}");
        let err = validate_upload_dest(&state, &root, "peer-x").unwrap_err();
        assert!(err.contains("不在共享范围"), "范围外设备不可见: {err}");

        let hidden = upload_dest(".env");
        assert!(
            validate_upload_dest(&state, &hidden, "peer-w").is_err(),
            "默认不含隐藏时不能上传到隐藏路径"
        );
        state.config.lock().shares[0].peer_access.as_mut().unwrap()[0].include_hidden = true;
        assert!(
            validate_upload_dest(&state, &hidden, "peer-w").is_ok(),
            "该设备开含隐藏后可以写到隐藏路径"
        );
        let err = validate_upload_dest(&state, &hidden, "peer-r").unwrap_err();
        assert!(err.contains("只读"), "只读设备即使没隐藏问题也先被写回拦住: {err}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 共享根本身是一个文件时，`dest.path == ""` 表示“覆盖这个文件本身”，不是“写进
    /// 一个名为空串的目录”；子路径仍然拒绝。
    #[test]
    fn upload_target_can_be_a_single_file_share_root() {
        let (state, dir) = upload_state("upload_root_file");
        let share = dir.join("share");
        std::fs::remove_dir_all(&share).unwrap();
        std::fs::write(&share, b"old").unwrap();
        let dest = upload_dest("");
        let canonical = share.canonicalize().unwrap();

        assert_eq!(
            resolve_upload_target(&state, &dest, "peer-t").unwrap(),
            UploadTarget::RootFile(canonical.clone())
        );
        assert!(resolve_upload_dir(&state, &dest, "peer-t").is_err(), "文件根不是目录");
        assert_eq!(
            ensure_upload_dir(&state, &dest, "peer-t").unwrap(),
            canonical.parent().unwrap().to_path_buf(),
            "文件根没有目录要建，只返回父目录"
        );
        assert_eq!(validate_upload_dest(&state, &dest, "peer-t").unwrap(), "共享项");

        let mut sub = dest;
        sub.path = "sub".into();
        assert!(resolve_upload_target(&state, &sub, "peer-t").is_err());

        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// 三种冲突策略：跳过一个都不动、覆盖保留原清单、改名排到不撞的编号（同批已预订的也算）。
    #[test]
    fn upload_conflicts_never_touch_existing_files_unless_overwriting() {
        let (_state, dir) = upload_state("upload_conflict");
        let share = dir.join("share");
        std::fs::write(share.join("a.txt"), b"old").unwrap();
        std::fs::write(share.join("a (1).txt"), b"old1").unwrap();

        let files = || {
            vec![
                FileEntry {
                    path: "a.txt".into(),
                    size: 3,
                    mtime: 0,
                },
                FileEntry {
                    path: "b.txt".into(),
                    size: 1,
                    mtime: 0,
                },
                FileEntry {
                    path: "a (2).txt".into(),
                    size: 1,
                    mtime: 0,
                },
            ]
        };

        let mut skip = upload_invite(files(), "");
        resolve_upload_conflicts(&mut skip, &share, UploadConflict::Skip).unwrap();
        // `a.txt` 跳过；`b.txt` 与 `a (2).txt` 不存在 → 保留。
        assert_eq!(skip.files.len(), 2);
        assert_eq!(skip.skipped_files, 1);
        assert_eq!(skip.skipped_bytes, 3);
        assert_eq!(std::fs::read(share.join("a.txt")).unwrap(), b"old");

        let mut over = upload_invite(files(), "");
        resolve_upload_conflicts(&mut over, &share, UploadConflict::Overwrite).unwrap();
        assert_eq!(over.files.len(), 3);
        assert!(over.resolved.is_empty(), "覆盖档落点保持清单路径");

        let mut rename = upload_invite(files(), "");
        resolve_upload_conflicts(&mut rename, &share, UploadConflict::Rename).unwrap();
        // `a.txt` 先抢到 `a (2).txt`（磁盘上没有、同批还没预订）；清单里本来那条
        // `a (2).txt` 随后发现落点被预订，再挪开 —— 两条清单项绝不能落进同一个路径。
        assert_eq!(
            rename.resolved.get("a.txt").map(String::as_str),
            Some("a (2).txt")
        );
        assert_eq!(
            rename.resolved.get("a (2).txt").map(String::as_str),
            Some("a (2) (1).txt")
        );
        assert_eq!(rename.resolved.get("b.txt"), None, "不冲突的项保持清单路径");
        let mut targets: Vec<&String> = rename.resolved.values().collect();
        targets.sort();
        targets.dedup();
        assert_eq!(targets.len(), rename.resolved.len(), "改名结果必须互不相同");
        assert_eq!(std::fs::read(share.join("a.txt")).unwrap(), b"old");

        // 父链里躺着一个同名文件：这条清单项永远建不出目录，同意时就该拒（别留到下载循环里
        // 无限重试）。
        std::fs::write(share.join("blocker"), b"x").unwrap();
        let mut bad = upload_invite(
            vec![FileEntry {
                path: "blocker/x.txt".into(),
                size: 1,
                mtime: 0,
            }],
            "",
        );
        assert!(resolve_upload_conflicts(&mut bad, &share, UploadConflict::Skip).is_err());

        // 同名落点是目录：Overwrite 不能把它替换成文件；Skip / Rename 才行。
        std::fs::create_dir(share.join("adir")).unwrap();
        let mut bad = upload_invite(
            vec![FileEntry {
                path: "adir".into(),
                size: 1,
                mtime: 0,
            }],
            "",
        );
        assert!(resolve_upload_conflicts(&mut bad, &share, UploadConflict::Overwrite).is_err());
        let mut ok = upload_invite(
            vec![FileEntry {
                path: "adir".into(),
                size: 1,
                mtime: 0,
            }],
            "",
        );
        resolve_upload_conflicts(&mut ok, &share, UploadConflict::Skip).unwrap();
        assert!(ok.files.is_empty(), "同名目录按跳过处理");

        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// 链接不进去、也不数它里面有多少东西：junction 回环会让走查把同一棵树翻几百遍
    /// （`%LOCALAPPDATA%\Application Data` 就是指向自己父目录的那种），
    /// 而"跳过了 N 项"里的 N 数的是**项**（这个链接本身），不是它背后的文件数。
    #[tokio::test]
    async fn links_are_skipped_not_followed() {
        let dir = temp_dir("link");
        std::fs::create_dir_all(dir.join("真").join("深")).unwrap();
        std::fs::write(dir.join("真").join("深").join("a.txt"), b"hi").unwrap();
        std::fs::write(dir.join("散.txt"), b"xy").unwrap();
        let link = dir.join("回环");
        // 指向自己的父目录 = 真正的回环：跟随它，走查就永远走不完。
        if !crate::unsendable::make_link_for_test(&link, &dir) {
            eprintln!("这台机器造不出链接，跳过这条");
            std::fs::remove_dir_all(&dir).unwrap();
            return;
        }

        let (files, total, skipped) = collect_dir_manifest(&dir).await.unwrap();
        let mut names: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
        names.sort();
        assert_eq!(
            names,
            vec!["散.txt", "真/深/a.txt"],
            "只该有真实文件，没有回环翻出来的副本"
        );
        assert_eq!(total, 4);
        assert_eq!(skipped, 1, "跳过的是那个链接本身");

        std::fs::remove_dir(&link).unwrap_or_else(|_| std::fs::remove_file(&link).unwrap());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// 顶层源是用户**明确点的**：是链接就当场报错，别静默跳成一个空清单
    /// （那样用户只会看到"没有可推送的文件"，根本不知道自己选错了什么）。
    #[tokio::test]
    async fn top_level_link_source_is_refused() {
        let dir = temp_dir("toplink");
        std::fs::create_dir_all(dir.join("真")).unwrap();
        let link = dir.join("链接");
        if !crate::unsendable::make_link_for_test(&link, &dir.join("真")) {
            eprintln!("这台机器造不出链接，跳过这条");
            std::fs::remove_dir_all(&dir).unwrap();
            return;
        }

        let Err(err) = manifest_for_paths(&[link.clone()]).await else {
            panic!("顶层是链接的源必须当场拒绝");
        };
        assert!(err.contains("链接"), "该说清是链接的问题，实际：{err}");

        std::fs::remove_dir(&link).unwrap_or_else(|_| std::fs::remove_file(&link).unwrap());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// 卷根上的系统文件（`pagefile.sys`…）不能被当成推送源 —— 它读不了，也不该送。
    #[cfg(windows)]
    #[tokio::test]
    async fn root_level_system_file_is_refused() {
        let pagefile = PathBuf::from("C:\\pagefile.sys");
        if tokio::fs::symlink_metadata(&pagefile).await.is_err() {
            return; // 这台机器关掉了分页文件：没有可测的
        }
        let Err(err) = manifest_for_paths(&[pagefile]).await else {
            panic!("卷根上的系统文件必须当场拒绝");
        };
        assert!(err.contains("系统"), "该说清是系统自己的东西，实际：{err}");
    }

    /// 读不到的项**跳过 + 计数**，不能把整批拖垮：用户的目录树里有一个打不开的
    /// 子目录是常事（权限、刚好被删），为此拒绝整批等于什么都传不了。
    #[cfg(unix)]
    #[tokio::test]
    async fn unreadable_subdir_is_skipped_and_counted() {
        use std::os::unix::fs::PermissionsExt;
        if running_as_root() {
            eprintln!("以 root 运行，chmod 000 不生效，跳过权限用例");
            return;
        }
        let dir = temp_dir("denied");
        std::fs::create_dir_all(dir.join("看得见")).unwrap();
        std::fs::write(dir.join("看得见").join("a.txt"), b"x").unwrap();
        let shut = dir.join("打不开");
        std::fs::create_dir_all(&shut).unwrap();
        std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0o000)).unwrap();

        let (files, _, skipped) = collect_dir_manifest(&dir).await.unwrap();
        assert_eq!(files.len(), 1, "看得见的那份照常进清单");
        assert_eq!(skipped, 1, "打不开的那个子目录算一项");

        std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// 但**用户点的那个源**读不到仍然整条失败：界面得说出"这个目录读不了"，
    /// 而不是推一个空清单出去。
    #[cfg(unix)]
    #[tokio::test]
    async fn unreadable_root_still_fails_the_whole_source() {
        use std::os::unix::fs::PermissionsExt;
        if running_as_root() {
            eprintln!("以 root 运行，chmod 000 不生效，跳过权限用例");
            return;
        }
        let dir = temp_dir("denied_root");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o000)).unwrap();

        let Err(err) = manifest_for_paths(&[dir.pathbuf()]).await else {
            panic!("源目录读不到必须整条失败");
        };
        assert!(err.contains("读取目录失败"), "实际：{err}");

        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// 清单的形状：目录里混着链接、读不到的项时，**计数照实回到 `PushSource`** ——
    /// 卡片上"已跳过 N 项"读的就是它，数字错了用户就不知道清单少了什么。
    #[tokio::test]
    async fn skipped_survives_into_the_source() {
        let dir = temp_dir("count");
        std::fs::create_dir_all(dir.join("子")).unwrap();
        std::fs::write(dir.join("子").join("a.txt"), b"x").unwrap();
        let link = dir.join("链接");
        if !crate::unsendable::make_link_for_test(&link, &dir.join("子")) {
            eprintln!("这台机器造不出链接，跳过这条");
            std::fs::remove_dir_all(&dir).unwrap();
            return;
        }

        let source = manifest_for_paths(&[dir.pathbuf()]).await.unwrap();
        assert_eq!(source.skipped, 1);
        assert_eq!(source.files.len(), 1);
        assert!(source.is_dir, "有清单的推送才是目录语义");

        std::fs::remove_dir(&link).unwrap_or_else(|_| std::fs::remove_file(&link).unwrap());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    // ── 覆盖名（F-119）：对端看到的名字与本机读字节的路径 ────────────────────

    /// 覆盖名只改**清单里的那一个词**：`files` 写它、`sources` 仍指着源路径。
    ///
    /// 这条钉的是"发送应用"那条路的地基：源是设备上某个 `/data/app/…/base.apk`（只读、
    /// 不会改名、也不会拷一份出来），对端该看到的是应用自己的名字。
    #[tokio::test]
    async fn an_override_only_changes_the_name_the_peer_sees() {
        let dir = temp_dir("rename");
        let apk = dir.join("base.apk");
        std::fs::write(&apk, b"fake-apk").unwrap();
        let shown = "微信_8.0.50(2600)_com.tencent.mm.apk";

        let items = vec![(apk.clone(), Some(shown.to_string()))];
        let source = manifest_for_named_paths(&items).await.unwrap();

        // 单文件推送：清单名就是落盘名（对端只认名字与大小），所以 `name` 也得是覆盖名 ——
        // 少了这一处，对端收到的会是一条叫 `base.apk` 的文件。
        assert_eq!(source.name, shown);
        assert_eq!(source.files.len(), 1);
        assert_eq!(source.files[0].path, shown);
        assert_eq!(source.files[0].size, 8);
        assert!(!source.is_dir, "单文件推送没有清单可言");

        // 本机那份翻译表仍指着真的那份文件（下载端点每次请求都按它开文件）。
        let real = source
            .sources
            .get(shown)
            .expect("翻译表要按**清单里的名字**建键");
        assert_eq!(std::fs::read(real).unwrap(), b"fake-apk");

        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// 脏覆盖名进不来：净化在对端落盘那关是**必需**的（`:` 会让整次接收判失败），
    /// 净化后为空 = 没有覆盖名，退回源自己的名字。
    #[tokio::test]
    async fn dirty_override_names_are_cleaned_or_dropped() {
        let dir = temp_dir("rename_dirty");
        let a = dir.join("base.apk");
        std::fs::write(&a, b"a").unwrap();

        let items = vec![(a.clone(), Some("X: 编辑器.apk".to_string()))];
        let source = manifest_for_named_paths(&items).await.unwrap();
        assert_eq!(source.files[0].path, "X_ 编辑器.apk");

        let items = vec![(a.clone(), Some("...".to_string()))];
        let source = manifest_for_named_paths(&items).await.unwrap();
        assert_eq!(source.files[0].path, "base.apk", "洗成空串就该退回源名");
        assert_eq!(source.name, "base.apk");

        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// 两个源带同一个覆盖名时**照样去重**（编号插在扩展名前面）：清单里的路径必须唯一，
    /// 否则对端两条清单项落到同一个路径上，谁覆盖谁看运气。
    #[tokio::test]
    async fn duplicate_override_names_are_deduped() {
        let dir = temp_dir("rename_dup");
        let a = dir.join("one.apk");
        let b = dir.join("two.apk");
        std::fs::write(&a, b"1").unwrap();
        std::fs::write(&b, b"2").unwrap();

        let items = vec![
            (a.clone(), Some("同名.apk".to_string())),
            (b.clone(), Some("同名.apk".to_string())),
        ];
        let source = manifest_for_named_paths(&items).await.unwrap();
        assert_eq!(source.files[0].path, "同名.apk");
        assert_eq!(source.files[1].path, "同名 (2).apk");
        assert_eq!(source.sources.len(), 2);

        std::fs::remove_dir_all(&dir).unwrap();
    }

    // ── 混版本：对面回的那句"拒绝"该怎么说 ────────────────────────────────────

    /// `accepted:false` 而且**没有 `pending`** = 对端不认识 `await1`（老版本）。
    ///
    /// 老对端那句拒绝分不出"用户点了拒绝"与"60 秒到点自动作废"（它不带 `reason`）——
    /// 所以卡片上不能写死"对方拒绝"，得如实说"对面是老版本、按老规矩办"，让人知道
    /// 该往哪边走（升级对端）。对端**给了**原因就原话用它。
    #[test]
    fn a_synchronous_refusal_names_an_old_peer() {
        let legacy = InviteDecision {
            accepted: false,
            pending: false,
            reason: None,
        };
        let why = refusal_reason("PC-UB", &legacy);
        assert!(
            why.contains("老版本"),
            "老对端要说清是老版本，别写死「对方拒绝」：{why}"
        );
        assert!(why.contains("PC-UB"), "卡片上要认得出是哪一台：{why}");

        let with_reason = InviteDecision {
            accepted: false,
            pending: false,
            reason: Some("落盘目录不可用".into()),
        };
        assert_eq!(
            refusal_reason("PC-UB", &with_reason),
            "落盘目录不可用",
            "对端给了原因就原话用它"
        );
    }

    /// 同一邀请重复点「接收」必须幂等：第二次直接返回，不重新启动下载；
    /// 已接受标记还让 60 秒超时任务不能再把它当“超时未处理”取走。
    #[tokio::test]
    async fn accepting_the_same_invite_twice_is_idempotent() {
        let dir = temp_dir("accept_twice");
        let state = Arc::new(AppState::new(
            crate::config::Config::default(),
            dir.join("config.toml"),
        ));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let holder = tokio::spawn(async move {
            if let Ok((stream, _)) = listener.accept().await {
                tokio::time::sleep(Duration::from_secs(5)).await;
                drop(stream);
            }
        });
        let invite = InboundInvite {
            invite_id: "inv-twice".into(),
            sender: PeerInfo {
                id: "peer-twice".into(),
                name: "PC-TWICE".into(),
            },
            name: "a.txt".into(),
            size: 1,
            is_dir: false,
            count: 1,
            live: false,
            group_id: String::new(),
            quote: None,
            files: Vec::new(),
            caps: Vec::new(),
            dest: None,
            conflict: UploadConflict::default(),
            resolved: HashMap::new(),
            skipped_files: 0,
            skipped_bytes: 0,
            root: None,
            callback: Some(("127.0.0.1".into(), port)),
            responder: None,
            accepted: false,
        };
        assert_eq!(
            state.push.insert_invite(invite),
            push_job::InsertInviteResult::Inserted
        );

        accept_invite(state.clone(), "inv-twice", None, None).expect("第一次放行");
        accept_invite(state.clone(), "inv-twice", None, None).expect("第二次必须幂等成功");
        assert!(
            state.push.inbound.lock().get("inv-twice").is_some_and(|i| i.accepted),
            "受理后 accepted 必须置位"
        );
        assert!(
            state.push.take_pending_invite("inv-twice").is_none(),
            "已接受的邀请不能被超时逻辑取走"
        );

        holder.abort();
        state.push.take_invite("inv-twice");
        let _ = std::fs::remove_dir_all(dir);
    }

    // ── 对账：回执丢了怎么办（`PushAsk` / `PushState`）────────────────────────

    /// 一台临时状态：对账的落账要真的批次与真的 store。
    fn reconcile_state() -> Arc<AppState> {
        let dir = crate::test_support::TestDir::new("push_reconcile");
        let state = AppState::new(crate::config::Config::default(), dir.join("config.toml"));
        state.hold_test_dir(dir);
        Arc::new(state)
    }

    fn batch_with(targets: Vec<push_job::BatchTarget>) -> push_job::PushBatch {
        push_job::PushBatch {
            id: "b1".into(),
            name: "a.txt".into(),
            count: 1,
            skipped: 0,
            live: false,
            per_target_total: 10,
            dest: None,
            roots: Vec::new(),
            root_names: Vec::new(),
            group_id: String::new(),
            quote: None,
            targets,
            last_emit: Instant::now(),
        }
    }

    fn target_of(peer: &str, invite: &str, state: push_job::TargetState) -> push_job::BatchTarget {
        push_job::BatchTarget {
            peer_id: peer.into(),
            peer_name: peer.into(),
            invite_id: invite.into(),
            transport: crate::config::PeerTransport::OrbDrop,
            paired: true,
            state,
            received: 0,
            error: None,
        }
    }

    /// 一整个来回：发送方问 → 接收方按**自己的记录**答 → 发送方落账 —— 这就是"回执丢了"的补漏。
    /// 两端在这一条里是同一个进程里的两个 `AppState`（生产里是两个进程，协议一样）。
    #[tokio::test]
    async fn reconcile_round_trip_lands_the_receivers_answer() {
        // 发送方：一条还没落终态的邀请（回执丢了，界面还停在「等待」）
        let sender = reconcile_state();
        sender.push.insert_batch(batch_with(vec![target_of(
            "p1",
            "i1",
            push_job::TargetState::Invited,
        )]));
        let ids = sender.push.waiting_invites_of("p1");
        assert_eq!(ids, vec!["i1".to_string()], "要问的就是它");

        // 接收方：这条邀请它早就处理完了（结局记录在案）
        let receiver = reconcile_state();
        receiver.push.record_outcome("i1", "p1", "done", 1024, None);

        // 接收方答（对端 id 逐条校验）
        let answer = answer_ask(&receiver, "p1", "ask-1", &ids);
        let WsEvent::PushState { states, ask_id } = answer else {
            panic!("对账的答案是 PushState");
        };
        assert_eq!(ask_id, "ask-1");
        assert_eq!(states.len(), 1);
        assert_eq!(states[0].state, "done");
        assert_eq!(states[0].received, 1024);

        // 发送方落账：那条「等待」变成「已成功」，会话气泡跟着改口（`push://batch` 全量快照）
        apply_push_states(&sender, "p1", "ask-1", &states);
        let target = sender.push.target_of_invite("i1").unwrap();
        assert_eq!(target.state, push_job::TargetState::Done);
        assert!(
            sender.push.batch_snapshot("b1").is_some(),
            "卡片还在（宽限期）"
        );
    }

    /// 本机判的"失败"（超时/送不出去）是**推测**，对账拿到 `done` 就该改口 ——
    /// 对面收完了、本机写着失败，那是假账。
    #[tokio::test]
    async fn reconcile_corrects_a_speculative_failure() {
        let state = reconcile_state();
        state.push.insert_batch(batch_with(vec![target_of(
            "p1",
            "i1",
            push_job::TargetState::Invited,
        )]));
        // 本机先把这一台**推测**成失败（邀请送不出去 / 对账答 `unknown` 都落这一档）
        push_job::batch_set(
            &state,
            "i1",
            push_job::TargetState::Failed,
            None,
            Some("对方未响应".into()),
            true,
        );
        assert_eq!(
            state.push.target_of_invite("i1").unwrap().state,
            push_job::TargetState::Failed
        );

        // 对端其实收完了：对账答案（正常情况下这条是回执，丢了才需要问）
        apply_push_states(
            &state,
            "p1",
            "ask-1",
            &[push_job::PushInviteStateWire {
                invite_id: "i1".into(),
                state: "done".into(),
                received: 10,
                reason: None,
            }],
        );

        let target = state.push.target_of_invite("i1").unwrap();
        assert_eq!(
            target.state,
            push_job::TargetState::Done,
            "推测的失败被对端的成功改写"
        );
        assert!(target.error.is_none(), "改口时要把上一次的原因抹掉");
    }

    /// 但"当事人明确表达的"不能被改写：对面拒绝过的那台，不会因为一条 `done` 就变成成功
    /// （终态只落一次的纪律，见 `push_job::late_success`）。
    #[tokio::test]
    async fn reconcile_never_overwrites_an_explicit_rejection() {
        let state = reconcile_state();
        state.push.insert_batch(batch_with(vec![target_of(
            "p1",
            "i1",
            push_job::TargetState::Invited,
        )]));
        push_job::batch_set(
            &state,
            "i1",
            push_job::TargetState::Rejected,
            None,
            Some("对方拒绝".into()),
            true,
        );

        apply_push_states(
            &state,
            "p1",
            "ask-1",
            &[push_job::PushInviteStateWire {
                invite_id: "i1".into(),
                state: "done".into(),
                received: 10,
                reason: None,
            }],
        );

        assert_eq!(
            state.push.target_of_invite("i1").unwrap().state,
            push_job::TargetState::Rejected
        );
    }

    /// 对端说"没见过这条邀请" = 那条邀请根本没送到：当场收手，不用一直等着。
    #[tokio::test]
    async fn reconcile_fails_an_invite_the_peer_never_saw() {
        let state = reconcile_state();
        state.push.insert_batch(batch_with(vec![target_of(
            "p1",
            "i1",
            push_job::TargetState::Invited,
        )]));
        apply_push_states(
            &state,
            "p1",
            "ask-1",
            &[push_job::PushInviteStateWire {
                invite_id: "i1".into(),
                state: "unknown".into(),
                received: 0,
                reason: None,
            }],
        );
        let target = state.push.target_of_invite("i1").unwrap();
        assert_eq!(target.state, push_job::TargetState::Failed);
        assert!(target.error.unwrap().contains("没送达"));
    }

    /// 答案里混进别的设备的邀请：不落账（对端的答案不能动到第三台那行）。
    #[tokio::test]
    async fn reconcile_ignores_invites_of_other_peers() {
        let state = reconcile_state();
        state.push.insert_batch(batch_with(vec![target_of(
            "p2",
            "i1",
            push_job::TargetState::Invited,
        )]));
        apply_push_states(
            &state,
            "p1",
            "ask-1",
            &[push_job::PushInviteStateWire {
                invite_id: "i1".into(),
                state: "done".into(),
                received: 10,
                reason: None,
            }],
        );
        assert_eq!(
            state.push.target_of_invite("i1").unwrap().state,
            push_job::TargetState::Invited,
            "不是这台设备的答案，一个字都不该动"
        );
    }

    /// 只问"还没落终态"的那几条，而且同一台设备有节流（每 5 秒一拍地叫不会刷屏）。
    #[tokio::test]
    async fn reconcile_asks_only_about_waiting_invites_and_is_throttled() {
        let state = reconcile_state();
        state.push.insert_batch(batch_with(vec![
            target_of("p1", "waiting", push_job::TargetState::Invited),
            target_of("p1", "done", push_job::TargetState::Done),
            target_of("p2", "other-peer", push_job::TargetState::Invited),
        ]));
        let (tx, mut rx) = mpsc::channel(crate::ws::EVENT_QUEUE_CAPACITY);
        state.ws.register("p1", tx);

        reconcile(&state, "p1");
        let event = rx.try_recv().expect("问出去了一条 PushAsk");
        match event {
            WsEvent::PushAsk { invite_ids, .. } => {
                assert_eq!(
                    invite_ids,
                    vec!["waiting".to_string()],
                    "只问还没落终态的那条"
                );
            }
            other => panic!("期望 PushAsk，得到 {}", other.type_name()),
        }
        // 节流：立刻再叫一次不该再问（回执丢了靠下一拍，20 秒后才又问）
        reconcile(&state, "p1");
        assert!(rx.try_recv().is_err(), "20 秒内不重复问");
    }

    /// 没有长连接就不问：对账的前提是"链路在"（问出去也得有人答）。
    #[tokio::test]
    async fn reconcile_does_nothing_without_a_link() {
        let state = reconcile_state();
        state.push.insert_batch(batch_with(vec![target_of(
            "p1",
            "i1",
            push_job::TargetState::Invited,
        )]));
        reconcile(&state, "p1"); // 没注册会话 → 早退，不发也不占闸门
        assert!(state.push.ask_due("p1"), "没问过就不该占掉闸门");
    }

    /// 回执的最后一道兜底：**"塞进 WS 队列"失败也要退回 HTTP**（以前只看"有没有会话"，
    /// 于是"会话还在但已经写不进去"这一档会静默丢回执）。这里用"注册过、但接收端已经丢掉"
    /// 的会话把这个分支逼出来。
    ///
    /// 对端地址是 `https://`（`net::peer_base`），所以监听端看到的是 TLS 握手的第一帧 ——
    /// 这已经足够证明"回执确实往那个地址发了一次"（要连出握手，先得拨号成功）。
    #[tokio::test]
    async fn report_falls_back_to_http_when_the_ws_queue_is_dead() {
        let state = reconcile_state();
        let (tx, rx) = mpsc::channel(crate::ws::EVENT_QUEUE_CAPACITY);
        state.ws.register("p1", tx);
        drop(rx); // 会话还在册，但队列已经没人接

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 5];
            let n = tokio::io::AsyncReadExt::read(&mut sock, &mut buf)
                .await
                .unwrap();
            buf[..n].to_vec()
        });

        push_job::report_to_sender(
            &state,
            "p1",
            &Some(("127.0.0.1".into(), port)),
            WsEvent::PushDone {
                invite_id: "i1".into(),
                status: "completed".into(),
                reason: None,
            },
        );

        let head = tokio::time::timeout(Duration::from_secs(5), seen)
            .await
            .expect("5 秒内该向回调地址发出回执")
            .unwrap();
        assert_eq!(
            head.first(),
            Some(&0x16),
            "TLS 握手：确实拨到了那个地址，head={head:?}"
        );

        // 有活儿干的会话不该走这条路：回执进的是 WS 队列。
        let (tx2, mut rx2) = mpsc::channel(crate::ws::EVENT_QUEUE_CAPACITY);
        state.ws.register("p2", tx2);
        push_job::report_to_sender(
            &state,
            "p2",
            &Some(("127.0.0.1".into(), 1)), // 故意指向一个没人听的端口：走了 HTTP 就会连不上
            WsEvent::PushDone {
                invite_id: "i2".into(),
                status: "completed".into(),
                reason: None,
            },
        );
        assert!(
            matches!(rx2.try_recv(), Ok(WsEvent::PushDone { .. })),
            "有会话就走 WS"
        );
    }

    /// P1-N01：离线续传/队列重投前的群归属清洗（身份确认 + 群名册校验），失败时
    /// `groupId` 与群引用一并清空；普通 1:1 邀请的合法引用保留。
    #[test]
    fn trusted_group_scope_checks_identity_membership_and_quote() {
        let state = reconcile_state();
        let own_id = state.config.lock().device_id.clone();
        let member = |id: &str| crate::group::Member {
            id: id.to_string(),
            name: id.to_string(),
            pubkey: String::new(),
        };
        let gid = state.groups.create(
            member(&own_id),
            vec![member("peer-member")],
            "离线群",
        );
        let quote = || {
            Some(crate::chat::ChatQuote {
                id: "g-msg".into(),
                text: "群消息".into(),
                from_me: false,
                from_name: "PC-A".into(),
            })
        };
        let (group, quote_out) =
            trusted_group_scope(&state, &gid, "peer-member", true, quote());
        assert_eq!(group, gid, "身份已确认 + 合法成员保留 groupId");
        assert_eq!(quote_out, quote(), "合法群邀请保留引用");

        let (group, quote_out) =
            trusted_group_scope(&state, &gid, "peer-member", false, quote());
        assert!(group.is_empty(), "未确认身份不能保留 groupId");
        assert!(quote_out.is_none(), "降级时清空群引用");

        let (group, quote_out) =
            trusted_group_scope(&state, &gid, "peer-stranger", true, quote());
        assert!(group.is_empty(), "非成员清空 groupId");
        assert!(quote_out.is_none(), "非成员降级清空群引用");

        let (group, quote_out) =
            trusted_group_scope(&state, "missing-group", "peer-member", true, quote());
        assert!(group.is_empty(), "群不存在清空 groupId");
        assert!(quote_out.is_none(), "群不存在清空群引用");

        // 普通 1:1 邀请（groupId 空）的合法引用保留。
        let (group, quote_out) = trusted_group_scope(&state, "", "peer-any", false, quote());
        assert!(group.is_empty());
        assert_eq!(quote_out, quote(), "1:1 文件引用不能被误清");

        state.groups.leave(&gid, &own_id);
        let (group, quote_out) =
            trusted_group_scope(&state, &gid, "peer-member", true, quote());
        assert!(group.is_empty(), "本机已退群清空 groupId");
        assert!(quote_out.is_none(), "本机已退群清空群引用");
    }

    /// P1-N01：离线队列重投时目标成员关系失效（目标已不在群里）→ 仅投递普通文件会话，
    /// `groupId` 与群引用都清空。
    #[tokio::test]
    async fn queued_push_redelivery_drops_group_and_quote_when_membership_invalid() {
        use crate::config::PeerDevice;

        let state = reconcile_state();
        let own_id = state.config.lock().device_id.clone();
        let member = |id: &str| crate::group::Member {
            id: id.to_string(),
            name: id.to_string(),
            pubkey: String::new(),
        };
        let gid = state.groups.create(
            member(&own_id),
            vec![member("peer-member")],
            "离线群",
        );
        state.upsert_peer(&PeerDevice {
            id: "peer-gone".into(),
            name: "PC-GONE".into(),
            ip: "127.0.0.1".into(),
            port: 40000,
            online: true,
            paired: true,
            ..Default::default()
        });
        let dir = crate::test_support::TestDir::new("queued_group_redeliver");
        let file = dir.join("a.txt");
        std::fs::write(&file, b"hello").unwrap();
        let items = vec![(file.clone(), Some("a.txt".to_string()))];
        let source = manifest_for_named_paths(&items).await.unwrap();
        let job = push_job::PushJob::new(
            "inv-off".into(),
            "batch-off".into(),
            "peer-gone".into(),
            "PC-GONE".into(),
            source.name.clone(),
            source.is_dir,
            source.sources.clone(),
            true,
            None,
            source.files.clone(),
            items.clone(),
            123,
            true,
            false,
            false,
            gid.clone(),
            Some(crate::chat::ChatQuote {
                id: "g-msg".into(),
                text: "群消息".into(),
                from_me: false,
                from_name: "PC-GONE".into(),
            }),
        );
        state.push.insert_job(job);
        state.push.insert_batch(push_job::PushBatch {
            id: "batch-off".into(),
            name: source.name.clone(),
            count: source.count,
            skipped: source.skipped,
            live: false,
            per_target_total: source.total,
            dest: None,
            roots: vec![file.to_string_lossy().to_string()],
            root_names: vec!["a.txt".into()],
            group_id: gid.clone(),
            quote: None,
            targets: vec![push_job::BatchTarget {
                peer_id: "peer-gone".into(),
                peer_name: "PC-GONE".into(),
                invite_id: "inv-off".into(),
                transport: crate::config::PeerTransport::OrbDrop,
                paired: true,
                state: push_job::TargetState::Queued,
                received: 0,
                error: None,
            }],
            last_emit: Instant::now(),
        });
        let (tx, mut rx) = mpsc::channel(crate::ws::EVENT_QUEUE_CAPACITY);
        state.ws.register("peer-gone", tx);
        flush_peer_queued_once(&state, "peer-gone").await;
        let event = tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .expect("应投递重发邀请")
            .expect("通道仍在");
        match event {
            WsEvent::PushInvite {
                group_id,
                quote,
                name,
                ..
            } => {
                assert_eq!(name, "a.txt", "仍按普通文件会话投递给原设备");
                assert!(group_id.is_empty(), "成员关系失效后必须清空 groupId");
                assert!(quote.is_none(), "成员关系失效后必须清空群引用");
            }
            other => panic!("期望 PushInvite，得到 {}", other.type_name()),
        }
        state.ws.unregister("peer-gone", 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// P0-N01-B：static_only 内容确认只接受明确 not_image；图片候选/封装/空文件拒绝。
    #[test]
    fn static_only_validation_accepts_plain_files_and_rejects_image_candidates() {
        let dir = temp_dir("static_only_validate");
        let doc = dir.join("doc.pdf");
        std::fs::write(&doc, b"%PDF-1.7\nplain document").unwrap();
        let jpeg = dir.join("img.jpg");
        std::fs::write(&jpeg, [0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x00]).unwrap();
        let envelope = dir.join("env.bin");
        std::fs::write(
            &envelope,
            crate::envelope::encode("jpg", &[0xFF, 0xD8, 0xFF, 0xD9]),
        )
        .unwrap();
        let empty = dir.join("empty.bin");
        std::fs::write(&empty, b"").unwrap();

        let sources = |p: &std::path::Path| {
            HashMap::from([("f".to_string(), p.to_path_buf())])
        };
        assert!(validate_static_only_sources(&sources(&doc)).is_ok());
        for (label, path) in [
            ("jpeg", &jpeg),
            ("envelope", &envelope),
            ("empty", &empty),
        ] {
            let err = validate_static_only_sources(&sources(path)).unwrap_err();
            assert!(
                err.contains("静态独占") || err.contains("无法确认"),
                "{label}: {err}"
            );
        }
    }

    /// P0-N01-B：static_only 入队后源被替换成图片候选/无法确认（含重启恢复）→ 重投前
    /// 重新按内容校验失败、取消批次且不发出任何邀请；标志随 PushJob/OutJob 持久化。
    #[tokio::test]
    async fn static_only_queued_push_revalidates_content_after_restore() {
        for (tag, replacement) in [
            ("jpeg", vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00]),
            ("empty", Vec::new()),
        ] {
            let state = reconcile_state();
            let peer_id = format!("peer-static-{tag}");
            state.upsert_peer(&crate::config::PeerDevice {
                id: peer_id.clone(),
                name: "PC-S".into(),
                ip: String::new(),
                port: 0,
                online: false,
                paired: false,
                ..Default::default()
            });
            let dir = temp_dir(&format!("static_only_queue_{tag}"));
            let file = dir.join("doc.txt");
            std::fs::write(&file, b"plain document").unwrap();

            // 初始把图片候选交给 static_only：直接拒绝，不建批/不建任务。
            if tag == "jpeg" {
                let jpeg_file = dir.join("bad.jpg");
                std::fs::write(&jpeg_file, &replacement).unwrap();
                let err = push_paths(
                    state.clone(),
                    vec![jpeg_file.to_string_lossy().into_owned()],
                    vec![peer_id.clone()],
                    None,
                    None,
                    false,
                    true,
                )
                .await
                .unwrap_err();
                assert!(err.contains("图片"), "{err}");
                assert!(
                    state.push.batches.lock().is_empty(),
                    "static_only 拒绝时不能建批"
                );
            }

            let view = push_paths(
                state.clone(),
                vec![file.to_string_lossy().into_owned()],
                vec![peer_id.clone()],
                None,
                None,
                false,
                true,
            )
            .await
            .expect("非图片文件在 static_only 下应入队");
            assert_eq!(view.targets[0].state, "queued");
            let batch_id = view.batch_id.clone();
            let invite_id = view.targets[0].invite_id.clone();

            // 标志随 OutJob 落盘。
            let (jobs, _) = state.push.out.snapshot();
            assert!(
                jobs.iter().any(|j| j.id == invite_id && j.static_only),
                "OutJob 必须持久化 static_only"
            );

            // 模拟重启：清掉内存后从 push_out 恢复，static_only 不丢。
            crate::transfer::watch::unwatch(&state, &batch_id);
            state.push.batches.lock().clear();
            state.push.jobs.lock().clear();
            assert!(push_job::restore_outbound(&state) >= 1);
            assert!(
                state.push.job(&invite_id).is_some_and(|j| j.static_only),
                "重启恢复后 static_only 不能丢"
            );
            // 恢复会按 roots 重新挂源监视；本用例隔离出"重投前内容校验"这道闸门。
            crate::transfer::watch::unwatch(&state, &batch_id);

            // 源在等待/重启期间被替换成 JPEG 候选或空文件（无法确认）。
            std::fs::write(&file, &replacement).unwrap();
            let (tx, mut rx) = mpsc::channel(crate::ws::EVENT_QUEUE_CAPACITY);
            let gen = state.ws.register(&peer_id, tx);
            flush_peer_queued_once(&state, &peer_id).await;
            assert!(
                rx.try_recv().is_err(),
                "{tag} 替换后不能发出邀请"
            );
            let target = state
                .push
                .target_of_invite(&invite_id)
                .expect("批次仍在（已取消）");
            assert_eq!(target.state, push_job::TargetState::Cancelled);
            assert!(target
                .error
                .as_deref()
                .is_some_and(|e| e.contains("源文件已变化")));
            assert!(state.push.job(&invite_id).is_none(), "任务已清掉");
            assert!(
                !state.push.out.snapshot().0.iter().any(|j| j.id == invite_id),
                "落盘任务也已清掉"
            );
            state.ws.unregister(&peer_id, gen);
        }
    }

    /// P0-N01-B：实际打开读取前（分帧流发送）在同一个文件句柄上重新确认内容；
    /// 源已变成图片候选时只回 ERR、不发任何 BLOCK 字节。
    #[tokio::test]
    async fn static_only_stream_serve_rechecks_opened_file_before_sending() {
        let state = reconcile_state();
        let dir = temp_dir("static_only_serve");
        let file = dir.join("doc.txt");
        std::fs::write(&file, [0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x01]).unwrap();
        let sources = HashMap::from([("doc.txt".to_string(), file.clone())]);
        let job = PushJob::new(
            "inv-serve".into(),
            "batch-serve".into(),
            "peer-serve".into(),
            "PC-S".into(),
            "doc.txt".into(),
            false,
            sources,
            false,
            None,
            Vec::new(),
            Vec::new(),
            0,
            false,
            false,
            true,
            String::new(),
            None,
        );
        state.push.insert_job(job);
        let req = crate::transfer::stream::StreamRequest {
            id: "inv-serve".into(),
            block_size: 1024,
            tasks: vec![crate::transfer::stream::StreamTask {
                path: "doc.txt".into(),
                index: 0,
            }],
        };
        let (tx, mut rx) = mpsc::channel(16);
        stream_send::serve(&state, &req, &tx).await;
        drop(tx);
        let mut wire = Vec::new();
        while let Some(frame) = rx.recv().await {
            wire.extend_from_slice(&frame);
        }
        let mut reader = crate::transfer::stream::RecordReader::new(&wire[..]);
        let mut saw_err = false;
        let mut saw_block = false;
        loop {
            match reader.next().await.unwrap() {
                crate::transfer::stream::Record::Err { path, message } => {
                    assert_eq!(path, "doc.txt");
                    assert!(
                        message.contains("图片") || message.contains("静态独占"),
                        "{message}"
                    );
                    saw_err = true;
                }
                crate::transfer::stream::Record::BlockHeader { .. }
                | crate::transfer::stream::Record::File { .. } => saw_block = true,
                crate::transfer::stream::Record::End => break,
                _ => {}
            }
        }
        assert!(saw_err, "应回 ERR 说明拒绝原因");
        assert!(!saw_block, "绝不能发送 FILE/BLOCK 字节");
    }

    async fn capture_invite(
        state: &Arc<AppState>,
        peer_id: &str,
        paired: bool,
        group_id: &str,
        quote: Option<crate::chat::ChatQuote>,
        path: &std::path::Path,
    ) -> WsEvent {
        state.upsert_peer(&crate::config::PeerDevice {
            id: peer_id.into(),
            name: peer_id.into(),
            ip: "127.0.0.1".into(),
            port: 40_000,
            online: true,
            paired,
            ..Default::default()
        });
        let (tx, mut rx) = mpsc::channel(crate::ws::EVENT_QUEUE_CAPACITY);
        let gen = state.ws.register(peer_id, tx);
        push_paths_ext(
            state.clone(),
            vec![path.to_string_lossy().into_owned()],
            vec![peer_id.to_string()],
            None,
            Some(1),
            false,
            false,
            group_id.to_string(),
            quote,
        )
        .await
        .expect("推送应建批并发出邀请");
        let event = tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .expect("应投递邀请")
            .expect("通道仍在");
        state.ws.unregister(peer_id, gen);
        event
    }

    /// P1-N01：发送端首次投递在序列化/发送前按当前配对状态清洗群上下文。
    /// 未配对但仍在群名册 → 清空 group_id/群引用（出站 JSON 也不带）；已配对成员保留；
    /// 失效成员（不在名册）清空。
    #[tokio::test]
    async fn outbound_invite_sanitizes_group_scope_at_send_time() {
        let state = reconcile_state();
        let own_id = state.config.lock().device_id.clone();
        let member = |id: &str| crate::group::Member {
            id: id.to_string(),
            name: id.to_string(),
            pubkey: String::new(),
        };
        let unpaired_member = format!("peer-u-{}", uuid::Uuid::new_v4());
        let paired_member = format!("peer-p-{}", uuid::Uuid::new_v4());
        let stranger = format!("peer-s-{}", uuid::Uuid::new_v4());
        let gid = state.groups.create(
            member(&own_id),
            vec![member(&unpaired_member), member(&paired_member)],
            "发送端群",
        );
        let quote = || {
            Some(crate::chat::ChatQuote {
                id: "g-msg".into(),
                text: "群消息".into(),
                from_me: false,
                from_name: "PC".into(),
            })
        };
        let dir = temp_dir("outbound_group_scope");
        let file = dir.join("a.txt");
        std::fs::write(&file, b"hello").unwrap();

        // 未配对但仍在群名册：清空且出站 JSON 不带这两个字段。
        let event =
            capture_invite(&state, &unpaired_member, false, &gid, quote(), &file).await;
        match &event {
            WsEvent::PushInvite {
                group_id, quote, ..
            } => {
                assert!(group_id.is_empty(), "未配对成员必须清空 groupId");
                assert!(quote.is_none(), "未配对成员必须清空群引用");
            }
            other => panic!("期望 PushInvite，得到 {}", other.type_name()),
        }
        let json = serde_json::to_value(&event).unwrap();
        assert!(
            json.get("group_id").is_none(),
            "出站 JSON 不应含 group_id: {json}"
        );
        assert!(
            json.get("quote").is_none(),
            "出站 JSON 不应含 quote: {json}"
        );

        // 已配对成员：保留 groupId 与群引用。
        let event = capture_invite(&state, &paired_member, true, &gid, quote(), &file).await;
        match &event {
            WsEvent::PushInvite {
                group_id, quote, ..
            } => {
                assert_eq!(group_id, &gid);
                assert_eq!(quote.as_ref().map(|q| q.id.as_str()), Some("g-msg"));
            }
            other => panic!("期望 PushInvite，得到 {}", other.type_name()),
        }

        // 已配对但已不在群名册：清空。
        let event = capture_invite(&state, &stranger, true, &gid, quote(), &file).await;
        match &event {
            WsEvent::PushInvite {
                group_id, quote, ..
            } => {
                assert!(group_id.is_empty(), "非成员清空 groupId");
                assert!(quote.is_none(), "非成员清空群引用");
            }
            other => panic!("期望 PushInvite，得到 {}", other.type_name()),
        }
    }

    /// P1-N01：离线队列重投对"仍在群名册但未配对"的目标也必须清空 group_id 与群引用。
    #[tokio::test]
    async fn queued_push_redelivery_drops_group_and_quote_for_unpaired_member() {
        use crate::config::PeerDevice;

        let state = reconcile_state();
        let own_id = state.config.lock().device_id.clone();
        let member = |id: &str| crate::group::Member {
            id: id.to_string(),
            name: id.to_string(),
            pubkey: String::new(),
        };
        let peer_id = format!("peer-qu-{}", uuid::Uuid::new_v4());
        let gid = state
            .groups
            .create(member(&own_id), vec![member(&peer_id)], "离线群");
        state.upsert_peer(&PeerDevice {
            id: peer_id.clone(),
            name: "PC-QU".into(),
            ip: "127.0.0.1".into(),
            port: 40_000,
            online: true,
            paired: false,
            ..Default::default()
        });
        let dir = temp_dir("queued_unpaired_group");
        let file = dir.join("a.txt");
        std::fs::write(&file, b"hello").unwrap();
        let items = vec![(file.clone(), Some("a.txt".to_string()))];
        let source = manifest_for_named_paths(&items).await.unwrap();
        let job = push_job::PushJob::new(
            "inv-qu".into(),
            "batch-qu".into(),
            peer_id.clone(),
            "PC-QU".into(),
            source.name.clone(),
            source.is_dir,
            source.sources.clone(),
            false,
            None,
            source.files.clone(),
            items.clone(),
            123,
            true,
            false,
            false,
            gid.clone(),
            Some(crate::chat::ChatQuote {
                id: "g-msg".into(),
                text: "群消息".into(),
                from_me: false,
                from_name: "PC-QU".into(),
            }),
        );
        state.push.insert_job(job);
        state.push.insert_batch(push_job::PushBatch {
            id: "batch-qu".into(),
            name: source.name.clone(),
            count: source.count,
            skipped: source.skipped,
            live: false,
            per_target_total: source.total,
            dest: None,
            roots: vec![file.to_string_lossy().to_string()],
            root_names: vec!["a.txt".into()],
            group_id: gid.clone(),
            quote: None,
            targets: vec![push_job::BatchTarget {
                peer_id: peer_id.clone(),
                peer_name: "PC-QU".into(),
                invite_id: "inv-qu".into(),
                transport: crate::config::PeerTransport::OrbDrop,
                paired: false,
                state: push_job::TargetState::Queued,
                received: 0,
                error: None,
            }],
            last_emit: Instant::now(),
        });
        let (tx, mut rx) = mpsc::channel(crate::ws::EVENT_QUEUE_CAPACITY);
        let gen = state.ws.register(&peer_id, tx);
        flush_peer_queued_once(&state, &peer_id).await;
        let event = tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .expect("应投递重发邀请")
            .expect("通道仍在");
        match event {
            WsEvent::PushInvite {
                group_id,
                quote,
                name,
                ..
            } => {
                assert_eq!(name, "a.txt");
                assert!(group_id.is_empty(), "未配对成员重投必须清空 groupId");
                assert!(quote.is_none(), "未配对成员重投必须清空群引用");
            }
            other => panic!("期望 PushInvite，得到 {}", other.type_name()),
        }
        state.ws.unregister(&peer_id, gen);
    }
}
