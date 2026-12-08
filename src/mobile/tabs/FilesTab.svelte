<script lang="ts">
  import { onMount } from "svelte";
  import Icon from "$lib/components/Icon.svelte";
  import FileTile from "../components/FileTile.svelte";
  import DownloadRing from "../components/DownloadRing.svelte";
  import LocalTreeNode from "../components/LocalTreeNode.svelte";
  import * as store from "../store.svelte";
  import * as chat from "$lib/stores/chat.svelte";
  import * as devices from "$lib/stores/devices.svelte";
  import * as sharesStore from "$lib/stores/shares.svelte";
  import { fileIcon } from "../util";
  import { createLongPress } from "../longPress";
  import { fetchLocalTree, openLocalShareEntry } from "../shareTree";
  import { t } from "$lib/i18n.svelte";
  import type { BrowseDownload, FilesSeg } from "../store.svelte";
  import type { InboxEntry, PeerShareItem, ShareItem, TreeEntry } from "$lib/types";

  const seg = $derived(store.currentSeg());
  const inbox = $derived(store.getInbox());
  const invites = $derived(store.pendingInvites());
  const transfers = $derived(store.activeTransfers());
  const activeDownloads = $derived(store.activeBrowseDownloads());
  /** 「传输」页签数的是**两路**：会话里的推送 + 浏览里正在下的对端文件。 */
  const transferCount = $derived(transfers.length + activeDownloads.length);
  const inboxState = $derived(store.inboxState());

  /** 本机共享项：与桌面端 `LocalTab` 共用同一个 store / 同一批命令，只是换一套移动端布局。 */
  const localShares = $derived(sharesStore.getShares());
  const localLoading = $derived(sharesStore.isSharesLoading());
  const localError = $derived(sharesStore.getSharesError());
  const shareAccess = $derived(store.getShareAccess());

  const SEGS: { id: FilesSeg; label: string }[] = [
    { id: "inbox", label: "收件" },
    { id: "local", label: "本机" },
    { id: "browse", label: "浏览" },
  ];

  /** 段角标：收件把「待接收」与进行中的传输一起数（它们都是没处理完的文件）；本机数共享项；浏览恒 0。 */
  function segCount(id: FilesSeg): number {
    if (id === "inbox") return inbox.length + invites.length + transferCount;
    if (id === "local") return localShares.length;
    return 0;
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
      store.toast(enabled ? t("已开启广播") : t("已停止广播该共享项"), enabled ? "share" : "lock");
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

  /** 展开 / 收起共享项根这一层；第一次展开时拉 `/tree`（失败也保持展开，把原话露出来）。 */
  async function toggleLocalTree(s: ShareItem): Promise<void> {
    if (!s.isDir) return;
    const st = ensureLocalTree(s.id);
    st.expanded = !st.expanded;
    if (!st.expanded || st.loaded || st.loading) return;
    st.loading = true;
    st.error = null;
    try {
      st.entries = await fetchLocalTree(s.id, "");
      st.loaded = true;
    } catch (e) {
      st.error = e instanceof Error ? e.message : String(e);
    } finally {
      st.loading = false;
    }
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

  /** 字节 → 短文本（与桌面端 `fmtBytes` 同口径：收件行里只要够短）。 */
  function fmtBytes(n: number): string {
    if (n >= 1024 * 1024 * 1024) return `${(n / 1024 / 1024 / 1024).toFixed(2)} GB`;
    if (n >= 1024 * 1024) return `${(n / 1024 / 1024).toFixed(1)} MB`;
    if (n >= 1024) return `${(n / 1024).toFixed(0)} KB`;
    return `${n} B`;
  }

  /**
   * 收件行的时间：原型那份是 mock 里写死的「今天 10:22」，真数据只给一个 epoch 毫秒，
   * 所以按本地时区现算（今天 / 昨天给短时，更早给月-日）。
   */
  function shortTime(at: number): string {
    const d = new Date(at);
    const now = new Date();
    const hm = `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
    if (d.toDateString() === now.toDateString()) return t("今天 {time}", { time: hm });
    const yesterday = new Date(now);
    yesterday.setDate(now.getDate() - 1);
    if (d.toDateString() === yesterday.toDateString()) return t("昨天 {time}", { time: hm });
    return t("{month}月{day}日", { month: d.getMonth() + 1, day: d.getDate() });
  }

  /**
   * 收件行的副行。`from` 在本机自己下载的那些上是空串（后端只在推送落盘时写发送方目录名），
   * 空的那一段就地省掉 —— 原型里这一列永远有值，真数据不一定。
   */
  function inboxMeta(f: InboxEntry): string {
    return [f.from, f.isDir ? t("文件夹") : fmtBytes(f.size), shortTime(f.modified)]
      .filter((s) => s !== "")
      .join(" · ");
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
  // 两端说同一句话：芯片/标签在不在，本身就是那一档状态（`connected` 已蕴含 `paired`）。
  const browseDevices = $derived(devices.getDevices().filter((d) => d.connected));
  const browsePeer = $derived(store.getBrowsePeer());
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
    if (!s.isDir) return typeof s.size === "number" ? fmtBytes(s.size) : t("单个文件");
    return typeof s.itemCount === "number" ? t("{n} 项", { n: s.itemCount }) : t("文件夹");
  }

  /**
   * 共享项被点。还没展开过就去拉一层；拉回来是空的（或对端自己报了 0 个子项）就照原型
   * 的 `browseNoop` 给同一句提示 —— 空目录在界面上与"点坏了"长得一样，得有句话。
   */
  function toggleShare(s: PeerShareItem): void {
    const kids = store.browseChildrenOf(s.id);
    if (kids === undefined) {
      if (s.itemCount === 0) {
        store.toast(t("这是一个空目录"));
        return;
      }
      void store.toggleShare(s.id);
      return;
    }
    if (kids.length === 0) {
      store.toast(t("这是一个空目录"));
      return;
    }
    void store.toggleShare(s.id);
  }

  /**
   * 第二层点不动：store 的 `browseChildren` 以共享项 id 为键（一层就够移动端用），
   * 往下再钻没有数据可拿，所以照原型 `browseNoop` 那一档给提示。
   */
  function nestedNoop(): void {
    store.toast(t("这是一个空目录"));
  }

  /** 嵌套行的缩进：原型 `flattenNodes` 是按深度算的（12 + depth * 20），长度同样走 `--u`
      缩放 —— 别写死 px，宽视口上整列都放大了，只有缩进不跟，层级看着会挤平。 */
  function indent(depth: number, base = 0): string {
    return `padding-left:calc(${12 + base + depth * 20} * var(--u))`;
  }
</script>

<div class="seg" role="tablist" aria-label={t("文件视图")}>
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
        <div class="sec-label"><span>{t("待接收")}</span><span class="num">{t("{n} 个", { n: invites.length })}</span></div>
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
                  <span class="fname2">{inv.msg.name}</span>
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
        <div class="sec-label"><span>{t("进行中")}</span><span class="num">{t("{n} 个", { n: transferCount })}</span></div>
        <div class="card list">
          {#each transfers as item (item.id)}
            <div class="trow">
              <div class="t-top">
                <FileTile name={item.name} isDir={item.isDir} />
                <span class="t-name">{item.name}</span>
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
                <span class="num">{item.status}</span>
              </div>
            </div>
          {/each}
          <!-- 「浏览」里点下来的对端文件也在这张表里：它们不在会话的消息里，进度由
               `browse://download` 事件推来（`activeBrowseDownloads`）。 -->
          {#each activeDownloads as d (d.key)}
            <div class="trow">
              <div class="t-top">
                <FileTile name={d.name} isDir={false} />
                <span class="t-name">{d.name}</span>
                <span class="t-pct num">{d.total > 0 ? `${downloadPct(d)}%` : ""}</span>
              </div>
              <div class="t-bar" class:indet={d.total <= 0} class:paused={d.status === "paused"}>
                <i style="width:{d.total > 0 ? downloadPct(d) : 35}%"></i>
              </div>
              <div class="t-meta">
                <span>{t("下载自 {name}", { name: devices.peerShortName(d.peerId) })}</span>
                <span class="num">
                  {d.status === "paused" ? t("已暂停") + " · " : ""}{d.total > 0
                    ? `${fmtBytes(d.received)} / ${fmtBytes(d.total)}`
                    : fmtBytes(d.received)}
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
          <!-- 原型这一档没有异步（列表是 mock）；真数据在后端失败时要如实露出原话，不吞。 -->
          <div class="empty">
            <Icon name="x" />
            <p>{t("读取收件目录失败")}</p>
            <p class="es">{inboxState.error}</p>
          </div>
        {:else if inboxState.loading && !inbox.length}
          <div class="empty"><Icon name="inbox" /><p>{t("正在读取收件目录…")}</p></div>
        {:else if !inbox.length}
          <div class="empty">
            <Icon name="inbox" />
            <p>{t("还没有收到的文件")}</p>
            <p class="es">{t("收到推送并同意后，文件会落到收件目录并出现在这里。")}</p>
          </div>
        {:else}
          {#each inbox as f (f.path)}
            <button
              class="frow"
              type="button"
              onclick={() => store.openSheet({ kind: "fileActions", entry: f })}
            >
              <FileTile name={f.name} isDir={f.isDir} />
              <span class="fmain">
                <span class="fname2">{f.name}</span>
                <span class="fmeta">{inboxMeta(f)}</span>
              </span>
              <span class="fgo" aria-hidden="true"><Icon name="more" cls="ic-fill" /></span>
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
        <span class="num">{t("{n} 项", { n: localShares.length })}</span>
      </div>
      <div class="card list">
        {#if localError}
          <div class="empty">
            <Icon name="x" />
            <p>{t("读取共享项失败")}</p>
            <p class="es">{localError}</p>
          </div>
        {:else if localLoading && !localShares.length}
          <div class="empty"><Icon name="folder" /><p>{t("正在读取共享项…")}</p></div>
        {:else if !localShares.length}
          <div class="empty">
            <Icon name="folder" />
            <p>{t("还没有共享项")}</p>
            <p class="es">
              {t("点「添加共享项」选择手机上的文件或文件夹；打开广播后，已连接设备就能看到。")}
            </p>
          </div>
        {:else}
          {#each localShares as s (s.id)}
            {@const st = localTree(s.id)}
            <div class="litem">
              <div class="lrow" class:is-pressing={pressingShare === s.id}>
                <button
                  class="lmain"
                  type="button"
                  aria-expanded={s.isDir ? st.expanded : undefined}
                  oncontextmenu={(e) => e.preventDefault()}
                  onpointerdown={(e) => startSharePress(e, s)}
                  onpointermove={(e) => sharePress.move(e)}
                  onpointerup={endSharePress}
                  onpointercancel={endSharePress}
                  onpointerleave={endSharePress}
                  onclick={() => activateLocalShare(s)}
                >
                  <span class="chev" class:open={st.expanded} aria-hidden="true">
                    {#if s.isDir}<Icon name="chev" />{/if}
                  </span>
                  <FileTile name={s.name} isDir={s.isDir} />
                  <span class="fmain">
                    <span class="fname2">{s.name}</span>
                    <span class="fmeta">
                      {shareAccess && !shareAccess.granted ? t("权限未授予") : shareMeta(s)}
                    </span>
                    <span class="lpath" title={s.path}>{s.path}</span>
                  </span>
                </button>
                <label class="switch" aria-label={t("广播")}>
                  <input
                    type="checkbox"
                    checked={s.broadcastEnabled}
                    onchange={(e) => void setBroadcast(s, e.currentTarget.checked)}
                  />
                  <span class="track"></span>
                </label>
              </div>
              {#if s.isDir && st.expanded}
                <div class="ltree">
                  {#if st.loading}
                    <div class="node" style={indent(1, 27)}>
                      <span class="fname2" style="color:var(--muted)">{t("加载中…")}</span>
                    </div>
                  {:else if st.error}
                    <div class="node" style={indent(1, 27)}>
                      <span class="fname2" style="color:var(--warn)">{st.error}</span>
                    </div>
                  {:else if st.entries.length === 0}
                    <div class="node" style={indent(1, 27)}>
                      <span class="fname2" style="color:var(--muted)">{t("空目录")}</span>
                    </div>
                  {:else}
                    {#each st.entries as entry (entry.name)}
                      <LocalTreeNode shareId={s.id} {entry} level={1} refreshSignal={treeRefresh} />
                    {/each}
                  {/if}
                </div>
              {/if}
            </div>
          {/each}
        {/if}
      </div>
    </div>
  </div>
{:else if !browseDevices.length}
  <div class="body">
    <div class="empty">
      <Icon name="devices" />
      <p>{t("没有处于长连接的设备")}</p>
      <p class="es">{t("在「设备」页选一台已配对的 PC 点「连接」，建立长连接后就能浏览它共享的目录。")}</p>
    </div>
  </div>
{:else}
  <div class="body">
    <div class="chips">
      {#each browseDevices as d (d.id)}
        <button
          class="chip"
          class:active={browsePeer === d.id}
          type="button"
          onclick={() => void store.selectBrowsePeer(d.id)}
        >
          <Icon name="devices" />{devices.deviceShortName(d)}
        </button>
      {/each}
    </div>
    <div class="card list">
      {#if browseState.error}
        <div class="empty">
          <Icon name="x" />
          <p>{t("读取共享项失败")}</p>
          <p class="es">{browseState.error}</p>
        </div>
      {:else if browseState.loading || browsePeer === null}
        <!-- 还没选中任何设备时也按"读取中"画：这一帧之后 `$effect` 就会替用户选第一台。 -->
        <div class="empty"><Icon name="folder" /><p>{t("正在读取共享项…")}</p></div>
      {:else if !shares.length}
        <div class="empty">
          <Icon name="folder" />
          <p>{t("对方还没有共享项")}</p>
          <p class="es">{t("对方把目录拖入 OrbDrop 并开启广播后，就会出现在这里。")}</p>
        </div>
      {:else}
        {#each shares as s (s.id)}
          {@const kids = store.browseChildrenOf(s.id)}
          {@const open = !!kids && kids.length > 0}
          {@const dl = store.browseDownloadOf(s.id, "")}
          <div class="noderow" class:has-dl={!s.isDir}>
            <button
              class="node"
              class:open
              type="button"
              style={indent(0)}
              aria-expanded={s.isDir ? open : undefined}
              onclick={() =>
                s.isDir
                  ? toggleShare(s)
                  : void store.activateBrowseEntry(s.id, "", s.name, s.size)}
            >
              <span class="ntile" class:folder={s.isDir}>
                <Icon name={s.isDir ? "folder" : fileIcon(s.name, false)} />
              </span>
              <span class="fmain">
                <span class="fname2">{s.name}</span>
                <span class="fmeta">{shareMeta(s)}</span>
              </span>
              {#if s.isDir}
                <span class="chev" aria-hidden="true"><Icon name="chev" /></span>
              {/if}
            </button>
            {#if !s.isDir}
              <DownloadRing
                status={dl?.status ?? "idle"}
                received={dl?.received ?? 0}
                total={dl?.total ?? 0}
                error={dl?.error ?? null}
                name={s.name}
                onToggle={() => void store.toggleBrowseDownload(s.id, "", s.name, s.size)}
              />
            {/if}
          </div>
          {#if kids && kids.length > 0}
            {#each kids as c (c.name)}
              {@const cdl = store.browseDownloadOf(s.id, c.name)}
              <div class="noderow" class:has-dl={!c.isDir}>
                <button
                  class="node"
                  type="button"
                  style={indent(1)}
                  onclick={() =>
                    c.isDir
                      ? nestedNoop()
                      : void store.activateBrowseEntry(s.id, c.name, c.name, c.size)}
                >
                  <span class="ntile" class:folder={c.isDir}>
                    <Icon name={c.isDir ? "folder" : fileIcon(c.name, false)} />
                  </span>
                  <span class="fmain">
                    <span class="fname2">{c.name}</span>
                    <span class="fmeta">{c.isDir ? "" : fmtBytes(c.size)}</span>
                  </span>
                  {#if c.isDir}
                    <span class="chev" aria-hidden="true"><Icon name="chev" /></span>
                  {/if}
                </button>
                {#if !c.isDir}
                  <DownloadRing
                    status={cdl?.status ?? "idle"}
                    received={cdl?.received ?? 0}
                    total={cdl?.total ?? 0}
                    error={cdl?.error ?? null}
                    name={c.name}
                    onToggle={() => void store.toggleBrowseDownload(s.id, c.name, c.name, c.size)}
                  />
                {/if}
              </div>
            {/each}
          {/if}
        {/each}
      {/if}
    </div>
  </div>
{/if}