<script lang="ts">
  import Icon from '$lib/components/Icon.svelte';
  import { t } from '$lib/i18n.svelte';
  import { deviceById, deviceShortName } from '$lib/stores/devices.svelte';
  import {
    clipboardSyncRequestId,
    clipboardSyncState,
    disableClipboardSync,
    requestClipboardSync,
    cancelClipboardSync,
    acceptClipboardSyncRequest,
  } from '$lib/stores/clipboardSync.svelte';

  let {
    peerId,
    mobile = false,
    onToast,
  }: {
    peerId: string;
    mobile?: boolean;
    onToast?: (msg: string) => void;
  } = $props();

  const dev = $derived(deviceById(peerId));
  const visible = $derived(!!dev && dev.paired && dev.connected && dev.transport !== 'localsend');
  const syncState = $derived(clipboardSyncState(peerId));
  const name = $derived(dev ? deviceShortName(dev) : peerId);
  let busy = $state(false);
  let confirmOff = $state(false);
  let confirmTimer: ReturnType<typeof setTimeout> | null = null;

  const label = $derived.by(() => {
    switch (syncState) {
      case 'on':
        return confirmOff
          ? t('再次点击：关闭与「{name}」的剪贴板同步', { name })
          : t('剪贴板同步已开启：仅同步文本和图片（点击关闭）');
      case 'requesting':
        return t('等待「{name}」同意剪贴板同步（点击取消）', { name });
      case 'incoming':
        return t('「{name}」申请剪贴板同步（点击接受）', { name });
      default:
        return t('申请与「{name}」同步剪贴板（仅文本和图片）', { name });
    }
  });

  async function act(e: MouseEvent): Promise<void> {
    e.preventDefault();
    e.stopPropagation();
    if (!visible || busy) return;
    busy = true;
    try {
      if (syncState === 'off') {
        await requestClipboardSync(peerId);
        onToast?.(t('已把剪贴板同步申请发给「{name}」', { name }));
      } else if (syncState === 'requesting') {
        await cancelClipboardSync(peerId);
        confirmOff = false;
        onToast?.(t('已取消对「{name}」的剪贴板同步申请', { name }));
      } else if (syncState === 'incoming') {
        const requestId = clipboardSyncRequestId(peerId);
        if (requestId) {
          const peerName = await acceptClipboardSyncRequest(requestId);
          onToast?.(t('已同意「{name}」的剪贴板同步', { name: peerName || name }));
        }
      } else {
        if (!confirmOff) {
          confirmOff = true;
          if (confirmTimer) clearTimeout(confirmTimer);
          confirmTimer = setTimeout(() => {
            confirmOff = false;
          }, 2500);
          return;
        }
        if (confirmTimer) clearTimeout(confirmTimer);
        confirmTimer = null;
        confirmOff = false;
        await disableClipboardSync(peerId);
        onToast?.(t('已关闭与「{name}」的剪贴板同步', { name }));
      }
    } catch (err) {
      onToast?.(t('剪贴板同步操作失败：{error}', { error: err instanceof Error ? err.message : String(err) }));
    } finally {
      busy = false;
    }
  }
</script>

{#if visible}
  <button
    class={mobile ? 'clip-sync-btn mobile' : 'clip-sync-btn'}
    class:is-on={syncState === 'on'}
    class:is-requesting={syncState === 'requesting'}
    class:is-incoming={syncState === 'incoming'}
    class:is-confirm={confirmOff}
    type="button"
    aria-label={label}
    title={label}
    data-state={syncState}
    onpointerdown={(e) => e.stopPropagation()}
    onclick={(e) => void act(e)}
  >
    <Icon name="clipboard" />
  </button>
{/if}
