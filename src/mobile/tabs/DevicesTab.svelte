<script lang="ts">
  import { onMount, untrack } from "svelte";
  import Icon from "$lib/components/Icon.svelte";
  import ClipboardSyncButton from "$lib/components/ClipboardSyncButton.svelte";
  import EmptyState from "$lib/components/EmptyState.svelte";
  import ConnectionHelp from "$lib/components/ConnectionHelp.svelte";
  import SectionSearchButton from "$lib/components/SectionSearchButton.svelte";
  import SectionSearchRow from "$lib/components/SectionSearchRow.svelte";
  import * as store from "../store.svelte";
  import * as devices from "$lib/stores/devices.svelte";
  import * as settings from "$lib/stores/settings.svelte";
  import * as chat from "$lib/stores/chat.svelte";
  import { t } from "$lib/i18n.svelte";
  import { copyText, setOnline } from "$lib/api";
  import { ensurePeerShares, getPeerSharesState } from "$lib/stores/peers.svelte";
  import { joinSearchText } from "$lib/search";
  import { createSectionSearch, filterBySearch } from "$lib/sectionSearch.svelte";
  import { LIST_PAGE_SIZE } from "$lib/listPage";
  import { isNameTruncated, showNameTip } from "../nameTip.svelte";
  import type { PeerDevice } from "$lib/types";

  // 哪些行该列、按什么序，交给 `visibleDevices`（离线且未绑定的不列：它没有任何可做的动作；
  // 在线在前、同级按名字）。后端给的是"发现的先后"，不是给人看的顺序，界面自己不排。
  const rows = $derived(devices.visibleDevices(devices.getDevices()));
  /**
   * 本地筛选：只筛显示（显示名、含备注；或 IP:端口），不碰设备数据与链路。
   * 搜索入口与桌面端 / 文件页共用同一套交互（`createSectionSearch`）与 `.dev-search-*` 样式。
   */
  const search = createSectionSearch({ count: () => rows.length });
  /** Ctrl+F 由 MobileApp 协调：展开并聚焦设备搜索；低于阈值返回 false 交给外壳回退。 */
  export async function openSearch(): Promise<boolean> {
    if (!search.canSearch) return false;
    await search.openSearch();
    return true;
  }
  const visibleRows = $derived(
    filterBySearch(rows, search.query, (d) =>
      joinSearchText([devices.deviceDisplayName(d), `${d.ip}:${d.port}`]),
    ),
  );
  const countLabel = $derived(
    search.query.trim()
      ? t("匹配 {matched} / {total} 台", { matched: visibleRows.length, total: rows.length })
      : t("{n} 台", { n: rows.length }),
  );
  let limit = $state(LIST_PAGE_SIZE);
  const shownRows = $derived(visibleRows.slice(0, limit));
  const remainingRows = $derived(Math.max(0, visibleRows.length - limit));
  $effect(() => {
    void search.query;
    limit = LIST_PAGE_SIZE;
  });
  const addr = $derived(store.getLocalAddr());
  const addrList = $derived(store.getLocalAddrList());
  // 本机刚发出去、还在等对方点头的连接请求（F-16 同意制）：有它就在页面上停一档可取消的等待态。
  const linkWait = $derived(store.pendingLinkRequest());
  // 还没处理的推送邀请（会话 store 里那些 `pending` 的文件消息，见 `store.pendingInvites`）：
  // 行上那颗待处理角标（F-112）的一半，另一半是未读消息。
  const invites = $derived(store.pendingInvites());

  /** 这台设备发来的、等本机接收/拒绝的推送有几条。 */
  function invitesOf(peerId: string): number {
    return invites.filter((p) => p.peerId === peerId).length;
  }

  /**
   * 角标的悬停 / 读屏文案：未读消息与待接收邀请是两个数，合成一个就说不清是哪一类
   * （与桌面端 `DeviceTab` 那颗角标同一套说法）。
   */
  function pendingLabel(unread: number, pending: number): string {
    return [
      unread ? t("{n} 条未读消息", { n: unread }) : '',
      pending ? t("{n} 条待接收文件", { n: pending }) : '',
    ].filter(Boolean).join(" · ");
  }

  // 本机名字与桌面那份「本机名称」是同一份设置。设备页可能是开机后第一个进的页，
  // 那时还没人拉过设置，缺了就补一次；已经拉到就沿用，不重复请求。
  const name = $derived(settings.getSettings()?.deviceName || t("本机"));
  const localOnline = $derived(devices.isLocalOnline());
  onMount(() => {
    if (!settings.getSettings()) void settings.loadSettings();
  });

  /** 设备行摘要：与桌面端 `DeviceTab.shareSummary` 同一份口径（只给已连接 + 已加载）。 */
  function peerShareCount(d: PeerDevice): number {
    if (d.transport === "localsend" || !d.connected) return 0;
    const st = getPeerSharesState(d.id);
    return st.loaded && !st.error ? st.items.length : 0;
  }

  $effect(() => {
    const live = devices
      .getDevices()
      .filter((d) => d.transport !== "localsend" && d.paired && d.online && d.connected)
      .map((d) => d.id);
    untrack(() => {
      for (const id of live) ensurePeerShares(id);
    });
  });

  async function copyAddress(ip: string, port: number): Promise<void> {
    const text = `${ip}:${port}`;
    try {
      await copyText(text);
      store.toast(t("已复制 {text}", { text }), "copy");
    } catch (e) {
      store.failed(t("复制本机地址"), e);
    }
  }

  /** 本机在线 / 隐身：与桌面设备页那颗开关同一条命令、同一份 store 镜像。 */
  async function toggleLocalOnline(next: boolean): Promise<void> {
    if (next === localOnline) return;
    const previous = localOnline;
    devices.noteLocalOnline(next);
    try {
      const value = await setOnline(next);
      devices.noteLocalOnline(value);
      store.toast(
        value ? t("本机已上线") : t("本机已离线 · 对端看不到你"),
        value ? "check" : undefined,
      );
    } catch (e) {
      devices.noteLocalOnline(previous);
      store.failed(t("切换在线状态"), e);
    }
  }

  // ── 长按整行 = 设备操作 ────────────────────────────────────────────────────
  //
  // 与桌面端"右键设备行"是同一件事（都落到 `DeviceActionsSheet` 那张表上）：行内因此不再放
  // 「⋯」按钮 —— 省下来的 44px 连同头像的 54px 一起给名字与地址（98 → 197px，见 §21）。
  //
  // **自己计时，不用 `contextmenu`**：行里全是文字，WebView 的长按会先走到系统的文本选择 /
  // 长按弹窗上去（`mobile.css` 里那两条 `user-select` / `-webkit-touch-callout` 就是为挡它）。
  // 指针挪动超过 slop 就当成在滑列表，撤销这一次按压。
  const LONG_PRESS_MS = 500;
  const LONG_PRESS_SLOP = 8;

  /** 正在按压的那一行（画一层浅底）：按住要有反应，否则这条手势没人会发现。 */
  let pressing = $state<string | null>(null);
  let pressTimer: ReturnType<typeof setTimeout> | null = null;
  let pressFrom = { x: 0, y: 0 };
  /** 上一次长按触发操作表的时间：长按后的那次 click 不该再打开会话（两个动作叠在一起）。 */
  let longPressAt = 0;

  function pressStart(e: PointerEvent, peerId: string): void {
    // 行动作那两颗按钮自己的按压不算长按（它们在 `.dacts` 里，各有各的动作）。
    if ((e.target as HTMLElement).closest(".dacts")) return;
    pressFrom = { x: e.clientX, y: e.clientY };
    pressing = peerId;
    pressTimer = setTimeout(() => {
      pressTimer = null;
      pressing = null;
      longPressAt = Date.now();
      store.openSheet({ kind: "deviceActions", peerId });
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
    pressing = null;
  }

  /**
   * 短按整行 = 打开与这台设备的会话（桌面端整行点击同一套行为）。
   *
   * 两处让路：长按已经开过设备操作表，紧接着那次松手不该再算一次点行；行内那两颗按钮
   * （配对 / 连接 / 断开 / 发消息）各有各的动作，点它们不顺带开会话。
   */
  function openRow(e: Event, peerId: string): void {
    if (Date.now() - longPressAt < 500) return;
    const target = e.target as HTMLElement;
    if (target.closest(".dacts")) return;
    const nameEl = target.closest(".dname") as HTMLElement | null;
    if (nameEl && isNameTruncated(nameEl)) {
      e.preventDefault();
      showNameTip(nameEl.textContent?.trim() ?? "", nameEl);
      return;
    }
    store.openChat(peerId);
  }

  /** 行是 `role="button"`：键盘上的 Enter / 空格与短按同义。 */
  function rowKey(e: KeyboardEvent, peerId: string): void {
    if (e.key !== "Enter" && e.key !== " ") return;
    if ((e.target as HTMLElement).closest(".dacts")) return;
    e.preventDefault();
    store.openChat(peerId);
  }

</script>

<div class="body">
  <div class="sec">
    <div class="sec-label">
      <span>{t("本机")}</span>
      {#if addrList.length > 0}
        <span class="num">
          {addrList.length > 1
            ? t("{n} 个地址", { n: addrList.length })
            : t("IP:端口可复制")}
        </span>
      {/if}
    </div>
    <div class="card list">
      <div class="dcard">
        <span class="dav" class:offline={!localOnline}><Icon name="phone" /></span>
        <span class="dmain">
          <span class="dname">{name}</span>
          <!-- 没有内网地址 = 本机现在谁也找不到（原型写死了一个地址，这里按真实情况说）。
               有地址时点击复制（与桌面端本机卡片同一动作）；多网卡时旁边多一颗展开全部地址的箭头。 -->
          <span class="daddr-line">
            {#if addr?.ip}
              <button
                class="dip daddr-btn num"
                type="button"
                title={t("IP:端口可复制")}
                aria-label={t("复制本机地址 {addr}", { addr: `${addr.ip}:${addr.port}` })}
                onclick={() => void copyAddress(addr.ip, addr.port)}
              >{addr.ip}:{addr.port}</button>
            {:else}
              <span class="dip">{t("未获取到地址")}</span>
            {/if}
            {#if addrList.length > 1}
              <button
                class="daddr-toggle"
                type="button"
                aria-label={t("查看全部本机地址")}
                title={t("查看全部本机地址")}
                onclick={() => store.openSheet({ kind: "localAddresses" })}
              >
                <Icon name="chev" />
              </button>
            {/if}
          </span>
        </span>
        <!-- 原型这里用的是 mock 才有那档 `.state-chip.connected`；真样式表只留五档，
             本机自己那档取 `live`（实心绿点 = 有实时链路，与原型那颗点同形）。
             胶囊写在线状态，与桌面端本机卡片一致；「本机」身份由顶部副标题与开关表达。 -->
        <span class="state-chip" class:live={localOnline} class:offline={!localOnline}><i class="dot {localOnline ? 'live' : 'offline'} solid" aria-hidden="true"></i>{localOnline ? t("在线") : t("离线")}</span>
        <label class="switch local-switch">
          <input
            type="checkbox"
            checked={localOnline}
            aria-label={t("本机在线")}
            onchange={(e: Event) =>
              void toggleLocalOnline((e.currentTarget as HTMLInputElement).checked)}
          />
          <span class="track"></span>
        </label>
      </div>
    </div>
  </div>

  <div class="sec btn-row sec-plain">
    <button class="btn btn-primary" type="button" onclick={() => store.openSheet({ kind: "addDevice" })}>
      <Icon name="link" />{t("配对设备")}
    </button>
    <button class="btn btn-secondary" type="button" onclick={() => store.openSheet({ kind: "convo" })}>
      <Icon name="plus" />{t("新建会话")}
    </button>
  </div>

  {#if devices.connectionHelpVisible()}
    <div class="sec sec-plain">
      <ConnectionHelp onDismiss={devices.hideConnectionHelp} />
    </div>
  {/if}

  <!-- 本机发出的连接请求还在等对方点头（F-16 同意制）：停在"等谁同意"那一档，可当场取消 ——
       写法与配对表里的「取消邀请」同款（`.opt` + 一颗次级整宽按钮），不另造一套视觉。
       `link://request_result` / `link://request_closed` 回来时这一档自己会收掉。 -->
  {#if linkWait}
    <div class="sec waitbox sec-plain">
      <div class="opt">
        <span class="oi"><Icon name="link" /></span>
        <span class="om">
          <span class="on">{t("等待「{name}」同意", { name: linkWait.peerName })}</span>
          <span class="od">{t("连接请求已发出，等它在自己的通知里点「接受」。")}</span>
        </span>
      </div>
      <button class="btn btn-secondary btn-block" type="button" onclick={() => void store.cancelPendingLinkRequest()}>
        <Icon name="x" />{t("取消请求")}
      </button>
    </div>
  {/if}

  <div class="sec">
    <div class="sec-label">
      <span class="dev-head-name">
        <span>{t("已发现设备")}</span>
        {#if search.canSearch}
          <SectionSearchButton
            {search}
            label={t("搜索局域网设备（设备名或 IP）")}
            controls="mobileDevSearchRow"
            mobile
            keyshortcuts="Control+F"
          />
        {/if}
      </span>
      <span class="device-tools">
        <span class="num">{countLabel}</span>
      </span>
      <SectionSearchRow
        {search}
        id="mobileDevSearchRow"
        placeholder={t("搜索名称 / IP")}
        label={t("搜索局域网设备（设备名或 IP）")}
        mobile
      />
    </div>
    {#if rows.length === 0}
      <EmptyState icon="devices" title={t("还没有已配对设备")} sub={t("点上方「配对设备」开始配对。")}>
        {#snippet children()}
          <button class="btn btn-secondary btn-sm" type="button" onclick={devices.showConnectionHelp}>{t("查看排查步骤")}</button>
        {/snippet}
      </EmptyState>
    {:else if visibleRows.length === 0}
      <EmptyState
        icon="devices"
        title={t("没有匹配「{query}」的设备", { query: search.query.trim() })}
        sub={t("搜索只匹配设备名与 IP（{n} 台都没命中）。", { n: rows.length })}
      >
        {#snippet children()}
          <button class="btn btn-secondary btn-sm" type="button" onclick={() => search.clearKeepFocus()}>{t("清除搜索")}</button>
        {/snippet}
      </EmptyState>
    {:else}
      <div class="card list">
        {#each shownRows as d (d.id)}
          <!-- 长按整行 = 设备操作（桌面端是右键那一套）；短按整行 = 打开与这台设备的会话
               （与桌面端整行点击一致，行内那两颗按钮仍各管各的动作）。`is-pressing` 是按住
               500ms 期间的浅底反馈。

               行是 `role="button"`：短按有了动作，键盘上的 Enter / 空格也走同一条路。
               设备操作那条长按手势没有键盘等价物（已知取舍，见 §21 那条记录）。 -->
          <!-- 行上的待处理角标（F-112）：这台设备还有几件等你处理 —— 未读消息（会话 store
               算好的）＋ 还没接收/拒绝的推送邀请。与桌面端一致压在头像右上角，名字独占第一行。 -->
          {@const unread = chat.unreadForPeer(d.id)}
          {@const pending = invitesOf(d.id)}
          {@const st = devices.deviceState(d)}
          {@const chip = devices.deviceInteractionChip(d)}
          {@const shareCount = peerShareCount(d)}
          <div
            class="drow"
            role="button"
            tabindex="0"
            class:is-pressing={pressing === d.id}
            class:is-offline={!d.online}
            class:has-share={shareCount > 0}
            data-state={d.transport === "localsend" ? "localsend" : undefined}
            onclick={(e) => openRow(e, d.id)}
            onkeydown={(e) => rowKey(e, d.id)}
            onpointerdown={(e) => pressStart(e, d.id)}
            onpointermove={pressMove}
            onpointerup={pressEnd}
            onpointercancel={pressEnd}
            onpointerleave={pressEnd}
            oncontextmenu={(e) => e.preventDefault()}
          >
            <span class="d-av tone-{chip?.tone ?? 'offline'}">
              <span aria-hidden="true">{devices.deviceDisplayName(d).charAt(0).toUpperCase()}</span>
              {#if unread + pending > 0}
                <span
                  class="dn-pending num"
                  role="img"
                  aria-label={t("等你处理 {n} 件：{labels}", { n: unread + pending, labels: pendingLabel(unread, pending) })}
                  title={pendingLabel(unread, pending)}
                >{unread + pending}</span>
              {/if}
            </span>
            <span class="dmain">
              <!-- 第一行只放名字（拿满整行宽度）；在线/离线靠图标与名字颜色区分。 -->
              <span class="dname-row">
                <span
                  class="dname"
                  title={d.online ? devices.deviceDisplayName(d) : `${devices.deviceDisplayName(d)} · ${t("离线")}`}
                >{devices.deviceDisplayName(d)}</span>
                <ClipboardSyncButton peerId={d.id} mobile onToast={(msg) => store.toast(msg)} />
              </span>
              <span class="dmeta">
                <!-- 第二行：地址 + LocalSend 协议徽标 + 交互状态胶囊（靠右）。
                     以前这一格在"此刻经 X 中转"时改写成中转方，用户提出来不要了 —— 中转是
                     本机的选路细节，不摆在设备行上。 -->
                <span class="dip num">{d.ip}:{d.port}</span>
                {#if d.transport === "localsend"}
                  <span class="ls-badge" title="LocalSend">LS</span>
                {/if}
                {#if shareCount > 0}
                  <span
                    class="d-share-summary"
                    title={t("对方共享给本机的共享项（{n} 项），可在「浏览」查看", { n: shareCount })}
                    aria-label={t("对方共享给本机的共享项（{n} 项），可在「浏览」查看", { n: shareCount })}
                  >
                    <Icon name="folder" />
                    <span class="d-share-num num">{shareCount}</span>
                    <span class="d-share-full">{t("可浏览 {n} 项", { n: shareCount })}</span>
                  </span>
                {/if}
                {#if chip}
                  <span class="state-chip {chip.tone}" title={chip.label} aria-label={chip.label}>
                    <i class="dot {chip.dot} {chip.solid ? 'solid' : ''}" aria-hidden="true"></i><span class="chip-label">{chip.label}</span>
                  </span>
                {/if}
              </span>
            </span>
            <span class="dacts">
              <!-- 行内与桌面端设备行逐档同规：整行点击已经能开会话，这里只留"这一刻能做的
                   那一件事"（一颗状态按钮），不再长期摆一颗「发消息」把设备名挤到两三个字。
                   LocalSend 不配对、无长连接：行内不放按钮；离线未绑定 = 配对；在线 = 断开 /
                   连接 / 配对；离线已配对 = 解除配对（与桌面端同一路径，先确认再解除）。 -->
              {#if d.transport !== "localsend"}
                {#if st.dot === "repair"}
                  <button class="btn btn-primary btn-sm" type="button" title={t("重新配对")} onclick={() => store.openSheet({ kind: "pair", peerId: d.id })}>{t("重配")}</button>
                {:else if !d.online && d.paired}
                  <button class="btn btn-ghost btn-sm" type="button" aria-label={t("解除配对")} title={t("解除配对")} onclick={() => void store.unpair(d.id, devices.deviceShortName(d))}>{t("解除")}</button>
                {:else if d.connected}
                  <button class="btn btn-ghost btn-sm" type="button" onclick={() => void store.toggleConnection(d.id, true)}>{t("断开")}</button>
                {:else if d.paired && st.dot !== "retrying"}
                  <button class="btn btn-primary btn-sm" type="button" onclick={() => void store.toggleConnection(d.id, false)}>{t("连接")}</button>
                {:else if !d.paired}
                  <button class="btn btn-primary btn-sm" type="button" onclick={() => store.openSheet({ kind: "pair", peerId: d.id })}>{t("配对")}</button>
                {/if}
              {/if}
            </span>
          </div>
        {/each}
        {#if remainingRows > 0}
          <div class="list-more">
            <button class="btn btn-ghost btn-sm tree-more-btn" type="button" onclick={() => (limit = Math.min(visibleRows.length, limit + LIST_PAGE_SIZE))}>
              {t("显示更多（还有 {n} 项）", { n: remainingRows })}
            </button>
          </div>
        {/if}
      </div>
    {/if}
  </div>
</div>