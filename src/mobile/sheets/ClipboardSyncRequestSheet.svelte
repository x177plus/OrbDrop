<script lang="ts">
  import Sheet from "../components/Sheet.svelte";
  import Icon from "$lib/components/Icon.svelte";
  import * as store from "../store.svelte";
  import { t } from "$lib/i18n.svelte";

  let { onClose }: { onClose: () => void } = $props();
  const req = $derived(store.incomingClipboardSyncRequest());
  const TTL = 60;
  let now = $state(Date.now());
  $effect(() => {
    const timer = setInterval(() => (now = Date.now()), 1000);
    return () => clearInterval(timer);
  });
  const arrivedAt = Date.now();
  const left = $derived(Math.max(0, TTL - Math.floor((now - arrivedAt) / 1000)));

  async function answer(accept: boolean): Promise<void> {
    await store.answerClipboardSyncRequest(accept);
    onClose();
  }
</script>

<Sheet
  title={t("剪贴板同步申请")}
  desc={req ? t("来自「{name}」", { name: req.peerName }) : ""}
  label={t("剪贴板同步申请")}
  onClose={onClose}
>
  {#if req}
    <div class="opt">
      <span class="oi"><Icon name="clipboard" /></span>
      <span class="om">
        <span class="on">{t("接受后自动同步当前剪贴板文本和图片")}</span>
        <span class="od">{t("只同步最新一份，不保存历史、不写日志正文；可随时在设备行或设置里关闭。")}</span>
      </span>
    </div>
    <p class="field-hint">{t("60 秒内未处理自动作废（剩余 {n} 秒）。", { n: left })}</p>
  {/if}

  {#snippet foot()}
    <button class="btn btn-secondary" type="button" onclick={() => void answer(false)}>{t("拒绝")}</button>
    <button class="btn btn-primary" type="button" onclick={() => void answer(true)}>{t("接受")}</button>
  {/snippet}
</Sheet>
