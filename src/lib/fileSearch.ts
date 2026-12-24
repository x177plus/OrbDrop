import { joinSearchText, matchesSearch } from './search';

/** 搜索输入防抖：停止输入后再开始/重算递归遍历。 */
export const SEARCH_DEBOUNCE_MS = 200;

/** 递归遍历的一层目录子项（由各页签加载器把各自 API 的结构规整成这一份）。 */
export interface SearchDirEntry {
  name: string;
  isDir: boolean;
  size?: number;
  modified?: number | string;
  /** 目录继续下钻时传给 loader 的路径（目录必填；缺省用父路径 + '/' + name）。 */
  dirPath?: string;
  /** 去重键；缺省由引擎按 root.id + 相对路径生成。 */
  key?: string;
  /** 本地绝对路径（收件 / 本机共享项，用于打开与缩略图）。 */
  absPath?: string;
}

/** 递归搜索的一个根：共享项根（dirPath=''）或收件顶层目录（dirPath=绝对路径）。 */
export interface SearchRoot {
  /** 根作用域 id（共享项 id / 收件顶层目录绝对路径等）。 */
  id: string;
  /** 展示前缀（共享项名 / 收件相对下载目录的顶层路径）。 */
  label: string;
  /** 第一层目录列举路径。 */
  dirPath: string;
  /** 列举一层目录；失败或超时会被引擎静默跳过。 */
  load: (path: string) => Promise<SearchDirEntry[]>;
}

export type RecursiveSearchHit = {
  /** 去重键（跨顶层与递归结果唯一）。 */
  key: string;
  name: string;
  isDir: boolean;
  size: number;
  modified?: number | string;
  /** 相对搜索根的路径（不含共享项名/下载目录前缀），用于匹配。 */
  relPath: string;
  /** 展示路径：root.label + 相对路径。 */
  displayPath: string;
  absPath?: string;
  rootId: string;
};

export interface RecursiveSearchProgress {
  visited: number;
  directories: number;
  entryLimitReached: boolean;
  matchLimitReached: boolean;
  matchLimit: number;
}

export interface RecursiveSearchOptions {
  query: string;
  roots: readonly SearchRoot[];
  /** 并发目录请求数，默认 3（浏览远端传 2）。 */
  concurrency?: number;
  /** 访问条目上限（含所有检索到的子项），默认 3000。 */
  maxEntries?: number;
  /** 最大目录深度（顶层目录的内容为第 1 层），默认 10。 */
  maxDepth?: number;
  /** 匹配上限，默认 500。 */
  maxMatches?: number;
  /** 单个目录请求超时（ms），0 = 不超时。 */
  timeoutMs?: number;
  signal?: AbortSignal;
  /** 每处理完一个目录（按 BFS 顺序）回调本批新增命中与累计状态。 */
  onProgress?: (hits: readonly RecursiveSearchHit[], progress: RecursiveSearchProgress) => void;
}

export interface RecursiveSearchResult extends RecursiveSearchProgress {
  hits: RecursiveSearchHit[];
  cancelled: boolean;
}

/** 页面统一使用的扁平搜索行模型（顶层命中与递归命中都映射成它）。 */
export interface FileSearchResult {
  key: string;
  name: string;
  isDir: boolean;
  /** 命中位置：收件相对下载目录；共享项为「共享项名/相对路径」。 */
  location: string;
  /** 追加在位置后面的尺寸 / 时间 / 类型等概要。 */
  meta?: string;
  kind: 'inbox' | 'local' | 'browse';
  /** 本地绝对路径（收件 / 本机共享项）。 */
  absPath?: string;
  /** 本机共享项根路径（用于拼绝对路径 / 打开目录）。 */
  sharePath?: string;
  shareId?: string;
  peerId?: string;
  /** 共享项内相对路径（'' = 共享项根）。 */
  relPath?: string;
  size?: number;
  /** 收件文件缩略图（路径与版本）。 */
  thumbPath?: string;
  thumbVersion?: string;
  unavailable?: boolean;
  /** 展示在结果里但不可点击（如移动端远端文件夹）。 */
  disabled?: boolean;
  disabledTitle?: string;
}

/** 相对路径拼接（统一用 '/'）。 */
export function joinRelativePath(parent: string, name: string): string {
  return parent ? `${parent}/${name}` : name;
}

export function normalizeSlashes(path: string): string {
  return path.replace(/\\/g, '/');
}

/**
 * 把绝对路径相对 root 的剩余部分返回；不在 root 下返回 null。
 * Windows 盘符路径大小写不敏感；其余按原样比较。
 */
export function relativeUnderRoot(root: string, absPath: string): string | null {
  const base = normalizeSlashes(root).replace(/\/+$/, '');
  if (!base) return null;
  const target = normalizeSlashes(absPath);
  if (target === base) return '';
  const prefix = `${base}/`;
  const caseInsensitive = /^[A-Za-z]:/.test(base);
  const left = caseInsensitive ? target.toLowerCase() : target;
  const right = caseInsensitive ? prefix.toLowerCase() : prefix;
  if (!left.startsWith(right)) return null;
  return target.slice(prefix.length);
}

/** 共享项根 + 共享项内相对路径 → 本机绝对路径（与 App.openLocalEntry / mobile shareTree 同口径）。 */
export function shareAbsolutePath(root: string, rel: string): string {
  const base = root.replace(/[\\/]+$/, '');
  const clean = normalizeSlashes(rel);
  return clean ? `${base}/${clean}` : root;
}

/** 收件项相对下载目录的展示路径；不在下载目录下时退回「发送方/名称」。 */
export function inboxRelativePath(
  downloadDir: string,
  entry: { name: string; path: string; from?: string },
): string {
  const rel = downloadDir ? relativeUnderRoot(downloadDir, entry.path) : null;
  if (rel) return rel;
  return entry.from ? joinRelativePath(entry.from, entry.name) : entry.name;
}

/**
 * 顶层结果与递归结果合并：顶层在前，递归结果按发现顺序（BFS）追加，按 key 去重。
 * 不修改入参；无递归结果时直接返回顶层数组。
 */
export function mergeSearchResults<T extends { key: string }>(
  top: readonly T[],
  nested: readonly T[],
): T[] {
  if (!nested.length) return top as T[];
  const seen = new Set<string>();
  const out: T[] = [];
  for (const item of top) {
    if (seen.has(item.key)) continue;
    seen.add(item.key);
    out.push(item);
  }
  for (const item of nested) {
    if (seen.has(item.key)) continue;
    seen.add(item.key);
    out.push(item);
  }
  return out;
}

/** 在 AbortSignal / 超时约束下请求一层目录；任何失败都返回 null（调用方静默跳过该目录）。 */
function fetchDirEntries(
  load: (path: string) => Promise<SearchDirEntry[]>,
  dirPath: string,
  timeoutMs: number,
  signal: AbortSignal,
): Promise<SearchDirEntry[] | null> {
  return new Promise<SearchDirEntry[] | null>((resolve) => {
    let settled = false;
    let timer: ReturnType<typeof setTimeout> | null = null;
    const finish = (value: SearchDirEntry[] | null) => {
      if (settled) return;
      settled = true;
      if (timer !== null) clearTimeout(timer);
      signal.removeEventListener('abort', onAbort);
      resolve(value);
    };
    const onAbort = () => finish(null);
    if (signal.aborted) {
      finish(null);
      return;
    }
    signal.addEventListener('abort', onAbort, { once: true });
    if (timeoutMs > 0) timer = setTimeout(() => finish(null), timeoutMs);
    try {
      const promise = load(dirPath);
      Promise.resolve(promise).then(
        (entries) => finish(Array.isArray(entries) ? entries : null),
        () => finish(null),
      );
    } catch {
      finish(null);
    }
  });
}

/**
 * 递归遍历若干目录根，按 BFS 顺序（浅层在前、同层保持原顺序）产出命中。
 *
 * - 输入有界：`maxEntries` 限制累计访问条目数、`maxDepth` 限制下钻层数、`maxMatches` 限制命中数；
 *   触达任一上限即停止并把对应标记置真。
 * - 并发有界：同时最多 `concurrency` 个目录请求；结果按入队序号顺序处理，排序稳定。
 * - 单个目录失败（抛错 / 超时 / 取消）静默跳过，不影响其它目录。
 * - 取消：`signal` 触发后立即停止调度与回调，迟到结果不再写入任何状态；`onProgress` 永不晚于取消触发。
 * - 目录循环（符号链接等）由「root.id + dirPath」去重兜住。
 */
export async function runRecursiveSearch(
  options: RecursiveSearchOptions,
): Promise<RecursiveSearchResult> {
  const query = options.query.trim();
  const concurrency = Math.max(1, Math.floor(options.concurrency ?? 3));
  const maxEntries = Math.max(1, Math.floor(options.maxEntries ?? 3000));
  const maxDepth = Math.max(1, Math.floor(options.maxDepth ?? 10));
  const maxMatches = Math.max(1, Math.floor(options.maxMatches ?? 500));
  const timeoutMs = Math.max(0, options.timeoutMs ?? 0);
  const externalSignal = options.signal;

  const hits: RecursiveSearchHit[] = [];
  const state: RecursiveSearchProgress = {
    visited: 0,
    directories: 0,
    entryLimitReached: false,
    matchLimitReached: false,
    matchLimit: maxMatches,
  };

  if (externalSignal?.aborted) return { ...state, hits, cancelled: true };
  if (!query || options.roots.length === 0) return { ...state, hits, cancelled: false };

  interface Job {
    seq: number;
    root: SearchRoot;
    dirPath: string;
    relPrefix: string;
    depth: number;
  }

  // 内部取消信号：外部取消 / 触达上限提前停止时都立即释放挂起的超时计时器。
  const runController = new AbortController();
  const runSignal = runController.signal;

  const seenDirs = new Set<string>();
  const seenHitKeys = new Set<string>();
  const queue: Job[] = [];
  let nextSeq = 0;
  for (const root of options.roots) {
    if (!root) continue;
    const dirKey = `${root.id}\u0000${root.dirPath}`;
    if (seenDirs.has(dirKey)) continue;
    seenDirs.add(dirKey);
    queue.push({
      seq: nextSeq,
      root,
      dirPath: root.dirPath,
      relPrefix: '',
      depth: 1,
    });
    nextSeq += 1;
  }

  let nextProcess = 0;
  let stopped = false;
  let cancelled = false;
  let running = 0;
  const completed = new Map<number, { job: Job; entries: SearchDirEntry[] | null }>();

  function processReady(): void {
    while (!stopped && completed.has(nextProcess)) {
      if (externalSignal?.aborted) {
        cancelled = true;
        stopped = true;
        runController.abort();
        break;
      }
      const done = completed.get(nextProcess)!;
      completed.delete(nextProcess);
      nextProcess += 1;
      const { job, entries } = done;
      if (!entries) continue; // 读取失败 / 超时的目录：静默跳过
      state.directories += 1;
      const batch: RecursiveSearchHit[] = [];
      for (const entry of entries) {
        if (externalSignal?.aborted) {
          cancelled = true;
          stopped = true;
          runController.abort();
          break;
        }
        if (state.visited >= maxEntries) {
          state.entryLimitReached = true;
          stopped = true;
          break;
        }
        state.visited += 1;
        const relPath = joinRelativePath(job.relPrefix, entry.name);
        const displayPath = job.root.label ? joinRelativePath(job.root.label, relPath) : relPath;
        if (matchesSearch(joinSearchText([entry.name, relPath]), query)) {
          if (hits.length >= maxMatches) {
            state.matchLimitReached = true;
            stopped = true;
            break;
          }
          const key = entry.key ?? `${job.root.id}\u0000${relPath}`;
          if (!seenHitKeys.has(key)) {
            seenHitKeys.add(key);
            const hit: RecursiveSearchHit = {
              key,
              name: entry.name,
              isDir: entry.isDir,
              size: entry.size ?? 0,
              modified: entry.modified,
              relPath,
              displayPath,
              absPath: entry.absPath,
              rootId: job.root.id,
            };
            hits.push(hit);
            batch.push(hit);
          }
        }
        if (entry.isDir && job.depth < maxDepth && !stopped) {
          const childDirPath = entry.dirPath ?? joinRelativePath(job.dirPath, entry.name);
          const dirKey = `${job.root.id}\u0000${childDirPath}`;
          if (!seenDirs.has(dirKey)) {
            seenDirs.add(dirKey);
            queue.push({
              seq: nextSeq,
              root: job.root,
              dirPath: childDirPath,
              relPrefix: relPath,
              depth: job.depth + 1,
            });
            nextSeq += 1;
          }
        }
      }
      if (batch.length && !cancelled && !externalSignal?.aborted) {
        options.onProgress?.(batch, { ...state });
      }
      if (stopped) break;
    }
  }

  const onExternalAbort = () => {
    cancelled = true;
    stopped = true;
    runController.abort();
    wake();
  };

  let wakeResolve: (() => void) | null = null;
  function wake(): void {
    const fn = wakeResolve;
    wakeResolve = null;
    fn?.();
  }

  externalSignal?.addEventListener('abort', onExternalAbort, { once: true });

  try {
    while (true) {
      if (externalSignal?.aborted) {
        cancelled = true;
        break;
      }
      if (stopped) break;
      while (!stopped && running < concurrency && queue.length > 0) {
        const job = queue.shift()!;
        running += 1;
        void fetchDirEntries(job.root.load, job.dirPath, timeoutMs, runSignal).then((entries) => {
          running -= 1;
          if (cancelled || stopped || externalSignal?.aborted) {
            wake();
            return;
          }
          completed.set(job.seq, { job, entries });
          processReady();
          wake();
        });
      }
      processReady();
      if (stopped || cancelled || externalSignal?.aborted) break;
      if (running === 0 && queue.length === 0 && completed.size === 0) break;
      await new Promise<void>((resolve) => {
        wakeResolve = resolve;
        if (externalSignal?.aborted) wake();
      });
    }
  } finally {
    externalSignal?.removeEventListener('abort', onExternalAbort);
    runController.abort();
  }

  if (externalSignal?.aborted) cancelled = true;
  return { ...state, hits, cancelled };
}
