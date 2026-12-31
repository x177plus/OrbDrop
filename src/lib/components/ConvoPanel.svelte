<script lang="ts">
  import * as chat from '$lib/stores/chat.svelte';
  import Icon from '$lib/components/Icon.svelte';
  import FileIcon from '$lib/components/FileIcon.svelte';
  import type { ChatItem } from '$lib/stores/chat.svelte';
  import type { StickerItem, StickerPreviewItem, StickerResult } from '$lib/types';
  import { getDevices, deviceById, deviceInteractionChip, deviceRemarkOf, peerShortName } from '$lib/stores/devices.svelte';
  import { getSettings } from '$lib/stores/settings.svelte';
  import { fileManagerLabel, pasteShortcut } from '$lib/stores/platform.svelte';
  import { undeliverableText, type DragOutSource, type PendingGroup, type Undeliverable } from '$lib/types';
  import { dragOut } from '$lib/dragOut';
  import {
    adoptDomImages,
    captureCaret,
    composerIsComposing,
    composerTargetAlive,
    createAdoptionGate,
    deleteComposerChipBackward,
    deleteComposerChipForward,
    type ComposerTarget,
    type CompositionInputLike,
    IMAGE_EXTENSIONS,
    imageFiles,
    insertImagePicks,
    insertImages,
    isImageFileMsg,
    isStaleCompositionInput,
    noteComposition,
    paintWhenNotComposing,
    resetComposition,
    restoreCaret,
    setCaretEnd,
    toggleLiveSendChip,
  } from '$lib/composer';
  import { createComposerDraftController } from '$lib/composerDraft';
  import { pathPicks } from '$lib/api';
  import { open as openDialog } from '@tauri-apps/plugin-dialog';
  import ImagePreview from '$lib/components/ImagePreview.svelte';
  import ImageViewer from '$lib/components/ImageViewer.svelte';
  import EmptyState from '$lib/components/EmptyState.svelte';
  import GroupInviteCard from '$lib/components/GroupInviteCard.svelte';
  import { centerInScroller, resolveJumpPin, unreadDividerInView } from '$lib/scroll';
  import TransferRing from '$lib/components/TransferRing.svelte';
  import StickerTray from '$lib/components/StickerTray.svelte';
  import StickerStrip from '$lib/components/StickerStrip.svelte';
  import StickerPreview from '$lib/components/StickerPreview.svelte';
  import * as stickers from '$lib/stores/stickers.svelte';
  import { t } from '$lib/i18n.svelte';
  import { listen } from '@tauri-apps/api/event';
  import { onMount, tick, untrack } from 'svelte';
  import { CHAT_PAGE_SIZE } from '$lib/listPage';

  /**
   * 会话浮层（原型 `.convo-pop`）：会话详情视图。
   *
   * 这里**只管画**：三种会话的记录都在后端（`stores/chat` 拿着那份快照），"谁在跟你说话"在
   * 群聊里看消息自己的 `fromName`（颜色按**设备 id** 哈希，见 `chat.speakerIndex`），其余看
   * 设备表。需要 App 出面的事（开文件选择框、右键菜单）都走回调 —— 会话是面板里的一个视图，
   * 不是第二个 App。
   *
   * 三种身份（一对一 / 单向群发 / 共享群聊）：详情头部的模式条、收件人栏、输入区都跟着
   * `thread.mode` 走（原型的三张身份）。
   */
  let {
    pickedId,
    dropHot,
    embedded = false,
    onToast,
    onSendFiles,
    onAcceptInvite,
    onRejectInvite,
    onToggleReceivePause,
    onStopSend,
    onMessageCtx,
    onOpenFile,
  }: {
    /** 桌面统一面板里作为一整页挂载，而不是左下角浮层。 */
    embedded?: boolean;
    /** 右键菜单正指着的那条消息（高亮它，菜单收掉就清空）。 */
    pickedId: string | null;
    /** 拖进来的文件正落在这块浮层上（F-111）：描一圈主色 + 一句"松手会发生什么"。 */
    dropHot: boolean;
    onToast: (msg: string) => void;
    /** 「＋」菜单里的「文件与文件夹」：给这条会话的每台选文件发过去（App 开选择框，走推送那条路）。 */
    onSendFiles: () => void;
    onAcceptInvite: (inviteId: string) => void;
    onRejectInvite: (inviteId: string) => void;
    /** 右侧圆环：接收中 ↔ 已暂停（与安卓同一套 `set_push_receive_paused`）。 */
    onToggleReceivePause: (inviteId: string, name: string) => void;
    /** 自己发出去的文件气泡右侧那颗停止：取消这条推送（逐台复制件只撤这一台）。 */
    onStopSend: (item: ChatItem & { kind: 'file' }) => void;
    /** 消息右键：坐标 + 这一条要复制的内容（整条 / 选中的那段）。 */
    onMessageCtx: (x: number, y: number, id: string, full: string, sel: string) => void;
    /** 点了一条**文件**消息（自己发的 / 对端推来且已收完的）：App 拿系统默认程序打开它。 */
    onOpenFile: (item: ChatItem) => void;
  } = $props();

  const open = $derived(chat.isChatOpen());
  /** 「每次选择位置」：接收一张需要同意的卡片时会先弹目录选择框（App 那边执行），文案跟着说清。 */
  const askEachTime = $derived(getSettings()?.downloadMode === 'AskEachTime');
  const thread = $derived(chat.activeThread());
  const devices = $derived(getDevices());
  /**
   * 这条会话里**能推**的那几台：与 `App.requestPushMany` 用同一条判据 —— OrbDrop 设备
   * 离线也能推（先排队等上线，源变即取消），LocalSend 仍要求在线。
   * 「＋」菜单里的文件项靠它决定是否置灰；图片项永远可用 —— 它只是进草稿，不发网络。
   */
  const liveTargets = $derived(
    thread
      ? devices.filter(
          (d) => (d.online || d.transport !== 'localsend') && thread.participants.includes(d.id),
        )
      : [],
  );
  const items = $derived<ChatItem[]>(thread ? chat.itemsOf(thread.key) : []);
  const unreadMark = $derived(chat.unreadMarkOf());
  const canJumpUnread = $derived(!!unreadMark && items.some((item) => item.id === unreadMark.id));
  /**
   * 打开会话落底后量过：第一条未读分隔线已经完整落在聊天记录视口内（消息不多、一屏放得下）
   * 时不显示「跳到第一条未读」。只在打开/换会话并落底时量一次，不随滚动来回切换整行高度。
   */
  let unreadInView = $state(false);
  const showUnreadJump = $derived(canJumpUnread && !unreadInView);
  /**
   * 会话记录默认只画最近一段（消息最多可达 500+ 文件消息）：几千个气泡连同图片缩略图、
   * 回执/引用/事件一次性挂进 DOM，打开会话会明显卡。`startIndex` 是当前可见窗口的起点，
   * 向上翻到顶或点「显示更早的消息」时每次再往前展开 `CHAT_PAGE_SIZE` 条。
   */
  // 真正窗口化：只挂当前一段（最多 2 页 = 240 条）。向上/向下滚到边缘时换窗，
  // 换窗后用可见锚点补滚动位置，画面不跳。
  const CHAT_RENDER_MAX = CHAT_PAGE_SIZE * 2;
  let windowStart = $state(0);
  let windowEnd = $state(0);
  let windowThreadKey = '';
  let windowHadItems = false;
  let loadingEarlier = false;
  const visibleStart = $derived(
    items.length === 0 ? 0 : Math.max(0, Math.min(windowStart, items.length - 1)),
  );
  const visibleEnd = $derived(Math.max(visibleStart, Math.min(windowEnd, items.length)));
  const visibleItems = $derived(items.slice(visibleStart, visibleEnd));
  const hasEarlier = $derived(visibleStart > 0);
  const hasLater = $derived(visibleEnd < items.length);

  /** 默认只挂最近一页（未读分隔线若更早，由顶部「跳到第一条未读」按需展开窗口）。 */
  function defaultRange(list: ChatItem[]): [number, number] {
    const end = list.length;
    return [Math.max(0, end - CHAT_PAGE_SIZE), end];
  }
  /** 输入区里有没有值得发的东西（文字或图，见 `lib/composer.ts`）。 */
  const canSend = $derived(thread ? chat.draftHasContent(thread.key) : false);
  /** 输入区上方那条引用预览（按会话存，切会话跟着换）。 */
  const draftQuote = $derived(thread ? chat.quoteDraftOf(thread.key) : null);
  /** 最后一条的 id：新消息进来就跳到底（按 id 而不是长度，编辑/替换也算变化）。 */
  const tail = $derived(items.length ? items[items.length - 1].id : '');
  /** 上一次因为"刚选了一条引用"而把焦点送回输入框的那一份（防同一份重复抢焦点）。 */
  let focusedQuote = '';
  /** 会话键的字符串值：`thread` 每次都是新对象，直接依赖它会让吸底跟着每次快照重跑。 */
  const threadKey = $derived(thread?.key ?? '');

  // 换会话（或首帧快照刚到）时把可见窗口落到最近一段；默认落底并标已读，未读分隔线保留，
  // 需要时由顶部「跳到第一条未读」展开旧的窗口。必须在 DOM 更新前决定窗口，吸底才看得到最新消息。
  $effect.pre(() => {
    const key = threadKey;
    const list = items;
    if (!key) {
      windowThreadKey = '';
      windowHadItems = false;
      windowStart = 0;
      windowEnd = 0;
      return;
    }
    if (windowThreadKey !== key) {
      windowThreadKey = key;
      windowHadItems = list.length > 0;
      [windowStart, windowEnd] = defaultRange(list);
      return;
    }
    if (!windowHadItems && list.length > 0) {
      windowHadItems = true;
      [windowStart, windowEnd] = defaultRange(list);
    }
  });
  /**
   * 这个群里**明确拒绝加入**的那些成员（后端 `Group::declined`）：收件人那一排把它们染红，
   * 消息那行小字也改口说「已拒绝加入」。不是群 = 空表。
   */
  const declinedIds = $derived(thread?.mode === 'group' ? chat.groupDeclinedIds(thread.id) : []);
  /**
   * 一对一那条会话对着哪台设备（群发/群聊是空串）。
   *
   * 一对一那一屏里，"这条到没到"只说**这一台**：群发过去的副本同样躺在这条会话里
   * （群发是每台各存一份），但"几台送到了"是群发那条视图的事（`deliveryText` / `fileStatusText`）。
   */
  const directPeer = $derived(thread?.mode === 'direct' ? thread.participants[0] : '');
  /**
   * 一对一那条会话对着哪套协议（群发/群聊恒为 OrbDrop）。
   *
   * LocalSend 设备只走 `dev:<id>` 的一对一会话：输入区与 OrbDrop 共用（文字/图片按顺序
   * 发成多条 LocalSend 消息），普通文件仍走「＋」的 LocalSend 文件传输；群相关入口要按它藏掉。
   * 设备表里找不到那台时按 OrbDrop 画（老会话、设备刚被移除）。
   */
  const threadTransport = $derived(
    thread?.mode === 'direct'
      ? deviceById(thread.participants[0])?.transport ??
        // LocalSend 设备表是临时观察值：重启后那台不在线时行会消失，但会话还在。
        // `ls-` 是 LocalSend 身份的唯一前缀（见后端 `id_for_fingerprint`），用它兜底。
        (thread.participants[0]?.startsWith('ls-') ? 'localsend' : 'orbdrop')
      : 'orbdrop',
  );
  const localSendThread = $derived(threadTransport === 'localsend');

  /**
   * 这条群聊**已知缺**几条（后端算好，见 `ChatGroup.missing`）：> 0 就在消息流头顶如实说一句。
   * 只认本地已知的那个群（`groupOf`）：这条键指向的群要是已经不在了，就没得可缺。
   */
  const missing = $derived(thread?.mode === 'group' ? (chat.groupOf(thread.id)?.missing ?? 0) : 0);

  let logEl = $state<HTMLDivElement | null>(null);
  /** 上翻历史期间收到的入站消息数量（“回到最新消息”按钮上的数字）。 */
  let unseen = $state(0);
  let trackedThread = '';
  let trackedTail = '';
  let pinnedThread = '';
  let inputEl = $state<HTMLDivElement | null>(null);
  /** 输入区代际：会话切换 / 浮层重开 / 元素更换时递增，旧发送回调与旧输入事件不得碰新会话 DOM。 */
  let composerEpoch = 0;
  /** 输入行右侧那颗「＋」展开的发送方式菜单。 */
  let attachOpen = $state(false);
  /** 「表情」底板（收藏 + 添加 + 管理）是否开着；它与「＋」菜单互斥。 */
  let stickerPanelOpen = $state(false);
  /** 输入法组合中：组合期间不查表情，避免把拼音当 query。 */
  let composing = $state(false);
  /** 设置里的「联网补足」（默认关）：只控制斗图啦，本地 ChineseBQB 始终查。 */
  const stickerNetworkOn = $derived(!!getSettings()?.stickerSuggestEnabled);
  /** 输入框里此刻有没有联想用的文字（让结果条能在"无结果"时也露一句）。 */
  let stickerTextActive = $state(false);
  const stickerBqbPreparing = $derived(stickers.isBqbPreparing());
  const stickerFavorites = $derived(stickers.getFavorites());
  const stickerFavoritesLoading = $derived(stickers.favoritesAreLoading());
  const stickerFavoritesError = $derived(stickers.favoritesErrorText());
  const stickerSuggestions = $derived(stickers.getSuggestions());
  const stickerSuggestionRev = $derived(stickers.suggestionsRevision());
  const stickerSearching = $derived(stickers.isSearching());
  const stickerSearchError = $derived(stickers.suggestionError());
  /** 大图预览：hover 是临时层（不带遮罩），长按是 modal。 */
  let stickerPreview = $state<{
    items: StickerPreviewItem[];
    index: number;
    modal: boolean;
  } | null>(null);
  /** 按 Esc 收起菜单后，焦点回到那颗「＋」。 */
  let plusBtn = $state<HTMLButtonElement | null>(null);
  /** 打开菜单那一刻输入区里的光标/选区（「图片」选完按原位置插）。不参与渲染。 */
  let savedAttachRange: Range | null = null;
  /** 正开着大图的那条（点缩略图进去，见 `ImageViewer`；`null` = 没开）。 */
  let viewing = $state<ChatItem | null>(null);
  /** 刚点引用块跳过去的那条（闪一下，告诉用户"就是这一条"；`''` = 没在闪）。 */
  let jumpId = $state('');
  let jumpTimer: ReturnType<typeof setTimeout> | undefined;
  /** 已经消费过的「查找聊天记录」跳转请求序号（防同一次请求被重复执行）。 */
  let handledJumpSerial = 0;
  /** 跳转滚动序号：旧的平滑滚动收尾不能覆盖新一次跳转的吸底状态。 */
  let jumpScrollSeq = 0;

  /**
   * 正在认领浏览器塞进输入区的图（见 `composer.adoptDomImages`）：认领会改 DOM、而改 DOM 又会
   * 走进来的那次 `input`，用这个闸门挡住重入。闸门按「会话键 + 输入元素 + 代际」绑定，
   * 跨会话并发 `input` 互不阻塞（A 认领中切到 B，B 的输入照常同步草稿）。
   */
  const adoptGate = createAdoptionGate();
  const draftCtl = createComposerDraftController({
    store: {
      versionOf: (key) => chat.draftVersionOf(key),
      segsOf: (key) => chat.draftSegsOf(key),
      restoreOf: (key) => chat.draftRestoreOf(key),
      setSegs: (key, segs) => chat.setDraftSegs(key, segs),
    },
    currentKey: () => threadKey,
    currentEl: () => inputEl,
    currentEpoch: () => composerEpoch,
    isComposing: (target) => composing || composerIsComposing(target.el, target),
    isBusy: (target) => adoptGate.isBusy(target),
    markEmpty: () => markEmpty(),
    restoreCaret: (el) => restoreComposerCaret(el),
  });

  /**
   * 用户此刻是不是贴着底（阈值 2px 给像素取整留余量）。
   *
   * 图片缩略图要等 `ImagePreview` 把 `<img>` 挂上才有最终高度 —— 那一下晚于吸底；
   * 只有当时确实在底部才跟着再贴一次，翻上去看历史时不许被拽走。
   */
  let pinned = $state(true);
  /**
   * 上一次滚动时的 `scrollTop` / `scrollHeight`（非响应式）：用来区分用户上翻与图片加载
   * 引起的滚动锚定。图片占位换成真图时高度会变，同时可能带得 `scrollTop` 也变小；
   * 只看 `scrollTop` 会把这种布局回调误判成用户上翻，之后图片加载完不再补吸底，
   * 打开图片多的会话就停在离底部差一截的位置。高度同时变过 = 不是用户滚动。
   */
  let lastScrollTop = 0;
  let lastScrollHeight = 0;

  function rememberScroll(el: HTMLElement): void {
    lastScrollTop = el.scrollTop;
    lastScrollHeight = el.scrollHeight;
  }

  /** 滚到最底下。 */
  function pinBottom(): void {
    if (!open || !logEl) return;
    logEl.scrollTop = logEl.scrollHeight;
    rememberScroll(logEl);
    pinned = true;
  }

  /** 打开 / 换会话落底后量一次：第一条未读分隔线已在屏幕范围内就不必再摆跳转入口。 */
  function measureUnreadInView(): void {
    if (!open || !logEl || !unreadMark) {
      unreadInView = false;
      return;
    }
    unreadInView = unreadDividerInView(logEl);
  }

  /**
   * 跳转定位收尾：按实际滚动位置重算吸底状态。
   *
   * 短会话或目标本来就在当前滚动位置时 `scrollTo` 是零位移，浏览器不保证派发 `scroll`；
   * 平滑滚动结束也不保证再来一次事件 —— 不能等 `onLogScroll` 纠正，否则 `pinned` 会卡在
   * false（错误显示「回到最新消息」，新消息也不再自动扩展加载）。
   */
  function settlePinnedAfterJump(el: HTMLElement): void {
    if (!open || logEl !== el) return;
    rememberScroll(el);
    const next = resolveJumpPin(el.scrollHeight - el.clientHeight - el.scrollTop <= 2, hasLater);
    pinned = next.pinned;
    if (next.loadLater) void loadLater();
    else if (next.clearUnseen) unseen = 0;
  }

  /** 顶部入口：只滚到第一条未读分隔线；分隔线/未读标记保留，默认打开仍落底。 */
  async function jumpToFirstUnread(): Promise<void> {
    const mark = unreadMark;
    const el = logEl;
    if (!mark || !el) return;
    const idx = items.findIndex((item) => item.id === mark.id);
    if (idx < 0) return;
    pinned = false;
    if (idx < visibleStart || idx >= visibleEnd) {
      const start = Math.max(0, Math.min(idx - 20, items.length - CHAT_RENDER_MAX));
      const end = Math.min(items.length, Math.max(start + CHAT_RENDER_MAX, idx + 1));
      windowStart = start;
      windowEnd = end;
      await tick();
    }
    const scroller = logEl;
    if (!scroller) return;
    const node = scroller.querySelector<HTMLElement>('.chat-unread');
    if (!node) return;
    const top = node.getBoundingClientRect().top - scroller.getBoundingClientRect().top + scroller.scrollTop;
    const max = scroller.scrollHeight - scroller.clientHeight;
    // 留出顶部粘性日期条的高度，避免未读分隔线滚到它下面被盖住（日期条是 sticky 的）。
    const day = scroller.querySelector<HTMLElement>('.chat-day');
    const pad = (day ? day.getBoundingClientRect().height : 0) + 10;
    scroller.scrollTop = Math.min(max, Math.max(0, top - pad));
    // 不能直接按「距当前窗口底部 <= 2px」判吸底：未读恰在窗口末端时后面还有未挂载消息
    //（hasLater），统一交给 settlePinnedAfterJump 按完整时间线判定，避免被吸底 effect 拉回最新。
    settlePinnedAfterJump(scroller);
  }

  /**
   * 向上加载一段更早的消息。数据已经在 `items` 里，只是还没挂进 DOM；挂完把滚动位置
   * 按新增高度补回去，画面停在原来那一条，不会因为顶部突然多出一批内容而跳走。
   */
  function visibleAnchor(el: HTMLElement): { id: string; offset: number } | null {
    const top = el.getBoundingClientRect().top;
    for (const node of el.querySelectorAll<HTMLElement>('[data-id]')) {
      const id = node.dataset.id;
      if (!id) continue;
      const r = node.getBoundingClientRect();
      if (r.bottom > top + 1) return { id, offset: r.top - top };
    }
    return null;
  }

  async function applyWindow(nextStart: number, nextEnd: number): Promise<void> {
    const el = logEl;
    const anchor = el ? visibleAnchor(el) : null;
    windowStart = Math.max(0, nextStart);
    windowEnd = Math.max(windowStart, nextEnd);
    await tick();
    if (!el || logEl !== el) return;
    if (anchor) {
      const node = [...el.querySelectorAll<HTMLElement>('[data-id]')].find(
        (n) => n.dataset.id === anchor.id,
      );
      if (node) {
        const now = node.getBoundingClientRect().top - el.getBoundingClientRect().top;
        el.scrollTop += now - anchor.offset;
      }
    }
    rememberScroll(el);
  }

  async function loadEarlier(): Promise<void> {
    if (loadingEarlier || visibleStart <= 0) return;
    loadingEarlier = true;
    try {
      const nextStart = Math.max(0, visibleStart - CHAT_PAGE_SIZE);
      const nextEnd = Math.min(visibleEnd, nextStart + CHAT_RENDER_MAX);
      await applyWindow(nextStart, nextEnd);
    } finally {
      loadingEarlier = false;
    }
  }

  async function loadLater(): Promise<void> {
    if (loadingEarlier || !hasLater) return;
    loadingEarlier = true;
    try {
      const nextEnd = Math.min(items.length, visibleEnd + CHAT_PAGE_SIZE);
      let nextStart = visibleStart;
      if (nextEnd - nextStart > CHAT_RENDER_MAX) nextStart = nextEnd - CHAT_RENDER_MAX;
      await applyWindow(nextStart, nextEnd);
    } finally {
      loadingEarlier = false;
    }
  }

  /**
   * 记录滚动位置并维护 `pinned`。
   *
   * 图片缩略图是异步挂上来的：占位换成真图时高度会变，浏览器的滚动锚定也可能同时改
   * `scrollTop`。那一刻 `scrollTop` 变小 / 离底变远**不代表用户翻上去了**。以前直接按
   * 距离判 `pinned`，滚动锚定触发的那次 `scroll` 会把 `pinned` 误判成 false，后面几张图
   * 加载完就不再吸底，打开图片多的会话会停在半当中。高度同时变过 = 不是用户滚动：
   * 保持吸底并在下一帧重新贴底；只有高度没变、`scrollTop` 真的变小才是用户上滚。
   */
  function onLogScroll(): void {
    if (!open || !logEl) return;
    const top = logEl.scrollTop;
    const prev = lastScrollTop;
    const height = logEl.scrollHeight;
    const layoutChanged = height !== lastScrollHeight;
    lastScrollTop = top;
    lastScrollHeight = height;
    const atBottom = height - logEl.clientHeight - top <= 2;
    if (atBottom && hasLater) {
      pinned = false;
      void loadLater();
      return;
    }
    if (atBottom) {
      pinned = true;
      unseen = 0;
    } else if (top < prev - 0.5) {
      if (layoutChanged) {
        // 图片/占位高度变化引起的滚动锚定，不是用户上滚：保持吸底意图，下一帧补回底部。
        if (pinned) {
          requestAnimationFrame(() => {
            if (pinned && open) pinBottom();
          });
        }
        return;
      }
      pinned = false;
      if (top <= 32) void loadEarlier();
    } else if (pinned) {
      requestAnimationFrame(() => {
        if (pinned && open) pinBottom();
      });
    }
  }

  /** 回到最新：平滑滚到底；到位后由 `onLogScroll` 把按钮渐隐掉。 */
  async function jumpToLatest(): Promise<void> {
    const el = logEl;
    if (!el) return;
    unseen = 0;
    if (hasLater) {
      const end = items.length;
      const start = Math.max(0, end - CHAT_RENDER_MAX);
      windowStart = start;
      windowEnd = end;
      await tick();
      rememberScroll(el);
    }
    el.scrollTo({ top: el.scrollHeight, behavior: 'smooth' });
  }

  /**
   * 点消息气泡上方那块引用：滚回被引用的那一条并闪一下。
   *
   * 原消息可能已经被 500 条上限裁掉、被清空、或本来就不在这台设备上：那时如实说一句，
   * 引用块本身照旧显示（快照里那段文字还在）。按 `data-id` 找节点，不用 CSS 选择器拼 id
   * （id 来自网络，拼进选择器要转义，找一圈更省事也更稳）。
   */
  async function jumpToMessage(id: string, text = '', instant = false): Promise<void> {
    const jumpSeq = ++jumpScrollSeq;
    // 目标可能落在当前可见窗口之前（更早的历史里）：先按完整列表定位并展开窗口，
    // 否则按 DOM 找不到会误报「原消息不在当前记录里」。
    let targetIndex = items.findIndex((item) => item.id === id);
    if (targetIndex < 0 && text.trim()) {
      const wanted = text.trim();
      targetIndex = items.findIndex((item) => chat.copyTextOf(item).trim() === wanted);
    }
    if (targetIndex >= 0 && (targetIndex < visibleStart || targetIndex >= visibleEnd)) {
      // 先解除吸底：否则 tail/pinned effect 会在换窗后的下一拍把窗口拉回最新一段。
      pinned = false;
      const start = Math.max(0, Math.min(targetIndex - 20, items.length - CHAT_RENDER_MAX));
      const end = Math.min(items.length, Math.max(start + CHAT_RENDER_MAX, targetIndex + 1));
      windowStart = start;
      windowEnd = end;
      await tick();
    }
    const nodes = logEl?.querySelectorAll<HTMLElement>('[data-id]');
    let target: HTMLElement | null = null;
    for (const node of nodes ?? []) {
      if (node.dataset.id === id) {
        target = node;
        break;
      }
    }
    // 文件消息的 id 两端不同（发送方是 `file:<批次>:i`，接收方是 `invite:<邀请 id>`）：
    // 按引用块里那段显示文字再找一遍，让对端引用文件时也能跳回那条气泡。
    if (!target && text.trim()) {
      const wanted = text.trim();
      for (const node of nodes ?? []) {
        const item = items.find((i) => i.id === node.dataset.id);
        if (item && chat.copyTextOf(item).trim() === wanted) {
          target = node;
          break;
        }
      }
    }
    if (!target) {
      if (logEl) settlePinnedAfterJump(logEl);
      onToast(t('原消息不在当前记录里'));
      return;
    }
    // 只滚会话记录这一层：`scrollIntoView()` 会连主面板一起滚（见 `$lib/scroll.ts`）。
    pinned = false;
    const scroller = logEl;
    if (scroller) {
      const { done } = centerInScroller(scroller, target, instant ? 'auto' : 'smooth');
      rememberScroll(scroller);
      void done.then(() => {
        if (jumpSeq !== jumpScrollSeq) return;
        settlePinnedAfterJump(scroller);
      });
    }
    const flashId = target.dataset.id ?? id;
    jumpId = flashId;
    clearTimeout(jumpTimer);
    jumpTimer = setTimeout(() => {
      if (jumpId === flashId) jumpId = '';
    }, 1400);
  }

  // 查找聊天记录点结果：等这一屏挂载 / 窗口就绪后滚到目标消息并闪一下。
  // 从会话列表点进来时请求先到、这一屏后挂载；effect 读 chatJumpRequest() 会在挂载后接走。
  $effect(() => {
    const req = chat.chatJumpRequest();
    if (!open || !thread || !req || req.key !== thread.key || !logEl) return;
    if (handledJumpSerial === req.serial) return;
    handledJumpSerial = req.serial;
    const serial = req.serial;
    void tick().then(() => {
      if (chat.chatJumpRequest()?.serial !== serial) return;
      if (!logEl) {
        chat.clearChatJump(serial);
        return;
      }
      void jumpToMessage(req.id, '', true).finally(() => chat.clearChatJump(serial));
    });
  });

  /** 图片缩略图挂上来了：高度差是这一刻才出现的，当时在底部就补一次吸底。 */
  function onImageLayout(): void {
    if (!pinned || !open) return;
    requestAnimationFrame(() => {
      if (pinned && open) pinBottom();
    });
  }

  // 新消息进来、换会话、浮层重新展开 —— 都落到最底下（原型 `renderChatLog` 结尾那次滚动）。
  // 依赖的是最后一条的 id 与会话键字符串，不是 `thread` 对象 / 数组身份：文件进度、图片路径
  // 这类同长度更新不该把正在翻历史的滚动位置拽走。
  $effect(() => {
    void tail;
    void threadKey;
    void open;
    if (!open || !logEl) {
      if (!open) {
        pinnedThread = '';
        unreadInView = false;
      }
      return;
    }
    const fresh = pinnedThread !== threadKey;
    if (fresh) {
      pinnedThread = threadKey;
      unreadInView = false;
    }
    if (pinned) {
      const total = untrack(() => items.length);
      if (total > windowEnd) {
        windowStart = Math.max(0, total - CHAT_RENDER_MAX);
        windowEnd = total;
        void tick().then(() => {
          if (pinned && open) {
            pinBottom();
            if (fresh) measureUnreadInView();
          }
        });
        return;
      }
    }
    if (fresh || pinned) pinBottom();
    if (fresh) measureUnreadInView();
  });

  // 用户翻上去看历史时，统计期间新到的入站消息；滚回底部清零。
  // 只依赖 tail / threadKey / open，不因送达状态、图片路径这类同尾更新重算。
  $effect(() => {
    const nextTail = tail;
    const key = threadKey;
    const isOpen = open;
    if (!isOpen || !nextTail) {
      trackedThread = '';
      trackedTail = '';
      return;
    }
    if (trackedThread !== key) {
      trackedThread = key;
      trackedTail = nextTail;
      unseen = 0;
      return;
    }
    if (nextTail === trackedTail) return;
    const prev = trackedTail;
    const list = untrack(() => items);
    const isPinned = untrack(() => pinned);
    if (!isPinned && prev) {
      const start = list.findIndex((i) => i.id === prev);
      if (start >= 0) {
        let added = 0;
        for (let i = start + 1; i < list.length; i += 1) {
          if (!list[i].fromMe) added += 1;
        }
        if (added > 0) unseen = untrack(() => unseen) + added;
      }
    }
    trackedTail = nextTail;
  });

  /**
   * 把这条会话的草稿重画进输入区（切会话 / 浮层重新展开时那一次）。
   *
   * 一律**现读** `inputEl` / `threadKey`：组合结束时补画的那一趟晚一帧，这一帧里用户
   * 可能已经切了会话 —— 画当前这条，别把上一条的草稿盖过来。
   */
  function paintComposer() {
    const el = inputEl;
    const key = threadKey;
    if (!el || !key) return;
    untrack(() => {
      draftCtl.paintCurrent();
    });
    el.focus();
    if (open) setCaretEnd(el);
  }

  /** 外部草稿合入后把光标送回输入区（仅在焦点本来就在输入区时抢回，避免打扰其它控件）。 */
  function restoreComposerCaret(el: HTMLElement) {
    const active = document.activeElement;
    if (active === el || (active !== null && el.contains(active))) el.focus();
    setCaretEnd(el);
  }

  /**
   * 打开某个会话：把这条会话的草稿**重画**进输入区，光标放到末尾。
   *
   * 依赖的必须是 `threadKey`（字符串）而**不是** `thread`：`thread` 每次会话快照、每次
   * 设备表刷新都是**新对象**（`$derived` 按 `===` 比较），读它会让这个 effect 跟着每一次
   * 后端事件重跑 —— 而它一跑就把输入区整个重画。输入法正在组合时那一下就是灾难：预编辑的
   * 拼音会被当成普通文本固化在框里（用户看到"没选字，拼音却上去了"）。
   *
   * `untrack` 不能省：输入区在编辑时**不归 Svelte 管**（DOM 就是编辑时的真相，否则每敲一个字
   * 都被重画一遍、光标丢到最前）—— 读草稿那一下包在 `untrack` 里。
   */
  $effect(() => {
    const el = inputEl;
    const key = threadKey;
    void open; // 收起 / 再展开也要重画一次（原来读 `thread` 时顺带依赖了它）
    if (!el || !key) return;
    resetComposition(el);
    composerEpoch += 1;
    // 换会话 / 关掉浮层：大图跟着收掉（它不是"第二个窗口"，只是这一条会话里的一次摊开）。
    viewing = null;
    jumpId = '';
    clearTimeout(jumpTimer);
    // 「＋」菜单只属于当前这条会话：换会话 / 收起浮层就一起收掉。
    attachOpen = false;
    savedAttachRange = null;
    // 「表情」底板与联想条同理：换会话就清掉，避免把上一条会话的查询结果带过来。
    stickerPanelOpen = false;
    stickers.clearSuggestions();
    stickerTextActive = false;
    stickerPreview = null;
    composing = false;
    draftCtl.resetTarget();
    // 组合期间不动输入区：那一下会把预编辑串固化成普通文本（见 `paintWhenNotComposing`）。
    // 目标已换代，旧组合上下文已失效，新会话的绘制不会被旧 IME 状态延迟。
    paintWhenNotComposing(el, paintComposer, { key, el, epoch: composerEpoch });
  });

  // 草稿外部变更（发送失败恢复等）按会话键版本通知：同会话活跃输入区消费并同步 DOM，
  // 组合/认领/插图期间延迟；UI 自己的输入不递增版本，因此常规输入不会被重画/丢光标。
  $effect(() => {
    const el = inputEl;
    const key = threadKey;
    const ver = key ? chat.draftVersionOf(key) : 0;
    if (!el || !key) return;
    untrack(() => draftCtl.applyExternalDraft({ key, el, epoch: composerEpoch }, ver));
  });

  // 开关 / 底板 / 「＋」菜单 / 组合状态一变就重新安排联想：关掉或盖住时立刻清空（不发请求）。
  $effect(() => {
    const visible = !composing && !stickerPanelOpen && !attachOpen && !!threadKey && open;
    if (!visible) {
      stickers.clearSuggestions();
      stickerTextActive = false;
    } else scheduleStickerSuggest();
  });

  /**
   * 托盘 / 全局热键落到一条会话上（`App.openTrayAlert` → `chat.requestComposerFocus`）：
   * 这一次打开就是奔着打字去的，焦点要直接进输入区。
   *
   * 上面那个 `threadKey` effect 顺带也会 focus，但那是"重画草稿"的副产物，判据是会话键/开合
   * 有没有变。这里把"落到会话就要能立刻打字"写成一条显式请求：哪怕视图状态没变（焦点原先
   * 停在面板别处），也照样落回输入区。落到下一帧再给 —— 这一帧浮层刚从 `inert` 里出来、
   * 面板还在展开，早一步的 focus 会被随后的重绘吃掉。
   */
  $effect(() => {
    const seq = chat.composerFocusRequest();
    const el = inputEl;
    const key = threadKey;
    if (!seq || !key || !el) return;
    requestAnimationFrame(() => {
      if (!chat.isChatOpen() || chat.activeThread()?.key !== key) return;
      el.focus();
      setCaretEnd(el);
    });
  });

  /**
   * 刚选好一条引用（右键 → 引用）：把焦点送回输入框 —— 用户下一步就是接着打字，不该还要
   * 再点一下输入区。同一份引用只送一次；取消 / 换一条会重新认。
   */
  $effect(() => {
    const q = draftQuote;
    const key = threadKey;
    if (!open || !q || !key) {
      focusedQuote = '';
      return;
    }
    const token = `${key}\u0000${q.id}\u0000${q.text}`;
    if (token === focusedQuote) return;
    focusedQuote = token;
    requestAnimationFrame(() => {
      if (open && inputEl) inputEl.focus();
    });
  });

  /** 输入区那句占位文案的判据（`:empty` 认不出"只剩一个空文本节点"的框，见 `main.css`）。 */
  function markEmpty() {
    const el = inputEl;
    const th = thread;
    if (el && th) el.dataset.empty = chat.draftHasContent(th.key) ? '0' : '1';
  }

  /** 输入法组合开始 / 结束：组合期间不许重画输入区（见 `composer.noteComposition`）。 */
  function onComposition(start: boolean) {
    const el = inputEl;
    const target: ComposerTarget | null = el ? { key: threadKey, el, epoch: composerEpoch } : null;
    if (!el || !target) {
      composing = false;
      return;
    }
    const applies = noteComposition(el, start, target);
    if (start) {
      if (applies) composing = true;
      return;
    }
    if (applies) {
      composing = false;
      scheduleStickerSuggest();
    }
  }

  /**
   * 输入框里的纯文字（联想 query）：图片节点不参与；换行折成空格。
   * 只读 DOM，不在编辑时重画输入区。
   */
  function stickerQuery(): string {
    return (inputEl?.innerText ?? '').replace(/\s+/g, ' ').trim().slice(0, 40);
  }

  /** 每次输入/组合结束后排一次防抖联想；底板或「＋」菜单开着时不查（条被盖着）。 */
  function scheduleStickerSuggest(): void {
    const q = stickerQuery();
    const visible = !composing && !stickerPanelOpen && !attachOpen;
    stickerTextActive = visible && q.length > 0;
    if (!visible) {
      stickers.clearSuggestions();
      return;
    }
    // 本地 BQB 不受联网开关影响；开关只决定本地不足时要不要请求斗图啦。
    stickers.scheduleSuggest(q, stickerNetworkOn);
  }

  /**
   * `input` 事件：输入法剪贴板那条路（安卓那半靠的就是它）会把图**直接插进框里**，
   * 插进来的多半是一个 `<img>`（`data:` / `blob:` / `content://`）—— 先认领（落成暂存文件、
   * 换成我们自己那张有路径的图），再同步草稿。桌面端 `paste` 事件那条路见 `onPaste`。
   */
  async function onInput(ev?: Event) {
    endStickerHover();
    if (attachOpen) closeAttach();
    const el = inputEl;
    const key = threadKey;
    if (!el || !key) return;
    const target: ComposerTarget = { key, el, epoch: composerEpoch };
    if (isStaleCompositionInput(el, target, ev as CompositionInputLike | undefined)) {
      // 旧会话组合尾部的 input：拒绝写入新会话 DOM/草稿；当前目标未被占用时按草稿重画恢复。
      if (composerTargetAlive(target, threadKey, inputEl, composerEpoch) && !adoptGate.isBusy(target)) {
        paintWhenNotComposing(el, paintComposer, target);
      }
      return;
    }
    if (!adoptGate.begin(target)) {
      adoptGate.noteInput(target); // 同一输入区认领中：记为待重扫，当前认领结束后循环认领
      return;
    }
    try {
      await adoptDomImages(
        el,
        onToast,
        () => composerTargetAlive(target, threadKey, inputEl, composerEpoch),
        {
          takePendingInput: () => adoptGate.takePendingInput(target),
          allowPairedLive: !localSendThread,
        },
      );
    } finally {
      adoptGate.end(target);
    }
    if (!composerTargetAlive(target, threadKey, inputEl, composerEpoch)) return;
    draftCtl.finishAfterWork(target);
    scheduleStickerSuggest();
  }

  /** 点图片芯片上的 LIVE 徽标：只切换这一张是否发送实况，并把最新分段同步回草稿。 */
  function onComposerClick(e: MouseEvent) {
    const target = e.target as HTMLElement | null;
    const btn = target?.closest?.('.cx-live');
    const el = inputEl;
    const key = threadKey;
    if (!btn || !el || !el.contains(btn)) return;
    e.preventDefault();
    e.stopPropagation();
    if (toggleLiveSendChip(btn) === null) return;
    if (key) draftCtl.syncDraft({ key, el, epoch: composerEpoch });
  }

  /**
   * `beforeinput`：退格紧邻的图片芯片时自己删（Android WebView 不删
   * `contenteditable="false"` 的原子节点；桌面共用同一套，光标前是文字时不拦截）。
   */
  function onBeforeInput(e: InputEvent) {
    const el = inputEl;
    const key = threadKey;
    if (!el || !key) return;
    const backward = e.inputType === 'deleteContentBackward';
    const forward = e.inputType === 'deleteContentForward';
    if (!backward && !forward) return;
    if (composing || e.isComposing || composerIsComposing(el)) return;
    if (!(forward ? deleteComposerChipForward(el) : deleteComposerChipBackward(el))) return;
    e.preventDefault();
    draftCtl.syncDraft({ key, el, epoch: composerEpoch });
    scheduleStickerSuggest();
  }

  /**
   * 退格/向前删除图片芯片（键盘兜底；软键盘那条走 `onBeforeInput`）。
   * 返回 true 表示已自行删除，调用方应 preventDefault。
   */
  function deleteChipOnKey(e: KeyboardEvent): boolean {
    const el = inputEl;
    const key = threadKey;
    const backward = e.key === 'Backspace';
    const forward = e.key === 'Delete';
    if (
      (!backward && !forward) ||
      e.isComposing ||
      e.ctrlKey ||
      e.metaKey ||
      e.altKey ||
      e.keyCode === 229 ||
      !el ||
      !key ||
      composing
    ) {
      return false;
    }
    if (!(forward ? deleteComposerChipForward(el) : deleteComposerChipBackward(el))) return false;
    e.preventDefault();
    draftCtl.syncDraft({ key, el, epoch: composerEpoch });
    scheduleStickerSuggest();
    return true;
  }

  function onPaste(e: ClipboardEvent) {
    const el = inputEl;
    const key = threadKey;
    if (!el || !key) return;
    const files = imageFiles(e.clipboardData);
    if (!files.length) return; // 纯文字：交给默认粘贴，`input` 事件会把草稿同步过去
    const target: ComposerTarget = { key, el, epoch: composerEpoch };
    e.preventDefault();
    adoptGate.beginWork(target);
    void (async () => {
      try {
        await insertImages(el, files, onToast, {
          alive: () => composerTargetAlive(target, threadKey, inputEl, composerEpoch),
        });
      } catch (e) {
        if (composerTargetAlive(target, threadKey, inputEl, composerEpoch)) onToast(String(e));
      } finally {
        adoptGate.endWork(target);
      }
      if (!composerTargetAlive(target, threadKey, inputEl, composerEpoch)) return;
      draftCtl.finishAfterWork(target);
    })();
  }

  /** 收起「＋」菜单；`restoreFocus` 只给键盘 Esc 用（点外面关掉时不抢焦点）。 */
  function closeAttach(restoreFocus = false): void {
    attachOpen = false;
    savedAttachRange = null;
    if (restoreFocus) plusBtn?.focus();
  }

  function favoritePreviewItems(): StickerPreviewItem[] {
    return stickerFavorites.map((item) => ({
      id: item.id,
      name: item.name,
      source: 'favorite' as const,
      path: item.path,
    }));
  }

  function suggestionPreviewItems(): StickerPreviewItem[] {
    return stickerSuggestions.map((item) => ({
      id: item.id,
      name: item.title || t('表情'),
      source: item.source,
      imageUrl: item.imageUrl,
      thumbUrl: item.thumbUrl,
    }));
  }

  function showFavoritePreview(item: StickerItem, modal: boolean): void {
    const items = favoritePreviewItems();
    const index = Math.max(0, items.findIndex((it) => it.id === item.id));
    stickerPreview = { items, index, modal };
  }

  function showSuggestionPreview(item: StickerResult, modal: boolean): void {
    const items = suggestionPreviewItems();
    const index = Math.max(0, items.findIndex((it) => it.id === item.id));
    stickerPreview = { items, index, modal };
  }

  function closeStickerPreview(): void {
    stickerPreview = null;
  }

  /** hover 离开底板 / 候选条时收起；长按 modal 由遮罩/关闭键收，不跟着 pointerleave 走。 */
  function endStickerHover(): void {
    if (stickerPreview && !stickerPreview.modal) stickerPreview = null;
  }

  function moveStickerPreview(index: number): void {
    if (stickerPreview) stickerPreview = { ...stickerPreview, index };
  }

  /** 收起表情底板（不动输入区焦点）。 */
  function closeStickerPanel(): void {
    stickerPanelOpen = false;
    closeStickerPreview();
  }

  /** 打开表情底板：收「＋」菜单、关联想条、读收藏（失败给 toast）。 */
  function openStickerPanel(): void {
    closeAttach();
    closeStickerPreview();
    stickerPanelOpen = true;
    stickers.clearSuggestions();
    void stickers.loadFavorites().catch(() => {});
    // 本地索引是本地候选的前提：不管联网开关开没开都要准备（7 天缓存；失败不挡收藏）。
    stickers.ensureBqbIndex();
  }

  /** 点「＋」：开/收菜单。开的时候记下输入区光标，图片要按原位置插入。 */
  function toggleAttach(): void {
    if (attachOpen) {
      closeAttach();
      return;
    }
    // 底板开着时，再点「＋」先收底板 —— 与"第二次点加号关掉 pop"同一条规则。
    if (stickerPanelOpen) {
      closeStickerPanel();
      return;
    }
    attachOpen = true;
    savedAttachRange = inputEl ? captureCaret(inputEl) : null;
  }

  /** 加收藏：桌面端开系统图片多选框，选中一张就压一张；失败逐张 toast。 */
  async function addStickerFromPicker(): Promise<void> {
    let picked: string | string[] | null;
    try {
      picked = await openDialog({
        multiple: true,
        title: t('选择表情图片'),
        filters: [{ name: t('图片'), extensions: IMAGE_EXTENSIONS }],
      });
    } catch (e) {
      onToast(String(e));
      return;
    }
    const paths = picked == null ? [] : Array.isArray(picked) ? picked : [picked];
    for (const path of paths) {
      const name = path.split(/[\\/]/).pop() || 'sticker';
      try {
        await stickers.addFavoriteFromPath(path, name, 'upload');
      } catch (e) {
        onToast(`${name}：${e instanceof Error ? e.message : String(e)}`);
      }
    }
  }

  /** 点收藏：立即按普通图片消息发送；失败 toast，底板不关。 */
  async function sendSticker(item: StickerItem): Promise<void> {
    // 点收藏发送后把整个收藏框收起，和候选条点选后立即消失同一套。
    closeStickerPanel();
    const th = thread;
    if (!th) return;
    try {
      await stickers.sendFavorite(th.key, item);
    } catch (e) {
      onToast(e instanceof Error ? e.message : String(e));
    }
  }

  /** 点联想结果：先收起候选层（视觉上立即完成），再发一条普通图片消息。 */
  async function sendStickerSuggestion(item: StickerResult): Promise<void> {
    closeStickerPreview();
    const th = thread;
    // 候选层立刻消失；发送走 store 的预取副本，通常只剩一条 chat_send_image。
    stickers.clearSuggestions();
    stickerTextActive = false;
    if (!th) return;
    try {
      await stickers.sendSuggestion(th.key, item);
    } catch (e) {
      onToast(e instanceof Error ? e.message : String(e));
    }
  }

  /** 删除收藏：交给 store 落盘，成功后清缩略图缓存；失败原样抛给底板去报。 */
  async function deleteStickers(ids: string[]): Promise<void> {
    await stickers.removeFavorites(ids);
    closeStickerPreview();
  }

  /** 「文件与文件夹」：收菜单，交给 App 开自绘选择框（推送那条路）。 */
  function sendFilesFromMenu(): void {
    if (liveTargets.length === 0) return;
    closeAttach();
    onSendFiles();
  }

  /**
   * 「图片」：系统图片选择框 → 插进输入区（不推送）。
   *
   * 走系统框而不是自绘选择框：后者是"文件 + 文件夹混选"的浏览器，没有图片过滤；
   * 桌面端这里要的是一张标准的图片多选框。
   */
  async function pickAttachImages(): Promise<void> {
    const key = threadKey;
    const epoch = composerEpoch;
    const range = savedAttachRange;
    savedAttachRange = null;
    attachOpen = false;
    let picked: string | string[] | null;
    try {
      picked = await openDialog({
        multiple: true,
        title: t('选择图片'),
        filters: [{ name: t('图片'), extensions: IMAGE_EXTENSIONS }],
      });
    } catch (e) {
      onToast(String(e));
      return;
    }
    const paths = picked == null ? [] : Array.isArray(picked) ? picked : [picked];
    if (paths.length === 0) return;
    // 系统框是模态的，正常回不来；真换了会话/输入区换代就把这批图丢掉，别插进另一条会话。
    if (key !== threadKey || epoch !== composerEpoch) return;
    try {
      const metas = await pathPicks(paths);
      // 不再按扩展名过滤：每个非目录文件交给 insertImagePicks 内容探测（.jfif/无扩展名 Live 可识别）。
      const picks = metas
        .filter((p) => !p.isDir)
        .map((p) => ({ path: p.path, name: p.name, size: p.size }));
      const el = inputEl;
      if (!el || picks.length === 0) return;
      const target: ComposerTarget = { key, el, epoch };
      const alive = () => composerTargetAlive(target, threadKey, inputEl, composerEpoch);
      if (!alive()) return;
      // 探测/预览先异步全部准备；恢复光标与写入 DOM 只在 alive 校验通过后同步发生，
      // 期间切走会话则丢弃准备结果并回收预览 URL，绝不写进另一条会话的输入框。
      adoptGate.beginWork(target);
      try {
        await insertImagePicks(el, picks, onToast, {
          alive,
          beforeInsert: () => restoreCaret(el, range),
          allowPairedLive: !localSendThread,
        });
      } catch (e) {
        if (alive()) onToast(String(e));
      } finally {
        adoptGate.endWork(target);
      }
      if (alive()) draftCtl.finishAfterWork(target);
    } catch (e) {
      onToast(String(e));
    }
  }

  /**
   * 一条消息暂时送不出去时那句解释（F-106，`chat://undeliverable`）：一行小字，可关闭、
   * 约 8s 自己消失。**不做成卡片、也不进右下角通知组** —— 它说的是"刚才那条为什么没反应"
   * （消息已经在排队，不丢），不是一件要用户处理的待办，摆着反而占地方。
   *
   * 新的一条顶掉旧的并重置计时：连着发几条时，用户要看到的是最新那一台/那个原因。
   */
  let undeliverable = $state<{ id: number; text: string } | null>(null);
  /** 发送中闸门：回车自动重复/快速双击不会把同一份草稿发两遍。 */
  let sending = $state(false);
  let undeliverableSeq = 0;
  let undeliverableTimer: ReturnType<typeof setTimeout> | undefined;

  function showUndeliverable(text: string) {
    const id = ++undeliverableSeq;
    undeliverable = { id, text };
    clearTimeout(undeliverableTimer);
    undeliverableTimer = setTimeout(() => {
      if (undeliverable?.id === id) undeliverable = null;
    }, 8000);
  }

  function dismissUndeliverable() {
    clearTimeout(undeliverableTimer);
    undeliverable = null;
  }

  onMount(() => {
    let off: (() => void) | undefined;
    void listen<Undeliverable>('chat://undeliverable', (ev) => {
      showUndeliverable(undeliverableText(ev.payload));
    }).then((f) => (off = f));
    return () => {
      clearTimeout(undeliverableTimer);
      clearTimeout(jumpTimer);
      off?.();
    };
  });

  /**
   * 这一条要不要在上头插一行发言人（群聊里他人发的、且与上一条不是同一个人说的）。
   *
   * 同一个人连着说几句只在头一条上面标一次（原型也是这么分组的，一屏里就不会满眼都是名字）。
   * 比的是**设备 id**：名字会变，拿名字比会把改过名的同一个人当成两个人。
   *
   * 显示名**备注优先**（F-101）：有备注就是备注本身，没有才用消息里那个对端自报的名字。
   */
  function speakerOf(i: number): { cls: string; initial: string; name: string } | null {
    if (thread?.mode !== 'group') return null;
    const item = visibleItems[i];
    if (!item || item.fromMe || item.kind !== 'text' || !('from' in item)) return null;
    const prev = visibleItems[i - 1];
    if (prev && !prev.fromMe && prev.kind === 'text' && 'from' in prev && prev.from === item.from) return null;
    const name = deviceRemarkOf(item.from) ?? (item.fromName.trim() || chat.deviceNameOf(item.from));
    return { cls: `sp-${chat.speakerIndex(item.from)}`, initial: (name.charAt(0) || '?').toUpperCase(), name };
  }

  /**
   * 群邀请卡的「加入 / 拒绝」：加入之后直接把这条群聊打开（点它的人就是要进去说话）；
   * 拒绝只是别再弹这张卡（本地记下"拒绝过"）。
   */
  function answerInvite(pg: PendingGroup, join: boolean) {
    void (join ? chat.joinGroup(pg.id) : chat.dismissGroup(pg.id)).catch((e) => onToast(String(e)));
  }


  /**
   * 一条消息那一刻（`clock`：只写 `HH:MM`，日期由上方分隔条统一承担）加上该说的话。
   *
   * 一对一：自己发的带**这台设备自己的**送达状态（群发过去的副本在这屏也只写这一台，
   * 见 `chat.deliveryText`），对方发的只写时刻 —— 标题已经写着是谁了。
   * 群发：只写时刻 —— 逐台战果由下面那块回执（`.chat-receipt`）逐台写清楚。
   * 群聊：自己发的写群里的账（「已读 3/4」，见 `chat.groupReceiptText`），别人发的只写时刻
   * —— 是谁说的，上一行那枚发言人标已经写了。
   */
  function metaParts(item: ChatItem): { when: string; status: string } {
    const when = chat.clock(item.at);
    if (!item.fromMe) return { when, status: '' };
    if (directPeer) return { when, status: chat.deliveryText(directPeer, item) || '' };
    if (thread?.mode !== 'group') return { when, status: '' };
    return { when, status: chat.groupReceiptText(item, declinedIds) || '' };
  }

  /** 相邻两条是否换了日期：是的话在上方插一条日期分隔。 */
  function dayChanged(list: ChatItem[], i: number): boolean {
    return i === 0 || chat.dayKey(list[i].at) !== chat.dayKey(list[i - 1].at);
  }

  /**
   * 这条文件消息是不是一张**能在会话里摊开看的图**：按扩展名判（与后端 `paste::mime_of`
   * 同一份名单）。文件夹当然不是；认不出来的扩展名也不是（那样的气泡还是老样式）。
   */
  function isImageMsg(item: ChatItem): boolean {
    return isImageFileMsg(item);
  }

  /** 一条消息的显示名：文件消息与图片消息都有 `name`，都没有时写「图片」。 */
  function msgName(item: ChatItem): string {
    return item.kind === 'file' ? item.name : item.name ?? t('图片');
  }

  /**
   * 会话气泡拖出的源（桌面原生拖放）：
   * - 文件/目录消息：有真实路径才拖；对端待接收 / 接收中的那一条即使残留路径也不拖。
   * - 普通图片消息：`path` 是封装过的 blobs 文件，后端按显示名解封装到拖出缓存。
   * 普通文字、还没落盘的、没有路径的返回 `null`（`dragOut` 整套跳过）。
   */
  function dragSourceOf(item: ChatItem): DragOutSource | null {
    if (item.kind === 'file') {
      if (!item.path) return null;
      if (!item.fromMe && (item.inviteState === 'pending' || item.inviteState === 'accepted')) return null;
      return { kind: 'chatFile', path: item.path, name: item.name, isDir: item.isDir };
    }
    if (item.image) {
      if (!item.path) return null;
      return { kind: 'chatImage', path: item.path, name: msgName(item) };
    }
    return null;
  }

  /** 可拖的图片缩略图按钮提示：仍说清点击是看大图，同时告诉用户能拖到系统。 */
  function dragThumbTitle(canDrag: boolean): string {
    return canDrag ? t('点一下看大图 · 可拖到{target}', { target: fileManagerLabel() }) : '';
  }

  function onLogContext(e: MouseEvent) {
    const msgEl = (e.target as HTMLElement | null)?.closest?.('.chat-msg') as HTMLElement | null;
    if (!msgEl) return;
    e.preventDefault();
    // 选中的那段文字（只在选区确实落在这一条里时才算）—— 原型同款判断。
    let sel = '';
    const selection = window.getSelection();
    if (selection && selection.rangeCount && !selection.isCollapsed) {
      const picked = selection.toString().trim();
      if (picked && msgEl.contains(selection.getRangeAt(0).commonAncestorContainer)) sel = picked;
    }
    const item = items.find((i) => i.id === msgEl.dataset.id);
    onMessageCtx(e.clientX, e.clientY, msgEl.dataset.id ?? '', item ? chat.copyTextOf(item) : '', sel);
  }

  /**
   * 发出去这一整条。**顺序与分段都在 store 里**（`chat.sendComposer` / LocalSend 的
   * `chat.sendLocalSendComposer`）：输入区里可能是"一段文字 / 一张图 / 又一段文字"，
   * 它按框里的顺序一条条落成消息，两端都排得对。
   *
   * 这里只管两件界面上的事：把输入区**重画**成 store 里剩下的那几段（发出去的不留、没发出去
   * 的原地留着），以及报结果 ——
   * 群发的提示当场给出逐台战果（刚发那条读出来的，不猜）：全到位只说台数；没到位的把
   * "几台送达 / 几台在等对端上线 / 几台没送到 / 几台发送中"一次说清 —— 随后
   * `chat://changed` 还会更新回执（对端上线后，等待发送的那几台会自己变成已送达）。
   */
  async function send() {
    if (sending) return;
    // 回车/发送键落在「＋」菜单还开着的时候（硬件键盘可以不经过遮罩）：发消息就把菜单收掉。
    if (attachOpen) closeAttach();
    // 文字发出去后输入区会重画/清空；候选层也要立刻收掉，不能挂在旧 query 上。
    stickers.clearSuggestions();
    stickerTextActive = false;
    sending = true;
    try {
      await sendNow();
    } finally {
      sending = false;
    }
  }

  async function sendNow() {
    const th = thread;
    if (!th) return;
    const key = th.key;
    const el = inputEl;
    const target: ComposerTarget | null = el ? { key, el, epoch: composerEpoch } : null;
    const before = chat.draftSegsOf(key);
    const sendTask = localSendThread
      ? chat.sendLocalSendComposer(key)
      : chat.sendComposer(key);
    // sendComposer 同步把本次分段/引用从草稿移出（提交分离）：立即重画输入区（清空或保留
    // 期间新输入），发送期间用户照常输入并写入新草稿。
    const committed = chat.draftSegsOf(key) !== before;
    if (
      committed &&
      target &&
      composerTargetAlive(target, threadKey, inputEl, composerEpoch)
    ) {
      draftCtl.paintCurrent();
      target.el.focus();
      setCaretEnd(target.el);
    }
    const res = await sendTask.catch((e) => {
      onToast(String(e));
      return null;
    });
    // 只有仍停在本会话、同一代输入区时才触发失败恢复合入；切换会话后旧回调不碰新 DOM
    // （用户切回原会话时由草稿外部版本通知 + 会话切换重画加载最新草稿）。
    if (
      res?.failed &&
      target &&
      composerTargetAlive(target, threadKey, inputEl, composerEpoch)
    ) {
      draftCtl.applyExternalDraft(target, chat.draftVersionOf(key));
    }
    if (!res || res.failed) {
      if (res?.failed) {
        onToast(t('有 {n} 项没发出去：{error}（还留在输入框里）', {
          n: res.failed,
          error: res.error ?? t('原因不明'),
        }));
      }
      return;
    }
    if (th.mode !== 'broadcast' || !res.textId) {
      if (res.images && !res.texts) onToast(t('已发送 {n} 张图片', { n: res.images }));
      return;
    }
    const item = chat.itemById(th.key, res.textId);
    const receipt = item ? chat.receiptOf(item) : null;
    if (!item || !receipt) return;
    if (receipt.delivered === receipt.total) {
      onToast(t('已群发至 {n} 台设备', { n: receipt.total }));
      return;
    }
    const tail = [t('{a}/{b} 台送达', { a: receipt.delivered, b: receipt.total })];
    if (receipt.waiting) tail.push(t('{n} 台等对端上线', { n: receipt.waiting }));
    if (receipt.offline) tail.push(t('{n} 台未送达', { n: receipt.offline }));
    const pending = chat.perDeviceOf(item).filter((p) => p.state === 'pending').length;
    if (pending) tail.push(t('{n} 台发送中', { n: pending }));
    onToast(t('已群发 · {detail}', { detail: tail.join(' · ') }));
  }

  /** 收件人上那颗 ✕（原型 `removeRecipient`）：去掉一台；只剩一台就退回一对一会话。 */
  function dropRecipient(peerId: string) {
    const th = thread;
    if (!th) return;
    void chat
      .removeParticipant(th.key, peerId)
      .then((res) => {
        if (!res) return;
        if (!res.dissolved) {
          onToast(t('已从收件人移除「{name}」（不是踢人，对方不会收到任何通知）', { name: res.name }));
          return;
        }
        onToast(res.remaining
          ? t('参与者只剩一台，已退回一对一会话')
          : t('这台设备已经不在设备表里了，会话已关闭'));
      })
      .catch((e) => onToast(String(e)));
  }

</script>

{#snippet icBc()}
  <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M18.5 5.5 6.5 9.5H5a1.5 1.5 0 0 0-1.5 1.5v2A1.5 1.5 0 0 0 5 14.5h1.5l12 4V5.5Z" /><path d="M8 14.8V18a1.6 1.6 0 0 0 1.6 1.6h1.2" /></svg>
{/snippet}

{#snippet icGrp()}
  <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M16 19v-1a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v1" /><circle cx="9" cy="7" r="3" /><path d="M22 19v-1a4 4 0 0 0-3-3.87" /><path d="M16 4.13a4 4 0 0 1 0 7.75" /></svg>
{/snippet}

{#snippet icCheck()}
  <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round"><path d="m5 12.5 4.5 4.5L19 7" /></svg>
{/snippet}

{#snippet icMinus()}
  <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round"><path d="M7 12h10" /></svg>
{/snippet}

{#snippet icWarn()}
  <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 3.5 2.6 20h18.8L12 3.5Z" /><path d="M12 10v4" /><path d="M12 17.4h.01" /></svg>
{/snippet}

<!-- 推送卡头部那一行（图标 + 名字 + 大小）：待接收、收下的、以及它外面套的那颗「打开」按钮
     共用同一份 —— 三种状态的行长得必须一样，差别只在能不能点。 -->
{#snippet fileRow(item: ChatItem & { kind: 'file' }, status = '')}
  <span class="f-icon"><FileIcon name={item.name} isDir={item.isDir} size={18} /></span>
  <span class="ic-main">
    <span class="ic-name">{#if item.live}<span class="live-badge" title={t('实况照片')}><Icon name="livephoto" /></span>{/if}{item.name}</span>
    <span class="ic-size">{item.size}</span>
    {#if status}<span class="ic-status">{status}</span>{/if}
  </span>
{/snippet}

<!-- 自己发出去那条气泡里的内容（名字 / 大小 / 状态行）：那颗「打开」按钮套在外面，
     没有路径时就裸着画（一个字都不差）。`status` 由调用处现算 —— 一对一那条只写这一台自己的
     状态，群发那条写整批（见 `fileStatusText`）。进度由右侧那颗圆环表示，不在底下再铺一条。 -->
{#snippet fileBubbleBody(item: ChatItem & { kind: 'file' }, status: string)}
  <span class="cf-ico"><FileIcon name={item.name} isDir={item.isDir} size={16} /></span>
  <span class="cf-main">
    <span class="cf-name">{#if item.live}<span class="live-badge" title={t('实况照片')}><Icon name="livephoto" /></span>{/if}{item.name}</span>
    <span class="cf-size">{item.size}</span>
    {#if status}<span class="cf-status">{status}</span>{/if}
  </span>
{/snippet}

<!-- 图片消息读不出来时的回退：与文件气泡同一套图标 / 名字 / 状态行，不再只留一个光名字。
     `openable` = 本机还有那份文件（或封装内容），整行可点，交给系统程序打开。 -->
{#snippet imageFailBody(item: ChatItem, openable: boolean)}
  <span class="cf-ico"><Icon name="image" /></span>
  <span class="cf-main">
    <span class="cf-name">{item.name ?? t('图片')}</span>
    <span class="cf-status">{openable
      ? t('{status} · 点一下打开', { status: t('这张图读不出来') })
      : t('这张图读不出来')}</span>
  </span>
{/snippet}

<!-- 群邀请卡：**只画在会话侧**（会话详情顶部），不进右下角那组通知气泡 ——
     那组东西是"没有落点、有期限"的（配对邀请 60s 自动作废；推送邀请在对方点头前
     一直留着），而这张卡没有期限、处理完的落点就是它将要成为的那条会话。 -->
{#snippet inviteStrip(inhead: boolean)}
  <div class="invite-strip" class:inhead={inhead} aria-label={t('群聊邀请')}>
    {#each chat.pendingGroups() as pg (pg.id)}
      <GroupInviteCard
        invite={pg}
        onDismiss={() => answerInvite(pg, false)}
        onJoin={() => answerInvite(pg, true)}
      />
    {/each}
  </div>
{/snippet}

<!-- 浮层常驻 DOM（`inert` 关掉交互）：收起 / 展开那一下得靠 `class:open` 触发过渡，
     要是按需挂载，挂上时就已经是终态，缩放那一动画就没了。 -->
<svelte:window
  onkeydown={(e) => {
    if (e.key === 'Escape' && attachOpen) {
      e.preventDefault();
      closeAttach(true);
    } else if (e.key === 'Escape' && stickerPanelOpen) {
      e.preventDefault();
      closeStickerPanel();
      plusBtn?.focus();
    }
  }}
/>

<section
  class="convo-pop"
  class:embedded
  class:open
  class:drop-hot={dropHot}
  aria-label={t('会话')}
  aria-hidden={!open}
  inert={!open}
  data-od-id="convo-sheet"
>
  {#if thread}
    <div class="convo-detail">
      <div class="conv-headgroup">
        <!-- 模式徽标与收件人已合并进下方 `.recip` 一行；这里只留不随消息流滚的邀请 / 提示条。 -->
        <!-- 群邀请的"头"：它跟收件人栏同一层（不随消息流滚），因为待处理的邀请不该因为
             "我正在读别的会话"而消失。 -->
        {#if chat.pendingGroups().length > 0}
          {@render inviteStrip(true)}
        {/if}

        <!-- 「送不出去」的那句解释：贴在头部这一层（不随消息流滚），8s 自己消失、也能点掉。 -->
        {#if undeliverable}
          <div class="chat-note" role="status">
            <span class="cn-ic" aria-hidden="true">{@render icWarn()}</span>
            <span class="cn-txt">{undeliverable.text}</span>
            <button class="icon-btn cn-x" type="button" aria-label={t('关闭提示')} onclick={dismissUndeliverable}>
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><path d="M6 6l12 12M18 6 6 18" /></svg>
            </button>
          </div>
        {/if}
      </div>

      <!-- 一对一不画收件人栏：header 里已经有设备名与状态点，再摆一条收件人栏是重复；
           「再加几台一起发」收进了 header 右侧的操作区（见 App.svelte）。群发/群聊才需要点名册。 -->
      {#if thread.mode !== 'direct'}
        <div class="recip">
          <span class="recip-mode" data-mode={thread.mode}>
            {#if thread.mode === 'broadcast'}{@render icBc()}{:else}{@render icGrp()}{/if}
            {thread.mode === 'broadcast' ? t('群发') : t('群聊')}
          </span>
          <div
            class="recip-chips"
            onwheel={(e) => {
              const el = e.currentTarget as HTMLElement;
              if (el.scrollWidth <= el.clientWidth || Math.abs(e.deltaX) > Math.abs(e.deltaY)) return;
              el.scrollLeft += e.deltaY;
              e.preventDefault();
            }}
          >
            {#each thread.participants as peerId (peerId)}
              {@const dev = deviceById(peerId)}
              <!-- 群成员不一定还在本机设备表里（被解除了配对、或只是没再加回来）：那时用名册上
                   随群带来的名字，别把一串设备 id 摆给用户看。一对一那台的设备行也可能已经不在
                   可见那份里（解绑又离线、会话还留着）：所以查**两份表**（`deviceById`）——
                   名字与状态点都要它，退回设备 id 只该是最后手段。 -->
              {@const rosterName = thread.mode === 'group' ? chat.groupOf(thread.id)?.members.find((m) => m.id === peerId)?.name.trim() : ''}
              <!-- 这一栏用的是**短名**（F-101）：有备注就只写备注，**不挂设备名** —— 一排胶囊
                   （群发/群聊常常好几台）里装不下「备注(设备名)」，用户起备注本来就是为了少看那
                   串机器名。头像字跟着同一个 label 走；名字长了悬停看全（`title`）。
                   本机只有**局域网设备列表**那一行是「备注(设备名)」（`deviceDisplayName`）。 -->
              {@const label = peerShortName(peerId, rosterName || chat.deviceNameOf(peerId))}
              <!-- 明确拒绝加入这个群的那几台：整枚胶囊染红 + 悬停说明**为什么** —— 它们看着一切
                   正常（链路是通的、点名也在名册里），不说出来用户根本不知道这条消息它收不到。
                   旁边那颗状态点照旧画**链路**（绿 = 长连接…）：那是"拨得动它吗"，与"它收不收
                   本群的消息"是两件事（红的点在这个配色里已经被「要重新配对」占用）。 -->
              {@const refused = declinedIds.includes(peerId)}
              {@const chip = deviceInteractionChip(dev)}
              {@const stateLabel = chip?.label ?? t('未配对')}
              <span
                class="recip-chip"
                class:refused
                title={refused
                  ? t('{label} · {state} · 已拒绝加入这个群，收不到群消息', { label, state: stateLabel })
                  : `${label} · ${stateLabel}`}
              >
                <span class="rc-av">{(label.trim().charAt(0) || '?').toUpperCase()}</span>
                <span class="rc-name">{label}</span>
                <span class="rc-st {chip?.dot ?? 'offline'} {chip?.solid ? 'solid' : 'hollow'}"></span>
                <button class="rc-x" type="button" aria-label={t('从收件人里移除')} onclick={() => dropRecipient(peerId)}>
                  <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M6 6l12 12M18 6 6 18" /></svg>
                </button>
              </span>
            {/each}
          </div>
          <button
            class="recip-add"
            type="button"
            aria-label={t('编辑收件人')}
            onclick={() => chat.askParticipants(thread.key)}
          >
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><path d="M12 5v14M5 12h14" /></svg>
            {t('添加')}
          </button>
        </div>
      {/if}

      {#if showUnreadJump}
        <div class="chat-unread-bar">
          <button class="chat-unread-jump" type="button" onclick={() => void jumpToFirstUnread()}>
            <span class="cuj-dot" aria-hidden="true"></span>
            {t('跳到第一条未读')}
          </button>
        </div>
      {/if}

      <!-- 消息流：右键复制走 `onLogContext`（菜单由 App 画在 `.orb-stage` 之外，跨层叠上下文永远在最上）。 -->
      <div
        class="chat-log"
        bind:this={logEl}
        role="log"
        aria-label={t('会话记录')}
        oncontextmenu={onLogContext}
        onscroll={onLogScroll}
      >
        {#if hasEarlier}
          <div class="chat-earlier">
            <button class="chat-earlier-btn" type="button" onclick={() => void loadEarlier()}>
              {t('显示更早的消息（还有 {n} 条）', { n: visibleStart })}
            </button>
          </div>
        {/if}
        <!-- 补拉够不着的那几条：群里明明已知缺着东西，就别只摆一条看着很完整的记录。
             一行小字，与群发那条单向台账同一副骨头（`.chat-ledger` 那一档），只在真缺时才在。 -->
        {#if missing > 0}
          <div class="chat-sync">
            <span class="cs-line"></span>
            <span class="cs-txt">{t('有 {n} 条消息未能同步（来源设备不在线）', { n: missing })}</span>
            <span class="cs-line"></span>
          </div>
        {/if}
        {#if items.length === 0 && missing === 0}
          {#if thread.mode === 'broadcast'}
            <EmptyState
              icon="bc"
              framed={false}
              compact
              title={t('还没有群发消息')}
              sub={t('每条内容会分别单独送达 {n} 台设备。', { n: thread.participants.length })}
            />
          {:else if thread.mode === 'group'}
            <EmptyState icon="group" framed={false} compact title={t('还没有消息')} sub={t('名册上的成员都会看到这里的内容。')} />
          {:else}
            <EmptyState
              icon="chat"
              framed={false}
              compact
              title={t('还没有消息')}
              sub={localSendThread
                ? t('LocalSend 会话可以发文字/图片；普通文件用下方「＋」发送')
                : t('发一条消息或传一个文件，开始和设备对话。')}
            />
          {/if}
        {:else}
          {#if thread.mode === 'broadcast'}
            <!-- 单向台账：这一条条都是我发出去的（对方的回复各自回到它们的 1:1，不在这儿）。 -->
            <div class="chat-ledger">
              <span class="cl-line"></span>
              <span class="cl-txt">{t('已发送 · {n} 条 · 单向', { n: items.length })}</span>
              <span class="cl-line"></span>
            </div>
          {/if}
          {#each visibleItems as item, i (item.id)}
            {#if dayChanged(visibleItems, i)}
              <div class="chat-day"><span>{chat.dayLabel(item.at)}</span></div>
            {/if}
            {#if unreadMark && item.id === unreadMark.id}
              <div class="chat-unread"><span>{t('以下是 {n} 条新消息', { n: unreadMark.count })}</span></div>
            {/if}
            {@const who = speakerOf(i)}
            {@const quote = item.quote}
            {@const quoteAuthor = quote ? chat.quoteAuthorOf(quote, item) : ''}
            {@const quoteName = chat.shortQuoteName(quoteAuthor)}
            {@const meta = metaParts(item)}
            {@const dragSrc = dragSourceOf(item)}
            <div
              class="chat-msg"
              class:me={item.fromMe}
              class:peer={!item.fromMe}
              class:bc={thread.mode === 'broadcast'}
              class:picked={pickedId === item.id}
              class:jump={jumpId === item.id}
              data-id={item.id}
            >
              <!-- 群聊：换个人说话就在这条上面插一行发言人（头像字 + 名字，颜色按设备 id 哈希）——
                   同一个人连着说的几句共享头一行，一屏里不会满眼都是名字。 -->
              {#if who}
                <div class="chat-who {who.cls}">
                  <span class="cw-av">{who.initial}</span>
                  <span class="cw-nm">{who.name}</span>
                </div>
              {/if}
              {#if quote}
                {@const quoteImg = chat.quoteImagePath(quote, items)}
                {@const quoteLive = chat.quoteImageLive(quote, items)}
                <!-- 引用与消息是两个独立气泡；设备名在引用框左侧外面，不占引用框高度。 -->
                <div class="chat-quote">
                  <span
                    class="cq-who"
                    class:fading={quoteName.faded}
                    style={quoteName.faded ? `--cq-fade:${quoteName.fadeAt}%` : undefined}
                    title={quoteAuthor}
                  >{quoteName.text}</span>
                  <button
                    class="cq-box"
                    class:cq-image={quoteImg}
                    type="button"
                    title={t('点击查看原消息')}
                    aria-label={t('点击查看原消息')}
                    onclick={() => jumpToMessage(quote.id, quote.text)}
                  >
                    {#if quoteImg}
                      <!-- 引用的是图片消息：框里直接摊开那张图，尺寸与消息里那张图同一档
                           （`ImagePreview` 默认最大 168px；读不出来/被裁剪时退回文字快照）。
                           点图仍是「跳到原消息」—— 整块本来就是一个按钮，不另起嵌套按钮。 -->
                      <ImagePreview path={quoteImg} label={quote.text} live={quoteLive} onlayout={onImageLayout}>
                        <span class="cq-text">{quote.text}</span>
                      </ImagePreview>
                    {:else}
                      <span class="cq-text">{quote.text}</span>
                    {/if}
                  </button>
                </div>
              {/if}
              {#if item.kind === 'text'}
                {#if item.image}
                  <!-- **图片消息**：图片是消息内容，不是文件 —— 对端直接就能看（没有"接收 /
                       同意"那一步），气泡里就是那张图，点开看大图。读不出来就退回文件行
                       （图片图标 + 名字 + 原因）；盘上还有文件时整行可点，用系统程序打开。 -->
                  <div
                    class="chat-bubble chat-bubble-file chat-bubble-media"
                    class:draggable={!!dragSrc}
                    title={dragSrc ? t('可拖到{target}', { target: fileManagerLabel() }) : undefined}
                    use:dragOut={{ source: dragSrc, onMessage: onToast }}
                  >
                    {#if item.path}
                      <ImagePreview
                        path={item.path}
                        label={item.name ?? t('图片')}
                        flush
                        dragHandle={!!dragSrc}
                        dragTitle={dragThumbTitle(!!dragSrc)}
                        onopen={() => (viewing = item)}
                        onlayout={onImageLayout}
                      >
                        <button
                          class="cf-open"
                          type="button"
                          data-drag-handle={dragSrc ? 'true' : undefined}
                          title={dragSrc
                            ? t('打开「{name}」 · 可拖到{target}', {
                                name: item.name ?? t('图片'),
                                target: fileManagerLabel(),
                              })
                            : t('打开「{name}」', { name: item.name ?? t('图片') })}
                          onclick={() => onOpenFile(item)}
                        >
                          {@render imageFailBody(item, true)}
                        </button>
                      </ImagePreview>
                    {:else}
                      <span class="cf-fallback">{@render imageFailBody(item, false)}</span>
                    {/if}
                  </div>
                {:else}
                  <div class="chat-bubble"><span class="chat-text">{item.text}</span></div>
                {/if}
              {:else if !item.fromMe && item.inviteState === 'pending'}
                <!-- 对端推过来的那条：接收 / 拒绝（原型 `invite-card`） -->
                <div class="invite-card">
                  <div class="ic-row">{@render fileRow(item)}</div>
                  <div class="ic-sub">{t('来自 {name} · {hint}', {
                    name: chat.deviceNameOf(item.peerId),
                    hint: askEachTime ? t('接收时选保存位置') : t('接收后保存到下载目录'),
                  })}</div>
                  <div class="ic-acts">
                    <button class="btn btn-secondary btn-sm" type="button" onclick={() => onRejectInvite(item.inviteId)}>{t('拒绝')}</button>
                    <button class="btn btn-primary btn-sm" type="button" onclick={() => onAcceptInvite(item.inviteId)}>{t('接收')}</button>
                  </div>
                </div>
              {:else if !item.fromMe}
                <!-- 收下的那条：左侧文件名 / 大小 / 状态，右侧一颗圆环（进度 + 暂停/继续）。
                     收完之后（`item.path` 有值了）左侧变成一颗按钮：点它用系统默认程序打开落盘
                     的那一份 —— 与文件标签页里双击一格同一个落点。还没收完就没有路径，那行照旧
                     是死的。暂停之后右端**仍然只有这颗圆环**（点它继续），不再多出一颗停止
                     —— 放弃接收走右下角那条通知卡上的「取消」，两端同一个入口。 -->
                {@const receiving = item.inviteState === 'accepted'}
                {@const paused = receiving && chat.invitePaused(item.inviteId)}
                {@const status = chat.fileStatusText(item)}
                <div
                  class="invite-card"
                  class:draggable={!!dragSrc}
                  title={dragSrc ? t('可拖到{target}', { target: fileManagerLabel() }) : undefined}
                  use:dragOut={{ source: dragSrc, onMessage: onToast }}
                >
                  {#if item.path && isImageMsg(item)}
                    <!-- 收到的是一张图：气泡里摊开看它一眼（点开是大图）。读不出来就退回文件行。
                         实况照片走静态主图通道，避免整文件 >12MB 时缩略图/大图读不出来；静态
                         缩略图也失败时，Live 项仍提供进入应用内查看器（可播放追加 MP4）的入口。 -->
                    <ImagePreview
                      path={item.path}
                      label={item.name}
                      live={item.kind === 'file' && item.live}
                      dragHandle={!!dragSrc}
                      dragTitle={dragThumbTitle(!!dragSrc)}
                      onopen={() => (viewing = item)}
                      onlayout={onImageLayout}
                    >
                      {#if item.kind === 'file' && item.live}
                        <div class="ic-row">
                          <button
                            class="ic-open"
                            type="button"
                            data-drag-handle={dragSrc ? 'true' : undefined}
                            title={dragSrc
                              ? t('看大图：{label} · 可拖到{target}', {
                                  label: item.name,
                                  target: fileManagerLabel(),
                                })
                              : t('看大图：{label}', { label: item.name })}
                            onclick={() => (viewing = item)}
                          >{@render fileRow(item, status)}</button>
                        </div>
                      {:else}
                        <div class="ic-row">{@render fileRow(item, status)}</div>
                      {/if}
                    </ImagePreview>
                  {:else}
                    <div class="ic-row">
                      {#if item.path}
                        <button
                          class="ic-open"
                          type="button"
                          data-drag-handle={dragSrc ? 'true' : undefined}
                          title={dragSrc
                            ? t('打开「{name}」 · 可拖到{target}', {
                                name: item.name,
                                target: fileManagerLabel(),
                              })
                            : t('打开「{name}」', { name: item.name })}
                          onclick={() => onOpenFile(item)}
                        >{@render fileRow(item, status)}</button>
                      {:else}
                        {@render fileRow(item, status)}
                      {/if}
                      {#if receiving}
                        <div class="ic-act">
                          <TransferRing
                            mode="receive"
                            status={paused ? 'paused' : 'running'}
                            pct={item.pct}
                            name={item.name}
                            onclick={() => onToggleReceivePause(item.inviteId, item.name)}
                          />
                        </div>
                      {/if}
                    </div>
                  {/if}
                </div>
              {:else}
                <!-- 自己发出去的文件：左侧文件名 / 大小 / 状态，右侧在传时是一颗停止圆环
                     （一对一 = 这台自己的；群发 / 群聊 = 整批还有台在等就在）。整块左边那块
                     是一颗按钮：源文件就在这台机器上，点它直接开那一份（零拷贝）；路径是选文件
                     那一刻记下的，所以传着的时候也点得开。 -->
                {@const fState = chat.fileStatusText(item, directPeer)}
                {@const stoppable = chat.outgoingStoppable(item, directPeer)}
                <div
                  class="chat-bubble chat-bubble-file"
                  class:chat-bubble-media={!!item.path && isImageMsg(item)}
                  class:draggable={!!dragSrc}
                  title={dragSrc ? t('可拖到{target}', { target: fileManagerLabel() }) : undefined}
                  use:dragOut={{ source: dragSrc, onMessage: onToast }}
                >
                  {#if item.path && isImageMsg(item)}
                    <!-- 自己发出去的一张图：同样在气泡里摊开（点开是大图）。源文件就在这台机器上，
                         读不出来时退回文件行；非 Live 用系统程序打开，Live 一律进应用内查看器
                         （静态主图失败时仍可尝试播放追加 MP4）。实况照片走静态主图通道。 -->
                    <ImagePreview
                      path={item.path}
                      label={item.name}
                      live={item.kind === 'file' && item.live}
                      flush
                      dragHandle={!!dragSrc}
                      dragTitle={dragThumbTitle(!!dragSrc)}
                      onopen={() => (viewing = item)}
                      onlayout={onImageLayout}
                    >
                      <button
                        class="cf-open"
                        type="button"
                        data-drag-handle={dragSrc ? 'true' : undefined}
                        title={dragSrc
                          ? (item.kind === 'file' && item.live
                            ? t('看大图：{label} · 可拖到{target}', {
                                label: item.name,
                                target: fileManagerLabel(),
                              })
                            : t('打开本机的「{name}」 · 可拖到{target}', {
                                name: item.name,
                                target: fileManagerLabel(),
                              }))
                          : (item.kind === 'file' && item.live
                            ? t('看大图：{label}', { label: item.name })
                            : t('打开本机的「{name}」', { name: item.name }))}
                        onclick={() => {
                          if (item.kind === 'file' && item.live) viewing = item;
                          else onOpenFile(item);
                        }}
                      >{@render fileBubbleBody(item, fState)}</button>
                    </ImagePreview>
                  {:else if item.path}
                    <button
                      class="cf-open"
                      type="button"
                      data-drag-handle={dragSrc ? 'true' : undefined}
                      title={dragSrc
                        ? t('打开本机的「{name}」 · 可拖到{target}', {
                            name: item.name,
                            target: fileManagerLabel(),
                          })
                        : t('打开本机的「{name}」', { name: item.name })}
                      onclick={() => onOpenFile(item)}
                    >{@render fileBubbleBody(item, fState)}</button>
                  {:else}
                    {@render fileBubbleBody(item, fState)}
                  {/if}
                  {#if stoppable}
                    <span class="cf-act">
                      <TransferRing
                        mode="send"
                        pct={item.pct}
                        name={item.name}
                        onclick={() => onStopSend(item)}
                      />
                    </span>
                  {/if}
                </div>
              {/if}
              <div class="chat-meta"><span class="num">{meta.when}</span>{#if meta.status}<span>· {meta.status}</span>{/if}</div>

              <!-- 群发：这条当时发给了谁、每台走到哪一步（逐台读副本的送达状态，不按当前名单猜）。 -->
              {#if thread.mode === 'broadcast' && item.fromMe}
                {@const per = chat.perDeviceOf(item)}
                {@const receipt = chat.receiptOf(item)}
                {#if receipt}
                  <div class="chat-receipt">
                    <span class="cr-head">{t('已送达 {a}/{b} 台', { a: receipt.delivered, b: receipt.total })}</span>
                    <span class="cr-list">
                      {#each per as p (p.peerId)}
                        <span
                          class="cr-dev"
                          class:off={p.state === 'off'}
                          class:pending={p.state === 'pending' || p.state === 'waiting'}
                          title="{chat.deviceNameOf(p.peerId)} · {p.label}"
                        >
                          <span class="cr-av">{chat.peerInitial(p.peerId)}</span>
                          <span class="cr-nm">{chat.deviceNameOf(p.peerId)}</span>
                          <span class="cr-ic">{#if p.state === 'ok'}{@render icCheck()}{:else}{@render icMinus()}{/if}</span>
                        </span>
                      {/each}
                    </span>
                  </div>
                {/if}
              {/if}
            </div>
          {/each}
          {#if hasLater}
            <div class="chat-earlier chat-later">
              <button class="chat-earlier-btn" type="button" onclick={() => void loadLater()}>
                {t('显示更新的消息（还有 {n} 条）', { n: items.length - visibleEnd })}
              </button>
            </div>
          {/if}
        {/if}
      </div>

      <div class="chat-compose-wrap">
        <button
          class="chat-to-latest"
          class:show={!pinned && items.length > 0}
          class:has-new={unseen > 0}
          type="button"
          aria-label={unseen > 0 ? t('{n} 条新消息', { n: unseen }) : t('回到最新消息')}
          title={unseen > 0 ? t('{n} 条新消息', { n: unseen }) : t('回到最新消息')}
          aria-hidden={pinned || items.length === 0}
          tabindex={pinned || items.length === 0 ? -1 : 0}
          onclick={() => void jumpToLatest()}
        >
          {#if unseen > 0}<span class="ctl-label">{t('{n} 条新消息', { n: unseen })}</span>{/if}
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 5v14" /><path d="m6 13 6 6 6-6" /></svg>
        </button>
        {#if !stickerPanelOpen && !attachOpen && !draftQuote && stickerTextActive}
          <div class="sticker-strip-wrap">
            <StickerStrip
              items={stickerSuggestions}
              resetKey={stickerSuggestionRev}
              loading={stickerSearching || stickerBqbPreparing}
              error={stickerSearchError}
              onSend={(item) => void sendStickerSuggestion(item)}
              onPreview={showSuggestionPreview}
              onPreviewEnd={endStickerHover}
            />
          </div>
        {/if}
        {#if draftQuote}
          {@const draftAuthor = chat.quoteDraftAuthorOf(draftQuote)}
          {@const draftName = chat.shortQuoteName(draftAuthor)}
          {@const draftImg = chat.quoteImagePath(draftQuote, items)}
          {@const draftLive = chat.quoteImageLive(draftQuote, items)}
          <!-- 输入行上方的引用预览：设备名在灰度框左侧外面，与消息里的两个气泡同一套排法。 -->
          <div class="chat-quote-draft" role="note">
            <span
              class="cqd-who"
              class:fading={draftName.faded}
              style={draftName.faded ? `--cq-fade:${draftName.fadeAt}%` : undefined}
              title={draftAuthor}
            >{draftName.text}</span>
            <div class="cqd-box" class:cq-image={draftImg}>
              {#if draftImg}
                <ImagePreview path={draftImg} label={draftQuote.text} live={draftLive} onlayout={onImageLayout}>
                  <span class="cqd-text">{draftQuote.text}</span>
                </ImagePreview>
              {:else}
                <span class="cqd-text">{draftQuote.text}</span>
              {/if}
            </div>
            <button
              class="cqd-x"
              type="button"
              aria-label={t('取消引用')}
              title={t('取消引用')}
              onclick={() => chat.clearQuoteDraft(thread.key)}
            >
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"><path d="M6 6l12 12M18 6 6 18" /></svg>
            </button>
          </div>
        {/if}
        <form
          class="chat-compose"
          class:bc={thread.mode === 'broadcast'}
          onsubmit={(e) => {
            e.preventDefault();
            void send();
          }}
        >
        <!-- 富输入区（`contenteditable`）：文字与图片**在同一行流里**，图可以夹在前后两段文字
             中间（需求要的就是这个顺序）。LocalSend 也走这一份：图片会进框，点发送才按
             图片消息发出去；图片也可以从右侧「＋」菜单选进来，文件/文件夹走同一个菜单的推送项。 -->
        <div
          class="chat-input cx"
          class:ls={localSendThread}
          bind:this={inputEl}
          contenteditable="true"
          role="textbox"
          tabindex="0"
          aria-multiline="true"
          spellcheck="false"
          data-empty="1"
          data-placeholder={thread.mode === 'broadcast'
            ? t('群发给 {n} 台设备…', { n: thread.participants.length })
            : thread.mode === 'group'
              ? t('在群里说一句…')
              : t('输入消息…')}
          aria-label={thread.mode === 'broadcast' ? t('输入要群发的消息') : thread.mode === 'group' ? t('输入群消息') : t('发送消息')}
          title={thread.mode === 'group'
            ? t('群里说的话，名册上的成员都会看到；图片也可以直接粘进来')
            : t('图片可以直接粘进来（{shortcut}），前后还能继续写文字', { shortcut: pasteShortcut() })}
          onbeforeinput={(e) => onBeforeInput(e)}
          oninput={(e) => void onInput(e)}
          onclick={onComposerClick}
          onmousedown={(e) => {
            if ((e.target as HTMLElement | null)?.closest?.('.cx-live')) e.preventDefault();
          }}
          oncompositionstart={() => onComposition(true)}
          oncompositionend={() => onComposition(false)}
          onpaste={onPaste}
          onkeydown={(e) => {
            // Shift+回车留给换行（这一版输入区支持多行），回车是发送。
            if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) {
              e.preventDefault();
              void send();
            } else {
              deleteChipOnKey(e);
            }
          }}
        ></div>
        <button
          class="chat-plus"
          class:bc={thread.mode === 'broadcast'}
          class:on={attachOpen || stickerPanelOpen}
          type="button"
          bind:this={plusBtn}
          aria-label={t('发送方式')}
          title={t('发送方式')}
          aria-expanded={attachOpen || stickerPanelOpen}
          aria-controls="convo-attach-menu"
          onmousedown={(e) => e.preventDefault()}
          onclick={toggleAttach}
        >
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><path d="M12 5v14M5 12h14" /></svg>
        </button>
        <!-- 「＋」的发送方式菜单（桌面端两项）：图片进输入区当草稿，文件与文件夹立即推送。
             锚在加号上方、浮在消息区上；不压消息区、不改输入行高度，点外面 / Esc 收起。
             这是一层**非模态**菜单：没有遮罩压暗，也没有标题/关闭键 —— 它只回答"发什么"。 -->
        {#if attachOpen}
          <div class="attach-menu" id="convo-attach-menu" role="group" aria-label={t('发送方式')}>
            <p class="attach-note">
              {liveTargets.length > 0
                ? t('图片插入输入框；文件类立即发送')
                : t('没有在线设备；图片仍可插入输入框')}
            </p>
            <button class="attach-cell" type="button" onclick={() => void pickAttachImages()}>
              <span class="attach-ic image">
                <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="3.5" y="5" width="17" height="14" rx="2.2" /><circle cx="9" cy="10" r="1.6" /><path d="m5 17 4.5-4.5L13 16l3-2.5L20.5 18" /></svg>
              </span>
              <span class="attach-lbl">{t('图片')}</span>
            </button>
            <button class="attach-cell" type="button" onclick={openStickerPanel}>
              <span class="attach-ic sticker">
                <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="8.5" /><path d="M8.5 10.2h.01M15.5 10.2h.01" /><path d="M8.2 14.2c.9 1.4 2.2 2.2 3.8 2.2s2.9-.8 3.8-2.2" /></svg>
              </span>
              <span class="attach-lbl">{t('表情')}</span>
            </button>
            <button
              class="attach-cell"
              type="button"
              disabled={liveTargets.length === 0}
              onclick={sendFilesFromMenu}
            >
              <span class="attach-ic folder">
                <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M3 7.5A2 2 0 0 1 5 5.5h4l2 2.4h6a2 2 0 0 1 2 2v8.6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z" /></svg>
              </span>
              <span class="attach-lbl">{t('文件与文件夹')}</span>
            </button>
          </div>
        {/if}
        <button
          class="chat-send"
          class:bc={thread.mode === 'broadcast'}
          type="submit"
          aria-label={thread.mode === 'broadcast' ? t('群发消息') : t('发送消息')}
          title={thread.mode === 'group' ? t('发送到群里') : ''}
          disabled={!canSend}
        >
          {#if thread.mode === 'broadcast'}
            {@render icBc()}
          {:else}
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M12 19V6" /><path d="M6 12l6-6 6 6" /></svg>
          {/if}
        </button>
        </form>
        {#if attachOpen}
          <!-- 点外面收起：透明全屏按钮，**只**负责关菜单。用 click（不是 pointerdown）——
               遮罩留到这一击走完再消失，底下的消息/发送键不会在同一击里被再点一次。 -->
          <button
            class="attach-scrim"
            type="button"
            tabindex="-1"
            aria-label={t('关闭')}
            onmousedown={(e) => e.preventDefault()}
            onclick={() => closeAttach()}
          ></button>
        {/if}
        {#if stickerPanelOpen}
          <!-- 表情底板：与「＋」菜单同一层浮在输入行上方，不改变输入行/消息区高度。
               遮罩只负责点外收起；加号压在遮罩上，第二次点它是 toggleSticker（见 toggleAttach）。 -->
          <div class="sticker-pop">
            <StickerTray
              items={stickerFavorites}
              loading={stickerFavoritesLoading}
              error={stickerFavoritesError}
              onAdd={() => void addStickerFromPicker()}
              onSend={(item) => void sendSticker(item)}
              onDelete={deleteStickers}
              onPreview={showFavoritePreview}
              onPreviewEnd={endStickerHover}
              onClose={closeStickerPanel}
              onError={onToast}
            />
          </div>
          <button
            class="attach-scrim"
            type="button"
            tabindex="-1"
            aria-label={t('关闭')}
            onmousedown={(e) => e.preventDefault()}
            onclick={() => closeStickerPanel()}
          ></button>
        {/if}
        {#if stickerPreview}
          <StickerPreview
            items={stickerPreview.items}
            index={stickerPreview.index}
            modal={stickerPreview.modal}
            onIndex={moveStickerPreview}
            onClose={closeStickerPreview}
          />
        {/if}
      </div>
    </div>
  {/if}

  <!-- 拖入预告（F-111）：落点就是这条会话 —— 松手即推送，不再登记成共享项。
       盖一层浅底把底下的消息流压下去：这句话要读得清，`pointer-events: none` 让它不吃任何
       指针事件（拖动期间本来也收不到）。它只在该出现时挂上（`dropHot` 只在浮层开着、
       且已经进了某条会话时才为真，见 `App.dropInConvo`）。 -->
  {#if dropHot}
    <div class="drop-hint"><b>{t('松手即发送到这条会话')}</b></div>
  {/if}

  <!-- 「看大图」：会话里点一张图的缩略图就在这一层上摊开它（`viewing` 跟着会话走 ——
       换会话时上面那个 effect 会把它清掉，一张已经不属于这条会话的图不该还挂在屏幕上）。 -->
  {#if viewing && viewing.path !== undefined && viewing.path !== ''}
    <ImageViewer
      path={viewing.path}
      name={msgName(viewing)}
      live={viewing.kind === 'file' && viewing.live}
      onclose={() => (viewing = null)}
      onopenfile={() => {
        if (viewing) onOpenFile(viewing);
      }}
    />
  {/if}
</section>

<style>

  /* 可拖到系统文件管理器 / 其他应用的会话气泡：空白区域给一个抓手光标；
     内部的打开按钮仍是 pointer / zoom-in，点击语义不变（与文件页的打开光标一致）。 */
  .chat-bubble.draggable,
  .invite-card.draggable { cursor: grab; }

  /* 群聊的补拉缺口：与群发那条单向台账（全局 `.chat-ledger`）同一副骨头 —— 两侧细线夹一行
     小字 —— 但不借它的颜色：那套橙色是"群发"的语义色，这里只是"少了几条"的如实交代，
     用中性灰，读作提示而不是模式标记。 */
  .chat-sync { display: flex; align-items: center; gap: 8px; padding: 4px 2px 2px; }
  .chat-sync .cs-line { flex: 1; height: 1px; background: var(--border); }
  .chat-sync .cs-txt {
    flex: none; font-family: var(--font-body); font-variant-numeric: tabular-nums; font-size: var(--fs-micro);
    letter-spacing: var(--ls-caps); color: var(--muted);
  }

  /* 群邀请卡长在详情头顶：`.invite-card`（全局）自带边框与底色，这里只补它需要的落位与
     内边距 —— 贴着浮层左右边缘会长得像个横幅。 */
  .invite-strip { flex: none; display: grid; gap: 8px; padding: 10px 12px 0; }
  /* 详情里那一份（`.conv-headgroup` 内）：下面是收件人栏，补掉底边距，别两张卡贴在一起。 */
  .invite-strip.inhead { padding-bottom: 10px; }

  /* 群聊的发言人行：只在换人说话时插一行（头像字 + 名字）。三种语义色按设备 id 哈希取，
     用的是本机主色 / 成功色 / 群发暖色（`--accent` / `--ok` / `--bc`）—— 与"这是谁"无关，
     只负责把几个发言人一眼分开，且改名字不会换色。 */
  .chat-who { display: flex; align-items: center; gap: 5px; margin: 1px 2px 4px; }
  .chat-who .cw-av {
    flex: none; width: 18px; height: 18px; border-radius: 6px;
    display: grid; place-items: center;
    font-family: var(--font-display); font-size: var(--fs-badge); font-weight: var(--fw-semibold);
    color: var(--surface);
  }
  .chat-who .cw-nm { font-family: var(--font-display); font-size: var(--fs-xxs); font-weight: var(--fw-semibold); }
  .chat-who.sp-0 .cw-av { background: var(--accent-deep); }
  .chat-who.sp-0 .cw-nm { color: var(--accent-deep); }
  .chat-who.sp-1 .cw-av { background: var(--ok); }
  .chat-who.sp-1 .cw-nm { color: var(--ok-deep); }
  .chat-who.sp-2 .cw-av { background: var(--bc-deep); }
  .chat-who.sp-2 .cw-nm { color: var(--bc-deep); }
</style>