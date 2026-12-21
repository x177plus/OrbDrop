<script lang="ts">
  import { onMount } from 'svelte';
  import { getShares, loadShares, toggleBroadcast } from '$lib/stores/shares.svelte';
  import { getDevices, deviceShortName } from '$lib/stores/devices.svelte';
  import { getServerPort, setServerPort } from '$lib/stores/shares.svelte';
  import { getActualPort } from '$lib/api';
  import TreeNode from './TreeNode.svelte';
  import { dragOut } from '$lib/dragOut';
  import type { TreeEntry } from '$lib/types';
  import { fetchTree } from '$lib/api';
  import type { ShareItem } from '$lib/types';
  import { shareUnavailable, shareUnavailableHint, shareWriteAllowed } from '$lib/types';
  import { t } from '$lib/i18n.svelte';
  import Icon from '$lib/components/Icon.svelte';
  import EmptyState from '$lib/components/EmptyState.svelte';
  import FileIcon from '$lib/components/FileIcon.svelte';
  import { isKeyboardClick } from '$lib/keyboard';
  import { roving } from '$lib/roving';

  let {
    onToast,
    onAddShare,
  }: {
    onToast: (msg: string) => void;
    /** 点那一大块「拖入文件或文件夹，点击添加共享项」：开文件选择框挑本机内容（F-20）。 */
    onAddShare: () => void;
  } = $props();

  interface TreeState { expanded: boolean; entries: TreeEntry[]; loaded: boolean; loading: boolean; error: string | null; }
  let shareTreeStates = $state<Record<string, TreeState>>({});
  /** 本机树里的文件被删除后就地刷新：值变化时已加载的 TreeNode 各自重拉那一层。 */
  let refreshSignal = $state(0);
  // 尚未展开过的共享项用这个只读占位：模板里只能读状态，建条目必须发生在事件处理里，
  // 否则等于在渲染期写 $state（Svelte 5 抛 state_unsafe_mutation，整块列表渲染中断）。
  const EMPTY_TREE_STATE: TreeState = Object.freeze({ expanded: false, entries: [], loaded: false, loading: false, error: null });

  onMount(() => {
    loadShares();
    getActualPort().then(setServerPort).catch(console.error);
    // 删除成功的那一下由 App 派事件（本机没有 WS 回传）：已展开的根层重拉，
    // 深层由 `refreshSignal` 驱动 TreeNode 各自重拉。
    const onDeleted = (e: Event) => {
      const d = (e as CustomEvent).detail as { kind?: string; shareId?: string } | undefined;
      if (d?.kind !== 'share' || !d.shareId) return;
      refreshSignal += 1;
      void reloadShareRoot(d.shareId);
    };
    // 「包含隐藏文件」切换后，已展开的根层与子目录都按新可见性重拉（隐藏项应立即出现/消失）。
    const onShareOptionsChanged = (e: Event) => {
      const d = (e as CustomEvent).detail as { shareId?: string } | undefined;
      if (!d?.shareId) return;
      refreshSignal += 1;
      void reloadShareRoot(d.shareId);
    };
    document.addEventListener('od:entry-deleted', onDeleted);
    document.addEventListener('od:share-options-changed', onShareOptionsChanged);
    return () => {
      document.removeEventListener('od:entry-deleted', onDeleted);
      document.removeEventListener('od:share-options-changed', onShareOptionsChanged);
    };
  });

  let shares = $derived(getShares());
  let connectedDevices = $derived(getDevices().filter(d => d.connected));
  let totalShares = $derived(shares.length);
  let hasActiveBroadcast = $derived(shares.some(s => s.broadcastEnabled && !shareUnavailable(s)));
  let noLiveBroadcast = $derived(hasActiveBroadcast && connectedDevices.length === 0);

  function treeState(shareId: string): TreeState {
    return shareTreeStates[shareId] ?? EMPTY_TREE_STATE;
  }

  function ensureTreeState(shareId: string): TreeState {
    if (!shareTreeStates[shareId]) {
      shareTreeStates = { ...shareTreeStates, [shareId]: { ...EMPTY_TREE_STATE, entries: [] } };
    }
    return shareTreeStates[shareId];
  }

  /** 拉共享项根那一层；失败时保留错误边界（界面只显示「读取目录失败 + 重试」）。 */
  async function loadTreeRoot(shareId: string) {
    const st = ensureTreeState(shareId);
    if (st.loading) return;
    st.loading = true;
    st.error = null;
    try {
      st.entries = await fetchTree(getServerPort(), shareId, '');
      st.loaded = true;
    } catch (e: any) {
      st.error = e?.message ?? t('加载失败');
    } finally {
      st.loading = false;
    }
  }

  async function toggleTree(shareId: string) {
    const st = ensureTreeState(shareId);
    if (!st.loaded && !st.loading) await loadTreeRoot(shareId);
    st.expanded = !st.expanded;
  }

  /** 删除文件后重拉共享项根那一层（展开状态与已加载标记保持不变）。 */
  async function reloadShareRoot(shareId: string) {
    if (!treeState(shareId).loaded) return;
    try {
      const entries = await fetchTree(getServerPort(), shareId, '');
      shareTreeStates = {
        ...shareTreeStates,
        [shareId]: { ...treeState(shareId), entries, error: null },
      };
    } catch (e: any) {
      shareTreeStates = {
        ...shareTreeStates,
        [shareId]: { ...treeState(shareId), error: e?.message ?? t('加载失败') },
      };
    }
  }

  /** 打开/展开共享项根行：目录展开或收起；文件交给系统默认程序。 */
  function activateShare(share: ShareItem) {
    if (shareUnavailable(share)) {
      onToast(shareUnavailableHint(share));
      return;
    }
    if (share.isDir) {
      void toggleTree(share.id);
      return;
    }
    document.dispatchEvent(new CustomEvent('od:open-local', {
      detail: { shareId: share.id, path: '', name: share.name, isDir: false },
    }));
  }

  /** 双击共享项根这一行：目录 = 展开/收起；文件 = 直接用系统默认程序打开（与设备页一致）。 */
  function shareDblClick(e: MouseEvent, share: ShareItem) {
    // 行里的展开箭头/开关自己双击有含义，别把它们当成“打开这一行”。
    const target = e.target as HTMLElement | null;
    if (target?.closest('.ua-rowchev, label, input, .ua-share-actions')) return;
    e.preventDefault();
    e.stopPropagation();
    activateShare(share);
  }

  /** 键盘激活整行按钮（`detail === 0`）：鼠标单击仍留给双击手势。 */
  function shareOpenClick(e: MouseEvent, share: ShareItem) {
    if (!isKeyboardClick(e)) return;
    e.preventDefault();
    e.stopPropagation();
    activateShare(share);
  }

  async function handleBroadcastToggle(
    shareId: string,
    checked: boolean,
    input: HTMLInputElement,
  ) {
    try {
      await toggleBroadcast(shareId, checked);
      onToast(checked
        ? (connectedDevices.length > 0
          ? t('已开启广播 · 自动广播至 {names}', { names: connectedDevices.map(deviceShortName).join(t('、')) })
          : t('已开启广播 · 暂无长连接设备，请在设备列表建立连接'))
        : t('已停止广播该共享项'));
    } catch (e) {
      // `checked` 是单向属性：后端失败时 Svelte 不会自己把 DOM 拨回去，必须手动复位。
      input.checked = !checked;
      onToast(t('操作失败：{error}', { error: String(e) }));
    }
  }

  function openCtx(e: MouseEvent, el: HTMLElement, share: ShareItem) {
    e.preventDefault();
    e.stopPropagation();
    const item = el.closest('.share-item') as HTMLElement | null;
    document.dispatchEvent(new CustomEvent('od:ctx', {
      detail: { x: e.clientX, y: e.clientY, el: item, kind: 'share', shareId: share.id, name: share.name, isDir: share.isDir, size: share.size ?? 0 }
    }));
  }

  const ICON_CHEVRON = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="m9 6 6 6-6 6"/></svg>';
</script>

<div class="ua-page ua-local">
  <section class="ua-section">
    <button class="ua-btn ua-btn-primary ua-btn-block ua-add-share" type="button" onclick={onAddShare}>
      <Icon name="plus" />
      {t('添加共享项')}
    </button>
  </section>

  <section class="ua-section">
    <header class="ua-section-head">
      <span>{t('本机共享')}</span>
      {#if noLiveBroadcast}
        <span class="ua-section-note" title={t('暂无长连接设备，请在设备列表建立连接')}>{t('暂无长连接设备，请在设备列表建立连接')}</span>
      {/if}
    </header>

    {#if totalShares === 0}
      <div class="ua-card">
        <EmptyState
          icon="folder"
          framed={false}
          title={t('还没有共享项')}
          sub={t('拖入文件或文件夹到悬浮球即可添加共享项，并可选择广播至长连接设备。')}
        />
      </div>
    {:else}
      <ul class="ua-card ua-list ua-share-list" use:roving={{ mode: 'tree' }}>
        {#each shares as share (share.id)}
          {@const dir = share.isDir}
          {@const unavailable = shareUnavailable(share)}
          {@const unavailableHint = unavailable ? shareUnavailableHint(share) : ''}
          {@const ts = treeState(share.id)}
          <li
            class="share-item ua-share-item"
            class:folder={dir}
            class:open={ts.expanded}
            class:is-unavailable={unavailable}
            data-id={share.id}
            oncontextmenu={(e) => openCtx(e, e.currentTarget, share)}
          >
            <!-- svelte-ignore a11y_no_static_element_interactions -->
            <div
              class="ua-share-row"
              title={unavailable
                ? `${unavailableHint} · ${share.path}`
                : dir ? t('双击展开「{name}」', { name: share.name }) : t('双击打开「{name}」', { name: share.name })}
              ondblclick={(e) => shareDblClick(e, share)}
              use:dragOut={{ source: { shareId: share.id, path: '', name: share.name, isDir: dir }, onMessage: onToast }}
            >
              {#if dir && !unavailable}
                <!-- svelte-ignore a11y_click_events_have_key_events a11y_no_static_element_interactions -->
                <span class="ua-rowchev" class:open={ts.expanded} aria-hidden="true" onclick={(e) => { e.stopPropagation(); void toggleTree(share.id); }}>
                  <Icon name="chev" />
                </span>
              {/if}
              <button
                class="row-open"
                type="button"
                tabindex="-1"
                data-roving-row
                data-roving-level="0"
                data-drag-handle
                aria-expanded={dir && !unavailable ? ts.expanded : undefined}
                onclick={(e) => shareOpenClick(e, share)}
              >
                <span class="ua-filetile material" class:folder={dir} class:is-unavailable={unavailable}>
                  {#if unavailable}<Icon name="warning" />{:else}<FileIcon name={share.name} isDir={dir} size={20} />{/if}
                </span>
                <span class="ua-rowmain">
                  <span class="ua-rowtitle">
                    <span class="ua-rowtitle-text">{share.name}</span>
                    {#if !shareWriteAllowed(share)}<span class="ro-tag">{t('只读')}</span>{/if}
                  </span>
                  <span class="ua-rowsub" class:num={!unavailable}>{unavailable ? unavailableHint : share.path}</span>
                </span>
              </button>
              <span class="ua-share-actions">
                <label class="switch" title={unavailable ? unavailableHint : t('向设备广播')}>
                  <input
                    type="checkbox"
                    tabindex="-1"
                    checked={share.broadcastEnabled}
                    disabled={unavailable}
                    aria-label={t('广播')}
                    onchange={(e) => void handleBroadcastToggle(
                      share.id,
                      (e.currentTarget as HTMLInputElement).checked,
                      e.currentTarget as HTMLInputElement,
                    )}
                  />
                  <span class="track"></span>
                </label>
              </span>
            </div>

            {#if dir && !unavailable}
              <div class="tree" class:open={ts.expanded} aria-hidden={!ts.expanded}>
                <div class="tree-inner">
                  {#if ts.loading}
                    <div class="node"><span class="n-name" style="color:var(--muted)">{t('加载中…')}</span></div>
                  {:else if ts.error}
                    <div class="node tree-err">
                      <span class="n-name">{t('读取目录失败')}</span>
                      <button class="btn btn-ghost btn-sm" type="button" onclick={() => void loadTreeRoot(share.id)}>{t('重试')}</button>
                    </div>
                  {:else if ts.expanded && ts.entries.length === 0}
                    <div class="node"><span class="n-name" style="color:var(--muted)">{t('空目录')}</span></div>
                  {:else if ts.expanded}
                    {#each ts.entries as entry (entry.name)}
                      <TreeNode shareId={share.id} {entry} level={1} {refreshSignal} />
                    {/each}
                  {/if}
                </div>
              </div>
            {/if}
          </li>
        {/each}
      </ul>
    {/if}
  </section>
</div>
