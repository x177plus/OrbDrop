<script lang="ts">
  import type { Snippet } from 'svelte';
  import FileIcon from '$lib/components/FileIcon.svelte';
  import { t } from '$lib/i18n.svelte';
  import { LIST_PAGE_SIZE } from '$lib/listPage';
  import { autoMore } from '$lib/treePage';
  import { roving } from '$lib/roving';
  import type { FileSearchResult } from '$lib/fileSearch';

  let {
    mobile = false,
    variant,
    query,
    results,
    searching,
    entryLimitReached,
    matchLimitReached,
    onActivate,
    empty,
  }: {
    mobile?: boolean;
    variant: 'inbox' | 'local' | 'browse';
    query: string;
    results: readonly FileSearchResult[];
    searching: boolean;
    entryLimitReached: boolean;
    matchLimitReached: boolean;
    onActivate: (result: FileSearchResult) => void;
    /** 遍历结束且无任何匹配时展示的空结果态（由各页签提供，保持原有文案与「清除搜索」）。 */
    empty?: Snippet;
  } = $props();

  let visible = $state(LIST_PAGE_SIZE);
  $effect(() => {
    void query;
    visible = LIST_PAGE_SIZE;
  });

  const shown = $derived(results.slice(0, visible));
  const remaining = $derived(Math.max(0, results.length - visible));
  const partialText = $derived(
    matchLimitReached
      ? t('结果较多，仅显示前 {n} 项', { n: results.length })
      : entryLimitReached
        ? t('只搜索了部分目录')
        : '',
  );

  function subLine(result: FileSearchResult): string {
    if (!result.meta) return result.location;
    return result.location ? `${result.location} · ${result.meta}` : result.meta;
  }

  function showMore(): void {
    visible = Math.min(results.length, visible + LIST_PAGE_SIZE);
  }
</script>

{#if searching || partialText}
  <div
    class={mobile ? 'file-search-status' : 'ua-file-search-status'}
    class:is-partial={!searching && !!partialText}
    role="status"
    aria-live="polite"
  >
    {searching ? t('正在搜索…') : partialText}
  </div>
{/if}

{#if results.length === 0 && !searching}
  {@render empty?.()}
{:else if results.length > 0}
{#if mobile}
  {#if variant === 'inbox'}
    <div class="card list">
      {#each shown as result (result.key)}
        <div class="inbox-node">
          <button
            class="frow inbox-row"
            type="button"
            disabled={result.disabled}
            title={result.disabled ? result.disabledTitle : result.location}
            onclick={() => onActivate(result)}
          >
            <span class="inbox-chev" aria-hidden="true"></span>
            <span class="ftile material" class:folder={result.isDir}>
              <FileIcon
                name={result.name}
                isDir={result.isDir}
                path={result.thumbPath ?? ''}
                version={result.thumbVersion ?? ''}
                size="calc(21 * var(--u))"
              />
            </span>
            <span class="fmain">
              <span class="fname2">{result.name}</span>
              <span class="fmeta">{subLine(result)}</span>
            </span>
          </button>
        </div>
      {/each}
      {#if remaining > 0}
        <div class="list-more">
          <button class="btn btn-ghost btn-sm tree-more-btn" type="button" use:autoMore onclick={showMore}>
            {t('显示更多（还有 {n} 项）', { n: remaining })}
          </button>
        </div>
      {/if}
    </div>
  {:else if variant === 'local'}
    <div class="card list" role="list">
      {#each shown as result (result.key)}
        <div class="litem" role="listitem">
          <div class="lrow">
            <button
              class="lmain"
              type="button"
              disabled={result.disabled}
              title={result.disabled ? result.disabledTitle : result.location}
              onclick={() => onActivate(result)}
            >
              <span class="chev" aria-hidden="true"></span>
              <span class="ftile material" class:folder={result.isDir}>
                <FileIcon name={result.name} isDir={result.isDir} size="calc(21 * var(--u))" />
              </span>
              <span class="fmain">
                <span class="lname-row">
                  <span class="fname2">{result.name}</span>
                </span>
                <span class="fmeta">{subLine(result)}</span>
              </span>
            </button>
          </div>
        </div>
      {/each}
      {#if remaining > 0}
        <div class="list-more">
          <button class="btn btn-ghost btn-sm tree-more-btn" type="button" use:autoMore onclick={showMore}>
            {t('显示更多（还有 {n} 项）', { n: remaining })}
          </button>
        </div>
      {/if}
    </div>
  {:else}
    <div class="card list">
      {#each shown as result (result.key)}
        <div class="noderow" class:is-unavailable={result.unavailable}>
          {#if result.disabled}
            <div class="node root is-static" title={result.disabledTitle ?? result.location}>
              <span class="chev" aria-hidden="true"></span>
              <span class="ntile material" class:folder={result.isDir}>
                <FileIcon name={result.name} isDir={result.isDir} size="calc(20 * var(--u))" />
              </span>
              <span class="fmain">
                <span class="fname2">{result.name}</span>
                <span class="fmeta">{subLine(result)}</span>
              </span>
            </div>
          {:else}
            <button
              class="node root"
              type="button"
              title={result.location}
              onclick={() => onActivate(result)}
            >
              <span class="chev" aria-hidden="true"></span>
              <span class="ntile material" class:folder={result.isDir}>
                <FileIcon name={result.name} isDir={result.isDir} size="calc(20 * var(--u))" />
              </span>
              <span class="fmain">
                <span class="fname2">{result.name}</span>
                <span class="fmeta">{subLine(result)}</span>
              </span>
            </button>
          {/if}
        </div>
      {/each}
      {#if remaining > 0}
        <div class="list-more">
          <button class="btn btn-ghost btn-sm tree-more-btn" type="button" use:autoMore onclick={showMore}>
            {t('显示更多（还有 {n} 项）', { n: remaining })}
          </button>
        </div>
      {/if}
    </div>
  {/if}
{:else if variant === 'inbox'}
  <div class="ua-card ua-list ua-search-results" use:roving={{ mode: 'list' }}>
    {#each shown as result (result.key)}
      <div class="ua-received ua-inbox-node ua-search-hit" class:is-unavailable={result.unavailable}>
        <button
          class="row-open"
          type="button"
          data-roving-row
          data-roving-level="0"
          disabled={result.disabled}
          title={result.disabled ? result.disabledTitle : result.location}
          onclick={() => onActivate(result)}
        >
          <span class="ua-filetile material" class:folder={result.isDir}>
            <FileIcon
              name={result.name}
              isDir={result.isDir}
              size={20}
              path={result.thumbPath ?? ''}
              version={result.thumbVersion ?? ''}
            />
          </span>
          <span class="ua-rowmain">
            <span class="ua-rowtitle">{result.name}</span>
            <span class="ua-rowsub">{subLine(result)}</span>
          </span>
        </button>
      </div>
    {/each}
    {#if remaining > 0}
      <div class="list-more">
        <button class="btn btn-ghost btn-sm tree-more-btn" type="button" use:autoMore onclick={showMore}>
          {t('显示更多（还有 {n} 项）', { n: remaining })}
        </button>
      </div>
    {/if}
  </div>
{:else if variant === 'local'}
  <ul class="ua-card ua-list ua-share-list ua-search-results" use:roving={{ mode: 'list' }}>
    {#each shown as result (result.key)}
      <li class="share-item ua-share-item ua-search-hit">
        <div class="ua-share-row ua-search-hit-row">
          <button
            class="row-open"
            type="button"
            data-roving-row
            data-roving-level="0"
            disabled={result.disabled}
            title={result.disabled ? result.disabledTitle : result.location}
            onclick={() => onActivate(result)}
          >
            <span class="ua-filetile material" class:folder={result.isDir}>
              <FileIcon name={result.name} isDir={result.isDir} size={20} />
            </span>
            <span class="ua-rowmain">
              <span class="ua-rowtitle">
                <span class="ua-rowtitle-text">{result.name}</span>
              </span>
              <span class="ua-rowsub">{subLine(result)}</span>
            </span>
          </button>
        </div>
      </li>
    {/each}
    {#if remaining > 0}
      <li class="list-more">
        <button class="btn btn-ghost btn-sm tree-more-btn" type="button" use:autoMore onclick={showMore}>
          {t('显示更多（还有 {n} 项）', { n: remaining })}
        </button>
      </li>
    {/if}
  </ul>
{:else}
  <ul class="share-list ua-search-results" use:roving={{ mode: 'list' }}>
    {#each shown as result (result.key)}
      <li
        class="share-item ua-search-hit"
        class:folder={result.isDir}
        class:is-unavailable={result.unavailable}
      >
        <div class="share-row ua-search-hit-row">
          <button
            class="row-open"
            type="button"
            data-roving-row
            data-roving-level="0"
            disabled={result.disabled}
            title={result.disabled ? result.disabledTitle : result.location}
            onclick={() => onActivate(result)}
          >
            <span class="f-icon material" class:folder={result.isDir} class:is-unavailable={result.unavailable}>
              <FileIcon name={result.name} isDir={result.isDir} size={20} />
            </span>
            <span class="s-main">
              <span class="s-name">{result.name}</span>
              <span class="s-meta"><span>{subLine(result)}</span></span>
            </span>
          </button>
        </div>
      </li>
    {/each}
    {#if remaining > 0}
      <li class="list-more">
        <button class="btn btn-ghost btn-sm tree-more-btn" type="button" use:autoMore onclick={showMore}>
          {t('显示更多（还有 {n} 项）', { n: remaining })}
        </button>
      </li>
    {/if}
  </ul>
{/if}
{/if}
