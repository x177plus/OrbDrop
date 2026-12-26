//! 系统剪贴板：`copy_text`（安卓上的写文字）与剪贴板同步用的读写原语。
//!
//! Android WebView 里 `navigator.clipboard` 永远拒绝写入，所以这两条都必须回原生；
//! 桌面端用 `arboard`（Windows/macOS/Linux），安卓用 `ClipboardPlugin`。
//!
//! 剪贴板同步只同步**当前这一份**文本/图片：不落盘、不写历史、不把正文写进日志。

#[cfg(desktop)]
use std::borrow::Cow;
#[cfg(mobile)]
use std::sync::OnceLock;
#[cfg(mobile)]
use tauri::plugin::{PluginHandle, TauriPlugin};
#[cfg(mobile)]
use tracing::warn;

/// 从系统剪贴板读出来的一份内容（已解码成统一形态）。
///
/// 图片统一成 RGBA8：Windows DIB、macOS TIFF、Android URI 到这一层都只剩像素。
#[derive(Debug, Clone)]
pub enum ClipContent {
    Text(String),
    Image {
        width: u32,
        height: u32,
        /// RGBA8，长度 = width * height * 4。
        rgba: Vec<u8>,
    },
}

#[cfg(desktop)]
static DESKTOP_LOCK: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

/// Linux（X11 / Wayland）的剪贴板内容由**持有它的进程**提供：arboard 的 `Clipboard` 一旦被
/// 丢弃，它那个负责应答选择请求的线程也会退出，刚写进去的内容随即从系统剪贴板消失。
/// 所以桌面 Linux 必须长期保留同一个 `Clipboard` 实例（arboard 文档明确要求）；其它平台
/// 剪贴板由系统持有，每次临时打开即可。此前每次读写都新建再丢弃，表现为“对端同步过来的
/// 文本在本机剪贴板里读不出来”。
#[cfg(target_os = "linux")]
static LINUX_CLIPBOARD: parking_lot::Mutex<Option<arboard::Clipboard>> =
    parking_lot::Mutex::new(None);

#[cfg(desktop)]
fn with_desktop_clipboard<T>(
    f: impl FnOnce(&mut arboard::Clipboard) -> Result<T, String>,
) -> Result<T, String> {
    let _guard = DESKTOP_LOCK.lock();
    #[cfg(target_os = "linux")]
    {
        let mut slot = LINUX_CLIPBOARD.lock();
        if slot.is_none() {
            *slot = Some(
                arboard::Clipboard::new().map_err(|e| format!("打开系统剪贴板失败：{e}"))?,
            );
        }
        let cb = slot.as_mut().expect("LINUX_CLIPBOARD 已初始化");
        f(cb)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let mut cb =
            arboard::Clipboard::new().map_err(|e| format!("打开系统剪贴板失败：{e}"))?;
        f(&mut cb)
    }
}

/// 读当前剪贴板（文本优先；没有文本时再尝试图片）。
///
/// 文本优先是有意的：带 `CF_DIB` + 文本的浏览器复制通常会同时给图片和 HTML/文字，
/// 而纯图片（截图、图片文件）没有普通文本。每 400ms 轮询时不在文本剪贴板上解图片，
/// 避免无谓的解码开销。
#[cfg(desktop)]
pub fn read_now() -> Result<Option<ClipContent>, String> {
    with_desktop_clipboard(|cb| {
        if let Ok(text) = cb.get_text() {
            if !text.is_empty() {
                return Ok(Some(ClipContent::Text(text)));
            }
        }
        match cb.get_image() {
            Ok(img)
                if img.width > 0
                    && img.height > 0
                    && img.bytes.len() == img.width * img.height * 4 =>
            {
                Ok(Some(ClipContent::Image {
                    width: img.width as u32,
                    height: img.height as u32,
                    rgba: img.bytes.into_owned(),
                }))
            }
            _ => Ok(None),
        }
    })
}

/// 读当前剪贴板（异步版；安卓不能同步等待原生插件回调，否则会把运行时线程堵死）。
pub async fn read_now_async() -> Result<Option<ClipContent>, String> {
    #[cfg(desktop)]
    {
        tokio::task::spawn_blocking(read_now)
            .await
            .map_err(|e| format!("剪贴板读取线程失败：{e}"))?
    }
    #[cfg(mobile)]
    {
        read_mobile_now_async().await
    }
    #[cfg(not(any(desktop, mobile)))]
    {
        Ok(None)
    }
}

/// 写一段文字到系统剪贴板（不带任何历史）。
#[cfg(desktop)]
pub fn write_text(text: &str) -> Result<(), String> {
    with_desktop_clipboard(|cb| {
        cb.set_text(text.to_string())
            .map_err(|e| format!("写系统剪贴板失败：{e}"))
    })
}

/// 异步写文字（安卓等待原生 `writeSync` 完成，不阻塞 WS 会话任务）。
pub async fn write_text_async(text: &str) -> Result<(), String> {
    #[cfg(desktop)]
    {
        let owned = text.to_string();
        tokio::task::spawn_blocking(move || write_text(&owned))
            .await
            .map_err(|e| format!("剪贴板写入线程失败：{e}"))?
    }
    #[cfg(mobile)]
    {
        write_mobile_text_async(text).await
    }
    #[cfg(not(any(desktop, mobile)))]
    {
        let _ = text;
        Err("当前平台不支持剪贴板写入".into())
    }
}

/// 把 RGBA8 图片写进系统剪贴板。
#[cfg(desktop)]
pub fn write_image_rgba(width: u32, height: u32, rgba: &[u8]) -> Result<(), String> {
    if width == 0 || height == 0 || rgba.len() != width as usize * height as usize * 4 {
        return Err("图片像素数据不合法".into());
    }
    with_desktop_clipboard(|cb| {
        cb.set_image(arboard::ImageData {
            width: width as usize,
            height: height as usize,
            bytes: Cow::Borrowed(rgba),
        })
        .map_err(|e| format!("写系统剪贴板图片失败：{e}"))
    })
}

/// 异步写图片（安卓原生插件需要 await）。
pub async fn write_image_rgba_async(width: u32, height: u32, rgba: &[u8]) -> Result<(), String> {
    #[cfg(desktop)]
    {
        let owned = rgba.to_vec();
        tokio::task::spawn_blocking(move || write_image_rgba(width, height, &owned))
            .await
            .map_err(|e| format!("剪贴板图片写入线程失败：{e}"))?
    }
    #[cfg(mobile)]
    {
        write_mobile_image_rgba_async(width, height, rgba).await
    }
    #[cfg(not(any(desktop, mobile)))]
    {
        let _ = (width, height, rgba);
        Err("当前平台不支持剪贴板图片写入".into())
    }
}

/// 安卓插件（只在安卓构建里挂，见 `lib.rs`）。
#[cfg(mobile)]
pub fn plugin() -> TauriPlugin<tauri::Wry> {
    tauri::plugin::Builder::new("orbdrop-clipboard")
        .setup(|_app, api| {
            // 类名与 Kotlin 那边的 `@TauriPlugin class ClipboardPlugin` 对应。
            let handle = api.register_android_plugin("com.x177plus.orbdrop", "ClipboardPlugin")?;
            if HANDLE.set(handle).is_err() {
                warn!("剪贴板插件重复注册：沿用第一份句柄");
            }
            Ok(())
        })
        .build()
}

/// 把一段文字写进系统剪贴板（Kotlin `ClipboardPlugin.writeText`）。
///
/// 失败时把原话交给调用方 —— 它会在界面上变成一条「复制失败：…」的 toast。
#[cfg(mobile)]
#[tauri::command]
pub async fn copy_text(text: String) -> Result<(), String> {
    let Some(handle) = HANDLE.get() else {
        return Err("剪贴板插件没注册上（内部错误）".into());
    };
    handle
        .run_mobile_plugin_async::<serde_json::Value>(
            "writeText",
            serde_json::json!({ "text": text }),
        )
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[cfg(mobile)]
static HANDLE: OnceLock<PluginHandle<tauri::Wry>> = OnceLock::new();

#[cfg(mobile)]
async fn read_mobile_now_async() -> Result<Option<ClipContent>, String> {
    // Activity 销毁后不能调 Android 插件（会 panic，release 是 abort）；通知模块那边
    // 已有同一套存活标记，复用它。
    if !crate::notify::ui_alive() {
        return Ok(None);
    }
    let Some(handle) = HANDLE.get() else {
        return Ok(None);
    };
    // 直接在运行时里 await 原生插件回调，绝不能再 `run_blocking`（那会把正在跑 WS 会话
    // 的 Tokio worker 同步堵死，手机侧收到剪贴板内容后整条长连接不再回应心跳）。
    let value = handle
        .run_mobile_plugin_async::<serde_json::Value>("readSync", serde_json::json!({}))
        .await
        .map_err(|e| e.to_string())?;
    let Some(obj) = value.as_object() else {
        return Ok(None);
    };
    let kind = obj.get("kind").and_then(|v| v.as_str()).unwrap_or("");
    if obj.get("self").and_then(|v| v.as_bool()).unwrap_or(false) {
        return Ok(None);
    }
    match kind {
        "text" => {
            let text = obj.get("text").and_then(|v| v.as_str()).unwrap_or("");
            if text.is_empty() {
                Ok(None)
            } else {
                Ok(Some(ClipContent::Text(text.to_string())))
            }
        }
        "image" => {
            let mime = obj.get("mime").and_then(|v| v.as_str()).unwrap_or("image/png");
            let b64 = obj.get("dataBase64").and_then(|v| v.as_str()).unwrap_or("");
            let bytes = base64::Engine::decode(
                &base64::engine::general_purpose::STANDARD,
                b64.as_bytes(),
            )
            .map_err(|e| format!("剪贴板图片解码失败：{e}"))?;
            let img = image::load_from_memory(&bytes)
                .map_err(|e| format!("剪贴板图片解析失败：{e}"))?
                .to_rgba8();
            let _ = mime;
            let (width, height) = img.dimensions();
            Ok(Some(ClipContent::Image {
                width,
                height,
                rgba: img.into_raw(),
            }))
        }
        _ => Ok(None),
    }
}

#[cfg(mobile)]
async fn write_mobile_text_async(text: &str) -> Result<(), String> {
    if !crate::notify::ui_alive() {
        return Err("界面已销毁，无法写剪贴板".into());
    }
    let Some(handle) = HANDLE.get() else {
        return Err("剪贴板插件没注册上（内部错误）".into());
    };
    handle
        .run_mobile_plugin_async::<serde_json::Value>(
            "writeSync",
            serde_json::json!({ "kind": "text", "text": text }),
        )
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[cfg(mobile)]
async fn write_mobile_image_rgba_async(width: u32, height: u32, rgba: &[u8]) -> Result<(), String> {
    if !crate::notify::ui_alive() {
        return Err("界面已销毁，无法写剪贴板".into());
    }
    let Some(handle) = HANDLE.get() else {
        return Err("剪贴板插件没注册上（内部错误）".into());
    };
    let img = image::RgbaImage::from_raw(width, height, rgba.to_vec())
        .ok_or_else(|| "图片像素数据不合法".to_string())?;
    let mut out = Vec::new();
    {
        let enc = image::codecs::png::PngEncoder::new_with_quality(
            &mut out,
            image::codecs::png::CompressionType::Fast,
            image::codecs::png::FilterType::Adaptive,
        );
        image::ImageEncoder::write_image(
            enc,
            img.as_raw(),
            width,
            height,
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|e| format!("图片编码失败：{e}"))?;
    }
    let b64 = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &out);
    handle
        .run_mobile_plugin_async::<serde_json::Value>(
            "writeSync",
            serde_json::json!({ "kind": "image", "mime": "image/png", "dataBase64": b64 }),
        )
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
}
