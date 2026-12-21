<script lang="ts">
  import { onDestroy, type Snippet } from "svelte";

  let { open, children }: { open: boolean; children: Snippet } = $props();

  const REDUCED =
    typeof matchMedia === "function" &&
    matchMedia("(prefers-reduced-motion: reduce)").matches;
  const DURATION = REDUCED ? 0 : 220;

  let outer = $state<HTMLDivElement | null>(null);
  let inner = $state<HTMLDivElement | null>(null);
  let timer: ReturnType<typeof setTimeout> | null = null;
  let observer: ResizeObserver | null = null;
  let animating = false;
  let wantedOpen = false;
  let targetHeight = 0;
  let first = true;

  function clearTimer(): void {
    if (timer !== null) {
      clearTimeout(timer);
      timer = null;
    }
  }

  function finish(): void {
    const el = outer;
    if (!el) return;
    clearTimer();
    animating = false;
    el.style.transition = "none";
    el.style.height = wantedOpen ? "auto" : "0px";
    el.style.visibility = wantedOpen ? "visible" : "hidden";
    el.style.pointerEvents = wantedOpen ? "" : "none";
  }

  function scheduleFinish(): void {
    clearTimer();
    if (DURATION === 0) {
      finish();
      return;
    }
    timer = setTimeout(finish, DURATION + 30);
  }

  function animate(isOpen: boolean): void {
    const el = outer;
    const content = inner;
    if (!el || !content) return;
    wantedOpen = isOpen;
    clearTimer();
    animating = true;

    // 先去掉过渡，把当前真实高度钉成起点：从 auto 或半途动画都能无缝接上。
    el.style.transition = "none";
    const start = el.getBoundingClientRect().height;
    el.style.height = `${start}px`;
    void el.offsetHeight;

    if (isOpen) {
      el.style.visibility = "visible";
      el.style.pointerEvents = "";
    } else {
      el.style.pointerEvents = "none";
    }

    const target = isOpen ? content.scrollHeight : 0;
    targetHeight = target;
    if (DURATION > 0) {
      el.style.transition = `height ${DURATION}ms cubic-bezier(.2,.8,.2,1)`;
    }
    el.style.height = `${target}px`;
    scheduleFinish();
  }

  $effect(() => {
    const isOpen = open;
    const el = outer;
    const content = inner;
    if (!el || !content) return;
    if (first) {
      first = false;
      wantedOpen = isOpen;
      el.style.transition = "none";
      el.style.height = isOpen ? "auto" : "0px";
      el.style.visibility = isOpen ? "visible" : "hidden";
      el.style.pointerEvents = isOpen ? "" : "none";
      return;
    }
    animate(isOpen);
  });

  $effect(() => {
    const content = inner;
    if (!content || typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(() => {
      if (!animating || !wantedOpen || !outer) return;
      // 展开途中内容从「加载中…」换成真实子项：目标高度跟到新的 scrollHeight。
      const target = content.scrollHeight;
      if (target <= 0 || outer.style.height === "auto") return;
      if (Math.abs(target - targetHeight) < 1) return;
      targetHeight = target;
      outer.style.height = `${target}px`;
      scheduleFinish();
    });
    ro.observe(content);
    observer = ro;
    return () => {
      ro.disconnect();
      if (observer === ro) observer = null;
    };
  });

  onDestroy(() => {
    clearTimer();
    observer?.disconnect();
  });
</script>

<div class="tree-anim" bind:this={outer} aria-hidden={!open}>
  <div class="tree-anim-inner" bind:this={inner}>
    {@render children()}
  </div>
</div>
