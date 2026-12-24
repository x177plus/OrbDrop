<script lang="ts">
  import { tick } from 'svelte';
  import DeviceTab from '$lib/components/DeviceTab.svelte';
  import Icon from '$lib/components/Icon.svelte';
  import type { PeerDevice } from '$lib/types';
  import { t } from '$lib/i18n.svelte';

  let {
    localName,
    address,
    addresses = [],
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
    /** 首选地址，含端口；单地址时点击它直接复制。 */
    address: string;
    /** 所有本机地址（含端口）；为空时退回 address。 */
    addresses?: string[];
    online: boolean;
    onToggleOnline: (next: boolean) => void;
    onCopyAddress: (target?: string) => void;
    onToast: (msg: string) => void;
    onMessage?: (device: PeerDevice) => void;
    onOpenPair?: (device: PeerDevice | null) => void;
    onUnpair?: (device: PeerDevice) => void;
    noticeCount?: (peerId: string) => number;
  } = $props();

  let deviceTab: ReturnType<typeof DeviceTab> | null = $state(null);
  let addrMenuOpen = $state(false);
  let addrToggleEl = $state<HTMLButtonElement | null>(null);
  let addrMenuEl = $state<HTMLDivElement | null>(null);
  /** Ctrl+F / ⌘F 由 App 协调：转发给设备列表搜索行。 */
  export function openSearch(): Promise<boolean> {
    return deviceTab?.openSearch() ?? Promise.resolve(false);
  }

  const addrList = $derived(addresses.length ? addresses : (address ? [address] : []));
  const hasMultipleAddrs = $derived(addrList.length > 1);

  function addrOptions(): HTMLButtonElement[] {
    return [...(addrMenuEl?.querySelectorAll<HTMLButtonElement>('.ua-addr-option') ?? [])];
  }

  function closeAddrMenu(restoreFocus = false) {
    if (!addrMenuOpen) return;
    addrMenuOpen = false;
    if (restoreFocus) void tick().then(() => addrToggleEl?.focus({ preventScroll: true }));
  }

  async function openAddrMenu(index: number | 'first' | 'last' = 'first') {
    if (!hasMultipleAddrs) return;
    addrMenuOpen = true;
    await tick();
    const opts = addrOptions();
    if (!opts.length) return;
    const i = index === 'first' ? 0 : index === 'last' ? opts.length - 1 : Math.max(0, Math.min(index, opts.length - 1));
    opts[i]?.focus({ preventScroll: true });
  }

  function toggleAddrMenu() {
    if (addrMenuOpen) closeAddrMenu();
    else void openAddrMenu('first');
  }

  function onAddrToggleKeyDown(e: KeyboardEvent) {
    if (e.key !== 'ArrowDown' && e.key !== 'ArrowUp') return;
    e.preventDefault();
    if (addrMenuOpen) {
      const opts = addrOptions();
      if (!opts.length) return;
      const idx = opts.indexOf(document.activeElement as HTMLButtonElement);
      const next = e.key === 'ArrowDown'
        ? (idx < 0 ? 0 : (idx + 1) % opts.length)
        : (idx <= 0 ? opts.length - 1 : idx - 1);
      opts[next]?.focus({ preventScroll: true });
      return;
    }
    void openAddrMenu(e.key === 'ArrowDown' ? 'first' : 'last');
  }

  function onAddrMenuKeyDown(e: KeyboardEvent) {
    const opts = addrOptions();
    if (!opts.length) return;
    const idx = opts.indexOf(document.activeElement as HTMLButtonElement);
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      opts[(idx + 1 + opts.length) % opts.length]?.focus({ preventScroll: true });
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      opts[(idx - 1 + opts.length) % opts.length]?.focus({ preventScroll: true });
    } else if (e.key === 'Home') {
      e.preventDefault();
      opts[0]?.focus({ preventScroll: true });
    } else if (e.key === 'End') {
      e.preventDefault();
      opts[opts.length - 1]?.focus({ preventScroll: true });
    } else if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      closeAddrMenu(true);
    } else if (e.key === 'Tab') {
      e.preventDefault();
      closeAddrMenu(true);
    }
  }

  $effect(() => {
    if (addrMenuOpen && !hasMultipleAddrs) closeAddrMenu();
  });

  $effect(() => {
    if (!addrMenuOpen) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') closeAddrMenu(true);
    };
    const onPointer = (e: PointerEvent) => {
      const target = e.target as Element | null;
      if (!target?.closest('.ua-local-card-wrap')) closeAddrMenu();
    };
    window.addEventListener('keydown', onKey);
    document.addEventListener('pointerdown', onPointer, true);
    return () => {
      window.removeEventListener('keydown', onKey);
      document.removeEventListener('pointerdown', onPointer, true);
    };
  });

  function copyAddress(target?: string) {
    const restoreFocus = addrMenuOpen;
    addrMenuOpen = false;
    onCopyAddress(target);
    if (restoreFocus) void tick().then(() => addrToggleEl?.focus({ preventScroll: true }));
  }
</script>

<div class="ua-page ua-devices">
  <section class="ua-section">
    <header class="ua-section-head">
      <span>{t('本机')}</span>
      {#if addrList.length > 0}
        <span class="num">{hasMultipleAddrs ? t('{n} 个地址', { n: addrList.length }) : t('IP:端口可复制')}</span>
      {/if}
    </header>
    <div class="ua-card ua-local-card-wrap">
      <div class="ua-local-card">
        <span class="ua-avatar local" class:offline={!online}><Icon name="monitor" /></span>
        <span class="ua-rowmain">
          <span class="ua-rowtitle">{localName}</span>
          <span class="ua-addr-line">
            {#if address}
              <button class="ua-addrbtn num" type="button" onclick={() => copyAddress()} title={t('IP:端口可复制')}>
                {address}
              </button>
            {:else}
              <span class="ua-addrbtn">{t('未获取到地址')}</span>
            {/if}
            {#if hasMultipleAddrs}
              <button
                class="ua-addr-toggle"
                type="button"
                bind:this={addrToggleEl}
                aria-label={t('查看全部本机地址')}
                aria-haspopup="menu"
                aria-expanded={addrMenuOpen}
                aria-controls="local-address-menu"
                title={t('查看全部本机地址')}
                onclick={toggleAddrMenu}
                onkeydown={onAddrToggleKeyDown}
              >
                <Icon name="chev" cls="ua-addr-chev {addrMenuOpen ? 'open' : ''}" />
              </button>
            {/if}
          </span>
        </span>
        <span class="state-chip ua-local-chip" class:live={online} class:offline={!online}>
          <span class="dot {online ? 'live' : 'offline'} solid" aria-hidden="true"></span>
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
      {#if addrMenuOpen && hasMultipleAddrs}
        <div
          class="ua-addr-menu"
          id="local-address-menu"
          role="menu"
          tabindex="-1"
          aria-label={t('本机地址')}
          bind:this={addrMenuEl}
          onkeydown={onAddrMenuKeyDown}
        >
          {#each addrList as addr, i (addr)}
            <button
              class="ua-addr-option"
              type="button"
              role="menuitem"
              tabindex="-1"
              onclick={() => copyAddress(addr)}
            >
              <span class="num">{addr}</span>
              {#if i === 0}<span class="ua-addr-badge">{t('首选')}</span>{/if}
            </button>
          {/each}
        </div>
      {/if}
    </div>
  </section>

  <section class="ua-section ua-device-list">
    <DeviceTab bind:this={deviceTab} {onToast} {onMessage} {onOpenPair} {onUnpair} {noticeCount} />
  </section>
</div>