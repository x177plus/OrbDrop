import type { TreeEntry } from '$lib/types';

/**
 * 目录树的一层列举缓存 + 后台预取队列（F-32 / N-02）。
 *
 * - 展开过的目录进 LRU 缓存；再次展开 / 刷新返回前命中时不再往返。
 * - 目录行 hover 或聚焦时提前把下一层排进队列，展开几乎即时可见。
 * - 后台预取最多 3 路并发；离开 / 关树 / 目录变更时取消尚未完成的预取，结果不再写缓存。
 *   展开等前台请求会提升同一 key 的排队优先级，已有的预取请求直接复用。
 * - 缓存没有 TTL：调用方在目录变更（删除/上传/WS 通知/切换来源）时按 key 前缀失效；
 *   有界 LRU 兜住长期运行的体积。
 */

const MAX_CONCURRENT = 3;
const MAX_ENTRIES = 120;

const cache = new Map<string, TreeEntry[]>();

interface Job {
  key: string;
  fetcher: () => Promise<TreeEntry[]>;
  foreground: boolean;
  started: boolean;
  discard: boolean;
  promise: Promise<TreeEntry[]>;
  resolve: (value: TreeEntry[]) => void;
  reject: (reason: unknown) => void;
}

const pending = new Map<string, Job>();
const queue: Job[] = [];
let running = 0;

export function localTreeKey(shareId: string, path: string): string {
  return `local\0${shareId}\0${path}`;
}

export function peerTreeKey(peerId: string, shareId: string, path: string): string {
  return `peer\0${peerId}\0${shareId}\0${path}`;
}

function cacheGet(key: string): TreeEntry[] | undefined {
  const hit = cache.get(key);
  if (hit === undefined) return undefined;
  // 命中即刷新 LRU 顺序。
  cache.delete(key);
  cache.set(key, hit);
  return hit;
}

function cacheSet(key: string, entries: TreeEntry[]): void {
  cache.delete(key);
  cache.set(key, entries);
  while (cache.size > MAX_ENTRIES) {
    const oldest = cache.keys().next().value;
    if (oldest === undefined) break;
    cache.delete(oldest);
  }
}

function removeFromQueue(job: Job): void {
  const index = queue.indexOf(job);
  if (index >= 0) queue.splice(index, 1);
}

function pump(): void {
  while (running < MAX_CONCURRENT && queue.length > 0) {
    const job = queue.shift()!;
    if (job.discard) continue;
    job.started = true;
    running += 1;
    void job
      .fetcher()
      .then(
        (entries) => {
          if (pending.get(job.key) === job) pending.delete(job.key);
          if (!job.discard) cacheSet(job.key, entries);
          job.resolve(entries);
        },
        (error) => {
          if (pending.get(job.key) === job) pending.delete(job.key);
          job.reject(error);
        },
      )
      .finally(() => {
        running -= 1;
        pump();
      });
  }
}

function createJob(
  key: string,
  fetcher: () => Promise<TreeEntry[]>,
  foreground: boolean,
): Job {
  let resolve!: (value: TreeEntry[]) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<TreeEntry[]>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  const job: Job = {
    key,
    fetcher,
    foreground,
    started: false,
    discard: false,
    promise,
    resolve,
    reject,
  };
  pending.set(key, job);
  queue.push(job);
  pump();
  return job;
}

function schedule(
  key: string,
  fetcher: () => Promise<TreeEntry[]>,
  foreground: boolean,
): Job {
  const existing = pending.get(key);
  if (existing && !existing.discard) {
    if (foreground) {
      // 正等着展开：不能再被 hover 预取的取消顺手丢掉，排到队列最前。
      existing.foreground = true;
      if (!existing.started) {
        removeFromQueue(existing);
        queue.unshift(existing);
      }
    }
    return existing;
  }
  return createJob(key, fetcher, foreground);
}

/** 已完成缓存的同步读取（不会发请求，也不会等待预取）。 */
export function peekTreeCache(key: string): TreeEntry[] | undefined {
  return cacheGet(key);
}

/**
 * 后台预取一层目录。已有缓存 / 同一 key 正在请求时直接复用。
 * 返回取消函数：排队中的撤销排队；已发出的不再写缓存；前台正在等的请求不受取消影响。
 */
export function prefetchTree(key: string, fetcher: () => Promise<TreeEntry[]>): () => void {
  if (cache.has(key)) {
    cacheGet(key);
    return () => {};
  }
  const job = schedule(key, fetcher, false);
  // 预取没有调用方 await：吞掉失败，避免未处理的 rejection；真正展开时会重新报错。
  job.promise.catch(() => {});
  return () => {
    if (job.foreground || job.discard) return;
    job.discard = true;
    if (pending.get(job.key) === job) pending.delete(job.key);
    if (!job.started) removeFromQueue(job);
  };
}

/**
 * 前台加载一层目录：命中缓存直接返回；命中同一 key 的预取会提升优先级并复用请求。
 * `force` 绕过并更新缓存（刷新/删除/上传后的就地重拉）。
 */
export function loadTree(
  key: string,
  fetcher: () => Promise<TreeEntry[]>,
  options: { force?: boolean } = {},
): Promise<TreeEntry[]> {
  if (options.force) {
		cache.delete(key);
		// 刷新不能复用更早排队的 hover 预取（那可能正是变更前发出的）。已在前台等待的
		// 请求本来就是用户这次展开触发的，继续合并即可。
		const existing = pending.get(key);
		if (existing && !existing.foreground) {
			existing.discard = true;
			pending.delete(key);
			if (!existing.started) removeFromQueue(existing);
		}
	} else {
    const hit = cacheGet(key);
    if (hit !== undefined) return Promise.resolve(hit);
  }
  return schedule(key, fetcher, true).promise;
}

/** 按 key 前缀或谓词失效：清掉缓存，并取消命中 key 的后台预取（未完成的结果不会再写回）。 */
export function invalidateTreeCache(
  match: string | ((key: string) => boolean) = () => true,
): void {
  const hit = typeof match === 'function' ? match : (key: string) => key.startsWith(match);
  for (const key of [...cache.keys()]) {
    if (hit(key)) cache.delete(key);
  }
  for (const [key, job] of [...pending]) {
    if (!hit(key) || job.foreground) continue;
    job.discard = true;
    pending.delete(key);
    if (!job.started) removeFromQueue(job);
  }
}

export function invalidateLocalTree(shareId?: string): void {
  invalidateTreeCache(shareId ? `local\0${shareId}\0` : 'local\0');
}

export function invalidatePeerTree(peerId?: string, shareId?: string): void {
  if (!peerId) {
    invalidateTreeCache('peer\0');
    return;
  }
  invalidateTreeCache(
    shareId !== undefined ? `peer\0${peerId}\0${shareId}\0` : `peer\0${peerId}\0`,
  );
}
