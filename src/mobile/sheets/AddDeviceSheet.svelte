<script lang="ts">
  import Sheet from "../components/Sheet.svelte";
  import ConnectionHelp from "$lib/components/ConnectionHelp.svelte";
  import * as api from "$lib/api";
  import * as store from "../store.svelte";
  import * as devices from "$lib/stores/devices.svelte";
  import { t } from "$lib/i18n.svelte";
  import { onEnterSubmit } from "$lib/keyboard";

  let { onClose }: { onClose: () => void } = $props();

  let ip = $state("");
  let port = $state("");
  let busy = $state(false);

  /** 与桌面端 `addAndPair` 同一套输入口径：IP 栏里带 `:端口` 也认；端口留空就交给后端扫 3890-3899。 */
  async function add(): Promise<void> {
    if (busy) return;
    let host = ip.trim();
    let portText = port.trim();
    const colon = host.lastIndexOf(":");
    if (colon > 0) {
      if (!portText) portText = host.slice(colon + 1);
      host = host.slice(0, colon);
    }
    if (!host) {
      store.toast(t("请填写对方 IP"));
      return;
    }
    let portNum = 0;
    if (portText) {
      portNum = Number(portText);
      if (!Number.isInteger(portNum) || portNum < 1 || portNum > 65535) {
        store.toast(t("端口要在 1-65535 之间（留空则自动扫描 3890-3899）"));
        return;
      }
    }
    busy = true;
    try {
      // `addPeer(ip, port)` 只负责登记并探测身份；成功后直接接上配对码这一步（桌面端同一条路）。
      const device = await api.addPeer(host, portNum);
      await devices.loadDevices();
      devices.hideConnectionHelp();
      store.toast(t("已添加设备「{name}」", { name: devices.deviceShortName(device) }));
      // 直接换到这一台的配对底板，不经过 `onClose`（否则会把刚开的底板一起关掉）。
      store.openSheet({ kind: "pair", peerId: device.id });
    } catch (e) {
      devices.showConnectionHelp();
      store.failed(t("添加设备"), e);
    } finally {
      busy = false;
    }
  }
</script>

<Sheet title={t("配对设备")} desc={t("输入对方设备的 IP，添加后即可与它配对（跨网段场景）。端口留空会自动扫 3890-3899。")} onClose={onClose}>
  <div class="field">
    <label for="ipInput">{t("对方 IP / IP:端口")}</label>
    <input
      class="input num"
      id="ipInput"
      placeholder="192.168.1.4"
      autocomplete="off"
      enterkeyhint="done"
      bind:value={ip}
      onkeydown={(e) => onEnterSubmit(e, () => void add(), !busy)}
    />
  </div>
  <div class="field">
    <label for="portInput">{t("端口（留空自动扫描）")}</label>
    <input
      class="input num"
      id="portInput"
      inputmode="numeric"
      placeholder="3890-3899"
      autocomplete="off"
      enterkeyhint="done"
      bind:value={port}
      onkeydown={(e) => onEnterSubmit(e, () => void add(), !busy)}
    />
  </div>

  {#if devices.connectionHelpVisible()}
    <ConnectionHelp compact onDismiss={devices.hideConnectionHelp} />
  {/if}

  {#snippet foot()}
    <button class="btn btn-secondary" type="button" onclick={onClose} disabled={busy}>{t("取消")}</button>
    <button class="btn btn-primary" type="button" onclick={() => void add()} disabled={busy}>{t("添加并配对")}</button>
  {/snippet}
</Sheet>
