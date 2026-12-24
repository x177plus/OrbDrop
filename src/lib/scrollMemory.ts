/**
 * Which scroll position each top-level view was left at, kept only in memory.
 *
 * Tab and file-segment switches tear down the page DOM while the outer scroller
 * stays mounted, so the browser resets its `scrollTop`. Remember it by view key
 * and put it back after the new view has rendered.
 */
const positions = new Map<string, number>();

export function rememberScrollPosition(key: string, top: number): void {
  if (!key || !Number.isFinite(top)) return;
  positions.set(key, Math.max(0, top));
}

export function restoreScrollPosition(el: HTMLElement | null, key: string): void {
  if (!el || !key) return;
  const target = Math.max(0, positions.get(key) ?? 0);
  const apply = () => {
    const max = Math.max(0, el.scrollHeight - el.clientHeight);
    el.scrollTop = Math.min(target, max);
    return max >= target - 0.5;
  };
  if (apply()) return;

  // The new view can still be filling in its list on the frame after mount.
  // Keep trying briefly for the target height; stop the moment the user takes over.
  let frames = 0;
  let cancelled = false;
  let raf = 0;
  const cleanup = () => {
    el.removeEventListener('wheel', stop);
    el.removeEventListener('touchstart', stop);
    el.removeEventListener('pointerdown', stop);
    if (raf) cancelAnimationFrame(raf);
  };
  function stop() {
    cancelled = true;
    cleanup();
  }
  el.addEventListener('wheel', stop, { passive: true });
  el.addEventListener('touchstart', stop, { passive: true });
  el.addEventListener('pointerdown', stop, { passive: true });

  const step = () => {
    if (cancelled || !el.isConnected || apply() || frames++ >= 20) {
      cleanup();
      return;
    }
    raf = requestAnimationFrame(step);
  };
  raf = requestAnimationFrame(step);
}
