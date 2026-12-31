#!/usr/bin/env node
// 共享项回收站（快照）前端回归：
//   - 回收站纯函数：共享项分组（含已移除共享项）、条目名、用量汇总、能否恢复、保留天数/操作标签
//   - 多语言：en / zh-TW 新文案与复数形态、占位符替换
//   - 桌面/移动入口与确认流程的结构检查：回收站弹窗、历史版本入口、设置项、恢复冲突确认、
//     对端界面不出现回收站入口、命令只注册为本机 invoke（没有 HTTP/WebDAV 路由）
// 跑法：node scripts/test-share-trash.mjs（npm test 自动发现并运行）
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
const has = (path, needle) => read(path).includes(needle);

try {
  const helpers = await server.ssrLoadModule('/src/lib/shareTrash.ts');
  const i18n = await server.ssrLoadModule('/src/lib/i18n.svelte.ts');

  const item = (overrides = {}) => ({
    id: 'e1',
    shareId: 'share-1',
    shareName: '项目资料',
    shareRoot: 'C:/share',
    relPath: 'src/a.txt',
    isDir: false,
    size: 100,
    fileCount: 0,
    op: 'delete',
    source: 'local',
    actorId: 'me',
    actorName: '本机',
    createdAt: 1000,
    shareExists: true,
    shareAvailable: true,
    targetExists: false,
    payloadPath: 'C:/data/share-trash/entries/e1/file',
    ...overrides,
  });

  // ── 纯函数：分组 / 显示名 / 用量 / 可恢复性 ──────────────────────────
  const entries = [
    item({ id: 'e1', shareId: 's1', shareName: '甲', relPath: 'a.txt', size: 10 }),
    item({ id: 'e2', shareId: 's2', shareName: '乙', shareExists: false, shareAvailable: false, relPath: 'dir/b.txt', size: 20 }),
    item({ id: 'e3', shareId: 's1', shareName: '甲', relPath: 'c/d.txt', size: 30 }),
    item({ id: 'e4', shareId: 's2', shareName: '乙', shareExists: false, shareAvailable: false, relPath: '', size: 40, isDir: true, fileCount: 2 }),
  ];
  const groups = helpers.groupTrashEntries(entries);
  check(
    '按共享项分组：保持顺序、同共享项合并、已移除共享项也列出',
    groups.length === 2 &&
      groups[0].shareId === 's1' &&
      groups[0].entries.map((e) => e.id).join(',') === 'e1,e3' &&
      groups[1].shareId === 's2' &&
      groups[1].shareExists === false &&
      groups[1].entries.length === 2,
    JSON.stringify(groups.map((g) => [g.shareId, g.shareExists, g.entries.length])),
  );
  check(
    '条目名：文件/目录取最后一段；单文件共享项根退回共享项名',
    helpers.trashItemName(item({ relPath: 'src/a.txt' }), '共享项') === 'a.txt' &&
      helpers.trashItemName(item({ relPath: 'src/sub' }), '共享项') === 'sub' &&
      helpers.trashItemName(item({ relPath: '', shareName: '报告.pdf' }), '共享项') === '报告.pdf',
  );
  check(
    '可恢复性：共享项已移除/路径不可用 → false；可用 → true',
    helpers.canRestoreTrashItem(item({ shareAvailable: false })) === false &&
      helpers.canRestoreTrashItem(item({ shareAvailable: true })) === true,
  );
  const list = {
    entries,
    totalBytes: 100,
    totalCount: 4,
    shareBytes: 40,
    shareCount: 2,
    maxBytes: 1024,
    maxEntries: 200,
    retentionDays: 7,
    enabled: true,
  };
  const scoped = helpers.trashUsageTotals(list, 's1', entries);
  const global = helpers.trashUsageTotals(list, null, entries);
  check(
    '用量：单共享项取 shareBytes/shareCount，全局取 totalBytes/totalCount',
    scoped.count === 2 && scoped.bytes === 40 && global.count === 4 && global.bytes === 100,
    `${JSON.stringify(scoped)} / ${JSON.stringify(global)}`,
  );
  const fallback = helpers.trashUsageTotals(
    { ...list, shareBytes: null, shareCount: null },
    's1',
    entries.filter((e) => e.shareId === 's1'),
  );
  check(
    '用量：shareBytes/shareCount 缺省时按筛选出的条目兜底求和',
    fallback.count === 2 && fallback.bytes === 40,
    JSON.stringify(fallback),
  );

  // ── 多语言：新文案 en / zh-TW（含复数与占位符） ─────────────────────
  i18n.setLanguagePreference('zh-CN');
  check('zh-CN 源文案：保留天数/操作标签', helpers.trashRetentionText(0, i18n.t) === '永久保留' && helpers.trashRetentionText(7, i18n.t) === '保留 7 天');
  check('zh-CN 操作标签：delete/overwrite', helpers.trashOpLabel('delete', i18n.t) === '已删除' && helpers.trashOpLabel('overwrite', i18n.t) === '已覆盖');

  i18n.setLanguagePreference('en');
  check('en：共享项回收站 = Share recycle bin', i18n.t('共享项回收站') === 'Share recycle bin', i18n.t('共享项回收站'));
  check('en 占位符：回收站 ({n})…', i18n.t('回收站 ({n})…', { n: 3 }) === 'Recycle bin (3)…', i18n.t('回收站 ({n})…', { n: 3 }));
  check(
    'en 复数：文件夹 · {n} 个文件',
    i18n.t('文件夹 · {n} 个文件', { n: 1 }) === 'Folder · 1 file' &&
      i18n.t('文件夹 · {n} 个文件', { n: 2 }) === 'Folder · 2 files',
    i18n.t('文件夹 · {n} 个文件', { n: 2 }),
  );
  check(
    'en：冲突确认与恢复提示',
    i18n.t('原位置已存在同名文件「{name}」。继续恢复将覆盖它（覆盖前会再留一份快照）。', { name: 'a.txt' }).includes('a.txt') &&
      i18n.t('已恢复「{name}」', { name: 'a.txt' }) === 'Restored “a.txt”',
  );
  check('en：保留天数 0 = 永久', helpers.trashRetentionText(0, i18n.t) === 'Kept forever' && helpers.trashRetentionText(7, i18n.t) === 'Kept for 7 days');

  i18n.setLanguagePreference('zh-TW');
  check('zh-TW：共享项回收站', i18n.t('共享项回收站') === '共享項資源回收筒', i18n.t('共享项回收站'));
  check('zh-TW：已删除/已覆盖', helpers.trashOpLabel('delete', i18n.t) === '已刪除' && helpers.trashOpLabel('overwrite', i18n.t) === '已覆蓋');
  check('zh-TW 占位符：历史版本', i18n.t('已恢复「{name}」', { name: 'a.txt' }) === '已還原「a.txt」', i18n.t('已恢复「{name}」', { name: 'a.txt' }));

  // ── 结构检查：桌面端 ────────────────────────────────────────────────
  check('桌面：新弹窗组件存在且含恢复冲突再确认与清空/另存', 
    has('src/lib/components/ShareTrashDialog.svelte', 'ConfirmDialog') &&
    has('src/lib/components/ShareTrashDialog.svelte', 'restoreShareTrash(entry.id, true)') &&
    has('src/lib/components/ShareTrashDialog.svelte', 'exportShareTrash') &&
    has('src/lib/components/ShareTrashDialog.svelte', 'clearShareTrash'),
  );
  check('桌面：App 挂载回收站弹窗并接本机右键入口',
    has('src/App.svelte', 'ShareTrashDialog') &&
    has('src/App.svelte', 'onShareTrash={ctxState.kind === \'share\'') &&
    has('src/App.svelte', 'onShareVersions={ctxState.kind === \'share\'') &&
    has('src/App.svelte', 'probeShareTrash'),
  );
  check('桌面：ContextMenu 有「回收站 (N)…」与「历史版本…」；对端分支不画回收站/历史版本',
    has('src/lib/components/ContextMenu.svelte', "回收站 ({n})…") &&
    has('src/lib/components/ContextMenu.svelte', "历史版本…") &&
    !read('src/lib/components/ContextMenu.svelte').split("kind === 'peer'")[1].split("kind === 'share'")[0].includes('onShareTrash') &&
    !read('src/lib/components/ContextMenu.svelte').split("kind === 'peer'")[1].split("kind === 'share'")[0].includes('onShareVersions'),
  );
  check('桌面：设置页「共享项回收站」节（开关/容量/条数/保留天数/占用/查看全部/清空全部）',
    has('src/lib/components/SettingsPanel.svelte', 'shareTrashEnabled') &&
    has('src/lib/components/SettingsPanel.svelte', 'shareTrashMaxMb') &&
    has('src/lib/components/SettingsPanel.svelte', 'shareTrashMaxEntries') &&
    has('src/lib/components/SettingsPanel.svelte', 'shareTrashRetentionDays') &&
    has('src/lib/components/SettingsPanel.svelte', '查看全部…') &&
    has('src/lib/components/SettingsPanel.svelte', '清空全部'),
  );
  check('桌面：删除确认框带回收站提示（超过上限 / 将保留快照）',
    has('src/App.svelte', '文件超过回收站上限，不会保留快照。') &&
    has('src/App.svelte', '删除前会在共享项回收站保留一份快照，可在本机恢复。'),
  );

  // ── 结构检查：移动端 ────────────────────────────────────────────────
  check('移动：SheetHost 接入 ShareTrashSheet，store 有 shareTrash 底板类型',
    has('src/mobile/SheetHost.svelte', 'ShareTrashSheet') &&
    has('src/mobile/store.svelte.ts', 'kind: "shareTrash"'),
  );
  check('移动：ShareActionsSheet「回收站…」与 ShareEntryActionsSheet「历史版本…」',
    has('src/mobile/sheets/ShareActionsSheet.svelte', 'openTrash') &&
    has('src/mobile/sheets/ShareActionsSheet.svelte', '回收站…') &&
    has('src/mobile/sheets/ShareEntryActionsSheet.svelte', 'openVersions') &&
    has('src/mobile/sheets/ShareEntryActionsSheet.svelte', '历史版本…') &&
    has('src/mobile/sheets/ShareEntryActionsSheet.svelte', 'relPath: path'),
  );
  check('移动：ShareTrashSheet 含恢复冲突确认（overwrite=true）、另存通道（saveToPhone/zip）、删除/清空',
    has('src/mobile/sheets/ShareTrashSheet.svelte', 'restoreShareTrash(entry.id, true)') &&
    has('src/mobile/sheets/ShareTrashSheet.svelte', 'confirmAction') &&
    has('src/mobile/sheets/ShareTrashSheet.svelte', 'exportShareTrashZip') &&
    has('src/mobile/sheets/ShareTrashSheet.svelte', 'saveToPhone') &&
    has('src/mobile/sheets/ShareTrashSheet.svelte', 'clearShareTrash'),
  );
  check('移动：设置页有「共享项回收站」分组（开关/容量/条数/保留天数/占用/查看全部/清空全部）',
    has('src/mobile/tabs/SettingsTab.svelte', 'shareTrashEnabled') &&
    has('src/mobile/tabs/SettingsTab.svelte', 'shareTrashMaxMb') &&
    has('src/mobile/tabs/SettingsTab.svelte', 'shareTrashMaxEntries') &&
    has('src/mobile/tabs/SettingsTab.svelte', 'shareTrashRetentionDays') &&
    has('src/mobile/tabs/SettingsTab.svelte', '查看全部…') &&
    has('src/mobile/tabs/SettingsTab.svelte', '清空全部'),
  );
  check('移动：对端共享浏览操作表不出现回收站/历史版本入口',
    !has('src/mobile/sheets/BrowseEntryActionsSheet.svelte', 'shareTrash') &&
    !has('src/mobile/sheets/BrowseEntryActionsSheet.svelte', '历史版本'),
  );

  // ── 结构检查：更新记录 restored 标签 + 后端只走本机 invoke ────────────
  check('更新记录：桌面与移动都显示 restored（恢复）标签',
    has('src/lib/components/UpdateHistory.svelte', "kind === 'restored'") &&
    has('src/mobile/sheets/ShareHistorySheet.svelte', 'kind === "restored"'),
  );
  check('后端：回收站命令只在 lib.rs 注册，不进入 HTTP/WebDAV 路由',
    has('src-tauri/src/lib.rs', 'share_trash_list') &&
    has('src-tauri/src/lib.rs', 'share_trash_restore') &&
    has('src-tauri/src/lib.rs', 'share_trash_probe') &&
    !has('src-tauri/src/server/routes_dav.rs', 'share_trash_list') &&
    !has('src-tauri/src/server/mod.rs', '/trash'),
  );
} finally {
  await server.close();
}

if (failures > 0) {
  console.error(`\n共享项回收站前端测试 ${failures} 项失败`);
  process.exit(1);
}
console.log('\n共享项回收站前端测试全部通过');
