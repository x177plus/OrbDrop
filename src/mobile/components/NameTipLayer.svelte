<script lang="ts">
  import { getNameTip, hideNameTip } from "../nameTip.svelte";

  const GAP = 6;
  const MARGIN = 16;

  let bubble = $state<HTMLDivElement | null>(null);
  let pos = $state({ x: 0, y: 0 });
  let scrollTick = $state(0);
  let tip = $derived(getNameTip());

  /**
   * 默认落在名称下方；下方放不下就翻到上方；水平方向夹在屏幕两侧 MARGIN 内。
   * 气泡自身有 `max-height` 与内部滚动，特别长的名称也不会被裁掉。
   */
  $effect(() => {
    const t = tip;
    const node = bubble;
    scrollTick;
    if (!t || !node) return;
    if (!t.trigger.isConnected) {
      hideNameTip();
      return;
    }
    const rect = t.trigger.getBoundingClientRect();
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    if (rect.bottom < 0 || rect.top > vh) {
      hideNameTip();
      return;
    }
    // 底部导航占住的那一条不算可用区域，气泡不许压到它上面。
    const tabbar = document.querySelector(".tabbar")?.getBoundingClientRect();
    const bottomLimit = tabbar && tabbar.height > 0 ? Math.min(vh, tabbar.top) : vh;
    const w = node.offsetWidth;
    const h = node.offsetHeight;
    const center = rect.left + rect.width / 2;
    const x = Math.min(
      Math.max(MARGIN, center - w / 2),
      Math.max(MARGIN, vw - w - MARGIN),
    );
    const below = rect.bottom + GAP;
    const above = rect.top - GAP - h;
    const y =
      below + h <= bottomLimit - MARGIN
        ? below
        : above >= MARGIN
          ? above
          : Math.max(MARGIN, bottomLimit - h - MARGIN);
    pos = { x, y };
  });

  // 列表滚动 / 窗口尺寸变化时跟着触发点走；气泡内部滚动不重新定位。
  $effect(() => {
    const onScroll = (e: Event) => {
      if (e.target instanceof Element && e.target.closest(".name-tip")) return;
      scrollTick++;
    };
    const onResize = () => scrollTick++;
    window.addEventListener("scroll", onScroll, true);
    window.addEventListener("resize", onResize);
    return () => {
      window.removeEventListener("scroll", onScroll, true);
      window.removeEventListener("resize", onResize);
    };
  });

  $effect(() => {
    if (!tip) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") hideNameTip();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  });

  $effect(() => () => hideNameTip());
</script>

{#if tip}
  <div class="name-tip-layer">
    <div
      class="name-tip-scrim"
      role="presentation"
      onclick={hideNameTip}
      oncontextmenu={(e) => e.preventDefault()}
    ></div>
    <div class="name-tip" role="tooltip" bind:this={bubble} style="left:{pos.x}px; top:{pos.y}px">
      {tip.text}
    </div>
  </div>
{/if}
