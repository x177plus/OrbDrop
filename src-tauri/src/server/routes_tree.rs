use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use axum::extract::{Extension, Query, State};
use axum::http::StatusCode;
use axum::response::Json;
use serde::Serialize;
use tracing::error;

use crate::server::auth::Caller;
use crate::state::AppState;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TreeEntry {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified: String,
}

#[derive(Debug, Serialize)]
pub struct TreeResponse {
    pub entries: Vec<TreeEntry>,
}

/// 列共享项内一层目录（`rel_path` 是共享项内相对路径，空串 = 根）。
///
/// `/tree` 路由与安卓的 `local_tree` 命令共用这一份实现：手机 release WebView 禁止
/// 明文 `http://127.0.0.1`（`usesCleartextTraffic=false`），页面里的 `fetch` 会直接报
/// `Failed to fetch`，所以移动端走 IPC，本机 HTTP 只留给桌面端与对端。
pub async fn list_entries(
    share_root: &Path,
    rel_path: &str,
    include_hidden: bool,
) -> Result<Vec<TreeEntry>, (StatusCode, String)> {
    if !crate::server::safe_relative_share_path(rel_path) {
        return Err((StatusCode::FORBIDDEN, "Path access denied".into()));
    }
    if !include_hidden && crate::server::share_path_has_hidden_component(rel_path) {
        return Err((StatusCode::NOT_FOUND, "Path not found".into()));
    }

    let target = if rel_path.is_empty() {
        share_root.to_path_buf()
    } else {
        share_root.join(rel_path)
    };

    // Path traversal guard: canonicalize and ensure it starts with share_root
    let canonical_target = tokio::fs::canonicalize(&target).await.map_err(|e| {
        error!("Failed to canonicalize {target:?}: {e}");
        (StatusCode::FORBIDDEN, "Path access denied".into())
    })?;

    let canonical_root = tokio::fs::canonicalize(share_root).await.map_err(|e| {
        error!("Failed to canonicalize root {share_root:?}: {e}");
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "Failed to resolve share root".into(),
        )
    })?;

    if !canonical_target.starts_with(&canonical_root) {
        return Err((StatusCode::FORBIDDEN, "Path traversal denied".into()));
    }

    let is_dir = tokio::fs::metadata(&canonical_target)
        .await
        .map(|m| m.is_dir())
        .unwrap_or(false);
    if !is_dir {
        return Err((StatusCode::BAD_REQUEST, "Path is not a directory".into()));
    }

    let mut entries = Vec::new();
    let mut read_dir = tokio::fs::read_dir(&canonical_target)
        .await
        .map_err(|e| (StatusCode::FORBIDDEN, format!("无权访问: {e}")))?;

    while let Some(entry) = read_dir.next_entry().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Read error: {e}"),
        )
    })? {
        if let Ok(metadata) = entry.metadata().await {
            let is_dir = metadata.is_dir();
            let name = entry.file_name().to_string_lossy().to_string();

            // 内部临时文件永远不列；隐藏项（点开头）默认与 UI 一样不出现，共享方显式开了
            // 「包含隐藏文件」才列入。
            if crate::server::is_internal_temp_component(&name)
                || (!include_hidden && crate::server::is_hidden_component(&name))
            {
                continue;
            }

            let modified = metadata
                .modified()
                .ok()
                .and_then(|t| {
                    let duration = t.duration_since(std::time::UNIX_EPOCH).ok()?;
                    let secs = duration.as_secs() as i64;
                    Some(chrono::DateTime::from_timestamp(secs, 0)?.to_rfc3339())
                })
                .unwrap_or_default();

            if entries.len() >= crate::server::MAX_DIR_LIST_ENTRIES {
                return Err((
                    StatusCode::INSUFFICIENT_STORAGE,
                    format!(
                        "目录条目超过上限 {} 项，请进入子目录浏览",
                        crate::server::MAX_DIR_LIST_ENTRIES
                    ),
                ));
            }
            entries.push(TreeEntry {
                name,
                is_dir,
                size: metadata.len(),
                modified,
            });
        }
    }

    // Sort: directories first, then by name
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });

    Ok(entries)
}

/// GET /tree?share=<id>&path=<relative_path>
///
/// Returns a one-level directory listing for the given share and path.
pub async fn tree_handler(
    State(state): State<Arc<AppState>>,
    Extension(caller): Extension<Caller>,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Json<TreeResponse>, (StatusCode, String)> {
    let share_id = params.get("share").ok_or_else(|| {
        (
            StatusCode::BAD_REQUEST,
            "Missing 'share' query parameter".into(),
        )
    })?;
    let rel_path = params.get("path").map(|s| s.as_str()).unwrap_or("");

    // 不可见与不存在都回 404：不向对端泄露「本机有这么个共享项」。
    let share = {
        let config = state.config.lock();
        config
            .shares
            .iter()
            .find(|s| s.id == *share_id && caller.sees_share(&state, s))
            .cloned()
            .ok_or_else(|| {
                (
                    StatusCode::NOT_FOUND,
                    format!("Share '{}' not found", share_id),
                )
            })?
    };
    let Some(access) = caller.access_to(&state, &share) else {
        return Err((
            StatusCode::NOT_FOUND,
            format!("Share '{}' not found", share_id),
        ));
    };
    // 语法非法（`..`、绝对路径等）是明确的 403；隐藏/内部临时路径才按“不存在”回 404。
    if !crate::server::safe_relative_share_path(rel_path) {
        return Err((StatusCode::FORBIDDEN, "Path access denied".into()));
    }
    if !crate::server::share_rel_path_visible(rel_path, access.include_hidden) {
        return Err((StatusCode::NOT_FOUND, "Path not found".into()));
    }

    let entries = list_entries(&share.path, rel_path, access.include_hidden).await?;
    Ok(Json(TreeResponse { entries }))
}
