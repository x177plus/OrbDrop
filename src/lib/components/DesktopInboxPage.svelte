<script lang="ts">
  import { onMount, untrack } from 'svelte';
  import Icon from '$lib/components/Icon.svelte';
  import EmptyState from '$lib/components/EmptyState.svelte';
  import FileIcon from '$lib/components/FileIcon.svelte';
  import * as chat from '$lib/stores/chat.svelte';
  import { activePeerDownloads, peerDownloadPct } from '$lib/stores/peerDownloads.svelte';
  import { getDevices } from '$lib/stores/devices.svelte';
  import { getSettings, loadSettings } from '$lib/stores/settings.svelte';
  import { fsList, listInbox, openPath } from '$lib/api';
  import InboxTreeNode from './InboxTreeNode.svelte';
  import {
    formatFileSize,
    receivedFileMeta,
    type ChatFileMsg,
    type InboxEntry,
  } from '$lib/types';
  import { t } from '$lib/i18n.svelte';
  import { roving } from '$lib/roving';
  import { joinSearchText } from '$lib/search';
  import { createSectionSearch, filterBySearch } from '$lib/sectionSearch.svelte';
  import { createRecursiveSearch } from '$lib/recursiveSearch.svelte';
  import {
    inboxRelativePath,
    mergeSearchResults,
    type FileSearchResult,
    type SearchDirEntry,
    type SearchRoot,
  } from '$lib/fileSearch';
  import FileSearchList from '$lib/components/FileSearchList.svelte';
  import SectionSearchButton from '$lib/components/SectionSearchButton.svelte';
  import SectionSearchRow from '$lib/components/SectionSearchRow.svelte';

  let {
    refresh = 0,
    onToast,
    onAcceptInvite,
    onRejectInvite,
    onCounts,
  }: {
    refresh?: number;
    onToast: (msg: string) => void;
    onAcceptInvite: (inviteId: string) => void;
    onRejectInvite: (inviteId: string) => void;
    /** 面板顶栏的文件摘要按段取数：收件段报「待接收 / 进行中 / 已接收」给 App。 */
    onCounts?: (pending: number, active: number, received: number) => void;
  } = $props();

  interface PendingRow {
    key: string;
    peerId: string;
    msg: ChatFileMsg;
  }

  interface TransferRow {
    id: string;
    name: string;
    isDir: boolean;
    dir: 'in' | 'out' | 'download';
    who: string;
    pct: number;
    received: number;
    total: number;
    /** 对端下载还没拿到总大小：不显示百分比，进度条走不确定态。 */
    indeterminate?: boolean;
    status: string;
  }

  const rows = $derived(chat.convoRows());
  const pending = $derived.by((): PendingRow[] => {
    const out: PendingRow[] = [];
    for (const row of rows) {
      if (row.mode !== 'direct') continue;
      for (const item of chat.itemsOf(row.key)) {
        if (item.kind === 'file' && item.inviteState === 'pending') {
          out.push({ key: row.key, peerId: item.peerId, msg: item });
        }
      }
    }
    return out;
  });

  const active = $derived.by((): TransferRow[] => {
    const out: TransferRow[] = [];
    for (const row of rows) {
      for (const item of chat.itemsOf(row.key)) {
        if (item.kind !== 'file') continue;
        const sending = !!item.sending;
        const receiving = item.inviteState === 'accepted';
        if (!sending && !receiving) continue;
        const targets = item.perTargets ?? [];
        out.push({
          id: item.id,
          name: item.name,
          isDir: item.isDir,
          dir: sending ? 'out' : 'in',
          who: sending && targets.length > 1
            ? t('{n} 台设备', { n: targets.length })
            : chat.deviceNameOf((sending ? targets[0]?.peerId : item.peerId) ?? ''),
          pct: Math.min(100, Math.max(0, Math.round(item.pct))),
          received: item.received,
          total: item.bytes,
          status: chat.fileTransferStatusText(item),
        });
      }
    }
    // 浏览里点下来的对端文件：进度由 `browse://download` 事件推来（与移动端同一份口径）。
    for (const d of activePeerDownloads()) {
      out.push({
        id: `peer:${d.key}`,
        name: d.name || t('单个文件'),
        isDir: false,
        dir: 'download',
        who: chat.deviceNameOf(d.peerId),
        pct: peerDownloadPct(d),
        received: d.received,
        total: d.total,
        indeterminate: d.total <= 0,
        status:
          d.total > 0
            ? `${d.status === 'paused' ? `${t('已暂停')} · ` : ''}${formatFileSize(d.received)} / ${formatFileSize(d.total)}`
            : d.status === 'paused'
              ? `${t('已暂停')} · ${formatFileSize(d.received)}`
              : formatFileSize(d.received),
      });
    }
    return out;
  });

  let received = $state<InboxEntry[]>([]);
  let receivedDir = $state('');
  let receivedLoading = $state(false);
  let receivedError = $state<string | null>(null);
  /** 顶层缓存 + 异步递归子目录；待接收 / 进行中两段不受影响。 */
  const search = createSectionSearch({ count: () => received.length, shortcut: true });
  /** Ctrl+F / ⌘F 由 App 协调：展开并聚焦收件搜索；低于阈值返回 false 交给 App 回退。 */
  export async function openSearch(): Promise<boolean> {
    if (!search.canSearch) return false;
    await search.openSearch();
    return true;
  }
  const searchActive = $derived(search.query.trim() !== '');
  const filteredReceived = $derived(
    filterBySearch(received, search.query, (entry) => joinSearchText([entry.name, entry.path])),
  );
  const inboxRoots = $derived.by((): SearchRoot[] =>
    received
      .filter((entry) => entry.isDir)
      .map((entry) => ({
        id: entry.path,
        label: inboxRelativePath(receivedDir, entry),
        dirPath: entry.path,
        load: async (path: string): Promise<SearchDirEntry[]> => {
          const listing = await fsList(path);
          return listing.entries.map((child) => ({
            name: child.name,
            isDir: child.isDir,
            size: child.size,
            dirPath: child.path,
            absPath: child.path,
            key: child.path,
          }));
        },
      })),
  );
  const recursive = createRecursiveSearch({
    query: () => search.query,
    roots: () => inboxRoots,
    concurrency: 3,
    maxEntries: 3000,
    maxDepth: 10,
    maxMatches: 500,
  });
  const topResults = $derived.by((): FileSearchResult[] =>
    !searchActive
      ? []
      : filteredReceived.map((entry) => ({
          key: entry.path,
          name: entry.name,
          isDir: entry.isDir,
          location: inboxRelativePath(receivedDir, entry),
          meta: receivedFileMeta('', entry.isDir, entry.size, entry.modified),
          kind: 'inbox',
          absPath: entry.path,
          thumbPath: entry.path,
          thumbVersion: `${entry.size}:${entry.modified ?? ''}`,
        })),
  );
  const nestedResults = $derived.by((): FileSearchResult[] =>
    recursive.hits.map((hit) => ({
      key: hit.key,
      name: hit.name,
      isDir: hit.isDir,
      location: hit.displayPath,
      meta: receivedFileMeta(
        '',
        hit.isDir,
        hit.size,
        typeof hit.modified === 'number' ? hit.modified : undefined,
      ),
      kind: 'inbox',
      absPath: hit.absPath,
      thumbPath: hit.isDir ? undefined : hit.absPath,
      thumbVersion: `${hit.size}:${hit.modified ?? ''}`,
    })),
  );
  const results = $derived(mergeSearchResults(topResults, nestedResults));
  const receivedCountStr = $derived(
    searchActive
      ? t('匹配 {matched} / {total} 个', {
          matched: recursive.matchLimitReached ? `${results.length}+` : results.length,
          total: received.length,
        })
      : t('{n} 个', { n: received.length }),
  );

  async function activateResult(result: FileSearchResult): Promise<void> {
    if (!result.absPath) return;
    try {
      await openPath(result.absPath);
    } catch (e) {
      onToast(e instanceof Error ? e.message : String(e));
    }
  }

  async function loadReceived(): Promise<void> {
    // 初次加载才显示占位；刷新时保留现有树，否则展开状态会被整块卸载。
    if (received.length === 0) receivedLoading = true;
    receivedError = null;
    try {
      if (!getSettings()) await loadSettings();
      const dir = getSettings()?.downloadDir ?? '';
      receivedDir = dir;
      if (!dir) {
        received = [];
        return;
      }
      received = await listInbox();
    } catch (e) {
      received = [];
      const err = e as { message?: string } | Error;
      receivedError = err instanceof Error ? err.message : (err?.message ?? t('读取失败'));
    } finally {
      receivedLoading = false;
    }
  }

  onMount(() => {
    void chat.refresh();
    void loadReceived();
  });

  $effect(() => {
    const token = refresh;
    if (token) untrack(() => void loadReceived());
  });

  async function openReceivedDir(): Promise<void> {
    if (!receivedDir) return;
    try {
      await openPath(receivedDir);
    } catch (e) {
      onToast(e instanceof Error ? e.message : String(e));
    }
  }

  const deviceCount = $derived(getDevices().length);

  $effect(() => {
    onCounts?.(pending.length, active.length, received.length);
  });
</script>

<div class="ua-page ua-inbox">
  {#if pending.length}
    <section class="ua-section">
      <header class="ua-section-head">
        <span>{t('待接收')}</span>
      </header>
      <div class="ua-card ua-list">
        {#each pending as item (item.msg.id)}
          <div class="ua-pending">
            <span class="ua-filetile download"><Icon name="download" /></span>
            <span class="ua-rowmain">
              <span class="ua-rowtitle">{item.msg.name}</span>
              <span class="ua-rowsub">{item.msg.size} · {t('来自 {name}', { name: chat.deviceNameOf(item.peerId) })}</span>
            </span>
            <span class="ua-invite-acts">
              <button class="ua-btn ua-btn-ghost ua-btn-sm" type="button" onclick={() => onRejectInvite(item.msg.inviteId)}>
                {t('拒绝')}
              </button>
              <button class="ua-btn ua-btn-primary ua-btn-sm" type="button" onclick={() => onAcceptInvite(item.msg.inviteId)}>
                {t('接收')}
              </button>
            </span>
          </div>
        {/each}
      </div>
    </section>
  {/if}

  {#if active.length}
    <section class="ua-section">
      <header class="ua-section-head">
        <span>{t('进行中')}</span>
      </header>
      <div class="ua-card ua-list">
        {#each active as item (item.id)}
          <div class="ua-transfer">
            <span class="ua-filetile material"><FileIcon name={item.name} isDir={item.isDir} size={20} /></span>
            <span class="ua-rowmain">
              <span class="ua-transfer-top">
                <span class="ua-rowtitle">{item.name}</span>
                {#if !item.indeterminate}<span class="ua-time num">{item.pct}%</span>{/if}
              </span>
              <span class="ua-progress" class:indet={item.indeterminate}><i style="width:{item.indeterminate ? 35 : item.pct}%"></i></span>
              <span class="ua-rowsub">
                {item.dir === 'out'
                  ? t('发送至 {name}', { name: item.who })
                  : item.dir === 'download'
                    ? t('下载自 {name}', { name: item.who })
                    : t('接收自 {name}', { name: item.who })}
                <span class="ua-dim"> · {item.status}</span>
              </span>
            </span>
          </div>
        {/each}
      </div>
    </section>
  {/if}

  <section class="ua-section">
    <header class="ua-section-head">
      <span class="ua-title-group">
        <span class="ua-title-text">{t('已接收文件')}</span>
        {#if search.canSearch}
          <SectionSearchButton {search} label={t('搜索已接收文件')} controls="inboxSearchRow" keyshortcuts="Control+F /" />
        {/if}
      </span>
      <span class="ua-head-actions">
        <span class="num">{receivedCountStr}</span>
        {#if receivedDir}
          <button
            class="ua-btn ua-btn-ghost ua-btn-sm ua-inbox-open"
            type="button"
            title={t('下载目录：{dir}', { dir: receivedDir })}
            onclick={() => void openReceivedDir()}
          >
            <Icon name="folder" />{t('打开目录')}
          </button>
        {/if}
      </span>
      <SectionSearchRow
        {search}
        id="inboxSearchRow"
        placeholder={t('搜索名称 / 路径')}
        label={t('搜索已接收文件')}
      />
    </header>

    {#if receivedError}
      <EmptyState
        icon="warning"
        title={t('读取收件目录失败')}
        sub={t('下载目录：{dir}', { dir: receivedDir || t('未设置') })}
      >
        {#snippet children()}
          <button class="btn btn-secondary btn-sm" type="button" onclick={() => void loadReceived()}>{t('重试')}</button>
        {/snippet}
      </EmptyState>
    {:else if receivedLoading}
      <EmptyState loading framed={false} title={t('正在读取下载目录…')} />
    {:else if received.length}
      <div class="ua-card ua-list" use:roving={{ mode: 'tree' }} hidden={searchActive}>
        {#each received as entry (entry.path)}
          <InboxTreeNode {entry} sender={entry.from} refreshSignal={refresh} {onToast} />
        {/each}
      </div>
      {#if searchActive}
        <FileSearchList
          variant="inbox"
          query={search.query}
          {results}
          searching={recursive.searching}
          entryLimitReached={recursive.entryLimitReached}
          matchLimitReached={recursive.matchLimitReached}
          onActivate={(result) => void activateResult(result)}
        >
          {#snippet empty()}
            <EmptyState
              icon="inbox"
              title={t('没有匹配「{query}」的已接收文件', { query: search.query.trim() })}
              sub={t('搜索已接收文件的名称、路径与子目录（{n} 个都没命中）。', { n: received.length })}
            >
              {#snippet children()}
                <button class="btn btn-secondary btn-sm" type="button" onclick={() => search.clearKeepFocus()}>{t('清除搜索')}</button>
              {/snippet}
            </EmptyState>
          {/snippet}
        </FileSearchList>
      {/if}
    {:else}
      <EmptyState
        icon="inbox"
        title={t('还没有接收的文件')}
        sub={receivedDir ? t('下载目录：{dir}', { dir: receivedDir }) : t('到设置里选择一个下载目录。')}
      />
    {/if}
  </section>

  {#if !receivedDir && deviceCount > 0}
    <p class="ua-note">{t('收件目录由设置里的「下载目录」决定。')}</p>
  {/if}
</div>