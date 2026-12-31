<script lang="ts">
  import { onMount, onDestroy, tick } from "svelte";
  import * as api from "$lib/api";
  import { formatFileSize, updateStatusText } from "$lib/types";
  import { t, setLanguagePreference, adoptLanguagePreference, normalizePreference, type Locale } from "$lib/i18n.svelte";
  import type { AppSettings, KeepAliveState, RelayTraffic } from "$lib/types";
  import * as devices from "$lib/stores/devices.svelte";
  import { clipboardSyncState } from "$lib/stores/clipboardSync.svelte";
  import {
    getLocalSendStatus,
    localSendStatusView,
    refreshLocalSendStatus,
    retryLocalSendNow,
    setLocalSendEnabled,
  } from "$lib/stores/localsend.svelte";
  import * as upd from "$lib/stores/update.svelte";
  import { platform } from "$lib/stores/platform.svelte";
  import UpdateNotes from "$lib/components/UpdateNotes.svelte";
  import LanguageSelect from "$lib/components/LanguageSelect.svelte";
  import { stickyHead } from "$lib/stickyHead";
  import EmptyState from "$lib/components/EmptyState.svelte";
  import Hint from "$lib/components/Hint.svelte";
  import GitHubMark from "$lib/components/GitHubMark.svelte";
  import Icon from "$lib/components/Icon.svelte";
  import { openProjectGitHub, openProjectWebsite } from "$lib/project";
  import * as store from "../store.svelte";

  // 后端那份设置整份留着：`update_settings` 收的是**完整** AppSettings，本页只改几个字段，
  // 其余（下载目录、autoStart、BC 路径、群聊中转…）必须原样带回去 —— 缺字段会被后端当默认值写掉。
  let saved = $state<AppSettings | null>(null);
  let loading = $state(true);
  let loadError = $state<string | null>(null);
  /**
   * 自动保存（与桌面端同一口径）：**没有「保存设置」这颗按钮**。开关 / 单选改完立刻落盘；
   * 文本输入在失焦或回车时落盘；离开设置页时把仍在编辑的那一格一起提交。
   *
   * `saving` = 有一趟 `update_settings` 在飞；这期间的改动由 `saveAgain` 排队，等这一趟回来
   * 立刻再发一趟（带的是最新值），保证最后一次改动一定落盘。
   */
  let saving = $state(false);
  let saveAgain = false;
  /** 文本输入正在编辑（还没失焦）：离开页面时用它决定要不要补一次提交。 */
  let textDirty = false;
  /** 状态：只有保存失败需要露面（自动保存本身不提示）。 */
  let saveState = $state<"idle" | "saving" | "error">("idle");
  /** 界面语言（具体语言，没有「跟随系统」）：改它 = 立刻生效并落后端。 */
  let languagePref = $state<Locale>(normalizePreference(null));

  // 不在 `store.form()` 里的两项：表单只装"用户正在改的那几个"（见 store 里 resetForm 的注释），
  // 下载模式与"添加后自动共享"是本页自己的编辑态，保存时一起写回。
  let downloadMode = $state<AppSettings["downloadMode"]>("Direct");
  /** 已配对但**当前没有长连接**的设备推送是否也免确认自动收（后端
   *  `AppSettings.autoAcceptPaired`，**默认关**）。有长连接时始终自动收，不受它影响。 */
  let autoAcceptPaired = $state(false);
  /**
   * 推送接收是否再放一层 `<发送方名>/`（后端 `AppSettings.deviceSubdir`，默认开，S-12）。
   * 与桌面端同一个后端位、同一套落盘形状：开着时「文件」页那两层铺平就是"根下的散文件 +
   * 每台发送方一个目录"（见 `mobile::list_inbox`）；关掉时对端推来的东西直接落在根里。
   */
  let deviceSubdir = $state(true);
  let autoBroadcast = $state(false);
  /** 本地候选不足时是否联网用斗图啦补足（后端 `AppSettings.stickerSuggestEnabled`，默认关）。 */
  let stickerSuggest = $state(false);
  /**
   * 「传输」两项（后端 `AppSettings.transferWorkers` / `transferBlockMb`）：与下载模式同一路数 ——
   * 不在 `store.form()` 里，是本页自己的编辑态，保存时夹进后端的取值域再写回。
   * 数字输入按字符串收（用户可以删空再填），与「监听端口」那一行同一个做法。
   */
  let transferWorkers = $state("4");
  let transferBlockMb = $state("4");

  /** 共享项回收站设置（后端 `AppSettings.shareTrash*`）：容量/条数/保留天数与占用。 */
  // 容量默认值与后端 `default_share_trash_max_mb()` 一致：Android 256 MB，其余 1024 MB。
  const defaultTrashMaxMb = () => (platform().os === "android" ? 256 : 1024);
  let trashEnabled = $state(true);
  let trashMaxMb = $state(defaultTrashMaxMb());
  let trashMaxEntries = $state(200);
  let trashRetentionDays = $state(7);
  let trashUsage = $state<{ count: number; bytes: number; maxBytes: number; maxEntries: number } | null>(null);
  let trashClearing = $state(false);

  /**
   * 「允许中转」（后端 `AppSettings.allowRelay` + `groupRelay`，**默认开**）：与桌面端**同一颗
   * 开关管两条路** —— ① 替够不着彼此的其它设备**盲转字节**（F-106 / S-09）：有些 AP 把同网段客户端
   * 之间的单播隔开，本机与 A、B 都连得上就替它们搬这一趟，两端 TLS 端到端、本机只看得到字节；
   * ② 替够不着的同群成员**转一份群消息**（F-100 / S-08，最多 3 跳）。两者都占本机上行带宽
   * （手机上是流量）—— 首次启动就是开的（后端 `Config::default`），不想出这笔开销再关掉；
   * 保存时两颗一起写。
   *
   * 手机当锚点与桌面端是**同一份实现**（`server::start_server` 两端都跑、`POST /relay/open` 的
   * 认人规则也同一条，见 `server/routes_relay.rs`），唯一的差别是"得先活着等到别人来借"——
   * 后台被系统冻结就没人借得到，见下面「后台与通知」那一格。
   */
  let relay = $state(true);

  /**
   * 支持 LocalSend v2.2 协议（后端 `AppSettings.localsendEnabled`，**默认关**）：与桌面端同一个
   * 后端位。开着且本机在线时监听 UDP 53317、与局域网里的 LocalSend 设备互相发现；离线自动停。
   */
  let localsendEnabled = $state(false);
  /** 开关命令还没返回（防连点）。 */
  let localSendBusy = $state(false);
  const localSendStatus = $derived(getLocalSendStatus());
  const localSendView = $derived(localSendStatusView(localSendStatus));
  /** 安卓只有「直接保存」一档（平台探测回来之前先按桌面画，回来后再收掉）。 */
  const isAndroid = $derived(platform().os === "android");
  // 平台探测回来后把可能残留的「每次选择位置」收回「直接保存」（例如从别的机器拷来的配置）。
  $effect(() => {
    if (isAndroid && downloadMode !== "Direct") downloadMode = "Direct";
  });
  /** 状态行的颜色档：绿=正常，琥珀=降级，红=发现没起来，灰=离线暂停（对应 `.tone-*`）。 */
  function localSendTone(tone: "ok" | "warn" | "error" | "muted"): string {
    return tone === "error" ? "danger" : tone;
  }

  /**
   * 本机替别人中转的**累计流量**（S-11，后端 `relay_traffic` 命令）：只读的用量记录 —— 它是
   * "当中转方的代价"在界面上唯一的那笔账（上行带宽 + 手机上是流量），不是设置项、不参与保存。
   *
   * 桌面端那份面板常驻 DOM、按 `open` 轮询；移动端这一页只在「设置」tab 活跃时挂着，所以进页
   * 读一次 + 5s 轮询，离开即停（`onMount` 的清理）。
   */
  let traffic = $state<RelayTraffic | null>(null);

  /**
   * 「后台与通知」那一行要显示的状态：**只有电池优化白名单能读到**（Google 官方 API），
   * ROM 的「应用启动管理 / 自启动」与「后台耗电管理」读不到 —— 所以这一行只报这一样，
   * 其余交给引导底板去说（见 `sheets/KeepAliveSheet.svelte` 与 `docs/p1-implementation.md` §22）。
   */
  let keepAlive = $state<KeepAliveState | null>(null);

  /**
   * 自更新那份状态（后端 `update::UpdateState`，事件 `update://state` 推过来）。
   *
   * 与桌面端**共用同一个 store**：状态归后端，两端只是画法不同 —— 桌面那句"立即更新"会覆盖
   * exe 并重启，手机这句要交给系统安装器。
   */
  const update = $derived(upd.getUpdateState());
  const updateBusy = $derived(
    update != null && ["checking", "downloading", "verifying", "applying"].includes(update.phase),
  );
  const updatePct = $derived(
    update?.size ? Math.min(100, Math.round((update.received / update.size) * 100)) : 0,
  );
  let checking = $state(false);
  /** 「清空全部凭据」的二次确认：点一下变成确认条，再点才真删。 */
  let wipeArmed = $state(false);
  let wiping = $state(false);
  const blocked = $derived(devices.getBlockedDevices());
  const clipPeers = $derived(devices.getDevices().filter((d) => d.transport !== "localsend" && d.paired && d.connected));
  const clipOn = $derived(clipPeers.filter((d) => clipboardSyncState(d.id) !== "off").length);

  /** 展开二次确认后把末屏滚到底，避免新增的「取消 / 确认清空」被底部标签栏挡住。 */
  async function armWipe(): Promise<void> {
    wipeArmed = true;
    await tick();
    const main = document.querySelector<HTMLElement>(".appmain");
    if (main) main.scrollTop = main.scrollHeight;
  }

  async function wipeNow(): Promise<void> {
    wiping = true;
    try {
      const n = await api.wipeCredentials();
      wipeArmed = false;
      store.toast(
        n > 0
          ? t("已清空 {n} 台设备的凭据，需重新配对", { n })
          : t("本机没有配对凭据"),
        n > 0 ? "check" : undefined,
      );
    } catch (e) {
      store.toast(
        t("清空失败：{error}", { error: e instanceof Error ? e.message : String(e) }),
        "stop",
      );
    } finally {
      wiping = false;
    }
  }

  async function checkUpdateNow(): Promise<void> {
    checking = true;
    try {
      await upd.checkUpdate(true);
    } catch (e) {
      // 用户主动点的那次失败要说出来（启动时的静默检查失败不打扰）。
      store.toast(
        t("检查更新失败：{error}", { error: e instanceof Error ? e.message : String(e) }),
        "download",
      );
    } finally {
      checking = false;
    }
  }

  async function installUpdateNow(): Promise<void> {
    try {
      await upd.installUpdate();
    } catch (e) {
      store.toast(
        t("更新失败：{error}", { error: e instanceof Error ? e.message : String(e) }),
        "download",
      );
    }
  }

  /** 用系统浏览器打开项目 GitHub 仓库（安卓走 ACTION_VIEW）；失败弹 toast。 */
  async function openRepo(): Promise<void> {
    try {
      await openProjectGitHub();
    } catch (e) {
      store.failed(t("打开 GitHub 仓库"), e);
    }
  }

  /** 用系统浏览器打开 OrbDrop 官网（安卓走 ACTION_VIEW）；失败弹 toast。 */
  async function openWebsite(): Promise<void> {
    try {
      await openProjectWebsite();
    } catch (e) {
      store.failed(t("打开官网"), e);
    }
  }

  const form = $derived(store.form());

  /** 把后端返回的设置写回页面（打开页面时、自动保存回来后）。 */
  function applyServer(next: AppSettings) {
    saved = next;
    downloadMode = next.downloadMode;
    autoAcceptPaired = next.autoAcceptPaired;
    deviceSubdir = next.deviceSubdir;
    autoBroadcast = next.autoBroadcastNew;
    stickerSuggest = next.stickerSuggestEnabled ?? false;
    // 一颗开关两条后端位：任一条开着就显示成开（与桌面端读法一致）。
    relay = next.allowRelay || next.groupRelay;
    transferWorkers = String(next.transferWorkers);
    transferBlockMb = String(next.transferBlockMb);
    trashEnabled = next.shareTrashEnabled !== false;
    trashMaxMb = next.shareTrashMaxMb ?? defaultTrashMaxMb();
    trashMaxEntries = next.shareTrashMaxEntries ?? 200;
    trashRetentionDays = next.shareTrashRetentionDays ?? 7;
    store.resetForm({ deviceName: next.deviceName, port: next.port });
  }

  async function refreshTrashUsage(): Promise<void> {
    try {
      const res = await api.listShareTrash();
      trashUsage = {
        count: res.totalCount,
        bytes: res.totalBytes,
        maxBytes: res.maxBytes,
        maxEntries: res.maxEntries,
      };
    } catch (e) {
      console.error("Load share trash usage failed:", e);
    }
  }

  async function clearTrashAll(): Promise<void> {
    const ok = await store.confirmAction({
      title: t("清空全部"),
      desc: t("将清空全部共享项的回收站快照，清空后无法恢复。"),
      confirmLabel: t("清空"),
      danger: true,
    });
    if (!ok) return;
    trashClearing = true;
    try {
      const n = await api.clearShareTrash(null);
      store.toast(n > 0 ? t("已清空 {n} 条快照", { n }) : t("回收站已经是空的"), "trash");
      await refreshTrashUsage();
    } catch (e) {
      store.failed(t("清空"), e);
    } finally {
      trashClearing = false;
    }
  }

  async function load(): Promise<void> {
    loading = true;
    loadError = null;
    try {
      const s = await api.getSettings();
      languagePref = normalizePreference(s.language);
      adoptLanguagePreference(s.language);
      applyServer(s);
      void refreshTrashUsage();
      // LocalSend 开关独立走 `set_localsend_enabled`，不参与这套表单：这里只读一次显示值，
      // 之后由开关自己更新（保存别的设置时不回写它）。
      localsendEnabled = s.localsendEnabled;
      textDirty = false;
      saveState = "idle";
    } catch (e) {
      loadError = e instanceof Error ? e.message : String(e);
    } finally {
      loading = false;
    }
  }

  onMount(() => {
    // 每次进设置页重灌一次：后端可能被别的窗口/事件改过（端口被占后顺延、名字被裁剪）。
    // 自更新状态：订阅一次（重复调用没有副作用）。

    void upd.watchUpdate();
    void refreshLocalSendStatus();
    void load();
    void devices.loadDevices().catch(console.error);
    // 电池优化白名单：读不到（命令没注册 / 平台没有）就保持"读取中…"，不弹错误 —— 那一行是提示，不是功能。
    void api
      .keepAliveState()
      .then((s) => {
        keepAlive = s;
      })
      .catch(() => {});

    // 中转流量（S-11）是**实时视图**：本机替别人搬的字节随时在涨，读一次只是进页那一刻的快照。
    // 它没有可订阅的事件，所以这一页开着时按 5s 轮询（与桌面端同一个节拍），离开即停。
    void refreshTraffic();
    const trafficTimer = setInterval(() => void refreshTraffic(), 5000);
    // 切到后台 / 锁屏时把文本输入里还没失焦的值提交掉：那条路不一定会触发 `change`，
    // 而输入框里的内容已经算"用户改过了"。
    const flushHidden = () => {
      if (document.visibilityState === "hidden") commitTextEdits();
    };
    document.addEventListener("visibilitychange", flushHidden);
    return () => {
      clearInterval(trafficTimer);
      document.removeEventListener("visibilitychange", flushHidden);
    };
  });

  // 离开设置页（切 tab）时把还在输入框里、尚未失焦的那一格提交掉：`change` 只保证在
  // 用户自己移开焦点时触发，程序化卸载不一定有。保存请求本身不依赖这个组件继续活着。
  // 上次自动保存失败也再试一趟，别让用户刚改的值停在未保存状态；再失败会由全局 toast 报出来。
  onDestroy(() => {
    commitTextEdits();
    if (saveState === "error") scheduleSave();
  });

  /** 读一次"本机替别人中转了多少"（只读的用量记录：不是设置项、不参与保存，失败只进控制台）。 */
  async function refreshTraffic(): Promise<void> {
    try {
      traffic = await api.relayTraffic();
    } catch (e) {
      console.error("Relay traffic load failed:", e);
    }
  }

  /** 数字输入（传输那两项）：编辑态是字符串，保存时取数字并夹进后端的取值域；空 / 非法退回上次的值。 */
  function clampNum(raw: string, lo: number, hi: number, fallback: number): number {
    const digits = raw.replace(/\D/g, "");
    if (!digits) return fallback;
    const n = Number(digits);
    return Number.isFinite(n) ? Math.min(hi, Math.max(lo, n)) : hi;
  }

  async function changeLanguage(next: Locale): Promise<void> {
    const previous = languagePref;
    languagePref = next;
    setLanguagePreference(next);
    try {
      const s = await api.setLanguage(next);
      saved = s;
      store.toast(t("界面语言已切换"), "check");
    } catch (err) {
      languagePref = previous;
      adoptLanguagePreference(previous);
      store.toast(
        t("切换语言失败：{error}", { error: err instanceof Error ? err.message : String(err) }),
      );
    }
  }

  async function toggleLocalSend(next: boolean): Promise<void> {
    const previous = localsendEnabled;
    localsendEnabled = next;
    localSendBusy = true;
    try {
      const s = await setLocalSendEnabled(next);
      localsendEnabled = s.enabled;
      // 保存时 `...saved` 会整份回写；把这一位同步成刚落盘的值。
      if (saved) saved = { ...saved, localsendEnabled: s.enabled };
      store.toast(
        next ? t("LocalSend 兼容已开启") : t("LocalSend 兼容已关闭"),
        "check",
      );
    } catch (e) {
      // 只有写盘失败才弹回；53317 被占用/离线都在状态行里说。
      localsendEnabled = previous;
      store.failed(t("切换 LocalSend 兼容"), e);
    } finally {
      localSendBusy = false;
    }
  }

  /** 状态行的「重试」：叫醒后台 guard 补一拍（不重启，在途传输不断）。 */
  async function retryLocalSend(): Promise<void> {
    localSendBusy = true;
    try {
      await retryLocalSendNow();
    } catch (e) {
      store.failed(t("切换 LocalSend 兼容"), e);
    } finally {
      localSendBusy = false;
    }
  }

  /**
   * 自动保存的请求体。**每次都带整份设置**（后端 `update_settings` 收的就是完整
   * `AppSettings`），没在页面里出现的字段从 `saved` 原样带回。
   */
  function buildRequest() {
    const f = form;
    if (!saved || !f) return null;
    const digits = String(f.port).replace(/\D/g, "");
    const port = digits ? Math.min(65535, Math.max(1, Number(digits))) : saved.port;
    // LocalSend 开关是**立即生效**的（`toggleLocalSend` 自己落盘）：这里显式不带它，
    // 否则一次晚到的保存会把刚切过的开关覆盖回旧值（后端 `None` = 保持原值）。
    const { localsendEnabled: _ignored, ...rest } = saved;
    return {
      ...rest,
      deviceName: f.deviceName.trim() || saved.deviceName,
      language: languagePref,
      port,
      downloadMode: isAndroid ? "Direct" : downloadMode,
      autoAcceptPaired,
      deviceSubdir,
      autoBroadcastNew: autoBroadcast,
      stickerSuggestEnabled: stickerSuggest,
      // 一颗开关管两条路（与桌面端同一个口径）：替其它设备盲转字节 + 替群聊转消息。

      groupRelay: relay,
      allowRelay: relay,
      transferWorkers: clampNum(transferWorkers, 1, 8, saved.transferWorkers),
      transferBlockMb: clampNum(transferBlockMb, 1, 32, saved.transferBlockMb),
      shareTrashEnabled: trashEnabled,
      shareTrashMaxMb: trashMaxMb,
      shareTrashMaxEntries: trashMaxEntries,
      shareTrashRetentionDays: trashRetentionDays,
    };
  }

  /** 把一次改动排进保存队列：没有在飞的请求就立刻发，否则等它回来带上最新值再发。 */
  function scheduleSave(): void {
    if (!saved) return;
    saveAgain = true;
    if (!saving) void runSave();
  }

  /**
   * 自动保存循环：一趟只发一个 `update_settings`；这一趟期间又有改动（`saveAgain`）就再发
   * 一趟。后端返回的是**落盘后的真值**（取值被夹住、语言被规范化），没有新改动、也没有正在
   * 编辑的文本时才写回页面；有改动时保留用户刚输入的那份，下一趟一起带上。
   *
   * 失败不自动重试（写盘失败 / 后端忙时重试只会刷屏）：状态条变成「保存失败」，点它重试；
   * 用户继续改设置也会照常触发下一趟。
   */
  async function runSave(): Promise<void> {
    if (!saved || saving) {
      saveAgain = true;
      return;
    }
    saving = true;
    saveState = "saving";
    let failed = false;
    try {
      while (saveAgain) {
        saveAgain = false;
        const req = buildRequest();
        if (!req) break;
        const next = await api.updateSettings(req);
        if (!saveAgain && !textDirty) {
          applyServer(next);
        } else {
          saved = next;
        }
      }
      saveState = "idle";
      void refreshTrashUsage();
    } catch (e) {
      failed = true;
      saveState = "error";
      store.failed(t("保存设置"), e);
    } finally {
      saving = false;
      // 失败时保留 `saveAgain`：状态条上的「重试」会再发一趟。
      if (!failed && saveAgain) void runSave();
    }
  }

  /** 文本输入提交：失焦 / 回车 / 离开设置页都走这里。 */
  function commitTextEdits(): void {
    if (!textDirty) return;
    textDirty = false;
    scheduleSave();
  }
</script>

{#if loading && !saved}
  <div class="body">
    <div class="card list">
      <EmptyState
        framed={false}
        loading
        title={t("正在读取设置")}
        sub={t("配置都在本机后端，读回来就填上。")}
      />
    </div>
  </div>
{:else if !saved}
  <div class="body">
    <div class="card list">
      <EmptyState framed={false} icon="settings" title={t("读取设置失败")} sub={loadError ?? ""}>
        <button class="btn btn-secondary" type="button" onclick={() => void load()}>{t("重试")}</button>
      </EmptyState>
    </div>
  </div>
{:else}
  <div class="body settings-body">
    {#if saveState === "error"}
      <div class="autosave-bar is-error" role="status">
        <span>{t("保存失败")}</span>
        <button class="btn btn-secondary btn-sm" type="button" onclick={scheduleSave}>{t("重试")}</button>
      </div>
    {/if}
    <div class="sec">
      <div class="sec-label" use:stickyHead><span>{t("语言")}</span></div>
      <div class="card gcard lang-card">
        <div class="srow">
          <label class="slabel" for="mLanguage">{t("界面语言")}<Hint>
            {t("界面正文、托盘菜单与通知栏会立刻切换。首次启动使用系统语言，系统语言不在支持列表里时使用英语。")}
          </Hint></label>
          <LanguageSelect id="mLanguage" value={languagePref} ariaLabel={t("界面语言")} onChange={changeLanguage} />
          <p class="shelp">
            {t("切换后立即生效，界面与通知同步")}
          </p>
        </div>
      </div>
    </div>

    <div class="sec">
      <div class="sec-label" use:stickyHead><span>{t("本机")}</span></div>
      <div class="card gcard">
        <div class="srow">
          <label class="slabel" for="mDeviceName">{t("本机名称")}</label>
          <input
            class="input"
            id="mDeviceName"
            maxlength="20"
            aria-label={t("本机名称")}
            value={form?.deviceName ?? ""}
            oninput={(e: Event) => {
              store.editForm({ deviceName: (e.currentTarget as HTMLInputElement).value });
              textDirty = true;
            }}
            onchange={commitTextEdits}
            onkeydown={(e: KeyboardEvent) => {
              if (e.key === "Enter") (e.currentTarget as HTMLInputElement).blur();
            }}
          />
          <p class="shelp">{t("局域网设备列表里显示的名字")}</p>
        </div>
        <div class="srow">
          <label class="slabel" for="mPort">{t("监听端口")}<Hint>{t("被占用时自动 +1 探测，实际端口显示在设备页。")}</Hint></label>
          <input
            class="input num"
            id="mPort"
            inputmode="numeric"
            aria-label={t("监听端口")}
            value={form?.port ?? ""}
            oninput={(e: Event) => {
              store.editForm({ port: (e.currentTarget as HTMLInputElement).value });
              textDirty = true;
            }}
            onchange={commitTextEdits}
            onkeydown={(e: KeyboardEvent) => {
              if (e.key === "Enter") (e.currentTarget as HTMLInputElement).blur();
            }}
          />
          <p class="shelp">{t("默认 3890；被占用时自动探测 3891–3899")}</p>
        </div>
      </div>
    </div>

    <div class="sec">
      <div class="sec-label" use:stickyHead><span>{t("文件")}</span></div>
      <div class="card gcard">
        <!-- 原型这行是「收件目录」：移动端的收件目录由后端定、不落配置，没有可编辑也没有可回填的值。
             唯一的落盘目录就是下载目录（手动下载与推送接收都写它）。 -->
        <div class="srow">
          <label class="slabel" for="mDownloadDir">{t("下载目录")}<Hint>
            {t("手动「下载到本地」和对端发来的文件都默认存这里（选了「每次选择位置」时，接收需要同意的文件会先让你挑一个目录，挑的那个就是这次接收的根）；接收到的文件默认落在 发送方名 目录下（可由下面那颗开关关掉），按你选中的那些项各自的名字展开（不会和下载的文件混在一层）。")}
          </Hint></label>
          <input class="input" id="mDownloadDir" value={saved.downloadDir} readonly aria-label={t("下载目录")} title={saved.downloadDir} />
        </div>
        <div class="srow toggle-row">
          <div class="srow-top">
            <label class="slabel" for="mDeviceSubdir">{t("文件按发送方分目录")}<Hint>
              {t('打开（默认）：对端发来的文件落在 发送方名 那一层下面 —— 下载目录\\某某的电脑\\…。三件事跟着来：两台设备发同名文件不会互相顶掉；一批文件能按来源整体看、整体清；接收需要同意的文件时，那颗目录框只授权对方在根里 新建一个自己的目录，碰不到根里已经有的东西。')}<br />
              {t('关掉：接收文件和手动下载的文件落在同一层。同名的照旧自动改名 xxx (1).ext；代价是别人发来的 D\\… 会并进你本来就有的 下载目录\\D（已配对设备发来的同名文件是校验通过后原子替换），「每次选择位置」下挑的那个目录也就等于直接让对方往那一层写文件名。')}
            </Hint></label>
            <label class="switch">
              <input
                id="mDeviceSubdir"
                type="checkbox"
                checked={deviceSubdir}
                aria-label={t("文件按发送方分目录")}
                onchange={(e: Event) => {
                  deviceSubdir = (e.currentTarget as HTMLInputElement).checked;
                  scheduleSave();
                }}
              />
              <span class="track"></span>
            </label>
          </div>
          <p class="shelp">{t("接收文件时放进以发送方命名的子目录")}</p>
        </div>
        <div class="srow toggle-row">
          <div class="srow-top">
            <label class="slabel" for="mAutoAcceptPaired">{t("已配对设备自动接收")}<Hint>
              {t("已配对且当前有长连接的设备发来的文件始终直接接收，不弹「接收」。这颗开关只管已配对但当前没有长连接的设备：开启后它们也免确认、直接保存到下载目录（此时下面的「保存位置」对这条不生效）；关闭（默认）时它们仍要你点「接收」，再按「保存位置」决定放到哪里。未配对设备始终需要你确认。")}
            </Hint></label>
            <label class="switch">
              <input
                id="mAutoAcceptPaired"
                type="checkbox"
                checked={autoAcceptPaired}
                aria-label={t("已配对设备自动接收")}
                onchange={(e: Event) => {
                  autoAcceptPaired = (e.currentTarget as HTMLInputElement).checked;
                  scheduleSave();
                }}
              />
              <span class="track"></span>
            </label>
          </div>
          <p class="shelp">{t("无长连接的已配对设备也免确认，直接落下载目录")}</p>
        </div>
        <div class="srow">
          <span class="slabel">{t("保存位置")}</span>
          <!-- 取值是后端的 `DownloadMode`（`Direct` / `AskEachTime`），原型里那两个小写字面量是 mock。 -->
          <label class="radio" class:is-checked={downloadMode === "Direct"}>
            <input
              type="radio"
              name="dlMode"
              checked={downloadMode === "Direct"}
              onchange={() => {
                downloadMode = "Direct";
                scheduleSave();
              }}
            />
            <span class="rmain">
              <span class="rname">{t("直接保存到下载目录")}</span>
              <span class="rdesc">{t("手动下载直接存；接收文件也直接存到下载目录。")}</span>
            </span>
          </label>
          {#if !isAndroid}
          <label class="radio" class:is-checked={downloadMode === "AskEachTime"}>
            <input
              type="radio"
              name="dlMode"
              checked={downloadMode === "AskEachTime"}
              onchange={() => {
                downloadMode = "AskEachTime";
                scheduleSave();
              }}
            />
            <span class="rmain">
              <span class="rname">{t("每次选择位置")}</span>
              <span class="rdesc">{t("手动下载前选择保存位置；接收文件仍保存到下载目录（手机没有可写的目录选择器）。")}</span>
            </span>
          </label>
          {:else}
            <p class="shelp">
              {t("安卓上固定保存到下载目录。")}
            </p>
          {/if}
        </div>
      </div>
    </div>

    <div class="sec">
      <div class="sec-label" use:stickyHead><span>{t("共享项回收站")}</span></div>
      <div class="card gcard">
        <div class="srow toggle-row">
          <div class="srow-top">
            <label class="slabel" for="mShareTrashEnabled">{t("启用共享项回收站")}<Hint>
              {t("开启后，共享项里的旧内容在 WebDAV 覆盖/删除/MOVE/COPY、上传覆盖已有文件、共享树删除前会在本机留一份快照（只存在本机，不上传、不同步，对端不可见）。在资源管理器里直接改删共享目录、新建文件、移除共享项都不留快照。")}
            </Hint></label>
            <label class="switch">
              <input
                id="mShareTrashEnabled"
                type="checkbox"
                checked={trashEnabled}
                aria-label={t("启用共享项回收站")}
                onchange={(e: Event) => {
                  trashEnabled = (e.currentTarget as HTMLInputElement).checked;
                  scheduleSave();
                }}
              />
              <span class="track"></span>
            </label>
          </div>
          <p class="shelp">{t("覆盖或删除前保留旧内容快照")}</p>
        </div>
        <div class="srow">
          <label class="slabel" for="mShareTrashMaxMb">{t("容量上限")}</label>
          <select
            class="input"
            id="mShareTrashMaxMb"
            value={trashMaxMb}
            onchange={(e: Event) => {
              trashMaxMb = Number((e.currentTarget as HTMLSelectElement).value);
              scheduleSave();
            }}
          >
            {#each [...new Set([256, 512, 1024, 2048, 5120, trashMaxMb])].sort((a, b) => a - b) as mb}
              <option value={mb}>{t("{n} MB", { n: mb })}</option>
            {/each}
          </select>
          <p class="shelp">{t("超过上限时按最旧优先淘汰；单条大于上限时跳过快照并放行原操作")}</p>
        </div>
        <div class="srow">
          <label class="slabel" for="mShareTrashMaxEntries">{t("最大条数")}</label>
          <select
            class="input"
            id="mShareTrashMaxEntries"
            value={trashMaxEntries}
            onchange={(e: Event) => {
              trashMaxEntries = Number((e.currentTarget as HTMLSelectElement).value);
              scheduleSave();
            }}
          >
            {#each [...new Set([50, 100, 200, 500, trashMaxEntries])].sort((a, b) => a - b) as n}
              <option value={n}>{t("{n} 条", { n })}</option>
            {/each}
          </select>
          <p class="shelp">{t("一个被覆盖/删除的文件或一整棵目录树算 1 条")}</p>
        </div>
        <div class="srow">
          <label class="slabel" for="mShareTrashRetentionDays">{t("保留天数")}</label>
          <select
            class="input"
            id="mShareTrashRetentionDays"
            value={trashRetentionDays}
            onchange={(e: Event) => {
              trashRetentionDays = Number((e.currentTarget as HTMLSelectElement).value);
              scheduleSave();
            }}
          >
            {#each [...new Set([1, 7, 30, 0, trashRetentionDays])].sort((a, b) => a - b) as d}
              <option value={d}>{d === 0 ? t("永久（仅受容量/条数限制）") : t("{n} 天", { n: d })}</option>
            {/each}
          </select>
          <p class="shelp">{t("过期条目在启动、新增快照或打开回收站时惰性清理")}</p>
        </div>
        <div class="srow">
          <span class="slabel">{t("当前占用")}</span>
          <p class="shelp">
            {#if trashUsage}
              {t("{count} 项 · {used} / 上限 {max}（最多 {entries} 条）", {
                count: trashUsage.count,
                used: formatFileSize(trashUsage.bytes),
                max: formatFileSize(trashUsage.maxBytes),
                entries: trashUsage.maxEntries,
              })}
            {:else}
              {t("正在读取占用…")}
            {/if}
          </p>
          <div style="display:flex;flex-wrap:wrap;gap:calc(8 * var(--u));margin-top:calc(4 * var(--u));">
            <button
              class="btn btn-secondary btn-sm"
              type="button"
              onclick={() => store.openSheet({ kind: "shareTrash", shareId: null, relPath: null, name: "" })}
            >{t("查看全部…")}</button>
            <button
              class="btn btn-danger btn-sm"
              type="button"
              disabled={trashClearing || !trashUsage?.count}
              onclick={() => void clearTrashAll()}
            >{t("清空全部")}</button>
          </div>
        </div>
      </div>
    </div>

    <div class="sec">
      <div class="sec-label" use:stickyHead><span>{t("传输")}</span></div>
      <div class="card gcard">
        <div class="srow">
          <label class="slabel" for="mTransferWorkers">{t("传输并发数")}<Hint>
            {t("一次接收同时跑几路传输（一块 / 一个文件算一路）。局域网上 4 就够把千兆喂饱，调到 8 以上只会把连接、句柄与磁盘队列都堆起来，反而互相拖。取值 1–8，超出范围会在保存时夹住。")}
          </Hint></label>
          <input
            class="input num"
            id="mTransferWorkers"
            inputmode="numeric"
            aria-label={t("传输并发数")}
            value={transferWorkers}
            oninput={(e: Event) => {
              transferWorkers = (e.currentTarget as HTMLInputElement).value;
              textDirty = true;
            }}
            onchange={commitTextEdits}
            onkeydown={(e: KeyboardEvent) => {
              if (e.key === "Enter") (e.currentTarget as HTMLInputElement).blur();
            }}
          />
        </div>
        <div class="srow">
          <label class="slabel" for="mTransferBlockMb">{t("分块大小（MB）")}<Hint>
            {t("大文件按它切片、片与片之间并行。4MB 在千兆下约 33ms 一块 —— 取消 / 失败的可感知延迟就在这个尺度，同时「一块要重传」的代价也不大。取值 1–32，超出范围会在保存时夹住；再大就不是并行，而是「一次传半个文件」。")}
          </Hint></label>
          <input
            class="input num"
            id="mTransferBlockMb"
            inputmode="numeric"
            aria-label={t("分块大小（MB）")}
            value={transferBlockMb}
            oninput={(e: Event) => {
              transferBlockMb = (e.currentTarget as HTMLInputElement).value;
              textDirty = true;
            }}
            onchange={commitTextEdits}
            onkeydown={(e: KeyboardEvent) => {
              if (e.key === "Enter") (e.currentTarget as HTMLInputElement).blur();
            }}
          />
        </div>
      </div>
    </div>

    <div class="sec">
      <div class="sec-label" use:stickyHead><span>{t("运行")}</span></div>
      <div class="card gcard">
        <div class="srow toggle-row">
          <div class="srow-top">
            <label class="slabel" for="mAutoBroadcast">{t("添加后自动共享")}<Hint>
              {t("打开时：新添加的目录 / 文件自动打开广播开关，当场就对长连接设备可见（与每一项自己那个开关是同一个东西，加完随时可以单独关掉）。")}<br />
              {t("默认关闭，只作用于之后添加的：已在列表里的共享项开关一个都不动 —— 手动改过的不会被这里翻回来。")}
            </Hint></label>
            <label class="switch">
              <input
                id="mAutoBroadcast"
                type="checkbox"
                checked={autoBroadcast}
                aria-label={t("添加后自动共享")}
                onchange={(e: Event) => {
                  autoBroadcast = (e.currentTarget as HTMLInputElement).checked;
                  scheduleSave();
                }}
              />
              <span class="track"></span>
            </label>
          </div>
          <p class="shelp">{t("新添加的目录/文件自动开启共享")}</p>
        </div>
        <div class="srow toggle-row">
          <div class="srow-top">
            <label class="slabel" for="mStickerSuggest">{t("联网补足表情")}<Hint>
              {t("本地 ChineseBQB 始终可用：在输入框上方先显示本地候选，点一张就按普通图片消息直接发送，不等网络。")}<br />
              {t("打开后，本地候选先显示，斗图啦 HTML 搜索的结果随后追加在后面；不设数量上限（只读公开页面，可能受对方反爬影响；某些查询没有结果）。")}<br />
              {t("默认关闭；关着时不会把输入发给任何站点，本地候选照常显示。首次使用会下载一次本地索引（约 3.3 MB，7 天缓存），与这颗开关无关。")}
            </Hint></label>
            <label class="switch">
              <input
                id="mStickerSuggest"
                type="checkbox"
                checked={stickerSuggest}
                aria-label={t("联网补足表情")}
                onchange={(e: Event) => {
                  stickerSuggest = (e.currentTarget as HTMLInputElement).checked;
                  if (stickerSuggest) {
                    store.toast(t("开启后，本地候选先显示，斗图啦的搜索结果随后联网追加；目标站点会看到本机 IP。"), "check");
                  }
                  scheduleSave();
                }}
              />
              <span class="track"></span>
            </label>
          </div>
          <p class="shelp">{t("本地候选之后追加联网结果")}</p>
        </div>
      </div>
    </div>

    <div class="sec">
      <div class="sec-label" use:stickyHead><span>{t("中转")}</span></div>
      <div class="card gcard">
        <div class="srow toggle-row">
          <div class="srow-top">
            <label class="slabel" for="mRelay">{t("允许中转")}<Hint>
              {t("打开后本机替别人做事，两条路都在这一个开关里：")}<br />
              {t('① 替其它设备盲转字节：两台设备在同一张 Wi-Fi 上互相连不上时（有些 AP 会把客户端之间的流量隔开），本机连着 A 也连着 B，就替它们搬字节 —— 能直连就直连，数据端到端加密，本机只搬字节、看不到内容。不限已配对设备：开着就允许，同网段里能到达本机的任意设备都可以借（强制保留的只有"到对方给的那个地址核实目标身份"这一关，少了它本机就成了给任意局域网地址开隧道的工具）。')}<br />
              {t("② 替群聊中转消息：群里两个成员互相够不着时（跨网段、只有本机跟它们都连得上），本机替它们把消息转一份，最多 3 跳，同一份转过一次就不再转（不来回绕圈）。")}<br />
              {t("默认打开：两条路都占本机上行带宽 —— 这笔开销该不该出由你定，首次启动就是开的，不想出这笔开销就关掉；对端之间直连得了时，这个开关开不开都一样。关闭会立刻收掉本机正在替别人转的每一条。")}
            </Hint></label>
            <label class="switch">
              <input
                id="mRelay"
                type="checkbox"
                checked={relay}
                aria-label={t("允许中转")}
                onchange={(e: Event) => {
                  relay = (e.currentTarget as HTMLInputElement).checked;
                  scheduleSave();
                }}
              />
              <span class="track"></span>
            </label>
          </div>
          <p class="shelp">{t("本机替够不着彼此的其它设备搬字节、替够不着的同群成员转消息；会占用本机上行带宽")}</p>
        </div>
        <div class="srow">
          <div class="srow-top">
            <label class="slabel" for="mLocalSend">{t("支持 LocalSend 协议")}<Hint>
              {t("默认关闭。打开且本机在线时，会加入 UDP 53317 组播，与局域网里的 LocalSend 设备互相发现并收发消息/文件；本机离线时自动停止，关掉后不再监听。")}<br />
              {t("LocalSend 设备不配对、不进聊天群，只走一对一；文本和图片始终自动接收并显示在会话里，普通文件仍要你确认。")}
            </Hint></label>
            <label class="switch">
              <input
                id="mLocalSend"
                type="checkbox"
                checked={localsendEnabled}
                disabled={localSendBusy}
                data-localsend
                aria-label={t("支持 LocalSend 协议")}
                onchange={(e: Event) =>
                  void toggleLocalSend((e.currentTarget as HTMLInputElement).checked)}
              />
              <span class="track"></span>
            </label>
          </div>
          <p class="shelp">{t("开启后立即生效。53317 被占用时先回落主端口，端口空出后自动接管；不会因此自动关闭。")}</p>
          {#if localSendView}
            <div class="shelp-row">
              <p class="shelp tone-{localSendTone(localSendView.tone)}">
                {localSendView.text}
              </p>
              {#if localSendView.retry}
                <button
                  class="btn btn-secondary btn-sm"
                  type="button"
                  disabled={localSendBusy}
                  onclick={() => void retryLocalSend()}
                >{t("重试")}</button>
              {/if}
            </div>
          {/if}
        </div>
        <div class="srow">
          <span class="slabel">{t("中转流量")}<Hint>
            {t("本机替别人中转累计搬过的数据量（收发两个方向之和）与连接数 —— 中转方的代价就是上行带宽，这里就是这笔账。")}<br />
            {t("只统计本机当中转方替别人搬的那部分：替其它设备盲转的字节，以及替群聊转发出去的消息。本机自己发出去、经别人中转，不在这个数里。")}<br />
            {t("连接数只数盲转的连接（消息中转不算一条连接）。它是落了盘的记录（`config.toml` 的 `relayBytesTotal` / `relayConnsTotal`），重启接着算。")}
          </Hint></span>
          {#if traffic && (traffic.bytes > 0 || traffic.connections > 0)}
            <p class="shelp">
              {traffic.connections > 0
                ? t("累计 {size} · {n} 条连接", { size: formatFileSize(traffic.bytes), n: traffic.connections })
                : t("累计 {size}", { size: formatFileSize(traffic.bytes) })}
            </p>
          {:else}
            <p class="shelp">{t("还没有替别人中转 —— 有设备借本机中转之后才会有")}</p>
          {/if}
        </div>
      </div>
    </div>

    <div class="sec">
      <div class="sec-label" use:stickyHead><span>{t("后台与通知")}</span></div>
      <div class="card gcard">
        <div class="srow">
          <div class="srow-top">
            <span class="slabel">{t("保活与通知")}</span>
            <button
              class="btn btn-secondary btn-sm"
              type="button"
              onclick={() => store.openSheet({ kind: "keepAlive" })}
            >
              {t("检查")}
            </button>
          </div>
          <p class="shelp">
            {t(
              "电池优化：{status}。留在默认档时系统会在后台冻结应用。",
              {
                status:
                  keepAlive === null
                    ? t("读取中…")
                    : keepAlive.batteryOptimizationIgnored
                      ? t("已允许")
                      : t("未允许"),
              },
            )}
          </p>
        </div>
      </div>
    </div>

    <div class="sec">
      <div class="sec-label" use:stickyHead><span>{t("版本与更新")}</span></div>
      <!-- 原型末尾还有一张「OrbDrop 移动端 / 需求 v0.5…」的卡片，而且这一行底下压着一句
           "更新包先试 GitHub…"的小字 —— 两张都**不搬**：版本号这里本来就有，卡片只是把同一件
           事说第二遍，小字则在出错时和真正的报错抢视线。 -->
      <div class="card gcard">
        <div class="srow">
          <div class="srow-top update-row">
            <div class="sver-main">
              <span class="slabel">{t("当前版本")}<Hint>
                {t("更新包先试 GitHub、连不上或太慢（几 KB/s）自动切 Gitee，两条都是同一个包。")}<br />
                {t("装之前会校验 sha256 与开发者签名：签名对不上的一律拒装（发布仓被换包也装不进来）。")}<br />
                {t("桌面端是单文件 exe：更新时用新版本覆盖当前这个文件并自动重启，更新完依旧只有一个 exe（设置、日志、传输记录都在数据目录里，不受影响）。")}<br />
                {t("安卓端下的是 APK，装的时候系统会弹一次确认 —— 非系统应用不能静默安装。")}
              </Hint></span>
              <span class="sver-meta">
                <span class="sver num">v{update?.current ?? "…"}</span>
                {#if update && ["checking", "uptodate", "verifying", "applying"].includes(update.phase)}
                  <span class="sver-status">{updateStatusText(update)}</span>
                {/if}
              </span>
            </div>
            <div class="sver-side">
              <button
                class="btn btn-secondary btn-sm"
                type="button"
                disabled={checking || updateBusy}
                onclick={() => void checkUpdateNow()}
              >
                {checking ? t("检查中…") : t("检查更新")}
              </button>
              {#if update?.phase === "available"}
                <button
                  class="btn btn-primary btn-sm"
                  type="button"
                  disabled={upd.isApplying()}
                  onclick={() => void installUpdateNow()}
                >
                  {upd.isApplying() ? t("准备中…") : t("立即更新")}
                </button>
              {/if}
            </div>
          </div>
          {#if update?.phase === "available"}
            <p class="shelp">
              {update.size
                ? t("有新版 v{version} · {size}", { version: update.version ?? "", size: formatFileSize(update.size) })
                : t("有新版 v{version}", { version: update.version ?? "" })}
            </p>
            <UpdateNotes
              notes={update.notes}
              empty={t("下载完会打开系统安装器，需要你确认一次安装（非系统应用不能静默安装）。")}
            />
          {/if}
          {#if update?.phase === "downloading" || update?.phase === "verifying"}
            <div class="pbar"><i style="width:{updatePct}%"></i></div>
          {/if}
          {#if update && (update.phase === "downloading" || update.phase === "error") && updateStatusText(update)}
            <p class="shelp" class:tone-danger={update.phase === "error"}>
              {updateStatusText(update)}
            </p>
          {/if}
        </div>
        <!-- 项目链接：GitHub 仓库与官网并排一行，只保留按钮，不显示网址。 -->
        <div class="srow">
          <div class="srow-top">
            <span class="slabel">{t("GitHub 与官网")}<Hint>
              {t("在浏览器里打开 OrbDrop 的 GitHub 仓库与官网：源码、发行版、问题反馈与产品介绍。")}
            </Hint></span>
            <span class="srow-actions">
              <button
                class="btn btn-secondary btn-sm"
                type="button"
                aria-label={t("打开 GitHub 仓库")}
                onclick={() => void openRepo()}
              >
                <GitHubMark size={16} />
              </button>
              <button
                class="btn btn-secondary btn-sm"
                type="button"
                aria-label={t("打开官网")}
                onclick={() => void openWebsite()}
              >
                <Icon name="globe" />
              </button>
            </span>
          </div>
        </div>
      </div>
    </div>

    {#if clipPeers.length > 0}
      <div class="sec ua-set-sec-gap">
        <div class="card gcard">
          <button
            class="srow srow-link"
            type="button"
            onclick={() => store.openSheet({ kind: "clipboardSync" })}
          >
            <span class="srow-top">
              <span class="slabel">{t("剪贴板同步")}</span>
              <span class="srow-link-side">
                <span class="srow-link-meta">{t("{n} 台进行中", { n: clipOn })}</span>
                <span class="srow-chev" aria-hidden="true"><Icon name="chev" /></span>
              </span>
            </span>
          </button>
        </div>
      </div>
    {/if}
    {#if blocked.length > 0}
      <div class="sec ua-set-sec-gap">
        <div class="card gcard">
          <button
            class="srow srow-link"
            type="button"
            onclick={() => store.openSheet({ kind: "blockedDevices" })}
          >
            <span class="srow-top">
              <span class="slabel">{t("已拉黑设备")}</span>
              <span class="srow-link-side">
                <span class="srow-link-meta">{t("{n} 台", { n: blocked.length })}</span>
                <span class="srow-chev" aria-hidden="true"><Icon name="chev" /></span>
              </span>
            </span>
          </button>
        </div>
      </div>
    {/if}

    <div class="sec">
      <div class="sec-label" use:stickyHead><span>{t("危险操作")}</span></div>
      <div class="card gcard">
        <div class="srow">
          <div class="srow-top">
            <span class="slabel">{t("配对凭据")}<Hint>
              {t("全部设备的 token 存在本机数据目录的一个文件里（仅遮挡、非加密）。这里是唯一的删除入口：清空后所有设备回到「未配对」需重新配对，已写进 Beyond Compare 的 WebDAV profile 也一并清掉。")}
            </Hint></span>
            {#if !wipeArmed}
              <button
                class="btn btn-danger btn-sm"
                type="button"
                onclick={() => void armWipe()}
              >{t("清空全部凭据")}</button>
            {/if}
          </div>
          {#if wipeArmed}
            <p class="shelp tone-danger">{t("清空后所有设备需配对")}</p>
            <div class="danger-actions">
              <button
                class="btn btn-secondary btn-sm"
                type="button"
                disabled={wiping}
                onclick={() => (wipeArmed = false)}
              >{t("取消")}</button>
              <button
                class="btn btn-danger btn-sm"
                type="button"
                disabled={wiping}
                onclick={() => void wipeNow()}
              >{wiping ? t("清空中…") : t("确认清空")}</button>
            </div>
          {/if}
        </div>
      </div>
    </div>
  </div>
{/if}