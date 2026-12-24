<script lang="ts">
  import ModalDialog from './ModalDialog.svelte';
  import Icon from './Icon.svelte';
  import { getShares, setShareAccess } from '$lib/stores/shares.svelte';
  import { getDevices, deviceShortName } from '$lib/stores/devices.svelte';
  import { shareWriteAllowed, type SharePeerGrant } from '$lib/types';
  import {
    isShareScoped,
    shareGrantFor,
    shareAllAccess,
    shareAccessSnapshot,
    initialScopedGrants,
    newGrantFor,
    type ShareAccessState,
  } from '$lib/shareAccess';
  import { t } from '$lib/i18n.svelte';

  /**
   * 共享设置（桌面端）：给谁看 + 每台设备能不能写回、能不能看到隐藏文件。
   *
   * 广播总开关不在这里（仍在共享项行上）：未广播时也能进来改这里的设置，改完照存，
   * 下次开启广播才生效。改动只写进本地草稿；点「确认」才通过 `set_share_access` 整份提交，
   * 点右上角 X / 遮罩 / Esc 直接关闭，不保存也不发请求。
   */
  let {
    shareId,
    onClose,
    onToast,
  }: {
    shareId: string;
    onClose: () => void;
    onToast: (msg: string) => void;
  } = $props();

  interface DeviceRow {
    id: string;
    name: string;
    online: boolean;
    grant?: SharePeerGrant;
  }

  const share = $derived(getShares().find((s) => s.id === shareId));

  function initialDraft(): ShareAccessState | null {
    const current = getShares().find((s) => s.id === shareId);
    return current ? shareAccessSnapshot(current) : null;
  }

  /** 本地草稿：弹窗里所有勾选 / 切换只改它，点「确认」才落库。 */
  let draft = $state<ShareAccessState | null>(initialDraft());
  let saving = $state(false);

  // 极端情况下弹窗先挂载、共享项后到位：只在草稿还没建时补一次初始化，不覆盖用户改动。
  $effect(() => {
    if (share && !draft) draft = shareAccessSnapshot(share);
  });

  /** 可配置的设备：已配对的 OrbDrop 设备（离线也列出，连上后生效）。 */
  const pairedDevices = $derived(
    getDevices().filter((d) => d.paired && d.transport !== 'localsend'),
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
      name: deviceShortName(device),
      online: device.online,
      grant: shareGrantFor(d, device.id),
    }));
    // 理论上解除配对/拉黑会清掉授权；手改过配置或异常残留的条目也列出来，避免静默丢设置。
    const known = new Set(rows.map((r) => r.id));
    for (const grant of d.peerAccess ?? []) {
      if (known.has(grant.peerId)) continue;
      rows.push({ id: grant.peerId, name: t('未知设备'), online: false, grant });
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
    if (!draft || !isShareScoped(draft)) return '';
    if (stats.checked === 0) return t('尚未选择设备');
    let text = t('已选 {n} 台', { n: stats.checked });
    if (stats.ro > 0) text += ` · ${t('{n} 台只读', { n: stats.ro })}`;
    if (stats.hidden > 0) text += ` · ${t('{n} 台含隐藏', { n: stats.hidden })}`;
    return text;
  });

  const risk = $derived.by(() => {
    const d = draft;
    if (!d) return null;
    if (!isShareScoped(d)) {
      if (!allHidden) return null;
      return {
        title: onBroadcast
          ? t('所有设备（含之后连上的）都能看到隐藏文件（.env、.git 等）')
          : t('开启广播后，所有设备（含之后连上的）都能看到隐藏文件（.env、.git 等）'),
        desc: t('隐藏项会进入所有设备的目录树、下载、WebDAV 与更新记录；变更通知同样不过滤。'),
      };
    }
    if (stats.hidden <= 0) return null;
    return {
      title: onBroadcast
        ? t('{n} 台设备能看到隐藏文件（.env、.git 等）', { n: stats.hidden })
        : t('开启广播后，{n} 台设备能看到隐藏文件（.env、.git 等）', { n: stats.hidden }),
      desc: t('隐藏项只会出现在这些设备的目录树、下载、WebDAV 与更新记录；变更通知也只发给它们。'),
    };
  });

  function setMode(mode: 'all' | 'some'): void {
    const d = draft;
    if (!d || saving) return;
    if (mode === 'all') {
      if (isShareScoped(d)) draft = shareAllAccess(d);
      return;
    }
    if (isShareScoped(d)) return;
    // 切换那一刻谁看得到、能不能写、含不含隐藏保持不变；新勾选的设备用 newGrantFor。
    draft = {
      peerAccess: initialScopedGrants(pairedDevices, d),
      allowWriteBack: shareWriteAllowed(d),
      includeHidden: d.includeHidden === true,
    };
  }

  function toggleAll(field: 'allowWriteBack' | 'includeHidden'): void {
    const d = draft;
    if (!d || saving) return;
    draft = {
      peerAccess: null,
      allowWriteBack: field === 'allowWriteBack' ? !shareWriteAllowed(d) : shareWriteAllowed(d),
      includeHidden: field === 'includeHidden' ? !d.includeHidden : d.includeHidden === true,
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

  function toggleGrant(peerId: string, field: 'allowWriteBack' | 'includeHidden'): void {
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

  /** 保存期间忽略关闭手势，避免「点确认后又点 X」时请求已经在飞的歧义。 */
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
      await setShareAccess(s.id, next);
      document.dispatchEvent(new CustomEvent('od:share-options-changed', {
        detail: { shareId: s.id },
      }));
      onClose();
    } catch (e) {
      onToast(t('切换失败：{error}', { error: String(e) }));
    } finally {
      saving = false;
    }
  }

</script>

<ModalDialog
  id="shareSettingsDialog"
  overlayClass="dialog-fixed-overlay"
  dialogClass="share-settings-dialog dialog-wide dialog-fixed"
  labelledBy="shareSettingsTitle"
  initialFocus=".share-settings-dialog input[type='radio']:checked"
  onClose={requestClose}
>
  {#if !share}
    <div class="ss-missing">
      <h3 id="shareSettingsTitle">{t('共享设置')}</h3>
      <p class="d-desc">{t('共享项已不存在')}</p>
    </div>
  {:else}
    <header class="ss-head">
      <div class="ss-head-main">
        <h3 id="shareSettingsTitle">{t('共享设置')}</h3>
        <div class="ss-sub">
          <span class="ss-name">{share.name}</span>
          <span class="ss-path" title={share.path}>{share.path}</span>
        </div>
      </div>
      <span class="ss-live" class:off={!onBroadcast}>
        <i aria-hidden="true"></i>{onBroadcast ? t('广播中') : t('未广播')}
      </span>
    </header>

    <div class="ss-body">
      {#if !onBroadcast}
        <div class="ss-paused">
          <Icon name="warning" />
          <span>{t('当前未广播。设置仍可修改，下次开启广播时生效。')}</span>
        </div>
      {/if}

      <div class="ss-label">
        <span>{t('共享给')}</span>
        <span class="ss-label-hint">{t('点亮的权限才生效')}</span>
      </div>
      <div class="ss-seg" role="radiogroup" aria-label={t('共享给')}>
        <label class="ss-seg-opt">
          <input type="radio" name="share-scope" value="all" checked={!scoped} onchange={() => setMode('all')} />
          <span>{t('所有设备')}</span>
        </label>
        <label class="ss-seg-opt">
          <input type="radio" name="share-scope" value="some" checked={scoped} onchange={() => setMode('some')} />
          <span>{t('仅指定设备')}</span>
        </label>
      </div>
      <p class="ss-scope-desc">
        {scoped
          ? t('逐台勾选；每台设备单独设置可写与含隐藏，离线设备连上后生效。')
          : t('统一权限：保持长连接的已配对设备都能访问，之后连上的自动加入。')}
      </p>

      {#if !scoped}
        <div class="ss-list ss-list-all">
          <div class="ss-device ss-device-all">
            <span class="ss-ico"><Icon name="devices" /></span>
            <div class="ss-meta">
              <span class="ss-dev-name">{t('所有已配对设备')}</span>
              <span class="ss-dev-desc" title={t('保持长连接的设备都能访问；之后连上的自动加入。')}>{t('保持长连接的设备都能访问；之后连上的自动加入。')}</span>
            </div>
            <div class="ss-chips">
              <button
                class="ss-chip write"
                class:on={allWrite}
                type="button"
                aria-pressed={allWrite}
                title={t('允许写回：上传、删除、WebDAV 保存')}
                onclick={() => toggleAll('allowWriteBack')}
              >
                <i class="ss-tick" aria-hidden="true"></i>{t('可写')}
              </button>
              <button
                class="ss-chip hid"
                class:on={allHidden}
                type="button"
                aria-pressed={allHidden}
                title={t('允许看到 .env、.git 等隐藏文件')}
                onclick={() => toggleAll('includeHidden')}
              >
                <i class="ss-tick" aria-hidden="true"></i>{t('含隐藏')}
              </button>
            </div>
          </div>
        </div>
      {:else}
        <div class="ss-list ss-list-scoped">
          {#each deviceRows as row (row.id)}
            <div class="ss-device" class:off={!row.grant}>
              <label class="ss-check">
                <input
                  type="checkbox"
                  checked={!!row.grant}
                  aria-label={t('共享给 {name}', { name: row.name })}
                  onchange={(e) => toggleDevice(row.id, e.currentTarget.checked)}
                />
                <span class="ss-box"><Icon name="check" /></span>
              </label>
              <span class="ss-ico"><Icon name="devices" /></span>
              <div class="ss-meta">
                <span class="ss-dev-name" title={row.name}>{row.name}</span>
                <span class="ss-dev-status" class:online={row.online}>
                  <i aria-hidden="true"></i>{row.online ? t('在线') : t('离线 · 连上后生效')}
                </span>
              </div>
              <div class="ss-chips">
                <button
                  class="ss-chip write"
                  class:on={row.grant?.allowWriteBack === true}
                  type="button"
                  disabled={!row.grant}
                  aria-pressed={row.grant?.allowWriteBack === true}
                  title={t('允许写回：上传、删除、WebDAV 保存')}
                  onclick={() => toggleGrant(row.id, 'allowWriteBack')}
                >
                  <i class="ss-tick" aria-hidden="true"></i>{t('可写')}
                </button>
                <button
                  class="ss-chip hid"
                  class:on={row.grant?.includeHidden === true}
                  type="button"
                  disabled={!row.grant}
                  aria-pressed={row.grant?.includeHidden === true}
                  title={t('允许看到 .env、.git 等隐藏文件')}
                  onclick={() => toggleGrant(row.id, 'includeHidden')}
                >
                  <i class="ss-tick" aria-hidden="true"></i>{t('含隐藏')}
                </button>
              </div>
            </div>
          {/each}
          {#if deviceRows.length === 0}
            <div class="ss-empty">{t('还没有已配对的设备。')}</div>
          {/if}
        </div>
        <div class="ss-summary">
          <span class:warn={stats.checked === 0}>{summary}</span>
          <span class="ss-legend">{t('亮色 = 允许 · 灰色 = 不允许')}</span>
        </div>
      {/if}

      {#if risk}
        <div class="ss-risk" role="note">
          <span class="ss-risk-ico" aria-hidden="true">!</span>
          <div>
            <div class="ss-risk-title">{risk.title}</div>
            <div class="ss-risk-desc">{risk.desc}</div>
          </div>
        </div>
      {/if}
    </div>

    <footer class="ss-foot">
      <button
        class="btn btn-primary ss-done"
        type="button"
        disabled={saving}
        aria-busy={saving}
        onclick={() => void confirm()}
      >{t('确认')}</button>
    </footer>
  {/if}
</ModalDialog>

<style>
  /* 尺寸沿用统一弹窗规格：宽档 + 固定高度（`.dialog-wide.dialog-fixed` = 460 × 560，
     与更新记录同一档），这里只去掉默认内边距；切换范围 / 开关含隐藏时外框不变。 */
  :global(.dialog.share-settings-dialog) { padding: 0; }
  .ss-head {
    flex: none;
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 10px;
    padding: 15px 46px 12px 18px;
    border-bottom: 1px solid var(--line-soft);
  }
  .ss-head-main { min-width: 0; }
  .ss-head h3 { margin: 0; font-size: var(--fs-md); font-weight: var(--fw-semibold); letter-spacing: var(--ls-tight); }
  .ss-sub { display: flex; align-items: baseline; gap: 7px; margin-top: 3px; min-width: 0; color: var(--muted); font-size: var(--fs-caption); }
  .ss-name { flex: none; max-width: 46%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-weight: var(--fw-medium); color: var(--fg); }
  .ss-path { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-family: var(--font-mono); font-size: var(--fs-micro); color: var(--dim); }
  .ss-live {
    flex: none;
    display: inline-flex;
    align-items: center;
    gap: 5px;
    margin-top: 1px;
    padding: 2px 8px;
    border-radius: var(--radius-pill);
    background: var(--ok-soft);
    color: var(--ok-deep);
    font-size: var(--fs-micro);
    font-weight: var(--fw-medium);
    line-height: var(--lh-title);
    white-space: nowrap;
  }
  .ss-live i { width: 6px; height: 6px; border-radius: 50%; background: var(--ok); }
  .ss-live.off { background: var(--surface-3); color: var(--muted); }
  .ss-live.off i { background: var(--dot-idle); }

  /* 中间区域本身不滚动：所有设备模式整页撑开显示；仅指定设备时只有设备列表滚动。 */
  .ss-body {
    flex: 1 1 auto;
    min-height: 0;
    overflow: hidden;
    display: flex;
    flex-direction: column;
    padding: 12px 18px 14px;
  }
  .ss-body > :not(.ss-list-scoped) { flex: none; }
  .ss-paused {
    display: flex;
    align-items: flex-start;
    gap: 6px;
    margin-bottom: 10px;
    padding: 6px 9px;
    border: 1px solid var(--accent-line);
    border-radius: var(--radius-action);
    background: var(--accent-soft);
    color: var(--accent-deep);
    font-size: var(--fs-caption);
    line-height: var(--lh-body);
  }
  .ss-paused :global(.ic) { flex: none; width: 13px; height: 13px; margin-top: 2px; }

  .ss-label { display: flex; align-items: center; justify-content: space-between; gap: 8px; margin-bottom: 6px; color: var(--dim); font-size: var(--fs-caption); font-weight: var(--fw-semibold); }
  .ss-label-hint { color: var(--dim); font-size: var(--fs-micro); font-weight: var(--fw-regular); }

  .ss-seg { display: flex; gap: 3px; padding: 3px; border-radius: var(--radius-action); background: var(--surface-2); }
  .ss-seg-opt { position: relative; flex: 1; min-width: 0; }
  .ss-seg-opt input { position: absolute; width: 0; height: 0; opacity: 0; }
  .ss-seg-opt span { display: flex; align-items: center; justify-content: center; height: 32px; padding: 0; border-radius: var(--radius-control); color: var(--muted); font-size: var(--fs-caption); font-weight: var(--fw-medium); text-align: center; white-space: nowrap; cursor: pointer; }
  .ss-seg-opt:hover span { color: var(--fg); }
  .ss-seg-opt input:checked + span { background: var(--surface); color: var(--fg); font-weight: var(--fw-semibold); box-shadow: var(--shadow-control); }
  .ss-seg-opt input:focus-visible + span { outline: 2px solid var(--accent); outline-offset: 1px; }
  .ss-scope-desc { margin: 6px 2px 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--muted); font-size: var(--fs-caption); line-height: var(--lh-body); }

  .ss-list { display: flex; flex-direction: column; gap: 1px; margin-top: 10px; padding: 4px; border-radius: var(--radius-tile); background: var(--surface-2); }
  .ss-list-all { flex: none; }
  .ss-list-scoped {
    flex: 1 1 auto;
    min-height: 0;
    overflow-y: auto;
    overscroll-behavior: contain;
    scrollbar-width: thin;
  }
  .ss-device { display: flex; align-items: center; gap: 8px; padding: 8px; border-radius: var(--radius-icon); }
  .ss-device:hover { background: var(--surface); }
  .ss-device.off .ss-ico, .ss-device.off .ss-meta { opacity: 0.45; }
  .ss-device.off:hover { background: transparent; }

  .ss-check { position: relative; flex: none; display: inline-flex; cursor: pointer; }
  .ss-check input { position: absolute; width: 0; height: 0; opacity: 0; }
  .ss-box { display: grid; place-items: center; width: 16px; height: 16px; border: 1.5px solid var(--hairline); border-radius: var(--radius-check); background: var(--surface); color: transparent; transition: background 0.12s ease, border-color 0.12s ease; }
  .ss-box :global(.ic) { width: 11px; height: 11px; }
  .ss-check input:checked + .ss-box { border-color: var(--accent); background: var(--accent); color: var(--surface); }
  .ss-check input:focus-visible + .ss-box { outline: 2px solid var(--accent); outline-offset: 2px; }

  .ss-ico { flex: none; display: grid; place-items: center; color: var(--muted); }
  .ss-ico :global(.ic) { width: 16px; height: 16px; }
  .ss-meta { flex: 1; min-width: 0; display: flex; flex-direction: column; line-height: var(--lh-tight); }
  .ss-dev-name { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: var(--fs-sm); font-weight: var(--fw-medium); }
  .ss-dev-desc { margin-top: 2px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--muted); font-size: var(--fs-micro); line-height: var(--lh-compact); }
  .ss-dev-status { display: inline-flex; align-items: center; gap: 4px; margin-top: 1px; color: var(--dim); font-size: var(--fs-micro); white-space: nowrap; }
  .ss-dev-status i { width: 5px; height: 5px; border-radius: 50%; background: var(--dot-idle); }
  .ss-dev-status.online { color: var(--ok-deep); }
  .ss-dev-status.online i { background: var(--ok); }

  .ss-chips { flex: none; display: flex; align-items: center; gap: 5px; }
  .ss-chip {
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
  .ss-chip::before { content: ""; position: absolute; top: -1px; right: 0; bottom: -1px; left: 0; }
  .ss-chip:hover:not(:disabled) { border-color: var(--hairline); color: var(--fg); }
  .ss-chip:focus-visible { outline: 2px solid var(--accent); outline-offset: 1px; }
  .ss-chip:disabled { opacity: 0.38; cursor: not-allowed; }
  .ss-tick { width: 7px; height: 4px; border-left: 1.5px solid currentColor; border-bottom: 1.5px solid currentColor; transform: rotate(-45deg) translateY(-1px); opacity: 0; transition: opacity 0.12s ease; }
  .ss-chip.on .ss-tick { opacity: 1; }
  .ss-chip.write.on { border-color: var(--accent-line); background: var(--accent-soft); color: var(--accent-deep); }
  .ss-chip.hid.on { border-color: var(--warn-line); background: var(--warn-soft); color: var(--warn-deep); }

  .ss-empty { padding: 14px 8px; color: var(--muted); font-size: var(--fs-caption); text-align: center; }
  .ss-summary { display: flex; align-items: center; justify-content: space-between; gap: 8px; padding: 7px 3px 0; color: var(--muted); font-size: var(--fs-micro); }
  .ss-summary .warn { color: var(--warn-deep); font-weight: var(--fw-medium); }
  .ss-legend { color: var(--dim); white-space: nowrap; }

  .ss-risk { display: flex; align-items: flex-start; gap: 8px; margin-top: 10px; padding: 8px 10px; border: 1px solid var(--warn-line); border-radius: var(--radius-action); background: var(--warn-soft); color: var(--warn-deep); }
  .ss-risk-ico { flex: none; display: grid; place-items: center; width: 16px; height: 16px; margin-top: 1px; border-radius: 50%; background: var(--warn); color: var(--surface); font-size: var(--fs-badge); font-weight: var(--fw-bold); }
  .ss-risk-title { font-size: var(--fs-caption); font-weight: var(--fw-semibold); line-height: var(--lh-compact); }
  .ss-risk-desc { margin-top: 1px; font-size: var(--fs-micro); line-height: var(--lh-body); opacity: 0.9; }

  .ss-foot { flex: none; display: flex; align-items: center; justify-content: flex-end; gap: 12px; padding: 11px 18px; border-top: 1px solid var(--line-soft); background: var(--surface-2); }
  .ss-done { flex: none; min-width: 68px; height: 32px; }

  .ss-missing { padding: 20px; }
  .ss-missing h3 { margin: 0 0 6px; font-size: var(--fs-md); }
</style>
