<script lang="ts">
  import { onMount } from 'svelte';
  import {
    beginShortcutCapture,
    endShortcutCapture,
    getShortcutStatus,
    setToggleShortcut,
  } from '$lib/api';
  import { t } from '$lib/i18n.svelte';
  import { isMac } from '$lib/stores/platform.svelte';
  import type { AppSettings, ShortcutStatus } from '$lib/types';

  let {
    open = false,
    value,
    onChanged,
    onToast,
    active = $bindable(false),
  }: {
    open?: boolean;
    value: string;
    onChanged: (settings: AppSettings) => void;
    onToast: (msg: string) => void;
    /** 当前快捷键是否真正注册成功（由后端状态决定；设置页把「已生效」画在标题行）。 */
    active?: boolean;
  } = $props();

  let status = $state<ShortcutStatus | null>(null);
  let capturing = $state(false);
  let busy = $state(false);
  let draft = $state('');
  let error = $state<string | null>(null);
  let buttonEl = $state<HTMLButtonElement | null>(null);

  async function refreshStatus(): Promise<void> {
    try {
      status = await getShortcutStatus();
      active = !!(status.active && !status.error);
    } catch (e) {
      // 读状态失败不阻塞改键：按钮仍可录制，只是看不到"被占用"那一行。
      active = false;
      console.error('读取快捷键状态失败:', e);
    }
  }

  onMount(() => {
    void refreshStatus();
  });

  // 设置面板每次打开时重读一次：启动那一刻如果注册失败（被别的程序占用），
  // 组件早已 mount 过，只在 mount 时读会永远显示旧状态。
  $effect(() => {
    if (open) void refreshStatus();
  });

  /** 把后端规范形式画成人话：`alt+Backquote` → `Alt + \``。 */
  function prettyShortcut(raw: string): string {
    if (!raw) return t('未设置（已禁用）');
    const mac = isMac();
    return raw
      .split('+')
      .map((token) => {
        const key = token.trim();
        switch (key.toLowerCase()) {
          case 'control':
            return mac ? 'Control' : 'Ctrl';
          case 'alt':
            return mac ? 'Option' : 'Alt';
          case 'shift':
            return 'Shift';
          case 'meta':
            return mac ? 'Cmd' : 'Win';
          case 'backquote':
            return '`';
          case 'space':
            return 'Space';
          case 'tab':
            return 'Tab';
          case 'enter':
            return 'Enter';
          case 'escape':
            return 'Esc';
          case 'minus':
            return '-';
          case 'equal':
            return '=';
          case 'bracketleft':
            return '[';
          case 'bracketright':
            return ']';
          case 'backslash':
            return '\\';
          case 'semicolon':
            return ';';
          case 'quote':
            return "'";
          case 'comma':
            return ',';
          case 'period':
            return '.';
          case 'slash':
            return '/';
          default:
            if (/^key[a-z]$/i.test(key)) return key.slice(3).toUpperCase();
            if (/^digit\d$/i.test(key)) return key.slice(5);
            return key;
        }
      })
      .join(' + ');
  }

  async function startCapture(): Promise<void> {
    if (busy || capturing) return;
    error = null;
    busy = true;
    try {
      await beginShortcutCapture();
      draft = '';
      // 后端 begin 成功后已经清掉旧错误；同时把本地状态里的旧错误藏起来，
      // 别让"未生效"那行压在新一轮录制上。录制过程中先不显示「已生效」。
      status = status ? { ...status, error: null } : status;
      active = false;
      capturing = true;
    } catch (e) {
      error = String(e);
      onToast(t('无法开始录制快捷键：{error}', { error: String(e) }));
    } finally {
      busy = false;
    }
  }

  async function finishCapture(shortcut: string): Promise<void> {
    if (busy) return;
    busy = true;
    capturing = false;
    try {
      const settings = await endShortcutCapture(shortcut);
      onChanged(settings);
      await refreshStatus();
      onToast(t('快捷键已更新'));
    } catch (e) {
      error = String(e);
      await refreshStatus();
      onToast(t('快捷键设置失败：{error}', { error: String(e) }));
    } finally {
      draft = '';
      busy = false;
    }
  }

  async function cancelCapture(): Promise<void> {
    if (!capturing || busy) return;
    busy = true;
    capturing = false;
    try {
      const settings = await endShortcutCapture(null);
      onChanged(settings);
      await refreshStatus();
    } catch (e) {
      error = String(e);
      onToast(t('恢复快捷键失败：{error}', { error: String(e) }));
    } finally {
      draft = '';
      busy = false;
    }
  }

  async function restoreDefault(): Promise<void> {
    const fallback = status?.defaultShortcut;
    if (busy || !fallback) return;
    busy = true;
    error = null;
    try {
      const settings = await setToggleShortcut(fallback);
      onChanged(settings);
      await refreshStatus();
      onToast(t('已恢复默认快捷键'));
    } catch (e) {
      error = String(e);
      await refreshStatus();
      onToast(t('快捷键设置失败：{error}', { error: String(e) }));
    } finally {
      busy = false;
    }
  }


  /**
   * `event.code` 在合成键 / 某些输入法里可能是空串（真机键盘一般都有）。没有 code 时
   * 按 `event.key` 退化成解析器认识的名字，至少让常见字母/数字/反引号仍可录制。
   */
  function codeFromKey(key: string): string {
    if (!key) return '';
    if (/^[a-z]$/i.test(key)) return `Key${key.toUpperCase()}`;
    if (/^[0-9]$/.test(key)) return `Digit${key}`;
    if (/^F([1-9]|1[0-2])$/.test(key)) return key;
    const punct: Record<string, string> = {
      '`': 'Backquote',
      '~': 'Backquote',
      '-': 'Minus',
      '_': 'Minus',
      '=': 'Equal',
      '+': 'Equal',
      '[': 'BracketLeft',
      '{': 'BracketLeft',
      ']': 'BracketRight',
      '}': 'BracketRight',
      '\\': 'Backslash',
      '|': 'Backslash',
      ';': 'Semicolon',
      ':': 'Semicolon',
      "'": 'Quote',
      '"': 'Quote',
      ',': 'Comma',
      '<': 'Comma',
      '.': 'Period',
      '>': 'Period',
      '/': 'Slash',
      '?': 'Slash',
      '!': 'Digit1',
      '@': 'Digit2',
      '#': 'Digit3',
      '$': 'Digit4',
      '%': 'Digit5',
      '^': 'Digit6',
      '&': 'Digit7',
      '*': 'Digit8',
      '(': 'Digit9',
      ')': 'Digit0',
      ' ': 'Space',
    };
    return punct[key] ?? '';
  }

  function onKeydown(event: KeyboardEvent): void {
    if (!capturing || busy) return;
    if (event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      void cancelCapture();
      return;
    }
    if (event.repeat) return;
    // 纯修饰键按下去先不结束：等真正的主键。`AltGraph` 之类也走这条。
    if (['Control', 'Alt', 'Shift', 'Meta'].includes(event.key)) return;
    const code = event.code || codeFromKey(event.key);
    if (!code) return;

    event.preventDefault();
    event.stopPropagation();
    const mods: string[] = [];
    if (event.ctrlKey) mods.push('Control');
    if (event.altKey) mods.push('Alt');
    if (event.shiftKey) mods.push('Shift');
    if (event.metaKey) mods.push('Meta');
    const combo = [...mods, code].join('+');
    draft = combo;
    // 合法性交给后端：配置是手改得动的，前端再写一份规则只会两处分叉。
    void finishCapture(combo);
  }

  /** 录制期间：Esc 取消、点别处取消、窗口失焦取消（别把全局热键一直卸着）。 */
  $effect(() => {
    if (!capturing) return;
    const onPointer = (event: PointerEvent) => {
      if (buttonEl && event.target instanceof Node && buttonEl.contains(event.target)) return;
      void cancelCapture();
    };
    const onBlur = () => void cancelCapture();
    window.addEventListener('keydown', onKeydown, true);
    window.addEventListener('pointerdown', onPointer, true);
    window.addEventListener('blur', onBlur);
    return () => {
      window.removeEventListener('keydown', onKeydown, true);
      window.removeEventListener('pointerdown', onPointer, true);
      window.removeEventListener('blur', onBlur);
    };
  });

  const errorText = $derived(error ?? status?.error ?? null);
</script>

<div class="shortcut-row">
  <button
    bind:this={buttonEl}
    type="button"
    class="shortcut-btn"
    class:capturing
    class:has-error={errorText !== null}
    aria-pressed={capturing}
    disabled={busy && !capturing}
    onclick={() => (capturing ? cancelCapture() : startCapture())}
  >
    {#if capturing}
      <span class="capturing-text">{draft ? prettyShortcut(draft) : t('请按下组合键…')}</span>
    {:else}
      {prettyShortcut(value)}
    {/if}
  </button>
  <button
    type="button"
    class="btn btn-secondary shortcut-restore"
    disabled={busy || capturing || !status?.defaultShortcut || (status.defaultShortcut === value && status.active === status.defaultShortcut)}
    onclick={restoreDefault}
  >
    {t('恢复默认')}
  </button>
</div>
{#if capturing}
  <p class="capture-hint">{t('按下组合键，Esc 取消')}</p>
{/if}
{#if errorText}
  <p class="status is-error" role="status">{t('未生效：{error}', { error: errorText })}</p>
{/if}

<style>
  .shortcut-row {
    display: flex;
    align-items: stretch;
    gap: 8px;
    width: 100%;
  }
  .shortcut-btn {
    flex: 1 1 auto;
    min-width: 0;
    height: 36px;
    padding: 0 12px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface);
    color: var(--fg);
    font-family: var(--font-mono);
    font-size: var(--fs-sm);
    text-align: left;
    cursor: pointer;
  }
  .shortcut-btn:hover:not(:disabled) {
    border-color: var(--muted);
  }
  .shortcut-btn:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }
  .shortcut-btn.capturing {
    border-color: var(--accent);
    color: var(--accent);
  }
  .shortcut-btn.has-error {
    border-color: var(--danger);
  }
  .shortcut-btn:disabled {
    cursor: default;
    opacity: 0.7;
  }
  .shortcut-restore {
    flex: 0 0 auto;
    height: 36px;
    white-space: nowrap;
  }
  .capturing-text {
    color: var(--accent);
  }
  .capture-hint,
  .status {
    margin: 6px 0 0;
    font-size: var(--fs-xs);
    color: var(--muted);
  }
  .status.is-error {
    color: var(--danger);
  }
</style>