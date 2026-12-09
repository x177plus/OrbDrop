<script lang="ts">
  import { onMount } from 'svelte';
  import PeerTab from '$lib/components/PeerTab.svelte';
  import Icon from '$lib/components/Icon.svelte';
  import { getDevices, loadDevices, deviceShortName } from '$lib/stores/devices.svelte';
  import { t } from '$lib/i18n.svelte';

  let {
    peerId = null,
    refresh = 0,
    onSelectPeer,
    onToast,
  }: {
    peerId?: string | null;
    refresh?: number;
    onSelectPeer: (id: string | null) => void;
    onToast: (msg: string) => void;
  } = $props();

  const browsers = $derived(getDevices().filter((d) => d.connected));
  const selected = $derived(browsers.find((d) => d.id === peerId) ?? null);

  onMount(() => {
    void loadDevices();
  });

  $effect(() => {
    if (browsers.length === 0) {
      if (peerId !== null) onSelectPeer(null);
      return;
    }
    if (!peerId || !browsers.some((d) => d.id === peerId)) {
      onSelectPeer(browsers[0].id);
    }
  });
</script>

<div class="ua-page ua-browse">
  {#if browsers.length}
    <div class="ua-chips" role="tablist" aria-label={t('浏览设备')}>
      {#each browsers as device (device.id)}
        <button
          class="ua-chip-btn"
          class:active={device.id === selected?.id}
          type="button"
          role="tab"
          aria-selected={device.id === selected?.id}
          onclick={() => onSelectPeer(device.id)}
        >
          <span class="ua-dot live solid"></span>
          <span>{deviceShortName(device)}</span>
        </button>
      {/each}
    </div>
  {/if}

  {#if selected}
    <section class="ua-section">
      {#key selected.id}
        <PeerTab device={selected} headless refreshToken={refresh} {onToast} />
      {/key}
    </section>
  {:else}
    <div class="ua-empty">
      <Icon name="devices" />
      <p>{t('还没有可浏览的设备')}</p>
      <p class="ua-empty-sub">{t('与一台设备建立长连接后，它共享的目录会出现在这里。')}</p>
    </div>
  {/if}
</div>