<script lang="ts">
  import Icon from './Icon.svelte';
  import { t } from '$lib/i18n.svelte';
  import type { PendingGroup } from '$lib/types';

  /**
   * 待确认的群邀请卡（桌面 / 移动共用）。
   *
   * 会话列表与聊天详情顶部都渲染同一张卡：群名是主标题，邀请人和群人数放在副标题，
   * 等待中的消息单独成胶囊。长度一律单行省略，不折成两行。
   */
  let {
    invite,
    onJoin,
    onDismiss,
  }: {
    invite: PendingGroup;
    onJoin: () => void;
    onDismiss: () => void;
  } = $props();

  const name = $derived((invite.name || '').trim() || t('未命名群聊'));
  const from = $derived((invite.fromName || '').trim() || t('未知设备'));
  /** 后端 `members` 不含本机，所以这里展示整个群的设备数时要把本机算上。 */
  const memberTotal = $derived(invite.members.length + 1);
  const meta = $derived(t('来自 {from} · 共 {n} 台设备', { from, n: memberTotal }));
  const waiting = $derived(
    invite.buffered > 0 ? t('已有 {n} 条消息在等你', { n: invite.buffered }) : ''
  );
</script>

<div class="g-invite-card">
  <span class="gi-av" aria-hidden="true"><Icon name="group" /></span>
  <span class="gi-main">
    <span class="gi-title-row">
      <span class="gi-title" title={name}>{name}</span>
      <span class="gi-tag">{t('邀请')}</span>
    </span>
    <span class="gi-meta" title={meta}>{meta}</span>
    {#if waiting}
      <span class="gi-wait">
        <Icon name="chat" />
        <span class="gi-wait-text">{waiting}</span>
      </span>
    {/if}
  </span>
  <span class="gi-acts">
    <button class="gi-btn gi-btn-ghost" type="button" onclick={onDismiss}>{t('拒绝')}</button>
    <button class="gi-btn gi-btn-primary" type="button" onclick={onJoin}>{t('加入')}</button>
  </span>
</div>

<style>
  .g-invite-card {
    --gi-u: var(--u, 1px);
    display: flex;
    align-items: center;
    gap: calc(10 * var(--gi-u));
    min-width: 0;
    padding: calc(12 * var(--gi-u));
    border: 1px solid rgba(23, 121, 225, 0.26);
    border-left: 3px solid var(--accent);
    border-radius: var(--radius-card, 15px);
    background-color: var(--surface);
    background-image: linear-gradient(var(--accent-soft), var(--accent-soft));
    box-shadow: 0 calc(2 * var(--gi-u)) calc(9 * var(--gi-u)) calc(-5 * var(--gi-u)) rgba(14, 18, 23, 0.14);
  }

  .gi-av {
    flex: none;
    width: calc(40 * var(--gi-u));
    height: calc(40 * var(--gi-u));
    border-radius: calc(12 * var(--gi-u));
    display: grid;
    place-items: center;
    background: var(--surface);
    color: var(--accent-deep);
    box-shadow: inset 0 0 0 1px rgba(23, 121, 225, 0.14);
  }
  .gi-av :global(.ic) {
    width: calc(20 * var(--gi-u));
    height: calc(20 * var(--gi-u));
  }

  .gi-main {
    flex: 1;
    min-width: 0;
    display: grid;
    gap: calc(2 * var(--gi-u));
  }
  .gi-title-row {
    display: flex;
    align-items: center;
    gap: calc(6 * var(--gi-u));
    min-width: 0;
  }
  .gi-title {
    flex: 0 1 auto;
    min-width: 0;
    font-family: var(--font-display);
    font-size: var(--fs-title);
    line-height: var(--lh-title);
    font-weight: var(--fw-semibold);
    letter-spacing: var(--ls-tight);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .gi-tag {
    flex: none;
    display: inline-flex;
    align-items: center;
    height: calc(19 * var(--gi-u));
    padding: 0 calc(6 * var(--gi-u));
    border: 1px solid rgba(23, 121, 225, 0.22);
    border-radius: var(--radius-pill, 999px);
    background: var(--surface);
    color: var(--accent-deep);
    font-family: var(--font-body);
    font-size: var(--fs-micro);
    font-weight: var(--fw-semibold);
    line-height: 1;
    white-space: nowrap;
  }
  .gi-meta {
    min-width: 0;
    color: var(--muted);
    font-family: var(--font-body);
    font-variant-numeric: tabular-nums;
    font-size: var(--fs-caption);
    line-height: var(--lh-title);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .gi-wait {
    justify-self: start;
    max-width: 100%;
    display: inline-flex;
    align-items: center;
    gap: calc(4 * var(--gi-u));
    height: calc(20 * var(--gi-u));
    padding: 0 calc(7 * var(--gi-u));
    border: 1px solid rgba(23, 121, 225, 0.16);
    border-radius: var(--radius-pill, 999px);
    background: var(--surface);
    color: var(--accent-deep);
    font-family: var(--font-body);
    font-size: var(--fs-micro);
    font-weight: var(--fw-semibold);
    line-height: 1;
    white-space: nowrap;
  }
  .gi-wait :global(.ic) {
    flex: none;
    width: calc(11 * var(--gi-u));
    height: calc(11 * var(--gi-u));
  }
  .gi-wait-text {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .gi-acts {
    flex: none;
    display: inline-flex;
    align-items: center;
    gap: calc(4 * var(--gi-u));
  }
  .gi-btn {
    position: relative;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    height: calc(30 * var(--gi-u));
    padding: 0 calc(9 * var(--gi-u));
    border: 1px solid transparent;
    border-radius: calc(8 * var(--gi-u));
    font-family: var(--font-body);
    font-size: var(--fs-caption);
    font-weight: var(--fw-semibold);
    line-height: 1;
    white-space: nowrap;
    cursor: pointer;
    transition: background 0.15s ease, color 0.15s ease;
  }
  .gi-btn::before {
    content: "";
    position: absolute;
    left: 0;
    right: 0;
    top: calc(-7 * var(--gi-u));
    bottom: calc(-7 * var(--gi-u));
  }
  .gi-btn:active {
    transform: translateY(0.5px);
  }
  .gi-btn:focus-visible {
    outline: 2px solid var(--accent-deep);
    outline-offset: 1px;
  }
  .gi-btn-ghost {
    background: transparent;
    color: var(--muted);
  }
  .gi-btn-primary {
    background: var(--accent);
    color: var(--surface);
  }
  @media (hover: hover) {
    .gi-btn-ghost:hover {
      background: var(--fg-soft);
      color: var(--fg);
    }
    .gi-btn-primary:hover {
      background: var(--accent-deep);
    }
  }
</style>
