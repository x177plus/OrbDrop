use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use axum::extract::{Extension, State};
use axum::response::Json;
use serde_json::{json, Value};

use crate::server::auth::Caller;
use crate::state::AppState;

/// GET /shares —— 只返回「对调用者可见」的共享项（F-22 / F-25）。
///
/// 字段刻意只有 id / name / createdAt / isDir / available / size / itemCount：对端要的是「能展示、能打开」，
/// 本机绝对路径（path）和广播对象（别的设备 id）都不该出这扇门。
///
/// 对端只下发**路径可达**的共享项：路径被删/盘未挂载的项在本机列表里仍要显示成
/// 「路径不可用」，但不应再出现在对端的设备页里（点开也只会报错）。本机回环调用保留
/// `available:false`，让本机 UI 能说明原因。
///
/// `size` 只对**文件**有意义，`itemCount` 只对**目录**有意义（且是**直接**子项数）——另一个恒为
/// null。两个数都拿不到时也是 null：界面宁可只说「文件夹 / 文件」，也不报一个没根据的数字。
pub async fn shares_handler(
    State(state): State<Arc<AppState>>,
    Extension(caller): Extension<Caller>,
) -> Json<Value> {
    let shares = state.config.lock().shares.clone();
    let mut items = Vec::new();
    for s in shares.iter().filter(|s| caller.sees_share(&state, s)) {
        // 写回权限跟着调用方走：同一共享项，可选设备与只读设备拿到的 `allowWriteBack` 不同。
        let Some(access) = caller.access_to(&state, s) else {
            continue;
        };
        // 真去问文件系统。早先用"名字里有没有点"猜（无扩展名算目录），猜错的代价不只是
        // 图标：对端按这个 `isDir` 决定"展开成树"还是"当成一个文件"，一旦把文件当成目录，
        // 展开就是一句 `Path is not a directory`（拖拽同样会被当成目录走）。
        let meta = tokio::fs::metadata(&s.path).await.ok();
        if meta.is_none() && !caller.is_local() {
            continue;
        }
        let is_dir = meta.as_ref().map(|m| m.is_dir()).unwrap_or(false);
        // 目录的大小要递归遍历，这里不给（对端设备页只是列清单）；文件的大小是现成的。
        let size = meta.as_ref().filter(|m| !m.is_dir()).map(|m| m.len());
        let item_count = if is_dir {
            count_children(&s.path).await
        } else {
            None
        };
        items.push(json!({
            "id": s.id,
            "name": s.name,
            "createdAt": s.created_at,
            "isDir": is_dir,
            "available": meta.is_some(),
            "allowWriteBack": access.allow_write_back,
            "size": size,
            "itemCount": item_count,
        }));
    }
    Json(json!({ "shares": items }))
}

/// 目录的直接子项数。**跳过 `.` 开头的项**：对端点开这个共享项时走的是 `/tree`，那里也只有
/// 这一条过滤（`routes_tree.rs`）—— 卡片上的数与展开后的行数对不上，用户会以为漏了东西。
///
/// 中途读错（权限、掉盘）或直接子项超过上限返回 `None`：少一个数比拖住整个 `/shares` 好。
const COUNT_CACHE_TTL: Duration = Duration::from_secs(5);

/// 单次计数最多扫描多少个可见子项；大目录直接按"无法给出准确数"处理。
const MAX_COUNT_SCAN: u64 = 50_000;

/// 短 TTL 计数缓存：设备页会反复拉 `/shares`，同一目录没必要每次都全量扫描。
/// 键是共享项路径；超过 256 项时顺手清掉过期项，避免长期运行积累。
static COUNT_CACHE: LazyLock<parking_lot::Mutex<HashMap<PathBuf, (Instant, Option<u64>)>>> =
    LazyLock::new(|| parking_lot::Mutex::new(HashMap::new()));

async fn count_children(path: &Path) -> Option<u64> {
    let key = path.to_path_buf();
    {
        let cache = COUNT_CACHE.lock();
        if let Some((at, value)) = cache.get(&key) {
            if at.elapsed() < COUNT_CACHE_TTL {
                return *value;
            }
        }
    }
    let scanned = scan_children(path).await;
    let mut cache = COUNT_CACHE.lock();
    if cache.len() >= 256 {
        cache.retain(|_, (at, _)| at.elapsed() < COUNT_CACHE_TTL);
    }
    cache.insert(key, (Instant::now(), scanned));
    scanned
}

async fn scan_children(path: &Path) -> Option<u64> {
    scan_children_limited(path, MAX_COUNT_SCAN).await
}

async fn scan_children_limited(path: &Path, limit: u64) -> Option<u64> {
    let mut read_dir = tokio::fs::read_dir(path).await.ok()?;
    let mut n = 0u64;
    loop {
        match read_dir.next_entry().await {
            Ok(Some(entry)) => {
                if !entry.file_name().to_string_lossy().starts_with('.') {
                    n += 1;
                    if n > limit {
                        return None;
                    }
                }
            }
            Ok(None) => return Some(n),
            Err(_) => return None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn count_children_ignores_dot_entries_and_aborts_over_the_scan_limit() {
        let dir = crate::test_support::TestDir::new("count");
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["a.txt", "b.txt", "c.txt", ".hidden"] {
            std::fs::write(dir.join(name), b"x").unwrap();
        }
        assert_eq!(scan_children_limited(&dir, 3).await, Some(3));
        assert_eq!(
            scan_children_limited(&dir, 2).await,
            None,
            "超过扫描上限要返回 None，不能把整棵大目录扫完"
        );
        assert_eq!(count_children(&dir).await, Some(3));

        // 5 秒缓存内新增文件不触发重新扫描（短 TTL，过后自然刷新）。
        std::fs::write(dir.join("d.txt"), b"x").unwrap();
        assert_eq!(
            count_children(&dir).await,
            Some(3),
            "同一路径在 TTL 内应命中缓存"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
