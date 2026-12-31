use std::collections::HashMap;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Extension, Query, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use tokio::io::{AsyncReadExt, AsyncSeekExt, SeekFrom};
use tokio_util::io::ReaderStream;
use tracing::error;

use crate::server::auth::Caller;
use crate::state::AppState;

/// GET /file?share=<id>&path=<relative_path>&offset=<u64>&len=<u64>
///
/// Streams file bytes. `offset` seeks into the file (default 0),
/// `len` caps the number of bytes returned (default: to EOF).
/// Supports partial reads for F-60 Range-style access.
pub async fn file_handler(
    State(state): State<Arc<AppState>>,
    Extension(caller): Extension<Caller>,
    Query(params): Query<HashMap<String, String>>,
) -> Result<impl IntoResponse, (StatusCode, String)> {
    let share_id = params
        .get("share")
        .ok_or_else(|| (StatusCode::BAD_REQUEST, "Missing 'share' parameter".into()))?;
    let rel_path = params
        .get("path")
        .ok_or_else(|| (StatusCode::BAD_REQUEST, "Missing 'path' parameter".into()))?;

    let offset = params
        .get("offset")
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0);

    let len = params.get("len").and_then(|v| v.parse::<u64>().ok());

    let share = {
        let config = state.config.lock();
        config
            .shares
            .iter()
            // 不可见与不存在都回 404：不向对端泄露「本机有这么个共享项」。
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

    // 先校验再 `join`：Windows 上绝对/UNC 路径会让 `join` 清空共享项基址，`canonicalize`
    // 会真的去打开那个网络路径（SMB 认证），然后才轮到前缀检查。
    if !crate::server::safe_relative_share_path(rel_path) {
        return Err((StatusCode::FORBIDDEN, "Path access denied".into()));
    }
    if !crate::server::share_rel_path_visible(rel_path, access.include_hidden) {
        return Err((StatusCode::NOT_FOUND, "Path not found".into()));
    }
    let share_root = share.path;

    // 空 `path` = 共享项根自身。**不能**写成 `share_root.join("")`：那样会带上结尾分隔符
    // （`F:\x\a.txt\`），`canonicalize` 对文件立刻报 `ERROR_INVALID_NAME`(os 267) → 本 handler
    // 回 403，对端看到的就是"起拖成功、落下报未指定的错误、文件始终不出现"（拖的正是
    // "共享项根就是一个文件"这一类）。`/stat`、`/tree` 都有这条空路径判断，只有这里漏了。
    let target = if rel_path.is_empty() {
        share_root.clone()
    } else {
        share_root.join(rel_path)
    };

    // Path traversal guard: canonicalize and ensure it stays under the share root.
    let canonical_target = tokio::fs::canonicalize(&target).await.map_err(|e| {
        error!("Failed to canonicalize {target:?}: {e}");
        (StatusCode::FORBIDDEN, "Path access denied".into())
    })?;
    let canonical_root = tokio::fs::canonicalize(&share_root).await.map_err(|_| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "Failed to resolve share root".into(),
        )
    })?;

    if !canonical_target.starts_with(&canonical_root) {
        return Err((StatusCode::FORBIDDEN, "Path traversal denied".into()));
    }

    let is_file = tokio::fs::metadata(&canonical_target)
        .await
        .map(|m| m.is_file())
        .unwrap_or(false);
    if !is_file {
        return Err((StatusCode::BAD_REQUEST, "Path is not a file".into()));
    }

    let mut file = tokio::fs::File::open(&canonical_target)
        .await
        .map_err(|e| (StatusCode::NOT_FOUND, format!("File not found: {e}")))?;

    let file_size = file
        .metadata()
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to read metadata: {e}"),
            )
        })?
        .len();

    if offset > 0 {
        file.seek(SeekFrom::Start(offset)).await.map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Seek failed: {e}"),
            )
        })?;
    }

    // 越过 EOF 的 offset 必须明确报错，不能回 200 + 0 字节：客户端把“空包”当 EOF，
    // 会把手里那份前缀原子改名成最终文件 —— 对端文件在传输中变小/被替换时，用户就得到
    // 一份“长度短了但界面显示成功”的截断下载。`offset == file_size` 仍是合法 EOF。
    if offset > file_size {
        return Err((
            StatusCode::RANGE_NOT_SATISFIABLE,
            format!("offset {offset} 超过文件大小 {file_size}（文件可能已变化）"),
        ));
    }
    let remaining = file_size.saturating_sub(offset);
    let read_len = len.map(|l| l.min(remaining)).unwrap_or(remaining);

    let limited = file.take(read_len);
    // 帧容量只影响**分帧大小**，不影响返回的字节总数，也不动"短读 = 到末尾"那条判据：
    // 对端（含 CFAPI 镜像水合那条路）一次 `len` 要多少还是拿多少。
    let stream = ReaderStream::with_capacity(limited, crate::net::STREAM_CHUNK);
    Ok(Body::from_stream(stream))
}

/// `DELETE /entry?share=<id>&path=<relative_path>` —— 删除共享项里的一个**文件或目录**。
///
/// 文件直接删，目录递归删；共享项根一律拒绝。根是用户整项共享的落点，误点一次会丢掉
/// 整棵树，根级操作仍只由共享项设备的界面负责。
///
/// 删除前与 `/dav` 一样先登记短时归属：watcher 在 300ms 内看到 `deleted`，命中归属表
/// 才会把这条更新记录写成**调用方设备**，否则会误记成共享项设备自己。
pub async fn delete_entry_handler(
    State(state): State<Arc<AppState>>,
    Extension(caller): Extension<Caller>,
    Query(params): Query<HashMap<String, String>>,
) -> Result<StatusCode, (StatusCode, String)> {
    let share_id = params.get("share").ok_or_else(|| {
        (
            StatusCode::BAD_REQUEST,
            "Missing 'share' query parameter".into(),
        )
    })?;
    let rel_path = params.get("path").map(|s| s.as_str()).unwrap_or("");
    let rel_path = crate::server::normalized_share_path(rel_path);
    delete_entry_impl(&state, &caller, share_id, &rel_path).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /entry` 的实现（handler 解参数，测试直接驱动这一段）。
pub(crate) async fn delete_entry_impl(
    state: &Arc<AppState>,
    caller: &Caller,
    share_id: &str,
    rel_path: &str,
) -> Result<(), (StatusCode, String)> {
    if rel_path.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "不能删除共享项根".into()));
    }
    if !crate::server::safe_relative_share_path(rel_path) {
        return Err((StatusCode::FORBIDDEN, "Path access denied".into()));
    }

    // 不可见与不存在都回 404：不向对端泄露「本机有这么个共享项」。
    let share = {
        let config = state.config.lock();
        config
            .shares
            .iter()
            .find(|s| s.id == share_id && caller.sees_share(state, s))
            .cloned()
            .ok_or_else(|| {
                (
                    StatusCode::NOT_FOUND,
                    format!("Share '{share_id}' not found"),
                )
            })?
    };
    let Some(access) = caller.access_to(state, &share) else {
        return Err((
            StatusCode::NOT_FOUND,
            format!("Share '{share_id}' not found"),
        ));
    };
    if !crate::server::share_rel_path_visible(rel_path, access.include_hidden) {
        return Err((StatusCode::NOT_FOUND, "路径不存在".to_string()));
    }
    if !access.allow_write_back {
        return Err((StatusCode::FORBIDDEN, "共享项为只读，已关闭写回".to_string()));
    }
    let share_root = share.path;

    let root = tokio::fs::canonicalize(&share_root).await.map_err(|_| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "无法解析共享项根目录".to_string(),
        )
    })?;
    let target = root.join(rel_path);
    // 只 canonicalize **父目录**：目标本身若是符号链接（甚至指向共享根外），删除它的
    // 语义是删链接本身、不跟随目标；旧写法 canonicalize 目标会把这种坏链接判 403，
    // 导致远程永远清不掉它。父目录必须在共享根内，仍能挡住 `link/../outside` 一类逃逸。
    let parent = target
        .parent()
        .ok_or_else(|| (StatusCode::BAD_REQUEST, "路径不合法".to_string()))?;
    let parent_canon = tokio::fs::canonicalize(parent)
        .await
        .map_err(|_| (StatusCode::NOT_FOUND, "路径不存在".to_string()))?;
    if !parent_canon.starts_with(&root) {
        return Err((StatusCode::FORBIDDEN, "Path traversal denied".into()));
    }
    let file_name = target
        .file_name()
        .ok_or_else(|| (StatusCode::BAD_REQUEST, "路径不合法".to_string()))?;
    let target = parent_canon.join(file_name);
    // 检查/删除的是**这一条路径本身**（符号链接删链接，不删目标）。
    let meta = tokio::fs::symlink_metadata(&target)
        .await
        .map_err(|e| (StatusCode::NOT_FOUND, format!("读取元数据失败: {e}")))?;
    let is_dir = meta.is_dir();

    crate::server::routes_dav::attribute_peer(state, caller, share_id, rel_path);
    // 破坏性删除前先留快照（对端 `delete` 来源）；回收站 I/O 异常会阻断这次删除。
    match crate::server::routes_dav::trash_snapshot(
        state, caller, share_id, rel_path, &target, "delete", "delete", true,
    )? {
        crate::share::trash::SnapshotOutcome::Taken { moved: true, .. } => {
            return Ok(());
        }
        _ => {}
    }
    let removed = if is_dir {
        tokio::fs::remove_dir_all(&target).await
    } else {
        match tokio::fs::remove_file(&target).await {
            // Windows 上目录符号链接要经 RemoveDirectory 删链接本身；`remove_file` 可能
            // 回 ERROR_ACCESS_DENIED，此时退回 `remove_dir`（只删链接，不会递归目标）。
            Err(_) if meta.file_type().is_symlink() => tokio::fs::remove_dir(&target).await,
            other => other,
        }
    };
    removed.map_err(|e| (StatusCode::FORBIDDEN, format!("删除失败: {e}")))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ShareItem;

    /// 共享项根**就是一个文件**时，空 `path` 必须当"根自身"。
    ///
    /// 回归的是这条链：`share_root.join("")` 会带上结尾分隔符（`F:\x\a.txt\`），
    /// `canonicalize` 对文件报 `ERROR_INVALID_NAME`(os 267) → 本 handler 回 403。
    /// 拖拽下载拖的正是"共享项根就是一个文件"这一类（`path` 为空），于是对端表现为
    /// 起拖成功、落下报"未指定的错误"、文件始终不出现。
    #[tokio::test]
    async fn file_root_share_is_served_with_an_empty_path() {
        let dir = crate::test_support::TestDir::new("file_test");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("single.txt");
        std::fs::write(&file, b"hello from a file share").unwrap();

        let mut config = crate::config::test_config();
        let share = ShareItem::new(file.clone()); // 共享项根指向一个文件
        let share_id = share.id.clone();
        config.shares.push(share);
        let state = Arc::new(AppState::new(config, dir.join("config.toml")));
        let port = crate::server::start_server_loopback(state.clone(), 4070)
            .await
            .expect("起服务");

        let resp = reqwest::Client::new()
            .get(format!("http://127.0.0.1:{port}/file"))
            .query(&[("share", share_id.as_str()), ("path", ""), ("offset", "0")])
            .send()
            .await
            .expect("请求");
        assert_eq!(
            resp.status(),
            reqwest::StatusCode::OK,
            "空 path 要落到共享项根自身，不能 403"
        );
        assert_eq!(
            resp.bytes().await.unwrap().as_ref(),
            b"hello from a file share"
        );

        crate::server::stop_server(&state).await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 「删除」支持文件与目录（目录递归），但共享项根（含 `./` 归一后的根）与越界路径
    /// 一律拒绝，且被拒时磁盘上的东西一个都不动。
    #[tokio::test]
    async fn delete_entry_removes_files_and_directories_inside_the_share() {
        let dir = crate::test_support::TestDir::new("delete_test");
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("hello.txt"), b"hello").unwrap();
        std::fs::write(dir.join("sub").join("inner.txt"), b"inner").unwrap();

        let mut config = crate::config::test_config();
        let share = ShareItem::new(dir.pathbuf());
        let share_id = share.id.clone();
        config.shares.push(share);
        let state = Arc::new(AppState::new(config, dir.join("config.toml")));
        let port = crate::server::start_server_loopback(state.clone(), 4095)
            .await
            .expect("起服务");
        let client = reqwest::Client::new();
        let url = format!("http://127.0.0.1:{port}/entry");

        let resp = client
            .delete(url.as_str())
            .query(&[("share", share_id.as_str()), ("path", "hello.txt")])
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::NO_CONTENT);
        assert!(!dir.join("hello.txt").exists(), "文件应该真的被删掉");

        // 目录：整棵子树递归删除。
        let resp = client
            .delete(url.as_str())
            .query(&[("share", share_id.as_str()), ("path", "sub")])
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::NO_CONTENT);
        assert!(!dir.join("sub").exists(), "目录应该真的被删掉");

        // 共享项根：空 path 与 `./` 都不能落到根自身。
        for path in ["", "./"] {
            let resp = client
                .delete(url.as_str())
                .query(&[("share", share_id.as_str()), ("path", path)])
                .send()
                .await
                .unwrap();
            assert_eq!(
                resp.status(),
                reqwest::StatusCode::BAD_REQUEST,
                "path={path:?} 不该删共享项根"
            );
        }
        assert!(dir.exists(), "共享项根目录必须还在");

        let resp = client
            .delete(url.as_str())
            .query(&[("share", share_id.as_str()), ("path", "../outside.txt")])
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::FORBIDDEN);

        crate::server::stop_server(&state).await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 只读共享项：对端 DELETE /entry 被 403 拒绝，文件保留；本机回环仍可删除。
    #[tokio::test]
    async fn readonly_share_blocks_remote_delete_entry() {
        let dir = crate::test_support::TestDir::new("readonly_entry");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("keep.txt"), b"keep").unwrap();

        let mut config = crate::config::test_config();
        let mut share = ShareItem::new(dir.pathbuf());
        let share_id = share.id.clone();
        share.broadcast_enabled = true;
        share.allow_write_back = false;
        config.shares.push(share);
        let state = Arc::new(AppState::new(config, dir.join("config.toml")));
        let (tx, _rx) = tokio::sync::mpsc::channel::<crate::ws::events::WsEvent>(8);
        state.ws.register("peer-ro", tx);

        let params = HashMap::from([
            ("share".to_string(), share_id.clone()),
            ("path".to_string(), "keep.txt".to_string()),
        ]);
        let res = delete_entry_handler(
            State(state.clone()),
            Extension(Caller::Peer("peer-ro".into())),
            Query(params.clone()),
        )
        .await;
        assert_eq!(
            res.unwrap_err().0,
            StatusCode::FORBIDDEN,
            "只读共享项必须拒绝对端删除"
        );
        assert!(dir.join("keep.txt").exists());

        let res = delete_entry_handler(
            State(state.clone()),
            Extension(Caller::Local),
            Query(params),
        )
        .await;
        assert_eq!(res.unwrap(), StatusCode::NO_CONTENT, "本机仍可删除");
        assert!(!dir.join("keep.txt").exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 隐藏项默认不出现在 /tree、/file、/stat，也不能被 DELETE；
    /// 共享方显式打开 include_hidden 后同一批路径才可用（共享根自身不受影响）。
    #[tokio::test]
    async fn hidden_entries_are_denied_until_share_opt_in() {
        let dir = crate::test_support::TestDir::new("hidden_file");
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        std::fs::write(dir.join(".env"), b"SECRET=1").unwrap();
        std::fs::write(dir.join(".git").join("config"), b"[core]").unwrap();
        std::fs::write(dir.join("visible.txt"), b"ok").unwrap();

        let mut config = crate::config::test_config();
        let share = ShareItem::new(dir.pathbuf());
        let share_id = share.id.clone();
        config.shares.push(share);
        let state = Arc::new(AppState::new(config, dir.join("config.toml")));
        let port = crate::server::start_server_loopback(state.clone(), 4131)
            .await
            .expect("起服务");
        let client = reqwest::Client::new();
        let base = format!("http://127.0.0.1:{port}");

        for endpoint in ["file", "stat"] {
            let resp = client
                .get(format!("{base}/{endpoint}"))
                .query(&[("share", share_id.as_str()), ("path", ".env")])
                .send()
                .await
                .unwrap();
            assert_eq!(
                resp.status(),
                reqwest::StatusCode::NOT_FOUND,
                "/{endpoint} 默认不能访问隐藏文件"
            );
        }

        let resp = client
            .get(format!("{base}/tree"))
            .query(&[("share", share_id.as_str()), ("path", "")])
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::OK);
        let json: serde_json::Value = resp.json().await.unwrap();
        let names: Vec<&str> = json["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|e| e["name"].as_str())
            .collect();
        assert!(names.contains(&"visible.txt"));
        assert!(!names.contains(&".env"));
        assert!(!names.contains(&".git"));

        let resp = client
            .delete(format!("{base}/entry"))
            .query(&[("share", share_id.as_str()), ("path", ".env")])
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::NOT_FOUND);
        assert!(dir.join(".env").exists());

        state.config.lock().shares[0].include_hidden = true;
        let resp = client
            .get(format!("{base}/file"))
            .query(&[("share", share_id.as_str()), ("path", ".env")])
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::OK);
        assert_eq!(resp.bytes().await.unwrap().as_ref(), b"SECRET=1");
        let resp = client
            .get(format!("{base}/tree"))
            .query(&[("share", share_id.as_str()), ("path", "")])
            .send()
            .await
            .unwrap();
        let json: serde_json::Value = resp.json().await.unwrap();
        let names: Vec<&str> = json["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|e| e["name"].as_str())
            .collect();
        assert!(names.contains(&".env") && names.contains(&".git"));

        crate::server::stop_server(&state).await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 按设备授权：范围外设备不可见；范围内设备各用各的「可写 / 含隐藏」；
    /// `/shares` 返回的 `allowWriteBack` 也按调用方计算。
    #[tokio::test]
    async fn scoped_share_applies_per_device_permissions() {
        let dir = crate::test_support::TestDir::new("scoped_file");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(".env"), b"SECRET=1").unwrap();
        std::fs::write(dir.join("a.txt"), b"ok").unwrap();

        let mut config = crate::config::test_config();
        let mut share = ShareItem::new(dir.pathbuf());
        share.broadcast_enabled = true;
        // 共享项级默认是「不含隐藏 / 可写」，但指定设备模式下只看每台设备自己的授权。
        share.include_hidden = false;
        share.allow_write_back = true;
        share.peer_access = Some(vec![
            crate::config::SharePeerGrant {
                peer_id: "peer-full".into(),
                allow_write_back: true,
                include_hidden: true,
            },
            crate::config::SharePeerGrant {
                peer_id: "peer-ro".into(),
                allow_write_back: false,
                include_hidden: false,
            },
        ]);
        let share_id = share.id.clone();
        config.shares.push(share);
        let state = Arc::new(AppState::new(config, dir.join("config.toml")));
        for peer in ["peer-full", "peer-ro"] {
            let (tx, _rx) = tokio::sync::mpsc::channel::<crate::ws::events::WsEvent>(8);
            state.ws.register(peer, tx);
        }

        let query = |path: &str| {
            Query(HashMap::from([
                ("share".to_string(), share_id.clone()),
                ("path".to_string(), path.to_string()),
            ]))
        };

        // 不在共享范围里的设备（即使已登记长连接）看不到任何东西。
        let (tx_stranger, _rx_stranger) = tokio::sync::mpsc::channel::<crate::ws::events::WsEvent>(8);
        state.ws.register("peer-stranger", tx_stranger);
        let res = file_handler(
            State(state.clone()),
            Extension(Caller::Peer("peer-stranger".into())),
            query(".env"),
        )
        .await;
        assert_eq!(res.err().unwrap().0, StatusCode::NOT_FOUND);
        let res = file_handler(
            State(state.clone()),
            Extension(Caller::Peer("peer-stranger".into())),
            query("a.txt"),
        )
        .await;
        assert_eq!(res.err().unwrap().0, StatusCode::NOT_FOUND);

        // 开「含隐藏」的设备能读隐藏文件；没开的设备读不到（即使共享项级默认也关着）。
        let res = file_handler(
            State(state.clone()),
            Extension(Caller::Peer("peer-full".into())),
            query(".env"),
        )
        .await;
        assert!(res.is_ok(), "授予含隐藏的设备应能读隐藏文件");
        let res = file_handler(
            State(state.clone()),
            Extension(Caller::Peer("peer-ro".into())),
            query(".env"),
        )
        .await;
        assert_eq!(
            res.err().unwrap().0,
            StatusCode::NOT_FOUND,
            "未授予含隐藏的设备不能读隐藏文件"
        );

        // 只读设备：可读普通文件，删除被 403 拒绝；可写设备删除成功。
        let res = file_handler(
            State(state.clone()),
            Extension(Caller::Peer("peer-ro".into())),
            query("a.txt"),
        )
        .await;
        assert!(res.is_ok(), "只读设备仍可浏览下载");
        let res = delete_entry_handler(
            State(state.clone()),
            Extension(Caller::Peer("peer-ro".into())),
            query("a.txt"),
        )
        .await;
        assert_eq!(res.err().unwrap().0, StatusCode::FORBIDDEN);
        assert!(dir.join("a.txt").exists());
        let res = delete_entry_handler(
            State(state.clone()),
            Extension(Caller::Peer("peer-full".into())),
            query("a.txt"),
        )
        .await;
        assert_eq!(res.unwrap(), StatusCode::NO_CONTENT, "可写设备能删除");
        assert!(!dir.join("a.txt").exists());

        // /shares 的 allowWriteBack 跟着调用方走。
        let ro = crate::server::routes_shares::shares_handler(
            State(state.clone()),
            Extension(Caller::Peer("peer-ro".into())),
        )
        .await
        .0;
        assert_eq!(ro["shares"][0]["allowWriteBack"], false);
        let full = crate::server::routes_shares::shares_handler(
            State(state.clone()),
            Extension(Caller::Peer("peer-full".into())),
        )
        .await
        .0;
        assert_eq!(full["shares"][0]["allowWriteBack"], true);
        let stranger = crate::server::routes_shares::shares_handler(
            State(state.clone()),
            Extension(Caller::Peer("peer-stranger".into())),
        )
        .await
        .0;
        assert!(
            stranger["shares"].as_array().unwrap().is_empty(),
            "范围外设备的 /shares 里不能出现该共享项"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn delete_entry_snapshots_removed_files_and_dirs_to_trash() {
        let dir = crate::test_support::TestDir::new("delete_trash_test");
        let share_root = dir.join("share");
        std::fs::create_dir_all(share_root.join("sub")).unwrap();
        std::fs::write(share_root.join("a.txt"), b"content").unwrap();
        std::fs::write(share_root.join("sub").join("inner.txt"), b"inner").unwrap();

        let mut config = crate::config::test_config();
        let share = ShareItem::new(share_root.clone());
        let share_id = share.id.clone();
        config.shares.push(share);
        let state = Arc::new(AppState::new(config, dir.join("config.toml")));

        delete_entry_impl(&state, &Caller::Local, &share_id, "a.txt")
            .await
            .unwrap();
        assert!(!share_root.join("a.txt").exists());
        delete_entry_impl(&state, &Caller::Local, &share_id, "sub")
            .await
            .unwrap();
        assert!(!share_root.join("sub").exists());

        let limits = crate::share::trash::TrashLimits::from_config(&state.config.lock());
        let filter = crate::share::trash::TrashFilter {
            share_id: Some(share_id.clone()),
            rel_path: None,
        };
        let (entries, bytes, count) = state
            .trash
            .list(&filter, &limits, crate::chat::now_ms() as i64);
        assert_eq!(count, 2, "文件与目录各算 1 条");
        assert_eq!(bytes, 12, "目录内部文件字节计入总容量");
        assert!(entries
            .iter()
            .any(|e| e.rel_path == "a.txt" && !e.is_dir && e.op == "delete"));
        assert!(entries
            .iter()
            .any(|e| e.rel_path == "sub" && e.is_dir && e.file_count == 1));
    }

    #[tokio::test]
    async fn peer_delete_entry_snapshots_with_delete_source_and_actor() {
        let dir = crate::test_support::TestDir::new("peer_delete_trash_test");
        let share_root = dir.join("share");
        std::fs::create_dir_all(&share_root).unwrap();
        std::fs::write(share_root.join("remote.txt"), b"remote content").unwrap();

        let mut config = crate::config::test_config();
        let mut share = ShareItem::new(share_root.clone());
        share.broadcast_enabled = true;
        let share_id = share.id.clone();
        config.shares.push(share);
        let state = Arc::new(AppState::new(config, dir.join("config.toml")));
        let (tx, _rx) = tokio::sync::mpsc::channel(8);
        state.ws.register("peer-del", tx);

        delete_entry_impl(&state, &Caller::Peer("peer-del".into()), &share_id, "remote.txt")
            .await
            .unwrap();
        assert!(!share_root.join("remote.txt").exists());
        let limits = crate::share::trash::TrashLimits::from_config(&state.config.lock());
        let filter = crate::share::trash::TrashFilter {
            share_id: Some(share_id.clone()),
            rel_path: Some("remote.txt".into()),
        };
        let (entries, _, _) = state
            .trash
            .list(&filter, &limits, crate::chat::now_ms() as i64);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].op, "delete");
        assert_eq!(entries[0].source, "delete");
        assert_eq!(entries[0].actor_id, "peer-del");
        assert_eq!(entries[0].size, b"remote content".len() as u64);
    }
}
