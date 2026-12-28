<script lang="ts">
  import { onMount } from "svelte";
  import Sheet from "../components/Sheet.svelte";
  import Icon from "$lib/components/Icon.svelte";
  import * as store from "../store.svelte";
  import * as shares from "$lib/stores/shares.svelte";
  import * as devicesStore from "$lib/stores/devices.svelte";
  import {
    deviceShareAccessFor,
    deviceShareWillConvertAll,
    isShareScoped,
    planDeviceShareChanges,
    type DeviceShareAccess,
  } from "$lib/shareAccess";
  import { t } from "$lib/i18n.svelte";
  import type { ShareItem } from "$lib/types";

  /**
   * 设备页「共享权限」（安卓底板）：与桌面端 `DeviceShareSettingsDialog` 同一套语义 ——
   * 选这台设备能看哪些本机共享项 + 每项写回/含隐藏。读写的仍是共享项上的同一份 `peer_access`，
   * 两个入口改同一份配置；这里只提交真正变化的共享项，让后端按当前已配对设备原子保存。
   */
  let { peerId, onClose }: { peerId: string; onClose: () => void } = $props();

  const peer = $derived(devicesStore.deviceById(peerId));
  const peerName = $derived(peer ? devicesStore.deviceShortName(peer) : "");
  const list = $derived(shares.getShares());

  let booting = $state(true);
  let bootError = $state<string | null>(null);
  let ready = $state(false);
  let saving = $state(false);
  let draft = $state<Record<string, DeviceShareAccess>>({});

  async function loadDraft(): Promise<void> {
    booting = true;
    bootError = null;
    ready = false;
    await shares.loadShares();
    const error = shares.getSharesError();
    const current = shares.getShares();
    if (error && current.length === 0) {
      bootError = error;
      booting = false;
      return;
    }
    const next: Record<string, DeviceShareAccess> = {};
    for (const share of current) next[share.id] = deviceShareAccessFor(share, peerId);
    draft = next;
    ready = true;
    booting = false;
  }

  onMount(() => {
    if (!peer) {
      booting = false;
      return;
    }
    void loadDraft();
  });

  // 共享项列表在底板打开期间被刷新出新项时补进草稿；已有条目的勾选不覆盖。
  $effect(() => {
    if (!ready) return;
    const current = list;
    let next: Record<string, DeviceShareAccess> | null = null;
    for (const share of current) {
      if (!draft[share.id]) {
        next ??= { ...draft };
        next[share.id] = deviceShareAccessFor(share, peerId);
      }
    }
    if (next) draft = next;
  });

  const stats = $derived.by(() => {
    let visible = 0;
    let writable = 0;
    let hidden = 0;
    for (const share of list) {
      const item = draft[share.id];
      if (!item?.visible) continue;
      visible += 1;
      if (item.allowWriteBack) writable += 1;
      if (item.includeHidden) hidden += 1;
    }
    return { visible, writable, hidden };
  });

  const conversions = $derived.by(() => {
    const out: ShareItem[] = [];
    for (const share of list) {
      const item = draft[share.id];
      if (item && deviceShareWillConvertAll(share, peerId, item)) out.push(share);
    }
    return out;
  });

  function updateShare(shareId: string, next: DeviceShareAccess): void {
    if (saving) return;
    draft = { ...draft, [shareId]: next };
  }

  function toggleVisible(share: ShareItem, visible: boolean): void {
    const current = draft[share.id] ?? deviceShareAccessFor(share, peerId);
    updateShare(share.id, { ...current, visible });
  }

  function togglePerm(share: ShareItem, field: "allowWriteBack" | "includeHidden"): void {
    const current = draft[share.id];
    if (!current || !current.visible) return;
    updateShare(share.id, { ...current, [field]: !current[field] });
  }

  function scopeLabel(share: ShareItem, item: DeviceShareAccess): string {
    if (isShareScoped(share)) return t("仅指定设备");
    if (deviceShareWillConvertAll(share, peerId, item)) return t("保存后改为仅指定设备");
    return t("所有设备");
  }

  function requestClose(): void {
    if (!saving) onClose();
  }

  async function confirm(): Promise<void> {
    if (!peer || !ready || saving) return;
    const pending = planDeviceShareChanges(list, draft, peerId);
    if (pending.length === 0) {
      onClose();
      return;
    }
    saving = true;
    try {
      await shares.setDeviceShareAccess(peerId, pending);
      for (const change of pending) {
        document.dispatchEvent(new CustomEvent("od:share-options-changed", {
          detail: { shareId: change.shareId },
        }));
      }
      onClose();
    } catch (e) {
      store.failed(t("切换失败"), e);
    } finally {
      saving = false;
    }
  }

  const desc = $derived(
    peer
      ? `${peerName} · ${peer.online ? t("在线") : t("离线 · 连上后生效")}`
      : t("设备已不在设备列表中。"),
  );
</script>

<Sheet
  title={t("共享权限")}
  {desc}
  label={t("共享权限")}
  tall
  sheetClass="ms-share-sheet"
  bodyClass="ms-settings-body"
  onClose={requestClose}
>
  {#if !peer}
    <div class="ms-empty">{t("设备已不在设备列表中。")}</div>
  {:else if booting}
    <div class="ms-empty">{t("正在加载共享项…")}</div>
  {:else if bootError}
    <div class="ms-error">
      <span>{t("加载共享项失败：{error}", { error: bootError })}</span>
      <button class="btn btn-secondary btn-sm" type="button" onclick={() => void loadDraft()} disabled={booting}>{t("重试")}</button>
    </div>
  {:else if list.length === 0}
    <div class="ms-empty">{t("还没有本机共享项。先到本机页添加共享项，再回来设置。")}</div>
  {:else}
    <p class="ms-intro">
      {t("选择这台设备能查看的本机共享项；每项可单独设置写回与隐藏文件权限。离线设备连上长连接后生效，未广播的共享项在开启广播后生效。")}
    </p>

    <div class="ms-list ms-list-scoped ms-devices">
      {#each list as share (share.id)}
        {@const item = draft[share.id]}
        {#if item}
          <div class="ms-device" class:off={!item.visible}>
            <label class="ms-check">
              <input
                type="checkbox"
                checked={item.visible}
                aria-label={t("允许这台设备查看 {name}", { name: share.name })}
                onchange={(e) => toggleVisible(share, e.currentTarget.checked)}
              />
              <span class="ms-box"><Icon name="check" /></span>
            </label>
            <span class="ms-ico" class:dir={share.isDir}><Icon name={share.isDir ? "folder" : "file"} /></span>
            <div class="ms-meta">
              <div class="ms-name-line">
                <span class="ms-dev-name" title={share.name}>{share.name}</span>
                <span
                  class="ms-scope-tag"
                  class:warn={!isShareScoped(share) && deviceShareWillConvertAll(share, peerId, item)}
                >{scopeLabel(share, item)}</span>
              </div>
              <div class="ms-subline">
                <span class="ms-share-path" title={share.path}>{share.path}</span>
                {#if !share.broadcastEnabled}
                  <span class="ms-tag">{t("未广播")}</span>
                {/if}
                {#if share.available === false}
                  <span class="ms-tag warn">{t("路径不可用")}</span>
                {/if}
              </div>
            </div>
            <div class="ms-chips">
              <button
                class="ms-chip write"
                class:on={item.visible && item.allowWriteBack}
                type="button"
                disabled={!item.visible}
                aria-pressed={item.visible && item.allowWriteBack}
                title={t("允许写回：上传、删除、WebDAV 保存")}
                onclick={() => togglePerm(share, "allowWriteBack")}
              ><i class="ms-tick" aria-hidden="true"></i>{t("可写")}</button>
              <button
                class="ms-chip hid"
                class:on={item.visible && item.includeHidden}
                type="button"
                disabled={!item.visible}
                aria-pressed={item.visible && item.includeHidden}
                title={t("允许看到 .env、.git 等隐藏文件")}
                onclick={() => togglePerm(share, "includeHidden")}
              ><i class="ms-tick" aria-hidden="true"></i>{t("含隐藏")}</button>
            </div>
          </div>
        {/if}
      {/each}
    </div>

    <div class="ms-summary">
      <span class:warn={stats.visible === 0}>{t("已允许 {visible} 项 · 可写 {writable} 项 · 含隐藏 {hidden} 项", {
        visible: stats.visible,
        writable: stats.writable,
        hidden: stats.hidden,
      })}</span>
      <span class="ms-legend">{t("亮色 = 允许 · 灰色 = 不允许")}</span>
    </div>

    {#if conversions.length > 0}
      <div class="ms-risk" role="note">
        <span class="ms-risk-ico" aria-hidden="true">!</span>
        <div>
          <div class="ms-risk-title">
            {t("保存后，{n} 个共享项将改为「仅指定设备」", { n: conversions.length })}
          </div>
          <div class="ms-risk-desc">
            {t("这些共享项原本对所有设备（含之后新配对的）开放；改为仅指定设备后，之后新配对的设备不会自动看到它们。")}
          </div>
        </div>
      </div>
    {/if}

    {#if stats.hidden > 0}
      <div class="ms-risk" role="note">
        <span class="ms-risk-ico" aria-hidden="true">!</span>
        <div>
          <div class="ms-risk-title">
            {t("这台设备能看到 {n} 个共享项里的隐藏文件（.env、.git 等）", { n: stats.hidden })}
          </div>
          <div class="ms-risk-desc">
            {t("隐藏项会进入它的目录树、下载、WebDAV 与更新记录；变更通知同样不过滤。未广播的共享项在开启广播后生效。")}
          </div>
        </div>
      </div>
    {/if}
  {/if}

  {#snippet foot()}
    <button
      class="btn btn-primary"
      type="button"
      disabled={saving || booting || !ready || !!bootError || !peer}
      aria-busy={saving}
      onclick={() => void confirm()}
    >{t("确认")}</button>
  {/snippet}
</Sheet>
