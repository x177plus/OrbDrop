<script lang="ts">
  import { onMount, untrack } from 'svelte';
  import * as chat from '$lib/stores/chat.svelte';
  import type { ChatItem, ChatSearchConvo, ConvoRow, ConvoThread } from '$lib/stores/chat.svelte';
  import * as devices from '$lib/stores/devices.svelte';
  import { convoAvatarTone, isLocalSendConvo } from '$lib/convoStatus';
  import { t } from '$lib/i18n.svelte';
  import {
    buildLazySearchIndex,
    filterConvoSearchIndex,
    filterSearchIndex,
    joinSearchText,
    matchedSearchFields,
    paginateSearchResults,
    prepareSearchPinyinChunk,
    queryNeedsPinyin,
    SEARCH_PAGE_SIZE,
    type PreparedSearchText,
    type SearchField,
    type SearchIndexEntry,
    type SearchRecord,
  } from '$lib/search';
  import { isImageName } from '$lib/composer';
  import { formatFileSize } from '$lib/types';
  import Icon from './Icon.svelte';
  import FileIcon from './FileIcon.svelte';
  import EmptyState from './EmptyState.svelte';

  /**
   * 查找聊天记录的主体（桌面弹窗与移动底板共用）：
   * 只读当前快照里的会话记录，按关键字匹配文字、文件名与发言人；「只显示文件传输记录」
   * 只看文件传输记录（图片消息仍归消息内容，可在「全部」里按文件名搜到）。
   *
   * `convoKey === null` 时是跨会话全局搜索：除消息/文件外，最上方按会话列表顺序列出命中的
   * 会话（显示名来自 `chat.convoRows()`，支持拼音全拼/首字母，走懒索引与原文缓存）。
   * 打开时把所有会话拼成检索记录并分批建懒索引：中文拼音只在拉丁字母查询时按需分批补算
   * （结果按原文缓存），输入只过滤已算好的索引。
   */
  let {
    convoKey,
    onPick,
    onOpenConvo,
    query = $bindable(''),
    embedded = false,
  }: {
    convoKey: string | null;
    onPick: (item: ChatItem, convoKey: string) => void;
    /** 点全局搜索里的会话结果（非全局模式不会调用）。 */
    onOpenConvo?: (convoKey: string) => void;
    /** 查询词：嵌入会话页行内搜索时由共用覆盖层搜索行绑定；弹窗/底板不传，用内部状态。 */
    query?: string;
    /** 嵌入模式：隐藏自带搜索栏（由 `SectionSearchRow` 承担输入），只渲染提示/筛选/结果区。 */
    embedded?: boolean;
  } = $props();

  interface Entry {
    key: string;
    convoKey: string;
    convoTitle: string;
    item: ChatItem;
    id: string;
    isFile: boolean;
    kind: 'file' | 'folder' | 'image' | 'text';
    label: string;
    who: string;
    body: string;
    size: string;
    at: number;
    /** 拆分后的检索字段：正文未命中时用来解释关键词命中了哪一段（引用内容 / 原设备名）。 */
    fields: SearchField[];
  }

  interface HitHint {
    kind: 'quote' | 'fromName';
    text: string;
  }

  const PAGE = SEARCH_PAGE_SIZE;
  let filesOnly = $state(false);
  let limit = $state(PAGE);
  let convoLimit = $state(PAGE);
  let inputEl = $state<HTMLInputElement | null>(null);

  const isGlobal = $derived(convoKey === null);
  const thread = $derived(convoKey ? chat.threadOf(convoKey) : null);

  /**
   * 把一条消息变成检索记录（界面展示所需字段 + 检索文本 + 拆分字段）。
   * `order` 是它在整份记录序列里的下标：同一个 item id 会在多个会话（群发副本 / 群发汇总）
   * 里出现，结果键必须带上所属会话和序号。
   */
  function makeRecord(th: ConvoThread, item: ChatItem, order: number): SearchRecord<Entry> {
    const directPeer = th.mode === 'direct' ? th.participants[0] ?? '' : '';
    const isFile = item.kind === 'file';
    let senderId = '';
    if (!item.fromMe) {
      if (item.kind === 'file') senderId = item.peerId;
      else senderId = 'from' in item ? item.from : directPeer;
    }
    const remark = senderId ? devices.deviceRemarkOf(senderId) : '';
    const authored = item.kind === 'text' && item.fromName ? item.fromName : '';
    const who = item.fromMe ? t('我') : remark || authored || (senderId ? chat.deviceNameOf(senderId) : '');
    const isImage = !isFile && item.image === true;
    const body = isFile
      ? item.name
      : isImage
        ? t('[图片] {name}', { name: item.name ?? '' }).trim()
        : item.text;
    const kind: Entry['kind'] = isFile
      ? item.isDir
        ? 'folder'
        : isImageName(item.name)
          ? 'image'
          : 'file'
      : isImage
        ? 'image'
        : 'text';
    const label = isFile
      ? item.isDir
        ? t('文件夹')
        : isImageName(item.name)
          ? t('图片')
          : t('文件')
      : isImage
        ? t('图片')
        : t('消息');
    const size = isFile
      ? item.size
      : isImage && typeof item.size === 'number'
        ? formatFileSize(item.size)
        : '';
    const quoteText = item.kind === 'text' ? item.quote?.text ?? '' : '';
    const fromName = item.kind === 'text' ? item.fromName : '';
    // 正文已覆盖文字消息的 `text` 与文件消息的 `name`；重复的字段只在拼接时去一次重。
    const hay = joinSearchText([body, who, fromName, quoteText, item.name ?? '']);
    // 拆分字段只用于结果解释（命中原因），匹配仍按上面拼好的 `hay` 走。
    const fields = [
      { kind: 'body', text: body },
      { kind: 'who', text: who },
      { kind: 'fromName', text: fromName },
      { kind: 'quote', text: quoteText },
      { kind: 'name', text: item.name ?? '' },
    ].filter((field) => field.text !== '');
    const key = `${th.key}\u0000${item.id}\u0000${order}`;
    const entry: Entry = {
      key,
      convoKey: th.key,
      convoTitle: th.title,
      item,
      id: item.id,
      isFile,
      kind,
      label,
      who,
      body,
      size,
      at: item.at,
      fields,
    };
    return {
      id: key,
      text: hay,
      at: item.at,
      isFile,
      payload: entry,
      fields,
    };
  }

  /**
   * 正文（含文件名 / 图片名）没命中时，解释关键词实际命中了哪个隐藏字段。
   * 正文本身命中就不额外提示；发言人当前显示名命中也不提示（行里已经能看到）。
   */
  function hintsFor(entry: Entry, rawQuery: string): HitHint[] {
    const query = rawQuery.trim();
    if (!query) return [];
    if (entry.body.toLowerCase().includes(query.toLowerCase())) return [];
    // 只检查隐藏字段（引用内容 / 历史设备名）：不对正文、发言人再跑一遍拼音预处理。
    const hidden = entry.fields.filter((field) => field.kind === 'quote' || field.kind === 'fromName');
    const matched = matchedSearchFields({ fields: hidden }, query, textCache);
    const hints: HitHint[] = [];
    if (matched.includes('quote')) {
      const quote = entry.fields.find((field) => field.kind === 'quote')?.text;
      if (quote) hints.push({ kind: 'quote', text: quote });
    }
    if (matched.includes('fromName') && !entry.fields.some((field) => field.kind === 'who' && field.text.toLowerCase().includes(query.toLowerCase()))) {
      const fromName = entry.fields.find((field) => field.kind === 'fromName')?.text;
      if (fromName) hints.push({ kind: 'fromName', text: fromName });
    }
    return hints;
  }

  const activeQuery = $derived(query.trim());
  /** 嵌入会话页搜索行时用它判断“是否已开始输入”：展开动画期间空查询不预建索引。 */
  const hasQuery = $derived(activeQuery !== '');
  /** 按原文缓存的预处理结果：快照更新 / 重建索引时，内容没变的消息直接复用。 */
  const textCache = new Map<string, PreparedSearchText>();
  let searchIndex: SearchIndexEntry<Entry>[] = [];
  let convoIndex: SearchIndexEntry<ConvoRow>[] = [];
  let indexVersion = $state(0);
  let indexing = $state(false);
  let sourceReady = $state(false);
  let hasAnyRecords = $state(false);
  let hasConvos = $state(false);
  let pinyinRunning = $state(false);
  let pendingPinyin = 0;
  let pinyinCursor = 0;
  let convoPendingPinyin = 0;
  let convoPinyinCursor = 0;
  let buildToken = 0;
  let pinyinToken = 0;
  let buildTimer: ReturnType<typeof setTimeout> | undefined;
  let pinyinTimer: ReturnType<typeof setTimeout> | undefined;

  const RECORD_CHUNK = 120;
  const PINYIN_CHUNK = 64;
  const SLICE_MS = 8;

  /** 取消正在进行的建索引 / 拼音补算（重建或卸载时调用）。 */
  function cancelBuildTimers(): void {
    buildToken += 1;
    if (buildTimer !== undefined) {
      clearTimeout(buildTimer);
      buildTimer = undefined;
    }
    pinyinToken += 1;
    if (pinyinTimer !== undefined) {
      clearTimeout(pinyinTimer);
      pinyinTimer = undefined;
    }
  }

  /**
   * 按会话分批构建检索记录 + 懒索引：只在时间片里展开 `searchConvos()` 给出的时间线，
   * 不构造会话列表摘要；每片的新记录立刻交给 `buildLazySearchIndex`（只算小写，不跑拼音）。
   * 整个构建可被下一次重建 / 卸载随时取消，取消后不会继续写入索引。
   */
  function rebuildIndex(scope: string | null): void {
    cancelBuildTimers();
    const token = buildToken;
    pinyinRunning = false;
    pinyinCursor = 0;
    pendingPinyin = 0;
    convoPinyinCursor = 0;
    convoPendingPinyin = 0;
    searchIndex = [];
    convoIndex = [];
    hasConvos = false;
    indexVersion += 1;
    sourceReady = false;

    // 会话分组只属于跨会话全局搜索：按会话列表现有顺序建懒索引（只算小写，拼音按需补算）。
    if (scope === null) {
      const convoRows = chat.convoRows();
      if (convoRows.length > 0) {
        convoIndex = buildLazySearchIndex(
          convoRows.map((row) => ({
            id: row.key,
            text: row.label,
            at: row.at,
            isFile: false,
            payload: row,
          })),
          textCache,
        );
        for (const entry of convoIndex) {
          if (entry.pinyinReady === false) convoPendingPinyin += 1;
        }
        hasConvos = true;
      }
    }

    const sources: ChatSearchConvo[] =
      scope === null
        ? chat.searchConvos()
        : (() => {
            const one = chat.searchConvoOf(scope);
            return one ? [one] : [];
          })();
    let total = 0;
    for (const source of sources) total += source.itemCount;
    hasAnyRecords = total > 0;
    sourceReady = true;
    if (total === 0) {
      indexing = false;
      return;
    }
    indexing = true;

    const records: SearchRecord<Entry>[] = [];
    let sourceIdx = 0;
    let current: ChatSearchConvo | null = null;
    let items: ChatItem[] = [];
    let itemIdx = 0;

    const step = () => {
      buildTimer = undefined;
      if (token !== buildToken) return;
      const started = performance.now();
      do {
        if (!current) {
          if (sourceIdx >= sources.length) {
            indexing = false;
            indexVersion += 1;
            return;
          }
          current = sources[sourceIdx];
          sourceIdx += 1;
          items = current.itemCount > 0 ? current.items() : [];
          itemIdx = 0;
        }
        if (itemIdx >= items.length) {
          current = null;
          continue;
        }
        const end = Math.min(items.length, itemIdx + RECORD_CHUNK);
        const from = records.length;
        for (; itemIdx < end; itemIdx += 1) {
          records.push(makeRecord(current.thread, items[itemIdx], records.length));
        }
        const chunk = buildLazySearchIndex(records, textCache, from, records.length);
        for (const entry of chunk) {
          if (entry.pinyinReady === false) pendingPinyin += 1;
          searchIndex.push(entry);
        }
      } while ((current !== null || sourceIdx < sources.length) && performance.now() - started < SLICE_MS);
      buildTimer = setTimeout(step, 0);
    };
    step();
  }

  function stopPinyin(): void {
    pinyinToken += 1;
    if (pinyinTimer !== undefined) {
      clearTimeout(pinyinTimer);
      pinyinTimer = undefined;
    }
    pinyinRunning = false;
  }

  /** 拉丁字母查询时按时间片补算懒索引里含中文条目的拼音（可随时取消，结果进缓存）。 */
  function startPinyin(): void {
    const total = searchIndex.length;
    const convoTotal = convoIndex.length;
    if (pinyinRunning || (pendingPinyin <= 0 && convoPendingPinyin <= 0)) return;
    pinyinToken += 1;
    const token = pinyinToken;
    pinyinRunning = true;
    const step = () => {
      pinyinTimer = undefined;
      if (token !== pinyinToken) return;
      const started = performance.now();
      do {
        let processed = 0;
        if (pendingPinyin > 0) {
          if (pinyinCursor >= total) {
            pendingPinyin = 0;
          } else {
            const res = prepareSearchPinyinChunk(searchIndex, pinyinCursor, textCache, PINYIN_CHUNK);
            pinyinCursor = res.next;
            if (res.processed > 0) pendingPinyin = Math.max(0, pendingPinyin - res.processed);
            processed += res.processed;
            if (pinyinCursor >= total) pendingPinyin = 0;
          }
        }
        if (convoPendingPinyin > 0) {
          if (convoPinyinCursor >= convoTotal) {
            convoPendingPinyin = 0;
          } else {
            const res = prepareSearchPinyinChunk(convoIndex, convoPinyinCursor, textCache, PINYIN_CHUNK);
            convoPinyinCursor = res.next;
            if (res.processed > 0) convoPendingPinyin = Math.max(0, convoPendingPinyin - res.processed);
            processed += res.processed;
            if (convoPinyinCursor >= convoTotal) convoPendingPinyin = 0;
          }
        }
        if (processed === 0) {
          pendingPinyin = 0;
          convoPendingPinyin = 0;
          break;
        }
      } while ((pendingPinyin > 0 || convoPendingPinyin > 0) && performance.now() - started < SLICE_MS);
      if (pendingPinyin <= 0 && convoPendingPinyin <= 0) {
        pendingPinyin = 0;
        convoPendingPinyin = 0;
        pinyinRunning = false;
        pinyinCursor = total;
        convoPinyinCursor = convoTotal;
        indexVersion += 1;
        return;
      }
      pinyinTimer = setTimeout(step, 0);
    };
    step();
  }

  $effect(() => {
    const scope = convoKey;
    void chat.searchSourceKey();
    void devices.searchSourceKey();
    // 嵌入会话页行内搜索：空 query 时先把索引构建推迟到第一次输入，
    // 避免展开瞬间同步构造 500 条会话/消息索引阻塞首帧；
    // 输入后仍走原有分片构建，结果与匹配口径不变。
    if (embedded && !hasQuery) return;
    untrack(() => rebuildIndex(scope));
    return () => {
      cancelBuildTimers();
    };
  });

  // 只有拉丁字母查询需要拼音；中文查询直接按原文匹配，不补算拼音。
  $effect(() => {
    const q = activeQuery;
    const building = indexing;
    void indexVersion;
    if (building) return;
    if (!queryNeedsPinyin(q)) {
      if (pinyinRunning) stopPinyin();
      return;
    }
    if ((pendingPinyin > 0 || convoPendingPinyin > 0) && !pinyinRunning) startPinyin();
  });

  const filtered = $derived.by((): Entry[] => {
    void indexVersion;
    const hits = filterSearchIndex(searchIndex, activeQuery, { filesOnly });
    return hits.map((entry) => entry.payload);
  });

  const convoFiltered = $derived.by((): ConvoRow[] => {
    void indexVersion;
    if (!isGlobal || filesOnly) return [];
    return filterConvoSearchIndex(convoIndex, activeQuery).map((entry) => entry.payload);
  });
  const convoPage = $derived(paginateSearchResults(convoFiltered, convoLimit));
  const convoShown = $derived(convoPage.shown);
  const convoTotal = $derived(convoPage.total);
  const convoRemaining = $derived(convoPage.remaining);

  const indexingSearch = $derived(indexing && (activeQuery !== '' || filesOnly));

  /**
   * 回车选首条结果：全局模式会话分组优先，其次消息/文件；当前会话模式选首条记录。
   * 内置搜索栏与行内共用搜索行（通过 `submitFirst`）都走这里。
   */
  function pickFirst(): boolean {
    if (isGlobal && !filesOnly && convoFiltered.length > 0) {
      onOpenConvo?.(convoFiltered[0].key);
      return true;
    }
    if (!indexingSearch && filtered.length > 0) {
      onPick(filtered[0].item, filtered[0].convoKey);
      return true;
    }
    return false;
  }

  /** 行内搜索行按下回车时调用（搜索框由 `SectionSearchRow` 持有）。 */
  export function submitFirst(): void {
    pickFirst();
  }
  const pinyinRefining = $derived.by(() => {
    void indexVersion;
    if (indexing || !activeQuery) return false;
    return queryNeedsPinyin(activeQuery) && (pinyinRunning || pendingPinyin > 0 || convoPendingPinyin > 0);
  });

  const page = $derived(paginateSearchResults(filtered, limit));
  const shown = $derived.by(() => {
    const q = activeQuery;
    return page.shown.map((entry) => ({ ...entry, hints: hintsFor(entry, q) }));
  });
  const remaining = $derived(page.remaining);
  const hasRecords = $derived(hasAnyRecords);
  const showConvoGroup = $derived(isGlobal && !filesOnly && activeQuery !== '' && convoTotal > 0);
  const messageSearching = $derived(indexingSearch || (pinyinRefining && filtered.length === 0));
  const countLabel = $derived.by(() => {
    if (!isGlobal && !thread) return '';
    if (indexingSearch) return '';
    if (!activeQuery) return filesOnly ? t('{n} 条文件传输记录', { n: filtered.length }) : '';
    if (isGlobal) return t('找到 {n} 项', { n: convoTotal + filtered.length });
    return t('找到 {n} 条', { n: filtered.length });
  });

  $effect(() => {
    void query;
    void filesOnly;
    void convoKey;
    limit = PAGE;
    convoLimit = PAGE;
  });

  onMount(() => {
    if (embedded) return;
    requestAnimationFrame(() => inputEl?.focus({ preventScroll: true }));
  });

  function clearQuery(): void {
    query = '';
    inputEl?.focus({ preventScroll: true });
  }

  function when(at: number): string {
    return `${chat.dayLabel(at)} ${chat.clock(at)}`;
  }

  function convoKindLabel(row: ConvoRow): string {
    if (row.mode === 'broadcast') return t('群发');
    if (row.mode === 'group') return t('群聊');
    if (isLocalSendConvo(row)) return 'LocalSend';
    return t('私聊');
  }

  /** 把会话名按查询字面命中切成高亮片段（纯文本插值，不拼 HTML）。 */
  function highlightParts(text: string, rawQuery: string): { text: string; hit: boolean }[] {
    const needle = rawQuery.trim().toLowerCase();
    if (!needle) return [{ text, hit: false }];
    const lower = text.toLowerCase();
    const parts: { text: string; hit: boolean }[] = [];
    let start = 0;
    let idx = lower.indexOf(needle);
    while (idx !== -1) {
      if (idx > start) parts.push({ text: text.slice(start, idx), hit: false });
      parts.push({ text: text.slice(idx, idx + needle.length), hit: true });
      start = idx + needle.length;
      idx = lower.indexOf(needle, start);
    }
    if (start < text.length) parts.push({ text: text.slice(start), hit: false });
    return parts.length > 0 ? parts : [{ text, hit: false }];
  }
</script>

<div class="cs-root">
  {#if !isGlobal && !thread}
    <div class="cs-empty">
      <EmptyState icon="chat" title={t('会话已不存在')} framed={false} compact />
    </div>
  {:else}
    {#if !embedded}
      <div class="cs-searchbar" class:has-query={query}>
        <span class="cs-search-ic" aria-hidden="true"><Icon name="search" /></span>
        <input
          id="chatSearchInput"
          class="cs-input"
          type="search"
          bind:value={query}
          bind:this={inputEl}
          placeholder={isGlobal ? t('搜索会话或聊天记录') : t('搜索消息、文件名或发言人')}
          aria-label={isGlobal ? t('搜索会话或聊天记录') : t('搜索聊天记录')}
          autocomplete="off"
          autocapitalize="off"
          spellcheck="false"
          enterkeyhint="search"
          onkeydown={(e) => {
            if (e.isComposing || e.keyCode === 229) return;
            if (e.key !== 'Enter') return;
            if (pickFirst()) e.preventDefault();
          }}
        />
        {#if query}
          <button class="cs-clear" type="button" aria-label={t('清除搜索')} title={t('清除搜索')} onclick={clearQuery}>
            <Icon name="x" />
          </button>
        {/if}
      </div>
    {/if}

    <p class="cs-scope">{t('仅搜索本机保留的聊天记录')}</p>

    <div class="cs-tools">
      <button
        class="cs-filter"
        class:on={filesOnly}
        type="button"
        aria-pressed={filesOnly}
        onclick={() => (filesOnly = !filesOnly)}
      >
        <Icon name="file" />
        <span>{t('只显示文件传输记录')}</span>
      </button>
      {#if countLabel}<span class="cs-count">{countLabel}</span>{/if}
    </div>

    <div class="cs-results">
      {#if !activeQuery && !filesOnly}
        <div class="cs-empty">
          {#if !sourceReady}
            <EmptyState icon="search" title={t('正在搜索…')} framed={false} compact />
          {:else if isGlobal && !hasRecords && !hasConvos}
            <EmptyState
              icon="chat"
              title={t('还没有可搜索的会话或聊天记录')}
              sub={t('有会话、消息或文件传输后，就可以在这里查找。')}
              framed={false}
              compact
            />
          {:else}
            <EmptyState
              icon="search"
              title={isGlobal ? t('输入关键字搜索会话或聊天记录') : t('输入关键字开始搜索')}
              sub={isGlobal
                ? t('搜索范围包括会话名称、消息文字、文件名和发言人；打开「只显示文件传输记录」可只看文件传输记录。')
                : t('搜索范围包括消息文字、文件名和发言人；打开「只显示文件传输记录」可只看文件传输记录。')}
              framed={false}
              compact
            />
          {/if}
        </div>
      {:else}
        {#if showConvoGroup}
          <section class="cs-group cs-convo-group" aria-label={t('会话')}>
            <div class="cs-group-head">
              <span>{t('会话')}</span>
              <span class="cs-group-num num">{t('{n} 个', { n: convoTotal })}</span>
            </div>
            <div class="cs-list">
              {#each convoShown as row (row.key)}
                {@const avatarTone = convoAvatarTone(row)}
                <button class="cs-row cs-convo-row" type="button" onclick={() => onOpenConvo?.(row.key)}>
                  {#if row.mode === 'broadcast'}
                    <span class="cs-ico cs-convo-av bc"><Icon name="bc" /></span>
                  {:else if row.mode === 'group'}
                    <span class="cs-ico cs-convo-av group"><Icon name="group" /></span>
                  {:else}
                    <span class="cs-ico cs-convo-av tone-{avatarTone ?? 'unbound'}">{row.initial}</span>
                  {/if}
                  <span class="cs-main">
                    <span class="cs-top">
                      <span class="cs-who cs-convo-name">
                        {#each highlightParts(row.label, activeQuery) as part, i (i)}
                          {#if part.hit}<mark class="cs-mark">{part.text}</mark>{:else}{part.text}{/if}
                        {/each}
                      </span>
                      <span class="cs-kind">{convoKindLabel(row)}</span>
                      {#if row.time}<time class="cs-time">{row.time}</time>{/if}
                    </span>
                    <span class="cs-convo-sub" class:is-draft={row.draft}>{row.sub}</span>
                  </span>
                </button>
              {/each}
            </div>
            {#if convoRemaining > 0}
              <div class="cs-more">
                <button class="btn btn-ghost btn-sm" type="button" onclick={() => (convoLimit += PAGE)}>
                  {t('显示更多（还有 {n} 项）', { n: convoRemaining })}
                </button>
              </div>
            {/if}
          </section>
        {/if}
        {#if messageSearching && !showConvoGroup}
          <div class="cs-empty">
            <EmptyState icon="search" title={t('正在搜索…')} framed={false} compact />
          </div>
        {:else}
          {#if showConvoGroup && (indexingSearch || pinyinRefining)}
            <div class="cs-refine">{indexingSearch ? t('正在搜索…') : t('正在补全拼音匹配…')}</div>
          {:else if !showConvoGroup && pinyinRefining}
            <div class="cs-refine">{t('正在补全拼音匹配…')}</div>
          {/if}
          {#if filtered.length > 0}
            <div class="cs-list">
              {#each shown as entry (entry.key)}
                <button class="cs-row" type="button" onclick={() => onPick(entry.item, entry.convoKey)}>
                  <span class="cs-ico" class:folder={entry.kind === 'folder'}>
                    {#if entry.isFile}
                      <FileIcon
                        name={entry.item.name ?? ''}
                        isDir={entry.item.kind === 'file' && entry.item.isDir}
                        size="calc(18 * var(--cs-u))"
                      />
                    {:else if entry.kind === 'image'}
                      <Icon name="image" />
                    {:else}
                      <Icon name="chat" />
                    {/if}
                  </span>
                  <span class="cs-main">
                    <span class="cs-top">
                      <span class="cs-who" class:cs-convo={isGlobal}>{isGlobal ? entry.convoTitle : entry.who}</span>
                      <span class="cs-kind">{entry.label}</span>
                      <time class="cs-time">{when(entry.at)}</time>
                    </span>
                    <span
                      class="cs-body"
                      class:is-file={entry.isFile}
                      class:is-image={entry.kind === 'image'}
                    >{entry.body}</span>
                    {#if entry.hints.length > 0}
                      <span class="cs-hints">
                        {#each entry.hints as hint (hint.kind)}
                          <span class="cs-hint">
                            {hint.kind === 'quote'
                              ? t('引用内容：{text}', { text: hint.text })
                              : t('原设备名：{text}', { text: hint.text })}
                          </span>
                        {/each}
                      </span>
                    {/if}
                    {#if isGlobal}
                      <span class="cs-sub">
                        <span class="cs-from">{entry.who}</span>
                        {#if entry.size}<span class="cs-size">{entry.size}</span>{/if}
                      </span>
                    {:else if entry.size}
                      <span class="cs-size">{entry.size}</span>
                    {/if}
                  </span>
                </button>
              {/each}
            </div>
            {#if remaining > 0}
              <div class="cs-more">
                <button class="btn btn-ghost btn-sm" type="button" onclick={() => (limit += PAGE)}>
                  {t('显示更多（还有 {n} 项）', { n: remaining })}
                </button>
              </div>
            {/if}
          {:else if !showConvoGroup}
            <div class="cs-empty">
              {#if filesOnly && !activeQuery}
                <EmptyState icon="file" title={t('还没有文件传输记录')} framed={false} compact />
              {:else}
                <EmptyState
                  icon="search"
                  title={isGlobal
                    ? t('没有匹配「{query}」的会话或记录', { query: activeQuery })
                    : t('没有匹配「{query}」的记录', { query: activeQuery })}
                  framed={false}
                  compact
                />
              {/if}
            </div>
          {/if}
        {/if}
      {/if}
    </div>
  {/if}
</div>

<style>
  .cs-root {
    --cs-u: var(--u, 1px);
    flex: 1;
    min-height: 0;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: calc(12 * var(--cs-u));
  }
  .cs-searchbar {
    position: relative;
    flex: none;
    display: flex;
    align-items: center;
    min-width: 0;
  }
  .cs-search-ic {
    position: absolute;
    left: calc(12 * var(--cs-u));
    top: 50%;
    transform: translateY(-50%);
    display: grid;
    place-items: center;
    color: var(--muted);
    pointer-events: none;
  }
  .cs-search-ic :global(.ic) {
    width: calc(16 * var(--cs-u));
    height: calc(16 * var(--cs-u));
  }
  /* 与行内搜索框（.ua-dev-search-input / .dev-search-input）同一规范：
     高 32、圆角 8、字号 12（--fs-caption）、行高 18、垂直内边距 7（7 + 18 + 7 = 32，
     文字中心与框中心重合）；1px 描边用 inset box-shadow 不占盒高。 */
  .cs-input {
    width: 100%;
    min-width: 0;
    height: calc(32 * var(--cs-u));
    margin: 0;
    padding: calc(7 * var(--cs-u)) calc(12 * var(--cs-u)) calc(7 * var(--cs-u)) calc(35 * var(--cs-u));
    border: 0;
    border-radius: calc(8 * var(--cs-u));
    background: var(--surface);
    box-shadow: inset 0 0 0 1px var(--border);
    color: var(--fg);
    font-family: var(--font-body);
    font-size: var(--fs-caption);
    font-weight: var(--fw-regular);
    line-height: var(--lh-title);
    letter-spacing: var(--ls-none);
    outline: none;
    -webkit-appearance: none;
    appearance: none;
  }
  .cs-searchbar.has-query .cs-input {
    padding-right: calc(40 * var(--cs-u));
  }
  .cs-input::placeholder { color: var(--muted); opacity: 1; }
  .cs-input:focus {
    box-shadow: inset 0 0 0 1px var(--accent), 0 0 0 calc(2 * var(--cs-u)) var(--accent-soft);
  }
  .cs-input::-webkit-search-cancel-button,
  .cs-input::-webkit-search-decoration {
    -webkit-appearance: none;
    appearance: none;
    display: none;
  }
  .cs-clear {
    position: absolute;
    right: calc(5 * var(--cs-u));
    top: 50%;
    transform: translateY(-50%);
    width: calc(28 * var(--cs-u));
    height: calc(28 * var(--cs-u));
    display: grid;
    place-items: center;
    border-radius: 50%;
    color: var(--muted);
  }
  /* 视觉 28u 保持轻量：透明层向右贴齐输入框边缘、向左/上下各让出 8u，凑成 44×44 触达区。 */
  .cs-clear::before {
    content: "";
    position: absolute;
    top: calc(-8 * var(--cs-u));
    right: calc(-5 * var(--cs-u));
    bottom: calc(-8 * var(--cs-u));
    left: calc(-11 * var(--cs-u));
  }
  .cs-clear:hover { background: var(--fg-soft); color: var(--fg); }
  .cs-clear:focus-visible { outline: 2px solid var(--accent); outline-offset: -2px; }
  .cs-clear :global(.ic) {
    width: calc(14 * var(--cs-u));
    height: calc(14 * var(--cs-u));
  }
  .cs-scope {
    flex: none;
    margin: 0;
    color: var(--muted);
    font-size: var(--fs-caption);
    line-height: var(--lh-title);
  }
  .cs-tools {
    flex: none;
    display: flex;
    align-items: center;
    gap: calc(8 * var(--cs-u));
    min-height: calc(28 * var(--cs-u));
  }
  .cs-filter {
    position: relative;
    display: inline-flex;
    align-items: center;
    gap: calc(6 * var(--cs-u));
    height: calc(28 * var(--cs-u));
    padding: 0 calc(10 * var(--cs-u));
    border: 1px solid var(--border);
    border-radius: var(--radius-pill);
    background: var(--surface);
    color: var(--muted);
    font-family: var(--font-body);
    font-size: var(--fs-caption);
    font-weight: var(--fw-medium);
    line-height: 1;
    white-space: nowrap;
    cursor: pointer;
  }
  .cs-filter::before {
    content: "";
    position: absolute;
    top: calc(-8 * var(--cs-u));
    right: 0;
    bottom: calc(-8 * var(--cs-u));
    left: 0;
  }
  .cs-filter:hover { background: var(--fg-soft); color: var(--fg); }
  .cs-filter:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
  .cs-filter.on {
    background: var(--accent-soft);
    border-color: var(--accent);
    color: var(--accent-deep);
    font-weight: var(--fw-semibold);
  }
  .cs-filter :global(.ic) {
    width: calc(13 * var(--cs-u));
    height: calc(13 * var(--cs-u));
  }
  .cs-count {
    margin-left: auto;
    min-width: 0;
    color: var(--muted);
    font-size: var(--fs-caption);
    line-height: var(--lh-title);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .cs-results {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    overscroll-behavior: contain;
    scrollbar-width: thin;
  }
  .cs-group {
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
  .cs-convo-group:not(:last-child) {
    margin-bottom: calc(12 * var(--cs-u));
  }
  .cs-group-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: calc(8 * var(--cs-u));
    min-width: 0;
    padding: 0 calc(2 * var(--cs-u)) calc(6 * var(--cs-u));
    color: var(--muted);
    font-size: var(--fs-caption);
    font-weight: var(--fw-semibold);
    line-height: var(--lh-title);
    letter-spacing: var(--ls-wide);
  }
  .cs-group-head > span:first-child {
    min-width: 0;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .cs-group-num {
    flex: none;
    color: var(--dim);
    font-family: var(--font-body);
    font-size: var(--fs-caption);
    font-weight: var(--fw-regular);
    letter-spacing: var(--ls-none);
  }
  .cs-empty {
    padding: 0;
  }
  .cs-refine {
    flex: none;
    padding: 0 0 calc(8 * var(--cs-u));
    color: var(--muted);
    font-size: var(--fs-caption);
    line-height: var(--lh-title);
  }
  .cs-list {
    border: 1px solid var(--border);
    border-radius: calc(15 * var(--cs-u));
    background: var(--surface);
    overflow: hidden;
  }
  .cs-row {
    display: flex;
    align-items: flex-start;
    gap: calc(10 * var(--cs-u));
    width: 100%;
    padding: calc(10 * var(--cs-u)) calc(12 * var(--cs-u));
    border: 0;
    background: transparent;
    color: inherit;
    text-align: left;
    cursor: pointer;
  }
  .cs-row + .cs-row { border-top: 1px solid var(--line-soft); }
  .cs-row:hover { background: var(--fg-soft); }
  .cs-row:focus-visible { outline: 2px solid var(--accent); outline-offset: -2px; }
  .cs-ico {
    flex: none;
    width: calc(30 * var(--cs-u));
    height: calc(30 * var(--cs-u));
    border-radius: calc(9 * var(--cs-u));
    display: grid;
    place-items: center;
    background: var(--surface-2);
    color: var(--muted);
  }
  .cs-ico.folder { background: var(--warn-soft, var(--surface-2)); color: var(--warn); }
  .cs-ico :global(.ic) {
    width: calc(16 * var(--cs-u));
    height: calc(16 * var(--cs-u));
  }
  .cs-ico :global(.f-icon),
  .cs-ico :global(.f-icon svg) {
    width: calc(17 * var(--cs-u));
    height: calc(17 * var(--cs-u));
  }
  .cs-main {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: calc(2 * var(--cs-u));
  }
  .cs-top {
    display: flex;
    align-items: center;
    gap: calc(6 * var(--cs-u));
    min-width: 0;
    line-height: var(--lh-title);
  }
  .cs-who {
    min-width: 0;
    color: var(--fg);
    font-size: var(--fs-sm);
    font-weight: var(--fw-semibold);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .cs-mark {
    background: var(--accent-soft);
    color: var(--accent-deep);
    border-radius: calc(3 * var(--cs-u));
    padding: 0 calc(1 * var(--cs-u));
  }
  .cs-convo-row {
    align-items: center;
  }
  .cs-convo-av {
    font-family: var(--font-display);
    font-size: var(--fs-label);
    font-weight: var(--fw-bold);
    line-height: 1;
  }
  .cs-convo-av.group {
    background: var(--accent-soft);
    color: var(--accent-deep);
  }
  .cs-convo-av.bc {
    background: var(--bc-soft);
    color: var(--bc);
  }
  .cs-convo-av.tone-live {
    background: var(--violet-soft);
    color: var(--violet);
  }
  .cs-convo-av.tone-paired {
    background: var(--accent-soft);
    color: var(--accent-deep);
  }
  .cs-convo-av.tone-unbound {
    background: var(--bc-soft);
    color: var(--bc);
  }
  .cs-convo-av.tone-retrying {
    background: var(--warn-soft);
    color: var(--warn-deep);
  }
  .cs-convo-av.tone-repair {
    background: var(--danger-soft);
    color: var(--danger-deep);
  }
  .cs-convo-av.tone-localsend {
    background: var(--ok-soft);
    color: var(--ok-deep);
  }
  .cs-convo-av.tone-offline {
    background: var(--surface-3);
    color: var(--muted);
  }
  .cs-convo-sub {
    display: block;
    min-width: 0;
    color: var(--muted);
    font-size: var(--fs-micro);
    line-height: var(--lh-title);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .cs-convo-sub.is-draft {
    color: var(--accent-deep);
  }
  .cs-kind {
    flex: none;
    display: inline-flex;
    align-items: center;
    height: calc(17 * var(--cs-u));
    padding: 0 calc(5 * var(--cs-u));
    border-radius: 999px;
    background: var(--surface-2);
    color: var(--muted);
    font-size: var(--fs-micro);
    font-weight: var(--fw-medium);
    line-height: 1;
    white-space: nowrap;
  }
  .cs-time {
    flex: none;
    margin-left: auto;
    color: var(--muted);
    font-family: var(--font-mono);
    font-variant-numeric: tabular-nums;
    font-size: var(--fs-micro);
    line-height: var(--lh-title);
    white-space: nowrap;
  }
  .cs-body {
    display: -webkit-box;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    overflow: hidden;
    color: var(--fg);
    font-size: var(--fs-sm);
    line-height: var(--lh-title);
    overflow-wrap: anywhere;
    white-space: pre-wrap;
  }
  .cs-body.is-file,
  .cs-body.is-image {
    display: block;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .cs-refine + .cs-list {
    margin-top: calc(2 * var(--cs-u));
  }
  .cs-hints {
    display: flex;
    flex-direction: column;
    gap: calc(1 * var(--cs-u));
    min-width: 0;
  }
  .cs-hint {
    display: block;
    min-width: 0;
    color: var(--muted);
    font-size: var(--fs-micro);
    line-height: var(--lh-title);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .cs-convo { color: var(--fg); }
  .cs-sub {
    display: flex;
    align-items: center;
    gap: calc(6 * var(--cs-u));
    min-width: 0;
    color: var(--muted);
    font-size: var(--fs-micro);
    line-height: var(--lh-title);
  }
  .cs-from {
    min-width: 0;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .cs-size {
    flex: none;
    color: var(--muted);
    font-family: var(--font-mono);
    font-size: var(--fs-micro);
    line-height: var(--lh-title);
  }
  .cs-more {
    display: flex;
    justify-content: center;
    padding-top: calc(12 * var(--cs-u));
  }
</style>
