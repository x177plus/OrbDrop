<script lang="ts">
  import { getDevices, deviceShortName } from '$lib/stores/devices.svelte';
  import {
    clipboardSyncState,
    clipboardSyncRequestId,
    requestClipboardSync,
    cancelClipboardSync,
    disableClipboardSync,
    acceptClipboardSyncRequest,
    rejectClipboardSyncRequest,
  } from '$lib/stores/clipboardSync.svelte';
  import { t } from '$lib/i18n.svelte';
  import type { PeerDevice } from '$lib/types';

  let { onToast }: { onToast: (msg: string) => void } = $props();

  const rows = $derived(
    getDevices().filter((d) => d.transport !== 'localsend' && d.paired && d.connected),
  );
  let busy = $state<string | null>(null);

  function stateLabel(d: PeerDevice): string {
    const s = clipboardSyncState(d.id);
    switch (s) {
      case 'on':
        return t('已开启：仅同步文本和图片');
      case 'requesting':
        return t('等待对方同意…');
      case 'incoming':
        return t('对方正在申请');
      default:
        return t('未开启');
    }
  }

  async function run(d: PeerDevice, action: 'request' | 'cancel' | 'disable' | 'accept' | 'reject'): Promise<void> {
    if (busy) return;
    busy = d.id;
    const name = deviceShortName(d);
    try {
      if (action === 'request') {
        await requestClipboardSync(d.id);
        onToast(t('已把剪贴板同步申请发给「{name}」', { name }));
      } else if (action === 'cancel') {
        await cancelClipboardSync(d.id);
        onToast(t('已取消对「{name}」的剪贴板同步申请', { name }));
      } else if (action === 'disable') {
        await disableClipboardSync(d.id);
        onToast(t('已关闭与「{name}」的剪贴板同步', { name }));
      } else {
        const requestId = clipboardSyncRequestId(d.id);
        if (!requestId) return;
        if (action === 'accept') {
          const peerName = await acceptClipboardSyncRequest(requestId);
          onToast(t('已同意「{name}」的剪贴板同步', { name: peerName || name }));
        } else {
          await rejectClipboardSyncRequest(requestId);
          onToast(t('已拒绝「{name}」的剪贴板同步申请', { name }));
        }
      }
    } catch (e) {
      onToast(t('剪贴板同步操作失败：{error}', { error: e instanceof Error ? e.message : String(e) }));
    } finally {
      busy = null;
    }
  }
</script>

<div class="clip-manage-list">
  {#if rows.length === 0}
    <p class="clip-manage-empty">{t('当前没有长连接设备。')}</p>
  {:else}
    {#each rows as d (d.id)}
      {@const s = clipboardSyncState(d.id)}
      <div class="clip-manage-row">
        <div class="clip-manage-main">
          <div class="clip-manage-name">{deviceShortName(d)}</div>
          <div class="clip-manage-state">{stateLabel(d)}</div>
        </div>
        <div class="clip-manage-acts">
          {#if s === 'on'}
            <button class="btn btn-secondary btn-sm" type="button" disabled={busy === d.id} onclick={() => void run(d, 'disable')}>{t('关闭同步')}</button>
          {:else if s === 'requesting'}
            <button class="btn btn-secondary btn-sm" type="button" disabled={busy === d.id} onclick={() => void run(d, 'cancel')}>{t('取消申请')}</button>
          {:else if s === 'incoming'}
            <button class="btn btn-secondary btn-sm" type="button" disabled={busy === d.id} onclick={() => void run(d, 'reject')}>{t('拒绝')}</button>
            <button class="btn btn-primary btn-sm" type="button" disabled={busy === d.id} onclick={() => void run(d, 'accept')}>{t('接受')}</button>
          {:else}
            <button class="btn btn-primary btn-sm" type="button" disabled={busy === d.id} onclick={() => void run(d, 'request')}>{t('申请同步')}</button>
          {/if}
        </div>
      </div>
    {/each}
  {/if}
</div>
