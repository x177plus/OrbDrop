//! 镜像（CFAPI）端到端：占位符 → 目标读 → 从对端拉 → 字节正确。
//!
//! 这是这条路唯一值得信的验证：真同步根（临时目录里注册/连接）、真占位符、真 HTTP（本机把自己
//! 当对端）。`FETCH_DATA` 与 `FETCH_PLACEHOLDERS` 两条回调都被真的走一遍 —— 平台把读挂起、
//! 回调我们、`CfExecute` 把字节交回去。
//!
//! 覆盖的关键判据：
//! - 占位符**不占磁盘**（逻辑大小是真实大小，"磁盘上的大小"是 0）；
//! - 水合出来的字节**与对端逐字节相同**，含**非 4 KiB 对齐的末尾**（那是平台唯一允许不对齐的段）；
//! - 目录占位符是"未填充"的：枚举它才触发 `FETCH_PLACEHOLDERS`，子树是那时长出来的；
//! - 退出（`mirror::shutdown`）把镜像树与同步根注册都清掉 —— 测试跑完不在本机留残骸。

#![cfg(windows)]

use std::path::PathBuf;
use std::sync::Arc;

use orbdrop_lib::config::{Config, PeerDevice, ShareItem};
use orbdrop_lib::credential;
use orbdrop_lib::mirror::{self, MirroredItem};
use orbdrop_lib::state::AppState;

/// 故意的**非** 4 KiB 对齐长度：末尾那一段按文档可以不带对齐，正是容易写错的地方。
const BIG_LEN: usize = 3 * 1024 * 1024 + 1234;

fn big_payload() -> Vec<u8> {
    (0..BIG_LEN).map(|i| (i % 251) as u8).collect()
}

const SUB_A: &[u8] = b"alpha from peer";
const SUB_B: &[u8] = b"beta from peer";

/// "读一页就撒手"那一幕用的文件：太小会整份一次拉完（撤销窗口就没有了），太大又白等。
const CANCEL_LEN: usize = 256 * 1024;

fn cancel_payload() -> Vec<u8> {
    (0..CANCEL_LEN).map(|i| (i % 241) as u8).collect()
}

fn remote_share_dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("orbdrop_mirror_src_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    std::fs::write(dir.join("big.bin"), big_payload()).unwrap();
    std::fs::write(dir.join("cancel.bin"), cancel_payload()).unwrap();
    std::fs::write(dir.join("small.txt"), SMALL).unwrap();
    std::fs::write(dir.join("refresh.bin"), SMALL).unwrap();
    std::fs::write(dir.join("empty.bin"), b"").unwrap();
    std::fs::write(dir.join("sub").join("a.txt"), SUB_A).unwrap();
    std::fs::write(dir.join("sub").join("b.bin"), SUB_B).unwrap();
    dir
}

const SMALL: &[u8] = b"small enough to drag through the switch test";

fn make_state(data_dir: &std::path::Path, port: u16) -> Arc<AppState> {
    let mut config = Config::default();
    config.port = port;
    config.device_id = format!("device-mirror-{}", uuid::Uuid::new_v4());
    config.device_name = "镜像测试".into();
    config.bc_exe_path = None;
    config.download_dir = data_dir.join("downloads");
    let _ = std::fs::create_dir_all(&config.download_dir);
    Arc::new(AppState::new(config, data_dir.join("config.toml")))
}

/// 一个"当下没人监听"的端口：内核分配后立刻放掉（`start_server` 拿 0 当代号会返回 0）。
fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind ephemeral");
    listener.local_addr().expect("local_addr").port()
}

/// `Explorer` 里"磁盘上的大小"就是这个：实际分配的字节数。占位符应当是 0。
fn on_disk_bytes(path: &std::path::Path) -> u64 {
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::GetCompressedFileSizeW;
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let low = unsafe { GetCompressedFileSizeW(PCWSTR(wide.as_ptr()), None) };
    low as u64
}

/// 文件身份（卷内 file index）：原地更新必须保持不变；删了重建会变。
fn file_index(path: &std::path::Path) -> (u32, u32) {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION};
    let file = std::fs::File::open(path).expect("打开文件取身份");
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe {
        GetFileInformationByHandle(HANDLE(file.as_raw_handle() as _), &mut info)
            .expect("GetFileInformationByHandle");
    }
    (info.nFileIndexHigh, info.nFileIndexLow)
}

use std::os::windows::ffi::OsStrExt;

/// 把文件 mtime 拨到 `secs` 秒之前。模拟"对端文件很久没改过"——镜像占位符会继承这个 mtime。
fn set_mtime_secs_ago(path: &std::path::Path, secs: u64) {
    let file = std::fs::OpenOptions::new()
        .write(true)
        .open(path)
        .expect("打开远端源文件改 mtime");
    file.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(secs))
        .expect("改 mtime");
}

/// 起一个子进程把文件打开并按住不放。`share` 是 `FileShare` 位掩码：
/// 7 = 读写 + 删除共享（4.8 用它把"目标正在读"这件事变成 `is_busy` 为真）。
///
/// 它会先写一个 marker 文件，测试等 marker 出现再继续 —— 否则"打开"和"下一步删/放"
/// 之间会有竞态，测不到想测的东西。
fn spawn_file_holder(
    path: &std::path::Path,
    marker: &std::path::Path,
    share: u32,
    seconds: u32,
) -> std::process::Child {
    let path = path.to_string_lossy().replace('\'', "''");
    let marker = marker.to_string_lossy().replace('\'', "''");
    let script = format!(
        "$fs=[IO.File]::Open('{path}','Open','Read',[IO.FileShare]{share}); \
         New-Item -ItemType File -Path '{marker}' -Force | Out-Null; \
         Start-Sleep -Seconds {seconds}; $fs.Close()"
    );
    std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .spawn()
        .expect("起一个按住文件的子进程")
}

async fn wait_for_marker(marker: &std::path::Path) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !marker.exists() {
        assert!(
            std::time::Instant::now() < deadline,
            "子进程没打开占位符（marker 没出现）"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn placeholder_hydrates_from_peer_and_leaves_nothing_behind() {
    // 这条链路是"平台回调 → 我们"的，出问题时日志是唯一的线索（测试里默认不初始化 tracing，
    // 那些 warn 会凭空消失）。`cargo test -- --nocapture` 能看到。
    // 平台回调那几句的 target 是 `orbdrop_lib::mirror::win`（`orbdrop=…` 只按 `::` 前缀匹配，
    // 盖不到它），所以两个都要放进来。
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::new(
            "orbdrop=debug,orbdrop_lib=debug",
        ))
        .with_writer(std::io::stdout)
        .try_init();

    // 数据目录整包搬走：凭据、身份证书、镜像根全落在这个临时目录里，不碰真实数据。
    let data_dir =
        std::env::temp_dir().join(format!("orbdrop_mirror_data_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&data_dir).unwrap();
    std::env::set_var("ORBDROP_DATA_DIR", &data_dir);

    let share_root = remote_share_dir();
    let data_dir_cleanup = data_dir.clone();
    let share_root_cleanup = share_root.clone();
    // 从这一刻起，无论测试怎么结束（包括 panic）都会把镜像与临时目录收干净。
    let _cleanup = Cleanup {
        data_dir: data_dir_cleanup,
        share_root: share_root_cleanup,
    };
    let state = make_state(&data_dir, free_port());
    let share = ShareItem::new(share_root.clone());
    let share_id = share.id.clone();
    state.config.lock().shares.push(share);
    let base = state.config.lock().port;
    let port = orbdrop_lib::server::start_server_loopback(state.clone(), base)
        .await
        .expect("起服务");

    // 把自己当对端：地址簿一行 + 凭据库里它的 token（回环过来的请求本来也认成本机，但
    // `peer_fs::coords` 要求这两样都在）。
    let peer = format!("device-mirror-peer-{}", uuid::Uuid::new_v4());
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
    credential::set_peer(&peer, "mirror-test-token").unwrap();

    // ---- 1. 放一个文件镜像：只建占位符，零下载 ----
    let item = MirroredItem {
        peer_id: peer.clone(),
        share_id: share_id.clone(),
        path: "big.bin".into(),
        name: "big.bin".into(),
        is_dir: false,
    };
    let local = mirror::place(&state, &item).await.expect("放镜像");

    let meta = std::fs::metadata(&local).expect("占位符应当存在");
    assert_eq!(
        meta.len() as usize,
        BIG_LEN,
        "占位符要报真实大小，否则目标会拷出 0 字节"
    );
    assert_eq!(
        on_disk_bytes(&local),
        0,
        "占位符不该占数据块（镜像的磁盘占用只与条目数有关）"
    );

    // ---- 2. 目标读它：这一步才真的从对端拉 ----
    //
    // 资源管理器是按 **1 MiB 一段**读的（真机日志里 725 段、每段中位 41 ms），所以这里也按段读
    // —— 既验"多次区间水合"的正确性（含不对齐的末尾那一段），也把每段耗时打出来：客户端复用
    // 与否就差在这里（每段新建客户端 = 每段一次 TLS 握手）。
    let chunk_path = local.clone();
    let (got, spans) = tokio::task::spawn_blocking(move || {
        use std::io::Read;
        let mut f = std::fs::File::open(&chunk_path).expect("打开占位符");
        let mut out = Vec::new();
        let mut buf = vec![0u8; 1024 * 1024];
        let mut spans = Vec::new();
        loop {
            let began = std::time::Instant::now();
            let n = f.read(&mut buf).expect("按段读占位符（会触发水合）");
            if n == 0 {
                break;
            }
            spans.push(began.elapsed().as_millis() as u64);
            out.extend_from_slice(&buf[..n]);
        }
        (out, spans)
    })
    .await
    .unwrap();
    assert_eq!(
        got,
        big_payload(),
        "水合出来的字节必须与对端逐字节相同（含不对齐的末尾）"
    );
    println!(
        "按 1 MiB 分段读（首次访问 = 边走网络边水合）：{} 段，耗时 {:?} ms",
        spans.len(),
        spans
    );

    // 再整份读一次：这次应当全在本地（不该再有水合回调）。
    let again_path = local.clone();
    let second = tokio::task::spawn_blocking(move || std::fs::read(&again_path))
        .await
        .unwrap()
        .expect("再读一次");
    assert_eq!(second, big_payload(), "第二次读的字节同样要一致");
    // 重新打开保护拿"本地副本的大小/mtime 与打开时是否不同"判断有没有未写回的编辑；
    // 平台水合**不能**改这两个值，否则读过一次的文件会被误判成"改过"。
    let after_hydration = std::fs::metadata(&local).expect("水合后占位符应当存在");
    assert_eq!(
        after_hydration.len(),
        meta.len(),
        "水合不应改变占位符的逻辑大小"
    );
    assert_eq!(
        after_hydration.modified().ok(),
        meta.modified().ok(),
        "水合不应改变占位符 mtime（重新打开保护依赖它）"
    );
    // 水合之后平台会不会把本地副本留在盘上，是策略/平台的账（我们开了 AUTO_DEHYDRATION_ALLOWED，
    // 它可以在读完之后自己脱水）——所以这里只记录、不断言。
    println!("水合后 磁盘上的大小 = {} 字节", on_disk_bytes(&local));

    // ---- 1.5 远端更新：同一路径原地刷新，不删除重建 ----
    //
    // 用户的编辑器会因为“删掉再拉”提示文件已删除。这里钉住：刷新走 `CfUpdatePlaceholder`
    // （同一 file index、同一目录项），内容由下一次读取重新水合。
    let refresh_item = MirroredItem {
        peer_id: peer.clone(),
        share_id: share_id.clone(),
        path: "refresh.bin".into(),
        name: "refresh.bin".into(),
        is_dir: false,
    };
    let refresh_local = mirror::place(&state, &refresh_item)
        .await
        .expect("放 refresh.bin");
    let _ = std::fs::read(&refresh_local).expect("先水合一次");
    let index_before = file_index(&refresh_local);
    let updated = b"updated from peer (same file, new bytes)";
    std::fs::write(share_root.join("refresh.bin"), updated).expect("改远端文件");
    // 让 CFAPI 的 close 回调把“刚才那次读”记成已关闭；否则刷新可能误以为还有活动句柄。
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let refreshed = mirror::place_with_meta(&state, &refresh_item, true)
        .await
        .expect("原地刷新占位符");
    assert_eq!(
        refreshed.path, refresh_local,
        "刷新必须还是同一个本地路径"
    );
    assert_eq!(
        file_index(&refresh_local),
        index_before,
        "刷新不能删掉重建：file index 必须保持不变"
    );
    assert_eq!(
        std::fs::read(&refresh_local).expect("读刷新后的占位符"),
        updated,
        "刷新后的读取必须拿到远端的新内容"
    );

    // ---- 2.5 平台撤销过的那一段，随后还得能拉回来 ----
    //
    // 真实的那条路（实机日志里就是这么卡死的）：资源管理器**落下时**要把 `CF_HDROP` 给出的路径
    // 解析成 shell 条目，读一页文件头就撒手 —— 句柄一关，平台把还在拉的区间撤销掉；紧接着它为
    // 真正的复制**重发**同一页。撤销只许作废它撤销的那**一次**请求：老实现把撤销记成"这个偏移
    // 以后都别拉"，重发的这次就被上一张旧单子静默吞掉 —— 既不交数据也不报复，那个读一直挂在
    // 平台上（目标侧现象：复制进度停在 0%、`DoDragDrop` 也不返回）。
    //
    // 这里用一个**子进程**读一页就退出（它的句柄一关，平台就会撤销还在飞的区间），再用本进程
    // 把整份读回来 —— 撤销过的那段也得拿到字节，断言就这么下。
    let cancel_item = MirroredItem {
        peer_id: peer.clone(),
        share_id: share_id.clone(),
        path: "cancel.bin".into(),
        name: "cancel.bin".into(),
        is_dir: false,
    };
    let cancel_local = mirror::place(&state, &cancel_item)
        .await
        .expect("放镜像（撤销场景）");
    let probe = cancel_local.to_string_lossy().replace('\'', "''");
    let status = std::process::Command::new("powershell")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &format!(
                "$fs=[IO.File]::Open('{probe}','Open','Read','ReadWrite'); \
                 $b=New-Object byte[] 4096; $fs.Read($b,0,4096)|Out-Null; $fs.Close()"
            ),
        ])
        .status()
        .expect("起子进程读一页就撒手");
    assert!(status.success(), "子进程读一页应当成功（那一页得被交付）");

    // 读回整份。**必须带死线**：老实现下这里会一直挂着（平台那个读没人交付也没人判失败），
    // 而"挂住"正是用户看到的现象 —— 死线把"卡死"变成一条能读的失败信息。
    let read_path = cancel_local.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(std::fs::read(&read_path));
    });
    let got = rx
        .recv_timeout(std::time::Duration::from_secs(30))
        .expect("撤销之后平台重发的读没被交付：平台的请求一直挂着（= 实机上的卡死）")
        .expect("读回被撤销过的占位符");
    assert_eq!(
        got,
        cancel_payload(),
        "撤销只该作废那次请求，不该影响后来重发的同一段"
    );

    // ---- 3. 目录镜像：目录占位符是"未填充"的，枚举它才长出子树 ----
    let dir_item = MirroredItem {
        peer_id: peer.clone(),
        share_id: share_id.clone(),
        path: "sub".into(),
        name: "sub".into(),
        is_dir: true,
    };
    let dir_local = mirror::place(&state, &dir_item).await.expect("放目录镜像");
    {
        use std::os::windows::fs::MetadataExt;
        let attrs = std::fs::symlink_metadata(&dir_local)
            .expect("目录占位符")
            .file_attributes();
        println!("目录占位符属性 = 0x{attrs:08X}（0x00400010 = RECALL_ON_DATA_ACCESS|DIRECTORY = 未填充）");
    }
    let dir_path = dir_local.clone();
    // 枚举必须由**另一个进程**来做：平台不会为 provider 自己的枚举去请求按需填充（我们自己看到
    // 的只是本地那份（空）视图）。真实场景里枚举的是资源管理器或目标应用 —— 这里用 `cmd /c dir`
    // 顶替它，这样测的才是真的那条路。
    let mut names: Vec<String> = Vec::new();
    for attempt in 0..50 {
        let target = dir_path.to_string_lossy().to_string();
        let out = std::process::Command::new("cmd")
            .args(["/c", "dir", "/b", &target])
            .output()
            .expect("起一个子进程去枚举");
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        names = text
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect();
        names.sort();
        if !names.is_empty() {
            println!("第 {attempt} 次子进程枚举拿到 {}", names.join(", "));
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(
        names,
        vec!["a.txt".to_string(), "b.bin".to_string()],
        "子树应当按需长出来"
    );

    // 子项的字节也要能读出来（子占位符的身份 blob 指向的是**原始**远端路径）
    let child = dir_local.join("a.txt");
    let child_path = child.clone();
    let child_bytes = tokio::task::spawn_blocking(move || std::fs::read(&child_path))
        .await
        .unwrap()
        .expect("读子占位符");
    assert_eq!(child_bytes, SUB_A);

    // ---- 4. 幂等：同一项再放一次（镜像里已有同名占位符）不能失败 ----
    let again = mirror::place(&state, &item)
        .await
        .expect("重复放同一项应当幂等");
    assert_eq!(again, local);

    // ---- 4.5 远端 mtime 很老的项，刚放进镜像也不能被 sweep 回收 ----
    //
    // 占位符的 mtime = 对端修改时间（这里拨到 7 小时前）。旧实现的 TTL 拿它当"放了多久"，
    // 下一次 sweep（旧实现挂在每次拖拽前）会当场删掉刚放好的项 —— 实机上资源管理器复制到
    // 一半，目标侧报"源文件已损坏或不可用、是否跳过"。回收年龄必须看本地放入时刻。
    let old_remote = share_root.join("old.bin");
    std::fs::write(
        &old_remote,
        b"remote mtime is ancient, mirror item is fresh",
    )
    .unwrap();
    set_mtime_secs_ago(&old_remote, 7 * 60 * 60);
    let old_item = MirroredItem {
        peer_id: peer.clone(),
        share_id: share_id.clone(),
        path: "old.bin".into(),
        name: "old.bin".into(),
        is_dir: false,
    };
    let old_local = mirror::place(&state, &old_item)
        .await
        .expect("放一个远端 mtime 很老的项");
    assert!(old_local.exists());
    mirror::sweep();
    assert!(
        old_local.exists(),
        "刚放入镜像的项不能因为占位符 mtime（对端修改时间）老而被回收"
    );

    // ---- 4.6 同名落点被换成普通文件：绝不删，改用不冲突的名字 ----
    //
    // 修复前这里是"删掉同名再建"：镜像根之外的越界落点（对端自报的 id 能拼出去）、用户
    // 或别的程序放进镜像里的文件，都会被无声删掉（目录走 `remove_dir_all`，不可逆）。
    // 现在只删**确认是本机 CFAPI 占位符**的项；普通文件一个字节都不能动，落点另起一个名字。
    //
    // "同一项重试沿用原名"没有变：占位符还在时走上面的复用 / 同名重建（4.65 与 4.8 各盯一半）。
    // 这一条只覆盖"落点已经不归我们"的那一种 —— 安全优先于名字好看。
    std::fs::write(
        share_root.join("pending.bin"),
        b"plain file holding the name",
    )
    .unwrap();
    let pending_item = MirroredItem {
        peer_id: peer.clone(),
        share_id: share_id.clone(),
        path: "pending.bin".into(),
        name: "pending.bin".into(),
        is_dir: false,
    };
    let pending_local = mirror::place(&state, &pending_item)
        .await
        .expect("放 pending 项");
    // 把占位符换成**普通文件**：模拟"落点被外部接管"（修复前的越界落点就是这种形状）。
    std::fs::remove_file(&pending_local).expect("删掉占位符");
    std::fs::write(&pending_local, b"a file we did not create").expect("放一个普通文件占位");
    let retried = mirror::place(&state, &pending_item)
        .await
        .expect("同名落点不归我们时，仍要能把这一项放进去");
    assert_ne!(
        retried, pending_local,
        "普通文件不归我们处置：必须换名，不能删"
    );
    assert_eq!(
        std::fs::read(&pending_local).unwrap(),
        b"a file we did not create",
        "那份普通文件必须原样还在"
    );
    assert!(
        retried
            .file_name()
            .map(|n| n.to_string_lossy().contains("(2)"))
            .unwrap_or(false),
        "换名要可辨认，实际落点: {}",
        retried.display()
    );
    assert!(retried.exists(), "换名后的占位符要真的存在");

    // ---- 4.65 对端内容变了：同名重建，绝不换名 ----
    //
    // 同一项的重试/再拖必须落在同一个名字上（目标目录里那份文件继续/覆盖），即使远端
    // 内容变了也只能刷新同名占位符，不能生成 `(2)`。
    let change_remote = share_root.join("change.bin");
    std::fs::write(&change_remote, b"first version").unwrap();
    let change_item = MirroredItem {
        peer_id: peer.clone(),
        share_id: share_id.clone(),
        path: "change.bin".into(),
        name: "change.bin".into(),
        is_dir: false,
    };
    let change_local = mirror::place(&state, &change_item)
        .await
        .expect("放 change 项");
    let hydrate_path = change_local.clone();
    let first = tokio::task::spawn_blocking(move || std::fs::read(&hydrate_path))
        .await
        .unwrap()
        .expect("先读一遍原内容");
    assert_eq!(first, b"first version");
    // 等 CFAPI 的 CLOSE 回调落账：模拟"用户关掉编辑器后马上重新打开"。这时 `is_busy`
    // 还处在 60s 宽限期里，显式打开必须绕过它、按同名重建拿到新内容。
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    std::fs::write(&change_remote, b"second version, longer").unwrap();
    let rebuilt = mirror::place_with_meta(&state, &change_item, true)
        .await
        .expect("对端内容变化后显式重新打开要刷新")
        .path;
    assert_eq!(rebuilt, change_local, "同一项内容变化也只能沿用原名");
    let rebuilt_path = rebuilt.clone();
    let second = tokio::task::spawn_blocking(move || std::fs::read(&rebuilt_path))
        .await
        .unwrap()
        .expect("读重建后的内容");
    assert_eq!(second, b"second version, longer", "同名重建必须拿到新内容");

    // ---- 4.7 空文件也必须能复制：0 字节不该被当成"空区间请求"判失败 ----
    //
    // 占位符的大小是 0 时，平台可能发一条长度为 0 的取数据请求。旧实现把 `end <= start`
    // 一律判失败 —— 目标侧看到的就是"这个文件已损坏或不可用"。
    let empty_item = MirroredItem {
        peer_id: peer.clone(),
        share_id: share_id.clone(),
        path: "empty.bin".into(),
        name: "empty.bin".into(),
        is_dir: false,
    };
    let empty_local = mirror::place(&state, &empty_item).await.expect("放空文件");
    let empty_copy = data_dir.join("empty-copy.bin");
    let script = format!(
        "Copy-Item -LiteralPath '{}' -Destination '{}' -Force",
        empty_local.to_string_lossy().replace('\'', "''"),
        empty_copy.to_string_lossy().replace('\'', "''")
    );
    let status = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .status()
        .expect("起子进程复制空文件");
    assert!(status.success(), "空文件也应当能复制出来");
    assert_eq!(
        std::fs::metadata(&empty_copy)
            .expect("复制出来的空文件")
            .len(),
        0,
        "空文件复制出来还是 0 字节"
    );

    // ---- 4.75 对端比占位符报的短：必须**立刻判失败**，绝不能"交付一部分就当完成" ----
    //
    // 这是实机那条循环的另一半：占位符报的大小来自建它时的 `/stat`，对端文件后来变小
    // （被截断/换了内容）时，我们只能拿到一段短读。旧实现把"拿回来的比要的少"一律当成
    // "到文件末尾"，交付那半截、返回成功 —— 平台那个读既不完整也没被作废，就一直挂着
    // （60 秒超时，期间任何别的有效操作还会重置计时器）。目标侧：文件一直不出现、
    // 资源管理器不响应，日志里只有一对对 开始水合/水合完成。
    //
    // 这里用死线把"挂住"变成一条能读的失败信息；再断言"刷新占位符之后同一项还能读" ——
    // 失败不能把占位符弄坏。
    const TRUNC_LEN: usize = 512 * 1024;
    std::fs::write(share_root.join("trunc.bin"), vec![7u8; TRUNC_LEN]).unwrap();
    let trunc_item = MirroredItem {
        peer_id: peer.clone(),
        share_id: share_id.clone(),
        path: "trunc.bin".into(),
        name: "trunc.bin".into(),
        is_dir: false,
    };
    let trunc_local = mirror::place(&state, &trunc_item)
        .await
        .expect("放 trunc 项");
    assert_eq!(
        std::fs::metadata(&trunc_local).unwrap().len() as usize,
        TRUNC_LEN,
        "占位符先按真实大小建"
    );
    // 对端变小，占位符不知道。
    std::fs::write(share_root.join("trunc.bin"), vec![7u8; 4096]).unwrap();
    let hang_path = trunc_local.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(std::fs::read(&hang_path));
    });
    let read = rx
        .recv_timeout(std::time::Duration::from_secs(20))
        .expect("短读必须当场判失败：只交一部分就返回会让平台那个读一直挂着（= 实机上的卡死）");
    assert!(
        read.is_err(),
        "对端比占位符短时，读必须报错（不许静默交半截）"
    );
    // 刷新：占位符大小改成对端现在的大小，同一项还要能正常读出来。
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let refreshed_trunc = mirror::place_with_meta(&state, &trunc_item, true)
        .await
        .expect("对端变小后刷新占位符")
        .path;
    assert_eq!(
        std::fs::metadata(&refreshed_trunc).unwrap().len(),
        4096,
        "刷新后占位符要报对端现在的大小"
    );
    assert_eq!(
        std::fs::read(&refreshed_trunc).expect("刷新后重读"),
        vec![7u8; 4096],
        "刷新后拿到的必须是对端现在的字节"
    );

    // ---- 4.8 目标正在读同一项时，再拖一次必须复用原路径 ----
    //
    // 资源管理器还在复制时用户又拖了同一项：旧实现会先删同名再建 —— 正在复制的源
    // 当场消失（目标报"源文件已损坏或不可用"），还可能留下 delete-pending。现在同名
    // 同身份且 `is_busy` 为真时直接复用，绝不删。
    std::fs::write(share_root.join("busy.bin"), b"busy source").unwrap();
    let busy_item = MirroredItem {
        peer_id: peer.clone(),
        share_id: share_id.clone(),
        path: "busy.bin".into(),
        name: "busy.bin".into(),
        is_dir: false,
    };
    let busy_local = mirror::place(&state, &busy_item).await.expect("放 busy 项");
    let busy_marker = data_dir.join("busy-holder-ready");
    let mut busy_holder = spawn_file_holder(&busy_local, &busy_marker, 7, 30);
    wait_for_marker(&busy_marker).await;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !mirror::is_busy(&busy_local) {
        assert!(
            std::time::Instant::now() < deadline,
            "打开回调没有记到这一项（is_busy 一直为假）"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let reused = mirror::place(&state, &busy_item)
        .await
        .expect("目标正在读时再放同一项");
    assert_eq!(reused, busy_local, "同名同身份且正在被读：必须复用原路径");
    assert!(busy_local.exists(), "正在被读的占位符不能被删掉");
    let _ = busy_holder.kill();
    let _ = busy_holder.wait();

    // ---- 4.9 真实 shell 递归复制目录（资源管理器那条路的代理）----
    //
    // 目录占位符本身不下载字节；复制时平台枚举它（`FETCH_PLACEHOLDERS`）、为子项建占位符，
    // 再由复制引擎逐个读。这里用 PowerShell 的递归复制把整棵树走一遍，确保子占位符的
    // 元数据/身份/水合在真实目标进程里都能用。
    let copy_dir = data_dir.join("copied-sub");
    let script = format!(
        "Copy-Item -LiteralPath '{}' -Destination '{}' -Recurse -Force",
        dir_local.to_string_lossy().replace('\'', "''"),
        copy_dir.to_string_lossy().replace('\'', "''")
    );
    let status = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .status()
        .expect("起子进程递归复制目录");
    assert!(status.success(), "递归复制目录应当成功");
    assert_eq!(
        std::fs::read(copy_dir.join("a.txt")).expect("复制出来的 a.txt"),
        SUB_A,
        "递归复制出来的子文件字节要一致"
    );
    assert_eq!(
        std::fs::read(copy_dir.join("b.bin")).expect("复制出来的 b.bin"),
        SUB_B,
        "递归复制出来的子文件字节要一致"
    );

    // ---- 4.95 目录重拖：也必须沿用原名，子树要能重新枚举出来 ----
    //
    // 用户多半拖的是共享目录。重试同一目录时不能生成 `sub (2)`；复制刚结束/出错后重试，
    // 同名复用或同名重建都行，但落点名字必须不变。
    let dir_again = mirror::place(&state, &dir_item).await.expect("目录重拖");
    assert_eq!(dir_again, dir_local, "目录重拖也必须沿用原名");
    let mut names_again: Vec<String> = Vec::new();
    for attempt in 0..50 {
        let target = dir_again.to_string_lossy().to_string();
        let out = std::process::Command::new("cmd")
            .args(["/c", "dir", "/b", &target])
            .output()
            .expect("起子进程重新枚举目录");
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        names_again = text
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect();
        names_again.sort();
        if !names_again.is_empty() {
            println!(
                "目录重拖后第 {attempt} 次枚举拿到 {}",
                names_again.join(", ")
            );
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(
        names_again,
        vec!["a.txt".to_string(), "b.bin".to_string()],
        "目录重拖后子树仍要能枚举出来"
    );

    // ---- 4.96 空目录按需填充：TRANSFER_PLACEHOLDERS 必须给 NULL 数组 ----
    //
    // 空目录也要能枚举/复制。旧实现把 `Vec::as_mut_ptr()`（len=0 时是悬垂的非空对齐地址）
    // 交给平台，`CfExecute(TRANSFER_PLACEHOLDERS)` 一律返回 `ERROR_CLOUD_FILE_INVALID_REQUEST`
    // （0x8007017C）：实机把空目录拖到资源管理器时平台连问几次、每次都被判失败，最后以
    // 0x8007018E（用户取消）收尾 —— 目标里始终看不到这个空目录。
    std::fs::create_dir_all(share_root.join("empty-sub")).unwrap();
    let empty_dir_item = MirroredItem {
        peer_id: peer.clone(),
        share_id: share_id.clone(),
        path: "empty-sub".into(),
        name: "empty-sub".into(),
        is_dir: true,
    };
    let empty_dir_local = mirror::place(&state, &empty_dir_item)
        .await
        .expect("放空目录镜像");
    let empty_target = empty_dir_local.to_string_lossy().to_string();
    let out = std::process::Command::new("cmd")
        .args(["/c", "dir", "/b", &empty_target])
        .output()
        .expect("起子进程枚举空目录");
    assert!(
        out.status.success(),
        "空目录必须能枚举出来：{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&out.stdout).trim().is_empty(),
        "空目录不该列出任何条目"
    );
    let empty_dest = data_dir.join("copied-empty");
    std::fs::create_dir_all(&empty_dest).unwrap();
    let empty_src = empty_dir_local.clone();
    let empty_dest2 = empty_dest.clone();
    let copied_empty = tokio::task::spawn_blocking(move || shell_copy(&empty_src, &empty_dest2))
        .await
        .unwrap();
    assert!(
        copied_empty.is_ok(),
        "空目录复制应当成功：{copied_empty:?}"
    );
    assert!(
        empty_dest.join("empty-sub").is_dir(),
        "复制出来的空目录应当存在"
    );

    // ---- 5. 父目录链：平台会问"我们自己建出来的普通目录"的填充（实测踩过）----
    //
    // 资源管理器在落下时要把这个路径解析成 shell 条目，途中会碰到镜像里的父目录
    // （`<镜像根>/<peer>/<share>`）—— 那些是我们 `create_dir_all` 出来的**普通目录**，没有身份
    // blob。如果平台去问它们的填充、我们又答不上来，整条路径在目标眼里就"不可用"，
    // **落下后什么都没有**（这正是实机日志里的现象）。所以这里用子进程把父链整个走一遍，
    // 要求每一层都能正常列出来。
    for (label, dir) in [
        ("镜像根", mirror::root()),
        ("peer 目录", mirror::root().join(&peer)),
        ("share 目录", mirror::root().join(&peer).join(&share_id)),
    ] {
        let target = dir.to_string_lossy().to_string();
        let out = std::process::Command::new("cmd")
            .args(["/c", "dir", "/b", &target])
            .output()
            .expect("起子进程");
        assert!(
            out.status.success(),
            "{label} 列不出来（平台来问填充时会答不上来，目标就看不到落点）：{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // ---- 6. 镜像不可被共享 / 不可被推送（`unsendable::is_mirror_path`）----
    //
    // 实机踩过：把镜像里的文件拖回面板，它就成了一条共享项（接着 watcher 还挂不上，一行警告）。
    // 镜像里放的是占位符 —— 对端拿到的是一个读不出内容的空壳，所以入口处就得挡住。
    let err = orbdrop_lib::add_share_impl(&state, local.to_string_lossy().to_string())
        .await
        .expect_err("镜像里的文件不该能添加为共享项");
    assert!(err.contains("镜像"), "错误信息要说清是镜像：{err}");
    let err = orbdrop_lib::add_share_impl(&state, mirror::root().to_string_lossy().to_string())
        .await
        .expect_err("镜像根本身也不该能添加为共享项");
    assert!(err.contains("镜像"), "{err}");
    // 数据目录**里面**的东西（这里用真的凭据文件）同样不行：它既不是数据目录本身、也不在
    // 镜像里，只查那两条会把它放过去 —— 而它是全部设备的 token。
    let vault = data_dir.join("credentials.dat");
    assert!(vault.exists(), "测试里应当已经写过凭据（vault）");
    let err = orbdrop_lib::add_share_impl(&state, vault.to_string_lossy().to_string())
        .await
        .expect_err("数据目录里的东西不该能添加为共享项");
    assert!(err.contains("数据目录"), "错误信息要说清是数据目录：{err}");

    // ---- 7. 拖放这条入口：对端项交出去的就是镜像里的本地路径 ----
    let drag_req = |path: &str, name: &str, is_dir: bool| orbdrop_lib::drag::DragOutRequest {
        peer_id: Some(peer.clone()),
        share_id: share_id.clone(),
        path: path.into(),
        name: name.into(),
        is_dir,
    };
    let ticket = state
        .drag
        .prepare(&state, &drag_req("small.txt", "small.txt", false))
        .expect("登记拖拽");
    let paths = wait_payload(&state, &ticket.ticket).await;
    let handed_out = paths[0].clone();
    assert!(
        handed_out.starts_with(mirror::root()),
        "交出去的应当是镜像里的路径：{}",
        handed_out.display()
    );
    let read_path = handed_out.clone();
    let bytes = tokio::task::spawn_blocking(move || std::fs::read(&read_path))
        .await
        .unwrap()
        .expect("读镜像路径");
    assert_eq!(bytes, SMALL);

    // 界面的 `is_dir` 可能过时（对端 `/shares` 的旧判断）：**以元数据为准**。
    // 这里把文件说成目录，镜像必须仍按文件建占位符（报真实大小），否则目标会拷出 0 字节。
    let ticket = state
        .drag
        .prepare(&state, &drag_req("small.txt", "small.txt", true))
        .expect("登记拖拽");
    let paths = wait_payload(&state, &ticket.ticket).await;
    let stale = paths[0].clone();
    let meta = std::fs::metadata(&stale).expect("占位符");
    assert!(
        meta.is_file(),
        "元数据说是文件，落点就必须是文件：{}",
        stale.display()
    );
    assert_eq!(meta.len(), SMALL.len() as u64, "而且报的是真实大小");

    // ---- 7.6 空文件走拖放准备：整份水合 0 字节也必须是成功，而不是把拖拽卡失败 ----
    let empty_ticket = state
        .drag
        .prepare(&state, &drag_req("empty.bin", "empty.bin", false))
        .expect("登记空文件拖拽");
    let empty_paths = wait_payload(&state, &empty_ticket.ticket).await;
    assert!(empty_paths[0].exists(), "空文件占位符应当存在");
    assert_eq!(on_disk_bytes(&empty_paths[0]), 0, "空文件磁盘占用为 0");

    // ---- 7.7 拖拽悬停把占位符读成部分水合后，关闭句柄要回脱水；随后复制必须成功 ----
    //
    // 实机 0x8007017B：资源管理器拖拽悬停先读 4 KiB / 几 MB 做图标与版本信息，落下后
    // 复制剩余部分。Windows 的复制引擎对“部分水合”的占位符直接报 ERROR_CLOUD_FILE_
    // NOT_SUPPORTED；完全脱水或完全水合都正常。这里用子进程读 3 MB（模拟 Explorer），
    // 关闭后 provider 应把它回脱水成 0 字节，然后 IFileOperation 复制整份。
    const HOVER_LEN: usize = 8 * 1024 * 1024;
    std::fs::write(share_root.join("hover.bin"), vec![0x3Cu8; HOVER_LEN]).unwrap();
    let hover_item = MirroredItem {
        peer_id: peer.clone(),
        share_id: share_id.clone(),
        path: "hover.bin".into(),
        name: "hover.bin".into(),
        is_dir: false,
    };
    let hover_local = mirror::place(&state, &hover_item)
        .await
        .expect("放 hover 项");
    mirror::note_drag_out(&hover_local);
    let hover_script = format!(
        "$fs=[IO.File]::Open('{}','Open','Read','ReadWrite');          $b=New-Object byte[] 3145728; $left=$b.Length;          while($left -gt 0) {{ $n=$fs.Read($b,$b.Length-$left,$left); if($n -le 0) {{ break }}; $left-=$n }};          $fs.Close()",
        hover_local.to_string_lossy().replace('\'', "''")
    );
    let status = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &hover_script])
        .status()
        .expect("起子进程模拟拖拽悬停读");
    assert!(status.success(), "悬停读 3 MB 应当成功");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while on_disk_bytes(&hover_local) != 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "悬停句柄关闭后没有回脱水（磁盘上的大小仍不是 0）：{}",
            on_disk_bytes(&hover_local)
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let hover_dest = data_dir.join("hover-copied");
    std::fs::create_dir_all(&hover_dest).unwrap();
    let hover_src2 = hover_local.clone();
    let hover_dest2 = hover_dest.clone();
    let copied = tokio::task::spawn_blocking(move || shell_copy(&hover_src2, &hover_dest2))
        .await
        .unwrap();
    assert!(
        copied.is_ok(),
        "回脱水后复制部分水合占位符应当成功：{copied:?}"
    );
    assert_eq!(
        std::fs::metadata(hover_dest.join("hover.bin"))
            .expect("复制结果")
            .len(),
        HOVER_LEN as u64
    );

    // ---- 7.8 小文件起拖前整份水合：悬停句柄还开着时立刻复制也必须成功 ----
    //
    // 这就是 `drag::prepare_peer_payload` 对 ≤256 MB 文件走的那条路。预水合后目标看到的是
    // 完整本地文件，复制引擎不会再碰“部分水合”的中间态 —— 即使悬停句柄还没关。
    std::fs::write(share_root.join("prehyd.bin"), vec![0x5Au8; HOVER_LEN]).unwrap();
    let prehyd_ticket = state
        .drag
        .prepare(&state, &drag_req("prehyd.bin", "prehyd.bin", false))
        .expect("登记 prehyd 拖拽");
    let prehyd_paths = wait_payload(&state, &prehyd_ticket.ticket).await;
    let prehyd_local = prehyd_paths[0].clone();
    assert_eq!(
        on_disk_bytes(&prehyd_local),
        HOVER_LEN as u64,
        "拖放准备阶段应当把 ≤256 MB 的文件整份水合"
    );
    let prehyd_script = format!(
        "$fs=[IO.File]::Open('{}','Open','Read','ReadWrite'); \
         $b=New-Object byte[] 3145728; $left=$b.Length; \
         while($left -gt 0) {{ $n=$fs.Read($b,$b.Length-$left,$left); if($n -le 0) {{ break }}; $left-=$n }}; \
         Start-Sleep -Seconds 5; $fs.Close()",
        prehyd_local.to_string_lossy().replace('\'', "''")
    );
    let mut prehyd_child = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &prehyd_script])
        .spawn()
        .expect("起子进程按住悬停句柄");
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let prehyd_dest = data_dir.join("prehyd-copied");
    std::fs::create_dir_all(&prehyd_dest).unwrap();
    let prehyd_src = prehyd_local.clone();
    let prehyd_dest2 = prehyd_dest.clone();
    let fast = tokio::task::spawn_blocking(move || shell_copy(&prehyd_src, &prehyd_dest2))
        .await
        .unwrap();
    assert!(
        fast.is_ok(),
        "整份预水合后，即使悬停句柄还开着，复制也必须成功：{fast:?}"
    );
    assert_eq!(
        std::fs::metadata(prehyd_dest.join("prehyd.bin"))
            .expect("预水合复制结果")
            .len(),
        HOVER_LEN as u64
    );
    let _ = prehyd_child.kill();
    let _ = prehyd_child.wait();

    // ---- 8. 退出清干净：镜像树与同步根注册都不留 ----
    let mirror_root = mirror::root();
    assert!(mirror_root.exists(), "跑的时候镜像根应当在");
    mirror::shutdown();
    assert!(!mirror_root.exists(), "退出后镜像树应当被清掉");
    assert!(
        !sync_root_registered(&mirror_root),
        "退出后不该还挂着同步根注册"
    );

    orbdrop_lib::server::stop_server(&state).await;
    credential::remove_peer(&peer).ok();
    let _ = std::fs::remove_dir_all(&share_root);
    let _ = std::fs::remove_dir_all(&data_dir);
}

/// 用资源管理器的复制引擎（`IFileOperation`）复制一项。
fn shell_copy(src: &std::path::Path, dest_dir: &std::path::Path) -> Result<(), String> {
    use windows::core::PCWSTR;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, IBindCtx, CLSCTX_ALL,
        COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::{
        FileOperation, IFileOperation, IFileOperationProgressSink, IShellItem,
        SHCreateItemFromParsingName, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT,
    };

    fn wide(path: &std::path::Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
    }

    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let result = (|| -> Result<(), String> {
            let op: IFileOperation =
                CoCreateInstance(&FileOperation, None, CLSCTX_ALL).map_err(|e| e.to_string())?;
            op.SetOperationFlags(FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI)
                .map_err(|e| e.to_string())?;
            let src_w = wide(src);
            let src_item: IShellItem =
                SHCreateItemFromParsingName(PCWSTR(src_w.as_ptr()), None::<&IBindCtx>)
                    .map_err(|e| format!("解析源: {e}"))?;
            let dest_w = wide(dest_dir);
            let dest_item: IShellItem =
                SHCreateItemFromParsingName(PCWSTR(dest_w.as_ptr()), None::<&IBindCtx>)
                    .map_err(|e| format!("解析落点: {e}"))?;
            op.CopyItem(
                &src_item,
                &dest_item,
                PCWSTR::null(),
                None::<&IFileOperationProgressSink>,
            )
            .map_err(|e| format!("CopyItem: {e}"))?;
            op.PerformOperations()
                .map_err(|e| format!("PerformOperations: {e}"))?;
            if op.GetAnyOperationsAborted().map_err(|e| e.to_string())?.as_bool() {
                return Err("shell 报告操作被取消".into());
            }
            Ok(())
        })();
        CoUninitialize();
        result
    }
}

/// 失败（panic）时也要收摊：否则每次跑挂的测试都会在本机留下一个同步根注册 —— 实测踩过这坑，
/// 六个失败运行留下六个（`%TEMP%` 里那几坨，得手动注销）。所以清理挂在一个 Drop 上，
/// 而不是只写在测试末尾。
struct Cleanup {
    data_dir: PathBuf,
    share_root: PathBuf,
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        // 幂等：正常跑完时末尾已经收过一遍（再收一次只是"目录不存在"）。
        mirror::shutdown();
        let _ = std::fs::remove_dir_all(&self.data_dir);
        let _ = std::fs::remove_dir_all(&self.share_root);
    }
}

/// 这个路径此刻是不是一个同步根。用 `BASIC`（8 字节）——`STANDARD` 是 1 KB 级的，
/// 缓冲区给小了会返回 `ERROR_MORE_DATA`，被读成"没注册"（实现里踩过这个坑）。
fn sync_root_registered(path: &std::path::Path) -> bool {
    use windows::core::PCWSTR;
    use windows::Win32::Storage::CloudFilters::{CfGetSyncRootInfoByPath, CF_SYNC_ROOT_INFO_BASIC};
    if !path.exists() {
        return false;
    }
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut buf = [0u8; 32];
    unsafe {
        CfGetSyncRootInfoByPath(
            PCWSTR(wide.as_ptr()),
            CF_SYNC_ROOT_INFO_BASIC,
            buf.as_mut_ptr() as *mut core::ffi::c_void,
            buf.len() as u32,
            None,
        )
    }
    .is_ok()
}

async fn wait_payload(state: &Arc<AppState>, ticket: &str) -> orbdrop_lib::drag::Payload {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        match state.drag.payload(ticket) {
            Ok(Some(payload)) => return payload,
            Ok(None) => {}
            Err(e) => panic!("拖拽准备失败: {e}"),
        }
        assert!(std::time::Instant::now() < deadline, "等拖拽内容超时");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}
