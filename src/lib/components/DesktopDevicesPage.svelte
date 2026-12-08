<script lang="ts">
  import DeviceTab from '$lib/components/DeviceTab.svelte';
  import Icon from '$lib/components/Icon.svelte';
  import type { PeerDevice } from '$lib/types';
  import { t } from '$lib/i18n.svelte';

  let {
    localName,
    address,
    online,
    onToggleOnline,
    onCopyAddress,
    onToast,
    onMessage,
    onOpenPair,
    onUnpair,
    noticeCount,
  }: {
    localName: string;
    address: string;
    online: boolean;
    onToggleOnline: (next: boolean) => void;
    onCopyAddress: () => void;
    onToast: (msg: string) => void;
    onMessage?: (device: PeerDevice) => void;
    onOpenPair?: (device: PeerDevice | null) => void;
    onUnpair?: (device: PeerDevice) => void;
    noticeCount?: (peerId: string) => number;
  } = $props();
</script>

<div class="ua-page ua-devices">
  <section class="ua-section">
    <header class="ua-section-head">
      <span>{t('本机')}</span>
      <span class="num">{t('IP:端口可复制')}</span>
    </header>
    <div class="ua-card ua-local-card">
      <span class="ua-avatar local"><Icon name="monitor" /></span>
      <span class="ua-rowmain">
        <span class="ua-rowtitle">{localName}</span>
        <button class="ua-addrbtn num" type="button" onclick={onCopyAddress} title={t('IP:端口可复制')}>
          {address || t('离线')}
        </button>
      </span>
      <span class="ua-local-state" class:offline={!online}>
        <span class="ua-dot {online ? 'live solid' : 'offline'}"></span>
        {online ? t('在线') : t('离线')}
      </span>
      <button
        class="ua-switch"
        class:on={online}
        type="button"
        role="switch"
        aria-checked={online}
        aria-label={t('本机在线')}
        onclick={() => onToggleOnline(!online)}
      >
        <span></span>
      </button>
    </div>
  </section>

  <section class="ua-section ua-device-list">
    <DeviceTab {onToast} {onMessage} {onOpenPair} {onUnpair} {noticeCount} />
  </section>
</div>