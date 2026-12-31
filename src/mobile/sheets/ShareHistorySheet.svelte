<script lang="ts">
  import { onMount, untrack } from "svelte";
  import Sheet from "../components/Sheet.svelte";
  import Icon from "$lib/components/Icon.svelte";
  import * as api from "$lib/api";
  import * as devices from "$lib/stores/devices.svelte";
  import { getLocale, t } from "$lib/i18n.svelte";
  import type { ShareUpdateEntry } from "$lib/types";

  let {
    peerId,
    shareId,
    path,
    name,
    isDir,
    onClose,
  }: {
    peerId: string | null;
    shareId: string;
    path: string;
    name: string;
    isDir: boolean;
    onClose: () => void;
  } = $props();

  interface HistoryParent {
    path: string;
    title: string;
  }

  interface HistoryView {
    title: string;
    path: string;
    isDir: boolean;
    parent: HistoryParent | null;
    entries: ShareUpdateEntry[];
    loading: boolean;
    error: string | null;
  }

  let view = $state<HistoryView>(untrack(() => ({
    title: name,
    path,
    isDir,
    parent: null,
    entries: [] as ShareUpdateEntry[],
    loading: true,
    error: null as string | null,
  })));
  let seq = 0;

  async function load(next: HistoryView): Promise<void> {
    const id = ++seq;
    try {
      const entries = await api.shareUpdateHistory(peerId, shareId, next.path, next.isDir);
      if (id === seq) view = { ...next, entries, loading: false, error: null };
    } catch (e) {
      if (id === seq) view = { ...next, entries: [], loading: false, error: String(e) };
    }
  }

  onMount(() => {
    void load(view);
  });

  async function openFile(filePath: string, fileName: string): Promise<void> {
    const parent = view.isDir ? { path: view.path, title: view.title } : view.parent;
    const next: HistoryView = {
      ...view,
      title: fileName,
      path: filePath,
      isDir: false,
      parent,
      entries: [],
      loading: true,
      error: null,
    };
    view = next;
    await load(next);
  }

  async function back(): Promise<void> {
    const parent = view.parent;
    if (!parent) return;
    const next: HistoryView = {
      ...view,
      title: parent.title,
      path: parent.path,
      isDir: true,
      parent: null,
      entries: [],
      loading: true,
      error: null,
    };
    view = next;
    await load(next);
  }

  const latestMine = $derived(view.entries.find((entry) => entry.mine));
  const latestPeer = $derived(view.entries.find((entry) => !entry.mine));

  function when(at: number): string {
    const date = new Date(at);
    try {
      return date.toLocaleString(getLocale());
    } catch {
      return date.toLocaleString();
    }
  }

  function actorLabel(entry: ShareUpdateEntry): string {
    if (entry.mine) return entry.actorName || t("本机");
    return devices.peerShortName(entry.actorId, entry.actorName);
  }

  function kindLabel(kind: string): string {
    if (kind === "created") return t("新建");
    if (kind === "deleted") return t("删除");
    if (kind === "restored") return t("恢复");
    return t("修改");
  }

  function fileName(filePath: string): string {
    const at = filePath.lastIndexOf("/");
    return at >= 0 ? filePath.slice(at + 1) : filePath;
  }

  function openFileHistory(filePath: string): void {
    void openFile(filePath, fileName(filePath));
  }
</script>

{#snippet metaLine(entry: ShareUpdateEntry)}
  <span class="hist-meta">
    <span class="hist-badge" class:mine={entry.mine}>{entry.mine ? t("本机") : t("对端")}</span>
    <span>{actorLabel(entry)}</span>
    <span class="hist-kind">{kindLabel(entry.kind)}</span>
    <time class="hist-time">{when(entry.at)}</time>
  </span>
{/snippet}

{#snippet headBack()}
  {#if view.parent}
    <button class="hist-head-back" type="button" onclick={() => void back()}>
      <Icon name="back" />{t("返回目录")}
    </button>
  {/if}
{/snippet}

<Sheet
  title={view.title}
  desc={view.path || t("共享项根目录")}
  headAction={view.parent ? headBack : undefined}
  label={t("更新记录")}
  tall
  {onClose}
>

  {#if view.loading}
    <p class="hist-note">{t("正在读取更新记录…")}</p>
  {:else if view.error}
    <p class="hist-error">{view.error}</p>
  {:else if view.entries.length === 0}
    <p class="hist-note">{t("还没有更新记录")}</p>
  {:else if view.isDir}
    <p class="hist-note">{t("显示有变化的文件（每个文件的最新一条）")}</p>
    <div class="card list hist-list">
      {#each view.entries as entry (entry.path)}
        <button class="frow hist-file-row" type="button" onclick={() => openFileHistory(entry.path)}>
          <span class="fmain">
            <span class="fname2 hist-path">{entry.path}</span>
            {@render metaLine(entry)}
          </span>
        </button>
      {/each}
    </div>
  {:else}
    <div class="hist-summary">
      <div class="hist-card">
        <span class="hist-label">{t("本机最近更新")}</span>
        {#if latestMine}
          <time class="hist-time hist-card-time">{when(latestMine.at)}</time>
          <span>{actorLabel(latestMine)} · {kindLabel(latestMine.kind)}</span>
        {:else}
          <span class="hist-empty">{t("暂无")}</span>
        {/if}
      </div>
      <div class="hist-card">
        <span class="hist-label">{t("对端最近更新")}</span>
        {#if latestPeer}
          <time class="hist-time hist-card-time">{when(latestPeer.at)}</time>
          <span>{actorLabel(latestPeer)} · {kindLabel(latestPeer.kind)}</span>
        {:else}
          <span class="hist-empty">{t("暂无")}</span>
        {/if}
      </div>
    </div>
    <div class="card list hist-list">
      {#each view.entries as entry, index (entry.at + entry.path + entry.actorId)}
        <div class="hist-entry" class:latest={index === 0}>
          {@render metaLine(entry)}
        </div>
      {/each}
    </div>
  {/if}

  {#snippet foot()}
    <button class="btn btn-secondary" type="button" onclick={onClose}>{t("关闭")}</button>
  {/snippet}
</Sheet>
