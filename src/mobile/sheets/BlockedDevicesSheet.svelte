<script lang="ts">
  import Sheet from '../components/Sheet.svelte';
  import { t } from '$lib/i18n.svelte';
  import * as devices from '$lib/stores/devices.svelte';
  import * as store from '../store.svelte';
  import { blockedDeviceMeta, blockedDeviceName } from '$lib/blockedDevices';
  import type { BlockedPeer } from '$lib/types';

  let { onClose }: { onClose: () => void } = $props();

  const blocked = $derived(devices.getBlockedDevices());
  let unblocking = $state<string | null>(null);

  async function unblockOne(b: BlockedPeer): Promise<void> {
    const name = blockedDeviceName(b);
    unblocking = b.id;
    try {
      await devices.unblockDevice(b.id);
      store.toast(t('已解除拉黑「{name}」', { name }), 'check');
      if (devices.getBlockedDevices().length === 0) onClose();
    } catch (e) {
      store.failed(t('解除拉黑失败'), e);
    } finally {
      unblocking = null;
    }
  }
</script>

<Sheet
  title={t('已拉黑设备')}
  desc={t('{n} 台', { n: blocked.length })}
  label={t('已拉黑设备')}
  {onClose}
>
  <div class="blocked-list">
    {#each blocked as b (b.id)}
      <div class="blocked-row">
        <div class="blocked-main">
          <span class="blocked-name">{blockedDeviceName(b)}</span>
          <span class="blocked-meta">{blockedDeviceMeta(b, t('地址未知'))}</span>
        </div>
        <button
          class="btn btn-secondary btn-sm"
          type="button"
          disabled={unblocking === b.id}
          onclick={() => void unblockOne(b)}
        >{unblocking === b.id ? t('解除中…') : t('解除拉黑')}</button>
      </div>
    {/each}
  </div>
</Sheet>
