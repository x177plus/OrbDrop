<script lang="ts">
  import TitleSearchIconButton from '$lib/components/TitleSearchIconButton.svelte';
  import type { SectionSearchController } from '$lib/sectionSearch.svelte';

  let {
    search,
    label,
    controls,
    mobile = false,
    keyshortcuts,
  }: {
    search: SectionSearchController;
    /** 图标按钮的 aria-label / title（同时供读屏与悬停）。 */
    label: string;
    /** 展开搜索行的 id（aria-controls，仅在展开时输出）。 */
    controls: string;
    mobile?: boolean;
    /** 可选 aria-keyshortcuts（如搜索当前页 Ctrl+F、会话全局搜索 Ctrl+K）。 */
    keyshortcuts?: string;
  } = $props();

  let el = $state<HTMLButtonElement | null>(null);
  const active = $derived(search.open);
  $effect(() => {
    search.iconEl = el;
    return () => {
      if (search.iconEl === el) search.iconEl = null;
    };
  });
</script>

<TitleSearchIconButton
  {label}
  {mobile}
  {active}
  expanded={active}
  {controls}
  {keyshortcuts}
  bind:el
  onpointerdown={() => search.onTogglePointerDown()}
  onclick={() => search.onToggleClick()}
/>
