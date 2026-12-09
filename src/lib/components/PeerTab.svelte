<script lang="ts">
  import { onMount } from 'svelte';
  import { listen } from '@tauri-apps/api/event';
  import { peerTree } from '$lib/api';
  import { getPeerSharesState, loadPeerShares } from '$lib/stores/peers.svelte';
  import { peerDownloadActive, peerDownloadOf, peerDownloadPct, togglePeerDownloadPause } from '$lib/stores/peerDownloads.svelte';
  import { deviceShortName } from '$lib/stores/devices.svelte';
  import { shareMeta } from '$lib/types';
  import type { PeerDevice, PeerShareItem, TreeEntry } from '$lib/types';
  import { dragOut } from '$lib/dragOut';
  import TreeNode from './TreeNode.svelte';
  import Icon from '$lib/components/Icon.svelte';
  import { t } from '$lib/i18n.svelte';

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
    if (refreshToken) void reloadShares();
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
    dispatchCtx(e, { shareId: share.id, path: '', isDir: share.isDir, size: share.size ?? 0, name: share.name });
  }

  function dispatchCtx(e: MouseEvent, item: { shareId: string; path: string; isDir: boolean; size: number; name: string }) {
    document.dispatchEvent(new CustomEvent('od:ctx', {
      detail: { x: e.clientX, y: e.clientY, kind: 'peer', peerId: device.id, ...item }
    }));
  }

  /** 双击共享项根那一行：目录 = 展开/收起；文件 = 下载中暂停/继续，否则打开。 */
  function shareDblClick(e: MouseEvent, share: PeerShareItem) {
    if (share.isDir) {
      e.preventDefault();
      e.stopPropagation();
      void toggleShare(share);
      return;
    }
    const dl = peerDownloadOf(device.id, share.id, '');
    if (dl && (dl.status === 'running' || dl.status === 'paused')) {
      void toggleShareDownload(e, share);
      return;
    }
    e.preventDefault();
    e.stopPropagation();
    document.dispatchEvent(new CustomEvent('od:open-peer', {
      detail: { peerId: device.id, shareId: share.id, path: '', name: share.name, isDir: false },
    }));
  }

  /** 双击共享项根那一行（文件）：下载中 → 暂停，已暂停 → 继续。 */
  async function toggleShareDownload(e: MouseEvent, share: PeerShareItem) {
    if (share.isDir) return;
    const dl = peerDownloadOf(device.id, share.id, '');
    if (!dl || (dl.status !== 'running' && dl.status !== 'paused')) return;
    e.preventDefault();
    e.stopPropagation();
    const result = await togglePeerDownloadPause(device.id, share.id, '');
    if (result === 'missing') onToast(t('这项已不在下载中'));
    else if (result === 'error') onToast(t('暂停 / 继续下载失败'));
  }

  const ICON_CHEVRON = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="m9 6 6 6-6 6"/></svg>';
  const ICON_FOLDER = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"><path d="M3 7a2 2 0 0 1 2-2h4.2a2 2 0 0 1 1.4.6L12 7h7a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7Z"/></svg>';
  const ICON_FILE = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6"><path d="M6 3h8l5 5v13H6V3Z"/></svg>';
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
  <div class="empty">
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <path d="M12 9v4M12 17h.01M10.3 3.9 1.8 18a2 2 0 0 0 1.7 3h17a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0Z"/>
    </svg>
    <p>{shares.error}</p>
    <p class="e-sub">{t('对方只把开了广播的共享项发给长连接设备；确认双方仍在长连接状态后重试。')}</p>
  </div>
{:else if shares.loading && !shares.loaded}
  <div class="empty"><p>{t('正在读取「{name}」的共享项…', { name: deviceName })}</p></div>
{:else if shares.items.length === 0}
  <div class="empty">
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2v11Z"/>
    </svg>
    <p>{t('对方还没有向本机广播共享项')}</p>
    <p class="e-sub">{t('对方在「本机」标签里打开某个共享项的广播开关后，这里会自动出现。')}</p>
  </div>
{:else}
  <ul class="share-list">
    {#each shares.items as share (share.id)}
      {@const ts = treeState(share.id)}
      {@const dl = peerDownloadOf(device.id, share.id, '')}
      {@const dlActive = !share.isDir && peerDownloadActive(dl)}
      {@const dlPaused = !share.isDir && dl?.status === 'paused'}
      {@const dlPct = peerDownloadPct(dl)}
      <li
        class="share-item"
        class:folder={share.isDir}
        class:open={ts.expanded}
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
          title={dlPaused
            ? t('已暂停 · 双击继续「{name}」', { name: share.name })
            : dl?.status === 'running'
              ? t('双击暂停「{name}」', { name: share.name })
              : share.isDir
                ? t('双击展开「{name}」', { name: share.name })
                : t('双击打开「{name}」', { name: share.name })}
          ondblclick={(e) => shareDblClick(e, share)}
          use:dragOut={{ source: { peerId: device.id, shareId: share.id, path: '', name: share.name, isDir: share.isDir }, onMessage: onToast }}
        >
          {#if share.isDir}
            <button class="chev" onclick={() => toggleShare(share)} aria-label={t('展开')}>{@html ICON_CHEVRON}</button>
          {:else}
            <button class="chev" style="visibility:hidden">{@html ICON_CHEVRON}</button>
          {/if}
          <span class="f-icon">{@html share.isDir ? ICON_FOLDER : ICON_FILE}</span>
          <div class="s-main">
            <div class="s-name">{share.name}</div>
            <div class="s-meta"><span class="num">{shareMeta(share.isDir, share.itemCount, share.size)}</span></div>
          </div>
          {#if !share.isDir}
            <button
              class="ua-iconbtn ua-file-more"
              type="button"
              aria-label={t('共享项操作')}
              title={t('共享项操作')}
              onclick={(e) => {
                e.stopPropagation();
                dispatchCtx(e, { shareId: share.id, path: '', isDir: share.isDir, size: share.size ?? 0, name: share.name });
              }}
            >
              <Icon name="more" />
            </button>
          {/if}
        </div>

        {#if share.isDir}
          <div class="tree">
            <div class="tree-inner">
              {#if ts.loading}
                <div class="node"><span class="n-name" style="color:var(--muted)">{t('加载中…')}</span></div>
              {:else if ts.error}
                <div class="node"><span class="n-name" style="color:var(--warn)">{ts.error}</span></div>
              {:else if ts.expanded && ts.entries.length === 0}
                <div class="node"><span class="n-name" style="color:var(--muted)">{t('空目录')}</span></div>
              {:else if ts.expanded}
                {#each ts.entries as entry (entry.name)}
                  <TreeNode shareId={share.id} {entry} level={1} peerId={device.id} {refreshSignal} shareName={share.name} />
                {/each}
              {/if}
            </div>
          </div>
        {/if}
      </li>
    {/each}
  </ul>
{/if}