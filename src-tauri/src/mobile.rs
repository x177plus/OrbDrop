//! 移动端才有的后端命令。
//!
//! 收件索引已经移到两平台共用的 [`crate::inbox`]；这里只剩系统相关的修复与 Android 扩展。

use std::path::PathBuf;

#[cfg(mobile)]
use std::sync::OnceLock;
#[cfg(mobile)]
use tauri::plugin::{PluginHandle, TauriPlugin};
#[cfg(mobile)]
use tracing::warn;

use crate::state::AppState;

/// 列表最多列这么多条：手机屏幕上滚不完的东西没有价值，"最近 200 个"覆盖了真实用法。
const INBOX_LIMIT: usize = 200;

/// 修正一个只可能是"平台兜底"留下的下载目录。
///
/// 早先的 Android 构建把 Windows 那句兜底（`C:\\Users\\Default\\Desktop`）写了进去：那个路径
/// 不存在，于是"接收推送"会在那儿建目录并当场失败，而设置页里显示的还是一个用户既看不懂、
/// 也改不掉的怪路径。**只在移动端**做这件事，且只认"不是绝对 POSIX 路径"这一种：
/// 安卓上合法路径一定以 `/` 开头，用户自己挑的目录绝不会长成 Windows 那个样子。
/// 不拿"目录此刻不存在"当判据 —— 外置卡被拔掉的那一瞬间也不该被改写。
#[cfg(mobile)]
pub fn repair_download_dir(state: &AppState) {
    let mut config = state.config.lock();
    if config.download_dir.to_string_lossy().starts_with('/') {
        return;
    }
    config.download_dir = crate::config::default_download_dir();
    if let Err(e) = crate::config::save_config_at(&state.config_path, &config) {
        tracing::warn!("修正下载目录后落盘失败: {e}");
        return;
    }
    tracing::info!(dir = %config.download_dir.display(), "已把下载目录修正为应用私有收件目录");
}

/// 把"我们自己自动取名"留下的设备名换成现在取得到的好名字。
///
/// 两类历史值要换：
///
/// 1. **平台兜底串**（`OrbDrop-Mac`）：早先的 Android 构建没有取型号那一支，一路退到非
///    Windows 那句兜底 —— 那个名字在手机上没有任何意义（机器是安卓的），同一局域网里两台
///    手机还会重名；
/// 2. **型号本身**（`ABCD-1234` 这类型号代码）：紧接着那版拿 `ro.product.model` 当默认名，
///    而国行 ROM 的 `model` 是型号代码，名字认不出是哪台机器 —— 现在能取到厂商的市场名
///    （一个可读的市场名）或至少"品牌 + 型号"，该换成那个。
///
/// 判据在 `config::should_replace_auto_name` 里：**逐字节等于我们自己会写下的那几个值**才动，
/// 用户自己起过的名字一个字都不碰。
#[cfg(mobile)]
pub fn repair_device_name(state: &AppState) {
    // 一条属性都读不到时 `default_device_name` 会自己退回 "OrbDrop-Android"（仍是"平台兜底"，
    // 但至少不再冒充别的平台）。
    let fixed = crate::config::default_device_name();
    let mut config = state.config.lock();
    if !crate::config::should_replace_auto_name(&config.device_name, &fixed) {
        return;
    }
    let old = std::mem::replace(&mut config.device_name, fixed.clone());
    if let Err(e) = crate::config::save_config_at(&state.config_path, &config) {
        tracing::warn!("修正设备名后落盘失败: {e}");
        return;
    }
    tracing::info!(%old, %fixed, "已把自动取的设备名换成设备型号/厂商名");
}

// ── 「用系统应用打开一个文件」（`open_path`）─────────────────────────────────────

/// 文件打开插件的句柄。与 `notify` 那边同款：注册在插件 `setup` 那一刻，用在使用那一刻。
#[cfg(mobile)]
static OPEN_HANDLE: OnceLock<PluginHandle<tauri::Wry>> = OnceLock::new();

/// 「打开文件」插件（只在安卓构建里挂，见 `lib.rs`）。
#[cfg(mobile)]
pub fn open_plugin() -> TauriPlugin<tauri::Wry> {
    tauri::plugin::Builder::new("orbdrop-file-open")
        .setup(|_app, api| {
            // 类名与 Kotlin 那边的 `@TauriPlugin class FileOpenPlugin` 对应。
            let handle = api.register_android_plugin("com.x177plus.orbdrop", "FileOpenPlugin")?;
            if OPEN_HANDLE.set(handle).is_err() {
                warn!("文件打开插件重复注册：沿用第一份句柄");
            }
            Ok(())
        })
        .build()
}

/// 用系统应用打开一个路径（安卓侧）。
///
/// **为什么不用 `tauri_plugin_opener` 的 `open_path`**（桌面端那条路还在用它）：它移动端那一条
/// 把路径当**裸字符串**发给 Kotlin（`run_mobile_plugin("open", path.into())`），而 Kotlin 侧
/// `OpenArgs` 要的是 `{url, with}` 那个对象 —— Jackson 当场反序列化失败，也就是安卓上"打开"
/// 任何文件都只会拿到一个报错；就算参数形状对上，它递给 `ACTION_VIEW` 的也是没有 scheme、不带
/// MIME 的东西，系统解析不出 activity。细节与实测见 `FileOpenPlugin.kt` 与
/// `docs/p1-implementation.md` §20。
///
/// 自己这条走 FileProvider 的 `content://`（根声明在 `res/xml/file_paths.xml`）+ 按扩展名给的
/// MIME：`.apk` 因此落到系统安装器上 —— 也就是"收到 APK 点一下直接装"（F-109）。
#[cfg(mobile)]
pub async fn open_file(path: String) -> Result<(), String> {
    let Some(handle) = OPEN_HANDLE.get() else {
        return Err("文件打开插件没注册上（内部错误）".into());
    };
    handle
        .run_mobile_plugin_async::<serde_json::Value>(
            "openFile",
            serde_json::json!({ "path": path }),
        )
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
}

// ── 「把收件里的一份文件存进系统的相册 / 下载」（`save_file_to_phone`）────────────
//
// 私有目录里的文件只有本应用看得到：相册搜不到、微信/邮件这类"挑一张图"的选择器也挑不到。
// `open_file` 解决"用别的应用打开这一份"，这一条解决"让别的应用看见并拿去用"—— 复制一份进
// 系统媒体库（相册 / 音乐 / 下载）。机制与两条路的取舍见 `ExportFilePlugin.kt`。

/// 「保存到手机」插件的句柄（与文件打开同款：`setup` 那一刻注册，用的时候取）。
#[cfg(mobile)]
static EXPORT_HANDLE: OnceLock<PluginHandle<tauri::Wry>> = OnceLock::new();

/// 「保存到手机」插件（只在安卓构建里挂，见 `lib.rs`）。
#[cfg(mobile)]
pub fn export_plugin() -> TauriPlugin<tauri::Wry> {
    tauri::plugin::Builder::new("orbdrop-export-file")
        .setup(|_app, api| {
            // 类名与 Kotlin 那边的 `@TauriPlugin class ExportFilePlugin` 对应。
            let handle = api.register_android_plugin("com.x177plus.orbdrop", "ExportFilePlugin")?;
            if EXPORT_HANDLE.set(handle).is_err() {
                warn!("保存到手机插件重复注册：沿用第一份句柄");
            }
            Ok(())
        })
        .build()
}

/// 「保存到手机」的结果。
///
/// `place` 是**给人看的那一档落点**：`gallery`（相册：图片与视频）、`music`（音乐）、
/// `downloads`（下载：其余类型）—— 前三条是 Android 10+ 写媒体库时的固定子目录；
/// `chosen` 是 Android 9 及以下那条系统「保存到」对话框（落点是用户自己挑的）。
#[cfg(mobile)]
#[derive(serde::Serialize)]
pub struct SavedFile {
    /// `false` = 用户在系统对话框里按了返回。**不是错误**：界面什么都不该提示。
    pub saved: bool,
    pub place: String,
}

/// 安卓：把一份应用私有目录里的文件复制进系统共享存储，让别的应用看得见它。
///
/// Android 10+ 直写 MediaStore（`Pictures|Movies|Music|Download` 下的 `OrbDrop/`，重名按
/// `名字 (1).ext` 排开），不需要任何权限；9 及以下开系统的 `ACTION_CREATE_DOCUMENT`，
/// 用户挑落点，同样不需要权限。源文件的路径闸门由原生侧 `AppFiles` 收口（与 `open_file`
/// 同一份判据）。
///
/// `name` 是界面上那一份的**显示名**（收件项的文件名 / 会话里那张图的名字）。它决定共享存储
/// 里叫什么、也决定 MIME 与落点（相册还是下载），所以不能拿路径的文件名顶替 —— 会话图片的
/// 路径是 `chat-vault/blobs/<消息 id>.bin`（见下一段）。
///
/// **实况照片**：Android 10+ 且设备在安全支持范围（Google/Pixel 与满足门槛的小米 HyperOS，
/// 见 [`crate::live_convert::resolve_target`]）时，把源 Live 容器转换成目标相册可播放的
/// Motion Photo 容器（`_MP.jpg`）再写 MediaStore，并把 `live = true` 传给原生那一跳；不在
/// 范围、拿不到设备 profile、转换失败或源带 GainMap 时一律按原文件保存，保存流程不失败。
#[cfg(mobile)]
pub async fn save_file_to_phone(
    path: String,
    name: Option<String>,
    cache_root: Option<PathBuf>,
) -> Result<SavedFile, String> {
    let Some(handle) = EXPORT_HANDLE.get() else {
        return Err("保存到手机插件没注册上（内部错误）".into());
    };
    // 设备 profile 只用来判断是否自动转换实况容器；读不到就按原文件保存（低风险回退）。
    let profile = fetch_device_profile(handle).await;
    let data_root = crate::config::data_dir();
    let temp_root = data_root.join("export");
    let source = PathBuf::from(&path);
    // 与 Live 解析共用同一个并发闸（移动端 1 个/桌面 2 个）：转换同样会读整份源并持有
    // 源 + 去 XMP 主图 + 输出，不共用闸时多张 Live 并发保存会把峰值内存顶爆。
    let parse_permit = crate::live::acquire_parse_permit()
        .await
        .map_err(|e| format!("准备保存失败：{e}"))?;
    // 读盘/解封装/转换挪到阻塞池：一份 8 MB 的图在慢存储上也会占住一个 runtime 线程。
    // 原始路径先按与 Kotlin `AppFiles.requireOwned` 同口径做 canonical 归属校验，再读/解/转换。
    let (prepared, converted) = tauri::async_runtime::spawn_blocking(move || {
        let _parse_permit = parse_permit;
        let source = crate::export::ensure_owned_source(&source, &data_root, cache_root.as_deref())?;
        let prepared = crate::export::prepare_export(&source, name.as_deref(), &temp_root)?;
        let mut converted = None;
        if let Some(profile) = profile.as_ref() {
            if let Some(c) =
                crate::live_convert::convert_for_save(&prepared.path, &prepared.name, profile)
            {
                match prepared.with_replaced_bytes(c.name, &c.bytes, &temp_root) {
                    Ok(copy) => converted = Some(copy),
                    Err(e) => {
                        warn!("实况转换文件落盘失败，回退原文件：{e}");
                    }
                }
            }
        }
        Ok::<_, String>((prepared, converted))
    })
    .await
    .map_err(|e| format!("准备保存失败：{e}"))??;
    let converted_present = converted.is_some();
    let converted_args = converted
        .as_ref()
        .map(|c| (c.path.to_string_lossy().into_owned(), c.name.clone()));
    let original_args = (
        prepared.path.to_string_lossy().into_owned(),
        prepared.name.clone(),
    );
    // 转换副本保存失败且 Kotlin 已确认清理占位（未发布）时，回退用原文件再保存一次；
    // 两次都失败如实报错。避免重复相册项。
    let value = crate::export::save_with_live_fallback(converted_present, move |use_converted| {
        let handle = handle;
        let (path, name) = if use_converted {
            converted_args
                .clone()
                .expect("converted_present 时一定有转换副本参数")
        } else {
            original_args.clone()
        };
        async move {
            handle
                .run_mobile_plugin_async::<serde_json::Value>(
                    "saveToPublic",
                    serde_json::json!({
                        "path": path,
                        "name": name,
                        "live": use_converted,
                    }),
                )
                .await
                .map_err(|e| crate::export::LiveSaveError::from_plugin_error(&e.to_string()))
        }
    })
    .await?;
    // 两份 `PreparedExport` 在这里析构：解封装/转换用的临时目录（如果建了）随之删掉。
    drop(converted);
    drop(prepared);
    Ok(SavedFile {
        saved: value["saved"].as_bool().unwrap_or(false),
        place: value["place"].as_str().unwrap_or_default().to_string(),
    })
}

/// 读设备 profile（`ExportFilePlugin.deviceProfile`，只读）。失败返回 `None` 并记日志 ——
/// 调用方据此回退原文件保存，不因为拿不到设备信息而让保存失败。
#[cfg(mobile)]
async fn fetch_device_profile(
    handle: &PluginHandle<tauri::Wry>,
) -> Option<crate::live_convert::DeviceProfile> {
    match handle
        .run_mobile_plugin_async::<crate::live_convert::DeviceProfile>(
            "deviceProfile",
            serde_json::json!({}),
        )
        .await
    {
        Ok(profile) => Some(profile),
        Err(e) => {
            warn!("读取设备 profile 失败，按原文件保存：{e}");
            None
        }
    }
}

// ── 「把输入法剪贴板里的那张图拷成暂存文件」（`resolve_image_uri`）─────────────────

/// 粘贴图片插件的句柄（与文件打开那条路同一个形状：`setup` 那一刻注册，用的时候取）。
#[cfg(mobile)]
static PASTE_HANDLE: OnceLock<PluginHandle<tauri::Wry>> = OnceLock::new();

/// 「粘贴图片」插件（只在安卓构建里挂，见 `lib.rs`）。
#[cfg(mobile)]
pub fn paste_plugin() -> TauriPlugin<tauri::Wry> {
    tauri::plugin::Builder::new("orbdrop-paste-image")
        .setup(|_app, api| {
            // 类名与 Kotlin 那边的 `@TauriPlugin class PasteImagePlugin` 对应。
            let handle = api.register_android_plugin("com.x177plus.orbdrop", "PasteImagePlugin")?;
            if PASTE_HANDLE.set(handle).is_err() {
                warn!("粘贴图片插件重复注册：沿用第一份句柄");
            }
            Ok(())
        })
        .build()
}

/// 安卓：把一个**别的应用给的图片 URI**（输入法剪贴板往输入框里插图时给的就是 `content://`）
/// 拷成一份暂存文件，返回它的路径。
///
/// 为什么非要过原生这一跳：`content://` 那串 URL 在 WebView 的 JS 里**读不出来**（它属于
/// ContentResolver，不是网页能取的地址），而会话里"发图片"走的是推送 —— 推送只认本机真实
/// 路径。拷到应用自己的缓存目录之后，那条路与桌面端粘贴的字节完全一致（同一个
/// `paste::paste_dir`... 不，桌面端落系统临时目录、这里落缓存目录，但**对推送而言都只是
/// 一个本机路径**，见 `transfer::manifest_for_paths`）。
#[cfg(mobile)]
pub async fn resolve_image_uri(uri: String) -> Result<PickedImage, String> {
    let Some(handle) = PASTE_HANDLE.get() else {
        return Err("粘贴图片插件没注册上（内部错误）".into());
    };
    let value = handle
        .run_mobile_plugin_async::<serde_json::Value>(
            "resolveImage",
            serde_json::json!({ "uri": uri }),
        )
        .await
        .map_err(|e| e.to_string())?;
    // Kotlin 那边回的是 `{path, size}`（`Plugin.resolve` 收 `JSObject?`，塞不了裸字符串）。
    let path = value["path"]
        .as_str()
        .map(|s| s.to_string())
        .ok_or_else(|| "原生那一跳没给出暂存路径".to_string())?;
    Ok(PickedImage {
        path,
        size: value["size"].as_u64().unwrap_or(0),
    })
}

/// 原生那一跳拷回来的东西：暂存路径 + 字节数（会话里那条气泡要显示"多大"，而这一层是唯一
/// 知道的地方 —— 少了它那条气泡会写「0 B」）。
#[cfg(mobile)]
#[derive(serde::Serialize)]
pub struct PickedImage {
    pub path: String,
    pub size: u64,
}

// ── 「会话里那颗＋：从系统选择器里挑图片 / 文件」（`pick_files`）──────────────────

/// 系统选择器插件的句柄（与文件打开、粘贴图片同款：插件 `setup` 那一刻注册，用的时候取）。
#[cfg(mobile)]
static PICK_HANDLE: OnceLock<PluginHandle<tauri::Wry>> = OnceLock::new();

/// 「选图片 / 选文件」插件（只在安卓构建里挂，见 `lib.rs`）。
#[cfg(mobile)]
pub fn pick_plugin() -> TauriPlugin<tauri::Wry> {
    tauri::plugin::Builder::new("orbdrop-pick-file")
        .setup(|_app, api| {
            // 类名与 Kotlin 那边的 `@TauriPlugin class PickFilePlugin` 对应。
            let handle = api.register_android_plugin("com.x177plus.orbdrop", "PickFilePlugin")?;
            if PICK_HANDLE.set(handle).is_err() {
                warn!("选文件插件重复注册：沿用第一份句柄");
            }
            Ok(())
        })
        .build()
}

/// 原生选择器交回来的一项。
///
/// `name` 是系统给的**真实名字**（`OpenableColumns.DISPLAY_NAME`）：会话里那条文件气泡、对端
/// 落盘的那一份都写它，用户才认得出"我发的是哪一张"；`size` 以拷好的那份文件为准（有些
/// provider 不报大小）；`mime` 给界面判"这是不是图片"（推送与图片消息是两条路）。
#[cfg(mobile)]
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PickedFile {
    pub path: String,
    pub name: String,
    pub size: u64,
    pub mime: String,
    /// 这一项是一整棵目录（原生已经把整棵树拷进缓存，`path` 是那棵树的根）。
    ///
    /// 界面据此把它标成"文件夹"（会话里那条气泡 / 推送卡），并让推送按目录建清单
    /// （`transfer::manifest_for_named_paths` 看的是路径本身，不读这个标志）。
    pub is_dir: bool,
    /// 准备目录时**跳过的子项数**（读不到的项；单文件恒为 0）。
    ///
    /// 一棵几千项的树里有个别取不下来的项不该让整次发送失败（与桌面端走查同一条取舍），
    /// 但界面必须说一声 —— 悄悄少几项比报错更坏。见 `PickFilePlugin.copyTreeToCache`。
    pub skipped: u64,
}

/// 安卓：开一次系统选择器（`kind` = `"image"`、`"file"` 或 `"folder"`），把选中的几项拷成应用
/// 缓存里的暂存文件/目录，返回它们的路径 / 名字 / 大小。
///
/// **为什么必须有这一跳**：桌面端那颗「＋」开的是自绘的本机文件浏览器（`fs_browse` 那几条命令
/// 全被 `#[cfg(desktop)]` 门控），安卓上没有对等物 —— 分区存储不给"按路径列共享存储"，非媒体
/// 文件连读都读不到，只能走 SAF 的 URI 读授权。而发文件（推送）与发图片（会话消息）只认本机
/// **真实路径**，所以 URI 必须在原生这一侧换成文件，界面拿到的才是一条能直接进
/// `push_paths` / `chat_send_image` 的路径（与粘贴图片那条路同一个形状，见 `resolve_image_uri`）。
///
/// `"folder"` 走的是系统的目录选择器（`ACTION_OPEN_DOCUMENT_TREE`），回来的是**一整棵树的读
/// 授权**；原生按那棵树递归拷贝，保留目录结构（空目录不落文件、空文件照收），根路径就是界面
/// 拿到的那一条 `path`。`is_dir` = true，`skipped` = 读不到而跳过的子项数（界面会提示）。
/// 一棵目录只回一项（系统不支持目录多选）；`size` 是树里所有文件的和。
///
/// **取消不是错误**：用户在系统选择器里按返回键，Kotlin 回一份空表 —— 这里原样返回空 `Vec`，
/// 界面据此什么都不做（写成一个错误的话，用户每次反悔都会看到一条"失败"提示）。
#[cfg(mobile)]
pub async fn pick_files(kind: String) -> Result<Vec<PickedFile>, String> {
    let Some(handle) = PICK_HANDLE.get() else {
        return Err("选文件插件没注册上（内部错误）".into());
    };
    let value = handle
        .run_mobile_plugin_async::<serde_json::Value>("pick", serde_json::json!({ "kind": kind }))
        .await
        .map_err(|e| e.to_string())?;
    Ok(picked_files_from(&value))
}

/// 原生交回来的 `{ "files": [...] }` → `Vec<PickedFile>`（选择器与系统分享共用这一份解析）。
#[cfg(mobile)]
fn picked_files_from(value: &serde_json::Value) -> Vec<PickedFile> {
    let Some(items) = value["files"].as_array() else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|it| {
            let path = it["path"].as_str()?.to_string();
            Some(PickedFile {
                name: it["name"].as_str().unwrap_or_default().to_string(),
                size: it["size"].as_u64().unwrap_or(0),
                mime: it["mime"].as_str().unwrap_or_default().to_string(),
                is_dir: it["isDir"].as_bool().unwrap_or(false),
                skipped: it["skipped"].as_u64().unwrap_or(0),
                path,
            })
        })
        .collect()
}

// ── 系统分享目标：相册图片 / 文件管理器文件「分享到 OrbDrop」──────────────────

/// 系统分享插件句柄（`ShareTargetPlugin.kt`）。
#[cfg(mobile)]
static SHARE_HANDLE: OnceLock<PluginHandle<tauri::Wry>> = OnceLock::new();

/// 系统分享目标插件（只在安卓构建里挂，见 `lib.rs`）。
#[cfg(mobile)]
pub fn share_plugin() -> TauriPlugin<tauri::Wry> {
    tauri::plugin::Builder::new("orbdrop-share-target")
        .setup(|_app, api| {
            // 类名与 Kotlin 那边的 `@TauriPlugin class ShareTargetPlugin` 对应。
            let handle = api.register_android_plugin("com.x177plus.orbdrop", "ShareTargetPlugin")?;
            if SHARE_HANDLE.set(handle).is_err() {
                warn!("系统分享插件重复注册：沿用第一份句柄");
            }
            Ok(())
        })
        .build()
}

/// 安卓：把系统分享（`MainActivity` 收下的 `ACTION_SEND` / `ACTION_SEND_MULTIPLE` URI）从原生
/// 队列里取出来，原样拷成 `cacheDir/pick/` 下的暂存文件，返回路径 / 名字 / 大小。
///
/// 与 `pick_files` 共用 `PickedFile` 形状：字节直拷，不解码、不压缩（相册分享的原图原样保留）。
/// 队列为空时回空表（界面重复通知/重试时是正常情况）；分享的 URI 读授权只跟那一次 Intent 走，
/// 所以必须在 `take_shared_files` 里立刻拷走。
#[cfg(mobile)]
pub async fn take_shared_files() -> Result<Vec<PickedFile>, String> {
    let Some(handle) = SHARE_HANDLE.get() else {
        return Err("系统分享插件没注册上（内部错误）".into());
    };
    let value = handle
        .run_mobile_plugin_async::<serde_json::Value>("takeShared", serde_json::json!({}))
        .await
        .map_err(|e| e.to_string())?;
    Ok(picked_files_from(&value))
}

// ── 安卓作为共享方：所有文件访问 + 真实路径选择器 ─────────────────────────────

/// 「所有文件访问」/ 路径选择器插件的句柄（与文件选择、应用列表同款）。
#[cfg(mobile)]
static SHARE_STORAGE_HANDLE: OnceLock<PluginHandle<tauri::Wry>> = OnceLock::new();

/// 「共享存储」插件（只在安卓构建里挂，见 `lib.rs`）。
#[cfg(mobile)]
pub fn share_storage_plugin() -> TauriPlugin<tauri::Wry> {
    tauri::plugin::Builder::new("orbdrop-share-storage")
        .setup(|_app, api| {
            // 类名与 Kotlin 那边的 `@TauriPlugin class ShareStoragePlugin` 对应。
            let handle =
                api.register_android_plugin("com.x177plus.orbdrop", "ShareStoragePlugin")?;
            if SHARE_STORAGE_HANDLE.set(handle).is_err() {
                warn!("共享存储插件重复注册：沿用第一份句柄");
            }
            Ok(())
        })
        .build()
}

/// 安卓「所有文件访问」的状态。`supported = false` 表示系统低于 Android 11，不能直接共享
/// 真实目录（界面据此明确提示，不退到行为不一致的老权限分支）。
#[cfg(mobile)]
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AndroidShareState {
    pub supported: bool,
    pub granted: bool,
    pub sdk: u32,
}

/// 共享存储的一个根（内部存储 / SD 卡）。
#[cfg(mobile)]
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AndroidShareRoot {
    pub name: String,
    pub path: String,
}

/// 路径选择器里的一行。`size` 只对文件有意义（目录恒为 0）；`modified` 是 epoch 毫秒。
#[cfg(mobile)]
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AndroidShareEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified: u64,
}

/// `list` 的一层结果；`parent` 为空表示已经在某个存储根上。
#[cfg(mobile)]
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AndroidShareListing {
    pub entries: Vec<AndroidShareEntry>,
    pub parent: Option<String>,
    /// 这一层超过原生侧的上限（500 项），界面要提示"还有更多"。
    pub truncated: bool,
}

#[cfg(mobile)]
fn share_storage_handle() -> Result<&'static PluginHandle<tauri::Wry>, String> {
    SHARE_STORAGE_HANDLE
        .get()
        .ok_or_else(|| "共享存储插件没注册上（内部错误）".to_string())
}

/// 安卓：读「所有文件访问」是否已授予（只在 Android 11+ 有意义）。
#[cfg(mobile)]
#[tauri::command]
pub async fn android_share_state() -> Result<AndroidShareState, String> {
    let value = share_storage_handle()?
        .run_mobile_plugin_async::<serde_json::Value>("state", serde_json::json!({}))
        .await
        .map_err(|e| e.to_string())?;
    Ok(AndroidShareState {
        supported: value["supported"].as_bool().unwrap_or(false),
        granted: value["granted"].as_bool().unwrap_or(false),
        sdk: value["sdk"].as_u64().unwrap_or(0) as u32,
    })
}

/// 安卓：打开系统的「所有文件访问」页。用户在系统页里授权后回来，界面重读
/// `android_share_state` —— 这里不假装知道结果。
#[cfg(mobile)]
#[tauri::command]
pub async fn android_share_request() -> Result<(), String> {
    share_storage_handle()?
        .run_mobile_plugin_async::<serde_json::Value>("request", serde_json::json!({}))
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// 安卓：共享存储的根列表。权限没授时原生那一跳会拒绝，界面据此引导去授权。
#[cfg(mobile)]
#[tauri::command]
pub async fn android_share_roots() -> Result<Vec<AndroidShareRoot>, String> {
    let value = share_storage_handle()?
        .run_mobile_plugin_async::<serde_json::Value>("roots", serde_json::json!({}))
        .await
        .map_err(|e| e.to_string())?;
    let Some(items) = value["roots"].as_array() else {
        return Ok(Vec::new());
    };
    Ok(items
        .iter()
        .filter_map(|it| {
            Some(AndroidShareRoot {
                name: it["name"].as_str()?.to_string(),
                path: it["path"].as_str()?.to_string(),
            })
        })
        .collect())
}

/// 安卓：列一层共享存储目录。路径由原生侧再校验一次（必须落在某个存储根下），
/// 前端传上来的字符串不可信。
#[cfg(mobile)]
#[tauri::command]
pub async fn android_share_list(path: String) -> Result<AndroidShareListing, String> {
    let value = share_storage_handle()?
        .run_mobile_plugin_async::<serde_json::Value>(
            "list",
            serde_json::json!({ "path": path }),
        )
        .await
        .map_err(|e| e.to_string())?;
    let entries = value["entries"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|it| {
                    Some(AndroidShareEntry {
                        name: it["name"].as_str()?.to_string(),
                        path: it["path"].as_str()?.to_string(),
                        is_dir: it["isDir"].as_bool().unwrap_or(false),
                        size: it["size"].as_u64().unwrap_or(0),
                        modified: it["modified"].as_u64().unwrap_or(0),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(AndroidShareListing {
        entries,
        parent: value["parent"].as_str().map(str::to_string),
        truncated: value["truncated"].as_bool().unwrap_or(false),
    })
}

// ── 「发送应用」：列出设备上已安装的应用（`list_installed_apps`）──────────────────

/// 应用列表插件的句柄（与文件打开、粘贴图片同款：插件 `setup` 那一刻注册，用的时候取）。
#[cfg(mobile)]
static APPS_HANDLE: OnceLock<PluginHandle<tauri::Wry>> = OnceLock::new();

/// 「已安装应用」插件（只在安卓构建里挂，见 `lib.rs`）。
#[cfg(mobile)]
pub fn apps_plugin() -> TauriPlugin<tauri::Wry> {
    tauri::plugin::Builder::new("orbdrop-installed-apps")
        .setup(|_app, api| {
            // 类名与 Kotlin 那边的 `@TauriPlugin class InstalledAppsPlugin` 对应。
            let handle =
                api.register_android_plugin("com.x177plus.orbdrop", "InstalledAppsPlugin")?;
            if APPS_HANDLE.set(handle).is_err() {
                warn!("应用列表插件重复注册：沿用第一份句柄");
            }
            Ok(())
        })
        .build()
}

/// 设备上一个已安装的应用（会话里「＋」→「应用」那张表的一行）。
///
/// `path` 是**它自己的 `base.apk`**（`/data/app/…/base.apk`，不需要 root 就读得到，见
/// `InstalledAppsPlugin.kt`）。我们**不拷**它：推送那条路只认"本机路径"，而清单里那份
/// "对端看到的名字"是另一件事 —— 发送时把 `file_name` 当覆盖名交给 `push_paths`
/// （见 `transfer::manifest_for_named_paths`），源路径一个字节都不动。
#[cfg(mobile)]
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledApp {
    /// 应用自己声明的显示名（可以带 `:`、可以很长、可以是别的语言）。
    pub label: String,
    pub package_name: String,
    /// 可能为空：有的应用就是不写版本名。
    pub version_name: String,
    pub version_code: i64,
    /// `base.apk` 的绝对路径。
    pub path: String,
    pub size: u64,
    /// 落盘名（后端拼好并**净化过**）：`应用名_versionName(versionCode)_包名.apk`。
    ///
    /// 在**这里**拼而不是在 Kotlin 里拼：净化判据（哪些字符会让对端整次接收判失败）住在这边
    /// （`transfer::resume::sanitize_file_name`），两处各写一套迟早分叉。界面拿到它只负责显示
    /// 与原样交回，不再自己拼一次。
    pub file_name: String,
    /// 拆包安装（AAB）：单发 `base.apk` 对端多半装不上（`INSTALL_FAILED_MISSING_SPLIT`），
    /// 界面据此在那一行标出来 —— 不标就是"发过去对方点开报错，用户以为功能坏了"。
    pub has_splits: bool,
}

/// 安卓：列出这台设备上**有桌面图标**的应用（会话里「＋」→「应用」）。
///
/// 原生命令那一趟是只读的（`queryIntentActivities` + 每包一次 `getPackageInfo` + 一次 `stat`，
/// 见 `InstalledAppsPlugin.kt`）；这一层只做两件事：**拼落盘名**（净化在这里，与接收侧的闸门
/// 同一份判据）与把 Kotlin 的 `JSObject` 翻成 Rust 结构。
#[cfg(mobile)]
pub async fn list_installed_apps() -> Result<Vec<InstalledApp>, String> {
    let Some(handle) = APPS_HANDLE.get() else {
        return Err("应用列表插件没注册上（内部错误）".into());
    };
    let value = handle
        .run_mobile_plugin_async::<serde_json::Value>("list", serde_json::json!({}))
        .await
        .map_err(|e| e.to_string())?;
    let Some(items) = value["apps"].as_array() else {
        return Ok(Vec::new());
    };
    Ok(items
        .iter()
        .filter_map(|it| {
            let path = it["path"].as_str()?.to_string();
            let label = it["label"].as_str().unwrap_or_default().to_string();
            let version_name = it["versionName"].as_str().unwrap_or_default().to_string();
            let version_code = it["versionCode"].as_i64().unwrap_or(0);
            let package_name = it["packageName"].as_str().unwrap_or_default().to_string();
            Some(InstalledApp {
                file_name: crate::transfer::resume::apk_file_name(
                    &label,
                    &version_name,
                    version_code,
                    &package_name,
                ),
                label,
                package_name,
                version_name,
                version_code,
                size: it["size"].as_u64().unwrap_or(0),
                has_splits: it["hasSplits"].as_bool().unwrap_or(false),
                path,
            })
        })
        .collect())
}

/// 安卓：取一个应用的图标（`data:image/png;base64,…`，F-119）。
///
/// **按行按需取**，不是列表那一趟一起给：一百多个图标一起画、一起塞进一次返回值，会把"打开
/// 这张表"变成一次几百毫秒的等待，而图标是"看得见才需要"的东西（界面上那一行先显示首字母，
/// 图标随后补上，取过的在两端都缓存 —— 见 `InstalledAppsPlugin.kt` 与 `src/mobile/appIcons.ts`）。
///
/// 失败如实返回错误（正在卸载、图标坏了）：界面那一行退回首字母 —— 一张表不该因为某一行没有
/// 图标就空一块。
#[cfg(mobile)]
pub async fn app_icon(package_name: String) -> Result<String, String> {
    let Some(handle) = APPS_HANDLE.get() else {
        return Err("应用列表插件没注册上（内部错误）".into());
    };
    let value = handle
        .run_mobile_plugin_async::<serde_json::Value>(
            "icon",
            serde_json::json!({ "packageName": package_name }),
        )
        .await
        .map_err(|e| e.to_string())?;
    value["icon"]
        .as_str()
        .map(|s| s.to_string())
        .ok_or_else(|| "原生那一跳没给出图标".to_string())
}

// ── 「引擎太旧时，一键去应用商店更新 WebView」────────────────────────────────────

/// 商店打开插件的句柄（与文件打开、粘贴图片同款：插件 `setup` 那一刻注册，用的时候取）。
#[cfg(mobile)]
static STORE_HANDLE: OnceLock<PluginHandle<tauri::Wry>> = OnceLock::new();

/// 「打开应用商店」插件。
///
/// 与前面两个插件不同，它的入口是**导航钩子**而不是一条命令 —— 需要它的那一刻，前端恰好是死的：
/// 引擎低于下限时入口 module 连解析都过不去（产物里带 `??=`，Chrome 85 起），界面里那套 IPC 根本
/// 不存在。页面上唯一还能点的东西是 `static/engine-floor.js`（ES5）画的浮层，它只能发出一次
/// **导航**（`market://details?id=com.google.android.webview`）。wry 的 Android `WebViewClient`
/// 把每一次导航都交给 Rust（`shouldOverride` → 插件的 `on_navigation`），于是这里把那次导航截住，
/// 换成系统 Intent（Kotlin 侧的 `StoreOpenPlugin.openStore`）。
///
/// **拦下而不是放行**：`market://` 这个 scheme WebView 自己加载不了（unknown scheme），放行只会得到一个
/// 空白页加一行错误。`https://play.google.com/...` 一并接住：浮层上的链接是 `market://`，但用户也可能
/// 直接点到 Play 的网页版，而那个地址在 WebView 里只会换掉界面（这个界面没有后退按钮可退）。
#[cfg(mobile)]
pub fn store_plugin() -> TauriPlugin<tauri::Wry> {
    tauri::plugin::Builder::new("orbdrop-store-open")
        .on_navigation(|_webview, url| {
            if !is_store_url(url) {
                return true; // 别的导航照旧，我们只认这一种
            }
            let Some(handle) = STORE_HANDLE.get().cloned() else {
                warn!("商店插件没注册上：导航被拦下了，但没人接手");
                return false;
            };
            let target = url.as_str().to_string();
            // 同步那条 `run_mobile_plugin` 会阻塞调用线程等 Kotlin 回话，而这里正是 WebView 的主线程
            // 回调（Kotlin 那边发 Intent 也要主线程）—— 只能用异步那条，否则当场死锁。
            tauri::async_runtime::spawn(async move {
                if let Err(e) = handle
                    .run_mobile_plugin_async::<serde_json::Value>(
                        "openStore",
                        serde_json::json!({ "url": target }),
                    )
                    .await
                {
                    warn!("打开应用商店失败：{e}");
                }
            });
            false
        })
        .setup(|_app, api| {
            // 类名与 Kotlin 那边的 `@TauriPlugin class StoreOpenPlugin` 对应。
            let handle = api.register_android_plugin("com.x177plus.orbdrop", "StoreOpenPlugin")?;
            if STORE_HANDLE.set(handle).is_err() {
                warn!("商店插件重复注册：沿用第一份句柄");
            }
            Ok(())
        })
        .build()
}

/// 这条导航该不该交给系统去开：应用商店的 scheme，以及 Play 的网页版。
#[cfg(mobile)]
fn is_store_url(url: &tauri::Url) -> bool {
    url.scheme() == "market"
        || (url.scheme() == "https" && url.host_str() == Some("play.google.com"))
}
