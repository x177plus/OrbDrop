#!/usr/bin/env node
// 托盘 tooltip 摘要纯函数的回归测试：未读预览（一对一/多会话/群聊/图片文件/长文折叠）、
// 群邀请、更新与待处理计数、空待办、英文文案。
// 跑法：node scripts/test-tray-summary.mjs（`npm test` 自动发现并运行）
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

const convo = (overrides = {}) => ({
  mode: 'direct',
  title: 'Alice',
  unread: 1,
  latest: { at: 100, kind: 'text', text: 'hi', sender: 'Alice' },
  ...overrides,
});

const input = (overrides = {}) => ({
  unreadTotal: 0,
  unreadConvos: [],
  pendingGroups: 0,
  notifCount: 0,
  updateVersion: null,
  ...overrides,
});

try {
  const { buildTraySummary, TRAY_SUMMARY_BODY_MAX_CHARS, truncateTrayBody } =
    await server.ssrLoadModule('/src/lib/traySummary.ts');
  const i18n = await server.ssrLoadModule('/src/lib/i18n.svelte.ts');

  i18n.setLanguagePreference('zh-CN');

  // ── 未读消息：一对一 ──────────────────────────────────────────────────
  check(
    '一对一未读：总数 + 发送者 + 正文',
    buildTraySummary(
      input({
        unreadTotal: 3,
        unreadConvos: [
          convo({
            unread: 3,
            latest: { at: 100, kind: 'text', text: '明天下午两点前给我', sender: 'Alice' },
          }),
        ],
      }),
    ) === '3 条未读 · Alice：明天下午两点前给我',
    buildTraySummary(
      input({
        unreadTotal: 3,
        unreadConvos: [
          convo({
            unread: 3,
            latest: { at: 100, kind: 'text', text: '明天下午两点前给我', sender: 'Alice' },
          }),
        ],
      }),
    ),
  );

  check(
    '多会话未读：取最新一条并在尾部标会话数',
    buildTraySummary(
      input({
        unreadTotal: 5,
        unreadConvos: [
          convo({
            title: 'Alice',
            unread: 2,
            latest: { at: 100, kind: 'text', text: '旧消息', sender: 'Alice' },
          }),
          convo({
            title: 'Bob',
            unread: 3,
            latest: { at: 200, kind: 'text', text: '最新', sender: 'Bob' },
          }),
        ],
      }),
    ) === '5 条未读 · Bob：最新 · 等 2 个会话',
    buildTraySummary(
      input({
        unreadTotal: 5,
        unreadConvos: [
          convo({
            title: 'Alice',
            unread: 2,
            latest: { at: 100, kind: 'text', text: '旧消息', sender: 'Alice' },
          }),
          convo({
            title: 'Bob',
            unread: 3,
            latest: { at: 200, kind: 'text', text: '最新', sender: 'Bob' },
          }),
        ],
      }),
    ),
  );

  // ── 未读消息：群聊 ────────────────────────────────────────────────────
  const groupInput = input({
    unreadTotal: 3,
    unreadConvos: [
      {
        mode: 'group',
        title: '设计评审群',
        unread: 3,
        latest: { at: 100, kind: 'text', text: '这个方案可以', sender: '张三' },
      },
    ],
  });
  check(
    '群聊未读：群名 + 发送者 + 正文',
    buildTraySummary(groupInput) === '3 条未读 · 设计评审群 · 张三：这个方案可以',
    buildTraySummary(groupInput),
  );

  check(
    '无名群聊：体现发送者',
    buildTraySummary(
      input({
        unreadTotal: 1,
        unreadConvos: [
          {
            mode: 'group',
            title: '',
            unread: 1,
            latest: { at: 1, kind: 'text', text: '收到', sender: '李四' },
          },
        ],
      }),
    ) === '1 条未读 · 李四：收到',
  );

  check(
    '群聊发送者缺失时回落到群名',
    buildTraySummary(
      input({
        unreadTotal: 1,
        unreadConvos: [
          {
            mode: 'group',
            title: '项目群',
            unread: 1,
            latest: { at: 1, kind: 'text', text: '在吗', sender: '' },
          },
        ],
      }),
    ) === '1 条未读 · 项目群：在吗',
  );

  // ── 无正文（图片 / 文件）与正文清洗 ──────────────────────────────────
  check(
    '图片消息无正文 → [图片]',
    buildTraySummary(
      input({
        unreadTotal: 1,
        unreadConvos: [
          convo({ latest: { at: 1, kind: 'image', text: '', sender: 'Alice' } }),
        ],
      }),
    ) === '1 条未读 · Alice：[图片]',
  );
  check(
    '文件消息无正文 → [文件]',
    buildTraySummary(
      input({
        unreadTotal: 2,
        unreadConvos: [
          convo({
            unread: 2,
            latest: { at: 1, kind: 'file', text: '', sender: 'Alice' },
          }),
        ],
      }),
    ) === '2 条未读 · Alice：[文件]',
  );
  check(
    '空文本消息 → [消息]',
    buildTraySummary(
      input({
        unreadTotal: 1,
        unreadConvos: [
          convo({ latest: { at: 1, kind: 'text', text: ' \n\t ', sender: 'Alice' } }),
        ],
      }),
    ) === '1 条未读 · Alice：[消息]',
  );

  const multiline = buildTraySummary(
    input({
      unreadTotal: 1,
      unreadConvos: [
        convo({
          latest: { at: 1, kind: 'text', text: '  第一行\r\n\r\n第二行\t第三行  ', sender: 'Alice' },
        }),
      ],
    }),
  );
  check(
    '多行/连续空白折叠为单行',
    multiline === '1 条未读 · Alice：第一行 第二行 第三行',
    multiline,
  );

  const longText = '长'.repeat(TRAY_SUMMARY_BODY_MAX_CHARS + 8);
  const longSummary = buildTraySummary(
    input({
      unreadTotal: 1,
      unreadConvos: [convo({ latest: { at: 1, kind: 'text', text: longText, sender: 'Alice' } })],
    }),
  );
  const expectedLong = `1 条未读 · Alice：${'长'.repeat(TRAY_SUMMARY_BODY_MAX_CHARS)}…`;
  check('超长正文按字符截断约 30 字加 …', longSummary === expectedLong, longSummary);
  check(
    'truncateTrayBody 不切坏 emoji',
    truncateTrayBody('😀'.repeat(40)) === `${'😀'.repeat(TRAY_SUMMARY_BODY_MAX_CHARS)}…`,
  );

  check(
    '未读但没有具体消息时回落到总数',
    buildTraySummary(
      input({ unreadTotal: 4, unreadConvos: [convo({ unread: 4, latest: null })] }),
    ) === '4 条未读',
  );

  // ── 群邀请 / 更新 / 待处理 / 空 ──────────────────────────────────────
  check(
    '仅群邀请',
    buildTraySummary(input({ pendingGroups: 2 })) === '2 个群邀请待处理',
    buildTraySummary(input({ pendingGroups: 2 })),
  );
  check(
    '未读优先于群邀请',
    buildTraySummary(
      input({
        unreadTotal: 1,
        pendingGroups: 2,
        unreadConvos: [convo({ latest: { at: 1, kind: 'text', text: 'hi', sender: 'Alice' } })],
      }),
    ) === '1 条未读 · Alice：hi',
  );
  check(
    '能拿到新版本号时优先显示版本',
    buildTraySummary(input({ notifCount: 3, updateVersion: 'v0.4.1' })) === '有新版本 0.4.1',
    buildTraySummary(input({ notifCount: 3, updateVersion: 'v0.4.1' })),
  );
  check(
    '其他通知待办汇总为 N 项待处理',
    buildTraySummary(input({ notifCount: 3 })) === '3 项待处理',
    buildTraySummary(input({ notifCount: 3 })),
  );
  check('无任何待办返回空串', buildTraySummary(input()) === '');

  // ── 英文文案 ──────────────────────────────────────────────────────────
  i18n.setLanguagePreference('en');
  check(
    '英文一对一未读',
    buildTraySummary(
      input({
        unreadTotal: 3,
        unreadConvos: [
          convo({
            unread: 3,
            latest: { at: 100, kind: 'text', text: 'See you at 2pm', sender: 'Alice' },
          }),
        ],
      }),
    ) === '3 unread · Alice: See you at 2pm',
    buildTraySummary(
      input({
        unreadTotal: 3,
        unreadConvos: [
          convo({
            unread: 3,
            latest: { at: 100, kind: 'text', text: 'See you at 2pm', sender: 'Alice' },
          }),
        ],
      }),
    ),
  );
  check(
    '英文群聊未读',
    buildTraySummary(
      input({
        unreadTotal: 2,
        unreadConvos: [
          {
            mode: 'group',
            title: 'Design review',
            unread: 2,
            latest: { at: 100, kind: 'text', text: 'LGTM', sender: 'Zhang San' },
          },
        ],
      }),
    ) === '2 unread · Design review · Zhang San: LGTM',
  );
  check(
    '英文多会话尾标',
    buildTraySummary(
      input({
        unreadTotal: 5,
        unreadConvos: [
          convo({ title: 'Alice', unread: 2, latest: { at: 1, kind: 'text', text: 'a', sender: 'Alice' } }),
          convo({ title: 'Bob', unread: 3, latest: { at: 2, kind: 'text', text: 'b', sender: 'Bob' } }),
        ],
      }),
    ) === '5 unread · Bob: b · 2 chats in total',
  );
  check(
    '英文图片与文件标签',
    buildTraySummary(
      input({
        unreadTotal: 1,
        unreadConvos: [convo({ latest: { at: 1, kind: 'image', text: '', sender: 'Alice' } })],
      }),
    ) === '1 unread · Alice: [Image]' &&
      buildTraySummary(
        input({
          unreadTotal: 1,
          unreadConvos: [convo({ latest: { at: 1, kind: 'file', text: '', sender: 'Alice' } })],
        }),
      ) === '1 unread · Alice: [File]',
  );
  check(
    '英文群邀请（单复数）',
    buildTraySummary(input({ pendingGroups: 1 })) === '1 group invitation pending' &&
      buildTraySummary(input({ pendingGroups: 2 })) === '2 group invitations pending',
  );
  check(
    '英文更新与待处理',
    buildTraySummary(input({ notifCount: 1, updateVersion: '0.4.1' })) ===
      'Version 0.4.1 available' &&
      buildTraySummary(input({ notifCount: 1 })) === '1 item pending' &&
      buildTraySummary(input({ notifCount: 3 })) === '3 items pending',
  );
  i18n.setLanguagePreference('zh-CN');
} catch (e) {
  failures += 1;
  console.error(e);
} finally {
  await server.close();
}

if (failures > 0) {
  console.error(`\n✖ ${failures} 项失败`);
  process.exit(1);
}
console.log('\n✓ 托盘 tooltip 摘要测试全部通过');
