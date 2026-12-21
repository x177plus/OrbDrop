<script lang="ts">
  import * as chat from '$lib/stores/chat.svelte';
  import { convoAvatarTone, convoStatusChip, isLocalSendConvo, isOfflineConvo } from '$lib/convoStatus';
  import Icon from '$lib/components/Icon.svelte';
  import EmptyState from '$lib/components/EmptyState.svelte';
  import { t } from '$lib/i18n.svelte';
  import { matchesSearch } from '$lib/search';
  import { roving } from '$lib/roving';

  const rows = $derived(chat.convoRows());
  const invites = $derived(chat.pendingGroups());
  /** 最近会话的本地筛选：只筛显示（名称 + 最后一条预览），不碰会话数据。 */
  let query = $state('');
  const visibleRows = $derived.by(() => {
    const q = query.trim().toLowerCase();
    if (!q) return rows;
    return rows.filter((row) => matchesSearch(`${row.label} ${row.sub}`, q));
  });
  const countLabel = $derived(
    query.trim()
      ? t('匹配 {matched} / {total}', { matched: visibleRows.length, total: rows.length })
      : t('{n} 个会话', { n: rows.length })
  );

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

<div class="ua-page">
  {#if invites.length}
    <section class="ua-section">
      <header class="ua-section-head">
        <span>{t('群邀请')}</span>
        <span class="num">{t('{n} 个', { n: invites.length })}</span>
      </header>
      <div class="ua-card ua-invite-card">
        {#each invites as invite (invite.id)}
          {@const extra = invite.buffered > 0 ? t(' · 已有 {n} 条消息在等你', { n: invite.buffered }) : ''}
          <div class="ua-invite">
            <span class="ua-avatar group"><Icon name="group" /></span>
            <span class="ua-rowmain">
              <span class="ua-rowtitle">{invite.name}</span>
              <span class="ua-rowsub">{t('来自 {from} · {n} 台设备{extra}', { from: invite.fromName, n: invite.members.length, extra })}</span>
            </span>
            <span class="ua-invite-acts">
              <button class="ua-btn ua-btn-ghost ua-btn-sm" type="button" onclick={() => void dismiss(invite.id)}>
                {t('拒绝')}
              </button>
              <button class="ua-btn ua-btn-primary ua-btn-sm" type="button" onclick={() => void join(invite.id)}>
                {t('加入')}
              </button>
            </span>
          </div>
        {/each}
      </div>
    </section>
  {/if}

  <section class="ua-section">
    <header class="ua-section-head">
      <span>{t('最近会话')}</span>
      <span class="ua-head-actions">
        {#if rows.length > 0}
          <input
            class="dev-search ua-convo-search"
            type="search"
            bind:value={query}
            placeholder={t('搜索会话')}
            aria-label={t('搜索会话')}
            autocomplete="off"
            spellcheck="false"
          />
        {/if}
        <span class="num">{countLabel}</span>
      </span>
    </header>

    {#if rows.length && visibleRows.length}
      <div class="ua-card ua-list" use:roving={{ mode: 'list' }}>
        {#each visibleRows as row (row.key)}
          {@const chip = convoStatusChip(row)}
          {@const localSend = isLocalSendConvo(row)}
          {@const offline = isOfflineConvo(row)}
          {@const avatarTone = convoAvatarTone(row)}
          <button class="ua-convo" class:is-offline={offline} type="button" tabindex="-1" data-roving-row onclick={() => chat.openConversation(row.key)}>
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
          </button>
        {/each}
      </div>
    {:else if rows.length && !visibleRows.length}
      <EmptyState icon="chat" title={t('没有匹配「{query}」的会话', { query: query.trim() })}>
        {#snippet children()}
          <button class="ua-btn ua-btn-secondary ua-btn-sm" type="button" onclick={() => (query = '')}>
            {t('清除搜索')}
          </button>
        {/snippet}
      </EmptyState>
    {:else if !invites.length}
      <EmptyState icon="chat" title={t('还没有会话')} sub={t('点右上「＋」选一台设备开始。')} />
    {/if}
  </section>
</div>