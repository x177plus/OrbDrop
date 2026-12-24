<script lang="ts">
  import Sheet from "../components/Sheet.svelte";
  import Icon from "$lib/components/Icon.svelte";
  import EmptyState from "$lib/components/EmptyState.svelte";
  import * as store from "../store.svelte";
  import * as shares from "$lib/stores/shares.svelte";
  import * as devicesStore from "$lib/stores/devices.svelte";
  import { shareWriteAllowed, type SharePeerGrant } from "$lib/types";
  import {
    isShareScoped,
    shareGrantFor,
    shareAllAccess,
    shareAccessSnapshot,
    initialScopedGrants,
    newGrantFor,
    type ShareAccessState,
  } from "$lib/shareAccess";
  import { t } from "$lib/i18n.svelte";

  /**
   * 共享设置（安卓底板）：与桌面端 `ShareSettingsDialog` 同一套语义 ——
   * 共享给谁 + 每台设备能不能写回 / 看到隐藏文件。广播总开关仍在操作表里；未广播时也能改，
   * 下次开启广播才生效。改动只写进本地草稿；点「确认」才通过 `set_share_access` 整份提交，
   * 点右上角 X / 遮罩 / Esc 直接关闭，不保存也不发请求。
   */
  let { shareId, onClose }: { shareId: string; onClose: () => void } = $props();

  interface DeviceRow {
    id: string;
    name: string;
    online: boolean;
    grant?: SharePeerGrant;
  }

  const share = $derived(shares.getShares().find((s) => s.id === shareId));

  function initialDraft(): ShareAccessState | null {
    const current = shares.getShares().find((s) => s.id === shareId);
    return current ? shareAccessSnapshot(current) : null;
  }

  /** 本地草稿：勾选 / 切换只改它，点「确认」才落库。 */
  let draft = $state<ShareAccessState | null>(initialDraft());
  let saving = $state(false);

  $effect(() => {
    if (share && !draft) draft = shareAccessSnapshot(share);
  });

  const pairedDevices = $derived(
    devicesStore.getDevices().filter((d) => d.paired && d.transport !== "localsend"),
  );
  const scoped = $derived(draft ? isShareScoped(draft) : false);
  const allWrite = $derived(draft ? shareWriteAllowed(draft) : true);
  const allHidden = $derived(draft?.includeHidden === true);
  const onBroadcast = $derived(share?.broadcastEnabled === true);

  const deviceRows = $derived.by((): DeviceRow[] => {
    const d = draft;
    if (!d || !isShareScoped(d)) return [];
    const rows: DeviceRow[] = pairedDevices.map((device) => ({
      id: device.id,
      name: devicesStore.deviceShortName(device),
      online: device.online,
      grant: shareGrantFor(d, device.id),
    }));
    const known = new Set(rows.map((r) => r.id));
    for (const grant of d.peerAccess ?? []) {
      if (known.has(grant.peerId)) continue;
      rows.push({ id: grant.peerId, name: t("未知设备"), online: false, grant });
    }
    return rows;
  });

  const stats = $derived.by(() => {
    const d = draft;
    if (!d) return { checked: 0, ro: 0, hidden: 0 };
    if (!isShareScoped(d)) {
      const write = shareWriteAllowed(d);
      const hidden = d.includeHidden === true;
      return {
        checked: pairedDevices.length,
        ro: write ? 0 : pairedDevices.length,
        hidden: hidden ? pairedDevices.length : 0,
      };
    }
    let checked = 0;
    let ro = 0;
    let hidden = 0;
    for (const row of deviceRows) {
      if (!row.grant) continue;
      checked++;
      if (!row.grant.allowWriteBack) ro++;
      if (row.grant.includeHidden) hidden++;
    }
    return { checked, ro, hidden };
  });

  const summary = $derived.by(() => {
    if (!draft || !isShareScoped(draft)) return "";
    if (stats.checked === 0) return t("尚未选择设备");
    let text = t("已选 {n} 台", { n: stats.checked });
    if (stats.ro > 0) text += ` · ${t("{n} 台只读", { n: stats.ro })}`;
    if (stats.hidden > 0) text += ` · ${t("{n} 台含隐藏", { n: stats.hidden })}`;
    return text;
  });

  const risk = $derived.by(() => {
    const d = draft;
    if (!d) return null;
    if (!isShareScoped(d)) {
      if (!allHidden) return null;
      return {
        title: onBroadcast
          ? t("所有设备（含之后连上的）都能看到隐藏文件（.env、.git 等）")
          : t("开启广播后，所有设备（含之后连上的）都能看到隐藏文件（.env、.git 等）"),
        desc: t("隐藏项会进入所有设备的目录树、下载、WebDAV 与更新记录；变更通知同样不过滤。"),
      };
    }
    if (stats.hidden <= 0) return null;
    return {
      title: onBroadcast
        ? t("{n} 台设备能看到隐藏文件（.env、.git 等）", { n: stats.hidden })
        : t("开启广播后，{n} 台设备能看到隐藏文件（.env、.git 等）", { n: stats.hidden }),
      desc: t("隐藏项只会出现在这些设备的目录树、下载、WebDAV 与更新记录；变更通知也只发给它们。"),
    };
  });

  function setMode(mode: "all" | "some"): void {
    const d = draft;
    if (!d || saving) return;
    if (mode === "all") {
      if (isShareScoped(d)) draft = shareAllAccess(d);
      return;
    }
    if (isShareScoped(d)) return;
    draft = {
      peerAccess: initialScopedGrants(pairedDevices, d),
      allowWriteBack: shareWriteAllowed(d),
      includeHidden: d.includeHidden === true,
    };
  }

  function toggleAll(field: "allowWriteBack" | "includeHidden"): void {
    const d = draft;
    if (!d || saving) return;
    draft = {
      peerAccess: null,
      allowWriteBack: field === "allowWriteBack" ? !shareWriteAllowed(d) : shareWriteAllowed(d),
      includeHidden: field === "includeHidden" ? !d.includeHidden : d.includeHidden === true,
    };
  }

  function toggleDevice(peerId: string, checked: boolean): void {
    const d = draft;
    if (!d || saving) return;
    const grants = (d.peerAccess ?? []).map((grant) => ({ ...grant }));
    const index = grants.findIndex((g) => g.peerId === peerId);
    if (checked && index < 0) grants.push(newGrantFor(d, peerId));
    if (!checked && index >= 0) grants.splice(index, 1);
    draft = { ...d, peerAccess: grants };
  }

  function toggleGrant(peerId: string, field: "allowWriteBack" | "includeHidden"): void {
    const d = draft;
    if (!d || saving) return;
    const grants = (d.peerAccess ?? []).map((grant) => ({
      ...grant,
      [field]: grant.peerId === peerId ? !grant[field] : grant[field],
    }));
    draft = { ...d, peerAccess: grants };
  }

  function sameGrantSet(a: SharePeerGrant[] | null, b: SharePeerGrant[] | null): boolean {
    if (a === null || b === null) return a === b;
    if (a.length !== b.length) return false;
    const byPeer = new Map(a.map((grant) => [grant.peerId, grant]));
    return b.every((grant) => {
      const original = byPeer.get(grant.peerId);
      return !!original
        && original.allowWriteBack === grant.allowWriteBack
        && original.includeHidden === grant.includeHidden;
    });
  }

  const dirty = $derived.by(() => {
    if (!share || !draft) return false;
    const original = shareAccessSnapshot(share);
    return original.allowWriteBack !== draft.allowWriteBack
      || original.includeHidden !== draft.includeHidden
      || !sameGrantSet(original.peerAccess, draft.peerAccess);
  });

  function requestClose(): void {
    if (!saving) onClose();
  }

  /** 只有点「确认」才落库；X / 遮罩 / Esc 走 `onClose`，草稿直接丢弃。 */
  async function confirm(): Promise<void> {
    const s = share;
    const d = draft;
    if (!s || !d || saving) return;
    if (!dirty) {
      onClose();
      return;
    }
    const next: ShareAccessState = {
      peerAccess: d.peerAccess ? d.peerAccess.map((grant) => ({ ...grant })) : null,
      allowWriteBack: d.allowWriteBack,
      includeHidden: d.includeHidden,
    };
    saving = true;
    try {
      await shares.setShareAccess(s.id, next);
      document.dispatchEvent(new CustomEvent("od:share-options-changed", {
        detail: { shareId: s.id },
      }));
      onClose();
    } catch (e) {
      store.failed(t("切换失败"), e);
    } finally {
      saving = false;
    }
  }
</script>

{#snippet shareHeaderDesc()}
  {#if share}
    <span class="ms-share-sub">
      <span class="ms-share-name">{share.name}</span>
      <span class="ms-share-path" title={share.path}>{share.path}</span>
    </span>
  {/if}
{/snippet}

{#snippet shareHeaderBadge()}
  {#if share}
    <span class="ms-live" class:off={!onBroadcast}>
      <i aria-hidden="true"></i>{onBroadcast ? t("广播中") : t("未广播")}
    </span>
  {/if}
{/snippet}

<Sheet
  title={t("共享设置")}
  desc={share ? shareHeaderDesc : ""}
  headAction={share ? shareHeaderBadge : undefined}
  label={t("共享设置")}
  tall
  sheetClass="ms-share-sheet"
  bodyClass="ms-settings-body"
  onClose={requestClose}
>
  {#if !share}
    <EmptyState icon="folder" title={t("共享项已不存在")} />
  {:else}
    {#if !onBroadcast}
      <div class="ms-paused">
        <Icon name="warning" />
        <span>{t("当前未广播。设置仍可修改，下次开启广播时生效。")}</span>
      </div>
    {/if}

    <div class="ms-scope">
      <div class="ms-label">
        <span>{t("共享给")}</span>
        <span class="ms-hint">{t("点亮的权限才生效")}</span>
      </div>
      <div class="ms-seg" role="radiogroup" aria-label={t("共享给")}>
        <label class="ms-seg-opt">
          <input type="radio" name="ms-scope" value="all" checked={!scoped} onchange={() => setMode("all")} />
          <span>{t("所有设备")}</span>
        </label>
        <label class="ms-seg-opt">
          <input type="radio" name="ms-scope" value="some" checked={scoped} onchange={() => setMode("some")} />
          <span>{t("仅指定设备")}</span>
        </label>
      </div>
      <p class="ms-desc">
        {scoped
          ? t("逐台勾选；每台设备单独设置可写与含隐藏，离线设备连上后生效。")
          : t("统一权限：保持长连接的已配对设备都能访问，之后连上的自动加入。")}
      </p>
    </div>

    {#if !scoped}
      <div class="ms-list ms-list-all">
        <div class="ms-device ms-device-all">
          <span class="ms-ico"><Icon name="devices" /></span>
          <div class="ms-meta">
            <span class="ms-dev-name">{t("所有已配对设备")}</span>
            <span class="ms-dev-desc" title={t("保持长连接的设备都能访问；之后连上的自动加入。")}>{t("保持长连接的设备都能访问；之后连上的自动加入。")}</span>
          </div>
          <div class="ms-chips">
            <button
              class="ms-chip write"
              class:on={allWrite}
              type="button"
              aria-pressed={allWrite}
              title={t("允许写回：上传、删除、WebDAV 保存")}
              onclick={() => toggleAll("allowWriteBack")}
            ><i class="ms-tick" aria-hidden="true"></i>{t("可写")}</button>
            <button
              class="ms-chip hid"
              class:on={allHidden}
              type="button"
              aria-pressed={allHidden}
              title={t("允许看到 .env、.git 等隐藏文件")}
              onclick={() => toggleAll("includeHidden")}
            ><i class="ms-tick" aria-hidden="true"></i>{t("含隐藏")}</button>
          </div>
        </div>
      </div>
    {:else}
      <div class="ms-list ms-list-scoped ms-devices">
      {#each deviceRows as row (row.id)}
        <div class="ms-device" class:off={!row.grant}>
          <label class="ms-check">
            <input
              type="checkbox"
              checked={!!row.grant}
              aria-label={t("共享给 {name}", { name: row.name })}
              onchange={(e) => toggleDevice(row.id, e.currentTarget.checked)}
            />
            <span class="ms-box"><Icon name="check" /></span>
          </label>
          <span class="ms-ico"><Icon name="devices" /></span>
          <div class="ms-meta">
            <span class="ms-dev-name" title={row.name}>{row.name}</span>
            <span class="ms-dev-status" class:online={row.online}>
              <i aria-hidden="true"></i>{row.online ? t("在线") : t("离线 · 连上后生效")}
            </span>
          </div>
          <div class="ms-chips">
            <button
              class="ms-chip write"
              class:on={row.grant?.allowWriteBack === true}
              type="button"
              disabled={!row.grant}
              aria-pressed={row.grant?.allowWriteBack === true}
              title={t("允许写回：上传、删除、WebDAV 保存")}
              onclick={() => toggleGrant(row.id, "allowWriteBack")}
            ><i class="ms-tick" aria-hidden="true"></i>{t("可写")}</button>
            <button
              class="ms-chip hid"
              class:on={row.grant?.includeHidden === true}
              type="button"
              disabled={!row.grant}
              aria-pressed={row.grant?.includeHidden === true}
              title={t("允许看到 .env、.git 等隐藏文件")}
              onclick={() => toggleGrant(row.id, "includeHidden")}
            ><i class="ms-tick" aria-hidden="true"></i>{t("含隐藏")}</button>
          </div>
        </div>
      {/each}
      {#if deviceRows.length === 0}
        <div class="ms-empty">{t("还没有已配对的设备。")}</div>
      {/if}
      </div>
      <div class="ms-summary">
        <span class:warn={stats.checked === 0}>{summary}</span>
        <span class="ms-legend">{t("亮色 = 允许 · 灰色 = 不允许")}</span>
      </div>
    {/if}

    {#if risk}
      <div class="ms-risk" role="note">
        <span class="ms-risk-ico" aria-hidden="true">!</span>
        <div>
          <div class="ms-risk-title">{risk.title}</div>
          <div class="ms-risk-desc">{risk.desc}</div>
        </div>
      </div>
    {/if}
  {/if}

  {#snippet foot()}
    <button
      class="btn btn-primary"
      type="button"
      disabled={saving}
      aria-busy={saving}
      onclick={() => void confirm()}
    >{t("确认")}</button>
  {/snippet}
</Sheet>
