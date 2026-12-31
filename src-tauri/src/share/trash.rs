//! 共享项回收站 + 快照（**只保存在共享项设备本机**）。
//!
//! 设计边界：
//! - 目录固定在 `<data_dir>/share-trash/`：`index.json` + `entries/<entryId>/{file|tree}`；
//!   不上传、不同步、没有 HTTP/WebDAV/WS 路由，只有本机命令能读/恢复。
//! - 快照只针对共享项里的**旧内容**：WebDAV `PUT` 覆盖、`DELETE`、`MOVE/COPY` 覆盖目标、
//!   `/push/upload` 覆盖同名文件、共享树删除（本机 `delete_share_entry` 与对端
//!   `DELETE /entry`）。本机资源管理器里直接改删共享目录、新建文件、移除共享项都不快照。
//! - 一条 = 一个被覆盖/删除的文件，或一整棵被删除/覆盖的目录树；目录内部文件字节计入总容量。
//! - 超容量/超条数按最旧优先淘汰；过期清理在启动、新增快照、打开回收站时惰性执行。
//! - 单条大于总容量：跳过快照并放行原操作（记日志）；容量问题不阻断删除/覆盖。
//! - 意外的 I/O 错误（复制失败、磁盘满、权限错误等）：**阻断本次删除/覆盖**并返回明确错误。
//! - 同一共享项 + 同一相对路径连续 `overwrite` 10 分钟内只保留最早的旧版本；`delete` 每次留底。
//! - 不跟随符号链接/junction 越出共享根：链接本身不快照、目录树里的链接跳过。

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};
use tracing::{debug, info, warn};

use crate::config::Config;
use crate::state::AppState;

/// 连续覆盖合并窗口：同一共享项 + 同一相对路径的连续 `overwrite` 在这段时间内只保留最早快照。
pub const OVERWRITE_COALESCE_MS: i64 = 10 * 60 * 1000;

/// 回收站目录名（数据目录下）。
pub const TRASH_DIR_NAME: &str = "share-trash";

/// 一条快照的元信息（落盘在 `index.json`）。
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrashEntry {
    pub id: String,
    pub share_id: String,
    pub share_name: String,
    /// 快照时共享项的本机路径（仅作记录；恢复用当前配置里的共享项路径）。
    pub share_root: String,
    /// 共享项内相对路径（`/` 分隔；单文件共享项根为空串）。
    pub rel_path: String,
    pub is_dir: bool,
    /// 文件字节数，或目录树内所有文件字节数之和。
    pub size: u64,
    /// 目录树内文件个数（文件条目为 0）。
    pub file_count: u64,
    /// `overwrite` / `delete`。
    pub op: String,
    /// `dav` / `upload` / `delete` / `local`。
    pub source: String,
    pub actor_id: String,
    pub actor_name: String,
    /// 快照时刻（epoch 毫秒）。
    pub created_at: i64,
    /// 原内容修改时间（epoch 毫秒，取不到时不填）。
    #[serde(default)]
    pub original_mtime: Option<i64>,
}

/// 列表里的一条（元信息 + 运行时状态，不入索引）。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrashItem {
    #[serde(flatten)]
    pub entry: TrashEntry,
    /// 对应的共享项是否仍在配置里（已移除 = false，只允许另存为）。
    pub share_exists: bool,
    /// 共享项当前根路径是否可用（已移除 / 盘未挂载 = false，只能另存为）。
    pub share_available: bool,
    /// 原位置当前是否已存在同名目标（恢复前提示 / 冲突判断）。
    pub target_exists: bool,
    /// 快照内容在本机的绝对路径（移动端「另存为」走 `save_file_to_phone` 用）。
    pub payload_path: String,
}

/// 当前回收站限额配置（来自 `AppSettings`）。
#[derive(Clone, Copy, Debug)]
pub struct TrashLimits {
    pub enabled: bool,
    pub max_bytes: u64,
    pub max_entries: u32,
    pub retention_days: u32,
}

impl TrashLimits {
    pub fn from_config(config: &Config) -> Self {
        Self {
            enabled: config.share_trash_enabled,
            max_bytes: crate::config::clamp_share_trash_max_mb(config.share_trash_max_mb) * 1024 * 1024,
            max_entries: crate::config::clamp_share_trash_max_entries(config.share_trash_max_entries),
            retention_days: crate::config::clamp_share_trash_retention_days(
                config.share_trash_retention_days,
            ),
        }
    }
}

/// 列出回收站时的筛选条件。
#[derive(Clone, Debug, Default)]
pub struct TrashFilter {
    pub share_id: Option<String>,
    pub rel_path: Option<String>,
}

/// `share_trash_list` 的返回。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrashList {
    pub entries: Vec<TrashItem>,
    pub total_bytes: u64,
    pub total_count: usize,
    pub share_bytes: Option<u64>,
    pub share_count: Option<usize>,
    pub max_bytes: u64,
    pub max_entries: u32,
    pub retention_days: u32,
    pub enabled: bool,
}

/// 单次快照的输入。
#[derive(Clone, Debug)]
pub struct SnapshotRequest {
    pub share_id: String,
    pub share_name: String,
    pub share_root: PathBuf,
    pub rel_path: String,
    /// 真正要快照的磁盘路径（可能是共享项里的目标，也可能是 MOVE/COPY 的临时备份位）。
    pub target: PathBuf,
    pub op: String,
    pub source: String,
    pub actor_id: String,
    pub actor_name: String,
    /// 是否允许优先直接把目标 `rename` 进回收站（同卷最快；跨卷/被占用自动回退复制）。
    pub allow_rename: bool,
}

/// 跳过快照的原因（都不阻断原操作）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkipReason {
    Disabled,
    Missing,
    Symlink,
    /// 单条大于总容量：淘汰到空也放不下。
    TooLarge,
    /// 10 分钟内已有同一路径的 `overwrite` 快照（保留最早旧版本）。
    Coalesced,
}

impl SkipReason {
    pub fn as_str(self) -> &'static str {
        match self {
            SkipReason::Disabled => "disabled",
            SkipReason::Missing => "missing",
            SkipReason::Symlink => "symlink",
            SkipReason::TooLarge => "too_large",
            SkipReason::Coalesced => "coalesced",
        }
    }
}

/// 快照结果：成功留底，或按规则跳过。I/O 错误用 `Err(String)` 表示（调用方必须阻断原操作）。
#[derive(Clone, Debug)]
pub enum SnapshotOutcome {
    Taken {
        entry_id: String,
        /// true = 旧目标已被直接 `rename` 进回收站（原位置已经没它了）。
        moved: bool,
    },
    Skipped(SkipReason),
}

/// 恢复结果：成功、或目标已存在需要确认。
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum RestoreOutcome {
    Restored { path: String },
    Conflict { path: String },
}

/// `share_trash_probe` 的返回：本机删除确认框据此提前提示「超过回收站上限」。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrashProbe {
    pub enabled: bool,
    pub exists: bool,
    pub is_dir: bool,
    pub size: u64,
    pub file_count: u64,
    pub max_bytes: u64,
    pub fits: bool,
    /// 这次删除是否真的会尝试留底（开关开、目标存在且不是链接、容量放得下）。
    pub will_snapshot: bool,
}

/// 恢复用的上下文（共享项当前在配置里的根路径 + 当前名称 + 本机归属 + 限额）。
#[derive(Clone, Debug)]
pub struct RestoreContext {
    pub share_root: PathBuf,
    pub share_name: String,
    pub actor_id: String,
    pub actor_name: String,
    pub limits: TrashLimits,
    pub now: i64,
}

#[derive(Default, Serialize, Deserialize)]
struct Disk {
    #[serde(default)]
    entries: Vec<TrashEntry>,
}

struct Inner {
    entries: Vec<TrashEntry>,
}

/// 共享项回收站存储。进程内一个，挂在 [`AppState::trash`]。
pub struct TrashStore {
    root: PathBuf,
    entries_dir: PathBuf,
    index_path: PathBuf,
    inner: Mutex<Inner>,
}

impl TrashStore {
    /// 使用数据目录下的 `share-trash/`。
    pub fn new() -> Self {
        Self::with_root(crate::config::data_dir().join(TRASH_DIR_NAME))
    }

    /// 指定回收站根目录（单测 / 实例数据目录用）。
    pub fn with_root(root: PathBuf) -> Self {
        let entries_dir = root.join("entries");
        let index_path = root.join("index.json");
        let mut entries = Vec::new();
        if let Ok(bytes) = std::fs::read(&index_path) {
            if let Ok(disk) = serde_json::from_slice::<Disk>(&bytes) {
                entries = disk.entries;
            }
        }
        let store = Self {
            root,
            entries_dir,
            index_path,
            inner: Mutex::new(Inner { entries }),
        };
        // 初始化（加载）阶段没有并发快照：清掉上次进程中断留下的 `.part` 暂存目录。
        {
            let _inner = store.inner.lock().unwrap();
            store.sweep_orphan_staging();
        }
        store
    }

    /// 清理 `entries/` 下崩溃遗留的 `<id>.part` 孤儿目录。
    ///
    /// 只能在初始化或持有 `inner` 锁的清理路径里调用：`snapshot_locked` 全程持锁，
    /// 不会误删正在写入的暂存目录。
    fn sweep_orphan_staging(&self) {
        let read_dir = match std::fs::read_dir(&self.entries_dir) {
            Ok(rd) => rd,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(e) => {
                warn!(dir = %self.entries_dir.display(), error = %e, "扫描回收站暂存目录失败");
                return;
            }
        };
        for entry in read_dir.flatten() {
            let name = entry.file_name();
            if !name.to_string_lossy().ends_with(".part") {
                continue;
            }
            let path = entry.path();
            match std::fs::symlink_metadata(&path) {
                Ok(meta) if meta.is_dir() => {
                    if let Err(e) = std::fs::remove_dir_all(&path) {
                        warn!(path = %path.display(), error = %e, "清理回收站孤儿暂存目录失败");
                    } else {
                        debug!(path = %path.display(), "已清理回收站孤儿暂存目录");
                    }
                }
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    warn!(path = %path.display(), error = %e, "读取回收站暂存目录信息失败");
                }
            }
        }
    }

    /// 某条快照内容在本机的绝对路径（`entries/<id>/file` 或 `entries/<id>/tree`）。
    pub fn payload_path(&self, entry: &TrashEntry) -> PathBuf {
        self.entries_dir
            .join(&entry.id)
            .join(if entry.is_dir { "tree" } else { "file" })
    }

    /// 数据目录根（移动端另存 zip 时放在数据目录下，满足 `save_file_to_phone` 的归属闸门）。
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn get(&self, id: &str) -> Option<TrashEntry> {
        let inner = self.inner.lock().unwrap();
        inner.entries.iter().find(|e| e.id == id).cloned()
    }

    fn save_index(&self, entries: &[TrashEntry]) -> Result<(), String> {
        std::fs::create_dir_all(&self.root)
            .map_err(|e| format!("创建回收站目录失败：{e}"))?;
        let disk = Disk {
            entries: entries.to_vec(),
        };
        let bytes = serde_json::to_vec(&disk).map_err(|e| format!("回收站索引序列化失败：{e}"))?;
        crate::config::write_atomic(&self.index_path, &bytes)
            .map_err(|e| format!("回收站索引写入失败：{e}"))
    }

    fn remove_entry_dir(&self, id: &str) {
        let dir = self.entries_dir.join(id);
        if dir.exists() {
            if let Err(e) = std::fs::remove_dir_all(&dir) {
                warn!(entry = %id, error = %e, "清理回收站条目目录失败");
            }
        }
        // 兼容未完成的暂存目录（进程在复制中途退出留下的孤儿）。
        let staging = self.entries_dir.join(format!("{id}.part"));
        if staging.exists() {
            let _ = std::fs::remove_dir_all(&staging);
        }
    }

    /// 启动 / 快照 / 打开回收站时的惰性过期清理。
    pub fn cleanup(&self, limits: &TrashLimits, now: i64) {
        let mut inner = self.inner.lock().unwrap();
        if let Err(e) = self.purge_and_clean(limits, now, &mut inner, None) {
            warn!(error = %e, "回收站过期清理失败");
        }
    }

    fn purge_locked(
        &self,
        limits: &TrashLimits,
        now: i64,
        inner: &mut Inner,
        protect: Option<&str>,
    ) -> Result<Vec<TrashEntry>, String> {
        if limits.retention_days == 0 {
            return Ok(Vec::new());
        }
        let max_age_ms = limits.retention_days as i64 * 24 * 60 * 60 * 1000;
        let expired: Vec<TrashEntry> = inner
            .entries
            .iter()
            .filter(|e| {
                protect.map_or(true, |id| e.id != id)
                    && now.saturating_sub(e.created_at) > max_age_ms
            })
            .cloned()
            .collect();
        if expired.is_empty() {
            return Ok(Vec::new());
        }
        let expired_ids: HashSet<&str> = expired.iter().map(|e| e.id.as_str()).collect();
        let kept: Vec<TrashEntry> = inner
            .entries
            .iter()
            .filter(|e| !expired_ids.contains(e.id.as_str()))
            .cloned()
            .collect();
        self.save_index(&kept)?;
        inner.entries = kept;
        Ok(expired)
    }

    /// 删除过期条目（返回后由调用方清理目录）。
    fn purge_and_clean(
        &self,
        limits: &TrashLimits,
        now: i64,
        inner: &mut Inner,
        protect: Option<&str>,
    ) -> Result<(), String> {
        self.sweep_orphan_staging();
        let expired = self.purge_locked(limits, now, inner, protect)?;
        for e in expired {
            debug!(id = %e.id, "回收站条目过期，清理");
            self.remove_entry_dir(&e.id);
        }
        Ok(())
    }

    /// 对 `req.target` 留一份快照。
    ///
    /// 时序：检查/计量 → 复制到 `entries/<id>.part`（同卷优先直接 rename 旧目标）→ 落盘
    /// rename 为正式条目 → 淘汰超限的旧条目 → 原子写 `index.json`。只有这一整步成功才
    /// 返回 `Taken`；任何 I/O 失败都返回 `Err`（调用方必须阻断原操作，并在可能时回滚 rename）。
    pub fn snapshot(
        &self,
        req: &SnapshotRequest,
        limits: &TrashLimits,
        now: i64,
    ) -> Result<SnapshotOutcome, String> {
        let mut inner = self.inner.lock().unwrap();
        self.snapshot_locked(req, limits, now, &mut inner, None)
    }

    fn snapshot_locked(
        &self,
        req: &SnapshotRequest,
        limits: &TrashLimits,
        now: i64,
        inner: &mut Inner,
        protect: Option<&str>,
    ) -> Result<SnapshotOutcome, String> {
        let rel_path = crate::server::normalized_share_path(&req.rel_path);
        if !crate::server::safe_relative_share_path(&rel_path) {
            return Err("路径不合法".to_string());
        }
        if !limits.enabled {
            return Ok(SnapshotOutcome::Skipped(SkipReason::Disabled));
        }
        if let Err(e) = self.purge_and_clean(limits, now, inner, protect) {
            // 过期清理失败同样属于回收站 I/O 异常：不假装已经保护过。
            return Err(e);
        }

        // 1. 检查目标本身（不跟随链接）。
        let meta = match std::fs::symlink_metadata(&req.target) {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(SnapshotOutcome::Skipped(SkipReason::Missing));
            }
            Err(e) => return Err(format!("读取待快照内容失败：{e}")),
        };
        if crate::unsendable::is_link(&meta.file_type()) {
            // 符号链接只删链接本身，不含文件内容：不留快照也不阻断。
            return Ok(SnapshotOutcome::Skipped(SkipReason::Symlink));
        }
        let is_dir = meta.is_dir();
        if !is_dir && !meta.is_file() {
            return Ok(SnapshotOutcome::Skipped(SkipReason::Symlink));
        }

        // 防路径逃逸：目标父目录必须仍在共享根内（单文件共享项的根是文件，跳过这条）。
        if let Ok(root_canon) = std::fs::canonicalize(&req.share_root) {
            if root_canon.is_dir() {
                if let Some(parent) = req.target.parent() {
                    if let Ok(parent_canon) = std::fs::canonicalize(parent) {
                        if !parent_canon.starts_with(&root_canon) {
                            return Err("路径越界，拒绝快照".to_string());
                        }
                    }
                }
            }
        }

        // 2. 连续 overwrite 合并：只有同一 share_id + rel_path 的**最后一条**记录是
        //    10 分钟内的 overwrite 才跳过本次（保留最早的旧版本）；中间/之后出现过
        //    delete 等其它操作时，必须重新快照。
        if req.op == "overwrite" {
            if let Some(e) = inner
                .entries
                .iter()
                .rev()
                .find(|e| e.share_id == req.share_id && e.rel_path == rel_path)
            {
                if e.op == "overwrite"
                    && now >= e.created_at
                    && now.saturating_sub(e.created_at) <= OVERWRITE_COALESCE_MS
                {
                    debug!(share = %req.share_id, path = %rel_path, "回收站覆盖合并：跳过本次新快照");
                    return Ok(SnapshotOutcome::Skipped(SkipReason::Coalesced));
                }
            }
        }

        // 3. 计量（不跟随链接）。
        let (size, file_count) = measure_target(&req.target, is_dir)
            .map_err(|e| format!("统计待快照内容失败：{e}"))?;
        if size > limits.max_bytes {
            warn!(
                share = %req.share_id,
                path = %rel_path,
                size,
                max = limits.max_bytes,
                "待快照内容超过回收站总容量，跳过快照并放行原操作"
            );
            return Ok(SnapshotOutcome::Skipped(SkipReason::TooLarge));
        }
        let original_mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64);

        // 4. 复制/移动旧内容到 entries/<id>.part。
        std::fs::create_dir_all(&self.entries_dir)
            .map_err(|e| format!("创建回收站目录失败：{e}"))?;
        let id = uuid::Uuid::new_v4().to_string();
        let staging_dir = self.entries_dir.join(format!("{id}.part"));
        std::fs::create_dir(&staging_dir)
            .map_err(|e| format!("创建回收站暂存目录失败：{e}"))?;
        let payload_in_staging = staging_dir.join(if is_dir { "tree" } else { "file" });
        let mut moved = false;
        let staged: Result<(), String> = if req.allow_rename {
            match std::fs::rename(&req.target, &payload_in_staging) {
                Ok(()) => {
                    moved = true;
                    Ok(())
                }
                Err(_) => copy_payload(&req.target, &payload_in_staging, is_dir),
            }
        } else {
            copy_payload(&req.target, &payload_in_staging, is_dir)
        };
        if let Err(err) = staged {
            let _ = std::fs::remove_dir_all(&staging_dir);
            return Err(err);
        }

        // 5. 落盘 rename 为正式条目（目录 rename 在 Windows 上偶发被占用拒绝时，
        //    回退为在正式目录里重新落一份内容，再清理暂存目录）。
        let final_dir = self.entries_dir.join(&id);
        let payload_name = if is_dir { "tree" } else { "file" };
        let mut finalize_err: Option<String> = None;
        if let Err(e) = std::fs::rename(&staging_dir, &final_dir) {
            let fallback: Result<(), String> = (|| {
                std::fs::create_dir(&final_dir).map_err(|e| e.to_string())?;
                let final_payload = final_dir.join(payload_name);
                if let Err(copy_err) = copy_payload(&payload_in_staging, &final_payload, is_dir) {
                    let _ = if is_dir {
                        std::fs::remove_dir_all(&final_dir)
                    } else {
                        std::fs::remove_file(&final_dir)
                    };
                    return Err(copy_err);
                }
                let _ = std::fs::remove_dir_all(&staging_dir);
                Ok(())
            })();
            if let Err(fe) = fallback {
                finalize_err = Some(format!("回收站条目落盘失败：{e}（回退也失败：{fe}）"));
            }
        }
        if let Some(err) = finalize_err {
            // 先尽量把（被 rename 走的）旧内容放回原位，再清暂存目录。
            if moved {
                let payload_now = final_dir.join(payload_name);
                if payload_now.exists() {
                    let _ = std::fs::rename(&payload_now, &req.target);
                } else {
                    let _ = std::fs::rename(&payload_in_staging, &req.target);
                }
            }
            let _ = std::fs::remove_dir_all(&staging_dir);
            let _ = std::fs::remove_dir_all(&final_dir);
            return Err(err);
        }

        let entry = TrashEntry {
            id: id.clone(),
            share_id: req.share_id.clone(),
            share_name: req.share_name.clone(),
            share_root: req.share_root.to_string_lossy().to_string(),
            rel_path,
            is_dir,
            size,
            file_count,
            op: req.op.clone(),
            source: req.source.clone(),
            actor_id: req.actor_id.clone(),
            actor_name: req.actor_name.clone(),
            created_at: now,
            original_mtime,
        };

        // 6. 淘汰超容量/超条数的旧条目（最旧优先；新条目的目录先不删）。
        let mut next = inner.entries.clone();
        next.push(entry.clone());
        let evicted = plan_evictions(&mut next, limits, protect);
        if let Err(e) = self.save_index(&next) {
            // 索引没写成：撤销这次快照（能放回原位就放回）。
            let final_payload = final_dir.join(if is_dir { "tree" } else { "file" });
            if moved {
                let _ = std::fs::rename(&final_payload, &req.target);
            }
            let _ = std::fs::remove_dir_all(&final_dir);
            return Err(e);
        }
        // 索引已更新：删掉被淘汰的旧条目目录。
        for old in evicted {
            self.remove_entry_dir(&old.id);
        }
        inner.entries = next;
        info!(
            share = %entry.share_id,
            path = %entry.rel_path,
            op = %entry.op,
            size = entry.size,
            moved,
            "共享项快照已保存到回收站"
        );
        Ok(SnapshotOutcome::Taken {
            entry_id: id,
            moved,
        })
    }

    /// 一次快照的补偿回滚：把被直接 rename 走的旧内容放回 `target` 并从索引移除该条目。
    pub fn rollback(&self, entry_id: &str, target: &Path) {
        let mut inner = self.inner.lock().unwrap();
        let Some(entry) = inner.entries.iter().find(|e| e.id == entry_id).cloned() else {
            return;
        };
        let payload = self.payload_path(&entry);
        if let Some(parent) = target.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if std::fs::rename(&payload, target).is_err() {
            warn!(entry = %entry_id, "回收站快照回滚失败：旧内容仍留在回收站");
            return;
        }
        let next: Vec<TrashEntry> = inner
            .entries
            .iter()
            .filter(|e| e.id != entry_id)
            .cloned()
            .collect();
        if let Err(e) = self.save_index(&next) {
            warn!(entry = %entry_id, error = %e, "回收站回滚后索引写入失败");
        }
        inner.entries = next;
        self.remove_entry_dir(entry_id);
    }

    /// 列出快照（按时间倒序），顺带做过期清理。
    pub fn list(
        &self,
        filter: &TrashFilter,
        limits: &TrashLimits,
        now: i64,
    ) -> (Vec<TrashEntry>, u64, usize) {
        let mut inner = self.inner.lock().unwrap();
        if let Err(e) = self.purge_and_clean(limits, now, &mut inner, None) {
            warn!(error = %e, "回收站过期清理失败");
        }
        let rel_filter = filter
            .rel_path
            .as_deref()
            .map(crate::server::normalized_share_path);
        let mut entries: Vec<TrashEntry> = inner
            .entries
            .iter()
            .filter(|e| {
                filter
                    .share_id
                    .as_deref()
                    .map_or(true, |sid| e.share_id == sid)
            })
            .filter(|e| {
                rel_filter
                    .as_deref()
                    .map_or(true, |rel| e.rel_path == rel)
            })
            .cloned()
            .collect();
        entries.sort_by(|a, b| {
            b.created_at
                .cmp(&a.created_at)
                .then_with(|| b.id.cmp(&a.id))
        });
        let total_bytes: u64 = inner.entries.iter().map(|e| e.size).sum();
        let total_count = inner.entries.len();
        (entries, total_bytes, total_count)
    }

    /// 回收站总占用（字节、条数）。
    pub fn usage(&self, limits: &TrashLimits, now: i64) -> (u64, usize) {
        let mut inner = self.inner.lock().unwrap();
        if let Err(e) = self.purge_and_clean(limits, now, &mut inner, None) {
            warn!(error = %e, "回收站过期清理失败");
        }
        (
            inner.entries.iter().map(|e| e.size).sum(),
            inner.entries.len(),
        )
    }

    /// 删除单条快照。
    pub fn delete_entry(&self, id: &str) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap();
        let Some(index) = inner.entries.iter().position(|e| e.id == id) else {
            return Err("回收站条目不存在".to_string());
        };
        let mut next = inner.entries.clone();
        next.remove(index);
        self.save_index(&next)?;
        let removed = inner.entries.remove(index);
        inner.entries = next;
        self.remove_entry_dir(&removed.id);
        Ok(())
    }

    /// 清空回收站（`share_id = None` 清全部；否则只清该共享项）。
    pub fn clear(&self, share_id: Option<&str>) -> Result<usize, String> {
        let mut inner = self.inner.lock().unwrap();
        let (kept, removed): (Vec<TrashEntry>, Vec<TrashEntry>) = inner
            .entries
            .iter()
            .cloned()
            .partition(|e| share_id.map_or(false, |sid| e.share_id != sid));
        if removed.is_empty() {
            return Ok(0);
        }
        self.save_index(&kept)?;
        inner.entries = kept;
        for e in &removed {
            self.remove_entry_dir(&e.id);
        }
        Ok(removed.len())
    }

    /// 恢复到原位置（或冲突时返回 `Conflict`，由前端确认后带 `overwrite = true` 重试）。
    ///
    /// - `relPath` 拒绝 `..` / 绝对路径，逐段不跟随符号链接越出共享根；自动补建缺失父目录。
    /// - 原位置已存在且 `overwrite` 时，先对当前目标**再快照一次**（避免二次丢失）；
    ///   快照 I/O 失败则中止恢复，容量不足等跳过规则照常放行。
    pub fn restore(
        &self,
        id: &str,
        overwrite: bool,
        ctx: &RestoreContext,
    ) -> Result<RestoreOutcome, String> {
        let mut inner = self.inner.lock().unwrap();
        let Some(entry) = inner.entries.iter().find(|e| e.id == id).cloned() else {
            return Err("回收站条目不存在".to_string());
        };
        let payload = self.payload_path(&entry);
        if !payload.exists() {
            return Err("回收站里的快照内容已丢失".to_string());
        }

        let rel_path = crate::server::normalized_share_path(&entry.rel_path);
        if !crate::server::safe_relative_share_path(&rel_path) {
            return Err("路径不合法".to_string());
        }

        let (target, root_canon) = if rel_path.is_empty() {
            // 单文件共享项根：共享项路径就是目标文件本身。
            let target = ctx.share_root.clone();
            if let Some(parent) = target.parent() {
                if !parent.is_dir() {
                    return Err("共享项所在目录不可用".to_string());
                }
            }
            (target, None)
        } else {
            let root_canon = std::fs::canonicalize(&ctx.share_root)
                .map_err(|e| format!("共享项目录不可用：{e}"))?;
            if !root_canon.is_dir() {
                return Err("共享项目录不可用".to_string());
            }
            let mut target = root_canon.clone();
            let parts: Vec<&str> = rel_path.split('/').filter(|p| !p.is_empty()).collect();
            for (idx, part) in parts.iter().enumerate() {
                target.push(part);
                match std::fs::symlink_metadata(&target) {
                    Ok(meta) => {
                        if crate::unsendable::is_link(&meta.file_type()) {
                            return Err("目标路径经过符号链接，拒绝恢复".to_string());
                        }
                        let is_last = idx + 1 == parts.len();
                        if !is_last && !meta.is_dir() {
                            return Err("目标路径的父级不是目录".to_string());
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(format!("读取目标路径失败：{e}")),
                }
            }
            (target, Some(root_canon))
        };

        let existing = std::fs::symlink_metadata(&target).ok();
        if let Some(meta) = &existing {
            if !overwrite {
                return Ok(RestoreOutcome::Conflict {
                    path: target.to_string_lossy().to_string(),
                });
            }
            // 覆盖前对当前目标再快照一次（尽力保住当前内容；I/O 失败则中止恢复）。
            let snapshot_req = SnapshotRequest {
                share_id: entry.share_id.clone(),
                share_name: if ctx.share_name.trim().is_empty() {
                    entry.share_name.clone()
                } else {
                    ctx.share_name.clone()
                },
                share_root: ctx.share_root.clone(),
                rel_path: rel_path.clone(),
                target: target.clone(),
                op: "overwrite".to_string(),
                source: "local".to_string(),
                actor_id: ctx.actor_id.clone(),
                actor_name: ctx.actor_name.clone(),
                allow_rename: true,
            };
            match self.snapshot_locked(&snapshot_req, &ctx.limits, ctx.now, &mut inner, Some(&entry.id)) {
                Ok(SnapshotOutcome::Taken { moved: true, .. }) => {
                    // 当前目标已被移进回收站，目标位置已空。
                }
                Ok(_) => {
                    // 复制快照或按规则跳过：仍需删掉当前目标再恢复。
                    remove_target(&target, meta)
                        .map_err(|e| format!("清理原位置失败：{e}"))?;
                }
                Err(e) => return Err(format!("恢复前快照当前目标失败：{e}")),
            }
        }

        // 自动补建缺失父目录（不跟随符号链接）。
        if let Some(root_canon) = &root_canon {
            let parent = target
                .parent()
                .ok_or_else(|| "目标路径不合法".to_string())?;
            crate::transfer::create_dirs_within(root_canon, parent)?;
        }

        // 恢复内容：同卷优先 rename，否则复制回去。
        restore_payload(&payload, &target, entry.is_dir)?;

        // 成功后移除该条目（保留原条目信息用于调用方记历史/事件）。
        let next: Vec<TrashEntry> = inner
            .entries
            .iter()
            .filter(|e| e.id != id)
            .cloned()
            .collect();
        if let Err(e) = self.save_index(&next) {
            warn!(entry = %id, error = %e, "恢复后回收站索引写入失败");
        }
        inner.entries = next;
        self.remove_entry_dir(id);
        Ok(RestoreOutcome::Restored {
            path: target.to_string_lossy().to_string(),
        })
    }

    /// 「另存为」：把快照内容复制到用户选定的位置（成功后**保留**回收站条目）。
    ///
    /// - 文件条目：`dest` 是完整目标文件路径；
    /// - 目录条目：`dest` 是目标父目录，在其下用 `<原名>`（重名自动加 ` (1)`）建一棵树。
    pub fn export_copy(&self, id: &str, dest: &Path) -> Result<String, String> {
        if dest.as_os_str().is_empty() || !dest.is_absolute() {
            return Err("另存路径不合法".to_string());
        }
        let entry = self
            .get(id)
            .ok_or_else(|| "回收站条目不存在".to_string())?;
        let payload = self.payload_path(&entry);
        if !payload.exists() {
            return Err("回收站里的快照内容已丢失".to_string());
        }
        if entry.is_dir {
            std::fs::create_dir_all(dest).map_err(|e| format!("创建目标目录失败：{e}"))?;
            let name = entry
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
            let dir_buf = dest.to_path_buf();
            let target = crate::config::unique_path(&dir_buf, &name);
            copy_tree(&payload, &target)?;
            Ok(target.to_string_lossy().to_string())
        } else {
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent).map_err(|e| format!("创建目标目录失败：{e}"))?;
            }
            std::fs::copy(&payload, dest).map_err(|e| format!("写入另存文件失败：{e}"))?;
            Ok(dest.to_string_lossy().to_string())
        }
    }

    /// 把目录快照写成一个 ZIP（移动端「另存到手机」走 `save_file_to_phone`）。
    pub async fn export_zip(&self, id: &str, out: &Path) -> Result<String, String> {
        let entry = self
            .get(id)
            .ok_or_else(|| "回收站条目不存在".to_string())?;
        if !entry.is_dir {
            return Err("只有目录需要打包为 ZIP".to_string());
        }
        let payload = self.payload_path(&entry);
        if !payload.exists() {
            return Err("回收站里的快照内容已丢失".to_string());
        }
        if let Some(parent) = out.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| format!("创建导出目录失败：{e}"))?;
        }
        let root_name = entry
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
        write_tree_zip(payload, out, &root_name)
            .await
            .map_err(|e| format!("打包目录快照失败：{e}"))?;
        Ok(out.to_string_lossy().to_string())
    }
}

impl Default for TrashStore {
    fn default() -> Self {
        Self::new()
    }
}

/// 规划超限淘汰：按最旧优先丢，返回被淘汰的条目（调用方在索引写成功后再删目录）。
fn plan_evictions(
    entries: &mut Vec<TrashEntry>,
    limits: &TrashLimits,
    protect: Option<&str>,
) -> Vec<TrashEntry> {
    let mut evicted = Vec::new();
    loop {
        let total_bytes: u64 = entries.iter().map(|e| e.size).sum();
        let over = entries.len() > limits.max_entries as usize || total_bytes > limits.max_bytes;
        if !over {
            break;
        }
        let mut oldest: Option<usize> = None;
        for (i, e) in entries.iter().enumerate() {
            if protect.map_or(false, |id| e.id == id) {
                continue;
            }
            let better = match oldest {
                None => true,
                Some(cur) => (e.created_at, &e.id) < (entries[cur].created_at, &entries[cur].id),
            };
            if better {
                oldest = Some(i);
            }
        }
        let Some(index) = oldest else {
            break;
        };
        evicted.push(entries.remove(index));
    }
    evicted
}

/// 目录遍历防环用的访问键：优先 `canonicalize`；失败时退化为按路径组件去掉 `.`/`..`
/// 后的绝对路径。`canonicalize` 失败不能静默关闭防环，否则目录环会导致无限递归。
fn visited_key(path: &Path) -> PathBuf {
    if let Ok(canon) = std::fs::canonicalize(path) {
        return canon;
    }
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    };
    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

/// 统计目标内容大小与文件个数（不跟随符号链接）。
fn measure_target(path: &Path, is_dir: bool) -> std::io::Result<(u64, u64)> {
    if !is_dir {
        let meta = std::fs::symlink_metadata(path)?;
        return Ok((meta.len(), 0));
    }
    let mut size: u64 = 0;
    let mut count: u64 = 0;
    let mut visited: HashSet<PathBuf> = HashSet::new();
    let mut stack = vec![path.to_path_buf()];
    visited.insert(visited_key(path));
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            let meta = std::fs::symlink_metadata(entry.path())?;
            if crate::unsendable::is_link(&meta.file_type()) {
                continue;
            }
            if meta.is_dir() {
                if !visited.insert(visited_key(&entry.path())) {
                    continue;
                }
                stack.push(entry.path());
            } else if meta.is_file() {
                size = size.saturating_add(meta.len());
                count = count.saturating_add(1);
            }
        }
    }
    Ok((size, count))
}

fn copy_payload(src: &Path, dst: &Path, is_dir: bool) -> Result<(), String> {
    if is_dir {
        copy_tree(src, dst)
    } else {
        std::fs::copy(src, dst)
            .map(|_| ())
            .map_err(|e| format!("复制文件到回收站失败：{e}"))
    }
}

/// 递归复制目录树（不跟随符号链接；链接项跳过）。`dst` 是目标目录本身。
fn copy_tree(src: &Path, dst: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dst).map_err(|e| format!("创建目标目录失败：{e}"))?;
    let mut visited: HashSet<PathBuf> = HashSet::new();
    visited.insert(visited_key(src));
    copy_tree_inner(src, dst, &mut visited)
}

fn copy_tree_inner(src: &Path, dst: &Path, visited: &mut HashSet<PathBuf>) -> Result<(), String> {
    for entry in std::fs::read_dir(src).map_err(|e| format!("读取目录失败：{e}"))? {
        let entry = entry.map_err(|e| format!("读取目录项失败：{e}"))?;
        let path = entry.path();
        let meta = std::fs::symlink_metadata(&path).map_err(|e| format!("读取文件信息失败：{e}"))?;
        if crate::unsendable::is_link(&meta.file_type()) {
            debug!(path = %path.display(), "跳过符号链接（不跟随）");
            continue;
        }
        let to = dst.join(entry.file_name());
        if meta.is_dir() {
            if !visited.insert(visited_key(&path)) {
                debug!(path = %path.display(), "跳过重复目录（防环）");
                continue;
            }
            std::fs::create_dir_all(&to).map_err(|e| format!("创建目录失败：{e}"))?;
            copy_tree_inner(&path, &to, visited)?;
        } else if meta.is_file() {
            std::fs::copy(&path, &to).map_err(|e| format!("复制文件失败：{e}"))?;
        }
    }
    Ok(())
}

fn restore_payload(payload: &Path, target: &Path, is_dir: bool) -> Result<(), String> {
    if std::fs::rename(payload, target).is_ok() {
        return Ok(());
    }
    if is_dir {
        match copy_tree(payload, target) {
            Ok(()) => {
                let _ = std::fs::remove_dir_all(payload);
                Ok(())
            }
            Err(e) => {
                let _ = std::fs::remove_dir_all(target);
                Err(format!("恢复目录失败：{e}"))
            }
        }
    } else {
        match std::fs::copy(payload, target) {
            Ok(_) => {
                let _ = std::fs::remove_file(payload);
                Ok(())
            }
            Err(e) => Err(format!("恢复文件失败：{e}")),
        }
    }
}

fn remove_target(target: &Path, meta: &std::fs::Metadata) -> std::io::Result<()> {
    if crate::unsendable::is_link(&meta.file_type()) {
        std::fs::remove_file(target).or_else(|_| std::fs::remove_dir(target))
    } else if meta.is_dir() {
        std::fs::remove_dir_all(target)
    } else {
        std::fs::remove_file(target)
    }
}

/// 对共享项里的某个目标做快照（从配置取共享项名/根路径/限额）。
///
/// 返回 `Err` = 回收站 I/O 异常，调用方必须阻断原操作。
#[allow(clippy::too_many_arguments)]
pub fn snapshot_for_share(
    state: &AppState,
    share_id: &str,
    rel_path: &str,
    target: &Path,
    op: &str,
    source: &str,
    actor_id: &str,
    actor_name: &str,
    allow_rename: bool,
) -> Result<SnapshotOutcome, String> {
    let (share_name, share_root, limits) = {
        let config = state.config.lock();
        let Some(share) = config.shares.iter().find(|s| s.id == share_id) else {
            return Ok(SnapshotOutcome::Skipped(SkipReason::Missing));
        };
        (
            share.name.clone(),
            share.path.clone(),
            TrashLimits::from_config(&config),
        )
    };
    let req = SnapshotRequest {
        share_id: share_id.to_string(),
        share_name,
        share_root,
        rel_path: rel_path.to_string(),
        target: target.to_path_buf(),
        op: op.to_string(),
        source: source.to_string(),
        actor_id: actor_id.to_string(),
        actor_name: actor_name.to_string(),
        allow_rename,
    };
    state
        .trash
        .snapshot(&req, &limits, crate::chat::now_ms() as i64)
}

/// 本机删除前的探测：返回大小/是否放得下/是否会留快照（不落盘）。
pub fn probe_share_target(
    state: &AppState,
    share_id: &str,
    rel_path: &str,
) -> Result<TrashProbe, String> {
    let rel = crate::server::normalized_share_path(rel_path);
    if !crate::server::safe_relative_share_path(&rel) || rel.is_empty() {
        return Err("路径不合法".to_string());
    }
    let (root, limits) = {
        let config = state.config.lock();
        let share = config
            .shares
            .iter()
            .find(|s| s.id == share_id)
            .ok_or_else(|| format!("共享项不存在: {share_id}"))?;
        (share.path.clone(), TrashLimits::from_config(&config))
    };
    let root_canon = std::fs::canonicalize(&root).map_err(|e| format!("共享项目录不可用：{e}"))?;
    let target = root_canon.join(&rel);
    let meta = match std::fs::symlink_metadata(&target) {
        Ok(meta) => meta,
        Err(_) => {
            return Ok(TrashProbe {
                enabled: limits.enabled,
                exists: false,
                is_dir: false,
                size: 0,
                file_count: 0,
                max_bytes: limits.max_bytes,
                fits: true,
                will_snapshot: false,
            });
        }
    };
    let is_link = crate::unsendable::is_link(&meta.file_type());
    let is_dir = meta.is_dir() && !is_link;
    let (size, file_count) = if is_link {
        (0, 0)
    } else {
        measure_target(&target, is_dir).unwrap_or((0, 0))
    };
    let fits = size <= limits.max_bytes;
    Ok(TrashProbe {
        enabled: limits.enabled,
        exists: true,
        is_dir,
        size,
        file_count,
        max_bytes: limits.max_bytes,
        fits,
        will_snapshot: limits.enabled && !is_link && fits,
    })
}

/// 把目录快照写成 ZIP 文件（移动端另存用）。
async fn write_tree_zip(root: PathBuf, out: &Path, root_name: &str) -> Result<(), String> {
    use async_zip::base::write::ZipFileWriter;
    use async_zip::{Compression, ZipEntryBuilder};
    use tokio::io::AsyncWriteExt;
    use tokio_util::compat::FuturesAsyncWriteCompatExt;

    let file = tokio::fs::File::create(out)
        .await
        .map_err(|e| format!("创建 ZIP 失败：{e}"))?;
    let mut zip = ZipFileWriter::with_tokio(file);
    let mut stack: Vec<(PathBuf, String)> = vec![(root.clone(), root_name.to_string())];
    let mut visited: HashSet<PathBuf> = HashSet::new();
    visited.insert(visited_key(&root));
    while let Some((dir, prefix)) = stack.pop() {
        let mut read_dir = match tokio::fs::read_dir(&dir).await {
            Ok(rd) => rd,
            Err(e) => {
                warn!(dir = %dir.display(), error = %e, "回收站 ZIP：无法读取目录");
                continue;
            }
        };
        loop {
            let entry = match read_dir.next_entry().await {
                Ok(Some(e)) => e,
                Ok(None) => break,
                Err(_) => break,
            };
            let name = entry.file_name().to_string_lossy().to_string();
            let path = entry.path();
            let meta = match tokio::fs::symlink_metadata(&path).await {
                Ok(m) => m,
                Err(_) => continue,
            };
            if crate::unsendable::is_link(&meta.file_type()) {
                continue;
            }
            if meta.is_dir() {
                if !visited.insert(visited_key(&path)) {
                    continue;
                }
                let dir_name = format!("{prefix}/{name}");
                zip.write_entry_whole(
                    ZipEntryBuilder::new(dir_name.clone().into(), Compression::Stored),
                    &[],
                )
                .await
                .map_err(|e| format!("写 ZIP 目录项失败：{e}"))?;
                stack.push((path, dir_name));
            } else if meta.is_file() {
                let entry_name = format!("{prefix}/{name}");
                let mut src = match tokio::fs::File::open(&path).await {
                    Ok(f) => f,
                    Err(e) => {
                        warn!(path = %path.display(), error = %e, "回收站 ZIP：无法打开文件");
                        continue;
                    }
                };
                let mut writer = zip
                    .write_entry_stream(ZipEntryBuilder::new(
                        entry_name.into(),
                        Compression::Deflate,
                    ))
                    .await
                    .map_err(|e| format!("写 ZIP 文件项失败：{e}"))?;
                let mut tokio_writer = writer.compat_write();
                tokio::io::copy(&mut src, &mut tokio_writer)
                    .await
                    .map_err(|e| format!("写 ZIP 数据失败：{e}"))?;
                tokio_writer
                    .flush()
                    .await
                    .map_err(|e| format!("写 ZIP 数据失败：{e}"))?;
                writer = tokio_writer.into_inner();
                writer
                    .close()
                    .await
                    .map_err(|e| format!("关闭 ZIP 条目失败：{e}"))?;
            }
        }
    }
    zip.close().await.map_err(|e| format!("关闭 ZIP 失败：{e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TestDir;

    fn limits() -> TrashLimits {
        TrashLimits {
            enabled: true,
            max_bytes: 1024 * 1024,
            max_entries: 200,
            retention_days: 7,
        }
    }

    fn setup(name: &str) -> (TestDir, PathBuf, PathBuf, TrashStore) {
        let dir = TestDir::new(name);
        let share_root = dir.join("share");
        let root = dir.join("data");
        std::fs::create_dir_all(&share_root).unwrap();
        std::fs::create_dir_all(&root).unwrap();
        let store = TrashStore::with_root(root.join(TRASH_DIR_NAME));
        (dir, share_root, root, store)
    }

    fn req(share_root: &Path, target: &Path, rel: &str, op: &str) -> SnapshotRequest {
        SnapshotRequest {
            share_id: "share-1".into(),
            share_name: "测试共享".into(),
            share_root: share_root.to_path_buf(),
            rel_path: rel.into(),
            target: target.to_path_buf(),
            op: op.into(),
            source: "dav".into(),
            actor_id: "peer-1".into(),
            actor_name: "对端".into(),
            allow_rename: true,
        }
    }

    #[test]
    fn snapshot_file_delete_and_restore_roundtrip() {
        let (_dir, share_root, _root, store) = setup("trash_roundtrip");
        let target = share_root.join("a.txt");
        std::fs::write(&target, b"hello").unwrap();
        let out = store
            .snapshot(&req(&share_root, &target, "a.txt", "delete"), &limits(), 1000)
            .unwrap();
        let SnapshotOutcome::Taken { entry_id, moved } = out else {
            panic!("应留底");
        };
        assert!(moved, "同卷应优先 rename");
        assert!(!target.exists(), "rename 后原位置已空");
        let (entries, bytes, count) = store.list(&TrashFilter::default(), &limits(), 1000);
        assert_eq!(count, 1);
        assert_eq!(bytes, 5);
        assert_eq!(entries[0].rel_path, "a.txt");
        assert_eq!(entries[0].op, "delete");
        let ctx = RestoreContext {
            share_root: share_root.clone(),
            share_name: "测试共享".into(),
            actor_id: "me".into(),
            actor_name: "本机".into(),
            limits: limits(),
            now: 2000,
        };
        let outcome = store.restore(&entry_id, false, &ctx).unwrap();
        assert!(matches!(outcome, RestoreOutcome::Restored { .. }));
        assert_eq!(std::fs::read(&target).unwrap(), b"hello");
        assert_eq!(store.list(&TrashFilter::default(), &limits(), 2000).1, 0);
    }

    #[test]
    fn snapshot_dir_delete_restore_tree_and_counts_as_one_entry() {
        let (_dir, share_root, _root, store) = setup("trash_dir");
        let dir = share_root.join("folder");
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("a.txt"), b"aaa").unwrap();
        std::fs::write(dir.join("sub").join("b.txt"), b"bb").unwrap();
        let out = store
            .snapshot(&req(&share_root, &dir, "folder", "delete"), &limits(), 1000)
            .unwrap();
        let SnapshotOutcome::Taken { entry_id, moved } = out else {
            panic!("应留底");
        };
        assert!(moved);
        assert!(!dir.exists());
        let (entries, bytes, count) = store.list(&TrashFilter::default(), &limits(), 1000);
        assert_eq!(count, 1, "目录算 1 条");
        assert_eq!(bytes, 5, "内部文件字节计入总容量");
        assert_eq!(entries[0].file_count, 2);
        assert!(entries[0].is_dir);
        let ctx = RestoreContext {
            share_root: share_root.clone(),
            share_name: "测试共享".into(),
            actor_id: "me".into(),
            actor_name: "本机".into(),
            limits: limits(),
            now: 2000,
        };
        store.restore(&entry_id, false, &ctx).unwrap();
        assert_eq!(std::fs::read(dir.join("a.txt")).unwrap(), b"aaa");
        assert_eq!(std::fs::read(dir.join("sub").join("b.txt")).unwrap(), b"bb");
    }

    #[test]
    fn overwrite_within_ten_minutes_is_coalesced_but_delete_always_snapshots() {
        let (_dir, share_root, _root, store) = setup("trash_coalesce");
        let target = share_root.join("a.txt");
        std::fs::write(&target, b"v1").unwrap();
        let first = store
            .snapshot(&req(&share_root, &target, "a.txt", "overwrite"), &limits(), 1000)
            .unwrap();
        assert!(matches!(first, SnapshotOutcome::Taken { moved: false, .. } | SnapshotOutcome::Taken { .. }));
        std::fs::write(&target, b"v2").unwrap();
        let second = store
            .snapshot(&req(&share_root, &target, "a.txt", "overwrite"), &limits(), 1000 + 5 * 60 * 1000)
            .unwrap();
        assert!(matches!(second, SnapshotOutcome::Skipped(SkipReason::Coalesced)));
        // 超过 10 分钟：重新留底。
        std::fs::write(&target, b"v3").unwrap();
        let third = store
            .snapshot(&req(&share_root, &target, "a.txt", "overwrite"), &limits(), 1000 + 11 * 60 * 1000)
            .unwrap();
        assert!(matches!(third, SnapshotOutcome::Taken { .. }));
        // delete 每次都留底。
        std::fs::write(&target, b"v4").unwrap();
        let del = store
            .snapshot(&req(&share_root, &target, "a.txt", "delete"), &limits(), 1000 + 11 * 60 * 1000 + 1)
            .unwrap();
        assert!(matches!(del, SnapshotOutcome::Taken { .. }));
    }

    #[test]
    fn overwrite_after_delete_within_window_snapshots_again() {
        let (_dir, share_root, _root, store) = setup("trash_coalesce_delete");
        let target = share_root.join("a.txt");

        std::fs::write(&target, b"v1").unwrap();
        assert!(matches!(
            store
                .snapshot(&req(&share_root, &target, "a.txt", "overwrite"), &limits(), 1000)
                .unwrap(),
            SnapshotOutcome::Taken { .. }
        ));

        std::fs::write(&target, b"second").unwrap();
        let deleted = store
            .snapshot(&req(&share_root, &target, "a.txt", "delete"), &limits(), 2000)
            .unwrap();
        assert!(
            matches!(deleted, SnapshotOutcome::Taken { .. }),
            "delete 每次留底"
        );

        std::fs::write(&target, b"third-version").unwrap();
        let overwritten = store
            .snapshot(&req(&share_root, &target, "a.txt", "overwrite"), &limits(), 3000)
            .unwrap();
        assert!(
            matches!(overwritten, SnapshotOutcome::Taken { .. }),
            "delete 之后的 overwrite（仍在 10 分钟内）必须重新快照"
        );

        let (entries, _, count) = store.list(&TrashFilter::default(), &limits(), 4000);
        assert_eq!(count, 3, "overwrite → delete → overwrite 应各自留底");
        let mut ops: Vec<&str> = entries.iter().map(|e| e.op.as_str()).collect();
        ops.sort_unstable();
        assert_eq!(ops, vec!["delete", "overwrite", "overwrite"]);
        let mut sizes: Vec<u64> = entries.iter().map(|e| e.size).collect();
        sizes.sort_unstable();
        assert_eq!(sizes, vec![2, 6, 13]);

        // 紧接着的连续 overwrite 仍应合并（最后一条记录是 10 分钟内的 overwrite）。
        std::fs::write(&target, b"v4").unwrap();
        let coalesced = store
            .snapshot(&req(&share_root, &target, "a.txt", "overwrite"), &limits(), 4000)
            .unwrap();
        assert!(matches!(
            coalesced,
            SnapshotOutcome::Skipped(SkipReason::Coalesced)
        ));
    }

    #[test]
    fn capacity_and_count_evict_oldest_first() {
        let (_dir, share_root, _root, store) = setup("trash_evict");
        let mut lim = limits();
        lim.max_bytes = 10;
        lim.max_entries = 2;
        for (i, body) in [b"aaaa".as_slice(), b"bbbb", b"cccc", b"dddd"].iter().enumerate() {
            let name = format!("{i}.txt");
            let target = share_root.join(&name);
            std::fs::write(&target, body).unwrap();
            let out = store
                .snapshot(&req(&share_root, &target, &name, "delete"), &lim, 1000 + i as i64)
                .unwrap();
            assert!(matches!(out, SnapshotOutcome::Taken { .. }));
        }
        let (entries, bytes, count) = store.list(&TrashFilter::default(), &lim, 2000);
        assert_eq!(count, 2, "超条数淘汰最旧");
        assert_eq!(bytes, 8);
        let names: Vec<&str> = entries.iter().map(|e| e.rel_path.as_str()).collect();
        assert_eq!(names, vec!["3.txt", "2.txt"]);
    }

    #[test]
    fn expired_entries_are_cleaned_lazily() {
        let (_dir, share_root, _root, store) = setup("trash_expire");
        let target = share_root.join("a.txt");
        std::fs::write(&target, b"old").unwrap();
        let out = store
            .snapshot(&req(&share_root, &target, "a.txt", "delete"), &limits(), 1000)
            .unwrap();
        let SnapshotOutcome::Taken { entry_id, .. } = out else {
            panic!();
        };
        let day = 24 * 60 * 60 * 1000i64;
        // 7 天内还在。
        assert_eq!(store.list(&TrashFilter::default(), &limits(), 1000 + 6 * day).2, 1);
        // 超过 7 天：打开回收站时惰性清理。
        assert_eq!(store.list(&TrashFilter::default(), &limits(), 1000 + 8 * day).2, 0);
        assert!(!store.payload_path(&TrashEntry {
            id: entry_id,
            share_id: String::new(),
            share_name: String::new(),
            share_root: String::new(),
            rel_path: String::new(),
            is_dir: false,
            size: 0,
            file_count: 0,
            op: String::new(),
            source: String::new(),
            actor_id: String::new(),
            actor_name: String::new(),
            created_at: 0,
            original_mtime: None,
        }).exists());
        // 保留天数 0 = 永久。
        let mut forever = limits();
        forever.retention_days = 0;
        std::fs::write(&target, b"again").unwrap();
        store
            .snapshot(&req(&share_root, &target, "a.txt", "delete"), &forever, 1000)
            .unwrap();
        assert_eq!(store.list(&TrashFilter::default(), &forever, 1000 + 365 * day).2, 1);
    }

    #[test]
    fn entry_larger_than_capacity_is_skipped_without_error() {
        let (_dir, share_root, _root, store) = setup("trash_toolarge");
        let target = share_root.join("big.bin");
        std::fs::write(&target, vec![0u8; 32]).unwrap();
        let mut lim = limits();
        lim.max_bytes = 16;
        let out = store
            .snapshot(&req(&share_root, &target, "big.bin", "delete"), &lim, 1000)
            .unwrap();
        assert!(matches!(out, SnapshotOutcome::Skipped(SkipReason::TooLarge)));
        assert!(target.exists(), "跳过快照不阻断原操作");
        assert_eq!(store.list(&TrashFilter::default(), &lim, 1000).2, 0);
    }

    #[test]
    fn io_error_blocks_snapshot() {
        let (_dir, share_root, root, store) = setup("trash_ioerr");
        let target = share_root.join("a.txt");
        std::fs::write(&target, b"data").unwrap();
        // 把 entries 目录换成一个普通文件：创建条目必然 I/O 失败。
        let entries_dir = root.join(TRASH_DIR_NAME).join("entries");
        std::fs::create_dir_all(&entries_dir).unwrap();
        std::fs::remove_dir(&entries_dir).unwrap();
        std::fs::write(&entries_dir, b"block").unwrap();
        let err = store
            .snapshot(&req(&share_root, &target, "a.txt", "delete"), &limits(), 1000)
            .unwrap_err();
        assert!(err.contains("回收站"), "应返回明确的 I/O 错误：{err}");
        assert!(target.exists(), "I/O 错误不得移动/删除原目标");
    }

    #[test]
    fn restore_conflict_then_overwrite_snapshots_current_target() {
        let (_dir, share_root, _root, store) = setup("trash_conflict");
        let target = share_root.join("a.txt");
        std::fs::write(&target, b"old").unwrap();
        let out = store
            .snapshot(&req(&share_root, &target, "a.txt", "delete"), &limits(), 1000)
            .unwrap();
        let SnapshotOutcome::Taken { entry_id, .. } = out else {
            panic!();
        };
        std::fs::write(&target, b"new-current").unwrap();
        let ctx = RestoreContext {
            share_root: share_root.clone(),
            share_name: "改名后的共享".into(),
            actor_id: "me".into(),
            actor_name: "本机".into(),
            limits: limits(),
            now: 2000,
        };
        let conflict = store.restore(&entry_id, false, &ctx).unwrap();
        assert!(matches!(conflict, RestoreOutcome::Conflict { .. }));
        assert_eq!(std::fs::read(&target).unwrap(), b"new-current");
        let restored = store.restore(&entry_id, true, &ctx).unwrap();
        assert!(matches!(restored, RestoreOutcome::Restored { .. }));
        assert_eq!(std::fs::read(&target).unwrap(), b"old");
        let (entries, _, _) = store.list(&TrashFilter::default(), &limits(), 2000);
        assert_eq!(entries.len(), 1, "当前目标被再快照一次");
        assert_eq!(entries[0].op, "overwrite");
        assert_eq!(entries[0].size, b"new-current".len() as u64);
        assert_eq!(
            entries[0].share_name, "改名后的共享",
            "恢复冲突再快照应使用当前共享项名称"
        );
    }

    #[test]
    fn restore_rejects_traversal_and_symlink_escape() {
        let (_dir, share_root, _root, store) = setup("trash_escape");
        let outside = share_root.parent().unwrap().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret.txt"), b"secret").unwrap();
        let target = share_root.join("x.txt");
        std::fs::write(&target, b"x").unwrap();
        let mut r = req(&share_root, &target, "x.txt", "delete");
        r.rel_path = "../outside/secret.txt".into();
        let err = store.snapshot(&r, &limits(), 1000).unwrap_err();
        assert!(err.contains("路径不合法"));

        // 正常快照一个文件，然后把 rel_path 改成穿过符号链接的路径。
        let out = store
            .snapshot(&req(&share_root, &target, "x.txt", "delete"), &limits(), 1000)
            .unwrap();
        let SnapshotOutcome::Taken { entry_id, .. } = out else {
            panic!();
        };
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, share_root.join("link")).unwrap();
        }
        #[cfg(windows)]
        {
            // 没有权限建 symlink 时跳过；有权限则验证同样拒绝。
            if std::os::windows::fs::symlink_dir(&outside, share_root.join("link")).is_err() {
                return;
            }
        }
        {
            let mut inner = store.inner.lock().unwrap();
            let entry = inner.entries.iter_mut().find(|e| e.id == entry_id).unwrap();
            entry.rel_path = "link/secret.txt".into();
        }
        let ctx = RestoreContext {
            share_root: share_root.clone(),
            share_name: "测试共享".into(),
            actor_id: "me".into(),
            actor_name: "本机".into(),
            limits: limits(),
            now: 2000,
        };
        let err = store.restore(&entry_id, false, &ctx).unwrap_err();
        assert!(err.contains("符号链接"), "必须拒绝穿过符号链接：{err}");
        assert_eq!(std::fs::read(outside.join("secret.txt")).unwrap(), b"secret");
    }

    #[test]
    fn export_copy_keeps_entry_and_handles_file_and_dir() {
        let (dir, share_root, _root, store) = setup("trash_export");
        let target = share_root.join("a.txt");
        std::fs::write(&target, b"exported").unwrap();
        let SnapshotOutcome::Taken { entry_id, .. } = store
            .snapshot(&req(&share_root, &target, "a.txt", "delete"), &limits(), 1000)
            .unwrap()
        else {
            panic!();
        };
        let out_file = dir.join("out.txt");
        let saved = store.export_copy(&entry_id, &out_file).unwrap();
        assert_eq!(saved, out_file.to_string_lossy());
        assert_eq!(std::fs::read(&out_file).unwrap(), b"exported");
        assert_eq!(store.list(&TrashFilter::default(), &limits(), 1000).2, 1, "另存后保留条目");
        assert!(store.export_copy(&entry_id, Path::new("")).is_err());
        assert!(store.export_copy(&entry_id, Path::new("relative.txt")).is_err());

        let folder = share_root.join("folder");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("b.txt"), b"bb").unwrap();
        let SnapshotOutcome::Taken { entry_id: dir_id, .. } = store
            .snapshot(&req(&share_root, &folder, "folder", "delete"), &limits(), 1000)
            .unwrap()
        else {
            panic!();
        };
        let out_dir = dir.join("outdir");
        std::fs::create_dir_all(&out_dir).unwrap();
        let saved_dir = store.export_copy(&dir_id, &out_dir).unwrap();
        assert!(Path::new(&saved_dir).join("b.txt").exists());
        assert_eq!(store.list(&TrashFilter::default(), &limits(), 1000).2, 2);
    }

    #[test]
    fn list_filters_by_share_and_rel_path_and_keeps_removed_share() {
        let (_dir, share_root, _root, store) = setup("trash_filter");
        let a = share_root.join("a.txt");
        let b = share_root.join("b.txt");
        std::fs::write(&a, b"a").unwrap();
        std::fs::write(&b, b"b").unwrap();
        store
            .snapshot(&req(&share_root, &a, "a.txt", "delete"), &limits(), 1000)
            .unwrap();
        let mut r = req(&share_root, &b, "b.txt", "delete");
        r.share_id = "share-2".into();
        store.snapshot(&r, &limits(), 1001).unwrap();
        let filter = TrashFilter {
            share_id: Some("share-2".into()),
            rel_path: Some("b.txt".into()),
        };
        let (entries, _, _) = store.list(&filter, &limits(), 2000);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].share_id, "share-2");
        // 索引落盘后重新加载仍在（共享项已移除也可列出）。
        let reloaded = TrashStore::with_root(store.root().to_path_buf());
        assert_eq!(
            reloaded.list(&TrashFilter::default(), &limits(), 2000).2,
            2
        );
    }

    #[test]
    fn orphan_part_dirs_are_cleaned_on_init_and_cleanup() {
        let dir = TestDir::new("trash_orphan_part");
        let trash_root = dir.join("data").join(TRASH_DIR_NAME);
        let entries_dir = trash_root.join("entries");
        let init_orphan = entries_dir.join("stale-init.part");
        let kept_entry = entries_dir.join("real-entry");
        std::fs::create_dir_all(init_orphan.join("tree")).unwrap();
        std::fs::write(init_orphan.join("tree").join("a.txt"), b"x").unwrap();
        std::fs::create_dir_all(&kept_entry).unwrap();
        std::fs::write(kept_entry.join("file"), b"kept").unwrap();

        let store = TrashStore::with_root(trash_root.clone());
        assert!(!init_orphan.exists(), "初始化应清理 .part 孤儿目录");
        assert!(kept_entry.exists(), "正式条目目录不能被清理");

        let cleanup_orphan = entries_dir.join("stale-cleanup.part");
        std::fs::create_dir_all(cleanup_orphan.join("tree")).unwrap();
        std::fs::write(cleanup_orphan.join("tree").join("b.txt"), b"y").unwrap();
        store.cleanup(&limits(), 1000);
        assert!(!cleanup_orphan.exists(), "cleanup 应清理 .part 孤儿目录");
        assert!(kept_entry.exists());
    }

    #[test]
    fn visited_key_falls_back_to_normalized_path_when_canonicalize_fails() {
        let dir = TestDir::new("trash_visited_key");
        let base = dir.join("root");
        std::fs::create_dir_all(base.join("sub")).unwrap();

        // canonicalize 成功：等价路径得到同一个 key。
        let existing = base.join("sub").join("..").join("sub");
        assert_eq!(visited_key(&existing), visited_key(&base.join("sub")));

        // canonicalize 失败（不存在）：按组件去掉 `.`/`..` 后仍得到稳定 key。
        let missing_a = base.join("missing").join(".").join("..").join("missing");
        let missing_b = base.join("missing");
        assert_eq!(visited_key(&missing_a), visited_key(&missing_b));
        assert_ne!(
            visited_key(&base.join("missing-a")),
            visited_key(&base.join("missing-b"))
        );
    }

    #[test]
    fn rollback_restores_moved_payload_and_removes_entry() {
        let (_dir, share_root, _root, store) = setup("trash_rollback");
        let target = share_root.join("a.txt");
        std::fs::write(&target, b"original").unwrap();
        let SnapshotOutcome::Taken { entry_id, moved } = store
            .snapshot(&req(&share_root, &target, "a.txt", "delete"), &limits(), 1000)
            .unwrap()
        else {
            panic!("应留底");
        };
        assert!(moved);
        assert!(!target.exists());

        store.rollback(&entry_id, &target);
        assert_eq!(std::fs::read(&target).unwrap(), b"original");
        let (entries, bytes, count) = store.list(&TrashFilter::default(), &limits(), 1000);
        assert_eq!(count, 0);
        assert_eq!(bytes, 0);
        assert!(entries.is_empty());
    }
}
