<script lang="ts">
  import * as chat from "$lib/stores/chat.svelte";
  import type { ChatItem, Receipt } from "$lib/stores/chat.svelte";
  import type { ChatFileMsg, ChatQuote } from "$lib/types";
  import * as devices from "$lib/stores/devices.svelte";
  import Icon from "$lib/components/Icon.svelte";
  import EmptyState from "$lib/components/EmptyState.svelte";
  import GroupInviteCard from "$lib/components/GroupInviteCard.svelte";
  import FileIcon from "$lib/components/FileIcon.svelte";
  import * as store from "./store.svelte";
  import * as api from "$lib/api";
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
  } from "$lib/composer";
  import { createComposerDraftController } from "$lib/composerDraft";
  import ImagePreview from "$lib/components/ImagePreview.svelte";
  import ImageViewer from "$lib/components/ImageViewer.svelte";
  import { centerInScroller, resolveJumpPin, unreadDividerInView } from "$lib/scroll";
  import TransferRing from "$lib/components/TransferRing.svelte";
  import MessageActionsPopover from "./components/MessageActionsPopover.svelte";
  import { t } from "$lib/i18n.svelte";
  import { getSettings } from "$lib/stores/settings.svelte";
  import StickerTray from "$lib/components/StickerTray.svelte";
  import StickerStrip from "$lib/components/StickerStrip.svelte";
  import StickerPreview from "$lib/components/StickerPreview.svelte";
  import * as stickers from "$lib/stores/stickers.svelte";
  import type { PickedFile, StickerItem, StickerPreviewItem, StickerResult } from "$lib/types";
  import { onDestroy, tick, untrack } from "svelte";
  import { CHAT_PAGE_SIZE } from "$lib/listPage";

  let { convoKey }: { convoKey: string } = $props();

  // 外壳只在 `activeThread()` 非空时才挂这个组件（`store.openChatKey()` 就是它），所以这里把
  // 那几个字段拆开用 —— 模板里不用到处判空；键失效时它们落到"空会话"的默认值，界面自己退回列表。
  const thread = $derived(chat.activeThread());
  const mode = $derived(thread?.mode ?? "direct");
  const participants = $derived(thread?.participants ?? []);
  /** 这条 direct 会话的对端（LocalSend 只可能是 direct）。 */
  const activePeer = $derived(mode === "direct" ? devices.deviceById(participants[0]) : undefined);
  /**
   * LocalSend 会话：复用 direct 外壳和富输入区；发送侧走
   * `chat.sendLocalSendComposer`（文字/图片按框里的顺序各发一条 LocalSend 消息）。
   * 没有已读/长连接。
   */
  const localSendThread = $derived(
    mode === "direct" &&
      (activePeer?.transport === "localsend" || participants[0]?.startsWith("ls-")),
  );
  const items = $derived(chat.itemsOf(convoKey));
  const unreadMark = $derived(chat.unreadMarkOf());
  const canJumpUnread = $derived(!!unreadMark && items.some((item) => item.id === unreadMark.id));
  /**
   * 打开会话落底后量过：第一条未读分隔线已经完整落在聊天记录视口内（消息不多、一屏放得下）
   * 时不显示「跳到第一条未读」。只在打开/换会话并落底时量一次，不随滚动来回切换整行高度。
   */
  let unreadInView = $state(false);
  const showUnreadJump = $derived(canJumpUnread && !unreadInView);
  /** 会话记录真正窗口化：最多挂 2 页（240 条），滚到上下边缘换窗并保持滚动锚点。 */
  const CHAT_RENDER_MAX = CHAT_PAGE_SIZE * 2;
  let windowStart = $state(0);
  let windowEnd = $state(0);
  let windowThreadKey = "";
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
  /**
   * 最后一条的 id。吸底只认它：`items` 每次快照都是新数组，读 `.length` 看着像“只在条数变了
   * 才跑”，实际依赖的是数组身份 —— 文件进度、图片路径这些同长度更新也会把滚动拽回底部。
   */
  const tail = $derived(items.length ? items[items.length - 1].id : "");

  // 换会话（或首帧快照刚到）时把可见窗口落到最近一段；默认落底并标已读，未读分隔线保留，
  // 需要时由顶部「跳到第一条未读」展开旧的窗口。
  $effect.pre(() => {
    const key = convoKey;
    const list = items;
    if (!key) {
      windowThreadKey = "";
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

  let logEl = $state<HTMLDivElement | null>(null);
  /** 上翻历史期间收到的入站消息数量（“回到最新消息”按钮上的数字）。 */
  let unseen = $state(0);
  let trackedThread = "";
  let trackedTail = "";
  let pinnedThread = "";
  let inputEl = $state<HTMLDivElement | null>(null);
  /** 输入区代际：会话切换 / 输入框重建时递增，旧发送回调与旧输入事件不得碰新会话 DOM。 */
  let composerEpoch = 0;
  /** 输入行右侧那颗「＋」展开的发送方式菜单。 */
  let attachOpen = $state(false);
  /** 发送中闸门：回车自动重复/快速双击不会把同一份草稿发两遍。 */
  let sending = $state(false);
  /** 「表情」底板（收藏 / 添加 / 管理）是否开着；与「＋」菜单互斥。 */
  let stickerPanelOpen = $state(false);
  /** 输入法组合中：组合期间不查表情，避免把拼音当 query。 */
  let composing = $state(false);
  /** 设置里的「联网补足」：只控制斗图啦，本地 ChineseBQB 始终查。 */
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
  /** 大图预览：桌面 hover 是临时层，安卓长按是 modal。 */
  let stickerPreview = $state<{
    items: StickerPreviewItem[];
    index: number;
    modal: boolean;
  } | null>(null);
  /** 打开菜单那一刻输入区里的光标/选区（「图片」选完按原位置插）。不参与渲染。 */
  let savedAttachRange: Range | null = null;
  /** 正开着大图的那条（点缩略图进去，见 `ImageViewer`；`null` = 没开）。 */
  let viewing = $state<ChatItem | null>(null);
  /** 刚点引用块跳过去的那条（闪一下；`''` = 没在闪）。 */
  let jumpId = $state("");
  let jumpTimer: ReturnType<typeof setTimeout> | undefined;
  /** 已经消费过的「查找聊天记录」跳转请求序号（防同一次请求被重复执行）。 */
  let handledJumpSerial = 0;
  /** 跳转滚动序号：旧的平滑滚动收尾不能覆盖新一次跳转的吸底状态。 */
  let jumpScrollSeq = 0;
  /**
   * 正在认领输入法剪贴板塞进输入框的图（见 `composer.adoptDomImages`）—— 挡住重入。
   * 按「会话键 + 输入元素 + 代际」绑定，跨会话并发 `input` 互不阻塞。
   */
  const adoptGate = createAdoptionGate();
  const draftCtl = createComposerDraftController({
    store: {
      versionOf: (key) => chat.draftVersionOf(key),
      segsOf: (key) => chat.draftSegsOf(key),
      restoreOf: (key) => chat.draftRestoreOf(key),
      setSegs: (key, segs) => chat.setDraftSegs(key, segs),
    },
    currentKey: () => convoKey,
    currentEl: () => inputEl,
    currentEpoch: () => composerEpoch,
    isComposing: (target) => composing || composerIsComposing(target.el, target),
    isBusy: (target) => adoptGate.isBusy(target),
    markEmpty: () => markEmpty(),
    restoreCaret: (el) => restoreComposerCaret(el),
  });

  /** 输入区里有没有值得发的东西（文字或图，见 `lib/composer.ts`）。 */
  const canSend = $derived(chat.draftHasContent(convoKey));
  /** 输入区上方那条引用预览（按会话存，切会话跟着换）。 */
  const draftQuote = $derived(chat.quoteDraftOf(convoKey));

  // 这一份查**两份表**（`deviceById`）：设备页列不出来的那几台（离线 + 未绑定 + 没被 mDNS
  // 看见，可会话还在）也得算进来。
  const peers = $derived(devices.devicesById(participants));
  /**
   * 此刻能推的那几台：与 `sendFilesToConvo` 同一条判据（OrbDrop 离线可排队，LocalSend 需在线）。
   * 「＋」菜单里的文件 / 文件夹 / 应用靠它置灰；图片永远可用 —— 它只是进草稿，不发网络。
   */
  const liveCount = $derived(
    peers.filter((d) => d.online || d.transport !== "localsend").length,
  );
  /** 待确认的群邀请：与桌面端会话详情顶部同一条，停在别的会话里也不至于看不到。 */
  const pendingGroups = $derived(chat.pendingGroups());
  /** 群聊里后端已知缺着的消息条数（来源设备离线）；> 0 时在消息流顶部如实报一句。 */
  const missing = $derived(
    mode === "group" && thread ? (chat.groupOf(thread.id)?.missing ?? 0) : 0,
  );
  const declinedIds = $derived(
    mode === "group" && thread ? chat.groupDeclinedIds(thread.id) : [],
  );

  /** 收件人栏一枚成员胶囊需要的信息（与桌面 `ConvoPanel` 的 `.recip-chip` 同一套判据）。 */
  function recipientInfo(peerId: string) {
    const rosterName =
      mode === "group" && thread
        ? chat.groupOf(thread.id)?.members.find((m) => m.id === peerId)?.name.trim() ?? ""
        : "";
    const label = devices.peerShortName(peerId, rosterName || chat.deviceNameOf(peerId));
    const refused = declinedIds.includes(peerId);
    const chip = devices.deviceInteractionChip(devices.deviceById(peerId));
    const stateLabel = chip?.label ?? t("未配对");
    return { label, refused, chip, stateLabel };
  }

  /** 收件人栏上的 ✕：只改本机名册，不是踢人；与桌面 `ConvoPanel.dropRecipient` 同一条文案。 */
  async function dropParticipant(peerId: string): Promise<void> {
    const th = thread;
    if (!th) return;
    try {
      const res = await chat.removeParticipant(th.key, peerId);
      if (!res) return;
      store.toast(
        res.dissolved
          ? res.remaining
            ? t("参与者只剩一台，已退回一对一会话")
            : t("这台设备已经不在设备表里了，会话已关闭")
          : t("已从收件人移除「{name}」（不是踢人，对方不会收到任何通知）", { name: res.name }),
      );
    } catch (e) {
      store.toast(e instanceof Error ? e.message : String(e));
    }
  }

  async function joinPendingGroup(id: string): Promise<void> {
    try {
      await chat.joinGroup(id);
      // joinGroup 自己打开了群，但没走 hash 路由；补上 hash，返回键才会落回会话列表。
      const key = chat.activeThread()?.key;
      if (key) store.navigateChat(key);
    } catch (e) {
      store.failed(t("加入群聊"), e);
    }
  }

  async function dismissPendingGroup(id: string): Promise<void> {
    try {
      await chat.dismissGroup(id);
    } catch (e) {
      store.failed(t("拒绝群邀请"), e);
    }
  }

  /** 发言人的设备 id：群消息带 `from`，本机内存里的文件消息带 `peerId`（群里的文件只会是本机发的）。 */
  function speakerOf(item: ChatItem): string {
    if (item.kind === "file") return item.peerId;
    return "from" in item ? item.from : "";
  }

  /**
   * 发言人的显示名（F-101：**备注优先**）：有备注就是备注本身，没有备注才用消息里那个
   * 对端自报的名字（群成员不一定在本机设备表里，`deviceNameOf` 兜底）。
   * 颜色**不**跟着它走（名字可改），见 `speakerIndex`。
   */
  function speakerName(item: ChatItem): string {
    const remark = devices.deviceRemarkOf(speakerOf(item));
    if (remark) return remark;
    if (item.kind === "text" && item.fromName) return item.fromName;
    return chat.deviceNameOf(speakerOf(item));
  }

  /**
   * 一条消息底下那行小字（原型 `msgHTML` 里的 `meta`；`chat.clock` = 只写 `HH:MM`，
   * 日期由消息流上方的分隔条统一承担）。
   *
   * 与桌面端 `ConvoPanel.metaParts` 同一套：**别人发的只写时刻** —— 一对一标题就是那台设备
   * （备注优先），群聊的发言人在上面那行 `.who` 里；这里再写一遍名字纯属重复。
   */
  function metaParts(item: ChatItem): { when: string; status: string } {
    const when = chat.clock(item.at);
    if (!item.fromMe) return { when, status: "" };
    // 群发那条视图里只有"我发出去的"：没有"某台的送达状态"可言，逐台都在下面那张回执卡里。
    if (mode === "broadcast") return { when, status: "" };
    // 群聊是共享的一条消息流，没有"各台各一份副本"那套账 —— 逐台走群自己那行小字。
    const status = mode === "group"
      ? chat.groupReceiptText(item, chat.groupDeclinedIds(thread?.id ?? ""))
      : chat.deliveryText(participants[0], item);
    return { when, status: status || "" };
  }

  /** 相邻两条是否换了日期：是的话在上方插一条日期分隔。 */
  function dayChanged(list: ChatItem[], i: number): boolean {
    return i === 0 || chat.dayKey(list[i].at) !== chat.dayKey(list[i - 1].at);
  }

  /** 文件气泡里那句状态（原型 `fileStatus`）。 */
  function fileStatus(item: ChatItem): string {
    if (item.kind !== "file") return "";
    // 一对一那条视图只写"这一台自己的"状态；群发那条视图写整批（逐台另有回执卡）。
    return chat.fileStatusText(item, mode === "direct" ? participants[0] : "");
  }

  /**
   * 这条文件消息是不是一张**能在会话里摊开看的图**：按扩展名判（与后端 `paste::mime_of`
   * 同一份名单）。文件夹不是；认不出来的扩展名也不是（那种气泡还是老样式）。
   */
  function isImageMsg(item: ChatItem): boolean {
    return isImageFileMsg(item);
  }

  /** 一条消息的显示名：文件消息与图片消息都有 `name`，都没有时写「图片」。 */
  function msgName(item: ChatItem): string {
    return item.kind === "file" ? item.name : item.name ?? t("图片");
  }

  /**
   * 回执卡第一行：原型是 `已送达 n/m 台 · k 台离线`。
   * 真实的"排队等对端上线"（`waiting`）与"没成"（`offline`）是两档 —— 不单列一档就会漏报，
   * 让人以为剩下那几台都送到了。
   */
  function receiptHead(r: Receipt): string {
    const delivered = r.delivered;
    const total = r.total;
    if (r.offline && r.waiting) {
      return t("已送达 {delivered}/{total} 台 · {offline} 台离线 · {waiting} 台等待发送", {
        delivered,
        total,
        offline: r.offline,
        waiting: r.waiting,
      });
    }
    if (r.offline) {
      return t("已送达 {delivered}/{total} 台 · {offline} 台离线", {
        delivered,
        total,
        offline: r.offline,
      });
    }
    if (r.waiting) {
      return t("已送达 {delivered}/{total} 台 · {waiting} 台等待发送", {
        delivered,
        total,
        waiting: r.waiting,
      });
    }
    return t("已送达 {delivered}/{total} 台", { delivered, total });
  }

  /**
   * 发出去这一整条。**顺序与分段都在 store 里**（`chat.sendComposer`）：输入区里可能是
   * "一段文字 / 一张图 / 又一段文字"，它按框里的顺序一条条落成消息 —— 图片夹在中间时，
   * 发送方与接收方排出来的顺序是同一个（见那段说明里的"为什么不能让后端各取各的现在"）。
   *
   * 这里只管界面上的两件事：把输入区重画成 store 里剩下的那几段，以及报结果。
   */
  async function send(): Promise<void> {
    if (sending) return;
    // 回车/发送键落在「＋」菜单还开着的时候（硬件键盘可以不经过遮罩）：发消息就把菜单收掉。
    if (attachOpen) closeAttach();
    stickers.clearSuggestions();
    stickerTextActive = false;
    sending = true;
    const key = convoKey;
    const el = inputEl;
    const target: ComposerTarget | null = el ? { key, el, epoch: composerEpoch } : null;
    try {
      const before = chat.draftSegsOf(key);
      const pending = localSendThread
        ? chat.sendLocalSendComposer(key)
        : chat.sendComposer(key);
      // sendComposer 同步把本次分段/引用从草稿移出（提交分离）：立即重画输入区，发送期间
      // 用户输入的是全新草稿。
      const committed = chat.draftSegsOf(key) !== before;
      if (
        committed &&
        target &&
        composerTargetAlive(target, convoKey, inputEl, composerEpoch)
      ) {
        draftCtl.paintCurrent();
        target.el.focus();
        setCaretEnd(target.el);
      }
      const res = await pending;
      // 只有仍停在本会话、同一代输入区时才触发失败恢复合入；切换会话后旧回调不碰新 DOM
      // （用户切回原会话时由草稿外部版本通知 + 会话切换重画加载最新草稿）。
      if (
        res?.failed &&
        target &&
        composerTargetAlive(target, convoKey, inputEl, composerEpoch)
      ) {
        draftCtl.applyExternalDraft(target, chat.draftVersionOf(key));
      }
      if (!res) return;
      if (res.failed) {
        // **发失败不清草稿**：没发出去的那几段原样还在输入区里，用户不用重打一遍
        // （原型是 mock 不会失败，真发不出去还把刚打的字抹掉，用户得重打一遍）。
        store.toast(
          t("有 {n} 项没发出去：{error}", {
            n: res.failed,
            error: res.error ?? t("原因不明"),
          }),
          "x",
        );
        return;
      }
      if (res.images && !res.texts) store.toast(t("已发送 {n} 张图片", { n: res.images }), "file");
    } catch (e) {
      store.failed(t("发送"), e);
    } finally {
      sending = false;
    }
  }

  function onKey(e: KeyboardEvent): void {
    // 中文/日文输入法里那下回车是"上屏"，不是"发送"（原型同款判断）。
    // Shift+回车留给换行（这一版输入区支持多行）。
    if (e.key === "Enter" && !e.shiftKey && !e.isComposing) {
      e.preventDefault();
      void send();
      return;
    }
    // 退格/向前删图片芯片：软键盘走 onBeforeInput，硬件键/直接给 Backspace/Delete 的输入法走这里兜底。
    if (
      (e.key === "Backspace" || e.key === "Delete") &&
      !e.isComposing &&
      !e.ctrlKey &&
      !e.metaKey &&
      !e.altKey &&
      e.keyCode !== 229
    ) {
      const el = inputEl;
      const forward = e.key === "Delete";
      if (
        el &&
        !composing &&
        (forward ? deleteComposerChipForward(el) : deleteComposerChipBackward(el))
      ) {
        e.preventDefault();
        draftCtl.syncDraft({ key: convoKey, el, epoch: composerEpoch });
        scheduleStickerSuggest();
      }
    }
  }

  /**
   * `beforeinput`：Android WebView 的软键盘退格/向前删除（`deleteContentBackward` /
   * `deleteContentForward`）不会删除 `contenteditable="false"` 的图片芯片。紧邻光标的是
   * 芯片时自己删掉并同步草稿；相邻是普通文字时返回 false，交给浏览器默认按字删除。
   */
  function onBeforeInput(e: InputEvent): void {
    const el = inputEl;
    if (!el) return;
    const backward = e.inputType === "deleteContentBackward";
    const forward = e.inputType === "deleteContentForward";
    if (!backward && !forward) return;
    if (composing || e.isComposing || composerIsComposing(el)) return;
    if (!(forward ? deleteComposerChipForward(el) : deleteComposerChipBackward(el))) return;
    e.preventDefault();
    draftCtl.syncDraft({ key: convoKey, el, epoch: composerEpoch });
    scheduleStickerSuggest();
  }

  /** 输入区那句占位文案的判据（`:empty` 认不出"只剩一个空文本节点"的框，见 `mobile.css`）。 */
  function markEmpty(): void {
    const el = inputEl;
    if (el) el.dataset.empty = chat.draftHasContent(convoKey) ? "0" : "1";
  }

  /**
   * `input`：**手机这条路上，图就是从这儿进来的** —— 输入法剪贴板往输入框里插图时不会走
   * `paste` 事件，它是直接往 `contenteditable` 里插一个 `<img>`（`content://` / `data:` /
   * `blob:` 都见过）。先认领（落成暂存文件、换成我们自己那张有路径的图），再同步草稿。
   *
   * 光标位置也在这里照看：认领会替换掉那个节点，替换完把光标放回它后面 —— 不然用户接着打的
   * 字会跑到框首去（图前那一段文字就废了）。
   */
  async function onInput(ev?: Event): Promise<void> {
    endStickerHover();
    if (attachOpen) closeAttach();
    const el = inputEl;
    if (!el) return;
    const target: ComposerTarget = { key: convoKey, el, epoch: composerEpoch };
    if (isStaleCompositionInput(el, target, ev as CompositionInputLike | undefined)) {
      // 旧会话组合尾部的 input：拒绝写入新会话 DOM/草稿；当前目标未被占用时按草稿重画恢复。
      if (composerTargetAlive(target, convoKey, inputEl, composerEpoch) && !adoptGate.isBusy(target)) {
        paintWhenNotComposing(el, paintComposer, target);
      }
      return;
    }
    if (!adoptGate.begin(target)) {
      adoptGate.noteInput(target); // 同一输入区认领中：记为待重扫，当前认领结束后循环认领
      return;
    }
    let adopted = false;
    try {
      adopted = await adoptDomImages(
        el,
        (msg) => store.toast(msg, "x"),
        () => composerTargetAlive(target, convoKey, inputEl, composerEpoch),
        {
          takePendingInput: () => adoptGate.takePendingInput(target),
          allowPairedLive: !localSendThread,
        },
      );
    } finally {
      adoptGate.end(target);
    }
    if (!composerTargetAlive(target, convoKey, inputEl, composerEpoch)) return;
    if (adopted) setCaretEnd(el);
    draftCtl.finishAfterWork(target);
    scheduleStickerSuggest();
  }

  /** 点图片芯片上的 LIVE 徽标：只切换这一张是否发送实况，并同步草稿。 */
  function onComposerClick(e: MouseEvent): void {
    const target = e.target as HTMLElement | null;
    const btn = target?.closest?.(".cx-live");
    const el = inputEl;
    if (!btn || !el || !el.contains(btn)) return;
    e.preventDefault();
    e.stopPropagation();
    if (toggleLiveSendChip(btn) === null) return;
    draftCtl.syncDraft({ key: convoKey, el, epoch: composerEpoch });
  }

  /** `Ctrl+V` / 长按粘贴里带图时（浏览器那条路给的是字节，安卓给的多半是 `<img>`）：两条都认。 */
  function onPaste(e: ClipboardEvent): void {
    const el = inputEl;
    if (!el) return;
    const files = imageFiles(e.clipboardData);
    if (!files.length) return; // 纯文字：交给默认粘贴，`input` 会同步草稿
    const target: ComposerTarget = { key: convoKey, el, epoch: composerEpoch };
    e.preventDefault();
    adoptGate.beginWork(target);
    void (async () => {
      try {
        await insertImages(el, files, (msg) => store.toast(msg, "x"), {
          alive: () => composerTargetAlive(target, convoKey, inputEl, composerEpoch),
        });
      } catch (e) {
        if (composerTargetAlive(target, convoKey, inputEl, composerEpoch)) store.toast(String(e), "x");
      } finally {
        adoptGate.endWork(target);
      }
      if (!composerTargetAlive(target, convoKey, inputEl, composerEpoch)) return;
      draftCtl.finishAfterWork(target);
    })();
  }

  /**
   * 点一条收完的文件气泡 = 交给系统打开它（`.apk` 落到系统安装器上 —— 后端按扩展名给 MIME，
   * 见 `docs/p1-implementation.md` §20）。
   *
   * 与「文件」页收件行那张操作表里的「打开」是同一个落点（`api.openPath`），只是这里少走一层
   * 表：在会话里点那一下就是想开它。还没有落盘路径的（在传、拒了、失败了）点不动 —— 气泡压根
   * 不是按钮（见模板里那个 `{#if item.path}`）。
   */
  async function openFile(item: ChatItem): Promise<void> {
    // 文件消息与**图片消息**（图片是消息内容那一档）都有 `path`：交给系统打开本机这一份。
    // 图片要带上显示名：盘上那份是封装过的 `<消息 id>.bin`，后端会解封装、按这个名字与
    // 文件头里的真实扩展名落一份缓存副本，否则系统拿到的是一个打不开的 `.bin`。
    if (!item.path) return;
    try {
      await api.openPath(item.path, item.name ?? undefined);
    } catch (e) {
      store.failed(t("打开"), e);
    }
  }

  /**
   * 把大图那一份复制到系统相册（`ImageViewer` 的「保存到相册」）。
   *
   * **先收起大图再交给后端**：toast 的层级（`.toasts` z-index 60）在大图层（`.iv-layer`
   * 95）之下，不收起来那句「已保存到相册」用户根本看不见。保存的是**一份副本** ——
   * 会话里这条记录与它的文件都还在，删会话也不影响相册里的那一份。
   */
  function saveViewing(): void {
    const item = viewing;
    viewing = null;
    if (item?.path) void store.saveToPhone(item.path, msgName(item));
  }

  /**
   * 点自己发出去那条文件气泡右侧的停止圆环：取消这条推送（`store.stopOutgoingFile`）。
   * 界面不用自己改这条消息：随后那条 `push://batch` 会把这一台落成「已取消」。
   */
  async function stopSend(item: ChatItem): Promise<void> {
    if (item.kind !== "file") return;
    await store.stopOutgoingFile(item);
  }

  /**
   * 用户此刻是不是贴着底（阈值 2px 给像素取整留余量）。
   *
   * 图片的缩略图要等 `ImagePreview` 把 `<img>` 挂上才有最终高度 —— 那一下晚于吸底，
   * 只有当时确实在底部才该跟着再贴一次；用户已经翻上去看历史时不许把他拽走。
   */
  let pinned = $state(true);
  /**
   * 上一次滚动时的 `scrollTop` / `scrollHeight`（非响应式）：用来区分用户上翻与图片加载
   * 引起的滚动锚定。Android WebView 在占位图换成真图、多张图先后加载时，会一边改
   * `scrollHeight` 一边改 `scrollTop`；单看 `scrollTop` 变小会把这种布局回调误判成用户上翻，
   * 之后最后一张图加载完 `onImageLayout` 又因为 `pinned === false` 不再补吸底，打开会话就
   * 停在离底部差一张图高度的位置。高度同时变过 = 不是用户滚动。
   */
  let lastScrollTop = 0;
  let lastScrollHeight = 0;

  function rememberScroll(el: HTMLElement): void {
    lastScrollTop = el.scrollTop;
    lastScrollHeight = el.scrollHeight;
  }

  /** 滚到最底下。**没吸住之前不许动 `pinned`**：吸底本身触发的那次 `scroll` 会把它算回 true。 */
  function pinBottom(): void {
    const el = logEl;
    if (!el) return;
    el.scrollTop = el.scrollHeight;
    rememberScroll(el);
    pinned = true;
  }

  /** 打开 / 换会话落底后量一次：第一条未读分隔线已在屏幕范围内就不必再摆跳转入口。 */
  function measureUnreadInView(): void {
    const el = logEl;
    if (!el || !unreadMark) {
      unreadInView = false;
      return;
    }
    unreadInView = unreadDividerInView(el);
  }

  /**
   * 跳转定位收尾：按实际滚动位置重算吸底状态（与桌面 ConvoPanel 一致）。
   * 零位移 / 平滑结束不一定会派发 `scroll`，不能等 `onLogScroll` 纠正。
   */
  function settlePinnedAfterJump(el: HTMLElement): void {
    if (logEl !== el) return;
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
    const node = scroller.querySelector<HTMLElement>(".chat-unread");
    if (!node) return;
    const top = node.getBoundingClientRect().top - scroller.getBoundingClientRect().top + scroller.scrollTop;
    const max = scroller.scrollHeight - scroller.clientHeight;
    // 留出顶部粘性日期条的高度，避免未读分隔线滚到它下面被盖住（日期条是 sticky 的）。
    const day = scroller.querySelector<HTMLElement>(".chat-day");
    const pad = (day ? day.getBoundingClientRect().height : 0) + 10;
    scroller.scrollTop = Math.min(max, Math.max(0, top - pad));
    // 未读恰在当前窗口末端时完整时间线后面还有消息（hasLater）：统一按完整时间线判定吸底。
    settlePinnedAfterJump(scroller);
  }

  function visibleAnchor(el: HTMLElement): { id: string; offset: number } | null {
    const top = el.getBoundingClientRect().top;
    for (const node of el.querySelectorAll<HTMLElement>("[data-id]")) {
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
      const node = [...el.querySelectorAll<HTMLElement>("[data-id]")].find(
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
   * 图片缩略图是异步挂上来的：高度变高时浏览器的滚动锚定会把 `scrollTop` 往上推（或不动），
   * 那一刻离底变远**不代表用户翻上去了**。以前直接按距离判 `pinned`，锚定触发的那次
   * `scroll` 会把 `pinned` 误判成 false，后面几张图加载完就不再吸底，打开图片多的会话
   * 会停在半当中。只有 `scrollTop` 真的变小才说明是用户向上滚；否则保持吸底并在下一帧
   * 重新贴底。
   */
  function onLogScroll(): void {
    // 小气泡是贴着某一条气泡摆的：记录一滚，它指的位置就不对了 —— 直接收起
    //（也顺带避开“用户根本没在看它”的那一次：任何滚动都不该留下一个错位的浮层）。
    closeMessageActions();
    const el = logEl;
    if (!el) return;
    const top = el.scrollTop;
    const prev = lastScrollTop;
    const height = el.scrollHeight;
    const layoutChanged = height !== lastScrollHeight;
    lastScrollTop = top;
    lastScrollHeight = height;
    const atBottom = height - el.clientHeight - top <= 2;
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
        // 图片/占位高度变化引起的滚动锚定，不是用户上翻：保持吸底意图，下一帧补回底部。
        if (pinned) {
          requestAnimationFrame(() => {
            if (pinned) pinBottom();
          });
        }
        return;
      }
      pinned = false;
      if (top <= 32) void loadEarlier();
    } else if (pinned) {
      requestAnimationFrame(() => {
        if (pinned) pinBottom();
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
    el.scrollTo({ top: el.scrollHeight, behavior: "smooth" });
  }

  /**
   * 点消息上方的引用块：滚回被引用的那一条并闪一下。
   * 原消息可能已经被裁掉 / 清空 / 本来就不在本机：那时如实说一句，引用块照旧显示。
   */
  async function jumpToMessage(id: string, text = "", instant = false): Promise<void> {
    const jumpSeq = ++jumpScrollSeq;
    let targetIndex = items.findIndex((item) => item.id === id);
    if (targetIndex < 0 && text.trim()) {
      const wanted = text.trim();
      targetIndex = items.findIndex((item) => chat.copyTextOf(item).trim() === wanted);
    }
    if (targetIndex >= 0 && (targetIndex < visibleStart || targetIndex >= visibleEnd)) {
      pinned = false;
      const start = Math.max(0, Math.min(targetIndex - 20, items.length - CHAT_RENDER_MAX));
      const end = Math.min(items.length, Math.max(start + CHAT_RENDER_MAX, targetIndex + 1));
      windowStart = start;
      windowEnd = end;
      await tick();
    }
    const nodes = logEl?.querySelectorAll<HTMLElement>("[data-id]");
    let target: HTMLElement | null = null;
    for (const node of nodes ?? []) {
      if (node.dataset.id === id) {
        target = node;
        break;
      }
    }
    // 文件消息的 id 两端不同（发送方 `file:<批次>:i`、接收方 `invite:<邀请 id>`）：
    // 按引用块里那段显示文字再找一遍，对端引用文件时也能跳回那条气泡。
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
      store.toast(t("原消息不在当前记录里"), "x");
      return;
    }
    // 只滚会话记录这一层：`scrollIntoView()` 会连外层一起滚（见 `$lib/scroll.ts`）。
    pinned = false;
    const scroller = logEl;
    if (scroller) {
      const { done } = centerInScroller(scroller, target, instant ? "auto" : "smooth");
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
      if (jumpId === flashId) jumpId = "";
    }, 1400);
  }

  // 查找聊天记录点结果：等这一屏挂载 / 窗口就绪后滚到目标消息并闪一下。
  // 从会话列表点进来时请求先到、这一屏后挂载；effect 读 chatJumpRequest() 会在挂载后接走。
  $effect(() => {
    const req = chat.chatJumpRequest();
    if (!thread || !req || req.key !== thread.key || !logEl) return;
    if (handledJumpSerial === req.serial) return;
    handledJumpSerial = req.serial;
    const serial = req.serial;
    void tick().then(() => {
      if (chat.chatJumpRequest()?.serial !== serial) return;
      if (!logEl) {
        chat.clearChatJump(serial);
        return;
      }
      void jumpToMessage(req.id, "", true).finally(() => chat.clearChatJump(serial));
    });
  });

  /** 图片缩略图挂上来了：高度差是这一刻才出现的，当时在底部就补一次吸底。 */
  function onImageLayout(): void {
    if (!pinned) return;
    requestAnimationFrame(() => {
      if (pinned) pinBottom();
    });
  }

  // ── 长按一条消息 = 引用 / 复制整条（移动端的"消息右键菜单"） ──────────────────
  //
  // 与设备行同一套手势（`DevicesTab.pressStart`）：自己计时，不用 `contextmenu`。
  // 消息里全是文字，WebView 的长按会先走去选文字 / 弹系统菜单，所以 `mobile.css` 把
  // `.msg` 的 `user-select` / `-webkit-touch-callout` 关掉了 —— 这条手势让位给动作小气泡。
  // 手指挪动超过 slop 就当成在滑记录，撤销这次按压；长按触发后紧跟的那次 click 不能
  // 再打开图片/文件（见 `pressEnd` / `onPressClick`）。
  const LONG_PRESS_MS = 500;
  const LONG_PRESS_SLOP = 8;
  /** 小气泡与消息气泡之间留的空隙（`--u` 的倍数：尾巴有 5u 长，空隙得比它大，否则会戳进气泡）。 */
  const POP_GAP_U = 8;
  /** 纵向动作菜单每一行的估量 + 上下内边距（`--u` 的倍数）：只用来判"这一侧放不放得下"，见 `openMessageActions`。 */
  const POP_ROW_U = 42;
  const POP_PAD_U = 12;

  let pressTimer: ReturnType<typeof setTimeout> | null = null;
  let pressFrom = { x: 0, y: 0 };
  let pressedItem: ChatItem | null = null;
  /** 被按住的那个节点：小气泡要贴着它摆（`getBoundingClientRect` 在计时结束时才量）。 */
  let pressedEl: HTMLElement | null = null;
  let longPressFired = false;
  /** 长按松手后那一下 click 的截止时间（浏览器会在 pointerup 之后补一个 click）。 */
  let suppressClickUntil = 0;

  /** 正开着的那颗「复制」小气泡（`null` = 没开，见 `MessageActionsPopover`）。 */
  let msgActions = $state<{
    copyText: string;
    /** LocalSend 会话没有引用这套线上协议：`null` = 小气泡里不摆「引用」。 */
    quote: ChatQuote | null;
    /** 图片消息的落盘图：非空 = 小气泡里摆「收藏为表情」。 */
    sticker: { path: string; name: string } | null;
    /** 可重发的本机文件消息：非空 = 小气泡里摆「重发」。 */
    resend: ChatFileMsg | null;
    layout: { left?: number; right?: number; top?: number; bottom?: number };
    above: boolean;
    side: "l" | "r";
  } | null>(null);

  // 安卓返回键先收这颗小气泡 / 「＋」菜单（见 `store.setBackCloser`）：它们不属于 store，
  // 回调由这一屏挂着 —— 这一屏卸载时（退列表 / 换会话）回调跟着摘掉，返回键照旧退回 tab。
  // 回调里读 `msgActions` / `attachOpen` 发生在 effect 之外，不会把"开关状态"变成依赖。
  $effect(() => {
    store.setBackCloser(() => {
      if (attachOpen) {
        closeAttach();
        return true;
      }
      if (stickerPanelOpen) {
        closeStickerPanel();
        return true;
      }
      if (!msgActions) return false;
      closeMessageActions();
      return true;
    });
    return () => {
      clearTimeout(jumpTimer);
      store.setBackCloser(null);
    };
  });

  function pressStart(e: PointerEvent): void {
    if (!e.isPrimary || (e.pointerType === "mouse" && e.button !== 0)) return;
    const target = e.target as Element | null;
    // 收进来的推送邀请也是一条消息（桌面端那条 `.chat-msg` 同样能右键复制它的名字与大小）；
    // 但卡片上「接收 / 拒绝」自己的按压不算长按 —— 那是两个动作按钮。
    if (target?.closest?.(".inv-acts")) return;
    const el = target?.closest?.(".msg, .invite") as HTMLElement | null;
    const item = el?.dataset.id ? items.find((i) => i.id === el.dataset.id) : undefined;
    if (!item) return;
    pressFrom = { x: e.clientX, y: e.clientY };
    pressedItem = item;
    pressedEl = el;
    longPressFired = false;
    pressTimer = setTimeout(() => {
      pressTimer = null;
      longPressFired = true;
      const target = pressedItem;
      const node = pressedEl;
      pressedItem = null;
      pressedEl = null;
      if (target && node) openMessageActions(target, node);
    }, LONG_PRESS_MS);
  }

  function pressMove(e: PointerEvent): void {
    if (!pressTimer) return;
    if (
      Math.abs(e.clientX - pressFrom.x) > LONG_PRESS_SLOP ||
      Math.abs(e.clientY - pressFrom.y) > LONG_PRESS_SLOP
    ) {
      pressEnd();
    }
  }

  function pressEnd(): void {
    if (pressTimer) {
      clearTimeout(pressTimer);
      pressTimer = null;
    }
    pressedItem = null;
    pressedEl = null;
    if (longPressFired) {
      suppressClickUntil = Date.now() + 400;
      longPressFired = false;
    }
  }

  /** 捕获阶段吃掉长按之后的 click：文件气泡是按钮、图片气泡点开看大图，都不该顺手触发。 */
  function onPressClick(e: MouseEvent): void {
    if (Date.now() > suppressClickUntil) return;
    suppressClickUntil = 0;
    e.preventDefault();
    e.stopPropagation();
  }

  /**
   * 长按一条消息：在那颗气泡旁边弹一个「复制」小气泡（`MessageActionsPopover`），
   * 文案与桌面端右键菜单同一份（`chat.copyTextOf`）。
   *
   * 位置只写**两条边**，不用先量小气泡多大：横向跟着气泡自己的边（我发的靠右、对端靠左），
   * 纵向优先塞在气泡上方 —— 手指正按在气泡上，浮层从上方探出来既不会被手指挡住，也不压住
   * 正在读的那一条。**上方要留出的不是小气泡自己那点高度，而是记录区的顶边**：`.chatlog` 上面
   * 还有标题栏，只按"气泡上面够不够高"判的话，贴顶的那几条会让小气泡压到会话名上。
   * 高度用 `--u` 换算出来的估量（小气泡只有一行，差几像素也只是擦肩）。
   */
  function openMessageActions(item: ChatItem, el: HTMLElement): void {
    const copyText = chat.copyTextOf(item);
    // 长按不选字（`mobile.css` 关掉了系统选字）：引用的是整条消息；LocalSend 不支持引用。
    const quote = localSendThread ? null : chat.quoteOf(item);
    const sticker =
      item.path && (item.kind === "file" ? isImageFileMsg(item) : item.image)
        ? { path: item.path, name: item.name ?? "" }
        : null;
    const resend = item.kind === "file" && chat.canResendFile(item) ? item : null;
    // 消息可能在按住这 500ms 里被重画掉（列表按 id 复用，理论上还在）：量一个已卸载的节点
    // 只会得到全零矩形，小气泡就跑到左上角去了。
    if (!copyText || !el.isConnected) return;
    const r = el.getBoundingClientRect();
    // CSS 里 `--u` = `max(1px, 100vw / 390)`（见 `mobile.css` 的设计单位），这里按同一式子取一份。
    const u = Math.max(1, window.innerWidth / 390);
    const log = logEl?.getBoundingClientRect();
    const logTop = log?.top ?? 0;
    const logBottom = log?.bottom ?? window.innerHeight;
    /** 动作菜单（纵向：引用 / 表情 / 重发 / 复制）+ 空隙的高度估量：只用来判"这一侧放不放得下"。 */
    const menuRows = 1 + (quote ? 1 : 0) + (sticker ? 1 : 0) + (resend ? 1 : 0);
    const gap = Math.round(POP_GAP_U * u);
    const need = (menuRows * POP_ROW_U + POP_PAD_U) * u + gap;
    const roomAbove = r.top - logTop;
    const roomBelow = logBottom - r.bottom;
    // 比屏幕还高的长图 / 长文两边都放不下时，挑空得多的一侧（否则小气泡会掉到视口外）。
    const above = roomAbove >= need || (roomBelow < need && roomAbove >= roomBelow);
    // 我发的气泡贴着右边、对端贴着左边：小气泡同一条边对齐，尾巴就落在气泡靠近屏幕边的那一角上。
    const side = item.fromMe ? "r" : "l";
    msgActions = {
      copyText,
      quote,
      sticker,
      resend,
      side,
      above,
      layout: {
        ...(side === "r"
          ? { right: Math.max(8, window.innerWidth - r.right) }
          : { left: Math.max(8, r.left) }),
        // 上方放得下就是"气泡顶边往上让出空隙"。比屏幕还高的长消息可能只在上方留了几像素：
        // 这时把落点往下推回记录区里（压住气泡顶边一角），而不是让它盖到会话名上。
        // 下方同理夹在记录区底边之内 —— 长消息的底边可能在视口外，照抄 `r.bottom` 就跑到屏幕下面了。
        ...(above
          ? { bottom: window.innerHeight - Math.max(r.top, logTop + 4 + need) + gap }
          : { top: Math.max(logTop + 4, Math.min(r.bottom + gap, logBottom - 8 - need)) }),
      },
    };
  }

  /** 小气泡里的「重发」：按当前会话的目标重新推同一份源文件。 */
  function resendMessage(): void {
    const item = msgActions?.resend;
    closeMessageActions();
    if (item) void store.resendFileMessage(item);
  }

  /** 小气泡里的「收藏为表情」：把这条图片消息的落盘图压一份进本机表情库。 */
  function saveMessageSticker(): void {
    const target = msgActions?.sticker;
    closeMessageActions();
    if (!target) return;
    void stickers
      .addFavoriteFromPath(target.path, target.name || t("表情"), "chat")
      .then(() => store.toast(t("已收藏为表情"), "check"))
      .catch((e) =>
        store.toast(
          t("收藏为表情失败：{error}", { error: e instanceof Error ? e.message : String(e) }),
          "x",
        ),
      );
  }

  /** 收起那颗「复制」小气泡（点别处 / 滚记录 / 换尺寸都走这一条）。 */
  function closeMessageActions(): void {
    msgActions = null;
  }

  /** 收起「＋」菜单（点外面 / Esc / 换会话）。 */
  function closeAttach(): void {
    attachOpen = false;
    savedAttachRange = null;
  }

  function favoritePreviewItems(): StickerPreviewItem[] {
    return stickerFavorites.map((item) => ({
      id: item.id,
      name: item.name,
      source: "favorite" as const,
      path: item.path,
    }));
  }

  function suggestionPreviewItems(): StickerPreviewItem[] {
    return stickerSuggestions.map((item) => ({
      id: item.id,
      name: item.title || t("表情"),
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

  /** 打开表情底板：收「＋」菜单、读收藏；索引在后台同步（失败不挡收藏）。 */
  function openStickerPanel(): void {
    closeAttach();
    closeMessageActions();
    closeStickerPreview();
    stickerPanelOpen = true;
    stickers.clearSuggestions();
    void stickers.loadFavorites().catch(() => {});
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
    closeMessageActions();
    attachOpen = true;
    savedAttachRange = inputEl ? captureCaret(inputEl) : null;
  }

  /** 加收藏：借系统照片选择器，选中一张压一张；失败逐张 toast。 */
  async function addStickerFromPicker(): Promise<void> {
    let files: PickedFile[];
    try {
      files = await api.pickFiles("image");
    } catch (e) {
      store.failed(t("选择表情图片"), e);
      return;
    }
    for (const f of files) {
      try {
        await stickers.addFavoriteFromPath(f.path, f.name || "sticker", "upload");
      } catch (e) {
        store.toast(`${f.name || t("表情")}：${e instanceof Error ? e.message : String(e)}`, "x");
      }
    }
  }

  /** 点收藏：立即按普通图片消息发送；失败 toast，底板不关。 */
  async function sendSticker(item: StickerItem): Promise<void> {
    closeStickerPanel();
    try {
      await stickers.sendFavorite(convoKey, item);
    } catch (e) {
      store.failed(t("发送表情"), e);
    }
  }

  /** 点联想结果：先收起候选层（视觉上立即完成），再发一条普通图片消息。 */
  async function sendStickerSuggestion(item: StickerResult): Promise<void> {
    closeStickerPreview();
    // 候选层立刻消失；发送走 store 的预取副本，通常只剩一条 chat_send_image。
    stickers.clearSuggestions();
    stickerTextActive = false;
    try {
      await stickers.sendSuggestion(convoKey, item);
    } catch (e) {
      store.failed(t("发送表情"), e);
    }
  }

  /** 删除收藏：交给 store 落盘，成功后清缩略图缓存；失败原样抛给底板去报。 */
  async function deleteStickers(ids: string[]): Promise<void> {
    await stickers.removeFavorites(ids);
    closeStickerPreview();
  }

  /**
   * 菜单里的一项：图片进输入区，文件 / 文件夹当场推送。
   *
   * 先收菜单再叫 store：系统选择器是另一个 Activity，菜单在它后面只会先闪一下；
   * 图片那条走 `pendingImages`，由这一屏的 effect 在回来以后插进输入区。
   */
  function chooseAttach(kind: "image" | "file" | "folder"): void {
    closeAttach();
    void store.pickAttach(kind);
  }

  /** 「应用」：关菜单，开应用表（推送安装包，仍然是会话里这一条路）。 */
  function chooseApp(): void {
    closeAttach();
    store.openSheet({ kind: "appPicker" });
  }

  /** 小气泡里的「引用」：挂到输入区上方，收起小气泡并把焦点送回输入框。 */
  function quoteMessage(): void {
    const quote = msgActions?.quote;
    closeMessageActions();
    if (!quote) return;
    chat.setQuoteDraft(convoKey, quote);
    requestAnimationFrame(() => {
      inputEl?.focus();
      if (inputEl) setCaretEnd(inputEl);
    });
  }

  // 来了新消息就贴到底。依赖的是**最后一条的 id**，不是数组长度/数组身份：文件进度、
  // 图片路径这些同长度更新不该把正在翻历史的滚动位置拽走（见 `tail` 的说明）。
  // `convoKey` 也要读 —— 换一条会话时哪怕最后一条一样，也得先贴到底；`logEl` 从 null 变成
  // 节点那一下同理。
  $effect(() => {
    void convoKey;
    void tail;
    const el = logEl;
    if (!el) return;
    const fresh = pinnedThread !== convoKey;
    if (fresh) {
      pinnedThread = convoKey;
      unreadInView = false;
    }
    if (pinned) {
      const total = untrack(() => items.length);
      if (total > windowEnd) {
        windowStart = Math.max(0, total - CHAT_RENDER_MAX);
        windowEnd = total;
        void tick().then(() => {
          if (pinned) {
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
  // 只依赖 tail / convoKey，不因送达状态、图片路径这类同尾更新重算。
  $effect(() => {
    const nextTail = tail;
    const key = convoKey;
    if (!key || !nextTail) {
      trackedThread = "";
      trackedTail = "";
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
   * 换会话：把这条会话的草稿**重画**进输入区（图片是 `blob:` 预览，重画就是重新挂上去）。
   *
   * 依赖只有 `convoKey`（字符串）与这个节点 —— **不能**读 `thread` 之类的对象派生：那些每次
   * 快照都是新对象，effect 会跟着每次后端事件重跑，而它一跑就把输入区整个重画。输入法正在
   * 组合时那一下会把预编辑的拼音当普通文本固化在框里（"没选字，拼音却上去了"）。
   * 组合期间的重画再由 `paintWhenNotComposing` 推迟到组合结束。
   *
   * `untrack` 不能省：输入区在编辑时**不归 Svelte 管**（DOM 就是编辑时的真相 —— 否则每敲一个
   * 字都被重画一遍、光标丢到最前）。读草稿那一下包在 `untrack` 里。
   */
  /** 这条 `inputEl` effect 上次绑定的会话；初次挂载不清跳转高亮（打开会话的搜索定位可能刚设上）。 */
  let composerConvoKey = "";
  let composerBound = false;
  $effect(() => {
    const el = inputEl;
    const key = convoKey;
    if (!el) return;
    resetComposition(el);
    if (composerBound && composerConvoKey !== key) {
      // 一张已经不属于这条会话的图不该还挂在屏幕上；跳转高亮也跟着这条会话清掉。
      viewing = null;
      jumpId = "";
      clearTimeout(jumpTimer);
      // 「＋」菜单 / 表情底板 / 联想条只属于当前这条会话：换会话就一起收掉。
      closeAttach();
      stickerPanelOpen = false;
      stickers.clearSuggestions();
      stickerTextActive = false;
      stickerPreview = null;
      composing = false;
    }
    draftCtl.resetTarget();
    composerBound = true;
    composerConvoKey = key;
    composerEpoch += 1;
    paintWhenNotComposing(el, paintComposer, { key, el, epoch: composerEpoch });
  });

  /** 把这条会话的草稿重画进输入区（现读当前键：推迟的那一趟晚一帧，可能已经换了会话）。 */
  function paintComposer(): void {
    const el = inputEl;
    if (!el) return;
    untrack(() => {
      draftCtl.paintCurrent();
    });
  }

  /** 外部草稿合入后把光标送回输入区（仅在焦点本来就在输入区时抢回，避免打扰其它控件）。 */
  function restoreComposerCaret(el: HTMLElement): void {
    const active = document.activeElement;
    if (active === el || (active !== null && el.contains(active))) el.focus();
    setCaretEnd(el);
  }

  // 草稿外部变更（发送失败恢复等）按会话键版本通知：同会话活跃输入区消费并同步 DOM，
  // 组合/认领/插图期间延迟；UI 自己的输入不递增版本，因此常规输入不会被重画/丢光标。
  $effect(() => {
    const el = inputEl;
    const key = convoKey;
    const ver = key ? chat.draftVersionOf(key) : 0;
    if (!el || !key) return;
    untrack(() => draftCtl.applyExternalDraft({ key, el, epoch: composerEpoch }, ver));
  });

  /** 输入法组合开始 / 结束：组合期间不许重画输入区（见 `composer.noteComposition`）。 */
  function onComposition(start: boolean): void {
    const el = inputEl;
    const target: ComposerTarget | null = el ? { key: convoKey, el, epoch: composerEpoch } : null;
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

  /** 输入框里的纯文字（联想 query）：图片节点不参与；换行折成空格。 */
  function stickerQuery(): string {
    return (inputEl?.innerText ?? "").replace(/\s+/g, " ").trim().slice(0, 40);
  }

  /** 每次输入 / 组合结束后排一次防抖联想；底板或「＋」菜单开着时不查（条被盖着）。 */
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

  // 开关 / 底板 / 「＋」菜单 / 组合状态一变就重新安排联想：关掉或盖住时立刻清空（不发请求）。
  $effect(() => {
    const visible = !composing && !stickerPanelOpen && !attachOpen;
    if (!visible) {
      stickers.clearSuggestions();
      stickerTextActive = false;
    } else scheduleStickerSuggest();
  });

  /**
   * 底板上刚选好的那几张图：从 store 里取过来插进输入区（F-118）。
   *
   * **要核对会话键**：选图那一步发生在系统选择器里，用户可能已经换到别的会话去了 —— 那几张图
   * 只属于当时那条会话，键对不上就谁也不插（`takePendingImages` 原封不动地留着，别的会话也
   * 拿不走）。`inputEl` 还没挂上时不取：一取就等于把图从队列里扔了，等它挂上这一条会再跑一次。
   *
   * 插完与粘贴那条路收尾一致：把输入区同步进草稿（否则切会话一回来图就没了），光标放回图后面，
   * 焦点回到输入区 —— 用户接着就能打字配文字。
   */
  $effect(() => {
    const el = inputEl;
    if (!el) return;
    const picks = store.takePendingImages(convoKey);
    if (!picks || picks.length === 0) return;
    const range = savedAttachRange;
    savedAttachRange = null;
    const target: ComposerTarget = { key: convoKey, el, epoch: composerEpoch };
    const alive = () => composerTargetAlive(target, convoKey, inputEl, composerEpoch);
    void (async () => {
      // 探测/预览先异步准备；恢复光标与写入 DOM 只在 alive 校验通过后同步发生，期间切走
      // 会话则丢弃结果并回收预览 URL，不写进另一条会话的输入框。
      if (!alive()) return;
      adoptGate.beginWork(target);
      try {
        await insertImagePicks(el, picks, (msg) => store.toast(msg, "x"), {
          alive,
          beforeInsert: () => restoreCaret(el, range),
          allowPairedLive: !localSendThread,
        });
      } catch (e) {
        if (alive()) store.toast(String(e), "x");
      } finally {
        adoptGate.endWork(target);
      }
      if (!alive()) return;
      draftCtl.finishAfterWork(target);
      el.focus();
    })();
  });

  // 离开会话时把候选层和"索引同步完成后补跑"的意图一起清掉，别在列表页后台发搜索。
  onDestroy(() => {
    stickers.clearSuggestions();
    stickerPreview = null;
  });
</script>

<!-- 小气泡的落点是打开那一刻按气泡位置量出来的：屏幕一换尺寸（转屏 / 输入法顶起视口）就不准了，
     直接收起；Esc 同理（外接键盘）。「＋」菜单也归 Esc 收。 -->
<svelte:window
  onkeydown={(e) => {
    if (e.key !== "Escape") return;
    if (attachOpen) {
      closeAttach();
      return;
    }
    if (stickerPanelOpen) {
      closeStickerPanel();
      return;
    }
    if (msgActions) closeMessageActions();
  }}
  onresize={closeMessageActions}
/>

<!-- 一条文件气泡的内容（图标 / 名字 / 大小 / 状态行）：外面套不套那颗按钮由调用处定
     （有落盘路径才点得开），右侧那颗暂停/停止圆环由调用处另摆 —— 它不能嵌在打开按钮里。
     状态那一行在点得开时补一句"点一下打开" —— 手机上这是唯一的提示，没有悬停可看。 -->
{#snippet fileBub(item: ChatItem & { kind: "file" })}
  <span class="fio"><FileIcon name={item.name} isDir={item.isDir} size="calc(18 * var(--u))" /></span>
  <span class="fmain">
    <span class="fname">{#if item.live}<span class="live-badge" title={t("实况照片")}><Icon name="livephoto" /></span>{/if}{item.name}</span>
    <span class="fsize" class:num={!!item.size}>{item.size || t("文件")}</span>
    {#if fileStatus(item)}
      <span class="fstat">
        <!-- 目录点不开：安卓上没有能浏览应用私有目录的应用（`FileOpenPlugin` 那一档），
             所以别写"点一下打开"—— 那颗气泡对文件夹不是按钮。 -->
        {item.path && !item.isDir ? t("{status} · 点一下打开", { status: fileStatus(item) }) : fileStatus(item)}
      </span>
    {/if}
  </span>
{/snippet}

<!-- 图片消息读不出来时退回文件气泡那一套（图片图标 / 名字 / 状态行），不再只留一行光名字。
     有路径时整行可点，交给系统程序打开。 -->
{#snippet imageFailBody(item: ChatItem, openable: boolean)}
  <span class="fio"><Icon name="image" /></span>
  <span class="fmain">
    <span class="fname">{item.name ?? t("图片")}</span>
    <span class="fstat">{openable
      ? t("{status} · 点一下打开", { status: t("这张图读不出来") })
      : t("这张图读不出来")}</span>
  </span>
{/snippet}

{#if pendingGroups.length}
  <div class="invite-strip" aria-label={t("群聊邀请")}>
    {#each pendingGroups as pg (pg.id)}
      <GroupInviteCard
        invite={pg}
        onDismiss={() => void dismissPendingGroup(pg.id)}
        onJoin={() => void joinPendingGroup(pg.id)}
      />
    {/each}
  </div>
{/if}
{#if mode !== "direct"}
  <div class="recip">
    <span class="recip-mode" data-mode={mode}>
      <Icon name={mode === "broadcast" ? "bc" : "group"} />
      {mode === "broadcast" ? t("群发") : t("群聊")}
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
      {#each participants as peerId (peerId)}
        {@const info = recipientInfo(peerId)}
        <span
          class="recip-chip"
          class:refused={info.refused}
          title={info.refused
            ? t("{label} · {state} · 已拒绝加入这个群，收不到群消息", {
                label: info.label,
                state: info.stateLabel,
              })
            : `${info.label} · ${info.stateLabel}`}
        >
          <span class="rc-av">{(info.label.trim().charAt(0) || "?").toUpperCase()}</span>
          <span class="rc-name">{info.label}</span>
          <span class="dot {info.chip?.dot ?? 'offline'} {info.chip?.solid ? 'solid' : 'hollow'}"></span>
          <button
            class="rc-x"
            type="button"
            aria-label={t("从收件人里移除")}
            onclick={() => void dropParticipant(peerId)}
          >
            <Icon name="x" />
          </button>
        </span>
      {/each}
    </div>
    <button
      class="recip-add"
      type="button"
      aria-label={t("编辑收件人")}
      onclick={() => store.openSheet({ kind: "editRecipients", key: convoKey })}
    >
      <Icon name="plus" />{t("添加")}
    </button>
  </div>
{/if}
{#if showUnreadJump}
  <div class="chat-unread-bar">
    <button class="chat-unread-jump" type="button" onclick={() => void jumpToFirstUnread()}>
      <span class="cuj-dot" aria-hidden="true"></span>
      {t("跳到第一条未读")}
    </button>
  </div>
{/if}
<div
  class="chatlog"
  bind:this={logEl}
  role="log"
  aria-label={t("会话记录")}
  onscroll={onLogScroll}
  onpointerdown={pressStart}
  onpointermove={pressMove}
  onpointerup={pressEnd}
  onpointercancel={pressEnd}
  onpointerleave={pressEnd}
  onclickcapture={onPressClick}
  oncontextmenu={(e) => e.preventDefault()}
>
  {#if hasEarlier}
    <div class="chat-earlier">
      <button class="chat-earlier-btn" type="button" onclick={() => void loadEarlier()}>
        {t("显示更早的消息（还有 {n} 条）", { n: visibleStart })}
      </button>
    </div>
  {/if}
  {#if missing > 0}
    <div class="chat-sync">
      <span class="cs-line"></span>
      <span class="cs-txt">{t("有 {n} 条消息未能同步（来源设备不在线）", { n: missing })}</span>
      <span class="cs-line"></span>
    </div>
  {/if}
  {#if !items.length && missing === 0}
    {#if mode === "broadcast"}
      <EmptyState
        icon="bc"
        framed={false}
        compact
        title={t("还没有群发消息")}
        sub={t("每条内容会分别单独送达 {n} 台设备。", { n: participants.length })}
      />
    {:else if mode === "group"}
      <EmptyState icon="group" framed={false} compact title={t("还没有消息")} sub={t("名册上的成员都会看到这里的内容。")} />
    {:else}
      <EmptyState
        icon="chat"
        framed={false}
        compact
        title={t("还没有消息")}
        sub={localSendThread
          ? t("LocalSend 会话可以发文字/图片；普通文件用下方「＋」发送")
          : t("发一条消息或传一个文件，开始和设备对话。")}
      />
    {/if}
  {/if}
  {#if mode === "broadcast" && items.length > 0}
    <!-- 单向台账：与桌面端 `ConvoPanel` 同一条，消息都是我发出去的。 -->
    <div class="chat-ledger">
      <span class="cl-line"></span>
      <span class="cl-txt">{t("已发送 · {n} 条 · 单向", { n: items.length })}</span>
      <span class="cl-line"></span>
    </div>
  {/if}
  {#each visibleItems as item, i (item.id)}
    {#if dayChanged(visibleItems, i)}
      <div class="chat-day"><span>{chat.dayLabel(item.at)}</span></div>
    {/if}
    {#if unreadMark && item.id === unreadMark.id}
      <div class="chat-unread"><span>{t("以下是 {n} 条新消息", { n: unreadMark.count })}</span></div>
    {/if}
    {@const receipt = mode === "broadcast" && item.fromMe ? chat.receiptOf(item) : null}
    {@const quote = item.quote}
    {@const quoteAuthor = quote ? chat.quoteAuthorOf(quote, item) : ""}
    {@const quoteName = chat.shortQuoteName(quoteAuthor)}
    {@const meta = metaParts(item)}
    {#if item.kind === "file" && item.inviteState === "pending"}
      <!-- 收进来的推送邀请：接收 / 拒绝要落到后端（`answerInvite`），这张卡才会跟着事件变成
           "接收中 / 已接收"（这条消息的状态是推送事件写的，不是这里自己记的）。 -->
      <div class="invite" class:jump={jumpId === item.id} data-id={item.id}>
        <div class="inv-head">
          <FileIcon name={item.name} isDir={item.isDir} size="calc(26 * var(--u))" />
          <span class="cv-main">
            <span class="fname">{#if item.live}<span class="live-badge" title={t("实况照片")}><Icon name="livephoto" /></span>{/if}{item.name}</span>
            <span class="fmeta" class:num={!!item.size}>{item.size || t("文件")}</span>
          </span>
        </div>
        <!-- 原型写的是 `fromName`（mock 才有），真实那条消息只带发送方设备 id。 -->
        <div class="inv-sub">{t("来自 {name} · 接收后保存到收件目录", { name: chat.deviceNameOf(item.peerId) })}</div>
        <div class="inv-acts">
          <button class="btn btn-secondary" type="button" onclick={() => void store.answerInvite(item, false)}>
            {t("拒绝")}
          </button>
          <button class="btn btn-primary" type="button" onclick={() => void store.answerInvite(item, true)}>
            {t("接收")}
          </button>
        </div>
      </div>
    {:else}
      <div
        class="msg"
        class:me={item.fromMe}
        class:peer={!item.fromMe}
        class:bc={mode === "broadcast"}
        class:jump={jumpId === item.id}
        data-id={item.id}
      >
        {#if mode === "group" && !item.fromMe}
          <!-- 颜色档按**设备 id**（`speakerIndex` 本来就是按 id 哈希的）：跟着名字走的话，对方改
               一次名颜色就跳，同一个人的两句话会被认成两个人。 -->
          <div class="who sp-{chat.speakerIndex(speakerOf(item)) + 1}">
            <span class="who-av">{speakerName(item).charAt(0)}</span>
            <span class="who-nm">{speakerName(item)}</span>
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
              aria-label={t("点击查看原消息")}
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
        <div
          class="bubble"
          class:media={!!item.path && (item.kind === "file" ? isImageMsg(item) : !!item.image)}
        >
          {#if item.kind === "file"}
            {@const stoppable = item.fromMe && chat.outgoingStoppable(item, mode === "direct" ? participants[0] : "")}
            {#if item.path && isImageMsg(item)}
              <!-- 一张图：气泡里摊开看它一眼（点开是大图）。读不出来退回原来那条文件行；
                   还在发送时右侧那颗停止圆环留在图外面。另类 Live 文件（无常规图片扩展名）
                   同样进这个分支；静态主图失败时 Live 仍提供进入应用内查看器的入口（可播放
                   追加 MP4），非 Live 普通文件保持系统程序打开。 -->
              <span class="fbub-row">
                <ImagePreview
                  path={item.path}
                  label={item.name}
                  live={item.kind === "file" && item.live}
                  flush
                  onopen={() => (viewing = item)}
                  onlayout={onImageLayout}
                >
                  <button
                    class="fbub is-open"
                    type="button"
                    title={item.kind === "file" && item.live
                      ? t("看大图：{label}", { label: item.name })
                      : undefined}
                    onclick={() => {
                      if (item.kind === "file" && item.live) viewing = item;
                      else void openFile(item);
                    }}
                  >
                    {@render fileBub(item)}
                  </button>
                </ImagePreview>
                {#if stoppable}
                  <span class="fring">
                    <TransferRing
                      mode="send"
                      pct={item.pct}
                      name={item.name}
                      onclick={() => void stopSend(item)}
                    />
                  </span>
                {/if}
              </span>
            {:else if item.isDir && item.path}
              <!-- 文件夹（已经选好/收完）：整块**不是按钮**（手机上打不开应用私有目录，点它只会
                   报错），但仍要保留右侧那颗停止圆环 —— 发送中的目录同样得能中途收掉。还在
                   接收、还没有落盘路径的目录走下面那一支，那里有暂停键。 -->
              <span class="fbub-row">
                <span class="fbub">{@render fileBub(item)}</span>
                {#if stoppable}
                  <span class="fring">
                    <TransferRing
                      mode="send"
                      pct={item.pct}
                      name={item.name}
                      onclick={() => void stopSend(item)}
                    />
                  </span>
                {/if}
              </span>
            {:else if item.path}
              <!-- 收完的那条：整块是一颗按钮，点它交给系统打开（`openFile`）。状态那一行顺带
                   说一句"点一下打开"（手机上只有这一处文字提示 —— 没有悬停可看）。 -->
              <span class="fbub-row">
                <button class="fbub is-open" type="button" onclick={() => void openFile(item)}>
                  {@render fileBub(item)}
                </button>
                {#if stoppable}
                  <span class="fring">
                    <TransferRing
                      mode="send"
                      pct={item.pct}
                      name={item.name}
                      onclick={() => void stopSend(item)}
                    />
                  </span>
                {/if}
              </span>
            {:else}
              <!-- 还没有落盘路径 = 还在传（或已经被拒/失败）。**正在接收**时这一行右端那颗圆环
                   与「浏览」里下载同一套：进行中 = 暂停键，已暂停 = 继续键（点它走
                   `store.toggleReceivePause`）。暂停不丢已收字节与临时文件；暂停之后右端
                   仍然只有这颗圆环，不再多出一颗停止。 -->
              <span class="fbub">
                {@render fileBub(item)}
                {#if item.inviteState === "accepted"}
                  {@const paused = chat.invitePaused(item.inviteId)}
                  <TransferRing
                    mode="receive"
                    status={paused ? "paused" : "running"}
                    pct={item.pct}
                    name={item.name}
                    onclick={() => void store.toggleReceivePause(item)}
                  />
                {/if}
              </span>
            {/if}
          {:else}
            {#if item.image}
              <!-- **图片消息**：图片是消息内容，不是文件 —— 对端直接就能看（没有"接收 / 同意"
                   那一步），气泡里就是那张图，点开看大图。读不出来就退回文件气泡
                   （图片图标 + 名字 + 原因）；盘上还有文件时整行可点，用系统程序打开。 -->
              {#if item.path}
                <ImagePreview
                  path={item.path}
                  label={item.name ?? t("图片")}
                  flush
                  onopen={() => (viewing = item)}
                  onlayout={onImageLayout}
                >
                  <button class="fbub is-open" type="button" onclick={() => void openFile(item)}>
                    {@render imageFailBody(item, true)}
                  </button>
                </ImagePreview>
              {:else}
                <span class="fbub">{@render imageFailBody(item, false)}</span>
              {/if}
            {:else}
              <span class="ctext">{item.text}</span>
            {/if}
          {/if}
        </div>
        <span class="meta"><span class="num">{meta.when}</span>{#if meta.status}<span> · {meta.status}</span>{/if}</span>
      </div>
    {/if}
    {#if receipt}
      <div class="receipt">
        <span class="rc-head">{receiptHead(receipt)}</span>
        <span class="rc-list">
          {#each chat.perDeviceOf(item) as per (per.peerId)}
            <span class="rc-dev {per.state}">
              <span class="rc-av">{chat.peerInitial(per.peerId)}</span>
              <span class="rc-nm">{chat.deviceNameOf(per.peerId)}</span>
              <span class="rc-ic"><Icon name={per.state === "ok" ? "check" : "x"} /></span>
            </span>
          {/each}
        </span>
      </div>
    {/if}
  {/each}
  {#if hasLater}
    <div class="chat-earlier chat-later">
      <button class="chat-earlier-btn" type="button" onclick={() => void loadLater()}>
        {t("显示更新的消息（还有 {n} 条）", { n: items.length - visibleEnd })}
      </button>
    </div>
  {/if}
</div>

<!-- 输入区是**富文本**（`contenteditable`）：文字与图片在同一条流里，图能夹在前后两段文字中间。
     手机这一端图片是**从输入法的剪贴板进来的**（长按/剪贴板里那张图 → 粘进框里），
     进来的那个 `<img>` 由 `onInput` 认领成一份本机暂存文件（见 `lib/composer.ts`）。
     交给 Svelte 管的只有"哪条会话 / 哪个节点"，框里的内容由 `lib/composer.ts` 直接读写 DOM
     —— 受控的话每敲一个字光标都会被拽回最前。 -->
{#if attachOpen}
  <!-- 点外面收起：透明全屏按钮，只负责关菜单。用 click（不是 pointerdown）——
       遮罩留到这一击走完再消失，底下的消息/发送键不会在同一击里被再点一次。
       加号本身在 CSS 里压在遮罩上面，所以第二次点加号由 `toggleAttach` 直接收起。 -->
  <button
    class="attach-scrim"
    type="button"
    tabindex="-1"
    aria-label={t("关闭")}
    onclick={closeAttach}
  ></button>
{/if}
{#if stickerPanelOpen}
  <button
    class="attach-scrim"
    type="button"
    tabindex="-1"
    aria-label={t("关闭")}
    onclick={closeStickerPanel}
  ></button>
{/if}
<div class="compose-wrap">
  <button
    class="chat-to-latest"
    class:show={!pinned && items.length > 0}
    class:has-new={unseen > 0}
    type="button"
    aria-label={unseen > 0 ? t("{n} 条新消息", { n: unseen }) : t("回到最新消息")}
    title={unseen > 0 ? t("{n} 条新消息", { n: unseen }) : t("回到最新消息")}
    aria-hidden={pinned || items.length === 0}
    tabindex={pinned || items.length === 0 ? -1 : 0}
    onclick={() => void jumpToLatest()}
  >
    {#if unseen > 0}<span class="ctl-label">{t("{n} 条新消息", { n: unseen })}</span>{/if}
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
        aria-label={t("取消引用")}
        onclick={() => chat.clearQuoteDraft(convoKey)}
      >
        <Icon name="x" />
      </button>
    </div>
  {/if}
  <form
    class="compose"
    class:bc={mode === "broadcast"}
    onsubmit={(e) => {
      e.preventDefault();
      void send();
    }}
  >
  <div
    class="cinput cx"
    class:ls={localSendThread}
    contenteditable="true"
    role="textbox"
    tabindex="0"
    aria-multiline="true"
    spellcheck="false"
    data-empty="1"
    data-placeholder={mode === "broadcast"
      ? t("群发给 {n} 台设备…", { n: participants.length })
      : mode === "group"
        ? t("在群里说一句…")
        : t("输入消息…")}
    aria-label={mode === "broadcast"
      ? t("输入要群发的消息")
      : mode === "group"
        ? t("输入群消息")
        : t("发送消息")}
    bind:this={inputEl}
    onbeforeinput={onBeforeInput}
    oninput={(e) => void onInput(e)}
    onclick={onComposerClick}
    onmousedown={(e) => {
      if ((e.target as HTMLElement | null)?.closest?.(".cx-live")) e.preventDefault();
    }}
    oncompositionstart={() => onComposition(true)}
    oncompositionend={() => onComposition(false)}
    onpaste={onPaste}
    onkeydown={onKey}
  ></div>
  <!-- 那颗「＋」（F-118 / F-119 / F-120）：桌面端它就在输入框与发送键之间，安卓端同一个位置、
       同一套交互 —— 点开一块贴着输入行的发送方式菜单，点外面 / 再点一下收起。
       图片进输入区当草稿；文件、文件夹、应用当场推送。
       手机上没有桌面那种自绘的本机文件浏览器可用（分区存储不给"按路径列共享存储"，非媒体文件连读都
       读不到），所以图片、文件与文件夹借系统的照片 / 文件 / 目录选择器，选中的东西由原生那一跳拷成
       暂存文件或目录（见 `PickFilePlugin.kt`）；「应用」不用借谁 —— 包管理器直接查得到，那张表由我们
       自己画（见 `AppPickerSheet.svelte`）。 -->
  <button
    class="cbtn cplus"
    class:bc={mode === "broadcast"}
    class:on={attachOpen || stickerPanelOpen}
    type="button"
    aria-label={t("发送方式")}
    title={t("发送方式")}
    aria-expanded={attachOpen || stickerPanelOpen}
    aria-controls="chat-attach-menu"
    onclick={toggleAttach}
  >
    <Icon name="plus" />
  </button>
  {#if attachOpen}
    <div class="attach-menu" id="chat-attach-menu" role="group" aria-label={t("发送方式")}>
      <p class="attach-note">
        {liveCount > 0
          ? t("图片插入输入框；文件类立即发送")
          : t("没有在线设备；图片仍可插入输入框")}
      </p>
      <button class="attach-cell" type="button" onclick={() => chooseAttach("image")}>
        <span class="attach-ic image"><Icon name="image" /></span>
        <span class="attach-lbl">{t("图片")}</span>
      </button>
      <button class="attach-cell" type="button" onclick={openStickerPanel}>
        <span class="attach-ic sticker"><Icon name="smile" /></span>
        <span class="attach-lbl">{t("表情")}</span>
      </button>
      <button class="attach-cell" type="button" disabled={liveCount === 0} onclick={() => chooseAttach("file")}>
        <span class="attach-ic file"><Icon name="file" /></span>
        <span class="attach-lbl">{t("文件")}</span>
      </button>
      <button class="attach-cell" type="button" disabled={liveCount === 0} onclick={() => chooseAttach("folder")}>
        <span class="attach-ic folder"><Icon name="folder" /></span>
        <span class="attach-lbl">{t("文件夹")}</span>
      </button>
      <button class="attach-cell" type="button" disabled={liveCount === 0} onclick={chooseApp}>
        <span class="attach-ic app"><Icon name="apps" /></span>
        <span class="attach-lbl">{t("应用")}</span>
      </button>
    </div>
  {/if}
  <button
    class="cbtn csend"
    class:bc={mode === "broadcast"}
    type="submit"
    aria-label={mode === "broadcast" ? t("群发消息") : t("发送消息")}
    disabled={!canSend}
  >
    {#if mode === "broadcast"}
      <Icon name="bc" />
    {:else}
      <Icon name="send" />
    {/if}
  </button>
  </form>
  {#if stickerPanelOpen}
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
        onError={(msg) => store.toast(msg, "x")}
      />
    </div>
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

<!-- 长按一条消息后贴着气泡弹出的「复制」小气泡（见 `openMessageActions`）：
     位置在打开那一刻就算好了，所以滚动 / 换尺寸都会收起它。 -->
{#if msgActions}
  <MessageActionsPopover
    copyText={msgActions.copyText}
    layout={msgActions.layout}
    above={msgActions.above}
    side={msgActions.side}
    onClose={closeMessageActions}
    onQuote={msgActions.quote ? quoteMessage : undefined}
    onResend={msgActions.resend ? resendMessage : undefined}
  />
{/if}

<!-- 「看大图」：会话里点一张图的缩略图就在这一层上摊开它（换会话时上面那个 effect 会清掉）。 -->
{#if viewing && viewing.path !== undefined && viewing.path !== ""}
  <ImageViewer
    path={viewing.path}
    name={msgName(viewing)}
    live={viewing.kind === "file" && viewing.live}
    onclose={() => (viewing = null)}
    onsave={saveViewing}
    onopenfile={() => {
      if (viewing) void openFile(viewing);
    }}
  />
{/if}