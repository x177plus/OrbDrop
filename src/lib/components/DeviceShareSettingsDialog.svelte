<script lang="ts">
  import { onMount } from 'svelte';
  import ModalDialog from './ModalDialog.svelte';
  import Icon from './Icon.svelte';
  import { getShares, getSharesError, loadShares, setDeviceShareAccess } from '$lib/stores/shares.svelte';
  import { deviceById, deviceShortName } from '$lib/stores/devices.svelte';
  import {
    deviceShareAccessFor,
    deviceShareWillConvertAll,
    isShareScoped,
    planDeviceShareChanges,
    type DeviceShareAccess,
  } from '$lib/shareAccess';
  import { t } from '$lib/i18n.svelte';
  import type { ShareItem } from '$lib/types';

  /**
   * 设备页「共享权限」（桌面端）：选这台设备能看哪些本机共享项，以及每项的可写/含隐藏权限。
   *
   * 与共享项的「共享设置」读写同一份 `peer_access`，只是视角反过来：
   * - 共享项当前是「所有设备」时，这里显示为可见并用共享项级权限；改动后才由后端材料化成
   *   「仅指定设备」（其他已配对设备沿用共享项级默认，目标设备用这里的设置），因此会明确提示
   *   之后新配对的设备不再自动看到它。
   * - 只提交真正变化的共享项，避免覆盖共享项那一侧同时改的其他设备/广播状态。
   */
  let {
    peerId,
    onClose,
    onToast,
  }: {
    peerId: string;
    onClose: () => void;
    onToast: (msg: string) => void;
  } = $props();

  const peer = $derived(deviceById(peerId));
  const peerName = $derived(peer ? deviceShortName(peer) : '');
  const shares = $derived(getShares());

  let booting = $state(true);
  let bootError = $state<string | null>(null);
  let ready = $state(false);
  let saving = $state(false);
  let draft = $state<Record<string, DeviceShareAccess>>({});

  async function loadDraft(): Promise<void> {
    booting = true;
    bootError = null;
    ready = false;
    await loadShares();
    const error = getSharesError();
    const list = getShares();
    if (error && list.length === 0) {
      bootError = error;
      booting = false;
      return;
    }
    const next: Record<string, DeviceShareAccess> = {};
    for (const share of list) next[share.id] = deviceShareAccessFor(share, peerId);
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

  // 列表在弹窗打开期间被刷新出新共享项时补进草稿；已有条目的勾选不被覆盖。
  $effect(() => {
    if (!ready) return;
    const list = shares;
    let next: Record<string, DeviceShareAccess> | null = null;
    for (const share of list) {
      if (!draft[share.id]) {
        next ??= { ...draft };
        next[share.id] = deviceShareAccessFor(share, peerId);
      }
    }
    if (next) draft = next;
  });

  const changes = $derived(planDeviceShareChanges(shares, draft, peerId));
  const stats = $derived.by(() => {
    let visible = 0;
    let writable = 0;
    let hidden = 0;
    for (const share of shares) {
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
    for (const share of shares) {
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

  function togglePerm(share: ShareItem, field: 'allowWriteBack' | 'includeHidden'): void {
    const current = draft[share.id];
    if (!current || !current.visible) return;
    updateShare(share.id, { ...current, [field]: !current[field] });
  }

  function scopeLabel(share: ShareItem, item: DeviceShareAccess): string {
    if (isShareScoped(share)) return t('仅指定设备');
    if (deviceShareWillConvertAll(share, peerId, item)) return t('保存后改为仅指定设备');
    return t('所有设备');
  }

  function scopeTitle(share: ShareItem, item: DeviceShareAccess): string {
    if (isShareScoped(share)) return t('这个共享项仅对指定设备开放。');
    if (deviceShareWillConvertAll(share, peerId, item)) {
      return t('保存后不再自动包含之后新配对的设备。');
    }
    return t('所有设备（含之后新配对的）都能看到。');
  }

  function requestClose(): void {
    if (!saving) onClose();
  }

  async function confirm(): Promise<void> {
    if (!peer || !ready || saving) return;
    const pending = planDeviceShareChanges(shares, draft, peerId);
    if (pending.length === 0) {
      onClose();
      return;
    }
    saving = true;
    try {
      await setDeviceShareAccess(peerId, pending);
      for (const change of pending) {
        document.dispatchEvent(new CustomEvent('od:share-options-changed', {
          detail: { shareId: change.shareId },
        }));
      }
      onClose();
    } catch (e) {
      onToast(t('切换失败：{error}', { error: String(e) }));
    } finally {
      saving = false;
    }
  }
</script>

<ModalDialog
  id="deviceShareSettingsDialog"
  overlayClass="dialog-fixed-overlay"
  dialogClass="share-device-dialog dialog-wide dialog-fixed"
  labelledBy="deviceShareSettingsTitle"
  onClose={requestClose}
>
  <header class="ds-head">
    <div class="ds-head-main">
      <h3 id="deviceShareSettingsTitle">{t('共享权限')}</h3>
      {#if peer}
        <div class="ds-sub">
          <span class="ds-name" title={peerName}>{peerName}</span>
          <span class="ds-status" class:online={peer.online}>
            <i aria-hidden="true"></i>{peer.online ? t('在线') : t('离线 · 连上后生效')}
          </span>
        </div>
      {/if}
    </div>
  </header>

  <div class="ds-body">
    {#if !peer}
      <div class="ds-empty">{t('设备已不在设备列表中。')}</div>
    {:else if booting}
      <div class="ds-empty">{t('正在加载共享项…')}</div>
    {:else if bootError}
      <div class="ds-error">
        <span>{t('加载共享项失败：{error}', { error: bootError })}</span>
        <button class="btn btn-secondary btn-sm" type="button" onclick={() => void loadDraft()}>{t('重试')}</button>
      </div>
    {:else if shares.length === 0}
      <div class="ds-empty">{t('还没有本机共享项。先到本机页添加共享项，再回来设置。')}</div>
    {:else}
      <p class="ds-intro">
        {t('选择这台设备能查看的本机共享项；每项可单独设置写回与隐藏文件权限。离线设备连上长连接后生效，未广播的共享项在开启广播后生效。')}
      </p>
      <div class="ds-label">
        <span>{t('本机共享项（{n}）', { n: shares.length })}</span>
        <span class="ds-hint">{t('点亮的权限才生效')}</span>
      </div>
      <div class="ds-list">
        {#each shares as share (share.id)}
          {@const item = draft[share.id]}
          {#if item}
            <div class="ds-row" class:off={!item.visible}>
              <label class="ds-check">
                <input
                  type="checkbox"
                  checked={item.visible}
                  aria-label={t('允许这台设备查看 {name}', { name: share.name })}
                  onchange={(e) => toggleVisible(share, e.currentTarget.checked)}
                />
                <span class="ds-box"><Icon name="check" /></span>
              </label>
              <span class="ds-ico" class:dir={share.isDir}><Icon name={share.isDir ? 'folder' : 'file'} /></span>
              <div class="ds-meta">
                <div class="ds-name-line">
                  <span class="ds-share-name" title={share.name}>{share.name}</span>
                  <span
                    class="ds-scope"
                    class:warn={!isShareScoped(share) && deviceShareWillConvertAll(share, peerId, item)}
                    title={scopeTitle(share, item)}
                  >{scopeLabel(share, item)}</span>
                </div>
                <div class="ds-subline">
                  <span class="ds-share-path" title={share.path}>{share.path}</span>
                  {#if !share.broadcastEnabled}
                    <span class="ds-tag" title={t('当前未广播。设置仍可修改，下次开启广播时生效。')}>{t('未广播')}</span>
                  {/if}
                  {#if share.available === false}
                    <span class="ds-tag warn" title={t('路径不可用')}>{t('路径不可用')}</span>
                  {/if}
                </div>
              </div>
              <div class="ds-chips">
                <button
                  class="ds-chip write"
                  class:on={item.visible && item.allowWriteBack}
                  type="button"
                  disabled={!item.visible}
                  aria-pressed={item.visible && item.allowWriteBack}
                  title={t('允许写回：上传、删除、WebDAV 保存')}
                  onclick={() => togglePerm(share, 'allowWriteBack')}
                >
                  <i class="ds-tick" aria-hidden="true"></i>{t('可写')}
                </button>
                <button
                  class="ds-chip hid"
                  class:on={item.visible && item.includeHidden}
                  type="button"
                  disabled={!item.visible}
                  aria-pressed={item.visible && item.includeHidden}
                  title={t('允许看到 .env、.git 等隐藏文件')}
                  onclick={() => togglePerm(share, 'includeHidden')}
                >
                  <i class="ds-tick" aria-hidden="true"></i>{t('含隐藏')}
                </button>
              </div>
            </div>
          {/if}
        {/each}
      </div>

      <div class="ds-summary">
        <span class:warn={stats.visible === 0}>{t('已允许 {visible} 项 · 可写 {writable} 项 · 含隐藏 {hidden} 项', {
          visible: stats.visible,
          writable: stats.writable,
          hidden: stats.hidden,
        })}</span>
        <span class="ds-legend">{t('亮色 = 允许 · 灰色 = 不允许')}</span>
      </div>

      {#if conversions.length > 0}
        <div class="ds-risk" role="note">
          <span class="ds-risk-ico" aria-hidden="true">!</span>
          <div>
            <div class="ds-risk-title">
              {t('保存后，{n} 个共享项将改为「仅指定设备」', { n: conversions.length })}
            </div>
            <div class="ds-risk-desc">
              {t('这些共享项原本对所有设备（含之后新配对的）开放；改为仅指定设备后，之后新配对的设备不会自动看到它们。')}
            </div>
          </div>
        </div>
      {/if}

      {#if stats.hidden > 0}
        <div class="ds-risk" role="note">
          <span class="ds-risk-ico" aria-hidden="true">!</span>
          <div>
            <div class="ds-risk-title">
              {t('这台设备能看到 {n} 个共享项里的隐藏文件（.env、.git 等）', { n: stats.hidden })}
            </div>
            <div class="ds-risk-desc">
              {t('隐藏项会进入它的目录树、下载、WebDAV 与更新记录；变更通知同样不过滤。未广播的共享项在开启广播后生效。')}
            </div>
          </div>
        </div>
      {/if}
    {/if}
  </div>

  <footer class="ds-foot">
    <button
      class="btn btn-primary ds-done"
      type="button"
      disabled={saving || booting || !ready || !!bootError || !peer}
      aria-busy={saving}
      onclick={() => void confirm()}
    >{t('确认')}</button>
  </footer>
</ModalDialog>

<style>
  :global(.dialog.share-device-dialog) { padding: 0; }
  .ds-head {
    flex: none;
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 10px;
    padding: 15px 46px 12px 18px;
    border-bottom: 1px solid var(--line-soft);
  }
  .ds-head-main { min-width: 0; }
  .ds-head h3 { margin: 0; font-size: var(--fs-md); font-weight: var(--fw-semibold); letter-spacing: var(--ls-tight); }
  .ds-sub { display: flex; align-items: center; gap: 8px; margin-top: 3px; min-width: 0; color: var(--muted); font-size: var(--fs-caption); }
  .ds-name { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-weight: var(--fw-medium); color: var(--fg); }
  .ds-status { flex: none; display: inline-flex; align-items: center; gap: 4px; color: var(--dim); font-size: var(--fs-micro); white-space: nowrap; }
  .ds-status i { width: 5px; height: 5px; border-radius: 50%; background: var(--dot-idle); }
  .ds-status.online { color: var(--ok-deep); }
  .ds-status.online i { background: var(--ok); }

  .ds-body {
    flex: 1 1 auto;
    min-height: 0;
    overflow: hidden;
    display: flex;
    flex-direction: column;
    padding: 12px 18px 14px;
  }
  .ds-body > :not(.ds-list) { flex: none; }
  .ds-intro { margin: 0 0 9px; color: var(--muted); font-size: var(--fs-caption); line-height: var(--lh-body); }
  .ds-label { display: flex; align-items: center; justify-content: space-between; gap: 8px; margin-bottom: 6px; color: var(--dim); font-size: var(--fs-caption); font-weight: var(--fw-semibold); }
  .ds-hint { color: var(--dim); font-size: var(--fs-micro); font-weight: var(--fw-regular); }

  .ds-list {
    flex: 1 1 auto;
    min-height: 0;
    overflow-y: auto;
    overscroll-behavior: contain;
    scrollbar-width: thin;
    display: flex;
    flex-direction: column;
    gap: 1px;
    margin: 0 -4px;
    padding: 4px;
    border-radius: var(--radius-tile);
    background: var(--surface-2);
  }
  .ds-row { display: flex; align-items: center; gap: 8px; padding: 8px; border-radius: var(--radius-icon); }
  .ds-row:hover { background: var(--surface); }
  .ds-row.off .ds-ico, .ds-row.off .ds-meta { opacity: 0.45; }
  .ds-row.off:hover { background: transparent; }

  .ds-check { position: relative; flex: none; display: inline-flex; cursor: pointer; }
  .ds-check input { position: absolute; width: 0; height: 0; opacity: 0; }
  .ds-box { display: grid; place-items: center; width: 16px; height: 16px; border: 1.5px solid var(--hairline); border-radius: var(--radius-check); background: var(--surface); color: transparent; transition: background 0.12s ease, border-color 0.12s ease; }
  .ds-box :global(.ic) { width: 11px; height: 11px; }
  .ds-check input:checked + .ds-box { border-color: var(--accent); background: var(--accent); color: var(--surface); }
  .ds-check input:focus-visible + .ds-box { outline: 2px solid var(--accent); outline-offset: 2px; }

  .ds-ico { flex: none; display: grid; place-items: center; color: var(--muted); }
  .ds-ico.dir { color: var(--warn); }
  .ds-ico :global(.ic) { width: 16px; height: 16px; }
  .ds-meta { flex: 1; min-width: 0; display: flex; flex-direction: column; gap: 2px; line-height: var(--lh-tight); }
  .ds-name-line { display: flex; align-items: center; gap: 6px; min-width: 0; }
  .ds-share-name { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: var(--fs-sm); font-weight: var(--fw-medium); }
  .ds-scope { flex: none; padding: 1px 6px; border-radius: var(--radius-pill); background: var(--surface); color: var(--muted); font-size: var(--fs-micro); line-height: var(--lh-title); white-space: nowrap; }
  .ds-scope.warn { background: var(--warn-soft); color: var(--warn-deep); }
  .ds-subline { display: flex; align-items: center; gap: 5px; min-width: 0; color: var(--dim); font-size: var(--fs-micro); }
  .ds-share-path { min-width: 0; flex: 1 1 auto; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-family: var(--font-mono); }
  .ds-tag { flex: none; padding: 0 5px; border-radius: var(--radius-pill); background: var(--surface); color: var(--muted); font-size: var(--fs-micro); line-height: var(--lh-title); white-space: nowrap; }
  .ds-tag.warn { background: var(--warn-soft); color: var(--warn-deep); }

  .ds-chips { flex: none; display: flex; align-items: center; gap: 5px; }
  .ds-chip {
    position: relative;
    display: inline-flex;
    align-items: center;
    gap: 3px;
    height: 26px;
    padding: 0 8px;
    border: 1px solid var(--line);
    border-radius: var(--radius-control);
    background: var(--surface);
    color: var(--muted);
    font-family: inherit;
    font-size: var(--fs-micro);
    font-weight: var(--fw-medium);
    line-height: 1;
    white-space: nowrap;
    cursor: pointer;
    transition: background 0.12s ease, border-color 0.12s ease, color 0.12s ease;
  }
  .ds-chip:hover:not(:disabled) { border-color: var(--hairline); color: var(--fg); }
  .ds-chip:focus-visible { outline: 2px solid var(--accent); outline-offset: 1px; }
  .ds-chip:disabled { opacity: 0.38; cursor: not-allowed; }
  .ds-tick { width: 7px; height: 4px; border-left: 1.5px solid currentColor; border-bottom: 1.5px solid currentColor; transform: rotate(-45deg) translateY(-1px); opacity: 0; transition: opacity 0.12s ease; }
  .ds-chip.on .ds-tick { opacity: 1; }
  .ds-chip.write.on { border-color: var(--accent-line); background: var(--accent-soft); color: var(--accent-deep); }
  .ds-chip.hid.on { border-color: var(--warn-line); background: var(--warn-soft); color: var(--warn-deep); }

  .ds-summary { display: flex; align-items: center; justify-content: space-between; gap: 8px; padding: 7px 3px 0; color: var(--muted); font-size: var(--fs-micro); }
  .ds-summary > span:first-child { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .ds-summary .warn { color: var(--warn-deep); font-weight: var(--fw-medium); }
  .ds-legend { flex: none; color: var(--dim); white-space: nowrap; }

  .ds-risk { display: flex; align-items: flex-start; gap: 8px; margin-top: 9px; padding: 8px 10px; border: 1px solid var(--warn-line); border-radius: var(--radius-action); background: var(--warn-soft); color: var(--warn-deep); }
  .ds-risk-ico { flex: none; display: grid; place-items: center; width: 16px; height: 16px; margin-top: 1px; border-radius: 50%; background: var(--warn); color: var(--surface); font-size: var(--fs-badge); font-weight: var(--fw-bold); }
  .ds-risk-title { font-size: var(--fs-caption); font-weight: var(--fw-semibold); line-height: var(--lh-compact); }
  .ds-risk-desc { margin-top: 1px; font-size: var(--fs-micro); line-height: var(--lh-body); opacity: 0.9; }

  .ds-foot { flex: none; display: flex; align-items: center; justify-content: flex-end; gap: 12px; padding: 11px 18px; border-top: 1px solid var(--line-soft); background: var(--surface-2); }
  .ds-done { flex: none; min-width: 68px; height: 32px; }

  .ds-empty { padding: 18px 8px; color: var(--muted); font-size: var(--fs-caption); text-align: center; line-height: var(--lh-body); }
  .ds-error { display: flex; flex-direction: column; align-items: center; gap: 10px; padding: 18px 8px; color: var(--warn-deep); font-size: var(--fs-caption); text-align: center; line-height: var(--lh-body); }
</style>
