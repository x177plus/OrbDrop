import {
  SEARCH_DEBOUNCE_MS,
  runRecursiveSearch,
  type RecursiveSearchHit,
  type SearchDirEntry,
  type SearchRoot,
} from './fileSearch';

export interface RecursiveSearchOptions {
  /** 当前搜索词（响应式 getter）。 */
  query: () => string;
  /** 当前页签是否处于激活状态（移动端切段 / 卸载时取消遍历）；缺省恒为 true。 */
  active?: () => boolean;
  /** 目录根列表（响应式 getter，遍历开始时读取）。 */
  roots: () => readonly SearchRoot[];
  /** 并发数，默认 3。 */
  concurrency?: number;
  /** 访问条目上限，默认 3000。 */
  maxEntries?: number;
  /** 最大深度，默认 10。 */
  maxDepth?: number;
  /** 命中上限，默认 500。 */
  maxMatches?: number;
  /** 单个目录请求超时（ms），0 = 不超时。 */
  timeoutMs?: number;
  /** 输入防抖（ms），默认 200。 */
  debounceMs?: number;
}

export interface RecursiveSearchController {
  /** 当前 query 对应的递归命中（query 变化那一刻起旧结果立即不可见）。 */
  readonly hits: RecursiveSearchHit[];
  /** 当前 query 的遍历是否仍在进行（含输入防抖期）。 */
  readonly searching: boolean;
  readonly entryLimitReached: boolean;
  readonly matchLimitReached: boolean;
  readonly matchLimit: number;
}

/**
 * 递归目录搜索的响应式控制器（桌面三页签与移动 FilesTab 共用）。
 *
 * - 输入防抖 200ms 后才开始遍历；query 变化 / 清空 / 收起、页签失活、组件卸载都会
 *   `abort()` 当前 AbortController 并递增 generation，迟到的进度与结果全部丢弃。
 * - 按目录缓存本次搜索会话内的列举结果（query 变化时复用；query 清空 / 失活 / 卸载时清零），
 *   避免同一目录在连续按键时反复请求，也不碰树视图的 `treeCache`。
 * - 失败请求不写缓存；单个目录失败由 `runRecursiveSearch` 跳过。
 */
export function createRecursiveSearch(options: RecursiveSearchOptions): RecursiveSearchController {
  const debounceMs = options.debounceMs ?? SEARCH_DEBOUNCE_MS;
  const maxMatches = options.maxMatches ?? 500;

  let rawHits = $state<RecursiveSearchHit[]>([]);
  let hitsQuery = $state('');
  let phase = $state<'idle' | 'running' | 'done'>('idle');
  let phaseQuery = $state('');
  let entryLimited = $state(false);
  let matchLimited = $state(false);

  let generation = 0;
  let timer: ReturnType<typeof setTimeout> | null = null;
  let abortController: AbortController | null = null;
  const dirCache = new Map<string, Promise<SearchDirEntry[]>>();

  const queryNow = $derived(options.query().trim());
  const enabledNow = $derived(options.active ? options.active() : true);

  const searching = $derived(
    !!queryNow && enabledNow && (phaseQuery !== queryNow || phase === 'running'),
  );
  const hits = $derived(hitsQuery === queryNow && enabledNow ? rawHits : []);
  const entryLimitReached = $derived(
    phase === 'done' && phaseQuery === queryNow && enabledNow && entryLimited,
  );
  const matchLimitReached = $derived(
    phase === 'done' && phaseQuery === queryNow && enabledNow && matchLimited,
  );

  function cancelPending(): void {
    if (timer !== null) {
      clearTimeout(timer);
      timer = null;
    }
    if (abortController) {
      abortController.abort();
      abortController = null;
    }
  }

  function resetState(): void {
    rawHits = [];
    hitsQuery = '';
    phase = 'idle';
    phaseQuery = '';
    entryLimited = false;
    matchLimited = false;
  }

  function cachedLoader(root: SearchRoot): (path: string) => Promise<SearchDirEntry[]> {
    return (path: string) => {
      const key = `${root.id}\u0000${path}`;
      const hit = dirCache.get(key);
      if (hit) return hit;
      const request = Promise.resolve().then(() => root.load(path));
      dirCache.set(key, request);
      request.catch(() => {
        if (dirCache.get(key) === request) dirCache.delete(key);
      });
      return request;
    };
  }

  $effect(() => {
    const q = queryNow;
    const enabled = enabledNow;
    if (!q || !enabled) {
      cancelPending();
      generation += 1;
      dirCache.clear();
      resetState();
      return;
    }

    // 读取 roots 建立响应式依赖：共享项清单 / 收件索引刷新后自动重算。
    const rootsSnapshot = options.roots();
    cancelPending();
    const gen = ++generation;
    phase = 'running';
    phaseQuery = q;
    hitsQuery = q;
    rawHits = [];
    entryLimited = false;
    matchLimited = false;

    const roots: SearchRoot[] = rootsSnapshot.map((root) => ({
      ...root,
      load: cachedLoader(root),
    }));

    timer = setTimeout(() => {
      timer = null;
      if (gen !== generation) return;
      const controller = new AbortController();
      abortController = controller;
      const seen = new Set<string>();

      const appendHits = (batch: readonly RecursiveSearchHit[]): void => {
        if (gen !== generation || controller.signal.aborted) return;
        const next = rawHits.slice();
        for (const hit of batch) {
          if (seen.has(hit.key)) continue;
          seen.add(hit.key);
          next.push(hit);
        }
        rawHits = next;
      };

      void runRecursiveSearch({
        query: q,
        roots,
        concurrency: options.concurrency ?? 3,
        maxEntries: options.maxEntries ?? 3000,
        maxDepth: options.maxDepth ?? 10,
        maxMatches,
        timeoutMs: options.timeoutMs ?? 0,
        signal: controller.signal,
        onProgress: (batch) => {
          if (gen !== generation || controller.signal.aborted) return;
          appendHits(batch);
        },
      })
        .then((result) => {
          if (gen !== generation || controller.signal.aborted) return;
          appendHits(result.hits);
          entryLimited = result.entryLimitReached;
          matchLimited = result.matchLimitReached;
          phase = 'done';
          phaseQuery = q;
          if (abortController === controller) abortController = null;
        })
        .catch(() => {
          if (gen !== generation) return;
          phase = 'done';
          phaseQuery = q;
          if (abortController === controller) abortController = null;
        });
    }, debounceMs);

    return () => {
      if (timer !== null) {
        clearTimeout(timer);
        timer = null;
      }
      if (gen === generation) generation += 1;
      if (abortController) {
        abortController.abort();
        abortController = null;
      }
    };
  });

  // 组件卸载：释放计时器、终止在途请求并清空目录缓存。
  $effect(() => () => {
    cancelPending();
    dirCache.clear();
    generation += 1;
  });

  return {
    get hits() {
      return hits;
    },
    get searching() {
      return searching;
    },
    get entryLimitReached() {
      return entryLimitReached;
    },
    get matchLimitReached() {
      return matchLimitReached;
    },
    get matchLimit() {
      return maxMatches;
    },
  };
}
