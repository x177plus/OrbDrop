/**
 * 移动端的视图层状态：**只放"界面自己的"状态与跨 tab 复用的动作**，业务数据一律来自共享层
 * （`$lib/stores/*` 与 `$lib/api`）。
 *
 * 分工是刻意的：
 * - 会话、设备、设置这些"真相"在共享 store 里，移动端**不重算**（桌面端与移动端必须说同一句话）；
 * - 这个文件只补两件共享层还没有的事：移动端自己的导航/分段状态，以及收件目录、对端浏览
 *   这类"移动端才有的视图"，后者的数据来自后端命令。
 */
 import * as api from "$lib/api";
import type { LiveProbeState } from "$lib/api";
import type { AndroidShareState, ChatFileMsg, ChatQuote, InboxEntry, InstalledApp, LocalPick, PeerShareItem, PickedFile, PushBatch } from "$lib/types";
import * as chat from "$lib/stores/chat.svelte";
import * as devices from "$lib/stores/devices.svelte";
 import { canSendAsImageMessage } from "$lib/composer";
 import { allowStaticOnlyBatch, planSendFile, probePaths, resolvePairedLiveEntry } from "$lib/liveSend";
 import { invalidatePeerTree } from "$lib/treeCache";
 import { t } from "$lib/i18n.svelte";
import type { IconName } from "$lib/icons";

// ── 导航 ────────────────────────────────────────────────────────────────────

export type TabId = "convos" | "files" | "devices" | "settings";

/** 四个 tab 的键：与 `#/<id>` 路由段、底栏顺序一一对应。 */
const TABS: TabId[] = ["convos", "files", "devices", "settings"];

let tab = $state<TabId>("convos");

export function currentTab(): TabId {
  return tab;
}

export function setTab(next: string): void {
  tab = (TABS as string[]).includes(next) ? (next as TabId) : "convos";
}

/** 文件页的三段：收件（含进行中的传输）/ 本机共享 / 浏览对端。 */
export type FilesSeg = "inbox" | "local" | "browse";

let filesSeg = $state<FilesSeg>("inbox");

export function currentSeg(): FilesSeg {
  return filesSeg;
}

/** 分段切换前通知外壳保存当前滚动区（分段切换会同步重建子树，滚动会被浏览器重置）。 */
let beforeSegChange: (() => void) | null = null;

export function setBeforeSegChange(fn: (() => void) | null): void {
  beforeSegChange = fn;
}

export function setSeg(next: FilesSeg): void {
  if (next === filesSeg) return;
  beforeSegChange?.();
  filesSeg = next;
}

/**
 * 「所有文件访问」的状态（Android 11+ 才有）。
 *
 * 放在移动端 store 而不是某个组件里：文件页的「本机」段与路径选择器都要读它，授权页回来
 * 之后两边得同时看到新状态。`null` = 还没读过；读失败也按 `null` 处理（界面只显示"正在读取"，
 * 不会谎报"未授权"）。
 */
let shareAccess = $state<AndroidShareState | null>(null);

export function getShareAccess(): AndroidShareState | null {
  return shareAccess;
}

export async function refreshShareAccess(): Promise<void> {
  try {
    shareAccess = await api.androidShareState();
  } catch {
    shareAccess = null;
  }
}

/** 打开系统的「所有文件访问」页；结果由调用方在 `visibilitychange` 里重读。 */
export async function requestShareAccess(): Promise<void> {
  await api.requestAndroidShareAccess();
}

/** 会话页开着时返回它的键（键的合法性由共享 store 判定，见 `chat.activeThread`）。 */
export function openChatKey(): string | null {
  return chat.activeThread()?.key ?? null;
}

/**
 * 路由：用 hash 是因为它同时白拿了"系统返回键 = 退一层"这条链（webview 的历史栈），
 * 不需要自己维护一份栈。
 *
 * 外壳与各 tab 都从这里走 —— tab 里直接写 `location.hash` 会让"哪一层能退"散在四处。
 */
export function navigateTab(id: TabId): void {
  location.hash = `#/${id}`;
}

export function navigateChat(key: string): void {
  location.hash = `#/chat/${encodeURIComponent(key)}`;
}

/** 从会话页退回会话列表（安卓返回键与 header 左侧那颗都用它）。 */
export function navigateBackToList(): void {
  location.hash = `#/${tab}`;
}

/**
 * 打开与一台设备的会话（设备行的「发消息」、设备操作底板那一项、新建会话底板都走这一条）。
 *
 * 只拨 hash：会话页只在 `#/chat/<键>` 上挂，由 `MobileApp` 的 `sync` 在路由变化时统一
 * `openConversation` —— 调用方与路由不再各初始化一次（避免重算未读起点 / 重复补拉）。
 */
export function openChat(peerId: string): void {
  navigateChat(chat.deviceKey(peerId));
}

// ── 提示条 ──────────────────────────────────────────────────────────────────

export interface Toast {
  id: number;
  text: string;
  icon?: IconName;
  /** 正在淡出（`.leaving`）：先挂上去，再移除。 */
  leaving: boolean;
}

let toasts = $state<Toast[]>([]);
let toastSeq = 0;

export function getToasts(): Toast[] {
  return toasts;
}

/** 一条提示：先显示，再淡出。同一时刻最多留 3 条（更早的直接让位）。 */
export function toast(text: string, icon?: IconName): void {
  const id = ++toastSeq;
  toasts = [...toasts, { id, text, icon, leaving: false }].slice(-3);
  setTimeout(() => {
    toasts = toasts.map((t) => (t.id === id ? { ...t, leaving: true } : t));
    setTimeout(() => {
      toasts = toasts.filter((t) => t.id !== id);
    }, 260);
  }, 2600);
}

/** 动作失败时统一出口：提示原文（后端已经写好了给人看的话），不吞、不改写。 */
export function failed(what: string, e: unknown): void {
  toast(
    t("{what}失败：{error}", {
      what,
      error: e instanceof Error ? e.message : String(e),
    }),
  );
}

/**
 * 「正在准备」那条**不会自己消失**的提示（`null` = 没有）。
 *
 * 选目录是唯一需要它的一档：系统选择器关掉之后，原生还要把整棵树拷进缓存才回话 —— 一个几千项
 * 的相册可以走上好一会儿，而普通 toast 2.6 秒就没了。它由「＋」那条路发起与收尾（见
 * `pickAttach`），`Toasts.svelte` 只负责画；不做成通用 busy 状态是因为其余动作都有进度条或
 * 者回话很快，"转圈"反而会让人以为卡住。
 */
let busy = $state<string | null>(null);

export function busyText(): string | null {
  return busy;
}

function setBusy(text: string | null): void {
  busy = text;
}

// ── 收件目录（移动端才有的视图）──────────────────────────────────────────────

let inbox = $state<InboxEntry[]>([]);
let inboxLoading = $state(false);
let inboxError = $state<string | null>(null);
/** 收件目录内容变化（删除/刷新）的版本号：已展开的移动端收件树据此重拉自己那一层。 */
let inboxRevision = $state(0);

export function getInbox(): InboxEntry[] {
  return inbox;
}

export function getInboxRevision(): number {
  return inboxRevision;
}

export function inboxState(): { loading: boolean; error: string | null } {
  return { loading: inboxLoading, error: inboxError };
}

export async function loadInbox(): Promise<void> {
  inboxLoading = true;
  inboxError = null;
  try {
    inbox = await api.listInbox();
    inboxRevision += 1;
  } catch (e) {
    inboxError = e instanceof Error ? e.message : String(e);
  } finally {
    inboxLoading = false;
  }
}

export async function deleteInboxEntry(path: string): Promise<void> {
  await api.deleteInboxEntry(path);
  // 收件里删掉的这份副本，浏览页可能还记着「已下载」：把指向它的那些状态一并收掉，
  // 否则那一行还打着勾，点一下只会得到一句"文件不存在"。
  forgetBrowseDownloadsAt(path);
  await loadInbox();
}

/**
 * 「保存到手机」：把收件 / 会话里的一份文件**复制**进系统的相册 / 音乐 / 下载。
 *
 * 为什么需要它：收件、会话图片、暂存全在应用私有目录（`/data/user/0/<包名>/…`）里 ——
 * 相册搜不到、微信/邮件这类"挑一张图"的选择器也挑不到。`openPath` 只解决"用别的应用打开
 * 这一份"，解决不了"让别的应用看见并用它"。复制出来的是一份**独立副本**：删收件里的原件
 * 不影响它，反过来也一样。
 *
 * 两条路都在原生侧（见 `ExportFilePlugin.kt`）：Android 10+ 直接写 MediaStore，不用权限；
 * 9 及以下开系统的「保存到」对话框（SAF，也不用权限），用户在对话框里取消 = 正常操作，
 * 这里**不提示、不报错**（`saved:false`）。
 *
 * `name` 必须传界面上的显示名：会话图片在盘上是封装过的 `chat-vault/blobs/<id>.bin`，
 * 后端会解封装并按这个名字落盘 —— 少了它，相册里就会是一个打不开的 `.bin`。
 */
export async function saveToPhone(path: string, name?: string): Promise<void> {
  try {
    const result = await api.saveFileToPhone(path, name);
    if (!result.saved) return;
    if (result.place === "gallery") toast(t("已保存到相册"), "download");
    else if (result.place === "music") toast(t("已保存到音乐"), "download");
    else if (result.place === "downloads") toast(t("已保存到下载"), "download");
    else toast(t("已保存"), "download");
  } catch (e) {
    failed(t("保存"), e);
  }
}

// ── 待接收 / 传输中（从会话的文件消息里筛）────────────────────────────────────

/** 一条待接收的推送：会话里那条 `pending` 的文件消息 + 它在哪条会话里。 */
export interface PendingInvite {
  key: string;
  peerId: string;
  msg: ChatFileMsg;
}

/**
 * 还没处理的推送邀请。
 *
 * 数据来自会话 store —— 推送邀请在会话里就是一条文件消息（`inviteState === 'pending'`），
 * 移动端不再单独记一份（桌面端那张气泡卡也是这么来的）。
 */
export function pendingInvites(): PendingInvite[] {
  const out: PendingInvite[] = [];
  for (const row of chat.convoRows()) {
    if (row.mode !== "direct") continue;
    for (const item of chat.itemsOf(row.key)) {
      if (item.kind === "file" && item.inviteState === "pending") {
        out.push({ key: row.key, peerId: item.peerId, msg: item });
      }
    }
  }
  return out;
}

/** 正在动的传输（发出去的还在传、或收进来的还在写盘）。 */
export interface TransferRow {
  id: string;
  name: string;
  isDir: boolean;
  /** `out` = 本机发出去的，`in` = 本机在接收。 */
  dir: "in" | "out";
  /**
   * 这一行"跟谁有关"：**发出去的**是收件方（一台就写名字、多台写「N 台设备」—— 一条文件消息
   * 的 `peerId` 是空的，那是"每台各存一份"留下的，不是"没有收件人"）；**收进来的**是发送方。
   */
  who: string;
  /** 0–100。 */
  pct: number;
  /** 已收/已发字节与总量（接收侧才准）。 */
  received: number;
  total: number;
  /** 展示用的状态串（`stores/chat` 已经写好了文案，这里不另写一套）。 */
  status: string;
}

export function activeTransfers(): TransferRow[] {
  const rows: TransferRow[] = [];
  for (const row of chat.convoRows()) {
    for (const item of chat.itemsOf(row.key)) {
      if (item.kind !== "file") continue;
      const sending = item.sending;
      const receiving = item.inviteState === "accepted";
      if (!sending && !receiving) continue;
      // 发出去那条的收件方要看**这次推送的目标**（`perTargets`）：文件消息是按对端存的，
      // 单条记录上的 `peerId` 因此是空串（那是"每台各存一份"留下的空位，不是"没有收件人"）。
      const targets = item.perTargets ?? [];
      rows.push({
        id: item.id,
        name: item.name,
        isDir: item.isDir,
        dir: sending ? "out" : "in",
        who:
          sending && targets.length > 1
            ? t("{n} 台设备", { n: targets.length })
            : chat.deviceNameOf((sending ? targets[0]?.peerId : item.peerId) ?? ""),
        pct: item.pct,
        received: item.received,
        total: item.bytes,
        status: chat.fileTransferStatusText(item),
      });
    }
  }
  return rows;
}

/** 接收 / 拒绝一条推送邀请。两件事都要落到后端，再让会话 store 更新那条消息的状态。 */
export async function answerInvite(msg: ChatFileMsg, accept: boolean): Promise<void> {
  try {
    if (accept) await api.acceptPush(msg.inviteId);
    else await api.rejectPush(msg.inviteId);
  } catch (e) {
    failed(t(accept ? "接收" : "拒绝"), e);
  }
}

/**
 * 点会话里那条**正在接收**的文件气泡右侧的圆环：进行中 → 暂停，已暂停 → 继续。
 *
 * 后端那道闸与「浏览」下载共用一套（`DownloadControl`）：只让接收循环在下一块之前停住，
 * 已收字节与 `.orbdrop-part` 都留着，继续就是同一条任务接着拉。暂停状态只在内存里
 * （`chat.invitePaused`），与浏览下载同一档 —— 重启后接收自己按续传记录接着跑。
 *
 * 先翻界面再发命令：圆环要在按下的那一帧就变；后端回 `false`（这条接收这一轮已经收尾，
 * 或者正处在两轮重试之间）时**安静地翻回去** —— 终局/重试各有自己的事件，这里再报一句
 * "已不在接收中"只会和"接收中"那张卡自相矛盾。
 */
export async function toggleReceivePause(msg: ChatFileMsg): Promise<void> {
  if (!msg.inviteId || msg.inviteState !== "accepted") return;
  const before = chat.invitePaused(msg.inviteId);
  const want = !before;
  chat.setInvitePaused(msg.inviteId, want);
  try {
    const ok = await api.setPushReceivePaused(msg.inviteId, want);
    if (!ok) {
      // 闸门已经没了（这一轮收尾，或正处在两轮重试之间）：**一律退回"未暂停"**。
      // 退回 `before` 的话，"暂停中点继续却碰上重试空档"会把界面永久留在「已暂停」，
      // 而下一轮重试其实会自己接着收。
      chat.setInvitePaused(msg.inviteId, false);
      return;
    }
    // 命令往返途中这条可能已经收完（`push://done` 先到）：那时不再补一句"已暂停"。
    if (chat.inviteReceiving(msg.inviteId)) {
      toast(t(want ? "已暂停接收" : "已继续接收"), want ? "stop" : "download");
    }
  } catch (e) {
    chat.setInvitePaused(msg.inviteId, before);
    failed(t(want ? "暂停接收" : "继续接收"), e);
  }
}

/**
 * 点自己发出去那条文件气泡右侧的停止圆环：取消这条推送。
 *
 * 与桌面端同一个判据：一对一（含群发副本躺在 1:1 里那一档）只撤**这一台**；群发 / 群聊
 * 那条气泡代表整批，走 `cancel_push_batch`（后端逐台撤、只动还在等 / 在传的）。界面不用
 * 自己改状态：`push://batch` 随后会把这条落成「已取消」/ 整批里少一台。
 */
export async function stopOutgoingFile(msg: ChatFileMsg): Promise<void> {
  if (!msg.fromMe) return;
  const thread = chat.activeThread();
  const peerId = thread?.mode === "direct" ? thread.participants[0] : "";
  const invites = chat.outgoingWaitingInvites(msg, peerId);
  if (invites.length === 0) return;
  try {
    if (!peerId && msg.batchId) {
      await api.cancelPushBatch(msg.batchId);
      return;
    }
    for (const inviteId of invites) await api.cancelPush(inviteId);
  } catch (e) {
    failed(t("停止发送"), e);
  }
}

// ── 会话里的那颗「＋」：选图片 / 选文件 / 选应用（F-118、F-119）────────────────────

/**
 * 刚选好、等着落进输入区的那几张图（`null` = 没有）。
 *
 * **为什么要过 store 这一道**：选图片是由会话里那颗「＋」的菜单发起的，而"把图插进输入框"
 * 只有会话子屏做得到（`contenteditable` 那个元素在它手上，见 `ChatScreen.svelte`）。菜单因此
 * 只把结果放这儿，由会话子屏取走 —— 比让 store 攥着一个 DOM 回调干净，也比让菜单自己去
 * `querySelector` 找那个输入框牢靠。
 *
 * **带着 `key` 一起存**：等结果回来时用户可能已经退到别的会话去了（选图那一步在系统选择器
 * 里，可能停留很久）。那几张图只属于当时那条会话 —— 键对不上就谁也不插（子屏取的时候核对）。
 */
let pendingImages = $state<{ key: string; files: PickedFile[] } | null>(null);

/** 会话子屏取走属于自己那条会话的待插图片（取走即清空；不是自己那条就原封不动）。 */
export function takePendingImages(key: string): PickedFile[] | null {
  const held = pendingImages;
  if (!held || held.key !== key) return null;
  pendingImages = null;
  return held.files;
}

/**
 * 那颗「＋」选了之后要走的路：图片进输入区当草稿，文件 / 文件夹当场推送。
 *
 * **三条路的语义不同，所以是三项而不是一个框**：图片先进输入区，发送时在 OrbDrop 里是
 * 图片消息、在 LocalSend 里是一条图片消息（线上走文件传输）；文件与文件夹是**推送**（对端收到
 * 一张「接收 / 拒绝」卡）—— 文件夹只是清单里有一整棵相对路径，线上协议与单文件同一条。
 * 混在一个框里让用户猜"我选的这张图会被当成哪一种"，不如让他自己挑。
 *
 * 目标会话就是**此刻开着的那条**（与桌面端 `chatSendFiles` 同一条判据）——「＋」只长在会话
 * 子屏上，没有会话时这个动作根本不会被调到。
 *
 * 选目录时 `busy` 一直挂到原生把整棵树拷完（见 `busyText`）：系统选择器关掉到 `pickFiles`
 * 回话之间没有任何别的反馈，几千项能走很久。
 */
export async function pickAttach(kind: "image" | "file" | "folder"): Promise<void> {
  const thread = chat.activeThread();
  if (!thread) return;
  // 入口在第一次 await（系统选择器）之前捕获开关：选图/选文件期间切换不影响本批策略。
  const sendLive = chat.liveSendEnabled();
  let files: PickedFile[];
  const folder = kind === "folder";
  if (folder) setBusy(t("正在准备文件夹…"));
  try {
    files = await api.pickFiles(kind);
  } catch (e) {
    failed(folder ? t("选择文件夹") : t("选择文件"), e);
    return;
  } finally {
    setBusy(null);
  }
  // 取消（空表）什么都不做：用户反悔是正常操作，不该看到任何提示。
  if (files.length === 0) return;
  // 目录里个别子项读不到时原生会跳过并计数：少了东西必须说出来，不能让他以为整棵都发了。
  const skipped = files.reduce((n, f) => n + (f.skipped || 0), 0);
  if (skipped > 0) {
    toast(t("准备文件夹时跳过了 {n} 项（读不到）", { n: skipped }));
  }
  if (kind === "image") {
    // 两条协议都先把图放进输入区（和桌面端粘贴同一条路）；点发送才真正发出去。
    pendingImages = { key: thread.key, files };
    return;
  }
  await sendFilesToConvo(
    thread,
    files.map((f) => ({ path: f.path, name: f.name, size: f.size, isDir: f.isDir, mime: f.mime })),
    sendLive,
  );
}

/**
 * 要推送的一项：本机路径 + 会话里那条气泡显示的名字 + 字节数。
 *
 * `rename` = 这个名字**只是给对端看的**（本机那份文件的真名不是它）：只有「应用」那一项会
 * 置它 —— 源是 `/data/app/…/base.apk`，落盘名该是
 * `应用名_versionName(versionCode)_包名.apk`（见 `transfer::manifest_for_named_paths`）。
 */
interface PushItem {
  path: string;
  name: string;
  size: number;
  /** 这一项是一整棵目录（选「文件夹」时唯一的那一项）。 */
  isDir?: boolean;
  /**
   * 这个名字**只是给对端看的**（本机那份文件的真名不是它）：只有「应用」那一项会置它 ——
   * 源是 `/data/app/…/base.apk`，落盘名该是
   * `应用名_versionName(versionCode)_包名.apk`（见 `transfer::manifest_for_named_paths`）。
   */
  rename?: boolean;
  /** 系统声明的 MIME（只透传，探测/发送一律按内容与开关策略）。 */
  mime?: string;
  /** 重发旧记录时保留原引用回复。 */
  quote?: ChatQuote | null;
}

/**
 * 重发一条本机发出的文件消息：按**当前会话**的参与者重新推一次，旧的记录不动。
 *
 * 源路径可能已经变了（文件被移动/删除）—— 现问一次 `path_picks` 拿新的类型/大小，再交给
 * 同一个 `sendFilesToConvo`；不存在时后端 `push_paths` 会拒绝并原样报错。
 */
export async function resendFileMessage(item: ChatFileMsg): Promise<void> {
  const thread = chat.activeThread();
  if (!thread || !chat.canResendFile(item)) return;
  // 重发按**当前**「发送实况照片」策略执行；在第一次 await 前捕获，期间切换不影响本次重发。
  const sendLive = chat.liveSendEnabled();
  let picks;
  try {
    picks = await api.pathPicks([item.path]);
  } catch (e) {
    failed(t("重发"), e);
    return;
  }
  const pick = picks[0];
  if (!pick) {
    toast(t("源文件不存在"), "x");
    return;
  }
  await sendFilesToConvo(
    thread,
    [
      {
        path: item.path,
        name: item.name,
        size: pick.size,
        isDir: pick.isDir,
        rename: pick.name !== item.name,
        quote: item.quote ?? null,
      },
    ],
    sendLive,
  );
}

/**
 * 把这几份东西推送到这条会话的每一台设备（一对一就是那一台）。
 *
 * 与桌面端 `App.svelte` 的 `chatSendFiles` → `pushPicked` 是同一套：收件人取自这条会话的
 * 参与者，群发那条会话把这批文件记进自己的记录（`chatBatchId`），群聊同样是"拿群成员当收件人
 * 跑一次多目标推送"、本机这条记录挂 `groupId`（群里发文件没有单独的后端命令）。
 *
 * OrbDrop 设备离线也能推：后端先排队等它上线（源文件变了就取消）；LocalSend 仍需在线。
 * 一台都推不了（全是离线 LocalSend / 设备不在表里）时当场说清楚。
 */
export async function sendFilesToConvo(
  thread: chat.ConvoThread,
  files: PushItem[],
  sendLive = chat.liveSendEnabled(),
): Promise<void> {
  if (thread.mode === "group") {
    const missing = chat.missingGroupMembers(thread.key);
    if (missing.length) {
      toast(t("群成员不在设备列表中，无法发送文件：{names}", { names: missing.join(t("、")) }));
      return;
    }
  }
  const peers = devices.devicesById(thread.participants);
  const live = peers.filter((d) => d.online || d.transport !== "localsend");
  if (live.length === 0) {
    toast(
      peers.length === 1
        ? t("「{name}」不在网上，文件未发送", { name: devices.deviceShortName(peers[0]) })
        : t("所选设备都不在网上，文件未发送"),
    );
    return;
  }
  const items: LocalPick[] = files.map((f) => ({ path: f.path, name: f.name, isDir: f.isDir === true, size: f.size }));
  const orbIds = live.filter((d) => d.transport !== "localsend").map((d) => d.id);
  const lsIds = live.filter((d) => d.transport === "localsend").map((d) => d.id);
  const chatBatchId = thread.mode === "broadcast" ? thread.id : "";
  const groupId = thread.mode === "group" ? thread.id : "";
  let firstError: unknown = null;
  let queuedAny = false;
  if (orbIds.length > 0) {
    // 只有 OrbDrop 目标才探测：每个非目录文件都交给 live_probe（不看扩展名、
    // 不沿用旧 live 标记）；LocalSend 目标走下面的独立原路径批，不探测/不静态化。
    const orbPaths = files.map((f) => f.path);
    const orbSizes = files.map((f) => f.size);
    const states: LiveProbeState[] = files.map(() => "still");
    const paired: boolean[] = files.map(() => false);
    const probeIdx = files.map((f, i) => (!f.isDir ? i : -1)).filter((i) => i >= 0);
    if (probeIdx.length > 0) {
      const probes = await probePaths(probeIdx.map((i) => files[i].path));
      for (let j = 0; j < probeIdx.length; j += 1) {
        const idx = probeIdx[j];
        const resolved = await resolvePairedLiveEntry(
          { path: files[idx].path, name: files[idx].name, size: files[idx].size },
          probes[j] ?? "unknown",
        );
        orbPaths[idx] = resolved.entry.path;
        orbSizes[idx] = resolved.entry.size;
        states[idx] = resolved.state;
        paired[idx] = resolved.paired;
      }
    }
    const liveIdx: number[] = [];
    const preparedSingles: { idx: number; path: string; size: number }[] = [];
    // normalSend: 原路径或已准备的静态路径合并成一条批次；overrideName 为真时传原显示名覆盖。
    const normalSend: { idx: number; path: string; size: number; overrideName: boolean }[] = [];
    // 关闭实况时经原路径发送的 not_image 普通文件单独成批并带 staticOnly=true。
    const staticOnlySend: { idx: number; path: string; size: number; overrideName: boolean; staticOnly: boolean }[] = [];
    for (let i = 0; i < files.length; i += 1) {
      const f = files[i];
      const path = orbPaths[i];
      const size = orbSizes[i];
      if (f.isDir) {
        normalSend.push({ idx: i, path, size, overrideName: f.rename === true });
        continue;
      }
      const state = states[i];
      const plan = await planSendFile(path, f.name, state, sendLive);
      if (plan.kind === "blocked") {
        firstError ??= new Error(plan.error);
        continue;
      }
      if (plan.kind === "prepared") {
        if (state === "live" || plan.sourceLive) {
          preparedSingles.push({ idx: i, path: plan.path, size: plan.size });
        } else {
          normalSend.push({ idx: i, path: plan.path, size: plan.size, overrideName: true });
        }
        continue;
      }
      if (plan.live) liveIdx.push(i);
      else if (plan.staticOnly) {
        staticOnlySend.push({ idx: i, path, size, overrideName: f.rename === true || paired[i], staticOnly: true });
      } else {
        normalSend.push({ idx: i, path, size, overrideName: f.rename === true || paired[i] });
      }
    }
    const sendSingle = async (idx: number, path: string, size: number, overrideName: boolean, liveFlag: boolean) => {
      const f = files[idx];
      const batch = await api.pushPaths(
        [path],
        orbIds,
        undefined,
        overrideName ? [f.name] : undefined,
        liveFlag,
        groupId || undefined,
        f.quote ?? null,
      );
      // 会话里那条文件气泡当场就有了（进度与成败随后由 `push://batch` 推着走，见 `events.ts`）。
      chat.noteOutgoingFiles(
        orbIds,
        [{ ...items[idx], path, size }],
        batch,
        chatBatchId,
        groupId,
        0,
        liveFlag,
        f.quote ?? null,
      );
      if (batch.targets.some((t) => t.state === "queued")) queuedAny = true;
    };
    for (const idx of liveIdx) {
      try {
        await sendSingle(idx, orbPaths[idx], orbSizes[idx], files[idx].rename === true || paired[idx], true);
      } catch (e) {
        firstError ??= e;
      }
    }
    for (const p of preparedSingles) {
      try {
        await sendSingle(p.idx, p.path, p.size, true, false);
      } catch (e) {
        firstError ??= e;
      }
    }
    if (normalSend.length > 0) {
      try {
        // 普通文件（或已准备的静态图）合并成一条批次；覆盖名与路径逐位对齐（全空不传）。
        const names = normalSend.map((e) => (e.overrideName ? files[e.idx].name : ""));
        const quote = normalSend.length === 1 ? (files[normalSend[0].idx].quote ?? null) : null;
        const batch = await api.pushPaths(
          normalSend.map((e) => e.path),
          orbIds,
          undefined,
          names.some((n) => n !== "") ? names : undefined,
          false,
          groupId || undefined,
          quote,
        );
        chat.noteOutgoingFiles(
          orbIds,
          normalSend.map((e) => ({ ...items[e.idx], path: e.path, size: e.size })),
          batch,
          chatBatchId,
          groupId,
          0,
          false,
          quote,
        );
        if (batch.targets.some((t) => t.state === "queued")) queuedAny = true;
      } catch (e) {
        firstError ??= e;
      }
    }
    // 关闭实况 + not_image 原路径（本批目标已全为 OrbDrop）才带 staticOnly=true；暂存静态图/
    // Live/目录不会混进来误传 true。
    if (staticOnlySend.length > 0) {
      try {
        const names = staticOnlySend.map((e) => (e.overrideName ? files[e.idx].name : ""));
        const quote = staticOnlySend.length === 1 ? (files[staticOnlySend[0].idx].quote ?? null) : null;
        const batch = await api.pushPaths(
          staticOnlySend.map((e) => e.path),
          orbIds,
          undefined,
          names.some((n) => n !== "") ? names : undefined,
          false,
          groupId || undefined,
          quote,
          allowStaticOnlyBatch(true, staticOnlySend),
        );
        chat.noteOutgoingFiles(
          orbIds,
          staticOnlySend.map((e) => ({ ...items[e.idx], path: e.path, size: e.size })),
          batch,
          chatBatchId,
          groupId,
          0,
          false,
          quote,
        );
        if (batch.targets.some((t) => t.state === "queued")) queuedAny = true;
      } catch (e) {
        firstError ??= e;
      }
    }
  }
  if (lsIds.length > 0) {
    // LocalSend：保持现有协议路径（原路径普通推送），不探测/不静态化、不带 staticOnly/live 标记。
    try {
      const names = files.map((f) => (f.rename === true ? f.name : ""));
      const quote = files.length === 1 ? (files[0].quote ?? null) : null;
      const batch = await api.pushPaths(
        files.map((f) => f.path),
        lsIds,
        undefined,
        names.some((n) => n !== "") ? names : undefined,
        false,
        groupId || undefined,
        quote,
      );
      chat.noteOutgoingFiles(
        lsIds,
        items,
        batch,
        chatBatchId,
        groupId,
        0,
        false,
        quote,
      );
      if (batch.targets.some((t) => t.state === "queued")) queuedAny = true;
    } catch (e) {
      firstError ??= e;
    }
  }
  if (firstError) {
    failed(t("发送"), firstError);
    return;
  }
  toast(
    queuedAny
      ? t("已加入等待发送")
      : live.length === 1
        ? t("正在发送到「{name}」", { name: devices.deviceShortName(live[0]) })
        : t("正在发送到 {n} 台设备", { n: live.length }),
    "file",
  );
}

// ── 系统分享进来的图片 / 文件（相册、文件管理器「分享到 OrbDrop」）──────────────

/**
 * 把原生队列里待处理的分享 URI 取出来（`take_shared_files` 在后台线程拷进缓存），再打开选目标底板。
 *
 * `MainActivity` 只通知"有分享进来了"（`window.__orbdropShare`，见 `MobileApp.svelte`）；真正的
 * 暂存放这里做：拷大文件/一批照片可能要几秒，先用常驻 busy 提示告诉大家"正在准备"，回来再开表。
 * 空表 = 没有待处理的分享（同一通知重试了两次），什么都不做。
 */
export async function receiveSharedFiles(): Promise<void> {
  setBusy(t("正在准备分享内容…"));
  let files: PickedFile[];
  try {
    files = await api.takeSharedFiles();
  } catch (e) {
    failed(t("准备分享内容"), e);
    return;
  } finally {
    setBusy(null);
  }
  if (files.length === 0) return;
  const cur = currentSheet();
  if (cur?.kind === "shareTarget") {
    // 上一张分享底板还开着时又分享来一批：并进同一张表，别把前一批顶掉。
    openSheet({ kind: "shareTarget", files: [...cur.files, ...files] });
  } else {
    openSheet({ kind: "shareTarget", files });
  }
}

export interface SharedSendResult {
  images: number;
  files: number;
  failed: number;
  error: string | null;
  /** 走文件推送的那几项是不是进了离线队列（等对端上线再发）。 */
  queued: number;
}

/**
 * 把系统分享进来的一批内容发给**指定的一台设备**（页面选完目标后调用）。
 *
 * 分流规则（与 `docs` / 产品约定一致）：
 * - 实况照片（Live Photo，OrbDrop 设备）→ 默认原样走文件推送 `push_paths(..., live=true)`，
 *   双端文件消息带 live 标记；LocalSend 不支持 live，保持原来的分流；
 * - 后端认得的图片格式（png/jpg/jpeg/gif/webp/bmp/avif）且 ≤ 8 MB → 图片消息（`chat.sendSharedImagesToDevice`，
 *   原字节、收件方直接看到，不需要点接收）；
 * - 其余一律走文件推送 `push_paths`，并记进那台设备的一对一会话（原字节，带进度/续传/接收确认）。
 *
 * 逐项失败不挡其它项：返回已发送数、失败数与第一份错误，界面据此提示。图片的时间戳与文件记录
 * 共用一条递增线，保证同一批里顺序稳定。
 */
export async function sendSharedToDevice(peerId: string, files: PickedFile[]): Promise<SharedSendResult> {
  // 入口在第一次 await（探测）前捕获开关：异步期间切换不影响本批策略。
  const sendLive = chat.liveSendEnabled();
  type ImgSend = { path: string; name: string; size: number };
  type FileSend = { path: string; name: string; size: number; isDir: boolean; overrideName: boolean };
  const images: ImgSend[] = [];
  const liveFiles: { f: PickedFile; overrideName: boolean }[] = [];
  const singleFiles: { f: PickedFile; path: string; size: number }[] = [];
  const otherFiles: FileSend[] = [];
  const staticOnlyFiles: (FileSend & { staticOnly: boolean })[] = [];
  // LocalSend 设备没有 live 能力：沿用原来的分流（图片消息 / 文件传输），不探测 Live。
  const localSendTarget =
    devices.deviceById(peerId)?.transport === "localsend" || peerId.startsWith("ls-");
  // 每个非目录文件都交给 live_probe（不再按扩展名/MIME 筛候选；not_image 照常按文件发）。
  const states: LiveProbeState[] = files.map(() => "still");
  if (!localSendTarget) {
    const probeIdx = files.map((f, i) => (!f.isDir ? i : -1)).filter((i) => i >= 0);
    if (probeIdx.length > 0) {
      const probes = await probePaths(probeIdx.map((i) => files[i].path));
      probeIdx.forEach((idx, j) => {
        states[idx] = probes[j] ?? "unknown";
      });
    }
  }
  let failedCount = 0;
  let error: string | null = null;
  for (let i = 0; i < files.length; i += 1) {
    const raw = files[i];
    if (raw.isDir || localSendTarget) {
      if (!raw.isDir && canSendAsImageMessage(raw.name, raw.size)) {
        images.push({ path: raw.path, name: raw.name, size: raw.size });
      } else {
        otherFiles.push({ path: raw.path, name: raw.name, size: raw.size, isDir: raw.isDir, overrideName: false });
      }
      continue;
    }
    const resolved = await resolvePairedLiveEntry(raw, states[i]);
    const f = resolved.entry;
    const state = resolved.state;
    const plan = await planSendFile(f.path, f.name, state, sendLive);
    if (plan.kind === "blocked") {
      failedCount += 1;
      error ??= plan.error;
      continue;
    }
    if (plan.kind === "prepared") {
      if (canSendAsImageMessage(f.name, plan.size)) {
        images.push({ path: plan.path, name: f.name, size: plan.size });
      } else if (state === "live" || plan.sourceLive) {
        singleFiles.push({ f, path: plan.path, size: plan.size });
      } else {
        otherFiles.push({ path: plan.path, name: f.name, size: plan.size, isDir: false, overrideName: true });
      }
      continue;
    }
    // 原路径发送：ON live 走 push(live=true)；not_image 强制按普通文件；其余按 8MB 图片/文件分流。
    if (plan.live) {
      liveFiles.push({ f, overrideName: resolved.paired });
    } else if (state !== "not_image" && canSendAsImageMessage(f.name, f.size)) {
      images.push({ path: f.path, name: f.name, size: f.size });
    } else if (plan.staticOnly && !localSendTarget) {
      staticOnlyFiles.push({ path: f.path, name: f.name, size: f.size, isDir: false, overrideName: false, staticOnly: true });
    } else {
      otherFiles.push({ path: f.path, name: f.name, size: f.size, isDir: false, overrideName: false });
    }
  }
  let imagesSent = 0;
  let filesSent = 0;
  let queuedFiles = 0;
  let stamp = Math.max(
    Date.now(),
    chat.itemsOf(chat.deviceKey(peerId)).reduce((max, it) => Math.max(max, it.at), 0) + 1,
  );
  if (images.length > 0) {
    const res = await chat.sendSharedImagesToDevice(peerId, images, stamp);
    imagesSent = res.sent;
    failedCount += images.length - res.sent;
    error ??= res.error;
    stamp = res.nextAt;
  }
  // 每张 Live 图各自一条单文件批次：接收端才能逐张进入缩略图/大图/视频播放。
  for (const { f, overrideName } of liveFiles) {
    const at = stamp++;
    try {
      const batch = await api.pushPaths(
        [f.path],
        [peerId],
        at,
        overrideName ? [f.name] : undefined,
        true,
      );
      chat.noteOutgoingFiles(
        [peerId],
        [{ path: f.path, name: f.name, isDir: false, size: f.size, live: true }],
        batch,
        "",
        "",
        at,
        true,
      );
      filesSent += 1;
      if (batch.targets.some((t) => t.state === "queued")) queuedFiles += 1;
    } catch (e) {
      failedCount += 1;
      error ??= e instanceof Error ? e.message : String(e);
    }
  }
  // 关闭实况且静态产物是图片消息放不下的 Live（>8MB/不支持的显示名）：各走单文件批次。
  for (const s of singleFiles) {
    const at = stamp++;
    try {
      const batch = await api.pushPaths([s.path], [peerId], at, [s.f.name], false);
      chat.noteOutgoingFiles(
        [peerId],
        [{ path: s.path, name: s.f.name, isDir: false, size: s.size, live: false }],
        batch,
        "",
        "",
        at,
        false,
      );
      filesSent += 1;
      if (batch.targets.some((t) => t.state === "queued")) queuedFiles += 1;
    } catch (e) {
      failedCount += 1;
      error ??= e instanceof Error ? e.message : String(e);
    }
  }
  if (otherFiles.length > 0) {
    const at = stamp;
    try {
      const names = otherFiles.map((e) => (e.overrideName ? e.name : ""));
      const batch = await api.pushPaths(
        otherFiles.map((e) => e.path),
        [peerId],
        at,
        names.some((n) => n !== "") ? names : undefined,
        false,
      );
      chat.noteOutgoingFiles(
        [peerId],
        otherFiles.map((e) => ({ path: e.path, name: e.name, isDir: e.isDir, size: e.size })),
        batch,
        "",
        "",
        at,
      );
      filesSent += otherFiles.length;
      if (batch.targets.some((t) => t.state === "queued")) queuedFiles += otherFiles.length;
    } catch (e) {
      failedCount += otherFiles.length;
      error ??= e instanceof Error ? e.message : String(e);
    }
  }
  // 关闭实况时经原路径发送的 not_image 普通文件：单独成批并带 staticOnly=true，后端拒绝时
  // 只记失败与错误、不回退普通发送。
  if (staticOnlyFiles.length > 0) {
    const at = stamp + 1;
    try {
      const names = staticOnlyFiles.map((e) => (e.overrideName ? e.name : ""));
      const batch = await api.pushPaths(
        staticOnlyFiles.map((e) => e.path),
        [peerId],
        at,
        names.some((n) => n !== "") ? names : undefined,
        false,
        undefined,
        null,
        allowStaticOnlyBatch(!localSendTarget, staticOnlyFiles),
      );
      chat.noteOutgoingFiles(
        [peerId],
        staticOnlyFiles.map((e) => ({ path: e.path, name: e.name, isDir: e.isDir, size: e.size })),
        batch,
        "",
        "",
        at,
      );
      filesSent += staticOnlyFiles.length;
      if (batch.targets.some((t) => t.state === "queued")) queuedFiles += staticOnlyFiles.length;
    } catch (e) {
      failedCount += staticOnlyFiles.length;
      error ??= e instanceof Error ? e.message : String(e);
    }
  }
  return { images: imagesSent, files: filesSent, failed: failedCount, error, queued: queuedFiles };
}

// ── 会话里那颗「＋」的第三项：发送应用（F-119）──────────────────────────────

/**
 * 设备上已安装的应用（`null` = 还没读过）。
 *
 * **留着上一份**：这张表是原生现查的（一次包管理器走查），而底板是"点开就重现"的东西 ——
 * 每次都只画一个转圈会让这张表显得很慢。留着旧的一份先画出来，新的回来再换（`loadApps`
 * 每次都重查：装了/卸了应用之后表得跟着变）。
 */
let apps = $state<InstalledApp[] | null>(null);
let appsLoading = $state(false);
let appsError = $state<string | null>(null);

export function installedApps(): InstalledApp[] | null {
  return apps;
}

export function appsState(): { loading: boolean; error: string | null } {
  return { loading: appsLoading, error: appsError };
}

/** 重新读一遍设备上的应用（进那张底板时调一次；失败把话说出来，不留一个空表）。 */
export async function loadApps(): Promise<void> {
  appsLoading = true;
  appsError = null;
  try {
    apps = await api.listInstalledApps();
  } catch (e) {
    appsError = e instanceof Error ? e.message : String(e);
  } finally {
    appsLoading = false;
  }
}

/**
 * 发送一个应用：把**它自己的 `base.apk`** 推给这条会话的每一台，落盘名用后端拼好的那个
 * （`应用名_versionName(versionCode)_包名.apk`）。
 *
 * **不拷文件**：本机从 `/data/app/…/base.apk` 直接读，名字只写在清单里（见 `PushItem.rename`）。
 */
export async function sendApp(app: InstalledApp): Promise<void> {
  const thread = chat.activeThread();
  if (!thread) return;
  const sendLive = chat.liveSendEnabled();
  await sendFilesToConvo(thread, [{ path: app.path, name: app.fileName, size: app.size, rename: true }], sendLive);
}

// ── 浏览对端共享项 ──────────────────────────────────────────────────────────

let browsePeer = $state<string | null>(null);
let browseShares = $state<PeerShareItem[]>([]);
let browseLoading = $state(false);
let browseError = $state<string | null>(null);
let browseRefresh = $state(0);
/** 正在等终局的「上传到对端共享项目录」批次；收到 `push://batch` 且结算后刷新已展开的树。 */
const browseUploadBatches = new Set<string>();

/** 已展开的远端子树的刷新信号（删除/上传完成后递增）。 */
export function browseRefreshToken(): number {
  return browseRefresh;
}

export function bumpBrowseRefresh(): void {
	if (browsePeer) invalidatePeerTree(browsePeer);
  browseRefresh += 1;
}

/** 移动端没有桌面右下角那叠推送卡：上传批次在这里收尾，顺便刷新对端树。 */
export function noteBrowseUploadBatch(b: PushBatch): void {
  if (!browseUploadBatches.has(b.batchId) || b.waiting > 0) return;
  browseUploadBatches.delete(b.batchId);
  browseRefresh += 1;
  void loadBrowseShares();
  if (b.failed > 0) toast(t("上传失败"), "x");
  else toast(t("上传完成"), "file");
}

/**
 * 从系统选择器挑文件/文件夹，上传到对端某个共享项目录。
 *
 * 安卓选择器给的是缓存副本路径；显示名用选择器给的 `name`（避免缓存去重后缀被写到对端）。
 */
export async function pickAndUploadToBrowse(
  peerId: string,
  shareId: string,
  shareName: string,
  path: string,
  kind: "file" | "folder",
): Promise<void> {
  let files: PickedFile[];
  setBusy(kind === "folder" ? t("正在准备文件夹…") : t("正在准备文件…"));
  try {
    files = await api.pickFiles(kind);
  } catch (e) {
    failed(kind === "folder" ? t("选择文件夹") : t("选择文件"), e);
    return;
  } finally {
    setBusy(null);
  }
  if (files.length === 0) return;
  const skipped = files.reduce((n, f) => n + (f.skipped || 0), 0);
  if (skipped > 0) toast(t("准备文件夹时跳过了 {n} 项（读不到）", { n: skipped }));
  try {
    const batch = await api.uploadToShare(
      peerId,
      shareId,
      path,
      shareName,
      files.map((f) => f.path),
      files.map((f) => f.name),
    );
    if (batch.waiting === 0) {
      bumpBrowseRefresh();
      void loadBrowseShares();
      if (batch.failed > 0) toast(t("上传失败"), "x");
      else toast(t("上传完成"), "file");
    } else {
      browseUploadBatches.add(batch.batchId);
      toast(t("正在上传…"), "file");
    }
  } catch (e) {
    failed(t("上传"), e);
  }
}

/** 删除对端共享项里的文件/目录，并让浏览树就地刷新（服务端同样会校验只读策略）。 */
export async function deleteBrowseEntry(peerId: string, shareId: string, path: string): Promise<void> {
  await api.deletePeerEntry(peerId, shareId, path);
  bumpBrowseRefresh();
  void loadBrowseShares();
}

export function getBrowsePeer(): string | null {
  return browsePeer;
}

/** 会话操作里的「查看该设备文件」：退出会话，切到文件页「浏览」段并选中这台设备。 */
export function openBrowsePeer(peerId: string): void {
  chat.backToList();
  navigateTab("files");
  setSeg("browse");
  void selectBrowsePeer(peerId);
}

export function browseSharesOf(): PeerShareItem[] {
  return browseShares;
}

export function browseState(): { loading: boolean; error: string | null } {
  return { loading: browseLoading, error: browseError };
}

/** 换一台设备：重新拉共享项（树的展开/加载状态由各 `BrowseTreeNode` 自己持有，随组件重建清空）。 */
export async function selectBrowsePeer(peerId: string): Promise<void> {
  if (browsePeer !== peerId) {
    if (browsePeer) invalidatePeerTree(browsePeer);
    invalidatePeerTree(peerId);
    browseShares = [];
  }
  browsePeer = peerId;
  await loadBrowseShares();
}

/**
 * 收掉整个浏览状态：正在浏览的那台不在可浏览集合里了（掉线 / 断开长连接）时由界面调用。
 * 留着选中会让底下列着已经读不到的旧共享项 —— 设备都没了，那份数据不该再挂在那儿。
 */
export function clearBrowsePeer(): void {
  if (browsePeer) invalidatePeerTree(browsePeer);
  browsePeer = null;
  browseShares = [];
  browseError = null;
  browseLoading = false;
}

export async function loadBrowseShares(): Promise<void> {
  const peerId = browsePeer;
  if (!peerId) return;
  browseLoading = true;
  browseError = null;
  try {
    const items = await api.peerShares(peerId);
    // 期间换了设备（或被 `clearBrowsePeer` 收掉）：这一份属于上一个 peer，作废。
    if (browsePeer !== peerId) return;
    browseShares = items;
  } catch (e) {
    if (browsePeer !== peerId) return;
    browseShares = [];
    browseError = e instanceof Error ? e.message : String(e);
  } finally {
    if (browsePeer === peerId) browseLoading = false;
  }
}

// ── 浏览段的下载状态 ────────────────────────────────────────────────────────
//
// 后端 `download_from_peer` 阻塞到落盘才回话，中途的字节数由 `browse://download` 事件送来。
// 这里按 `peerId + shareId + path` 记住每一行（`path` 为空 = 共享项根就是一个文件）：
// 「浏览」那行右侧的圆环按它画进度、点它暂停/继续；「传输」页签数正在下几项；
// 下载完成后点这一行直接打开。

export interface BrowseDownload {
  /** `peerId\0shareId\0path`。 */
  key: string;
  peerId: string;
  shareId: string;
  /** 共享项内相对路径；共享项根是文件时为空串。 */
  path: string;
  name: string;
  /** 对端报的大小；0 = 不知道（老版本对端 / 共享项根文件），进度只报已收字节。 */
  total: number;
  received: number;
  status: "running" | "paused" | "done" | "failed";
  /** 落盘路径（`done` 才有）。 */
  dest: string | null;
  error: string | null;
}

let browseDownloads = $state<Record<string, BrowseDownload>>({});

function browseKey(peerId: string, shareId: string, path: string): string {
  return `${peerId}\u0000${shareId}\u0000${path}`;
}

/** 还在传输的行（进行中 + 已暂停；「传输」页签的角标与「进行中」表都读它）。 */
export function activeBrowseDownloads(): BrowseDownload[] {
  return Object.values(browseDownloads).filter(
    (d) => d.status === "running" || d.status === "paused",
  );
}

/** 正在进行中的文件传输：会话推送 + 浏览里正在下载的对端文件。 */
export function activeFileCount(): number {
  return chat.activeTransferCount() + activeBrowseDownloads().length;
}

/**
 * 「文件」页签与文件页「收件」标签共用的未处理数：待接收邀请 + 进行中的传输
 * （会话推送 + 浏览里正在下载的对端文件）。两端同一口径，已接收文件不计数。
 */
export function fileOpenCount(): number {
  return chat.pendingInviteCount() + activeFileCount();
}

/** 收件里删掉了一条副本：把浏览页那些指向同一落盘路径的「已下载」状态一并作废。 */
function forgetBrowseDownloadsAt(dest: string): void {
  const next: Record<string, BrowseDownload> = {};
  let changed = false;
  for (const [key, d] of Object.entries(browseDownloads)) {
    if (d.dest === dest) {
      changed = true;
      continue;
    }
    next[key] = d;
  }
  if (changed) browseDownloads = next;
}

function putBrowseDownload(key: string, next: BrowseDownload): void {
  browseDownloads = { ...browseDownloads, [key]: next };
}

/** 落盘成功：只收一次尾（事件与命令返回谁先到都行），顺带把收件页签的数补上。 */
function finishBrowseDownload(key: string, received: number, dest: string): void {
  const cur = browseDownloads[key];
  if (!cur || cur.status === "done") return;
  putBrowseDownload(key, { ...cur, received, status: "done", dest, error: null });
  toast(t("已下载"), "download");
  // 收件页签那颗数就是收件目录的长度（`list_inbox`）：不重拉，下载完它不会 +1。
  void loadInbox();
}

/** 后端 `browse://download` 事件：进度 / 落盘 / 失败。 */
export function noteBrowseDownload(ev: {
  peerId: string;
  shareId: string;
  path: string;
  name: string;
  status: "progress" | "done" | "error";
  received: number;
  dest?: string | null;
  error?: string | null;
}): void {
  const key = browseKey(ev.peerId, ev.shareId, ev.path);
  const cur = browseDownloads[key];
  if (ev.status === "progress") {
    // 终局之后的迟到进度（事件与命令返回有先后）不再把已完成翻回「下载中」；暂停期间
    // 已经发出的一块也照收字节数，但状态保持「已暂停」，等界面点继续再变回 running。
    if (cur?.status === "done" || cur?.status === "failed") return;
    putBrowseDownload(key, {
      key,
      peerId: ev.peerId,
      shareId: ev.shareId,
      path: ev.path,
      name: ev.name || cur?.name || t("文件"),
      total: cur?.total ?? 0,
      received: Math.max(0, ev.received),
      status: cur?.status === "paused" ? "paused" : "running",
      dest: null,
      error: null,
    });
    return;
  }
  if (ev.status === "done") {
    if (ev.dest && cur) finishBrowseDownload(key, ev.received, ev.dest);
    return;
  }
  // 失败：圆环退回下载键，点它可以重试（`activateBrowseEntry` 把状态改回 running）。
  if (cur) putBrowseDownload(key, { ...cur, status: "failed", error: ev.error ?? t("下载失败") });
}

/**
 * 暂停 / 继续一次浏览下载（后端那道闸只停流、不丢临时文件与 offset）。
 *
 * 返回 `false`（命令已经结束）时不改状态：完成 / 失败由终局事件自己收尾，
 * 这里只补一句提示 —— 否则界面会停在「已暂停」，其实文件早就下完了。
 */
async function setBrowsePaused(
  shareId: string,
  path: string,
  paused: boolean,
): Promise<void> {
  const peerId = browsePeer;
  if (!peerId) return;
  const key = browseKey(peerId, shareId, path);
  const cur = browseDownloads[key];
  if (!cur || (cur.status !== "running" && cur.status !== "paused")) return;
  const before = cur.status;
  const want = paused ? "paused" : "running";
  // 先改界面：圆环要在按下的那一帧就变（等 IPC 回来再变，手快的人会以为没点上）。
  // 后端没找到这条命令（已经完成/失败）时再退回去，终局事件本来也会随后收尾。
  putBrowseDownload(key, { ...cur, status: want });
  try {
    const ok = await api.setBrowseDownloadPaused(peerId, shareId, path, paused);
    if (!ok) {
      const now = browseDownloads[key];
      if (now && now.status === want) putBrowseDownload(key, { ...now, status: before });
      // 终局事件如果已经先到（下完了 / 失败了），那句"已不在下载中"就是多余的。
      if (!now || (now.status !== "done" && now.status !== "failed")) {
        toast(t("这项已不在下载中"));
      }
      return;
    }
    const now = browseDownloads[key];
    if (now && now.status === want) {
      toast(t(paused ? "已暂停下载" : "已继续下载"), paused ? "stop" : "download");
    }
  } catch (e) {
    const now = browseDownloads[key];
    if (now && now.status === want) putBrowseDownload(key, { ...now, status: before });
    failed(t(paused ? "暂停下载" : "继续下载"), e);
  }
}

/**
 * 点浏览里的一项：没下载过就开下，暂停中就从暂停处继续，正在下就只说一声，已经下好就
 * 直接用系统应用打开。
 *
 * 后端自己决定落盘位置与命名；「每次询问」里用户在保存框点取消时返回 `null` —— 那什么都
 * 没发生，不能报「已开始下载」，也不能把人送到传输页。
 */
export async function activateBrowseEntry(
  shareId: string,
  path: string,
  name: string,
  size?: number | null,
): Promise<void> {
  const peerId = browsePeer;
  if (!peerId) return;
  const key = browseKey(peerId, shareId, path);
  const cur = browseDownloads[key];
  if (cur?.status === "running") {
    toast(t("正在下载"));
    return;
  }
  if (cur?.status === "paused") {
    await setBrowsePaused(shareId, path, false);
    return;
  }
  if (cur?.status === "done" && cur.dest) {
    try {
      await api.openPath(cur.dest);
      toast(t("已打开文件"), "file");
    } catch (e) {
      // 文件被删 / 被移走：这一行退回「可下载」，否则它永远指着不存在的路径。
      const next = { ...browseDownloads };
      delete next[key];
      browseDownloads = next;
      failed(t("打开"), e);
    }
    return;
  }
  // 先落一行 running：命令返回前那一行就要显示 0%，失败重试也走这里。
  putBrowseDownload(key, {
    key,
    peerId,
    shareId,
    path,
    name,
    total: size ?? 0,
    received: 0,
    status: "running",
    dest: null,
    error: null,
  });
  try {
    const saved = await api.downloadFromPeer(peerId, shareId, path, name);
    if (!saved) {
      // 保存框里取消：什么都没发生，把那一行收掉（不 toast、不切页）。
      const next = { ...browseDownloads };
      delete next[key];
      browseDownloads = next;
      return;
    }
    // 正常情况 `done` 事件已经先到；这一条是兜底（事件通道丢了也能收尾）。
    finishBrowseDownload(key, browseDownloads[key]?.received ?? 0, saved);
  } catch (e) {
    const now = browseDownloads[key];
    if (now && now.status !== "failed") {
      putBrowseDownload(key, {
        ...now,
        status: "failed",
        error: e instanceof Error ? e.message : String(e),
      });
    }
    failed(t("下载"), e);
  }
}

// ── 设备动作 ────────────────────────────────────────────────────────────────

/** 连接/断开、解除配对、手动添加：全部转发到后端，再由设备 store 的事件刷新列表。 */
export async function toggleConnection(peerId: string, connected: boolean): Promise<void> {
  const peer = devices.deviceById(peerId);
  const name = peer ? devices.deviceShortName(peer) : t("设备");
  // 这一台此刻"看得见却直连不通"时，那句解释在这里说（连接是一个动作，不是一个常驻状态）。
  const tip = connected ? null : devices.unicastBlockedTip(peer);
  try {
    if (connected) {
      await api.disconnectPeer(peerId);
      if (tip) toast(tip);
      return;
    }
    // 「连接」= 先向对端发一条**请求**（F-16 的同意制），不是直接拨号。
    const outcome = await api.connectPeer(peerId);
    if (outcome.kind === "asked") {
      // 真 requestId 由 `link://request_sent` 补上（后端不从这个返回里给 id，见 `connect_peer`）；
      // 这里只在事件还没到时先占一档，好让"在等谁同意"当场可见、可取消。
      if (!pendingLinkRequest()) setPendingLinkRequest("", peer ? devices.deviceShortName(peer) : t("设备"));
      devices.hideConnectionHelp();
      toast(t("已把连接请求发给「{name}」：等它在自己的通知里点「接受」", { name }));
      return;
    }
    // 对端不在网上 / 链路本就在：后端直接拨号，与旧行为同一句（那儿还有"看得见却连不上"的解释）。
    // 连不上时同时展开排查步骤（N-11），别只留一条几秒就消失的 toast。
    if (tip) devices.showConnectionHelp();
    else devices.hideConnectionHelp();
    toast(tip ?? t("正在与「{name}」建立长连接", { name }));
  } catch (e) {
    if (!connected) devices.showConnectionHelp();
    failed(t(connected ? "断开" : "连接"), e);
  }
}

/**
 * 解除配对：会清掉两侧保存的 token（对端下次推送/拨号就认不出本机了），误触代价高，
 * 后端也没有"撤销" —— 所以先问一句。**这一句只写在这里**：设备行与设备操作底板都调它，
 * 两处各写一遍的话文案与判据迟早分叉。
 *
 * 返回"真的解除了"：在问一句那里被用户取消时，调用方（设备的操作底板）不该跟着关表。
 */
export async function unpair(peerId: string, name: string): Promise<boolean> {
  const ok = await confirmAction({
    title: t("解除配对"),
    desc: t("解除与「{name}」的配对？对端将不再认得本机，需要重新配对。", { name }),
    confirmLabel: t("解除配对"),
    danger: true,
  });
  if (!ok) return false;
  try {
    await api.removePeer(peerId);
    toast(t("已解除与「{name}」的配对", { name }));
    return true;
  } catch (e) {
    failed(t("解除配对"), e);
    return false;
  }
}

/**
 * 写一台设备的备注（F-101）：`''` = 清除，返回后端真正存下去的值（`null` = 已清除）。
 *
 * 与桌面端**同一条路**（后端同一命令 `set_device_remark`、同一个落盘位置 `config.toml` 的
 * `deviceRemarks`）：备注只写本机，不发给对端、也不改对方自己的设备名。提示里报的是这台设备
 * **自己的设备名**（对端自报的 `name`，不含备注）与真正存下去的值 —— 用户得看得出改的是哪台。
 *
 * 失败不在这里吞：由调用方（备注底板）报错并把底板留着，用户改完能再试。
 */
export async function saveRemark(
  peerId: string,
  rawName: string,
  remark: string,
): Promise<string | null> {
  const stored = await devices.saveDeviceRemark(peerId, remark);
  toast(
    stored
      ? t("已把「{name}」的备注设为「{remark}」", { name: rawName, remark: stored })
      : t("已清除「{name}」的备注", { name: rawName }),
  );
  return stored;
}

export async function addManualPeer(host: string, port: number): Promise<void> {
  try {
    await api.addPeer(host, port);
    toast(t("已添加 {host}:{port}，等待配对", { host, port }));
  } catch (e) {
    failed(t("添加设备"), e);
  }
}

// ── 设置表单 ────────────────────────────────────────────────────────────────

/**
 * 设置页的编辑态：只放"用户正在改"的那几个字段，保存时一次性交给 `update_settings`。
 * 其余字段（下载目录、在线状态等）直接读 `get_settings` 的结果，不进这里。
 */
export interface SettingsForm {
  deviceName: string;
  port: string;
}

let settingsForm = $state<SettingsForm | null>(null);

export function form(): SettingsForm | null {
  return settingsForm;
}

/** 从后端设置里灌一次初值（每次进设置页都可以重灌）。 */
export function resetForm(s: { deviceName: string; port: number }): void {
  settingsForm = { deviceName: s.deviceName, port: String(s.port) };
}

export function editForm(patch: Partial<SettingsForm>): void {
  if (settingsForm) settingsForm = { ...settingsForm, ...patch };
}

// ── 弹出的底板（sheet）──────────────────────────────────────────────────────
//
// 同一时刻只可能有一张：它们是模态的，而且都盖在整个 app 上（`.sheet-layer` 是 absolute
// inset:0）。所以槽位放在这里由外壳统一渲染，各 tab 只说"要开哪一张" —— 免得每个 tab 自己
// 造一层定位祖先，最后叠出两张同时打开的底板。

/**
 * 应用内确认框的内容。
 *
 * **为什么不用 `window.confirm`**：Android WebView 会把它交给 Tauri 生成的
 * `RustWebChromeClient`，弹的是系统 `AlertDialog`（Material 外观、按钮写死英文 OK/Cancel），
 * 与移动端这套 `.sheet` 设计完全不是一回事。确认框因此也走 `Sheet` —— 同一套圆角、字号、
 * 按钮与遮罩，用户看不出这是"另一个系统"。
 */
export type ConfirmPrompt = {
  /** 动作名（「删除本地副本」「解除配对」）。 */
  title: string;
  /** 一句把后果说清楚的话；换行交给 CSS。 */
  desc: string;
  /** 确认按钮文案（「删除」「清空」「解除配对」）。 */
  confirmLabel: string;
  /** 取消按钮文案，缺省「取消」。 */
  cancelLabel?: string;
  /** true = 红色危险按钮；缺省普通主按钮。 */
  danger?: boolean;
};

export type Sheet =
  /** `peerId` = 从某台设备的行/底板点进来：配对只针对这一台，不列全部候选。 */
  | { kind: "pair"; peerId?: string }
  | { kind: "pairInvite" }
  | { kind: "linkRequest" }
  | { kind: "clipboardSyncRequest" }
  | { kind: "clipboardSync" }
  | { kind: "addDevice" }
  | { kind: "deviceActions"; peerId: string }
  | { kind: "deviceShareSettings"; peerId: string }
  | { kind: "remarkDevice"; peerId: string }
  | { kind: "fileActions"; entry: InboxEntry }
  | { kind: "chatActions"; key: string }
  | { kind: "chatSearch"; key: string }
  | { kind: "appPicker" }
  /** 浏览段换设备：底部选择面板（与桌面端浏览页的设备下拉同一套模型）。 */
  | { kind: "browsePeer" }
  /** 新建会话；`seed` = 从一对一会话的「再加几台」进来时预选的设备。 */
  | { kind: "convo"; seed?: string[] }
  | { kind: "editRecipients"; key: string }
  | { kind: "keepAlive" }
  | { kind: "blockedDevices" }
  | { kind: "update" }
  /** 安卓作为共享方：选真实路径 / 管理本机共享项 / 改显示名。 */
  | { kind: "sharePath" }
  | { kind: "shareActions"; shareId: string }
  | { kind: "shareSettings"; shareId: string }
  | { kind: "shareHistory"; peerId: string | null; shareId: string; path: string; name: string; isDir: boolean }
  | { kind: "shareTrash"; shareId: string | null; relPath: string | null; name: string }
  | { kind: "localAddresses" }
  | { kind: "shareEntryActions"; shareId: string; path: string; name: string; isDir: boolean; size: number }
  | { kind: "browseEntryActions"; peerId: string; shareId: string; path: string; name: string; isDir: boolean; size: number; writeAllowed: boolean }
  | { kind: "renameShare"; shareId: string }
  /** 系统分享（相册 / 文件管理器）进来的内容：选一台在线设备发送。 */
  | { kind: "shareTarget"; files: PickedFile[] }
  /** 只由 `confirmAction` 创建：直接 `openSheet` 一个 confirm 不会有人结算 Promise。 */
  | { kind: "confirm"; prompt: ConfirmPrompt };

let sheet = $state<Sheet | null>(null);

/**
 * 当前确认框的 Promise 结算函数。**不放 `$state`**：它只是回调，不是要渲染的数据。
 * 打开确认框时替换掉当前这张 sheet（来源的操作表随之下架），取消/确定后再回到页面 ——
 * 与"操作表里点危险项 → 弹确认"的系统惯例一致。
 */
let confirmResolver: ((ok: boolean) => void) | null = null;

export function openSheet(next: Sheet): void {
  // 确认框被别的底板顶掉时按"取消"结算，别让调用方的 await 永远悬着。
  if (sheet?.kind === "confirm") {
    const resolve = confirmResolver;
    confirmResolver = null;
    resolve?.(false);
  }
  sheet = next;
}

export function closeSheet(): void {
  if (sheet?.kind === "confirm") {
    resolveConfirm(false);
    return;
  }
  sheet = null;
}

export function currentSheet(): Sheet | null {
  return sheet;
}

/**
 * 会话子屏里那层"轻浮层"（消息复制小气泡，见 `MessageActionsPopover`）的收起回调：
 * 安卓返回键**先收它**，再按原来的层级走（底板 → 会话子屏）。
 *
 * 为什么不像底板那样放进 store：它的落点是按被长按那颗气泡的视口矩形算的，属于那一屏自己的
 * 状态（换会话 / 退列表就该跟着没）；只有"返回键该先收哪一层"这一件事需要让外壳知道，
 * 所以这里只挂一个回调，不搬状态。**同一时刻只有一层**。
 */
let backCloser: (() => boolean) | null = null;

export function setBackCloser(fn: (() => boolean) | null): void {
  backCloser = fn;
}

/** 返回 true = 收掉了一层，返回键不用再往下退。 */
export function runBackCloser(): boolean {
  return backCloser?.() ?? false;
}

/**
 * 应用内确认框：打开一张与其它底板同款的 Sheet，返回用户的选择。
 *
 * 调用方通常是从某张操作表里点出来的（删除收件、退出群聊、解除配对…），所以这里直接替换
 * 当前 sheet —— 取消后回到页面，而不是回到那张已经点过的操作表。
 */
export function confirmAction(prompt: ConfirmPrompt): Promise<boolean> {
  // 同时只允许一个：旧的按"取消"结算，免得上一个调用方永远等下去。
  if (confirmResolver) {
    const previous = confirmResolver;
    confirmResolver = null;
    previous(false);
  }
  // 不用 `Promise.withResolvers`：它是 Chrome 119 才有的，而移动端下限是 Chrome 81
  //（`scripts/check-compat.mjs` 的 FLOOR）。这里只能走 executor 形式。
  return new Promise((resolve) => {
    confirmResolver = resolve;
    sheet = { kind: "confirm", prompt };
  });
}

/** 结算当前确认框（true = 确定；false = 取消、返回键、遮罩或被别的底板顶掉）。 */
export function resolveConfirm(ok: boolean): void {
  const resolve = confirmResolver;
  confirmResolver = null;
  if (sheet?.kind === "confirm") sheet = null;
  resolve?.(ok);
}

/**
 * 首次运行引导（F-87）：装完那一刻，国产 ROM 的「应用启动管理」默认会在后台把进程冻掉 ——
 * 用户看到的是"别人推不过来"，而通知栏那条常驻通知还挂着（从外面看不出毛病）。所以第一次进
 * 应用就把这件事说清楚，并把话说到"去哪一页、开哪几个开关"。
 *
 * 只问一次：`Config::keepalive_guided` 落盘、跨重启有效。**已经在白名单里的机器也记一笔** ——
 * 它没什么可引导的，不该每次开机都被问一遍。读不到（例如命令没注册）就安静地什么都不做：
 * 这是"多说一句"，不是功能，不该在这里弹错误。
 */
let keepAliveAsked = false;

export async function offerKeepAliveGuide(): Promise<void> {
  if (keepAliveAsked) return;
  keepAliveAsked = true;
  try {
    if (await api.keepaliveGuided()) return;
    await api.markKeepaliveGuided();
    const state = await api.keepAliveState();
    if (state.batteryOptimizationIgnored) return;
    openSheet({ kind: "keepAlive" });
  } catch {
    return;
  }
}

// ── 配对邀请（两端）──────────────────────────────────────────────────────────
//
// **别人发来的**（`pair://invite`）：桌面端挂在右下角通知里等用户决定；移动端没有那组气泡，
// 用一张底板接住 —— 配对邀请只有 60s（`pair::INVITE_TTL`），比推送邀请更需要当场处理。
//
// **本机发出去的**（`pair_invite` 的返回 = 邀请 id）：桌面端是通知组里一张「等待对方确认配对」
// 的卡（带「取消」）；移动端在配对表里就地变成这一档，取消走 `cancel_pair_invite`（撤掉
// 对端界面上那条通知）。结果由 `pair://completed` / `pair://invite_failed` 回来。

export type IncomingPairInvite = {
  inviteId: string;
  peerId: string;
  peerName: string;
  /** 自称是本机已配对的设备却没带凭据：卡片上要把这件事说明白。 */
  unproven: boolean;
  /** 8 位 SAS：两端应显示同一串；空 = 对端版本过旧，无法核对。 */
  sas?: string;
};

let pairInvite = $state<IncomingPairInvite | null>(null);
let pairWait = $state<{ inviteId: string; peerName: string; sas: string } | null>(null);

export function incomingPairInvite(): IncomingPairInvite | null {
  return pairInvite;
}

/** 收到一条配对邀请：挂上并当场开那张表（`pair://invite`）。 */
export function notePairInvite(invite: IncomingPairInvite): void {
  pairInvite = invite;
  openSheet({ kind: "pairInvite" });
}

/** 邀请作废了（超时 / 对方撤回）：把表和状态一起收掉。 */
export function dropPairInvite(inviteId: string): void {
  if (pairInvite?.inviteId !== inviteId) return;
  pairInvite = null;
  if (sheet?.kind === "pairInvite") closeSheet();
}

/** 用户在表上点了「接收 / 拒绝」。 */
export async function answerPairInvite(accept: boolean): Promise<void> {
  const invite = pairInvite;
  if (!invite) return;
  pairInvite = null;
  try {
    if (accept) {
      const peerName = await api.acceptPairInvite(invite.inviteId);
      toast(t("已与「{name}」完成配对", { name: peerName }));
    } else {
      await api.rejectPairInvite(invite.inviteId);
      toast(t("已拒绝「{name}」的配对邀请", { name: invite.peerName }), "x");
    }
  } catch (e) {
    failed(t(accept ? "接受配对邀请" : "拒绝配对邀请"), e);
  }
}

/** 本机发出去、还在等对方确认的邀请（空 = 没有）。 */
export function pendingPairInvite(): { inviteId: string; peerName: string; sas: string } | null {
  return pairWait;
}

export function setPendingPairInvite(inviteId: string, peerName: string, sas: string): void {
  pairWait = { inviteId, peerName, sas };
}

export function clearPendingPairInvite(inviteId?: string): void {
  if (!pairWait) return;
  if (inviteId && pairWait.inviteId !== inviteId) return;
  pairWait = null;
}

/** 用户点了「取消邀请」：撤回对端界面上那条通知，然后收掉这一档。 */
export async function cancelPendingPairInvite(): Promise<void> {
  const pending = pairWait;
  if (!pending) return;
  pairWait = null;
  try {
    await api.cancelPairInvite(pending.inviteId);
    toast(t("已取消对「{name}」的配对邀请", { name: pending.peerName }), "x");
  } catch (e) {
    failed(t("取消配对邀请"), e);
  }
}

// ── 连接请求（两端）──────────────────────────────────────────────────────────
//
// F-16 的同意制：点「连接」不直接拨号，先给对方发一条**请求**，对方在自己的通知里点「接受」
// 才建链。形状与「配对邀请（两端）」那一段一致 —— 同样是"别人发来的挂一张底板接住、本机
// 发出去的停在等待那一档、结果/作废由事件回来"，所以放在一起读。
//
// **别人发来的**（`link://request`）：只有 60s 有效期，比推送邀请更等不了，当场开底板。
// **本机发出去的**（`link://request_sent`）：请求 id 由事件带来（`connect_peer` 的返回不带
// id，后端明说"界面不该同时从两个地方拼同一件事"），设备页上因此显示「在等谁同意」并能取消。

export type IncomingLinkRequest = {
  requestId: string;
  peerId: string;
  peerName: string;
};

let linkRequest = $state<IncomingLinkRequest | null>(null);

export type IncomingClipboardSyncRequest = {
  requestId: string;
  peerId: string;
  peerName: string;
};

let clipSyncRequest = $state<IncomingClipboardSyncRequest | null>(null);

export function incomingClipboardSyncRequest(): IncomingClipboardSyncRequest | null {
  return clipSyncRequest;
}

export function noteClipboardSyncRequest(req: IncomingClipboardSyncRequest): void {
  clipSyncRequest = req;
  openSheet({ kind: "clipboardSyncRequest" });
}

export function dropClipboardSyncRequest(requestId: string): void {
  if (clipSyncRequest?.requestId !== requestId) return;
  clipSyncRequest = null;
  if (sheet?.kind === "clipboardSyncRequest") closeSheet();
}

export async function answerClipboardSyncRequest(accept: boolean): Promise<void> {
  const req = clipSyncRequest;
  if (!req) return;
  clipSyncRequest = null;
  try {
    if (accept) {
      const peerName = await api.clipboardSyncAccept(req.requestId);
      toast(t("已同意「{name}」的剪贴板同步", { name: peerName || req.peerName }));
    } else {
      await api.clipboardSyncReject(req.requestId);
      toast(t("已拒绝「{name}」的剪贴板同步申请", { name: req.peerName }), "x");
    }
  } catch (e) {
    failed(t(accept ? "接受剪贴板同步" : "拒绝剪贴板同步"), e);
  }
}
let linkWait = $state<{ requestId: string; peerName: string } | null>(null);

export function incomingLinkRequest(): IncomingLinkRequest | null {
  return linkRequest;
}

/** 收到一条连接请求：挂上并当场开那张表（`link://request`）。 */
export function noteLinkRequest(req: IncomingLinkRequest): void {
  linkRequest = req;
  openSheet({ kind: "linkRequest" });
}

/** 请求作废了（超时 / 对方撤回）：把表和状态一起收掉。 */
export function dropLinkRequest(requestId: string): void {
  if (linkRequest?.requestId !== requestId) return;
  linkRequest = null;
  if (sheet?.kind === "linkRequest") closeSheet();
}

/** 用户在表上点了「接受 / 拒绝」。接受走 `accept_link_request`，返回对方设备名。 */
export async function answerLinkRequest(accept: boolean): Promise<void> {
  const req = linkRequest;
  if (!req) return;
  linkRequest = null;
  try {
    if (accept) {
      const peerName = await api.acceptLinkRequest(req.requestId);
      toast(t("已同意「{name}」建立长连接", { name: peerName }));
    } else {
      await api.rejectLinkRequest(req.requestId);
      toast(t("已拒绝「{name}」的连接请求", { name: req.peerName }), "x");
    }
  } catch (e) {
    failed(t(accept ? "接受连接请求" : "拒绝连接请求"), e);
  }
}

/** 本机发出去、还在等对方同意的请求（空 = 没有）。 */
export function pendingLinkRequest(): { requestId: string; peerName: string } | null {
  return linkWait;
}

export function setPendingLinkRequest(requestId: string, peerName: string): void {
  linkWait = { requestId, peerName };
}

export function clearPendingLinkRequest(requestId?: string): void {
  if (!linkWait) return;
  if (requestId && linkWait.requestId !== requestId) return;
  linkWait = null;
}

/** 用户点了「取消」：撤回对方界面上那条请求，然后收掉这一档。 */
export async function cancelPendingLinkRequest(): Promise<void> {
  const pending = linkWait;
  if (!pending) return;
  linkWait = null;
  try {
    // 真 id 来自 `link://request_sent`；万一还没到（极短的一瞬），就只收掉本机这一档，
    // 不拿空 id 去撞后端。
    if (pending.requestId) await api.cancelLinkRequest(pending.requestId);
    toast(t("已取消对「{name}」的连接请求", { name: pending.peerName }), "x");
  } catch (e) {
    failed(t("取消连接请求"), e);
  }
}

// ── 本机地址（设备页那行「本机 · ip:port」）────────────────────────────────────
//
// 端口要的是**实际绑定**的那个（配置端口被占时会顺延），所以走 `get_actual_port`；
// 地址取首选内网地址（多网卡时后端已经挑好了，见 F-09）。

let localAddr = $state<{ ip: string; port: number } | null>(null);
let localAddrList = $state<{ ip: string; port: number }[]>([]);

export function getLocalAddr(): { ip: string; port: number } | null {
  return localAddr;
}

/** 本机全部内网地址（含端口）；首选在前。设备页复制地址与多网卡选择用。 */
export function getLocalAddrList(): { ip: string; port: number }[] {
  return localAddrList;
}

export async function loadLocalAddr(): Promise<void> {
  try {
    const [port, addrs] = await Promise.all([api.getActualPort(), api.localAddresses()]);
    localAddr = { ip: addrs.primary ?? "", port };
    const all = addrs.all.length ? addrs.all : addrs.primary ? [addrs.primary] : [];
    localAddrList = all.map((ip) => ({ ip, port }));
  } catch (e) {
    // 取不到就不显示地址那一截（离线/无网卡时本就该只显示端口），不是错误。
    localAddr = null;
    localAddrList = [];
    void e;
  }
}
