#!/usr/bin/env node
/**
 * 前端回归统一入口（`npm test`，CI 也走这一条）。
 *
 * 顺序：
 *   1. scripts/test-snapshot-order.mjs（会话快照新旧顺序）
 *   2. scripts/test-search.mjs（聊天记录搜索纯函数）
 *   3. scripts/ 下其余所有 test-*.mjs（按文件名排序；已跑过的跳过）
 *
 * 每个脚本单独起一个 Node 进程（顺序执行，互不共享模块状态），任一非零即最终退出 1；
 * 不因前面失败而跳过后面的脚本，便于一次看到全部失败项。新增 `scripts/test-*.mjs`
 * 自动纳入，不需要改这里。
 */
import { spawnSync } from 'node:child_process';
import { existsSync, readdirSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const scriptsDir = join(root, 'scripts');

const required = ['test-snapshot-order.mjs', 'test-search.mjs'];
const discovered = existsSync(scriptsDir)
  ? readdirSync(scriptsDir)
      .filter((name) => /^test-.*\.mjs$/.test(name))
      .sort()
  : [];
const ordered = [...new Set([...required, ...discovered])];

for (const name of required) {
  if (!existsSync(join(scriptsDir, name))) {
    console.error(`缺少测试脚本：scripts/${name}`);
    process.exit(1);
  }
}

let failed = 0;
for (const name of ordered) {
  const script = join(scriptsDir, name);
  console.log(`\n=== ${name} ===`);
  const started = Date.now();
  const result = spawnSync(process.execPath, [script], {
    cwd: root,
    stdio: 'inherit',
    env: process.env,
  });
  const seconds = ((Date.now() - started) / 1000).toFixed(1);
  if (result.error) {
    failed += 1;
    console.error(`FAIL  ${name}（${seconds}s）：${result.error.message}`);
  } else if (result.status !== 0) {
    failed += 1;
    console.error(`FAIL  ${name}（${seconds}s）：退出码 ${result.status ?? result.signal}`);
  } else {
    console.log(`PASS  ${name}（${seconds}s）`);
  }
}

if (failed > 0) {
  console.error(`\n前端测试 ${failed}/${ordered.length} 项失败`);
  process.exit(1);
}
console.log(`\n前端测试全部通过（${ordered.length} 个脚本）`);
