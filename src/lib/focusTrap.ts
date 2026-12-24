/**
 * 模态层的 Tab 焦点圈定（桌面弹窗与移动端底板共用）。
 *
 * 只处理 `Tab` / `Shift+Tab`：把焦点留在 `root` 内的可聚焦元素之间循环；`root` 没有
 * 可聚焦子项时落到容器自身（容器需带 `tabindex="-1"`）。方向键、Esc 等按键留给调用方。
 */
const FOCUSABLE_SELECTOR = [
  'button:not([disabled])',
  'input:not([disabled])',
  'select:not([disabled])',
  'textarea:not([disabled])',
  'a[href]',
  '[tabindex]:not([tabindex="-1"])',
].join(', ');

export function focusableWithin(root: HTMLElement | null): HTMLElement[] {
  if (!root) return [];
  return [...root.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR)].filter(
    (el) => el.getClientRects().length > 0 && !el.hasAttribute('inert') && el.tabIndex >= 0,
  );
}

export function trapTabKey(event: KeyboardEvent, root: HTMLElement | null): boolean {
  if (event.key !== 'Tab' || event.ctrlKey || event.metaKey || event.altKey) return false;
  if (!root) return false;
  const items = focusableWithin(root);
  if (items.length === 0) {
    event.preventDefault();
    root.focus({ preventScroll: true });
    return true;
  }
  const first = items[0];
  const last = items[items.length - 1];
  const active = document.activeElement;
  if (!(active instanceof HTMLElement) || !items.includes(active)) {
    event.preventDefault();
    (event.shiftKey ? last : first).focus();
    return true;
  }
  if (event.shiftKey && active === first) {
    event.preventDefault();
    last.focus();
    return true;
  }
  if (!event.shiftKey && active === last) {
    event.preventDefault();
    first.focus();
    return true;
  }
  return false;
}
