<script lang="ts">
  import type { PickedFile } from "$lib/types";
  import { formatFileSize } from "$lib/types";
  import * as chat from "$lib/stores/chat.svelte";
  import { deviceInteractionChip, deviceShortName, getDevices } from "$lib/stores/devices.svelte";
  import EmptyState from "$lib/components/EmptyState.svelte";
  import FileIcon from "$lib/components/FileIcon.svelte";
  import Sheet from "../components/Sheet.svelte";
  import * as store from "../store.svelte";
  import { handleNameTipClick } from "../nameTip.svelte";
  import { t } from "$lib/i18n.svelte";

  // 系统分享（相册图片 / 文件管理器文件）进来后的落点：选一台设备，把这批东西发给它。
  // 相册里分享一次可能有多张图；文件管理器里可能是单个或多个任意文件 —— 都走同一张表。
  let { files, onClose }: { files: PickedFile[]; onClose: () => void } = $props();

  // OrbDrop 设备离线也能选（文件先排队等它上线）；LocalSend 仍只列在线设备。
  // 排序沿用设备表（在线在前，长连接/已配对优先）。
  const candidates = $derived(
    getDevices().filter((d) => d.online || d.transport !== "localsend"),
  );

  let picked = $state("");
  let sending = $state(false);

  const target = $derived(candidates.find((d) => d.id === picked) ?? null);
  const total = $derived(files.reduce((n, f) => n + (f.isDir ? 0 : f.size), 0));

  /**
   * 点「发送」：先把表收掉再发？不行 —— 发送失败（比如对端正好掉线）要能重试，所以这里留在表上
   * 等结果；成功 / 部分成功才关表并跳到那台设备的会话（文件气泡 / 图片消息在那里看得到）。
   */
  async function send(): Promise<void> {
    const d = target;
    if (!d || sending) return;
    sending = true;
    try {
      const res = await store.sendSharedToDevice(d.id, files);
      const done = res.images + res.files;
      const name = deviceShortName(d);
      if (res.failed > 0 && done === 0) {
        store.failed(t("发送"), res.error ?? t("原因不明"));
        return;
      }
      if (res.failed > 0) {
        store.toast(
          t("已发送 {done} 项，{failed} 项失败：{error}", {
            done,
            failed: res.failed,
            error: res.error ?? t("原因不明"),
          }),
          "warning",
        );
      } else if (res.files > 0 && res.queued > 0 && res.images === 0) {
        store.toast(t("已加入等待发送"), "file");
      } else if (res.files > 0) {
        store.toast(t("正在发送到「{name}」", { name }), "file");
      } else {
        store.toast(t("已发送到「{name}」", { name }), "check");
      }
      onClose();
      store.openChat(d.id);
    } catch (e) {
      store.failed(t("发送"), e);
    } finally {
      sending = false;
    }
  }
</script>

<Sheet
  title={t("发送分享的内容")}
  desc={t("图片会作为图片消息发送，其它文件会作为文件消息发送。")}
  label={t("选择发送目标")}
  {onClose}
>
  <div class="sec-label flush">
    <span>{t("已选内容")}</span>
    <span class="num">{t("{n} 项 · {size}", { n: files.length, size: formatFileSize(total) })}</span>
  </div>
  <div class="card list">
    {#each files as f (f.path)}
      <div class="frow">
        <FileIcon name={f.name} isDir={f.isDir} size="calc(20 * var(--u))" />
        <span class="fmain">
          <!-- svelte-ignore a11y_click_events_have_key_events -->
          <!-- svelte-ignore a11y_no_static_element_interactions -->
          <span class="fname2" title={f.name} onclick={(e) => handleNameTipClick(e, f.name)}>{f.name}</span>
          <span class="fmeta" class:num={!f.isDir}>{f.isDir ? t("文件夹") : formatFileSize(f.size)}</span>
        </span>
      </div>
    {/each}
  </div>

  <div class="sec-label flush">
    <span>{t("发送到")}</span>
    <span class="num">{t("{n} 台设备", { n: candidates.length })}</span>
  </div>
  {#if candidates.length === 0}
    <div class="card list">
      <EmptyState
        framed={false}
        icon="devices"
        title={t("没有在线设备")}
        sub={t("先把要接收的设备连到同一局域网并上线。")}
      />
    </div>
  {:else}
    <div class="stack">
      {#each candidates as d (d.id)}
        {@const chip = deviceInteractionChip(d)}
        <label class="pick" class:is-checked={picked === d.id} class:is-offline={!d.online}>
          <input type="radio" name="shareTarget" value={d.id} bind:group={picked} />
          <span class="pav tone-{chip?.tone ?? 'offline'}">{chat.peerInitial(d.id)}</span>
          <span class="fmain">
            <span class="fname2" title={deviceShortName(d)}>{deviceShortName(d)}</span>
            <span class="fmeta num">{d.ip}</span>
          </span>
          {#if d.transport === "localsend"}
            <span class="ls-badge" title="LocalSend">LS</span>
          {/if}
          {#if chip}
            <span class="state-chip {chip.tone}" title={chip.label}>
              <i class="dot {chip.dot} {chip.solid ? 'solid' : ''}" aria-hidden="true"></i>{chip.label}
            </span>
          {/if}
        </label>
      {/each}
    </div>
  {/if}

  {#snippet foot()}
    <button class="btn btn-secondary" type="button" disabled={sending} onclick={onClose}>{t("取消")}</button>
    <button class="btn btn-primary" type="button" disabled={!target || sending} onclick={() => void send()}>
      {sending ? t("发送中…") : t("发送")}
    </button>
  {/snippet}
</Sheet>
