<script module lang="ts">
  // 底板打开期间锁住背后的页面滚动。用计数而不是单实例标志：换表（操作表 → 确认框）
  // 时旧表卸载、新表挂载可能交错，谁先谁后都不该把锁提前解开。
  let scrollLocks = 0;
  let savedOverflow: Array<[HTMLElement, string]> = [];

  function lockPageScroll(): () => void {
    if (scrollLocks++ === 0) {
      savedOverflow = [];
      for (const el of document.querySelectorAll<HTMLElement>(".appmain, .chatlog")) {
        savedOverflow.push([el, el.style.overflowY]);
        el.style.overflowY = "hidden";
      }
    }
    let released = false;
    return () => {
      if (released) return;
      released = true;
      if (--scrollLocks === 0) {
        for (const [el, value] of savedOverflow) {
          if (el.isConnected) el.style.overflowY = value;
        }
        savedOverflow = [];
      }
    };
  }
</script>

<script lang="ts">
  import type { Snippet } from "svelte";
  import { onMount, tick } from "svelte";
  import Icon from "$lib/components/Icon.svelte";
  import { t } from "$lib/i18n.svelte";
  import { trapTabKey } from "$lib/focusTrap";

  // 底板（sheet）的公共外壳：底板 + 遮罩 + 抓手 + 头部 + 可滚动的 body + 可选底部按钮区。
  // 各 sheet 只填内容 —— 免得每张表都自己写一遍 `.sheet-layer` 的定位与关闭手势。
  let { title, desc = "", headAction, label, onClose, children, foot, tall = false, sheetClass = "", bodyClass = "" }: {
    title: string;
    /** 副标题：普通文本，或带交互的 snippet（例如新建会话副标题里的「?」说明）。 */
    desc?: string | Snippet;
    /** 标题行右侧、关闭按钮前的动作（例如共享设置的广播状态、更新记录的返回目录）。 */
    headAction?: Snippet;
    /** 无障碍名字；缺省用标题。 */
    label?: string;
    onClose: () => void;
    /** 确认框只有标题、说明与底部按钮，没有 body 内容。 */
    children?: Snippet;
    foot?: Snippet;
    /** 内容多的表单（新建会话）用更高一档底板，把更多高度留给列表。 */
    tall?: boolean;
    /** 需要固定尺寸的底板给 `.sheet` 加类（如共享设置固定高度，切范围时不跳动）。 */
    sheetClass?: string;
    /** 需要内部固定头部、只让列表滚动的底板给 `.sheet-body` 加类。 */
    bodyClass?: string;
  } = $props();

  let sheetEl = $state<HTMLDivElement | null>(null);
  /** 打开这张底板前焦点所在的位置：关闭后交还给它。 */
  const previousFocus =
    typeof document !== "undefined" && document.activeElement instanceof HTMLElement
      ? document.activeElement
      : null;

  onMount(() => {
    const unlockScroll = lockPageScroll();
    void tick().then(() => {
      if (!sheetEl || !sheetEl.isConnected) return;
      // 子内容自己在 onMount 里聚焦了某个输入框就尊重它；否则先把焦点放到对话框容器上，
      // 让读屏先读出标题，也避免自动弹出软键盘。
      const active = document.activeElement;
      if (active instanceof HTMLElement && sheetEl.contains(active)) return;
      sheetEl.focus({ preventScroll: true });
    });

    const onKey = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.isComposing) return;
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        onClose();
        return;
      }
      trapTabKey(event, sheetEl);
    };
    window.addEventListener("keydown", onKey, true);

    return () => {
      window.removeEventListener("keydown", onKey, true);
      unlockScroll();
      if (!previousFocus?.isConnected) return;
      // 换表时新底板可能已经拿到焦点：别把它抢回背后的触发按钮。
      const active = document.activeElement;
      if (
        active instanceof HTMLElement &&
        active !== document.body &&
        !sheetEl?.contains(active) &&
        active.closest('[role="dialog"]')
      ) {
        return;
      }
      previousFocus.focus({ preventScroll: true });
    };
  });
</script>

<!-- 遮罩本身就是关闭手势（原型同款）：点它 = 收起，去按钮上找"取消"不是唯一出路。 -->
<div class="scrim open" role="presentation" onclick={onClose}></div>

<div class="sheet-layer open">
  <div
    class="sheet {sheetClass}"
    class:has-foot={!!foot}
    class:tall={tall}
    role="dialog"
    aria-modal="true"
    aria-label={label ?? title}
    tabindex="-1"
    bind:this={sheetEl}
  >
    <div class="sheet-grip"></div>
    <div class="sheet-head">
      <div class="sht">
        <h3 class="sheet-title">{title}</h3>
        {#if desc}
          {#if typeof desc === "string"}
            <p class="sheet-desc">{desc}</p>
          {:else}
            <div class="sheet-desc">{@render desc()}</div>
          {/if}
        {/if}
      </div>
      {#if headAction}
        <span class="sheet-head-action">{@render headAction()}</span>
      {/if}
      <button class="icon-btn" type="button" aria-label={t("关闭")} onclick={onClose}><Icon name="x" /></button>
    </div>
    <!-- 底部动作栏**不在滚动区里**：长内容（配对等待那一屏、设备列表）滚到底时
         按钮仍钉在底板下沿，不会跟着内容跑；分隔线由 `.sheet-foot` 自己画。 -->
    {#if children}
      <div class="sheet-body {bodyClass}">
        {@render children()}
      </div>
    {/if}
    {#if foot}
      <div class="sheet-foot">{@render foot()}</div>
    {/if}
  </div>
</div>
