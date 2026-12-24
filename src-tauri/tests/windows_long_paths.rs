//! N-03：Windows 极端长路径（总长 > MAX_PATH）的链路验收。
//!
//! 覆盖共享面的读（`/tree`、`/stat`、`/file`）、WebDAV 读写/列目录/移动/删除、上传落点解析与
//! 建目录、发送侧长路径清单、写回快照复制。Rust `std::fs` 会自行加扩展前缀；真正容易漏的是
//! 自己拼路径、直接调 Win32 API（CFAPI）或把 canonical 路径和普通路径混比的几处。
//! 只在本机 Windows 上跑（`#![cfg(windows)]`）。

#![cfg(windows)]

use std::sync::Arc;

use orbdrop_lib::config::ShareItem;
use orbdrop_lib::state::AppState;
use orbdrop_lib::transfer::{create_dirs_within, ensure_upload_dir, manifest_for_paths, UploadDest};

mod common;
use common::TestDir;

fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind ephemeral");
    listener.local_addr().expect("local_addr").port()
}

fn long_rel_dir() -> String {
    let mut parts = Vec::new();
    for i in 0..12 {
        parts.push(format!("segment-{i:02}-abcdefghij"));
    }
    parts.push("中文 目录".to_string());
    parts.join("/")
}

fn escaped_segments(rel: &str) -> String {
    rel.split('/')
        .map(|part| {
            let mut out = String::new();
            for b in part.bytes() {
                if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
                    out.push(b as char);
                } else {
                    out.push_str(&format!("%{b:02X}"));
                }
            }
            out
        })
        .collect::<Vec<_>>()
        .join("/")
}

async fn start(state: Arc<AppState>) -> u16 {
    let port = free_port();
    orbdrop_lib::server::start_server_loopback(state, port)
        .await
        .expect("start loopback server")
}

fn dav_method(method: &'static str) -> reqwest::Method {
    reqwest::Method::from_bytes(method.as_bytes()).expect("valid method")
}

#[tokio::test]
async fn windows_long_paths_work_across_tree_file_dav_upload_and_writeback() {
    common::isolate_data_dir();
    let root = TestDir::new("long");
    let data_dir = TestDir::new("long_data");

    let rel_dir = long_rel_dir();
    let rel_file = format!("{rel_dir}/leaf.txt");
    let deep_dir = root.join(rel_dir.replace('/', std::path::MAIN_SEPARATOR_STR));
    let deep_file = deep_dir.join("leaf.txt");
    assert!(
        deep_file.as_os_str().len() > 300,
        "用例路径必须真的超过 MAX_PATH：{} 字符",
        deep_file.as_os_str().len()
    );
    std::fs::create_dir_all(&deep_dir).expect("std::fs 应能创建超长目录");
    std::fs::write(&deep_file, b"hello from a very long path").expect("std::fs 应能写入超长路径文件");

    let mut config = orbdrop_lib::config::test_config();
    config.port = 0;
    config.bc_exe_path = None;
    let share = ShareItem::new(root.pathbuf());
    let share_id = share.id.clone();
    config.shares.push(share);
    config.shares[0].broadcast_enabled = true;
    config.shares[0].allow_write_back = true;
    let config_path = data_dir.join("config.toml");
    let state = Arc::new(AppState::new(config, config_path));
    let port = start(state.clone()).await;
    let base = format!("http://127.0.0.1:{port}");
    let client = reqwest::Client::new();

    // /tree：列超长目录
    let resp = client
        .get(format!("{base}/tree"))
        .query(&[("share", share_id.as_str()), ("path", rel_dir.as_str())])
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let body: serde_json::Value = resp.json().await.unwrap();
    assert!(
        body["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["name"] == "leaf.txt"),
        "超长目录应列出 leaf.txt：{body}"
    );

    // /stat + /file：读超长路径文件
    let resp = client
        .get(format!("{base}/stat"))
        .query(&[("share", share_id.as_str()), ("path", rel_file.as_str())])
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let stat: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(stat["isDir"], false);
    assert_eq!(stat["name"], "leaf.txt");

    let resp = client
        .get(format!("{base}/file"))
        .query(&[("share", share_id.as_str()), ("path", rel_file.as_str())])
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    assert_eq!(resp.bytes().await.unwrap().as_ref(), b"hello from a very long path");

    // DAV：PROPFIND 列超长目录
    let dav_dir = format!(
        "{base}/dav/{share_id}/{}",
        escaped_segments(&rel_dir)
    );
    let resp = client
        .request(dav_method("PROPFIND"), &dav_dir)
        .header("Depth", "1")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::MULTI_STATUS);
    let xml = resp.text().await.unwrap();
    assert!(xml.contains("leaf.txt"), "PROPFIND 应列出 leaf.txt");

    // DAV：PUT 到超长路径（已存在的深层目录下新建文件），再 GET、MOVE、DELETE
    let new_rel = format!("{rel_dir}/dav-new.txt");
    let dav_new = format!("{base}/dav/{share_id}/{}", escaped_segments(&new_rel));
    let resp = client
        .put(&dav_new)
        .body("dav payload on long path")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::CREATED, "DAV PUT 长路径应成功");
    let resp = client.get(&dav_new).send().await.unwrap();
    assert_eq!(resp.text().await.unwrap(), "dav payload on long path");

    let moved_rel = format!("{rel_dir}/dav-moved.txt");
    let dav_moved = format!("{base}/dav/{share_id}/{}", escaped_segments(&moved_rel));
    let resp = client
        .request(dav_method("MOVE"), &dav_new)
        .header("Destination", &dav_moved)
        .header("Overwrite", "T")
        .send()
        .await
        .unwrap();
    assert!(
        resp.status().is_success(),
        "DAV MOVE 长路径失败: {}",
        resp.status()
    );
    assert!(deep_dir.join("dav-moved.txt").exists());
    assert!(!deep_dir.join("dav-new.txt").exists());

    let resp = client.delete(&dav_moved).send().await.unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::NO_CONTENT);
    assert!(!deep_dir.join("dav-moved.txt").exists());

    // 上传落点解析 + 逐段建目录（不跟随链接）
    let upload_dest = UploadDest {
        share_id: share_id.clone(),
        path: rel_dir.clone(),
        share_name: "长路径共享".into(),
        silent: true,
        base_rev: None,
        expect_path: None,
    };
    let ensured = ensure_upload_dir(&state, &upload_dest, "peer-test").expect("超长上传目录应可解析");
    assert!(ensured.is_dir());
    let upload_new_abs = ensured.join("upload-sub").join("nested").join("sub");
    create_dirs_within(&ensured, &upload_new_abs).expect("超长上传目录应可逐段创建");
    assert!(upload_new_abs.is_dir());

    // 发送侧：长路径源文件进清单
    let manifest = manifest_for_paths(&[deep_file.clone()])
        .await
        .expect("长路径源应能建立发送清单");
    assert_eq!(manifest.files.len(), 1);
    assert_eq!(manifest.files[0].path, "leaf.txt");
    assert_eq!(manifest.files[0].size, 27);

    // 写回快照/待写回复制共用 copy_plain：验证长路径读写。
    let copy_dest = deep_dir.join("copied.txt");
    orbdrop_lib::mirror::writeback::copy_plain(&deep_file, &copy_dest).expect("长路径复制");
    assert_eq!(std::fs::read(&copy_dest).unwrap(), b"hello from a very long path");

    // 删除一个超长路径目录，确认清理链路也支持
    let mut delete_dir = root.pathbuf();
    for part in long_rel_dir().split('/') {
        delete_dir.push(part);
    }
    assert!(delete_dir.exists());
    std::fs::remove_dir_all(&delete_dir).unwrap();
    assert!(!delete_dir.exists());

    orbdrop_lib::server::stop_server(&state).await;
}
