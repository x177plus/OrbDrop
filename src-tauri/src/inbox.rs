//! 收件索引：记录 **OrbDrop 实际收下来/下载下来的顶层项**，用于把“下载目录里本来就有的东西”
//! 与真正的收件记录分开。索引不是文件系统镜像：目录只记顶层这一条，子文件在展开时实时读盘。
//!
//! 桌面右键与安卓长按共用这里的删除命令；删除前仍会核对路径边界。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tauri::State;
use tracing::{info, warn};

use crate::state::AppState;

const MAX_LISTED: usize = 500;

/// 一条顶层收件记录。路径是绝对路径；`root` 是当时允许删除的根（下载目录或用户挑的位置）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InboxItem {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    /// 文件大小；目录固定 0（不递归统计）。
    pub size: u64,
    /// epoch 毫秒。
    pub modified: u64,
    /// 发送方显示名；本机手动下载为空串。
    pub from: String,
    pub peer_id: String,
    pub batch_id: String,
    /// 这批东西当时的可删除根。
    pub root: String,
    /// push / peer / local-share / manual
    pub source: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Disk {
    items: Vec<InboxItem>,
}

pub struct InboxStore {
    path: PathBuf,
    items: Mutex<Vec<InboxItem>>,
}

impl InboxStore {
    pub fn new() -> Self {
        Self::with_path(crate::config::data_dir().join("inbox-index.json"))
    }

    /// 指定文件（单测用）。
    pub fn with_path(path: PathBuf) -> Self {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let mut items = Vec::new();
        if let Ok(bytes) = std::fs::read(&path) {
            match serde_json::from_slice::<Disk>(&bytes) {
                Ok(disk) => items = disk.items,
                // 索引坏了最多是“历史收件暂时看不见”，不能让整个收件命令失败。
                Err(e) => warn!(path = %path.display(), "收件索引解析失败: {e}"),
            }
        }
        Self {
            path,
            items: Mutex::new(items),
        }
    }

    /// 记录一批落盘内容：`landing_dir` 是实际写入目录，`root` 是可用于删除校验的根。
    /// `rels` 是清单里的相对路径，只取第一段作为顶层项；同一个顶层目录只记一条。
    #[allow(clippy::too_many_arguments)]
    pub fn record_paths(
        &self,
        landing_dir: &Path,
        root: &Path,
        from: &str,
        peer_id: &str,
        batch_id: &str,
        source: &str,
        rels: &[String],
    ) {
        let mut tops = Vec::<String>::new();
        let mut fresh = Vec::<InboxItem>::new();
        for rel in rels {
            let Some(top) = top_segment(rel) else { continue };
            if tops.iter().any(|x| x == &top) {
                continue;
            }
            let path = landing_dir.join(&top);
            if let Some(item) = item_of(&path, root, from, peer_id, batch_id, source) {
                fresh.push(item);
                tops.push(top);
            }
        }
        if fresh.is_empty() {
            return;
        }
        let mut items = self.items.lock();
        for item in fresh {
            if let Some(existing) = items.iter_mut().find(|x| x.path == item.path) {
                *existing = item;
            } else {
                items.push(item);
            }
        }
        save_locked(&self.path, &items);
    }

    /// 记录单个下载文件（手动下载/浏览下载）。
    #[allow(clippy::too_many_arguments)]
    pub fn record_file(
        &self,
        path: &Path,
        root: &Path,
        from: &str,
        peer_id: &str,
        batch_id: &str,
        source: &str,
    ) {
        let Some(item) = item_of(path, root, from, peer_id, batch_id, source) else {
            return;
        };
        let mut items = self.items.lock();
        if let Some(existing) = items.iter_mut().find(|x| x.path == item.path) {
            *existing = item;
        } else {
            items.push(item);
        }
        save_locked(&self.path, &items);
    }

    /// 返回仍然存在的条目；删除外部文件后，如果它的根还在，就顺手把鬼记录清掉。
    pub fn snapshot_live(&self) -> Vec<InboxItem> {
        let mut items = self.items.lock();
        let before = items.clone();
        items.retain(|item| {
            if Path::new(&item.path).exists() {
                return true;
            }
            // 根都不可用（外置盘没挂载）时不要把整段历史清掉；只有根还在，才说明这一项
            // 确实被用户从磁盘上移除了。
            !Path::new(&item.root).is_dir()
        });
        if items.len() != before.len() {
            save_locked(&self.path, &items);
        }
        let mut out = items.clone();
        drop(items);
        out.sort_by(|a, b| b.modified.cmp(&a.modified));
        out.truncate(MAX_LISTED);
        out
    }

    /// 删除成功后的索引清理：按原路径或规范化后的路径都能命中。
    pub fn remove_path(&self, path: &str) {
        let target = Path::new(path).canonicalize().ok();
        let mut items = self.items.lock();
        let before = items.len();
        items.retain(|item| {
            if item.path == path {
                return false;
            }
            match (&target, Path::new(&item.path).canonicalize()) {
                (Some(t), Ok(p)) => p != *t,
                _ => true,
            }
        });
        if items.len() != before {
            save_locked(&self.path, &items);
        }
    }

    /// 找回一条索引记录的删除根（换下载目录后，旧记录仍按旧根校验）。
    pub fn root_for(&self, path: &str) -> Option<PathBuf> {
        let target = Path::new(path).canonicalize().ok();
        let items = self.items.lock();
        items.iter().find_map(|item| {
            let same = item.path == path
                || match (&target, Path::new(&item.path).canonicalize()) {
                    (Some(t), Ok(p)) => p == *t,
                    _ => false,
                };
            same.then(|| PathBuf::from(&item.root))
        })
    }

    /// 找回一条索引记录**子项**的根：移动端收件树展开目录时，子文件夹本身不在索引里，
    /// 但它一定落在某个顶层索引项之下，按前缀命中同一份可删除根。
    pub fn root_for_descendant(&self, path: &str) -> Option<PathBuf> {
        let target = Path::new(path).canonicalize().ok()?;
        let items = self.items.lock();
        for item in items.iter() {
            if let Ok(item_path) = Path::new(&item.path).canonicalize() {
                if target.starts_with(&item_path) {
                    return Some(PathBuf::from(&item.root));
                }
            }
        }
        None
    }
}

fn top_segment(rel: &str) -> Option<String> {
    let rel = rel.replace('\\', "/");
    let first = rel.split('/').next()?.trim();
    if first.is_empty() || first == "." || first == ".." {
        return None;
    }
    Some(first.to_string())
}

fn item_of(
    path: &Path,
    root: &Path,
    from: &str,
    peer_id: &str,
    batch_id: &str,
    source: &str,
) -> Option<InboxItem> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    let name = path.file_name()?.to_string_lossy().to_string();
    let modified = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    Some(InboxItem {
        name,
        path: path.to_string_lossy().to_string(),
        is_dir: meta.is_dir(),
        size: if meta.is_dir() { 0 } else { meta.len() },
        modified,
        from: from.to_string(),
        peer_id: peer_id.to_string(),
        batch_id: batch_id.to_string(),
        root: root.to_string_lossy().to_string(),
        source: source.to_string(),
    })
}

fn save_locked(path: &Path, items: &[InboxItem]) {
    let disk = Disk {
        items: items.to_vec(),
    };
    let Ok(bytes) = serde_json::to_vec(&disk) else {
        return;
    };
    if let Err(e) = crate::config::write_atomic(path, &bytes) {
        warn!(path = %path.display(), "收件索引写入失败: {e}");
    }
}

#[tauri::command]
pub async fn list_inbox(state: State<'_, Arc<AppState>>) -> Result<Vec<InboxItem>, String> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || state.inbox.snapshot_live())
        .await
        .map_err(|e| format!("读取收件索引失败：{e}"))
}

/// 收件树里展开的一层子项（移动端 `list_inbox_children`）。与顶层 `InboxItem` 不同，
/// 这里只列磁盘上真实存在的东西，不需要索引记录，也不暴露发送方等历史字段。
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InboxChild {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    /// 文件夹固定 0（不递归统计）。
    pub size: u64,
    /// epoch 毫秒；取不到时为 0。
    pub modified: u64,
}

/// 列收件目录里某个子文件夹的一层内容（移动端没有桌面那份 `fs_list`）。
///
/// 安全边界与删除一致：只能列下载目录/索引根之内的目录，链接一律跳过。
#[tauri::command]
pub async fn list_inbox_children(
    path: String,
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<InboxChild>, String> {
    let indexed_root = state.inbox.root_for_descendant(&path);
    let fallback = state.config.lock().download_dir.clone();
    let root = indexed_root.unwrap_or(fallback);
    tauri::async_runtime::spawn_blocking(move || list_inbox_children_at(&root, &path))
        .await
        .map_err(|e| format!("读取目录失败：{e}"))?
}

fn list_inbox_children_at(root: &Path, path: &str) -> Result<Vec<InboxChild>, String> {
    use std::time::UNIX_EPOCH;
    let root = root
        .canonicalize()
        .map_err(|e| format!("下载目录不可用: {e}"))?;
    let dir = Path::new(path)
        .canonicalize()
        .map_err(|e| format!("文件不存在: {e}"))?;
    if dir == root || !dir.starts_with(&root) {
        return Err("只能列出收件目录里的内容".into());
    }
    if !dir.is_dir() {
        return Err("不是文件夹".into());
    }
    let mut out = Vec::new();
    let entries = std::fs::read_dir(&dir).map_err(|e| format!("读取目录失败：{e}"))?;
    for entry in entries {
        let Ok(entry) = entry else { continue };
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        let name = entry.file_name().to_string_lossy().to_string();
        let modified = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        out.push(InboxChild {
            name,
            path: entry.path().to_string_lossy().into_owned(),
            is_dir: ft.is_dir(),
            size: if ft.is_dir() { 0 } else { meta.len() },
            modified,
        });
    }
    out.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    out.truncate(MAX_LISTED);
    Ok(out)
}

#[tauri::command]
pub async fn delete_inbox_entry(
    path: String,
    state: State<'_, Arc<AppState>>,
) -> Result<(), String> {
    let indexed_root = state.inbox.root_for(&path);
    let fallback = state.config.lock().download_dir.clone();
    let root = indexed_root.unwrap_or(fallback);
    let state2 = state.inner().clone();
    let path2 = path.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let result = delete_inbox_entry_at(&root, &path2);
        if result.is_ok() {
            state2.inbox.remove_path(&path2);
        }
        result
    })
    .await
    .map_err(|e| format!("删除失败：{e}"))?
}

fn delete_inbox_entry_at(root: &Path, path: &str) -> Result<(), String> {
    let root = root
        .canonicalize()
        .map_err(|e| format!("下载目录不可用: {e}"))?;
    let target = PathBuf::from(path)
        .canonicalize()
        .map_err(|e| format!("文件不存在: {e}"))?;
    if target == root {
        return Err("不能删除收件目录本身".into());
    }
    if !target.starts_with(&root) {
        return Err("只能删除收件目录里的内容".into());
    }
    let meta = std::fs::symlink_metadata(&target).map_err(|e| e.to_string())?;
    if meta.is_dir() {
        std::fs::remove_dir_all(&target).map_err(|e| format!("删除失败: {e}"))?;
    } else {
        std::fs::remove_file(&target).map_err(|e| format!("删除失败: {e}"))?;
    }
    info!(path = %target.display(), "已删除收件目录里的一项");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> crate::test_support::TestDir {
        crate::test_support::TestDir::new(&format!("inbox_{tag}"))
    }

    #[test]
    fn deletes_files_and_directories_inside_the_download_dir() {
        let root = temp_dir("inside");
        let file = root.join("note.txt");
        std::fs::write(&file, b"x").unwrap();
        let folder = root.join("folder");
        std::fs::create_dir_all(folder.join("nested")).unwrap();
        std::fs::write(folder.join("nested").join("a.txt"), b"x").unwrap();

        delete_inbox_entry_at(&root, &file.to_string_lossy()).unwrap();
        delete_inbox_entry_at(&root, &folder.to_string_lossy()).unwrap();

        assert!(!file.exists());
        assert!(!folder.exists());
        assert!(root.exists(), "根目录本身必须保留");
    }

    #[test]
    fn refuses_paths_outside_the_download_dir_and_the_root_itself() {
        let root = temp_dir("guard-root");
        let outside = temp_dir("guard-outside");
        let outside_file = outside.join("other.txt");
        std::fs::write(&outside_file, b"x").unwrap();

        assert!(delete_inbox_entry_at(&root, &outside_file.to_string_lossy()).is_err());
        assert!(outside_file.exists(), "根目录之外的文件不能被删");
        assert!(delete_inbox_entry_at(&root, &root.to_string_lossy()).is_err());
        assert!(root.exists(), "根目录本身不能被删");
    }

    #[test]
    fn records_only_top_level_items_and_prunes_missing_children() {
        let root = temp_dir("ledger");
        let landing = root.join("D0622");
        std::fs::create_dir_all(landing.join("project/nested")).unwrap();
        std::fs::write(landing.join("project/nested/a.txt"), b"x").unwrap();
        let ledger_path = root.join("inbox-index.json");
        let store = InboxStore::with_path(ledger_path);

        store.record_paths(
            &landing,
            &root,
            "D0622",
            "peer-1",
            "batch-1",
            "push",
            &["project/nested/a.txt".into(), "project/nested/b.txt".into()],
        );
        let items = store.snapshot_live();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].name, "project");
        assert!(items[0].is_dir);

        std::fs::remove_dir_all(landing.join("project")).unwrap();
        assert!(store.snapshot_live().is_empty());
    }
}
