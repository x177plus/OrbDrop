/**
 * 界面语言（桌面端与移动端共用）。
 *
 * ## 消息键就是**简体中文原文**
 *
 * 这个仓库的界面文案原本就是中文、直接写在模板里。为了不把几百条文案先改名成一套
 * 一次性 key、再各写两份译文，这里采用 gettext 那套做法：**中文原文就是 msgid**。
 *
 * - 源语言（`zh-CN`）不需要译文：查不到就直接用 msgid 本身，占位符照旧替换。
 * - 其他语言的译文按 msgid 存在 `i18n/locales/<id>/*.json` 里（`meta.json` 除外）。
 * - 非源语言缺少某条 msgid 时先回退到 `en` 译文，再回退 msgid 本身，避免回退到中文原文。
 * - 系统语言不在支持列表里 → 一律英语（`en`）。
 *
 * ## 语言自动发现（新增语言不改本文件）
 *
 * `i18n/locales/<id>/` 下的所有 `*.json` 由 Vite `import.meta.glob` 自动发现并合并：
 * - `<id>/meta.json`：`{ "label": "日本語", "order": 30 }`（`order` 可省略，缺省排在最后并按 id 排序）；
 * - `<id>/<片段>.json`：与 en 同名的词典片段（`zh-CN` 是源语言，只需 `meta.json`）。
 *
 * 设置里的语言顺序 = `meta.json` 的 `order`（升序，再按 id）。语言标签解析除了中文/英语的
 * 显式别名外，也按 `SUPPORTED_LOCALES` 自动匹配：新增 `locales/ja/` 后 `ja` / `ja-JP` 即生效。
 *
 * 代价与约定：
 * - 同一条中文在不同上下文要译成不同英文时，改中文原文区分（加一个词），不要造第二套 key。
 * - 动态内容一律写成**带占位符的完整句子**：`t('已清空 {n} 台设备的凭据', { n })`，
 *   不要用字符串拼句（英文语序与中文不同）。
 * - 复数：译文写成 `{ "one": "...", "other": "..." }`，调用方把数量放进 `count` 或 `n`。
 *
 * ## 响应式
 *
 * `locale` 是 `$state`，`t()` 在读取它 —— 模板里调用 `t(...)` 会建立依赖，切换语言后
 * 整棵用到它的界面自动重绘。`.ts` 文件里也能导入（只是不能写 `$state`）。
 *
 * ## 默认语言
 *
 * **没有「跟随系统」这一档**：首次启动直接取系统语言（支持 `en*` / 简体 `zh-*` / 繁體 `zh-Hant*`、
 * `zh-TW` / `zh-HK` / `zh-MO` 以及 locales/<id>/ 自动发现的其他语言），不支持时用英语；
 * 解析出来的**具体语言**就是设置里的当前值，也写进后端配置与 localStorage。
 * 之后系统语言再变也不会悄悄改掉用户的选择 —— 想换语言在设置里手动选。
 * 旧版本留下的 `auto` 仍在读取时解析成系统语言（配置与 localStorage 都是），随后写成具体值。
 */

export type Locale = string;

export type TParams = Record<string, string | number | undefined>;

type PluralForms = Partial<Record<Intl.LDMLPluralRule, string>> & { other: string };
type Translation = string | PluralForms;

type LocaleMeta = { label: string; order: number };

/** eager glob 的 JSON 在不同 Vite 版本下可能带一层 `default`；统一取出真正的 JSON 对象。 */
function jsonObject(raw: unknown): Record<string, unknown> {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return {};
  const obj = raw as Record<string, unknown>;
  const inner = obj.default;
  if (inner && typeof inner === 'object' && !Array.isArray(inner)) {
    return inner as Record<string, unknown>;
  }
  return obj;
}

const LOCALE_MODULES = import.meta.glob('./i18n/locales/*/*.json', { eager: true }) as Record<
  string,
  unknown
>;

const CATALOGS: Record<string, Record<string, Translation>> = {};
const LOCALE_META = new Map<string, LocaleMeta>();

for (const [file, raw] of Object.entries(LOCALE_MODULES)) {
  const match = /^\.\/i18n\/locales\/([^/]+)\/([^/]+)\.json$/.exec(file);
  if (!match) continue;
  const [, id, name] = match;
  const data = jsonObject(raw);
  if (name === 'meta') {
    // 元数据文件不是词条片段：只读 label / order。
    const label = typeof data.label === 'string' && data.label.trim() ? data.label.trim() : id;
    const order =
      typeof data.order === 'number' && Number.isFinite(data.order)
        ? data.order
        : Number.MAX_SAFE_INTEGER;
    LOCALE_META.set(id, { label, order });
    continue;
  }
  let catalog = CATALOGS[id];
  if (!catalog) CATALOGS[id] = catalog = {};
  for (const [key, value] of Object.entries(data)) {
    if (key === 'default') continue;
    catalog[key] = value as Translation;
  }
}

// 只带词典片段、没写 meta.json 的目录也能被发现（label 退回 id）；正常情况都应有 meta.json。
for (const id of new Set([...Object.keys(CATALOGS), ...LOCALE_META.keys()])) {
  if (!LOCALE_META.has(id)) LOCALE_META.set(id, { label: id, order: Number.MAX_SAFE_INTEGER });
}

/** 支持的语言。顺序 = meta.json 的 `order`（升序，再按 id）；`label` 用该语言自己的写法。 */
export const SUPPORTED_LOCALES: ReadonlyArray<{ id: Locale; label: string }> = [
  ...LOCALE_META.entries(),
]
  .sort(([idA, metaA], [idB, metaB]) => {
    if (metaA.order !== metaB.order) return metaA.order - metaB.order;
    return idA < idB ? -1 : idA > idB ? 1 : 0;
  })
  .map(([id, meta]) => ({ id, label: meta.label }));

const STORAGE_KEY = 'orbdrop.language';
const PLURAL_KEYS: Record<string, true> = {
  zero: true,
  one: true,
  two: true,
  few: true,
  many: true,
  other: true,
};

function storageGet(): string | null {
  try {
    return typeof localStorage !== 'undefined' ? localStorage.getItem(STORAGE_KEY) : null;
  } catch {
    return null;
  }
}

function storageSet(value: string): void {
  try {
    if (typeof localStorage !== 'undefined') localStorage.setItem(STORAGE_KEY, value);
  } catch {
    /* 隐私模式 / 存储被禁用：不影响本次会话。 */
  }
}

/**
 * 把 BCP 47 语言标签收进支持列表。返回 `null` = 不支持。
 *
 * 繁体（`zh-Hant*`、`zh-TW*`、`zh-HK*`、`zh-MO*`）归到繁體中文；
 * `zh` / `zh-Hans*` / `zh-CN` / `zh-SG` 等归到简体中文；`en*` 归到英语；
 * 其他语言按 `locales/<id>/` 自动发现的支持列表匹配（先完整 id / `id-` 前缀，再按主语言）。
 */
export function normalizeLocale(tag: string | null | undefined): Locale | null {
  if (!tag) return null;
  const raw = tag.trim().replace(/_/g, '-').toLowerCase();
  if (!raw) return null;
  if (raw === 'zh-hant' || raw.startsWith('zh-hant-')) return 'zh-TW';
  if (raw === 'zh-tw' || raw.startsWith('zh-tw-')) return 'zh-TW';
  if (raw === 'zh-hk' || raw.startsWith('zh-hk-')) return 'zh-TW';
  if (raw === 'zh-mo' || raw.startsWith('zh-mo-')) return 'zh-TW';
  if (raw === 'zh' || raw.startsWith('zh-')) {
    // 剩下的是 zh-Hans* / zh-CN / zh-SG 一类；`zh-*` 的未知子标签按简体处理。
    return 'zh-CN';
  }
  if (raw === 'en' || raw.startsWith('en-')) return 'en';
  const exact = SUPPORTED_LOCALES.find(({ id }) => {
    const lower = id.toLowerCase();
    return raw === lower || raw.startsWith(`${lower}-`);
  });
  if (exact) return exact.id;
  const primary = raw.split('-')[0];
  const byPrimary = SUPPORTED_LOCALES.find(({ id }) => id.toLowerCase().split('-')[0] === primary);
  return byPrimary ? byPrimary.id : null;
}

/** 系统语言；都不支持时英语。只看主语言（与后端 `sys-locale` 同一口径）。 */
export function systemLocale(): Locale {
  if (typeof navigator === 'undefined') return 'en';
  const primary = navigator.language || (Array.isArray(navigator.languages) ? navigator.languages[0] : '');
  return normalizeLocale(primary) ?? 'en';
}

/**
 * 把配置 / localStorage 里的值收成设置里真正选中的语言。
 *
 * - 空值或旧版的 `auto` = 首次启动（或旧数据迁移）：取系统语言。
 * - 支持的语言原样保留；其他明确写下的语言按规则回退英语。
 */
export function normalizePreference(pref: string | null | undefined): Locale {
  if (!pref || pref.trim().toLowerCase() === 'auto') return systemLocale();
  return normalizeLocale(pref) ?? 'en';
}

function applyDocumentLang(value: Locale): void {
  try {
    if (typeof document !== 'undefined') document.documentElement.lang = value;
  } catch {
    /* 非 DOM 环境（测试 / 构建期）没有 document。 */
  }
}

const initialLocale = normalizePreference(storageGet());
let locale = $state<Locale>(initialLocale);
// 首次启动 / 旧版 `auto`：把解析出来的具体语言记下来，不再保留「跟随系统」。
storageSet(initialLocale);
applyDocumentLang(initialLocale);

/** 当前生效的语言（也就是设置里选中的那一项）。 */
export function getLocale(): Locale {
  return locale;
}

/**
 * 应用显示名：桌面端与应用内界面统一显示 `OrbDrop`。
 * 中文副名「遨桌」只保留在 Android 中文系统应用标签（供系统语音/DroidCue 识别）与文档/官网中。
 */
export function appBrandName(): string {
  return 'OrbDrop';
}

/**
 * 应用一个语言：立即重绘界面、写入 localStorage、同步 `<html lang>`。
 *
 * 后端配置由调用方另写（桌面端/移动端设置页调用 `set_language`）：这一层不依赖
 * Tauri API，测试与浏览器预览也能单独跑。
 */
export function setLanguagePreference(pref: Locale | string): void {
  const next = normalizePreference(pref);
  locale = next;
  storageSet(next);
  applyDocumentLang(next);
}

/** 拿到后端配置后的对齐：配置优先于 localStorage，但不重复写盘。 */
export function adoptLanguagePreference(pref: string | null | undefined): void {
  const next = normalizePreference(pref);
  if (next === locale) return;
  locale = next;
  storageSet(next);
  applyDocumentLang(next);
}

function pluralText(forms: PluralForms, count: number | undefined): string {
  if (count === undefined || !Number.isFinite(count)) return forms.other;
  let rule: Intl.LDMLPluralRule = 'other';
  try {
    rule = new Intl.PluralRules(locale).select(count);
  } catch {
    rule = count === 1 ? 'one' : 'other';
  }
  // `Intl.PluralRules` 对 0 给 "other"；需要单独写 0 的语言（英语）允许 `zero` 覆盖。
  if (count === 0 && forms.zero) return forms.zero;
  return forms[rule] ?? forms.other;
}

/**
 * 取一条文案。
 *
 * @param msgid 简体中文原文（源语言即 msgid）
 * @param params 占位符表；数量放 `count`（或 `n`）以便按语言选复数形式
 */
export function t(msgid: string, params?: TParams): string {
  const entry = lookupEntry(msgid);
  const text = entry === undefined ? msgid : entryText(entry, params);
  if (!params) return text;
  return text.replace(/\{(\w+)\}/g, (whole, name: string) => {
    const value = params[name];
    return value === undefined ? whole : String(value);
  });
}

/**
 * 查一条译文：源语言直接走 msgid（返回 `undefined` 表示用 msgid 本身）；
 * 其他语言缺词时回退到英文译文，避免给用户看简体中文原文。
 */
function lookupEntry(msgid: string): Translation | undefined {
  if (locale === 'zh-CN') return undefined;
  const entry = CATALOGS[locale]?.[msgid];
  if (entry !== undefined) return entry;
  if (locale !== 'en') return CATALOGS.en?.[msgid];
  return undefined;
}

function entryText(entry: Translation, params: TParams | undefined): string {
  if (typeof entry === 'string') return entry;
  const raw = params?.count ?? params?.n;
  const count = typeof raw === 'number' ? raw : raw !== undefined ? Number(raw) : undefined;
  return pluralText(entry, count);
}

/** 供校验脚本与测试读：所有已登记的英文 msgid。 */
export function englishMessageIds(): string[] {
  return Object.keys(CATALOGS.en ?? {});
}

/** 一条译文是否是复数形式表（校验脚本用）。 */
export function isPluralForms(value: unknown): value is PluralForms {
  if (!value || typeof value !== 'object') return false;
  const keys = Object.keys(value);
  return keys.length > 0 && keys.every((k) => PLURAL_KEYS[k]) && 'other' in value;
}
