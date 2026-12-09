<script lang="ts">
  import * as chat from '$lib/stores/chat.svelte';
  import { deviceById } from '$lib/stores/devices.svelte';
  import Icon from '$lib/components/Icon.svelte';
  import { t } from '$lib/i18n.svelte';

  const rows = $derived(chat.convoRows());
  const invites = $derived(chat.pendingGroups());

  async function join(id: string): Promise<void> {
    try {
      await chat.joinGroup(id);
    } catch (e) {
      document.dispatchEvent(new CustomEvent('od:toast', {
        detail: t('加入群聊失败：{error}', { error: e instanceof Error ? e.message : String(e) }),
      }));
    }
  }

  /** 直接会话的头像沿用设计稿的四档软色；关系/链路不同的设备不画成同一种灰。 */
  function avatarTone(row: { key: string; mode: string; dot: string }): string {
    if (row.mode !== 'direct') return '';
    const device = deviceById(row.key.slice(4));
    if (device?.transport === 'localsend') return 'live';
    if (row.dot === 'live') return 'violet';
    if (row.dot === 'online') return 'group';
    if (row.dot === 'retrying' || row.dot === 'repair') return 'bc';
    return 'direct';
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
      <span class="num">{rows.length}</span>
    </header>

    {#if rows.length}
      <div class="ua-card ua-list">
        {#each rows as row (row.key)}
          <button class="ua-convo" type="button" onclick={() => chat.openConversation(row.key)}>
            {#if row.mode === 'broadcast'}
              <span class="ua-avatar bc"><Icon name="bc" /></span>
            {:else if row.mode === 'group'}
              <span class="ua-avatar group"><Icon name="group" /></span>
            {:else}
              <span class="ua-avatar {avatarTone(row)}">
                {row.initial}
              </span>
            {/if}

            <span class="ua-rowmain">
              <span class="ua-convo-top">
                <span class="ua-rowtitle">{row.label}</span>
                {#if row.mode === 'broadcast'}
                  <span class="ua-chip bc">{t('群发')}</span>
                {:else if row.mode === 'group'}
                  <span class="ua-chip group">{t('群聊')}</span>
                {:else if deviceById(row.key.slice(4))?.transport === 'localsend'}
                  <span class="ua-chip">LS</span>
                {/if}
                <span class="ua-dot {row.dot} {row.trusted ? 'solid' : 'hollow'}"></span>
                <span class="ua-time num">{row.time}</span>
              </span>
              <span class="ua-rowsub">{row.sub}</span>
            </span>

            {#if row.unread > 0}
              <span class="ua-unread num">{row.unread > 99 ? '99+' : row.unread}</span>
            {/if}
          </button>
        {/each}
      </div>
    {:else if !invites.length}
      <div class="ua-empty">
        <Icon name="chat" />
        <p>{t('还没有会话')}</p>
        <p class="ua-empty-sub">{t('点右上「＋」选一台设备开始。')}</p>
      </div>
    {/if}
  </section>
</div>