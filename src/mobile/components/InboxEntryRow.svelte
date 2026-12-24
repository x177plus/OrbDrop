<script lang="ts">
  import { untrack } from "svelte";
  import Icon from "$lib/components/Icon.svelte";
  import TreeCollapse from "$lib/components/TreeCollapse.svelte";
  import * as api from "$lib/api";
  import * as store from "../store.svelte";
  import { createLongPress } from "../longPress";
  import { handleNameTipClick } from "../nameTip.svelte";
  import { receivedFileMeta, type InboxChild, type InboxEntry } from "$lib/types";
  import { TREE_PAGE_SIZE } from "$lib/treePage";
  import { t } from "$lib/i18n.svelte";
  import FileTile from "./FileTile.svelte";
  import InboxEntryRow from "./InboxEntryRow.svelte";

  type RowEntry = Pick<InboxEntry, "name" | "path" | "isDir" | "size" | "modified"> & {
    from?: string;
  };

  let {
    entry,
    sender = "",
    showSender = true,
    level = 0,
  }: {
    entry: RowEntry;
    /** 顶层收件行的发送方（子项不显示发送方）。 */
    sender?: string;
    showSender?: boolean;
    level?: number;
  } = $props();

  let expanded = $state(false);
  let children = $state<InboxChild[]>([]);
  let visibleCount = $state(TREE_PAGE_SIZE);
  let loaded = $state(false);
  let loading = $state(false);
  let error = $state<string | null>(null);
  let pressing = $state(false);

  const shownChildren = $derived(children.slice(0, visibleCount));
  const remainingChildren = $derived(Math.max(0, children.length - visibleCount));

  /** 嵌套项与桌面 `InboxTreeNode` 同一套几何：每层 16u，箭头绝对定位在左侧留白里。 */
  function indent(depth: number): string {
    return `--chev-left:calc(${6 + depth * 16} * var(--u));padding-left:calc(${28 + depth * 16} * var(--u))`;
  }

  function statusIndent(depth: number): string {
    return `padding-left:calc(${28 + depth * 16} * var(--u))`;
  }

  const press = createLongPress(() => {
    pressing = false;
    store.openSheet({
      kind: "fileActions",
      entry: {
        name: entry.name,
        path: entry.path,
        isDir: entry.isDir,
        size: entry.size,
        modified: entry.modified,
        from: showSender ? (entry.from ?? "") : "",
      },
    });
  });

  async function loadChildren(force = false): Promise<void> {
    if (loading) return;
    if (loaded && !force) return;
    loading = true;
    error = null;
    try {
      children = await api.listInboxChildren(entry.path);
      if (!loaded) visibleCount = TREE_PAGE_SIZE;
      loaded = true;
    } catch (e) {
      error = e instanceof Error ? e.message : String(e);
    } finally {
      loading = false;
    }
  }

  async function toggle(): Promise<void> {
    if (!entry.isDir) return;
    const next = !expanded;
    expanded = next;
    if (next && !loaded && !loading) await loadChildren();
  }

  async function activate(): Promise<void> {
    if (press.consumed()) return;
    if (entry.isDir) {
      await toggle();
      return;
    }
    try {
      await api.openPath(entry.path);
    } catch (e) {
      store.failed(t("打开"), e);
    }
  }

  // 删除/刷新收件目录后，已经展开过的子层跟着重拉。
  $effect(() => {
    const rev = store.getInboxRevision();
    if (rev === 0 || !entry.isDir || !loaded) return;
    untrack(() => {
      void loadChildren(true);
    });
  });

  function metaText(): string {
    return receivedFileMeta(showSender ? sender : "", entry.isDir, entry.size, entry.modified);
  }
</script>

<div class="inbox-node" class:nested={level > 0}>
  <button
    class="frow inbox-row"
    class:is-pressing={pressing}
    type="button"
    style={level > 0 ? indent(level) : undefined}
    aria-expanded={entry.isDir ? expanded : undefined}
    onpointerdown={(e) => { pressing = true; press.start(e); }}
    onpointermove={(e) => press.move(e)}
    onpointerup={() => { pressing = false; press.end(); }}
    onpointercancel={() => { pressing = false; press.end(); }}
    onpointerleave={() => { pressing = false; press.end(); }}
    oncontextmenu={(e) => e.preventDefault()}
    onclick={() => void activate()}
  >
    <span class="inbox-chev" class:open={expanded} aria-hidden="true">
      {#if entry.isDir}<Icon name="chev" />{/if}
    </span>
    <FileTile
      name={entry.name}
      isDir={entry.isDir}
      path={entry.path}
      version={`${entry.size}:${entry.modified}`}
    />
    <span class="fmain">
      <!-- svelte-ignore a11y_click_events_have_key_events -->
      <!-- svelte-ignore a11y_no_static_element_interactions -->
      <span class="fname2" onclick={(e) => handleNameTipClick(e, entry.name)}>{entry.name}</span>
      <span class="fmeta">{metaText()}</span>
    </span>
  </button>
  {#if entry.isDir}
    <TreeCollapse open={expanded}>
      <div class="inbox-children">
        {#if loading}
          <div class="noderow">
            <div class="node inbox-status" style={statusIndent(level + 1)}>{t("加载中…")}</div>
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
            <div class="node inbox-status" style={statusIndent(level + 1)}>{t("空目录")}</div>
          </div>
        {:else if loaded}
          {#each shownChildren as child (child.path)}
            <InboxEntryRow
              entry={child}
              sender=""
              showSender={false}
              level={level + 1}
            />
          {/each}
          {#if remainingChildren > 0}
            <div class="noderow">
              <div class="node tree-more" style={statusIndent(level + 1)}>
                <button
                  class="btn btn-ghost btn-sm tree-more-btn"
                  type="button"
                  onclick={() => (visibleCount = Math.min(children.length, visibleCount + TREE_PAGE_SIZE))}
                >
                  {t("显示更多（还有 {n} 项）", { n: remainingChildren })}
                </button>
              </div>
            </div>
          {/if}
        {/if}
      </div>
    </TreeCollapse>
  {/if}
</div>
