/**
 * 目录树每层首批渲染、以及每次「显示更多」追加的条目数。
 *
 * 后端单层最多返回 10000 项；一次把整层挂进 DOM（每行带图标、时间与事件）在几千项时
 * 会明显卡顿。先渲染前这么多项，其余仍留在内存里的完整数组里，由用户按需追加。
 */
export const TREE_PAGE_SIZE = 200;

/**
 * 目录树的「显示更多」改为滚动到附近自动加载：按钮进入视口（含 160px 预加载边距）后
 * 自动触发点击；若追加后按钮仍在视口内（一页填不满屏幕），短暂间隔后继续追加，直到
 * 按钮被推到屏幕外或目录已经全部加载。键盘聚焦与手动点击仍然照旧可用。
 */
export function autoMore(node: HTMLElement) {
  let visible = false;
  let timer: number | undefined;
  const maybe = () => {
    clearTimeout(timer);
    if (!visible || !node.isConnected) return;
    node.click();
    timer = window.setTimeout(maybe, 120);
  };
  const io = new IntersectionObserver(
    (entries) => {
      visible = entries.some((e) => e.isIntersecting);
      if (visible) maybe();
      else window.clearTimeout(timer);
    },
    { rootMargin: '160px 0px' },
  );
  io.observe(node);
  return {
    destroy() {
      io.disconnect();
      window.clearTimeout(timer);
    },
  };
}
