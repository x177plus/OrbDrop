<script lang="ts">
  import type { TreeEntry } from '$lib/types';
  import { formatFileSize, formatTime, formatTreeTime } from '$lib/types';
  import { onDestroy, tick, untrack } from 'svelte';
  import FileIcon from '$lib/components/FileIcon.svelte';
  import TreeCollapse from '$lib/components/TreeCollapse.svelte';
  import { fetchTree, peerTree } from '$lib/api';
  import { loadTree, localTreeKey, peerTreeKey, peekTreeCache, prefetchTree } from '$lib/treeCache';
  import { TREE_PAGE_SIZE, autoMore } from '$lib/treePage';
  import { getServerPort } from '$lib/stores/shares.svelte';
  import { dragOut } from '$lib/dragOut';
  import { peerDownloadActive, peerDownloadOf, peerDownloadPct, togglePeerDownloadPause } from '$lib/stores/peerDownloads.svelte';
  import { t } from '$lib/i18n.svelte';
  import { isKeyboardClick } from '$lib/keyboard';
  import TreeNode from './TreeNode.svelte';

  let {
    shareId,
    entry,
    level = 1,
    /**
     * 远程模式下的设备 id：右键菜单要按「对端的文件」而不是「本机共享项」处理，
     * 也决定这一层是问对端要还是问本机要。
     *
     * 对端的地址与凭据**不从前端传**：到对端那一跳是 TLS + 自签证书，WebView 既不会认
     * 我们的证书也不该认 —— 所以整件事走后端命令（`api.peerTree`）。
     */
    peerId,
    /** 对端目录变更信号：值变化时重拉本节点已加载的那一层（F-33）。 */
    refreshSignal = 0,
    /**
     * 本节点所在目录的共享项内相对路径（共享项根 = ''）。
     * 必须由父节点累加传下来：`entry.name` 只是叶子名，深层节点拿它当路径会指错目录
     * （展开子层、下载、BeyondCompare 比较全靠这个相对路径）。
     */
    parentPath = '',
    /** 共享项的显示名（只给右键菜单/上传卡标题用；深层节点从父节点继承）。 */
    shareName = '',
    /** 对端共享项是否允许写回（只影响右键菜单的上传/删除/写回入口；服务端仍会强制校验）。 */
    writeAllowed = true,
  }: {
    shareId: string;
    entry: TreeEntry;
    level?: number;
    peerId?: string;
    refreshSignal?: number;
    parentPath?: string;
    shareName?: string;
    writeAllowed?: boolean;
  } = $props();

  /** 本节点的共享项内相对路径（父目录路径 + 自己这一层名字）。 */
  let ownPath = $derived(parentPath ? `${parentPath}/${entry.name}` : entry.name);
	/** 缓存/预取的唯一键：本机与对端、设备、共享项、目录路径共同定位一层。 */
	let treeKey = $derived(
		peerId ? peerTreeKey(peerId, shareId, ownPath) : localTreeKey(shareId, ownPath),
	);

  /** 子项修改时间：今天给时间，历史给短日期（日期带轻标签）；旧对端缺字段/非法时间时为 null。 */
  const modified = $derived(formatTreeTime(entry.modified));
  const modifiedTitle = $derived(modified ? formatTime(entry.modified) : undefined);

  /** 拖出去的那一项（F-46）：整棵树上的每个节点都能拖。 */
  let dragSource = $derived({ peerId, shareId, path: ownPath, name: entry.name, isDir: entry.isDir });

  /** 对端这一项的手动下载（右键「下载到本地」）：行内背景底色按 `received / total` 推进。 */
  let download = $derived(peerDownloadOf(peerId, shareId, ownPath));
  let downloading = $derived(peerDownloadActive(download));
  let downloadPct = $derived(peerDownloadPct(download));

  /** 拖拽的准备进度/失败原因冒到 App 的浮层：树节点不知道自己在哪个面板上。 */
  function notify(msg: string) {
    document.dispatchEvent(new CustomEvent('od:toast', { detail: msg }));
  }

  /**
   * 双击正在下载的那一行 = 暂停 / 继续；**没有在下载的对端文件 = 打开**。
   *
   * 下载中不打开：那会另起一条打开链路（镜像/暂存），和正在写的下载抢同一份数据；
   * 这一行此刻唯一有意义的动作是暂停/继续（行标题也这么写）。其它情况按文件管理器习惯
   * 直接打开本地副本（见 App 的 `od:open-peer`）。
   */
  async function toggleDownload() {
    if (!peerId || !download || (download.status !== 'running' && download.status !== 'paused')) return;
    const result = await togglePeerDownloadPause(peerId, shareId, ownPath);
    if (result === 'missing') notify(t('这项已不在下载中'));
    else if (result === 'error') notify(t('暂停 / 继续下载失败'));
  }

  /** 文件节点主动作：本机文件交给系统默认程序；对端文件按下载状态暂停/继续或打开。 */
  function activateFile() {
    if (!peerId) {
      // 本机共享项里的文件：直接交给系统默认程序（与对端的「打开」同一手势）。
      document.dispatchEvent(new CustomEvent('od:open-local', {
        detail: { shareId, path: ownPath, name: entry.name, isDir: false },
      }));
      return;
    }
    if (download && (download.status === 'running' || download.status === 'paused')) {
      void toggleDownload();
      return;
    }
    document.dispatchEvent(new CustomEvent('od:open-peer', {
      detail: { peerId, shareId, path: ownPath, name: entry.name, isDir: false },
    }));
  }

  function fileDblClick(e: MouseEvent) {
    e.preventDefault();
    e.stopPropagation();
    activateFile();
  }

  /** 键盘激活整行按钮（`detail === 0`）：鼠标单击仍留给双击手势。 */
  function nodeOpenClick(e: MouseEvent, action: () => void) {
    if (!isKeyboardClick(e)) return;
    e.preventDefault();
    e.stopPropagation();
    action();
  }

	let expanded = $state(false);
	let children = $state<TreeEntry[]>([]);
	let visibleCount = $state(TREE_PAGE_SIZE);
	let loaded = $state(false);
	let loading = $state(false);
	let error = $state<string | null>(null);
	let moreButton = $state<HTMLButtonElement | null>(null);

	const shownChildren = $derived(children.slice(0, visibleCount));
	const remainingChildren = $derived(Math.max(0, children.length - visibleCount));

	function fetchChildren(): Promise<TreeEntry[]> {
		return peerId
			? peerTree(peerId, shareId, ownPath)
			: fetchTree(getServerPort(), shareId, ownPath);
	}

	async function loadChildren(force = false) {
		const key = treeKey;
		if (!force) {
			const cached = peekTreeCache(key);
			if (cached !== undefined) {
				children = cached;
				if (!loaded) visibleCount = TREE_PAGE_SIZE;
				loaded = true;
				error = null;
				loading = false;
				return;
			}
		}
		loading = true;
		error = null;
		try {
			children = await loadTree(key, fetchChildren, { force });
			if (!loaded) visibleCount = TREE_PAGE_SIZE;
			loaded = true;
		} catch (e: any) {
			error = e?.message ?? t('加载失败');
		} finally {
			loading = false;
		}
	}

	function toggle() {
		if (!entry.isDir) return;
		if (!expanded) {
			expanded = true;
			if (!loaded && !loading) void loadChildren();
			return;
		}
		expanded = false;
	}

	async function showMore() {
		const button = moreButton;
		const scope = button?.closest('.tree-anim-inner') ?? null;
		const hadFocus = button !== null && document.activeElement === button;
		const start = visibleCount;
		visibleCount = Math.min(children.length, visibleCount + TREE_PAGE_SIZE);
		if (!hadFocus || !scope) return;
		await tick();
		const rows = scope.querySelectorAll<HTMLElement>(`[data-roving-level="${level + 1}"]`);
		rows[start]?.focus();
	}

	/**
	 * hover / 聚焦目录行先等一小会儿再预取下一层：鼠标扫过列表、方向键连续移动时
	 * 不把每个经过的目录都发出请求；停住 120ms 才真正发。
	 */
	const PREFETCH_DELAY_MS = 120;
	let prefetchTimer: ReturnType<typeof setTimeout> | null = null;
	let cancelPrefetch: (() => void) | null = null;

	function clearScheduledPrefetch() {
		if (prefetchTimer !== null) {
			clearTimeout(prefetchTimer);
			prefetchTimer = null;
		}
	}

	function schedulePrefetch() {
		if (!entry.isDir || loaded || loading || prefetchTimer !== null) return;
		prefetchTimer = setTimeout(() => {
			prefetchTimer = null;
			if (loaded || loading) return;
			cancelPrefetch?.();
			cancelPrefetch = prefetchTree(treeKey, fetchChildren);
		}, PREFETCH_DELAY_MS);
	}

	function cancelPrefetchOnUnmount() {
		clearScheduledPrefetch();
		cancelPrefetch?.();
		cancelPrefetch = null;
	}

	onDestroy(cancelPrefetchOnUnmount);

  // 对端目录变更（F-33）：已经加载过的那一层重拉，展开状态保持不变。
  // 依赖只取 refreshSignal —— 读 loaded/entry 会把自己变成响应式依赖，形成多余往返。
	$effect(() => {
		const signal = refreshSignal;
		if (signal === 0) return;             // 初值：本地树与首次挂载都不触发
		untrack(() => {
			if (!entry.isDir || !loaded) return;
			clearScheduledPrefetch();
			void loadChildren(true);
		});
	});

  function openCtx(e: MouseEvent) {
    e.preventDefault();
    e.stopPropagation();
    document.dispatchEvent(new CustomEvent('od:ctx', {
      detail: peerId
        ? { x: e.clientX, y: e.clientY, kind: 'peer', peerId, shareId, shareName, path: ownPath, isDir: entry.isDir, size: entry.size, name: entry.name, writeAllowed }
        : { x: e.clientX, y: e.clientY, kind: 'share', shareId, path: ownPath, isDir: entry.isDir, name: entry.name }
    }));
  }

  const ICON_CHEVRON = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="m9 6 6 6-6 6"/></svg>';
</script>

{#if entry.isDir}
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div
    class="node"
    class:open={expanded}
    style={`--tree-depth: ${level}`}
    data-od-peer-id={peerId}
    data-od-share-id={shareId}
    data-od-share-name={shareName}
    data-od-path={ownPath}
    data-od-name={entry.name}
    data-od-isdir="true"
    title={t('双击展开「{name}」', { name: entry.name })}
    ondblclick={(e) => {
      if ((e.target as HTMLElement | null)?.closest('.chev')) return;
      e.preventDefault();
      e.stopPropagation();
      void toggle();
    }}
		oncontextmenu={openCtx}
		onpointerenter={(e) => { if (e.pointerType === 'mouse') schedulePrefetch(); }}
		onpointerleave={clearScheduledPrefetch}
		use:dragOut={{ source: dragSource, onMessage: notify }}
	>
		<!-- svelte-ignore a11y_click_events_have_key_events a11y_no_static_element_interactions -->
		<span class="chev" aria-hidden="true" onclick={(e) => { e.stopPropagation(); void toggle(); }}>
      {@html ICON_CHEVRON}
    </span>
    <button
      class="node-open"
      type="button"
      tabindex="-1"
      data-roving-row
      data-roving-level={level}
		data-drag-handle
		aria-expanded={expanded}
		onfocus={schedulePrefetch}
		onblur={clearScheduledPrefetch}
		onclick={(e) => nodeOpenClick(e, () => void toggle())}
	>
      <span class="f-icon"><FileIcon name={entry.name} isDir size={14} /></span>
      <span class="n-name">{entry.name}</span>
      {#if modified}
        <span class="n-meta" title={modifiedTitle}>
          {#if modified.isDate}<span class="t-date">{modified.text}</span>{:else}{modified.text}{/if}
        </span>
      {/if}
    </button>
  </div>
  <TreeCollapse open={expanded}>
    {#if loading}
      <div class="node" style={`--tree-depth: ${level + 1}`}><span class="n-name" style="color:var(--muted)">{t('加载中…')}</span></div>
    {:else if error}
			<div class="node tree-err" style={`--tree-depth: ${level + 1}`}>
				<span class="n-name">{t('读取目录失败')}</span>
				<button class="btn btn-ghost btn-sm" type="button" onclick={(e) => { e.stopPropagation(); void loadChildren(true); }}>{t('重试')}</button>
			</div>
    {:else if loaded && children.length === 0}
      <div class="node" style={`--tree-depth: ${level + 1}`}><span class="n-name" style="color:var(--muted)">{t('空目录')}</span></div>
    {:else if loaded}
      {#each shownChildren as child (child.name)}
        <TreeNode {shareId} entry={child} level={level + 1} parentPath={ownPath} {peerId} {refreshSignal} {shareName} {writeAllowed} />
      {/each}
      {#if remainingChildren > 0}
        <div class="node tree-more" style={`--tree-depth: ${level + 1}`}>
          <button
            class="btn btn-ghost btn-sm tree-more-btn"
            type="button"
            tabindex="-1"
            bind:this={moreButton}
            data-roving-row
            data-roving-level={level + 1}
            use:autoMore
            onclick={(e) => { e.stopPropagation(); void showMore(); }}
          >
            {t('显示更多（还有 {n} 项）', { n: remainingChildren })}
          </button>
        </div>
      {/if}
    {/if}
  </TreeCollapse>

{:else}
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div
    class="node"
    style={`--tree-depth: ${level}; --dl-pct: ${downloadPct / 100}`}
    class:dl-active={downloading}
    class:dl-paused={download?.status === 'paused'}
    data-od-peer-id={peerId}
    data-od-share-id={shareId}
    data-od-share-name={shareName}
    data-od-path={ownPath}
    data-od-name={entry.name}
    data-od-isdir="false"
    title={download?.status === 'paused'
      ? t('已暂停 · 双击继续「{name}」', { name: entry.name })
      : download?.status === 'running'
        ? t('双击暂停「{name}」', { name: entry.name })
        : t('双击打开「{name}」', { name: entry.name })}
    ondblclick={fileDblClick}
    oncontextmenu={openCtx}
    use:dragOut={{ source: dragSource, onMessage: notify }}
  >
    <button
      class="node-open"
      type="button"
      tabindex="-1"
      data-roving-row
      data-roving-level={level}
      data-drag-handle
      onclick={(e) => nodeOpenClick(e, activateFile)}
    >
      <span class="f-icon"><FileIcon name={entry.name} isDir={false} size={14} /></span>
      <span class="n-name">{entry.name}</span>
      <span class="n-meta" title={modifiedTitle}>
        <span>{formatFileSize(entry.size)}</span>
        {#if modified}
          {#if modified.isDate}<span class="t-date">{modified.text}</span>{:else}{modified.text}{/if}
        {/if}
      </span>
    </button>
  </div>
{/if}