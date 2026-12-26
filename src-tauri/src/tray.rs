//! 托盘图标与它的右键菜单：唯一的窗口外入口，也是「在线 / 离线」的第二处开关。
//!
//! 悬浮球窗口不在任务栏露面（`tauri.conf.json` 的 `skipTaskbar`），托盘于是成了这台进程在
//! "窗口之外"的唯一把手。菜单形态（见 `docs/p1-implementation.md` §16）：
//!
//! ```text
//! 打开面板               ← 与左键双击同一条路（bring_orb_back + orb://show）
//! ● 状态 ▸              ← 状态头：标题只说明"这行是什么"（名词），状态由点色给
//!      ✔ 在线           ← 子项是**选项列表**，原生勾选 = 当前是哪个
//!        离线
//! ──────────────
//! 复制地址               ← 原生写系统剪贴板（不依赖 webview/DOM 焦点），托盘 tooltip 临时提示
//! 收件目录               ← 系统文件管理器打开 Config::download_dir
//! 检查更新               ← 后端异步 update_check(true)，托盘 tooltip 报结果（不展开面板）
//! ──────────────
//! 退出
//! ```
//!
//! 状态头不写状态名（点已经在说同一件事，子菜单里还有一遍勾选）；托盘图标与 tooltip
//! 也都带着状态，所以这一行可以只留"名词 + 点"。
//!
//! 为什么把"头"做成子菜单标题、而不是一行禁用的菜单项：Windows 只把菜单项的**文字**画灰，
//! 位图不跟着灰（muda 走原生 `MIIM_BITMAP`，不做 owner-draw），"灰字 + 鲜绿点"是两套打架
//! 的信号；而且禁用行点了没反应，是个死点击。子菜单标题永远正常色、点它=展开，没有这两个问题。
//!
//! 状态本身在**不打开菜单**时也看得见：托盘图标离线时整颗转灰、tooltip 写 `OrbDrop 遨桌 · 离线`。
//! 所以菜单里那两行可以纯当选项，不存在"这行在告诉我什么"的歧义。
//!
//! 左键与它上面那颗红点（F-03 的另一半）：
//!
//! ```text
//! 左键单击   有事等处理 → 落到"该看的那一件事"上（未读会话 / 群邀请 / 通知气泡）
//!            没有事      → 什么都不做
//! 左键双击   打开主界面（面板展开 —— 与"第二份进程被启动"同一条路）
//! 右键       菜单（状态头 + 在线/离线 + 动作项 + 退出）
//! ```
//!
//! **托盘只回答"有没有事"和"左键被点了"**：`tray_set_alert` 收一个布尔（有事 / 没事），
//! 有事时图标**整帧闪动**（亮拍 = 底图 + 右上角一颗红点，灭拍 = 一张看不见的空白；见
//! `TrayFrame`）；左键真被点了就发一条 `orb://tray_alert` 给界面，
//! 由界面自己决定落到哪个窗口 —— "是哪一件事"（未读消息 / 群邀请 / 待确认通知 / 新版本）
//! 只活在界面那一层，后端再存一份就是两处真相，迟早分叉。
//!
//! 那个布尔与**悬浮球左上角那颗角标是同一个数**（界面 `orbNotifCount`）：球上有数 ⇔ 托盘上
//! 有红点。事情处理完（读过消息、点掉通知）角标掉回 0，红点与闪动自己就停了。
//!
//! **交互日志以 `debug` 为主**：点击、红点开/关默认（`info` 过滤）不写进日志文件 —— 默认日志
//! 要能当"故障时间线"看，不该被"用户点了几下托盘"填满；调用失败仍记 `warn`。进程级的那两条
//! （菜单就绪 / 用户从菜单退出）与检查更新结果留在 `info`：退出那条是"谁把进程关掉的"唯一
//! 线索，检查更新结果是用户明确点出来的结论。

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::image::Image;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconEvent};
use tauri::{AppHandle, Emitter, Listener, Manager};
use tauri_plugin_opener::OpenerExt;
use tracing::{debug, info, warn};

use crate::log;
use crate::state::AppState;
use crate::{
    i18n,
    ws::events::ui::{LOCAL_ONLINE, ORB_SHOW, TRAY_ACTION, TRAY_ALERT},
};

/// 配置里写了 `trayIcon`，Tauri 在 `Builder::build()` 阶段就把它建出来了；id 没指定时
/// 默认 `main`（tauri `app.rs`：`tray_config.id.clone().unwrap_or_else(|| "main".into())`）。
/// 这里取的就是同一个 id —— 改配置里的 `trayIcon.id` 必须同步改这里。
const TRAY_ID: &str = "main";

// 菜单项 id：只在建菜单与认事件之间用（统一从这里取，`menu_action` 按它分发）。
const MENU_OPEN: &str = "open";
const MENU_PRESENCE: &str = "presence";
const MENU_ONLINE: &str = "online";
const MENU_OFFLINE: &str = "offline";
const MENU_COPY_ADDRESS: &str = "copy_address";
const MENU_OPEN_INBOX: &str = "open_inbox";
const MENU_CHECK_UPDATE: &str = "check_update";
const MENU_QUIT: &str = "quit";

// 状态头的标题固定不随状态变（名词，状态由那颗点的颜色说），但随语言变：
// 见 `i18n::t("tray.status")`。

/// 托盘右键菜单项 → 动作。独立于 Tauri 事件类型，便于单测覆盖"id → 分支"的映射。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MenuAction {
    Open,
    Online,
    Offline,
    CopyAddress,
    OpenInbox,
    CheckUpdate,
    Quit,
    Unknown,
}

fn menu_action(id: &str) -> MenuAction {
    match id {
        MENU_OPEN => MenuAction::Open,
        MENU_ONLINE => MenuAction::Online,
        MENU_OFFLINE => MenuAction::Offline,
        MENU_COPY_ADDRESS => MenuAction::CopyAddress,
        MENU_OPEN_INBOX => MenuAction::OpenInbox,
        MENU_CHECK_UPDATE => MenuAction::CheckUpdate,
        MENU_QUIT => MenuAction::Quit,
        // 状态头是子菜单标题（点它只展开菜单），其余未知 id 一律忽略。
        _ => MenuAction::Unknown,
    }
}

/// 托盘动作的结果（前端 `orb://tray_action` 的载荷）。
///
/// 后端只回答"发生了什么"：主要反馈是托盘 tooltip 临时提示；事件只用于面板恰好展开时的
/// 前端 toast（收起态 `toast()` 直接丢弃，不排队、不进角标）。检查更新由后端直接触发，
/// 结果经 `update://state` 与托盘 tooltip 呈现，不在这里再造第二套更新状态。
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum TrayAction {
    /// 本机地址已写入系统剪贴板。
    Copied { text: String },
    /// 找不到本机地址或系统剪贴板写入失败。
    CopyFailed,
    /// 打开收件文件夹失败（含建目录失败）。
    OpenFailed { error: String },
}

/// 在线点：面板 `--ok`（`src/styles/main.css` 的 `oklch(58% 0.16 158)`）换算到 sRGB。
const DOT_ONLINE: (u8, u8, u8) = (0x00, 0x95, 0x54);
/// 离线点：面板 `--muted`（`oklch(54% 0.012 250)`）同一个灰。
///
/// 刻意**不**用面板里那枚「离线」点（那里是 `color-mix(in oklch, var(--fg) 22%, transparent)`）：
/// 那个值是为面板自己的浅色底配的，而菜单底色跟随**系统浅/深主题** —— 一个几乎透明的深灰
/// 放到深色菜单上会直接消失。中灰在白底、黑底上都看得见。
const DOT_OFFLINE: (u8, u8, u8) = (0x6a, 0x6f, 0x76);

/// 点位在菜单里的逻辑边长（Windows 的菜单图标位就是 16px），点直径取它的一半。
const DOT_SLOT: f64 = 16.0;
const DOT_RATIO: f64 = 0.5;

/// 有事那一档那颗红点的颜色：**独立的一支红**。
///
/// 不取面板里的 `--notif` 橙（那是面板自己浅底上的角标色），也不借 `--danger`（那是面板里
/// "关系出问题"的语义色，红点说的是另一件事）。红点画在**任务栏**上：那里只有一种共识
/// （红 = 有提醒），底色还随系统浅/深主题变，所以取一支明度顶到 62% 的红
/// （`oklch(62% 0.21 25)` ≈ `#ea3c3f`）—— 深底浅底上都跳得出来。
const DOT_ALERT: (u8, u8, u8) = (0xea, 0x3c, 0x3f);
/// 红点直径 / 画布边长；以及它离画布右上角两条边的留白比例。
const BADGE_RATIO: f64 = 0.44;
const BADGE_MARGIN: f64 = 0.03;

/// 闪动的一拍：亮 → 空白 → 亮 …… 每拍 500ms（一秒一个来回）。
///
/// "灭"是**整张空白**（图标消失一拍），不是"红点自己一明一灭"—— 见 `TrayFrame`。
const BLINK_MS: u64 = 500;
/// 双击判定的窗口：两次"左键抬起"的间隔 ≤ 它就算双击。
///
/// 系统默认的双击间隔是 500ms（用户可调），这里取 400ms —— 托盘那两下是"连点两下"，
/// 比列表里双击条目更随意；窗口放宽到系统值反而会把"点两下但没想成双击"也吃进来。
const DOUBLE_CLICK_WINDOW: Duration = Duration::from_millis(400);

/// 有事等处理吗（未读消息 / 群邀请 / 待确认通知 / 在途推送 / 发现新版本）。**界面说了算**
/// （`tray_set_alert`）：它与悬浮球左上角那颗角标是同一个数，两处显示一起动。
static ALERT: AtomicBool = AtomicBool::new(false);
/// 闪动此刻在哪一拍：`true` = 亮（"底图 + 红点"），`false` = 灭（**整张空白帧**）。
/// `ALERT` 为假时一律按底图画。
///
/// 图标是**每一拍现算**的（`paint_tray_icon` 同时读 `ALERT` 与 `LIT`），所以"刚关上灯又有一拍
/// 冲进来"这种时序缝不会留下一张错的帧：那时候 `ALERT` 已经是假，算出来就是底图。
static LIT: AtomicBool = AtomicBool::new(false);
/// 闪动线程的代号：状态每变一次 +1，旧线程看到代号变了就自己退场（换挡不能有两个线程同闪）。
static GEN: AtomicU64 = AtomicU64::new(0);
/// 上一次"左键抬起"的时刻（连点判定用）。只装一个 `Instant`，取值即放 —— 不做任何跨线程等待。
static LAST_LEFT_UP: Mutex<Option<Instant>> = Mutex::new(None);

/// 菜单项句柄：状态一变（不管从托盘还是面板）要用它们**就地**改标题/勾选/点色。
/// 重建菜单也行，但 Linux 上 `set_menu` 之后换不了菜单，就地改是唯一到处都对的路子。
///
/// `Submenu` / `CheckMenuItem` 没有 `default_runtime` 别名（只有 `TrayIcon` 有），
/// 所以这里显式带上运行时参数 —— 本应用只有 Wry 一个运行时。
#[derive(Clone)]
struct TrayHandles {
    tray: TrayIcon,
    open: MenuItem<tauri::Wry>,
    presence: Submenu<tauri::Wry>,
    online: CheckMenuItem<tauri::Wry>,
    offline: CheckMenuItem<tauri::Wry>,
    copy_address: MenuItem<tauri::Wry>,
    open_inbox: MenuItem<tauri::Wry>,
    check_update: MenuItem<tauri::Wry>,
    quit: MenuItem<tauri::Wry>,
}

/// 句柄存放处。`manage` 要求 `Send + Sync + 'static`：这几个类型都是引用计数的句柄，
/// Tauri 对它们有 `unsafe impl Send/Sync`（都只在主线程上用）。
static HANDLES: Mutex<Option<TrayHandles>> = Mutex::new(None);

/// 取一份句柄的**副本**（不是锁）。
///
/// 绝不能把 guard 带到菜单调用之后：`set_text`/`set_checked`/`set_icon` 内部是
/// `run_on_main_thread` + 等回执，而刷新的触发点既可能在主线程（托盘点击）、也可能在
/// 别的线程（命令 → 发事件 → 监听器同步跑）。握着锁等主线程 = 主线程反过来等这把锁
/// 就死锁了。句柄本身是引用计数的，复制一份的代价可以忽略。
fn handles() -> Option<TrayHandles> {
    HANDLES.lock().ok().and_then(|slot| slot.clone())
}

/// 给配置里那个托盘图标挂上右键菜单（打开 / 状态 / 复制地址 / 收件夹 / 检查更新 / 退出）。
///
/// 不重建图标：`TrayIconBuilder` 那条路要自己把配置里的图标、tooltip 重新加载一遍，
/// 而托盘 id 是稳定的，直接取回来挂菜单即可。
pub fn setup(app: &AppHandle) -> Result<(), String> {
    let online_now = local_online(app);

    // 状态头：标题只说明"这行是什么"（名词），**状态由那颗点的颜色给** ——
    // 子菜单里还有一遍勾选，标题再写一遍状态名纯属重复（也把"状态/动作"的歧义请回来）。
    let presence = Submenu::with_id_and_icon(
        app,
        MENU_PRESENCE,
        i18n::t("tray.status"),
        true,
        Some(dot_image(for_state(online_now), app)),
    )
    .map_err(|e| format!("建状态子菜单失败: {e}"))?;

    let online = CheckMenuItem::with_id(
        app,
        MENU_ONLINE,
        i18n::t("tray.online"),
        true,
        online_now,
        None::<&str>,
    )
    .map_err(|e| format!("建「在线」菜单项失败: {e}"))?;
    let offline = CheckMenuItem::with_id(
        app,
        MENU_OFFLINE,
        i18n::t("tray.offline"),
        true,
        !online_now,
        None::<&str>,
    )
    .map_err(|e| format!("建「离线」菜单项失败: {e}"))?;
    presence
        .append_items(&[&online, &offline])
        .map_err(|e| format!("状态子菜单装配失败: {e}"))?;

    let open = MenuItem::with_id(app, MENU_OPEN, i18n::t("tray.open"), true, None::<&str>)
        .map_err(|e| format!("建「打开 OrbDrop」菜单项失败: {e}"))?;
    let sep_top =
        PredefinedMenuItem::separator(app).map_err(|e| format!("建分隔线失败: {e}"))?;
    let copy_address = MenuItem::with_id(
        app,
        MENU_COPY_ADDRESS,
        i18n::t("tray.copy_address"),
        true,
        None::<&str>,
    )
    .map_err(|e| format!("建「复制本机地址」菜单项失败: {e}"))?;
    let open_inbox = MenuItem::with_id(
        app,
        MENU_OPEN_INBOX,
        i18n::t("tray.open_inbox"),
        true,
        None::<&str>,
    )
    .map_err(|e| format!("建「打开收件文件夹」菜单项失败: {e}"))?;
    let check_update = MenuItem::with_id(
        app,
        MENU_CHECK_UPDATE,
        i18n::t("tray.check_update"),
        true,
        None::<&str>,
    )
    .map_err(|e| format!("建「检查更新」菜单项失败: {e}"))?;
    let sep_bottom =
        PredefinedMenuItem::separator(app).map_err(|e| format!("建分隔线失败: {e}"))?;
    let quit = MenuItem::with_id(app, MENU_QUIT, i18n::t("tray.quit"), true, None::<&str>)
        .map_err(|e| format!("建「退出」菜单项失败: {e}"))?;
    let menu = Menu::with_items(
        app,
        &[
            &open,
            &presence,
            &sep_top,
            &copy_address,
            &open_inbox,
            &check_update,
            &sep_bottom,
            &quit,
        ],
    )
    .map_err(|e| format!("建托盘菜单失败: {e}"))?;

    let tray = app.tray_by_id(TRAY_ID).ok_or_else(|| {
        format!("未找到 id={TRAY_ID} 的托盘图标（tauri.conf.json 里还有 trayIcon 吗？）")
    })?;
    tray.set_menu(Some(menu))
        .map_err(|e| format!("给托盘挂菜单失败: {e}"))?;
    // 左键不再是"打开菜单"：菜单搬到右键，左键留给"单击看事 / 双击开面板"（见文件头）。
    // tray-icon 的默认值是**左键也弹菜单**（`menu_on_left_click: true`），不显式关掉的话
    // 点一下左键会弹出一个菜单，那个菜单还会挡在双击判定前面。
    tray.set_show_menu_on_left_click(false)
        .map_err(|e| format!("关闭左键弹菜单失败: {e}"))?;

    // 左键抬起 → 单击 / 双击（自己按时间差判，见 `on_left_up`）。菜单事件另有一个监听器，
    // 两者互不影响：菜单只在右键弹、也从右键里来。
    tray.on_tray_icon_event(|tray, event| {
        let app = tray.app_handle();
        match event {
            TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } => on_left_up(app),
            // 右键会弹原生菜单，卡片留在旁边会和菜单叠在一起：先收掉。
            TrayIconEvent::Click {
                button: MouseButton::Right,
                ..
            } => {
                crate::tray_card::suppress_move_reopen();
                crate::tray_card::hide_card(app);
            }
            // 悬停卡片只在 Windows 启用；macOS / Linux 直接忽略 Enter/Leave/Move，继续用原生 tooltip。
            #[cfg(target_os = "windows")]
            TrayIconEvent::Enter { rect, .. } => {
                if let Some(icon) = icon_rect_from_event(rect) {
                    crate::tray_card::on_tray_enter(app, icon);
                }
            }
            // tray-icon 的 Enter 只在内部 entered 翻转时发一次；快速掠过 / 从图标直接移到卡片后
            // Leave 检测没启动时，下一次悬停只会收到 Move。把 Move 也当悬停信号补显示卡片。
            #[cfg(target_os = "windows")]
            TrayIconEvent::Move { rect, .. } => {
                if let Some(icon) = icon_rect_from_event(rect) {
                    crate::tray_card::on_tray_move(app, icon);
                }
            }
            #[cfg(target_os = "windows")]
            TrayIconEvent::Leave { .. } => crate::tray_card::on_tray_leave(app),
            _ => {}
        }
    });

    // 菜单事件监听器是**全局**的（Tauri 把任何菜单的事件都往这一组监听器里送），
    // 应用里目前只有托盘这一个菜单，所以按 id 认一下就够。
    tray.on_menu_event(|app, event| {
        crate::tray_card::suppress_move_reopen();
        crate::tray_card::hide_card(app);
        match menu_action(event.id().as_ref()) {
            MenuAction::Quit => {
                info!("托盘菜单：退出 OrbDrop");
                // `exit` 最后是 `std::process::exit`：静态量不 drop、日志不会自己刷盘，
                // 所以上面那行"谁把进程关掉的"必须先落盘再走。
                log::flush();
                app.exit(0);
            }
            MenuAction::Open => {
                debug!("托盘菜单：打开 OrbDrop");
                show_panel(app);
            }
            MenuAction::CopyAddress => copy_address_from_tray(app),
            MenuAction::OpenInbox => open_inbox_from_tray(app),
            MenuAction::CheckUpdate => check_update_from_tray(app),
            action @ (MenuAction::Online | MenuAction::Offline) => {
                let online = action == MenuAction::Online;
                let arc = local_state(app);
                if let Err(e) = crate::apply_online(&arc, app, online) {
                    warn!("托盘切换在线状态失败: {e}");
                }
                // **无条件**重刷：状态没变时 `apply_online` 早退、也就不会发事件，而 muda 的
                // Check 项被点时会**先自己反选**（`menu_selected` 里 `set_checked(!item.checked)`）
                // 才派发事件 —— 不重刷的话，点"当前那一项"会留下一个假的空勾。
                refresh(app);
            }
            // 状态头是子菜单标题，点它只展开菜单，不会走到这里。
            MenuAction::Unknown => {}
        }
    });

    // 面板右上角那个状态框也能切状态（`set_online` 命令）。不跟着它刷新的话，托盘菜单
    // 会停在旧状态上 —— 同一份状态，两处显示必须一起动（`emit` 同时投递给 webview 与
    // Rust 监听器，所以这里收得到）。
    let listen_app = app.clone();
    let _ = app.listen(LOCAL_ONLINE, move |_| refresh(&listen_app));

    if let Ok(mut slot) = HANDLES.lock() {
        *slot = Some(TrayHandles {
            tray,
            open,
            presence,
            online,
            offline,
            copy_address,
            open_inbox,
            check_update,
            quit,
        });
    }
    // 初次落位：图标/tooltip/勾选按真值刷一遍。离线是**落盘状态**，重启后如果仍是离线，
    // 托盘在启动那一刻就该是灰的 —— 不能等用户第一次切换。
    refresh(app);
    Ok(())
}

fn local_state(app: &AppHandle) -> Arc<AppState> {
    app.state::<Arc<AppState>>().inner().clone()
}

fn local_online(app: &AppHandle) -> bool {
    app.state::<Arc<AppState>>().is_online()
}

/// 托盘事件里的图标矩形（`tauri::Rect`，位置/尺寸按物理像素上报）→ 纯几何用的物理矩形。
#[cfg(target_os = "windows")]
fn icon_rect_from_event(rect: tauri::Rect) -> Option<crate::tray_card::PhysRect> {
    let (x, y) = match rect.position {
        tauri::Position::Physical(p) => (p.x, p.y),
        tauri::Position::Logical(p) => (p.x.round() as i32, p.y.round() as i32),
    };
    let (w, h) = match rect.size {
        tauri::Size::Physical(s) => (s.width as i32, s.height as i32),
        tauri::Size::Logical(s) => (s.width.round() as i32, s.height.round() as i32),
    };
    if w <= 0 || h <= 0 {
        return None;
    }
    Some(crate::tray_card::PhysRect { x, y, w, h })
}

// ── 左键：单击看事、双击开面板 ──────────────────────────────────────────

/// 左键抬起：按与上一次抬起的间隔分出"单击 / 双击"，再各办各的事。
///
/// **不用 `TrayIconEvent::DoubleClick`**：托盘回调窗口的窗口类没带 `CS_DBLCLKS`
/// （tray-icon 的 `RegisterClassW` 里 `style = 0`），Explorer 送不送 `WM_LBUTTONDBLCLK` 不由我们
/// 决定。按两次"抬起"的时间差认，送不送那条消息都得到同一个结果 —— 而实测这台机器上它是**会**送
/// 的（顺序是 Down / Up / DoubleClick / Up）：我们只认抬起，那条 `DoubleClick` 落在第二次抬起
/// 之前、被忽略掉，所以**不会**重复触发一次开面板。
///
/// 单击**不等**（不能为了区分双击先压 400ms 再做）：有事的时候点一下要当场落地。代价是
/// 双击时第一下已经按单击办过一次事 —— 而单击做的正是"打开该看的那件事"，紧接着的
/// `orb://show` 只是把同一个面板展开，用户看到的仍是"主界面打开了"。
fn on_left_up(app: &AppHandle) {
    // 左键点托盘 = 收起悬停卡片（接下来要么开面板，要么什么都不做）；短暂抑制 Move 重新弹卡。
    crate::tray_card::suppress_move_reopen();
    crate::tray_card::hide_card(app);
    let now = Instant::now();
    let double = take_double_click(&LAST_LEFT_UP, now);

    if double {
        // 与"第二份进程被启动"同一条路（`lib.rs` 的单实例分支）：界面收到就展开面板；
        // 面板已经开着时那次展开是空操作（`expand` 一进门就早退）。
        debug!("托盘：左键双击 → 展开面板");
        show_panel(app);
        return;
    }

    // 单击：有事时落到那件事上；没事时，普通模式什么都不做（"打开主界面"是双击那一档），
    // 纯托盘模式（关闭了悬浮窗）没有别的点击入口，单击直接展开面板。
    if ALERT.load(Ordering::SeqCst) {
        debug!("托盘：左键单击 → 界面落到该看的那件事上");
        bring_orb_back(app);
        if let Err(e) = app.emit(TRAY_ALERT, ()) {
            warn!("托盘单击的事件发不出去: {e}");
        }
        return;
    }
    let tray_only = !local_state(app).config.lock().show_orb;
    if tray_only {
        debug!("托盘：左键单击 → 纯托盘模式展开面板");
        show_panel(app);
    }
}

/// 托盘左键那一档先把窗口**真的**叫回来（置顶 / 显示 / 不最小化 / 前台），再谈"打开哪个视图"。
///
/// 托盘图标是唯一"进程还在台上就一定看得见"的东西（它由资源管理器画，跟本进程状态无关），
/// 所以它那一下必须能救回窗口。只往前端发一条事件是不够的：
///
/// - 前端若正卡在一次展开里（`opening`），那条 `orb://show` 一到就是空操作（`expand` 一进门早退）；
/// - "窗口被系统藏起来 / 被最小化 / 被搬出所有显示器"这些事，前端根本不知道，
///   它手上那条 `orb://show` 只能让一个看不见的窗口去展开。
///
/// 失败不报错、也不拦事件：叫不回来（比如句柄失效）时那条事件照发，至少还能救一种情况。
pub(crate) fn bring_orb_back(app: &AppHandle) {
    let Some(win) = app.get_webview_window("main") else {
        warn!("托盘：未找到 main 窗口，无法叫回台面");
        return;
    };
    if let Err(e) = crate::orb_window::raise(&win) {
        warn!("托盘叫回悬浮球窗口失败: {e}");
    }
}

/// 把窗口叫回台面并让界面展开面板（与第二份进程被启动同一条路）。
///
/// 只给托盘双击与菜单「打开面板」用；复制地址 / 收件目录 / 检查更新都不展开面板。
fn show_panel(app: &AppHandle) {
    crate::tray_card::hide_card(app);
    bring_orb_back(app);
    if let Err(e) = app.emit(ORB_SHOW, ()) {
        warn!("托盘展开事件发不出去: {e}");
    }
}

// ── 右键菜单的动作项 ────────────────────────────────────────────────────

/// 拼「首选内网 IPv4:实际监听端口」——与界面左下角 footer 同一来源
/// （`server::local_ipv4_addresses()` 的首个 + `AppState.server_port`）。
///
/// 找不到地址或端口还没起来（0）都返回 `Err`，由调用方转成复制失败提示。
fn format_local_address(ip: Option<&str>, port: u16) -> Result<String, String> {
    let ip = ip
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "本机没有可用的内网地址（先连上局域网）".to_string())?;
    if port == 0 {
        return Err("HTTP 服务尚未启动（端口为 0）".to_string());
    }
    Ok(format!("{ip}:{port}"))
}

/// 托盘「复制地址」：原生写系统剪贴板（不依赖 webview / DOM 焦点），结果用托盘 tooltip
/// 临时提示（成功/失败都不展开面板）；`orb://tray_action` 只给恰好展开的面板补一条 toast。
fn copy_address_from_tray(app: &AppHandle) {
    let state = local_state(app);
    let ip = crate::server::local_ipv4_addresses().into_iter().next();
    let port = state.server_port.load(Ordering::SeqCst);
    let outcome = format_local_address(ip.as_deref(), port)
        .and_then(|addr| write_clipboard_text(&addr).map(|()| addr));

    match outcome {
        Ok(addr) => {
            debug!("托盘菜单：已复制本机地址 {addr}");
            show_tray_tip(app, TrayTip::Copied(addr.clone()));
            if let Err(e) = app.emit(TRAY_ACTION, TrayAction::Copied { text: addr }) {
                warn!("托盘复制成功提示发不出去: {e}");
            }
        }
        Err(e) => {
            warn!("托盘复制本机地址失败: {e}");
            show_tray_tip(app, TrayTip::CopyFailed);
            if let Err(e) = app.emit(TRAY_ACTION, TrayAction::CopyFailed) {
                warn!("托盘复制失败提示发不出去: {e}");
            }
        }
    }
}

/// 托盘「收件目录」：读当前配置的 `download_dir`，目录不存在先建出来，再交给系统文件
/// 管理器打开。成功与失败都不展开面板；失败用托盘 tooltip 提示（展开时另有一条 toast）。
fn open_inbox_from_tray(app: &AppHandle) {
    let lifted = (|| -> Result<(), String> {
        let dir = {
            let state = local_state(app);
            let cfg = state.config.lock();
            cfg.download_dir.clone()
        };
        if dir.as_os_str().is_empty() {
            return Err("收件文件夹未设置".to_string());
        }
        if !dir.is_dir() {
            std::fs::create_dir_all(&dir).map_err(|e| format!("创建收件文件夹失败：{e}"))?;
        }
        app.opener()
            .open_path(dir.to_string_lossy().into_owned(), None::<&str>)
            .map_err(|e| e.to_string())
    })();

    if let Err(e) = lifted {
        warn!("托盘打开收件文件夹失败: {e}");
        show_tray_tip(app, TrayTip::OpenInboxFailed);
        if let Err(emit_err) = app.emit(TRAY_ACTION, TrayAction::OpenFailed { error: e }) {
            warn!("托盘打开失败提示发不出去: {emit_err}");
        }
    }
}

/// 托盘「检查更新」：后端直接异步跑一次 `update_check(true)`，结果用托盘 tooltip 提示；
/// 不展开面板、不自动下载/安装。`update_check` 自己写状态并广播 `update://state`，既有通知卡、
/// 角标与托盘红点照常跟着状态走。
fn check_update_from_tray(app: &AppHandle) {
    debug!("托盘菜单：检查更新");
    let bg_app = app.clone();
    tauri::async_runtime::spawn(async move {
        let tip = match crate::update::update_check(bg_app.clone(), true).await {
            Ok(state) => {
                let tip = tray_tip_for_update(&state);
                match &tip {
                    TrayTip::UpdateAvailable(version) => {
                        info!("托盘检查更新：发现新版本 v{version}");
                    }
                    TrayTip::UpdateUptodate => info!("托盘检查更新：已是最新版"),
                    TrayTip::UpdateChecking => {
                        info!("托盘检查更新：已有更新流程在进行（{:?}）", state.phase);
                    }
                    _ => debug!("托盘检查更新：状态 {:?}", state.phase),
                }
                tip
            }
            Err(e) => {
                warn!("托盘检查更新失败: {e}");
                TrayTip::UpdateFailed
            }
        };
        show_tray_tip(&bg_app, tip);
    });
}

/// 把一段文字写进系统剪贴板（托盘「复制本机地址」用）。
///
/// 走各平台**原生**路径：面板收起 / 窗口未聚焦时 DOM 的 `navigator.clipboard` 会拒绝，
/// 而托盘菜单恰恰总是在窗口外点的。Windows 直接用 Win32 剪贴板 API（已有 windows crate
/// 的 feature，不新增依赖）；macOS 用系统自带的 `pbcopy`；Linux 回退 `wl-copy` / `xclip`。
#[cfg(windows)]
fn write_clipboard_text(text: &str) -> Result<(), String> {
    use windows::Win32::Foundation::{GlobalFree, HANDLE};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows::Win32::System::Memory::{
        GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE, GMEM_ZEROINIT,
    };
    use windows::Win32::System::Ole::CF_UNICODETEXT;

    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = wide.len() * std::mem::size_of::<u16>();

    // 其它程序可能短暂占着剪贴板（输入法 / 资源管理器等），重试几次再放弃。
    let mut opened = false;
    for attempt in 0..10 {
        if unsafe { OpenClipboard(None) }.is_ok() {
            opened = true;
            break;
        }
        if attempt + 1 < 10 {
            std::thread::sleep(Duration::from_millis(15));
        }
    }
    if !opened {
        return Err("打开系统剪贴板失败（可能被其它程序占用）".into());
    }

    struct CloseGuard;
    impl Drop for CloseGuard {
        fn drop(&mut self) {
            let _ = unsafe { CloseClipboard() };
        }
    }
    let _close = CloseGuard;

    unsafe { EmptyClipboard() }.map_err(|e| format!("清空系统剪贴板失败：{e}"))?;
    let hglobal = unsafe { GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, bytes) }
        .map_err(|e| format!("分配剪贴板内存失败：{e}"))?;
    let dst = unsafe { GlobalLock(hglobal) } as *mut u16;
    if dst.is_null() {
        let _ = unsafe { GlobalFree(Some(hglobal)) };
        return Err("锁定剪贴板内存失败".into());
    }
    unsafe { std::ptr::copy_nonoverlapping(wide.as_ptr(), dst, wide.len()) };
    let _ = unsafe { GlobalUnlock(hglobal) };
    match unsafe { SetClipboardData(u32::from(CF_UNICODETEXT.0), Some(HANDLE(hglobal.0))) } {
        Ok(_) => Ok(()),
        Err(e) => {
            // 失败时所有权还在我们手上，必须自己释放（成功则归系统，不能 free）。
            let _ = unsafe { GlobalFree(Some(hglobal)) };
            Err(format!("写入系统剪贴板失败：{e}"))
        }
    }
}

#[cfg(target_os = "macos")]
fn write_clipboard_text(text: &str) -> Result<(), String> {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let mut child = Command::new("pbcopy")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("启动 pbcopy 失败：{e}"))?;
    let wrote = match child.stdin.take() {
        Some(mut stdin) => stdin.write_all(text.as_bytes()),
        None => Err(std::io::Error::other("无法打开 pbcopy 输入管道")),
    };
    if let Err(e) = wrote {
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!("写入 pbcopy 失败：{e}"));
    }
    let status = child
        .wait()
        .map_err(|e| format!("等待 pbcopy 失败：{e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("pbcopy 退出码 {:?}", status.code()))
    }
}

#[cfg(target_os = "linux")]
fn write_clipboard_text(text: &str) -> Result<(), String> {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let mut last_err = String::from("未找到可用的剪贴板命令（wl-copy / xclip / xsel）");
    let candidates: [(&str, &[&str]); 3] = [
        ("wl-copy", &[]),
        ("xclip", &["-selection", "clipboard"]),
        ("xsel", &["--clipboard", "--input"]),
    ];
    for (program, args) in candidates {
        let mut child = match Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(child) => child,
            Err(e) => {
                last_err = format!("启动 {program} 失败：{e}");
                continue;
            }
        };
        let wrote = match child.stdin.take() {
            Some(mut stdin) => stdin.write_all(text.as_bytes()),
            None => Err(std::io::Error::other("无法打开标准输入")),
        };
        if let Err(e) = wrote {
            let _ = child.kill();
            let _ = child.wait();
            last_err = format!("写入 {program} 失败：{e}");
            continue;
        }
        match child.wait() {
            Ok(status) if status.success() => return Ok(()),
            Ok(status) => last_err = format!("{program} 退出码 {:?}", status.code()),
            Err(e) => last_err = format!("等待 {program} 失败：{e}"),
        }
    }
    Err(last_err)
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn write_clipboard_text(_text: &str) -> Result<(), String> {
    Err("当前系统不支持从托盘自动写入系统剪贴板".into())
}

/// 这一次"左键抬起"是双击吗？顺带把连点状态往前推一格。
///
/// 规则只有两条：与**上一次**抬起相差不超过 `DOUBLE_CLICK_WINDOW` 就是双击；双击之后把基准
/// **清零**（否则连点第三下会被算成又一次双击，而不是新的第一下）。
///
/// 拿走锁只为了读写那一个 `Instant`，**绝不在持有它的时候做任何跨线程调用**（见 `handles` 那段
/// 同一个道理）；也正因为这样，这条判定能被单独测（见 `third_click_starts_over`）。
fn take_double_click(slot: &Mutex<Option<Instant>>, now: Instant) -> bool {
    let Ok(mut last) = slot.lock() else {
        // 锁中毒（只可能是别的线程在持锁时 panic）：按单击处理，别把托盘整个卡住。
        return false;
    };
    let double = last.is_some_and(|t| now.duration_since(t) <= DOUBLE_CLICK_WINDOW);
    *last = if double { None } else { Some(now) };
    double
}

// ── 有事那一档：红点 + 闪动 ────────────────────────────────────────────

/// 界面告诉托盘：此刻**有没有事等处理**（未读消息 / 群邀请 / 待确认通知 / 在途推送 / 新版本）。
///
/// 只收一个布尔：托盘要的是"挂不挂红点、闪不闪"，"是哪一件事"由界面在单击那一刻自己决定
/// （见 `TRAY_ALERT`）。同一个值重复上报直接早退 —— 界面那边的 `$effect` 每回角标一变就调
/// 一次这条命令，而角标常常在同一个数上来回报（push 进度一拍一条）。
#[cfg(desktop)]
#[tauri::command]
pub fn tray_set_alert(app: AppHandle, active: bool) -> Result<(), String> {
    if ALERT.swap(active, Ordering::SeqCst) == active {
        return Ok(());
    }
    // 代号**先**推进：上一档的闪动线程看到代号变了就退场。反过来的话，旧线程可能在新一档
    // 画完之后又画回自己那一拍，图标会停在闪动的中间。
    let gen = GEN.fetch_add(1, Ordering::SeqCst) + 1;
    // 亮灭由 `ALERT` 与 `LIT` 一起决定，所以这里只把相位摆到该有的那一拍上。
    LIT.store(active, Ordering::SeqCst);
    paint_tray_icon(&app);
    if active {
        debug!("托盘：有事等处理 → 图标挂红点并开始闪动");
        spawn_blink(app, gen);
    } else {
        debug!("托盘：事情处理完了 → 图标回到常亮（红点收掉）");
    }
    Ok(())
}

/// 界面告诉托盘：有通知/未读时 tooltip 里那一行摘要是什么（空串 = 清空摘要，回落在线/离线）。
///
/// 只在文本真的变化时才重刷 tooltip：界面那个 `$effect` 在语言/状态变化时会再推一次，
/// 文本相同直接早退；换行、连续空白与超长文本在入口处统一清洗/截断。
#[cfg(desktop)]
#[tauri::command]
pub fn tray_set_summary(app: AppHandle, text: String) -> Result<(), String> {
    if !set_summary_text(&SUMMARY, &text) {
        return Ok(());
    }
    apply_tooltip(&app);
    Ok(())
}

/// 闪动线程：每 `BLINK_MS` 换一拍，直到"没事了"或自己的代号被换掉。
///
/// 只碰那两个原子量，**绝不拿 `HANDLES` 的锁**（`set_icon` 内部要等主线程回执，握着锁等
/// 主线程 = 主线程反过来等这把锁就死锁，见 `handles` 那段）；也不缓存任何状态 ——
/// 每一拍都按当前真值重画。
fn spawn_blink(app: AppHandle, gen: u64) {
    let spawned = std::thread::Builder::new()
        .name("tray-blink".into())
        .spawn(move || {
            // 起点是"灭"那一拍：指挥官（`tray_set_alert`）刚画过"亮"，接着就该灭。
            let mut lit = false;
            while ALERT.load(Ordering::SeqCst) && GEN.load(Ordering::SeqCst) == gen {
                LIT.store(lit, Ordering::SeqCst);
                paint_tray_icon(&app);
                lit = !lit;
                std::thread::sleep(Duration::from_millis(BLINK_MS));
            }
        });
    if let Err(e) = spawned {
        // 线程起不来只是不闪，红点还在（当前那一拍是"亮"）—— 别把这一档整个丢掉。
        warn!("托盘闪动线程起不来（图标停在当前那一拍）: {e}");
    }
}

/// 按当前真值重画托盘图标：没事给底图（在线 / 离线），有事给"底图 + 红点"或空白帧（见
/// `TrayFrame`）。
///
/// 与 `refresh` 里那几样一样，一律现读、不信缓存：这条路径同时服务"有事了 / 没事了"、
/// "闪动的一拍"与"在线状态变了"三种来源，只有真值不会分叉。
fn paint_tray_icon(app: &AppHandle) {
    let Some(h) = handles() else { return };
    let online = local_online(app);
    // 亮灭由两个原子量一起决定；灭拍给的是**空白帧**（见 `TrayFrame`）。
    let frame = tray_frame(ALERT.load(Ordering::SeqCst), LIT.load(Ordering::SeqCst));
    if let Err(e) = h.tray.set_icon(Some(tray_icon(online, frame))) {
        warn!("托盘图标更新失败: {e}");
    }
}

/// 把状态点、勾选、托盘图标、tooltip、菜单文字一起刷成当前真值的样子。
///
/// 一律从 `state.is_online()` 现读，不信任何一处缓存：这条路径同时服务"托盘切的"、
/// "面板切的"与"启动时是什么"三种来源，只有真值不会分叉。文字随当前语言重写
/// （切换语言时 `set_language` 也走这里）——`set_text` 与状态无关，重复调用没有副作用。
fn refresh(app: &AppHandle) {
    let Some(h) = handles() else { return };
    let online = local_online(app);

    // 就地改：状态头与各动作项的文字、点色；两个子项用原生勾选表示"当前是哪个"。
    // 语言切换（`refresh_language`）也走这里，所以每个新增菜单项都要在列。
    let texts = [
        h.open
            .set_text(i18n::t("tray.open"))
            .map_err(|e| e.to_string()),
        h.presence
            .set_text(i18n::t("tray.status"))
            .map_err(|e| e.to_string()),
        h.online
            .set_text(i18n::t("tray.online"))
            .map_err(|e| e.to_string()),
        h.offline
            .set_text(i18n::t("tray.offline"))
            .map_err(|e| e.to_string()),
        h.copy_address
            .set_text(i18n::t("tray.copy_address"))
            .map_err(|e| e.to_string()),
        h.open_inbox
            .set_text(i18n::t("tray.open_inbox"))
            .map_err(|e| e.to_string()),
        h.check_update
            .set_text(i18n::t("tray.check_update"))
            .map_err(|e| e.to_string()),
        h.quit
            .set_text(i18n::t("tray.quit"))
            .map_err(|e| e.to_string()),
    ];
    if let Some(e) = texts.into_iter().find_map(Result::err) {
        warn!("托盘菜单文字更新失败: {e}");
    }
    if let Err(e) = h.presence.set_icon(Some(dot_image(for_state(online), app))) {
        warn!("托盘状态点更新失败: {e}");
    }
    if let Err(e) = h
        .online
        .set_checked(online)
        .and_then(|()| h.offline.set_checked(!online))
    {
        warn!("托盘勾选更新失败: {e}");
    }
    // 图标走 `paint_tray_icon`：它按当前那一拍画（有事那一档正在闪，直接画底图会打断它，
    // 下一拍还得由闪动线程补回来 —— 一次闪断）。
    paint_tray_icon(app);
    apply_tooltip(app);
}

/// 切换语言后让托盘菜单**就地**换字（不重建菜单：Linux 上 `set_menu` 换不了）。
pub fn refresh_language(app: &AppHandle) {
    refresh(app);
}

fn for_state(online: bool) -> (u8, u8, u8) {
    if online {
        DOT_ONLINE
    } else {
        DOT_OFFLINE
    }
}

/// 托盘临时提示的显示时长（约 3 秒：足够在托盘图标上看到，又不至于长时间压住常态 tooltip）。
const TRAY_TIP_DURATION: Duration = Duration::from_millis(3_000);

/// 托盘临时 tooltip 的语义。
///
/// 存语义而不是渲染好的字符串：语言切换时 `refresh` 会按新语言重算同一句提示；
/// 提示过期后回落到的常规 tooltip 也按**当时**的在线状态与语言现算。
#[derive(Clone, Debug, PartialEq, Eq)]
enum TrayTip {
    Copied(String),
    CopyFailed,
    OpenInboxFailed,
    UpdateUptodate,
    UpdateAvailable(String),
    UpdateFailed,
    UpdateChecking,
}

/// 临时 tooltip 的代际状态：`generation` 每触发一次 +1；旧定时器拿着旧代号来 `expire`
/// 时直接失配退场，不会把后来触发的新提示清掉。
#[derive(Debug, Default)]
struct TipState {
    generation: u64,
    tip: Option<TrayTip>,
}

impl TipState {
    fn show(&mut self, tip: TrayTip) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.tip = Some(tip);
        self.generation
    }

    /// 定时器到点：代号仍匹配才清掉提示（返回 true = 该恢复常规 tooltip）。
    fn expire(&mut self, generation: u64) -> bool {
        if self.generation != generation || self.tip.is_none() {
            return false;
        }
        self.tip = None;
        true
    }

    fn current(&self) -> Option<&TrayTip> {
        self.tip.as_ref()
    }
}

/// 当前临时提示。锁只保护这份小状态，**绝不跨 tray 调用持锁**（见 `handles`）。
static TIP_STATE: Mutex<TipState> = Mutex::new(TipState {
    generation: 0,
    tip: None,
});

/// 托盘 tooltip 里的一行通知摘要（未读消息 / 群邀请 / 待处理通知）。空串 = 没有摘要，
/// tooltip 回落为在线/离线文案。只存已经清洗/截断过的文本；写入见 `tray_set_summary`。
static SUMMARY: Mutex<String> = Mutex::new(String::new());

/// 摘要最多保留这么多字符，超出后截断并加 `…`（Windows 托盘 tooltip 有长度上限）。
const SUMMARY_MAX_CHARS: usize = 80;

/// 把摘要收成单行并限长：`\r` / `\n` / 连续空白折成单个空格、trim，按字符（不是字节）
/// 截断到 `SUMMARY_MAX_CHARS` 个字符再加 `…`。空串或纯空白 = 清除摘要。
fn normalize_tooltip_summary(raw: &str) -> String {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= SUMMARY_MAX_CHARS {
        return collapsed;
    }
    let mut out: String = collapsed.chars().take(SUMMARY_MAX_CHARS).collect();
    out.push('…');
    out
}

/// 写入摘要槽；返回 true 表示文本真的变了（才需要重刷 tooltip）。锁只包住赋值，
/// 绝不在持锁时做 tray 调用（见 `handles` 那段）。
fn set_summary_text(slot: &Mutex<String>, raw: &str) -> bool {
    let next = normalize_tooltip_summary(raw);
    let Ok(mut current) = slot.lock() else {
        return false;
    };
    if *current == next {
        return false;
    }
    *current = next;
    true
}

/// 当前摘要的副本（空串 = 没有摘要）。
fn current_summary() -> String {
    SUMMARY
        .lock()
        .map(|summary| summary.clone())
        .unwrap_or_default()
}

/// `update_check` 的结果 → 托盘临时提示。已有检查/更新在跑时 `update_check` 会把当前快照
/// 原样还回来，这里统一归到「正在检查更新…」。
fn tray_tip_for_update(state: &crate::update::UpdateState) -> TrayTip {
    use crate::update::Phase;
    match state.phase {
        Phase::Available => TrayTip::UpdateAvailable(
            state
                .version
                .as_deref()
                .unwrap_or("")
                .trim()
                .trim_start_matches('v')
                .to_string(),
        ),
        Phase::Uptodate => TrayTip::UpdateUptodate,
        Phase::Checking | Phase::Downloading | Phase::Verifying | Phase::Applying => {
            TrayTip::UpdateChecking
        }
        Phase::Error | Phase::Idle => TrayTip::UpdateFailed,
    }
}

/// 当前该显示的托盘 tooltip（纯函数）：临时提示 > 通知摘要（非空）> 在线/离线常规文案。
fn tooltip_for(
    lang: i18n::Lang,
    online: bool,
    tip: Option<&TrayTip>,
    summary: Option<&str>,
) -> String {
    if let Some(tip) = tip {
        return match tip {
            TrayTip::Copied(addr) => i18n::translate_with(lang, "tray.tip.copied", addr),
            TrayTip::CopyFailed => i18n::translate(lang, "tray.tip.copy_failed").to_string(),
            TrayTip::OpenInboxFailed => {
                i18n::translate(lang, "tray.tip.open_inbox_failed").to_string()
            }
            TrayTip::UpdateUptodate => i18n::translate(lang, "tray.tip.update_uptodate").to_string(),
            TrayTip::UpdateAvailable(version) => i18n::translate_with(
                lang,
                "tray.tip.update_available",
                version.trim_start_matches('v'),
            ),
            TrayTip::UpdateFailed => i18n::translate(lang, "tray.tip.update_failed").to_string(),
            TrayTip::UpdateChecking => i18n::translate(lang, "tray.tip.update_checking").to_string(),
        };
    }
    if let Some(summary) = summary {
        let summary = summary.trim();
        if !summary.is_empty() {
            return summary.to_string();
        }
    }
    let key = if online {
        "tray.tooltip.online"
    } else {
        "tray.tooltip.offline"
    };
    i18n::translate(lang, key).to_string()
}

/// 当前是否有正在显示的 3 秒临时提示（悬停卡片据此决定要不要弹）。
pub(crate) fn tray_tip_active() -> bool {
    TIP_STATE
        .lock()
        .map(|state| state.current().is_some())
        .unwrap_or(false)
}

/// 按当前真值（在线/离线 + 当前语言 + 当前临时提示 + 当前摘要）刷新托盘 tooltip。
pub(crate) fn apply_tooltip(app: &AppHandle) {
    let Some(h) = handles() else { return };
    // 卡片显示期间隐藏原生 tooltip（避免与卡片重叠）；卡片隐藏后这里按当前真值恢复。
    if crate::tray_card::is_visible() {
        if let Err(e) = h.tray.set_tooltip(None::<&str>) {
            warn!("托盘提示隐藏失败: {e}");
        }
        return;
    }
    let online = local_online(app);
    let tip = TIP_STATE
        .lock()
        .ok()
        .and_then(|state| state.current().cloned());
    let summary = current_summary();
    let text = tooltip_for(i18n::current(), online, tip.as_ref(), Some(summary.as_str()));
    if let Err(e) = h.tray.set_tooltip(Some(text.as_str())) {
        warn!("托盘提示更新失败: {e}");
    }
}

/// 显示一条约 3 秒的托盘临时提示，到点后恢复常规 tooltip。
///
/// 每次触发拿一个新的代号；旧定时器到点时代号失配，不会覆盖后来触发的新提示。恢复时
/// 重新按当前在线/离线与当前语言计算，所以中途切换状态或语言仍会落到正确的常规 tooltip。
fn show_tray_tip(app: &AppHandle, tip: TrayTip) {
    // 3 秒临时提示期间不弹卡片；已经在显示的卡片先收掉，避免两块提示叠在一起。
    crate::tray_card::hide_card(app);
    let generation = {
        let Ok(mut state) = TIP_STATE.lock() else {
            return;
        };
        state.show(tip)
    };
    apply_tooltip(app);

    let timer_app = app.clone();
    let spawned = std::thread::Builder::new()
        .name("tray-tip".into())
        .spawn(move || {
            std::thread::sleep(TRAY_TIP_DURATION);
            let expired = TIP_STATE
                .lock()
                .map(|mut state| state.expire(generation))
                .unwrap_or(false);
            if expired {
                apply_tooltip(&timer_app);
            }
        });
    if let Err(e) = spawned {
        // 定时器起不来时立刻把临时提示收掉，别让 tooltip 永远停在提示上。
        warn!("托盘临时提示定时线程起不来（立即恢复常规 tooltip）: {e}");
        let expired = TIP_STATE
            .lock()
            .map(|mut state| state.expire(generation))
            .unwrap_or(false);
        if expired {
            apply_tooltip(app);
        }
    }
}

/// 这一拍该画哪一张图。
///
/// 闪动是**整帧交替**：亮拍是"底图 + 红点"，灭拍是**一张看不见的空白**（图标整个消失一拍）。
/// 不是"红点自己一明一灭"—— 那样在任务栏上只是一颗点在抖，扫一眼看不出"有事"；整帧亮灭
/// 才是"这块地方在闪"（与手机/系统那些"图标闪烁提醒"同一种语言）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TrayFrame {
    /// 没事：底图本身（在线 / 离线）。
    Base,
    /// 有事 · 亮拍：底图 + 右上角那颗红点。
    Badged,
    /// 有事 · 灭拍：**看不见的空白帧**（图标消失一拍）。
    Blank,
}

/// 当前真值 → 这一拍画哪张。
fn tray_frame(alert: bool, lit: bool) -> TrayFrame {
    match (alert, lit) {
        (false, _) => TrayFrame::Base,
        (true, true) => TrayFrame::Badged,
        (true, false) => TrayFrame::Blank,
    }
}

/// 托盘图标：在线 = `tauri.conf.json` 的 `trayIcon.iconPath` 同一张图；离线 = 整颗转灰
/// （与球心 logo 在离线时转 `--muted` 是同一套语言，形状不动、只换色）。
///
/// 两张都是**编译期**解码成 RGBA（`include_image!` 走 tauri-codegen），所以运行时不需要
/// `image-png` feature；代价是这里必须与配置里的 iconPath 保持一致。
///
/// 有事那一档的两张（`Badged` / `Blank`）是**运行时合成**的：`badged_rgba` 在底图右上角盖一颗
/// 红点，`blank_rgba` 给一张同尺寸、看不见的空白帧 —— 都省掉跟着底图一起改的资源文件。
fn tray_icon(online: bool, frame: TrayFrame) -> Image<'static> {
    let base = base_icon(online);
    let (w, h) = (base.width(), base.height());
    match frame {
        TrayFrame::Base => base.clone(),
        TrayFrame::Badged => Image::new_owned(badged_rgba(base.rgba(), w, h), w, h),
        TrayFrame::Blank => Image::new_owned(blank_rgba(w, h), w, h),
    }
}

/// 灭拍的空白帧：**整张透明，只留一个 α=1 的像素**（同尺寸）。
///
/// **为什么是"一张全透明的图"而不是 `set_icon(None)`**：那一条是把图标从通知区**摘掉**，托盘会
/// 当场少一格、下一下再插回来（还可能重排），闪动就成了"图标跳来跳去"；而且摘掉的那半秒里
/// 点击/悬停也落不到这颗图标上（`Shell_NotifyIconGetRect` 问不到位置）。画一张全透明的，图标
/// 一直在、位置一直对，只是这半秒里什么都看不见 —— 这正是要的效果。
///
/// **为什么还要留一个 α=1 的像素**（实测，Win11 26200）：给 Explorer 一张**整张全透明**的图标，
/// 它不画空，而是画一个 16×16 的**占位黑块**（点阵/黑方块，取决于尺寸）—— 闪起来就成了
/// "图标 ↔ 黑方块"。留一个 α=1 的点（渲染上等于看不见：实测那一帧除任务栏底色外一个像素都
/// 不差）之后它就不算"空图标"了。1×1 的全透明图也一样不行（一样吃占位黑块）。
fn blank_rgba(w: u32, h: u32) -> Vec<u8> {
    let mut rgba = vec![0u8; (w as usize) * (h as usize) * 4];
    // 只留一个 α=1 的像素（渲染上等于看不见）。
    let keep = ((h / 2 * w + w / 2) * 4) as usize;
    rgba[keep + 3] = 1;
    rgba
}

/// 底色那张图（在线 / 离线）放在静态格里 —— 初始化就地写在这里，第二张也是。
///
/// 为什么非得过静态格：`Image::rgba` 的签名是 `fn rgba(&'a self) -> &'a [u8]`
/// （`impl<'a> Image<'a>`），对 `Image<'static>` 来说它要一个 `&'static self`
/// —— 临时值上根本调不出来。
static ICON_ONLINE: LazyLock<Image<'static>> =
    LazyLock::new(|| tauri::include_image!("icons/32x32.png"));
static ICON_OFFLINE: LazyLock<Image<'static>> =
    LazyLock::new(|| tauri::include_image!("icons/32x32-offline.png"));

fn base_icon(online: bool) -> &'static Image<'static> {
    if online {
        &ICON_ONLINE
    } else {
        &ICON_OFFLINE
    }
}

/// 有事那一档的图标：**底图一个像素都不动**，只在右上角盖一颗红点。
///
/// 红点是"盖在图标上"的角标 —— 与系统在任务栏按钮、头像上盖角标是同一套语言：底图尺寸、
/// 位置全不变，只是右上角被盖住一部分（所以红点落在底图自己那块墨迹上，是**有意**的）。
/// 底色（在线 / 离线）也照旧看得见：点只盖住右上那一角。
fn badged_rgba(base: &[u8], w: u32, h: u32) -> Vec<u8> {
    debug_assert_eq!(
        base.len(),
        (w as usize) * (h as usize) * 4,
        "底图必须正好是画布的 RGBA"
    );
    let mut canvas = base.to_vec();

    let dot = ratio_side(w, BADGE_RATIO);
    let margin = (w as f64 * BADGE_MARGIN).round() as u32;
    let circle = circle_rgba(DOT_ALERT, dot, 1.0);
    over_into(
        &mut canvas,
        w,
        w.saturating_sub(margin + dot),
        margin,
        &circle,
        dot,
    );
    canvas
}

/// 比例 → 像素边长（至少 1px：0 边长会把那一档整个画没）。
fn ratio_side(canvas: u32, ratio: f64) -> u32 {
    ((canvas as f64 * ratio).round() as u32).max(1)
}

/// source-over：把 `src`（side×side RGBA）叠到画布的 (dx,dy)。
///
/// 红点那一块底下是底图自己的墨迹（角标就盖在图标上），所以这里必须按混合算而不是覆盖：
/// `out_a = sa + da·(1-sa)`，颜色按各自的 alpha 加权 —— 红点边缘那圈软边压在球面上才不会
/// 切出一条硬边。
fn over_into(dst: &mut [u8], cw: u32, dx: u32, dy: u32, src: &[u8], side: u32) {
    for y in 0..side {
        for x in 0..side {
            let s = ((y * side + x) * 4) as usize;
            let sa = u32::from(src[s + 3]);
            if sa == 0 {
                continue;
            }
            let d = ((dy + y) * cw + dx + x) as usize * 4;
            let da = u32::from(dst[d + 3]) * (255 - sa) / 255;
            let out_a = sa + da;
            for c in 0..3 {
                dst[d + c] =
                    ((u32::from(src[s + c]) * sa + u32::from(dst[d + c]) * da) / out_a) as u8;
            }
            dst[d + 3] = out_a as u8;
        }
    }
}

/// 画一颗实心圆点当菜单图标。
///
/// 尺寸按窗口 DPI 缩放（菜单图标位是逻辑 16px，1:1 画出来在 125%/150% 上会小一圈）。
fn dot_image(rgb: (u8, u8, u8), app: &AppHandle) -> Image<'static> {
    let scale = app
        .get_webview_window("main")
        .and_then(|w| w.scale_factor().ok())
        .unwrap_or(1.0);
    let slot = dot_slot(scale);
    Image::new_owned(dot_rgba(rgb, slot), slot, slot)
}

/// 菜单图标位的物理边长：逻辑 16px × 缩放。下限 8px —— 缩放出个极小的值时，
/// 半径会小到一颗都画不出来（`radius < 1` 时圆心判定恒假），宁可略大。
fn dot_slot(scale: f64) -> u32 {
    (DOT_SLOT * scale).round().max(8.0) as u32
}

/// 菜单里那颗状态点：直径 = 图标位的一半（`DOT_RATIO`）。
fn dot_rgba(rgb: (u8, u8, u8), slot: u32) -> Vec<u8> {
    circle_rgba(rgb, slot, DOT_RATIO)
}

/// 实心圆的 RGBA 缓冲：圆居中、直径 = 边长 × `ratio`，边缘 4×4 超采样抗锯齿 ——
/// 就十几像素的东西，硬边一眼能看出锯齿。菜单里的状态点（`DOT_RATIO`）与托盘上的红点
/// （`1.0` = 铺满）共用它。
fn circle_rgba(rgb: (u8, u8, u8), slot: u32, ratio: f64) -> Vec<u8> {
    const SUB: u32 = 4;
    let radius = slot as f64 * ratio / 2.0;
    let mid = slot as f64 / 2.0;

    let mut rgba = Vec::with_capacity((slot * slot * 4) as usize);
    for y in 0..slot {
        for x in 0..slot {
            let mut inside = 0;
            for sy in 0..SUB {
                for sx in 0..SUB {
                    let px = x as f64 + (sx as f64 + 0.5) / SUB as f64 - mid;
                    let py = y as f64 + (sy as f64 + 0.5) / SUB as f64 - mid;
                    if px * px + py * py <= radius * radius {
                        inside += 1;
                    }
                }
            }
            rgba.extend_from_slice(&[rgb.0, rgb.1, rgb.2, (inside * 255 / (SUB * SUB)) as u8]);
        }
    }
    rgba
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alpha_at(buf: &[u8], slot: u32, x: u32, y: u32) -> u8 {
        buf[((y * slot + x) * 4 + 3) as usize]
    }

    /// 菜单图标位必须跟着 DPI 走：不缩放的话在 125%/150% 上点会小一圈；
    /// 极小/异常的缩放值要落在下限上，而不是画出一颗看不见的点（半径为 0 → 全透明）。
    #[test]
    fn dot_slot_follows_dpi_and_keeps_a_floor() {
        assert_eq!(dot_slot(1.0), 16);
        assert_eq!(dot_slot(1.25), 20);
        assert_eq!(dot_slot(1.5), 24);
        assert_eq!(dot_slot(0.1), 8, "退化缩放走下限，别产出半径 0 的空图");
    }

    /// 缓冲区必须正好是边长的 RGBA 方阵，圆心不透明、四角全透明、上色用的是给的那个色。
    #[test]
    fn dot_is_centred_opaque_and_leaves_the_corners_empty() {
        let slot = 16;
        let buf = dot_rgba(DOT_ONLINE, slot);
        assert_eq!(
            buf.len(),
            (slot * slot * 4) as usize,
            "必须是 slot² 的 RGBA"
        );

        let mid = slot / 2;
        assert_eq!(alpha_at(&buf, slot, mid, mid), 255, "圆心应完全不透明");
        assert_eq!(
            &buf[((mid * slot + mid) * 4) as usize..][..3],
            &[DOT_ONLINE.0, DOT_ONLINE.1, DOT_ONLINE.2]
        );
        for (x, y) in [(0, 0), (slot - 1, 0), (0, slot - 1), (slot - 1, slot - 1)] {
            assert_eq!(alpha_at(&buf, slot, x, y), 0, "四角在圆外");
        }
    }

    /// 边缘是软的（抗锯齿），而点的大小就是它声称的直径：
    /// 半透明像素必须存在，且**覆盖度之和**（α/255 累加）应接近直径 `slot/2` 的圆面积
    /// —— 只数"完全不透明"的像素会漏掉整圈软边，比圆面积明显偏小。
    #[test]
    fn dot_edge_is_antialiased_and_area_matches_its_diameter() {
        let slot = 16;
        let buf = dot_rgba(DOT_OFFLINE, slot);
        let alphas: Vec<u8> = (0..slot * slot)
            .map(|i| buf[(i * 4 + 3) as usize])
            .collect();
        assert!(
            alphas.iter().any(|&a| a > 0 && a < 255),
            "边缘应有半透明像素（否则就是硬边）"
        );

        let coverage: f64 = alphas.iter().map(|&a| f64::from(a) / 255.0).sum();
        let r = slot as f64 * DOT_RATIO / 2.0;
        let area = std::f64::consts::PI * r * r;
        assert!(
            (coverage - area).abs() < area * 0.08,
            "覆盖度之和 {coverage} 应接近半径 {r} 的圆面积 {area}"
        );
    }

    /// 渲染出来的图必须正好是画布的 RGBA（尺寸/形状都不许变）：托盘图标按它自己的尺寸上屏，
    /// 少一个字节就是一张错位的图。
    #[test]
    fn badged_icon_keeps_the_base_canvas_and_the_alert_dot_lands_top_right() {
        let base = base_icon(true);
        let (w, h) = (base.width(), base.height());
        let badged = badged_rgba(base.rgba(), w, h);
        assert_eq!(badged.len(), (w * h * 4) as usize, "必须是画布的 RGBA");

        let dot = ratio_side(w, BADGE_RATIO);
        let margin = (w as f64 * BADGE_MARGIN).round() as u32;
        let (cx, cy) = (w - margin - dot / 2, margin + dot / 2);
        let c = ((cy * w + cx) * 4) as usize;
        assert_eq!(badged[c + 3], 255, "红点圆心应完全不透明");
        assert_eq!(
            &badged[c..c + 3],
            [DOT_ALERT.0, DOT_ALERT.1, DOT_ALERT.2],
            "圆心应是那颗红（这一块底图是空的，红点不该被稀释）"
        );

        // 红点整颗都在画布内：右、上两条边各留了 margin 的空白。
        for (x, y) in [(w - 1, cy), (cx, 0)] {
            assert_eq!(alpha_at(&badged, w, x, y), 0, "红点越出画布或贴到边上");
        }
    }

    /// 底图**一个像素都不动**：红点只盖在右上角那块，图标本体（尺寸、位置、颜色）照旧 ——
    /// 用一张纯白不透明的假底图，断言就只关于我们的几何：点之外处处还是那片白。
    #[test]
    fn badge_only_covers_the_top_right_corner() {
        let (w, h) = (32u32, 32u32);
        let white: Vec<u8> = [255u8, 255, 255, 255].repeat((w * h) as usize);
        let badged = badged_rgba(&white, w, h);

        let dot = ratio_side(w, BADGE_RATIO);
        let margin = (w as f64 * BADGE_MARGIN).round() as u32;
        // 点占的那块：x ∈ [w-margin-dot, w-margin)，y ∈ [margin, margin+dot)
        let (x0, x1) = (w - margin - dot, w - margin);
        let (y0, y1) = (margin, margin + dot);

        for y in 0..h {
            for x in 0..w {
                let inside = (x0..x1).contains(&x) && (y0..y1).contains(&y);
                if inside {
                    continue;
                }
                let i = ((y * w + x) * 4) as usize;
                assert_eq!(
                    &badged[i..i + 4],
                    &white[i..i + 4],
                    "点之外（{x},{y}）不该被动过"
                );
            }
        }
        // 左上角也原样是那片白 —— 没有任何"挪走底图 / 让位"的动作。
        assert_eq!(alpha_at(&badged, w, 0, 0), 255, "白底图左上角应原样保留");
        // 而那片墨迹的右上角确实被盖住了（这正是"红点压在图标上"）。
        let c = (((y0 + dot / 2) * w + x0 + dot / 2) * 4) as usize;
        assert_eq!(&badged[c..c + 3], [DOT_ALERT.0, DOT_ALERT.1, DOT_ALERT.2]);
    }

    /// 双击是"时间差"这一件事：窗口内算双击、窗口外算单击、第一下永远是单击。
    /// 判定单拎出来测（`take_double_click`），是因为它是这条路上唯一有分支的真逻辑。
    #[test]
    fn double_click_window_is_a_timing_question() {
        let t0 = Instant::now();

        assert!(
            !take_double_click(&Mutex::new(None), t0),
            "第一下永远是单击"
        );
        assert!(
            take_double_click(&Mutex::new(Some(t0)), t0 + DOUBLE_CLICK_WINDOW),
            "间隔正好等于窗口也算双击（边界含在内）"
        );
        assert!(
            !take_double_click(
                &Mutex::new(Some(t0)),
                t0 + DOUBLE_CLICK_WINDOW + Duration::from_millis(1)
            ),
            "越过窗口一格就是单击"
        );
    }

    /// 双击之后基准清零：连点的第三下要重新算作"第一下"，否则用户"点-点-点"会被读成一串双击，
    /// 每一下都去开面板。
    #[test]
    fn third_click_starts_over() {
        let slot = Mutex::new(None);
        let t0 = Instant::now();

        assert!(!take_double_click(&slot, t0), "1: 单击");
        assert!(
            take_double_click(&slot, t0 + Duration::from_millis(100)),
            "2: 双击（基准清零）"
        );
        assert!(
            !take_double_click(&slot, t0 + Duration::from_millis(200)),
            "3: 新的第一下 = 单击"
        );
        assert!(
            take_double_click(&slot, t0 + Duration::from_millis(250)),
            "4: 又成对 = 双击"
        );
    }

    /// 没事的时候那张图就是底图本身；有事那一档才动笔（亮拍合成、灭拍看不见）。
    ///
    /// 读字节要一个 `&'static self`（见 `base_icon`），所以这几张放进静态格，而不是本地变量。
    #[test]
    fn plain_icon_is_the_base_untouched() {
        static PLAIN_ONLINE: LazyLock<Image<'static>> =
            LazyLock::new(|| tray_icon(true, TrayFrame::Base));
        static PLAIN_OFFLINE: LazyLock<Image<'static>> =
            LazyLock::new(|| tray_icon(false, TrayFrame::Base));
        static BADGED_ONLINE: LazyLock<Image<'static>> =
            LazyLock::new(|| tray_icon(true, TrayFrame::Badged));

        assert_eq!(
            PLAIN_ONLINE.rgba(),
            base_icon(true).rgba(),
            "没事那一档不该被改过"
        );
        assert_eq!(
            PLAIN_OFFLINE.rgba(),
            base_icon(false).rgba(),
            "离线那张同理"
        );
        assert_ne!(
            BADGED_ONLINE.rgba(),
            base_icon(true).rgba(),
            "有事那一档必须是合出来的"
        );
    }

    /// 灭拍是**整张看不见**：尺寸照旧（托盘那一格不跟着变），所有像素都透明 —— 只留一个 α=1
    /// 的点（那一个点是给 Explorer 看的，见 `blank_rgba`；渲染上等于看不见）。
    #[test]
    fn blank_frame_is_invisible_and_keeps_the_canvas() {
        static BLANK: LazyLock<Image<'static>> =
            LazyLock::new(|| tray_icon(true, TrayFrame::Blank));
        let base = base_icon(true);

        assert_eq!(
            (BLANK.width(), BLANK.height()),
            (base.width(), base.height()),
            "尺寸不能变"
        );

        let alphas: Vec<u8> = BLANK.rgba().iter().skip(3).step_by(4).copied().collect();
        let kept = alphas.iter().filter(|&&a| a > 0).count();
        assert_eq!(kept, 1, "只该留一个非透明像素（否则 Explorer 画占位黑块）");
        assert_eq!(
            alphas.iter().copied().max(),
            Some(1),
            "留的那个点也必须是 α=1（看不见）"
        );
        assert!(
            BLANK.rgba().iter().step_by(4).all(|&r| r == 0),
            "空白帧不该有任何 RGB 墨迹"
        );
    }

    /// 三个档位各自的取值：没事一律底图；有事亮拍是合成的那张、灭拍是空白。
    #[test]
    fn frames_follow_the_two_flags() {
        assert_eq!(tray_frame(false, false), TrayFrame::Base);
        assert_eq!(
            tray_frame(false, true),
            TrayFrame::Base,
            "没事时亮灭都画底图"
        );
        assert_eq!(tray_frame(true, true), TrayFrame::Badged);
        assert_eq!(tray_frame(true, false), TrayFrame::Blank);
    }

    /// source-over：半透明的红叠在透明底上 = 红 + 一半的 α；不透明的源直接盖住底。
    #[test]
    fn over_blends_by_alpha() {
        let mut dst = [0u8; 4];
        over_into(&mut dst, 1, 0, 0, &[255, 0, 0, 128], 1);
        assert_eq!(&dst[..3], &[255, 0, 0]);
        assert!((128..=130).contains(&dst[3]), "α 应是一半: {}", dst[3]);

        let mut dst = [0u8, 0, 255, 255];
        over_into(&mut dst, 1, 0, 0, &[255, 0, 0, 255], 1);
        assert_eq!(dst, [255, 0, 0, 255], "完全不透明的源直接盖住底");
    }

    /// 本机地址 = 首选 IPv4 + 实际监听端口；缺地址或端口未起来（0）明确报错，
    /// 不拼出一个假地址骗用户去粘贴。
    #[test]
    fn local_address_formats_ip_and_port() {
        assert_eq!(
            format_local_address(Some("192.168.1.5"), 3890),
            Ok("192.168.1.5:3890".to_string())
        );
        assert_eq!(
            format_local_address(Some(" 10.0.0.8 "), 3901),
            Ok("10.0.0.8:3901".to_string()),
            "首尾空白不应落进地址"
        );
        assert!(format_local_address(None, 3890).is_err(), "没有内网地址");
        assert!(
            format_local_address(Some("   "), 3890).is_err(),
            "空地址按没有地址处理"
        );
        assert!(
            format_local_address(Some("192.168.1.5"), 0).is_err(),
            "端口 0 = HTTP 服务还没起来"
        );
    }

    /// 菜单项 id → 动作必须一一对应：每个 id 只落到自己的分支，未知 id / 子菜单头忽略。
    #[test]
    fn menu_ids_map_to_actions() {
        assert_eq!(menu_action(MENU_OPEN), MenuAction::Open);
        assert_eq!(menu_action(MENU_ONLINE), MenuAction::Online);
        assert_eq!(menu_action(MENU_OFFLINE), MenuAction::Offline);
        assert_eq!(menu_action(MENU_COPY_ADDRESS), MenuAction::CopyAddress);
        assert_eq!(menu_action(MENU_OPEN_INBOX), MenuAction::OpenInbox);
        assert_eq!(menu_action(MENU_CHECK_UPDATE), MenuAction::CheckUpdate);
        assert_eq!(menu_action(MENU_QUIT), MenuAction::Quit);
        assert_eq!(menu_action(MENU_PRESENCE), MenuAction::Unknown);
        assert_eq!(menu_action("no-such-item"), MenuAction::Unknown);
    }

    /// 托盘 → 前端的 `orb://tray_action` 载荷形状：字段名/序列化 tag 必须与
    /// `App.svelte` 的 `TrayAction` 联合类型对得上。
    #[test]
    fn tray_action_event_shapes_match_frontend() {
        let copied = serde_json::to_value(TrayAction::Copied {
            text: "192.168.1.5:3890".to_string(),
        })
        .unwrap();
        assert_eq!(
            copied,
            serde_json::json!({ "kind": "copied", "text": "192.168.1.5:3890" })
        );
        assert_eq!(
            serde_json::to_value(TrayAction::CopyFailed).unwrap(),
            serde_json::json!({ "kind": "copy_failed" })
        );
        assert_eq!(
            serde_json::to_value(TrayAction::OpenFailed {
                error: "boom".to_string()
            })
            .unwrap(),
            serde_json::json!({ "kind": "open_failed", "error": "boom" })
        );
    }

    /// tooltip 文本构造是纯函数：中英文、常规在线/离线、以及每类临时提示都要逐字对。
    #[test]
    fn tray_tooltip_texts_are_localized() {
        let copied = TrayTip::Copied("192.168.1.5:3890".to_string());
        assert_eq!(
            tooltip_for(i18n::Lang::ZhCn, true, Some(&copied), None),
            "OrbDrop 遨桌 · 已复制 192.168.1.5:3890"
        );
        assert_eq!(
            tooltip_for(i18n::Lang::En, true, Some(&copied), None),
            "OrbDrop · Copied 192.168.1.5:3890"
        );

        let cases: &[(TrayTip, &str, &str)] = &[
            (
                TrayTip::CopyFailed,
                "OrbDrop 遨桌 · 复制失败",
                "OrbDrop · Copy failed",
            ),
            (
                TrayTip::OpenInboxFailed,
                "OrbDrop 遨桌 · 打开收件目录失败",
                "OrbDrop · Couldn't open inbox",
            ),
            (
                TrayTip::UpdateUptodate,
                "OrbDrop 遨桌 · 已是最新版",
                "OrbDrop · You're up to date",
            ),
            (
                TrayTip::UpdateAvailable("v0.5.0".to_string()),
                "OrbDrop 遨桌 · 发现新版本 v0.5.0",
                "OrbDrop · Version 0.5.0 available",
            ),
            (
                TrayTip::UpdateFailed,
                "OrbDrop 遨桌 · 检查更新失败",
                "OrbDrop · Update check failed",
            ),
            (
                TrayTip::UpdateChecking,
                "OrbDrop 遨桌 · 正在检查更新…",
                "OrbDrop · Checking for updates…",
            ),
        ];
        for (tip, zh, en) in cases {
            assert_eq!(tooltip_for(i18n::Lang::ZhCn, true, Some(tip), None), *zh);
            assert_eq!(tooltip_for(i18n::Lang::En, true, Some(tip), None), *en);
        }

        assert_eq!(
            tooltip_for(i18n::Lang::ZhCn, true, None, None),
            "OrbDrop 遨桌 · 在线"
        );
        assert_eq!(
            tooltip_for(i18n::Lang::En, true, None, None),
            "OrbDrop · Online"
        );
        assert_eq!(
            tooltip_for(i18n::Lang::ZhCn, false, None, None),
            "OrbDrop 遨桌 · 离线（对局域网隐身）"
        );
        assert_eq!(
            tooltip_for(i18n::Lang::En, false, None, None),
            "OrbDrop · Offline (invisible on LAN)"
        );
    }

    /// tooltip 优先级：临时提示 > 通知摘要（非空）> 在线/离线；空/纯空白摘要不算摘要。
    #[test]
    fn tray_summary_priority_puts_tip_first() {
        let tip = TrayTip::Copied("192.168.1.5:3890".to_string());
        assert_eq!(
            tooltip_for(i18n::Lang::ZhCn, true, Some(&tip), Some("3 条未读")),
            "OrbDrop 遨桌 · 已复制 192.168.1.5:3890",
            "临时提示压过摘要"
        );
        assert_eq!(
            tooltip_for(i18n::Lang::ZhCn, true, None, Some("3 条未读")),
            "3 条未读",
            "没有临时提示时摘要压过在线文案"
        );
        assert_eq!(
            tooltip_for(i18n::Lang::En, false, None, Some("3 unread · Alice: hi")),
            "3 unread · Alice: hi",
            "离线时摘要仍显示"
        );
        assert_eq!(
            tooltip_for(i18n::Lang::En, true, None, Some("   ")),
            "OrbDrop · Online",
            "空/纯空白摘要回落常规文案"
        );
        assert_eq!(
            tooltip_for(i18n::Lang::En, false, None, None),
            "OrbDrop · Offline (invisible on LAN)"
        );

        // 临时提示期间切换语言仍按新语言重渲染临时提示；过期后回落摘要。
        let mut state = TipState::default();
        let generation = state.show(TrayTip::CopyFailed);
        assert_eq!(
            tooltip_for(i18n::Lang::ZhCn, true, state.current(), Some("3 条未读")),
            "OrbDrop 遨桌 · 复制失败"
        );
        assert_eq!(
            tooltip_for(i18n::Lang::En, true, state.current(), Some("3 unread")),
            "OrbDrop · Copy failed"
        );
        assert!(state.expire(generation));
        assert_eq!(
            tooltip_for(i18n::Lang::En, true, state.current(), Some("3 unread")),
            "3 unread"
        );
    }

    /// 摘要入口的清洗与限长：折空白 / trim、按字符（不是字节）截断 80 字符加 `…`，
    /// 多字节字符不被切坏。
    #[test]
    fn tray_summary_normalizes_whitespace_and_truncates_by_chars() {
        assert_eq!(
            normalize_tooltip_summary("  3 条未读\r\n\tAlice：\n明天  见  "),
            "3 条未读 Alice： 明天 见"
        );
        assert_eq!(normalize_tooltip_summary(" \r\n\t "), "");

        let exact = "字".repeat(SUMMARY_MAX_CHARS);
        assert_eq!(normalize_tooltip_summary(&exact), exact);
        assert!(!normalize_tooltip_summary(&exact).ends_with('…'));

        let long_zh = "字".repeat(SUMMARY_MAX_CHARS + 17);
        let clipped = normalize_tooltip_summary(&long_zh);
        assert_eq!(clipped.chars().count(), SUMMARY_MAX_CHARS + 1);
        assert_eq!(clipped, format!("{}…", "字".repeat(SUMMARY_MAX_CHARS)));

        let long_emoji = "😀".repeat(SUMMARY_MAX_CHARS + 1);
        let clipped_emoji = normalize_tooltip_summary(&long_emoji);
        assert_eq!(clipped_emoji.chars().count(), SUMMARY_MAX_CHARS + 1);
        assert_eq!(
            clipped_emoji,
            format!("{}…", "😀".repeat(SUMMARY_MAX_CHARS))
        );
    }

    /// 摘要写入去重与清空：相同清洗结果早退；空串/纯空白把摘要清空。
    #[test]
    fn tray_summary_updates_only_when_changed() {
        let slot = Mutex::new(String::new());
        assert!(!set_summary_text(&slot, "  \n\t "), "空摘要不触发更新");

        assert!(set_summary_text(&slot, "3 条未读\n· Alice：在吗"));
        assert_eq!(*slot.lock().unwrap(), "3 条未读 · Alice：在吗");

        assert!(!set_summary_text(&slot, "3 条未读\r\n·  Alice：在吗"), "相同文本早退");
        assert!(set_summary_text(&slot, "5 条未读"));
        assert_eq!(*slot.lock().unwrap(), "5 条未读");

        assert!(set_summary_text(&slot, "   "), "空串/纯空白 = 清除摘要");
        assert_eq!(*slot.lock().unwrap(), "");
        assert!(!set_summary_text(&slot, ""), "已经为空时再清一次不触发更新");
    }

    /// 代号防串台：旧定时器不能清掉新提示；新提示到点后回落为当前在线状态 + 当前语言的常规文案。
    #[test]
    fn tip_generation_prevents_stale_restore() {
        let mut state = TipState::default();
        let first = state.show(TrayTip::Copied("10.0.0.8:3901".to_string()));
        assert_eq!(
            state.current(),
            Some(&TrayTip::Copied("10.0.0.8:3901".to_string()))
        );

        let second = state.show(TrayTip::CopyFailed);
        assert_ne!(first, second);
        assert!(!state.expire(first), "旧定时器不能清掉后来触发的新提示");
        assert_eq!(state.current(), Some(&TrayTip::CopyFailed));
        assert_eq!(
            tooltip_for(i18n::Lang::ZhCn, true, state.current(), None),
            "OrbDrop 遨桌 · 复制失败",
            "临时提示按当前语言现算"
        );
        assert_eq!(
            tooltip_for(i18n::Lang::En, true, state.current(), None),
            "OrbDrop · Copy failed"
        );

        assert!(state.expire(second));
        assert_eq!(state.current(), None);
        assert_eq!(
            tooltip_for(i18n::Lang::En, false, state.current(), None),
            "OrbDrop · Offline (invisible on LAN)",
            "过期后回到过期那一刻的在线状态与语言"
        );
        assert!(!state.expire(second), "同一代号只恢复一次");
    }

    /// `update_check` 的结果按 phase 映射到临时提示：发现新版 / 已是最新 / 已有流程在跑 / 失败。
    #[test]
    fn update_result_maps_to_tray_tip() {
        use crate::update::{Phase, UpdateState};

        let with = |phase, version: Option<&str>| UpdateState {
            phase,
            version: version.map(str::to_string),
            ..UpdateState::default()
        };

        assert_eq!(
            tray_tip_for_update(&with(Phase::Available, Some("0.5.0"))),
            TrayTip::UpdateAvailable("0.5.0".to_string())
        );
        assert_eq!(
            tray_tip_for_update(&with(Phase::Available, Some("v0.5.0"))),
            TrayTip::UpdateAvailable("0.5.0".to_string()),
            "版本号前导 v 不重复"
        );
        assert_eq!(
            tray_tip_for_update(&with(Phase::Uptodate, None)),
            TrayTip::UpdateUptodate
        );
        for phase in [
            Phase::Checking,
            Phase::Downloading,
            Phase::Verifying,
            Phase::Applying,
        ] {
            assert_eq!(
                tray_tip_for_update(&with(phase, None)),
                TrayTip::UpdateChecking,
                "{phase:?} 属于已有检查/更新流程在跑"
            );
        }
        assert_eq!(
            tray_tip_for_update(&with(Phase::Error, None)),
            TrayTip::UpdateFailed
        );
        assert_eq!(
            tray_tip_for_update(&with(Phase::Idle, None)),
            TrayTip::UpdateFailed
        );
    }
}
