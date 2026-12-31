<script lang="ts">
  import { getLocale, t } from '$lib/i18n.svelte';
  import ModalDialog from '$lib/components/ModalDialog.svelte';
  import { peerShortName } from '$lib/stores/devices.svelte';
  import type { ShareUpdateEntry } from '$lib/types';

  let {
    open,
    title,
    subtitle,
    isDir,
    loading,
    error,
    entries,
    onClose,
    onSelect,
    onBack,
  }: {
    open: boolean;
    title: string;
    subtitle: string;
    isDir: boolean;
    loading: boolean;
    error: string | null;
    entries: ShareUpdateEntry[];
    onClose: () => void;
    onSelect?: (path: string, name: string) => void;
    onBack?: () => void;
  } = $props();

  const latestMine = $derived(entries.find((entry) => entry.mine));
  const latestPeer = $derived(entries.find((entry) => !entry.mine));

  function when(at: number): string {
    const date = new Date(at);
    try {
      return date.toLocaleString(getLocale());
    } catch {
      return date.toLocaleString();
    }
  }

  /** 设备名跟项目其余界面同一口径：本机备注优先，取不到设备行时退回记录里的旧名字。 */
  function actorLabel(entry: ShareUpdateEntry): string {
    if (entry.mine) return entry.actorName || t('本机');
    return peerShortName(entry.actorId, entry.actorName);
  }

  function kindLabel(kind: string): string {
    if (kind === 'created') return t('新建');
    if (kind === 'deleted') return t('删除');
    if (kind === 'restored') return t('恢复');
    return t('修改');
  }

  function fileName(path: string): string {
    const at = path.lastIndexOf('/');
    return at >= 0 ? path.slice(at + 1) : path;
  }
</script>

{#if open}
  <ModalDialog
    id="historyDialog"
    overlayClass="dialog-fixed-overlay"
    dialogClass="history-dialog dialog-wide dialog-fixed"
    labelledBy="historyDialogTitle"
    onClose={onClose}
  >
      <header class="history-head">
        <div>
          <h3 id="historyDialogTitle">{title}</h3>
          <p class="history-sub" class:is-path={!!subtitle}>{subtitle || t('共享项根目录')}</p>
        </div>
        {#if onBack}
          <button class="history-back" onclick={onBack}>{t('返回目录')}</button>
        {/if}
      </header>

      {#if loading}
        <p class="history-note">{t('正在读取更新记录…')}</p>
      {:else if error}
        <p class="history-error">{error}</p>
      {:else if entries.length === 0}
        <p class="history-note">{t('还没有更新记录')}</p>
      {:else if isDir}
        <p class="history-note">{t('显示有变化的文件（每个文件的最新一条）')}</p>
        <div class="history-list">
          {#each entries as entry (entry.path)}
            <button class="history-row" onclick={() => onSelect?.(entry.path, fileName(entry.path))}>
              <span class="history-name">{entry.path}</span>
              <span class="history-meta">
                <span class="history-badge" class:mine={entry.mine}>{entry.mine ? t('本机') : t('对端')}</span>
                <span>{actorLabel(entry)}</span>
                <span class="history-kind">{kindLabel(entry.kind)}</span>
                <time class="history-time">{when(entry.at)}</time>
              </span>
            </button>
          {/each}
        </div>
      {:else}
        <div class="history-summary">
          <div class="history-card">
            <span class="history-label">{t('本机最近更新')}</span>
            {#if latestMine}
              <time class="history-time history-card-time">{when(latestMine.at)}</time>
              <span>{actorLabel(latestMine)} · {kindLabel(latestMine.kind)}</span>
            {:else}
              <span class="history-empty">{t('暂无')}</span>
            {/if}
          </div>
          <div class="history-card">
            <span class="history-label">{t('对端最近更新')}</span>
            {#if latestPeer}
              <time class="history-time history-card-time">{when(latestPeer.at)}</time>
              <span>{actorLabel(latestPeer)} · {kindLabel(latestPeer.kind)}</span>
            {:else}
              <span class="history-empty">{t('暂无')}</span>
            {/if}
          </div>
        </div>
        <div class="history-list">
          {#each entries as entry, index (entry.at + entry.path + entry.actorId)}
            <div class="history-row static" class:latest={index === 0}>
              <span class="history-meta">
                <span class="history-badge" class:mine={entry.mine}>{entry.mine ? t('本机') : t('对端')}</span>
                <span>{actorLabel(entry)}</span>
                <span class="history-kind">{kindLabel(entry.kind)}</span>
                <time class="history-time">{when(entry.at)}</time>
              </span>
            </div>
          {/each}
        </div>
      {/if}

      <footer class="d-acts">
        <button class="btn btn-secondary" type="button" onclick={onClose}>{t('关闭')}</button>
      </footer>
  </ModalDialog>
{/if}

<style>
  /* 固定高度的卡片由全局样式里的 `.dialog.history-dialog` 负责（ModalDialog 渲染外框），
     这里只画卡片内部。标题行右侧留出 ModalDialog 的关闭 X。 */
  .history-head {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 12px;
    padding-right: 28px;
  }
  .history-head h3 {
    margin: 0;
    word-break: break-all;
  }
  .history-sub {
    margin: 4px 0 0;
    font-family: var(--font-body);
    font-size: var(--fs-caption);
    line-height: var(--lh-title);
    color: var(--muted);
    word-break: break-all;
  }
  /* 只有真实路径才是机器数据；空路径时的「共享项根目录」是界面文案，跟其余文字同一套 UI 字体。 */
  .history-sub.is-path {
    font-family: var(--font-mono);
  }
  .history-back {
    flex: none;
    padding: 5px 9px;
    border-radius: 7px;
    font-size: var(--fs-caption);
    line-height: var(--lh-title);
    color: var(--muted);
    border: 1px solid var(--border);
  }
  .history-note {
    margin: 0;
    font-size: var(--fs-sm);
    color: var(--muted);
  }
  .history-error {
    margin: 0;
    font-size: var(--fs-sm);
    color: var(--warn-deep);
    word-break: break-word;
  }
  .history-summary {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 8px;
  }
  .history-card {
    display: flex;
    flex-direction: column;
    gap: 3px;
    padding: 10px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--fg-soft);
    font-size: var(--fs-caption);
    line-height: var(--lh-title);
    color: var(--muted);
    word-break: break-word;
  }
  .history-card-time {
    color: var(--fg);
    font-size: var(--fs-sm);
    font-weight: var(--fw-semibold);
    line-height: var(--lh-title);
  }
  .history-label {
    font-size: var(--fs-caption);
    color: var(--muted);
  }
  .history-empty {
    color: var(--muted);
  }
  .history-list {
    display: flex;
    flex-direction: column;
    gap: 2px;
    flex: 1 1 auto;
    min-height: 0;
    overflow-y: auto;
    padding-right: 2px;
  }
  .history-row {
    display: flex;
    flex-direction: column;
    gap: 3px;
    width: 100%;
    padding: 8px 9px;
    border-radius: 8px;
    text-align: left;
    color: var(--fg);
    font-size: var(--fs-sm);
  }
  .history-row:not(.static):hover {
    background: var(--fg-soft);
  }
  .history-row.static {
    cursor: default;
  }
  .history-name {
    font-family: var(--font-mono);
    font-size: var(--fs-xs);
    line-height: var(--lh-title);
    word-break: break-all;
  }
  .history-meta {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 7px;
    font-family: var(--font-body);
    font-size: var(--fs-caption);
    line-height: var(--lh-title);
    color: var(--muted);
  }
  /* 「本机 / 对端」也是胶囊标签，跟设备状态胶囊同 19px 高、11px/600 字阶。 */
  .history-badge {
    display: inline-flex;
    align-items: center;
    height: 19px;
    padding: 0 6px;
    border-radius: var(--radius-pill);
    border: 1px solid var(--border);
    color: var(--muted);
    font-size: var(--fs-micro);
    font-weight: var(--fw-semibold);
    line-height: 1;
  }
  .history-time {
    font-family: var(--font-mono);
    font-variant-numeric: tabular-nums;
  }
  .history-badge.mine {
    color: var(--fg);
    border-color: var(--fg);
  }
  .history-kind {
    color: inherit;
  }
  /* 文件时间线：最新一条保持默认字色，后面的历史压成灰色。 */
  .history-row.static.latest .history-meta {
    color: var(--fg);
  }
  .history-row.static:not(.latest) .history-meta,
  .history-row.static:not(.latest) .history-badge.mine {
    color: var(--muted);
  }
  .history-row.static:not(.latest) .history-badge {
    border-color: var(--border);
  }
  .history-row.static.latest .history-badge {
    color: var(--fg);
    border-color: var(--fg);
  }
</style>