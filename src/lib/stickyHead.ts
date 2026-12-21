// 设置页分组标题吸顶时给标题加 .is-stuck，用来显示底部细分隔线。
// 不引入滚动位置状态，只读取几何信息，rAF 合并滚动事件。
export function stickyHead(node: HTMLElement) {
  let root: HTMLElement | null = null;
  let raf = 0;

  const update = () => {
    raf = 0;
    if (!root) return;
    const rootTop = root.getBoundingClientRect().top;
    const box = node.getBoundingClientRect();
    const stuck = root.scrollTop > 0 && box.top <= rootTop + 0.5 && box.bottom > rootTop + 1;
    node.classList.toggle('is-stuck', stuck);
  };

  const schedule = () => {
    if (!raf) raf = requestAnimationFrame(update);
  };

  const attach = () => {
    root = node.closest<HTMLElement>('.sheet-body, .appmain');
    if (root) root.addEventListener('scroll', schedule, { passive: true });
    window.addEventListener('resize', schedule, { passive: true });
    update();
  };

  attach();

  return {
    destroy() {
      if (raf) cancelAnimationFrame(raf);
      root?.removeEventListener('scroll', schedule);
      window.removeEventListener('resize', schedule);
      node.classList.remove('is-stuck');
    },
  };
}
