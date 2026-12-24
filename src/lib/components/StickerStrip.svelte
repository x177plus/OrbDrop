<script lang="ts">
  import type { StickerResult } from '$lib/types';
  import { t } from '$lib/i18n.svelte';
  import { prefetchSuggestions } from '$lib/stores/stickers.svelte';

  const PAGE = 24;

  let {
    items,
    resetKey,
    loading,
    error,
    onSend,
    onPreview,
    onPreviewEnd,
  }: {
    items: StickerResult[];
    /** 新 query 的代号：变了才滚回最左；联网结果追加时不变，保持用户当前位置。 */
    resetKey: number;
    loading: boolean;
    error: string;
    onSend: (item: StickerResult) => void;
    /** 桌面 hover / 安卓长按：请求大图预览。 */
    onPreview: (item: StickerResult, modal: boolean) => void;
    /** 鼠标离开候选条（长按预览由遮罩关闭）。 */
    onPreviewEnd: () => void;
  } = $props();

  let broken = $state<Record<string, boolean>>({});
  let scrollEl = $state<HTMLDivElement | null>(null);
  let grabbing = $state(false);
  /** 当前已经挂到 DOM 的条数：滚动到右端再往下放一批，不一次性挂几千个节点。 */
  let shown = $state(PAGE);
  const displayed = $derived(items.slice(0, shown));
  const alive = $derived(displayed.filter((it) => !broken[it.imageUrl]).length);

  /** 新 query（或同一 query 再查）回到最左边第一张；联网结果追加不重置。 */
  $effect(() => {
    void resetKey;
    shown = PAGE;
    const el = scrollEl;
    if (el) el.scrollLeft = 0;
  });

  /** 滚到接近右端再放出下一批（图片本身也 `loading="lazy"`）。 */
  function onScroll(): void {
    const el = scrollEl;
    if (!el || shown >= items.length) return;
    if (el.scrollLeft + el.clientWidth >= el.scrollWidth - 120) {
      shown = Math.min(items.length, shown + PAGE);
    }
  }

  /**
   * 进入可视区才预取发送副本：候选可能有很多条，不能像以前那样一次预取全部。
   * 预取是后台的，发送时优先命中；没命中就当场下载/压缩。
   */
  function lazyPrefetch(node: HTMLElement, item: StickerResult) {
    if (typeof IntersectionObserver === 'undefined') {
      prefetchSuggestions([item]);
      return;
    }
    const root = node.parentElement;
    const io = new IntersectionObserver(
      (entries) => {
        if (!entries.some((entry) => entry.isIntersecting)) return;
        prefetchSuggestions([item]);
        io.disconnect();
      },
      { root, rootMargin: '0px 120px', threshold: 0.01 },
    );
    io.observe(node);
    return {
      destroy() {
        io.disconnect();
      },
    };
  }

  /** 桌面端鼠标竖直滚轮 -> 横向滚动（触控板横向手势走原生）。 */
  function onWheel(e: WheelEvent): void {
    const el = scrollEl;
    if (!el || Math.abs(e.deltaX) >= Math.abs(e.deltaY)) return;
    el.scrollLeft += e.deltaY;
  }

  /** 鼠标/触控笔按住拖动 `scrollLeft`（触摸交给原生横向滑动）。 */
  let drag: { id: number; x: number; left: number; moved: boolean } | null = null;
  let suppressClickUntil = 0;

  function onPointerDown(e: PointerEvent): void {
    if (e.pointerType === 'touch' || e.button !== 0 || !scrollEl) return;
    onPreviewEnd();
    drag = { id: e.pointerId, x: e.clientX, left: scrollEl.scrollLeft, moved: false };
    grabbing = false;
  }

  function onPointerMove(e: PointerEvent): void {
    const d = drag;
    const el = scrollEl;
    if (!d || d.id !== e.pointerId || !el) return;
    const dx = e.clientX - d.x;
    if (!d.moved && Math.abs(dx) > 4) {
      d.moved = true;
      grabbing = true;
      try {
        el.setPointerCapture(e.pointerId);
      } catch {
        // 指针已不在活动状态：交给原生的 pointerup/pointercancel。
      }
    }
    if (d.moved) {
      e.preventDefault();
      el.scrollLeft = d.left - dx;
    }
  }

  function onPointerUp(e: PointerEvent): void {
    const d = drag;
    if (!d) return;
    if (d.moved) {
      suppressClickUntil = Date.now() + 350;
      try {
        scrollEl?.releasePointerCapture(e.pointerId);
      } catch {
        // 已经释放 / 不支持：忽略。
      }
    }
    drag = null;
    grabbing = false;
  }

  /** 拖动结束后的那一下 click 不发送；只吞这一下，不能把正常点选也吞掉。 */
  function clickItem(e: MouseEvent, item: StickerResult): void {
    if (Date.now() < suppressClickUntil || Date.now() < suppressTouchClickUntil) {
      e.preventDefault();
      e.stopPropagation();
      suppressTouchClickUntil = 0;
      return;
    }
    onSend(item);
  }

  function markBroken(url: string): void {
    broken = { ...broken, [url]: true };
  }

  /** 触摸长按 = 大图预览；移动超过 8px（横向滑动）就取消长按。 */
  let touchTimer: ReturnType<typeof setTimeout> | null = null;
  let touchX = 0;
  let touchY = 0;
  let touchItem: StickerResult | null = null;
  let suppressTouchClickUntil = 0;

  function touchStart(e: PointerEvent, item: StickerResult): void {
    if (e.pointerType === 'mouse') return;
    touchCancel();
    touchX = e.clientX;
    touchY = e.clientY;
    touchItem = item;
    touchTimer = setTimeout(() => {
      touchTimer = null;
      if (!touchItem) return;
      suppressTouchClickUntil = Date.now() + 500;
      onPreview(touchItem, true);
    }, 550);
  }

  function touchMove(e: PointerEvent): void {
    if (!touchTimer) return;
    if (Math.abs(e.clientX - touchX) > 8 || Math.abs(e.clientY - touchY) > 8) touchCancel();
  }

  function touchCancel(): void {
    if (touchTimer) {
      clearTimeout(touchTimer);
      touchTimer = null;
    }
    touchItem = null;
  }

  function touchEnd(): void {
    touchCancel();
  }
</script>

<div
  class="sticker-strip"
  class:grabbing
  role="group"
  aria-label={t('表情联想')}
  bind:this={scrollEl}
  onwheel={onWheel}
  onpointerdown={onPointerDown}
  onpointermove={onPointerMove}
  onpointerup={onPointerUp}
  onpointercancel={onPointerUp}
  onscroll={onScroll}
  onpointerleave={onPreviewEnd}
>
  {#if loading && items.length === 0}
    <span class="ss-note">{t('正在找表情…')}</span>
  {:else if error}
    <span class="ss-note ss-error">{error}</span>
  {:else}
    {#each displayed as item (item.id)}
      {#if !broken[item.imageUrl]}
        <button
          class="ss-item"
          type="button"
          title={t('发送表情：{name}', { name: item.title || t('表情') })}
          aria-label={t('发送表情：{name}', { name: item.title || t('表情') })}
          use:lazyPrefetch={item}
          onpointerenter={(e) => {
            if (e.pointerType === 'mouse') onPreview(item, false);
          }}
          onpointerdown={(e) => touchStart(e, item)}
          onpointermove={touchMove}
          onpointerup={touchEnd}
          onpointercancel={touchEnd}
          onpointerleave={touchEnd}
          oncontextmenu={(e) => e.preventDefault()}
          onclick={(e) => clickItem(e, item)}
        >
          <img
            src={item.thumbUrl || item.imageUrl}
            alt={item.title || t('表情')}
            referrerpolicy="no-referrer"
            loading="lazy"
            draggable="false"
            onerror={() => markBroken(item.imageUrl)}
          />
          <span class="ss-src" class:net={item.source === 'doutula'}>
            {item.source === 'doutula' ? t('联网') : t('本地')}
          </span>
        </button>
      {/if}
    {/each}
    {#if items.length === 0 || alive === 0}
      <span class="ss-note">{t('没有找到合适的表情')}</span>
    {/if}
  {/if}
</div>

<style>
  .sticker-strip {
    display: flex;
    align-items: center;
    gap: calc(6 * var(--ss-u, 1px));
    min-height: calc(72 * var(--ss-u, 1px));
    padding: calc(5 * var(--ss-u, 1px));
    overflow-x: auto;
    overflow-y: hidden;
    scrollbar-width: none;
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: calc(14 * var(--ss-u, 1px));
    box-shadow: 0 calc(12 * var(--ss-u, 1px)) calc(30 * var(--ss-u, 1px)) calc(-18 * var(--ss-u, 1px)) rgba(14, 18, 23, 0.3);
    cursor: grab;
    user-select: none;
    -webkit-user-select: none;
    -webkit-touch-callout: none;
  }
  .sticker-strip.grabbing { cursor: grabbing; }
  .sticker-strip.grabbing .ss-item { cursor: grabbing; }
  .sticker-strip::-webkit-scrollbar { display: none; }
  .ss-item {
    position: relative;
    flex: none;
    width: calc(60 * var(--ss-u, 1px));
    height: calc(60 * var(--ss-u, 1px));
    padding: 0;
    border: 1px solid var(--border);
    border-radius: calc(10 * var(--ss-u, 1px));
    background: var(--bg);
    overflow: hidden;
    cursor: pointer;
  }
  .ss-src {
    position: absolute;
    left: calc(2 * var(--ss-u, 1px));
    bottom: calc(2 * var(--ss-u, 1px));
    padding: 0 calc(3 * var(--ss-u, 1px));
    border-radius: calc(3 * var(--ss-u, 1px));
    background: rgba(14, 18, 23, 0.58);
    color: #fff;
    font-family: var(--font-display);
    font-size: calc(9 * var(--ss-u, 1px));
    line-height: calc(13 * var(--ss-u, 1px));
    pointer-events: none;
    white-space: nowrap;
  }
  .ss-src.net { background: rgba(198, 108, 0, 0.82); }
  .ss-item:hover { border-color: var(--accent); }
  .ss-item img {
    width: 100%;
    height: 100%;
    object-fit: contain;
    display: block;
  }
  .ss-note {
    padding: 0 calc(6 * var(--ss-u, 1px));
    color: var(--muted);
    font-size: calc(10 * var(--ss-u, 1px));
    white-space: nowrap;
  }
  .ss-error { color: var(--danger); }
</style>