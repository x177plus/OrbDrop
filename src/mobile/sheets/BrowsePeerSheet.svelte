<script lang="ts">
  import Sheet from "../components/Sheet.svelte";
  import Icon from "$lib/components/Icon.svelte";
  import EmptyState from "$lib/components/EmptyState.svelte";
  import * as store from "../store.svelte";
  import { deviceShortName, getDevices, deviceInteractionChip } from "$lib/stores/devices.svelte";
  import { t } from "$lib/i18n.svelte";
  import { handleNameTipClick } from "../nameTip.svelte";

  // 移动端的「选择浏览设备」面板：与桌面端 `DesktopBrowsePage` 的下拉同一套模型。
  // 只列建立了长连接的设备 —— 浏览对端的共享项依赖实时链路，和文件页浏览段的判据一致。
  let { onClose }: { onClose: () => void } = $props();

  const candidates = $derived(getDevices().filter((d) => d.connected));
  const current = $derived(store.getBrowsePeer() ?? candidates[0]?.id ?? null);

  function choose(peerId: string): void {
    if (peerId !== store.getBrowsePeer()) void store.selectBrowsePeer(peerId);
    onClose();
  }
</script>

<Sheet
  title={t("选择浏览设备")}
  desc={t("{n} 台设备可浏览", { n: candidates.length })}
  label={t("选择浏览设备")}
  {onClose}
>
  {#if candidates.length === 0}
    <EmptyState
      icon="devices"
      title={t("没有处于长连接的设备")}
      sub={t("在「设备」页选一台已配对的 PC 点「连接」，建立长连接后就能浏览它共享的目录。")}
    />
  {:else}
    <div class="card list" role="listbox" tabindex="-1" aria-label={t("浏览设备")}>
      {#each candidates as d (d.id)}
        {@const chip = deviceInteractionChip(d)}
        <button
          class="bpick"
          class:is-current={d.id === current}
          type="button"
          role="option"
          aria-selected={d.id === current}
          onclick={() => choose(d.id)}
        >
          <span class="bpick-tile"><Icon name="devices" /></span>
          <span class="fmain">
            <!-- svelte-ignore a11y_click_events_have_key_events -->
            <!-- svelte-ignore a11y_no_static_element_interactions -->
            <span class="fname2" title={deviceShortName(d)} onclick={(e) => handleNameTipClick(e, deviceShortName(d))}>{deviceShortName(d)}</span>
            <span class="fmeta device-meta">
              <span class="bpick-ip num">{d.ip}:{d.port}</span>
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
</Sheet>
