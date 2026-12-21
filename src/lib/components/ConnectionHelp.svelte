<script lang="ts">
  import Icon from '$lib/components/Icon.svelte';
  import { t } from '$lib/i18n.svelte';
  import { connectionHelpSteps } from '$lib/connectionHelp';

  let {
    onDismiss,
    compact = false,
  }: {
    /** 提供时显示右上角关闭按钮；配对弹窗 / 底板里通常不需要关（出错时展示，关闭弹窗即消失）。 */
    onDismiss?: () => void;
    compact?: boolean;
  } = $props();
</script>

<div class="conn-help" class:compact role="note">
  <div class="conn-help-head">
    <span class="conn-help-title">
      <span class="conn-help-ic" aria-hidden="true"><Icon name="warning" /></span>
      {t('连不上？按这几步排查')}
    </span>
    {#if onDismiss}
      <button class="conn-help-close" type="button" aria-label={t('知道了')} title={t('知道了')} onclick={onDismiss}>
        <Icon name="x" />
      </button>
    {/if}
  </div>
  <ol class="conn-help-steps">
    {#each connectionHelpSteps() as step}
      <li>{step}</li>
    {/each}
  </ol>
</div>
