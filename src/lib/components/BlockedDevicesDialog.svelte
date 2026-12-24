<script lang="ts">
  import ModalDialog from '$lib/components/ModalDialog.svelte';
  import { t } from '$lib/i18n.svelte';
  import { getBlockedDevices, unblockDevice } from '$lib/stores/devices.svelte';
  import { blockedDeviceMeta, blockedDeviceName } from '$lib/blockedDevices';
  import { LIST_PAGE_SIZE } from '$lib/listPage';
  import type { BlockedPeer } from '$lib/types';

  let { onClose, onToast }: { onClose: () => void; onToast: (msg: string) => void } = $props();

  const blocked = $derived(getBlockedDevices());
  let limit = $state(LIST_PAGE_SIZE);
  const shownBlocked = $derived(blocked.slice(0, limit));
  const remaining = $derived(Math.max(0, blocked.length - limit));
  let unblocking = $state<string | null>(null);

  async function unblockOne(b: BlockedPeer): Promise<void> {
    const name = blockedDeviceName(b);
    unblocking = b.id;
    try {
      await unblockDevice(b.id);
      onToast(t('已解除拉黑「{name}」', { name }));
      if (getBlockedDevices().length === 0) onClose();
    } catch (e) {
      onToast(t('解除拉黑失败：{error}', { error: String(e) }));
    } finally {
      unblocking = null;
    }
  }
</script>

<ModalDialog
  id="blockedDevicesDialog"
  dialogClass="blocked-dialog dialog-wide"
  labelledBy="blockedDevicesTitle"
  {onClose}
>
  <h3 id="blockedDevicesTitle">{t('已拉黑设备')}</h3>
  <p class="d-desc">{t('{n} 台', { n: blocked.length })}</p>
  <div class="blocked-list">
    {#each shownBlocked as b (b.id)}
      <div class="blocked-row">
        <div class="blocked-main">
          <div class="blocked-name" title={blockedDeviceName(b)}>{blockedDeviceName(b)}</div>
          <div class="blocked-meta">{blockedDeviceMeta(b, t('地址未知'))}</div>
        </div>
        <button
          class="btn btn-secondary btn-sm"
          type="button"
          disabled={unblocking === b.id}
          onclick={() => void unblockOne(b)}
        >{unblocking === b.id ? t('解除中…') : t('解除拉黑')}</button>
      </div>
    {/each}
    {#if remaining > 0}
      <div class="list-more">
        <button class="btn btn-ghost btn-sm tree-more-btn" type="button" onclick={() => (limit = Math.min(blocked.length, limit + LIST_PAGE_SIZE))}>
          {t('显示更多（还有 {n} 项）', { n: remaining })}
        </button>
      </div>
    {/if}
  </div>
</ModalDialog>
