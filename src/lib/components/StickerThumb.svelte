<script lang="ts">
  import type { StickerItem } from '$lib/types';
  import { thumbOf } from '$lib/stores/stickers.svelte';

  let { item }: { item: StickerItem } = $props();
  let url = $state('');
  let seq = 0;

  // 缩略图由 store 的路径缓存读；换 item 时旧回包作废。
  $effect(() => {
    const token = ++seq;
    const path = item.thumbPath;
    if (!path) {
      url = '';
      return;
    }
    let alive = true;
    void thumbOf(item).then((next) => {
      if (alive && token === seq) url = next;
    });
    return () => {
      alive = false;
    };
  });
</script>

{#if url}
  <img class="st-thumb" src={url} alt={item.name} draggable="false" loading="lazy" />
{:else}
  <span class="st-thumb st-thumb-empty" aria-hidden="true"></span>
{/if}

<style>
  .st-thumb {
    display: block;
    width: 100%;
    height: 100%;
    object-fit: contain;
    pointer-events: none;
  }
  .st-thumb-empty {
    background: var(--fg-soft);
  }
</style>