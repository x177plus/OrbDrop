// 实况照片发送链路（前端）回归：
//   - P0-N01-A/B：四态内容探测（不看扩展名）、关闭实况时所有图片候选一律 live_prepare_static
//     （草稿缓存 live/still/unknown 均不信任）、not_image 按普通文件发送、prepare reject 拦截保草稿；
//   - P0-01：关闭实况 4MB / 9MB 准备成功/失败分流（≤8MB 图片消息、>8MB 文件推送，保留原名）；
//   - P1-09：群聊关闭实况且静态图 ≤8MB → 走 groupSendImage（不依赖设备表）；Live 文件推送缺成员 → 阻止并保留草稿；
//   - P1-08：输入区多张 Live 逐张独立单文件批次；Android 系统分享逐张独立批次且关闭实况不泄漏原文件；
//   - P2-07：纯 Live 回复保留引用（文件消息带 quote、推送邀请带 quote）；
//   - P1-N03-A/B：草稿提交分离（提交即移出、只合并失败项、不按文本/路径去重）与会话切换代际防护；
//   - P1-N05：扩展 XMP Live 预览通道可用、开启原文件发送、关闭 prepare reject 拦截；
//   - P1-11：forgetImage 作废在途请求且不作废后续新请求。
// 跑法：node scripts/test-live-send.mjs（npm test 自动发现）。
import { createServer } from 'vite';

const callbacks = new Map();
let nextCallbackId = 1;
let snapshotRev = 1;
let groups = [];
const defaultPrepare = async (path) => {
  if (path.includes('unknown')) throw '无法确认是否为静态图片（parse_failed）';
  if (path.includes('extxmp')) throw '源主图带扩展 XMP，无法安全提取静态主图';
  if (path.includes('notimage') || path.endsWith('.pdf') || path.endsWith('.docx')) {
    throw '不是图片文件，不能作为图片发送';
  }
  const staged = path.includes('live')
    ? path.replace('live', 'static')
    : path.includes('still')
      ? path.replace('still', 'prepared-still')
      : `C:/tmp/staged-${path.split(/[\\/]/).pop() || 'image'}`;
  const size = path.includes('9') ? 9 * 1024 * 1024 : 4 * 1024 * 1024;
  return { path: staged, size, sourceLive: path.includes('live') };
};
let prepareImpl = async (path) => defaultPrepare(path);
const defaultProbe = (paths) =>
  paths.map((p) => {
    if (p.includes('unknown')) return { state: 'unknown', reason: 'parse_failed' };
    if (p.includes('notimage') || p.endsWith('.pdf') || p.endsWith('.docx')) return { state: 'not_image' };
    if (p.includes('extxmp')) return { state: 'live', kind: 'motionV2' };
    if (p.includes('live')) return { state: 'live', kind: 'appendedMp4' };
    return { state: 'still' };
  });
let liveProbeImpl = async (paths) => defaultProbe(paths);
let materializeImpl = async () => null;
let pickFilesImpl = async () => [];
let rejectPushImpl = null;
const calls = [];
const failOnce = new Set();
let pushSeq = 0;
let pastedSeq = 0;
const createdObjectUrls = [];
const revokedObjectUrls = [];

const devicesData = [
  {
    id: 'peer-a',
    name: 'PC-A',
    ip: '127.0.0.1',
    port: 40000,
    online: true,
    paired: true,
    transport: 'orbdrop',
    connected: true,
    seen: true,
    relayVia: null,
  },
  {
    id: 'peer-b',
    name: 'PC-B',
    ip: '127.0.0.2',
    port: 40000,
    online: true,
    paired: true,
    transport: 'orbdrop',
    connected: true,
    seen: true,
    relayVia: null,
  },
];

const baseSnapshot = () => ({
  rev: snapshotRev,
  convos: [],
  batches: [],
  groups: JSON.parse(JSON.stringify(groups)),
  pendingGroups: [],
  unread: 0,
});

globalThis.window = globalThis;
globalThis.localStorage = { getItem: () => null, setItem: () => {} };
globalThis.URL.createObjectURL = () => {
  const url = `blob:mock-${createdObjectUrls.length + 1}`;
  createdObjectUrls.push(url);
  return url;
};
globalThis.URL.revokeObjectURL = (url) => {
  revokedObjectUrls.push(url);
};
globalThis.__TAURI_INTERNALS__ = {
  transformCallback(fn) {
    const id = nextCallbackId++;
    callbacks.set(id, fn);
    return id;
  },
  unregisterCallback(id) {
    callbacks.delete(id);
  },
  convertFileSrc: (p) => p,
  async invoke(cmd, args = {}) {
    calls.push({ cmd, args });
    if (failOnce.has(cmd)) {
      failOnce.delete(cmd);
      throw '发送失败';
    }
    if (cmd === 'push_paths' && rejectPushImpl?.(args)) throw '重试保护拒绝';
    switch (cmd) {
      case 'plugin:event|listen':
        return nextCallbackId++;
      case 'plugin:event|unlisten':
        return undefined;
      case 'chat_snapshot':
        return baseSnapshot();
      case 'chat_clear':
        snapshotRev += 1;
        return baseSnapshot();
      case 'list_devices':
        return devicesData;
      case 'list_device_remarks':
        return {};
      case 'list_blocked_devices':
        return [];
      case 'path_picks':
        return (args.paths ?? []).map((p) => ({
          path: p,
          name: p.split(/[\\/]/).pop() || p,
          size: 1024,
          isDir: false,
          live: undefined,
        }));
      case 'pick_files':
        return pickFilesImpl(args.kind);
      case 'save_pasted_image':
        pastedSeq += 1;
        return `C:/tmp/pasted-${pastedSeq}.png`;
      case 'resolve_image_uri':
        return { path: `C:/tmp/resolved-${++pastedSeq}.png`, size: 1024 };
      case 'read_image_data_url':
        return 'data:image/png;base64,OK';
      case 'image_thumb_data_url':
        return { url: 'data:image/jpeg;base64,THUMB', live: false };
      case 'live_probe':
        return liveProbeImpl(args.paths ?? []);
      case 'live_materialize_paired':
        return materializeImpl(args.path);
      case 'live_extract_static':
        throw 'live_extract_static 不应再被调用';
      case 'live_prepare_static':
        return prepareImpl(args.path);
      case 'live_still_data_url':
        return 'data:image/jpeg;base64,STILL';
      case 'live_video_data_url':
        return 'data:video/mp4;base64,VIDEO';
      case 'chat_send_image':
        snapshotRev += 1;
        return { id: `img-${snapshotRev}`, batchId: null, snapshot: baseSnapshot() };
      case 'group_send_image':
        snapshotRev += 1;
        return { id: `gimg-${snapshotRev}`, snapshot: baseSnapshot() };
      case 'group_send':
        snapshotRev += 1;
        return { id: `gtxt-${snapshotRev}`, snapshot: baseSnapshot() };
      case 'chat_send':
        snapshotRev += 1;
        return { id: `txt-${snapshotRev}`, batchId: null, snapshot: baseSnapshot() };
      case 'group_mark_read':
      case 'chat_mark_read':
        snapshotRev += 1;
        return baseSnapshot();
      case 'chat_files_set':
        return baseSnapshot();
      case 'push_paths': {
        pushSeq += 1;
        const targets = (args.peerIds ?? []).map((peerId, i) => ({
          peerId,
          target: peerId,
          inviteId: `inv-${pushSeq}-${i}`,
          transport: peerId.startsWith('ls-') ? 'localsend' : 'orbdrop',
          paired: true,
          state: 'invited',
          received: 0,
          error: null,
        }));
        return {
          batchId: `pb-${pushSeq}`,
          name: 'x',
          count: (args.paths ?? []).length,
          skipped: 0,
          live: args.live === true,
          done: 0,
          waiting: targets.length,
          failed: 0,
          received: 0,
          total: 1,
          sourcePaths: args.paths,
          sourceNames: args.names ?? undefined,
          groupId: args.groupId ?? undefined,
          quote: args.quote ?? undefined,
          targets,
        };
      }
      default:
        return null;
    }
  },
};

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
const sentCalls = () => calls.filter((c) => ['chat_send_image', 'group_send_image', 'push_paths'].includes(c.cmd));
const clearCalls = () => {
  calls.length = 0;
};
const seg = (path, name, size, liveState = 'live') => ({
  kind: 'image',
  path,
  url: '',
  name,
  size,
  live: liveState === 'live' ? true : undefined,
  liveState,
});
const pauseNextInvoke = (cmdToPause) => {
  const prev = globalThis.__TAURI_INTERNALS__.invoke;
  let release;
  const gate = new Promise((resolve) => {
    release = resolve;
  });
  let arrivedResolve;
  const arrived = new Promise((resolve) => {
    arrivedResolve = resolve;
  });
  let paused = false;
  globalThis.__TAURI_INTERNALS__.invoke = async (cmd, args = {}) => {
    if (cmd === cmdToPause && !paused) {
      paused = true;
      arrivedResolve();
      await gate;
    }
    return prev(cmd, args);
  };
  return {
    arrived,
    release: () => release(),
    restore: () => {
      globalThis.__TAURI_INTERNALS__.invoke = prev;
    },
  };
};
const hasCall = (cmd) => calls.some((c) => c.cmd === cmd);

/** 最小假 contenteditable/DOM：覆盖 serializeComposer/applyComposer/adoptDomImages/控制器回归。 */
function installFakeDom() {
  const prevDoc = globalThis.document;
  const prevSel = globalThis.getSelection;
  const prevNode = globalThis.Node;
  const makeText = (text) => ({ nodeType: 3, textContent: text, parentNode: null });
  const createEl = (tag) => {
    const node = {
      nodeType: 1,
      tagName: tag.toUpperCase(),
      className: '',
      src: '',
      alt: '',
      contentEditable: '',
      draggable: false,
      dataset: {},
      style: {},
      childNodes: [],
      parentNode: null,
      getAttribute(name) {
        if (name === 'src') return this.src || null;
        if (name === 'data-path') return this.dataset.path ?? null;
        return null;
      },
      setAttribute(name, val) {
        if (name === 'src') this.src = val;
      },
      appendChild(child) {
        this.childNodes.push(child);
        child.parentNode = this;
        return child;
      },
      querySelector(sel) {
        return this.querySelectorAll(sel)[0] ?? null;
      },
      querySelectorAll(sel) {
        const wantImg = sel === 'img' || sel === 'img:not([data-path])';
        const needNoPath = sel === 'img:not([data-path])';
        const out = [];
        const walk = (node) => {
          for (const c of node.childNodes ?? []) {
            if (c.nodeType !== 1) continue;
            if (wantImg && c.tagName === 'IMG' && (!needNoPath || !c.dataset.path)) out.push(c);
            walk(c);
          }
        };
        walk(this);
        return out;
      },
      focus() {
        fakeDocument.activeElement = this;
      },
      contains(other) {
        if (other === this) return true;
        return this.childNodes.some((c) => c === other || (typeof c.contains === 'function' && c.contains(other)));
      },
      replaceWith(next) {
        const p = this.parentNode;
        if (!p) return;
        const idx = p.childNodes.indexOf(this);
        if (idx < 0) return;
        p.childNodes[idx] = next;
        next.parentNode = p;
        this.parentNode = null;
      },
      remove() {
        const p = this.parentNode;
        if (!p) return;
        const idx = p.childNodes.indexOf(this);
        if (idx >= 0) p.childNodes.splice(idx, 1);
        this.parentNode = null;
      },
      closest(sel) {
        let cur = this;
        const want = sel.startsWith('.') ? sel.slice(1) : '';
        while (cur) {
          if (want && String(cur.className ?? '').split(/\s+/).includes(want)) return cur;
          cur = cur.parentNode;
        }
        return null;
      },
    };
    if (tag.toLowerCase() === 'div') {
      Object.defineProperty(node, 'textContent', {
        get() {
          return this.childNodes
            .map((c) =>
              c.nodeType === 3
                ? c.textContent
                : c.tagName === 'IMG' || (c.tagName === 'SPAN' && c.dataset?.cxChip === '1')
                  ? ''
                  : (c.textContent ?? ''),
            )
            .join('');
        },
        set(value) {
          for (const c of this.childNodes) c.parentNode = null;
          this.childNodes = value === '' ? [] : [makeText(value)];
          if (this.childNodes[0]) this.childNodes[0].parentNode = this;
        },
      });
    }
    return node;
  };
  const fakeDocument = {
    activeElement: null,
    createElement(tag) {
      return createEl(tag);
    },
    createTextNode(text) {
      return makeText(text);
    },
    createRange() {
      return {
        startContainer: null,
        startOffset: 0,
        endContainer: null,
        endOffset: 0,
        collapsed: true,
        selectNodeContents(node) {
          this.startContainer = node;
          this.startOffset = 0;
          this.endContainer = node;
          this.endOffset = (node.childNodes ?? []).length;
          this.collapsed = this.endOffset === 0;
        },
        setStart(node, offset) {
          this.startContainer = node;
          this.startOffset = offset;
          if (!this.endContainer) {
            this.endContainer = node;
            this.endOffset = offset;
          }
          this.collapsed =
            this.startContainer === this.endContainer && this.startOffset === this.endOffset;
        },
        setStartAfter(node) {
          const p = node.parentNode;
          if (!p) return;
          const idx = p.childNodes.indexOf(node);
          this.startContainer = p;
          this.startOffset = idx + 1;
          this.endContainer = p;
          this.endOffset = this.startOffset;
          this.collapsed = true;
        },
        collapse(toStart) {
          if (toStart) {
            this.endContainer = this.startContainer;
            this.endOffset = this.startOffset;
          } else {
            this.startContainer = this.endContainer;
            this.startOffset = this.endOffset;
          }
          this.collapsed = true;
        },
        deleteContents() {},
        insertNode() {},
        cloneRange() {
          return this;
        },
      };
    },
  };
  const selection = {
    rangeCount: 0,
    removeAllRanges() {},
    addRange() {},
    getRangeAt() {
      return fakeDocument.createRange();
    },
  };
  globalThis.document = fakeDocument;
  globalThis.getSelection = () => selection;
  globalThis.Node = { TEXT_NODE: 3, ELEMENT_NODE: 1 };
  return {
    contentEl() {
      return createEl('div');
    },
    text(value) {
      return makeText(value);
    },
    img(src) {
      const node = fakeDocument.createElement('img');
      node.src = src;
      return node;
    },
    uninstall() {
      if (prevDoc === undefined) delete globalThis.document;
      else globalThis.document = prevDoc;
      if (prevSel === undefined) delete globalThis.getSelection;
      else globalThis.getSelection = prevSel;
      if (prevNode === undefined) delete globalThis.Node;
      else globalThis.Node = prevNode;
    },
  };
}

try {
  const i18n = await server.ssrLoadModule('/src/lib/i18n.svelte.ts');
  i18n.setLanguagePreference('zh-CN');
  const api = await server.ssrLoadModule('/src/lib/api.ts');
  const devices = await server.ssrLoadModule('/src/lib/stores/devices.svelte.ts');
  const chat = await server.ssrLoadModule('/src/lib/stores/chat.svelte.ts');
  const images = await server.ssrLoadModule('/src/lib/images.ts');
  const mobile = await server.ssrLoadModule('/src/mobile/store.svelte.ts');
  const composerMod = await server.ssrLoadModule('/src/lib/composer.ts');
  const composerDraftMod = await server.ssrLoadModule('/src/lib/composerDraft.ts');
  const liveSendMod = await server.ssrLoadModule('/src/lib/liveSend.ts');
  const fileSendMod = await server.ssrLoadModule('/src/lib/fileSend.ts');
  const batchRetryMod = await server.ssrLoadModule('/src/lib/batchRetry.ts');
  await new Promise((r) => setTimeout(r, 30));
  await devices.loadDevices();
  await chat.refresh();

  const KEY = 'dev:peer-a';

  // ── P0-01：关闭实况 + 准备失败（4MB 与 9MB 同批）→ 两个发送 API 都未调用，草稿保留 ──
  chat.setLiveSendEnabled(false);
  prepareImpl = async () => {
    throw '不是可识别的实况照片';
  };
  chat.setDraftSegs(KEY, [seg('C:/tmp/live4.jpg', 'live4.jpg', 4 * 1024 * 1024), seg('C:/tmp/live9.jpg', 'live9.jpg', 9 * 1024 * 1024)]);
  clearCalls();
  let res = await chat.sendComposer(KEY);
  check('P0-01 准备失败不发图片消息', !hasCall('chat_send_image'), JSON.stringify(calls));
  check('P0-01 准备失败不发文件推送', !hasCall('push_paths'), JSON.stringify(calls));
  check('P0-01 准备失败计数为 2', res?.failed === 2 && res?.images === 0 && res?.files === 0, JSON.stringify(res));
  check('P0-01 准备失败给出明确错误', !!res?.error && res.error.includes('无法安全转为静态图'), res?.error ?? '');
  check('P0-01 不再调用 live_extract_static', !hasCall('live_extract_static'), JSON.stringify(calls));
  const kept = chat.draftSegsOf(KEY);
  check('P0-01 失败分段全部保留在草稿', kept.length === 2 && kept[0].path === 'C:/tmp/live4.jpg' && kept[1].path === 'C:/tmp/live9.jpg', JSON.stringify(kept));

  // prepare 返回原路径 / 空路径也绝不发送。
  prepareImpl = async (path) => ({ path, size: 4 * 1024 * 1024, sourceLive: true });
  chat.setDraftSegs(KEY, [seg('C:/tmp/live4.jpg', 'live4.jpg', 4 * 1024 * 1024)]);
  clearCalls();
  res = await chat.sendComposer(KEY);
  check('P0-01 prepare 回传原路径不发送', sentCalls().length === 0 && res?.failed === 1, JSON.stringify(calls));
  check('P0-01 prepare 回传原路径保留草稿', chat.draftSegsOf(KEY).length === 1);
  prepareImpl = async () => ({ path: '', size: 4 * 1024 * 1024, sourceLive: false });
  clearCalls();
  res = await chat.sendComposer(KEY);
  check('P0-01 prepare 空路径不发送', sentCalls().length === 0 && res?.failed === 1, JSON.stringify(calls));

  // 准备成功：4MB 走图片消息、9MB 走文件推送（live=false + 覆盖名）。
  prepareImpl = async (path) => ({
    path: path.replace('live', 'static'),
    size: path.includes('9') ? 9 * 1024 * 1024 : 4 * 1024 * 1024,
    sourceLive: true,
  });
  chat.setDraftSegs(KEY, [seg('C:/tmp/live4.jpg', 'live4.jpg', 4 * 1024 * 1024)]);
  clearCalls();
  res = await chat.sendComposer(KEY);
  const imgCall = calls.find((c) => c.cmd === 'chat_send_image');
  check(
    'P0-01 4MB 静态图走图片消息（新静态路径）',
    imgCall?.args.path === 'C:/tmp/static4.jpg' && imgCall?.args.name === 'live4.jpg' && res?.images === 1,
    JSON.stringify(calls),
  );
  chat.setDraftSegs(KEY, [seg('C:/tmp/live9.jpg', 'live9.jpg', 9 * 1024 * 1024)]);
  clearCalls();
  res = await chat.sendComposer(KEY);
  const pushCall = calls.find((c) => c.cmd === 'push_paths');
  check(
    'P0-01 9MB 静态图走文件推送（live=false、保留原名）',
    pushCall?.args.paths?.[0] === 'C:/tmp/static9.jpg' &&
      pushCall?.args.live === false &&
      pushCall?.args.names?.[0] === 'live9.jpg' &&
      res?.files === 1,
    JSON.stringify(calls),
  );

  // 发送前捕获开关：准备 await 期间关闭/开启都不会改变本批策略（这里从关变开，仍按静态发）。
  chat.setLiveSendEnabled(false);
  let toggleOnExtract = true;
  prepareImpl = async (path) => {
    if (toggleOnExtract) {
      toggleOnExtract = false;
      chat.setLiveSendEnabled(true);
    }
    return { path: path.replace('live', 'static'), size: 4 * 1024 * 1024, sourceLive: true };
  };
  chat.setDraftSegs(KEY, [seg('C:/tmp/live4.jpg', 'live4.jpg', 4 * 1024 * 1024)]);
  clearCalls();
  res = await chat.sendComposer(KEY);
  check(
    'P0-01 同批按发送开始时的开关执行',
    !hasCall('push_paths') && hasCall('chat_send_image') && res?.images === 1,
    JSON.stringify(calls),
  );

  // ── P1-08：输入区多张 Live（开启实况）逐张独立单文件批次 ──
  chat.setLiveSendEnabled(true);
  chat.setDraftSegs(KEY, [seg('C:/tmp/live1.jpg', 'live1.jpg', 1024), seg('C:/tmp/live2.jpg', 'live2.jpg', 1024)]);
  clearCalls();
  res = await chat.sendComposer(KEY);
  const livePushes = calls.filter((c) => c.cmd === 'push_paths');
  check(
    'P1-08 多张 Live 各走独立单文件批次',
    livePushes.length === 2 &&
      livePushes.every((c) => c.args.paths.length === 1 && c.args.live === true) &&
      res?.files === 2,
    JSON.stringify(livePushes),
  );

  // ── P1-1：vivo 配对合成路径带 `-live-<hash>`，输入框以 Live 发送时对端落盘名用气泡显示名 ──
  chat.setDraftSegs(KEY, [
    seg('C:/tmp/paste/IMG_20261231_145412-live-abc123.jpg', 'IMG_20261231_145412.jpg', 2048),
  ]);
  clearCalls();
  res = await chat.sendComposer(KEY);
  const pairedSendPush = calls.find((c) => c.cmd === 'push_paths');
  check(
    'P1-1 vivo 配对 Live 发送：push_paths 覆盖名与气泡显示名一致（不带合成哈希）',
    pairedSendPush?.args.paths?.[0] === 'C:/tmp/paste/IMG_20261231_145412-live-abc123.jpg' &&
      pairedSendPush?.args.live === true &&
      pairedSendPush?.args.names?.[0] === 'IMG_20261231_145412.jpg' &&
      res?.files === 1,
    JSON.stringify({ pairedSendPush, res }),
  );

  // ── P2-07：纯 Live 回复保留引用（推送带 quote + 文件气泡带 quote + 引用草稿清掉） ──
  chat.setQuoteDraft(KEY, { id: 'm0', text: '原话', fromMe: false, fromName: 'PC-A' });
  chat.setDraftSegs(KEY, [seg('C:/tmp/live3.jpg', 'live3.jpg', 1024)]);
  clearCalls();
  res = await chat.sendComposer(KEY);
  const qCall = calls.find((c) => c.cmd === 'push_paths');
  const fileItem = chat.itemsOf(KEY).find((i) => i.kind === 'file' && i.name === 'live3.jpg');
  check(
    'P2-07 纯 Live 回复引用进入推送与文件消息',
    qCall?.args.quote?.id === 'm0' &&
      fileItem?.quote?.id === 'm0' &&
      chat.quoteDraftOf(KEY) === null &&
      res?.files === 1,
    JSON.stringify({ qCall, fileItem, draft: chat.quoteDraftOf(KEY) }),
  );

  // ── P1-09：群聊设备检查 ──
  groups = [
    {
      id: 'g-miss',
      name: '',
      rev: 1,
      createdBy: 'peer-a',
      members: [{ id: 'peer-a', name: 'PC-A' }, { id: 'ghost', name: '缺席成员' }],
      declined: [],
      messages: [],
      readPos: null,
      unread: 0,
      missing: 0,
    },
    {
      id: 'g-ok',
      name: '',
      rev: 1,
      createdBy: 'peer-a',
      members: [{ id: 'peer-a', name: 'PC-A' }],
      declined: [],
      messages: [],
      readPos: null,
      unread: 0,
      missing: 0,
    },
  ];
  snapshotRev += 1;
  await chat.refresh();

  // 关闭实况 + 静态图 ≤8MB：群聊走 groupSendImage，不依赖设备表（ghost 不在设备表）。
  chat.setLiveSendEnabled(false);
  prepareImpl = async (path) => ({ path: path.replace('live', 'static'), size: 4 * 1024 * 1024, sourceLive: true });
  chat.setDraftSegs('grp:g-miss', [seg('C:/tmp/live4.jpg', 'live4.jpg', 4 * 1024 * 1024)]);
  clearCalls();
  res = await chat.sendComposer('grp:g-miss');
  check(
    'P1-09 群聊关闭实况 ≤8MB 走 groupSendImage（不依赖设备表）',
    hasCall('group_send_image') && !hasCall('push_paths') && res?.images === 1,
    JSON.stringify(calls),
  );

  // 开启实况推 Live 文件：群名册有、设备表缺成员 → 明确阻止并保留草稿。
  chat.setLiveSendEnabled(true);
  chat.setDraftSegs('grp:g-miss', [seg('C:/tmp/live1.jpg', 'live1.jpg', 1024)]);
  clearCalls();
  res = await chat.sendComposer('grp:g-miss');
  check(
    'P1-09 群聊 Live 缺成员阻止发送并说明',
    !hasCall('push_paths') && res?.failed === 1 && (res?.error ?? '').includes('缺席成员'),
    JSON.stringify(res),
  );
  check('P1-09 缺成员失败后草稿保留', chat.draftSegsOf('grp:g-miss').length === 1);

  // 群聊 Live 推送成功时 groupId 随 push_paths 下发，发送侧文件消息归入该群。
  chat.setDraftSegs('grp:g-ok', [seg('C:/tmp/live1.jpg', 'live1.jpg', 1024)]);
  clearCalls();
  res = await chat.sendComposer('grp:g-ok');
  const gPush = calls.find((c) => c.cmd === 'push_paths');
  const gFile = chat.itemsOf('grp:g-ok').find((i) => i.kind === 'file' && i.name === 'live1.jpg');
  check(
    'P1-09 群聊 Live 推送带 groupId 并记入群记录',
    gPush?.args.groupId === 'g-ok' && gPush?.args.live === true && gFile?.groupId === 'g-ok' && res?.files === 1,
    JSON.stringify({ gPush, gFile }),
  );

  // ── P1-08 / P0-01：Android 系统分享 ──
  liveProbeImpl = async (paths) => defaultProbe(paths);
  chat.setLiveSendEnabled(true);
  clearCalls();
  const sharedLive = [
    { path: 'C:/tmp/live-a.jpg', name: 'live-a.jpg', size: 1024, mime: 'image/jpeg', isDir: false, skipped: 0 },
    { path: 'C:/tmp/live-b.jpg', name: 'live-b.jpg', size: 1024, mime: 'image/jpeg', isDir: false, skipped: 0 },
  ];
  let sharedRes = await mobile.sendSharedToDevice('peer-a', sharedLive);
  const sharedPushes = calls.filter((c) => c.cmd === 'push_paths');
  check(
    'P1-08 系统分享多张 Live 各走独立单文件批次',
    sharedPushes.length === 2 &&
      sharedPushes.every((c) => c.args.paths.length === 1 && c.args.live === true) &&
      sharedRes.files === 2 &&
      sharedRes.failed === 0,
    JSON.stringify({ sharedPushes, sharedRes }),
  );
  chat.setLiveSendEnabled(false);
  prepareImpl = async () => {
    throw '提取失败';
  };
  clearCalls();
  sharedRes = await mobile.sendSharedToDevice('peer-a', sharedLive);
  check(
    'P0-01 系统分享关闭实况准备失败不发送原文件',
    !hasCall('push_paths') && !hasCall('chat_send_image') && sharedRes.failed === 2 && sharedRes.files === 0 && sharedRes.images === 0,
    JSON.stringify({ calls, sharedRes }),
  );
  check('P0-01 系统分享准备失败有明确错误', !!sharedRes.error && sharedRes.error.includes('无法安全转为静态图'), sharedRes.error ?? '');

  // ── P0-N01：live_probe 四态契约（reject / 短数组 / 缺项 / 非法 → unknown；not_image 保留） ──
  liveProbeImpl = async () => {
    throw 'probe ipc failed';
  };
  let probes = await api.liveProbe(['C:/tmp/a.jpg', 'C:/tmp/b.jpg']);
  check(
    'P0-N01 探测整体 reject 全部按 unknown',
    probes.length === 2 && probes.every((p) => p.state === 'unknown'),
    JSON.stringify(probes),
  );
  liveProbeImpl = async () => [{ state: 'live', kind: 'appendedMp4' }];
  probes = await api.liveProbe(['C:/tmp/a.jpg', 'C:/tmp/b.jpg', 'C:/tmp/c.jpg']);
  check(
    'P0-N01 探测返回短数组缺项按 unknown',
    probes.length === 3 &&
      probes[0].state === 'live' &&
      probes[0].kind === 'appendedMp4' &&
      probes[1].state === 'unknown' &&
      probes[2].state === 'unknown',
    JSON.stringify(probes),
  );
  liveProbeImpl = async () => [{ state: 'live', kind: 'weird' }, { state: 'still' }, null, { state: 'unknown' }];
  probes = await api.liveProbe(['a', 'b', 'c', 'd']);
  check(
    'P0-N01 非法 state/kind 或缺项按 unknown',
    probes[0].state === 'unknown' &&
      probes[1].state === 'still' &&
      probes[2].state === 'unknown' &&
      probes[3].state === 'unknown',
    JSON.stringify(probes),
  );
  liveProbeImpl = async () => [
    { state: 'not_image' },
    { state: 'live', kind: 'motionV1' },
    { state: 'live', kind: 'mpf' },
    { state: 'live', kind: 'motionV2' },
  ];
  probes = await api.liveProbe(['a', 'b', 'c', 'd']);
  check(
    'P0-N01-A 四态探测保留 not_image 与合法 live kind',
    probes[0].state === 'not_image' &&
      probes[1].state === 'live' &&
      probes[1].kind === 'motionV1' &&
      probes[2].state === 'live' &&
      probes[2].kind === 'mpf' &&
      probes[3].state === 'live' &&
      probes[3].kind === 'motionV2',
    JSON.stringify(probes),
  );
  liveProbeImpl = async (paths) => defaultProbe(paths);

  // ── P0-N01：关闭实况 + unknown（4MB / 9MB）不调用任何发送接口，草稿保留 ──
  chat.setLiveSendEnabled(false);
  prepareImpl = async (path) => defaultPrepare(path);
  chat.setDraftSegs(KEY, [
    seg('C:/tmp/unknown4.jpg', 'unknown4.jpg', 4 * 1024 * 1024, 'unknown'),
    seg('C:/tmp/unknown9.jpg', 'unknown9.jpg', 9 * 1024 * 1024, 'unknown'),
  ]);
  clearCalls();
  res = await chat.sendComposer(KEY);
  check('P0-N01 关闭实况 unknown 4MB/9MB 不调用任何发送接口', sentCalls().length === 0, JSON.stringify(calls));
  check(
    'P0-N01 unknown 拦截计数与明确错误',
    res?.failed === 2 && res?.images === 0 && res?.files === 0 && (res?.error ?? '').includes('无法确认'),
    JSON.stringify(res),
  );
  const unknownKept = chat.draftSegsOf(KEY);
  check(
    'P0-N01 unknown 全部保留在草稿可重试',
    unknownKept.length === 2 && unknownKept.every((s) => s.kind === 'image' && s.liveState === 'unknown'),
    JSON.stringify(unknownKept),
  );
  chat.setDraftSegs('grp:g-ok', [seg('C:/tmp/unknown4.jpg', 'unknown4.jpg', 4 * 1024 * 1024, 'unknown')]);
  clearCalls();
  res = await chat.sendComposer('grp:g-ok');
  check(
    'P0-N01 群聊关闭实况 unknown 不调用 group_send_image/push_paths',
    !hasCall('group_send_image') && !hasCall('push_paths') && res?.failed === 1,
    JSON.stringify({ calls, res }),
  );
  check('P0-N01 群聊 unknown 保留草稿', chat.draftSegsOf('grp:g-ok').length === 1);
  chat.setDraftSegs('grp:g-ok', []);

  // ── P0-N01：混合选择（live / unknown / still）关闭/开启实况各自处理正确 ──
  chat.setLiveSendEnabled(false);
  prepareImpl = async (path) => defaultPrepare(path);
  chat.setDraftSegs(KEY, [
    seg('C:/tmp/live-mix.jpg', 'live-mix.jpg', 4 * 1024 * 1024, 'live'),
    seg('C:/tmp/unknown-mix.jpg', 'unknown-mix.jpg', 4 * 1024 * 1024, 'unknown'),
    seg('C:/tmp/still-mix.jpg', 'still-mix.jpg', 4 * 1024 * 1024, 'still'),
  ]);
  clearCalls();
  res = await chat.sendComposer(KEY);
  const mixImages = calls.filter((c) => c.cmd === 'chat_send_image');
  check(
    'P0-N01 混合选择关闭实况：live/still 均经 prepare、unknown 拦截',
    mixImages.length === 2 &&
      mixImages.some((c) => c.args.path === 'C:/tmp/static-mix.jpg' && c.args.name === 'live-mix.jpg') &&
      mixImages.some((c) => c.args.path === 'C:/tmp/prepared-still-mix.jpg' && c.args.name === 'still-mix.jpg') &&
      !mixImages.some((c) => String(c.args.path).includes('unknown') || c.args.path === 'C:/tmp/live-mix.jpg' || c.args.path === 'C:/tmp/still-mix.jpg') &&
      calls.filter((c) => c.cmd === 'live_prepare_static').length === 3 &&
      !hasCall('push_paths') &&
      res?.images === 2 &&
      res?.failed === 1,
    JSON.stringify({ calls, res }),
  );
  const mixKept = chat.draftSegsOf(KEY);
  check(
    'P0-N01 混合选择 unknown 留在草稿',
    mixKept.length === 1 && mixKept[0].kind === 'image' && mixKept[0].path === 'C:/tmp/unknown-mix.jpg',
    JSON.stringify(mixKept),
  );
  chat.setLiveSendEnabled(true);
  chat.setDraftSegs(KEY, [
    seg('C:/tmp/live-mix.jpg', 'live-mix.jpg', 4 * 1024 * 1024, 'live'),
    seg('C:/tmp/unknown-mix.jpg', 'unknown-mix.jpg', 4 * 1024 * 1024, 'unknown'),
    seg('C:/tmp/still-mix.jpg', 'still-mix.jpg', 4 * 1024 * 1024, 'still'),
  ]);
  clearCalls();
  res = await chat.sendComposer(KEY);
  const mixPush = calls.find((c) => c.cmd === 'push_paths');
  const mixImgsOn = calls.filter((c) => c.cmd === 'chat_send_image');
  check(
    'P0-N01 混合选择开启实况：live 原文件 live=true、unknown/still 走普通图片',
    mixPush?.args.paths?.[0] === 'C:/tmp/live-mix.jpg' &&
      mixPush?.args.live === true &&
      mixImgsOn.length === 2 &&
      mixImgsOn.some((c) => c.args.path === 'C:/tmp/unknown-mix.jpg') &&
      mixImgsOn.some((c) => c.args.path === 'C:/tmp/still-mix.jpg') &&
      res?.files === 1 &&
      res?.images === 2 &&
      res?.failed === 0,
    JSON.stringify({ calls, res }),
  );
  chat.setDraftSegs(KEY, [seg('C:/tmp/unknown-big.jpg', 'unknown-big.jpg', 9 * 1024 * 1024, 'unknown')]);
  clearCalls();
  res = await chat.sendComposer(KEY);
  const bigPush = calls.find((c) => c.cmd === 'push_paths');
  check(
    'P0-N01 开启实况 unknown >8MB 走文件推送 live=false',
    bigPush?.args.paths?.[0] === 'C:/tmp/unknown-big.jpg' &&
      bigPush?.args.live === false &&
      bigPush?.args.names?.[0] === 'unknown-big.jpg' &&
      !hasCall('chat_send_image') &&
      res?.files === 1,
    JSON.stringify(calls),
  );

  // ── P0-N01：同批两张 Live，第一张准备期间切换开关，第二张仍按捕获策略 ──
  chat.setLiveSendEnabled(false);
  let prepareCount = 0;
  prepareImpl = async (path) => {
    prepareCount += 1;
    if (prepareCount === 1) chat.setLiveSendEnabled(true);
    return { path: path.replace('live', 'static'), size: 4 * 1024 * 1024, sourceLive: true };
  };
  chat.setDraftSegs(KEY, [
    seg('C:/tmp/live-t1.jpg', 'live-t1.jpg', 4 * 1024 * 1024, 'live'),
    seg('C:/tmp/live-t2.jpg', 'live-t2.jpg', 4 * 1024 * 1024, 'live'),
  ]);
  clearCalls();
  res = await chat.sendComposer(KEY);
  const toggleImgs = calls.filter((c) => c.cmd === 'chat_send_image');
  check(
    'P0-N01 同批两张 Live 中途切换开关仍按捕获策略准备静态',
    prepareCount === 2 &&
      toggleImgs.length === 2 &&
      toggleImgs.every((c) => String(c.args.path).includes('static')) &&
      !calls.some((c) => c.cmd === 'push_paths' && c.args.live === true) &&
      res?.images === 2,
    JSON.stringify({ prepareCount, calls, res }),
  );

  // ── P0-N01：Android 系统分享 —— 探测抛错 / 短数组缺项 / 开启实况 unknown ──
  liveProbeImpl = async () => {
    throw 'probe failed';
  };
  chat.setLiveSendEnabled(false);
  prepareImpl = async (path) => defaultPrepare(path);
  clearCalls();
  sharedRes = await mobile.sendSharedToDevice('peer-a', sharedLive);
  check(
    'P0-N01 系统分享探测抛错关闭实况不发送并拦截',
    sentCalls().length === 0 && sharedRes.failed === 2 && sharedRes.images === 0 && sharedRes.files === 0,
    JSON.stringify({ calls, sharedRes }),
  );
  check('P0-N01 系统分享探测抛错提示无法确认', (sharedRes.error ?? '').includes('无法确认'), sharedRes.error ?? '');
  liveProbeImpl = async () => [{ state: 'still' }];
  const sharedMixed = [
    { path: 'C:/tmp/still-share.jpg', name: 'still-share.jpg', size: 4 * 1024 * 1024, mime: 'image/jpeg', isDir: false, skipped: 0 },
    { path: 'C:/tmp/missing-share.jpg', name: 'missing-share.jpg', size: 4 * 1024 * 1024, mime: 'image/jpeg', isDir: false, skipped: 0 },
  ];
  clearCalls();
  sharedRes = await mobile.sendSharedToDevice('peer-a', sharedMixed);
  const shareImgs = calls.filter((c) => c.cmd === 'chat_send_image');
  check(
    'P0-N01 系统分享探测短数组缺项按 unknown 拦截，still 经 prepare 发送暂存路径',
    shareImgs.length === 1 &&
      shareImgs[0].args.path === 'C:/tmp/prepared-still-share.jpg' &&
      shareImgs[0].args.name === 'still-share.jpg' &&
      !hasCall('push_paths') &&
      hasCall('live_prepare_static') &&
      sharedRes.images === 1 &&
      sharedRes.failed === 1 &&
      (sharedRes.error ?? '').includes('无法确认'),
    JSON.stringify({ calls, sharedRes }),
  );
  liveProbeImpl = async () => {
    throw 'probe failed';
  };
  chat.setLiveSendEnabled(true);
  clearCalls();
  const sharedUnknown = [
    { path: 'C:/tmp/unk-share.jpg', name: 'unk-share.jpg', size: 1024, mime: 'image/jpeg', isDir: false, skipped: 0 },
  ];
  sharedRes = await mobile.sendSharedToDevice('peer-a', sharedUnknown);
  const unkImg = calls.find((c) => c.cmd === 'chat_send_image');
  check(
    'P0-N01 系统分享开启实况 unknown 按普通图片 live=false 发送',
    unkImg?.args.path === 'C:/tmp/unk-share.jpg' &&
      !hasCall('push_paths') &&
      !hasCall('live_prepare_static') &&
      sharedRes.images === 1 &&
      sharedRes.failed === 0,
    JSON.stringify({ calls, sharedRes }),
  );
  liveProbeImpl = async (paths) => defaultProbe(paths);

  // ── P1-N02：群文件混入单聊 / 清空单聊删群文件 ──
  groups = [
    ...groups,
    {
      id: 'g-iso',
      name: '',
      rev: 1,
      createdBy: 'peer-a',
      members: [
        { id: 'peer-a', name: 'PC-A' },
        { id: 'peer-b', name: 'PC-B' },
      ],
      declined: [],
      messages: [],
      readPos: null,
      unread: 0,
      missing: 0,
    },
  ];
  snapshotRev += 1;
  await chat.refresh();
  const inviteBase = { sender: { id: 'peer-b', name: 'PC-B' }, size: 1024, isDir: false, count: 1, upload: false, auto: false, live: false, quote: null };
  chat.noteInboundInvite({ ...inviteBase, inviteId: 'inv-iso-direct', name: 'direct-iso.jpg', groupId: '', at: 1000 });
  chat.noteInboundInvite({ ...inviteBase, inviteId: 'inv-iso-group', name: 'group-iso.jpg', groupId: 'g-iso', at: 2000 });
  const directItems = chat.itemsOf('dev:peer-b');
  check(
    'P1-N02 单聊时间线不显示群文件',
    directItems.some((i) => i.kind === 'file' && i.name === 'direct-iso.jpg') &&
      !directItems.some((i) => i.kind === 'file' && i.name === 'group-iso.jpg'),
    JSON.stringify(directItems),
  );
  const groupItems = chat.itemsOf('grp:g-iso');
  check(
    'P1-N02 群聊仍显示群文件',
    groupItems.some((i) => i.kind === 'file' && i.name === 'group-iso.jpg'),
    JSON.stringify(groupItems),
  );
  const directSearchItems = chat.searchConvoOf('dev:peer-b')?.items() ?? [];
  check(
    'P1-N02 单聊搜索不包含群文件',
    directSearchItems.some((i) => i.kind === 'file' && i.name === 'direct-iso.jpg') &&
      !directSearchItems.some((i) => i.kind === 'file' && i.name === 'group-iso.jpg'),
    JSON.stringify(directSearchItems),
  );
  const rowB = chat.convoRows().find((r) => r.key === 'dev:peer-b');
  check(
    'P1-N02 单聊最近消息摘要不取群文件',
    !!rowB && rowB.sub.includes('direct-iso.jpg') && !rowB.sub.includes('group-iso.jpg'),
    JSON.stringify(rowB),
  );
  clearCalls();
  await chat.clearPeer('peer-b');
  const afterDirect = chat.itemsOf('dev:peer-b');
  const afterGroup = chat.itemsOf('grp:g-iso');
  check(
    'P1-N02 清空单聊：单聊清掉、群文件仍在群记录',
    afterDirect.length === 0 && afterGroup.some((i) => i.kind === 'file' && i.name === 'group-iso.jpg'),
    JSON.stringify({ afterDirect, afterGroup }),
  );
  const persistCalls = calls.filter((c) => c.cmd === 'chat_files_set' && c.args.peerId === 'peer-b');
  const persisted = persistCalls[persistCalls.length - 1]?.args.files ?? [];
  check(
    'P1-N02 清空单聊持久化保留群文件且不含单聊文件',
    persisted.some((f) => f.name === 'group-iso.jpg' && f.groupId === 'g-iso') &&
      !persisted.some((f) => f.name === 'direct-iso.jpg'),
    JSON.stringify(persistCalls),
  );
  const searchAfter = chat.searchConvos();
  const grpSrc = searchAfter.find((s) => s.thread.key === 'grp:g-iso');
  const devSrc = searchAfter.find((s) => s.thread.key === 'dev:peer-b');
  check(
    'P1-N02 清空单聊后全局搜索群文件只在群记录',
    !!grpSrc &&
      grpSrc.items().some((i) => i.kind === 'file' && i.name === 'group-iso.jpg') &&
      (!devSrc || devSrc.items().every((i) => i.kind !== 'file' || i.name !== 'group-iso.jpg')),
    JSON.stringify(searchAfter.map((s) => s.thread.key)),
  );

  // ── P1-N03：草稿并发合并与快速双触发防重入 ──
  chat.setLiveSendEnabled(true);
  chat.setDraftSegs(KEY, [
    seg('C:/tmp/live-c1.jpg', 'live-c1.jpg', 1024),
    seg('C:/tmp/live-c2.jpg', 'live-c2.jpg', 1024),
  ]);
  clearCalls();
  let gate = pauseNextInvoke('push_paths');
  let sendPromise = chat.sendComposer(KEY);
  await gate.arrived;
  chat.setDraftSegs(KEY, [...chat.draftSegsOf(KEY), { kind: 'text', text: '期间输入文字' }]);
  gate.release();
  res = await sendPromise;
  gate.restore();
  const afterConcurrentOk = chat.draftSegsOf(KEY);
  check(
    'P1-N03 两张 Live 成功且期间输入文字保留',
    res?.failed === 0 &&
      res?.files === 2 &&
      afterConcurrentOk.length === 1 &&
      afterConcurrentOk[0].kind === 'text' &&
      afterConcurrentOk[0].text === '期间输入文字',
    JSON.stringify({ res, afterConcurrentOk }),
  );
  chat.setLiveSendEnabled(false);
  prepareImpl = async (path) => {
    if (path.includes('fail')) throw 'prepare failed';
    return { path: path.replace('live', 'static'), size: 4 * 1024 * 1024, sourceLive: true };
  };
  chat.setDraftSegs(KEY, [
    seg('C:/tmp/live-ok.jpg', 'live-ok.jpg', 4 * 1024 * 1024),
    seg('C:/tmp/live-fail.jpg', 'live-fail.jpg', 4 * 1024 * 1024),
  ]);
  clearCalls();
  gate = pauseNextInvoke('chat_send_image');
  sendPromise = chat.sendComposer(KEY);
  await gate.arrived;
  chat.setDraftSegs(KEY, [...chat.draftSegsOf(KEY), { kind: 'text', text: '期间新文字' }]);
  gate.release();
  res = await sendPromise;
  gate.restore();
  const afterPartial = chat.draftSegsOf(KEY);
  check(
    'P1-N03 一张成功一张失败且期间输入文字：失败图与新文字都在',
    res?.images === 1 &&
      res?.failed === 1 &&
      afterPartial.some((s) => s.kind === 'image' && s.path === 'C:/tmp/live-fail.jpg') &&
      afterPartial.some((s) => s.kind === 'text' && s.text === '期间新文字') &&
      !afterPartial.some((s) => s.kind === 'image' && s.path === 'C:/tmp/live-ok.jpg'),
    JSON.stringify({ res, afterPartial }),
  );
  chat.setLiveSendEnabled(true);
  chat.setQuoteDraft(KEY, { id: 'm-old', text: '旧引用', fromMe: false, fromName: 'PC-A' });
  chat.setDraftSegs(KEY, [seg('C:/tmp/live-q.jpg', 'live-q.jpg', 1024)]);
  clearCalls();
  gate = pauseNextInvoke('push_paths');
  sendPromise = chat.sendComposer(KEY);
  await gate.arrived;
  chat.setQuoteDraft(KEY, { id: 'm-new', text: '新引用', fromMe: false, fromName: 'PC-A' });
  gate.release();
  res = await sendPromise;
  gate.restore();
  check(
    'P1-N03 发送期间更换引用不被旧引用覆盖',
    res?.failed === 0 && chat.quoteDraftOf(KEY)?.id === 'm-new',
    JSON.stringify({ res, quote: chat.quoteDraftOf(KEY) }),
  );
  chat.clearQuoteDraft(KEY);
  chat.setDraftSegs(KEY, [seg('C:/tmp/live-double.jpg', 'live-double.jpg', 1024)]);
  clearCalls();
  gate = pauseNextInvoke('push_paths');
  sendPromise = chat.sendComposer(KEY);
  await gate.arrived;
  const secondTrigger = await chat.sendComposer(KEY);
  gate.release();
  res = await sendPromise;
  gate.restore();
  check(
    'P1-N03 快速双触发只发一次',
    secondTrigger === null && calls.filter((c) => c.cmd === 'push_paths').length === 1 && res?.files === 1,
    JSON.stringify({ secondTrigger, calls, res }),
  );

  // ── P2：移动端手动重发带引用 + Live 按当前开关策略（开启 live / 关闭提取静态或拦截） ──
  chat.openConversation(KEY);
  const addResendRecord = (batchId, liveFlag, name, path, quote) => {
    const push = {
      batchId,
      live: liveFlag,
      targets: [{ peerId: 'peer-a', inviteId: 'inv-' + batchId, state: 'invited' }],
    };
    chat.noteOutgoingFiles(['peer-a'], [{ path, name, isDir: false, size: 1024 }], push, '', '', 0, liveFlag, quote);
    chat.noteBatch({
      batchId,
      waiting: 0,
      total: 1,
      received: 1,
      failed: 0,
      targets: [{ peerId: 'peer-a', inviteId: 'inv-' + batchId, state: 'done', received: 1, total: 1, error: null }],
    });
  };
  chat.setLiveSendEnabled(true);
  addResendRecord('pb-resend-live', true, 'live-resend.jpg', 'C:/tmp/live-resend.jpg', {
    id: 'm-resend',
    text: '重发引用',
    fromMe: false,
    fromName: 'PC-A',
  });
  let resendItem = chat.itemsOf(KEY).find((i) => i.kind === 'file' && i.name === 'live-resend.jpg');
  clearCalls();
  await mobile.resendFileMessage(resendItem);
  let resendPush = calls.find((c) => c.cmd === 'push_paths');
  check(
    'P2 移动端手动重发携带原引用且开启实况保持 live',
    !!resendItem &&
      resendPush?.args.paths?.[0] === 'C:/tmp/live-resend.jpg' &&
      resendPush?.args.live === true &&
      resendPush?.args.quote?.id === 'm-resend',
    JSON.stringify({ resendItem, calls }),
  );
  chat.setLiveSendEnabled(false);
  prepareImpl = async (path) => ({ path: path.replace('live', 'static'), size: 4 * 1024 * 1024, sourceLive: true });
  clearCalls();
  await mobile.resendFileMessage(resendItem);
  resendPush = calls.find((c) => c.cmd === 'push_paths');
  check(
    'P2 移动端重发 Live 关闭实况准备静态图且不发原文件',
    resendPush?.args.paths?.[0] === 'C:/tmp/static-resend.jpg' &&
      resendPush?.args.live === false &&
      resendPush?.args.names?.[0] === 'live-resend.jpg' &&
      resendPush?.args.quote?.id === 'm-resend' &&
      !calls.some((c) => c.cmd === 'push_paths' && c.args.paths?.[0] === 'C:/tmp/live-resend.jpg'),
    JSON.stringify({ calls }),
  );
  prepareImpl = async () => {
    throw '准备失败';
  };
  clearCalls();
  await mobile.resendFileMessage(resendItem);
  check('P2 移动端重发 Live 关闭实况准备失败拦截不发原文件', !hasCall('push_paths'), JSON.stringify(calls));
  addResendRecord('pb-resend-unknown', false, 'unknown-resend.jpg', 'C:/tmp/unknown-resend.jpg', null);
  resendItem = chat.itemsOf(KEY).find((i) => i.kind === 'file' && i.name === 'unknown-resend.jpg');
  clearCalls();
  await mobile.resendFileMessage(resendItem);
  check(
    'P0-N01 移动端重发 unknown 关闭实况不调用发送接口',
    !!resendItem && sentCalls().length === 0,
    JSON.stringify(calls),
  );
  chat.backToList();

  // ── P0-N01-A/B：四态内容探测 + 关闭实况全部经 live_prepare_static ──
  chat.setLiveSendEnabled(false);
  liveProbeImpl = async () => [
    { state: 'live', kind: 'appendedMp4' },
    { state: 'live', kind: 'motionV1' },
    { state: 'live', kind: 'motionV2' },
  ];
  prepareImpl = async (path) => ({
    path: `C:/tmp/staged/${path.split('/').pop()}.static.jpg`,
    size: 1024,
    sourceLive: true,
  });
  const weirdLiveShares = [
    { path: 'C:/tmp/review-live.jfif', name: 'review-live.jfif', size: 1024, mime: '', isDir: false, skipped: 0 },
    { path: 'C:/tmp/review-live-noext', name: 'review-live-noext', size: 1024, mime: '', isDir: false, skipped: 0 },
    { path: 'C:/tmp/review-mime-only', name: 'photo', size: 1024, mime: 'image/jpeg', isDir: false, skipped: 0 },
  ];
  clearCalls();
  let weirdRes = await mobile.sendSharedToDevice('peer-a', weirdLiveShares);
  const weirdPreps = calls.filter((c) => c.cmd === 'live_prepare_static');
  const weirdSends = sentCalls();
  check(
    'P0-N01-A 关闭实况 .jfif/无扩展名/MIME-only Live 均经 prepare 且只发暂存路径',
    weirdPreps.length === 3 &&
      weirdPreps.map((c) => c.args.path).join('|') ===
        'C:/tmp/review-live.jfif|C:/tmp/review-live-noext|C:/tmp/review-mime-only' &&
      weirdSends.length === 3 &&
      weirdSends.every((c) => String(c.args.paths?.[0] ?? c.args.path).startsWith('C:/tmp/staged/')) &&
      weirdSends.every((c) => !String(c.args.paths?.[0] ?? c.args.path).startsWith('C:/tmp/review-')) &&
      weirdSends.every((c) => c.args.live === false || c.cmd === 'chat_send_image') &&
      weirdRes.files === 3 &&
      weirdRes.failed === 0 &&
      weirdRes.images === 0,
    JSON.stringify({ weirdPreps, weirdSends, weirdRes }),
  );

  liveProbeImpl = async () => [{ state: 'unknown', reason: 'parse_failed' }];
  prepareImpl = async () => {
    throw '无法确认是否为静态图片（parse_failed）';
  };
  clearCalls();
  let oneRes = await mobile.sendSharedToDevice('peer-a', [
    { path: 'C:/tmp/review-unknown.jfif', name: 'review-unknown.jfif', size: 1024, mime: 'image/jpeg', isDir: false, skipped: 0 },
  ]);
  check(
    'P0-N01-A .jfif 探测 unknown 关闭实况被拦截且无发送调用',
    sentCalls().length === 0 &&
      oneRes.failed === 1 &&
      oneRes.files === 0 &&
      oneRes.images === 0 &&
      (oneRes.error ?? '').includes('无法确认'),
    JSON.stringify({ calls, oneRes }),
  );

  // not_image 文档：不 prepare，按普通文件照常发送。
  liveProbeImpl = async () => [{ state: 'not_image' }, { state: 'not_image' }];
  clearCalls();
  const docFiles = [
    { path: 'C:/tmp/report.pdf', name: 'report.pdf', size: 2048, mime: 'application/pdf', isDir: false, skipped: 0 },
    { path: 'C:/tmp/notes.docx', name: 'notes.docx', size: 2048, mime: '', isDir: false, skipped: 0 },
  ];
  let docsRes = await mobile.sendSharedToDevice('peer-a', docFiles);
  const docPush = calls.filter((c) => c.cmd === 'push_paths');
  check(
    'P0-N01-A 普通 PDF/DOCX(not_image) 关闭实况不 prepare、按普通文件发送并带 staticOnly=true',
    !hasCall('live_prepare_static') &&
      docPush.length === 1 &&
      docPush[0].args.paths.join('|') === 'C:/tmp/report.pdf|C:/tmp/notes.docx' &&
      docPush[0].args.staticOnly === true &&
      docsRes.files === 2 &&
      docsRes.images === 0 &&
      docsRes.failed === 0,
    JSON.stringify({ calls, docsRes }),
  );

  // 开启实况：not_image 即使叫 .jpg 也不当图片消息，按普通文件发送。
  chat.setLiveSendEnabled(true);
  liveProbeImpl = async () => [{ state: 'not_image' }];
  clearCalls();
  let fakeRes = await mobile.sendSharedToDevice('peer-a', [
    { path: 'C:/tmp/notimage-fake.jpg', name: 'fake.jpg', size: 1024, mime: 'image/jpeg', isDir: false, skipped: 0 },
  ]);
  const fakePush = calls.find((c) => c.cmd === 'push_paths');
  check(
    'P0-N01-A 开启实况 not_image 即使 .jpg 也按文件发送 live=false、不带 staticOnly',
    !hasCall('chat_send_image') &&
      fakePush?.args.paths?.[0] === 'C:/tmp/notimage-fake.jpg' &&
      fakePush?.args.live === false &&
      fakePush?.args.staticOnly === false &&
      fakeRes.files === 1,
    JSON.stringify({ calls, fakeRes }),
  );
  chat.setDraftSegs(KEY, [seg('C:/tmp/notimage-draft.jpg', 'fake.jpg', 1024, 'not_image')]);
  clearCalls();
  res = await chat.sendComposer(KEY);
  check(
    'P0-N01-A 输入区开启实况 not_image 走普通文件推送',
    !hasCall('chat_send_image') &&
      calls.find((c) => c.cmd === 'push_paths')?.args.live === false &&
      res?.files === 1,
    JSON.stringify({ calls, res }),
  );

  // 草稿缓存 still 但实际源已变 Live / prepare 返回新静态路径：仍经 prepare 且不泄漏原文件。
  chat.setLiveSendEnabled(false);
  liveProbeImpl = async () => [{ state: 'still' }];
  prepareImpl = async () => ({ path: 'C:/tmp/stale-live-staged.jpg', size: 1024, sourceLive: true });
  chat.setDraftSegs(KEY, [seg('C:/tmp/stale-still.jpg', 'stale-still.jpg', 4 * 1024 * 1024, 'still')]);
  clearCalls();
  res = await chat.sendComposer(KEY);
  const staleImg = calls.find((c) => c.cmd === 'chat_send_image');
  check(
    'P0-N01-B 草稿缓存 still 仍经 prepare，发送返回暂存路径且不泄漏原文件',
    hasCall('live_prepare_static') &&
      staleImg?.args.path === 'C:/tmp/stale-live-staged.jpg' &&
      staleImg?.args.name === 'stale-still.jpg' &&
      !sentCalls().some((c) => String(c.args.paths?.[0] ?? c.args.path) === 'C:/tmp/stale-still.jpg') &&
      res?.images === 1,
    JSON.stringify({ calls, res }),
  );
  prepareImpl = async () => {
    throw '源主图带扩展 XMP，无法安全提取静态主图';
  };
  chat.setDraftSegs(KEY, [seg('C:/tmp/stale-still2.jpg', 'stale-still2.jpg', 4 * 1024 * 1024, 'still')]);
  clearCalls();
  res = await chat.sendComposer(KEY);
  check(
    'P0-N01-B prepare reject 零发送、保留草稿且不调用旧 extract',
    sentCalls().length === 0 &&
      hasCall('live_prepare_static') &&
      !hasCall('live_extract_static') &&
      chat.draftSegsOf(KEY).length === 1 &&
      (res?.error ?? '').includes('无法安全转为静态图'),
    JSON.stringify({ calls, res, kept: chat.draftSegsOf(KEY) }),
  );

  // 重发：不沿用旧 live 标记或扩展名；关闭实况经 prepare，开启实况按内容探测走 live。
  chat.openConversation(KEY);
  chat.setLiveSendEnabled(false);
  liveProbeImpl = async () => [{ state: 'live', kind: 'appendedMp4' }];
  prepareImpl = async () => ({ path: 'C:/tmp/resend-jfif-staged.jpg', size: 1024, sourceLive: true });
  addResendRecord('pb-resend-jfif', false, 'resend-live.jfif', 'C:/tmp/resend-live.jfif', null);
  let jfifItem = chat.itemsOf(KEY).find((i) => i.kind === 'file' && i.name === 'resend-live.jfif');
  clearCalls();
  await mobile.resendFileMessage(jfifItem);
  let resendWeird = calls.find((c) => c.cmd === 'push_paths');
  check(
    'P0-N01-A 移动端重发 .jfif Live（旧 live=false）关闭实况经 prepare 发暂存路径',
    !!jfifItem &&
      hasCall('live_prepare_static') &&
      resendWeird?.args.paths?.[0] === 'C:/tmp/resend-jfif-staged.jpg' &&
      resendWeird?.args.live === false &&
      resendWeird?.args.names?.[0] === 'resend-live.jfif' &&
      !sentCalls().some((c) => c.args.paths?.[0] === 'C:/tmp/resend-live.jfif'),
    JSON.stringify({ calls }),
  );
  chat.setLiveSendEnabled(true);
  addResendRecord('pb-resend-on', false, 'resend-noext', 'C:/tmp/resend-live-noext', null);
  jfifItem = chat.itemsOf(KEY).find((i) => i.kind === 'file' && i.name === 'resend-noext');
  clearCalls();
  await mobile.resendFileMessage(jfifItem);
  resendWeird = calls.find((c) => c.cmd === 'push_paths');
  check(
    'P0-N01-A 移动端重发无扩展名 Live（旧 live=false）开启实况按内容探测走 live=true',
    !!jfifItem &&
      resendWeird?.args.paths?.[0] === 'C:/tmp/resend-live-noext' &&
      resendWeird?.args.live === true &&
      !hasCall('live_prepare_static'),
    JSON.stringify({ calls }),
  );

  // 重试/重发共用 planSendFile：OFF 图片候选 prepare、not_image 原文件、ON live 原文件。
  clearCalls();
  prepareImpl = async () => ({ path: 'C:/tmp/retry-staged.jpg', size: 1024, sourceLive: true });
  const retryOff = await liveSendMod.planSendFile('C:/tmp/retry-live', 'retry-live', 'live', false);
  const retryStill = await liveSendMod.planSendFile('C:/tmp/retry-still.jpg', 'retry-still.jpg', 'still', false);
  const retryDoc = await liveSendMod.planSendFile('C:/tmp/retry.pdf', 'retry.pdf', 'not_image', false);
  const retryOn = await liveSendMod.planSendFile('C:/tmp/retry-live', 'retry-live', 'live', true);
  check(
    'P0-N01-A 重试同规则：OFF live/still 经 prepare、not_image 原文件、ON live 原文件',
    retryOff.kind === 'prepared' &&
      retryOff.path === 'C:/tmp/retry-staged.jpg' &&
      retryStill.kind === 'prepared' &&
      retryDoc.kind === 'original' &&
      retryDoc.live === false &&
      retryOn.kind === 'original' &&
      retryOn.live === true &&
      calls.filter((c) => c.cmd === 'live_prepare_static').length === 2,
    JSON.stringify({ retryOff, retryStill, retryDoc, retryOn, calls }),
  );
  chat.backToList();

  // ── P1-N03-A：草稿提交分离（提交即移出；成功不碰新草稿；失败只并回失败项；不按内容/路径去重） ──
  chat.openConversation(KEY);
  chat.setLiveSendEnabled(true);
  chat.setDraftSegs(KEY, [{ kind: 'text', text: 'hello' }]);
  clearCalls();
  gate = pauseNextInvoke('chat_send');
  sendPromise = chat.sendComposer(KEY);
  await gate.arrived;
  const afterCommitDraft = chat.draftSegsOf(KEY);
  chat.setDraftSegs(KEY, [{ kind: 'text', text: 'hello world' }]);
  gate.release();
  res = await sendPromise;
  gate.restore();
  const afterEditOk = chat.draftSegsOf(KEY);
  check(
    'P1-N03-A 提交时立即从草稿移出本次分段',
    afterCommitDraft.length === 0,
    JSON.stringify(afterCommitDraft),
  );
  check(
    'P1-N03-A hello 提交后改成 hello world，成功只保留新文本',
    res?.texts === 1 &&
      res?.failed === 0 &&
      afterEditOk.length === 1 &&
      afterEditOk[0].kind === 'text' &&
      afterEditOk[0].text === 'hello world',
    JSON.stringify({ res, afterEditOk }),
  );

  chat.setDraftSegs(KEY, [{ kind: 'text', text: 'hello' }]);
  clearCalls();
  gate = pauseNextInvoke('chat_send');
  failOnce.add('chat_send');
  sendPromise = chat.sendComposer(KEY);
  await gate.arrived;
  chat.setDraftSegs(KEY, [{ kind: 'text', text: 'hello world' }]);
  gate.release();
  res = await sendPromise;
  gate.restore();
  const afterEditFail = chat.draftSegsOf(KEY);
  check(
    'P1-N03-A hello 提交后改成 hello world，失败保留原 hello 与新文本两个独立分段',
    res?.texts === 0 &&
      res?.failed === 1 &&
      afterEditFail.length === 2 &&
      afterEditFail.filter((s) => s.kind === 'text').map((s) => s.text).sort().join('|') === 'hello|hello world',
    JSON.stringify({ res, afterEditFail }),
  );

  // 删除后重输相同内容：成功不误删新输入；失败两项都在。
  chat.setDraftSegs(KEY, [{ kind: 'text', text: 'hello' }]);
  clearCalls();
  gate = pauseNextInvoke('chat_send');
  sendPromise = chat.sendComposer(KEY);
  await gate.arrived;
  chat.setDraftSegs(KEY, [{ kind: 'text', text: 'hello' }]);
  gate.release();
  res = await sendPromise;
  gate.restore();
  let sameTextDraft = chat.draftSegsOf(KEY);
  check(
    'P1-N03-A 删除后重输 hello，成功不移除新输入',
    res?.failed === 0 && sameTextDraft.length === 1 && sameTextDraft[0].text === 'hello',
    JSON.stringify({ res, sameTextDraft }),
  );
  chat.setDraftSegs(KEY, [{ kind: 'text', text: 'hello' }]);
  clearCalls();
  gate = pauseNextInvoke('chat_send');
  failOnce.add('chat_send');
  sendPromise = chat.sendComposer(KEY);
  await gate.arrived;
  chat.setDraftSegs(KEY, [{ kind: 'text', text: 'hello' }]);
  gate.release();
  res = await sendPromise;
  gate.restore();
  sameTextDraft = chat.draftSegsOf(KEY);
  check(
    'P1-N03-A 删除后重输 hello，失败保留两个独立分段',
    res?.failed === 1 &&
      sameTextDraft.length === 2 &&
      sameTextDraft.every((s) => s.kind === 'text' && s.text === 'hello'),
    JSON.stringify({ res, sameTextDraft }),
  );

  // 图片 A 提交 → 期间重选同路径 A：成功不动新 A，失败两项都在。
  const imageA = seg('C:/tmp/reselect-a.jpg', 'a.jpg', 1024);
  chat.setDraftSegs(KEY, [imageA]);
  clearCalls();
  gate = pauseNextInvoke('push_paths');
  sendPromise = chat.sendComposer(KEY);
  await gate.arrived;
  const newImageA = seg('C:/tmp/reselect-a.jpg', 'a.jpg', 1024);
  chat.setDraftSegs(KEY, [newImageA]);
  gate.release();
  res = await sendPromise;
  gate.restore();
  let afterAOk = chat.draftSegsOf(KEY);
  check(
    'P1-N03-A 图片 A 提交后重选同路径 A，成功保留新 A',
    res?.files === 1 &&
      afterAOk.length === 1 &&
      afterAOk[0] === newImageA &&
      afterAOk[0].path === 'C:/tmp/reselect-a.jpg',
    JSON.stringify({ res, afterAOk }),
  );
  chat.setDraftSegs(KEY, [seg('C:/tmp/reselect-a.jpg', 'a.jpg', 1024)]);
  clearCalls();
  gate = pauseNextInvoke('push_paths');
  failOnce.add('push_paths');
  sendPromise = chat.sendComposer(KEY);
  await gate.arrived;
  chat.setDraftSegs(KEY, [seg('C:/tmp/reselect-a.jpg', 'a.jpg', 1024)]);
  gate.release();
  res = await sendPromise;
  gate.restore();
  const afterAFail = chat.draftSegsOf(KEY);
  check(
    'P1-N03-A 图片 A 提交后重选同路径 A，失败两项都在',
    res?.failed === 1 &&
      afterAFail.length === 2 &&
      afterAFail.every((s) => s.kind === 'image' && s.path === 'C:/tmp/reselect-a.jpg'),
    JSON.stringify({ res, afterAFail }),
  );

  // 引用：提交时移出；成功丢弃；失败时已有新引用不覆盖，没有则恢复旧引用。
  chat.setQuoteDraft(KEY, { id: 'm-old2', text: '旧引用2', fromMe: false, fromName: 'PC-A' });
  chat.setDraftSegs(KEY, [{ kind: 'text', text: 'quote fail' }]);
  clearCalls();
  gate = pauseNextInvoke('chat_send');
  failOnce.add('chat_send');
  sendPromise = chat.sendComposer(KEY);
  await gate.arrived;
  chat.setQuoteDraft(KEY, { id: 'm-new2', text: '新引用2', fromMe: false, fromName: 'PC-A' });
  gate.release();
  res = await sendPromise;
  gate.restore();
  check(
    'P1-N03-A 失败时已有新引用不被旧引用覆盖',
    res?.failed === 1 && chat.quoteDraftOf(KEY)?.id === 'm-new2',
    JSON.stringify({ res, quote: chat.quoteDraftOf(KEY) }),
  );
  chat.clearQuoteDraft(KEY);
  chat.setQuoteDraft(KEY, { id: 'm-old3', text: '旧引用3', fromMe: false, fromName: 'PC-A' });
  chat.setDraftSegs(KEY, [{ kind: 'text', text: 'quote restore' }]);
  clearCalls();
  gate = pauseNextInvoke('chat_send');
  failOnce.add('chat_send');
  sendPromise = chat.sendComposer(KEY);
  await gate.arrived;
  const quoteWhileSending = chat.quoteDraftOf(KEY);
  gate.release();
  res = await sendPromise;
  gate.restore();
  check(
    'P1-N03-A 提交时引用随 pending 移出，失败且无新引用时恢复旧引用',
    quoteWhileSending === null && res?.failed === 1 && chat.quoteDraftOf(KEY)?.id === 'm-old3',
    JSON.stringify({ quoteWhileSending, res, quote: chat.quoteDraftOf(KEY) }),
  );
  chat.clearQuoteDraft(KEY);

  // ── P1-N03-B：A 发送中切到 B，A 完成（成功/失败）后 B 的输入/草稿不变 ──
  const KEY_B = 'dev:peer-b';
  chat.setLiveSendEnabled(true);
  chat.setDraftSegs(KEY, [seg('C:/tmp/live-a-switch.jpg', 'live-a-switch.jpg', 1024)]);
  chat.setDraftSegs(KEY_B, [{ kind: 'text', text: 'B 原草稿' }]);
  chat.openConversation(KEY_B);
  clearCalls();
  gate = pauseNextInvoke('push_paths');
  sendPromise = chat.sendComposer(KEY);
  await gate.arrived;
  chat.setDraftSegs(KEY_B, [{ kind: 'text', text: 'B 输入中' }]);
  gate.release();
  res = await sendPromise;
  gate.restore();
  const bAfterOk = chat.draftSegsOf(KEY_B);
  check(
    'P1-N03-B A 发送中切到 B：成功完成后 B 草稿不变、A 清空',
    res?.failed === 0 &&
      bAfterOk.length === 1 &&
      bAfterOk[0].kind === 'text' &&
      bAfterOk[0].text === 'B 输入中' &&
      chat.draftSegsOf(KEY).length === 0 &&
      chat.activeThread()?.key === KEY_B,
    JSON.stringify({ res, bAfterOk, a: chat.draftSegsOf(KEY) }),
  );
  chat.setLiveSendEnabled(false);
  prepareImpl = async (path) => ({ path: path.replace('live', 'static'), size: 1024, sourceLive: true });
  chat.setDraftSegs(KEY, [seg('C:/tmp/live-a-fail.jpg', 'live-a-fail.jpg', 1024)]);
  chat.setDraftSegs(KEY_B, [{ kind: 'text', text: 'B 草稿' }]);
  clearCalls();
  gate = pauseNextInvoke('chat_send_image');
  failOnce.add('chat_send_image');
  sendPromise = chat.sendComposer(KEY);
  await gate.arrived;
  chat.setDraftSegs(KEY_B, [{ kind: 'text', text: 'B 继续输入' }]);
  gate.release();
  res = await sendPromise;
  gate.restore();
  const bAfterFail = chat.draftSegsOf(KEY_B);
  const aAfterFail = chat.draftSegsOf(KEY);
  check(
    'P1-N03-B A 发送中切到 B：失败只恢复 A 草稿，B 草稿保持',
    res?.failed === 1 &&
      aAfterFail.some((s) => s.kind === 'image' && s.path === 'C:/tmp/live-a-fail.jpg') &&
      bAfterFail.length === 1 &&
      bAfterFail[0].text === 'B 继续输入',
    JSON.stringify({ res, aAfterFail, bAfterFail }),
  );
  const elA = { id: 'a' };
  const elB = { id: 'b' };
  const targetA = { key: KEY, el: elA, epoch: 3 };
  check(
    'P1-N03-B 输入区代际守卫：仅同会话同元素同代才允许重画',
    composerMod.composerTargetAlive(targetA, KEY, elA, 3) === true &&
      composerMod.composerTargetAlive(targetA, KEY_B, elA, 3) === false &&
      composerMod.composerTargetAlive(targetA, KEY, elB, 3) === false &&
      composerMod.composerTargetAlive(targetA, KEY, elA, 4) === false,
    'composerTargetAlive 守卫不生效',
  );
  chat.backToList();

  // ── P1-N05：扩展 XMP Live —— 预览/插入/开启发送原文件，关闭 prepare reject 拦截 ──
  chat.openConversation(KEY);
  chat.setLiveSendEnabled(true);
  liveProbeImpl = async () => [{ state: 'live', kind: 'motionV2' }];
  prepareImpl = async () => {
    throw '源主图带扩展 XMP，无法安全提取静态主图';
  };
  const stillUrl = await api.liveStillDataUrl('C:/tmp/extxmp.jpg');
  const videoUrl = await api.liveVideoDataUrl('C:/tmp/extxmp.jpg');
  check(
    'P1-N05 扩展 XMP Live 预览静态主图与视频通道可用',
    stillUrl.startsWith('data:image/jpeg') && videoUrl.startsWith('data:video/mp4'),
    JSON.stringify({ stillUrl, videoUrl }),
  );

  // 输入区插入：开启实况走 image_thumb_data_url 预览并保留原路径（不调用严格静态提取）。
  const fakeEl = { children: [], appendChild(child) { this.children.push(child); return child; } };
  const fakeElement = () => ({
    dataset: {},
    style: {},
    className: '',
    textContent: '',
    contentEditable: '',
    draggable: false,
    children: [],
    appendChild(child) {
      this.children.push(child);
      child.parentElement = this;
      return child;
    },
    setAttribute() {},
    closest() {
      return null;
    },
  });
  globalThis.document = {
    createElement: () => fakeElement(),
    createTextNode: (text) => ({ text }),
    createRange: () => ({ selectNodeContents() {}, collapse() {} }),
  };
  globalThis.getSelection = () => ({ rangeCount: 0, removeAllRanges() {}, addRange() {} });
  clearCalls();
  let insertErrors = 0;
  const inserted = await composerMod.insertImagePicks(
    fakeEl,
    [{ path: 'C:/tmp/extxmp.jpg', name: 'extxmp.jpg', size: 1024, mime: 'image/jpeg' }],
    () => { insertErrors += 1; },
  );
  const insertedChip = fakeEl.children[0];
  check(
    'P1-N05 扩展 XMP Live 开启实况可插入草稿（预览走 image_thumb_data_url，不调用严格提取）',
    inserted === true &&
      insertErrors === 0 &&
      insertedChip?.dataset?.path === 'C:/tmp/extxmp.jpg' &&
      insertedChip?.dataset?.liveState === 'live' &&
      calls.some((c) => c.cmd === 'image_thumb_data_url' && c.args.path === 'C:/tmp/extxmp.jpg') &&
      !hasCall('live_prepare_static') &&
      !hasCall('live_extract_static'),
    JSON.stringify({ inserted, insertErrors, chip: insertedChip?.dataset, calls }),
  );
  delete globalThis.document;
  delete globalThis.getSelection;

  chat.setDraftSegs(KEY, [seg('C:/tmp/extxmp.jpg', 'extxmp.jpg', 1024, 'live')]);
  clearCalls();
  res = await chat.sendComposer(KEY);
  const xmpPush = calls.find((c) => c.cmd === 'push_paths');
  check(
    'P1-N05 扩展 XMP Live 开启实况可加入草稿并发送原文件',
    xmpPush?.args.paths?.[0] === 'C:/tmp/extxmp.jpg' &&
      xmpPush?.args.live === true &&
      !hasCall('live_prepare_static') &&
      !hasCall('live_extract_static') &&
      res?.files === 1,
    JSON.stringify({ calls, res }),
  );

  chat.setLiveSendEnabled(false);
  chat.setDraftSegs(KEY, [seg('C:/tmp/extxmp.jpg', 'extxmp.jpg', 1024, 'live')]);
  clearCalls();
  res = await chat.sendComposer(KEY);
  const xmpKept = chat.draftSegsOf(KEY);
  check(
    'P1-N05 扩展 XMP Live 关闭实况 prepare reject 拦截且无发送接口调用',
    sentCalls().length === 0 &&
      hasCall('live_prepare_static') &&
      res?.failed === 1 &&
      xmpKept.length === 1 &&
      xmpKept[0].path === 'C:/tmp/extxmp.jpg' &&
      (res?.error ?? '').includes('无法安全转为静态图') &&
      (res?.error ?? '').includes('扩展 XMP'),
    JSON.stringify({ calls, res, xmpKept }),
  );

  const { render } = await server.ssrLoadModule('svelte/server');
  const ImageViewer = (await server.ssrLoadModule('/src/lib/components/ImageViewer.svelte')).default;
  const viewerLive = render(ImageViewer, {
    props: { path: 'C:/tmp/extxmp.jpg', name: 'extxmp.jpg', live: true, onclose: () => {}, onopenfile: () => {} },
  });
  const viewerStill = render(ImageViewer, {
    props: { path: 'C:/tmp/extxmp.jpg', name: 'extxmp.jpg', live: false, onclose: () => {}, onopenfile: () => {} },
  });
  check(
    'P1-N05 查看器对 Live 项保留「播放实况」入口（非 Live 不显示）',
    viewerLive.body.includes('播放实况') && !viewerStill.body.includes('播放实况'),
    JSON.stringify({ live: viewerLive.body.slice(0, 200), still: viewerStill.body.slice(0, 200) }),
  );
  liveProbeImpl = async (paths) => defaultProbe(paths);
  prepareImpl = async (path) => defaultPrepare(path);
  chat.backToList();

  // ── P1-11：forgetImage 作废在途请求（不回填、新请求重新读） ──
  let readCount = 0;
  let releaseFirst;
  const firstGate = new Promise((resolve) => {
    releaseFirst = resolve;
  });
  let pendingLabel = 'first';
  const originalInvoke = globalThis.__TAURI_INTERNALS__.invoke;
  globalThis.__TAURI_INTERNALS__.invoke = async (cmd, args = {}) => {
    if (cmd === 'read_image_data_url') {
      readCount += 1;
      if (pendingLabel === 'first') {
        pendingLabel = 'second';
        await firstGate;
        return 'data:image/png;base64,OLD';
      }
      return 'data:image/png;base64,NEW';
    }
    return originalInvoke(cmd, args);
  };
  const p1 = images.imageDataUrl('C:/tmp/replace.png');
  images.forgetImage('C:/tmp/replace.png');
  const p2 = images.imageDataUrl('C:/tmp/replace.png');
  const second = await p2;
  releaseFirst();
  let firstOutcome = null;
  try {
    firstOutcome = await p1;
  } catch (e) {
    firstOutcome = `rejected:${e instanceof Error ? e.message : String(e)}`;
  }
  check('P1-11 forgetImage 后新请求读到新内容', second.includes('NEW'), second);
  check(
    'P1-11 forgetImage 作废旧在途请求不回填',
    typeof firstOutcome === 'string' && firstOutcome.startsWith('rejected:') && readCount === 2,
    JSON.stringify({ firstOutcome, readCount }),
  );
  check(
    'P2 被作废在途请求以 superseded 错误收尾',
    firstOutcome === 'rejected:image request superseded',
    String(firstOutcome),
  );
  globalThis.__TAURI_INTERNALS__.invoke = originalInvoke;
  // 无在途请求时 forgetImage 不累积 generation 状态，随后新请求仍能正常读。
  images.forgetImage('C:/tmp/no-inflight.png');
  images.forgetImage('C:/tmp/no-inflight.png');
  const fresh = await images.imageDataUrl('C:/tmp/no-inflight.png');
  check('P2 forgetImage 无在途请求后新请求正常读取', fresh.includes('OK'), String(fresh));

  // ── P0-N01-B：staticOnly 调用规则（关闭实况 not_image 原路径才 true） ──
  chat.setLiveSendEnabled(false);
  prepareImpl = async (path) => defaultPrepare(path);
  liveProbeImpl = async (paths) => defaultProbe(paths);
  const offDocPlan = await liveSendMod.planSendFile('C:/tmp/plan-doc.pdf', 'plan-doc.pdf', 'not_image', false);
  const onDocPlan = await liveSendMod.planSendFile('C:/tmp/plan-doc.pdf', 'plan-doc.pdf', 'not_image', true);
  const offLivePlan = await liveSendMod.planSendFile('C:/tmp/plan-live.jpg', 'plan-live.jpg', 'live', false);
  const offStillPlan = await liveSendMod.planSendFile('C:/tmp/plan-still.jpg', 'plan-still.jpg', 'still', false);
  check(
    'P0-N01-B planSendFile 关闭实况 not_image 原路径 staticOnly=true、开启实况为 false',
    offDocPlan.kind === 'original' &&
      offDocPlan.live === false &&
      offDocPlan.staticOnly === true &&
      onDocPlan.kind === 'original' &&
      onDocPlan.live === false &&
      onDocPlan.staticOnly === false &&
      offLivePlan.kind === 'prepared' &&
      offStillPlan.kind === 'prepared',
    JSON.stringify({ offDocPlan, onDocPlan, offLivePlan, offStillPlan }),
  );
  check(
    'P0-N01-B allowStaticOnlyBatch 仍是整批原路径 guard（混合目标已在调用前按协议拆批）',
    liveSendMod.allowStaticOnlyBatch(true, [{ staticOnly: true }, { staticOnly: true }]) === true &&
      liveSendMod.allowStaticOnlyBatch(true, [{ staticOnly: true }, { staticOnly: false }]) === false &&
      liveSendMod.allowStaticOnlyBatch(false, [{ staticOnly: true }]) === false &&
      liveSendMod.allowStaticOnlyBatch(true, []) === false,
    'allowStaticOnlyBatch 判定错误',
  );

  // 系统分享：关闭实况 PDF/DOCX 带 staticOnly=true；开启实况同文件 staticOnly=false。
  chat.setLiveSendEnabled(false);
  liveProbeImpl = async (paths) => defaultProbe(paths);
  prepareImpl = async (path) => defaultPrepare(path);
  clearCalls();
  const shareDocsOff = [
    { path: 'C:/tmp/share-off.pdf', name: 'share-off.pdf', size: 2048, mime: 'application/pdf', isDir: false, skipped: 0 },
    { path: 'C:/tmp/share-off.docx', name: 'share-off.docx', size: 2048, mime: '', isDir: false, skipped: 0 },
  ];
  let staticRes = await mobile.sendSharedToDevice('peer-a', shareDocsOff);
  let staticPush = calls.filter((c) => c.cmd === 'push_paths');
  check(
    'P0-N01-B 系统分享关闭实况 PDF/DOCX 调 push_paths 带 staticOnly=true',
    !hasCall('live_prepare_static') &&
      staticPush.length === 1 &&
      staticPush[0].args.paths.join('|') === 'C:/tmp/share-off.pdf|C:/tmp/share-off.docx' &&
      staticPush[0].args.live === false &&
      staticPush[0].args.staticOnly === true &&
      staticRes.files === 2 &&
      staticRes.failed === 0,
    JSON.stringify({ calls, staticRes }),
  );
  chat.setLiveSendEnabled(true);
  clearCalls();
  staticRes = await mobile.sendSharedToDevice('peer-a', shareDocsOff);
  staticPush = calls.filter((c) => c.cmd === 'push_paths');
  check(
    'P0-N01-B 系统分享开启实况同一文件不带 staticOnly',
    staticPush.length === 1 &&
      staticPush[0].args.live === false &&
      staticPush[0].args.staticOnly === false &&
      staticRes.files === 2 &&
      staticRes.failed === 0,
    JSON.stringify({ calls, staticRes }),
  );

  // 暂存静态图（live_prepare_static 产物）绝不带 staticOnly=true。
  chat.setLiveSendEnabled(false);
  liveProbeImpl = async () => [{ state: 'live', kind: 'appendedMp4' }];
  prepareImpl = async () => ({ path: 'C:/tmp/staged-live9.jpg', size: 9 * 1024 * 1024, sourceLive: true });
  clearCalls();
  staticRes = await mobile.sendSharedToDevice('peer-a', [
    { path: 'C:/tmp/source-live9.jpg', name: 'source-live9.jpg', size: 9 * 1024 * 1024, mime: 'image/jpeg', isDir: false, skipped: 0 },
  ]);
  staticPush = calls.find((c) => c.cmd === 'push_paths');
  check(
    'P0-N01-B 暂存静态图（9MB Live 静态产物）push_paths 不带 staticOnly',
    hasCall('live_prepare_static') &&
      staticPush?.args.paths?.[0] === 'C:/tmp/staged-live9.jpg' &&
      staticPush?.args.live === false &&
      staticPush?.args.staticOnly === false &&
      staticRes.files === 1,
    JSON.stringify({ calls, staticRes }),
  );

  // 混批：not_image 原路径与暂存静态图分开成批，避免给整批误传 staticOnly=true。
  liveProbeImpl = async () => [{ state: 'not_image' }, { state: 'still' }];
  prepareImpl = async () => ({ path: 'C:/tmp/staged-mixed9.jpg', size: 9 * 1024 * 1024, sourceLive: false });
  clearCalls();
  staticRes = await mobile.sendSharedToDevice('peer-a', [
    { path: 'C:/tmp/mixed-doc.pdf', name: 'mixed-doc.pdf', size: 2048, mime: 'application/pdf', isDir: false, skipped: 0 },
    { path: 'C:/tmp/mixed-still9.jpg', name: 'mixed-still9.jpg', size: 9 * 1024 * 1024, mime: 'image/jpeg', isDir: false, skipped: 0 },
  ]);
  const mixedPushes = calls.filter((c) => c.cmd === 'push_paths');
  const mixedDocPush = mixedPushes.find((c) => c.args.paths?.includes('C:/tmp/mixed-doc.pdf'));
  const mixedStillPush = mixedPushes.find((c) => c.args.paths?.includes('C:/tmp/staged-mixed9.jpg'));
  check(
    'P0-N01-B 混批 not_image 与暂存静态图分批：仅原路径批 staticOnly=true，暂存批 false',
    mixedDocPush?.args.staticOnly === true &&
      mixedStillPush?.args.staticOnly === false &&
      !mixedDocPush.args.paths.includes('C:/tmp/staged-mixed9.jpg') &&
      !mixedStillPush.args.paths.includes('C:/tmp/mixed-doc.pdf') &&
      staticRes.files === 2 &&
      staticRes.failed === 0,
    JSON.stringify({ mixedPushes, staticRes }),
  );

  // LocalSend：不探测、不传 staticOnly=true。
  chat.setLiveSendEnabled(false);
  liveProbeImpl = async (paths) => defaultProbe(paths);
  clearCalls();
  const lsRes = await mobile.sendSharedToDevice('ls-fake-local', [
    { path: 'C:/tmp/ls-doc.pdf', name: 'ls-doc.pdf', size: 2048, mime: 'application/pdf', isDir: false, skipped: 0 },
  ]);
  const lsPush = calls.find((c) => c.cmd === 'push_paths');
  check(
    'P0-N01-B LocalSend 目标不探测且 staticOnly=false',
    !hasCall('live_probe') &&
      !hasCall('live_prepare_static') &&
      lsPush?.args.paths?.[0] === 'C:/tmp/ls-doc.pdf' &&
      lsPush?.args.staticOnly === false &&
      lsRes.files === 1,
    JSON.stringify({ calls, lsRes }),
  );

  // 重发：关闭实况 PDF staticOnly=true，开启实况同文件 staticOnly=false。
  chat.openConversation(KEY);
  addResendRecord('pb-resend-doc', false, 'resend-doc.pdf', 'C:/tmp/resend-doc.pdf', null);
  const resendDocItem = chat.itemsOf(KEY).find((i) => i.kind === 'file' && i.name === 'resend-doc.pdf');
  chat.setLiveSendEnabled(false);
  liveProbeImpl = async (paths) => defaultProbe(paths);
  prepareImpl = async (path) => defaultPrepare(path);
  clearCalls();
  await mobile.resendFileMessage(resendDocItem);
  let resendDocPush = calls.find((c) => c.cmd === 'push_paths');
  check(
    'P0-N01-B 移动端重发关闭实况 PDF 调 push_paths 带 staticOnly=true',
    !!resendDocItem &&
      resendDocPush?.args.paths?.[0] === 'C:/tmp/resend-doc.pdf' &&
      resendDocPush?.args.live === false &&
      resendDocPush?.args.staticOnly === true &&
      !hasCall('live_prepare_static'),
    JSON.stringify({ resendDocItem, calls }),
  );
  chat.setLiveSendEnabled(true);
  clearCalls();
  await mobile.resendFileMessage(resendDocItem);
  resendDocPush = calls.find((c) => c.cmd === 'push_paths');
  check(
    'P0-N01-B 移动端重发开启实况同文件 staticOnly=false',
    resendDocPush?.args.paths?.[0] === 'C:/tmp/resend-doc.pdf' &&
      resendDocPush?.args.live === false &&
      resendDocPush?.args.staticOnly === false &&
      !hasCall('live_prepare_static'),
    JSON.stringify({ calls }),
  );

  // 桌面「＋」/ 移动端文件选择共用 sendFilesToConvo：群聊也按同一规则。
  chat.setLiveSendEnabled(false);
  pickFilesImpl = async () => [
    { path: 'C:/tmp/picked-doc.pdf', name: 'picked-doc.pdf', size: 2048, mime: 'application/pdf', isDir: false, skipped: 0 },
  ];
  clearCalls();
  await mobile.pickAttach('file');
  let pickedPush = calls.find((c) => c.cmd === 'push_paths');
  check(
    'P0-N01-B 文件选择（sendFilesToConvo）关闭实况 PDF 带 staticOnly=true',
    pickedPush?.args.paths?.[0] === 'C:/tmp/picked-doc.pdf' &&
      pickedPush?.args.live === false &&
      pickedPush?.args.staticOnly === true,
    JSON.stringify({ calls }),
  );
  chat.openConversation('grp:g-ok');
  clearCalls();
  await mobile.pickAttach('file');
  pickedPush = calls.find((c) => c.cmd === 'push_paths');
  check(
    'P0-N01-B 群文件关闭实况 not_image 原路径带 groupId 且 staticOnly=true',
    pickedPush?.args.groupId === 'g-ok' &&
      pickedPush?.args.paths?.[0] === 'C:/tmp/picked-doc.pdf' &&
      pickedPush?.args.staticOnly === true,
    JSON.stringify({ calls }),
  );
  chat.openConversation(KEY);
  chat.setLiveSendEnabled(true);
  clearCalls();
  await mobile.pickAttach('file');
  pickedPush = calls.find((c) => c.cmd === 'push_paths');
  check(
    'P0-N01-B 文件选择开启实况同文件 staticOnly=false',
    pickedPush?.args.paths?.[0] === 'C:/tmp/picked-doc.pdf' &&
      pickedPush?.args.live === false &&
      pickedPush?.args.staticOnly === false,
    JSON.stringify({ calls }),
  );
  pickFilesImpl = async () => [];

  // push_paths 因源内容变化 reject：提示错误、不重试普通发送、保留草稿。
  chat.setLiveSendEnabled(false);
  liveProbeImpl = async (paths) => defaultProbe(paths);
  const beforeRejectCount = chat.itemsOf(KEY).filter((i) => i.kind === 'file').length;
  failOnce.add('push_paths');
  clearCalls();
  const rejectShareRes = await mobile.sendSharedToDevice('peer-a', [
    { path: 'C:/tmp/reject-share.pdf', name: 'reject-share.pdf', size: 2048, mime: 'application/pdf', isDir: false, skipped: 0 },
  ]);
  const rejectPushCalls = calls.filter((c) => c.cmd === 'push_paths');
  check(
    'P0-N01-B push_paths reject：系统分享记失败、提示错误且不重试普通发送',
    rejectPushCalls.length === 1 &&
      rejectPushCalls[0].args.staticOnly === true &&
      rejectShareRes.failed === 1 &&
      rejectShareRes.files === 0 &&
      (rejectShareRes.error ?? '').includes('发送失败') &&
      chat.itemsOf(KEY).filter((i) => i.kind === 'file').length === beforeRejectCount,
    JSON.stringify({ rejectPushCalls, rejectShareRes }),
  );
  prepareImpl = async (path) => ({ path: path.replace('.jpg', '.static.jpg'), size: 9 * 1024 * 1024, sourceLive: false });
  chat.setDraftSegs(KEY, [seg('C:/tmp/reject-composer9.jpg', 'reject-composer9.jpg', 9 * 1024 * 1024, 'still')]);
  failOnce.add('push_paths');
  clearCalls();
  res = await chat.sendComposer(KEY);
  const rejectComposerPush = calls.find((c) => c.cmd === 'push_paths');
  const rejectDraft = chat.draftSegsOf(KEY);
  check(
    'P0-N01-B push_paths reject：输入区发送拦截并保留草稿、不回退普通发送',
    res?.failed === 1 &&
      res?.files === 0 &&
      rejectComposerPush?.args.paths?.[0] === 'C:/tmp/reject-composer9.static.jpg' &&
      calls.filter((c) => c.cmd === 'push_paths').length === 1 &&
      rejectDraft.length === 1 &&
      rejectDraft[0].kind === 'image' &&
      rejectDraft[0].path === 'C:/tmp/reject-composer9.jpg',
    JSON.stringify({ res, calls, rejectDraft }),
  );
  chat.setDraftSegs(KEY, []);
  prepareImpl = async (path) => defaultPrepare(path);

  // ── P1-N03-B①：异步准备与 DOM 写入分离（切会话后不污染 B） ──
  liveProbeImpl = async (paths) => defaultProbe(paths);
  prepareImpl = async (path) => defaultPrepare(path);
  const fakeElA = { children: [], appendChild(child) { this.children.push(child); return child; } };
  const fakeElB = { children: [], appendChild(child) { this.children.push(child); return child; } };
  let aliveA = true;
  let beforeInsertCalls = 0;
  let probeGate = pauseNextInvoke('live_probe');
  let prepPromise = composerMod.insertImagePicks(
    fakeElA,
    [{ path: 'C:/tmp/switch-a.jpg', name: 'switch-a.jpg', size: 1024 }],
    () => {},
    {
      alive: () => aliveA,
      beforeInsert: () => {
        beforeInsertCalls += 1;
      },
    },
  );
  await probeGate.arrived;
  aliveA = false;
  probeGate.release();
  let prepOk = await prepPromise;
  probeGate.restore();
  check(
    'P1-N03-B① 选图异步探测期间切会话：A 不写 DOM、不恢复光标、返回 false',
    prepOk === false && fakeElA.children.length === 0 && fakeElB.children.length === 0 && beforeInsertCalls === 0,
    JSON.stringify({ prepOk, beforeInsertCalls }),
  );

  // 粘贴路径：落盘/探测中途切会话 → 回收 blob URL、不写入 DOM。
  createdObjectUrls.length = 0;
  revokedObjectUrls.length = 0;
  liveProbeImpl = async () => [{ state: 'still' }];
  aliveA = true;
  probeGate = pauseNextInvoke('live_probe');
  const pasteBlob = new Blob([new Uint8Array([1, 2, 3])], { type: 'image/png' });
  prepPromise = composerMod.insertImages(fakeElA, [pasteBlob], () => {}, { alive: () => aliveA });
  await probeGate.arrived;
  aliveA = false;
  probeGate.release();
  prepOk = await prepPromise;
  probeGate.restore();
  check(
    'P1-N03-B① 粘贴异步准备期间切会话：丢弃并回收 blob URL、不写 DOM',
    prepOk === false &&
      fakeElA.children.length === 0 &&
      createdObjectUrls.length > 0 &&
      createdObjectUrls.every((u) => revokedObjectUrls.includes(u)),
    JSON.stringify({ prepOk, createdObjectUrls, revokedObjectUrls }),
  );
  liveProbeImpl = async (paths) => defaultProbe(paths);

  // DOM 认领路径：stageSrc 中途切会话 → 不替换/不删除节点。
  const adoptImg = {
    replaced: 0,
    removed: 0,
    getAttribute(name) {
      return name === 'src' ? 'data:image/png;base64,AA==' : null;
    },
    replaceWith() {
      this.replaced += 1;
    },
    remove() {
      this.removed += 1;
    },
  };
  const adoptEl = { querySelectorAll: () => [adoptImg] };
  aliveA = true;
  liveProbeImpl = async () => [{ state: 'still' }];
  probeGate = pauseNextInvoke('live_probe');
  const adoptPromise = composerMod.adoptDomImages(adoptEl, () => {}, () => aliveA);
  await probeGate.arrived;
  aliveA = false;
  probeGate.release();
  const adoptOk = await adoptPromise;
  probeGate.restore();
  check(
    'P1-N03-B① DOM 认领异步期间切会话：不替换/删除节点、返回 false',
    adoptOk === false && adoptImg.replaced === 0 && adoptImg.removed === 0,
    JSON.stringify({ adoptOk, adoptImg }),
  );
  liveProbeImpl = async (paths) => defaultProbe(paths);

  // ── P1-NEW-02：认领闸门按 会话键+输入元素+代际 绑定，不跨会话吞输入 ──
  const adoptGateTest = composerMod.createAdoptionGate();
  const gateTargetA = { key: KEY, el: fakeElA, epoch: 1 };
  const gateTargetARepeat = { key: KEY, el: fakeElA, epoch: 1 };
  const gateTargetANewEpoch = { key: KEY, el: fakeElA, epoch: 2 };
  const gateTargetB = { key: KEY_B, el: fakeElB, epoch: 3 };
  check(
    'P1-NEW-02 认领闸门：A 认领中 B 可开始，同目标重复被挡，A 结束只清自己',
    adoptGateTest.begin(gateTargetA) === true &&
      adoptGateTest.begin(gateTargetARepeat) === false &&
      adoptGateTest.begin(gateTargetB) === true &&
      adoptGateTest.begin(gateTargetANewEpoch) === true,
    'adoption gate 未按目标隔离',
  );
  adoptGateTest.end(gateTargetA);
  check(
    'P1-NEW-02 认领闸门：A 完成不清理 B/A 新代际，A 原目标可重新开始',
    adoptGateTest.begin(gateTargetB) === false &&
      adoptGateTest.begin(gateTargetANewEpoch) === false &&
      adoptGateTest.begin(gateTargetA) === true &&
      composerMod.composerTargetAlive(gateTargetA, KEY_B, fakeElB, 3) === false,
    'adoption gate 结束清理影响了其它目标',
  );

  // ── P1-N03-B②：A→B→A 失败恢复按会话键版本通知，不被后续输入覆盖 ──
  chat.openConversation(KEY);
  chat.setLiveSendEnabled(true);
  const draftVer0 = chat.draftVersionOf(KEY);
  chat.setDraftSegs(KEY, [{ kind: 'text', text: 'regular' }]);
  check(
    'P1-N03-B② 常规输入 setDraftSegs 不递增外部草稿版本',
    chat.draftVersionOf(KEY) === draftVer0,
    JSON.stringify({ before: draftVer0, after: chat.draftVersionOf(KEY) }),
  );
  chat.setDraftSegs(KEY, [{ kind: 'text', text: 'old' }]);
  clearCalls();
  failOnce.add('chat_send');
  let sendGate = pauseNextInvoke('chat_send');
  let sendP = chat.sendComposer(KEY);
  await sendGate.arrived;
  chat.openConversation(KEY_B);
  chat.setDraftSegs(KEY_B, [{ kind: 'text', text: 'B 草稿' }]);
  chat.openConversation(KEY);
  chat.setDraftSegs(KEY, [{ kind: 'text', text: 'new' }]);
  const seenBeforeFail = chat.draftVersionOf(KEY);
  sendGate.release();
  res = await sendP;
  sendGate.restore();
  const aFailDraft = chat.draftSegsOf(KEY);
  const aFailRestore = chat.draftRestoreOf(KEY);
  const verAfterFail = chat.draftVersionOf(KEY);
  check(
    'P1-N03-B② A→B→A 失败后旧失败分段与期间新输入保留，版本递增并记录恢复前缀',
    res?.failed === 1 &&
      aFailDraft.length === 2 &&
      aFailDraft[0].kind === 'text' &&
      aFailDraft[0].text === 'old' &&
      aFailDraft[1].kind === 'text' &&
      aFailDraft[1].text === 'new' &&
      verAfterFail > seenBeforeFail &&
      aFailRestore?.version === verAfterFail &&
      aFailRestore.prefix.length === 1 &&
      aFailRestore.prefix[0].text === 'old' &&
      chat.draftSegsOf(KEY_B)[0]?.text === 'B 草稿',
    JSON.stringify({ res, aFailDraft, aFailRestore, verAfterFail, seenBeforeFail }),
  );
  // 活跃输入区消费外部版本（重画为 store 最新 old+new）后继续输入 '+'，草稿保留顺序 old→new→+。
  const afterExternalApply = chat.draftSegsOf(KEY);
  const typedAfterApply = [
    {
      kind: 'text',
      text: afterExternalApply.filter((s) => s.kind === 'text').map((s) => s.text).join('') + '+',
    },
  ];
  chat.setDraftSegs(KEY, composerMod.mergeRestoredDraft(null, typedAfterApply));
  const finalAfterPlus = chat.draftSegsOf(KEY).filter((s) => s.kind === 'text').map((s) => s.text).join('');
  check(
    'P1-N03-B② 失败恢复后继续输入 + 最终草稿/输入包含 old+new+（顺序保留）',
    finalAfterPlus === 'oldnew+',
    JSON.stringify({ finalAfterPlus, draft: chat.draftSegsOf(KEY) }),
  );
  // IME 组合期间外部返回：不立刻画 DOM；组合期间 syncDraft 把恢复前缀拼在 DOM 前写入 store，
  // 组合提交文本不丢，组合结束后整份草稿包含 old2 + new你。
  chat.setDraftSegs(KEY, [{ kind: 'text', text: 'old2' }]);
  clearCalls();
  failOnce.add('chat_send');
  sendGate = pauseNextInvoke('chat_send');
  sendP = chat.sendComposer(KEY);
  await sendGate.arrived;
  chat.setDraftSegs(KEY, [{ kind: 'text', text: 'new' }]);
  sendGate.release();
  res = await sendP;
  sendGate.restore();
  const imeRestore = chat.draftRestoreOf(KEY);
  const composedSegs = composerMod.mergeRestoredDraft(imeRestore?.prefix, [{ kind: 'text', text: 'new你' }]);
  chat.setDraftSegs(KEY, composedSegs);
  const imeDraft = chat.draftSegsOf(KEY);
  check(
    'P1-N03-B② IME 组合期间外部返回：组合文本不破坏、恢复前缀不丢',
    res?.failed === 1 &&
      imeRestore?.prefix?.[0]?.text === 'old2' &&
      imeDraft.length === 2 &&
      imeDraft[0].kind === 'text' &&
      imeDraft[0].text === 'old2' &&
      imeDraft[1].kind === 'text' &&
      imeDraft[1].text === 'new你',
    JSON.stringify({ res, imeRestore, imeDraft }),
  );
  chat.setDraftSegs(KEY, []);
  chat.backToList();

  // ── P1-N05：Live 文件进入图片气泡/查看器（即使无常规扩展名），非 Live 保持原样 ──
  check(
    'P1-N05 isImageFileMsg：.jfif/无扩展名 live 文件为图片消息，非 live 普通文件为 false',
    composerMod.isImageFileMsg({ kind: 'file', isDir: false, name: 'photo.jfif', live: true }) === true &&
      composerMod.isImageFileMsg({ kind: 'file', isDir: false, name: 'live-noext', live: true }) === true &&
      composerMod.isImageFileMsg({ kind: 'file', isDir: false, name: 'still.jpg', live: false }) === true &&
      composerMod.isImageFileMsg({ kind: 'file', isDir: false, name: 'report.pdf', live: false }) === false &&
      composerMod.isImageFileMsg({ kind: 'file', isDir: true, name: 'dir.jpg', live: true }) === false &&
      composerMod.isImageFileMsg({ kind: 'text', name: 'text.jpg' }) === false,
    'isImageFileMsg 判据错误',
  );
  chat.openConversation(KEY);
  addResendRecord('pb-live-quote', true, 'live-quote.jfif', 'C:/tmp/live-quote.jfif', null);
  const liveQuoteItem = chat.itemsOf(KEY).find((i) => i.kind === 'file' && i.name === 'live-quote.jfif');
  const quoteSnap = { id: liveQuoteItem?.id ?? 'missing', text: 'live-quote.jfif', fromMe: false, fromName: 'PC-A' };
  check(
    'P1-N05 引用 Live .jfif 文件可显示缩略图（quoteImagePath/quoteImageLive 统一判据）',
    !!liveQuoteItem &&
      chat.quoteImagePath(quoteSnap, chat.itemsOf(KEY)) === 'C:/tmp/live-quote.jfif' &&
      chat.quoteImageLive(quoteSnap, chat.itemsOf(KEY)) === true,
    JSON.stringify({ liveQuoteItem, path: chat.quoteImagePath(quoteSnap, chat.itemsOf(KEY)) }),
  );
  const ImagePreview = (await server.ssrLoadModule('/src/lib/components/ImagePreview.svelte')).default;
  const previewLive = render(ImagePreview, {
    props: { path: 'C:/tmp/live-quote.jfif', label: 'live-quote.jfif', live: true, onopen: () => {} },
  });
  const previewStill = render(ImagePreview, {
    props: { path: 'C:/tmp/plain.pdf', label: 'plain.pdf', live: false, onopen: () => {} },
  });
  check(
    'P1-N05 ImagePreview Live 项渲染可点击的进入查看器入口与 Live 图标标记（非 Live 无图标）',
    previewLive.body.includes('<button') &&
      previewLive.body.includes('点一下看大图') &&
      previewLive.body.includes('ip-live') &&
      previewLive.body.includes('实况照片') &&
      !previewStill.body.includes('ip-live') &&
      previewStill.body.includes('<button'),
    JSON.stringify({ live: previewLive.body.slice(0, 260), still: previewStill.body.slice(0, 260) }),
  );
  const viewerLiveCheck = render(ImageViewer, {
    props: { path: 'C:/tmp/live-noext', name: 'live-noext', live: true, onclose: () => {}, onopenfile: () => {} },
  });
  check(
    'P1-N05 静态主图加载失败时 Live 查看器仍保留「播放实况」入口',
    viewerLiveCheck.body.includes('播放实况'),
    viewerLiveCheck.body.slice(0, 200),
  );
  chat.backToList();
  liveProbeImpl = async (paths) => defaultProbe(paths);
  prepareImpl = async (path) => defaultPrepare(path);

  // ── 六次复核前端修复：混合协议拆批（P0-N01-B 遗留）──
  const LS_PEER = 'ls-peer';
  if (!devicesData.some((d) => d.id === LS_PEER)) {
    devicesData.push({
      id: LS_PEER,
      name: 'Phone-LS',
      ip: '127.0.0.3',
      port: 53317,
      online: true,
      paired: false,
      transport: 'localsend',
      connected: false,
      seen: true,
      relayVia: null,
    });
  }
  await devices.loadDevices();
  const splitIds = fileSendMod.splitTargetIds([
    { id: 'peer-a', transport: 'orbdrop' },
    { id: LS_PEER, transport: 'localsend' },
    { id: 'peer-b', transport: undefined },
  ]);
  check(
    'P0-N01-B 遗留 splitTargetIds 按协议拆分目标 id',
    splitIds.orbIds.join('|') === 'peer-a|peer-b' && splitIds.lsIds.join('|') === LS_PEER,
    JSON.stringify(splitIds),
  );

  chat.setLiveSendEnabled(false);
  liveProbeImpl = async (paths) => defaultProbe(paths);
  prepareImpl = async (path) => defaultPrepare(path);
  rejectPushImpl = null;
  {
    const errors = [];
    const noted = [];
    clearCalls();
    await fileSendMod.sendItemsByProtocol(
      [
        { path: 'C:/tmp/mix-doc.pdf', name: 'mix-doc.pdf', isDir: false, size: 2048 },
        { path: 'C:/tmp/mix-still.jpg', name: 'mix-still.jpg', isDir: false, size: 4 * 1024 * 1024 },
      ],
      {
        orbIds: ['peer-a'],
        lsIds: [LS_PEER],
        chatBatchId: '',
        groupId: '',
        sendLive: false,
        errors,
        note: (...args) => noted.push(args),
      },
    );
    const pushes = calls.filter((c) => c.cmd === 'push_paths');
    const orbDoc = pushes.find(
      (c) => c.args.peerIds?.includes('peer-a') && c.args.paths?.includes('C:/tmp/mix-doc.pdf'),
    );
    const orbStill = pushes.find(
      (c) => c.args.peerIds?.includes('peer-a') && c.args.paths?.includes('C:/tmp/mix-prepared-still.jpg'),
    );
    const lsPush = pushes.find((c) => c.args.peerIds?.includes(LS_PEER));
    check(
      'P0-N01-B 遗留 混合 OrbDrop+LocalSend not_image：OrbDrop 原路径批 staticOnly=true、LocalSend 独立 false',
      orbDoc?.args.staticOnly === true &&
        orbDoc?.args.peerIds?.join('|') === 'peer-a' &&
        orbDoc?.args.live === false &&
        orbStill?.args.staticOnly === false &&
        orbStill?.args.peerIds?.join('|') === 'peer-a' &&
        lsPush?.args.peerIds?.join('|') === LS_PEER &&
        lsPush?.args.paths?.join('|') === 'C:/tmp/mix-doc.pdf|C:/tmp/mix-still.jpg' &&
        lsPush?.args.staticOnly === false &&
        lsPush?.args.live === false &&
        !lsPush.args.paths.includes('C:/tmp/mix-prepared-still.jpg') &&
        errors.length === 0 &&
        noted.some((n) => n[0].join('|') === 'peer-a') &&
        noted.some((n) => n[0].join('|') === LS_PEER),
      JSON.stringify({ pushes, errors, noted }),
    );
  }

  // 混合目标 + 开启实况：Live 原文件只推 OrbDrop，LocalSend 原路径普通批不带 live/staticOnly。
  chat.setLiveSendEnabled(true);
  clearCalls();
  {
    const errors = [];
    await fileSendMod.sendItemsByProtocol(
      [
        { path: 'C:/tmp/mix-live.jpg', name: 'mix-live.jpg', isDir: false, size: 1024 },
        { path: 'C:/tmp/mix-doc2.pdf', name: 'mix-doc2.pdf', isDir: false, size: 2048 },
      ],
      {
        orbIds: ['peer-a'],
        lsIds: [LS_PEER],
        chatBatchId: '',
        groupId: '',
        sendLive: true,
        errors,
        note: () => {},
      },
    );
    const pushes = calls.filter((c) => c.cmd === 'push_paths');
    const orbLive = pushes.find((c) => c.args.peerIds?.includes('peer-a') && c.args.paths?.includes('C:/tmp/mix-live.jpg'));
    const orbDoc = pushes.find((c) => c.args.peerIds?.includes('peer-a') && c.args.paths?.includes('C:/tmp/mix-doc2.pdf'));
    const lsPush = pushes.find((c) => c.args.peerIds?.includes(LS_PEER));
    check(
      'P0-N01-B 遗留 混合目标开启实况：Live 仅推 OrbDrop live=true，LocalSend 不带 live/staticOnly',
      orbLive?.args.live === true &&
        orbLive?.args.staticOnly === false &&
        orbLive?.args.peerIds?.join('|') === 'peer-a' &&
        orbDoc?.args.live === false &&
        orbDoc?.args.staticOnly === false &&
        lsPush?.args.live === false &&
        lsPush?.args.staticOnly === false &&
        lsPush?.args.paths?.join('|') === 'C:/tmp/mix-live.jpg|C:/tmp/mix-doc2.pdf' &&
        !hasCall('live_prepare_static') &&
        errors.length === 0,
      JSON.stringify({ pushes, errors }),
    );
  }

  // 混合目标里 OrbDrop staticOnly 批失败不影响 LocalSend 独立路径，错误仍上报。
  chat.setLiveSendEnabled(false);
  clearCalls();
  rejectPushImpl = (args) => args.staticOnly === true && args.paths?.includes('C:/tmp/mix-fail-doc.pdf');
  {
    const errors = [];
    const noted = [];
    await fileSendMod.sendItemsByProtocol(
      [{ path: 'C:/tmp/mix-fail-doc.pdf', name: 'mix-fail-doc.pdf', isDir: false, size: 2048 }],
      {
        orbIds: ['peer-a'],
        lsIds: [LS_PEER],
        chatBatchId: '',
        groupId: '',
        sendLive: false,
        errors,
        note: (...args) => noted.push(args),
      },
    );
    const lsPush = calls.find((c) => c.cmd === 'push_paths' && c.args.peerIds?.includes(LS_PEER));
    check(
      'P0-N01-B 遗留 混合目标 OrbDrop 失败仍单独发送 LocalSend 并上报错误',
      lsPush?.args.paths?.join('|') === 'C:/tmp/mix-fail-doc.pdf' &&
        lsPush?.args.staticOnly === false &&
        lsPush?.args.live === false &&
        errors.some((e) => e.includes('重试保护拒绝')) &&
        noted.every((n) => n[0].join('|') === LS_PEER),
      JSON.stringify({ calls, errors, noted }),
    );
  }
  rejectPushImpl = null;

  // 移动 sendFilesToConvo 混合目标：OrbDrop 拆批保 staticOnly，LocalSend 只收原路径。
  chat.setLiveSendEnabled(false);
  clearCalls();
  {
    const mixThread = {
      id: 'bc-mix-test',
      key: 'bc:bc-mix-test',
      mode: 'broadcast',
      name: '',
      participants: ['peer-a', LS_PEER],
      createdBy: 'self',
      at: 1,
      unread: 0,
    };
    await mobile.sendFilesToConvo(
      mixThread,
      [
        { path: 'C:/tmp/mob-doc.pdf', name: 'mob-doc.pdf', size: 2048, isDir: false, rename: false, quote: null },
        {
          path: 'C:/tmp/mob-still.jpg',
          name: 'mob-still.jpg',
          size: 4 * 1024 * 1024,
          isDir: false,
          rename: false,
          quote: null,
        },
      ],
      false,
    );
    const pushes = calls.filter((c) => c.cmd === 'push_paths');
    const orbDoc = pushes.find(
      (c) => c.args.peerIds?.includes('peer-a') && c.args.paths?.includes('C:/tmp/mob-doc.pdf'),
    );
    const orbStill = pushes.find(
      (c) => c.args.peerIds?.includes('peer-a') && c.args.paths?.includes('C:/tmp/mob-prepared-still.jpg'),
    );
    const lsPush = pushes.find((c) => c.args.peerIds?.includes(LS_PEER));
    check(
      'P0-N01-B 遗留 移动混合目标：OrbDrop staticOnly=true/暂存图 false，LocalSend 原路径无标记',
      orbDoc?.args.staticOnly === true &&
        orbDoc?.args.peerIds?.join('|') === 'peer-a' &&
        orbStill?.args.staticOnly === false &&
        orbStill?.args.peerIds?.join('|') === 'peer-a' &&
        lsPush?.args.peerIds?.join('|') === LS_PEER &&
        lsPush?.args.paths?.join('|') === 'C:/tmp/mob-doc.pdf|C:/tmp/mob-still.jpg' &&
        lsPush?.args.staticOnly === false &&
        lsPush?.args.live === false,
      JSON.stringify({ pushes }),
    );
  }

  // 重发（桌面 ctxChatResend 共用 helper）混合目标：OrbDrop staticOnly=true、LocalSend 独立 false。
  chat.setLiveSendEnabled(false);
  clearCalls();
  {
    const resendErrors = await fileSendMod.resendFileByProtocol(
      { path: 'C:/tmp/resend-mix.pdf', name: 'resend-mix.pdf', quote: null },
      { path: 'C:/tmp/resend-mix.pdf', name: 'resend-mix.pdf', size: 2048, isDir: false },
      {
        orbIds: ['peer-a'],
        lsIds: [LS_PEER],
        chatBatchId: '',
        groupId: '',
        sendLive: false,
        note: () => {},
      },
    );
    const pushes = calls.filter((c) => c.cmd === 'push_paths');
    const orbPush = pushes.find((c) => c.args.peerIds?.includes('peer-a'));
    const lsPush = pushes.find((c) => c.args.peerIds?.includes(LS_PEER));
    check(
      'P0-N01-B 遗留 重发混合目标：OrbDrop staticOnly=true，LocalSend 独立原路径 false',
      resendErrors === null &&
        orbPush?.args.staticOnly === true &&
        orbPush?.args.peerIds?.join('|') === 'peer-a' &&
        orbPush?.args.live === false &&
        lsPush?.args.staticOnly === false &&
        lsPush?.args.peerIds?.join('|') === LS_PEER &&
        lsPush?.args.live === false &&
        lsPush?.args.paths?.join('|') === 'C:/tmp/resend-mix.pdf',
      JSON.stringify({ pushes, resendErrors }),
    );
  }

  // 重发失败隔离：OrbDrop 探测/准备被拦截时仍独立发送 LocalSend 原路径并上报错误。
  clearCalls();
  liveProbeImpl = async () => [{ state: 'unknown', reason: 'parse_failed' }];
  prepareImpl = async () => {
    throw '无法确认是否为静态图片（parse_failed）';
  };
  {
    const resendErrors = await fileSendMod.resendFileByProtocol(
      { path: 'C:/tmp/resend-mix-unknown.jpg', name: 'resend-mix-unknown.jpg', quote: null },
      { path: 'C:/tmp/resend-mix-unknown.jpg', name: 'resend-mix-unknown.jpg', size: 2048, isDir: false },
      {
        orbIds: ['peer-a'],
        lsIds: [LS_PEER],
        chatBatchId: '',
        groupId: '',
        sendLive: false,
        note: () => {},
      },
    );
    const pushes = calls.filter((c) => c.cmd === 'push_paths');
    const orbPush = pushes.find((c) => c.args.peerIds?.includes('peer-a'));
    const lsPush = pushes.find((c) => c.args.peerIds?.includes(LS_PEER));
    check(
      'P0-N01-B 遗留 重发失败隔离：OrbDrop 被拦截零发送，LocalSend 独立原路径照发并上报错误',
      typeof resendErrors === 'string' &&
        resendErrors.includes('无法确认') &&
        !orbPush &&
        lsPush?.args.peerIds?.join('|') === LS_PEER &&
        lsPush?.args.paths?.join('|') === 'C:/tmp/resend-mix-unknown.jpg' &&
        lsPush?.args.staticOnly === false &&
        lsPush?.args.live === false,
      JSON.stringify({ pushes, resendErrors }),
    );
  }
  liveProbeImpl = async (paths) => defaultProbe(paths);
  prepareImpl = async (path) => defaultPrepare(path);

  // ── P1-NEW-09：拆批重试部分成功后只重试剩余失败项，全部成功才删卡 ──
  {
    chat.setLiveSendEnabled(false);
    liveProbeImpl = async (paths) => defaultProbe(paths);
    prepareImpl = async (path) => defaultPrepare(path);
    rejectPushImpl = null;
    const retryUpdates = [];
    const retryDrops = [];
    const retryErrors = [];
    const retrier = batchRetryMod.createFailedBatchRetrier({
      isLocalSend: (peerId) => peerId === LS_PEER || peerId.startsWith('ls-'),
      onError: (error) => retryErrors.push(error),
      updateBatch: (next) => retryUpdates.push(next),
      dropBatch: (batchId) => retryDrops.push(batchId),
    });
    const retryBatch = {
      batchId: 'pb-retry-partial',
      name: 'x',
      count: 2,
      skipped: 0,
      done: 0,
      waiting: 0,
      failed: 1,
      received: 0,
      total: 1,
      sourcePaths: ['C:/tmp/retry-live.jpg', 'C:/tmp/retry-doc.pdf'],
      sourceNames: ['', ''],
      targets: [
        {
          peerId: 'peer-a',
          target: 'PC-A',
          inviteId: 'inv-retry-1',
          paired: true,
          state: 'rejected',
          received: 0,
          error: '拒绝',
          transport: 'orbdrop',
        },
      ],
    };
    clearCalls();
    rejectPushImpl = (args) => args.staticOnly === true;
    await retrier.retry(retryBatch, false);
    const firstPushes = calls.filter((c) => c.cmd === 'push_paths');
    const stagedPush = firstPushes.find((c) => c.args.paths?.includes('C:/tmp/retry-static.jpg'));
    const protectedPush = firstPushes.find((c) => c.args.paths?.includes('C:/tmp/retry-doc.pdf'));
    check(
      'P1-NEW-09 第一次重试暂存批成功、保护批拒绝后旧卡仅剩保护文件',
      stagedPush?.args.staticOnly === false &&
        stagedPush?.args.live === false &&
        protectedPush?.args.staticOnly === true &&
        retryUpdates.length === 1 &&
        retryUpdates[0].sourcePaths?.join('|') === 'C:/tmp/retry-doc.pdf' &&
        retryUpdates[0].targets.find((t) => t.peerId === 'peer-a')?.state === 'rejected' &&
        retryDrops.length === 0 &&
        retryErrors.some((e) => e.includes('重试保护拒绝')),
      JSON.stringify({ firstPushes, retryUpdates, retryDrops, retryErrors }),
    );
    const remainingBatch = retryUpdates[0];
    clearCalls();
    rejectPushImpl = null;
    const retryPushGate = pauseNextInvoke('push_paths');
    const retryP1 = retrier.retry(remainingBatch, false);
    await retryPushGate.arrived;
    const concurrentRetry = retrier.retry(remainingBatch, false);
    await concurrentRetry;
    retryPushGate.release();
    await retryP1;
    retryPushGate.restore();
    const secondPushes = calls.filter((c) => c.cmd === 'push_paths');
    check(
      'P1-NEW-09 第二次重试只发保护批（无重复暂存批）、并发点击被锁挡住、全部成功后删卡',
      secondPushes.length === 1 &&
        secondPushes[0].args.paths?.join('|') === 'C:/tmp/retry-doc.pdf' &&
        secondPushes[0].args.staticOnly === true &&
        !hasCall('live_prepare_static') &&
        retryDrops.includes('pb-retry-partial'),
      JSON.stringify({ secondPushes, retryDrops, calls }),
    );

    // 混合协议重试：OrbDrop staticOnly 保护、LocalSend 独立原路径。
    clearCalls();
    retryUpdates.length = 0;
    retryDrops.length = 0;
    retryErrors.length = 0;
    const mixedRetryBatch = {
      batchId: 'pb-retry-mixed',
      name: 'x',
      count: 2,
      skipped: 0,
      done: 0,
      waiting: 0,
      failed: 2,
      received: 0,
      total: 1,
      sourcePaths: ['C:/tmp/retry-mix.pdf', 'C:/tmp/retry-mix2.docx'],
      sourceNames: ['', ''],
      targets: [
        {
          peerId: 'peer-a',
          target: 'PC-A',
          inviteId: 'inv-retry-mix-1',
          paired: true,
          state: 'rejected',
          received: 0,
          error: '拒绝',
          transport: 'orbdrop',
        },
        {
          peerId: LS_PEER,
          target: 'Phone-LS',
          inviteId: 'inv-retry-mix-2',
          paired: false,
          state: 'failed',
          received: 0,
          error: '失败',
          transport: 'localsend',
        },
      ],
    };
    await retrier.retry(mixedRetryBatch, false);
    const mixedRetryPushes = calls.filter((c) => c.cmd === 'push_paths');
    const mixedOrbPush = mixedRetryPushes.find((c) => c.args.peerIds?.includes('peer-a'));
    const mixedLsPush = mixedRetryPushes.find((c) => c.args.peerIds?.includes(LS_PEER));
    check(
      'P1-NEW-09 混合协议重试：OrbDrop staticOnly=true、LocalSend 独立 raw 无标记',
      mixedOrbPush?.args.staticOnly === true &&
        mixedOrbPush?.args.peerIds?.join('|') === 'peer-a' &&
        mixedLsPush?.args.staticOnly === false &&
        mixedLsPush?.args.live === false &&
        mixedLsPush?.args.peerIds?.join('|') === LS_PEER &&
        mixedLsPush?.args.paths?.join('|') === 'C:/tmp/retry-mix.pdf|C:/tmp/retry-mix2.docx' &&
        !hasCall('live_prepare_static') &&
        retryDrops.includes('pb-retry-mixed'),
      JSON.stringify({ mixedRetryPushes, retryUpdates, retryDrops, retryErrors }),
    );

    // LocalSend-only 重试：不探测、不 prepare、不带 staticOnly/live。
    clearCalls();
    retryDrops.length = 0;
    retryErrors.length = 0;
    const lsOnlyBatch = {
      batchId: 'pb-retry-ls',
      name: 'x',
      count: 1,
      skipped: 0,
      done: 0,
      waiting: 0,
      failed: 1,
      received: 0,
      total: 1,
      sourcePaths: ['C:/tmp/retry-ls.pdf'],
      sourceNames: [''],
      targets: [
        {
          peerId: LS_PEER,
          target: 'Phone-LS',
          inviteId: 'inv-retry-ls-1',
          paired: false,
          state: 'failed',
          received: 0,
          error: '失败',
          transport: 'localsend',
        },
      ],
    };
    await retrier.retry(lsOnlyBatch, false);
    const lsOnlyPush = calls.find((c) => c.cmd === 'push_paths');
    check(
      'P1-NEW-09 LocalSend-only 重试不探测/不 prepare/不带 staticOnly/live',
      lsOnlyPush?.args.paths?.join('|') === 'C:/tmp/retry-ls.pdf' &&
        lsOnlyPush?.args.staticOnly === false &&
        lsOnlyPush?.args.live === false &&
        !hasCall('live_probe') &&
        !hasCall('live_prepare_static') &&
        retryDrops.includes('pb-retry-ls') &&
        retryErrors.length === 0,
      JSON.stringify({ calls, retryDrops, retryErrors }),
    );
  }

  // ── P1-NEW-06/07/08：IME 组合上下文、认领期恢复延迟、连续 DOM 图片认领 ──
  const fakeDom = installFakeDom();
  try {
    liveProbeImpl = async (paths) => defaultProbe(paths);
    prepareImpl = async (path) => defaultPrepare(path);
    rejectPushImpl = null;

    // P1-NEW-06：A compositionstart → 切 B → 旧 compositionend/input 不污染 B，B 正常绘制。
    chat.setDraftSegs(KEY, [{ kind: 'text', text: 'A-draft' }]);
    chat.setDraftSegs(KEY_B, [{ kind: 'text', text: 'B-existing' }]);
    {
      const el = fakeDom.contentEl();
      let curKey = KEY;
      let curEpoch = 1;
      let composingFlag = false;
      const ctl = composerDraftMod.createComposerDraftController({
        store: {
          versionOf: (key) => chat.draftVersionOf(key),
          segsOf: (key) => chat.draftSegsOf(key),
          restoreOf: (key) => chat.draftRestoreOf(key),
          setSegs: (key, segs) => chat.setDraftSegs(key, segs),
        },
        currentKey: () => curKey,
        currentEl: () => el,
        currentEpoch: () => curEpoch,
        isComposing: (target) =>
          composingFlag || composerMod.composerIsComposing(target.el, target),
        markEmpty: () => {},
        restoreCaret: () => {},
      });
      const targetA = { key: KEY, el, epoch: 1 };
      const started = composerMod.noteComposition(el, true, targetA);
      // 切换会话：旧组合上下文立即失效并重画 B（不被 A 的组合状态延迟）。
      composerMod.resetComposition(el);
      curKey = KEY_B;
      curEpoch = 2;
      composingFlag = false;
      const targetB = { key: KEY_B, el, epoch: 2 };
      let paints = 0;
      composerMod.paintWhenNotComposing(
        el,
        () => {
          paints += 1;
          ctl.paintCurrent();
        },
        targetB,
      );
      const bPaintedImmediately = paints === 1 && el.textContent === 'B-existing';
      // 旧组合尾部事件：旧结局 + 带 A 文本的 input。
      el.textContent = 'A-late';
      const endApplied = composerMod.noteComposition(el, false, targetB);
      const staleInput = composerMod.isStaleCompositionInput(el, targetB);
      if (staleInput) {
        composerMod.paintWhenNotComposing(
          el,
          () => {
            paints += 1;
            ctl.paintCurrent();
          },
          targetB,
        );
      }
      check(
        'P1-NEW-06 切会话后旧组合 end/input 被拒绝，B 草稿/输入保持且立即正常绘制',
        started === true &&
          bPaintedImmediately &&
          endApplied === false &&
          staleInput === true &&
          paints === 2 &&
          el.textContent === 'B-existing' &&
          chat.draftSegsOf(KEY_B)[0]?.kind === 'text' &&
          chat.draftSegsOf(KEY_B)[0]?.text === 'B-existing' &&
          chat.draftSegsOf(KEY)[0]?.text === 'A-draft' &&
          !composerMod.composerIsComposing(el, targetB),
        JSON.stringify({
          started,
          bPaintedImmediately,
          paints,
          text: el.textContent,
          endApplied,
          staleInput,
          raw: { b: chat.draftSegsOf(KEY_B), a: chat.draftSegsOf(KEY) },
        }),
      );
      // 尾部处理后 B 的正常输入仍可同步草稿。
      el.textContent = 'B-new';
      ctl.syncDraft(targetB);
      check(
        'P1-NEW-06 旧尾部消费后 B 正常输入可同步草稿',
        chat.draftSegsOf(KEY_B)[0]?.text === 'B-new',
        JSON.stringify(chat.draftSegsOf(KEY_B)),
      );
      // 旧 input 先于 compositionend 到达也拒绝，end 后清理尾部。
      composerMod.noteComposition(el, true, targetA);
      composerMod.resetComposition(el);
      const staleBeforeEnd = composerMod.isStaleCompositionInput(el, targetB);
      const endAfter = composerMod.noteComposition(el, false, targetB);
      const staleAfterEnd = composerMod.isStaleCompositionInput(el, targetB);
      check(
        'P1-NEW-06 旧 input 先于 compositionend 到达仍被拒绝并在结束后清理尾部',
        staleBeforeEnd === true && endAfter === false && staleAfterEnd === false,
        JSON.stringify({ staleBeforeEnd, endAfter, staleAfterEnd }),
      );
      // 不再依赖固定 120ms 窗口：组合类 InputEvent（无论多久到达）拒绝；新会话普通 input 放行并清尾部。
      composerMod.noteComposition(el, true, targetA);
      composerMod.resetComposition(el);
      const lateComposition = composerMod.isStaleCompositionInput(el, targetB, {
        isComposing: true,
        inputType: 'insertCompositionText',
      });
      const normalB = composerMod.isStaleCompositionInput(el, targetB, {
        isComposing: false,
        inputType: 'insertText',
      });
      check(
        'P1-NEW-06 旧尾部按 InputEvent 判定：组合类 input 拒绝、B 普通 input 放行',
        lateComposition === true && normalB === false,
        JSON.stringify({ lateComposition, normalB }),
      );
      // compositionend 后延迟到达的 insertFromComposition 仍拒绝并在消费后清理。
      composerMod.noteComposition(el, true, targetA);
      composerMod.resetComposition(el);
      composerMod.noteComposition(el, false, targetB);
      const lateEnded = composerMod.isStaleCompositionInput(el, targetB, {
        isComposing: false,
        inputType: 'insertFromComposition',
      });
      const normalAfterEnded = composerMod.isStaleCompositionInput(el, targetB, {
        isComposing: false,
        inputType: 'insertText',
      });
      check(
        'P1-NEW-06 compositionend 后延迟的 insertFromComposition 仍拒绝且之后普通输入放行',
        lateEnded === true && normalAfterEnded === false,
        JSON.stringify({ lateEnded, normalAfterEnded }),
      );
    }
    chat.setDraftSegs(KEY, []);
    chat.setDraftSegs(KEY_B, []);

    // P1-NEW-07：认领图片期间失败恢复延迟；认领完成后先同步 DOM 再合并旧前缀。
    chat.openConversation(KEY);
    chat.setLiveSendEnabled(true);
    chat.setDraftSegs(KEY, [{ kind: 'text', text: 'old' }]);
    clearCalls();
    failOnce.add('chat_send');
    const failSendGate = pauseNextInvoke('chat_send');
    const failSendP = chat.sendComposer(KEY);
    await failSendGate.arrived;
    {
      const el = fakeDom.contentEl();
      const target = { key: KEY, el, epoch: 1 };
      const gate = composerMod.createAdoptionGate();
      const began = gate.begin(target);
      el.appendChild(fakeDom.text('new'));
      const unclaimed = fakeDom.img('data:image/png;base64,AA==');
      el.appendChild(unclaimed);
      const probeGate = pauseNextInvoke('live_probe');
      const adoptP = composerMod.adoptDomImages(
        el,
        () => {},
        () => true,
        { takePendingInput: () => gate.takePendingInput(target) },
      );
      await probeGate.arrived;
      const notedInput = gate.noteInput(target);
      const ctl = composerDraftMod.createComposerDraftController({
        store: {
          versionOf: (key) => chat.draftVersionOf(key),
          segsOf: (key) => chat.draftSegsOf(key),
          restoreOf: (key) => chat.draftRestoreOf(key),
          setSegs: (key, segs) => chat.setDraftSegs(key, segs),
        },
        currentKey: () => KEY,
        currentEl: () => el,
        currentEpoch: () => 1,
        isComposing: () => false,
        isBusy: (t) => gate.isBusy(t),
        markEmpty: () => {},
        restoreCaret: () => {},
      });
      ctl.markApplied(KEY, chat.draftVersionOf(KEY));
      failSendGate.release();
      const failedRes = await failSendP;
      failSendGate.restore();
      const failVer = chat.draftVersionOf(KEY);
      ctl.applyExternalDraft(target, failVer);
      const pendingInfo = ctl.pendingRestoreInfo();
      const storeBeforeFinish = chat.draftSegsOf(KEY);
      const domBeforeFinish = el.textContent;
      const unclaimedBeforeFinish = el.querySelectorAll('img:not([data-path])').length;
      probeGate.release();
      const adopted = await adoptP;
      probeGate.restore();
      gate.end(target);
      ctl.finishAfterWork(target);
      const finalDraft = chat.draftSegsOf(KEY);
      const finalTexts = finalDraft.filter((s) => s.kind === 'text').map((s) => s.text);
      const finalImages = finalDraft.filter((s) => s.kind === 'image');
      const domImages = el.querySelectorAll('img');
      check(
        'P1-NEW-07 认领期间外部失败恢复延迟；完成后 DOM→草稿同步再合并 old，最终保留 old+new+图片路径',
        began === true &&
          notedInput === true &&
          failedRes?.failed === 1 &&
          adopted === true &&
          pendingInfo?.prefix?.[0]?.kind === 'text' &&
          pendingInfo.prefix[0].text === 'old' &&
          storeBeforeFinish.length === 1 &&
          storeBeforeFinish[0].text === 'old' &&
          domBeforeFinish.includes('new') &&
          unclaimedBeforeFinish === 1 &&
          finalTexts.join('|') === 'old|new' &&
          finalImages.length === 1 &&
          finalImages[0].path.length > 0 &&
          domImages.length === 1 &&
          domImages[0].dataset.path === finalImages[0].path &&
          el.textContent === 'oldnew' &&
          ctl.pendingRestoreInfo() === null,
        JSON.stringify({
          began,
          notedInput,
          failedRes,
          adopted,
          pendingPrefix: pendingInfo?.prefix,
          storeBeforeFinish,
          domBeforeFinish,
          unclaimedBeforeFinish,
          finalDraft,
          domText: el.textContent,
          domImages: domImages.map((d) => d.dataset),
        }),
      );
    }
    chat.setDraftSegs(KEY, []);

    // P1-NEW-08：连续插入两张 DOM 图片（第一张认领期间第二张到达）→ 两张都获得有效路径。
    {
      const el = fakeDom.contentEl();
      el.appendChild(fakeDom.text('x'));
      const img1 = fakeDom.img('data:image/png;base64,AA==');
      el.appendChild(img1);
      const target = { key: KEY, el, epoch: 1 };
      const gate = composerMod.createAdoptionGate();
      const began = gate.begin(target);
      const probeGate = pauseNextInvoke('live_probe');
      const adoptP = composerMod.adoptDomImages(
        el,
        () => {},
        () => true,
        { takePendingInput: () => gate.takePendingInput(target) },
      );
      await probeGate.arrived;
      const img2 = fakeDom.img('data:image/jpeg;base64,BB==');
      el.appendChild(img2);
      const noted = gate.noteInput(target);
      probeGate.release();
      const adopted = await adoptP;
      probeGate.restore();
      gate.end(target);
      const segs = composerMod.serializeComposer(el);
      const imgs = segs.filter((s) => s.kind === 'image');
      const unclaimed = el.querySelectorAll('img:not([data-path])');
      check(
        'P1-NEW-08 连续插入两张 DOM 图片循环认领：两路径均非空且互不相同',
        began === true &&
          noted === true &&
          adopted === true &&
          unclaimed.length === 0 &&
          imgs.length === 2 &&
          imgs.every((s) => typeof s.path === 'string' && s.path.length > 0) &&
          imgs[0].path !== imgs[1].path &&
          segs[0]?.kind === 'text' &&
          segs[0].text === 'x',
        JSON.stringify({ began, noted, adopted, segs, unclaimed: unclaimed.length }),
      );

      // 失效目标：不写 DOM 且回收准备阶段产生的 blob URL。
      const createdBefore = createdObjectUrls.length;
      const revokedBefore = revokedObjectUrls.length;
      const badEl = fakeDom.contentEl();
      const badImg = fakeDom.img('data:image/png;base64,AA==');
      badEl.appendChild(badImg);
      let aliveBad = true;
      const badProbe = pauseNextInvoke('live_probe');
      const badP = composerMod.adoptDomImages(badEl, () => {}, () => aliveBad);
      await badProbe.arrived;
      aliveBad = false;
      badProbe.release();
      const badOk = await badP;
      badProbe.restore();
      const created = createdObjectUrls.slice(createdBefore);
      check(
        'P1-NEW-08 认领期间失效目标：不替换/删除 DOM 节点并回收 blob URL',
        badOk === false &&
          badEl.querySelectorAll('img').length === 1 &&
          badEl.childNodes.includes(badImg) &&
          created.length > 0 &&
          created.every((u) => revokedObjectUrls.slice(revokedBefore).includes(u)),
        JSON.stringify({ badOk, nodes: badEl.childNodes.length, created, revoked: revokedObjectUrls.slice(revokedBefore) }),
      );
    }

    // 输入区每张 Live 图片的 LIVE 开关：只有 Live 有芯片容器/按钮，点一下切换该张 sendLive。
    {
      const el = fakeDom.contentEl();
      composerMod.applyComposer(el, [
        { kind: 'image', path: 'C:/tmp/live-a.jpg', url: 'blob:a', name: 'live-a.jpg', size: 100, live: true, liveState: 'live', sendLive: true },
        { kind: 'image', path: 'C:/tmp/live-b.jpg', url: 'blob:b', name: 'live-b.jpg', size: 100, live: true, liveState: 'live', sendLive: false },
        { kind: 'image', path: 'C:/tmp/still-c.jpg', url: 'blob:c', name: 'still-c.jpg', size: 100, liveState: 'still' },
      ]);
      const chips = el.childNodes.filter((c) => c.tagName === 'SPAN' && c.className.includes('cx-chip'));
      const buttons = chips.map((chip) => chip.childNodes.find((c) => c.tagName === 'BUTTON'));
      const before = composerMod.serializeComposer(el).filter((s) => s.kind === 'image');
      const initialClasses = buttons.map((b) => String(b?.className ?? ''));
      const toggled = composerMod.toggleLiveSendChip(buttons[0]);
      const after = composerMod.serializeComposer(el).filter((s) => s.kind === 'image');
      check(
        '每张 Live 芯片独立图标开关：仅 Live 显示 Live 图标按钮，点击只切换该张 sendLive（关闭带斜线）',
        chips.length === 2 &&
          buttons.every((b) => b && String(b.className).includes('cx-live')) &&
          buttons.every((b) => String(b.innerHTML ?? '').includes('<svg') && !String(b.textContent ?? '').includes('LIVE')) &&
          initialClasses[0]?.includes('cx-live') === true &&
          initialClasses[0]?.includes('off') === false &&
          initialClasses[1]?.includes('off') === true &&
          toggled === false &&
          String(buttons[0].className).includes('off') === true &&
          before[0]?.sendLive === true &&
          before[1]?.sendLive === false &&
          before[2]?.liveState === 'still' &&
          before[2]?.sendLive === undefined &&
          after[0]?.sendLive === false &&
          after[1]?.sendLive === false &&
          after[2]?.sendLive === undefined,
        JSON.stringify({ chips: chips.length, initialClasses, buttonClasses: buttons.map((b) => String(b?.className ?? '')), before, after, toggled }),
      );
    }

    // 退格删除图片芯片（Android WebView 的 deleteContentBackward 不删 contenteditable=false 原子节点）。
    {
      const caretRange = (container, offset) => ({
        startContainer: container,
        startOffset: offset,
        endContainer: container,
        endOffset: offset,
        collapsed: true,
        deleteContents() {},
        collapse() {},
        intersectsNode() {
          return false;
        },
      });
      const installSelection = (range) => {
        const prev = globalThis.getSelection;
        let added = null;
        const sel = {
          rangeCount: 1,
          getRangeAt: () => range,
          removeAllRanges() {},
          addRange(r) {
            added = r;
          },
        };
        globalThis.getSelection = () => sel;
        return {
          lastRange: () => added,
          restore: () => {
            globalThis.getSelection = prev;
          },
        };
      };

      // 光标紧跟非实况 <img class="cx-img">：删除并返回已处理。
      {
        const el = fakeDom.contentEl();
        composerMod.applyComposer(el, [
          { kind: 'image', path: 'C:/tmp/del-still.jpg', url: 'blob:del-still', name: 'del-still.jpg', size: 10, liveState: 'still' },
        ]);
        const chip = el.childNodes[0];
        const sel = installSelection(caretRange(el, el.childNodes.length));
        const handled = composerMod.deleteComposerChipBackward(el);
        const added = sel.lastRange();
        sel.restore();
        check(
          '退格删除：光标前是非实况 <img class="cx-img"> → 删除芯片并返回已处理',
          handled === true &&
            chip?.tagName === 'IMG' &&
            String(chip?.className).includes('cx-img') &&
            el.childNodes.length === 0 &&
            added?.startContainer === el &&
            added?.startOffset === 0,
          JSON.stringify({ handled, nodes: el.childNodes.length, tag: chip?.tagName, caret: added && { offset: added.startOffset } }),
        );
      }

      // 光标前是实况 span.cx-chip：整个芯片（含内部 img/按钮）删除。
      {
        const el = fakeDom.contentEl();
        composerMod.applyComposer(el, [
          { kind: 'image', path: 'C:/tmp/del-live.jpg', url: 'blob:del-live', name: 'del-live.jpg', size: 10, live: true, liveState: 'live', sendLive: true },
        ]);
        const chip = el.childNodes[0];
        const sel = installSelection(caretRange(el, el.childNodes.length));
        const handled = composerMod.deleteComposerChipBackward(el);
        const added = sel.lastRange();
        sel.restore();
        check(
          '退格删除：光标前是实况 span.cx-chip → 删除整个芯片',
          handled === true &&
            chip?.tagName === 'SPAN' &&
            chip?.dataset?.cxChip === '1' &&
            el.childNodes.length === 0 &&
            added?.startContainer === el &&
            added?.startOffset === 0,
          JSON.stringify({ handled, nodes: el.childNodes.length, tag: chip?.tagName, caret: added && { offset: added.startOffset } }),
        );
      }

      // 芯片前后有文字：只删芯片，前后文字保留，光标回到前一段文字末尾。
      {
        const el = fakeDom.contentEl();
        composerMod.applyComposer(el, [
          { kind: 'text', text: '前' },
          { kind: 'image', path: 'C:/tmp/del-mid.jpg', url: 'blob:del-mid', name: 'del-mid.jpg', size: 10, liveState: 'still' },
          { kind: 'text', text: '后' },
        ]);
        const before = el.childNodes[0];
        const chip = el.childNodes[1];
        const after = el.childNodes[2];
        const sel = installSelection(caretRange(after, 0));
        const handled = composerMod.deleteComposerChipBackward(el);
        const added = sel.lastRange();
        sel.restore();
        const segs = composerMod.serializeComposer(el);
        check(
          '退格删除：芯片前后有文字时只删芯片，文字保留且光标回到前一段文字末尾',
          handled === true &&
            el.childNodes.length === 2 &&
            el.childNodes[0] === before &&
            el.childNodes[1] === after &&
            !el.childNodes.includes(chip) &&
            segs.length === 1 &&
            segs[0].kind === 'text' &&
            segs[0].text === '前后' &&
            added?.startContainer === before &&
            added?.startOffset === 1,
          JSON.stringify({ handled, nodes: el.childNodes.length, segs, caret: added && { offset: added.startOffset } }),
        );
      }

      // 光标前是普通文字：不拦截（返回 false、芯片保留、不改选区）。
      {
        const el = fakeDom.contentEl();
        composerMod.applyComposer(el, [
          { kind: 'text', text: '你好' },
          { kind: 'image', path: 'C:/tmp/del-keep.jpg', url: 'blob:del-keep', name: 'del-keep.jpg', size: 10, liveState: 'still' },
        ]);
        const textNode = el.childNodes[0];
        const chip = el.childNodes[1];
        const sel = installSelection(caretRange(textNode, 1));
        const handled = composerMod.deleteComposerChipBackward(el);
        const added = sel.lastRange();
        sel.restore();
        check(
          '退格删除：光标前是普通文字时不拦截（返回 false、芯片保留、不改光标）',
          handled === false && el.childNodes.length === 2 && el.childNodes[1] === chip && added === null,
          JSON.stringify({ handled, nodes: el.childNodes.length, added }),
        );
      }

      // 空文本节点夹在光标与芯片之间：跳过空文本节点仍删芯片。
      {
        const el = fakeDom.contentEl();
        composerMod.applyComposer(el, [
          { kind: 'image', path: 'C:/tmp/del-empty.jpg', url: 'blob:del-empty', name: 'del-empty.jpg', size: 10, liveState: 'still' },
        ]);
        const chip = el.childNodes[0];
        el.appendChild(fakeDom.text(''));
        const sel = installSelection(caretRange(el, el.childNodes.length));
        const handled = composerMod.deleteComposerChipBackward(el);
        const added = sel.lastRange();
        sel.restore();
        check(
          '退格删除：光标前夹着空文本节点时跳过它仍删芯片',
          handled === true && !el.childNodes.includes(chip) && added?.startContainer === el && added?.startOffset === 0,
          JSON.stringify({ handled, nodes: el.childNodes.length }),
        );
      }

      // 非折叠选区包含芯片：调用 deleteContents 并移除芯片、把选区收回到起点。
      {
        const el = fakeDom.contentEl();
        composerMod.applyComposer(el, [
          { kind: 'text', text: 'ab' },
          { kind: 'image', path: 'C:/tmp/del-sel.jpg', url: 'blob:del-sel', name: 'del-sel.jpg', size: 10, liveState: 'still' },
          { kind: 'text', text: 'cd' },
        ]);
        const chip = el.childNodes[1];
        let deleted = false;
        const range = {
          startContainer: el,
          startOffset: 0,
          endContainer: el,
          endOffset: 3,
          collapsed: false,
          intersectsNode(node) {
            return node === chip;
          },
          deleteContents() {
            deleted = true;
          },
          collapse() {},
        };
        const sel = installSelection(range);
        const handled = composerMod.deleteComposerChipBackward(el);
        const added = sel.lastRange();
        sel.restore();
        check(
          '退格删除：非折叠选区包含芯片 → deleteContents 后移除芯片并收起选区',
          handled === true && deleted && !el.childNodes.includes(chip) && added === range,
          JSON.stringify({ handled, deleted, nodes: el.childNodes.length }),
        );
      }

      // 块级子元素起始处 (div, 0)：不可越过块边界去删前面的芯片，交给浏览器默认。
      {
        const el = fakeDom.contentEl();
        composerMod.applyComposer(el, [
          { kind: 'image', path: 'C:/tmp/del-block-prev.jpg', url: 'blob:del-block-prev', name: 'del-block-prev.jpg', size: 10, liveState: 'still' },
        ]);
        const prevChip = el.childNodes[0];
        const block = globalThis.document.createElement('div');
        composerMod.applyComposer(block, [{ kind: 'text', text: 'x' }]);
        el.appendChild(block);
        const sel = installSelection(caretRange(block, 0));
        const handled = composerMod.deleteComposerChipBackward(el);
        const added = sel.lastRange();
        sel.restore();
        check(
          '退格删除：光标在块级子元素 (div, 0) → 不越过块边界删前面芯片（返回 false）',
          handled === false &&
            el.childNodes.includes(prevChip) &&
            el.childNodes.includes(block) &&
            added === null,
          JSON.stringify({ handled, nodes: el.childNodes.length, added }),
        );
      }

      // 非折叠选区删除后锚点脱离输入区：setCaretEnd 兜底，不 addRange 无效锚点。
      {
        const el = fakeDom.contentEl();
        composerMod.applyComposer(el, [
          { kind: 'text', text: 'ab' },
          { kind: 'image', path: 'C:/tmp/del-detach.jpg', url: 'blob:del-detach', name: 'del-detach.jpg', size: 10, liveState: 'still' },
          { kind: 'text', text: 'cd' },
        ]);
        const chip = el.childNodes[1];
        const detached = fakeDom.text('gone');
        const range = {
          startContainer: el,
          startOffset: 0,
          endContainer: el,
          endOffset: 3,
          collapsed: false,
          intersectsNode(node) {
            return node === chip;
          },
          deleteContents() {
            this.startContainer = detached;
            this.startOffset = 0;
          },
          collapse() {
            this.collapseCalled = true;
          },
        };
        const sel = installSelection(range);
        const handled = composerMod.deleteComposerChipBackward(el);
        const added = sel.lastRange();
        sel.restore();
        check(
          '退格删除：非折叠选区删除后锚点脱离输入区 → setCaretEnd 兜底且不 addRange 无效锚点',
          handled === true &&
            !el.childNodes.includes(chip) &&
            range.collapseCalled !== true &&
            added !== null &&
            added !== range &&
            added.startContainer === el &&
            added.collapsed === true,
          JSON.stringify({
            handled,
            collapseCalled: range.collapseCalled,
            added: added && { start: added.startContainer === el ? 'el' : 'other', offset: added.startOffset, collapsed: added.collapsed },
          }),
        );
      }

      // 向前删除：光标后紧邻芯片 → 删除芯片并返回已处理，光标落回原处。
      {
        const el = fakeDom.contentEl();
        composerMod.applyComposer(el, [
          { kind: 'text', text: 'ab' },
          { kind: 'image', path: 'C:/tmp/del-fwd.jpg', url: 'blob:del-fwd', name: 'del-fwd.jpg', size: 10, liveState: 'still' },
        ]);
        const textNode = el.childNodes[0];
        const chip = el.childNodes[1];
        const sel = installSelection(caretRange(textNode, 2));
        const handled = composerMod.deleteComposerChipForward(el);
        const added = sel.lastRange();
        sel.restore();
        check(
          '向前删除：光标后是芯片 → 删除芯片并返回已处理，光标落回前文末尾',
          handled === true &&
            !el.childNodes.includes(chip) &&
            el.childNodes.length === 1 &&
            added?.startContainer === textNode &&
            added?.startOffset === 2,
          JSON.stringify({ handled, nodes: el.childNodes.length, caret: added && { offset: added.startOffset } }),
        );
      }
    }

    // 发送链路按每张图片的 sendLive 分流：关闭的走静态准备，开启的原文件 live=true；
    // 显式 sendLive: true 也优先于全局关闭策略。
    chat.setLiveSendEnabled(true);
    chat.setDraftSegs(KEY, [
      { ...seg('C:/tmp/live9-off.jpg', 'live9-off.jpg', 9 * 1024 * 1024, 'live'), sendLive: false },
      { ...seg('C:/tmp/live-on.jpg', 'live-on.jpg', 1024, 'live'), sendLive: true },
    ]);
    clearCalls();
    let mixRes = await chat.sendComposer(KEY);
    const mixPushes = calls.filter((c) => c.cmd === 'push_paths');
    const liveOnPush = mixPushes.find((c) => c.args.paths?.[0] === 'C:/tmp/live-on.jpg');
    const liveOffPush = mixPushes.find((c) => c.args.paths?.[0] === 'C:/tmp/static9-off.jpg');
    check(
      '每张 Live 开关参与发送：关闭项经 prepare 发静态、开启项原文件 live=true',
      mixRes?.failed === 0 &&
        mixRes?.files === 2 &&
        calls.filter((c) => c.cmd === 'live_prepare_static').length === 1 &&
        liveOnPush?.args.live === true &&
        liveOffPush?.args.live === false &&
        liveOffPush?.args.names?.[0] === 'live9-off.jpg',
      JSON.stringify({ mixRes, mixPushes, prepares: calls.filter((c) => c.cmd === 'live_prepare_static') }),
    );
    chat.setLiveSendEnabled(false);
    chat.setDraftSegs(KEY, [{ ...seg('C:/tmp/live-explicit.jpg', 'live-explicit.jpg', 1024, 'live'), sendLive: true }]);
    clearCalls();
    mixRes = await chat.sendComposer(KEY);
    check(
      '每张 Live 开关：显式 sendLive=true 覆盖全局关闭，原文件 live=true 不 prepare',
      mixRes?.failed === 0 &&
        calls.some((c) => c.cmd === 'push_paths' && c.args.live === true && c.args.paths?.[0] === 'C:/tmp/live-explicit.jpg') &&
        !calls.some((c) => c.cmd === 'live_prepare_static'),
      JSON.stringify({ mixRes, calls }),
    );
    chat.setLiveSendEnabled(true);
    prepareImpl = async (path) => defaultPrepare(path);
    chat.setDraftSegs(KEY, []);
    clearCalls();

    // ── vivo 双文件实况：JPG 探测 unknown("unconfirmed_trailer") → 配对合成命中后走现有单文件 Live 管线 ──
    liveProbeImpl = async (paths) =>
      paths.map((p) => (p.includes('vivo-pair') ? { state: 'unknown', reason: 'unconfirmed_trailer' } : defaultProbe([p])[0]));
    materializeImpl = async (path) =>
      path.includes('vivo-pair') ? { path: 'C:/tmp/paste/IMG_vivo-pair-live-abc.jpg', size: 2048 } : null;
    {
      const el = fakeDom.contentEl();
      clearCalls();
      let errors = 0;
      const ok = await composerMod.insertImagePicks(
        el,
        [{ path: 'C:/tmp/vivo-pair.jpg', name: 'IMG_20261231_145412.jpg', size: 1024 }],
        () => { errors += 1; },
      );
      const chip = el.childNodes[0];
      check(
        'vivo 双文件实况：insertImagePicks 命中配对 → 合成路径 + liveState=live + 保留原名与 LIVE 开关',
        ok &&
          errors === 0 &&
          chip?.dataset?.path === 'C:/tmp/paste/IMG_vivo-pair-live-abc.jpg' &&
          chip?.dataset?.name === 'IMG_20261231_145412.jpg' &&
          chip?.dataset?.liveState === 'live' &&
          chip?.dataset?.sendLive === '1' &&
          chip?.dataset?.size === '2048' &&
          chip?.childNodes?.some((c) => c.tagName === 'BUTTON' && String(c.className).includes('cx-live')) === true &&
          calls.some((c) => c.cmd === 'live_probe' && c.args.paths?.[0] === 'C:/tmp/vivo-pair.jpg') &&
          calls.some((c) => c.cmd === 'live_materialize_paired' && c.args.path === 'C:/tmp/vivo-pair.jpg') &&
          calls.some((c) => c.cmd === 'image_thumb_data_url' && c.args.path === 'C:/tmp/paste/IMG_vivo-pair-live-abc.jpg') &&
          !calls.some((c) => c.cmd === 'image_thumb_data_url' && c.args.path === 'C:/tmp/vivo-pair.jpg'),
        JSON.stringify({ ok, errors, dataset: chip?.dataset, calls }),
      );
    }

    // LocalSend 会话输入框：allowPairedLive:false 时完全跳过配对（不发合成路径/容器），
    // 保持原路径与 unknown。
    materializeImpl = async (path) =>
      path.includes('vivo-pair') ? { path: 'C:/tmp/paste/IMG_vivo-pair-live-abc.jpg', size: 2048 } : null;
    liveProbeImpl = async (paths) =>
      paths.map((p) => (p.includes('vivo-pair') ? { state: 'unknown', reason: 'unconfirmed_trailer' } : defaultProbe([p])[0]));
    {
      const el = fakeDom.contentEl();
      clearCalls();
      let errors = 0;
      const ok = await composerMod.insertImagePicks(
        el,
        [{ path: 'C:/tmp/vivo-pair.jpg', name: 'IMG_20261231_145412.jpg', size: 1024 }],
        () => { errors += 1; },
        { allowPairedLive: false },
      );
      const img = el.childNodes[0];
      check(
        'vivo 双文件实况：insertImagePicks allowPairedLive:false 跳过配对，保持原路径/unknown',
        ok &&
          errors === 0 &&
          img?.dataset?.path === 'C:/tmp/vivo-pair.jpg' &&
          img?.dataset?.liveState === 'unknown' &&
          !calls.some((c) => c.cmd === 'live_materialize_paired') &&
          calls.some((c) => c.cmd === 'image_thumb_data_url' && c.args.path === 'C:/tmp/vivo-pair.jpg'),
        JSON.stringify({ ok, errors, dataset: img?.dataset, calls }),
      );
    }

    // 未配对 unknown：保持原路径与 unknown（不误判 live）。
    materializeImpl = async () => null;
    liveProbeImpl = async (paths) => paths.map(() => ({ state: 'unknown', reason: 'unconfirmed_trailer' }));
    {
      const el = fakeDom.contentEl();
      clearCalls();
      const ok = await composerMod.insertImagePicks(
        el,
        [{ path: 'C:/tmp/other-unknown.jpg', name: 'other.jpg', size: 1000 }],
        () => {},
      );
      const img = el.childNodes[0];
      check(
        'vivo 双文件实况：未配对 unknown 保持原路径/unknown',
        ok &&
          img?.dataset?.path === 'C:/tmp/other-unknown.jpg' &&
          img?.dataset?.liveState === 'unknown' &&
          calls.some((c) => c.cmd === 'live_materialize_paired' && c.args.path === 'C:/tmp/other-unknown.jpg'),
        JSON.stringify({ ok, dataset: img?.dataset, calls }),
      );
    }

    // DOM 认领路径（安卓 content:// → resolve_image_uri 暂存）同样调用配对合成。
    materializeImpl = async (path) =>
      String(path).includes('resolved-') ? { path: 'C:/tmp/paste/resolved-live.jpg', size: 3000 } : null;
    liveProbeImpl = async (paths) => paths.map(() => ({ state: 'unknown', reason: 'unconfirmed_trailer' }));
    {
      const el = fakeDom.contentEl();
      const replaced = [];
      let first = true;
      const img = {
        getAttribute(name) {
          return name === 'src' ? 'content://media/external/images/media/42' : null;
        },
        replaceWith(node) {
          replaced.push(node);
        },
        remove() {},
      };
      el.querySelectorAll = () => {
        if (!first) return [];
        first = false;
        return [img];
      };
      clearCalls();
      const ok = await composerMod.adoptDomImages(el, () => {}, () => true);
      const chip = replaced[0];
      check(
        'vivo 双文件实况：DOM 认领（content:// 暂存路径）命中配对 → live 合成路径',
        ok &&
          replaced.length === 1 &&
          chip?.dataset?.path === 'C:/tmp/paste/resolved-live.jpg' &&
          chip?.dataset?.liveState === 'live' &&
          calls.some(
            (c) =>
              c.cmd === 'live_materialize_paired' && String(c.args.path).includes('resolved-'),
          ),
        JSON.stringify({ ok, dataset: chip?.dataset, calls }),
      );
    }

    // DOM 认领路径在 LocalSend 会话（allowPairedLive:false）同样跳过配对。
    {
      const el = fakeDom.contentEl();
      const replaced = [];
      let first = true;
      const img = {
        getAttribute(name) {
          return name === 'src' ? 'content://media/external/images/media/42' : null;
        },
        replaceWith(node) {
          replaced.push(node);
        },
        remove() {},
      };
      el.querySelectorAll = () => {
        if (!first) return [];
        first = false;
        return [img];
      };
      clearCalls();
      const ok = await composerMod.adoptDomImages(el, () => {}, () => true, { allowPairedLive: false });
      const chip = replaced[0];
      check(
        'vivo 双文件实况：adoptDomImages allowPairedLive:false 跳过配对，保持暂存原路径/unknown',
        ok &&
          replaced.length === 1 &&
          String(chip?.dataset?.path ?? '').startsWith('C:/tmp/resolved-') &&
          chip?.dataset?.liveState === 'unknown' &&
          !calls.some((c) => c.cmd === 'live_materialize_paired'),
        JSON.stringify({ ok, dataset: chip?.dataset, calls }),
      );
    }

    // 系统分享入口：探测 unknown → 配对合成命中 → 按合成路径 live=true 发送，保留原显示名。
    materializeImpl = async (path) =>
      String(path).includes('vivo-share-pair')
        ? { path: 'C:/tmp/paste/IMG_vivo-share-pair-live-1.jpg', size: 4096 }
        : null;
    liveProbeImpl = async (paths) =>
      paths.map((p) =>
        p.includes('vivo-share-pair') ? { state: 'unknown', reason: 'unconfirmed_trailer' } : defaultProbe([p])[0],
      );
    chat.setLiveSendEnabled(true);
    clearCalls();
    {
      const sharedRes = await mobile.sendSharedToDevice('peer-a', [
        {
          path: 'C:/tmp/vivo-share-pair.jpg',
          name: 'IMG_20261231_145412.jpg',
          size: 1024,
          mime: 'image/jpeg',
          isDir: false,
          skipped: 0,
        },
      ]);
      const push = calls.find((c) => c.cmd === 'push_paths');
      const item = chat
        .itemsOf(chat.deviceKey('peer-a'))
        .find((i) => i.kind === 'file' && i.path === 'C:/tmp/paste/IMG_vivo-share-pair-live-1.jpg');
      check(
        'vivo 双文件实况：系统分享入口未知图命中配对 → 合成路径 live=true 且保留原名',
        sharedRes.files === 1 &&
          sharedRes.failed === 0 &&
          calls.some((c) => c.cmd === 'live_probe' && c.args.paths?.[0] === 'C:/tmp/vivo-share-pair.jpg') &&
          calls.some((c) => c.cmd === 'live_materialize_paired' && c.args.path === 'C:/tmp/vivo-share-pair.jpg') &&
          push?.args.paths?.[0] === 'C:/tmp/paste/IMG_vivo-share-pair-live-1.jpg' &&
          push?.args.live === true &&
          push?.args.names?.[0] === 'IMG_20261231_145412.jpg' &&
          item?.name === 'IMG_20261231_145412.jpg' &&
          item?.live === true,
        JSON.stringify({ sharedRes, push, item, calls }),
      );
    }

    // 文件发送入口（桌面选文件/拖入共用 sendItemsByProtocol）：OrbDrop 命中合成，LocalSend 仍收原路径。
    materializeImpl = async (path) =>
      String(path).includes('vivo-file-pair')
        ? { path: 'C:/tmp/paste/IMG_vivo-file-pair-live-2.jpg', size: 8192 }
        : null;
    liveProbeImpl = async (paths) =>
      paths.map((p) =>
        p.includes('vivo-file-pair') ? { state: 'unknown', reason: 'unconfirmed_trailer' } : defaultProbe([p])[0],
      );
    {
      const errors = [];
      const noted = [];
      clearCalls();
      await fileSendMod.sendItemsByProtocol(
        [{ path: 'C:/tmp/vivo-file-pair.jpg', name: 'IMG_file.jpg', isDir: false, size: 1024 }],
        {
          orbIds: ['peer-a'],
          lsIds: [LS_PEER],
          chatBatchId: '',
          groupId: '',
          sendLive: true,
          errors,
          note: (...args) => noted.push(args),
        },
      );
      const pushes = calls.filter((c) => c.cmd === 'push_paths');
      const orbPush = pushes.find((c) => c.args.peerIds?.includes('peer-a'));
      const lsPush = pushes.find((c) => c.args.peerIds?.includes(LS_PEER));
      const notedItem = noted[0]?.[1]?.[0];
      check(
        'vivo 双文件实况：文件发送入口命中配对 → OrbDrop 合成路径 live=true，LocalSend 原路径不变',
        errors.length === 0 &&
          calls.some((c) => c.cmd === 'live_materialize_paired' && c.args.path === 'C:/tmp/vivo-file-pair.jpg') &&
          orbPush?.args.paths?.[0] === 'C:/tmp/paste/IMG_vivo-file-pair-live-2.jpg' &&
          orbPush?.args.live === true &&
          orbPush?.args.names?.[0] === 'IMG_file.jpg' &&
          notedItem?.path === 'C:/tmp/paste/IMG_vivo-file-pair-live-2.jpg' &&
          notedItem?.name === 'IMG_file.jpg' &&
          notedItem?.size === 8192 &&
          lsPush?.args.paths?.[0] === 'C:/tmp/vivo-file-pair.jpg' &&
          lsPush?.args.live === false &&
          lsPush?.args.staticOnly === false,
        JSON.stringify({ errors, pushes, noted }),
      );
    }

    // 移动文件选择入口 sendFilesToConvo：命中配对后合成路径、live=true、保留原名。
    clearCalls();
    {
      const thread = {
        id: 'bc-vivo-pair',
        key: 'bc:bc-vivo-pair',
        mode: 'broadcast',
        name: '',
        participants: ['peer-a'],
        createdBy: 'self',
        at: 1,
        unread: 0,
      };
      await mobile.sendFilesToConvo(
        thread,
        [{ path: 'C:/tmp/vivo-file-pair.jpg', name: 'IMG_file.jpg', size: 1024, isDir: false, rename: false, quote: null }],
        true,
      );
      const push = calls.find((c) => c.cmd === 'push_paths');
      check(
        'vivo 双文件实况：sendFilesToConvo 命中配对 → 合成路径 live=true 且保留原名',
        push?.args.paths?.[0] === 'C:/tmp/paste/IMG_vivo-file-pair-live-2.jpg' &&
          push?.args.live === true &&
          push?.args.names?.[0] === 'IMG_file.jpg' &&
          calls.some((c) => c.cmd === 'live_materialize_paired' && c.args.path === 'C:/tmp/vivo-file-pair.jpg'),
        JSON.stringify({ push, calls }),
      );
    }

    // 未配对：文件发送入口保持原路径与 unknown 语义（开启实况普通文件发送，命中失败不改变行为）。
    materializeImpl = async () => null;
    liveProbeImpl = async (paths) => paths.map(() => ({ state: 'unknown', reason: 'unconfirmed_trailer' }));
    {
      const errors = [];
      clearCalls();
      await fileSendMod.sendItemsByProtocol(
        [{ path: 'C:/tmp/vivo-nopair.jpg', name: 'vivo-nopair.jpg', isDir: false, size: 1024 }],
        {
          orbIds: ['peer-a'],
          lsIds: [],
          chatBatchId: '',
          groupId: '',
          sendLive: true,
          errors,
          note: () => {},
        },
      );
      const push = calls.find((c) => c.cmd === 'push_paths');
      check(
        'vivo 双文件实况：未配对 unknown 保持原路径发送（live=false，不合成）',
        errors.length === 0 &&
          calls.some((c) => c.cmd === 'live_materialize_paired' && c.args.path === 'C:/tmp/vivo-nopair.jpg') &&
          push?.args.paths?.[0] === 'C:/tmp/vivo-nopair.jpg' &&
          push?.args.live === false &&
          push?.args.staticOnly === false,
        JSON.stringify({ errors, push, calls }),
      );
    }

    // 粘贴字节路径 stageBlob：`save_pasted_image` 落盘用随机新名，没有兄弟 MP4 可配对；
    // 即使探测 unknown 也保持 unknown，不调用 live_materialize_paired、不误判为 live。
    materializeImpl = async (path) =>
      String(path).startsWith('C:/tmp/pasted-') ? { path: 'C:/tmp/paste/pasted-live.jpg', size: 1500 } : null;
    liveProbeImpl = async (paths) => paths.map(() => ({ state: 'unknown', reason: 'unconfirmed_trailer' }));
    {
      const el = fakeDom.contentEl();
      clearCalls();
      const blob = new Blob([new Uint8Array([1, 2, 3])], { type: 'image/png' });
      const ok = await composerMod.insertImages(el, [blob], () => {});
      const chip = el.childNodes[0];
      check(
        'vivo 双文件实况：粘贴字节（stageBlob）无兄弟 MP4 保持 unknown，不调用配对合成',
        ok &&
          String(chip?.dataset?.path ?? '').startsWith('C:/tmp/pasted-') &&
          chip?.dataset?.path !== 'C:/tmp/paste/pasted-live.jpg' &&
          chip?.dataset?.liveState === 'unknown' &&
          !calls.some((c) => c.cmd === 'live_materialize_paired'),
        JSON.stringify({ ok, dataset: chip?.dataset, calls }),
      );
    }

    // data: 图片分支同样经随机新名落盘、无兄弟 MP4 → 保持 unknown，不调用配对合成。
    {
      const el = fakeDom.contentEl();
      const img = fakeDom.img('data:image/png;base64,AA==');
      el.appendChild(img);
      clearCalls();
      const ok = await composerMod.adoptDomImages(el, () => {}, () => true);
      const chip = el.childNodes[0];
      check(
        'vivo 双文件实况：data: 图片无兄弟 MP4 保持 unknown，不调用配对合成',
        ok &&
          String(chip?.dataset?.path ?? '').startsWith('C:/tmp/pasted-') &&
          chip?.dataset?.path !== 'C:/tmp/paste/pasted-live.jpg' &&
          chip?.dataset?.liveState === 'unknown' &&
          !calls.some((c) => c.cmd === 'live_materialize_paired'),
        JSON.stringify({ ok, dataset: chip?.dataset, calls }),
      );
    }
    materializeImpl = async () => null;
    liveProbeImpl = async (paths) => defaultProbe(paths);
    clearCalls();
    chat.backToList();
  } finally {
    fakeDom.uninstall();
  }
} finally {
  await server.close();
}

if (failures) {
  console.error(`\n${failures} 项失败`);
  process.exit(1);
}
console.log('\n全部通过');
