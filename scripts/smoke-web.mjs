#!/usr/bin/env node
/**
 * 真浏览器 mock 烟测（不下载浏览器内核，不引入第三方依赖）。
 *
 * 跑法：
 *   npm run test:smoke
 *   本机没有 Edge/Chrome 时用 ORBDROP_BROWSER 指定浏览器可执行文件路径。
 *
 * 做法：Vite 起桌面 / 移动两份 dev 页面，用 DevTools Protocol 驱动本机已有的
 * Edge/Chrome（headless），在页面脚本执行前注入一份 `window.__TAURI_INTERNALS__`
 * 假后端（只桩 IPC，不跑 Rust 后端、不发真实网络请求 / 文件传输）。
 *
 * 覆盖：
 * - 桌面 488px：展开主面板、会话列表、打开会话与消息、未读默认落底、跳到第一条未读、
 *   历史窗口边界与短会话不显示跳转入口、拼音（全拼/首字母）与命中字段提示、IME 组合保护、
 *   会话内查找聊天记录（范围提示 + 只显示文件传输记录）、跨会话全局搜索（按钮与 Ctrl+K）、
 *   模态层（文件选择框 / 大图）与 Ctrl+K / Ctrl+F 冲突、会话右键菜单；
 * - 移动 393px / 360px：会话列表、打开会话与消息、未读落底与跳转、全局搜索底板、
 *   会话操作底板、长按会话行弹出会话菜单，以及 360px 无横向溢出；
 * - 设备页搜索（方案 A）桌面 488px 与移动 393 / 360px：设备 ≤3 无图标/无输入框、≥4 默认只有
 *   图标、点开全宽搜索行并聚焦、按名称/备注/IP 过滤与计数、清除 ✕、无结果空态 + 清除搜索、
 *   Esc / 失焦收起规则、桌面 `/` 快捷键，以及页面与搜索行无横向溢出；
 * - 标题行 / 展开搜索行与下方内容间距（桌面 488px、移动 393 / 360px）：所有标题盒统一 46px/46u
 *   （上 18 + 文字行 18 + 下 10）；设备页、收件、本机、浏览、会话（含群邀请与空结果、空态）的关闭态
 *   文字行底距首内容 10/10u、图标底 7/7u，展开搜索行 32/32u 位于标题盒 y=11–43、中心对齐标题
 *   文字/图标中心线（27/27u）、相对 24px/24u 图标上下各多 4/4u；底距首内容 3/3u、2px 焦点环外
 *   1/1u；开合不重排、焦点环不压内容、无横向溢出。
 * - 标题标准（桌面 488px、移动 393 / 360px）：最近会话、设置「语言」「本机」、收件「已接收文件」
 *   （含无待接收）、本机「本机共享」、浏览「共享项」、设备「已发现设备」及其「无搜索图标（每页 3 条）」
 *   对照统一为同一标题盒（padding 上 18 / 下 10 / 盒高 46px·46u）：字体/字号 12px·12u、行高
 *   18px·18u、字重 600、字距 wide、muted 颜色；文字行顶距容器顶/上一可见区块 18px/18u、
 *   文字行底距首内容 10px/10u；设置页 sticky 吸顶（is-stuck + 阴影）正常、滚到底不遮挡内容、无横向溢出。
 * - 搜索框规范：桌面 488 / 移动 393·360 的五个行内搜索入口、单会话「查找聊天记录」弹窗/底板
 *   `.cs-input` 与移动 AppPickerSheet 搜索框均为 12px/12u 正文字体、32/32u 高、8/8u 圆角、
 *   上下 7 / 左 35 右 12（有 query 40；AppPickerSheet 左右 12）、清除 ✕ 视觉 28/28u 居中上下 2、
 *   触达 ≥44；输入框文字行中心与框中心/搜索行中心/标题文字中心一致（≤0.5px）。
 * - 搜索快捷键（桌面 488px、移动 393px）：Ctrl+F / ⌘F 搜索当前页面（会话/设备/文件三页签/聊天
 *   查找聊天记录/设置页回退）、低于阈值回退会话全局搜索、已展开再聚焦不收起、模态层不叠层、
 *   IME/重复/Shift/Alt/defaultPrevented 忽略，以及 Ctrl+K / ⌘K 仍打开全局会话行内搜索。
 *
 * 限制：假后端数据是固定的（见 mockData），不覆盖真实 Rust 命令的落盘 / 传输行为；
 * 真实后端与传输链路由 cargo test 和各自测试覆盖。
 */
import { spawn } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import net from 'node:net';
import { createServer as createViteServer } from 'vite';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

function findBrowser() {
  const env = process.env.ORBDROP_BROWSER;
  if (env && existsSync(env)) return env;
  const candidates = [
    'C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe',
    'C:/Program Files/Microsoft/Edge/Application/msedge.exe',
    'C:/Program Files/Google/Chrome/Application/chrome.exe',
    'C:/Program Files (x86)/Google/Chrome/Application/chrome.exe',
    '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
    '/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge',
    '/usr/bin/google-chrome',
    '/usr/bin/chromium',
    '/usr/bin/chromium-browser',
    '/usr/bin/microsoft-edge',
  ];
  return candidates.find((p) => existsSync(p)) ?? null;
}

function freePort() {
  return new Promise((resolvePort, reject) => {
    const srv = net.createServer();
    srv.unref();
    srv.on('error', reject);
    srv.listen(0, '127.0.0.1', () => {
      const port = srv.address().port;
      srv.close(() => resolvePort(port));
    });
  });
}

function makeMockDevice(id, name, ip, extra = {}) {
  return {
    id,
    name,
    ip,
    port: 3890,
    online: true,
    paired: true,
    transport: 'orbdrop',
    connected: false,
    verified: true,
    seen: true,
    relayVia: null,
    linkState: null,
    remark: null,
    autoConnect: false,
    paused: false,
    relay: null,
    ...extra,
  };
}

// 设备页搜索（方案 A）夹具：4 台正好踩在「≥4 才显示搜索图标」的阈值上；
// slice(0, 3) 用来验证「≤3 台无图标、无输入框」。
const DEVICE_SEARCH_FIXTURE = [
  makeMockDevice('dev-a', 'Alice-PC', '192.168.1.20', { connected: true, autoConnect: true }),
  makeMockDevice('dev-b', 'Bob-Phone', '192.168.1.30'),
  makeMockDevice('dev-c', 'Charlie-Tablet', '192.168.1.40', { remark: '会议室平板' }),
  makeMockDevice('dev-d', 'Dave-NAS', '192.168.1.50', { paired: false }),
];

// 文件页三页签搜索夹具：收件 / 本机共享 / 对端共享项默认各 4 条（正好踩 ≥4 阈值），
// 通过 options 覆盖成 slice(0, 3) 或带 2 条共享项的另一台设备验证 <4 对照。
const FILE_SEARCH_DEVICES = [
  makeMockDevice('dev-a', 'Alice-PC', '192.168.1.20', { connected: true, autoConnect: true }),
  makeMockDevice('dev-b', 'Bob-Phone', '192.168.1.30', { connected: true }),
];

// 会话页行内搜索的群邀请场景：验证搜索行展开/收起不移动群邀请、标题行、计数与下方会话列表。
const CONVO_SEARCH_INVITE_FIXTURE = [
  {
    id: 'grp-invite-smoke',
    name: '周末爬山群',
    from: 'dev-a',
    fromName: 'Alice-PC',
    members: [{ id: 'dev-a', name: 'Alice-PC' }],
    at: Date.now() - 60_000,
    buffered: 2,
  },
];

const FILE_INBOX_FIXTURE = [
  {
    name: '季度报告.pdf',
    path: 'C:\\Users\\u\\Downloads\\Alice-PC\\季度报告.pdf',
    isDir: false,
    size: 1258291,
    modified: 1760000000000,
    from: 'Alice-PC',
  },
  {
    name: '设计稿',
    path: 'C:\\Users\\u\\Downloads\\Bob-Phone\\设计稿',
    isDir: true,
    size: 0,
    modified: 1759999940000,
    from: 'Bob-Phone',
  },
  {
    name: '会议纪要.docx',
    path: 'C:\\Users\\u\\Downloads\\会议纪要.docx',
    isDir: false,
    size: 24000,
    modified: 1759999880000,
    from: '',
  },
  {
    name: '照片合集',
    path: 'C:\\Users\\u\\Downloads\\Charlie-Tablet\\照片合集',
    isDir: true,
    size: 0,
    modified: 1759999820000,
    from: 'Charlie-Tablet',
  },
];

const FILE_SHARES_FIXTURE = [
  {
    id: 'share-docs',
    name: '项目文档',
    path: 'C:\\Work\\项目文档',
    createdAt: '2026-01-01T10:00:00Z',
    broadcastEnabled: true,
    includeHidden: false,
    allowWriteBack: true,
    peerAccess: null,
    isDir: true,
    available: true,
    size: null,
    itemCount: 3,
    modified: '2026-01-01T10:00:00Z',
  },
  {
    id: 'share-photos',
    name: '旅行照片',
    path: 'C:\\Pictures\\旅行照片',
    createdAt: '2026-01-01T10:00:00Z',
    broadcastEnabled: false,
    includeHidden: false,
    allowWriteBack: true,
    peerAccess: null,
    isDir: true,
    available: true,
    size: null,
    itemCount: 5,
    modified: '2026-01-01T10:00:00Z',
  },
  {
    id: 'share-notes',
    name: 'notes.txt',
    path: 'C:\\Work\\notes.txt',
    createdAt: '2026-01-01T10:00:00Z',
    broadcastEnabled: true,
    includeHidden: false,
    allowWriteBack: true,
    peerAccess: null,
    isDir: false,
    available: true,
    size: 2048,
    itemCount: null,
    modified: '2026-01-01T10:00:00Z',
  },
  {
    id: 'share-video',
    name: '演示视频.mp4',
    path: 'C:\\Videos\\演示视频.mp4',
    createdAt: '2026-01-01T10:00:00Z',
    broadcastEnabled: false,
    includeHidden: false,
    allowWriteBack: true,
    peerAccess: null,
    isDir: false,
    available: true,
    size: 10485760,
    itemCount: null,
    modified: '2026-01-01T10:00:00Z',
  },
];

const FILE_PEER_SHARES_FIXTURE = {
  'dev-a': [
    {
      id: 'ps-docs',
      name: '公开资料',
      createdAt: '2026-01-01T10:00:00Z',
      isDir: true,
      available: true,
      size: null,
      itemCount: 2,
    },
    {
      id: 'ps-report',
      name: '季度报告.pdf',
      createdAt: '2026-01-01T10:00:00Z',
      isDir: false,
      available: true,
      size: 12345,
      itemCount: null,
    },
    {
      id: 'ps-music',
      name: '音乐',
      createdAt: '2026-01-01T10:00:00Z',
      isDir: true,
      available: true,
      size: null,
      itemCount: 2,
    },
    {
      id: 'ps-video',
      name: '演示视频.mp4',
      createdAt: '2026-01-01T10:00:00Z',
      isDir: false,
      available: true,
      size: 999999,
      itemCount: null,
    },
  ],
  'dev-b': [
    {
      id: 'ps-b1',
      name: 'Bob 的文档',
      createdAt: '2026-01-01T10:00:00Z',
      isDir: true,
      available: true,
      size: null,
      itemCount: 1,
    },
    {
      id: 'ps-b2',
      name: 'Bob-notes.txt',
      createdAt: '2026-01-01T10:00:00Z',
      isDir: false,
      available: true,
      size: 1024,
      itemCount: null,
    },
  ],
};

const FILE_PEER_TREES_FIXTURE = {
  'dev-a:ps-docs:': [
    { name: '子目录', isDir: true, size: 0, modified: '2026-01-02T10:00:00Z' },
    { name: 'readme.txt', isDir: false, size: 100, modified: '2026-01-02T11:00:00Z' },
    { name: 'media', isDir: true, size: 0, modified: '2026-01-02T12:00:00Z' },
  ],
  'dev-a:ps-docs:子目录': [
    { name: '深层说明.md', isDir: false, size: 2048, modified: '2026-01-03T10:00:00Z' },
  ],
  'dev-a:ps-docs:media': [
    { name: 'clips', isDir: true, size: 0, modified: '2026-01-03T11:00:00Z' },
  ],
  'dev-a:ps-docs:media/clips': [
    { name: 'demo.mp4', isDir: false, size: 5120, modified: '2026-01-03T12:00:00Z' },
  ],
};

// 收件嵌套夹具：桌面 fs_list 与移动 list_inbox_children 共用（按绝对路径索引）。
const FILE_INBOX_TREES_FIXTURE = {
  'C:\\Users\\u\\Downloads\\Bob-Phone\\设计稿': [
    {
      name: '2026',
      path: 'C:\\Users\\u\\Downloads\\Bob-Phone\\设计稿\\2026',
      isDir: true,
      size: 0,
      modified: 1759999930000,
    },
    {
      name: '草图.png',
      path: 'C:\\Users\\u\\Downloads\\Bob-Phone\\设计稿\\草图.png',
      isDir: false,
      size: 8192,
      modified: 1759999925000,
    },
  ],
  'C:\\Users\\u\\Downloads\\Bob-Phone\\设计稿\\2026': [
    {
      name: '年度预算.xlsx',
      path: 'C:\\Users\\u\\Downloads\\Bob-Phone\\设计稿\\2026\\年度预算.xlsx',
      isDir: false,
      size: 16384,
      modified: 1759999920000,
    },
    {
      name: '归档',
      path: 'C:\\Users\\u\\Downloads\\Bob-Phone\\设计稿\\2026\\归档',
      isDir: true,
      size: 0,
      modified: 1759999915000,
    },
  ],
  'C:\\Users\\u\\Downloads\\Bob-Phone\\设计稿\\2026\\归档': [
    {
      name: '报告-归档.pdf',
      path: 'C:\\Users\\u\\Downloads\\Bob-Phone\\设计稿\\2026\\归档\\报告-归档.pdf',
      isDir: false,
      size: 20480,
      modified: 1759999910000,
    },
  ],
};

// 本机共享嵌套夹具：按共享项 id →（共享项内相对路径 → 该层条目）索引。
// 桌面走 fetchTree（mockBootstrap 拦截 /tree HTTP），移动走 local_tree IPC。
const FILE_LOCAL_TREES_FIXTURE = {
  'share-docs': {
    '': [
      { name: '规格说明.md', isDir: false, size: 1200, modified: '2026-01-02T10:00:00Z' },
      { name: '源码', isDir: true, size: 0, modified: '2026-01-02T11:00:00Z' },
      { name: 'docs', isDir: true, size: 0, modified: '2026-01-02T12:00:00Z' },
    ],
    '源码': [
      { name: 'index.ts', isDir: false, size: 512, modified: '2026-01-02T11:30:00Z' },
    ],
    'docs': [
      { name: '2026', isDir: true, size: 0, modified: '2026-01-02T12:30:00Z' },
    ],
    'docs/2026': [
      { name: '预算.xlsx', isDir: false, size: 4096, modified: '2026-01-02T13:00:00Z' },
    ],
  },
};

function mockData(platform, options = {}) {
  const now = Date.now();
  const msg = (id, fromMe, fromName, text, at, peerId, extra = {}) => ({
    id,
    fromMe,
    fromName: fromMe ? '' : fromName,
    text,
    at,
    delivery: fromMe ? 'read' : 'received',
    targets: [peerId],
    batchId: null,
    quote: null,
    image: false,
    name: '',
    size: 0,
    path: '',
    ...extra,
  });

  // Alice：500 条消息 + 1 条文件，未读 245 条（第一条未读 a256 在默认 120 条 / 最大 240 条窗口之外）。
  // 其中 75 条带「分页」字样，用于触发 60 条一页的搜索分页。
  const ALICE_TOTAL = 500;
  const ALICE_UNREAD = 245;
  const aliceLastAt = now - 2 * 60_000;
  const aliceStep = 5_000;
  const aliceAt = (i) => aliceLastAt - (ALICE_TOTAL - i) * aliceStep;
  const aliceMessages = [];
  for (let i = 1; i <= ALICE_TOTAL; i += 1) {
    // 最后 250 条都是对方发来的；unread=245 → 第一条未读是 a256。
    const fromMe = i <= ALICE_TOTAL - 250 ? i % 2 === 0 : false;
    let text = `项目进度更新 ${i}`;
    if (i === 5) text = '下季度路线图已经发我，请查收';
    if (i === 12) text = '季度报告的数据我再核对一下';
    if (i === 13) text = '布局效果测试';
    if (i >= 100 && i <= 174) text = `分页样本 ${i}`;
    if (i === 500) text = '这是最后一条消息';
    if (i >= 380) text += '：' + '这段内容用来撑开消息气泡的高度，保证第一条未读落在视口之外。'.repeat(2);
    aliceMessages.push(msg(`a${i}`, fromMe, 'Alice-PC', text, aliceAt(i), 'dev-a'));
  }

  // 跨会话重复 id：同一条群发消息的副本同时落在 Alice 与 Bob 的 1:1 会话里，
  // 全局搜索还会在「群发 · 重复副本」那条视图里再见到同一个 id。
  const dupAt = now - 16 * 60_000 + 1234;
  aliceMessages.push(
    msg('dup-1', true, '', '跨会话重复标识', dupAt, 'dev-a', {
      batchId: 'batch-dup',
      delivery: 'sent',
      targets: ['dev-a', 'dev-b'],
    }),
    msg('a-img', true, '', '', aliceAt(13) + 1200, 'dev-a', {
      image: true,
      name: '示例图片.png',
      size: 68,
      path: 'C:\\Users\\u\\Pictures\\示例图片.png',
      delivery: 'sent',
    }),
  );
  aliceMessages.sort((a, b) => a.at - b.at);

  const filesA = [
    {
      id: 'f-report',
      at: aliceAt(12) + 2500,
      fromMe: false,
      name: '季度报告.pdf',
      isDir: false,
      peerId: 'dev-a',
      size: '1.2 MB',
      targets: 0,
      failed: 0,
      pct: 100,
      sending: false,
      batchId: '',
      chatBatchId: '',
      groupId: '',
      perTargets: [],
      inviteId: 'inv-report',
      upload: false,
      inviteState: 'received',
      received: 1024,
      bytes: 1024,
      path: 'C:\\Users\\u\\Downloads\\Alice-PC\\季度报告.pdf',
      count: 1,
      quote: null,
    },
  ];

  // Bob：2 条未读文字 + 跨会话重复 id + 1 条待接收邀请（pending invite）。
  const bobMessages = [
    msg('b1', false, 'Bob-Phone', '报告明天发你，先看下项目表', now - 10 * 60_000, 'dev-b'),
    msg('b2', true, '', '好的，明天对一下', now - 9 * 60_000, 'dev-b'),
    msg('b3', false, 'Bob-Phone', '文件发你了，看一下', now - 8 * 60_000, 'dev-b'),
    msg('dup-1', true, '', '跨会话重复标识', dupAt, 'dev-b', {
      batchId: 'batch-dup',
      delivery: 'sent',
      targets: ['dev-a', 'dev-b'],
    }),
    msg('b-quote', true, '', '收到，引用测试', now - 7 * 60_000, 'dev-b', {
      quote: {
        id: 'b1',
        text: '隐藏引用关键字',
        fromMe: false,
        fromName: 'Bob-Phone',
      },
    }),
  ];
  bobMessages.sort((a, b) => a.at - b.at);

  const filesB = [
    {
      id: 'invite:inv-pending',
      at: now - 6 * 60_000,
      fromMe: false,
      name: '待接收邀请.txt',
      isDir: false,
      peerId: 'dev-b',
      size: '4.2 KB',
      targets: 0,
      failed: 0,
      pct: 0,
      sending: false,
      batchId: '',
      chatBatchId: '',
      groupId: '',
      perTargets: [],
      inviteId: 'inv-pending',
      upload: false,
      inviteState: 'pending',
      received: 0,
      bytes: 4300,
      path: '',
      count: 1,
      quote: null,
    },
  ];

  // 另外 498 条旧会话：凑够 500 条会话，覆盖会话列表的 100 条分批分页。
  // 前三条替换成历史窗口边界（第一条未读恰在 120 条默认窗口外 / 恰在窗口起点）与短会话。
  const extraConvos = [];
  for (let k = 1; k <= 498; k += 1) {
    const peerId = `dev-old-${String(k).padStart(3, '0')}`;
    const at = now - 20 * 60_000 - k * 1000;
    if (k <= 3) {
      const windowCase = k === 1
        ? { name: 'Window-A', count: 126, unread: 121, last: now - 4 * 60_000, prefix: 'A' }
        : k === 2
          ? { name: 'Window-B', count: 121, unread: 120, last: now - 5 * 60_000, prefix: 'B' }
          : { name: 'Window-C', count: 3, unread: 1, last: now - 6 * 60_000, prefix: 'C' };
      const messages = Array.from({ length: windowCase.count }, (_, idx) => {
        const i = idx + 1;
        if (k === 3) {
          const shortAt = windowCase.last + idx * 10_000;
          return idx === 0
            ? msg(`${peerId}-m${i}`, true, '', `短会话自己发的 ${i}`, shortAt, peerId, { delivery: 'read' })
            : msg(`${peerId}-m${i}`, false, windowCase.name, `短会话消息 ${i}`, shortAt, peerId);
        }
        return msg(
          `${peerId}-m${i}`,
          false,
          windowCase.name,
          `窗口样本 ${windowCase.prefix}${i}`,
          windowCase.last - (windowCase.count - i) * 1000,
          peerId,
        );
      });
      extraConvos.push({
        peerId,
        messages,
        files: [],
        readAt: windowCase.last - windowCase.unread * 1000,
        unread: windowCase.unread,
      });
      continue;
    }
    extraConvos.push({
      peerId,
      messages: [
        msg(
          `${peerId}-m1`,
          false,
          `设备 ${String(k).padStart(3, '0')}`,
          `占位会话 ${k}`,
          at,
          peerId,
        ),
      ],
      files: [],
      readAt: at,
      unread: 0,
    });
  }

  const aliceConvo = {
    peerId: 'dev-a',
    messages: aliceMessages,
    files: filesA,
    readAt: aliceLastAt - ALICE_UNREAD * aliceStep,
    unread: ALICE_UNREAD,
  };
  const bobConvo = {
    peerId: 'dev-b',
    messages: bobMessages,
    files: filesB,
    readAt: now - 10 * 60_000 - 1,
    unread: 2,
  };

  return {
    platform,
    imageDataUrl: `data:image/svg+xml,${encodeURIComponent(
      '<svg xmlns="http://www.w3.org/2000/svg" width="64" height="48"><rect width="64" height="48" fill="#4c8dff"/></svg>',
    )}`,
    settings: {
      port: 3890,
      downloadDir: 'C:\\Users\\u\\Downloads',
      deviceSubdir: true,
      autoAcceptPaired: false,
      downloadMode: 'AskEachTime',
      deviceName: 'Smoke-PC',
      language: 'zh-CN',
      autoStart: false,
      toggleShortcut: 'alt+Backquote',
      bcExePath: '',
      online: true,
      orbShape: options.orbShape ?? 'circle',
      showOrb: options.showOrb ?? true,
      autoBroadcastNew: false,
      stickerSuggestEnabled: false,
      groupRelay: true,
      allowRelay: true,
      relayMemory: true,
      transferWorkers: 4,
      transferBlockMb: 4,
      localsendEnabled: false,
      shareTrashEnabled: true,
      shareTrashMaxMb: 1024,
      shareTrashMaxEntries: 200,
      shareTrashRetentionDays: 7,
    },
    devices: options.devices ?? [
      {
        id: 'dev-a',
        name: 'Alice-PC',
        ip: '192.168.1.20',
        port: 3890,
        online: true,
        paired: true,
        transport: 'orbdrop',
        connected: true,
        verified: true,
        seen: true,
        relayVia: null,
        linkState: null,
        remark: null,
        autoConnect: true,
        paused: false,
        relay: null,
      },
      {
        id: 'dev-b',
        name: 'Bob-Phone',
        ip: '192.168.1.30',
        port: 3890,
        online: true,
        paired: true,
        transport: 'orbdrop',
        connected: false,
        verified: true,
        seen: true,
        relayVia: null,
        linkState: null,
        remark: null,
        autoConnect: false,
        paused: false,
        relay: null,
      },
    ],
    snapshot: {
      rev: 1,
      convos: options.convos ?? [aliceConvo, bobConvo, ...extraConvos],
      batches: options.batches ?? [{ id: 'batch-dup', name: '重复副本', members: ['dev-a', 'dev-b'] }],
      groups: options.groups ?? [],
      pendingGroups: options.pendingGroups ?? [],
      unread: options.unread ?? ALICE_UNREAD + 2,
    },
    inbox: options.inbox ?? FILE_INBOX_FIXTURE,
    inboxTrees: options.inboxTrees ?? FILE_INBOX_TREES_FIXTURE,
    shares: options.shares ?? FILE_SHARES_FIXTURE,
    peerShares: options.peerShares ?? FILE_PEER_SHARES_FIXTURE,
    peerTrees: options.peerTrees ?? FILE_PEER_TREES_FIXTURE,
    localTrees: options.localTrees ?? FILE_LOCAL_TREES_FIXTURE,
    trayCard: options.trayCard ?? null,
    trashEntries: options.trashEntries ?? [],
  };
}

/** 注入页面的假 Tauri IPC（函数会被 toString 原样送进页面，不能引用外部变量）。 */
function mockBootstrap(data) {
  const callbacks = new Map();
  const eventHandlers = new Map();
  const calls = [];
  let nextCallbackId = 1;
  let nextEventId = 1;
  const copy = (value) => (value === undefined ? undefined : JSON.parse(JSON.stringify(value)));
  const localTreeEntries = (shareId, path) => {
    const table = data.localTrees?.[shareId];
    if (Array.isArray(table)) return path ? [] : table;
    if (table && typeof table === 'object') return table[path] ?? [];
    return [];
  };
  let snapshot = data.snapshot;
  let snapshotRev = snapshot.rev;
  const handlers = {
    get_settings: () => data.settings,
    get_shortcut_status: () => ({
      configured: 'alt+Backquote',
      active: 'alt+Backquote',
      defaultShortcut: 'alt+Backquote',
      error: null,
    }),
    list_devices: () => data.devices,
    list_device_remarks: () => ({}),
    list_blocked_devices: () => [],
    clipboard_sync_snapshot: () => [],
    clipboard_sync_request: () => undefined,
    clipboard_sync_cancel: () => undefined,
    clipboard_sync_disable: () => undefined,
    clipboard_sync_accept: () => '',
    clipboard_sync_reject: () => undefined,
    list_shares: () => data.shares ?? [],
    share_trash_list: (args) => {
      const all = data.trashEntries ?? [];
      const entries = all.filter(
        (e) => (!args?.shareId || e.shareId === args.shareId) && (!args?.relPath || e.relPath === args.relPath),
      );
      const share = args?.shareId ? all.filter((e) => e.shareId === args.shareId) : [];
      return {
        entries,
        totalBytes: entries.reduce((n, e) => n + e.size, 0),
        totalCount: entries.length,
        shareBytes: args?.shareId ? share.reduce((n, e) => n + e.size, 0) : null,
        shareCount: args?.shareId ? share.length : null,
        maxBytes: (data.settings.shareTrashMaxMb ?? 1024) * 1024 * 1024,
        maxEntries: data.settings.shareTrashMaxEntries ?? 200,
        retentionDays: data.settings.shareTrashRetentionDays ?? 7,
        enabled: data.settings.shareTrashEnabled !== false,
      };
    },
    share_trash_clear: () => 0,
    list_inbox: () => data.inbox ?? [],
    list_inbox_children: (args) => data.inboxTrees?.[args?.path] ?? [],
    peer_shares: (args) => ({ shares: data.peerShares?.[args?.peerId] ?? [] }),
    peer_tree: (args) => ({
      entries: data.peerTrees?.[`${args?.peerId}:${args?.shareId}:${args?.path ?? ''}`] ?? [],
    }),
    local_tree: (args) => {
      const table = data.localTrees?.[args?.shareId];
      let entries = [];
      if (Array.isArray(table)) entries = args?.path ? [] : table;
      else if (table && typeof table === 'object') entries = table[args?.path ?? ''] ?? [];
      return { entries };
    },
    android_share_state: () => ({ supported: true, granted: true, sdk: 34 }),
    list_installed_apps: () => [
      {
        label: '相机',
        packageName: 'com.example.camera',
        versionName: '1.2',
        versionCode: 12,
        path: '/data/app/com.example.camera/base.apk',
        size: 2048,
        fileName: '相机_1.2(12)_com.example.camera.apk',
        hasSplits: false,
      },
      {
        label: '计算器',
        packageName: 'com.example.calc',
        versionName: '2.0',
        versionCode: 20,
        path: '/data/app/com.example.calc/base.apk',
        size: 3072,
        fileName: '计算器_2.0(20)_com.example.calc.apk',
        hasSplits: false,
      },
      {
        label: '设置',
        packageName: 'com.example.settings',
        versionName: '1.0',
        versionCode: 10,
        path: '/data/app/com.example.settings/base.apk',
        size: 4096,
        fileName: '设置_1.0(10)_com.example.settings.apk',
        hasSplits: true,
      },
    ],
    bc_status: () => ({ exePath: null, slotWritable: false, left: null }),
    runtime_info: () => ({ os: 'windows', arch: 'x86_64', desktop: data.platform !== 'mobile' }),
    firewall_status: () => ({
      supported: false,
      allowed: false,
      prompted: false,
      needsPrompt: false,
      exePath: '',
      ruleName: '',
      error: null,
    }),
    update_state: () => ({
      current: '0.3.8',
      platform: data.platform,
      phase: 'idle',
      silent: false,
      version: null,
      notes: null,
      pubDate: null,
      size: null,
      received: 0,
      mirror: null,
      dismissedVersion: null,
      error: null,
    }),
    push_batches: () => [],
    get_actual_port: () => 3890,
    start_http_server: () => 3890,
    local_addresses: () => ({ primary: '192.168.1.10', all: ['192.168.1.10'] }),
    keepalive_guided: () => true,
    keepalive_state: () => ({ guided: true }),
    chat_snapshot: () => snapshot,
    fs_drives: () => [
      { name: 'C:', path: 'C:\\', removable: false, total: 256 * 1024 ** 3, free: 128 * 1024 ** 3 },
    ],
    fs_list: (args) => {
      const path = args?.path ?? 'C:\\';
      const nested = data.inboxTrees?.[path];
      return {
        path,
        crumbs: [{ name: 'C:', path: 'C:\\' }],
        entries:
          nested ??
          (path === 'C:\\'
            ? [
                { name: '工作区', path: 'C:\\工作区', isDir: true, size: 0 },
                { name: '示例.txt', path: 'C:\\示例.txt', isDir: false, size: 162 },
              ]
            : []),
      };
    },
    list_picker_favorites: () => [],
    set_picker_favorites: (args) => args?.items ?? [],
    read_image_data_url: () => data.imageDataUrl,
    image_thumb_data_url: () => ({ url: data.imageDataUrl, live: false }),
    image_preview_data_url: () => data.imageDataUrl,
    sticker_bqb_sync: () => ({ synced: true, total: 0 }),
    sticker_search_local: () => ({ items: [], warnings: [] }),
    chat_mark_read: (args) => {
      const ids = new Set(Array.isArray(args?.peerIds) ? args.peerIds : []);
      snapshotRev += 1;
      const convos = snapshot.convos.map((c) =>
        ids.has(c.peerId) && c.unread > 0 ? { ...c, unread: 0, readAt: Date.now() } : c,
      );
      snapshot = {
        ...snapshot,
        rev: snapshotRev,
        unread:
          convos.reduce((n, c) => n + c.unread, 0) +
          snapshot.groups.reduce((n, g) => n + g.unread, 0),
        convos,
      };
      return snapshot;
    },
    orb_screen_metrics: () => ({
      workArea: { x: 0, y: 0, w: 1280, h: 800 },
      monitor: { x: 0, y: 0, w: 1280, h: 800 },
      scaleFactor: 1,
    }),
    orb_mouse_down: () => false,
    orb_set_rect: () => undefined,
    orb_set_hit_region: () => undefined,
    orb_save_center: () => undefined,
    orb_focus: () => undefined,
    hide_to_tray: () => undefined,
    tray_set_card: () => undefined,
    tray_card_state: () => data.trayCard ?? null,
    tray_card_hover: () => undefined,
    tray_card_hide: () => undefined,
    tray_card_open: () => undefined,
    tray_card_ready: () => undefined,
    set_online: (args) => {
      data.settings.online = args?.online !== false;
      return data.settings.online;
    },
    update_settings: (args) => {
      // 真实后端会落盘并返回整份 AppSettings；冒烟只需要写回并能被 get_settings 读到。
      Object.assign(data.settings, args?.req ?? {});
      return data.settings;
    },
    set_language: (args) => {
      data.settings.language = args?.preference ?? data.settings.language;
      return data.settings;
    },
  };
  window.__MOCK_CALLS__ = calls;
  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener: () => {} };
  window.__TAURI_INTERNALS__ = {
    metadata: {
      currentWindow: { label: 'main' },
      currentWebview: { label: 'main' },
    },
    transformCallback(fn) {
      const id = nextCallbackId;
      nextCallbackId += 1;
      callbacks.set(id, fn);
      return id;
    },
    unregisterCallback(id) {
      callbacks.delete(id);
    },
    convertFileSrc: (p) => p,
    async invoke(cmd, args = {}) {
      calls.push({ cmd, args: copy(args) });
      if (cmd === 'plugin:event|listen') {
        const eventId = nextEventId;
        nextEventId += 1;
        eventHandlers.set(args.event, { eventId, handler: args.handler });
        return eventId;
      }
      if (cmd === 'plugin:event|unlisten') {
        eventHandlers.delete(args.event);
        return undefined;
      }
      if (cmd === 'plugin:window|scale_factor') return 1;
      if (cmd === 'plugin:window|outer_position' || cmd === 'plugin:window|inner_position') {
        // 非零、不贴边：否则折叠态会被判定成贴左边收起，悬浮球滑到视口外。
        return { x: 400, y: 300 };
      }
      if (cmd === 'plugin:window|outer_size' || cmd === 'plugin:window|inner_size') {
        return { width: window.innerWidth, height: window.innerHeight };
      }
      if (
        cmd === 'plugin:window|is_maximized' ||
        cmd === 'plugin:window|is_minimized' ||
        cmd === 'plugin:window|is_fullscreen'
      ) {
        return false;
      }
      if (cmd === 'plugin:window|is_visible' || cmd === 'plugin:window|is_focused') return true;
      if (cmd.startsWith('plugin:window|') || cmd.startsWith('plugin:webview|') || cmd.startsWith('plugin:dialog|')) {
        return null;
      }
      if (cmd in handlers) return copy(handlers[cmd](args));
      return null;
    },
  };
  const nativeFetch = window.fetch.bind(window);
  window.fetch = async (input, init) => {
    const url = typeof input === 'string' ? input : (input && input.url) || '';
    if (url.includes('/tree?share=')) {
      try {
        const parsed = new URL(url);
        const shareId = parsed.searchParams.get('share') ?? '';
        const path = parsed.searchParams.get('path') ?? '';
        calls.push({ cmd: 'local_tree_http', args: { shareId, path } });
        return new Response(JSON.stringify({ entries: localTreeEntries(shareId, path) }), {
          status: 200,
          headers: { 'content-type': 'application/json' },
        });
      } catch {
        return nativeFetch(input, init);
      }
    }
    return nativeFetch(input, init);
  };
  window.__mockEmit = (event, payload) => {
    const entry = eventHandlers.get(event);
    if (!entry) return false;
    const cb = callbacks.get(entry.handler);
    if (cb) cb({ event, id: entry.eventId, payload });
    return true;
  };
}

const MOCK_SRC = (platform, options = {}) =>
  `localStorage.setItem('orbdrop.language', 'zh-CN');(${mockBootstrap.toString()})(${JSON.stringify(mockData(platform, options))});`;

const CDP_COMMAND_TIMEOUT_MS = 10_000;
const CDP_CONNECT_TIMEOUT_MS = 10_000;

/**
 * 建立 CDP WebSocket 连接：open / error / close / 超时四路都会 settle，
 * 所有结束路径统一移除监听器、取消计时器，失败时关闭连接。
 */
async function connectCdpSocket(url, timeoutMs = CDP_CONNECT_TIMEOUT_MS) {
  let ws;
  try {
    ws = new WebSocket(url);
  } catch (err) {
    throw new Error(`无法创建 CDP WebSocket：${err?.message ?? err}`);
  }
  try {
    await new Promise((resolve, reject) => {
      let settled = false;
      let timer;
      const cleanup = () => {
        clearTimeout(timer);
        ws.removeEventListener('open', onOpen);
        ws.removeEventListener('error', onError);
        ws.removeEventListener('close', onClose);
      };
      const finish = (fn, value) => {
        if (settled) return;
        settled = true;
        cleanup();
        fn(value);
      };
      const onOpen = () => finish(resolve);
      const onError = (ev) =>
        finish(
          reject,
          new Error(`CDP WebSocket 连接失败${ev?.message ? `：${ev.message}` : ''}`),
        );
      const onClose = (ev) =>
        finish(
          reject,
          new Error(
            `CDP WebSocket 在建立连接前关闭（code=${ev?.code ?? '?'}${ev?.reason ? `，${ev.reason}` : ''}）`,
          ),
        );
      timer = setTimeout(
        () => finish(reject, new Error(`CDP WebSocket 连接超时（${timeoutMs}ms）`)),
        timeoutMs,
      );
      timer.unref?.();
      ws.addEventListener('open', onOpen, { once: true });
      ws.addEventListener('error', onError, { once: true });
      ws.addEventListener('close', onClose, { once: true });
    });
  } catch (err) {
    try {
      ws.close();
    } catch {
      /* ignore */
    }
    throw err;
  }
  return ws;
}

class CDP {
  constructor(ws) {
    this.ws = ws;
    this.nextId = 1;
    this.pending = new Map();
    this.errors = [];
    this.consoleErrors = [];
    this.closed = false;
    this.closeError = null;
    this._onMessage = (ev) => {
      let msg;
      try {
        msg = JSON.parse(ev.data);
      } catch {
        return;
      }
      if (msg.id) {
        const entry = this.pending.get(msg.id);
        if (!entry) return;
        this.pending.delete(msg.id);
        clearTimeout(entry.timer);
        if (msg.error) entry.reject(new Error(`${entry.method}: ${msg.error.message}`));
        else entry.resolve(msg.result ?? {});
        return;
      }
      if (msg.method === 'Runtime.exceptionThrown') {
        const d = msg.params?.exceptionDetails;
        this.errors.push(d?.exception?.description ?? d?.text ?? 'exception');
      }
      if (msg.method === 'Runtime.consoleAPICalled' && msg.params?.type === 'error') {
        this.consoleErrors.push(
          (msg.params.args ?? []).map((a) => a.value ?? a.description ?? '').join(' '),
        );
      }
    };
    this._onClose = () => this._rejectPending(new Error('CDP WebSocket 已关闭'));
    this._onError = (ev) =>
      this._rejectPending(new Error(`CDP WebSocket 连接出错${ev?.message ? `：${ev.message}` : ''}`));
    ws.addEventListener('message', this._onMessage);
    ws.addEventListener('close', this._onClose);
    ws.addEventListener('error', this._onError);
  }

  _rejectPending(err) {
    if (!this.closeError) this.closeError = err;
    this.closed = true;
    for (const entry of this.pending.values()) {
      clearTimeout(entry.timer);
      entry.reject(err);
    }
    this.pending.clear();
  }

  send(method, params = {}, timeoutMs = CDP_COMMAND_TIMEOUT_MS) {
    if (this.closed) {
      return Promise.reject(
        new Error(
          `CDP 连接已关闭，无法发送 ${method}${this.closeError?.message ? `（${this.closeError.message}）` : ''}`,
        ),
      );
    }
    const id = this.nextId;
    this.nextId += 1;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        if (!this.pending.has(id)) return;
        this.pending.delete(id);
        reject(new Error(`CDP 命令超时（${timeoutMs}ms）：${method}`));
      }, timeoutMs);
      timer.unref?.();
      this.pending.set(id, { resolve, reject, method, timer });
      try {
        this.ws.send(JSON.stringify({ id, method, params }));
      } catch (err) {
        clearTimeout(timer);
        this.pending.delete(id);
        reject(err);
      }
    });
  }

  async eval(expression, timeoutMs = CDP_COMMAND_TIMEOUT_MS) {
    const result = await this.send(
      'Runtime.evaluate',
      {
        expression,
        awaitPromise: true,
        returnByValue: true,
      },
      timeoutMs,
    );
    if (result.exceptionDetails) {
      const d = result.exceptionDetails;
      throw new Error(`evaluate failed: ${d.exception?.description ?? d.text ?? expression}`);
    }
    return result.result?.value;
  }

  async waitFor(expression, label, timeout = 7000) {
    const deadline = Date.now() + timeout;
    let last;
    while (Date.now() < deadline) {
      try {
        last = await this.eval(expression, Math.max(200, deadline - Date.now()));
        if (last) return last;
      } catch (e) {
        last = e.message;
        if (this.closed) throw new Error(`等待 ${label} 时 CDP 连接已关闭：${e.message}`);
      }
      await sleep(80);
    }
    throw new Error(`等待超时：${label}（表达式：${expression}，最后结果：${JSON.stringify(last)}）`);
  }

  async click(selector, index = 0, button = 'left') {
    const rect = await this.eval(`(() => {
      const el = document.querySelectorAll(${JSON.stringify(selector)})[${index}];
      if (!el) return null;
      el.scrollIntoView({ block: 'center', inline: 'center' });
      const r = el.getBoundingClientRect();
      return { x: r.left + r.width / 2, y: r.top + r.height / 2, w: r.width, h: r.height };
    })()`);
    if (!rect || rect.w === 0 || rect.h === 0) throw new Error(`找不到可点击元素：${selector}[${index}]`);
    await this.mouseClickAt(rect.x, rect.y, button);
  }

  async mouseClickAt(x, y, button = 'left') {
    const buttons = button === 'right' ? 2 : 1;
    await this.send('Input.dispatchMouseEvent', { type: 'mouseMoved', x, y, button: 'none', buttons: 0 });
    await this.send('Input.dispatchMouseEvent', {
      type: 'mousePressed',
      x,
      y,
      button,
      buttons,
      clickCount: 1,
    });
    await this.send('Input.dispatchMouseEvent', {
      type: 'mouseReleased',
      x,
      y,
      button,
      buttons: 0,
      clickCount: 1,
    });
  }

  async pressKey(key, { ctrl = false, shift = false, code = key, vk = 0 } = {}) {
    const modifiers = (ctrl ? 2 : 0) | (shift ? 8 : 0);
    await this.send('Input.dispatchKeyEvent', {
      type: 'keyDown',
      key,
      code,
      modifiers,
      windowsVirtualKeyCode: vk || (key.length === 1 ? key.toUpperCase().charCodeAt(0) : 0),
    });
    await this.send('Input.dispatchKeyEvent', {
      type: 'keyUp',
      key,
      code,
      modifiers,
      windowsVirtualKeyCode: vk || (key.length === 1 ? key.toUpperCase().charCodeAt(0) : 0),
    });
  }

  async typeInto(selector, text) {
    await this.click(selector);
    await this.eval(`(() => {
      const el = document.querySelector(${JSON.stringify(selector)});
      if (!el) return false;
      el.focus();
      if (el.select) el.select();
      return true;
    })()`);
    await this.send('Input.insertText', { text });
    await sleep(120);
  }

  async close() {
    this._rejectPending(new Error('CDP 会话已关闭'));
    try {
      this.ws.close();
    } catch {
      /* ignore */
    }
  }
}

function trackProcess(proc) {
  let exited = false;
  let info = null;
  const waiters = [];
  const finish = (value) => {
    if (exited) return;
    exited = true;
    info = value;
    for (const waiter of waiters.splice(0)) waiter(value);
  };
  // 监听 error / exit，避免异常启动时进程错误成为未捕获事件。
  proc.once('error', (err) => finish({ error: err }));
  proc.once('exit', (code, signal) => finish({ code, signal }));
  return {
    get exited() {
      return exited || proc.exitCode !== null || proc.signalCode !== null;
    },
    get info() {
      return info;
    },
    waitExit(timeoutMs) {
      if (this.exited) return Promise.resolve(true);
      return new Promise((resolve) => {
        let settled = false;
        const done = (value) => {
          if (settled) return;
          settled = true;
          clearTimeout(timer);
          resolve(value);
        };
        const onExit = () => done(true);
        const timer = setTimeout(() => {
          const idx = waiters.indexOf(onExit);
          if (idx >= 0) waiters.splice(idx, 1);
          done(false);
        }, timeoutMs);
        timer.unref?.();
        waiters.push(onExit);
      });
    },
  };
}

async function removeDirWithRetry(dir, { attempts = 12, delayMs = 150 } = {}) {
  let lastError;
  for (let i = 0; i < attempts; i += 1) {
    try {
      rmSync(dir, { recursive: true, force: true });
      return true;
    } catch (err) {
      lastError = err;
      await sleep(delayMs);
    }
  }
  console.warn(
    `[smoke] 临时 profile 清理失败（已重试 ${attempts} 次）：${dir}（${lastError?.message ?? lastError}）`,
  );
  return false;
}

async function launchBrowser(browserPath) {
  const userDir = mkdtempSync(join(tmpdir(), 'orbdrop-smoke-'));
  let proc;
  try {
    proc = spawn(
      browserPath,
      [
        '--headless=new',
        '--disable-gpu',
        '--no-first-run',
        '--no-default-browser-check',
        '--disable-extensions',
        '--disable-background-networking',
        '--disable-sync',
        '--remote-debugging-port=0',
        `--user-data-dir=${userDir}`,
        'about:blank',
      ],
      { stdio: 'ignore' },
    );
  } catch (err) {
    await removeDirWithRetry(userDir);
    throw err;
  }
  const tracker = trackProcess(proc);
  try {
    const portFile = join(userDir, 'DevToolsActivePort');
    const deadline = Date.now() + 15_000;
    let port = null;
    while (Date.now() < deadline) {
      if (tracker.info?.error) throw new Error(`浏览器进程启动失败：${tracker.info.error.message}`);
      if (tracker.exited) {
        const info = tracker.info;
        throw new Error(
          `浏览器进程提前退出（code=${info?.code ?? '?'}${info?.signal ? ` signal=${info.signal}` : ''}）`,
        );
      }
      if (existsSync(portFile)) {
        const text = readFileSync(portFile, 'utf8').trim().split(/\r?\n/);
        if (text[0]) {
          port = Number(text[0]);
          if (!Number.isFinite(port) || port <= 0) throw new Error(`DevTools 端口无效：${text[0]}`);
          break;
        }
      }
      await sleep(80);
    }
    if (!port) throw new Error('浏览器没有在 15 秒内打开 DevTools 端口');
    return {
      port,
      proc,
      userDir,
      tracker,
      async newPage(width, height) {
        let target;
        try {
          const resp = await fetch(`http://127.0.0.1:${port}/json/new?about:blank`, {
            method: 'PUT',
            signal: AbortSignal.timeout(5000),
          });
          if (!resp.ok) throw new Error(`HTTP ${resp.status}`);
          target = await resp.json();
        } catch {
          try {
            const list = await (
              await fetch(`http://127.0.0.1:${port}/json/list`, { signal: AbortSignal.timeout(5000) })
            ).json();
            target = list.find((t) => t.type === 'page');
          } catch (err) {
            throw new Error(`无法列出浏览器页面：${err?.message ?? err}`);
          }
        }
        if (!target?.webSocketDebuggerUrl) throw new Error('无法创建浏览器页面');
        const ws = await connectCdpSocket(target.webSocketDebuggerUrl);
        const cdp = new CDP(ws);
        try {
          await cdp.send('Page.enable');
          await cdp.send('Runtime.enable');
          await cdp.send('Emulation.setDeviceMetricsOverride', {
            width,
            height,
            deviceScaleFactor: 1,
            mobile: false,
          });
        } catch (err) {
          await cdp.close();
          throw err;
        }
        return { cdp, targetId: target.id };
      },
      async close() {
        if (!tracker.exited) {
          try {
            proc.kill();
          } catch {
            /* ignore */
          }
          let exited = await tracker.waitExit(5000);
          if (!exited) {
            try {
              proc.kill('SIGKILL');
            } catch {
              /* ignore */
            }
            exited = await tracker.waitExit(2000);
          }
          if (!exited) console.warn('[smoke] 浏览器进程在超时内没有退出，仍尝试清理临时 profile');
        }
        await removeDirWithRetry(userDir);
      },
    };
  } catch (err) {
    if (!tracker.exited) {
      try {
        proc.kill();
      } catch {
        /* ignore */
      }
      await tracker.waitExit(5000);
    }
    await removeDirWithRetry(userDir);
    throw err;
  }
}

async function startVite(mode) {
  const port = await freePort();
  const server = await createViteServer({
    root,
    configFile: join(root, 'vite.config.js'),
    mode,
    logLevel: 'error',
    server: {
      port,
      strictPort: true,
      host: '127.0.0.1',
      hmr: false,
    },
  });
  try {
    await server.listen();
  } catch (err) {
    try {
      await server.close();
    } catch {
      /* ignore */
    }
    throw err;
  }
  const url = `http://127.0.0.1:${port}/`;
  return { server, url };
}

async function openPage(browser, url, platform, width, height, options = {}) {
  const page = await browser.newPage(width, height);
  try {
    await page.cdp.send('Page.addScriptToEvaluateOnNewDocument', { source: MOCK_SRC(platform, options) });
    await page.cdp.send('Page.navigate', { url });
    await page.cdp.waitFor(
      `document.readyState === 'complete' && !!document.querySelector('#app') && document.querySelector('#app').children.length > 0`,
      '应用挂载',
      10_000,
    );
    await sleep(350);
    return page;
  } catch (err) {
    await page.cdp.close();
    throw err;
  }
}

const results = [];
function assert(cond, label, detail = '') {
  if (!cond) throw new Error(`${label}${detail ? ` —— ${detail}` : ''}`);
  results.push(label);
  console.log(`PASS  ${label}`);
}

/** 单会话「查找聊天记录」弹窗/底板里 ChatSearchPanel `.cs-input` 的统一规范快照。 */
async function chatSearchInputSnapshot(cdp, rootSel, mobile) {
  return cdp.eval(`(() => {
    const root = document.querySelector(${JSON.stringify(rootSel)});
    const input = root?.querySelector('.cs-input');
    const bar = root?.querySelector('.cs-searchbar');
    const icon = root?.querySelector('.cs-search-ic .ic');
    const clear = root?.querySelector('.cs-clear');
    const cs = input ? getComputedStyle(input) : null;
    const ps = input ? getComputedStyle(input, '::placeholder') : null;
    const ir = input?.getBoundingClientRect();
    const br = bar?.getBoundingClientRect();
    const icr = icon?.getBoundingClientRect();
    const cr = clear?.getBoundingClientRect();
    const cb = clear ? getComputedStyle(clear, '::before') : null;
    const probe = document.createElement('div');
    probe.style.cssText = 'position:absolute;visibility:hidden;pointer-events:none;width:calc(100 * var(--u));height:0';
    (document.querySelector(${JSON.stringify(mobile ? '.app' : 'body')})).appendChild(probe);
    const u = ${mobile} ? probe.getBoundingClientRect().width / 100 : 1;
    probe.remove();
    const lineCenter = ir && cs
      ? ir.top + (parseFloat(cs.borderTopWidth) || 0) + parseFloat(cs.paddingTop) + parseFloat(cs.lineHeight) / 2
      : null;
    const boxCenter = ir ? (ir.top + ir.bottom) / 2 : null;
    const n = (v) => (v === null || v === undefined ? null : Math.round(v * 100) / 100);
    return {
      u,
      height: ir ? n(ir.height) : null,
      width: ir ? n(ir.width) : null,
      barWidth: br ? n(br.width) : null,
      fontSize: cs ? parseFloat(cs.fontSize) : null,
      fontFamily: cs?.fontFamily ?? '',
      fontWeight: cs?.fontWeight ?? '',
      lineHeight: cs ? parseFloat(cs.lineHeight) : null,
      radius: cs ? parseFloat(cs.borderTopLeftRadius) : null,
      paddingLeft: cs ? parseFloat(cs.paddingLeft) : null,
      paddingRight: cs ? parseFloat(cs.paddingRight) : null,
      paddingTop: cs ? parseFloat(cs.paddingTop) : null,
      paddingBottom: cs ? parseFloat(cs.paddingBottom) : null,
      borderTopWidth: cs ? parseFloat(cs.borderTopWidth) || 0 : 0,
      placeholderFontSize: ps ? parseFloat(ps.fontSize) : null,
      placeholderFontFamily: ps?.fontFamily ?? '',
      textCenterError: lineCenter !== null && boxCenter !== null ? n(Math.abs(lineCenter - boxCenter)) : null,
      bodyFont: getComputedStyle(document.querySelector(${JSON.stringify(mobile ? '.app' : 'body')})).fontFamily,
      iconSize: icr ? { w: n(icr.width), h: n(icr.height) } : null,
      clearSize: cr ? { w: n(cr.width), h: n(cr.height) } : null,
      clearHit: cr && cb ? {
        w: n(cr.width + Math.abs(parseFloat(cb.left)) + Math.abs(parseFloat(cb.right))),
        h: n(cr.height + Math.abs(parseFloat(cb.top)) + Math.abs(parseFloat(cb.bottom))),
      } : null,
      clearTopGap: cr && ir ? n(cr.top - ir.top) : null,
      clearBottomGap: cr && ir ? n(ir.bottom - cr.bottom) : null,
      clearCenterError: cr && ir ? n(Math.abs((cr.top + cr.bottom) / 2 - (ir.top + ir.bottom) / 2)) : null,
    };
  })()`);
}

function assertChatSearchInputStyle(snap, { prefix, mobile }) {
  const u = mobile ? snap.u || 1 : 1;
  assert(
    snap.height !== null && Math.abs(snap.height - 32 * u) <= 0.6 &&
      snap.radius !== null && Math.abs(snap.radius - 8 * u) <= 0.6 &&
      Math.abs(snap.fontSize - 12 * u) <= 0.6 &&
      snap.fontFamily === snap.bodyFont && snap.fontWeight === '400' &&
      Math.abs(snap.lineHeight - 18 * u) <= 0.6 &&
      Math.abs(snap.paddingTop - 7 * u) <= 0.6 &&
      Math.abs(snap.paddingBottom - 7 * u) <= 0.6 &&
      Math.abs(snap.paddingLeft - 35 * u) <= 0.6 &&
      Math.abs(snap.paddingRight - 12 * u) <= 0.6 &&
      Math.abs(snap.placeholderFontSize - 12 * u) <= 0.6 &&
      snap.placeholderFontFamily === snap.bodyFont &&
      snap.textCenterError !== null && snap.textCenterError <= 0.5 &&
      snap.width !== null && snap.barWidth !== null && Math.abs(snap.width - snap.barWidth) <= 1 &&
      snap.iconSize && Math.abs(snap.iconSize.w - 16 * u) <= 0.6 && Math.abs(snap.iconSize.h - 16 * u) <= 0.6 &&
      (snap.clearSize === null || (
        Math.abs(snap.clearSize.w - 28 * u) <= 0.6 &&
        Math.abs(snap.clearSize.h - 28 * u) <= 0.6 &&
        snap.clearHit && snap.clearHit.w >= 44 * u - 0.6 && snap.clearHit.h >= 44 * u - 0.6 &&
        snap.clearTopGap !== null && Math.abs(snap.clearTopGap - 2 * u) <= 0.6 &&
        snap.clearBottomGap !== null && Math.abs(snap.clearBottomGap - 2 * u) <= 0.6 &&
        snap.clearCenterError !== null && snap.clearCenterError <= 0.5
      )),
    `${prefix}：单会话搜索 .cs-input 字号 12/12u / 正文字体 / 高 32/32u / 圆角 8/8u / 上下 7 / 左右 35·12 / 文字居中 / 放大镜 16 / 清除 28u 居中上下 2u`,
    JSON.stringify(snap),
  );
}

/** 移动应用选择底板 AppPickerSheet 搜索框（`.input.app-search`）的统一规范快照。 */
async function appPickerSearchSnapshot(cdp) {
  return cdp.eval(`(() => {
    const input = document.querySelector('.sheet .input.app-search');
    const sheet = document.querySelector('.sheet');
    const cs = input ? getComputedStyle(input) : null;
    const ps = input ? getComputedStyle(input, '::placeholder') : null;
    const ir = input?.getBoundingClientRect();
    const sr = sheet?.getBoundingClientRect();
    const probe = document.createElement('div');
    probe.style.cssText = 'position:absolute;visibility:hidden;pointer-events:none;width:calc(100 * var(--u));height:0';
    (document.querySelector('.app') || document.body).appendChild(probe);
    const u = probe.getBoundingClientRect().width / 100;
    probe.remove();
    const lineCenter = ir && cs
      ? ir.top + (parseFloat(cs.borderTopWidth) || 0) + parseFloat(cs.paddingTop) + parseFloat(cs.lineHeight) / 2
      : null;
    const boxCenter = ir ? (ir.top + ir.bottom) / 2 : null;
    const n = (v) => (v === null || v === undefined ? null : Math.round(v * 100) / 100);
    return {
      u,
      found: !!input,
      height: ir ? n(ir.height) : null,
      width: ir ? n(ir.width) : null,
      sheetWidth: sr ? n(sr.width) : null,
      fontSize: cs ? parseFloat(cs.fontSize) : null,
      fontFamily: cs?.fontFamily ?? '',
      fontWeight: cs?.fontWeight ?? '',
      lineHeight: cs ? parseFloat(cs.lineHeight) : null,
      radius: cs ? parseFloat(cs.borderTopLeftRadius) : null,
      paddingLeft: cs ? parseFloat(cs.paddingLeft) : null,
      paddingRight: cs ? parseFloat(cs.paddingRight) : null,
      paddingTop: cs ? parseFloat(cs.paddingTop) : null,
      paddingBottom: cs ? parseFloat(cs.paddingBottom) : null,
      borderTopWidth: cs ? parseFloat(cs.borderTopWidth) || 0 : 0,
      placeholderFontSize: ps ? parseFloat(ps.fontSize) : null,
      placeholderFontFamily: ps?.fontFamily ?? '',
      textCenterError: lineCenter !== null && boxCenter !== null ? n(Math.abs(lineCenter - boxCenter)) : null,
      bodyFont: getComputedStyle(document.querySelector('.app') || document.body).fontFamily,
      rows: document.querySelectorAll('.sheet .frow').length,
      pageOverflow: document.documentElement.scrollWidth - window.innerWidth,
    };
  })()`);
}

function assertAppPickerSearchStyle(snap, { prefix }) {
  const u = snap.u || 1;
  assert(
    snap.found &&
      snap.height !== null && Math.abs(snap.height - 32 * u) <= 0.6 &&
      snap.radius !== null && Math.abs(snap.radius - 8 * u) <= 0.6 &&
      Math.abs(snap.fontSize - 12 * u) <= 0.6 &&
      snap.fontFamily === snap.bodyFont && snap.fontWeight === '400' &&
      Math.abs(snap.lineHeight - 18 * u) <= 0.6 &&
      Math.abs(snap.paddingTop - 7 * u) <= 0.6 &&
      Math.abs(snap.paddingBottom - 7 * u) <= 0.6 &&
      Math.abs(snap.paddingLeft - 12 * u) <= 0.6 &&
      Math.abs(snap.paddingRight - 12 * u) <= 0.6 &&
      Math.abs(snap.placeholderFontSize - 12 * u) <= 0.6 &&
      snap.placeholderFontFamily === snap.bodyFont &&
      snap.textCenterError !== null && snap.textCenterError <= 0.5 &&
      snap.rows >= 2 && snap.pageOverflow <= 1,
    `${prefix}：AppPickerSheet 搜索框 字号 12/12u / 正文字体 / 高 32/32u / 圆角 8/8u / 上下 7u / 左右 12u / 文字居中`,
    JSON.stringify(snap),
  );
}

/** 页面内计算文字墨迹中心（canvas TextMetrics），用于校验图标中心与标题文字墨迹中心对齐。 */
const INK_CENTER_HELPER = `
  function inkCenterOf(el) {
    if (!el) return null;
    const cs = getComputedStyle(el);
    const text = (el.textContent || '').trim();
    if (!text) return null;
    const c = document.createElement('canvas').getContext('2d');
    if (!c) return null;
    c.font = cs.fontStyle + ' ' + cs.fontWeight + ' ' + cs.fontSize + ' ' + cs.fontFamily;
    const m = c.measureText(text);
    const r = el.getBoundingClientRect();
    const lh = parseFloat(cs.lineHeight);
    const fa = m.fontBoundingBoxAscent;
    const fd = m.fontBoundingBoxDescent;
    const baseline = r.top + (lh - (fa + fd)) / 2 + fa;
    return baseline + (m.actualBoundingBoxDescent - m.actualBoundingBoxAscent) / 2;
  }
`;

/** 目标元素是否落在聊天滚动容器可视区域内，以及是否带跳转高亮类。 */
async function chatViewportInfo(cdp, selector) {
  return cdp.eval(`(() => {
    const el = document.querySelector(${JSON.stringify(selector)});
    if (!el) return null;
    const scroller = el.closest('.chat-log, .chatlog');
    if (!scroller) return null;
    const r = el.getBoundingClientRect();
    const s = scroller.getBoundingClientRect();
    return {
      id: el.dataset?.id ?? '',
      jump: el.classList.contains('jump'),
      fullyVisible: r.top >= s.top - 2 && r.bottom <= s.bottom + 2,
      rectTop: Math.round(r.top),
      rectBottom: Math.round(r.bottom),
      viewTop: Math.round(s.top),
      viewBottom: Math.round(s.bottom),
    };
  })()`);
}

async function clickByText(cdp, selector, text) {
  const rect = await cdp.eval(`(() => {
    const el = [...document.querySelectorAll(${JSON.stringify(selector)})].find(
      (node) => (node.textContent || '').trim() === ${JSON.stringify(text)},
    );
    if (!el) return null;
    el.scrollIntoView({ block: 'center', inline: 'center' });
    const r = el.getBoundingClientRect();
    return { x: r.left + r.width / 2, y: r.top + r.height / 2, w: r.width, h: r.height };
  })()`);
  if (!rect || rect.w === 0 || rect.h === 0) {
    throw new Error(`找不到可点击元素：${selector}（文本 ${JSON.stringify(text)}）`);
  }
  await cdp.mouseClickAt(rect.x, rect.y);
}

/** 合成应用内搜索快捷键（Ctrl/⌘ + F/K）；返回该事件是否被页面 `preventDefault`。 */
async function pressShortcut(cdp, key, opts = {}) {
  const {
    ctrl = false,
    meta = false,
    shift = false,
    alt = false,
    repeat = false,
    composing = false,
    prevented = false,
    keyCode = null,
  } = opts;
  const code = opts.code ?? (key.length === 1 ? `Key${key.toUpperCase()}` : key);
  return cdp.eval(`(() => {
    const ev = new KeyboardEvent('keydown', {
      key: ${JSON.stringify(key)},
      code: ${JSON.stringify(code)},
      ctrlKey: ${!!ctrl},
      metaKey: ${!!meta},
      shiftKey: ${!!shift},
      altKey: ${!!alt},
      repeat: ${!!repeat},
      isComposing: ${!!composing},
      bubbles: true,
      cancelable: true,
    });
    ${keyCode != null ? `Object.defineProperty(ev, 'keyCode', { value: ${Number(keyCode)} });` : ''}
    ${prevented ? 'ev.preventDefault();' : ''}
    document.dispatchEvent(ev);
    return ev.defaultPrevented;
  })()`);
}

async function clickConvoByTitle(cdp, title) {
  const rect = await cdp.eval(`(() => {
    const row = [...document.querySelectorAll('.ua-convo')].find(
      (el) => el.querySelector('.ua-rowtitle')?.textContent?.trim() === ${JSON.stringify(title)},
    );
    if (!row) return null;
    row.scrollIntoView({ block: 'center', inline: 'center' });
    const r = row.getBoundingClientRect();
    return { x: r.left + r.width / 2, y: r.top + r.height / 2, w: r.width, h: r.height };
  })()`);
  if (!rect || rect.w === 0 || rect.h === 0) throw new Error(`找不到会话行：${title}`);
  await cdp.mouseClickAt(rect.x, rect.y);
}

async function logScenarioDiagnostics(cdp) {
  console.error('页面异常：', cdp.errors.join('; '));
  console.error('console.error：', cdp.consoleErrors.join('; '));
  try {
    console.error(
      '最近调用：',
      JSON.stringify(await cdp.eval(`(window.__MOCK_CALLS__ || []).slice(-12).map((c) => c.cmd)`)),
    );
  } catch {
    /* 页面可能已经关了 */
  }
}

/** 点击覆盖层外的页面空白（非交互容器）：空 query 时输入框失焦应收起搜索。 */
async function clickOutsideSearchOverlay(cdp, rowSel) {
  const point = await cdp.eval(`(() => {
    const row = document.querySelector(${JSON.stringify(rowSel)});
    if (!row) return null;
    const main = document.querySelector('.ua-main, .appmain');
    if (!main) return null;
    const rr = row.getBoundingClientRect();
    const mr = main.getBoundingClientRect();
    const candidates = [
      { x: mr.left + 2, y: rr.top + rr.height / 2 },
      { x: mr.right - 2, y: rr.top + rr.height / 2 },
      { x: mr.left + 2, y: mr.top + 4 },
      { x: mr.left + 2, y: mr.bottom - 4 },
    ];
    for (const p of candidates) {
      if (p.x <= 0 || p.y <= 0 || p.x >= window.innerWidth || p.y >= window.innerHeight) continue;
      const el = document.elementFromPoint(p.x, p.y);
      if (!el || row.contains(el)) continue;
      if (el.closest('button, a, input, textarea, select, [role="button"], .ua-tabbar, .tabbar, .orb')) continue;
      return p;
    }
    return null;
  })()`);
  if (!point) throw new Error(`找不到覆盖层外的空白点击点：${rowSel}`);
  await cdp.mouseClickAt(point.x, point.y);
}

/** 收集一次搜索覆盖层的布局/样式/可点性/焦点快照（关闭态也有 header + 首行数据）。 */
async function searchOverlaySnapshot(cdp, cfg) {
  const mobile = cfg.platform === 'mobile';
  const rowSel = `#${cfg.rowId}`;
  const inputSel = `${rowSel} .${mobile ? 'dev-search-input' : 'ua-dev-search-input'}`;
  const clearSel = `${rowSel} .${mobile ? 'dev-search-clear' : 'ua-dev-search-clear'}`;
  const surfaceSel = `${rowSel} .${mobile ? 'dev-search-surface' : 'ua-dev-search-surface'}`;
  return cdp.eval(`(() => {
    const toggle = document.querySelector(${JSON.stringify(cfg.toggleSel)});
    const row = document.querySelector(${JSON.stringify(rowSel)});
    const header = row?.closest('.ua-section-head, .dev-label, .sec-label') ?? toggle?.closest('.ua-section-head, .dev-label, .sec-label');
    const first = document.querySelector(${JSON.stringify(cfg.firstItemSel)});
    const main = document.querySelector(${JSON.stringify(mobile ? '.appmain' : '.ua-main')});
    const hr = header?.getBoundingClientRect();
    const hs = header ? getComputedStyle(header) : null;
    const fr = first?.getBoundingClientRect();
    const tr = toggle?.getBoundingClientRect();
    // 图标按钮视觉宽固定 24u，用实宽 / 24 反推 u（--u 是未求值的 CSS 表达式，parseFloat 读不到 px）。
    const scale = ${mobile ? '(tr && tr.width > 0 ? tr.width / 24 : 1)' : '1'};
    const rr = row?.getBoundingClientRect();
    const surf = document.querySelector(${JSON.stringify(surfaceSel)});
    const ss = surf ? getComputedStyle(surf) : null;
    const sr = surf?.getBoundingClientRect();
    const input = document.querySelector(${JSON.stringify(inputSel)});
    const ir = input?.getBoundingClientRect();
    const clear = document.querySelector(${JSON.stringify(clearSel)});
    const cr = clear?.getBoundingClientRect();
    const title = header?.querySelector(${JSON.stringify(cfg.titleSel ?? '.ua-title-text, .ll-text, .sec-title > span:first-child')});
    const titleLine = (() => {
      if (!title) return null;
      const range = document.createRange();
      range.selectNodeContents(title);
      const rr = range.getBoundingClientRect();
      const lh = parseFloat(getComputedStyle(title).lineHeight);
      const half = Math.max(0, (lh - rr.height) / 2);
      return { top: rr.top - half, bottom: rr.bottom + half, center: rr.top - half + lh / 2 };
    })();
    const count = ${JSON.stringify(cfg.countSel ?? '')} ? document.querySelector(${JSON.stringify(cfg.countSel ?? '')}) : null;
    const coveredAt = (el) => {
      if (!el || !row) return null;
      const r = el.getBoundingClientRect();
      if (!r.width && !r.height) return false;
      const hit = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
      return !!hit && row.contains(hit);
    };
    const padL = hs ? parseFloat(hs.paddingLeft) || 0 : 0;
    const padR = hs ? parseFloat(hs.paddingRight) || 0 : 0;
    return {
      scale,
      hasRow: !!row,
      header: hr ? {
        left: hr.left, right: hr.right, top: hr.top, bottom: hr.bottom, width: hr.width, height: hr.height,
        contentLeft: hr.left + padL, contentRight: hr.right - padR, contentWidth: hr.width - padL - padR,
        overflow: header.scrollWidth - header.clientWidth,
      } : null,
      firstTop: fr ? fr.top : null,
      toggleRect: tr ? { left: tr.left, right: tr.right, top: tr.top, bottom: tr.bottom, width: tr.width, height: tr.height } : null,
      titleRect: title ? (() => { const b = title.getBoundingClientRect(); return { left: b.left, right: b.right, top: b.top, bottom: b.bottom, width: b.width, height: b.height }; })() : null,
      titleLine,
      row: rr ? { left: rr.left, right: rr.right, top: rr.top, bottom: rr.bottom, width: rr.width, height: rr.height } : null,
      rowPosition: row ? getComputedStyle(row).position : '',
      rowZ: row ? getComputedStyle(row).zIndex : '',
      rowRadius: row ? parseFloat(getComputedStyle(row).borderRadius) : null,
      surface: surf ? {
        borderColor: ss.borderColor,
        boxShadow: ss.boxShadow,
        radius: parseFloat(ss.borderRadius),
        opacity: parseFloat(ss.opacity),
        zIndex: ss.zIndex,
        rect: sr ? { left: sr.left, right: sr.right, top: sr.top, bottom: sr.bottom, width: sr.width, height: sr.height } : null,
      } : null,
      inputRect: ir ? { left: ir.left, right: ir.right, top: ir.top, bottom: ir.bottom, width: ir.width, height: ir.height } : null,
      inputStyle: input ? (() => {
        const cs = getComputedStyle(input);
        const ps = getComputedStyle(input, '::placeholder');
        return {
          fontSize: parseFloat(cs.fontSize),
          fontFamily: cs.fontFamily,
          fontWeight: cs.fontWeight,
          lineHeight: parseFloat(cs.lineHeight) || 0,
          paddingTop: parseFloat(cs.paddingTop) || 0,
          paddingBottom: parseFloat(cs.paddingBottom) || 0,
          paddingLeft: parseFloat(cs.paddingLeft),
          paddingRight: parseFloat(cs.paddingRight),
          borderTopWidth: parseFloat(cs.borderTopWidth) || 0,
          radius: parseFloat(cs.borderRadius),
          opacity: parseFloat(cs.opacity),
          position: cs.position,
          zIndex: cs.zIndex,
          placeholderFontSize: ps ? parseFloat(ps.fontSize) : null,
          placeholderFontFamily: ps ? ps.fontFamily : '',
        };
      })() : null,
      bodyFont: getComputedStyle(document.querySelector(${JSON.stringify(mobile ? '.app' : 'body')})).fontFamily,
      clear: clear && cr ? {
        label: clear.getAttribute('aria-label') ?? '',
        title: clear.getAttribute('title') ?? '',
        rect: { left: cr.left, right: cr.right, top: cr.top, bottom: cr.bottom, width: cr.width, height: cr.height },
        before: (() => {
          const c = getComputedStyle(clear, '::before');
          return {
            left: parseFloat(c.left) || 0, right: parseFloat(c.right) || 0,
            top: parseFloat(c.top) || 0, bottom: parseFloat(c.bottom) || 0,
          };
        })(),
      } : null,
      focused: !!input && document.activeElement === input,
      focusedIcon: !!toggle && document.activeElement === toggle,
      titleCovered: coveredAt(title),
      toggleCovered: coveredAt(toggle),
      countCovered: count ? coveredAt(count) : null,
      hostActive: !!header && header.hasAttribute('data-search-active'),
      siblings: header ? [...header.children].filter((el) => el !== row).map((el) => ({
        opacity: parseFloat(getComputedStyle(el).opacity),
        inert: el.hasAttribute('inert'),
        pointer: getComputedStyle(el).pointerEvents,
      })) : [],
      pageOverflow: document.documentElement.scrollWidth - window.innerWidth,
      mainOverflow: main ? main.scrollWidth - main.clientWidth : 0,
    };
  })()`);
}

/**
 * 安装即时开合探针：在触发动作前挂好捕获阶段监听，并在动作完成后连续多帧 rAF
 * 采样完整状态（几何 / 焦点 / 标题隐藏 / 溢出 / 动画）。
 * 用于断言展开与收起第一帧即终态、无中间帧、无过渡或 WAAPI 动画。
 */
async function installImmediateProbe(cdp, cfg, trigger) {
  const mobile = cfg.platform === 'mobile';
  const rowSel = `#${cfg.rowId}`;
  const inputSel = `${rowSel} .${mobile ? 'dev-search-input' : 'ua-dev-search-input'}`;
  const clearSel = `${rowSel} .${mobile ? 'dev-search-clear' : 'ua-dev-search-clear'}`;
  const surfaceSel = `${rowSel} .${mobile ? 'dev-search-surface' : 'ua-dev-search-surface'}`;
  const iconSel = `${rowSel} .${mobile ? 'dev-search-ic' : 'ua-dev-search-ic'}`;
  const eventType = trigger.type === 'keydown' ? 'keydown' : trigger.type === 'focusout' ? 'focusout' : 'click';
  await cdp.eval(`(() => {
    window.__immediateGen = (window.__immediateGen || 0) + 1;
    const gen = window.__immediateGen;
    const rowSel = ${JSON.stringify(rowSel)};
    const inputSel = ${JSON.stringify(inputSel)};
    const clearSel = ${JSON.stringify(clearSel)};
    const surfaceSel = ${JSON.stringify(surfaceSel)};
    const iconSel = ${JSON.stringify(iconSel)};
    const toggleSel = ${JSON.stringify(cfg.toggleSel)};
    const firstSel = ${JSON.stringify(cfg.firstItemSel)};
    const mainSel = ${JSON.stringify(mobile ? '.appmain' : '.ua-main')};
    const titleSel = ${JSON.stringify(cfg.titleSel ?? '.ua-title-text, .ll-text, .sec-title > span:first-child')};
    const countSel = ${JSON.stringify(cfg.countSel ?? '')};
    const expectOpen = ${JSON.stringify(trigger.expectOpen === true)};
    const probe = { gen, triggerAt: 0, shots: {}, done: false, tokens: null, readyAt: null };
    window.__immediateProbe = probe;
    const initialHost = document.querySelector(toggleSel)?.closest('.ua-section-head, .dev-label, .sec-label');
    const probeColor = (apply) => {
      const el = document.createElement('span');
      apply(el);
      document.body.appendChild(el);
      const cs = getComputedStyle(el);
      const out = { bg: cs.backgroundColor, border: cs.borderTopColor };
      el.remove();
      return out;
    };
    probe.tokens = {
      accentSoft: probeColor((el) => { el.style.background = 'var(--accent-soft)'; }),
      surface: probeColor((el) => { el.style.background = 'var(--surface)'; }),
      border: probeColor((el) => { el.style.border = '1px solid var(--border)'; }),
      accent: probeColor((el) => { el.style.border = '1px solid var(--accent)'; }),
    };
    const rectOf = (el) => {
      if (!el) return null;
      const r = el.getBoundingClientRect();
      return { left: r.left, right: r.right, top: r.top, bottom: r.bottom, width: r.width, height: r.height };
    };
    const lineOf = (el) => {
      if (!el) return null;
      const range = document.createRange();
      range.selectNodeContents(el);
      const rr = range.getBoundingClientRect();
      const lh = parseFloat(getComputedStyle(el).lineHeight);
      const half = Math.max(0, (lh - rr.height) / 2);
      return { top: rr.top - half, bottom: rr.bottom + half, center: rr.top - half + lh / 2 };
    };
    const maxTransitionMs = (cs) => {
      if (!cs) return 0;
      const parse = (v) => v.split(',').map((part) => parseFloat(part) || 0);
      const durs = parse(cs.transitionDuration);
      const delays = parse(cs.transitionDelay);
      return Math.max(0, ...durs.map((d, i) => d + (delays[i] ?? delays[0] ?? 0)));
    };
    const snapshot = (label) => {
      const toggle = document.querySelector(toggleSel);
      const row = document.querySelector(rowSel);
      const host = row?.parentElement ?? toggle?.closest('.ua-section-head, .dev-label, .sec-label');
      const first = document.querySelector(firstSel);
      const main = document.querySelector(mainSel);
      const input = document.querySelector(inputSel);
      const surf = document.querySelector(surfaceSel);
      const clear = document.querySelector(clearSel);
      const ic = document.querySelector(iconSel);
      const title = host?.querySelector(titleSel);
      const count = countSel ? document.querySelector(countSel) : null;
      const hr = rectOf(host);
      const rr = rectOf(row);
      const ir = rectOf(input);
      const sr = rectOf(surf);
      const tr = rectOf(toggle);
      const fr = rectOf(first);
      const hs = host ? getComputedStyle(host) : null;
      const rs = row ? getComputedStyle(row) : null;
      const ss = surf ? getComputedStyle(surf) : null;
      const ins = input ? getComputedStyle(input) : null;
      const cls = clear ? getComputedStyle(clear) : null;
      const ics = ic ? getComputedStyle(ic) : null;
      const padL = hs ? parseFloat(hs.paddingLeft) || 0 : 0;
      const padR = hs ? parseFloat(hs.paddingRight) || 0 : 0;
      const kids = host ? [...host.children].filter((el) => el !== row) : [];
      let inRowAnims = 0;
      let siblingAnims = 0;
      let relatedAnims = 0;
      for (const anim of document.getAnimations()) {
        const t = anim.effect && anim.effect.target;
        if (!t) continue;
        let props = '';
        if (typeof anim.transitionProperty === 'string') props = anim.transitionProperty;
        else if (anim.effect && typeof anim.effect.getKeyframes === 'function') {
          props = anim.effect.getKeyframes().flatMap((kf) => Object.keys(kf)).join(',');
        }
        const affectsOpacity = /(^|,)(opacity|all)(,|$)/.test(props);
        const running = anim.playState !== 'finished';
        const isToggle = !!(toggle && (t === toggle || toggle.contains(t)));
        const inRow = !!(row && (t === row || row.contains(t)));
        const inHost = !!(host && (t === host || host.contains(t)));
        if (inRow) inRowAnims += 1;
        if (inRow && running) relatedAnims += 1;
        if (host && t !== host && !inRow && !isToggle && host.contains(t) && affectsOpacity && running) {
          siblingAnims += 1;
          relatedAnims += 1;
        }
      }
      const rowAnims = row ? row.getAnimations().length : 0;
      const childAnims = [row, surf, input, clear, ic].filter(Boolean).reduce((n, el) => n + el.getAnimations().length, 0);
      const coveredAt = (el) => {
        if (!el || !row) return false;
        const r = el.getBoundingClientRect();
        if (!r.width && !r.height) return false;
        const hit = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
        return !!hit && row.contains(hit);
      };
      return {
        label,
        t: probe.triggerAt ? performance.now() - probe.triggerAt : 0,
        tokens: probe.tokens,
        bodyFont: getComputedStyle(document.querySelector(${JSON.stringify(mobile ? '.app' : 'body')})).fontFamily,
        hasRow: !!row,
        hostRect: hr,
        header: hr && hs ? {
          top: hr.top,
          bottom: hr.bottom,
          height: hr.height,
          contentLeft: hr.left + padL,
          contentRight: hr.right - padR,
          contentWidth: hr.width - padL - padR,
          overflow: host.scrollWidth - host.clientWidth,
        } : null,
        firstTop: fr ? fr.top : null,
        toggle: tr,
        title: rectOf(title),
        titleLine: lineOf(title),
        toggleAria: toggle?.getAttribute('aria-expanded') ?? '',
        row: rr,
        rowStyle: rs ? {
          position: rs.position,
          zIndex: rs.zIndex,
          radius: parseFloat(rs.borderRadius),
          background: rs.backgroundColor,
          opacity: parseFloat(rs.opacity),
          visibility: rs.visibility,
          transitionMs: maxTransitionMs(rs),
          animationName: rs.animationName,
          animationDuration: rs.animationDuration,
        } : null,
        surface: surf ? {
          rect: sr,
          radius: parseFloat(ss.borderRadius),
          background: ss.backgroundColor,
          borderColor: ss.borderColor,
          boxShadow: ss.boxShadow,
          opacity: parseFloat(ss.opacity),
          zIndex: ss.zIndex,
          transitionMs: maxTransitionMs(ss),
          animationName: ss.animationName,
        } : null,
        input: input ? {
          rect: ir,
          opacity: parseFloat(ins.opacity),
          fontSize: parseFloat(ins.fontSize),
          fontFamily: ins.fontFamily,
          fontWeight: ins.fontWeight,
          lineHeight: parseFloat(ins.lineHeight) || 0,
          paddingTop: parseFloat(ins.paddingTop) || 0,
          paddingBottom: parseFloat(ins.paddingBottom) || 0,
          paddingLeft: parseFloat(ins.paddingLeft),
          paddingRight: parseFloat(ins.paddingRight),
          borderTopWidth: parseFloat(ins.borderTopWidth) || 0,
          radius: parseFloat(ins.borderRadius),
          position: ins.position,
          zIndex: ins.zIndex,
          caretColor: ins.caretColor,
          transitionMs: maxTransitionMs(ins),
          animationName: ins.animationName,
          placeholder: input.getAttribute('placeholder') ?? '',
          aria: input.getAttribute('aria-label') ?? '',
        } : null,
        focused: !!input && document.activeElement === input,
        focusedIcon: !!toggle && document.activeElement === toggle,
        clear: clear ? {
          rect: rectOf(clear),
          label: clear.getAttribute('aria-label') ?? '',
          title: clear.getAttribute('title') ?? '',
          opacity: parseFloat(cls.opacity),
          transitionMs: maxTransitionMs(cls),
          animationName: cls.animationName,
        } : null,
        iconRect: rectOf(ic),
        iconStyle: ics ? { width: parseFloat(ics.width), height: parseFloat(ics.height) } : null,
        titleCovered: coveredAt(title),
        toggleCovered: coveredAt(toggle),
        countCovered: count ? coveredAt(count) : false,
        hostActive: !!host && host.hasAttribute('data-search-active'),
        siblings: kids.map((el) => {
          const ks = getComputedStyle(el);
          return {
            opacity: parseFloat(ks.opacity),
            inert: el.hasAttribute('inert'),
            pointer: ks.pointerEvents,
            transitionMs: maxTransitionMs(ks),
          };
        }),
        animations: {
          inRow: inRowAnims,
          siblings: siblingAnims,
          related: relatedAnims,
          row: rowAnims,
          child: childAnims,
        },
        pageOverflow: document.documentElement.scrollWidth - window.innerWidth,
        mainOverflow: main ? main.scrollWidth - main.clientWidth : 0,
      };
    };
    const isReady = () => {
      const row = document.querySelector(rowSel);
      if (expectOpen) {
        const input = document.querySelector(inputSel);
        const host = row?.closest('.ua-section-head, .dev-label, .sec-label');
        return !!(row && input && document.activeElement === input && host?.hasAttribute('data-search-active'));
      }
      return !!initialHost && !document.querySelector(rowSel) &&
        !initialHost.hasAttribute('data-search-active') &&
        [...initialHost.children].every((el) => !el.hasAttribute('inert'));
    };
    const markReady = () => {
      if (probe.readyAt !== null || !probe.triggerAt || !scheduled) return;
      if (isReady()) probe.readyAt = performance.now();
    };
    let observer = null;
    let scheduled = false;
    const arm = () => {
      if (scheduled) return;
      scheduled = true;
      probe.triggerAt = performance.now();
      if (initialHost && typeof MutationObserver !== 'undefined') {
        observer = new MutationObserver(markReady);
        observer.observe(initialHost, {
          childList: true,
          subtree: true,
          attributes: true,
          attributeFilter: ['data-search-active', 'inert'],
        });
      }
      window.addEventListener('focusin', markReady, true);
      Promise.resolve().then(markReady).then(markReady).then(markReady);
      const sampleFrames = (index) => {
        requestAnimationFrame(() => {
          if (window.__immediateGen !== gen) return;
          markReady();
          const label = 'frame' + index;
          probe.shots[label] = snapshot(label);
          if (index >= 7) {
            observer?.disconnect();
            window.removeEventListener('focusin', markReady, true);
            probe.done = true;
            return;
          }
          sampleFrames(index + 1);
        });
      };
      sampleFrames(1);
    };
    const onClick = (e) => {
      const t = e.target;
      if (!(t instanceof Element)) return;
      if (!t.closest(${JSON.stringify(trigger.selector ?? '__never__')})) return;
      remove();
      arm();
    };
    const onKey = (e) => {
      if (e.key !== ${JSON.stringify(trigger.key ?? '')}) return;
      remove();
      arm();
    };
    const onFocusOut = (e) => {
      const t = e.target;
      if (!(t instanceof Element) || !t.matches(inputSel)) return;
      remove();
      arm();
    };
    const eventType = ${JSON.stringify(eventType)};
    const listener = eventType === 'click' ? onClick : eventType === 'keydown' ? onKey : onFocusOut;
    const remove = () => window.removeEventListener(eventType, listener, true);
    window.addEventListener(eventType, listener, true);
  })()`);
}

async function readImmediateProbe(cdp) {
  await cdp.waitFor(`window.__immediateProbe?.done === true`, '即时探针采样完成');
  return cdp.eval(`(() => {
    const probe = window.__immediateProbe;
    window.__immediateGen = (window.__immediateGen || 0) + 1;
    return probe;
  })()`);
}

/** 展开终态逐项断言：每帧（微任务 / 首帧 / 次帧）都必须已是完整终态。 */
function assertImmediateOpenSnapshot(s, cfg, { scale, before, label, prefix, expectClearLabel }) {
  const tag = `${prefix}：${label}`;
  const rowCenter = s.row ? (s.row.top + s.row.bottom) / 2 : null;
  const headerCenter = s.header ? (s.header.top + s.header.bottom) / 2 : null;
  const titleCenter = s.titleLine ? s.titleLine.center : null;
  const toggleCenter = s.toggle ? (s.toggle.top + s.toggle.bottom) / 2 : null;
  const ring = /0px 0px 0px ([\d.]+)px/.exec(s.surface?.boxShadow ?? '');
  const ringWidth = ring ? parseFloat(ring[1]) : null;
  const inputCenter = s.input?.rect ? (s.input.rect.top + s.input.rect.bottom) / 2 : null;
  const inputLineCenter = s.input?.rect
    ? s.input.rect.top + s.input.borderTopWidth + s.input.paddingTop + s.input.lineHeight / 2
    : null;
  assert(s.hasRow && s.row && s.hostRect && s.header, `${tag}：搜索行已挂载可测`, JSON.stringify({ hasRow: s.hasRow, row: s.row, header: s.header }));
  assert(s.rowStyle && s.rowStyle.position === 'absolute' && parseInt(s.rowStyle.zIndex, 10) > 0,
    `${tag}：搜索行是绝对定位覆盖层且层级在标题之上`, JSON.stringify(s.rowStyle));
  assert(s.row && s.header && Math.abs(s.row.width - s.header.contentWidth) <= 0.6,
    `${tag}：覆盖层横向铺满标题行内容宽`, JSON.stringify({ row: s.row, header: s.header }));
  assert(s.row && s.header && Math.abs(s.row.left - s.header.contentLeft) <= 0.6 && Math.abs(s.row.right - s.header.contentRight) <= 0.6,
    `${tag}：覆盖层左右贴齐标题行内容盒`, JSON.stringify({ row: s.row, header: s.header }));
  assert(s.row && Math.abs(s.row.height - 32 * scale) <= 0.6,
    `${tag}：搜索行高 32/32u`, JSON.stringify({ height: s.row?.height, scale }));
  assert(s.rowStyle && Math.abs(s.rowStyle.radius - 8 * scale) <= 0.6,
    `${tag}：搜索行圆角 8/8u`, JSON.stringify({ radius: s.rowStyle?.radius, scale }));
  assert(s.surface && s.surface.rect && s.row &&
    Math.abs(s.surface.radius - 8 * scale) <= 0.6 &&
    Math.abs(s.surface.rect.width - s.row.width) <= 1 &&
    Math.abs(s.surface.rect.height - s.row.height) <= 1,
    `${tag}：表面层同尺寸同圆角 8/8u`, JSON.stringify({ surface: s.surface, row: s.row }));
  assert(s.surface && s.tokens && s.surface.background === s.tokens.surface.bg && s.surface.opacity === 1,
    `${tag}：表面层为不透明 --surface`, JSON.stringify({ bg: s.surface?.background, expected: s.tokens?.surface?.bg, opacity: s.surface?.opacity }));
  assert(s.rowStyle && s.tokens && s.rowStyle.background === s.tokens.surface.bg && s.rowStyle.opacity === 1 && s.rowStyle.visibility !== 'hidden',
    `${tag}：搜索行即时可见且底色为 --surface（非淡色圆底）`, JSON.stringify({ rowBg: s.rowStyle?.background, accentSoft: s.tokens?.accentSoft?.bg, opacity: s.rowStyle?.opacity, visibility: s.rowStyle?.visibility }));
  assert(rowCenter !== null && titleCenter !== null && toggleCenter !== null &&
    Math.abs(rowCenter - titleCenter) <= 0.5 && Math.abs(rowCenter - toggleCenter) <= 0.5 &&
    Math.abs(titleCenter - toggleCenter) <= 0.5,
    `${tag}：搜索行垂直中心对齐标题文字/图标中心线（≤0.5px）`,
    JSON.stringify({ rowCenter, titleCenter, toggleCenter, headerCenter }));
  assert(s.row && s.header && s.toggle && rowCenter !== null &&
    Math.abs((rowCenter - s.row.top) - (s.row.bottom - rowCenter)) <= 0.1 &&
    Math.abs((rowCenter - s.row.top) - 16 * scale) <= 0.1 &&
    Math.abs((s.row.top - s.header.top) - 11 * scale) <= 0.6 &&
    Math.abs((s.header.bottom - s.row.bottom) - 3 * scale) <= 0.6 &&
    Math.abs((s.toggle.top - s.row.top) - 4 * scale) <= 0.6 &&
    Math.abs((s.row.bottom - s.toggle.bottom) - 4 * scale) <= 0.6 &&
    s.row.top >= s.header.top - 0.05 && s.row.bottom <= s.header.bottom + 0.05,
    `${tag}：搜索行 32/32u 在 46px/46u 标题盒内 top=11/11u、相对 24px 图标上下各多 4/4u、不越出标题盒`,
    JSON.stringify({ row: s.row, header: s.header, toggle: s.toggle, rowCenter, scale }));
  assert(s.row && s.firstTop !== null &&
    s.row.bottom <= s.firstTop + 0.05 &&
    s.firstTop - s.row.bottom >= 3 * scale - 0.6 &&
    ringWidth !== null && s.firstTop - (s.row.bottom + ringWidth) >= 1 * scale - 0.6,
    `${tag}：覆盖层不压下方首行且首内容净距 ≥3/3u、焦点环外 ≥1/1u`,
    JSON.stringify({ rowBottom: s.row?.bottom, firstTop: s.firstTop, ringWidth, scale }));
  assert(s.focused === true, `${tag}：输入框即时聚焦`, JSON.stringify({ focused: s.focused }));
  assert(ring && Math.abs(parseFloat(ring[1]) - 2 * scale) <= 0.25 && s.surface && s.tokens && s.surface.borderColor === s.tokens.accent.border,
    `${tag}：聚焦时 --accent 边框 + 2/2u 焦点环`, JSON.stringify({ shadow: s.surface?.boxShadow, border: s.surface?.borderColor, accent: s.tokens?.accent?.border, scale }));
  assert(s.input && s.surface && s.input.position !== 'static' && parseFloat(s.input.zIndex) > parseFloat(s.surface.zIndex) && s.input.opacity === 1,
    `${tag}：输入框位于表面层之上且不透明`, JSON.stringify({ input: s.input, surfaceZ: s.surface?.zIndex }));
  assert(s.input &&
    Math.abs(s.input.fontSize - 12 * scale) <= 0.6 &&
    s.input.fontFamily === s.bodyFont && s.input.fontWeight === '400' &&
    Math.abs(s.input.lineHeight - 18 * scale) <= 0.6 &&
    Math.abs(s.input.paddingTop - 7 * scale) <= 0.6 &&
    Math.abs(s.input.paddingBottom - 7 * scale) <= 0.6 &&
    Math.abs(s.input.radius - 8 * scale) <= 0.6,
    `${tag}：输入框字号 12 / 正文字体 / 行高 18 / 上下 7 / 圆角 8`,
    JSON.stringify({
      fontSize: s.input?.fontSize,
      fontFamily: s.input?.fontFamily === s.bodyFont,
      fontWeight: s.input?.fontWeight,
      lineHeight: s.input?.lineHeight,
      paddingTop: s.input?.paddingTop,
      paddingBottom: s.input?.paddingBottom,
      radius: s.input?.radius,
      scale,
    }));
  assert(s.input && Math.abs(s.input.paddingLeft - 35 * scale) <= 0.6 && Math.abs(s.input.paddingRight - 12 * scale) <= 0.6,
    `${tag}：输入框左 35 右 12 内边距`, JSON.stringify({ left: s.input?.paddingLeft, right: s.input?.paddingRight, scale }));
  assert(s.input?.rect && s.row && Math.abs(s.input.rect.width - s.row.width) <= 1 && Math.abs(s.input.rect.height - 32 * scale) <= 0.6,
    `${tag}：输入框全宽 32/32u`, JSON.stringify({ inputRect: s.input?.rect, row: s.row, scale }));
  assert(inputLineCenter !== null && inputCenter !== null && rowCenter !== null && titleCenter !== null && toggleCenter !== null &&
    Math.abs(inputLineCenter - inputCenter) <= 0.5 &&
    Math.abs(inputCenter - rowCenter) <= 0.5 &&
    Math.abs(inputCenter - titleCenter) <= 0.5 && Math.abs(inputCenter - toggleCenter) <= 0.5,
    `${tag}：输入框文字行中心与框中心/搜索行中心/标题文字中心一致（≤0.5px）`,
    JSON.stringify({ inputLineCenter, inputCenter, rowCenter, titleCenter, toggleCenter, scale }));
  assert(s.clear && s.clear.rect && Math.abs(s.clear.rect.width - 28 * scale) <= 0.6 && Math.abs(s.clear.rect.height - 28 * scale) <= 0.6 && s.clear.opacity === 1,
    `${tag}：✕ 视觉 28/28u 且不透明`, JSON.stringify({ clear: s.clear, scale }));
  assert(s.clear && s.clear.rect && s.row &&
    Math.abs((s.clear.rect.top + s.clear.rect.bottom) / 2 - rowCenter) <= 0.5 &&
    Math.abs((s.clear.rect.top - s.row.top) - 2 * scale) <= 0.6 &&
    Math.abs((s.row.bottom - s.clear.rect.bottom) - 2 * scale) <= 0.6,
    `${tag}：✕ 视觉在 32/32u 搜索条内居中（上下各 2/2u）`,
    JSON.stringify({ clear: s.clear?.rect, row: s.row, scale }));
  assert(s.clear && (!expectClearLabel || (s.clear.label === expectClearLabel && s.clear.title === expectClearLabel)),
    `${tag}：✕ 语义标签正确`, JSON.stringify({ label: s.clear?.label, title: s.clear?.title }));
  assert(s.clear && s.row && s.clear.rect.left >= s.row.left - 0.6 && s.clear.rect.right <= s.row.right + 0.6 && s.clear.rect.top >= s.row.top - 0.6 && s.clear.rect.bottom <= s.row.bottom + 0.6,
    `${tag}：✕ 不溢出搜索条`, JSON.stringify({ clear: s.clear?.rect, row: s.row }));
  assert(s.iconRect && s.iconStyle && s.row &&
    Math.abs(s.iconStyle.width - 16 * scale) <= 0.6 && Math.abs(s.iconStyle.height - 16 * scale) <= 0.6 &&
    Math.abs((s.iconRect.left + s.iconRect.right) / 2 - (s.row.left + 20 * scale)) <= 0.6 &&
    Math.abs((s.iconRect.top + s.iconRect.bottom) / 2 - rowCenter) <= 0.5,
    `${tag}：放大镜 16/16u 位于左侧插槽且垂直居中`, JSON.stringify({ iconRect: s.iconRect, iconStyle: s.iconStyle, row: s.row, rowCenter, scale }));
  assert(s.hostActive === true && s.siblings.length > 0 &&
    s.siblings.every((item) => item.opacity <= 0.05 && item.inert && item.pointer === 'none' && item.transitionMs <= 0.01),
    `${tag}：标题/图标原体/计数/右侧按钮即时隐藏且不可点`, JSON.stringify({ hostActive: s.hostActive, siblings: s.siblings }));
  assert(s.titleCovered === true && s.toggleCovered === true && s.countCovered === true,
    `${tag}：原标题/图标/计数被覆盖层盖住不可误点`, JSON.stringify({ title: s.titleCovered, toggle: s.toggleCovered, count: s.countCovered }));
  assert(s.toggleAria === 'true', `${tag}：图标 aria-expanded=true`, JSON.stringify({ aria: s.toggleAria }));
  assert(s.header && before.header &&
    Math.abs(s.header.height - before.header.height) <= 0.01 &&
    Math.abs(s.header.top - before.header.top) <= 0.01 &&
    Math.abs((s.firstTop ?? NaN) - before.firstTop) <= 0.01,
    `${tag}：展开前后标题行与下方首行 top 0px 不变`, JSON.stringify({ before: { header: before.header, firstTop: before.firstTop }, after: { header: s.header, firstTop: s.firstTop } }));
  assert(s.pageOverflow <= 1 && s.mainOverflow <= 1 && s.header && s.header.overflow <= 1,
    `${tag}：展开态无横向溢出`, JSON.stringify({ page: s.pageOverflow, main: s.mainOverflow, host: s.header?.overflow }));
  assert(s.animations.row === 0 && s.animations.child === 0 && s.animations.inRow === 0,
    `${tag}：搜索行及其子元素无 WAAPI/过渡动画在跑`, JSON.stringify(s.animations));
  assert(s.animations.siblings === 0 && s.animations.related === 0,
    `${tag}：document.getAnimations 无相关搜索/标题动画`, JSON.stringify(s.animations));
  assert(s.rowStyle && s.surface && s.input && s.clear &&
    s.rowStyle.transitionMs <= 0.01 && s.surface.transitionMs <= 0.01 && s.input.transitionMs <= 0.01 && s.clear.transitionMs <= 0.01,
    `${tag}：搜索行相关元素无 transition 时长`, JSON.stringify({ row: s.rowStyle?.transitionMs, surface: s.surface?.transitionMs, input: s.input?.transitionMs, clear: s.clear?.transitionMs }));
  assert(s.rowStyle && s.surface && s.input && s.clear &&
    s.rowStyle.animationName === 'none' && s.surface.animationName === 'none' && s.input.animationName === 'none' && s.clear.animationName === 'none',
    `${tag}：搜索行相关元素无 CSS animation`, JSON.stringify({ row: s.rowStyle?.animationName, surface: s.surface?.animationName, input: s.input?.animationName, clear: s.clear?.animationName }));
  assert(s.input && s.input.caretColor !== 'rgba(0, 0, 0, 0)',
    `${tag}：输入框光标可见`, JSON.stringify({ caretColor: s.input?.caretColor }));
}

/** 收起终态逐项断言：每帧（微任务 / 首帧 / 次帧）都必须已卸载并恢复标题行。 */
function assertImmediateCloseSnapshot(s, cfg, { before, label, prefix, expectIconFocus, expectRestoredSnapshot }) {
  const tag = `${prefix}：${label}`;
  assert(s.hasRow === false && s.row === null, `${tag}：搜索行当帧卸载`, JSON.stringify({ hasRow: s.hasRow, row: s.row }));
  assert(s.input === null && s.clear === null && s.surface === null, `${tag}：输入框/✕/表面层一并移除`, JSON.stringify({ input: !!s.input, clear: !!s.clear, surface: !!s.surface }));
  assert(s.header && before.header &&
    Math.abs(s.header.height - before.header.height) <= 0.01 &&
    Math.abs(s.header.top - before.header.top) <= 0.01 &&
    Math.abs((s.firstTop ?? NaN) - before.firstTop) <= 0.01,
    `${tag}：收起前后标题行与下方首行 top 0px 不变`, JSON.stringify({ before: { header: before.header, firstTop: before.firstTop }, after: { header: s.header, firstTop: s.firstTop } }));
  assert(s.hostActive === false, `${tag}：标题行隐藏态属性已移除`, JSON.stringify({ hostActive: s.hostActive }));
  assert(s.siblings.length > 0 && s.siblings.every((item) => !item.inert),
    `${tag}：标题/计数/右侧按钮即时恢复可交互（移除 inert）`, JSON.stringify(s.siblings));
  assert(s.siblings.length > 0 && s.siblings.every((item) => item.opacity >= 0.99 && item.pointer !== 'none'),
    `${tag}：标题/计数/右侧按钮即时恢复可见可点（无淡回）`, JSON.stringify(s.siblings));
  assert(s.siblings.length > 0 && s.siblings.every((item) => item.transitionMs <= 0.01),
    `${tag}：标题行恢复无 transition`, JSON.stringify(s.siblings));
  assert(s.toggleAria === 'false', `${tag}：图标 aria-expanded=false`, JSON.stringify({ aria: s.toggleAria }));
  if (expectIconFocus) {
    assert(s.focusedIcon === true, `${tag}：焦点已还给图标按钮`, JSON.stringify({ focusedIcon: s.focusedIcon }));
  } else {
    assert(s.focusedIcon === false && s.focused === false, `${tag}：失焦收起不抢焦点`, JSON.stringify({ focusedIcon: s.focusedIcon, focused: s.focused }));
  }
  assert(s.toggleCovered === false && s.titleCovered === false,
    `${tag}：原标题与图标不再被覆盖层遮挡`, JSON.stringify({ toggle: s.toggleCovered, title: s.titleCovered }));
  assert(s.pageOverflow <= 1 && s.mainOverflow <= 1 && s.header && s.header.overflow <= 1,
    `${tag}：收起态无横向溢出`, JSON.stringify({ page: s.pageOverflow, main: s.mainOverflow, host: s.header?.overflow }));
  assert(s.animations.row === 0 && s.animations.child === 0 && s.animations.inRow === 0,
    `${tag}：收起后搜索行无残留 WAAPI/过渡动画`, JSON.stringify(s.animations));
  assert(s.animations.siblings === 0 && s.animations.related === 0,
    `${tag}：收起后 document.getAnimations 无相关标题动画（无淡回）`, JSON.stringify(s.animations));
  if (expectRestoredSnapshot) {
    assert(expectRestoredSnapshot.hasRow === false && expectRestoredSnapshot.focusedIcon === false && !expectRestoredSnapshot.focused,
      `${tag}：收起后重新检查态一致`, JSON.stringify(expectRestoredSnapshot));
  }
}

/**
 * 搜索覆盖层的核心验收（无动画版）：
 * 展开前 / 空 query 展开后 / 收起后下方首行 top 与标题行 0px 不变；
 * 点击后当帧（连续多帧 rAF）搜索行已是完整 34/8u 终态并聚焦、标题隐藏；
 * 关闭（空态 ✕ / Esc / 空失焦）当帧移除搜索行并恢复标题、焦点归还逻辑保持。
 */
async function verifySearchOverlayNoReflow(cdp, cfg) {
  const mobile = cfg.platform === 'mobile';
  const rowSel = `#${cfg.rowId}`;
  const inputSel = `${rowSel} .${mobile ? 'dev-search-input' : 'ua-dev-search-input'}`;
  const clearSel = `${rowSel} .${mobile ? 'dev-search-clear' : 'ua-dev-search-clear'}`;
  const before = await searchOverlaySnapshot(cdp, cfg);
  assert(!before.hasRow && before.firstTop != null,
    `${cfg.prefix}：默认收起且能测到下方首行`, JSON.stringify({ hasRow: before.hasRow, firstTop: before.firstTop }));
  const s = before.scale;

  // 1) 点击图标：连续多帧 rAF 都必须是完整终态（无中间帧、无动画）
  await installImmediateProbe(cdp, cfg, { type: 'click', selector: cfg.toggleSel, expectOpen: true });
  await cdp.click(cfg.toggleSel);
  const openProbe = await readImmediateProbe(cdp);
  const openStages = [1, 2, 3, 4, 5, 6, 7].map((n) => `frame${n}`);
  for (const stage of openStages) {
    const shot = openProbe.shots[stage];
    assert(!!shot, `${cfg.prefix}：展开 ${stage} 采样存在`, JSON.stringify({ stage, shots: Object.keys(openProbe.shots) }));
    if (!shot) continue;
    assertImmediateOpenSnapshot(shot, cfg, {
      scale: s,
      before,
      label: `展开 ${stage}`,
      prefix: cfg.prefix,
      expectClearLabel: '收起搜索',
    });
  }
  const openFrames = openStages.map((stage) => openProbe.shots[stage]).filter(Boolean);
  const openF1 = openFrames[0];
  const openMs = openProbe.readyAt !== null ? openProbe.readyAt - openProbe.triggerAt : NaN;
  assert(Number.isFinite(openMs) && openMs <= 16.7 && openF1?.hasRow && openF1?.focused,
    `${cfg.prefix}：点击到完整展开耗时同帧（实测 ${Number.isFinite(openMs) ? openMs.toFixed(2) : 'n/a'}ms）`,
    JSON.stringify({ ms: openMs, triggerAt: openProbe.triggerAt, readyAt: openProbe.readyAt, hasRow: openF1?.hasRow, focused: openF1?.focused }));
  assert(openFrames.length === openStages.length && openFrames.every((f) =>
    Math.abs(f.row.left - openF1.row.left) <= 0.01 && Math.abs(f.row.right - openF1.row.right) <= 0.01 &&
    Math.abs(f.row.top - openF1.row.top) <= 0.01 && Math.abs(f.row.bottom - openF1.row.bottom) <= 0.01),
    `${cfg.prefix}：展开连续 ${openStages.length} 帧无中间帧（矩形完全一致）`,
    JSON.stringify({ frames: openFrames.map((f) => f.row) }));

  const opened = await searchOverlaySnapshot(cdp, cfg);
  assert(opened.row && opened.rowPosition === 'absolute' && parseInt(opened.rowZ, 10) > 0,
    `${cfg.prefix}：搜索条是绝对定位覆盖层且层级在标题之上`,
    JSON.stringify({ position: opened.rowPosition, z: opened.rowZ }));
  assert(opened.row && opened.header &&
    Math.abs(opened.row.width - opened.header.contentWidth) <= 0.6 &&
    Math.abs(opened.row.left - opened.header.contentLeft) <= 0.6 &&
    Math.abs(opened.row.right - opened.header.contentRight) <= 0.6,
    `${cfg.prefix}：覆盖层横向铺满标题行内容宽`,
    JSON.stringify({ row: opened.row, header: opened.header }));
  assert(opened.row && Math.abs(opened.row.height - 32 * s) <= 0.6 &&
    opened.rowRadius !== null && Math.abs(opened.rowRadius - 8 * s) <= 0.6 &&
    opened.surface && Math.abs(opened.surface.radius - 8 * s) <= 0.6 &&
    opened.surface.rect && Math.abs(opened.surface.rect.width - opened.row.width) <= 1 && Math.abs(opened.surface.rect.height - opened.row.height) <= 1,
    `${cfg.prefix}：覆盖层 32 高 / 8 圆角（表面层同尺寸）`,
    JSON.stringify({ row: opened.row, rowRadius: opened.rowRadius, surface: opened.surface, scale: s }));
  const rowCenter = (opened.row.top + opened.row.bottom) / 2;
  const headerCenter = (opened.header.top + opened.header.bottom) / 2;
  const titleCenter = opened.titleLine ? opened.titleLine.center : null;
  const toggleCenter = opened.toggleRect ? (opened.toggleRect.top + opened.toggleRect.bottom) / 2 : null;
  assert(rowCenter !== null && titleCenter !== null && toggleCenter !== null &&
    Math.abs(rowCenter - titleCenter) <= 0.5 &&
    Math.abs(rowCenter - toggleCenter) <= 0.5 &&
    Math.abs(titleCenter - toggleCenter) <= 0.5,
    `${cfg.prefix}：覆盖层垂直中心对齐标题文字/图标中心线（≤0.5px）`,
    JSON.stringify({ rowCenter, titleCenter, toggleCenter, headerCenter, scale: s }));
  assert(opened.row && opened.header && opened.toggleRect &&
    Math.abs((rowCenter - opened.row.top) - (opened.row.bottom - rowCenter)) <= 0.1 &&
    Math.abs((rowCenter - opened.row.top) - 16 * s) <= 0.1 &&
    Math.abs(opened.header.height - 46 * s) <= 0.6 &&
    Math.abs(opened.row.top - opened.header.top - 11 * s) <= 0.6 &&
    Math.abs(opened.header.bottom - opened.row.bottom - 3 * s) <= 0.6 &&
    Math.abs(opened.toggleRect.top - opened.row.top - 4 * s) <= 0.6 &&
    Math.abs(opened.row.bottom - opened.toggleRect.bottom - 4 * s) <= 0.6 &&
    opened.row.top >= opened.header.top - 0.05 &&
    opened.row.bottom <= opened.header.bottom + 0.05,
    `${cfg.prefix}：标题盒 46/46u，覆盖层 32/32u 在盒内 top=11/11u、相对 24px 图标上下各多 4/4u`,
    JSON.stringify({ row: opened.row, header: opened.header, toggleRect: opened.toggleRect, rowCenter, scale: s }));
  assert(opened.header && opened.row &&
    opened.row.top < opened.header.bottom &&
    opened.row.bottom <= opened.firstTop + 0.05 &&
    opened.firstTop - opened.row.bottom >= 3 * s - 0.6,
    `${cfg.prefix}：覆盖层不压下方首行（首内容净距 ≥3/3u）`,
    JSON.stringify({ row: opened.row, headerBottom: opened.header.bottom, firstTop: opened.firstTop, scale: s }));
  assert(opened.row && opened.firstTop !== null &&
    opened.firstTop - (opened.row.bottom + 2 * s) >= 1 * s - 0.6,
    `${cfg.prefix}：2/2u 焦点环不接触下方首行（焦点环外净距 ≥1/1u）`,
    JSON.stringify({ row: opened.row, firstTop: opened.firstTop, scale: s }));
  assert(opened.titleCovered && opened.toggleCovered && opened.countCovered !== false,
    `${cfg.prefix}：原标题 / 计数 / 图标被覆盖层盖住不可误点`,
    JSON.stringify({ title: opened.titleCovered, toggle: opened.toggleCovered, count: opened.countCovered }));
  assert(opened.hostActive && opened.siblings.length > 0 &&
    opened.siblings.every((item) => item.opacity <= 0.05 && item.inert && item.pointer === 'none'),
    `${cfg.prefix}：展开后标题行其余内容隐藏、不可点、不可聚焦（inert + pointer-events:none）`,
    JSON.stringify({ hostActive: opened.hostActive, siblings: opened.siblings }));
  assert(opened.header &&
    Math.abs(opened.header.height - before.header.height) <= 0.01 &&
    Math.abs(opened.header.top - before.header.top) <= 0.01 &&
    Math.abs(opened.firstTop - before.firstTop) <= 0.01,
    `${cfg.prefix}：展开（空 query）标题行与下方首行 top 0px 不变`,
    JSON.stringify({ headerBefore: before.header, headerAfter: opened.header, firstBefore: before.firstTop, firstAfter: opened.firstTop }));
  assert(opened.clear && opened.clear.label === '收起搜索' && opened.clear.title === '收起搜索',
    `${cfg.prefix}：空 query 时右侧 ✕ 变为「收起搜索」`,
    JSON.stringify(opened.clear));
  assert(opened.clear &&
    Math.abs(opened.clear.rect.width - 28 * s) <= 0.6 &&
    Math.abs(opened.clear.rect.height - 28 * s) <= 0.6 &&
    (opened.clear.rect.width + Math.abs(opened.clear.before.left) + Math.abs(opened.clear.before.right)) >= 44 * s - 0.6 &&
    (opened.clear.rect.height + Math.abs(opened.clear.before.top) + Math.abs(opened.clear.before.bottom)) >= 44 * s - 0.6 &&
    Math.abs((opened.clear.rect.top + opened.clear.rect.bottom) / 2 - rowCenter) <= 0.5 &&
    Math.abs((opened.clear.rect.top - opened.row.top) - 2 * s) <= 0.6 &&
    Math.abs((opened.row.bottom - opened.clear.rect.bottom) - 2 * s) <= 0.6,
    `${cfg.prefix}：收起 ✕ 视觉 28 / 触达 ≥44 / 在 32 条内居中（上下各 2/2u）`,
    JSON.stringify(opened.clear));
  assert(opened.row && opened.clear &&
    opened.clear.rect.left >= opened.row.left - 0.6 && opened.clear.rect.right <= opened.row.right + 0.6 &&
    opened.clear.rect.top >= opened.row.top - 0.6 && opened.clear.rect.bottom <= opened.row.bottom + 0.6,
    `${cfg.prefix}：✕ 视觉不溢出搜索条`,
    JSON.stringify({ clear: opened.clear.rect, row: opened.row }));
  assert(opened.inputRect && Math.abs(opened.inputRect.width - opened.row.width) <= 1 &&
    Math.abs(opened.inputRect.height - 32 * s) <= 0.6 &&
    opened.inputStyle &&
    Math.abs(opened.inputStyle.fontSize - 12 * s) <= 0.6 &&
    opened.inputStyle.fontFamily === opened.bodyFont &&
    opened.inputStyle.fontWeight === '400' &&
    Math.abs(opened.inputStyle.lineHeight - 18 * s) <= 0.6 &&
    Math.abs(opened.inputStyle.paddingTop - 7 * s) <= 0.6 &&
    Math.abs(opened.inputStyle.paddingBottom - 7 * s) <= 0.6 &&
    Math.abs(opened.inputStyle.paddingLeft - 35 * s) <= 0.6 &&
    Math.abs(opened.inputStyle.paddingRight - 12 * s) <= 0.6 &&
    Math.abs(opened.inputStyle.radius - 8 * s) <= 0.6 &&
    opened.inputStyle.placeholderFontSize !== null &&
    Math.abs(opened.inputStyle.placeholderFontSize - 12 * s) <= 0.6 &&
    opened.inputStyle.placeholderFontFamily === opened.bodyFont,
    `${cfg.prefix}：输入框全宽 32 / 字号 12 / 正文字体 / 行高 18 / 上下 7 / 左 35 右 12 / 圆角 8`,
    JSON.stringify({ rect: opened.inputRect, style: opened.inputStyle, scale: s }));
  assert(opened.inputStyle && opened.inputStyle.opacity === 1 &&
    opened.inputStyle.position !== 'static' &&
    Number.isFinite(parseFloat(opened.inputStyle.zIndex)) && Number.isFinite(parseFloat(opened.surface?.zIndex)) &&
    parseFloat(opened.inputStyle.zIndex) > parseFloat(opened.surface.zIndex),
    `${cfg.prefix}：输入框定位并位于表面层之上（opacity=1 时文字不落到表面下）`,
    JSON.stringify({ input: opened.inputStyle, surfaceZ: opened.surface?.zIndex }));
  const inputCenterY = opened.inputRect ? (opened.inputRect.top + opened.inputRect.bottom) / 2 : null;
  const inputLineCenterY = opened.inputRect && opened.inputStyle
    ? opened.inputRect.top + opened.inputStyle.borderTopWidth + opened.inputStyle.paddingTop + opened.inputStyle.lineHeight / 2
    : null;
  assert(inputCenterY !== null && inputLineCenterY !== null && titleCenter !== null && toggleCenter !== null &&
    Math.abs(inputLineCenterY - inputCenterY) <= 0.5 &&
    Math.abs(inputCenterY - rowCenter) <= 0.5 &&
    Math.abs(inputCenterY - titleCenter) <= 0.5 && Math.abs(inputCenterY - toggleCenter) <= 0.5,
    `${cfg.prefix}：输入框文字行中心与框中心/搜索行中心/标题文字中心一致（≤0.5px）`,
    JSON.stringify({ inputCenterY, inputLineCenterY, rowCenter, titleCenter, toggleCenter, headerCenter }));
  const ring = /0px 0px 0px ([\d.]+)px/.exec(opened.surface?.boxShadow ?? '');
  assert(opened.focused && ring && Math.abs(parseFloat(ring[1]) - 2 * s) <= 0.25 &&
    opened.surface.borderColor !== 'rgb(226, 229, 232)',
    `${cfg.prefix}：聚焦时 --accent 边框 + 2 焦点环`,
    JSON.stringify({ focused: opened.focused, shadow: opened.surface?.boxShadow, border: opened.surface?.borderColor }));
  assert(opened.pageOverflow <= 1 && opened.mainOverflow <= 1 && opened.header.overflow <= 1,
    `${cfg.prefix}：展开态页面 / 标题行无横向溢出`,
    JSON.stringify({ page: opened.pageOverflow, main: opened.mainOverflow, header: opened.header.overflow }));

  // 点被盖住的原图标中心：命中覆盖层，不触发收起
  const tc = opened.toggleRect;
  await cdp.mouseClickAt(tc.left + tc.width / 2, tc.top + tc.height / 2);
  await sleep(80);
  const afterCoveredClick = await searchOverlaySnapshot(cdp, cfg);
  assert(afterCoveredClick.hasRow && afterCoveredClick.focused,
    `${cfg.prefix}：点击被盖住的图标不误触收起`,
    JSON.stringify({ hasRow: afterCoveredClick.hasRow, focused: afterCoveredClick.focused }));

  // 2) 空态 ✕ 收起：当帧卸载并把焦点还给图标
  await installImmediateProbe(cdp, cfg, { type: 'click', selector: clearSel, expectOpen: false });
  await cdp.click(clearSel);
  const closeProbe = await readImmediateProbe(cdp);
  for (const stage of openStages) {
    const shot = closeProbe.shots[stage];
    assert(!!shot, `${cfg.prefix}：收起 ${stage} 采样存在`, JSON.stringify({ stage, shots: Object.keys(closeProbe.shots) }));
    if (!shot) continue;
    assertImmediateCloseSnapshot(shot, cfg, {
      before,
      label: `空态 ✕ 收起 ${stage}`,
      prefix: cfg.prefix,
      expectIconFocus: true,
    });
  }
  const closeFrames = openStages.map((stage) => closeProbe.shots[stage]).filter(Boolean);
  const closeF1 = closeFrames[0];
  const closeMs = closeProbe.readyAt !== null ? closeProbe.readyAt - closeProbe.triggerAt : NaN;
  assert(Number.isFinite(closeMs) && closeMs <= 16.7 && closeF1 && !closeF1.hasRow && closeF1.focusedIcon,
    `${cfg.prefix}：空态 ✕ 收起耗时同帧（实测 ${Number.isFinite(closeMs) ? closeMs.toFixed(2) : 'n/a'}ms）`,
    JSON.stringify({ ms: closeMs, triggerAt: closeProbe.triggerAt, readyAt: closeProbe.readyAt, hasRow: closeF1?.hasRow, focusedIcon: closeF1?.focusedIcon }));
  assert(closeFrames.length === openStages.length && closeFrames.every((f) =>
    !f.hasRow && Math.abs(f.firstTop - closeF1.firstTop) <= 0.01 &&
    Math.abs(f.header.height - closeF1.header.height) <= 0.01),
    `${cfg.prefix}：收起连续 ${openStages.length} 帧无中间帧（均无搜索行且首行 top 不变）`,
    JSON.stringify({ frames: closeFrames.map((f) => ({ hasRow: f.hasRow, firstTop: f.firstTop, headerHeight: f.header.height })) }));

  const closed = await searchOverlaySnapshot(cdp, cfg);
  assert(!closed.hasRow && closed.focusedIcon,
    `${cfg.prefix}：收起后覆盖层卸载且焦点还给图标`, JSON.stringify({ hasRow: closed.hasRow, focusedIcon: closed.focusedIcon }));
  assert(closed.header && Math.abs(closed.header.height - before.header.height) <= 0.01 &&
    Math.abs(closed.firstTop - before.firstTop) <= 0.01,
    `${cfg.prefix}：收起后标题行与下方首行 top 0px 不变`,
    JSON.stringify({ firstBefore: before.firstTop, firstAfter: closed.firstTop, headerBefore: before.header.height, headerAfter: closed.header.height }));
  assert(closed.pageOverflow <= 1 && closed.mainOverflow <= 1 && closed.header.overflow <= 1,
    `${cfg.prefix}：收起后无横向溢出`,
    JSON.stringify({ page: closed.pageOverflow, main: closed.mainOverflow, header: closed.header.overflow }));
  assert(!closed.hostActive && closed.siblings.length > 0 && closed.siblings.every((item) => !item.inert),
    `${cfg.prefix}：收起卸载后标题行恢复可交互（移除 data-search-active / inert）`,
    JSON.stringify({ hostActive: closed.hostActive, siblings: closed.siblings }));
  assert(!closed.hostActive && closed.siblings.length > 0 &&
    closed.siblings.every((item) => !item.inert && item.opacity >= 0.99 && item.pointer !== 'none'),
    `${cfg.prefix}：收起后标题/计数/右侧按钮即时恢复可见可点（无淡回）`,
    JSON.stringify({ hostActive: closed.hostActive, siblings: closed.siblings }));

  // 3) 收起后再次展开：同样第一帧即完整终态
  await installImmediateProbe(cdp, cfg, { type: 'click', selector: cfg.toggleSel, expectOpen: true });
  await cdp.click(cfg.toggleSel);
  const reopenProbe = await readImmediateProbe(cdp);
  for (const stage of openStages) {
    const shot = reopenProbe.shots[stage];
    assert(!!shot, `${cfg.prefix}：再次展开 ${stage} 采样存在`, JSON.stringify({ stage, shots: Object.keys(reopenProbe.shots) }));
    if (!shot) continue;
    assertImmediateOpenSnapshot(shot, cfg, {
      scale: s,
      before,
      label: `再次展开 ${stage}`,
      prefix: cfg.prefix,
      expectClearLabel: '收起搜索',
    });
  }
  const reopenMs = reopenProbe.readyAt !== null ? reopenProbe.readyAt - reopenProbe.triggerAt : NaN;
  assert(Number.isFinite(reopenMs) && reopenMs <= 16.7 && reopenProbe.shots.frame1?.hasRow && reopenProbe.shots.frame1?.focused,
    `${cfg.prefix}：再次展开同帧完成（实测 ${Number.isFinite(reopenMs) ? reopenMs.toFixed(2) : 'n/a'}ms）`,
    JSON.stringify({ ms: reopenMs, triggerAt: reopenProbe.triggerAt, readyAt: reopenProbe.readyAt }));

  // 4) Esc（空 query）收起：当帧卸载并还焦点给图标
  await installImmediateProbe(cdp, cfg, { type: 'keydown', key: 'Escape', expectOpen: false });
  await cdp.pressKey('Escape');
  const escProbe = await readImmediateProbe(cdp);
  for (const stage of openStages) {
    const shot = escProbe.shots[stage];
    assert(!!shot, `${cfg.prefix}：Esc 收起 ${stage} 采样存在`, JSON.stringify({ stage, shots: Object.keys(escProbe.shots) }));
    if (!shot) continue;
    assertImmediateCloseSnapshot(shot, cfg, {
      before,
      label: `Esc 收起 ${stage}`,
      prefix: cfg.prefix,
      expectIconFocus: true,
    });
  }
  const escMs = escProbe.readyAt !== null ? escProbe.readyAt - escProbe.triggerAt : NaN;
  assert(Number.isFinite(escMs) && escMs <= 16.7 && escProbe.shots.frame1 && !escProbe.shots.frame1.hasRow && escProbe.shots.frame1.focusedIcon,
    `${cfg.prefix}：Esc 收起同帧完成并还焦点（实测 ${Number.isFinite(escMs) ? escMs.toFixed(2) : 'n/a'}ms）`,
    JSON.stringify({ ms: escMs, triggerAt: escProbe.triggerAt, readyAt: escProbe.readyAt, hasRow: escProbe.shots.frame1?.hasRow, focusedIcon: escProbe.shots.frame1?.focusedIcon }));

  // 5) 空 query 失焦收起：当帧卸载、不抢焦点
  await installImmediateProbe(cdp, cfg, { type: 'click', selector: cfg.toggleSel, expectOpen: true });
  await cdp.click(cfg.toggleSel);
  const blurOpenProbe = await readImmediateProbe(cdp);
  assert(blurOpenProbe.shots.frame1?.hasRow && blurOpenProbe.shots.frame1?.focused,
    `${cfg.prefix}：失焦前展开并聚焦`,
    JSON.stringify({ hasRow: blurOpenProbe.shots.frame1?.hasRow, focused: blurOpenProbe.shots.frame1?.focused }));
  await installImmediateProbe(cdp, cfg, { type: 'focusout', expectOpen: false });
  await clickOutsideSearchOverlay(cdp, rowSel);
  const blurProbe = await readImmediateProbe(cdp);
  for (const stage of openStages) {
    const shot = blurProbe.shots[stage];
    assert(!!shot, `${cfg.prefix}：失焦收起 ${stage} 采样存在`, JSON.stringify({ stage, shots: Object.keys(blurProbe.shots) }));
    if (!shot) continue;
    assertImmediateCloseSnapshot(shot, cfg, {
      before,
      label: `失焦收起 ${stage}`,
      prefix: cfg.prefix,
      expectIconFocus: false,
    });
  }
  const blurMs = blurProbe.readyAt !== null ? blurProbe.readyAt - blurProbe.triggerAt : NaN;
  assert(Number.isFinite(blurMs) && blurMs <= 16.7 && blurProbe.shots.frame1 && !blurProbe.shots.frame1.hasRow && !blurProbe.shots.frame1.focusedIcon,
    `${cfg.prefix}：空失焦收起同帧完成（实测 ${Number.isFinite(blurMs) ? blurMs.toFixed(2) : 'n/a'}ms）`,
    JSON.stringify({ ms: blurMs, triggerAt: blurProbe.triggerAt, readyAt: blurProbe.readyAt, hasRow: blurProbe.shots.frame1?.hasRow, focusedIcon: blurProbe.shots.frame1?.focusedIcon }));

  return {
    before,
    opened,
    closed,
    timings: {
      open: openProbe.readyAt !== null ? openProbe.readyAt - openProbe.triggerAt : null,
      close: closeProbe.readyAt !== null ? closeProbe.readyAt - closeProbe.triggerAt : null,
      reopen: reopenProbe.readyAt !== null ? reopenProbe.readyAt - reopenProbe.triggerAt : null,
      esc: escProbe.readyAt !== null ? escProbe.readyAt - escProbe.triggerAt : null,
      blur: blurProbe.readyAt !== null ? blurProbe.readyAt - blurProbe.triggerAt : null,
    },
    animations: {
      open: openF1?.animations ?? null,
      close: closeF1?.animations ?? null,
    },
  };
}

/** 搜索结果首条必须位于覆盖层底边之下（query 非空），不能被搜索条压住。 */
async function assertFirstResultClear(cdp, rowSel, resultSel, label) {
  const info = await cdp.eval(`(() => {
    const row = document.querySelector(${JSON.stringify(rowSel)});
    const first = [...document.querySelectorAll(${JSON.stringify(resultSel)})].find((el) => el.getClientRects().length > 0);
    if (!row || !first) return { ok: false, row: !!row, first: !!first };
    const rr = row.getBoundingClientRect();
    const fr = first.getBoundingClientRect();
    return { ok: fr.top >= rr.bottom - 0.5, rowBottom: rr.bottom, firstTop: fr.top, gap: fr.top - rr.bottom };
  })()`);
  assert(info.ok, label, JSON.stringify(info));
}

/**
 * 文件页 / 设备页共用的区块搜索交互验收：默认图标态、展开自动聚焦与计算样式、
 * 过滤 + 计数、空态 + 清除搜索、清除 ✕、Esc 两级、失焦两类、空态 ✕ 收起清理、
 * 按平台验证 `/` 快捷键，以及无横向溢出。`cfg` 全部是选择器 / 文案 / 期望值。
 */
async function exerciseSectionSearch(cdp, cfg) {
  const mobile = cfg.platform === 'mobile';
  const toggleSel = cfg.toggleSel;
  const rowSel = `#${cfg.rowId}`;
  const inputSel = `${rowSel} .${mobile ? 'dev-search-input' : 'ua-dev-search-input'}`;
  const clearSel = `${rowSel} .${mobile ? 'dev-search-clear' : 'ua-dev-search-clear'}`;
  const iconSel = `${rowSel} .${mobile ? 'dev-search-ic' : 'ua-dev-search-ic'}`;
  const styleHostSel = mobile ? '.app' : '.orb-stage';
  const mainSel = mobile ? '.appmain' : '.ua-main';
  const countMatch = (n) => `匹配 ${n} / ${cfg.totalRows} ${cfg.matchUnit}`;

  const defaultState = await cdp.eval(`(() => {
    ${INK_CENTER_HELPER}
    const root = document.querySelector(${JSON.stringify(cfg.rootSel)});
    const toggle = document.querySelector(${JSON.stringify(toggleSel)});
    const title = document.querySelector(${JSON.stringify(cfg.titleSel)});
    const count = document.querySelector(${JSON.stringify(cfg.countSel)});
    const before = toggle ? getComputedStyle(toggle, '::before') : null;
    const ts = toggle ? getComputedStyle(toggle) : null;
    const rect = (el) => (el ? el.getBoundingClientRect() : null);
    const center = (r) => (r ? r.top + r.height / 2 : null);
    const tr = rect(toggle);
    const tir = rect(title);
    const cr = rect(count);
    const icr = rect(toggle?.querySelector('.ic'));
    const host = document.querySelector(${JSON.stringify(styleHostSel)});
    const rawU = host ? parseFloat(getComputedStyle(host).getPropertyValue('--u')) : NaN;
    const main = document.querySelector(${JSON.stringify(mainSel)});
    const inkCenter = inkCenterOf(title);
    return {
      rawU: Number.isFinite(rawU) && rawU > 0 ? rawU : 1,
      toggles: document.querySelectorAll(${JSON.stringify(toggleSel)}).length,
      visibleInputs: root
        ? [...root.querySelectorAll('input[type="search"]')].filter((el) => el.getClientRects().length > 0).length
        : -1,
      aria: toggle?.getAttribute('aria-label') ?? '',
      expanded: toggle?.getAttribute('aria-expanded') ?? '',
      title: title?.textContent?.trim() ?? '',
      count: count?.textContent?.trim() ?? '',
      titleDelta: tr && tir ? Math.abs(center(tr) - center(tir)) : null,
      inkDelta: icr && inkCenter !== null ? Math.abs(center(icr) - inkCenter) : null,
      countDelta: cr && tir ? Math.abs(center(cr) - center(tir)) : null,
      gap: tr && tir ? tr.left - tir.right : null,
      toggleSize: tr ? { w: tr.width, h: tr.height } : null,
      iconSize: icr ? { w: icr.width, h: icr.height } : null,
      toggleStyle: ts ? {
        bg: ts.backgroundColor,
        borderWidth: ts.borderTopWidth,
        borderStyle: ts.borderTopStyle,
        color: ts.color,
        radius: ts.borderRadius,
      } : null,
      titleColor: title ? getComputedStyle(title).color : '',
      hit: before && tr ? {
        w: tr.width + Math.abs(parseFloat(before.left)) + Math.abs(parseFloat(before.right)),
        h: tr.height + Math.abs(parseFloat(before.top)) + Math.abs(parseFloat(before.bottom)),
      } : null,
      inTitleGroup: !!toggle && !!title && title.parentElement?.contains(toggle),
      hasHint: !!root?.querySelector('.hint'),
      pageOverflow: document.documentElement.scrollWidth - window.innerWidth,
      mainOverflow: main ? main.scrollWidth - main.clientWidth : 0,
    };
  })()`);
  // 24u 图标按钮实宽反推 u（--u 是未求值的 CSS 表达式，parseFloat 只读得到 1）。
  const scale = mobile ? (defaultState.toggleSize?.w > 0 ? defaultState.toggleSize.w / 24 : 1) : 1;

  assert(
    defaultState.toggles === 1 && defaultState.visibleInputs === 0,
    `${cfg.prefix}：默认只显示搜索图标、不常驻输入框`,
    JSON.stringify(defaultState),
  );
  assert(
    defaultState.aria.includes(cfg.ariaIncludes) && defaultState.expanded === 'false',
    `${cfg.prefix}：搜索图标可访问且反映收起态`,
    JSON.stringify(defaultState),
  );
  assert(
    defaultState.title === cfg.title && defaultState.count === cfg.totalCountText &&
      defaultState.inTitleGroup && !defaultState.hasHint,
    `${cfg.prefix}：标题与计数正常、图标紧跟标题文字且无 Hint`,
    JSON.stringify(defaultState),
  );
  assert(
    defaultState.toggleSize &&
      defaultState.toggleSize.w >= 24 * scale - 0.6 &&
      defaultState.toggleSize.w <= 26 * scale + 0.6 &&
      defaultState.toggleSize.h >= 24 * scale - 0.6 &&
      defaultState.toggleSize.h <= 26 * scale + 0.6 &&
      defaultState.iconSize &&
      defaultState.iconSize.w >= 13 * scale - 0.6 &&
      defaultState.iconSize.w <= 14 * scale + 0.6 &&
      defaultState.iconSize.h >= 13 * scale - 0.6 &&
      defaultState.iconSize.h <= 14 * scale + 0.6 &&
      defaultState.hit &&
      defaultState.hit.w >= 40 * scale - 0.6 &&
      defaultState.hit.h >= 40 * scale - 0.6,
    `${cfg.prefix}：搜索图标视觉 24–26、图标 13–14、触达区域 ≥40`,
    JSON.stringify({ toggleSize: defaultState.toggleSize, iconSize: defaultState.iconSize, hit: defaultState.hit, scale }),
  );
  assert(
    defaultState.toggleStyle &&
      defaultState.toggleStyle.bg === 'rgba(0, 0, 0, 0)' &&
      defaultState.toggleStyle.borderWidth === '0px' &&
      defaultState.toggleStyle.borderStyle === 'none' &&
      defaultState.toggleStyle.color === defaultState.titleColor,
    `${cfg.prefix}：搜索图标默认透明无边框、颜色弱化为 --muted`,
    JSON.stringify({ style: defaultState.toggleStyle, titleColor: defaultState.titleColor }),
  );
  assert(
    defaultState.titleDelta !== null && defaultState.titleDelta <= 1 &&
      defaultState.inkDelta !== null && defaultState.inkDelta <= 1 &&
      defaultState.countDelta !== null && defaultState.countDelta <= 2 &&
      defaultState.gap !== null &&
      defaultState.gap >= 6 * scale - 0.6 &&
      defaultState.gap <= 8 * scale + 0.6,
    `${cfg.prefix}：图标紧邻标题、图标中心与文字墨迹中心对齐、计数在右`,
    JSON.stringify({
      titleDelta: defaultState.titleDelta,
      inkDelta: defaultState.inkDelta,
      countDelta: defaultState.countDelta,
      gap: defaultState.gap,
      scale,
    }),
  );
  assert(
    defaultState.pageOverflow <= 1 && defaultState.mainOverflow <= 1,
    `${cfg.prefix}：默认态无横向溢出`,
    JSON.stringify(defaultState),
  );

  // 覆盖层不重排 + 空态 ✕ 收起（先走一遍：展开前/后/收起后首行 top 0px 不变）
  const overlay = await verifySearchOverlayNoReflow(cdp, {
    prefix: cfg.prefix,
    platform: cfg.platform,
    rowId: cfg.rowId,
    toggleSel,
    firstItemSel: cfg.rowListSel,
    titleSel: cfg.titleSel,
    countSel: cfg.countSel,
  });

  // 收起后再次展开：当帧即完整终态并聚焦（无动画）
  await cdp.click(toggleSel);
  await cdp.waitFor(
    `!!document.querySelector(${JSON.stringify(inputSel)}) && document.activeElement === document.querySelector(${JSON.stringify(inputSel)})`,
    `${cfg.prefix}：点击图标展开并聚焦`,
  );
  const expanded = await cdp.eval(`(() => {
    const toggle = document.querySelector(${JSON.stringify(toggleSel)});
    const row = document.querySelector(${JSON.stringify(rowSel)});
    const input = document.querySelector(${JSON.stringify(inputSel)});
    const ic = document.querySelector(${JSON.stringify(iconSel)});
    const surf = row.querySelector(${JSON.stringify(mobile ? '.dev-search-surface' : '.ua-dev-search-surface')});
    const cs = getComputedStyle(input);
    const ss = surf ? getComputedStyle(surf) : null;
    const ir = input.getBoundingClientRect();
    const rr = row.getBoundingClientRect();
    const head = row.parentElement;
    const hr = head.getBoundingClientRect();
    const hs = getComputedStyle(head);
    const headPadL = parseFloat(hs.paddingLeft) || 0;
    const headPadR = parseFloat(hs.paddingRight) || 0;
    const icr = ic.getBoundingClientRect();
    const ics = getComputedStyle(ic.querySelector('.ic'));
    const tr = toggle.getBoundingClientRect();
    const main = document.querySelector(${JSON.stringify(mainSel)});
    return {
      expanded: toggle?.getAttribute('aria-expanded') ?? '',
      active: toggle?.classList.contains('active') ?? false,
      focused: document.activeElement === input,
      placeholder: input.getAttribute('placeholder') ?? '',
      aria: input.getAttribute('aria-label') ?? '',
      height: parseFloat(cs.height),
      radius: parseFloat(cs.borderRadius),
      fontSize: parseFloat(cs.fontSize),
      fontFamily: cs.fontFamily,
      fontWeight: cs.fontWeight,
      lineHeight: parseFloat(cs.lineHeight) || 0,
      paddingTop: parseFloat(cs.paddingTop) || 0,
      paddingBottom: parseFloat(cs.paddingBottom) || 0,
      paddingLeft: parseFloat(cs.paddingLeft),
      paddingRight: parseFloat(cs.paddingRight),
      borderTopWidth: parseFloat(cs.borderTopWidth) || 0,
      placeholderFontSize: (() => { const ps = getComputedStyle(input, '::placeholder'); return ps ? parseFloat(ps.fontSize) : null; })(),
      placeholderFontFamily: (() => { const ps = getComputedStyle(input, '::placeholder'); return ps ? ps.fontFamily : ''; })(),
      bodyFont: getComputedStyle(document.querySelector(${JSON.stringify(mobile ? '.app' : 'body')})).fontFamily,
      borderColor: ss ? ss.borderColor : cs.borderColor,
      boxShadow: ss ? ss.boxShadow : cs.boxShadow,
      surfaceRadius: ss ? parseFloat(ss.borderRadius) : 0,
      rowPosition: getComputedStyle(row).position,
      rowZ: getComputedStyle(row).zIndex,
      inputWidth: ir.width,
      inputZ: cs.zIndex,
      inputPosition: cs.position,
      inputOpacity: parseFloat(cs.opacity),
      surfaceZ: ss ? ss.zIndex : '',
      rowWidth: rr.width,
      rowHeight: rr.height,
      rowRadius: parseFloat(getComputedStyle(row).borderRadius),
      rowLeft: rr.left,
      rowRight: rr.right,
      rowTop: rr.top,
      rowBottom: rr.bottom,
      rowCenterY: (rr.top + rr.bottom) / 2,
      toggleRect: { left: tr.left, right: tr.right, top: tr.top, bottom: tr.bottom },
      headWidth: hr.width - headPadL - headPadR,
      headLeft: hr.left + headPadL,
      headRight: hr.right - headPadR,
      headTop: hr.top,
      headBottom: hr.bottom,
      headHeight: hr.height,
      headPadL,
      headPadR,
      inputLeft: ir.left,
      inputRight: ir.right,
      inputTop: ir.top,
      inputBottom: ir.bottom,
      iconRight: icr.right - ir.left,
      iconSize: { w: parseFloat(ics.width), h: parseFloat(ics.height) },
      pageOverflow: document.documentElement.scrollWidth - window.innerWidth,
      mainOverflow: main ? main.scrollWidth - main.clientWidth : 0,
    };
  })()`);
  assert(
    expanded.expanded === 'true' && expanded.active && expanded.focused,
    `${cfg.prefix}：点击图标展开搜索行并自动聚焦`,
    JSON.stringify(expanded),
  );
  assert(
    expanded.placeholder === cfg.placeholder && expanded.aria.includes(cfg.ariaIncludes),
    `${cfg.prefix}：搜索框 placeholder / aria 文案正确`,
    JSON.stringify({ placeholder: expanded.placeholder, aria: expanded.aria }),
  );
  assert(
    Math.abs(expanded.height - 32 * scale) <= 0.6 &&
      Math.abs(expanded.radius - 8 * scale) <= 0.6 &&
      Math.abs(expanded.fontSize - 12 * scale) <= 0.6 &&
      expanded.fontFamily === expanded.bodyFont &&
      expanded.fontWeight === '400' &&
      Math.abs(expanded.lineHeight - 18 * scale) <= 0.6 &&
      Math.abs(expanded.paddingTop - 7 * scale) <= 0.6 &&
      Math.abs(expanded.paddingBottom - 7 * scale) <= 0.6 &&
      Math.abs(expanded.paddingLeft - 35 * scale) <= 0.6 &&
      Math.abs(expanded.paddingRight - 12 * scale) <= 0.6 &&
      expanded.placeholderFontSize !== null &&
      Math.abs(expanded.placeholderFontSize - 12 * scale) <= 0.6 &&
      expanded.placeholderFontFamily === expanded.bodyFont,
    `${cfg.prefix}：展开输入行高 32 / 圆角 8 / 字号 12 / 正文字体 / 行高 18 / 上下 7 / 左 35 右 12 内边距`,
    JSON.stringify(expanded),
  );
  const expandedInputLineCenter = expanded.inputTop + expanded.borderTopWidth + expanded.paddingTop + expanded.lineHeight / 2;
  const expandedToggleCenter = (expanded.toggleRect.top + expanded.toggleRect.bottom) / 2;
  const expandedTitleCenter = expanded.headTop + 27 * scale;
  assert(
    Math.abs(expandedInputLineCenter - (expanded.inputTop + expanded.inputBottom) / 2) <= 0.5 &&
      Math.abs((expanded.inputTop + expanded.inputBottom) / 2 - expanded.rowCenterY) <= 0.5 &&
      Math.abs(expanded.rowCenterY - expandedToggleCenter) <= 0.5 &&
      Math.abs(expanded.rowCenterY - expandedTitleCenter) <= 0.5,
    `${cfg.prefix}：输入框文字行中心与框中心/搜索行中心/标题文字中心一致（≤0.5px）`,
    JSON.stringify({
      lineCenter: expandedInputLineCenter,
      boxCenter: (expanded.inputTop + expanded.inputBottom) / 2,
      rowCenterY: expanded.rowCenterY,
      expandedToggleCenter,
      expandedTitleCenter,
    }),
  );
  const ringMatch = /0px 0px 0px ([\d.]+)px/.exec(expanded.boxShadow);
  assert(
    expanded.boxShadow !== 'none' && ringMatch &&
      Math.abs(parseFloat(ringMatch[1]) - 2 * scale) <= 0.25 &&
      expanded.borderColor !== 'rgb(226, 229, 232)',
    `${cfg.prefix}：聚焦时 --accent 边框 + 2 焦点环`,
    JSON.stringify({ boxShadow: expanded.boxShadow, borderColor: expanded.borderColor }),
  );
  assert(
    Math.abs(expanded.inputWidth - expanded.rowWidth) <= 1 &&
      Math.abs(expanded.rowWidth - expanded.headWidth) <= 0.6 &&
      Math.abs(expanded.rowLeft - expanded.headLeft) <= 0.6 &&
      Math.abs(expanded.rowRight - expanded.headRight) <= 0.6 &&
      Math.abs(expanded.rowHeight - 32 * scale) <= 0.6 &&
      Math.abs(expanded.rowRadius - 8 * scale) <= 0.6 &&
      Math.abs(expanded.surfaceRadius - 8 * scale) <= 0.6 &&
      expanded.rowPosition === 'absolute' && parseInt(expanded.rowZ, 10) > 0 &&
      Math.abs(expanded.rowCenterY - expandedToggleCenter) <= 0.5 &&
      Math.abs(expanded.rowCenterY - expandedTitleCenter) <= 0.5 &&
      Math.abs((expanded.rowCenterY - expanded.rowTop) - (expanded.rowBottom - expanded.rowCenterY)) <= 0.1 &&
      Math.abs((expanded.rowCenterY - expanded.rowTop) - 16 * scale) <= 0.1 &&
      Math.abs(expanded.headHeight - 46 * scale) <= 0.6 &&
      Math.abs(expanded.rowTop - expanded.headTop - 11 * scale) <= 0.6 &&
      Math.abs(expanded.headBottom - expanded.rowBottom - 3 * scale) <= 0.6 &&
      Math.abs(expanded.toggleRect.top - expanded.rowTop - 4 * scale) <= 0.6 &&
      Math.abs(expanded.rowBottom - expanded.toggleRect.bottom - 4 * scale) <= 0.6 &&
      expanded.rowTop >= expanded.headTop - 0.05 &&
      expanded.rowBottom <= expanded.headBottom + 0.05 &&
      expanded.inputOpacity === 1 && expanded.inputPosition !== 'static' &&
      parseFloat(expanded.inputZ) > parseFloat(expanded.surfaceZ || '0') &&
      expanded.inputLeft >= expanded.rowLeft - 0.5 &&
      expanded.inputRight <= expanded.rowRight + 0.5,
    `${cfg.prefix}：搜索条为覆盖标题行内容宽（32/8）的绝对定位覆盖层、在 46px/46u 标题盒内 top=11 居中于标题文字/图标中心线（相对图标上下各 4）且文字在表面之上`,
    JSON.stringify(expanded),
  );
  assert(
    Math.abs(expanded.iconSize.w - 16 * scale) <= 0.6 &&
      Math.abs(expanded.iconSize.h - 16 * scale) <= 0.6 &&
      expanded.iconRight <= 35 * scale + 0.6,
    `${cfg.prefix}：放大镜 16 且不压输入文字`,
    JSON.stringify({ iconSize: expanded.iconSize, iconRight: expanded.iconRight }),
  );
  assert(
    expanded.pageOverflow <= 1 && expanded.mainOverflow <= 1,
    `${cfg.prefix}：展开态无横向溢出`,
    JSON.stringify(expanded),
  );

  const checkFiltered = async (step, label) => {
    await cdp.typeInto(inputSel, step.query);
    await cdp.waitFor(
      `document.querySelectorAll(${JSON.stringify(cfg.rowListSel)}).length === ${step.rows}`,
      `${cfg.prefix}：${label}`,
    );
    const got = await cdp.eval(`(() => {
      const root = document.querySelector(${JSON.stringify(cfg.rootSel)});
      const clear = document.querySelector(${JSON.stringify(clearSel)});
      const input = document.querySelector(${JSON.stringify(inputSel)});
      const clearRect = clear?.getBoundingClientRect();
      const cb = clear ? getComputedStyle(clear, '::before') : null;
      const ir = input.getBoundingClientRect();
      const rowEl = document.querySelector(${JSON.stringify(rowSel)});
      const firstResult = [...document.querySelectorAll(${JSON.stringify(cfg.rowListSel)})].find((el) => el.getClientRects().length > 0);
      return {
        count: document.querySelector(${JSON.stringify(cfg.countSel)})?.textContent?.trim() ?? '',
        text: root ? root.innerText : '',
        rows: document.querySelectorAll(${JSON.stringify(cfg.rowListSel)}).length,
        clear: !!clear,
        clearLabel: clear?.getAttribute('aria-label') ?? '',
        rowBottom: rowEl ? rowEl.getBoundingClientRect().bottom : null,
        firstResultTop: firstResult ? firstResult.getBoundingClientRect().top : null,
        clearSize: clearRect ? { w: clearRect.width, h: clearRect.height } : null,
        clearHit: clearRect && cb ? {
          w: clearRect.width + Math.abs(parseFloat(cb.left)) + Math.abs(parseFloat(cb.right)),
          h: clearRect.height + Math.abs(parseFloat(cb.top)) + Math.abs(parseFloat(cb.bottom)),
        } : null,
        clearInside: clearRect ? clearRect.left >= ir.left - 0.5 && clearRect.right <= ir.right + 0.5 : false,
        paddingRight: parseFloat(getComputedStyle(input).paddingRight),
        focused: document.activeElement === input,
        preserve: ${cfg.preserve ? `document.querySelectorAll(${JSON.stringify(cfg.preserve.sel)}).length` : 'null'},
        grips: ${cfg.grip ? `document.querySelectorAll(${JSON.stringify(cfg.grip.sel)}).length` : 'null'},
      };
    })()`);
    assert(
      got.rows === step.rows && got.count === step.countText &&
        (!step.includes || got.text.includes(step.includes)),
      `${cfg.prefix}：${label}并更新计数`,
      JSON.stringify(got),
    );
    if (cfg.preserve) {
      assert(
        got.preserve === cfg.preserve.count,
        `${cfg.prefix}：${label}时其他分段不受影响`,
        JSON.stringify({ preserve: got.preserve, expected: cfg.preserve.count }),
      );
    }
    if (cfg.grip && step.checkGrip !== false) {
      assert(
        got.grips === 0,
        `${cfg.prefix}：过滤激活时隐藏排序手柄`,
        JSON.stringify({ grips: got.grips }),
      );
    }
    if (step.rows > 0) {
      assert(
        got.firstResultTop !== null && got.rowBottom !== null && got.firstResultTop >= got.rowBottom - 0.5,
        `${cfg.prefix}：${label}首条结果不被搜索条遮挡`,
        JSON.stringify({ rowBottom: got.rowBottom, firstResultTop: got.firstResultTop }),
      );
    }
    return got;
  };

  const firstFiltered = await checkFiltered(
    { query: cfg.filter.query, rows: cfg.filter.rows, countText: countMatch(cfg.filter.rows), includes: cfg.filter.includes },
    '输入过滤',
  );
  assert(
    firstFiltered.clear && firstFiltered.clearLabel === '清除搜索' && firstFiltered.focused &&
      firstFiltered.clearSize &&
      Math.abs(firstFiltered.clearSize.w - 28 * scale) <= 0.6 &&
      Math.abs(firstFiltered.clearSize.h - 28 * scale) <= 0.6 &&
      firstFiltered.clearHit &&
      firstFiltered.clearHit.w >= 44 * scale - 0.6 &&
      firstFiltered.clearHit.h >= 44 * scale - 0.6 &&
      firstFiltered.clearInside &&
      firstFiltered.paddingRight >= 40 * scale - 0.6,
    `${cfg.prefix}：清除 ✕ 视觉 28 / 触达 44 且不溢出输入框`,
    JSON.stringify(firstFiltered),
  );

  if (cfg.pinyin) {
    await checkFiltered(
      { query: cfg.pinyin.query, rows: cfg.pinyin.rows, countText: countMatch(cfg.pinyin.rows), includes: cfg.pinyin.includes, checkGrip: false },
      '拼音过滤',
    );
  }
  if (cfg.path) {
    await checkFiltered(
      { query: cfg.path.query, rows: cfg.path.rows, countText: countMatch(cfg.path.rows), includes: cfg.path.includes, checkGrip: false },
      '路径过滤',
    );
  }

  // 无匹配空态 + 清除搜索
  await checkFiltered(
    { query: cfg.emptyQuery, rows: 0, countText: countMatch(0), checkGrip: cfg.grip ? undefined : false },
    '无匹配过滤',
  );
  await cdp.waitFor(
    `!!document.querySelector(${JSON.stringify(cfg.emptySel)})`,
    `${cfg.prefix}：无结果空态`,
  );
  const noHit = await cdp.eval(`(() => {
    const es = document.querySelector(${JSON.stringify(cfg.emptySel)});
    return {
      title: es?.querySelector('.es-title')?.textContent?.trim() ?? '',
      sub: es?.querySelector('.es-sub')?.textContent?.trim() ?? '',
      button: es?.querySelector('.es-action button')?.textContent?.trim() ?? '',
      count: document.querySelector(${JSON.stringify(cfg.countSel)})?.textContent?.trim() ?? '',
      open: !!document.querySelector(${JSON.stringify(inputSel)}),
      clear: !!document.querySelector(${JSON.stringify(clearSel)}),
      preserve: ${cfg.preserve ? `document.querySelectorAll(${JSON.stringify(cfg.preserve.sel)}).length` : 'null'},
    };
  })()`);
  assert(
    noHit.title === cfg.emptyTitle && noHit.sub.includes(cfg.emptySubIncludes) &&
      noHit.button === '清除搜索' && noHit.count === countMatch(0) &&
      noHit.open && noHit.clear,
    `${cfg.prefix}：无匹配时显示空结果态与清除搜索按钮`,
    JSON.stringify(noHit),
  );
  if (cfg.preserve) {
    assert(
      noHit.preserve === cfg.preserve.count,
      `${cfg.prefix}：无匹配空态下其他分段仍不受影响`,
      JSON.stringify({ preserve: noHit.preserve, expected: cfg.preserve.count }),
    );
  }
  await cdp.click(`${cfg.emptySel} .es-action button`);
  await cdp.waitFor(
    `document.querySelectorAll(${JSON.stringify(cfg.rowListSel)}).length === ${cfg.totalRows} && document.querySelector(${JSON.stringify(inputSel)})?.value === '' && document.activeElement === document.querySelector(${JSON.stringify(inputSel)})`,
    `${cfg.prefix}：空态清除搜索后恢复列表并保持焦点`,
  );
  const afterEmptyClear = await cdp.eval(`(() => ({
    count: document.querySelector(${JSON.stringify(cfg.countSel)})?.textContent?.trim() ?? '',
    open: !!document.querySelector(${JSON.stringify(inputSel)}),
    clear: !!document.querySelector(${JSON.stringify(clearSel)}),
    clearLabel: document.querySelector(${JSON.stringify(clearSel)})?.getAttribute('aria-label') ?? '',
    focused: document.activeElement === document.querySelector(${JSON.stringify(inputSel)}),
    grips: ${cfg.grip ? `document.querySelectorAll(${JSON.stringify(cfg.grip.sel)}).length` : 'null'},
  }))()`);
  assert(
    afterEmptyClear.count === cfg.totalCountText && afterEmptyClear.open &&
      afterEmptyClear.clear && afterEmptyClear.clearLabel === '收起搜索' && afterEmptyClear.focused &&
      (!cfg.grip || afterEmptyClear.grips === cfg.grip.total),
    `${cfg.prefix}：空态「清除搜索」清空并恢复完整列表 / 排序手柄，✕ 切换为「收起搜索」`,
    JSON.stringify(afterEmptyClear),
  );

  // 清除 ✕
  await cdp.typeInto(inputSel, cfg.filter.query);
  await cdp.waitFor(
    `!!document.querySelector(${JSON.stringify(clearSel)}) && document.querySelectorAll(${JSON.stringify(cfg.rowListSel)}).length === ${cfg.filter.rows}`,
    `${cfg.prefix}：清除 ✕ 前过滤`,
  );
  await cdp.click(clearSel);
  await cdp.waitFor(
    `document.querySelectorAll(${JSON.stringify(cfg.rowListSel)}).length === ${cfg.totalRows} && document.querySelector(${JSON.stringify(inputSel)})?.value === '' && document.activeElement === document.querySelector(${JSON.stringify(inputSel)})`,
    `${cfg.prefix}：点击清除 ✕ 清空并保持焦点`,
  );

  // Esc：非空 → 清空保持；空 → 收起还焦点给图标
  await cdp.typeInto(inputSel, cfg.filter.query);
  await cdp.waitFor(
    `document.querySelectorAll(${JSON.stringify(cfg.rowListSel)}).length === ${cfg.filter.rows}`,
    `${cfg.prefix}：Esc 前过滤`,
  );
  await cdp.pressKey('Escape');
  await cdp.waitFor(
    `document.querySelector(${JSON.stringify(inputSel)})?.value === '' && document.querySelectorAll(${JSON.stringify(cfg.rowListSel)}).length === ${cfg.totalRows}`,
    `${cfg.prefix}：Esc 清空查询`,
  );
  const escNonEmpty = await cdp.eval(`(() => {
    const input = document.querySelector(${JSON.stringify(inputSel)});
    const toggle = document.querySelector(${JSON.stringify(toggleSel)});
    return {
      open: !!input,
      focused: document.activeElement === input,
      expanded: toggle?.getAttribute('aria-expanded') ?? '',
      count: document.querySelector(${JSON.stringify(cfg.countSel)})?.textContent?.trim() ?? '',
      clear: !!document.querySelector(${JSON.stringify(clearSel)}),
      clearLabel: document.querySelector(${JSON.stringify(clearSel)})?.getAttribute('aria-label') ?? '',
    };
  })()`);
  assert(
    escNonEmpty.open && escNonEmpty.focused && escNonEmpty.expanded === 'true' &&
      escNonEmpty.count === cfg.totalCountText && escNonEmpty.clear && escNonEmpty.clearLabel === '收起搜索',
    `${cfg.prefix}：Esc 非空时先清空并保持展开聚焦（✕ 变为收起搜索）`,
    JSON.stringify(escNonEmpty),
  );
  await cdp.pressKey('Escape');
  await cdp.waitFor(
    `!document.querySelector(${JSON.stringify(inputSel)}) && document.activeElement === document.querySelector(${JSON.stringify(toggleSel)})`,
    `${cfg.prefix}：Esc 空时收起并还原焦点`,
  );
  const escEmpty = await cdp.eval(`(() => {
    const toggle = document.querySelector(${JSON.stringify(toggleSel)});
    const cs = toggle ? getComputedStyle(toggle) : null;
    return {
      input: !!document.querySelector(${JSON.stringify(inputSel)}),
      expanded: toggle?.getAttribute('aria-expanded') ?? '',
      focusedIcon: document.activeElement === toggle,
      focusRing: cs ? { width: parseFloat(cs.outlineWidth), style: cs.outlineStyle } : null,
      rows: document.querySelectorAll(${JSON.stringify(cfg.rowListSel)}).length,
      count: document.querySelector(${JSON.stringify(cfg.countSel)})?.textContent?.trim() ?? '',
    };
  })()`);
  assert(
    !escEmpty.input && escEmpty.expanded === 'false' && escEmpty.focusedIcon &&
      escEmpty.rows === cfg.totalRows && escEmpty.count === cfg.totalCountText &&
      escEmpty.focusRing && Math.abs(escEmpty.focusRing.width - 2) <= 0.2 && escEmpty.focusRing.style === 'solid',
    `${cfg.prefix}：Esc 为空时收起搜索行、还原焦点并显示 2px 焦点环`,
    JSON.stringify(escEmpty),
  );

  // Shift+Tab（空 query）→ 收起并把焦点还给图标
  await cdp.click(toggleSel);
  await cdp.waitFor(
    `document.activeElement === document.querySelector(${JSON.stringify(inputSel)})`,
    `${cfg.prefix}：展开（Shift+Tab 测试）`,
  );
  await cdp.pressKey('Tab', { shift: true, vk: 9 });
  await cdp.waitFor(
    `!document.querySelector(${JSON.stringify(inputSel)}) && document.activeElement === document.querySelector(${JSON.stringify(toggleSel)})`,
    `${cfg.prefix}：Shift+Tab 空 query 收起并还原焦点`,
  );
  const shiftTab = await cdp.eval(`(() => ({
    input: !!document.querySelector(${JSON.stringify(inputSel)}),
    expanded: document.querySelector(${JSON.stringify(toggleSel)})?.getAttribute('aria-expanded') ?? '',
    focusedIcon: document.activeElement === document.querySelector(${JSON.stringify(toggleSel)}),
    rows: document.querySelectorAll(${JSON.stringify(cfg.rowListSel)}).length,
    count: document.querySelector(${JSON.stringify(cfg.countSel)})?.textContent?.trim() ?? '',
  }))()`);
  assert(
    !shiftTab.input && shiftTab.expanded === 'false' && shiftTab.focusedIcon &&
      shiftTab.rows === cfg.totalRows && shiftTab.count === cfg.totalCountText,
    `${cfg.prefix}：Shift+Tab 空 query 收起并把焦点还给图标`,
    JSON.stringify(shiftTab),
  );

  // 失焦且空 → 自动收起（点覆盖层外空白）
  await cdp.click(toggleSel);
  await cdp.waitFor(
    `document.activeElement === document.querySelector(${JSON.stringify(inputSel)})`,
    `${cfg.prefix}：再次展开（失焦测试）`,
  );
  await clickOutsideSearchOverlay(cdp, rowSel);
  await cdp.waitFor(
    `!document.querySelector(${JSON.stringify(inputSel)})`,
    `${cfg.prefix}：失焦且空自动收起`,
  );
  const blurEmpty = await cdp.eval(`(() => ({
    input: !!document.querySelector(${JSON.stringify(inputSel)}),
    expanded: document.querySelector(${JSON.stringify(toggleSel)})?.getAttribute('aria-expanded') ?? '',
    focusedIcon: document.activeElement === document.querySelector(${JSON.stringify(toggleSel)}),
    rows: document.querySelectorAll(${JSON.stringify(cfg.rowListSel)}).length,
    count: document.querySelector(${JSON.stringify(cfg.countSel)})?.textContent?.trim() ?? '',
  }))()`);
  assert(
    !blurEmpty.input && blurEmpty.expanded === 'false' && !blurEmpty.focusedIcon &&
      blurEmpty.rows === cfg.totalRows && blurEmpty.count === cfg.totalCountText,
    `${cfg.prefix}：输入框失焦且 query 为空时自动收起（不抢焦点）`,
    JSON.stringify(blurEmpty),
  );

  // query 非空失焦 → 不收起
  await cdp.click(toggleSel);
  await cdp.waitFor(
    `document.activeElement === document.querySelector(${JSON.stringify(inputSel)})`,
    `${cfg.prefix}：展开（非空失焦测试）`,
  );
  await cdp.typeInto(inputSel, cfg.filter.query);
  await cdp.waitFor(
    `document.querySelectorAll(${JSON.stringify(cfg.rowListSel)}).length === ${cfg.filter.rows}`,
    `${cfg.prefix}：非空失焦前过滤`,
  );
  await clickOutsideSearchOverlay(cdp, rowSel);
  await sleep(150);
  const blurNonEmpty = await cdp.eval(`(() => {
    const input = document.querySelector(${JSON.stringify(inputSel)});
    return {
      open: !!input,
      focused: document.activeElement === input,
      value: input?.value ?? '',
      rows: document.querySelectorAll(${JSON.stringify(cfg.rowListSel)}).length,
      count: document.querySelector(${JSON.stringify(cfg.countSel)})?.textContent?.trim() ?? '',
    };
  })()`);
  assert(
    blurNonEmpty.open && !blurNonEmpty.focused && blurNonEmpty.value === cfg.filter.query &&
      blurNonEmpty.rows === cfg.filter.rows && blurNonEmpty.count === countMatch(cfg.filter.rows),
    `${cfg.prefix}：query 非空时失焦不收起`,
    JSON.stringify(blurNonEmpty),
  );

  // ✕ 两态：非空先清空并保持展开聚焦；空态再点收起并还焦点给图标
  await cdp.click(clearSel);
  await cdp.waitFor(
    `document.querySelector(${JSON.stringify(inputSel)})?.value === '' && document.querySelectorAll(${JSON.stringify(cfg.rowListSel)}).length === ${cfg.totalRows} && document.activeElement === document.querySelector(${JSON.stringify(inputSel)}) && document.querySelector(${JSON.stringify(clearSel)})?.getAttribute('aria-label') === '收起搜索'`,
    `${cfg.prefix}：非空 ✕ 清空并保持展开聚焦`,
  );
  const clearedThenOpen = await cdp.eval(`(() => ({
    open: !!document.querySelector(${JSON.stringify(inputSel)}),
    focused: document.activeElement === document.querySelector(${JSON.stringify(inputSel)}),
    clearLabel: document.querySelector(${JSON.stringify(clearSel)})?.getAttribute('aria-label') ?? '',
  }))()`);
  assert(
    clearedThenOpen.open && clearedThenOpen.focused && clearedThenOpen.clearLabel === '收起搜索',
    `${cfg.prefix}：非空 ✕ 清空后保持展开且按钮变为「收起搜索」`,
    JSON.stringify(clearedThenOpen),
  );
  await cdp.click(clearSel);
  await cdp.waitFor(
    `!document.querySelector(${JSON.stringify(inputSel)}) && document.activeElement === document.querySelector(${JSON.stringify(toggleSel)}) && document.querySelectorAll(${JSON.stringify(cfg.rowListSel)}).length === ${cfg.totalRows}`,
    `${cfg.prefix}：空态 ✕ 收起并清空 query`,
  );
  const toggledClose = await cdp.eval(`(() => {
    const toggle = document.querySelector(${JSON.stringify(toggleSel)});
    return {
      input: !!document.querySelector(${JSON.stringify(inputSel)}),
      expanded: toggle?.getAttribute('aria-expanded') ?? '',
      focusedIcon: document.activeElement === toggle,
      rows: document.querySelectorAll(${JSON.stringify(cfg.rowListSel)}).length,
      count: document.querySelector(${JSON.stringify(cfg.countSel)})?.textContent?.trim() ?? '',
    };
  })()`);
  assert(
    !toggledClose.input && toggledClose.expanded === 'false' && toggledClose.focusedIcon &&
      toggledClose.rows === cfg.totalRows && toggledClose.count === cfg.totalCountText,
    `${cfg.prefix}：空态 ✕ 收起并清空 query、焦点还原图标`,
    JSON.stringify(toggledClose),
  );

  // `/`：桌面展开并聚焦；移动端不绑定
  await cdp.eval(`document.activeElement?.blur?.()`);
  await cdp.pressKey('/');
  if (mobile) {
    await sleep(150);
    const slashMobile = await cdp.eval(`!!document.querySelector(${JSON.stringify(inputSel)})`);
    assert(!slashMobile, `${cfg.prefix}：移动端不绑定 / 快捷键`);
  } else {
    await cdp.waitFor(
      `!!document.querySelector(${JSON.stringify(inputSel)}) && document.activeElement === document.querySelector(${JSON.stringify(inputSel)})`,
      `${cfg.prefix}：/ 快捷键展开并聚焦`,
    );
    const slash = await cdp.eval(`(() => {
      const input = document.querySelector(${JSON.stringify(inputSel)});
      return {
        open: !!input,
        focused: document.activeElement === input,
        expanded: document.querySelector(${JSON.stringify(toggleSel)})?.getAttribute('aria-expanded') ?? '',
        value: input?.value ?? '',
      };
    })()`);
    assert(
      slash.open && slash.focused && slash.expanded === 'true' && slash.value === '',
      `${cfg.prefix}：按 / 展开搜索行并聚焦输入框`,
      JSON.stringify(slash),
    );
    await cdp.click(clearSel);
    await cdp.waitFor(
      `!document.querySelector(${JSON.stringify(inputSel)}) && document.activeElement === document.querySelector(${JSON.stringify(toggleSel)})`,
      `${cfg.prefix}：收起（/ 测试后）`,
    );
    await cdp.pressKey('/', { ctrl: true });
    await sleep(150);
    const ctrlSlash = await cdp.eval(`!!document.querySelector(${JSON.stringify(inputSel)})`);
    assert(!ctrlSlash, `${cfg.prefix}：Ctrl+/ 不触发搜索`);
  }

  const finalOverflow = await cdp.eval(`(() => {
    const main = document.querySelector(${JSON.stringify(mainSel)});
    return {
      page: document.documentElement.scrollWidth - window.innerWidth,
      main: main ? main.scrollWidth - main.clientWidth : 0,
    };
  })()`);
  assert(
    finalOverflow.page <= 1 && finalOverflow.main <= 1,
    `${cfg.prefix}：交互结束后无横向溢出`,
    JSON.stringify(finalOverflow),
  );
  return defaultState;
}

/**
 * 会话页行内全局搜索（桌面 488 / 移动 393 / 360 共用）：
 * 覆盖层展开无重排、自动聚焦、输入出结果（会话分组 + 消息/文件）、文件筛选、拼音、排序、
 * 分页、空态、Enter / 点击跳转并收起、清空恢复列表、Esc 两级、✕ 两态、失焦两类与无横向溢出。
 * 结束状态：回到会话列表，搜索行收起。
 */
async function exerciseConvoSearchInline(cdp, cfg) {
  const mobile = cfg.mobile === true;
  const rowSel = `#${cfg.rowId}`;
  const inputSel = `${rowSel} .${mobile ? 'dev-search-input' : 'ua-dev-search-input'}`;
  const clearSel = `${rowSel} .${mobile ? 'dev-search-clear' : 'ua-dev-search-clear'}`;
  const toggleSel = cfg.toggleSel;
  const rootSel = `#${cfg.resultsId}`;
  const listSel = cfg.listRowSel;
  const titleTextSel = cfg.titleTextSel;
  const chatLogSel = cfg.chatLogSel;
  const backSel = cfg.backSel;

  const overflow = () => cdp.eval(`(() => {
    const main = document.querySelector(${JSON.stringify(mobile ? '.appmain' : '.ua-main')});
    const results = document.querySelector(${JSON.stringify(`${rootSel} .cs-results`)});
    return {
      page: document.documentElement.scrollWidth - window.innerWidth,
      main: main ? main.scrollWidth - main.clientWidth : 0,
      results: results ? results.scrollWidth - results.clientWidth : 0,
    };
  })()`);

  const waitOpen = (label) => cdp.waitFor(
    `!!document.querySelector(${JSON.stringify(rowSel)}) && document.activeElement === document.querySelector(${JSON.stringify(inputSel)})`,
    `${cfg.prefix}：${label}`,
  );
  const backToList = async (label) => {
    await cdp.click(backSel);
    await cdp.waitFor(`document.querySelectorAll(${JSON.stringify(listSel)}).length >= 2`, `${cfg.prefix}：${label}返回会话列表`);
  };
  const openInline = async (label) => {
    await cdp.click(toggleSel);
    await waitOpen(label);
  };

  // 1) 覆盖层展开/收起无重排（复用设备页 / 文件页同一套断言）。
  const overlay = await verifySearchOverlayNoReflow(cdp, {
    prefix: cfg.prefix,
    platform: mobile ? 'mobile' : 'desktop',
    rowId: cfg.rowId,
    toggleSel,
    firstItemSel: listSel,
    titleSel: cfg.titleSel,
    countSel: cfg.countSel,
  });

  // 2) 点击图标展开：空 query 下方仍是会话列表，结果区隐藏；不再弹全局弹窗 / 底板。
  //    收起后再次展开同样是第一帧即完整终态（无动画）。
  await openInline('点击图标展开并聚焦');
  const opened = await cdp.eval(`(() => {
    const root = document.querySelector(${JSON.stringify(rootSel)});
    const input = document.querySelector(${JSON.stringify(inputSel)});
    return {
      placeholder: input?.getAttribute('placeholder') ?? '',
      aria: input?.getAttribute('aria-label') ?? '',
      listRows: document.querySelectorAll(${JSON.stringify(listSel)}).length,
      resultsHidden: root?.hasAttribute('hidden') ?? null,
      scope: root?.querySelector('.cs-scope')?.textContent ?? '',
      filter: root?.querySelector('.cs-filter')?.textContent ?? '',
      sheet: !!document.querySelector('.sheet'),
      dialog: !!document.querySelector('.chat-search-dialog'),
    };
  })()`);
  assert(
    opened.placeholder.includes('搜索会话或聊天记录') && opened.aria.includes('搜索会话或聊天记录'),
    `${cfg.prefix}：行内搜索框 placeholder / aria 与全局搜索一致`,
    JSON.stringify(opened),
  );
  assert(
    opened.listRows >= 2 && opened.resultsHidden === true && !opened.sheet && !opened.dialog,
    `${cfg.prefix}：空 query 保留会话列表、结果区隐藏且不出现全局弹窗 / 底板`,
    JSON.stringify(opened),
  );
  assert(
    opened.scope.includes('仅搜索本机保留的聊天记录') && opened.filter.includes('只显示文件传输记录'),
    `${cfg.prefix}：内嵌面板保留范围提示与文件筛选`,
    JSON.stringify(opened),
  );

  // 3) 输入「报告」：会话 / 消息 / 文件结果与计数；原会话列表隐藏。
  await cdp.typeInto(inputSel, '报告');
  await cdp.waitFor(
    `document.querySelectorAll(${JSON.stringify(`${rootSel} .cs-row`)}).length === 3`,
    `${cfg.prefix}：行内全局搜索结果`,
  );
  const report = await cdp.eval(`(() => {
    const root = document.querySelector(${JSON.stringify(rootSel)});
    return {
      rows: [...root.querySelectorAll('.cs-row')].map((el) => ({
        who: el.querySelector('.cs-who')?.textContent?.trim() ?? '',
        kind: el.querySelector('.cs-kind')?.textContent?.trim() ?? '',
        body: el.querySelector('.cs-body')?.textContent?.trim() ?? '',
      })),
      listRows: document.querySelectorAll(${JSON.stringify(listSel)}).length,
      count: root.querySelector('.cs-count')?.textContent?.trim() ?? '',
      hidden: root.hasAttribute('hidden'),
    };
  })()`);
  assert(
    report.rows.some((r) => r.who.includes('Alice-PC')) && report.rows.some((r) => r.who.includes('Bob-Phone')),
    `${cfg.prefix}：全局搜索跨会话命中`,
    JSON.stringify(report),
  );
  assert(
    report.rows.some((r) => r.kind === '消息') && report.rows.some((r) => r.kind === '文件'),
    `${cfg.prefix}：全局搜索包含文字与文件记录`,
    JSON.stringify(report),
  );
  assert(
    report.listRows === 0 && !report.hidden && /\d+/.test(report.count) && report.count.includes('项'),
    `${cfg.prefix}：输入非空隐藏原会话列表并显示结果计数`,
    JSON.stringify(report),
  );
  await assertFirstResultClear(cdp, rowSel, `${rootSel} .cs-row`, `${cfg.prefix}：首条结果不被搜索条遮挡`);
  const ov1 = await overflow();
  assert(ov1.page <= 1 && ov1.main <= 1 && ov1.results <= 1, `${cfg.prefix}：结果态无横向溢出`, JSON.stringify(ov1));

  // 4) 只显示文件传输记录。
  await cdp.click(`${rootSel} .cs-filter`);
  await sleep(200);
  const fileRows = await cdp.eval(`[...document.querySelectorAll(${JSON.stringify(`${rootSel} .cs-row`)})].map((el) => ({
    kind: el.querySelector('.cs-kind')?.textContent?.trim() ?? '',
    body: el.querySelector('.cs-body')?.textContent?.trim() ?? '',
  }))`);
  assert(
    fileRows.length === 1 && fileRows[0].kind === '文件' && fileRows[0].body.includes('季度报告.pdf'),
    `${cfg.prefix}：只显示文件传输记录只列出文件记录`,
    JSON.stringify(fileRows),
  );
  assert(
    !fileRows.some((r) => r.body.includes('报告明天发你') || r.body.includes('季度报告的数据')),
    `${cfg.prefix}：文件筛选排除文字结果`,
    JSON.stringify(fileRows),
  );
  await cdp.click(`${rootSel} .cs-filter`);
  await sleep(150);

  // 5) 会话分组：标题 / 计数 / 高亮 / 类型，仅会话命中时无空态。
  await cdp.typeInto(inputSel, '重复副本');
  await cdp.waitFor(
    `document.querySelectorAll(${JSON.stringify(`${rootSel} .cs-convo-row`)}).length === 1`,
    `${cfg.prefix}：会话分组`,
  );
  const convoOnly = await cdp.eval(`(() => {
    const root = document.querySelector(${JSON.stringify(rootSel)});
    const row = root.querySelector('.cs-convo-row');
    return {
      group: root.querySelector('.cs-convo-group .cs-group-head > span')?.textContent?.trim() ?? '',
      groupCount: root.querySelector('.cs-convo-group .cs-group-num')?.textContent?.trim() ?? '',
      name: row?.querySelector('.cs-convo-name')?.textContent?.trim() ?? '',
      mark: row?.querySelector('.cs-mark')?.textContent?.trim() ?? '',
      kind: row?.querySelector('.cs-kind')?.textContent?.trim() ?? '',
      messageRows: root.querySelectorAll('.cs-row:not(.cs-convo-row)').length,
      empty: !!root.querySelector('.cs-empty'),
      count: root.querySelector('.cs-count')?.textContent?.trim() ?? '',
    };
  })()`);
  assert(
    convoOnly.group.includes('会话') && convoOnly.groupCount.includes('1') && convoOnly.name.includes('重复副本'),
    `${cfg.prefix}：会话分组标题与命中`,
    JSON.stringify(convoOnly),
  );
  assert(
    convoOnly.mark === '重复副本' && convoOnly.kind.includes('群发'),
    `${cfg.prefix}：会话结果高亮关键词并显示类型`,
    JSON.stringify(convoOnly),
  );
  assert(
    convoOnly.messageRows === 0 && !convoOnly.empty && convoOnly.count.includes('1'),
    `${cfg.prefix}：只有会话命中时不显示空态且计数正确`,
    JSON.stringify(convoOnly),
  );
  const ov2 = await overflow();
  assert(ov2.page <= 1 && ov2.main <= 1 && ov2.results <= 1, `${cfg.prefix}：会话分组结果无横向溢出`, JSON.stringify(ov2));

  // 文件筛选隐藏会话分组。
  await cdp.click(`${rootSel} .cs-filter`);
  await sleep(200);
  const convoFiltered = await cdp.eval(`({
    groups: document.querySelectorAll(${JSON.stringify(`${rootSel} .cs-convo-group`)}).length,
    rows: document.querySelectorAll(${JSON.stringify(`${rootSel} .cs-row`)}).length,
    empty: document.querySelector(${JSON.stringify(`${rootSel} .cs-empty`)})?.innerText ?? '',
  })`);
  assert(
    convoFiltered.groups === 0 && convoFiltered.rows === 0 && convoFiltered.empty.includes('没有匹配'),
    `${cfg.prefix}：只显示文件传输记录时隐藏会话分组`,
    JSON.stringify(convoFiltered),
  );
  await cdp.click(`${rootSel} .cs-filter`);
  await cdp.waitFor(
    `document.querySelectorAll(${JSON.stringify(`${rootSel} .cs-convo-row`)}).length === 1`,
    `${cfg.prefix}：关闭文件筛选恢复会话分组`,
  );

  // 6) 会话拼音全拼 / 首字母。
  await cdp.typeInto(inputSel, 'chongfu');
  await cdp.waitFor(
    `document.querySelector(${JSON.stringify(`${rootSel} .cs-convo-row .cs-convo-name`)})?.textContent?.includes('重复副本')`,
    `${cfg.prefix}：会话全拼搜索`,
    15_000,
  );
  await cdp.typeInto(inputSel, 'cf');
  await cdp.waitFor(
    `document.querySelector(${JSON.stringify(`${rootSel} .cs-convo-row .cs-convo-name`)})?.textContent?.includes('重复副本')`,
    `${cfg.prefix}：会话首字母搜索`,
    15_000,
  );
  assert(true, `${cfg.prefix}：会话支持全拼与首字母搜索`);

  // 7) 会话分组排在消息之前且计数含会话。
  await cdp.typeInto(inputSel, 'Bob');
  await cdp.waitFor(
    `!!document.querySelector(${JSON.stringify(`${rootSel} .cs-convo-row`)}) && document.querySelectorAll(${JSON.stringify(`${rootSel} .cs-results > .cs-list .cs-row`)}).length > 0`,
    `${cfg.prefix}：全局搜索会话与消息同屏`,
  );
  const groupOrder = await cdp.eval(`(() => {
    const root = document.querySelector(${JSON.stringify(rootSel)});
    const group = root.querySelector('.cs-convo-group');
    const list = root.querySelector('.cs-results > .cs-list');
    return {
      order: group && list ? !!(group.compareDocumentPosition(list) & Node.DOCUMENT_POSITION_FOLLOWING) : false,
      count: root.querySelector('.cs-count')?.textContent?.trim() ?? '',
    };
  })()`);
  assert(groupOrder.order, `${cfg.prefix}：会话分组排在消息结果之前`, JSON.stringify(groupOrder));
  assert(groupOrder.count.includes('项') && /\d+/.test(groupOrder.count), `${cfg.prefix}：全局搜索计数包含会话与消息`, JSON.stringify(groupOrder));

  // 8) 会话分组与消息各自分页。
  await cdp.typeInto(inputSel, '设备');
  await cdp.waitFor(
    `document.querySelectorAll(${JSON.stringify(`${rootSel} .cs-convo-row`)}).length === 60 && document.querySelectorAll(${JSON.stringify(`${rootSel} .cs-results > .cs-list .cs-row`)}).length === 60`,
    `${cfg.prefix}：会话与消息首批分页`,
  );
  const convoMore = await cdp.eval(`document.querySelector(${JSON.stringify(`${rootSel} .cs-convo-group .cs-more button`)})?.textContent?.trim() ?? ''`);
  assert(convoMore.includes('还有 435 项'), `${cfg.prefix}：会话分组按 60 条分页`, convoMore);
  await cdp.click(`${rootSel} .cs-convo-group .cs-more button`);
  await cdp.waitFor(
    `document.querySelectorAll(${JSON.stringify(`${rootSel} .cs-convo-row`)}).length === 120 && document.querySelectorAll(${JSON.stringify(`${rootSel} .cs-results > .cs-list .cs-row`)}).length === 60`,
    `${cfg.prefix}：会话分组显示更多不影响消息分页`,
  );
  assert(true, `${cfg.prefix}：会话分组独立分页且不受消息分页影响`);

  // 9) 无任何命中空态。
  await cdp.typeInto(inputSel, 'zzzz-no-hit');
  await cdp.waitFor(`!!document.querySelector(${JSON.stringify(`${rootSel} .cs-empty`)})`, `${cfg.prefix}：无结果空态`);
  const noHit = await cdp.eval(`({
    convoRows: document.querySelectorAll(${JSON.stringify(`${rootSel} .cs-convo-row`)}).length,
    messageRows: document.querySelectorAll(${JSON.stringify(`${rootSel} .cs-row`)}).length,
    text: document.querySelector(${JSON.stringify(`${rootSel} .cs-empty`)})?.innerText ?? '',
  })`);
  assert(
    noHit.convoRows === 0 && noHit.messageRows === 0 && noHit.text.includes('没有匹配'),
    `${cfg.prefix}：无任何命中时显示空态`,
    JSON.stringify(noHit),
  );

  // 10) Enter 打开首条会话结果并收起行内搜索。
  await cdp.typeInto(inputSel, '重复副本');
  await cdp.waitFor(`document.querySelectorAll(${JSON.stringify(`${rootSel} .cs-convo-row`)}).length === 1`, `${cfg.prefix}：Enter 会话搜索`);
  await cdp.pressKey('Enter', { code: 'Enter', vk: 13 });
  await cdp.waitFor(`!document.querySelector(${JSON.stringify(rowSel)})`, `${cfg.prefix}：Enter 打开会话并收起行内搜索`);
  await cdp.waitFor(
    `document.querySelector(${JSON.stringify(titleTextSel)})?.textContent?.includes('重复副本')`,
    `${cfg.prefix}：Enter 进入会话`,
  );
  assert(!(await cdp.eval(`!!document.querySelector('.chat-search-dialog, .sheet')`)), `${cfg.prefix}：Enter 打开会话未经过全局弹窗 / 底板`);
  await backToList('Enter 会话跳转后');

  // 11) 点击会话结果：清空/收起行内搜索后进入对应会话。
  await openInline('重新打开行内搜索（点击会话）');
  await cdp.typeInto(inputSel, '重复副本');
  await cdp.waitFor(`document.querySelectorAll(${JSON.stringify(`${rootSel} .cs-convo-row`)}).length === 1`, `${cfg.prefix}：点击会话测试搜索`);
  await cdp.click(`${rootSel} .cs-convo-row`);
  await cdp.waitFor(`!document.querySelector(${JSON.stringify(rowSel)})`, `${cfg.prefix}：点击会话结果收起行内搜索`);
  await cdp.waitFor(
    `document.querySelector(${JSON.stringify(titleTextSel)})?.textContent?.includes('重复副本')`,
    `${cfg.prefix}：点击会话结果进入会话`,
  );
  await backToList('点击会话跳转后');

  // 12) 全局搜索里的消息拼音（首字母 / 全拼）。
  await openInline('重新打开行内搜索（消息搜索）');
  await cdp.typeInto(inputSel, 'bj');
  await cdp.waitFor(
    `[...document.querySelectorAll(${JSON.stringify(`${rootSel} .cs-row .cs-body`)})].some((el) => el.textContent.includes('布局效果测试'))`,
    `${cfg.prefix}：拼音首字母搜索结果`,
    15_000,
  );
  assert(true, `${cfg.prefix}：中文拼音首字母搜索命中消息`);
  await cdp.typeInto(inputSel, 'buju');
  await cdp.waitFor(
    `[...document.querySelectorAll(${JSON.stringify(`${rootSel} .cs-row .cs-body`)})].some((el) => el.textContent.includes('布局效果测试'))`,
    `${cfg.prefix}：拼音全拼搜索结果`,
    15_000,
  );
  assert(true, `${cfg.prefix}：中文拼音全拼搜索命中消息`);

  // 13) 命中字段提示（引用内容）。
  await cdp.typeInto(inputSel, '隐藏引用');
  await cdp.waitFor(`document.querySelectorAll(${JSON.stringify(`${rootSel} .cs-row`)}).length === 1`, `${cfg.prefix}：引用字段搜索结果`);
  const quoteHint = await cdp.eval(`(() => {
    const row = document.querySelector(${JSON.stringify(`${rootSel} .cs-row`)});
    return {
      body: row?.querySelector('.cs-body')?.textContent?.trim() ?? '',
      hint: row?.querySelector('.cs-hint')?.textContent?.trim() ?? '',
    };
  })()`);
  assert(
    quoteHint.hint.includes('引用内容：隐藏引用关键字') && !quoteHint.body.includes('隐藏引用'),
    `${cfg.prefix}：搜索结果显示命中的引用内容提示`,
    JSON.stringify(quoteHint),
  );

  // 14) IME 组合期间回车不触发跳转。
  await cdp.typeInto(inputSel, '报告');
  await cdp.waitFor(`document.querySelectorAll(${JSON.stringify(`${rootSel} .cs-row`)}).length === 3`, `${cfg.prefix}：IME 测试前搜索结果`);
  await cdp.eval(`(() => {
    const input = document.querySelector(${JSON.stringify(inputSel)});
    input.focus();
    const ev = new KeyboardEvent('keydown', { key: 'Enter', code: 'Enter', bubbles: true, cancelable: true, isComposing: true });
    input.dispatchEvent(ev);
  })()`);
  await sleep(150);
  const imeSearch = await cdp.eval(`({
    open: !!document.querySelector(${JSON.stringify(rowSel)}),
    input: document.querySelector(${JSON.stringify(inputSel)})?.value ?? '',
    inChat: !!document.querySelector('.chat-log, .chatlog'),
  })`);
  assert(
    imeSearch.open && imeSearch.input === '报告' && !imeSearch.inChat,
    `${cfg.prefix}：IME 组合期间回车不触发搜索跳转`,
    JSON.stringify(imeSearch),
  );

  // 15) 消息结果超过 60 条分页。
  await cdp.typeInto(inputSel, '分页');
  await cdp.waitFor(`document.querySelectorAll(${JSON.stringify(`${rootSel} .cs-row`)}).length === 60`, `${cfg.prefix}：搜索分页首批 60 条`);
  const pageInfo = await cdp.eval(`({
    count: document.querySelectorAll(${JSON.stringify(`${rootSel} .cs-row`)}).length,
    more: document.querySelector(${JSON.stringify(`${rootSel} .cs-more button`)})?.textContent?.trim() ?? '',
  })`);
  assert(pageInfo.count === 60 && pageInfo.more.includes('还有 15 项'), `${cfg.prefix}：搜索结果超过 60 条时分页`, JSON.stringify(pageInfo));
  await cdp.click(`${rootSel} .cs-more button`);
  await cdp.waitFor(`document.querySelectorAll(${JSON.stringify(`${rootSel} .cs-row`)}).length === 75`, `${cfg.prefix}：显示更多加载 75 条`);
  assert(true, `${cfg.prefix}：点击显示更多补齐剩余搜索结果`);

  // 16) 跨会话重复 id：3 条结果，点 Bob 那条打开并高亮正确会话里的消息。
  await cdp.typeInto(inputSel, '跨会话重复');
  await cdp.waitFor(`document.querySelectorAll(${JSON.stringify(`${rootSel} .cs-row`)}).length === 3`, `${cfg.prefix}：跨会话重复 id 搜索结果`);
  const dupRows = await cdp.eval(`[...document.querySelectorAll(${JSON.stringify(`${rootSel} .cs-row`)})].map((el, index) => ({
    index,
    who: el.querySelector('.cs-who')?.textContent?.trim() ?? '',
    body: el.querySelector('.cs-body')?.textContent?.trim() ?? '',
  }))`);
  assert(
    dupRows.length === 3 && dupRows.every((r) => r.body.includes('跨会话重复标识')),
    `${cfg.prefix}：重复 id 在多个会话中各自成为独立结果`,
    JSON.stringify(dupRows),
  );
  const bobIndex = dupRows.findIndex((r) => r.who.includes('Bob-Phone'));
  assert(bobIndex >= 0, `${cfg.prefix}：重复 id 结果包含 Bob-Phone 会话`, JSON.stringify(dupRows));
  await cdp.click(`${rootSel} .cs-row`, bobIndex);
  await cdp.waitFor(`!document.querySelector(${JSON.stringify(rowSel)})`, `${cfg.prefix}：点击跨会话结果收起行内搜索`);
  await cdp.waitFor(`document.querySelector(${JSON.stringify(titleTextSel)})?.textContent?.includes('Bob-Phone')`, `${cfg.prefix}：点击结果打开目标会话`);
  await cdp.waitFor(`!!document.querySelector(${JSON.stringify(`${chatLogSel} [data-id="dup-1"].jump`)})`, `${cfg.prefix}：目标会话消息高亮`);
  await sleep(100);
  const dupView = await chatViewportInfo(cdp, `${chatLogSel} [data-id="dup-1"]`);
  assert(dupView?.jump && dupView.fullyVisible, `${cfg.prefix}：点击结果后目标消息在可视区域内高亮`, JSON.stringify(dupView));
  const markAfterDup = await cdp.eval(`(window.__MOCK_CALLS__ || []).filter((c) => c.cmd === 'chat_mark_read').map((c) => c.args)`);
  assert(
    markAfterDup.some((args) => JSON.stringify(args?.peerIds) === JSON.stringify(['dev-b'])),
    `${cfg.prefix}：切换到 Bob 时 chat_mark_read 精确标记 dev-b`,
    JSON.stringify(markAfterDup),
  );
  await backToList('跨会话跳转后');

  // 17) Esc 两级：非空清空并保持展开聚焦；空则收起并还焦点给图标。
  await openInline('Esc 测试展开');
  await cdp.typeInto(inputSel, 'Bob');
  await cdp.waitFor(`document.querySelectorAll(${JSON.stringify(`${rootSel} .cs-row`)}).length > 0`, `${cfg.prefix}：Esc 前过滤`);
  await cdp.pressKey('Escape');
  await cdp.waitFor(
    `document.querySelector(${JSON.stringify(inputSel)})?.value === '' && document.querySelectorAll(${JSON.stringify(listSel)}).length >= 2`,
    `${cfg.prefix}：Esc 清空查询`,
  );
  const escNonEmpty = await cdp.eval(`(() => {
    const input = document.querySelector(${JSON.stringify(inputSel)});
    const toggle = document.querySelector(${JSON.stringify(toggleSel)});
    return {
      open: !!input,
      focused: document.activeElement === input,
      expanded: toggle?.getAttribute('aria-expanded') ?? '',
      clearLabel: document.querySelector(${JSON.stringify(clearSel)})?.getAttribute('aria-label') ?? '',
      listRows: document.querySelectorAll(${JSON.stringify(listSel)}).length,
      resultsHidden: document.querySelector(${JSON.stringify(rootSel)})?.hasAttribute('hidden') ?? null,
    };
  })()`);
  assert(
    escNonEmpty.open && escNonEmpty.focused && escNonEmpty.expanded === 'true' &&
      escNonEmpty.clearLabel === '收起搜索' && escNonEmpty.listRows >= 2 && escNonEmpty.resultsHidden === true,
    `${cfg.prefix}：Esc 非空先清空并保持展开聚焦（恢复会话列表）`,
    JSON.stringify(escNonEmpty),
  );
  await cdp.pressKey('Escape');
  await cdp.waitFor(
    `!document.querySelector(${JSON.stringify(rowSel)}) && document.activeElement === document.querySelector(${JSON.stringify(toggleSel)})`,
    `${cfg.prefix}：Esc 空时收起并还原焦点`,
  );
  const escEmpty = await cdp.eval(`(() => {
    const toggle = document.querySelector(${JSON.stringify(toggleSel)});
    return {
      input: !!document.querySelector(${JSON.stringify(inputSel)}),
      expanded: toggle?.getAttribute('aria-expanded') ?? '',
      focusedIcon: document.activeElement === toggle,
      listRows: document.querySelectorAll(${JSON.stringify(listSel)}).length,
    };
  })()`);
  assert(
    !escEmpty.input && escEmpty.expanded === 'false' && escEmpty.focusedIcon && escEmpty.listRows >= 2,
    `${cfg.prefix}：Esc 为空时收起搜索行并把焦点还给图标`,
    JSON.stringify(escEmpty),
  );

  // 18) ✕ 两态：非空清空保持聚焦；空则收起并还焦点。
  await openInline('✕ 测试展开');
  await cdp.typeInto(inputSel, 'Bob');
  await cdp.waitFor(`document.querySelectorAll(${JSON.stringify(`${rootSel} .cs-row`)}).length > 0`, `${cfg.prefix}：✕ 清空前过滤`);
  await cdp.click(clearSel);
  await cdp.waitFor(
    `document.querySelector(${JSON.stringify(inputSel)})?.value === '' && document.querySelectorAll(${JSON.stringify(listSel)}).length >= 2 && document.activeElement === document.querySelector(${JSON.stringify(inputSel)}) && document.querySelector(${JSON.stringify(clearSel)})?.getAttribute('aria-label') === '收起搜索'`,
    `${cfg.prefix}：非空 ✕ 清空并保持展开聚焦`,
  );
  const cleared = await cdp.eval(`({
    open: !!document.querySelector(${JSON.stringify(inputSel)}),
    listRows: document.querySelectorAll(${JSON.stringify(listSel)}).length,
    resultsHidden: document.querySelector(${JSON.stringify(rootSel)})?.hasAttribute('hidden') ?? null,
  })`);
  assert(
    cleared.open && cleared.listRows >= 2 && cleared.resultsHidden === true,
    `${cfg.prefix}：非空 ✕ 清空后恢复会话列表、✕ 变为「收起搜索」`,
    JSON.stringify(cleared),
  );
  await cdp.click(clearSel);
  await cdp.waitFor(
    `!document.querySelector(${JSON.stringify(rowSel)}) && document.activeElement === document.querySelector(${JSON.stringify(toggleSel)})`,
    `${cfg.prefix}：空态 ✕ 收起并还原焦点`,
  );
  assert(true, `${cfg.prefix}：空态 ✕ 收起搜索并还焦点给图标`);

  // 19) 空 query 失焦自动收起；query 非空失焦保留。
  await openInline('失焦测试展开');
  await clickOutsideSearchOverlay(cdp, rowSel);
  await cdp.waitFor(`!document.querySelector(${JSON.stringify(rowSel)})`, `${cfg.prefix}：空 query 失焦自动收起`);
  const blurEmpty = await cdp.eval(`({
    input: !!document.querySelector(${JSON.stringify(inputSel)}),
    expanded: document.querySelector(${JSON.stringify(toggleSel)})?.getAttribute('aria-expanded') ?? '',
    focusedIcon: document.activeElement === document.querySelector(${JSON.stringify(toggleSel)}),
    listRows: document.querySelectorAll(${JSON.stringify(listSel)}).length,
  })`);
  assert(
    !blurEmpty.input && blurEmpty.expanded === 'false' && !blurEmpty.focusedIcon && blurEmpty.listRows >= 2,
    `${cfg.prefix}：空 query 失焦自动收起（不抢焦点）`,
    JSON.stringify(blurEmpty),
  );
  await openInline('非空失焦测试展开');
  await cdp.typeInto(inputSel, 'Bob');
  await cdp.waitFor(`document.querySelectorAll(${JSON.stringify(`${rootSel} .cs-row`)}).length > 0`, `${cfg.prefix}：非空失焦前过滤`);
  await clickOutsideSearchOverlay(cdp, rowSel);
  await sleep(150);
  const blurNonEmpty = await cdp.eval(`(() => {
    const input = document.querySelector(${JSON.stringify(inputSel)});
    return {
      open: !!input,
      focused: document.activeElement === input,
      value: input?.value ?? '',
      rows: document.querySelectorAll(${JSON.stringify(`${rootSel} .cs-row`)}).length,
      listRows: document.querySelectorAll(${JSON.stringify(listSel)}).length,
    };
  })()`);
  assert(
    blurNonEmpty.open && !blurNonEmpty.focused && blurNonEmpty.value === 'Bob' && blurNonEmpty.rows > 0 && blurNonEmpty.listRows === 0,
    `${cfg.prefix}：query 非空时失焦不收起且结果保留`,
    JSON.stringify(blurNonEmpty),
  );
  // 清空并收起，恢复列表。
  await cdp.click(clearSel);
  await cdp.waitFor(
    `document.querySelector(${JSON.stringify(inputSel)})?.value === '' && document.querySelectorAll(${JSON.stringify(listSel)}).length >= 2 && document.activeElement === document.querySelector(${JSON.stringify(inputSel)})`,
    `${cfg.prefix}：非空失焦后清除恢复列表`,
  );
  await cdp.click(clearSel);
  await cdp.waitFor(`!document.querySelector(${JSON.stringify(rowSel)})`, `${cfg.prefix}：清除后收起搜索行`);

  const finalOv = await overflow();
  assert(finalOv.page <= 1 && finalOv.main <= 1, `${cfg.prefix}：交互结束后无横向溢出`, JSON.stringify(finalOv));
}

async function openDesktopFilesTab(cdp, segIndex) {
  await cdp.click('.ua-tab', 1);
  await cdp.waitFor(`!!document.querySelector('.ua-segbar')`, '桌面文件页出现');
  if (segIndex > 0) {
    await cdp.click('.ua-seg', segIndex);
  }
}

/** 直接写输入框值并派发 input：用于在防抖窗口内检查「正在搜索…」或快速改 query 的取消行为。 */
async function setSearchInput(cdp, inputSel, text) {
  const ok = await cdp.eval(`(() => {
    const el = document.querySelector(${JSON.stringify(inputSel)});
    if (!el) return false;
    el.focus();
    el.value = ${JSON.stringify(text)};
    el.dispatchEvent(new Event('input', { bubbles: true }));
    return true;
  })()`);
  if (!ok) throw new Error(`找不到搜索输入框：${inputSel}`);
  await sleep(40);
}

function makeLimitFixture() {
  const matches = Array.from({ length: 205 }, (_, i) => ({
    name: `命中样本${String(i + 1).padStart(3, '0')}.txt`,
    isDir: false,
    size: i + 1,
    modified: '2026-01-04T10:00:00Z',
  }));
  const fillers = Array.from({ length: 995 }, (_, i) => ({
    name: `填充条目${String(i + 1).padStart(4, '0')}.dat`,
    isDir: false,
    size: i + 1,
    modified: '2026-01-04T10:00:00Z',
  }));
  return {
    peerTrees: {
      ...FILE_PEER_TREES_FIXTURE,
      'dev-a:ps-docs:': [...matches, ...fillers],
    },
  };
}

async function scenarioRecursiveFileSearchDesktop(browser, url) {
  console.log('\n--- 桌面文件页递归搜索（488px）---');
  const { cdp } = await openPage(browser, url, 'desktop', 488, 660, {
    devices: FILE_SEARCH_DEVICES,
  });
  try {
    await cdp.click('.orb');
    await cdp.waitFor(`document.querySelector('.orb-stage')?.classList.contains('open')`, '桌面递归搜索：面板展开');
    await cdp.waitFor(`document.querySelectorAll('.ua-convo').length >= 2`, '桌面递归搜索：启动完成');
    await openDesktopFilesTab(cdp, 0);
    await cdp.waitFor(`document.querySelectorAll('.ua-inbox .ua-received:not([hidden] *):not(.ua-inbox-children *)').length === 4`, '桌面递归搜索：收件 4 条');

    // 先展开「设计稿」目录，后面验证搜索不丢展开状态
    await cdp.click('.ua-inbox .ua-rowchev');
    await cdp.waitFor(
      `[...document.querySelectorAll('.ua-inbox .ua-inbox-children')].some((el) => el.textContent?.includes('草图.png'))`,
      '桌面递归搜索：展开收件目录',
    );
    await cdp.click('.ua-inbox .ua-dev-search-btn');
    await cdp.waitFor(`document.activeElement === document.querySelector('#inboxSearchRow .ua-dev-search-input')`, '桌面递归搜索：收件搜索展开');

    // 防抖期内：正在搜索… + 原树隐藏 + 计数归零
    await setSearchInput(cdp, '#inboxSearchRow .ua-dev-search-input', '年度预算');
    const loading = await cdp.eval(`(() => ({
      status: document.querySelector('.ua-inbox .ua-file-search-status')?.textContent?.trim() ?? '',
      count: document.querySelector('.ua-inbox .ua-section-head .ua-head-actions .num')?.textContent?.trim() ?? '',
      hiddenTree: !!document.querySelector('.ua-inbox .ua-list[hidden]'),
    }))()`);
    assert(
      loading.status === '正在搜索…' && loading.count === '匹配 0 / 4 个' && loading.hiddenTree,
      '桌面 488 收件：遍历中显示「正在搜索…」并隐藏原树',
      JSON.stringify(loading),
    );

    // 嵌套文件命中 + 名称 + 相对路径 + 计数
    await cdp.waitFor(
      `[...document.querySelectorAll('.ua-inbox .ua-received:not([hidden] *):not(.ua-inbox-children *)')].some((el) => el.textContent?.includes('年度预算.xlsx') && el.textContent?.includes('Bob-Phone/设计稿/2026/年度预算.xlsx'))`,
      '桌面递归搜索：收件嵌套文件命中',
    );
    const nestedInbox = await cdp.eval(`(() => {
      const rows = [...document.querySelectorAll('.ua-inbox .ua-received:not([hidden] *):not(.ua-inbox-children *)')];
      return {
        rows: rows.length,
        text: rows[0]?.textContent?.trim() ?? '',
        count: document.querySelector('.ua-inbox .ua-section-head .ua-head-actions .num')?.textContent?.trim() ?? '',
        status: document.querySelector('.ua-inbox .ua-file-search-status')?.textContent?.trim() ?? '',
        folder: !!rows[0]?.querySelector('.ua-filetile.folder'),
      };
    })()`);
    assert(
      nestedInbox.rows === 1 && nestedInbox.text.includes('年度预算.xlsx') &&
        nestedInbox.text.includes('Bob-Phone/设计稿/2026/年度预算.xlsx') &&
        nestedInbox.count === '匹配 1 / 4 个' && nestedInbox.status === '' && !nestedInbox.folder,
      '桌面 488 收件：嵌套文件名 + 相对路径 + 匹配计数',
      JSON.stringify(nestedInbox),
    );
    await assertFirstResultClear(cdp, '#inboxSearchRow', '.ua-inbox .ua-received:not([hidden] *)', '桌面 488 收件：递归首条结果不被搜索条遮挡');

    // 拼音首字母 + 路径片段 + 文件夹命中
    await cdp.typeInto('#inboxSearchRow .ua-dev-search-input', 'ndys');
    await cdp.waitFor(
      `[...document.querySelectorAll('.ua-inbox .ua-received:not([hidden] *):not(.ua-inbox-children *)')].some((el) => el.textContent?.includes('年度预算.xlsx'))`,
      '桌面递归搜索：收件拼音首字母命中嵌套文件',
    );
    assert(true, '桌面 488 收件：拼音首字母命中嵌套文件');
    await cdp.typeInto('#inboxSearchRow .ua-dev-search-input', '2026/归档');
    await cdp.waitFor(
      `document.querySelectorAll('.ua-inbox .ua-received:not([hidden] *):not(.ua-inbox-children *)').length === 2`,
      '桌面递归搜索：收件路径片段命中目录与文件',
    );
    const inboxPathHit = await cdp.eval(`(() => {
      const rows = [...document.querySelectorAll('.ua-inbox .ua-received:not([hidden] *):not(.ua-inbox-children *)')];
      return {
        rows: rows.length,
        first: rows[0]?.textContent?.trim() ?? '',
        second: rows[1]?.textContent?.trim() ?? '',
        folder: !!rows[0]?.querySelector('.ua-filetile.folder'),
      };
    })()`);
    assert(
      inboxPathHit.rows === 2 && inboxPathHit.first.includes('归档') &&
        inboxPathHit.first.includes('Bob-Phone/设计稿/2026/归档') &&
        inboxPathHit.second.includes('报告-归档.pdf') && inboxPathHit.folder,
      '桌面 488 收件：路径片段 / 文件夹命中按目录图标展示',
      JSON.stringify(inboxPathHit),
    );

    // 点击文件夹结果 → openPath(绝对路径)
    const inboxFolderAbs = 'C:\\Users\\u\\Downloads\\Bob-Phone\\设计稿\\2026\\归档';
    await cdp.click('.ua-inbox .ua-received:not([hidden] *):not(.ua-inbox-children *) .row-open', 0);
    await sleep(120);
    const folderOpenCalls = await cdp.eval(`(window.__MOCK_CALLS__ || []).filter((c) => c.cmd === 'open_path' && c.args?.path === ${JSON.stringify(inboxFolderAbs)}).length`);
    assert(folderOpenCalls >= 1, '桌面 488 收件：点击文件夹结果调用 openPath(绝对路径)', String(folderOpenCalls));

    // 点击文件结果 → openPath(绝对路径)
    await cdp.typeInto('#inboxSearchRow .ua-dev-search-input', '年度预算');
    await cdp.waitFor(
      `document.querySelectorAll('.ua-inbox .ua-received:not([hidden] *):not(.ua-inbox-children *)').length === 1`,
      '桌面递归搜索：收件文件结果待点击',
    );
    await cdp.click('.ua-inbox .ua-received:not([hidden] *):not(.ua-inbox-children *) .row-open', 0);
    await sleep(120);
    const inboxFileAbs = 'C:\\Users\\u\\Downloads\\Bob-Phone\\设计稿\\2026\\年度预算.xlsx';
    const fileOpenCalls = await cdp.eval(`(window.__MOCK_CALLS__ || []).filter((c) => c.cmd === 'open_path' && c.args?.path === ${JSON.stringify(inboxFileAbs)}).length`);
    assert(fileOpenCalls >= 1, '桌面 488 收件：点击文件结果调用 openPath(绝对路径)', String(fileOpenCalls));

    // 清除搜索 → 原树恢复且展开状态保留
    await cdp.click('#inboxSearchRow .ua-dev-search-clear');
    await cdp.waitFor(
      `document.querySelectorAll('.ua-inbox .ua-received:not([hidden] *):not(.ua-inbox-children *)').length === 4 && !document.querySelector('#inboxSearchRow .ua-dev-search-input')?.value`,
      '桌面递归搜索：收件清除恢复原树',
    );
    const inboxRestored = await cdp.eval(`(() => ({
      count: document.querySelector('.ua-inbox .ua-section-head .ua-head-actions .num')?.textContent?.trim() ?? '',
      expanded: !!document.querySelector('.ua-inbox .ua-received .ua-rowchev.open'),
      child: [...document.querySelectorAll('.ua-inbox .ua-inbox-children')].some((el) => el.textContent?.includes('草图.png')),
      hiddenList: !!document.querySelector('.ua-inbox .ua-list[hidden]'),
      status: !!document.querySelector('.ua-inbox .ua-file-search-status'),
    }))()`);
    assert(
      inboxRestored.count === '4 个' && inboxRestored.expanded && inboxRestored.child &&
        !inboxRestored.hiddenList && !inboxRestored.status,
      '桌面 488 收件：清除后恢复原树并保留展开状态',
      JSON.stringify(inboxRestored),
    );

    // 取消：快速改 query 与立即清除，旧结果不覆盖新状态
    await setSearchInput(cdp, '#inboxSearchRow .ua-dev-search-input', '年度预算');
    await setSearchInput(cdp, '#inboxSearchRow .ua-dev-search-input', '归档');
    await sleep(450);
    const cancelledChange = await cdp.eval(`(() => ({
      rows: [...document.querySelectorAll('.ua-inbox .ua-received:not([hidden] *):not(.ua-inbox-children *)')].map((el) => el.textContent?.trim() ?? ''),
      count: document.querySelector('.ua-inbox .ua-section-head .ua-head-actions .num')?.textContent?.trim() ?? '',
    }))()`);
    assert(
      cancelledChange.rows.length === 2 && cancelledChange.rows[0].includes('归档') &&
        cancelledChange.rows.every((t) => !t.includes('年度预算.xlsx')) &&
        cancelledChange.count === '匹配 2 / 4 个',
      '桌面 488 收件：快速改 query 后旧结果不覆盖',
      JSON.stringify(cancelledChange),
    );
    await setSearchInput(cdp, '#inboxSearchRow .ua-dev-search-input', '年度预算');
    await cdp.click('#inboxSearchRow .ua-dev-search-clear');
    await sleep(450);
    const cancelledClear = await cdp.eval(`(() => ({
      visibleRows: [...document.querySelectorAll('.ua-inbox .ua-received:not([hidden] *):not(.ua-inbox-children *)')].map((el) => el.textContent?.trim() ?? ''),
      hitRows: document.querySelectorAll('.ua-inbox .ua-received.ua-search-hit').length,
      count: document.querySelector('.ua-inbox .ua-section-head .ua-head-actions .num')?.textContent?.trim() ?? '',
      hiddenList: !!document.querySelector('.ua-inbox .ua-list[hidden]'),
    }))()`);
    assert(
      cancelledClear.visibleRows.length === 4 && cancelledClear.hitRows === 0 &&
        cancelledClear.visibleRows.every((t) => !t.includes('年度预算.xlsx')) &&
        cancelledClear.count === '4 个' && !cancelledClear.hiddenList,
      '桌面 488 收件：立即清除后旧遍历结果不出现',
      JSON.stringify(cancelledClear),
    );

    // 本机共享：嵌套 + 文件夹/文件点击 + 展开状态保留
    await cdp.click('.ua-seg', 1);
    await cdp.waitFor(`document.querySelectorAll('.ua-local .ua-share-item:not([hidden] *)').length === 4`, '桌面递归搜索：本机 4 项');
    await cdp.click('.ua-local .ua-share-item .ua-rowchev');
    await cdp.waitFor(
      `document.querySelectorAll('.ua-local .tree .n-name').length > 0 && [...document.querySelectorAll('.ua-local .tree .n-name')].some((el) => el.textContent?.includes('规格说明.md'))`,
      '桌面递归搜索：展开本机共享项',
    );
    await cdp.click('.ua-local .ua-dev-search-btn');
    await cdp.waitFor(`document.activeElement === document.querySelector('#localShareSearchRow .ua-dev-search-input')`, '桌面递归搜索：本机搜索展开');
    await cdp.typeInto('#localShareSearchRow .ua-dev-search-input', 'yusuan');
    await cdp.waitFor(
      `[...document.querySelectorAll('.ua-local .ua-share-item:not([hidden] *)')].some((el) => el.textContent?.includes('预算.xlsx') && el.textContent?.includes('项目文档/docs/2026/预算.xlsx'))`,
      '桌面递归搜索：本机嵌套文件命中（全拼）',
    );
    const localNested = await cdp.eval(`(() => ({
      rows: document.querySelectorAll('.ua-local .ua-share-item:not([hidden] *)').length,
      text: document.querySelector('.ua-local .ua-share-item:not([hidden] *)')?.textContent?.trim() ?? '',
      count: document.querySelector('.ua-local .ua-section-head .ua-head-actions .num')?.textContent?.trim() ?? '',
      hiddenList: !!document.querySelector('.ua-local .ua-share-list[hidden]'),
    }))()`);
    assert(
      localNested.rows === 1 && localNested.text.includes('预算.xlsx') &&
        localNested.text.includes('项目文档/docs/2026/预算.xlsx') &&
        localNested.count === '匹配 1 / 4 项' && localNested.hiddenList,
      '桌面 488 本机：嵌套文件名（全拼）+ 共享项名/相对路径 + 计数',
      JSON.stringify(localNested),
    );
    await assertFirstResultClear(cdp, '#localShareSearchRow', '.ua-local .ua-share-item:not([hidden] *)', '桌面 488 本机：递归首条结果不被搜索条遮挡');
    await cdp.typeInto('#localShareSearchRow .ua-dev-search-input', '2026');
    await cdp.waitFor(
      `[...document.querySelectorAll('.ua-local .ua-share-item:not([hidden] *)')].some((el) => el.textContent?.includes('2026'))`,
      '桌面递归搜索：本机文件夹名命中',
    );
    const localFolderRow = await cdp.eval(`(() => {
      const rows = [...document.querySelectorAll('.ua-local .ua-share-item:not([hidden] *)')];
      const folder = rows.find((el) => el.textContent?.includes('docs/2026') && el.textContent?.includes('文件夹'));
      return { rows: rows.length, found: !!folder, text: folder?.textContent?.trim() ?? '' };
    })()`);
    assert(localFolderRow.found, '桌面 488 本机：文件夹名命中展示文件夹行', JSON.stringify(localFolderRow));
    // 点击文件夹结果（2026）→ openPath(abs)
    const localFolderAbs = 'C:\\Work\\项目文档/docs/2026';
    await cdp.eval(`(() => {
      const rows = [...document.querySelectorAll('.ua-local .ua-share-item:not([hidden] *)')];
      const folder = rows.find((el) => el.textContent?.includes('docs/2026') && el.textContent?.includes('文件夹'));
      folder?.querySelector('.row-open')?.click();
      return true;
    })()`);
    await sleep(120);
    const localFolderOpen = await cdp.eval(`(window.__MOCK_CALLS__ || []).filter((c) => c.cmd === 'open_path' && c.args?.path === ${JSON.stringify(localFolderAbs)}).length`);
    assert(localFolderOpen >= 1, '桌面 488 本机：点击文件夹结果调用 openPath(绝对路径)', String(localFolderOpen));
    // 点击文件结果 → openPath(abs)
    await cdp.typeInto('#localShareSearchRow .ua-dev-search-input', '预算');
    await cdp.waitFor(
      `document.querySelectorAll('.ua-local .ua-share-item:not([hidden] *)').length === 1`,
      '桌面递归搜索：本机文件结果待点击',
    );
    await cdp.click('.ua-local .ua-share-item:not([hidden] *) .row-open');
    await sleep(120);
    const localFileOpen = await cdp.eval(`(window.__MOCK_CALLS__ || []).filter((c) => c.cmd === 'open_path' && c.args?.path === ${JSON.stringify('C:\\Work\\项目文档/docs/2026/预算.xlsx')}).length`);
    assert(localFileOpen >= 1, '桌面 488 本机：点击文件结果调用 openPath(绝对路径)', String(localFileOpen));
    // 清除恢复原树与展开状态
    await cdp.click('#localShareSearchRow .ua-dev-search-clear');
    await cdp.waitFor(`document.querySelectorAll('.ua-local .ua-share-item:not([hidden] *)').length === 4`, '桌面递归搜索：本机清除恢复 4 项');
    const localRestored = await cdp.eval(`(() => ({
      expanded: !!document.querySelector('.ua-local .ua-share-item .ua-rowchev.open'),
      text: [...document.querySelectorAll('.ua-local .tree .n-name')].map((el) => el.textContent?.trim() ?? '').join('|'),
      count: document.querySelector('.ua-local .ua-section-head .ua-head-actions .num')?.textContent?.trim() ?? '',
    }))()`);
    assert(
      localRestored.expanded && localRestored.text.includes('规格说明.md') && localRestored.count === '4 项',
      '桌面 488 本机：清除后恢复原树并保留展开状态',
      JSON.stringify(localRestored),
    );

    // 浏览共享：嵌套 + 文件夹/文件点击 + 展开状态保留
    await cdp.click('.ua-seg', 2);
    await cdp.waitFor(`document.querySelectorAll('.ua-browse .share-item:not([hidden] *)').length === 4`, '桌面递归搜索：浏览 4 项');
    await cdp.click('.ua-browse .share-item .ua-rowchev');
    await cdp.waitFor(
      `[...document.querySelectorAll('.ua-browse .tree .n-name')].some((el) => el.textContent?.includes('readme.txt'))`,
      '桌面递归搜索：展开浏览共享项',
    );
    await cdp.click('.ua-browse .ua-dev-search-btn');
    await cdp.waitFor(`document.activeElement === document.querySelector('#browseShareSearchRow .ua-dev-search-input')`, '桌面递归搜索：浏览搜索展开');
    await cdp.typeInto('#browseShareSearchRow .ua-dev-search-input', 'demo');
    await cdp.waitFor(
      `[...document.querySelectorAll('.ua-browse .share-item:not([hidden] *)')].some((el) => el.textContent?.includes('demo.mp4') && el.textContent?.includes('公开资料/media/clips/demo.mp4'))`,
      '桌面递归搜索：浏览嵌套文件命中',
    );
    const browseNested = await cdp.eval(`(() => ({
      rows: document.querySelectorAll('.ua-browse .share-item:not([hidden] *)').length,
      text: document.querySelector('.ua-browse .share-item:not([hidden] *)')?.textContent?.trim() ?? '',
      count: document.querySelector('.ua-browse .ua-section-head .ua-head-actions .num')?.textContent?.trim() ?? '',
      hiddenList: !!document.querySelector('.ua-browse .share-list[hidden]'),
    }))()`);
    assert(
      browseNested.rows === 1 && browseNested.text.includes('demo.mp4') &&
        browseNested.text.includes('公开资料/media/clips/demo.mp4') &&
        browseNested.count === '匹配 1 / 4 项' && browseNested.hiddenList,
      '桌面 488 浏览：嵌套文件名 + 设备共享项名/相对路径 + 计数',
      JSON.stringify(browseNested),
    );
    await assertFirstResultClear(cdp, '#browseShareSearchRow', '.ua-browse .share-item:not([hidden] *)', '桌面 488 浏览：递归首条结果不被搜索条遮挡');
    // 点击远端文件 → od:open-peer → openPeerFile(peerId/shareId/path/name)
    await cdp.click('.ua-browse .share-item:not([hidden] *) .row-open');
    await sleep(150);
    const peerFileOpen = await cdp.eval(`(() => {
      const call = (window.__MOCK_CALLS__ || []).find((c) => c.cmd === 'open_peer_file' && c.args?.pathInShare === 'media/clips/demo.mp4');
      return call ? call.args : null;
    })()`);
    assert(
      peerFileOpen && peerFileOpen.peerId === 'dev-a' && peerFileOpen.shareId === 'ps-docs' &&
        peerFileOpen.name === 'demo.mp4' && peerFileOpen.isDir === false,
      '桌面 488 浏览：点击远端文件走 openPeerFile',
      JSON.stringify(peerFileOpen),
    );
    // 文件夹命中（media/clips → clips 目录 + demo.mp4）
    await cdp.typeInto('#browseShareSearchRow .ua-dev-search-input', 'media/clips');
    await cdp.waitFor(
      `document.querySelectorAll('.ua-browse .share-item:not([hidden] *)').length === 2`,
      '桌面递归搜索：浏览路径片段命中文件夹与文件',
    );
    const browseFolder = await cdp.eval(`(() => {
      const rows = [...document.querySelectorAll('.ua-browse .share-item:not([hidden] *)')];
      return { first: rows[0]?.textContent?.trim() ?? '', folder: rows[0]?.classList.contains('folder') ?? false };
    })()`);
    assert(
      browseFolder.folder && browseFolder.first.includes('clips') &&
        browseFolder.first.includes('公开资料/media/clips'),
      '桌面 488 浏览：路径片段命中文件夹按目录图标展示',
      JSON.stringify(browseFolder),
    );
    await cdp.click('.ua-browse .share-item:not([hidden] *) .row-open');
    await sleep(150);
    const peerFolderOpen = await cdp.eval(`(() => {
      const call = (window.__MOCK_CALLS__ || []).find((c) => c.cmd === 'open_peer_file' && c.args?.pathInShare === 'media/clips');
      return call ? call.args : null;
    })()`);
    assert(
      peerFolderOpen && peerFolderOpen.peerId === 'dev-a' && peerFolderOpen.shareId === 'ps-docs' &&
        peerFolderOpen.isDir === true,
      '桌面 488 浏览：点击远端文件夹走 openPeerFile(isDir=true)',
      JSON.stringify(peerFolderOpen),
    );
    // 清除恢复原树与展开状态
    await cdp.click('#browseShareSearchRow .ua-dev-search-clear');
    await cdp.waitFor(`document.querySelectorAll('.ua-browse .share-item:not([hidden] *)').length === 4`, '桌面递归搜索：浏览清除恢复 4 项');
    const browseRestored = await cdp.eval(`(() => ({
      expanded: !!document.querySelector('.ua-browse .share-item.open'),
      text: [...document.querySelectorAll('.ua-browse .tree .n-name')].map((el) => el.textContent?.trim() ?? '').join('|'),
      count: document.querySelector('.ua-browse .ua-section-head .ua-head-actions .num')?.textContent?.trim() ?? '',
    }))()`);
    assert(
      browseRestored.expanded && browseRestored.text.includes('readme.txt') && browseRestored.count === '4 项',
      '桌面 488 浏览：清除后恢复原树并保留展开状态',
      JSON.stringify(browseRestored),
    );
    // 取消：浏览快速改 query 旧结果不覆盖
    await setSearchInput(cdp, '#browseShareSearchRow .ua-dev-search-input', 'demo');
    await setSearchInput(cdp, '#browseShareSearchRow .ua-dev-search-input', '子目录');
    await sleep(450);
    const browseCancel = await cdp.eval(`(() => ({
      rows: [...document.querySelectorAll('.ua-browse .share-item:not([hidden] *)')].map((el) => el.textContent?.trim() ?? ''),
      count: document.querySelector('.ua-browse .ua-section-head .ua-head-actions .num')?.textContent?.trim() ?? '',
    }))()`);
    assert(
      browseCancel.rows.length === 2 && browseCancel.rows.every((t) => !t.includes('demo.mp4')) &&
        browseCancel.rows[0].includes('子目录') && browseCancel.count === '匹配 2 / 4 项',
      '桌面 488 浏览：快速改 query 后旧结果不覆盖',
      JSON.stringify(browseCancel),
    );

    const overflow = await cdp.eval(`(() => {
      const main = document.querySelector('.ua-main');
      return {
        page: document.documentElement.scrollWidth - window.innerWidth,
        main: main ? main.scrollWidth - main.clientWidth : 0,
      };
    })()`);
    assert(overflow.page <= 1 && overflow.main <= 1, '桌面 488 递归搜索：无横向溢出', JSON.stringify(overflow));
    assert(cdp.errors.length === 0, '桌面递归搜索流程无未捕获异常', cdp.errors.join('; '));
    assert(cdp.consoleErrors.length === 0, '桌面递归搜索流程无 console.error', cdp.consoleErrors.join('; '));
  } catch (err) {
    await logScenarioDiagnostics(cdp);
    throw err;
  } finally {
    await cdp.close();
  }
}

async function scenarioRecursiveFileSearchMobile(browser, url, width, height) {
  console.log(`\n--- 移动文件页递归搜索（${width}px）---`);
  const { cdp } = await openPage(browser, url, 'mobile', width, height, {
    devices: FILE_SEARCH_DEVICES,
  });
  try {
    await cdp.waitFor(`document.querySelectorAll('.convo').length >= 2`, `移动 ${width} 递归搜索：启动完成`);
    await cdp.click('.tab-item', 1);
    await cdp.waitFor(`!!document.querySelector('.seg')`, `移动 ${width} 递归搜索：文件页`);
    await cdp.waitFor(`document.querySelectorAll('.appmain .inbox-node:not(.nested):not([hidden] *)').length === 4`, `移动 ${width} 递归搜索：收件 4 条`);

    // 展开「设计稿」目录
    await cdp.click('.appmain .inbox-node:not(.nested) .inbox-row', 1);
    await cdp.waitFor(
      `[...document.querySelectorAll('.appmain .inbox-children')].some((el) => el.textContent?.includes('草图.png'))`,
      `移动 ${width} 递归搜索：展开收件目录`,
    );
    await cdp.click('.sec-title .dev-search-btn');
    await cdp.waitFor(`document.activeElement === document.querySelector('#mobileInboxSearchRow .dev-search-input')`, `移动 ${width} 递归搜索：收件搜索展开`);

    await setSearchInput(cdp, '#mobileInboxSearchRow .dev-search-input', '年度预算');
    const inboxLoading = await cdp.eval(`(() => ({
      status: document.querySelector('.file-search-status')?.textContent?.trim() ?? '',
      count: document.querySelector('.appmain .sec-tools .num')?.textContent?.trim() ?? '',
      hidden: !!document.querySelector('.appmain .card.list[hidden]'),
    }))()`);
    assert(
      inboxLoading.status === '正在搜索…' && inboxLoading.count === '匹配 0 / 4 个' && inboxLoading.hidden,
      `移动 ${width} 收件：遍历中显示「正在搜索…」并隐藏原列表`,
      JSON.stringify(inboxLoading),
    );
    await cdp.waitFor(
      `[...document.querySelectorAll('.appmain .inbox-node:not(.nested):not([hidden] *)')].some((el) => el.textContent?.includes('年度预算.xlsx') && el.textContent?.includes('Bob-Phone/设计稿/2026/年度预算.xlsx'))`,
      `移动 ${width} 递归搜索：收件嵌套文件命中`,
    );
    const inboxNested = await cdp.eval(`(() => {
      const rows = [...document.querySelectorAll('.appmain .inbox-node:not(.nested):not([hidden] *)')];
      return {
        rows: rows.length,
        text: rows[0]?.textContent?.trim() ?? '',
        count: document.querySelector('.appmain .sec-tools .num')?.textContent?.trim() ?? '',
        status: document.querySelector('.file-search-status')?.textContent?.trim() ?? '',
      };
    })()`);
    assert(
      inboxNested.rows === 1 && inboxNested.text.includes('年度预算.xlsx') &&
        inboxNested.text.includes('Bob-Phone/设计稿/2026/年度预算.xlsx') &&
        inboxNested.count === '匹配 1 / 4 个' && inboxNested.status === '',
      `移动 ${width} 收件：嵌套文件名 + 相对路径 + 匹配计数`,
      JSON.stringify(inboxNested),
    );
    await assertFirstResultClear(cdp, '#mobileInboxSearchRow', '.appmain .inbox-node:not(.nested):not([hidden] *)', `移动 ${width} 收件：递归首条结果不被搜索条遮挡`);
    await cdp.typeInto('#mobileInboxSearchRow .dev-search-input', 'ndys');
    await cdp.waitFor(
      `[...document.querySelectorAll('.appmain .inbox-node:not(.nested):not([hidden] *)')].some((el) => el.textContent?.includes('年度预算.xlsx'))`,
      `移动 ${width} 递归搜索：收件拼音首字母命中嵌套文件`,
    );
    assert(true, `移动 ${width} 收件：拼音首字母命中嵌套文件`);

    await cdp.typeInto('#mobileInboxSearchRow .dev-search-input', '2026/归档');
    await cdp.waitFor(
      `document.querySelectorAll('.appmain .inbox-node:not(.nested):not([hidden] *)').length === 2`,
      `移动 ${width} 递归搜索：收件路径片段命中`,
    );
    const inboxPathHit = await cdp.eval(`(() => {
      const rows = [...document.querySelectorAll('.appmain .inbox-node:not(.nested):not([hidden] *)')];
      return {
        rows: rows.length,
        first: rows[0]?.textContent?.trim() ?? '',
        second: rows[1]?.textContent?.trim() ?? '',
        folder: !!rows[0]?.querySelector('.ftile.folder'),
      };
    })()`);
    assert(
      inboxPathHit.rows === 2 && inboxPathHit.first.includes('归档') &&
        inboxPathHit.first.includes('Bob-Phone/设计稿/2026/归档') &&
        inboxPathHit.second.includes('报告-归档.pdf') && inboxPathHit.folder,
      `移动 ${width} 收件：路径片段命中文件夹与文件、文件夹按目录图标展示`,
      JSON.stringify(inboxPathHit),
    );
    await cdp.click('.appmain .inbox-node:not(.nested):not([hidden] *) .inbox-row', 0);
    await sleep(120);
    const inboxFolderCalls = await cdp.eval(`(window.__MOCK_CALLS__ || []).filter((c) => c.cmd === 'open_path' && c.args?.path === ${JSON.stringify('C:\\Users\\u\\Downloads\\Bob-Phone\\设计稿\\2026\\归档')}).length`);
    assert(inboxFolderCalls >= 1, `移动 ${width} 收件：点击文件夹结果调用 openPath(绝对路径)`, String(inboxFolderCalls));

    await cdp.typeInto('#mobileInboxSearchRow .dev-search-input', '年度预算');
    await cdp.waitFor(
      `document.querySelectorAll('.appmain .inbox-node:not(.nested):not([hidden] *)').length === 1`,
      `移动 ${width} 递归搜索：收件文件结果待点击`,
    );
    await cdp.click('.appmain .inbox-node:not(.nested):not([hidden] *) .inbox-row', 0);
    await sleep(120);
    const inboxFileCalls = await cdp.eval(`(window.__MOCK_CALLS__ || []).filter((c) => c.cmd === 'open_path' && c.args?.path === ${JSON.stringify('C:\\Users\\u\\Downloads\\Bob-Phone\\设计稿\\2026\\年度预算.xlsx')}).length`);
    assert(inboxFileCalls >= 1, `移动 ${width} 收件：点击文件结果调用 openPath(绝对路径)`, String(inboxFileCalls));

    await cdp.click('#mobileInboxSearchRow .dev-search-clear');
    await cdp.waitFor(
      `document.querySelectorAll('.appmain .inbox-node:not(.nested):not([hidden] *)').length === 4 && !document.querySelector('#mobileInboxSearchRow .dev-search-input')?.value`,
      `移动 ${width} 递归搜索：收件清除恢复原树`,
    );
    const inboxRestored = await cdp.eval(`(() => {
      const roots = [...document.querySelectorAll('.appmain .inbox-node:not(.nested)')];
      return {
        count: document.querySelector('.appmain .sec-tools .num')?.textContent?.trim() ?? '',
        expanded: roots[1]?.querySelector('.inbox-row')?.getAttribute('aria-expanded') ?? '',
        child: [...document.querySelectorAll('.appmain .inbox-children')].some((el) => el.textContent?.includes('草图.png')),
        hidden: !!document.querySelector('.appmain .card.list[hidden]'),
        status: !!document.querySelector('.file-search-status'),
      };
    })()`);
    assert(
      inboxRestored.count === '4 个' && inboxRestored.expanded === 'true' && inboxRestored.child &&
        !inboxRestored.hidden && !inboxRestored.status,
      `移动 ${width} 收件：清除后恢复原树并保留展开状态`,
      JSON.stringify(inboxRestored),
    );

    await setSearchInput(cdp, '#mobileInboxSearchRow .dev-search-input', '年度预算');
    await setSearchInput(cdp, '#mobileInboxSearchRow .dev-search-input', '归档');
    await sleep(450);
    const inboxCancel = await cdp.eval(`(() => ({
      rows: [...document.querySelectorAll('.appmain .inbox-node:not(.nested):not([hidden] *)')].map((el) => el.textContent?.trim() ?? ''),
      count: document.querySelector('.appmain .sec-tools .num')?.textContent?.trim() ?? '',
    }))()`);
    assert(
      inboxCancel.rows.length === 2 && inboxCancel.rows[0].includes('归档') &&
        inboxCancel.rows.every((t) => !t.includes('年度预算.xlsx')) &&
        inboxCancel.count === '匹配 2 / 4 个',
      `移动 ${width} 收件：快速改 query 后旧结果不覆盖`,
      JSON.stringify(inboxCancel),
    );
    await setSearchInput(cdp, '#mobileInboxSearchRow .dev-search-input', '年度预算');
    await cdp.click('#mobileInboxSearchRow .dev-search-clear');
    await sleep(450);
    const inboxCancelClear = await cdp.eval(`(() => ({
      rows: [...document.querySelectorAll('.appmain .inbox-node:not(.nested):not([hidden] *)')].map((el) => el.textContent?.trim() ?? ''),
      count: document.querySelector('.appmain .sec-tools .num')?.textContent?.trim() ?? '',
      hidden: !!document.querySelector('.appmain .card.list[hidden]'),
    }))()`);
    assert(
      inboxCancelClear.rows.length === 4 && inboxCancelClear.rows.every((t) => !t.includes('年度预算.xlsx')) &&
        inboxCancelClear.count === '4 个' && !inboxCancelClear.hidden,
      `移动 ${width} 收件：立即清除后旧遍历结果不出现`,
      JSON.stringify(inboxCancelClear),
    );

    // 本机共享
    await cdp.click('.seg-item', 1);
    await cdp.waitFor(`document.querySelectorAll('.appmain .litem:not([hidden] *)').length === 4`, `移动 ${width} 递归搜索：本机 4 项`);
    await cdp.click('.appmain .litem .lmain', 0);
    await cdp.waitFor(
      `[...document.querySelectorAll('.appmain .ltree')].some((el) => el.textContent?.includes('规格说明.md'))`,
      `移动 ${width} 递归搜索：展开本机共享项`,
    );
    await cdp.click('.sec-title .dev-search-btn');
    await cdp.waitFor(`document.activeElement === document.querySelector('#mobileLocalSearchRow .dev-search-input')`, `移动 ${width} 递归搜索：本机搜索展开`);
    await cdp.typeInto('#mobileLocalSearchRow .dev-search-input', 'yusuan');
    await cdp.waitFor(
      `[...document.querySelectorAll('.appmain .litem:not([hidden] *)')].some((el) => el.textContent?.includes('预算.xlsx') && el.textContent?.includes('项目文档/docs/2026/预算.xlsx'))`,
      `移动 ${width} 递归搜索：本机嵌套文件命中（全拼）`,
    );
    const localNested = await cdp.eval(`(() => ({
      rows: document.querySelectorAll('.appmain .litem:not([hidden] *)').length,
      text: document.querySelector('.appmain .litem:not([hidden] *)')?.textContent?.trim() ?? '',
      count: document.querySelector('.appmain .sec-tools .num')?.textContent?.trim() ?? '',
      hidden: !!document.querySelector('.appmain .card.list[hidden]'),
    }))()`);
    assert(
      localNested.rows === 1 && localNested.text.includes('预算.xlsx') &&
        localNested.text.includes('项目文档/docs/2026/预算.xlsx') &&
        localNested.count === '匹配 1 / 4 项' && localNested.hidden,
      `移动 ${width} 本机：嵌套文件名（全拼）+ 共享项名/相对路径 + 计数`,
      JSON.stringify(localNested),
    );
    await assertFirstResultClear(cdp, '#mobileLocalSearchRow', '.appmain .litem:not([hidden] *)', `移动 ${width} 本机：递归首条结果不被搜索条遮挡`);
    await cdp.typeInto('#mobileLocalSearchRow .dev-search-input', '2026');
    await cdp.waitFor(
      `[...document.querySelectorAll('.appmain .litem:not([hidden] *)')].some((el) => el.textContent?.includes('2026'))`,
      `移动 ${width} 递归搜索：本机文件夹名命中`,
    );
    const localFolder = await cdp.eval(`(() => {
      const rows = [...document.querySelectorAll('.appmain .litem:not([hidden] *)')];
      const row = rows.find((el) => el.textContent?.includes('docs/2026') && el.textContent?.includes('文件夹'));
      return {
        rows: rows.length,
        found: !!row,
        folder: !!row?.querySelector('.ftile.folder'),
        text: row?.textContent?.trim() ?? '',
      };
    })()`);
    assert(
      localFolder.found && localFolder.folder && localFolder.text.includes('项目文档/docs/2026'),
      `移动 ${width} 本机：文件夹名命中按目录图标展示`,
      JSON.stringify(localFolder),
    );
    await cdp.eval(`(() => {
      const rows = [...document.querySelectorAll('.appmain .litem:not([hidden] *)')];
      const row = rows.find((el) => el.textContent?.includes('docs/2026') && el.textContent?.includes('文件夹'));
      row?.querySelector('.lmain')?.click();
      return true;
    })()`);
    await sleep(120);
    const localFolderCalls = await cdp.eval(`(window.__MOCK_CALLS__ || []).filter((c) => c.cmd === 'open_path' && c.args?.path === ${JSON.stringify('C:\\Work\\项目文档/docs/2026')}).length`);
    assert(localFolderCalls >= 1, `移动 ${width} 本机：点击文件夹结果调用 openPath(绝对路径)`, String(localFolderCalls));
    await cdp.typeInto('#mobileLocalSearchRow .dev-search-input', '预算');
    await cdp.waitFor(`document.querySelectorAll('.appmain .litem:not([hidden] *)').length === 1`, `移动 ${width} 递归搜索：本机文件结果待点击`);
    await cdp.click('.appmain .litem:not([hidden] *) .lmain');
    await sleep(120);
    const localFileCalls = await cdp.eval(`(window.__MOCK_CALLS__ || []).filter((c) => c.cmd === 'open_path' && c.args?.path === ${JSON.stringify('C:\\Work\\项目文档/docs/2026/预算.xlsx')}).length`);
    assert(localFileCalls >= 1, `移动 ${width} 本机：点击文件结果调用 openPath(绝对路径)`, String(localFileCalls));
    await cdp.click('#mobileLocalSearchRow .dev-search-clear');
    await cdp.waitFor(`document.querySelectorAll('.appmain .litem:not([hidden] *)').length === 4`, `移动 ${width} 递归搜索：本机清除恢复 4 项`);
    const localRestored = await cdp.eval(`(() => ({
      expanded: document.querySelector('.appmain .litem[data-id="share-docs"] .lmain')?.getAttribute('aria-expanded') ?? '',
      text: [...document.querySelectorAll('.appmain .ltree')].map((el) => el.textContent ?? '').join('|'),
      count: document.querySelector('.appmain .sec-tools .num')?.textContent?.trim() ?? '',
    }))()`);
    assert(
      localRestored.expanded === 'true' && localRestored.text.includes('规格说明.md') && localRestored.count === '4 项',
      `移动 ${width} 本机：清除后恢复原树并保留展开状态`,
      JSON.stringify(localRestored),
    );
    await cdp.click('#mobileLocalSearchRow .dev-search-clear');
    await cdp.waitFor(
      `!document.querySelector('#mobileLocalSearchRow') && document.activeElement === document.querySelector('.sec-title .dev-search-btn')`,
      `移动 ${width} 递归搜索：关闭本机搜索`,
    );

    // 浏览共享
    await cdp.click('.seg-item', 2);
    await cdp.waitFor(`document.querySelectorAll('.appmain .card.list > .noderow:not([hidden] *)').length === 4`, `移动 ${width} 递归搜索：浏览 4 项`);
    await cdp.click('.appmain .card.list > .noderow .node.root', 0);
    await cdp.waitFor(
      `[...document.querySelectorAll('.appmain .card.list .fname2')].some((el) => el.textContent?.includes('readme.txt'))`,
      `移动 ${width} 递归搜索：展开浏览共享项`,
    );
    await cdp.click('.sec-title .dev-search-btn');
    await cdp.waitFor(`document.activeElement === document.querySelector('#mobileBrowseSearchRow .dev-search-input')`, `移动 ${width} 递归搜索：浏览搜索展开`);
    await cdp.typeInto('#mobileBrowseSearchRow .dev-search-input', 'demo');
    await cdp.waitFor(
      `[...document.querySelectorAll('.appmain .card.list > .noderow:not([hidden] *)')].some((el) => el.textContent?.includes('demo.mp4') && el.textContent?.includes('公开资料/media/clips/demo.mp4'))`,
      `移动 ${width} 递归搜索：浏览嵌套文件命中`,
    );
    const browseNested = await cdp.eval(`(() => ({
      rows: document.querySelectorAll('.appmain .card.list > .noderow:not([hidden] *)').length,
      text: document.querySelector('.appmain .card.list > .noderow:not([hidden] *)')?.textContent?.trim() ?? '',
      count: document.querySelector('.appmain .sec-tools .num')?.textContent?.trim() ?? '',
      hidden: !!document.querySelector('.appmain .card.list[hidden]'),
    }))()`);
    assert(
      browseNested.rows === 1 && browseNested.text.includes('demo.mp4') &&
        browseNested.text.includes('公开资料/media/clips/demo.mp4') &&
        browseNested.count === '匹配 1 / 4 项' && browseNested.hidden,
      `移动 ${width} 浏览：嵌套文件名 + 设备共享项名/相对路径 + 计数`,
      JSON.stringify(browseNested),
    );
    await assertFirstResultClear(cdp, '#mobileBrowseSearchRow', '.appmain .card.list > .noderow:not([hidden] *)', `移动 ${width} 浏览：递归首条结果不被搜索条遮挡`);
    await cdp.click('.appmain .card.list > .noderow:not([hidden] *) .node.root');
    await sleep(200);
    const browseDownload = await cdp.eval(`(() => {
      const call = (window.__MOCK_CALLS__ || []).find((c) => c.cmd === 'download_from_peer' && c.args?.pathInShare === 'media/clips/demo.mp4');
      return call ? call.args : null;
    })()`);
    assert(
      browseDownload && browseDownload.peerId === 'dev-a' && browseDownload.shareId === 'ps-docs' &&
        browseDownload.fileName === 'demo.mp4',
      `移动 ${width} 浏览：点击远端文件走 activateBrowseEntry/downloadFromPeer`,
      JSON.stringify(browseDownload),
    );
    await cdp.typeInto('#mobileBrowseSearchRow .dev-search-input', 'media/clips');
    await cdp.waitFor(
      `document.querySelectorAll('.appmain .card.list > .noderow:not([hidden] *)').length === 2`,
      `移动 ${width} 递归搜索：浏览路径片段命中文件夹与文件`,
    );
    const browseFolder = await cdp.eval(`(() => {
      const rows = [...document.querySelectorAll('.appmain .card.list > .noderow:not([hidden] *)')];
      return {
        first: rows[0]?.textContent?.trim() ?? '',
        folder: !!rows[0]?.querySelector('.ntile.folder'),
        disabled: !!rows[0]?.querySelector('.node.is-static') && !rows[0]?.querySelector('button.node'),
      };
    })()`);
    assert(
      browseFolder.first.includes('clips') && browseFolder.first.includes('公开资料/media/clips') &&
        browseFolder.folder && browseFolder.disabled,
      `移动 ${width} 浏览：文件夹按目录图标展示、仅展示不可点`,
      JSON.stringify(browseFolder),
    );
    await setSearchInput(cdp, '#mobileBrowseSearchRow .dev-search-input', 'demo');
    await setSearchInput(cdp, '#mobileBrowseSearchRow .dev-search-input', '子目录');
    await sleep(450);
    const browseCancel = await cdp.eval(`(() => ({
      rows: [...document.querySelectorAll('.appmain .card.list > .noderow:not([hidden] *)')].map((el) => el.textContent?.trim() ?? ''),
      count: document.querySelector('.appmain .sec-tools .num')?.textContent?.trim() ?? '',
    }))()`);
    assert(
      browseCancel.rows.length === 2 && browseCancel.rows.every((t) => !t.includes('demo.mp4')) &&
        browseCancel.rows[0].includes('子目录') && browseCancel.count === '匹配 2 / 4 项',
      `移动 ${width} 浏览：快速改 query 后旧结果不覆盖`,
      JSON.stringify(browseCancel),
    );
    await cdp.click('#mobileBrowseSearchRow .dev-search-clear');
    await cdp.waitFor(`document.querySelectorAll('.appmain .card.list > .noderow:not([hidden] *)').length === 4`, `移动 ${width} 递归搜索：浏览清除恢复 4 项`);
    const browseRestored = await cdp.eval(`(() => ({
      expanded: document.querySelector('.appmain .card.list > .noderow .node.root')?.getAttribute('aria-expanded') ?? '',
      text: [...document.querySelectorAll('.appmain .card.list .fname2')].map((el) => el.textContent?.trim() ?? '').join('|'),
      count: document.querySelector('.appmain .sec-tools .num')?.textContent?.trim() ?? '',
    }))()`);
    assert(
      browseRestored.expanded === 'true' && browseRestored.text.includes('readme.txt') && browseRestored.count === '4 项',
      `移动 ${width} 浏览：清除后恢复原树并保留展开状态`,
      JSON.stringify(browseRestored),
    );

    const overflow = await cdp.eval(`(() => {
      const main = document.querySelector('.appmain');
      return {
        page: document.documentElement.scrollWidth - window.innerWidth,
        main: main ? main.scrollWidth - main.clientWidth : 0,
      };
    })()`);
    assert(overflow.page <= 1 && overflow.main <= 1, `移动 ${width} 递归搜索：无横向溢出`, JSON.stringify(overflow));
    assert(cdp.errors.length === 0, `移动 ${width} 递归搜索流程无未捕获异常`, cdp.errors.join('; '));
    assert(cdp.consoleErrors.length === 0, `移动 ${width} 递归搜索流程无 console.error`, cdp.consoleErrors.join('; '));
  } catch (err) {
    await logScenarioDiagnostics(cdp);
    throw err;
  } finally {
    await cdp.close();
  }
}

async function scenarioSearchLimits(browser, url, platform, width, height) {
  console.log(`\n--- 文件页搜索上限/分页（${platform} ${width}px）---`);
  const mobile = platform === 'mobile';
  const rootSel = mobile ? '.appmain' : '.ua-browse';
  const rowSel = mobile ? '.appmain .card.list > .noderow:not([hidden] *)' : '.ua-browse .share-item:not([hidden] *)';
  const countSel = mobile ? '.appmain .sec-tools .num' : '.ua-browse .ua-section-head .ua-head-actions .num';
  const statusSel = mobile ? '.file-search-status' : '.ua-file-search-status';
  const inputSel = mobile ? '#mobileBrowseSearchRow .dev-search-input' : '#browseShareSearchRow .ua-dev-search-input';
  const { cdp } = await openPage(browser, url, platform, width, height, {
    devices: FILE_SEARCH_DEVICES,
    ...makeLimitFixture(),
  });
  try {
    if (!mobile) {
      await cdp.click('.orb');
      await cdp.waitFor(`document.querySelector('.orb-stage')?.classList.contains('open')`, '上限场景：面板展开');
      await cdp.waitFor(`document.querySelectorAll('.ua-convo').length >= 2`, '上限场景：启动完成');
      await openDesktopFilesTab(cdp, 2);
      await cdp.waitFor(`document.querySelectorAll('.ua-browse .share-item:not([hidden] *)').length === 4`, '上限场景：浏览 4 项');
      await cdp.click('.ua-browse .ua-dev-search-btn');
      await cdp.waitFor(`document.activeElement === document.querySelector('#browseShareSearchRow .ua-dev-search-input')`, '上限场景：搜索展开');
    } else {
      await cdp.waitFor(`document.querySelectorAll('.convo').length >= 2`, '上限场景：启动完成');
      await cdp.click('.tab-item', 1);
      await cdp.waitFor(`!!document.querySelector('.seg')`, '上限场景：文件页');
      await cdp.click('.seg-item', 2);
      await cdp.waitFor(`document.querySelectorAll('.appmain .card.list > .noderow:not([hidden] *)').length === 4`, '上限场景：浏览 4 项');
      await cdp.click('.sec-title .dev-search-btn');
      await cdp.waitFor(`document.activeElement === document.querySelector('#mobileBrowseSearchRow .dev-search-input')`, '上限场景：搜索展开');
    }
    await cdp.typeInto(inputSel, '命中样本');
    await cdp.waitFor(
      `document.querySelector(${JSON.stringify(statusSel)})?.textContent?.trim() === '结果较多，仅显示前 200 项' && document.querySelectorAll(${JSON.stringify(rowSel)}).length === 100`,
      '上限场景：200 条匹配上限 + 分页首屏 100 行',
    );
    const limited = await cdp.eval(`(() => ({
      count: document.querySelector(${JSON.stringify(countSel)})?.textContent?.trim() ?? '',
      status: document.querySelector(${JSON.stringify(statusSel)})?.textContent?.trim() ?? '',
      rows: document.querySelectorAll(${JSON.stringify(rowSel)}).length,
      more: document.querySelector(${JSON.stringify(rootSel)} + ' .list-more button')?.textContent?.trim() ?? '',
      pageOverflow: document.documentElement.scrollWidth - window.innerWidth,
      mainOverflow: (() => { const m = document.querySelector(${JSON.stringify(mobile ? '.appmain' : '.ua-main')}); return m ? m.scrollWidth - m.clientWidth : 0; })(),
    }))()`);
    assert(
      limited.count === '匹配 200+ / 4 项' && limited.status === '结果较多，仅显示前 200 项' &&
        limited.rows === 100 && limited.more.includes('显示更多（还有 100 项）') &&
        limited.pageOverflow <= 1 && limited.mainOverflow <= 1,
      `${platform} ${width}：匹配上限提示 200+ / 分页 100 / 显示更多 / 无溢出`,
      JSON.stringify(limited),
    );
    await cdp.click(`${rootSel} .list-more button`);
    await cdp.waitFor(
      `document.querySelectorAll(${JSON.stringify(rowSel)}).length === 200 && !document.querySelector(${JSON.stringify(rootSel)} + ' .list-more button')`,
      '上限场景：显示更多后 200 行且不再有更多',
    );
    const afterMore = await cdp.eval(`(() => ({
      rows: document.querySelectorAll(${JSON.stringify(rowSel)}).length,
      pageOverflow: document.documentElement.scrollWidth - window.innerWidth,
      mainOverflow: (() => { const m = document.querySelector(${JSON.stringify(mobile ? '.appmain' : '.ua-main')}); return m ? m.scrollWidth - m.clientWidth : 0; })(),
    }))()`);
    assert(
      afterMore.rows === 200 && afterMore.pageOverflow <= 1 && afterMore.mainOverflow <= 1,
      `${platform} ${width}：显示更多后 200 行渲染且无横向溢出`,
      JSON.stringify(afterMore),
    );
    await cdp.typeInto(inputSel, '公开资料');
    await cdp.waitFor(
      `document.querySelector(${JSON.stringify(statusSel)})?.textContent?.trim() === '只搜索了部分目录' && document.querySelectorAll(${JSON.stringify(rowSel)}).length === 1`,
      '上限场景：1000 条目上限触发部分目录提示',
    );
    const partialEntries = await cdp.eval(`(() => ({
      count: document.querySelector(${JSON.stringify(countSel)})?.textContent?.trim() ?? '',
      status: document.querySelector(${JSON.stringify(statusSel)})?.textContent?.trim() ?? '',
      row: document.querySelector(${JSON.stringify(rowSel)})?.textContent?.trim() ?? '',
      pageOverflow: document.documentElement.scrollWidth - window.innerWidth,
    }))()`);
    assert(
      partialEntries.count === '匹配 1 / 4 项' && partialEntries.status === '只搜索了部分目录' &&
        partialEntries.row.includes('公开资料') && partialEntries.pageOverflow <= 1,
      `${platform} ${width}：访问条目上限提示「只搜索了部分目录」且无溢出`,
      JSON.stringify(partialEntries),
    );
    assert(cdp.errors.length === 0, `上限场景 ${platform} ${width}：无未捕获异常`, cdp.errors.join('; '));
    assert(cdp.consoleErrors.length === 0, `上限场景 ${platform} ${width}：无 console.error`, cdp.consoleErrors.join('; '));
  } catch (err) {
    await logScenarioDiagnostics(cdp);
    throw err;
  } finally {
    await cdp.close();
  }
}

async function scenarioFileSearchDesktop(browser, url) {
  console.log('\n--- 桌面文件页搜索（488px）---');

  // 收件 / 本机 / 浏览 ≥4 条：完整搜索交互 + 各页签专属行为
  {
    const { cdp } = await openPage(browser, url, 'desktop', 488, 660, {
      devices: FILE_SEARCH_DEVICES,
    });
    try {
      await cdp.click('.orb');
      await cdp.waitFor(`document.querySelector('.orb-stage')?.classList.contains('open')`, '桌面文件页：面板展开');
      await cdp.waitFor(`document.querySelectorAll('.ua-convo').length >= 2`, '桌面文件页：启动完成');

      // 收件
      await openDesktopFilesTab(cdp, 0);
      await cdp.waitFor(`document.querySelectorAll('.ua-inbox .ua-received').length === 4`, '桌面收件：列出 4 条已接收');
      const inboxDefault = await exerciseSectionSearch(cdp, {
        prefix: '桌面 488 收件',
        platform: 'desktop',
        rootSel: '.ua-inbox',
        toggleSel: '.ua-inbox .ua-dev-search-btn',
        rowId: 'inboxSearchRow',
        titleSel: '.ua-inbox .ua-title-group .ua-title-text',
        countSel: '.ua-inbox .ua-section-head .ua-head-actions .num',
        placeholder: '搜索名称 / 路径',
        ariaIncludes: '搜索已接收文件',
        title: '已接收文件',
        totalRows: 4,
        totalCountText: '4 个',
        matchUnit: '个',
        rowListSel: '.ua-inbox .ua-received:not([hidden] *):not(.ua-inbox-children *)',
        emptySel: '.ua-inbox .empty-state',
        filter: { query: '季度', rows: 1, includes: '季度报告.pdf' },
        pinyin: { query: 'sheji', rows: 1, includes: '设计稿' },
        path: { query: 'Alice-PC', rows: 1, includes: '季度报告.pdf' },
        emptyQuery: '不存在的收件',
        emptyTitle: '没有匹配「不存在的收件」的已接收文件',
        emptySubIncludes: '4 个都没命中',
        blurTargetSel: '.ua-inbox .ua-title-group .ua-title-text',
        preserve: { sel: '.ua-inbox .ua-pending', count: 1 },
      });
      assert(
        inboxDefault.title === '已接收文件' && inboxDefault.count === '4 个',
        '桌面收件：标题与计数口径正确',
        JSON.stringify(inboxDefault),
      );

      // 本机共享
      await cdp.click('.ua-seg', 1);
      await cdp.waitFor(`document.querySelectorAll('.ua-local .ua-share-item').length === 4`, '桌面本机：列出 4 条共享项');
      const localDefault = await exerciseSectionSearch(cdp, {
        prefix: '桌面 488 本机',
        platform: 'desktop',
        rootSel: '.ua-local',
        toggleSel: '.ua-local .ua-dev-search-btn',
        rowId: 'localShareSearchRow',
        titleSel: '.ua-local .ua-title-group .ua-title-text',
        countSel: '.ua-local .ua-section-head .ua-head-actions .num',
        placeholder: '搜索名称 / 路径',
        ariaIncludes: '搜索本机共享',
        title: '本机共享',
        totalRows: 4,
        totalCountText: '4 项',
        matchUnit: '项',
        rowListSel: '.ua-local .ua-share-item:not([hidden] *)',
        emptySel: '.ua-local .empty-state',
        filter: { query: '项目', rows: 1, includes: '项目文档' },
        pinyin: { query: 'xiangmu', rows: 1, includes: '项目文档' },
        path: { query: 'Pictures', rows: 1, includes: '旅行照片' },
        emptyQuery: '不存在的共享',
        emptyTitle: '没有匹配「不存在的共享」的共享项',
        emptySubIncludes: '4 项都没命中',
        blurTargetSel: '.ua-local .ua-title-group .ua-title-text',
        grip: { sel: '.ua-local .ua-share-grip', total: 4 },
      });
      assert(
        localDefault.title === '本机共享' && localDefault.count === '4 项',
        '桌面本机：标题与计数口径正确',
        JSON.stringify(localDefault),
      );

      // 浏览：共享项搜索 + 展开树 + 刷新 + 切换设备（dev-b 2 项 <4 无图标）
      await cdp.click('.ua-seg', 2);
      await cdp.waitFor(`document.querySelectorAll('.ua-browse .share-item').length === 4`, '桌面浏览：列出 4 条共享项');
      const browseDefault = await exerciseSectionSearch(cdp, {
        prefix: '桌面 488 浏览',
        platform: 'desktop',
        rootSel: '.ua-browse',
        toggleSel: '.ua-browse .ua-dev-search-btn',
        rowId: 'browseShareSearchRow',
        titleSel: '.ua-browse .ua-title-group .ua-title-text',
        countSel: '.ua-browse .ua-section-head .ua-head-actions .num',
        placeholder: '搜索共享项',
        ariaIncludes: '搜索共享项',
        title: '共享项',
        totalRows: 4,
        totalCountText: '4 项',
        matchUnit: '项',
        rowListSel: '.ua-browse .share-item:not([hidden] *)',
        emptySel: '.ua-browse .empty-state',
        filter: { query: '报告', rows: 1, includes: '季度报告.pdf' },
        pinyin: { query: 'yinyue', rows: 1, includes: '音乐' },
        emptyQuery: '不存在的共享项',
        emptyTitle: '没有匹配「不存在的共享项」的共享项',
        emptySubIncludes: '4 项都没命中',
        blurTargetSel: '.ua-browse .ua-title-group .ua-title-text',
      });
      assert(
        browseDefault.title === '共享项' && browseDefault.count === '4 项',
        '桌面浏览：标题与计数口径正确',
        JSON.stringify(browseDefault),
      );

      // 展开树仍正常
      await cdp.click('.ua-browse .share-item .ua-rowchev');
      await cdp.waitFor(
        `[...document.querySelectorAll('.ua-browse .tree .n-name, .ua-browse .tree .node')].some((el) => el.textContent?.includes('readme.txt'))`,
        '桌面浏览：展开顶层共享项目录',
      );
      const treeInfo = await cdp.eval(`(() => ({
        names: [...document.querySelectorAll('.ua-browse .tree .n-name, .ua-browse .tree .node')].map((el) => el.textContent?.trim() ?? '').join('|'),
        open: !!document.querySelector('.ua-browse .share-item.open'),
      }))()`);
      assert(
        treeInfo.names.includes('readme.txt') && treeInfo.open,
        '桌面浏览：目录展开后显示子项',
        JSON.stringify(treeInfo),
      );
      // 过滤到该目录时仍可展开、清除后恢复
      await cdp.click('.ua-browse .ua-dev-search-btn');
      await cdp.waitFor(`document.activeElement === document.querySelector('#browseShareSearchRow .ua-dev-search-input')`, '桌面浏览：展开搜索（树测试）');
      await cdp.typeInto('#browseShareSearchRow .ua-dev-search-input', '公开');
      await cdp.waitFor(`document.querySelectorAll('.ua-browse .share-item:not([hidden] *)').length === 1`, '桌面浏览：过滤到公开资料');
      await sleep(350);
      const filteredTree = await cdp.eval(`(() => ({
        flatRows: document.querySelectorAll('.ua-browse .share-item:not([hidden] *)').length,
        flatText: [...document.querySelectorAll('.ua-browse .share-item:not([hidden] *)')].map((el) => el.textContent?.trim() ?? '').join('|'),
        hiddenList: !!document.querySelector('.ua-browse .share-list[hidden]'),
        open: !!document.querySelector('.ua-browse .share-item.open'),
        names: [...document.querySelectorAll('.ua-browse .tree .n-name, .ua-browse .tree .node')].map((el) => el.textContent?.trim() ?? '').join('|'),
      }))()`);
      assert(
        filteredTree.flatRows === 1 && filteredTree.flatText.includes('公开资料') &&
          filteredTree.hiddenList && filteredTree.open && filteredTree.names.includes('readme.txt'),
        '桌面浏览：过滤时原树保留展开态、显示扁平命中行',
        JSON.stringify(filteredTree),
      );
      await cdp.click('#browseShareSearchRow .ua-dev-search-clear');
      await cdp.waitFor(`document.querySelectorAll('.ua-browse .share-item:not([hidden] *)').length === 4`, '桌面浏览：清除搜索恢复 4 项');

      // 刷新（带过滤时仍正常）
      await cdp.typeInto('#browseShareSearchRow .ua-dev-search-input', '报告');
      await cdp.waitFor(`document.querySelectorAll('.ua-browse .share-item:not([hidden] *)').length === 1`, '桌面浏览：刷新前过滤');
      const beforeRefresh = await cdp.eval(`(window.__MOCK_CALLS__ || []).filter((c) => c.cmd === 'peer_shares' && c.args?.peerId === 'dev-a').length`);
      await cdp.click('.ua-actions button[aria-label="刷新"]');
      await cdp.waitFor(
        `(window.__MOCK_CALLS__ || []).filter((c) => c.cmd === 'peer_shares' && c.args?.peerId === 'dev-a').length > ${beforeRefresh}`,
        '桌面浏览：刷新重拉共享项',
      );
      await cdp.waitFor(`!!document.querySelector('.ua-browse .share-item:not([hidden] *)')`, '桌面浏览：刷新后列表仍在');
      const afterRefresh = await cdp.eval(`(() => ({
        rows: document.querySelectorAll('.ua-browse .share-item:not([hidden] *)').length,
        count: document.querySelector('.ua-browse .ua-section-head .ua-head-actions .num')?.textContent?.trim() ?? '',
        value: document.querySelector('#browseShareSearchRow .ua-dev-search-input')?.value ?? '',
      }))()`);
      assert(
        afterRefresh.rows === 1 && afterRefresh.count === '匹配 1 / 4 项' && afterRefresh.value === '报告',
        '桌面浏览：刷新后搜索状态与过滤结果保持',
        JSON.stringify(afterRefresh),
      );
      await cdp.click('#browseShareSearchRow .ua-dev-search-clear');
      await cdp.waitFor(
        `document.querySelector('#browseShareSearchRow .ua-dev-search-input')?.value === '' && document.querySelector('#browseShareSearchRow .ua-dev-search-clear')?.getAttribute('aria-label') === '收起搜索'`,
        '桌面浏览：刷新后非空 ✕ 清空',
      );
      await cdp.click('#browseShareSearchRow .ua-dev-search-clear');
      await cdp.waitFor(
        `!document.querySelector('#browseShareSearchRow') && document.activeElement === document.querySelector('.ua-browse .ua-dev-search-btn')`,
        '桌面浏览：刷新后空态 ✕ 收起搜索（切换设备前）',
      );

      // 切换设备：dev-b 只有 2 项，<4 不显示图标
      await cdp.click('.ua-device-trigger');
      await cdp.waitFor(`!!document.querySelector('.ua-device-menu')`, '桌面浏览：设备菜单展开');
      await cdp.click('.ua-device-option', 1);
      await cdp.waitFor(
        `document.querySelectorAll('.ua-browse .share-item:not([hidden] *)').length === 2 && !document.querySelector('.ua-browse .ua-dev-search-btn')`,
        '桌面浏览：切到 2 项设备后无搜索图标',
      );
      const smallDevice = await cdp.eval(`(() => ({
        count: document.querySelector('.ua-browse .ua-section-head .ua-head-actions .num')?.textContent?.trim() ?? '',
        rows: document.querySelectorAll('.ua-browse .share-item:not([hidden] *)').length,
        toggles: document.querySelectorAll('.ua-browse .ua-dev-search-btn').length,
        inputs: [...document.querySelectorAll('.ua-browse input[type="search"]')].filter((el) => el.getClientRects().length > 0).length,
        overflow: document.documentElement.scrollWidth - window.innerWidth,
      }))()`);
      assert(
        smallDevice.count === '2 项' && smallDevice.rows === 2 && smallDevice.toggles === 0 &&
          smallDevice.inputs === 0 && smallDevice.overflow <= 1,
        '桌面浏览：<4 项设备无图标无输入框、计数与无溢出正常',
        JSON.stringify(smallDevice),
      );
      await cdp.click('.ua-device-trigger');
      await cdp.waitFor(`!!document.querySelector('.ua-device-menu')`, '桌面浏览：设备菜单再次展开');
      await cdp.click('.ua-device-option', 0);
      await cdp.waitFor(
        `document.querySelectorAll('.ua-browse .share-item:not([hidden] *)').length === 4 && !!document.querySelector('.ua-browse .ua-dev-search-btn')`,
        '桌面浏览：切回 4 项设备恢复搜索图标',
      );

      assert(cdp.errors.length === 0, '桌面文件页搜索流程无未捕获异常', cdp.errors.join('; '));
      assert(cdp.consoleErrors.length === 0, '桌面文件页搜索流程无 console.error', cdp.consoleErrors.join('; '));
    } catch (err) {
      await logScenarioDiagnostics(cdp);
      throw err;
    } finally {
      await cdp.close();
    }
  }

  // <4 对照：收件 / 本机 / 浏览各 3 项（无图标、无输入框）
  {
    const { cdp } = await openPage(browser, url, 'desktop', 488, 660, {
      devices: FILE_SEARCH_DEVICES,
      inbox: FILE_INBOX_FIXTURE.slice(0, 3),
      shares: FILE_SHARES_FIXTURE.slice(0, 3),
      peerShares: {
        'dev-a': FILE_PEER_SHARES_FIXTURE['dev-a'].slice(0, 3),
        'dev-b': FILE_PEER_SHARES_FIXTURE['dev-b'],
      },
    });
    try {
      await cdp.click('.orb');
      await cdp.waitFor(`document.querySelector('.orb-stage')?.classList.contains('open')`, '桌面 <4：面板展开');
      await cdp.waitFor(`document.querySelectorAll('.ua-convo').length >= 2`, '桌面 <4：启动完成');
      await openDesktopFilesTab(cdp, 0);
      await cdp.waitFor(`document.querySelectorAll('.ua-inbox .ua-received').length === 3`, '桌面 <4 收件：3 条');
      const checkSmall = async (label, rootSel, toggleSel, countSel, rowsSel, countText) => {
        const info = await cdp.eval(`(() => {
          const root = document.querySelector(${JSON.stringify(rootSel)});
          return {
            toggles: root ? root.querySelectorAll(${JSON.stringify(toggleSel)}).length : -1,
            inputs: root ? [...root.querySelectorAll('input[type="search"]')].filter((el) => el.getClientRects().length > 0).length : -1,
            count: document.querySelector(${JSON.stringify(countSel)})?.textContent?.trim() ?? '',
            rows: document.querySelectorAll(${JSON.stringify(rowsSel)}).length,
            overflow: document.documentElement.scrollWidth - window.innerWidth,
          };
        })()`);
        assert(
          info.toggles === 0 && info.inputs === 0 && info.rows === 3 &&
            info.count === countText && info.overflow <= 1,
          label,
          JSON.stringify(info),
        );
      };
      await checkSmall(
        '桌面 488 收件 <4：无图标、无输入框、计数正常',
        '.ua-inbox',
        '.ua-inbox .ua-dev-search-btn',
        '.ua-inbox .ua-section-head .ua-head-actions .num',
        '.ua-inbox .ua-received',
        '3 个',
      );
      await cdp.click('.ua-seg', 1);
      await cdp.waitFor(`document.querySelectorAll('.ua-local .ua-share-item').length === 3`, '桌面 <4 本机：3 条');
      await checkSmall(
        '桌面 488 本机 <4：无图标、无输入框、计数正常',
        '.ua-local',
        '.ua-local .ua-dev-search-btn',
        '.ua-local .ua-section-head .ua-head-actions .num',
        '.ua-local .ua-share-item',
        '3 项',
      );
      await cdp.click('.ua-seg', 2);
      await cdp.waitFor(`document.querySelectorAll('.ua-browse .share-item').length === 3`, '桌面 <4 浏览：3 条');
      await checkSmall(
        '桌面 488 浏览 <4：无图标、无输入框、计数正常',
        '.ua-browse',
        '.ua-browse .ua-dev-search-btn',
        '.ua-browse .ua-section-head .ua-head-actions .num',
        '.ua-browse .share-item',
        '3 项',
      );
      assert(cdp.errors.length === 0, '桌面 <4 对照流程无未捕获异常', cdp.errors.join('; '));
      assert(cdp.consoleErrors.length === 0, '桌面 <4 对照流程无 console.error', cdp.consoleErrors.join('; '));
    } catch (err) {
      await logScenarioDiagnostics(cdp);
      throw err;
    } finally {
      await cdp.close();
    }
  }
}

async function scenarioFileSearchMobile(browser, url, width, height) {
  console.log(`\n--- 移动文件页搜索（${width}px）---`);
  const openFiles = async (cdp, segLabel) => {
    await cdp.waitFor(`document.querySelectorAll('.convo').length >= 2`, `移动 ${width}px 文件页：启动完成`);
    await cdp.click('.tab-item', 1);
    await cdp.waitFor(`!!document.querySelector('.seg')`, `移动 ${width}px 文件页：页签出现`);
    if (segLabel) {
      await cdp.click('.seg-item', segLabel === 'local' ? 1 : 2);
    }
  };

  {
    const { cdp } = await openPage(browser, url, 'mobile', width, height, {
      devices: FILE_SEARCH_DEVICES,
    });
    try {
      await openFiles(cdp, null);
      await cdp.waitFor(`document.querySelectorAll('.appmain .inbox-node:not(.nested)').length === 4`, `移动 ${width}px 收件：4 条`);
      const inboxDefault = await exerciseSectionSearch(cdp, {
        prefix: `移动 ${width} 收件`,
        platform: 'mobile',
        rootSel: '.appmain',
        toggleSel: '.sec-title .dev-search-btn',
        rowId: 'mobileInboxSearchRow',
        titleSel: '.sec-title > span:first-child',
        countSel: '.sec-tools .num',
        placeholder: '搜索名称 / 路径',
        ariaIncludes: '搜索已接收文件',
        title: '已接收文件',
        totalRows: 4,
        totalCountText: '4 个',
        matchUnit: '个',
        rowListSel: '.appmain .inbox-node:not(.nested):not([hidden] *)',
        emptySel: '.appmain .empty-state',
        filter: { query: '季度', rows: 1, includes: '季度报告.pdf' },
        pinyin: { query: 'sheji', rows: 1, includes: '设计稿' },
        path: { query: 'Alice-PC', rows: 1, includes: '季度报告.pdf' },
        emptyQuery: '不存在的收件',
        emptyTitle: '没有匹配「不存在的收件」的已接收文件',
        emptySubIncludes: '4 个都没命中',
        blurTargetSel: '.sec-title > span:first-child',
        preserve: { sel: '.appmain .pend', count: 1 },
      });
      assert(
        inboxDefault.title === '已接收文件' && inboxDefault.count === '4 个',
        `移动 ${width} 收件：标题与计数口径正确`,
        JSON.stringify(inboxDefault),
      );

      // 本机共享
      await cdp.click('.seg-item', 1);
      await cdp.waitFor(`document.querySelectorAll('.appmain .litem').length === 4`, `移动 ${width}px 本机：4 条`);
      const localDefault = await exerciseSectionSearch(cdp, {
        prefix: `移动 ${width} 本机`,
        platform: 'mobile',
        rootSel: '.appmain',
        toggleSel: '.sec-title .dev-search-btn',
        rowId: 'mobileLocalSearchRow',
        titleSel: '.sec-title > span:first-child',
        countSel: '.sec-tools .num',
        placeholder: '搜索名称 / 路径',
        ariaIncludes: '搜索本机共享',
        title: '本机共享',
        totalRows: 4,
        totalCountText: '4 项',
        matchUnit: '项',
        rowListSel: '.appmain .litem:not([hidden] *)',
        emptySel: '.appmain .empty-state',
        filter: { query: '项目', rows: 1, includes: '项目文档' },
        pinyin: { query: 'xiangmu', rows: 1, includes: '项目文档' },
        path: { query: 'Pictures', rows: 1, includes: '旅行照片' },
        emptyQuery: '不存在的共享',
        emptyTitle: '没有匹配「不存在的共享」的共享项',
        emptySubIncludes: '4 项都没命中',
        blurTargetSel: '.sec-title > span:first-child',
        grip: { sel: '.appmain .lrow-grip', total: 4 },
      });
      assert(
        localDefault.title === '本机共享' && localDefault.count === '4 项',
        `移动 ${width} 本机：标题与计数口径正确`,
        JSON.stringify(localDefault),
      );

      // 本机：展开子树不受过滤影响（展开后过滤到别的项，清空恢复展开态）
      await cdp.click('.appmain .litem .lmain', 0);
      await cdp.waitFor(
        `[...document.querySelectorAll('.appmain .ltree')].some((el) => el.textContent?.includes('规格说明.md'))`,
        `移动 ${width}px 本机：展开共享项目录`,
      );
      await cdp.click('.sec-title .dev-search-btn');
      await cdp.waitFor(`document.activeElement === document.querySelector('#mobileLocalSearchRow .dev-search-input')`, `移动 ${width}px 本机：展开搜索（子树测试）`);
      await cdp.typeInto('#mobileLocalSearchRow .dev-search-input', 'notes');
      await cdp.waitFor(`document.querySelectorAll('.appmain .litem:not([hidden] *)').length === 1`, `移动 ${width}px 本机：过滤到 notes.txt`);
      await cdp.click('#mobileLocalSearchRow .dev-search-input');
      await cdp.click('#mobileLocalSearchRow .dev-search-clear');
      await cdp.waitFor(`document.querySelectorAll('.appmain .litem:not([hidden] *)').length === 4`, `移动 ${width}px 本机：清空恢复 4 项`);
      const expandedAfterClear = await cdp.eval(`(() => {
        const first = document.querySelector('.appmain .litem[data-id="share-docs"] .lmain');
        const tree = document.querySelector('.appmain .litem[data-id="share-docs"] .ltree');
        return {
          expanded: first?.getAttribute('aria-expanded') ?? '',
          tree: tree?.textContent?.includes('规格说明.md') ?? false,
        };
      })()`);
      assert(
        expandedAfterClear.expanded === 'true' && expandedAfterClear.tree,
        `移动 ${width} 本机：清空搜索后展开子树仍保留`,
        JSON.stringify(expandedAfterClear),
      );
      await cdp.click('#mobileLocalSearchRow .dev-search-clear');
      await cdp.waitFor(
        `!document.querySelector('#mobileLocalSearchRow') && document.activeElement === document.querySelector('.sec-title .dev-search-btn')`,
        `移动 ${width}px 本机：关闭搜索（浏览前）`,
      );

      // 浏览段
      await cdp.click('.seg-item', 2);
      await cdp.waitFor(`document.querySelectorAll('.appmain .card.list > .noderow').length === 4`, `移动 ${width}px 浏览：4 条共享项`);
      const browseDefault = await exerciseSectionSearch(cdp, {
        prefix: `移动 ${width} 浏览`,
        platform: 'mobile',
        rootSel: '.appmain',
        toggleSel: '.sec-title .dev-search-btn',
        rowId: 'mobileBrowseSearchRow',
        titleSel: '.sec-title > span:first-child',
        countSel: '.sec-tools .num',
        placeholder: '搜索共享项',
        ariaIncludes: '搜索共享项',
        title: '共享项',
        totalRows: 4,
        totalCountText: '4 项',
        matchUnit: '项',
        rowListSel: '.appmain .card.list > .noderow:not([hidden] *)',
        emptySel: '.appmain .empty-state',
        filter: { query: '报告', rows: 1, includes: '季度报告.pdf' },
        pinyin: { query: 'yinyue', rows: 1, includes: '音乐' },
        emptyQuery: '不存在的共享项',
        emptyTitle: '没有匹配「不存在的共享项」的共享项',
        emptySubIncludes: '4 项都没命中',
        blurTargetSel: '.sec-title > span:first-child',
      });
      assert(
        browseDefault.title === '共享项' && browseDefault.count === '4 项',
        `移动 ${width} 浏览：标题与计数口径正确`,
        JSON.stringify(browseDefault),
      );

      // 展开树：过滤到该目录时子树保持可展开
      await cdp.click('.appmain .card.list > .noderow .node.root');
      await cdp.waitFor(
        `[...document.querySelectorAll('.appmain .card.list .fname2')].some((el) => el.textContent?.includes('readme.txt'))`,
        `移动 ${width}px 浏览：展开顶层共享项目录`,
      );
      await cdp.click('.sec-title .dev-search-btn');
      await cdp.waitFor(`document.activeElement === document.querySelector('#mobileBrowseSearchRow .dev-search-input')`, `移动 ${width}px 浏览：展开搜索（树测试）`);
      await cdp.typeInto('#mobileBrowseSearchRow .dev-search-input', '公开');
      await cdp.waitFor(`document.querySelectorAll('.appmain .card.list > .noderow:not([hidden] *)').length === 1`, `移动 ${width}px 浏览：过滤到公开资料`);
      await sleep(350);
      const mobileFilteredTree = await cdp.eval(`(() => ({
        flatRows: document.querySelectorAll('.appmain .card.list > .noderow:not([hidden] *)').length,
        flatText: [...document.querySelectorAll('.appmain .card.list > .noderow:not([hidden] *)')].map((el) => el.textContent?.trim() ?? '').join('|'),
        hiddenList: !!document.querySelector('.appmain .card.list[hidden]'),
        open: document.querySelector('.appmain .card.list .noderow .node.root')?.getAttribute('aria-expanded') ?? '',
        names: [...document.querySelectorAll('.appmain .card.list .fname2')].map((el) => el.textContent?.trim() ?? '').join('|'),
      }))()`);
      assert(
        mobileFilteredTree.flatRows === 1 && mobileFilteredTree.flatText.includes('公开资料') &&
          mobileFilteredTree.hiddenList && mobileFilteredTree.open === 'true' &&
          mobileFilteredTree.names.includes('readme.txt'),
        `移动 ${width}px 浏览：过滤时原树保留展开态、显示扁平命中行`,
        JSON.stringify(mobileFilteredTree),
      );
      await cdp.click('#mobileBrowseSearchRow .dev-search-clear');
      await cdp.waitFor(`document.querySelectorAll('.appmain .card.list > .noderow:not([hidden] *)').length === 4`, `移动 ${width}px 浏览：清除搜索恢复 4 项`);

      // 切换设备：dev-b 2 项 <4 无图标；切回 dev-a 恢复
      await cdp.click('.appmain .device-trigger');
      await cdp.waitFor(`document.querySelectorAll('.sheet .bpick').length === 2`, `移动 ${width}px 浏览：设备选择底板`);
      await cdp.click('.sheet .bpick', 1);
      await cdp.waitFor(
        `document.querySelectorAll('.appmain .card.list > .noderow:not([hidden] *)').length === 2 && !document.querySelector('.appmain .dev-search-btn')`,
        `移动 ${width}px 浏览：切到 2 项设备后无搜索图标`,
      );
      const smallMobile = await cdp.eval(`(() => ({
        count: document.querySelector('.appmain .sec-tools .num')?.textContent?.trim() ?? '',
        rows: document.querySelectorAll('.appmain .card.list > .noderow:not([hidden] *)').length,
        toggles: document.querySelectorAll('.appmain .dev-search-btn').length,
        inputs: [...document.querySelectorAll('.appmain input[type="search"]')].filter((el) => el.getClientRects().length > 0).length,
        overflow: document.documentElement.scrollWidth - window.innerWidth,
      }))()`);
      assert(
        smallMobile.count === '2 项' && smallMobile.rows === 2 && smallMobile.toggles === 0 &&
          smallMobile.inputs === 0 && smallMobile.overflow <= 1,
        `移动 ${width}px 浏览：<4 项设备无图标无输入框、计数与无溢出正常`,
        JSON.stringify(smallMobile),
      );
      await cdp.click('.appmain .device-trigger');
      await cdp.waitFor(`document.querySelectorAll('.sheet .bpick').length === 2`, `移动 ${width}px 浏览：设备选择底板再次展开`);
      await cdp.click('.sheet .bpick', 0);
      await cdp.waitFor(
        `document.querySelectorAll('.appmain .card.list > .noderow:not([hidden] *)').length === 4 && !!document.querySelector('.appmain .dev-search-btn')`,
        `移动 ${width}px 浏览：切回 4 项设备恢复搜索图标`,
      );

      // 顶部刷新仍正常（共享项列表保持）
      await cdp.click('.ab-acts .icon-btn');
      await sleep(200);
      const afterMobileRefresh = await cdp.eval(`(() => ({
        rows: document.querySelectorAll('.appmain .card.list > .noderow:not([hidden] *)').length,
        count: document.querySelector('.appmain .sec-tools .num')?.textContent?.trim() ?? '',
        overflow: document.documentElement.scrollWidth - window.innerWidth,
      }))()`);
      assert(
        afterMobileRefresh.rows === 4 && afterMobileRefresh.count === '4 项' && afterMobileRefresh.overflow <= 1,
        `移动 ${width}px 浏览：刷新后共享项列表保持正常`,
        JSON.stringify(afterMobileRefresh),
      );

      assert(cdp.errors.length === 0, `移动 ${width}px 文件页搜索流程无未捕获异常`, cdp.errors.join('; '));
      assert(cdp.consoleErrors.length === 0, `移动 ${width}px 文件页搜索流程无 console.error`, cdp.consoleErrors.join('; '));
    } catch (err) {
      await logScenarioDiagnostics(cdp);
      throw err;
    } finally {
      await cdp.close();
    }
  }

  // <4 对照：收件 / 本机 / 浏览各 3 项
  {
    const { cdp } = await openPage(browser, url, 'mobile', width, height, {
      devices: FILE_SEARCH_DEVICES,
      inbox: FILE_INBOX_FIXTURE.slice(0, 3),
      shares: FILE_SHARES_FIXTURE.slice(0, 3),
      peerShares: {
        'dev-a': FILE_PEER_SHARES_FIXTURE['dev-a'].slice(0, 3),
        'dev-b': FILE_PEER_SHARES_FIXTURE['dev-b'],
      },
    });
    try {
      await openFiles(cdp, null);
      await cdp.waitFor(`document.querySelectorAll('.appmain .inbox-node:not(.nested)').length === 3`, `移动 ${width}px <4 收件：3 条`);
      const checkSmall = async (label, countText, rowsSel, toggleSel) => {
        const info = await cdp.eval(`(() => ({
          toggles: document.querySelectorAll(${JSON.stringify(toggleSel)}).length,
          inputs: [...document.querySelectorAll('.appmain input[type="search"]')].filter((el) => el.getClientRects().length > 0).length,
          count: document.querySelector('.appmain .sec-tools .num')?.textContent?.trim() ?? '',
          rows: document.querySelectorAll(${JSON.stringify(rowsSel)}).length,
          overflow: document.documentElement.scrollWidth - window.innerWidth,
        }))()`);
        assert(
          info.toggles === 0 && info.inputs === 0 && info.rows === 3 &&
            info.count === countText && info.overflow <= 1,
          label,
          JSON.stringify(info),
        );
      };
      await checkSmall(
        `移动 ${width}px 收件 <4：无图标、无输入框、计数正常`,
        '3 个',
        '.appmain .inbox-node:not(.nested)',
        '.appmain .dev-search-btn',
      );
      await cdp.click('.seg-item', 1);
      await cdp.waitFor(`document.querySelectorAll('.appmain .litem').length === 3`, `移动 ${width}px <4 本机：3 条`);
      await checkSmall(
        `移动 ${width}px 本机 <4：无图标、无输入框、计数正常`,
        '3 项',
        '.appmain .litem',
        '.appmain .dev-search-btn',
      );
      await cdp.click('.seg-item', 2);
      await cdp.waitFor(`document.querySelectorAll('.appmain .card.list > .noderow').length === 3`, `移动 ${width}px <4 浏览：3 条`);
      await checkSmall(
        `移动 ${width}px 浏览 <4：无图标、无输入框、计数正常`,
        '3 项',
        '.appmain .card.list > .noderow',
        '.appmain .dev-search-btn',
      );
      assert(cdp.errors.length === 0, `移动 ${width}px <4 对照流程无未捕获异常`, cdp.errors.join('; '));
      assert(cdp.consoleErrors.length === 0, `移动 ${width}px <4 对照流程无 console.error`, cdp.consoleErrors.join('; '));
    } catch (err) {
      await logScenarioDiagnostics(cdp);
      throw err;
    } finally {
      await cdp.close();
    }
  }
}

async function scenarioDesktop(browser, url) {
  console.log('\n--- 桌面 488px ---');
  const { cdp } = await openPage(browser, url, 'desktop', 488, 660);
  try {
    // 展开主面板（点悬浮球）。
    await cdp.click('.orb');
    await cdp.waitFor(`document.querySelector('.orb-stage')?.classList.contains('open')`, '主面板展开');
    await cdp.waitFor(`document.querySelectorAll('.ua-convo').length >= 2`, '会话列表出现');
    const listInfo = await cdp.eval(`(() => {
      const rows = [...document.querySelectorAll('.ua-convo')];
      return {
        count: rows.length,
        text: document.querySelector('.ua-page').innerText,
        firstUnread: rows[0]?.querySelector('.ua-unread')?.textContent?.trim() ?? '',
        more: document.querySelector('.ua-page .list-more button')?.textContent?.trim() ?? '',
      };
    })()`);
    assert(listInfo.text.includes('Alice-PC') && listInfo.text.includes('Bob-Phone'), '桌面会话列表显示两台设备');
    assert(
      listInfo.count === 100 && listInfo.more.includes('还有 401 项'),
      '桌面 500 条会话按 100 条分批显示',
      JSON.stringify(listInfo),
    );
    assert(listInfo.firstUnread === '99+', '桌面会话列表显示未读数', `实际：${listInfo.firstUnread}`);

    await cdp.eval(`document.querySelector('.ua-main').scrollTop = 0`);
    const entryInfo = await cdp.eval(`(() => {
      ${INK_CENTER_HELPER}
      const page = document.querySelector('.ua-page');
      const head = page.querySelector('.ua-convos-head');
      const group = head?.querySelector('.ua-title-group');
      const title = group?.querySelector('.ua-title-text');
      const toggle = group?.querySelector('.ua-dev-search-btn');
      const icon = toggle?.querySelector('.ic');
      const count = head?.querySelector('.num');
      const ts = toggle ? getComputedStyle(toggle) : null;
      const before = toggle ? getComputedStyle(toggle, '::before') : null;
      const rect = (el) => (el ? el.getBoundingClientRect() : null);
      const center = (r) => (r ? r.top + r.height / 2 : null);
      const tr = rect(toggle);
      const ir = rect(icon);
      const tir = rect(title);
      const cr = rect(count);
      const hr = rect(head);
      const pageRect = page.getBoundingClientRect();
      const firstSection = page.querySelector('.ua-section');
      const inkCenter = inkCenterOf(title);
      const visibleSearchControls = [...page.querySelectorAll('.ua-history-search, .ua-dev-search-btn, input[type="search"]')].filter(
        (el) => el.getClientRects().length > 0,
      );
      return {
        topBars: page.querySelectorAll('.ua-history-search, .chat-history-entry').length,
        inputs: page.querySelectorAll('input[type="search"]').length,
        visibleSearchControls: visibleSearchControls.length,
        toggleCount: page.querySelectorAll('.ua-convos-head .ua-dev-search-btn').length,
        aria: toggle?.getAttribute('aria-label') ?? '',
        titleAttr: toggle?.getAttribute('title') ?? '',
        expanded: toggle?.getAttribute('aria-expanded'),
        keyShortcuts: toggle?.getAttribute('aria-keyshortcuts') ?? '',
        count: count?.textContent?.trim() ?? '',
        inTitleGroup: !!group && !!toggle && !!title && group.contains(toggle) && group.contains(title),
        toggleSize: tr ? { w: tr.width, h: tr.height } : null,
        iconSize: ir ? { w: ir.width, h: ir.height } : null,
        style: ts ? {
          bg: ts.backgroundColor,
          borderWidth: ts.borderTopWidth,
          borderStyle: ts.borderTopStyle,
          color: ts.color,
        } : null,
        titleColor: title ? getComputedStyle(title).color : '',
        hit: before && tr ? {
          w: tr.width + Math.abs(parseFloat(before.left)) + Math.abs(parseFloat(before.right)),
          h: tr.height + Math.abs(parseFloat(before.top)) + Math.abs(parseFloat(before.bottom)),
        } : null,
        titleDelta: tr && tir ? Math.abs(center(tr) - center(tir)) : null,
        inkDelta: ir && inkCenter !== null ? Math.abs(center(ir) - inkCenter) : null,
        gap: tr && tir ? tr.left - tir.right : null,
        countGap: hr && cr ? hr.right - cr.right : null,
        headHeight: hr ? hr.height : null,
        sectionOffset: firstSection ? firstSection.getBoundingClientRect().top - pageRect.top : null,
        overflow: document.documentElement.scrollWidth - window.innerWidth,
        mainOverflow: (() => { const m = document.querySelector('.ua-main'); return m ? m.scrollWidth - m.clientWidth : 0; })(),
      };
    })()`);
    assert(
      entryInfo.topBars === 0 && entryInfo.inputs === 0 &&
        entryInfo.visibleSearchControls === 1 && entryInfo.toggleCount === 1,
      '桌面会话页无通栏搜索条，只在「最近会话」标题右侧有单搜索图标',
      JSON.stringify(entryInfo),
    );
    assert(
      entryInfo.aria.includes('搜索会话或聊天记录') &&
        entryInfo.titleAttr.includes('搜索会话或聊天记录') &&
        entryInfo.keyShortcuts === 'Control+F Control+K' && entryInfo.expanded === 'false',
      '桌面最近会话搜索图标可访问（aria-label / title / Control+F Control+K 快捷键）',
      JSON.stringify({ aria: entryInfo.aria, title: entryInfo.titleAttr, keyShortcuts: entryInfo.keyShortcuts, expanded: entryInfo.expanded }),
    );
    assert(
      entryInfo.toggleSize &&
        entryInfo.toggleSize.w >= 24 && entryInfo.toggleSize.w <= 26 &&
        entryInfo.toggleSize.h >= 24 && entryInfo.toggleSize.h <= 26 &&
        entryInfo.iconSize &&
        entryInfo.iconSize.w >= 13 && entryInfo.iconSize.w <= 14 &&
        entryInfo.iconSize.h >= 13 && entryInfo.iconSize.h <= 14 &&
        entryInfo.hit && entryInfo.hit.w >= 40 && entryInfo.hit.h >= 40 &&
        entryInfo.style &&
        entryInfo.style.bg === 'rgba(0, 0, 0, 0)' &&
        entryInfo.style.borderWidth === '0px' && entryInfo.style.borderStyle === 'none' &&
        entryInfo.style.color === entryInfo.titleColor,
      '桌面最近会话搜索图标 24–26px / 图标 13–14px、默认透明无边框、触达区域 ≥40px',
      JSON.stringify({ toggleSize: entryInfo.toggleSize, iconSize: entryInfo.iconSize, hit: entryInfo.hit, style: entryInfo.style }),
    );
    assert(
      entryInfo.inTitleGroup && entryInfo.titleDelta !== null && entryInfo.titleDelta <= 1 &&
        entryInfo.inkDelta !== null && entryInfo.inkDelta <= 1 &&
        entryInfo.gap !== null && entryInfo.gap >= 5.4 && entryInfo.gap <= 6.6 &&
        entryInfo.countGap !== null && entryInfo.countGap <= 1 &&
        entryInfo.headHeight !== null && Math.abs(entryInfo.headHeight - 46) <= 0.6 &&
        entryInfo.sectionOffset !== null && Math.abs(entryInfo.sectionOffset) <= 0.6 &&
        entryInfo.overflow <= 1 && entryInfo.mainOverflow <= 1,
      '桌面最近会话标题盒 46px（18+18+10）且无通栏占位（回到页面顶部），图标与文字居中、计数在右且无溢出',
      JSON.stringify({
        inTitleGroup: entryInfo.inTitleGroup,
        titleDelta: entryInfo.titleDelta,
        inkDelta: entryInfo.inkDelta,
        gap: entryInfo.gap,
        countGap: entryInfo.countGap,
        headHeight: entryInfo.headHeight,
        sectionOffset: entryInfo.sectionOffset,
        overflow: entryInfo.overflow,
        mainOverflow: entryInfo.mainOverflow,
      }),
    );
    assert(entryInfo.count.includes('个会话') && !entryInfo.count.includes('匹配'), '桌面最近会话只显示会话总数', entryInfo.count);

    // 打开会话：只挂最近 120 条；未读默认落底。
    await cdp.click('.ua-convo', 0);
    await cdp.waitFor(`document.querySelectorAll('.chat-log .chat-msg').length === 120`, '会话首批 120 条渲染');
    const initial = await cdp.eval(`(() => {
      const log = document.querySelector('.chat-log');
      return {
        count: log.querySelectorAll('.chat-msg').length,
        last: log.innerText.includes('这是最后一条消息'),
        earlier: log.querySelector('.chat-earlier-btn')?.textContent?.trim() ?? '',
        hasUnread: !!log.querySelector('.chat-unread'),
        hasOldTarget: !!log.querySelector('[data-id="a256"]'),
      };
    })()`);
    assert(initial.count === 120 && initial.last, '桌面会话首批只渲染最近 120 条且包含最后一条', JSON.stringify(initial));
    assert(initial.earlier.includes('383') && !initial.hasUnread && !initial.hasOldTarget, '未读起点在首批渲染窗口之外', JSON.stringify(initial));
    await sleep(300);
    const scroll = await cdp.eval(`(() => {
      const el = document.querySelector('.chat-log');
      return { top: el.scrollTop, max: el.scrollHeight - el.clientHeight, height: el.scrollHeight };
    })()`);
    assert(scroll.height > 0 && scroll.max - scroll.top <= 3, '未读会话默认落到最底部', JSON.stringify(scroll));
    const jumpVisible = await cdp.eval(`!!document.querySelector('.chat-unread-jump')`);
    assert(jumpVisible, '未读会话显示跳到第一条未读入口');
    const jumpBar = await cdp.eval(`(() => {
      const bar = document.querySelector('.chat-unread-bar');
      if (!bar) return null;
      const cs = getComputedStyle(bar);
      return { bg: cs.backgroundColor, borderBottom: cs.borderBottomWidth };
    })()`);
    assert(
      jumpBar && jumpBar.bg === 'rgba(0, 0, 0, 0)' && jumpBar.borderBottom === '0px',
      '跳到第一条未读整行透明（无白底/分隔线）',
      JSON.stringify(jumpBar),
    );
    await cdp.click('.chat-unread-jump');
    await cdp.waitFor(`!!document.querySelector('.chat-log .chat-unread')`, '跳到第一条未读展开跨窗口分隔线');
    await sleep(250);
    const unreadView = await chatViewportInfo(cdp, '.chat-log .chat-unread');
    assert(unreadView?.fullyVisible, '跳到第一条未读后分隔线进入可视区域', JSON.stringify(unreadView));
    const afterJump = await cdp.eval(`(() => {
      const el = document.querySelector('.chat-log');
      const ids = [...el.querySelectorAll('[data-id]')].map((n) => n.dataset.id);
      return {
        top: el.scrollTop,
        count: ids.length,
        hasFirstUnread: ids.includes('a256'),
        unreadText: el.querySelector('.chat-unread')?.textContent ?? '',
      };
    })()`);
    assert(afterJump.hasFirstUnread && afterJump.unreadText.includes('245'), '跨窗口展开第一条未读消息（a256 / 245 条未读）', JSON.stringify(afterJump));
    assert(afterJump.top < scroll.top - 20, '点击后跳到第一条未读', JSON.stringify({ before: scroll.top, after: afterJump.top }));
    assert(afterJump.count <= 240, '换窗后渲染消息不超过 240 条', JSON.stringify(afterJump));

    // 会话内查找聊天记录：范围提示 + 文字/文件结果 + 只显示文件传输记录排除文字。
    await cdp.click('.ua-iconbtn[aria-label="会话操作"]');
    await cdp.waitFor(`!!document.querySelector('.ctx')`, '会话操作菜单');
    const ctxText = await cdp.eval(`document.querySelector('.ctx').innerText`);
    assert(ctxText.includes('查找聊天历史记录') && ctxText.includes('修改备注'), '会话操作菜单项完整');
    await cdp.eval(`(() => {
      const b = [...document.querySelectorAll('.ctx .ctx-item')].find((el) => el.textContent.includes('查找聊天历史记录'));
      b?.click();
    })()`);
    await cdp.waitFor(`!!document.querySelector('.chat-search-dialog #chatSearchInput')`, '会话内搜索弹窗');
    assertChatSearchInputStyle(await chatSearchInputSnapshot(cdp, '.chat-search-dialog', false), {
      prefix: '桌面 488 单会话查找聊天记录弹窗',
      mobile: false,
    });
    const scopeText = await cdp.eval(`document.querySelector('.chat-search-dialog .cs-scope')?.textContent ?? ''`);
    assert(scopeText.includes('仅搜索本机保留的聊天记录'), '会话内搜索显示范围提示', scopeText);
    const filterText = await cdp.eval(`document.querySelector('.chat-search-dialog .cs-filter')?.textContent ?? ''`);
    assert(filterText.includes('文件传输记录'), '搜索工具显示只显示文件传输记录文案', filterText);
    await cdp.typeInto('.chat-search-dialog #chatSearchInput', '报告');
    await cdp.waitFor(`document.querySelectorAll('.chat-search-dialog .cs-row').length >= 2`, '会话内搜索结果');
    const desktopClearSnap = await chatSearchInputSnapshot(cdp, '.chat-search-dialog', false);
    const desktopClear = desktopClearSnap.clearSize;
    assert(
      desktopClear && Math.abs(desktopClear.w - 28) <= 0.6 && Math.abs(desktopClear.h - 28) <= 0.6 &&
        desktopClearSnap.clearHit && desktopClearSnap.clearHit.w >= 44 - 0.6 && desktopClearSnap.clearHit.h >= 44 - 0.6 &&
        desktopClearSnap.clearTopGap !== null && Math.abs(desktopClearSnap.clearTopGap - 2) <= 0.6 &&
        desktopClearSnap.clearBottomGap !== null && Math.abs(desktopClearSnap.clearBottomGap - 2) <= 0.6 &&
        desktopClearSnap.clearCenterError !== null && desktopClearSnap.clearCenterError <= 0.5,
      '桌面 488 单会话查找聊天记录弹窗：清除 ✕ 视觉 28px 居中上下 2px、触达 ≥44px',
      JSON.stringify({ clear: desktopClear, topGap: desktopClearSnap.clearTopGap, bottomGap: desktopClearSnap.clearBottomGap, hit: desktopClearSnap.clearHit }),
    );
    const inConvoRows = await cdp.eval(`[...document.querySelectorAll('.chat-search-dialog .cs-row')].map((el) => ({
      kind: el.querySelector('.cs-kind')?.textContent?.trim() ?? '',
      body: el.querySelector('.cs-body')?.textContent?.trim() ?? '',
    }))`);
    assert(
      inConvoRows.some((r) => r.kind === '消息') && inConvoRows.some((r) => r.kind === '文件'),
      '会话内搜索同时命中文字与文件',
      JSON.stringify(inConvoRows),
    );
    await cdp.click('.chat-search-dialog .cs-filter');
    await sleep(200);
    const fileRows = await cdp.eval(`[...document.querySelectorAll('.chat-search-dialog .cs-row')].map((el) => ({
      kind: el.querySelector('.cs-kind')?.textContent?.trim() ?? '',
      body: el.querySelector('.cs-body')?.textContent?.trim() ?? '',
    }))`);
    assert(
      fileRows.length === 1 && fileRows[0].kind === '文件' && fileRows[0].body.includes('季度报告.pdf'),
      '只显示文件传输记录只列出文件',
      JSON.stringify(fileRows),
    );
    assert(!fileRows.some((r) => r.body.includes('季度报告的数据')), '文件筛选排除文字消息结果', JSON.stringify(fileRows));
    await cdp.click('.chat-search-dialog .cs-row');
    await cdp.waitFor(`!document.querySelector('.chat-search-dialog')`, '点击结果关闭会话内搜索弹窗');
    await cdp.waitFor(`!!document.querySelector('.chat-log [data-id="f-report"].jump')`, '点击结果后目标消息高亮');
    await sleep(100);
    const reportView = await chatViewportInfo(cdp, '.chat-log [data-id="f-report"]');
    assert(reportView?.jump && reportView.fullyVisible, '会话内搜索结果跳到旧窗口目标并进入可视区域', JSON.stringify(reportView));

    const markCallsBeforeReturn = await cdp.eval(`(window.__MOCK_CALLS__ || []).filter((c) => c.cmd === 'chat_mark_read').map((c) => c.args)`);
    assert(
      markCallsBeforeReturn.length === 1 && JSON.stringify(markCallsBeforeReturn[0]?.peerIds) === JSON.stringify(['dev-a']),
      'chat_mark_read 只标记当前会话 dev-a',
      JSON.stringify(markCallsBeforeReturn),
    );
    // 返回会话列表。
    await cdp.click('.ua-iconbtn[aria-label="返回会话列表"]');
    await cdp.waitFor(`document.querySelectorAll('.ua-convo').length >= 2`, '返回会话列表');
    const listAfterRead = await cdp.eval(`(() => {
      const rows = [...document.querySelectorAll('.ua-convo')].slice(0, 10).map((r) => ({
        title: r.querySelector('.ua-rowtitle')?.textContent?.trim() ?? '',
        unread: r.querySelector('.ua-unread')?.textContent?.trim() ?? '',
      }));
      return {
        rows,
        calls: (window.__MOCK_CALLS__ || []).filter((c) => c.cmd === 'chat_mark_read').map((c) => c.args),
      };
    })()`);
    const aliceRow = listAfterRead.rows.find((r) => r.title === 'Alice-PC');
    const bobRow = listAfterRead.rows.find((r) => r.title === 'Bob-Phone');
    assert(aliceRow && aliceRow.unread === '', '打开 Alice 后其未读清零', JSON.stringify(listAfterRead.rows));
    assert(bobRow && bobRow.unread === '2', '未打开的其他会话未读保持不变', JSON.stringify(listAfterRead.rows));
    assert(
      !listAfterRead.calls.some((args) => JSON.stringify(args?.peerIds) === JSON.stringify(['dev-b'])),
      '返回列表前未误标 Bob 已读',
      JSON.stringify(listAfterRead.calls),
    );

    // 历史窗口边界：第一条未读在默认 120 条窗口外（差一条）；跳转需换窗并定位。
    await clickConvoByTitle(cdp, 'Window-A');
    await cdp.waitFor(`document.querySelectorAll('.chat-log .chat-msg').length === 120`, '边界外会话首批 120 条');
    const edgeAInitial = await cdp.eval(`(() => {
      const log = document.querySelector('.chat-log');
      return {
        count: log.querySelectorAll('.chat-msg').length,
        hasUnread: !!log.querySelector('.chat-unread'),
        hasMarkMessage: !!log.querySelector('[data-id="dev-old-001-m6"]'),
        earlier: log.querySelector('.chat-earlier-btn')?.textContent?.trim() ?? '',
      };
    })()`);
    assert(
      edgeAInitial.count === 120 && !edgeAInitial.hasUnread && !edgeAInitial.hasMarkMessage && edgeAInitial.earlier.includes('6'),
      '历史窗口边界外的第一条未读默认被窗口裁掉',
      JSON.stringify(edgeAInitial),
    );
    await cdp.click('.chat-unread-jump');
    await cdp.waitFor(`!!document.querySelector('.chat-log .chat-unread')`, '边界外跳转展开第一条未读');
    await sleep(200);
    const edgeA = await cdp.eval(`(() => {
      const log = document.querySelector('.chat-log');
      const ids = [...log.querySelectorAll('[data-id]')].map((n) => n.dataset.id);
      return {
        count: ids.length,
        hasMark: ids.includes('dev-old-001-m6'),
        unreadText: log.querySelector('.chat-unread')?.textContent ?? '',
      };
    })()`);
    assert(
      edgeA.count === 126 && edgeA.hasMark && edgeA.unreadText.includes('121'),
      '历史窗口边界外跳转展开窗口并显示第一条未读',
      JSON.stringify(edgeA),
    );
    const edgeAView = await chatViewportInfo(cdp, '.chat-log .chat-unread');
    assert(edgeAView?.fullyVisible, '历史窗口边界外跳转后未读分隔线进入可视区域', JSON.stringify(edgeAView));
    await cdp.click('.ua-iconbtn[aria-label="返回会话列表"]');
    await cdp.waitFor(`document.querySelectorAll('.ua-convo').length >= 2`, '返回会话列表（窗口边界外）');

    // 历史窗口边界：第一条未读恰好落在默认 120 条窗口的起点。
    await clickConvoByTitle(cdp, 'Window-B');
    await cdp.waitFor(`document.querySelectorAll('.chat-log .chat-msg').length === 120`, '边界处会话首批 120 条');
    const edgeBInitial = await cdp.eval(`(() => {
      const log = document.querySelector('.chat-log');
      return {
        hasUnread: !!log.querySelector('.chat-unread'),
        hasMark: !!log.querySelector('[data-id="dev-old-002-m2"]'),
        top: log.scrollTop,
      };
    })()`);
    assert(edgeBInitial.hasUnread && edgeBInitial.hasMark, '历史窗口起点处的第一条未读已在渲染窗口内', JSON.stringify(edgeBInitial));
    await cdp.click('.chat-unread-jump');
    await sleep(250);
    const edgeB = await cdp.eval(`(() => {
      const log = document.querySelector('.chat-log');
      const ids = [...log.querySelectorAll('[data-id]')].map((n) => n.dataset.id);
      return {
        count: ids.length,
        first: ids[0] ?? '',
        top: log.scrollTop,
        unreadText: log.querySelector('.chat-unread')?.textContent ?? '',
      };
    })()`);
    assert(
      edgeB.count === 120 &&
        edgeB.first === 'dev-old-002-m2' &&
        edgeB.top < edgeBInitial.top - 20 &&
        edgeB.unreadText.includes('120'),
      '历史窗口边界处跳转无需换窗并停在第一条未读',
      JSON.stringify({ before: edgeBInitial.top, after: edgeB }),
    );
    const edgeBView = await chatViewportInfo(cdp, '.chat-log .chat-unread');
    assert(edgeBView?.fullyVisible, '历史窗口边界处跳转后未读分隔线进入可视区域', JSON.stringify(edgeBView));
    await cdp.click('.ua-iconbtn[aria-label="返回会话列表"]');
    await cdp.waitFor(`document.querySelectorAll('.ua-convo').length >= 2`, '返回会话列表（窗口边界处）');

    // 短会话：内容不足一屏，第一条未读分隔线本来就在屏幕里 —— 不显示「跳到第一条未读」入口，
    // 保持吸底且不出现「回到最新消息」。
    await clickConvoByTitle(cdp, 'Window-C');
    await cdp.waitFor(`document.querySelectorAll('.chat-log .chat-msg').length === 3`, '短会话渲染 3 条消息');
    await sleep(200);
    const shortInfo = await cdp.eval(`(() => {
      const log = document.querySelector('.chat-log');
      const latest = document.querySelector('.chat-to-latest');
      const mark = log.querySelector('.chat-unread');
      let unreadVisible = false;
      if (mark) {
        const r = mark.getBoundingClientRect();
        const s = log.getBoundingClientRect();
        unreadVisible = r.top >= s.top - 2 && r.bottom <= s.bottom + 2;
      }
      return {
        top: log.scrollTop,
        max: log.scrollHeight - log.clientHeight,
        jump: !!document.querySelector('.chat-unread-jump'),
        bar: !!document.querySelector('.chat-unread-bar'),
        unreadVisible,
        latestShown: latest?.classList.contains('show') ?? false,
        latestHidden: latest?.getAttribute('aria-hidden') ?? '',
      };
    })()`);
    assert(
      shortInfo.top === 0 &&
        shortInfo.max === 0 &&
        !shortInfo.jump &&
        !shortInfo.bar &&
        shortInfo.unreadVisible &&
        !shortInfo.latestShown &&
        shortInfo.latestHidden === 'true',
      '短会话第一条未读已在屏幕内：不显示跳到第一条未读入口且保持吸底',
      JSON.stringify(shortInfo),
    );

    // IME 组合期间回车不得发送消息（输入区有内容时验证保护生效）。
    await cdp.eval(`(() => {
      const el = document.querySelector('.chat-input');
      el.focus();
      el.textContent = '组合输入';
      el.dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'insertText', data: '组合输入' }));
    })()`);
    await sleep(120);
    const composeBefore = await cdp.eval(`(window.__MOCK_CALLS__ || []).filter((c) => c.cmd === 'chat_send').length`);
    await cdp.eval(`(() => {
      const el = document.querySelector('.chat-input');
      el.focus();
      const ev = new KeyboardEvent('keydown', {
        key: 'Enter',
        code: 'Enter',
        bubbles: true,
        cancelable: true,
        isComposing: true,
      });
      el.dispatchEvent(ev);
    })()`);
    await sleep(150);
    const composeAfter = await cdp.eval(`({
      calls: (window.__MOCK_CALLS__ || []).filter((c) => c.cmd === 'chat_send').length,
      text: document.querySelector('.chat-input')?.innerText?.trim() ?? '',
    })`);
    assert(
      composeAfter.calls === composeBefore && composeAfter.text.includes('组合输入'),
      'IME 组合期间回车不发送消息',
      JSON.stringify(composeAfter),
    );
    await cdp.eval(`(() => {
      const el = document.querySelector('.chat-input');
      el.textContent = '';
      el.dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'deleteContentBackward' }));
    })()`);
    await cdp.click('.ua-iconbtn[aria-label="返回会话列表"]');
    await cdp.waitFor(`document.querySelectorAll('.ua-convo').length >= 2`, '返回会话列表（短会话）');

    // 文件选择框与 Ctrl+K：模态层打开时不得叠加全局搜索。
    await clickConvoByTitle(cdp, 'Alice-PC');
    await cdp.waitFor(`document.querySelectorAll('.chat-log .chat-msg').length === 120`, '重新打开 Alice 会话');
    await cdp.click('.chat-plus');
    await cdp.waitFor(`!!document.querySelector('.attach-menu')`, '发送方式菜单');
    await clickByText(cdp, '.attach-cell', '文件与文件夹');
    await cdp.waitFor(`!!document.querySelector('.picker-layer.open .picker')`, '文件选择框打开');
    const pickerInfo = await cdp.eval(`({
      title: document.querySelector('.picker-layer .picker h3')?.textContent ?? '',
      rows: document.querySelectorAll('.picker-layer .picker-row').length,
    })`);
    assert(
      pickerInfo.title.includes('发送到') && pickerInfo.rows >= 1,
      '文件选择框列出本机驱动器',
      JSON.stringify(pickerInfo),
    );
    await cdp.pressKey('k', { ctrl: true, code: 'KeyK', vk: 75 });
    await sleep(200);
    const pickerCtrlK = await cdp.eval(`({
      picker: !!document.querySelector('.picker-layer.open'),
      search: !!document.querySelector('#convoSearchRow') || !!document.querySelector('.chat-search-dialog'),
      chat: !!document.querySelector('.chat-log'),
      list: document.querySelectorAll('.ua-convo').length,
    })`);
    assert(
      pickerCtrlK.picker && !pickerCtrlK.search && pickerCtrlK.chat && pickerCtrlK.list === 0,
      '文件选择框打开时 Ctrl+K 不叠加全局搜索也不退出会话',
      JSON.stringify(pickerCtrlK),
    );
    await cdp.click('#pickerCloseBtn');
    await cdp.waitFor(`!document.querySelector('.picker-layer')`, '关闭文件选择框');
    await cdp.click('.ua-iconbtn[aria-label="返回会话列表"]');
    await cdp.waitFor(`document.querySelectorAll('.ua-convo').length >= 2`, '返回会话列表（文件选择框）');

    // 会话页行内全局搜索：覆盖层展开无重排、结果 / 筛选 / 拼音 / 分页 / 跳转 / Esc / ✕ / 失焦。
    await exerciseConvoSearchInline(cdp, {
      prefix: '桌面 488 会话页',
      mobile: false,
      rowId: 'convoSearchRow',
      resultsId: 'convoSearchResults',
      toggleSel: '.ua-convos-head .ua-dev-search-btn',
      listRowSel: '.ua-convo',
      titleSel: '.ua-convos-head .ua-title-text',
      countSel: '.ua-convos-head .num',
      titleTextSel: '.ua-title',
      chatLogSel: '.chat-log',
      backSel: '.ua-iconbtn[aria-label="返回会话列表"]',
    });

    // IME 组合期间 Ctrl+K 不打开行内搜索。
    await cdp.eval(`(() => {
      const ev = new KeyboardEvent('keydown', {
        key: 'k',
        code: 'KeyK',
        ctrlKey: true,
        bubbles: true,
        cancelable: true,
        isComposing: true,
      });
      document.dispatchEvent(ev);
    })()`);
    await sleep(150);
    const imeCtrlK = await cdp.eval(`({
      row: !!document.querySelector('#convoSearchRow'),
      dialog: !!document.querySelector('.chat-search-dialog'),
    })`);
    assert(!imeCtrlK.row && !imeCtrlK.dialog, 'IME 组合期间 Ctrl+K 不触发全局搜索', JSON.stringify(imeCtrlK));

    // Ctrl+K 在会话列表页直接展开并聚焦行内搜索。
    await cdp.pressKey('k', { ctrl: true, code: 'KeyK', vk: 75 });
    await cdp.waitFor(
      `!!document.querySelector('#convoSearchRow .ua-dev-search-input') && document.activeElement === document.querySelector('#convoSearchRow .ua-dev-search-input')`,
      'Ctrl+K 在会话列表展开行内搜索并聚焦',
    );
    const ctrlKList = await cdp.eval(`({
      row: !!document.querySelector('#convoSearchRow'),
      focused: document.activeElement === document.querySelector('#convoSearchRow .ua-dev-search-input'),
      dialog: !!document.querySelector('.chat-search-dialog'),
      sheet: !!document.querySelector('.sheet'),
      list: document.querySelectorAll('.ua-convo').length,
    })`);
    assert(
      ctrlKList.row && ctrlKList.focused && !ctrlKList.dialog && !ctrlKList.sheet && ctrlKList.list >= 2,
      'Ctrl+K 展开会话页行内搜索并保留空 query 列表',
      JSON.stringify(ctrlKList),
    );
    await cdp.pressKey('Escape');
    await cdp.waitFor(
      `!document.querySelector('#convoSearchRow') && document.activeElement === document.querySelector('.ua-convos-head .ua-dev-search-btn')`,
      'Ctrl+K 行内搜索 Esc 收起还焦点',
    );

    // Ctrl+K 在聊天会话中：先退回会话列表再展开行内搜索。
    await clickConvoByTitle(cdp, 'Alice-PC');
    await cdp.waitFor(`document.querySelectorAll('.chat-log .chat-msg').length === 120`, 'Ctrl+K 测试打开 Alice 会话');
    await cdp.pressKey('k', { ctrl: true, code: 'KeyK', vk: 75 });
    await cdp.waitFor(
      `!document.querySelector('.chat-log') && document.querySelectorAll('.ua-convo').length >= 2 && document.activeElement === document.querySelector('#convoSearchRow .ua-dev-search-input')`,
      '聊天中 Ctrl+K 退回会话列表并展开行内搜索',
    );
    const ctrlKChat = await cdp.eval(`({
      focused: document.activeElement === document.querySelector('#convoSearchRow .ua-dev-search-input'),
      dialog: !!document.querySelector('.chat-search-dialog'),
      list: document.querySelectorAll('.ua-convo').length,
    })`);
    assert(
      ctrlKChat.focused && !ctrlKChat.dialog && ctrlKChat.list >= 2,
      '聊天中 Ctrl+K 退出会话并聚焦行内搜索',
      JSON.stringify(ctrlKChat),
    );
    await cdp.pressKey('Escape');
    await cdp.waitFor(
      `!document.querySelector('#convoSearchRow') && document.activeElement === document.querySelector('.ua-convos-head .ua-dev-search-btn')`,
      '聊天 Ctrl+K 行内搜索 Esc 收起',
    );

    // Ctrl+K 在其它页签：切回「会话」页签并展开行内搜索。
    for (const tabCase of [
      { index: 1, label: '文件页', ready: `!!document.querySelector('.ua-segbar')` },
      { index: 2, label: '设备页', ready: `!!document.querySelector('.ua-device-list')` },
      { index: 3, label: '设置页', ready: `!!document.querySelector('.ua-main.is-settings')` },
    ]) {
      await cdp.click('.ua-tab', tabCase.index);
      await cdp.waitFor(tabCase.ready, `Ctrl+K 切换前：${tabCase.label}`);
      await cdp.pressKey('k', { ctrl: true, code: 'KeyK', vk: 75 });
      await cdp.waitFor(
        `document.querySelector('.ua-tab.active')?.textContent?.includes('会话') && document.activeElement === document.querySelector('#convoSearchRow .ua-dev-search-input')`,
        `${tabCase.label}按 Ctrl+K 切到会话页并展开行内搜索`,
      );
      const tabCtrlK = await cdp.eval(`({
        active: document.querySelector('.ua-tab.active')?.textContent?.trim() ?? '',
        focused: document.activeElement === document.querySelector('#convoSearchRow .ua-dev-search-input'),
        list: document.querySelectorAll('.ua-convo').length,
        dialog: !!document.querySelector('.chat-search-dialog'),
      })`);
      assert(
        tabCtrlK.active.includes('会话') && tabCtrlK.focused && tabCtrlK.list >= 2 && !tabCtrlK.dialog,
        `${tabCase.label}按 Ctrl+K 切到「会话」页签并聚焦行内搜索`,
        JSON.stringify(tabCtrlK),
      );
      await cdp.pressKey('Escape');
      await cdp.waitFor(
        `!document.querySelector('#convoSearchRow') && document.activeElement === document.querySelector('.ua-convos-head .ua-dev-search-btn')`,
        `${tabCase.label} Ctrl+K 行内搜索 Esc 收起`,
      );
    }

    // 当前会话「查找聊天记录」仍走弹窗；弹窗打开时 Ctrl+K 只把焦点送回弹窗输入框，不叠行内搜索。
    await clickConvoByTitle(cdp, 'Alice-PC');
    await cdp.waitFor(`document.querySelectorAll('.chat-log .chat-msg').length === 120`, '当前会话搜索弹窗测试打开 Alice 会话');
    await cdp.click('.ua-iconbtn[aria-label="会话操作"]');
    await cdp.waitFor(`!!document.querySelector('.ctx')`, '当前会话操作菜单（当前会话搜索）');
    await cdp.eval(`(() => {
      const b = [...document.querySelectorAll('.ctx .ctx-item')].find((el) => el.textContent.includes('查找聊天历史记录'));
      b?.click();
    })()`);
    await cdp.waitFor(`!!document.querySelector('.chat-search-dialog #chatSearchInput')`, '当前会话查找聊天记录弹窗');
    await cdp.eval(`document.querySelector('.chat-search-dialog #chatSearchInput')?.blur()`);
    await cdp.pressKey('k', { ctrl: true, code: 'KeyK', vk: 75 });
    await sleep(150);
    const singleDialogCtrlK = await cdp.eval(`({
      dialog: !!document.querySelector('.chat-search-dialog'),
      focused: document.activeElement === document.querySelector('.chat-search-dialog #chatSearchInput'),
      row: !!document.querySelector('#convoSearchRow'),
      chat: !!document.querySelector('.chat-log'),
    })`);
    assert(
      singleDialogCtrlK.dialog && singleDialogCtrlK.focused && !singleDialogCtrlK.row && singleDialogCtrlK.chat,
      '当前会话搜索弹窗打开时 Ctrl+K 聚焦弹窗输入框且不叠行内搜索',
      JSON.stringify(singleDialogCtrlK),
    );
    await cdp.pressKey('Escape');
    await cdp.waitFor(`!document.querySelector('.chat-search-dialog')`, 'Esc 关闭当前会话搜索弹窗');
    await cdp.click('.ua-iconbtn[aria-label="返回会话列表"]');
    await cdp.waitFor(`document.querySelectorAll('.ua-convo').length >= 2`, '返回会话列表（当前会话搜索弹窗后）');

    // Ctrl+K 打开行内搜索 → 图片结果跳转；大图查看层打开时 Ctrl+K 不叠加。
    await cdp.pressKey('k', { ctrl: true, code: 'KeyK', vk: 75 });
    await cdp.waitFor(`!!document.querySelector('#convoSearchRow .ua-dev-search-input')`, 'Ctrl+K 展开行内搜索（图片消息）');
    await cdp.typeInto('#convoSearchRow .ua-dev-search-input', '示例图片');
    await cdp.waitFor(`document.querySelectorAll('#convoSearchResults .cs-row').length === 1`, '图片消息搜索结果');
    await cdp.click('#convoSearchResults .cs-row');
    await cdp.waitFor(`!document.querySelector('#convoSearchRow')`, '点击图片结果收起行内搜索');
    await cdp.waitFor(`document.querySelector('.ua-title')?.textContent?.includes('Alice-PC')`, '点击图片结果打开 Alice 会话');
    await cdp.waitFor(`!!document.querySelector('.chat-log [data-id="a-img"].jump')`, '图片消息定位高亮');
    await cdp.waitFor(
      `!!document.querySelector('.chat-msg[data-id="a-img"] .ip-thumb, .chat-msg[data-id="a-img"] .ip-placeholder')`,
      '图片消息预览就绪',
    );
    await cdp.click('.chat-msg[data-id="a-img"] .ip-thumb, .chat-msg[data-id="a-img"] .ip-placeholder');
    await cdp.waitFor(`!!document.querySelector('.iv-layer')`, '大图查看层打开');
    const viewerLabel = await cdp.eval(`document.querySelector('.iv-layer')?.getAttribute('aria-label') ?? ''`);
    assert(viewerLabel.includes('示例图片.png'), '大图查看层显示目标图片', viewerLabel);
    await cdp.pressKey('k', { ctrl: true, code: 'KeyK', vk: 75 });
    await sleep(200);
    const viewerCtrlK = await cdp.eval(`({
      viewer: !!document.querySelector('.iv-layer'),
      row: !!document.querySelector('#convoSearchRow'),
      dialog: !!document.querySelector('.chat-search-dialog'),
      list: document.querySelectorAll('.ua-convo').length,
    })`);
    assert(
      viewerCtrlK.viewer && !viewerCtrlK.row && !viewerCtrlK.dialog && viewerCtrlK.list === 0,
      '大图查看层打开时 Ctrl+K 不叠加全局搜索',
      JSON.stringify(viewerCtrlK),
    );
    await clickByText(cdp, '.iv-bar .iv-btn', '关闭');
    await cdp.waitFor(`!document.querySelector('.iv-layer')`, '关闭大图查看层');
    await cdp.click('.ua-iconbtn[aria-label="返回会话列表"]');
    await cdp.waitFor(`document.querySelectorAll('.ua-convo').length >= 2`, '返回会话列表（大图查看后）');

    // 会话列表右键菜单。
    const convoRect = await cdp.eval(`(() => {
      const r = document.querySelector('.ua-convo').getBoundingClientRect();
      return { x: r.left + r.width / 2, y: r.top + r.height / 2 };
    })()`);
    await cdp.mouseClickAt(convoRect.x, convoRect.y, 'right');
    await cdp.waitFor(`!!document.querySelector('.ctx')`, '会话列表右键菜单');
    const convoMenu = await cdp.eval(`document.querySelector('.ctx').innerText`);
    assert(
      convoMenu.includes('查找聊天历史记录') && convoMenu.includes('修改备注') && convoMenu.includes('清空聊天记录'),
      '会话列表右键菜单项完整',
      convoMenu,
    );
    await cdp.pressKey('Escape', { code: 'Escape', vk: 27 });
    await sleep(200);
    assert(cdp.errors.length === 0, '桌面流程无未捕获异常', cdp.errors.join('; '));
    assert(cdp.consoleErrors.length === 0, '桌面流程无 console.error', cdp.consoleErrors.join('; '));
  } catch (err) {
    await logScenarioDiagnostics(cdp);
    throw err;
  } finally {
    await cdp.close();
  }
}

/** 设置页语言切换（11 种语言）与共享项回收站弹窗：真实浏览器渲染无运行时错误。 */
async function scenarioShareTrashAndLanguage(browser, url) {
  console.log('\n--- 语言切换与共享项回收站弹窗（桌面 488px）---');
  const trashEntry = {
    id: 'trash-smoke-1',
    shareId: 'share-docs',
    shareName: '项目文档',
    shareRoot: 'C:\\Work\\项目文档',
    relPath: '旧版本.txt',
    isDir: false,
    size: 2048,
    fileCount: 0,
    op: 'overwrite',
    source: 'local',
    actorId: 'me',
    actorName: '',
    createdAt: Date.now() - 60_000,
    originalMtime: null,
    shareExists: true,
    shareAvailable: true,
    targetExists: false,
    payloadPath: 'C:\\trash\\trash-smoke-1',
  };
  const { cdp } = await openPage(browser, url, 'desktop', 488, 660, { trashEntries: [trashEntry] });
  try {
    await cdp.click('.orb');
    await cdp.waitFor(`document.querySelector('.orb-stage')?.classList.contains('open')`, '主面板展开');
    await cdp.click('.ua-tab', 3);
    await cdp.waitFor(`!!document.querySelector('.ua-main.is-settings') && !!document.querySelector('#language')`, '设置页与语言选择器');
    const initialLang = await cdp.eval(`({
      label: document.querySelector('#language')?.getAttribute('aria-label') ?? '',
      lang: document.documentElement.lang,
    })`);
    assert(
      initialLang.lang === 'zh-CN' && initialLang.label.includes('简体中文'),
      '默认界面语言为简体中文',
      JSON.stringify(initialLang),
    );

    await cdp.click('#language');
    await cdp.waitFor(`document.querySelectorAll('.lang-menu .lang-option').length === 11`, '语言菜单 11 项');
    const labels = await cdp.eval(
      `[...document.querySelectorAll('.lang-menu .lang-option')].map((el) => el.textContent.trim())`,
    );
    assert(
      JSON.stringify(labels) ===
        JSON.stringify([
          'English',
          '简体中文',
          '繁體中文',
          '日本語',
          '한국어',
          'Deutsch',
          'Français',
          'Español',
          'Português (Brasil)',
          'Русский',
          'Italiano',
        ]),
      '语言菜单按顺序列出 11 种语言',
      JSON.stringify(labels),
    );
    await cdp.click('.lang-menu .lang-option', 3);
    await cdp.waitFor(
      `document.documentElement.lang === 'ja' && document.querySelector('.ua-tab.active')?.textContent?.trim() === '設定'`,
      '界面切换为日本語',
    );
    const jaHead = await cdp.eval(`document.querySelector('.ua-main.is-settings .ua-set-head')?.textContent?.trim() ?? ''`);
    assert(jaHead === '言語', '切换日语后设置栏目文案同步', jaHead);

    await clickByText(cdp, '.ua-main.is-settings .btn', 'すべて表示…');
    await cdp.waitFor(`!!document.querySelector('#shareTrashDialog .trash-row')`, '回收站弹窗条目');
    const trash = await cdp.eval(`({
      title: document.querySelector('#shareTrashTitle')?.textContent?.trim() ?? '',
      name: document.querySelector('#shareTrashDialog .trash-name')?.textContent?.trim() ?? '',
      meta: document.querySelector('#shareTrashDialog .trash-meta')?.textContent?.trim() ?? '',
      rows: document.querySelectorAll('#shareTrashDialog .trash-row').length,
      actions: [...document.querySelectorAll('#shareTrashDialog .trash-actions .btn')].map((el) => el.textContent.trim()),
    })`);
    assert(
      trash.title === '共有アイテムのごみ箱' && trash.rows === 1 && trash.name === '旧版本.txt',
      '回收站弹窗显示快照条目',
      JSON.stringify(trash),
    );
    assert(
      trash.meta.includes('上書き済み') && trash.actions.includes('復元') && trash.actions.includes('別名で保存…'),
      '回收站弹窗文案随界面语言切换',
      JSON.stringify(trash),
    );
    await cdp.click('#shareTrashDialog .dialog-close');
    await cdp.waitFor(`!document.querySelector('#shareTrashDialog')`, '关闭回收站弹窗');

    await cdp.click('#language');
    await cdp.waitFor(`document.querySelectorAll('.lang-menu .lang-option').length === 11`, '语言菜单再次展开');
    await cdp.click('.lang-menu .lang-option', 0);
    await cdp.waitFor(
      `document.documentElement.lang === 'en' && document.querySelector('.ua-tab.active')?.textContent?.trim() === 'Settings'`,
      '界面切换为 English',
    );
    const langCalls = await cdp.eval(
      `(window.__MOCK_CALLS__ || []).filter((c) => c.cmd === 'set_language').map((c) => c.args?.preference)`,
    );
    assert(
      JSON.stringify(langCalls) === JSON.stringify(['ja', 'en']),
      '语言切换调用后端 set_language',
      JSON.stringify(langCalls),
    );
    assert(cdp.errors.length === 0, '语言切换与回收站弹窗无未捕获异常', cdp.errors.join('; '));
    assert(cdp.consoleErrors.length === 0, '语言切换与回收站弹窗无 console.error', cdp.consoleErrors.join('; '));
  } catch (err) {
    await logScenarioDiagnostics(cdp);
    throw err;
  } finally {
    await cdp.close();
  }
}

async function scenarioMobile(browser, url, width, height, { exerciseInvite = false } = {}) {
  console.log(`\n--- 移动 ${width}px ---`);
  const { cdp } = await openPage(browser, url, 'mobile', width, height);
  try {
    await cdp.waitFor(`document.querySelectorAll('.convo').length >= 2`, '移动会话列表');
    const listText = await cdp.eval(`document.querySelector('.app').innerText`);
    assert(listText.includes('Alice-PC') && listText.includes('Bob-Phone'), `移动 ${width}px 会话列表显示两台设备`);
    const overflow = await cdp.eval(`document.documentElement.scrollWidth - window.innerWidth`);
    assert(overflow <= 1, `移动 ${width}px 无横向溢出`, `scrollWidth 超出 ${overflow}px`);

    const mobileEntry = await cdp.eval(`(() => {
      ${INK_CENTER_HELPER}
      const body = document.querySelector('.body');
      const head = [...body.querySelectorAll('.sec-label')].find((el) =>
        el.querySelector('.sec-title')?.textContent?.includes('最近会话'),
      );
      const group = head?.querySelector('.sec-title');
      const title = group?.querySelector('span:first-child');
      const toggle = group?.querySelector('.dev-search-btn');
      const icon = toggle?.querySelector('.ic');
      const count = head?.querySelector('.num');
      const ts = toggle ? getComputedStyle(toggle) : null;
      const before = toggle ? getComputedStyle(toggle, '::before') : null;
      const host = document.querySelector('.app');
      const rawU = host ? parseFloat(getComputedStyle(host).getPropertyValue('--u')) : NaN;
      const rect = (el) => (el ? el.getBoundingClientRect() : null);
      const center = (r) => (r ? r.top + r.height / 2 : null);
      const tr = rect(toggle);
      const ir = rect(icon);
      const tir = rect(title);
      const cr = rect(count);
      const hr = rect(head);
      const inkCenter = inkCenterOf(title);
      const visibleSearchControls = [...body.querySelectorAll('.chat-history-entry, .dev-search-btn, input[type="search"]')].filter(
        (el) => el.getClientRects().length > 0,
      );
      return {
        rawU: Number.isFinite(rawU) && rawU > 0 ? rawU : 1,
        topBars: body.querySelectorAll('.chat-history-entry').length,
        inputs: body.querySelectorAll('input[type="search"]').length,
        visibleSearchControls: visibleSearchControls.length,
        toggleCount: head ? head.querySelectorAll('.dev-search-btn').length : 0,
        aria: toggle?.getAttribute('aria-label') ?? '',
        titleAttr: toggle?.getAttribute('title') ?? '',
        count: count?.textContent?.trim() ?? '',
        inTitleGroup: !!group && !!toggle && !!title && group.contains(toggle) && group.contains(title),
        toggleSize: tr ? { w: tr.width, h: tr.height } : null,
        iconSize: ir ? { w: ir.width, h: ir.height } : null,
        style: ts ? {
          bg: ts.backgroundColor,
          borderWidth: ts.borderTopWidth,
          borderStyle: ts.borderTopStyle,
          color: ts.color,
        } : null,
        titleColor: title ? getComputedStyle(title).color : '',
        hit: before && tr ? {
          w: tr.width + Math.abs(parseFloat(before.left)) + Math.abs(parseFloat(before.right)),
          h: tr.height + Math.abs(parseFloat(before.top)) + Math.abs(parseFloat(before.bottom)),
        } : null,
        titleDelta: tr && tir ? Math.abs(center(tr) - center(tir)) : null,
        inkDelta: ir && inkCenter !== null ? Math.abs(center(ir) - inkCenter) : null,
        gap: tr && tir ? tr.left - tir.right : null,
        countGap: hr && cr ? hr.right - cr.right : null,
        overflow: document.documentElement.scrollWidth - window.innerWidth,
      };
    })()`);
    const mobileScale = mobileEntry.rawU;
    assert(
      mobileEntry.topBars === 0 && mobileEntry.inputs === 0 &&
        mobileEntry.visibleSearchControls === 1 && mobileEntry.toggleCount === 1 &&
        mobileEntry.overflow <= 1,
      `移动 ${width}px 会话页无顶部搜索条，只在「最近会话」标题右侧有单搜索图标且无横向溢出`,
      JSON.stringify(mobileEntry),
    );
    assert(
      mobileEntry.aria.includes('搜索会话或聊天记录') &&
        mobileEntry.titleAttr.includes('搜索会话或聊天记录'),
      `移动 ${width}px 会话页搜索图标可访问（aria-label / title）`,
      JSON.stringify({ aria: mobileEntry.aria, title: mobileEntry.titleAttr }),
    );
    assert(
      mobileEntry.toggleSize &&
        mobileEntry.toggleSize.w >= 24 * mobileScale - 0.6 &&
        mobileEntry.toggleSize.w <= 26 * mobileScale + 0.6 &&
        mobileEntry.toggleSize.h >= 24 * mobileScale - 0.6 &&
        mobileEntry.toggleSize.h <= 26 * mobileScale + 0.6 &&
        mobileEntry.iconSize &&
        mobileEntry.iconSize.w >= 13 * mobileScale - 0.6 &&
        mobileEntry.iconSize.w <= 14 * mobileScale + 0.6 &&
        mobileEntry.iconSize.h >= 13 * mobileScale - 0.6 &&
        mobileEntry.iconSize.h <= 14 * mobileScale + 0.6 &&
        mobileEntry.hit &&
        mobileEntry.hit.w >= 40 * mobileScale - 0.6 &&
        mobileEntry.hit.h >= 40 * mobileScale - 0.6 &&
        mobileEntry.style &&
        mobileEntry.style.bg === 'rgba(0, 0, 0, 0)' &&
        mobileEntry.style.borderWidth === '0px' && mobileEntry.style.borderStyle === 'none' &&
        mobileEntry.style.color === mobileEntry.titleColor,
      `移动 ${width}px 会话页标题搜索图标 24–26u / 图标 13–14u、默认透明无边框、触达区域 ≥40u`,
      JSON.stringify({ u: mobileScale, toggleSize: mobileEntry.toggleSize, iconSize: mobileEntry.iconSize, hit: mobileEntry.hit, style: mobileEntry.style }),
    );
    assert(
      mobileEntry.inTitleGroup &&
        mobileEntry.titleDelta !== null && mobileEntry.titleDelta <= 1 &&
        mobileEntry.inkDelta !== null && mobileEntry.inkDelta <= 1 &&
        mobileEntry.gap !== null &&
        mobileEntry.gap >= 6 * mobileScale - 0.6 &&
        mobileEntry.gap <= 6 * mobileScale + 0.6 &&
        mobileEntry.countGap !== null &&
        Math.abs(mobileEntry.countGap - 2 * mobileScale) <= 0.6,
      `移动 ${width}px 最近会话标题行图标紧邻文字、墨迹中心对齐、计数在右`,
      JSON.stringify({
        inTitleGroup: mobileEntry.inTitleGroup,
        titleDelta: mobileEntry.titleDelta,
        inkDelta: mobileEntry.inkDelta,
        gap: mobileEntry.gap,
        countGap: mobileEntry.countGap,
      }),
    );
    assert(
      mobileEntry.count.includes('个会话') && !mobileEntry.count.includes('匹配'),
      `移动 ${width}px 最近会话只显示会话总数`,
      mobileEntry.count,
    );

    // 会话页行内全局搜索（不再出现全局搜索底板）：覆盖层、结果、筛选、分页、跳转、Esc / ✕ / 失焦。
    await exerciseConvoSearchInline(cdp, {
      prefix: `移动 ${width}px 会话页`,
      mobile: true,
      rowId: 'mobileConvoSearchRow',
      resultsId: 'mobileConvoSearchResults',
      toggleSel: '.body .sec-title .dev-search-btn',
      listRowSel: '.convo',
      titleSel: '.body .sec-title > span:first-child',
      countSel: '.body .sec-label .num',
      titleTextSel: '.ab-title',
      chatLogSel: '.chatlog',
      backSel: 'button.icon-btn[aria-label="返回会话列表"]',
    });
    // 行内全局搜索入口不打开任何底板（原 chatSearch 底板入口已移除）。
    await cdp.click('.body .sec-title .dev-search-btn');
    await cdp.waitFor(
      `!!document.querySelector('#mobileConvoSearchRow .dev-search-input') && document.activeElement === document.querySelector('#mobileConvoSearchRow .dev-search-input')`,
      `移动 ${width}px 行内搜索展开（底板移除验证）`,
    );
    const noGlobalSheet = await cdp.eval(`({
      sheet: !!document.querySelector('.sheet'),
      sheetSearch: !!document.querySelector('.sheet #chatSearchInput'),
      row: !!document.querySelector('#mobileConvoSearchRow'),
      results: !!document.querySelector('#mobileConvoSearchResults'),
    })`);
    assert(
      !noGlobalSheet.sheet && !noGlobalSheet.sheetSearch && noGlobalSheet.row && noGlobalSheet.results,
      `移动 ${width}px 全局搜索不再出现底板（行内展开且内嵌结果区）`,
      JSON.stringify(noGlobalSheet),
    );
    await cdp.pressKey('Escape');
    await cdp.waitFor(`!document.querySelector('#mobileConvoSearchRow')`, `移动 ${width}px 行内搜索 Esc 收起（底板移除验证）`);
    const overflowAfterConvo = await cdp.eval(`document.documentElement.scrollWidth - window.innerWidth`);
    assert(
      overflowAfterConvo <= 1,
      `移动 ${width}px 会话结果跳转返回后无横向溢出`,
      `scrollWidth 超出 ${overflowAfterConvo}px`,
    );

    // 长按会话行打开会话菜单（真指针按住 650ms）。
    const rowRect = await cdp.eval(`(() => {
      const r = document.querySelector('.convo').getBoundingClientRect();
      return { x: r.left + r.width / 2, y: r.top + r.height / 2 };
    })()`);
    await cdp.send('Input.dispatchMouseEvent', {
      type: 'mouseMoved',
      x: rowRect.x,
      y: rowRect.y,
      button: 'none',
      buttons: 0,
    });
    await cdp.send('Input.dispatchMouseEvent', {
      type: 'mousePressed',
      x: rowRect.x,
      y: rowRect.y,
      button: 'left',
      buttons: 1,
      clickCount: 1,
    });
    await sleep(700);
    await cdp.send('Input.dispatchMouseEvent', {
      type: 'mouseReleased',
      x: rowRect.x,
      y: rowRect.y,
      button: 'left',
      buttons: 0,
      clickCount: 1,
    });
    await cdp.waitFor(`!!document.querySelector('.sheet')`, '移动长按会话菜单');
    const longPressText = await cdp.eval(`document.querySelector('.sheet').innerText`);
    assert(
      longPressText.includes('修改备注') && longPressText.includes('清空聊天记录'),
      `移动 ${width}px 长按会话行弹出会话菜单`,
      longPressText,
    );
    await cdp.click('.sheet button[aria-label="关闭"]');
    await cdp.waitFor(`!document.querySelector('.sheet')`, '关闭长按会话菜单');
    // 长按后的 500ms 内那一次 click 会被 `consumed()` 吞掉，等它过去再点会话行。
    await sleep(550);

    // 打开会话：首批 120 条；未读落底、跳到第一条未读（跨窗口分隔线进入可视区域）。
    await cdp.click('.convo', 0);
    await cdp.waitFor(`document.querySelectorAll('.chatlog .msg').length === 120`, '移动会话首批 120 条');
    const chatTitle = await cdp.eval(`document.querySelector('.ab-title')?.textContent?.trim() ?? ''`);
    assert(chatTitle.includes('Alice-PC'), `移动 ${width}px 打开 Alice-PC 会话`, chatTitle);
    const mobileInitial = await cdp.eval(`(() => {
      const log = document.querySelector('.chatlog');
      return {
        count: log.querySelectorAll('.msg').length,
        last: log.innerText.includes('这是最后一条消息'),
        hasUnread: !!log.querySelector('.chat-unread'),
        hasOldTarget: !!log.querySelector('[data-id="a256"]'),
      };
    })()`);
    assert(
      mobileInitial.count === 120 && mobileInitial.last && !mobileInitial.hasUnread && !mobileInitial.hasOldTarget,
      `移动 ${width}px 首批只渲染最近 120 条且未读起点在窗口外`,
      JSON.stringify(mobileInitial),
    );
    await sleep(300);
    const before = await cdp.eval(`(() => {
      const el = document.querySelector('.chatlog');
      return { top: el.scrollTop, max: el.scrollHeight - el.clientHeight };
    })()`);
    assert(before.max > 0 && before.max - before.top <= 3, `移动 ${width}px 未读会话默认落底`, JSON.stringify(before));
    const jump = await cdp.eval(`!!document.querySelector('.chat-unread-jump')`);
    assert(jump, `移动 ${width}px 显示跳到第一条未读入口`);
    const mobileJumpBar = await cdp.eval(`(() => {
      const bar = document.querySelector('.chat-unread-bar');
      if (!bar) return null;
      const cs = getComputedStyle(bar);
      return { bg: cs.backgroundColor, borderBottom: cs.borderBottomWidth };
    })()`);
    assert(
      mobileJumpBar && mobileJumpBar.bg === 'rgba(0, 0, 0, 0)' && mobileJumpBar.borderBottom === '0px',
      `移动 ${width}px 跳到第一条未读整行透明（无白底/分隔线）`,
      JSON.stringify(mobileJumpBar),
    );
    await cdp.click('.chat-unread-jump');
    await cdp.waitFor(`!!document.querySelector('.chatlog .chat-unread')`, '移动跳到第一条未读展开跨窗口分隔线');
    await sleep(250);
    const unreadView = await chatViewportInfo(cdp, '.chatlog .chat-unread');
    assert(unreadView?.fullyVisible, `移动 ${width}px 跳到第一条未读后分隔线进入可视区域`, JSON.stringify(unreadView));
    const after = await cdp.eval(`(() => {
      const el = document.querySelector('.chatlog');
      const ids = [...el.querySelectorAll('[data-id]')].map((n) => n.dataset.id);
      return {
        top: el.scrollTop,
        count: ids.length,
        hasFirstUnread: ids.includes('a256'),
        unreadText: el.querySelector('.chat-unread')?.textContent ?? '',
      };
    })()`);
    assert(after.top < before.top - 20, `移动 ${width}px 跳到第一条未读`, JSON.stringify({ before, after }));
    assert(
      after.hasFirstUnread && after.unreadText.includes('245') && after.count <= 240,
      `移动 ${width}px 跨窗口展开第一条未读且渲染不超过 240 条`,
      JSON.stringify(after),
    );

    // 会话操作底板 → 当前会话「查找聊天记录」仍走 ChatSearchSheet 底板。
    await cdp.click('button.icon-btn[aria-label="会话操作"]');
    await cdp.waitFor(`!!document.querySelector('.sheet')`, '移动会话操作底板');
    const actionText = await cdp.eval(`document.querySelector('.sheet').innerText`);
    assert(actionText.includes('修改备注') && actionText.includes('清空聊天记录'), `移动 ${width}px 会话操作底板完整`);
    await clickByText(cdp, '.sheet .opt .on', '查找聊天历史记录');
    await cdp.waitFor(`!!document.querySelector('.sheet #chatSearchInput')`, '移动当前会话查找聊天记录底板');
    assertChatSearchInputStyle(await chatSearchInputSnapshot(cdp, '.sheet', true), {
      prefix: `移动 ${width} 单会话查找聊天记录底板`,
      mobile: true,
    });
    const singleSheet = await cdp.eval(`({
      title: document.querySelector('.sheet .sheet-title')?.textContent?.trim() ?? '',
      placeholder: document.querySelector('.sheet #chatSearchInput')?.getAttribute('placeholder') ?? '',
      scope: document.querySelector('.sheet .cs-scope')?.textContent ?? '',
      filter: document.querySelector('.sheet .cs-filter')?.textContent ?? '',
    })`);
    assert(
      singleSheet.title === '查找聊天记录' &&
        singleSheet.placeholder.includes('搜索消息、文件名或发言人') &&
        singleSheet.scope.includes('仅搜索本机保留的聊天记录') &&
        singleSheet.filter.includes('只显示文件传输记录'),
      `移动 ${width}px 当前会话查找聊天记录底板保留（标题 / 输入提示 / 范围 / 筛选）`,
      JSON.stringify(singleSheet),
    );
    await cdp.typeInto('.sheet #chatSearchInput', '报告');
    await cdp.waitFor(`document.querySelectorAll('.sheet .cs-row').length >= 2`, '移动当前会话搜索结果');
    const mobileChatClearSnap = await chatSearchInputSnapshot(cdp, '.sheet', true);
    assert(
      mobileChatClearSnap.clearSize &&
        Math.abs(mobileChatClearSnap.clearSize.w - 28 * mobileChatClearSnap.u) <= 0.8 &&
        Math.abs(mobileChatClearSnap.clearSize.h - 28 * mobileChatClearSnap.u) <= 0.8 &&
        mobileChatClearSnap.clearHit &&
        mobileChatClearSnap.clearHit.w >= 44 * mobileChatClearSnap.u - 0.8 &&
        mobileChatClearSnap.clearHit.h >= 44 * mobileChatClearSnap.u - 0.8 &&
        mobileChatClearSnap.clearTopGap !== null &&
        Math.abs(mobileChatClearSnap.clearTopGap - 2 * mobileChatClearSnap.u) <= 0.8 &&
        mobileChatClearSnap.clearBottomGap !== null &&
        Math.abs(mobileChatClearSnap.clearBottomGap - 2 * mobileChatClearSnap.u) <= 0.8 &&
        mobileChatClearSnap.clearCenterError !== null && mobileChatClearSnap.clearCenterError <= 0.5,
      `移动 ${width} 单会话查找聊天记录底板：清除 ✕ 视觉 28u 居中上下 2u、触达 ≥44u`,
      JSON.stringify({ clear: mobileChatClearSnap.clearSize, u: mobileChatClearSnap.u, topGap: mobileChatClearSnap.clearTopGap, bottomGap: mobileChatClearSnap.clearBottomGap, hit: mobileChatClearSnap.clearHit }),
    );
    await cdp.click('.sheet .cs-filter');
    await sleep(200);
    const mobileSingleFiles = await cdp.eval(`[...document.querySelectorAll('.sheet .cs-row')].map((el) => ({
      kind: el.querySelector('.cs-kind')?.textContent?.trim() ?? '',
      body: el.querySelector('.cs-body')?.textContent?.trim() ?? '',
    }))`);
    assert(
      mobileSingleFiles.length === 1 && mobileSingleFiles[0].kind === '文件' && mobileSingleFiles[0].body.includes('季度报告.pdf'),
      `移动 ${width}px 当前会话搜索文件筛选正常`,
      JSON.stringify(mobileSingleFiles),
    );
    await cdp.click('.sheet .cs-row');
    await cdp.waitFor(`!document.querySelector('.sheet')`, '移动当前会话搜索结果关闭底板');
    await cdp.waitFor(`!!document.querySelector('.chatlog [data-id="f-report"].jump')`, '移动当前会话搜索目标消息高亮');
    await sleep(100);
    const mobileSingleView = await chatViewportInfo(cdp, '.chatlog [data-id="f-report"]');
    assert(mobileSingleView?.jump && mobileSingleView.fullyVisible, `移动 ${width}px 当前会话搜索结果跳转定位`, JSON.stringify(mobileSingleView));

    const overflowChat = await cdp.eval(`document.documentElement.scrollWidth - window.innerWidth`);
    assert(overflowChat <= 1, `移动 ${width}px 会话页无横向溢出`, `scrollWidth 超出 ${overflowChat}px`);

    // 发送应用底板 AppPickerSheet：搜索框与行内/单会话搜索框同一规范（32u 高、上下 7u、8u 圆角、文字居中）。
    await cdp.click('.cplus');
    await cdp.waitFor(`!!document.querySelector('.attach-menu')`, `移动 ${width}px 发送方式菜单`);
    await clickByText(cdp, '.attach-cell', '应用');
    await cdp.waitFor(
      `!!document.querySelector('.sheet .input.app-search') && document.querySelectorAll('.sheet .frow').length >= 2`,
      `移动 ${width}px 应用选择底板`,
    );
    assertAppPickerSearchStyle(await appPickerSearchSnapshot(cdp), { prefix: `移动 ${width} 应用选择底板` });
    const appPickerPlaceholder = await cdp.eval(
      `document.querySelector('.sheet .input.app-search')?.getAttribute('placeholder') ?? ''`,
    );
    assert(
      appPickerPlaceholder === '搜索应用名或包名',
      `移动 ${width}px 应用选择底板搜索框 placeholder 正确`,
      appPickerPlaceholder,
    );
    await cdp.typeInto('.sheet .input.app-search', '计算');
    await cdp.waitFor(
      `document.querySelectorAll('.sheet .frow').length === 1 && (document.querySelector('.sheet .frow')?.textContent ?? '').includes('计算器')`,
      `移动 ${width}px 应用选择底板按名称过滤`,
    );
    await cdp.click('.sheet button[aria-label="关闭"]');
    await cdp.waitFor(`!document.querySelector('.sheet')`, `移动 ${width}px 关闭应用选择底板`);

    if (exerciseInvite) {
      // 返回列表 → 行内搜索「待接收」→ 点击结果：打开 Bob 会话并高亮 pending 邀请卡。
      await cdp.click('button.icon-btn[aria-label="返回会话列表"]');
      await cdp.waitFor(`!!document.querySelector('.body .sec-title .dev-search-btn')`, '移动返回会话列表');
      await cdp.click('.body .sec-title .dev-search-btn');
      await cdp.waitFor(
        `!!document.querySelector('#mobileConvoSearchRow .dev-search-input') && document.activeElement === document.querySelector('#mobileConvoSearchRow .dev-search-input')`,
        '移动行内全局搜索展开（待接收邀请）',
      );
      await cdp.typeInto('#mobileConvoSearchRow .dev-search-input', '待接收');
      await cdp.waitFor(`document.querySelectorAll('#mobileConvoSearchResults .cs-row').length === 1`, '移动待接收邀请搜索结果');
      const inviteRow = await cdp.eval(`(() => {
        const el = document.querySelector('#mobileConvoSearchResults .cs-row');
        return {
          body: el?.querySelector('.cs-body')?.textContent?.trim() ?? '',
          who: el?.querySelector('.cs-who')?.textContent?.trim() ?? '',
        };
      })()`);
      assert(
        inviteRow.body.includes('待接收邀请.txt') && inviteRow.who.includes('Bob-Phone'),
        `移动 ${width}px 搜索命中 Bob-Phone 的待接收邀请`,
        JSON.stringify(inviteRow),
      );
      await cdp.click('#mobileConvoSearchResults .cs-row');
      await cdp.waitFor(`!document.querySelector('#mobileConvoSearchRow')`, '点击移动搜索结果收起行内搜索');
      await cdp.waitFor(`document.querySelector('.ab-title')?.textContent?.includes('Bob-Phone')`, '点击移动搜索结果打开 Bob 会话');
      await cdp.waitFor(`!!document.querySelector('.chatlog [data-id="invite:inv-pending"].jump')`, '移动 pending 邀请高亮');
      await sleep(100);
      const inviteView = await chatViewportInfo(cdp, '.chatlog [data-id="invite:inv-pending"]');
      assert(inviteView?.jump && inviteView.fullyVisible, `移动 ${width}px pending 邀请结果进入可视区域并高亮`, JSON.stringify(inviteView));
      const inviteText = await cdp.eval(`document.querySelector('.chatlog [data-id="invite:inv-pending"]')?.innerText ?? ''`);
      assert(inviteText.includes('待接收邀请.txt'), `移动 ${width}px 高亮元素是待接收邀请卡`, inviteText);
      const markCalls = await cdp.eval(`(window.__MOCK_CALLS__ || []).filter((c) => c.cmd === 'chat_mark_read').map((c) => c.args)`);
      assert(
        markCalls.some((args) => JSON.stringify(args?.peerIds) === JSON.stringify(['dev-b'])) &&
          markCalls.every((args) => Array.isArray(args?.peerIds) && args.peerIds.length === 1),
        `移动 ${width}px chat_mark_read 按会话键记录且参数正确`,
        JSON.stringify(markCalls),
      );
      const overflowBob = await cdp.eval(`document.documentElement.scrollWidth - window.innerWidth`);
      assert(overflowBob <= 1, `移动 ${width}px Bob 会话页无横向溢出`, `scrollWidth 超出 ${overflowBob}px`);
    }

    assert(cdp.errors.length === 0, `移动 ${width}px 流程无未捕获异常`, cdp.errors.join('; '));
    assert(cdp.consoleErrors.length === 0, `移动 ${width}px 流程无 console.error`, cdp.consoleErrors.join('; '));
  } catch (err) {
    await logScenarioDiagnostics(cdp);
    throw err;
  } finally {
    await cdp.close();
  }
}

async function scenarioConvoSearchInvitesAndEmpty(browser, url) {
  console.log('\n--- 桌面会话页行内搜索：群邀请位置与空会话 ---');
  {
    const { cdp } = await openPage(browser, url, 'desktop', 488, 660, {
      pendingGroups: CONVO_SEARCH_INVITE_FIXTURE,
    });
    try {
      await cdp.click('.orb');
      await cdp.waitFor(`document.querySelector('.orb-stage')?.classList.contains('open')`, '群邀请场景：面板展开');
      await cdp.waitFor(`!!document.querySelector('.g-invite-card') && document.querySelectorAll('.ua-convo').length >= 2`, '群邀请场景：邀请卡与会话列表');
      const snap = () => cdp.eval(`(() => {
        const invite = document.querySelector('.g-invite-card');
        const first = document.querySelector('.ua-convo');
        const head = document.querySelector('.ua-convos-head');
        const count = head?.querySelector('.num');
        const r = (el) => (el ? el.getBoundingClientRect() : null);
        const ir = r(invite);
        const fr = r(first);
        const hr = r(head);
        return {
          inviteTop: ir ? ir.top : null,
          inviteHeight: ir ? ir.height : null,
          firstTop: fr ? fr.top : null,
          headTop: hr ? hr.top : null,
          headHeight: hr ? hr.height : null,
          count: count?.textContent?.trim() ?? '',
          invites: document.querySelectorAll('.g-invite-card').length,
          listRows: document.querySelectorAll('.ua-convo').length,
          searchRows: [...document.querySelectorAll('#convoSearchResults .cs-row')].filter((el) => el.getClientRects().length > 0).length,
          resultsHidden: document.querySelector('#convoSearchResults')?.hasAttribute('hidden') ?? null,
        };
      })()`);
      const before = await snap();
      assert(before.invites === 1 && before.listRows >= 2 && before.count.includes('个会话'), '群邀请场景：初始群邀请 + 会话列表 + 计数', JSON.stringify(before));
      await cdp.click('.ua-convos-head .ua-dev-search-btn');
      await cdp.waitFor(
        `!!document.querySelector('#convoSearchRow .ua-dev-search-input') && document.activeElement === document.querySelector('#convoSearchRow .ua-dev-search-input')`,
        '群邀请场景：行内搜索展开并聚焦',
      );
      const opened = await snap();
      const same = (a, b) => a !== null && b !== null && Math.abs(a - b) <= 0.01;
      assert(
        same(opened.inviteTop, before.inviteTop) &&
          same(opened.inviteHeight, before.inviteHeight) &&
          same(opened.firstTop, before.firstTop) &&
          same(opened.headTop, before.headTop) &&
          same(opened.headHeight, before.headHeight) &&
          opened.count === before.count &&
          opened.invites === 1 &&
          opened.listRows === before.listRows,
        '群邀请场景：展开搜索行不移动群邀请、标题行、计数与下方会话列表',
        JSON.stringify({ before, opened }),
      );
      await cdp.typeInto('#convoSearchRow .ua-dev-search-input', 'Bob');
      await cdp.waitFor(`document.querySelectorAll('#convoSearchResults .cs-row').length > 0`, '群邀请场景：输入出现全局搜索结果');
      const filtered = await snap();
      assert(
        filtered.invites === 0 && filtered.listRows === 0 && filtered.searchRows > 0 && filtered.resultsHidden === false,
        '群邀请场景：输入非空时隐藏群邀请与会话列表，只显示全局搜索结果',
        JSON.stringify(filtered),
      );
      await assertFirstResultClear(cdp, '#convoSearchRow', '#convoSearchResults .cs-row', '群邀请场景：首条结果不被搜索条遮挡');
      await cdp.click('#convoSearchRow .ua-dev-search-clear');
      await cdp.waitFor(
        `document.querySelector('#convoSearchRow .ua-dev-search-input')?.value === '' && document.querySelectorAll('.g-invite-card').length === 1 && document.querySelectorAll('.ua-convo').length >= 2 && document.activeElement === document.querySelector('#convoSearchRow .ua-dev-search-input')`,
        '群邀请场景：清空 query 恢复群邀请与会话列表',
      );
      const restored = await snap();
      assert(
        same(restored.inviteTop, before.inviteTop) &&
          same(restored.firstTop, before.firstTop) &&
          same(restored.headTop, before.headTop) &&
          restored.searchRows === 0 &&
          restored.resultsHidden === true,
        '群邀请场景：清空 query 后群邀请 / 会话列表位置与展开前一致、结果区隐藏',
        JSON.stringify({ before, restored }),
      );
      await cdp.pressKey('Escape');
      await cdp.waitFor(
        `!document.querySelector('#convoSearchRow') && document.activeElement === document.querySelector('.ua-convos-head .ua-dev-search-btn')`,
        '群邀请场景：Esc 空 query 收起',
      );
      assert(cdp.errors.length === 0 && cdp.consoleErrors.length === 0, '群邀请场景：无异常与 console.error', cdp.errors.concat(cdp.consoleErrors).join('; '));
    } catch (err) {
      await logScenarioDiagnostics(cdp);
      throw err;
    } finally {
      await cdp.close();
    }
  }
  {
    const { cdp } = await openPage(browser, url, 'desktop', 488, 660, {
      convos: [],
      batches: [],
      groups: [],
      pendingGroups: [],
    });
    try {
      await cdp.click('.orb');
      await cdp.waitFor(`document.querySelector('.orb-stage')?.classList.contains('open')`, '空会话场景：面板展开');
      await cdp.waitFor(`document.querySelector('.ua-page .empty-state')?.innerText?.includes('还没有会话')`, '空会话场景：空态');
      const emptyInfo = await cdp.eval(`({
        toggles: document.querySelectorAll('.ua-convos-head .ua-dev-search-btn').length,
        inputs: document.querySelectorAll('#convoSearchRow').length,
        empty: document.querySelector('.ua-page .empty-state')?.innerText ?? '',
      })`);
      assert(
        emptyInfo.toggles === 0 && emptyInfo.inputs === 0 && emptyInfo.empty.includes('还没有会话'),
        '空会话场景：无搜索入口且显示空态',
        JSON.stringify(emptyInfo),
      );
      await cdp.pressKey('k', { ctrl: true, code: 'KeyK', vk: 75 });
      await sleep(200);
      const ctrlKEmpty = await cdp.eval(`({
        row: !!document.querySelector('#convoSearchRow'),
        dialog: !!document.querySelector('.chat-search-dialog'),
        sheet: !!document.querySelector('.sheet'),
        empty: document.querySelector('.ua-page .empty-state')?.innerText?.includes('还没有会话') ?? false,
      })`);
      assert(
        !ctrlKEmpty.row && !ctrlKEmpty.dialog && !ctrlKEmpty.sheet && ctrlKEmpty.empty,
        '空会话场景：Ctrl+K 无操作且保持空态安全',
        JSON.stringify(ctrlKEmpty),
      );
      assert(cdp.errors.length === 0 && cdp.consoleErrors.length === 0, '空会话场景：无异常与 console.error', cdp.errors.concat(cdp.consoleErrors).join('; '));
    } catch (err) {
      await logScenarioDiagnostics(cdp);
      throw err;
    } finally {
      await cdp.close();
    }
  }
}

async function scenarioDeviceSearchDesktop(browser, url) {
  console.log('\n--- 桌面设备页搜索（488px）---');

  // 设备 ≤ 3：标题行没有搜索图标，也没有输入框。
  {
    const { cdp } = await openPage(browser, url, 'desktop', 488, 660, {
      devices: DEVICE_SEARCH_FIXTURE.slice(0, 3),
    });
    try {
      await cdp.click('.orb');
      await cdp.waitFor(`document.querySelector('.orb-stage')?.classList.contains('open')`, '桌面设备页（3 台）：面板展开');
      await cdp.click('.ua-tab', 2);
      await cdp.waitFor(`document.querySelectorAll('.ua-device-list .device-row').length === 3`, '桌面设备页（3 台）：设备列表');
      const info = await cdp.eval(`(() => {
        const root = document.querySelector('.ua-device-list');
        return {
          toggles: root.querySelectorAll('.ua-dev-search-btn').length,
          visibleInputs: [...root.querySelectorAll('input[type="search"]')].filter((el) => el.getClientRects().length > 0).length,
          hasHint: !!root.querySelector('.hint'),
          count: root.querySelector('#devCount')?.textContent?.trim() ?? '',
          title: root.querySelector('.dev-label .ll-text')?.textContent?.trim() ?? '',
          overflow: document.documentElement.scrollWidth - window.innerWidth,
        };
      })()`);
      assert(
        info.toggles === 0 && info.visibleInputs === 0 && !info.hasHint,
        '桌面设备页 ≤3 台：无 Hint、无搜索图标、无输入框',
        JSON.stringify(info),
      );
      assert(
        info.count === '3 台' && info.title === '已发现设备',
        '桌面设备页 ≤3 台：标题与计数正常',
        JSON.stringify(info),
      );
      assert(info.overflow <= 1, '桌面设备页 ≤3 台：无横向溢出', `scrollWidth 超出 ${info.overflow}px`);
    } catch (err) {
      await logScenarioDiagnostics(cdp);
      throw err;
    } finally {
      await cdp.close();
    }
  }

  // 设备 ≥ 4：默认只有图标；点开才展开全宽搜索行。
  const { cdp } = await openPage(browser, url, 'desktop', 488, 660, {
    devices: DEVICE_SEARCH_FIXTURE,
  });
  try {
    await cdp.click('.orb');
    await cdp.waitFor(`document.querySelector('.orb-stage')?.classList.contains('open')`, '桌面设备页（4 台）：面板展开');
    await cdp.click('.ua-tab', 2);
    await cdp.waitFor(`document.querySelectorAll('.ua-device-list .device-row').length === 4`, '桌面设备页（4 台）：设备列表');

    const def = await cdp.eval(`(() => {
      ${INK_CENTER_HELPER}
      const root = document.querySelector('.ua-device-list');
      const toggle = root.querySelector('.ua-dev-search-btn');
      const icon = toggle?.querySelector('.ic');
      const label = root.querySelector('.dev-label');
      const llName = root.querySelector('.dev-label .ll-name');
      const title = root.querySelector('.dev-label .ll-text');
      const num = root.querySelector('#devCount');
      const right = root.querySelector('.ua-dev-right');
      const hint = root.querySelector('.dev-label .hint');
      const ts = toggle ? getComputedStyle(toggle) : null;
      const rect = (el) => (el ? el.getBoundingClientRect() : null);
      const center = (r) => (r ? r.top + r.height / 2 : null);
      const tr = rect(toggle);
      const nr = rect(num);
      const tir = rect(title);
      const ir = rect(icon);
      const lr = label?.getBoundingClientRect();
      const before = toggle ? getComputedStyle(toggle, '::before') : null;
      const inkCenter = inkCenterOf(title);
      return {
        visibleInputs: [...root.querySelectorAll('input[type="search"]')].filter((el) => el.getClientRects().length > 0).length,
        toggleCount: root.querySelectorAll('.ua-dev-search-btn').length,
        aria: toggle?.getAttribute('aria-label') ?? '',
        expanded: toggle?.getAttribute('aria-expanded') ?? '',
        toggleSize: tr ? { w: tr.width, h: tr.height } : null,
        iconSize: ir ? { w: ir.width, h: ir.height } : null,
        style: ts ? {
          bg: ts.backgroundColor,
          borderWidth: ts.borderTopWidth,
          borderStyle: ts.borderTopStyle,
          color: ts.color,
        } : null,
        titleColor: title ? getComputedStyle(title).color : '',
        hit: before && tr ? {
          w: tr.width + Math.abs(parseFloat(before.left)) + Math.abs(parseFloat(before.right)),
          h: tr.height + Math.abs(parseFloat(before.top)) + Math.abs(parseFloat(before.bottom)),
        } : null,
        titleDelta: tr && tir ? Math.abs(center(tr) - center(tir)) : null,
        inkDelta: ir && inkCenter !== null ? Math.abs(center(ir) - inkCenter) : null,
        countDelta: nr && tir ? Math.abs(center(nr) - center(tir)) : null,
        gap: tr && tir ? tr.left - tir.right : null,
        rowHeight: lr ? lr.height : null,
        inNameGroup: !!llName?.querySelector('.ua-dev-search-btn'),
        rightCount: right ? right.children.length : -1,
        count: num?.textContent?.trim() ?? '',
        title: title?.textContent?.trim() ?? '',
        hasHint: !!hint,
        pageOverflow: document.documentElement.scrollWidth - window.innerWidth,
        mainOverflow: (() => { const m = document.querySelector('.ua-main'); return m.scrollWidth - m.clientWidth; })(),
      };
    })()`);
    assert(
      def.visibleInputs === 0 && def.toggleCount === 1,
      '桌面 488 ≥4 台：默认只显示搜索图标、不常驻输入框',
      JSON.stringify(def),
    );
    assert(
      def.aria.includes('搜索') && def.aria.includes('IP') && def.expanded === 'false',
      '桌面搜索图标可访问且反映收起态',
      JSON.stringify(def),
    );
    assert(
      def.toggleSize &&
        def.toggleSize.w >= 24 && def.toggleSize.w <= 26 &&
        def.toggleSize.h >= 24 && def.toggleSize.h <= 26 &&
        def.iconSize &&
        def.iconSize.w >= 13 && def.iconSize.w <= 14 &&
        def.iconSize.h >= 13 && def.iconSize.h <= 14 &&
        def.hit && def.hit.w >= 40 && def.hit.h >= 40,
      '桌面设备页搜索图标视觉 24–26px、图标 13–14px、触达区域 ≥40px',
      JSON.stringify({ toggleSize: def.toggleSize, iconSize: def.iconSize, hit: def.hit }),
    );
    assert(
      def.style &&
        def.style.bg === 'rgba(0, 0, 0, 0)' &&
        def.style.borderWidth === '0px' && def.style.borderStyle === 'none' &&
        def.style.color === def.titleColor,
      '桌面设备页搜索图标默认透明无边框、颜色弱化为 --muted',
      JSON.stringify({ style: def.style, titleColor: def.titleColor }),
    );
    assert(
      def.count === '4 台' && def.title === '已发现设备' && !def.hasHint &&
        def.inNameGroup && def.rightCount === 1 &&
        def.titleDelta <= 1 && def.inkDelta !== null && def.inkDelta <= 1 &&
        def.countDelta <= 2 && def.rowHeight !== null && Math.abs(def.rowHeight - 46) <= 0.6 &&
        def.gap >= 5.5 && def.gap <= 8.5,
      '桌面标题盒 46px（18+18+10）、有搜索图标不撑高，图标紧邻标题且中心对齐、计数在右',
      JSON.stringify({ titleDelta: def.titleDelta, inkDelta: def.inkDelta, countDelta: def.countDelta, rowHeight: def.rowHeight, gap: def.gap, inNameGroup: def.inNameGroup, rightCount: def.rightCount }),
    );
    assert(def.pageOverflow <= 1 && def.mainOverflow <= 1, '桌面设备页默认态无横向溢出', JSON.stringify(def));

    await verifySearchOverlayNoReflow(cdp, {
      prefix: '桌面 488 设备页',
      platform: 'desktop',
      rowId: 'devSearchRow',
      toggleSel: '.ua-device-list .ua-dev-search-btn',
      firstItemSel: '.ua-device-list .device-row',
      titleSel: '.ua-device-list .dev-label .ll-text',
      countSel: '#devCount',
    });

    await cdp.click('.ua-device-list .ua-dev-search-btn');
    await cdp.waitFor(
      `!!document.querySelector('.ua-device-list .ua-dev-search-input') && document.activeElement === document.querySelector('.ua-device-list .ua-dev-search-input')`,
      '桌面设备页：点击图标展开并聚焦',
    );
    const expanded = await cdp.eval(`(() => {
      const root = document.querySelector('.ua-device-list');
      const toggle = root.querySelector('.ua-dev-search-btn');
      const label = root.querySelector('.dev-label');
      const row = root.querySelector('.ua-dev-search-row');
      const input = root.querySelector('.ua-dev-search-input');
      const ic = root.querySelector('.ua-dev-search-ic');
      const surf = row.querySelector('.ua-dev-search-surface');
      const cs = getComputedStyle(input);
      const scs = getComputedStyle(surf);
      const ir = input.getBoundingClientRect();
      const lr = label.getBoundingClientRect();
      const rr = row.getBoundingClientRect();
      const icr = ic.getBoundingClientRect();
      const tr = toggle.getBoundingClientRect();
      const firstRow = root.querySelector('.device-row')?.getBoundingClientRect();
      const main = document.querySelector('.ua-main');
      const mr = main.getBoundingClientRect();
      const ms = getComputedStyle(main);
      const ls = getComputedStyle(label);
      const padL = parseFloat(ls.paddingLeft) || 0;
      const padR = parseFloat(ls.paddingRight) || 0;
      return {
        expanded: toggle?.getAttribute('aria-expanded') ?? '',
        active: toggle?.classList.contains('active') ?? false,
        focused: document.activeElement === input,
        placeholder: input.getAttribute('placeholder') ?? '',
        aria: input.getAttribute('aria-label') ?? '',
        height: parseFloat(cs.height),
        radius: parseFloat(cs.borderRadius),
        fontSize: parseFloat(cs.fontSize),
        fontFamily: cs.fontFamily,
        fontWeight: cs.fontWeight,
        lineHeight: parseFloat(cs.lineHeight) || 0,
        paddingTop: parseFloat(cs.paddingTop) || 0,
        paddingBottom: parseFloat(cs.paddingBottom) || 0,
        paddingLeft: parseFloat(cs.paddingLeft),
        paddingRight: parseFloat(cs.paddingRight),
        borderTopWidth: parseFloat(cs.borderTopWidth) || 0,
        borderColor: scs.borderColor,
        boxShadow: scs.boxShadow,
        surfaceRadius: parseFloat(scs.borderRadius),
        rowPosition: getComputedStyle(row).position,
        rowZ: getComputedStyle(row).zIndex,
        inputWidth: ir.width,
        rowWidth: rr.width,
        labelWidth: lr.width - padL - padR,
        labelLeft: lr.left + padL,
        labelRight: lr.right - padR,
        rowHeight: rr.height,
        rowRadius: parseFloat(getComputedStyle(row).borderRadius),
        rowLeft: rr.left,
        rowRight: rr.right,
        rowTop: rr.top,
        rowBottom: rr.bottom,
        rowCenterY: (rr.top + rr.bottom) / 2,
        toggleTop: tr.top,
        toggleBottom: tr.bottom,
        labelTop: lr.top,
        labelBottom: lr.bottom,
        labelHeight: lr.height,
        firstTop: firstRow ? firstRow.top : null,
        bodyFont: getComputedStyle(document.body).fontFamily,
        inputLeft: ir.left,
        inputRight: ir.right,
        inputTop: ir.top,
        inputBottom: ir.bottom,
        contentLeft: mr.left + parseFloat(ms.paddingLeft),
        contentRight: mr.right - parseFloat(ms.paddingRight),
        iconRight: icr.right - ir.left,
        iconSize: (() => { const s = getComputedStyle(ic.querySelector('.ic')); return { w: parseFloat(s.width), h: parseFloat(s.height) }; })(),
        pageOverflow: document.documentElement.scrollWidth - window.innerWidth,
        mainOverflow: main.scrollWidth - main.clientWidth,
      };
    })()`);
    assert(
      expanded.expanded === 'true' && expanded.active && expanded.focused,
      '桌面设备页：点击图标展开搜索行并自动聚焦',
      JSON.stringify(expanded),
    );
    assert(
      expanded.placeholder === '搜索名称 / IP' &&
        expanded.aria.includes('搜索') && expanded.aria.includes('IP'),
      '桌面设备页：搜索框沿用现有 placeholder / aria 文案',
      JSON.stringify(expanded),
    );
    assert(
      Math.abs(expanded.height - 32) <= 0.5 &&
        Math.abs(expanded.radius - 8) <= 0.5 &&
        Math.abs(expanded.fontSize - 12) <= 0.5 &&
        expanded.fontFamily === expanded.bodyFont &&
        expanded.fontWeight === '400' &&
        Math.abs(expanded.lineHeight - 18) <= 0.5 &&
        Math.abs(expanded.paddingTop - 7) <= 0.5 &&
        Math.abs(expanded.paddingBottom - 7) <= 0.5 &&
        Math.abs(expanded.paddingLeft - 35) <= 0.5 &&
        Math.abs(expanded.paddingRight - 12) <= 0.5,
      '桌面设备页：展开输入行高 32 / 圆角 8 / 字号 12 / 正文字体 / 行高 18 / 上下 7 / 左 35 右 12 内边距',
      JSON.stringify(expanded),
    );
    const desktopInputLineCenter = expanded.inputTop + expanded.paddingTop + expanded.lineHeight / 2;
    const desktopToggleCenter = (expanded.toggleTop + expanded.toggleBottom) / 2;
    assert(
      Math.abs(desktopInputLineCenter - (expanded.inputTop + expanded.inputBottom) / 2) <= 0.5 &&
        Math.abs((expanded.inputTop + expanded.inputBottom) / 2 - expanded.rowCenterY) <= 0.5 &&
        Math.abs(expanded.rowCenterY - desktopToggleCenter) <= 0.5 &&
        Math.abs(expanded.rowCenterY - (expanded.labelTop + 27)) <= 0.5,
      '桌面设备页：输入框文字行中心与框中心/搜索行中心/标题文字中心一致（≤0.5px）',
      JSON.stringify({ lineCenter: desktopInputLineCenter, boxCenter: (expanded.inputTop + expanded.inputBottom) / 2, rowCenterY: expanded.rowCenterY, desktopToggleCenter }),
    );
    const desktopRing = /0px 0px 0px ([\d.]+)px/.exec(expanded.boxShadow);
    assert(
      expanded.boxShadow !== 'none' && desktopRing && Math.abs(parseFloat(desktopRing[1]) - 2) <= 0.1 &&
        expanded.borderColor !== 'rgb(226, 229, 232)',
      '桌面设备页：聚焦时 --accent 边框 + 2px 焦点环',
      JSON.stringify({ boxShadow: expanded.boxShadow, borderColor: expanded.borderColor }),
    );
    assert(
      Math.abs(expanded.inputWidth - expanded.rowWidth) <= 1 &&
        Math.abs(expanded.rowWidth - expanded.labelWidth) <= 0.6 &&
        Math.abs(expanded.rowLeft - expanded.labelLeft) <= 0.6 &&
        Math.abs(expanded.rowRight - expanded.labelRight) <= 0.6 &&
        Math.abs(expanded.rowHeight - 32) <= 0.6 &&
        Math.abs(expanded.rowRadius - 8) <= 0.6 &&
        Math.abs(expanded.surfaceRadius - 8) <= 0.6 &&
        expanded.rowPosition === 'absolute' && parseInt(expanded.rowZ, 10) > 0 &&
        Math.abs(expanded.rowCenterY - desktopToggleCenter) <= 0.5 &&
        Math.abs(expanded.rowCenterY - (expanded.labelTop + 27)) <= 0.5 &&
        Math.abs((expanded.rowCenterY - expanded.rowTop) - (expanded.rowBottom - expanded.rowCenterY)) <= 0.1 &&
        Math.abs((expanded.rowCenterY - expanded.rowTop) - 16) <= 0.1 &&
        Math.abs(expanded.labelHeight - 46) <= 0.6 &&
        Math.abs(expanded.rowTop - expanded.labelTop - 11) <= 0.6 &&
        Math.abs(expanded.labelBottom - expanded.rowBottom - 3) <= 0.6 &&
        Math.abs(expanded.toggleTop - expanded.rowTop - 4) <= 0.6 &&
        Math.abs(expanded.rowBottom - expanded.toggleBottom - 4) <= 0.6 &&
        expanded.rowTop >= expanded.labelTop - 0.05 && expanded.rowBottom <= expanded.labelBottom + 0.05 &&
        expanded.firstTop !== null && expanded.rowBottom <= expanded.firstTop + 0.05 &&
        expanded.firstTop - expanded.rowBottom >= 3 - 0.6 &&
        desktopRing && expanded.firstTop - (expanded.rowBottom + parseFloat(desktopRing[1])) >= 1 - 0.6 &&
        expanded.inputLeft >= expanded.contentLeft - 0.5 &&
        expanded.inputRight <= expanded.contentRight + 0.5,
      '桌面设备页：搜索条为覆盖 46px 标题盒（32/8）的绝对定位覆盖层、top=11 对齐标题文字/图标中心（相对图标上下各 4、首内容净距 3、焦点环外 1）且不遮下方首行',
      JSON.stringify(expanded),
    );
    assert(
      Math.abs(expanded.iconSize.w - 16) <= 0.5 && Math.abs(expanded.iconSize.h - 16) <= 0.5 &&
        expanded.iconRight <= 35.5,
      '桌面设备页：放大镜 16px 且不压输入文字',
      JSON.stringify(expanded),
    );
    assert(expanded.pageOverflow <= 1 && expanded.mainOverflow <= 1, '桌面设备页展开态无横向溢出', JSON.stringify(expanded));

    // 名称过滤 + 清除按钮尺寸/触达/位置
    await cdp.typeInto('.ua-device-list .ua-dev-search-input', 'Bob');
    await cdp.waitFor(`document.querySelectorAll('.ua-device-list .device-row').length === 1`, '桌面设备页：按名称过滤');
    const byName = await cdp.eval(`(() => {
      const root = document.querySelector('.ua-device-list');
      const input = root.querySelector('.ua-dev-search-input');
      const clear = root.querySelector('.ua-dev-search-clear');
      const ir = input.getBoundingClientRect();
      const cr = clear?.getBoundingClientRect();
      const cb = clear ? getComputedStyle(clear, '::before') : null;
      return {
        count: root.querySelector('#devCount')?.textContent?.trim() ?? '',
        names: [...root.querySelectorAll('.device-row .d-name-txt')].map((el) => el.textContent?.trim() ?? ''),
        clear: !!clear,
        clearSize: cr ? { w: cr.width, h: cr.height } : null,
        clearHit: cr && cb ? {
          w: cr.width + Math.abs(parseFloat(cb.left)) + Math.abs(parseFloat(cb.right)),
          h: cr.height + Math.abs(parseFloat(cb.top)) + Math.abs(parseFloat(cb.bottom)),
        } : null,
        clearInside: cr ? cr.left >= ir.left - 0.5 && cr.right <= ir.right + 0.5 : false,
        paddingRight: parseFloat(getComputedStyle(input).paddingRight),
        focused: document.activeElement === input,
      };
    })()`);
    assert(
      byName.names.length === 1 && byName.names[0].includes('Bob-Phone') && byName.count === '匹配 1 / 4 台',
      '桌面设备页：输入名称过滤设备并更新匹配计数',
      JSON.stringify(byName),
    );
    assert(
      byName.clear && byName.focused &&
        byName.clearSize.w >= 27.5 && byName.clearSize.w <= 28.5 &&
        byName.clearHit.w >= 44 && byName.clearHit.h >= 44 &&
        byName.clearInside && byName.paddingRight >= 39.5,
      '桌面设备页：清除 ✕ 视觉 28px / 触达 44px 且不溢出输入框',
      JSON.stringify(byName),
    );

    // 备注过滤
    await cdp.typeInto('.ua-device-list .ua-dev-search-input', '会议室');
    await cdp.waitFor(`document.querySelectorAll('.ua-device-list .device-row').length === 1`, '桌面设备页：按备注过滤');
    const byRemark = await cdp.eval(`(() => {
      const root = document.querySelector('.ua-device-list');
      return {
        names: [...root.querySelectorAll('.device-row .d-name-txt')].map((el) => el.textContent?.trim() ?? ''),
        count: root.querySelector('#devCount')?.textContent?.trim() ?? '',
      };
    })()`);
    assert(
      byRemark.names.length === 1 && byRemark.names[0].includes('会议室平板') && byRemark.names[0].includes('Charlie-Tablet') &&
        byRemark.count === '匹配 1 / 4 台',
      '桌面设备页：输入备注过滤设备并更新匹配计数',
      JSON.stringify(byRemark),
    );

    // IP 过滤
    await cdp.typeInto('.ua-device-list .ua-dev-search-input', '192.168.1.50');
    await cdp.waitFor(`document.querySelectorAll('.ua-device-list .device-row').length === 1`, '桌面设备页：按 IP 过滤');
    const byIp = await cdp.eval(`(() => {
      const root = document.querySelector('.ua-device-list');
      return {
        names: [...root.querySelectorAll('.device-row .d-name-txt')].map((el) => el.textContent?.trim() ?? ''),
        count: root.querySelector('#devCount')?.textContent?.trim() ?? '',
      };
    })()`);
    assert(
      byIp.names.length === 1 && byIp.names[0].includes('Dave-NAS') && byIp.count === '匹配 1 / 4 台',
      '桌面设备页：输入 IP:端口过滤设备并更新匹配计数',
      JSON.stringify(byIp),
    );

    // 无结果空态 + 清除搜索（清空并保持展开焦点）
    await cdp.typeInto('.ua-device-list .ua-dev-search-input', '不存在的设备');
    await cdp.waitFor(`!!document.querySelector('.ua-device-list .empty-state')`, '桌面设备页：无结果空态');
    const noHit = await cdp.eval(`(() => {
      const root = document.querySelector('.ua-device-list');
      return {
        title: root.querySelector('.empty-state .es-title')?.textContent?.trim() ?? '',
        sub: root.querySelector('.empty-state .es-sub')?.textContent?.trim() ?? '',
        button: root.querySelector('.empty-state .es-action button')?.textContent?.trim() ?? '',
        count: root.querySelector('#devCount')?.textContent?.trim() ?? '',
        rows: root.querySelectorAll('.device-row').length,
        open: !!root.querySelector('.ua-dev-search-input'),
      };
    })()`);
    assert(
      noHit.title === '没有匹配「不存在的设备」的设备' &&
        noHit.sub.includes('4 台都没命中') &&
        noHit.button === '清除搜索' &&
        noHit.rows === 0 && noHit.count === '匹配 0 / 4 台' && noHit.open,
      '桌面设备页：无匹配时沿用空结果态与清除搜索按钮',
      JSON.stringify(noHit),
    );
    await cdp.click('.ua-device-list .empty-state .es-action button');
    await cdp.waitFor(
      `document.querySelectorAll('.ua-device-list .device-row').length === 4 && document.querySelector('.ua-device-list .ua-dev-search-input')?.value === '' && document.activeElement === document.querySelector('.ua-device-list .ua-dev-search-input')`,
      '桌面设备页：空态清除搜索后恢复列表并保持焦点',
    );
    const afterEmptyClear = await cdp.eval(`(() => {
      const root = document.querySelector('.ua-device-list');
      return {
        count: root.querySelector('#devCount')?.textContent?.trim() ?? '',
        open: !!root.querySelector('.ua-dev-search-input'),
        clear: !!root.querySelector('.ua-dev-search-clear'),
        clearLabel: root.querySelector('.ua-dev-search-clear')?.getAttribute('aria-label') ?? '',
        focused: document.activeElement === root.querySelector('.ua-dev-search-input'),
      };
    })()`);
    assert(
      afterEmptyClear.count === '4 台' && afterEmptyClear.open && afterEmptyClear.clear && afterEmptyClear.clearLabel === '收起搜索' && afterEmptyClear.focused,
      '桌面设备页：空态「清除搜索」清空并保持展开焦点（✕ 变为收起搜索）',
      JSON.stringify(afterEmptyClear),
    );

    // 清除 ✕：清空并保持焦点
    await cdp.typeInto('.ua-device-list .ua-dev-search-input', 'Bob');
    await cdp.waitFor(`!!document.querySelector('.ua-device-list .ua-dev-search-clear') && document.querySelectorAll('.ua-device-list .device-row').length === 1`, '桌面设备页：清除 ✕ 前过滤');
    await cdp.click('.ua-device-list .ua-dev-search-clear');
    await cdp.waitFor(
      `document.querySelectorAll('.ua-device-list .device-row').length === 4 && document.querySelector('.ua-device-list .ua-dev-search-input')?.value === '' && document.activeElement === document.querySelector('.ua-device-list .ua-dev-search-input')`,
      '桌面设备页：点击清除 ✕ 清空并保持焦点',
    );
    const afterClear = await cdp.eval(`(() => {
      const root = document.querySelector('.ua-device-list');
      return {
        count: root.querySelector('#devCount')?.textContent?.trim() ?? '',
        open: !!root.querySelector('.ua-dev-search-input'),
        clear: !!root.querySelector('.ua-dev-search-clear'),
        clearLabel: root.querySelector('.ua-dev-search-clear')?.getAttribute('aria-label') ?? '',
        focused: document.activeElement === root.querySelector('.ua-dev-search-input'),
      };
    })()`);
    assert(
      afterClear.count === '4 台' && afterClear.open && afterClear.clear && afterClear.clearLabel === '收起搜索' && afterClear.focused,
      '桌面设备页：清除 ✕ 清空查询并保持展开聚焦（✕ 变为收起搜索）',
      JSON.stringify(afterClear),
    );

    // Esc：非空 → 清空并保持；空 → 收起并还焦点给图标
    await cdp.typeInto('.ua-device-list .ua-dev-search-input', 'Bob');
    await cdp.waitFor(`document.querySelectorAll('.ua-device-list .device-row').length === 1`, '桌面设备页：Esc 前过滤');
    await cdp.pressKey('Escape');
    await cdp.waitFor(
      `document.querySelector('.ua-device-list .ua-dev-search-input')?.value === '' && document.querySelectorAll('.ua-device-list .device-row').length === 4`,
      '桌面设备页：Esc 清空查询',
    );
    const escNonEmpty = await cdp.eval(`(() => {
      const root = document.querySelector('.ua-device-list');
      const input = root.querySelector('.ua-dev-search-input');
      return {
        open: !!input,
        focused: document.activeElement === input,
        expanded: root.querySelector('.ua-dev-search-btn')?.getAttribute('aria-expanded') ?? '',
        count: root.querySelector('#devCount')?.textContent?.trim() ?? '',
        clear: !!root.querySelector('.ua-dev-search-clear'),
        clearLabel: root.querySelector('.ua-dev-search-clear')?.getAttribute('aria-label') ?? '',
      };
    })()`);
    assert(
      escNonEmpty.open && escNonEmpty.focused && escNonEmpty.expanded === 'true' && escNonEmpty.count === '4 台' && escNonEmpty.clear && escNonEmpty.clearLabel === '收起搜索',
      '桌面设备页：Esc 非空时先清空并保持展开聚焦',
      JSON.stringify(escNonEmpty),
    );
    await cdp.pressKey('Escape');
    await cdp.waitFor(
      `!document.querySelector('.ua-device-list .ua-dev-search-input') && document.activeElement === document.querySelector('.ua-device-list .ua-dev-search-btn')`,
      '桌面设备页：Esc 空时收起并还原焦点',
    );
    const escEmpty = await cdp.eval(`(() => {
      const root = document.querySelector('.ua-device-list');
      const toggle = root.querySelector('.ua-dev-search-btn');
      const cs = toggle ? getComputedStyle(toggle) : null;
      return {
        input: !!root.querySelector('.ua-dev-search-input'),
        expanded: toggle?.getAttribute('aria-expanded') ?? '',
        focusedIcon: document.activeElement === toggle,
        focusRing: cs ? { width: cs.outlineWidth, style: cs.outlineStyle, color: cs.outlineColor } : null,
        rows: root.querySelectorAll('.device-row').length,
        count: root.querySelector('#devCount')?.textContent?.trim() ?? '',
      };
    })()`);
    assert(
      !escEmpty.input && escEmpty.expanded === 'false' && escEmpty.focusedIcon &&
        escEmpty.rows === 4 && escEmpty.count === '4 台',
      '桌面设备页：Esc 为空时收起搜索行并把焦点还给图标',
      JSON.stringify(escEmpty),
    );
    assert(
      escEmpty.focusRing && parseFloat(escEmpty.focusRing.width) === 2 && escEmpty.focusRing.style === 'solid',
      '桌面搜索图标 focus-visible 为 2px --accent 焦点环',
      JSON.stringify(escEmpty.focusRing),
    );

    // 失焦且空 → 自动收起（点覆盖层外空白）
    await cdp.click('.ua-device-list .ua-dev-search-btn');
    await cdp.waitFor(`document.activeElement === document.querySelector('.ua-device-list .ua-dev-search-input')`, '桌面设备页：再次展开（失焦测试）');
    await clickOutsideSearchOverlay(cdp, '#devSearchRow');
    await cdp.waitFor(`!document.querySelector('.ua-device-list .ua-dev-search-input')`, '桌面设备页：失焦且空自动收起');
    const blurEmpty = await cdp.eval(`(() => ({
      input: !!document.querySelector('.ua-device-list .ua-dev-search-input'),
      expanded: document.querySelector('.ua-device-list .ua-dev-search-btn')?.getAttribute('aria-expanded') ?? '',
      focusedIcon: document.activeElement === document.querySelector('.ua-device-list .ua-dev-search-btn'),
      rows: document.querySelectorAll('.ua-device-list .device-row').length,
      count: document.querySelector('#devCount')?.textContent?.trim() ?? '',
      pageOverflow: document.documentElement.scrollWidth - window.innerWidth,
    }))()`);
    assert(
      !blurEmpty.input && blurEmpty.expanded === 'false' && !blurEmpty.focusedIcon && blurEmpty.rows === 4 && blurEmpty.count === '4 台',
      '桌面设备页：输入框失焦且 query 为空时自动收起（不抢焦点）',
      JSON.stringify(blurEmpty),
    );

    // query 非空失焦 → 不收起，筛选结果仍可见
    await cdp.click('.ua-device-list .ua-dev-search-btn');
    await cdp.waitFor(`document.activeElement === document.querySelector('.ua-device-list .ua-dev-search-input')`, '桌面设备页：展开（非空失焦测试）');
    await cdp.typeInto('.ua-device-list .ua-dev-search-input', 'Bob');
    await cdp.waitFor(`document.querySelectorAll('.ua-device-list .device-row').length === 1`, '桌面设备页：非空失焦前过滤');
    await clickOutsideSearchOverlay(cdp, '#devSearchRow');
    await sleep(150);
    const blurNonEmpty = await cdp.eval(`(() => {
      const root = document.querySelector('.ua-device-list');
      const input = root.querySelector('.ua-dev-search-input');
      return {
        open: !!input,
        focused: document.activeElement === input,
        value: input?.value ?? '',
        rows: root.querySelectorAll('.device-row').length,
        count: root.querySelector('#devCount')?.textContent?.trim() ?? '',
      };
    })()`);
    assert(
      blurNonEmpty.open && !blurNonEmpty.focused && blurNonEmpty.value === 'Bob' &&
        blurNonEmpty.rows === 1 && blurNonEmpty.count === '匹配 1 / 4 台',
      '桌面设备页：query 非空时失焦不收起',
      JSON.stringify(blurNonEmpty),
    );

    // ✕ 两态：非空先清空并保持展开聚焦；空态再点收起并清空
    await cdp.click('.ua-device-list .ua-dev-search-clear');
    await cdp.waitFor(
      `document.querySelectorAll('.ua-device-list .device-row').length === 4 && document.querySelector('.ua-device-list .ua-dev-search-input')?.value === '' && document.activeElement === document.querySelector('.ua-device-list .ua-dev-search-input') && document.querySelector('.ua-device-list .ua-dev-search-clear')?.getAttribute('aria-label') === '收起搜索'`,
      '桌面设备页：非空 ✕ 清空并保持展开聚焦',
    );
    await cdp.click('.ua-device-list .ua-dev-search-clear');
    await cdp.waitFor(
      `!document.querySelector('.ua-device-list .ua-dev-search-input') && document.activeElement === document.querySelector('.ua-device-list .ua-dev-search-btn') && document.querySelectorAll('.ua-device-list .device-row').length === 4`,
      '桌面设备页：空态 ✕ 收起并清空',
    );
    const toggledClose = await cdp.eval(`(() => {
      const root = document.querySelector('.ua-device-list');
      const toggle = root.querySelector('.ua-dev-search-btn');
      return {
        input: !!root.querySelector('.ua-dev-search-input'),
        expanded: toggle?.getAttribute('aria-expanded') ?? '',
        focusedIcon: document.activeElement === toggle,
        rows: root.querySelectorAll('.device-row').length,
        count: root.querySelector('#devCount')?.textContent?.trim() ?? '',
      };
    })()`);
    assert(
      !toggledClose.input && toggledClose.expanded === 'false' && toggledClose.focusedIcon &&
        toggledClose.rows === 4 && toggledClose.count === '4 台',
      '桌面设备页：空态 ✕ 收起并清空 query、焦点还原图标',
      JSON.stringify(toggledClose),
    );

    // 桌面 `/` 快捷键：不在输入框内时展开并聚焦
    await cdp.eval(`document.activeElement?.blur?.()`);
    await cdp.pressKey('/');
    await cdp.waitFor(
      `!!document.querySelector('.ua-device-list .ua-dev-search-input') && document.activeElement === document.querySelector('.ua-device-list .ua-dev-search-input')`,
      '桌面设备页：/ 快捷键展开并聚焦',
    );
    const slash = await cdp.eval(`(() => {
      const root = document.querySelector('.ua-device-list');
      const input = root.querySelector('.ua-dev-search-input');
      return {
        open: !!input,
        focused: document.activeElement === input,
        expanded: root.querySelector('.ua-dev-search-btn')?.getAttribute('aria-expanded') ?? '',
        value: input?.value ?? '',
      };
    })()`);
    assert(
      slash.open && slash.focused && slash.expanded === 'true' && slash.value === '',
      '桌面设备页：按 / 展开搜索行并聚焦输入框',
      JSON.stringify(slash),
    );
    // 空 query 用 ✕ 也能收起
    await cdp.click('.ua-device-list .ua-dev-search-clear');
    await cdp.waitFor(`!document.querySelector('.ua-device-list .ua-dev-search-input') && document.activeElement === document.querySelector('.ua-device-list .ua-dev-search-btn')`, '桌面设备页：空 query ✕ 收起');
    // Ctrl+/ 不触发（修饰键排除）
    await cdp.pressKey('/', { ctrl: true });
    await sleep(150);
    const ctrlSlash = await cdp.eval(`!!document.querySelector('.ua-device-list .ua-dev-search-input')`);
    assert(!ctrlSlash, '桌面设备页：Ctrl+/ 不触发设备搜索');

    // 无动画展开/收起对 prefers-reduced-motion 无特殊分支：普通与 reduce 同样第一帧即终态
    await cdp.send('Emulation.setEmulatedMedia', {
      features: [{ name: 'prefers-reduced-motion', value: 'reduce' }],
    });
    await cdp.click('.ua-device-list .ua-dev-search-btn');
    await cdp.waitFor(
      `!!document.querySelector('#devSearchRow') && document.activeElement === document.querySelector('.ua-device-list .ua-dev-search-input')`,
      '桌面设备页：reduce 模式下展开',
    );
    const reduceOpenShot = await cdp.eval(`(() => {
      const row = document.querySelector('#devSearchRow');
      const input = row.querySelector('.ua-dev-search-input');
      const label = document.querySelector('.ua-device-list .dev-label');
      const surf = row.querySelector('.ua-dev-search-surface');
      const ss = getComputedStyle(surf);
      const rr = row.getBoundingClientRect();
      const lr = label.getBoundingClientRect();
      return {
        cy: (rr.top + rr.bottom) / 2,
        labelCy: (lr.top + lr.bottom) / 2,
        rowTop: rr.top,
        rowBottom: rr.bottom,
        labelTop: lr.top,
        labelBottom: lr.bottom,
        labelHeight: lr.height,
        height: rr.height,
        focused: document.activeElement === input,
        shadow: ss.boxShadow,
        border: ss.borderColor,
        inputOpacity: parseFloat(getComputedStyle(input).opacity),
        position: getComputedStyle(input).position,
        z: getComputedStyle(input).zIndex,
        surfaceZ: ss.zIndex,
        transitions: [row, surf, input].map((el) => parseFloat(getComputedStyle(el).transitionDuration) || 0),
        animations: [row, surf, input].reduce((n, el) => n + el.getAnimations().length, 0),
      };
    })()`);
    const reduceRing = /0px 0px 0px ([\d.]+)px/.exec(reduceOpenShot.shadow ?? '');
    assert(
      Math.abs(reduceOpenShot.height - 32) <= 0.5 &&
        Math.abs(reduceOpenShot.cy - (reduceOpenShot.labelTop + 27)) <= 0.5 &&
        Math.abs(reduceOpenShot.labelHeight - 46) <= 0.6 &&
        Math.abs(reduceOpenShot.rowTop - reduceOpenShot.labelTop - 11) <= 0.6 &&
        Math.abs(reduceOpenShot.labelBottom - reduceOpenShot.rowBottom - 3) <= 0.6 &&
        reduceOpenShot.focused && reduceRing && Math.abs(parseFloat(reduceRing[1]) - 2) <= 0.25 &&
        reduceOpenShot.border !== 'rgb(226, 229, 232)' &&
        reduceOpenShot.inputOpacity === 1 && reduceOpenShot.position !== 'static' &&
        parseFloat(reduceOpenShot.z) > parseFloat(reduceOpenShot.surfaceZ) &&
        reduceOpenShot.transitions.every((v) => v === 0) && reduceOpenShot.animations === 0,
      '桌面设备页：reduce 模式下同样即时落终态、聚焦并显示焦点环（无动画/无过渡）',
      JSON.stringify(reduceOpenShot),
    );
    await cdp.pressKey('Escape');
    await cdp.waitFor(
      `!document.querySelector('#devSearchRow') && document.activeElement === document.querySelector('.ua-device-list .ua-dev-search-btn')`,
      '桌面设备页：reduce 模式即时收起并还焦点给图标',
    );
    await cdp.send('Emulation.setEmulatedMedia', { features: [] });

    assert(cdp.errors.length === 0, '桌面设备页搜索流程无未捕获异常', cdp.errors.join('; '));
    assert(cdp.consoleErrors.length === 0, '桌面设备页搜索流程无 console.error', cdp.consoleErrors.join('; '));
  } catch (err) {
    await logScenarioDiagnostics(cdp);
    throw err;
  } finally {
    await cdp.close();
  }
}

async function scenarioDeviceSearchMobile(browser, url, width, height) {
  console.log(`\n--- 移动设备页搜索（${width}px）---`);

  // 设备 ≤ 3：无搜索图标、无输入框
  {
    const { cdp } = await openPage(browser, url, 'mobile', width, height, {
      devices: DEVICE_SEARCH_FIXTURE.slice(0, 3),
    });
    try {
      await cdp.waitFor(`document.querySelectorAll('.convo').length >= 2`, `移动 ${width}px 设备页（3 台）：启动`);
      await cdp.click('.tab-item', 2);
      await cdp.waitFor(`document.querySelectorAll('.appmain .drow').length === 3`, `移动 ${width}px 设备页（3 台）：设备列表`);
      const info = await cdp.eval(`(() => {
        const root = document.querySelector('.appmain');
        return {
          toggles: root.querySelectorAll('.dev-search-btn').length,
          visibleInputs: [...root.querySelectorAll('input[type="search"]')].filter((el) => el.getClientRects().length > 0).length,
          hasHint: !!root.querySelector('.hint'),
          count: root.querySelector('.device-tools .num')?.textContent?.trim() ?? '',
          overflow: document.documentElement.scrollWidth - window.innerWidth,
        };
      })()`);
      assert(
        info.toggles === 0 && info.visibleInputs === 0 && info.count === '3 台' && !info.hasHint,
        `移动 ${width}px ≤3 台：无 Hint、无搜索图标、无输入框`,
        JSON.stringify(info),
      );
      assert(info.overflow <= 1, `移动 ${width}px ≤3 台：无横向溢出`, `scrollWidth 超出 ${info.overflow}px`);
    } catch (err) {
      await logScenarioDiagnostics(cdp);
      throw err;
    } finally {
      await cdp.close();
    }
  }

  const { cdp } = await openPage(browser, url, 'mobile', width, height, {
    devices: DEVICE_SEARCH_FIXTURE,
  });
  try {
    await cdp.waitFor(`document.querySelectorAll('.convo').length >= 2`, `移动 ${width}px 设备页：启动`);
    await cdp.click('.tab-item', 2);
    await cdp.waitFor(`document.querySelectorAll('.appmain .drow').length === 4`, `移动 ${width}px 设备页（4 台）：设备列表`);

    const def = await cdp.eval(`(() => {
      ${INK_CENTER_HELPER}
      const root = document.querySelector('.appmain');
      const head = [...root.querySelectorAll('.sec-label')].find((el) => el.querySelector('.dev-head-name'));
      const name = head?.querySelector('.dev-head-name');
      const tools = head?.querySelector('.device-tools');
      const toggle = name?.querySelector('.dev-search-btn');
      const icon = toggle?.querySelector('.ic');
      const num = tools?.querySelector('.num');
      const hint = name?.querySelector('.hint');
      const title = name?.querySelector('span:first-child');
      const u = parseFloat(getComputedStyle(document.querySelector('.app')).getPropertyValue('--u')) || 1;
      const ts = toggle ? getComputedStyle(toggle) : null;
      const rect = (el) => (el ? el.getBoundingClientRect() : null);
      const center = (r) => (r ? r.top + r.height / 2 : null);
      const tr = rect(toggle);
      const ir = rect(icon);
      const nr = rect(num);
      const tir = rect(title);
      const nameRect = rect(name);
      const before = toggle ? getComputedStyle(toggle, '::before') : null;
      const inkCenter = inkCenterOf(title);
      return {
        u,
        visibleInputs: [...root.querySelectorAll('input[type="search"]')].filter((el) => el.getClientRects().length > 0).length,
        toggles: head ? head.querySelectorAll('.dev-search-btn').length : 0,
        aria: toggle?.getAttribute('aria-label') ?? '',
        expanded: toggle?.getAttribute('aria-expanded') ?? '',
        toggleSize: tr ? { w: tr.width, h: tr.height } : null,
        iconSize: ir ? { w: ir.width, h: ir.height } : null,
        style: ts ? {
          bg: ts.backgroundColor,
          borderWidth: ts.borderTopWidth,
          borderStyle: ts.borderTopStyle,
          color: ts.color,
        } : null,
        titleColor: title ? getComputedStyle(title).color : '',
        hit: before && tr ? {
          w: tr.width + Math.abs(parseFloat(before.left)) + Math.abs(parseFloat(before.right)),
          h: tr.height + Math.abs(parseFloat(before.top)) + Math.abs(parseFloat(before.bottom)),
        } : null,
        titleDelta: tr && tir ? Math.abs(center(tr) - center(tir)) : null,
        inkDelta: ir && inkCenter !== null ? Math.abs(center(ir) - inkCenter) : null,
        countDelta: nr && tr ? Math.abs(center(nr) - center(tr)) : null,
        gap: tr && tir ? tr.left - tir.right : null,
        nameHeight: nameRect ? nameRect.height : null,
        headHeight: head ? head.getBoundingClientRect().height : null,
        inNameGroup: !!name?.querySelector('.dev-search-btn'),
        toolsCount: tools ? tools.children.length : -1,
        count: num?.textContent?.trim() ?? '',
        title: title?.textContent?.trim() ?? '',
        hasHint: !!hint,
        overflow: document.documentElement.scrollWidth - window.innerWidth,
        mainOverflow: root.scrollWidth - root.clientWidth,
      };
    })()`);
    assert(
      def.visibleInputs === 0 && def.toggles === 1,
      `移动 ${width}px ≥4 台：默认只显示搜索图标、不常驻输入框`,
      JSON.stringify(def),
    );
    assert(
      def.aria.includes('搜索') && def.aria.includes('IP') && def.expanded === 'false',
      `移动 ${width}px 搜索图标可访问且反映收起态`,
      JSON.stringify(def),
    );
    assert(
      def.toggleSize &&
        def.toggleSize.w >= 24 * def.u - 0.6 &&
        def.toggleSize.w <= 26 * def.u + 0.6 &&
        def.toggleSize.h >= 24 * def.u - 0.6 &&
        def.toggleSize.h <= 26 * def.u + 0.6 &&
        def.iconSize &&
        def.iconSize.w >= 13 * def.u - 0.6 &&
        def.iconSize.w <= 14 * def.u + 0.6 &&
        def.iconSize.h >= 13 * def.u - 0.6 &&
        def.iconSize.h <= 14 * def.u + 0.6 &&
        def.hit && def.hit.w >= 40 * def.u - 0.6 && def.hit.h >= 40 * def.u - 0.6,
      `移动 ${width}px 搜索图标视觉 24–26u、图标 13–14u、触达区域 ≥40u`,
      JSON.stringify({ u: def.u, toggleSize: def.toggleSize, iconSize: def.iconSize, hit: def.hit }),
    );
    assert(
      def.style &&
        def.style.bg === 'rgba(0, 0, 0, 0)' &&
        def.style.borderWidth === '0px' && def.style.borderStyle === 'none' &&
        def.style.color === def.titleColor,
      `移动 ${width}px 搜索图标默认透明无边框、颜色弱化为 --muted`,
      JSON.stringify({ style: def.style, titleColor: def.titleColor }),
    );
    assert(
      def.count === '4 台' && def.title === '已发现设备' && !def.hasHint &&
        def.inNameGroup && def.toolsCount === 1 &&
        def.titleDelta <= 1 && def.inkDelta !== null && def.inkDelta <= 1 &&
        def.countDelta <= 2 && def.nameHeight !== null && Math.abs(def.nameHeight - 18 * def.u) <= 0.6 &&
        def.headHeight !== null && Math.abs(def.headHeight - 46 * def.u) <= 0.8 &&
        def.gap >= 6 * def.u - 0.6 && def.gap <= 8 * def.u + 0.6,
      `移动 ${width}px 标题文字行 18u / 标题盒 46u（有搜索图标不撑高），图标紧邻标题且中心对齐、计数在右`,
      JSON.stringify({ titleDelta: def.titleDelta, inkDelta: def.inkDelta, countDelta: def.countDelta, nameHeight: def.nameHeight, gap: def.gap, u: def.u, inNameGroup: def.inNameGroup, toolsCount: def.toolsCount }),
    );
    assert(def.overflow <= 1 && def.mainOverflow <= 1, `移动 ${width}px 设备页默认态无横向溢出`, JSON.stringify(def));

    await verifySearchOverlayNoReflow(cdp, {
      prefix: `移动 ${width}px 设备页`,
      platform: 'mobile',
      rowId: 'mobileDevSearchRow',
      toggleSel: '.dev-search-btn',
      firstItemSel: '.appmain .card.list .drow',
      titleSel: '.dev-head-name > span:first-child',
      countSel: '.device-tools .num',
    });

    await cdp.click('.dev-search-btn');
    await cdp.waitFor(
      `!!document.querySelector('.dev-search-input') && document.activeElement === document.querySelector('.dev-search-input')`,
      `移动 ${width}px 设备页：点击图标展开并聚焦`,
    );
    const expanded = await cdp.eval(`(() => {
      const root = document.querySelector('.appmain');
      const head = [...root.querySelectorAll('.sec-label')].find((el) => el.querySelector('.dev-head-name'));
      const toggle = head?.querySelector('.dev-search-btn');
      const row = root.querySelector('.dev-search-row');
      const input = root.querySelector('.dev-search-input');
      const ic = root.querySelector('.dev-search-ic');
      const surf = row.querySelector('.dev-search-surface');
      const cs = getComputedStyle(input);
      const scs = getComputedStyle(surf);
      const ir = input.getBoundingClientRect();
      const rr = row.getBoundingClientRect();
      const hr = head.getBoundingClientRect();
      const hs = getComputedStyle(head);
      const padL = parseFloat(hs.paddingLeft) || 0;
      const padR = parseFloat(hs.paddingRight) || 0;
      const icr = ic.getBoundingClientRect();
      const tr = toggle.getBoundingClientRect();
      const firstRow = root.querySelector('.card.list .drow')?.getBoundingClientRect();
      // --u 是未求值的 CSS 表达式，parseFloat 只读得到 1；用 24u 图标按钮实宽反推。
      const u = tr.width > 0 ? tr.width / 24 : 1;
      return {
        u,
        expanded: toggle?.getAttribute('aria-expanded') ?? '',
        active: toggle?.classList.contains('active') ?? false,
        focused: document.activeElement === input,
        placeholder: input.getAttribute('placeholder') ?? '',
        aria: input.getAttribute('aria-label') ?? '',
        height: parseFloat(cs.height),
        radius: parseFloat(cs.borderRadius),
        fontSize: parseFloat(cs.fontSize),
        fontFamily: cs.fontFamily,
        fontWeight: cs.fontWeight,
        lineHeight: parseFloat(cs.lineHeight) || 0,
        paddingTop: parseFloat(cs.paddingTop) || 0,
        paddingBottom: parseFloat(cs.paddingBottom) || 0,
        paddingLeft: parseFloat(cs.paddingLeft),
        paddingRight: parseFloat(cs.paddingRight),
        borderTopWidth: parseFloat(cs.borderTopWidth) || 0,
        borderColor: scs.borderColor,
        boxShadow: scs.boxShadow,
        surfaceRadius: parseFloat(scs.borderRadius),
        rowPosition: getComputedStyle(row).position,
        rowZ: getComputedStyle(row).zIndex,
        inputWidth: ir.width,
        rowWidth: rr.width,
        headWidth: hr.width - padL - padR,
        headLeft: hr.left + padL,
        headRight: hr.right - padR,
        rowLeft: rr.left,
        rowRight: rr.right,
        rowHeight: rr.height,
        rowRadius: parseFloat(getComputedStyle(row).borderRadius),
        rowBottom: rr.bottom,
        rowCenterY: (rr.top + rr.bottom) / 2,
        toggleTop: tr.top,
        toggleBottom: tr.bottom,
        inputLeft: ir.left,
        inputRight: ir.right,
        iconRight: icr.right - ir.left,
        iconSize: (() => { const s = getComputedStyle(ic.querySelector('.ic')); return { w: parseFloat(s.width), h: parseFloat(s.height) }; })(),
        rowTop: rr.top,
        headTop: hr.top,
        headBottom: hr.bottom,
        headHeight: hr.height,
        firstTop: firstRow ? firstRow.top : null,
        bodyFont: getComputedStyle(document.querySelector('.app')).fontFamily,
        inputTop: ir.top,
        inputBottom: ir.bottom,
        overflow: document.documentElement.scrollWidth - window.innerWidth,
        mainOverflow: root.scrollWidth - root.clientWidth,
      };
    })()`);
    assert(
      expanded.expanded === 'true' && expanded.active && expanded.focused,
      `移动 ${width}px 设备页：点击图标展开搜索行并自动聚焦`,
      JSON.stringify(expanded),
    );
    assert(
      expanded.placeholder === '搜索名称 / IP' && expanded.aria.includes('搜索') && expanded.aria.includes('IP'),
      `移动 ${width}px 设备页：搜索框沿用现有 placeholder / aria 文案`,
      JSON.stringify(expanded),
    );
    assert(
      Math.abs(expanded.height - 32 * expanded.u) <= 0.6 &&
        Math.abs(expanded.radius - 8 * expanded.u) <= 0.6 &&
        Math.abs(expanded.fontSize - 12 * expanded.u) <= 0.6 &&
        expanded.fontFamily === expanded.bodyFont &&
        expanded.fontWeight === '400' &&
        Math.abs(expanded.lineHeight - 18 * expanded.u) <= 0.6 &&
        Math.abs(expanded.paddingTop - 7 * expanded.u) <= 0.6 &&
        Math.abs(expanded.paddingBottom - 7 * expanded.u) <= 0.6 &&
        Math.abs(expanded.paddingLeft - 35 * expanded.u) <= 0.6 &&
        Math.abs(expanded.paddingRight - 12 * expanded.u) <= 0.6,
      `移动 ${width}px 设备页：展开输入行高 32u / 圆角 8u / 字号 12u / 正文字体 / 行高 18u / 上下 7u / 左 35u 右 12u 内边距`,
      JSON.stringify(expanded),
    );
    const mobileInputLineCenter = expanded.inputTop + expanded.paddingTop + expanded.lineHeight / 2;
    const mobileToggleCenter = (expanded.toggleTop + expanded.toggleBottom) / 2;
    assert(
      Math.abs(mobileInputLineCenter - (expanded.inputTop + expanded.inputBottom) / 2) <= 0.5 &&
        Math.abs((expanded.inputTop + expanded.inputBottom) / 2 - expanded.rowCenterY) <= 0.5 &&
        Math.abs(expanded.rowCenterY - mobileToggleCenter) <= 0.5 &&
        Math.abs(expanded.rowCenterY - (expanded.headTop + 27 * expanded.u)) <= 0.5,
      `移动 ${width}px 设备页：输入框文字行中心与框中心/搜索行中心/标题文字中心一致（≤0.5px）`,
      JSON.stringify({ lineCenter: mobileInputLineCenter, boxCenter: (expanded.inputTop + expanded.inputBottom) / 2, rowCenterY: expanded.rowCenterY, mobileToggleCenter }),
    );
    const mobileRing = /0px 0px 0px ([\d.]+)px/.exec(expanded.boxShadow);
    assert(
      expanded.boxShadow !== 'none' && mobileRing && Math.abs(parseFloat(mobileRing[1]) - 2 * expanded.u) <= 0.2 &&
        expanded.borderColor !== 'rgb(226, 229, 232)',
      `移动 ${width}px 设备页：聚焦时 --accent 边框 + 2u 焦点环`,
      JSON.stringify({ boxShadow: expanded.boxShadow, borderColor: expanded.borderColor }),
    );
    assert(
      Math.abs(expanded.inputWidth - expanded.rowWidth) <= 1 &&
        Math.abs(expanded.rowWidth - expanded.headWidth) <= 0.6 &&
        Math.abs(expanded.rowLeft - expanded.headLeft) <= 0.6 &&
        Math.abs(expanded.rowRight - expanded.headRight) <= 0.6 &&
        Math.abs(expanded.rowHeight - 32 * expanded.u) <= 0.6 &&
        Math.abs(expanded.rowRadius - 8 * expanded.u) <= 0.6 &&
        Math.abs(expanded.surfaceRadius - 8 * expanded.u) <= 0.6 &&
        expanded.rowPosition === 'absolute' && parseInt(expanded.rowZ, 10) > 0 &&
        Math.abs(expanded.rowCenterY - mobileToggleCenter) <= 0.5 &&
        Math.abs(expanded.rowCenterY - (expanded.headTop + 27 * expanded.u)) <= 0.5 &&
        Math.abs((expanded.rowCenterY - expanded.rowTop) - (expanded.rowBottom - expanded.rowCenterY)) <= 0.1 &&
        Math.abs((expanded.rowCenterY - expanded.rowTop) - 16 * expanded.u) <= 0.1 &&
        Math.abs(expanded.headHeight - 46 * expanded.u) <= 0.8 &&
        Math.abs(expanded.rowTop - expanded.headTop - 11 * expanded.u) <= 0.8 &&
        Math.abs(expanded.headBottom - expanded.rowBottom - 3 * expanded.u) <= 0.8 &&
        Math.abs(expanded.toggleTop - expanded.rowTop - 4 * expanded.u) <= 0.8 &&
        Math.abs(expanded.rowBottom - expanded.toggleBottom - 4 * expanded.u) <= 0.8 &&
        expanded.rowTop >= expanded.headTop - 0.05 && expanded.rowBottom <= expanded.headBottom + 0.05 &&
        expanded.firstTop !== null && expanded.rowBottom <= expanded.firstTop + 0.05 &&
        expanded.firstTop - expanded.rowBottom >= 3 * expanded.u - 0.6 &&
        mobileRing && expanded.firstTop - (expanded.rowBottom + parseFloat(mobileRing[1])) >= 1 * expanded.u - 0.6 &&
        expanded.inputLeft >= expanded.rowLeft - 0.5 &&
        expanded.inputRight <= expanded.rowRight + 0.5,
      `移动 ${width}px 设备页：搜索条为覆盖 46u 标题盒（32u/8u）的绝对定位覆盖层、top=11u 对齐标题文字/图标中心（相对图标上下各 4u、首内容净距 3u、焦点环外 1u）且不遮下方首行`,
      JSON.stringify(expanded),
    );
    assert(
      Math.abs(expanded.iconSize.w - 16 * expanded.u) <= 0.6 &&
        Math.abs(expanded.iconSize.h - 16 * expanded.u) <= 0.6 &&
        expanded.iconRight <= 35 * expanded.u + 0.6,
      `移动 ${width}px 设备页：放大镜 16u 且不压输入文字`,
      JSON.stringify(expanded),
    );
    assert(expanded.overflow <= 1 && expanded.mainOverflow <= 1, `移动 ${width}px 设备页展开态无横向溢出`, JSON.stringify(expanded));

    // 名称过滤 + 清除 ✕
    await cdp.typeInto('.dev-search-input', 'Bob');
    await cdp.waitFor(`document.querySelectorAll('.appmain .drow').length === 1`, `移动 ${width}px 设备页：按名称过滤`);
    const byName = await cdp.eval(`(() => {
      const root = document.querySelector('.appmain');
      const input = root.querySelector('.dev-search-input');
      const clear = root.querySelector('.dev-search-clear');
      const ir = input.getBoundingClientRect();
      const cr = clear?.getBoundingClientRect();
      const cb = clear ? getComputedStyle(clear, '::before') : null;
      const u = parseFloat(getComputedStyle(document.querySelector('.app')).getPropertyValue('--u')) || 1;
      return {
        u,
        count: root.querySelector('.device-tools .num')?.textContent?.trim() ?? '',
        names: [...root.querySelectorAll('.drow .dname')].map((el) => el.textContent?.trim() ?? ''),
        clear: !!clear,
        clearSize: cr ? { w: cr.width, h: cr.height } : null,
        clearHit: cr && cb ? {
          w: cr.width + Math.abs(parseFloat(cb.left)) + Math.abs(parseFloat(cb.right)),
          h: cr.height + Math.abs(parseFloat(cb.top)) + Math.abs(parseFloat(cb.bottom)),
        } : null,
        clearInside: cr ? cr.left >= ir.left - 0.5 && cr.right <= ir.right + 0.5 : false,
        paddingRight: parseFloat(getComputedStyle(input).paddingRight),
        focused: document.activeElement === input,
      };
    })()`);
    assert(
      byName.names.length === 1 && byName.names[0].includes('Bob-Phone') && byName.count === '匹配 1 / 4 台',
      `移动 ${width}px 设备页：输入名称过滤设备并更新匹配计数`,
      JSON.stringify(byName),
    );
    assert(
      byName.clear && byName.focused &&
        byName.clearSize.w >= 28 * byName.u - 0.6 && byName.clearSize.w <= 28 * byName.u + 0.6 &&
        byName.clearHit.w >= 44 * byName.u - 0.6 && byName.clearHit.h >= 44 * byName.u - 0.6 &&
        byName.clearInside && byName.paddingRight >= 40 * byName.u - 0.6,
      `移动 ${width}px 设备页：清除 ✕ 视觉 28u / 触达 44u 且不溢出输入框`,
      JSON.stringify(byName),
    );
    await cdp.click('.dev-search-clear');
    await cdp.waitFor(
      `document.querySelectorAll('.appmain .drow').length === 4 && document.querySelector('.dev-search-input')?.value === '' && document.activeElement === document.querySelector('.dev-search-input')`,
      `移动 ${width}px 设备页：点击清除 ✕ 清空并保持焦点`,
    );

    // 备注 / IP 过滤
    await cdp.typeInto('.dev-search-input', '会议室');
    await cdp.waitFor(`document.querySelectorAll('.appmain .drow').length === 1`, `移动 ${width}px 设备页：按备注过滤`);
    const byRemark = await cdp.eval(`(() => {
      const root = document.querySelector('.appmain');
      return {
        names: [...root.querySelectorAll('.drow .dname')].map((el) => el.textContent?.trim() ?? ''),
        count: root.querySelector('.device-tools .num')?.textContent?.trim() ?? '',
      };
    })()`);
    assert(
      byRemark.names.length === 1 && byRemark.names[0].includes('会议室平板') && byRemark.names[0].includes('Charlie-Tablet') &&
        byRemark.count === '匹配 1 / 4 台',
      `移动 ${width}px 设备页：输入备注过滤设备并更新匹配计数`,
      JSON.stringify(byRemark),
    );
    await cdp.typeInto('.dev-search-input', '192.168.1.50');
    await cdp.waitFor(`document.querySelectorAll('.appmain .drow').length === 1`, `移动 ${width}px 设备页：按 IP 过滤`);
    const byIp = await cdp.eval(`(() => {
      const root = document.querySelector('.appmain');
      return {
        names: [...root.querySelectorAll('.drow .dname')].map((el) => el.textContent?.trim() ?? ''),
        count: root.querySelector('.device-tools .num')?.textContent?.trim() ?? '',
      };
    })()`);
    assert(
      byIp.names.length === 1 && byIp.names[0].includes('Dave-NAS') && byIp.count === '匹配 1 / 4 台',
      `移动 ${width}px 设备页：输入 IP:端口过滤设备并更新匹配计数`,
      JSON.stringify(byIp),
    );

    // 无结果空态 + 清除搜索
    await cdp.typeInto('.dev-search-input', '不存在的设备');
    await cdp.waitFor(`!!document.querySelector('.appmain .empty-state')`, `移动 ${width}px 设备页：无结果空态`);
    const noHit = await cdp.eval(`(() => {
      const root = document.querySelector('.appmain');
      return {
        title: root.querySelector('.empty-state .es-title')?.textContent?.trim() ?? '',
        sub: root.querySelector('.empty-state .es-sub')?.textContent?.trim() ?? '',
        button: root.querySelector('.empty-state .es-action button')?.textContent?.trim() ?? '',
        count: root.querySelector('.device-tools .num')?.textContent?.trim() ?? '',
        rows: root.querySelectorAll('.drow').length,
        open: !!root.querySelector('.dev-search-input'),
      };
    })()`);
    assert(
      noHit.title === '没有匹配「不存在的设备」的设备' && noHit.sub.includes('4 台都没命中') &&
        noHit.button === '清除搜索' && noHit.rows === 0 && noHit.count === '匹配 0 / 4 台' && noHit.open,
      `移动 ${width}px 设备页：无匹配时沿用空结果态与清除搜索按钮`,
      JSON.stringify(noHit),
    );
    await cdp.click('.appmain .empty-state .es-action button');
    await cdp.waitFor(
      `document.querySelectorAll('.appmain .drow').length === 4 && document.querySelector('.dev-search-input')?.value === '' && document.activeElement === document.querySelector('.dev-search-input')`,
      `移动 ${width}px 设备页：空态清除搜索后恢复列表并保持焦点`,
    );

    // Esc：非空 → 清空保持；空 → 收起并还焦点给图标
    await cdp.typeInto('.dev-search-input', 'Bob');
    await cdp.waitFor(`document.querySelectorAll('.appmain .drow').length === 1`, `移动 ${width}px 设备页：Esc 前过滤`);
    await cdp.pressKey('Escape');
    await cdp.waitFor(
      `document.querySelector('.dev-search-input')?.value === '' && document.querySelectorAll('.appmain .drow').length === 4`,
      `移动 ${width}px 设备页：Esc 清空查询`,
    );
    const escNonEmpty = await cdp.eval(`(() => {
      const root = document.querySelector('.appmain');
      const input = root.querySelector('.dev-search-input');
      return {
        open: !!input,
        focused: document.activeElement === input,
        expanded: root.querySelector('.dev-search-btn')?.getAttribute('aria-expanded') ?? '',
        count: root.querySelector('.device-tools .num')?.textContent?.trim() ?? '',
        clear: !!root.querySelector('.dev-search-clear'),
        clearLabel: root.querySelector('.dev-search-clear')?.getAttribute('aria-label') ?? '',
      };
    })()`);
    assert(
      escNonEmpty.open && escNonEmpty.focused && escNonEmpty.expanded === 'true' && escNonEmpty.count === '4 台' && escNonEmpty.clear && escNonEmpty.clearLabel === '收起搜索',
      `移动 ${width}px 设备页：Esc 非空时先清空并保持展开聚焦`,
      JSON.stringify(escNonEmpty),
    );
    await cdp.pressKey('Escape');
    await cdp.waitFor(
      `!document.querySelector('.dev-search-input') && document.activeElement === document.querySelector('.dev-search-btn')`,
      `移动 ${width}px 设备页：Esc 空时收起并还原焦点`,
    );
    const escEmpty = await cdp.eval(`(() => {
      const root = document.querySelector('.appmain');
      const toggle = root.querySelector('.dev-search-btn');
      return {
        input: !!root.querySelector('.dev-search-input'),
        expanded: toggle?.getAttribute('aria-expanded') ?? '',
        focusedIcon: document.activeElement === toggle,
        rows: root.querySelectorAll('.drow').length,
        count: root.querySelector('.device-tools .num')?.textContent?.trim() ?? '',
      };
    })()`);
    assert(
      !escEmpty.input && escEmpty.expanded === 'false' && escEmpty.focusedIcon &&
        escEmpty.rows === 4 && escEmpty.count === '4 台',
      `移动 ${width}px 设备页：Esc 为空时收起搜索行并把焦点还给图标`,
      JSON.stringify(escEmpty),
    );

    // 失焦且空 → 自动收起（点覆盖层外空白）
    await cdp.click('.dev-search-btn');
    await cdp.waitFor(`document.activeElement === document.querySelector('.dev-search-input')`, `移动 ${width}px 设备页：再次展开（失焦测试）`);
    await clickOutsideSearchOverlay(cdp, '#mobileDevSearchRow');
    await cdp.waitFor(`!document.querySelector('.dev-search-input')`, `移动 ${width}px 设备页：失焦且空自动收起`);
    const blurEmptyMobile = await cdp.eval(`({
      input: !!document.querySelector('.dev-search-input'),
      expanded: document.querySelector('.dev-search-btn')?.getAttribute('aria-expanded') ?? '',
      focusedIcon: document.activeElement === document.querySelector('.dev-search-btn'),
      rows: document.querySelectorAll('.appmain .drow').length,
    })`);
    assert(
      !blurEmptyMobile.input && blurEmptyMobile.expanded === 'false' && !blurEmptyMobile.focusedIcon && blurEmptyMobile.rows === 4,
      `移动 ${width}px 设备页：输入框失焦且 query 为空时自动收起（不抢焦点）`,
      JSON.stringify(blurEmptyMobile),
    );
    // query 非空失焦 → 不收起
    await cdp.click('.dev-search-btn');
    await cdp.waitFor(`document.activeElement === document.querySelector('.dev-search-input')`, `移动 ${width}px 设备页：展开（非空失焦测试）`);
    await cdp.typeInto('.dev-search-input', 'Bob');
    await cdp.waitFor(`document.querySelectorAll('.appmain .drow').length === 1`, `移动 ${width}px 设备页：非空失焦前过滤`);
    await clickOutsideSearchOverlay(cdp, '#mobileDevSearchRow');
    await sleep(150);
    const blurNonEmpty = await cdp.eval(`(() => {
      const root = document.querySelector('.appmain');
      const input = root.querySelector('.dev-search-input');
      return {
        open: !!input,
        focused: document.activeElement === input,
        value: input?.value ?? '',
        rows: root.querySelectorAll('.drow').length,
        count: root.querySelector('.device-tools .num')?.textContent?.trim() ?? '',
      };
    })()`);
    assert(
      blurNonEmpty.open && !blurNonEmpty.focused && blurNonEmpty.value === 'Bob' &&
        blurNonEmpty.rows === 1 && blurNonEmpty.count === '匹配 1 / 4 台',
      `移动 ${width}px 设备页：query 非空时失焦不收起`,
      JSON.stringify(blurNonEmpty),
    );
    // ✕ 两态：非空先清空并保持展开聚焦；空态再点收起并清空
    await cdp.click('.dev-search-clear');
    await cdp.waitFor(
      `document.querySelectorAll('.appmain .drow').length === 4 && document.querySelector('.dev-search-input')?.value === '' && document.activeElement === document.querySelector('.dev-search-input') && document.querySelector('.dev-search-clear')?.getAttribute('aria-label') === '收起搜索'`,
      `移动 ${width}px 设备页：非空 ✕ 清空并保持展开聚焦`,
    );
    await cdp.click('.dev-search-clear');
    await cdp.waitFor(
      `!document.querySelector('.dev-search-input') && document.activeElement === document.querySelector('.dev-search-btn') && document.querySelectorAll('.appmain .drow').length === 4`,
      `移动 ${width}px 设备页：空态 ✕ 收起并清空`,
    );
    const toggledClose = await cdp.eval(`(() => {
      const root = document.querySelector('.appmain');
      return {
        input: !!root.querySelector('.dev-search-input'),
        expanded: root.querySelector('.dev-search-btn')?.getAttribute('aria-expanded') ?? '',
        focusedIcon: document.activeElement === root.querySelector('.dev-search-btn'),
        rows: root.querySelectorAll('.drow').length,
        count: root.querySelector('.device-tools .num')?.textContent?.trim() ?? '',
        overflow: document.documentElement.scrollWidth - window.innerWidth,
      };
    })()`);
    assert(
      !toggledClose.input && toggledClose.expanded === 'false' && toggledClose.focusedIcon && toggledClose.rows === 4 &&
        toggledClose.count === '4 台' && toggledClose.overflow <= 1,
      `移动 ${width}px 设备页：空态 ✕ 收起并清空 query、焦点还原图标`,
      JSON.stringify(toggledClose),
    );

    assert(cdp.errors.length === 0, `移动 ${width}px 设备页搜索流程无未捕获异常`, cdp.errors.join('; '));
    assert(cdp.consoleErrors.length === 0, `移动 ${width}px 设备页搜索流程无 console.error`, cdp.consoleErrors.join('; '));
  } catch (err) {
    await logScenarioDiagnostics(cdp);
    throw err;
  } finally {
    await cdp.close();
  }
}

// ── 搜索标题行 / 搜索行与下方内容间距（设备页基准，桌面 488 + 移动 393/360）──

const SPACING_TOL = 1; // 允许误差：桌面 1px / 移动 1u
// 统一标题盒：上 18 + 文字行 18 + 下 10 = 46。关闭态文字行底距内容 10、24px/24u 图标底距内容 7；
// 展开搜索行 32/32u 中心对齐标题文字/图标中心线（top=11/11u）：相对图标上下各多 4/4u、
// 底距内容 3/3u、2px/2u 焦点环外 1/1u。
const SPACING_BASE = {
  titleGap: 10,
  iconGap: 7,
  openRowGap: 3,
  ringGap: 1,
  headerHeight: 46,
  rowTopGap: 11,
  rowBottomGap: 3,
  rowHeight: 32,
  iconSideGap: 4,
  centerTol: 0.5,
};
const spacingNear = (a, b, tol = SPACING_TOL) =>
  typeof a === 'number' && typeof b === 'number' && Number.isFinite(a) && Number.isFinite(b) && Math.abs(a - b) <= tol;
const spacingAligned = (m) =>
  typeof m.rowCenterToTitle === 'number' && Number.isFinite(m.rowCenterToTitle) && Math.abs(m.rowCenterToTitle) <= SPACING_BASE.centerTol &&
  typeof m.rowCenterToToggle === 'number' && Number.isFinite(m.rowCenterToToggle) && Math.abs(m.rowCenterToToggle) <= SPACING_BASE.centerTol &&
  spacingNear(m.rowHeight, SPACING_BASE.rowHeight, 0.6) &&
  spacingNear(m.iconTopGap, SPACING_BASE.iconSideGap, 0.6) &&
  spacingNear(m.iconBottomGap, SPACING_BASE.iconSideGap, 0.6);

/**
 * 间距快照：标题行（`.ua-section-head` / `.dev-label` / `.sec-label`）之后第一个可见兄弟
 * 视作首个内容元素（列表卡片 / 空态容器 / 行内搜索结果容器）。同时记录标题文字行、
 * 24px/24u 搜索图标（反推 u）、32px/32u 搜索行、容器首个子元素与首条结果（可见）。
 */
async function searchSpacingSnapshot(cdp, cfg) {
  return cdp.eval(`(() => {
    const cfg = ${JSON.stringify(cfg)};
    const visible = (el) => {
      if (!el) return false;
      const r = el.getBoundingClientRect();
      return r.width > 0 && r.height > 0 && el.getClientRects().length > 0;
    };
    const rect = (el) => {
      if (!el) return null;
      const r = el.getBoundingClientRect();
      return { top: r.top, bottom: r.bottom, left: r.left, right: r.right, width: r.width, height: r.height };
    };
    const toggle = document.querySelector(cfg.toggleSel);
    const header = toggle?.closest('.ua-section-head, .dev-label, .sec-label') ?? null;
    const text = document.querySelector(cfg.textSel);
    const textLine = (() => {
      if (!text) return null;
      const range = document.createRange();
      range.selectNodeContents(text);
      const rr = range.getBoundingClientRect();
      const lh = parseFloat(getComputedStyle(text).lineHeight);
      const half = Math.max(0, (lh - rr.height) / 2);
      return { top: rr.top - half, bottom: rr.bottom + half, center: rr.top - half + lh / 2 };
    })();
    const row = document.querySelector('#' + cfg.rowId);
    let next = header?.nextElementSibling ?? null;
    while (next && !visible(next)) next = next.nextElementSibling;
    const innerFirst = next?.firstElementChild && visible(next.firstElementChild) ? next.firstElementChild : null;
    const firstResult = cfg.resultSel
      ? [...document.querySelectorAll(cfg.resultSel)].find(visible) ?? null
      : null;
    const main = document.querySelector(cfg.mobile ? '.appmain' : '.ua-main');
    const inviteList = cfg.inviteListSel ? [...document.querySelectorAll(cfg.inviteListSel)].find(visible) ?? null : null;
    const inviteHeader = inviteList?.previousElementSibling ?? null;
    const inviteCard = inviteList ? [...inviteList.querySelectorAll('.g-invite-card')].find(visible) ?? null : null;
    const tr = rect(toggle);
    return {
      scale: cfg.mobile ? (tr && tr.width > 0 ? tr.width / 24 : 1) : 1,
      header: rect(header),
      text: rect(text),
      textLine,
      toggle: tr,
      row: rect(row),
      next: rect(next),
      nextClass: next ? next.tagName + '.' + String(next.className) : '',
      innerFirst: rect(innerFirst),
      innerFirstClass: innerFirst ? innerFirst.tagName + '.' + String(innerFirst.className) : '',
      firstResult: rect(firstResult),
      inviteList: rect(inviteList),
      inviteHeader: rect(inviteHeader),
      inviteCard: rect(inviteCard),
      pageOverflow: document.documentElement.scrollWidth - window.innerWidth,
      mainOverflow: main ? main.scrollWidth - main.clientWidth : 0,
    };
  })()`);
}

function spacingMetrics(snap, mobile) {
  const scale = mobile ? (snap.scale > 0 ? snap.scale : 1) : 1;
  const gapToNext = (el) => (el && snap.next ? (snap.next.top - el.bottom) / scale : null);
  return {
    scale,
    titleGap: gapToNext(snap.text),
    iconGap: gapToNext(snap.toggle),
    rowGap: snap.row && snap.next ? (snap.next.top - snap.row.bottom) / scale : null,
    ringGap: snap.row && snap.next ? (snap.next.top - (snap.row.bottom + 2 * scale)) / scale : null,
    rowTopGap: snap.row && snap.header ? (snap.row.top - snap.header.top) / scale : null,
    rowBottomGap: snap.row && snap.header ? (snap.header.bottom - snap.row.bottom) / scale : null,
    rowHeight: snap.row ? snap.row.height / scale : null,
    rowCenterToTitle: snap.row && snap.textLine
      ? Math.abs((snap.row.top + snap.row.bottom) / 2 - snap.textLine.center) / scale
      : null,
    rowCenterToToggle: snap.row && snap.toggle
      ? Math.abs((snap.row.top + snap.row.bottom) / 2 - (snap.toggle.top + snap.toggle.bottom) / 2) / scale
      : null,
    iconTopGap: snap.row && snap.toggle ? (snap.toggle.top - snap.row.top) / scale : null,
    iconBottomGap: snap.row && snap.toggle ? (snap.row.bottom - snap.toggle.bottom) / scale : null,
    rowInsideHeader: !!(snap.row && snap.header && snap.row.top >= snap.header.top - 0.05 && snap.row.bottom <= snap.header.bottom + 0.05),
    innerRowGap: snap.row && snap.innerFirst ? (snap.innerFirst.top - snap.row.bottom) / scale : null,
    firstResultGap: snap.row && snap.firstResult ? (snap.firstResult.top - snap.row.bottom) / scale : null,
    headerHeight: snap.header ? snap.header.height / scale : null,
    nextTop: snap.next ? snap.next.top : null,
    hasNext: !!snap.next,
    hasRow: !!snap.row,
    pageOverflow: snap.pageOverflow,
    mainOverflow: snap.mainOverflow,
  };
}

/** 走一遍默认态 → 展开（空 query）→ 过滤 → 空结果 → Esc 清空 → Esc 收起。 */
async function runSearchSpacingFlow(cdp, cfg) {
  const rowSel = `#${cfg.rowId}`;
  const inputSel = `${rowSel} ${cfg.mobile ? '.dev-search-input' : '.ua-dev-search-input'}`;
  const states = {};
  states.closed = await searchSpacingSnapshot(cdp, cfg);
  await cdp.click(cfg.toggleSel);
  await cdp.waitFor(
    `!!document.querySelector(${JSON.stringify(rowSel)}) && document.activeElement === document.querySelector(${JSON.stringify(inputSel)})`,
    `${cfg.prefix}：搜索行展开并聚焦`,
  );
  states.openEmpty = await searchSpacingSnapshot(cdp, cfg);
  await cdp.typeInto(inputSel, cfg.filterQuery);
  await cdp.waitFor(cfg.resultWait, `${cfg.prefix}：输入过滤出现结果`);
  await cdp.waitFor(`!document.querySelector('.ua-file-search-status, .file-search-status')`, `${cfg.prefix}：递归搜索结束`, 8000);
  states.query = await searchSpacingSnapshot(cdp, cfg);
  await cdp.typeInto(inputSel, cfg.emptyQuery);
  await cdp.waitFor(cfg.emptyWait, `${cfg.prefix}：空结果态出现`);
  await cdp.waitFor(`!document.querySelector('.ua-file-search-status, .file-search-status')`, `${cfg.prefix}：空结果递归搜索结束`, 8000);
  states.noResult = await searchSpacingSnapshot(cdp, cfg);
  await cdp.pressKey('Escape');
  await sleep(60);
  await cdp.pressKey('Escape');
  await cdp.waitFor(`!document.querySelector(${JSON.stringify(rowSel)})`, `${cfg.prefix}：Esc 收起搜索行`);
  states.closedAgain = await searchSpacingSnapshot(cdp, cfg);
  return states;
}

function assertSpacingBaseline(states, cfg) {
  const closed = spacingMetrics(states.closed, cfg.mobile);
  const open = spacingMetrics(states.openEmpty, cfg.mobile);
  const query = spacingMetrics(states.query, cfg.mobile);
  const noResult = spacingMetrics(states.noResult, cfg.mobile);
  assert(
    spacingNear(closed.titleGap, SPACING_BASE.titleGap) &&
      spacingNear(closed.iconGap, SPACING_BASE.iconGap) &&
      spacingNear(closed.headerHeight, SPACING_BASE.headerHeight) &&
      spacingNear(open.rowGap, SPACING_BASE.openRowGap) &&
      open.rowGap >= SPACING_BASE.openRowGap - 0.6 &&
      spacingNear(open.ringGap, SPACING_BASE.ringGap) &&
      open.ringGap >= SPACING_BASE.ringGap - 0.6 &&
      spacingNear(open.headerHeight, SPACING_BASE.headerHeight) &&
      spacingNear(open.rowTopGap, SPACING_BASE.rowTopGap) &&
      spacingNear(open.rowBottomGap, SPACING_BASE.rowBottomGap) &&
      spacingAligned(open) &&
      open.rowInsideHeader &&
      spacingNear(query.rowGap, SPACING_BASE.openRowGap) &&
      query.rowGap >= SPACING_BASE.openRowGap - 0.6 &&
      spacingNear(query.ringGap, SPACING_BASE.ringGap) &&
      spacingAligned(query) &&
      spacingNear(noResult.rowGap, SPACING_BASE.openRowGap) &&
      spacingAligned(noResult),
    `${cfg.prefix}：设备页基准间距（标题盒 46；关闭 文字行 10 / 图标 7；展开 32 高搜索行 top=11、对齐标题中心、相对图标上下各 4、底净距 3 / 焦点环外 1）`,
    JSON.stringify({ closed, open, query, noResult }),
  );
  return { closed, open, query, noResult };
}

function assertSpacingFlow(states, base, cfg) {
  const p = cfg.prefix;
  const closed = spacingMetrics(states.closed, cfg.mobile);
  const open = spacingMetrics(states.openEmpty, cfg.mobile);
  const query = spacingMetrics(states.query, cfg.mobile);
  const noResult = spacingMetrics(states.noResult, cfg.mobile);
  const again = spacingMetrics(states.closedAgain, cfg.mobile);
  assert(
    spacingNear(closed.titleGap, base.closed.titleGap) &&
      spacingNear(closed.iconGap, base.closed.iconGap) &&
      spacingNear(closed.headerHeight, base.closed.headerHeight) &&
      closed.hasNext &&
      closed.pageOverflow <= 1 && closed.mainOverflow <= 1,
    `${p}：关闭态标题文字/图标行底 → 首内容顶与设备页一致`,
    JSON.stringify({ closed, base: base.closed }),
  );
  assert(
    open.hasNext && open.hasRow &&
      spacingNear(open.rowGap, base.open.rowGap) &&
      open.rowGap >= SPACING_BASE.openRowGap - 0.6 &&
      spacingNear(open.ringGap, base.open.ringGap) &&
      open.ringGap >= SPACING_BASE.ringGap - 0.6 &&
      spacingNear(open.titleGap, base.closed.titleGap) &&
      spacingNear(open.iconGap, base.closed.iconGap) &&
      spacingNear(open.headerHeight, base.open.headerHeight) &&
      spacingNear(open.rowTopGap, base.open.rowTopGap) &&
      spacingNear(open.rowBottomGap, base.open.rowBottomGap) &&
      spacingAligned(open) &&
      open.rowInsideHeader &&
      states.openEmpty.row.bottom <= states.openEmpty.next.top + 0.05 &&
      Math.abs(states.openEmpty.header.height - states.closed.header.height) <= 0.01 &&
      Math.abs(open.nextTop - closed.nextTop) <= 0.01 &&
      open.pageOverflow <= 1 && open.mainOverflow <= 1,
    `${p}：展开空 query 搜索行 32 在 46/46u 标题盒内 top=11 对齐标题中心（相对图标上下各 4）且底 → 首内容顶净距 3 / 焦点环外 1（不压内容、标题行高与首行 top 不变）`,
    JSON.stringify({ open, closed, base: base.open, row: states.openEmpty.row, next: states.openEmpty.next, header: states.openEmpty.header }),
  );
  const innerOk = cfg.convoResults
    ? spacingNear(query.innerRowGap, base.query.rowGap)
    : spacingNear(query.innerRowGap, base.query.innerRowGap);
  assert(
    query.hasNext && query.hasRow &&
      spacingNear(query.rowGap, base.query.rowGap) &&
      query.rowGap >= SPACING_BASE.openRowGap - 0.6 &&
      spacingNear(query.ringGap, base.query.ringGap) &&
      spacingNear(query.titleGap, base.closed.titleGap) &&
      spacingNear(query.iconGap, base.closed.iconGap) &&
      spacingAligned(query) &&
      innerOk &&
      query.firstResultGap !== null && query.firstResultGap >= 0 &&
      Math.abs(states.query.header.height - states.closed.header.height) <= 0.01 &&
      query.pageOverflow <= 1 && query.mainOverflow <= 1,
    `${p}：过滤态搜索行/结果容器 → 首个内容/首条结果与设备页一致且不被遮挡`,
    JSON.stringify({ query, base: base.query, nextClass: states.query.nextClass, innerFirstClass: states.query.innerFirstClass }),
  );
  const noResInnerOk = !cfg.convoResults || spacingNear(noResult.innerRowGap, base.noResult.rowGap);
  assert(
    noResult.hasNext && noResult.hasRow &&
      spacingNear(noResult.rowGap, base.noResult.rowGap) &&
      spacingNear(noResult.ringGap, base.noResult.ringGap) &&
      spacingNear(noResult.titleGap, base.closed.titleGap) &&
      spacingNear(noResult.iconGap, base.closed.iconGap) &&
      spacingAligned(noResult) &&
      noResInnerOk &&
      Math.abs(states.noResult.header.height - states.closed.header.height) <= 0.01 &&
      noResult.pageOverflow <= 1 && noResult.mainOverflow <= 1,
    `${p}：空结果态搜索行底 → 空态容器顶与设备页一致（不塌陷）`,
    JSON.stringify({ noResult, base: base.noResult, nextClass: states.noResult.nextClass, innerFirstClass: states.noResult.innerFirstClass }),
  );
  assert(
    spacingNear(again.titleGap, base.closed.titleGap) &&
      spacingNear(again.iconGap, base.closed.iconGap) &&
      !states.closedAgain.row &&
      Math.abs(states.closedAgain.header.height - states.closed.header.height) <= 0.01 &&
      Math.abs(again.nextTop - closed.nextTop) <= 0.01 &&
      again.pageOverflow <= 1 && again.mainOverflow <= 1,
    `${p}：Esc 收起后标题行高与下方首内容位置与展开前一致、无横向溢出`,
    JSON.stringify({ again, closed }),
  );
  if (cfg.inviteListSel) {
    const ic = states.closed.inviteList;
    const ih = states.closed.inviteHeader;
    const oi = states.openEmpty.inviteList;
    const ai = states.closedAgain.inviteList;
    assert(
      ic && ih && states.closed.inviteCard &&
        Math.abs(ic.top - ih.bottom) <= SPACING_TOL &&
        oi && Math.abs(oi.top - ic.top) <= 0.01 &&
        !states.query.inviteList && !states.noResult.inviteList &&
        ai && Math.abs(ai.top - ic.top) <= 0.01,
      `${p}：群邀请头部间距不变、展开与清空恢复不移动群邀请、查询非空时隐藏`,
      JSON.stringify({
        closed: { inviteHeaderBottom: ih?.bottom, inviteListTop: ic?.top, inviteCardTop: states.closed.inviteCard?.top },
        open: { inviteListTop: oi?.top },
        query: states.query.inviteList,
        noResult: states.noResult.inviteList,
        closedAgain: { inviteListTop: ai?.top },
      }),
    );
  }
}

async function scenarioSearchSpacing(browser, desktopUrl, mobileUrl) {
  console.log('\n--- 搜索标题行 / 搜索行与下方内容间距（桌面 488 + 移动 393/360）---');

  const desktopDeviceCfg = {
    prefix: '桌面 488 设备页(基准)',
    mobile: false,
    toggleSel: '.ua-device-list .ua-dev-search-btn',
    rowId: 'devSearchRow',
    textSel: '.ua-device-list .dev-label .ll-text',
    resultSel: '.ua-device-list .device-row',
    filterQuery: 'Bob',
    resultWait: `document.querySelectorAll('.ua-device-list .device-row').length === 1`,
    emptyQuery: 'zzzz设备',
    emptyWait: `[...document.querySelectorAll('.ua-device-list .empty-state')].some((el) => el.getClientRects().length > 0)`,
  };
  const desktopInboxCfg = {
    prefix: '桌面 488 收件',
    mobile: false,
    toggleSel: '.ua-inbox .ua-dev-search-btn',
    rowId: 'inboxSearchRow',
    textSel: '.ua-inbox .ua-title-text',
    resultSel: '.ua-inbox .ua-received:not(.ua-inbox-children *):not([hidden] *)',
    filterQuery: '季度',
    resultWait: `document.querySelectorAll('.ua-inbox .ua-received:not(.ua-inbox-children *):not([hidden] *)').length === 1`,
    emptyQuery: '不存在zzz',
    emptyWait: `[...document.querySelectorAll('.ua-inbox .empty-state')].some((el) => el.getClientRects().length > 0)`,
  };
  const desktopLocalCfg = {
    prefix: '桌面 488 本机',
    mobile: false,
    toggleSel: '.ua-local .ua-dev-search-btn',
    rowId: 'localShareSearchRow',
    textSel: '.ua-local .ua-title-text',
    resultSel: '.ua-local .ua-share-item:not([hidden] *)',
    filterQuery: '项目',
    resultWait: `document.querySelectorAll('.ua-local .ua-share-item:not([hidden] *)').length === 1`,
    emptyQuery: '不存在zzz',
    emptyWait: `[...document.querySelectorAll('.ua-local .empty-state')].some((el) => el.getClientRects().length > 0)`,
  };
  const desktopBrowseCfg = {
    prefix: '桌面 488 浏览',
    mobile: false,
    toggleSel: '.ua-browse .ua-dev-search-btn',
    rowId: 'browseShareSearchRow',
    textSel: '.ua-browse .ua-title-text',
    resultSel: '.ua-browse .share-item:not([hidden] *)',
    filterQuery: '报告',
    resultWait: `document.querySelectorAll('.ua-browse .share-item:not([hidden] *)').length === 1`,
    emptyQuery: '不存在zzz',
    emptyWait: `[...document.querySelectorAll('.ua-browse .empty-state')].some((el) => el.getClientRects().length > 0)`,
  };
  const desktopConvosCfg = {
    prefix: '桌面 488 会话',
    mobile: false,
    toggleSel: '.ua-convos-head .ua-dev-search-btn',
    rowId: 'convoSearchRow',
    textSel: '.ua-convos-head .ua-title-text',
    resultSel: '#convoSearchResults .cs-row',
    filterQuery: '报告',
    resultWait: `document.querySelectorAll('#convoSearchResults .cs-row').length > 0`,
    emptyQuery: 'zzzz-no-hit',
    emptyWait: `[...document.querySelectorAll('#convoSearchResults .cs-empty')].some((el) => el.getClientRects().length > 0)`,
    convoResults: true,
  };
  const desktopConvosInvitesCfg = {
    ...desktopConvosCfg,
    prefix: '桌面 488 会话(群邀请)',
    inviteListSel: '.ua-invite-list',
  };

  // 桌面 488：设备基准 + 收件/本机/浏览
  let desktopBase = null;
  {
    const { cdp } = await openPage(browser, desktopUrl, 'desktop', 488, 660, { devices: DEVICE_SEARCH_FIXTURE });
    try {
      await cdp.click('.orb');
      await cdp.waitFor(`document.querySelector('.orb-stage')?.classList.contains('open')`, '间距桌面：面板展开');
      await cdp.click('.ua-tab', 2);
      await cdp.waitFor(`document.querySelectorAll('.ua-device-list .device-row').length === 4`, '间距桌面：设备列表');
      const deviceStates = await runSearchSpacingFlow(cdp, desktopDeviceCfg);
      desktopBase = assertSpacingBaseline(deviceStates, desktopDeviceCfg);
      assertSpacingFlow(deviceStates, desktopBase, desktopDeviceCfg);

      await openDesktopFilesTab(cdp, 0);
      await cdp.waitFor(`document.querySelectorAll('.ua-inbox .ua-received').length === 4`, '间距桌面：收件 4 条');
      assertSpacingFlow(await runSearchSpacingFlow(cdp, desktopInboxCfg), desktopBase, desktopInboxCfg);
      await cdp.click('.ua-seg', 1);
      await cdp.waitFor(`document.querySelectorAll('.ua-local .ua-share-item').length === 4`, '间距桌面：本机 4 条');
      assertSpacingFlow(await runSearchSpacingFlow(cdp, desktopLocalCfg), desktopBase, desktopLocalCfg);
      await cdp.click('.ua-seg', 2);
      await cdp.waitFor(`document.querySelectorAll('.ua-browse .share-item').length === 4`, '间距桌面：浏览 4 条');
      assertSpacingFlow(await runSearchSpacingFlow(cdp, desktopBrowseCfg), desktopBase, desktopBrowseCfg);
      assert(cdp.errors.length === 0 && cdp.consoleErrors.length === 0, '间距桌面文件页：无异常与 console.error', cdp.errors.concat(cdp.consoleErrors).join('; '));
    } catch (err) {
      await logScenarioDiagnostics(cdp);
      throw err;
    } finally {
      await cdp.close();
    }
  }
  // 桌面 488：会话（无邀请 / 有邀请），复用同一视口的设备页基准
  for (const [cfg, withInvites] of [[desktopConvosCfg, false], [desktopConvosInvitesCfg, true]]) {
    const options = { devices: DEVICE_SEARCH_FIXTURE };
    if (withInvites) options.pendingGroups = CONVO_SEARCH_INVITE_FIXTURE;
    const { cdp } = await openPage(browser, desktopUrl, 'desktop', 488, 660, options);
    try {
      await cdp.click('.orb');
      await cdp.waitFor(`document.querySelector('.orb-stage')?.classList.contains('open')`, `${cfg.prefix}：面板展开`);
      await cdp.waitFor(
        withInvites
          ? `!!document.querySelector('.g-invite-card') && document.querySelectorAll('.ua-convo').length >= 2`
          : `document.querySelectorAll('.ua-convo').length >= 2`,
        `${cfg.prefix}：会话列表就绪`,
      );
      assertSpacingFlow(await runSearchSpacingFlow(cdp, cfg), desktopBase, cfg);
      assert(cdp.errors.length === 0 && cdp.consoleErrors.length === 0, `${cfg.prefix}：无异常与 console.error`, cdp.errors.concat(cdp.consoleErrors).join('; '));
    } catch (err) {
      await logScenarioDiagnostics(cdp);
      throw err;
    } finally {
      await cdp.close();
    }
  }

  // 移动 393 / 360：设备基准 + 文件三页签 + 会话（无邀请 / 有邀请）
  for (const [width, height] of [[393, 852], [360, 780]]) {
    const mobileDeviceCfg = {
      prefix: `移动 ${width} 设备页(基准)`,
      mobile: true,
      toggleSel: '.appmain .dev-search-btn',
      rowId: 'mobileDevSearchRow',
      textSel: '.appmain .dev-head-name > span:first-child',
      resultSel: '.appmain .drow',
      filterQuery: 'Bob',
      resultWait: `document.querySelectorAll('.appmain .drow').length === 1`,
      emptyQuery: 'zzzz设备',
      emptyWait: `[...document.querySelectorAll('.appmain .empty-state')].some((el) => el.getClientRects().length > 0)`,
    };
    const mobileInboxCfg = {
      prefix: `移动 ${width} 收件`,
      mobile: true,
      toggleSel: '.appmain .sec-title .dev-search-btn',
      rowId: 'mobileInboxSearchRow',
      textSel: '.appmain .sec-title > span:first-child',
      resultSel: '.appmain .inbox-node:not(.nested):not([hidden] *)',
      filterQuery: '季度',
      resultWait: `document.querySelectorAll('.appmain .inbox-node:not(.nested):not([hidden] *)').length === 1`,
      emptyQuery: '不存在zzz',
      emptyWait: `[...document.querySelectorAll('.appmain .empty-state')].some((el) => el.getClientRects().length > 0)`,
    };
    const mobileLocalCfg = {
      prefix: `移动 ${width} 本机`,
      mobile: true,
      toggleSel: '.appmain .sec-title .dev-search-btn',
      rowId: 'mobileLocalSearchRow',
      textSel: '.appmain .sec-title > span:first-child',
      resultSel: '.appmain .litem:not([hidden] *)',
      filterQuery: '项目',
      resultWait: `document.querySelectorAll('.appmain .litem:not([hidden] *)').length === 1`,
      emptyQuery: '不存在zzz',
      emptyWait: `[...document.querySelectorAll('.appmain .empty-state')].some((el) => el.getClientRects().length > 0)`,
    };
    const mobileBrowseCfg = {
      prefix: `移动 ${width} 浏览`,
      mobile: true,
      toggleSel: '.appmain .sec-title .dev-search-btn',
      rowId: 'mobileBrowseSearchRow',
      textSel: '.appmain .sec-title > span:first-child',
      resultSel: '.appmain .card.list > .noderow:not([hidden] *)',
      filterQuery: '报告',
      resultWait: `document.querySelectorAll('.appmain .card.list > .noderow:not([hidden] *)').length === 1`,
      emptyQuery: '不存在zzz',
      emptyWait: `[...document.querySelectorAll('.appmain .empty-state')].some((el) => el.getClientRects().length > 0)`,
    };
    const mobileConvosCfg = {
      prefix: `移动 ${width} 会话`,
      mobile: true,
      toggleSel: '.body .sec-title .dev-search-btn',
      rowId: 'mobileConvoSearchRow',
      textSel: '.body .sec-title > span:first-child',
      resultSel: '#mobileConvoSearchResults .cs-row',
      filterQuery: '报告',
      resultWait: `document.querySelectorAll('#mobileConvoSearchResults .cs-row').length > 0`,
      emptyQuery: 'zzzz-no-hit',
      emptyWait: `[...document.querySelectorAll('#mobileConvoSearchResults .cs-empty')].some((el) => el.getClientRects().length > 0)`,
      convoResults: true,
    };
    const mobileConvosInvitesCfg = {
      ...mobileConvosCfg,
      prefix: `移动 ${width} 会话(群邀请)`,
      inviteListSel: '.appmain .invite-list',
    };

    // 设备基准 + 文件三页签
    let mobileBase = null;
    {
      const { cdp } = await openPage(browser, mobileUrl, 'mobile', width, height, { devices: DEVICE_SEARCH_FIXTURE });
      try {
        await cdp.waitFor(`document.querySelectorAll('.convo').length >= 2`, `间距移动 ${width}：启动完成`);
        await cdp.click('.tab-item', 2);
        await cdp.waitFor(`document.querySelectorAll('.appmain .drow').length === 4`, `间距移动 ${width}：设备列表`);
        const deviceStates = await runSearchSpacingFlow(cdp, mobileDeviceCfg);
        mobileBase = assertSpacingBaseline(deviceStates, mobileDeviceCfg);
        assertSpacingFlow(deviceStates, mobileBase, mobileDeviceCfg);
        await cdp.click('.tab-item', 1);
        await cdp.waitFor(`!!document.querySelector('.seg')`, `间距移动 ${width}：文件页签`);
        await cdp.waitFor(`document.querySelectorAll('.appmain .inbox-node:not(.nested)').length === 4`, `间距移动 ${width}：收件 4 条`);
        assertSpacingFlow(await runSearchSpacingFlow(cdp, mobileInboxCfg), mobileBase, mobileInboxCfg);
        await cdp.click('.seg-item', 1);
        await cdp.waitFor(`document.querySelectorAll('.appmain .litem').length === 4`, `间距移动 ${width}：本机 4 条`);
        assertSpacingFlow(await runSearchSpacingFlow(cdp, mobileLocalCfg), mobileBase, mobileLocalCfg);
        await cdp.click('.seg-item', 2);
        await cdp.waitFor(`document.querySelectorAll('.appmain .card.list > .noderow').length === 4`, `间距移动 ${width}：浏览 4 条`);
        assertSpacingFlow(await runSearchSpacingFlow(cdp, mobileBrowseCfg), mobileBase, mobileBrowseCfg);
        assert(cdp.errors.length === 0 && cdp.consoleErrors.length === 0, `间距移动 ${width} 文件页：无异常与 console.error`, cdp.errors.concat(cdp.consoleErrors).join('; '));
      } catch (err) {
        await logScenarioDiagnostics(cdp);
        throw err;
      } finally {
        await cdp.close();
      }
    }
    // 会话（无邀请 / 有邀请），复用同一视口的设备页基准
    for (const [cfg, withInvites] of [[mobileConvosCfg, false], [mobileConvosInvitesCfg, true]]) {
      const options = { devices: FILE_SEARCH_DEVICES };
      if (withInvites) options.pendingGroups = CONVO_SEARCH_INVITE_FIXTURE;
      const { cdp } = await openPage(browser, mobileUrl, 'mobile', width, height, options);
      try {
        await cdp.waitFor(
          withInvites
            ? `!!document.querySelector('.g-invite-card') && document.querySelectorAll('.convo').length >= 2`
            : `document.querySelectorAll('.convo').length >= 2`,
          `${cfg.prefix}：会话列表就绪`,
        );
        assertSpacingFlow(await runSearchSpacingFlow(cdp, cfg), mobileBase, cfg);
        assert(cdp.errors.length === 0 && cdp.consoleErrors.length === 0, `${cfg.prefix}：无异常与 console.error`, cdp.errors.concat(cdp.consoleErrors).join('; '));
      } catch (err) {
        await logScenarioDiagnostics(cdp);
        throw err;
      } finally {
        await cdp.close();
      }
    }
  }
}

// ── 标题上边距（桌面 488 + 移动 393/360）──

const TITLE_TOP_GAP = 18;

/**
 * 标题上边距快照：标题文字行框顶（Range 文本行 + 半行距校正，排除字体墨迹 1px 误差）
 * 到参照边（滚动容器内容顶边 / 上一可见区块底边）的垂直距离；同时返回标题行底到
 * 首个可见兄弟内容顶的距离。移动端用 1u 探针把 px 换算成 u。
 */
async function titleTopSnapshot(cdp, spec) {
  return cdp.eval(`(() => {
    const spec = ${JSON.stringify(spec)};
    const visible = (el) => {
      if (!el) return false;
      const r = el.getBoundingClientRect();
      return r.width > 0 && r.height > 0 && el.getClientRects().length > 0;
    };
    const rect = (el) => {
      if (!el) return null;
      const r = el.getBoundingClientRect();
      return { top: r.top, bottom: r.bottom, left: r.left, right: r.right, width: r.width, height: r.height };
    };
    const root = spec.rootSel ? document.querySelector(spec.rootSel) : document.body;
    const titleEl = spec.titleText
      ? [...(root ?? document).querySelectorAll(spec.titleSel)].find(
          (el) => (el.textContent || '').trim() === spec.titleText,
        ) ?? null
      : document.querySelector(spec.titleSel);
    const headerEl =
      titleEl?.closest('.ua-section-head, .dev-label, .sec-label, .ua-set-head') ?? titleEl ?? null;
    let refEl = null;
    if (spec.refSel) refEl = document.querySelector(spec.refSel);
    else if (spec.containerSel) refEl = document.querySelector(spec.containerSel);
    else if (spec.prevSection) {
      const sec = headerEl?.closest('.ua-section, .sec, .ua-set-sec');
      let p = sec?.previousElementSibling;
      while (p && !visible(p)) p = p.previousElementSibling;
      refEl = p;
    } else if (spec.prevOfHeader) {
      let p = headerEl?.previousElementSibling;
      while (p && !visible(p)) p = p.previousElementSibling;
      refEl = p;
    }
    const refRect = rect(refEl);
    let rangeRect = null;
    let lineTop = null;
    let lineBottom = null;
    if (titleEl) {
      const range = document.createRange();
      range.selectNodeContents(titleEl);
      const rr = range.getBoundingClientRect();
      range.detach?.();
      rangeRect = { top: rr.top, bottom: rr.bottom, height: rr.height };
      const lh = parseFloat(getComputedStyle(titleEl).lineHeight);
      const lineHeight = Number.isFinite(lh) ? lh : rr.height;
      const half = Math.max(0, (lineHeight - rr.height) / 2);
      lineTop = rr.top - half;
      lineBottom = rr.bottom + half;
    }
    const probe = document.createElement('div');
    probe.style.cssText =
      'position:absolute;visibility:hidden;pointer-events:none;width:calc(100 * var(--u));height:0';
    document.body.appendChild(probe);
    const u = spec.mobile ? probe.getBoundingClientRect().width / 100 : 1;
    probe.remove();
    const fontProbe = document.createElement('span');
    fontProbe.style.cssText = 'position:absolute;visibility:hidden;pointer-events:none;font-family:var(--font-body);color:var(--muted)';
    document.body.appendChild(fontProbe);
    const fontPs = getComputedStyle(fontProbe);
    const bodyFont = fontPs.fontFamily;
    const mutedColor = fontPs.color;
    fontProbe.remove();
    let nextEl = headerEl?.nextElementSibling ?? null;
    while (nextEl && !visible(nextEl)) nextEl = nextEl.nextElementSibling;
    const nextRect = rect(nextEl);
    const main = document.querySelector(spec.mobile ? '.appmain' : '.ua-main');
    const refEdge = spec.containerSel ? refRect?.top : refRect?.bottom;
    const gapPx = lineTop !== null && refEdge != null ? lineTop - refEdge : null;
    const bottomPx = lineBottom !== null && nextRect ? nextRect.top - lineBottom : null;
    const headerRect = rect(headerEl);
    const ts = titleEl ? getComputedStyle(titleEl) : null;
    const hs = headerEl ? getComputedStyle(headerEl) : null;
    const n = (v) => Math.round(v * 100) / 100;
    return {
      found: !!titleEl && !!refEl && gapPx !== null,
      u,
      refName: refEl ? refEl.tagName + '.' + String(refEl.className) : '',
      gapPx: gapPx !== null ? n(gapPx) : null,
      gapU: gapPx !== null ? n(gapPx / u) : null,
      lineBottomToNextTopPx: bottomPx !== null ? n(bottomPx) : null,
      lineBottomToNextTopU: bottomPx !== null ? n(bottomPx / u) : null,
      lineTop: lineTop !== null ? n(lineTop) : null,
      refEdge: refEdge != null ? n(refEdge) : null,
      headerHeight: headerRect ? n(headerRect.height) : null,
      paddingTop: hs ? n(parseFloat(hs.paddingTop) || 0) : null,
      paddingBottom: hs ? n(parseFloat(hs.paddingBottom) || 0) : null,
      marginTop: hs ? n(parseFloat(hs.marginTop) || 0) : null,
      marginBottom: hs ? n(parseFloat(hs.marginBottom) || 0) : null,
      fontFamily: ts?.fontFamily ?? '',
      bodyFont,
      fontSize: ts ? n(parseFloat(ts.fontSize)) : null,
      lineHeight: ts ? n(parseFloat(ts.lineHeight)) : null,
      fontWeight: ts?.fontWeight ?? '',
      letterSpacing: ts ? n(parseFloat(ts.letterSpacing)) : null,
      color: ts?.color ?? '',
      mutedColor,
      overflow: document.documentElement.scrollWidth - window.innerWidth,
      mainOverflow: main ? main.scrollWidth - main.clientWidth : 0,
    };
  })()`);
}

async function assertTitleTop(cdp, spec) {
  const snap = await titleTopSnapshot(cdp, spec);
  const mobile = !!spec.mobile;
  const u = mobile ? snap.u || 1 : 1;
  const gap = mobile ? snap.gapPx / u : snap.gapPx;
  const bottom = mobile ? snap.lineBottomToNextTopPx / u : snap.lineBottomToNextTopPx;
  const bottomBase = spec.bottomBase ?? 10;
  const fontOk =
    snap.fontFamily === snap.bodyFont &&
    snap.fontSize !== null && spacingNear(snap.fontSize / u, 12, 0.15) &&
    snap.lineHeight !== null && spacingNear(snap.lineHeight / u, 18, 0.15) &&
    snap.fontWeight === '600' &&
    snap.letterSpacing !== null && snap.fontSize !== null &&
    Math.abs(snap.letterSpacing - snap.fontSize * 0.015) <= 0.02 &&
    snap.color === snap.mutedColor;
  const boxOk = snap.headerHeight !== null && spacingNear(snap.headerHeight / u, 46, 0.8);
  const paddingOk =
    snap.paddingTop !== null && spacingNear(snap.paddingTop / u, TITLE_TOP_GAP, 0.8) &&
    snap.paddingBottom !== null && spacingNear(snap.paddingBottom / u, bottomBase, 0.8) &&
    snap.marginTop !== null && Math.abs(snap.marginTop / u) <= 0.6 &&
    snap.marginBottom !== null && Math.abs(snap.marginBottom / u) <= 0.6;
  assert(
    snap.found &&
      spacingNear(gap, TITLE_TOP_GAP) &&
      spacingNear(bottom, bottomBase) &&
      boxOk &&
      paddingOk &&
      fontOk &&
      snap.overflow <= 1 &&
      snap.mainOverflow <= 1,
    `${spec.prefix}「${spec.label}」上边距=${TITLE_TOP_GAP}${mobile ? 'u' : 'px'}（实测 ${mobile ? (snap.gapU ?? gap) : snap.gapPx}），下方内容间距=${bottomBase}${mobile ? 'u' : 'px'}（实测 ${mobile ? snap.lineBottomToNextTopU : snap.lineBottomToNextTopPx}），标题盒 padding 上 18 / 下 10 / 盒高 46px·46u、12/12u 字号、18/18u 行高、600 字重、wide 字距、muted 颜色一致`,
    JSON.stringify({ spec: { refSel: spec.refSel, containerSel: spec.containerSel, prevSection: !!spec.prevSection, prevOfHeader: !!spec.prevOfHeader }, snap, bottomBase, boxOk, paddingOk, fontOk }),
  );
  return snap;
}

/** 设置页 sticky 标题探针：滚动后吸顶标题在滚动区顶边、.is-stuck + 阴影生效；滚到底最后一张卡片不被吸顶标题遮挡。 */
async function settingsStickySnapshot(cdp, mobile) {
  return cdp.eval(`(async () => {
    const scroller = document.querySelector(${JSON.stringify(mobile ? '.appmain' : '.sheet-body')});
    const raf = () => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
    const heads = [...scroller.querySelectorAll(${JSON.stringify(mobile ? '.settings-body .sec-label' : '.sheet-body .ua-set-head')})];
    const sr0 = scroller.getBoundingClientRect();
    // 滚到第二个分组标题（本机）自然位置下方 30px：该标题应吸在滚动区顶边，且其区块还有内容。
    const target = heads[1] ?? heads[0];
    const targetOffset = target
      ? target.getBoundingClientRect().top - sr0.top + scroller.scrollTop
      : 0;
    scroller.scrollTop = targetOffset + 30;
    await raf();
    const sr = scroller.getBoundingClientRect();
    const stuck = heads.filter((el) => el.classList.contains('is-stuck'));
    const pinned = target && target.classList.contains('is-stuck') && Math.abs(target.getBoundingClientRect().top - sr.top) <= 1
      ? target
      : stuck.find((el) => Math.abs(el.getBoundingClientRect().top - sr.top) <= 1);
    const pinnedShadow = pinned ? getComputedStyle(pinned).boxShadow : '';
    const pinnedOffset = pinned ? pinned.getBoundingClientRect().top - sr.top : null;
    const pinnedText = pinned ? pinned.textContent.trim() : '';
    const headHeight = heads.length ? heads[0].getBoundingClientRect().height : 0;
    scroller.scrollTop = scroller.scrollHeight - scroller.clientHeight;
    await raf();
    const lastCard = [...scroller.querySelectorAll(${JSON.stringify(mobile ? '.settings-body .card' : '.sheet-body .ua-set-card')})].pop();
    const lr = lastCard ? lastCard.getBoundingClientRect() : null;
    const sr2 = scroller.getBoundingClientRect();
    const n = (v) => Math.round(v * 100) / 100;
    const out = {
      stuckCount: stuck.length,
      pinnedText,
      pinnedOffset: pinnedOffset !== null ? n(pinnedOffset) : null,
      pinnedShadow: pinnedShadow || '',
      headHeight: n(headHeight),
      lastCardTop: lr ? n(lr.top) : null,
      lastCardBottom: lr ? n(lr.bottom) : null,
      scrollerTop: n(sr2.top),
      scrollerBottom: n(sr2.bottom),
      lastCardVisible: !!lr && lr.top >= sr2.top + headHeight - 1 && lr.bottom <= sr2.bottom + 1,
      scrollTopAtBottom: scroller.scrollTop > 0,
    };
    scroller.scrollTop = 0;
    await raf();
    return out;
  })()`);
}

function titleTopInboxNoPendingOptions() {
  const base = mockData('desktop', { devices: DEVICE_SEARCH_FIXTURE });
  const convos = base.snapshot.convos.map((c) => ({
    ...c,
    files: (c.files ?? []).filter((f) => f.inviteState !== 'pending'),
  }));
  return { devices: DEVICE_SEARCH_FIXTURE, convos };
}

/** 低于搜索图标阈值（每页 3 条）：设备 / 收件 / 本机 / 浏览都没有搜索图标，标题仍须同一标准盒。 */
function titleTopNoSearchOptions() {
  return {
    devices: DEVICE_SEARCH_FIXTURE.slice(0, 3),
    inbox: FILE_INBOX_FIXTURE.slice(0, 3),
    shares: FILE_SHARES_FIXTURE.slice(0, 3),
    peerShares: {
      'dev-a': FILE_PEER_SHARES_FIXTURE['dev-a'].slice(0, 3),
      'dev-b': FILE_PEER_SHARES_FIXTURE['dev-b'],
    },
  };
}

async function scenarioTitleTopSpacing(browser, desktopUrl, mobileUrl) {
  console.log('\n--- 标题上边距（桌面 488 + 移动 393/360）---');

  // 桌面 488：最近会话 / 设置 语言+本机 / 文件三页签 / 设备；默认夹具 4 台设备带搜索图标、收件有待接收。
  {
    const { cdp } = await openPage(browser, desktopUrl, 'desktop', 488, 660, { devices: DEVICE_SEARCH_FIXTURE });
    try {
      await cdp.click('.orb');
      await cdp.waitFor(`document.querySelector('.orb-stage')?.classList.contains('open')`, '标题上边距桌面：面板展开');
      await cdp.waitFor(`document.querySelectorAll('.ua-convo').length >= 2`, '标题上边距桌面：会话列表');
      await assertTitleTop(cdp, {
        prefix: '桌面 488 ',
        label: '最近会话',
        containerSel: '.ua-main',
        titleSel: '.ua-convos-head .ua-title-text',
        titleText: '最近会话',
      });

      await cdp.click('.ua-tab', 3);
      await cdp.waitFor(`!!document.querySelector('.ua-main.is-settings .ua-set-head') && !!document.querySelector('.ua-main.is-settings .ua-set-card')`, '标题上边距桌面：设置页');
      await sleep(150);
      await assertTitleTop(cdp, {
        prefix: '桌面 488 设置',
        label: '语言',
        containerSel: '.sheet-body',
        titleSel: '.sheet-body .ua-set-head',
        titleText: '语言',
        bottomBase: 10,
      });
      await assertTitleTop(cdp, {
        prefix: '桌面 488 设置',
        label: '本机',
        prevSection: true,
        titleSel: '.sheet-body .ua-set-head',
        titleText: '本机',
        bottomBase: 10,
      });
      const desktopSticky = await settingsStickySnapshot(cdp, false);
      assert(
        desktopSticky.stuckCount > 0 &&
          desktopSticky.pinnedText &&
          desktopSticky.pinnedOffset !== null &&
          Math.abs(desktopSticky.pinnedOffset) <= 1 &&
          desktopSticky.pinnedShadow &&
          desktopSticky.pinnedShadow !== 'none' &&
          desktopSticky.lastCardVisible &&
          desktopSticky.scrollTopAtBottom,
        '桌面 488 设置页：sticky 标题吸顶（is-stuck + 阴影）正常、滚到底不遮挡内容',
        JSON.stringify(desktopSticky),
      );

      await cdp.click('.ua-tab', 1);
      await cdp.waitFor(`!!document.querySelector('.ua-segbar') && document.querySelectorAll('.ua-inbox .ua-received').length === 4`, '标题上边距桌面：收件');
      await assertTitleTop(cdp, {
        prefix: '桌面 488 收件',
        label: '已接收文件（有待接收）',
        prevSection: true,
        titleSel: '.ua-inbox .ua-title-text',
        titleText: '已接收文件',
      });
      await cdp.click('.ua-seg', 1);
      await cdp.waitFor(`document.querySelectorAll('.ua-local .ua-share-item').length === 4`, '标题上边距桌面：本机共享');
      await assertTitleTop(cdp, {
        prefix: '桌面 488 本机',
        label: '本机共享',
        prevSection: true,
        titleSel: '.ua-local .ua-title-text',
        titleText: '本机共享',
      });
      await cdp.click('.ua-seg', 2);
      await cdp.waitFor(`document.querySelectorAll('.ua-browse .share-item').length === 4`, '标题上边距桌面：共享项');
      await assertTitleTop(cdp, {
        prefix: '桌面 488 浏览',
        label: '共享项',
        prevSection: true,
        titleSel: '.ua-browse .ua-title-text',
        titleText: '共享项',
      });
      await cdp.click('.ua-tab', 2);
      await cdp.waitFor(`document.querySelectorAll('.ua-device-list .device-row').length === 4`, '标题上边距桌面：设备页');
      await assertTitleTop(cdp, {
        prefix: '桌面 488 设备',
        label: '已发现设备',
        prevOfHeader: true,
        titleSel: '.ua-device-list .dev-label .ll-text',
        titleText: '已发现设备',
      });
      assert(
        cdp.errors.length === 0 && cdp.consoleErrors.length === 0,
        '桌面 488 标题上边距：无异常与 console.error',
        cdp.errors.concat(cdp.consoleErrors).join('; '),
      );
    } catch (err) {
      await logScenarioDiagnostics(cdp);
      throw err;
    } finally {
      await cdp.close();
    }
  }

  // 桌面 488：收件无待接收（已接收文件直接位于 segbar 下方）。
  {
    const { cdp } = await openPage(browser, desktopUrl, 'desktop', 488, 660, titleTopInboxNoPendingOptions());
    try {
      await cdp.click('.orb');
      await cdp.waitFor(`document.querySelector('.orb-stage')?.classList.contains('open')`, '标题上边距桌面(无待接收)：面板展开');
      await cdp.waitFor(`document.querySelectorAll('.ua-convo').length >= 2`, '标题上边距桌面(无待接收)：会话列表');
      await cdp.click('.ua-tab', 1);
      await cdp.waitFor(
        `!!document.querySelector('.ua-segbar') && document.querySelectorAll('.ua-inbox .ua-received').length === 4 && !document.querySelector('.ua-inbox .ua-pending')`,
        '标题上边距桌面(无待接收)：收件 4 条',
      );
      await assertTitleTop(cdp, {
        prefix: '桌面 488 收件',
        label: '已接收文件（无待接收，segbar 下方）',
        refSel: '.ua-segbar',
        titleSel: '.ua-inbox .ua-title-text',
        titleText: '已接收文件',
      });
      assert(
        cdp.errors.length === 0 && cdp.consoleErrors.length === 0,
        '桌面 488 收件(无待接收)标题上边距：无异常与 console.error',
        cdp.errors.concat(cdp.consoleErrors).join('; '),
      );
    } catch (err) {
      await logScenarioDiagnostics(cdp);
      throw err;
    } finally {
      await cdp.close();
    }
  }

  // 桌面 488：每页 3 条（无搜索图标）时标题仍为标准盒与标准上下间距。
  {
    const { cdp } = await openPage(browser, desktopUrl, 'desktop', 488, 660, titleTopNoSearchOptions());
    try {
      await cdp.click('.orb');
      await cdp.waitFor(`document.querySelector('.orb-stage')?.classList.contains('open')`, '标题上边距桌面(无搜索图标)：面板展开');
      await cdp.waitFor(`document.querySelectorAll('.ua-convo').length >= 2`, '标题上边距桌面(无搜索图标)：会话列表');
      await cdp.click('.ua-tab', 1);
      await cdp.waitFor(`!!document.querySelector('.ua-segbar') && document.querySelectorAll('.ua-inbox .ua-received').length === 3`, '标题上边距桌面(无搜索图标)：收件 3 条');
      assert(await cdp.eval(`document.querySelectorAll('.ua-inbox .ua-dev-search-btn').length === 0`), '桌面 488 收件 <4：无搜索图标');
      await assertTitleTop(cdp, {
        prefix: '桌面 488 收件(无搜索图标)',
        label: '已接收文件',
        prevSection: true,
        titleSel: '.ua-inbox .ua-title-text',
        titleText: '已接收文件',
      });
      await cdp.click('.ua-seg', 1);
      await cdp.waitFor(`document.querySelectorAll('.ua-local .ua-share-item').length === 3`, '标题上边距桌面(无搜索图标)：本机 3 条');
      assert(await cdp.eval(`document.querySelectorAll('.ua-local .ua-dev-search-btn').length === 0`), '桌面 488 本机 <4：无搜索图标');
      await assertTitleTop(cdp, {
        prefix: '桌面 488 本机(无搜索图标)',
        label: '本机共享',
        prevSection: true,
        titleSel: '.ua-local .ua-title-text',
        titleText: '本机共享',
      });
      await cdp.click('.ua-seg', 2);
      await cdp.waitFor(`document.querySelectorAll('.ua-browse .share-item').length === 3`, '标题上边距桌面(无搜索图标)：浏览 3 条');
      assert(await cdp.eval(`document.querySelectorAll('.ua-browse .ua-dev-search-btn').length === 0`), '桌面 488 浏览 <4：无搜索图标');
      await assertTitleTop(cdp, {
        prefix: '桌面 488 浏览(无搜索图标)',
        label: '共享项',
        prevSection: true,
        titleSel: '.ua-browse .ua-title-text',
        titleText: '共享项',
      });
      await cdp.click('.ua-tab', 2);
      await cdp.waitFor(`document.querySelectorAll('.ua-device-list .device-row').length === 3`, '标题上边距桌面(无搜索图标)：设备 3 台');
      assert(await cdp.eval(`document.querySelectorAll('.ua-device-list .ua-dev-search-btn').length === 0`), '桌面 488 设备 <4：无搜索图标');
      await assertTitleTop(cdp, {
        prefix: '桌面 488 设备(无搜索图标)',
        label: '已发现设备',
        prevOfHeader: true,
        titleSel: '.ua-device-list .dev-label .ll-text',
        titleText: '已发现设备',
      });
      assert(
        cdp.errors.length === 0 && cdp.consoleErrors.length === 0,
        '桌面 488 标题上边距(无搜索图标)：无异常与 console.error',
        cdp.errors.concat(cdp.consoleErrors).join('; '),
      );
    } catch (err) {
      await logScenarioDiagnostics(cdp);
      throw err;
    } finally {
      await cdp.close();
    }
  }

  // 移动 393 / 360
  for (const [width, height] of [[393, 852], [360, 780]]) {
    {
      const { cdp } = await openPage(browser, mobileUrl, 'mobile', width, height, { devices: DEVICE_SEARCH_FIXTURE });
      try {
        await cdp.waitFor(`document.querySelectorAll('.convo').length >= 2`, `标题上边距移动 ${width}：会话列表`);
        await assertTitleTop(cdp, {
          prefix: `移动 ${width} `,
          label: '最近会话',
          mobile: true,
          containerSel: '.appmain',
          titleSel: '.appmain .sec-title > span:first-child',
          titleText: '最近会话',
        });
        await cdp.click('.tab-item', 3);
        await cdp.waitFor(`!!document.querySelector('.settings-body .sec-label') && !!document.querySelector('.settings-body .card')`, `标题上边距移动 ${width}：设置页`);
        await sleep(150);
        await assertTitleTop(cdp, {
          prefix: `移动 ${width} 设置`,
          label: '语言',
          mobile: true,
          containerSel: '.appmain',
          titleSel: '.settings-body .sec-label',
          titleText: '语言',
          bottomBase: 10,
        });
        await assertTitleTop(cdp, {
          prefix: `移动 ${width} 设置`,
          label: '本机',
          mobile: true,
          prevSection: true,
          titleSel: '.settings-body .sec-label',
          titleText: '本机',
          bottomBase: 10,
        });
        const mobileSticky = await settingsStickySnapshot(cdp, true);
        assert(
          mobileSticky.stuckCount > 0 &&
            mobileSticky.pinnedText &&
            mobileSticky.pinnedOffset !== null &&
            Math.abs(mobileSticky.pinnedOffset) <= 1 &&
            mobileSticky.pinnedShadow &&
            mobileSticky.pinnedShadow !== 'none' &&
            mobileSticky.lastCardVisible &&
            mobileSticky.scrollTopAtBottom,
          `移动 ${width} 设置页：sticky 标题吸顶（is-stuck + 阴影）正常、滚到底不遮挡内容`,
          JSON.stringify(mobileSticky),
        );

        await cdp.click('.tab-item', 1);
        await cdp.waitFor(
          `!!document.querySelector('.seg') && document.querySelectorAll('.appmain .inbox-node:not(.nested)').length === 4`,
          `标题上边距移动 ${width}：收件`,
        );
        await assertTitleTop(cdp, {
          prefix: `移动 ${width} 收件`,
          label: '已接收文件（有待接收）',
          mobile: true,
          prevSection: true,
          titleSel: '.appmain .sec-title > span:first-child',
          titleText: '已接收文件',
        });
        await cdp.click('.seg-item', 1);
        await cdp.waitFor(`document.querySelectorAll('.appmain .litem').length === 4`, `标题上边距移动 ${width}：本机共享`);
        await assertTitleTop(cdp, {
          prefix: `移动 ${width} 本机`,
          label: '本机共享',
          mobile: true,
          prevSection: true,
          titleSel: '.appmain .sec-title > span:first-child',
          titleText: '本机共享',
        });
        await cdp.click('.seg-item', 2);
        await cdp.waitFor(`document.querySelectorAll('.appmain .card.list > .noderow').length === 4`, `标题上边距移动 ${width}：共享项`);
        await assertTitleTop(cdp, {
          prefix: `移动 ${width} 浏览`,
          label: '共享项',
          mobile: true,
          prevOfHeader: true,
          titleSel: '.appmain .sec-label .sec-title > span:first-child',
          titleText: '共享项',
        });
        await cdp.click('.tab-item', 2);
        await cdp.waitFor(`document.querySelectorAll('.appmain .drow').length === 4`, `标题上边距移动 ${width}：设备页`);
        await assertTitleTop(cdp, {
          prefix: `移动 ${width} 设备`,
          label: '已发现设备',
          mobile: true,
          prevSection: true,
          titleSel: '.appmain .dev-head-name > span:first-child',
          titleText: '已发现设备',
        });
        assert(
          cdp.errors.length === 0 && cdp.consoleErrors.length === 0,
          `移动 ${width} 标题上边距：无异常与 console.error`,
          cdp.errors.concat(cdp.consoleErrors).join('; '),
        );
      } catch (err) {
        await logScenarioDiagnostics(cdp);
        throw err;
      } finally {
        await cdp.close();
      }
    }

    // 移动：收件无待接收（已接收文件直接位于 seg 下方）。
    {
      const base = mockData('mobile', { devices: DEVICE_SEARCH_FIXTURE });
      const convos = base.snapshot.convos.map((c) => ({
        ...c,
        files: (c.files ?? []).filter((f) => f.inviteState !== 'pending'),
      }));
      const { cdp } = await openPage(browser, mobileUrl, 'mobile', width, height, { devices: DEVICE_SEARCH_FIXTURE, convos });
      try {
        await cdp.waitFor(`document.querySelectorAll('.convo').length >= 2`, `标题上边距移动 ${width}(无待接收)：会话列表`);
        await cdp.click('.tab-item', 1);
        await cdp.waitFor(
          `!!document.querySelector('.seg') && document.querySelectorAll('.appmain .inbox-node:not(.nested)').length === 4 && !document.querySelector('.appmain .pend')`,
          `标题上边距移动 ${width}(无待接收)：收件 4 条`,
        );
        await assertTitleTop(cdp, {
          prefix: `移动 ${width} 收件`,
          label: '已接收文件（无待接收，seg 下方）',
          mobile: true,
          refSel: '.seg',
          titleSel: '.appmain .sec-title > span:first-child',
          titleText: '已接收文件',
        });
        assert(
          cdp.errors.length === 0 && cdp.consoleErrors.length === 0,
          `移动 ${width} 收件(无待接收)标题上边距：无异常与 console.error`,
          cdp.errors.concat(cdp.consoleErrors).join('; '),
        );
      } catch (err) {
        await logScenarioDiagnostics(cdp);
        throw err;
      } finally {
        await cdp.close();
      }
    }
  }

  // 移动 393 / 360：每页 3 条（无搜索图标）时标题仍为标准盒与标准上下间距。
  for (const [width, height] of [[393, 852], [360, 780]]) {
    const { cdp } = await openPage(browser, mobileUrl, 'mobile', width, height, titleTopNoSearchOptions());
    try {
      await cdp.waitFor(`document.querySelectorAll('.convo').length >= 2`, `标题上边距移动 ${width}(无搜索图标)：会话列表`);
      await cdp.click('.tab-item', 1);
      await cdp.waitFor(`!!document.querySelector('.seg') && document.querySelectorAll('.appmain .inbox-node:not(.nested)').length === 3`, `标题上边距移动 ${width}(无搜索图标)：收件 3 条`);
      assert(await cdp.eval(`document.querySelectorAll('.appmain .dev-search-btn').length === 0`), `移动 ${width} 收件 <4：无搜索图标`);
      await assertTitleTop(cdp, {
        prefix: `移动 ${width} 收件(无搜索图标)`,
        label: '已接收文件',
        mobile: true,
        prevSection: true,
        titleSel: '.appmain .sec-title > span:first-child',
        titleText: '已接收文件',
      });
      await cdp.click('.seg-item', 1);
      await cdp.waitFor(`document.querySelectorAll('.appmain .litem').length === 3`, `标题上边距移动 ${width}(无搜索图标)：本机 3 条`);
      assert(await cdp.eval(`document.querySelectorAll('.appmain .dev-search-btn').length === 0`), `移动 ${width} 本机 <4：无搜索图标`);
      await assertTitleTop(cdp, {
        prefix: `移动 ${width} 本机(无搜索图标)`,
        label: '本机共享',
        mobile: true,
        prevSection: true,
        titleSel: '.appmain .sec-title > span:first-child',
        titleText: '本机共享',
      });
      await cdp.click('.seg-item', 2);
      await cdp.waitFor(`document.querySelectorAll('.appmain .card.list > .noderow').length === 3`, `标题上边距移动 ${width}(无搜索图标)：浏览 3 条`);
      assert(await cdp.eval(`document.querySelectorAll('.appmain .dev-search-btn').length === 0`), `移动 ${width} 浏览 <4：无搜索图标`);
      await assertTitleTop(cdp, {
        prefix: `移动 ${width} 浏览(无搜索图标)`,
        label: '共享项',
        mobile: true,
        prevOfHeader: true,
        titleSel: '.appmain .sec-label .sec-title > span:first-child',
        titleText: '共享项',
      });
      await cdp.click('.tab-item', 2);
      await cdp.waitFor(`document.querySelectorAll('.appmain .drow').length === 3`, `标题上边距移动 ${width}(无搜索图标)：设备 3 台`);
      assert(await cdp.eval(`document.querySelectorAll('.appmain .dev-search-btn').length === 0`), `移动 ${width} 设备 <4：无搜索图标`);
      await assertTitleTop(cdp, {
        prefix: `移动 ${width} 设备(无搜索图标)`,
        label: '已发现设备',
        mobile: true,
        prevSection: true,
        titleSel: '.appmain .dev-head-name > span:first-child',
        titleText: '已发现设备',
      });
      assert(
        cdp.errors.length === 0 && cdp.consoleErrors.length === 0,
        `移动 ${width} 标题上边距(无搜索图标)：无异常与 console.error`,
        cdp.errors.concat(cdp.consoleErrors).join('; '),
      );
    } catch (err) {
      await logScenarioDiagnostics(cdp);
      throw err;
    } finally {
      await cdp.close();
    }
  }
}

async function scenarioSearchShortcutsDesktop(browser, url) {
  console.log('\n--- 桌面搜索快捷键（Ctrl+F / Ctrl+K）---');

  {
    const { cdp } = await openPage(browser, url, 'desktop', 488, 660, {
      devices: DEVICE_SEARCH_FIXTURE,
    });
    try {
      await cdp.click('.orb');
      await cdp.waitFor(`document.querySelector('.orb-stage')?.classList.contains('open')`, '快捷键桌面：面板展开');
      await cdp.waitFor(`document.querySelectorAll('.ua-convo').length >= 2`, '快捷键桌面：会话列表');

      const convoAria = await cdp.eval(
        `document.querySelector('.ua-convos-head .ua-dev-search-btn')?.getAttribute('aria-keyshortcuts') ?? ''`,
      );
      assert(convoAria === 'Control+F Control+K', '桌面会话页搜索图标标注 Ctrl+F / Ctrl+K', convoAria);

      // 忽略规则：IME、重复键、Shift/Alt、defaultPrevented 均不触发。
      for (const item of [
        { label: 'IME 组合（isComposing）', opts: { ctrl: true, composing: true } },
        { label: 'IME 组合（keyCode 229）', opts: { ctrl: true, keyCode: 229 } },
        { label: '重复键（repeat）', opts: { ctrl: true, repeat: true } },
        { label: 'Ctrl+Shift+F', opts: { ctrl: true, shift: true } },
        { label: 'Alt+F', opts: { alt: true } },
        { label: 'Ctrl+Alt+F', opts: { ctrl: true, alt: true } },
        { label: 'defaultPrevented', opts: { ctrl: true, prevented: true } },
      ]) {
        const prevented = await pressShortcut(cdp, 'f', item.opts);
        await sleep(70);
        const state = await cdp.eval(`({
          row: !!document.querySelector('#convoSearchRow'),
          dialog: !!document.querySelector('.chat-search-dialog'),
          sheet: !!document.querySelector('.sheet'),
        })`);
        assert(
          !state.row && !state.dialog && !state.sheet,
          `桌面会话页：${item.label} 不触发 Ctrl+F`,
          JSON.stringify({ state, prevented }),
        );
      }

      // Ctrl+F 会话页：展开并聚焦行内搜索；再按不收起。
      await pressShortcut(cdp, 'f', { ctrl: true });
      await cdp.waitFor(
        `!!document.querySelector('#convoSearchRow .ua-dev-search-input') && document.activeElement === document.querySelector('#convoSearchRow .ua-dev-search-input')`,
        '桌面会话页 Ctrl+F 展开并聚焦行内搜索',
      );
      const convoF = await cdp.eval(`({
        row: !!document.querySelector('#convoSearchRow'),
        focused: document.activeElement === document.querySelector('#convoSearchRow .ua-dev-search-input'),
        dialog: !!document.querySelector('.chat-search-dialog'),
        list: document.querySelectorAll('.ua-convo').length,
      })`);
      assert(
        convoF.row && convoF.focused && !convoF.dialog && convoF.list >= 2,
        '桌面会话页 Ctrl+F 展开行内搜索并聚焦',
        JSON.stringify(convoF),
      );
      await cdp.typeInto('#convoSearchRow .ua-dev-search-input', 'Bob');
      await cdp.waitFor(
        `document.querySelectorAll('#convoSearchResults .cs-row, #convoSearchResults .cs-convo-row').length > 0`,
        '桌面会话页 Ctrl+F 再聚焦前输入查询',
      );
      await cdp.eval(`document.querySelector('#convoSearchRow .ua-dev-search-input')?.blur()`);
      await sleep(100);
      await pressShortcut(cdp, 'f', { ctrl: true });
      await cdp.waitFor(
        `!!document.querySelector('#convoSearchRow .ua-dev-search-input') && document.activeElement === document.querySelector('#convoSearchRow .ua-dev-search-input')`,
        '桌面会话页已展开时 Ctrl+F 重新聚焦',
      );
      const again = await cdp.eval(`({
        open: !!document.querySelector('#convoSearchRow'),
        focused: document.activeElement === document.querySelector('#convoSearchRow .ua-dev-search-input'),
        value: document.querySelector('#convoSearchRow .ua-dev-search-input')?.value ?? '',
      })`);
      assert(
        again.open && again.focused && again.value === 'Bob',
        '桌面会话页已展开搜索行再按 Ctrl+F 只聚焦不收起',
        JSON.stringify(again),
      );
      await cdp.pressKey('Escape');
      await cdp.waitFor(`document.querySelector('#convoSearchRow .ua-dev-search-input')?.value === ''`, '桌面会话页 Ctrl+F 测试清空');
      await cdp.pressKey('Escape');
      await cdp.waitFor(`!document.querySelector('#convoSearchRow')`, '桌面会话页 Ctrl+F 测试收起');

      // Meta+F 同样触发当前页搜索；大写 F 也识别。
      await pressShortcut(cdp, 'F', { meta: true });
      await cdp.waitFor(
        `!!document.querySelector('#convoSearchRow .ua-dev-search-input') && document.activeElement === document.querySelector('#convoSearchRow .ua-dev-search-input')`,
        '桌面会话页 Meta+F 展开并聚焦',
      );
      assert(true, '桌面会话页 Meta+F 同样触发当前页搜索');
      await cdp.pressKey('Escape');
      await cdp.waitFor(`!document.querySelector('#convoSearchRow')`, '桌面会话页 Meta+F 后收起');

      // 其他模态层（新建会话弹窗）不叠层。
      await cdp.click('.ua-actions .ua-iconbtn[aria-label="新建会话"]');
      await cdp.waitFor(`!!document.querySelector('.overlay.open')`, '桌面快捷键：新建会话弹窗打开');
      await pressShortcut(cdp, 'f', { ctrl: true });
      await sleep(100);
      const modalState = await cdp.eval(`({
        modal: !!document.querySelector('.overlay.open'),
        row: !!document.querySelector('#convoSearchRow'),
        dialog: !!document.querySelector('.chat-search-dialog'),
        chat: !!document.querySelector('.chat-log'),
      })`);
      assert(
        modalState.modal && !modalState.row && !modalState.dialog && !modalState.chat,
        '桌面其他弹窗打开时 Ctrl+F 不叠当前页搜索',
        JSON.stringify(modalState),
      );
      await cdp.pressKey('Escape');
      await cdp.waitFor(`!document.querySelector('.overlay.open')`, '桌面快捷键：关闭新建会话弹窗');

      // 设备页 Ctrl+F。
      await cdp.click('.ua-tab', 2);
      await cdp.waitFor(`document.querySelectorAll('.ua-device-list .device-row').length === 4`, '桌面快捷键：设备页 4 台');
      const devAria = await cdp.eval(
        `document.querySelector('.ua-device-list .ua-dev-search-btn')?.getAttribute('aria-keyshortcuts') ?? ''`,
      );
      assert(devAria === 'Control+F /', '桌面设备页搜索图标标注 Ctrl+F', devAria);
      await pressShortcut(cdp, 'f', { ctrl: true });
      await cdp.waitFor(
        `!!document.querySelector('#devSearchRow .ua-dev-search-input') && document.activeElement === document.querySelector('#devSearchRow .ua-dev-search-input')`,
        '桌面设备页 Ctrl+F 展开并聚焦',
      );
      const devF = await cdp.eval(`({
        active: document.querySelector('.ua-tab.active')?.textContent?.trim() ?? '',
        focused: document.activeElement === document.querySelector('#devSearchRow .ua-dev-search-input'),
        dialog: !!document.querySelector('.chat-search-dialog'),
      })`);
      assert(
        devF.active.includes('设备') && devF.focused && !devF.dialog,
        '桌面设备页 Ctrl+F 展开设备搜索并聚焦',
        JSON.stringify(devF),
      );
      await cdp.pressKey('Escape');
      await cdp.waitFor(`!document.querySelector('#devSearchRow')`, '桌面设备页 Ctrl+F 测试收起');

      // 文件页三页签 Ctrl+F。
      await cdp.click('.ua-tab', 1);
      await cdp.waitFor(`!!document.querySelector('.ua-segbar')`, '桌面快捷键：文件页');
      const fileCases = [
        {
          seg: 0,
          label: '收件',
          ready: `document.querySelectorAll('.ua-inbox .ua-received').length >= 4`,
          root: '.ua-inbox',
          rowId: 'inboxSearchRow',
          input: '#inboxSearchRow .ua-dev-search-input',
        },
        {
          seg: 1,
          label: '本机',
          ready: `document.querySelectorAll('.ua-local .ua-share-item').length === 4`,
          root: '.ua-local',
          rowId: 'localShareSearchRow',
          input: '#localShareSearchRow .ua-dev-search-input',
        },
        {
          seg: 2,
          label: '浏览',
          ready: `document.querySelectorAll('.ua-browse .share-item').length === 4`,
          root: '.ua-browse',
          rowId: 'browseShareSearchRow',
          input: '#browseShareSearchRow .ua-dev-search-input',
        },
      ];
      for (const c of fileCases) {
        if (c.seg > 0) await cdp.click('.ua-seg', c.seg);
        await cdp.waitFor(c.ready, `桌面快捷键：文件页 ${c.label}就绪`);
        const aria = await cdp.eval(
          `document.querySelector(${JSON.stringify(`${c.root} .ua-dev-search-btn`)})?.getAttribute('aria-keyshortcuts') ?? ''`,
        );
        assert(aria === 'Control+F /', `桌面${c.label}页搜索图标标注 Ctrl+F`, aria);
        await pressShortcut(cdp, 'f', { ctrl: true });
        await cdp.waitFor(
          `!!document.querySelector(${JSON.stringify(c.input)}) && document.activeElement === document.querySelector(${JSON.stringify(c.input)})`,
          `桌面${c.label}页 Ctrl+F 展开并聚焦`,
        );
        const state = await cdp.eval(`({
          active: document.querySelector('.ua-tab.active')?.textContent?.trim() ?? '',
          focused: document.activeElement === document.querySelector(${JSON.stringify(c.input)}),
          dialog: !!document.querySelector('.chat-search-dialog'),
        })`);
        assert(
          state.active.includes('文件') && state.focused && !state.dialog,
          `桌面${c.label}页 Ctrl+F 展开当前页签搜索并聚焦`,
          JSON.stringify(state),
        );
        await cdp.pressKey('Escape');
        await cdp.waitFor(`!document.querySelector('#${c.rowId}')`, `桌面${c.label}页 Ctrl+F 测试收起`);
      }

      // 设置/无搜索页：回退到会话页全局行内搜索。
      await cdp.click('.ua-tab', 3);
      await cdp.waitFor(`!!document.querySelector('.ua-main.is-settings')`, '桌面快捷键：设置页');
      await pressShortcut(cdp, 'F', { ctrl: true });
      await cdp.waitFor(
        `document.querySelector('.ua-tab.active')?.textContent?.includes('会话') && document.activeElement === document.querySelector('#convoSearchRow .ua-dev-search-input')`,
        '桌面设置页 Ctrl+F 回退会话全局搜索',
      );
      const settingsFallback = await cdp.eval(`({
        active: document.querySelector('.ua-tab.active')?.textContent?.trim() ?? '',
        focused: document.activeElement === document.querySelector('#convoSearchRow .ua-dev-search-input'),
        dialog: !!document.querySelector('.chat-search-dialog'),
        list: document.querySelectorAll('.ua-convo').length,
      })`);
      assert(
        settingsFallback.active.includes('会话') && settingsFallback.focused && !settingsFallback.dialog && settingsFallback.list >= 2,
        '桌面设置页 Ctrl+F 回退会话页全局行内搜索',
        JSON.stringify(settingsFallback),
      );
      await cdp.pressKey('Escape');
      await cdp.waitFor(`!document.querySelector('#convoSearchRow')`, '桌面设置页 Ctrl+F 回退后收起');

      // Meta+K 保留：从设置页切回会话页展开全局行内搜索。
      await cdp.click('.ua-tab', 3);
      await cdp.waitFor(`!!document.querySelector('.ua-main.is-settings')`, '桌面快捷键：设置页（Meta+K）');
      await pressShortcut(cdp, 'k', { meta: true });
      await cdp.waitFor(
        `document.querySelector('.ua-tab.active')?.textContent?.includes('会话') && document.activeElement === document.querySelector('#convoSearchRow .ua-dev-search-input')`,
        '桌面设置页 Meta+K 切回会话页并展开行内搜索',
      );
      assert(true, '桌面设置页 Meta+K 仍打开全局会话搜索');
      await cdp.pressKey('Escape');
      await cdp.waitFor(`!document.querySelector('#convoSearchRow')`, '桌面 Meta+K 测试收起');

      // 聊天界面 Ctrl+F：打开当前会话「查找聊天记录」并聚焦；已打开再按只聚焦。
      await clickConvoByTitle(cdp, 'Alice-PC');
      await cdp.waitFor(`document.querySelectorAll('.chat-log .chat-msg').length === 120`, '桌面快捷键：打开 Alice 会话');
      await pressShortcut(cdp, 'f', { ctrl: true });
      await cdp.waitFor(
        `!!document.querySelector('.chat-search-dialog #chatSearchInput') && document.activeElement === document.querySelector('.chat-search-dialog #chatSearchInput')`,
        '桌面聊天页 Ctrl+F 打开当前会话查找聊天记录并聚焦',
      );
      const chatF = await cdp.eval(`({
        dialog: !!document.querySelector('.chat-search-dialog'),
        title: document.querySelector('#chatSearchTitle')?.textContent?.trim() ?? '',
        focused: document.activeElement === document.querySelector('.chat-search-dialog #chatSearchInput'),
        row: !!document.querySelector('#convoSearchRow'),
        chat: !!document.querySelector('.chat-log'),
      })`);
      assert(
        chatF.dialog && chatF.focused && chatF.title.includes('查找聊天记录') && !chatF.row && chatF.chat,
        '桌面聊天页 Ctrl+F 打开当前会话「查找聊天记录」弹窗并聚焦输入',
        JSON.stringify(chatF),
      );
      await cdp.eval(`document.querySelector('.chat-search-dialog #chatSearchInput')?.blur()`);
      await pressShortcut(cdp, 'f', { ctrl: true });
      await sleep(100);
      const chatFAgain = await cdp.eval(`({
        dialog: !!document.querySelector('.chat-search-dialog'),
        focused: document.activeElement === document.querySelector('.chat-search-dialog #chatSearchInput'),
        row: !!document.querySelector('#convoSearchRow'),
        chat: !!document.querySelector('.chat-log'),
      })`);
      assert(
        chatFAgain.dialog && chatFAgain.focused && !chatFAgain.row && chatFAgain.chat,
        '桌面当前会话搜索弹窗已打开时 Ctrl+F 仅聚焦输入且不叠层',
        JSON.stringify(chatFAgain),
      );
      await cdp.pressKey('Escape');
      await cdp.waitFor(`!document.querySelector('.chat-search-dialog')`, '桌面快捷键：关闭当前会话搜索弹窗');

      // FilePicker 模态层：不叠层。
      await cdp.click('.chat-plus');
      await cdp.waitFor(`!!document.querySelector('.attach-menu')`, '桌面快捷键：发送方式菜单');
      await clickByText(cdp, '.attach-cell', '文件与文件夹');
      await cdp.waitFor(`!!document.querySelector('.picker-layer.open .picker')`, '桌面快捷键：文件选择框打开');
      await pressShortcut(cdp, 'f', { ctrl: true });
      await sleep(120);
      const pickerF = await cdp.eval(`({
        picker: !!document.querySelector('.picker-layer.open'),
        row: !!document.querySelector('#convoSearchRow'),
        dialog: !!document.querySelector('.chat-search-dialog'),
        chat: !!document.querySelector('.chat-log'),
      })`);
      assert(
        pickerF.picker && !pickerF.row && !pickerF.dialog && pickerF.chat,
        '桌面文件选择框打开时 Ctrl+F 不叠层',
        JSON.stringify(pickerF),
      );
      await cdp.click('#pickerCloseBtn');
      await cdp.waitFor(`!document.querySelector('.picker-layer')`, '桌面快捷键：关闭文件选择框');

      // ImageViewer 模态层：不叠层（通过行内搜索跳转到图片消息）。
      await cdp.click('.ua-iconbtn[aria-label="返回会话列表"]');
      await cdp.waitFor(`document.querySelectorAll('.ua-convo').length >= 2`, '桌面快捷键：返回会话列表（大图前）');
      await pressShortcut(cdp, 'f', { ctrl: true });
      await cdp.waitFor(`document.activeElement === document.querySelector('#convoSearchRow .ua-dev-search-input')`, '桌面快捷键：展开行内搜索（大图前）');
      await cdp.typeInto('#convoSearchRow .ua-dev-search-input', '示例图片');
      await cdp.waitFor(`document.querySelectorAll('#convoSearchResults .cs-row').length === 1`, '桌面快捷键：图片消息搜索结果');
      await cdp.click('#convoSearchResults .cs-row');
      await cdp.waitFor(`!document.querySelector('#convoSearchRow')`, '桌面快捷键：点击图片结果收起搜索');
      await cdp.waitFor(`document.querySelector('.ua-title')?.textContent?.includes('Alice-PC')`, '桌面快捷键：图片结果进入 Alice 会话');
      await cdp.waitFor(
        `!!document.querySelector('.chat-msg[data-id="a-img"] .ip-thumb, .chat-msg[data-id="a-img"] .ip-placeholder')`,
        '桌面快捷键：图片消息预览就绪',
      );
      await cdp.click('.chat-msg[data-id="a-img"] .ip-thumb, .chat-msg[data-id="a-img"] .ip-placeholder');
      await cdp.waitFor(`!!document.querySelector('.iv-layer')`, '桌面快捷键：大图查看层打开');
      await pressShortcut(cdp, 'f', { ctrl: true });
      await sleep(120);
      const viewerF = await cdp.eval(`({
        viewer: !!document.querySelector('.iv-layer'),
        row: !!document.querySelector('#convoSearchRow'),
        dialog: !!document.querySelector('.chat-search-dialog'),
      })`);
      assert(
        viewerF.viewer && !viewerF.row && !viewerF.dialog,
        '桌面大图查看层打开时 Ctrl+F 不叠层',
        JSON.stringify(viewerF),
      );
      await clickByText(cdp, '.iv-bar .iv-btn', '关闭');
      await cdp.waitFor(`!document.querySelector('.iv-layer')`, '桌面快捷键：关闭大图查看层');

      assert(
        cdp.errors.length === 0 && cdp.consoleErrors.length === 0,
        '桌面搜索快捷键流程无异常与 console.error',
        cdp.errors.concat(cdp.consoleErrors).join('; '),
      );
    } catch (err) {
      await logScenarioDiagnostics(cdp);
      throw err;
    } finally {
      await cdp.close();
    }
  }

  // 设备 <4：Ctrl+F 回退会话全局行内搜索。
  {
    const { cdp } = await openPage(browser, url, 'desktop', 488, 660, {
      devices: DEVICE_SEARCH_FIXTURE.slice(0, 3),
    });
    try {
      await cdp.click('.orb');
      await cdp.waitFor(`document.querySelector('.orb-stage')?.classList.contains('open')`, '设备<4 快捷键：面板展开');
      await cdp.waitFor(`document.querySelectorAll('.ua-convo').length >= 2`, '设备<4 快捷键：会话列表');
      await cdp.click('.ua-tab', 2);
      await cdp.waitFor(`document.querySelectorAll('.ua-device-list .device-row').length === 3`, '设备<4 快捷键：设备页 3 台');
      const toggles = await cdp.eval(`document.querySelectorAll('.ua-device-list .ua-dev-search-btn').length`);
      assert(toggles === 0, '设备<4 快捷键：设备页无搜索入口', String(toggles));
      await pressShortcut(cdp, 'f', { ctrl: true });
      await cdp.waitFor(
        `document.querySelector('.ua-tab.active')?.textContent?.includes('会话') && document.activeElement === document.querySelector('#convoSearchRow .ua-dev-search-input')`,
        '设备<4 时 Ctrl+F 回退会话页全局搜索',
      );
      const fallback = await cdp.eval(`({
        active: document.querySelector('.ua-tab.active')?.textContent?.trim() ?? '',
        focused: document.activeElement === document.querySelector('#convoSearchRow .ua-dev-search-input'),
        devRow: !!document.querySelector('#devSearchRow'),
        dialog: !!document.querySelector('.chat-search-dialog'),
        list: document.querySelectorAll('.ua-convo').length,
      })`);
      assert(
        fallback.active.includes('会话') && fallback.focused && !fallback.devRow && !fallback.dialog && fallback.list >= 2,
        '桌面设备低于阈值时 Ctrl+F 回退会话页全局行内搜索',
        JSON.stringify(fallback),
      );
      assert(
        cdp.errors.length === 0 && cdp.consoleErrors.length === 0,
        '设备<4 快捷键流程无异常与 console.error',
        cdp.errors.concat(cdp.consoleErrors).join('; '),
      );
    } catch (err) {
      await logScenarioDiagnostics(cdp);
      throw err;
    } finally {
      await cdp.close();
    }
  }

  // 文件三页签低于阈值：Ctrl+F 回退会话全局行内搜索。
  {
    const { cdp } = await openPage(browser, url, 'desktop', 488, 660, {
      devices: FILE_SEARCH_DEVICES,
      inbox: FILE_INBOX_FIXTURE.slice(0, 3),
      shares: FILE_SHARES_FIXTURE.slice(0, 3),
      peerShares: {
        'dev-a': FILE_PEER_SHARES_FIXTURE['dev-a'].slice(0, 3),
        'dev-b': FILE_PEER_SHARES_FIXTURE['dev-b'],
      },
    });
    try {
      await cdp.click('.orb');
      await cdp.waitFor(`document.querySelector('.orb-stage')?.classList.contains('open')`, '文件<4 快捷键：面板展开');
      await cdp.waitFor(`document.querySelectorAll('.ua-convo').length >= 2`, '文件<4 快捷键：会话列表');
      const cases = [
        { seg: 0, label: '收件', ready: `document.querySelectorAll('.ua-inbox .ua-received').length === 3`, root: '.ua-inbox' },
        { seg: 1, label: '本机', ready: `document.querySelectorAll('.ua-local .ua-share-item').length === 3`, root: '.ua-local' },
        { seg: 2, label: '浏览', ready: `document.querySelectorAll('.ua-browse .share-item').length === 3`, root: '.ua-browse' },
      ];
      for (const c of cases) {
        await cdp.click('.ua-tab', 1);
        await cdp.waitFor(`!!document.querySelector('.ua-segbar')`, `文件<4 快捷键：文件页（${c.label}）`);
        await cdp.click('.ua-seg', c.seg);
        await cdp.waitFor(c.ready, `文件<4 快捷键：${c.label} 3 条`);
        const toggles = await cdp.eval(`document.querySelectorAll(${JSON.stringify(`${c.root} .ua-dev-search-btn`)})?.length ?? 0`);
        assert(toggles === 0, `文件<4 快捷键：${c.label}页无搜索入口`, String(toggles));
        await pressShortcut(cdp, 'f', { ctrl: true });
        await cdp.waitFor(
          `document.querySelector('.ua-tab.active')?.textContent?.includes('会话') && document.activeElement === document.querySelector('#convoSearchRow .ua-dev-search-input')`,
          `文件<4 ${c.label}页 Ctrl+F 回退会话页全局搜索`,
        );
        const fallback = await cdp.eval(`({
          active: document.querySelector('.ua-tab.active')?.textContent?.trim() ?? '',
          focused: document.activeElement === document.querySelector('#convoSearchRow .ua-dev-search-input'),
          segRow: document.querySelectorAll('#inboxSearchRow, #localShareSearchRow, #browseShareSearchRow').length,
          dialog: !!document.querySelector('.chat-search-dialog'),
          list: document.querySelectorAll('.ua-convo').length,
        })`);
        assert(
          fallback.active.includes('会话') && fallback.focused && fallback.segRow === 0 && !fallback.dialog && fallback.list >= 2,
          `桌面文件页${c.label}低于阈值时 Ctrl+F 回退会话页全局行内搜索`,
          JSON.stringify(fallback),
        );
        await cdp.pressKey('Escape');
        await cdp.waitFor(`!document.querySelector('#convoSearchRow')`, `文件<4 ${c.label}页回退后收起`);
      }
      assert(
        cdp.errors.length === 0 && cdp.consoleErrors.length === 0,
        '文件<4 快捷键流程无异常与 console.error',
        cdp.errors.concat(cdp.consoleErrors).join('; '),
      );
    } catch (err) {
      await logScenarioDiagnostics(cdp);
      throw err;
    } finally {
      await cdp.close();
    }
  }
}

async function scenarioSearchShortcutsMobile(browser, url, width, height) {
  console.log(`\n--- 移动搜索快捷键（${width}px）---`);

  {
    const { cdp } = await openPage(browser, url, 'mobile', width, height, {
      devices: DEVICE_SEARCH_FIXTURE,
    });
    try {
      await cdp.waitFor(`document.querySelectorAll('.convo').length >= 2`, `移动 ${width}px 快捷键：会话列表`);

      for (const item of [
        { label: 'IME 组合（isComposing）', opts: { ctrl: true, composing: true } },
        { label: 'IME 组合（keyCode 229）', opts: { ctrl: true, keyCode: 229 } },
        { label: '重复键（repeat）', opts: { ctrl: true, repeat: true } },
        { label: 'Ctrl+Shift+F', opts: { ctrl: true, shift: true } },
        { label: 'Alt+F', opts: { alt: true } },
      ]) {
        await pressShortcut(cdp, 'f', item.opts);
        await sleep(70);
        const state = await cdp.eval(`({
          row: !!document.querySelector('#mobileConvoSearchRow'),
          sheet: !!document.querySelector('.sheet'),
          dialog: !!document.querySelector('.chat-search-dialog'),
        })`);
        assert(
          !state.row && !state.sheet && !state.dialog,
          `移动 ${width}px 会话页：${item.label} 不触发 Ctrl+F`,
          JSON.stringify(state),
        );
      }

      await pressShortcut(cdp, 'f', { ctrl: true });
      await cdp.waitFor(
        `!!document.querySelector('#mobileConvoSearchRow .dev-search-input') && document.activeElement === document.querySelector('#mobileConvoSearchRow .dev-search-input')`,
        `移动 ${width}px 会话页 Ctrl+F 展开并聚焦`,
      );
      const convoF = await cdp.eval(`({
        row: !!document.querySelector('#mobileConvoSearchRow'),
        focused: document.activeElement === document.querySelector('#mobileConvoSearchRow .dev-search-input'),
        sheet: !!document.querySelector('.sheet'),
        list: document.querySelectorAll('.convo').length,
      })`);
      assert(
        convoF.row && convoF.focused && !convoF.sheet && convoF.list >= 2,
        `移动 ${width}px 会话页 Ctrl+F 展开行内搜索并聚焦`,
        JSON.stringify(convoF),
      );
      await cdp.typeInto('#mobileConvoSearchRow .dev-search-input', 'Bob');
      await cdp.waitFor(
        `document.querySelectorAll('#mobileConvoSearchResults .cs-row, #mobileConvoSearchResults .cs-convo-row').length > 0`,
        `移动 ${width}px 会话页 Ctrl+F 再聚焦前输入`,
      );
      await cdp.eval(`document.querySelector('#mobileConvoSearchRow .dev-search-input')?.blur()`);
      await sleep(100);
      await pressShortcut(cdp, 'f', { ctrl: true });
      await cdp.waitFor(
        `!!document.querySelector('#mobileConvoSearchRow .dev-search-input') && document.activeElement === document.querySelector('#mobileConvoSearchRow .dev-search-input')`,
        `移动 ${width}px 已展开搜索行 Ctrl+F 重新聚焦`,
      );
      const again = await cdp.eval(`({
        open: !!document.querySelector('#mobileConvoSearchRow'),
        focused: document.activeElement === document.querySelector('#mobileConvoSearchRow .dev-search-input'),
        value: document.querySelector('#mobileConvoSearchRow .dev-search-input')?.value ?? '',
      })`);
      assert(
        again.open && again.focused && again.value === 'Bob',
        `移动 ${width}px 已展开搜索行再按 Ctrl+F 只聚焦不收起`,
        JSON.stringify(again),
      );
      await cdp.pressKey('Escape');
      await cdp.waitFor(`document.querySelector('#mobileConvoSearchRow .dev-search-input')?.value === ''`, `移动 ${width}px Ctrl+F 测试清空`);
      await cdp.pressKey('Escape');
      await cdp.waitFor(`!document.querySelector('#mobileConvoSearchRow')`, `移动 ${width}px Ctrl+F 测试收起`);

      await pressShortcut(cdp, 'f', { meta: true });
      await cdp.waitFor(
        `!!document.querySelector('#mobileConvoSearchRow .dev-search-input') && document.activeElement === document.querySelector('#mobileConvoSearchRow .dev-search-input')`,
        `移动 ${width}px Meta+F 展开并聚焦`,
      );
      assert(true, `移动 ${width}px Meta+F 同样触发当前页搜索`);
      await cdp.pressKey('Escape');
      await cdp.waitFor(`!document.querySelector('#mobileConvoSearchRow')`, `移动 ${width}px Meta+F 后收起`);

      // 设备页（≥4）Ctrl+F。
      await cdp.click('.tab-item', 2);
      await cdp.waitFor(`document.querySelectorAll('.appmain .drow').length === 4`, `移动 ${width}px 快捷键：设备页 4 台`);
      const devAria = await cdp.eval(
        `document.querySelector('.appmain .dev-search-btn')?.getAttribute('aria-keyshortcuts') ?? ''`,
      );
      assert(devAria === 'Control+F', `移动 ${width}px 设备页搜索图标标注 Ctrl+F`, devAria);
      await pressShortcut(cdp, 'f', { ctrl: true });
      await cdp.waitFor(
        `!!document.querySelector('#mobileDevSearchRow .dev-search-input') && document.activeElement === document.querySelector('#mobileDevSearchRow .dev-search-input')`,
        `移动 ${width}px 设备页 Ctrl+F 展开并聚焦`,
      );
      const devF = await cdp.eval(`({
        active: document.querySelector('.tab-item.active')?.textContent?.trim() ?? '',
        focused: document.activeElement === document.querySelector('#mobileDevSearchRow .dev-search-input'),
        sheet: !!document.querySelector('.sheet'),
      })`);
      assert(
        devF.active.includes('设备') && devF.focused && !devF.sheet,
        `移动 ${width}px 设备页 Ctrl+F 展开设备搜索并聚焦`,
        JSON.stringify(devF),
      );
      await cdp.pressKey('Escape');
      await cdp.waitFor(`!document.querySelector('#mobileDevSearchRow')`, `移动 ${width}px 设备页 Ctrl+F 测试收起`);

      // 设备页 Meta+K 仍切回会话页全局行内搜索。
      await pressShortcut(cdp, 'k', { meta: true });
      await cdp.waitFor(
        `document.querySelector('.tab-item.active')?.textContent?.includes('会话') && document.activeElement === document.querySelector('#mobileConvoSearchRow .dev-search-input')`,
        `移动 ${width}px 设备页 Meta+K 切回会话页并展开行内搜索`,
      );
      assert(true, `移动 ${width}px 设备页 Meta+K 仍打开全局会话搜索`);
      await cdp.pressKey('Escape');
      await cdp.waitFor(`!document.querySelector('#mobileConvoSearchRow')`, `移动 ${width}px Meta+K 测试收起`);

      // 文件页三页签 Ctrl+F。
      await cdp.click('.tab-item', 1);
      await cdp.waitFor(`!!document.querySelector('.seg')`, `移动 ${width}px 快捷键：文件页`);
      const fileCases = [
        { seg: 0, label: '收件', ready: `document.querySelectorAll('.appmain .inbox-node:not(.nested)').length === 4`, rowId: 'mobileInboxSearchRow' },
        { seg: 1, label: '本机', ready: `document.querySelectorAll('.appmain .litem').length === 4`, rowId: 'mobileLocalSearchRow' },
        { seg: 2, label: '浏览', ready: `document.querySelectorAll('.appmain .card.list > .noderow').length === 4`, rowId: 'mobileBrowseSearchRow' },
      ];
      for (const c of fileCases) {
        await cdp.click('.seg-item', c.seg);
        await cdp.waitFor(c.ready, `移动 ${width}px 快捷键：文件页 ${c.label} 4 条`);
        await pressShortcut(cdp, 'f', { ctrl: true });
        const input = `#${c.rowId} .dev-search-input`;
        await cdp.waitFor(
          `!!document.querySelector(${JSON.stringify(input)}) && document.activeElement === document.querySelector(${JSON.stringify(input)})`,
          `移动 ${width}px ${c.label}页 Ctrl+F 展开并聚焦`,
        );
        const state = await cdp.eval(`({
          active: document.querySelector('.tab-item.active')?.textContent?.trim() ?? '',
          focused: document.activeElement === document.querySelector(${JSON.stringify(input)}),
          sheet: !!document.querySelector('.sheet'),
        })`);
        assert(
          state.active.includes('文件') && state.focused && !state.sheet,
          `移动 ${width}px ${c.label}页 Ctrl+F 展开当前页签搜索并聚焦`,
          JSON.stringify(state),
        );
        await cdp.pressKey('Escape');
        await cdp.waitFor(`!document.querySelector('#${c.rowId}')`, `移动 ${width}px ${c.label}页 Ctrl+F 测试收起`);
      }

      // 设置页无搜索入口：回退会话全局行内搜索。
      await cdp.click('.tab-item', 3);
      await cdp.waitFor(`document.querySelector('.tab-item.active')?.textContent?.includes('设置')`, `移动 ${width}px 快捷键：设置页`);
      await pressShortcut(cdp, 'F', { ctrl: true });
      await cdp.waitFor(
        `document.querySelector('.tab-item.active')?.textContent?.includes('会话') && document.activeElement === document.querySelector('#mobileConvoSearchRow .dev-search-input')`,
        `移动 ${width}px 设置页 Ctrl+F 回退会话全局搜索`,
      );
      const settingsFallback = await cdp.eval(`({
        active: document.querySelector('.tab-item.active')?.textContent?.trim() ?? '',
        focused: document.activeElement === document.querySelector('#mobileConvoSearchRow .dev-search-input'),
        sheet: !!document.querySelector('.sheet'),
        list: document.querySelectorAll('.convo').length,
      })`);
      assert(
        settingsFallback.active.includes('会话') && settingsFallback.focused && !settingsFallback.sheet && settingsFallback.list >= 2,
        `移动 ${width}px 设置页 Ctrl+F 回退会话页全局行内搜索`,
        JSON.stringify(settingsFallback),
      );
      await cdp.pressKey('Escape');
      await cdp.waitFor(`!document.querySelector('#mobileConvoSearchRow')`, `移动 ${width}px 设置页 Ctrl+F 回退后收起`);

      // 聊天页 Ctrl+F：打开当前会话「查找聊天记录」底板，聚焦输入；已打开再按只聚焦。
      await cdp.click('.convo', 0);
      await cdp.waitFor(`document.querySelectorAll('.chatlog .msg').length === 120`, `移动 ${width}px 快捷键：打开 Alice 会话`);
      await pressShortcut(cdp, 'f', { ctrl: true });
      await cdp.waitFor(
        `!!document.querySelector('.sheet #chatSearchInput') && document.activeElement === document.querySelector('.sheet #chatSearchInput')`,
        `移动 ${width}px 聊天页 Ctrl+F 打开当前会话查找聊天记录并聚焦`,
      );
      const chatF = await cdp.eval(`({
        sheet: !!document.querySelector('.sheet'),
        title: document.querySelector('.sheet .sheet-title')?.textContent?.trim() ?? '',
        focused: document.activeElement === document.querySelector('.sheet #chatSearchInput'),
        row: !!document.querySelector('#mobileConvoSearchRow'),
      })`);
      assert(
        chatF.sheet && chatF.focused && chatF.title.includes('查找聊天记录') && !chatF.row,
        `移动 ${width}px 聊天页 Ctrl+F 打开当前会话「查找聊天记录」底板并聚焦输入`,
        JSON.stringify(chatF),
      );
      await cdp.eval(`document.querySelector('.sheet #chatSearchInput')?.blur()`);
      await pressShortcut(cdp, 'f', { ctrl: true });
      await sleep(100);
      const chatFAgain = await cdp.eval(`({
        sheets: document.querySelectorAll('.sheet').length,
        focused: document.activeElement === document.querySelector('.sheet #chatSearchInput'),
        row: !!document.querySelector('#mobileConvoSearchRow'),
      })`);
      assert(
        chatFAgain.sheets === 1 && chatFAgain.focused && !chatFAgain.row,
        `移动 ${width}px 当前会话搜索底板已打开时 Ctrl+F 仅聚焦输入且不叠层`,
        JSON.stringify(chatFAgain),
      );
      await cdp.pressKey('Escape');
      await cdp.waitFor(`!document.querySelector('.sheet')`, `移动 ${width}px 关闭当前会话搜索底板`);

      // 其他底板（会话操作）打开时 Ctrl+F 不叠层。
      await cdp.click('button.icon-btn[aria-label="会话操作"]');
      await cdp.waitFor(`!!document.querySelector('.sheet')`, `移动 ${width}px 快捷键：会话操作底板`);
      await pressShortcut(cdp, 'f', { ctrl: true });
      await sleep(120);
      const actionSheet = await cdp.eval(`({
        sheets: document.querySelectorAll('.sheet').length,
        layer: !!document.querySelector('.sheet-layer.open'),
        search: !!document.querySelector('.sheet #chatSearchInput'),
        row: !!document.querySelector('#mobileConvoSearchRow'),
        chat: !!document.querySelector('.chatlog'),
      })`);
      assert(
        actionSheet.sheets === 1 && actionSheet.layer && !actionSheet.search && !actionSheet.row && actionSheet.chat,
        `移动 ${width}px 其他底板打开时 Ctrl+F 不叠层`,
        JSON.stringify(actionSheet),
      );
      await cdp.pressKey('Escape');
      await cdp.waitFor(`!document.querySelector('.sheet')`, `移动 ${width}px 关闭会话操作底板`);

      // 聊天页 Ctrl+K：退回会话列表并展开行内全局搜索。
      await pressShortcut(cdp, 'k', { ctrl: true });
      await cdp.waitFor(
        `!document.querySelector('.chatlog') && document.querySelector('.tab-item.active')?.textContent?.includes('会话') && document.activeElement === document.querySelector('#mobileConvoSearchRow .dev-search-input')`,
        `移动 ${width}px 聊天页 Ctrl+K 退回会话列表并展开行内搜索`,
      );
      const chatK = await cdp.eval(`({
        focused: document.activeElement === document.querySelector('#mobileConvoSearchRow .dev-search-input'),
        sheet: !!document.querySelector('.sheet'),
        list: document.querySelectorAll('.convo').length,
      })`);
      assert(
        chatK.focused && !chatK.sheet && chatK.list >= 2,
        `移动 ${width}px 聊天页 Ctrl+K 退出会话并聚焦全局行内搜索`,
        JSON.stringify(chatK),
      );
      await cdp.pressKey('Escape');
      await cdp.waitFor(`!document.querySelector('#mobileConvoSearchRow')`, `移动 ${width}px 聊天页 Ctrl+K 测试收起`);

      assert(
        cdp.errors.length === 0 && cdp.consoleErrors.length === 0,
        `移动 ${width}px 搜索快捷键流程无异常与 console.error`,
        cdp.errors.concat(cdp.consoleErrors).join('; '),
      );
    } catch (err) {
      await logScenarioDiagnostics(cdp);
      throw err;
    } finally {
      await cdp.close();
    }
  }

  // 设备 <4：Ctrl+F 回退会话全局搜索。
  {
    const { cdp } = await openPage(browser, url, 'mobile', width, height, {
      devices: DEVICE_SEARCH_FIXTURE.slice(0, 3),
    });
    try {
      await cdp.waitFor(`document.querySelectorAll('.convo').length >= 2`, `移动 ${width}px 设备<4：启动完成`);
      await cdp.click('.tab-item', 2);
      await cdp.waitFor(`document.querySelectorAll('.appmain .drow').length === 3`, `移动 ${width}px 设备<4：设备页 3 台`);
      const toggles = await cdp.eval(`document.querySelectorAll('.appmain .dev-search-btn').length`);
      assert(toggles === 0, `移动 ${width}px 设备<4：无搜索入口`, String(toggles));
      await pressShortcut(cdp, 'f', { ctrl: true });
      await cdp.waitFor(
        `document.querySelector('.tab-item.active')?.textContent?.includes('会话') && document.activeElement === document.querySelector('#mobileConvoSearchRow .dev-search-input')`,
        `移动 ${width}px 设备<4 时 Ctrl+F 回退会话页全局搜索`,
      );
      const fallback = await cdp.eval(`({
        active: document.querySelector('.tab-item.active')?.textContent?.trim() ?? '',
        focused: document.activeElement === document.querySelector('#mobileConvoSearchRow .dev-search-input'),
        devRow: !!document.querySelector('#mobileDevSearchRow'),
        sheet: !!document.querySelector('.sheet'),
        list: document.querySelectorAll('.convo').length,
      })`);
      assert(
        fallback.active.includes('会话') && fallback.focused && !fallback.devRow && !fallback.sheet && fallback.list >= 2,
        `移动 ${width}px 设备低于阈值时 Ctrl+F 回退会话页全局行内搜索`,
        JSON.stringify(fallback),
      );
      assert(
        cdp.errors.length === 0 && cdp.consoleErrors.length === 0,
        `移动 ${width}px 设备<4 快捷键流程无异常与 console.error`,
        cdp.errors.concat(cdp.consoleErrors).join('; '),
      );
    } catch (err) {
      await logScenarioDiagnostics(cdp);
      throw err;
    } finally {
      await cdp.close();
    }
  }

  // 文件三页签低于阈值：Ctrl+F 回退会话全局搜索。
  {
    const { cdp } = await openPage(browser, url, 'mobile', width, height, {
      devices: FILE_SEARCH_DEVICES,
      inbox: FILE_INBOX_FIXTURE.slice(0, 3),
      shares: FILE_SHARES_FIXTURE.slice(0, 3),
      peerShares: {
        'dev-a': FILE_PEER_SHARES_FIXTURE['dev-a'].slice(0, 3),
        'dev-b': FILE_PEER_SHARES_FIXTURE['dev-b'],
      },
    });
    try {
      await cdp.waitFor(`document.querySelectorAll('.convo').length >= 2`, `移动 ${width}px 文件<4：启动完成`);
      const cases = [
        { seg: 0, label: '收件', ready: `document.querySelectorAll('.appmain .inbox-node:not(.nested)').length === 3` },
        { seg: 1, label: '本机', ready: `document.querySelectorAll('.appmain .litem').length === 3` },
        { seg: 2, label: '浏览', ready: `document.querySelectorAll('.appmain .card.list > .noderow').length === 3` },
      ];
      for (const c of cases) {
        await cdp.click('.tab-item', 1);
        await cdp.waitFor(`!!document.querySelector('.seg')`, `移动 ${width}px 文件<4：文件页（${c.label}）`);
        await cdp.click('.seg-item', c.seg);
        await cdp.waitFor(c.ready, `移动 ${width}px 文件<4：${c.label} 3 条`);
        const toggles = await cdp.eval(`document.querySelectorAll('.appmain .dev-search-btn').length`);
        assert(toggles === 0, `移动 ${width}px 文件<4：${c.label}页无搜索入口`, String(toggles));
        await pressShortcut(cdp, 'f', { ctrl: true });
        await cdp.waitFor(
          `document.querySelector('.tab-item.active')?.textContent?.includes('会话') && document.activeElement === document.querySelector('#mobileConvoSearchRow .dev-search-input')`,
          `移动 ${width}px 文件<4 ${c.label}页 Ctrl+F 回退会话页全局搜索`,
        );
        const fallback = await cdp.eval(`({
          active: document.querySelector('.tab-item.active')?.textContent?.trim() ?? '',
          focused: document.activeElement === document.querySelector('#mobileConvoSearchRow .dev-search-input'),
          segRows: document.querySelectorAll('#mobileInboxSearchRow, #mobileLocalSearchRow, #mobileBrowseSearchRow').length,
          sheet: !!document.querySelector('.sheet'),
          list: document.querySelectorAll('.convo').length,
        })`);
        assert(
          fallback.active.includes('会话') && fallback.focused && fallback.segRows === 0 && !fallback.sheet && fallback.list >= 2,
          `移动 ${width}px 文件${c.label}页低于阈值时 Ctrl+F 回退会话页全局行内搜索`,
          JSON.stringify(fallback),
        );
        await cdp.pressKey('Escape');
        await cdp.waitFor(`!document.querySelector('#mobileConvoSearchRow')`, `移动 ${width}px 文件<4 ${c.label}页回退后收起`);
      }
      assert(
        cdp.errors.length === 0 && cdp.consoleErrors.length === 0,
        `移动 ${width}px 文件<4 快捷键流程无异常与 console.error`,
        cdp.errors.concat(cdp.consoleErrors).join('; '),
      );
    } catch (err) {
      await logScenarioDiagnostics(cdp);
      throw err;
    } finally {
      await cdp.close();
    }
  }
}


/**
 * 托盘悬停卡片页面（`tray-card.html`，桌面多页入口）：mock 载荷渲染、条目/头部点击、
 * hover 上报、事件更新重渲染（1 条未读、隐藏 more）、Esc 隐藏、无 console 错误。
 */
async function scenarioTrayCard(browser, desktopUrl) {
  const cardPayload = {
    title: '3 条未读',
    count: 3,
    items: [
      {
        kind: 'direct',
        convoKey: 'dev:dev-a',
        name: 'Alice-PC',
        preview: '明天下午两点前给我',
        time: '12:30',
        unread: 3,
      },
      {
        kind: 'group',
        name: '设计评审群',
        sender: '张三',
        preview: '这个方案可以',
        time: '11:20',
        unread: 2,
        badge: '群聊',
      },
      {
        kind: 'invite',
        name: '周末爬山群',
        sender: 'Bob-Phone',
        preview: '邀请你加入群聊',
        badge: '邀请',
      },
    ],
    more: 2,
    moreText: '还有 2 条',
    footer: '点击打开 OrbDrop',
  };
  // 窗口 = 可视卡片 320×294 + 四周阴影留白 18（CARD_SHADOW_PAD）：356×330。
  const page = await browser.newPage(356, 330);
  const cdp = page.cdp;
  try {
    await cdp.send('Page.addScriptToEvaluateOnNewDocument', {
      source: MOCK_SRC('desktop', { trayCard: cardPayload }),
    });
    await cdp.send('Page.navigate', { url: `${desktopUrl}tray-card.html` });
    await cdp.waitFor(
      `document.readyState === 'complete' && !!document.querySelector('.tc-card')`,
      '托盘卡片渲染',
      10_000,
    );
    await sleep(120);

    const snap = await cdp.eval(`(() => {
      const card = document.querySelector('.tc-card');
      const items = [...document.querySelectorAll('.tc-item')];
      const rect = card?.getBoundingClientRect();
      return {
        title: document.querySelector('.tc-title')?.textContent?.trim() ?? '',
        count: document.querySelector('.tc-count')?.textContent?.trim() ?? '',
        itemCount: items.length,
        names: items.map((el) => el.querySelector('.tc-name')?.textContent?.trim() ?? ''),
        sender: items[1]?.querySelector('.tc-sender')?.textContent?.trim() ?? '',
        badge: items[1]?.querySelector('.tc-badge')?.textContent?.trim() ?? '',
        unread: items[0]?.querySelector('.tc-unread')?.textContent?.trim() ?? '',
        time: items[0]?.querySelector('.tc-time')?.textContent?.trim() ?? '',
        preview: items[0]?.querySelector('.tc-text')?.textContent?.trim() ?? '',
        avatar: items[0]?.querySelector('.tc-avatar')?.textContent?.trim() ?? '',
        inviteAvatar: items[2]?.querySelector('.tc-avatar')?.textContent?.trim() ?? '',
        more: document.querySelector('.tc-more')?.textContent?.trim() ?? '',
        footer: document.querySelector('.tc-footer')?.textContent?.trim() ?? '',
        cardW: rect?.width ?? 0,
        cardH: rect?.height ?? 0,
        overflowX: document.documentElement.scrollWidth > window.innerWidth,
        bodyBg: getComputedStyle(document.body).backgroundColor,
      };
    })()`);
    assert(
      snap.title === '3 条未读' && snap.count === '3' && snap.itemCount === 3,
      '托盘卡片：标题/计数/3 条条目',
      JSON.stringify(snap),
    );
    assert(
      snap.names.join(',') === 'Alice-PC,设计评审群,周末爬山群' &&
        snap.sender === '张三' &&
        snap.badge === '群聊' &&
        snap.unread === '3' &&
        snap.time === '12:30' &&
        snap.preview === '明天下午两点前给我' &&
        snap.avatar === 'A' &&
        snap.inviteAvatar === '✉',
      '托盘卡片：条目内容（头像/名称/群标签/发送者/时间/未读/预览）',
      JSON.stringify(snap),
    );
    assert(
      snap.more === '还有 2 条' && snap.footer === '点击打开 OrbDrop',
      '托盘卡片：还有 N 条与底部提示',
      JSON.stringify(snap),
    );
    assert(
      Math.abs(snap.cardW - 320) <= 1 &&
        Math.abs(snap.cardH - 294) <= 1 &&
        !snap.overflowX &&
        snap.bodyBg === 'rgba(0, 0, 0, 0)',
      '托盘卡片：320px 可视宽 / 294px 高 / 无横向溢出 / 透明窗口背景',
      JSON.stringify(snap),
    );

    const calls = () => cdp.eval(`(window.__MOCK_CALLS__ || []).slice()`);
    const initialCalls = await calls();
    assert(
      initialCalls.some((c) => c.cmd === 'tray_card_state') &&
        initialCalls.some((c) => c.cmd === 'tray_card_ready'),
      '托盘卡片：挂载时读取 tray_card_state 并上报 tray_card_ready',
      JSON.stringify(initialCalls.map((c) => c.cmd)),
    );

    // hover 上报（进入 / 离开）
    await cdp.send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: 160, y: 80, button: 'none', buttons: 0 });
    await cdp.waitFor(
      `(window.__MOCK_CALLS__ || []).some((c) => c.cmd === 'tray_card_hover' && c.args.hovered === true)`,
      '托盘卡片 mouseenter 上报',
    );
    await cdp.eval(`document.querySelector('.tc-shell').dispatchEvent(new MouseEvent('mouseleave'))`);
    await cdp.waitFor(
      `(window.__MOCK_CALLS__ || []).some((c) => c.cmd === 'tray_card_hover' && c.args.hovered === false)`,
      '托盘卡片 mouseleave 上报',
    );

    // 点击第一条未读会话 → tray_card_open({ convoKey })
    const itemRect = await cdp.eval(`(() => {
      const r = document.querySelectorAll('.tc-item')[0].getBoundingClientRect();
      return { x: r.left + r.width / 2, y: r.top + r.height / 2 };
    })()`);
    await cdp.mouseClickAt(itemRect.x, itemRect.y);
    await cdp.waitFor(
      `(window.__MOCK_CALLS__ || []).some((c) => c.cmd === 'tray_card_open' && c.args.convoKey === 'dev:dev-a')`,
      '托盘卡片条目点击打开对应会话',
    );

    // 点击头部 → tray_card_open({ convoKey: null })（与托盘左键同一套落点）
    const headRect = await cdp.eval(`(() => {
      const r = document.querySelector('.tc-head').getBoundingClientRect();
      return { x: r.left + 24, y: r.top + r.height / 2 };
    })()`);
    await cdp.mouseClickAt(headRect.x, headRect.y);
    await cdp.waitFor(
      `(window.__MOCK_CALLS__ || []).some((c) => c.cmd === 'tray_card_open' && c.args.convoKey === null)`,
      '托盘卡片头部点击打开主面板落点',
    );

    // 载荷事件更新 → 重渲染为 1 条未读、隐藏 more
    const nextPayload = {
      title: '1 条未读',
      count: 1,
      items: [
        {
          kind: 'direct',
          convoKey: 'dev:dev-b',
          name: 'Bob-Phone',
          preview: '在吗',
          time: '12:31',
          unread: 1,
        },
      ],
      footer: '点击打开 OrbDrop',
    };
    await cdp.eval(`window.__mockEmit('orb://tray_card', ${JSON.stringify(nextPayload)})`);
    await cdp.waitFor(
      `document.querySelector('.tc-title')?.textContent?.trim() === '1 条未读'`,
      '托盘卡片事件更新标题',
    );
    const updated = await cdp.eval(`({
      itemCount: document.querySelectorAll('.tc-item').length,
      hasMore: !!document.querySelector('.tc-more'),
      name: document.querySelector('.tc-name')?.textContent?.trim() ?? '',
    })`);
    assert(
      updated.itemCount === 1 && !updated.hasMore && updated.name === 'Bob-Phone',
      '托盘卡片：事件更新后重渲染（1 条、无还有提示）',
      JSON.stringify(updated),
    );

    // Esc → tray_card_hide
    await cdp.pressKey('Escape');
    await cdp.waitFor(
      `(window.__MOCK_CALLS__ || []).some((c) => c.cmd === 'tray_card_hide')`,
      '托盘卡片 Esc 隐藏',
    );
    assert(
      cdp.errors.length === 0 && cdp.consoleErrors.length === 0,
      '托盘卡片页面无异常与 console.error',
      cdp.errors.concat(cdp.consoleErrors).join('; '),
    );
  } catch (err) {
    await logScenarioDiagnostics(cdp);
    throw err;
  } finally {
    await cdp.close();
  }
}

/** 悬浮窗右键菜单的 DOM 快照。 */
async function orbCtxSnapshot(cdp) {
  return cdp.eval(`(() => {
    const root = document.querySelector('[data-od-id="ctx-menu"]');
    if (!root) return null;
    const r = root.getBoundingClientRect();
    return {
      items: [...root.querySelectorAll('.ctx-item')].map((b) => b.textContent.trim()),
      compact: root.classList.contains('is-compact'),
      shown: root.classList.contains('show'),
      rect: { l: r.left, t: r.top, r: r.right, b: r.bottom },
      vw: window.innerWidth,
      vh: window.innerHeight,
    };
  })()`);
}

async function scenarioTrayOnlyMode(browser, desktopUrl) {
  console.log('\n--- 纯托盘模式（桌面 488px）---');
  const { cdp } = await openPage(browser, desktopUrl, 'desktop', 488, 660, { showOrb: false });
  try {
    await cdp.waitFor(`document.querySelector('.orb-stage')?.classList.contains('tray-only')`, '纯托盘模式：stage 标记 tray-only');
    assert(
      await cdp.eval(`!document.querySelector('.orb') && !document.querySelector('.rq')`),
      '纯托盘模式：不渲染悬浮球 / 圆角卡片',
    );
    const zoneVisibility = await cdp.eval(`getComputedStyle(document.querySelector('.orb-zone')).visibility`);
    assert(zoneVisibility === 'hidden', '纯托盘模式：折叠态悬浮体热区隐藏', zoneVisibility);

    // 托盘/热键重新叫回窗口后展开面板，展开态也不渲染悬浮体。
    await cdp.eval(`window.__mockEmit('orb://show', undefined)`);
    await cdp.waitFor(`document.querySelector('.orb-stage')?.classList.contains('open')`, '纯托盘模式：orb://show 展开面板');
    assert(
      await cdp.eval(`!document.querySelector('.orb') && !document.querySelector('.rq')`),
      '纯托盘模式：面板展开时仍不渲染悬浮体',
    );

    // 设置页：显示悬浮窗为关、悬浮形态隐藏、全局快捷键保留；重新打开任一开关立即写回 showOrb。
    await cdp.click('.ua-tab', 3);
    await cdp.waitFor(`!!document.querySelector('.ua-main.is-settings')`, '纯托盘模式：设置页');
    const initial = await cdp.eval(`(() => {
      const el = document.querySelector('[data-show-orb]');
      const text = document.querySelector('.ua-main.is-settings')?.textContent ?? '';
      return el ? { checked: el.checked, shape: !!document.querySelector('.shape-picker'), shortcut: text.includes('全局快捷键') } : null;
    })()`);
    assert(
      !!initial && initial.checked === false && initial.shape === false && initial.shortcut === true,
      '纯托盘模式：设置页关闭「显示悬浮窗」并隐藏悬浮形态，保留全局快捷键',
      JSON.stringify(initial),
    );
    await cdp.eval(`document.querySelector('[data-show-orb]').click()`);
    await cdp.waitFor(`!!document.querySelector('.shape-picker')`, '纯托盘模式：打开显示悬浮窗后悬浮形态控件出现');
    await cdp.waitFor(
      `(window.__MOCK_CALLS__ || []).some((c) => c.cmd === 'update_settings' && c.args?.req?.showOrb === true)`,
      '纯托盘模式：打开显示悬浮窗写回 showOrb=true',
    );
    assert(true, '纯托盘模式：显示悬浮窗打开后保存 showOrb=true');
    await cdp.eval(`document.querySelector('[data-show-orb]').click()`);
    await cdp.waitFor(`!document.querySelector('.shape-picker')`, '纯托盘模式：关闭显示悬浮窗后悬浮形态控件隐藏');
    await cdp.waitFor(
      `(window.__MOCK_CALLS__ || []).filter((c) => c.cmd === 'update_settings' && c.args?.req?.showOrb === false).length > 0`,
      '纯托盘模式：关闭显示悬浮窗写回 showOrb=false',
    );
    assert(true, '纯托盘模式：显示悬浮窗关闭后保存 showOrb=false');

    // 收起面板 → 右上角按钮改称「隐藏到托盘」，点击后调 hide_to_tray（不发贴边动画）。
    const hideLabel = await cdp.eval(
      `document.querySelectorAll('.ua-appbar button.ua-iconbtn').length ? [...document.querySelectorAll('.ua-appbar button.ua-iconbtn')].some((b) => b.getAttribute('aria-label') === '隐藏到托盘') : false`,
    );
    assert(hideLabel === true, '纯托盘模式：主界面右上角收起按钮改为「隐藏到托盘」');
    const hideBefore = await cdp.eval(
      `(window.__MOCK_CALLS__ || []).filter((c) => c.cmd === 'hide_to_tray').length`,
    );
    await cdp.click('button[aria-label="隐藏到托盘"]');
    await cdp.waitFor(
      `(window.__MOCK_CALLS__ || []).filter((c) => c.cmd === 'hide_to_tray').length > ${hideBefore}`,
      '纯托盘模式：收起面板调用 hide_to_tray',
    );
    await cdp.waitFor(`!document.querySelector('.orb-stage')?.classList.contains('open')`, '纯托盘模式：收起后面板关闭');
    assert(true, '纯托盘模式：收起面板隐藏到托盘');

    // 收起后全局快捷键（orb://hotkey，wasHidden=true）仍能打开面板；再按一次收起并隐藏。
    await cdp.eval(`window.__mockEmit('orb://hotkey', { wasHidden: true })`);
    await cdp.waitFor(`document.querySelector('.orb-stage')?.classList.contains('open')`, '纯托盘模式：热键在隐藏态打开面板');
    await cdp.eval(`window.__mockEmit('orb://hotkey', { wasHidden: false })`);
    await cdp.waitFor(
      `(window.__MOCK_CALLS__ || []).filter((c) => c.cmd === 'hide_to_tray').length > ${hideBefore + 1}`,
      '纯托盘模式：再按热键收起并隐藏到托盘',
    );
    assert(true, '纯托盘模式：全局快捷键保持可切换面板显隐');

    assert(
      cdp.errors.length === 0 && cdp.consoleErrors.length === 0,
      '纯托盘模式：无异常与 console.error',
      cdp.errors.concat(cdp.consoleErrors).join('; '),
    );
  } catch (err) {
    await logScenarioDiagnostics(cdp);
    throw err;
  } finally {
    await cdp.close();
  }
}

async function scenarioOrbContextMenu(browser, desktopUrl) {
  console.log('\n--- 悬浮窗右键菜单（桌面 488px）---');

  // 圆球：四项菜单 / Esc 关闭 / 在线直切 / 打开面板。
  {
    const { cdp } = await openPage(browser, desktopUrl, 'desktop', 488, 660);
    try {
      await cdp.waitFor(`!!document.querySelector('.orb')`, '悬浮球渲染');
      await cdp.click('.orb', 0, 'right');
      await cdp.waitFor(`!!document.querySelector('[data-od-id="ctx-menu"].show')`, '圆球右键菜单显形');
      const first = await orbCtxSnapshot(cdp);
      assert(
        !!first &&
          first.compact &&
          JSON.stringify(first.items) === JSON.stringify(['打开面板', '切换到离线', '切换为卡片', '设置…']),
        '圆球右键：紧凑菜单四项（打开面板 / 切换到离线 / 切换为卡片 / 设置…）',
        JSON.stringify(first),
      );
      assert(
        first.rect.l >= 0 && first.rect.t >= 0 && first.rect.r <= first.vw && first.rect.b <= first.vh,
        '圆球右键：菜单落在窗口内',
        JSON.stringify(first.rect),
      );

      await cdp.pressKey('Escape');
      await cdp.waitFor(`!document.querySelector('[data-od-id="ctx-menu"]')`, '圆球右键：Esc 关闭菜单');

      // 切换到离线：菜单关、状态离线、下一次菜单项变成「切换到在线」。
      await cdp.click('.orb', 0, 'right');
      await cdp.waitFor(`!!document.querySelector('[data-od-id="ctx-menu"].show')`, '圆球右键菜单再次显形');
      await cdp.click('[data-od-id="ctx-menu"] .ctx-item', 1);
      await cdp.waitFor(`document.querySelector('.orb-stage')?.classList.contains('offline')`, '圆球右键：切到离线');
      const call = await cdp.eval(
        `(window.__MOCK_CALLS__ || []).filter((c) => c.cmd === 'set_online').at(-1)?.args ?? null`,
      );
      assert(call && call.online === false, '圆球右键：切离线调用 set_online(false)', JSON.stringify(call));
      await cdp.waitFor(`!document.querySelector('[data-od-id="ctx-menu"]')`, '圆球右键：选择后菜单关闭');

      await cdp.click('.orb', 0, 'right');
      await cdp.waitFor(`!!document.querySelector('[data-od-id="ctx-menu"].show')`, '圆球右键菜单第三次显形');
      const second = await orbCtxSnapshot(cdp);
      assert(second.items[1] === '切换到在线', '圆球右键：离线后变为「切换到在线」', JSON.stringify(second.items));

      await cdp.click('[data-od-id="ctx-menu"] .ctx-item', 0);
      await cdp.waitFor(`document.querySelector('.orb-stage')?.classList.contains('open')`, '圆球右键：打开面板');
      const tab = await cdp.eval(`document.querySelector('.ua-tab.active > span:last-child')?.textContent?.trim() ?? ''`);
      assert(tab === '会话', '圆球右键：打开面板落在会话页', tab);
      assert(
        cdp.errors.length === 0 && cdp.consoleErrors.length === 0,
        '圆球右键：无异常与 console.error',
        cdp.errors.concat(cdp.consoleErrors).join('; '),
      );
    } catch (err) {
      await logScenarioDiagnostics(cdp);
      throw err;
    } finally {
      await cdp.close();
    }
  }

  // 圆角卡片：header/空白弹悬浮窗菜单；最外层共享项仍弹条目菜单；切换形态可用。
  {
    const { cdp } = await openPage(browser, desktopUrl, 'desktop', 488, 660, { orbShape: 'rect' });
    try {
      await cdp.waitFor(`!!document.querySelector('.rq')`, '圆角卡片渲染');
      await cdp.click('.rq-head', 0, 'right');
      await cdp.waitFor(`!!document.querySelector('[data-od-id="ctx-menu"].show')`, '卡片右键菜单显形');
      const head = await orbCtxSnapshot(cdp);
      assert(
        !!head &&
          head.compact &&
          JSON.stringify(head.items) === JSON.stringify(['打开面板', '切换到离线', '切换为圆球', '设置…']),
        '卡片右键：标题区弹出悬浮窗菜单（当前为卡片 → 切换为圆球）',
        JSON.stringify(head),
      );

      // 最外层共享项仍走条目菜单（不是悬浮窗菜单）。
      await cdp.pressKey('Escape');
      await cdp.waitFor(`!document.querySelector('[data-od-id="ctx-menu"]')`, '卡片右键：Esc 关闭菜单');
      await cdp.click('.rq-item:not(.is-up)', 0, 'right');
      await cdp.waitFor(`!!document.querySelector('[data-od-id="ctx-menu"].show')`, '卡片共享项右键菜单显形');
      const item = await orbCtxSnapshot(cdp);
      assert(
        !!item && item.items.includes('复制路径') && !item.items.includes('切换为圆球'),
        '卡片右键：最外层共享项仍弹条目菜单（复制路径，不是悬浮窗菜单）',
        JSON.stringify(item.items),
      );
      await cdp.pressKey('Escape');
      await cdp.waitFor(`!document.querySelector('[data-od-id="ctx-menu"]')`, '卡片右键：关闭条目菜单');

      // 切换为圆球 → .rq 换成 .orb，设置里写回 orbShape=circle。
      await cdp.click('.rq-head', 0, 'right');
      await cdp.waitFor(`!!document.querySelector('[data-od-id="ctx-menu"].show')`, '卡片右键菜单再次显形');
      await cdp.click('[data-od-id="ctx-menu"] .ctx-item', 2);
      await cdp.waitFor(`!!document.querySelector('.orb') && !document.querySelector('.rq')`, '卡片右键：切换为圆球');
      const shapeCall1 = await cdp.eval(
        `(window.__MOCK_CALLS__ || []).filter((c) => c.cmd === 'update_settings').at(-1)?.args?.req?.orbShape ?? null`,
      );
      assert(shapeCall1 === 'circle', '卡片右键：切换形态写回 orbShape=circle', String(shapeCall1));

      // 再切回圆角卡片。
      await cdp.click('.orb', 0, 'right');
      await cdp.waitFor(`!!document.querySelector('[data-od-id="ctx-menu"].show')`, '切换后圆球右键菜单显形');
      await cdp.click('[data-od-id="ctx-menu"] .ctx-item', 2);
      await cdp.waitFor(`!!document.querySelector('.rq') && !document.querySelector('.orb')`, '圆球右键：切回圆角卡片');
      const shapeCall2 = await cdp.eval(
        `(window.__MOCK_CALLS__ || []).filter((c) => c.cmd === 'update_settings').at(-1)?.args?.req?.orbShape ?? null`,
      );
      assert(shapeCall2 === 'rect', '圆球右键：切换形态写回 orbShape=rect', String(shapeCall2));
      assert(
        cdp.errors.length === 0 && cdp.consoleErrors.length === 0,
        '卡片右键：无异常与 console.error',
        cdp.errors.concat(cdp.consoleErrors).join('; '),
      );
    } catch (err) {
      await logScenarioDiagnostics(cdp);
      throw err;
    } finally {
      await cdp.close();
    }
  }

  // 圆球：「设置…」展开面板并落到设置页。
  {
    const { cdp } = await openPage(browser, desktopUrl, 'desktop', 488, 660);
    try {
      await cdp.waitFor(`!!document.querySelector('.orb')`, '悬浮球渲染（设置入口）');
      await cdp.click('.orb', 0, 'right');
      await cdp.waitFor(`!!document.querySelector('[data-od-id="ctx-menu"].show')`, '悬浮球右键菜单（设置入口）');
      await cdp.click('[data-od-id="ctx-menu"] .ctx-item', 3);
      await cdp.waitFor(
        `document.querySelector('.orb-stage')?.classList.contains('open') && document.querySelector('.ua-main')?.classList.contains('is-settings')`,
        '圆球右键：设置页展开',
      );
      const tab = await cdp.eval(`document.querySelector('.ua-tab.active > span:last-child')?.textContent?.trim() ?? ''`);
      assert(tab === '设置', '圆球右键：设置… 打开设置页', tab);
      assert(
        cdp.errors.length === 0 && cdp.consoleErrors.length === 0,
        '圆球右键（设置）：无异常与 console.error',
        cdp.errors.concat(cdp.consoleErrors).join('; '),
      );
    } catch (err) {
      await logScenarioDiagnostics(cdp);
      throw err;
    } finally {
      await cdp.close();
    }
  }
}

async function main() {
  const browserPath = findBrowser();
  if (!browserPath) {
    console.error('找不到 Edge/Chrome。请用 ORBDROP_BROWSER 指向浏览器可执行文件再跑 npm run test:smoke。');
    process.exit(1);
  }
  console.log(`浏览器：${browserPath}`);
  let desktopVite = null;
  let mobileVite = null;
  let browser = null;
  const cleanupErrors = [];
  try {
    // 从第一个资源创建起就纳入 finally：任何一步抛错都会回收已启动的 Vite / 浏览器。
    desktopVite = await startVite('development');
    mobileVite = await startVite('mobile');
    browser = await launchBrowser(browserPath);
    await scenarioDesktop(browser, desktopVite.url);
    await scenarioShareTrashAndLanguage(browser, desktopVite.url);
    await scenarioMobile(browser, mobileVite.url, 393, 852, { exerciseInvite: true });
    await scenarioMobile(browser, mobileVite.url, 360, 780);
    await scenarioConvoSearchInvitesAndEmpty(browser, desktopVite.url);
    await scenarioDeviceSearchDesktop(browser, desktopVite.url);
    await scenarioDeviceSearchMobile(browser, mobileVite.url, 393, 852);
    await scenarioDeviceSearchMobile(browser, mobileVite.url, 360, 780);
    await scenarioFileSearchDesktop(browser, desktopVite.url);
    await scenarioFileSearchMobile(browser, mobileVite.url, 393, 852);
    await scenarioFileSearchMobile(browser, mobileVite.url, 360, 780);
    await scenarioRecursiveFileSearchDesktop(browser, desktopVite.url);
    await scenarioRecursiveFileSearchMobile(browser, mobileVite.url, 393, 852);
    await scenarioRecursiveFileSearchMobile(browser, mobileVite.url, 360, 780);
    await scenarioSearchLimits(browser, desktopVite.url, 'desktop', 488, 660);
    await scenarioSearchLimits(browser, mobileVite.url, 'mobile', 393, 852);
    await scenarioSearchLimits(browser, mobileVite.url, 'mobile', 360, 780);
    await scenarioSearchSpacing(browser, desktopVite.url, mobileVite.url);
    await scenarioTitleTopSpacing(browser, desktopVite.url, mobileVite.url);
    await scenarioSearchShortcutsDesktop(browser, desktopVite.url);
    await scenarioSearchShortcutsMobile(browser, mobileVite.url, 393, 852);
    await scenarioTrayCard(browser, desktopVite.url);
    await scenarioOrbContextMenu(browser, desktopVite.url);
    await scenarioTrayOnlyMode(browser, desktopVite.url);
  } finally {
    const closers = [
      ['浏览器', () => browser?.close()],
      ['桌面 Vite', () => desktopVite?.server.close()],
      ['移动 Vite', () => mobileVite?.server.close()],
    ];
    for (const [label, close] of closers) {
      try {
        await close();
      } catch (err) {
        cleanupErrors.push(`${label}: ${err?.message ?? err}`);
      }
    }
  }
  if (cleanupErrors.length) throw new Error(`资源清理失败：${cleanupErrors.join('; ')}`);
  console.log(`\n冒烟全部通过（${results.length} 项）`);
}

main().catch((err) => {
  console.error(`\nFAIL  ${err?.stack ?? err}`);
  process.exit(1);
});
