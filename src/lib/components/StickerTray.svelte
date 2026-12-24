<script lang="ts">
  import type { StickerItem } from '$lib/types';
  import StickerThumb from './StickerThumb.svelte';
  import { t } from '$lib/i18n.svelte';
  import { onDestroy } from 'svelte';

  let {
    items,
    loading,
    error,
    onAdd,
    onSend,
    onDelete,
    onPreview,
    onPreviewEnd,
    onClose,
    onError,
  }: {
    items: StickerItem[];
    loading: boolean;
    error: string;
    onAdd: () => void;
    onSend: (item: StickerItem) => void;
    onDelete: (ids: string[]) => Promise<void>;
    /** 桌面 hover / 安卓长按：请求大图预览（`modal=true` 是带遮罩的长按预览）。 */
    onPreview: (item: StickerItem, modal: boolean) => void;
    /** 鼠标离开整个底板（长按预览由遮罩关闭，不走这里）。 */
    onPreviewEnd: () => void;
    onClose: () => void;
    onError: (msg: string) => void;
  } = $props();

  let managing = $state(false);
  let scrollEl = $state<HTMLDivElement | null>(null);
  let selected = $state<string[]>([]);
  let confirmIds = $state<string[] | null>(null);
  let deleting = $state(false);
  let pressedId = '';
  let longFired = false;
  let pressX = 0;
  let pressY = 0;
  let pressTimer: ReturnType<typeof setTimeout> | null = null;

  /** 桌面端鼠标只有竖直滚轮：把它翻成横向滚动（触控板横向手势仍走原生）。 */
  function onWheel(e: WheelEvent): void {
    const el = scrollEl;
    if (!el || Math.abs(e.deltaX) >= Math.abs(e.deltaY)) return;
    el.scrollLeft += e.deltaY;
  }

  function cancelPress(): void {
    if (pressTimer) {
      clearTimeout(pressTimer);
      pressTimer = null;
    }
    pressedId = '';
  }

  function pressStart(e: PointerEvent, item: StickerItem): void {
    if (!e.isPrimary || e.button !== 0 || managing || confirmIds) return;
    cancelPress();
    pressedId = item.id;
    pressX = e.clientX;
    pressY = e.clientY;
    longFired = false;
    pressTimer = setTimeout(() => {
      pressTimer = null;
      if (pressedId !== item.id) return;
      longFired = true;
      // 长按只出大图，不再直接删除；删除统一走「管理」多选。
      onPreview(item, true);
      // 某些 WebView 长按松手后不补 click；这个闸门自己过期，不能把下一次正常点击吞掉。
      setTimeout(() => {
        longFired = false;
      }, 800);
    }, 550);
  }

  /** 手指在计时期间移动超过 8px（横向滑动收藏）就取消长按，避免滑动时误删。 */
  function pressMove(e: PointerEvent): void {
    if (!pressTimer) return;
    if (Math.abs(e.clientX - pressX) > 8 || Math.abs(e.clientY - pressY) > 8) cancelPress();
  }

  function clickItem(item: StickerItem): void {
    if (confirmIds) return;
    if (longFired) {
      longFired = false;
      return;
    }
    if (managing) {
      selected = selected.includes(item.id)
        ? selected.filter((id) => id !== item.id)
        : [...selected, item.id];
      return;
    }
    onSend(item);
  }

  function contextItem(e: MouseEvent, item: StickerItem): void {
    e.preventDefault();
    if (managing) {
      clickItem(item);
      return;
    }
    onPreview(item, false);
  }

  onDestroy(cancelPress);

  function toggleManage(): void {
    managing = !managing;
    selected = [];
    confirmIds = null;
    cancelPress();
    onPreviewEnd();
  }

  function toggleAll(): void {
    if (selected.length === items.length) selected = [];
    else selected = items.map((it) => it.id);
  }

  async function confirmDelete(): Promise<void> {
    if (!confirmIds || deleting) return;
    deleting = true;
    const ids = confirmIds;
    try {
      await onDelete(ids);
      confirmIds = null;
      selected = selected.filter((id) => !ids.includes(id));
    } catch (e) {
      onError(e instanceof Error ? e.message : String(e));
    } finally {
      deleting = false;
    }
  }
</script>

<div class="sticker-panel" role="group" aria-label={t('表情')} onpointerleave={onPreviewEnd}>
  <header class="st-head">
    <span class="st-title">{t('表情')}</span>
    <span class="st-count">{items.length}</span>
    <button class="st-text-btn" type="button" onclick={toggleManage}>
      {managing ? t('完成') : t('管理')}
    </button>
    <button class="st-icon-btn" type="button" aria-label={t('关闭')} title={t('关闭')} onclick={onClose}>
      <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><path d="M6 6l12 12M18 6 6 18" /></svg>
    </button>
  </header>

  {#if error}
    <p class="st-note st-error">{error}</p>
  {/if}

  <div class="st-scroll" bind:this={scrollEl} onwheel={onWheel}>
    <div class="st-grid">
      <button
        class="st-cell st-add"
        type="button"
        disabled={managing || !!confirmIds}
        title={t('添加表情')}
        aria-label={t('添加表情')}
        onclick={onAdd}
      >
        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><path d="M12 5v14M5 12h14" /></svg>
        <span>{t('添加')}</span>
      </button>
      {#each items as item (item.id)}
        <button
          class="st-cell"
          class:selected={(managing && selected.includes(item.id)) || (confirmIds?.includes(item.id) ?? false)}
          type="button"
          title={managing ? item.name : t('发送表情：{name}', { name: item.name })}
          aria-label={managing ? item.name : t('发送表情：{name}', { name: item.name })}
          onpointerdown={(e) => pressStart(e, item)}
          onpointermove={pressMove}
          onpointerup={cancelPress}
          onpointercancel={cancelPress}
          onpointerleave={cancelPress}
          onpointerenter={(e) => {
            if (e.pointerType === 'mouse' && !managing && !confirmIds) onPreview(item, false);
          }}
          onclick={() => clickItem(item)}
          oncontextmenu={(e) => contextItem(e, item)}
        >
          <StickerThumb {item} />
          {#if managing}
            <span class="st-check" class:on={selected.includes(item.id)}>
              {selected.includes(item.id) ? '✓' : ''}
            </span>
          {/if}
        </button>
      {/each}
    </div>
  </div>

  {#if loading}
    <p class="st-note">{t('正在读取收藏…')}</p>
  {:else if items.length === 0}
    <p class="st-note">{t('点「添加」把本机图片收进表情库。')}</p>
  {/if}

  {#if managing}
    <div class="st-bar">
      <button class="st-text-btn" type="button" onclick={toggleAll}>
        {selected.length === items.length ? t('取消全选') : t('全选')}
      </button>
      <span class="st-bar-count">{selected.length} / {items.length}</span>
      <button
        class="st-danger-btn"
        type="button"
        disabled={selected.length === 0 || deleting}
        onclick={() => (confirmIds = [...selected])}
      >
        {t('删除')}
      </button>
      <button class="st-text-btn" type="button" onclick={toggleManage}>{t('完成')}</button>
    </div>
  {/if}

  {#if confirmIds}
    <div class="st-confirm" role="alertdialog" aria-label={t('删除表情')}>
      <span>{t('删除这 {n} 个表情？', { n: confirmIds.length })}</span>
      <button class="st-text-btn" type="button" disabled={deleting} onclick={() => (confirmIds = null)}>
        {t('取消')}
      </button>
      <button class="st-danger-btn" type="button" disabled={deleting} onclick={() => void confirmDelete()}>
        {deleting ? t('删除中…') : t('删除')}
      </button>
    </div>
  {/if}
</div>

<style>
  /* 桌面端父级设 `--st-u: 1px`；移动端设 `--st-u: var(--u)`。两份样式同一套尺寸。 */
  .sticker-panel {
    --st-cell: calc(64 * var(--st-u, 1px));
    --st-gap: calc(6 * var(--st-u, 1px));
    width: 100%;
    display: flex;
    flex-direction: column;
    background: var(--surface);
    color: var(--fg);
    border: 1px solid var(--border);
    border-radius: calc(14 * var(--st-u, 1px));
    box-shadow: 0 calc(18 * var(--st-u, 1px)) calc(42 * var(--st-u, 1px)) calc(-20 * var(--st-u, 1px)) rgba(14, 18, 23, 0.35);
    overflow: hidden;
  }
  .st-head {
    flex: none;
    display: flex;
    align-items: center;
    gap: calc(6 * var(--st-u, 1px));
    padding: calc(8 * var(--st-u, 1px)) calc(10 * var(--st-u, 1px));
    border-bottom: 1px solid var(--border);
  }
  .st-title {
    font-family: var(--font-display);
    font-size: calc(13 * var(--st-u, 1px));
    font-weight: var(--fw-semibold);
  }
  .st-count {
    flex: none;
    min-width: calc(18 * var(--st-u, 1px));
    height: calc(18 * var(--st-u, 1px));
    padding: 0 calc(5 * var(--st-u, 1px));
    border-radius: 999px;
    background: var(--fg-soft);
    color: var(--muted);
    font-family: var(--font-mono);
    font-size: calc(10 * var(--st-u, 1px));
    display: grid;
    place-items: center;
  }
  .st-text-btn {
    margin-left: auto;
    padding: calc(3 * var(--st-u, 1px)) calc(6 * var(--st-u, 1px));
    border: 0;
    border-radius: calc(6 * var(--st-u, 1px));
    background: none;
    color: var(--accent-deep);
    font: inherit;
    font-size: calc(11 * var(--st-u, 1px));
    cursor: pointer;
  }
  .st-text-btn:hover { background: var(--fg-soft); }
  .st-icon-btn {
    flex: none;
    width: calc(24 * var(--st-u, 1px));
    height: calc(24 * var(--st-u, 1px));
    border: 0;
    border-radius: calc(6 * var(--st-u, 1px));
    background: none;
    color: var(--muted);
    display: grid;
    place-items: center;
    cursor: pointer;
  }
  .st-icon-btn:hover { background: var(--fg-soft); color: var(--fg); }
  .st-icon-btn svg { width: calc(13 * var(--st-u, 1px)); height: calc(13 * var(--st-u, 1px)); }
  .st-scroll {
    flex: none;
    overflow-x: auto;
    overflow-y: hidden;
    scrollbar-width: none;
    scroll-snap-type: x proximity;
    padding: var(--st-gap);
  }
  .st-scroll::-webkit-scrollbar { display: none; }
  .st-grid {
    display: grid;
    grid-template-rows: repeat(2, var(--st-cell));
    grid-auto-flow: column;
    grid-auto-columns: var(--st-cell);
    gap: var(--st-gap);
    width: max-content;
    min-width: 100%;
  }
  .st-cell {
    position: relative;
    width: var(--st-cell);
    height: var(--st-cell);
    padding: calc(3 * var(--st-u, 1px));
    border: 1px solid var(--border);
    border-radius: calc(10 * var(--st-u, 1px));
    background: var(--bg);
    color: var(--muted);
    display: grid;
    place-items: center;
    overflow: hidden;
    cursor: pointer;
    scroll-snap-align: start;
    user-select: none;
    -webkit-user-select: none;
    -webkit-touch-callout: none;
  }
  .st-cell:hover { border-color: var(--accent); }
  .st-cell.selected { border-color: var(--accent); box-shadow: 0 0 0 2px var(--accent-soft); }
  .st-add {
    border-style: dashed;
    background: var(--fg-soft);
    color: var(--muted);
    font: inherit;
  }
  .st-add svg { width: calc(20 * var(--st-u, 1px)); height: calc(20 * var(--st-u, 1px)); }
  .st-add span {
    position: absolute;
    bottom: calc(4 * var(--st-u, 1px));
    font-size: calc(9 * var(--st-u, 1px));
    line-height: 1;
  }
  .st-add:disabled { opacity: 0.4; cursor: default; }
  .st-check {
    position: absolute;
    top: calc(4 * var(--st-u, 1px));
    right: calc(4 * var(--st-u, 1px));
    width: calc(16 * var(--st-u, 1px));
    height: calc(16 * var(--st-u, 1px));
    border-radius: 50%;
    border: 1px solid var(--border);
    background: transparent;
    color: transparent;
    display: grid;
    place-items: center;
    font-size: calc(10 * var(--st-u, 1px));
    line-height: 1;
    box-shadow: 0 1px 3px rgba(14, 18, 23, 0.28);
  }
  .st-check.on { background: var(--accent); border-color: var(--accent); color: #fff; }
  .st-note {
    margin: 0;
    padding: 0 calc(10 * var(--st-u, 1px)) calc(8 * var(--st-u, 1px));
    font-size: calc(10 * var(--st-u, 1px));
    line-height: var(--lh-compact);
    color: var(--muted);
  }
  .st-error { color: var(--danger); }
  .st-bar, .st-confirm {
    flex: none;
    display: flex;
    align-items: center;
    gap: calc(6 * var(--st-u, 1px));
    padding: calc(6 * var(--st-u, 1px)) calc(10 * var(--st-u, 1px));
    border-top: 1px solid var(--border);
    font-size: calc(11 * var(--st-u, 1px));
  }
  .st-bar-count { color: var(--muted); font-family: var(--font-mono); }
  .st-danger-btn {
    margin-left: auto;
    padding: calc(3 * var(--st-u, 1px)) calc(7 * var(--st-u, 1px));
    border: 0;
    border-radius: calc(6 * var(--st-u, 1px));
    background: var(--danger-soft, rgba(215, 51, 55, 0.12));
    color: var(--danger-deep, rgb(154, 34, 37));
    font: inherit;
    font-size: calc(11 * var(--st-u, 1px));
    cursor: pointer;
  }
  .st-danger-btn:disabled { opacity: 0.45; cursor: default; }
  .st-confirm span { min-width: 0; }
  .st-confirm .st-text-btn { margin-left: auto; }
  .st-confirm .st-danger-btn { margin-left: 0; }
</style>