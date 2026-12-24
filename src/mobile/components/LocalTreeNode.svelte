<script lang="ts">
  import { onDestroy, untrack } from "svelte";
  import Icon from "$lib/components/Icon.svelte";
  import FileIcon from "$lib/components/FileIcon.svelte";
  import * as store from "../store.svelte";
  import * as shares from "$lib/stores/shares.svelte";
  import { formatFileSize, formatTreeTime, type TreeEntry } from "$lib/types";
  import { t } from "$lib/i18n.svelte";
  import { createLongPress } from "../longPress";
  import { handleNameTipClick } from "../nameTip.svelte";
  import { fetchLocalTree, openLocalShareEntry } from "../shareTree";
	import { loadTree, localTreeKey, peekTreeCache, prefetchTree } from "$lib/treeCache";
  import { TREE_PAGE_SIZE, autoMore } from "$lib/treePage";
  import TreeCollapse from "$lib/components/TreeCollapse.svelte";

  import LocalTreeNode from "./LocalTreeNode.svelte";

  // 本机共享项目录树里的一层（移动端版 `lib/components/TreeNode.svelte`）。
  //
  // 与桌面那份的差别只在手势：桌面是双击展开 / 右键菜单，手机是**点一下展开、长按菜单**
  // —— 长按即上下文菜单（与设备行同一套），不再为每一行占一颗「⋯」。
  let {
    shareId,
    entry,
    level = 1,
    /** 本节点所在目录的共享项内相对路径（共享项根 = ''），父节点逐层累加传下来。 */
    parentPath = '',
    /** 删除后由 `FilesTab` 递增：已经加载过的那一层重拉（展开状态保持不变）。 */
    refreshSignal = 0,
  }: {
    shareId: string;
    entry: TreeEntry;
    level?: number;
    parentPath?: string;
    refreshSignal?: number;
  } = $props();

  /** 本节点的共享项内相对路径（父目录路径 + 自己这一层名字）。 */
  const ownPath = $derived(parentPath ? `${parentPath}/${entry.name}` : entry.name);
  const share = $derived(shares.getShares().find((s) => s.id === shareId));
  /** 文件给大小；目录只给修改时间（与桌面 `TreeNode` 的 `.n-meta` 同口径，不再额外写「文件夹」）。 */
  const baseMeta = $derived(entry.isDir ? '' : formatFileSize(entry.size));
  const modified = $derived(formatTreeTime(entry.modified));

  let expanded = $state(false);
  let children = $state<TreeEntry[]>([]);
  let visibleCount = $state(TREE_PAGE_SIZE);
  const shownChildren = $derived(children.slice(0, visibleCount));
  const remainingChildren = $derived(Math.max(0, children.length - visibleCount));
  let loaded = $state(false);
  let loading = $state(false);
	let error = $state<string | null>(null);
	/** 按住 500ms 期间的浅底：这条手势唯一可见的提示。 */
	let pressing = $state(false);
	const treeKey = $derived(localTreeKey(shareId, ownPath));

  const press = createLongPress(() => {
    pressing = false;
    store.openSheet({
      kind: 'shareEntryActions',
      shareId,
      path: ownPath,
      name: entry.name,
      isDir: entry.isDir,
      size: entry.size,
    });
  });

	async function loadChildren(force = false): Promise<void> {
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
			children = await loadTree(key, () => fetchLocalTree(shareId, ownPath), { force });
			if (!loaded) visibleCount = TREE_PAGE_SIZE;
			loaded = true;
		} catch (e) {
			error = e instanceof Error ? e.message : String(e);
		} finally {
			loading = false;
		}
	}

	const PREFETCH_DELAY_MS = 120;
	let prefetchTimer: ReturnType<typeof setTimeout> | null = null;
	let cancelPrefetch: (() => void) | null = null;

	function clearScheduledPrefetch(): void {
		if (prefetchTimer !== null) {
			clearTimeout(prefetchTimer);
			prefetchTimer = null;
		}
	}

	function schedulePrefetch(): void {
		if (!entry.isDir || loaded || loading || prefetchTimer !== null) return;
		prefetchTimer = setTimeout(() => {
			prefetchTimer = null;
			if (loaded || loading) return;
			cancelPrefetch?.();
			cancelPrefetch = prefetchTree(treeKey, () => fetchLocalTree(shareId, ownPath));
		}, PREFETCH_DELAY_MS);
	}

	onDestroy(() => {
		clearScheduledPrefetch();
		cancelPrefetch?.();
		cancelPrefetch = null;
	});

  function toggle(): void {
    if (!entry.isDir) return;
    if (!loaded && !loading) void loadChildren();
    expanded = !expanded;
  }

  function showMore(): void {
    visibleCount = Math.min(children.length, visibleCount + TREE_PAGE_SIZE);
  }

  async function openFile(): Promise<void> {
    const s = share;
    if (!s) {
      store.toast(t('共享项已不存在'));
      return;
    }
    try {
      await openLocalShareEntry(s, ownPath);
    } catch (e) {
      store.failed(t('打开'), e);
    }
  }

  /** 短按：目录 = 展开/收起，文件 = 用系统应用打开。 */
  function activate(): void {
    if (press.consumed()) return;
    if (entry.isDir) toggle();
    else void openFile();
  }

  function startPress(e: PointerEvent): void {
    pressing = true;
    press.start(e);
  }

  function endPress(): void {
    pressing = false;
    press.end();
  }

  // 删除动作广播（`od:local-tree-changed`）：只重拉**已经加载过**的目录，不替没展开的节点
  // 做无谓的往返；展开状态不动，用户还在看的那一层原地更新。
  $effect(() => {
    const signal = refreshSignal;
    if (signal === 0) return; // 初值：首次挂载不触发
	untrack(() => {
		if (!entry.isDir || !loaded) return;
		clearScheduledPrefetch();
		void loadChildren(true);
	});
  });

  /** 与桌面 `TreeNode` 同一套树几何：每层 16u，箭头绝对定位在左侧留白里，不占内容流。
   *  第 1 层图标起点 28u + 16u = 44u，正好对齐共享项根行的文件块左缘（16u 边距 + 16u 箭头 + 11u 间距）。 */
  function indent(depth: number): string {
    return `--chev-left:calc(${6 + depth * 16} * var(--u));padding-left:calc(${28 + depth * 16} * var(--u))`;
  }

  /** 加载/错误/空目录这些没有文件图标的行：与同层子项的图标左缘保持同一视觉缩进。 */
  function statusIndent(depth: number): string {
    return `padding-left:calc(${28 + depth * 16} * var(--u))`;
  }
</script>

<div class="noderow">
  <button
    class="node"
    class:open={expanded}
    class:is-pressing={pressing}
    type="button"
    style={indent(level)}
    aria-expanded={entry.isDir ? expanded : undefined}
    onpointerdown={startPress}
    onpointermove={(e) => press.move(e)}
    onpointerup={endPress}
    onpointercancel={endPress}
	onpointerenter={(e) => { if (e.pointerType === "mouse") schedulePrefetch(); }}
	onpointerleave={() => { endPress(); clearScheduledPrefetch(); }}
    oncontextmenu={(e) => e.preventDefault()}
	onfocus={schedulePrefetch}
	onblur={clearScheduledPrefetch}
    onclick={activate}
  >
    <span class="chev" aria-hidden="true">
      {#if entry.isDir}<Icon name="chev" />{/if}
    </span>
    <span class="ntile material" class:folder={entry.isDir}>
      <FileIcon name={entry.name} isDir={entry.isDir} size="calc(14 * var(--u))" />
    </span>
    <span class="fmain">
      <!-- svelte-ignore a11y_click_events_have_key_events -->
      <!-- svelte-ignore a11y_no_static_element_interactions -->
      <span class="fname2" onclick={(e) => handleNameTipClick(e, entry.name)}>{entry.name}</span>
      {#if baseMeta || modified}
        <span class="fmeta">
          {#if baseMeta}<span>{baseMeta}</span>{/if}
          {#if modified}{#if modified.isDate}<span class="t-date">{modified.text}</span>{:else}<span class="t-time">{modified.text}</span>{/if}{/if}
        </span>
      {/if}
    </span>
  </button>

  <TreeCollapse open={expanded}>
    {#if loading}
      <div class="noderow">
        <div class="node" style={statusIndent(level + 1)}>
          <span class="fname2" style="color:var(--muted)">{t('加载中…')}</span>
        </div>
      </div>
    {:else if error}
      <div class="noderow">
        <div class="node tree-err" style={statusIndent(level + 1)}>
          <span class="fname2">{t('读取目录失败')}</span>
          <button class="btn btn-ghost btn-sm" type="button" onclick={() => void loadChildren(true)}>{t('重试')}</button>
        </div>
      </div>
    {:else if loaded && children.length === 0}
      <div class="noderow">
        <div class="node" style={statusIndent(level + 1)}>
          <span class="fname2" style="color:var(--muted)">{t('空目录')}</span>
        </div>
      </div>
    {:else if loaded}
      {#each shownChildren as child (child.name)}
        <LocalTreeNode {shareId} entry={child} level={level + 1} parentPath={ownPath} {refreshSignal} />
      {/each}
      {#if remainingChildren > 0}
        <div class="noderow">
          <div class="node tree-more" style={statusIndent(level + 1)}>
            <button class="btn btn-ghost btn-sm tree-more-btn" type="button" use:autoMore onclick={showMore}>
              {t('显示更多（还有 {n} 项）', { n: remainingChildren })}
            </button>
          </div>
        </div>
      {/if}
    {/if}
  </TreeCollapse>
</div>