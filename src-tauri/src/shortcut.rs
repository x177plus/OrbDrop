//! 全局显隐快捷键（F-03）：桌面端唯一一个**窗口外**的键盘入口。
//!
//! 为什么是全局键而不是窗口内按键：悬浮球窗口不占任务栏，用户按下快捷键那一刻焦点通常
//! 在别的程序里；窗口内监听要先点一下悬浮球，那就不是"快速展开/收起"了。
//!
//! 本模块只做三件事：
//! 1. 把配置里的组合注册成 `tauri-plugin-global-shortcut` 的系统热键；
//! 2. 按下时判断窗口是不是被系统藏起来/最小化，决定是"叫回来并展开"还是"纯粹切换"；
//! 3. 给设置页提供注册状态与"录制新键"时的临时注销/恢复。
//!
//! **展开/收起本身仍由界面决定**：后端不存 `expanded` 这份状态。热键只发事件，
//! 界面按自己的 `opening` / `closing` 闸门排队执行 —— 两处各存一份必然分叉。

use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut};
use tracing::{debug, info, warn};

use crate::config::{self, AppSettings};
use crate::state::AppState;
use crate::ws::events::ui::ORB_HOTKEY;

/// 防连击窗口：系统在按住键时可能补发 `Pressed`，两次太近只算一次。
const PRESS_DEBOUNCE: Duration = Duration::from_millis(180);

/// 当前**确实注册成功**的规范组合。`None` = 没注册（禁用 / 启动时注册失败）。
static ACTIVE: Mutex<Option<String>> = Mutex::new(None);
/// 录制新键期间临时卸下来的旧值：取消录制时按它恢复。`None` = 不在录制。
static CAPTURE_PREV: Mutex<Option<String>> = Mutex::new(None);
/// 最近一次注册/注销失败的原因，设置页用它显示"未生效"。
static LAST_ERROR: Mutex<Option<String>> = Mutex::new(None);
/// 上一次按下事件的时刻（防连击）。
static LAST_PRESS: Mutex<Option<Instant>> = Mutex::new(None);

/// 设置页看到的热键状态。`configured` 是落盘值，`active` 是真正注册成功的那一个；
/// 两者不一致（且 `error` 非空）= 配置了但没生效。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShortcutStatus {
    pub configured: String,
    pub active: Option<String>,
    pub default_shortcut: String,
    pub error: Option<String>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // 只读写几个短小值，没有跨线程调用发生在持锁期间；锁中毒时按内容继续，
    // 不让一次别的线程 panic 把设置页和热键一起卡死。
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn set_error(error: Option<String>) {
    *lock(&LAST_ERROR) = error;
}

fn parse_shortcut(raw: &str) -> Result<Shortcut, String> {
    raw.trim()
        .parse::<Shortcut>()
        .map_err(|e| format!("无法识别的快捷键：{e}"))
}

/// 把用户/配置里的写法收成解析器规范形式；`""` 表示禁用。
///
/// 校验在这里做而不是只在前端：配置文件是手改得动的，设置页的录制也不是唯一入口。
pub fn normalize(raw: &str) -> Result<String, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(String::new());
    }
    if raw.len() > 64 {
        return Err("快捷键太长".into());
    }
    let shortcut = parse_shortcut(raw)?;
    validate(&shortcut)?;
    Ok(shortcut.to_string())
}

/// 全局键会吃掉所有程序里的这个组合，所以只接受**明确修饰键 + 一个主键**，
/// 且拒绝系统保留/高频导航键。宁可让用户换一个，也不让输入法或系统菜单失灵。
fn validate(shortcut: &Shortcut) -> Result<(), String> {
    let mods = shortcut.mods;
    if !mods.contains(Modifiers::CONTROL) && !mods.contains(Modifiers::ALT) {
        return Err("全局快捷键至少需要 Ctrl 或 Alt（Shift 单独不够）".into());
    }
    if mods.contains(Modifiers::META) {
        return Err("不支持 Win / Command 键作为全局快捷键，它会和系统快捷键冲突".into());
    }

    match shortcut.key {
        Code::Tab
        | Code::Enter
        | Code::Escape
        | Code::Backspace
        | Code::Delete
        | Code::Insert
        | Code::Home
        | Code::End
        | Code::PageUp
        | Code::PageDown
        | Code::ArrowUp
        | Code::ArrowDown
        | Code::ArrowLeft
        | Code::ArrowRight
        | Code::CapsLock
        | Code::NumLock
        | Code::ScrollLock
        | Code::PrintScreen
        | Code::Pause
        | Code::ContextMenu => Err("这个键是系统/输入高频键，不能用作全局快捷键".into()),
        // 空格只有 `Ctrl+Shift+Space` 这一档放行：`Ctrl+Space` 是输入法切换、
        // `Alt+Space` 是 Windows 窗口菜单，单按/少一个修饰键都会撞。
        Code::Space if !mods.contains(Modifiers::CONTROL) || !mods.contains(Modifiers::SHIFT) => {
            Err("空格需要搭配 Ctrl+Shift，单独或只配一个修饰键会撞输入法/窗口菜单".into())
        }
        // Alt+F4 在 Windows 上是关闭当前窗口；全局抢走它会让用户没法正常关窗。
        Code::F4 if mods.contains(Modifiers::ALT) => Err("Alt+F4 是系统关闭窗口快捷键".into()),
        // Ctrl+K / ⌘K 是应用内「搜索聊天记录」、Ctrl+F / ⌘F 是「搜索当前页面」的固定快捷键。
        // 注册成系统级全局键会先被系统层截走、WebView 收不到，搜索与显隐互相打架。
        // 带 Alt/Shift 的组合（如 Ctrl+Shift+F、Alt+F）及带 Alt/Shift 的 K 不冲突，放行。
        Code::KeyK
            if mods.contains(Modifiers::CONTROL)
                && !mods.contains(Modifiers::ALT)
                && !mods.contains(Modifiers::SHIFT) =>
        {
            Err("Ctrl+K 保留给搜索会话/聊天记录（macOS 为 ⌘K；Ctrl+F/⌘F 保留给搜索当前页面），请换一个组合".into())
        }
        Code::KeyF
            if mods.contains(Modifiers::CONTROL)
                && !mods.contains(Modifiers::ALT)
                && !mods.contains(Modifiers::SHIFT) =>
        {
            Err("Ctrl+F 保留给搜索当前页面（macOS 为 ⌘F；Ctrl+K/⌘K 保留给搜索聊天记录），请换一个组合".into())
        }
        _ => Ok(()),
    }
}

fn register(app: &AppHandle, shortcut: Shortcut) -> Result<(), String> {
    app.global_shortcut()
        .register(shortcut)
        .map_err(|e| format!("全局快捷键注册失败（可能已被其他程序占用）：{e}"))
}

fn unregister(app: &AppHandle, shortcut: Shortcut) -> Result<(), String> {
    app.global_shortcut()
        .unregister(shortcut)
        .map_err(|e| format!("注销全局快捷键失败：{e}"))
}

fn unregister_active(app: &AppHandle) -> Result<(), String> {
    let previous = lock(&ACTIVE).clone();
    let Some(previous) = previous else {
        return Ok(());
    };
    let shortcut = parse_shortcut(&previous)?;
    unregister(app, shortcut)?;
    *lock(&ACTIVE) = None;
    Ok(())
}

/// 把 `raw` 变成当前生效的热键；空串 = 注销。
///
/// **先注册新键、成功后再注销旧键**：新键被别的程序占用时旧键继续可用，用户不会落到
/// "两个都没有"的中间态。同值重复调用直接返回。
fn activate(app: &AppHandle, raw: &str) -> Result<Option<String>, String> {
    let normalized = match normalize(raw) {
        Ok(value) => value,
        Err(e) => {
            // 配置是手改得动的：非法值也要在设置页显示"未生效"，而不是静默不注册。
            set_error(Some(e.clone()));
            return Err(e);
        }
    };
    if normalized.is_empty() {
        if let Err(e) = unregister_active(app) {
            set_error(Some(e.clone()));
            return Err(e);
        }
        set_error(None);
        return Ok(None);
    }

    let shortcut = match parse_shortcut(&normalized) {
        Ok(value) => value,
        Err(e) => {
            set_error(Some(e.clone()));
            return Err(e);
        }
    };
    let previous = lock(&ACTIVE).clone();
    if previous.as_deref() == Some(normalized.as_str()) {
        set_error(None);
        return Ok(Some(normalized));
    }

    if let Err(e) = register(app, shortcut) {
        set_error(Some(e.clone()));
        return Err(e);
    }

    if let Some(previous) = previous {
        let old = parse_shortcut(&previous)?;
        if let Err(e) = unregister(app, old) {
            // 新键已经注册上了，但旧键没卸掉：把新键回滚，恢复原来的单一状态。
            let _ = app.global_shortcut().unregister(shortcut);
            set_error(Some(e.clone()));
            return Err(e);
        }
    }

    *lock(&ACTIVE) = Some(normalized.clone());
    set_error(None);
    Ok(Some(normalized))
}

fn current_settings(state: &AppState) -> AppSettings {
    state.config.lock().settings()
}

/// 启动时按落盘值注册；失败只记日志与状态，不拦启动。
pub fn setup(app: &AppHandle) -> Result<(), String> {
    let state = app.state::<std::sync::Arc<AppState>>();
    let configured = state.config.lock().toggle_shortcut.clone();
    if configured.trim().is_empty() {
        debug!("全局显隐快捷键未启用");
        return Ok(());
    }
    match activate(app, &configured) {
        Ok(Some(active)) => {
            info!(shortcut = %active, "全局显隐快捷键已注册");
            Ok(())
        }
        Ok(None) => Ok(()),
        Err(e) => {
            warn!(shortcut = %configured, "全局显隐快捷键注册失败（可在设置里改键）: {e}");
            Err(e)
        }
    }
}

/// `ORB_HOTKEY` 的载荷：按之前窗口是不是被系统藏起来/最小化。
///
/// 界面需要这一位区分「展开着但被藏起来」：那种情况 `raise` 就够了，不能把它当成
/// "再按一次就收起"；收起态则照常走"有提醒先落到提醒，没有才展开"。
#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct HotkeyEvent {
    was_hidden: bool,
}

/// 热键按下：只发事件，不在这里存「面板开没开」，也不判断"该开哪个通知"。
///
/// 窗口被系统藏起来/最小化时先 `raise`，然后统一发 `ORB_HOTKEY`；界面按
/// `wasHidden` + 自己的 `expanded` / 角标决定展开、收起还是落到那件待处理的事。
/// "是哪一件事"只活在界面那一层（与托盘单击同一条 `openTrayAlert` 路径）。
pub fn on_pressed(app: &AppHandle) {
    {
        let now = Instant::now();
        let mut last = lock(&LAST_PRESS);
        if last.is_some_and(|t| now.duration_since(t) < PRESS_DEBOUNCE) {
            return;
        }
        *last = Some(now);
    }

    // 全局快捷键要展开/收起主面板：托盘悬停卡片先收掉。
    crate::tray_card::hide_card(app);
    let Some(win) = app.get_webview_window("main") else {
        warn!("全局快捷键：未找到 main 窗口");
        return;
    };
    let (visible, minimized) = crate::orb_window::os_state(&win);
    let was_hidden = !visible || minimized;
    if was_hidden {
        if let Err(e) = crate::orb_window::raise(&win) {
            warn!("全局快捷键：叫回悬浮球窗口失败: {e}");
        }
    }
    if let Err(e) = win.emit(ORB_HOTKEY, HotkeyEvent { was_hidden }) {
        warn!("全局快捷键的事件发不出去: {e}");
    }
}

pub fn status(state: &AppState) -> ShortcutStatus {
    ShortcutStatus {
        configured: state.config.lock().toggle_shortcut.clone(),
        active: lock(&ACTIVE).clone(),
        default_shortcut: config::default_toggle_shortcut(),
        error: lock(&LAST_ERROR).clone(),
    }
}

/// 改键（设置页的「恢复默认」「清除」也走这里）：先确保系统层面能注册，再落盘。
///
/// 落盘失败时把内存值改回去并把旧键重新注册 —— 设置页的"保存失败"必须对应一个
/// 仍然能用的旧热键，而不是一个两边都没有的状态。
pub fn set(app: &AppHandle, state: &AppState, value: &str) -> Result<AppSettings, String> {
    if lock(&CAPTURE_PREV).is_some() {
        // 设置页录制期间不应再走"直接改键"；真走到了就先拒绝，别让两套恢复逻辑打架。
        return Err("正在录制快捷键，请先完成或取消录制".into());
    }
    let old = state.config.lock().toggle_shortcut.clone();
    let normalized = match normalize(value) {
        Ok(value) => value,
        Err(e) => {
            set_error(Some(e.clone()));
            return Err(e);
        }
    };
    activate(app, &normalized)?;

    let saved = {
        let mut cfg = state.config.lock();
        cfg.toggle_shortcut = normalized.clone();
        match config::save_config_at(&state.config_path, &cfg) {
            Ok(()) => Ok(cfg.settings()),
            Err(e) => {
                cfg.toggle_shortcut = old.clone();
                Err(e.to_string())
            }
        }
    };

    match saved {
        Ok(settings) => Ok(settings),
        Err(e) => {
            if let Err(restore) = activate(app, &old) {
                warn!("全局快捷键保存失败后恢复旧键也失败: {restore}");
            }
            Err(format!("保存快捷键失败：{e}"))
        }
    }
}

/// 开始录制：先把当前热键从系统卸下来，否则用户按下旧组合会直接触发面板切换，
/// 录制框根本收不到那一下。旧值存起来，取消时原样恢复。
pub fn begin_capture(app: &AppHandle, state: &AppState) -> Result<(), String> {
    if lock(&CAPTURE_PREV).is_some() {
        return Ok(());
    }
    let configured = state.config.lock().toggle_shortcut.clone();
    if let Err(e) = unregister_active(app) {
        set_error(Some(e.clone()));
        return Err(e);
    }
    *lock(&CAPTURE_PREV) = Some(configured);
    set_error(None);
    Ok(())
}

/// 结束录制。`Some(value)` = 用户选了新键（`""` = 禁用）；`None` = 取消并恢复旧键。
///
/// 任何失败都把旧键注册回去，保证设置页/录制框不会留下一个没有热键的应用。
pub fn end_capture(
    app: &AppHandle,
    state: &AppState,
    value: Option<String>,
) -> Result<AppSettings, String> {
    let Some(previous) = lock(&CAPTURE_PREV).take() else {
        return match value {
            Some(v) => set(app, state, &v),
            None => Ok(current_settings(state)),
        };
    };

    let Some(value) = value else {
        if let Err(e) = activate(app, &previous) {
            warn!("取消快捷键录制后恢复旧键失败: {e}");
        }
        return Ok(current_settings(state));
    };

    let normalized = match normalize(&value) {
        Ok(v) => v,
        Err(e) => {
            if let Err(restore) = activate(app, &previous) {
                warn!("快捷键校验失败后恢复旧键也失败: {restore}");
            }
            return Err(e);
        }
    };

    if let Err(e) = activate(app, &normalized) {
        if let Err(restore) = activate(app, &previous) {
            warn!("新快捷键注册失败后恢复旧键也失败: {restore}");
        }
        return Err(e);
    }

    let saved = {
        let mut cfg = state.config.lock();
        cfg.toggle_shortcut = normalized.clone();
        match config::save_config_at(&state.config_path, &cfg) {
            Ok(()) => Ok(cfg.settings()),
            Err(e) => {
                cfg.toggle_shortcut = previous.clone();
                Err(e.to_string())
            }
        }
    };

    match saved {
        Ok(settings) => Ok(settings),
        Err(e) => {
            if let Err(restore) = activate(app, &previous) {
                warn!("快捷键保存失败后恢复旧键也失败: {restore}");
            }
            Err(format!("保存快捷键失败：{e}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_shortcut_is_left_handed_and_parseable() {
        let raw = config::default_toggle_shortcut();
        assert!(!raw.is_empty(), "桌面默认值不能是禁用");
        let parsed = parse_shortcut(&raw).expect("默认值必须能被解析器识别");
        validate(&parsed).expect("默认值必须是合法全局键");
        assert!(
            parsed.mods.contains(Modifiers::ALT) || parsed.mods.contains(Modifiers::CONTROL),
            "默认值要用左侧 Alt/Ctrl，不依赖右 Alt"
        );
    }

    #[test]
    fn normalize_canonicalizes_and_allows_empty() {
        assert_eq!(normalize("  ").unwrap(), "");
        assert_eq!(normalize("Alt+`").unwrap(), "alt+Backquote");
        assert_eq!(
            normalize("control + alt + backquote").unwrap(),
            "control+alt+Backquote"
        );
    }

    #[test]
    fn rejects_typing_keys_and_system_combos() {
        assert!(normalize("A").is_err(), "单键会吃掉所有输入");
        assert!(normalize("Shift+A").is_err(), "Shift 单独不算修饰键");
        assert!(normalize("Alt+Tab").is_err(), "Alt+Tab 是系统切窗");
        assert!(normalize("Alt+F4").is_err(), "Alt+F4 是系统关窗");
        assert!(normalize("Control+Escape").is_err(), "Escape 是高频系统键");
        assert!(
            normalize("Control+Meta+Backquote").is_err(),
            "不允许 Win/Command"
        );
    }

    #[test]
    fn rejects_search_shortcut_conflict() {
        assert!(
            normalize("Control+K").is_err(),
            "Ctrl+K 是应用内搜索会话快捷键，不能注册为全局显隐键"
        );
        assert!(
            normalize("Control+F").is_err(),
            "Ctrl+F 是应用内搜索当前页面快捷键，不能注册为全局显隐键"
        );
        assert!(
            normalize("Control+Shift+K").is_ok(),
            "带额外修饰键的 Ctrl+Shift+K 不与搜索冲突"
        );
        assert!(normalize("Alt+K").is_ok(), "Alt+K 不与搜索冲突");
        assert!(
            normalize("Control+Shift+F").is_ok(),
            "带额外修饰键的 Ctrl+Shift+F 不与搜索冲突"
        );
        assert!(normalize("Alt+F").is_ok(), "Alt+F 不与搜索冲突");
    }

    #[test]
    fn accepts_the_documented_alternatives() {
        for raw in [
            "Alt+Backquote",
            "Control+Shift+Backquote",
            "Control+Shift+Space",
        ] {
            let result = normalize(raw);
            assert!(result.is_ok(), "应接受 {raw}: {result:?}");
        }
        // 单键 F8 没有 Ctrl/Alt，Ctrl+Space 是输入法切换，Alt+Space 是窗口菜单：
        // 三条都该被挡掉。
        for raw in ["F8", "Control+Space", "Alt+Space"] {
            assert!(normalize(raw).is_err(), "不应接收：{raw}");
        }
    }
}
