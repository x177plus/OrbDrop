#!/usr/bin/env node
// 中英文应用显示名的回归测试：
//   - 简体中文界面 / Android zh-rCN / macOS zh-Hans 显示 `OrbDrop 遨桌`
//   - 英文与其他语言仍显示 `OrbDrop`
//   - 打包身份（productName）保持 `OrbDrop`，不能为了本地化显示名去改它
// 跑法：node scripts/test-brand-name.mjs（`npm test` 自动发现并运行）
import { readFileSync } from 'node:fs';
import { createServer } from 'vite';

const server = await createServer({
  configFile: 'vite.config.js',
  server: { middlewareMode: true },
  appType: 'custom',
  logLevel: 'error',
});

let failures = 0;
const check = (name, ok, detail = '') => {
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${ok || !detail ? '' : ` —— ${detail}`}`);
  if (!ok) failures += 1;
};

const read = (path) => readFileSync(path, 'utf8');

try {
  const i18n = await server.ssrLoadModule('/src/lib/i18n.svelte.ts');
  const currentVersion = JSON.parse(read('src-tauri/tauri.conf.json')).version;

  i18n.setLanguagePreference('zh-CN');
  check('中文界面显示名 = OrbDrop 遨桌', i18n.appBrandName() === 'OrbDrop 遨桌', i18n.appBrandName());
  const zhSub = i18n.t('{brand} v{version} · 局域网文件共享', {
    brand: i18n.appBrandName(),
    version: currentVersion,
  });
  check('中文设置副标题带中文名', zhSub === `OrbDrop 遨桌 v${currentVersion} · 局域网文件共享`, zhSub);

  i18n.setLanguagePreference('en');
  check('英文界面显示名 = OrbDrop', i18n.appBrandName() === 'OrbDrop', i18n.appBrandName());
  const enSub = i18n.t('{brand} v{version} · 局域网文件共享', {
    brand: i18n.appBrandName(),
    version: currentVersion,
  });
  check('英文设置副标题保持 OrbDrop', enSub === `OrbDrop v${currentVersion} · LAN file sharing`, enSub);

  // Android：默认（非中文）与 zh-rCN 资源分别对应 OrbDrop / OrbDrop 遨桌。
  const androidBase = read('src-tauri/gen/android/app/src/main/res/values/strings.xml');
  check(
    'Android 默认 app_name = OrbDrop',
    /<string name="app_name">"OrbDrop"<\/string>/.test(androidBase),
  );
  check(
    'Android 默认 main_activity_title = OrbDrop',
    /<string name="main_activity_title">"OrbDrop"<\/string>/.test(androidBase),
  );
  const androidZh = read('src-tauri/gen/android/app/src/main/res/values-zh-rCN/strings.xml');
  check(
    'Android 中文 app_name = OrbDrop 遨桌',
    /<string name="app_name">"OrbDrop 遨桌"<\/string>/.test(androidZh),
  );
  check(
    'Android 中文 main_activity_title = OrbDrop 遨桌',
    /<string name="main_activity_title">"OrbDrop 遨桌"<\/string>/.test(androidZh),
  );

  // macOS：Finder / 启动台通过 zh-Hans.lproj/InfoPlist.strings 取本地化显示名。
  const macStrings = read('src-tauri/infoplist/zh-Hans.lproj/InfoPlist.strings');
  check(
    'macOS zh-Hans CFBundleDisplayName = OrbDrop 遨桌',
    /CFBundleDisplayName\s*=\s*"OrbDrop 遨桌";/.test(macStrings),
  );
  check(
    'macOS zh-Hans CFBundleName = OrbDrop 遨桌',
    /CFBundleName\s*=\s*"OrbDrop 遨桌";/.test(macStrings),
  );
  const macConf = JSON.parse(read('src-tauri/tauri.macos.conf.json'));
  const macFiles = macConf?.bundle?.macOS?.files ?? {};
  check(
    'macOS 配置把 InfoPlist.strings 放进 Resources/zh-Hans.lproj',
    macFiles['Resources/zh-Hans.lproj/InfoPlist.strings'] ===
      './infoplist/zh-Hans.lproj/InfoPlist.strings',
    JSON.stringify(macFiles),
  );

  // 打包身份保持 OrbDrop：exe / .app / 更新路径都不能跟着本地化显示名走。
  const baseConf = JSON.parse(read('src-tauri/tauri.conf.json'));
  check('productName 仍为 OrbDrop', baseConf.productName === 'OrbDrop', baseConf.productName);
} finally {
  await server.close();
}

if (failures > 0) {
  console.error(`\nFAIL：${failures} 项检查失败`);
  process.exit(1);
}
console.log('\nPASS：品牌显示名检查全部通过');
