<script lang="ts">
  import type { PeerDevice } from '$lib/types';
  import { getDevices, loadDevices, deviceState, deviceInteractionChip, needsRepair, deviceDisplayName, deviceShortName, unicastBlockedTip, isLocalOnline, connectionHelpVisible, showConnectionHelp, hideConnectionHelp } from '$lib/stores/devices.svelte';
  import { connectPeer, disconnectPeer } from '$lib/api';
  import * as chat from '$lib/stores/chat.svelte';
  import Icon from '$lib/components/Icon.svelte';
  import EmptyState from '$lib/components/EmptyState.svelte';
  import ConnectionHelp from '$lib/components/ConnectionHelp.svelte';
  import { onMount, tick } from 'svelte';
  import { t } from '$lib/i18n.svelte';
  import { joinSearchText } from '$lib/search';
  import { createSectionSearch, filterBySearch } from '$lib/sectionSearch.svelte';
  import SectionSearchButton from '$lib/components/SectionSearchButton.svelte';
  import SectionSearchRow from '$lib/components/SectionSearchRow.svelte';
  import ClipboardSyncButton from '$lib/components/ClipboardSyncButton.svelte';
  import { roving } from '$lib/roving';
  import { LIST_PAGE_SIZE, focusAfterMore } from '$lib/listPage';
  import { ensurePeerShares, getPeerSharesState } from '$lib/stores/peers.svelte';

  let {
    onToast,
    onMessage,
    onOpenPair,
    onUnpair,
    noticeCount,
  }: {
    onToast: (msg: string) => void;
    /** 打开与这台设备的会话：整行点击走这里（行内不再单独挂「发消息」）。 */
    onMessage?: (device: PeerDevice) => void;
    onOpenPair?: (device: PeerDevice | null) => void;
    onUnpair?: (device: PeerDevice) => void;
    /** 这台设备此刻还挂着几件待处理的通知（F-112）：由 `App` 从右下角那组气泡里数出来。 */
    noticeCount?: (peerId: string) => number;
  } = $props();

  onMount(() => {
    loadDevices().catch(console.error);
  });

  let devices = $derived(getDevices());

  /**
   * 前端筛选（纯本地，不发请求）：局域网里设备一多，靠滚动找一台太慢。
   * 匹配**显示名**（F-101：设了备注就是「备注(设备名)」，所以备注也搜得到）与 **IP**
   * （大小写不敏感）。空串 / 纯空白 = 不过滤。
   *
   * 只过滤显示，不动数据：右键菜单与动作处理都按 `devices` 查表，筛只是少画几行。
   * 搜索入口与文件页三处共用同一套交互/样式（`createSectionSearch` + `.ua-dev-search-*`）。
   */
  const search = createSectionSearch({ count: () => devices.length, shortcut: true });
  /** Ctrl+F / ⌘F 由 App 协调：展开并聚焦设备搜索；低于阈值返回 false 交给 App 回退。 */
  export async function openSearch(): Promise<boolean> {
    if (!search.canSearch) return false;
    await search.openSearch();
    return true;
  }
  let filtered = $derived(
    filterBySearch(devices, search.query, (d) =>
      joinSearchText([deviceDisplayName(d), `${d.ip}:${d.port}`]),
    ),
  );
  let listLimit = $state(LIST_PAGE_SIZE);
  const shownFiltered = $derived(filtered.slice(0, listLimit));
  const remainingDevices = $derived(Math.max(0, filtered.length - listLimit));
  $effect(() => {
    for (const d of shownFiltered) {
      if (d.transport !== 'localsend' && d.paired && d.online && d.connected) ensurePeerShares(d.id);
    }
  });
  /** 对端共享项数量：已连接且清单已加载才显示（与手机端 `peerShareCount` 同一口径）。 */
  function shareCount(d: PeerDevice): number {
    if (d.transport === 'localsend' || !d.connected) return 0;
    const st = getPeerSharesState(d.id);
    return st.loaded && !st.error ? st.items.length : 0;
  }
  $effect(() => {
    void search.query;
    listLimit = LIST_PAGE_SIZE;
  });

  async function showMoreDevices(e: MouseEvent) {
    const button = e.currentTarget as HTMLButtonElement;
    const scope = button.closest('.device-list');
    const hadFocus = document.activeElement === button;
    const start = shownFiltered.length;
    listLimit = Math.min(filtered.length, listLimit + LIST_PAGE_SIZE);
    if (!hadFocus) return;
    await focusAfterMore(scope, '.d-open', start);
  }

  /** 筛选时换成"匹配 x / 共 y 台"：一眼看出是筛剩这么多，而不是设备真的只有这么几台。 */
  let devCountStr = $derived(
    search.query.trim()
      ? t('匹配 {matched} / {total} 台', { matched: filtered.length, total: devices.length })
      : t('{total} 台', { total: devices.length }),
  );

  function deviceInitial(name: string): string {
    return name.charAt(0).toUpperCase();
  }

  /**
   * 头像上那颗角标的悬停 / 读屏文案（数字是两件事加起来的，只说一个数说不清是哪一类：
   * 与底栏「会话」那颗角标同一条规矩）。两半都为空时不会走到这里（角标那时根本不画）。
   */
  function pendingLabel(unread: number, notice: number): string {
    return [
      unread ? t('{n} 条未读消息', { n: unread }) : '',
      notice ? t('{n} 条待处理通知', { n: notice }) : '',
    ].filter(Boolean).join(' · ');
  }

  let listEl = $state<HTMLUListElement | undefined>();

  /* 名字超出就加一档右端渐隐（与标签栏、悬浮框列表同一套）。名字列不包含行尾动作，
     所以裁切只影响名字本身。触发点：行集合变（进出/筛选）、
     某个显示名变（改了备注）；首次渲染也要量一遍。 */
  function markClipped() {
    for (const el of listEl?.querySelectorAll<HTMLElement>('.d-name-txt') ?? []) {
      el.classList.toggle('is-clipped', el.scrollWidth > el.clientWidth + 0.5);
    }
  }
  $effect(() => {
    void shownFiltered.map((d) => deviceDisplayName(d)).join('\u0000');
    void tick().then(markClipped);
  });

  /** 地址未知的设备（只有凭据、还没学到过地址）：别显示成 `:0`。 */
  function addressLabel(d: PeerDevice): string {
    return d.ip && d.port ? `${d.ip}:${d.port}` : t('地址未知');
  }

  /**
   * 「新建会话」：选设备、选模式（一对一 / 单向群发 / 共享群聊）、起名字 ——
   * 与会话浮层右上那颗「＋ 新建会话」是同一条路（`stores/chat` 里的收件人选择框）。
   */
  function openNewConvo() {
    chat.askNewConvo();
  }

  /**
   * 悬停说明：这一行现在到底在做什么（排障时唯一能自证的东西）。
   *
   * 在线/离线由设备名与图标颜色表达，行尾动作/「重连中」由交互状态决定。
   * 这里补的是**为什么**与**该做什么**
   * （`waiting` 那类"本机还在等它"的意思也只有这里说得下）。
   */
  function linkHint(d: PeerDevice): string {
    if (d.transport === 'localsend') {
      if (!isLocalOnline()) return t('本机已离线 · 对端看不到你');
      return d.online
        ? t('LocalSend 设备在线：可以发消息或文件，文件由对方确认后接收。')
        : t('LocalSend 设备当前离线：它重新出现后会恢复在线。');
    }
    if (d.paired && !d.verified) {
      return t('没有钉住这台设备的证书指纹（老记录或凭据缺失）：需要重新配对才能验证身份。');
    }
    if (!d.online) {
      if (!d.paired) {
        // 未绑定又离线：只有"看得见"过的设备才留得到这一行（见 `visibleDevices`）——
        // 它只是最近还在这片网上的痕迹。"为什么连不上"（单播被 AP 隔开那类）不写在这里，
        // 那是发起连接时的一句话（`unicastBlockedTip`）。
        return t('对方此刻联系不上（探活不成）。这一行只是它最近还在这片网上的痕迹；它上线后就能「配对」或「发消息」（消息会排队等它上线）。');
      }
      // 「等上线」并进这一档：拨号待命 / 正在退避都只是"本机在等它"，pill 仍是「离线」。
      const waiting = d.linkState && (d.linkState.kind === 'waiting' || d.linkState.kind === 'retrying');
      const tail = waiting
        ? t('本机还在等它：一出现在网上就自动接回长连接。')
        : t('它上线后这一行会回到在线，长连接是否接回仍按本机「连接」记忆走。');
      return t('对方此刻不在网上（探活看不到它）。这一行留在列表里是为了让你能「解除配对」（本机动作，不需要对方在线）；{tail}', { tail });
    }
    if (!d.paired) {
      return t('还没有与这台设备配对：行尾「配对」可建立关系；也可以直接发消息。');
    }
    const s = d.linkState;
    if (d.connected || !s || s.kind === 'connected') return '';
    switch (s.kind) {
      case 'retrying': return t('正在尝试建立长连接（失败后按 5→60s 退避重试）');
      case 'waiting': return t('对端此刻不在网上：不再空发连接，等它出现（探活/mDNS）或对方自己拨过来');
      case 'stopped':
        switch (s.reason) {
          case 'peerDisconnected': return t('对端点过「断开」：它只是临时暂停这条链路，不是解除配对 —— 自动重拨会被暂时挡住，谁点一次「连接」就恢复');
          case 'tokenRejected': return t('对端不认本机的凭据（它清过数据或已解除配对）：需要重新配对');
          case 'identityChanged': return t('对端证书与本机记住的不一致（对方重装过 / 换过机器？）：需要重新配对才连得上');
          case 'localDisconnected': return t('本机点过「断开」：重启后也不会自动连，点「连接」即可恢复');
          case 'peerRejected': return t('对方拒绝了本机的连接请求：想再试一次就再点一次「连接」（那会重新发一次请求）');
        }
    }
    return '';
  }

  /** 手动断开/连接：长连接只由用户点击发起（配对不再自动建链）。 */
  async function setLink(d: PeerDevice, connect: boolean) {
    try {
      if (connect) {
        // 「连接」= 先向对端发一条**请求**（F-16 的同意制）：对方在它自己的通知里点
        // 「接受」才建链。等待那张卡片由 `link://request_sent` 事件挂上（App 那边），
        // 这里只说清"球踢给对方了"。
        const outcome = await connectPeer(d.id);
        if (outcome.kind === 'asked') {
          hideConnectionHelp();
          onToast(t('已把连接请求发给「{name}」：等它在自己的通知里点「接受」', { name: deviceShortName(d) }));
        } else {
          // 这一台此刻"看得见却直连不通"时，那句解释在这里说 —— 它是"这一次为什么连不上"，
          // 不该做成设备行上的一个常驻状态（见 `unicastBlocked`）。连不上时同时展开排查步骤，
          // 避免只留一条转瞬即逝的 toast（N-11）。
          const tip = unicastBlockedTip(d);
          if (tip) showConnectionHelp();
          else hideConnectionHelp();
          onToast(tip ?? t('正在与「{name}」建立长连接', { name: deviceShortName(d) }));
        }
      } else {
        await disconnectPeer(d.id);
        onToast(t('已与「{name}」断开长连接（临时暂停，不是解除配对）：本机不再自动接回，对方点「连接」可立刻恢复', { name: deviceShortName(d) }));
      }
    } catch (e) {
      if (connect) showConnectionHelp();
      onToast(connect ? t('建立长连接失败：{error}', { error: String(e) }) : t('断开失败：{error}', { error: String(e) }));
    }
  }

  function handleDeviceAction(e: Event) {
    const row = (e.target as HTMLElement).closest('.device-row') as HTMLElement | null;
    if (!row) return;
    const device = devices.find(d => d.id === row.dataset.id);
    if (!device) return;
    const btn = (e.target as HTMLElement).closest('button');
    if (!btn) {
      // 整行可点：打开与这台设备的 direct 会话（LocalSend 与 OrbDrop 同一套做法）。
      // 行内动作仍由右边那几颗按钮各自处理 —— 点按钮不会顺带开会话（上面那个 `btn` 分支）。
      onMessage?.(device);
      return;
    }
    if (btn.hasAttribute('data-unpair')) {
      onUnpair?.(device);
    } else if (btn.hasAttribute('data-connect')) {
      if (!device.paired) {
        onOpenPair?.(device);
      } else {
        void setLink(device, true);
      }
    } else if (btn.hasAttribute('data-disconnect')) {
      void setLink(device, false);
    } else if (btn.hasAttribute('data-pair')) {
      onOpenPair?.(device);
    }
  }

  function openCtx(e: MouseEvent, d: PeerDevice) {
    e.preventDefault();
    const el = (e.target as HTMLElement).closest('.device-row') as HTMLElement | null;
    if (!el) return;
    document.dispatchEvent(new CustomEvent('od:ctx', {
      detail: {
        x: e.clientX, y: e.clientY,
        el, kind: 'device',
        deviceState: d.connected ? 'connected' : d.paired ? 'paired' : 'unbound',
        transport: d.transport ?? 'orbdrop',
        online: d.online,
        needsPair: needsRepair(d) || !d.verified,
        name: deviceDisplayName(d),
        deviceId: d.id,
      }
    }));
  }
</script>

<div class="dev-top-actions">
<button class="btn btn-primary btn-block" id="pairBtn" onclick={() => onOpenPair?.(null)} title={t('添加设备 · 配对码')}>
  <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round">
    <path d="M9.5 14.5 14.5 9.5"/>
    <path d="M7 17H5.5a3.5 3.5 0 0 1 0-7H7M17 7h1.5a3.5 3.5 0 0 1 0 7H17"/>
  </svg>
  {t('配对设备')}
</button>
<!-- 新建会话入口：选几台设备、选模式（一对一 / 单向群发 / 共享群聊）、起名字。 -->
<button class="btn btn-secondary btn-block" onclick={openNewConvo} title={t('新建会话 · 选择多台设备')}>
  <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round">
    <path d="M12 5v14M5 12h14"/>
  </svg>
  {t('新建会话')}
</button>
</div>

{#if connectionHelpVisible()}
  <ConnectionHelp onDismiss={hideConnectionHelp} />
{/if}

<div class="list-label dev-label">
  <span class="ll-name">
    <span class="ll-text">{t('已发现设备')}</span>
    {#if search.canSearch}
      <SectionSearchButton
        {search}
        label={t('搜索局域网设备（设备名或 IP）')}
        controls="devSearchRow"
        keyshortcuts="Control+F /"
      />
    {/if}
  </span>
  <span class="ua-dev-right">
    <span class="num" id="devCount">{devCountStr}</span>
  </span>
  <SectionSearchRow
    {search}
    id="devSearchRow"
    placeholder={t('搜索名称 / IP')}
    label={t('搜索局域网设备（设备名或 IP）')}
  />
</div>

{#if devices.length === 0}
  <EmptyState icon="devices" title={t('还没有已配对设备')} sub={t('点上方「配对设备」开始配对。')}>
    {#snippet children()}
      <button class="btn btn-secondary btn-sm" type="button" onclick={showConnectionHelp}>{t('查看排查步骤')}</button>
    {/snippet}
  </EmptyState>
{:else if filtered.length === 0}
  <!-- 设备在、只是没匹配上：别摆"还没有已配对设备"那张空态（会像是设备丢了）。 -->
  <EmptyState
    icon="devices"
    title={t('没有匹配「{query}」的设备', { query: search.query.trim() })}
    sub={t('搜索只匹配设备名与 IP（{n} 台都没命中）。', { n: devices.length })}
  >
    {#snippet children()}
      <button class="btn btn-secondary btn-sm" onclick={() => search.clearKeepFocus()}>{t('清除搜索')}</button>
    {/snippet}
  </EmptyState>
{:else}
  <!-- svelte-ignore a11y_click_events_have_key_events -->
  <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
  <ul class="ua-card ua-list device-list" id="deviceList" bind:this={listEl} onclick={handleDeviceAction} use:roving={{ mode: 'list' }}>
    {#each shownFiltered as d (d.id)}
      <!-- 交互状态判据与状态点同源（`stores/devices` 的 `deviceState`）：行尾按钮/「重连中」只看它。 -->
      {@const st = deviceState(d)}
      {@const chip = deviceInteractionChip(d)}
      <!-- 这台设备"还有几件等你处理"（F-112）：未读消息（会话 store 算好的）＋ 它那边挂着的
           通知（右下角那组气泡里属于它的几条）。两处都有角标了，头像上再来一颗 —— 设备列表
           一眼扫过去就知道该点哪一台，不必先想"它是不是跟我说过话"。 -->
      {@const unread = chat.unreadForPeer(d.id)}
      {@const notice = noticeCount?.(d.id) ?? 0}
      {@const pending = unread + notice}
      {@const ls = d.transport === 'localsend'}
      {@const shares = shareCount(d)}
      <li
        class="device-row"
        class:online={d.online}
        data-id={d.id}
        data-state={ls ? 'localsend' : d.connected ? 'connected' : d.paired ? 'paired' : 'unbound'}
        data-ip={`${d.ip}:${d.port}`}
        oncontextmenu={(e) => openCtx(e, d)}
      >
        <!-- 头像与设备信息是一个真正的按钮：键盘 Tab 能到这里，Enter / Space 打开会话；
             右侧动作按钮仍是独立的，不把整行套成按钮（避免按钮嵌套）。 -->
        <div
          class="d-open"
          role="button"
          tabindex="-1"
          data-roving-row
          onclick={(e) => {
            e.stopPropagation();
            onMessage?.(d);
          }}
          onkeydown={(e) => {
            if (e.target !== e.currentTarget) return;
            if (e.key !== 'Enter' && e.key !== ' ') return;
            e.preventDefault();
            e.stopPropagation();
            onMessage?.(d);
          }}
        >
          <span class="d-avatar tone-{chip?.tone ?? 'offline'}">
            {deviceInitial(deviceDisplayName(d))}
            {#if pending > 0}
              <!-- 一颗数字角标（不是一颗点）：设备多起来时"哪台最要紧"要靠数字读，点在扫视时
                   都一样大。文案把两半分开报（见 `pendingLabel`）。 -->
              <span
                class="d-av-badge num"
                role="img"
                aria-label={t('等你处理 {n} 件：{label}', { n: pending, label: pendingLabel(unread, notice) })}
                title={pendingLabel(unread, notice)}
              >{pending}</span>
            {/if}
          </span>
          <span class="d-main">
            <span class="d-name">
              <!-- 第一行：名字 + 剪贴板同步图标（仅长连接在线设备显示）。 -->
              <span class="d-name-txt" title={d.online ? deviceDisplayName(d) : `${deviceDisplayName(d)} · ${t('离线')}`}>{deviceDisplayName(d)}</span>
              <ClipboardSyncButton peerId={d.id} onToast={(msg) => onToast(msg)} />
            </span>
            <span class="d-meta">
              <!-- 第二行：地址 + LocalSend 协议徽标 + 交互状态胶囊（靠右）。 -->
              <span class="d-ip" class:num={!!(d.ip && d.port)}>{addressLabel(d)}</span>
              {#if ls}
                <span class="ls-badge" title="LocalSend">LS</span>
              {/if}
              {#if shares > 0}
                <span
                  class="d-share-summary"
                  title={t('对方共享给本机的共享项（{n} 项），可在「浏览」查看', { n: shares })}
                  aria-label={t('对方共享给本机的共享项（{n} 项），可在「浏览」查看', { n: shares })}
                >
                  <Icon name="folder" />
                  <span class="d-share-num num">{shares}</span>
                  <span class="d-share-full">{t('可浏览 {n} 项', { n: shares })}</span>
                </span>
              {/if}
              {#if chip}
                <span class="state-chip {chip.tone}" title={linkHint(d) || chip.label}>
                  <span class="dot {chip.dot} {chip.solid ? 'solid' : ''}" aria-hidden="true"></span>{chip.label}
                </span>
              {/if}
            </span>
          </span>
        </div>
        <div class="d-acts">
          {#if ls}
            <!-- LocalSend 设备：不配对、没有长连接 —— 整行点击打开 direct 会话；
                 备注 / 从列表移除走行尾「⋯」菜单（`od:ctx`，带 `transport`）。 -->
          {:else if st.dot === 'repair'}
            <!-- 指纹缺失 / token 失效 / 身份变化：再点「连接」只会失败，得重新配对换一枚新 token -->
            <button class="btn btn-primary btn-sm" data-pair tabindex="-1" title={t('重新配对')}>{t('重配')}</button>
          {:else if !d.online && d.paired}
            <!-- 已配对但离线：行内唯一能做的本机动作是「解除配对」（后端不依赖长连接，见 unpair_peer）。
                 「连接」在这里不提供：对端不在网上，只会开一个空转的拨号循环；
                 行内也不挂「发消息」：**整行点击照样打开它的会话** —— 与其它行一致，
                 会话里的输入框能用，消息会排队等它上线。
                 **注意这里是"且已配对"**：未绑定的那一档（含"看得见却直连不通"的，F-106）
                 走下面的未绑定那一档 —— 它保留「配对」，同样不给依赖链路的动作。 -->
            <button class="btn btn-ghost btn-sm" data-unpair tabindex="-1" aria-label={t('解除配对')} title={t('解除配对')}>{t('解除')}</button>
          {:else if d.connected}
            <button class="btn btn-ghost btn-sm" data-disconnect tabindex="-1">{t('断开')}</button>
          {:else if d.paired && st.dot !== 'retrying'}
            <!-- 已配对：配对只确立关系，长连接要用户自己点「连接」建立 -->
            <button class="btn btn-primary btn-sm" data-connect tabindex="-1">{t('连接')}</button>
          {:else if !d.paired}
            <button class="btn btn-primary btn-sm" data-pair tabindex="-1">{t('配对')}</button>
          {/if}
        </div>
      </li>
    {/each}
    {#if remainingDevices > 0}
      <li class="list-more">
        <button class="btn btn-ghost btn-sm tree-more-btn" type="button" tabindex="-1" data-roving-row onclick={(e) => void showMoreDevices(e)}>
          {t('显示更多（还有 {n} 项）', { n: remainingDevices })}
        </button>
      </li>
    {/if}
  </ul>
{/if}