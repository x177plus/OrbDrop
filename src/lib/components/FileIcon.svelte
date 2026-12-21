<script lang="ts">
  import { onDestroy } from 'svelte';
  import { FILE_ICON_SVGS, fileIconOf, isPreviewableImage } from '$lib/fileIcons';
  import { thumbnailDataUrl } from '$lib/thumbs';

  let {
    name,
    isDir = false,
    size = 20,
    title = '',
    path = '',
    version = '',
  }: {
    name: string;
    isDir?: boolean;
    /** CSS px，或移动端的 calc(...) 表达式。 */
    size?: number | string;
    title?: string;
    /** 本机上这份文件的绝对路径；是图片就给图标位画一张方形缩略图，读不出来仍退回文件图标。 */
    path?: string;
    /** 内容变了（大小 / 修改时间）：变了才重读，同名覆盖后不会还画旧图。 */
    version?: string | number;
  } = $props();

  const info = $derived(fileIconOf(name, isDir));
  const dim = $derived(typeof size === 'number' ? `${size}px` : size);
  /** 只有后端 `read_image_data_url` 认的图片才去读盘；SVG/HEIC 之类照旧显示文件图标。 */
  const thumbable = $derived(!!path && isPreviewableImage(name, isDir));

  let host = $state<HTMLElement | null>(null);
  let near = $state(false);
  let thumb = $state('');
  let alive = true;
  onDestroy(() => {
    alive = false;
  });

  // 进可视区（提前 160px）才读盘：收件页可能列着几百张图，不能一挂载就全读一遍。
  $effect(() => {
    const node = host;
    if (!node || !thumbable) return;
    if (typeof IntersectionObserver === 'undefined') {
      near = true;
      return;
    }
    const io = new IntersectionObserver(
      (entries) => {
        if (!entries.some((entry) => entry.isIntersecting)) return;
        near = true;
        io.disconnect();
      },
      { rootMargin: '160px' },
    );
    io.observe(node);
    return () => io.disconnect();
  });

  // 与 ImagePreview 同一套：effect 驱动取数，路径/版本没变不重跑；读不出来就保持文件图标。
  let shownKey = '';
  let seq = 0;
  $effect(() => {
    const target = path;
    const stamp = version;
    if (!thumbable) {
      shownKey = '';
      thumb = '';
      return;
    }
    if (!near) return;
    const key = `${target}\n${stamp}`;
    if (key === shownKey) return;
    shownKey = key;
    thumb = '';
    const token = ++seq;
    void thumbnailDataUrl(target, stamp)
      .then((next) => {
        if (alive && token === seq) thumb = next;
      })
      .catch(() => {
        // 读不出来就保留文件图标（超过 12 MB、盘上已经没有、内容其实不是图片…）。
      });
  });
</script>

<span
  bind:this={host}
  class="file-icon"
  class:thumb={!!thumb}
  style="--file-icon-size: {dim}"
  aria-hidden="true"
  title={title || undefined}
>
  {#if thumb}
    <img src={thumb} alt="" draggable="false" />
  {:else}
    {@html FILE_ICON_SVGS[info.icon]}
  {/if}
</span>

<style>
  .file-icon {
    width: var(--file-icon-size);
    height: var(--file-icon-size);
    display: grid;
    place-items: center;
    flex: none;
    line-height: 0;
  }
  .file-icon :global(svg) {
    width: 100%;
    height: 100%;
    display: block;
  }
  /* 缩略图铺满宿主的图标块（38px 文件块 / 移动端 42u / 树内 14px 槽），圆角跟宿主走。 */
  .file-icon.thumb {
    width: 100%;
    height: 100%;
    border-radius: inherit;
    overflow: hidden;
  }
  .file-icon.thumb :global(img) {
    width: 100%;
    height: 100%;
    display: block;
    object-fit: cover;
  }
</style>
