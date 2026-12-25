<script lang="ts">
  import ModalDialog from '$lib/components/ModalDialog.svelte';
  import ClipboardSyncManager from '$lib/components/ClipboardSyncManager.svelte';
  import { t } from '$lib/i18n.svelte';

  let { onClose, onToast }: { onClose: () => void; onToast: (msg: string) => void } = $props();
</script>

<ModalDialog
  id="clipboardSyncDialog"
  dialogClass="blocked-dialog dialog-wide"
  labelledBy="clipboardSyncTitle"
  {onClose}
>
  <h3 id="clipboardSyncTitle">{t('剪贴板同步')}</h3>
  <p class="d-desc">{t('只同步当前这一份文本或图片（图片上限 8 MB，超限自动压缩/跳过）；不保存历史、不写日志正文。只对长连接设备生效。')}</p>
  <ClipboardSyncManager {onToast} />
</ModalDialog>
