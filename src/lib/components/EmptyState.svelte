<script lang="ts">
  import type { Snippet } from 'svelte';
  import Icon from './Icon.svelte';
  import type { IconName } from '$lib/icons';

  /**
   * 桌面端与移动端共用的空状态。
   *
   * 只有一处结构：图标（可选）、标题、说明（可选）、操作（可选）。
   * 放在卡片/列表里时由父级提供外框；独立出现时默认用虚线卡片包一层。
   * 加载态不带图标，避免和“空列表”混淆。
   */
  let {
    icon,
    title,
    sub = '',
    framed = true,
    compact = false,
    loading = false,
    children,
  }: {
    icon?: IconName;
    title: string;
    /** 字符串按普通文本显示；数组按元素插入 `<wbr>`（给没有空格的长路径提供干净的断点）。 */
    sub?: string | string[];
    framed?: boolean;
    compact?: boolean;
    loading?: boolean;
    children?: Snippet;
  } = $props();
</script>

<div
  class="empty-state"
  class:framed={framed && !loading}
  class:compact
  class:loading
  role={loading ? 'status' : undefined}
  aria-live={loading ? 'polite' : undefined}
>
  {#if loading}
    <span class="es-spinner" aria-hidden="true"></span>
  {:else if icon}
    <Icon name={icon} />
  {/if}
  <p class="es-title">{title}</p>
  {#if sub}
    <p class="es-sub">
      {#if Array.isArray(sub)}
        {#each sub as part, i}{part}{#if i < sub.length - 1}<wbr />{/if}{/each}
      {:else}
        {sub}
      {/if}
    </p>
  {/if}
  {#if children}
    <div class="es-action">{@render children()}</div>
  {/if}
</div>

<style>
  .empty-state {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: calc(6 * var(--u, 1px));
    padding: calc(34 * var(--u, 1px)) calc(20 * var(--u, 1px));
    border: 1px solid transparent;
    text-align: center;
    color: var(--muted);
  }
  .empty-state.framed {
    border: 1px dashed var(--border);
    border-radius: var(--radius-lg);
    background: var(--surface);
  }
  .empty-state.compact {
    padding: calc(18 * var(--u, 1px)) calc(12 * var(--u, 1px));
  }
  /* 本地 IPC 通常在 100ms 内返回：延迟显示加载态，避免 spinner 闪一下。 */
  .empty-state.loading {
    opacity: 0;
    animation: es-loading-in 1ms linear 180ms forwards;
  }
  .es-spinner {
    width: calc(18 * var(--u, 1px));
    height: calc(18 * var(--u, 1px));
    box-sizing: border-box;
    border: calc(2 * var(--u, 1px)) solid var(--border);
    border-top-color: var(--accent);
    border-radius: 50%;
    animation: es-spin 0.9s linear infinite;
  }
  .empty-state.compact .es-spinner {
    width: calc(16 * var(--u, 1px));
    height: calc(16 * var(--u, 1px));
  }
  @keyframes es-spin {
    to {
      transform: rotate(360deg);
    }
  }
  @keyframes es-loading-in {
    to {
      opacity: 1;
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .es-spinner {
      animation: none;
    }
  }
  .empty-state :global(.ic) {
    width: calc(26 * var(--u, 1px));
    height: calc(26 * var(--u, 1px));
    opacity: 0.42;
  }
  .empty-state.compact :global(.ic) {
    width: calc(22 * var(--u, 1px));
    height: calc(22 * var(--u, 1px));
  }
  .es-title {
    margin: 0;
    font-size: var(--fs-label);
    line-height: var(--lh-title);
    color: var(--muted);
  }
  .es-sub {
    margin: 0;
    max-width: calc(260 * var(--u, 1px));
    font-size: var(--fs-caption);
    line-height: var(--lh-body);
    color: var(--muted);
    /* 路径这类没有空格的串默认找不到断点：会退而把「下载目录：」拆开，并把后半段顶出盒子裁掉。 */
    overflow-wrap: anywhere;
  }
  .empty-state.compact .es-sub {
    max-width: calc(180 * var(--u, 1px));
    font-size: var(--fs-micro);
    line-height: var(--lh-title);
  }
  .es-action {
    display: flex;
    justify-content: center;
    gap: calc(8 * var(--u, 1px));
    margin-top: calc(2 * var(--u, 1px));
  }
</style>
