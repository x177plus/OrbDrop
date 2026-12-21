<script lang="ts">
  import { onMount, tick, type Snippet } from 'svelte';
  import Icon from './Icon.svelte';
  import { t } from '$lib/i18n.svelte';

  /**
   * 桌面端应用内弹窗的公共外壳：关闭 X、点遮罩、Esc、焦点进入/归还与 Tab 循环都在这里。
   *
   * 打开/关闭由父组件用 `{#if}` 控制，所以本组件挂载即表示弹窗打开；内容与底部按钮仍由
   * 调用方填。Esc 用捕获阶段处理并阻止继续传播，只关这一层弹窗，不连带关掉后面的会话/菜单。
   */
  let {
    id,
    overlayClass = '',
    dialogClass = '',
    labelledBy,
    initialFocus,
    selectInitial = false,
    onClose,
    children,
  }: {
    id?: string;
    /** 额外遮罩类名：保留调用方自己的布局约束（如收件人框、更新记录）。 */
    overlayClass?: string;
    /** 额外弹窗类名：保留调用方自己的尺寸/滚动规则。 */
    dialogClass?: string;
    /** 标题元素 id：`role="dialog"` 的 accessible name 指向它。 */
    labelledBy: string;
    /** 打开后先聚焦的选择器（缺省落在弹窗容器上）。 */
    initialFocus?: string;
    /** 初始焦点是输入框时全选内容（备注框沿用「打开即全选」）。 */
    selectInitial?: boolean;
    onClose: () => void;
    children: Snippet;
  } = $props();

  let dialogEl = $state<HTMLDivElement | null>(null);
  let scrimPressed = $state(false);
  // 在组件初始化时记录，早于下面 $effect 把焦点移进弹窗：关闭后还给打开它的那颗控件。
  const previousFocus = typeof document !== 'undefined' && document.activeElement instanceof HTMLElement
    ? document.activeElement
    : null;

  function focusables(): HTMLElement[] {
    if (!dialogEl) return [];
    const selector =
      'button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), a[href], [tabindex]:not([tabindex="-1"])';
    return [...dialogEl.querySelectorAll<HTMLElement>(selector)].filter(
      (el) => el.getClientRects().length > 0 && !el.hasAttribute('inert'),
    );
  }

  function onScrimPointerDown(event: PointerEvent) {
    scrimPressed = event.target === event.currentTarget;
  }

  function onScrimClick(event: MouseEvent) {
    const shouldClose = scrimPressed && event.target === event.currentTarget;
    scrimPressed = false;
    if (shouldClose) onClose();
  }

  onMount(() => {
    const onKey = (event: KeyboardEvent) => {
      // 输入法正在组字时 Esc 先给输入法，不抢它去关弹窗。
      if (event.defaultPrevented || event.isComposing) return;
      if (event.key === 'Escape') {
        event.preventDefault();
        event.stopPropagation();
        onClose();
        return;
      }
      if (event.key !== 'Tab') return;
      const items = focusables();
      if (items.length === 0) {
        event.preventDefault();
        dialogEl?.focus();
        return;
      }
      const first = items[0];
      const last = items[items.length - 1];
      const active = document.activeElement;
      if (event.shiftKey) {
        if (active === first || !dialogEl?.contains(active)) {
          event.preventDefault();
          last.focus();
        }
      } else if (active === last || !dialogEl?.contains(active)) {
        event.preventDefault();
        first.focus();
      }
    };
    window.addEventListener('keydown', onKey, true);
    return () => {
      window.removeEventListener('keydown', onKey, true);
      if (previousFocus?.isConnected) previousFocus.focus();
    };
  });

  $effect(() => {
    const selector = initialFocus;
    const shouldSelect = selectInitial;
    if (!dialogEl) return;
    void tick().then(() => {
      if (!dialogEl || !dialogEl.isConnected) return;
      const target = (selector ? dialogEl.querySelector<HTMLElement>(selector) : null) ?? dialogEl;
      target.focus({ preventScroll: true });
      if (shouldSelect && target instanceof HTMLInputElement) target.select();
    });
  });
</script>

<!-- svelte-ignore a11y_click_events_have_key_events a11y_no_static_element_interactions -->
<div
  class="overlay open {overlayClass}"
  id={id}
  role="presentation"
  onpointerdown={onScrimPointerDown}
  onclick={onScrimClick}
>
  <div
    class="dialog modal-dialog {dialogClass}"
    role="dialog"
    aria-modal="true"
    aria-labelledby={labelledBy}
    tabindex="-1"
    bind:this={dialogEl}
  >
    <button
      class="icon-btn dialog-close"
      type="button"
      aria-label={t('关闭')}
      title={t('关闭')}
      onclick={onClose}
    >
      <Icon name="x" />
    </button>
    {@render children()}
  </div>
</div>
