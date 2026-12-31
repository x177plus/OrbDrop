<script lang="ts">
  import { onMount } from "svelte";
  import Sheet from "../components/Sheet.svelte";
  import Icon from "$lib/components/Icon.svelte";
  import FileIcon from "$lib/components/FileIcon.svelte";
  import EmptyState from "$lib/components/EmptyState.svelte";
  import * as api from "$lib/api";
  import * as store from "../store.svelte";
  import * as shares from "$lib/stores/shares.svelte";
  import * as devices from "$lib/stores/devices.svelte";
  import { getLocale, t } from "$lib/i18n.svelte";
  import { formatFileSize } from "$lib/types";
  import type { ShareTrashItem, ShareTrashList } from "$lib/types";
  import {
    canRestoreTrashItem,
    groupTrashEntries,
    trashItemName,
    trashOpLabel,
    trashRetentionText,
    trashUsageTotals,
  } from "$lib/shareTrash";

  /**
   * 共享项回收站（移动端底部 sheet）。
   *
   * `shareId = null` = 全局回收站（设置 →「查看全部」），跨共享项分组列出，含已移除共享项；
   * `relPath` 非空 = 共享树内「历史版本」，只筛该相对路径的快照。
   */
  let {
    shareId = null,
    relPath = null,
    name = "",
    onClose,
  }: {
    shareId?: string | null;
    relPath?: string | null;
    name?: string;
    onClose: () => void;
  } = $props();

  let list = $state<ShareTrashList | null>(null);
  let loading = $state(true);
  let error = $state<string | null>(null);
  let busyId = $state<string | null>(null);
  let clearing = $state(false);
  let seq = 0;

  async function refresh(): Promise<void> {
    const id = ++seq;
    error = null;
    try {
      const res = await api.listShareTrash(shareId ?? null, relPath ?? null);
      if (id === seq) {
        list = res;
        loading = false;
      }
    } catch (e) {
      if (id === seq) {
        error = e instanceof Error ? e.message : String(e);
        loading = false;
      }
    }
  }

  onMount(() => {
    void refresh();
  });

  async function reloadList(): Promise<void> {
    try {
      const res = await api.listShareTrash(shareId ?? null, relPath ?? null);
      list = res;
    } catch (e) {
      store.failed(t("读取回收站"), e);
    }
  }

  const entries = $derived(list?.entries ?? []);
  const shareName = $derived(
    name || shares.getShares().find((s) => s.id === shareId)?.name || entries[0]?.shareName || t("共享项"),
  );
  const title = $derived(shareId ? t("共享项回收站 · {name}", { name: shareName }) : t("共享项回收站"));
  const usage = $derived(trashUsageTotals(list, shareId ?? null, entries));
  const scopedCount = $derived(usage.count);
  const scopedBytes = $derived(usage.bytes);
  const retentionText = $derived(trashRetentionText(list?.retentionDays ?? 0, t));
  const groups = $derived(shareId ? null : groupTrashEntries(entries));

  function when(at: number): string {
    const date = new Date(at);
    try {
      return date.toLocaleString(getLocale());
    } catch {
      return date.toLocaleString();
    }
  }

  function actorLabel(entry: ShareTrashItem): string {
    if (entry.source === "local") return entry.actorName || t("本机");
    return devices.peerShortName(entry.actorId, entry.actorName);
  }

  function itemName(entry: ShareTrashItem): string {
    return trashItemName(entry, t("共享项"));
  }

  async function restoreEntry(entry: ShareTrashItem): Promise<void> {
    if (!canRestoreTrashItem(entry)) {
      store.toast(t("共享项已移除或路径不可用，只能另存为"));
      return;
    }
    busyId = entry.id;
    try {
      let result = await api.restoreShareTrash(entry.id, false);
      if (result.status === "conflict") {
        const ok = await store.confirmAction({
          title: t("覆盖原位置"),
          desc: entry.isDir
            ? t("原位置已存在同名文件夹「{name}」。继续恢复将覆盖它（覆盖前会再留一份快照）。", { name: itemName(entry) })
            : t("原位置已存在同名文件「{name}」。继续恢复将覆盖它（覆盖前会再留一份快照）。", { name: itemName(entry) }),
          confirmLabel: t("覆盖恢复"),
          danger: true,
        });
        if (!ok) return;
        result = await api.restoreShareTrash(entry.id, true);
      }
      if (result.status === "restored") {
        store.toast(t("已恢复「{name}」", { name: itemName(entry) }), "check");
        document.dispatchEvent(new CustomEvent("od:local-tree-changed", { detail: { shareId: entry.shareId } }));
        await reloadList();
      }
    } catch (e) {
      store.failed(t("恢复"), e);
    } finally {
      busyId = null;
    }
  }

  async function saveAsEntry(entry: ShareTrashItem): Promise<void> {
    busyId = entry.id;
    try {
      const base = itemName(entry);
      if (entry.isDir) {
        const zipPath = await api.exportShareTrashZip(entry.id);
        await store.saveToPhone(zipPath, `${base}.zip`);
      } else {
        await store.saveToPhone(entry.payloadPath, base);
      }
    } catch (e) {
      store.failed(t("另存失败"), e);
    } finally {
      busyId = null;
    }
  }

  async function removeEntry(entry: ShareTrashItem): Promise<void> {
    const ok = await store.confirmAction({
      title: t("删除快照"),
      desc: t("删除后这份快照无法恢复（原位置的文件不受影响）。"),
      confirmLabel: t("删除"),
      danger: true,
    });
    if (!ok) return;
    busyId = entry.id;
    try {
      await api.deleteShareTrash(entry.id);
      store.toast(t("已删除快照"), "trash");
      await reloadList();
    } catch (e) {
      store.failed(t("删除"), e);
    } finally {
      busyId = null;
    }
  }

  async function clearAll(): Promise<void> {
    if (!list || entries.length === 0) return;
    const ok = await store.confirmAction({
      title: shareId ? t("清空回收站") : t("清空全部"),
      desc: shareId
        ? t("将清空「{name}」的全部回收站快照，清空后无法恢复。", { name: shareName })
        : t("将清空全部共享项的回收站快照，清空后无法恢复。"),
      confirmLabel: t("清空"),
      danger: true,
    });
    if (!ok) return;
    clearing = true;
    try {
      const removed = await api.clearShareTrash(shareId ?? null);
      store.toast(removed > 0 ? t("已清空 {n} 条快照", { n: removed }) : t("回收站已经是空的"), "trash");
      await reloadList();
    } catch (e) {
      store.failed(t("清空"), e);
    } finally {
      clearing = false;
    }
  }
</script>

{#snippet trashRow(entry: ShareTrashItem)}
  <div class="trash-row">
    <span class="ftile material"><FileIcon name={itemName(entry)} isDir={entry.isDir} size="calc(21 * var(--u))" /></span>
    <div class="fmain trash-main">
      <span class="fname2 trash-name">{entry.relPath || entry.shareName}</span>
      <span class="hist-meta">
        <span class="hist-badge" class:mine={entry.op !== "delete"}>{trashOpLabel(entry.op, t)}</span>
        {#if !entry.shareExists}<span class="hist-badge">{t("共享项已移除")}</span>{/if}
        {#if entry.isDir}<span>{t("文件夹 · {n} 个文件", { n: entry.fileCount })}</span>{/if}
        <span>{formatFileSize(entry.size)}</span>
        <span>{actorLabel(entry)}</span>
      </span>
      <span class="hist-meta">
        <time class="hist-time">{when(entry.createdAt)}</time>
        {#if !entry.shareAvailable}
          <span class="trash-unavailable">{t("共享项已移除或路径不可用，只能另存为")}</span>
        {/if}
      </span>
      <span class="trash-actions">
        <button
          class="btn btn-primary btn-sm"
          type="button"
          disabled={!entry.shareAvailable || busyId === entry.id}
          onclick={() => void restoreEntry(entry)}
        >{t("恢复")}</button>
        <button
          class="btn btn-secondary btn-sm"
          type="button"
          disabled={busyId === entry.id}
          onclick={() => void saveAsEntry(entry)}
        >{t("另存为…")}</button>
        <button
          class="btn btn-ghost btn-sm trash-del"
          type="button"
          aria-label={t("删除快照")}
          disabled={busyId === entry.id}
          onclick={() => void removeEntry(entry)}
        ><Icon name="trash" /></button>
      </span>
    </div>
  </div>
{/snippet}

<Sheet
  title={title}
  desc={list
    ? `${t("{count} 项 · {used} / 上限 {max}", {
        count: scopedCount,
        used: formatFileSize(scopedBytes),
        max: formatFileSize(list.maxBytes),
      })} · ${retentionText}`
    : t("正在读取回收站…")}
  label={t("共享项回收站")}
  tall
  {onClose}
>
  {#if loading && !list}
    <p class="hist-note">{t("正在读取回收站…")}</p>
  {:else if error}
    <div class="trash-error">
      <p class="hist-error">{t("读取回收站失败：{error}", { error })}</p>
      <button class="btn btn-secondary btn-sm" type="button" onclick={() => void refresh()}>{t("重试")}</button>
    </div>
  {:else if entries.length === 0}
    <EmptyState
      framed={false}
      icon="trash"
      title={t("回收站是空的")}
      sub={t("共享项里的文件被覆盖或删除时，旧内容会保存在这里（只在本机，不同步给其他设备）。")}
    />
  {:else}
    {#if relPath}
      <p class="hist-note trash-filter">{t("仅显示：{path}", { path: relPath })}</p>
    {/if}
    <div class="trash-toolbar">
      <button class="btn btn-danger btn-sm" type="button" disabled={clearing} onclick={() => void clearAll()}>
        {shareId ? t("清空回收站") : t("清空全部")}
      </button>
    </div>
    {#if groups}
      {#each groups as group (group.shareId)}
        <section class="trash-group">
          <h4 class="trash-group-title">
            <span>{group.shareName}</span>
          </h4>
          <div class="card list">
            {#each group.entries as entry (entry.id)}
              {@render trashRow(entry)}
            {/each}
          </div>
        </section>
      {/each}
    {:else}
      <div class="card list">
        {#each entries as entry (entry.id)}
          {@render trashRow(entry)}
        {/each}
      </div>
    {/if}
  {/if}

  {#snippet foot()}
    <button class="btn btn-secondary" type="button" onclick={onClose}>{t("关闭")}</button>
  {/snippet}
</Sheet>

<style>
  .trash-toolbar { display: flex; justify-content: flex-end; }
  .trash-group { display: flex; flex-direction: column; gap: calc(6 * var(--u)); }
  .trash-group-title {
    margin: 0;
    display: flex;
    align-items: center;
    gap: calc(6 * var(--u));
    font-size: var(--fs-caption);
    color: var(--muted);
    word-break: break-all;
  }
  .trash-row {
    display: flex;
    align-items: flex-start;
    gap: calc(11 * var(--u));
    padding: calc(9 * var(--u)) calc(16 * var(--u));
  }
  .trash-row + .trash-row { border-top: 1px solid var(--line-soft); }
  .trash-main { gap: calc(3 * var(--u)); }
  .trash-name { font-family: var(--font-mono); font-size: var(--fs-caption); white-space: normal; word-break: break-all; }
  .trash-actions { display: flex; align-items: center; flex-wrap: wrap; gap: calc(6 * var(--u)); margin-top: calc(4 * var(--u)); }
  .trash-del { padding: 0 calc(8 * var(--u)); color: var(--muted); }
  .trash-unavailable { color: var(--warn); }
  .trash-error { display: flex; flex-direction: column; align-items: flex-start; gap: calc(8 * var(--u)); }
  .trash-filter { font-family: var(--font-mono); word-break: break-all; }
</style>
