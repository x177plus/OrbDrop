<script lang="ts">
  import Icon from '$lib/components/Icon.svelte';
  import { imageThumb, isImageRequestSuperseded } from '$lib/images';
  import { t } from '$lib/i18n.svelte';
  import { onDestroy, type Snippet } from 'svelte';

  /**
   * 会话里一张图片的缩略图（桌面端与移动端共用）。
   *
   * 读不出来（文件太大 / 已经不在盘上 / 不是图片）就渲染调用方给的 `fallback` —— 那条气泡
   * 退回原来的"文件图标 + 名字"样式，用户至少还点得开「用系统程序打开」。**加载中**画一块
   * 固定尺寸的图片占位，避免先闪一下文件行再跳成缩略图；只有真正失败才退回 fallback。
   *
   * 取数由这里的 `$effect` 驱动（不是渲染期读缓存）：缓存有上限，淘汰之后若还在渲染期读，
   * 就会"读 → 淘汰 → 再读"转成停不下来的循环，见 `lib/images.ts` 的文件头。
   */
  let {
    path,
    label = '',
    live = false,
    onopen,
    onlayout,
    flush = false,
    /** 缩略图是宿主 `dragOut` 的把手（桌面会话气泡里可直接拖出这一项）。 */
    dragHandle = false,
    /** 可拖时的悬停提示（覆盖默认的「点一下看大图」）；空 = 用默认文案。 */
    dragTitle = '',
    children,
  }: {
    /** 本机上那份图片的绝对路径。 */
    path: string;
    /** 无障碍名称 / 悬停提示（一般是这条文件消息的名字）。 */
    label?: string;
    /**
     * 是不是实况照片（Live Photo）：列表统一走 `image_thumb_data_url` 缩略图通道；该命令也会
     * 按内容返回 `live`，因此旧版本图片消息即使没有此 prop 也能自动显示 LIVE 徽标。
     */
    live?: boolean;
    /** 点缩略图（看大图）。没给就只是个不可点的预览。 */
    onopen?: () => void;
    /** 缩略图真正挂上（`<img>` 的 `load`）时通知宿主：图片高度此刻才定下来，会话那边据此重新吸底。 */
    onlayout?: () => void;
    /**
     * 铺满宿主（会话气泡）：去掉缩略图自己的边框、底色与圆角，图片贴齐容器边缘，
     * 圆角跟着宿主走。宿主要相应地把自身内边距让出来（见 `main.css` / `mobile.css`
     * 的 `.chat-bubble-media` / `.bubble.media`）。
     */
    flush?: boolean;
    /** 缩略图是宿主 `dragOut` 的把手（桌面会话气泡里可直接拖出这一项）。 */
    dragHandle?: boolean;
    /** 可拖时的悬停提示（覆盖默认的「点一下看大图」）；空 = 用默认文案。 */
    dragTitle?: string;
    /** 读不出来时画它（调用方给的是那条气泡原来的"文件图标 + 名字"样式）。 */
    children?: Snippet;
  } = $props();

  let url = $state('');
  let failed = $state(false);
  let loaded = $state(false);
  /** 内容探测出的实况标记：旧版图片消息没有 `live` prop，也据此显示 LIVE 徽标。 */
  let detectedLive = $state(false);
  const isLive = $derived(live || detectedLive);
  /**
   * 上一次认领的路径与通道（**非响应式**：只用来挡住 `path` / `live` 没变时的重跑）。
   *
   * 调用处写的是 `path={item.path}`，Svelte 编译成 `get path() { return item.path }` ——
   * 会话每次快照都重建 item 对象，这个 getter 的依赖是 **item 本身**，不是路径字符串。
   * 于是每条新消息都会让这个 effect 重跑一次。以前它无条件 `url = ''`：缩略图闪回占位行，
   * 而会话的吸底恰好量在那一瞬，图片回来后高度差就成了“差半行”。路径与 live 标记没变就别动。
   */
  let shownKey: string | null = null;
  /** 取数代号：换到另一条图片时旧回包作废。 */
  let request = 0;
  let alive = true;
  onDestroy(() => {
    alive = false;
  });

  $effect(() => {
    const target = path;
    const liveProp = live;
    const key = `${liveProp ? 'live' : 'img'}:${target}`;
    if (key === shownKey) return;
    shownKey = key;
    detectedLive = liveProp;
    url = '';
    failed = false;
    loaded = false;
    const token = ++request;
    if (!target) return;
    const load = (attempt: number) => {
      // 列表只用缩略图：Live 不再把整份含视频的原文件 base64 进 IPC/WebView，普通大图也缩小。
      void imageThumb(target)
        .then(async (thumb) => {
          if (!alive || token !== request) return;
          detectedLive = thumb.live;
          // 先让浏览器解码完成再挂 <img>：否则从骨架切到图片的那一帧里，
          // 透明底的 `<img>` 会先露出后面的蓝色气泡，看起来就是闪一下蓝。
          await decodeImage(thumb.url);
          if (alive && token === request) url = thumb.url;
        })
        .catch((e) => {
          if (!alive || token !== request) return;
          // 共享在途请求被别的路（如旧版关闭大图）作废时重试一次，不进入永久失败态。
          if (isImageRequestSuperseded(e) && attempt < 1) {
            load(attempt + 1);
            return;
          }
          failed = true;
        });
    };
    load(0);
  });

  /** 预解码一张 data URL；成功后再交给下方的 `<img>`，避免首帧空白。 */
  function decodeImage(src: string): Promise<void> {
    return new Promise((resolve, reject) => {
      const probe = new Image();
      let settled = false;
      const finish = (ok: boolean) => {
        if (settled) return;
        settled = true;
        if (ok) resolve();
        else reject(new Error('image decode failed'));
      };
      probe.onload = () => finish(probe.naturalWidth > 0);
      probe.onerror = () => finish(false);
      probe.src = src;
      if (typeof probe.decode === 'function') {
        probe.decode().then(
          () => finish(true),
          () => {
            if (probe.complete) finish(probe.naturalWidth > 0);
          },
        );
      } else if (probe.complete) {
        finish(probe.naturalWidth > 0);
      }
    });
  }

  function onImageLoad() {
    loaded = true;
    onlayout?.();
  }

  // 数据 URL 拿到了但浏览器解码不了（文件损坏、不是浏览器认的图片）也退回 fallback。
  function onImageError() {
    loaded = false;
    url = '';
    failed = true;
  }
</script>

{#if url}
  {#if onopen}
    <button
      class="ip-thumb"
      class:flush
      class:loaded
      type="button"
      data-drag-handle={dragHandle ? 'true' : undefined}
      title={dragTitle || t('点一下看大图')}
      aria-label={t('看大图：{label}', { label: label || t('图片') })}
      onclick={onopen}
    >
      <img src={url} alt={label || t('图片')} draggable="false" onload={onImageLoad} onerror={onImageError} />
      {#if isLive}<span class="live-badge ip-live" title={t('实况照片')}><Icon name="livephoto" /></span>{/if}
    </button>
  {:else}
    <span class="ip-thumb static" class:flush class:loaded>
      <img src={url} alt={label || t('图片')} draggable="false" onload={onImageLoad} onerror={onImageError} />
      {#if isLive}<span class="live-badge ip-live" title={t('实况照片')}><Icon name="livephoto" /></span>{/if}
    </span>
  {/if}
{:else if path && !failed}
  {#if onopen}
    <button
      class="ip-placeholder"
      class:flush
      type="button"
      data-drag-handle={dragHandle ? 'true' : undefined}
      title={dragTitle || t('点一下看大图')}
      aria-label={t('看大图：{label}', { label: label || t('图片') })}
      aria-busy="true"
      onclick={onopen}
    >{#if isLive}<span class="live-badge ip-live" title={t('实况照片')}><Icon name="livephoto" /></span>{/if}</button>
  {:else}
    <span class="ip-placeholder" class:flush role="img" aria-label={label || t('图片')} aria-busy="true">{#if isLive}<span class="live-badge ip-live" title={t('实况照片')}><Icon name="livephoto" /></span>{/if}</span>
  {/if}
{:else}
  {@render children?.()}
{/if}

<style>
  /* 只用基础色板里的变量（不写 `color-mix()` / `oklch()`）：这份样式会进产物那份 CSS，
     而移动端产物要过 Chrome 90 的兼容门禁，见 `scripts/check-compat.mjs`。 */
  .ip-thumb {
    position: relative;
    display: block;
    padding: 0;
    border: 1px solid var(--border);
    border-radius: 10px;
    background: var(--fg-soft);
    overflow: hidden;
    cursor: zoom-in;
    line-height: 0;
    max-width: 168px;
  }
  .ip-thumb.static { cursor: default; }
  /* 铺满气泡的那一档：边框与底色都不要，圆角跟气泡（宿主的 border-radius）走 ——
     `inherit` 拿到的就是宿主那条（含左下/右下 4px 的那一角）。图片由 `overflow: hidden`
     裁成同一个圆角，所以气泡边缘不会露出自己的一圈白边。 */
  .ip-thumb.flush {
    border: 0;
    border-radius: inherit;
    background: none;
  }
  /* 图片尚未触发 load 前先垫不透明骨架色：即使浏览器还要解码一帧，
     露出来的也是浅灰而不是气泡的蓝色。load 后 flush 恢复透明，透明 PNG 仍透出气泡。 */
  .ip-thumb:not(.loaded),
  .ip-thumb.flush:not(.loaded) {
    background: var(--surface-2);
  }
  .ip-thumb img {
    display: block;
    width: auto;
    height: auto;
    max-width: 168px;
    max-height: 168px;
    object-fit: contain;
  }
  /* 图片加载中：固定尺寸的骨架块 + 柔和扫光。底色用不透明 surface-2，
     铺在蓝色气泡里也不会透出气泡底色（旧占位用半透明 fg-soft，进会话时会闪一块蓝底）。 */
  .ip-placeholder {
    position: relative;
    box-sizing: border-box;
    display: block;
    width: 168px;
    max-width: 100%;
    height: 112px;
    padding: 0;
    border: 1px solid var(--border);
    border-radius: 10px;
    background-color: var(--surface-2);
    background-image: linear-gradient(100deg, transparent 20%, rgba(255, 255, 255, 0.68) 40%, transparent 60%);
    background-size: 200% 100%;
    background-position: 200% 0;
    animation: ip-skeleton 1.35s ease-in-out infinite;
    cursor: default;
    line-height: 0;
  }
  .ip-placeholder.flush {
    border: 0;
    border-radius: inherit;
  }
  button.ip-placeholder { cursor: zoom-in; }
  /* 缩略图上的 LIVE 角标：正常预览与加载占位都直接叠在图上；失败分支退回文件行，
     文件行本身已带 LIVE 徽标（ConvoPanel / ChatScreen 的 fileRow / fileBubbleBody）。 */
  .ip-live {
    position: absolute;
    top: calc(4 * var(--u, 1px));
    left: calc(4 * var(--u, 1px));
    z-index: 1;
    width: calc(20 * var(--u, 1px));
    height: calc(20 * var(--u, 1px));
    margin: 0;
    background: var(--accent);
    color: var(--surface);
    pointer-events: none;
  }
  .ip-live :global(.ic) {
    width: calc(12 * var(--u, 1px));
    height: calc(12 * var(--u, 1px));
    stroke-width: 2;
  }
  @keyframes ip-skeleton {
    from { background-position: 200% 0; }
    to { background-position: -200% 0; }
  }
  @media (prefers-reduced-motion: reduce) {
    .ip-placeholder { animation: none; background-image: none; background-position: 0 0; }
  }
</style>