<script lang="ts">
  import Icon from '$lib/components/Icon.svelte';
  import { liveProbe } from '$lib/api';
  import { imagePreview, imageThumb, isImageRequestSuperseded, liveVideoDataUrl } from '$lib/images';
  import { getLocale, t } from '$lib/i18n.svelte';
  import { onDestroy, tick, untrack } from 'svelte';

  /**
   * 「看大图」：会话里点一下那张缩略图，就在这一层上把它整张摊开（桌面端与移动端共用）。
   *
   * 关得掉（点图片 / 点背景 / Esc / 「关闭」），也能交给系统（「用系统程序打开」）。
   * 图片区吃满剩余高度、自己滚，操作条永远在最后一行。打开时先显示缩略图，再换成后端生成的
   * 显示尺寸预览（最长边 1024，Live 取静态主图），不再把整份数 MB 原图/主图塞进 WebView。
   *
   * 实况照片（`live`）：**直接在原图的位置上**播放追加 MP4 —— `<video>` 叠在同一张图片上，
   * 没有控制条、没有黑框；按住图片超过长按时长开始播放，松手立即停止并回到封面静态图。
   */
  let {
    path,
    name,
    live = false,
    onclose,
    onopenfile,
    onsave,
  }: {
    path: string;
    name: string;
    /** 是不是实况照片（Live Photo）：图片上直接按住播放追加 MP4。 */
    live?: boolean;
    onclose: () => void;
    /** 用系统默认程序打开这一份（与点普通文件消息同一件事）。 */
    onopenfile: () => void;
    /** 把这张图复制到系统的相册（只在手机上给）。 */
    onsave?: () => void;
  } = $props();

  /** 按住多久开始播放实况（防误触；松开立即停止）。 */
  const LONG_PRESS_MS = 360;
  /** 按住期间允许的抖动上限（像素）；超过就按拖动处理。 */
  const LONG_PRESS_MOVE_PX = 4;

  let url = $state('');
  /** 先出的缩略图：显示预览还在生成时先顶住画面，不白屏等待。 */
  let thumbUrl = $state('');
  let failed = $state(false);
  /** 实况标记可能只来自消息记录：打开时按内容再探测一次（旧版本消息也能播放）。 */
  let detectedLive = $state(false);
  const isLive = $derived(live || detectedLive);

  /** 追加 MP4 是否正在画面上播放（`onplay`/`onpause` 驱动）。 */
  let playing = $state(false);
  let videoUrl = $state('');
  let playError = $state('');
  let videoEl = $state<HTMLVideoElement | null>(null);

  /** 图片区（可滚的按钮）：拖拽平移直接改它的 `scrollLeft` / `scrollTop`。 */
  let stageEl = $state<HTMLButtonElement | null>(null);
  let pan: { x: number; y: number; left: number; top: number; moved: boolean } | null = null;
  let afterPan = false;

  /** 计时器与按住状态（非响应式，避免把指针事件写进 effect 依赖）。 */
  let pressTimer: ReturnType<typeof setTimeout> | null = null;
  let pressStart: { x: number; y: number } | null = null;
  let holding = false;
  let suppressClick = false;
  /** 当前加载/播放请求所属的生命周期与换图代号：旧回包作废。 */
  let alive = true;
  let request = 0;
  let probeSettled = false;
  let videoPromise: Promise<string> | null = null;
  let videoToken = -1;

  function clearPress() {
    if (pressTimer !== null) {
      clearTimeout(pressTimer);
      pressTimer = null;
    }
    pressStart = null;
  }

  /** 彻底卸载视频（换图/关闭/解码失败）。 */
  function unloadVideo() {
    const el = videoEl;
    if (el) {
      el.pause();
      el.removeAttribute('src');
      el.load();
    }
    playing = false;
    videoUrl = '';
  }

  /** 松手/取消：停止并回到封面静态图（保留已加载的 video URL，下次按住不用重取）。 */
  function stopPlayback() {
    holding = false;
    playing = false;
    const el = videoEl;
    if (el) {
      el.pause();
      try {
        el.currentTime = 0;
      } catch {
        // 元数据尚未就绪时忽略。
      }
    }
  }

  function showPlayError(e: unknown) {
    const raw = typeof e === 'string' ? e.trim() : e instanceof Error ? e.message.trim() : '';
    if (getLocale() === 'zh-CN' && raw) {
      playError = t('实况视频无法播放：{reason}', { reason: raw });
    } else {
      playError = t('实况视频播放失败');
    }
  }

  function ensureVideoUrl(target: string, token: number): Promise<string> {
    if (videoUrl) return Promise.resolve(videoUrl);
    if (videoPromise && videoToken === token) return videoPromise;
    const pending = liveVideoDataUrl(target)
      .then((next) => {
        if (!alive || token !== request) throw new Error('image request superseded');
        videoUrl = next;
        return next;
      })
      .finally(() => {
        if (videoPromise === pending) {
          videoPromise = null;
          videoToken = -1;
        }
      });
    videoPromise = pending;
    videoToken = token;
    return pending;
  }

  function prefetchVideo(target: string, token: number) {
    if (videoUrl || (videoPromise && videoToken === token)) return;
    void ensureVideoUrl(target, token).catch(() => {});
  }

  async function playVideo() {
    const el = videoEl;
    if (!el) return;
    try {
      el.muted = false;
      await el.play();
    } catch (e) {
      const errName = typeof DOMException !== 'undefined' && e instanceof DOMException ? e.name : '';
      if (errName === 'AbortError') return;
      if (errName === 'NotAllowedError') {
        try {
          el.muted = true;
          await el.play();
          return;
        } catch {
          // 继续走统一错误处理。
        }
      }
      holding = false;
      showPlayError(e);
    }
  }

  /** 按住达到阈值：取视频、把 `<video>` 叠到原图上开始播放（视频未到则等，松手即放弃）。 */
  async function beginHoldPlayback(token: number) {
    playError = '';
    const target = path;
    try {
      await ensureVideoUrl(target, token);
      if (!alive || token !== request || !holding) return;
      await tick();
      if (!alive || token !== request || !holding) return;
      const el = videoEl;
      if (!el) return;
      try {
        el.currentTime = 0;
      } catch {
        // 忽略未就绪。
      }
      await playVideo();
    } catch (e) {
      if (!alive || token !== request || !holding) return;
      holding = false;
      if (isLive || probeSettled) showPlayError(e);
    }
  }

  function onVideoPlay() {
    playing = true;
    playError = '';
  }

  function onVideoPause() {
    if (videoUrl) playing = false;
  }

  function onVideoError() {
    if (!videoUrl) return;
    const show = holding || playing;
    unloadVideo();
    holding = false;
    if (show) playError = t('实况视频播放失败');
  }

  function armPress(e: PointerEvent) {
    clearPress();
    pressStart = { x: e.clientX, y: e.clientY };
    const token = request;
    pressTimer = setTimeout(() => {
      pressTimer = null;
      pressStart = null;
      // 已知不是实况且探测已完成才放弃；探测未回来时先让后端试取视频。
      if (!isLive && probeSettled) return;
      suppressClick = true;
      pan = null;
      holding = true;
      void beginHoldPlayback(token);
    }, LONG_PRESS_MS);
  }

  function onStageDown(e: PointerEvent) {
    afterPan = false;
    suppressClick = false;
    clearPress();
    if (e.pointerType === 'mouse' && e.button !== 0) return;
    if (holding) return;
    const stage = stageEl;
    if (!stage) return;
    armPress(e);
    if (e.pointerType !== 'mouse') return;
    if (stage.scrollHeight <= stage.clientHeight && stage.scrollWidth <= stage.clientWidth) return;
    pan = { x: e.clientX, y: e.clientY, left: stage.scrollLeft, top: stage.scrollTop, moved: false };
    stage.setPointerCapture(e.pointerId);
  }

  function onStageMove(e: PointerEvent) {
    if (holding) return;
    if (pressTimer !== null && pressStart) {
      const dx = e.clientX - pressStart.x;
      const dy = e.clientY - pressStart.y;
      if (Math.abs(dx) + Math.abs(dy) >= LONG_PRESS_MOVE_PX) clearPress();
    }
    const stage = stageEl;
    if (!stage || !pan) return;
    const dx = e.clientX - pan.x;
    const dy = e.clientY - pan.y;
    if (!pan.moved && Math.abs(dx) + Math.abs(dy) < 4) return;
    pan.moved = true;
    clearPress();
    stage.scrollLeft = pan.left - dx;
    stage.scrollTop = pan.top - dy;
  }

  function onStageUp(e: PointerEvent) {
    clearPress();
    const stage = stageEl;
    if (stage?.hasPointerCapture(e.pointerId)) stage.releasePointerCapture(e.pointerId);
    if (holding) {
      stopPlayback();
      return;
    }
    if (pan) {
      const moved = pan.moved;
      pan = null;
      if (moved) afterPan = true;
    }
  }

  function onStageLeave() {
    clearPress();
    if (holding) stopPlayback();
    if (pan) pan = null;
  }

  function onStageClick() {
    if (suppressClick) {
      suppressClick = false;
      return;
    }
    if (afterPan) {
      afterPan = false;
      return;
    }
    if (holding || playing) return;
    onclose();
  }

  $effect(() => {
    const target = path;
    const knownLive = live;
    const token = ++request;
    // 换图时只写不读这些状态（untrack），避免把 videoEl/videoUrl 加进本 effect 的依赖。
    untrack(() => {
      clearPress();
      holding = false;
      unloadVideo();
      videoPromise = null;
      videoToken = -1;
      playError = '';
      url = '';
      thumbUrl = '';
      failed = false;
      detectedLive = knownLive;
      probeSettled = knownLive;
    });
    if (!target) return;
    const current = () => alive && token === request;

    const loadFull = () => {
      void imagePreview(target)
        .then((next) => {
          if (!current()) return;
          url = next;
          failed = false;
        })
        .catch(() => {
          if (!current()) return;
          // 已有缩略图就继续显示缩略图（显示预览失败不等于这张图读不出来）。
          if (!thumbUrl) failed = true;
        });
    };

    const markLive = () => {
      detectedLive = true;
      prefetchVideo(target, token);
    };

    const loadThumb = (attempt: number) => {
      void imageThumb(target)
        .then((thumb) => {
          if (!current()) return;
          thumbUrl = thumb.url;
          probeSettled = true;
          if (thumb.live) markLive();
        })
        .catch((e) => {
          if (!current()) return;
          if (isImageRequestSuperseded(e) && attempt < 1) {
            loadThumb(attempt + 1);
            return;
          }
          if (knownLive) return;
          void liveProbe([target])
            .then((probes) => {
              if (!current()) return;
              probeSettled = true;
              if (probes[0]?.state === 'live') markLive();
            })
            .catch(() => {
              if (!current()) return;
              probeSettled = true;
            });
        });
    };

    // 缩略图、显示预览、Live 视频三者并行取：打开大图不再等缩略图探测完才去解码预览。
    loadThumb(0);
    loadFull();
    if (knownLive) untrack(() => prefetchVideo(target, token));
  });

  onDestroy(() => {
    alive = false;
    clearPress();
    holding = false;
    const el = videoEl;
    if (el) {
      el.pause();
      el.removeAttribute('src');
      el.load();
    }
  });

  function onImageError() {
    if (url) {
      url = '';
      return;
    }
    if (thumbUrl) {
      thumbUrl = '';
    }
    failed = true;
  }
</script>

<svelte:window
  onkeydown={(e) => {
    if (e.key === 'Escape') onclose();
  }}
/>

<!-- 点背景关掉：这一层是"看它一眼"，不是第二个窗口。背景那一层做成**真的 button**
     （铺满整层、`aria-label` 说明它是干什么的），而不是给一个 `div` 挂 `onclick` ——
     前者键盘/读屏都能用，后者只是把"能点"画出来。 -->
<div class="iv-layer" role="dialog" aria-modal="true" tabindex="-1" aria-label={t('查看图片：{name}', { name })}>
  <button class="iv-scrim" type="button" aria-label={t('关闭大图')} onclick={onclose}></button>
  <div class="iv-body">
    <!-- 图片区本身就是那颗"收起"按钮：点图、点图旁空处都收，键盘回车上也一样。
         它同时是滚动容器 —— 长图按容器宽度铺开，超出高度就滚；操作条在它外面，永远看得见。
         实况照片：按住约 360ms 开始播放，`<video>` 直接叠在同一张图片上（无控制条、无黑框），
         松手立即暂停并把播放位置复位到 0，画面回到封面静态图。 -->
    <button
      class="iv-stage"
      class:live={isLive}
      class:playing
      bind:this={stageEl}
      type="button"
      aria-label={t('收起大图')}
      title={isLive ? t('点一下收起大图，长按播放实况') : t('点一下收起大图')}
      onclick={onStageClick}
      onpointerdown={onStageDown}
      onpointermove={onStageMove}
      onpointerup={onStageUp}
      onpointercancel={onStageUp}
      onpointerleave={onStageLeave}
      oncontextmenu={(e) => e.preventDefault()}
    >
      {#if url || thumbUrl}
        <span class="iv-media">
          <img
            class="iv-img"
            class:pending={!url && !!thumbUrl}
            src={url || thumbUrl}
            alt={name}
            draggable="false"
            onerror={onImageError}
          />
          {#if isLive && videoUrl}
            <!-- svelte-ignore a11y_media_has_caption -->
            <video
              class="iv-live-video"
              class:on={playing}
              bind:this={videoEl}
              src={videoUrl}
              loop
              playsinline
              preload="auto"
              onplay={onVideoPlay}
              onplaying={onVideoPlay}
              onpause={onVideoPause}
              onerror={onVideoError}
            ></video>
          {/if}
        </span>
      {:else if failed}
        <span class="iv-err">{t('这张图读不出来')}</span>
      {:else}
        <span class="iv-placeholder" role="img" aria-label={name} aria-busy="true"><Icon name="image" /></span>
      {/if}
    </button>
    {#if playError}
      <div class="iv-note" role="alert">{playError}</div>
    {/if}
    <div class="iv-bar">
      <span class="iv-name" title={name}>{name}</span>
      {#if onsave}<button class="iv-btn" type="button" onclick={onsave}>{t('保存到相册')}</button>{/if}
      <button class="iv-btn" type="button" onclick={onopenfile}>{t('用系统程序打开')}</button>
      <button class="iv-btn" type="button" onclick={onclose}>{t('关闭')}</button>
    </div>
  </div>
</div>

<style>
  /* 只用基础色板里的变量与 rgba（不写 `color-mix()` / `oklch()`）：这份样式进产物那份 CSS，
     移动端产物要过 Chrome 90 的兼容门禁，见 `scripts/check-compat.mjs`。 */
  .iv-layer {
    position: absolute;
    inset: 0;
    z-index: 95;
    display: flex;
    flex-direction: column;
    padding: 12px;
    background: rgba(0, 0, 0, 0.62);
  }
  /* 铺满整层的关闭按钮（在 `.iv-body` 底下）：点哪儿都算关，但它是真的可聚焦元素。 */
  .iv-scrim {
    position: absolute;
    inset: 0;
    z-index: 0;
    padding: 0;
    border: 0;
    background: transparent;
    cursor: zoom-out;
  }
  .iv-body {
    position: relative;
    z-index: 1;
    flex: 1 1 auto;
    min-height: 0;
    display: flex;
    flex-direction: column;
    gap: 8px;
    width: 100%;
    /* 只有图区和操作条吃指针：它们之间的缝、图区外的边，点下去落到背后那颗关闭按钮上。 */
    pointer-events: none;
  }
  /* 图片区：滚的是这一块，不是整层 —— 图再长也顶不走下面那条操作栏。
     它自己就是颗按钮（点图 / 点图旁空处都收起），所以平时看起来要完全不像按钮。 */
  .iv-stage {
    flex: 1 1 auto;
    min-height: 0;
    display: flex;
    width: 100%;
    padding: 0;
    border: 0;
    background: transparent;
    overflow: auto;
    overscroll-behavior: contain;
    cursor: zoom-out;
    pointer-events: auto;
    /* 滚动条不画出来（长图照样滚）：一条灰杠贴在图片右边，比图本身还显眼。
       三种写法覆盖 Chromium/WebView、Firefox 与旧 Edge —— 与 `.appmain` / `.chatlog` 同一套。 */
    scrollbar-width: none;
    -ms-overflow-style: none;
  }
  .iv-stage.playing {
    cursor: default;
  }
  .iv-stage::-webkit-scrollbar {
    display: none;
  }
  /* 图片与叠加播放的视频共用同一块盒子：视频 absolute 铺满它，位置/大小与原图完全一致。
     长图按容器宽度铺开（`max-width` 不是 `max-height`）：超出那一截交给上面的滚动；
     `margin: auto` 让装得下的图居中；装不下时 auto 外边距按 0 算，起点仍在左上角。 */
  .iv-media {
    position: relative;
    display: block;
    flex: none;
    max-width: 100%;
    margin: auto;
    border-radius: 10px;
    line-height: 0;
    overflow: hidden;
  }
  .iv-img {
    display: block;
    margin: 0;
    max-width: 100%;
    height: auto;
    border-radius: inherit;
    background: var(--surface);
    animation: iv-fade-in 140ms ease-out both;
  }
  /* 实况照片禁止长按弹出系统图片菜单 / 选中图片；其他交互（点击收起、平移）不变。 */
  .iv-stage .iv-img {
    -webkit-touch-callout: none;
    -webkit-user-select: none;
    user-select: none;
  }
  /* 大图还在读盘：缩略图先顶着看，不加遮罩也不改尺寸，只做轻微模糊提示「在加载」。 */
  .iv-stage .iv-img.pending {
    filter: blur(1px);
    opacity: 0.92;
    transition: filter 120ms ease, opacity 120ms ease;
  }
  /* 实况播放：没有控制条、边框、底色，直接盖在原图位置上；隐藏时完全透明露出封面静态图。 */
  .iv-live-video {
    position: absolute;
    inset: 0;
    display: block;
    width: 100%;
    height: 100%;
    border: 0;
    border-radius: inherit;
    background: transparent;
    object-fit: contain;
    opacity: 0;
    pointer-events: none;
  }
  .iv-live-video.on {
    opacity: 1;
  }
  .iv-placeholder {
    box-sizing: border-box;
    display: flex;
    align-items: center;
    justify-content: center;
    width: 168px;
    max-width: 100%;
    height: 112px;
    margin: auto;
    border: 1px solid var(--border);
    border-radius: 10px;
    background: var(--surface);
    color: var(--muted);
    line-height: 0;
  }
  .iv-placeholder :global(.ic) {
    width: 26px;
    height: 26px;
    opacity: 0.45;
  }
  @keyframes iv-fade-in {
    from { opacity: 0; }
    to { opacity: 1; }
  }
  @media (prefers-reduced-motion: reduce) {
    .iv-img { animation: none; }
  }
  .iv-err {
    display: block;
    margin: auto;
    max-width: 100%;
    padding: 10px 12px;
    border-radius: 10px;
    background: var(--surface);
    color: var(--muted);
    font-size: var(--fs-xs);
    line-height: var(--lh-body);
  }
  .iv-note {
    flex: none;
    padding: 6px 10px;
    border-radius: 10px;
    background: var(--surface);
    color: var(--muted);
    font-size: var(--fs-xs);
    line-height: var(--lh-body);
    pointer-events: none;
    word-break: break-word;
  }
  .iv-bar {
    flex: none;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
    padding: 6px 8px;
    border-radius: 10px;
    background: var(--surface);
    pointer-events: auto;
  }
  .iv-name {
    flex: 1 1 60px;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-family: var(--font-display);
    font-size: var(--fs-xs);
    color: var(--fg);
  }
  .iv-btn {
    flex: none;
    padding: 4px 9px;
    border: 1px solid var(--border);
    border-radius: 8px;
    background: var(--surface);
    color: var(--fg);
    font-size: var(--fs-xs);
    white-space: nowrap;
    cursor: pointer;
  }
  /* 320px 小窗 / 英文长按钮：操作栏允许换行，按钮不会被挤出可见区域。 */
  @media (max-width: 360px) {
    .iv-bar {
      gap: 4px;
      padding: 4px 6px;
    }
    .iv-btn {
      padding: 3px 7px;
    }
  }
  .iv-btn:disabled {
    opacity: 0.55;
    cursor: default;
  }
</style>
