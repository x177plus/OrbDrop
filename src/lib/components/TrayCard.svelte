<script lang="ts">
  import { onMount } from 'svelte';
  import { invoke } from '@tauri-apps/api/core';
  import { listen } from '@tauri-apps/api/event';
  import type { TrayCardItem, TrayCardPayload } from '$lib/traySummary';

  let payload = $state<TrayCardPayload | null>(null);

  /** 后端已经清洗过；这里再挡一层 null/缺字段/超 3 条（mock 或异常事件也不至于崩）。 */
  function normalizeCardPayload(raw: unknown): TrayCardPayload | null {
    if (!raw || typeof raw !== 'object') return null;
    const data = raw as Partial<TrayCardPayload>;
    if (typeof data.title !== 'string' || !data.title.trim()) return null;
    const items = Array.isArray(data.items)
      ? data.items
          .filter(
            (item): item is TrayCardItem =>
              !!item &&
              typeof item === 'object' &&
              typeof (item as TrayCardItem).name === 'string' &&
              typeof (item as TrayCardItem).preview === 'string',
          )
          .slice(0, 3)
      : [];
    const more = typeof data.more === 'number' && data.more > 0 ? Math.floor(data.more) : undefined;
    const count = typeof data.count === 'number' && data.count > 0 ? Math.floor(data.count) : undefined;
    return {
      title: data.title,
      items,
      footer: typeof data.footer === 'string' ? data.footer : '',
      ...(count !== undefined ? { count } : {}),
      ...(more !== undefined ? { more } : {}),
      ...(typeof data.moreText === 'string' && data.moreText ? { moreText: data.moreText } : {}),
    };
  }

  function initialOf(item: TrayCardItem): string {
    if (item.kind === 'invite') return '✉';
    if (item.kind === 'notice') return '!';
    const chars = [...item.name.trim()];
    return (chars[0] ?? '?').toUpperCase();
  }

  function reportHover(hovered: boolean) {
    void invoke('tray_card_hover', { hovered }).catch(() => {});
  }

  function openCard(convoKey: string | null = null) {
    void invoke('tray_card_open', { convoKey }).catch((e) => console.warn('托盘卡片打开失败:', e));
  }

  onMount(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;
    const onKeydown = (ev: KeyboardEvent) => {
      if (ev.key !== 'Escape') return;
      ev.preventDefault();
      void invoke('tray_card_hide').catch(() => {});
    };
    window.addEventListener('keydown', onKeydown);
    void (async () => {
      try {
        const off = await listen<TrayCardPayload | null>('orb://tray_card', (ev) => {
          payload = normalizeCardPayload(ev.payload);
        });
        if (disposed) off();
        else unlisten = off;
      } catch (e) {
        console.warn('托盘卡片事件监听失败:', e);
      }
      try {
        payload = normalizeCardPayload(await invoke('tray_card_state'));
      } catch (e) {
        console.warn('读取托盘卡片载荷失败:', e);
      }
      // 页面就绪信号：后端首次创建窗口后用它判断加载是否成功（超时则回落原生 tooltip）。
      void invoke('tray_card_ready').catch(() => {});
    })();
    return () => {
      disposed = true;
      unlisten?.();
      window.removeEventListener('keydown', onKeydown);
    };
  });
</script>

<div
  class="tc-shell"
  role="presentation"
  onmouseenter={() => reportHover(true)}
  onmouseleave={() => reportHover(false)}
>
  {#if payload}
    <div
      class="tc-card"
      role="button"
      tabindex="0"
      aria-label={payload.title}
      onclick={(e) => {
        const target = e.target as HTMLElement | null;
        if (target?.closest('[data-card-item]')) return;
        openCard(null);
      }}
      onkeydown={(e) => {
        if (e.key !== 'Enter' && e.key !== ' ') return;
        e.preventDefault();
        openCard(null);
      }}
    >
      <header class="tc-head">
        <span class="tc-dot" aria-hidden="true"></span>
        <span class="tc-title">{payload.title}</span>
        {#if payload.count && payload.count > 0}
          <span class="tc-count">{payload.count > 999 ? '999+' : payload.count}</span>
        {/if}
      </header>
      {#if payload.items.length > 0}
        <div class="tc-list">
          {#each payload.items as item, index (index)}
            <button
              type="button"
              class="tc-item"
              data-card-item
              onclick={(e) => {
                e.stopPropagation();
                openCard(item.convoKey ?? null);
              }}
            >
              <span class={`tc-avatar is-${item.kind}`} aria-hidden="true">{initialOf(item)}</span>
              <span class="tc-main">
                <span class="tc-row1">
                  <span class="tc-name">{item.name}</span>
                  {#if item.badge}<span class="tc-badge">{item.badge}</span>{/if}
                </span>
                <span class="tc-preview">
                  {#if item.sender}<span class="tc-sender">{item.sender}</span>{/if}
                  <span class="tc-text">{item.preview}</span>
                </span>
              </span>
              <span class="tc-side">
                {#if item.time}<span class="tc-time">{item.time}</span>{/if}
                {#if item.unread && item.unread > 0}
                  <span class="tc-unread">{item.unread > 99 ? '99+' : item.unread}</span>
                {/if}
              </span>
            </button>
          {/each}
        </div>
      {/if}
      {#if payload.moreText || (payload.more ?? 0) > 0}
        <div class="tc-more">{payload.moreText ?? `+${payload.more}`}</div>
      {/if}
      {#if payload.footer}
        <footer class="tc-footer">{payload.footer}</footer>
      {/if}
    </div>
  {/if}
</div>

<style>
  /* 尺寸与 `src-tauri/src/tray_card.rs` 的 CARD_* 常量逐项对齐（逻辑 px）：
     shell 内边距 18 = CARD_SHADOW_PAD（完整容纳 0 4px 12px 阴影 + 1px 描边，避免边缘裁切），
     卡片宽 320 = CARD_WIDTH，header 44 / row 64 / more 26 / footer 32。 */
  .tc-shell {
    box-sizing: border-box;
    width: 100%;
    height: 100%;
    padding: 18px;
  }

  .tc-card {
    box-sizing: border-box;
    width: 320px;
    height: 100%;
    display: flex;
    flex-direction: column;
    overflow: hidden;
    border-radius: 12px;
    background: var(--surface);
    color: var(--fg);
    font-family: var(--font-ui);
    /* 自绘 1px 边框 + 柔和阴影（画在透明窗口的内边距里，不占布局高度）。 */
    box-shadow:
      0 0 0 1px var(--border),
      0 4px 12px rgba(16, 23, 34, 0.2);
  }

  .tc-head {
    box-sizing: border-box;
    flex: none;
    height: 44px;
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 0 14px;
  }

  .tc-dot {
    flex: none;
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: #ea3c3f;
    box-shadow: 0 0 0 3px rgba(234, 60, 63, 0.14);
  }

  .tc-title {
    flex: 1 1 auto;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: var(--fs-title);
    line-height: 1.3;
    font-weight: var(--fw-semibold);
    letter-spacing: var(--ls-tight);
  }

  .tc-count {
    flex: none;
    box-sizing: border-box;
    min-width: 20px;
    height: 20px;
    padding: 0 6px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    border-radius: var(--radius-pill);
    background: var(--accent-soft);
    color: var(--accent-deep);
    font-family: var(--font-mono);
    font-size: var(--fs-badge);
    font-weight: var(--fw-semibold);
    font-variant-numeric: tabular-nums;
  }

  .tc-list {
    flex: none;
  }

  .tc-item {
    box-sizing: border-box;
    width: 100%;
    height: 64px;
    margin: 0;
    padding: 0 14px;
    display: flex;
    align-items: center;
    gap: 10px;
    border: 0;
    background: transparent;
    color: inherit;
    font: inherit;
    text-align: left;
    cursor: pointer;
  }

  .tc-item:hover,
  .tc-item:focus-visible {
    background: var(--fg-soft);
    outline: none;
  }

  .tc-avatar {
    flex: none;
    width: 32px;
    height: 32px;
    border-radius: 50%;
    display: grid;
    place-items: center;
    background: var(--accent-soft);
    color: var(--accent-deep);
    font-size: var(--fs-caption);
    font-weight: var(--fw-bold);
    line-height: 1;
  }

  .tc-avatar.is-group {
    background: var(--violet-soft);
    color: var(--violet);
  }

  .tc-avatar.is-invite {
    background: var(--warn-soft);
    color: var(--warn-deep);
  }

  .tc-avatar.is-notice {
    background: var(--ok-soft);
    color: var(--ok-deep);
  }

  .tc-main {
    flex: 1 1 auto;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .tc-row1 {
    height: 18px;
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
  }

  .tc-name {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: var(--fs-body);
    font-weight: var(--fw-semibold);
  }

  .tc-badge {
    flex: none;
    box-sizing: border-box;
    height: 16px;
    padding: 0 5px;
    border-radius: var(--radius-pill);
    background: var(--surface-2);
    color: var(--muted);
    font-size: var(--fs-badge);
    line-height: 16px;
    white-space: nowrap;
  }

  .tc-preview {
    display: -webkit-box;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow: hidden;
    height: 30px;
    word-break: break-word;
    font-size: var(--fs-caption);
    line-height: 15px;
    color: var(--muted);
  }

  .tc-sender {
    margin-right: 4px;
    color: var(--fg);
    font-weight: var(--fw-medium);
  }

  .tc-side {
    flex: none;
    min-width: 28px;
    display: flex;
    flex-direction: column;
    align-items: flex-end;
    gap: 4px;
  }

  .tc-time {
    font-family: var(--font-mono);
    font-size: var(--fs-badge);
    color: var(--muted);
  }

  .tc-unread {
    box-sizing: border-box;
    min-width: 18px;
    height: 18px;
    padding: 0 5px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    border-radius: var(--radius-pill);
    background: var(--notif);
    color: #fff;
    font-family: var(--font-mono);
    font-size: var(--fs-badge);
    font-weight: var(--fw-bold);
    font-variant-numeric: tabular-nums;
  }

  .tc-more {
    box-sizing: border-box;
    flex: none;
    height: 26px;
    padding: 0 14px;
    display: flex;
    align-items: center;
    color: var(--accent-deep);
    font-size: var(--fs-caption);
    font-weight: var(--fw-medium);
  }

  .tc-footer {
    box-sizing: border-box;
    flex: none;
    height: 32px;
    margin-top: auto;
    display: flex;
    align-items: center;
    justify-content: center;
    border-top: 1px solid var(--line-soft);
    color: var(--muted);
    font-size: var(--fs-caption);
  }
</style>
