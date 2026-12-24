<script lang="ts">
  import Icon from '$lib/components/Icon.svelte';
  import { t } from '$lib/i18n.svelte';
  import type { SectionSearchController } from '$lib/sectionSearch.svelte';

  let {
    search,
    id,
    placeholder,
    label,
    mobile = false,
  }: {
    search: SectionSearchController;
    id: string;
    placeholder: string;
    /** 输入框 aria-label。 */
    label: string;
    mobile?: boolean;
  } = $props();

  let inputEl = $state<HTMLInputElement | null>(null);
  let rowEl = $state<HTMLDivElement | null>(null);
  // 标题行其余内容在搜索行挂载期间保持隐藏（同步设置，无时间过渡）。
  let hostActive: HTMLElement | null = null;
  let hiddenSiblings: Array<{ el: HTMLElement; hadInert: boolean }> = [];

  /** 标题行其余直接子元素（标题/计数/右侧操作）标记隐藏、不可点、不可聚焦；输入框不受影响。 */
  function activateHost(row: HTMLElement): void {
    const host = row.parentElement;
    if (!host) return;
    if (hostActive && hostActive !== host) restoreHost();
    if (hostActive === host) return;
    hostActive = host;
    host.setAttribute('data-search-active', '1');
    hiddenSiblings = [];
    for (const child of Array.from(host.children)) {
      if (child === row || !(child instanceof HTMLElement)) continue;
      const hadInert = child.hasAttribute('inert');
      if (!hadInert) child.setAttribute('inert', '');
      hiddenSiblings.push({ el: child, hadInert });
    }
  }

  function restoreHost(): void {
    if (!hostActive) return;
    hostActive.removeAttribute('data-search-active');
    for (const item of hiddenSiblings) {
      if (!item.hadInert) item.el.removeAttribute('inert');
    }
    hiddenSiblings = [];
    hostActive = null;
  }

  /** 展开后 ✕ 有两种语义：有查询=清除并保持展开；空查询=收起并把焦点还给图标。 */
  const clearLabel = $derived(search.query ? t('清除搜索') : t('收起搜索'));

  $effect(() => {
    search.inputEl = inputEl;
    return () => {
      if (search.inputEl === inputEl) search.inputEl = null;
    };
  });
  $effect(() => {
    search.rowEl = rowEl;
    return () => {
      if (search.rowEl === rowEl) search.rowEl = null;
    };
  });

  // 挂载/卸载搜索行时同步切换标题行其余内容的隐藏态（无动画）。
  $effect(() => {
    const row = rowEl;
    if (!row) {
      restoreHost();
      return;
    }
    activateHost(row);
    return () => restoreHost();
  });

  // 搜索行挂载即聚焦输入框；若绑定晚于行元素就绪，也在同一轮同步生效。
  $effect(() => {
    if (!rowEl || !inputEl) return;
    inputEl.focus({ preventScroll: true });
  });
</script>

{#if search.canSearch && search.open}
  <div
    class={mobile ? 'dev-search-row' : 'ua-dev-search-row'}
    class:has-query={search.query}
    {id}
    bind:this={rowEl}
  >
    <span
      class={mobile ? 'dev-search-surface' : 'ua-dev-search-surface'}
      aria-hidden="true"
    ></span>
    <span class={mobile ? 'dev-search-ic' : 'ua-dev-search-ic'} aria-hidden="true">
      <Icon name="search" />
    </span>
    <input
      class={mobile ? 'dev-search-input' : 'ua-dev-search-input'}
      type="search"
      bind:value={search.query}
      bind:this={inputEl}
      {placeholder}
      aria-label={label}
      autocomplete="off"
      autocapitalize="off"
      spellcheck="false"
      onkeydown={(e) => search.onKeydown(e)}
      onfocusout={(e) => search.onFocusOut(e)}
    />
    <button
      class={mobile ? 'dev-search-clear' : 'ua-dev-search-clear'}
      type="button"
      aria-label={clearLabel}
      title={clearLabel}
      onclick={() => (search.query ? search.clearKeepFocus() : search.closeSearch(true))}
    >
      <Icon name="x" />
    </button>
  </div>
{/if}
