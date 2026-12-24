//! CFAPI 目录按需填充的批量占位符回归（Microsoft Q&A 6057324）。
//!
//! Windows 的批量占位符创建路径有已知缺陷：一次提交多个 `CF_PLACEHOLDER_CREATE_INFO`
//! 时，接口和每个条目的 `Result` 都返回 S_OK，但部分占位符后续访问会报
//! `ERROR_CLOUD_FILE_METADATA_CORRUPT`（363 / 0x8007016B）。本测试构造一批
//! “可压缩身份 + 不可压缩身份”交替的目录项，通过真实资源管理器复制引擎
//! （`IFileOperation`）整目录复制：`FETCH_PLACEHOLDERS` 必须把整层完整、可读地交出来。
//!
//! 该缺陷与条目顺序/身份内容有关（见报告：先可压缩、后不可压缩的同长度身份最容易复现），
//! 所以这里刻意让身份 JSON 中的路径部分一半是重复字符、一半是高熵随机字符。

#![cfg(windows)]

use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use orbdrop_lib::config::{Config, PeerDevice, ShareItem};
use orbdrop_lib::credential;
use orbdrop_lib::mirror::{self, MirroredItem};
use orbdrop_lib::state::AppState;

mod common;

const PAIRS: usize = 24;
const SUBDIRS: usize = 3;

fn make_state(data_dir: &Path, port: u16) -> Arc<AppState> {
    let mut config = Config::default();
    config.port = port;
    config.device_id = "device-mirror-batch".into();
    config.device_name = "批量镜像测试".into();
    config.bc_exe_path = None;
    config.download_dir = data_dir.join("downloads");
    let _ = std::fs::create_dir_all(&config.download_dir);
    Arc::new(AppState::new(config, data_dir.join("config.toml")))
}

fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind ephemeral");
    listener.local_addr().expect("local_addr").port()
}

/// 固定种子的高熵名字：不能用可压缩的重复字符，否则触发不了 363 的压缩标记路径。
fn random_name(pair: usize) -> String {
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    let mut state = 0x1234_5678u32 ^ (pair as u32).wrapping_mul(0x9e37_79b9);
    let mut s = String::from("b_");
    for _ in 0..140 {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        s.push(ALPHABET[(state as usize) % ALPHABET.len()] as char);
    }
    s.push_str(".bin");
    s
}

fn compressible_name(pair: usize) -> String {
    format!("a_{}_{}.txt", "x".repeat(140), pair)
}

/// 建一个含多对“可压缩名 + 随机名”的共享子目录，返回原始文件字节表。
fn seed_share_dir(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut files = Vec::new();
    for sub in 0..SUBDIRS {
        let sub_dir = dir.join(format!("batch-{sub}"));
        std::fs::create_dir_all(&sub_dir).unwrap();
        for pair in 0..PAIRS {
            for (name, tag) in [
                (compressible_name(pair), b'C'),
                (random_name(pair), b'R'),
            ] {
                let bytes = vec![tag ^ pair as u8; 32 + pair % 97];
                std::fs::write(sub_dir.join(&name), &bytes).unwrap();
                files.push((format!("batch-{sub}/{name}"), bytes));
            }
        }
    }
    files
}

struct Cleanup {
    base: PathBuf,
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        mirror::shutdown();
        if common::should_keep_dirs() {
            eprintln!("[orbdrop-test] 保留临时目录：{}", self.base.display());
        } else {
            let _ = std::fs::remove_dir_all(&self.base);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn dragging_a_directory_creates_every_child_placeholder_usable() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::new(
            "orbdrop=debug,orbdrop_lib=debug",
        ))
        .with_writer(std::io::stdout)
        .try_init();
    // 路径长度是这条用例的关键（随机长文件名 + 目录前缀接近 MAX_PATH），沿用短名 `ob-*`。
    let suffix = uuid::Uuid::new_v4().simple().to_string();
    let suffix = &suffix[..8];
    let base = std::env::temp_dir().join(format!("ob-{suffix}"));
    let data_dir = base.join("data");
    let share_root = base.join("share");
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::create_dir_all(&share_root).unwrap();
    common::isolate_data_dir();
    let _cleanup = Cleanup { base: base.clone() };

    let files = seed_share_dir(&share_root);
    let state = make_state(&data_dir, free_port());
    let mut share = ShareItem::new(share_root.clone());
    share.id = "s".into();
    let share_id = share.id.clone();
    state.config.lock().shares.push(share);

    let port = orbdrop_lib::server::start_server_loopback(state.clone(), state.config.lock().port)
        .await
        .expect("起服务");

    let peer = "p".to_string();
    state.add_peer_book(PeerDevice {
        id: peer.clone(),
        name: "对端".into(),
        ip: "127.0.0.1".into(),
        port,
        online: true,
        paired: true,
        auto_connect: false,
        paused: false,
        relay: None,
    });
    credential::set_peer(&peer, "mirror-batch-token").unwrap();

    for sub in 0..SUBDIRS {
        let dir_name = format!("batch-{sub}");
        let local = mirror::place(
            &state,
            &MirroredItem {
                peer_id: peer.clone(),
                share_id: share_id.clone(),
                path: dir_name.clone(),
                name: dir_name.clone(),
                is_dir: true,
            },
        )
        .await
        .expect("放目录占位符");

        // 外部进程枚举目录 → 触发平台的 FETCH_PLACEHOLDERS；本进程自己枚举不会触发回调。
        let out = std::process::Command::new("cmd")
            .args(["/c", "dir", "/b", &local.to_string_lossy()])
            .output()
            .expect("起子进程枚举目录");
        assert!(
            out.status.success(),
            "目录枚举失败: {}",
            String::from_utf8_lossy(&out.stderr)
        );

        // 批量创建出来的每个子占位符都必须能读：Windows 批量 bug 会让部分元数据变成 363。
        let mut local_files: Vec<String> = std::fs::read_dir(&local)
            .expect("读镜像目录")
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        local_files.sort();
        assert_eq!(
            local_files.len(),
            PAIRS * 2,
            "枚举后目录项数量应当完整（{dir_name}）"
        );
        for (rel, expected) in files
            .iter()
            .filter(|(rel, _)| rel.starts_with(&format!("{dir_name}/")))
        {
            let file_name = rel.rsplit('/').next().unwrap();
            let got = std::fs::read(local.join(file_name))
                .unwrap_or_else(|e| panic!("占位符元数据不可读（{rel}）: {e}"));
            assert_eq!(&got, expected, "占位符水合内容必须与源一致：{file_name}");
        }

        // 让平台再问一次 FETCH_PLACEHOLDERS：全部子项已存在时也必须正常收尾（不能被
        // ERROR_FILE_EXISTS 卡死，也不能重复建出同名副本）。
        if sub == 0 {
            reenable_population(&local).expect("重新打开目录按需填充");
            let out = std::process::Command::new("cmd")
                .args(["/c", "dir", "/b", &local.to_string_lossy()])
                .output()
                .expect("重入后再次枚举目录");
            assert!(
                out.status.success(),
                "重入目录枚举应当成功: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            let names = String::from_utf8_lossy(&out.stdout);
            assert!(
                names.contains("a_") && names.contains("b_"),
                "重入枚举仍要列出子项"
            );
            let local_files: Vec<String> = std::fs::read_dir(&local)
                .expect("重入后读镜像目录")
                .filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect();
            assert_eq!(
                local_files.len(),
                PAIRS * 2,
                "重入不得重复创建子占位符"
            );
        }

        // 再走一遍资源管理器复制引擎（PowerShell 递归复制 -> shell 文件操作）。
        let dest = data_dir.join(format!("copied-{sub}"));
        std::fs::create_dir_all(&dest).unwrap();
        let script = format!(
            "Copy-Item -LiteralPath '{}' -Destination '{}' -Recurse -Force",
            local.to_string_lossy().replace('\'', "''"),
            dest.to_string_lossy().replace('\'', "''")
        );
        let status = std::process::Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .status()
            .expect("起子进程递归复制目录");
        assert!(status.success(), "批量填充目录后递归复制应当成功（{dir_name}）");

        for (rel, expected) in files
            .iter()
            .filter(|(rel, _)| rel.starts_with(&format!("{dir_name}/")))
        {
            let file_name = rel.rsplit('/').next().unwrap();
            let copied = dest.join(&dir_name).join(file_name);
            let got = std::fs::read(&copied)
                .unwrap_or_else(|e| panic!("复制结果缺失不可读（{rel}）: {e}"));
            assert_eq!(&got, expected, "复制出来的内容必须与源一致：{rel}");
        }
    }

    orbdrop_lib::server::stop_server(&state).await;
    credential::remove_peer(&peer).ok();
}

/// 重新打开目录占位符的按需填充，用来验证 `FETCH_PLACEHOLDERS` 重入时已存在的子项
/// 会被跳过而不是以 ERROR_FILE_EXISTS 把整层判失败。
fn reenable_population(dir: &Path) -> Result<(), String> {
    use windows::core::PCWSTR;
    use windows::Win32::Storage::CloudFilters::{
        CfCloseHandle, CfOpenFileWithOplock, CfUpdatePlaceholder,
        CF_OPEN_FILE_FLAG_EXCLUSIVE, CF_OPEN_FILE_FLAG_WRITE_ACCESS,
        CF_UPDATE_FLAG_ENABLE_ON_DEMAND_POPULATION,
    };
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    unsafe {
        let handle = CfOpenFileWithOplock(
            PCWSTR(wide.as_ptr()),
            CF_OPEN_FILE_FLAG_EXCLUSIVE | CF_OPEN_FILE_FLAG_WRITE_ACCESS,
        )
        .map_err(|e| format!("打开目录占位符: {e:?}"))?;
        let result = CfUpdatePlaceholder(
            handle,
            None,
            None,
            0,
            None,
            CF_UPDATE_FLAG_ENABLE_ON_DEMAND_POPULATION,
            None,
            None,
        )
        .map_err(|e| format!("重新启用按需填充: {e:?}"));
        CfCloseHandle(handle);
        result
    }
}
