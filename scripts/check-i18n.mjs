#!/usr/bin/env node
// 界面文案的完整性门禁（数据驱动：自动扫描 `src/lib/i18n/locales/` 下所有语言目录）。
//
// 消息键是**简体中文原文**（见 `src/lib/i18n.svelte.ts` 的文件头）。这个脚本做这几件事：
//   1. 遍历 `locales/` 下所有语言目录：读取 `meta.json`（语言显示名/顺序，不算词条片段），
//      合并其余 JSON 片段并报出**同一个 key 在同一语言里译得不一样**；
//   2. 以 `en` 的全部唯一 key 为基线：除源语言 `zh-CN` 外每种语言都必须有完整译文；每条译文
//      （字符串或复数形态对象，复数对象必须带 `other` 且键只限于 zero/one/two/few/many/other）
//      的占位符名字与数量都要和 msgid 一致；
//   3. 扫 `src/**` 里的 `t('…')` / `t("…")` / 静态模板字面量 `t(\`…\`)`，报出**英文词典里没有的 key**
//      （en 的 key 完整度必须 100%；含 `${…}` 动态插值的模板不能当词条，忽略并提示）；
//   4. 兜底扫描：模板文本 / 属性里还留着中文、且没有包进 `t()` 的，列出来（警告）。
//
// 退出码：1 = 有缺译 / 占位符对不上 / 词典冲突 / 复数形态不对 / meta 不对；0 = 通过（残留中文只警告）。

import { readFileSync, readdirSync, statSync } from 'node:fs';
import { join, relative } from 'node:path';

const ROOT = process.cwd();
const SRC = join(ROOT, 'src');
const LOCALES_ROOT = join(SRC, 'lib', 'i18n', 'locales');
const SOURCE_LOCALE = 'zh-CN';
const META_FILE = 'meta.json';

const walk = (dir) => {
  const out = [];
  for (const name of readdirSync(dir)) {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) out.push(...walk(path));
    else out.push(path);
  }
  return out;
};

const readJson = (path) => JSON.parse(readFileSync(path, 'utf8'));

const PLURAL_KEYS = ['zero', 'one', 'two', 'few', 'many', 'other'];
const isPlural = (value) =>
  value &&
  typeof value === 'object' &&
  !Array.isArray(value) &&
  typeof value.other === 'string' &&
  Object.keys(value).every((k) => PLURAL_KEYS.includes(k)) &&
  Object.values(value).every((v) => typeof v === 'string');

/** 占位符按名字计数比较：名字与数量都要一致。 */
const placeholders = (text) => [...text.matchAll(/\{(\w+)\}/g)].map((m) => m[1]).sort();
const samePlaceholders = (a, b) => {
  const x = placeholders(a);
  const y = placeholders(b);
  return x.length === y.length && x.every((k, i) => k === y[i]);
};

const localeDirs = readdirSync(LOCALES_ROOT, { withFileTypes: true })
  .filter((entry) => entry.isDirectory())
  .map((entry) => entry.name)
  .sort((a, b) => (a === 'en' ? -1 : b === 'en' ? 1 : a.localeCompare(b)));

if (!localeDirs.includes('en')) {
  console.error(`\n✖ 找不到英文词典目录：${relative(ROOT, join(LOCALES_ROOT, 'en'))}`);
  process.exit(1);
}

/** 每种语言：key → { value, file }；同一个 key 在同语言的多个片段里出现且值不同 = 冲突。 */
const catalogs = new Map();
const conflicts = [];
const badMeta = [];

for (const locale of localeDirs) {
  const dir = join(LOCALES_ROOT, locale);
  const files = readdirSync(dir).filter((f) => f.endsWith('.json'));

  // meta.json 只承载显示名与排序，不是词条片段。
  if (!files.includes(META_FILE)) {
    badMeta.push(`[${locale}] 缺少 ${META_FILE}`);
  } else {
    try {
      const meta = readJson(join(dir, META_FILE));
      const validShape =
        meta && typeof meta === 'object' && !Array.isArray(meta) && typeof meta.label === 'string' && meta.label.trim().length > 0;
      if (!validShape) {
        badMeta.push(`[${locale}] ${META_FILE} 需要非空字符串 label`);
      }
      if (meta && typeof meta === 'object' && !Array.isArray(meta) && meta.order !== undefined) {
        if (typeof meta.order !== 'number' || !Number.isFinite(meta.order)) {
          badMeta.push(`[${locale}] ${META_FILE} 的 order 必须是有限数字`);
        }
      }
    } catch (error) {
      badMeta.push(`[${locale}] ${META_FILE} 解析失败：${error instanceof Error ? error.message : String(error)}`);
    }
  }

  const fragments = new Map();
  for (const file of files.filter((f) => f !== META_FILE)) {
    fragments.set(file, readJson(join(dir, file)));
  }
  const catalog = new Map();
  for (const [file, entries] of fragments) {
    for (const [key, value] of Object.entries(entries)) {
      const prev = catalog.get(key);
      if (prev && JSON.stringify(prev.value) !== JSON.stringify(value)) {
        conflicts.push(
          `[${locale}] ${key}\n    ${prev.file}: ${JSON.stringify(prev.value)}\n    ${file}: ${JSON.stringify(value)}`,
        );
        continue;
      }
      if (!prev) catalog.set(key, { value, file });
    }
  }
  catalogs.set(locale, catalog);
}

const enCatalog = catalogs.get('en');

const missing = [];
const missingEn = [];
const badPlaceholders = [];
const badPlural = [];
const localeStats = [];

for (const locale of localeDirs) {
  const catalog = catalogs.get(locale);
  const isSource = locale === SOURCE_LOCALE;
  if (!isSource) {
    for (const [key, entry] of catalog) {
      // 只校验 en 里有的 msgid；其他语言里多出来的 key 不参与（另行提示为多余词条）。
      if (locale !== 'en' && !enCatalog.has(key)) continue;
      if (typeof entry.value === 'string') {
        if (!samePlaceholders(key, entry.value)) {
          badPlaceholders.push(
            `[${locale}] ${key} (${entry.file})\n    msgid: ${key}\n    ${locale}: ${entry.value}`,
          );
        }
      } else if (isPlural(entry.value)) {
        for (const [form, text] of Object.entries(entry.value)) {
          if (!samePlaceholders(key, text)) {
            badPlaceholders.push(
              `[${locale}] ${key} [${form}] (${entry.file})\n    msgid: ${key}\n    ${locale}: ${text}`,
            );
          }
        }
      } else {
        badPlural.push(`[${locale}] ${key} (${entry.file}) → ${JSON.stringify(entry.value)}`);
      }
    }
  }
  let localeMissing = 0;
  if (locale !== 'en' && !isSource) {
    for (const key of enCatalog.keys()) {
      if (!catalog.has(key)) {
        localeMissing += 1;
        missing.push(`[${locale}] ${key}`);
      }
    }
  }
  localeStats.push({ locale, count: catalog.size, missing: localeMissing, source: isSource });
}

/** 去掉注释，但保留字符串与模板（行号基本可用）。 */
function stripComments(source) {
  let out = '';
  let i = 0;
  let quote = null;
  while (i < source.length) {
    const c = source[i];
    const n = source[i + 1];
    if (quote) {
      out += c;
      if (c === '\\') {
        out += n ?? '';
        i += 2;
        continue;
      }
      if (c === quote) quote = null;
      i += 1;
      continue;
    }
    if (c === '"' || c === "'" || c === '`') {
      quote = c;
      out += c;
      i += 1;
      continue;
    }
    if (c === '/' && n === '/') {
      while (i < source.length && source[i] !== '\n') i += 1;
      continue;
    }
    if (c === '/' && n === '*') {
      const end = source.indexOf('*/', i + 2);
      i = end === -1 ? source.length : end + 2;
      continue;
    }
    if (c === '<' && source.startsWith('<!--', i)) {
      const end = source.indexOf('-->', i + 4);
      i = end === -1 ? source.length : end + 3;
      continue;
    }
    out += c;
    i += 1;
  }
  return out;
}

const files = walk(SRC).filter((p) => p.endsWith('.svelte') || p.endsWith('.ts'));
const used = new Map(); // key → 第一处 file:line

/** 把 JS 字符串字面量里的常见转义还原（msgid 里可能有 `\\n` 等）。 */
const unescapeJs = (value) =>
  value.replace(/\\(u\{[0-9a-fA-F]+\}|u[0-9a-fA-F]{4}|x[0-9a-fA-F]{2}|n|r|t|b|f|v|0|['"`\\$])/g, (whole, esc) => {
    if (esc[0] === 'u') return String.fromCodePoint(parseInt(esc.replace(/[u{}]/g, ''), 16));
    if (esc[0] === 'x') return String.fromCharCode(parseInt(esc.slice(1), 16));
    return { n: '\n', r: '\r', t: '\t', b: '\b', f: '\f', v: '\v', '0': '\0' }[esc] ?? esc;
  });

// 字符串字面量（'…' / "…"）与模板字面量（`…`）都算调用点；含 `${…}` 的模板另行识别为动态调用。
const T_CALL = /\bt\(\s*(?:'((?:\\.|[^'\\])*)'|"((?:\\.|[^"\\])*)"|`((?:\\.|[^`\\])*)`)/g;

/** 模板字面量里是否有未转义的 `${…}` 插值（有则不能当词条）。 */
const hasTemplateInterpolation = (body) => {
  for (let i = 0; i < body.length; i += 1) {
    if (body[i] === '\\') {
      i += 1;
      continue;
    }
    if (body[i] === '$' && body[i + 1] === '{') return true;
  }
  return false;
};

const dynamicTemplateCalls = [];
for (const file of files) {
  const source = stripComments(readFileSync(file, 'utf8'));
  for (const match of source.matchAll(T_CALL)) {
    const [, single, double, template] = match;
    const raw = template ?? single ?? double;
    if (template !== undefined && hasTemplateInterpolation(template)) {
      const line = source.slice(0, match.index).split('\n').length;
      dynamicTemplateCalls.push(`${relative(ROOT, file)}:${line}  ${match[0].replace(/\s+/g, ' ').slice(0, 120)}`);
      continue;
    }
    const key = unescapeJs(raw);
    if (!used.has(key)) {
      const line = source.slice(0, match.index).split('\n').length;
      used.set(key, `${relative(ROOT, file)}:${line}`);
    }
  }
}

for (const [key, where] of used) {
  if (!enCatalog.has(key)) {
    // 纯英文/品牌名不需要词典（源语言原样显示，英语也原样显示）。
    if (/[\u4e00-\u9fff]/.test(key)) missingEn.push(`${where}  ${key}`);
  }
}

const extra = [];
for (const locale of localeDirs) {
  if (locale === 'en' || locale === SOURCE_LOCALE) continue;
  for (const key of catalogs.get(locale).keys()) {
    if (!enCatalog.has(key)) extra.push(`[${locale}] ${key}`);
  }
}

// 词典里存在、但源码里没有 `t()` 使用的条目（不算错：可能是公共词条）。
const unused = [...enCatalog.keys()].filter((key) => !used.has(key) && /[\u4e00-\u9fff]/.test(key));

// 兜底：还没包进 t() 的中文（模板文本 / 属性 / 字符串）。只报警告。
const leftovers = [];
for (const file of files) {
  const source = stripComments(readFileSync(file, 'utf8'));
  const withoutCalls = source.replace(T_CALL, (m) => m.replace(/[\u4e00-\u9fff]/g, ' '));
  const lines = withoutCalls.split('\n');
  for (let i = 0; i < lines.length; i += 1) {
    const line = lines[i];
    if (!/[\u4e00-\u9fff]/.test(line)) continue;
    if (/console\.|debug!|info!|warn!|error!|tracing::|\.log\(/.test(line)) continue;
    leftovers.push(`${relative(ROOT, file)}:${i + 1}  ${line.trim().slice(0, 160)}`);
  }
}

if (conflicts.length) {
  console.error(`\n✖ 词典冲突（同一个 key 在同一语言里译成了不同的值）：\n${conflicts.join('\n')}`);
}
if (badMeta.length) {
  console.error(`\n✖ 语言元数据不对 ${badMeta.length} 条：\n${badMeta.join('\n')}`);
}
if (missing.length) {
  console.error(`\n✖ 缺译 ${missing.length} 条：\n${missing.join('\n')}`);
}
if (missingEn.length) {
  console.error(`\n✖ 英文词典缺词 ${missingEn.length} 条（源码里用到但没有对应条目）：\n${missingEn.join('\n')}`);
}
if (badPlaceholders.length) {
  console.error(`\n✖ 占位符不一致 ${badPlaceholders.length} 条：\n${badPlaceholders.join('\n')}`);
}
if (badPlural.length) {
  console.error(`\n✖ 复数 / 译文形状不对 ${badPlural.length} 条：\n${badPlural.join('\n')}`);
}
if (leftovers.length) {
  console.warn(`\n⚠ 仍有 ${leftovers.length} 行中文没有包进 t()（日志/注释请忽略）：\n${leftovers.slice(0, 80).join('\n')}${leftovers.length > 80 ? '\n…' : ''}`);
}
if (dynamicTemplateCalls.length) {
  console.warn(`\n⚠ 有 ${dynamicTemplateCalls.length} 处 t() 模板字面量含 \${…} 动态插值，不能作为词条校验（已忽略）：\n${dynamicTemplateCalls.slice(0, 40).join('\n')}${dynamicTemplateCalls.length > 40 ? '\n…' : ''}`);
}
if (unused.length) {
  console.warn(`\n⚠ 词典里有 ${unused.length} 条没被用到（公共词条可忽略）。`);
}
if (extra.length) {
  console.warn(`\n⚠ 有 ${extra.length} 条译文不在英文词典里（多余词条）。`);
}

const failed =
  conflicts.length +
  badMeta.length +
  missing.length +
  missingEn.length +
  badPlaceholders.length +
  badPlural.length;
const stats = localeStats
  .map((s) => `${s.locale} ${s.count} 条（缺 ${s.missing}${s.source ? '，源语言' : ''}）`)
  .join('，');
console.log(
  `\ni18n: ${used.size} 个调用点，${stats}，${failed ? `${failed} 处错误` : '通过'}。`,
);
process.exit(failed ? 1 : 0);
