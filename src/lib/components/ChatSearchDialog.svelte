<script lang="ts">
  import ModalDialog from './ModalDialog.svelte';
  import ChatSearchPanel from './ChatSearchPanel.svelte';
  import * as chat from '$lib/stores/chat.svelte';
  import type { ChatItem } from '$lib/stores/chat.svelte';
  import { t } from '$lib/i18n.svelte';

  let {
    convoKey,
    onClose,
    onPick,
  }: {
    /** 当前会话键（跨会话全局搜索在会话页行内展开，不再走弹窗）。 */
    convoKey: string;
    onClose: () => void;
    onPick: (item: ChatItem, convoKey: string) => void;
  } = $props();

  const thread = $derived(chat.threadOf(convoKey));
</script>

<ModalDialog
  id="chatSearchDialog"
  overlayClass="dialog-fixed-overlay"
  dialogClass="chat-search-dialog dialog-wide dialog-fixed"
  labelledBy="chatSearchTitle"
  initialFocus="#chatSearchInput"
  {onClose}
>
  <header class="csd-head">
    <h3 id="chatSearchTitle">{t('查找聊天记录')}</h3>
    <p class="csd-sub" title={thread?.title ?? ''}>
      {thread?.title ?? t('会话已不存在')}
    </p>
  </header>
  <ChatSearchPanel {convoKey} {onPick} />
</ModalDialog>

<style>
  :global(.dialog.chat-search-dialog) {
    padding: 18px;
    gap: 12px;
  }
  .csd-head {
    flex: none;
    display: flex;
    flex-direction: column;
    gap: 3px;
    min-width: 0;
    padding-right: 34px;
  }
  .csd-head h3 {
    margin: 0;
    font-family: var(--font-display);
    font-size: var(--fs-heading);
    font-weight: var(--fw-semibold);
    letter-spacing: var(--ls-tight);
  }
  .csd-sub {
    margin: 0;
    color: var(--muted);
    font-size: var(--fs-caption);
    line-height: var(--lh-title);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
</style>
