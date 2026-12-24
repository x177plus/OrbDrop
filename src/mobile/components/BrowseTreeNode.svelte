<script lang="ts">
  import Icon from "$lib/components/Icon.svelte";
  import FileIcon from "$lib/components/FileIcon.svelte";
  import TreeCollapse from "$lib/components/TreeCollapse.svelte";

  import * as store from "../store.svelte";
	import { peerTree } from "$lib/api";
	import { loadTree, peerTreeKey, peekTreeCache, prefetchTree } from "$lib/treeCache";
  import { TREE_PAGE_SIZE, autoMore } from "$lib/treePage";
   import { formatFileSize, formatTreeTime, type TreeEntry, type TreeTimeDisplay } from "$lib/types";
  import { t } from "$lib/i18n.svelte";
  import { handleNameTipClick } from "../nameTip.svelte";
  import BrowseTreeNode from "./BrowseTreeNode.svelte";
   import { createLongPress } from "../longPress";
   import { onDestroy, untrack } from "svelte";

  // 对端共享项树里的一层（移动端版 `LocalTreeNode.svelte` / 桌面 `TreeNode.svelte`）。
  // 根节点是共享项本身（`path = ''`），子树由父节点按共享项内相对路径逐层向下传。
  let {
    peerId,
    shareId,
    name,
    isDir,
    size = null,
    /** 本节点在共享项内的相对路径；共享项根 = ''。 */
    path = "",
    level = 0,
    meta = "",
    time = null,
    unavailable = false,
    writeAllowed = true,
    refreshSignal = 0,
  }: {
    peerId: string;
    shareId: string;
    name: string;
    isDir: boolean;
    size?: number | null;
    path?: string;
    level?: number;
    meta?: string;
    /** 子项的修改时间；根共享项没有该字段。 */
    time?: TreeTimeDisplay | null;
    unavailable?: boolean;
    /** 对端共享项是否允许写回；缺省允许（老版本对端没有只读策略）。 */
    writeAllowed?: boolean;
    /** 删除/上传完成后递增：已加载的层重新拉一次。 */
    refreshSignal?: number;
  } = $props();

  let expanded = $state(false);
  let children = $state<TreeEntry[]>([]);
  let visibleCount = $state(TREE_PAGE_SIZE);
  const shownChildren = $derived(children.slice(0, visibleCount));
  const remainingChildren = $derived(Math.max(0, children.length - visibleCount));
  let loaded = $state(false);
  let loading = $state(false);
	let error = $state<string | null>(null);
	let pressing = $state(false);
	const treeKey = $derived(peerTreeKey(peerId, shareId, path));

  const press = createLongPress(() => {
    pressing = false;
    store.openSheet({
      kind: "browseEntryActions",
      peerId,
      shareId,
      path,
      name,
      isDir,
      size: size ?? 0,
      writeAllowed,
    });
  });

  // 文件行的右侧不再放下载环：点整行就是下载/打开，行内容留给名称与大小/日期。
  // 桌面端 TreeNode 也没有行尾下载按钮，这里保持同一套布局。
  function childPath(childName: string): string {
    return path ? `${path}/${childName}` : childName;
  }

	/** 本节点这一层：共享项根由服务端按 shareId 返回，子层按共享项内相对路径取。 */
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
			children = await loadTree(key, () => peerTree(peerId, shareId, path), { force });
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
		if (!isDir || unavailable || loaded || loading || prefetchTimer !== null) return;
		prefetchTimer = setTimeout(() => {
			prefetchTimer = null;
			if (loaded || loading) return;
			cancelPrefetch?.();
			cancelPrefetch = prefetchTree(treeKey, () => peerTree(peerId, shareId, path));
		}, PREFETCH_DELAY_MS);
	}

	onDestroy(() => {
		clearScheduledPrefetch();
		cancelPrefetch?.();
		cancelPrefetch = null;
	});

  function toggle(): void {
    if (!isDir || unavailable) return;
    if (!expanded) {
      expanded = true;
      if (!loaded && !loading) void loadChildren();
      return;
    }
    expanded = false;
  }

  function showMore(): void {
    visibleCount = Math.min(children.length, visibleCount + TREE_PAGE_SIZE);
  }

  /** 短按：目录展开/收起，文件走下载 / 打开逻辑。 */
  async function activate(): Promise<void> {
    if (press.consumed()) return;
    if (unavailable) {
      store.toast(t("路径不可用，已暂停对外共享"));
      return;
    }
    if (isDir) {
      toggle();
      return;
    }
    await store.activateBrowseEntry(shareId, path, name, size);
  }

  /**
   * 子项与桌面 `TreeNode` 同一套树几何：每层 16u，箭头绝对定位在左侧留白里，不占内容流。
   * 第 1 层图标起点 28u + 16u = 44u，正好对齐共享项根行的文件块左缘。
   */
  function indent(depth: number): string {
    return `--chev-left:calc(${6 + depth * 16} * var(--u));padding-left:calc(${28 + depth * 16} * var(--u))`;
  }

  /** 加载/错误/空目录这些没有文件图标的行：与同层子项的图标左缘保持同一视觉缩进。 */
  function statusIndent(depth: number): string {
    return `padding-left:calc(${28 + depth * 16} * var(--u))`;
  }

  /** 根节点是 PeerShareItem，子节点是 TreeEntry；子项文件给大小，目录只给时间（与桌面一致）。 */
  function entryBaseMeta(entry: TreeEntry): string {
    return entry.isDir ? "" : formatFileSize(entry.size);
  }

  // 删除/上传后只重拉已加载过的层；没展开过的下次展开时自然读到新内容。
  $effect(() => {
    const signal = refreshSignal;
    if (signal === 0) return;
	untrack(() => {
		if (isDir && loaded) {
			clearScheduledPrefetch();
			void loadChildren(true);
		}
	});
  });
</script>

<div class="noderow" class:is-unavailable={unavailable}>
  <button
    class="node"
    class:root={level === 0}
    class:open={expanded}
    class:is-pressing={pressing}
    type="button"
    style={level > 0 ? indent(level) : undefined}
    aria-expanded={isDir && !unavailable ? expanded : undefined}
    onpointerdown={(e) => { pressing = true; press.start(e); }}
    onpointermove={(e) => press.move(e)}
    onpointerup={() => { pressing = false; press.end(); }}
	onpointercancel={() => { pressing = false; press.end(); }}
	onpointerleave={() => { pressing = false; press.end(); clearScheduledPrefetch(); }}
	onpointerenter={(e) => { if (e.pointerType === "mouse") schedulePrefetch(); }}
	oncontextmenu={(e) => e.preventDefault()}
	onfocus={schedulePrefetch}
	onblur={clearScheduledPrefetch}
	onclick={() => void activate()}
  >
    <span class="chev" aria-hidden="true">
      {#if isDir && !unavailable}<Icon name="chev" />{/if}
    </span>
    <span class="ntile material" class:folder={isDir && !unavailable} class:is-unavailable={unavailable}>
      {#if unavailable}
        <Icon name="warning" cls="ic" />
      {:else}
        <FileIcon name={name} isDir={isDir} size={level === 0 ? "calc(20 * var(--u))" : "calc(14 * var(--u))"} />
      {/if}
    </span>
    <span class="fmain">
      <!-- svelte-ignore a11y_click_events_have_key_events -->
      <!-- svelte-ignore a11y_no_static_element_interactions -->
      <span class="fname2" onclick={(e) => handleNameTipClick(e, name)}>{name}</span>
      {#if meta || time || (level === 0 && !writeAllowed)}
        <span class="fmeta">
          {#if meta}<span>{meta}</span>{/if}
          {#if time}{#if time.isDate}<span class="t-date">{time.text}</span>{:else}<span class="t-time">{time.text}</span>{/if}{/if}
          {#if level === 0 && !writeAllowed}<span class="ro-tag">{t("只读")}</span>{/if}
        </span>
      {/if}
    </span>
  </button>
  {#if isDir && !unavailable}
    <TreeCollapse open={expanded}>
      {#if loading}
        <div class="noderow">
          <div class="node" style={statusIndent(level + 1)}>
            <span class="fname2" style="color:var(--muted)">{t("加载中…")}</span>
          </div>
        </div>
      {:else if error}
        <div class="noderow">
          <div class="node tree-err" style={statusIndent(level + 1)}>
            <span class="fname2">{t("读取目录失败")}</span>
            <button class="btn btn-ghost btn-sm" type="button" onclick={() => void loadChildren(true)}>{t("重试")}</button>
          </div>
        </div>
      {:else if loaded && children.length === 0}
        <div class="noderow">
          <div class="node" style={statusIndent(level + 1)}>
            <span class="fname2" style="color:var(--muted)">{t("空目录")}</span>
          </div>
        </div>
      {:else if loaded}
        {#each shownChildren as child (child.name)}
          <BrowseTreeNode
            {peerId}
            {shareId}
            name={child.name}
            isDir={child.isDir}
            size={child.size}
            path={childPath(child.name)}
            level={level + 1}
            meta={entryBaseMeta(child)}
            time={formatTreeTime(child.modified)}
            {writeAllowed}
            {refreshSignal}
          />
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
  {/if}
</div>
