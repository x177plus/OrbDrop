#!/usr/bin/env node
// 托盘悬停卡片载荷纯函数的回归测试：未读会话（一对一/群聊/图片文件/长文截断/最多 3 条 +
// 还有 N 条）、群邀请、更新/待处理、空状态、优先级、convoKey、与单行 tooltip 摘要一致、
// 英文文案。跑法：node scripts/test-tray-card.mjs（`npm test` 自动发现并运行）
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
  key: 'dev:dev-a',
  time: '12:30',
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

const show = (value) => JSON.stringify(value);

try {
  const { buildTraySummary, buildTrayCard, TRAY_CARD_MAX_ITEMS, TRAY_SUMMARY_BODY_MAX_CHARS } =
    await server.ssrLoadModule('/src/lib/traySummary.ts');
  const i18n = await server.ssrLoadModule('/src/lib/i18n.svelte.ts');

  i18n.setLanguagePreference('zh-CN');

  // ── 空状态 / 优先级 ──────────────────────────────────────────────────
  check(
    '无任何待办：卡片 null 且单行摘要为空',
    buildTrayCard(input()) === null && buildTraySummary(input()) === '',
    show(buildTrayCard(input())),
  );

  check(
    '条目上限常量为 3',
    TRAY_CARD_MAX_ITEMS === 3 && TRAY_SUMMARY_BODY_MAX_CHARS === 30,
  );

  // ── 未读消息：一对一 ─────────────────────────────────────────────────
  const directInput = input({
    unreadTotal: 3,
    unreadConvos: [
      convo({
        unread: 3,
        key: 'dev:dev-a',
        time: '09:05',
        latest: { at: 500, kind: 'text', text: '明天下午两点前给我', sender: 'Alice' },
      }),
    ],
  });
  const direct = buildTrayCard(directInput);
  check(
    '一对一未读：标题/条目/会话键/时间/未读数/footer',
    direct !== null &&
      direct.title === '3 条未读' &&
      direct.count === 3 &&
      direct.footer === '点击打开 OrbDrop' &&
      direct.items.length === 1 &&
      direct.items[0].kind === 'direct' &&
      direct.items[0].convoKey === 'dev:dev-a' &&
      direct.items[0].name === 'Alice' &&
      direct.items[0].preview === '明天下午两点前给我' &&
      direct.items[0].time === '09:05' &&
      direct.items[0].unread === 3 &&
      direct.items[0].sender === undefined &&
      direct.items[0].badge === undefined &&
      direct.more === undefined &&
      direct.moreText === undefined,
    show(direct),
  );
  check(
    '一对一未读：标题是单行摘要的前缀、预览正文一致',
    buildTraySummary(directInput) === '3 条未读 · Alice：明天下午两点前给我' &&
      direct.title === '3 条未读' &&
      direct.items[0].preview === '明天下午两点前给我',
    buildTraySummary(directInput),
  );

  // ── 多条未读：排序 + 最多 3 条 + more / moreText ─────────────────────
  const manyConvos = [1, 2, 3, 4, 5].map((i) =>
    convo({
      title: `Peer${i}`,
      unread: i,
      key: `dev:p${i}`,
      time: `0${i}:00`,
      latest: { at: i * 100, kind: 'text', text: `msg ${i}`, sender: `Peer${i}` },
    }),
  );
  // 故意打乱输入顺序：卡片应按最新消息倒序。
  const manyInput = input({
    unreadTotal: 15,
    unreadConvos: [manyConvos[1], manyConvos[4], manyConvos[0], manyConvos[3], manyConvos[2]],
  });
  const many = buildTrayCard(manyInput);
  check(
    '多条未读：按最新消息倒序、最多 3 条、more/还有 N 条',
    many !== null &&
      many.title === '15 条未读' &&
      many.items.length === 3 &&
      many.items.map((it) => it.name).join(',') === 'Peer5,Peer4,Peer3' &&
      many.more === 2 &&
      many.moreText === '还有 2 条' &&
      many.count === 15,
    show(many),
  );
  check(
    '多条未读：单行摘要仍是总数 + 最新一条 + 会话数',
    buildTraySummary(manyInput) === '15 条未读 · Peer5：msg 5 · 等 5 个会话',
    buildTraySummary(manyInput),
  );

  // ── 群聊 / 图片 / 文件 / 空消息 / 长文 ───────────────────────────────
  const groupInput = input({
    unreadTotal: 4,
    unreadConvos: [
      {
        mode: 'group',
        title: '设计评审群',
        unread: 4,
        key: 'grp:g1',
        time: '18:20',
        latest: { at: 900, kind: 'text', text: '这个方案可以', sender: '张三' },
      },
    ],
  });
  const group = buildTrayCard(groupInput);
  check(
    '群聊未读：群名 + 发送者 + 群标签 + convoKey',
    group !== null &&
      group.title === '4 条未读' &&
      group.items[0].kind === 'group' &&
      group.items[0].name === '设计评审群' &&
      group.items[0].sender === '张三' &&
      group.items[0].badge === '群聊' &&
      group.items[0].convoKey === 'grp:g1' &&
      group.items[0].preview === '这个方案可以' &&
      group.items[0].time === '18:20' &&
      group.items[0].unread === 4,
    show(group),
  );
  check(
    '群聊未读：与单行摘要一致',
    buildTraySummary(groupInput) === '4 条未读 · 设计评审群 · 张三：这个方案可以',
    buildTraySummary(groupInput),
  );

  const unnamedGroup = buildTrayCard(
    input({
      unreadTotal: 1,
      unreadConvos: [
        {
          mode: 'group',
          title: '',
          unread: 1,
          key: 'grp:g2',
          latest: { at: 1, kind: 'text', text: '收到', sender: '李四' },
        },
      ],
    }),
  );
  check(
    '无名群聊：名称回落发送者、不重复 sender',
    unnamedGroup !== null &&
      unnamedGroup.items[0].name === '李四' &&
      unnamedGroup.items[0].sender === undefined &&
      unnamedGroup.items[0].badge === '群聊',
    show(unnamedGroup),
  );

  const media = buildTrayCard(
    input({
      unreadTotal: 3,
      unreadConvos: [
        convo({ key: 'dev:a', latest: { at: 300, kind: 'image', text: '', sender: 'Alice' } }),
        convo({
          title: 'Bob',
          key: 'dev:b',
          latest: { at: 200, kind: 'file', text: '', sender: 'Bob' },
        }),
        convo({
          title: 'Carol',
          key: 'dev:c',
          latest: { at: 100, kind: 'text', text: ' \n\t ', sender: 'Carol' },
        }),
      ],
    }),
  );
  check(
    '图片/文件/空消息预览标签',
    media !== null &&
      media.items[0].preview === '[图片]' &&
      media.items[1].preview === '[文件]' &&
      media.items[2].preview === '[消息]',
    show(media),
  );

  const longText = '长'.repeat(TRAY_SUMMARY_BODY_MAX_CHARS + 8);
  const longCard = buildTrayCard(
    input({
      unreadTotal: 1,
      unreadConvos: [
        convo({ latest: { at: 1, kind: 'text', text: longText, sender: 'Alice' } }),
      ],
    }),
  );
  const expectedLong = `${'长'.repeat(TRAY_SUMMARY_BODY_MAX_CHARS)}…`;
  check(
    '长文预览按字符截断约 30 字加 …，且与单行摘要一致',
    longCard !== null &&
      longCard.items[0].preview === expectedLong &&
      buildTraySummary(
        input({
          unreadTotal: 1,
          unreadConvos: [
            convo({ latest: { at: 1, kind: 'text', text: longText, sender: 'Alice' } }),
          ],
        }),
      ) === `1 条未读 · Alice：${expectedLong}`,
    longCard?.items[0].preview,
  );

  // ── 群邀请 ──────────────────────────────────────────────────────────
  const inviteInput = input({
    pendingGroups: 2,
    pendingInvites: [
      { id: 'g1', name: '周末爬山群', fromName: 'Alice-PC', at: 100, buffered: 0 },
      { id: 'g2', name: '项目群', fromName: 'Bob-Phone', at: 200, buffered: 3 },
    ],
  });
  const invites = buildTrayCard(inviteInput);
  check(
    '群邀请：标题/条目/发送者/已缓存消息数/时间倒序',
    invites !== null &&
      invites.title === '2 个群邀请待处理' &&
      invites.count === 2 &&
      invites.footer === '点击打开 OrbDrop' &&
      invites.items.length === 2 &&
      invites.items[0].kind === 'invite' &&
      invites.items[0].name === '项目群' &&
      invites.items[0].sender === 'Bob-Phone' &&
      invites.items[0].badge === '邀请' &&
      invites.items[0].preview === '已有 3 条消息在等你' &&
      invites.items[0].convoKey === undefined &&
      invites.items[1].name === '周末爬山群' &&
      invites.items[1].preview === '邀请你加入群聊' &&
      invites.more === undefined,
    show(invites),
  );
  check(
    '群邀请：标题与单行摘要一致',
    buildTraySummary(inviteInput) === invites.title,
    buildTraySummary(inviteInput),
  );

  const inviteFallback = buildTrayCard(input({ pendingGroups: 2 }));
  check(
    '群邀请：没有明细时回退成一条汇总项',
    inviteFallback !== null &&
      inviteFallback.title === '2 个群邀请待处理' &&
      inviteFallback.items.length === 1 &&
      inviteFallback.items[0].kind === 'invite' &&
      inviteFallback.items[0].name === '2 个群邀请待处理' &&
      inviteFallback.items[0].preview === '点击打开 OrbDrop 处理',
    show(inviteFallback),
  );

  const manyInvites = buildTrayCard(
    input({
      pendingGroups: 4,
      pendingInvites: [1, 2, 3, 4].map((i) => ({
        id: `g${i}`,
        name: `群${i}`,
        fromName: `Peer${i}`,
        at: i,
        buffered: 0,
      })),
    }),
  );
  check(
    '群邀请超过 3 条：截断并显示还有 1 条',
    manyInvites !== null &&
      manyInvites.items.length === 3 &&
      manyInvites.more === 1 &&
      manyInvites.moreText === '还有 1 条',
    show(manyInvites),
  );

  // ── 更新 / 其他待处理 ───────────────────────────────────────────────
  const updateInput = input({ notifCount: 2, updateVersion: 'v0.4.1' });
  const update = buildTrayCard(updateInput);
  check(
    '更新：标题版本号去掉 v，条目列出更新 + 其余待处理',
    update !== null &&
      update.title === '有新版本 0.4.1' &&
      update.count === 2 &&
      update.items.length === 2 &&
      update.items[0].kind === 'notice' &&
      update.items[0].name === '有新版本 0.4.1' &&
      update.items[0].preview === '点击打开 OrbDrop 查看并更新' &&
      update.items[1].kind === 'notice' &&
      update.items[1].name === '1 项待处理' &&
      update.items[1].preview === '有待处理的通知或传输',
    show(update),
  );
  check(
    '更新：标题与单行摘要一致',
    buildTraySummary(updateInput) === '有新版本 0.4.1' && update.title === buildTraySummary(updateInput),
    buildTraySummary(updateInput),
  );

  const noticesInput = input({ notifCount: 3 });
  const notices = buildTrayCard(noticesInput);
  check(
    '其他待处理：N 项待处理 + 汇总条目',
    notices !== null &&
      notices.title === '3 项待处理' &&
      notices.count === 3 &&
      notices.items.length === 1 &&
      notices.items[0].kind === 'notice' &&
      notices.items[0].name === '3 项待处理' &&
      notices.items[0].preview === '有待处理的通知或传输' &&
      buildTraySummary(noticesInput) === notices.title,
    show(notices),
  );

  // ── 优先级：未读 > 群邀请 > 更新/待处理 ─────────────────────────────
  const priorityInput = input({
    unreadTotal: 1,
    unreadConvos: [convo({ unread: 1, key: 'dev:a' })],
    pendingGroups: 2,
    pendingInvites: [{ id: 'g', name: '群', fromName: 'A', at: 1 }],
    notifCount: 3,
    updateVersion: '0.5.0',
  });
  const priority = buildTrayCard(priorityInput);
  check(
    '优先级：未读压过群邀请与更新',
    priority !== null &&
      priority.title === '1 条未读' &&
      priority.items.length === 1 &&
      priority.items[0].kind === 'direct' &&
      buildTraySummary(priorityInput).startsWith(priority.title),
    show(priority),
  );

  // 每个非空输入：卡片标题必须是单行摘要的前缀（未读时摘要 = 标题 + 最新预览 + 会话数）。
  const consistencyInputs = [directInput, manyInput, groupInput, inviteInput, updateInput, noticesInput];
  check(
    '卡片标题与单行摘要一致（所有非空分支）',
    consistencyInputs.every((it) => {
      const card = buildTrayCard(it);
      const summary = buildTraySummary(it);
      return card !== null && summary.startsWith(card.title);
    }),
  );

  // ── 英文文案 ────────────────────────────────────────────────────────
  i18n.setLanguagePreference('en');
  const enDirect = buildTrayCard(directInput);
  check(
    '英文一对一：标题/条目/footer',
    enDirect !== null &&
      enDirect.title === '3 unread' &&
      enDirect.footer === 'Click to open OrbDrop' &&
      enDirect.items[0].name === 'Alice' &&
      enDirect.items[0].preview === '明天下午两点前给我' &&
      enDirect.count === 3,
    show(enDirect),
  );
  const enMany = buildTrayCard(manyInput);
  check(
    '英文多条未读：more 文案',
    enMany !== null && enMany.title === '15 unread' && enMany.more === 2 && enMany.moreText === '2 more',
    show(enMany),
  );
  const enGroup = buildTrayCard(groupInput);
  check(
    '英文群聊：群标签',
    enGroup !== null &&
      enGroup.items[0].badge === 'Group chat' &&
      enGroup.items[0].name === '设计评审群' &&
      enGroup.items[0].sender === '张三',
    show(enGroup),
  );
  const enInvites = buildTrayCard(inviteInput);
  check(
    '英文群邀请：标题/发送者/预览/徽标',
    enInvites !== null &&
      enInvites.title === '2 group invitations pending' &&
      enInvites.items[0].badge === 'Invite' &&
      enInvites.items[0].preview === '3 messages waiting for you' &&
      enInvites.items[1].preview === 'invited you to join a group chat',
    show(enInvites),
  );
  const enUpdate = buildTrayCard(updateInput);
  check(
    '英文更新：标题/条目',
    enUpdate !== null &&
      enUpdate.title === 'Version 0.4.1 available' &&
      enUpdate.items[0].name === 'Version 0.4.1 available' &&
      enUpdate.items[0].preview === 'Click to open OrbDrop to view and update' &&
      enUpdate.items[1].name === '1 item pending' &&
      enUpdate.items[1].preview === 'Pending notifications or transfers',
    show(enUpdate),
  );
  const enNotices = buildTrayCard(noticesInput);
  check(
    '英文待处理：标题与预览',
    enNotices !== null &&
      enNotices.title === '3 items pending' &&
      enNotices.items[0].name === '3 items pending' &&
      enNotices.items[0].preview === 'Pending notifications or transfers',
    show(enNotices),
  );
  check(
    '英文单行摘要仍与卡片标题前缀一致',
    buildTraySummary(directInput).startsWith(enDirect.title) &&
      buildTraySummary(inviteInput) === enInvites.title &&
      buildTraySummary(updateInput) === enUpdate.title,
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
console.log('\n✓ 托盘悬停卡片载荷测试全部通过');
