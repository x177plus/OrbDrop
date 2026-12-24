<script lang="ts">
  import { flushSync, onMount, tick } from 'svelte';
  import { getShares, loadShares, reorderShares, toggleBroadcast } from '$lib/stores/shares.svelte';
  import { getDevices, deviceShortName } from '$lib/stores/devices.svelte';
  import { getServerPort, setServerPort } from '$lib/stores/shares.svelte';
  import { getActualPort } from '$lib/api';
  import TreeNode from './TreeNode.svelte';
  import { dragOut } from '$lib/dragOut';
  import type { TreeEntry } from '$lib/types';
  import { fetchTree } from '$lib/api';
  import type { ShareItem } from '$lib/types';
  import { loadTree, localTreeKey, prefetchTree, invalidateLocalTree } from '$lib/treeCache';
  import { TREE_PAGE_SIZE, autoMore } from '$lib/treePage';
  import { formatFileSize, formatTreeTime, shareMeta, shareUnavailable, shareUnavailableHint } from '$lib/types';
  import { shareReadOnly, shareScopePillLabel, shareBroadcastRecipients, isShareScoped } from '$lib/shareAccess';
  import { t } from '$lib/i18n.svelte';
  import Icon from '$lib/components/Icon.svelte';
  import EmptyState from '$lib/components/EmptyState.svelte';
  import FileIcon from '$lib/components/FileIcon.svelte';
  import SectionSearchButton from '$lib/components/SectionSearchButton.svelte';
  import SectionSearchRow from '$lib/components/SectionSearchRow.svelte';
  import { joinSearchText } from '$lib/search';
  import { createSectionSearch, filterBySearch } from '$lib/sectionSearch.svelte';
  import { createRecursiveSearch } from '$lib/recursiveSearch.svelte';
  import {
    joinRelativePath,
    mergeSearchResults,
    shareAbsolutePath,
    type FileSearchResult,
    type SearchDirEntry,
    type SearchRoot,
  } from '$lib/fileSearch';
  import FileSearchList from '$lib/components/FileSearchList.svelte';
  import { isKeyboardClick } from '$lib/keyboard';
  import { roving } from '$lib/roving';

  let {
    onToast,
    onAddShare,
    onOpenShareSettings,
  }: {
    onToast: (msg: string) => void;
    /** 点那一大块「拖入文件或文件夹，点击添加共享项」：开文件选择框挑本机内容（F-20）。 */
    onAddShare: () => void;
    /** 打开某个共享项的「共享设置」弹窗（由 App 挂载 ModalDialog，避免被列表容器裁掉）。 */
    onOpenShareSettings: (shareId: string) => void;
  } = $props();

  interface TreeState { expanded: boolean; entries: TreeEntry[]; visible: number; loaded: boolean; loading: boolean; error: string | null; }
  let shareTreeStates = $state<Record<string, TreeState>>({});
  /** 本机树里的文件被删除后就地刷新：值变化时已加载的 TreeNode 各自重拉那一层。 */
  let refreshSignal = $state(0);
  // 尚未展开过的共享项用这个只读占位：模板里只能读状态，建条目必须发生在事件处理里，
  // 否则等于在渲染期写 $state（Svelte 5 抛 state_unsafe_mutation，整块列表渲染中断）。
  const EMPTY_TREE_STATE: TreeState = Object.freeze({ expanded: false, entries: [], visible: TREE_PAGE_SIZE, loaded: false, loading: false, error: null });

  onMount(() => {
    loadShares();
    getActualPort().then(setServerPort).catch(console.error);
    // 删除成功的那一下由 App 派事件（本机没有 WS 回传）：已展开的根层重拉，
    // 深层由 `refreshSignal` 驱动 TreeNode 各自重拉。
		const onDeleted = (e: Event) => {
			const d = (e as CustomEvent).detail as { kind?: string; shareId?: string } | undefined;
			if (d?.kind !== 'share' || !d.shareId) return;
			invalidateLocalTree(d.shareId);
			refreshSignal += 1;
			void reloadShareRoot(d.shareId);
		};
    // 「包含隐藏文件」切换后，已展开的根层与子目录都按新可见性重拉（隐藏项应立即出现/消失）。
		const onShareOptionsChanged = (e: Event) => {
			const d = (e as CustomEvent).detail as { shareId?: string } | undefined;
			if (!d?.shareId) return;
			invalidateLocalTree(d.shareId);
			refreshSignal += 1;
			void reloadShareRoot(d.shareId);
		};
		document.addEventListener('od:entry-deleted', onDeleted);
		document.addEventListener('od:share-options-changed', onShareOptionsChanged);
		return () => {
			document.removeEventListener('od:entry-deleted', onDeleted);
			document.removeEventListener('od:share-options-changed', onShareOptionsChanged);
			disposeReorder();
			for (const timer of rootPrefetchTimers.values()) clearTimeout(timer);
			rootPrefetchTimers.clear();
			for (const cancel of rootPrefetchCancels.values()) cancel();
			rootPrefetchCancels.clear();
			invalidateLocalTree();
		};
	});

  let shares = $derived(getShares());
  let connectedDevices = $derived(getDevices().filter(d => d.connected));
  let totalShares = $derived(shares.length);
  let hasActiveBroadcast = $derived(shares.some(s => s.broadcastEnabled && !shareUnavailable(s)));
  let noLiveBroadcast = $derived(hasActiveBroadcast && connectedDevices.length === 0);

  /* ── 共享项拖动排序（专用手柄，实时预排序） ─────────────────────────────
     整行已经有 `use:dragOut`（拖到资源管理器 / 拖出文件），排序不能抢整行手势：
     只有按住行尾的手柄才进入排序，行体其余位置照旧拖出。
     拖动期间被拖项浮成 fixed 卡片跟手，列表里留占位槽；指针越过其他行中线时
     立刻在组件内预排（不写 store、不调后端），其他行用 FLIP 平滑让位；松手才提交。
     激活时把指针捕获转交给列表 ul（行内容换成占位槽后手柄会被移除，ul 一直在）。 */
  interface GripDrag {
    id: string;
    pointerId: number;
    captureEl: HTMLElement;
    startX: number;
    startY: number;
    lastY: number;
    active: boolean;
  }
  interface ReorderGhost {
    id: string;
    left: number;
    top: number;
    width: number;
    height: number;
    offsetX: number;
    offsetY: number;
    phase: 'drag' | 'settle' | 'cancel';
  }
  const REORDER_REDUCED_MOTION =
    typeof matchMedia === 'function' && matchMedia('(prefers-reduced-motion: reduce)').matches;
  const REORDER_SHIFT_MS = 160;
  /** CSS 落位过渡 150ms；正常由 transitionend 收尾，这里是动画被跳过/节流时的兜底。 */
  const REORDER_SETTLE_MS = REORDER_REDUCED_MOTION ? 0 : 240;
  const REORDER_CANCEL_MS = REORDER_REDUCED_MOTION ? 0 : 120;

  let gripDrag: GripDrag | null = null;
  let reorderListEl = $state<HTMLUListElement | null>(null);
  let reorderDragId = $state<string | null>(null);
  let reorderPreviewIds = $state<string[] | null>(null);
  let reorderPlaceholderHeight = $state(0);
  let reorderGhost = $state<ReorderGhost | null>(null);
  let reorderRaf = 0;
  let reorderGhostTimer: ReturnType<typeof setTimeout> | null = null;
  /** 除被拖项外的固定相对顺序；预排只是把被拖项插回其中某个槽位。 */
  let reorderBaseIds: string[] = [];
  let reorderSlot = 0;
  const reorderAnims = new Map<string, Animation>();

  let previewShares = $derived.by(() => {
    if (!reorderPreviewIds) return shares;
    const byId = new Map(shares.map((s) => [s.id, s]));
    const out: ShareItem[] = [];
    for (const id of reorderPreviewIds) {
      const item = byId.get(id);
      if (!item) continue;
      out.push(item);
      byId.delete(id);
    }
    // 拖拽期间列表集合若有变化（别的入口新增/移除），新项补在末尾，别丢。
    for (const s of shares) if (byId.has(s.id)) out.push(s);
    return out;
  });
  let ghostShare = $derived(
    reorderGhost ? shares.find((s) => s.id === reorderGhost!.id) ?? null : null,
  );

  /* ── 本地搜索：顶层共享项立即过滤，同时异步递归各共享项目录（有界 / 可取消）。
     不改共享数据、广播状态与右键菜单；过滤激活时禁止排序拖拽，清空 / 收起后恢复原树。 ── */
  const search = createSectionSearch({ count: () => shares.length, shortcut: true });
  /** Ctrl+F / ⌘F 由 App 协调：展开并聚焦本机共享搜索；低于阈值返回 false 交给 App 回退。 */
  export async function openSearch(): Promise<boolean> {
    if (!search.canSearch) return false;
    await search.openSearch();
    return true;
  }
  const searchActive = $derived(search.query.trim() !== '');
  const filteredShares = $derived(
    filterBySearch(previewShares, search.query, (share) => joinSearchText([share.name, share.path])),
  );
  const localRoots = $derived.by((): SearchRoot[] =>
    shares
      .filter((share) => share.isDir && !shareUnavailable(share))
      .map((share) => ({
        id: share.id,
        label: share.name,
        dirPath: '',
        load: async (path: string): Promise<SearchDirEntry[]> => {
          const entries = await fetchTree(getServerPort(), share.id, path);
          return entries.map((entry) => {
            const rel = joinRelativePath(path, entry.name);
            return {
              name: entry.name,
              isDir: entry.isDir,
              size: entry.size,
              modified: entry.modified,
              dirPath: rel,
              absPath: shareAbsolutePath(share.path, rel),
            };
          });
        },
      })),
  );
  const recursive = createRecursiveSearch({
    query: () => search.query,
    roots: () => localRoots,
    concurrency: 3,
    maxEntries: 3000,
    maxDepth: 10,
    maxMatches: 500,
  });
  const topResults = $derived.by((): FileSearchResult[] =>
    !searchActive
      ? []
      : filteredShares.map((share) => {
          const unavailable = shareUnavailable(share);
          return {
            key: `share:${share.id}`,
            name: share.name,
            isDir: share.isDir,
            location: share.path,
            meta: unavailable
              ? shareUnavailableHint(share)
              : shareMeta(share.isDir, share.itemCount, share.size),
            kind: 'local',
            shareId: share.id,
            sharePath: share.path,
            relPath: '',
            absPath: share.path,
            size: share.size ?? 0,
            unavailable,
          };
        }),
  );
  const shareById = $derived(new Map(shares.map((share) => [share.id, share])));
  const nestedResults = $derived.by((): FileSearchResult[] =>
    recursive.hits.map((hit) => {
      const share = shareById.get(hit.rootId);
      return {
        key: hit.key,
        name: hit.name,
        isDir: hit.isDir,
        location: hit.displayPath,
        meta: hit.isDir ? t('文件夹') : formatFileSize(hit.size),
        kind: 'local',
        shareId: hit.rootId,
        sharePath: share?.path,
        relPath: hit.relPath,
        absPath: hit.absPath ?? (share ? shareAbsolutePath(share.path, hit.relPath) : undefined),
        size: hit.size,
      };
    }),
  );
  const results = $derived(mergeSearchResults(topResults, nestedResults));
  const shareCountStr = $derived(
    searchActive
      ? t('匹配 {matched} / {total} 项', {
          matched: recursive.matchLimitReached ? `${results.length}+` : results.length,
          total: shares.length,
        })
      : t('{n} 项', { n: totalShares }),
  );
  $effect(() => {
    if (searchActive && (gripDrag || reorderDragId)) finishGripDrag(false);
  });

  /** 点搜索结果：文件交给系统默认程序；文件夹在文件管理器里打开（与右键「打开」同一条路）。 */
  function activateResult(result: FileSearchResult): void {
    if (result.unavailable) {
      const share = result.shareId ? shares.find((s) => s.id === result.shareId) : null;
      if (share) onToast(shareUnavailableHint(share));
      return;
    }
    if (!result.shareId) return;
    document.dispatchEvent(new CustomEvent('od:open-local', {
      detail: {
        shareId: result.shareId,
        path: result.relPath ?? '',
        name: result.name,
        isDir: result.isDir,
      },
    }));
  }

  /** 元素在文档布局坐标里的顶部（只读 `offsetTop`，不受 FLIP 的 transform 影响）。 */
  function layoutOffsetTop(el: HTMLElement): number {
    let y = 0;
    let node: HTMLElement | null = el;
    while (node) {
      y += node.offsetTop;
      node = node.offsetParent as HTMLElement | null;
    }
    return y;
  }

  /** 列表 li 的边框盒布局顶边（视口坐标，忽略 FLIP transform）。 */
  function listItemLayoutTop(list: HTMLElement, li: HTMLElement): number {
    return list.getBoundingClientRect().top + (layoutOffsetTop(li) - layoutOffsetTop(list));
  }

  /** 某一共享项根行在视口里的布局顶边与行高（忽略正在跑的 FLIP transform）。 */
  function rowLayoutBox(list: HTMLElement, li: HTMLElement): { top: number; height: number } | null {
    const row = li.querySelector<HTMLElement>(':scope > .ua-share-row');
    if (!row) return null;
    const top = listItemLayoutTop(list, li) + li.clientTop + row.offsetTop;
    return { top, height: row.offsetHeight };
  }

  interface FlipSnapshot {
    /** 当前视觉顶边（可能正在跑旧动画的 transform）。 */
    visual: number;
    /** 当前布局顶边（忽略 transform）。 */
    layout: number;
  }

  /** 捕获列表里各共享项的视觉/布局顶边，用于 FLIP 起点并判断哪些项的布局真的变了。 */
  function captureListTops(list: HTMLElement): Map<string, FlipSnapshot> {
    const snaps = new Map<string, FlipSnapshot>();
    for (const li of list.querySelectorAll<HTMLElement>(':scope > .ua-share-item')) {
      const id = li.dataset.id;
      if (!id) continue;
      snaps.set(id, {
        visual: li.getBoundingClientRect().top,
        layout: listItemLayoutTop(list, li),
      });
    }
    return snaps;
  }

  /**
   * 把布局真的变了的列表项从更新前的视觉位置平滑滑到新布局位置。
   * 布局没变的项**不打断**它正在跑的旧动画（否则松手换回真行等零高度变化的瞬间
   * 会把正在收尾的动画取消重启，看起来就是整列轻微抖一下）。
   */
  function animateListToLayout(list: HTMLElement, from: Map<string, FlipSnapshot>) {
    if (REORDER_REDUCED_MOTION) return;
    for (const li of list.querySelectorAll<HTMLElement>(':scope > .ua-share-item')) {
      const id = li.dataset.id;
      if (!id) continue;
      const snap = from.get(id);
      if (!snap) continue;
      const layoutTop = listItemLayoutTop(list, li);
      if (Math.abs(layoutTop - snap.layout) < 0.5) continue;
      const old = reorderAnims.get(id);
      old?.cancel();
      if (old) reorderAnims.delete(id);
      const delta = snap.visual - layoutTop;
      if (Math.abs(delta) < 0.5) continue;
      const animation = li.animate(
        [{ transform: `translateY(${delta}px)` }, { transform: 'translateY(0)' }],
        { duration: REORDER_SHIFT_MS, easing: 'cubic-bezier(.2,.8,.2,1)' },
      );
      reorderAnims.set(id, animation);
      const done = () => {
        if (reorderAnims.get(id) === animation) reorderAnims.delete(id);
      };
      animation.addEventListener('finish', done);
      animation.addEventListener('cancel', done);
    }
  }

  /** 先量再改再动画：改 DOM 顺序/高度后让没动到的项平滑让位。 */
  function withListFlip(mutate: () => void) {
    const list = reorderListEl;
    if (!list || REORDER_REDUCED_MOTION) {
      mutate();
      return;
    }
    const from = captureListTops(list);
    flushSync(mutate);
    animateListToLayout(list, from);
  }

  function previewReorder(nextIds: string[]) {
    withListFlip(() => {
      reorderPreviewIds = nextIds;
    });
  }

  /** 越过邻行边缘多少像素就预排（小于行高的 25%）：比原先“越过整行中线”更跟手，也保留防抖带。 */
  const REORDER_TRIGGER_INSET_PX = 6;

  /**
   * 指针 Y → 插槽。
   * 占位槽上方的行：指针过了该行「底边往上 inset」就算排在它后面；
   * 占位槽下方的行：指针过了该行「顶边往下 inset」就算排在它前面。
   * 这样刚进入邻行一小段就换位，换位后同一条线落在反方向形成防抖带。
   */
  function updateReorderSlot(clientY: number) {
    const list = reorderListEl;
    const dragId = reorderDragId;
    if (!list || !dragId) return;
    let slot = 0;
    let afterDragged = false;
    for (const li of list.querySelectorAll<HTMLElement>(':scope > .ua-share-item')) {
      const id = li.dataset.id;
      if (!id) continue;
      if (id === dragId) {
        afterDragged = true;
        continue;
      }
      const box = rowLayoutBox(list, li);
      if (!box) continue;
      const inset = Math.min(REORDER_TRIGGER_INSET_PX, box.height * 0.25);
      const passed = afterDragged
        ? clientY > box.top + inset
        : clientY > box.top + box.height - inset;
      if (passed) slot += 1;
    }
    if (slot === reorderSlot) return;
    reorderSlot = slot;
    const at = Math.max(0, Math.min(slot, reorderBaseIds.length));
    previewReorder([
      ...reorderBaseIds.slice(0, at),
      dragId,
      ...reorderBaseIds.slice(at),
    ]);
  }

  /** 找到能滚动的祖先（桌面端是 `.ua-main`）：靠近上下边缘时靠它自动滚动。 */
  function findReorderScroller(el: HTMLElement): HTMLElement | null {
    let node = el.parentElement;
    while (node && node !== document.body && node !== document.documentElement) {
      const overflowY = getComputedStyle(node).overflowY;
      if ((overflowY === 'auto' || overflowY === 'scroll') && node.scrollHeight > node.clientHeight) {
        return node;
      }
      node = node.parentElement;
    }
    return null;
  }

  const REORDER_EDGE_PX = 44;
  const REORDER_MAX_STEP_PX = 12;

  function tickReorderAutoScroll() {
    reorderRaf = 0;
    const d = gripDrag;
    const list = reorderListEl;
    if (!d?.active || !list) return;
    const scroller = findReorderScroller(list);
    if (!scroller) return;
    const rect = scroller.getBoundingClientRect();
    const edge = Math.min(REORDER_EDGE_PX, rect.height / 3);
    let delta = 0;
    if (edge > 0 && d.lastY < rect.top + edge) {
      delta = -Math.ceil(((rect.top + edge - d.lastY) / edge) * REORDER_MAX_STEP_PX);
    } else if (edge > 0 && d.lastY > rect.bottom - edge) {
      delta = Math.ceil(((d.lastY - (rect.bottom - edge)) / edge) * REORDER_MAX_STEP_PX);
    }
    if (delta !== 0) {
      const before = scroller.scrollTop;
      scroller.scrollTop = before + delta;
      if (scroller.scrollTop !== before) updateReorderSlot(d.lastY);
    }
    reorderRaf = requestAnimationFrame(tickReorderAutoScroll);
  }

  function onReorderKeyDown(e: KeyboardEvent) {
    if (e.key !== 'Escape' || !gripDrag) return;
    e.preventDefault();
    e.stopPropagation();
    finishGripDrag(false);
  }

  function clearReorderGhostTimer() {
    if (reorderGhostTimer) {
      clearTimeout(reorderGhostTimer);
      reorderGhostTimer = null;
    }
  }

  /** 松手：卡片滑回占位槽并「收平」成真行外观；落位那一帧才换真行，动画结束前不换。 */
  function playGhostSettle(target: { left: number; top: number }) {
    const g = reorderGhost;
    if (!g) return;
    clearReorderGhostTimer();
    reorderGhost = { ...g, left: target.left, top: target.top, phase: 'settle' };
    reorderGhostTimer = setTimeout(finishGhostSettle, REORDER_SETTLE_MS);
  }

  function finishGhostSettle() {
    if (reorderGhost?.phase !== 'settle') return;
    clearReorderGhostTimer();
    // 同一帧撤浮层 + 占位槽换回真行（展开态恢复时其余行用 FLIP 让位）。
    withListFlip(() => {
      reorderGhost = null;
      reorderDragId = null;
      reorderPreviewIds = null;
      reorderPlaceholderHeight = 0;
      reorderBaseIds = [];
      reorderSlot = 0;
    });
  }

  function onGhostTransitionEnd(e: TransitionEvent) {
    if (e.target !== e.currentTarget) return;
    if (e.propertyName === 'transform' && reorderGhost?.phase === 'settle') {
      finishGhostSettle();
    }
  }

  /** 取消：卡片原地淡出；列表立即用 FLIP 排回原顺序。 */
  function playGhostCancel() {
    const g = reorderGhost;
    if (!g) return;
    clearReorderGhostTimer();
    reorderGhost = { ...g, phase: 'cancel' };
    reorderGhostTimer = setTimeout(() => {
      reorderGhostTimer = null;
      reorderGhost = null;
    }, REORDER_CANCEL_MS);
  }

  /** 清掉一次拖拽手势本身（指针捕获、自动滚动、监听），不碰列表预览与浮层。 */
  function resetGripDrag() {
    const d = gripDrag;
    gripDrag = null;
    if (reorderRaf) {
      cancelAnimationFrame(reorderRaf);
      reorderRaf = 0;
    }
    window.removeEventListener('keydown', onReorderKeyDown, true);
    document.body.classList.remove('od-share-reordering');
    if (d && d.captureEl.hasPointerCapture?.(d.pointerId)) {
      try {
        d.captureEl.releasePointerCapture(d.pointerId);
      } catch {
        /* 指针已经结束：无所谓 */
      }
    }
  }

  function disposeReorder() {
    resetGripDrag();
    clearReorderGhostTimer();
    reorderGhost = null;
    for (const anim of reorderAnims.values()) anim.cancel();
    reorderAnims.clear();
    reorderDragId = null;
    reorderPreviewIds = null;
    reorderPlaceholderHeight = 0;
    reorderBaseIds = [];
    reorderSlot = 0;
  }

  /** 激活拖拽：量原行 → 换成占位槽 + 浮起卡片 → 其余项因收起树而位移时 FLIP 让位。 */
  function activateReorder(e: PointerEvent, d: GripDrag) {
    const list = reorderListEl;
    if (!list) return;
    const current = getShares();
    const index = current.findIndex((s) => s.id === d.id);
    if (index < 0) return;
    const li = Array.from(list.querySelectorAll<HTMLElement>(':scope > .ua-share-item'))
      .find((el) => el.dataset.id === d.id);
    const row = li?.querySelector<HTMLElement>(':scope > .ua-share-row');
    if (!li || !row) return;
    const rowRect = row.getBoundingClientRect();
    // 指针捕获从手柄转交给列表：占位槽会把行内容换掉，但 ul 一直在。
    // 先把 captureEl 改成 list 再转交：转交时手柄那条 lostpointercapture 不会被误判成取消手势。
    const previousCapture = d.captureEl;
    d.captureEl = list;
    try {
      list.setPointerCapture(d.pointerId);
    } catch {
      d.captureEl = previousCapture;
      /* 合成事件/指针已结束：冒泡也能收完这一趟 */
    }
    clearReorderGhostTimer();
    d.active = true;
    document.body.classList.add('od-share-reordering');
    withListFlip(() => {
      reorderBaseIds = current.map((s) => s.id).filter((id) => id !== d.id);
      reorderSlot = index;
      reorderPlaceholderHeight = rowRect.height;
      reorderDragId = d.id;
      reorderPreviewIds = current.map((s) => s.id);
      reorderGhost = {
        id: d.id,
        left: rowRect.left,
        top: rowRect.top,
        width: rowRect.width,
        height: rowRect.height,
        offsetX: e.clientX - rowRect.left,
        offsetY: e.clientY - rowRect.top,
        phase: 'drag',
      };
    });
  }

  function beginGripDrag(e: PointerEvent, share: ShareItem) {
    // 落位动画（170ms）还没结束时不开下一趟：避免占位槽/浮层被半路覆盖。
    if (searchActive || e.button !== 0 || totalShares < 2 || gripDrag || reorderDragId) return;
    e.preventDefault();
    e.stopPropagation();
    const handle = e.currentTarget as HTMLElement;
    handle.setPointerCapture(e.pointerId);
    gripDrag = {
      id: share.id,
      pointerId: e.pointerId,
      captureEl: handle,
      startX: e.clientX,
      startY: e.clientY,
      lastY: e.clientY,
      active: false,
    };
    window.addEventListener('keydown', onReorderKeyDown, true);
  }

  function moveGripDrag(e: PointerEvent) {
    const d = gripDrag;
    if (!d || e.pointerId !== d.pointerId) return;
    d.lastY = e.clientY;
    if (!d.active) {
      const dx = e.clientX - d.startX;
      const dy = e.clientY - d.startY;
      if (dx * dx + dy * dy < 16) return;
      activateReorder(e, d);
      if (d.active) updateReorderSlot(e.clientY);
      if (d.active && !reorderRaf) reorderRaf = requestAnimationFrame(tickReorderAutoScroll);
      return;
    }
    const g = reorderGhost;
    if (g) {
      reorderGhost = {
        ...g,
        left: e.clientX - g.offsetX,
        top: e.clientY - g.offsetY,
      };
    }
    updateReorderSlot(e.clientY);
  }

  /** 占位槽当前（或最终布局）的左上角：浮起卡片松手后落回这里。忽略正在跑的 FLIP。 */
  function placeholderTarget(dragId: string): { left: number; top: number } | null {
    const list = reorderListEl;
    if (!list) return null;
    const li = Array.from(list.querySelectorAll<HTMLElement>(':scope > .ua-share-item'))
      .find((el) => el.dataset.id === dragId);
    if (!li) return null;
    const rect = list.getBoundingClientRect();
    return {
      left: rect.left + list.clientLeft,
      // 真行在 li 的边框内侧（非首项有 1px 顶边分隔线）：落点要加上 li 的上边框，
      // 否则浮层落位比真行高 1px，换真行时整列会抖一下。
      top: listItemLayoutTop(list, li) + li.clientTop,
    };
  }

  function endGripDrag(e: PointerEvent, commit: boolean) {
    const d = gripDrag;
    if (!d || e.pointerId !== d.pointerId) return;
    finishGripDrag(commit);
  }

  /** 指针捕获转移到列表时，手柄那条 lostpointercapture 会冒泡上来；只认当前持捕获的元素。 */
  function onListLostCapture(e: PointerEvent) {
    const d = gripDrag;
    if (!d || e.pointerId !== d.pointerId) return;
    if (e.target instanceof Node && e.target !== d.captureEl) return;
    finishGripDrag(false);
  }

  function finishGripDrag(commit: boolean) {
    const d = gripDrag;
    if (!d) return;
    const active = d.active;
    const dragId = reorderDragId;
    const finalIds = reorderPreviewIds ? [...reorderPreviewIds] : null;
    const target = active && dragId ? placeholderTarget(dragId) : null;
    resetGripDrag();
    if (!active || !dragId || !finalIds) {
      withListFlip(() => {
        reorderDragId = null;
        reorderPreviewIds = null;
        reorderPlaceholderHeight = 0;
        reorderBaseIds = [];
        reorderSlot = 0;
      });
      return;
    }
    if (commit && target) {
      const currentIds = getShares().map((s) => s.id);
      const changed = finalIds.length === currentIds.length
        && finalIds.some((id, i) => id !== currentIds[i]);
      if (changed) {
        // 立即乐观提交；DOM 此时仍由 previewIds 撑着（顺序与提交结果一致），
        // 等浮层落回占位槽后再在同一帧换成真行，避免出现两行叠影或闪跳。
        reorderShares(finalIds).catch((e: unknown) => {
          onToast(t('操作失败：{error}', { error: String(e) }));
        });
      }
      playGhostSettle(target);
    } else {
      withListFlip(() => {
        reorderDragId = null;
        reorderPreviewIds = null;
        reorderPlaceholderHeight = 0;
        reorderBaseIds = [];
        reorderSlot = 0;
      });
      playGhostCancel();
    }
  }

  function treeState(shareId: string): TreeState {
    return shareTreeStates[shareId] ?? EMPTY_TREE_STATE;
  }

  function ensureTreeState(shareId: string): TreeState {
    if (!shareTreeStates[shareId]) {
      shareTreeStates = { ...shareTreeStates, [shareId]: { ...EMPTY_TREE_STATE, entries: [] } };
    }
    return shareTreeStates[shareId];
  }

  /** 拉共享项根那一层；失败时保留错误边界（界面只显示「读取目录失败 + 重试」）。 */
	async function loadTreeRoot(shareId: string) {
		const st = ensureTreeState(shareId);
		if (st.loading) return;
		st.loading = true;
		st.error = null;
		try {
			st.entries = await loadTree(
				localTreeKey(shareId, ''),
				() => fetchTree(getServerPort(), shareId, ''),
			);
			st.visible = TREE_PAGE_SIZE;
			st.loaded = true;
		} catch (e: any) {
			st.error = e?.message ?? t('加载失败');
		} finally {
			st.loading = false;
		}
	}

  async function toggleTree(shareId: string) {
    const st = ensureTreeState(shareId);
    if (!st.loaded && !st.loading) await loadTreeRoot(shareId);
    st.expanded = !st.expanded;
  }

  /** 删除文件后重拉共享项根那一层（展开状态与已加载标记保持不变）。 */
	async function reloadShareRoot(shareId: string) {
		if (!treeState(shareId).loaded) return;
		try {
			const entries = await loadTree(
				localTreeKey(shareId, ''),
				() => fetchTree(getServerPort(), shareId, ''),
				{ force: true },
			);
      shareTreeStates = {
        ...shareTreeStates,
        [shareId]: { ...treeState(shareId), entries, error: null },
      };
    } catch (e: any) {
      shareTreeStates = {
        ...shareTreeStates,
        [shareId]: { ...treeState(shareId), error: e?.message ?? t('加载失败') },
      };
    }
  }

  async function showMoreRoot(e: MouseEvent, shareId: string) {
    const button = e.currentTarget as HTMLButtonElement;
    const scope = button.closest('.tree-inner');
    const hadFocus = document.activeElement === button;
    const st = treeState(shareId);
    const start = st.visible;
    const next = Math.min(st.entries.length, start + TREE_PAGE_SIZE);
    shareTreeStates = { ...shareTreeStates, [shareId]: { ...st, visible: next } };
    if (!hadFocus || !scope) return;
    await tick();
    const rows = scope.querySelectorAll<HTMLElement>('[data-roving-level="1"]');
    rows[start]?.focus();
  }

  /** 打开/展开共享项根行：目录展开或收起；文件交给系统默认程序。 */
  function activateShare(share: ShareItem) {
    if (shareUnavailable(share)) {
      onToast(shareUnavailableHint(share));
      return;
    }
    if (share.isDir) {
      void toggleTree(share.id);
      return;
    }
    document.dispatchEvent(new CustomEvent('od:open-local', {
      detail: { shareId: share.id, path: '', name: share.name, isDir: false },
    }));
  }

  /** 双击共享项根这一行：目录 = 展开/收起；文件 = 直接用系统默认程序打开（与设备页一致）。 */
  function shareDblClick(e: MouseEvent, share: ShareItem) {
    // 行里的展开箭头/开关自己双击有含义，别把它们当成“打开这一行”。
    const target = e.target as HTMLElement | null;
    if (target?.closest('.ua-rowchev, label, input, .ua-share-actions, .ua-share-grip')) return;
    e.preventDefault();
    e.stopPropagation();
    activateShare(share);
  }

  /** 键盘激活整行按钮（`detail === 0`）：鼠标单击仍留给双击手势。 */
  function shareOpenClick(e: MouseEvent, share: ShareItem) {
    if (!isKeyboardClick(e)) return;
    e.preventDefault();
    e.stopPropagation();
    activateShare(share);
  }

  async function handleBroadcastToggle(
    shareId: string,
    checked: boolean,
    input: HTMLInputElement,
  ) {
    try {
      await toggleBroadcast(shareId, checked);
      const updated = getShares().find((s) => s.id === shareId);
      const recipients = updated
        ? shareBroadcastRecipients(updated, getDevices()).map(deviceShortName)
        : [];
      onToast(checked
        ? (recipients.length > 0
          ? t('已开启广播 · 自动广播至 {names}', { names: recipients.join(t('、')) })
          : updated && isShareScoped(updated) && connectedDevices.length > 0
            ? t('已开启广播 · 范围内没有处于长连接的设备')
            : t('已开启广播 · 暂无长连接设备，请在设备列表建立连接'))
        : t('已停止广播该共享项'));
    } catch (e) {
      // `checked` 是单向属性：后端失败时 Svelte 不会自己把 DOM 拨回去，必须手动复位。
      input.checked = !checked;
      onToast(t('操作失败：{error}', { error: String(e) }));
    }
  }

	/** 根目录行 hover/聚焦预取：与子目录同一套 120ms 意图延迟与缓存。 */
	const ROOT_PREFETCH_DELAY_MS = 120;
	const rootPrefetchTimers = new Map<string, ReturnType<typeof setTimeout>>();
	const rootPrefetchCancels = new Map<string, () => void>();

	function prefetchRoot(share: ShareItem) {
		if (!share.isDir || shareUnavailable(share) || treeState(share.id).loaded) return;
		if (rootPrefetchTimers.has(share.id)) return;
		const timer = setTimeout(() => {
			rootPrefetchTimers.delete(share.id);
			if (treeState(share.id).loaded) return;
			rootPrefetchCancels.set(
				share.id,
				prefetchTree(
					localTreeKey(share.id, ''),
					() => fetchTree(getServerPort(), share.id, ''),
				),
			);
		}, ROOT_PREFETCH_DELAY_MS);
		rootPrefetchTimers.set(share.id, timer);
	}

	function cancelRootPrefetch(shareId: string) {
		const timer = rootPrefetchTimers.get(shareId);
		if (timer !== undefined) {
			clearTimeout(timer);
			rootPrefetchTimers.delete(shareId);
		}
		rootPrefetchCancels.get(shareId)?.();
		rootPrefetchCancels.delete(shareId);
	}

	function openCtx(e: MouseEvent, el: HTMLElement, share: ShareItem) {
    e.preventDefault();
    e.stopPropagation();
    const item = el.closest('.share-item') as HTMLElement | null;
    document.dispatchEvent(new CustomEvent('od:ctx', {
      detail: { x: e.clientX, y: e.clientY, el: item, kind: 'share', shareId: share.id, name: share.name, isDir: share.isDir, size: share.size ?? 0 }
    }));
  }

  const ICON_CHEVRON = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="m9 6 6 6-6 6"/></svg>';
</script>

<div class="ua-page ua-local">
  <section class="ua-section">
    <button class="ua-btn ua-btn-primary ua-btn-block ua-add-share" type="button" onclick={onAddShare}>
      <Icon name="plus" />
      {t('添加共享项')}
    </button>
  </section>

  <section class="ua-section">
    <header class="ua-section-head">
      <span class="ua-title-group">
        <span class="ua-title-text">{t('本机共享')}</span>
        {#if search.canSearch}
          <SectionSearchButton {search} label={t('搜索本机共享')} controls="localShareSearchRow" keyshortcuts="Control+F /" />
        {/if}
      </span>
      <span class="ua-head-actions">
        <span class="num">{shareCountStr}</span>
        {#if noLiveBroadcast}
          <span class="ua-section-note" title={t('暂无长连接设备，请在设备列表建立连接')}>{t('暂无长连接设备，请在设备列表建立连接')}</span>
        {/if}
      </span>
      <SectionSearchRow
        {search}
        id="localShareSearchRow"
        placeholder={t('搜索名称 / 路径')}
        label={t('搜索本机共享')}
      />
    </header>

    {#if totalShares === 0}
      <div class="ua-card">
        <EmptyState
          icon="folder"
          framed={false}
          title={t('还没有共享项')}
          sub={t('拖入文件或文件夹到悬浮球即可添加共享项，并可选择广播至长连接设备。')}
        />
      </div>
    {:else}
      <ul
        class="ua-card ua-list ua-share-list"
        use:roving={{ mode: 'tree' }}
        hidden={searchActive}
        bind:this={reorderListEl}
        onpointermove={moveGripDrag}
        onpointerup={(e) => endGripDrag(e, true)}
        onpointercancel={(e) => endGripDrag(e, false)}
        onlostpointercapture={onListLostCapture}
      >
        {#each previewShares as share (share.id)}
          {@const dragging = reorderDragId === share.id}
          {@const dir = share.isDir}
          {@const unavailable = shareUnavailable(share)}
          {@const unavailableHint = unavailable ? shareUnavailableHint(share) : ''}
          {@const rootTime = formatTreeTime(share.modified)}
          {@const ts = treeState(share.id)}
          <li
            class="share-item ua-share-item"
            class:folder={!dragging && dir}
            class:open={!dragging && ts.expanded}
            class:is-unavailable={!dragging && unavailable}
            class:is-placeholder={dragging}
            data-id={share.id}
            oncontextmenu={(e) => {
              if (reorderDragId) {
                e.preventDefault();
                return;
              }
              openCtx(e, e.currentTarget, share);
            }}
          >
            {#if dragging}
              <!-- 高度只给内层：li 自身按实际位置带上 1px 顶边分隔线，总高与真行完全一致。 -->
              <div class="ua-share-placeholder" style={`height:${reorderPlaceholderHeight}px`} aria-hidden="true"></div>
            {:else}
            <!-- svelte-ignore a11y_no_static_element_interactions -->
            <div
              class="ua-share-row"
              title={unavailable
                ? `${unavailableHint} · ${share.path}`
                : dir ? t('双击展开「{name}」', { name: share.name }) : t('双击打开「{name}」', { name: share.name })}
               ondblclick={(e) => shareDblClick(e, share)}
               onpointerenter={(e) => { if (e.pointerType === 'mouse') prefetchRoot(share); }}
               onpointerleave={() => cancelRootPrefetch(share.id)}
               use:dragOut={{ source: { shareId: share.id, path: '', name: share.name, isDir: dir }, onMessage: onToast }}
             >
              {#if dir && !unavailable}
                <!-- svelte-ignore a11y_click_events_have_key_events a11y_no_static_element_interactions -->
                <span class="ua-rowchev" class:open={ts.expanded} aria-hidden="true" onclick={(e) => { e.stopPropagation(); void toggleTree(share.id); }}>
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
                 aria-expanded={dir && !unavailable ? ts.expanded : undefined}
                 onfocus={() => prefetchRoot(share)}
                 onblur={() => cancelRootPrefetch(share.id)}
                 onclick={(e) => shareOpenClick(e, share)}
               >
                <span class="ua-filetile material" class:folder={dir} class:is-unavailable={unavailable}>
                  {#if unavailable}<Icon name="warning" />{:else}<FileIcon name={share.name} isDir={dir} size={20} />{/if}
                </span>
                <span class="ua-rowmain">
                  <span class="ua-rowtitle">
                    <span class="ua-rowtitle-text">{share.name}</span>
                    {#if shareReadOnly(share)}<span class="ro-tag">{t('只读')}</span>{/if}
                  </span>
                  <span class="ua-rowsub" class:num={!unavailable}>
                    {unavailable ? unavailableHint : share.path}{#if !unavailable && rootTime}{' · '}{#if rootTime.isDate}<span class="t-date">{rootTime.text}</span>{:else}{rootTime.text}{/if}{/if}
                  </span>
                </span>
              </button>
              <span class="ua-share-actions">
                {#if isShareScoped(share)}
                  {@const scopedCount = share.peerAccess?.length ?? 0}
                  <button
                    class="scope-pill"
                    class:is-empty={scopedCount === 0}
                    class:is-off={!share.broadcastEnabled}
                    type="button"
                    title={scopedCount > 0
                      ? t('仅共享给 {n} 台设备 · 点击打开共享设置', { n: scopedCount })
                      : t('未选择设备 · 点击打开共享设置')}
                    aria-label={t('打开共享设置：{name}', { name: share.name })}
                    onclick={(e) => {
                      e.stopPropagation();
                      onOpenShareSettings(share.id);
                    }}
                  >
                    {shareScopePillLabel(share)}
                  </button>
                {/if}
                <label class="switch" title={unavailable ? unavailableHint : t('向设备广播')}>
                  <input
                    type="checkbox"
                    tabindex="-1"
                    checked={share.broadcastEnabled}
                    disabled={unavailable}
                    aria-label={t('广播')}
                    onchange={(e) => void handleBroadcastToggle(
                      share.id,
                      (e.currentTarget as HTMLInputElement).checked,
                      e.currentTarget as HTMLInputElement,
                    )}
                  />
                  <span class="track"></span>
                </label>
              </span>
              {#if totalShares > 1 && !searchActive}
                <!-- 专用排序手柄：行体拖动仍是拖出到系统，只有按住这里才是上下排序；放在行尾。 -->
                <button
                  class="ua-share-grip"
                  type="button"
                  tabindex="-1"
                  aria-label={t('拖动排序')}
                  title={t('拖动排序')}
                  onpointerdown={(e) => beginGripDrag(e, share)}
                >
                  <svg viewBox="0 0 16 16" aria-hidden="true">
                    <circle cx="5.5" cy="4" r="1.2" />
                    <circle cx="10.5" cy="4" r="1.2" />
                    <circle cx="5.5" cy="8" r="1.2" />
                    <circle cx="10.5" cy="8" r="1.2" />
                    <circle cx="5.5" cy="12" r="1.2" />
                    <circle cx="10.5" cy="12" r="1.2" />
                  </svg>
                </button>
              {/if}
            </div>

            {#if dir && !unavailable}
              <div class="tree" class:open={ts.expanded} aria-hidden={!ts.expanded}>
                <div class="tree-inner">
                  {#if ts.loading}
                    <div class="node"><span class="n-name" style="color:var(--muted)">{t('加载中…')}</span></div>
                  {:else if ts.error}
                    <div class="node tree-err">
                      <span class="n-name">{t('读取目录失败')}</span>
                     <button class="btn btn-ghost btn-sm" type="button" onclick={() => void loadTreeRoot(share.id)}>{t('重试')}</button>
                    </div>
                  {:else if ts.expanded && ts.entries.length === 0}
                    <div class="node"><span class="n-name" style="color:var(--muted)">{t('空目录')}</span></div>
                  {:else if ts.expanded}
                    {#each ts.entries.slice(0, ts.visible) as entry (entry.name)}
                      <TreeNode shareId={share.id} {entry} level={1} {refreshSignal} />
                    {/each}
                    {#if ts.entries.length > ts.visible}
                      <div class="node tree-more" style="--tree-depth: 1">
                        <button
                          class="btn btn-ghost btn-sm tree-more-btn"
                          type="button"
                          tabindex="-1"
                          data-roving-row
                          data-roving-level="1"
                          use:autoMore
                          onclick={(e) => void showMoreRoot(e, share.id)}
                        >
                          {t('显示更多（还有 {n} 项）', { n: ts.entries.length - ts.visible })}
                        </button>
                      </div>
                    {/if}
                  {/if}
                </div>
              </div>
            {/if}
            {/if}
          </li>
        {/each}
      </ul>
      {#if searchActive}
        <FileSearchList
          variant="local"
          query={search.query}
          {results}
          searching={recursive.searching}
          entryLimitReached={recursive.entryLimitReached}
          matchLimitReached={recursive.matchLimitReached}
          onActivate={activateResult}
        >
          {#snippet empty()}
            <div class="ua-card">
              <EmptyState
                icon="folder"
                framed={false}
                title={t('没有匹配「{query}」的共享项', { query: search.query.trim() })}
                sub={t('搜索本机共享的名称、路径与子目录（{n} 项都没命中）。', { n: totalShares })}
              >
                {#snippet children()}
                  <button class="btn btn-secondary btn-sm" type="button" onclick={() => search.clearKeepFocus()}>{t('清除搜索')}</button>
                {/snippet}
              </EmptyState>
            </div>
          {/snippet}
        </FileSearchList>
      {/if}
    {/if}
  </section>

  {#if reorderGhost && ghostShare}
    {@const g = reorderGhost}
    {@const gs = ghostShare}
    {@const gDir = gs.isDir}
    {@const gUnavailable = shareUnavailable(gs)}
    {@const gTs = treeState(gs.id)}
    <!-- 浮起卡片复用真行的结构与内边距，落地时和真行逐像素对齐，换行不闪。 -->
    <div
      class="ua-share-row ua-share-ghost"
      class:is-settling={g.phase === 'settle'}
      class:is-cancelling={g.phase === 'cancel'}
      style={`width:${g.width}px;height:${g.height}px;transform:translate3d(${g.left}px,${g.top}px,0) scale(${g.phase === 'drag' ? 1.02 : g.phase === 'cancel' ? 0.97 : 1});`}
      aria-hidden="true"
      ontransitionend={onGhostTransitionEnd}
    >
      {#if gDir && !gUnavailable}
        <span class="ua-rowchev" class:open={gTs.expanded} aria-hidden="true"><Icon name="chev" /></span>
      {/if}
      <span class="row-open">
        <span class="ua-filetile material" class:folder={gDir} class:is-unavailable={gUnavailable}>
          {#if gUnavailable}<Icon name="warning" />{:else}<FileIcon name={gs.name} isDir={gDir} size={20} />{/if}
        </span>
        <span class="ua-rowmain">
          <span class="ua-rowtitle">
            <span class="ua-rowtitle-text">{gs.name}</span>
            {#if shareReadOnly(gs)}<span class="ro-tag">{t('只读')}</span>{/if}
          </span>
          <span class="ua-rowsub" class:num={!gUnavailable}>{gUnavailable ? shareUnavailableHint(gs) : gs.path}</span>
        </span>
      </span>
      <span class="ua-share-actions">
        {#if isShareScoped(gs)}
          {@const gScopedCount = gs.peerAccess?.length ?? 0}
          <span class="scope-pill" class:is-empty={gScopedCount === 0} class:is-off={!gs.broadcastEnabled}>
            {shareScopePillLabel(gs)}
          </span>
        {/if}
        <span class="switch">
          <input
            type="checkbox"
            tabindex="-1"
            checked={gs.broadcastEnabled}
            disabled={gUnavailable}
            aria-hidden="true"
          />
          <span class="track"></span>
        </span>
      </span>
      {#if totalShares > 1 && !searchActive}
        <span class="ua-share-grip">
          <svg viewBox="0 0 16 16" aria-hidden="true">
            <circle cx="5.5" cy="4" r="1.2" />
            <circle cx="10.5" cy="4" r="1.2" />
            <circle cx="5.5" cy="8" r="1.2" />
            <circle cx="10.5" cy="8" r="1.2" />
            <circle cx="5.5" cy="12" r="1.2" />
            <circle cx="10.5" cy="12" r="1.2" />
          </svg>
        </span>
      {/if}
    </div>
  {/if}
</div>
