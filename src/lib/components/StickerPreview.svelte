<script lang="ts">
  import type { StickerPreviewItem } from '$lib/types';
  import { readImageDataUrl } from '$lib/api';
  import { t } from '$lib/i18n.svelte';

  let {
    items,
    index,
    modal,
    onIndex,
    onClose,
  }: {
    items: StickerPreviewItem[];
    index: number;
    /** 桌面端 hover = false；安卓长按 / 点开 = true（带遮罩、箭头、Esc）。 */
    modal: boolean;
    onIndex: (index: number) => void;
    onClose: () => void;
  } = $props();

  const current = $derived(items[index]);
  /** 收藏原图的 data URL 缓存：hover 逐张移动时不要每张都重读一遍盘。 */
  const pathCache = new Map<string, string>();
  let url = $state('');
  let failed = $state(false);
  let seq = 0;
  let swipeX: number | null = null;

  $effect(() => {
    const item = current;
    const token = ++seq;
    url = '';
    failed = false;
    if (!item) return;
    if (item.path) {
      const cached = pathCache.get(item.path);
      if (cached) {
        url = cached;
        return;
      }
      void readImageDataUrl(item.path)
        .then((next) => {
          pathCache.set(item.path!, next);
          if (token === seq) url = next;
        })
        .catch(() => {
          if (token === seq) failed = true;
        });
      return;
    }
    const remote = item.imageUrl || item.thumbUrl || '';
    if (remote) url = remote;
  });

  function sourceLabel(item: StickerPreviewItem): string {
    if (item.source === 'favorite') return t('本地收藏');
    if (item.source === 'doutula') return t('联网');
    return t('本地');
  }

  function fallback(): void {
    const thumb = current?.thumbUrl;
    if (thumb && url !== thumb) {
      url = thumb;
      return;
    }
    failed = true;
  }

  function step(delta: number): void {
    if (items.length < 2) return;
    const next = (index + delta + items.length) % items.length;
    onIndex(next);
  }

  function onSwipeDown(e: PointerEvent): void {
    if (!modal || e.pointerType === 'mouse') return;
    swipeX = e.clientX;
  }

  function onSwipeUp(e: PointerEvent): void {
    if (swipeX === null) return;
    const dx = e.clientX - swipeX;
    swipeX = null;
    if (Math.abs(dx) < 36) return;
    step(dx < 0 ? 1 : -1);
  }

  function onKey(e: KeyboardEvent): void {
    if (!current) return;
    if (e.key === 'Escape') {
      e.preventDefault();
      onClose();
    } else if (e.key === 'ArrowLeft') {
      e.preventDefault();
      step(-1);
    } else if (e.key === 'ArrowRight') {
      e.preventDefault();
      step(1);
    }
  }
</script>

<svelte:window onkeydown={onKey} />

{#if current}
  <div class="spv-layer" class:modal>
    {#if modal}
      <button class="spv-scrim" type="button" tabindex="-1" aria-label={t('关闭')} onclick={onClose}></button>
    {/if}
    <div class="spv-card" class:modal role="dialog" aria-label={t('表情预览')}>
      <div class="spv-head">
        <span class="spv-name" title={current.name}>{current.name}</span>
        <span class="spv-src" class:net={current.source === 'doutula'}>{sourceLabel(current)}</span>
        {#if modal}
          <button class="spv-x" type="button" aria-label={t('关闭')} title={t('关闭')} onclick={onClose}>
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><path d="M6 6l12 12M18 6 6 18" /></svg>
          </button>
        {/if}
      </div>
      <div class="spv-img" role="img" aria-label={current.name} onpointerdown={onSwipeDown} onpointerup={onSwipeUp}>
        {#if url}
          <img src={url} alt={current.name} draggable="false" onerror={fallback} />
        {:else if failed}
          <span class="spv-fail">{t('这张图读不出来')}</span>
        {:else}
          <span class="spv-loading">{t('正在加载…')}</span>
        {/if}
      </div>
      {#if modal && items.length > 1}
        <div class="spv-nav">
          <button type="button" aria-label={t('上一张')} title={t('上一张')} onclick={() => step(-1)}>
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="m15 6-6 6 6 6" /></svg>
          </button>
          <span class="spv-count">{index + 1} / {items.length}</span>
          <button type="button" aria-label={t('下一张')} title={t('下一张')} onclick={() => step(1)}>
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="m9 6 6 6-6 6" /></svg>
          </button>
        </div>
      {/if}
    </div>
  </div>
{/if}

<style>
  .spv-layer {
    --sp-u: var(--u, 1px);
    position: fixed;
    left: 50%;
    top: 50%;
    z-index: 90;
    transform: translate(-50%, -50%);
    pointer-events: none;
  }
  .spv-layer.modal {
    inset: 0;
    top: 0;
    transform: none;
    display: grid;
    place-items: center;
    pointer-events: auto;
  }
  .spv-scrim {
    position: absolute;
    inset: 0;
    margin: 0;
    padding: 0;
    border: 0;
    background: rgba(14, 18, 23, 0.42);
    cursor: default;
  }
  .spv-card {
    position: relative;
    max-height: calc(100vh - 24 * var(--sp-u));
    width: min(calc(240 * var(--sp-u)), calc(100vw - 24 * var(--sp-u)));
    overflow-y: auto;
    padding: calc(7 * var(--sp-u));
    border: 1px solid var(--border);
    border-radius: calc(13 * var(--sp-u));
    background: var(--surface);
    color: var(--fg);
    box-shadow: 0 calc(18 * var(--sp-u)) calc(44 * var(--sp-u)) calc(-20 * var(--sp-u)) rgba(14, 18, 23, 0.4);
    pointer-events: none;
  }
  .spv-card.modal {
    width: min(calc(340 * var(--sp-u)), calc(100vw - 32 * var(--sp-u)));
    pointer-events: auto;
  }
  .spv-head {
    display: flex;
    align-items: center;
    gap: calc(6 * var(--sp-u));
    min-width: 0;
    padding: 0 calc(2 * var(--sp-u)) calc(6 * var(--sp-u));
  }
  .spv-name {
    min-width: 0;
    flex: 1;
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
    font-size: calc(11 * var(--sp-u));
    font-weight: var(--fw-semibold);
  }
  .spv-src {
    flex: none;
    padding: 0 calc(5 * var(--sp-u));
    border-radius: 999px;
    background: var(--accent-soft);
    color: var(--accent-deep);
    font-size: calc(9 * var(--sp-u));
    line-height: calc(16 * var(--sp-u));
  }
  .spv-src.net { background: rgba(198, 108, 0, 0.14); color: rgb(112, 60, 0); }
  .spv-x {
    flex: none;
    width: calc(24 * var(--sp-u));
    height: calc(24 * var(--sp-u));
    border: 0;
    border-radius: calc(6 * var(--sp-u));
    background: none;
    color: var(--muted);
    display: grid;
    place-items: center;
    pointer-events: auto;
    cursor: pointer;
  }
  .spv-x:hover { background: var(--fg-soft); color: var(--fg); }
  .spv-x svg { width: calc(14 * var(--sp-u)); height: calc(14 * var(--sp-u)); }
  .spv-img {
    display: grid;
    place-items: center;
    min-height: calc(120 * var(--sp-u));
    max-height: calc(360 * var(--sp-u));
    border-radius: calc(9 * var(--sp-u));
    background: var(--bg);
    overflow: hidden;
    touch-action: pan-y;
  }
  .spv-img img {
    display: block;
    max-width: 100%;
    max-height: calc(320 * var(--sp-u));
    object-fit: contain;
  }
  .spv-loading, .spv-fail {
    padding: calc(24 * var(--sp-u));
    color: var(--muted);
    font-size: calc(11 * var(--sp-u));
  }
  .spv-fail { color: var(--danger); }
  .spv-nav {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: calc(10 * var(--sp-u));
    padding-top: calc(6 * var(--sp-u));
  }
  .spv-nav button {
    width: calc(30 * var(--sp-u));
    height: calc(30 * var(--sp-u));
    border: 1px solid var(--border);
    border-radius: 50%;
    background: var(--surface);
    color: var(--fg);
    display: grid;
    place-items: center;
    cursor: pointer;
  }
  .spv-nav button:active { background: var(--fg-soft); }
  .spv-nav button svg { width: calc(15 * var(--sp-u)); height: calc(15 * var(--sp-u)); }
  .spv-count {
    color: var(--muted);
    font-family: var(--font-mono);
    font-size: calc(10 * var(--sp-u));
  }
</style>
