#!/usr/bin/env node
// 应用显示名的回归测试（B 方案）：
//   - 桌面端与中英文应用内界面统一显示 `OrbDrop`
//   - Android zh-rCN 系统应用标签保留 `OrbDrop 遨桌`（供系统语音与 DroidCue 识别「遨桌」）
//   - macOS zh-Hans 也显示 `OrbDrop`；打包身份（productName）保持 `OrbDrop`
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
  check('中文界面显示名 = OrbDrop', i18n.appBrandName() === 'OrbDrop', i18n.appBrandName());
  const zhSub = i18n.t('{brand} v{version} · 局域网文件共享', {
    brand: i18n.appBrandName(),
    version: currentVersion,
  });
  check('中文设置副标题 = OrbDrop', zhSub === `OrbDrop v${currentVersion} · 局域网文件共享`, zhSub);

  i18n.setLanguagePreference('en');
  check('英文界面显示名 = OrbDrop', i18n.appBrandName() === 'OrbDrop', i18n.appBrandName());
  const enSub = i18n.t('{brand} v{version} · 局域网文件共享', {
    brand: i18n.appBrandName(),
    version: currentVersion,
  });
  check('英文设置副标题保持 OrbDrop', enSub === `OrbDrop v${currentVersion} · LAN file sharing`, enSub);

  // Android：默认（非中文）与 zh-rCN 资源分别对应 OrbDrop / OrbDrop 遨桌；
  // 中文系统标签保留「遨桌」，供系统语音助手与 DroidCue 的 launch_app 识别。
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
  const androidZhTw = read('src-tauri/gen/android/app/src/main/res/values-zh-rTW/strings.xml');
  check(
    'Android 繁體中文 app_name = OrbDrop',
    /<string name="app_name">"OrbDrop"<\/string>/.test(androidZhTw),
  );
  check(
    'Android 繁體中文 main_activity_title = OrbDrop',
    /<string name="main_activity_title">"OrbDrop"<\/string>/.test(androidZhTw),
  );

  // macOS：Finder / 启动台通过 zh-Hans.lproj/InfoPlist.strings 取本地化显示名；桌面端统一 OrbDrop。
  const macStrings = read('src-tauri/infoplist/zh-Hans.lproj/InfoPlist.strings');
  check(
    'macOS zh-Hans CFBundleDisplayName = OrbDrop',
    /CFBundleDisplayName\s*=\s*"OrbDrop";/.test(macStrings),
  );
  check(
    'macOS zh-Hans CFBundleName = OrbDrop',
    /CFBundleName\s*=\s*"OrbDrop";/.test(macStrings),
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
