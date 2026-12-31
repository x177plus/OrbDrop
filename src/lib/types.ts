import { getLocale, t } from './i18n.svelte';

/** 一台设备对共享项的授权（仅在「仅指定设备」模式下逐条生效）。 */
export interface SharePeerGrant {
  peerId: string;
  /** 是否允许这台设备上传、删除、WebDAV 写回。 */
  allowWriteBack: boolean;
  /** 是否允许这台设备看到 .env、.git 等隐藏项（默认 false）。 */
  includeHidden: boolean;
}

export interface ShareItem {
  id: string;
  name: string;
  path: string;
  createdAt: string;
  broadcastEnabled: boolean;
  /** 「所有设备」模式下的共享项级隐藏文件权限（默认 false）；指定设备时看 `peerAccess`。 */
  includeHidden: boolean;
  /** 「所有设备」模式下的共享项级写回权限；缺省/undefined = 允许（旧后端）。 */
  allowWriteBack?: boolean;
  /**
   * 指定设备范围：`null`/缺省 = 所有长连接设备（旧行为）；
   * 数组 = 仅这些设备可见（含空数组 = 一台都没选），每台带自己的写回 / 隐藏权限。
   */
  peerAccess?: SharePeerGrant[] | null;
  /** 真元数据（后端 `ShareItemDto.isDir`），不再按路径猜。 */
  isDir: boolean;
  /** 共享项路径此刻可达；false 时界面显示「路径不可用」，不要把兜底的 isDir=false 当文件。 */
  available: boolean;
  /** 文件大小；目录是 null。 */
  size: number | null;
  /** 目录的**直接**子项数；文件是 null。 */
  itemCount: number | null;
  /** 共享项自身的修改时间（RFC3339）；老后端/读不到为缺省。 */
  modified?: string | null;
}

/** 对端设备标签里看到的共享项：只有展示所需的字段（没有对端本机绝对路径）。 */
export interface PeerShareItem {
  id: string;
  name: string;
  createdAt: string;
  /** 目录才能展开。 */
  isDir: boolean;
  /** 对端 `/shares` 新增字段；老版本对端不带，界面按 isDir + 两个数兜底判断。 */
  available?: boolean;
  /** 老版本对端不带这两个字段（那时是 `undefined`）。 */
  size?: number | null;
  itemCount?: number | null;
  /** 是否允许本机写回；老版本对端不带该字段，按允许处理（它们也不支持只读策略）。 */
  allowWriteBack?: boolean;
}

/** 共享项是否允许对端写回（上传、删除、WebDAV/BC 保存）；旧数据缺字段按允许。 */
export function shareWriteAllowed(s: { allowWriteBack?: boolean }): boolean {
  return s.allowWriteBack !== false;
}

/** 没连着的时候"为什么"（后端 `LinkState`）。`connected` 为真时忽略它。 */
export type LinkState =
  | { kind: 'connected' }
  | { kind: 'retrying' }
  /** 对端此刻不在网上：等它出现（不再空发 TCP）。 */
  | { kind: 'waiting' }
  | { kind: 'stopped'; reason: 'peerDisconnected' | 'tokenRejected' | 'identityChanged' | 'localDisconnected' | 'peerRejected' };

/**
 * 这台设备走哪套线上协议：OrbDrop 自己的（mdns + 配对 + 长连接）还是 LocalSend v2.2
 * （UDP 发现 + HTTPS 上传，**不配对、不进聊天群**）。缺省 = `orbdrop`（老设备/老配置）。
 */
export type PeerTransport = 'orbdrop' | 'localsend';

/** 被拉黑的设备（F-71）：设置页「已拉黑设备」用。 */
export interface BlockedPeer {
  id: string;
  name: string;
  remark?: string | null;
  ip: string;
  port: number;
  transport?: PeerTransport;
  blockedAt?: string;
}

export interface PeerDevice {
  id: string;
  name: string;
  ip: string;
  port: number;
  online: boolean;
  paired: boolean;
  /** 缺省 = `orbdrop`。`localsend` 的行不进配对候选；文本走 LocalSend 消息，图片/文件走文件传输。 */
  transport?: PeerTransport;
  /** WS long connection is live (paired only) — this is what "长连接" means. */
  connected: boolean;
  /**
   * 信任状态：已配对且证书指纹已钉住（长连接本身也算已验证）。
   * 状态点实心 = true，空心 = 未配对 / 未验证。见 `deviceState`。
   * `add_peer` 的即时回包是 `PeerDevice` 结构体（没有这个派生字段），按 false 读；
   * 下一次 `listDevices` 就会带上。
   */
  verified?: boolean;
  /**
   * 此刻**看得见**这台设备吗：收到过它的 mDNS 记录、且记录还没被撤。
   *
   * 与 `online` 不是一回事（`online` = 探活成功 = 真连得上）。这一位**只干两件事**：
   * ① 离线且未绑定的那一行照旧列出来（否则"刚才还看到它、现在没了"）；② 发起连接时
   * 说不说那句「直连不通」的 tip（`unicastBlocked` / `unicastBlockedTip`）。
   * **它不再是一个状态档**：那一行的胶囊就是「未配对」/「离线」，点照旧按 `offline` 画。
   */
  seen: boolean;
  /**
   * 非空 = 此刻**经这台设备中转**（值是中转方的名字，后端 `relay_via`）。
   *
   * **不上界面**（用户要求：两端都不写「经 X 中转」）：它只剩一个用处的判据 ——
   * `unicastBlocked` 拿它区分"拨的是借来的中转端点"与"直连那一跳不通"。
   */
  relayVia: string | null;
  /** 自动重连的现状；缺省 = 没有拨号意图（已配对但没人点过「连接」）。 */
  linkState?: LinkState | null;
  /**
   * 本机给这台设备起的备注（F-101）：`null`/缺省 = 没备注。
   *
   * **只存在本机**（`config.toml` 的 `deviceRemarks`，键是设备 id）：不随设备名广播出去，
   * 对端看到的始终是它自己的名字。
   *
   * 界面上有两档名字（拼装都只有一处，别在组件里各拼一套）：
   * `deviceShortName` = **备注优先**（有备注就是备注本身），本机绝大多数地方都用它；
   * `deviceDisplayName` = 「备注(设备名)」，**只给局域网设备列表**那一行（连同它的头像字、
   * 右键菜单、搜索匹配与排序）—— 那里是"挑哪一台机器"的地方。名字长了各处都有 `title` 兜底。
   */
  remark?: string | null;
}

export interface AppSettings {
  port: number;
  /** 默认的落盘目录：手动下载（受 downloadMode 影响）与推送接收都默认写这里；
   *  「每次选择位置」时接收需要同意的推送会先挑一个目录，那次就用挑的那个作根。 */
  downloadDir: string;
  /**
   * 推送接收是否再放一层 `<发送方名>/`（设置里的「推送按发送方分目录」，**默认开**，S-12）。
   *
   * 开着：对端推来的东西落在 `<下载目录>/<发送方名>/…`（「每次选择位置」挑的那个目录只是根，
   * 这一层照旧）。关掉：推送与手动下载的文件落在同一层 —— 后端 `Config::device_subdir`，
   * 落盘根由 `transfer::resume::landing_dir` 按它算（围栏是 `safe_join` 逐段校验，与这层无关）。
   */
  deviceSubdir: boolean;
  /**
   * 已配对但**当前没有长连接**的设备推送是否也免确认自动收（设置里的
   * 「已配对设备自动接收」，**默认关**）。
   *
   * 信任等级：已配对 + 长连接在线 → 直接落盘（与共享项写入同一级）；已配对但没连 → 看这颗
   * 开关；未配对 → 永远同意。
   * 开：这类推送不问用户，直接落下载目录；`downloadMode` 对这条不生效。
   * 关：它们与未绑定设备走同一条同意路 —— 点「接收」后按 `downloadMode` 决定位置。
   * 认证口径不变：已配对设备仍必须带有效 token。
   */
  autoAcceptPaired: boolean;
  /** `AskEachTime` = 下载前弹保存框；接收需要同意的推送（未配对，或已配对但没有长连接且关了
   *  自动接收）前也弹一次目录框（取消即拒绝）。已配对且长连接在线的推送不问，与它无关。
   *  桌面默认 `AskEachTime`；Android 默认 `Direct`（系统选择器返回 `content://`，落盘层只收路径）。 */
  downloadMode: 'Direct' | 'AskEachTime';
  deviceName: string;
  /**
   * 界面语言（具体语言 id，由 `i18n/locales/<id>/meta.json` 自动发现，如 `en` / `zh-CN` / `zh-TW`）。
   *
   * 首次启动直接采用系统语言（不支持时英语），之后由设置页手动切换；**没有**「跟随系统」
   * 这一档。旧配置的 `auto` 由后端在启动时解析成具体语言并写回。
   *
   * 前端据它初始化 `$lib/i18n.svelte`；后端托盘与安卓通知栏也读同一个配置
   * （见 `src-tauri/src/i18n.rs`）。
   */
  language: string;
  autoStart: boolean;
  /**
   * 全局显隐快捷键（桌面端，F-03）：按下展开/收起主面板。空串 = 禁用。
   *
   * 存后端解析器的规范形式（如 `alt+Backquote`），界面只负责把它画成人话；
   * 默认 Windows/Linux `alt+Backquote`，macOS `control+alt+Backquote`。
   */
  toggleShortcut: string;
  /** BeyondCompare 可执行文件路径；'' = 自动探测。 */
  bcExePath: string;
  /**
   * 本机「在线 / 离线」（面板右上角状态框）。`false` = 隐身：不广播 mDNS、断开全部
   * 长连接、拒收一切入站请求。落盘、跨重启有效。
   */
  online: boolean;
  /**
   * 折叠态悬浮形态：`circle` = 62px 圆球（`Orb.svelte`）；`rect` = 圆角矩形悬浮框
   * （`RectOrb.svelte`，`design/orbdrop-rect-orb.html`）。落盘、跨重启有效。
   */
  orbShape: OrbShape;
  /**
   * 是否显示悬浮窗（桌面端设置「显示悬浮窗」，默认 `true`）。
   *
   * 关闭 = 纯托盘模式：启动和收起面板时直接隐藏主窗口到托盘，只保留托盘、托盘悬停卡片
   * 与全局快捷键入口，不渲染圆球/圆角卡片。落盘、跨重启有效。
   */
  showOrb: boolean;
  /**
   * 新添加的目录/文件是否**默认开播**（设置里的「添加后自动共享」，默认 `false`）。
   *
   * 只作用于之后新登记的共享项：后端 `add_share`（`add_share_impl`）建条目时把这个值抄进
   * `broadcastEnabled` 的初值，已经在列表里的开关一个都不动。
   */
  autoBroadcastNew: boolean;
  /**
   * 是否在本地候选之后联网用斗图啦补足（设置里的「联网补足表情」，**默认关**）。
   * 本地 ChineseBQB 始终可用；关闭时不会把输入发给目标站点。
   */
  stickerSuggestEnabled: boolean;
  /**
   * 本机是否替群聊**中转**消息（设置里的「允许中转」那颗开关管的第二条路，默认 `true`）。
   *
   * 群里两个成员互相够不着时（跨网段 / 只有本机跟它们都连得上），本机把消息替它们转一份，
   * 最多 3 跳（后端 `hops <= 3` + `reached` 抑制重复）。**默认开**（首次启动就是开的，
   * 装上就能当锚点）；代价落在本机 —— 每转一份就占一份上行带宽，不想出这笔开销在设置里关掉。
   */
  groupRelay: boolean;
  /**
   * 本机是否为其它设备**盲转字节**（设置里的「允许中转」，默认 `true`）。
   *
   * 某些 AP 把客户端之间的流量隔开，两台设备单播不通但都连得上本机 —— 本机替它们搬字节
   * （两端 TLS 端到端不变，本机看不到内容）；请求方也只在直连不通时才回退走中转。
   * **默认开**（首次启动就是开的）：代价落在本机 —— 每转一份就占一份上行带宽，
   * 不想出这笔开销在设置里关掉（关掉写成落盘的 `false`，此后一直按关读）。
   */
  allowRelay: boolean;
  /**
   * 本机是否**记住并自动复用跨网段中转**（设置里的「记住并自动复用跨网段中转」，默认 `true`，F-107/S-10）。
   *
   * 开着：直连探不通的设备一旦经中转真的到达，本机就把「这一段设备经哪一段中转」记进地址簿
   * （设备级链路 + 网段级策略 + 中转池），同段的其他设备直接复用；C 掉线自动换池内的另一台；
   * 并把这条路由推给被中转的那一侧。
   *
   * 关着 = **完全退回 F-106**：端点每次现开、用完即收，不落盘、不泛化、不传播。
   *
   * **默认开**：这一条不替别人做事、也不向对端暴露本机的新能力
   * （花带宽、暴露能力的那一侧由中转方的 `allowRelay` 把关），只影响本机自己的选路效率。
   */
  relayMemory: boolean;
  /**
   * 接收推送时的**传输并发数**（设置里的「传输并发数」，默认 4）：一次接收同时跑几路传输。
   * 后端 `config::clamp_transfer_workers` 把取值域夹在 1..=8 —— 再高只会把连接、句柄与磁盘队列都堆起来。
   */
  transferWorkers: number;
  /**
   * 大文件的**分块大小**（MB，设置里的「分块大小（MB）」，默认 4）：大文件按它切片、片与片之间并行。
   * 后端 `config::clamp_transfer_block_mb` 把取值域夹在 1..=32。
   */
  transferBlockMb: number;
  /**
   * 是否加入 LocalSend v2.2 兼容（设置里的「支持 LocalSend 协议」，**默认关**）。
   *
   * 开着且本机在线：监听 UDP 53317 组播、提供 `/api/localsend/v1|v2/*` 路由、设备列表里
   * 多出 `transport: 'localsend'` 的行。离线时跟着一起停；关掉时零 socket、零行、路由 404。
   * LocalSend 设备不配对、不进聊天群，只走 direct 会话：文字是 LocalSend 消息，
   * 图片/文件是 LocalSend 文件传输（普通文件仍需确认）。
   */
  localsendEnabled: boolean;
  /** 共享项回收站开关（默认 `true`）：覆盖/删除共享项里的旧内容前在共享项设备本机留快照。 */
  shareTrashEnabled: boolean;
  /** 回收站总容量上限（MB）：桌面默认 1024，Android 默认 256。 */
  shareTrashMaxMb: number;
  /** 回收站最大条数（默认 200）。一条 = 一个文件或一整棵目录树。 */
  shareTrashMaxEntries: number;
  /** 回收站保留天数（默认 7；0 = 永久，仅受容量/条数限制）。 */
  shareTrashRetentionDays: number;
}

/** 共享项回收站里的一条快照（后端 `share::trash::TrashEntry`）。 */
export interface ShareTrashEntry {
  id: string;
  shareId: string;
  shareName: string;
  shareRoot: string;
  /** 共享项内相对路径（`/` 分隔；单文件共享项根为空串）。 */
  relPath: string;
  isDir: boolean;
  /** 文件字节数，或目录树内文件字节数之和。 */
  size: number;
  /** 目录树内文件个数（文件条目为 0）。 */
  fileCount: number;
  /** `overwrite` / `delete`。 */
  op: string;
  /** `dav` / `upload` / `delete` / `local`。 */
  source: string;
  actorId: string;
  actorName: string;
  /** 快照时刻（epoch 毫秒）。 */
  createdAt: number;
  originalMtime?: number | null;
}

/** 回收站列表项：元信息 + 运行时状态。 */
export interface ShareTrashItem extends ShareTrashEntry {
  shareExists: boolean;
  shareAvailable: boolean;
  targetExists: boolean;
  payloadPath: string;
}

/** `share_trash_list` 的返回。 */
export interface ShareTrashList {
  entries: ShareTrashItem[];
  totalBytes: number;
  totalCount: number;
  shareBytes?: number | null;
  shareCount?: number | null;
  maxBytes: number;
  maxEntries: number;
  retentionDays: number;
  enabled: boolean;
}

export type ShareTrashRestoreOutcome =
  | { status: 'restored'; path: string }
  | { status: 'conflict'; path: string };

/** `share_trash_probe` 的返回：本机删除确认框提前提示用。 */
export interface ShareTrashProbe {
  enabled: boolean;
  exists: boolean;
  isDir: boolean;
  size: number;
  fileCount: number;
  maxBytes: number;
  fits: boolean;
  willSnapshot: boolean;
}

/**
 * 全局显隐快捷键的注册状态（后端 `shortcut::ShortcutStatus`）。
 *
 * `configured` 是落盘值，`active` 是**真正注册成功**的那一个；`error` 非空时
 * 两者通常不一致 —— 设置页要明确告诉用户"配了但没生效"，而不是只显示配置值。
 */
export interface ShortcutStatus {
  configured: string;
  active: string | null;
  defaultShortcut: string;
  error: string | null;
}

/**
 * Windows 防火墙放行状态（N-06，后端 `firewall::FirewallStatus`）。
 *
 * 规则按**当前程序路径**绑定（与端口无关）；非 Windows 平台 `supported = false`。
 * `needsPrompt = true` 时界面弹首次运行授权提示；`prompted = true` 表示这台 exe 已点过
 * 「稍后」，不再自动弹，但设置页仍可随时补加。
 */
export interface FirewallStatus {
  supported: boolean;
  allowed: boolean;
  prompted: boolean;
  needsPrompt: boolean;
  exePath: string;
  ruleName: string;
  error: string | null;
}

/** TCP 53317 独立监听的状态（后端 `localsend::StandardPortState`）。 */
export type LocalSendStandardPort =
  | 'bound'
  | 'busy'
  | 'mainIsStandard'
  | 'failed'
  | 'stopped';

/**
 * LocalSend 兼容面的运行时状态（`localsend_status` 命令 + `localsend://status` 事件）。
 *
 * **与开关分开**：`enabled` 是用户意图，其余字段是运行结果。53317 被占用只是 `busy`，
 * 不是失败 —— 官方 LocalSend 仍走公告里的主端口，写死 53317 的第三方发不进来。
 */
export interface LocalSendStatus {
  enabled: boolean;
  online: boolean;
  /** UDP 53317 发现 supervisor 是否在跑。 */
  discovery: boolean;
  /** 最近一次发现启动失败的原因（`discovery` 为 false 时）。 */
  discoveryError: string | null;
  /** 53317 独立监听的结果。 */
  standardPort: LocalSendStandardPort;
  /** 53317 独立监听失败时的原始错误。 */
  standardError: string | null;
  /** 对端该拨的端口（0 = 服务没起；busy 时是主端口）。 */
  advertisedPort: number;
}

/** 折叠态悬浮形态：圆球 / 圆角矩形悬浮框（后端 `config::OrbShape` 的同一套小写字面量）。 */
export type OrbShape = 'circle' | 'rect';

/**
 * F-106 / S-09：本机替别人中转的**累计流量记录**（`relay_traffic` 命令；后端
 * `AppState::relay_traffic_json`）。
 *
 * 中转方的唯一代价就是上行带宽，设置里就显示这两个数（"替别人搬了多少"）。字节数两处合流：
 * 盲转的连接字节 + 替群聊转发出去的消息字节。它是落了盘的记录（`config.toml` 的
 * `relayBytesTotal` / `relayConnsTotal`），重启接着算。
 */
export interface RelayTraffic {
  /** 收发两个方向之和的字节数（盲转连接 + 替别人转发的群消息）。 */
  bytes: number;
  /** 累计中转连接数（只数盲转的连接，不含消息中转）。 */
  connections: number;
}

/**
 * 会话模式（原型的三张身份）：一对一 / 单向群发 / 共享群聊。
 *
 * - `direct`：与一台设备的那条（后端 `ChatPeerConvo`）；
 * - `broadcast`：一次发给几台，各台单独收到 —— 后端由「一批收件人」的名单 + 副本上的
 *   `batchId` 支撑（`ChatBatch`）；
 * - `group`：共享群聊 —— 一条**所有人的同一个**消息流（`ChatGroup`）；收到邀请还没点「加入」
 *   的群不算群，只在 `ChatSnapshot.pendingGroups` 里。
 */
export type ConvoMode = 'direct' | 'broadcast' | 'group';

/**
 * BeyondCompare 比较的一端：本机共享项 / 长连接设备的共享项。
 * `path` 是共享项内相对路径（'' = 共享项根）。
 * `label` 是给人看的名字，由前端填（对端共享项的名字只有前端知道）；后端优先采用它。
 */
export type BcTarget =
  | { kind: 'share'; shareId: string; path: string; label?: string }
  | { kind: 'peer'; peerId: string; shareId: string; path: string; label?: string }
  /**
   * 左侧槽里那条**不属于我们任何一项**的原文（资源管理器在共享项之外放的路径，或掩码）。
   * `arg` 是喂给 BC 的原文 —— 反解只为显示与"是不是同一项"，解不出来也照样能比。
   */
  | { kind: 'raw'; arg: string; label: string; dir: boolean };

/**
 * 左侧槽里那一项。**槽只有一处存储**：BC 自己的 `Saved*Left` 注册表值（资源管理器右键
 * 那套「选择左侧 / 对比」用的就是它）—— 所以这不是本机配置，是现读的。
 */
export interface BcSlot {
  target: BcTarget;
  label: string;
  /** 它此刻还在不在（本机路径被删/改就是 false；掩码不查）。 */
  exists: boolean;
}

/** 后端返回的 BeyondCompare 状态：`left` 为空 = 还没人放过左侧。 */
export interface BcStatus {
  exePath: string | null;
  /** 槽可写吗（= 本机装过 BC5）。false 时整个 BC 菜单区不显示。 */
  slotWritable: boolean;
  left: BcSlot | null;
}

/**
 * 收件目录里的一项（后端 `mobile::InboxEntryDto`，只在移动端构建里注册）。
 *
 * `from` 是落盘时那一层发送方目录名；本机自己下载下来的为空串（它们直接落在下载目录下）。
 */
export interface InboxEntry {
  name: string;
  path: string;
  isDir: boolean;
  /** 目录恒为 0：不为它递归求和，界面按 `isDir` 显示「文件夹」。 */
  size: number;
  /** epoch 毫秒。 */
  modified: number;
  from: string;
}

/** 收件树展开的一层子项（移动端 `list_inbox_children`）。 */
export interface InboxChild {
  name: string;
  path: string;
  isDir: boolean;
  /** 文件夹固定 0。 */
  size: number;
  /** epoch 毫秒；取不到时为 0。 */
  modified: number;
}

export interface TreeEntry {
  name: string;
  isDir: boolean;
  size: number;
  modified: string;
}

/**
 * 「保存到手机」的结果（后端 `mobile::SavedFile`，只在移动端构建里注册）。
 *
 * `saved:false` = 用户在系统的「保存到」对话框里按了返回（Android 9 及以下那一档）——
 * 正常操作，不是错误，界面不提示。`place` 是落点档位：`gallery`（相册，含视频）、
 * `music`、`downloads`，以及老系统那条用户自己挑位置的 `chosen`。
 */
export interface SavedFile {
  saved: boolean;
  place: string;
}

// ── 移动端：把自己手机上的文件登记成共享项（所有文件访问 + 真实路径选择器）──────

/** Android 11+ 的「所有文件访问」状态；`supported=false` 时界面明确提示不支持。 */
export interface AndroidShareState {
  supported: boolean;
  granted: boolean;
  sdk: number;
}

/** 共享存储的一个根（内部存储 / SD 卡）。 */
export interface AndroidShareRoot {
  name: string;
  path: string;
}

/** 路径选择器里的一行。目录的 `size` 恒为 0；`modified` 是 epoch 毫秒。 */
export interface AndroidShareEntry {
  name: string;
  path: string;
  isDir: boolean;
  size: number;
  modified: number;
}

/** 一层目录；`parent` 为空表示已经在某个存储根上。 */
export interface AndroidShareListing {
  entries: AndroidShareEntry[];
  parent: string | null;
  /** 这一层超过原生侧上限（500 项），界面要提示还有更多。 */
  truncated: boolean;
}

// ── 移动端：系统那一层（F-87 / F-108 的横幅那半）──────────────────────────────

/** 后台保活状态：**唯一能读到的系统状态**（电池优化白名单，Google 官方 API）。 */
export interface KeepAliveState {
  batteryOptimizationIgnored: boolean;
  /** Android 9+：系统是否限制该应用后台活动（设置 → 应用 → 电池 → 受限）。 */
  backgroundRestricted?: boolean;
  /** 系统当前是否处于省电模式（会限制后台网络与任务）。 */
  powerSaveMode?: boolean;
}

/** 一次"跳系统设置页"的结果：`opened` = 实际打开的是哪一页（ROM 的类名各版本不同）。 */
export interface OpenedPage {
  opened: string;
}

/**
 * 通知这一层此刻的真实状态（后端 `notify::NotifyState`）。
 *
 * `messageChannelImportance` 是 `NotificationManager.IMPORTANCE_*`（2=低 3=默认 4=高 5=紧急）；
 * **`-1` = 渠道还没建**。横幅的判据是"重要程度 ≥ 高 **且** 这条通知真的会响/震" —— ROM 自己
 * 那层（部分厂商的「静默通知」/「横幅」开关）不在这两个字段里，读不到，只能引导用户去看。
 */
export interface NotifyState {
  enabled: boolean;
  messageChannelImportance: number;
}

export interface TreeResponse {
  entries: TreeEntry[];
}

/** 选择框顶部「常用」的一条（配置里的 `pickerFavorites`）：用户右键目录攒的快捷入口。 */
export interface PickerFavorite {
  name: string;
  path: string;
}

/** 「设备与驱动器」里的一项（后端 `FsDrive`）。 */
export interface FsDrive {
  name: string;
  path: string;
  /** 可移动磁盘（U 盘、移动硬盘）。 */
  removable: boolean;
  /** 总容量 / 可用空间（字节）。取不到时为 0，界面据此不画占用条。 */
  total: number;
  free: number;
}

export interface FsEntry {
  name: string;
  path: string;
  isDir: boolean;
  /** 文件夹固定 0：列一层不读它的子项。 */
  size: number;
}

/** 面包屑的一段：`path` 是点它要跳到的绝对路径。 */
export interface FsCrumb {
  name: string;
  path: string;
}

/** 一层目录的内容（后端 `fs_list`）。遍历一律走 `crumbs` + `entries` 的 `path`，前端不拼路径。 */
export interface FsListing {
  path: string;
  crumbs: FsCrumb[];
  entries: FsEntry[];
}

/** 列举失败（后端 `FsError`）：`kind` 选状态页，`crumbs` 保证失败时面包屑也是对的。 */
export interface FsError {
  kind: 'denied' | 'missing' | 'notDir' | 'other';
  message: string;
  crumbs: FsCrumb[];
}

/** 选择框里选中并交给调用方的一项（推送直接拿 `path` 拼一批路径）。 */
export interface LocalPick {
  name: string;
  path: string;
  isDir: boolean;
  size: number;
  /** 这一项是不是实况照片（选了/拖入 Live Photo 时带上；推送批次按它标 live）。 */
  live?: boolean;
}

/**
 * 安卓系统选择器交回来的一项（F-118，见 `mobile::pick_files` 与 `PickFilePlugin.kt`）。
 *
 * `path` **不是**选择器给的那串 `content://`，而是原生已经拷进应用缓存的那份暂存文件的路径
 * —— 推送与会话图片都只认本机真实路径，所以这一跳必须发生在原生那一侧。`name` 是系统给的
 * 真实名字（对话里那条气泡、对端落盘的那份都写它），`size` 以拷好的那份文件为准。
 */
export interface PickedFile {
  path: string;
  name: string;
  size: number;
  /** 系统声明的那一项是什么类型（空串 = 它没说）。界面据此判"这是不是一张图"。 */
  mime: string;
  /**
   * 这一项是**一整棵目录**：`path` 是原生拷进缓存的那棵树的根，`name` 是根目录名，
   * `size` 是树里所有文件的和。选「文件夹」时系统只回这一项。
   */
  isDir: boolean;
  /** 准备目录时跳过的子项数（读不到的子项；单文件恒为 0）。界面要提示，不能悄悄少发。 */
  skipped: number;
}

/**
 * 设备上已安装的一个应用（F-119，见 `mobile::list_installed_apps` 与 `InstalledAppsPlugin.kt`）。
 *
 * `path` 是**它自己的 `base.apk`**（`/data/app/…/base.apk`；不需要 root 就读得到 —— 那是
 * SELinux 给所有 app 域的读权限，不是我们做了什么）。**这一项不拷文件**：发送时把
 * `fileName` 当**覆盖名**交给 `pushPaths`，本机照旧从 `path` 读字节 —— 清单里"对端看到的
 * 名字"与本机"从哪读"本来就是两件事（见 `transfer::manifest_for_named_paths`）。
 *
 * `fileName` 由后端拼好并**净化过**（`应用名_versionName(versionCode)_包名.apk`），界面只显示
 * 与交回，不再自己拼一次 —— 净化判据（哪些字符会让对端整次接收判失败）在后端。
 */
export interface InstalledApp {
  label: string;
  packageName: string;
  versionName: string;
  versionCode: number;
  path: string;
  size: number;
  /** 落盘名（后端拼好）：会话里那条气泡、对端落盘的那份都写它。 */
  fileName: string;
  /** 拆包安装（AAB）：单发 `base.apk` 对端多半装不上，界面上要说出来。 */
  hasSplits: boolean;
}

/**
 * 拖拽下载的源（F-46）：共享项（`kind` 省略 = 共享项，兼容旧调用）或会话里的消息。
 *
 * - `share`：本机共享项（省略 `peerId`）或对端共享项；`path` 是共享项内相对路径
 *   （'' = 共享项根），`name` 是拖出去那一项的名字 —— 对端共享项根的名字本机不知道
 *   （只有 id），只能由界面带下来。
 * - `chatFile`：会话文件消息（文件/目录）；`path` 是本机真实绝对路径，后端直接拖原路径。
 * - `chatImage`：会话普通图片消息；`path` 是 `chat-vault/blobs/<id>.bin` 封装内容，
 *   后端按显示名与文件头里的真实扩展名解封装到拖出缓存再交给原生拖放。
 */
export type DragOutSource =
  | {
      kind?: 'share';
      peerId?: string;
      shareId: string;
      path: string;
      name: string;
      isDir: boolean;
    }
  | {
      kind: 'chatFile';
      path: string;
      name: string;
      isDir: boolean;
    }
  | {
      kind: 'chatImage';
      path: string;
      name: string;
    };

/** 拖拽票据：`ready` = false 表示后端还在准备对端项（走目录，必要时先下到暂存目录）。 */
export interface DragTicket {
  ticket: string;
  name: string;
  ready: boolean;
}

/**
 * 一次上传的目标（后端 `UploadDest`）：共享项 id + 共享项内相对目录。
 *
 * `shareName` 只给上传方那张卡片用；接收方一律以本机配置里的名字为准。
 */
export interface UploadDest {
  shareId: string;
  /** `/` 分隔，`''` = 共享项根。 */
  path: string;
  shareName?: string;
  /** 自动写回：两端都不显示通知卡；失败/冲突仍由写回提示报出。 */
  silent?: boolean;
}

export interface ShareUpdateEntry {
  path: string;
  /** epoch 毫秒。 */
  at: number;
  actorId: string;
  actorName: string;
  /** `created` / `modified` / `deleted` / `restored`。 */
  kind: string;
  /** 这一项是不是目录（目录视图只列文件）。 */
  isDir: boolean;
  /** `local` / `upload` / `dav`。 */
  source: string;
  size?: number | null;
  /** 相对查询方：这一条是不是本机写的。 */
  mine: boolean;
}

export interface PushInvite {
  inviteId: string;
  sender: { id: string; name: string };
  name: string;
  size: number;
  isDir: boolean;
  /** 发送方这次选了几项（>1 = 多选合并成的一条推送）。 */
  count: number;
  /** `true` = 这不是普通推送，而是**上传到本机共享项**（见 `dest`）。 */
  upload?: boolean;
  /** 上传目标（只有 `upload` 时有）。`shareName` 由接收方后端按本机配置填。 */
  dest?: UploadDest;
  /**
   * 后端已经**自动收下**了这条推送。三种来源：普通推送 = 对端已配对且长连接在线
   * （在线即最高信任级），或对端已配对但没有长连接、本机开着「已配对设备自动接收」；
   * 上传到共享项 = 对端已配对 + 长连接在线 + 共享项开播（写权限与 `/dav` 同一口径，
   * 同名覆盖）。界面据此直接显示"正在接收"，不放「接收/拒绝」。
   */
  auto?: boolean;
  /**
   * 发送方给这条文件消息点的时间线位置（发送方的墙上时钟，epoch 毫秒；老对端不带 = 0）。
   *
   * 会话时间线按 `at` 排 —— 一次发出去的一整条里图片夹在前后两段文字中间时，只有发送方
   * 给的号能让对端排出同一个顺序（见 `stores/chat.svelte.ts::sendComposer`）。
   * 0 = 退回"收到的那一刻"。
   */
  at?: number;
  /** 这批文件是不是实况照片（Live Photo）：原始 JPEG+MP4 经文件通道发送，气泡显示 LIVE。 */
  live?: boolean;
  /** 这批文件发到哪个群（群聊里发 Live / 大文件时携带；接收端据此归入群聊天记录）。 */
  groupId?: string;
  /** 发送方随这批文件带的引用回复快照（Live / 文件消息引用）。 */
  quote?: ChatQuote | null;
  /**
   * 发送方走哪套协议：缺省 = `orbdrop`。`localsend` 时通知卡要带 LocalSend 徽标，
   * 且对方是未配对设备 —— 必须问用户收不收。
   */
  transport?: PeerTransport;
}

/** 一台目标设备在一批推送里的状态（后端 `TargetState`）。 */
export type PushTargetState = 'queued' | 'invited' | 'sending' | 'done' | 'cancelled' | 'rejected' | 'failed';

/** 一批推送里的一台目标设备（卡片上的一行，后端 `BatchTargetView`）。 */
export interface PushTarget {
  peerId: string;
  /** 设备名。 */
  target: string;
  inviteId: string;
  /** 已配对 = 身份可信；自动收取决于**对方**有没有长连接在线（在线即自动），
   *  没有长连接才看对面的「已配对设备自动接收」设置。 */
  paired: boolean;
  state: PushTargetState;
  received: number;
  error: string | null;
  /** 缺省 = `orbdrop`。`localsend` 的目标没有"已读"语义，也不进 `PushJob`。 */
  transport?: PeerTransport;
}

/**
 * 一次推送操作（= 界面上一张卡片，后端 `BatchView`）。单台推送也是一批（只有一条目标），
 * 所以"等待对方同意 → 传输中 → 已发送"和"3 台里成了几台"是同一条数据。
 */
export interface PushBatch {
  batchId: string;
  /** 清单的显示名（"推的是什么"），不参与落盘路径。 */
  name: string;
  /** 这次选了几项（>1 = 多选合并成的一条推送）。 */
  count: number;
  /** 清单里被跳过的项数（链接 / 读不到的项）。>0 时卡片要说出来，别再让用户以为"就这些"。 */
  skipped: number;
  /** 这一批是不是实况照片（Live Photo）。 */
  live?: boolean;
  /** 逐项覆盖名（与 `sourcePaths` 逐位对齐，空串 = 不改名）；「仅重试失败设备」原样复用。 */
  sourceNames?: string[];
  /** 这批文件发到哪个群（空 = 不是群文件推送）；重试时原样带上。 */
  groupId?: string;
  /** 这批文件带的引用回复快照（重试时原样带上）。 */
  quote?: ChatQuote | null;
  /** 成功 / 等待（含传输中）/ 失败（含被拒、被取消）—— 卡片上「成功 x · 等待 y」那行就是它。 */
  done: number;
  waiting: number;
  failed: number;
  /** 聚合进度：分母只算还活着的台（失败/取消的整条不计），所以有台失败也能走到 100%。 */
  received: number;
  total: number;
  /** 上传到共享项的目标（`undefined` = 普通推送）。 */
  dest?: UploadDest;
  /** 本次选择的源路径：用于「仅重试失败设备」。 */
  sourcePaths?: string[];
  targets: PushTarget[];
}

/**
 * 会话（聊天）里一条消息在一台设备上的状态（后端 `chat::Delivery`）。
 *
 * `sending` = 在途（没有长连接，正走 HTTP 兜底那一跳）；`sent` = 已交给对端（写进长连接，
 * 或 HTTP 拿到了 200）；`read` = 对端回执说它读过了；`queued` = 对端这会儿不在网上，
 * **排队等它上线**（它一上线就按原顺序自动发出，消息没丢）；`failed` = 对端明确拒绝
 * （4xx：认不出凭据或请求体 —— 重试不会变好，不发第二次）；`received` = 收到的消息 ——
 * 本机视角没有"送达"可言。
 *
 * `synced` = **只有群消息有**：这一份不是本机直接投到对方的，是对方后来从**别的成员**那里
 * 补到的（补拉 / 跨段转发；后端 `Delivery::Synced`，由 `GroupAck` 回过头告诉原发送方）。
 * 内容与直投的那份是同一份，只是路径不同 —— 所以它算"到位"，不算没送到。
 */
export type ChatDelivery = 'sending' | 'sent' | 'read' | 'synced' | 'queued' | 'failed' | 'received';

/**
 * 一条消息引用（"引用回复"）：引用的是**选中的那段文字**或整条消息。
 *
 * 引用的正文是**引用那一刻的快照**（`text`），不依赖原消息还在不在本机：被引用的记录可能
 * 已经被 500 条上限裁掉、或对方清空过历史，引用块仍要能显示。`id` 只用于"点它跳回原消息"，
 * 跳不到就如实说一句，不假装引用的是别的东西。
 *
 * `fromMe` 是**引用者视角**下"被引用的那条是不是我自己说的"（不是收件人视角）：
 * 收件人看到发送方引用它自己说过的话时，这个标记仍然成立，用来把作者写成发送方的名字。
 * `fromName` 只在 `fromMe === false` 时有意义（被引用的对端当时叫什么）。
 */
export interface ChatQuote {
  /** 被引用消息的 id。 */
  id: string;
  /** 引用块里显示的文字（选中片段或整条消息；图片/文件是 `[图片] 名字` / `名字（大小）`）。 */
  text: string;
  /** 引用者视角：被引用的那条是不是引用者自己发的。 */
  fromMe: boolean;
  /** 被引用的那条是谁说的（`fromMe === false` 时有值；空串 = 不知道）。 */
  fromName: string;
}

/**
 * 会话里的一条文本消息。
 *
 * 群发时**每台设备各存一份副本、共用同一个 `id`**（各自落在与该设备的 1:1 会话里）：
 * "送到了几台"就是对着 `targets` 逐台看副本的 `delivery`。
 */
export interface ChatMessage {
  id: string;
  /** 本机发出的 = true（气泡靠右）；对端发来的 = false（靠左，`fromName` 说明是谁说的）。 */
  fromMe: boolean;
  /** 对端消息的发送方名字；本机发出的为空串。 */
  fromName: string;
  /** 文字消息的内容。**图片消息这里是空串**（内容在 `path` 那个文件里）。 */
  text: string;
  /** 发送方的墙上时间（epoch 毫秒）：排序与已读水位都按它。 */
  at: number;
  delivery: ChatDelivery;
  targets: string[];
  /** 这条是走哪个群发发出去的（`null`/缺省 = 一对一发的）。 */
  batchId?: string | null;
  /** 这条消息引用了哪一条（`null`/缺省 = 不是引用回复）。 */
  quote?: ChatQuote | null;
  /**
   * 这条是不是**图片消息**：图片是**消息内容**，不是推送文件 —— 对端直接就能看，
   * 没有"接收 / 同意"那一步，也不进"传输中"那本账（见 `src-tauri/src/blobs.rs`）。
   */
  image?: boolean;
  /** 图片的显示名（"图片-20261013-153012.png"）：读不出来时那条气泡写它。 */
  name?: string;
  /** 图片的字节数（界面上写"多大"）。 */
  size?: number;
  /**
   * 本机上这份图片内容的绝对路径（**后端在快照里现算**，不进 `chat.dat`：那是"这台机器上
   * 它在哪"，换台机器就错了）。内容不在盘上时是空串 —— 那条气泡退回"图片读不出来"那一档。
   */
  path?: string;
}

/**
 * 一批收件人（会话列表里的「群发 · 名字」）。
 *
 * 它只是一份**名单**，不拥有消息：群发的记录 = 副本上带着这个 `id` 的那些消息
 * （`ChatMessage.batchId`）。所以删掉名单不会丢消息，成员变了也不动历史。
 */
export interface ChatBatch {
  id: string;
  /** 显示名（`群发 · <名字>`）。空 = 界面退回「群发 · N 台」。 */
  name: string;
  /** 成员设备 id（用户选择的顺序，已去重）。 */
  members: string[];
}

/** 一台设备的会话：会话就是**与这台设备**的那一条（没有群实体，群发只是每台各存一份）。 */
export interface ChatPeerConvo {
  peerId: string;
  messages: ChatMessage[];
  /**
   * 这台设备会话里的**文件消息**（会话里那条文件气泡）。后端 `chat.dat` 里存着，
   * 重启后还在 —— 见 [`ChatFileMsg`]。
   *
   * 快照里这一份是**记录**，不是实时视图：传输中的进度由前端掌握（每 200ms 一跳，不值得
   * 每拍都落盘），前端只在能定下来的时刻把整列表写回后端（`api.chatFilesSet`）。
   * 界面渲染读的始终是本机那份实时列表（`stores/chat` 的 `files`，启动时从这里种下）。
   */
  files: ChatFileMsg[];
  /** 本机已读水位（epoch 毫秒）：`at <= readAt` 的对端消息算读过。 */
  readAt: number;
  unread: number;
}

/**
 * 会话里那条**文件（推送）消息** —— 后端 `chat.dat` 里的 `ChatFileMsg`（逐字段对应）。
 *
 * 发送侧：`batchId` 指向右下角那张推送卡（进度、成败都从它抄过来）；接收侧：`inviteState`
 * 是那条邀请走到哪一步了，`received`/`bytes` 是接收进度。
 *
 * **落盘的只是"能定下来的时刻"**（见 `ChatPeerConvo.files`）：进程断在传输中间时，重启
 * 会把还在传的那条落成终态（发送侧「未送达」、接收侧「接收失败」，后端 `chat::requeue_inflight`）。
 */
export interface ChatFileMsg {
  id: string;
  at: number;
  fromMe: boolean;
  name: string;
  /** 文件夹还是文件（气泡/卡片上那颗图标）。 */
  isDir: boolean;
  /** 收到的那条是谁推过来的（`fromMe` 时为空）。 */
  peerId: string;
  /** 显示用的大小串。 */
  size: string;
  /** 发送侧：这批推到几台、几台没成、进度百分比、还在不在传。 */
  targets: number;
  failed: number;
  pct: number;
  sending: boolean;
  /** 发送侧：`push://batch` 那张卡的 id（结算后清掉 —— 卡片 3 秒就没了）。 */
  batchId: string;
  /** 发送侧：这条文件消息属于哪份**群发名单**（空 = 不是群发那条发的）；群发那条视图按它筛。 */
  chatBatchId: string;
  /** 发送侧：这条文件消息属于哪个**群**（空 = 不是发到群里的）；群那条视图按它筛。 */
  groupId: string;
  /** 发送侧：逐台的推送状态（等待同意 / 传输中 / 已送达 / 未送达…），群发视图按它逐台写。 */
  perTargets: { peerId: string; inviteId: string; state: PushTargetState }[];
  /** 接收侧：那条推送邀请。 */
  inviteId: string;
  /**
   * 接收侧：这条是**上传到共享项**（不是普通推送）。状态文案据此说"写入共享项"，
   * 而不是"保存到下载目录"。
   */
  upload: boolean;
  /**
   * 接收侧走到哪一步了：`pending` = 等用户点头；`accepted` = 接收中（含"断了、正在自己重试"）；
   * `received` / `rejected` / `failed` / `cancelled` = 终态（`cancelled` = 有人点了取消：本机
   * 在通知卡上按了「取消」，或发送方撤销 —— 都不是"出错"，所以不并进 `failed`）。
   */
  inviteState: 'pending' | 'accepted' | 'received' | 'rejected' | 'failed' | 'cancelled' | '';
  /** 接收侧：已收字节 / 总字节（进度条）。 */
  received: number;
  bytes: number;
  /**
   * 本机上这一项的**绝对路径**（空 = 还没有 / 不知道，界面就别开它）。
   *
   * 自己发的：选文件那一刻就有的源路径（`LocalPick.path`）—— 拖进会话那条路同样带路径。
   * 对端推来的：**收完那一刻**才有 —— 后端随 `push://done` 给的那一层落盘目录（`dest`）加
   * 这一项自己的名字（拼法见 `stores/chat` 的 `landingPath`）。
   */
  path: string;
  /** 接收侧：发送方这次选了几项（>1 = 多选合并成的一条推送）；落盘路径的判据，见 `landingPath`。 */
  count: number;
  /** 这条文件消息是不是**实况照片**（Live Photo）：气泡上显示 LIVE 徽标。 */
  live: boolean;
  /** 文件消息的引用回复快照（Live / 文件消息引用；缺省/`null` = 不是引用回复）。 */
  quote?: ChatQuote | null;
}

/** 群成员（名册里的一行）。 */
export interface ChatGroupMember {
  id: string;
  /** 群签名公钥（后端新版本才有；老名册/未绑定时为空）。 */
  pubkey?: string;
  /**
   * 名册带来的名字。**可能是设备 id 本身**：后端写名册时（`resolve_members`）拿不到名字
   * 就拿 id 顶着 —— 群成员不需要配对，本机可能压根没发现过那一台。界面因此是"设备表优先
   * （含备注）、这份名字次之、最后才是 id"（见 `stores/chat` 的 `groupTitle`）。
   */
  name: string;
}

/**
 * 一个共享群聊。
 *
 * 与群发**相反**：群聊只有**一条**消息流（`messages` 就是它），群消息**不镜像进各台的
 * 1:1 会话里** —— 界面上只出现在 `grp:<群 id>` 那一条视图里。名册的真相在后端（含本机），
 * 这里这份 `members` 是**视图**：后端已经把自己滤掉了，前端不需要知道本机设备 id。
 */
export interface ChatGroup {
  id: string;
  /** 群名；空 = 标题回落到成员名（与 `groupTitle` 一致）。 */
  name: string;
  /** 名册版本（LWW 用，前端只读）。 */
  rev: number;
  /** 创建者设备 id。 */
  createdBy: string;
  /** 名册（**不含本机**，后端已滤掉；顺序按名册）。 */
  members: ChatGroupMember[];
  /**
   * 名册里**明确拒绝收本群消息**的那些成员 id（**本机看到的**，后端 `Group::declined`）：
   * 收方在收不下一条群消息时回头说了理由（`group_text_rejected` 的 `declined`），后端据此记下。
   *
   * 界面上就一件事：那枚收件人胶囊**染红**并说明「已拒绝加入」—— 否则它看着一切正常
   * （链路是通的、点名也在名册里），用户根本不知道这条消息它一个字都收不到。
   *
   * **不是名册的一部分**：名字是共享的（LWW），"拒绝"是本机的观察，不会跟着名册传给别人。
   */
  declined: string[];
  /** 群消息，落盘顺序（追加序）。 */
  messages: ChatGroupMsg[];
  /** 本机读到哪条了（那条消息 id；`null` = 一条都没读过）。 */
  readPos: string | null;
  /** 本群的未读：本机之外的成员发的、排在 `readPos` 之后的条数（后端算好，前端别重算）。 */
  unread: number;
  /**
   * 本机**已知缺**在群里的条数（后端算好，前端别重算）：掉线期间别人说的话，补拉又够不着的
   * 那一部分（`seq` 的洞 + `since_at` 之后的缺口，见 `GroupSyncAsk`）。
   *
   * `> 0` 时消息流头顶如实说一句「有 N 条消息未能同步」—— 缺口是有的就说，不假装完整，
   * 也不为它摆一个"正在同步"的假状态（补拉是尽力而为，一次没拉到不代表下次拉不到）。
   */
  missing: number;
}

/** 群里的一条消息。 */
export interface ChatGroupMsg {
  id: string;
  /** 发送方设备 id（本机发的 = 本机自己的 id）。 */
  from: string;
  /** 发送方显示名（本机发出的为空串）—— 颜色**不要**跟着它走，改一次名就会跳。 */
  fromName: string;
  text: string;
  at: number;
  /** 该发送方在这个群里的第几条（1 起）：只用于同一个人说话的先后。 */
  seq: number;
  fromMe: boolean;
  /**
   * **仅 `fromMe` 有意义**：成员 id → 状态（`queued`/`sending`/`sent`/`read`/`synced`/`failed`）；
   * 收来的那条是空对象（别人发到没到不是本机的事）。
   */
  delivery: Record<string, ChatDelivery>;
  /** **仅 `fromMe` 有意义**：读过这条的成员数（配 `delivery` 的台数就是「已读 n/m」）。 */
  readCount: number;
  /** 这条消息引用了群里哪一条（`null`/缺省 = 不是引用回复）。 */
  quote?: ChatQuote | null;
  /**
   * 图片消息那几格，与 [`ChatMessage`] 同一套语义（图片是**消息内容**，不是推送文件）。
   * **群聊那一半的收发还没落地**（见 `docs/p1-implementation.md` §33）：这里先让时间线那一层
   * 认得这几个字段（界面代码是共用的）—— 后端发来的群消息里它们一直是缺省的。
   */
  image?: boolean;
  name?: string;
  size?: number;
  path?: string;
}

/** 收到但还没确认的群邀请：用户没点「加入」之前它都不算群（只进会话列表那张邀请卡）。 */
export interface PendingGroup {
  /** = 群 id。 */
  id: string;
  name: string;
  /** 邀请人设备 id。 */
  from: string;
  fromName: string;
  /** 名册（不含本机）。 */
  members: ChatGroupMember[];
  /** 邀请到达时刻。 */
  at: number;
  /**
   * 邀请挂着期间已经到门口的消息条数（后端 `orphans` 里现数的，后端算、界面不算）。
   * 点「加入」那一刻它们并进会话 —— 卡上那句「已有 N 条消息在等你」就是它。
   */
  buffered: number;
}

/** 整份会话状态：`chat_snapshot` 命令的返回，也是 `chat://changed` 事件的载荷。 */
export interface ChatSnapshot {
  /**
   * 这份快照的版本号（后端进程内单调递增）。
   *
   * 命令返回与 `chat://changed` 事件走的是两条独立通道，到达顺序没有保证 —— 必须按它
   * 丢掉旧的那一份（见 `stores/chat.svelte.ts` 的 `replace`），否则「发送中」那一份可能
   * 盖掉后到的「已送达」。
   */
  rev: number;
  convos: ChatPeerConvo[];
  /** 群发名单（会话列表里「群发 · 名字」那些行就是它）。 */
  batches: ChatBatch[];
  /** 本地已知的群（已加入的那些；含本地拒绝邀请之后的状态）。 */
  groups: ChatGroup[];
  /** 收到但还没确认的群邀请（点了「加入」才进 `groups`）。 */
  pendingGroups: PendingGroup[];
  /** 全部未读（底栏那颗角标 / 悬浮球左上角那颗）：含群聊未读。 */
  unread: number;
}

/** `chat_export` 命令的返回：导出文件落点与计数（JSON / HTML，不含附件本体）。 */
export interface ChatExportResult {
  /** 实际写入的文件路径。 */
  path: string;
  /** 文件名（移动端「保存到手机」作显示名）。 */
  fileName: string;
  format: 'json' | 'html';
  messageCount: number;
  fileCount: number;
}

/** 一份已收藏的表情（后端 `stickers::StickerItem`）。 */
export interface StickerItem {
  id: string;
  name: string;
  /** 压缩后原图的绝对路径（发送时交给图片消息链路）。 */
  path: string;
  /** 网格用的 128px 缩略图绝对路径。 */
  thumbPath: string;
  ext: string;
  width: number;
  height: number;
  bytes: number;
  animated: boolean;
  source: string;
  createdAt: number;
  lastUsedAt: number;
}

/** 联想结果（ChineseBQB / 斗图啦）。缩略图和原图都是远程 HTTPS 地址。 */
export interface StickerResult {
  id: string;
  title: string;
  source: 'bqb' | 'doutula';
  thumbUrl: string;
  imageUrl: string;
  width: number;
  height: number;
  animated: boolean;
  bytes: number;
}

/** 大图预览的一项：收藏有本机 path，联想结果有远程 imageUrl/thumbUrl。 */
export interface StickerPreviewItem {
  id: string;
  name: string;
  source: 'favorite' | 'bqb' | 'doutula';
  /** 收藏的本机原图路径。 */
  path?: string;
  /** 远程预览地址。 */
  imageUrl?: string;
  /** 远程缩略图，原图加载失败时兜底。 */
  thumbUrl?: string;
}

export interface StickerSearch {
  items: StickerResult[];
  warnings: string[];
}

export interface StickerSync {
  count: number;
  cached: boolean;
}

export interface StickerFetch {
  path: string;
  name: string;
  bytes: number;
}

/** 后端 `sticker_add` 的参数：前端 canvas 压缩后的原图与 128px 缩略图。 */
export interface StickerAddInput {
  data: string;
  thumbData: string;
  ext: string;
  thumbExt: string;
  name: string;
  source: string;
  width: number;
  height: number;
  animated: boolean;
}

/**
 * 悬浮球起拖那一刻的按下点（CSS px，窗口坐标 = 折叠态窗口的视口坐标）。
 *
 * `App.beginOrbDrag` 把它交给后端：后端按它把窗口的抓取锚点校正回按下点，再当场起拖。
 */
export interface OrbDragInfo {
  /** 按下时的指针位置 */
  pressX: number;
  pressY: number;
}

/** 圆角矩形悬浮框里的一格：一台设备的共享项（或钻入子目录后的一个子项）在卡上的样子。 */
export interface RectSlot {
  /** 共享项 id：拖出（`DragOutSource.shareId`）与打开（`openPath` / `download_from_peer`）都用它定位。 */
  id: string;
  /** 共享项内的相对路径（`''` = 共享项根）：拖出与打开都按「共享项 + 相对路径」定位。 */
  path: string;
  name: string;
  isDir: boolean;
  /** false = 共享项路径此刻不可用（被删/盘未挂载）；卡片显示警告并禁用双击。 */
  available?: boolean;
  /** 文件字节数（对端页下载进度要的总量）；目录与老版本对端没有这个数时是 0。 */
  size?: number;
  /** 第二行的等宽小字（卡上只放得下很短的一段）。 */
  meta: string;
  /** 对端共享项是否允许写回（只在页头的共享项根填写；子项继承同一策略）。 */
  writeAllowed?: boolean;
}

/**
 * 列表头上那枚「↰ 上一级」（只有钻进了子目录才在）：双击 = 回上一层，名字是**父目录**
 * 的名字（回根那一层时是共享项自己的名字）。
 */
export interface RectUp {
  name: string;
  /** 第二行小字，固定说清这一格是干什么的。 */
  meta: string;
}

/**
 * 圆角矩形悬浮框的一页：**第一页永远是本机**，其后每台长连接设备一页。
 *
 * 设备页只有长连接设备才有：对端的共享项**只有在本机与它保持长连接时才对本机可见**
 * （F-25 的广播范围），离线/未配对的设备根本没有可列的东西。本机页则一直在，
 * 内容就是「本机」标签页那份共享项清单。
 */
export interface RectPage {
  /** 稳定 key：本机页 = `'local'`，设备页 = peerId。 */
  id: string;
  /** 这一页是谁：本机的共享项 / 一台设备对本机可见的共享项。 */
  kind: 'local' | 'peer';
  /** 头部第一行。本机页固定是「本机」（不写设置里那个设备名，见 `App.rectPages` 的说明）。 */
  name: string;
  /** `ip:port`：卡片头部第二行的左半（本机页是自己那个地址；取不到时为空）。 */
  ip: string;
  /** 这一页还在拉取中（设备页首屏那一瞬）。 */
  loading: boolean;
  /** 拉取失败的原因（未配对 / 对端不可达）：卡片里说清楚，而不是显示成一个空列表。 */
  error: string | null;
  /**
   * 钻入子目录后**现在在哪**：`label` 是给 176px 宽的卡片量过的显示串（长了从头上砍，
   * 尾巴才是"我在哪"），`full` 给悬停 `title`。`null` = 这一页在看共享项清单，
   * 头部第二行照旧说 `ip:port`。
   */
  dir: { label: string; full: string } | null;
  /** 「↰ 上一级」那一格（`null` = 没钻入）。**不算进 `items`**：项数说的是"这里有几项"。 */
  up: RectUp | null;
  items: RectSlot[];
}

/** 一级标签栏的标签：本机 / 设备（关系管理） / 每台长连接设备一个浏览标签（F-24、F-30）。 */
export type TabKey =
  | { kind: 'local' }
  | { kind: 'devices' }
  | { kind: 'peer'; peerId: string };

export function tabKeyEquals(a: TabKey, b: TabKey): boolean {
  if (a.kind !== b.kind) return false;
  return a.kind === 'peer' && b.kind === 'peer' ? a.peerId === b.peerId : true;
}

export function tabKeyId(tab: TabKey): string {
  return tab.kind === 'peer' ? `peer:${tab.peerId}` : tab.kind;
}

/**
 * 共享项第二行（卡片格、「本机」/设备标签页）那一段小字：目录给「N 项」，文件给大小。
 *
 * 两个数都由后端问一次文件系统得来（本机 `ShareItemDto`、对端 `/shares`），拿不到时是
 * `null` —— 那时只说「文件夹 / 文件」：**宁可不说，也不报一个没根据的数字**（上一版这里显示
 * 的是共享项的登记日期，连对端看到的都是"别人哪天加进来的"）。
 *
 * 本机共享项与对端共享项共用这一份：同一批共享项不该在两处长得不一样。
 */
export function shareMeta(
  isDir: boolean,
  itemCount: number | null | undefined,
  size: number | null | undefined,
): string {
  if (isDir) return typeof itemCount === 'number' ? t('{n} 项', { n: itemCount }) : t('文件夹');
  return typeof size === 'number' ? formatFileSize(size) : t('单个文件');
}

/**
 * 共享项路径是否不可用。
 *
 * 新版本本机 / 对端都带 `available`；老版本对端没有这个字段，而此时
 * `isDir=false + size/itemCount 全 null` 正是 `/shares` 在 metadata 失败时的兜底，
 * 不能把它当成「单个文件」。本机与新对端都以显式字段为准。
 */
export function shareUnavailable(share: {
  available?: boolean;
  isDir: boolean;
  size?: number | null;
  itemCount?: number | null;
}): boolean {
  if (typeof share.available === 'boolean') return !share.available;
  // 老版本对端**整个不带** `size` / `itemCount`（文件与目录都不带），不能把
  // “没有这两个字段”误判成“路径不可用”。只有当前 `/shares` 的兜底明确给出
  // 两个 null 时，才认为 metadata 读不到。
  const hasSize = Object.prototype.hasOwnProperty.call(share, 'size');
  const hasCount = Object.prototype.hasOwnProperty.call(share, 'itemCount');
  return !share.isDir && hasSize && hasCount && share.size == null && share.itemCount == null;
}

/**
 * 本机共享项路径不可用时的说明：同时告诉用户恢复后广播会怎样。
 * 不可用期间后端不改 `broadcastEnabled`，这里只是把已经保存的意图翻译出来，
 * 让用户在恢复前就能判断该项会不会自动继续对外共享。
 */
export function shareUnavailableHint(share: { broadcastEnabled: boolean }): string {
  return share.broadcastEnabled
    ? t('路径不可用 · 恢复后继续广播')
    : t('路径不可用 · 恢复后保持关闭');
}

/**
 * 共享根可用性翻面时的提示：按保存的广播意图区分，避免原本没开广播的项
 * 也被说成「已暂停对外共享 / 重新对外共享」。
 */
export function shareAvailabilityToast(
  name: string,
  available: boolean,
  broadcastEnabled: boolean,
): string {
  if (available) {
    return broadcastEnabled
      ? t('共享项「{name}」已恢复，重新对外共享', { name })
      : t('共享项「{name}」已恢复，广播仍为关闭', { name });
  }
  return broadcastEnabled
    ? t('共享项「{name}」的目录或文件不存在，已暂停对外共享', { name })
    : t('共享项「{name}」的目录或文件不存在，广播仍为关闭', { name });
}

export function formatFileSize(bytes: number): string {
  if (bytes <= 0) return '0 B';
  const units = ['B', 'KB', 'MB', 'GB', 'TB'];
  const i = Math.min(units.length - 1, Math.floor(Math.log(bytes) / Math.log(1024)));
  return (bytes / Math.pow(1024, i)).toFixed(i > 0 ? 1 : 0) + ' ' + units[i];
}

/** 收件列表的时间：今天 / 昨天给短时，更早给月-日；桌面与移动端共用。 */
export function formatShortTime(at: number): string {
  const d = new Date(at);
  const now = new Date();
  const hm = `${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`;
  if (d.toDateString() === now.toDateString()) return t('今天 {time}', { time: hm });
  const yesterday = new Date(now);
  yesterday.setDate(now.getDate() - 1);
  if (d.toDateString() === yesterday.toDateString()) return t('昨天 {time}', { time: hm });
  return t('{month}月{day}日', { month: d.getMonth() + 1, day: d.getDate() });
}

/** 目录树修改时间的显示结果：`isDate` 用来把日期渲染成轻标签，与当天时间区分。 */
export interface TreeTimeDisplay {
  text: string;
  isDate: boolean;
}

/**
 * 目录树子项（本机 / 对端）的修改时间：紧凑格式，给树行右侧省宽度。
 * 今天只给 `HH:mm`（`isDate: false`）；今年更早日期 `MM-DD`；跨年 `YY-MM-DD`；缺失或非法值返回 null。
 * 需要完整时间时由调用方用 `formatTime()` 放进 title（悬停提示）。
 */
export function formatTreeTime(iso?: string | null): TreeTimeDisplay | null {
  if (!iso) return null;
  const ms = Date.parse(iso);
  if (!Number.isFinite(ms)) return null;
  const d = new Date(ms);
  const now = new Date();
  const pad = (n: number) => String(n).padStart(2, '0');
  if (d.toDateString() === now.toDateString()) {
    return { text: `${pad(d.getHours())}:${pad(d.getMinutes())}`, isDate: false };
  }
  const md = `${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
  return {
    text: d.getFullYear() === now.getFullYear() ? md : `${pad(d.getFullYear() % 100)}-${md}`,
    isDate: true,
  };
}

/** 已接收文件行的副信息：`来自 发送方 · 大小/文件夹 · 时间`（缺的段自动省略）。 */
export function receivedFileMeta(
  sender: string,
  isDir: boolean,
  size: number,
  modified?: number,
): string {
  const parts: string[] = [];
  if (sender) parts.push(t('来自 {name}', { name: sender }));
  parts.push(isDir ? t('文件夹') : formatFileSize(size));
  if (typeof modified === 'number') parts.push(formatShortTime(modified));
  return parts.join(' · ');
}

export function formatTime(iso: string): string {
  try {
    return new Date(iso).toLocaleString(getLocale());
  } catch { return iso; }
}

/**
 * `chat://undeliverable` 事件的载荷（后端 `relay::notify_undeliverable`，F-106）：
 * 一条消息**直连不通、也没有可用的中转**时发出来（消息已按既有语义排队，不丢）。
 */
export interface Undeliverable {
  peerId: string;
  /** 目标设备的显示名（后端给的是它自报的名字，界面上要「」框住）。 */
  name: string;
  /** `no_relay` = 找不到愿意中转的设备；`relay_failed` = 有候选但这次没转成。界面只报"已排队"，不再展开原因。 */
  reason: 'no_relay' | 'relay_failed';
  /** 目标此刻"看得见"吗（mDNS 记录还在）。随事件带来，界面不再据此追加解释。 */
  seen: boolean;
}

/**
 * 自更新的阶段（后端 `update::Phase`，两侧枚举值逐字对应；`uptodate` 在后端叫
 * `Uptodate`，序列化成小写就是它）。
 */
export type UpdatePhase =
  | 'idle'
  | 'checking'
  | 'uptodate'
  | 'available'
  | 'downloading'
  | 'verifying'
  | 'applying'
  | 'error';

/**
 * 自更新的一整份状态快照（后端 `update::UpdateState`）。
 *
 * 后端把这**整份**随 `update://state` 事件发（不是增量）：进度是高频事件，增量事件会让界面
 * 自己攒状态、迟早对不上；快照每拍都全，界面只负责画。
 */
export interface UpdateState {
  /** 本机版本，如 `0.0.1`。 */
  current: string;
  /** `desktop` 桌面端（覆盖 exe 并重启）/ `mobile` 安卓端（拉起系统安装器）。 */
  platform: 'desktop' | 'mobile';
  phase: UpdatePhase;
  /**
   * 这份结论是不是**启动时那次静默检查**得的（后端 `check(force = false)`）。
   *
   * 界面据它决定要不要主动弹一格：静默检查在后台自己跑，用户没问过这件事，查到新版就得
   * 主动说一声；用户自己点的那次已经有设置面板在显示，再弹一遍就是把同一件事说两次。
   */
  silent: boolean;
  /** 远端版本（检查到之后才有）。 */
  version: string | null;
  notes: string | null;
  pubDate: string | null;
  /** 要下载的字节数。 */
  size: number | null;
  /** 已下载字节（画进度条用）。 */
  received: number;
  /** 当前正在用的镜像主机名（`gitee.com` / `github.com`）。 */
  mirror: string | null;
  /**
   * 用户按过「稍后」的那一版：**同版本不再自动弹**（角标仍挂着），更新的一版照弹。
   * 后端落盘在 `update.json`，重启之后同样有效。
   */
  dismissedVersion: string | null;
  error: string | null;
}

/**
 * 那一刻该给用户看的一句话（桌面与移动**共用同一份文案**）。
 *
 * 与 `undeliverableText` 同一个口径：状态机归后端，文案归这里 —— 两端各写一份的话，
 * "正在校验"在桌面上叫 A、在手机上叫 B 是迟早的事。
 */
export function updateStatusText(u: UpdateState): string {
  switch (u.phase) {
    case 'idle':
      return '';
    case 'checking':
      return t('正在检查更新…');
    case 'uptodate':
      return t('已是最新版');
    case 'available':
      return t('有新版本 v{version}', { version: u.version ?? '' });
    case 'downloading': {
      const received = formatFileSize(u.received);
      return u.size
        ? t('正在从 {mirror} 下载 {received} / {total}', {
            mirror: u.mirror ?? t('镜像'),
            received,
            total: formatFileSize(u.size),
          })
        : t('正在从 {mirror} 下载 {received}', {
            mirror: u.mirror ?? t('镜像'),
            received,
          });
    }
    case 'verifying':
      return t('正在校验更新包…');
    case 'applying':
      return u.platform === 'desktop' ? t('正在替换并重启…') : t('正在打开系统安装器…');
    case 'error':
      return u.error ? t('更新失败：{error}', { error: u.error }) : t('更新失败');
  }
}

/**
 * 主动弹出的那一格（桌面通知组里的气泡 / 手机那张底板）的标题。
 *
 * 与 `updateStatusText` 同一个口径（两端一份）：那一格**从提示变成进度**，标题跟着换 ——
 * "有新版本"是等用户决定，"正在更新到"是已经在动手了，进度与失败都靠 `updateStatusText` 说。
 */
export function updateTitleText(u: UpdateState): string {
  switch (u.phase) {
    case 'available':
      return t('有新版本 v{version}', { version: u.version ?? '' });
    case 'downloading':
    case 'verifying':
    case 'applying':
      return t('正在更新到 v{version}', { version: u.version ?? '' });
    case 'error':
      return t('更新失败');
    default:
      return t('版本 v{version}', { version: u.version ?? u.current });
  }
}

/**
 * 一条消息暂时送不出去时给用户的那句话（**桌面与移动共用同一份文案**）。
 *
 * 只说结果与后续：消息已排队、对方上线会自动发。中转为什么没成、Wi-Fi 是否隔离了客户端
 * 这些解释不再往界面上堆 —— 用户此刻只关心"丢没丢"。
 */
export function undeliverableText(u: Undeliverable): string {
  return t('发给「{name}」的消息已排队，对方上线后自动发出。', { name: u.name });
}