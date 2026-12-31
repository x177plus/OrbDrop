//! 后端自己的少量界面文案（托盘菜单、安卓通知栏）。
//!
//! 界面正文（面板、移动端、提示条）全部在前端，由 `src/lib/i18n.svelte.ts` 管；这里只兜住
//! **前端管不到的两处**：
//!
//! - 桌面端托盘菜单与 tooltip（原生菜单，由 Rust 建）；
//! - 安卓通知栏（消息落账那一刻由 `notify::message` 直接出，界面可能已经被系统回收）。
//!
//! 语言偏好落在 `Config::language`：`"auto"` = 跟随系统，`"en"` / `"zh-CN"` / `"zh-TW"` 等
//! 具体语言 id = 显式选择。`auto` 用 `sys-locale` 读系统语言；读不到或不支持时**一律英语**
//! —— 与前端同一条规则。前端切换语言时会调 `set_language`，这里换掉全局值并让托盘就地改字
//! （不重建图标）。
//!
//! ## 数据驱动（新增语言不改本文件）
//!
//! 每种语言的托盘/通知文案放在 `src-tauri/locales-native/<id>.json`（扁平字符串表，额外带
//! `group_notification_body` 模板表达冒号/语序规则）。`build.rs` 自动扫描目录并生成
//! `NATIVE_LOCALES` 静态映射；新增语言只需新增该 JSON 文件。语言标签解析与规范化也按这份
//! 数据自动匹配（完整 id / `id-` 前缀优先，再按主语言回退），中文与英语保留显式别名规则。

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::LazyLock;

include!(concat!(env!("OUT_DIR"), "/native_locales.rs"));

/// 实际生效的语言（与前端支持列表一致；`id` 即 `locales-native/<id>.json` 的文件名）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lang {
    id: &'static str,
}

#[allow(non_upper_case_globals)]
impl Lang {
    /// 英语（默认 / 回退语言）。
    pub const En: Lang = Lang { id: "en" };
    /// 简体中文（源语言）。
    pub const ZhCn: Lang = Lang { id: "zh-CN" };
    /// 繁體中文（臺灣）。
    pub const ZhTw: Lang = Lang { id: "zh-TW" };

    pub fn id(self) -> &'static str {
        self.id
    }
}

struct NativeTable {
    id: &'static str,
    entries: HashMap<String, String>,
}

/// 编译进二进制的原生语言数据（首次使用时解析一次，之后常驻）。
static TABLES: LazyLock<Vec<NativeTable>> = LazyLock::new(|| {
    NATIVE_LOCALES
        .iter()
        .filter_map(|&(id, source)| parse_native_table(id, source))
        .collect()
});

fn tables() -> &'static [NativeTable] {
    TABLES.as_slice()
}

fn table(id: &str) -> Option<&'static NativeTable> {
    tables().iter().find(|t| t.id.eq_ignore_ascii_case(id))
}

fn lang_by_id(id: &str) -> Option<Lang> {
    table(id).map(|t| Lang { id: t.id })
}

/// 当前生效语言。启动时 `init`，设置页保存/切换时 `set_preference`。
/// 存的是 `tables()` 下标；`usize::MAX` = 尚未 init（英语）。
static CURRENT: AtomicUsize = AtomicUsize::new(usize::MAX);

/// BCP 47 标签 → 支持的语言。
///
/// 中文：`zh-Hant*` / `zh-TW*` / `zh-HK*` / `zh-MO*` 归繁體中文（`zh-TW`）；
/// `zh` / `zh-Hans*` / `zh-CN` / `zh-SG` 等归简体中文（`zh-CN`）；`en*` 归英语。
/// 其他语言按 `locales-native/<id>.json` 自动匹配：先完整 id / `id-` 前缀，再按主语言。
pub fn locale_from_tag(tag: &str) -> Option<Lang> {
    let raw = tag.trim().replace('_', "-").to_ascii_lowercase();
    if raw.is_empty() {
        return None;
    }
    let is = |prefix: &str| raw == prefix || raw.starts_with(&format!("{prefix}-"));
    if is("zh-hant") || is("zh-tw") || is("zh-hk") || is("zh-mo") {
        return lang_by_id("zh-TW");
    }
    if is("zh") {
        return lang_by_id("zh-CN");
    }
    if is("en") {
        return lang_by_id("en");
    }
    if let Some(lang) = tables().iter().find_map(|t| {
        let id = t.id.to_ascii_lowercase();
        (raw == id || raw.starts_with(&format!("{id}-"))).then_some(Lang { id: t.id })
    }) {
        return Some(lang);
    }
    let primary = raw.split('-').next().unwrap_or("");
    tables()
        .iter()
        .find(|t| {
            t.id.split('-')
                .next()
                .map(|part| part.eq_ignore_ascii_case(primary))
                .unwrap_or(false)
        })
        .map(|t| Lang { id: t.id })
}

/// 系统语言 → 支持的语言；不支持 / 读不到 = 英语。
pub fn system_lang() -> Lang {
    sys_locale::get_locale()
        .as_deref()
        .and_then(locale_from_tag)
        .unwrap_or(Lang::En)
}

/// 把配置值收成规范字面量：**具体语言**，不再保留 `auto`。
///
/// `auto` / 空串 = 旧配置或首次启动：解析成当前系统语言并写死（系统语言不支持时为 `en`）。
/// 其他不认识的显式值按**英语**处理（不是跟随系统）。
pub fn canonical_preference(preference: &str) -> String {
    let pref = preference.trim();
    if pref.is_empty() || pref.eq_ignore_ascii_case("auto") {
        return system_lang().id().to_string();
    }
    locale_from_tag(pref)
        .map(|lang| lang.id().to_string())
        .unwrap_or_else(|| "en".to_string())
}

/// 解析偏好：旧 `auto` / 空串读系统，显式值直接用；无法识别 = 英语。
pub fn resolve(preference: &str) -> Lang {
    let pref = preference.trim();
    if pref.is_empty() || pref.eq_ignore_ascii_case("auto") {
        system_lang()
    } else {
        locale_from_tag(pref).unwrap_or(Lang::En)
    }
}

fn index_of(lang: Lang) -> usize {
    tables()
        .iter()
        .position(|t| t.id.eq_ignore_ascii_case(lang.id()))
        .or_else(|| tables().iter().position(|t| t.id.eq_ignore_ascii_case("en")))
        .unwrap_or(0)
}

fn store_lang(lang: Lang) {
    CURRENT.store(index_of(lang), Ordering::Relaxed);
}

/// 启动时在 `boot_state` 里调一次。
pub fn init(preference: &str) {
    store_lang(resolve(preference));
}

/// 设置页切换语言：换全局值并返回规范后的偏好（调用方落盘用）。
pub fn set_preference(preference: &str) -> String {
    let canonical = canonical_preference(preference);
    store_lang(resolve(&canonical));
    canonical
}

pub fn current() -> Lang {
    let all = tables();
    let index = CURRENT.load(Ordering::Relaxed);
    if index < all.len() {
        Lang { id: all[index].id }
    } else {
        Lang::En
    }
}

/// 后端固定文案。key 用英文短名（与前端 msgid 那套无关）；当前语言缺词先回退英文，
/// 英文也没有时返回 key 本身，方便测试和日志一眼看出漏了哪条。
pub fn translate(lang: Lang, key: &'static str) -> &'static str {
    if let Some(local) = table(lang.id()).and_then(|t| t.entries.get(key)) {
        return local.as_str();
    }
    if let Some(english) = table("en").and_then(|t| t.entries.get(key)) {
        return english.as_str();
    }
    key
}

pub fn t(key: &'static str) -> &'static str {
    translate(current(), key)
}

/// 带 `{value}` 占位符的后端文案：把占位符替换成 `value`（托盘临时 tooltip 用）。
pub fn translate_with(lang: Lang, key: &'static str, value: &str) -> String {
    translate(lang, key).replacen("{value}", value, 1)
}

/// 群消息通知正文：按语言数据里的 `group_notification_body` 模板渲染（中文用全角冒号，
/// 英文用 `": "` 等规则都写在各自的 `locales-native/<id>.json` 里）。
pub fn group_notification_body(lang: Lang, who: &str, body: &str) -> String {
    let template = translate(lang, "group_notification_body");
    let mut out = String::with_capacity(template.len() + who.len() + body.len());
    let mut rest = template;
    while let Some(index) = rest.find('{') {
        out.push_str(&rest[..index]);
        let tail = &rest[index..];
        if let Some(after) = tail.strip_prefix("{who}") {
            out.push_str(who);
            rest = after;
        } else if let Some(after) = tail.strip_prefix("{body}") {
            out.push_str(body);
            rest = after;
        } else {
            out.push('{');
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    out
}

/// 解析扁平 JSON 字符串表（`{ "key": "value", ... }`）。只用于编译进二进制的
/// `locales-native/*.json`：坏 JSON 或非字符串值返回 `Err`（调用方记录 error 并跳过该表，
/// 回退英文），不会 panic。
fn parse_flat_json(source: &str, id: &str) -> Result<HashMap<String, String>, String> {
    let source = source.trim_start_matches('\u{feff}');
    serde_json::from_str::<HashMap<String, String>>(source)
        .map_err(|e| format!("原生语言文件 {id}.json 格式错误：{e}"))
}

fn parse_native_table(id: &'static str, source: &str) -> Option<NativeTable> {
    match parse_flat_json(source, id) {
        Ok(entries) => Some(NativeTable { id, entries }),
        Err(err) => {
            tracing::error!(locale = %id, error = %err, "原生语言文件解析失败，已跳过并回退英文");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_aliases_cover_simplified_traditional_and_english() {
        assert_eq!(locale_from_tag("zh-Hans-CN"), Some(Lang::ZhCn));
        assert_eq!(locale_from_tag("zh-CN"), Some(Lang::ZhCn));
        assert_eq!(locale_from_tag("zh-SG"), Some(Lang::ZhCn));
        assert_eq!(locale_from_tag("zh"), Some(Lang::ZhCn));
        assert_eq!(locale_from_tag("zh-TW"), Some(Lang::ZhTw));
        assert_eq!(locale_from_tag("zh-TW-x-private"), Some(Lang::ZhTw));
        assert_eq!(locale_from_tag("zh_HK"), Some(Lang::ZhTw));
        assert_eq!(locale_from_tag("zh-Hant"), Some(Lang::ZhTw));
        assert_eq!(locale_from_tag("zh-Hant-TW"), Some(Lang::ZhTw));
        assert_eq!(locale_from_tag("zh-MO"), Some(Lang::ZhTw));
        assert_eq!(locale_from_tag("en-US"), Some(Lang::En));
        assert_eq!(locale_from_tag("xx-YY"), None);
        assert_eq!(locale_from_tag(""), None);
    }

    #[test]
    fn unknown_explicit_preference_resolves_to_english() {
        assert_eq!(resolve("xx-YY"), Lang::En);
        assert_eq!(canonical_preference("xx-YY"), "en");
        assert_eq!(canonical_preference("zh-Hans"), "zh-CN");
        assert_eq!(canonical_preference("zh-Hans-CN"), "zh-CN");
        assert_eq!(canonical_preference("zh-SG"), "zh-CN");
        assert_eq!(canonical_preference("zh-TW"), "zh-TW");
        assert_eq!(canonical_preference("zh-Hant"), "zh-TW");
        assert_eq!(canonical_preference("zh-HK"), "zh-TW");
        assert_eq!(canonical_preference("zh-MO"), "zh-TW");
        assert_eq!(canonical_preference("en-US"), "en");
        assert_eq!(resolve("zh-TW"), Lang::ZhTw);
        assert_eq!(resolve("zh-HK"), Lang::ZhTw);
        assert_eq!(resolve("zh-Hant-TW"), Lang::ZhTw);
        assert_eq!(resolve("zh-Hans-CN"), Lang::ZhCn);
        assert_eq!(resolve("en-US"), Lang::En);
        // 旧 `auto` 与空值都解析成具体系统语言，不再写回 `auto`。
        assert_eq!(canonical_preference("auto"), system_lang().id());
        assert_eq!(canonical_preference(""), system_lang().id());
        assert_eq!(resolve("auto"), system_lang());
        assert_eq!(resolve(""), system_lang());
    }

    #[test]
    fn language_ids_match_frontend_locales() {
        assert_eq!(Lang::En.id(), "en");
        assert_eq!(Lang::ZhCn.id(), "zh-CN");
        assert_eq!(Lang::ZhTw.id(), "zh-TW");
    }

    #[test]
    fn native_locale_files_cover_all_required_keys() {
        let en = table("en").expect("缺少 locales-native/en.json");
        for table in tables() {
            for key in en.entries.keys() {
                assert!(
                    table.entries.contains_key(key),
                    "{} 缺少原生文案 {key}",
                    table.id
                );
            }
            let template = table
                .entries
                .get("group_notification_body")
                .unwrap_or_else(|| panic!("{} 缺少 group_notification_body", table.id));
            assert!(
                template.contains("{who}") && template.contains("{body}"),
                "{} 的 group_notification_body 模板缺少占位符",
                table.id
            );
        }
    }

    #[test]
    fn missing_native_key_falls_back_to_english() {
        let unknown = Lang { id: "xx-YY" };
        assert_eq!(translate(unknown, "tray.status"), "Status");
        assert_eq!(translate(Lang::En, "not.a.real.key"), "not.a.real.key");
    }

    #[test]
    fn invalid_native_json_is_skipped_without_panic_and_falls_back_to_english() {
        assert!(parse_flat_json("{", "bad").is_err());
        assert!(parse_flat_json("not json", "bad").is_err());
        assert!(parse_flat_json(r#"{"tray.status": 123}"#, "bad").is_err());
        assert!(parse_flat_json(r#"{"tray.status": null}"#, "bad").is_err());
        assert!(parse_flat_json(r#"["tray.status"]"#, "bad").is_err());
        assert!(parse_native_table("bad", r#"{"tray.status": 123}"#).is_none());
        // 坏表被跳过后该语言解析不到表，翻译回退英文。
        assert_eq!(translate(Lang { id: "bad" }, "tray.status"), "Status");
        // 合法 JSON（含 BOM / 转义 / 中文）仍能解析。
        let parsed = parse_flat_json(
            "\u{feff}{\"tray.status\": \"状态\", \"esc\": \"a\\\"b\\n\\u4e2d\"}",
            "ok",
        )
        .unwrap();
        assert_eq!(parsed.get("tray.status").map(String::as_str), Some("状态"));
        assert_eq!(parsed.get("esc").map(String::as_str), Some("a\"b\n中"));
    }

    #[test]
    fn tray_and_notification_strings_are_translated() {
        assert_eq!(translate(Lang::En, "tray.status"), "Status");
        assert_eq!(translate(Lang::ZhCn, "tray.status"), "状态");
        assert_eq!(translate(Lang::ZhCn, "tray.open"), "打开面板");
        assert_eq!(translate(Lang::En, "tray.open"), "Open panel");
        assert_eq!(translate(Lang::ZhCn, "tray.copy_address"), "复制地址");
        assert_eq!(translate(Lang::En, "tray.copy_address"), "Copy address");
        assert_eq!(translate(Lang::ZhCn, "tray.open_inbox"), "收件目录");
        assert_eq!(translate(Lang::En, "tray.open_inbox"), "Inbox folder");
        assert_eq!(translate(Lang::ZhCn, "tray.check_update"), "检查更新");
        assert_eq!(translate(Lang::En, "tray.check_update"), "Check updates");
        assert_eq!(
            translate(Lang::ZhCn, "tray.tooltip.online"),
            "OrbDrop · 在线"
        );
        assert_eq!(
            translate(Lang::En, "tray.tooltip.online"),
            "OrbDrop · Online"
        );
        assert_eq!(
            translate(Lang::ZhCn, "tray.tooltip.offline"),
            "OrbDrop · 离线（对局域网隐身）"
        );
        assert_eq!(
            translate(Lang::En, "tray.tooltip.offline"),
            "OrbDrop · Offline (invisible on LAN)"
        );
        assert_eq!(
            translate(Lang::ZhCn, "tray.tip.copied"),
            "OrbDrop · 已复制 {value}"
        );
        assert_eq!(
            translate(Lang::En, "tray.tip.copied"),
            "OrbDrop · Copied {value}"
        );
        assert_eq!(translate(Lang::ZhCn, "tray.tip.copy_failed"), "OrbDrop · 复制失败");
        assert_eq!(translate(Lang::En, "tray.tip.copy_failed"), "OrbDrop · Copy failed");
        assert_eq!(
            translate(Lang::ZhCn, "tray.tip.open_inbox_failed"),
            "OrbDrop · 打开收件目录失败"
        );
        assert_eq!(
            translate(Lang::En, "tray.tip.open_inbox_failed"),
            "OrbDrop · Couldn't open inbox"
        );
        assert_eq!(
            translate(Lang::ZhCn, "tray.tip.update_uptodate"),
            "OrbDrop · 已是最新版"
        );
        assert_eq!(
            translate(Lang::En, "tray.tip.update_uptodate"),
            "OrbDrop · You're up to date"
        );
        assert_eq!(
            translate(Lang::ZhCn, "tray.tip.update_available"),
            "OrbDrop · 发现新版本 v{value}"
        );
        assert_eq!(
            translate(Lang::En, "tray.tip.update_available"),
            "OrbDrop · Version {value} available"
        );
        assert_eq!(
            translate(Lang::ZhCn, "tray.tip.update_failed"),
            "OrbDrop · 检查更新失败"
        );
        assert_eq!(
            translate(Lang::En, "tray.tip.update_failed"),
            "OrbDrop · Update check failed"
        );
        assert_eq!(
            translate(Lang::ZhCn, "tray.tip.update_checking"),
            "OrbDrop · 正在检查更新…"
        );
        assert_eq!(
            translate(Lang::En, "tray.tip.update_checking"),
            "OrbDrop · Checking for updates…"
        );
        assert_eq!(
            translate_with(Lang::ZhCn, "tray.tip.copied", "192.168.1.5:3890"),
            "OrbDrop · 已复制 192.168.1.5:3890"
        );
        assert_eq!(
            translate_with(Lang::En, "tray.tip.update_available", "0.5.0"),
            "OrbDrop · Version 0.5.0 available"
        );
        assert_eq!(
            group_notification_body(Lang::En, "Alice", "hi"),
            "Alice: hi"
        );
        assert_eq!(
            group_notification_body(Lang::ZhCn, "Alice", "hi"),
            "Alice：hi"
        );
    }

    #[test]
    fn traditional_chinese_tray_and_notification_strings_are_translated() {
        assert_eq!(translate(Lang::ZhTw, "tray.open"), "開啟面板");
        assert_eq!(translate(Lang::ZhTw, "tray.copy_address"), "複製位址");
        assert_eq!(translate(Lang::ZhTw, "tray.open_inbox"), "收件匣資料夾");
        assert_eq!(translate(Lang::ZhTw, "tray.check_update"), "檢查更新");
        assert_eq!(translate(Lang::ZhTw, "tray.status"), "狀態");
        assert_eq!(translate(Lang::ZhTw, "tray.online"), "線上");
        assert_eq!(translate(Lang::ZhTw, "tray.offline"), "離線");
        assert_eq!(translate(Lang::ZhTw, "tray.quit"), "結束");
        assert_eq!(translate(Lang::ZhTw, "tray.tooltip.online"), "OrbDrop · 線上");
        assert_eq!(
            translate(Lang::ZhTw, "tray.tooltip.offline"),
            "OrbDrop · 離線（對區域網路隱藏）"
        );
        assert_eq!(
            translate(Lang::ZhTw, "tray.tip.copied"),
            "OrbDrop · 已複製 {value}"
        );
        assert_eq!(translate(Lang::ZhTw, "tray.tip.copy_failed"), "OrbDrop · 複製失敗");
        assert_eq!(
            translate(Lang::ZhTw, "tray.tip.open_inbox_failed"),
            "OrbDrop · 開啟收件匣資料夾失敗"
        );
        assert_eq!(
            translate(Lang::ZhTw, "tray.tip.update_uptodate"),
            "OrbDrop · 已是最新版"
        );
        assert_eq!(
            translate(Lang::ZhTw, "tray.tip.update_available"),
            "OrbDrop · 發現新版本 v{value}"
        );
        assert_eq!(
            translate(Lang::ZhTw, "tray.tip.update_failed"),
            "OrbDrop · 檢查更新失敗"
        );
        assert_eq!(
            translate(Lang::ZhTw, "tray.tip.update_checking"),
            "OrbDrop · 正在檢查更新…"
        );
        assert_eq!(translate(Lang::ZhTw, "notify.image"), "[圖片]");
        assert_eq!(translate(Lang::ZhTw, "notify.group"), "群組聊天");
        assert_eq!(
            translate_with(Lang::ZhTw, "tray.tip.copied", "192.168.1.5:3890"),
            "OrbDrop · 已複製 192.168.1.5:3890"
        );
        assert_eq!(
            translate_with(Lang::ZhTw, "tray.tip.update_available", "0.5.0"),
            "OrbDrop · 發現新版本 v0.5.0"
        );
        assert_eq!(
            group_notification_body(Lang::ZhTw, "Alice", "hi"),
            "Alice：hi"
        );
    }
}
