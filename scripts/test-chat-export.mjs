#!/usr/bin/env node
// 单会话导出前端纯函数的回归测试：会话目标、文件名净化、保存路径扩展名/格式推断。
// 跑法：node scripts/test-chat-export.mjs（`npm test` 自动发现并运行）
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

try {
  const { chatExportFileName, exportFileStem, exportTargetOf, normalizeChatExportPath } =
    await server.ssrLoadModule('/src/lib/chatExport.ts');

  // ── 会话目标 ────────────────────────────────────────────────────────────
  check(
    '一对一：取第一个参与者 id',
    JSON.stringify(exportTargetOf({ mode: 'direct', id: '', participants: ['peer-a'] })) ===
      JSON.stringify({ mode: 'direct', id: 'peer-a' }),
  );
  check(
    '群发：用名单 id',
    JSON.stringify(exportTargetOf({ mode: 'broadcast', id: 'batch-1', participants: ['a', 'b'] })) ===
      JSON.stringify({ mode: 'broadcast', id: 'batch-1' }),
  );
  check(
    '群聊：用群 id',
    JSON.stringify(exportTargetOf({ mode: 'group', id: 'g1', participants: [] })) ===
      JSON.stringify({ mode: 'group', id: 'g1' }),
  );
  check('空会话 / 未知模式返回 null', exportTargetOf(null) === null && exportTargetOf({ mode: 'x', id: '1', participants: ['a'] }) === null);
  check('一对一缺参与者返回 null', exportTargetOf({ mode: 'direct', id: '', participants: [] }) === null);

  // ── 文件名净化 ──────────────────────────────────────────────────────────
  const stem = exportFileStem('  ../a/b:c*?"<>|\u0007  ');
  check(
    '非法字符与路径分隔符被替换',
    !/[\\/:*?"<>|\u0000-\u001f\u007f]/.test(stem) || stem.includes('_'),
    stem,
  );
  check('不会残留路径分隔符/控制字符', !/[\\/:*?"<>|\u0000-\u001f\u007f]/.test(stem), stem);
  check('首尾空白与点号被去掉', exportFileStem('   .. 会议  ..  ').trim() === '会议', exportFileStem('   .. 会议  ..  '));
  check('空标题回落 chat-history', exportFileStem('   ...  ') === 'chat-history', exportFileStem('   ...  '));
  const longStem = exportFileStem('很长'.repeat(80));
  check('文件名主干最长 60 字符', [...longStem].length <= 60, String([...longStem].length));
  check('emoji 不按代理对切断', [...exportFileStem('😀'.repeat(80))].every((c) => c === '😀'));

  // ── 默认文件名 ──────────────────────────────────────────────────────────
  const fixed = new Date(2026, 11, 23, 10, 30, 0);
  check(
    'JSON 默认文件名含日期与扩展名',
    chatExportFileName('客厅/电脑', 'json', fixed) === 'OrbDrop-客厅_电脑-2026-12-23.json',
    chatExportFileName('客厅/电脑', 'json', fixed),
  );
  check(
    'HTML 默认文件名',
    chatExportFileName('', 'html', fixed) === 'OrbDrop-chat-history-2026-12-23.html',
    chatExportFileName('', 'html', fixed),
  );

  // ── 保存路径归一化 ──────────────────────────────────────────────────────
  const n1 = normalizeChatExportPath('C:\\Users\\me\\聊天.HTML');
  check('大写 .HTML 识别为 HTML 且路径不变', n1.format === 'html' && n1.path === 'C:\\Users\\me\\聊天.HTML', JSON.stringify(n1));
  const n2 = normalizeChatExportPath('/tmp/record.htm');
  check('.htm 识别为 HTML', n2.format === 'html' && n2.path === '/tmp/record.htm', JSON.stringify(n2));
  const n3 = normalizeChatExportPath('C:/out/x.json');
  check('.json 识别为 JSON', n3.format === 'json' && n3.path === 'C:/out/x.json', JSON.stringify(n3));
  const n4 = normalizeChatExportPath('C:/out/noext');
  check('无扩展名补 .json', n4.format === 'json' && n4.path === 'C:/out/noext.json', JSON.stringify(n4));
  const n5 = normalizeChatExportPath('C:/out/notes.txt');
  check('未知扩展名按 JSON 且不改名', n5.format === 'json' && n5.path === 'C:/out/notes.txt', JSON.stringify(n5));
  const n6 = normalizeChatExportPath('C:/out/.hidden');
  check('点开头无扩展名补 .json', n6.format === 'json' && n6.path === 'C:/out/.hidden.json', JSON.stringify(n6));
  const n7 = normalizeChatExportPath('   ');
  check('空路径不崩', n7.path === '' && n7.format === 'json', JSON.stringify(n7));
} finally {
  await server.close();
}

if (failures > 0) {
  console.error(`\n单会话导出前端纯函数测试 ${failures} 项失败`);
  process.exit(1);
}
console.log('\n单会话导出前端纯函数测试全部通过');
