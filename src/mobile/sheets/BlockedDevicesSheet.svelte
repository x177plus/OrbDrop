<script lang="ts">
  import Sheet from '../components/Sheet.svelte';
  import { t } from '$lib/i18n.svelte';
  import * as devices from '$lib/stores/devices.svelte';
  import * as store from '../store.svelte';
  import { blockedDeviceMeta, blockedDeviceName } from '$lib/blockedDevices';
  import { LIST_PAGE_SIZE } from '$lib/listPage';
  import type { BlockedPeer } from '$lib/types';

  let { onClose }: { onClose: () => void } = $props();

  const blocked = $derived(devices.getBlockedDevices());
  let limit = $state(LIST_PAGE_SIZE);
  const shownBlocked = $derived(blocked.slice(0, limit));
  const remaining = $derived(Math.max(0, blocked.length - limit));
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
    {#each shownBlocked as b (b.id)}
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
    {#if remaining > 0}
      <div class="list-more">
        <button class="btn btn-ghost btn-sm tree-more-btn" type="button" onclick={() => (limit = Math.min(blocked.length, limit + LIST_PAGE_SIZE))}>
          {t('显示更多（还有 {n} 项）', { n: remaining })}
        </button>
      </div>
    {/if}
  </div>
</Sheet>
