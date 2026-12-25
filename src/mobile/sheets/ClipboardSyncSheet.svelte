<script lang="ts">
  import Sheet from '../components/Sheet.svelte';
  import ClipboardSyncManager from '$lib/components/ClipboardSyncManager.svelte';
  import * as store from '../store.svelte';
  import { t } from '$lib/i18n.svelte';

  let { onClose }: { onClose: () => void } = $props();
</script>

<Sheet
  title={t('剪贴板同步')}
  desc={t('只同步当前文本或图片，不保存历史')}
  label={t('剪贴板同步')}
  {onClose}
>
  <ClipboardSyncManager onToast={(msg) => store.toast(msg)} />
</Sheet>
