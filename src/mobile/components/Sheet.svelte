<script lang="ts">
  import type { Snippet } from "svelte";
  import Icon from "$lib/components/Icon.svelte";
  import { t } from "$lib/i18n.svelte";

  // 底板（sheet）的公共外壳：底板 + 遮罩 + 抓手 + 头部 + 可滚动的 body + 可选底部按钮区。
  // 各 sheet 只填内容 —— 免得每张表都自己写一遍 `.sheet-layer` 的定位与关闭手势。
  let { title, desc = "", label, onClose, children, foot, tall = false, bodyClass = "" }: {
    title: string;
    /** 副标题：普通文本，或带交互的 snippet（例如新建会话副标题里的「?」说明）。 */
    desc?: string | Snippet;
    /** 无障碍名字；缺省用标题。 */
    label?: string;
    onClose: () => void;
    /** 确认框只有标题、说明与底部按钮，没有 body 内容。 */
    children?: Snippet;
    foot?: Snippet;
    /** 内容多的表单（新建会话）用更高一档底板，把更多高度留给列表。 */
    tall?: boolean;
    /** 需要内部固定头部、只让列表滚动的底板给 `.sheet-body` 加类。 */
    bodyClass?: string;
  } = $props();
</script>

<!-- 遮罩本身就是关闭手势（原型同款）：点它 = 收起，去按钮上找"取消"不是唯一出路。 -->
<div class="scrim open" role="presentation" onclick={onClose}></div>

<div class="sheet-layer open">
  <div class="sheet" class:has-foot={!!foot} class:tall={tall} role="dialog" aria-modal="true" aria-label={label ?? title}>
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