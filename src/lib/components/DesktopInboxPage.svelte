<script lang="ts">
  import { onMount } from 'svelte';
  import Icon from '$lib/components/Icon.svelte';
  import * as chat from '$lib/stores/chat.svelte';
  import { getDevices } from '$lib/stores/devices.svelte';
  import { getSettings, loadSettings } from '$lib/stores/settings.svelte';
  import { fsList, openPath } from '$lib/api';
  import type { ChatFileMsg, FsEntry } from '$lib/types';
  import { t } from '$lib/i18n.svelte';

  let {
    refresh = 0,
    onToast,
    onAcceptInvite,
    onRejectInvite,
  }: {
    refresh?: number;
    onToast: (msg: string) => void;
    onAcceptInvite: (inviteId: string) => void;
    onRejectInvite: (inviteId: string) => void;
  } = $props();

  interface PendingRow {
    key: string;
    peerId: string;
    msg: ChatFileMsg;
  }

  interface TransferRow {
    id: string;
    name: string;
    isDir: boolean;
    dir: 'in' | 'out';
    who: string;
    pct: number;
    received: number;
    total: number;
    status: string;
  }

  const rows = $derived(chat.convoRows());
  const pending = $derived.by((): PendingRow[] => {
    const out: PendingRow[] = [];
    for (const row of rows) {
      if (row.mode !== 'direct') continue;
      for (const item of chat.itemsOf(row.key)) {
        if (item.kind === 'file' && item.inviteState === 'pending') {
          out.push({ key: row.key, peerId: item.peerId, msg: item });
        }
      }
    }
    return out;
  });

  const active = $derived.by((): TransferRow[] => {
    const out: TransferRow[] = [];
    for (const row of rows) {
      for (const item of chat.itemsOf(row.key)) {
        if (item.kind !== 'file') continue;
        const sending = !!item.sending;
        const receiving = item.inviteState === 'accepted';
        if (!sending && !receiving) continue;
        const targets = item.perTargets ?? [];
        out.push({
          id: item.id,
          name: item.name,
          isDir: item.isDir,
          dir: sending ? 'out' : 'in',
          who: sending && targets.length > 1
            ? t('{n} 台设备', { n: targets.length })
            : chat.deviceNameOf((sending ? targets[0]?.peerId : item.peerId) ?? ''),
          pct: Math.min(100, Math.max(0, Math.round(item.pct))),
          received: item.received,
          total: item.bytes,
          status: chat.fileStatusText(item, item.peerId),
        });
      }
    }
    return out;
  });

  let received = $state<FsEntry[]>([]);
  let receivedDir = $state('');
  let receivedLoading = $state(false);
  let receivedError = $state<string | null>(null);

  function fmtBytes(n: number): string {
    if (n >= 1024 * 1024 * 1024) return `${(n / 1024 / 1024 / 1024).toFixed(2)} GB`;
    if (n >= 1024 * 1024) return `${(n / 1024 / 1024).toFixed(1)} MB`;
    if (n >= 1024) return `${(n / 1024).toFixed(0)} KB`;
    return `${n} B`;
  }

  async function loadReceived(): Promise<void> {
    receivedLoading = true;
    receivedError = null;
    try {
      if (!getSettings()) await loadSettings();
      const dir = getSettings()?.downloadDir ?? '';
      receivedDir = dir;
      if (!dir) {
        received = [];
        return;
      }
      const listing = await fsList(dir);
      received = listing.entries
        .slice()
        .sort((a, b) => Number(b.isDir) - Number(a.isDir) || a.name.localeCompare(b.name))
        .slice(0, 12);
    } catch (e) {
      received = [];
      const err = e as { message?: string } | Error;
      receivedError = err instanceof Error ? err.message : (err?.message ?? t('读取失败'));
    } finally {
      receivedLoading = false;
    }
  }

  onMount(() => {
    void chat.refresh();
    void loadReceived();
  });

  $effect(() => {
    if (refresh > 0) void loadReceived();
  });

  async function openReceived(entry: FsEntry): Promise<void> {
    try {
      await openPath(entry.path);
    } catch (e) {
      onToast(e instanceof Error ? e.message : String(e));
    }
  }

  async function openReceivedDir(): Promise<void> {
    if (!receivedDir) return;
    try {
      await openPath(receivedDir);
    } catch (e) {
      onToast(e instanceof Error ? e.message : String(e));
    }
  }

  const deviceCount = $derived(getDevices().length);
</script>

<div class="ua-page ua-inbox">
  {#if pending.length}
    <section class="ua-section">
      <header class="ua-section-head">
        <span>{t('待接收')}</span>
        <span class="num">{t('{n} 个', { n: pending.length })}</span>
      </header>
      <div class="ua-card ua-list">
        {#each pending as item (item.msg.id)}
          <div class="ua-pending">
            <span class="ua-filetile download"><Icon name="download" /></span>
            <span class="ua-rowmain">
              <span class="ua-rowtitle">{item.msg.name}</span>
              <span class="ua-rowsub">{item.msg.size} · {t('来自 {name}', { name: chat.deviceNameOf(item.peerId) })}</span>
            </span>
            <span class="ua-invite-acts">
              <button class="ua-btn ua-btn-ghost ua-btn-sm" type="button" onclick={() => onRejectInvite(item.msg.inviteId)}>
                {t('拒绝')}
              </button>
              <button class="ua-btn ua-btn-primary ua-btn-sm" type="button" onclick={() => onAcceptInvite(item.msg.inviteId)}>
                {t('接收')}
              </button>
            </span>
          </div>
        {/each}
      </div>
    </section>
  {/if}

  {#if active.length}
    <section class="ua-section">
      <header class="ua-section-head">
        <span>{t('进行中')}</span>
        <span class="num">{t('{n} 个', { n: active.length })}</span>
      </header>
      <div class="ua-card ua-list">
        {#each active as item (item.id)}
          <div class="ua-transfer">
            <span class="ua-filetile"><Icon name={item.isDir ? 'folder' : 'file'} /></span>
            <span class="ua-rowmain">
              <span class="ua-transfer-top">
                <span class="ua-rowtitle">{item.name}</span>
                <span class="ua-time num">{item.pct}%</span>
              </span>
              <span class="ua-progress"><i style="width:{item.pct}%"></i></span>
              <span class="ua-rowsub">
                {item.dir === 'out' ? t('发送至 {name}', { name: item.who }) : t('接收自 {name}', { name: item.who })}
                <span class="ua-dim"> · {item.status}</span>
              </span>
            </span>
          </div>
        {/each}
      </div>
    </section>
  {/if}

  <section class="ua-section">
    <header class="ua-section-head">
      <span>{t('已接收文件')}</span>
      <span class="ua-head-actions">
        <span class="num">{t('{n} 个', { n: received.length })}</span>
      </span>
    </header>

    {#if receivedError}
      <div class="ua-empty">
        <Icon name="warning" />
        <p>{receivedError}</p>
        <p class="ua-empty-sub">{t('下载目录：{dir}', { dir: receivedDir || t('未设置') })}</p>
      </div>
    {:else if receivedLoading}
      <div class="ua-empty"><p>{t('正在读取下载目录…')}</p></div>
    {:else if received.length}
      <div class="ua-card ua-list">
        {#each received as entry (entry.path)}
          <button class="ua-received" type="button" onclick={() => void openReceived(entry)}>
            <span class="ua-filetile" class:folder={entry.isDir}>
              <Icon name={entry.isDir ? 'folder' : 'file'} />
            </span>
            <span class="ua-rowmain">
              <span class="ua-rowtitle">{entry.name}</span>
              <span class="ua-rowsub">{entry.isDir ? t('文件夹') : fmtBytes(entry.size)}</span>
            </span>
            {#if entry.isDir}
              <span class="ua-chev"><Icon name="chev" /></span>
            {:else}
              <span class="ua-iconbtn ua-inbox-more" aria-hidden="true"><Icon name="more" /></span>
            {/if}
          </button>
        {/each}
      </div>
    {:else}
      <div class="ua-empty">
        <Icon name="inbox" />
        <p>{t('还没有接收的文件')}</p>
        <p class="ua-empty-sub">{receivedDir ? t('下载目录：{dir}', { dir: receivedDir }) : t('到设置里选择一个下载目录。')}</p>
      </div>
    {/if}
    {#if receivedDir}
      <div class="ua-inbox-foot">
        <button class="ua-textbtn" type="button" onclick={() => void openReceivedDir()}>{t('打开目录')}</button>
      </div>
    {/if}
  </section>

  {#if !receivedDir && deviceCount > 0}
    <p class="ua-note">{t('收件目录由设置里的「下载目录」决定。')}</p>
  {/if}
</div>