<script lang="ts">
  import Sheet from '../components/Sheet.svelte';
  import ChatSearchPanel from '$lib/components/ChatSearchPanel.svelte';
  import * as chat from '$lib/stores/chat.svelte';
  import type { ChatItem } from '$lib/stores/chat.svelte';
  import * as store from '../store.svelte';
  import { t } from '$lib/i18n.svelte';

  let { convoKey, onClose }: { convoKey: string; onClose: () => void } = $props();

  const thread = $derived(chat.threadOf(convoKey));

  /** 点一条结果：本会话只发跳转；跨会话交给 hash 路由由 `MobileApp.sync` 统一打开。 */
  function pick(item: ChatItem, key: string): void {
    if (chat.activeThread()?.key !== key) store.navigateChat(key);
    chat.requestChatJump(key, item.id);
    onClose();
  }
</script>

<Sheet
  title={t('查找聊天记录')}
  desc={thread?.title ?? t('会话已不存在')}
  label={t('查找聊天记录')}
  tall
  sheetClass="cs-sheet"
  bodyClass="cs-sheet-body"
  {onClose}
>
  <ChatSearchPanel {convoKey} onPick={pick} />
</Sheet>

<style>
  :global(.sheet.cs-sheet) {
    height: 84%;
    max-height: 92%;
  }
  :global(.sheet-body.cs-sheet-body) {
    display: flex;
    flex-direction: column;
    gap: calc(12 * var(--u));
    overflow: hidden;
    align-content: stretch;
  }
</style>
