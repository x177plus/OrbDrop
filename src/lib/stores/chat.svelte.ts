import { listen } from '@tauri-apps/api/event';
import { formatFileSize } from '$lib/types';
import { canSendAsImageMessage, hasContent, hasLiveImages, isImageFileMsg, liveStateOf, revokeSegs, type ComposerSeg } from '$lib/composer';
import type { ChatDelivery, ChatFileMsg, ChatGroup, ChatGroupMsg, ChatQuote, ChatSnapshot, ChatMessage, ChatPeerConvo, ConvoMode, LocalPick, PendingGroup, PushBatch, PushInvite, PushTargetState } from '$lib/types';
import type { TrayUnreadConvo, TrayUnreadMessage } from '$lib/traySummary';
import * as api from '$lib/api';
import { prepareLiveStaticOrThrow } from '$lib/liveSend';
import { t } from '$lib/i18n.svelte';
import { playMessageSound } from '$lib/sound';
import { forgetImage } from '$lib/images';
import { trimChatFiles } from '$lib/chatFiles';
import { getDevices, isDeviceBlocked, deviceById, deviceDotState, deviceInteractionChip, deviceRemarkOf, deviceState, devicesById, threadDotState, threadTrusted, peerShortName, type DeviceDotState, type DeviceInteractionChip } from './devices.svelte';

/**
 * 会话（聊天）：后端那份记录在前端的影子 + 会话界面自己的状态。
 *
 * **一份真相在后端**（`chat.dat` + `chat://changed` 事件，载荷是整份快照）：这一层只做
 * "拿来就换"（`replace`），不做增量演算 —— 独立演算的第二份状态迟早跟后端对不上，而会话
 * 是人打字的速度，整份换的开销可以忽略（与推送卡片 `push://batch` 同一个取舍）。
 *
 * **三种会话（原型的三张身份）**，用一个**会话键**统一寻址：
 * - `dev:<设备 id>`：一对一。记录 = 后端那条 `ChatPeerConvo`。
 * - `bc:<名单 id>`：**单向群发**。记录 = 后端那份**名单**（`ChatBatch`）+ 各台会话里带着
 *   它 `batchId` 的副本；群发那条视图只显示"我发出去的"，逐台战果由副本的 `delivery` 拼出来。
 *   对端收到的永远是一条普通消息（回复各自回到与发送方的 1:1）—— 见 `src-tauri/src/chat.rs`。
 * - `grp:<群 id>`：**共享群聊**。记录 = 后端那个群（`ChatGroup`：名册、消息、已读水位都在它
 *   身上）。群消息**不镜像进各台的 1:1**（与群发相反），界面上只出现在这一条视图里；名册的
 *   视角**不含本机**（后端已滤掉），所以这一层根本不需要知道本机设备 id。收到邀请还没点
 *   「加入」的群不算群 —— 它只在 `snapshot.pendingGroups` 里，界面渲染成会话列表那张邀请卡。
 *
 * **界面状态**（浮层开没开、详情里开着哪个会话、草稿、收件人选择框、接收方视角预览）也放
 * 这里：底栏那颗入口在 App、会话浮层在自己的组件、设备行右键的「发消息」在第三个地方 ——
 * 三处都要能开到同一个会话，状态必须有一个共同的家。
 *
 * **文件消息**（`files`，设备 id → 那几条）：会话里那条"发了 / 收到了一个文件"的气泡。
 * 它与文本**同处落盘**（后端 `chat.dat` 的 `ChatFileMsg`，`chatFilesSet` 是写入口）——以前
 * 它只活在本机内存里，重启就丢：只发过文件、没说过话的会话整条从列表里消失（见 `convoRows`），
 * 重发一条文本把它拉回来时文件那几条也回不来了。
 *
 * 但**进度不在落盘里**（每 200ms 一跳，不值得每拍写一次盘）：这一层是它的**实时作者**，
 * 只在能定下来的时刻（刚发出 / 刚收到 / 接受或拒绝 / 收完或失败 / 整批走完）把该设备那份
 * 列表写回后端（`persistFiles`）；启动时反过来，从快照里种下（`seedFiles`）。界面上
 * 那些"传输中 62%"只在这份内存里 —— 进程断在中间时，后端重启扫尾会把那条落成终态。
 * 群里发文件也没有新的后端命令：那就是"拿群成员当收件人跑一次多目标推送"，本机这条记录
 * 挂上 `groupId` 就能归到群那条视图里（见 `noteOutgoingFiles`）。
 */

/** 会话浮层没数据时的占位（只读，别改）。 */
const EMPTY_SNAPSHOT: ChatSnapshot = { rev: 0, convos: [], batches: [], groups: [], pendingGroups: [], unread: 0 };

let snapshot = $state<ChatSnapshot>(EMPTY_SNAPSHOT);
/** 快照按 peerId 的索引：`convoOf` 原本每次 `.find` 扫全部会话，500 条会话时开搜索的索引构建会卡 100ms+。 */
let convoMapSource: ChatSnapshot | null = null;
let convoMapRev = -1;
let convoMap = new Map<string, ChatPeerConvo>();
/** 会话浮层展开着（底栏那颗「会话」按钮）。 */
let open = $state(false);
/** 详情里开着哪个会话（`null` = 停在会话列表）。键见 `deviceKey` / `refOf`。 */
let openKey = $state<string | null>(null);
/** 打开会话那一刻的未读起点：`id` 是第一条未读，`count` 是当时的未读数。 */
let unreadMark = $state<{ id: string; count: number } | null>(null);
/**
 * 一次性的「滚到会话里某一条消息」请求（查找聊天记录点结果时用）。
 *
 * 弹窗 / 底板只管发请求，真正的滚动由开着的那一屏（桌面 `ConvoPanel` / 移动 `ChatScreen`）
 * 消费：从会话列表点结果时那一屏可能还没挂载，请求先留在这里，等它挂载后的 effect 接走。
 * `serial` 让同一条消息连着跳两次也能被当成两次独立请求。
 */
export interface ChatJumpRequest {
  key: string;
  id: string;
  serial: number;
}
let jumpRequest = $state<ChatJumpRequest | null>(null);
let jumpSerial = 0;
/**
 * 「这次打开就是为了立刻打字」的请求序号。
 *
 * 托盘 / 全局热键落到未读会话时（`App.openTrayAlert`）人下一步就是回消息，输入区要当场拿到
 * 焦点。用序号而不是布尔：同一条会话连着落到两次也得各聚焦一次 —— 布尔第二次就没变化了。
 */
let composerFocusSeq = $state(0);
/** 还没发出去的草稿：**按会话**存，切来切去不丢（分段表，见 `lib/composer.ts`）。 */
let draft = $state<Record<string, ComposerSeg[]>>({});
/** 输入框上方那块引用预览：按会话存，与草稿同寿命（`null`/缺省 = 没有引用）。 */
let draftQuotes = $state<Record<string, ChatQuote | null>>({});
/**
 * 「发送实况照片」开关（默认开；桌面 / 移动共用）。
 *
 * 开：草稿里的 Live Photo 原样走文件传输引擎（不受 8MB 内联上限）；
 * 关：发提取后的静态主图（≤8MB 走图片消息，>8MB 走文件消息）。
 */
let liveSendOn = $state(true);
export function liveSendEnabled(): boolean {
  return liveSendOn;
}
export function setLiveSendEnabled(on: boolean): void {
  liveSendOn = on;
}
/** 收件人选择框（「新建会话」「编辑参与者」共用一份）。 */
let recipientReq = $state<RecipientReq | null>(null);
/** 文件消息：设备 id → 那几条（见文件头说明）。启动时由 `seedFiles` 从快照种下。 */
let files = $state<Record<string, ChatFileMsg[]>>({});
/**
 * 会话里**正在接收**的推送被用户按了暂停的那些邀请（`inviteId → true`）。
 *
 * **只在内存里、不落盘**：暂停是"这一轮进程里的这个任务"的状态，与「浏览」下载同一档 ——
 * 重启后接收任务按续传记录自己接着跑，界面不该还停在「已暂停」。收完 / 失败 / 取消时清掉。
 */
let receivePaused = $state<Record<string, boolean>>({});
/** 已经种过了：快照里的文件消息只在启动那一刻取一次，之后这份内存就是实时的真相。 */
let filesSeeded = false;
/**
 * 是否已经收过第一份快照。
 *
 * 启动时那一份装的是**上次关掉应用之后攒下的旧未读**，不是刚收到的新消息 —— 它不该
 * 触发提示音（见 `replace`；同样地，标已读、删会话让未读变少时也不响）。
 */
let heardAnySnapshot = false;
/**
 * 正在补拉的群 id（见 `syncGroup`）：同一条会话被连着开两次（连点两下、或刚建完群紧接着
 * 打开）时，补拉只飞一次 —— 一次补拉回来的是整份快照，重复飞几遍只是白花几个来回。
 */
let syncingGroup: string | null = null;

/**
 * 时间线上的一项：后端存的文本消息、群里的一条消息，或本机内存里那条文件消息。
 *
 * 群消息与 1:1 的一条文本在界面上长得一样（都走"文本气泡"这一档），但数据形状不同：
 * 它带的是名册版的 `delivery`（成员 id → 状态）与 `readCount`，没有 `targets`
 * —— 所以两种文本各是一个成员，取共同字段用 `kind === 'text'`，要 `targets` 的地方
 * 得再收一道（见 `perDeviceOf` / `deliveryText`）。
 */
export type ChatItem =
  | ({ kind: 'text' } & ChatMessage)
  | ({ kind: 'text' } & ChatGroupMsg)
  | ({ kind: 'file' } & ChatFileMsg);

/**
 * 一条消息**整条复制**的那串文字（桌面端右键菜单与移动端长按菜单共用）。
 *
 * 文件消息 = `名字（大小）`；图片消息 = `[图片] 名字`；文字消息 = 原文。
 * 这两档与原型同一套写法，两端不许各拼一份 —— 否则同一条消息在桌面与手机上复制出来的
 * 内容会不一样。
 */
export function copyTextOf(item: ChatItem): string {
  if (item.kind === 'file') return t('{name}（{size}）', { name: item.name, size: item.size });
  if (item.image) return t('[图片] {name}', { name: item.name ?? '' }).trim();
  return item.text;
}

function convoOf(peerId: string): ChatPeerConvo | undefined {
  if (convoMapSource !== snapshot || convoMapRev !== snapshot.rev) {
    convoMapSource = snapshot;
    convoMapRev = snapshot.rev;
    convoMap = new Map();
    for (const convo of snapshot.convos) {
      // 与 Array.find 一致：同一 peerId 重复时取第一条。
      if (!convoMap.has(convo.peerId)) convoMap.set(convo.peerId, convo);
    }
  }
  return convoMap.get(peerId);
}

/** 这台设备还在不在**设备表**里（设备页那一份，见 `devices.visibleDevices`）。 */
function known(peerId: string): boolean {
  return getDevices().some((d) => d.id === peerId);
}

/**
 * 这台设备走的是 LocalSend 协议（不是 OrbDrop 的关系）。
 *
 * LocalSend 只有 direct 会话：文本/图片走 `sendLocalSendComposer`（各是一条 LocalSend 消息），
 * 普通文件走 LocalSend 文件传输；它不能进群发/群聊名册。
 */
function localSendPeer(peerId: string): boolean {
  // 设备表是临时观察值：重启后对方不在线时 LocalSend 行会消失，但 `ls-` 前缀是稳定的
  // LocalSend 身份（见后端 `id_for_fingerprint`），会话还在时就按 LocalSend 处理。
  return deviceById(peerId)?.transport === 'localsend' || peerId.startsWith('ls-');
}

/**
 * 这台设备**还有没有聊天记录**（一条文本或一条文件消息都算）。
 *
 * 会话与设备行是两件事：设备行说的是"这台现在能不能连上"（离线**且未绑定**的不列，见
 * `visibleDevices`），而聊天记录是**用户数据** —— 一台聊过天的设备解除配对（关系没了、
 * 地址簿里也删了）、又离线之后，记录还躺在 `chat.dat` 里，会话列表那一行就没有跟着消失的
 * 道理。所以"列不列、能不能打开、未读算不算"都认这一条，见 [`directPeerIds`] / [`threadOf`]。
 */
function hasHistory(peerId: string): boolean {
  return (convoOf(peerId)?.messages.length ?? 0) > 0 || directFiles(peerId).length > 0;
}

/**
 * 单聊能看到的本机文件消息：群文件按设备散落在 `files` 里并带 `groupId`，它们只属于群聊，
 * 不能混进单聊时间线、最近消息摘要、未读/托盘摘要或搜索。
 */
function directFiles(peerId: string): ChatFileMsg[] {
  const list = files[peerId];
  if (!list || list.length === 0) return [];
  return list.some((f) => f.groupId) ? list.filter((f) => !f.groupId) : list;
}

// ── 会话键 ────────────────────────────────────────────────────────────────

/** 一对一那条会话的键。 */
export function deviceKey(peerId: string): string {
  return `dev:${peerId}`;
}

function batchKey(id: string): string {
  return `bc:${id}`;
}

function groupKey(id: string): string {
  return `grp:${id}`;
}

/**
 * 通知点进来的落点：后端给的 `kind`（`dev` / `grp`）+ 它那份 id → 会话键
 * （`notify::Convo` 只带这两样，键怎么拼是界面自己的约定，后端不复制一份）。
 *
 * 认不出的 `kind` 返回 `null`：宁可不跳，也别跳到一条不存在的会话上。
 */
export function convoKeyOf(kind: string, id: string): string | null {
  if (kind === 'dev') return deviceKey(id);
  if (kind === 'grp') return groupKey(id);
  return null;
}

/** 键 → `{ 模式, id }`（认不出来的键 = `null`，界面上什么都不画）。 */
function refOf(key: string | null): { mode: ConvoMode; id: string } | null {
  if (!key) return null;
  if (key.startsWith('dev:')) return { mode: 'direct', id: key.slice(4) };
  if (key.startsWith('bc:')) return { mode: 'broadcast', id: key.slice(3) };
  if (key.startsWith('grp:')) return { mode: 'group', id: key.slice(4) };
  return null;
}

/** 详情里开着的那条会话（键对应的那份完整视图），键失效时是 `null`。 */
export interface ConvoThread {
  key: string;
  mode: ConvoMode;
  /** 名单 id（一对一为空串）。 */
  id: string;
  /** 群发/群聊的名字（一对一为空串）。 */
  name: string;
  /** 参与者（一对一 = 那一台；顺序按名单）。 */
  participants: string[];
  /** 标题：`群发 · 名字` / `群聊 · 名字` / 设备名。 */
  title: string;
}

function titleOf(mode: ConvoMode, name: string, participants: string[]): string {
  if (mode === 'broadcast') return t('群发 · {name}', { name: name.trim() || t('未命名群发') });
  return deviceNameOf(participants[0] ?? '');
}

/**
 * 群标题：有群名就用群名；**没群名时是成员名**（顺序按名册），不是成员 id。
 *
 * 回落必须走名册带来的名字（`ChatGroupMember.name`）：群成员**不需要配对**、也可能本机压根
 * 没发现过它，这种条目在设备表里查不到 —— `deviceNameOf` 会**原样退回设备 id**，标题于是
 * 变成「群聊 · 3f9c2a…、a11b7d…」。优先级：**设备表优先**（本机备注 F-101 就在这条路上）
 * → 名册里那个名字 → id（名册自己的名字也可能是 id：后端 `resolve_members` 拿不到名字时
 * 就是这么写的，那不是本机多出来的错）。
 */
function groupTitle(g: ChatGroup): string {
  if (g.name.trim()) return t('群聊 · {name}', { name: g.name.trim() });
  return g.members.map((m) => peerShortName(m.id, m.name.trim() || m.id)).join(t('、')) || t('群聊');
}

/** 本机已知的那个群（找不到 = `undefined`：退出了、或这条键本来就过期了）。 */
export function groupOf(id: string): ChatGroup | undefined {
  return snapshot.groups.find((g) => g.id === id);
}

/**
 * 群聊名册里不在本机设备表中的成员显示名。
 *
 * 文件推送按设备寻址：这些成员在本机没有地址，推不到 —— 调用方据此阻止发送并说明，
 * 不能静默只发给设备表里剩下的那几台还当作全部成功。
 */
export function missingGroupMembers(key: string): string[] {
  const ref = refOf(key);
  if (!ref || ref.mode !== 'group') return [];
  const g = groupOf(ref.id);
  if (!g) return [];
  const known = new Set(getDevices().map((d) => d.id));
  return g.members.filter((m) => !known.has(m.id)).map((m) => m.name.trim() || m.id);
}

/** 收到但还没确认的群邀请（会话列表那张卡就画它；用户没点「加入」就不算群）。 */
export function pendingGroups(): PendingGroup[] {
  return snapshot.pendingGroups;
}

/**
 * 键 → 会话视图。三种模式各自的"还算不算数"：
 *
 * - 一对一：那台设备还在设备表里，**或**跟它的记录还在（解绑又离线之后，会话不跟着消失 ——
 *   见 `hasHistory`）；
 * - 群发：名单（`b.members`）还在且**有两台以上**；成员此刻在不在设备表里只影响
 *   可发送的 `participants` 与状态点，不再把整条历史隐藏掉；
 * - 群聊：后端那份群还在（退出 / 被解散后它就从快照里消失了）。**名册就是唯一依据**：
 *   成员列出来就是成员，不看它在不在设备表里（群是后端的一份实体，不随本机的设备表缩水）。
 *
 * 一对一与群发的消息/名单都是后端的（`snapshot`），群聊的也是（`snapshot.groups`）——
 * 这个函数是三者唯一的汇合处，界面别自己去 `snapshot.batches` / `snapshot.groups` 里翻。
 */
/** 任意会话键 → 完整视图；列表右键菜单与 `activeThread` 共用同一套判据。 */
export function threadOf(key: string | null): ConvoThread | null {
  const ref = refOf(key);
  if (!ref) return null;
  if (ref.mode === 'direct') {
    // 拉黑设备后，它的一对一会话在列表里隐藏；旧记录保留，解除拉黑后会重新出现。
    if (isDeviceBlocked(ref.id)) return null;
    // 设备页那一行可能已经不在了（解绑又离线）：记录还在就照旧开着这条会话。
    if (!known(ref.id) && !hasHistory(ref.id)) return null;
    return { key: deviceKey(ref.id), mode: 'direct', id: '', name: '', participants: [ref.id], title: deviceNameOf(ref.id) };
  }
  if (ref.mode === 'broadcast') {
    const b = snapshot.batches.find((x) => x.id === ref.id);
    if (!b) return null;
    // **名单本身**才是这条记录存在过的证据。成员暂时都掉出设备表（未配对 + 离线）时
    // 也要保留这一行：历史还在，用户还能打开查看；能不能发出去由发送那一步现判。
    if (b.members.length < 2) return null;
    const participants = b.members.filter(known);
    return { key: batchKey(b.id), mode: 'broadcast', id: b.id, name: b.name, participants, title: titleOf('broadcast', b.name, participants) };
  }
  const g = groupOf(ref.id);
  if (!g) return null;
  const participants = g.members.map((m) => m.id);
  return { key: groupKey(g.id), mode: 'group', id: g.id, name: g.name, participants, title: groupTitle(g) };
}

/** 详情里开着的那条会话（底下那份键失效时 `null`：界面回到列表）。 */
export function activeThread(): ConvoThread | null {
  return threadOf(openKey);
}

// ── 读 ────────────────────────────────────────────────────────────────────

/** 一台设备的未读数（会话列表、底栏角标、页签上那颗点都用它）。 */
export function unreadForPeer(peerId: string): number {
  if (isDeviceBlocked(peerId)) return 0;
  return convoOf(peerId)?.unread ?? 0;
}

/**
 * 全部未读（底栏那颗角标 / 悬浮球左上角那颗）。
 *
 * 与 [`convoRows`] 同一份名单（`directPeerIds`），不是"还有几台设备"：**会话列表里列得出的**，
 * 未读就得算进来 —— 反向漏掉（列表里挂着未读、角标不认）会让那个数永远清不干净，反向多算
 * （算了列不出来的）会让角标清不掉。设备解绑又离线但**记录还在**的那几台照样列得出来，
 * 所以照样算（`unreadForPeer` 照着同一份记录读，不看它现在在不在网上）。
 *
 * 多台会话不产生未读（群发是单向的）。群聊的未读是**后端算好的**（本机之外、排在已读水位
 * 之后的条数）—— 这里只把还在快照里的那些群加一遍，不重算。
 */
export function unreadTotal(): number {
  const peers = directPeerIds().reduce((n, peerId) => n + unreadForPeer(peerId), 0);
  const groups = snapshot.groups.reduce((n, g) => n + g.unread, 0);
  return peers + groups;
}

/** 会话详情页顶部（桌面 / 移动端 appbar）要显示的那组状态。 */
export interface ConvoHeaderInfo {
  localSend: boolean;
  /** 一对一：与列表同一颗交互状态胶囊；群聊/群发不显示单台设备状态。 */
  chip: DeviceInteractionChip | null;
  /** 一对一：在线/离线只置灰标题，不再写成文字。 */
  offline: boolean;
  /** 群聊/群发的聚合状态。 */
  sub: string;
}

export function headerInfo(thread: ConvoThread | null): ConvoHeaderInfo {
  if (!thread) return { localSend: false, chip: null, offline: false, sub: '' };
  if (thread.mode !== 'direct') {
    const peers = devicesById(thread.participants);
    const reachable = peers.filter((d) => deviceDotState(d) !== 'offline').length;
    return {
      localSend: false,
      chip: null,
      offline: false,
      sub: t('{reachable}/{total} 台在线', { reachable, total: thread.participants.length }),
    };
  }
  const peerId = thread.participants[0] ?? '';
  const peer = deviceById(peerId);
  // LocalSend 设备表是临时观察值：重启后那台不在线时行会消失，但会话还在。
  // `ls-` 是 LocalSend 身份的唯一前缀（见后端 `id_for_fingerprint`），用它兜底。
  const localSend = peer?.transport === 'localsend' || peerId.startsWith('ls-');
  const chip: DeviceInteractionChip | null = localSend
    ? { tone: 'localsend', label: t('免配对'), dot: 'online', solid: false }
    : peer
      ? deviceInteractionChip(peer)
      : { tone: 'unbound', label: t('未配对'), dot: 'offline', solid: false };
  const offline = peer ? !peer.online : threadDotState(thread.participants) === 'offline';
  return { localSend, chip, offline, sub: '' };
}

/**
 * 会话侧"等你处理"的总数 = 未读 **+ 还没确认的群邀请**（底栏「会话」那颗角标、悬浮球左上角
 * 那颗、移动端「会话」页签都读它）。
 *
 * 为什么邀请要并进来：邀请卡只画在会话列表（桌面端）/「会话」页（移动端）里，而这两处都是
 * 用户主动打开的 —— 不计数的话，**面板收着（或停在别的页）时一条群邀请一个像素都不显示**
 * （后端那份 `unread` 只算一对一 + 已加入的群，邀请卡不在其中，这是刻意的：邀请不是消息）。
 */
export function convoBadgeTotal(): number {
  return unreadTotal() + snapshot.pendingGroups.length;
}

/**
 * 一台设备在会话侧的**短名**（F-101：有备注就是备注本身，没备注才是设备名）：消息里存的是收到那一刻的名字，改过名/起过备注的设备以本机设备表为准。
 *
 * 设备表里**一台都找不到**时（解绑又离线，见 `hasHistory`）还有记录里那个名字可退：
 * 对端自己发来的消息带着它当时的设备名（`ChatMessage.fromName`，后端落盘的那一份）——
 * 会话还在，名字就不该只剩一串设备 id。记录里也没名字（比如只收过一条文件消息）才退回 id。
 */
export function deviceNameOf(peerId: string): string {
  return peerShortName(peerId, nameFromHistory(peerId) ?? undefined);
}

/** 记录里认得的这台设备的**最后一个名字**（对端自己发的消息带着它当时的设备名）；记录里没有 = `null`。 */
function nameFromHistory(peerId: string): string | null {
  const msgs = convoOf(peerId)?.messages ?? [];
  for (let i = msgs.length - 1; i >= 0; i--) {
    const m = msgs[i];
    const name = m.fromMe ? '' : m.fromName.trim();
    if (name) return name;
  }
  return null;
}

/**
 * 托盘 tooltip 摘要的数据源：有未读的一对一 / 群聊各一条，带上未读数与最新一条入站消息。
 *
 * 与 [`unreadTotal`] 同一份口径（`directPeerIds` + `unreadForPeer` + `snapshot.groups[].unread`），
 * 差别只在多带一条"最新一条是谁说了什么"。只读 `at` / `fromMe` / `text` / `image` 这些稳定
 * 字段：传输进度（`pct` / `received` / `inviteState`）变化不会让摘要重算。
 */
export function trayUnreadConvos(): TrayUnreadConvo[] {
  const out: TrayUnreadConvo[] = [];
  for (const peerId of directPeerIds()) {
    const unread = unreadForPeer(peerId);
    if (unread <= 0) continue;
    const title = deviceNameOf(peerId);
    let latest: TrayUnreadMessage | null = null;
    for (const m of convoOf(peerId)?.messages ?? []) {
      if (m.fromMe) continue;
      if (!latest || m.at >= latest.at) {
        latest = {
          at: m.at,
          kind: m.image ? 'image' : 'text',
          text: m.text,
          sender: title,
        };
      }
    }
    for (const f of directFiles(peerId)) {
      if (f.fromMe) continue;
      if (!latest || f.at >= latest.at) {
        latest = { at: f.at, kind: 'file', text: '', sender: title };
      }
    }
    out.push({
      mode: 'direct',
      title,
      unread,
      latest,
      key: deviceKey(peerId),
      time: latest ? clock(latest.at) : undefined,
    });
  }
  for (const g of snapshot.groups) {
    if (g.unread <= 0) continue;
    let latest: TrayUnreadMessage | null = null;
    for (const m of g.messages) {
      if (m.fromMe) continue;
      if (!latest || m.at >= latest.at) {
        const member = g.members.find((x) => x.id === m.from);
        const fallback = m.fromName.trim() || member?.name.trim() || '';
        latest = {
          at: m.at,
          kind: m.image ? 'image' : 'text',
          text: m.text,
          sender: peerShortName(m.from, fallback),
        };
      }
    }
    out.push({
      mode: 'group',
      title: g.name.trim(),
      unread: g.unread,
      latest,
      key: groupKey(g.id),
      time: latest ? clock(latest.at) : undefined,
    });
  }
  return out;
}

/** 头像上的那个字（设备名的首字符；与设备页 `.d-avatar` 同一套算法）。 */
export function peerInitial(peerId: string): string {
  const name = deviceNameOf(peerId);
  return (name.trim().charAt(0) || '?').toUpperCase();
}

/**
 * 一条群发记录里的那些副本（**扫所有会话**，按消息 id 去重）。
 *
 * 不按"当前成员"去找：成员是可以被加减的，而老消息的副本躺在**它当时那些目标**的会话里
 * （甚至可能是一台已经被移出名单的设备）——按成员找会凭空少几条。
 */
function threadTexts(batchId: string): ChatItem[] {
  const byId = new Map<string, ChatMessage>();
  for (const convo of snapshot.convos) {
    for (const m of convo.messages) {
      if (m.fromMe && m.batchId === batchId && !byId.has(m.id)) byId.set(m.id, m);
    }
  }
  return [...byId.values()].map((m) => ({ kind: 'text' as const, ...m }));
}

/**
 * 群发那条视图里的记录：文本取副本、文件取本机那条 —— 都只留**我发出去的**。
 *
 * 文件消息（只在本机内存里）按 id 去重：群发给两台时，同一条文件记录在两台各自的列表里
 * 各有一份（id 相同）—— 不去重就是同一个 key 出现两次，Svelte 直接抛 `each_key_duplicate`，
 * 整块视图画不出来（表现就是"群发里发了文件，记录什么都没有"）。
 */
function threadItems(batchId: string): ChatItem[] {
  const texts = threadTexts(batchId);
  const local = new Map<string, ChatItem>();
  for (const f of Object.values(files).flat()) {
    if (!f.fromMe || f.chatBatchId !== batchId || local.has(f.id)) continue;
    local.set(f.id, { kind: 'file' as const, ...f });
  }
  return [...texts, ...local.values()].sort((a, b) => a.at - b.at);
}

/**
 * 时间线排序：与后端 `group.rs::sort_key` 同一规则 —— 先按 `at`，**同一毫秒**按发送方 id
 * （`from`），同一个发送方再按自己的 `seq`。群消息的展示顺序与未读读位都按这条规则算，
 * 两端不一致时未读分隔线会和重排后的显示顺序错位。文件消息没有 `from`/`seq`，同一毫秒
 * 稳定排在群消息之前（空串小于设备 id）。
 */
function byTime(a: ChatItem, b: ChatItem): number {
  if (a.at !== b.at) return a.at - b.at;
  const fa = a.kind === 'text' && 'from' in a ? a.from : '';
  const fb = b.kind === 'text' && 'from' in b ? b.from : '';
  if (fa !== fb) return fa < fb ? -1 : 1;
  const sa = a.kind === 'text' && 'seq' in a ? a.seq : 0;
  const sb = b.kind === 'text' && 'seq' in b ? b.seq : 0;
  return sa - sb;
}

/** 一个会话的时间线：一对一 = 那台的记录 + 本机文件消息；群发 = 我发出去的那些；群聊 = 群消息 + 发到群里的文件。 */
/**
 * 打开某条会话时的未读起点（在 `markOpenRead` 清掉未读之前算好）。
 * 一对一按 `unread` 数从时间线里倒数 inbound 文本消息；群聊同理，排除自己发的。
 * 群发是单向台账，没有入站未读。
 */
function unreadMarkFor(key: string): { id: string; count: number } | null {
  const ref = refOf(key);
  if (!ref) return null;
  if (ref.mode === 'direct') {
    const convo = convoOf(ref.id);
    const count = convo?.unread ?? 0;
    if (count <= 0) return null;
    const items = itemsOf(key);
    let need = count;
    for (let i = items.length - 1; i >= 0; i--) {
      const item = items[i];
      if (item.kind === 'text' && !item.fromMe) {
        need -= 1;
        if (need === 0) return { id: item.id, count };
      }
    }
    return null;
  }
  if (ref.mode === 'group') {
    const g = groupOf(ref.id);
    const count = g?.unread ?? 0;
    if (!g || count <= 0) return null;
    let need = count;
    for (let i = g.messages.length - 1; i >= 0; i--) {
      const m = g.messages[i];
      if (!m.fromMe) {
        need -= 1;
        if (need === 0) return { id: m.id, count };
      }
    }
  }
  return null;
}

/** 当前打开的会话里那条未读分隔线的位置（没有未读 = `null`）。 */
export function unreadMarkOf(): { id: string; count: number } | null {
  return unreadMark;
}

export function itemsOf(key: string): ChatItem[] {
  const ref = refOf(key);
  if (!ref) return [];
  if (ref.mode === 'direct') {
    const texts: ChatItem[] = (convoOf(ref.id)?.messages ?? []).map((m) => ({ kind: 'text' as const, ...m }));
    const local: ChatItem[] = directFiles(ref.id).map((f) => ({ kind: 'file' as const, ...f }));
    return [...texts, ...local].sort((a, b) => a.at - b.at);
  }
  if (ref.mode === 'broadcast') return threadItems(ref.id);
  const g = groupOf(ref.id);
  if (!g) return [];
  const texts: ChatItem[] = g.messages.map((m) => ({ kind: 'text' as const, ...m }));
  // 本机发到群里的文件：文件消息按**设备**存（本机内存），一次多目标推送会在每台成员那儿
  // 各落一条 id 相同的记录 —— 按 id 去重，不然同一个 key 出现两次，Svelte 直接抛
  // `each_key_duplicate`，整块视图画不出来。
  const seen = new Set<string>();
  const local: ChatItem[] = [];
  for (const f of Object.values(files).flat()) {
    if (f.groupId !== ref.id || seen.has(f.id)) continue;
    seen.add(f.id);
    local.push({ kind: 'file' as const, ...f });
  }
  return [...texts, ...local].sort(byTime);
}

/** 会话里某一条（刚发出去的那条要拿它读逐台战果）。 */
export function itemById(key: string, id: string): ChatItem | null {
  return itemsOf(key).find((i) => i.id === id) ?? null;
}

/** 一对一那行"最近一条"（没有 = `null`）。 */
function lastOf(peerId: string): ChatItem | null {
  // 与 `itemsOf(deviceKey(peerId))` 末尾那条同语义（`byTime` 升序稳定排序取最后一条，
  // 相等时后遇到者胜）；不分配/排序整份时间线，避免 500 条会话反复建索引时反复排序。
  let best: ChatItem | null = null;
  for (const m of convoOf(peerId)?.messages ?? []) {
    const item: ChatItem = { kind: 'text', ...m };
    if (!best || byTime(best, item) <= 0) best = item;
  }
  for (const f of directFiles(peerId)) {
    const item: ChatItem = { kind: 'file', ...f };
    if (!best || byTime(best, item) <= 0) best = item;
  }
  return best;
}

/** 最近一条的摘要（原型 `convoSummarize`）：自己发的加「你：」，文件写 `[文件] 名字`。 */
function summaryOf(peerId: string): string {
  const last = lastOf(peerId);
  if (!last) return t('还没有消息');
  const body =
    last.kind === 'file' ? t('[文件] {name}', { name: last.name }) : last.image ? t('[图片]') : last.text;
  return last.fromMe ? t('你：{body}', { body }) : body;
}

/** 最近一条的时刻（会话列表右端那颗时间）。 */
function timeOf(peerId: string): string {
  const last = lastOf(peerId);
  return last ? clock(last.at) : '';
}

/** 群发那行的预览：先说送到了几台，再说内容（原型 `convoSummarize` 的群发那一档）。 */
function threadSummary(items: ChatItem[]): string {
  const last = items.length ? items[items.length - 1] : null;
  if (!last) return t('还没有消息');
  const r = receiptOf(last);
  const body = last.kind === 'file' ? t('[文件] {name}', { name: last.name }) : last.image ? t('[图片]') : last.text;
  return r
    ? t('已送达 {delivered}/{total} 台 · {body}', { delivered: r.delivered, total: r.total, body })
    : body;
}

/**
 * 会话列表里的一行：一对一 / 群发 / 群聊三种身份混排。
 *
 * **一对一那行要有过消息才画**：设备表里"刚配对、或刚跟对端互报了设备表（F-11a）学到、
 * 一句话都没说过"的设备不进会话列表 —— 互报一次能把对端视野里的设备全带进来，全列出来的话
 * 会话页就成了设备页的副本。要跟没说过话的设备开聊走「＋ 新建会话」（桌面端设备页那一行
 * 也还有「发消息」）。群发/群聊照旧列：它们本来就是用户自己建/加入的，还没说话也该看得见。
 *
 * **判据是"有没有记录"，不是"这台设备还在不在设备表里"**：有过消息的设备解除配对、又离线
 * 之后，它那一行照旧留着（名单见 `directPeerIds`）—— 记录还在盘上，用户要能翻它。这也是
 * 这一列表与设备页最大的不同：设备页是"这台现在能不能连上"，会话页是"跟谁说过话"。
 *
 * 动过的按最近一条倒序在前，没动过的排在后面（名单按各自的顺序），且不会每次刷新乱跳。
 */
export type ConvoRow = {
  /** 会话键（点它开哪条会话）。 */
  key: string;
  mode: ConvoMode;
  /** 最近一条的时刻（0 = 还没消息）。 */
  at: number;
  label: string;
  sub: string;
  time: string;
  unread: number;
  /** 状态点：`stores/devices` 那五档（颜色 = 可达性、实心/空心 = 是否已验证）。 */
  dot: DeviceDotState;
  /** 这一条线程里是否所有设备都已验证（实心/空心的判据）。 */
  trusted: boolean;
  /** 一对一那行头像上的字（群发/群聊画图标，用不到）。 */
  initial: string;
  /** 这一行第二行当前显示的是未发送草稿（界面加强调色，不参与排序）。 */
  draft: boolean;
};

/**
 * 一对一那几条会话要看的设备 id：**设备表里的全部**（没说过话的那几台靠 `lastOf` 挡在外面），
 * 加上**表里已经没有、但记录还在**的那些。
 *
 * 后半截就是这个列表存在的原因：跟一台设备聊过天之后，它（或本机）解除配对、又离线 ——
 * 设备页那一行按 F-13 不列了（离线且未绑定的没有可做的动作），会话却还在盘上。记录是
 * **用户数据**，不该跟着"这台现在能不能连上"走：会话列表那一行、能不能打开它、它的未读
 * 都靠这份名单（名字见 `deviceNameOf`）。
 *
 * **顺序**：设备表里的在前（表里那些行的相对次序照旧），记录里多出来的那些跟在后面 ——
 * 列表本身按"最近一条"倒序排（见 `convoRows` 末尾），这里的次序只影响同一时刻的并列。
 */
function directPeerIds(): string[] {
  // 已拉黑设备的一对一会话在会话列表、未读角标与托盘未读落点里一并隐藏（记录仍留在盘上，
  // 解除拉黑后重新出现）；群聊 / 群发不按单台设备隐藏。
  const ids: string[] = [];
  const seen = new Set<string>();
  const add = (peerId: string) => {
    if (seen.has(peerId) || isDeviceBlocked(peerId)) return;
    seen.add(peerId);
    ids.push(peerId);
  };
  for (const d of getDevices()) add(d.id);
  for (const convo of snapshot.convos) add(convo.peerId);
  // 本机手上还没落盘的那份文件记录也算（收到一条推送邀请就有一条，见 `noteInboundInvite`）：
  // 它可能比快照先到，或后端那份已经被清掉而本机这条还在。
  for (const peerId of Object.keys(files)) add(peerId);
  return ids;
}

/**
 * 搜索面板用的源版本：只随参与检索的内容变化（会话快照 + 文件记录的检索字段），
 * 不含传输进度（pct / sending / received / inviteState / perTargets / path / batchId 等）。
 * 传输进度每 200ms 一跳；若让它触发整份检索索引重建，几万条记录会被反复失效、卡主线程。
 */
export function searchSourceKey(): string {
  const parts: string[] = [`s${snapshot.rev}`];
  for (const [peerId, list] of Object.entries(files)) {
    for (const f of list) {
      parts.push(
        `${peerId}\u0001${f.id}\u0001${f.at}\u0001${f.fromMe ? 1 : 0}\u0001${f.name}\u0001${f.isDir ? 1 : 0}\u0001${f.peerId}\u0001${f.groupId}\u0001${f.chatBatchId}`,
      );
    }
  }
  return parts.join('\u0002');
}

/**
 * 搜索面板用的会话源：只带检索需要的身份与按需展开的时间线，**不构造会话列表摘要**
 * （`convoRows` 里的预览、时间、状态点、未读、排序副本对搜索都没用）。
 *
 * 顺序与 `convoRows()` 一致（最近活动倒序 → 其余保持原顺序），因此搜索结果键里的
 * 全局序号与同一毫秒的 tiebreak 不变。`items()` 到收集时才调用，让面板能按会话分批
 * 复制 / 排序时间线，不把整份时间线一次性同步构造出来。
 */
export interface ChatSearchConvo {
  thread: ConvoThread;
  /** 时间线条数（去重后，与 `items()` 返回的长度一致）；0 = 没有可搜索的记录。 */
  itemCount: number;
  /** 最近一条的时刻（无记录 = 0），用于与 `convoRows()` 同一排序。 */
  at: number;
  /** 展开这条会话的时间线（与 `itemsOf` 同语义）。 */
  items(): ChatItem[];
}

function directSearchSource(
  thread: ConvoThread,
  msgs: readonly ChatMessage[],
  localFiles: readonly ChatFileMsg[],
): ChatSearchConvo {
  let at = 0;
  for (const m of msgs) if (m.at > at) at = m.at;
  for (const f of localFiles) if (f.at > at) at = f.at;
  return {
    thread,
    at,
    itemCount: msgs.length + localFiles.length,
    items: () => {
      const texts: ChatItem[] = msgs.map((m) => ({ kind: 'text' as const, ...m }));
      const local: ChatItem[] = localFiles.map((f) => ({ kind: 'file' as const, ...f }));
      return [...texts, ...local].sort((a, b) => a.at - b.at);
    },
  };
}

function batchSearchSource(
  thread: ConvoThread,
  texts: readonly ChatMessage[],
  localFiles: readonly ChatFileMsg[],
): ChatSearchConvo {
  let at = 0;
  for (const m of texts) if (m.at > at) at = m.at;
  for (const f of localFiles) if (f.at > at) at = f.at;
  return {
    thread,
    at,
    itemCount: texts.length + localFiles.length,
    items: () => {
      const textItems: ChatItem[] = texts.map((m) => ({ kind: 'text' as const, ...m }));
      const local: ChatItem[] = localFiles.map((f) => ({ kind: 'file' as const, ...f }));
      return [...textItems, ...local].sort((a, b) => a.at - b.at);
    },
  };
}

function groupSearchSource(
  thread: ConvoThread,
  msgs: readonly ChatGroupMsg[],
  localFiles: readonly ChatFileMsg[],
): ChatSearchConvo {
  let at = 0;
  for (const m of msgs) if (m.at > at) at = m.at;
  for (const f of localFiles) if (f.at > at) at = f.at;
  return {
    thread,
    at,
    itemCount: msgs.length + localFiles.length,
    items: () => {
      const texts: ChatItem[] = msgs.map((m) => ({ kind: 'text' as const, ...m }));
      const local: ChatItem[] = localFiles.map((f) => ({ kind: 'file' as const, ...f }));
      return [...texts, ...local].sort(byTime);
    },
  };
}

/**
 * 全局搜索遍历接口：返回所有会话的搜索源（**不走 `convoRows()`**，不构造摘要/预览/状态点）。
 *
 * 群发副本与群文件各自只扫一遍、按 `batchId` / `groupId` 分组，避免每份群发 / 每条群
 * 重复扫全部会话与文件；单个会话的时间线仍懒展开（`items()`），由面板按时间片分批
 * 复制、排序、拼检索文本。
 */
export function searchConvos(): ChatSearchConvo[] {
  const snap = snapshot;
  const fileMap = files;
  const convoMap = new Map<string, ChatPeerConvo>();
  for (const convo of snap.convos) {
    if (!convoMap.has(convo.peerId)) convoMap.set(convo.peerId, convo);
  }

  // 群发副本一次扫描按 batchId 分组（与 `threadTexts` / `threadItems` 同语义：按首次出现去重）。
  const batchIds = new Set(snap.batches.map((b) => b.id));
  const batchTexts = new Map<string, ChatMessage[]>();
  const batchTextSeen = new Map<string, Set<string>>();
  const batchLocal = new Map<string, ChatFileMsg[]>();
  const batchLocalSeen = new Map<string, Set<string>>();
  if (batchIds.size > 0) {
    for (const convo of snap.convos) {
      for (const m of convo.messages) {
        if (!m.fromMe || !m.batchId || !batchIds.has(m.batchId)) continue;
        let seen = batchTextSeen.get(m.batchId);
        if (!seen) {
          seen = new Set();
          batchTextSeen.set(m.batchId, seen);
        }
        if (seen.has(m.id)) continue;
        seen.add(m.id);
        let list = batchTexts.get(m.batchId);
        if (!list) {
          list = [];
          batchTexts.set(m.batchId, list);
        }
        list.push(m);
      }
    }
    for (const list of Object.values(fileMap)) {
      for (const f of list) {
        if (!f.fromMe || !f.chatBatchId || !batchIds.has(f.chatBatchId)) continue;
        let seen = batchLocalSeen.get(f.chatBatchId);
        if (!seen) {
          seen = new Set();
          batchLocalSeen.set(f.chatBatchId, seen);
        }
        if (seen.has(f.id)) continue;
        seen.add(f.id);
        let out = batchLocal.get(f.chatBatchId);
        if (!out) {
          out = [];
          batchLocal.set(f.chatBatchId, out);
        }
        out.push(f);
      }
    }
  }

  // 群文件按 groupId 一次分组（`itemsOf` 对每条群都会扫一遍全部文件）。
  const groupIds = new Set(snap.groups.map((g) => g.id));
  const groupFiles = new Map<string, ChatFileMsg[]>();
  const groupFileSeen = new Map<string, Set<string>>();
  if (groupIds.size > 0) {
    for (const list of Object.values(fileMap)) {
      for (const f of list) {
        if (!f.groupId || !groupIds.has(f.groupId)) continue;
        let seen = groupFileSeen.get(f.groupId);
        if (!seen) {
          seen = new Set();
          groupFileSeen.set(f.groupId, seen);
        }
        if (seen.has(f.id)) continue;
        seen.add(f.id);
        let out = groupFiles.get(f.groupId);
        if (!out) {
          out = [];
          groupFiles.set(f.groupId, out);
        }
        out.push(f);
      }
    }
  }

  const rows: ChatSearchConvo[] = [];
  for (const peerId of directPeerIds()) {
    const convo = convoMap.get(peerId);
    const msgs = convo?.messages ?? [];
    const localFiles = directFiles(peerId);
    if (msgs.length + localFiles.length === 0) continue;
    const thread = threadOf(deviceKey(peerId));
    if (!thread) continue;
    rows.push(directSearchSource(thread, msgs, localFiles));
  }
  for (const b of snap.batches) {
    const thread = threadOf(batchKey(b.id));
    if (!thread) continue;
    rows.push(batchSearchSource(thread, batchTexts.get(b.id) ?? [], batchLocal.get(b.id) ?? []));
  }
  for (const g of snap.groups) {
    const thread = threadOf(groupKey(g.id));
    if (!thread) continue;
    rows.push(groupSearchSource(thread, g.messages, groupFiles.get(g.id) ?? []));
  }
  // 与 `convoRows` 同一排序：有活动的按最近一条倒序，没活动的保持原顺序。
  const touched = rows.filter((r) => r.at > 0).sort((a, b) => b.at - a.at);
  const untouched = rows.filter((r) => r.at === 0);
  return [...touched, ...untouched];
}

/** 单会话搜索源（面板的单会话模式）：只展开这一条，不扫其它会话的列表摘要。 */
export function searchConvoOf(key: string | null): ChatSearchConvo | null {
  const thread = threadOf(key);
  if (!thread) return null;
  const snap = snapshot;
  const fileMap = files;
  if (thread.mode === 'direct') {
    const peerId = thread.participants[0] ?? '';
    const convo = snap.convos.find((c) => c.peerId === peerId);
    return directSearchSource(thread, convo?.messages ?? [], directFiles(peerId));
  }
  if (thread.mode === 'broadcast') {
    const bid = thread.id;
    const byId = new Map<string, ChatMessage>();
    for (const convo of snap.convos) {
      for (const m of convo.messages) {
        if (m.fromMe && m.batchId === bid && !byId.has(m.id)) byId.set(m.id, m);
      }
    }
    const local = new Map<string, ChatFileMsg>();
    for (const list of Object.values(fileMap)) {
      for (const f of list) {
        if (!f.fromMe || f.chatBatchId !== bid || local.has(f.id)) continue;
        local.set(f.id, f);
      }
    }
    return batchSearchSource(thread, [...byId.values()], [...local.values()]);
  }
  const g = snap.groups.find((x) => x.id === thread.id);
  if (!g) return null;
  const seen = new Set<string>();
  const localFiles: ChatFileMsg[] = [];
  for (const list of Object.values(fileMap)) {
    for (const f of list) {
      if (f.groupId !== thread.id || seen.has(f.id)) continue;
      seen.add(f.id);
      localFiles.push(f);
    }
  }
  return groupSearchSource(thread, g.messages, localFiles);
}

export function convoRows(): ConvoRow[] {
  // 一对一：**有过消息才算一条会话**（见上面那段说明）—— 没说过话的设备不进这个列表。
  // 设备表里已经没有的那几台只要记录还在就照样列（见 `directPeerIds`）。
  const rows: ConvoRow[] = [];
  for (const peerId of directPeerIds()) {
    const last = lastOf(peerId);
    if (!last) continue;
    // 这一台查**两份表**（见 `deviceById`）：设备页列不出来的那几台（解绑又离线）在后端
    // 原样那份里，而这一行的名字与**状态点**都要用它们 —— 只查可见那份的话，
    // 找不到 = 恒 `offline`，与后端真实状态无关。
    const dev = deviceById(peerId);
    const key = deviceKey(peerId);
    const draftText = draftPreview(key);
    const body =
      last.kind === 'file' ? t('[文件] {name}', { name: last.name }) : last.image ? t('[图片]') : last.text;
    const state = deviceState(dev);
    rows.push({
      key,
      mode: 'direct' as const,
      at: last.at,
      label: deviceNameOf(peerId),
      sub: draftText ?? (last.fromMe ? t('你：{body}', { body }) : body),
      time: clock(last.at),
      unread: unreadForPeer(peerId),
      dot: state.dot,
      trusted: state.trusted,
      initial: peerInitial(peerId),
      draft: draftText !== null,
    });
  }
  for (const b of snapshot.batches) {
    const thread = threadOf(batchKey(b.id));
    if (!thread) continue;
    const items = threadItems(b.id);
    const last = items.length ? items[items.length - 1] : null;
    const draftText = draftPreview(thread.key);
    rows.push({
      key: thread.key,
      mode: 'broadcast',
      at: last?.at ?? 0,
      label: thread.title,
      sub: draftText ?? threadSummary(items),
      time: last ? clock(last.at) : '',
      unread: 0, // 群发那条只放"我发出去的"：未读在各自的 1:1 里
      dot: threadDotState(thread.participants),
      trusted: threadTrusted(thread.participants),
      initial: '',
      draft: draftText !== null,
    });
  }
  for (const g of snapshot.groups) {
    const key = groupKey(g.id);
    const thread = threadOf(key);
    if (!thread) continue;
    // 预览取这条视图的**时间线**（群消息 + 本机发到群里的文件），不是光看 `g.messages`：
    // 群里刚传完一个文件时，列表里的"最近一条"就是那条文件。写法与一对一同款。
    const items = itemsOf(key);
    const last = items.length ? items[items.length - 1] : null;
    const body = !last ? t('还没有消息') : last.kind === 'file' ? t('[文件] {name}', { name: last.name }) : last.text;
    const draftText = draftPreview(key);
    rows.push({
      key,
      mode: 'group',
      at: last?.at ?? 0,
      label: thread.title,
      sub: draftText ?? (last?.fromMe ? t('你：{body}', { body }) : body),
      time: last ? clock(last.at) : '',
      unread: g.unread,
      dot: threadDotState(thread.participants),
      trusted: threadTrusted(thread.participants),
      initial: '',
      draft: draftText !== null,
    });
  }
  // 草稿不参与排序：未发送内容不是新活动，列表保持按最后一条消息时间倒序，
  // 避免切回列表时带草稿的会话突然跳位。
  const touched = rows.filter((r) => r.at > 0).sort((a, b) => b.at - a.at);
  const untouched = rows.filter((r) => r.at === 0);
  return [...touched, ...untouched];
}

/**
 * 还没处理的文件活动计数：两端「文件」角标与文件页「收件」标签共用这一口径，
 * 别在页面里各算一份（`DesktopInboxPage` 只负责显示，不再反向上报角标）。
 */
export function pendingInviteCount(): number {
  let n = 0;
  for (const row of convoRows()) {
    if (row.mode !== 'direct') continue;
    for (const item of itemsOf(row.key)) {
      if (item.kind === 'file' && item.inviteState === 'pending') n++;
    }
  }
  return n;
}

export function activeTransferCount(): number {
  let n = 0;
  for (const row of convoRows()) {
    for (const item of itemsOf(row.key)) {
      if (item.kind === 'file' && (item.sending || item.inviteState === 'accepted')) n++;
    }
  }
  return n;
}

// ── 逐台状态（群发那条视图与"接收方视角"预览共用）──────────────────────

/** 一台目标上的状态：`ok` = 到了、`pending` = 还在路上、`waiting` = 排队等对端上线、`off` = 没成。 */
export type PerDeviceState = 'ok' | 'pending' | 'waiting' | 'off';

export interface PerDevice {
  peerId: string;
  state: PerDeviceState;
  /** 状态那几个字（`已读` / `已送达` / `发送中` / `等待发送` / `未送达`…）。 */
  label: string;
}

function stateOfDelivery(d: ChatDelivery): { state: PerDeviceState; label: string } {
  if (d === 'read') return { state: 'ok', label: t('已读') };
  if (d === 'sent') return { state: 'ok', label: t('已送达') };
  // 对方从**别的成员**那里补到了这条（补拉 / 跨段转发）：内容与直投同一份，路径不同 ——
  // 归"到位"那一档（与 `sent`/`read` 同档），但文案要说清它是**绕路到的**，别冒充直投。
  if (d === 'synced') return { state: 'ok', label: t('已同步') };
  if (d === 'sending') return { state: 'pending', label: t('发送中') };
  // 排队等对端上线：**不是"没成"**（它一上线就会发出去），所以不能落进 `off` 那一档
  // （那档在界面上读作"未送达"）。
  if (d === 'queued') return { state: 'waiting', label: t('等待发送') };
  return { state: 'off', label: d === 'failed' ? t('未送达') : t('已收到') };
}

function stateOfPush(s: PushTargetState): { state: PerDeviceState; label: string } {
  if (s === 'done') return { state: 'ok', label: t('已送达') };
  if (s === 'queued') return { state: 'waiting', label: pushStateLabel(s) };
  if (s === 'invited' || s === 'sending') return { state: 'pending', label: pushStateLabel(s) };
  return { state: 'off', label: pushStateLabel(s) };
}

/**
 * 一条消息**逐台**的状态（`{ 设备, 状态 }`），群发那条视图就按它写"谁已读、谁没送到"。
 *
 * 按消息自己的 `targets` 走（不是名单的当前成员）：这条当时发给了谁，就只说谁。
 * 已经不在设备表里的那几台不列（界面上它们哪儿都不出现），一台都不剩时返回空。
 */
export function perDeviceOf(item: ChatItem): PerDevice[] {
  const out: PerDevice[] = [];
  if (item.kind === 'text') {
    // 群消息没有"逐台副本"可读：它的收件人写在 `delivery` 上（见 `groupReceiptText`）。
    if (!('targets' in item)) return out;
    for (const peerId of item.targets) {
      if (!known(peerId)) continue;
      const copy = convoOf(peerId)?.messages.find((m) => m.id === item.id);
      if (copy) out.push({ peerId, ...stateOfDelivery(copy.delivery) });
    }
    return out;
  }
  for (const t of item.perTargets) {
    if (!known(t.peerId)) continue;
    out.push({ peerId: t.peerId, ...stateOfPush(t.state) });
  }
  return out;
}

/**
 * 本机发出的**群消息**气泡下那句逐台状态（群那条视图用）。
 *
 * 群里没有"各台各一份副本"那套账（群是一条共享消息流），所以不摆逐台回执行，一行小字就够：
 * 读过这条的有几台（`readCount`，后端算的）配这条当时发给的台数（`delivery` 的键数），
 * 再补上还在路上的那几档 —— 没人读过时**不能只写「已读 0/4」**，得说清剩下 4 台在等什么。
 *
 * `declined` = 这个群里**明确拒绝加入**的那些成员（`ChatGroup.declined`，调用方从会话上取）：
 * 它们那几份是 `failed`，但说成「未送达」就把"明确拒绝"和"这一跳没成"混成一件事了 ——
 * 用户看到收件人胶囊上的红色，需要这行字给出同一个说法。
 */
export function groupReceiptText(item: ChatItem, declined: readonly string[] = []): string {
  if (!item.fromMe || item.kind !== 'text' || 'targets' in item) return '';
  const states = Object.entries(item.delivery);
  if (!states.length) return '';
  const parts = [t('已读 {read}/{total}', { read: item.readCount, total: states.length })];
  const waiting = states.filter(([, s]) => s === 'queued').length;
  const sending = states.filter(([, s]) => s === 'sending').length;
  const failedIds = states.filter(([, s]) => s === 'failed').map(([peerId]) => peerId);
  const refused = failedIds.filter((peerId) => declined.includes(peerId)).length;
  const failed = failedIds.length - refused;
  // 从别的成员那里补到的那些：也是到了，但走的不是本机这一跳 —— 单说一句，别混进"已读"
  // （它只是拿到了，不等于读过；后端也是等它真读了才把 `readCount` 加上去）。
  const synced = states.filter(([, s]) => s === 'synced').length;
  if (waiting) parts.push(t('{n} 台等待发送', { n: waiting }));
  if (sending) parts.push(t('{n} 台发送中', { n: sending }));
  if (synced) parts.push(t('{n} 台已同步（经其他成员补到）', { n: synced }));
  if (refused) parts.push(t('{n} 台已拒绝加入', { n: refused }));
  if (failed) parts.push(t('{n} 台未送达', { n: failed }));
  return parts.join(' · ');
}

/**
 * 这个群里**明确拒绝加入**的那些成员 id（`ChatGroup.declined`；不是群 = 空）。
 *
 * 收件人胶囊与消息那行小字都用它：一处染红、一处改说法，两处取同一个来源。
 */
export function groupDeclinedIds(groupId: string): string[] {
  return groupOf(groupId)?.declined ?? [];
}

/**
 * 发言人的语义色（0|1|2）：**按设备 id 哈希**，不按名字 —— 名字是可改的，改一次名颜色就跳，
 * 同一个人的两句话会认成两个人。组件用它取 `.sp-0` / `.sp-1` / `.sp-2`。
 */
export function speakerIndex(peerId: string): 0 | 1 | 2 {
  let h = 0;
  for (let i = 0; i < peerId.length; i++) h = (h * 31 + peerId.charCodeAt(i)) % 997;
  return (h % 3) as 0 | 1 | 2;
}

export interface Receipt {
  /** 已经到位的台数（已送达 / 已读）。 */
  delivered: number;
  /** 当时发给了几台（还在设备表里的那些）。 */
  total: number;
  /** 没送到的台数（对端明确拒绝）。 */
  offline: number;
  /** 排队等对端上线的台数（消息没丢，它一上线就发出去）。 */
  waiting: number;
}

/** 一条群发记录此刻的逐台战果（回执行那行小字、发出去那句话都用它）。 */
export function receiptOf(item: ChatItem): Receipt | null {
  const per = perDeviceOf(item);
  if (!per.length) return null;
  return {
    delivered: per.filter((p) => p.state === 'ok').length,
    total: per.length,
    offline: per.filter((p) => p.state === 'off').length,
    waiting: per.filter((p) => p.state === 'waiting').length,
  };
}

/** 推送那边的一台状态 → 逐台那行小字（文件没有"已读"，用的是推送自己那套状态）。 */
function pushStateLabel(state: PushTargetState): string {
  if (state === 'done') return t('已送达');
  if (state === 'failed') return t('未送达');
  if (state === 'rejected') return t('已拒绝');
  if (state === 'cancelled') return t('已取消');
  if (state === 'sending') return t('传输中');
  if (state === 'queued') return t('等待发送');
  return t('等待同意');
}

/** `HH:MM`（会话列表行用：列表只关心"最近一条是什么时候"，日期在记录里给）。 */
export function clock(at: number): string {
  const d = new Date(at);
  return `${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`;
}

/** 一条消息属于哪一天（本地日期），用于判断相邻消息是否要插日期分隔。 */
export function dayKey(at: number): string {
  const d = new Date(at);
  return `${d.getFullYear()}-${d.getMonth()}-${d.getDate()}`;
}

/**
 * 聊天记录日期分隔上的标题：`今天` / `昨天` / `10月3日` / `2025年10月3日`。
 * 与收件列表、会话列表的相对口径保持同一套。
 */
export function dayLabel(at: number): string {
  const d = new Date(at);
  const now = new Date();
  if (d.toDateString() === now.toDateString()) return t('今天');
  const yesterday = new Date(now);
  yesterday.setDate(now.getDate() - 1);
  if (d.toDateString() === yesterday.toDateString()) return t('昨天');
  const md = t('{month}月{day}日', { month: d.getMonth() + 1, day: d.getDate() });
  return d.getFullYear() === now.getFullYear()
    ? md
    : t('{year}年{month}月{day}日', { year: d.getFullYear(), month: d.getMonth() + 1, day: d.getDate() });
}

/**
 * 这条推送此刻是不是用户按了暂停（没暂停过 / 已经收尾 = `false`）。
 *
 * 界面读它画右侧那圈（`已暂停` = 圆环转灰、中心是继续键），状态文案也读它
 * （见 [`fileStatusText`]）。
 */
export function invitePaused(inviteId: string): boolean {
  return inviteId !== '' && receivePaused[inviteId] === true;
}

/**
 * 这条邀请此刻还在不在接收中（`inviteState === 'accepted'`；找不到 = `false`）。
 *
 * 只给"点圆环发命令"那条路收尾用：命令往返途中 `push://done` 可能已经先到（消息落成
 * 终态），那时别再把"已暂停/继续"的提示补上去。
 */
export function inviteReceiving(inviteId: string): boolean {
  if (inviteId === '') return false;
  for (const list of Object.values(files)) {
    for (const f of list) {
      if (f.inviteId === inviteId) return f.inviteState === 'accepted';
    }
  }
  return false;
}

/**
 * 界面按下暂停 / 继续后当场翻这一档（后端那道闸由调用方单独发命令）。
 *
 * 先改界面再发命令是刻意的：圆环要在按下的那一帧就变（等 IPC 回来才变，手快的人会以为
 * 没点上）；命令返回 `false`（那条接收已经收尾）时调用方再把它翻回去。
 */
export function setInvitePaused(inviteId: string, paused: boolean): void {
  if (!inviteId) return;
  if (paused) {
    if (receivePaused[inviteId]) return;
    receivePaused = { ...receivePaused, [inviteId]: true };
    return;
  }
  if (!receivePaused[inviteId]) return;
  const next = { ...receivePaused };
  delete next[inviteId];
  receivePaused = next;
}

/**
 * 这条消息在**某台设备**上的状态文案（一对一那条视图就写它，原型 `chat-meta` 的后半段）。
 *
 * 一对一那条会话里也可能躺着群发过去的副本（群发是"每台各存一份"），但那一屏说的是"与这台
 * 设备的往来"——只写**这台自己的**状态；"几台送到了 / 几台没送到"是群发那条视图的事
 * （那里有逐台回执，见 `perDeviceOf`）。
 *
 * 副本被清掉（记录清空）或目标不在设备表里时返回空串：宁可不写，也不猜一个状态。
 */
export function deliveryText(peerId: string, item: ChatItem): string {
  // 群消息不走这条路：它的状态在自己的 `delivery` 上（见 `groupReceiptText`），
  // 与"某台设备上的副本"是两码事。
  if (!item.fromMe || item.kind !== 'text' || !('targets' in item)) return '';
  const copy = convoOf(peerId)?.messages.find((m) => m.id === item.id);
  return copy ? stateOfDelivery(copy.delivery).label : '';
}

/** 这一台此刻还能不能喊停（`queued` / `invited` / `sending`，且拿着能取消的那条邀请）。 */
export function outgoingWaitingInvites(f: ChatFileMsg, peerId = ''): string[] {
  if (!f.fromMe) return [];
  return f.perTargets
    .filter(
      (t) =>
        (peerId === '' || t.peerId === peerId) &&
        (t.state === 'queued' || t.state === 'invited' || t.state === 'sending') &&
        !!t.inviteId,
    )
    .map((t) => t.inviteId);
}

/**
 * 自己发出去的那条气泡右侧要不要给停止：一对一 = **这一台**还在等 / 在传；
 * 群发 / 群聊 = 这一批里**还有台**在等 / 在传（逐台复制件也在各自 1:1 里，按各自那台判）。
 */
export function outgoingStoppable(f: ChatFileMsg, peerId = ''): boolean {
  return outgoingWaitingInvites(f, peerId).length > 0;
}

/**
 * 这条文件消息能不能一键重发：必须是本机发出的、还知道源文件路径、当前不在传输/排队中。
 *
 * 只允许对本机发出的消息重发：对端发来的那条是接收记录，重新发出去是另一个动作（转发），
 * 不借「重发」偷偷改语义。排队中的那几条也不给重发，否则会凭空多出一条重复任务。
 */
export function canResendFile(f: ChatFileMsg): boolean {
  if (!f.fromMe || !f.path || f.sending) return false;
  return !f.perTargets.some(
    (t) => t.state === 'queued' || t.state === 'invited' || t.state === 'sending',
  );
}

/**
 * 「进行中」传输列表用的短状态：不重复百分比（百分比在行的右上角和进度条里）。
 * 会话气泡仍用 [`fileStatusText`]，那里没有独立百分比位置。
 */
export function fileTransferStatusText(f: ChatFileMsg): string {
  if (f.fromMe) return t('发送中');
  if (f.inviteState === 'accepted') {
    return invitePaused(f.inviteId) ? t('已暂停') : t('接收中');
  }
  return fileStatusText(f);
}

/**
 * 文件消息那一行的状态文案（原型 `fileStatusText`）。
 *
 * `peerId` 非空 = 这条记录正躺在**一对一**那条会话里：只写**这台设备自己的**状态
 * （等待同意 / 传输中 / 已送达 / 未送达）—— 群发是"每台各存一份"，同一份清单在每台的会话里
 * 都有一条，一对一那一屏不该出现"发到了几台"这种总账。为空 = 群发那条视图（那里逐台状态
 * 另有一排回执，气泡里这句是整批的进度与成败）。
 */
export function fileStatusText(f: ChatFileMsg, peerId = ''): string {
  if (f.fromMe) {
    if (peerId) {
      const target = f.perTargets.find((t) => t.peerId === peerId);
      if (!target) return '';
      const label = pushStateLabel(target.state);
      // 进度环已经画了百分比，左边这行再给个数 —— 不看环也能读出走到哪了。
      return target.state === 'sending'
        ? t('传输中 {pct}%', { pct: Math.min(100, Math.max(0, Math.round(f.pct))) })
        : label;
    }
    if (f.targets === 0) return '';
    const targets = f.perTargets;
    if (!targets.length) {
      if (f.targets - f.failed <= 0) return t('未送达');
      const done = t('已发送至 {n} 台', { n: f.targets - f.failed });
      return f.failed > 0
        ? t('已发送至 {sent} 台 · {failed} 台未送达', { sent: f.targets - f.failed, failed: f.failed })
        : done;
    }
    const count = (state: PushTargetState) => targets.filter((t) => t.state === state).length;
    const done = count('done');
    const cancelled = count('cancelled');
    const rejected = count('rejected');
    const failed = count('failed');
    const queued = count('queued');
    const invited = count('invited');
    const sending = count('sending');
    if (cancelled === f.targets) return t('已取消');
    if (done === 0 && failed === f.targets) return t('未送达');
    if (done === 0 && rejected === f.targets) return t('已拒绝');
    if (done === 0 && queued === f.targets) return t('等待发送');
    if (done === 0 && invited === f.targets) return t('等待同意');
    const parts: string[] = [];
    if (sending) parts.push(t('传输中 {pct}%', { pct: Math.min(100, Math.max(0, Math.round(f.pct))) }));
    if (invited) parts.push(t('{n} 台等待同意', { n: invited }));
    if (queued) parts.push(t('{n} 台等待发送', { n: queued }));
    if (done) parts.push(t('已发送至 {n} 台', { n: done }));
    if (cancelled) parts.push(t('{n} 台已取消', { n: cancelled }));
    if (rejected) parts.push(t('{n} 台已拒绝', { n: rejected }));
    if (failed) parts.push(t('{n} 台未送达', { n: failed }));
    return parts.join(' · ');
  }
  if (f.inviteState === 'received') return f.upload ? t('已接收 · 已写入共享项') : t('已接收 · 已保存到下载目录');
  if (f.inviteState === 'rejected') return t('已拒绝接收');
  if (f.inviteState === 'cancelled') return t('已停止接收');
  if (f.inviteState === 'failed') return t('接收失败');
  // 接收中：百分比写在状态文字里（右侧圆环同一份进度）；暂停也是一句话，别让环成唯一的信号。
  if (f.inviteState === 'accepted') {
    const pct = Math.min(100, Math.max(0, Math.round(f.pct)));
    return invitePaused(f.inviteId) ? t('已暂停 · {pct}%', { pct }) : t('接收中 {pct}%', { pct });
  }
  return '';
}

// ── 界面状态 ──────────────────────────────────────────────────────────────

export function isChatOpen(): boolean {
  return open;
}

/** 输入区聚焦请求的序号（`ConvoPanel` 的 effect 读它，见 `requestComposerFocus`）。 */
export function composerFocusRequest(): number {
  return composerFocusSeq;
}

/** 请求把焦点落进当前会话的输入区（托盘 / 热键落到未读会话那一下）。 */
export function requestComposerFocus(): void {
  composerFocusSeq += 1;
}

/** 当前还没被那一屏消费的「跳到消息」请求；组件 effect 读它。 */
export function chatJumpRequest(): ChatJumpRequest | null {
  return jumpRequest;
}

/**
 * 请求打开着的会话滚到某条消息（查找聊天记录的结果）。
 *
 * 目标必须在当前快照里：找不到就不发请求，免得跳过去只弹一句「原消息不在当前记录里」。
 */
export function requestChatJump(key: string, id: string): void {
  if (!threadOf(key) || !itemById(key, id)) return;
  jumpSerial += 1;
  jumpRequest = { key, id, serial: jumpSerial };
}

/** 消费完（或放弃）一次请求；只清自己那一份，避免清掉后来新发的请求。 */
export function clearChatJump(serial: number): void {
  if (jumpRequest?.serial === serial) jumpRequest = null;
}

/**
 * 底栏那颗「会话」的开合。**打开一律落在会话列表**上 —— 每次开都先把会话键（`openKey`）清掉。
 *
 * 不在这里清的话，收起面板之后那个键还留着（"收起"只是收起，不是"离开这条会话"的声明），
 * 下次点「会话」落到的就是上次那条会话的详情：用户点的是"会话"，看到的却是上一次的落点。
 * 移动端那边子屏由 hash 决定，退回列表走 `backToList`，冷启动也停在列表 —— 这里是同一套落点。
 *
 * **清在"开"这一侧、而不是"关"那一侧**：关的那一下浮层还在淡出（`.convo-pop` 0.18s），
 * 此刻换屏会在这段时间里把列表闪给用户看（详情 ↔ 列表是两块完全不同的屏）；开的时候才换就
 * 看不见 —— 那一下浮层正从 `scale(0.2)` / `opacity: 0` 长出来。
 *
 * 只有这一条路会清：会话自己是走 `openConversation` 开的（那里把 `open` 直接置真），
 * 设备行的「发消息」、通知点进来、群邀请的「加入」都照旧直接落在那条会话上。
 *
 * 代价只有一个：收起前那条会话不再自动续上（要回去就再点一次那一行）。草稿按会话留着
 * （`draft`），列表 ↔ 详情来回都不丢字。
 */
export function setChatOpen(next: boolean) {
  open = next;
  if (next) { flushPendingDraftDrop(openKey); openKey = null; }
  else flushPendingDraftDrop(openKey);
}

/**
 * 一个会话的草稿：**有序的分段表**（一段文字 / 一张图），不是一坨字符串。
 *
 * 需求要的是"图夹在前后两段文字中间"，还要按框里的顺序发出去 —— 顺序本身就是数据，
 * 见 `lib/composer.ts` 的文件头。图片那一段里放的是**本机暂存文件的路径**（粘贴那一刻就
 * 落盘了），框里的 `url` 只是预览。
 */
export function draftSegsOf(key: string): ComposerSeg[] {
  return draft[key] ?? [];
}

/** 只换草稿，不做任何 URL 回收（回收判据因调用点而异，见 `setDraftSegs` / `sendComposer`）。 */
function writeDraft(key: string, segs: ComposerSeg[]) {
  draft = { ...draft, [key]: segs };
}

/**
 * 草稿的**外部变更**版本与最近一次失败恢复前缀（按会话键）。
 *
 * 输入区自己的 `setDraftSegs` 不递增版本（避免每次输入重画）；只有发送失败把旧分段并回
 * 当前草稿这类外部变更才递增并记下被恢复的前缀。当前活跃输入区（同会话）消费版本后把
 * store 最新草稿同步进 DOM，从而不会在下一次输入时用 DOM 覆盖掉被恢复的旧分段。
 */
let draftVersions = $state<Record<string, number>>({});
let draftRestores = $state<Record<string, { version: number; prefix: ComposerSeg[] }>>({});

export function draftVersionOf(key: string): number {
  return draftVersions[key] ?? 0;
}

/** 与 `draftVersionOf(key)` 同版本对应的失败恢复前缀（没有则 `null`）。 */
export function draftRestoreOf(key: string): { version: number; prefix: ComposerSeg[] } | null {
  return draftRestores[key] ?? null;
}

/** 正在发送中的会话键：同一会话快速双触发只允许一趟（桌面/移动共用 store 兜底）。 */
const composerSending = new Set<string>();

/**
 * 提交发送时立刻把本次分段与引用从草稿移出（进入 pending）：之后用户输入的是全新草稿，
 * 发送结束成功不触碰新草稿，失败才把失败分段并回；不再按文本内容/图片路径匹配去重。
 */
function commitComposerDraft(key: string, quote: ChatQuote | null): void {
  writeDraft(key, []);
  if (quote && quoteDraftOf(key) === quote) clearQuoteDraft(key);
}

/**
 * 发送收尾：只把**失败项**并回当前草稿（放在发送期间新输入之前，保持原分段顺序），成功
 * 项不触碰当前草稿/新输入；不按文本或图片路径去重。提交时移出的旧引用只在失败且当前
 * 没有新引用时恢复，成功或已有新引用不覆盖。
 */
function finishComposerDraft(
  key: string,
  submitted: readonly ComposerSeg[],
  failed: readonly ComposerSeg[],
  quote: ChatQuote | null,
): void {
  const current = draftSegsOf(key);
  if (failed.length) {
    writeDraft(key, [...failed, ...current]);
    const version = (draftVersions[key] ?? 0) + 1;
    draftVersions = { ...draftVersions, [key]: version };
    draftRestores = { ...draftRestores, [key]: { version, prefix: [...failed] } };
  }
  const keptUrls = new Set<string>();
  for (const s of draftSegsOf(key)) if (s.kind === 'image') keptUrls.add(s.url);
  const failedSet = new Set(failed);
  for (const s of submitted) {
    if (failedSet.has(s)) continue;
    if (s.kind === 'image' && s.url.startsWith('blob:') && !keptUrls.has(s.url)) URL.revokeObjectURL(s.url);
  }
  if (failed.length && quote && !quoteDraftOf(key)) setQuoteDraft(key, quote);
}

/** 整份换掉这个会话的草稿（输入区每次 `input` 之后叫一次）。 */
export function setDraftSegs(key: string, segs: ComposerSeg[]) {
  const prev = draft[key];
  writeDraft(key, segs);
  if (prev) revokeDroppedSegs(prev, segs);
}

/**
 * 上一版里有、这一版里没有的图片段 = 刚从输入区删掉的那几张芯片。它们的预览 `blob:` URL
 * 再没人读，当场回收 —— 这一版正是照着"框里此刻有什么"重算出来的（`composer.serializeComposer`
 * 读的就是 DOM 里的芯片），没了的那些确已不在 DOM / 预览里，回收不会把正在显示的图弄裂。
 * 按 `url` 字符串比对（不是对象）：序列化每次都给图片段新建对象，但 URL 是同一份。
 */
function revokeDroppedSegs(prev: readonly ComposerSeg[], next: readonly ComposerSeg[]): void {
  const kept = new Set<string>();
  for (const s of next) if (s.kind === 'image') kept.add(s.url);
  for (const s of prev) {
    if (s.kind === 'image' && s.url.startsWith('blob:') && !kept.has(s.url)) URL.revokeObjectURL(s.url);
  }
}

/**
 * 因为"这条会话正开着"而没能在 `clearPeer` 里当场清掉的草稿（键 = 会话键）。正开着的时候，
 * 草稿里的 `blob:` 预览还挂在输入区的芯片上：当场丢掉会让输入区"有图却发不出去"
 * （`draftHasContent` 变 false），当场 revoke 又会把正在显示的图弄裂 —— 所以整件事推迟到
 * **离开这条会话**（`backToList` / 开下一条 / 收起面板）时再做：那一刻芯片已不在屏幕上。
 */
const pendingDraftDrop = new Map<string, ComposerSeg[]>();

/** 清掉一条会话的草稿（`clearPeer` 用）：正开着则推迟到离开时（见 `pendingDraftDrop`）。 */
function dropDraft(key: string) {
  // 引用没有 `blob:` 之类的预览资源，可以当场清掉；正开着也不怕（那块预览直接消失即可）。
  clearQuoteDraft(key);
  const segs = draft[key];
  if (!segs) return;
  if (openKey === key) {
    // 记的是**当时那几段**，不是"这个键"：推迟这段时间里用户可能又往框里敲字、粘图，
    // 那些一个字都不该动（推迟是为了显示，不是"离开时把草稿清空"）。
    pendingDraftDrop.set(key, segs);
    return;
  }
  clearDraftNow(key);
}

/** 真正丢掉草稿并回收它的预览 URL（这一刻它的芯片确已不在任何输入区/预览里）。 */
function clearDraftNow(key: string) {
  const segs = draft[key];
  if (!segs) return;
  const next = { ...draft };
  delete next[key];
  draft = next;
  revokeSegs(segs);
}

/** 离开一条会话时把推迟的那些**段**清掉（见 `pendingDraftDrop`）。正常路径下这里是空操作。 */
function flushPendingDraftDrop(key: string | null) {
  if (!key) return;
  const dropped = pendingDraftDrop.get(key);
  if (!dropped) return;
  pendingDraftDrop.delete(key);
  const gone = new Set<string>();
  for (const s of dropped) {
    if (s.kind === 'image' && s.url.startsWith('blob:')) gone.add(s.url);
  }
  if (gone.size === 0) return;
  const cur = draft[key];
  if (!cur) return; // 草稿已经不在了（发出去 / 被换成别的）：没有可收的
  const removed = cur.filter((s) => s.kind === 'image' && gone.has(s.url));
  if (removed.length === 0) return; // 这几段早被别的路（删芯片 / 发送）收过了
  const kept = cur.filter((s) => !(s.kind === 'image' && gone.has(s.url)));
  if (kept.length === 0) {
    const next = { ...draft };
    delete next[key];
    draft = next;
  } else {
    writeDraft(key, kept);
  }
  revokeSegs(removed);
}

/** 这条草稿里有没有值得发的东西（两段空白文字不算）。 */
export function draftHasContent(key: string): boolean {
  return hasContent(draftSegsOf(key));
}

/** 这条草稿里有没有实况照片（Live Photo）。 */
export function draftHasLive(key: string): boolean {
  return hasLiveImages(draftSegsOf(key));
}

/**
 * 会话列表第二行的草稿摘要：有草稿时取代最后一条消息预览。
 * 文字取第一段非空文字的首行；只有图片时写「图片」。空草稿返回 null。
 */
export function draftPreview(key: string): string | null {
  const segs = draftSegsOf(key);
  if (!hasContent(segs)) return null;
  let text = '';
  let hasImage = false;
  for (const s of segs) {
    if (s.kind === 'image') {
      hasImage = true;
      continue;
    }
    if (text) continue;
    const line = s.text.split(/\r?\n/).map((part) => part.trim()).find(Boolean);
    if (line) text = line.replace(/\s+/g, ' ');
  }
  if (!text && hasImage) text = t('图片');
  if (!text) return null;
  const chars = Array.from(text);
  if (chars.length > 80) text = `${chars.slice(0, 80).join('')}…`;
  return t('[草稿] {body}', { body: text });
}

/** 引用块正文最多存多少个字符（后端 `MAX_QUOTE_CHARS` 同一档；超出补一个省略号）。 */
const QUOTE_MAX_CHARS = 500;

function clipQuote(value: string): string {
  const chars = Array.from(value);
  if (chars.length <= QUOTE_MAX_CHARS) return value;
  return `${chars.slice(0, QUOTE_MAX_CHARS).join('')}…`;
}

/**
 * 把一条消息做成引用快照（`sel` 非空 = 引用选中的那段文字，否则整条）。
 *
 * 文件/图片消息没有可选文字：引用的是它们的显示文字（`copyTextOf` 同一份写法）。
 * `fromMe` 是**引用者视角**（被引用的那句是不是引用者自己说的），收件人看到发送方引用
 * 它自己旧消息时仍然成立；`fromName` 只在不是引用者自己时说——那时它是原消息的发送方。
 */
export function quoteOf(item: ChatItem, sel = ''): ChatQuote | null {
  const text = (sel.trim() || copyTextOf(item).trim()).trim();
  if (!text) return null;
  const fromMe = item.fromMe;
  const fromName = fromMe
    ? ''
    : item.kind === 'file'
      ? deviceNameOf(item.peerId)
      : 'from' in item
        ? deviceRemarkOf(item.from) ||
          item.fromName.trim() ||
          deviceNameOf(item.from)
        : item.fromName.trim();
  return {
    id: item.id,
    text: clipQuote(text),
    fromMe,
    fromName: fromName.trim(),
  };
}

/**
 * 引用块抬头那个名字（空串 = 这一档不写名字）。
 *
 * `quote.fromMe` 是**引用者视角**：在一条"我发的"消息上，它表示"我引用了自己的话"；
 * 在一条"对方发的"消息上，它表示"对方引用了它自己的话"——两种情况抬头都应写
 * 那条消息的发送方（我 / 对方的名字），而不是被引用的那条。
 */
export function quoteAuthorOf(quote: ChatQuote, item: ChatItem): string {
  if (!quote.fromMe) return quote.fromName.trim() || t('对方');
  if (item.fromMe) return t('你');
  if (item.kind === 'file') return deviceNameOf(item.peerId);
  return (
    ('from' in item ? deviceRemarkOf(item.from) || item.fromName.trim() : '') ||
    item.fromName.trim() ||
    t('对方')
  );
}

/**
 * 引用框里该显示的那张图的路径；`''` = 退回文字快照。
 *
 * 被引用的那条**还在本机这条会话里**且是一条图片消息（消息内容那一档，或推送文件里认得出
 * 扩展名的那一档）才给路径。引用本身只带消息 id 与文字快照，**不带路径**：引用会随消息发到
 * 对端，路径是这台机器上的位置，对端拿到没用；对端按同一个 id 查自己那份。
 *
 * 查不到（消息被裁剪 / 清空记录 / 图片文件被删）就返回空串 —— 调用方画 `quote.text`
 * （`[图片] 名字` / `名字（大小）`），与以前一样。
 */
export function quoteImagePath(quote: ChatQuote, items: readonly ChatItem[]): string {
  const src = items.find((i) => i.id === quote.id);
  if (!src?.path) return '';
  if (src.kind === 'file') return isImageFileMsg(src) ? src.path : '';
  return src.image ? src.path : '';
}

/** 引用框里那张图是不是实况照片（与 [`quoteImagePath`] 同一套查找）。 */
export function quoteImageLive(quote: ChatQuote, items: readonly ChatItem[]): boolean {
  const src = items.find((i) => i.id === quote.id);
  return src?.kind === 'file' && src.live;
}

/** 这条会话支不支持引用（LocalSend 没有这套线上协议：菜单里不摆这一项）。 */
export function canQuote(key: string): boolean {
  const thread = threadOf(key);
  if (!thread) return false;
  if (thread.mode === 'group') return true;
  return !thread.participants.every(localSendPeer);
}

/**
 * 输入区预览里那个抬头：预览是**我**刚选的引用，所以 `fromMe` 直接读作「你」；
 * 不是自己说的才用快照里记下的对端名字。
 */
export function quoteDraftAuthorOf(quote: ChatQuote): string {
  return quote.fromMe ? t('你') : quote.fromName.trim() || t('对方');
}

/** 引用框左侧那个设备名的短版：拉丁最多 6 位，含中日韩字符最多 3 位。 */
export interface ShortQuoteName {
  /** 真正渲染的字符（已按上限截断）。 */
  text: string;
  /** 是否发生了截断：是则用 CSS 渐隐尾部，不再加省略号。 */
  faded: boolean;
  /** 渐隐起点（占标签宽度的百分比）：拉丁从第 4 位开始，中文从第 3 位开始。 */
  fadeAt: number;
}

/**
 * 引用框左侧的设备名只留很短一截：拉丁 6 位、中文 3 位；超出部分从第 4 位（中文第 3 位）
 * 开始渐隐。名字本身仍完整放在 `title` 里，悬停能看全。
 */
export function shortQuoteName(value: string): ShortQuoteName {
  const name = value.trim();
  const chars = Array.from(name);
  const cjk = /[\u3040-\u30ff\u3400-\u4dbf\u4e00-\u9fff\uf900-\ufaff\uac00-\ud7af]/.test(name);
  const max = cjk ? 3 : 6;
  return {
    text: chars.length > max ? chars.slice(0, max).join('') : name,
    faded: chars.length > max,
    fadeAt: cjk ? 67 : 50,
  };
}

/** 输入框上方那条引用预览（`null` = 没有引用）。 */
export function quoteDraftOf(key: string): ChatQuote | null {
  return draftQuotes[key] ?? null;
}

/** 选中一条消息的引用（给输入区上方那块灰度预览用；不支持引用的会话一律不记）。 */
export function setQuoteDraft(key: string, quote: ChatQuote | null): void {
  if (quote && !canQuote(key)) return;
  draftQuotes = { ...draftQuotes, [key]: quote };
}

/** 取消引用（预览右上角那颗 ✕ / 发送成功后）。 */
export function clearQuoteDraft(key: string): void {
  if (!(key in draftQuotes)) return;
  const next = { ...draftQuotes };
  delete next[key];
  draftQuotes = next;
}

/** 收件人选择框的那份请求：种子、锁定的模式、预填名字、确认回调。 */
export interface RecipientReq {
  /** 已经选中的设备（设备表里没有的那些不算数）。 */
  seed: string[];
  /** 编辑已有会话时锁定的模式（`null` = 让人选）；锁定时模式那一组只读。 */
  lock: ConvoMode | null;
  /** 名字输入框的初值。 */
  name: string;
  onConfirm: (ids: string[], mode: ConvoMode, name: string) => void;
}

export function getRecipientReq(): RecipientReq | null {
  return recipientReq;
}

export function closeRecipients() {
  recipientReq = null;
}

function askRecipients(req: { seed?: string[]; lock?: ConvoMode | null; name?: string }, onConfirm: RecipientReq['onConfirm']) {
  recipientReq = {
    seed: (req.seed ?? []).filter(known),
    lock: req.lock ?? null,
    name: req.name ?? '',
    onConfirm,
  };
}

/** 新建会话（会话列表头的「＋ 新建会话」/ 设备页那颗）：一台 = 一对一，多台 = 按选的模式建。 */
export function askNewConvo() {
  askRecipients({}, (ids, mode, name) => void createThread(ids, mode, name));
}

/**
 * 收件人那一栏的「添加」（⋮ 菜单与模式条各有一颗走同一条路）。
 *
 * 一对一是"**再加几台**"：选完两台以上才成为一个多台会话（模式与名字当场选）；多台会话是
 * "编辑这份名单"（模式锁定 —— 换了模式，历史就成了两半）。
 */
export function askParticipants(key: string) {
  const t = threadOf(key);
  if (!t) return;
  if (t.mode === 'direct') {
    askRecipients({ seed: t.participants }, (ids, mode, name) => void createThread(ids, mode, name));
    return;
  }
  askRecipients({ seed: t.participants, lock: t.mode, name: t.name }, (ids, _mode, name) => void editThread(key, ids, name));
}

// ── 动作 ──────────────────────────────────────────────────────────────────

function replace(next: ChatSnapshot) {
  // 命令的返回（IPC 响应）与 `chat://changed`（`eval` 进来的脚本）是两条通道，谁先到没有
  // 保证：发消息那一刻的返回里这条还是 `sending`，而后台 HTTP 那一跳落定后推的快照已经是
  // `sent` —— 前者晚到就会把后者盖回去，消息于是一直停在「发送中」，直到重新拉一次整份
  // 状态（关掉再打开会话）。只往版本大的那份走。
  if (typeof next.rev === 'number' && next.rev <= snapshot.rev) return;
  // 未读比上一份多 = 有新消息进来（一对一 / 群聊 / LocalSend 都记在 `unread` 里）。
  // 少的那一档是"已读 / 删除"，不出声；第一份快照也不算（见 `heardAnySnapshot`）。
  if (heardAnySnapshot && next.unread > snapshot.unread) playMessageSound();
  heardAnySnapshot = true;
  snapshot = next;
  // 第一次拿到快照（启动时 `refresh` / 第一条 `chat://changed`）：把落盘的文件消息种进内存。
  // 之后这份内存就是实时的真相 —— 每次 `replace` 再种一遍会把正在传的进度抹回上一次落盘的样子。
  if (!filesSeeded) {
    filesSeeded = true;
    seedFiles();
  }
  markOpenRead();
}

/**
 * 把快照里落盘的文件消息种进内存（**只在启动那一次**，见 `replace`）。
 *
 * **按设备合并**：本机已经有的那几条（万一某条推送事件比首次快照先到 —— 两边都是异步的）
 * 不该被后端那份旧的盖掉，后端那份里本机还没有的也要补上 —— 两边谁都不是"全的"。
 * 后端的排在前面：它是更早的（启动之前）记录。
 */
function seedFiles() {
  const seeded: Record<string, ChatFileMsg[]> = { ...files };
  for (const convo of snapshot.convos) {
    const persisted = convo.files ?? [];
    const local = seeded[convo.peerId];
    if (!local) {
      seeded[convo.peerId] = trimChatFiles(persisted);
      continue;
    }
    const have = new Set(local.map((f) => f.id));
    seeded[convo.peerId] = trimChatFiles([...persisted.filter((f) => !have.has(f.id)), ...local]);
  }
  // 后端第一批快照之前先到的本机记录（只发过文件、还没落盘）也要按同一上限裁一次。
  for (const peerId of Object.keys(seeded)) {
    seeded[peerId] = trimChatFiles(seeded[peerId]);
  }
  files = seeded;
}

/**
 * 打开着的那个会话里来了新消息 → 立刻标已读。
 *
 * 只在**详情真开着**（浮层展开 + 打开的是这台设备/这个群）时做：面板收起、或停在列表上时，
 * 那几条就该老老实实留在未读里（底栏角标是给那个时候看的）。多台会话没有入站的未读（群发是
 * 单向的）。群聊那次是**群自己的水位**（`group_mark_read`），与各台的 1:1 互不相干。
 */
function markOpenRead() {
  if (!open) return;
  const ref = refOf(openKey);
  if (!ref) return;
  if (ref.mode === 'direct') {
    if (unreadForPeer(ref.id) > 0) void api.chatMarkRead([ref.id]).then(replace).catch(() => {});
    return;
  }
  if (ref.mode === 'group' && (groupOf(ref.id)?.unread ?? 0) > 0) {
    void api.groupMarkRead(ref.id).then(replace).catch(() => {});
  }
}

/**
 * 打开一个群时补拉一次（`group_sync`）：名册落后 / 掉线期间缺的那几条，开这条会话就去要。
 *
 * 失败**什么都不说**：补拉本来就是尽力而为（够不着的成员就是够不着），一次没拉到不代表下次
 * 拉不到；缺口本身由消息流头顶那行如实报（`ChatGroup.missing`），不需要再给一句会误导的提示。
 * 同一个群同一时刻只飞一次。
 */
function syncGroup(id: string) {
  if (syncingGroup === id) return;
  syncingGroup = id;
  void api
    .groupSync(id)
    .then(replace)
    .catch(() => {})
    .finally(() => {
      if (syncingGroup === id) syncingGroup = null;
    });
}

/** 打开一个会话（键见 `deviceKey`；已完成/失效的名单在这里被挡掉）。 */
export function openConversation(key: string) {
  if (!threadOf(key)) return;
  // 已经停在当前会话（搜索结果跳转 / 移动端路由重入）：保留现有未读起点，不重复初始化、
  // 不重算分隔线，也不重复触发群补拉。切到别的会话才重新记未读起点并标已读。
  if (open && openKey === key) return;
  if (openKey !== key) flushPendingDraftDrop(openKey);
  openKey = key;
  open = true;
  // 未读起点必须在 markOpenRead 把未读清零之前记下，界面才能在消息流里画那条分隔线。
  unreadMark = unreadMarkFor(key);
  // 打开群会话时补拉一次：开它的人就是马上要看的人，缺的那几条此刻去要最值（`group_sync`）。
  const ref = refOf(key);
  if (ref?.mode === 'group') syncGroup(ref.id);
  markOpenRead();
}

/** 打开与一台设备的会话（设备行上的「发消息」、右键菜单、文件标签页都走它）。 */
export function openDeviceChat(peerId: string) {
  openConversation(deviceKey(peerId));
}

/** 回到会话列表（草稿留着）。 */
export function backToList() {
  flushPendingDraftDrop(openKey);
  openKey = null;
  unreadMark = null;
  jumpRequest = null;
}

/**
 * 新建一个多台会话（收件人选择框的确认回调）。
 *
 * 只选了一台 = 一对一会话（不产生"只有一台的群发"）；群发走后端那份名单（同一批人重复建
 * 复用同一份），群聊走后端那个群（`group_create`，名册里本机那一条由后端补）—— 两者都
 * 落成一份后端记录，所以刷新 / 重启之后还在。
 */
async function createThread(ids: string[], mode: ConvoMode, name: string): Promise<void> {
  const peers = ids.filter(known);
  if (!peers.length) return;
  if (peers.length === 1) {
    openDeviceChat(peers[0]);
    return;
  }
  if (mode === 'group') {
    const created = await api.groupCreate(peers, name.trim());
    replace(created.snapshot);
    openConversation(groupKey(created.id));
    return;
  }
  const created = await api.chatBatchEnsure(peers);
  replace(created.snapshot);
  if (name.trim()) replace(await api.chatBatchRename(created.id, name));
  openConversation(batchKey(created.id));
}

/**
 * 编辑多台会话的参与者与名字（模式在编辑里不换：元数据不齐的"换模式"会把历史变成两半）。
 *
 * 群聊那条路与另两种有一处根本差别：**名册是后端的真相**，不是"本机设备表里还在的那几台"。
 * 选择框只列得出设备表里的设备，所以名册里那些列不出来的成员在这里必须原样留着 —— 否则改一次
 * 名字就顺手把它们从群里删了（用户从没做过这个决定）。要专门去掉某一份，走收件人 chips 上
 * 那颗 ✕：它按名册整份交出去，不受"看不看得见"影响。
 */
async function editThread(key: string, ids: string[], name: string): Promise<void> {
  const t = threadOf(key);
  if (!t || t.mode === 'direct') return;
  if (t.mode === 'group') {
    const invisible = (groupOf(t.id)?.members ?? []).map((m) => m.id).filter((id) => !known(id));
    const roster = [...new Set([...ids.filter(known), ...invisible])];
    if (!roster.length) return;
    replace(await api.groupEdit(t.id, roster, name.trim()));
    return;
  }
  // 群发与群聊同一条：选择框只列得出设备表里的设备，名册里那些“此刻看不见”的成员
  // 必须原样留着；否则改一次名字/收件人就把它们从名单里静默删掉（之后再也收不到消息）。
  const current = snapshot.batches.find((b) => b.id === t.id)?.members ?? [];
  const invisible = current.filter((id) => !known(id));
  const peers = [...new Set([...ids.filter(known), ...invisible])];
  if (peers.length < 2) return;
  const updated = await api.chatBatchEnsure(peers, t.id);
  replace(updated.snapshot);
  replace(await api.chatBatchRename(t.id, name));
}

/**
 * 退出 / 删掉一个多台会话（⋮ 菜单）。
 *
 * 群发删的是**这份名单**：消息一条不动（它们本来就在各台设备的会话里，两边都在）；
 * 群聊走 `group_leave`（本机从名册里去掉，后端跟着把本机的已读水位与这个群的关系都收掉），
 * 拉回来的那份快照里就没有它了 —— 列表里那一行跟着消失。返回标题给调用方拼提示
 * （`null` = 这不是一个多台会话）。
 */
export async function exitThread(key: string): Promise<{ title: string; mode: ConvoMode } | null> {
  const t = threadOf(key);
  if (!t || t.mode === 'direct') return null;
  if (t.mode === 'group') replace(await api.groupLeave(t.id));
  else replace(await api.chatBatchDelete(t.id));
  if (openKey === key) backToList();
  return { title: t.title, mode: t.mode };
}

/**
 * 清空一个群聊的本地记录，但**不退群**：名册与成员关系保留，之后的新消息照常收。
 * 其他成员不受影响；补拉按清空下界走，不会把历史拉回来。
 */
export async function clearGroupHistory(key: string): Promise<boolean> {
  const t = threadOf(key);
  if (!t || t.mode !== 'group') return false;
  replace(await api.groupClearHistory(t.id));
  // 后端清掉了这个群的群消息与群文件记录（`chat.dat`）；本机内存里的文件记录也要
  // 同步摘掉 —— 群时间线（`itemsOf`）与全局搜索都直接读 `files`，不摘就会继续显示/
  // 搜到已经清空的历史文件。只按 `groupId` 清这个群，其他会话/其他群保留。
  dropGroupFiles(t.id);
  return true;
}

/**
 * 把一份群发（`bc:`）**升级成群聊**：拿它那份名单建一个群（`group_create`），换上新快照并
 * 打开这条群聊。返回新群 id（`null` = 这不是一份群发，或那份名单已经不在快照里）。
 *
 * **历史不迁**：群发出去的每条消息早就各自躺在各台的 1:1 会话里，对端也从没见过它属于一个
 * "组"—— 升级只是把同一批人从"各发各的"换成"共享一条消息流"，旧消息仍留在原来的地方。
 * 这句要如实告诉用户（菜单项的 `title` 里就是这么写的），别让人以为换个模式能补出一段历史。
 *
 * 名单原样交出去：`ChatBatch.members` 里那些已经不在本机设备表里的成员一个不删 ——
 * "升级"不是"顺手清理名单"，要加要减走编辑那份名单。
 */
export async function upgradeBatch(key: string): Promise<string | null> {
  const ref = refOf(key);
  if (!ref || ref.mode !== 'broadcast') return null;
  const batch = snapshot.batches.find((b) => b.id === ref.id);
  if (!batch) return null;
  const created = await api.groupCreate(batch.members, batch.name);
  replace(created.snapshot);
  openConversation(groupKey(created.id));
  return created.id;
}

/**
 * 收件人栏上那颗 ✕：把一台从名单里去掉（**不是踢人**，对方不会收到任何通知）。
 *
 * 去掉之后只剩一台（或一台不剩）时，这份"多台记录"就没有存在的道理了 —— 群发删名单
 * （消息本来就在那台的 1:1 里），群聊退出这个群（本机从名册里走），然后回到那一台的会话。
 */
export async function removeParticipant(
  key: string,
  peerId: string,
): Promise<{ name: string; dissolved: boolean; remaining: string | null } | null> {
  const t = threadOf(key);
  if (!t || t.mode === 'direct') return null;
  const name = deviceNameOf(peerId);
  const rest = t.participants.filter((id) => id !== peerId);
  if (rest.length >= 2) {
    // 群的名册就是真相：这次要的就是"把这一台从名册里去掉"，整份 `rest` 直接交出去
    // （其余成员哪怕不在本机设备表里也一个不动）。走 `editThread` 的话，那些"选择框里列不出来"
    // 的成员会被原样补回去 —— 刚点掉的这一台只要也是这种情况，就又回去了。
    if (t.mode === 'group') replace(await api.groupEdit(t.id, rest, t.name));
    else await editThread(key, rest, t.name);
    return { name, dissolved: false, remaining: null };
  }
  await exitThread(key);
  if (rest.length === 1) openDeviceChat(rest[0]);
  return { name, dissolved: true, remaining: rest[0] ?? null };
}

/**
 * 发一条文本消息：一对一 = 给那一台；群发 = 给名单上的每台（各存一份副本、同一个消息 id）；
 * 群聊 = 群里那一条消息流（`group_send`，**不镜像进各台的 1:1**，与群发相反）。
 *
 * 返回这条的 id 与它挂在哪份名单上（界面据此读逐台战果；`null` = 没发）。群消息没有"名单"
 * 那一层，`batchId` 一律是 `null`。
 *
 * `at` = 点名这条消息在时间线上的位置（只有输入区"图文混排"的每一段会点名，见 `sendComposer`）。
 */
export async function sendText(
  key: string,
  text: string,
  at?: number,
  quote: ChatQuote | null = null,
): Promise<{ id: string; batchId: string | null } | null> {
  const t = threadOf(key);
  const body = text.trim();
  if (!t || !body) return null;
  if (t.mode === 'group') {
    const res = await api.groupSend(t.id, body, at, quote);
    replace(res.snapshot);
    return { id: res.id, batchId: null };
  }
  // OrbDrop 的 `chat_send` 不能发给 LocalSend：文本/图片走 `sendLocalSendComposer`，
  // 普通文件走 LocalSend 文件传输。群发名单里理论上不会有 LocalSend（收件人选择框已过滤），
  // 这里防御性地把它剔掉。
  const peers = t.participants.filter((id) => !localSendPeer(id));
  if (!peers.length) return null;
  const res = t.mode === 'direct'
    ? await api.chatSend([peers[0]], body, null, at, quote)
    : await api.chatSend(peers, body, t.id, at, quote);
  replace(res.snapshot);
  return { id: res.id, batchId: res.batchId };
}

/**
 * 立即发送一个表情包（本机已压缩好的图片文件）。
 *
 * 表情按**普通图片消息**走（`docs/stickers.md` §6）：
 * - 一对一 LocalSend：`localsend_send_image`；
 * - 群聊：`group_send_image`；
 * - 一对一 / 群发：`chat_send_image`（群发带这份名单的 id）。
 *
 * 不走草稿，也不占用输入框文字；发送失败把后端原话抛给调用方。
 */
export async function sendSticker(
  key: string,
  path: string,
  name: string,
): Promise<void> {
  const thread = threadOf(key);
  if (!thread) throw new Error(t('这条会话已经不存在了'));
  const lastAt = itemsOf(key).reduce((max, item) => Math.max(max, item.at), 0);
  const at = Math.max(Date.now(), lastAt + 1);
  if (thread.mode === 'group') {
    const res = await api.groupSendImage(thread.id, path, name, at, null);
    replace(res.snapshot);
    return;
  }
  // 与 `sendText` 同一个取法：会话名册就是收件人，不筛设备表 —— 离线设备也要入队，
  // 否则一条本来能等到它上线的消息会被这里判成"没人可发"。
  if (thread.mode === 'direct' && localSendPeer(thread.participants[0])) {
    const res = await api.localsendSendImage(thread.participants[0], path, name, at);
    replace(res.snapshot);
    return;
  }
  const peers = thread.participants.filter((id) => !localSendPeer(id));
  if (!peers.length) throw new Error(t('这条会话里没有能送达的设备'));
  const res = await api.chatSendImage(
    peers,
    path,
    name,
    at,
    thread.mode === 'broadcast' ? thread.id : null,
    null,
  );
  replace(res.snapshot);
}

/** `sendComposer` 的结果：界面据此报"发了几条 / 哪几条没发出去"。 */
export interface ComposerSendResult {
  /** 最后一条**文本**消息的 id（群发那条视图据此读逐台战果；没文本 = `null`）。 */
  textId: string | null;
  /** 那份群发名单的 id（一对一 / 群聊 = `null`）。 */
  batchId: string | null;
  texts: number;
  images: number;
  /** 以实况照片（文件消息）发出去的张数。 */
  files: number;
  /** 没发出去的那几段（已放回草稿：失败不清空，用户不用重打一遍）。 */
  failed: number;
  /** 第一次失败的原因（后端原话；没有失败 = `null`）。 */
  error: string | null;
}

/**
 * 把输入区里那一整条**图文混排**发出去 —— 这段文字 / 这张图 / 后面那段文字，一条一条按
 * 框里的顺序落成消息。
 *
 * 四件事必须一起做对，缺哪件用户都能看出来：
 *
 * 1. **顺序**：整条消息的每一段由**这里**统一编号（`at`），从"现在"起一段加一毫秒。为什么
 *    不能让后端各取各的"现在"：一条里图片夹在两段文字中间时，那几次调用很可能落在同一
 *    毫秒里，而两端的时间线都是按 `at` 排的（同一毫秒就跟着遍历顺序飘）——用户看到的"图在
 *    中间"就散了。图片那一段的号跟着**消息本身**过去（`ChatImage.at`），对端拿它排位置。
 * 2. **一条条发**：串行 `await`，不做并发 —— 并发发出去的三段在时间线上就没有先后可言了。
 * 3. **失败不清空**：哪一段没发出去，那一段原样留在草稿里（发出去的段落不再留）；
 *    一张图失败不影响后面那段文字照发。
 * 4. **图片是消息内容，不是推送**：走 `chat_send_image`（对端直接就能看，没有"接收 / 同意"
 *    那一步，也不进"传输中"那本账）。唯一例外是**群聊**（那一半的收发还没落地，见
 *    docs/p1-implementation.md §33）：群里暂时仍旧按文件推送 —— 也就是说群里的图还要对端
 *    点一次「接收」。
 */
export async function sendComposer(key: string): Promise<ComposerSendResult | null> {
  const thread = threadOf(key);
  if (!thread) return null;
  if (composerSending.has(key)) return null;
  const segs = draftSegsOf(key);
  if (!hasContent(segs)) return null;
  // 这一整条发送共用同一份引用（"图夹在两段文字中间"仍是一条回复）：每一段落成消息都带上。
  const quote = quoteDraftOf(key);
  // 整条消息只认发送那一刻的「发送实况照片」开关：异步发送期间用户再切换，也不该让同一批
  // 图片里前面的按实况发、后面的按静态发。
  const sendLive = liveSendOn;
  // LocalSend 会话有专用发送路径（`sendLocalSendComposer`）；这里拦住误走 OrbDrop
  // `sendComposer` 的调用。草稿原样留着，不写回（用户没发出去的东西不该被这里吞掉）。
  if (thread.mode !== 'group' && thread.participants.length > 0 && thread.participants.every(localSendPeer)) {
    return {
      textId: null,
      batchId: null,
      texts: 0,
      images: 0,
      files: 0,
      failed: segs.filter((s) => s.kind === 'text').length,
      error: t('LocalSend 会话请使用专用文本输入'),
    };
  }
  composerSending.add(key);
  // 提交即从草稿移出本次分段与引用：发送期间输入的是全新草稿，成功不触碰它。
  commitComposerDraft(key, quote);
  try {
    return await sendComposerInner(key, thread, segs, quote, sendLive);
  } finally {
    composerSending.delete(key);
  }
}

/** `sendComposer` 的实际发送体（调用方已持有 `composerSending` 锁）。 */
async function sendComposerInner(
  key: string,
  thread: ConvoThread,
  segs: ComposerSeg[],
  quote: ChatQuote | null,
  sendLive: boolean,
): Promise<ComposerSendResult> {
  // 这一整条的时间戳：从"现在"起严格递增，且**排在已有消息之后**（同一毫秒里发第二条时，
  // 不能让它落到上一条前面去）。
  const lastAt = itemsOf(key).reduce((max, i) => Math.max(max, i.at), 0);
  let stamp = Math.max(Date.now(), lastAt + 1);
  const nextStamp = () => stamp++;

  // 这条会话该发给谁（与 App.svelte 的 `convoSendTargets` 同一套：名册里那些已经不在本机
  // 设备表里的成员寻不到址），以及这份记录挂在哪份群发名单上。
  const peers = getDevices().filter((d) => thread.participants.includes(d.id)).map((d) => d.id);
  const chatBatchId = thread.mode === 'broadcast' ? thread.id : '';
  const groupId = thread.mode === 'group' ? thread.id : '';
  const groupMembers = thread.mode === 'group' ? (groupOf(thread.id)?.members ?? []) : [];

  /** 图片消息（群聊走 groupSendImage 不依赖设备表；一对一 / 群发按设备寻址）。 */
  const ensureImageTargets = () => {
    if (thread.mode === 'group') return;
    if (!peers.length) throw new Error(t('这条会话里没有能送达的设备'));
  };
  /**
   * 文件推送需要真实的设备地址：群聊里名册有、本机设备表却没有的成员没法推到，不能悄悄
   * 当成全都发出去了 —— 当场阻止并把缺失成员写进错误里，草稿保留。
   */
  const ensurePushTargets = () => {
    if (thread.mode === 'group') {
      const known = new Set(peers);
      const missing = thread.participants
        .filter((id) => !known.has(id))
        .map((id) => groupMembers.find((m) => m.id === id)?.name.trim() || id)
        .join(t('、'));
      if (missing) {
        throw new Error(t('群成员不在设备列表中，无法发送文件：{names}', { names: missing }));
      }
    }
    if (!peers.length) throw new Error(t('这条会话里没有能送达的设备'));
  };
  const sendInlineImage = async (path: string, name: string, at: number) => {
    if (thread.mode === 'group') {
      const res = await api.groupSendImage(thread.id, path, name, at, quote);
      replace(res.snapshot);
    } else {
      ensureImageTargets();
      const res = await api.chatSendImage(peers, path, name, at, chatBatchId || null, quote);
      replace(res.snapshot);
      result.batchId ??= res.batchId;
    }
    result.images += 1;
  };
  const failedSegs: ComposerSeg[] = [];
  const result: ComposerSendResult = {
    textId: null,
    batchId: null,
    texts: 0,
    images: 0,
    files: 0,
    failed: 0,
    error: null,
  };
  for (const seg of segs) {
    try {
      if (seg.kind === 'text') {
        // 空白的文字段（比如两张图之间用户多敲了个空格）不该落成一条空消息。
        if (!seg.text.trim()) continue;
        const res = await sendText(key, seg.text, nextStamp(), quote);
        if (res) {
          result.textId = res.id;
          if (res.batchId) result.batchId = res.batchId;
          result.texts += 1;
        }
        continue;
      }
      // 图片那一段：这里是"路径 + 名字"两条信息，后端把字节读进来、落成会话内容再发出去。
      const at = nextStamp();
      const state = liveStateOf(seg);
      // 每张 Live 图片上的 LIVE 徽标单独决定这张是否发实况；缺省（旧草稿/测试）沿用全局开关。
      const explicitChoice = typeof seg.sendLive === 'boolean';
      const wantsLive = explicitChoice ? seg.sendLive === true : sendLive;
      const strictStatic = explicitChoice ? !wantsLive && state === 'live' : !sendLive;
      if (state === 'live' && wantsLive) {
        // 发送实况：原始 JPEG+MP4 原样走文件传输引擎（push_paths live=true），
        // 不受 8MB 内联图片上限限制；双端文件消息气泡带 LIVE 标记。
        ensurePushTargets();
        // 覆盖名与气泡显示名一致（vivo 配对合成后的暂存路径带 `-live-<hash>`，不能拿
        // basename 当对端落盘名）。
        const batch = await api.pushPaths([seg.path], peers, at, [seg.name], true, groupId || undefined, quote);
        noteOutgoingFiles(
          peers,
          [{ path: seg.path, name: seg.name, isDir: false, size: seg.size, live: true }],
          batch,
          chatBatchId,
          groupId,
          at,
          true,
          quote,
        );
        result.files += 1;
      } else if (strictStatic) {
        // 这张 Live 关闭了实况（或未显式选择且沿用旧的全局关闭策略）：不信任草稿缓存的
        // liveState——经 live_prepare_static 原子锁定静态字节；reject/回原路径即拦截并保留草稿。
        const st = await prepareLiveStaticOrThrow(seg.path, seg.name);
        if (canSendAsImageMessage(seg.name, st.size)) {
          await sendInlineImage(st.path, seg.name, at);
        } else {
          ensurePushTargets();
          const batch = await api.pushPaths([st.path], peers, at, [seg.name], false, groupId || undefined, quote);
          noteOutgoingFiles(
            peers,
            [{ path: st.path, name: seg.name, isDir: false, size: st.size, live: false }],
            batch,
            chatBatchId,
            groupId,
            at,
            false,
            quote,
          );
          result.files += 1;
        }
      } else if (state !== 'not_image' && canSendAsImageMessage(seg.name, seg.size)) {
        await sendInlineImage(seg.path, seg.name, at);
      } else {
        // 普通静态图（不显示 LIVE 开关）/非图片：保持原有普通文件发送路径，live=false。
        ensurePushTargets();
        const batch = await api.pushPaths([seg.path], peers, at, [seg.name], false, groupId || undefined, quote);
        noteOutgoingFiles(
          peers,
          [{ path: seg.path, name: seg.name, isDir: false, size: seg.size, live: false }],
          batch,
          chatBatchId,
          groupId,
          at,
          false,
          quote,
        );
        result.files += 1;
      }
    } catch (e) {
      result.failed += 1;
      result.error ??= e instanceof Error ? e.message : String(e);
      failedSegs.push(seg);
    }
  }

  // 提交时已从草稿移出；这里只把失败分段并回发送期间的新草稿，成功不触碰新输入
  // （见 `finishComposerDraft`）。
  finishComposerDraft(key, segs, failedSegs, quote);
  return result;
}

/**
 * 把一批图片按**图片消息**依次发给一台设备（系统分享进来的图片走这里）。
 *
 * 一对一：LocalSend 设备走 `localsend_send_image`，OrbDrop 设备走 `chat_send_image`（目标就是
 * 这一台，不经过群发/群聊）。每张图时间戳严格递增，排在已有消息之后；单张失败不挡后面的，
 * 返回第一份错误与下一个可用时间戳（文件推送的记录要接在它们后面）。
 */
export async function sendSharedImagesToDevice(
  peerId: string,
  images: { path: string; name: string; size: number }[],
  startAt?: number,
): Promise<{ sent: number; error: string | null; nextAt: number }> {
  let stamp = startAt ?? Date.now();
  let sent = 0;
  let firstError: string | null = null;
  const local = localSendPeer(peerId);
  for (const img of images) {
    const at = stamp++;
    try {
      if (local) {
        replace((await api.localsendSendImage(peerId, img.path, img.name, at)).snapshot);
      } else {
        replace((await api.chatSendImage([peerId], img.path, img.name, at, null, null)).snapshot);
      }
      sent++;
    } catch (e) {
      firstError ??= e instanceof Error ? e.message : String(e);
    }
  }
  return { sent, error: firstError, nextAt: stamp };
}

/**
 * LocalSend 会话里选择/粘贴的图片：按**图片消息**发出去（输入区整条发送走
 * `sendLocalSendComposer`；这个函数给“只选图片、立刻发”的入口用）。
 *
 * 线上仍是 LocalSend 文件传输（协议没有图片消息类型），但本机记录走
 * `localsend_messages`，只有 `发送中/已送达/未送达` 三档；**不建推送批次、没有停止按钮**。
 * 与 OrbDrop 的 `chat_send_image` 是同一个界面语义，只是传输协议不同。
 */
export async function sendLocalSendImages(
  peerId: string,
  images: { path: string; name: string; size: number }[],
): Promise<void> {
  let firstError: string | null = null;
  for (const img of images) {
    try {
      const res = await api.localsendSendImage(peerId, img.path, img.name);
      replace(res.snapshot);
    } catch (e) {
      firstError ??= e instanceof Error ? e.message : String(e);
    }
  }
  if (firstError) throw new Error(firstError);
}

/**
 * 把 LocalSend 会话输入区里的整条内容发出去。
 *
 * 输入区与 OrbDrop 共用同一份富文本草稿（文字/图片按框里的顺序排列）；LocalSend 没有
 * 混合消息类型，所以这里按段依次发：文字走 `localsend_send_text`，图片走
 * `localsend_send_image`（本机是图片消息，线上是文件传输）。时间戳由这里统一递增，
 * 两端看到的就是用户在框里排的顺序。
 */
export async function sendLocalSendComposer(key: string): Promise<ComposerSendResult | null> {
  const thread = threadOf(key);
  if (!thread || thread.mode !== 'direct') return null;
  if (composerSending.has(key)) return null;
  const segs = draftSegsOf(key);
  if (!hasContent(segs)) return null;
  const peerId = thread.participants[0];
  if (!peerId) return null;
  const quote = quoteDraftOf(key);
  composerSending.add(key);
  commitComposerDraft(key, quote);
  try {
    return await sendLocalSendComposerInner(key, peerId, segs, quote);
  } finally {
    composerSending.delete(key);
  }
}

/** `sendLocalSendComposer` 的实际发送体（调用方已持有 `composerSending` 锁）。 */
async function sendLocalSendComposerInner(
  key: string,
  peerId: string,
  segs: ComposerSeg[],
  quote: ChatQuote | null,
): Promise<ComposerSendResult> {
  const lastAt = itemsOf(key).reduce((max, i) => Math.max(max, i.at), 0);
  let stamp = Math.max(Date.now(), lastAt + 1);
  const nextStamp = () => stamp++;

  const failedSegs: ComposerSeg[] = [];
  const result: ComposerSendResult = {
    textId: null,
    batchId: null,
    texts: 0,
    images: 0,
    files: 0,
    failed: 0,
    error: null,
  };
  for (const seg of segs) {
    try {
      if (seg.kind === 'text') {
        if (!seg.text.trim()) continue;
        const res = await api.localsendSendText(peerId, seg.text, nextStamp());
        replace(res.snapshot);
        result.textId = res.id;
        result.texts += 1;
      } else {
        const res = await api.localsendSendImage(peerId, seg.path, seg.name, nextStamp());
        replace(res.snapshot);
        result.images += 1;
      }
    } catch (e) {
      result.failed += 1;
      result.error ??= e instanceof Error ? e.message : String(e);
      failedSegs.push(seg);
    }
  }

  // 提交时已从草稿移出；这里只把失败分段并回发送期间的新草稿，成功不触碰新输入。
  finishComposerDraft(key, segs, failedSegs, quote);
  return result;
}

/**
 * 接受一条群邀请 —— 从这一刻起它才算群（进会话列表），并直接打开它。
 *
 * **拒绝的群不进会话列表**：邀请只从 `pendingGroups` 进会话列表那张卡，点「加入」才
 * 落到 `groups` 里（后端 `group_join`）。
 */
export async function joinGroup(id: string): Promise<void> {
  replace(await api.groupJoin(id));
  openConversation(groupKey(id));
}

/** 拒绝一条群邀请：邀请卡跟着快照一起消失（本地记下"拒绝过"，同一份邀请不会再弹）。 */
export async function dismissGroup(id: string): Promise<void> {
  replace(await api.groupDismiss(id));
}

/** 清空与一台设备的聊天记录。 */
export async function clearPeer(peerId: string): Promise<void> {
  replace(await api.chatClear(peerId));
  // 后端那份清掉了，本机这条文件消息也一起走 —— 只清一半的话，会话列表的"最近一条"
  // 还会挂着一条已经不存在的记录。
  dropLocalFiles(peerId);
  // 这条会话名下的草稿也一起丢：它里面的图片段挂着预览用的 `blob:` URL，`draft` 是按会话累积的，
  // 不清就会跟着这条已经不存在的会话一直活着。正开着这条会话时改为推迟回收（见 `dropDraft`）。
  dropDraft(deviceKey(peerId));
}

/**
 * 清空单聊时丢掉这台设备的**单聊/群发**本机文件消息，保留 `groupId` 非空的群文件记录
 * （与后端 `chat::clear_peer` 同一口径），并把剩下的那份写回后端，避免重启后群文件记录丢失。
 */
function dropLocalFiles(peerId: string) {
  const list = files[peerId];
  if (!list) return;
  const kept: ChatFileMsg[] = [];
  let dropped = false;
  for (const f of list) {
    if (f.groupId) {
      kept.push(f);
    } else {
      dropped = true;
      forgetImage(f.path);
    }
  }
  const next = { ...files };
  if (kept.length) next[peerId] = kept;
  else delete next[peerId];
  files = next;
  if (dropped) persistFiles([peerId]);
}

/** 丢掉发到某一个群的本机文件消息记录（清空群聊天记录时用；只按 `groupId` 匹配）。 */
function dropGroupFiles(groupId: string) {
  if (!groupId) return;
  let hit = false;
  const next: Record<string, ChatFileMsg[]> = {};
  for (const [peerId, list] of Object.entries(files)) {
    const kept = list.filter((f) => f.groupId !== groupId);
    if (kept.length === list.length) {
      next[peerId] = list;
    } else {
      hit = true;
      for (const f of list) {
        if (f.groupId === groupId) forgetImage(f.path);
      }
      if (kept.length) next[peerId] = kept;
    }
  }
  if (hit) files = next;
}

/** 面板打开时拉一次（浮层每次展开都拉：收起期间可能收到过消息）。 */
export async function refresh(): Promise<void> {
  try {
    replace(await api.chatSnapshot());
  } catch (e) {
    console.error('读取会话失败:', e);
  }
}

// ── 文件消息（发送侧 / 接收侧）────────────────────────────────────────────

function patchFiles(peerId: string, fn: (list: ChatFileMsg[]) => ChatFileMsg[]) {
  // 与后端 `MAX_PER_PEER` 同一保留策略：超出 500 条时先裁掉旧的已结束记录，
  // 进行中的传输优先保留；内存与落盘（persistFiles）始终是同一份已裁剪的列表。
  files = { ...files, [peerId]: trimChatFiles(fn(files[peerId] ?? [])) };
}

/**
 * 把这几台设备的文件消息记录写回后端（`chat_files_set`）。
 *
 * **只在能定下来的时刻叫**（刚发出 / 刚收到 / 接受或拒绝 / 收完或失败 / 整批走完）：
 * 传输中的进度每 200ms 一跳，那是内存里的事，每拍都写一次盘（`chat.dat` 整份重写）
 * 纯属白花 —— 而断了的那一刻，后端重启扫尾会把还在传的那条落成终态。
 *
 * 失败只记一行：这是"记录"的持久化，把它变成用户可见的错误没有出口（下一次能定下来的
 * 时刻会再写一遍）。命令不返回快照的更新（后端也不推 `chat://changed`）—— 界面手上这份
 * 就是它的作者。
 */
function persistFiles(peerIds: Iterable<string>) {
  for (const peerId of new Set(peerIds)) {
    void api.chatFilesSet(peerId, files[peerId] ?? []).catch((e) => console.error('保存文件记录失败:', e));
  }
}

/**
 * 本机选了文件发出去：**每台目标各一条气泡**（群发过去的那份在每台设备的会话里各算一条，
 * 与文本消息同一个道理），都挂在同一个 `batchId` 上。
 *
 * `chatBatchId` = 这次是从哪个群发里发的（空 = 不是群发）；`groupId` = 这次是发到哪个群里
 * （空 = 不是群里发的）—— 群那条视图按 `groupId` 筛出记录，两个字段互斥（群聊不镜像进 1:1，
 * 群里发文件就是"拿群成员当收件人跑一次多目标推送"）。调用方（App）从**当前开着的那条会话**
 * 读它们。
 *
 * `at` = 这条气泡在时间线上的位置。0（默认）= 当场取现在；输入区那条"图文混排"的路会点名给它
 * （见 `sendComposer`）—— 那时图片夹在前后两段文字中间，位置必须由界面统一排。
 */
export function noteOutgoingFiles(
  peerIds: string[],
  items: LocalPick[],
  push: PushBatch,
  chatBatchId: string,
  groupId = '',
  at = 0,
  live = false,
  quote: ChatQuote | null = null,
) {
  const pushBatchId = push.batchId;
  // 逐台状态当场就有了（`push_paths` 回来的那份快照）——不等 `push://batch` 再回一条：
  // 未绑定的对端停在"等待同意"时不会有下一条事件，那条记录下面就会一直空着。
  const perTargets = push.targets.map((t) => ({ peerId: t.peerId, inviteId: t.inviteId, state: t.state }));
  const livePeers = peerIds.filter(known);
  if (!livePeers.length) return;
  const base = at || Date.now();
  const liveFlag = live || !!push.live;
  for (const peerId of livePeers) {
    const added: ChatFileMsg[] = items.map((it, i) => ({
      id: `file:${pushBatchId}:${i}`,
      at: base + i,
      fromMe: true,
      name: it.name,
      isDir: it.isDir,
      peerId: '',
      size: it.isDir ? t('文件夹') : formatFileSize(it.size),
      targets: livePeers.length,
      failed: 0,
      pct: 0,
      sending: true,
      batchId: pushBatchId,
      chatBatchId,
      groupId,
      perTargets,
      inviteId: '',
      upload: false,
      inviteState: '',
      received: 0,
      bytes: 0,
      // 源文件本来就在这台机器上：点这条气泡开的就是它（零拷贝，与文件标签页双击一格同一落点）。
      path: it.path,
      count: 0,
      live: liveFlag || !!it.live,
      quote: quote ?? null,
    }));
    patchFiles(peerId, (list) => [...list, ...added]);
  }
  persistFiles(livePeers);
}

/** 推送批次快照 → 那一批文件消息的进度与成败（右下角那张卡是唯一的数据来源）。 */
export function noteBatch(b: PushBatch) {
  let hit = false;
  const next: Record<string, ChatFileMsg[]> = {};
  const touched: string[] = [];
  for (const [peerId, list] of Object.entries(files)) {
    next[peerId] = list.map((f) => {
      if (f.batchId !== b.batchId) return f;
      hit = true;
      touched.push(peerId);
      const sending = b.waiting > 0;
      const pct = b.total > 0 ? Math.min(100, Math.round((b.received / b.total) * 100)) : 0;
      return {
        ...f,
        targets: b.targets.length,
        failed: b.failed,
        pct: sending ? pct : 100,
        sending,
        perTargets: b.targets.map((t) => ({ peerId: t.peerId, inviteId: t.inviteId, state: t.state })),
        // 结算后就把卡片 id 摘掉：卡片 3 秒后从界面上消失，气泡不能跟着变成空数据。
        batchId: sending ? f.batchId : '',
      };
    });
  }
  if (hit) files = next;
  // 只有**整批走完**这一拍值得落盘（进度那几拍不写，见 `persistFiles`）。
  if (hit && b.waiting === 0) persistFiles(touched);
}

/** 收到一条推送邀请：会话里落下那张「接收 / 拒绝」卡（落在与推送方的那条会话里）。 */
export function noteInboundInvite(inv: PushInvite) {
  const peerId = inv.sender.id;
  const msg: ChatFileMsg = {
    id: `invite:${inv.inviteId}`,
    // **发送方给的**位置（不是"收到的这一刻"）：一次发出去的一整条里，图片夹在前后两段文字
    // 中间时，只有它能让对端排出同一个顺序（见 `sendComposer` / `WsEvent::PushInvite::at`）。
    // 老对端不带（0）→ 退回收到的那一刻。
    at: inv.at || Date.now(),
    fromMe: false,
    name: inv.name,
    isDir: inv.isDir,
    peerId,
    size: inv.size > 0 ? formatFileSize(inv.size) : t('文件夹'),
    targets: 0,
    failed: 0,
    pct: 0,
    sending: false,
    batchId: '',
    chatBatchId: '',
    groupId: inv.groupId ?? '',
    perTargets: [],
    inviteId: inv.inviteId,
    // 上传到共享项：收完的文案是"写入共享项"，不是"保存到下载目录"。
    upload: !!inv.upload,
    // 后端自动收下了（普通推送 = 已配对 + 长连接在线，或已配对 + 开着「自动接收」；
    // 上传到共享项 = 已配对 + 长连接在线 + 开播）：卡片直接是"接收中"。
    inviteState: inv.auto ? 'accepted' : 'pending',
    received: 0,
    bytes: inv.size,
    // 落在哪只有后端知道：收完那一刻由 `push://done` 的 `dest` 补上（见 `noteInviteDone`）。
    path: '',
    count: inv.count,
    live: !!inv.live,
    quote: inv.quote ?? null,
  };
  patchFiles(peerId, (list) => (list.some((f) => f.inviteId === inv.inviteId) ? list : [...list, msg]));
  persistFiles([peerId]);
}

/**
 * 那条邀请被收下了（本机点「接收」，或后端自动收下）。
 *
 * 落盘的只是"这台设备此刻的记录"：`accepted` 不是终态，进程断在这儿时重启扫尾会把它落成
 * 终态（接收失败）—— 这里写一次是为了让**已经走过的决定**（用户点过接收）不随崩溃消失。
 */
export function noteInviteAccepted(inviteId: string) {
  persistFiles(patchInvite(inviteId, (f) => (f.inviteState === 'pending' ? { ...f, inviteState: 'accepted' } : f)));
}

/** 接收进度（`push://progress`）。 */
export function noteInviteProgress(inviteId: string, received: number, total: number) {
  patchInvite(inviteId, (f) => {
    const bytes = total || f.bytes;
    // **百分比在这里算**（P1-13③）：桌面端的气泡是拿 `received/bytes` 现算的，而移动端的
    // 「传输」页读的是 `pct` —— 只有发送侧那条路写它，接收侧一直是 0，于是手机上收到的
    // 传输永远显示 0%、进度条不动。收侧与发侧共用这一份，两边就都对了。
    const pct = bytes > 0 ? Math.min(100, Math.max(0, Math.round((received / bytes) * 100))) : f.pct;
    return {
      ...f,
      received,
      bytes,
      pct,
      inviteState: f.inviteState === 'pending' ? 'accepted' : f.inviteState,
    };
  });
}

/**
 * 落盘那一层目录 + 这条消息 → 本机上这一项的绝对路径。
 *
 * **多选合并成的那一条只能开目录**：`name`（共同父目录名 /「N 项」）只是显示用的，落盘根下面
 * 躺着的是**每个源自己的名字**（后端 `manifest_for_paths` 就是这么排的），拿显示名去拼会指到
 * 一个不存在的地方。单项推送才拼得准 —— 清单里那个顶层路径就是它自己的名字。
 * 分隔符跟 `dest` 走：Windows 给的是反斜杠，安卓给的是斜杠。
 */
function landingPath(dest: string, f: ChatFileMsg): string {
  if (f.count > 1) return dest;
  const sep = dest.includes('\\') && !dest.includes('/') ? '\\' : '/';
  return dest.endsWith(sep) ? dest + f.name : dest + sep + f.name;
}

/**
 * 这条邀请是不是**别人推给本机**的（会话里找得到那张接收卡）。
 *
 * `push://done` 两侧都会发：接收侧要报"收到 / 已取消 / 失败"，发送侧的同一条事件由
 * `push://batch` 收尾。发送侧没有这张卡，据此把那几句 toast 挡掉（否则会报成「文件」）。
 */
export function hasIncomingInvite(inviteId: string): boolean {
  if (!inviteId) return false;
  for (const list of Object.values(files)) {
    for (const f of list) {
      if (!f.fromMe && f.inviteId === inviteId) return true;
    }
  }
  return false;
}

/**
 * 那条邀请的终局：已接收 / 已拒绝 / 接收失败。
 *
 * `dest` = 后端随 `push://done` 给的那一层**落盘目录**（普通推送 = `<落盘目录>/<发送方名>`，
 * S-12 关掉那层时就是落盘根本身；上传到共享项 = 共享项目录），只有"已接收"才有。它是会话里
 * 那条气泡「打开」的**唯一路径来源**：
 * 东西落在哪只有后端知道，界面不自己拼目录名（同名/改写与净化都在后端）。
 */
export function noteInviteDone(inviteId: string, outcome: 'received' | 'rejected' | 'failed' | 'cancelled', dest = '') {
  // 收尾了就不存在"暂停/继续"这回事：那条圆环随后会被终态气泡替换掉。
  setInvitePaused(inviteId, false);
  persistFiles(
    patchInvite(inviteId, (f) => ({
      ...f,
      inviteState: outcome,
      sending: false,
      path: outcome === 'received' && dest ? landingPath(dest, f) : f.path,
    })),
  );
}

/** 改这条邀请所在的那几条文件消息，返回**改到了哪几台设备**（调用方据此决定要不要落盘）。 */
function patchInvite(inviteId: string, fn: (f: ChatFileMsg) => ChatFileMsg): string[] {
  const hit: string[] = [];
  const next: Record<string, ChatFileMsg[]> = {};
  for (const [peerId, list] of Object.entries(files)) {
    next[peerId] = list.map((f) => {
      if (f.inviteId !== inviteId) return f;
      hit.push(peerId);
      return fn(f);
    });
  }
  if (hit.length) files = next;
  return hit;
}

// 后端每改一次会话就推一份整快照过来（与推送卡片同一条路数）。
const initListeners: Promise<void> = (async () => {
  await listen<ChatSnapshot>('chat://changed', (ev) => {
    replace(ev.payload);
  });
  // 启动先拉一次：上次关掉应用之后收到的消息，未读角标得在**还没打开浮层时**就是对的
  // （浮层展开时那次 `refresh` 只补得了"收起期间"的那一段）。
  await refresh();
})();

export function cleanup() {
  void initListeners;
}