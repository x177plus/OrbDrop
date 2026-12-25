export interface CenterScrollResult {
  /** 目标滚动位置（已夹在容器可滚动范围内）。 */
  top: number;
  /** 本次需要滚动的距离（像素，非负）；0 表示零位移，浏览器可能不派发 scroll 事件。 */
  distance: number;
  /** 定位完成：即时定位 / 零位移已 resolve；平滑滚动在 scrollend 或滚动静默后 resolve。 */
  done: Promise<void>;
}

export interface JumpPinResult {
  /** 跳转后是否仍贴着底部（继续跟随最新消息）。 */
  pinned: boolean;
  /** 只到当前渲染窗口底部、完整时间线还有后续：保持不吸底并加载更晚一段。 */
  loadLater: boolean;
  /** 确实落在完整时间线底部：清零未读数。 */
  clearUnseen: boolean;
}

/**
 * 跳转定位后的吸底判定（桌面 `ConvoPanel` 与移动 `ChatScreen` 共用）。
 *
 * `atBottom` 只说明滚动到了**当前渲染窗口**的底部；窗口外还有消息（`hasLater`）时完整
 * 时间线并没有到底，不能把 `pinned` 置回 true —— 否则后续吸底 effect 会把刚定位到的
 * 未读/引用消息拉回最新一段。
 */
export function resolveJumpPin(atBottom: boolean, hasLater: boolean): JumpPinResult {
  if (atBottom && hasLater) return { pinned: false, loadLater: true, clearUnseen: false };
  if (atBottom) return { pinned: true, loadLater: false, clearUnseen: true };
  return { pinned: false, loadLater: false, clearUnseen: false };
}
/**
 * 第一条未读分隔线是否已经完整落在聊天记录视口内（桌面 `ConvoPanel` 与移动 `ChatScreen` 共用）。
 *
 * 短会话里分隔线本来就在屏幕内，不必再显示「跳到第一条未读」；被吸顶日期条（`.chat-day`）
 * 盖住的那一截不算可见。分隔线不在当前渲染窗口里（节点不存在）时返回 false —— 此时入口还要
 * 负责展开更早的窗口。
 */
export function unreadDividerInView(scroller: HTMLElement): boolean {
  const node = scroller.querySelector<HTMLElement>('.chat-unread');
  if (!node) return false;
  const view = scroller.getBoundingClientRect();
  const rect = node.getBoundingClientRect();
  if (view.height <= 0 || rect.height <= 0) return false;
  let top = view.top;
  for (const day of scroller.querySelectorAll<HTMLElement>('.chat-day')) {
    const d = day.getBoundingClientRect();
    // 只有吸在视口顶部的那条日期条会盖住内容；还在自然位置上的日期条不参与遮挡。
    if (d.top <= view.top + 1 && d.bottom > top) top = d.bottom;
  }
  return rect.top >= top - 2 && rect.bottom <= view.bottom + 2;
}

/**
 * 把一个元素滚到滚动容器中央：**只动容器自己的 `scrollTop`**。
 *
 * 不要换成 `element.scrollIntoView()`：它会滚动**所有**可滚祖先。外层 `.panel` / `body`
 * 虽然写着 `overflow: hidden`，程序化滚动照样生效 —— 会话里点引用跳回原消息时，整个主面板
 * 会被往上卷一截，顶部按钮被裁到窗口外、点不到（用户反馈必现）。这里按 rect 差值算，
 * 只改传入的这一层滚动容器。
 *
 * 平滑滚动完成不保证再派发一次 `scroll`（短会话 / 目标本来就在当前滚动位置更不会派发），
 * 返回的 `done` 让调用方在定位结束后主动按实际位置重算吸底状态。
 */
export function centerInScroller(
  container: HTMLElement,
  target: HTMLElement,
  behavior: ScrollBehavior = 'smooth',
): CenterScrollResult {
  const box = container.getBoundingClientRect();
  const item = target.getBoundingClientRect();
  // 目标当前在容器视口里的偏移 + 容器已经滚过的量 = 目标在内容坐标里的位置。
  // 再减去「剩余可视高度的一半」，就是让它落在正中间该有的 scrollTop。
  const top = container.scrollTop + (item.top - box.top) - (container.clientHeight - item.height) / 2;
  const max = Math.max(0, container.scrollHeight - container.clientHeight);
  const dest = Math.max(0, Math.min(top, max));
  const from = container.scrollTop;
  const distance = Math.abs(dest - from);
  container.scrollTo({ top: dest, behavior });
  if (behavior !== 'smooth' || distance <= 0.5) {
    return { top: dest, distance, done: Promise.resolve() };
  }

  // 平滑滚动：优先听 scrollend（新引擎），旧 WebView 没有它时按滚动静默窗口兜底。
  const done = new Promise<void>((resolve) => {
    let settled = false;
    let idleTimer: ReturnType<typeof setTimeout> | undefined;
    let capTimer: ReturnType<typeof setTimeout> | undefined;
    const finish = () => {
      if (settled) return;
      settled = true;
      container.removeEventListener('scrollend', finish);
      container.removeEventListener('scroll', onScroll);
      if (idleTimer !== undefined) clearTimeout(idleTimer);
      if (capTimer !== undefined) clearTimeout(capTimer);
      resolve();
    };
    const onScroll = () => {
      if (idleTimer !== undefined) clearTimeout(idleTimer);
      idleTimer = setTimeout(finish, 120);
    };
    container.addEventListener('scrollend', finish);
    container.addEventListener('scroll', onScroll, { passive: true });
    // 首帧滚动事件迟迟不来时也收尾；硬上限兜住极端情况，避免 Promise 永远悬着。
    idleTimer = setTimeout(finish, 400);
    capTimer = setTimeout(finish, 1200);
  });
  return { top: dest, distance, done };
}
