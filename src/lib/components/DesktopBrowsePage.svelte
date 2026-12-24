<script lang="ts">
  import { onMount, tick } from 'svelte';
  import PeerTab from '$lib/components/PeerTab.svelte';
  import Icon from '$lib/components/Icon.svelte';
  import EmptyState from '$lib/components/EmptyState.svelte';
  import { getDevices, loadDevices, deviceShortName, deviceInteractionChip } from '$lib/stores/devices.svelte';
  import { t } from '$lib/i18n.svelte';
  import type { PeerDevice } from '$lib/types';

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

  // 浏览设备下拉：单行摘要 + 自绘 listbox。桌面端不弹整层对话框，菜单贴着触发钮展开，
  // 与设置里的语言下拉（`LanguageSelect`）同一套打开/收起与键盘约定。
  let peerTab: ReturnType<typeof PeerTab> | null = $state(null);
  /** Ctrl+F / ⌘F 由 App 协调：转发给当前浏览设备的共享项搜索。 */
  export function openSearch(): Promise<boolean> {
    return peerTab?.openSearch() ?? Promise.resolve(false);
  }

  let open = $state(false);
  let pickerEl = $state<HTMLDivElement | null>(null);
  let triggerEl = $state<HTMLButtonElement | null>(null);
  let menuEl = $state<HTMLDivElement | null>(null);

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

  // 只剩一台时触发钮会换成不可点的静态行：顺手把还开着的菜单收掉，别留下悬空状态。
  $effect(() => {
    if (browsers.length <= 1 && open) open = false;
  });

  // 点选择器外面收起（捕获阶段：页面里的按钮常 stopPropagation，冒泡阶段会漏）。
  $effect(() => {
    if (!open) return;
    const onPointerDown = (event: PointerEvent) => {
      if (pickerEl && !pickerEl.contains(event.target as Node)) open = false;
    };
    window.addEventListener('pointerdown', onPointerDown, true);
    return () => window.removeEventListener('pointerdown', onPointerDown, true);
  });

  function menuOptions(): HTMLButtonElement[] {
    if (!menuEl) return [];
    return Array.from(menuEl.querySelectorAll<HTMLButtonElement>('.ua-device-option'));
  }

  function focusOption(index: number): void {
    const items = menuOptions();
    if (!items.length) return;
    const at = ((index % items.length) + items.length) % items.length;
    items[at]?.focus();
  }

  function openMenu(focus: 'current' | 'first' | 'last' = 'current'): void {
    open = true;
    void tick().then(() => {
      const items = menuOptions();
      if (!items.length) return;
      let target: HTMLButtonElement | undefined;
      if (focus === 'first') target = items[0];
      else if (focus === 'last') target = items[items.length - 1];
      else target = items.find((el) => el.getAttribute('aria-selected') === 'true') ?? items[0];
      target?.focus();
    });
  }

  function closeMenu(refocus = false): void {
    if (!open) return;
    open = false;
    if (refocus) void tick().then(() => triggerEl?.focus());
  }

  function toggleMenu(): void {
    if (open) closeMenu();
    else openMenu();
  }

  function choose(deviceId: string): void {
    const currentId = selected?.id ?? null;
    open = false;
    if (deviceId !== currentId) onSelectPeer(deviceId);
    void tick().then(() => triggerEl?.focus());
  }

  function onTriggerKeydown(event: KeyboardEvent): void {
    if (event.key === 'Escape' && open) {
      event.preventDefault();
      event.stopPropagation();
      closeMenu();
      return;
    }
    if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return;
    event.preventDefault();
    if (!open) openMenu(event.key === 'ArrowDown' ? 'current' : 'last');
  }

  function onMenuKeydown(event: KeyboardEvent): void {
    const items = menuOptions();
    if (!items.length) return;
    const idx = items.indexOf(document.activeElement as HTMLButtonElement);
    if (event.key === 'ArrowDown') {
      event.preventDefault();
      focusOption(idx < 0 ? 0 : idx + 1);
    } else if (event.key === 'ArrowUp') {
      event.preventDefault();
      focusOption(idx < 0 ? items.length - 1 : idx - 1);
    } else if (event.key === 'Home') {
      event.preventDefault();
      focusOption(0);
    } else if (event.key === 'End') {
      event.preventDefault();
      focusOption(items.length - 1);
    } else if (event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      closeMenu(true);
    }
  }

  function onFocusOut(event: FocusEvent): void {
    if (!open) return;
    const next = event.relatedTarget as Node | null;
    if (!next || pickerEl?.contains(next)) return;
    open = false;
  }
</script>

{#snippet triggerContent(device: PeerDevice, countLabel: string)}
  <span class="ua-device-tile"><Icon name="devices" /></span>
  <span class="ua-device-main">
    <span class="ua-device-name" title={deviceShortName(device)}>{deviceShortName(device)}</span>
    <span class="ua-device-meta num">{device.ip}:{device.port}</span>
  </span>
  <span class="ua-device-count">{countLabel}</span>
{/snippet}

<div class="ua-page ua-browse">
  {#if selected}
    {#if browsers.length > 1}
      <div class="ua-device-picker" class:open bind:this={pickerEl} onfocusout={onFocusOut}>
        <button
          bind:this={triggerEl}
          class="ua-device-trigger"
          type="button"
          aria-haspopup="listbox"
          aria-expanded={open}
          aria-controls="ua-browse-device-menu"
          aria-label={t('切换浏览设备：{name}', { name: deviceShortName(selected) })}
          onclick={toggleMenu}
          onkeydown={onTriggerKeydown}
        >
          {@render triggerContent(selected, t('{n} 台设备', { n: browsers.length }))}
          <span class="ua-device-caret" aria-hidden="true"><Icon name="chev" /></span>
        </button>
        {#if open}
          <div
            bind:this={menuEl}
            class="ua-device-menu"
            id="ua-browse-device-menu"
            role="listbox"
            tabindex="-1"
            aria-label={t('选择浏览设备')}
            onkeydown={onMenuKeydown}
          >
            {#each browsers as device (device.id)}
              {@const chip = deviceInteractionChip(device)}
              <button
                class="ua-device-option"
                class:is-current={device.id === selected.id}
                type="button"
                role="option"
                aria-selected={device.id === selected.id}
                onclick={() => choose(device.id)}
              >
                <span class="ua-device-opt-tile"><Icon name="devices" /></span>
                <span class="ua-device-opt-main">
                  <span class="ua-device-opt-name" title={deviceShortName(device)}>{deviceShortName(device)}</span>
                  <span class="ua-device-opt-meta">
                    <span class="ua-device-opt-ip num">{device.ip}:{device.port}</span>
                    {#if chip}
                      <span class="state-chip {chip.tone}" title={chip.label}>
                        <span class="dot {chip.dot} {chip.solid ? 'solid' : ''}" aria-hidden="true"></span>{chip.label}
                      </span>
                    {/if}
                  </span>
                </span>
              </button>
            {/each}
          </div>
        {/if}
      </div>
    {:else}
      <div class="ua-device-trigger is-static">
        {@render triggerContent(selected, t('{n} 台设备', { n: browsers.length }))}
      </div>
    {/if}
  {/if}

  {#if selected}
    <section class="ua-section">
      {#key selected.id}
        <PeerTab bind:this={peerTab} device={selected} headless refreshToken={refresh} {onToast} />
      {/key}
    </section>
  {:else}
    <EmptyState
      icon="devices"
      title={t('还没有可浏览的设备')}
      sub={t('与一台设备建立长连接后，它共享的目录会出现在这里。')}
    />
  {/if}
</div>
