<script lang="ts">
  // 桌面端样式表从**桌面入口**引：`index.html` 是平台共用的，放在那儿的 `<link>` 会被
  // 移动端产物一并打包（实测 `dist-mobile` 里混进过整份 67KB 桌面样式）。各端只带走自己那份。
  import "./styles/main.css";
  import "./styles/unified.css";
  import "./styles/scrollbars.css";
  import "./styles/design-tokens.css";
  import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow';
  import { LogicalSize } from '@tauri-apps/api/dpi';
  import { onMount, tick } from 'svelte';
  import { fly } from 'svelte/transition';
  import { cubicOut } from 'svelte/easing';
  import { listen } from '@tauri-apps/api/event';
  import { open as openDialog, save as saveDialog } from '@tauri-apps/plugin-dialog';
  import { getDevices, loadDevices, isLocalOnline, noteLocalOnline, deviceById, deviceShortName, deviceDisplayName, deviceInteractionChip, peerShortName, saveDeviceRemark, blockDevice, unicastBlockedTip, needsRepair, connectionHelpVisible, showConnectionHelp, hideConnectionHelp } from '$lib/stores/devices.svelte';
  import { getServerPort, setServerPort, loadShares, addShare, removeShare, getShares, reorderShares, toggleBroadcast, renameShare } from '$lib/stores/shares.svelte';
  import { isShareScoped, shareBroadcastRecipients } from '$lib/shareAccess';
  import { loadSettings, getSettings, updateSettings } from '$lib/stores/settings.svelte';
  import { getPeerSharesState, loadPeerShares, forgetPeerShares } from '$lib/stores/peers.svelte';
  import { notePeerDownload, preparePeerDownload, cancelPeerDownload, finishPeerDownload, activePeerDownloadCount } from '$lib/stores/peerDownloads.svelte';
  import { getBcStatus, loadBcStatus, setLeft, compareWithLeft } from '$lib/stores/bc.svelte';
  import { loadPlatform } from '$lib/stores/platform.svelte';
  import * as chat from '$lib/stores/chat.svelte';
  import * as stickerStore from '$lib/stores/stickers.svelte';
  import type { ConvoThread, ChatItem } from '$lib/stores/chat.svelte';
  import * as upd from '$lib/stores/update.svelte';
  import * as fw from '$lib/stores/firewall.svelte';
  import { modalLayerState, onEnterSubmit, searchShortcutKey } from '$lib/keyboard';
  import { clipboardSyncAccept as acceptClipboardSync, clipboardSyncReject as rejectClipboardSync } from '$lib/api';
  import { listShareTrash, probeShareTrash } from '$lib/api';
  import { getActualPort, startHttpServer, setOnline, acceptPush, rejectPush, cancelPush, cancelPushBatch, cancelReceive, setPushReceivePaused, pushPaths, liveProbe, uploadToShare, pushBatches as pushBatchesApi, pathPicks, localAddresses, orbScreenMetrics, orbSetRect, orbSetHitRegion, orbDragStart, orbMouseDown, orbSaveCenter, orbFocus, hideToTray, traySetAlert, traySetSummary, traySetCard, trayCardHide, addPeer, pairStart, pairConfirm, pairInvite, cancelPairInvite, acceptPairInvite, rejectPairInvite, connectPeer, disconnectPeer, removePeer, forgetPeer, downloadFromPeer, openPeerFile, openPeerFolder, writebackPeerFile, shareUpdateHistory, downloadFile, shareDownloadUrl, openPath, fetchTree, peerTree, deleteShareEntry, deletePeerEntry, deleteInboxEntry, acceptLinkRequest, rejectLinkRequest, cancelLinkRequest, chatExport } from '$lib/api';
  import type { PushInvite, PushBatch, PushTarget, PeerDevice, BcTarget, OrbDragInfo, LocalPick, RectPage, RectSlot, TreeEntry, OrbShape, ShareItem, PeerTransport, UploadDest, ShareUpdateEntry } from '$lib/types';
  import { formatFileSize, shareMeta, shareUnavailable, shareUnavailableHint, shareAvailabilityToast, shareWriteAllowed, updateStatusText, updateTitleText } from '$lib/types';
  import { adoptLanguagePreference, appBrandName, getLocale, t } from '$lib/i18n.svelte';
  import { chatExportFileName, exportTargetOf, normalizeChatExportPath } from '$lib/chatExport';
  import { buildTraySummary, buildTrayCard, type TraySummaryInput } from '$lib/traySummary';
  import { isImageFileMsg, isImageName } from '$lib/composer';
  import { createFailedBatchRetrier } from '$lib/batchRetry';
  import { resendFileByProtocol, sendItemsByProtocol, splitTargetIds } from '$lib/fileSend';
  import { tablist } from '$lib/roving';
  import { copyImageToClipboard } from '$lib/imageClipboard';
  import { planExpansion, planCollapse, planDock, planRectDock, spinForDock, type BadgeSpin, type DockAxis, type DockPlan, type ScreenRect } from '$lib/orbLayout';
  import { rememberScrollPosition, restoreScrollPosition } from '$lib/scrollMemory';
  import { circleLayout, collapsedLayout, ORB_SIZE, RECT_CARD_W, RECT_DOCK_W } from '$lib/orbShape';
  import Orb from '$lib/components/Orb.svelte';
  import RectOrb from '$lib/components/RectOrb.svelte';
  import FilePicker from '$lib/components/FilePicker.svelte';
  import SettingsPanel from '$lib/components/SettingsPanel.svelte';
  import ContextMenu from '$lib/components/ContextMenu.svelte';
  import ConvoPanel from '$lib/components/ConvoPanel.svelte';
  import LocalTab from '$lib/components/LocalTab.svelte';
  import ShareSettingsDialog from '$lib/components/ShareSettingsDialog.svelte';
  import ShareTrashDialog from '$lib/components/ShareTrashDialog.svelte';
  import DeviceShareSettingsDialog from '$lib/components/DeviceShareSettingsDialog.svelte';
  import ChatSearchDialog from '$lib/components/ChatSearchDialog.svelte';
  import DesktopConvosPage from '$lib/components/DesktopConvosPage.svelte';
  import DesktopInboxPage from '$lib/components/DesktopInboxPage.svelte';
  import DesktopBrowsePage from '$lib/components/DesktopBrowsePage.svelte';
  import DesktopDevicesPage from '$lib/components/DesktopDevicesPage.svelte';
  import Icon from '$lib/components/Icon.svelte';
  import ClipboardSyncButton from '$lib/components/ClipboardSyncButton.svelte';
  import FileIcon from '$lib/components/FileIcon.svelte';
  import RecipientDialog from '$lib/components/RecipientDialog.svelte';
  import UpdateHistory from '$lib/components/UpdateHistory.svelte';
  import ConfirmDialog from '$lib/components/ConfirmDialog.svelte';
  import BlockedDevicesDialog from '$lib/components/BlockedDevicesDialog.svelte';
  import ClipboardSyncDialog from '$lib/components/ClipboardSyncDialog.svelte';
  import ModalDialog from '$lib/components/ModalDialog.svelte';
  import ConnectionHelp from '$lib/components/ConnectionHelp.svelte';
  import Hint from '$lib/components/Hint.svelte';
  import UpdateNotes from '$lib/components/UpdateNotes.svelte';
  import HintLayer from '$lib/components/HintLayer.svelte';

  const appWindow = getCurrentWebviewWindow();
  const PANEL = { w: 448, h: 620 };                                // 面板标称尺寸（CSS px）
  const PANEL_SLACK = 20;                                          // 面板四周留给阴影的余量（CSS px）：必须 ≥ --shadow 的可见半径（main.css 里有实测值），否则阴影被窗口边裁出切线
  const EXPANDED = new LogicalSize(PANEL.w + PANEL_SLACK * 2, PANEL.h + PANEL_SLACK * 2);
  const WORK_MARGIN = 8;                                           // 展开窗口与工作区边缘的最小间距（CSS px）
  /** 卡头那行路径最多放这么多个**等宽字符**（`.rq-ip` 是 10px 等宽，正文到项数之间约 20 格）：
   *  超了从头上砍 —— 尾巴才是"我在哪"，共享项名砍掉不心疼（`title` 里给全）。 */
  const RECT_DIR_MAX = 20;
  const FOLD_MS = 180;                                             // 面板退场 0.16s 走完（已完全不可见）即可缩窗口
  const DOCK_THRESHOLD = 20;                                       // 悬浮球边缘距工作区边缘 ≤ 此值即贴边收起（CSS px）
  const DOCK_EXPOSE = 1 / 3;                                       // 贴边收起后仍露在屏幕内的比例（其余推到屏幕外）
  const DOCK_SETTLE_MS = 160;                                      // 拖动停手多久后判定吸附（OS 拖动期间 move 事件成串到达）
  const DRAG_POLL_MS = 60;                                         // 还按着鼠标时轮询「松手了没有」的间隔
  const START = circleLayout();                                    // 折叠态几何的起始值（形态未知前按圆球那一档，见下面的 orbOffset）
  // 通知气泡甩入/甩出的时长。`prefers-reduced-motion` 下归零：动效可以省，功能不能省
  // （收/展、确认都照旧）。
  const MOTION = typeof matchMedia === 'function' && matchMedia('(prefers-reduced-motion: reduce)').matches ? 0 : 200;
  /**
   * 视口追赶窗口的**总预算**（ms）：正常一帧内就到，所以这个数是"明显不对了"的界线而不是等待时间。
   *
   * 为什么必须是时间预算：原来数的是帧数（6 帧），而**帧不是时间的函数** —— 页面被判为隐藏时
   * （窗口被别的窗口整个盖住、被最小化、远控切换会话）rAF 会被节流甚至整个不跑，那时 6 帧
   * 可能是 6 秒，也可能是永远。而这段等待正好落在"球已经藏起来、面板还没显形"那段**空窗**里
   * （见 main.css 的 `.orb-stage.hold` / `.panel`），窗口是透明无边框的 —— 空窗和"窗口不见了"
   * 在用户眼里是同一件事。
   */
  const VIEWPORT_WAIT_MS = 240;
  /** 单帧等待的上限（ms）：rAF 不来就用定时器把循环推下去（定时器在后台只是被限到 1s，不会停）。 */
  const FRAME_FALLBACK_MS = 60;
  /**
   * 一趟转换的兜底时限（ms）：正常展开/收起最多 ~250ms 落地，超过这个数就按"卡住了"处理
   * （见 `releaseStuckOrb`）。
   */
  const STUCK_MS = 1200;
  /** rAF 或定时器，谁先到算谁：rAF 停摆时循环仍然能往前走。 */
  function nextFrameOr(ms: number): Promise<void> {
    return Promise.race([
      new Promise<void>((r) => requestAnimationFrame(() => r())),
      new Promise<void>((r) => setTimeout(r, ms)),
    ]);
  }

  /**
   * 等**这一帧真的画出来**（样式已经落到屏上），再做下一步 —— 与 `nextFrameOr` 的区别是
   * 后者只保证"rAF 回调跑到了"，而 rAF 回调仍在绘制**之前**：隐藏/位移这类要与 OS 窗口动作
   * 抢顺序的事，等一帧 rAF 不够（实测窗口先搬走、卡片晚一帧才藏，屏幕上就是卡片横跳一次）。
   *
   * 用**两帧 rAF**：第二个回调落在第一帧绘制之后，那时"藏起来"已经真的在屏上了。
   * rAF 被节流（窗口被遮住/后台）时退回 `FRAME_FALLBACK_MS` —— 宁可少等，别卡住。
   */
  function afterPaint(): Promise<void> {
    return new Promise<void>((resolve) => {
      let done = false;
      const finish = () => { if (!done) { done = true; resolve(); } };
      requestAnimationFrame(() => requestAnimationFrame(finish));
      setTimeout(finish, FRAME_FALLBACK_MS);
    });
  }

  /**
   * 等 WebView2 的 CSS 视口跟上 OS 窗口尺寸。
   * SetWindowPos 之后视口尺寸会滞后 1~2 帧，此时布局仍按旧宽度算 ——
   * 面板若在这期间开始淡入，就会先以窄条出现再跳宽（右边缘闪一下）。
   */
  async function waitForViewport(width: number, height: number) {
    const deadline = Date.now() + VIEWPORT_WAIT_MS;
    let frames = 0;
    while (Date.now() < deadline) {
      if (Math.abs(window.innerWidth - width) <= 1 && Math.abs(window.innerHeight - height) <= 1) return;
      frames += 1;
      await nextFrameOr(FRAME_FALLBACK_MS);
    }
    console.warn(`展开：视口尺寸未在 ${VIEWPORT_WAIT_MS}ms 内跟上窗口（等了 ${frames} 帧），按当前尺寸继续`);
  }

  let expanded = $state(false);
  type PanelTab = 'convos' | 'files' | 'devices' | 'settings';
  type PanelSeg = 'inbox' | 'local' | 'browse';
  /** 托盘右键菜单动作的结果（后端 `orb://tray_action` 的载荷，与 `tray::TrayAction` 对齐）。 */
  type TrayAction =
    | { kind: 'copied'; text: string }
    | { kind: 'copy_failed' }
    | { kind: 'open_failed'; error: string };
  let panelTab = $state<PanelTab>('convos');
  let panelSeg = $state<PanelSeg>('inbox');
  let browsePeerId = $state<string | null>(null);
  let panelRefresh = $state(0);
  let dragging = $state(false);
  /**
   * 拖入的落点正在**那条开着的会话**上（`dropInConvo`）：松手即推送给这条会话的收件人，
   * 不再登记成共享项（F-111）。
   *
   * 只用来画预告（会话浮层描一圈主色 + 一句提示）。**真正走哪条路不读它** —— `drop` 那一刻
   * 按坐标现判：`over` 与 `drop` 之间指针还在动，拿上一次 `over` 的结果去决定结果是错的。
   */
  let convoDropHot = $state(false);
  /** 拖入主界面、松手会登记成本机共享项时的中央预告。 */
  let mainDropHot = $state(false);
  // 折叠态悬浮形态（设置里选的那一档，落盘在后端 `AppSettings.orbShape`）：
  // circle = 62px 圆球（`Orb.svelte`），rect = 圆角矩形悬浮框（`RectOrb.svelte`）。
  let orbShape = $derived(getSettings()?.orbShape ?? 'circle');
  // 是否显示悬浮窗（桌面端设置，默认开）：关闭后是纯托盘模式 —— 启动与收起直接隐藏
  // 主窗口到托盘，不渲染悬浮体；面板仍可由托盘/热键/悬停卡片打开。
  let showOrb = $derived(getSettings()?.showOrb !== false);
  /** 隐藏到托盘失败时的退路：把悬浮体重新显示出来，避免整窗空白。 */
  let trayHideFailed = $state(false);
  // 悬浮体在窗口内的绝对偏移（CSS px）：切换窗口时由 JS 更新，配合 holdOrb 隐藏保证不错位。
  // 起始值取圆球那一档（首帧时设置还没回来，形态未知）；形态一到位，下面那个改窗口尺寸的
  // `$effect` 会把偏移与热区按真实形态重设一遍（`resetOrbDom`）。
  let orbOffset = $state({ x: START.widget.x, y: START.widget.y });
  // 悬停热区（窗口内偏移 + 尺寸，CSS px）：**收起态屏上看得见的那一条** —— 贴边时是露出那截
  // 弧的方框 / 那条竖条，呼出阈值就是它（见 `planDock` / `planRectDock` 的 `zone`）；悬浮体滑回
  // 完整位之后由 `collapsedHitRects` 把它并进来。未贴边时就是悬浮体本身
  let orbZone = $state<ScreenRect>({ x: START.widget.x, y: START.widget.y, w: START.widget.w, h: START.widget.h });
  // 贴边收起时两颗角标各自绕球心的转角（度）：左 = 黄（通知数）、右 = 绿（长连接设备数）。
  // 数值由贴边方向定（`spinForDock`）：同号 = 整对一起扫、一正一负 = 两条臂各自荡开（贴上）
  let badgeSpin = $state<BadgeSpin>({ left: 0, right: 0 });
  // 圆角矩形悬浮框的贴边方向（-1 贴左 / 1 贴右 / 0 未贴）：收起态的竖条钉在悬浮框哪一端、
  // 两枚角标落在竖条的哪两条边、卡与竖条谁渐显，全由它定。是 `badgeSpin` 在那一档的对应物。
  let rectDock = $state<DockAxis>(0);
  // 右键菜单：开在哪（窗口 CSS px）、开的是什么（`kind` 决定菜单画哪一组），外加一个"这次是
  // 折叠态卡片上开的那一份"的标记（`orb`，见 `orbCtxOpen`）。开与关只有两条路：面板里的各行
  // 派 `od:ctx` 事件（见 `handleCtx`），卡片那一档直接调 `openRectCtx`。
  type CtxState = { x: number; y: number; kind: 'share' | 'device' | 'peer' | 'chat' | 'convo' | 'inbox' | 'orb'; el?: HTMLElement; shareId?: string; shareName?: string; path?: string; isDir?: boolean; size?: number; writeAllowed?: boolean; deviceState?: string; deviceOnline?: boolean; deviceNeedsPair?: boolean; deviceId?: string; peerId?: string; name?: string; chatId?: string; chatFull?: string; chatSel?: string; chatKey?: string; chatQuote?: boolean; chatResend?: boolean; chatImagePath?: string; chatStickerPath?: string; chatStickerName?: string; convoKey?: string; convoPeerId?: string; convoThread?: boolean; convoBc?: boolean; convoBrowse?: boolean; orb?: boolean; placed?: boolean; menuW?: number; menuH?: number; trashCount?: number | null };
  let ctxState = $state<CtxState | null>(null);
  /** 当前打开「共享设置」弹窗的共享项 id；null = 关闭。 */
  let shareSettingsId = $state<string | null>(null);
  /** 当前打开「共享权限」弹窗的设备 id；null = 关闭。 */
  let deviceShareSettingsPeerId = $state<string | null>(null);
  /** 当前打开「查找聊天记录」弹窗的会话键；`null` = 弹窗关闭（跨会话全局搜索在会话页行内展开）。 */
  let chatSearchKey = $state<string | null>(null);
  /** 会话页实例：Ctrl+K / Ctrl+F 需要切回会话页签后调用它的行内搜索入口。 */
  let convosPage: ReturnType<typeof DesktopConvosPage> | null = $state(null);
  /** 设备页与文件三页签实例：Ctrl+F 按当前主页面调用各自的「搜索当前页」入口。 */
  let devicesPage: ReturnType<typeof DesktopDevicesPage> | null = $state(null);
  let inboxPage: ReturnType<typeof DesktopInboxPage> | null = $state(null);
  let localPage: ReturnType<typeof LocalTab> | null = $state(null);
  let browsePage: ReturnType<typeof DesktopBrowsePage> | null = $state(null);
  /** 重命名本机共享项弹窗（只改显示名，不动磁盘文件名）。 */
  let renameShareState = $state<{ id: string; rawName: string; value: string; busy: boolean; error: string | null } | null>(null);

  type HistoryPanel = {
    open: boolean;
    loading: boolean;
    error: string | null;
    title: string;
    path: string;
    isDir: boolean;
    entries: ShareUpdateEntry[];
    peerId: string | null;
    shareId: string;
    parent: { path: string; title: string } | null;
  };
  let historyPanel = $state<HistoryPanel | null>(null);
  let historySeq = 0;
  /** 共享项回收站弹窗：`shareId=null` 全局；`relPath` 非空 = 共享树内「历史版本…」筛选。 */
  let trashDialog = $state<{ shareId: string | null; shareName: string | null; relPath: string | null } | null>(null);
  /**
   * 应用内确认框的状态。所有需要"用户点一下才继续"的桌面动作都走 `askInApp`，
   * 不再调 `@tauri-apps/plugin-dialog` 的 `ask`：系统弹窗的图标、字体和按钮风格
   * 与本应用的对话框不是一套。`resolve` 让调用方可以 `await`，形状与 `window.confirm` 同义。
   */
  type InAppConfirm = {
    title: string;
    message: string;
    confirmLabel?: string;
    cancelLabel?: string;
    /** 危险动作：确认键走红色，初始焦点落在「取消」上。 */
    danger?: boolean;
    resolve: (ok: boolean) => void;
  };
  let confirmState = $state<InAppConfirm | null>(null);
  let blockedDevicesOpen = $state(false);
  let clipboardSyncOpen = $state(false);

  function askInApp(options: Omit<InAppConfirm, 'resolve'>): Promise<boolean> {
    // 同一时刻只留一个：后来的把前一个按"取消"结算，别让调用方的 await 永久悬着。
    confirmState?.resolve(false);
    return new Promise((resolve) => {
      confirmState = { ...options, resolve };
    });
  }

  function settleConfirm(ok: boolean): void {
    const current = confirmState;
    if (!current) return;
    confirmState = null;
    current.resolve(ok);
  }
  /**
   * 折叠态卡片上那个右键菜单是不是开着（`ctxState.orb`，见 `openRectCtx`）。
   *
   * 它只有一个用处，且只在**贴边收起**那一档：**保持 `reveal`**（指针从卡片挪到菜单上时，
   * 卡片不许缩回竖条 —— 缩回去的同一刻可点区域也只剩那条竖条，菜单当场变得点不着，见
   * `collapsedHitRects`）。未贴边时卡片本来就一直在，这个标记等于没作用。
   */
  let orbCtxOpen = $derived(ctxState?.orb === true);
  /**
   * 菜单那一档的**窗口账**：菜单要长在指针的右下（右边不够就左下），而折叠态窗口只有 236×162 ——
   * 只能先把窗口撑大（见 `placeOrbMenu`）。`grown` = 撑过（关菜单时要缩回去）；`shift` = 窗口原点
   * 反向挪过多少（CSS px）：窗口内的东西要整体平移这个量才在原地不动，值交给 `--menu-dx/dy`
   * （`.orb-stage.menu` 的 transform，见 main.css）。菜单**不在** stage 里，坐标不受它影响。
   */
  let orbMenuGeo = $state<{ grown: boolean; shift: { x: number; y: number } }>({ grown: false, shift: { x: 0, y: 0 } });
  /** 撑窗那一两帧里卡片先不出镜：原点在挪，画面上会跳（见 main.css 的 `.menu-busy`）。 */
  let orbMenuBusy = $state(false);
  /** 解除 `orbMenuBusy` 的那一帧：卡片要**直接**出现，不能按默认的 0.15s 淡回来
   *  （否则菜单从左边长出来、卡片还在原地渐显，看起来就是闪一下）。只挂一帧，见 `placeOrbMenu`。 */
  let orbMenuSnap = $state(false);
  /** 缩窗那一趟还在飞（窗口还没回到折叠态那一档）：新一次落点得先等它 —— 两次 `SetWindowPos`
   *  同时在飞，后到的说了算，窗口会停在错的那一档。 */
  let orbMenuRestoring: Promise<void> | null = null;
  // 贴边态"悬停显示"的两个开关（`--orb-zone` 的 `.reveal`，见 `setDockOrb` 与 markup）：
  // `zoneHot` = 指针在热区内、且这次进入允许显示；`zoneHold` = 落位之后压住的那一次。
  let zoneHot = $state(false);
  let zoneHold = $state(false);
  /**
   * `.reveal` 的最终开关 = 悬停呼出 **或** 拖着东西进来。
   *
   * 拖入这一路必须单独接：OS 的文件拖动（OLE 拖放）走的是自己的模态循环，WebView 收到的是
   * Tauri 转来的 `onDragDropEvent`，**收不到 pointerenter / `:hover`** —— 只认指针的那套显示逻辑
   * 在拖动下整个是哑的。而贴边收起时屏上看得见的只有那条竖条 / 露出的那截弧，用户拖过去
   * 什么也看不到（`.orb-stage.drag` 那圈高亮描在球与卡片上，两者此刻都在窗口外），松手却真的
   * 会登记成共享项 —— 有结果、没预告。
   *
   * 于是拖入沿用**与悬停同一档显示**：悬浮体滑回完整可见 + 那圈主色高亮。语义也对得上 ——
   * 落下 = 登记为本机共享项，落点就是悬浮体本身。
   *
   * 但**不展开面板**：展开要在拖动模态循环中途 `SetWindowPos`，落点目标（`IDropTarget`）在
   * 拖动期间被搬走/改尺寸，抖动与丢目标都是自找的；而"面板上的落点"只有会话浮层那一块
   * （见 `dropInConvo`），它本来就只在面板**已经展开**时才看得见、才谈得上落点，所以这一路
   * 永远不会因为"面板收着"而缺预告。
   *
   * 第三路是**卡片上开着的右键菜单**（`orbCtxOpen`）：菜单画在卡片外面（窗口坐标，可能压着
   * 卡片右下那圈余量），指针从卡片挪到菜单上那一刻 `pointerleave` 就把这一档关掉了 ——
   * 卡片缩回竖条的同时可点区域也只剩那条竖条，菜单落在那块「不吃了」的区域里，点下去穿到桌面。
   * 菜单开着 = 这次交互还在悬浮体上，所以它也算一档"呼出"。
   */
  let reveal = $derived(zoneHot || dragging || orbCtxOpen);
  // 折叠态贴边方向（最近一次落位判定的结果，`{0,0}` = 未贴边）。只有展开时用一次：
  // 贴边那一档的中心点多半在屏幕外（悬浮体大半被推出去了），展开要改成"窗口贴住工作区边"
  // —— 见 `expand` 里给 `planExpansion` 的 margin。
  let dockAxis = $state<{ x: DockAxis; y: DockAxis }>({ x: 0, y: 0 });
  // true = 悬浮球强制隐藏（切窗口期间）；用 transition:none 立即生效，不能让它带过渡露脸
  let holdOrb = $state(false);
  // 展开时记下的**悬浮体本体中心**（球心 / 卡片白底中心，屏幕物理像素）：展开/收起唯一的参考点。
  // 面板的可视盒角落在它上面；记它而不是 OS 窗口左上角 —— 窗口 = 悬浮体 + 四周余量，两种形态的
  // 余量与尺寸都不同，记窗口的话同一个悬浮体位置会展开出两个地方（见 `orbLayout.planExpansion`）。
  let orbAnchor = $state<{ x: number; y: number } | null>(null);
  // 展开态窗口矩形（物理像素）：收起时与「当前窗口位置」作差，得到窗口被拖动的位移
  let expandedRect = $state<ScreenRect | null>(null);
  // 折叠态窗口尺寸已经按哪一档形态归过位（`resetOrbDom` 那一档）：见下面改窗口尺寸的 `$effect`
  let sizedShape = $state<OrbShape>('circle');
  let foldTimer: ReturnType<typeof setTimeout> | null = null;
  let opening = false;
  /** 收起动画在飞（从 `collapse` 到 `revealDock` 落地）：与 `opening` 对称的闸门。 */
  let closing = false;
  /**
   * 动画期间收到的最后一次「想开 / 想关」意图。
   *
   * `expand` / `collapse` 都要走好几步 `await`（SetWindowPos + 视口追赶），期间再按热键
   * 若直接开第二趟，两趟会抢同一个窗口矩形，出现整窗空白或球落到错误位置。这里不并发，
   * 只记最后一次意图，落地后 `flushPendingOpen` 再执行。
   */
  let pendingOpen: boolean | null = null;
  let settling = false;   // 落位判定进行中（含「等松手」轮询）：防止 move 事件重复起一轮
  // 三处转换的兜底定时器（见 `releaseStuckOrb`）：展开那一趟、收起那一趟、折叠态菜单撑窗那一趟。
  // 它们各自卡住的方式不同（`expand` 卡在 IPC/视口等待、`collapse` 卡在 settleCollapse、
  // `placeOrbMenu` 卡在 orbSetRect），但后果一样：**整窗空白**。
  let stuckTimer: ReturnType<typeof setTimeout> | null = null;
  let foldFailsafe: ReturnType<typeof setTimeout> | null = null;
  let menuFailsafe: ReturnType<typeof setTimeout> | null = null;
  let settleFailsafe: ReturnType<typeof setTimeout> | null = null;
  let recovering = false; // 看门狗要求的那次几何重排进行中（防重入）

  // 发送侧：一次推送操作（可能覆盖多台设备）= 一张卡。是个列表而不是单张：同时在推两批
  // （或一边推一边还在等上一批）时，两张卡各自走完，不会被后来者顶掉 —— 顶掉等于把前一条
  // 的进度条凭空抹掉。
  //
  // 数据全部来自后端的 `push://batch` 快照（`BatchView`）：每台的成败、还差几台、
  // 聚合进度都是后端算好的 —— 界面不做"把 N 条邀请事件拼成一张卡"的聚合运算，
  // 否则同一张卡就有两处真相（谁先到先算谁的）。单台推送也是一批（只有一条目标）。
  let pushBatches = $state<PushBatch[]>([]);
  /** 一批超过 5 台时列表先只列 4 行：展开了的批次记在这里（按 batchId）。 */
  let expandedBatches = $state<Record<string, boolean>>({});
  /** 已经收过尾的批次（toast/定时收起只做一次，快照可能连着来好几条终态）。 */
  const settledBatches = new Set<string>();
  /**
   * 已经从界面上收掉的批次（墓碑）：迟到的终态快照**不能再把卡片加回来**。
   *
   * `push://batch` 对没见过的 batchId 是直接追加的，而 `dropBatch` 之后仍可能来一拍
   * （对账补账 / `late_success` 纠正 / 初值拉取晚到）—— 没有墓碑，那张已经被用户
   * 收掉的卡就会原地复活，且再没有任何事件会来收它。
   */
  const closedBatches = new Set<string>();
  /** 墓碑只防迟到事件，留最近这些就够（batchId 是 UUID，不会复用）。 */
  const CLOSED_BATCHES_MAX = 128;
  // 接收侧：待处理的通知（推送邀请 / 接收中 / 已收到待确认 / 接收失败）。
  // 悬浮球左上角的数字就是这个数组的长度 —— 卡片/气泡撤掉，数字就减。
  type PushNotice = {
    inviteId: string;
    /**
     * invite    未绑定设备发来的邀请：要用户点「接收/拒绝」（底部那张全宽卡）
     * receiving 传输进行中（底部那张全宽卡，带进度与「取消」）
     * done      已经收完，**等用户确认**（右下角气泡，点了「知道了」才消失）
     * failed    失败，同样等用户确认（右下角气泡）
     * pair      对端发来的**配对邀请**：点「接收」即配对（免输入配对码，F-12）
     * pairWait  本机**发出去**、还在等对端在它的通知里处理的配对邀请（带「取消」）
     * link      对端发来的**长连接请求**（F-16 的同意制）：点「接受」才建链
     * linkWait  本机发出去、还在等对端点头的长连接请求（带「取消」）
     */
    kind: 'invite' | 'receiving' | 'done' | 'failed' | 'pair' | 'pairWait' | 'link' | 'linkWait' | 'clip';
    from: string;        // 对方设备名
    name: string;        // 文件/目录名（多选时是容器名）
    size: number;
    isDir: boolean;
    /** 对方这次选了几项（>1 = 多选；通知标题按它换文案）。 */
    count: number;
    received: number;
    error?: string;
    /** 落盘位置（`<下载目录>/<发送方名>`），只有 done 有。 */
    dest?: string;
    /**
     * 这条通知是**哪台设备**的事（设备 id）。
     *
     * 配对邀请与长连接请求本来就有它，推送那几条补上 `inv.sender.id` —— 设备行头像上那颗
     * 角标（F-112）靠它把"是谁的事"对上号（见下面的 `pendingNoticeCount`）。本机发出去的
     * 两档（`pairWait` / `linkWait`）也带着它，但计数那边把它们排掉：那是**本机在等对端**。
     */
    peerId?: string;
    /**
     * 配对邀请（kind = 'pair'）来自"本机记录里已配对、但没带上本机发给它的凭据"的设备
     * （后端 `pair://invite` 的 `unproven`）。只在本机已知需重新配对时才会放行到这一档，
     * 正文要提醒用户"它自称是老搭档，但凭据对不上"。
     */
    unproven?: boolean;
    /** 邀请路径的 8 位 SAS：两端应显示同一串；`undefined` = 对端版本过旧，无法核对。 */
    sas?: string;
    /** 这条推送走哪套协议（缺省 = `orbdrop`）。LocalSend 的通知要带徽标。 */
    transport?: PeerTransport;
    /** `true` = 对端请求**上传到本机共享项**（与普通推送不同：目标固定、长连接在线就自动收下）。 */
    upload?: UploadDest;
    /** 上传完成时因同名被跳过的项数（历史 `skip` 策略的记录；普通推送没有）。 */
    skipped?: number;
  };
  let notices = $state<PushNotice[]>([]);
  // 铃铛：展开/收起右下角那组"等你确认"的气泡。收起 ≠ 已读 —— 角标照旧挂着。
  let notifOpen = $state(true);
  /**
   * 切「在线 / 离线」：离线 = 隐身（不广播 mDNS、断全部长连接、拒收一切入站请求），
   * 配对关系与共享项都不动。**先收起列表再切** —— 与点图标按钮同一套手感，
   * 也让"框长回去"和"状态变了"是同一段动画里的事。
   */
  async function setLocalOnline(on: boolean) {
    if (on === isLocalOnline()) return;
    const prev = isLocalOnline();
    noteLocalOnline(on);
    try {
      await setOnline(on);
      toast(on ? t('已切回「在线」，重新对局域网可见') : t('已切到「离线」，本机对局域网隐身'));
    } catch (e) {
      noteLocalOnline(prev);
      toast(typeof e === 'string' ? e : t('切换在线状态失败'));
    }
  }
  // 文件选择框的请求：标题/说明/确认按钮文案 + 确认动作。推送与「添加共享项」都用它 ——
  // 同一个选择框只该有一套开关方式，所以这里存的是**要开成什么样**，而不是某个具体用途。
  let picker = $state<{
    title: string;
    sub: string;
    confirmLabel: string;
    onConfirm: (items: LocalPick[]) => void;
  } | null>(null);
  // Pair dialog state: we display our own code (issued by the backend) and
  // accept the code the other side displays in the same dialog.
  type PairDialog = {
    peerId: string | null;   // null = still picking a target device
    peerName: string | null;
    code: string;            // our code, shown for the peer to type in
    remaining: number;       // seconds left on `code`; 0 while refreshing
    input: string;           // the code shown on the peer's screen
    busy: boolean;
    error: string | null;
    ip: string;              // manual-add target (F-11)
    port: string;
  };
  let pairState = $state<PairDialog | null>(null);
  let pairTimer: ReturnType<typeof setInterval> | null = null;
  /** 每次打开/关闭配对框都换一代：已关闭的框发出的异步结果不能把框重新弹出来。 */
  let pairToken = 0;
  /**
   * 设备备注对话框（F-101）：右键设备行 →「修改备注」开的那一个。
   *
   * `saved` 是**打开那一刻后端里存着的备注**（'' = 没备注）：用它决定画不画「清除备注」
   * 那颗按钮，以及保存后该说"已设置"还是"已清除"——判断依据是后端给的值，不是输入框里
   * 用户刚敲的东西。
   *
   * `rawName` 是对端自己的设备名（**不含**备注）：对话框里"当前设备名"与保存后的提示都报它。
   * 报显示名的话，改备注这件事就变成"把「客厅台式机(DESKTOP-ABC)」的备注设为「书房笔记本」"
   * —— 一句里两半都在说备注，反而看不出改的是哪台机器。
   */
  let remarkState = $state<{ peerId: string; rawName: string; value: string; saved: string; busy: boolean; error: string | null } | null>(null);
  // Toast messages
  let toasts = $state<{ id: number; msg: string; leaving: boolean }[]>([]);
  /** 收起态也要让用户知道的提示（目前是自动写回冲突/失败）：排队等面板展开再弹，并计入角标。 */
  let importantToasts = $state<{ id: number; msg: string }[]>([]);
  let toastId = $state(0);

  let connectedCount = $derived(getDevices().filter(d => d.connected).length);
  // 铃铛的角标：面板右下角那组气泡里还有几件"等你处理"的事（通知，加发送侧那张
  // "有台没成"的卡 —— 见下面的 `pushPendingCount`）。
  // 铃铛收起的不只是"通知"—— 发送方的进度卡也在同一组里，但**在途的那几张不进角标**：
  // 那是"本机在做事"，不是"有事等你"。所以"收起后角标是 0、组里却还挂着一张进度卡"
  // 是刻意的一档，不是错位。
  // 「更新这件事」此刻该不该占一格（提示 → 点过「立即更新」之后的进度/失败）：后端那份
  // 状态归 store，这里只读。`silent` 那道门在 store 里 —— 用户自己检查来的结论不进这一格。
  let updateTask = $derived(upd.updateTask());
  // Windows 防火墙首次运行提示（N-06）：按程序路径放行，不绑端口。状态归 store/后端，
  // 面板展开时弹授权框；点「稍后」由后端按当前 exe 路径记下，设置页仍可随时补加。
  let firewallPrompt = $derived(fw.firewallPrompt());
  let firewallBusy = $derived(fw.isFirewallBusy());
  let firewallDismissing = $state(false);
  let firewallError = $state<string | null>(null);
  /** 收起主界面时把防火墙提示一并收起；后端提示清掉后重新允许出现。 */
  let firewallPromptHidden = $state(false);
  $effect(() => {
    if (!firewallPrompt) firewallPromptHidden = false;
  });
  /** 下载进度百分比（不知道总长时是 0，那一格退化成"正在下载 + 已下多少"）。 */
  let updatePct = $derived(
    updateTask?.size ? Math.min(100, Math.round((updateTask.received / updateTask.size) * 100)) : 0,
  );
  // 一检测到新版就把右下角那组通知打开：铃铛可能被用户收着，而"有新版本"不该等他想起来再点。
  // 这里只认 `updateTask`（更新这件事本身），用户主动收起铃铛不会让这个 effect 重跑。
  $effect(() => {
    if (updateTask?.phase === 'available') notifOpen = true;
  });
  /**
   * 发送侧那几张卡里**还该进角标**的件数。
   *
   * 本机自己推出去的一律不算：等对方同意、正在传、已发完（那 3 秒待收窗口）—— 这些都是
   * "本机在做事"，不是"有事等你"。卡片照旧挂在右下角那组气泡里（面板展开就见得到），但
   * 铃铛角标与悬浮球左上角那颗**不为它涨**：自己传个文件却让球上顶着一个数、托盘跟着闪，
   * 等于拿"有事等你"的提示去报"我正忙着"。**一批多设备推送算一件**（点一次得到一张卡）。
   *
   * 唯一例外是**有台没成、卡片粘着等「知道了」**那一档（`batchSticky`：多台、已落定、
   * 有失败）—— 那确实有一件事等着人看，而面板收着时球上那颗数是唯一还看得见的提示，
   * 与接收侧那条 `failed` 通知进角标是同一个道理（单台失败走 toast + 当场收卡，不留卡，
   * 所以这里也不会把它数进去）。
   */
  let pushPendingCount = $derived(pushBatches.filter(batchSticky).length);
  // 「更新这件事」也算一件：后台检查发现新版（或已经点过「立即更新」）时，
  // 它就和那些"等你确认"的通知一样占着右下角一格（见上面的 `upd.updateTask`）。
  let notifCount = $derived(
    notices.length +
      pushPendingCount +
      (updateTask ? 1 : 0) +
      (firewallPrompt ? 1 : 0) +
      importantToasts.length,
  );
  // 底栏右下角那格版本号：**与设置里「当前版本」同一个源**（后端 `UpdateState.current`，
  // 也就是 `tauri.conf.json` 的 version）。写死字面量的话，`npm run bump` 之后底栏就停在
  // 上一版上，跟设置里那格对不上 —— 版本号只该有一处真源。
  // 还没读到（后端那条命令没回来）时跟设置里一样显示 `…`。
  let appVersion = $derived(upd.getUpdateState()?.current ?? '…');
  // 会话侧"等你处理"的数：未读 + 还没确认的群邀请（见 store 里的 `convoBadgeTotal`）。
  // 邀请卡只画在会话列表那层 —— 不计数的话面板收着时它就完全没有提示。
  let convoBadgeCount = $derived(chat.convoBadgeTotal());
  // 底栏「会话」那颗角标的读屏文案：未读与群邀请是两个数，合成一个数字就说不清是哪一类。
  // 悬浮球左上角那颗角标：**同一组东西再加上会话侧那一堆**。未读消息与群邀请也是"有事等你"，
  // 而面板收着的时候，那颗球是唯一还看得见的提示（铃铛只数它自己那组气泡里的东西 —— 会话
  // 不进那一组，所以铃铛角标跟着涨就会「说 3 件、点开只有 2 件」）。打开那个会话即已读、
  // 群邀请点了「加入」或「拒绝」即消失，数自己就掉。
  let orbNotifCount = $derived(notifCount + convoBadgeCount);
  // 托盘图标上的红点与闪动 = **悬浮球左上角那颗角标同一个数**（`orbNotifCount`）：球上有数
  // ⇔ 托盘上有红点，两处显示一起动。后端只收一个布尔（有没有事），"是哪一件事"留在这一层
  // —— 左键单击落点时按下面那份判断决定开哪儿（见 `openTrayAlert`）。
  //
  // `trayAlertOn` 刻意是普通变量而不是 `$state`：这个 `$effect` 里**读**它，`$state` 的话
  // 一次写入就会把自己再触发一遍（角标来回动时 ping-pong）。
  let trayAlertOn = false;
  $effect(() => {
    const on = orbNotifCount > 0;
    if (on === trayAlertOn) return;
    trayAlertOn = on;
    traySetAlert(on).catch((e) => console.error('托盘提示状态同步失败:', e));
  });
  // 托盘 tooltip 的一行通知摘要：悬停托盘图标即可看到，不展开主界面。由 `orbNotifCount`
  // 同一组待办汇总；没有待办时推空串 → 后端回落为在线/离线文案。构建过程调用 `t()`，
  // 所以切换语言 / 未读 / 群邀请 / 更新状态变化时这个派生值都会重算并再推一次。
  const traySummaryInput = $derived.by((): TraySummaryInput => {
    const updateVersion =
      updateTask && updateTask.phase !== 'error' ? updateTask.version : null;
    const pendingInvites = chat.pendingGroups();
    return {
      unreadTotal: chat.unreadTotal(),
      unreadConvos: chat.trayUnreadConvos(),
      pendingGroups: pendingInvites.length,
      pendingInvites,
      notifCount,
      updateVersion,
    };
  });
  let traySummary = $derived.by(() => {
    if (orbNotifCount === 0) return '';
    return buildTraySummary(traySummaryInput);
  });
  // 与 `trayAlertOn` 同理：普通变量记录上次推给后端的摘要，避免 `$state` 自触发；
  // 相同文本不再重复 invoke（后端也会去重）。
  let traySummarySent: string | null = null;
  $effect(() => {
    const text = traySummary;
    if (text === traySummarySent) return;
    traySummarySent = text;
    traySetSummary(text).catch((e) => console.error('托盘摘要同步失败:', e));
  });
  // 托盘悬停卡片的结构化载荷（Windows）：与单行摘要同一份派生数据、同一套优先级，
  // 所有显示文案都在 `buildTrayCard` 里用 `t()` 生成；没有待办时推 null 清空卡片。
  // 载荷对象每次依赖变化都会重建，用 JSON 字符串比较避免同内容重复 invoke（后端也会去重）。
  let trayCard = $derived.by(() => {
    if (orbNotifCount === 0) return null;
    return buildTrayCard(traySummaryInput);
  });
  let trayCardSent: string | null = null;
  $effect(() => {
    const payload = trayCard;
    const key = JSON.stringify(payload);
    if (key === trayCardSent) return;
    trayCardSent = key;
    traySetCard(payload).catch((e) => console.error('托盘卡片载荷同步失败:', e));
  });

  /**
   * 某台设备此刻还挂着几件**等你处理**的通知（设备页头像上那颗角标要的数，见 F-112）。
   *
   * 只数**从它那儿来的**：`pairWait` / `linkWait` 是本机发出去、等对端处理的，挂在对方头上
   * 会读成"它欠本机一件"，实际是本机在等它 —— 排掉。剩下的（推送邀请 / 接收中 / 收完待确认 /
   * 失败待确认 / 配对邀请 / 长连接请求）都是"它那边有事等你"，与右下角那组气泡逐条对应：
   * 气泡撤掉（收下、拒绝、知道、打开目录、超时作废）数字就掉。
   *
   * 设备行上的总数 = 这个 + 会话 store 的 `unreadForPeer`（未读消息）—— 两半各归各自的真相源，
   * 这里不把消息也数一遍。
   */
  function pendingNoticeCount(peerId: string): number {
    return notices.filter((n) => n.peerId === peerId && n.kind !== 'pairWait' && n.kind !== 'linkWait').length;
  }
  // 通知（面板右下角那组气泡）：未绑定的邀请、正在接收、已收到待确认、失败 —— **全都在
  // 这一组里**，形状统一（右对齐、2/3 面板宽，不占满）。要当场点的按钮（接收/拒绝/取消）
  // 就长在气泡里，所以它们不单独占一层。
  // 气泡组容器：新气泡总是贴在最下缘（就是面板右下角），所以每次都把它滚到底。
  let notifEl = $state<HTMLDivElement | null>(null);
  $effect(() => {
    void notices.length;
    void pushBatches.length;
    void updateTask;
    if (notifEl) notifEl.scrollTop = notifEl.scrollHeight;
  });
  // 底栏高度 + 通知组能用的最大高度：两个都量，不写死数字。
  // 通知组的可用区间 = 页面顶边 → 底栏上缘；会话详情页没有底栏，此时按页面自身高度算。
  let footEl = $state<HTMLElement | null>(null);
  let bodyEl = $state<HTMLElement | null>(null);
  let footH = $state(40);
  let notifMaxH = $state(320);
  $effect(() => {
    const foot = footEl;
    const body = bodyEl;
    if (!body) return;
    const measure = () => {
      footH = foot?.offsetHeight ?? 0;
      // 通知组盒子的高度预算 = 页面顶边 → 底栏上缘。会话详情没有底栏时，
      // 留出面板底部同样的一圈呼吸空间即可。
      const top = body.getBoundingClientRect().top;
      const avail = foot ? foot.getBoundingClientRect().top - top : body.clientHeight - 12;
      notifMaxH = Math.max(140, Math.round(avail));
    };
    const ro = new ResizeObserver(measure);
    ro.observe(body);
    if (foot) ro.observe(foot);
    measure();
    return () => ro.disconnect();
  });
  // 每台长连接设备一个浏览标签：长连接是「对方此刻能看到/能被看到」的边界（F-25）。
  let browsers = $derived(getDevices().filter(d => d.connected));
  // 正在浏览的设备掉线/断开长连接后，选择会消失：自动回落，别把用户留在空白页。
  $effect(() => {
    if (browsePeerId && !browsers.some((d) => d.id === browsePeerId)) browsePeerId = null;
  });
  let localCount = $derived(getShares().length);
  let deviceCount = $derived(getDevices().length);
  let serverPortVal = $derived(getServerPort());
  // 本机内网地址（设备页「IP:端口」）：多网卡时只显示首个；完整列表在 `localAddresses` 里。
  let localAddrs = $state<{ primary: string | null; all: string[] }>({ primary: null, all: [] });
  let localName = $derived(getSettings()?.deviceName || t('本机'));
  let localAddrLabel = $derived(
    localAddrs.primary
      ? `${localAddrs.primary}:${serverPortVal || 3890}`
      : t('未获取到地址'),
  );
  /** 设备页本机卡片的完整地址列表；顺序由后端保证（首选在前）。 */
  let localAddrList = $derived(localAddrs.all.map((ip) => `${ip}:${serverPortVal || 3890}`));
  // 底部「文件」与文件页「收件」共用的未处理数：待接收 + 进行中的推送与对端下载。
  let fileOpenCount = $derived(
    chat.pendingInviteCount() + chat.activeTransferCount() + activePeerDownloadCount(),
  );
  // 收件段的摘要数（待接收 / 进行中 / 已接收）：由 `DesktopInboxPage` 按自己算出的数回报，
  // 供顶栏副标题按当前分段显示 —— 与移动端同一句话。
  let inboxPending = $state(0);
  let inboxActive = $state(0);
  let inboxReceived = $state(0);
  function onInboxCounts(pending: number, active: number, received: number) {
    if (inboxPending !== pending) inboxPending = pending;
    if (inboxActive !== active) inboxActive = active;
    if (inboxReceived !== received) inboxReceived = received;
  }
  let chatThread = $derived(chat.activeThread());
  let chatHeader = $derived(chat.headerInfo(chatThread));
  /** 桌面端主滚动区的视图键：会话列表、文件三段、设备页各自记滚动位置；会话详情不记。 */
  let panelScrollKey = $derived.by((): string | null => {
    if (chatThread) return null;
    if (panelTab === 'convos') return 'desktop:convos';
    if (panelTab === 'files') return `desktop:files:${panelSeg}`;
    if (panelTab === 'devices') return 'desktop:devices';
    return 'desktop:settings';
  });
  let panelScrollRestoring = false;
  let panelScrollRestoreSeq = 0;
  let lastPanelScrollKey: string | null = null;
  function rememberPanelScroll() {
    if (panelScrollRestoring || !panelScrollKey || !bodyEl) return;
    rememberScrollPosition(panelScrollKey, bodyEl.scrollTop);
  }
  $effect(() => {
    const key = panelScrollKey;
    if (key === lastPanelScrollKey) return;
    lastPanelScrollKey = key;
    const seq = ++panelScrollRestoreSeq;
    if (!key) {
      panelScrollRestoring = false;
      return;
    }
    panelScrollRestoring = true;
    void tick().then(() => {
      if (seq !== panelScrollRestoreSeq) return;
      restoreScrollPosition(bodyEl, key);
      requestAnimationFrame(() => {
        if (seq === panelScrollRestoreSeq) panelScrollRestoring = false;
      });
    });
  });
  let panelTitle = $derived(
    panelTab === 'convos'
      ? t('会话')
      : panelTab === 'files'
        ? t('文件')
        : panelTab === 'devices'
          ? t('设备')
          : t('设置'),
  );
  let panelSub = $derived(
    panelTab === 'convos'
      ? t('{online} 台在线 · {total} 台设备', { online: connectedCount, total: deviceCount })
      : panelTab === 'files'
        ? panelSeg === 'inbox'
          ? inboxActive > 0
            ? t('{pending} 个待接收 · {active} 个进行中 · {inbox} 个已接收', { pending: inboxPending, active: inboxActive, inbox: inboxReceived })
            : t('{pending} 个待接收 · {inbox} 个已接收', { pending: inboxPending, inbox: inboxReceived })
          : panelSeg === 'local'
            ? t('{n} 项共享', { n: localCount })
            : t('{n} 台设备可浏览', { n: connectedCount })
        : panelTab === 'devices'
          ? t('本机 · {addr}', { addr: localAddrLabel })
          : t('{brand} v{version} · 局域网文件共享', { brand: appBrandName(), version: appVersion }),
  );
  type PanelAction = { icon: 'plus' | 'refresh'; label: string; run: () => void };
  let panelAction = $derived.by((): PanelAction | null => {
    if (panelTab === 'convos') return { icon: 'plus', label: t('新建会话'), run: () => chat.askNewConvo() };
    if (panelTab === 'files') return { icon: 'refresh', label: t('刷新'), run: () => void refreshPanel() };
    // 设备页已有顶部「配对设备 / 新建会话」两颗整宽按钮：右上角再挂一颗同入口的 + 只是重复。
    return null;
  });
  /** 左下角「端口 · IP」的地址：后端枚举，本机在**启动**与**网卡变化**时各拉一次
   *  （`local://addresses` 只在真的变了的时候发，见 lib.rs 那条 5s 网卡巡检）。 */
  async function refreshLocalAddrs() {
    try {
      localAddrs = await localAddresses();
    } catch (e) {
      console.error('本机内网地址获取失败:', e);
    }
  }

  /** 本机「IP:端口」：默认复制首选；多地址菜单可传入某一项。 */
  function copyLocalAddr(target?: string) {
    const text = target || (localAddrs.primary ? `${localAddrs.primary}:${serverPortVal || 3890}` : '');
    if (!text) return;
    navigator.clipboard.writeText(text).then(
      () => toast(t('已复制 {text}', { text })),
      () => toast(t('复制失败，请手动输入')),
    );
  }

  /** ctxState → BcTarget。label 是给人看的名字（后端拼不出对端共享项的名字），后端优先采用。 */
  function ctxBcTarget(c: CtxState): BcTarget | null {
    if (!c.shareId) return null;                                    // 没有共享项 id 就没有可比较的对象
    const path = c.path ?? '';
    if (c.kind === 'peer') {
      if (!c.peerId) return null;
      const dev = peerShortName(c.peerId);
      const item = path || c.name;                                  // 树内节点用累积相对路径，共享项根用共享项名
      return { kind: 'peer', peerId: c.peerId, shareId: c.shareId, path, label: item ? `${dev} · ${item}` : dev };
    }
    const share = getShares().find((s) => s.id === c.shareId)?.name ?? '';
    const label = path ? (share ? `${share}/${path}` : path) : (share || c.name || '');
    return { kind: 'share', shareId: c.shareId, path, label };
  }

  /** 同一个比较对象（label 只是显示名，不参与比较）。 */
  function sameBcTarget(a: BcTarget, b: BcTarget): boolean {
    if (a.kind !== b.kind) return false;
    if (a.kind === 'share' && b.kind === 'share') return a.shareId === b.shareId && a.path === b.path;
    if (a.kind === 'peer' && b.kind === 'peer') {
      return a.shareId === b.shareId && a.path === b.path && a.peerId === b.peerId;
    }
    // `raw`（槽里那条原文，来自资源管理器）：认不出"是不是同一项"就当不是 ——
    // 菜单因此同时给出「添加到左侧比较位」和「与左侧比对」，两条点了都不会错。
    return false;
  }

  // BC 菜单的显示条件：没装 BC（exePath 为空）、或本机没有可写的槽（slotWritable=false，
  // 即没装过 BC5）时整区隐藏。装了则由「槽里那一项」与「右键这一项」的关系决定文案与可用性。
  let bcMenu = $derived.by(() => {
    const st = getBcStatus();
    const target = ctxState ? ctxBcTarget(ctxState) : null;
    const slot = st.left;
    const thisLeft = !!(target && slot && sameBcTarget(slot.target, target));
    // 对手方 = 槽里那一项（还没人放过左侧、或右键的正是它自己时没有对手方）
    const other = target && slot && !thisLeft ? slot : null;
    return {
      available: st.exePath !== null && st.slotWritable,
      leftLabel: slot?.label ?? null,
      leftExists: slot?.exists ?? true,
      compareLabel: other?.label ?? '',
      compareEnabled: other !== null,
    };
  });

  /**
   * 开/关的唯一入口：动画在飞时只记最后一次意图，不另起一趟。托盘双击、第二份进程、
   * 悬浮球点击和全局热键最后都落到这里（热键多一层 `hotkeyMain` 把当前状态翻成意图）。
   */
  function setOpen(v: boolean) {
    queueOpen(v);
  }

  function queueOpen(target: boolean) {
    if (opening || closing) {
      pendingOpen = target;
      return;
    }
    pendingOpen = null;
    if (target === expanded) return;
    if (target) void expand();
    else collapse();
  }

  /**
   * 全局显隐快捷键（F-03）：
   * - 面板已展开（第二次按）→ 收起。
   * - 展开动画中再按 → 记下"想收"，落地后收起（不并发抢窗口）。
   * - 收起态且有提醒 → 和托盘单击同一条 `openTrayAlert()`，落到那件待处理的事上。
   * - 收起态且没有提醒 → 展开主面板。
   *
   * 注意这里**不**把提醒判断放在最前面：面板已经展开时再按必须是"收起"，
   * 否则有通知时就永远收不起面板（那正是方案 A 的代价）。
   */
  function hotkeyMain() {
    if (opening) {
      pendingOpen = false;
      return;
    }
    if (expanded) {
      queueOpen(false);
      return;
    }
    if (orbNotifCount > 0) {
      openTrayAlert();
      return;
    }
    queueOpen(true);
  }

  /** 一趟开/关落地后执行排队里的最后一次意图。 */
  function flushPendingOpen() {
    if (opening || closing || pendingOpen === null) return;
    const target = pendingOpen;
    pendingOpen = null;
    if (target !== expanded) {
      if (target) void expand();
      else collapse();
    }
  }

  /**
   * 卡上"钻进了哪一个子目录"：**每一页各自独立**（本机页与每台设备页各记自己那一层），
   * `null` = 这一页还在看共享项清单。键是 `RectPage.id`（本机 = `'local'`，设备 = peerId）。
   *
   * `rel` 是**相对共享项根**的路径（`''` = 就在共享项根那一层）：卡上的条目与拖出源都按
   * 「共享项 id + 相对路径」定位，所以进/出只需要一个字符串。共享项自己的名字只在最外那一层
   * 拿得到（子项只给相对路径），于是它跟着往下带（`shareName`），头那行才说得出完整位置。
   */
  type RectDir = { kind: 'local' | 'peer'; shareId: string; shareName: string; rel: string };
  let rectDirs = $state<Record<string, RectDir | null>>({});
  /** 钻进去那一层的内容：键 = `pageId|shareId|rel`。进去时拉一次，**回上一级命中缓存**（不闪加载态）。 */
  type RectKids = { loading: boolean; error: string | null; entries: TreeEntry[] };
  let rectKids = $state<Record<string, RectKids>>({});

  /** 子目录缓存的键：三样都得进键 —— 同一个 shareId 在不同设备页上是两份东西。 */
  function rectKidsKey(pageId: string, loc: RectDir): string {
    return `${pageId}|${loc.shareId}|${loc.rel}`;
  }

  /** 子目录缓存的访问顺序（最近用过的在末尾）：非响应式 —— 它只决定淘汰谁，模板不读它。 */
  let rectKidsOrder: string[] = [];
  /**
   * 子目录缓存的条数上限。键里带 `rel`，每钻一层就是一个新键；不封顶的话，反复进出不同共享项
   * /不同设备页会让这张表一直涨（每条约一整层 `TreeEntry[]`）。32 条足够覆盖"钻进去再退回来"
   * 的常用路径（回上一级命中缓存、不闪加载态这件事不受影响：命中的键都还在表里）。
   */
  const RECT_KIDS_MAX = 32;

  /** 当前正被某一页显示的那几个键（`rectDirs` 指向的层）：它们**不许**被淘汰 —— 淘汰掉的话
   *  下面那个加载 effect 会立刻重新拉一次，正在看的那层目录会闪一下加载态。 */
  function activeRectKidsKeys(): Set<string> {
    const s = new Set<string>();
    for (const [pageId, loc] of Object.entries(rectDirs)) {
      if (loc) s.add(rectKidsKey(pageId, loc));
    }
    return s;
  }

  /** 记一次访问：把键挪到队尾；超上限时从头淘汰最旧的（跳过正在显示的那些）。 */
  function touchRectKids(key: string) {
    const i = rectKidsOrder.indexOf(key);
    if (i >= 0) rectKidsOrder.splice(i, 1);
    rectKidsOrder.push(key);
    if (rectKidsOrder.length <= RECT_KIDS_MAX) return;
    const protect = activeRectKidsKeys();
    let j = 0;
    while (rectKidsOrder.length > RECT_KIDS_MAX && j < rectKidsOrder.length) {
      const old = rectKidsOrder[j];
      if (protect.has(old)) { j += 1; continue; }
      delete rectKids[old];
      rectKidsOrder.splice(j, 1);
    }
  }

  /** 丢掉一页（`pageId`）钻过的全部层缓存。键是 `pageId|shareId|rel`，前缀匹配即可。 */
  function dropRectKids(pageId: string) {
    const prefix = `${pageId}|`;
    for (const key of Object.keys(rectKids)) {
      if (key.startsWith(prefix)) delete rectKids[key];
    }
    rectKidsOrder = rectKidsOrder.filter((k) => !k.startsWith(prefix));
  }

  /**
   * 拉一层目录的内容：本机走自己的 HTTP（`fetchTree`）、对端走后端命令（`peerTree`），
   * 与面板里展开那棵树走的是同一条路（同一份后端、同一套越界防护）。
   */
  async function loadRectKids(pageId: string, loc: RectDir) {
    const key = rectKidsKey(pageId, loc);
    rectKids[key] = { loading: true, error: null, entries: [] };
    touchRectKids(key);
    try {
      const entries = loc.kind === 'local'
        ? await fetchTree(serverPortVal || 3890, loc.shareId, loc.rel)
        : await peerTree(pageId, loc.shareId, loc.rel);
      rectKids[key] = { loading: false, error: null, entries };
    } catch (e) {
      rectKids[key] = { loading: false, error: e instanceof Error ? e.message : t('读取失败'), entries: [] };
    }
  }

  /**
   * 一页要显示的内容：没钻入就是共享项清单（`root`），钻入了就是那一层的内容 + 头上那格
   * 「↰ 上一级」。两种视图共用同一份 `RectPage` 字段（`dir` / `up` / `items` / `loading` / `error`），
   * 卡片那边不用分支。
   *
   * 子项的第二行用 `shareMeta(isDir, null, e.size)`：树里只有大小、没有子项数（那要递归遍历，
   * 面板里那棵树也不显示它），所以目录一律说「文件夹」—— 与"宁可不说，也不报一个没根据的数"同一口径。
   */
  function rectView(pageId: string, root: RectSlot[]): { view: Pick<RectPage, 'dir' | 'up' | 'items'>; loading: boolean | null; error: string | null } {
    const loc = rectDirs[pageId];
    if (!loc) return { view: { dir: null, up: null, items: root }, loading: null, error: null };
    const kids = rectKids[rectKidsKey(pageId, loc)] ?? { loading: true, error: null, entries: [] };
    const parentShare = loc.kind === 'peer'
      ? getPeerSharesState(pageId).items.find((s) => s.id === loc.shareId)
      : undefined;
    const childWriteAllowed = parentShare ? shareWriteAllowed(parentShare) : true;
    const full = loc.rel ? `${loc.shareName}/${loc.rel}` : loc.shareName;
    // 上一格是**父目录**：'a/b' 里回到 'a'，'a' 里回到共享项自己，共享项根再往上就是清单。
    const parentRel = loc.rel.slice(0, Math.max(0, loc.rel.lastIndexOf('/')));
    const upName = loc.rel === '' ? t('共享项')
      : parentRel === '' ? loc.shareName
      : parentRel.slice(parentRel.lastIndexOf('/') + 1);
    return {
      view: {
        dir: { label: full.length > RECT_DIR_MAX ? `…${full.slice(-(RECT_DIR_MAX - 1))}` : full, full },
        up: { name: upName, meta: t('上一级') },
        items: kids.entries.map((e) => ({
          id: loc.shareId,
          path: loc.rel ? `${loc.rel}/${e.name}` : e.name,
          name: e.name,
          isDir: e.isDir,
          available: true,
          size: e.size,
          meta: shareMeta(e.isDir, null, e.size),
          writeAllowed: childWriteAllowed,
        })),
      },
      loading: kids.loading,
      error: kids.error,
    };
  }

  /**
   * 圆角矩形悬浮框那几页：**第一页永远是本机**（本机的共享项，与「本机」标签页同一份
   * `getShares()`；`isDir` / 大小 / 子项数都由后端问来的真元数据），其后每台长连接设备一页
   * （它对本机可见的共享项 —— F-25 的广播范围：只有长连接设备才拿得到开播的那些项）。
   *
   * 本机页的内容与「本机」标签页一致：共享项清单不按广播开关过滤（那是给对端看的口径），
   * 卡上这一页回答的是"我这台机器装了什么"。
   *
   * 每一页还能**钻进去**（双击目录）：那时这一页显示的是那一层的内容，`loading`/`error` 换成
   * 那一层自己的（拉到就换回来，见 `rectView`）。
   */
  let rectPages = $derived.by<RectPage[]>(() => {
    if (orbShape !== 'rect') return [];
    const localRoot: RectSlot[] = getShares().map((s) => ({
      id: s.id,
      path: '',
      name: s.name,
      isDir: s.isDir,
      available: !shareUnavailable(s),
      size: s.size ?? 0,
      meta: shareUnavailable(s) ? t('路径不可用') : shareMeta(s.isDir, s.itemCount, s.size),
    }));
    const localDrill = rectView('local', localRoot);
    const local: RectPage = {
      id: 'local',
      kind: 'local',
      // 本机页写「本机」，不写设置里那个设备名：卡片是**一眼看是哪台机器**的地方，
      // 「本机」这一个词就把"这是我的"说完了；设备名（常是 DESKTOP-XXXX 这种主机名）反而要
      // 用户自己回忆，且它在设置里、给对端看的配对弹窗里都有，不差这一处。
      // 具体身份由下面那行地址（本机 IP:端口）承担 —— 那才是别人拿来连你的东西。
      name: t('本机'),
      ip: localAddrs.primary ? `${localAddrs.primary}:${serverPortVal || 3890}` : '',
      loading: localDrill.loading ?? false,
      error: localDrill.error,
      ...localDrill.view,
    };
    const peers = getDevices()
      .filter((d) => d.connected)
      .map((d): RectPage => {
        const st = getPeerSharesState(d.id);
        const root: RectSlot[] = st.items.map((it) => ({
          id: it.id,
          path: '',
          name: it.name,
          isDir: it.isDir,
          available: !shareUnavailable(it),
          size: it.size ?? 0,
          // 老版本对端不带 size/itemCount（`shareMeta` 认 `undefined`），那时只说类型名 ——
          // 不像上一版那样回退成登记日期（对端看到的是"别人哪天加的"，没有意义）。
          meta: shareUnavailable(it) ? t('路径不可用') : shareMeta(it.isDir, it.itemCount, it.size),
          writeAllowed: shareWriteAllowed(it),
        }));
        const drill = rectView(d.id, root);
        return {
          id: d.id,
          kind: 'peer',
          // 卡片上的设备名走**短名**（F-101：有备注就是备注本身）—— 与本机页写
          // 「本机」同一个目的：一眼看出这是哪一台；地址就在下面一行。
          name: deviceShortName(d),
          ip: `${d.ip}:${d.port}`,
          loading: drill.loading ?? st.loading,
          error: drill.error ?? st.error,
          ...drill.view,
        };
      });
    return [local, ...peers];
  });

  // 钻进去的目录要拉内容：缓存里没有就拉一次（进去/返回上一级都是改 `rectDirs`，这里只负责补数据）。
  $effect(() => {
    for (const [pageId, loc] of Object.entries(rectDirs)) {
      if (!loc) continue;
      const key = rectKidsKey(pageId, loc);
      if (rectKids[key]) { touchRectKids(key); continue; }
      void loadRectKids(pageId, loc);
    }
  });

  // 折叠态窗口的几何：窗口多大、悬浮体（球 / 框）在窗口里的哪一块。全部 CSS px，见 orbShape.ts。
  // 圆角矩形那一档是**定尺**：设备接入/断开（点列画不画）、卡片里 IP 多长都不改窗口宽度。
  const layout = $derived(collapsedLayout(orbShape));

  // 设置里的「显示悬浮窗」被切换时（设置页展开着，所以通常只记录状态；真正隐藏/显示发生在
  // 下一次收起/展开）：
  // - 若此刻折叠着（包括启动设置回来那一下）：关闭 → 立刻藏到托盘；重新打开 → 把窗口叫出来
  //   显示悬浮球/卡片；
  // - 若此刻面板开着：保留当前面板，等下次收起按新设置走（悬浮形态设置项也会跟着隐藏）。
  let lastShowOrb: boolean | null = null;
  $effect(() => {
    const next = showOrb;
    if (lastShowOrb === null) {
      lastShowOrb = next;
      return;
    }
    if (lastShowOrb === next) return;
    lastShowOrb = next;
    if (expanded || opening || closing) return;
    if (!next) {
      holdOrb = true;
      void hideToTray()
        .then(() => { trayHideFailed = false; })
        .catch((e) => {
          console.error('隐藏到托盘失败:', e);
          trayHideFailed = true;
        })
        .finally(() => { holdOrb = false; });
    } else {
      trayHideFailed = false;
      void orbFocus().catch((e) => console.error('显示悬浮窗失败:', e));
    }
  });

  // 卡上那一页的共享项：长连接设备一出现就拉回来（与打开它的标签页走同一条路）。
  $effect(() => {
    if (orbShape !== 'rect') return;
    for (const d of getDevices()) {
      if (!d.connected) continue;
      const st = getPeerSharesState(d.id);
      if (!st.loaded && !st.loading) void loadPeerShares(d.id);
    }
  });

  // 形态一变（且此刻是折叠态），窗口尺寸就跟着归到这一档。位置不动：悬浮体在窗口里的左上角
  // 是固定余量，改尺寸不会让它跳。
  //
  // **`sizedShape` 是那道闩**：形态只能在面板开着时改（「悬浮形态」在设置里，而设置只在展开态
  // 可达），所以收起那条路（`settleCollapse`）天然已经按当前形态归过位、并判过一次吸附 ——
  // 形态一换、`holdOrb` 一落，这个 `$effect` 就会重跑一次，顺手 `resetOrbDom()` 把刚贴好的边
  // 清掉：卡片从贴边竖条弹回完整位。归过位的那一档不再跑，就只剩"启动时设置回来"那一趟。
  $effect(() => {
    const size = layout.size;
    if (orbShape === sizedShape || expanded || holdOrb || opening) return;
    void (async () => {
      try {
        const pos = await appWindow.outerPosition();
        const sf = await appWindow.scaleFactor();
        await orbSetRect({ x: pos.x, y: pos.y, w: Math.round(size.w * sf), h: Math.round(size.h * sf) });
        sizedShape = orbShape;
        resetOrbDom();
      } catch (e) {
        console.error('按形态改折叠态窗口尺寸失败:', e);
      }
    })();
  });

  /**
   * 右键菜单自己的盒子（窗口坐标，CSS px）。菜单是 `position: fixed`，而夹取按**窗口**算
   * （`ctxPlacement` 的 `bounds` = 视口，见 ContextMenu.svelte）—— 所以它可能压在那圈阴影余量上，
   * 报可点区域时得把它并进来，否则探进余量的那一截点不着（点下去穿到桌面去了）。两档都要并：
   * 面板里那一份（余量在面板四周）与**折叠态卡片上那一份**（窗口只有 236×162，菜单很容易探出
   * 卡片本身那几块）。
   *
   * 量 `offset*` 而不是 `getBoundingClientRect()`：菜单出现时带 0.12s 的 `scale(0.96)`
   * （转心在左上角），实时盒子会是缩小后的那一格；`offset*` 就是 `ctxPlacement` 写下的定位值与
   * 菜单的固有尺寸 —— 稳定之后的那一格。
   */
  function ctxMenuRects(): ScreenRect[] {
    if (!ctxState) return [];
    // 折叠态那一份：落点与尺寸都是 App 自己算出来的（`placeOrbMenu`），直接用，**不去 DOM 里读** ——
    // action 把新的 left/top 写进元素与这个 `$effect` 跑在同一批更新里，读 DOM 会读到**上一格**
    // （菜单还没搬过去，报出去的却是旧位置：那一小段屏幕就点不着了）。还没定好落点时它不可见，
    // 也就没有要吃指针的盒子。
    if (ctxState.orb) {
      const w = ctxState.menuW ?? 0, h = ctxState.menuH ?? 0;
      return ctxState.placed && w > 0 && h > 0 ? [{ x: ctxState.x, y: ctxState.y, w, h }] : [];
    }
    const el = document.querySelector<HTMLElement>('[data-od-id="ctx-menu"]');
    return el ? [{ x: el.offsetLeft, y: el.offsetTop, w: el.offsetWidth, h: el.offsetHeight }] : [];
  }

  /**
   * 折叠期该吃指针的那一块（CSS px，窗口内）。
   *
   * **未贴边**时就是"画出来的那件东西"：圆球 = 球本身；圆角矩形 = 卡片，**有点列时**才并上右侧
   * 那 30px（间距 10 + 点列 20）。只有一页时点列不画（`RectOrb` 的 `{#if pages.length > 1}`，
   * 它拿的就是同一个 `rectPages`），那一列就一并交给桌面穿透 —— 不画也不吃指针的一列还占着，
   * 用户看到的就是"点空处没反应"。反过来，点列一画出来就必须留在区域内（指针得能挪上去点它），
   * 所以这个"收窄"只在**没有点列**时发生：`layout.body` 正是 `layout.widget` 减去那 30px
   * （圆球那一档两者相同，`rectPages` 也是空的，同一条式子照样对）。
   *
   * **贴边收起**时只吃**屏上看得见的那一条**（`--zone-*` = 露出的半颗 / 竖条）：呼出阈值就是
   * 看得见的那点儿 —— 悬浮体收进去之后**才会**占的那一大片（圆球一整颗的方框 / 卡片整张，
   * 见 `planDock` / `planRectDock` 的 `zone`）也算进来的话，收起态就在屏幕边上圈着一大块：
   * 指针从旁边路过就把悬浮体呼出来，压在下面的窗口也点不着。
   * 呼出**之后**（`reveal`：悬停，或拖着东西进来 —— 见它的说明）才把悬浮体本体那一块并进来：
   * 那时它已经滑回完整位、指针就落在它上面 —— 不含它的话，指针一离开那一条，窗口就当场穿透、
   * hover 丢掉，滑回来的悬浮体又收回去，一进一出抖个不停。并集里两块都不动，只有悬浮体在中间滑。
   */
  function collapsedHitRects(): ScreenRect[] {
    // 菜单撑窗那一档：窗口原点挪过，窗口内的东西整体反向平移过（`.orb-stage` 的 `--menu-dx/dy`）——
    // 这里报的是**窗口**坐标，所以几块都得跟着挪；不挪的话卡片画在一处、吃点击的却是另一处
    // （整张卡都不响应，点下去穿到桌面）。关着菜单时 `d` 是零，同一条式子照走。
    const d = orbMenuGeo.shift;
    if (dockAxis.x !== 0 || dockAxis.y !== 0) {
      const card = bodyRect({ x: layout.widget.x, y: layout.widget.y });
      const rects = reveal ? [{ ...orbZone }, card] : [{ ...orbZone }];
      return rects.map((r) => ({ ...r, x: r.x + d.x, y: r.y + d.y }));
    }
    const body = bodyRect(orbOffset);
    return [{ x: body.x + d.x, y: body.y + d.y, w: body.w, h: body.h }];
  }

  /** 悬浮体**本体**在窗口里占的那一块（`at` = 它在窗口内的左上角）：
   *  未贴边时它就是可点区域，贴边呼出后是并集里的第二块（那时它停在 `--orb-inset`，
   *  也就是 `layout.widget` 的位置）。有点列时并上右侧那 30px，见 `collapsedHitRects`。 */
  function bodyRect(at: { x: number; y: number }): ScreenRect {
    return { x: at.x, y: at.y, w: rectPages.length > 1 ? layout.widget.w : layout.body.w, h: layout.body.h };
  }

  /**
   * 报给后端的「可点区域」：窗口里该吃点击的那几个盒子（`hit_region.rs` 据此按指针位置开关
   * 整窗穿透）。窗口比看得见的那件东西大一圈，而**透明像素照样算命中** —— 不报的话，那圈余量
   * 会把点击全吃掉（压在下面的窗口收不到，焦点还会被抢走）。
   *
   * 取「当前会吃指针的东西」：
   * - 面板期（含切窗口那一小段 `holdOrb`：面板还画着、窗口还没缩回去）：面板的可视盒，外加开着的
   *   右键菜单（见 `ctxMenuRects`）。面板里的对话框/设置/选择框都挂在面板里，被它的
   *   `overflow: hidden` 裁在面板内，不用另算。
   * - 折叠期：见 `collapsedHitRects`，**同样并上开着的右键菜单** —— 卡片那一档的菜单可能压着
   *   `collapsedHitRects` 那几块之外的余量（菜单比卡片宽/靠下时都会），不并进来，探出卡片的那一截
   *   点下去就穿到桌面了。
   *
   * 这个 `$effect` 会在它读到的每一个状态变化时重跑（形态/偏移/贴边方向/页数/展开/右键菜单…），
   * 所以区域是**动态**的：点列随设备增减出现或消失，那一列的可点性当场跟着变；贴边那一档收起时
   * 只报看得见的那一条，指针落上来（`zoneHot`）再当场把悬浮体本体并进来。
   */
  $effect(() => {
    const rects: ScreenRect[] = expanded || holdOrb
      ? [{ x: PANEL_SLACK, y: PANEL_SLACK, w: PANEL.w, h: PANEL.h }, ...ctxMenuRects()]
      : [...collapsedHitRects(), ...ctxMenuRects()];
    void orbSetHitRegion(rects).catch((e) => console.error('设置可点区域失败:', e));
  });

  /**
   * 折叠态菜单的落点：菜单先渲染出来（`pending`，不可见）→ 量出它多大 → 撑窗 + 定位 →
   * 放开显形（`placeOrbMenu`）。这个 `$effect` 读的是 `ctxState`，所以它跑在 DOM 更新之后 ——
   * 那一刻菜单已经在文档里，量得到。
   */
  $effect(() => {
    const c = ctxState;
    if (!c?.orb || c.placed !== false) return;
    void placeOrbMenu(c);
  });

  /**
   * 菜单关掉（或被面板那一份顶掉）之后，窗口缩回折叠态那一档。读 `orbCtxOpen` 即可：
   * 它一变就说明这一档结束了，而 `restoreOrbWindow` 自己会看 `grown` 决定要不要动手。
   */
  $effect(() => {
    if (orbCtxOpen) return;
    void restoreOrbWindow();
  });

  /**
   * 双击卡上的一格：**目录 = 钻进去，文件 = 打开**。策略全在这里，卡片只负责说"第几页的第几格
   * 被双击了"（它不知道共享项、路径与打开方式）。
   *
   * 共享项的名字只在最外那一层取得到（子项只给相对路径），所以进第二层时从当前那层继承 ——
   * 头那行路径要一直是"共享项名/子路径"。
   */
  function activateRectSlot(page: RectPage, slot: RectSlot) {
    if (slot.available === false) {
      toast(t('路径不可用，已暂停对外共享'));
      return;
    }
    if (!slot.isDir) {
      void openRectFile(page, slot);
      return;
    }
    const cur = rectDirs[page.id];
    rectDirs[page.id] = {
      kind: page.kind,
      shareId: slot.id,
      shareName: cur?.shareName ?? slot.name,
      rel: slot.path,
    };
  }

  /** 回上一层：子目录 → 父目录 → 共享项根 → 共享项清单（`null`）。 */
  function upRect(pageId: string) {
    const loc = rectDirs[pageId];
    if (!loc) return;
    const i = loc.rel.lastIndexOf('/');
    const next = loc.rel === '' ? null : { ...loc, rel: i < 0 ? '' : loc.rel.slice(0, i) };
    rectDirs[pageId] = next;
    // 回到共享项清单（`rectDirs` 变回 `null`）：这一页钻过的那些层再也不会被读
    // （`rectView` 只在 `rectDirs` 非空时才查缓存），留着只会一直占内存 —— 顺手全丢掉，
    // 下次再进去重新拉一次即可。
    if (!next) dropRectKids(pageId);
  }

  /**
   * 右键悬浮窗**本身**（圆球整颗、卡片 header / 空白 / 分页点 / 贴边竖条，以及钻入子目录后的
   * 文件格）：弹出悬浮窗自己的快捷菜单。与内容格那一档（`openRectCtx` 的共享项菜单）分开：
   * 最外层的共享项仍然走共享项菜单，其余都归这里。
   *
   * 与卡片上的菜单共用同一套「先撑窗、再落点、关菜单缩回去」的账（`orb: true`，见
   * `placeOrbMenu` / `restoreOrbWindow`），菜单的落点也由 `placeOrbMenu` 按屏幕工作区现算。
   */
  function openOrbCtx(x: number, y: number) {
    ctxState = { x, y, kind: 'orb', orb: true, placed: false };
  }

  /** 悬浮窗菜单：打开 / 收起面板。 */
  function ctxOrbPanel() {
    if (expanded) collapse();
    else void expand();
  }

  /** 悬浮窗菜单：在线 / 离线直切（与面板右上角、托盘菜单同一条路）。 */
  function ctxOrbOnline() {
    void setLocalOnline(!isLocalOnline());
  }

  /**
   * 悬浮窗菜单：在圆球与圆角卡片之间切换。
   *
   * 先把菜单关掉、等窗口从「为菜单撑大」缩回折叠态那一档，再写设置 —— 形态一变，窗口尺寸那个
   * `$effect` 会按新形态重设窗口并 `resetOrbDom`；两趟 SetWindowPos 同时飞会打架。
   */
  async function ctxOrbShape() {
    const s = getSettings();
    if (!s) return;
    const next = s.orbShape === 'rect' ? 'circle' : 'rect';
    hideCtx();
    await restoreOrbWindow();
    try {
      await updateSettings({
        port: s.port,
        downloadDir: s.downloadDir,
        deviceSubdir: s.deviceSubdir,
        autoAcceptPaired: s.autoAcceptPaired,
        downloadMode: s.downloadMode,
        deviceName: s.deviceName,
        language: s.language,
        autoStart: s.autoStart,
        bcExePath: s.bcExePath,
        autoBroadcastNew: s.autoBroadcastNew,
        stickerSuggestEnabled: s.stickerSuggestEnabled,
        groupRelay: s.groupRelay,
        allowRelay: s.allowRelay,
        relayMemory: s.relayMemory,
        transferWorkers: s.transferWorkers,
        transferBlockMb: s.transferBlockMb,
        showOrb: s.showOrb,
        orbShape: next,
      });
    } catch (e) {
      console.error('切换悬浮形态失败:', e);
    }
  }

  /** 悬浮窗菜单：展开面板并切到设置页。 */
  function ctxOrbSettings() {
    hideCtx();
    selectPanelTab('settings');
    void expand();
  }

  /**
   * 右键卡上的一格：与面板里右键一个共享项**同一个菜单、同一套处理**。
   *
   * - 本机页 → `kind: 'share'`：「打开所在文件夹 / 复制共享路径 / 移除共享项」全落到已有的
   *   那几个 `ctx*` 上；装了 BC 时菜单尾部还有一整片 BC 区（与面板同一份）。
   * - 设备页 → `kind: 'peer'`：「下载到本地」+ 同一片 BC 区（对端共享项在 BC 眼里是 WebDAV
   *   位置，`ctxBcTarget` 会带上 peerId）。本机删不掉别人的共享项，所以这一档没有「移除」。
   *
   * **两页都只有最外那一层**才长菜单：钻进去之后列的是共享项**里面**的东西（那是路径，
   * 不是登记项 —— 本机没有"移除"这回事；设备页则沿用面板里"共享项清单那一层"的口径）。
   * 层级判定与「↰ 上一级」那格一致：它自己右键不做事，与卡片上"单击不做事"同一套克制。
   *
   * `orb: true` 是"这次开在折叠态卡片上"的标记，它带来三件事：`.reveal` 那一档要多算一路
   * （`orbCtxOpen`）、可点区域要把菜单盒并进来、以及**落点由 `placeOrbMenu` 现算**（先撑窗，
   * 再把菜单摆到指针的右下/左下）—— 所以这里先给 `placed: false`：菜单先渲染成不可见，
   * 等落点定好再显形（否则用户会看到它先盖在卡片上、再跳到旁边去）。
   */
  function openRectCtx(pageIdx: number, slotIdx: number, x: number, y: number) {
    const page = rectPages[pageIdx];
    const slot = page?.items[slotIdx];
    if (!page || page.dir || !slot) return;
    // 卡片这一份也要现读槽（与 `handleCtx` 同一理由：资源管理器那边可能刚改过）。
    // 槽按右键项的类型取：对端共享项在 BC 眼里是 WebDAV 位置（文件夹那一档），本机项按 isDir。
    void loadBcStatus(page.kind === 'peer' || slot.isDir ? 'folder' : 'file');
    ctxState = page.kind === 'peer'
      ? {
          x, y, kind: 'peer', peerId: page.id, shareId: slot.id, path: slot.path,
          isDir: slot.isDir, size: slot.size ?? 0, name: slot.name,
          writeAllowed: slot.writeAllowed,
          orb: true, placed: false,
        }
      : {
          x, y, kind: 'share', shareId: slot.id, path: slot.path,
          isDir: slot.isDir, size: slot.size ?? 0, name: slot.name, orb: true, placed: false,
        };
  }

  /** 菜单与屏幕边留的余量（CSS px）：与 `ctxPlacement` 的 `MARGIN` 同一个数。 */
  const MENU_MARGIN = 8;
  /** 撑窗时额外给菜单阴影留的余量（CSS px）：`--shadow` 的可见半径左右 12 / 上 7 / 下 17，
   *  取 16 —— 正好贴着窗口边的话阴影会被硬裁成一条切线。 */
  const MENU_SLACK = 16;

  /**
   * 折叠态那份菜单的**落点与撑窗**：指针的右下（右边的屏幕位置不够就翻到指针左侧，下边同理
   * 翻上去），再按工作区夹一次；随后**把折叠态窗口撑到装得下这一枚菜单**。
   *
   * 为什么要撑窗：菜单是 `position: fixed`，超出窗口的部分会被窗口边硬裁 —— 夹在那 236×162 里
   * 就只能压着卡片本身（用户看到的是"菜单盖住了悬浮框"）。撑出来的那块是**透明**的，也不吃点击
   * （可点区域只报卡片与菜单，见 `collapsedHitRects` / `ctxMenuRects`），所以它只是"菜单够得着
   * 的地方"，不是第二件看得见的东西。
   *
   * 窗口只长大、不缩小：新矩形 = **当前窗口** ∪ 菜单盒，于是卡片、分页点、阴影余量一个都不会
   * 被挤出窗口。原点则**尽量不动**（右下展开那一档根本不动）—— 只有翻到左侧那一档需要把原点
   * 往左挪，而窗口内坐标得反向平移同样的量才在原地不动（`.orb-stage` 的 `--menu-dx/dy`，
   * 见 main.css）；菜单挂在 stage 外面，坐标不受那次平移影响，所以它按**真窗口坐标**摆就是了。
   *
   * 原点要挪的那一两帧里卡片先不出镜（`orbMenuBusy`）：窗口已经到新位置、内容还是旧的窗口内
   * 坐标，不藏就是"卡片横跳一次"。**这一藏必须真画到屏上再搬窗口**（等两帧 rAF，见
   * `afterPaint`）—— 只置状态的话 IPC 会抢在 DOM 之前落地，卡片照样横跳。那几帧里菜单也还没
   * 显形，所以整扇窗口是空的 —— 换位置看不见。
   */
  async function placeOrbMenu(c: CtxState) {
    const el = document.querySelector<HTMLElement>('[data-od-id="ctx-menu"]');
    if (!el) return;                       // 菜单已经不在了（刚被关掉）：无事可做
    const mw = el.offsetWidth, mh = el.offsetHeight;   // 尺寸随字号/文本缩放变，量出来才算数
    if (orbMenuRestoring) await orbMenuRestoring;      // 上一趟缩窗还没落地：等它，否则两次 SetWindowPos 打架
    let hidForMove = false;                            // 这一趟为搬家藏过卡片（解除时要直接显形，见 finally）
    try {
      const sf = await appWindow.scaleFactor();
      const pos = await appWindow.outerPosition();
      const work = (await orbScreenMetrics()).workArea;
      const m = Math.round(MENU_MARGIN * sf);
      const sl = Math.round(MENU_SLACK * sf);
      const pw = Math.round(mw * sf), ph = Math.round(mh * sf);
      const cw = Math.round(window.innerWidth * sf), ch = Math.round(window.innerHeight * sf);
      // 指针在**屏幕**上的位置（`c.x/y` 是右键那一刻报上来的窗口内坐标）
      const px = pos.x + Math.round(c.x * sf);
      const py = pos.y + Math.round(c.y * sf);
      let mx = px + pw + m > work.x + work.w ? px - pw : px;      // 右边装不下 → 翻到指针左侧
      let my = py + ph + m > work.y + work.h ? py - ph : py;      // 下边装不下 → 翻到指针上边
      mx = Math.max(work.x + m, Math.min(mx, work.x + work.w - pw - m));   // 翻过去还越界（工作区比菜单还小）：夹住
      my = Math.max(work.y + m, Math.min(my, work.y + work.h - ph - m));
      // 窗口还要给菜单的**阴影**留出可见半径（`--shadow` 左右 12 / 上 7 / 下 17）：正好贴着窗口边
      // 的话，阴影会被窗口边硬裁成一条切线。这块多出来的透明区域不吃点击（可点区域只报菜单盒本身）。
      const rect = {
        x: Math.min(mx - sl, pos.x),
        y: Math.min(my - sl, pos.y),
        w: Math.max(mx + pw + sl, pos.x + cw) - Math.min(mx - sl, pos.x),
        h: Math.max(my + ph + sl, pos.y + ch) - Math.min(my - sl, pos.y),
      };
      const dx = (rect.x - pos.x) / sf, dy = (rect.y - pos.y) / sf;   // 原点挪了多少（往左/上是负）
      const moves = rect.x !== pos.x || rect.y !== pos.y;
      if (rect.x !== pos.x || rect.y !== pos.y || rect.w !== cw || rect.h !== ch) {
        orbMenuBusy = moves;    // 只往右下长时画面上本来就看不出来，不必藏
        // 兜底：`orbMenuBusy` 期间卡片与球都是 `opacity:0`（main.css 的 `.menu-busy`），
        // 撑窗那一步 invoke 不回就一直是"整窗空的"（见 `releaseStuckOrb`）。
        if (menuFailsafe) clearTimeout(menuFailsafe);
        menuFailsafe = setTimeout(() => { menuFailsafe = null; orbMenuBusy = false; }, STUCK_MS);
        // 原点要挪时，**必须先让"藏起来"这一帧画到屏上**再搬窗口。SetWindowPos 一落地，
        // WebView 的内容还按旧坐标画在新原点里：卡片会先横跳一段（实测 69px）再消失，
        // 看起来就是"先向右弹了一下再向左展开"。只置 `orbMenuBusy` 不够 —— 它要到下一个
        // 微任务才写进 DOM，而 IPC 可能抢先落地；等两帧 rAF 才算真的画完（见 `afterPaint`）。
        if (moves) {
          hidForMove = true;
          await afterPaint();
          if (ctxState !== c) return;   // 等这一帧时菜单被关掉/顶掉了：这趟作废
        }
        await orbSetRect(rect);
        // **累加**：右键点另一格时窗口多半已经撑过一次（原点也挪过），这次挪的是相对**当前**原点的
        // 增量 —— 把它加到已有的那一段上，不然 stage 的平移会被清零，卡片当场横跳一段。
        orbMenuGeo = { grown: true, shift: { x: orbMenuGeo.shift.x - dx, y: orbMenuGeo.shift.y - dy } };
      }
      // 落点换算到（新的）窗口坐标里：窗口原点就是 `rect.x/y`，菜单不受 stage 那个平移影响。
      // 这里**不等** `waitForViewport`：菜单是 `pinned` 的（`ctxPlacement` 一个像素都不动），
      // 落点与它无关；而那个等待是数 rAF 的 —— 窗口被遮住/后台时 rAF 会被节流，菜单就迟迟不显形。
      const left = (mx - rect.x) / sf, top = (my - rect.y) / sf;
      if (ctxState?.orb) {
        ctxState.x = left;
        ctxState.y = top;
        ctxState.menuW = mw;
        ctxState.menuH = mh;
        ctxState.placed = true;
      }
    } catch (e) {
      console.error('右键菜单落点/撑窗失败:', e);
      if (ctxState?.orb) ctxState.placed = true;   // 撑不动就按现状显形（夹在窗口里，总比不显示强）
    } finally {
      orbMenuBusy = false;
      if (hidForMove) {
        // 卡片刚才是为了搬窗口才藏起来的：这一帧直接显形（`.menu-snap` 关掉过渡），
        // 不能按默认的 0.15s 淡回来 —— 否则菜单已经在左边了、卡片还在原地渐显，看着像闪一下。
        orbMenuSnap = true;
        void afterPaint().then(() => { orbMenuSnap = false; });
      }
      if (menuFailsafe) { clearTimeout(menuFailsafe); menuFailsafe = null; }
    }
  }

  /**
   * 菜单关掉之后，把窗口缩回折叠态该有的那一档：尺寸回到布局尺寸、原点回到"没挪过"的位置。
   *
   * 两个一起改，卡片在屏幕上原地不动（原点回到基础位 ⇔ 窗口内坐标去掉那次平移）。`shift` 要等
   * 窗口真的挪回去之后再清 —— 先清的话，卡片会带着还没归位的窗口先跳一下。
   */
  async function restoreOrbWindow() {
    if (orbMenuRestoring) return orbMenuRestoring;
    if (!orbMenuGeo.grown) return;
    const shift = orbMenuGeo.shift;
    orbMenuRestoring = (async () => {
      try {
        // 面板接管了几何（展开那一趟自己会把窗口摆正）时不用再缩 —— `expand` 已经把账结清了
        if (!(expanded || holdOrb || opening)) {
          const sf = await appWindow.scaleFactor();
          const pos = await appWindow.outerPosition();
          await orbSetRect({
            x: pos.x + Math.round(shift.x * sf),
            y: pos.y + Math.round(shift.y * sf),
            w: Math.round(layout.size.w * sf),
            h: Math.round(layout.size.h * sf),
          });
        }
      } catch (e) {
        console.error('缩回折叠态窗口失败:', e);
      } finally {
        orbMenuGeo = { grown: false, shift: { x: 0, y: 0 } };
        orbMenuRestoring = null;
      }
    })();
    await orbMenuRestoring;
  }

  /**
   * 双击一个文件 = 用系统默认程序打开它。
   *
   * 本机项**直接开原文件**（零拷贝：文件本来就在这台机器上，开一份副本只会让人对着两份文件
   * 发愣）；对端项与面板里双击同一条路（`openPeerEntry`）：打开本地工作副本（Windows CFAPI /
   * 其它平台的稳定副本），不再先复制进下载目录 —— 要"另存一份"走右键「下载到本地」。
   */
  async function openRectFile(page: RectPage, slot: RectSlot) {
    try {
      if (page.kind === 'local') {
        await openLocalEntry({ shareId: slot.id, path: slot.path, isDir: slot.isDir });
        return;
      }
      // 与面板里双击对端文件同一语义：打开本地工作副本（Windows CFAPI / 其它平台的稳定副本），
      // 而不是先复制一份进下载目录。右键「下载到本地」仍保留那条"另存一份"的路。
      await openPeerEntry({
        peerId: page.id,
        shareId: slot.id,
        path: slot.path,
        name: slot.name,
        isDir: false,
      });
    } catch (e) {
      toast(t('打开失败：{error}', { error: e instanceof Error ? e.message : String(e) }));
    }
  }

  /**
   * 展开：先立即藏住悬浮球，再算方向/落位，一次 SetWindowPos 原子切换窗口，
   * 最后才让面板从悬浮球那一侧长出。悬浮球在切窗口期间绝不参与渲染，
   * 因此不存在「画在旧窗口坐标/旧偏移」的错位帧。
   *
   * 方向/落位以**悬浮体本体中心**（球心 / 卡片白底中心）为参考点，面板的可视盒角落在它上面：
   * 同一个中心，两种形态展开出的面板逐像素相同（见 `orbLayout.planExpansion`）。
   */
  async function expand(): Promise<boolean> {
    if (opening) return false;
    if (expanded) return true;
    if (closing) {
      // 收起还在飞：记下"想开"，等它落地后再走（见 `flushPendingOpen`）。
      pendingOpen = true;
      return false;
    }
    opening = true;
    holdOrb = true;
    // 主面板要展开了：托盘悬停卡片先收掉（与后端 show_panel / 托盘单击同一语义）。
    trayCardHide().catch(() => {});
    // 兜底（见 `releaseStuckOrb`）：这一趟中间是"故意的空窗"，卡在任一步 await 上都得让球回来
    if (stuckTimer) clearTimeout(stuckTimer);
    stuckTimer = setTimeout(() => { stuckTimer = null; releaseStuckOrb('展开'); }, STUCK_MS);
    // 面板要长出来了，折叠态那份菜单（如果开着）当场作废：窗口马上从 236×162 变成面板，
    // 菜单还按旧坐标飘在卡片原位就成了面板上的一块残影。菜单那一档的撑窗账也当场结清
    // （下面算参考点要用它，算完就得清零 —— 平移留在 stage 上会把面板也画歪；卡片此刻已被
    // `holdOrb` 藏住，所以这一步看得见的是"面板摆正"，不是"卡片跳一下"）。
    ctxState = null;
    const menuShift = orbMenuGeo.shift;
    orbMenuGeo = { grown: false, shift: { x: 0, y: 0 } };
    let opened = false;
    try {
      // 纯托盘模式：窗口可能此刻藏在托盘里（例如收起过程中又收到展开意图）：先把它叫出来；
      // 此时 orb-zone 不渲染/被隐藏，不会闪一下悬浮球。正常由托盘/热键触发的展开随后
      // 仍会在这里做一次幂等的 raise。
      if (!showOrb && !trayHideFailed) await orbFocus();
      const sf = await appWindow.scaleFactor();
      const pos = await appWindow.outerPosition();
      // 参考点 = 悬浮体本体中心此刻在屏幕上的位置 = 窗口左上角 + 它在窗口内的偏移 + 半个本体。
      // 偏移用 `orbOffset`（贴边收起时是贴边那一档的偏移 —— 悬浮体大半在窗口外，中心也就在
      // 屏幕外一点；下面按贴边档给 margin 0，让面板贴住屏幕边）。`menuShift` 那一段必须算进去：
      // 菜单撑窗时窗口原点挪过、窗口内坐标反向平移过，`orbOffset` 本身不变。
      const center = {
        x: pos.x + Math.round((orbOffset.x + menuShift.x + layout.body.w / 2) * sf),
        y: pos.y + Math.round((orbOffset.y + menuShift.y + layout.body.h / 2) * sf),
      };
      const metrics = await orbScreenMetrics();
      const plan = planExpansion({
        center,
        work: metrics.workArea,
        box: { w: Math.round(PANEL.w * sf), h: Math.round(PANEL.h * sf) },
        slack: Math.round(PANEL_SLACK * sf),
        // 贴边那一档：该轴不再留边距，窗口贴住工作区边（面板因此贴着屏幕边）
        margin: {
          x: Math.round((dockAxis.x === 0 ? WORK_MARGIN : 0) * sf),
          y: Math.round((dockAxis.y === 0 ? WORK_MARGIN : 0) * sf),
        },
      });

      if (foldTimer) { clearTimeout(foldTimer); foldTimer = null; }
      orbAnchor = center;
      expandedRect = plan.window;
      // 展开态悬浮体在窗口里的偏移（CSS 变量仍是**本体左上角**：CSS 按它定位 `.orb` / `.rq`）
      setOrbPos({
        x: (plan.anchorOffset.x - Math.round(layout.body.w * sf / 2)) / sf,
        y: (plan.anchorOffset.y - Math.round(layout.body.h * sf / 2)) / sf,
      });
      await orbSetRect(plan.window);
      await waitForViewport(EXPANDED.width, EXPANDED.height);
      expanded = true;
      holdOrb = false; // 悬浮球继续由 .open 隐藏，直到收起
      opened = true;
    } catch (e) {
      console.error('展开悬浮球失败:', e);
      resetOrbDom();   // 窗口没长开，球别按展开偏移留在一个看不见的位置
      holdOrb = false;
      // 热键是收起态的主入口：失败提示必须越过 `toast()` 的"收起态不弹"规则，
      // 否则用户按了热键只看到没反应，不知道是失败了。
      toastImportant(t('展开失败，请重试'));
    } finally {
      opening = false;
      if (stuckTimer) { clearTimeout(stuckTimer); stuckTimer = null; }
      if (opened) flushPendingOpen();
      // 展开失败时丢掉排队意图：再自动重试一趟只会无限循环，下一次按键由用户决定。
      else pendingOpen = null;
    }
    return opened;
  }

  /**
   * 悬浮体回到「未贴边」的折叠态：居中内缩、热区就是悬浮体自己、角标不转、竖条收起。
   * 四个调用点：展开失败的回退、**起拖那一刻**（拖动期间不能挂着上一次的贴边偏移，
   * 见 `beginOrbDrag`）、形态/尺寸刚变过的那一次重设。
   */
  function resetOrbDom() {
    setOrbPos({ x: layout.widget.x, y: layout.widget.y });
    badgeSpin = { left: 0, right: 0 };
    rectDock = 0;
    dockAxis = { x: 0, y: 0 };
  }

  /**
   * 转换卡死的兜底：**先把悬浮体放出来**。
   *
   * 为什么非要有它：`expand` / `collapse` / 折叠态菜单撑窗这三趟中间都有一段**故意的空窗** ——
   * 球被 `.hold` 藏起来（`main.css`）、面板要等 `expanded` 才显形（`.orb-stage.open .panel`），
   * 菜单撑窗那一两帧连卡片都不出镜（`.menu-busy`）。而每一段都要走出好几步 await
   * （`orb_set_rect` 这些命令 + 视口追赶窗口的等待）。窗口是**透明无边框**的 —— 空窗和
   * "窗口不见了"在用户眼里是同一件事，而且这个状态**不可恢复**：展开一进门就
   * `if (opening || expanded) return`，托盘那条 `orb://show` 也是空操作。
   *
   * 所以这里定个上限：超时就当它卡住了，把球放出来（"看得见"优先于"位置好看"）。
   * 不做"整趟回滚"：那一趟若只是慢（不是死），它自己会接着走完并盖掉这里的临时状态。
   */
  function releaseStuckOrb(why: string) {
    if (!holdOrb && !opening && !closing && !orbMenuBusy) return;
    console.error(`${why}未在 ${STUCK_MS}ms 内落地：先把悬浮体放出来，避免整窗空白`);
    opening = false;
    closing = false;
    pendingOpen = null;   // 兜底后不自动再跑一趟：先让用户看到"球回来了"
    orbMenuBusy = false;
    holdOrb = false;
    // 面板没展开（卡在展开前半程）：球按"未贴边"折叠态露面 —— 窗口哪怕已经放大，球也在窗内。
    // 面板已经展开（卡在收起那半程）时球由 `.open` 藏着，这里只要把 `hold` 摘掉即可。
    if (!expanded) resetOrbDom();
  }

  /** 悬浮体（球 / 卡片）在窗口内的偏移 + 热区（热区尺寸跟着形态走：圆球 62、悬浮框 卡片+点列） */
  function setOrbPos(off: { x: number; y: number }) {
    orbOffset = off;
    orbZone = { x: off.x, y: off.y, w: layout.widget.w, h: layout.widget.h };
  }

  /**
   * 折叠态位置在两种坐标之间换算，参考点是**悬浮体本体中心**（屏幕物理像素）。
   *
   * 展开时参考点 = 窗口左上角 + `--orb-x/y` + 半个本体（见 `expand`）；收起时反过来 ——
   * 用本体中心在窗口内的偏移反推出**未贴边**的窗口矩形，再交给贴边判定复现贴边
   * （吸附幂等：同一个矩形再判一次得到同样的窗口与偏移，见 `planDock` / `planRectDock`）。
   *
   * 本体中心是唯一参考点，窗口左上角只是它减去"本体中心到窗口左上角"的那一段
   * （球 45/45、卡片 102/77，由 `orbShape.ts` 的 `body` 决定）—— 切形态时窗口跟着让位，
   * 悬浮体以中心为锚原地长大/缩小，位置本身一动不动。
   */
  function bodyCenterInWindow() {
    const b = layout.body;
    return { x: b.x + b.w / 2, y: b.y + b.h / 2 };
  }
  function windowFromCenter(center: { x: number; y: number }, sf: number) {
    const c = bodyCenterInWindow();
    return { x: center.x - Math.round(c.x * sf), y: center.y - Math.round(c.y * sf) };
  }
  /** 一个贴边/落位结果里的本体中心在哪（物理像素）：窗口 + 该档的偏移（贴边时大半在屏外）+ 半个本体 */
  function centerOf(plan: DockPlan, sf: number) {
    return {
      x: plan.window.x + plan.orb.x + Math.round(layout.body.w * sf / 2),
      y: plan.window.y + plan.orb.y + Math.round(layout.body.h * sf / 2),
    };
  }

  /** 圆角矩形悬浮框的落位：离左右工作区边缘够近就贴边收起成一条竖条（`planRectDock`） */
  function rectDockPlan(free: ScreenRect, sf: number, work: ScreenRect): DockPlan {
    return planRectDock({
      window: free,
      work,
      peek: Math.round(RECT_DOCK_W * sf),
      widget: {
        x: Math.round(layout.widget.x * sf),
        y: Math.round(layout.widget.y * sf),
        w: Math.round(layout.widget.w * sf),
        h: Math.round(layout.widget.h * sf),
      },
      cardW: Math.round(RECT_CARD_W * sf),
      threshold: Math.round(DOCK_THRESHOLD * sf),
      margin: Math.round(WORK_MARGIN * sf),
    });
  }

  /** 悬停热区（窗口内 CSS px）= **收起态屏上看得见的那一条**；贴边方向一并定下，球还没滑出去时
   *  它就先就位了。注意它不是呼出之后的热区 —— 那个是它 ∪ 悬浮体本体，由 `collapsedHitRects`
   *  按 `zoneHot` 现拼（悬浮体滑回完整位后指针落在的那块在这儿之外）。 */
  function setDockZone(plan: DockPlan, sf: number) {
    orbZone = { x: plan.zone.x / sf, y: plan.zone.y / sf, w: plan.zone.w / sf, h: plan.zone.h / sf };
  }

  /**
   * 悬浮体偏移 + 贴边朝向 = 贴边收起后的最终形态。
   *
   * 圆球：偏移 + 两颗角标绕球心的转角（`spinForDock`），这两样是同一段动画的两半。
   * 悬浮框：偏移 + **贴边方向**（`rectDock`）—— 竖条钉在哪一端、哪一枚角标往里收、
   * 卡与竖条谁渐显，全由 CSS 按这个方向选；角标不转（矩形没有弧可绕）。
   *
   * 分两个入口只是为了控制它从哪一刻开始跑：悬浮体此刻可见（拖动落位）→ `setDockDom`
   * 一次到位；还藏在 `holdOrb` 里（收起）→ 见 `revealDock`。
   */
  function setDockOrb(plan: DockPlan, sf: number) {
    orbOffset = { x: plan.orb.x / sf, y: plan.orb.y / sf };
    dockAxis = plan.dock;     // 展开时要知道贴边方向（贴边档不给边距，窗口贴住工作区边）
    if (orbShape === 'rect') {
      rectDock = plan.dock.x;
      badgeSpin = { left: 0, right: 0 };
      // 贴边落位那一瞬间指针还压在悬浮体上（拖动落位必然如此：松手点就在卡片上）。照悬停直接
      // 显示的话，"把卡片拖到边上"这一步**看不到任何结果** —— 竖条被滑回来的卡片盖着、卡片又
      // 与贴边前一模一样，只有指针离开热区之后竖条才现身。所以落位时先压住这一次显示：
      // 指针离开热区才解除，之后进出与圆球那套一致（`zoneHold` 见 markup 的两个指针事件）。
      zoneHold = zoneHot;
      zoneHot = false;
    } else {
      badgeSpin = spinForDock(plan.dock);   // 角标转到哪：规则与实测都在 `orbLayout` 里
    }
  }

  /** 落位结果一次性生效（拖动落位用） */
  function setDockDom(plan: DockPlan, sf: number) {
    setDockZone(plan, sf);
    setDockOrb(plan, sf);
  }

  /** 把悬浮体停在「完整可见」位、角标不转、不贴边：收起时先这样露面，再收进去（见 `revealDock`） */
  function parkOrb() {
    orbOffset = { x: layout.widget.x, y: layout.widget.y };
    badgeSpin = { left: 0, right: 0 };
    rectDock = 0;
    dockAxis = { x: 0, y: 0 };
  }

  /**
   * 逼一次样式重算（读一次布局即触发）。
   *
   * `holdOrb` 期间 `.orb` 是 `transition: none` —— 这一帧算出来的值，正是之后那段过渡的
   * **起点**。不逼这一下，等会儿「解除 hold」与「改球偏移」有可能落进同一次样式重算，
   * 起点就退回更早的旧偏移（球会从它展开时所在的那一格一路飞过来）。见 `revealDock`。
   *
   * 调用前要先 `await tick()`：`parkOrb` 写的是 `$state`，Svelte 的 DOM 更新排在同一段微任务里，
   * 同步读布局读到的还是改之前的值，等于没逼。
   */
  function flushLayout() {
    void document.body.offsetHeight;
  }

  /**
   * 贴边收起那段**给人看**的动画：球从完整位滑出屏幕外（贴边侧探出 `overhang`），两个角标
   * 同时沿球缘逆时针转 90°。
   *
   * 排在球露面之后（`holdOrb = false`）再等一帧：隐藏期间球的位置换了两次（展开位 → 完整位
   * 由 `parkOrb` 落定，`flushLayout` 已把起点算出来），这一帧要先把「球完整可见」画出来，
   * 下一帧才改偏移 —— 于是滑动是从屏幕边滑进去的，而不是瞬移。
   */
  async function revealDock(plan: DockPlan, sf: number) {
    if (!plan.dock.x && !plan.dock.y) return;   // 未贴边：悬浮体本来就停在完整位
    await new Promise(requestAnimationFrame);
    setDockOrb(plan, sf);
  }

  /** 吸附判定：自由落位的折叠态窗口 → 贴边收起大半颗（未贴边的轴保持原样）。
   *  只有圆球走这条路：圆角矩形悬浮框的落位是 `rectDockPlan`（收起成竖条，见 `planRectDock`）。 */
  function dockPlan(ball: ScreenRect, sf: number, work: ScreenRect): DockPlan {
    return planDock({
      ball,
      work,
      orbSize: Math.round(ORB_SIZE * sf),
      orbInset: Math.round(layout.widget.x * sf),
      overhang: Math.round(ORB_SIZE * (1 - DOCK_EXPOSE) * sf),
      threshold: Math.round(DOCK_THRESHOLD * sf),
    });
  }

  /**
   * 把悬浮球窗口的拖动交给 OS（`Orb.svelte` 越过阈值、且球没有正在滑动时调用）。
   *
   * OS 的窗口拖动（`startDragging` → `WM_NCLBUTTONDOWN`/HTCAPTION 模态循环）在**起拖那一刻**
   * 把窗口钉在指针上：此后「指针在窗口里的位置」就是整个拖动的不变量。于是从按下点走到那一刻
   * 的位移会永久丢失 —— 球在指针旁边偏着走，松手时指针落在球上的相对位置也不是按下时那个
   * （快速甩鼠标时一个 pointermove 就有十几到几十像素，偏得肉眼可见）。按住面板头部拖动没这
   * 问题：那条路径在 mousedown 当场上交，锚点天然就是按下点。
   *
   * 校正与起拖必须在**同一瞬间**发生：指针位置在后端现读（不用事件坐标 —— pointermove 最多
   * 滞后一帧，高速拖动时那一帧就是十几个像素），挪完窗口当场 `start_dragging`，中间不回前端。
   * 「球正在悬停滑入」那一段由 `Orb` 挡在起拖之前（等滑动结束），所以这里只需算指针那一段。
   */
  async function beginOrbDrag(info: OrbDragInfo) {
    // 起拖当场把球放回「完整可见」位（内缩 + 角标不转），热区也收回球自己身上。
    // 右键菜单也当场作废：它是按**窗口**坐标画在那一刻的位置上的（折叠态那一份的锚点就是
    // 卡片上被右键的那一格），窗口一被拖走，菜单要么跟着卡片飘、要么指着一个已经不存在的锚点 ——
    // 与"收起面板时菜单作废"同一条口径（见 `collapse`）。
    //
    // 拖动期间球是跟着窗口（指针）走的，而球偏移只有落位判定（`settleDrag`）才会更新 ——
    // 上一次贴边收起的偏移（`--orb-x` = 69 那种）会一直挂在球上：指针一旦离开球，悬停那层
    // 遮不住，球就带着贴边偏移画到窗口外，屏幕上就是「边缘被切一刀」；松手后按新落点重新
    // 贴边，看起来就成了「先播了一次旧方向的贴边动画，再播新方向的」（拖到上边却先出现
    // 右侧那道裁切线，就是这么来的）。
    // 热区收回球自己身上还消掉一个抖动源：拖动期间悬停与不悬停同形，指针相对球怎么漂都一样。
    // 窗口对齐（`orbDragStart` → Rust 的 `drag_align`）也是按「球在完整位」算的：按下点本就
    // 落在完整位上的球上，偏移一清，球才真钉在指针下。
    resetOrbDom();
    ctxState = null;
    try {
      await orbDragStart(info.pressX, info.pressY);
    } catch (e) {
      console.error('悬浮球起拖失败:', e);   // 起不来就是这一次拖不动，别把异常抛进事件处理里
      void settleDrag();                     // 球已放回完整位：按当前窗口位置重判一次落位
    }
  }

  /**
   * 记录悬浮体本体中心（物理像素）：下次启动回到这里（F-74）。
   *
   * 记的永远是**悬浮体**的位置（它的中心），不是窗口的：窗口左上角 = 中心 − 本体内缩
   * （`windowFromCenter`），随形态与 DPI 变。调用点都在「几何落定之后」：settleDrag
   * （拖动结束、吸附判定跑完）、settleCollapse（收起落位完）、rememberBallUnderPanel
   * （展开态拖完面板）。
   */
  async function rememberOrbCenter(center: { x: number; y: number }) {
    try {
      await orbSaveCenter(Math.round(center.x), Math.round(center.y));
    } catch (e) {
      console.error('记录悬浮球位置失败:', e);   // 记不上只是下次回不到原位，不打断交互
    }
  }

  /**
   * 拖动结束后的落位判定。
   *
   * 折叠态：窗口就是悬浮球本身，拿它当前矩形当自由落位再判一次吸附，吸附结果落到窗口上。
   * 展开态：窗口是面板，拖动它时球跟着面板走 —— 球的新位置**算**出来（按窗口位移平移展开前
   *   记下的原矩形，再判一次吸附），只记录、不动窗口：球要贴边就把面板拽走显然不对。
   *
   * 判定前先等鼠标真正松开 —— OS 拖动期间窗口一直在动、页面却收不到 mouseup，只看 move
   * 事件的间隔会把「拖到一半停一下」当成松手：球会在手里被抢到贴边位置。松手那一刻的
   * 窗口位置才是落点，球从那儿滑出去。
   *
   * 贴边结果与当前位置一致时不发 SetWindowPos —— 否则这次移动又会触发 move 事件，
   * 判定再跑一遍，空转成环。
   */
  async function settleDrag() {
    if (settling || holdOrb || opening) return;
    // 菜单撑窗期间窗口的几何是菜单说了算（那一趟 `orbSetRect` 自己也会触发一次 `onMoved`）：
    // 这一档不能按"折叠态窗口"去重判落位 —— 撑出来的那一块会被当成用户拖出来的位置。
    if (orbMenuGeo.grown) return;
    settling = true;
    const from = expanded;
    try {
      while (await orbMouseDown()) {
        await new Promise((r) => setTimeout(r, DRAG_POLL_MS));
        if (holdOrb || opening || expanded !== from) return;   // 期间展开/收起/切窗口：这轮作废
      }
      // 兜底：**从这里往后**那几步都是 await（`orbSetRect` / `rememberOrbCenter` / 读几何），
      // 其中任意一步不落地，`finally` 里的 `settling = false` 就永远不执行 —— 而 `settling`
      // 正是"落位判定进行中"的守卫，卡住之后**后面每一次 move 都会被它挡掉**：窗口被搬走、
      // 拓扑变了都不会再重排（可点区域也停在旧几何上）。上面那个等松手的循环不挂兜底：
      // 用户拖多久都是合法的，"进行中"在那一段本来就是真的。
      if (settleFailsafe) clearTimeout(settleFailsafe);
      settleFailsafe = setTimeout(() => {
        settleFailsafe = null;
        if (!settling) return;
        console.error(`落位判定未在 ${STUCK_MS}ms 内落地：放开守卫，让后续的 move 还能重判`);
        settling = false;
      }, STUCK_MS);
      if (from) {
        await rememberBallUnderPanel();
        return;
      }
      await replanDock();
    } finally {
      settling = false;
      if (settleFailsafe) { clearTimeout(settleFailsafe); settleFailsafe = null; }
    }
  }

  /**
   * 折叠态窗口按**当前位置**重判一次尺寸与吸附落位。
   *
   * 两个调用点等的都是同一件事 ——"窗口的位置该重算一遍了"：
   * - 拖动松手（`settleDrag`）：用户刚把球挪走；
   * - 看门狗要求（`recoverGeometry`）：窗口被系统搬过、显示器拓扑/缩放变了（拔显示器、
   *   改分辨率、远控工具临时插进来的虚拟屏），而界面手上那份几何（贴边偏移、角标转角、
   *   命中区域）都是照旧拓扑算的。
   *
   * 折叠态窗口的尺寸永远由**当前形态**定（不是此刻 OS 窗口测出来的那个）：形态刚换过时
   * OS 那边还是旧尺寸，照它判吸附会把窗口的宽高带错（圆球的贴边偏移是按球径与内缩算的）。
   */
  async function replanDock() {
    const pos = await appWindow.outerPosition();
    const size = await appWindow.outerSize();
    const metrics = await orbScreenMetrics();
    const free: ScreenRect = {
      x: pos.x,
      y: pos.y,
      w: Math.round(layout.size.w * metrics.scaleFactor),
      h: Math.round(layout.size.h * metrics.scaleFactor),
    };
    sizedShape = orbShape;   // 这一趟落位之后窗口就是当前形态的尺寸了（见改尺寸那个 `$effect`）
    if (orbShape === 'rect') {
      // 悬浮框：离左右工作区边缘够近就贴边收起成一条竖条（上下两条边只夹进工作区）
      const plan = rectDockPlan(free, metrics.scaleFactor, metrics.workArea);
      if (plan.window.x !== pos.x || plan.window.y !== pos.y || plan.window.w !== size.width || plan.window.h !== size.height) {
        await orbSetRect(plan.window);
      }
      setDockDom(plan, metrics.scaleFactor);
      await rememberOrbCenter(centerOf(plan, metrics.scaleFactor));
      return;
    }
    const plan = dockPlan(free, metrics.scaleFactor, metrics.workArea);
    if (plan.window.x !== pos.x || plan.window.y !== pos.y || plan.window.w !== size.width || plan.window.h !== size.height) {
      await orbSetRect(plan.window);
    }
    setDockDom(plan, metrics.scaleFactor);
    await rememberOrbCenter(centerOf(plan, metrics.scaleFactor));
  }

  /**
   * 看门狗（Rust 侧，`orb://recover`）说窗口那边出过事：窗口它已经叫回来了，界面这份几何得跟着重排。
   *
   * 它救的是三类事：窗口被系统藏起来 / 被最小化 / 落在所有显示器之外（显示器拓扑变了），以及
   * "拓扑或缩放变了"这一条。前两类窗口已经被叫到台面上，但**界面不知道** —— 手上的吸附偏移、
   * 展开方向、命中区域全是照旧拓扑算的；后一类连窗口位置都得重算（DPI 变化时 tao 会按系统建议
   * 矩形自己搬窗口，而前端只在自己动手那一刻现读 `scaleFactor`）。
   *
   * 面板开着时**不重排**（那会跟用户正看着的界面打架），只把它夹回工作区（尺寸不动）——
   * 面板要的只是"别跑到屏幕外"；收起那一趟的账由 `planCollapse` 的窗口位移自己吸收。
   */
  async function recoverGeometry() {
    if (recovering) return;
    recovering = true;
    try {
      if (holdOrb || opening) {
        // 转换还在飞：不抢它的几何。但也别让它无限期飞下去 —— 把兜底往前拨一格，
        // 真卡住了最迟 `STUCK_MS` 之后由 `releaseStuckOrb` 收掉（正常那趟自己会清掉它）。
        if (stuckTimer) clearTimeout(stuckTimer);
        stuckTimer = setTimeout(() => { stuckTimer = null; releaseStuckOrb('看门狗救回窗口时的那趟转换'); }, STUCK_MS);
        return;
      }
      const metrics = await orbScreenMetrics();
      if (expanded) {
        const pos = await appWindow.outerPosition();
        const size = await appWindow.outerSize();
        const work = metrics.workArea;
        // 工作区比窗口还小（极小屏/极端缩放）时 max < min：取 min，宁可朝外溢一截，
        // 也别把面板推到工作区另一侧去（`planRectDock` 里同一条取舍）。
        const x = Math.min(Math.max(pos.x, work.x), Math.max(work.x, work.x + work.w - size.width));
        const y = Math.min(Math.max(pos.y, work.y), Math.max(work.y, work.y + work.h - size.height));
        if (x !== pos.x || y !== pos.y) await orbSetRect({ x, y, w: size.width, h: size.height });
        return;
      }
      await replanDock();
    } catch (e) {
      console.error('看门狗要求的几何重排失败:', e);
    } finally {
      recovering = false;
    }
  }

  /**
   * 展开态拖动面板之后：算出悬浮体现在在哪、把它下次该出现的地方记下来。
   *
   * 与收起落位是同一套算法（`planCollapse` + `windowFromCenter` + `dockPlan`），所以这里记下的
   * 就是「此刻点收起，悬浮体会落到哪」—— 拖完面板直接关掉应用，下次启动也在那儿
   * （否则记的还是展开前的老位置）。
   */
  async function rememberBallUnderPanel() {
    if (!orbAnchor || !expandedRect) return;   // 异常路径：没有展开前的参考点，算不出球在哪
    const metrics = await orbScreenMetrics();
    const sf = metrics.scaleFactor;
    const center = planCollapse({ anchor: orbAnchor, expanded: expandedRect, current: await appWindow.outerPosition() });
    const at = windowFromCenter(center, sf);
    const free: ScreenRect = { x: at.x, y: at.y, w: Math.round(layout.size.w * sf), h: Math.round(layout.size.h * sf) };
    const plan = orbShape === 'rect'
      ? rectDockPlan(free, sf, metrics.workArea)
      : dockPlan(free, sf, metrics.workArea);
    await rememberOrbCenter(centerOf(plan, sf));
  }

  /**
   * 收起落位：先把悬浮体的参考点按窗口位移平移（悬浮体贴回面板里它原来所在的那一角），
   * 再按当前形态换算成折叠态窗口、判吸附 —— 面板被拖到屏幕边缘时，收起就是贴边收起半颗。
   *
   * 窗口（连同球的裁剪边界）与热区当场到位，**球偏移与角标转不转先押后**：它们要等球露面
   * 之后才切（`revealDock`），否则这段动画会在 `holdOrb` 的隐藏期间跑完 —— 球一露面就已经
   * 收进去了、角标也已经转好了，等于没做动画。
   */
  async function settleCollapse(anchor: { x: number; y: number }, expanded: ScreenRect | null): Promise<{ plan: DockPlan | null; sf: number }> {
    const metrics = await orbScreenMetrics();
    const sf = metrics.scaleFactor;
    const center = expanded
      ? planCollapse({ anchor, expanded, current: await appWindow.outerPosition() })
      : anchor;   // 没记下展开矩形（异常路径）：按原样缩回
    // 折叠态窗口由**当前形态**从本体中心反推（`anchor` 是展开那一刻记的：面板开着时用户改过
    // 悬浮形态的话，它的尺寸/中心偏移属于上一档）—— 于是切形态只挪窗口，悬浮体以中心为锚
    // 原地长大/缩小，位置一动不动。
    const at = windowFromCenter(center, sf);
    const free: ScreenRect = { x: at.x, y: at.y, w: Math.round(layout.size.w * sf), h: Math.round(layout.size.h * sf) };
    let plan: DockPlan | null = null;
    if (orbShape === 'rect') {
      plan = rectDockPlan(free, sf, metrics.workArea);
      await orbSetRect(plan.window);
      sizedShape = orbShape;      // 窗口已归到当前形态的尺寸，改尺寸那个 `$effect` 别再跑一趟
      setDockZone(plan, sf);      // 热区先按「看得见的那条竖条」就位（卡片还没滑出去时它就在了）
      parkOrb();                  // 先按"未贴边"露面：滑出去 + 卡片渐隐交给 `revealDock`
      await rememberOrbCenter(centerOf(plan, sf));   // 收起后的落位才是悬浮框下次该出现的地方
    } else {
      plan = dockPlan(free, sf, metrics.workArea);
      await orbSetRect(plan.window);
      sizedShape = orbShape;
      setDockZone(plan, sf);
      parkOrb();
      await rememberOrbCenter(centerOf(plan, sf));
    }
    await tick();                  // 等 park 落进 DOM（`$state` 的更新在微任务里）
    flushLayout();                 // 把「球完整可见」定成过渡起点（`holdOrb` 里 transition 是关的）
    return { plan, sf };
  }

  /**
   * 收起：面板先折叠淡出（此时窗口未变、球也没露脸），随后把窗口切到吸附后的落位 ——
   * 切完让悬浮球露面（**停在完整可见位**），露面那一帧之后才让它收进去、角标同时转 90°。
   * 于是「收进去」这段动画是看得见的：球只在几何完全 settle 之后才可见，但可见之后的
   * 那一段滑动/旋转留在明处，不在 `holdOrb` 的隐藏期间偷偷跑完。
   */
  function collapse() {
    if (closing) return;
    if (opening) {
      // 展开还没落地：别在这里抢窗口，记下"想收"，等 expand 的 finally 执行。
      pendingOpen = false;
      return;
    }
    closing = true;
    expanded = false;
    // 所有弹层都属于主面板：快捷键 / 点收起 / 点面板外收起时一并关掉，下次展开不残留。
    ctxState = null;
    shareSettingsId = null;
    deviceShareSettingsPeerId = null;
    chatSearchKey = null;
    closeHistory();
    blockedDevicesOpen = false;
    settleConfirm(false); // 未决的确认框按取消结算，别让调用方一直 await
    closePair();          // 停掉配对码计时器并让在途结果作废
    closeRemark();
    hideConnectionHelp();
    closePicker();
    if (firewallPrompt) firewallPromptHidden = true;
    chat.backToList();
    chat.setChatOpen(false);
    chat.closeRecipients();
    toasts = [];          // 提示是面板上的浮层：收起即作废，别等下次展开又冒出来
    holdOrb = true;
    if (foldTimer) clearTimeout(foldTimer);
    // 收起这一趟的兜底：`settleCollapse` 那几步 invoke 若一直不回，`finally` 里的
    // `holdOrb = false` 就永远不执行 —— 整窗空白（见 `releaseStuckOrb`）。
    if (foldFailsafe) clearTimeout(foldFailsafe);
    foldFailsafe = setTimeout(() => { foldFailsafe = null; releaseStuckOrb('收起'); }, FOLD_MS + STUCK_MS);
    foldTimer = setTimeout(() => {
      foldTimer = null;
      const anchor = orbAnchor;
      const expanded = expandedRect;
      orbAnchor = null;
      expandedRect = null;
      void (async () => {
        let settled: { plan: DockPlan | null; sf: number } | null = null;
        try {
          if (!showOrb && !trayHideFailed) {
            // 纯托盘模式：面板已淡出，直接把主窗口藏到托盘；悬浮体几何在隐藏状态下归位
            // （不播贴边/滑出动画，也不让球露面），这样下次展开仍有正确的悬浮体中心。
            let hidden = false;
            try {
              await hideToTray();
              hidden = true;
            } catch (e) {
              console.error('隐藏到托盘失败:', e);
              trayHideFailed = true;
            }
            try {
              if (anchor) settled = await settleCollapse(anchor, expanded);
              else resetOrbDom();   // 没记下参考点（异常路径）：回到未贴边的折叠态
              // 隐藏状态下直接落到终态：下次展开要用收起后的偏移/贴边方向算锚点。
              if (hidden && settled?.plan) setDockOrb(settled.plan, settled.sf);
            } catch (e) {
              console.error('收起悬浮球失败:', e);
            } finally {
              holdOrb = false;      // 几何已 settle，球可以露面了
            }
            // 只有隐藏失败时（退路：窗口还看得见）才照常把悬浮球放出来，避免整窗空白。
            if (!hidden && settled?.plan) await revealDock(settled.plan, settled.sf);
          } else {
            try {
              if (anchor) settled = await settleCollapse(anchor, expanded);
              else resetOrbDom();   // 没记下参考点（异常路径）：回到未贴边的折叠态
            } catch (e) {
              console.error('收起悬浮球失败:', e);
            } finally {
              holdOrb = false;      // 几何已 settle，球可以露面了
            }
            // 露面之后才滑出去 / 收进去 + 转角标（两档形态都有贴边这一档，`plan` 为 null 时才是异常路径）
            if (settled?.plan) await revealDock(settled.plan, settled.sf);
          }
        } finally {
          // 兜底定时器要留到 `revealDock` 也落地：它挂了的话 `closing` 必须由
          // `releaseStuckOrb` 摘掉，否则热键从此被这道闸门永久挡住。
          if (foldFailsafe) { clearTimeout(foldFailsafe); foldFailsafe = null; }
          closing = false;
          flushPendingOpen();
        }
      })();
    }, FOLD_MS);
  }

  // Toast
  function pushToast(msg: string) {
    const id = ++toastId;
    toasts = [...toasts, { id, msg, leaving: false }];
    setTimeout(() => {
      toasts = toasts.map(t => (t.id === id ? { ...t, leaving: true } : t));
      setTimeout(() => { toasts = toasts.filter(t => t.id !== id); }, 260);
    }, 2200);
  }

  function toast(msg: string) {
    // 普通提示是主面板上的瞬时反馈：面板收着时一律不弹（旧提示排到下次展开再冒出来
    // 只会对不上眼前的状态）。需要在收起态也让用户知道的走 `toastImportant`。
    if (!expanded) return;
    pushToast(msg);
  }

  /**
   * 收起态也要送达的提示（自动写回冲突/失败）。面板收着时进队列并计入通知角标，
   * 展开后按顺序补弹；不这样的话，用户保存完文件、面板一收，写回失败就彻底无声。
   */
  function toastImportant(msg: string) {
    if (expanded) {
      pushToast(msg);
      return;
    }
    importantToasts = [...importantToasts, { id: ++toastId, msg }].slice(-20);
  }

  // 展开时把收起态排队的“重要提示”补成正常 toast（角标随之归零）。
  $effect(() => {
    if (!expanded || importantToasts.length === 0) return;
    const queued = importantToasts;
    importantToasts = [];
    for (const item of queued) pushToast(item.msg);
  });

  // ── Windows 防火墙首次运行授权（N-06）───────────────────────────────────
  // 发行形态是单文件 exe（没有安装器），第一次运行时由这里引导用户确认：后端检测当前
  // 程序路径是否已有入站放行规则；点「允许访问」后经 UAC 提权添加（只绑程序路径，不绑端口）。
  async function allowFirewallAccess() {
    firewallError = null;
    try {
      await fw.allowFirewall();
      toast(t('已添加 Windows 防火墙放行规则'));
    } catch (e) {
      firewallError = e instanceof Error ? e.message : String(e);
    }
  }

  async function dismissFirewallAccess() {
    if (firewallDismissing) return;
    firewallDismissing = true;
    try {
      await fw.dismissFirewallPrompt();
      firewallError = null;
    } catch (e) {
      firewallError = e instanceof Error ? e.message : String(e);
    } finally {
      firewallDismissing = false;
    }
  }

  // ── 自更新（F-110）─────────────────────────────────────────────────────
  // 启动时的静默检查发现新版（后端 `state.silent` 认这一档）时，右下角那组通知里就多一格
  // 等用户决定 —— 见 `upd.updateTask` 与上面 `notifCount` 那一带的注释。桌面端点「立即更新」
  // = 下载 → 校验 → 新 exe 覆盖当前 exe 并重启（进程随之中断，进度只在这一格与设置面板里说）。
  async function installUpdateNow() {
    try {
      await upd.installUpdate();
    } catch (e) {
      // 失败必须说出来：那条命令的报错讲的是真因（镜像都不通 / 校验不过 / helper 起不来）。
      toast(t('更新失败：{error}', { error: e instanceof Error ? e.message : String(e) }));
    }
  }

  // ── 推送（F-50 ~ F-54）────────────────────────────────────────────────
  function pushPercent(received: number, total: number): number {
    return total > 0 ? Math.min(100, Math.round((received / total) * 100)) : 0;
  }

  /** 这一批还有几件"在路上"（邀请挂着或正在传）—— 卡片能不能取消、要不要粘住都看它。 */
  function batchLive(b: PushBatch): boolean {
    return b.waiting > 0;
  }

  function batchAllDone(b: PushBatch): boolean {
    return b.waiting === 0 && b.failed === 0;
  }

  /**
   * 有台没成、且这一批不止一台 → 卡片**粘住**，点「知道了」才消失。
   *
   * 一条 toast 说不清"是 3 台里的哪一台失败了"，而单台推送那条路的收尾方式（toast +
   * 自动收掉）已经够用且是用户熟悉的 —— 所以只有多设备这一档需要留一张能逐行看的卡。
   *
   * 也正因为"粘住 ≠ 在途"，它成了发送侧**唯一**进角标的那一档（`pushPendingCount`）：
   * 在途的卡是"本机在做事"，粘住的卡是"有一件事等你点掉"。
   */
  function batchSticky(b: PushBatch): boolean {
    return b.targets.length > 1 && !batchLive(b) && !batchAllDone(b);
  }

  /**
   * 发送卡的标题。
   *
   * 多台设备：`推送给「A」「B」等 3 台设备`（用户一眼看到"这次推给了谁、几台"），
   * 名字超过两个就省略，完整名单在悬停里（`batchTitleFull`）。
   *
   * 单台：沿用原来那套标题。多选时**只说项数不说名字**：那个"名字"是分组用的标签
   * （共同父目录名或「N 项」），而落盘时它并不参与路径（见 `manifest_for_paths`）——
   * 写成"正在发送 · 3 项（3 项）"是把同一件事说了两遍。
   */
  function pushBatchTitle(b: PushBatch): string {
    const live = batchLive(b);
    const sending = b.targets.some((target) => target.state === 'sending');
    const queued = b.targets.some((target) => target.state === 'queued');
    const invited = b.targets.some((target) => target.state === 'invited');
    const waitingSend = live && queued && !sending && !invited;
    // 上传到共享项：标题不再说"推送给谁"，说清"正在往对端的共享项里写"。
    if (b.dest) {
      if (!live) {
        return b.failed > 0
          ? t('上传未完成（{n} 项）', { n: b.count })
          : t('已上传（{n} 项）', { n: b.count });
      }
      return sending
        ? t('正在上传（{n} 项）', { n: b.count })
        : t('等待对方接收（{n} 项）', { n: b.count });
    }
    if (b.targets.length > 1) {
      const names = b.targets.map((target) => targetName(target));
      if (names.length === 1) return t('发送给「{name}」', { name: names[0] });
      if (names.length === 2) return t('发送给「{a}」「{b}」', { a: names[0], b: names[1] });
      return t('发送给「{a}」「{b}」等 {n} 台设备', { a: names[0], b: names[1], n: names.length });
    }
    if (b.count > 1) {
      const n = b.count;
      if (live) {
        return sending
          ? t('正在发送（{n} 项）', { n })
          : waitingSend
            ? t('等待发送（{n} 项）', { n })
            : t('等待对方同意（{n} 项）', { n });
      }
      return b.failed > 0 ? t('发送未完成（{n} 项）', { n }) : t('已发送（{n} 项）', { n });
    }
    if (!live) return b.failed > 0 ? t('发送未完成 · {name}', { name: b.name }) : t('已发送 · {name}', { name: b.name });
    return sending
      ? t('正在发送 · {name}', { name: b.name })
      : waitingSend
        ? t('等待发送 · {name}', { name: b.name })
        : t('等待对方同意');
  }

  /**
   * 一批推送里一台目标的**显示名**（F-101）：快照里的 `target` 是**发起那一刻**对端自报的
   * 设备名，本机现在若给这台设备起了备注，就该按备注显示（`peerShortName` 找不到这台设备时
   * 才回落到快照里那个名字 —— 设备可能已经被移除了）。
   */
  function targetName(t: PushTarget): string {
    return peerShortName(t.peerId, t.target);
  }

  /** 悬停里的完整名单（标题只放得下两个名字）。 */
  function batchTitleFull(b: PushBatch): string {
    if (b.targets.length < 3) return '';
    return b.targets.map(targetName).join(t('、'));
  }

  /**
   * 计数行 = 用户要的那两个数（还有失败时补一个）：成功 x · 等待 y · 失败 z。
   * 全成时换成一句结论 —— 那时候数字已经没有信息量了。
   */
  function batchCounts(b: PushBatch): string {
    if (batchAllDone(b)) {
      return b.targets.length > 1 ? t('{n} 台全部完成', { n: b.targets.length }) : t('已发送完成');
    }
    return b.failed > 0
      ? t('成功 {done} · 等待 {waiting} · 失败 {failed}', { done: b.done, waiting: b.waiting, failed: b.failed })
      : t('成功 {done} · 等待 {waiting}', { done: b.done, waiting: b.waiting });
  }

  /**
   * 一行目标设备的行内文案。
   *
   * 已配对只说明身份可信：对面有长连接在线就自动收；没有长连接才看对面的
   * 「已配对设备自动接收」开关。所以邀请阶段统一说「等待对方接收」。
   */
  function targetLabel(target: PushTarget, total: number): string {
    switch (target.state) {
      case 'queued': return t('等待发送');
      case 'invited': return target.paired ? t('等待对方接收') : t('等待对方同意');
      case 'sending': return t('传输中 {percent}%', { percent: pushPercent(target.received, total) });
      case 'done': return t('已发送 {size}', { size: formatFileSize(target.received) });
      case 'cancelled': return target.error && target.error !== '已取消' ? target.error : t('已取消');
      // 对端给了原因就用它的：**「对方拒绝」与「本机收不下」是两件事**（后者是已配对设备
      // 免同意自动收时的失败，对面根本没点过任何东西）。
      case 'rejected': return target.error ?? t('对方拒绝');
      default: return t('失败：{reason}', { reason: target.error ?? t('未知原因') });
    }
  }

  /**
   * 每一台的字节总量。
   *
   * 整批的 `total` 是所有**还在算的台**之和（失败/取消的整条不计），而各台都是同一份清单
   * —— 除以"还在算的台数"就得到每一台的总量。分母必须用 `done + waiting`：
   * 已经完成的那几台仍在 `total` 里，只用 `waiting` 会把它们的量摊到剩下这几台上，
   * 于是某台传到一半却显示成 15%（实际 30%）。
   */
  function batchPerTarget(b: PushBatch): number {
    const live = b.done + b.waiting;
    return live > 0 ? Math.round(b.total / live) : 0;
  }

  /** 行首那颗点：沿用设备行那套视觉（绿=活的/成了，灰=在等，红=没成）。 */
  function targetDot(t: PushTarget): string {
    switch (t.state) {
      case 'done': return 'dot ok';
      case 'sending': return 'dot ok';
      case 'invited': return 'dot off';
      case 'queued': return 'dot off';
      default: return 'dot danger';
    }
  }

  /** 一批里现在要看的那几行：>5 台时先列 4 行，其余在「还有 N 台」后面（点开就地展开）。 */
  function visibleTargets(b: PushBatch): PushTarget[] {
    if (b.targets.length <= 5 || expandedBatches[b.batchId]) return b.targets;
    return b.targets.slice(0, 4);
  }

  /** 这一条邀请属于哪一批（回执只知道邀请 id）。 */
  function batchForInvite(inviteId: string): PushBatch | undefined {
    return pushBatches.find((b) => b.targets.some((t) => t.inviteId === inviteId));
  }

  /**
   * 批次收尾：**所有**走到终态的批次都在这里收，唯一调用点是 `push://batch`。
   *
   * 以前单台的收尾挂在 `push://done` 上，可后端有几条路只推进批次快照、不发那条事件
   * （对账 `apply_push_states` 与超时兜底 `sweep_outbound`）—— 那几拍把 `waiting` 落成 0
   * 之后，单台卡既没有「取消」也没有「知道了」，就永久钉在右下角。快照本来就是这张卡
   * 唯一的数据来源（见 `push://batch` 的监听注释），收尾也跟着它走：不管终态是回执、
   * 对账还是超时写进来的，这一拍就能收掉。
   *
   * 手感与原来一字不差：单台成功 toast + 3 秒收；失败/取消一条 toast 立刻收；多台全成
   * toast + 3 秒收、整批取消或一台没成 toast + 立刻收、部分失败粘住等「知道了」。
   */
  const failedBatchRetrier = createFailedBatchRetrier({
    isLocalSend: (peerId, transport) =>
      transport === 'localsend' || deviceById(peerId)?.transport === 'localsend' || peerId.startsWith('ls-'),
    onError: (error) => toast(t('重试失败：{error}', { error })),
    updateBatch: (next) => {
      pushBatches = pushBatches.map((b) => (b.batchId === next.batchId ? next : b));
    },
    dropBatch: (batchId) => dropBatch(batchId),
  });

  /** 仅重试整批里失败/被拒的目标设备（拆批/协议隔离与部分成功记账见 `fileSend`/`batchRetry`）。 */
  async function retryFailedBatch(b: PushBatch) {
    if (!(b.sourcePaths?.length) || !b.targets.some((t) => t.state === 'failed' || t.state === 'rejected')) return;
    await failedBatchRetrier.retry(b, chat.liveSendEnabled());
  }

  function settleBatch(b: PushBatch) {
    if (settledBatches.has(b.batchId)) {
      // 已经收过尾：只认「本机推测的失败被对端成功回执改写」这一种后到的终态 ——
      // 粘住的那张卡这时该跟着走掉（否则它会变成一张没有按钮的卡）。
      if (batchAllDone(b) && pushBatches.some((x) => x.batchId === b.batchId)) {
        setTimeout(() => dropBatch(b.batchId), 3000);
      }
      return;
    }
    settledBatches.add(b.batchId);
    if (b.targets.length === 1) {
      const target = b.targets[0];
      if (target.state === 'done') {
        toast(b.dest ? t('已上传完成') : t('已发送完成'));
        setTimeout(() => dropBatch(b.batchId), 3000);
      } else if (target.state === 'cancelled') {
        const why = target.error && target.error !== '已取消' ? target.error : '';
        toast(why || (b.dest ? t('已取消上传') : t('已取消发送')));
        dropBatch(b.batchId);
      } else {
        // 对端拒绝 / 对端没有这条邀请 / 传输失败：原因就在快照里（`push://done` 以前带的那句）。
        toast(target.error ?? t('发送失败'));
        dropBatch(b.batchId);
      }
      return;
    }
    if (batchAllDone(b)) {
      toast(t('已发送给 {n} 台设备', { n: b.targets.length }));
      setTimeout(() => dropBatch(b.batchId), 3000);
    } else if (b.targets.every((target) => target.state === 'cancelled')) {
      // 整批取消：卡片立刻收掉（一次确认过的操作已经是终局，没有"哪台没成"要交代）。
      const why = b.targets.find((target) => target.error && target.error !== '已取消')?.error;
      toast(why ?? t('已取消发送'));
      dropBatch(b.batchId);
    } else if (b.done === 0) {
      // 一台没成：没有"部分成功"要交代，一条提示 + 收起（与单台失败同一个手感）。
      toast(t('发送未成功：{reason}', { reason: b.targets.find((target) => target.error)?.error ?? t('全部失败') }));
      dropBatch(b.batchId);
    } else {
      // 部分成功、有台没成：一条 toast 说不清是哪几台 —— 卡片粘住，等用户点「知道了」。
      toast(t('发送完成：成功 {done} · 失败 {failed}', { done: b.done, failed: b.failed }));
    }
  }

  function dropBatch(batchId: string) {
    // 收尾标记跟着卡片一起清；真正的防复活交给下面的墓碑。
    settledBatches.delete(batchId);
    closedBatches.add(batchId);
    while (closedBatches.size > CLOSED_BATCHES_MAX) {
      const oldest = closedBatches.values().next().value;
      if (oldest === undefined) break;
      closedBatches.delete(oldest);
    }
    pushBatches = pushBatches.filter((b) => b.batchId !== batchId);
    // 「展开」标记也一起清：一个 batchId 只属于一批、卡片走了就不会再来，留着只增不减。
    if (batchId in expandedBatches) {
      const next = { ...expandedBatches };
      delete next[batchId];
      expandedBatches = next;
    }
  }

  /**
   * 一台目标都不在网上：这句话说一次。「＋」选文件那条路（开框之前先挡）与拖入会话浮层
   * 那条路（`sendDroppedToConvo`）共用它 —— 同一件事在两处各写一句，文案迟早会分叉。
   */
  function toastNoLiveTarget(devices: PeerDevice[]) {
    toast(devices.length === 1
      ? t('「{name}」不在网上，文件未发送', { name: deviceShortName(devices[0]) })
      : t('所选设备都不在网上，文件未发送'));
  }

  /**
   * 推送（会话入口：那颗「＋」→「文件与文件夹」）：给这个会话的每台各开一条 —— **只开一次选择框**
   * （文件与文件夹混选、可跨目录累积），同一批文件并发给每台（各台一条邀请、各自同意、
   * 各自进度；清单只建一次）。1:1 会话就是单台推送。
   *
   * 以前这里还有一层"先问推文件还是文件夹"——那是原生框的能力限制逼出来的：Windows 的
   * `IFileOpenDialog` 只有 `FOS_PICKFOLDERS` 一个开关（非此即彼），rfd 也只给
   * `pick_file(s) / pick_folder(s)`，没有混合模式。选择框自绘之后这一层就不需要了，
   * 用户可以先把一个文件勾上、再进另一层目录把整个文件夹勾上，一次推过去。
   */
  function requestPushMany(devices: PeerDevice[], chatBatchId = '', groupId = '') {
    // OrbDrop 设备离线也能推：先排队等它上线（源文件变了就取消）；LocalSend 离线仍不能推。
    const live = devices.filter((d) => d.online || d.transport !== 'localsend');
    if (live.length === 0) {
      toastNoLiveTarget(devices);
      return;
    }
    picker = {
      title: t('发送到{targets}', { targets: pushTargetsLabel(live) }),
      sub: t('文件与文件夹都可以选，双击文件夹进入，选中项跨目录累积；已选项目在底部角标里可查看、逐项取消或全部取消。同一份内容会分别发给每台设备：已配对且长连接在线的直接收，已配对但没连的看对方开关，其余各自点同意；离线的设备会先排队，等它上线再发；进度与成败都记在右下角那张卡片上。'),
      confirmLabel: live.length > 1 ? t('发送到 {n} 台设备', { n: live.length }) : t('发送'),
      onConfirm: (items) => void pushPicked(items, live, chatBatchId, groupId),
    };
  }

  /** 设备页的目录右键「上传到此文件夹…」：开与本机推送同一个选择框，目标换成对端共享项目录。 */
  function requestUploadToShare(peerId: string, shareId: string, path: string, shareName: string) {
    const device = peerShortName(peerId);
    const where = path ? `${shareName ? `${shareName}/` : ''}${path}` : (shareName || '/');
    picker = {
      title: t('上传到「{device}」的「{where}」', { device, where }),
      sub: t('文件与文件夹都可以选，双击文件夹进入，选中项跨目录累积；确认后直接写进对方的共享项目录（不是它的下载目录）。对方的共享项开着广播、且与这台设备有长连接时，文件会直接写入（同名覆盖），不再弹接收确认。'),
      confirmLabel: t('上传'),
      onConfirm: (items) => void uploadPicked(items, peerId, shareId, path, shareName),
    };
  }

  async function uploadPicked(items: LocalPick[], peerId: string, shareId: string, path: string, shareName: string) {
    closePicker();
    if (items.length === 0) return;
    try {
      await uploadToShare(peerId, shareId, path, shareName, items.map((i) => i.path));
    } catch (e) {
      toast(String(e));
    }
  }

  /** 「A」「B」等 3 台设备 —— 与卡片标题同一个规则（设备名一律用「」框住）。 */
  function pushTargetsLabel(devices: PeerDevice[]): string {
    const names = devices.map((d) => deviceShortName(d));
    if (names.length === 1) return t('「{name}」', { name: names[0] });
    if (names.length === 2) return t('「{a}」「{b}」', { a: names[0], b: names[1] });
    return t('「{a}」「{b}」等 {n} 台设备', { a: names[0], b: names[1], n: names.length });
  }

  function closePicker() {
    picker = null;
  }

  /**
   * 把选中的本机项按目标协议拆批发送（桌面「＋」选文件 / 拖入会话共用）：
   * OrbDrop 目标按四态探测与当前开关分类并保 `staticOnly`；LocalSend 目标单独走原路径推送。
   */
  async function sendPickedItems(
    items: LocalPick[],
    orbIds: string[],
    lsIds: string[],
    chatBatchId: string,
    groupId: string,
    sendLive: boolean,
    errors: string[],
  ): Promise<void> {
    await sendItemsByProtocol(items, {
      orbIds,
      lsIds,
      chatBatchId,
      groupId,
      sendLive,
      errors,
      note: (peerIds, noteItems, batch, cbId, gId, at, live, quote) =>
        chat.noteOutgoingFiles(peerIds, noteItems, batch, cbId, gId, at, live, quote ?? null),
    });
  }

  /** 推送确认：关框 → 把这批路径交给后端去送（取消时这里根本不会调到）。 */
  async function pushPicked(items: LocalPick[], devices: PeerDevice[], chatBatchId: string, groupId = '') {
    closePicker();
    if (items.length === 0) return;
    // 入口在任何 await 之前捕获开关：异步探测/提取期间切换不影响本批策略。
    const sendLive = chat.liveSendEnabled();
    // LocalSend 的图片按**图片消息**发：没有推送批次、没有停止按钮，只有发送状态。
    // 只有在"全是 LocalSend 设备、且全是图片"时才走这条；混了文件/目录就仍按文件推送。
    if (
      devices.length > 0 &&
      devices.every((d) => d.transport === 'localsend') &&
      items.every((i) => !i.isDir && isImageName(i.name))
    ) {
      try {
        for (const d of devices) await chat.sendLocalSendImages(d.id, items);
      } catch (e) {
        toast(String(e));
      }
      return;
    }
    const { orbIds, lsIds } = splitTargetIds(devices);
    // 多选/混选逐项按四态分流：每张 Live 图各自一条单文件批次（接收端逐张可预览/播放），
    // 普通文件仍按原样合并；LocalSend 目标单独走原路径推送，不探测/不静态化、不降级 OrbDrop。
    const errors: string[] = [];
    await sendPickedItems(items, orbIds, lsIds, chatBatchId, groupId, sendLive, errors);
    if (errors.length) toast(errors[0]); // 清单建不起来 / LocalSend 离线 / 上传不可达：就地失败
  }

  /** 本机页点「拖入文件或文件夹，点击添加共享项」：开同一个选择框挑本机内容（F-20）。 */
  function requestAddShare() {
    picker = {
      title: t('添加共享项'),
      sub: t('文件与文件夹都可以选，双击文件夹进入，选中项跨目录累积；已选项目在底部角标里可查看、逐项取消或全部取消。登记后可在本机标签里对每项开关广播。'),
      confirmLabel: t('添加共享项'),
      onConfirm: (items) => {
        closePicker();
        void addShares(items.map((i) => i.path));
      },
    };
  }

  /**
   * 一批本机路径登记成共享项：**拖入悬浮球与「添加共享项」选择框共用这一个落点**
   * —— 两条路各写一套的话，失败处理、列表刷新、提示文案迟早会分叉。
   *
   * **同一条路径重复登记不算"添加"**（F-21）：后端按路径去重，回来的 id 要是本来就有的，
   * 就是"已经在共享项里"那一类。同一批里的重复（选择框里同时挑中 `E:\a\b` 与 `E:\a\b\`）也算
   * —— 所以批内见过的 id 也要记住。
   *
   * 返回真正登记上的条数：坏路径（不存在、已被删）吞在这一层并进控制台，
   * 一条坏的没道理让整批一起消失。
   */
  async function addShares(paths: string[]): Promise<number> {
    const known = new Set(getShares().map((s) => s.id));
    const seen = new Set<string>();
    // 失败原因留一份：一条坏的没道理让整批一起消失（下面照旧只算成功的），但**一条都没成**时
    // 必须说清为什么 —— 比如"镜像目录不能添加为共享项"（`unsendable::is_mirror_path`）。
    // 只说"没有添加任何共享项"等于让用户对着一次沉默的拒绝发呆。
    const failures: string[] = [];
    const results = await Promise.all(
      paths.map(async (p) => {
        try {
          const item = await addShare(p);
          if (known.has(item.id) || seen.has(item.id)) return 'dup' as const;
          seen.add(item.id);
          return 'added' as const;
        } catch (e) {
          console.error('添加共享项失败:', p, e);
          failures.push(e instanceof Error ? e.message : String(e));
          return 'failed' as const;
        }
      }),
    );
    const added = results.filter((r) => r === 'added').length;
    const skipped = results.filter((r) => r === 'dup').length;
    if (added > 0 && skipped > 0) toast(t('已添加 {added} 个共享项（{skipped} 项已在共享项里）', { added, skipped }));
    else if (added > 0) toast(t('已添加 {added} 个共享项', { added }));
    else if (skipped > 0) toast(skipped === 1 ? t('这项已经在共享项里了') : t('这 {n} 项已经在共享项里了', { n: skipped }));
    else if (failures.length > 0)
      toast(failures.length === 1 ? failures[0] : t('{n} 项没能添加：{reason}', { n: failures.length, reason: failures[0] }));
    else toast(t('没有添加任何共享项'));
    if (added + skipped > 0) {
      await loadShares();
      panelSeg = 'local';
      selectPanelTab('files');
    }
    return added;
  }

  async function cancelSending(inviteId: string) {
    try { await cancelPush(inviteId); } catch (e) { toast(String(e)); }
  }

  /** 取消整批（卡片上的「取消全部」）：各台各撤一条，任何一台撤不动都不影响其余几台。 */
  async function cancelBatch(batchId: string) {
    try { await cancelPushBatch(batchId); } catch (e) { toast(String(e)); }
  }

  // ── 统一壳的四个页签 ──────────────────────────────────────────────────────
  async function refreshPanel() {
    await Promise.all([loadShares(), loadDevices(), chat.refresh()]);
    panelRefresh += 1;
    toast(t('已刷新'));
  }

  function selectPanelTab(next: PanelTab) {
    if (chat.activeThread()) chat.backToList();
    panelTab = next;
  }

  function toggleLocalOnline(next: boolean) {
    void setLocalOnline(next);
  }

  /**
   * 本机页 / 收件页里那条推送邀请的「接收 / 拒绝」。与右下角通知气泡走同一条后端路，
   * 只是入口不同：先在 `notices` 里按邀请 id 找到那条完整通知（需要它来选目录、记账），
   * 找不到时退回最小路径。
   */
  async function acceptPushById(inviteId: string) {
    const n = notices.find((x) => x.inviteId === inviteId);
    if (n) {
      await acceptNotice(n);
      return;
    }
    try {
      const ok = await acceptInviteWithAsk(inviteId);
      if (!ok) {
        chat.noteInviteDone(inviteId, 'rejected');
        await rejectPush(inviteId).catch(() => {});
        return;
      }
      chat.noteInviteAccepted(inviteId);
    } catch (e) {
      toast(String(e));
    }
  }

  async function rejectPushById(inviteId: string) {
    const n = notices.find((x) => x.inviteId === inviteId);
    if (n) {
      await rejectNotice(n);
      return;
    }
    chat.noteInviteDone(inviteId, 'rejected');
    try { await rejectPush(inviteId); } catch (e) { toast(String(e)); }
  }

  /**
   * 设备页的「发消息」（行上的按钮与右键菜单同一条路）：开一台设备的会话 ——
   * 设备不在了就说清楚，别开出一个空会话。统一壳里会话是第一个页签，不是浮层。
   */
  function openDeviceChat(peerId: string) {
    if (!getDevices().some((d) => d.id === peerId)) {
      toast(t('该设备已被移除'));
      return;
    }
    panelTab = 'convos';
    chat.openDeviceChat(peerId);
  }

  /**
   * 托盘左键**单击**（后端 `orb://tray_alert`，只在"有事等处理"时才发）：落到"该看的那一件事"上。
   *
   * 按"人最想先看到什么"排三档：
   * 1. **未读消息** → 直接开那条会话（打开即已读，托盘那颗红点跟着掉）；
   * 2. **只有群邀请** → 开会话浮层的列表 —— 邀请卡只画在那儿，点「加入」才算数；
   * 3. **其余**（推送邀请 / 配对邀请 / 长连接请求 / 新版本）→ 展开面板右下角那组通知气泡。
   *
   * 三档之外没有第四档：后端**只在有事时才发**这条事件（它只知道有没有事，不知道是哪一件），
   * 所以这里不必再兜一个"其实没事"的分支。
   */
  function openTrayConvo(key: string): boolean {
    // 卡片里的会话可能刚好被读掉/删掉：目标不在了就返回 false，让调用方回落。
    if (!chat.convoRows().some((row) => row.key === key)) return false;
    setOpen(true);
    panelTab = 'convos';
    chat.openConversation(key);
    // 落到会话这一档人下一步就是回消息：焦点直接进输入区。窗口也要真的到前台 ——
    // 全局热键那条路原先只在窗口被藏起来/最小化时才 `raise`，窗口可见但用户正在别的
    // 程序里时面板会展开、键盘却还留在原来那个程序（见 `orb_focus`）。托盘那条路后端
    // 已经叫过一次，这里重复一次是幂等的。
    chat.requestComposerFocus();
    void orbFocus().catch(() => {});
    return true;
  }

  function openTrayAlert() {
    // `convoRows` 已按"最近一条"倒序排好、每行带着自己的未读（一对一 + 群聊都在里面），
    // 所以"最近动过的那条未读"就是第一条 `unread > 0` —— 不另算一份"哪条最新"。
    const key = chat.convoRows().find((r) => r.unread > 0)?.key;
    if (key && openTrayConvo(key)) return;
    if (chat.pendingGroups().length > 0) {
      setOpen(true);
      panelTab = 'convos';
      void chat.refresh();
      chat.backToList();
      return;
    }
    setOpen(true);
    // 铃铛可以把那组气泡收起来，而"收起 ≠ 已读"：既然人是冲着它来的，就替他把闸门打开。
    notifOpen = true;
  }

  /**
   * 托盘悬停卡片被点击（后端 `orb://tray_card_open`，主窗口已经叫回台面）：
   * 带 `convoKey` 时直接落到那条会话；否则（头部/底部/邀请/通知条目）走与托盘左键
   * 单击完全相同的 `openTrayAlert()` 落点。
   */
  function openTrayCardTarget(convoKey?: string | null) {
    if (convoKey && openTrayConvo(convoKey)) return;
    openTrayAlert();
  }

  /**
   * 这条会话该发给谁、那批记录归到哪里 —— 「＋」选文件与拖入浮层（F-111）两条路共用这一份。
   *
   * `chatBatchId` = 群发那份名单的 id（这批文件记进那份群发的记录），`groupId` = 群聊的 id
   * （记进群那条视图），两者互斥，一对一都为空。名册成员要还在本机设备表里才推得动
   * （推送是按设备寻址的），不在的那些在这里就掉出去。
   */
  function convoSendTargets(t: ConvoThread) {
    return {
      peers: getDevices().filter((d) => t.participants.includes(d.id)),
      chatBatchId: t.mode === 'broadcast' ? t.id : '',
      groupId: t.mode === 'group' ? t.id : '',
    };
  }

  /**
   * 会话里「＋」→「文件与文件夹」：选文件就是推送（`requestPushMany` 那条路，一次选、分头发）。
   *
   * 目标是**当前开着的那条会话**的参与者 —— 一对一发给这一台；群发那条会话发给名单上的
   * 每台，并把这批文件记到那份群发的记录里（`chatBatchId`）；群聊也是同一招：**拿群成员当
   * 收件人跑一次多目标推送**（群里发文件没有单独的后端命令），本机这条记录挂上 `groupId`
   * 就落在群那条视图里。谁在名单里、记录挂哪儿，见上面那份 `convoSendTargets`。
   */
  function chatSendFiles() {
    const th = chat.activeThread();
    if (!th) return;
    const missing = chat.missingGroupMembers(th.key);
    if (missing.length) {
      toast(t('群成员不在设备列表中，无法发送文件：{names}', { names: missing.join(t('、')) }));
      return;
    }
    const { peers, chatBatchId, groupId } = convoSendTargets(th);
    requestPushMany(peers, chatBatchId, groupId);
  }

  /**
   * OS 拖放的落点（窗口内的**物理像素**坐标，Tauri 转来的）是不是落在会话浮层上。
   *
   * 两条都要成立：会话浮层开着、**且已经进了某一条会话**。列表那一屏没有"发给谁"可言
   * （一条都没选），落上去照旧登记成共享项 —— 那正是这里返回 false 的情形。
   *
   * 坐标得除以 `devicePixelRatio`：`position` 是物理像素（Windows 的 OLE 落点，
   * wry 在 `DragOver`/`Drop` 里做的 `ScreenToClient`），而 `getBoundingClientRect()` 是 CSS
   * 像素。不除这一下，缩放不是 100% 的机器上落点判定整体偏移（150% 时偏出去一半）。
   */
  function dropInConvo(pos: { x: number; y: number }): boolean {
    if (!chat.isChatOpen() || !chat.activeThread()) return false;
    // 会话浮层的根节点（`ConvoPanel` 上那个 `data-od-id`）。关着时它 `inert` 且
    // `pointer-events: none`，但上面两条已经挡掉了那种情形。
    const el = document.querySelector<HTMLElement>('[data-od-id="convo-sheet"]');
    if (!el) return false;
    const r = el.getBoundingClientRect();
    const dpr = window.devicePixelRatio || 1;
    const x = pos.x / dpr;
    const y = pos.y / dpr;
    return x >= r.left && x <= r.right && y >= r.top && y <= r.bottom;
  }

  /** 拖入预告只在主面板可见时显示：窗口外/悬浮球本体不画“添加到共享项”。 */
  function dropInPanel(pos: { x: number; y: number }): boolean {
    const el = document.querySelector<HTMLElement>('.panel');
    if (!el) return false;
    const r = el.getBoundingClientRect();
    const dpr = window.devicePixelRatio || 1;
    const x = pos.x / dpr;
    const y = pos.y / dpr;
    return x >= r.left && x <= r.right && y >= r.top && y <= r.bottom;
  }

  /**
   * OS 拖放的落点是不是某个**对端目录**（共享项根行 / 树节点）。
   *
   * Tauri 的拖放事件只给路径与物理像素坐标，没有 DOM 目标；这里除以 `devicePixelRatio`
   * 后用 `elementFromPoint` 命中带 `data-od-*` 标记的节点（`TreeNode` 与 `PeerTab` 的根行）。
   * 只认 `data-od-isdir="true"`：往文件上放没有语义（上传到文件所在的共享项目录也可以，
   * 但那是另一个动作，不在这里偷偷改落点）。
   */
  function dropUploadTarget(pos: { x: number; y: number }): { peerId: string; shareId: string; path: string; shareName: string; isDir: boolean } | null {
    const dpr = window.devicePixelRatio || 1;
    const el = document.elementFromPoint(pos.x / dpr, pos.y / dpr);
    const node = el?.closest<HTMLElement>('[data-od-peer-id][data-od-share-id]');
    if (!node) return null;
    const peerId = node.dataset.odPeerId;
    const shareId = node.dataset.odShareId;
    if (!peerId || !shareId) return null;
    return {
      peerId,
      shareId,
      path: node.dataset.odPath ?? '',
      shareName: node.dataset.odShareName ?? '',
      isDir: node.dataset.odIsdir === 'true',
    };
  }

  /** 拖到对端目录上松手 = 直接上传到那一项（同一份清单/卡片，不走选择框）。 */
  async function uploadDropped(paths: string[], target: { peerId: string; shareId: string; path: string; shareName: string }) {
    try {
      await uploadToShare(target.peerId, target.shareId, target.path, target.shareName, paths);
    } catch (e) {
      toast(String(e));
    }
  }

  /**
   * 拖进会话浮层的那批文件：**当场按这条会话推过去**（F-111），与「＋」同一套落点 ——
   * 同一份收件人、同一处会话记录、同一批推荐逻辑，只是清单来自拖放而不是选择框。
   * **不再弹一次选择框**：用户用拖放表达完了"发什么"，再问一遍是白费一遍手。
   *
   * 名字 / 大小 / 是否目录得问后端（拖放只给路径，`pathPicks`）；能不能推（链接、系统目录、
   * 自家数据目录、镜像）不在前端判 —— `push_paths` 那条路会报出原话，判据只有那一份。
   */
  async function sendDroppedToConvo(paths: string[]) {
    const th = chat.activeThread();
    if (!th) return;
    const missing = chat.missingGroupMembers(th.key);
    if (missing.length) {
      toast(t('群成员不在设备列表中，无法发送文件：{names}', { names: missing.join(t('、')) }));
      return;
    }
    const { peers, chatBatchId, groupId } = convoSendTargets(th);
    const live = peers.filter((d) => d.online || d.transport !== 'localsend');
    if (live.length === 0) {
      toastNoLiveTarget(peers);
      return;
    }
    // 入口在任何 await 之前捕获开关：pathPicks / 探测 / 提取期间切换不影响本批策略。
    const sendLive = chat.liveSendEnabled();
    try {
      const items = await pathPicks(paths);
      const { orbIds, lsIds } = splitTargetIds(live);
      const errors: string[] = [];
      await sendPickedItems(items, orbIds, lsIds, chatBatchId, groupId, sendLive, errors);
      if (errors.length) toast(errors[0]); // 清单建不起来（链接 / 数据目录 / 路径没了）：就地失败，不登记共享项
    } catch (e) {
      toast(String(e));
    }
  }

  /** 会话菜单的「查看该设备文件」：切到那台设备的浏览标签（标签只给长连接设备开）。 */
  function chatOpenDeviceFiles(peerId: string) {
    chat.backToList();
    panelTab = 'files';
    panelSeg = 'browse';
    browsePeerId = peerId;
  }

  function openMessageCtx(x: number, y: number, id: string, full: string, sel: string) {
    const th = chat.activeThread();
    const item = th ? chat.itemsOf(th.key).find((it) => it.id === id) : undefined;
    // 「收藏为表情」/「复制图片」只对**有落盘图的图片消息**给（发的 / 收的都算；纯文字没有主语）。
    // 图片文件消息（文件气泡里摊开的图）同一判据；目录即便名字像图也不算。
    const imagePath = item && item.path && !(item.kind === 'file' && item.isDir) &&
      (item.kind === 'file' ? isImageFileMsg(item) : item.image)
      ? item.path
      : undefined;
    ctxState = {
      x,
      y,
      kind: 'chat',
      chatId: id,
      chatFull: full,
      chatSel: sel,
      chatKey: th?.key,
      // LocalSend 没有引用这套线上协议：菜单里不摆「引用」这一档（见 `chat.canQuote`）。
      chatQuote: !!th && chat.canQuote(th.key),
      chatResend: item?.kind === 'file' && chat.canResendFile(item),
      chatImagePath: imagePath,
      chatStickerPath: imagePath,
      chatStickerName: item?.name ?? '',
    };
  }

  /**
   * 会话菜单（详情右上那颗「⋮」）：锚点 + **是哪个会话**交出去，菜单由 `ContextMenu`
   * 按模式分（一对一：修改备注 / 配对·重新配对（未绑定或凭据失效时）/ 查看该设备文件 /
   * 清空聊天记录；群发与群聊：编辑那份名单 / 删掉它）。
   *
   * 一对一的「修改备注」与「配对」**复用设备右键菜单那两项的同一份处理函数**
   * （`ctxRemark` / `ctxPair` 读的是 `ctxState.deviceId`）—— 所以这里把设备那一档字段一并
   * 填上，菜单项本身不用各写一套。理由：会话正是"看着这台设备"的地方，要改它的备注或
   * 重新配对，不该先退回设备页去右键那一行。
   */
  function openConvoCtx(x: number, y: number, key: string) {
    const t = chat.threadOf(key);
    if (!t) return;
    const directId = t.mode === 'direct' ? t.participants[0] : '';
    // 查两份表（`deviceById`）：设备页列不出来的那几台（解绑又离线、会话还留着）也在
    // 会话这一侧要算状态 —— 只查可见那份会把"查看该设备文件"这类项判错。
    const dev = directId ? deviceById(directId) : undefined;
    // LocalSend 不走 OrbDrop 的配对/长连接：会话菜单里那两项（修改备注 / 配对）与
    // 「查看该设备文件」都不该出现 —— `deviceState` 留空即可让 ContextMenu 跳过整段。
    const ls = dev?.transport === 'localsend';
    // 「查看该设备文件」要有对方的**浏览标签**才成立（那个标签只给长连接设备开）：
    // 没长连接时挂上去只是个点了没反应的项。
    const browse = dev?.connected === true;
    ctxState = {
      x,
      y,
      kind: 'convo',
      convoKey: t.key,
      convoPeerId: directId || undefined,
      convoThread: t.mode !== 'direct',
      convoBc: t.mode === 'broadcast',
      convoBrowse: t.mode === 'direct' && browse && !ls,
      // 设备那一档（与 `DeviceTab` 交给右键菜单的字段同一套取法）：一对一才填。
      // 这台设备已经不在设备表里（会话还留着，但备注/配对都没有主语）时留空 ——
      // `ContextMenu` 靠 `deviceState` 有值来决定摆不摆那两项。
      deviceId: dev?.id,
      deviceState: dev && !ls ? (dev.connected ? 'connected' : dev.paired ? 'paired' : 'unbound') : undefined,
      deviceOnline: ls ? false : dev?.online,
      deviceNeedsPair: dev && !ls ? (needsRepair(dev) || !dev.verified) : undefined,
    };
  }

  /** 打开「查找聊天记录」弹窗：桌面会话列表右键与会话右上角菜单共用（只搜当前会话）。 */
  function openChatSearch(key: string): void {
    if (!chat.threadOf(key)) return;
    hideCtx();
    chatSearchKey = key;
  }

  function closeChatSearch(): void {
    chatSearchKey = null;
  }

  /** 点搜索结果：进入那条会话并滚到对应消息（已经在会话里时不重跑 openConversation）。 */
  function pickChatSearch(item: ChatItem, key: string): void {
    chatSearchKey = null;
    panelTab = 'convos';
    // 当前会话只发跳转请求：重跑 openConversation 会按已归零的后端未读重算 unreadMark，
    // 把这次打开保存的未读分隔线抹掉。只有切换会话才初始化未读起点。
    if (chat.activeThread()?.key !== key) chat.openConversation(key);
    chat.requestChatJump(key, item.id);
  }

  /**
   * Ctrl+K / ⌘K：统一展开并聚焦会话页「最近会话」标题处的行内搜索行。
   * 在聊天会话里先退回会话列表；在其它页签先切到「会话」页签；空会话时 `openSearch` 不动作。
   */
  async function openConvoInlineSearch(): Promise<void> {
    hideCtx();
    selectPanelTab('convos');
    await tick();
    await convosPage?.openSearch();
  }

  /**
   * Ctrl+F / ⌘F：搜索当前页面。
   *
   * 会话列表 → 行内全局搜索；设备页 / 文件当前页签 → 该页搜索行；
   * 当前页低于搜索阈值或没有搜索入口（设置等）→ 回退到会话页全局行内搜索（与 Ctrl+K 同一落点）。
   * 聊天会话由调用方先处理成「查找聊天记录」弹窗。
   */
  async function openCurrentPageSearch(): Promise<void> {
    if (panelTab === 'devices') {
      if (await devicesPage?.openSearch()) return;
    } else if (panelTab === 'files') {
      const opened =
        panelSeg === 'inbox'
          ? await inboxPage?.openSearch()
          : panelSeg === 'local'
            ? await localPage?.openSearch()
            : await browsePage?.openSearch();
      if (opened) return;
    }
    await openConvoInlineSearch();
  }

  /**
   * 消息菜单：复制整条 / 只复制选中的那段（与别处复制同一套：剪贴板 API + 失败提示）。
   * 图片消息（含摊开的图片文件）的「整条」直接写图片进剪贴板；没有落盘图（内容不在盘上）
   * 或选中的是一段文字时，仍按文字复制。
   */
  function ctxChatCopy(which: 'all' | 'sel') {
    const c = ctxState;
    hideCtx();
    if (which === 'all' && c?.chatImagePath) {
      void copyImageToClipboard(c.chatImagePath).then(
        () => toast(t('已复制图片')),
        (e) => toast(t('复制图片失败：{error}', { error: e instanceof Error ? e.message : String(e) })),
      );
      return;
    }
    const text = (which === 'sel' ? c?.chatSel : c?.chatFull) ?? '';
    if (!text) return;
    navigator.clipboard.writeText(text).then(
      () => toast(which === 'sel' ? t('已复制所选文字') : t('已复制整条消息')),
      () => toast(t('复制失败，请手动选中文字后复制')),
    );
  }

  /**
   * 消息菜单的「重发」：按当前会话的目标重新发一条文件消息。
   *
   * 不恢复旧批次、不改写旧记录：旧气泡原样保留，新的一次发送在末尾生成一条新的文件消息，
   * 进度/成败按正常的 `push://batch` 更新。源文件已移动或删除时后端拒绝，这里把错误原话交给用户。
   */
  async function ctxChatResend() {
    const c = ctxState;
    hideCtx();
    const th = chat.activeThread();
    if (!c?.chatKey || !c.chatId || !th || th.key !== c.chatKey) return;
    const item = chat.itemById(c.chatKey, c.chatId);
    if (!item || item.kind !== 'file' || !chat.canResendFile(item)) return;
    const missing = chat.missingGroupMembers(th.key);
    if (missing.length) {
      toast(t('群成员不在设备列表中，无法发送文件：{names}', { names: missing.join(t('、')) }));
      return;
    }
    const { peers, chatBatchId, groupId } = convoSendTargets(th);
    if (peers.length === 0) {
      toast(t('目标设备已不在设备列表中'));
      return;
    }
    const live = peers.filter((d) => d.online || d.transport !== 'localsend');
    if (live.length === 0) {
      toastNoLiveTarget(peers);
      return;
    }
    // 重发也按**当前**开关策略执行（首次 await 前捕获），不能沿用旧记录的 live 标记发原文件。
    const sendLive = chat.liveSendEnabled();
    try {
      const picks = await pathPicks([item.path]);
      const pick = picks[0];
      if (!pick) throw new Error(t('源文件不存在'));
      const { orbIds, lsIds } = splitTargetIds(live);
      const error = await resendFileByProtocol(
        { path: item.path, name: item.name, quote: item.quote ?? null },
        { path: item.path, name: pick.name, size: pick.size, isDir: pick.isDir },
        {
          orbIds,
          lsIds,
          chatBatchId,
          groupId,
          sendLive,
          note: (peerIds, noteItems, batch, cbId, gId, at, liveFlag, quote) =>
            chat.noteOutgoingFiles(peerIds, noteItems, batch, cbId, gId, at, liveFlag, quote ?? null),
        },
      );
      if (error) toast(t('重发失败：{error}', { error }));
    } catch (e) {
      toast(t('重发失败：{error}', { error: e instanceof Error ? e.message : String(e) }));
    }
  }

  /** 消息菜单的「收藏为表情」：把这条图片消息的落盘图压一份进本机表情库。 */
  function ctxChatSticker() {
    const c = ctxState;
    hideCtx();
    if (!c?.chatStickerPath) return;
    const name = c.chatStickerName || t('表情');
    void stickerStore
      .addFavoriteFromPath(c.chatStickerPath, name, 'chat')
      .then(() => toast(t('已收藏为表情')))
      .catch((e) => toast(t('收藏为表情失败：{error}', { error: e instanceof Error ? e.message : String(e) })));
  }

  /**
   * 消息菜单的「引用」：把这条（或选中的那段）做成引用快照，挂到这条会话的输入区上方。
   *
   * 快照在这一刻就定下来（`chat.quoteOf`）：之后原消息被裁掉也不影响引用块显示；
   * 点引用块能不能跳回去，由会话详情按 id 找 DOM 决定。
   */
  function ctxChatQuote(which: 'all' | 'sel') {
    const c = ctxState;
    hideCtx();
    const key = c?.chatKey;
    const id = c?.chatId;
    if (!key || !id) return;
    const item = chat.itemById(key, id);
    if (!item) {
      toast(t('原消息不在当前记录里'));
      return;
    }
    const quote = chat.quoteOf(item, which === 'sel' ? c?.chatSel ?? '' : '');
    if (!quote) return;
    chat.setQuoteDraft(key, quote);
  }

  /** 设备菜单的「发消息」：把 ctxState 里那台设备的会话开出来。 */
  function ctxMessage() {
    const id = ctxState?.deviceId;
    hideCtx();
    if (id) openDeviceChat(id);
  }

  /**
   * 设备菜单的「修改备注」（F-101）：开对话框，预填当前备注。
   *
   * **不看在线状态**（与设备行状态分档无关）：备注只写本机配置，离线/未绑定的设备也能改。
   * 设备已经不在列表里（右键后列表刚刷新过）就说清楚，别开出一个改不到任何东西的框。
   */
  function ctxRemark() {
    const id = ctxState?.deviceId;
    hideCtx();
    if (!id) return;
    const device = deviceById(id);
    if (!device) {
      toast(t('该设备已被移除'));
      return;
    }
    const saved = device.remark ?? '';
    remarkState = { peerId: id, rawName: device.name, value: saved, saved, busy: false, error: null };
  }

  function closeRemark() {
    remarkState = null;
  }

  /** 保存（空串即清除）：提示里说的是**这台设备**的备注改成了什么，用户得看得出改的是哪台。 */
  async function saveRemark() {
    const rs = remarkState;
    if (!rs?.peerId || rs.busy) return;
    remarkState = { ...rs, busy: true, error: null };
    try {
      const stored = await saveDeviceRemark(rs.peerId, rs.value);
      closeRemark();
      toast(stored
        ? t('已把「{name}」的备注设为「{remark}」', { name: rs.rawName, remark: stored })
        : t('已清除「{name}」的备注', { name: rs.rawName }));
    } catch (e) {
      remarkState = { ...rs, busy: false, error: String(e) };
    }
  }

  /** 「清除备注」：只清这一条，与"把输入框留空再保存"是同一条路（后端不认识空串以外的清除）。 */
  async function clearRemark() {
    const rs = remarkState;
    if (!rs?.peerId || rs.busy) return;
    // 先把输入框置空再走保存：清空动作与"手动删光再点保存"必须落到**同一段代码**上，
    // 否则两条路的失败处理、提示文案迟早分叉（这里不要自己点 `busy` —— `saveRemark`
    // 进门就查它，点上等于当场把自己挡回去）。
    remarkState = { ...rs, value: '' };
    await saveRemark();
  }

  /** 会话菜单的「查看该设备文件」：切到那台设备的浏览标签。 */
  function ctxConvoFiles() {
    const id = ctxState?.convoPeerId;
    hideCtx();
    if (id) chatOpenDeviceFiles(id);
  }

  /**
   * 会话菜单的「导出聊天记录」：系统保存对话框选路径（默认 JSON，按扩展名 / 文件类型可选
   * HTML），再交给后端 `chat_export` 生成并写入。取消保存框什么都不提示；结果与失败都反馈。
   */
  async function ctxConvoExport() {
    const key = ctxState?.convoKey;
    hideCtx();
    const thread = key ? chat.threadOf(key) : null;
    const target = exportTargetOf(thread);
    if (!thread || !target) return;
    let picked: string | null;
    try {
      picked = await saveDialog({
        title: t('导出聊天记录'),
        defaultPath: chatExportFileName(thread.title, 'json'),
        filters: [
          { name: 'JSON', extensions: ['json'] },
          { name: 'HTML', extensions: ['html', 'htm'] },
        ],
      });
    } catch (e) {
      toast(t('导出聊天记录失败：{error}', { error: e instanceof Error ? e.message : String(e) }));
      return;
    }
    if (!picked) return;
    const { path, format } = normalizeChatExportPath(picked);
    try {
      const res = await chatExport(target.mode, target.id, path, format, getLocale());
      toast(t('已导出聊天记录（{messages} 条消息、{files} 条文件记录）', {
        messages: res.messageCount,
        files: res.fileCount,
      }));
    } catch (e) {
      toast(t('导出聊天记录失败：{error}', { error: e instanceof Error ? e.message : String(e) }));
    }
  }

  /** 会话菜单的「编辑收件人与群发名称 / 编辑参与者与群聊名称」：打开收件人选择框（模式锁定）。 */
  function ctxConvoEdit() {
    const key = ctxState?.convoKey;
    hideCtx();
    if (key) chat.askParticipants(key);
  }

  /**
   * 群发菜单的「升级为群聊」：拿这份名单的成员建一个**共享群**（之后任何成员发的消息，
   * 所有成员都看得到 —— 群发做不到这件事）。
   *
   * **历史不迁**：群发那些消息在各端都只存在于 1:1 会话里，对端也从没见过"它们属于一个群"，
   * 搬过来只会造出一份只有本机认的历史。新群从空开始（菜单项自己的 `title` 里写了这句）。
   */
  async function ctxConvoUpgrade() {
    const key = ctxState?.convoKey;
    hideCtx();
    if (!key) return;
    try {
      const id = await chat.upgradeBatch(key);
      if (id) toast(t('已升级为群聊：邀请已发出去，对方点「加入」后才算进群'));
    } catch (e) {
      toast(String(e));
    }
  }

  /**
   * 会话菜单最后那一项：
   * - 一对一 = 「清空聊天记录」：只清这一台那条记录，别的设备那份不受影响；
   * - 群发 = 「删除群发」：删的是这份名单，**消息一条不动**（它们本来就在各台会话里）；
   * - 群聊 = 「退出群聊」：本机从名册里退掉（后端收掉本机与这个群的关系），其余成员不受影响。
   */
  /** 群聊菜单：只清本地记录，不退群（之后的新消息照常收）。清空不可恢复，先确认。 */
  async function ctxConvoClear() {
    const c = ctxState;
    hideCtx();
    if (!c?.convoKey || !c.convoThread || c.convoBc) return;
    const title = chat.threadOf(c.convoKey)?.title ?? t('会话');
    const ok = await askInApp({
      title: t('清空聊天记录'),
      message: t('清空「{title}」的本地聊天记录？不会退群，之后的新消息仍会收到；其他成员不受影响。清空后不能恢复。', { title }),
      confirmLabel: t('清空'),
      cancelLabel: t('取消'),
      danger: true,
    });
    if (!ok) return;
    try {
      await chat.clearGroupHistory(c.convoKey);
      toast(t('已清空这个群的本地聊天记录（未退群）'));
    } catch (e) {
      toast(String(e));
    }
  }

  async function ctxConvoExit() {
    const c = ctxState;
    hideCtx();
    if (!c?.convoKey) return;
    if (!c.convoThread) {
      const peerId = c.convoPeerId;
      if (!peerId) return;
      const title = chat.deviceNameOf(peerId);
      const ok = await askInApp({
        title: t('清空聊天记录'),
        message: t('清空与「{title}」的本机聊天记录？不会影响对方，删掉后不能恢复。', { title }),
        confirmLabel: t('清空'),
        cancelLabel: t('取消'),
        danger: true,
      });
      if (!ok) return;
      try {
        await chat.clearPeer(peerId);
      } catch (e) {
        toast(String(e));
        return;
      }
      chat.backToList();
      toast(t('已清空与「{name}」的聊天记录', { name: title }));
      return;
    }
    const thread = chat.threadOf(c.convoKey);
    if (!thread) return;
    const isGroup = thread.mode === 'group';
    const ok = await askInApp({
      title: isGroup ? t('退出群聊') : t('删除群发'),
      message: isGroup
        ? t('退出「{title}」？本机不再收发这个群的消息，本机这份聊天记录也会一起删掉；其他成员不受影响。删掉后不能恢复。', { title: thread.title })
        : t('删除群发「{title}」？消息仍留在与各台设备的单独会话里，名单不再保留，且不能恢复。', { title: thread.title }),
      confirmLabel: isGroup ? t('退出') : t('删除'),
      cancelLabel: t('取消'),
      danger: true,
    });
    if (!ok) return;
    try {
      const gone = await chat.exitThread(c.convoKey);
      if (!gone) return;
      toast(gone.mode === 'broadcast'
        ? t('已删除「{name}」（消息仍留在各台设备的会话里）', { name: gone.title })
        : t('已退出「{name}」', { name: gone.title }));
    } catch (e) {
      toast(String(e));
    }
  }

  /**
   * 会话里那张卡上的「接收 / 拒绝」：右下角那条通知还在就交给同一条处理路径
   * （两条路各写一套的话，"接收中"的进度与成败会各说各的），通知已经被处理过就只调后端。
   */
  async function chatAcceptInvite(inviteId: string) {
    const notice = notices.find((n) => n.inviteId === inviteId);
    if (notice) {
      await acceptNotice(notice);
      return;
    }
    // 通知不在了（用户手动清过）也走同一套：该问目录就问，取消就拒绝。
    let ok = false;
    try {
      ok = await acceptInviteWithAsk(inviteId);
    } catch (e) {
      toast(String(e));
      chat.noteInviteDone(inviteId, 'failed');
      return;
    }
    if (!ok) {
      await chatRejectInvite(inviteId);
      return;
    }
    chat.noteInviteAccepted(inviteId);
  }

  async function chatRejectInvite(inviteId: string) {
    const notice = notices.find((n) => n.inviteId === inviteId);
    if (notice) {
      await rejectNotice(notice);
      return;
    }
    try {
      await rejectPush(inviteId);
    } catch (e) {
      toast(String(e));
    }
    chat.noteInviteDone(inviteId, 'rejected');
  }

  /**
   * 会话里点了一条文件消息（或一张图片消息）= 用系统默认程序打开它。
   *
   * 路径都在 `chat` 里：文件消息自己发的记着**本机那个源文件**（选文件时就有的 `LocalPick.path`），
   * 对端推来的在收完时拿到落盘位置（`push://done` 的 `dest`）；**图片消息**记的是会话内容
   * （`<数据目录>/chat-vault/blobs/` 那一份，见 `blobs`）。所以这里只管开 —— 与文件标签页里双击一格
   * 是同一个落点（`openRectFile`），失败时报原话而不是装成功。
   *
   * 点得早（还在传输、或那一条本来就没路径）就什么都不做：路径还没有，开不了。
   */
  async function openChatFile(item: ChatItem) {
    // 文件消息与**图片消息**（图片是消息内容那一档）都有 `path`：交给系统默认程序打开本机这一份。
    // 图片要带上显示名：盘上那份是封装过的 `<消息 id>.bin`，后端据此解封装并落成 `<名字>.<真实扩展名>`。
    if (!item.path) return;
    try {
      await openPath(item.path, item.name ?? undefined);
    } catch (e) {
      toast(t('打开失败：{error}', { error: e instanceof Error ? e.message : String(e) }));
    }
  }

  function dropNotice(inviteId: string) {
    notices = notices.filter((n) => n.inviteId !== inviteId);
  }

  /** 气泡上的「知道了」：只撤这一条 —— 悬浮球与铃铛上的数字跟着减。 */
  function confirmNotice(inviteId: string) {
    dropNotice(inviteId);
  }

  /**
   * 气泡上的「打开目录」：把落盘位置交给系统（目录 = 文件管理器里打开），随后也撤掉这一条 ——
   * 按它和按「知道了」一样是"这条我处理完了"，不会再有一条气泡挂着同一个目录。
   *
   * 开不起来（目录已被移走/删掉）就**留住**这条并说明原因：这条通知存在的意义就是
   * "东西落在哪"，不能在什么都没打开的情况下把它抹掉。
   */
  async function openNoticeDir(n: PushNotice) {
    const dest = n.dest;
    if (!dest) return;
    try {
      await openPath(dest);
      dropNotice(n.inviteId);
    } catch (e) {
      toast(t('打开目录失败：{error}', { error: String(e) }));
    }
  }

  /** 通知标题（与发送卡同一套规则：多项只说项数，不说那个分组标签）。 */
  function noticeTitle(n: PushNotice): string {
    // 配对邀请与推送无关：既没有文件也没有项数，只说"谁在等你的决定"。
    if (n.kind === 'pair') return t('「{name}」请求与你配对', { name: n.from });
    // 本机发出去的那条：说清"在等谁" —— 卡片挂着就代表对面还没处理。
    if (n.kind === 'pairWait') return t('等待「{name}」确认配对', { name: n.from });
    // 长连接请求（F-16 的同意制）：两边的卡片都说清"这个动作在等谁"。
    if (n.kind === 'link') return t('「{name}」请求建立长连接', { name: n.from });
    if (n.kind === 'linkWait') return t('等待「{name}」同意连接', { name: n.from });
    if (n.kind === 'clip') return t('「{name}」请求开启剪贴板同步', { name: n.from });
    // 上传到共享项：标题说清是"写进我的共享项"，不要和普通推送混在一起。
    // 自动收下后没有「想不想」这一步：进行中说"正在上传"，终态说"已上传/失败"。
    if (n.upload) {
      if (n.kind === 'receiving') {
        return n.count > 1
          ? t('「{name}」正在上传到你的共享项（{n} 项）', { name: n.from, n: n.count })
          : t('「{name}」正在上传到你的共享项', { name: n.from });
      }
      if (n.kind === 'done') {
        return n.count > 1
          ? t('「{name}」已上传到你的共享项（{n} 项）', { name: n.from, n: n.count })
          : t('「{name}」已上传到你的共享项', { name: n.from });
      }
      if (n.kind === 'failed') {
        return n.count > 1
          ? t('上传到你的共享项失败（{n} 项）', { n: n.count })
          : t('上传到你的共享项失败');
      }
      return n.count > 1
        ? t('「{name}」想上传到你的共享项（{n} 项）', { name: n.from, n: n.count })
        : t('「{name}」想上传到你的共享项', { name: n.from });
    }
    if (n.count > 1) {
      const count = n.count;
      if (n.kind === 'invite') return t('收到「{name}」发来的文件（{n} 项）', { name: n.from, n: count });
      if (n.kind === 'done') return t('已收到「{name}」发来的文件（{n} 项）', { name: n.from, n: count });
      return n.kind === 'receiving'
        ? t('正在接收（{n} 项）', { n: count })
        : t('接收失败（{n} 项）', { n: count });
    }
    if (n.kind === 'invite') {
      return n.isDir
        ? t('收到「{name}」发来的文件夹', { name: n.from })
        : t('收到「{name}」发来的文件', { name: n.from });
    }
    if (n.kind === 'done') {
      return n.isDir
        ? t('已收到「{name}」发来的文件夹', { name: n.from })
        : t('已收到「{name}」发来的文件', { name: n.from });
    }
    return n.kind === 'receiving'
      ? t('正在接收 · {name}', { name: n.name })
      : t('接收失败 · {name}', { name: n.name });
  }

  /** 气泡正文：收完的说清"东西在哪"（`dest` 由后端给），失败的说清原因。 */
  function noticeBody(n: PushNotice): string {
    // 配对邀请：说清"点下去会发生什么" —— 接受即交换凭据、互为「已配对」。
    if (n.kind === 'pair') {
      // 没带凭据的那种（后端 `unproven`）要当场说清：用户是在"它可能真是那台老设备、
      // 也可能不是"的前提下按「接收」的。
      if (n.unproven) {
        return t('注意：它自称是本机已配对的设备，却没带上本机发给它的凭据（它重新装过 / 解除过配对？）。接收即按它现在这个地址重新配对。接受后两台设备互为「已配对」（互相交换凭据），之后就能建立长连接、互相发送文件；60 秒内未处理自动作废。');
      }
      return t('接受后两台设备互为「已配对」（互相交换凭据），之后就能建立长连接、互相发送文件；60 秒内未处理自动作废。');
    }
    if (n.kind === 'pairWait') {
      return t('已把邀请推到「{name}」：它在自己的通知里点「接收」即配对成功。60 秒内没人处理自动作废。', { name: n.from });
    }
    // 长连接请求：说清"点了会怎样"，两边同一套措辞，用户才知道对面在等什么。
    if (n.kind === 'link') {
      return t('接受后「{name}」会与本机建立长连接（实时通道：共享项变更自动广播、消息即时送达）。60 秒内没人处理自动作废。', { name: n.from });
    }
    if (n.kind === 'linkWait') {
      return t('已把连接请求发给「{name}」：它在自己的通知里点「接受」即建立长连接。60 秒内没人处理自动作废。', { name: n.from });
    }
    if (n.kind === 'clip') {
      return t('接受后双方会自动同步当前这一份剪贴板文本或图片（不保存历史、不写日志）。60 秒内没人处理自动作废。');
    }
    if (n.kind === 'done') {
      const skipped = n.skipped ? t('（同名文件已跳过 {n} 项）', { n: n.skipped }) : '';
      if (n.count > 1) {
        const body = n.dest
          ? t('{n} 项已保存到 {dest}', { n: n.count, dest: n.dest })
          : t('{n} 项已保存到下载目录', { n: n.count });
        return body + skipped;
      }
      const body = n.dest
        ? t('{name} 已保存到 {dest}', { name: n.name, dest: n.dest })
        : t('{name} 已保存到下载目录', { name: n.name });
      return body + skipped;
    }
    return n.error ?? t('接收失败');
  }

  /**
   * 接收一条**需要同意**的推送（未绑定设备，或已配对但没有长连接且关了「自动接收」）：
   * 设置了「每次选择位置」就先问落盘目录。
   *
   * - 目录选择框打开即设置里的下载目录（`defaultPath`），省掉一层层点；
   * - 框里取消 = **拒绝**这次接收（返回 false）—— 发送方那边一直挂着等一个决定，不能让它
   *   干等（邀请没有时钟：对方不点、我也不点，两边就都停在那儿）；调用方接着走
   *   `rejectNotice` / `chatRejectInvite` 把话带回去；
   * - 「直接保存到下载目录」那一档照旧不问，`root` 不带 → 后端落在设置里的下载目录。
   *
   * **已配对且长连接在线（或开着「自动接收」）那条路不会走到这里**：它免同意直接收，
   * 界面上连「接收」按钮都没有。
   */
  async function acceptInviteWithAsk(inviteId: string): Promise<boolean> {
    const s = getSettings();
    let root: string | null = null;
    if (s?.downloadMode === 'AskEachTime') {
      const picked = await openDialog({
        title: t('选择接收位置'),
        directory: true,
        multiple: false,
        defaultPath: s.downloadDir || undefined,
      });
      const dir = Array.isArray(picked) ? picked[0] : picked;
      if (!dir) return false;
      root = dir;
    }
    await acceptPush(inviteId, root ?? undefined);
    return true;
  }

  async function acceptNotice(n: PushNotice) {
    let ok = false;
    try {
      ok = await acceptInviteWithAsk(n.inviteId);
    } catch (e) {
      toast(String(e));
      // 接收失败（目录不可写/邀请已被取消）：这张卡已经不可能变成接收中，收掉；
      // 发送方那边会收到拒绝/失败，不会停在"等对方接收"。
      dropNotice(n.inviteId);
      return;
    }
    if (!ok) {
      await rejectNotice(n);
      return;
    }
    notices = notices.map((x) => (x.inviteId === n.inviteId ? { ...x, kind: 'receiving' } : x));
    chat.noteInviteAccepted(n.inviteId);
  }

  async function rejectNotice(n: PushNotice) {
    dropNotice(n.inviteId);
    chat.noteInviteDone(n.inviteId, 'rejected');
    try { await rejectPush(n.inviteId); } catch (e) { toast(String(e)); }
  }

  async function cancelNotice(n: PushNotice) {
    dropNotice(n.inviteId);
    try { await cancelReceive(n.inviteId); } catch (e) { toast(String(e)); }
  }

  /**
   * 会话里接收气泡右侧那颗圆环：接收中 → 暂停，已暂停 → 继续。
   *
   * 与安卓同一条命令（`set_push_receive_paused`）、同一套忙态处理：先翻界面，后端说这条
   * 已经收尾时就安静地退回"未暂停" —— 终局有自己的事件，这里再报一句只会自相矛盾。
   */
  async function toggleChatReceivePause(inviteId: string) {
    const before = chat.invitePaused(inviteId);
    const want = !before;
    chat.setInvitePaused(inviteId, want);
    try {
      const ok = await setPushReceivePaused(inviteId, want);
      if (!ok) {
        chat.setInvitePaused(inviteId, false);
        return;
      }
      if (chat.inviteReceiving(inviteId)) {
        toast(want ? t('已暂停接收') : t('已继续接收'));
      }
    } catch (e) {
      chat.setInvitePaused(inviteId, before);
      toast(String(e));
    }
  }

  /**
   * 会话里自己发出去的文件气泡右侧那颗停止：取消这条推送。
   *
   * 一对一（含群发副本躺在 1:1 里那一档）只撤**这一台**；群发 / 群聊那条气泡代表整批，
   * 走 `cancel_push_batch`（后端逐台撤、只动还在等 / 在传的）。右下角那张推送卡上的取消
   * 保留 —— 那是"整批 + 逐台"的操作台，气泡这颗是随手停掉眼前这一条，两处是同一个后端动作。
   */
  async function stopChatSend(item: ChatItem) {
    if (item.kind !== 'file') return;
    const t = chat.activeThread();
    if (!t) return;
    const peerId = t.mode === 'direct' ? t.participants[0] : '';
    const invites = chat.outgoingWaitingInvites(item, peerId);
    if (invites.length === 0) return;
    try {
      if (peerId === '' && item.batchId) {
        await cancelPushBatch(item.batchId);
        return;
      }
      for (const inviteId of invites) await cancelPush(inviteId);
    } catch (e) {
      toast(String(e));
    }
  }

  /**
   * 接受一条配对邀请：凭据在后端交换（本机铸一枚 token 放在那条挂着 HTTP 请求的响应里
   * 交给对方，同时把对方那枚存下来）——回到这里的已经是"配对完成"。
   */
  async function acceptPairNotice(n: PushNotice) {
    dropNotice(n.inviteId);
    try {
      const name = await acceptPairInvite(n.inviteId);
      toast(t('已与「{name}」配对成功（点「连接」建立长连接）', { name }));
    } catch (e) {
      toast(t('配对未完成：{error}', { error: String(e) }));
    }
  }

  /** 拒绝一条配对邀请：对端会收到明确的"对方拒绝"，本机什么都不写。 */
  async function rejectPairNotice(n: PushNotice) {
    dropNotice(n.inviteId);
    try { await rejectPairInvite(n.inviteId); } catch (e) { toast(String(e)); }
  }

  /**
   * 取消本机发出去、还挂着的配对邀请：撤回对端界面上那条通知，本机这张卡收掉。
   * 撤回失败（对端已经处理/不在网上）不是错误 —— 它那条邀请的 TTL 会兜底。
   */
  async function cancelPairWaitNotice(n: PushNotice) {
    dropNotice(n.inviteId);
    try { await cancelPairInvite(n.inviteId); } catch (e) { toast(String(e)); }
    toast(t('已取消配对邀请'));
  }

  /**
   * 接受一条长连接请求（F-16 的同意制）：本机结束对它的「断开」暂停，放行它这一次拨号。
   *
   * 链路是**对方**建起来的（请求就是它发来的），所以这里只说"等它拨进来" —— 不假装
   * 本机在连它。
   */
  async function acceptLinkNotice(n: PushNotice) {
    dropNotice(n.inviteId);
    try {
      const name = await acceptLinkRequest(n.inviteId);
      toast(t('已同意「{name}」建立长连接', { name }));
    } catch (e) {
      toast(t('同意连接失败：{error}', { error: String(e) }));
    }
  }

  /** 拒绝一条长连接请求：对端收到明确的"对方拒绝"，本机什么都不写。 */
  async function rejectLinkNotice(n: PushNotice) {
    dropNotice(n.inviteId);
    try { await rejectLinkRequest(n.inviteId); } catch (e) { toast(String(e)); }
  }

  /** 接受一条剪贴板同步申请：后端持久化同意并回执对端。 */
  async function acceptClipNotice(n: PushNotice) {
    dropNotice(n.inviteId);
    try {
      const name = await acceptClipboardSync(n.inviteId);
      toast(t('已同意「{name}」的剪贴板同步', { name: name || n.from }));
    } catch (e) {
      toast(t('接受剪贴板同步失败：{error}', { error: String(e) }));
    }
  }

  /** 拒绝一条剪贴板同步申请（对端收到明确的"对方拒绝"）。 */
  async function rejectClipNotice(n: PushNotice) {
    dropNotice(n.inviteId);
    try { await rejectClipboardSync(n.inviteId); } catch (e) { toast(String(e)); }
  }

  /**
   * 取消本机发出去、还没被处理的长连接请求：撤回对端界面上那条通知，本机这张卡收掉。
   * 撤回失败（对面已经处理/不在网上）不是错误 —— 它那条通知的 TTL 会兜底。
   */
  async function cancelLinkWaitNotice(n: PushNotice) {
    dropNotice(n.inviteId);
    try { await cancelLinkRequest(n.inviteId); } catch (e) { toast(String(e)); }
  }

  /** 配对码有效期（秒），与后端 PairStore::CODE_TTL 一致。 */
  const PAIR_TTL = 120;

  function stopPairTimer() {
    if (pairTimer) { clearInterval(pairTimer); pairTimer = null; }
  }

  /**
   * 生成本机配对码：对方把屏幕上这串数字输入到它自己的 OrbDrop 里，由它向本机
   * POST /pair 换取 token。
   *
   * 刻意不自动轮换：曾按「过期自动刷新」每 2 分钟换码，对方正照着屏幕输入时被换掉，
   * 就会报「配对码错误或已过期」。现在只倒计时，过期后由用户点「刷新配对码」。
   */
  async function issuePairCode(peerId: string, peerName: string, token = pairToken) {
    let code: string;
    try {
      code = await pairStart(peerId);
    } catch (e) {
      if (token !== pairToken) return;
      // `addAndPair` 在调用前把 busy 置真；这里必须复位，否则失败一次按钮就永久 disabled。
      if (pairState) pairState = { ...pairState, busy: false, error: String(e) };
      showConnectionHelp();
      toast(t('生成配对码失败：{error}', { error: String(e) }));
      return;
    }
    if (token !== pairToken) return;
    pairState = { peerId, peerName, code, remaining: PAIR_TTL, input: '', busy: false, error: null, ip: '', port: '' };
    startPairCountdown(peerId, token);
  }

  function startPairCountdown(peerId: string, token = pairToken) {
    stopPairTimer();
    pairTimer = setInterval(() => {
      const ps = pairState;
      if (!ps || ps.peerId !== peerId || token !== pairToken) { stopPairTimer(); return; }
      if (ps.remaining > 1) { pairState = { ...ps, remaining: ps.remaining - 1 }; return; }
      stopPairTimer();
      pairState = { ...ps, remaining: 0 };
    }, 1000);
  }

  /** 旧码过期后手动换新码（后端同一时间只保留未过期的码）。 */
  async function refreshPairCode() {
    const ps = pairState;
    if (!ps?.peerId) return;
    const token = pairToken;
    pairState = { ...ps, busy: true, error: null };
    try {
      const code = await pairStart(ps.peerId);
      if (token !== pairToken || !pairState) return;
      pairState = { ...ps, code, remaining: PAIR_TTL, busy: false };
      startPairCountdown(ps.peerId, token);
      toast(t('已换新配对码'));
    } catch (e) {
      if (token !== pairToken) return;
      if (pairState) pairState = { ...pairState, busy: false, error: String(e) };
    }
  }

  function openPair(device: PeerDevice | null) {
    const token = ++pairToken;
    if (device) {
      // 发起配对 = 发起与这一台的连接：它此刻"看得见却直连不通"时，那句话在这里说
      // （配对码由本机持有、对方拨进来，拨不动这张网就是白等）。设备行本身不带这个状态。
      const tip = unicastBlockedTip(device);
      if (tip) {
        showConnectionHelp();
        toast(tip);
      }
      void issuePairCode(device.id, deviceShortName(device), token);
      return;
    }
    // 还没选中设备：先手动添加（F-11），探测到身份后直接进入配对。
    // 端口**默认留空**：对方的监听端口可能因为占用顺延到 3891-3899，留空由后端探
    // 这一段（`manual_peer`）；预填本机自己那个端口反而更像在替用户猜。
    stopPairTimer();
    pairState = {
      peerId: null, peerName: null, code: '', remaining: 0, input: '', busy: false, error: null,
      ip: '', port: '',
    };
  }

  let pairConfirming = false;  // 本机正在用对方的码配对：收尾由 confirmPair 自己做

  function closePair() { pairToken += 1; stopPairTimer(); pairState = null; }

  /** 手动添加设备：探测对方 /pair/info 拿身份，随后进入配对。 */
  async function addAndPair() {
    const ps = pairState;
    if (!ps) return;
    const token = pairToken;
    let ip = ps.ip.trim();
    let port = ps.port.trim();
    const colon = ip.lastIndexOf(':');
    if (colon > 0) { port = ip.slice(colon + 1); ip = ip.slice(0, colon); }
    // 端口留空 = 让对方那一侧自己认领：后端从 3890 起探 10 个（S-06 的端口段）
    if (!ip) {
      pairState = { ...ps, error: t('请填写对方 IP') };
      return;
    }
    let portNum = 0;
    if (port) {
      portNum = Number(port);
      if (!Number.isInteger(portNum) || portNum < 1 || portNum > 65535) {
        pairState = { ...ps, error: t('端口要在 1-65535 之间（留空则自动扫描 3890-3899）') };
        return;
      }
    }
    pairState = { ...ps, busy: true, error: null };
    try {
      const device = await addPeer(ip, portNum);
      await loadDevices();
      toast(t('已添加设备「{name}」', { name: peerShortName(device.id, device.name) }));
      if (token !== pairToken) return;
      await issuePairCode(device.id, peerShortName(device.id, device.name), token);
    } catch (e) {
      if (token !== pairToken) return;
      if (pairState) pairState = { ...pairState, busy: false, error: String(e) };
      showConnectionHelp();
    }
  }

  /** 输入对方设备上显示的配对码完成配对：由对方验证本机、交换 token。 */
  async function confirmPair() {
    const ps = pairState;
    if (!ps?.peerId) return;
    if (!/^\d{6}$/.test(ps.input)) {
      pairState = { ...ps, error: t('请输入 6 位数字配对码') };
      return;
    }
    const token = pairToken;
    pairState = { ...ps, busy: true, error: null };
    pairConfirming = true;
    try {
      await pairConfirm(ps.peerId, ps.input);
      await loadDevices();
      hideConnectionHelp();
      if (token === pairToken) closePair();
      toast(t('已与「{name}」配对成功（点「连接」建立长连接）', { name: ps.peerName ?? t('设备') }));
    } catch (e) {
      if (token !== pairToken) return;
      if (pairState) pairState = { ...pairState, busy: false, error: String(e) };
      // 拨过去就没通的：那一台此刻"看得见却直连不通"时，这句解释比"请核对配对码"有用
      // （码很可能是对的，是这张网不让两个客户端互相说话）。
      const tip = unicastBlockedTip(deviceById(ps.peerId));
      showConnectionHelp();
      toast(tip ?? t('配对失败，请核对配对码'));
    } finally {
      pairConfirming = false;
    }
  }

  /**
   * 发起配对邀请（F-12 免配对码）：本机点一下按钮，对端在**它自己的通知里**点「接收」
   * 即可配对成功 —— 谁都不用读屏、也不用输码。
   *
   * 邀请是后端的一次 HTTP POST（`/pair/invite`），对端在等它自己的用户做决定（最长 60s）。
   * **本机这边不等在弹窗里**：弹窗当场收起，那条邀请变成右下角通知组里的一张卡
   * （与"等待对方同意"的推送卡同一个位置、同一套收尾），对端接受/拒绝/超时都落到它身上。
   */
  async function invitePair() {
    const ps = pairState;
    if (!ps?.peerId) return;
    const token = pairToken;
    pairState = { ...ps, busy: true, error: null };
    // 同一台设备再发一次：先把上一条还挂着的邀请撤回来，别让对端界面上堆两条一样的。
    for (const old of notices.filter((n) => n.kind === 'pairWait' && n.peerId === ps.peerId)) {
      dropNotice(old.inviteId);
      void cancelPairInvite(old.inviteId).catch(() => {});
    }
    let start: { inviteId: string; sas: string };
    try {
      start = await pairInvite(ps.peerId);
    } catch (e) {
      if (token !== pairToken) return;
      if (pairState) pairState = { ...pairState, busy: false, error: String(e) };
      // 邀请就是一次到对端的 POST：投不出去时，这一台是不是"看得见却直连不通"要说清楚。
      const tip = unicastBlockedTip(deviceById(ps.peerId));
      showConnectionHelp();
      if (tip) toast(tip);
      return;
    }
    const name = ps.peerName ?? t('设备');
    if (token === pairToken) closePair();
    notices = [...notices, {
      inviteId: start.inviteId,
      kind: 'pairWait',
      peerId: ps.peerId,
      from: name,
      name: '', size: 0, isDir: false, count: 1, received: 0,
      sas: start.sas,
    }];
    toast(t('已向「{name}」发起配对邀请：核对码一致后由对方点「接收」', { name }));
  }

  function copyCode() {
    const ps = pairState;
    if (!ps?.code) return;
    navigator.clipboard.writeText(ps.code).then(
      () => toast(t('已复制配对码 {code}', { code: ps.code })),
      () => toast(t('复制失败，请手动输入'))
    );
  }

  /** 设置页离开时重探一次 BC：右键菜单里的 BC 区跟着最新路径走。 */
  function closeSettings() {
    void loadBcStatus();
  }

  function hideCtx() { ctxState = null; }

  /**
   * LocalSend 设备的右键菜单要**另画一份**：它没有连接 / 配对 / 浏览这些 OrbDrop 的
   * 动作，而 `ContextMenu` 的设备那一档是按关系与链路分档的（这里不改那个组件，免得和别的
   * 改动打架）。能做的事只有三件：发文件（= 打开这条 1:1 并选文件）、改备注、从列表移除。
   */
  const lsCtxDevice = $derived(
    ctxState?.kind === 'device' && ctxState.deviceId ? deviceById(ctxState.deviceId) : undefined,
  );
  const lsCtx = $derived(lsCtxDevice?.transport === 'localsend');
  /** 设备页右键菜单的「共享权限」只给已配对的 OrbDrop 设备；折叠态卡片那一档不弹模态框。 */
  const ctxDeviceShareSettingsTarget = $derived.by(() => {
    const c = ctxState;
    if (!c || c.kind !== 'device' || c.orb || !c.deviceId) return undefined;
    const device = deviceById(c.deviceId);
    return device && device.paired && device.transport !== 'localsend' ? device : undefined;
  });

  /** LocalSend 设备菜单的「发送文件」：打开它与本机的一对一会话，再走「＋」那条推送路。 */
  function ctxLocalSendFiles() {
    const device = lsCtxDevice;
    hideCtx();
    if (!device) return;
    panelTab = 'convos';
    chat.openDeviceChat(device.id);
    requestPushMany([device]);
  }

  /** 本机共享项在磁盘上的真实位置（绝对路径 + 是不是目录）。
 *
 *  树节点传的是**共享项内**的相对路径（用 `/` 分隔，见 `TreeNode` 的 `ownPath`），共享项根
 *  那一档没有 `path`；把两者拼起来才是磁盘上的那个东西。拼法与后端一致（`/file` 也是
 *  `share_root.join(rel)`）。 */
  function localShareItem(c: CtxState): { abs: string; isDir: boolean; share: ShareItem } | null {
    if (c.kind !== 'share' || !c.shareId) return null;
    const share = getShares().find((s) => s.id === c.shareId);
    if (!share) return null;
    const rel = (c.path ?? '').replace(/\\/g, '/');
    const root = share.path.replace(/[\\/]+$/, '');
    return {
      abs: rel ? `${root}/${rel}` : share.path,
      // 根那一档看共享项自己的元数据，树节点看它自己的。
      isDir: rel ? c.isDir === true : share.isDir,
      share,
    };
  }

  /** 一个路径的所在文件夹（两种分隔符都要认）。 */
  function parentDir(path: string): string {
    const cut = Math.max(path.lastIndexOf('/'), path.lastIndexOf('\\'));
    return cut > 0 ? path.slice(0, cut) : path;
  }

  /** 「下载到本地」（本机共享项）：真的复制进下载目录，落盘名与位置都由后端给。
   *
   *  **目录项不复制**：本机目录已经在磁盘上，复制一份整棵树是另一个语义（而且 S-02 的
   *  "选位置"是文件保存框，对目录无从下手）。这里如实说明并把用户引到「打开所在文件夹」，
   *  而不是像从前那样报一句"已开始下载"却什么都不做。 */
  async function ctxDownload() {
    const c = ctxState;
    hideCtx();
    if (!c || c.kind !== 'share' || !c.shareId) return;
    const item = localShareItem(c);
    if (item?.isDir) {
      toast(t('本机目录不复制到下载目录（它已经在磁盘上）——用「打开所在文件夹」查看'));
      return;
    }
    try {
      const saved = await downloadFile(c.shareId, c.path ?? '');
      // 保存框里取消 = 不落盘：静默收场（不是失败，所以不弹提示）。
      if (!saved) return;
      toast(t('已下载到本地'));
    } catch (e) {
      toast(t('下载失败：{error}', { error: String(e) }));
    }
  }

  /** 「打开所在文件夹」：目录直接打开它自己，文件打开它所在的文件夹。
   *  走系统的默认打开方式（`open_path`），失败时报错而不是假装成功。 */
  async function ctxOpen() {
    const c = ctxState;
    hideCtx();
    const item = c ? localShareItem(c) : null;
    if (!item) return;
    const target = item.isDir ? item.abs : parentDir(item.abs);
    try {
      await openPath(target);
    } catch (e) {
      toast(t('打开失败：{error}', { error: String(e) }));
    }
  }

  /**
   * 本机共享项里的一个文件/目录：直接交给系统默认程序打开。
   *
   * 双击文件（本机页 / 树节点）与右键「打开」共用这一条；目录走同一调用，落在文件
   * 管理器里。路径由共享项根 + 树节点传下来的共享项内相对路径拼成 —— 与后端
   * `/file` 的 `share_root.join(rel)` 同一个拼法。
   */
  async function openLocalEntry(entry: { shareId: string; path?: string; isDir?: boolean }) {
    const share = getShares().find((s) => s.id === entry.shareId);
    if (!share) {
      toast(t('共享项已不存在'));
      return;
    }
    const rel = (entry.path ?? '').replace(/\\/g, '/');
    const root = share.path.replace(/[\\/]+$/, '');
    const abs = rel ? `${root}/${rel}` : share.path;
    try {
      await openPath(abs);
    } catch (e) {
      toast(t('打开失败：{error}', { error: String(e) }));
    }
  }

  /** 本机共享项右键「打开」：打开文件自己（不是所在文件夹）。 */
  function ctxOpenLocalEntry() {
    const c = ctxState;
    hideCtx();
    if (!c || c.kind !== 'share' || !c.shareId) return;
    void openLocalEntry({ shareId: c.shareId, path: c.path, isDir: c.isDir });
  }

  /**
   * 打开一项对端文件/目录（右键「打开」与双击共用同一条路）。
   *
   * Windows 是 CFAPI 占位符（起开几乎零成本，目标读哪段才拉哪段）；macOS/Android 会先
   * 暂存整份（Android 有 `browse://download` 进度，macOS 暂存期间只有"正在准备"提示）。
   * 打开的是本地副本；保存后由 `mirror::auto` 在元数据稳定 2s 后自动写回；只有自动写回
   * 因冲突停住时，才需要右键「强制写回」。
   */
  async function openPeerEntry(entry: { peerId: string; shareId: string; path: string; name?: string; isDir?: boolean }) {
    try {
      toast(t('正在准备「{name}」…', { name: entry.name ?? '' }));
      const local = await openPeerFile(entry.peerId, entry.shareId, entry.path, entry.name, entry.isDir);
      await openPath(local);
      toast(
        !entry.isDir
          ? t('已打开（本地副本）。保存后会自动写回；冲突时可右键强制覆盖。')
          : t('已打开（本地副本）。'),
      );
    } catch (e) {
      toast(t('打开失败：{error}', { error: String(e) }));
    }
  }

  /** 设备页右键「打开」。 */
  function ctxPeerOpen() {
    const c = ctxState;
    hideCtx();
    if (!c || c.kind !== 'peer' || !c.peerId || !c.shareId) return;
    void openPeerEntry({ peerId: c.peerId, shareId: c.shareId, path: c.path ?? '', name: c.name, isDir: c.isDir });
  }

  // ── 收件目录右键（本机已下载副本）────────────────────────────────────────
  // 删除是真正删盘上的文件/文件夹，不是移出列表；确认框由调用方（ctxInboxDelete）给。
  function inboxParentDir(path: string): string {
    const sep = Math.max(path.lastIndexOf('\\'), path.lastIndexOf('/'));
    if (sep < 0) return path;
    if (sep === 0) return path.slice(0, 1);
    if (/^[A-Za-z]:[\\/]$/.test(path.slice(0, sep + 1))) return path.slice(0, 3);
    return path.slice(0, sep);
  }

  async function ctxInboxOpen(): Promise<void> {
    const c = ctxState;
    hideCtx();
    if (!c || c.kind !== 'inbox' || !c.path) return;
    try {
      await openPath(c.path, c.name);
    } catch (e) {
      toast(t('打开失败：{error}', { error: String(e) }));
    }
  }

  async function ctxInboxOpenFolder(): Promise<void> {
    const c = ctxState;
    hideCtx();
    if (!c || c.kind !== 'inbox' || !c.path) return;
    try {
      await openPath(inboxParentDir(c.path));
    } catch (e) {
      toast(t('打开失败：{error}', { error: String(e) }));
    }
  }

  async function ctxInboxCopy(): Promise<void> {
    const c = ctxState;
    hideCtx();
    if (!c || c.kind !== 'inbox' || !c.path) return;
    try {
      await navigator.clipboard.writeText(c.path);
      toast(t('已复制路径'));
    } catch (e) {
      toast(t('复制失败：{error}', { error: String(e) }));
    }
  }

  async function ctxInboxDelete(): Promise<void> {
    const c = ctxState;
    hideCtx();
    if (!c || c.kind !== 'inbox' || !c.path) return;
    const isDir = c.isDir === true;
    const name = c.name ?? c.path.split(/[\\/]/).pop() ?? c.path;
    const ok = await askInApp({
      title: isDir ? t('删除文件夹') : t('删除文件'),
      message: isDir
        ? t('将从本机磁盘上删除文件夹「{name}」及其全部内容。不会进入回收站，且无法恢复。', { name })
        : t('将从本机磁盘上删除「{name}」。不会进入回收站，且无法恢复。', { name }),
      confirmLabel: t('删除'),
      cancelLabel: t('取消'),
      danger: true,
    });
    if (!ok) return;
    try {
      await deleteInboxEntry(c.path);
      toast(t('已删除「{name}」', { name }));
      panelRefresh += 1;
    } catch (e) {
      toast(t('删除失败：{error}', { error: String(e) }));
    }
  }

  /**
   * 设备页右键「打开所在文件夹」：打开**本机工作副本**所在的目录。
   *
   * 已经打开/登记过的文件直接用它所在的目录；没有登记时才触发一次 place（Windows 是
   * CFAPI 占位符，几乎零成本；macOS/Android 暂存整份，与「打开」同一代价）。本机目录
   * 项不走这条 —— 它们的「打开」就是进目录本身。
   */
  async function ctxPeerOpenFolder() {
    const c = ctxState;
    hideCtx();
    if (!c || c.kind !== 'peer' || !c.peerId || !c.shareId || c.isDir) return;
    try {
      toast(t('正在准备「{name}」…', { name: c.name ?? '' }));
      const dir = await openPeerFolder(c.peerId, c.shareId, c.path ?? '', c.name);
      await openPath(dir);
    } catch (e) {
      toast(t('打开失败：{error}', { error: String(e) }));
    }
  }

  /**
   * 设备页右键「强制写回」：自动写回在冲突时停住，用户明确用本地副本覆盖对端。
   *
   * 跳过"对端在打开后变过"的核对，仍走同一条上传链路并等待这一批传完才报「已写回」；
   * 上传进度/成败在会话通知区那张批次卡里。
   */
  async function ctxPeerForceWriteback() {
    const c = ctxState;
    hideCtx();
    if (!c || c.kind !== 'peer' || !c.peerId || !c.shareId || c.isDir) return;
    if (c.writeAllowed === false) {
      toast(t('共享项为只读，已关闭写回'));
      return;
    }
    const path = c.path ?? '';
    const name = c.name ?? t('文件');
    try {
      toast(t('正在写回「{name}」…（进度见通知卡）', { name }));
      await writebackPeerFile(c.peerId, c.shareId, path, c.shareName, true);
      toast(t('已写回「{name}」', { name }));
    } catch (e) {
      toast(t('写回失败：{error}', { error: String(e) }));
    }
  }

  /** 本机共享项根右键「回收站…」：打开该共享项的回收站弹窗。 */
  function ctxOpenShareTrash() {
    const c = ctxState;
    hideCtx();
    if (!c || c.kind !== 'share' || c.path) return;
    const share = getShares().find((s) => s.id === c.shareId);
    trashDialog = {
      shareId: c.shareId ?? null,
      shareName: share?.name ?? c.name ?? null,
      relPath: null,
    };
  }

  /** 本机共享树内文件/文件夹右键「历史版本…」：打开同一弹窗并只筛该 relPath。 */
  function ctxOpenShareVersions() {
    const c = ctxState;
    hideCtx();
    if (!c || c.kind !== 'share' || !c.path) return;
    const share = getShares().find((s) => s.id === c.shareId);
    trashDialog = {
      shareId: c.shareId ?? null,
      shareName: share?.name ?? c.shareName ?? null,
      relPath: c.path,
    };
  }

  /** 关闭更新记录弹窗；推进序号让正在飞的 `share_update_history` 响应作废，不再把弹窗撑开。 */
  function closeHistory(): void {
    historySeq += 1;
    historyPanel = null;
  }

  /** 共享项（本机/对端）文件或目录：打开更新记录。 */
  async function ctxShareHistory() {
    const c = ctxState;
    hideCtx();
    if (!c || !c.shareId) return;
    const path = c.path ?? '';
    const isDir = c.isDir ?? path === '';
    const peerId = c.kind === 'peer' ? (c.peerId ?? null) : null;
    const title = c.name ?? c.shareName ?? t('共享项');
    const panel: HistoryPanel = {
      open: true,
      loading: true,
      error: null,
      title,
      path,
      isDir,
      entries: [],
      peerId,
      shareId: c.shareId,
      parent: null,
    };
    historyPanel = panel;
    await refreshHistory(panel);
  }

  async function refreshHistory(panel: HistoryPanel) {
    const seq = ++historySeq;
    try {
      const entries = await shareUpdateHistory(
        panel.peerId,
        panel.shareId,
        panel.path,
        panel.isDir,
      );
      if (seq === historySeq && historyPanel) {
        historyPanel = { ...historyPanel, loading: false, error: null, entries };
      }
    } catch (e) {
      if (seq === historySeq && historyPanel) {
        historyPanel = { ...historyPanel, loading: false, error: String(e) };
      }
    }
  }

  async function openHistoryFile(path: string, name: string) {
    const current = historyPanel;
    if (!current) return;
    const parent = current.isDir
      ? { path: current.path, title: current.title }
      : current.parent;
    const next: HistoryPanel = {
      ...current,
      loading: true,
      error: null,
      title: name,
      path,
      isDir: false,
      entries: [],
      parent,
    };
    historyPanel = next;
    await refreshHistory(next);
  }

  async function backHistoryDir() {
    const current = historyPanel;
    if (!current?.parent) return;
    const next: HistoryPanel = {
      ...current,
      loading: true,
      error: null,
      title: current.parent.title,
      path: current.parent.path,
      isDir: true,
      entries: [],
      parent: null,
    };
    historyPanel = next;
    await refreshHistory(next);
  }

  /**
   * 设备页目录右键「上传到此文件夹…」：目标写死在这一项上，用户只挑本机文件/目录。
   *
   * 共享项名字只在**最外层**那一行取得到（`c.path === ''` 时 `c.name` 就是它）；
   * 钻进去之后的树节点只有相对路径，标题就用那一段路径 —— 上传目标本身不受影响。
   */
  function ctxPeerUpload() {
    const c = ctxState;
    hideCtx();
    if (!c || c.kind !== 'peer' || !c.peerId || !c.shareId || !c.isDir) return;
    if (c.writeAllowed === false) {
      toast(t('共享项为只读，已关闭写回'));
      return;
    }
    requestUploadToShare(c.peerId, c.shareId, c.path ?? '', c.shareName || (c.path ? '' : (c.name ?? '')));
  }

  /** 对端文件下载：走后端命令（token 取凭据库、落盘按下载目录设置都在 Rust 侧）。
   *
   *  下载前先把列表里已经知道的大小登记给进度 store（`browse://download` 只报已收字节）：
   *  那一行的背景底色就会按 `received / total` 从文件图标推进到大小文字右端。 */
  async function ctxPeerDownload() {
    const c = ctxState;
    hideCtx();
    if (c?.kind !== 'peer' || !c.peerId || !c.shareId) return;
    const path = c.path ?? '';
    preparePeerDownload(c.peerId, c.shareId, path, c.size ?? 0);
    try {
      const saved = await downloadFromPeer(c.peerId, c.shareId, path, c.name);
      // 保存框里取消 = 不落盘（与「本机共享项下载」同一个口径）。
      if (!saved) {
        cancelPeerDownload(c.peerId, c.shareId, path);
        return;
      }
      finishPeerDownload(c.peerId, c.shareId, path);
      toast(t('已下载到本地'));
    } catch (e) {
      toast(t('下载失败：{error}', { error: String(e) }));
    }
  }

  /** 当前右键的共享项是不是开着广播（决定菜单里给不给「复制下载链接」）。
   *  与后端 `/s/<id>` 的 gate 同一个字段；关掉开关后链接本身也立刻 404。 */
  const ctxShareBroadcastOn = $derived.by(() => {
    const c = ctxState;
    if (!c || c.kind !== 'share' || !c.shareId) return false;
    // 没有内网地址时复制出来也到不了别的设备（后端同样会拒绝）：菜单里先不给这一项。
    if (!localAddrs.primary) return false;
    // 免配对链接只在「所有设备」模式提供：指定设备模式链接不认设备，会绕过范围。
    return getShares().some(
      (s) => s.id === c.shareId && s.broadcastEnabled && !isShareScoped(s),
    );
  });

  /** 当前右键的是本机共享项根（不是树里的子项）：广播开关只属于根。 */
  const ctxShareRoot = $derived.by(() => {
    const c = ctxState;
    if (!c || c.kind !== 'share' || !c.shareId || (c.path ?? '') !== '') return undefined;
    return getShares().find((s) => s.id === c.shareId);
  });

  /** 当前右键的本机共享项根在列表里的下标（-1 = 不是根 / 已不在列表）；菜单上下移用。 */
  const ctxShareIndex = $derived.by(() => {
    const c = ctxState;
    if (!c || c.kind !== 'share' || !c.shareId || (c.path ?? '') !== '') return -1;
    return getShares().findIndex((s) => s.id === c.shareId);
  });
  const ctxShareCanMoveUp = $derived(ctxShareIndex > 0);
  const ctxShareCanMoveDown = $derived(ctxShareIndex >= 0 && ctxShareIndex < getShares().length - 1);

  /** 打开「共享设置」弹窗（共享项根右键 / 行上的范围徽标）：范围与每台设备的权限都在里面改。 */
  function ctxOpenShareSettings() {
    const c = ctxState;
    hideCtx();
    if (!c?.shareId) return;
    deviceShareSettingsPeerId = null;
    shareSettingsId = c.shareId;
  }

  /** 打开「共享权限」弹窗（设备页右键已配对的 OrbDrop 设备）：这台设备能看哪些本机共享项。 */
  function ctxOpenDeviceShareSettings() {
    const c = ctxState;
    hideCtx();
    if (!c?.deviceId) return;
    const device = deviceById(c.deviceId);
    if (!device || !device.paired || device.transport === 'localsend') return;
    shareSettingsId = null;
    deviceShareSettingsPeerId = device.id;
  }

  /** 本机共享项根右键「重命名…」：与移动端 `RenameShareSheet` 同一语义，只改显示名。 */
  function ctxRenameShare() {
    const c = ctxState;
    hideCtx();
    if (!c?.shareId || (c.path ?? '') !== '') return;
    const share = getShares().find((s) => s.id === c.shareId);
    if (!share) return;
    renameShareState = { id: share.id, rawName: share.name, value: share.name, busy: false, error: null };
  }

  function closeRenameShare() {
    renameShareState = null;
  }

  async function saveRenameShare() {
    const rs = renameShareState;
    if (!rs || rs.busy) return;
    const name = rs.value.trim();
    if (!name) {
      renameShareState = { ...rs, error: t('名称不能为空') };
      return;
    }
    const current = getShares().find((s) => s.id === rs.id);
    if (current && current.name === name) {
      closeRenameShare();
      return;
    }
    renameShareState = { ...rs, busy: true, error: null };
    try {
      await renameShare(rs.id, name);
      closeRenameShare();
      toast(t('已重命名共享项'));
    } catch (e) {
      renameShareState = { ...rs, busy: false, error: t('重命名共享项失败：{error}', { error: String(e) }) };
    }
  }

  /** 本机共享项根的广播开关：行内开关的键盘/菜单入口，行为与 `LocalTab` 的开关一致。 */
  async function ctxToggleBroadcast() {
    const c = ctxState;
    hideCtx();
    if (!c?.shareId) return;
    const share = getShares().find((s) => s.id === c.shareId);
    if (!share) return;
    if (shareUnavailable(share)) {
      toast(shareUnavailableHint(share));
      return;
    }
    const next = !share.broadcastEnabled;
    try {
      await toggleBroadcast(share.id, next);
      const updated = getShares().find((s) => s.id === share.id) ?? share;
      const recipients = shareBroadcastRecipients(updated, getDevices()).map(deviceShortName);
      toast(next
        ? (recipients.length > 0
          ? t('已开启广播 · 自动广播至 {names}', { names: recipients.join(t('、')) })
          : isShareScoped(updated) && getDevices().some((d) => d.connected)
            ? t('已开启广播 · 范围内没有处于长连接的设备')
            : t('已开启广播'))
        : t('已停止广播该共享项'));
    } catch (e) {
      toast(t('操作失败：{error}', { error: String(e) }));
    }
  }

  /** 「复制共享路径」：真的写剪贴板（从前只弹一句"已复制"，粘出来还是旧内容）。
   *  复制的是这项在磁盘上的**绝对路径** —— 拿它喂脚本/工具链才有用。 */
  async function ctxCopy() {
    const c = ctxState;
    hideCtx();
    const item = c ? localShareItem(c) : null;
    if (!item) return;
    try {
      await navigator.clipboard.writeText(item.abs);
      toast(t('已复制共享路径'));
    } catch (e) {
      toast(t('复制失败：{error}', { error: String(e) }));
    }
  }

  /** 「复制下载链接」：后端拼 `http://<内网IP>:<端口>/s/<shareId>?path=...`，另一台设备的
   *  浏览器打开就能下；目录由后端边遍历边压成 ZIP。只有开播的共享项才有这一项（见
   *  `ctxShareBroadcastOn`），后端也会再核一次 —— 开关刚被关掉时这里会收到明确错误。 */
  async function ctxCopyUrl() {
    const c = ctxState;
    hideCtx();
    if (!c?.shareId) return;
    const item = localShareItem(c);
    try {
      const url = await shareDownloadUrl(
        c.shareId,
        (c.path ?? '').replace(/\\/g, '/'),
        c.name ?? item?.share.name ?? '',
        item?.isDir === true,
      );
      await navigator.clipboard.writeText(url);
      toast(item?.isDir
        ? t('已复制下载链接（目录将打包为 ZIP）')
        : t('已复制下载链接'));
    } catch (e) {
      toast(t('复制下载链接失败：{error}', { error: String(e) }));
    }
  }

  async function ctxRemove() {
    const c = ctxState;
    if (c?.kind === 'share' && c.shareId) {
      await removeShare(c.shareId);
      toast(t('已移除共享项'));
    }
    hideCtx();
  }

  /** 本机共享项根的「上移 / 下移」：与拖动手柄共用同一个重排命令（delta = -1 / +1）。 */
  async function ctxMoveShare(delta: number) {
    const c = ctxState;
    hideCtx();
    if (!c || c.kind !== 'share' || !c.shareId || c.path) return;
    const list = getShares();
    const index = list.findIndex((s) => s.id === c.shareId);
    const target = index + delta;
    if (index < 0 || target < 0 || target >= list.length) return;
    const ids = list.map((s) => s.id);
    [ids[index], ids[target]] = [ids[target], ids[index]];
    try {
      await reorderShares(ids);
    } catch (e) {
      toast(t('操作失败：{error}', { error: String(e) }));
    }
  }

  /**
   * 共享项（本机/对端）文件或目录右键「删除文件 / 删除文件夹」：确认后真的删掉这一份。
   *
   * 本机走 `delete_share_entry`（直接删磁盘 + 记更新记录）；对端走 `delete_peer_entry`
   * （对端带 token 的 `DELETE /entry`，由共享项设备删除并记入它的更新记录）。
   * 目录递归删除（确认框写明"及其全部内容"）；共享项根（path 为空）不给 —— 那是
   * 「移除共享项」与用户源文件之间的事。
   *
   * 删除成功后派 `od:entry-deleted`：本机页/设备页各自就地刷新那一棵树，不等 watcher
   * 的 300ms 防抖与 WS 回传。
   */
  async function ctxDeleteEntry() {
    const c = ctxState;
    if (!c || (c.kind !== 'share' && c.kind !== 'peer') || !c.shareId || !c.path) return;
    if (c.kind === 'peer' && c.writeAllowed === false) {
      hideCtx();
      toast(t('共享项为只读，已关闭写回'));
      return;
    }
    if (c.orb === true) {
      // 折叠卡片（236×162）上也能删：确认框是应用内的，得先把面板展开才有地方画。
      // `expand()` 自己会清掉这份菜单；展开失败时它已经 toast 过，直接放弃这次删除，
      // 别把对话框硬塞进折叠窗口。
      await expand();
      if (!expanded) return;
    } else {
      hideCtx();
    }
    const peerId = c.kind === 'peer' ? c.peerId : null;
    if (c.kind === 'peer' && !peerId) return;
    const isDir = c.isDir === true;
    const name = c.name ?? c.path.split('/').pop() ?? c.path;
    const title = peerId
      ? (isDir ? t('删除对端文件夹') : t('删除对端文件'))
      : (isDir ? t('删除本机文件夹') : t('删除本机文件'));
    // 本机删除前探测会不会留快照：超过回收站上限时在确认框里提前提示。
    let probe: Awaited<ReturnType<typeof probeShareTrash>> | null = null;
    if (!peerId) {
      try {
        probe = await probeShareTrash(c.shareId, c.path);
      } catch {
        probe = null;
      }
    }
    let message = peerId
      ? (isDir
          ? t('将从对方设备的共享目录中删除文件夹「{name}」及其全部内容，无法恢复。', { name })
          : t('将从对方设备的共享目录中删除「{name}」，无法恢复。', { name }))
      : (isDir
          ? t('将从本机磁盘上删除文件夹「{name}」及其全部内容，无法恢复。', { name })
          : t('将从本机磁盘上删除「{name}」，无法恢复。', { name }));
    if (!peerId) {
      if (probe?.enabled && probe.exists && !probe.fits) {
        message = isDir
          ? t('将从本机磁盘上删除文件夹「{name}」及其全部内容。文件夹超过回收站上限，不会保留快照。', { name })
          : t('将从本机磁盘上删除「{name}」。文件超过回收站上限，不会保留快照。', { name });
      } else if (probe?.willSnapshot) {
        message = isDir
          ? t('将从本机磁盘上删除文件夹「{name}」及其全部内容；删除前会在共享项回收站保留一份快照，可在本机恢复。', { name })
          : t('将从本机磁盘上删除「{name}」；删除前会在共享项回收站保留一份快照，可在本机恢复。', { name });
      }
    }
    const ok = await askInApp({
      title,
      message,
      confirmLabel: t('删除'),
      cancelLabel: t('取消'),
      danger: true,
    });
    if (!ok) return;
    try {
      if (peerId) await deletePeerEntry(peerId, c.shareId, c.path);
      else await deleteShareEntry(c.shareId, c.path);
      toast(t('已删除「{name}」', { name }));
      document.dispatchEvent(new CustomEvent('od:entry-deleted', {
        detail: { kind: c.kind, peerId, shareId: c.shareId, path: c.path, name },
      }));
    } catch (e) {
      toast(t('删除失败：{error}', { error: String(e) }));
    }
  }

  async function ctxConnect() {
    const deviceId = ctxState?.deviceId;
    hideCtx();
    if (!deviceId) return;
    try {
      const outcome = await connectPeer(deviceId);
      // 与行内那颗「连接」同一句话（`DeviceTab.setLink`）：先看这一台此刻通不通，再看
      // 这一次是"在等对方同意"还是"本机直接拨号"。
      const tip = unicastBlockedTip(deviceById(deviceId));
      // 名字走 `deviceNameOf`（设备行 → 会话记录 → id）：设备行还顶着占位名（= 设备 id）时
      // 用它记录里那个真名，别把一串 deviceid 塞进 toast。
      const name = chat.deviceNameOf(deviceId);
      if (outcome.kind === 'asked') {
        hideConnectionHelp();
        toast(t('已把连接请求发给「{name}」：等它在自己的通知里点「接受」', { name }));
      } else {
        if (tip) showConnectionHelp();
        else hideConnectionHelp();
        toast(tip ?? t('正在建立长连接，拖入文件将自动广播'));
      }
    } catch (e) {
      showConnectionHelp();
      toast(t('建立长连接失败：{error}', { error: String(e) }));
    }
  }

  async function ctxDisconnect() {
    const deviceId = ctxState?.deviceId;
    hideCtx();
    if (!deviceId) return;
    try {
      await disconnectPeer(deviceId);
      toast(t('已断开长连接'));
    } catch (e) {
      toast(t('断开失败：{error}', { error: String(e) }));
    }
  }

  /** 解除配对：本机动作，**不需要对端在线**（后端只尽力通知它一声）。
   * 设备行不立刻消失：对端还在网上就继续以「未绑定」列出；它离线时这一行本来就不会显示。
   * 会清掉两侧保存的 token，误触代价高且无法撤销 —— 与移动端 `store.unpair` 同一套确认文案。 */
  async function unpairDevice(deviceId: string) {
    const device = deviceById(deviceId);
    const name = device ? deviceShortName(device) : t('设备');
    const ok = await askInApp({
      title: t('解除配对'),
      message: t('解除与「{name}」的配对？对端将不再认得本机，需要重新配对。', { name }),
      confirmLabel: t('解除配对'),
      cancelLabel: t('取消'),
      danger: true,
    });
    if (!ok) return;
    try {
      await removePeer(deviceId);
      // 关系没了：这台对本机可见的共享项缓存一起清 —— 留着的话，`states` 会随配对记录一直累积
      // （按 peer id 存），且它下次上线/重新配对时界面会先显示一份已经不成立的清单。
      forgetPeerShares(deviceId);
      toast(t('已解除配对（对方在线时会继续显示为「未配对」）'));
    } catch (e) {
      toast(t('解除配对失败：{error}', { error: String(e) }));
    }
  }

  async function ctxUnpair() {
    const deviceId = ctxState?.deviceId;
    hideCtx();
    if (!deviceId) return;
    await unpairDevice(deviceId);
  }

  /** 右键「拉黑设备」：解除配对、撤销凭据并写进持久化拒绝名单；可在设置里解除。 */
  async function ctxBlockDevice() {
    const deviceId = ctxState?.deviceId;
    const device = deviceId ? deviceById(deviceId) : undefined;
    const name = device ? deviceShortName(device) : (ctxState?.name ?? t('设备'));
    hideCtx();
    if (!deviceId) return;
    const ok = await askInApp({
      title: t('拉黑设备'),
      message: t('拉黑「{name}」？会解除配对、撤销本机凭据并断开连接；之后拒绝它的发现、配对、连接、消息与文件请求。可在「设置 → 已拉黑设备」里解除。', { name }),
      confirmLabel: t('拉黑'),
      cancelLabel: t('取消'),
      danger: true,
    });
    if (!ok) return;
    try {
      await blockDevice(deviceId);
      forgetPeerShares(deviceId);
      toast(t('已拉黑「{name}」', { name }));
    } catch (e) {
      toast(t('拉黑失败：{error}', { error: String(e) }));
    }
  }

  /** 右键「忘记设备」：只清本机记录（未配对行才有这一项；已配对的走「解除配对」）。
   *  地址簿里的观察记忆、备注与观察指纹一起清 —— 否则下一次 mDNS 又把它带回来，
   *  用户会以为"忘记"没生效。 */
  async function ctxForget() {
    const deviceId = ctxState?.deviceId;
    const name = ctxState?.name ?? t('设备');
    hideCtx();
    if (!deviceId) return;
    try {
      await forgetPeer(deviceId);
      toast(t('已忘记「{name}」（仅本机记录）', { name }));
    } catch (e) {
      toast(t('忘记设备失败：{error}', { error: String(e) }));
    }
  }

  /** 右键「重新配对」：token 已失效，走一遍配对流程换新 token（与行内「配对」同一个入口）。 */
  function ctxPair() {
    const deviceId = ctxState?.deviceId;
    hideCtx();
    const device = deviceId ? deviceById(deviceId) : undefined;
    if (device) openPair(device);
  }

  /** 放入左侧比较位（槽只有一个：放进去就是覆盖原有的那一项）。 */
  async function ctxBcPlaceLeft() {
    const c = ctxState;
    hideCtx();
    const target = c ? ctxBcTarget(c) : null;
    if (!target) {
      toast(t('这项没有可比较的共享路径'));
      return;
    }
    try {
      await setLeft(target);
      toast(t('已放入左侧比较位'));
    } catch (e) {
      toast(t('设置左侧比较位失败：{error}', { error: String(e) }));
    }
  }

  /** 与左侧比对：左边是槽里那一项（可能是资源管理器里放的），右边是这一项。 */
  async function ctxBcCompare() {
    const c = ctxState;
    hideCtx();
    const target = c ? ctxBcTarget(c) : null;
    if (!target) {
      toast(t('这项没有可比较的共享路径'));
      return;
    }
    const slot = getBcStatus().left;
    if (!slot) {
      toast(t('左侧比较位是空的：先「添加到左侧比较位」'));
      return;
    }
    try {
      await compareWithLeft(target);
      toast(t('已在 BeyondCompare 中打开比较'));
    } catch (e) {
      toast(t('BeyondCompare 启动失败：{error}', { error: String(e) }));
    }
  }

  onMount(() => {
    // 底栏那格版本号要靠这份状态（与设置里「当前版本」同一个源）；订阅是幂等的，
    // 设置面板挂载时也会叫一次 —— 谁先叫都行，但不能只靠它：面板收着时底栏照样要显示。
    void upd.watchUpdate();
    // Windows 防火墙状态（N-06）：取一次决定要不要弹首次运行授权框；非 Windows 返回不支持。
    void fw.refreshFirewallStatus();
    // 设置只拉一次：形态（折叠态尺寸）与其余初始化都等这一份。
    const settingsReady = loadSettings();
    // 语言配置优先于 localStorage 的上一份（首帧已按后者渲染，这里只是对齐）。
    void settingsReady.then(() => {
      const persisted = getSettings();
      if (persisted) adoptLanguagePreference(persisted.language);
    });
    // 折叠态窗口 = 悬浮球/悬浮框 + 四周余量：尺寸在这里归位，**位置**由后端在首帧之前按上次的
    // 落位写好（lib.rs `place_orb_on_startup`）—— 等界面起来再挪会看到球从屏幕中央跳过去。
    // 尺寸也归一次位：形态（设置）决定它，而后端只知道落盘的形态、不知道卡片被 IP 撑宽后的宽度。
    // 位置复原之后还得按同一个矩形重算落位：上次是贴边收起的话，球要滑到被窗口裁掉
    // 的那一位、热区跟着贴边，否则球会以「未贴边」的样子完整站在屏幕边上（而窗口已经贴住
    // 边缘，看上去像被谁挪出来了一截）。这正是 `settleDrag` 对落位矩形做的事，直接复用。
    void (async () => {
      try {
        await settingsReady;   // 形态在设置里：先拿到它再定折叠态尺寸
        sizedShape = orbShape; // 尺寸这一趟就归到位了：别让改尺寸那个 `$effect` 再跑一趟清掉落位
        await appWindow.setSize(new LogicalSize(layout.size.w, layout.size.h));
        await settleDrag();
      } catch (e) {
        console.error('复原悬浮球落位失败:', e);
      }
    })();

    // Init data + server
    void (async () => {
      try {
        await Promise.all([settingsReady, loadDevices(), loadBcStatus(), loadPlatform()]);
        // 发送侧那张卡的**初值**：重启后恢复出来的批次只会躺在后端，`push://batch` 是"变化"
        // 不是初值 —— 不拉这一次，用户会看到"没传完的推送不见了"（见 `push_batches`）。
        //
        // **只补还在路上的**：已结算的批次不会再有任何事件来收它（前端也没有第二处清理），
        // 拉进来就是一张既无「取消」也无「知道了」的僵尸卡 —— 宁可没有通知，也不留一张
        // 点不掉的。拉取期间已经由事件推进/收掉的，以事件那份为准（按 batchId 只补缺）。
        try {
          const fetched = await pushBatchesApi();
          const known = new Set(pushBatches.map((b) => b.batchId));
          pushBatches = [
            ...pushBatches,
            ...fetched.filter(
              (b) =>
                b.waiting > 0 &&
                !b.dest?.silent &&
                !known.has(b.batchId) &&
                !closedBatches.has(b.batchId),
            ),
          ];
        } catch (e) {
          console.error('读取推送批次失败:', e);
        }
        // 状态框的初始值跟着落盘的设置走（上次退出时是「离线」就还是「离线」）。
        noteLocalOnline(getSettings()?.online ?? true);
        const port = await getActualPort();
        if (port === 0) {
          const p = await startHttpServer();
          setServerPort(p);
        } else {
          setServerPort(port);
        }
        await loadShares();
        // 左下角「端口 · 本机 IP」：启动时取一次，之后只在**网卡真的变了**的时候
        // 由 `local://addresses` 叫一次（见下面的监听）。
        await refreshLocalAddrs();
      } catch (e) { console.error('Init failed:', e); }
    })();

    // Tauri drag-drop
    const unlisten = appWindow.onDragDropEvent((event) => {
      if (event.payload.type === 'over' || event.payload.type === 'enter') {
        dragging = true;
        // 预告：落点是不是会话浮层（一眼看出松手会发生什么，见 `dropInConvo`）。
        convoDropHot = dropInConvo(event.payload.position);
        const dropTarget = dropUploadTarget(event.payload.position);
        mainDropHot =
          expanded &&
          !chat.activeThread() &&
          !convoDropHot &&
          dropInPanel(event.payload.position) &&
          !dropTarget;
      } else if (event.payload.type === 'leave') {
        dragging = false;
        convoDropHot = false;
        mainDropHot = false;
      } else if (event.payload.type === 'drop') {
        dragging = false;
        convoDropHot = false;
        mainDropHot = false;
        const paths = event.payload.paths;
        if (paths.length === 0) return;
        // 落点在**开着的那条会话**上 = 往这条会话推（F-111，与「＋」同一条路）；
        // 落点在**对端目录**上 = 直接上传到那个共享项目录；其余落点照旧登记成共享项（F-20）。
        // 现判坐标：这一次落点的位置只有 `drop` 自己知道。
        const target = dropUploadTarget(event.payload.position);
        if (dropInConvo(event.payload.position)) void sendDroppedToConvo(paths);
        else if (target?.isDir) void uploadDropped(paths, target);
        else if (target) toast(t('只能上传到文件夹'));
        else void addShares(paths);
      }
    });

    // 拖动结束 → 判定吸附。OS 拖动期间 move 事件成串到达（且可能在拖动循环结束后才处理），
    // 所以停手 DOCK_SETTLE_MS 之后才算一次，避免每帧都发 SetWindowPos。
    let moveTimer: ReturnType<typeof setTimeout> | null = null;
    const unMoved = appWindow.onMoved(() => {
      if (moveTimer) clearTimeout(moveTimer);
      moveTimer = setTimeout(() => { moveTimer = null; void settleDrag(); }, DOCK_SETTLE_MS);
    });

    // 看门狗（Rust）救回窗口之后要界面跟着重排几何：它管的是"窗口被系统藏起来 / 被最小化 /
    // 落在所有显示器之外 / 显示器拓扑或缩放变了"—— 这几件事前端一件都收不到通知
    // （它只在动手那一刻现读 `scaleFactor`），见 `recoverGeometry`。
    const unRecover = listen('orb://recover', () => { void recoverGeometry(); });

    // ── 推送事件：发送侧一张进度卡，接收侧一串通知（面板右下角的气泡组）──────
    // 邀请：接收方收到别人的推送 → 挂一条通知（悬浮球左上角的数字 +1）。
    // **不主动弹面板**：人来点，球上那个黄色数字就是"有事等你"的信号。
    // 需要同意的邀请带「接收/拒绝」按钮；`auto`（已配对 + 长连接在线，或已配对 + 开着
    // 自动接收）的已经直接开收、只显示进度。
    const unPushInvite = listen<PushInvite>('push://invite', (ev) => {
      const inv = ev.payload;
      notices = [...notices, {
        inviteId: inv.inviteId,
        kind: inv.auto ? 'receiving' : 'invite',
        peerId: inv.sender.id,
        from: peerShortName(inv.sender.id, inv.sender.name),
        name: inv.name,
        size: inv.size,
        isDir: inv.isDir,
        count: inv.count ?? 1,
        received: 0,
        // LocalSend 发来的文件必须问用户收不收（文本消息由后端直接落进会话，不会走到这里）。
        transport: inv.transport,
        // 上传到共享项：目标固定（不能改）；长连接在线时后端已经自动收下（同名覆盖）。
        upload: inv.dest,
      }];
      // 会话里也落一张卡（同一件事的另一处呈现：右下角是"顺带看一眼"，会话是"跟这台设备的往来"）。
      chat.noteInboundInvite(inv);
    });

    // 一批推送的快照：**发送侧卡片唯一的数据来源**（创建、每台进度、成功/失败/取消）。
    // 单台推送也是一批（只有一条目标）—— 所以这里同时要负责"单台那套收尾方式"（toast +
    // 自动/立刻收掉，与以前一模一样）和"多台的收尾方式"（全成自动收；有失败就粘住等确认）。
    const unPushBatch = listen<PushBatch>('push://batch', (ev) => {
      const b = ev.payload;
      // 自动写回是后台同步：发送侧不建卡、不进通知组。失败/冲突由 `writeback://auto` 报。
      if (b.dest?.silent) return;
      // 已经收掉的卡不许复活：迟到的快照（对账补账 / late_success 纠正 / 初值拉取晚到）
      // 只说明后端那一份，界面这张已经按用户的动作（或自动收尾）走掉了。
      if (closedBatches.has(b.batchId)) return;
      pushBatches = pushBatches.some((x) => x.batchId === b.batchId)
        ? pushBatches.map((x) => (x.batchId === b.batchId ? b : x))
        : [...pushBatches, b];
      // 会话里那几条文件消息的进度与成败，抄的就是这张快照（唯一的进度来源）。
      chat.noteBatch(b);

      // **所有**终态都在这里收：快照是发送侧卡片唯一的数据来源，后端哪条路把 `waiting`
      // 落到 0（对端回执 / 对账补账 / 超时兜底）都能收掉。以前单台交给 `push://done`，
      // 而后两条路根本不发它 —— 那张卡就成了没有按钮的僵尸（见 `settleBatch`）。
      if (b.waiting === 0) settleBatch(b);
    });

    // 自动写回成功是**静默的**（发送/接收两侧都不弹卡）；这里只处理需要用户注意的冲突/失败。
    const unAutoWriteback = listen<{
      peerId: string;
      shareId: string;
      path: string;
      name: string;
      state: string;
      error?: string | null;
      localDirty?: boolean;
    }>('writeback://auto', (ev) => {
      const { name, state, error, localDirty } = ev.payload;
      if (state === 'conflict') {
        toastImportant(t('自动写回「{name}」未执行：{error}', { name, error: error ?? t('对端文件已变化') }));
      } else if (state === 'blocked') {
        toastImportant(t('自动写回「{name}」已暂停：{error}', { name, error: error ?? '' }));
      } else if (state === 'failed') {
        toastImportant(t('自动写回「{name}」失败，稍后自动重试：{error}', { name, error: error ?? '' }));
      } else if (state === 'remote-changed') {
        toastImportant(
          localDirty
            ? t('对端已更新「{name}」，本地也有修改；写回会冲突')
            : t('对端已更新「{name}」；关闭后重新打开可获取最新内容'),
        );
      } else if (state === 'refresh-failed') {
        toastImportant(t('刷新本地副本「{name}」失败：{error}', { name, error: error ?? '' }));
      }
    });

    const unPushResponse = listen<{ inviteId: string; accepted: boolean; reason?: string | null }>('push://response', (ev) => {
      const { inviteId, accepted, reason } = ev.payload;
      const notice = notices.find((n) => n.inviteId === inviteId);
      if (accepted) {
        chat.noteInviteAccepted(inviteId);
        if (notice) notices = notices.map((n) => (n.inviteId === inviteId ? { ...n, kind: 'receiving' } : n));
        const b = batchForInvite(inviteId);
        if (b && b.targets.length === 1) {
          // 这条回执既可能来自用户点「接收」，也可能来自对面的自动接收（已配对 + 长连接
          // 在线，或开着自动接收）：不替对面编"同意"，只报"开始了"。
          const target = b.targets[0];
          toast(t('开始向「{name}」传输', { name: targetName(target) }));
        }
        return;
      }
      // 对方拒绝 / 已绑定设备**自动收下时本机放行失败**：本机挂着
      // 的那条通知必须撤掉，否则它会一直留在那儿，点「接收」才发现邀请早就没了（后面那种
      // 情况下 kind 已经是 'receiving' —— 后端这时补一条 accepted:false 回来）。
      // 发送方那张进度卡由随后的 push://done 收尾（两条通道都会跟一条）。
      chat.noteInviteDone(inviteId, 'rejected');
      if (notice && (notice.kind === 'invite' || notice.kind === 'receiving')) {
        dropNotice(inviteId);
        toast(
          notice.kind === 'invite'
            ? t('文件接收邀请已作废：{reason}', { reason: reason ?? t('对方拒绝') })
            : t('接收没能开始：{reason}', { reason: reason ?? t('未知原因') }),
        );
      }
    });

    const unPushProgress = listen<{ inviteId: string; received: number; total: number }>('push://progress', (ev) => {
      const { inviteId, received, total } = ev.payload;
      if (total <= 0) return;
      // 接收侧：卡片就地变成"正在接收 xx%"。
      notices = notices.map((n) => (n.inviteId === inviteId ? { ...n, kind: 'receiving', received, size: total } : n));
      chat.noteInviteProgress(inviteId, received, total);
      // 发送侧那张卡的进度由 `push://batch` 快照推进（同一份数据只有一个来源）。
    });

    // 对端共享项的手动下载（右键「下载到本地」/ 双击打开）：进度由后端 `browse://download`
    // 事件推来。桌面端那一行用它画从左到右的背景底色（见 `peerDownloads` 与 main.css）。
    const unBrowseDownload = listen<{
      peerId: string;
      shareId: string;
      path: string;
      name: string;
      status: 'progress' | 'done' | 'error';
      received: number;
      dest?: string | null;
      error?: string | null;
    }>('browse://download', (ev) => {
      notePeerDownload(ev.payload);
    });

    const unPushDone = listen<{ inviteId: string; status: string; reason?: string | null; dest?: string; skippedFiles?: number }>('push://done', (ev) => {
      const { inviteId, status, reason, dest, skippedFiles } = ev.payload;
      // `dest` 一并带给会话 store：收完那条气泡上的「打开」按它去开（见 `ChatFileMsg.path`）。
      // `cancelled` 单列一档：那是有人点了取消（本机通知卡上的「取消」，或发送方撤销），不是"接收失败"。
      chat.noteInviteDone(
        inviteId,
        status === 'completed' ? 'received' : status === 'cancelled' ? 'cancelled' : 'failed',
        dest,
      );
      const notice = notices.find((n) => n.inviteId === inviteId);
      if (notice) {
        if (status === 'completed') {
          toast(t('已收到文件'));
          // 收完 ≠ 处理完：转成一条**待确认**的通知挂在右下角气泡里，直到用户点
          // 「知道了」才消失 —— 否则"东西落在哪"会跟着 toast 一起蒸发掉。
          notices = notices.map((n) => (n.inviteId === inviteId ? { ...n, kind: 'done', received: n.size, dest, skipped: skippedFiles ?? 0 } : n));
        } else if (status === 'cancelled') {
          dropNotice(inviteId);
        } else {
          notices = notices.map((n) => (n.inviteId === inviteId ? { ...n, kind: 'failed', error: reason ?? t('接收失败') } : n));
        }
      }
      // 发送侧那张卡**不在这里**收尾：它的终态由 `push://batch` 快照驱动（见 `settleBatch`）
      // —— 对账补账 / 超时兜底那两条路根本不发这条事件，只靠它就会漏出一张没有出口的卡。
    });

    const unPaired = listen('devices://changed', () => {
      loadDevices().catch(console.error);
    });

    // 本机共享根的可用性翻面：不可用时共享项仍留在本机列表（显示「路径不可用」），
    // 但对端 `/shares` 不再下发；重新创建路径后自动恢复。提示用 toastImportant：
    // 面板收起时也要排队送达，不能静默。
    const unSharesAvailability = listen<{ shareId: string; name: string; available: boolean }>('shares://availability', async (ev) => {
      await loadShares();
      const share = getShares().find((s) => s.id === ev.payload.shareId);
      if (!share) return;
      const message = shareAvailabilityToast(ev.payload.name, ev.payload.available, share.broadcastEnabled);
      if (ev.payload.available) toast(message);
      else toastImportant(message);
    });

    // 本机「在线 / 离线」变了：状态框是这份状态的镜像，事件到哪儿它跟到哪儿
    // （`setOnline` 的返回路径与这里都会走同一份值，重复设置是幂等的）。
    const unLocalOnline = listen<{ online: boolean }>('local://online', (ev) => {
      noteLocalOnline(ev.payload.online);
    });

    // 本机网卡地址变了（插网线、开/关热点、切 Wi-Fi、VPN 起来）：左下角「端口 · IP」
    // 重拉一次。后端只在**变化时**发这条（5s 巡检一次网卡），值仍由这里自己拉。
    const unLocalAddrs = listen('local://addresses', () => {
      void refreshLocalAddrs();
    });

    // 状态框展开后，点别处 / 按 Esc 收起。用 **捕获阶段的 pointerdown**：标签栏、
    // 列表里的按钮都可能 `stopPropagation`，冒泡阶段会漏掉一半的"点别处"。
    // Esc 的层级：会话菜单 → 会话浮层（原型同款顺序）。新建会话/配对/备注/更新记录
    // 由 ModalDialog 在捕获阶段先处理并阻止继续传播，不会走到这里。
    // 会话菜单那一下必须由这里先处理：菜单自己的 Esc 监听是**后挂**的（组件随菜单挂载），
    // 它只会把菜单关掉；先一步把菜单关掉并 return，就不会连带把浮层也关了。
    const escChat = (e: KeyboardEvent) => {
      if (e.key !== 'Escape' || e.defaultPrevented) return;
      if (ctxState?.kind === 'chat' || ctxState?.kind === 'convo') { hideCtx(); return; }
      if (chat.activeThread()) { chat.backToList(); return; }
    };
    document.addEventListener('keydown', escChat);

    // 应用内搜索快捷键（面板展开且没有其他模态层时）：
    // - Ctrl+K / ⌘K：切到会话页展开并聚焦「最近会话」行内搜索（聊天中先退回会话列表）。
    // - Ctrl+F / ⌘F：搜索当前页面 —— 聊天中打开当前会话「查找聊天记录」；会话列表走行内全局搜索；
    //   设备页 / 文件当前页签展开对应搜索行；低于阈值或无入口时回退会话全局搜索。
    // 已有「查找聊天记录」弹窗/底板时只把焦点送回它的搜索框；其他弹窗 / 文件选择框 / 大图不叠一层。
    // 输入法组合、重复键、Alt/Shift 修饰一律忽略（由 `searchShortcutKey` 统一判定）。
    const onSearchShortcut = (e: KeyboardEvent) => {
      const key = searchShortcutKey(e);
      if (!key) return;
      if (!expanded || closing) return;
      const modal = modalLayerState();
      if (modal.search) {
        const input = modal.search.querySelector<HTMLInputElement>('#chatSearchInput');
        if (input) {
          e.preventDefault();
          input.focus();
        }
        return;
      }
      if (modal.any) return;
      e.preventDefault();
      if (key === 'k') {
        void openConvoInlineSearch();
        return;
      }
      const active = chat.activeThread();
      if (active) {
        openChatSearch(active.key);
        return;
      }
      void openCurrentPageSearch();
    };
    document.addEventListener('keydown', onSearchShortcut);

    // 用户又点了一次应用图标 / 启动了第二份进程：把面板展开，而不是让新进程悄悄消失。
    const unOrbShow = listen('orb://show', () => {
      setOpen(true);
    });

    // 全局显隐快捷键（F-03）：后端只在系统层面判断"要不要先叫回窗口"，展开/收起/
    // 落到通知都由这里决定（动画中排队，见 `hotkeyMain`）。
    const unOrbHotkey = listen<{ wasHidden?: boolean }>('orb://hotkey', (ev) => {
      // 展开着但被系统藏起来：后端已经 `raise` 回来了，这一次只负责让面板重新可见，
      // 不能按"第二次按键"再收起。
      if (ev.payload?.wasHidden && expanded) return;
      hotkeyMain();
    });

    // 托盘左键单击（**只在有事等处理时才发**）：落到"该看的那一件事"上。
    // 与上面那条分开：`orb://show` 是"打开主界面"（双击 / 第二份进程），这条是"打开该看的那件"，
    // 落到的视图不一样（见 `openTrayAlert`）。
    const unTrayAlert = listen('orb://tray_alert', () => {
      openTrayAlert();
    });

    // 托盘悬停卡片被点击（条目 / 头部 / 底部）：落到对应会话，或走托盘左键同一套落点。
    const unTrayCardOpen = listen<{ convoKey?: string | null }>('orb://tray_card_open', (ev) => {
      openTrayCardTarget(ev.payload?.convoKey ?? null);
    });

    // 托盘右键菜单动作项的结果（`orb://tray_action`）：后端只报"发生了什么"，主要反馈是
    // 托盘 tooltip；这里只用现有 `toast()` 给恰好展开的面板补一条（收起态自动丢弃，不排队、不进角标）。
    const unTrayAction = listen<TrayAction>('orb://tray_action', (ev) => {
      const p = ev.payload;
      switch (p.kind) {
        case 'copied':
          toast(t('已复制 {text}', { text: p.text }));
          break;
        case 'copy_failed':
          toast(t('复制失败，请手动输入'));
          break;
        case 'open_failed':
          toast(t('打开失败：{error}', { error: p.error }));
          break;
      }
    });

    // 对方输入了本机显示的配对码 → 本机验证通过、给出 token（list 由 devices://changed 刷新）
    const unPairDone = listen<{ peerId: string; peerName?: string | null; inviteId?: string | null }>('pair://completed', (ev) => {
      if (pairConfirming) return;   // 本机自己发起的确认，toast 由 confirmPair 给出
      // 本机发出去的那条邀请被对方接受了：右下角那张"等待确认"的卡收掉 + 提示。
      const waited = notices.find((n) => n.kind === 'pairWait' && n.inviteId === ev.payload.inviteId);
      if (waited) {
        dropNotice(waited.inviteId);
        toast(t('已与「{name}」配对成功（点「连接」建立长连接）', { name: waited.from }));
        return;
      }
      const ps = pairState;
      if (ps?.peerId === ev.payload.peerId) {
        const name = peerShortName(ev.payload.peerId, ps.peerName ?? ev.payload.peerName ?? t('设备'));
        closePair();
        toast(t('已与「{name}」配对成功（点「连接」建立长连接）', { name }));
      }
    });

    // 收到一条配对邀请 → 挂一条通知（带「接收/拒绝」），悬浮球左上角的数字 +1。
    // **不主动弹面板**：与推送邀请同一套约定（F-51），人来点那颗球。
    const unPairInvite = listen<{ inviteId: string; peerId: string; peerName: string; unproven?: boolean; sas?: string | null }>('pair://invite', (ev) => {
      const p = ev.payload;
      notices = [...notices, {
        inviteId: p.inviteId,
        kind: 'pair',
        peerId: p.peerId,
        from: peerShortName(p.peerId, p.peerName),
        name: '',
        size: 0,
        isDir: false,
        count: 1,
        received: 0,
        unproven: p.unproven === true,
        sas: p.sas ?? undefined,
      }];
    });

    // 一条进来的邀请作废了（本机 60s 没处理 / 对方把邀请撤回了）：撤掉那条通知并说明原因。
    const unPairInviteClosed = listen<{ inviteId: string; reason?: string | null }>('pair://invite_closed', (ev) => {
      const { inviteId, reason } = ev.payload;
      if (!notices.some((n) => n.inviteId === inviteId)) return;
      dropNotice(inviteId);
      toast(t('配对邀请已作废：{reason}', { reason: reason ?? t('超时未处理') }));
    });

    // 本机发起的邀请没成（对方拒绝 / 超时 / 已撤回 / 联系不上）：把右下角那张卡收掉并说明原因。
    const unPairInviteFailed = listen<{ inviteId: string; reason?: string | null }>('pair://invite_failed', (ev) => {
      const { inviteId, reason } = ev.payload;
      if (!notices.some((n) => n.kind === 'pairWait' && n.inviteId === inviteId)) return;
      dropNotice(inviteId);
      // 用户自己点「取消」时那张卡已经收掉了（撤回来的 403 落到这里时什么都不用说）。
      const why = reason ?? t('对方未接受');
      toast(why.includes('取消') ? t('配对邀请已取消') : t('配对邀请未完成：{reason}', { reason: why }));
    });

    // 收到一条**长连接请求**（F-16 的同意制）→ 挂一条通知（带「接受/拒绝」）。
    // 与配对邀请同一套约定：**不主动弹面板**，悬浮球左上角的数字就是信号。
    const unLinkRequest = listen<{ requestId: string; peerId: string; peerName: string }>('link://request', (ev) => {
      const p = ev.payload;
      notices = [...notices, {
        inviteId: p.requestId,
        kind: 'link',
        peerId: p.peerId,
        from: peerShortName(p.peerId, p.peerName),
        name: '',
        size: 0,
        isDir: false,
        count: 1,
        received: 0,
      }];
    });

    // 本机刚把一条连接请求发出去 → 挂"等待对方同意"那张卡（对方处理完由下面那条收掉）。
    const unLinkSent = listen<{ requestId: string; peerId: string; peerName: string }>('link://request_sent', (ev) => {
      const p = ev.payload;
      // 同一台设备重复点「连接」：旧的那张卡先收掉（后一次请求作数），别在角标里堆两张。
      notices = notices.filter((n) => !(n.kind === 'linkWait' && n.peerId === p.peerId));
      notices = [...notices, {
        inviteId: p.requestId,
        kind: 'linkWait',
        peerId: p.peerId,
        from: peerShortName(p.peerId, p.peerName),
        name: '',
        size: 0,
        isDir: false,
        count: 1,
        received: 0,
      }];
    });

    // 一条进来的连接请求作废了（本机 60s 没处理 / 对方撤回）：撤掉通知并说明原因。
    const unLinkClosed = listen<{ requestId: string; reason?: string | null }>('link://request_closed', (ev) => {
      const { requestId, reason } = ev.payload;
      if (!notices.some((n) => n.kind === 'link' && n.inviteId === requestId)) return;
      dropNotice(requestId);
      toast(t('连接请求已作废：{reason}', { reason: reason ?? t('超时未处理') }));
    });

    // 本机发出去的那条有结果了：`granted`（在建链）/ `denied`（对方拒绝或没处理）/
    // `fallback`（请求送不到，退回直接拨号 —— 与旧行为一致，不用提示什么大事）。
    const unLinkResult = listen<{ requestId: string; peerId: string; outcome: string; reason?: string | null }>('link://request_result', (ev) => {
      const { requestId, peerId, outcome, reason } = ev.payload;
      if (!notices.some((n) => n.kind === 'linkWait' && n.inviteId === requestId)) return;
      const from = notices.find((n) => n.inviteId === requestId)?.from ?? peerShortName(peerId);
      dropNotice(requestId);
      if (outcome === 'granted') {
        toast(t('「{name}」已同意：正在建立长连接', { name: from }));
      } else if (outcome === 'fallback') {
        toast(t('正在与「{name}」建立长连接', { name: from }));
      } else {
        toast(t('「{name}」没有接受连接请求：{reason}', { name: from, reason: reason ?? t('对方未处理') }));
      }
    });

    // 剪贴板同步申请：对端弹一条通知卡片（带接受/拒绝）；与配对/连接请求同一套不主动弹面板。
    const unClipRequest = listen<{ requestId: string; peerId: string; peerName: string }>('clipboard://request', (ev) => {
      const p = ev.payload;
      notices = [
        ...notices.filter((n) => n.inviteId !== p.requestId),
        {
          inviteId: p.requestId,
          kind: 'clip',
          peerId: p.peerId,
          from: peerShortName(p.peerId, p.peerName),
          name: '',
          size: 0,
          isDir: false,
          count: 1,
          received: 0,
        },
      ];
    });

    const unClipClosed = listen<{ requestId: string; reason?: string | null }>('clipboard://request_closed', (ev) => {
      const { requestId, reason } = ev.payload;
      if (!notices.some((n) => n.kind === 'clip' && n.inviteId === requestId)) return;
      dropNotice(requestId);
      toast(t('剪贴板同步申请已作废：{reason}', { reason: reason ?? t('超时未处理') }));
    });

    const unClipResult = listen<{ requestId: string; peerId: string; outcome: string; reason?: string | null }>('clipboard://request_result', (ev) => {
      const { peerId, outcome, reason } = ev.payload;
      const name = peerShortName(peerId);
      if (outcome === 'granted') {
        toast(t('「{name}」已同意：剪贴板同步已开启', { name }));
      } else {
        toast(t('「{name}」没有同意剪贴板同步：{reason}', { name, reason: reason ?? t('对方拒绝') }));
      }
    });

    // Context menu from child components
    const handleCtx = (e: Event) => {
      const detail = (e as CustomEvent).detail as any;
      if (detail && detail.kind) {
        // 左侧槽可能在资源管理器里刚被改过（那边右键「选择左侧」写的就是它）：开菜单前现读一次。
        // 按右键项的类型读（BC 的右键菜单就是这条规矩：文件看文件槽、文件夹看文件夹槽）。
        // 不等它落地 —— 点下去时后端还会再读一遍，菜单晚几毫秒刷新那一行无所谓。
        if (detail.kind === 'share' || detail.kind === 'peer') {
          // 对端共享项在 BC 眼里是 WebDAV 位置（文件夹那一档）；本机项按 isDir。
          const slotFor = detail.kind === 'peer' || detail.isDir !== false ? 'folder' : 'file';
          void loadBcStatus(slotFor);
        }
        ctxState = { x: detail.x, y: detail.y, el: detail.el, kind: detail.kind, shareId: detail.shareId, shareName: detail.shareName, path: detail.path, isDir: detail.isDir, size: detail.size, writeAllowed: detail.writeAllowed, deviceState: detail.deviceState, deviceOnline: detail.online, deviceNeedsPair: detail.needsPair, deviceId: detail.deviceId, peerId: detail.peerId, name: detail.name };
        // 本机共享项根菜单的「回收站 (N)…」：异步取一下条数，回来时菜单还开着且还是这一项才写回。
        if (detail.kind === 'share' && !detail.path && detail.shareId) {
          const sid = detail.shareId as string;
          void listShareTrash(sid)
            .then((res) => {
              if (ctxState && ctxState.kind === 'share' && !ctxState.path && ctxState.shareId === sid) {
                ctxState = { ...ctxState, trashCount: res.shareCount ?? res.entries.length };
              }
            })
            .catch(() => {});
        }
      }
    };
    document.addEventListener('od:ctx', handleCtx);

    // 双击对端文件（树节点 / 共享项根行）= 打开本地副本；右键菜单里的「打开」共用同一条。
    const handleOpenPeer = (e: Event) => {
      const d = (e as CustomEvent).detail as
        | { peerId?: string; shareId?: string; path?: string; name?: string; isDir?: boolean }
        | undefined;
      if (!d?.peerId || !d.shareId) return;
      void openPeerEntry({
        peerId: d.peerId,
        shareId: d.shareId,
        path: d.path ?? '',
        name: d.name,
        isDir: d.isDir,
      });
    };
    document.addEventListener('od:open-peer', handleOpenPeer);

    // 双击本机文件（共享项根行 / 树节点）= 用系统默认程序打开它自己；右键「打开」共用同一条。
    const handleOpenLocal = (e: Event) => {
      const d = (e as CustomEvent).detail as
        | { shareId?: string; path?: string; isDir?: boolean }
        | undefined;
      if (!d?.shareId) return;
      void openLocalEntry({ shareId: d.shareId, path: d.path ?? '', isDir: d.isDir });
    };
    document.addEventListener('od:open-local', handleOpenLocal);

    // 右键全局兜底：webview 自带一份**默认右键菜单**（wry 打开 WebView2 的
    // AreDefaultContextMenusEnabled；dev 构建里还带「检查」），任何没被拦下的 contextmenu
    // 都会把它叫出来。这里一律 preventDefault 把它关掉 —— 需要右键的地方（设备行/共享项/
    // 树节点/通知条）各自在自己的处理里 preventDefault + 开菜单，走的是同一份事件，不受影响。
    // 用捕获阶段：这些行会 stopPropagation，冒泡阶段兜不到。
    const killDefaultCtx = (e: Event) => e.preventDefault();
    document.addEventListener('contextmenu', killDefaultCtx, true);

    // 键盘菜单键（Shift+F10 / ContextMenu）等价于对当前焦点控件右键：把冒泡的 contextmenu
    // 派发给焦点元素，行/文件/会话各自原有的右键处理照常接住，不用为每个列表再写一套。
    const openFocusedCtx = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.altKey || e.ctrlKey || e.metaKey) return;
      if (e.key !== 'ContextMenu' && !(e.shiftKey && e.key === 'F10')) return;
      if (ctxState) return;
      const active = document.activeElement;
      if (!(active instanceof HTMLElement) || active === document.body) return;
      const rect = active.getBoundingClientRect();
      if (rect.width === 0 && rect.height === 0) return;
      e.preventDefault();
      active.dispatchEvent(new MouseEvent('contextmenu', {
        bubbles: true,
        cancelable: true,
        clientX: Math.round(rect.left + rect.width / 2),
        clientY: Math.round(rect.bottom),
      }));
    };
    document.addEventListener('keydown', openFocusedCtx);

    // 子组件要提示（拖拽下载的准备进度/失败原因）时冒上来：浮层只有这一层有。
    const handleToast = (e: Event) => {
      const msg = (e as CustomEvent<string>).detail;
      if (msg) toast(msg);
    };
    document.addEventListener('od:toast', handleToast);

    return () => {
      unlisten.then(fn => fn());
      unMoved.then(fn => fn());
      if (moveTimer) clearTimeout(moveTimer);
      unRecover.then(fn => fn());
      unPushInvite.then(fn => fn());
      unPushBatch.then(fn => fn());
      unAutoWriteback.then(fn => fn());
      unPushResponse.then(fn => fn());
      unPushProgress.then(fn => fn());
      unBrowseDownload.then(fn => fn());
      unPushDone.then(fn => fn());
      unPaired.then(fn => fn());
      unSharesAvailability.then(fn => fn());
      unLocalOnline.then(fn => fn());
      unLocalAddrs.then(fn => fn());
      document.removeEventListener('keydown', escChat);
      document.removeEventListener('keydown', onSearchShortcut);
      unOrbShow.then(fn => fn());
      unOrbHotkey.then(fn => fn());
      unTrayAlert.then(fn => fn());
      unTrayCardOpen.then(fn => fn());
      unTrayAction.then(fn => fn());
      unPairDone.then(fn => fn());
      unPairInvite.then(fn => fn());
      unPairInviteClosed.then(fn => fn());
      unPairInviteFailed.then(fn => fn());
      unLinkRequest.then(fn => fn());
      unLinkSent.then(fn => fn());
      unLinkClosed.then(fn => fn());
      unLinkResult.then(fn => fn());
      unClipRequest.then(fn => fn());
      unClipClosed.then(fn => fn());
      unClipResult.then(fn => fn());
      document.removeEventListener('od:ctx', handleCtx);
      document.removeEventListener('od:open-peer', handleOpenPeer);
      document.removeEventListener('od:open-local', handleOpenLocal);
      document.removeEventListener('contextmenu', killDefaultCtx, true);
      document.removeEventListener('keydown', openFocusedCtx);
      document.removeEventListener('od:toast', handleToast);
    };
  });
</script>

<!-- Orb Stage -->
<aside
  class="orb-stage"
  class:open={expanded}
  class:live={connectedCount > 0}
  class:offline={!isLocalOnline()}
  class:drag={dragging}
  class:hold={holdOrb}
  class:docked={rectDock !== 0}
  class:docked-left={rectDock === -1}
  class:docked-right={rectDock === 1}
  class:menu={orbMenuGeo.shift.x !== 0 || orbMenuGeo.shift.y !== 0}
  class:menu-busy={orbMenuBusy}
  class:menu-snap={orbMenuSnap}
  class:tray-only={!showOrb && !trayHideFailed}
  style="--panel-slack: {PANEL_SLACK}px; --orb-inset: {layout.widget.x}px; --orb-inset-y: {layout.widget.y}px; --foot-h: {footH}px; --notif-max-h: {notifMaxH}px; --orb-x: {orbOffset.x}px; --orb-y: {orbOffset.y}px; --zone-x: {orbZone.x}px; --zone-y: {orbZone.y}px; --zone-w: {orbZone.w}px; --zone-h: {orbZone.h}px; --spin-l: {badgeSpin.left}deg; --spin-r: {badgeSpin.right}deg; --menu-dx: {orbMenuGeo.shift.x}px; --menu-dy: {orbMenuGeo.shift.y}px"
>
  <!-- 悬停热区：**只有屏上看得见的那一条**（贴边收起后 = 露出那截弧的方框 / 那条竖条，
       见 orbLayout 的 planDock / planRectDock 的 `zone`）—— 指针落在它上面才把悬浮体呼出来。
       呼出之后指针落在滑回完整位的悬浮体上，而悬浮体在这块 div **里面**（子元素）：指针在子元素
       上时 `pointerleave` 不会发给这里，所以这一条 `reveal` 挂得住，`collapsedHitRects` 也据此
       把悬浮体本体并进可点区域（不含它的话，指针一离开那一条，窗口就当场穿透、hover 丢掉，
       悬浮体又收回去）。圆球那一档的显隐还是 CSS 的 `:hover`（滑出来的是同一颗球，指针在不在
       上面差别不大；球滑走后指针仍压在这块 div 上，`:hover` 也不会丢）；
       圆角矩形那一档走 `.reveal`（App 按这两个指针事件维护）：贴边落位时指针本来就压在上面，
       照 `:hover` 直接显示的话"贴到边上"这一步看不到结果（`zoneHold` 压住的那一次，
       见 `setDockOrb`）。
       两个形态在**拖入**时也走 `.reveal`（`reveal` = `zoneHot || dragging`，见它的说明）：
       OS 的文件拖动收不到任何指针事件，贴边收起时那条竖条上给不出半点预告，而松手真的会登记
       共享项 —— 拖入因此复用悬停那一档显示（滑回完整位 + 拖入高亮），只是**不展开面板**。 -->
  <div
    class="orb-zone"
    class:reveal={reveal}
    role="presentation"
    onpointerenter={() => { if (zoneHold) return; zoneHot = true; }}
    onpointerleave={() => { zoneHot = false; zoneHold = false; }}
  >
    {#if showOrb || trayHideFailed}
      {#if orbShape === 'rect'}
        <RectOrb
          pages={rectPages}
          deviceCount={connectedCount}
          notifCount={orbNotifCount}
          {expanded}
          docked={rectDock !== 0}
          onToggle={() => setOpen(!expanded)}
          onDragStart={beginOrbDrag}
          onActivate={(i, j) => {
            const page = rectPages[i];
            const slot = page?.items[j];
            if (page && slot) activateRectSlot(page, slot);
          }}
          onUp={(i) => {
            const page = rectPages[i];
            if (page) upRect(page.id);
          }}
          onContext={openRectCtx}
          onOrbContext={openOrbCtx}
          onToast={toast}
        />
      {:else}
        <Orb
          badgeCount={connectedCount}
          notifCount={orbNotifCount}
          expanded={expanded}
          onToggle={() => setOpen(!expanded)}
          onDragStart={beginOrbDrag}
          onContext={openOrbCtx}
        />
      {/if}
    {/if}
  </div>

  <!-- Main Panel: one four-tab shell for desktop and Android. The floating orb
       and the rect card remain outside this section and keep the original design. -->
  <section class="panel" aria-label={t('OrbDrop 主面板')}>
    <!-- 会话详情放在 appbar 与 footer 之间（桌面与安卓一致）：返回键与设备名进全局
         appbar，面板收起键留在最右，消息区只占 body。 -->
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <header
      class="ua-appbar"
      data-tauri-drag-region="deep"
      oncontextmenu={(e) => {
        if (!chatThread) return;
        e.preventDefault();
        e.stopPropagation();
        openConvoCtx(e.clientX, e.clientY, chatThread.key);
      }}
    >
      {#if chatThread}
        <div class="ua-actions">
          <button class="ua-iconbtn" type="button" aria-label={t('返回会话列表')} title={t('返回会话列表')} onclick={() => chat.backToList()}>
            <Icon name="back" />
          </button>
        </div>
        <div class="ua-abmain ua-chatmain">
          <div class="ua-chatline">
            <h1
              class="ua-title"
              class:is-offline={chatHeader.offline}
              title={chatHeader.offline ? `${chatThread.title} · ${t('离线')}` : chatThread.title}
            >{chatThread.title}</h1>
            {#if chatHeader.localSend}
              <span class="ls-badge" title="LocalSend">LS</span>
            {/if}
            {#if chatThread.participants.length > 1}
              <span class="ua-chatcount">{t('{n} 台', { n: chatThread.participants.length })}</span>
            {/if}
          </div>
          <p class="ua-sub ua-chatsub">
            {#if chatHeader.chip}
              <span class="ua-chip {chatHeader.chip.tone}">
                <span class="ua-dot {chatHeader.chip.dot} {chatHeader.chip.solid ? 'solid' : ''}" aria-hidden="true"></span>{chatHeader.chip.label}
              </span>
            {:else}
              <span class="ua-chatsubtext">{chatHeader.sub}</span>
            {/if}
            {#if chatThread.mode === 'direct' && !chatHeader.localSend}
              <ClipboardSyncButton
                peerId={chatThread.participants[0] ?? ''}
                onToast={(msg) => toast(msg)}
              />
            {/if}
          </p>
        </div>
        <div class="ua-actions">
          {#if chatThread.mode === 'direct' && !chatHeader.localSend}
            <button
              class="ua-iconbtn"
              type="button"
              aria-label={t('再加几台一起发')}
              title={t('再加几台：选到两台以上就成为一个多台会话（群发或群聊）')}
              onclick={() => chat.askParticipants(chatThread.key)}
            >
              <Icon name="plus" />
            </button>
          {/if}
          <button
            class="ua-iconbtn"
            type="button"
            aria-label={t('会话操作')}
            title={t('会话操作')}
            onclick={(e) => {
              const rect = e.currentTarget.getBoundingClientRect();
              openConvoCtx(rect.right, rect.bottom + 4, chatThread.key);
            }}
          >
            <Icon name="more" />
          </button>
          <button class="ua-iconbtn" type="button" aria-label={showOrb ? t('收起面板') : t('隐藏到托盘')} title={showOrb ? t('收起面板') : t('隐藏到托盘')} onclick={() => setOpen(false)}>
            <Icon name="chev" cls="ua-chev-down" />
          </button>
        </div>
      {:else}
        <div class="ua-abmain">
          <h1 class="ua-title">{panelTitle}</h1>
          <p class="ua-sub">{panelSub}</p>
        </div>
        <div class="ua-actions">
          {#if panelAction}
            <button class="ua-iconbtn" type="button" aria-label={panelAction.label} title={panelAction.label} onclick={panelAction.run}>
              <Icon name={panelAction.icon} />
            </button>
          {/if}
          {#if notifCount > 0}
            <button
              class="ua-iconbtn"
              type="button"
              class:active={notifOpen}
              aria-label={notifOpen ? t('收起通知') : t('展开通知')}
              aria-expanded={notifOpen}
              title={notifOpen ? t('收起通知') : t('展开通知')}
              onclick={() => (notifOpen = !notifOpen)}
            >
              <Icon name="bell" />
              <span class="ua-bell-badge num">{notifCount > 99 ? '99+' : notifCount}</span>
            </button>
          {/if}
          <button class="ua-iconbtn" type="button" aria-label={showOrb ? t('收起面板') : t('隐藏到托盘')} title={showOrb ? t('收起面板') : t('隐藏到托盘')} onclick={() => setOpen(false)}>
            <Icon name="chev" cls="ua-chev-down" />
          </button>
        </div>
      {/if}
    </header>

    {#if !chatThread && panelTab === 'files'}
      <div class="ua-segbar" role="tablist" aria-label={t('文件视图')} use:tablist>
        <button class="ua-seg" class:active={panelSeg === 'inbox'} type="button" role="tab" aria-selected={panelSeg === 'inbox'} onclick={() => (panelSeg = 'inbox')}>
          {t('收件')}{#if fileOpenCount > 0}<span class="num">{fileOpenCount}</span>{/if}
        </button>
        <button class="ua-seg" class:active={panelSeg === 'local'} type="button" role="tab" aria-selected={panelSeg === 'local'} onclick={() => (panelSeg = 'local')}>
          {t('本机')}{#if localCount > 0}<span class="num">{localCount}</span>{/if}
        </button>
        <button class="ua-seg" class:active={panelSeg === 'browse'} type="button" role="tab" aria-selected={panelSeg === 'browse'} onclick={() => (panelSeg = 'browse')}>
          {t('浏览')}{#if connectedCount > 0}<span class="num">{connectedCount}</span>{/if}
        </button>
      </div>
    {/if}

    <div class="ua-content">
    <div class="ua-main" class:is-chat={!!chatThread} class:is-settings={!chatThread && panelTab === 'settings'} bind:this={bodyEl} onscroll={rememberPanelScroll}>
      {#if chatThread}
        <ConvoPanel
          embedded
          pickedId={ctxState?.kind === 'chat' ? ctxState.chatId ?? null : null}
          dropHot={convoDropHot}
          onToast={toast}
          onSendFiles={chatSendFiles}
          onAcceptInvite={chatAcceptInvite}
          onRejectInvite={chatRejectInvite}
          onToggleReceivePause={(id) => void toggleChatReceivePause(id)}
          onStopSend={(item) => void stopChatSend(item)}
          onMessageCtx={openMessageCtx}
          onOpenFile={(item) => void openChatFile(item)}
        />
      {:else if panelTab === 'convos'}
        <DesktopConvosPage bind:this={convosPage} onConvoCtx={openConvoCtx} />
      {:else if panelTab === 'files'}
        {#if panelSeg === 'inbox'}
          <DesktopInboxPage
            bind:this={inboxPage}
            refresh={panelRefresh}
            onToast={toast}
            onAcceptInvite={(id) => void acceptPushById(id)}
            onRejectInvite={(id) => void rejectPushById(id)}
            onCounts={onInboxCounts}
          />
        {:else if panelSeg === 'local'}
          <div class="ua-local"><LocalTab bind:this={localPage} onToast={toast} onAddShare={requestAddShare} onOpenShareSettings={(id) => (shareSettingsId = id)} /></div>
        {:else}
          <DesktopBrowsePage
            bind:this={browsePage}
            peerId={browsePeerId}
            refresh={panelRefresh}
            onSelectPeer={(id) => (browsePeerId = id)}
            onToast={toast}
          />
        {/if}
      {:else if panelTab === 'devices'}
        <DesktopDevicesPage
          bind:this={devicesPage}
          localName={localName}
          address={localAddrs.primary ? localAddrLabel : ''}
          addresses={localAddrList}
          online={isLocalOnline()}
          onToggleOnline={toggleLocalOnline}
          onCopyAddress={copyLocalAddr}
          onToast={toast}
          onMessage={(d) => openDeviceChat(d.id)}
          onOpenPair={openPair}
          onUnpair={(d) => void unpairDevice(d.id)}
          noticeCount={pendingNoticeCount}
        />
      {:else}
        <SettingsPanel open={true} embedded onClose={closeSettings} onToast={toast} onOpenBlockedDevices={() => (blockedDevicesOpen = true)} onOpenClipboardSync={() => (clipboardSyncOpen = true)} onOpenShareTrash={() => (trashDialog = { shareId: null, shareName: null, relPath: null })} />
      {/if}
    </div>
      {#if mainDropHot}
        <div class="ua-main-drop-hint"><b>{t('松手即添加到共享项')}</b></div>
      {/if}
    </div>

    <div class="ua-tabbar" bind:this={footEl} aria-label={t('主导航')} role="tablist" use:tablist>
      <button class="ua-tab" class:active={panelTab === 'convos'} type="button" role="tab" aria-selected={panelTab === 'convos'} onclick={() => selectPanelTab('convos')}>
        <span class="ua-tab-ic"><Icon name="chat" />{#if convoBadgeCount > 0}<span class="ua-tab-badge num">{convoBadgeCount > 99 ? '99+' : convoBadgeCount}</span>{/if}</span>
        <span>{t('会话')}</span>
      </button>
      <button class="ua-tab" class:active={panelTab === 'files'} type="button" role="tab" aria-selected={panelTab === 'files'} onclick={() => selectPanelTab('files')}>
        <span class="ua-tab-ic"><Icon name="files" />{#if fileOpenCount > 0}<span class="ua-tab-badge hot num">{fileOpenCount > 99 ? '99+' : fileOpenCount}</span>{/if}</span>
        <span>{t('文件')}</span>
      </button>
      <button class="ua-tab" class:active={panelTab === 'devices'} type="button" role="tab" aria-selected={panelTab === 'devices'} onclick={() => selectPanelTab('devices')}>
        <span class="ua-tab-ic"><Icon name="devices" /></span>
        <span>{t('设备')}</span>
      </button>
      <button class="ua-tab" class:active={panelTab === 'settings'} type="button" role="tab" aria-selected={panelTab === 'settings'} onclick={() => selectPanelTab('settings')}>
        <span class="ua-tab-ic"><Icon name="settings" />{#if updateTask}<span class="ua-tab-badge num">1</span>{/if}</span>
        <span>{t('设置')}</span>
      </button>
    </div>

    <!-- 面板右下角的通知层（`column-reverse`：DOM 里靠前的元素贴底）。通知组贴 footer 上缘，
         进度卡往上叠。瞬时提示不在这里 —— 见舞台外那一层 `.toast-stack`。 -->
    <div class="panel-bottom">
      <!-- 通知组（面板右下角的气泡组）：未绑定的邀请（带接收/拒绝）、正在接收（进度 + 取消）、
           已收到待确认、接收失败，外加**发送侧的进度卡**与**「更新这件事」**（启动时的静默
           检查发现新版）—— 全都同一形状：右对齐、2/3 面板宽（不占满）。
           来一条甩入一条、收起时整组甩回右侧（`fly`）；footer 最右侧的铃铛整体收起/展开它，
           **收起 ≠ 已读**（角标照旧挂着，与悬浮球左上角黄标同一个数）。
           发送侧那几张卡**挂在组里但不进角标**：`pushBatches` 里只有 `batchSticky`
           那一档（有台没成、等你点「知道了」）算数，见 `pushPendingCount`。 -->
      {#if notifOpen && (notices.length > 0 || pushBatches.length > 0 || updateTask)}
        <div class="notif-group" bind:this={notifEl}>
          <!-- 「更新这件事」（F-110）：后台检查（启动 / 周期 / 回前台）发现新版时它就在这儿等用户决定，
               点过「立即更新」之后**就地变成进度**（见 store 的 `updateTask`）—— 这一格是
               "提示 → 进度 → 失败"同一格三种画法，与那些等你确认的通知同一个形状、同一个
               铃铛与角标。面板收着时，悬浮球左上角那颗黄标就是唯一还看得见的提示。 -->
          {#if updateTask}
            <div
              class="notif-bubble"
              class:fail={updateTask.phase === 'error'}
              in:fly={{ x: 32, duration: MOTION, easing: cubicOut }}
              out:fly={{ x: 32, duration: MOTION }}
            >
              <div class="p-top">
                <span class="nb-title">{updateTitleText(updateTask)}</span>
                <span class="nb-size num">
                  {#if updateTask.phase === 'downloading' || updateTask.phase === 'verifying'}
                    {updatePct}%
                  {:else if updateTask.size}
                    <!-- 提示那一档给"要下多大"；正在收尾/已经失败时不报百分比 -->
                    {formatFileSize(updateTask.size)}
                  {/if}
                </span>
              </div>

              {#if updateTask.phase === 'downloading' || updateTask.phase === 'verifying'}
                <div class="p-bar"><i style="width:{updatePct}%"></i></div>
                <p class="nb-body">{updateStatusText(updateTask)}</p>
              {:else if updateTask.phase === 'available'}
                <!-- 版本号已经写在标题里了；正文默认只露两行更新日志，展开才看全文。 -->
                <UpdateNotes
                  notes={updateTask.notes}
                  empty={t('下载完会用新版本覆盖当前程序并重启。')}
                />
              {:else}
                <p class="nb-body">{updateStatusText(updateTask)}</p>
              {/if}

              <div class="nb-acts">
                {#if updateTask.phase === 'available'}
                  <button class="btn btn-secondary btn-sm" onclick={() => upd.dismissUpdatePrompt()}>{t('稍后')}</button>
                  <button
                    class="btn btn-primary btn-sm"
                    disabled={upd.isApplying()}
                    onclick={() => void installUpdateNow()}
                  >
                    {upd.isApplying() ? t('准备中…') : t('立即更新')}
                  </button>
                {:else if updateTask.phase === 'error'}
                  <button class="btn btn-secondary btn-sm" onclick={() => upd.dismissUpdatePrompt()}>{t('知道了')}</button>
                  <button
                    class="btn btn-primary btn-sm"
                    disabled={upd.isApplying()}
                    onclick={() => void installUpdateNow()}
                  >
                    {t('重试')}
                  </button>
                {/if}
              </div>
            </div>
          {/if}

          {#each notices as n, i (n.inviteId)}
            <div
              class="notif-bubble"
              class:fail={n.kind === 'failed'}
              in:fly={{ x: 32, duration: MOTION, delay: Math.min(i, 4) * 30, easing: cubicOut }}
              out:fly={{ x: 32, duration: MOTION }}
            >
              <div class="p-top">
                <span class="nb-title">{noticeTitle(n)}</span>
                {#if n.transport === 'localsend'}
                  <span class="ls-badge" title="LocalSend">LS</span>
                {/if}
                <span class="nb-size num">
                  {#if n.kind === 'pair' || n.kind === 'link' || n.kind === 'linkWait' || n.kind === 'clip'}{:else if n.kind === 'receiving'}{pushPercent(n.received, n.size)}%{:else}{formatFileSize(n.size)}{/if}
                </span>
              </div>

              {#if n.kind === 'receiving'}
                <div class="p-bar"><i style="width:{pushPercent(n.received, n.size)}%"></i></div>
                <div class="p-meta">
                  <span>{t('来自「{name}」', { name: n.from })}</span>
                  <span class="num">{formatFileSize(n.received)} / {formatFileSize(n.size)}</span>
                </div>
                {#if n.upload}
                  <p class="nb-body">{t('目标：共享项「{share}」{path}（同名文件覆盖）', { share: n.upload.shareName || n.upload.shareId, path: n.upload.path ? `/${n.upload.path}` : '' })}</p>
                {/if}
                <div class="nb-acts">
                  <button class="btn btn-secondary btn-sm" onclick={() => void cancelNotice(n)}>{t('取消')}</button>
                </div>
              {:else if n.kind === 'pair'}
                <div class="consent-info">
                  <span class="f-icon">
                    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="M10 13a5 5 0 0 0 7 0l3-3a5 5 0 0 0-7-7l-1.5 1.5"/><path d="M14 11a5 5 0 0 0-7 0l-3 3a5 5 0 0 0 7 7l1.5-1.5"/></svg>
                  </span>
                  <span class="c-name">{n.from}</span>
                </div>
                <p class="nb-body">{noticeBody(n)}</p>
                {#if n.sas}
                  <div class="sas-line">
                    <span class="sas-label">{t('核对码')}</span>
                    <span class="sas-code num">{n.sas}</span>
                    <span class="sas-hint">{t('和对方屏幕上的这串一致再点「接收」')}</span>
                  </div>
                {:else}
                  <p class="sas-hint warn">{t('对方版本过旧，无法核对身份；建议拒绝并改用配对码。')}</p>
                {/if}
                <div class="nb-acts">
                  <button class="btn btn-secondary btn-sm" onclick={() => void rejectPairNotice(n)}>{t('拒绝')}</button>
                  <button class="btn btn-primary btn-sm" onclick={() => void acceptPairNotice(n)}>{t('接收')}</button>
                </div>
              {:else if n.kind === 'pairWait'}
                <p class="nb-body">{noticeBody(n)}</p>
                {#if n.sas}
                  <div class="sas-line">
                    <span class="sas-label">{t('核对码')}</span>
                    <span class="sas-code num">{n.sas}</span>
                    <span class="sas-hint">{t('对方屏幕应显示同一串；不一致就取消这次邀请')}</span>
                  </div>
                {/if}
                <div class="nb-acts">
                  <button class="btn btn-secondary btn-sm" onclick={() => void cancelPairWaitNotice(n)}>{t('取消')}</button>
                </div>
              {:else if n.kind === 'link'}
                <div class="consent-info">
                  <span class="f-icon">
                    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="M10 13a5 5 0 0 0 7 0l3-3a5 5 0 0 0-7-7l-1.5 1.5"/><path d="M14 11a5 5 0 0 0-7 0l-3 3a5 5 0 0 0 7 7l1.5-1.5"/></svg>
                  </span>
                  <span class="c-name">{n.from}</span>
                </div>
                <p class="nb-body">{noticeBody(n)}</p>
                <div class="nb-acts">
                  <button class="btn btn-secondary btn-sm" onclick={() => void rejectLinkNotice(n)}>{t('拒绝')}</button>
                  <button class="btn btn-primary btn-sm" onclick={() => void acceptLinkNotice(n)}>{t('接受')}</button>
                </div>
              {:else if n.kind === 'linkWait'}
                <p class="nb-body">{noticeBody(n)}</p>
                <div class="nb-acts">
                  <button class="btn btn-secondary btn-sm" onclick={() => void cancelLinkWaitNotice(n)}>{t('取消')}</button>
                </div>
              {:else if n.kind === 'clip'}
                <div class="consent-info">
                  <span class="f-icon"><Icon name="clipboard" /></span>
                  <span class="c-name">{n.from}</span>
                </div>
                <p class="nb-body">{noticeBody(n)}</p>
                <div class="nb-acts">
                  <button class="btn btn-secondary btn-sm" onclick={() => void rejectClipNotice(n)}>{t('拒绝')}</button>
                  <button class="btn btn-primary btn-sm" onclick={() => void acceptClipNotice(n)}>{t('接受')}</button>
                </div>
              {:else if n.kind === 'invite'}
                <div class="consent-info">
                  <span class="f-icon"><FileIcon name={n.name} isDir={n.isDir} size={16} /></span>
                  <span class="c-name">{n.name}</span>
                </div>
                <div class="nb-acts">
                  <button class="btn btn-secondary btn-sm" onclick={() => void rejectNotice(n)}>{t('拒绝')}</button>
                  <button class="btn btn-primary btn-sm" onclick={() => void acceptNotice(n)}>{t('接收')}</button>
                </div>
              {:else}
                <p class="nb-body">{noticeBody(n)}</p>
                <div class="nb-acts">
                  {#if n.dest}
                    <button class="btn btn-secondary btn-sm" onclick={() => void openNoticeDir(n)}>{t('打开目录')}</button>
                  {/if}
                  <button class="btn btn-secondary btn-sm" onclick={() => confirmNotice(n.inviteId)}>{t('知道了')}</button>
                </div>
              {/if}
            </div>
          {/each}

          <!-- 发送侧：一次推送操作（可能覆盖多台设备）一张卡 —— 和通知同一个形状、同一组、
               同一个铃铛管，因为它也是"右下角的一件事"（"等待对方同意"可以等很久；已绑定
               目标那一档只是一瞬）。**但它不进角标**：本机自己在做的事不算"有事等你"，
               只有有台没成、卡片粘着等「知道了」那一档才进（见 `pushPendingCount`）。
               它排在通知前面：通知贴最下缘（要你看一眼的事优先）。

               多台时多两样东西：**每台一行**（谁成了、谁还在等、谁没成，都逐行写清楚），
               以及那行计数 —— 数字全部来自后端快照（见 `push://batch`），界面不算账。 -->
          {#each pushBatches as b (b.batchId)}
            <div
              class="notif-bubble"
              class:done={batchAllDone(b)}
              in:fly={{ x: 32, duration: MOTION, easing: cubicOut }}
              out:fly={{ x: 32, duration: MOTION }}
            >
              <div class="p-top">
                <span class="nb-title" title={batchTitleFull(b)}>{pushBatchTitle(b)}</span>
                <span class="nb-size num">{pushPercent(b.received, b.total)}%</span>
              </div>
              <div class="p-bar"><i style="width:{pushPercent(b.received, b.total)}%"></i></div>
              <div class="p-meta">
                {#if b.targets.length > 1}
                  <span>{batchCounts(b)}</span>
                {:else}
                  <span>{t('→「{name}」· 局域网', { name: b.targets[0].target })}</span>
                {/if}
                <span class="num">{formatFileSize(b.received)} / {formatFileSize(b.total)}</span>
              </div>

              <!-- 清单里少了的项（链接 / 读不到）：卡片上必须写出来 —— 清单少了东西却不说，
                   用户会以为"就这些"然后推漏（同 `fs_browse::list_dir` 那条注释的道理）。 -->
              {#if b.dest}
                <div class="p-dest">
                  {t('上传到共享项「{share}」{path}', {
                    share: b.dest.shareName || b.dest.shareId,
                    path: b.dest.path ? `/${b.dest.path}` : '',
                  })}
                </div>
              {/if}
              {#if b.skipped > 0}
                <div class="p-skip">{t('已跳过 {n} 项（链接 / 读不到）', { n: b.skipped })}</div>
              {/if}

              {#if b.targets.length > 1}
                <div class="batch-rows">
                  {#each visibleTargets(b) as target (target.inviteId || target.peerId)}
                    <div class="batch-row" class:bad={target.state === 'failed' || target.state === 'rejected'}>
                      <span class={targetDot(target)}></span>
                      <span class="br-name" title={targetName(target)}>{targetName(target)}</span>
                      {#if target.transport === 'localsend'}
                        <span class="ls-badge" title="LocalSend">LS</span>
                      {/if}
                      <span class="br-state">{targetLabel(target, batchPerTarget(b))}</span>
                      {#if target.state === 'queued' || target.state === 'invited' || target.state === 'sending'}
                        <button
                          class="br-x"
                          onclick={() => void cancelSending(target.inviteId)}
                          aria-label={t('取消发送给「{name}」', { name: targetName(target) })}
                          title={t('取消这一台（其余几台照常）')}>✕</button>
                      {/if}
                    </div>
                  {/each}
                  {#if b.targets.length > 5 && !expandedBatches[b.batchId]}
                    <button class="br-more" onclick={() => (expandedBatches = { ...expandedBatches, [b.batchId]: true })}>
                      {t('还有 {n} 台 ▾', { n: b.targets.length - 4 })}
                    </button>
                  {/if}
                </div>
              {/if}

              <div class="nb-acts">
                {#if batchLive(b)}
                  <button class="btn btn-secondary btn-sm" onclick={() => void cancelBatch(b.batchId)}>
                    {b.targets.length > 1 ? t('取消全部') : t('取消')}
                  </button>
                {:else}
                  {#if b.failed > 0 && b.sourcePaths?.length && b.targets.some((x) => x.state === 'failed' || x.state === 'rejected')}
                    <button class="btn btn-primary btn-sm" onclick={() => void retryFailedBatch(b)}>
                      {t('重试失败设备')}
                    </button>
                  {/if}
                  <!-- 只要卡还挂着就一定有出口：`settleBatch` 正常会把已结算的卡收掉，这一颗
                       是最后一道保护 —— 单台卡错过收尾（迟到的快照 / 对账补账）时，绝不允许
                       出现一张既没有「取消」也没有「知道了」的通知。 -->
                  <button class="btn btn-secondary btn-sm" onclick={() => dropBatch(b.batchId)}>{t('知道了')}</button>
                {/if}
              </div>
            </div>
          {/each}
        </div>
      {/if}
    </div>

    <!-- Windows 防火墙首次运行授权（N-06）：按程序路径放行、不绑端口。只在面板展开时画
         （收起态窗口只有 90×90，弹不下）；收起时由悬浮球/托盘角标提示，展开即可看到。 -->
    {#if expanded && firewallPrompt && !firewallPromptHidden}
      <ModalDialog
        id="firewallDialog"
        labelledBy="firewallDialogTitle"
        initialFocus="#firewallAllowBtn"
        onClose={() => void dismissFirewallAccess()}
      >
        <h3 class="d-head" id="firewallDialogTitle">{t('允许局域网访问本机')}</h3>
        <p class="d-desc">{t('Windows 防火墙还没有放行 OrbDrop。允许后，其他设备才能发现并连接本机（规则按程序路径添加，端口变化不受影响）。')}</p>
        {#if firewallError}<p class="d-err">{firewallError}</p>{/if}
        <div class="d-acts">
          <button
            class="btn btn-secondary"
            type="button"
            disabled={firewallBusy || firewallDismissing}
            onclick={() => void dismissFirewallAccess()}
          >{t('稍后')}</button>
          <button
            id="firewallAllowBtn"
            class="btn btn-primary"
            type="button"
            disabled={firewallBusy || firewallDismissing}
            onclick={() => void allowFirewallAccess()}
          >{firewallBusy ? t('等待授权…') : t('允许访问')}</button>
        </div>
      </ModalDialog>
    {/if}

    <!-- Pair dialog overlay -->
    {#if pairState}
      {@const pairTarget = pairState.peerId ? deviceById(pairState.peerId) : null}
      {@const pairTargetChip = pairTarget ? deviceInteractionChip(pairTarget) : null}
      <ModalDialog
        id="pairDialog"
        labelledBy="pairDialogTitle"
        initialFocus={pairState.peerId ? '#pairCodeInput' : '#pairIp'}
        onClose={closePair}
      >
          {#if pairState.peerId}
            <!-- 设备名一律「」框住（本文件里的 toast / 通知标题同此），并排的「推送到「X」」同理 -->
            <h3 class="d-head" id="pairDialogTitle">
              {t('与「{name}」配对', { name: pairState.peerName ?? '' })}<Hint>
                {t('两种方式任选：「发起邀请」由对方在它自己的通知里点「接收」（不需要输入配对码）；或让对方把下方这串码输入到它的 OrbDrop 里。')}
              </Hint>
            </h3>
            {#if pairTarget}
              <div class="pair-target-card" class:is-offline={!pairTarget.online}>
                <span class="pair-target-av tone-{pairTargetChip?.tone ?? 'offline'}">
                  {(deviceDisplayName(pairTarget).trim().charAt(0) || '?').toUpperCase()}
                </span>
                <span class="pair-target-main">
                  <span class="pair-target-name" title={deviceDisplayName(pairTarget)}>{deviceDisplayName(pairTarget)}</span>
                  <span class="pair-target-addr num">{pairTarget.ip && pairTarget.port ? `${pairTarget.ip}:${pairTarget.port}` : t('地址未知')}</span>
                </span>
                {#if pairTargetChip}
                  <span class="state-chip {pairTargetChip.tone}" title={pairTargetChip.label}>
                    <span class="dot {pairTargetChip.dot} {pairTargetChip.solid ? 'solid' : ''}" aria-hidden="true"></span>{pairTargetChip.label}
                  </span>
                {/if}
              </div>
            {/if}
            <button class="btn btn-primary btn-block pair-invite" onclick={() => void invitePair()} disabled={pairState.busy}>
              {t('发起邀请')}
            </button>
            <p class="d-target">{t('或：输入到「{name}」的 OrbDrop', { name: pairState.peerName ?? '' })}</p>
            <div class="code num" class:expired={pairState.remaining === 0}>
              {#each pairState.code as digit}
                <b>{digit}</b>
              {/each}
            </div>
            {#if pairState.remaining > 0}
              <p class="code-hint">{t('剩余 {s}s · 过期后点「刷新配对码」换新码', { s: pairState.remaining })}</p>
            {:else}
              <p class="code-hint">{t('已过期，旧码已作废')}</p>
              <button class="btn btn-secondary btn-sm btn-block" onclick={refreshPairCode} disabled={pairState.busy}>{t('刷新配对码')}</button>
            {/if}
            <div class="field pair-enter">
              <label for="pairCodeInput">{t('输入对方设备上显示的配对码')}</label>
              <div class="path-input">
                <input
                  id="pairCodeInput"
                  class="input num"
                  bind:value={pairState.input}
                  maxlength="6"
                  inputmode="numeric"
                  autocomplete="off"
                  placeholder={t('6 位数字')}
                  onkeydown={(e) => onEnterSubmit(e, () => void confirmPair(), !pairState?.busy)}
                />
                <button class="btn btn-primary" onclick={confirmPair} disabled={pairState.busy}>{t('确认配对')}</button>
              </div>
            </div>
            {#if pairState.error}<p class="d-err">{pairState.error}</p>{/if}
            {#if connectionHelpVisible()}<ConnectionHelp compact onDismiss={hideConnectionHelp} />{/if}
            <div class="d-acts">
              <button class="btn btn-secondary" onclick={copyCode}>{t('复制配对码')}</button>
              <button class="btn btn-secondary" onclick={closePair}>{t('取消')}</button>
            </div>
          {:else}
            <h3 id="pairDialogTitle">{t('配对设备')}</h3>
            <p class="d-desc">{t('输入对方设备的 IP，添加后即可与它配对（跨网段场景）。端口留空会自动扫 3890-3899。')}</p>
            <div class="field">
              <label for="pairIp">{t('对方 IP / IP:端口')}</label>
              <input id="pairIp" class="input num" bind:value={pairState.ip} placeholder="192.168.1.4" onkeydown={(e) => onEnterSubmit(e, () => void addAndPair(), !pairState?.busy)} />
            </div>
            <div class="field pair-port">
              <label for="pairPort">{t('端口（留空自动扫描）')}</label>
              <input id="pairPort" class="input num" bind:value={pairState.port} inputmode="numeric" placeholder="3890-3899" onkeydown={(e) => onEnterSubmit(e, () => void addAndPair(), !pairState?.busy)} />
            </div>
            {#if pairState.error}<p class="d-err">{pairState.error}</p>{/if}
            {#if connectionHelpVisible()}<ConnectionHelp compact onDismiss={hideConnectionHelp} />{/if}
            <div class="d-acts">
              <button class="btn btn-secondary" onclick={closePair}>{t('取消')}</button>
              <button class="btn btn-primary" onclick={addAndPair} disabled={pairState.busy}>{t('添加并配对')}</button>
            </div>
          {/if}
      </ModalDialog>
    {/if}

    <!-- 本机共享项重命名：与移动端 `RenameShareSheet` 同一语义，只改 config 里的显示名。 -->
    {#if renameShareState}
      <ModalDialog
        id="renameShareDialog"
        labelledBy="renameShareTitle"
        initialFocus="#renameShareInput"
        selectInitial
        onClose={closeRenameShare}
      >
        <h3 class="d-head" id="renameShareTitle">{t('重命名共享项')}</h3>
        <p class="d-desc">{t('只改显示名，不会重命名本机上的文件或文件夹。')}</p>
        <div class="field">
          <label for="renameShareInput">{t('名称')}</label>
          <input
            id="renameShareInput"
            class="input"
            maxlength="80"
            bind:value={renameShareState.value}
            autocomplete="off"
            spellcheck="false"
            onkeydown={(e) => { if (e.key === 'Enter') void saveRenameShare(); }}
          />
        </div>
        {#if renameShareState.error}<p class="d-err">{renameShareState.error}</p>{/if}
        <div class="d-acts">
          <button class="btn btn-secondary" onclick={closeRenameShare} disabled={renameShareState.busy}>{t('取消')}</button>
          <button class="btn btn-primary" onclick={() => void saveRenameShare()} disabled={renameShareState.busy}>{t('保存')}</button>
        </div>
      </ModalDialog>
    {/if}

    <!-- 设备备注（F-101）：右键设备行 →「修改备注」。备注**只写本机**
         （`config.toml` 的 `deviceRemarks`），对端看不到、也不改对方的设备名；
         设了备注之后，到处显示成备注本身，只有**局域网设备列表**那一行写「备注(设备名)」。
         留空保存 = 清除这一条（与「清除备注」同一件事）。 -->
    {#if remarkState}
      <ModalDialog
        id="remarkDialog"
        labelledBy="remarkDialogTitle"
        initialFocus="#remarkInput"
        selectInitial
        onClose={closeRemark}
      >
          <h3 class="d-head" id="remarkDialogTitle">{t('设备备注')}<Hint>
            {t('备注是你给这台设备起的名字，只保存在本机（config.toml），不会发给对端，也不改对方自己的设备名。设好之后局域网设备列表那一行显示成「备注(设备名)」，其余地方（会话列表与标题、标签栏、收件人选择框、文件卡片与通知）只写备注本身；名字太长时把鼠标放上去能看全。备注跟着设备走，不跟地址走 —— 换网段、重新配对之后它还在；留空保存即清除。')}
          </Hint></h3>
          <p class="d-desc">{t('当前设备名：{name}', { name: remarkState.rawName })}</p>
          <div class="field">
            <label for="remarkInput">{t('备注')}</label>
            <input
              id="remarkInput"
              class="input"
              bind:value={remarkState.value}
              maxlength="24"
              placeholder={t('例如：客厅台式机')}
              autocomplete="off"
              spellcheck="false"
              onkeydown={(e) => { if (e.key === 'Enter') void saveRemark(); }}
            />
          </div>
          {#if remarkState.error}<p class="d-err">{remarkState.error}</p>{/if}
          <div class="d-acts">
            {#if remarkState.saved}
              <button class="btn btn-secondary" onclick={() => void clearRemark()} disabled={remarkState.busy}>{t('清除备注')}</button>
            {/if}
            <button class="btn btn-secondary" onclick={closeRemark}>{t('取消')}</button>
            <button class="btn btn-primary" onclick={() => void saveRemark()} disabled={remarkState.busy}>{t('保存')}</button>
          </div>
      </ModalDialog>
    {/if}

    {#if shareSettingsId}
      <ShareSettingsDialog
        shareId={shareSettingsId}
        onClose={() => (shareSettingsId = null)}
        onToast={toast}
      />
    {/if}

    {#if trashDialog}
      <ShareTrashDialog
        open={true}
        shareId={trashDialog.shareId}
        shareName={trashDialog.shareName}
        filterRelPath={trashDialog.relPath}
        onClose={() => (trashDialog = null)}
        onToast={toast}
      />
    {/if}

    {#if deviceShareSettingsPeerId}
      <DeviceShareSettingsDialog
        peerId={deviceShareSettingsPeerId}
        onClose={() => (deviceShareSettingsPeerId = null)}
        onToast={toast}
      />
    {/if}

    {#if chatSearchKey !== null}
      <ChatSearchDialog
        convoKey={chatSearchKey}
        onClose={closeChatSearch}
        onPick={pickChatSearch}
      />
    {/if}

    {#if chat.getRecipientReq()}
      <RecipientDialog />
    {/if}
    {#if historyPanel}
      <UpdateHistory
        open={historyPanel.open}
        title={historyPanel.title}
        subtitle={historyPanel.path}
        isDir={historyPanel.isDir}
        loading={historyPanel.loading}
        error={historyPanel.error}
        entries={historyPanel.entries}
        onClose={closeHistory}
        onSelect={(path, name) => void openHistoryFile(path, name)}
        onBack={historyPanel.parent ? () => void backHistoryDir() : undefined}
/>
    {/if}

    {#if blockedDevicesOpen}
      <BlockedDevicesDialog onClose={() => (blockedDevicesOpen = false)} onToast={toast} />
    {/if}
    {#if clipboardSyncOpen}
      <ClipboardSyncDialog onClose={() => (clipboardSyncOpen = false)} onToast={toast} />
    {/if}

    <!-- 应用内确认框：删除共享项文件/文件夹等动作走这里（系统 `ask` 已移除）。 -->
    <ConfirmDialog
      open={!!confirmState}
      title={confirmState?.title ?? ''}
      message={confirmState?.message ?? ''}
      confirmLabel={confirmState?.confirmLabel}
      cancelLabel={confirmState?.cancelLabel}
      danger={confirmState?.danger ?? false}
      onConfirm={() => settleConfirm(true)}
      onCancel={() => settleConfirm(false)}
    />

    <!-- 文件选择框：文件与文件夹在同一个框里混选，选中项跨目录累积。推送与「添加共享项」
         都用它 —— 开成什么样由 `picker` 这个请求对象决定（`closePicker` 关掉它）。 -->
    {#if picker}
      <FilePicker
        title={picker.title}
        sub={picker.sub}
        confirmLabel={picker.confirmLabel}
        onConfirm={picker.onConfirm}
        onClose={closePicker}
      />
    {/if}

  </section>
</aside>

<!-- 瞬时提示层：必须挂在 `.orb-stage` 之外。舞台是 z-index 20 的层叠上下文，留在里面
     就压不过舞台外的右键菜单（60）与悬停说明（100）；挂到顶层后这里是真正的最上层。
     位置仍贴着面板 footer 上缘（面板四周 slack + footer 高，两个数都来自 App 的测量）。
     只有面板开着才会有点（`toast()` 在收起态直接丢弃），所以收起时这一层是空的；
     它也不吃点击，压住什么都不会挡操作。容器常驻（不随提示有无增删）——
     `aria-live` 区域要先在 DOM 里，后插进来的内容才会被读屏播报。 -->
<div
  class="toast-stack"
  role="status"
  aria-live="polite"
  style="--panel-slack: {PANEL_SLACK}px; --foot-h: {footH}px"
>
  {#each toasts as t (t.id)}
    <div class="toast" class:leaving={t.leaving} title={t.msg}>
      <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round">
        <path d="M12 3v12M7 10l5 5 5-5M5 19h14"/>
      </svg>
      <span class="toast-msg">{t.msg}</span>
    </div>
  {/each}
</div>

<!-- 悬停说明的气泡层：必须挂在 `.orb-stage` 之外 —— 面板里的滚动容器会裁掉它，
     对话框的 `backdrop-filter` 还会把 `position: fixed` 改成相对对话框定位。 -->
<HintLayer />

<!-- Context menu -->
{#if ctxState}
  {#if lsCtx}
    <!-- scrim：点空白关菜单（与 `ContextMenu` 自己那份 pointerdown 同一个手感）。 -->
    <button
      type="button"
      aria-label={t('关闭')}
      style="position:fixed;inset:0;z-index:59;background:transparent;border:0;padding:0"
      onclick={hideCtx}
      oncontextmenu={(e) => { e.preventDefault(); hideCtx(); }}
    ></button>
    <div
      class="ctx show"
      style="left:{Math.max(8, Math.min(ctxState.x, window.innerWidth - 190))}px; top:{Math.max(8, Math.min(ctxState.y, window.innerHeight - 150))}px"
      role="menu"
      tabindex="-1"
    >
      <button class="ctx-item" onclick={ctxLocalSendFiles}>
        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3v12M7 10l5 5 5-5M5 19h14"/></svg>
        {t('发送文件')}
      </button>
      <button class="ctx-item" title={lsCtxDevice?.remark ?? undefined} onclick={ctxRemark}>
        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="M4 5h16M4 10h10M4 15h16M4 20h7"/></svg>
        {t('修改备注')}
        {#if lsCtxDevice?.remark}<span class="ctx-current">{lsCtxDevice.remark}</span>{/if}
      </button>
      <div class="ctx-sep"></div>
      <button class="ctx-item danger" onclick={ctxForget}>
        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13M10 11v6M14 11v6"/></svg>
        {t('从列表移除')}
      </button>
      <button class="ctx-item danger" onclick={ctxBlockDevice}>
        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><path d="M5.5 5.5l13 13"/></svg>
        {t('拉黑设备')}
      </button>
    </div>
  {:else}
    <ContextMenu
      x={ctxState.x}
      y={ctxState.y}
      kind={ctxState.kind}
      shareId={ctxState.shareId}
      path={ctxState.path}
      isDir={ctxState.isDir}
      deviceState={ctxState.deviceState}
      deviceOnline={ctxState.deviceOnline}
      deviceNeedsPair={ctxState.deviceNeedsPair}
      deviceRemark={ctxState.deviceId ? deviceById(ctxState.deviceId)?.remark ?? null : null}
      peerName={ctxState.peerId ? chat.deviceNameOf(ctxState.peerId) : undefined}
      bcAvailable={bcMenu.available}
      bcLeftLabel={bcMenu.leftLabel}
      bcLeftExists={bcMenu.leftExists}
      bcCompareLabel={bcMenu.compareLabel}
      bcCompareEnabled={bcMenu.compareEnabled}
      chatSel={!!ctxState.chatSel}
      chatQuote={ctxState.chatQuote === true}
      chatImage={!!ctxState.chatImagePath}
      chatSticker={!!ctxState.chatStickerPath}
      convoBrowse={ctxState.convoBrowse === true}
      convoThread={ctxState.convoThread === true}
      convoBc={ctxState.convoBc === true}
      orbExpanded={expanded}
      orbOnline={isLocalOnline()}
      orbShape={orbShape}
      compact={ctxState.orb === true}
      pending={ctxState.orb === true && ctxState.placed === false}
      pinned={ctxState.orb === true}
      onClose={hideCtx}
      onToast={toast}
      onDownload={ctxDownload}
      onOpen={ctxOpen}
      onOpenLocal={ctxOpenLocalEntry}
      onDeleteEntry={ctxState.kind === 'peer' && ctxState.writeAllowed === false ? undefined : () => void ctxDeleteEntry()}
      onInboxOpen={() => void ctxInboxOpen()}
      onInboxOpenFolder={() => void ctxInboxOpenFolder()}
      onInboxCopy={() => void ctxInboxCopy()}
      onInboxDelete={() => void ctxInboxDelete()}
      onCopy={ctxCopy}
      onCopyUrl={ctxShareBroadcastOn ? ctxCopyUrl : undefined}
      onShareSettings={ctxState.kind === 'share' && !ctxState.orb ? ctxOpenShareSettings : undefined}
      onDeviceShareSettings={ctxDeviceShareSettingsTarget ? ctxOpenDeviceShareSettings : undefined}
      onRenameShare={ctxState.kind === 'share' && !ctxState.path && !ctxState.orb ? ctxRenameShare : undefined}
      shareBroadcast={ctxShareRoot?.broadcastEnabled === true}
      shareBroadcastDisabled={!!ctxShareRoot && shareUnavailable(ctxShareRoot)}
      onToggleBroadcast={ctxShareRoot ? ctxToggleBroadcast : undefined}
      onRemove={ctxRemove}
      onMoveShareUp={ctxShareCanMoveUp ? () => void ctxMoveShare(-1) : undefined}
      onMoveShareDown={ctxShareCanMoveDown ? () => void ctxMoveShare(1) : undefined}
      onConnect={ctxConnect}
      onDisconnect={ctxDisconnect}
      onPair={ctxPair}
      onUnpair={ctxUnpair}
      onForget={ctxForget}
      onBlock={ctxState.kind === 'device' ? ctxBlockDevice : undefined}
      onRemark={ctxRemark}
      onMessage={ctxMessage}
      onChatCopy={ctxChatCopy}
      onChatResend={ctxState.chatResend ? ctxChatResend : undefined}
      onChatQuote={ctxChatQuote}
      onChatSticker={ctxChatSticker}
      onOrbPanel={ctxOrbPanel}
      onOrbOnline={ctxOrbOnline}
      onOrbShape={() => void ctxOrbShape()}
      onOrbSettings={ctxOrbSettings}
      onConvoFiles={ctxConvoFiles}
      onConvoSearch={ctxState.kind === 'convo' && ctxState.convoKey ? () => openChatSearch(ctxState?.convoKey ?? '') : undefined}
      onConvoExport={ctxState.kind === 'convo' && ctxState.convoKey ? () => void ctxConvoExport() : undefined}
      onConvoEdit={ctxConvoEdit}
      onConvoUpgrade={() => void ctxConvoUpgrade()}
      onConvoClear={() => void ctxConvoClear()}
      onConvoExit={() => void ctxConvoExit()}
      onPeerDownload={ctxPeerDownload}
      onPeerOpen={ctxPeerOpen}
      onPeerOpenFolder={ctxPeerOpenFolder}
      onPeerForceWriteback={ctxState.kind === 'peer' && ctxState.writeAllowed === false ? undefined : ctxPeerForceWriteback}
      onShareHistory={ctxShareHistory}
      onShareTrash={ctxState.kind === 'share' && !ctxState.path && !ctxState.orb ? ctxOpenShareTrash : undefined}
      shareTrashCount={ctxState.trashCount ?? null}
      onShareVersions={ctxState.kind === 'share' && ctxState.path && !ctxState.orb ? ctxOpenShareVersions : undefined}
      onPeerUpload={ctxState.kind === 'peer' && ctxState.writeAllowed === false ? undefined : ctxPeerUpload}
      onBcCompare={ctxBcCompare}
      onBcAddLeft={() => void ctxBcPlaceLeft()}
    />
  {/if}
{/if}
