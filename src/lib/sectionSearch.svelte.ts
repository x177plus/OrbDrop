import { flushSync, tick } from 'svelte';
import { modalLayerState } from '$lib/keyboard';
import { matchesSearch } from '$lib/search';

/** 顶层条目达到这个数量才显示搜索入口（与设备页同一阈值）。 */
export const SECTION_SEARCH_MIN = 4;

export interface SectionSearchOptions {
  /** 顶层条目总数（响应式 getter）。 */
  count: () => number;
  /** 阈值，默认 4。 */
  min?: number;
  /** 桌面 `/` 快捷键：展开并聚焦搜索框（移动端不传 / false）。传 getter 可让条件随 props 变化。 */
  shortcut?: boolean | (() => boolean);
  /** 回车提交（会话页行内全局搜索选首条结果）；IME 组合与修饰键不触发。 */
  onEnter?: () => void;
}

export interface SectionSearchController {
  readonly open: boolean;
  query: string;
  inputEl: HTMLInputElement | null;
  iconEl: HTMLButtonElement | null;
  rowEl: HTMLDivElement | null;
  readonly canSearch: boolean;
  openSearch(): Promise<void>;
  closeSearch(restoreFocus?: boolean): void;
  toggleSearch(): void;
  /** 收起并清空，不移动焦点（换设备等外部状态重置用）。 */
  reset(): void;
  onTogglePointerDown(): void;
  onToggleClick(): void;
  clearKeepFocus(): void;
  onKeydown(e: KeyboardEvent): void;
  onFocusOut(e: FocusEvent): void;
}

/** 纯过滤：保持原顺序；空查询原样返回；检索文本走 `matchesSearch`（原文 / 全拼 / 首字母）。 */
export function filterBySearch<T>(
  items: readonly T[],
  query: string,
  textOf: (item: T) => string,
): T[] {
  if (!query.trim()) return items as T[];
  return items.filter((item) => matchesSearch(textOf(item), query));
}

/**
 * 区块本地搜索（方案 A）的统一交互状态机：
 * 图标展开/收起（即刻完成，无动画）、自动聚焦、Esc 两级、清除保持焦点、空失焦自动收起、
 * `/` 快捷键、低于阈值自动收起。样式由区块共用类（桌面 `.ua-dev-search-*` / 移动 `.dev-search-*`）
 * 与 `SectionSearchButton` / `SectionSearchRow` 两个组件承担；各页面只负责列表与 `textOf`。
 */
export function createSectionSearch(options: SectionSearchOptions): SectionSearchController {
  const min = options.min ?? SECTION_SEARCH_MIN;
  let open = $state(false);
  let query = $state('');
  let inputEl = $state<HTMLInputElement | null>(null);
  let iconEl = $state<HTMLButtonElement | null>(null);
  let rowEl = $state<HTMLDivElement | null>(null);
  let togglePressed = false;
  let toggleReset: ReturnType<typeof setTimeout> | null = null;
  const canSearch = $derived(options.count() >= min);

  // 顶层条目掉回阈值以下（刷新 / 换设备）：展开态与查询一起收掉，避免留一条无入口的输入行。
  $effect(() => {
    if (!canSearch && (open || query)) {
      open = false;
      query = '';
    }
  });

  $effect(() => () => {
    if (toggleReset) {
      clearTimeout(toggleReset);
      toggleReset = null;
    }
  });

  function openSearch(): Promise<void> {
    if (!canSearch) return Promise.resolve();
    if (!open) {
      open = true;
      // 即时展开：同步挂载搜索行并隐藏标题行其余内容，下一行 focus 时输入框已在 DOM 中。
      flushSync();
    }
    inputEl?.focus({ preventScroll: true });
    return Promise.resolve();
  }

  function focusIconAfterClose(): void {
    void tick().then(() => {
      if (!open) iconEl?.focus({ preventScroll: true });
    });
  }

  /**
   * 收起搜索行：立即卸载并清空 query（否则列表仍被筛选隐藏）；可选把焦点还给图标按钮。
   */
  function closeSearch(restoreFocus = false): void {
    if (!open) {
      if (restoreFocus) focusIconAfterClose();
      return;
    }
    open = false;
    query = '';
    flushSync();
    if (restoreFocus) {
      iconEl?.focus({ preventScroll: true });
      if (document.activeElement !== iconEl) focusIconAfterClose();
    }
  }

  function reset(): void {
    open = false;
    query = '';
  }

  /** 再点图标 = 收起并清空（query 非空也一样：收起不留隐藏筛选）。 */
  function toggleSearch(): void {
    if (open) closeSearch(true);
    else void openSearch();
  }

  /* 点图标时 mousedown 会先让输入框失焦：用一个短命标记告诉 focusout「这次别收起，
     交给 click 切换」—— 否则空 query 会被 mousedown 先收起、click 又点开（触屏同理）。
     按下后没有 click（拖动 / 取消）时 400ms 自动复位。 */
  function onTogglePointerDown(): void {
    togglePressed = true;
    if (toggleReset) clearTimeout(toggleReset);
    toggleReset = setTimeout(() => {
      togglePressed = false;
      toggleReset = null;
    }, 400);
  }

  function onToggleClick(): void {
    togglePressed = false;
    if (toggleReset) {
      clearTimeout(toggleReset);
      toggleReset = null;
    }
    toggleSearch();
  }

  /** 点清除 ✕ / 空态「清除搜索」：清空并保持展开、焦点回到输入框。 */
  function clearKeepFocus(): void {
    query = '';
    void tick().then(() => inputEl?.focus({ preventScroll: true }));
  }

  function onKeydown(e: KeyboardEvent): void {
    if (e.isComposing || e.keyCode === 229) return;
    if (e.key === 'Enter') {
      if (options.onEnter && !e.shiftKey && !e.altKey && !e.ctrlKey && !e.metaKey) {
        e.preventDefault();
        options.onEnter();
      }
      return;
    }
    if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      if (query) clearKeepFocus();
      else closeSearch(true);
      return;
    }
    // 空查询时 Shift+Tab 会回到标题行的图标：直接收起并把焦点交给它。
    if (e.key === 'Tab' && e.shiftKey && !query) {
      e.preventDefault();
      closeSearch(true);
    }
  }

  /**
   * 输入框失焦：query 为空才收起（query 非空时保留，筛选结果继续可见）。
   * 焦点交给图标按钮时不在这里动：点它由 click 切换（否则 mousedown 先收起、click 又点开）。
   */
  function onFocusOut(e: FocusEvent): void {
    if (!open || query) return;
    if (togglePressed) return;
    const next = e.relatedTarget as Node | null;
    if (next === iconEl) return;
    if (next && rowEl?.contains(next)) return;
    closeSearch(false);
  }

  const shortcutEnabled =
    typeof options.shortcut === 'function'
      ? options.shortcut
      : () => options.shortcut === true;
  if (options.shortcut) {
    // 桌面 `/` 快捷键：不在输入 / 可编辑区域内且无 Ctrl/Meta/Alt 修饰时展开并聚焦当前页签的搜索框。
    $effect(() => {
      const onWindowKeydown = (e: KeyboardEvent) => {
        if (e.defaultPrevented || e.isComposing || e.keyCode === 229) return;
        if (!shortcutEnabled()) return;
        if (e.key !== '/' || e.ctrlKey || e.metaKey || e.altKey || e.repeat) return;
        const target = e.target as HTMLElement | null;
        if (target) {
          const tag = target.tagName;
          if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT' || target.isContentEditable) return;
        }
        if (!canSearch || modalLayerState().any) return;
        e.preventDefault();
        if (open) {
          inputEl?.focus({ preventScroll: true });
          return;
        }
        void openSearch();
      };
      window.addEventListener('keydown', onWindowKeydown);
      return () => window.removeEventListener('keydown', onWindowKeydown);
    });
  }

  return {
    get open() {
      return open;
    },
    get query() {
      return query;
    },
    set query(value: string) {
      query = value;
    },
    get inputEl() {
      return inputEl;
    },
    set inputEl(value: HTMLInputElement | null) {
      inputEl = value;
    },
    get iconEl() {
      return iconEl;
    },
    set iconEl(value: HTMLButtonElement | null) {
      iconEl = value;
    },
    get rowEl() {
      return rowEl;
    },
    set rowEl(value: HTMLDivElement | null) {
      rowEl = value;
    },
    get canSearch() {
      return canSearch;
    },
    openSearch,
    closeSearch,
    toggleSearch,
    reset,
    onTogglePointerDown,
    onToggleClick,
    clearKeepFocus,
    onKeydown,
    onFocusOut,
  };
}
