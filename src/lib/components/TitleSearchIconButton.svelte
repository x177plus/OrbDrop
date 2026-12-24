<script lang="ts">
  import Icon from '$lib/components/Icon.svelte';

  let {
    label,
    mobile = false,
    active = false,
    expanded,
    controls,
    keyshortcuts,
    onclick,
    onpointerdown,
    el = $bindable<HTMLButtonElement | null>(null),
  }: {
    /** 图标按钮的 aria-label / title（同时供读屏与悬停）。 */
    label: string;
    mobile?: boolean;
    active?: boolean;
    /** 有值时输出 aria-expanded（区块搜索开合态）；打开全局搜索的入口不传。 */
    expanded?: boolean;
    /** 展开搜索行的 id（aria-controls，仅在 expanded 为真时输出）。 */
    controls?: string;
    keyshortcuts?: string;
    onclick: (e: MouseEvent) => void;
    onpointerdown?: (e: PointerEvent) => void;
    el?: HTMLButtonElement | null;
  } = $props();
</script>

<button
  class={mobile ? 'dev-search-btn' : 'ua-iconbtn ua-dev-search-btn'}
  class:active
  type="button"
  aria-label={label}
  aria-expanded={expanded}
  aria-controls={expanded && controls ? controls : undefined}
  aria-keyshortcuts={keyshortcuts}
  title={label}
  bind:this={el}
  {onpointerdown}
  {onclick}
>
  <Icon name="search" />
</button>
