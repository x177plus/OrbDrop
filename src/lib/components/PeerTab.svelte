<script lang="ts">
  import { onMount, untrack } from 'svelte';
  import { listen } from '@tauri-apps/api/event';
  import { peerTree } from '$lib/api';
  import { getPeerSharesState, loadPeerShares } from '$lib/stores/peers.svelte';
  import { peerDownloadActive, peerDownloadOf, peerDownloadPct, togglePeerDownloadPause } from '$lib/stores/peerDownloads.svelte';
  import { deviceShortName } from '$lib/stores/devices.svelte';
  import { shareMeta, shareUnavailable, shareWriteAllowed } from '$lib/types';
  import type { PeerDevice, PeerShareItem, TreeEntry } from '$lib/types';
  import { dragOut } from '$lib/dragOut';
  import TreeNode from './TreeNode.svelte';
  import Icon from '$lib/components/Icon.svelte';
  import EmptyState from '$lib/components/EmptyState.svelte';
  import FileIcon from '$lib/components/FileIcon.svelte';
  import { t } from '$lib/i18n.svelte';
  import { isKeyboardClick } from '$lib/keyboard';
  import { roving } from '$lib/roving';

  let {
    device,
    headless = false,
    refreshToken = 0,
    onToast,
  }: {
    device: PeerDevice;
    /** 统一壳的浏览页已经有设备 chips，不再重复画一行设备头。 */
    headless?: boolean;
    /** 顶层「刷新」按钮的序号：文件页的刷新同时重拉当前对端共享项。 */
    refreshToken?: number;
    onToast: (msg: string) => void;
  } = $props();

  interface ShareTree { expanded: boolean; entries: TreeEntry[]; loaded: boolean; loading: boolean; error: string | null; }
  let treeStates = $state<Record<string, ShareTree>>({});
  // 未展开过的共享项用只读占位：渲染期只能读状态，建条目必须发生在事件处理里。
  const EMPTY_TREE: ShareTree = Object.freeze({ expanded: false, entries: [], loaded: false, loading: false, error: null });

  /** 每次收到对端目录变更就自增，驱动 TreeNode 重拉自己已加载的那一层（F-33）。 */
  let refreshSignal = $state(0);

  /** 短名（F-101）：有备注就只写备注（没备注才是设备名）—— 会话、标签栏、页头都用它。 */
  const deviceName = $derived(deviceShortName(device));

  const shares = $derived(getPeerSharesState(device.id));

  $effect(() => {
    // 只跟刷新序号走：reloadShares 会读/写 treeStates、refreshSignal，
    // 若在 effect 里直接追踪，会把自身触发的树状态变化当成新依赖，刷新一次就自激成死循环。
    const token = refreshToken;
    if (token) untrack(() => void reloadShares());
  });

  function treeState(shareId: string): ShareTree {
    return treeStates[shareId] ?? EMPTY_TREE;
  }

  function patchTree(shareId: string, next: Partial<ShareTree>) {
    treeStates = { ...treeStates, [shareId]: { ...treeState(shareId), ...next } };
  }

  onMount(() => {
    void loadPeerShares(device.id);

    // 对端目录变更（F-33）：根层就地重拉，展开中的子层靠 refreshSignal 各自重拉。
    // **节流 + 尾沿**（见 `queueShareRefresh`）：逐条刷会把对端与本机界面一起压住。
    const changed = listen<{ shareId: string; path: string; kind: string }>('share://changed', (ev) => {
      const shareId = ev.payload.shareId;
      if (!treeState(shareId).loaded) return;      // 没打开过的共享项不用管
      queueShareRefresh(shareId);
    });

    // 本机刚删掉这一页里的一个文件：不等对端 watcher 的 300ms 防抖 + WS 回传，
    // 直接重拉已加载的根层（展开中的子层由 `refreshSignal` 驱动）。
    const onDeleted = (e: Event) => {
      const d = (e as CustomEvent).detail as
        | { kind?: string; peerId?: string; shareId?: string }
        | undefined;
      if (d?.kind !== 'peer' || d.peerId !== device.id || !d.shareId) return;
      refreshSignal += 1;
      if (treeState(d.shareId).loaded) void loadShareRoot(d.shareId, true);
    };
    document.addEventListener('od:entry-deleted', onDeleted);

    return () => {
      if (changedTimer !== null) { clearTimeout(changedTimer); changedTimer = null; }
      pendingChanged.clear();
      document.removeEventListener('od:entry-deleted', onDeleted);
      void changed.then((fn) => fn());
    };
  });

  /**
   * 一轮变更之后多久再刷一次（尾沿也算一次）。
   *
   * 为什么必须节流：对端一次构建能在几百毫秒里连着报几百条变更，而这里每收一条就
   * `refreshSignal += 1`（展开中的每一层树各自重拉一遍）+ 重拉一次根层 —— 1300 条/秒
   * 就是一场请求风暴（打的是对端的 HTTP，卡的是本机界面）。**节流而不是单纯防抖**：
   * 持续爆发期间仍然每 `CHANGED_REFRESH_MS` 刷一次（"远端在跟着刷新"这件事不能丢），
   * 而**尾沿**保证爆发停下来之后还会再刷最后一次 —— 不会停在中间态。
   */
  const CHANGED_REFRESH_MS = 400;
  let changedTimer: ReturnType<typeof setTimeout> | null = null;
  let changedAt = 0;
  const pendingChanged = new Set<string>();

  function queueShareRefresh(shareId: string) {
    pendingChanged.add(shareId);
    if (changedTimer !== null) clearTimeout(changedTimer);
    const wait = Math.max(0, CHANGED_REFRESH_MS - (Date.now() - changedAt));
    changedTimer = setTimeout(() => {
      changedTimer = null;
      changedAt = Date.now();
      const ids = [...pendingChanged];
      pendingChanged.clear();
      refreshSignal += 1;                          // 展开中的子层各自重拉
      for (const id of ids) {
        if (treeState(id).expanded) void loadShareRoot(id, true);
      }
    }, wait);
  }

  async function loadShareRoot(shareId: string, inPlace = false) {
    // 刷新已展开的层时保持原样（不显示"加载中…"、不清空条目）：否则树会被卸载重建，
    // 展开状态和子层缓存全丢，反而看不出"自动刷新"。
    patchTree(shareId, inPlace ? { error: null } : { loading: true, error: null });
    try {
      const entries = await peerTree(device.id, shareId, '');
      patchTree(shareId, { entries, loaded: true });
    } catch (e: unknown) {
      patchTree(shareId, { error: e instanceof Error ? e.message : t('加载失败') });
    } finally {
      patchTree(shareId, { loading: false });
    }
  }

  async function toggleShare(share: PeerShareItem) {
    if (shareUnavailable(share)) return;
    const st = treeState(share.id);
    if (share.isDir && !st.loaded && !st.loading) {
      await loadShareRoot(share.id);
    }
    patchTree(share.id, { expanded: !treeState(share.id).expanded });
  }

  /** 顶层刷新（F-33）：重拉共享项清单 + 已加载的根层，展开状态保持不变。 */
  async function reloadShares() {
    refreshSignal += 1;
    for (const [shareId, st] of Object.entries(treeStates)) {
      if (st.loaded) void loadShareRoot(shareId, true);
    }
    await loadPeerShares(device.id);
  }

  function openCtx(e: MouseEvent, share: PeerShareItem) {
    e.preventDefault();
    e.stopPropagation();
    dispatchCtx(e, { shareId: share.id, path: '', isDir: share.isDir, size: share.size ?? 0, name: share.name, writeAllowed: shareWriteAllowed(share) });
  }

  function dispatchCtx(e: MouseEvent, item: { shareId: string; path: string; isDir: boolean; size: number; name: string; writeAllowed?: boolean }) {
    document.dispatchEvent(new CustomEvent('od:ctx', {
      detail: { x: e.clientX, y: e.clientY, kind: 'peer', peerId: device.id, ...item }
    }));
  }

  /** 打开/展开共享项根行：目录展开或收起；文件下载中暂停/继续，否则打开。 */
  function activateShareRoot(share: PeerShareItem) {
    if (shareUnavailable(share)) {
      onToast(t('路径不可用，已暂停对外共享'));
      return;
    }
    if (share.isDir) {
      void toggleShare(share);
      return;
    }
    const dl = peerDownloadOf(device.id, share.id, '');
    if (dl && (dl.status === 'running' || dl.status === 'paused')) {
      void toggleShareDownload(share);
      return;
    }
    document.dispatchEvent(new CustomEvent('od:open-peer', {
      detail: { peerId: device.id, shareId: share.id, path: '', name: share.name, isDir: false },
    }));
  }

  /** 双击共享项根那一行：目录 = 展开/收起；文件 = 下载中暂停/继续，否则打开。 */
  function shareDblClick(e: MouseEvent, share: PeerShareItem) {
    const target = e.target as HTMLElement | null;
    if (target?.closest('.ua-rowchev')) return;
    e.preventDefault();
    e.stopPropagation();
    activateShareRoot(share);
  }

  /** 键盘激活整行按钮（`detail === 0`）：鼠标单击仍留给双击手势。 */
  function shareOpenClick(e: MouseEvent, share: PeerShareItem) {
    if (!isKeyboardClick(e)) return;
    e.preventDefault();
    e.stopPropagation();
    activateShareRoot(share);
  }

  /** 文件共享项根：下载中 → 暂停，已暂停 → 继续。 */
  async function toggleShareDownload(share: PeerShareItem) {
    if (share.isDir || shareUnavailable(share)) return;
    const dl = peerDownloadOf(device.id, share.id, '');
    if (!dl || (dl.status !== 'running' && dl.status !== 'paused')) return;
    const result = await togglePeerDownloadPause(device.id, share.id, '');
    if (result === 'missing') onToast(t('这项已不在下载中'));
    else if (result === 'error') onToast(t('暂停 / 继续下载失败'));
  }

</script>

{#if !headless}
<div class="peer-head">
  <span class="d-avatar">{deviceName.charAt(0).toUpperCase()}</span>
  <div class="d-main">
    <div class="d-name" title={deviceName}>{deviceName}</div>
    <div class="d-ip num">{device.ip}:{device.port}</div>
  </div>
  <span class="state-chip live"><span class="dot live"></span>{t('长连接')}</span>
  <button class="icon-btn" onclick={() => void reloadShares()} aria-label={t('刷新共享项')} title={t('刷新共享项')}>
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="M21 12a9 9 0 1 1-2.6-6.4M21 4v5h-5"/></svg>
  </button>
</div>
{/if}

{#if headless}
  <div class="ua-section-head">
    <span>{t('共享项')}</span>
    <span class="ua-head-actions">
      <span class="num">{t('{n} 项', { n: shares.items.length })}</span>
    </span>
  </div>
{:else}
  <div class="list-label">
    <span>{t('共享项')}</span>
    <span class="num">{t('{n} 项', { n: shares.items.length })}</span>
  </div>
{/if}

{#if shares.error}
  <EmptyState
    icon="warning"
    title={t('读取共享项失败')}
    sub={t('对方只把开了广播的共享项发给长连接设备；确认双方仍在长连接状态后重试。')}
  >
    {#snippet children()}
      <button class="btn btn-secondary btn-sm" type="button" onclick={() => void reloadShares()}>{t('重试')}</button>
    {/snippet}
  </EmptyState>
{:else if shares.loading && !shares.loaded}
  <EmptyState loading framed={false} title={t('正在读取「{name}」的共享项…', { name: deviceName })} />
{:else if shares.items.length === 0}
  <EmptyState
    icon="folder"
    title={t('对方还没有向本机广播共享项')}
    sub={t('对方在「本机」标签里打开某个共享项的广播开关后，这里会自动出现。')}
  />
{:else}
  <ul class="share-list" use:roving={{ mode: 'tree' }}>
    {#each shares.items as share (share.id)}
      {@const ts = treeState(share.id)}
      {@const unavailable = shareUnavailable(share)}
      {@const dl = peerDownloadOf(device.id, share.id, '')}
      {@const dlActive = !unavailable && !share.isDir && peerDownloadActive(dl)}
      {@const dlPaused = !unavailable && !share.isDir && dl?.status === 'paused'}
      {@const dlPct = peerDownloadPct(dl)}
      {@const metaText = unavailable ? t('路径不可用，已暂停对外共享') : shareMeta(share.isDir, share.itemCount, share.size)}
      {@const metaIsSize = !unavailable && !share.isDir && typeof share.size === 'number'}
      <li
        class="share-item"
        class:folder={share.isDir}
        class:open={ts.expanded}
        class:is-unavailable={unavailable}
        oncontextmenu={(e) => openCtx(e, share)}
      >
        <!-- svelte-ignore a11y_no_static_element_interactions -->
        <div
          class="share-row"
          class:dl-active={dlActive}
          class:dl-paused={dlPaused}
          style="--dl-pct: {dlPct / 100}"
          data-od-peer-id={device.id}
          data-od-share-id={share.id}
          data-od-share-name={share.name}
          data-od-path=""
          data-od-name={share.name}
          data-od-isdir={share.isDir ? 'true' : 'false'}
          title={unavailable
            ? t('路径不可用，已暂停对外共享')
            : dlPaused
              ? t('已暂停 · 双击继续「{name}」', { name: share.name })
              : dl?.status === 'running'
                ? t('双击暂停「{name}」', { name: share.name })
                : share.isDir
                  ? t('双击展开「{name}」', { name: share.name })
                  : t('双击打开「{name}」', { name: share.name })}
          ondblclick={(e) => shareDblClick(e, share)}
          use:dragOut={{ source: { peerId: device.id, shareId: share.id, path: '', name: share.name, isDir: share.isDir }, onMessage: onToast }}
        >
          {#if share.isDir && !unavailable}
            <!-- svelte-ignore a11y_click_events_have_key_events a11y_no_static_element_interactions -->
            <span class="ua-rowchev" class:open={ts.expanded} aria-hidden="true" onclick={(e) => { e.stopPropagation(); void toggleShare(share); }}>
              <Icon name="chev" />
            </span>
          {/if}
          <button
            class="row-open"
            type="button"
            tabindex="-1"
            data-roving-row
            data-roving-level="0"
            data-drag-handle
            aria-expanded={share.isDir && !unavailable ? ts.expanded : undefined}
            onclick={(e) => shareOpenClick(e, share)}
          >
            <span class="f-icon material" class:folder={share.isDir} class:is-unavailable={unavailable}>
              {#if unavailable}<Icon name="warning" />{:else}<FileIcon name={share.name} isDir={share.isDir} size={20} />{/if}
            </span>
            <div class="s-main">
              <div class="s-name">{share.name}</div>
              <div class="s-meta">
                <span class:num={metaIsSize}>{metaText}</span>
                {#if !shareWriteAllowed(share)}<span class="ro-tag">{t('只读')}</span>{/if}
              </div>
            </div>
          </button>
        </div>

        {#if share.isDir && !unavailable}
          <div class="tree" aria-hidden={!ts.expanded}>
            <div class="tree-inner">
              {#if ts.loading}
                <div class="node"><span class="n-name" style="color:var(--muted)">{t('加载中…')}</span></div>
              {:else if ts.error}
                <div class="node tree-err">
                  <span class="n-name">{t('读取目录失败')}</span>
                  <button class="btn btn-ghost btn-sm" type="button" onclick={() => void loadShareRoot(share.id)}>{t('重试')}</button>
                </div>
              {:else if ts.expanded && ts.entries.length === 0}
                <div class="node"><span class="n-name" style="color:var(--muted)">{t('空目录')}</span></div>
              {:else if ts.expanded}
                {#each ts.entries as entry (entry.name)}
                  <TreeNode shareId={share.id} {entry} level={1} peerId={device.id} {refreshSignal} shareName={share.name} writeAllowed={shareWriteAllowed(share)} />
                {/each}
              {/if}
            </div>
          </div>
        {/if}
      </li>
    {/each}
  </ul>
{/if}