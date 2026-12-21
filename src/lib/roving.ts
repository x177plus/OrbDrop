/**
 * 列表 / 树的 roving tabindex：整张列表只保留一个 Tab 停留点，行间用方向键移动。
 *
 * - `mode: 'list'`：↑/↓/Home/End 在可见行间移动。
 * - `mode: 'tree'`：额外支持 → 展开目录 / 进入第一个子项，← 收起目录 / 回到父项。
 * - 鼠标点击仍走原有单手勢（文件行双击打开、箭头展开、开关切换），不改动 click/dblclick。
 * - 子项由 TreeCollapse 折叠时带 `aria-hidden="true"`，这里直接按不可见处理。
 */
export type RovingMode = 'list' | 'tree';

/**
 * 水平标签栏（`role="tablist"` + `role="tab"`）：Tab 只停在当前选中标签，
 * `←/→` 循环并立即激活，`Home/End` 跳首尾。
 *
 * 选中态由 `aria-selected="true"` 决定；鼠标点击或代码切换选中后自动同步 tabindex。
 */
export function tablist(node: HTMLElement) {
  function tabsNow(): HTMLElement[] {
    return Array.from(node.querySelectorAll<HTMLElement>('[role="tab"]')).filter(
      (tab) => !tab.hasAttribute('disabled') && tab.getAttribute('aria-disabled') !== 'true',
    );
  }

  function sync(): void {
    const tabs = tabsNow();
    if (!tabs.length) return;
    const selected = tabs.find((tab) => tab.getAttribute('aria-selected') === 'true') ?? tabs[0];
    for (const tab of tabs) {
      const tabIndex = tab === selected ? 0 : -1;
      if (tab.tabIndex !== tabIndex) tab.tabIndex = tabIndex;
    }
  }

  function onKeyDown(e: KeyboardEvent): void {
    if (e.defaultPrevented || e.isComposing || e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
    const target = e.target instanceof Element ? e.target.closest<HTMLElement>('[role="tab"]') : null;
    if (!target || !node.contains(target)) return;
    const tabs = tabsNow();
    const index = tabs.indexOf(target);
    if (index < 0) return;

    let nextIndex = -1;
    if (e.key === 'ArrowRight') nextIndex = (index + 1) % tabs.length;
    else if (e.key === 'ArrowLeft') nextIndex = (index - 1 + tabs.length) % tabs.length;
    else if (e.key === 'Home') nextIndex = 0;
    else if (e.key === 'End') nextIndex = tabs.length - 1;
    else return;

    e.preventDefault();
    e.stopPropagation();
    const next = tabs[nextIndex];
    if (!next) return;
    next.focus();
    if (next !== target) next.click();
  }

  const observer = new MutationObserver(sync);
  observer.observe(node, {
    childList: true,
    subtree: true,
    attributes: true,
    attributeFilter: ['aria-selected', 'disabled', 'aria-disabled', 'hidden'],
  });
  node.addEventListener('keydown', onKeyDown);
  sync();

  return {
    destroy() {
      observer.disconnect();
      node.removeEventListener('keydown', onKeyDown);
    },
  };
}

interface RovingOptions {
  mode?: RovingMode;
}

const ROW_SELECTOR = '[data-roving-row]';

export function roving(node: HTMLElement, initial: RovingOptions = {}) {
  let mode: RovingMode = initial.mode ?? 'list';
  let active: HTMLElement | null = null;
  let lastIndex = 0;
  let scheduled = false;

  function allRows(): HTMLElement[] {
    return Array.from(node.querySelectorAll<HTMLElement>(ROW_SELECTOR));
  }

  function isVisible(el: HTMLElement): boolean {
    if (el.hasAttribute('disabled') || el.getAttribute('aria-disabled') === 'true') return false;
    if (el.closest('[aria-hidden="true"]')) return false;
    const style = getComputedStyle(el);
    if (style.display === 'none' || style.visibility === 'hidden') return false;
    const rect = el.getBoundingClientRect();
    return rect.width > 0 && rect.height > 0;
  }

  function visibleRows(): HTMLElement[] {
    return allRows().filter(isVisible);
  }

  function sync(): void {
    const rows = visibleRows();
    if (active && (!active.isConnected || !rows.includes(active))) active = null;
    if (!active && rows.length) {
      active = rows[Math.min(Math.max(lastIndex, 0), rows.length - 1)];
    }
    if (active) lastIndex = Math.max(0, rows.indexOf(active));
    for (const row of allRows()) {
      const tabIndex = row === active ? 0 : -1;
      if (row.tabIndex !== tabIndex) row.tabIndex = tabIndex;
    }
  }

  function scheduleSync(): void {
    if (scheduled) return;
    scheduled = true;
    queueMicrotask(() => {
      scheduled = false;
      sync();
    });
  }

  function levelOf(el: HTMLElement): number {
    const value = Number(el.dataset.rovingLevel);
    return Number.isFinite(value) ? value : 0;
  }

  function focusRow(row: HTMLElement | undefined): void {
    if (!row) return;
    active = row;
    row.focus();
  }

  function onKeyDown(e: KeyboardEvent): void {
    if (e.defaultPrevented || e.isComposing || e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
    const target = e.target instanceof Element ? e.target.closest<HTMLElement>(ROW_SELECTOR) : null;
    if (!target || !node.contains(target)) return;
    const rows = visibleRows();
    const index = rows.indexOf(target);
    if (index < 0) return;

    let handled = true;

    if (e.key === 'ArrowDown') focusRow(rows[index + 1]);
    else if (e.key === 'ArrowUp') focusRow(rows[index - 1]);
    else if (e.key === 'Home') focusRow(rows[0]);
    else if (e.key === 'End') focusRow(rows[rows.length - 1]);
    else if (mode === 'tree' && e.key === 'ArrowRight') {
      const expanded = target.getAttribute('aria-expanded');
      if (expanded === 'false') {
        // 目录：点击整行按钮展开（detail=0 走键盘激活路径）
        target.click();
      } else if (expanded === 'true') {
        const next = rows[index + 1];
        if (next && levelOf(next) > levelOf(target)) focusRow(next);
      }
    } else if (mode === 'tree' && e.key === 'ArrowLeft') {
      const expanded = target.getAttribute('aria-expanded');
      if (expanded === 'true') {
        target.click();
      } else {
        const level = levelOf(target);
        for (let i = index - 1; i >= 0; i--) {
          if (levelOf(rows[i]) < level) {
            focusRow(rows[i]);
            break;
          }
        }
      }
    } else {
      handled = false;
    }

    if (handled) {
      e.preventDefault();
      e.stopPropagation();
    }
  }

  function onFocusIn(e: FocusEvent): void {
    const row = e.target instanceof Element ? e.target.closest<HTMLElement>(ROW_SELECTOR) : null;
    if (!row || !node.contains(row)) return;
    const rows = visibleRows();
    const idx = rows.indexOf(row);
    if (idx < 0) return;
    active = row;
    lastIndex = idx;
    for (const r of allRows()) {
      const tabIndex = r === active ? 0 : -1;
      if (r.tabIndex !== tabIndex) r.tabIndex = tabIndex;
    }
  }

  const observer = new MutationObserver(scheduleSync);
  observer.observe(node, {
    childList: true,
    subtree: true,
    attributes: true,
    attributeFilter: ['disabled', 'hidden', 'aria-disabled', 'aria-hidden'],
  });
  node.addEventListener('keydown', onKeyDown);
  node.addEventListener('focusin', onFocusIn);
  sync();

  return {
    update(next: RovingOptions = {}) {
      mode = next.mode ?? 'list';
    },
    destroy() {
      observer.disconnect();
      node.removeEventListener('keydown', onKeyDown);
      node.removeEventListener('focusin', onFocusIn);
    },
  };
}
