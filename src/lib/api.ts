import { invoke } from '@tauri-apps/api/core';
import type { ShareItem, SharePeerGrant, AppSettings, PeerDevice, PeerShareItem, TreeEntry, PushInvite, PushBatch, BcTarget, BcStatus, DragOutSource, DragTicket, FsDrive, FsListing, LocalPick, PickerFavorite, PickedFile, InstalledApp, ChatFileMsg, ChatQuote, ChatSnapshot, ChatExportResult, InboxEntry, InboxChild, SavedFile, RelayTraffic, UpdateState, KeepAliveState, OpenedPage, NotifyState, LocalSendStatus, ShortcutStatus, FirewallStatus, AndroidShareState, AndroidShareRoot, AndroidShareListing, ShareUpdateEntry, StickerItem, StickerSearch, StickerSync, StickerFetch, StickerAddInput, BlockedPeer, ShareTrashList, ShareTrashProbe, ShareTrashRestoreOutcome } from './types';
import type { ScreenMetrics, ScreenRect } from './orbLayout';
import type { TrayCardPayload } from './traySummary';
import type { DeviceShareChange } from './shareAccess';

// Share management
export function addShare(path: string): Promise<ShareItem> {
  return invoke('add_share', { path });
}

export function listShares(): Promise<ShareItem[]> {
  return invoke('list_shares');
}

export function removeShare(shareId: string): Promise<void> {
  return invoke('remove_share', { shareId });
}

/**
 * 删除本机共享项里的一个**文件或目录**（右键「删除文件 / 删除文件夹」）。
 *
 * 文件直接删、目录递归删；共享项根由后端拒绝。删除会真的从磁盘移除，后端同时记一条
 * `deleted` 更新记录，并作为本机 watcher 的变更广播给开播设备。
 */
export function deleteShareEntry(shareId: string, pathInShare: string): Promise<void> {
  return invoke('delete_share_entry', { shareId, pathInShare });
}

export function renameShare(shareId: string, name: string): Promise<void> {
  return invoke('rename_share', { shareId, name });
}

/** 按给定 id 顺序重排本机共享项（拖拽排序）；对端顺序跟随共享方数组顺序。 */
export function reorderShares(shareIds: string[]): Promise<void> {
  return invoke('reorder_shares', { shareIds });
}

export function toggleBroadcast(shareId: string, enabled: boolean): Promise<void> {
  return invoke('toggle_broadcast', {
    req: { shareId, enabled },
  });
}

/**
 * 整份保存共享项的「共享范围 + 权限」（共享设置弹窗每一下改动走这一条）。
 *
 * `peerAccess === null` = 所有设备（用 `allowWriteBack` / `includeHidden` 统一权限）；
 * 数组 = 仅指定设备（每台自带两项权限，`[]` = 一台都没选）。未广播时也能保存，
 * 下次开启广播才生效。
 */
export function setShareAccess(
  shareId: string,
  peerAccess: SharePeerGrant[] | null,
  allowWriteBack: boolean,
  includeHidden: boolean,
): Promise<void> {
  return invoke('set_share_access', {
    req: { shareId, peerAccess, allowWriteBack, includeHidden },
  });
}

/**
 * 从设备视角批量修改共享项权限（设备页「共享权限」）：只提交真正变化的共享项，
 * 后端整批原子落盘；某共享项原本是「所有设备」时会按当前已配对设备材料化为「仅指定设备」。
 */
export function setDeviceShareAccess(peerId: string, changes: DeviceShareChange[]): Promise<void> {
  return invoke('set_device_share_access', {
    req: { peerId, changes },
  });
}

/**
 * 共享项的免配对下载链接（右键「复制下载链接」）。
 *
 * 后端只给**开着广播开关**的共享项生成；`path` 是共享项内相对路径（空串 = 根）。
 * 返回的 URL 用 `http://`：主端口默认只服务回环明文，但共享链接是唯一例外
 * （`net::dispatch_conn` 只放行 `GET/HEAD /s/<id>`），另一台设备的浏览器打开就直接下载，
 * 不会先弹自签证书警告。
 */
export function shareDownloadUrl(
  shareId: string,
  path = '',
  name = '',
  isDir = false,
): Promise<string> {
  return invoke('share_download_url', { shareId, path, name, isDir });
}

// Settings
export function getSettings(): Promise<AppSettings> {
  return invoke('get_settings');
}

/**
 * 移动端界面回到前台时通知后端：立刻探活并唤醒记着长连接设备的拨号循环。
 *
 * 与原生窗口事件（`WindowEvent::Resumed` / `Focused(true)`）及 Android `MainActivity.onResume`
 * 走同一个后端幂等入口（`ws::resume_on_foreground` 内部防抖），重复调用无副作用。
 */
export async function appForeground(): Promise<void> {
  await invoke('app_foreground');
}

export function updateSettings(s: Partial<AppSettings> & { port: number; downloadDir: string; deviceSubdir: boolean; autoAcceptPaired: boolean; downloadMode: string; deviceName: string; language: string; autoStart: boolean; bcExePath: string; autoBroadcastNew: boolean; stickerSuggestEnabled?: boolean; groupRelay: boolean; allowRelay: boolean; relayMemory: boolean; transferWorkers: number; transferBlockMb: number; showOrb?: boolean }): Promise<AppSettings> {
  return invoke('update_settings', { req: s });
}

/**
 * LocalSend 兼容面的运行时状态：发现是否在跑、53317 是监听/被占/回落。
 *
 * 与 `getSettings().localsendEnabled` 分开：那是用户意图，这是运行结果。
 */
export function localsendStatus(): Promise<LocalSendStatus> {
  return invoke('localsend_status');
}

/**
 * 立即开/关 LocalSend 兼容（**不等设置页的「保存设置」**）。
 *
 * 后端落盘后立刻起停；返回最新运行状态。只有写盘失败才 reject —— 53317 被占用、
 * 本机离线都属于返回状态里的“降级/暂停”，不是失败（不要因此把开关弹回）。
 */
export function setLocalsendEnabled(enabled: boolean): Promise<LocalSendStatus> {
  return invoke('set_localsend_enabled', { enabled });
}

/**
 * 让后台 guard 立刻补一拍（重新尝试 53317 / UDP 发现）。
 *
 * **不重启兼容层**：在途传输不会被掐断。不返回状态 —— 随后由 `localsend://status` 推。
 */
export function localsendRetry(): Promise<void> {
  return invoke('localsend_retry');
}

/**
 * 切换界面语言：后端立即落盘，并让托盘菜单/通知栏的原生文案跟着换。
 *
 * 与 `updateSettings` 分开：语言是"选了就生效"的一档，不该等设置面板的「保存」。
 * 前端界面由 `$lib/i18n.svelte` 的 `setLanguagePreference` 当场切换。
 */
export function setLanguage(preference: string): Promise<AppSettings> {
  return invoke('set_language', { preference });
}

// 全局显隐快捷键（F-03）：注册、状态与录制。
// 与 `updateSettings` 分开：注册是**系统动作**，失败要保留旧键；整份设置保存不该把它
// 悄悄改掉。设置页的录制流程 = begin → 前端收键 → end（成功保存 / 失败或取消恢复旧键）。

export function getShortcutStatus(): Promise<ShortcutStatus> {
  return invoke('get_shortcut_status');
}

/** 改键；空串 = 禁用。后端先注册成功再落盘，失败时旧键继续可用。 */
export function setToggleShortcut(shortcut: string): Promise<AppSettings> {
  return invoke('set_toggle_shortcut', { shortcut });
}

/** 录制开始：临时卸下当前热键，避免按下旧组合时直接触发面板切换。 */
export function beginShortcutCapture(): Promise<void> {
  return invoke('begin_shortcut_capture');
}

/** 录制结束：`shortcut = null` 取消并恢复旧键；空串 = 明确禁用。 */
export function endShortcutCapture(shortcut: string | null): Promise<AppSettings> {
  return invoke('end_shortcut_capture', { shortcut });
}

// Windows 防火墙放行（N-06）：首次运行提示 + 设置页状态/补加。
// 规则按程序路径绑定，不依赖端口号；非 Windows 平台 `supported = false`。

/** 查询当前 exe 的防火墙放行状态（内部会跑一次 PowerShell，后端放在阻塞线程）。 */
export function firewallStatus(): Promise<FirewallStatus> {
  return invoke('firewall_status');
}

/** 用户点「允许访问」：经 UAC 提权按程序路径添加入站规则；取消授权会 reject。 */
export function firewallAllow(): Promise<FirewallStatus> {
  return invoke('firewall_allow');
}

/** 首次运行提示点「稍后」：按当前 exe 路径记住，不再自动弹（设置页仍可补加）。 */
export function firewallDismiss(): Promise<FirewallStatus> {
  return invoke('firewall_dismiss');
}

// 自更新（桌面端 + 安卓端共用同一套后端逻辑，见 `src-tauri/src/update/`）。
// 三条命令都只是"发起"：真正的进展靠 `update://state` 事件推回来（整份快照）。
export function updateState(): Promise<UpdateState> {
  return invoke('update_state');
}

/** `force = true`（用户手动点）忽略后端的静默检查缓存与失败退避。 */
export function updateCheck(force: boolean): Promise<UpdateState> {
  return invoke('update_check', { force });
}

/** 记下「稍后」的是哪一版（后端落盘；手动检查会清掉它）。 */
export function updateDismiss(version: string | null): Promise<UpdateState> {
  return invoke('update_dismiss', { version });
}

/** 下载并安装：桌面端会覆盖当前 exe 并重启（进程随之结束），安卓端拉起系统安装器。 */
export function updateApply(): Promise<void> {
  return invoke('update_apply');
}

// Server info
export function getActualPort(): Promise<number> {
  return invoke('get_actual_port');
}

/**
 * 运行平台（编译期常量，不是 UA）。界面只用它换文案与快捷键写法：
 * 资源管理器 / Finder、Ctrl+V / ⌘V、BC 的示例路径。
 */
export function runtimeInfo(): Promise<{ os: 'windows' | 'macos' | 'linux' | 'android' | 'ios' | string; arch: string; desktop: boolean }> {
  return invoke('runtime_info');
}

/**
 * 本机内网 IPv4 地址（左下角「IP:端口」用）。`primary` 是界面显示的那一个，
 * `all` 含其余几块网卡的地址 —— 多网卡时悬停提示要把它列全。
 */
export function localAddresses(): Promise<{ primary: string | null; all: string[] }> {
  return invoke('local_addresses');
}

export function listDevices(): Promise<PeerDevice[]> {
  return invoke('list_devices');
}

/**
 * 本机给设备起的备注（F-101，`设备 id → 备注`），整份读一次。
 *
 * 为什么单独取这一份：备注**不跟着设备行走** —— 没有那一行的设备（未配对、也不在地址簿，
 * 重启即忘）在会话列表里照样要显示成用户起的备注，而 `list_devices` 里根本没有它的行。
 */
export function deviceRemarks(): Promise<Record<string, string>> {
  return invoke('list_device_remarks');
}

// 中转（F-106 / S-09）：本机替别人中转的**累计流量**与连接数 —— 设置里显示"替别人搬了多少"。
export function relayTraffic(): Promise<RelayTraffic> {
  return invoke('relay_traffic');
}

export function startHttpServer(): Promise<number> {
  return invoke('start_http_server');
}

/**
 * 本机「在线 / 离线」（面板右上角状态框）：`false` = 隐身。
 *
 * 离线 = 不广播 mDNS + 断开全部长连接 + 拒收一切入站请求（对端的探活因此判本机离线）；
 * 配对关系、token、共享项、地址簿里的长连接记忆都保留，切回在线即恢复广播并接回链路。
 * 跨重启有效（写在配置里）。返回落地后的值。
 */
export function setOnline(online: boolean): Promise<boolean> {
  return invoke('set_online', { online });
}

// Peer management
export function addPeer(ip: string, port: number): Promise<PeerDevice> {
  return invoke('add_peer', { ip, port });
}

export function removePeer(peerId: string): Promise<void> {
  return invoke('remove_peer', { peerId });
}

/** 忘掉一台**未配对**设备：只清本机记录，不通知对端。已配对的会报错（先解除配对）。 */
export function forgetPeer(peerId: string): Promise<void> {
  return invoke('forget_peer', { peerId });
}

/**
 * 设备备注（F-101）：**只写本机配置**（`config.toml` 的 `deviceRemarks`），不发给对端、
 * 也不改对方的设备名。空串 = 清除。返回真正存下去的值（`null` = 已清除）——超长会被
 * 后端截断，所以界面以后端为准。
 */
export function setDeviceRemark(peerId: string, remark: string): Promise<string | null> {
  return invoke('set_device_remark', { peerId, remark });
}

/** 拉黑一台设备（F-71）：撤销本机凭据、断开链路并从设备表移除，之后其请求一律拒绝。 */
export function blockPeer(peerId: string): Promise<void> {
  return invoke('block_peer', { peerId });
}

/** 解除拉黑（F-71）：从拒绝名单移除；重新发现后仍需重新配对。 */
export function unblockPeer(peerId: string): Promise<void> {
  return invoke('unblock_peer', { peerId });
}

/** 本机已拉黑的设备列表（设置页底部管理入口）。 */
export function listBlockedDevices(): Promise<BlockedPeer[]> {
  return invoke('list_blocked_devices');
}

/** 一键清空本机全部配对凭据（含 BC 里写下的 WebDAV profile），返回清掉的设备数。 */
export function wipeCredentials(): Promise<number> {
  return invoke('wipe_credentials');
}

// Long connection (F-16). Only the user opens it — pairing just establishes the
// 「已配对」 relationship — these two are the manual 断开 / 连接 buttons.

/**
 * 点「连接」：**先问对端一句**（F-16 的同意制）。
 *
 * - `{kind:'asked'}`：请求挂在对方通知里等它点头 —— 成败走 `link://request_result`，
 *   等待中的卡片走 `link://request_sent`；
 * - `{kind:'dialing'}`：本机直接拨号（对端不在网上 / 老版本 / 链路本来就在）。
 */
export function connectPeer(peerId: string): Promise<{ kind: 'asked' | 'dialing' }> {
  return invoke('connect_peer', { peerId });
}

export function disconnectPeer(peerId: string): Promise<void> {
  return invoke('disconnect_peer', { peerId });
}

/** 接收方：接受一条连接请求（通知里的「接受」），返回对方设备名。 */
export function acceptLinkRequest(requestId: string): Promise<string> {
  return invoke('accept_link_request', { requestId });
}

/** 接收方：拒绝一条连接请求。 */
export function rejectLinkRequest(requestId: string): Promise<void> {
  return invoke('reject_link_request', { requestId });
}

/** 发起方：取消自己刚发出去、还没被处理的连接请求（对端那条通知跟着撤掉）。 */
export function cancelLinkRequest(requestId: string): Promise<void> {
  return invoke('cancel_link_request', { requestId });
}

// Clipboard sync (long-connection devices only). State is keyed by peer id;
// absent = 'off'. Contents themselves never touch the webview store.
export type ClipboardSyncPeerState = {
  peerId: string;
  state: 'on' | 'requesting' | 'incoming';
  requestId?: string;
};

export function clipboardSyncSnapshot(): Promise<ClipboardSyncPeerState[]> {
  return invoke('clipboard_sync_snapshot');
}

export function clipboardSyncRequest(peerId: string): Promise<void> {
  return invoke('clipboard_sync_request', { peerId });
}

export function clipboardSyncAccept(requestId: string): Promise<string> {
  return invoke('clipboard_sync_accept', { requestId });
}

export function clipboardSyncReject(requestId: string): Promise<void> {
  return invoke('clipboard_sync_reject', { requestId });
}

export function clipboardSyncCancel(peerId: string): Promise<void> {
  return invoke('clipboard_sync_cancel', { peerId });
}

export function clipboardSyncDisable(peerId: string): Promise<void> {
  return invoke('clipboard_sync_disable', { peerId });
}

// Pairing (F-12)
export function pairStart(peerId: string): Promise<string> {
  return invoke('pair_start', { peerId });
}

export function pairConfirm(peerId: string, code: string): Promise<string> {
  return invoke('pair_confirm', { peerId, code });
}

/** 发起邀请的返回：邀请 id + 这次邀请的 8 位 SAS（两端屏幕应显示同一串）。 */
export type PairInviteStart = { inviteId: string; sas: string };

/**
 * 发起配对邀请（F-12 免配对码）：对端在它自己的通知里点「接收」即可配对，谁都不用输码。
 * 返回邀请 id 与 SAS；对方接受后走 `pair://completed`，拒绝/超时/撤回走 `pair://invite_failed`。
 */
export function pairInvite(peerId: string): Promise<PairInviteStart> {
  return invoke('pair_invite', { peerId });
}

/** 撤回一条还没被处理的配对邀请（对端界面上那条通知跟着撤掉）。 */
export function cancelPairInvite(inviteId: string): Promise<void> {
  return invoke('cancel_pair_invite', { inviteId });
}

/** 接收方：接受一条配对邀请（通知里的「接收」），返回对方设备名。 */
export function acceptPairInvite(inviteId: string): Promise<string> {
  return invoke('accept_pair_invite', { inviteId });
}

/** 接收方：拒绝一条配对邀请。 */
export function rejectPairInvite(inviteId: string): Promise<void> {
  return invoke('reject_pair_invite', { inviteId });
}

// 本机文件浏览（推送选择框 `FilePicker.svelte` 用）：
// 自绘选择框的存在理由见 `src-tauri/src/fs_browse.rs` —— 系统原生选择框不能把
// "选文件"和"选目录"合进同一个对话框，而推送要的正是两者混选。
/** 选择框「常用」：随配置持久化（`config.toml`），重启后还在。默认是空的。 */
export function listPickerFavorites(): Promise<PickerFavorite[]> {
  return invoke('list_picker_favorites');
}

/** 整份写回；返回后端规整过的那份（去重后），界面以后端为准。 */
export function setPickerFavorites(items: PickerFavorite[]): Promise<PickerFavorite[]> {
  return invoke('set_picker_favorites', { items });
}

/** 设备与驱动器（「此电脑」下面那一组）。「常用」默认是空的，全靠右键加。 */
export function fsDrives(): Promise<FsDrive[]> {
  return invoke('fs_drives');
}

/** 列一层目录。失败时 reject 的是整个 `FsError`（按 `kind` 选状态页）。 */
export function fsList(path: string): Promise<FsListing> {
  return invoke('fs_list', { path });
}

/**
 * 一批本机路径的展示元数据（名字 / 是否目录 / 大小）。
 *
 * **只有拖放那条路用**：选择框里挑的项自带这三样（`FsEntry` → `LocalPick`），而 OS 拖放
 * 交给界面的只有路径 —— 会话里那条文件消息要显示"发的什么、多大"，得在这儿现问一次。
 */
export function pathPicks(paths: string[]): Promise<LocalPick[]> {
  return invoke('path_picks', { paths });
}

// Push (F-50 ~ F-54)
/**
 * 推送本机一批文件/目录给**一台或多台**设备；返回整批快照。
 * 一次操作只开一次文件选择框：多选的文件合并成**每台一条**推送（对端只弹一张卡、只同意一次），
 * 各台独立推进 —— 谁成谁败、还差几台，看 `push://batch` 事件推进的那张卡片。
 *
 * `names` = 与 `paths` **逐位对齐**的覆盖名（F-119，空串 = 这一项不改名），可以整个省掉。
 * 它只换"对端落盘用的那个名字"，本机读字节仍走 `paths` —— 「发送应用」就是靠它把设备上那份
 * `/data/app/…/base.apk` 发成 `应用名_versionName(versionCode)_包名.apk`
 * （见 `transfer::manifest_for_named_paths`）。
 *
 * `live` = 这批是实况照片（Live Photo）：原样走文件传输，双端文件消息带 live 标记显示 LIVE。
 *
 * `staticOnly` = 关闭「发送实况照片」时发送 `not_image` 原路径普通文件的静态独占模式：后端
 * 在构建清单后、重启恢复后与实际读出字节前都会按文件头重新确认源仍明确不是图片，图片候选/
 * 封装/空文件/读不到一律整批拒绝（reject），调用方不得回退普通发送。开启实况、LocalSend、
 * 经 `live_prepare_static` 产出的暂存图片、目录或其他普通文件一律 false/不传。
 */
export function pushPaths(
  paths: string[],
  peerIds: string[],
  at?: number,
  names?: string[],
  live?: boolean,
  groupId?: string,
  quote?: ChatQuote | null,
  staticOnly?: boolean,
): Promise<PushBatch> {
  return invoke('push_paths', {
    paths,
    peerIds,
    names: names ?? null,
    at: at ?? null,
    live: live ?? null,
    staticOnly: staticOnly === true,
    groupId: groupId || null,
    quote: quote ?? null,
  });
}

/**
 * 把本机文件/目录**上传到对端的一个共享项目录**。
 *
 * 与 `pushPaths` 共用清单/进度/续传/取消；区别只有落点：接收方把它们写进
 * `<共享项>/<path>/<清单路径>`，而不是下载目录。目标设备必须已配对；对方版本过旧时
 * 会拿到一条明确错误（新路由 404），不会静默落到下载目录。
 *
 * `shareName` 只用于卡片标题，后端不拿它做任何判断。
 */
export function uploadToShare(
  peerId: string,
  shareId: string,
  path: string,
  shareName: string,
  paths: string[],
  names?: string[],
): Promise<PushBatch> {
  return invoke('upload_to_share', {
    peerId,
    shareId,
    path,
    shareName: shareName || null,
    paths,
    names: names ?? null,
  });
}

/**
 * 发送侧那张卡的**初值**：界面挂载时拉一次。
 *
 * `push://batch` 只是"变化"，而重启之后那些**恢复出来的批次**只躺在后端（后端一启动就把
 * 没走完的推送捡回来了，见 `push_job::restore_outbound`）—— 不拉这一次，用户会看到
 * "没传完的推送不见了"，明明对端还在来要块。与 `chat_snapshot` 同一个路数：初值靠拉、变化靠推。
 */
export function pushBatches(): Promise<PushBatch[]> {
  return invoke('push_batches');
}

/**
 * 把剪贴板里的图片字节落成一个**暂存文件**（系统临时目录），返回它的绝对路径。
 *
 * `data` 是 base64（`invoke` 的载荷是 JSON，一张 5 MB 的截图摊成数字数组就是 20 MB 文本）。
 * 会话里发图片走的是推送，而推送只认本机真实路径 —— 这一步就是那中间的一跳。
 */
export function savePastedImage(data: string, ext: string): Promise<string> {
  return invoke('save_pasted_image', { data, ext });
}

/** 一张落盘的图片 → `data:` URL（会话里的缩略图与「看大图」都用它）。 */
export function readImageDataUrl(path: string): Promise<string> {
  return invoke('read_image_data_url', { path });
}

/** 图片缩略图结果：`url` 是小尺寸 data URL；`live` 表示源内容识别为实况照片。 */
export interface ImageThumbResult {
  url: string;
  live: boolean;
}

/**
 * 图片缩略图（列表气泡 / 输入框芯片用）：Live 只提取静态主图并缩小、普通 JPEG/PNG 也缩小，
 * 不再把整份 Live 文件（含视频）base64 进 IPC。`live` 字段供旧版图片消息识别实况。
 */
export async function imageThumbDataUrl(path: string): Promise<ImageThumbResult> {
  const raw = await invoke<unknown>('image_thumb_data_url', { path });
  if (raw && typeof raw === 'object') {
    const obj = raw as { url?: unknown; live?: unknown };
    if (typeof obj.url === 'string' && obj.url) {
      return { url: obj.url, live: obj.live === true };
    }
  }
  throw new Error('invalid image thumbnail');
}

/** 看大图用的显示尺寸预览（最长边 1024，Live 只取静态主图）→ data URL。 */
export function imagePreviewDataUrl(path: string): Promise<string> {
  return invoke('image_preview_data_url', { path });
}

/** `live_probe` 四态结果里的实况容器类型（与 Rust `LiveProbe` 的 camelCase JSON 对齐）。 */
export type LiveSpanKind = 'motionV1' | 'motionV2' | 'mpf' | 'appendedMp4';

/**
 * `live_probe` 的四态结果（后端按内容嗅探，不依赖扩展名）：
 * - `live`：可识别的实况照片容器，走实况分支；
 * - `still`：完整静态图片；
 * - `not_image`：非空且没有图片魔数的普通文件（PDF/ZIP/DOCX/文本等），按普通文件发送；
 * - `unknown`：读不到 / 解析失败 / 无法确认，关闭实况时不得发送原文件。
 */
export type LiveProbe =
  | { state: 'live'; kind: LiveSpanKind }
  | { state: 'still' }
  | { state: 'not_image' }
  | { state: 'unknown'; reason: string };

export type LiveProbeState = LiveProbe['state'];

function normalizeLiveProbe(raw: unknown): LiveProbe {
  if (raw && typeof raw === 'object') {
    const obj = raw as { state?: unknown; kind?: unknown; reason?: unknown };
    if (obj.state === 'live') {
      const kind = obj.kind;
      if (kind === 'motionV1' || kind === 'motionV2' || kind === 'mpf' || kind === 'appendedMp4') {
        return { state: 'live', kind };
      }
      return { state: 'unknown', reason: 'invalid_live_kind' };
    }
    if (obj.state === 'still') return { state: 'still' };
    if (obj.state === 'not_image') return { state: 'not_image' };
    if (obj.state === 'unknown') {
      return {
        state: 'unknown',
        reason: typeof obj.reason === 'string' && obj.reason ? obj.reason : 'unknown',
      };
    }
  }
  return { state: 'unknown', reason: 'invalid_probe_result' };
}

/**
 * 批量四态探测本机文件（实况 / 普通静态图 / 非图片文件 / 无法确认），返回与 `paths` 逐位对齐的数组。
 *
 * 探测命令整体 reject、返回数组短于 `paths`、某位置缺项或 `state`/`kind` 非法时，对应项
 * 一律收敛为 `{ state: 'unknown', reason }`（永不 reject），调用方据此统一执行四态发送规则。
 */
export async function liveProbe(paths: string[]): Promise<LiveProbe[]> {
  if (paths.length === 0) return [];
  try {
    const raw = await invoke<unknown>('live_probe', { paths });
    const list = Array.isArray(raw) ? raw : [];
    return paths.map((_, i) => normalizeLiveProbe(list[i]));
  } catch (e) {
    const reason =
      e instanceof Error && e.message.trim()
        ? e.message.trim()
        : typeof e === 'string' && e.trim()
          ? e.trim()
          : 'probe_failed';
    return paths.map(() => ({ state: 'unknown', reason }));
  }
}

/** `live_materialize_paired` 的结果：已合成并落盘的标准单文件实况暂存副本。 */
export interface LivePaired {
  path: string;
  size: number;
}

/**
 * vivo 双文件实况（JPG + 同目录同 stem `.mp4`，尾部 livephoto ID 配对）→ 合成标准单文件
 * JPEG+MP4 暂存副本。只有后端确认配对且校验通过才返回 `{ path, size }`；普通图片、单文件
 * 实况、缺兄弟 MP4、ID 不一致、损坏、命令 reject 或任何异常一律 `null`（不抛错，不打断插入）。
 */
export async function liveMaterializePaired(path: string): Promise<LivePaired | null> {
  try {
    const raw = await invoke<unknown>('live_materialize_paired', { path });
    if (raw && typeof raw === 'object') {
      const obj = raw as { path?: unknown; size?: unknown };
      if (typeof obj.path === 'string' && obj.path && obj.path !== path) {
        return {
          path: obj.path,
          size: typeof obj.size === 'number' && obj.size > 0 ? obj.size : 0,
        };
      }
    }
  } catch {
    /* 配对失败按原有路径/探测结果处理 */
  }
  return null;
}

/**
 * 关闭「发送实况照片」时原子准备将发送的静态文件：后端一次读取并锁定字节，返回**独立暂存文件**
 * 的路径、字节数与源是否 Live。`unknown` / `not_image` / 读不到 / 写盘失败 / 扩展 XMP 等
 * 一律 reject，绝不返回原路径。
 */
export interface LivePreparedStatic {
  path: string;
  size: number;
  sourceLive: boolean;
}
export function livePrepareStatic(path: string): Promise<LivePreparedStatic> {
  return invoke('live_prepare_static', { path });
}

/**
 * 实况照片追加的 MP4 → `data:video/mp4;base64,...`（只取真实 MP4 段，不含厂商尾部）。
 * 不是实况 / 解析失败 / 视频超过上限时 invoke 以可读文案拒绝。
 */
export function liveVideoDataUrl(path: string): Promise<string> {
  return invoke('live_video_data_url', { path });
}

/**
 * 实况照片的静态主图 → `data:image/jpeg;base64,...`（保留 EXIF，去掉追加与动态元数据）。
 * 不受整文件 12MB 预览上限限制，只受提取后主图的上限约束。
 */
export function liveStillDataUrl(path: string): Promise<string> {
  return invoke('live_still_data_url', { path });
}

// ── 表情包：本机收藏 + 联想数据源 ────────────────────────────────────────

/** 收藏列表（按最近使用倒序）。 */
export function stickerList(): Promise<StickerItem[]> {
  return invoke('sticker_list');
}

/** 写入一份前端 canvas 压缩后的收藏（原图 + 128px 缩略图）。 */
export function stickerAdd(item: StickerAddInput): Promise<StickerItem> {
  return invoke('sticker_add', { ...item });
}

/** 删除收藏（只删本机文件与索引，不影响已发送的消息）。 */
export function stickerRemove(ids: string[]): Promise<void> {
  return invoke('sticker_remove', { ids });
}

/** 发送/使用后刷新「最近使用」排序。 */
export function stickerTouch(id: string): Promise<void> {
  return invoke('sticker_touch', { id });
}

/** 同步 ChineseBQB 索引（默认 7 天内直接用缓存；force = 强制重下）。 */
export function stickerBqbSync(force = false): Promise<StickerSync> {
  return invoke('sticker_bqb_sync', { force });
}

/** 本地 ChineseBQB 查询：不联网，先展示它，不等斗图啦。 */
export function stickerSearchLocal(query: string, limit = 8): Promise<StickerSearch> {
  return invoke('sticker_search_local', { query, limit });
}

/** 联网补足：只查斗图啦 HTML 搜索；本地结果已经展示后再调。 */
export function stickerSearchRemote(query: string, limit = 8): Promise<StickerSearch> {
  return invoke('sticker_search_remote', { query, limit });
}


/** 下载远程表情到临时文件（前端随后读出来压缩/发送）。 */
export function stickerFetch(source: string, url: string): Promise<StickerFetch> {
  return invoke('sticker_fetch', { source, url });
}

/**
 * 把一个**别的应用给的图片 URI**（安卓 `content://` / `file://`）交给原生那一跳拷成暂存文件，
 * 返回拷好的路径与字节数（见 `src-tauri/src/mobile.rs` 与 `PasteImagePlugin.kt`）。
 *
 * 这条路只在与输入法的剪贴板打交道时用得上：它把图插进输入框时给的是 URI，不是字节。
 * `size` 由原生那一趟量出来 —— 界面那条文件气泡要显示"多大"。
 */
export function resolveImageUri(uri: string): Promise<{ path: string; size: number }> {
  return invoke('resolve_image_uri', { uri });
}

/**
 * 安卓：开一次**系统选择器**（会话里那颗「＋」），把选中的几项拷成应用缓存里的暂存文件。
 *
 * `kind = 'image'` 走系统的照片选择器（Android 13 起；老系统退回「文件」应用），`'file'` 走
 * 通用的文件选择器，两条都**不要任何存储权限** —— 系统把选中那几个 URI 的读授权随结果一起给。
 * `'folder'` 走系统的**目录选择器**（`ACTION_OPEN_DOCUMENT_TREE`），原生把整棵树递归拷进缓存、
 * 保留目录结构，回来的是**一项** `isDir`（系统不支持目录多选）；`skipped` 是读不到而跳过的
 * 子项数，界面必须提示一声。
 *
 * 返回的 `path` 已经是本机真实路径（原生拷过一道），可以直接进 `pushPaths` / 图片消息。
 *
 * **用户取消回空数组**（不是异常）：界面据此什么都不做。
 */
export function pickFiles(kind: 'image' | 'file' | 'folder'): Promise<PickedFile[]> {
  return invoke('pick_files', { kind });
}

/**
 * 安卓：取出系统分享（相册图片 / 文件管理器文件）送进来的 URI 并原样拷成应用缓存里的暂存文件。
 *
 * 由 `MainActivity` 的 `window.__orbdropShare` 通知后调用（见 `MobileApp.svelte` / `store.receiveSharedFiles`）。
 * 返回形状与 `pickFiles` 相同：`path` 已是本机真实路径，字节直拷未压缩（相册原图保留原样）。
 * 没有待处理的分享时回空数组。
 */
export function takeSharedFiles(): Promise<PickedFile[]> {
  return invoke('take_shared_files');
}

/**
 * 安卓：底板打开 / 关闭时切换**窗口底色**（最上面状态栏露出来的那一层）。
 *
 * WebView 按系统栏 inset 缩过边，页面里的 `.scrim` 只能盖到 WebView 边界，盖不到状态栏；
 * 那一条露出来的是窗口底色。`open = true` 换成 `.scrim` 叠在页面底色上的等效不透明色，
 * `false` 换回应用底色 —— 见 `sheet_scrim` 与 `SheetScrimPlugin`。
 *
 * 导航栏在部分 ROM 上是系统自己画的，不跟这一层走。只有移动端有这条命令；失败只是
 * "状态栏没跟着暗"，调用方静默即可。
 */
export function setSheetScrim(open: boolean): Promise<void> {
  return invoke('set_sheet_scrim', { open });
}

/**
 * 安卓：列出设备上**有桌面图标**的应用（F-119，会话里那颗「＋」的「应用」那一项）。
 *
 * 每一项带着自己的 `base.apk` 路径与**后端拼好并净化过的落盘名**（`fileName`）—— 这份列表
 * 就是"发送应用"的全部输入，界面不自己拼名字（净化判据在后端，与接收侧落盘那道闸门同一份）。
 *
 * 读别人的 APK 不需要 root、不需要任何权限（SELinux 对 apk 文件是放行的）；但要在清单里声明
 * `<queries>`（MAIN + LAUNCHER）—— 少了它这张表是空的，见 `AndroidManifest.xml`。
 */
export function listInstalledApps(): Promise<InstalledApp[]> {
  return invoke('list_installed_apps');
}

/**
 * 安卓：取**一个**应用的图标（`data:image/png;base64,…`，F-119）。
 *
 * 与列表分开、按行按需取：一百多个图标一起画完再一起回来会把"打开这张表"变成一次等待，而图标
 * 是看得见才需要的东西（表先出来、图标随后补上）。缓存与节流在 `src/mobile/appIcons.ts`；
 * 失败（正在卸载、图标坏了）会 reject，那一行退回首字母。
 */
export function appIcon(packageName: string): Promise<string> {
  return invoke('app_icon', { packageName });
}

/** 发送方取消一整批推送（各台各撤一条）。 */
export function cancelPushBatch(batchId: string): Promise<void> {
  return invoke('cancel_push_batch', { batchId });
}

/**
 * 接收方点「同意接收」：起下载任务。
 *
 * `root` = 这次的落盘根目录（设置里「每次选择位置」时，界面先弹目录选择框再带上来）；
 * 不带就用设置里的下载目录。**已配对且长连接在线（或开着「自动接收」）那条免同意的路
 * 不问**，也就恒不带它。
 *
 * 上传到共享项不走这条命令：`/push/upload/invite` 在接收侧自动收下（同名覆盖）。
 */
export function acceptPush(inviteId: string, root?: string): Promise<void> {
  return invoke('accept_push', {
    inviteId,
    root: root ?? null,
  });
}

export function rejectPush(inviteId: string): Promise<void> {
  return invoke('reject_push', { inviteId });
}

export function cancelPush(inviteId: string): Promise<void> {
  return invoke('cancel_push', { inviteId });
}

export function cancelReceive(inviteId: string): Promise<void> {
  return invoke('cancel_receive', { inviteId });
}

/**
 * 暂停 / 继续一次**会话里正在接收**的推送（界面上那条文件气泡右侧的圆环）。
 *
 * 与 `setBrowseDownloadPaused` 同一个闸门：暂停只让接收在下一块之前停住，已收字节与
 * `.orbdrop-part` 都留着。`false` = 那条接收已经收尾（完成 / 失败 / 取消），界面据此退回。
 */
export function setPushReceivePaused(inviteId: string, paused: boolean): Promise<boolean> {
  return invoke('set_push_receive_paused', { inviteId, paused });
}

// 会话（聊天）：文本消息走长连接（后端 `chat.rs` / `WsEvent::ChatText` + `ChatRead`），
// 会话记录落在 `chat.dat` 里。命令一律返回**整份会话状态** —— 界面不做增量演算。
/** 整份会话状态（面板打开时拉一次，之后由 `chat://changed` 事件推进）。 */
export function chatSnapshot(): Promise<ChatSnapshot> {
  return invoke('chat_snapshot');
}

/**
 * 发一条文本消息给一台或多台设备（多台 = 界面上的「群发」框；每台一份副本、同一个消息 id）。
 *
 * 除了整份快照还带回这条消息的 `id`：界面据此**逐台读状态**（谁送到了、谁没送到），
 * 不用去猜"哪条是刚发出去的"。
 */
export function chatSend(
  peerIds: string[],
  text: string,
  batchId?: string | null,
  at?: number,
  quote?: ChatQuote | null,
): Promise<{ id: string; batchId: string | null; snapshot: ChatSnapshot }> {
  return invoke('chat_send', {
    peerIds,
    text,
    batchId: batchId ?? null,
    at: at ?? null,
    quote: quote ?? null,
  });
}

/**
 * 「这批设备」用哪份群发名单：点名了 `id` 就用它（并把成员更新成这次选的这几台），
 * 没点名就按成员集合复用一份、都没有再新建（名字留空，随后由 `chatBatchRename` 命名）。
 *
 * 两条路都走它：新建群发（不点名 → 复用/新建）与「编辑收件人」（点名 → 成员当场落定，
 * 不用等到下次发送）。
 */
export function chatBatchEnsure(members: string[], id?: string | null): Promise<{ id: string; snapshot: ChatSnapshot }> {
  return invoke('chat_batch_ensure', { members, id: id ?? null });
}

/** 改群发的名字（列表里右键「修改名字」）；名字留空 = 界面退回「群发 · N 台」。 */
export function chatBatchRename(id: string, name: string): Promise<ChatSnapshot> {
  return invoke('chat_batch_rename', { id, name });
}

/** 删掉一份群发名单（消息一条不动，它们本来就在各台设备的会话里）。 */
export function chatBatchDelete(id: string): Promise<ChatSnapshot> {
  return invoke('chat_batch_delete', { id });
}

/** 界面读过这些设备的会话：推进本地已读水位，并给对端回一条已读回执。 */
export function chatMarkRead(peerIds: string[]): Promise<ChatSnapshot> {
  return invoke('chat_mark_read', { peerIds });
}

/** 清空与一台设备的聊天记录（会话菜单里的「清空聊天记录」）。 */
export function chatClear(peerId: string): Promise<ChatSnapshot> {
  return invoke('chat_clear', { peerId });
}

/**
 * 导出一个会话的本地聊天记录（JSON / HTML，不含图片与文件本体）。
 *
 * `path` = 保存对话框选定的目标（桌面端）；空/null = 后端写到应用临时导出区，移动端随后
 * 交给 `saveFileToPhone` 复制进系统共享存储。`format` 由扩展名或保存框过滤器决定。
 */
export function chatExport(
  mode: 'direct' | 'broadcast' | 'group',
  id: string,
  path: string | null,
  format: 'json' | 'html',
  lang: string,
): Promise<ChatExportResult> {
  return invoke('chat_export', { mode, id, path, format, lang });
}

/**
 * 把一台设备的**文件消息记录**整份落盘（会话里那条文件气泡的唯一持久物）。
 *
 * **不是每条进度都写**：传输中的进度每 200ms 一跳，那是内存里的事；界面只在"能定下来"的
 * 时刻（刚发出 / 刚收到 / 接受或拒绝 / 收完或失败 / 整批走完）写一次 —— 见 `stores/chat`。
 */
export function chatFilesSet(peerId: string, files: ChatFileMsg[]): Promise<ChatSnapshot> {
  return invoke('chat_files_set', { peerId, files });
}

/**
 * 发一张**图片消息**给一台或多台设备（输入框里粘一张图就是走这一条）。
 *
 * `path` 是本机那份**暂存**图片（粘贴那一刻就落下的）；后端把字节读进来、落成会话内容
 * （`<数据目录>/chat-vault/blobs/`）再发出去。**图片是消息内容，不是推送文件**：对端直接就能看，
 * 没有"接收 / 同意"那一步 —— 所以它不走 `pushPaths`。
 *
 * 超过上限（`blobs::MAX_IMAGE_BYTES`，8 MB）会当场 reject，**不会**偷偷改走推送。
 */
export function chatSendImage(
  peerIds: string[],
  path: string,
  name: string,
  at?: number,
  batchId?: string | null,
  quote?: ChatQuote | null,
): Promise<{ id: string; batchId: string | null; snapshot: ChatSnapshot }> {
  return invoke('chat_send_image', {
    peerIds,
    path,
    name,
    at: at ?? null,
    batchId: batchId ?? null,
    quote: quote ?? null,
  });
}

/**
 * 发一条 LocalSend 文本消息（**只走 LocalSend 协议**）。
 *
 * 与 `chatSend` 分开：LocalSend 没有长连接/离线队列/已读回执，后端也不把这条写进
 * OrbDrop 的 `messages`。命令先把消息以 `sending` 记进 LocalSend 子列表并返回快照，
 * 后台完成 `prepare-upload` 后再推 `chat://changed` 落终态。
 */
export function localsendSendText(
  peerId: string,
  text: string,
  at?: number,
): Promise<{ id: string; batchId: string | null; snapshot: ChatSnapshot }> {
  return invoke('localsend_send_text', { peerId, text, at: at ?? null });
}

/**
 * 发一张 LocalSend **图片消息**：会话里是图片气泡 + 发送状态，线上走 LocalSend 文件传输。
 * 不经过 `push_paths`，所以没有批次卡、没有停止按钮。
 */
export function localsendSendImage(
  peerId: string,
  path: string,
  name: string,
  at?: number,
): Promise<{ id: string; batchId: string | null; snapshot: ChatSnapshot }> {
  return invoke('localsend_send_image', { peerId, path, name, at: at ?? null });
}

// 共享群聊：一份"所有人的同一个"消息流（与群发相反 —— 群消息不镜像进各台的 1:1）。
// 与上面几条同一个路数：命令一律返回**整份会话状态**，界面拿来就换。
/**
 * 建一个群。`members` 是**除本机以外**的成员（名册里本机那一条由后端补）。
 * 返回新群 id 与整份状态（界面据此直接打开这条群聊）。
 */
export function groupCreate(members: string[], name: string): Promise<{ id: string; snapshot: ChatSnapshot }> {
  return invoke('group_create', { members, name });
}

/** 改群的名册与群名（名册走 LWW，`rev` 递增）。 */
export function groupEdit(id: string, members: string[], name: string): Promise<ChatSnapshot> {
  return invoke('group_edit', { id, members, name });
}

/** 往群里发一条文本；返回的 `id` 是**这条消息**的 id（不是群的）。 */
export function groupSend(
  id: string,
  text: string,
  at?: number,
  quote?: ChatQuote | null,
): Promise<{ id: string; snapshot: ChatSnapshot }> {
  return invoke('group_send', { id, text, at: at ?? null, quote: quote ?? null });
}

/** 本机读到哪儿了：推进群里的已读水位（未读清零）。 */
export function groupMarkRead(id: string): Promise<ChatSnapshot> {
  return invoke('group_mark_read', { id });
}

/**
 * 补拉一个群：把本机**已知缺**的那几条（`seq` 的洞 + `since_at` 之后的缺口）向成员要回来，
 * 一次最多 200 条、多轮（后端 `GroupSyncAsk` / `GroupSyncPost`）。返回的还是整份快照。
 *
 * 尽力而为：够不着的成员就是够不着（它不在线），要点回来的也可能只到一部分 —— 所以调用方
 * **失败静默**，缺口本身由 `ChatGroup.missing` 如实报给用户。
 */
export function groupSync(id: string): Promise<ChatSnapshot> {
  return invoke('group_sync', { id });
}

/**
 * 在群里发一张**图片消息**（与 `groupSend` 同一个口径，内容换成那张图）。
 *
 * **图片是消息内容，不是文件**：群里的成员直接就能看，没有"接收 / 同意"那一步。
 * 超过上限（`blobs::MAX_IMAGE_BYTES`，8 MB）会当场 reject。
 */
export function groupSendImage(
  id: string,
  path: string,
  name: string,
  at?: number,
  quote?: ChatQuote | null,
): Promise<{ id: string; snapshot: ChatSnapshot }> {
  return invoke('group_send_image', {
    id,
    path,
    name,
    at: at ?? null,
    quote: quote ?? null,
  });
}

/** 接受一条群邀请 —— 从这一刻起它才算群（进会话列表，不再只是那张邀请卡）。 */
export function groupJoin(id: string): Promise<ChatSnapshot> {
  return invoke('group_join', { id });
}

/** 拒绝一条群邀请（本地记下"拒绝过"，同一份邀请不会再弹）。 */
export function groupDismiss(id: string): Promise<ChatSnapshot> {
  return invoke('group_dismiss', { id });
}

/** 退出一个群：名册里去掉本机并把"没有本机了"的名册广播给其他成员；**本机这份记录一并删掉**
 *  （后端 `GroupStore::leave` 会把本地的群、会话、读位都清干净；被对方移出才是"留在盘上"）。 */
export function groupLeave(id: string): Promise<ChatSnapshot> {
  return invoke('group_leave', { id });
}

/**
 * 清空一个群的本地聊天记录（**不退群**）：名册/成员关系保留，之后的新消息照常收。
 * 其他成员不受影响；补拉也不会把清掉的历史拉回来。
 */
export function groupClearHistory(id: string): Promise<ChatSnapshot> {
  return invoke('group_clear_history', { id });
}

// BeyondCompare（本机 / 长连接设备的共享项）。**左侧槽只有一处存储**：BC 自己的
// `SavedFileLeft`/`SavedFolderLeft` 注册表值 —— 资源管理器右键那套「选择左侧 / 对比」用的就是
// 它，所以这三个命令读写的是同一处：谁放左侧谁覆盖它（两个值名都写，见 `bc.rs::write_slot`）。
// 都返回最新 BcStatus，只有「与左侧比对」返回 null（启动失败时 reject，错误为字符串）。
//
// `slotFor`：右键菜单里那一项是文件还是文件夹 —— BC 按类型取槽，我们也按类型取，
// 好让菜单里那行与真正要比的那一档一致（不传 = 没有上下文，文件夹槽优先）。
export function bcStatus(slotFor?: 'file' | 'folder'): Promise<BcStatus> {
  return invoke('bc_status', { slotFor: slotFor ?? null });
}

/** 放入左侧槽（覆盖原有的那一项；两个值名都写）。 */
export function bcSetLeft(target: BcTarget): Promise<BcStatus> {
  return invoke('bc_set_left', { target });
}

export function bcCompareWithLeft(target: BcTarget): Promise<null> {
  return invoke('bc_compare_with_left', { target });
}

export function bcCompare(a: BcTarget, b: BcTarget): Promise<null> {
  return invoke('bc_compare', { a, b });
}

// Download
/** 三条都返回落盘路径；**「每次选择位置」下用户在保存框里取消时返回 `null`** —— 不落盘，
 *  调用方当"什么都没发生"（别弹失败提示，也别打开不存在的路径）。 */
export function downloadFile(shareId: string, pathInShare: string): Promise<string | null> {
  return invoke('download_file', { shareId, pathInShare });
}

export function downloadFromPeer(peerId: string, shareId: string, pathInShare: string, fileName?: string): Promise<string | null> {
  return invoke('download_from_peer', { peerId, shareId, pathInShare, fileName: fileName ?? null });
}

/**
 * 打开对端的一项：返回本机可交给系统默认程序的真实路径。
 *
 * Windows 是 CFAPI 占位符（起开零字节、按需水合），macOS 先整份暂存，Android 暂存到镜像根的
 * 缓存槽（同一项复用）。打开的是本地副本；保存后由后台自动写回（`mirror::auto`），
 * 只有自动写回因冲突停住时才需要右键「强制写回」（`writebackPeerFile(..., true)`）。
 */
export function openPeerFile(
  peerId: string,
  shareId: string,
  pathInShare: string,
  name?: string,
  isDir?: boolean,
): Promise<string> {
  return invoke('open_peer_file', {
    peerId,
    shareId,
    pathInShare,
    name: name ?? null,
    isDir: isDir ?? null,
  });
}

/**
 * 对端一项在**本机**的工作副本所在文件夹（右键「打开所在文件夹」）。
 *
 * 已经登记过的工作副本直接返回它所在目录；没有登记时才触发一次 place（Windows CFAPI
 * 占位符几乎零成本，macOS/Android 暂存整份）。调用方拿到路径后再交给系统打开。
 */
export function openPeerFolder(
  peerId: string,
  shareId: string,
  pathInShare: string,
  name?: string,
): Promise<string> {
  return invoke('open_peer_folder', {
    peerId,
    shareId,
    pathInShare,
    name: name ?? null,
  });
}

/**
 * 手动写回（右键只剩「强制写回」这一档）。正常保存由后台自动写回负责，不需要调用。
 *
 * 后端用打开时登记的副本与对端元数据做冲突判断：对端在打开后变过、副本已被回收、或
 * 是单文件共享项/接收侧落不了盘的文件名都会拒绝。`force = true` 跳过冲突核对（仍拒绝目录），
 * 对应用户明确点的「强制写回」。只支持文件，不支持目录。
 */
export function writebackPeerFile(
  peerId: string,
  shareId: string,
  pathInShare: string,
  shareName?: string,
  force = false,
): Promise<void> {
  return invoke('writeback_peer_file', {
    peerId,
    shareId,
    pathInShare,
    shareName: shareName ?? null,
    force,
  });
}

/** 读取共享项回收站（只在本机；`shareId` / `relPath` 可选过滤）。 */
export function listShareTrash(shareId?: string | null, relPath?: string | null): Promise<ShareTrashList> {
  return invoke<ShareTrashList>('share_trash_list', {
    shareId: shareId ?? null,
    relPath: relPath ?? null,
  });
}

/** 本机删除前的回收站探测：大小、是否放得下、是否会留快照。 */
export function probeShareTrash(shareId: string, pathInShare: string): Promise<ShareTrashProbe> {
  return invoke<ShareTrashProbe>('share_trash_probe', {
    shareId,
    pathInShare,
  });
}

/** 恢复一条回收站快照到原位置；原位置冲突时返回 `{status:'conflict'}`，确认后带 `overwrite=true` 重试。 */
export function restoreShareTrash(id: string, overwrite = false): Promise<ShareTrashRestoreOutcome> {
  return invoke<ShareTrashRestoreOutcome>('share_trash_restore', {
    id,
    overwrite,
  });
}

/** 删除回收站里的一条快照。 */
export function deleteShareTrash(id: string): Promise<void> {
  return invoke('share_trash_delete', { id });
}

/** 清空回收站（不传 shareId 清全部；传则只清该共享项）。 */
export function clearShareTrash(shareId?: string | null): Promise<number> {
  return invoke('share_trash_clear', { shareId: shareId ?? null });
}

/** 「另存为」：把快照内容复制到目标路径（文件给完整文件路径；目录给目标父目录），保留条目。 */
export function exportShareTrash(id: string, dest: string): Promise<string> {
  return invoke('share_trash_export', { id, dest });
}

/** 移动端「另存到手机」：把目录快照打包成数据目录下的 ZIP，返回该 ZIP 路径。 */
export function exportShareTrashZip(id: string): Promise<string> {
  return invoke('share_trash_export_zip', { id });
}

/** 读取共享项更新记录。`peerId = null` 读本机共享项；否则向共享项设备查询。 */
export function shareUpdateHistory(
  peerId: string | null,
  shareId: string,
  pathInShare: string,
  isDir: boolean,
  limit = 200,
): Promise<ShareUpdateEntry[]> {
  return invoke('share_update_history', {
    peerId,
    shareId,
    pathInShare,
    isDir,
    limit,
  });
}

/**
 * 删除对端共享项里的一个**文件或目录**（设备页右键「删除文件 / 删除文件夹」）。
 *
 * 走对端带 token 的 `DELETE /entry`，由共享项设备执行并记入它的更新记录；对端接受文件与
 * 目录（目录递归删除），共享项根会被拒绝。成功后本机摘掉这一项及其目录下的工作副本登记，
 * 避免自动写回把已删除的文件又传回去。
 */
export function deletePeerEntry(
  peerId: string,
  shareId: string,
  pathInShare: string,
): Promise<void> {
  return invoke('delete_peer_entry', { peerId, shareId, pathInShare });
}

/** 暂停 / 继续一次对端浏览下载；`false` = 那条下载已经结束。 */
export function setBrowseDownloadPaused(
  peerId: string,
  shareId: string,
  pathInShare: string,
  paused: boolean,
): Promise<boolean> {
  return invoke('set_browse_download_paused', { peerId, shareId, pathInShare, paused });
}

export function downloadAndOpen(shareId: string, pathInShare: string): Promise<string | null> {
  return invoke('download_and_open', { shareId, pathInShare });
}

/** 用系统默认方式打开一个路径：目录就落在文件管理器里（收完推送那条通知的「打开目录」）。
 *  路径不在了会 reject —— 调用方据此把通知留住。
 *
 *  `name` 是界面上的显示名：会话图片在盘上是封装过的 `chat-vault/blobs/<id>.bin`，后端会先
 *  解封装、按真实扩展名与这个名字落一份缓存副本再交给系统；不传的话系统看到的就是一个
 *  打不开的 `.bin`。 */
export function openPath(path: string, name?: string): Promise<void> {
  return invoke('open_path', { path, name: name ?? null });
}

/**
 * 把一段文字写进系统剪贴板（**移动端**：后端 `clipboard::copy_text`，只在安卓构建里注册）。
 *
 * 为什么不用 `navigator.clipboard`：Android WebView 里这条 Web API 永远拒绝写入 ——
 * `NotAllowedError: Write permission denied.`（`clipboard-write` 权限在 WebView 里没有实现，
 * `onPermissionRequest` 也不会被调用，Chromium issue 40205793）。掉到原生 `ClipboardManager`
 * 上不需要任何安卓权限：Android 10 起限制的是**读**，写一直对前台应用开放。
 *
 * **桌面端不要调它**（那边没有这条命令）：桌面上的 `navigator.clipboard` 是通的。
 */
export function copyText(text: string): Promise<void> {
  return invoke('copy_text', { text });
}

// 收件索引（桌面/移动共用）：只列 OrbDrop 实际收下的顶层项，不是下载目录镜像。
/** 列收件索引：只返回顶层文件/目录，子文件在展开时实时读盘。 */
export function listInbox(): Promise<InboxEntry[]> {
  return invoke('list_inbox');
}

/** 移动端收件树：列某个收件子文件夹的一层子项。 */
export function listInboxChildren(path: string): Promise<InboxChild[]> {
  return invoke('list_inbox_children', { path });
}

/** 删掉收件目录里的一项文件或文件夹（后端会挡住下载目录之外的路径与根目录本身）。 */
export function deleteInboxEntry(path: string): Promise<void> {
  return invoke('delete_inbox_entry', { path });
}

// 安卓作为共享方（移动端专属）：按需申请「所有文件访问」，从共享存储里选真实路径。
// 选完的路径仍交给跨端共享命令（`addShare` 等），桌面端看到的是同一套 `/shares`。

/** 「所有文件访问」是否可用 / 已授予（Android 11 以下 `supported=false`）。 */
export function androidShareState(): Promise<AndroidShareState> {
  return invoke('android_share_state');
}

/** 打开系统的「所有文件访问」页；授权结果由界面在回前台时重读 `androidShareState`。 */
export function requestAndroidShareAccess(): Promise<void> {
  return invoke('android_share_request');
}

/** 共享存储的根（内部存储 / SD 卡…）。 */
export function androidShareRoots(): Promise<AndroidShareRoot[]> {
  return invoke('android_share_roots');
}

/** 列一层共享存储目录（原生侧会再校验路径必须落在某个存储根下）。 */
export function androidShareList(path: string): Promise<AndroidShareListing> {
  return invoke('android_share_list', { path });
}

/**
 * 把一份应用私有目录里的文件**复制**进系统共享存储 —— 图片/视频进相册
 * （`Pictures|Movies/OrbDrop`），音频进音乐，其余进「下载」（`Download/OrbDrop`）。
 *
 * 为什么需要它：私有目录（`/data/user/0/<包名>/…`）只有本应用看得到，相册搜不到、别的应用
 * "挑一张图 / 挑一个文件"时也挑不到。`openPath` 只解决"用别的应用打开这一份"。
 * 复制出来的那一份是独立的：删收件里的原件不影响它。
 *
 * `name` 是**界面上的显示名**（收件项的文件名 / 会话里那张图的名字）。会话图片在盘上是
 * 封装过的 `chat-vault/blobs/<消息 id>.bin`，后端会先解封装，再用这个名字落进相册。
 */
export function saveFileToPhone(path: string, name?: string): Promise<SavedFile> {
  return invoke('save_file_to_phone', { path, name: name ?? null });
}

// 「让应用在后台活着」所需的系统那一层（F-87）：全是"读回状态 + 跳系统页"，只有安卓有实体
// （后端那两条命令只在移动端构建里注册，见 `src-tauri/src/system_settings.rs`）。

/** 电池优化白名单在不在 —— 这一层里**唯一能读到**的状态。 */
export function keepAliveState(): Promise<KeepAliveState> {
  return invoke('keepalive_state');
}

/** 弹系统的"允许后台运行"对话框（ROM 不认那条 action 时退到白名单列表页）。 */
export function requestIgnoreBatteryOptimizations(): Promise<void> {
  return invoke('request_ignore_battery_optimizations');
}

/** 跳到 ROM 的「自启动 / 后台活动」页；返回实际打开的是哪一页（各家把那几个开关放在同一页上）。 */
export function openAutoStartSettings(): Promise<OpenedPage> {
  return invoke('open_autostart_settings');
}

/**
 * 跳到 ROM 的「后台耗电管理」页（「允许后台运行 / 允许后台高耗电」通常在那里）。
 *
 * 它和自启动、电池优化白名单都不是一回事：部分厂商 ROM 会在熄屏后把前台服务进程冻住，
 * 只开前两项挡不住（真机证据见 `docs/p1-implementation.md` §22）。
 */
export function openBackgroundPowerSettings(): Promise<OpenedPage> {
  return invoke('open_background_power_settings');
}

/** 是否启用后台常驻前台服务（「后台保持在线」开关；落盘在 Config，跨重启有效）。 */
export function keepAliveEnabled(): Promise<boolean> {
  return invoke('keepalive_enabled');
}

/** 开关「后台保持在线」：落盘并让 Android 立即启动/停止前台服务。返回落盘后的值。 */
export function setKeepAliveEnabled(enabled: boolean): Promise<boolean> {
  return invoke('set_keepalive_enabled', { enabled });
}

/** 首次引导给他看过了没有（写在配置文件里，跨重启有效；重装会清掉、于是重新问一次）。 */
export function keepaliveGuided(): Promise<boolean> {
  return invoke('keepalive_guided');
}

/** 记一笔"引导已经给他看过"。 */
export function markKeepaliveGuided(): Promise<boolean> {
  return invoke('mark_keepalive_guided');
}

/** 通知这一层的真实状态：总开关 + 「消息通知」渠道的重要性（`-1` = 渠道还没建）。 */
export function notificationState(): Promise<NotifyState> {
  return invoke('notification_state');
}

/** 跳本应用的通知设置页（部分厂商 ROM 的「静默通知 / 横幅」开关就在这页上）。 */
export function openNotificationSettings(): Promise<void> {
  return invoke('open_notification_settings');
}

/** 跳「消息通知」那一条渠道自己的设置页（横幅、铃声、锁屏）。 */
export function openMessageChannelSettings(): Promise<void> {
  return invoke('open_message_channel_settings');
}

// 拖拽下载（F-46）：把树里的任意文件/目录拖到资源管理器里，落在拖到的那个目录。
// 分两步是因为对端项要先下到暂存目录：prepare 登记并开始下，start 等备好后起拖。
export function prepareDragOut(src: DragOutSource): Promise<DragTicket> {
  // 共享项旧调用省略 `kind`：显式落到后端既有字段（后端也兼容缺省 kind）。
  const req =
    src.kind === 'chatFile'
      ? { kind: 'chatFile', path: src.path, name: src.name, isDir: src.isDir }
      : src.kind === 'chatImage'
        ? { kind: 'chatImage', path: src.path, name: src.name }
        : {
            kind: 'share',
            peerId: src.peerId ?? null,
            shareId: src.shareId,
            path: src.path,
            name: src.name,
            isDir: src.isDir,
          };
  return invoke('prepare_drag_out', { req });
}

export function startDragOut(ticket: string): Promise<void> {
  return invoke('start_drag_out', { ticket });
}

// 悬浮球窗口几何（展开方向 / 夹取）
export function orbScreenMetrics(): Promise<ScreenMetrics> {
  return invoke('orb_screen_metrics');
}

/**
 * 把悬浮球窗口叫到前台并聚焦（见 `orb_window::raise`）。
 *
 * 全局热键/托盘落到一条会话时显式叫一次：窗口可见并不意味着它在前台 —— 用户正在别的
 * 程序里时，面板展开了、键盘焦点却还在原来那个程序（后端热键那条路只在窗口被藏起来/
 * 最小化时才叫回窗口）。
 */
export function orbFocus(): Promise<void> {
  return invoke('orb_focus');
}

/** 纯托盘模式：把主窗口隐藏到系统托盘（看门狗不会把它误叫回来）。 */
export function hideToTray(): Promise<void> {
  return invoke('hide_to_tray');
}

export function orbSetRect(rect: ScreenRect): Promise<void> {
  return invoke('orb_set_rect', { x: rect.x, y: rect.y, w: rect.w, h: rect.h });
}

/**
 * 窗口里「吃点击」的那几块（CSS px，窗口左上角为原点）。
 *
 * 窗口比看得见的那件东西大一圈：四周留的是 `--shadow` 的余量（`orbShape.RECT_SLACK` /
 * `App.PANEL_SLACK`）。那圈余量是**墨迹**不是实体，可透明像素在 Windows 上照样算命中 ——
 * 点它就是在点我们的窗口，压在下面的窗口一直收不到（点击、悬停、右键、焦点都被吃掉）。
 * 后端按这份区域 + 指针位置开关整窗穿透（见 `src-tauri/src/hit_region.rs`）。
 */
export function orbSetHitRegion(rects: ScreenRect[]): Promise<void> {
  return invoke('orb_set_hit_region', { rects });
}

/**
 * 开始拖动悬浮球窗口：先按按下点校正抓取锚点，再当场把拖动交给 OS。
 *
 * `pressX/pressY` 是按下点在窗口里的位置（CSS px）。校正与起拖必须在同一瞬间完成 ——
 * OS 是在起拖那一刻把窗口钉在指针上的，中间多一次往返，指针就又走了一段（见
 * `App.beginOrbDrag`）。
 */
export function orbDragStart(pressX: number, pressY: number): Promise<void> {
  return invoke('orb_drag_start', { pressX, pressY });
}

/** 鼠标主键是否仍按着：拖动悬浮球期间页面收不到 mouseup，贴边落位靠它等松手 */
export function orbMouseDown(): Promise<boolean> {
  return invoke('orb_mouse_down');
}

/** 记录悬浮体本体中心（球心 / 卡片白底中心；物理像素）：下次启动复原到同一位置 */
export function orbSaveCenter(x: number, y: number): Promise<void> {
  return invoke('orb_save_center', { x, y });
}

/**
 * 告诉托盘：此刻**有没有事等处理**（未读消息 / 群邀请 / 待确认通知 / 发现新版本 /
 * 发送侧那张"有台没成"的卡 —— 本机在途的推送不算：那是自己在做事，不是有事等你）。
 *
 * 有事那一档托盘图标会挂一颗红点并闪动，左键单击则落到"该看的那一件事"上
 * （`orb://tray_alert` 事件，见 `App.svelte`）。这里传的布尔与悬浮球左上角那颗角标是**同一个
 * 数**（`App` 里的 `orbNotifCount`）：球上有数 ⇔ 托盘上有红点，两处显示一起动。
 *
 * 只有桌面端有托盘，这条命令也只在桌面构建里注册。
 */
export function traySetAlert(active: boolean): Promise<void> {
  return invoke('tray_set_alert', { active });
}

/**
 * 告诉托盘：有通知/未读时 tooltip 里那一行摘要是什么（空串 = 清除摘要，tooltip 回落为
 * 在线/离线文案）。摘要由前端按当前语言与待办状态汇总，后端负责单行清洗与限长；
 * 只有桌面端有托盘，这条命令也只在桌面构建里注册。
 */
export function traySetSummary(text: string): Promise<void> {
  return invoke('tray_set_summary', { text });
}

/**
 * 告诉托盘：悬停卡片的结构化载荷（`null` = 清空 → 立即隐藏卡片）。所有文案（标题、
 * 条目、底部提示、还有 N 条）都由主窗口按当前语言生成；后端清洗/限长后缓存，只有变化时
 * 才通知卡片窗口（`orb://tray_card`）。仅 Windows 会真正创建卡片窗口，macOS/Linux 上
 * 这条命令只更新缓存，原生 tooltip 摘要继续走 `traySetSummary`。
 */
export function traySetCard(payload: TrayCardPayload | null): Promise<void> {
  return invoke('tray_set_card', { payload });
}

/** 立即隐藏托盘悬停卡片（主面板打开 / 卡片按 Esc 时用）。 */
export function trayCardHide(): Promise<void> {
  return invoke('tray_card_hide');
}

// 对端浏览：**走后端命令**，不在 WebView 里直接 fetch 对端。
//
// 到对端那一跳是 TLS + 自签证书，WebView 不会认我们的证书（也不该让它认 —— 那要靠把证书
// 装进系统信任库，是明确不要的方案）。放后端还有两个顺带的好处：token 不再出现在前端，
// 证书指纹的校验与"连上了就把指纹钉住"也和其它调用共用同一份实现。
export async function peerShares(peerId: string): Promise<PeerShareItem[]> {
  const data = await invoke<{ shares: PeerShareItem[] }>('peer_shares', { peerId });
  return data.shares;
}

export async function peerTree(peerId: string, shareId: string, path: string): Promise<TreeEntry[]> {
  const data = await invoke<{ entries: TreeEntry[] }>('peer_tree', { peerId, shareId, path });
  return data.entries;
}

// Local HTTP tree (P0 self-validation path)
export async function fetchTree(port: number, shareId: string, path: string): Promise<TreeEntry[]> {
  const url = `http://127.0.0.1:${port}/tree?share=${encodeURIComponent(shareId)}&path=${encodeURIComponent(path)}`;
  const resp = await fetch(url);
  if (!resp.ok) throw new Error(`HTTP ${resp.status}: ${await resp.text()}`);
  const data = await resp.json();
  return data.entries;
}

/**
 * 本机共享项的一层目录，走 Tauri IPC。
 *
 * **安卓上不要用 `fetchTree`**：release WebView 禁止明文 HTTP（`usesCleartextTraffic=false`），
 * 页面从 `https://tauri.localhost` fetch `http://127.0.0.1:<端口>` 会直接得到
 * `TypeError: Failed to fetch`。命令内部与 `/tree` 共用同一份列举实现。
 */
export async function localTree(shareId: string, path: string): Promise<TreeEntry[]> {
  const data = await invoke<{ entries: TreeEntry[] }>('local_tree', { shareId, path });
  return data.entries;
}