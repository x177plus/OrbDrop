<script lang="ts">
  import { onMount, tick } from 'svelte';
  import { open as openDialog } from '@tauri-apps/plugin-dialog';
  import { clearShareTrash, listShareTrash, wipeCredentials, relayTraffic, setLanguage } from '$lib/api';
  import { t, setLanguagePreference, adoptLanguagePreference, normalizePreference, type Locale } from '$lib/i18n.svelte';
  import Hint from '$lib/components/Hint.svelte';
  import LanguageSelect from '$lib/components/LanguageSelect.svelte';
  import { stickyHead } from '$lib/stickyHead';
  import UpdateNotes from '$lib/components/UpdateNotes.svelte';
  import Logo from '$lib/components/Logo.svelte';
  import GitHubMark from '$lib/components/GitHubMark.svelte';
  import Icon from '$lib/components/Icon.svelte';
  import ShortcutRecorder from '$lib/components/ShortcutRecorder.svelte';
  import { openProjectAndroidDownload, openProjectGitHub, openProjectWebsite } from '$lib/project';
  import { getSettings, loadSettings, updateSettings } from '$lib/stores/settings.svelte';
  import { getBlockedDevices, getDevices, loadDevices } from '$lib/stores/devices.svelte';
  import { clipboardSyncState } from '$lib/stores/clipboardSync.svelte';
    import {
    getLocalSendStatus,
    localSendStatusView,
    refreshLocalSendStatus,
    retryLocalSendNow,
    setLocalSendEnabled,
  } from '$lib/stores/localsend.svelte';
  import { fileManagerLabel, isMac, platform } from '$lib/stores/platform.svelte';
  import * as upd from '$lib/stores/update.svelte';
  import * as fw from '$lib/stores/firewall.svelte';
  import { formatFileSize, updateStatusText } from '$lib/types';
  import type { AppSettings, OrbShape, RectPage, RelayTraffic } from '$lib/types';
  import Orb from '$lib/components/Orb.svelte';
  import RectOrb from '$lib/components/RectOrb.svelte';

  /**
   * 缩略图里的示例数据：**真组件 + 像样的一段内容**（设备名 / 地址 / 项数 / 条目名与元信息），
   * 这样缩略图不只说明"这是张卡片"，还说明**卡片上都有什么、怎么排**。数据只是示意，不与本机
   * 真实设备相关；项数由组件按 `items.length` 自己算，角标数字由 `notifCount` / `deviceCount` 给。
   * 三页是因为**只有一页时分页点整列不画**：要看全分页点，缩略图就得有得翻。
   */
  const PREVIEW_PAGES: RectPage[] = $derived([
    {
      id: 'local', kind: 'local', name: t('本机'), ip: '192.168.1.23:3890',
      loading: false, error: null, dir: null, up: null,
      // 目录在前、文件在后：两种图标（文件夹 / 文件）与两档元信息（「N 项」/ 大小）都能看到
      items: [
        { id: 'preview-1-a', path: '', name: t('项目资料'), isDir: true, meta: t('{n} 项', { n: 18 }) },
        { id: 'preview-1-b', path: '', name: t('设计素材'), isDir: true, meta: t('{n} 项', { n: 7 }) },
        { id: 'preview-1-c', path: '', name: t('报告.pdf'), isDir: false, meta: '2.4 MB' },
        { id: 'preview-1-d', path: '', name: t('截图'), isDir: true, meta: t('{n} 项', { n: 32 }) },
        { id: 'preview-1-e', path: '', name: t('安装包.exe'), isDir: false, meta: '86 MB' },
      ],
    },
    {
      id: 'preview-2', kind: 'peer', name: t('书房·台式机'), ip: '192.168.1.42:3890',
      loading: false, error: null, dir: null, up: null,
      items: [
        { id: 'preview-2-a', path: '', name: t('资料'), isDir: true, meta: t('{n} 项', { n: 12 }) },
        { id: 'preview-2-b', path: '', name: t('合同.docx'), isDir: false, meta: '96 KB' },
        { id: 'preview-2-c', path: '', name: t('备份.zip'), isDir: false, meta: '640 MB' },
      ],
    },
    {
      id: 'preview-3', kind: 'peer', name: 'NAS', ip: '192.168.1.9:3890',
      loading: false, error: null, dir: null, up: null,
      items: [
        { id: 'preview-3-a', path: '', name: t('影音库'), isDir: true, meta: t('{n} 项', { n: 240 }) },
        { id: 'preview-3-b', path: '', name: t('照片'), isDir: true, meta: t('{n} 项', { n: 1280 }) },
      ],
    },
  ]);

  let {
    open = false,
    embedded = false,
    onClose,
    onToast,
    onOpenBlockedDevices,
    onOpenClipboardSync,
    onOpenShareTrash,
  }: {
    open?: boolean;
    embedded?: boolean;
    onClose: () => void;
    onToast: (msg: string) => void;
    onOpenBlockedDevices: () => void;
    onOpenClipboardSync?: () => void;
    /** 打开全局「共享项回收站」弹窗（设置节里的「查看全部…」）。 */
    onOpenShareTrash?: () => void;
  } = $props();

  // Local form state
  let port = $state(3890);
  let downloadDir = $state('');
  /**
   * 推送接收是否再放一层 `<发送方名>/`（后端 `AppSettings.deviceSubdir`，**默认开**，S-12）。
   *
   * 开着 = 对端推来的东西落在 `<下载目录>/<发送方名>/…` 下：两台设备推同名文件不会互相
   * 顶掉、一批东西能按来源整体看/整体清、接收需要同意的推送时那颗目录框只把"根的里面
   * 一个自己的目录"授权出去。关掉 = 和手动下载的文件落到同一层。
   */
  let deviceSubdir = $state(true);
  /**
   * 已配对但**当前没有长连接**的设备推送是否也免确认自动收（后端
   * `AppSettings.autoAcceptPaired`，**默认关**）。已配对且长连接在线的设备始终自动收，
   * 不受这颗开关影响；这颗开关是"没有长连接"那一档的额外放行。
   */
  let autoAcceptPaired = $state(false);
  let downloadMode = $state<'Direct' | 'AskEachTime'>('AskEachTime');
  let deviceName = $state('');
  /** 界面语言（具体语言，没有「跟随系统」）。改它 = 立刻生效并落盘（不等「保存」）。 */
  let languagePref = $state<Locale>(normalizePreference(null));
  let autoStart = $state(true);
  /** Windows 防火墙状态（N-06，仅 Windows 有）：状态与授权动作都归 `fw` store。 */
  let firewall = $derived(fw.getFirewallStatus());
  let firewallBusy = $derived(fw.isFirewallBusy());
  /**
   * 全局显隐快捷键（后端 `AppSettings.toggleShortcut`，F-03）：空串 = 禁用。
   *
   * 与其它设置项不同，它**不参与 `update_settings` 的整份保存**：注册是系统动作，
   * 要「先注册成功再落盘、失败保留旧键」，见 `ShortcutRecorder` 与后端 `shortcut::set`。
   */
  let toggleShortcut = $state('');
  /** 全局快捷键是否注册成功：由 `ShortcutRecorder` 回写，画在「全局快捷键」标题行右侧。 */
  let shortcutActive = $state(false);
  /**
   * 新添加的目录/文件默认开播（后端 `AppSettings.autoBroadcastNew`，默认关）。
   * 只影响之后新登记的共享项，已在列表里的开关不受影响。
   */
  let autoBroadcastNew = $state(false);
  /**
   * 本地候选不足时是否联网用斗图啦补足（后端 `AppSettings.stickerSuggestEnabled`，**默认关**）。
   *
   * 本地 ChineseBQB 始终可用，不受这颗开关影响；关着时只是不把输入发给任何站点。
   */
  let stickerSuggestEnabled = $state(false);
  /**
   * 允许本机替别人中转（后端 `AppSettings.allowRelay` + `groupRelay`，**默认开**）。
   *
   * **一个开关管住"本机替别人做事"的两条路**：① 替其它设备盲转字节（两台设备单播不通但
   * 都连得上本机时，本机替它们搬字节，两端 TLS 端到端不变、本机看不到内容）；② 替够不着的
   * 同群成员转一份群消息（最多 3 跳）。代价都是本机的上行带宽 —— 但**首次启动就是开的**
   * （见后端 `Config::default`）：装上就能当锚点，不必先翻设置；不想出这笔开销再关掉。
   *
   * 「记住并自动复用跨网段中转」（`relayMemory`）不在这颗开关里：它不替别人做事、也不向对端
   * 暴露本机的新能力，只是本机自己的选路提示，**默认开、不给控制**（保存时一律写成开）。
   */
  let relay = $state(true);
  /**
   * 支持 LocalSend v2.2 协议（后端 `AppSettings.localsendEnabled`，**默认关**）。
   *
   * 开着且本机在线：监听 UDP 53317、收发 LocalSend 公告、提供 `/api/localsend/*` 路由，
   * 设备列表多出 LocalSend 行。离线时自动停（socket 关掉、路由 503）。LocalSend 设备
   * 不配对、不进聊天群，只走 direct 会话：文本/图片可自动接收，普通文件仍要确认。
   */
  let localsendEnabled = $state(
    getLocalSendStatus()?.enabled ?? getSettings()?.localsendEnabled ?? false,
  );
  /** LocalSend 开关的命令还没返回（防连点）。 */
  let localSendBusy = $state(false);
  const localSendStatus = $derived(getLocalSendStatus());
  const localSendView = $derived(localSendStatusView(localSendStatus));
  /** 状态行的颜色：绿=正常，琥珀=降级，红=发现没起来，灰=离线暂停。 */
  function localSendTone(tone: 'ok' | 'warn' | 'error' | 'muted'): string {
    switch (tone) {
      case 'ok':
        return 'var(--ok)';
      case 'warn':
        return 'var(--warn)';
      case 'error':
        return 'var(--danger)';
      default:
        return 'var(--muted)';
    }
  }
  /** 本机替别人中转的累计流量（`relay_traffic`）：只读的用量记录，打开面板时现拉。 */
  let traffic = $state<RelayTraffic | null>(null);
  /**
   * 接收推送时一次跑几路传输（后端 `AppSettings.transferWorkers`，默认 4，取值域 1..=8）。
   */
  let transferWorkers = $state(4);
  /** 大文件的分块大小（MB，后端 `AppSettings.transferBlockMb`，默认 4，取值域 1..=32）。 */
  let transferBlockMb = $state(4);
  /** 共享项回收站设置（后端 `AppSettings.shareTrash*`）。 */
  // 容量默认值与后端 `default_share_trash_max_mb()` 一致：Android 256 MB，其余 1024 MB。
  const defaultShareTrashMaxMb = () => (platform().os === 'android' ? 256 : 1024);
  let shareTrashEnabled = $state(true);
  let shareTrashMaxMb = $state(defaultShareTrashMaxMb());
  let shareTrashMaxEntries = $state(200);
  let shareTrashRetentionDays = $state(7);
  let trashUsage = $state<{ count: number; bytes: number; maxBytes: number; maxEntries: number } | null>(null);
  let trashClearing = $state(false);
  let trashClearArmed = $state(false);
  let bcExePath = $state('');
  /** 是否显示悬浮窗：false = 纯托盘模式（启动/收起时隐藏主窗口到托盘，不渲染悬浮球/卡片）。 */
  let showOrb = $state(true);
  /** 折叠态悬浮形态：圆球（现有的 62px 球）/ 圆角矩形悬浮框（设备分页卡片）。 */
  let orbShape = $state<OrbShape>('circle');
  /**
   * 自动保存：**没有「保存设置」这颗按钮**。离散控件（开关 / 单选 / 悬浮形态）改完立刻落盘；
   * 文本输入在失焦或回车时落盘（端口会重启 HTTP 服务，不能每敲一个字就提交）；关闭面板时
   * 把仍在编辑的那一格一起提交。
   *
   * `saving` = 有一趟 `update_settings` 在飞；这期间的改动由 `saveAgain` 排队，等这一趟回来
   * 立刻再发一趟（带的是最新值），保证最后一次改动一定落盘。
   */
  let saving = $state(false);
  let saveAgain = false;
  /** 文本输入正在编辑（还没失焦）：关闭面板时用它决定要不要补一次提交。 */
  let textDirty = false;
  /** 标题栏的状态：只有保存失败需要露面（自动保存本身不提示）。 */
  let saveState = $state<'idle' | 'saving' | 'error'>('idle');
  /** 滚动区还在下面有内容时画一道底部渐隐；滚到底就撤掉（不留永久阴影）。 */
  let bodyEl = $state<HTMLDivElement | null>(null);
  let moreBelow = $state(false);
  /** 「手机端下载」二维码弹层：fixed 定位，避免被设置滚动容器裁切；hover / 聚焦打开。 */
  let qrOpen = $state(false);
  let qrReady = $state(false);
  let qrPlacement = $state<'above' | 'below'>('above');
  let qrStyle = $state('');
  let qrWrap: HTMLDivElement | undefined = $state();
  let qrEl: HTMLDivElement | undefined = $state();

  /**
   * 设置页是按标签**条件渲染**的：从别的页切回来时组件是新建的，`orbShape` 等表单状态
   * 会先取默认值，等 `reloadForm()` 那趟 IPC 回来才换成保存的那一档 —— 悬浮形态会先画
   * 圆球再跳到真实选项。Store 里已经有设置时，这里同步灌一遍，首帧就落在真实选项上。
   * 还没读完（首次启动）就保持默认，下面的 `reloadForm` 会补齐。
   */
  const cachedSettings = getSettings();
  if (cachedSettings) applySettings(cachedSettings);

  /**
   * 判断滚动区还能不能继续往下滚。阈值 2px 是给缩放 / 圆整误差留的余量：
   * `scrollTop + clientHeight === scrollHeight` 在 125% DPI 下偶尔会差 0.x px，
   * 严格相等会让渐隐在真正的底部一闪一闪。
   */
  function updateMoreBelow(): void {
    const el = bodyEl;
    if (!el) return;
    moreBelow = el.scrollHeight - el.scrollTop - el.clientHeight > 2;
  }

  /** 在按钮上方紧贴定位「手机端下载」二维码（按弹层实际高度算，空间不够才放下方）。 */
  function placeMobileQr(): void {
    const btn = qrWrap?.querySelector('button');
    if (!btn) return;
    const r = btn.getBoundingClientRect();
    const W = qrEl?.offsetWidth || 196;
    const H = qrEl?.offsetHeight || 218;
    const gap = 8;
    const edge = 8;
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    const left = Math.max(edge, Math.min(vw - W - edge, r.right - W));
    let top = r.top - H - gap;
    let placement: 'above' | 'below' = 'above';
    if (top < edge) {
      const below = r.bottom + gap;
      if (below + H <= vh - edge) {
        top = below;
        placement = 'below';
      } else {
        top = Math.max(edge, vh - H - edge);
      }
    }
    const arrowX = Math.max(14, Math.min(W - 14, r.left + r.width / 2 - left));
    qrPlacement = placement;
    qrStyle = `left:${Math.round(left)}px;top:${Math.round(top)}px;--qr-arrow:${Math.round(arrowX)}px;`;
  }
  async function showMobileQr(): Promise<void> {
    if (qrOpen) return;
    qrOpen = true;
    qrReady = false;
    await tick();
    if (!qrOpen) return;
    placeMobileQr();
    qrReady = true;
  }
  function hideMobileQr(): void {
    qrOpen = false;
    qrReady = false;
  }
  /** 「清空全部凭据」的二次确认：点一下变成确认条，再点才真删。 */
  let wipeArmed = $state(false);
  let wiping = $state(false);
  const blocked = $derived(getBlockedDevices());
  const clipPeers = $derived(getDevices().filter((d) => d.transport !== 'localsend' && d.paired && d.connected));
  const clipOn = $derived(clipPeers.filter((d) => clipboardSyncState(d.id) !== 'off').length);
  /** 「检查更新」这颗按钮按住期间（后端在跑，事件会先把状态推过来）。 */
  let checking = $state(false);

  /**
   * 自更新那一份状态：**不是设置项** —— 它不由 `update_settings` 写，也不参与 `save()`，
   * 归后端的 `update::UpdateState` 管（事件 `update://state` 推过来）。这里只读它来画。
   */
  const update = $derived(upd.getUpdateState());
  /** 后端正在忙（检查/下载/校验/落地）：重复点没有意义，按钮按住。 */
  const updateBusy = $derived(
    update != null && ['checking', 'downloading', 'verifying', 'applying'].includes(update.phase),
  );
  /** 下载进度百分比（不知道总长时是 0，界面退化成"已下载多少"）。 */
  const updatePct = $derived(
    update?.size ? Math.min(100, Math.round((update.received / update.size) * 100)) : 0,
  );

  async function checkUpdateNow() {
    checking = true;
    try {
      await upd.checkUpdate(true);
    } catch (e: any) {
      // 检查失败是**用户主动要求的结果**，必须弹出来（启动那次静默检查失败是不弹的）。
      onToast(t('检查更新失败：{error}', { error: String(e) }));
    } finally {
      checking = false;
    }
  }

  async function installUpdateNow() {
    try {
      await upd.installUpdate();
    } catch (e: any) {
      console.error('Update install failed:', e);
      onToast(t('更新失败：{error}', { error: String(e) }));
    }
  }

  /** 用系统默认浏览器打开项目 GitHub 仓库；失败弹 toast（例如系统没有可用的浏览器关联）。 */
  async function openRepo() {
    try {
      await openProjectGitHub();
    } catch (e) {
      console.error('Open GitHub repo failed:', e);
      onToast(t('打开 GitHub 仓库失败：{error}', { error: String(e) }));
    }
  }

  /** 用系统默认浏览器打开 OrbDrop 官网；失败弹 toast。 */
  async function openWebsite() {
    try {
      await openProjectWebsite();
    } catch (e) {
      console.error('Open official website failed:', e);
      onToast(t('打开官网失败：{error}', { error: String(e) }));
    }
  }

  /** 用系统默认浏览器打开官网 Android 下载区。 */
  async function openMobileDownload() {
    try {
      await openProjectAndroidDownload();
    } catch (e) {
      console.error('Open Android download page failed:', e);
      onToast(t('打开下载页失败：{error}', { error: String(e) }));
    }
  }

  async function refreshTrashUsage() {
    try {
      const res = await listShareTrash();
      trashUsage = {
        count: res.totalCount,
        bytes: res.totalBytes,
        maxBytes: res.maxBytes,
        maxEntries: res.maxEntries,
      };
    } catch (e) {
      console.error('Load share trash usage failed:', e);
    }
  }

  async function clearTrashNow() {
    trashClearing = true;
    try {
      const n = await clearShareTrash(null);
      trashClearArmed = false;
      onToast(n > 0 ? t('已清空 {n} 条快照', { n }) : t('回收站已经是空的'));
      await refreshTrashUsage();
    } catch (e: any) {
      console.error('Clear share trash failed:', e);
      onToast(t('清空失败：{error}', { error: String(e) }));
    } finally {
      trashClearing = false;
    }
  }

  async function wipeNow() {
    wiping = true;
    try {
      const n = await wipeCredentials();
      wipeArmed = false;
      onToast(
        n > 0
          ? t('已清空 {n} 台设备的凭据，需重新配对', { n })
          : t('本机没有配对凭据'),
      );
    } catch (e: any) {
      console.error('Wipe credentials failed:', e);
      onToast(t('清空失败：{error}', { error: String(e) }));
    } finally {
      wiping = false;
    }
  }

  /**
   * 系统目录选择框，选**唯一**的落盘目录（手动下载 + 推送接收）。
   * 取消（含 Esc / 关窗）时 `open` 返回 null，此时保持原值不动。
   * `defaultPath` 传当前值：打开就落在当前目录，省掉一层层点。
   */
  async function pickDownloadDir() {
    try {
      const picked = await openDialog({
        title: t('选择下载目录'),
        directory: true,
        multiple: false,
        defaultPath: downloadDir || undefined,
      });
      const dir = Array.isArray(picked) ? picked[0] : picked;
      if (dir) {
        downloadDir = dir;
        scheduleSave();
      }
    } catch (e: any) {
      console.error('Pick directory failed:', e);
      onToast(t('打开目录选择框失败：{error}', { error: String(e) }));
    }
  }

  /**
   * 读一次"本机替别人中转了多少"（打开面板时、以及面板开着期间轮询）。
   * 它是**只读的用量记录**：不是设置项，不参与保存。
   */
  async function refreshTraffic() {
    try {
      traffic = await relayTraffic();
    } catch (e: any) {
      console.error('Relay traffic load failed:', e);
    }
  }

  /** 把后端那整份设置灌进表单（打开面板、或自动保存回来后）。 */
  function applySettings(s: AppSettings) {
    port = s.port;
    downloadDir = s.downloadDir;
    deviceSubdir = s.deviceSubdir;
    autoAcceptPaired = s.autoAcceptPaired;
    downloadMode = s.downloadMode;
    deviceName = s.deviceName;
    languagePref = normalizePreference(s.language);
    adoptLanguagePreference(s.language);
    autoStart = s.autoStart;
    toggleShortcut = s.toggleShortcut ?? '';
    autoBroadcastNew = s.autoBroadcastNew;
    stickerSuggestEnabled = s.stickerSuggestEnabled ?? false;
    relay = s.allowRelay || s.groupRelay;
    transferWorkers = s.transferWorkers;
    transferBlockMb = s.transferBlockMb;
    bcExePath = s.bcExePath ?? '';
    showOrb = s.showOrb !== false;
    orbShape = s.orbShape;
    shareTrashEnabled = s.shareTrashEnabled !== false;
    shareTrashMaxMb = s.shareTrashMaxMb ?? defaultShareTrashMaxMb();
    shareTrashMaxEntries = s.shareTrashMaxEntries ?? 200;
    shareTrashRetentionDays = s.shareTrashRetentionDays ?? 7;
  }

  /**
   * 打开面板时重读一次：设置页可能被标签切换重建，也可能一直挂着；只在 `onMount` 读的
   * 话，再次打开看到的还是上一次的值（含"上次改了、后端又被别处改了"这种分叉）。
   * 这里不碰 LocalSend 开关：它是立即生效的，不参与这套表单。
   */
  async function reloadForm() {
    await loadSettings();
    const s = getSettings();
    if (s) {
      applySettings(s);
      textDirty = false;
      saveState = 'idle';
    }
  }

  onMount(() => {
    // 订阅一次自更新状态（重复调用没有副作用）：设置面板是唯一能看到"有新版 / 下载进度"的地方。
    void upd.watchUpdate();
    void refreshLocalSendStatus();
    // Windows 防火墙状态（N-06）：面板每次挂载都重查一次（规则可能被系统/用户改动）。
    void fw.refreshFirewallStatus();
  });

  // 每次打开都重新灌一次（`open` 由面板外壳控制）。
  $effect(() => {
    if (!open) return;
    void reloadForm();
    void loadDevices().catch(console.error);
    void refreshTrashUsage();
  });

  /**
   * 底部渐隐的开关：滚动位置 + 内容高度变化都要重算。
   *
   * - `scroll` 由模板上的 `onscroll` 触发；
   * - `ResizeObserver` 管窗口/面板尺寸变化；
   * - `MutationObserver` 管"打开后异步长出来的行"（LocalSend 状态、更新说明、二次确认条），
   *   它们不改变外层尺寸，但会改 `scrollHeight`。
   *
   * 渐隐只在**下面确实还有内容**时出现；滚到底立刻撤掉，不留一条永久阴影。
   */
  $effect(() => {
    if (!open) {
      moreBelow = false;
      return;
    }
    const el = bodyEl;
    if (!el) return;
    let frame = 0;
    const recalc = () => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(updateMoreBelow);
    };
    const ro = new ResizeObserver(recalc);
    ro.observe(el);
    const mo = new MutationObserver(recalc);
    mo.observe(el, { childList: true, subtree: true, characterData: true });
    recalc();
    return () => {
      cancelAnimationFrame(frame);
      ro.disconnect();
      mo.disconnect();
    };
  });

  // 「中转流量」是**实时视图**：本机替别人搬的字节随时在涨（长连接中途也会涨）。而本组件从
  // 应用启动起就常驻 DOM，原先只在 `onMount` 读一次的话，用户打开设置看到的永远是**启动
  // 那一刻**的快照。中转没有可订阅的界面事件，面板开着时按 5s 轮询，关掉即停。
  $effect(() => {
    if (!open) return;
    void refreshTraffic();
    const t = setInterval(() => void refreshTraffic(), 5000);
    return () => clearInterval(t);
  });

  /**
   * 数字输入框（传输的两项）的取值：进保存前一律取整并夹进后端的取值域。
   * 输入框可以被手填、清空或贴进任意文本 —— 清空时 `bind:value` 给的是 `null`
   * （Svelte 对 `<input type="number">` 的空值就是这么转的），非数字给 `undefined`，
   * 两种都退回默认值，不把"清空"悄悄写成下限。
   */
  function clampNum(v: number | null | undefined, lo: number, hi: number, fallback: number): number {
    if (v == null) return fallback;
    const n = Math.trunc(Number(v));
    return Number.isFinite(n) ? Math.min(hi, Math.max(lo, n)) : fallback;
  }

  async function changeLanguage(next: Locale): Promise<void> {
    const previous = languagePref;
    languagePref = next;
    // 界面先换（LocalStorage 同步写一份，下一次启动首帧就是对的），再落后端并让托盘跟字。
    setLanguagePreference(next);
    try {
      await setLanguage(next);
      await loadSettings();
      onToast(t('界面语言已切换'));
    } catch (err: any) {
      languagePref = previous;
      adoptLanguagePreference(previous);
      onToast(t('切换语言失败：{error}', { error: String(err) }));
    }
  }

  async function toggleLocalSend(next: boolean): Promise<void> {
    const previous = localsendEnabled;
    localsendEnabled = next;
    localSendBusy = true;
    try {
      const s = await setLocalSendEnabled(next);
      localsendEnabled = s.enabled;
      onToast(next ? t('LocalSend 兼容已开启') : t('LocalSend 兼容已关闭'));
    } catch (e: any) {
      // 只有写盘失败才把开关弹回去；53317 被占用/离线都在状态行里说。
      localsendEnabled = previous;
      onToast(t('切换 LocalSend 兼容失败：{error}', { error: String(e) }));
    } finally {
      localSendBusy = false;
    }
  }

  /** 状态行的「重试」：叫醒后台 guard 补一拍（不重启，在途传输不断）。 */
  async function retryLocalSend(): Promise<void> {
    localSendBusy = true;
    try {
      await retryLocalSendNow();
    } catch (e: any) {
      onToast(t('切换 LocalSend 兼容失败：{error}', { error: String(e) }));
    } finally {
      localSendBusy = false;
    }
  }

  /**
   * 自动保存的请求体。**每次都带整份设置**（后端 `update_settings` 收的就是完整
   * `AppSettings`），没在表单里出现的字段按各自口径处理：LocalSend 由它自己的开关立即
   * 落盘，这里不带；`relayMemory` 一律写开。
   */
  function buildRequest() {
    return {
      port: clampNum(port, 1, 65535, getSettings()?.port ?? 3890),
      downloadDir,
      deviceSubdir,
      autoAcceptPaired,
      downloadMode,
      // 清空名字不是有效设置：退回后端当前名字，不要把设备改成空字符串。
      deviceName: deviceName.trim() || getSettings()?.deviceName || deviceName,
      language: languagePref,
      autoStart,
      autoBroadcastNew,
      stickerSuggestEnabled,
      // 一颗开关管两条路：替其它设备盲转字节 + 替群聊转消息（`allowRelay` / `groupRelay`）。
      groupRelay: relay,
      allowRelay: relay,
      relayMemory: true,
      transferWorkers: clampNum(transferWorkers, 1, 8, getSettings()?.transferWorkers ?? 4),
      transferBlockMb: clampNum(transferBlockMb, 1, 32, getSettings()?.transferBlockMb ?? 4),
      bcExePath,
      showOrb,
      orbShape,
      shareTrashEnabled,
      shareTrashMaxMb,
      shareTrashMaxEntries,
      shareTrashRetentionDays,
    };
  }

  /** 把一次改动排进保存队列：没有在飞的请求就立刻发，否则等它回来带上最新值再发。 */
  function scheduleSave(): void {
    saveAgain = true;
    if (!saving) void runSave();
  }

  /**
   * 自动保存循环：一趟只发一个 `update_settings`；这一趟期间又有改动（`saveAgain`）就再发
   * 一趟。后端返回的是**落盘后的真值**（取值被夹住、语言被规范化），没有新改动、也没有正在
   * 编辑的文本时才写回表单；有改动时保留用户刚输入的那份，下一趟一起带上。
   *
   * 失败不自动重试（写盘失败 / 后端忙时重试只会刷屏）：状态条变成「保存失败」，点它重试；
   * 用户继续改设置也会照常触发下一趟。
   */
  async function runSave(): Promise<void> {
    saving = true;
    saveState = 'saving';
    let failed = false;
    try {
      while (saveAgain) {
        saveAgain = false;
        const next = await updateSettings(buildRequest());
        if (!saveAgain && !textDirty) {
          applySettings(next);
        }
      }
      saveState = 'idle';
      void refreshTrashUsage();
    } catch (e: any) {
      failed = true;
      saveState = 'error';
      console.error('Settings save failed:', e);
      onToast(t('保存失败：{error}', { error: String(e) }));
    } finally {
      saving = false;
      // 失败时保留 `saveAgain`：状态条上的「重试」会再发一趟。
      if (!failed && saveAgain) void runSave();
    }
  }

  /** 设置页里补加防火墙放行规则（点击后弹 UAC；取消会把原因 toast 出来）。 */
  async function allowFirewallFromSettings(): Promise<void> {
    try {
      await fw.allowFirewall();
      onToast(t('已添加 Windows 防火墙放行规则'));
    } catch (e) {
      onToast(t('添加防火墙规则失败：{error}', { error: e instanceof Error ? e.message : String(e) }));
    }
  }

  /** 文本输入提交：失焦 / 回车 / 关闭面板都走这里。 */
  function commitTextEdits(): void {
    if (!textDirty) return;
    textDirty = false;
    scheduleSave();
  }

  function close() {
    // 焦点还在输入框里就点右上角关闭时，change 不一定会先跑：这里补一次。
    commitTextEdits();
    // 上次自动保存失败就再试一趟：关掉面板不该把用户刚改的东西悄悄留在未保存状态。
    // 仍然失败会弹 toast；下次打开面板会按后端落盘值重灌。
    if (saveState === 'error') scheduleSave();
    onClose();
  }
</script>

<svelte:window onresize={hideMobileQr} />
<section class="sheet" class:embedded class:open aria-label={t('设置')}>
  <header class="sheet-head">
    <span class="panel-brand" style="margin-right:auto">
      <Logo size={20} />{t('设置')}
    </span>
    <button class="icon-btn" onclick={close} aria-label={t('关闭设置')}>
      <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round">
        <path d="M6 6l12 12M18 6 6 18"/>
      </svg>
    </button>
  </header>
  <div class="sheet-body" bind:this={bodyEl} onscroll={() => { updateMoreBelow(); hideMobileQr(); }}>
    {#if saveState === 'error'}
      <div class="ua-set-error" role="status">
        <span>{t('保存失败')}</span>
        <button class="btn btn-secondary btn-sm" type="button" onclick={scheduleSave}>{t('重试')}</button>
      </div>
    {/if}
    <div class="ua-set-sec">
    <div class="ua-set-head" use:stickyHead>{t('语言')}</div>
    <div class="ua-set-card lang-card">
    <div class="field">
      <label for="language">{t('界面语言')}<Hint>
        {t('界面正文、托盘菜单与通知栏会立刻切换。首次启动使用系统语言，系统语言不在支持列表里时使用英语。')}
      </Hint></label>
      <span class="ua-field-desc">{t('切换后立即生效，界面与通知同步')}</span>
      <LanguageSelect id="language" value={languagePref} ariaLabel={t('界面语言')} onChange={changeLanguage} />
    </div>
    </div>
    </div>
    <div class="ua-set-sec">
    <div class="ua-set-head" use:stickyHead>{t('本机')}</div>
    <div class="ua-set-card">
    <div class="field">
      <label for="deviceName">{t('本机名称')}</label>
      <span class="ua-field-desc">{t('局域网设备列表里显示的名字')}</span>
      <input
        class="input"
        id="deviceName"
        bind:value={deviceName}
        oninput={() => (textDirty = true)}
        onchange={commitTextEdits}
        onkeydown={(e: KeyboardEvent) => {
          if (e.key === 'Enter') (e.currentTarget as HTMLInputElement).blur();
        }}
      />
    </div>
    <div class="field">
      <label for="port">{t('监听端口')}<Hint>{t('被占用时自动 +1 探测，实际端口显示在设备页。')}</Hint></label>
      <span class="ua-field-desc">{t('默认 3890；被占用时自动探测 3891–3899')}</span>
      <input
        class="input num"
        id="port"
        type="number"
        bind:value={port}
        oninput={() => (textDirty = true)}
        onchange={commitTextEdits}
        onkeydown={(e: KeyboardEvent) => {
          if (e.key === 'Enter') (e.currentTarget as HTMLInputElement).blur();
        }}
      />
    </div>
    {#if firewall?.supported}
      <div class="field">
        <div class="field-main">
          <label>{t('Windows 防火墙')}<Hint>
            {t('按当前程序路径放行入站连接，不依赖端口号；端口变化后无需重新设置。添加规则需要 Windows 管理员授权（仅专用/域网络）。')}
          </Hint></label>
          <span class="ua-field-desc">
            {#if firewall.allowed}
              {t('已放行（按程序路径）')}
            {:else if firewall.error}
              {t('检查失败：{error}', { error: firewall.error })}
            {:else}
              {t('尚未放行，其他设备可能无法连接本机')}
            {/if}
          </span>
        </div>
        <div class="field-side">
          {#if firewall.allowed}
            <span class="field-meta">{t('已允许')}</span>
          {:else}
            <button
              class="btn btn-secondary btn-sm"
              type="button"
              disabled={firewallBusy}
              onclick={() => void allowFirewallFromSettings()}
            >{firewallBusy ? t('等待授权…') : t('允许访问')}</button>
          {/if}
        </div>
      </div>
    {/if}
    </div>
    </div>
    <div class="ua-set-sec">
    <div class="ua-set-head" use:stickyHead>{t('外观与交互 · 桌面')}</div>
    <div class="ua-set-card">
    <div class="field">
      <label for="setShowOrb">{t('显示悬浮窗')}<Hint>
        {t('打开：收起或启动后在屏幕上保留悬浮球 / 圆角悬浮卡片。关闭：启动和收起面板时直接隐藏到托盘，只保留托盘（以及托盘悬停卡片、全局快捷键）入口；下方「悬浮形态」会一并隐藏。')}
      </Hint></label>
      <div class="field-toggle">
        <span style="font-size:var(--fs-sm); color:var(--muted);">{t('关闭后只保留托盘与快捷键入口')}</span>
        <label class="switch">
          <input
            id="setShowOrb"
            type="checkbox"
            aria-label={t('显示悬浮窗')}
            checked={showOrb}
            data-show-orb
            onchange={(e: Event) => {
              showOrb = (e.currentTarget as HTMLInputElement).checked;
              scheduleSave();
            }}
          />
          <span class="track"></span>
        </label>
      </div>
    </div>
    {#if showOrb}
    <div class="field">
      <label id="orbShapeLabel">{t('悬浮形态')}<Hint>
        {t('收起后常驻屏幕上的那件东西长什么样。缩略图就是实物外观（角标、分页点都在），里面的设备名、地址与角标数字是示意数据。')}<br />
        {t('圆球：62px 的球，贴边会收进屏幕边缘、悬停滑回来。')}<br />
        {t('圆角矩形悬浮框：一张卡片，第一页是本机、其后每台长连接设备一页，列出各自对本机可见的共享项；贴边会收起成一条竖条（图标 + 设备名 + ip:port），悬停滑回来；直接拖动卡片里的条目可以拖到{target}里（与面板里一样），滚轮/点右侧小点换页。', { target: fileManagerLabel() })}
      </Hint></label>
      <div class="shape-picker" role="radiogroup" aria-labelledby="orbShapeLabel">
        <label class="shape-opt" title={t('圆球：贴边收起半颗，悬停滑回来')}>
          <input
            type="radio"
            name="orbShape"
            checked={orbShape === 'circle'}
            aria-label={t('圆球')}
            onchange={() => {
              orbShape = 'circle';
              scheduleSave();
            }}
          />
          <!-- 缩略图 = **真组件 + 示例数据**（同一套 CSS/DOM，件件与实物一致），外面套一层
               缩放框（`--s` = 缩放比，`--w`/`--h` = 不含缩放的视觉外框，`--ox`/`--oy` = 组件
               原点在外框里的落点）。
               圆球那一档放大到与卡片同高（两个缩略图并排，等高才像同一层级的两个选择）。
               卡片那一档的外框**以卡片为中心**两侧各留 30px（= 右侧「间距 + 分页点列」那一条的
               宽度）：分页点收在右格里、卡片正中，不再整块偏左。
               缩略图永远画**未收起**的卡片：当前悬浮框贴在屏幕边上时，stage 上的 `.docked`
               一类样式会让真卡片只露竖条；预览里由 main.css 的预览规则逐条还原
               （设备名 / ip 在头两行，下面两列共享项）。
               整块 `inert`：缩略图不吃指针、不进 Tab 序，也不会被拖出去。
               说明文字不放在图下面（只留两张图）：两档各自是什么，看上方那颗「?」。 -->
          <span class="so-frame" style="--s:1.56; --w:72px; --h:72px" inert>
            <span class="so-scale">
              <Orb badgeCount={2} notifCount={3} expanded={false} onToggle={() => {}} onDragStart={() => {}} />
            </span>
          </span>
        </label>
        <label class="shape-opt" title={t('圆角矩形悬浮框：设备分页卡片，贴边收起成竖条，可直接拖出共享项')}>
          <input
            type="radio"
            name="orbShape"
            checked={orbShape === 'rect'}
            aria-label={t('圆角矩形悬浮框')}
            onchange={() => {
              orbShape = 'rect';
              scheduleSave();
            }}
          />
          <span class="so-frame" style="--s:0.78; --w:236px; --h:144px; --ox:30px; --oy:12.5px" inert>
            <span class="so-scale">
              <RectOrb
                pages={PREVIEW_PAGES}
                deviceCount={2}
                notifCount={3}
                expanded={false}
                onToggle={() => {}}
                onDragStart={() => {}}
                onActivate={() => {}}
                onUp={() => {}}
                onContext={() => {}}
                onToast={() => {}}
              />
            </span>
          </span>
        </label>
      </div>
    </div>
    {/if}
    {#if platform().os !== 'linux'}
    <div class="field">
      <label for="bcExePath">{t('BC 可执行文件路径')}<Hint>
        {isMac()
          ? t('用于右键菜单里的「用 BeyondCompare 比较」。可以填 .app 包（如 /Applications/Beyond Compare.app），也可以填包内的 bcompare。')
          : t('用于右键菜单里的「用 BeyondCompare 比较」。例如 BCompare.exe 的完整路径。')}
      </Hint></label>
      <input
        class="input"
        id="bcExePath"
        bind:value={bcExePath}
        oninput={() => (textDirty = true)}
        onchange={commitTextEdits}
        onkeydown={(e: KeyboardEvent) => {
          if (e.key === 'Enter') (e.currentTarget as HTMLInputElement).blur();
        }}
        placeholder={isMac() ? t('留空 = 自动探测（.app 也可）') : t('留空 = 自动探测')}
      />
    </div>
    {/if}
    <!-- svelte-ignore a11y_label_has_associated_control -->
    <div class="field">
      <div class="field-head">
        <label>{t('全局快捷键')}<Hint>
          {t('按下可展开或收起主面板。Windows / Linux 默认 Alt + `，macOS 默认 Control + Option + `；这些组合刻意避开输入法、微信截图、VS Code 终端等常用键。点击后按下新的组合键。Ctrl + F（macOS 为 ⌘ + F）保留给搜索当前页面，Ctrl + K（macOS 为 ⌘ + K）保留给搜索会话与聊天记录，都不能设为全局显隐快捷键。')}
        </Hint></label>
        {#if shortcutActive}
          <span class="field-meta">{t('已生效')}</span>
        {/if}
      </div>
      <ShortcutRecorder
        {open}
        bind:active={shortcutActive}
        value={toggleShortcut}
        onChanged={(s) => (toggleShortcut = s.toggleShortcut ?? '')}
        onToast={onToast}
      />
    </div>
    <!-- svelte-ignore a11y_label_has_associated_control -->
    <div class="field">
      <label for="setAutoStart">{t('开机自启')}</label>
      <div class="field-toggle">
        <span style="font-size:var(--fs-sm); color:var(--muted);">{t('登录后自动启动 OrbDrop')}</span>
        <label class="switch">
          <input
            id="setAutoStart"
            type="checkbox"
            aria-label={t('开机自启')}
            checked={autoStart}
            data-autostart
            onchange={(e: Event) => {
              autoStart = (e.currentTarget as HTMLInputElement).checked;
              scheduleSave();
            }}
          />
          <span class="track"></span>
        </label>
      </div>
    </div>
    <!-- svelte-ignore a11y_label_has_associated_control -->
    </div>
    </div>
    <div class="ua-set-sec">
    <div class="ua-set-head" use:stickyHead>{t('文件')}</div>
    <div class="ua-set-card">
    <div class="field field-inline">
      <label for="downloadDir">{t('下载目录')}<Hint>
        {t('手动「下载到本地」和对端发来的文件都默认存这里（选了「每次选择位置」时，接收需要同意的文件会先让你挑一个目录，挑的那个就是这次接收的根）；接收到的文件默认落在 发送方名 目录下（可由下面那颗开关关掉），按你选中的那些项各自的名字展开（不会和下载的文件混在一层）。')}
      </Hint></label>
      <div class="path-input">
        <input class="input" id="downloadDir" value={downloadDir} readonly />
        <button class="btn btn-secondary btn-sm" onclick={pickDownloadDir}>{t('选择')}</button>
      </div>
    </div>
    <!-- svelte-ignore a11y_label_has_associated_control -->
    <div class="field">
      <label for="setDeviceSubdir">{t('文件按发送方分目录')}<Hint>
        {t('打开（默认）：对端发来的文件落在 发送方名 那一层下面 —— 下载目录\\某某的电脑\\…。三件事跟着来：两台设备发同名文件不会互相顶掉；一批文件能按来源整体看、整体清；接收需要同意的文件时，那颗目录框只授权对方在根里 新建一个自己的目录，碰不到根里已经有的东西。')}<br />
        {t('关掉：接收文件和手动下载的文件落在同一层。同名的照旧自动改名 xxx (1).ext；代价是别人发来的 D\\… 会并进你本来就有的 下载目录\\D（已配对设备发来的同名文件是校验通过后原子替换），「每次选择位置」下挑的那个目录也就等于直接让对方往那一层写文件名。')}
      </Hint></label>
      <div class="field-toggle">
        <span style="font-size:var(--fs-sm); color:var(--muted);">{t('接收文件时放进以发送方命名的子目录')}</span>
        <label class="switch">
          <input
            id="setDeviceSubdir"
            type="checkbox"
            aria-label={t('文件按发送方分目录')}
            checked={deviceSubdir}
            data-device-subdir
            onchange={(e: Event) => {
              deviceSubdir = (e.currentTarget as HTMLInputElement).checked;
              scheduleSave();
            }}
          />
          <span class="track"></span>
        </label>
      </div>
    </div>
    <!-- svelte-ignore a11y_label_has_associated_control -->
    <div class="field">
      <label for="setAutoAcceptPaired">{t('已配对设备自动接收')}<Hint>
        {t('已配对且当前有长连接的设备发来的文件始终直接接收，不弹「接收」。这颗开关只管已配对但当前没有长连接的设备：开启后它们也免确认、直接保存到下载目录（此时下面的「保存位置」对这条不生效）；关闭（默认）时它们仍要你点「接收」，再按「保存位置」决定放到哪里。未配对设备始终需要你确认。')}
      </Hint></label>
      <div class="field-toggle">
        <span style="font-size:var(--fs-sm); color:var(--muted);">{t('无长连接的已配对设备也免确认，直接落下载目录')}</span>
        <label class="switch">
          <input
            id="setAutoAcceptPaired"
            type="checkbox"
            aria-label={t('已配对设备自动接收')}
            checked={autoAcceptPaired}
            data-auto-accept-paired
            onchange={(e: Event) => {
              autoAcceptPaired = (e.currentTarget as HTMLInputElement).checked;
              scheduleSave();
            }}
          />
          <span class="track"></span>
        </label>
      </div>
    </div>
    <!-- svelte-ignore a11y_label_has_associated_control -->
    <div class="field">
      <label id="dlModeLabel">{t('保存位置')}</label>
      <div class="radio-group">
        <label class="radio">
          <input
            type="radio"
            name="dlMode"
            checked={downloadMode === 'Direct'}
            onchange={() => {
              downloadMode = 'Direct';
              scheduleSave();
            }}
          />
          <span class="r-label">{t('直接保存到下载目录')}<span class="r-sub">{t('手动下载直接存；接收文件在你点接收后也直接存，不再问位置。')}</span></span>
        </label>
        <label class="radio">
          <input
            type="radio"
            name="dlMode"
            checked={downloadMode === 'AskEachTime'}
            onchange={() => {
              downloadMode = 'AskEachTime';
              scheduleSave();
            }}
          />
          <span class="r-label">{t('每次选择位置')}<span class="r-sub">{t('手动下载、以及你点接收后的文件，都先选保存位置。')}</span></span>
        </label>
      </div>
    </div>
    </div>
    </div>
    <div class="ua-set-sec">
    <div class="ua-set-head" use:stickyHead>{t('共享项回收站')}</div>
    <div class="ua-set-card">
    <div class="field">
      <label for="setShareTrashEnabled">{t('启用共享项回收站')}<Hint>
        {t('开启后，共享项里的旧内容在 WebDAV 覆盖/删除/MOVE/COPY、上传覆盖已有文件、共享树删除前会在本机留一份快照（只存在本机，不上传、不同步，对端不可见）。在资源管理器里直接改删共享目录、新建文件、移除共享项都不留快照。')}
      </Hint></label>
      <div class="field-toggle">
        <span style="font-size:var(--fs-sm); color:var(--muted);">{t('覆盖或删除前保留旧内容快照')}</span>
        <label class="switch">
          <input
            id="setShareTrashEnabled"
            type="checkbox"
            aria-label={t('启用共享项回收站')}
            checked={shareTrashEnabled}
            onchange={(e: Event) => {
              shareTrashEnabled = (e.currentTarget as HTMLInputElement).checked;
              scheduleSave();
            }}
          />
          <span class="track"></span>
        </label>
      </div>
    </div>
    <div class="field">
      <label for="setShareTrashMaxMb">{t('容量上限')}</label>
      <span class="ua-field-desc">{t('超过上限时按最旧优先淘汰；单条大于上限时跳过快照并放行原操作')}</span>
      <select
        class="input"
        id="setShareTrashMaxMb"
        value={shareTrashMaxMb}
        onchange={(e: Event) => {
          shareTrashMaxMb = Number((e.currentTarget as HTMLSelectElement).value);
          scheduleSave();
        }}
      >
        {#each [...new Set([256, 512, 1024, 2048, 5120, shareTrashMaxMb])].sort((a, b) => a - b) as mb}
          <option value={mb}>{t('{n} MB', { n: mb })}</option>
        {/each}
      </select>
    </div>
    <div class="field">
      <label for="setShareTrashMaxEntries">{t('最大条数')}</label>
      <span class="ua-field-desc">{t('一个被覆盖/删除的文件或一整棵目录树算 1 条')}</span>
      <select
        class="input"
        id="setShareTrashMaxEntries"
        value={shareTrashMaxEntries}
        onchange={(e: Event) => {
          shareTrashMaxEntries = Number((e.currentTarget as HTMLSelectElement).value);
          scheduleSave();
        }}
      >
        {#each [...new Set([50, 100, 200, 500, shareTrashMaxEntries])].sort((a, b) => a - b) as n}
          <option value={n}>{t('{n} 条', { n })}</option>
        {/each}
      </select>
    </div>
    <div class="field">
      <label for="setShareTrashRetentionDays">{t('保留天数')}</label>
      <span class="ua-field-desc">{t('过期条目在启动、新增快照或打开回收站时惰性清理')}</span>
      <select
        class="input"
        id="setShareTrashRetentionDays"
        value={shareTrashRetentionDays}
        onchange={(e: Event) => {
          shareTrashRetentionDays = Number((e.currentTarget as HTMLSelectElement).value);
          scheduleSave();
        }}
      >
        {#each [...new Set([1, 7, 30, 0, shareTrashRetentionDays])].sort((a, b) => a - b) as d}
          <option value={d}>{d === 0 ? t('永久（仅受容量/条数限制）') : t('{n} 天', { n: d })}</option>
        {/each}
      </select>
    </div>
    <!-- svelte-ignore a11y_label_has_associated_control -->
    <div class="field">
      <div class="field-main">
        <label>{t('当前占用')}</label>
        <span class="ua-field-desc">
          {#if trashUsage}
            {t('{count} 项 · {used} / 上限 {max}（最多 {entries} 条）', {
              count: trashUsage.count,
              used: formatFileSize(trashUsage.bytes),
              max: formatFileSize(trashUsage.maxBytes),
              entries: trashUsage.maxEntries,
            })}
          {:else}
            {t('正在读取占用…')}
          {/if}
        </span>
      </div>
      <div class="field-side">
        <button class="btn btn-secondary btn-sm" type="button" onclick={() => onOpenShareTrash?.()}>{t('查看全部…')}</button>
        {#if !trashClearArmed}
          <button class="btn btn-danger btn-sm" type="button" disabled={trashClearing || !trashUsage?.count} onclick={() => (trashClearArmed = true)}>{t('清空全部')}</button>
        {/if}
      </div>
    </div>
    {#if trashClearArmed}
      <div class="field">
        <div class="field-main">
          <span class="ua-field-desc">{t('清空全部快照后无法恢复，原位置的文件不受影响。')}</span>
        </div>
        <div class="field-side">
          <button class="btn btn-ghost btn-sm" type="button" onclick={() => (trashClearArmed = false)} disabled={trashClearing}>{t('取消')}</button>
          <button class="btn btn-danger btn-sm" type="button" onclick={() => void clearTrashNow()} disabled={trashClearing}>{trashClearing ? t('清空中…') : t('确认清空')}</button>
        </div>
      </div>
    {/if}
    </div>
    </div>
    <div class="ua-set-sec">
    <div class="ua-set-head" use:stickyHead>{t('传输')}</div>
    <div class="ua-set-card">
    <div class="field">
      <label for="transferWorkers">{t('传输并发数')}<Hint>
        {t('一次接收同时跑几路传输（一块 / 一个文件算一路）。局域网上 4 就够把千兆喂饱，调到 8 以上只会把连接、句柄与磁盘队列都堆起来，反而互相拖。取值 1–8，超出范围会在保存时夹住。')}
      </Hint></label>
      <input
        class="input num"
        id="transferWorkers"
        type="number"
        min="1"
        max="8"
        bind:value={transferWorkers}
        oninput={() => (textDirty = true)}
        onchange={commitTextEdits}
        onkeydown={(e: KeyboardEvent) => {
          if (e.key === 'Enter') (e.currentTarget as HTMLInputElement).blur();
        }}
      />
    </div>
    <div class="field">
      <label for="transferBlockMb">{t('分块大小（MB）')}<Hint>
        {t('大文件按它切片、片与片之间并行。4MB 在千兆下约 33ms 一块 —— 取消 / 失败的可感知延迟就在这个尺度，同时「一块要重传」的代价也不大。取值 1–32，超出范围会在保存时夹住；再大就不是并行，而是「一次传半个文件」。')}
      </Hint></label>
      <input
        class="input num"
        id="transferBlockMb"
        type="number"
        min="1"
        max="32"
        bind:value={transferBlockMb}
        oninput={() => (textDirty = true)}
        onchange={commitTextEdits}
        onkeydown={(e: KeyboardEvent) => {
          if (e.key === 'Enter') (e.currentTarget as HTMLInputElement).blur();
        }}
      />
    </div>
    <!-- svelte-ignore a11y_label_has_associated_control -->
    </div>
    </div>
    <div class="ua-set-sec">
    <div class="ua-set-head" use:stickyHead>{t('运行')}</div>
    <div class="ua-set-card">
    <div class="field">
      <label for="setAutoBroadcast">{t('添加后自动共享')}<Hint>
        {t('打开时：新添加的目录 / 文件自动打开广播开关，当场就对长连接设备可见（与每一项自己那个开关是同一个东西，加完随时可以单独关掉）。')}<br />
        {t('默认关闭，只作用于之后添加的：已在列表里的共享项开关一个都不动 —— 手动改过的不会被这里翻回来。')}
      </Hint></label>
      <div class="field-toggle">
        <span style="font-size:var(--fs-sm); color:var(--muted);">{t('新添加的目录/文件自动开启共享')}</span>
        <label class="switch">
          <input
            id="setAutoBroadcast"
            type="checkbox"
            aria-label={t('添加后自动共享')}
            checked={autoBroadcastNew}
            data-autobroadcast
            onchange={(e: Event) => {
              autoBroadcastNew = (e.currentTarget as HTMLInputElement).checked;
              scheduleSave();
            }}
          />
          <span class="track"></span>
        </label>
      </div>
    </div>
    <!-- svelte-ignore a11y_label_has_associated_control -->
    <div class="field">
      <label for="setStickerSuggest">{t('联网补足表情')}<Hint>
        {t('本地 ChineseBQB 始终可用：在输入框上方先显示本地候选，点一张就按普通图片消息直接发送，不等网络。')}<br />
        {t('打开后，本地候选先显示，斗图啦 HTML 搜索的结果随后追加在后面；不设数量上限（只读公开页面，可能受对方反爬影响；某些查询没有结果）。')}<br />
        {t('默认关闭；关着时不会把输入发给任何站点，本地候选照常显示。首次使用会下载一次本地索引（约 3.3 MB，7 天缓存），与这颗开关无关。')}
      </Hint></label>
      <div class="field-toggle">
        <span style="font-size:var(--fs-sm); color:var(--muted);">{t('本地候选之后追加联网结果')}</span>
        <label class="switch">
          <input
            id="setStickerSuggest"
            type="checkbox"
            aria-label={t('联网补足表情')}
            checked={stickerSuggestEnabled}
            data-sticker-suggest
            onchange={(e: Event) => {
              stickerSuggestEnabled = (e.currentTarget as HTMLInputElement).checked;
              if (stickerSuggestEnabled) {
                onToast(t('开启后，本地候选先显示，斗图啦的搜索结果随后联网追加；目标站点会看到本机 IP。'));
              }
              scheduleSave();
            }}
          />
          <span class="track"></span>
        </label>
      </div>
    </div>
    <!-- svelte-ignore a11y_label_has_associated_control -->
    </div>
    </div>
    <div class="ua-set-sec">
    <div class="ua-set-head" use:stickyHead>{t('中转')}</div>
    <div class="ua-set-card">
    <div class="field">
      <label for="setRelay">{t('允许中转')}<Hint>
        {t('打开后本机替别人做事，两条路都在这一个开关里：')}<br />
        {t('① 替其它设备盲转字节：两台设备在同一张 Wi-Fi 上互相连不上时（有些 AP 会把客户端之间的流量隔开），本机连着 A 也连着 B，就替它们搬字节 —— 能直连就直连，数据端到端加密，本机只搬字节、看不到内容。不限已配对设备：开着就允许，同网段里能到达本机的任意设备都可以借（强制保留的只有"到对方给的那个地址核实目标身份"这一关，少了它本机就成了给任意局域网地址开隧道的工具）。')}<br />
        {t('② 替群聊中转消息：群里两个成员互相够不着时（跨网段、只有本机跟它们都连得上），本机替它们把消息转一份，最多 3 跳，同一份转过一次就不再转（不来回绕圈）。')}<br />
        {t('默认打开：两条路都占本机上行带宽 —— 这笔开销该不该出由你定，首次启动就是开的，不想出这笔开销就关掉；对端之间直连得了时，这个开关开不开都一样。关闭会立刻收掉本机正在替别人转的每一条。')}
      </Hint></label>
      <div class="field-toggle">
        <span style="font-size:var(--fs-sm); color:var(--muted);">{t('本机替够不着彼此的其它设备搬字节、替够不着的同群成员转消息；会占用本机上行带宽')}</span>
        <label class="switch">
          <input
            id="setRelay"
            type="checkbox"
            aria-label={t('允许中转')}
            checked={relay}
            data-relay
            onchange={(e: Event) => {
              relay = (e.currentTarget as HTMLInputElement).checked;
              scheduleSave();
            }}
          />
          <span class="track"></span>
        </label>
      </div>
    </div>
    <!-- svelte-ignore a11y_label_has_associated_control -->
    <div class="field field-split">
      <div class="field-main">
        <label for="setLocalSend">{t('支持 LocalSend 协议')}<Hint>
          {t('默认关闭。打开且本机在线时，会加入 UDP 53317 组播，与局域网里的 LocalSend 设备互相发现并收发消息/文件；本机离线时自动停止，关掉后不再监听。')}<br />
          {t('LocalSend 设备不配对、不进聊天群，只走一对一；文本和图片始终自动接收并显示在会话里，普通文件仍要你确认。')}
        </Hint></label>
        <p class="field-note" title={t('开启后立即生效。53317 被占用时先回落主端口，端口空出后自动接管；不会因此自动关闭。')}>
          {t('开启后立即生效。53317 被占用时先回落主端口，端口空出后自动接管；不会因此自动关闭。')}
        </p>
        {#if localSendView}
          <p class="field-note" style="color:{localSendTone(localSendView.tone)};">
            {localSendView.text}
          </p>
        {/if}
      </div>
      <div class="field-side">
        <label class="switch">
          <input
            id="setLocalSend"
            type="checkbox"
            aria-label={t('支持 LocalSend 协议')}
            checked={localsendEnabled}
            disabled={localSendBusy}
            data-localsend
            onchange={(e: Event) =>
              void toggleLocalSend((e.currentTarget as HTMLInputElement).checked)}
          />
          <span class="track"></span>
        </label>
        {#if localSendView?.retry}
          <button
            class="btn btn-ghost btn-sm"
            disabled={localSendBusy}
            onclick={() => void retryLocalSend()}
          >{t('重试')}</button>
        {/if}
      </div>
    </div>
    <!-- 中转流量（F-106 / S-09）：替别人搬了多少 —— 只读的累计记录，不随保存写。 -->
    <div class="field">
      <label>{t('中转流量')}<Hint>
        {t('本机替别人中转累计搬过的数据量（收发两个方向之和）与连接数 —— 中转方的代价就是上行带宽，这里就是这笔账。')}<br />
        {t('只统计本机当中转方替别人搬的那部分：替其它设备盲转的字节，以及替群聊转发出去的消息。本机自己发出去、经别人中转，不在这个数里。')}<br />
        {t('连接数只数盲转的连接（消息中转不算一条连接）。它是落了盘的记录（`config.toml` 的 `relayBytesTotal` / `relayConnsTotal`），重启接着算。')}
      </Hint></label>
      {#if traffic && (traffic.bytes > 0 || traffic.connections > 0)}
        <span class="ua-field-desc">
          {#if traffic.connections > 0}
            {t('累计 {size} · {n} 条连接', { size: formatFileSize(traffic.bytes), n: traffic.connections })}
          {:else}
            {t('累计 {size}', { size: formatFileSize(traffic.bytes) })}
          {/if}
        </span>
      {:else}
        <span class="ua-field-desc">{t('还没有替别人中转 —— 有设备借本机中转之后才会有')}</span>
      {/if}
    </div>
    <!-- 版本与更新：与上面那些设置项不同，它**不走** `update_settings`、也不参与 `save()` ——
         它是"看 + 点"的一格（与下面「配对凭据」同一个性质），状态由后端推。 -->
    </div>
    </div>
    <div class="ua-set-sec">
    <div class="ua-set-head" use:stickyHead>{t('版本与更新')}</div>
    <div class="ua-set-card">
    <div class="field field-update">
      <div class="field-main">
        <label>{t('当前版本')}<Hint>
          {t('更新包先试 GitHub、连不上或太慢（几 KB/s）自动切 Gitee，两条都是同一个包。')}<br />
          {t('装之前会校验 sha256 与开发者签名：签名对不上的一律拒装（发布仓被换包也装不进来）。')}<br />
          {t('桌面端是单文件 exe：更新时用新版本覆盖当前这个文件并自动重启，更新完依旧只有一个 exe（设置、日志、传输记录都在数据目录里，不受影响）。')}<br />
          {t('安卓端下的是 APK，装的时候系统会弹一次确认 —— 非系统应用不能静默安装。')}
        </Hint></label>
        <span class="field-update-meta">
          <span class="num">v{update?.current ?? '…'}</span>
          {#if update && ['checking', 'uptodate', 'verifying', 'applying'].includes(update.phase)}
            <span>{updateStatusText(update)}</span>
          {/if}
        </span>
      </div>
      <div class="field-side">
        <button
          class="btn btn-secondary btn-sm"
          onclick={checkUpdateNow}
          disabled={checking || updateBusy}
        >
          {checking ? t('检查中…') : t('检查更新')}
        </button>
        {#if update?.phase === 'available'}
          <button class="btn btn-primary btn-sm" onclick={installUpdateNow} disabled={upd.isApplying()}>
            {upd.isApplying() ? t('准备中…') : t('立即更新')}
          </button>
        {/if}
      </div>
      {#if update?.phase === 'available'}
        <span style="font-size:var(--fs-sm); color:var(--muted);">
          {#if update.size}
            {t('有新版 v{version} · {size}', { version: update.version ?? '', size: formatFileSize(update.size) })}
          {:else}
            {t('有新版 v{version}', { version: update.version ?? '' })}
          {/if}
        </span>
        <UpdateNotes
          notes={update.notes}
          empty={t('下载完会用新版本覆盖当前程序并重启。')}
        />
      {/if}
      {#if update?.phase === 'downloading' || update?.phase === 'verifying'}
        <div style="height:6px; border-radius:3px; background:var(--fg-soft); overflow:hidden;">
          <div style="height:100%; width:{updatePct}%; background:var(--accent); transition:width .15s linear;"></div>
        </div>
      {/if}
      {#if update && (update.phase === 'downloading' || update.phase === 'error') && updateStatusText(update)}
        <span
          style="font-size:var(--fs-sm); color:{update.phase === 'error' ? 'var(--danger)' : 'var(--muted)'};"
        >
          {updateStatusText(update)}
        </span>
      {/if}
    </div>
    <!-- 手机端下载：hover / 键盘聚焦显示静态二维码，点击在浏览器打开官网 Android 下载区。 -->
    <div class="field field-split">
      <div class="field-main">
        <label>{t('手机端下载')}<Hint>
          {t('二维码指向 OrbDrop 官网的 Android 下载区：手机扫码后可选择 arm64 或通用版 APK，链接始终跟随最新版本。')}
        </Hint></label>
        <p class="field-note">{t('用 Android 手机扫码打开官网下载页')}</p>
      </div>
      <div class="field-side">
        <div class="qr-hover" bind:this={qrWrap}>
          <button
            class="btn btn-secondary btn-sm"
            type="button"
            aria-label={t('手机端下载')}
            aria-describedby="mobile-download-qr"
            title={t('手机端下载')}
            onclick={openMobileDownload}
            onpointerenter={showMobileQr}
            onpointerleave={hideMobileQr}
            onfocusin={showMobileQr}
            onfocusout={hideMobileQr}
          >
            <Icon name="phone" />
          </button>
          {#if qrOpen}
            <div
              class="qr-pop"
              class:ready={qrReady}
              class:above={qrPlacement === 'above'}
              class:below={qrPlacement === 'below'}
              id="mobile-download-qr"
              role="tooltip"
              aria-label={t('手机端下载二维码')}
              style={qrStyle}
              bind:this={qrEl}
            >
              <img src="/android-download-qr.svg" width="168" height="168" alt={t('手机端下载二维码')} />
              <span>{t('扫码打开 Android 下载页')}</span>
            </div>
          {/if}
        </div>
      </div>
    </div>
    <!-- 项目链接：GitHub 仓库与官网并排一行，只保留按钮；`open_url` 的权限（`opener:default`）已在 capabilities/default.json 里。 -->
    <div class="field field-split">
      <div class="field-main">
        <label>{t('GitHub 与官网')}<Hint>
          {t('在浏览器里打开 OrbDrop 的 GitHub 仓库与官网：源码、发行版、问题反馈与产品介绍。')}
        </Hint></label>
      </div>
      <div class="field-actions">
        <button
          class="btn btn-secondary btn-sm"
          type="button"
          aria-label={t('打开 GitHub 仓库')}
          title={t('打开 GitHub 仓库')}
          onclick={openRepo}
        >
          <GitHubMark size={16} />
        </button>
        <button
          class="btn btn-secondary btn-sm"
          type="button"
          aria-label={t('打开官网')}
          title={t('打开官网')}
          onclick={openWebsite}
        >
          <Icon name="globe" />
        </button>
      </div>
    </div>
    <!-- svelte-ignore a11y_label_has_associated_control -->
    </div>
    </div>
    {#if clipPeers.length > 0}
    <div class="ua-set-sec ua-set-sec-gap">
    <div class="ua-set-card">
      <button class="field ua-set-link" type="button" onclick={() => onOpenClipboardSync?.()}>
        <span class="ua-set-link-label">{t('剪贴板同步')}</span>
        <span class="ua-set-link-side">
          <span class="ua-set-link-meta">{t('{n} 台进行中', { n: clipOn })}</span>
          <span class="ua-set-link-chev" aria-hidden="true"><Icon name="chev" /></span>
        </span>
      </button>
    </div>
    </div>
    {/if}
    {#if blocked.length > 0}
    <div class="ua-set-sec ua-set-sec-gap">
    <div class="ua-set-card">
      <button class="field ua-set-link" type="button" onclick={onOpenBlockedDevices}>
        <span class="ua-set-link-label">{t('已拉黑设备')}</span>
        <span class="ua-set-link-side">
          <span class="ua-set-link-meta">{t('{n} 台', { n: blocked.length })}</span>
          <span class="ua-set-link-chev" aria-hidden="true"><Icon name="chev" /></span>
        </span>
      </button>
    </div>
    </div>
    {/if}
    <div class="ua-set-sec">
    <div class="ua-set-head" use:stickyHead>{t('危险操作')}</div>
    <div class="ua-set-card">
    <div class="field field-inline">
      <label>{t('配对凭据')}<Hint>
        {t('全部设备的 token 存在本机数据目录的一个文件里（仅遮挡、非加密）。这里是唯一的删除入口：清空后所有设备回到「未配对」需重新配对，已写进 Beyond Compare 的 WebDAV profile 也一并清掉。')}
      </Hint></label>
      {#if wipeArmed}
        <div class="field-side">
          <span class="grow" style="font-size:var(--fs-sm); color:var(--muted);">{t('清空后所有设备需配对')}</span>
          <button class="btn btn-ghost btn-sm" onclick={() => (wipeArmed = false)} disabled={wiping}>{t('取消')}</button>
          <button class="btn btn-danger btn-sm" onclick={wipeNow} disabled={wiping}>
            {wiping ? t('清空中…') : t('确认清空')}
          </button>
        </div>
      {:else}
        <div class="field-side">
          <button class="btn btn-danger btn-sm" onclick={() => (wipeArmed = true)}>{t('清空全部凭据')}</button>
        </div>
      {/if}
    </div>
    </div>
    </div>
  </div>
  {#if moreBelow}
    <div class="sheet-fade" aria-hidden="true"></div>
  {/if}
</section>