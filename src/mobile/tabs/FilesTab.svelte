<script lang="ts">
  import { onMount } from "svelte";
  import { flip } from "svelte/animate";
  import Icon from "$lib/components/Icon.svelte";
  import EmptyState from "$lib/components/EmptyState.svelte";
  import FileTile from "../components/FileTile.svelte";
  import InboxEntryRow from "../components/InboxEntryRow.svelte";
  import LocalTreeNode from "../components/LocalTreeNode.svelte";
  import BrowseTreeNode from "../components/BrowseTreeNode.svelte";
  import TreeCollapse from "$lib/components/TreeCollapse.svelte";
  import SectionSearchButton from "$lib/components/SectionSearchButton.svelte";
  import SectionSearchRow from "$lib/components/SectionSearchRow.svelte";
  import FileSearchList from "$lib/components/FileSearchList.svelte";
  import { joinSearchText } from "$lib/search";
  import { createSectionSearch, filterBySearch } from "$lib/sectionSearch.svelte";
  import { createRecursiveSearch } from "$lib/recursiveSearch.svelte";
  import {
    inboxRelativePath,
    joinRelativePath,
    mergeSearchResults,
    shareAbsolutePath,
    type FileSearchResult,
    type SearchDirEntry,
    type SearchRoot,
  } from "$lib/fileSearch";

  import * as store from "../store.svelte";
  import * as api from "$lib/api";
  import * as chat from "$lib/stores/chat.svelte";
  import * as devices from "$lib/stores/devices.svelte";
  import * as sharesStore from "$lib/stores/shares.svelte";
  import * as settingsStore from "$lib/stores/settings.svelte";
  import { createLongPress } from "../longPress";
  import { handleNameTipClick } from "../nameTip.svelte";
  import { fetchLocalTree, openLocalShareEntry } from "../shareTree";
	import { loadTree, localTreeKey, invalidateLocalTree } from "$lib/treeCache";
  import { TREE_PAGE_SIZE, autoMore } from "$lib/treePage";
   import { tablist } from "$lib/roving";
  import { t } from "$lib/i18n.svelte";
  import type { BrowseDownload, FilesSeg } from "../store.svelte";
  import { formatFileSize, formatTreeTime, receivedFileMeta, shareUnavailable, shareUnavailableHint, shareWriteAllowed } from "$lib/types";
  import { isShareScoped, shareBroadcastRecipients, shareReadOnly, shareScopePillLabel } from "$lib/shareAccess";
  import type { PeerDevice, PeerShareItem, ShareItem, TreeEntry } from "$lib/types";

  const seg = $derived(store.currentSeg());
  const inbox = $derived(store.getInbox());
  /** 与桌面端收件空态/错误态同一句「下载目录：{dir}」；没拉到设置时留空。 */
  const inboxDir = $derived(settingsStore.getSettings()?.downloadDir ?? "");
  /** 收件段搜索：顶层已接收项立即过滤 + 异步递归各收件目录（待接收 / 进行中两段不受影响）。 */
  const inboxSearch = createSectionSearch({ count: () => inbox.length });
  const inboxSearchActive = $derived(inboxSearch.query.trim() !== "");
  const filteredInbox = $derived(
    filterBySearch(inbox, inboxSearch.query, (f) => joinSearchText([f.name, f.path])),
  );
  const inboxRoots = $derived.by((): SearchRoot[] =>
    inbox
      .filter((entry) => entry.isDir)
      .map((entry) => ({
        id: entry.path,
        label: inboxRelativePath(inboxDir, entry),
        dirPath: entry.path,
        load: async (path: string): Promise<SearchDirEntry[]> => {
          const children = await api.listInboxChildren(path);
          return children.map((child) => ({
            name: child.name,
            isDir: child.isDir,
            size: child.size,
            modified: child.modified,
            dirPath: child.path,
            absPath: child.path,
            key: child.path,
          }));
        },
      })),
  );
  const inboxRecursive = createRecursiveSearch({
    query: () => inboxSearch.query,
    active: () => seg === "inbox",
    roots: () => inboxRoots,
    concurrency: 3,
    maxEntries: 3000,
    maxDepth: 10,
    maxMatches: 500,
  });
  const inboxTopResults = $derived.by((): FileSearchResult[] =>
    !inboxSearchActive
      ? []
      : filteredInbox.map((entry) => ({
          key: entry.path,
          name: entry.name,
          isDir: entry.isDir,
          location: inboxRelativePath(inboxDir, entry),
          meta: receivedFileMeta("", entry.isDir, entry.size, entry.modified),
          kind: "inbox",
          absPath: entry.path,
          thumbPath: entry.path,
          thumbVersion: `${entry.size}:${entry.modified}`,
        })),
  );
  const inboxNestedResults = $derived.by((): FileSearchResult[] =>
    inboxRecursive.hits.map((hit) => ({
      key: hit.key,
      name: hit.name,
      isDir: hit.isDir,
      location: hit.displayPath,
      meta: receivedFileMeta(
        "",
        hit.isDir,
        hit.size,
        typeof hit.modified === "number" ? hit.modified : undefined,
      ),
      kind: "inbox",
      absPath: hit.absPath,
      thumbPath: hit.isDir ? undefined : hit.absPath,
      thumbVersion: `${hit.size}:${hit.modified ?? ""}`,
    })),
  );
  const inboxResults = $derived(mergeSearchResults(inboxTopResults, inboxNestedResults));
  const inboxCountLabel = $derived(
    inboxSearchActive
      ? t("匹配 {matched} / {total} 个", {
          matched: inboxRecursive.matchLimitReached ? `${inboxResults.length}+` : inboxResults.length,
          total: inbox.length,
        })
      : t("{n} 个", { n: inbox.length }),
  );

  async function activateInboxResult(result: FileSearchResult): Promise<void> {
    if (!result.absPath) return;
    try {
      await api.openPath(result.absPath);
    } catch (e) {
      store.failed(t("打开"), e);
    }
  }
  const invites = $derived(store.pendingInvites());
  const transfers = $derived(store.activeTransfers());
  const activeDownloads = $derived(store.activeBrowseDownloads());
  /** 与底部「文件」页签共用同一个未处理数：待接收 + 进行中（推送与浏览下载）。 */
  const inboxOpenCount = $derived(store.fileOpenCount());
  /** 「传输」页签数的是**两路**：会话里的推送 + 浏览里正在下的对端文件。 */
  const transferCount = $derived(transfers.length + activeDownloads.length);
  const inboxState = $derived(store.inboxState());

  /**
   * 把「下载目录：{dir}」拆成可按路径分隔符换行的片段。
   * 否则整条没有空格的路径会被当成一个词：先把「下载目录：」从中间拆开，再把后半段顶出盒子裁掉。
   */
  function downloadDirParts(dir: string): string[] {
    const full = t("下载目录：{dir}", { dir });
    const cut = dir ? full.lastIndexOf(dir) : -1;
    const prefix = cut >= 0 ? full.slice(0, cut) : "";
    const path = cut >= 0 ? dir : full;
    const parts: string[] = [];
    let start = 0;
    for (let i = 0; i < path.length; i += 1) {
      if (path[i] === "/" || path[i] === "\\") {
        parts.push(path.slice(start, i + 1));
        start = i + 1;
      }
    }
    if (start < path.length) parts.push(path.slice(start));
    if (!parts.length) return [full];
    parts[0] = prefix + parts[0];
    return parts;
  }

  /** 本机共享项：与桌面端 `LocalTab` 共用同一个 store / 同一批命令，只是换一套移动端布局。 */
  const localShares = $derived(sharesStore.getShares());
  const localLoading = $derived(sharesStore.isSharesLoading());
  const localError = $derived(sharesStore.getSharesError());
  const shareAccess = $derived(store.getShareAccess());
  const browseDevices = $derived(devices.getDevices().filter((d) => d.connected));
  const connectedDevices = $derived(devices.getDevices().filter((d) => d.connected));
  const hasActiveBroadcast = $derived(localShares.some((s) => s.broadcastEnabled && !shareUnavailable(s)));
  const noLiveBroadcast = $derived(hasActiveBroadcast && connectedDevices.length === 0);
  /** 本机段本地过滤（只筛顶层共享项名称 / 路径；过滤激活时禁止排序拖拽）。 */
  const localSearch = createSectionSearch({ count: () => localShares.length });
  const localSearchActive = $derived(localSearch.query.trim() !== "");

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

  /** 本机段进入时重读权限；共享项清单在应用启动与显式刷新时已加载，角标不再等切段。 */
  $effect(() => {
    if (seg !== "local") return;
    void store.refreshShareAccess();
  });

  onMount(() => {
    // 收件空态/错误态要显示下载目录；直接进「文件」页时共享设置 store 可能还没加载。
    if (!settingsStore.getSettings()) void settingsStore.loadSettings();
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
			invalidateLocalTree(d.shareId);
			treeRefresh += 1;
			void reloadLocalRoot(d.shareId);
		};
		document.addEventListener("od:local-tree-changed", onTreeChanged);
		return () => {
			document.removeEventListener("visibilitychange", onVisible);
			document.removeEventListener("od:local-tree-changed", onTreeChanged);
			invalidateLocalTree();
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
      const updated = sharesStore.getShares().find((x) => x.id === s.id) ?? s;
      const recipients = shareBroadcastRecipients(updated, devices.getDevices()).map(devices.deviceShortName);
      const label = enabled
        ? (recipients.length > 0
          ? t("已开启广播 · 自动广播至 {names}", { names: recipients.join(t("、")) })
          : isShareScoped(updated) && connectedDevices.length > 0
            ? t("已开启广播 · 范围内没有处于长连接的设备")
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
    visible: number;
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
    visible: TREE_PAGE_SIZE,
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
        [shareId]: { expanded: false, entries: [], visible: TREE_PAGE_SIZE, loaded: false, loading: false, error: null },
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
			st.entries = await loadTree(
				localTreeKey(shareId, ""),
				() => fetchLocalTree(shareId, ""),
			);
			st.visible = TREE_PAGE_SIZE;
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

  function showMoreLocalRoot(shareId: string): void {
    const st = localTree(shareId);
    st.visible = Math.min(st.entries.length, st.visible + TREE_PAGE_SIZE);
  }

  /* ── 本机共享项拖动排序（移动端专用手柄）──────────────────────────────────
     与桌面 `LocalTab` 同一套手感：只按住行尾的手柄才进入排序，行体其他位置仍是
     短按展开/打开、长按操作表。拖动时被拖项收成占位槽、另起一张浮层卡片跟手，
     指针越过邻行根行边缘时预排；松手才提交给 `reorderShares`（乐观更新 + 失败回滚）。 */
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
  }
  const REORDER_REDUCED_MOTION =
    typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches;
  const REORDER_TRIGGER_INSET_PX = 6;
  const REORDER_EDGE_PX = 44;
  const REORDER_MAX_STEP_PX = 12;
  let gripDrag: GripDrag | null = null;
  let reorderListEl = $state<HTMLElement | null>(null);
  let reorderDragId = $state<string | null>(null);
  let reorderPreviewIds = $state<string[] | null>(null);
  let reorderPlaceholderHeight = $state(0);
  let reorderGhost = $state<ReorderGhost | null>(null);
  let reorderRaf = 0;
  let reorderBaseIds: string[] = [];
  let reorderSlot = 0;

  const previewShares = $derived.by(() => {
    if (!reorderPreviewIds) return localShares;
    const byId = new Map(localShares.map((s) => [s.id, s]));
    const out: ShareItem[] = [];
    for (const id of reorderPreviewIds) {
      const item = byId.get(id);
      if (!item) continue;
      out.push(item);
      byId.delete(id);
    }
    for (const s of localShares) if (byId.has(s.id)) out.push(s);
    return out;
  });
  const ghostShare = $derived(
    reorderGhost ? localShares.find((s) => s.id === reorderGhost!.id) ?? null : null,
  );
  const filteredLocalShares = $derived(
    filterBySearch(previewShares, localSearch.query, (s) => joinSearchText([s.name, s.path])),
  );
  const localRoots = $derived.by((): SearchRoot[] =>
    localShares
      .filter((s) => s.isDir && !shareUnavailable(s))
      .map((s) => ({
        id: s.id,
        label: s.name,
        dirPath: "",
        load: async (path: string): Promise<SearchDirEntry[]> => {
          const entries = await fetchLocalTree(s.id, path);
          return entries.map((entry) => {
            const rel = joinRelativePath(path, entry.name);
            return {
              name: entry.name,
              isDir: entry.isDir,
              size: entry.size,
              modified: entry.modified,
              dirPath: rel,
              absPath: shareAbsolutePath(s.path, rel),
            };
          });
        },
      })),
  );
  const localRecursive = createRecursiveSearch({
    query: () => localSearch.query,
    active: () => seg === "local",
    roots: () => localRoots,
    concurrency: 3,
    maxEntries: 3000,
    maxDepth: 10,
    maxMatches: 500,
  });
  const localTopResults = $derived.by((): FileSearchResult[] =>
    !localSearchActive
      ? []
      : filteredLocalShares.map((s) => {
          const unavailable = shareUnavailable(s);
          return {
            key: `share:${s.id}`,
            name: s.name,
            isDir: s.isDir,
            location: s.path,
            meta: unavailable ? shareUnavailableHint(s) : shareMeta(s),
            kind: "local",
            shareId: s.id,
            sharePath: s.path,
            relPath: "",
            absPath: s.path,
            size: s.size ?? 0,
            unavailable,
          };
        }),
  );
  const localShareById = $derived(new Map(localShares.map((s) => [s.id, s])));
  const localNestedResults = $derived.by((): FileSearchResult[] =>
    localRecursive.hits.map((hit) => {
      const s = localShareById.get(hit.rootId);
      return {
        key: hit.key,
        name: hit.name,
        isDir: hit.isDir,
        location: hit.displayPath,
        meta: hit.isDir ? t("文件夹") : formatFileSize(hit.size),
        kind: "local",
        shareId: hit.rootId,
        sharePath: s?.path,
        relPath: hit.relPath,
        absPath: hit.absPath ?? (s ? shareAbsolutePath(s.path, hit.relPath) : undefined),
        size: hit.size,
      };
    }),
  );
  const localResults = $derived(mergeSearchResults(localTopResults, localNestedResults));
  const localCountLabel = $derived(
    localSearchActive
      ? t("匹配 {matched} / {total} 项", {
          matched: localRecursive.matchLimitReached ? `${localResults.length}+` : localResults.length,
          total: localShares.length,
        })
      : t("{n} 项", { n: localShares.length }),
  );

  /** 点本机搜索结果：文件交给系统应用打开，文件夹同样交给 openPath（与 openLocalShareEntry 同口径）。 */
  async function activateLocalResult(result: FileSearchResult): Promise<void> {
    if (result.unavailable) {
      const s = result.shareId ? localShares.find((x) => x.id === result.shareId) : null;
      if (s) store.toast(shareUnavailableHint(s));
      return;
    }
    const s = result.shareId ? localShareById.get(result.shareId) : null;
    if (!s) return;
    try {
      await openLocalShareEntry(s, result.relPath ?? "");
    } catch (e) {
      store.failed(t("打开"), e);
    }
  }

  function layoutOffsetTop(el: HTMLElement): number {
    let y = 0;
    let node: HTMLElement | null = el;
    while (node) {
      y += node.offsetTop;
      node = node.offsetParent as HTMLElement | null;
    }
    return y;
  }

  function listItemLayoutTop(list: HTMLElement, li: HTMLElement): number {
    return list.getBoundingClientRect().top + (layoutOffsetTop(li) - layoutOffsetTop(list));
  }

  function rowLayoutBox(list: HTMLElement, li: HTMLElement): { top: number; height: number } | null {
    const row = li.querySelector<HTMLElement>(":scope > .lrow");
    if (!row) return null;
    const top = listItemLayoutTop(list, li) + (row.offsetTop || 0);
    return { top, height: row.offsetHeight };
  }

  function updateReorderSlot(clientY: number): void {
    const list = reorderListEl;
    const dragId = reorderDragId;
    if (!list || !dragId) return;
    let slot = 0;
    let afterDragged = false;
    for (const li of list.querySelectorAll<HTMLElement>(":scope > .litem")) {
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
    reorderPreviewIds = [
      ...reorderBaseIds.slice(0, at),
      dragId,
      ...reorderBaseIds.slice(at),
    ];
  }

  function findReorderScroller(el: HTMLElement): HTMLElement | null {
    let node = el.parentElement;
    while (node && node !== document.body && node !== document.documentElement) {
      const overflowY = getComputedStyle(node).overflowY;
      if ((overflowY === "auto" || overflowY === "scroll") && node.scrollHeight > node.clientHeight) {
        return node;
      }
      node = node.parentElement;
    }
    return null;
  }

  function tickReorderAutoScroll(): void {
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

  function resetGripDrag(): void {
    const d = gripDrag;
    gripDrag = null;
    if (reorderRaf) {
      cancelAnimationFrame(reorderRaf);
      reorderRaf = 0;
    }
    document.body.classList.remove("od-share-reordering");
    if (d && d.captureEl.hasPointerCapture?.(d.pointerId)) {
      try {
        d.captureEl.releasePointerCapture(d.pointerId);
      } catch {
        /* 指针已经结束：无所谓 */
      }
    }
  }

  function activateReorder(e: PointerEvent, d: GripDrag): void {
    const list = reorderListEl;
    if (!list) return;
    const current = sharesStore.getShares();
    const index = current.findIndex((s) => s.id === d.id);
    if (index < 0) return;
    const li = Array.from(list.querySelectorAll<HTMLElement>(":scope > .litem"))
      .find((el) => el.dataset.id === d.id);
    const row = li?.querySelector<HTMLElement>(":scope > .lrow");
    if (!li || !row) return;
    const rowRect = row.getBoundingClientRect();
    const previousCapture = d.captureEl;
    d.captureEl = list;
    try {
      list.setPointerCapture(d.pointerId);
    } catch {
      d.captureEl = previousCapture;
    }
    d.active = true;
    document.body.classList.add("od-share-reordering");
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
    };
  }

  function beginGripDrag(e: PointerEvent, share: ShareItem): void {
    if (localSearchActive || e.button !== 0 || localShares.length < 2 || gripDrag || reorderDragId) return;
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
  }

  function moveGripDrag(e: PointerEvent): void {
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

  function finishGripDrag(commit: boolean): void {
    const d = gripDrag;
    if (!d) return;
    const active = d.active;
    const dragId = reorderDragId;
    const finalIds = reorderPreviewIds ? [...reorderPreviewIds] : null;
    resetGripDrag();
    if (active && commit && dragId && finalIds) {
      const currentIds = sharesStore.getShares().map((s) => s.id);
      const changed = finalIds.length === currentIds.length
        && finalIds.some((id, i) => id !== currentIds[i]);
      if (changed) {
        sharesStore.reorderShares(finalIds).catch((e: unknown) => {
          store.failed(t("移动共享项"), e);
        });
      }
    }
    reorderGhost = null;
    reorderDragId = null;
    reorderPreviewIds = null;
    reorderPlaceholderHeight = 0;
    reorderBaseIds = [];
    reorderSlot = 0;
  }

  function endGripDrag(e: PointerEvent, commit: boolean): void {
    const d = gripDrag;
    if (!d || e.pointerId !== d.pointerId) return;
    finishGripDrag(commit);
  }

  // 过滤一激活就取消正在进行的排序拖拽（避免在过滤后的列表上重排错位）。
  $effect(() => {
    if (localSearchActive && (gripDrag || reorderDragId)) finishGripDrag(false);
  });

  function onListLostCapture(e: PointerEvent): void {
    const d = gripDrag;
    if (!d || e.pointerId !== d.pointerId) return;
    if (e.target instanceof Node && e.target !== d.captureEl) return;
    finishGripDrag(false);
  }

  /** 删除后重拉共享项根那一层（展开状态与已加载标记保持不变）。 */
  async function reloadLocalRoot(shareId: string): Promise<void> {
		const st = localTrees[shareId];
		if (!st?.loaded) return;
		try {
			st.entries = await loadTree(
				localTreeKey(shareId, ""),
				() => fetchLocalTree(shareId, ""),
				{ force: true },
			);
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
  /** 浏览段本地过滤（只筛顶层共享项名称；PeerShareItem 没有路径字段）。 */
  const browseSearch = createSectionSearch({ count: () => shares.length });
  /** Ctrl+F 由 MobileApp 协调：展开并聚焦当前文件页签的搜索行；低于阈值返回 false 回退。 */
  export async function openSearch(): Promise<boolean> {
    const segNow = store.currentSeg();
    const ctrl = segNow === "inbox" ? inboxSearch : segNow === "local" ? localSearch : browseSearch;
    if (!ctrl.canSearch) return false;
    await ctrl.openSearch();
    return true;
  }
  const browseSearchActive = $derived(browseSearch.query.trim() !== "");
  const filteredShares = $derived(
    filterBySearch(shares, browseSearch.query, (s) => s.name),
  );
  const browseRoots = $derived.by((): SearchRoot[] => {
    const peerId = browsePeer;
    if (!peerId || !browseSearchActive) return [];
    return shares
      .filter((s) => s.isDir && !shareUnavailable(s))
      .map((s) => ({
        id: s.id,
        label: s.name,
        dirPath: "",
        load: async (path: string): Promise<SearchDirEntry[]> => {
          const entries = await api.peerTree(peerId, s.id, path);
          return entries.map((entry) => ({
            name: entry.name,
            isDir: entry.isDir,
            size: entry.size,
            modified: entry.modified,
            dirPath: joinRelativePath(path, entry.name),
          }));
        },
      }));
  });
  const browseRecursive = createRecursiveSearch({
    query: () => browseSearch.query,
    active: () => seg === "browse",
    roots: () => browseRoots,
    concurrency: 2,
    maxEntries: 1000,
    maxDepth: 8,
    maxMatches: 200,
    timeoutMs: 8000,
  });
  const browseTopResults = $derived.by((): FileSearchResult[] => {
    const peerId = browsePeer;
    if (!browseSearchActive || !peerId) return [];
    return filteredShares.map((s) => {
      const unavailable = shareUnavailable(s);
      return {
        key: `share:${s.id}`,
        name: s.name,
        isDir: s.isDir,
        location: s.name,
        meta: unavailable ? t("路径不可用，已暂停对外共享") : shareMeta(s),
        kind: "browse",
        peerId,
        shareId: s.id,
        relPath: "",
        size: s.size ?? 0,
        unavailable,
        disabled: s.isDir,
        disabledTitle: s.isDir ? t("文件夹") : undefined,
      };
    });
  });
  const browseNestedResults = $derived.by((): FileSearchResult[] => {
    const peerId = browsePeer;
    if (!peerId) return [];
    return browseRecursive.hits.map((hit) => ({
      key: hit.key,
      name: hit.name,
      isDir: hit.isDir,
      location: hit.displayPath,
      meta: hit.isDir ? t("文件夹") : formatFileSize(hit.size),
      kind: "browse",
      peerId,
      shareId: hit.rootId,
      relPath: hit.relPath,
      size: hit.size,
      disabled: hit.isDir,
      disabledTitle: hit.isDir ? t("文件夹") : undefined,
    }));
  });
  const browseResults = $derived(mergeSearchResults(browseTopResults, browseNestedResults));
  const browseCountStr = $derived(
    browseSearchActive
      ? t("匹配 {matched} / {total} 项", {
          matched: browseRecursive.matchLimitReached ? `${browseResults.length}+` : browseResults.length,
          total: shares.length,
        })
      : t("{n} 项", { n: shares.length }),
  );

  /** 点远端搜索结果：文件沿用 activateBrowseEntry（下载 / 打开本地副本）；文件夹移动端仅展示。 */
  async function activateBrowseResult(result: FileSearchResult): Promise<void> {
    if (!result.shareId || result.disabled) return;
    if (result.unavailable) {
      store.toast(t("路径不可用，已暂停对外共享"));
      return;
    }
    if (result.isDir) return;
    await store.activateBrowseEntry(result.shareId, result.relPath ?? "", result.name, result.size);
  }
  // 切换浏览设备时清空搜索（与桌面端按设备重建 PeerTab 的生命周期一致）。
  let lastBrowsePeer: string | null = null;
  $effect(() => {
    const peer = browsePeer;
    if (peer === lastBrowsePeer) return;
    lastBrowsePeer = peer;
    browseSearch.reset();
  });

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

  /** 本机共享项根层状态行的缩进：与子树图标同缩进（桌面 TreeNode 同款 28 + depth * 16），长度走 `--u` 缩放。 */
  function indent(depth: number): string {
    return `padding-left:calc(${28 + depth * 16} * var(--u))`;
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
  <span class="device-count">{t("{n} 台设备", { n: browseDevices.length })}</span>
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
        <div class="card list">
          {#each invites as inv (inv.msg.id)}
            <!-- 与桌面端 `DesktopInboxPage` 的 `.ua-pending` 同构：一颗下载图标 + 文件名/大小/发送方单行，
                 右侧「拒绝 / 接收」小按钮；不再额外叠「待接收」胶囊和整行大按钮。 -->
            <div class="pend">
              <span class="ftile download"><Icon name="download" /></span>
              <span class="fmain">
                <!-- svelte-ignore a11y_click_events_have_key_events -->
                <!-- svelte-ignore a11y_no_static_element_interactions -->
                <span class="fname2" onclick={(e) => handleNameTipClick(e, inv.msg.name)}>{inv.msg.name}</span>
                <span class="fmeta">{inv.msg.size || t("文件")} · {t("来自 {name}", { name: chat.deviceNameOf(inv.peerId) })}</span>
              </span>
              <span class="dacts">
                <button
                  class="btn btn-ghost btn-sm"
                  type="button"
                  onclick={() => void store.answerInvite(inv.msg, false)}>{t("拒绝")}</button
                >
                <button
                  class="btn btn-primary btn-sm"
                  type="button"
                  onclick={() => void store.answerInvite(inv.msg, true)}>{t("接收")}</button
                >
              </span>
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
            <!-- 与桌面端 `DesktopInboxPage` 的 `.ua-transfer` 同构：左边 38u 文件块，右边一列
                 （标题 + 百分比、进度条、方向 · 状态），进度条不再横跨文件块下方。 -->
            <div class="trow">
              <FileTile name={item.name} isDir={item.isDir} />
              <div class="t-main">
                <div class="t-top">
                  <!-- svelte-ignore a11y_click_events_have_key_events -->
                  <!-- svelte-ignore a11y_no_static_element_interactions -->
                  <span class="t-name" onclick={(e) => handleNameTipClick(e, item.name)}>{item.name}</span>
                  <span class="t-pct num">{pctOf(item.pct)}%</span>
                </div>
                <div class="t-bar"><i style="width:{pctOf(item.pct)}%"></i></div>
                <div class="t-meta">
                  {item.dir === "out"
                    ? t("发送至 {name}", { name: item.who })
                    : t("接收自 {name}", { name: item.who })}
                  · {item.status}
                </div>
              </div>
            </div>
          {/each}
          <!-- 「浏览」里点下来的对端文件也在这张表里：它们不在会话的消息里，进度由
               `browse://download` 事件推来（`activeBrowseDownloads`）。 -->
          {#each activeDownloads as d (d.key)}
            <div class="trow">
              <FileTile name={d.name} isDir={false} />
              <div class="t-main">
                <div class="t-top">
                  <!-- svelte-ignore a11y_click_events_have_key_events -->
                  <!-- svelte-ignore a11y_no_static_element_interactions -->
                  <span class="t-name" onclick={(e) => handleNameTipClick(e, d.name)}>{d.name}</span>
                  <span class="t-pct num">{d.total > 0 ? `${downloadPct(d)}%` : ""}</span>
                </div>
                <div class="t-bar" class:indet={d.total <= 0} class:paused={d.status === "paused"}>
                  <i style="width:{d.total > 0 ? downloadPct(d) : 35}%"></i>
                </div>
                <div class="t-meta">
                  {t("下载自 {name}", { name: devices.peerShortName(d.peerId) })}
                  · {d.status === "paused" ? t("已暂停") + " · " : ""}{d.total > 0
                    ? `${formatFileSize(d.received)} / ${formatFileSize(d.total)}`
                    : formatFileSize(d.received)}
                </div>
              </div>
            </div>
          {/each}
        </div>
      </div>
    {/if}

    <div class="sec">
      <div class="sec-label">
        <span class="sec-title">
          <span>{t("已接收文件")}</span>
          {#if inboxSearch.canSearch}
            <SectionSearchButton
              search={inboxSearch}
              label={t("搜索已接收文件")}
              controls="mobileInboxSearchRow"
              mobile
              keyshortcuts="Control+F"
            />
          {/if}
        </span>
        <span class="sec-tools"><span class="num">{inboxCountLabel}</span></span>
        <SectionSearchRow
          search={inboxSearch}
          id="mobileInboxSearchRow"
          placeholder={t("搜索名称 / 路径")}
          label={t("搜索已接收文件")}
          mobile
        />
      </div>
      {#if inboxState.error}
        <EmptyState
          icon="warning"
          title={t("读取收件目录失败")}
          sub={inboxDir ? downloadDirParts(inboxDir) : t("下载目录：{dir}", { dir: t("未设置") })}
        >
          {#snippet children()}
            <button class="btn btn-secondary btn-sm" type="button" onclick={() => void store.loadInbox()}>{t("重试")}</button>
          {/snippet}
        </EmptyState>
      {:else if inboxState.loading && !inbox.length}
        <EmptyState framed={false} loading title={t("正在读取下载目录…")} />
      {:else if !inbox.length}
        <EmptyState
          icon="inbox"
          title={t("还没有接收的文件")}
          sub={inboxDir ? downloadDirParts(inboxDir) : t("到设置里选择一个下载目录。")}
        />
      {:else}
        <div class="card list" hidden={inboxSearchActive}>
          {#each inbox as f (f.path)}
            <InboxEntryRow entry={f} sender={f.from} showSender={true} level={0} />
          {/each}
        </div>
        {#if inboxSearchActive}
          <FileSearchList
            mobile
            variant="inbox"
            query={inboxSearch.query}
            results={inboxResults}
            searching={inboxRecursive.searching}
            entryLimitReached={inboxRecursive.entryLimitReached}
            matchLimitReached={inboxRecursive.matchLimitReached}
            onActivate={(result) => void activateInboxResult(result)}
          >
            {#snippet empty()}
              <EmptyState
                icon="inbox"
                title={t("没有匹配「{query}」的已接收文件", { query: inboxSearch.query.trim() })}
                sub={t("搜索已接收文件的名称、路径与子目录（{n} 个都没命中）。", { n: inbox.length })}
              >
                {#snippet children()}
                  <button class="btn btn-secondary btn-sm" type="button" onclick={() => inboxSearch.clearKeepFocus()}>{t("清除搜索")}</button>
                {/snippet}
              </EmptyState>
            {/snippet}
          </FileSearchList>
        {/if}
      {/if}
    </div>
    {#if !inboxDir && devices.getDevices().length > 0}
      <p class="inbox-note">{t("收件目录由设置里的「下载目录」决定。")}</p>
    {/if}
  </div>
{:else if seg === "local"}
  <div class="body">
    <!-- 每一块都包一层 `.sec`：带标题的区块由 `.body .sec-label` 的 padding-top 留 18u，
         无标题的权限卡 / 「添加共享项」用 `.sec-plain` 补同样的顶部留白。 -->
    {#if shareAccess && !shareAccess.supported}
      <div class="sec sec-plain">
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
      <div class="sec sec-plain">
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
      <div class="sec sec-plain">
        <button class="btn btn-primary btn-block" type="button" onclick={addLocalShare}>
          <Icon name="plus" />{t("添加共享项")}
        </button>
      </div>
    {/if}

    <div class="sec">
      <div class="sec-label">
        <span class="sec-title">
          <span>{t("本机共享")}</span>
          {#if localSearch.canSearch}
            <SectionSearchButton
              search={localSearch}
              label={t("搜索本机共享")}
              controls="mobileLocalSearchRow"
              mobile
              keyshortcuts="Control+F"
            />
          {/if}
        </span>
        <span class="sec-tools">
          <span class="num">{localCountLabel}</span>
          {#if noLiveBroadcast}
            <span class="sec-note" title={t("暂无长连接设备，请在设备列表建立连接")}>{t("暂无长连接设备，请在设备列表建立连接")}</span>
          {/if}
        </span>
        <SectionSearchRow
          search={localSearch}
          id="mobileLocalSearchRow"
          placeholder={t("搜索名称 / 路径")}
          label={t("搜索本机共享")}
          mobile
        />
      </div>
      <div
        class="card list"
        role="list"
        bind:this={reorderListEl}
        hidden={localSearchActive}
        onpointermove={moveGripDrag}
        onpointerup={(e) => endGripDrag(e, true)}
        onpointercancel={(e) => endGripDrag(e, false)}
        onlostpointercapture={onListLostCapture}
      >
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
          {#each previewShares as s (s.id)}
            {@const st = localTree(s.id)}
            {@const unavailable = shareUnavailable(s)}
            {@const unavailableHint = unavailable ? shareUnavailableHint(s) : ""}
            {@const rootTime = formatTreeTime(s.modified)}
            {@const scopedCount = s.peerAccess?.length ?? 0}
            <div
              class="litem"
              role="listitem"
              class:is-unavailable={unavailable}
              class:is-placeholder={reorderDragId === s.id}
              data-id={s.id}
              animate:flip={{ duration: REORDER_REDUCED_MOTION ? 0 : 160 }}
            >
              {#if reorderDragId === s.id}
                <div class="lrow-placeholder" style={`height:${reorderPlaceholderHeight}px`} aria-hidden="true"></div>
              {:else}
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
                    <span class="lname-row">
                      <!-- svelte-ignore a11y_click_events_have_key_events -->
                      <!-- svelte-ignore a11y_no_static_element_interactions -->
                      <span class="fname2" onclick={(e) => handleNameTipClick(e, s.name)}>{s.name}</span>
                      {#if shareReadOnly(s)}<span class="ro-tag">{t("只读")}</span>{/if}
                    </span>
                    <span
                      class="fmeta"
                      class:num={!unavailable && (!shareAccess || shareAccess.granted)}
                      title={unavailable
                        ? unavailableHint
                        : (!shareAccess || shareAccess.granted) ? s.path : undefined}
                    >
                      {#if unavailable}
                        {unavailableHint}
                      {:else if shareAccess && !shareAccess.granted}
                        {t("权限未授予")}
                      {:else}
                        {s.path}{#if rootTime}{' · '}{rootTime.text}{/if}
                      {/if}
                    </span>
                  </span>
                </button>
                <span class="lrow-actions">
                  {#if isShareScoped(s)}
                    <button
                      class="scope-pill"
                      class:is-empty={scopedCount === 0}
                      class:is-off={!s.broadcastEnabled}
                      type="button"
                      title={scopedCount > 0
                        ? t("仅共享给 {n} 台设备 · 点击打开共享设置", { n: scopedCount })
                        : t("未选择设备 · 点击打开共享设置")}
                      aria-label={t("打开共享设置：{name}", { name: s.name })}
                      onclick={(e) => {
                        e.stopPropagation();
                        store.openSheet({ kind: "shareSettings", shareId: s.id });
                      }}
                    >
                      {shareScopePillLabel(s)}
                    </button>
                  {/if}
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
                  {#if localShares.length > 1 && !localSearchActive}
                    <button
                      class="lrow-grip"
                      type="button"
                      aria-label={t("拖动排序")}
                      title={t("拖动排序")}
                      onpointerdown={(e) => beginGripDrag(e, s)}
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
                </span>
              </div>
              {#if s.isDir && !unavailable}
                <TreeCollapse open={st.expanded}>
                  <div class="ltree">
                    {#if st.loading}
                      <div class="noderow">
                        <div class="node" style={indent(1)}>
                          <span class="fname2" style="color:var(--muted)">{t("加载中…")}</span>
                        </div>
                      </div>
                    {:else if st.error}
                      <div class="noderow">
                        <div class="node tree-err" style={indent(1)}>
                          <span class="fname2">{t("读取目录失败")}</span>
                          <button class="btn btn-ghost btn-sm" type="button" onclick={() => void loadLocalRoot(s.id)}>{t("重试")}</button>
                        </div>
                      </div>
                    {:else if st.loaded && st.entries.length === 0}
                      <div class="noderow">
                        <div class="node" style={indent(1)}>
                          <span class="fname2" style="color:var(--muted)">{t("空目录")}</span>
                        </div>
                      </div>
                    {:else if st.loaded}
                      {#each st.entries.slice(0, st.visible) as entry (entry.name)}
                        <LocalTreeNode shareId={s.id} {entry} level={1} refreshSignal={treeRefresh} />
                      {/each}
                      {#if st.entries.length > st.visible}
                        <div class="noderow">
                          <div class="node tree-more" style={indent(1)}>
                            <button class="btn btn-ghost btn-sm tree-more-btn" type="button" use:autoMore onclick={() => showMoreLocalRoot(s.id)}>
                              {t('显示更多（还有 {n} 项）', { n: st.entries.length - st.visible })}
                            </button>
                          </div>
                        </div>
                      {/if}
                    {/if}
                  </div>
                </TreeCollapse>
              {/if}
              {/if}
            </div>
          {/each}
        {/if}
      </div>
      {#if localSearchActive}
        <FileSearchList
          mobile
          variant="local"
          query={localSearch.query}
          results={localResults}
          searching={localRecursive.searching}
          entryLimitReached={localRecursive.entryLimitReached}
          matchLimitReached={localRecursive.matchLimitReached}
          onActivate={(result) => void activateLocalResult(result)}
        >
          {#snippet empty()}
            <div class="card list">
              <EmptyState
                framed={false}
                icon="folder"
                title={t("没有匹配「{query}」的共享项", { query: localSearch.query.trim() })}
                sub={t("搜索本机共享的名称、路径与子目录（{n} 项都没命中）。", { n: localShares.length })}
              >
                {#snippet children()}
                  <button class="btn btn-secondary btn-sm" type="button" onclick={() => localSearch.clearKeepFocus()}>{t("清除搜索")}</button>
                {/snippet}
              </EmptyState>
            </div>
          {/snippet}
        </FileSearchList>
      {/if}
      {#if reorderGhost && ghostShare}
        {@const gs = ghostShare}
        {@const gunavailable = shareUnavailable(gs)}
        <div
          class="lrow lrow-ghost"
          style={`left:${reorderGhost.left}px; top:${reorderGhost.top}px; width:${reorderGhost.width}px; height:${reorderGhost.height}px`}
          aria-hidden="true"
        >
          <span class="lmain">
            <span class="chev">
              {#if gs.isDir && !gunavailable}<Icon name="chev" />{/if}
            </span>
            {#if gunavailable}
              <span class="ftile material is-unavailable"><Icon name="warning" /></span>
            {:else}
              <FileTile name={gs.name} isDir={gs.isDir} />
            {/if}
            <span class="fmain">
              <span class="lname-row">
                <span class="fname2">{gs.name}</span>
                {#if shareReadOnly(gs)}<span class="ro-tag">{t("只读")}</span>{/if}
              </span>
              <span class="fmeta">{gunavailable ? shareUnavailableHint(gs) : gs.path}</span>
            </span>
          </span>
        </div>
      {/if}
    </div>
  </div>
{:else if !browseDevices.length}
  <div class="body">
    <EmptyState
      icon="devices"
      title={t("还没有可浏览的设备")}
      sub={t("与一台设备建立长连接后，它共享的目录会出现在这里。")}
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
    <div class="sec-label">
      <span class="sec-title">
        <span>{t("共享项")}</span>
        {#if browseSearch.canSearch}
          <SectionSearchButton
            search={browseSearch}
            label={t("搜索共享项")}
            controls="mobileBrowseSearchRow"
            mobile
            keyshortcuts="Control+F"
          />
        {/if}
      </span>
      <span class="sec-tools"><span class="num">{browseCountStr}</span></span>
      <SectionSearchRow
        search={browseSearch}
        id="mobileBrowseSearchRow"
        placeholder={t("搜索共享项")}
        label={t("搜索共享项")}
        mobile
      />
    </div>
    {#if browseState.error}
      <EmptyState
        icon="warning"
        title={t("读取共享项失败")}
        sub={t("对方只把开了广播的共享项发给长连接设备；确认双方仍在长连接状态后重试。")}
      >
        {#snippet children()}
          <button class="btn btn-secondary btn-sm" type="button" onclick={() => void store.loadBrowseShares()}>{t("重试")}</button>
        {/snippet}
      </EmptyState>
    {:else if browsePeer === null || (browseState.loading && !shares.length)}
      <!-- 还没选中任何设备时也按"读取中"画：这一帧之后 `$effect` 就会替用户选第一台。
           已列出共享项时刷新（上传/删除后）保持原树不动，只在数据回来后就地更新。 -->
      <EmptyState
        framed={false}
        loading
        title={browseDevice
          ? t("正在读取「{name}」的共享项…", { name: devices.deviceShortName(browseDevice) })
          : t("正在读取共享项…")}
      />
    {:else if !shares.length}
      <EmptyState
        icon="folder"
        title={t("对方还没有向本机广播共享项")}
        sub={t("对方在「本机」标签里打开某个共享项的广播开关后，这里会自动出现。")}
      />
    {:else if browsePeer !== null}
      <div class="card list" hidden={browseSearchActive}>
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
      </div>
      {#if browseSearchActive}
        <FileSearchList
          mobile
          variant="browse"
          query={browseSearch.query}
          results={browseResults}
          searching={browseRecursive.searching}
          entryLimitReached={browseRecursive.entryLimitReached}
          matchLimitReached={browseRecursive.matchLimitReached}
          onActivate={(result) => void activateBrowseResult(result)}
        >
          {#snippet empty()}
            <EmptyState
              icon="folder"
              title={t("没有匹配「{query}」的共享项", { query: browseSearch.query.trim() })}
              sub={t("搜索共享项的名称与子目录（{n} 项都没命中）。", { n: shares.length })}
            >
              {#snippet children()}
                <button class="btn btn-secondary btn-sm" type="button" onclick={() => browseSearch.clearKeepFocus()}>{t("清除搜索")}</button>
              {/snippet}
            </EmptyState>
          {/snippet}
        </FileSearchList>
      {/if}
    {/if}
  </div>
{/if}