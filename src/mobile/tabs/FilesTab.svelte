<script lang="ts">
  import { onMount } from "svelte";
  import Icon from "$lib/components/Icon.svelte";
  import EmptyState from "$lib/components/EmptyState.svelte";
  import FileTile from "../components/FileTile.svelte";
  import LocalTreeNode from "../components/LocalTreeNode.svelte";
  import BrowseTreeNode from "../components/BrowseTreeNode.svelte";
  import TreeCollapse from "$lib/components/TreeCollapse.svelte";

  import * as store from "../store.svelte";
  import * as api from "$lib/api";
  import * as chat from "$lib/stores/chat.svelte";
  import * as devices from "$lib/stores/devices.svelte";
  import * as sharesStore from "$lib/stores/shares.svelte";
  import { createLongPress } from "../longPress";
  import { handleNameTipClick } from "../nameTip.svelte";
  import { fetchLocalTree, openLocalShareEntry } from "../shareTree";
  import { tablist } from "$lib/roving";
  import { t } from "$lib/i18n.svelte";
  import type { BrowseDownload, FilesSeg } from "../store.svelte";
  import { formatFileSize, receivedFileMeta, shareUnavailable, shareUnavailableHint, shareWriteAllowed } from "$lib/types";
  import type { InboxEntry, PeerDevice, PeerShareItem, ShareItem, TreeEntry } from "$lib/types";

  const seg = $derived(store.currentSeg());
  const inbox = $derived(store.getInbox());
  const invites = $derived(store.pendingInvites());
  const transfers = $derived(store.activeTransfers());
  const activeDownloads = $derived(store.activeBrowseDownloads());
  /** 与底部「文件」页签共用同一个未处理数：待接收 + 进行中（推送与浏览下载）。 */
  const inboxOpenCount = $derived(store.fileOpenCount());
  /** 「传输」页签数的是**两路**：会话里的推送 + 浏览里正在下的对端文件。 */
  const transferCount = $derived(transfers.length + activeDownloads.length);
  const inboxState = $derived(store.inboxState());

  /** 本机共享项：与桌面端 `LocalTab` 共用同一个 store / 同一批命令，只是换一套移动端布局。 */
  const localShares = $derived(sharesStore.getShares());
  const localLoading = $derived(sharesStore.isSharesLoading());
  const localError = $derived(sharesStore.getSharesError());
  const shareAccess = $derived(store.getShareAccess());
  const browseDevices = $derived(devices.getDevices().filter((d) => d.connected));
  const connectedDevices = $derived(devices.getDevices().filter((d) => d.connected));
  const hasActiveBroadcast = $derived(localShares.some((s) => s.broadcastEnabled && !shareUnavailable(s)));
  const noLiveBroadcast = $derived(hasActiveBroadcast && connectedDevices.length === 0);

  const SEGS: { id: FilesSeg; label: string }[] = [
    { id: "inbox", label: "收件" },
    { id: "local", label: "本机" },
    { id: "browse", label: "浏览" },
  ];

  /** 段角标：收件数「待接收」与进行中的传输（不含已接收，已接收只在列表小标题显示）；本机数共享项；浏览数可浏览设备。 */
  function segCount(id: FilesSeg): number {
    if (id === "inbox") return inboxOpenCount;
    if (id === "local") return localShares.length;
    return browseDevices.length;
  }

  /** 本机段进入时拉一次清单与权限状态；从系统授权页回来时重读权限。 */
  $effect(() => {
    if (seg !== "local") return;
    void sharesStore.loadShares();
    void store.refreshShareAccess();
  });

  onMount(() => {
    void store.refreshShareAccess();
    const onVisible = () => {
      if (document.visibilityState === "visible") void store.refreshShareAccess();
    };
    document.addEventListener("visibilitychange", onVisible);
    // 树里删掉一项后本机就地刷新，不等 watcher 的防抖与 `/shares` 的重新拉取
    // （与桌面端 `od:entry-deleted` 那条同一个思路，只是手机上名字叫 `od:local-tree-changed`）。
    const onTreeChanged = (e: Event) => {
      const d = (e as CustomEvent).detail as { shareId?: string } | undefined;
      if (!d?.shareId) return;
      treeRefresh += 1;
      void reloadLocalRoot(d.shareId);
    };
    document.addEventListener("od:local-tree-changed", onTreeChanged);
    return () => {
      document.removeEventListener("visibilitychange", onVisible);
      document.removeEventListener("od:local-tree-changed", onTreeChanged);
    };
  });

  function addLocalShare(): void {
    store.openSheet({ kind: "sharePath" });
  }

  async function grantShareAccess(): Promise<void> {
    try {
      await store.requestShareAccess();
      store.toast(t("已打开系统设置：打开「所有文件访问」后返回"), "check");
    } catch (e) {
      store.failed(t("打开「所有文件访问」设置"), e);
    }
  }

  async function setBroadcast(s: ShareItem, enabled: boolean): Promise<void> {
    try {
      await sharesStore.toggleBroadcast(s.id, enabled);
      const label = enabled
        ? (connectedDevices.length > 0
          ? t("已开启广播 · 自动广播至 {names}", { names: connectedDevices.map(devices.deviceShortName).join(t("、")) })
          : t("已开启广播 · 暂无长连接设备，请在设备列表建立连接"))
        : t("已停止广播该共享项");
      store.toast(label, enabled ? "share" : "lock");
    } catch (e) {
      store.failed(t("切换广播"), e);
    }
  }

  // ── 本机共享项：点一下展开目录 / 长按打开菜单 ─────────────────────────────────
  //
  // 桌面端是本机页右键菜单 + 双击展开（`LocalTab` / `TreeNode`）；手机没有右键，所以按
  // 文件管理器的手感来：**短按 = 主操作**（目录展开、文件打开），**长按 = 菜单**
  // （共享项根 = 原来的 `ShareActionsSheet`，树里的项 = `ShareEntryActionsSheet`）。
  // 行内不再放「⋯」：省下来的宽度留给名字与路径。
  interface LocalTreeState {
    expanded: boolean;
    entries: TreeEntry[];
    loaded: boolean;
    loading: boolean;
    error: string | null;
  }
  let localTrees = $state<Record<string, LocalTreeState>>({});
  // 尚未展开过的共享项用这个只读占位：模板里只读状态，建条目必须发生在事件处理里，
  // 否则等于在渲染期写 `$state`（Svelte 5 抛 state_unsafe_mutation，整块列表渲染中断）。
  const EMPTY_LOCAL_TREE: LocalTreeState = Object.freeze({
    expanded: false,
    entries: [],
    loaded: false,
    loading: false,
    error: null,
  });
  /** 删除树里的一项后递增：已加载的节点各自重拉那一层（与桌面 `refreshSignal` 同一套）。 */
  let treeRefresh = $state(0);

  function localTree(shareId: string): LocalTreeState {
    return localTrees[shareId] ?? EMPTY_LOCAL_TREE;
  }

  function ensureLocalTree(shareId: string): LocalTreeState {
    let st = localTrees[shareId];
    if (!st) {
      localTrees = {
        ...localTrees,
        [shareId]: { expanded: false, entries: [], loaded: false, loading: false, error: null },
      };
      // 必须从 `$state` 里**重新读**：上面交给它的是普通对象，模板要通知的是代理那一份。
      st = localTrees[shareId];
    }
    return st;
  }

  /** 拉共享项根那一层；失败时保留错误边界（界面只显示「读取目录失败 + 重试」）。 */
  async function loadLocalRoot(shareId: string): Promise<void> {
    const st = ensureLocalTree(shareId);
    if (st.loading) return;
    st.loading = true;
    st.error = null;
    try {
      st.entries = await fetchLocalTree(shareId, "");
      st.loaded = true;
    } catch (e) {
      st.error = e instanceof Error ? e.message : String(e);
    } finally {
      st.loading = false;
    }
  }

  /** 展开 / 收起共享项根这一层；第一次展开时拉 `/tree`（失败也保持展开，显示可重试的失败行）。 */
  async function toggleLocalTree(s: ShareItem): Promise<void> {
    if (!s.isDir || shareUnavailable(s)) return;
    const st = ensureLocalTree(s.id);
    st.expanded = !st.expanded;
    if (!st.expanded || st.loaded || st.loading) return;
    await loadLocalRoot(s.id);
  }

  /** 删除后重拉共享项根那一层（展开状态与已加载标记保持不变）。 */
  async function reloadLocalRoot(shareId: string): Promise<void> {
    const st = localTrees[shareId];
    if (!st?.loaded) return;
    try {
      st.entries = await fetchLocalTree(shareId, "");
      st.error = null;
    } catch (e) {
      st.error = e instanceof Error ? e.message : String(e);
    }
  }

  let pressingShare = $state<string | null>(null);
  /** 这一次按住的共享项：长按回调触发时用它开对应的菜单。 */
  let pressedShare: ShareItem | null = null;

  const sharePress = createLongPress(() => {
    pressingShare = null;
    const s = pressedShare;
    if (s) store.openSheet({ kind: "shareActions", shareId: s.id });
  });

  /** 收件长按：移动端没有右键，文件操作表就是这一行的上下文菜单。 */
  let pressingInbox = $state<string | null>(null);
  let pressedInbox: InboxEntry | null = null;
  let inboxLongPressed = false;
  const inboxPress = createLongPress(() => {
    pressingInbox = null;
    inboxLongPressed = true;
    const f = pressedInbox;
    pressedInbox = null;
    if (f) store.openSheet({ kind: "fileActions", entry: f });
  });

  function startInboxPress(e: PointerEvent, f: InboxEntry): void {
    pressingInbox = f.path;
    pressedInbox = f;
    inboxLongPressed = false;
    inboxPress.start(e);
  }

  function endInboxPress(): void {
    pressingInbox = null;
    inboxPress.end();
  }

  /** 短按：直接用系统应用打开；长按才打开操作表（保存 / 复制 / 删除）。 */
  async function openInbox(f: InboxEntry): Promise<void> {
    if (inboxLongPressed) {
      inboxLongPressed = false;
      return;
    }
    if (inboxPress.consumed()) return;
    try {
      await api.openPath(f.path);
    } catch (e) {
      store.toast(t("打开失败：{error}", { error: e instanceof Error ? e.message : String(e) }));
    }
  }

  function startSharePress(e: PointerEvent, s: ShareItem): void {
    pressingShare = s.id;
    pressedShare = s;
    sharePress.start(e);
  }

  function endSharePress(): void {
    pressingShare = null;
    sharePress.end();
  }

  /** 短按共享项根：目录展开 / 收起，文件用系统应用打开。 */
  function activateLocalShare(s: ShareItem): void {
    if (sharePress.consumed()) return;
    if (shareUnavailable(s)) {
      store.toast(shareUnavailableHint(s));
      return;
    }
    if (s.isDir) {
      void toggleLocalTree(s);
      return;
    }
    void openLocalFile(s);
  }

  async function openLocalFile(s: ShareItem): Promise<void> {
    try {
      await openLocalShareEntry(s, "");
    } catch (e) {
      store.failed(t("打开"), e);
    }
  }

  /**
   * 收件行的副行。`from` 在本机自己下载的那些上是空串（后端只在推送落盘时写发送方目录名），
   * 空的那一段就地省掉 —— 原型里这一列永远有值，真数据不一定。
   */
  function inboxMeta(f: InboxEntry): string {
    return receivedFileMeta(f.from, f.isDir, f.size, f.modified);
  }

  /** 进度条宽度：后端给的是 0–100 的百分数，夹一道免得越界把条画穿。 */
  function pctOf(pct: number): number {
    return Math.min(100, Math.max(0, Math.round(pct)));
  }

  /** 浏览下载的百分比：对端没报大小时不编数字（那一档只显示已收字节 / 「下载中」）。 */
  function downloadPct(d: BrowseDownload): number {
    return d.total > 0 ? pctOf((d.received / d.total) * 100) : 0;
  }

  // ── 浏览段 ────────────────────────────────────────────────────────────────

  // 只有**长连接**设备能浏览（F-25）：对端的共享项只发给与它保持长连接的设备，没建链的
  // 设备根本没有可列的东西。判据与桌面端 `App.svelte` 那个 `browsers` 完全一样 ——
  // 两端说同一句话：设备选择器在不在，本身就是那一档状态（`connected` 已蕴含 `paired`）。
  const browsePeer = $derived(store.getBrowsePeer());
  /** 选择器里展示的设备：`browsePeer` 还没落定时先借第一台，避免首帧没有摘要而跳一下。 */
  const browseDevice = $derived(browseDevices.find((d) => d.id === browsePeer) ?? browseDevices[0] ?? null);
  const shares = $derived(store.browseSharesOf());
  const browseState = $derived(store.browseState());

  // 正在浏览的那台断开长连接（掉线 / 手动断开）后就不在可浏览集合里了：清掉选中，
  // 别让底下列着已经读不到的旧共享项（桌面端同样自动回落，见 App.svelte 那条 $effect）。
  $effect(() => {
    const peer = browsePeer;
    const live = browseDevices;
    if (peer !== null && !live.some((d) => d.id === peer)) store.clearBrowsePeer();
  });

  // 进浏览段时替用户挑第一台：原型 `browseDev` 一开始就指着 d1。不挑的话底下列的是
  // 「对方还没有共享项」—— 看着像对端没共享，其实是本机还没选设备（store 里没选就拉不了）。
  $effect(() => {
    if (seg !== "browse" || browsePeer !== null) return;
    const first = browseDevices[0];
    if (first) void store.selectBrowsePeer(first.id);
  });

  /** 共享项那一行的副行：目录给直接子项数，文件给大小；拿不到时退回中性说法（不报 0 B）。 */
  function shareMeta(s: PeerShareItem): string {
    if (shareUnavailable(s)) return t("路径不可用，已暂停对外共享");
    if (!s.isDir) return typeof s.size === "number" ? formatFileSize(s.size) : t("单个文件");
    return typeof s.itemCount === "number" ? t("{n} 项", { n: s.itemCount }) : t("文件夹");
  }

  /** 本机共享项根层状态行的缩进：按深度算（16 + depth * 20），长度走 `--u` 缩放。 */
  function indent(depth: number, base = 0): string {
    return `padding-left:calc(${16 + base + depth * 20} * var(--u))`;
  }
</script>

{#snippet browseTriggerSummary(device: PeerDevice)}
  <span class="device-tile"><Icon name="devices" /></span>
  <span class="fmain">
    <!-- svelte-ignore a11y_click_events_have_key_events -->
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <span class="fname2" title={devices.deviceShortName(device)} onclick={(e) => handleNameTipClick(e, devices.deviceShortName(device))}>{devices.deviceShortName(device)}</span>
    <span class="fmeta device-meta"><span class="num">{device.ip}:{device.port}</span></span>
  </span>
  <span class="device-count">{t("{total} 台", { total: browseDevices.length })}</span>
{/snippet}

<div class="seg" role="tablist" aria-label={t("文件视图")} use:tablist>
  {#each SEGS as s (s.id)}
    <button
      class="seg-item"
      class:active={seg === s.id}
      type="button"
      role="tab"
      aria-selected={seg === s.id}
      onclick={() => store.setSeg(s.id)}
    >
      {t(s.label)}
      {#if segCount(s.id) > 0}<span class="segn num">{segCount(s.id)}</span>{/if}
    </button>
  {/each}
</div>

{#if seg === "inbox"}
  <div class="body">
    {#if invites.length}
      <div class="sec">
        <div class="sec-label"><span>{t("待接收")}</span></div>
        <div class="stack">
          {#each invites as inv (inv.msg.id)}
            <!-- 发送方名字取设备名：原型那条 mock 带了 `fromName`，真实的文件消息里只有 peerId。 -->
            <div class="pend">
              <div class="pend-top">
                <span class="pend-chip"><Icon name="download" />{t("待接收")}</span>
                <span class="pend-who">{t("来自 {name}", { name: chat.deviceNameOf(inv.peerId) })}</span>
              </div>
              <div class="pend-body">
                <FileTile name={inv.msg.name} isDir={inv.msg.isDir} />
                <span class="fmain">
                  <!-- svelte-ignore a11y_click_events_have_key_events -->
                  <!-- svelte-ignore a11y_no_static_element_interactions -->
                  <span class="fname2" onclick={(e) => handleNameTipClick(e, inv.msg.name)}>{inv.msg.name}</span>
                  <span class="fmeta">{t("{size} · 保存到收件目录", { size: inv.msg.size || t("文件") })}</span>
                </span>
              </div>
              <div class="pend-acts">
                <button
                  class="btn btn-secondary"
                  type="button"
                  onclick={() => void store.answerInvite(inv.msg, false)}>{t("拒绝")}</button
                >
                <button
                  class="btn btn-primary"
                  type="button"
                  onclick={() => void store.answerInvite(inv.msg, true)}>{t("接收")}</button
                >
              </div>
            </div>
          {/each}
        </div>
      </div>
    {/if}

    <!-- 进行中的传输并进「收件」：同一页里就能看到进度，不用再切一个页签。传输方向仍由
         每行的副行写明（发送至 / 接收自 / 下载自），空的时候整段不画。 -->
    {#if transferCount}
      <div class="sec">
        <div class="sec-label"><span>{t("进行中")}</span></div>
        <div class="card list">
          {#each transfers as item (item.id)}
            <div class="trow">
              <div class="t-top">
                <FileTile name={item.name} isDir={item.isDir} />
                <!-- svelte-ignore a11y_click_events_have_key_events -->
                <!-- svelte-ignore a11y_no_static_element_interactions -->
                <span class="t-name" onclick={(e) => handleNameTipClick(e, item.name)}>{item.name}</span>
                <span class="t-pct num">{pctOf(item.pct)}%</span>
              </div>
              <div class="t-bar"><i style="width:{pctOf(item.pct)}%"></i></div>
              <div class="t-meta">
                <span>
                  {item.dir === "out"
                    ? t("发送至 {name}", { name: item.who })
                    : t("接收自 {name}", { name: item.who })}
                </span>
                <!-- 原型这里按状态给「取消」按钮或「已完成」；取消整批要 batchId（这条路上拿不到，
                     本阶段不做），而 activeTransfers 只给还在动的行，所以右边换 store 写好的状态文案。 -->
                <span>{item.status}</span>
              </div>
            </div>
          {/each}
          <!-- 「浏览」里点下来的对端文件也在这张表里：它们不在会话的消息里，进度由
               `browse://download` 事件推来（`activeBrowseDownloads`）。 -->
          {#each activeDownloads as d (d.key)}
            <div class="trow">
              <div class="t-top">
                <FileTile name={d.name} isDir={false} />
                <!-- svelte-ignore a11y_click_events_have_key_events -->
                <!-- svelte-ignore a11y_no_static_element_interactions -->
                <span class="t-name" onclick={(e) => handleNameTipClick(e, d.name)}>{d.name}</span>
                <span class="t-pct num">{d.total > 0 ? `${downloadPct(d)}%` : ""}</span>
              </div>
              <div class="t-bar" class:indet={d.total <= 0} class:paused={d.status === "paused"}>
                <i style="width:{d.total > 0 ? downloadPct(d) : 35}%"></i>
              </div>
              <div class="t-meta">
                <span>{t("下载自 {name}", { name: devices.peerShortName(d.peerId) })}</span>
                <span>
                  {d.status === "paused" ? t("已暂停") + " · " : ""}{d.total > 0
                    ? `${formatFileSize(d.received)} / ${formatFileSize(d.total)}`
                    : formatFileSize(d.received)}
                </span>
              </div>
            </div>
          {/each}
        </div>
      </div>
    {/if}

    <div class="sec">
      <div class="sec-label"><span>{t("已接收文件")}</span><span class="num">{t("{n} 个", { n: inbox.length })}</span></div>
      <div class="card list">
        {#if inboxState.error}
          <EmptyState framed={false} icon="warning" title={t("读取收件目录失败")}>
            {#snippet children()}
              <button class="btn btn-secondary btn-sm" type="button" onclick={() => void store.loadInbox()}>{t("重试")}</button>
            {/snippet}
          </EmptyState>
        {:else if inboxState.loading && !inbox.length}
          <EmptyState framed={false} loading title={t("正在读取收件目录…")} />
        {:else if !inbox.length}
          <EmptyState
            framed={false}
            icon="inbox"
            title={t("还没有收到的文件")}
            sub={t("收到推送并同意后，文件会落到收件目录并出现在这里。")}
          />
        {:else}
          {#each inbox as f (f.path)}
            <button
              class="frow"
              class:is-pressing={pressingInbox === f.path}
              type="button"
              onpointerdown={(e) => startInboxPress(e, f)}
              onpointermove={(e) => inboxPress.move(e)}
              onpointerup={endInboxPress}
              onpointercancel={endInboxPress}
              onpointerleave={endInboxPress}
              oncontextmenu={(e) => e.preventDefault()}
              onclick={() => void openInbox(f)}
            >
              <FileTile name={f.name} isDir={f.isDir} path={f.path} version={`${f.size}:${f.modified}`} />
              <span class="fmain">
                <!-- svelte-ignore a11y_click_events_have_key_events -->
                <!-- svelte-ignore a11y_no_static_element_interactions -->
                <span class="fname2" onclick={(e) => handleNameTipClick(e, f.name)}>{f.name}</span>
                <span class="fmeta">{inboxMeta(f)}</span>
              </span>
            </button>
          {/each}
        {/if}
      </div>
    </div>
  </div>
{:else if seg === "local"}
  <div class="body">
    <!-- 每一块都包一层 `.sec`：`.sec + .sec` 才是页面那 20u 的分组间距。权限卡与
         「添加共享项」原来直接摆在 `.body` 里、后面再接 `.sec`，两组之间一点留白都没有。 -->
    {#if shareAccess && !shareAccess.supported}
      <div class="sec">
        <div class="card gcard">
          <div class="srow">
            <div class="srow-top"><span class="slabel">{t("需要「所有文件访问」权限")}</span></div>
            <p class="shelp">
              {t("直接共享手机目录需要 Android 11 及以上；这台系统版本不支持。")}
            </p>
          </div>
        </div>
      </div>
    {:else if shareAccess && !shareAccess.granted}
      <div class="sec">
        <div class="card gcard">
          <div class="srow">
            <div class="srow-top"><span class="slabel">{t("需要「所有文件访问」权限")}</span></div>
            <p class="shelp">
              {t("OrbDrop 只会共享你在这里明确选择的文件或文件夹；权限本身不会读取或上传任何内容。")}
            </p>
            {#if localShares.length}
              <p class="shelp">{t("已有共享项在重新授权前暂时读不到。")}</p>
            {/if}
            <div class="perm-acts">
              <button class="btn btn-primary btn-sm" type="button" onclick={() => void grantShareAccess()}>
                {t("去授权")}
              </button>
              <button class="btn btn-secondary btn-sm" type="button" onclick={() => void store.refreshShareAccess()}>
                {t("重新检查")}
              </button>
            </div>
          </div>
        </div>
      </div>
    {/if}

    {#if !shareAccess || (shareAccess.supported && shareAccess.granted)}
      <div class="sec">
        <button class="btn btn-primary btn-block" type="button" onclick={addLocalShare}>
          {t("添加共享项")}
        </button>
      </div>
    {/if}

    <div class="sec">
      <div class="sec-label">
        <span>{t("本机共享")}</span>
        {#if noLiveBroadcast}
          <span class="sec-note" title={t("暂无长连接设备，请在设备列表建立连接")}>{t("暂无长连接设备，请在设备列表建立连接")}</span>
        {/if}
      </div>
      <div class="card list">
        {#if localError}
          <EmptyState framed={false} icon="warning" title={t("读取共享项失败")}>
            {#snippet children()}
              <button class="btn btn-secondary btn-sm" type="button" onclick={() => void sharesStore.loadShares()}>{t("重试")}</button>
            {/snippet}
          </EmptyState>
        {:else if localLoading && !localShares.length}
          <EmptyState framed={false} loading title={t("正在读取共享项…")} />
        {:else if !localShares.length}
          <EmptyState
            framed={false}
            icon="folder"
            title={t("还没有共享项")}
            sub={t("点「添加共享项」选择手机上的文件或文件夹；打开广播后，已连接设备就能看到。")}
          />
        {:else}
          {#each localShares as s (s.id)}
            {@const st = localTree(s.id)}
            {@const unavailable = shareUnavailable(s)}
            {@const unavailableHint = unavailable ? shareUnavailableHint(s) : ""}
            <div class="litem" class:is-unavailable={unavailable}>
              <div class="lrow" class:is-pressing={pressingShare === s.id}>
                <button
                  class="lmain"
                  type="button"
                  aria-expanded={s.isDir && !unavailable ? st.expanded : undefined}
                  oncontextmenu={(e) => e.preventDefault()}
                  onpointerdown={(e) => startSharePress(e, s)}
                  onpointermove={(e) => sharePress.move(e)}
                  onpointerup={endSharePress}
                  onpointercancel={endSharePress}
                  onpointerleave={endSharePress}
                  onclick={() => activateLocalShare(s)}
                >
                  <span class="chev" class:open={st.expanded} aria-hidden="true">
                    {#if s.isDir && !unavailable}<Icon name="chev" />{/if}
                  </span>
                  {#if unavailable}
                    <span class="ftile material is-unavailable"><Icon name="warning" /></span>
                  {:else}
                    <FileTile name={s.name} isDir={s.isDir} />
                  {/if}
                  <span class="fmain">
                    <!-- svelte-ignore a11y_click_events_have_key_events -->
                    <!-- svelte-ignore a11y_no_static_element_interactions -->
                    <span class="fname2" onclick={(e) => handleNameTipClick(e, s.name)}>{s.name}</span>
                    <span class="fmeta">
                      {unavailable
                        ? unavailableHint
                        : shareAccess && !shareAccess.granted ? t("权限未授予") : shareMeta(s)}{#if !shareWriteAllowed(s)} · {t("只读")}{/if}
                    </span>
                    <span class="lpath" title={s.path}>{s.path}</span>
                  </span>
                </button>
                <label class="switch" title={unavailable ? unavailableHint : t("向设备广播")}>
                  <input
                    type="checkbox"
                    checked={s.broadcastEnabled}
                    disabled={unavailable}
                    aria-label={t("广播")}
                    onchange={(e) => void setBroadcast(s, e.currentTarget.checked)}
                  />
                  <span class="track"></span>
                </label>
              </div>
              {#if s.isDir && !unavailable}
                <TreeCollapse open={st.expanded}>
                  <div class="ltree">
                    {#if st.loading}
                      <div class="noderow">
                        <div class="node" style={indent(1, 27)}>
                          <span class="fname2" style="color:var(--muted)">{t("加载中…")}</span>
                        </div>
                      </div>
                    {:else if st.error}
                      <div class="noderow">
                        <div class="node tree-err" style={indent(1, 27)}>
                          <span class="fname2">{t("读取目录失败")}</span>
                          <button class="btn btn-ghost btn-sm" type="button" onclick={() => void loadLocalRoot(s.id)}>{t("重试")}</button>
                        </div>
                      </div>
                    {:else if st.loaded && st.entries.length === 0}
                      <div class="noderow">
                        <div class="node" style={indent(1, 27)}>
                          <span class="fname2" style="color:var(--muted)">{t("空目录")}</span>
                        </div>
                      </div>
                    {:else if st.loaded}
                      {#each st.entries as entry (entry.name)}
                        <LocalTreeNode shareId={s.id} {entry} level={1} refreshSignal={treeRefresh} />
                      {/each}
                    {/if}
                  </div>
                </TreeCollapse>
              {/if}
            </div>
          {/each}
        {/if}
      </div>
    </div>
  </div>
{:else if !browseDevices.length}
  <div class="body">
    <EmptyState
      icon="devices"
      title={t("没有处于长连接的设备")}
      sub={t("在「设备」页选一台已配对的 PC 点「连接」，建立长连接后就能浏览它共享的目录。")}
    />
  </div>
{:else}
  <div class="body">
    {#if browseDevice}
      <div class="device-pick">
        {#if browseDevices.length > 1}
          <button
            class="device-trigger"
            type="button"
            aria-haspopup="dialog"
            aria-label={t("切换浏览设备：{name}", { name: devices.deviceShortName(browseDevice) })}
            onclick={() => store.openSheet({ kind: "browsePeer" })}
          >
            {@render browseTriggerSummary(browseDevice)}
            <span class="device-caret" aria-hidden="true"><Icon name="chev" /></span>
          </button>
        {:else}
          <div class="device-trigger is-static">
            {@render browseTriggerSummary(browseDevice)}
          </div>
        {/if}
      </div>
    {/if}
    <div class="card list">
      {#if browseState.error}
        <EmptyState framed={false} icon="warning" title={t("读取共享项失败")}>
          {#snippet children()}
            <button class="btn btn-secondary btn-sm" type="button" onclick={() => void store.loadBrowseShares()}>{t("重试")}</button>
          {/snippet}
        </EmptyState>
      {:else if browsePeer === null || (browseState.loading && !shares.length)}
        <!-- 还没选中任何设备时也按"读取中"画：这一帧之后 `$effect` 就会替用户选第一台。
             已列出共享项时刷新（上传/删除后）保持原树不动，只在数据回来后就地更新。 -->
        <EmptyState framed={false} loading title={t("正在读取共享项…")} />
      {:else if !shares.length}
        <EmptyState
          framed={false}
          icon="folder"
          title={t("对方还没有共享项")}
          sub={t("对方把目录拖入 OrbDrop 并开启广播后，就会出现在这里。")}
        />
      {:else if browsePeer !== null}
        {#key browsePeer}
          {#each shares as s (s.id)}
            <BrowseTreeNode
              peerId={browsePeer}
              shareId={s.id}
              name={s.name}
              isDir={s.isDir}
              size={s.size}
              path=""
              level={0}
              meta={shareMeta(s)}
              unavailable={shareUnavailable(s)}
              writeAllowed={shareWriteAllowed(s)}
              refreshSignal={store.browseRefreshToken()}
            />
          {/each}
        {/key}
      {/if}
    </div>
  </div>
{/if}