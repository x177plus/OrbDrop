<script lang="ts">
  import Sheet from "../components/Sheet.svelte";
  import Icon from "$lib/components/Icon.svelte";
  import * as api from "$lib/api";
  import * as store from "../store.svelte";
  import { t } from "$lib/i18n.svelte";

  let { onClose }: { onClose: () => void } = $props();

  const list = $derived(store.getLocalAddrList());
  const primary = $derived(store.getLocalAddr());

  async function copy(ip: string, port: number): Promise<void> {
    const text = `${ip}:${port}`;
    try {
      await api.copyText(text);
      store.toast(t("已复制 {text}", { text }), "copy");
      onClose();
    } catch (e) {
      store.failed(t("复制本机地址"), e);
    }
  }
</script>

<Sheet title={t("本机地址")} desc={t("{n} 个地址", { n: list.length })} label={t("本机地址")} {onClose}>
  <div class="card list">
    {#each list as a, i (a.ip)}
      <button class="frow" type="button" onclick={() => void copy(a.ip, a.port)}>
        <span class="fmain">
          <span class="fname2 num">{a.ip}:{a.port}</span>
          <span class="fmeta">
            {#if i === 0 && primary?.ip === a.ip}{t("首选")}{:else}{t("点击复制")}{/if}
          </span>
        </span>
        <span class="addr-copy" aria-hidden="true"><Icon name="copy" /></span>
      </button>
    {/each}
  </div>
</Sheet>
