<script lang="ts">
  import * as chat from '$lib/stores/chat.svelte';
  import type { ChatItem } from '$lib/stores/chat.svelte';
  import { convoAvatarTone, convoStatusChip, isLocalSendConvo, isOfflineConvo } from '$lib/convoStatus';
  import Icon from '$lib/components/Icon.svelte';
  import SectionSearchButton from '$lib/components/SectionSearchButton.svelte';
  import SectionSearchRow from '$lib/components/SectionSearchRow.svelte';
  import ChatSearchPanel from '$lib/components/ChatSearchPanel.svelte';
  import EmptyState from '$lib/components/EmptyState.svelte';
  import GroupInviteCard from '$lib/components/GroupInviteCard.svelte';
  import ClipboardSyncButton from '$lib/components/ClipboardSyncButton.svelte';
  import { t } from '$lib/i18n.svelte';
  import { roving } from '$lib/roving';
  import { LIST_PAGE_SIZE, focusAfterMore } from '$lib/listPage';
  import { createSectionSearch } from '$lib/sectionSearch.svelte';

  let {
    onConvoCtx,
  }: {
    /** 会话行右键（或键盘菜单键）：把坐标和会话键交给 App 的会话菜单。 */
    onConvoCtx: (x: number, y: number, key: string) => void;
  } = $props();

  const rows = $derived(chat.convoRows());
  const invites = $derived(chat.pendingGroups());
  let limit = $state(LIST_PAGE_SIZE);
  const shownRows = $derived(rows.slice(0, limit));
  const remainingRows = $derived(Math.max(0, rows.length - limit));

  // 行内全局搜索：图标始终随「最近会话」出现（rows 非空即可，不套用 ≥4 阈值）。
  // 搜索行是共用覆盖层（`SectionSearchRow`），输入由它承担；结果区嵌入 `ChatSearchPanel`。
  let panel: ReturnType<typeof ChatSearchPanel> | null = $state(null);
  const search = createSectionSearch({
    count: () => rows.length,
    min: 1,
    onEnter: () => panel?.submitFirst(),
  });
  const searching = $derived(search.query.trim() !== '');

  /** Ctrl+F / Ctrl+K 由 App 协调：切回会话页签后调用这里展开并聚焦行内搜索行。 */
  export function openSearch(): Promise<void> {
    return search.openSearch();
  }

  function pickGlobalResult(item: ChatItem, key: string): void {
    search.reset();
    if (chat.activeThread()?.key !== key) chat.openConversation(key);
    chat.requestChatJump(key, item.id);
  }

  function openGlobalConvo(key: string): void {
    search.reset();
    if (chat.activeThread()?.key !== key) chat.openConversation(key);
  }

  async function showMore(e: MouseEvent) {
    const button = e.currentTarget as HTMLButtonElement;
    const scope = button.closest('.ua-list');
    const hadFocus = document.activeElement === button;
    const start = shownRows.length;
    limit = Math.min(rows.length, limit + LIST_PAGE_SIZE);
    if (!hadFocus) return;
    await focusAfterMore(scope, '.ua-convo', start);
  }

  async function join(id: string): Promise<void> {
    try {
      await chat.joinGroup(id);
    } catch (e) {
      document.dispatchEvent(new CustomEvent('od:toast', {
        detail: t('加入群聊失败：{error}', { error: e instanceof Error ? e.message : String(e) }),
      }));
    }
  }

  async function dismiss(id: string): Promise<void> {
    try {
      await chat.dismissGroup(id);
    } catch (e) {
      document.dispatchEvent(new CustomEvent('od:toast', {
        detail: t('拒绝群邀请失败：{error}', { error: e instanceof Error ? e.message : String(e) }),
      }));
    }
  }
</script>

<div class="ua-page" class:is-convo-search={searching}>
  {#if invites.length && !searching}
    <section class="ua-section">
      <header class="ua-section-head">
        <span>{t('群邀请')}</span>
        <span class="num">{t('{n} 个', { n: invites.length })}</span>
      </header>
      <div class="ua-invite-list">
        {#each invites as invite (invite.id)}
          <GroupInviteCard
            {invite}
            onDismiss={() => void dismiss(invite.id)}
            onJoin={() => void join(invite.id)}
          />
        {/each}
      </div>
    </section>
  {/if}

  {#if rows.length}
    <section class="ua-section">
      <header class="ua-section-head ua-convos-head">
        <span class="ua-title-group">
          <span class="ua-title-text">{t('最近会话')}</span>
          <SectionSearchButton
            {search}
            label={t('搜索会话或聊天记录')}
            controls="convoSearchRow"
            keyshortcuts="Control+F Control+K"
          />
        </span>
        <span class="num">{t('{n} 个会话', { n: rows.length })}</span>
        <SectionSearchRow
          {search}
          id="convoSearchRow"
          placeholder={t('搜索会话或聊天记录')}
          label={t('搜索会话或聊天记录')}
        />
      </header>

      {#if search.open}
        <div class="ua-convo-search-results" id="convoSearchResults" hidden={!searching}>
          <ChatSearchPanel
            convoKey={null}
            bind:query={search.query}
            bind:this={panel}
            onPick={pickGlobalResult}
            onOpenConvo={openGlobalConvo}
            embedded
          />
        </div>
      {/if}

      {#if !searching}
      <div class="ua-card ua-list" use:roving={{ mode: 'list' }}>
        {#each shownRows as row (row.key)}
          {@const chip = convoStatusChip(row)}
          {@const localSend = isLocalSendConvo(row)}
          {@const offline = isOfflineConvo(row)}
          {@const avatarTone = convoAvatarTone(row)}
          <div
            class="ua-convo"
            class:is-offline={offline}
            role="button"
            tabindex="-1"
            data-roving-row
            onclick={() => chat.openConversation(row.key)}
            onkeydown={(e) => {
              if (e.target !== e.currentTarget) return;
              if (e.key !== 'Enter' && e.key !== ' ') return;
              e.preventDefault();
              e.stopPropagation();
              chat.openConversation(row.key);
            }}
            oncontextmenu={(e) => {
              e.preventDefault();
              e.stopPropagation();
              onConvoCtx(e.clientX, e.clientY, row.key);
            }}
          >
            {#if row.mode === 'broadcast'}
              <span class="ua-avatar bc"><Icon name="bc" /></span>
            {:else if row.mode === 'group'}
              <span class="ua-avatar group"><Icon name="group" /></span>
            {:else}
              <span class="ua-avatar tone-{avatarTone ?? 'offline'}">
                {row.initial}
              </span>
            {/if}

            <span class="ua-rowmain">
              <span class="ua-convo-top">
                <span class="ua-rowtitle" title={offline ? `${row.label} · ${t('离线')}` : row.label}>{row.label}</span>
                {#if offline}<span class="sr-only">{t('离线')}</span>{/if}
                {#if row.mode === 'direct'}
                  <ClipboardSyncButton
                    peerId={row.key.slice(4)}
                    onToast={(msg) => {
                      document.dispatchEvent(new CustomEvent('od:toast', { detail: msg }));
                    }}
                  />
                {/if}
              </span>
              <span class="ua-convo-sub">
                <span class="ua-rowsub" class:is-draft={row.draft}>{row.sub}</span>
                {#if localSend}
                  <span class="ls-badge" title="LocalSend">LS</span>
                {/if}
                {#if chip}
                  <span class="ua-chip {chip.tone}">
                    <span class="ua-dot {chip.dot} {chip.solid ? 'solid' : ''}" aria-hidden="true"></span>{chip.label}
                  </span>
                {/if}
              </span>
            </span>

            <span class="ua-convo-side">
              <span class="ua-time num">{row.time}</span>
              {#if row.unread > 0}
                <span class="ua-unread num">{row.unread > 99 ? '99+' : row.unread}</span>
              {/if}
            </span>
          </div>
        {/each}
        {#if remainingRows > 0}
          <div class="list-more">
            <button class="btn btn-ghost btn-sm tree-more-btn" type="button" tabindex="-1" data-roving-row onclick={(e) => void showMore(e)}>
              {t('显示更多（还有 {n} 项）', { n: remainingRows })}
            </button>
          </div>
        {/if}
      </div>
      {/if}
    </section>
  {:else if !invites.length}
    <EmptyState icon="chat" title={t('还没有会话')} sub={t('点右上「＋」选一台设备开始。')} />
  {/if}
</div>