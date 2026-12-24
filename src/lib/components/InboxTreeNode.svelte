<script lang="ts">
  import { tick, untrack } from 'svelte';
  import Icon from '$lib/components/Icon.svelte';
  import FileIcon from '$lib/components/FileIcon.svelte';
  import TreeCollapse from '$lib/components/TreeCollapse.svelte';
  import InboxTreeNode from './InboxTreeNode.svelte';
  import { fsList, openPath } from '$lib/api';
  import { receivedFileMeta, type FsEntry } from '$lib/types';
  import { t } from '$lib/i18n.svelte';
  import { isKeyboardClick } from '$lib/keyboard';
  import { TREE_PAGE_SIZE, autoMore } from '$lib/treePage';

  let {
    entry,
    sender = '',
    showSender = true,
    compact = false,
    level = 0,
    refreshSignal = 0,
    onToast,
  }: {
    entry: FsEntry & { modified?: number };
    sender?: string;
    showSender?: boolean;
    /** 嵌套树行用紧凑图标；顶层收件行仍使用 38px 文件块。 */
    compact?: boolean;
    /** 树层级：顶层为 0，子项逐层 +1（方向键左右移动用）。 */
    level?: number;
    refreshSignal?: number;
    onToast: (msg: string) => void;
  } = $props();

  /** 图片缩略图的缓存版本：大小和修改时间任一变了就重读（同名覆盖不画旧图）。 */
  const thumbVersion = $derived(`${entry.size}:${entry.modified ?? ''}`);
  let expanded = $state(false);
  let children = $state<FsEntry[]>([]);
  let visibleCount = $state(TREE_PAGE_SIZE);
  let loaded = $state(false);
  let loading = $state(false);
  let error = $state<string | null>(null);
  let moreButton = $state<HTMLButtonElement | null>(null);

  const shownChildren = $derived(children.slice(0, visibleCount));
  const remainingChildren = $derived(Math.max(0, children.length - visibleCount));

  async function loadChildren(): Promise<void> {
    loading = true;
    error = null;
    try {
      const listing = await fsList(entry.path);
      children = listing.entries
        .slice()
        .sort((a, b) => Number(b.isDir) - Number(a.isDir) || a.name.localeCompare(b.name));
      if (!loaded) visibleCount = TREE_PAGE_SIZE;
      loaded = true;
    } catch (e) {
      error = e instanceof Error ? e.message : String(e);
    } finally {
      loading = false;
    }
  }

  function toggle(): void {
    if (!entry.isDir) return;
    if (!expanded) {
      expanded = true;
      if (!loaded && !loading) void loadChildren();
      return;
    }
    expanded = false;
  }

  async function showMore(): Promise<void> {
    const button = moreButton;
    const scope = button?.closest('.ua-inbox-children') ?? null;
    const hadFocus = button !== null && document.activeElement === button;
    const start = visibleCount;
    visibleCount = Math.min(children.length, visibleCount + TREE_PAGE_SIZE);
    if (!hadFocus || !scope) return;
    await tick();
    const rows = scope.querySelectorAll<HTMLElement>(`[data-roving-level="${level + 1}"]`);
    rows[start]?.focus();
  }

  async function openFile(): Promise<void> {
    if (entry.isDir) return;
    try {
      await openPath(entry.path);
    } catch (e) {
      onToast(e instanceof Error ? e.message : String(e));
    }
  }

  /** 收件树行主动作：目录展开/收起；文件用系统默认程序打开。 */
  function activateRow(): void {
    if (entry.isDir) void toggle();
    else void openFile();
  }

  function rowDblClick(e: MouseEvent): void {
    if ((e.target as HTMLElement | null)?.closest('.ua-rowchev')) return;
    activateRow();
  }

  /** 键盘激活整行按钮（`detail === 0`）：鼠标单击仍留给双击手势。 */
  function rowOpenClick(e: MouseEvent): void {
    if (!isKeyboardClick(e)) return;
    e.preventDefault();
    e.stopPropagation();
    activateRow();
  }

  function openCtx(e: MouseEvent): void {
    e.preventDefault();
    e.stopPropagation();
    document.dispatchEvent(new CustomEvent('od:ctx', {
      detail: {
        x: e.clientX,
        y: e.clientY,
        kind: 'inbox',
        path: entry.path,
        name: entry.name,
        isDir: entry.isDir,
        size: entry.size,
      },
    }));
  }

  // 与文件页的刷新序号同步：已经展开过的子层重拉，但不要把 loaded 读进依赖，
  // 否则 loadChildren 自己写状态又会把 effect 叫醒。
  $effect(() => {
    const signal = refreshSignal;
    if (!signal) return;
    untrack(() => {
      if (loaded) void loadChildren();
    });
  });
</script>

{#if entry.isDir}
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div
    class="ua-received ua-inbox-node"
    title={t('双击展开「{name}」', { name: entry.name })}
    ondblclick={rowDblClick}
    oncontextmenu={openCtx}
  >
    <!-- svelte-ignore a11y_click_events_have_key_events a11y_no_static_element_interactions -->
    <span
      class="ua-rowchev"
      class:open={expanded}
      aria-hidden="true"
      onclick={(e) => { e.stopPropagation(); void toggle(); }}
    >
      <Icon name="chev" />
    </span>
    <button
      class="row-open"
      type="button"
      tabindex="-1"
      data-roving-row
      data-roving-level={level}
      data-drag-handle
      aria-expanded={expanded}
      onclick={rowOpenClick}
    >
      {#if compact}
        <span class="f-icon"><FileIcon name={entry.name} isDir size={14} /></span>
      {:else}
        <span class="ua-filetile material folder"><FileIcon name={entry.name} isDir size={20} /></span>
      {/if}
      <span class="ua-rowmain">
        <span class="ua-rowtitle">{entry.name}</span>
        <span class="ua-rowsub">
          {receivedFileMeta(showSender ? sender : '', entry.isDir, entry.size, entry.modified)}
        </span>
      </span>
    </button>
  </div>
  <TreeCollapse open={expanded}>
    <div class="ua-inbox-children">
      {#if loading}
        <div class="ua-inbox-status">{t('加载中…')}</div>
      {:else if error}
        <div class="ua-inbox-status tree-err">
          <span>{t('读取目录失败')}</span>
          <button class="btn btn-ghost btn-sm" type="button" onclick={() => void loadChildren()}>{t('重试')}</button>
        </div>
      {:else if loaded && children.length === 0}
        <div class="ua-inbox-status">{t('空目录')}</div>
      {:else if loaded}
        {#each shownChildren as child (child.path)}
          <InboxTreeNode entry={child} {sender} showSender={false} compact level={level + 1} {refreshSignal} {onToast} />
        {/each}
        {#if remainingChildren > 0}
          <div class="ua-inbox-status ua-inbox-more">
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
    </div>
  </TreeCollapse>

{:else}
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div
    class="ua-received ua-inbox-node"
    title={t('双击打开「{name}」', { name: entry.name })}
    ondblclick={rowDblClick}
    oncontextmenu={openCtx}
  >
    <button
      class="row-open"
      type="button"
      tabindex="-1"
      data-roving-row
      data-roving-level={level}
      data-drag-handle
      onclick={rowOpenClick}
    >
      {#if compact}
        <span class="f-icon"><FileIcon name={entry.name} isDir={false} size={14} path={entry.path} version={thumbVersion} /></span>
      {:else}
        <span class="ua-filetile material"><FileIcon name={entry.name} isDir={false} size={20} path={entry.path} version={thumbVersion} /></span>
      {/if}
      <span class="ua-rowmain">
        <span class="ua-rowtitle">{entry.name}</span>
        <span class="ua-rowsub">
          {receivedFileMeta(showSender ? sender : '', entry.isDir, entry.size, entry.modified)}
        </span>
      </span>
    </button>
  </div>
{/if}
