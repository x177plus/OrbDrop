<script lang="ts">
  import Icon from "$lib/components/Icon.svelte";
  import FileIcon from "$lib/components/FileIcon.svelte";
  import DownloadRing from "./DownloadRing.svelte";
  import TreeCollapse from "$lib/components/TreeCollapse.svelte";

  import * as store from "../store.svelte";
  import { peerTree } from "$lib/api";
  import { formatFileSize, formatTreeTime, type TreeEntry, type TreeTimeDisplay } from "$lib/types";
  import { t } from "$lib/i18n.svelte";
  import { handleNameTipClick } from "../nameTip.svelte";
  import BrowseTreeNode from "./BrowseTreeNode.svelte";
  import { createLongPress } from "../longPress";
  import { untrack } from "svelte";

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
  let loaded = $state(false);
  let loading = $state(false);
  let error = $state<string | null>(null);
  let pressing = $state(false);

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

  const dl = $derived(store.browseDownloadOf(shareId, path));

  function childPath(childName: string): string {
    return path ? `${path}/${childName}` : childName;
  }

  /** 本节点这一层：共享项根由服务端按 shareId 返回，子层按共享项内相对路径取。 */
  async function loadChildren(): Promise<void> {
    loading = true;
    error = null;
    try {
      children = await peerTree(peerId, shareId, path);
      loaded = true;
    } catch (e) {
      error = e instanceof Error ? e.message : String(e);
    } finally {
      loading = false;
    }
  }

  function toggle(): void {
    if (!isDir || unavailable) return;
    if (!expanded) {
      expanded = true;
      if (!loaded && !loading) void loadChildren();
      return;
    }
    expanded = false;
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
   * 缩进按深度算（16 + depth * 20，单位 `--u`）：宽视口上整列一起放大时层级不能挤平。
   * 基准 16u 与根行 `.lrow` 的横向内边距一致；节点本身始终带一颗 16u 箭头槽（11u gap），
   * 文件图标与共享项根那一行对齐。
   */
  function indent(depth: number): string {
    return `padding-left:calc(${16 + depth * 20} * var(--u))`;
  }

  /** 加载/错误/空目录这些没有文件图标的行：与同层子项的图标左缘保持同一视觉缩进。 */
  function statusIndent(depth: number): string {
    return `padding-left:calc(${16 + 27 + depth * 20} * var(--u))`;
  }

  /** 根节点是 PeerShareItem，子节点是 TreeEntry；子项的 meta 只放大小/文件夹，时间单独渲染成标签。 */
  function entryBaseMeta(entry: TreeEntry): string {
    return entry.isDir ? t("文件夹") : formatFileSize(entry.size);
  }

  // 删除/上传后只重拉已加载过的层；没展开过的下次展开时自然读到新内容。
  $effect(() => {
    const signal = refreshSignal;
    if (signal === 0) return;
    untrack(() => {
      if (isDir && loaded) void loadChildren();
    });
  });
</script>

<div class="noderow" class:has-dl={!unavailable && !isDir} class:is-unavailable={unavailable}>
  <button
    class="node"
    class:open={expanded}
    class:is-pressing={pressing}
    type="button"
    style={indent(level)}
    aria-expanded={isDir && !unavailable ? expanded : undefined}
    onpointerdown={(e) => { pressing = true; press.start(e); }}
    onpointermove={(e) => press.move(e)}
    onpointerup={() => { pressing = false; press.end(); }}
    onpointercancel={() => { pressing = false; press.end(); }}
    onpointerleave={() => { pressing = false; press.end(); }}
    oncontextmenu={(e) => e.preventDefault()}
    onclick={() => void activate()}
  >
    <span class="chev" aria-hidden="true">
      {#if isDir && !unavailable}<Icon name="chev" />{/if}
    </span>
    <span class="ntile material" class:folder={isDir && !unavailable} class:is-unavailable={unavailable}>
      {#if unavailable}
        <Icon name="warning" cls="ic" />
      {:else}
        <FileIcon name={name} isDir={isDir} size="calc(19 * var(--u))" />
      {/if}
    </span>
    <span class="fmain">
      <!-- svelte-ignore a11y_click_events_have_key_events -->
      <!-- svelte-ignore a11y_no_static_element_interactions -->
      <span class="fname2" onclick={(e) => handleNameTipClick(e, name)}>{name}</span>
      <span class="fmeta">
        <span>{meta}</span>
        {#if time}{#if time.isDate}<span class="t-date">{time.text}</span>{:else}<span class="t-time">{time.text}</span>{/if}{/if}
        {#if level === 0 && !writeAllowed}<span class="ro-tag">{t("只读")}</span>{/if}
      </span>
    </span>
  </button>
  {#if !isDir && !unavailable}
    <DownloadRing
      status={dl?.status ?? "idle"}
      received={dl?.received ?? 0}
      total={dl?.total ?? 0}
      error={dl?.error ?? null}
      name={name}
      onToggle={() => void store.toggleBrowseDownload(shareId, path, name, size)}
    />
  {/if}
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
            <button class="btn btn-ghost btn-sm" type="button" onclick={() => void loadChildren()}>{t("重试")}</button>
          </div>
        </div>
      {:else if loaded && children.length === 0}
        <div class="noderow">
          <div class="node" style={statusIndent(level + 1)}>
            <span class="fname2" style="color:var(--muted)">{t("空目录")}</span>
          </div>
        </div>
      {:else if loaded}
        {#each children as child (child.name)}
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
      {/if}
    </TreeCollapse>
  {/if}
</div>
