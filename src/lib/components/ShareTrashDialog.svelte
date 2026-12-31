<script lang="ts">
  import ModalDialog from './ModalDialog.svelte';
  import ConfirmDialog from './ConfirmDialog.svelte';
  import FileIcon from './FileIcon.svelte';
  import Icon from './Icon.svelte';
  import { open as openDialog, save as saveDialog } from '@tauri-apps/plugin-dialog';
  import { getLocale, t } from '$lib/i18n.svelte';
  import { formatFileSize } from '$lib/types';
  import type { ShareTrashItem, ShareTrashList } from '$lib/types';
  import { peerShortName } from '$lib/stores/devices.svelte';
  import {
    canRestoreTrashItem,
    groupTrashEntries,
    trashItemName,
    trashOpLabel,
    trashRetentionText,
    trashUsageTotals,
  } from '$lib/shareTrash';
  import {
    clearShareTrash,
    deleteShareTrash,
    exportShareTrash,
    listShareTrash,
    restoreShareTrash,
  } from '$lib/api';

  /**
   * 共享项回收站弹窗（本机唯一可见）。
   *
   * - `shareId = null`：全局回收站（设置 →「查看全部…」），跨共享项分组列出，含已移除共享项；
   * - `shareId = Some`：某个共享项的回收站（本机共享项行右键「回收站…」）；
   * - `filterRelPath`：共享树内文件/文件夹右键「历史版本…」，只筛该相对路径的快照。
   */
  let {
    open,
    shareId = null,
    shareName = null,
    filterRelPath = null,
    onClose,
    onToast,
  }: {
    open: boolean;
    shareId?: string | null;
    shareName?: string | null;
    filterRelPath?: string | null;
    onClose: () => void;
    onToast: (msg: string) => void;
  } = $props();

  interface ConfirmState {
    title: string;
    message: string;
    confirmLabel: string;
    danger?: boolean;
    resolve: (ok: boolean) => void;
  }

  let list = $state<ShareTrashList | null>(null);
  let loading = $state(false);
  let error = $state<string | null>(null);
  let busyId = $state<string | null>(null);
  let clearing = $state(false);
  let confirmState = $state<ConfirmState | null>(null);
  let seq = 0;

  function askConfirm(opts: Omit<ConfirmState, 'resolve'>): Promise<boolean> {
    if (confirmState) {
      const prev = confirmState.resolve;
      confirmState = null;
      prev(false);
    }
    return new Promise((resolve) => {
      confirmState = { ...opts, resolve };
    });
  }

  function settleConfirm(ok: boolean) {
    const current = confirmState;
    confirmState = null;
    current?.resolve(ok);
  }

  async function refresh() {
    if (!open) return;
    const id = ++seq;
    loading = true;
    error = null;
    try {
      const res = await listShareTrash(shareId ?? null, filterRelPath ?? null);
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

  $effect(() => {
    if (!open) {
      seq += 1;
      list = null;
      error = null;
      confirmState = null;
      return;
    }
    // 依赖：打开、共享项、筛选路径变化都要重读。
    void shareId;
    void filterRelPath;
    void refresh();
  });

  const entries = $derived(list?.entries ?? []);
  const resolvedShareName = $derived(
    shareName || entries[0]?.shareName || t('共享项'),
  );
  const title = $derived(
    shareId ? t('共享项回收站 · {name}', { name: resolvedShareName }) : t('共享项回收站'),
  );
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
    if (entry.source === 'local') return entry.actorName || t('本机');
    return peerShortName(entry.actorId, entry.actorName);
  }

  function itemName(entry: ShareTrashItem): string {
    return trashItemName(entry, t('共享项'));
  }

  async function restoreEntry(entry: ShareTrashItem) {
    if (!canRestoreTrashItem(entry)) {
      onToast(t('共享项已移除或路径不可用，只能另存为'));
      return;
    }
    busyId = entry.id;
    try {
      let result = await restoreShareTrash(entry.id, false);
      if (result.status === 'conflict') {
        const ok = await askConfirm({
          title: t('覆盖原位置'),
          message: entry.isDir
            ? t('原位置已存在同名文件夹「{name}」。继续恢复将覆盖它（覆盖前会再留一份快照）。', { name: itemName(entry) })
            : t('原位置已存在同名文件「{name}」。继续恢复将覆盖它（覆盖前会再留一份快照）。', { name: itemName(entry) }),
          confirmLabel: t('覆盖恢复'),
          danger: true,
        });
        if (!ok) return;
        result = await restoreShareTrash(entry.id, true);
      }
      if (result.status === 'restored') {
        onToast(t('已恢复「{name}」', { name: itemName(entry) }));
        document.dispatchEvent(new CustomEvent('od:share-options-changed', {
          detail: { shareId: entry.shareId },
        }));
        document.dispatchEvent(new CustomEvent('od:local-tree-changed', {
          detail: { shareId: entry.shareId },
        }));
        await refresh();
      }
    } catch (e) {
      onToast(t('恢复失败：{error}', { error: e instanceof Error ? e.message : String(e) }));
    } finally {
      busyId = null;
    }
  }

  async function saveAsEntry(entry: ShareTrashItem) {
    busyId = entry.id;
    try {
      const name = itemName(entry);
      if (entry.isDir) {
        const dir = await openDialog({
          directory: true,
          multiple: false,
          title: t('选择保存目录'),
        });
        if (!dir || typeof dir !== 'string') return;
        const saved = await exportShareTrash(entry.id, dir);
        onToast(t('已另存到 {path}', { path: saved }));
      } else {
        const dest = await saveDialog({
          defaultPath: name,
          title: t('另存为'),
        });
        if (!dest) return;
        const saved = await exportShareTrash(entry.id, dest);
        onToast(t('已另存到 {path}', { path: saved }));
      }
    } catch (e) {
      onToast(t('另存失败：{error}', { error: e instanceof Error ? e.message : String(e) }));
    } finally {
      busyId = null;
    }
  }

  async function removeEntry(entry: ShareTrashItem) {
    const ok = await askConfirm({
      title: t('删除快照'),
      message: t('删除后这份快照无法恢复（原位置的文件不受影响）。'),
      confirmLabel: t('删除'),
      danger: true,
    });
    if (!ok) return;
    busyId = entry.id;
    try {
      await deleteShareTrash(entry.id);
      onToast(t('已删除快照'));
      await refresh();
    } catch (e) {
      onToast(t('删除失败：{error}', { error: e instanceof Error ? e.message : String(e) }));
    } finally {
      busyId = null;
    }
  }

  async function clearAll() {
    if (!list || entries.length === 0) return;
    const ok = await askConfirm({
      title: shareId ? t('清空回收站') : t('清空全部'),
      message: shareId
        ? t('将清空「{name}」的全部回收站快照，清空后无法恢复。', { name: resolvedShareName })
        : t('将清空全部共享项的回收站快照，清空后无法恢复。'),
      confirmLabel: t('清空'),
      danger: true,
    });
    if (!ok) return;
    clearing = true;
    try {
      const removed = await clearShareTrash(shareId ?? null);
      onToast(removed > 0 ? t('已清空 {n} 条快照', { n: removed }) : t('回收站已经是空的'));
      await refresh();
    } catch (e) {
      onToast(t('清空失败：{error}', { error: e instanceof Error ? e.message : String(e) }));
    } finally {
      clearing = false;
    }
  }
</script>

{#snippet entryRow(entry: ShareTrashItem)}
  <div class="trash-row">
    <span class="trash-ico">
      <FileIcon name={itemName(entry)} isDir={entry.isDir} size={18} />
    </span>
    <div class="trash-main">
      <div class="trash-name" title={entry.relPath || entry.shareName}>
        {entry.relPath || entry.shareName}
      </div>
      <div class="trash-meta">
        <span class="trash-tag" class:del={entry.op === 'delete'}>
          {trashOpLabel(entry.op, t)}
        </span>
        {#if !entry.shareExists}
          <span class="trash-tag warn">{t('共享项已移除')}</span>
        {/if}
        {#if entry.isDir}
          <span>{t('文件夹 · {n} 个文件', { n: entry.fileCount })}</span>
        {/if}
        <span>{formatFileSize(entry.size)}</span>
        <span>{actorLabel(entry)}</span>
        <time>{when(entry.createdAt)}</time>
      </div>
      {#if !entry.shareAvailable}
        <div class="trash-hint">{t('共享项已移除或路径不可用，只能另存为')}</div>
      {/if}
    </div>
    <div class="trash-actions">
      <button
        class="btn btn-primary btn-sm"
        type="button"
        disabled={!entry.shareAvailable || busyId === entry.id}
        title={!entry.shareAvailable ? t('共享项已移除或路径不可用，只能另存为') : undefined}
        onclick={() => void restoreEntry(entry)}
      >{t('恢复')}</button>
      <button
        class="btn btn-secondary btn-sm"
        type="button"
        disabled={busyId === entry.id}
        onclick={() => void saveAsEntry(entry)}
      >{t('另存为…')}</button>
      <button
        class="trash-del"
        type="button"
        aria-label={t('删除快照')}
        title={t('删除快照')}
        disabled={busyId === entry.id}
        onclick={() => void removeEntry(entry)}
      >
        <Icon name="trash" />
      </button>
    </div>
  </div>
{/snippet}

{#if open}
  <ModalDialog
    id="shareTrashDialog"
    overlayClass="dialog-fixed-overlay"
    dialogClass="trash-dialog dialog-fixed"
    labelledBy="shareTrashTitle"
    onClose={onClose}
  >
    <header class="trash-head">
      <div class="trash-headmain">
        <h3 id="shareTrashTitle">{title}</h3>
        <p class="trash-sub">
          {#if list}
            {t('{count} 项 · {used} / 上限 {max}', {
              count: scopedCount,
              used: formatFileSize(scopedBytes),
              max: formatFileSize(list.maxBytes),
            })}
            {' · '}{retentionText}
          {:else}
            {t('正在读取回收站…')}
          {/if}
        </p>
        {#if filterRelPath}
          <p class="trash-filter">{t('仅显示：{path}', { path: filterRelPath })}</p>
        {/if}
      </div>
      <div class="trash-headacts">
        <button
          class="btn btn-secondary btn-sm"
          type="button"
          disabled={clearing || !list || entries.length === 0}
          onclick={() => void clearAll()}
        >{shareId ? t('清空回收站') : t('清空全部')}</button>
      </div>
    </header>

    <div class="trash-body">
      {#if loading && !list}
        <p class="trash-note">{t('正在读取回收站…')}</p>
      {:else if error}
        <div class="trash-error">
          <p>{t('读取回收站失败：{error}', { error })}</p>
          <button class="btn btn-secondary btn-sm" type="button" onclick={() => void refresh()}>{t('重试')}</button>
        </div>
      {:else if entries.length === 0}
        <div class="trash-empty">
          <p class="trash-note">{t('回收站是空的')}</p>
          <p class="trash-tip">{t('共享项里的文件被覆盖或删除时，旧内容会保存在这里（只在本机，不同步给其他设备）。')}</p>
        </div>
      {:else if groups}
        {#each groups as group (group.shareId)}
          <section class="trash-group">
            <h4 class="trash-group-title">
              <span>{group.shareName}</span>
            </h4>
            <div class="trash-list">
              {#each group.entries as entry (entry.id)}
                {@render entryRow(entry)}
              {/each}
            </div>
          </section>
        {/each}
      {:else}
        <div class="trash-list">
          {#each entries as entry (entry.id)}
            {@render entryRow(entry)}
          {/each}
        </div>
      {/if}
    </div>
  </ModalDialog>
{/if}

<ConfirmDialog
  open={!!confirmState}
  title={confirmState?.title ?? ''}
  message={confirmState?.message ?? ''}
  confirmLabel={confirmState?.confirmLabel}
  danger={confirmState?.danger ?? false}
  onConfirm={() => settleConfirm(true)}
  onCancel={() => settleConfirm(false)}
/>

<style>
  :global(.dialog.trash-dialog) {
    width: min(640px, calc(100% - 32px));
    max-height: min(620px, calc(100% - 32px));
    padding: 18px;
    gap: 12px;
    display: flex;
    flex-direction: column;
  }
  .trash-head {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 12px;
    padding-right: 28px;
  }
  .trash-headmain { min-width: 0; }
  .trash-head h3 { margin: 0; word-break: break-all; }
  .trash-sub {
    margin: 4px 0 0;
    font-size: var(--fs-caption);
    color: var(--muted);
    word-break: break-word;
  }
  .trash-filter {
    margin: 4px 0 0;
    font-size: var(--fs-caption);
    color: var(--muted);
    font-family: var(--font-mono);
    word-break: break-all;
  }
  .trash-headacts { flex: none; }
  .trash-body {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .trash-note { margin: 0; font-size: var(--fs-sm); color: var(--muted); }
  .trash-tip { margin: 6px 0 0; font-size: var(--fs-caption); color: var(--muted); line-height: var(--lh-body); }
  .trash-empty { padding: 18px 4px; text-align: center; }
  .trash-error { display: flex; flex-direction: column; gap: 8px; align-items: flex-start; color: var(--danger); font-size: var(--fs-sm); }
  .trash-error p { margin: 0; }
  .trash-group { display: flex; flex-direction: column; gap: 6px; }
  .trash-group-title {
    margin: 0;
    font-size: var(--fs-caption);
    font-weight: 600;
    color: var(--muted);
    display: flex;
    align-items: center;
    gap: 6px;
    word-break: break-all;
  }
  .trash-list { display: flex; flex-direction: column; gap: 6px; }
  .trash-row {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 8px 10px;
    border: 1px solid var(--border);
    border-radius: 10px;
    background: var(--surface);
  }
  .trash-ico { flex: none; display: inline-flex; width: 22px; justify-content: center; }
  .trash-main { flex: 1; min-width: 0; display: flex; flex-direction: column; gap: 3px; }
  .trash-name {
    font-size: var(--fs-sm);
    font-weight: 500;
    color: var(--fg);
    word-break: break-all;
  }
  .trash-meta {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 4px 8px;
    font-size: var(--fs-caption);
    color: var(--muted);
  }
  .trash-tag {
    display: inline-flex;
    align-items: center;
    padding: 1px 6px;
    border-radius: 999px;
    font-size: var(--fs-xxs);
    background: var(--accent-soft);
    color: var(--accent-deep);
  }
  .trash-tag.del { background: var(--danger-soft); color: var(--danger); }
  .trash-tag.warn { background: var(--warn-soft, var(--surface-3)); color: var(--warn, var(--muted)); }
  .trash-hint { font-size: var(--fs-xxs); color: var(--warn, var(--muted)); }
  .trash-actions { flex: none; display: flex; align-items: center; gap: 4px; }
  .trash-del {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 28px;
    height: 28px;
    border-radius: 8px;
    border: 1px solid transparent;
    color: var(--muted);
    background: transparent;
    cursor: pointer;
  }
  .trash-del:hover:not(:disabled) { color: var(--danger); background: var(--danger-soft); }
  .trash-del:disabled { opacity: 0.5; cursor: default; }
</style>
