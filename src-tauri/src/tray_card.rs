//! 托盘悬停「通知卡片」：Windows 上把悬停托盘图标时的原生单行 tooltip 换成一张
//! 无边框小卡片（未读 / 群邀请 / 更新 / 待处理摘要）；macOS / Linux 不建窗口，继续
//! 使用 `tray.rs` 的原生 tooltip 摘要。
//!
//! 数据流：
//!
//! ```text
//! App.svelte（同一份派生数据，文案由 t() 生成）
//!   ├─ tray_set_summary(text)   → 原生 tooltip 的单行摘要（所有平台 / 回退用）
//!   └─ tray_set_card(payload)   → 本模块缓存 + 清洗；变化时 emit `orb://tray_card`
//!                                    ├─ 卡片窗口挂载时 tray_card_state 读取当前载荷
//!                                    └─ 非空载荷且窗口未建（Windows）→ 主线程预创建隐藏窗口
//!                                       （WebView2 + 卡片页提前加载，后续 emit 直接更新）
//!
//! 托盘 Enter（仅 Windows）
//!   ├─ 有载荷且没有 3 秒临时提示 → 复用已预创建/懒创建的 `tray-card` 窗口，定位并显示
//!   ├─ 显示前隐藏原生 tooltip（tray::apply_tooltip 看到卡片可见就 set_tooltip(None)）
//!   └─ 隐藏后 tray::apply_tooltip 按当前真值恢复原生 tooltip
//! ```
//!
//! 悬停状态机（[`HoverState`]）是纯的、可单测的：托盘 Enter/Leave、卡片鼠标
//! Enter/Leave 只改这一份小状态，并用 generation 作废过期的延迟隐藏；真正碰窗口 /
//! 托盘调用的地方一律先放锁（与 `tray.rs` 的 `handles()` 同一个道理）。

use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(target_os = "windows")]
use std::sync::atomic::AtomicU64;
use std::sync::Mutex;
use std::time::Duration;
#[cfg(target_os = "windows")]
use std::time::Instant;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};
#[cfg(target_os = "windows")]
use tauri::Manager;
use tracing::warn;
#[cfg(target_os = "windows")]
use tracing::debug;

#[cfg(target_os = "windows")]
use crate::ws::events::ui::TRAY_CARD;
use crate::ws::events::ui::TRAY_CARD_OPEN;

/// 卡片窗口 label（`tauri.conf.json` 不预建它：Windows 收到非空载荷时预创建隐藏窗口，
/// 来不及预创建则在首次悬停时懒创建）。
pub const CARD_LABEL: &str = "tray-card";

// ── 载荷形状 ────────────────────────────────────────────────────────────

/// 条目最多显示 3 条（超出由 `more` / `moreText` 说明）。
pub const MAX_CARD_ITEMS: usize = 3;

/// 卡片载荷里的一条待办。字段与 `src/lib/traySummary.ts` 的 `TrayCardItem` 一一对应。
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct CardItem {
    /// `direct` | `group` | `invite` | `notice`（未知值清洗为 `notice`）。
    pub kind: String,
    /// 点击条目要打开的会话键（`dev:<id>` / `grp:<id>`）；非会话条目为空。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub convo_key: Option<String>,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sender: Option<String>,
    pub preview: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unread: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub badge: Option<String>,
}

/// 托盘卡片载荷：所有显示文案都由主窗口用 `t()` 生成，卡片窗口只负责渲染，
/// 不依赖自己的 i18n 语言状态。
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct CardPayload {
    /// 本地化标题（如 `3 条未读` / `2 个群邀请待处理` / `有新版本 0.4.1`）。
    pub title: String,
    /// 最多 3 条（清洗时截断）。
    pub items: Vec<CardItem>,
    /// 可选总数（头部右侧计数）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub count: Option<u32>,
    /// 超出 3 条的数量。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub more: Option<u32>,
    /// 本地化的「还有 N 条」文案（由主窗口 `t()` 生成）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub more_text: Option<String>,
    /// 本地化底部提示（如 `点击打开 OrbDrop`）。
    pub footer: String,
}

const CARD_TITLE_MAX_CHARS: usize = 60;
const CARD_NAME_MAX_CHARS: usize = 60;
const CARD_SENDER_MAX_CHARS: usize = 40;
const CARD_PREVIEW_MAX_CHARS: usize = 120;
const CARD_TIME_MAX_CHARS: usize = 16;
const CARD_BADGE_MAX_CHARS: usize = 16;
const CARD_FOOTER_MAX_CHARS: usize = 60;
const CARD_MORE_TEXT_MAX_CHARS: usize = 40;
const CARD_CONVO_KEY_MAX_CHARS: usize = 200;
const CARD_UNREAD_MAX: u32 = 9_999;
const CARD_MORE_MAX: u32 = 9_999;

/// 按 Unicode 标量截断，超长时补 `…`（不切坏多字节字符）。
fn truncate_chars(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max_chars {
        return text.to_string();
    }
    let mut out: String = chars[..max_chars].iter().collect();
    out.push('…');
    out
}

/// 折叠换行 / 连续空白并 trim，再按字符截断。空串或纯空白 → 空串。
fn clean_text(raw: &str, max_chars: usize) -> String {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_chars(&collapsed, max_chars)
}

fn clean_opt(raw: Option<String>, max_chars: usize) -> Option<String> {
    raw.map(|s| clean_text(&s, max_chars))
        .filter(|s| !s.is_empty())
}

/// 会话键不做空白折叠 / 不加省略号（它就是查找键）；只 trim 与限长。
fn clean_key(raw: &str, max_chars: usize) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.chars().count() <= max_chars {
        Some(trimmed.to_string())
    } else {
        Some(trimmed.chars().take(max_chars).collect())
    }
}

fn normalize_kind(raw: &str) -> String {
    match raw.trim() {
        "direct" => "direct",
        "group" => "group",
        "invite" => "invite",
        "notice" => "notice",
        _ => "notice",
    }
    .to_string()
}

/// 清洗一份载荷：标题为空 = 没有卡片（返回 `None`）；最多 3 条；所有字符串折叠/
/// 限长；未知 kind 归到 `notice`；非会话条目丢掉 `convoKey`；0 值归到 None。
pub fn sanitize_card_payload(raw: Option<CardPayload>) -> Option<CardPayload> {
    let raw = raw?;
    let title = clean_text(&raw.title, CARD_TITLE_MAX_CHARS);
    if title.is_empty() {
        return None;
    }

    let mut items = Vec::new();
    for item in raw.items {
        if items.len() >= MAX_CARD_ITEMS {
            break;
        }
        let name = clean_text(&item.name, CARD_NAME_MAX_CHARS);
        if name.is_empty() {
            continue;
        }
        let kind = normalize_kind(&item.kind);
        let convo_key = if kind == "direct" || kind == "group" {
            item.convo_key.and_then(|k| clean_key(&k, CARD_CONVO_KEY_MAX_CHARS))
        } else {
            None
        };
        items.push(CardItem {
            kind,
            convo_key,
            name,
            sender: clean_opt(item.sender, CARD_SENDER_MAX_CHARS),
            preview: clean_text(&item.preview, CARD_PREVIEW_MAX_CHARS),
            time: clean_opt(item.time, CARD_TIME_MAX_CHARS),
            unread: item.unread.map(|n| n.min(CARD_UNREAD_MAX)).filter(|n| *n > 0),
            badge: clean_opt(item.badge, CARD_BADGE_MAX_CHARS),
        });
    }

    let more = raw
        .more
        .filter(|n| *n > 0)
        .map(|n| n.min(CARD_MORE_MAX));
    let more_text = clean_opt(raw.more_text, CARD_MORE_TEXT_MAX_CHARS);
    let footer = clean_text(&raw.footer, CARD_FOOTER_MAX_CHARS);
    let count = raw.count.filter(|n| *n > 0);

    Some(CardPayload {
        title,
        items,
        count,
        more,
        more_text,
        footer,
    })
}

/// 写入载荷缓存；只有清洗后真的变化才返回 `Some(new)`（`Some(None)` = 清空）。
/// 锁只包住比较与赋值，绝不在持锁时做 emit / 窗口调用。
pub fn update_cached(
    slot: &Mutex<Option<CardPayload>>,
    raw: Option<CardPayload>,
) -> Option<Option<CardPayload>> {
    let next = sanitize_card_payload(raw);
    let mut current = slot.lock().ok()?;
    if *current == next {
        return None;
    }
    *current = next.clone();
    Some(next)
}

/// 当前载荷缓存。
static CARD: Mutex<Option<CardPayload>> = Mutex::new(None);

fn current_card() -> Option<CardPayload> {
    CARD.lock().ok().and_then(|slot| slot.clone())
}

fn card_has_more(payload: &CardPayload) -> bool {
    payload.more.unwrap_or(0) > 0
        || payload
            .more_text
            .as_deref()
            .is_some_and(|text| !text.trim().is_empty())
}

// ── 卡片几何（纯函数） ──────────────────────────────────────────────────

/// 物理像素矩形（虚拟屏坐标，可负）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PhysRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl PhysRect {
    pub fn right(&self) -> i32 {
        self.x.saturating_add(self.w)
    }

    pub fn bottom(&self) -> i32 {
        self.y.saturating_add(self.h)
    }

    /// 物理像素坐标 `(x, y)` 是否落在这个矩形内（右下边界不含，与 Win32 RECT 习惯一致）。
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
}

/// 卡片可视宽度（逻辑 px）。窗口比它多出两侧的阴影留白。
pub const CARD_WIDTH: i32 = 320;
/// 四周留给自绘阴影的透明内边距（逻辑 px）。
/// 必须能完整容纳 `.tc-card` 的 box-shadow（`0 4px 12px` + 1px 描边：向下 17px、
/// 左右 13px、向上 9px），否则柔和阴影会在窗口边缘被硬裁出一条边。
pub const CARD_SHADOW_PAD: i32 = 18;
/// 可视卡片与托盘图标之间的间距（逻辑 px）。
pub const CARD_GAP: i32 = 8;

// 下面四个高度与 `src/lib/components/TrayCard.svelte` 的 CSS 逐项对齐（逻辑 px）。
pub const CARD_HEADER_H: i32 = 44;
pub const CARD_ROW_H: i32 = 64;
pub const CARD_MORE_H: i32 = 26;
pub const CARD_FOOTER_H: i32 = 32;

/// 窗口逻辑尺寸：固定宽 320 + 两侧阴影留白；高按条目数 + 是否有「还有 N 条」计算。
pub fn card_logical_size(item_count: usize, has_more: bool) -> (i32, i32) {
    let rows = item_count.min(MAX_CARD_ITEMS) as i32;
    let height = CARD_HEADER_H
        + rows * CARD_ROW_H
        + if has_more { CARD_MORE_H } else { 0 }
        + CARD_FOOTER_H
        + CARD_SHADOW_PAD * 2;
    (CARD_WIDTH + CARD_SHADOW_PAD * 2, height)
}

fn effective_scale(scale: f64) -> f64 {
    if scale.is_finite() && scale > 0.0 {
        scale.clamp(0.5, 4.0)
    } else {
        1.0
    }
}

fn scale_px(logical: i32, scale: f64) -> i32 {
    ((logical as f64) * effective_scale(scale)).round() as i32
}

/// 逻辑尺寸 × DPI → 物理像素窗口尺寸。
pub fn card_physical_size(item_count: usize, has_more: bool, scale: f64) -> (i32, i32) {
    let (lw, lh) = card_logical_size(item_count, has_more);
    (scale_px(lw, scale).max(1), scale_px(lh, scale).max(1))
}

fn clamp_axis(value: i32, min: i32, max: i32) -> i32 {
    if max < min {
        min
    } else {
        value.clamp(min, max)
    }
}

/// 以托盘图标物理矩形为锚点算卡片**窗口**左上角（物理像素）。
///
/// - 任务栏在底部 → 优先放在图标上方；顶部 → 下方；右侧 → 左侧；左侧 → 右侧。
/// - 锚点在任务栏外（rcWork 不含任务栏）时按所在边判定；锚点在工作区内时先上后下再左右翻转。
/// - 卡片可视区域与图标留 `CARD_GAP`（逻辑 px × DPI）间距；窗口尺寸含阴影留白。
/// - 最终把整个窗口矩形钳制进 `work`（物理像素，多显示器可为负坐标），绝不超出工作区。
pub fn place_card(
    icon: PhysRect,
    work: PhysRect,
    window: (i32, i32),
    scale: f64,
) -> (i32, i32) {
    let (win_w, win_h) = (window.0.max(1), window.1.max(1));
    let pad = scale_px(CARD_SHADOW_PAD, scale);
    let gap = scale_px(CARD_GAP, scale);
    let visual_w = (win_w - 2 * pad).max(1);
    let visual_h = (win_h - 2 * pad).max(1);

    let cx = icon.x as f64 + icon.w as f64 / 2.0;
    let cy = icon.y as f64 + icon.h as f64 / 2.0;
    let work_right = work.right() as f64;
    let work_bottom = work.bottom() as f64;

    let on_right = cx >= work_right;
    let on_left = cx <= work.x as f64;
    let on_top = cy <= work.y as f64;
    let on_bottom = cy >= work_bottom;

    let centered_x = || (cx - visual_w as f64 / 2.0).round() as i32;
    let centered_y = || (cy - visual_h as f64 / 2.0).round() as i32;

    let mut vx;
    let mut vy;
    if on_right {
        // 任务栏在右侧：卡片放图标左侧，底边与图标底边对齐。
        vx = icon.x - gap - visual_w;
        vy = icon.bottom() - visual_h;
    } else if on_left {
        // 任务栏在左侧：镜像到图标右侧。
        vx = icon.right() + gap;
        vy = icon.bottom() - visual_h;
    } else if on_top {
        // 任务栏在顶部：放图标下方；放不下再翻到上方。
        vx = centered_x();
        vy = icon.bottom() + gap;
        if vy + visual_h > work.bottom() && icon.y - gap - visual_h >= work.y {
            vy = icon.y - gap - visual_h;
        }
    } else if on_bottom {
        // 任务栏在底部：放图标上方；放不下再翻到下方（通常由钳制兜底）。
        vx = centered_x();
        vy = icon.y - gap - visual_h;
        if vy < work.y && icon.bottom() + gap + visual_h <= work.bottom() {
            vy = icon.bottom() + gap;
        }
    } else {
        // 锚点在任务栏之外的工作区内（悬浮工具条 / 测试）：先上，再下，再左右。
        vx = centered_x();
        vy = icon.y - gap - visual_h;
        if vy < work.y {
            if icon.bottom() + gap + visual_h <= work.bottom() {
                vy = icon.bottom() + gap;
            } else if icon.x - gap - visual_w >= work.x {
                vx = icon.x - gap - visual_w;
                vy = centered_y();
            } else {
                vx = icon.right() + gap;
                vy = centered_y();
            }
        }
    }

    // 窗口左上角 = 可视卡片左上角 - 阴影留白；把整个窗口钳进工作区。
    let wx = clamp_axis(vx - pad, work.x, work.right() - win_w);
    let wy = clamp_axis(vy - pad, work.y, work.bottom() - win_h);
    (wx, wy)
}

/// 窗口左上角 + 尺寸 → 可视卡片矩形（去掉阴影留白；测试/说明用）。
pub fn visual_card_rect(
    window_pos: (i32, i32),
    window: (i32, i32),
    scale: f64,
) -> PhysRect {
    let pad = scale_px(CARD_SHADOW_PAD, scale);
    PhysRect {
        x: window_pos.0 + pad,
        y: window_pos.1 + pad,
        w: (window.0 - 2 * pad).max(1),
        h: (window.1 - 2 * pad).max(1),
    }
}

// ── 悬停状态机（纯函数，可单测） ───────────────────────────────────────

/// 延迟隐藏的宽限期：从托盘或卡片离开后等这么久，期间指针进入另一侧就不隐藏。
pub const CARD_HIDE_GRACE: Duration = Duration::from_millis(200);

/// 一次延迟隐藏的代号；状态每变一次 generation 就 +1，过期代号 `confirm_hide` 直接失配。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HideToken {
    generation: u64,
}

/// 托盘 / 卡片之间的悬停状态机。
///
/// - `visible`：后端认为卡片当前显示着（窗口真正隐藏/显示时的真值）。
/// - `on_card`：指针在卡片窗口内（卡片 JS 上报）。
/// - `generation`：防串台代号；任何新的 Enter/Leave/隐藏都会让它 +1。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HoverState {
    visible: bool,
    on_card: bool,
    generation: u64,
}

impl HoverState {
    pub const fn new() -> Self {
        Self {
            visible: false,
            on_card: false,
            generation: 0,
        }
    }

    pub fn visible(&self) -> bool {
        self.visible
    }

    pub fn on_card(&self) -> bool {
        self.on_card
    }

    /// 托盘 Enter：有载荷且没有 3 秒临时提示时才显示卡片。返回是否应该显示。
    /// 同时作废之前所有待执行的延迟隐藏（generation +1）。
    pub fn tray_enter(&mut self, has_payload: bool, temp_tip_active: bool) -> bool {
        self.generation = self.generation.wrapping_add(1);
        self.on_card = false;
        if !has_payload || temp_tip_active {
            self.visible = false;
            return false;
        }
        self.visible = true;
        true
    }

    /// 托盘 Leave：卡片可见且指针不在卡片里时返回一个延迟隐藏代号。
    pub fn tray_leave(&mut self) -> Option<HideToken> {
        if !self.visible || self.on_card {
            return None;
        }
        self.generation = self.generation.wrapping_add(1);
        Some(HideToken {
            generation: self.generation,
        })
    }

    /// 指针进入卡片：取消托盘 Leave 排下的隐藏。
    pub fn card_enter(&mut self) {
        if !self.visible {
            return;
        }
        self.on_card = true;
        self.generation = self.generation.wrapping_add(1);
    }

    /// 指针离开卡片：排一个延迟隐藏（宽限期后再确认）。
    pub fn card_leave(&mut self) -> Option<HideToken> {
        self.on_card = false;
        if !self.visible {
            return None;
        }
        self.generation = self.generation.wrapping_add(1);
        Some(HideToken {
            generation: self.generation,
        })
    }

    /// 宽限期到点：代号仍匹配、卡片可见且指针不在卡片里才真正隐藏。
    pub fn confirm_hide(&mut self, token: HideToken) -> bool {
        if token.generation != self.generation || !self.visible || self.on_card {
            return false;
        }
        self.visible = false;
        self.generation = self.generation.wrapping_add(1);
        true
    }

    /// 立即隐藏（载荷清空 / 主面板打开 / Esc / 点击条目）；返回之前是否可见。
    pub fn hide_now(&mut self) -> bool {
        let was_visible = self.visible;
        self.visible = false;
        self.on_card = false;
        self.generation = self.generation.wrapping_add(1);
        was_visible
    }
}

static HOVER: Mutex<HoverState> = Mutex::new(HoverState::new());

/// 上一次托盘 Enter 的锚点（物理图标矩形 + 工作区 + DPI）。卡片显示期间载荷变化
/// 需要重算尺寸/位置时用它，不需要再等下一次 Enter。
#[derive(Clone, Copy, Debug)]
struct CardAnchor {
    icon: PhysRect,
    work: PhysRect,
    scale: f64,
}

static ANCHOR: Mutex<Option<CardAnchor>> = Mutex::new(None);

/// 卡片页面是否已发出就绪信号（`tray_card_ready`）；窗口创建后的看门狗用它判定加载失败。
static CARD_READY: AtomicBool = AtomicBool::new(false);
/// 首次创建后页面超时没就绪：之后不再弹卡片，保持原生 tooltip 回退。
static CARD_UNAVAILABLE: AtomicBool = AtomicBool::new(false);
/// 预创建可能发生在应用刚启动 / 主窗口还在加载前端时，WebView2 + 卡片页在后台起得慢，
/// 10 秒超时既挡住加载失败，也不会把慢机器误判成不可用。
#[cfg(target_os = "windows")]
const CARD_READY_TIMEOUT: Duration = Duration::from_millis(10_000);
/// 预创建是否已排队 / 正在主线程执行（连续载荷变化只排一个任务）。
#[cfg(target_os = "windows")]
static PREWARM_PENDING: AtomicBool = AtomicBool::new(false);
/// 正在创建卡片窗口（WebView2 初始化期间若消息重入，防止建出第二个窗口）。
#[cfg(target_os = "windows")]
static CREATING_WINDOW: AtomicBool = AtomicBool::new(false);
/// 就绪看门狗是否已经起过一份（预创建与首次悬停创建两条路共用，不重复启动）。
#[cfg(target_os = "windows")]
static READY_WATCHDOG_STARTED: AtomicBool = AtomicBool::new(false);
/// 首次悬停的显示耗时只记一次 debug 日志，避免每次悬停刷屏。
#[cfg(target_os = "windows")]
static FIRST_SHOW_LOGGED: AtomicBool = AtomicBool::new(false);
/// 当前卡片窗口的物理矩形（指针看门狗用来判断指针是否还在卡片上）。
#[cfg(target_os = "windows")]
static CARD_RECT: Mutex<Option<PhysRect>> = Mutex::new(None);
/// 指针看门狗的代号：每次重新显示卡片 +1，旧线程看到代号变了就退场。
#[cfg(target_os = "windows")]
static POINTER_WATCH_GEN: AtomicU64 = AtomicU64::new(0);
/// 托盘被点击（左键/右键菜单）后的短暂抑制期：此时卡片刚被主动收起，指针却可能还在
/// 托盘图标上；若立刻因 WM_MOUSEMOVE（Move）再次弹卡，会盖住刚打开的面板/菜单。
#[cfg(target_os = "windows")]
static MOVE_REOPEN_AFTER: Mutex<Option<Instant>> = Mutex::new(None);

#[cfg(target_os = "windows")]
fn has_card() -> bool {
    CARD.lock().map(|slot| slot.is_some()).unwrap_or(false)
}

/// 预创建条件（纯函数，可单测）：有载荷、窗口还不存在、未被判不可用、没有正在排队。
#[cfg(any(target_os = "windows", test))]
fn should_prewarm(
    has_payload: bool,
    window_exists: bool,
    unavailable: bool,
    pending: bool,
) -> bool {
    has_payload && !window_exists && !unavailable && !pending
}

/// 后端认为卡片当前是否显示着（`tray.rs` 的 `apply_tooltip` 据此隐藏/恢复 tooltip）。
pub fn is_visible() -> bool {
    HOVER.lock().map(|state| state.visible()).unwrap_or(false)
}

// ── Tauri 命令 ──────────────────────────────────────────────────────────

/// 界面告诉后端：托盘悬停卡片的当前结构化载荷（`null` = 清空 → 立即隐藏卡片）。
///
/// 只在清洗后的载荷真的变化时更新缓存并 emit `orb://tray_card`（卡片窗口监听它）；
/// 卡片窗口挂载时也可用 `tray_card_state` 读当前载荷。
#[tauri::command]
pub fn tray_set_card(app: AppHandle, payload: Option<CardPayload>) -> Result<(), String> {
    let changed = update_cached(&CARD, payload);

    #[cfg(target_os = "windows")]
    {
        if let Some(next) = changed {
            let visible = is_visible();
            if next.is_none() {
                // 显示期间载荷被清空（如未读被读掉）→ 立即隐藏卡片并恢复原生 tooltip。
                hide_card(&app);
            } else if visible {
                if let Some(payload) = &next {
                    let anchor = ANCHOR.lock().ok().and_then(|slot| *slot);
                    if let Some(anchor) = anchor {
                        if let Err(e) = update_card_window(&app, payload, &anchor) {
                            warn!("托盘卡片更新尺寸/位置失败（回落原生 tooltip）: {e}");
                            hide_card(&app);
                        }
                    }
                }
            }
            if let Err(e) = app.emit(TRAY_CARD, &next) {
                warn!("托盘卡片事件发不出去: {e}");
            }
        }
        // 收到非空载荷且窗口还没建 → 排队到主线程预创建隐藏窗口（IPC 立即返回，不阻塞）。
        // 载荷已清空 / 卡片从未需要时不预创建。
        schedule_prewarm(&app);
    }
    #[cfg(not(target_os = "windows"))]
    let _ = changed;

    Ok(())
}

/// 卡片窗口挂载 / 显示时读取当前载荷（`null` = 当前没有卡片）。
#[tauri::command]
pub fn tray_card_state() -> Option<CardPayload> {
    current_card()
}

/// 卡片窗口上报鼠标进入/离开（`mouseenter` / `mouseleave`）。
#[tauri::command]
pub fn tray_card_hover(app: AppHandle, hovered: bool) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        if hovered {
            if let Some(mut state) = HOVER.lock().ok() {
                state.card_enter();
            }
        } else if let Some(token) = HOVER.lock().ok().and_then(|mut state| state.card_leave()) {
            schedule_hide(&app, token);
        }
    }
    #[cfg(not(target_os = "windows"))]
    let _ = (app, hovered);
    Ok(())
}

/// 立即隐藏卡片（卡片内按 Esc / 主面板打开时调用）。
#[tauri::command]
pub fn tray_card_hide(app: AppHandle) -> Result<(), String> {
    hide_card(&app);
    Ok(())
}

/// 卡片页面首次加载完成后上报（用于加载失败看门狗；无副作用）。
#[tauri::command]
pub fn tray_card_ready() -> Result<(), String> {
    CARD_READY.store(true, Ordering::SeqCst);
    Ok(())
}

/// 载荷：点击卡片条目 / 头部 / 底部后打开主面板。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct CardOpenEvent {
    convo_key: Option<String>,
}

/// 卡片被点击：隐藏卡片 → 叫回主窗口 → 通知界面打开对应会话（或走托盘左键同一套落点）。
#[tauri::command]
pub fn tray_card_open(app: AppHandle, convo_key: Option<String>) -> Result<(), String> {
    hide_card(&app);
    let key = convo_key
        .as_deref()
        .and_then(|k| clean_key(k, CARD_CONVO_KEY_MAX_CHARS));
    crate::tray::bring_orb_back(&app);
    if let Err(e) = app.emit(TRAY_CARD_OPEN, CardOpenEvent { convo_key: key }) {
        warn!("托盘卡片打开事件发不出去: {e}");
    }
    Ok(())
}

// ── 托盘事件 / 窗口生命周期 ────────────────────────────────────────────

/// 托盘左键/右键菜单交互后调用：给「Move 触发重新显示」加一小段抑制期，
/// 避免点击托盘后指针仍在图标上、鼠标微动就让卡片又重新盖到面板/菜单前面。
#[cfg(target_os = "windows")]
pub fn suppress_move_reopen() {
    if let Ok(mut slot) = MOVE_REOPEN_AFTER.lock() {
        *slot = Some(Instant::now() + Duration::from_millis(600));
    }
}

#[cfg(not(target_os = "windows"))]
pub fn suppress_move_reopen() {}

/// 托盘 Move（仅 Windows 调用）：tray-icon 的 `Enter` 只在内部 `entered` 从 false 变 true
/// 时发一次；若上一次离开图标时它的 `Leave` 检测定时器没来得及启动（光标快速掠过/从图标
/// 直接移到卡片），下一次悬停只会收到 `Move` 而不是 `Enter`，只认 Enter 的话就会落回原生
/// tooltip。这里把 `Move` 也当作悬停信号补一次显示。
#[cfg(target_os = "windows")]
pub fn on_tray_move(app: &AppHandle, icon: PhysRect) {
    if is_visible() {
        return;
    }
    if let Ok(slot) = MOVE_REOPEN_AFTER.lock() {
        if slot.is_some_and(|until| Instant::now() < until) {
            return;
        }
    }
    on_tray_enter(app, icon);
}

/// 托盘 Enter（仅 Windows 调用）：满足条件则显示卡片，否则保持原生 tooltip。
#[cfg(target_os = "windows")]
pub fn on_tray_enter(app: &AppHandle, icon: PhysRect) {
    let enter_started = Instant::now();
    if CARD_UNAVAILABLE.load(Ordering::SeqCst) {
        debug!("托盘卡片曾加载失败，保持原生 tooltip");
        return;
    }
    let payload = current_card();
    let tip_active = crate::tray::tray_tip_active();
    let (show, was_visible) = match HOVER.lock() {
        Ok(mut state) => {
            let was = state.visible();
            let show = state.tray_enter(payload.is_some(), tip_active);
            (show, was)
        }
        Err(_) => return,
    };
    let Some(payload) = payload.filter(|_| show) else {
        if was_visible {
            conceal(app);
        }
        return;
    };
    // 立刻清掉原生 tooltip：卡片窗口若还在预热/创建的几十到几百毫秒里，系统别先弹出一行 tip。
    crate::tray::apply_tooltip(app);
    let Some(anchor) = anchor_for(app, icon) else {
        warn!("托盘卡片：无法定位托盘图标所在显示器，回落原生 tooltip");
        hide_card(app);
        return;
    };
    if let Ok(mut slot) = ANCHOR.lock() {
        *slot = Some(anchor);
    }
    if let Err(e) = show_card_window(app, &payload, &anchor, enter_started) {
        warn!("托盘卡片显示失败（回落原生 tooltip）: {e}");
        hide_card(app);
    }
}

/// 托盘 Leave（仅 Windows 调用）：延迟约 200ms 隐藏（宽限期，给指针移进卡片留时间）。
#[cfg(target_os = "windows")]
pub fn on_tray_leave(app: &AppHandle) {
    let token = HOVER.lock().ok().and_then(|mut state| state.tray_leave());
    if let Some(token) = token {
        schedule_hide(app, token);
    }
}

/// 立即隐藏卡片并恢复原生 tooltip（载荷清空 / 托盘点击 / 主面板打开 / Esc / 临时提示）。
pub fn hide_card(app: &AppHandle) {
    #[cfg(target_os = "windows")]
    {
        let was_visible = HOVER.lock().ok().map(|mut state| state.hide_now()).unwrap_or(false);
        if was_visible {
            conceal(app);
        }
    }
    #[cfg(not(target_os = "windows"))]
    let _ = app;
}

#[cfg(target_os = "windows")]
fn schedule_hide(app: &AppHandle, token: HideToken) {
    let bg = app.clone();
    let spawned = std::thread::Builder::new()
        .name("tray-card-hide".into())
        .spawn(move || {
            std::thread::sleep(CARD_HIDE_GRACE);
            let hide = HOVER
                .lock()
                .map(|mut state| state.confirm_hide(token))
                .unwrap_or(false);
            if hide {
                conceal(&bg);
            }
        });
    if let Err(e) = spawned {
        warn!("托盘卡片延迟隐藏线程起不来（立即隐藏）: {e}");
        let hide = HOVER
            .lock()
            .map(|mut state| state.confirm_hide(token))
            .unwrap_or(false);
        if hide {
            conceal(app);
        }
    }
}

/// 真正把卡片窗口藏起来并恢复原生 tooltip（状态已经由调用方置为不可见）。
#[cfg(target_os = "windows")]
fn conceal(app: &AppHandle) {
    if let Some(win) = app.get_webview_window(CARD_LABEL) {
        if let Err(e) = win_hide(&win) {
            warn!("隐藏托盘卡片窗口失败: {e}");
        }
    }
    crate::tray::apply_tooltip(app);
}

/// 取托盘图标所在显示器的工作区与 DPI（物理像素）。
#[cfg(target_os = "windows")]
fn anchor_for(app: &AppHandle, icon: PhysRect) -> Option<CardAnchor> {
    let cx = icon.x as f64 + icon.w as f64 / 2.0;
    let cy = icon.y as f64 + icon.h as f64 / 2.0;
    let monitor = app
        .monitor_from_point(cx, cy)
        .ok()
        .flatten()
        .or_else(|| app.primary_monitor().ok().flatten())?;
    let area = monitor.work_area();
    let work = PhysRect {
        x: area.position.x,
        y: area.position.y,
        w: area.size.width as i32,
        h: area.size.height as i32,
    };
    if work.w <= 0 || work.h <= 0 {
        return None;
    }
    let raw_scale = monitor.scale_factor();
    let scale = if raw_scale.is_finite() && raw_scale > 0.0 {
        raw_scale
    } else {
        1.0
    };
    Some(CardAnchor { icon, work, scale })
}

#[cfg(target_os = "windows")]
fn card_window_size(payload: &CardPayload, scale: f64) -> (i32, i32) {
    card_physical_size(payload.items.len(), card_has_more(payload), scale)
}

/// 收到非空载荷时在独立线程预创建隐藏窗口：WebView2 与卡片页在第一次悬停前就加载好，
/// 隐藏窗口同样监听 `orb://tray_card`，并会在挂载时用 `tray_card_state` 补齐当前载荷。
///
/// **不能**用 `run_on_main_thread` 或同步命令直接调 `WebviewWindowBuilder::build()`：
/// Tauri 建窗口会向事件循环发消息并等回执，在主线程里等就是死锁（主循环卡死，悬浮球/面板
/// 和退出全部失灵）。必须从独立线程发起，由主事件循环完成创建。
#[cfg(target_os = "windows")]
fn schedule_prewarm(app: &AppHandle) {
    let window_exists = app.get_webview_window(CARD_LABEL).is_some();
    if !should_prewarm(
        has_card(),
        window_exists,
        CARD_UNAVAILABLE.load(Ordering::SeqCst),
        PREWARM_PENDING.load(Ordering::SeqCst),
    ) {
        return;
    }
    if PREWARM_PENDING
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }
    let bg = app.clone();
    let spawned = std::thread::Builder::new()
        .name("tray-card-prewarm".into())
        .spawn(move || {
            prewarm_card_window(&bg);
            PREWARM_PENDING.store(false, Ordering::SeqCst);
        });
    if let Err(e) = spawned {
        PREWARM_PENDING.store(false, Ordering::SeqCst);
        warn!("托盘卡片窗口预创建线程起不来（首次悬停再试）: {e}");
    }
}

/// 独立线程上的预创建：只建一次隐藏窗口（visible(false)、不抢焦点、不进任务栏/Alt-Tab），
/// 并起就绪看门狗；失败只 warn，不改变原生 tooltip 回退。
#[cfg(target_os = "windows")]
fn prewarm_card_window(app: &AppHandle) {
    if CARD_UNAVAILABLE.load(Ordering::SeqCst) || !has_card() {
        return;
    }
    if app.get_webview_window(CARD_LABEL).is_some() {
        return;
    }
    let started = Instant::now();
    match ensure_card_window(app) {
        Ok((_win, created)) => {
            if created {
                spawn_ready_watchdog(app.clone());
                debug!(
                    "托盘卡片窗口预创建完成（{:.1}ms，隐藏等待首次悬停）",
                    started.elapsed().as_secs_f64() * 1000.0
                );
            }
        }
        Err(e) => {
            warn!("托盘卡片窗口预创建失败（保持原生 tooltip 回退）: {e}");
        }
    }
}

/// 把已经存在的卡片窗口摆到锚点位置并显示（只做 SetWindowPos，可在任意线程调用）。
#[cfg(target_os = "windows")]
fn present_card_window(
    app: &AppHandle,
    win: &tauri::WebviewWindow,
    payload: &CardPayload,
    anchor: &CardAnchor,
    enter_started: Instant,
    created: bool,
) -> Result<(), String> {
    let (w, h) = card_window_size(payload, anchor.scale);
    let (x, y) = place_card(anchor.icon, anchor.work, (w, h), anchor.scale);
    let rect = PhysRect { x, y, w, h };
    // 先隐藏原生 tooltip（apply_tooltip 看到卡片可见 → set_tooltip(None)），再显示卡片。
    crate::tray::apply_tooltip(app);
    win_show_at(win, rect)?;
    set_card_rect(rect);
    start_pointer_watch(app);
    if !FIRST_SHOW_LOGGED.swap(true, Ordering::SeqCst) {
        debug!(
            "托盘卡片首次悬停显示完成（on_tray_enter→win_show_at {:.2}ms，新建窗口={}，页面已就绪={}）",
            enter_started.elapsed().as_secs_f64() * 1000.0,
            created,
            CARD_READY.load(Ordering::SeqCst),
        );
    }
    Ok(())
}

/// 托盘 Enter 触发显示（调用方通常在 tao 主事件循环线程）。
///
/// **窗口已存在时**（正常情况：收到载荷后已预创建）只做定位 + 显示，立刻返回；
/// **窗口还没建好时**（预创建尚在排队/首次悬停竞态）不能在当前线程调
/// `WebviewWindowBuilder::build()`（会向主事件循环发消息并等回执 → 死锁），丢给独立线程
/// 去等预创建完成或自行创建，再检查是否仍在悬停并显示。
#[cfg(target_os = "windows")]
fn show_card_window(
    app: &AppHandle,
    payload: &CardPayload,
    anchor: &CardAnchor,
    enter_started: Instant,
) -> Result<(), String> {
    if let Some(win) = app.get_webview_window(CARD_LABEL) {
        return present_card_window(app, &win, payload, anchor, enter_started, false);
    }
    let bg = app.clone();
    let payload = payload.clone();
    let anchor = *anchor;
    let spawned = std::thread::Builder::new()
        .name("tray-card-show".into())
        .spawn(move || {
            let win = match wait_existing_card_window(&bg, Duration::from_secs(3)) {
                Some(win) => (win, false),
                None => match ensure_card_window(&bg) {
                    Ok(pair) => {
                        if pair.1 {
                            spawn_ready_watchdog(bg.clone());
                        }
                        pair
                    }
                    Err(e) => {
                        warn!("托盘卡片显示失败（回落原生 tooltip）: {e}");
                        hide_card(&bg);
                        return;
                    }
                },
            };
            // 等窗口期间指针可能已经离开：不再显示；载荷被清空则收起并恢复原生 tooltip。
            if !is_visible() {
                return;
            }
            if !has_card() {
                hide_card(&bg);
                return;
            }
            let payload = current_card().unwrap_or(payload);
            if let Err(e) = present_card_window(&bg, &win.0, &payload, &anchor, enter_started, win.1) {
                warn!("托盘卡片显示失败（回落原生 tooltip）: {e}");
                hide_card(&bg);
            }
        });
    if let Err(e) = spawned {
        warn!("托盘卡片显示线程起不来（回落原生 tooltip）: {e}");
        hide_card(app);
    }
    Ok(())
}

/// 等工作线程或预创建线程建好卡片窗口（轮询 `get_webview_window`，不阻塞主线程）。
#[cfg(target_os = "windows")]
fn wait_existing_card_window(app: &AppHandle, timeout: Duration) -> Option<tauri::WebviewWindow> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(win) = app.get_webview_window(CARD_LABEL) {
            return Some(win);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

#[cfg(target_os = "windows")]
fn update_card_window(
    app: &AppHandle,
    payload: &CardPayload,
    anchor: &CardAnchor,
) -> Result<(), String> {
    let (w, h) = card_window_size(payload, anchor.scale);
    let (x, y) = place_card(anchor.icon, anchor.work, (w, h), anchor.scale);
    let win = app
        .get_webview_window(CARD_LABEL)
        .ok_or_else(|| "卡片窗口不存在".to_string())?;
    let rect = PhysRect { x, y, w, h };
    win_move_resize(&win, rect)?;
    set_card_rect(rect);
    Ok(())
}

/// 记下卡片窗口当前物理矩形（指针看门狗据此判断指针是否仍在卡片上）。
#[cfg(target_os = "windows")]
fn set_card_rect(rect: PhysRect) {
    if let Ok(mut slot) = CARD_RECT.lock() {
        *slot = Some(rect);
    }
}

/// 卡片显示期间的指针看门狗：每 50ms 看一次光标是否还在托盘图标或卡片窗口上，
/// 连续 260ms 都不在就收起。
///
/// 为什么不能只靠 tray-icon 的 `Leave`：它的 Windows 实现只在进入图标后**又收到一次
/// 位置变化的 WM_MOUSEMOVE** 时才启动 15ms 检测定时器；光标快速掠过或从图标直接移到
/// 卡片时可能没有第二次移动，`Leave` 就永远不会来，卡片会挂在那里不走。
#[cfg(target_os = "windows")]
fn start_pointer_watch(app: &AppHandle) {
    let generation = POINTER_WATCH_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    let bg = app.clone();
    let spawned = std::thread::Builder::new()
        .name("tray-card-pointer".into())
        .spawn(move || {
            let mut outside_since: Option<Instant> = None;
            loop {
                std::thread::sleep(Duration::from_millis(50));
                if POINTER_WATCH_GEN.load(Ordering::SeqCst) != generation || !is_visible() {
                    break;
                }
                let Some((cx, cy)) = cursor_pos() else {
                    continue;
                };
                let on_icon = ANCHOR
                    .lock()
                    .ok()
                    .and_then(|slot| *slot)
                    .is_some_and(|anchor| anchor.icon.contains(cx, cy));
                let on_card = CARD_RECT
                    .lock()
                    .ok()
                    .and_then(|slot| *slot)
                    .is_some_and(|rect| rect.contains(cx, cy));
                if on_icon || on_card {
                    outside_since = None;
                    continue;
                }
                let since = *outside_since.get_or_insert_with(Instant::now);
                if since.elapsed() >= Duration::from_millis(260) {
                    if POINTER_WATCH_GEN.load(Ordering::SeqCst) == generation && is_visible() {
                        hide_card(&bg);
                    }
                    break;
                }
            }
        });
    if let Err(e) = spawned {
        warn!("托盘卡片指针监视线程起不来（继续依赖托盘 Leave 事件隐藏）: {e}");
    }
}

/// 当前鼠标指针的屏幕物理坐标。
#[cfg(target_os = "windows")]
fn cursor_pos() -> Option<(i32, i32)> {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

    let mut point = POINT::default();
    unsafe {
        if GetCursorPos(&mut point).is_err() {
            return None;
        }
    }
    Some((point.x, point.y))
}

/// 首次创建后等卡片页面发 `tray_card_ready`；超时说明页面没加载起来 → 记 warn 并永久
/// 回退原生 tooltip（销毁窗口，之后 Enter 不再弹卡片）。
#[cfg(target_os = "windows")]
fn spawn_ready_watchdog(app: AppHandle) {
    if READY_WATCHDOG_STARTED
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("tray-card-ready".into())
        .spawn(move || {
            std::thread::sleep(CARD_READY_TIMEOUT);
            if CARD_READY.load(Ordering::SeqCst) {
                return;
            }
            CARD_UNAVAILABLE.store(true, Ordering::SeqCst);
            warn!("托盘卡片页面未在超时内就绪（加载失败？）→ 之后保持原生 tooltip");
            hide_card(&app);
            if let Some(win) = app.get_webview_window(CARD_LABEL) {
                let _ = win.destroy();
            }
        });
    if let Err(e) = spawned {
        READY_WATCHDOG_STARTED.store(false, Ordering::SeqCst);
        warn!("托盘卡片就绪看门狗线程起不来（跳过加载失败检查）: {e}");
    }
}

#[cfg(target_os = "windows")]
struct CreatingGuard;

#[cfg(target_os = "windows")]
impl Drop for CreatingGuard {
    fn drop(&mut self) {
        CREATING_WINDOW.store(false, Ordering::SeqCst);
    }
}

/// 确保卡片窗口存在；返回 `(窗口, 是否本次新建)`。已预创建时直接复用，不重新加载页面。
#[cfg(target_os = "windows")]
fn ensure_card_window(app: &AppHandle) -> Result<(tauri::WebviewWindow, bool), String> {
    if let Some(win) = app.get_webview_window(CARD_LABEL) {
        return Ok((win, false));
    }
    // 窗口只在主线程创建；这道闸门防的是 WebView2 初始化期间消息重入导致再建第二个窗口。
    if CREATING_WINDOW
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err("卡片窗口正在创建中".to_string());
    }
    let _guard = CreatingGuard;
    // 抢到闸门后再确认一次：另一个调用方可能刚建好。
    if let Some(win) = app.get_webview_window(CARD_LABEL) {
        return Ok((win, false));
    }
    CARD_READY.store(false, Ordering::SeqCst);
    let (w, h) = card_logical_size(1, false);
    let win = tauri::WebviewWindowBuilder::new(
        app,
        CARD_LABEL,
        tauri::WebviewUrl::App("tray-card.html".into()),
    )
    .title("OrbDrop")
    .decorations(false)
    .transparent(true)
    .shadow(false)
    .always_on_top(true)
    .skip_taskbar(true)
    .resizable(false)
    .focused(false)
    .visible(false)
    .inner_size(w as f64, h as f64)
    .build()
    .map_err(|e| format!("创建托盘卡片窗口失败: {e}"))?;
    if let Err(e) = crate::orb_window::strip_os_frame(&win) {
        warn!("托盘卡片窗口抹系统边框失败: {e}");
    }
    if let Err(e) = apply_no_activate_style(&win) {
        warn!("托盘卡片窗口设置 WS_EX_NOACTIVATE/TOOLWINDOW 失败: {e}");
    }
    Ok((win, true))
}

#[cfg(target_os = "windows")]
fn apply_no_activate_style(window: &tauri::WebviewWindow) -> Result<(), String> {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, SetWindowLongPtrW, SetWindowPos, GWL_EXSTYLE, SWP_FRAMECHANGED,
        SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    };

    let hwnd = window
        .hwnd()
        .map_err(|e| format!("取卡片窗口句柄失败: {e}"))?;
    unsafe {
        let current = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let next = current | WS_EX_NOACTIVATE.0 as isize | WS_EX_TOOLWINDOW.0 as isize;
        if next != current {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next);
            // WS_EX_TOOLWINDOW 需要 FRAMECHANGED 才会从 Alt-Tab / 任务栏视图里去掉。
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn win_show_at(window: &tauri::WebviewWindow, rect: PhysRect) -> Result<(), String> {
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    };

    let hwnd = window
        .hwnd()
        .map_err(|e| format!("取卡片窗口句柄失败: {e}"))?;
    unsafe {
        SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            rect.x,
            rect.y,
            rect.w,
            rect.h,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        )
    }
    .map_err(|e| format!("显示托盘卡片窗口失败: {e}"))
}

#[cfg(target_os = "windows")]
fn win_move_resize(window: &tauri::WebviewWindow, rect: PhysRect) -> Result<(), String> {
    use windows::Win32::UI::WindowsAndMessaging::{SetWindowPos, SWP_NOACTIVATE, SWP_NOZORDER};

    let hwnd = window
        .hwnd()
        .map_err(|e| format!("取卡片窗口句柄失败: {e}"))?;
    unsafe {
        SetWindowPos(
            hwnd,
            None,
            rect.x,
            rect.y,
            rect.w,
            rect.h,
            SWP_NOACTIVATE | SWP_NOZORDER,
        )
    }
    .map_err(|e| format!("调整托盘卡片窗口失败: {e}"))
}

#[cfg(target_os = "windows")]
fn win_hide(window: &tauri::WebviewWindow) -> Result<(), String> {
    use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE};

    let hwnd = window
        .hwnd()
        .map_err(|e| format!("取卡片窗口句柄失败: {e}"))?;
    unsafe {
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
    Ok(())
}

/// 方便测试里直接拿到 `MutexGuard` 的辅助（避免在测试中重复写 `.lock()` 样板）。
#[cfg(test)]
fn lock_or_panic<T>(slot: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload(title: &str, items: Vec<CardItem>) -> CardPayload {
        CardPayload {
            title: title.to_string(),
            items,
            count: None,
            more: None,
            more_text: None,
            footer: "点击打开 OrbDrop".to_string(),
        }
    }

    fn item(name: &str, kind: &str) -> CardItem {
        CardItem {
            kind: kind.to_string(),
            convo_key: Some("dev:peer-a".to_string()),
            name: name.to_string(),
            sender: None,
            preview: "hi".to_string(),
            time: None,
            unread: Some(1),
            badge: None,
        }
    }

    // ── 载荷清洗 / 缓存 ──────────────────────────────────────────────

    #[test]
    fn sanitize_caps_items_truncates_strings_and_normalizes_kind() {
        let mut raw = payload(
            "  3 \n 条未读  ",
            vec![
                item("Alice", "direct"),
                item("Bob", "group"),
                item("Charlie", "weird-kind"),
                item("Dave", "direct"),
            ],
        );
        raw.items[0].convo_key = Some("  dev:alice  ".to_string());
        raw.items[2].convo_key = Some("dev:should-drop".to_string());
        raw.items[0].name = "名".repeat(CARD_NAME_MAX_CHARS + 5);
        raw.items[0].preview = "正\n文  ".to_string() + &"长".repeat(CARD_PREVIEW_MAX_CHARS + 5);
        raw.items[1].sender = Some(" 张\n三 ".to_string());
        raw.items[1].badge = Some("群聊".to_string());
        raw.items[0].unread = Some(0);
        raw.more = Some(0);
        raw.more_text = Some(" 还有\n 2 条 ".to_string());
        raw.count = Some(0);

        let cleaned = sanitize_card_payload(Some(raw)).expect("title non-empty");
        assert_eq!(cleaned.title, "3 条未读");
        assert_eq!(cleaned.items.len(), MAX_CARD_ITEMS, "最多 3 条");
        assert_eq!(cleaned.items[0].convo_key.as_deref(), Some("dev:alice"));
        assert_eq!(
            cleaned.items[0].name.chars().count(),
            CARD_NAME_MAX_CHARS + 1,
            "超长名字截断并加 …"
        );
        assert_eq!(cleaned.items[0].preview.chars().count(), CARD_PREVIEW_MAX_CHARS + 1);
        assert!(cleaned.items[0].preview.ends_with('…'));
        assert_eq!(cleaned.items[0].unread, None, "0 未读归 None");
        assert_eq!(cleaned.items[1].sender.as_deref(), Some("张 三"));
        assert_eq!(cleaned.items[1].badge.as_deref(), Some("群聊"));
        assert_eq!(cleaned.items[2].kind, "notice", "未知 kind 归 notice");
        assert_eq!(cleaned.items[2].convo_key, None, "非会话条目丢弃 convoKey");
        assert_eq!(cleaned.more, None, "0 more 归 None");
        assert_eq!(cleaned.more_text.as_deref(), Some("还有 2 条"));
        assert_eq!(cleaned.count, None);
    }

    #[test]
    fn empty_title_clears_payload_and_drops_blank_items() {
        let raw = payload("   \n\t ", vec![item("Alice", "direct")]);
        assert_eq!(sanitize_card_payload(Some(raw)), None, "空标题 = 没有卡片");
        assert_eq!(sanitize_card_payload(None), None);

        let mut with_blank = payload("2 项待处理", vec![item("  ", "direct"), item("Bob", "direct")]);
        with_blank.items[0].preview = "x".to_string();
        let cleaned = sanitize_card_payload(Some(with_blank)).unwrap();
        assert_eq!(cleaned.items.len(), 1);
        assert_eq!(cleaned.items[0].name, "Bob");
    }

    #[test]
    fn cached_payload_dedupes_and_clears() {
        let slot = Mutex::new(None);
        let first = payload("3 条未读", vec![item("Alice", "direct")]);
        let changed = update_cached(&slot, Some(first.clone()));
        assert!(matches!(changed, Some(Some(_))));
        assert_eq!(
            update_cached(&slot, Some(first.clone())),
            None,
            "相同载荷不重复通知"
        );
        // 空白差异清洗成同一份 → 仍然不通知。
        let mut spaced = first.clone();
        spaced.title = "  3 \n条未读 ".to_string();
        assert_eq!(update_cached(&slot, Some(spaced)), None);

        let second = payload("1 条未读", vec![item("Bob", "direct")]);
        assert!(matches!(update_cached(&slot, Some(second)), Some(Some(_))));
        assert_eq!(
            update_cached(&slot, None),
            Some(None),
            "清空要通知一次"
        );
        assert_eq!(lock_or_panic(&slot).as_ref(), None);
        assert_eq!(update_cached(&slot, None), None, "已经为空再清不通知");
    }

    // ── 预创建 / 懒创建 ──────────────────────────────────────────────

    #[test]
    fn prewarm_only_when_payload_present_and_window_absent() {
        assert!(should_prewarm(true, false, false, false), "有载荷且窗口未建才预创建");
        assert!(!should_prewarm(false, false, false, false), "无载荷不预创建");
        assert!(!should_prewarm(true, true, false, false), "窗口已存在不重复创建");
        assert!(!should_prewarm(true, false, true, false), "加载失败后不再预创建");
        assert!(!should_prewarm(true, false, false, true), "已排队时不重复排队");
    }

    // ── 悬停状态机 / 宽限期 ──────────────────────────────────────────

    #[test]
    fn tray_enter_shows_only_with_payload_and_without_temp_tip() {
        let mut state = HoverState::new();
        assert!(!state.tray_enter(false, false), "空载荷不弹");
        assert!(!state.visible());

        assert!(!state.tray_enter(true, true), "临时提示期间不弹");
        assert!(!state.visible());
        assert!(!state.tray_enter(false, true));

        assert!(state.tray_enter(true, false), "有载荷且无临时提示 → 弹");
        assert!(state.visible());
    }

    #[test]
    fn tray_leave_hides_after_grace_and_hovering_card_cancels_it() {
        let mut state = HoverState::new();
        assert!(state.tray_enter(true, false));

        let leave = state.tray_leave().expect("托盘离开排一个延迟隐藏");
        // 宽限期内指针进入卡片：作废托盘 Leave 的代号，不隐藏。
        state.card_enter();
        assert!(!state.confirm_hide(leave), "进入卡片后旧定时器不能隐藏");
        assert!(state.visible());
        assert_eq!(state.tray_leave(), None, "指针在卡片上时托盘 Leave 不排隐藏");

        // 离开卡片 → 新代号；旧代号仍失配。
        let card_leave = state.card_leave().expect("离开卡片排延迟隐藏");
        assert!(!state.confirm_hide(leave), "旧代号永远失配");
        assert!(state.confirm_hide(card_leave), "宽限期到点才隐藏");
        assert!(!state.visible());
        assert!(!state.confirm_hide(card_leave), "同一代号只隐藏一次");
    }

    #[test]
    fn tray_reenter_and_payload_clear_cancel_pending_hide() {
        let mut state = HoverState::new();
        assert!(state.tray_enter(true, false));
        let leave = state.tray_leave().unwrap();
        assert!(state.tray_enter(true, false), "再次进入托盘重新显示");
        assert!(!state.confirm_hide(leave), "旧的延迟隐藏作废");
        assert!(state.visible());

        let leave2 = state.tray_leave().unwrap();
        assert!(state.hide_now(), "载荷清空立即隐藏");
        assert!(!state.visible());
        assert!(!state.confirm_hide(leave2), "已隐藏后延迟定时器无效");
    }

    #[test]
    fn card_leave_when_hidden_or_not_visible_is_ignored() {
        let mut state = HoverState::new();
        state.card_enter();
        assert!(!state.on_card(), "卡片不可见时忽略鼠标进入");
        assert_eq!(state.card_leave(), None);
        assert_eq!(state.tray_leave(), None);
    }

    // ── 定位 / 尺寸 / DPI ───────────────────────────────────────────

    fn assert_inside(work: PhysRect, pos: (i32, i32), size: (i32, i32)) {
        assert!(pos.0 >= work.x, "left {} < work {}", pos.0, work.x);
        assert!(pos.1 >= work.y, "top {} < work {}", pos.1, work.y);
        assert!(
            pos.0 + size.0 <= work.right(),
            "right {} > work right {}",
            pos.0 + size.0,
            work.right()
        );
        assert!(
            pos.1 + size.1 <= work.bottom(),
            "bottom {} > work bottom {}",
            pos.1 + size.1,
            work.bottom()
        );
    }

    #[test]
    fn card_size_follows_items_and_more_and_caps_at_three() {
        let (w0, h0) = card_logical_size(0, false);
        let (_, h1) = card_logical_size(1, false);
        let (_, h2) = card_logical_size(2, true);
        let (_, h9) = card_logical_size(9, false);
        assert_eq!(w0, CARD_WIDTH + CARD_SHADOW_PAD * 2);
        assert_eq!(h1 - h0, CARD_ROW_H);
        assert_eq!(h2 - h1, CARD_ROW_H + CARD_MORE_H);
        assert_eq!(h9, card_logical_size(3, false).1, "超过 3 条按 3 条算高度");

        let (w1, h1_phys) = (CARD_WIDTH + CARD_SHADOW_PAD * 2, 44 + 64 + 32 + CARD_SHADOW_PAD * 2);
        assert_eq!(card_physical_size(1, false, 1.0), (w1, h1_phys));
        let (w15, h15) = card_physical_size(1, false, 1.5);
        assert_eq!(w15, (w1 as f64 * 1.5).round() as i32);
        assert_eq!(h15, (h1_phys as f64 * 1.5).round() as i32);
        assert_eq!(card_physical_size(1, true, 0.0), card_physical_size(1, true, 1.0));
    }

    #[test]
    fn bottom_taskbar_places_above_icon_and_clamps_into_work() {
        let work = PhysRect { x: 0, y: 0, w: 1920, h: 1040 };
        let size = card_physical_size(1, false, 1.0);
        // 底部任务栏里的托盘图标（稍偏右，避免贴边钳制）
        let icon = PhysRect { x: 1000, y: 1046, w: 24, h: 24 };
        let pos = place_card(icon, work, size, 1.0);
        assert_inside(work, pos, size);
        // 放在图标上方：窗口底边 ≤ 图标顶边；未触边时可视卡片与图标间距正好 8px（或钳制后的最小间距）。
        assert!(pos.1 + size.1 <= icon.y, "卡片应在图标上方");
        let visual = visual_card_rect(pos, size, 1.0);
        let gap = icon.y - visual.bottom();
        assert!(gap >= CARD_GAP, "至少留 8px 间距，实际 {gap}");

        // 靠右边缘：水平方向必须被钳制进工作区，不溢出。
        let edge_icon = PhysRect { x: 1890, y: 1046, w: 24, h: 24 };
        let edge_pos = place_card(edge_icon, work, size, 1.0);
        assert_inside(work, edge_pos, size);
        assert!(edge_pos.0 + size.0 <= work.right());
    }

    #[test]
    fn top_taskbar_places_below_icon() {
        let work = PhysRect { x: 0, y: 40, w: 1920, h: 1040 };
        let size = card_physical_size(1, false, 1.0);
        let icon = PhysRect { x: 1600, y: 8, w: 24, h: 24 };
        let pos = place_card(icon, work, size, 1.0);
        assert_inside(work, pos, size);
        assert!(pos.1 >= icon.bottom(), "顶部任务栏 → 卡片在图标下方");
        let visual = visual_card_rect(pos, size, 1.0);
        assert!(visual.y - icon.bottom() >= CARD_GAP - CARD_SHADOW_PAD);
    }

    #[test]
    fn right_taskbar_places_left_and_left_taskbar_places_right() {
        let work = PhysRect { x: 0, y: 0, w: 1880, h: 1040 };
        let size = card_physical_size(2, false, 1.0);
        let right_icon = PhysRect { x: 1900, y: 980, w: 24, h: 24 };
        let right_pos = place_card(right_icon, work, size, 1.0);
        assert_inside(work, right_pos, size);
        assert!(right_pos.0 + size.0 <= right_icon.x, "右侧任务栏 → 卡片在图标左侧");

        let left_work = PhysRect { x: 40, y: 0, w: 1880, h: 1040 };
        let left_icon = PhysRect { x: 8, y: 980, w: 24, h: 24 };
        let left_pos = place_card(left_icon, left_work, size, 1.0);
        assert_inside(left_work, left_pos, size);
        assert!(left_pos.0 >= left_icon.right(), "左侧任务栏 → 卡片在图标右侧");
    }

    #[test]
    fn multi_monitor_negative_origin_is_respected() {
        // 左侧副屏：x ∈ [-1920, 0)，任务栏在底部。
        let work = PhysRect { x: -1920, y: 0, w: 1920, h: 1040 };
        let size = card_physical_size(3, true, 1.0);
        let icon = PhysRect { x: -1950, y: 1046, w: 24, h: 24 };
        let pos = place_card(icon, work, size, 1.0);
        assert_inside(work, pos, size);
        assert!(pos.0 < 0, "保持在副屏负坐标区域");

        // 左上角附近：水平也要钳进副屏，不跑到主屏去。
        let corner_icon = PhysRect { x: -1910, y: 1046, w: 24, h: 24 };
        let corner_pos = place_card(corner_icon, work, size, 1.0);
        assert_inside(work, corner_pos, size);
    }

    #[test]
    fn dpi_scaling_scales_gap_and_clamps_physical_pixels() {
        let work = PhysRect { x: 0, y: 0, w: 2880, h: 1560 }; // 1920x1040 @ 150%
        let size = card_physical_size(1, false, 1.5);
        let icon = PhysRect { x: 2400, y: 1570, w: 36, h: 36 };
        let pos = place_card(icon, work, size, 1.5);
        assert_inside(work, pos, size);

        // 左侧副屏 @125%，图标在右侧（任务栏右侧）
        let work_125 = PhysRect { x: -1920, y: 0, w: 1920, h: 1080 };
        let size_125 = card_physical_size(1, false, 1.25);
        let icon_125 = PhysRect { x: -40, y: 900, w: 30, h: 30 };
        let pos_125 = place_card(icon_125, work_125, size_125, 1.25);
        assert_inside(work_125, pos_125, size_125);
    }

    #[test]
    fn phys_rect_contains_excludes_right_and_bottom_edges() {
        let r = PhysRect { x: 10, y: 20, w: 100, h: 50 };
        assert!(r.contains(10, 20));
        assert!(r.contains(109, 69));
        assert!(!r.contains(9, 20));
        assert!(!r.contains(10, 19));
        assert!(!r.contains(110, 20), "右边界不含");
        assert!(!r.contains(10, 70), "下边界不含");
    }

    #[test]
    fn oversized_card_does_not_panic_and_stays_anchored_in_work() {
        let work = PhysRect { x: 10, y: 20, w: 200, h: 100 };
        let size = (332, 300);
        let icon = PhysRect { x: 0, y: 200, w: 16, h: 16 };
        let pos = place_card(icon, work, size, 1.0);
        assert_eq!(pos, (work.x, work.y), "放不下时贴工作区左上角，不越界也不 panic");
    }
}
