/**
 * 把一个元素滚到滚动容器中央：**只动容器自己的 `scrollTop`**。
 *
 * 不要换成 `element.scrollIntoView()`：它会滚动**所有**可滚祖先。外层 `.panel` / `body`
 * 虽然写着 `overflow: hidden`，程序化滚动照样生效 —— 会话里点引用跳回原消息时，整个主面板
 * 会被往上卷一截，顶部按钮被裁到窗口外、点不到（用户反馈必现）。这里按 rect 差值算，
 * 只改传入的这一层滚动容器。
 */
export function centerInScroller(container: HTMLElement, target: HTMLElement): void {
  const box = container.getBoundingClientRect();
  const item = target.getBoundingClientRect();
  // 目标当前在容器视口里的偏移 + 容器已经滚过的量 = 目标在内容坐标里的位置。
  // 再减去「剩余可视高度的一半」，就是让它落在正中间该有的 scrollTop。
  const top = container.scrollTop + (item.top - box.top) - (container.clientHeight - item.height) / 2;
  const max = Math.max(0, container.scrollHeight - container.clientHeight);
  container.scrollTo({ top: Math.max(0, Math.min(top, max)), behavior: 'smooth' });
}