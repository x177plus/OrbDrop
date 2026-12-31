#!/usr/bin/env node
// 多语言框架与繁體中文（zh-TW）回归：
//   - 语言标签归一（zh-TW / zh-HK / zh-Hant / zh-MO → zh-TW，简体与英语不变）
//   - 自动发现语言目录（meta.json 提供标签与顺序，meta.json 不算词条）
//   - SUPPORTED_LOCALES 顺序与繁體中文标签
//   - zh-TW 典型译文、占位符替换、复数 key（中文用普通字符串）
//   - zh-CN 保持 msgid 本身
//   - 非源语言缺词时回退英文译文，英文也缺则回退 msgid
// 跑法：node scripts/test-i18n.mjs（npm test 自动发现并运行）
import { readFileSync, readdirSync } from 'node:fs';
import { join } from 'node:path';
import { createServer } from 'vite';

let failures = 0;
const check = (name, ok, detail = '') => {
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${ok || !detail ? '' : ` —— ${detail}`}`);
  if (!ok) failures += 1;
};

const baseConfig = {
  configFile: 'vite.config.js',
  server: { middlewareMode: true },
  appType: 'custom',
  logLevel: 'error',
};

let server = await createServer(baseConfig);
try {
  const i18n = await server.ssrLoadModule('/src/lib/i18n.svelte.ts');

  const aliases = [
    ['zh-TW', 'zh-TW'],
    ['zh-TW-x-private', 'zh-TW'],
    ['zh-HK', 'zh-TW'],
    ['zh_Hant', 'zh-TW'],
    ['zh-Hant-TW', 'zh-TW'],
    ['zh-MO', 'zh-TW'],
    ['zh-CN', 'zh-CN'],
    ['zh-Hans', 'zh-CN'],
    ['zh-Hans-CN', 'zh-CN'],
    ['zh-SG', 'zh-CN'],
    ['zh', 'zh-CN'],
    ['en-US', 'en'],
    ['en', 'en'],
  ];
  for (const [tag, want] of aliases) {
    const got = i18n.normalizeLocale(tag);
    check(`normalizeLocale('${tag}') = ${want}`, got === want, String(got));
  }
  check("normalizeLocale('xx-YY') = null", i18n.normalizeLocale('xx-YY') === null);
  check('normalizeLocale(null) = null', i18n.normalizeLocale(null) === null);

  // meta.json 驱动的自动发现：与 locales/<id>/meta.json 的 label/order 完全一致。
  const localeRoot = join(process.cwd(), 'src', 'lib', 'i18n', 'locales');
  const expectedLocales = readdirSync(localeRoot, { withFileTypes: true })
    .filter((entry) => entry.isDirectory())
    .map((entry) => ({
      id: entry.name,
      ...JSON.parse(readFileSync(join(localeRoot, entry.name, 'meta.json'), 'utf8')),
    }))
    .sort((a, b) => a.order - b.order || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0))
    .map(({ id, label }) => ({ id, label }));
  check(
    'SUPPORTED_LOCALES 与 locales/*/meta.json 自动发现一致',
    JSON.stringify(i18n.SUPPORTED_LOCALES) === JSON.stringify(expectedLocales),
    JSON.stringify(i18n.SUPPORTED_LOCALES),
  );
  check(
    'meta.json 没有被当成词条片段',
    !i18n.englishMessageIds().includes('label') && !i18n.englishMessageIds().includes('order'),
  );

  const ids = i18n.SUPPORTED_LOCALES.map((loc) => loc.id);
  check(
    'SUPPORTED_LOCALES 顺序含 en / zh-CN / zh-TW',
    JSON.stringify(ids.slice(0, 3)) === JSON.stringify(['en', 'zh-CN', 'zh-TW']),
    JSON.stringify(ids),
  );
  check(
    '繁體中文标签',
    i18n.SUPPORTED_LOCALES.find((loc) => loc.id === 'zh-TW')?.label === '繁體中文',
  );

  i18n.setLanguagePreference('zh-TW');
  check('setLanguagePreference(zh-TW) 生效', i18n.getLocale() === 'zh-TW', i18n.getLocale());
  check("zh-TW: 设置 → 設定", i18n.t('设置') === '設定', i18n.t('设置'));
  check("zh-TW: 文件 → 檔案", i18n.t('文件') === '檔案', i18n.t('文件'));
  check("zh-TW: 设备 → 裝置", i18n.t('设备') === '裝置', i18n.t('设备'));
  check("zh-TW: 界面语言 → 介面語言", i18n.t('界面语言') === '介面語言', i18n.t('界面语言'));
  const sub = i18n.t('{brand} v{version} · 局域网文件共享', { brand: 'OrbDrop', version: '1.2.3' });
  check('zh-TW 占位符替换', sub === 'OrbDrop v1.2.3 · 區域網路檔案分享', sub);
  const plural = i18n.t('{n} 条未读', { n: 3 });
  check('zh-TW 复数 key 使用普通字符串', plural === '3 則未讀', plural);

  i18n.setLanguagePreference('zh-CN');
  check('zh-CN 保持 msgid 原文', i18n.t('设置') === '设置', i18n.t('设置'));
  i18n.setLanguagePreference('en');
  check('en 译文正常', i18n.t('设置') === 'Settings', i18n.t('设置'));
} finally {
  await server.close();
}

// 非源语言缺词回退：用 Vite 插件把 zh-TW 词典替换成只有一条译文的桩，
// 验证缺词时回退英文而不是显示简体中文原文，英文也没有时才回退 msgid。
const partialTwPlugin = {
  name: 'partial-zh-tw-catalog',
  enforce: 'pre',
  resolveId(source) {
    const match = source.replace(/\\/g, '/').match(/(?:^|\/)locales\/zh-TW\/([\w-]+)\.json$/);
    if (!match) return null;
    return `\0partial-zh-tw:${match[1]}`;
  },
  load(id) {
    if (!id.startsWith('\0partial-zh-tw:')) return null;
    const name = id.slice('\0partial-zh-tw:'.length);
    if (name === 'meta') return 'export default { "label": "繁體中文", "order": 2 };';
    if (name === 'common') return 'export default { "设置": "設定" };';
    return 'export default {};';
  },
};
server = await createServer({ ...baseConfig, plugins: [partialTwPlugin] });
try {
  const i18n = await server.ssrLoadModule('/src/lib/i18n.svelte.ts');
  i18n.setLanguagePreference('zh-TW');
  check('缺词测试：已有译文仍生效', i18n.t('设置') === '設定', i18n.t('设置'));
  check('zh-TW 缺词回退英文', i18n.t('取消') === 'Cancel', i18n.t('取消'));
  check('英文也没有时回退 msgid', i18n.t('不存在的测试键') === '不存在的测试键', i18n.t('不存在的测试键'));
  check(
    '回退英文时占位符照常替换',
    i18n.t('版本 v{version}', { version: '9.9' }) === 'Version 9.9',
    i18n.t('版本 v{version}', { version: '9.9' }),
  );
} finally {
  await server.close();
}

if (failures > 0) {
  console.error(`\nFAIL：${failures} 项检查失败`);
  process.exit(1);
}
console.log('\nPASS：多语言与繁體中文检查全部通过');
