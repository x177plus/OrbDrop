import * as api from '$lib/api';
import * as chat from '$lib/stores/chat.svelte';
import type { StickerItem, StickerResult } from '$lib/types';
import { prepareSticker, STICKER_MAX_BYTES } from '$lib/stickers';

/**
 * 表情包的前端影子：收藏、联想结果、发送。
 *
 * 收藏的字节与索引在后端（`stickers.rs`）；这里只缓存列表与缩略图。
 *
 * 联想分两段，**本地永远先出、不等网络**：
 * 1. `search_local` 只查本机 ChineseBQB 索引，立即铺到候选层；
 * 2. 设置里打开「联网补足」且本地不足 8 条时，才异步请求斗图啦；返回后合并。
 * 关闭联网只影响第 2 步，本地候选照常显示。
 */

let favorites = $state<StickerItem[]>([]);
let favoritesLoaded = $state(false);
let favoritesLoading = $state(false);
let favoritesError = $state('');

let suggestions = $state<StickerResult[]>([]);
/** 只在新 query 开始时递增；联网结果追加时不递增，候选条不会因为远端结果回来被拽回最左。 */
let suggestionsRev = $state(0);
/** 普通计数器：用 `++` 写状态会让在 effect 里调用 clear 的地方把这次写当成依赖，反复自激。 */
let suggestionsRevSeq = 0;
let searching = $state(false);
let searchError = $state('');

const thumbCache = new Map<string, string>();
/** 只缓存联网补足（斗图啦）的结果；本地 BQB 查询本身是毫秒级，不缓存。 */
const remoteCache = new Map<string, { at: number; items: StickerResult[] }>();
const QUERY_TTL = 10 * 60 * 1000;

/** 本地索引同步是耗时的一次性网络下载（7 天缓存）；按应用生命周期只跑一次。 */
let bqbSynced = false;
let bqbSync: Promise<void> | null = null;
let bqbRetryAt = 0;
let bqbPreparing = $state(false);
/** 最近一次查询与联网开关：索引同步完成时用它补跑一次。 */
let lastQuery = '';
let lastNetwork = false;

/**
 * 联想结果的**发送副本**缓存：预览阶段就把原图下载、压缩、写进暂存文件，点选时只差
 * 一条 `chat_send_image`。不缓存 base64，只留路径与显示名；暂存文件本身由后端 24h 清扫。
 */
interface SuggestionFile {
  path: string;
  name: string;
  at: number;
}
const SUGGESTION_FILE_TTL = 10 * 60 * 1000;
const SUGGESTION_CACHE_MAX = 24;
const suggestionFiles = new Map<string, SuggestionFile>();
const suggestionJobs = new Map<string, Promise<SuggestionFile>>();
/** 后台预取队列：并发 2，点选优先（点选直接 ensure，不排队）。 */
const prefetchQueue: StickerResult[] = [];
const prefetchQueued = new Set<string>();
let prefetchActive = 0;
const PREFETCH_WORKERS = 2;

let searchSeq = 0;
let searchTimer: ReturnType<typeof setTimeout> | null = null;

export function getFavorites(): StickerItem[] {
  return favorites;
}

export function favoritesAreLoading(): boolean {
  return favoritesLoading;
}

export function favoritesErrorText(): string {
  return favoritesError;
}

/** 拉收藏列表（第一次打开底板时调；已加载就直接返回）。 */
export async function loadFavorites(): Promise<void> {
  if (favoritesLoading) return;
  if (favoritesLoaded) return;
  favoritesLoading = true;
  favoritesError = '';
  try {
    favorites = await api.stickerList();
    favoritesLoaded = true;
  } catch (e) {
    favoritesError = e instanceof Error ? e.message : String(e);
    throw e;
  } finally {
    favoritesLoading = false;
  }
}

function upsertFavorite(item: StickerItem): void {
  const rest = favorites.filter((it) => it.id !== item.id);
  favorites = [item, ...rest].sort((a, b) => b.lastUsedAt - a.lastUsedAt);
}

/** 从一张 data URL 添加收藏（压缩失败会抛给调用方）。 */
export async function addFavoriteFromDataUrl(
  dataUrl: string,
  name: string,
  source: string,
  animatedHint = false,
): Promise<StickerItem> {
  const prepared = await prepareSticker(dataUrl, name, animatedHint);
  const item = await api.stickerAdd({
    data: prepared.data,
    thumbData: prepared.thumbData,
    ext: prepared.ext,
    thumbExt: prepared.thumbExt,
    name: prepared.name,
    source,
    width: prepared.width,
    height: prepared.height,
    animated: prepared.animated,
  });
  upsertFavorite(item);
  favoritesLoaded = true;
  return item;
}

/** 从本机路径添加收藏（上传、图片消息右键「收藏为表情」都走这里）。 */
export async function addFavoriteFromPath(
  path: string,
  name: string,
  source = 'upload',
  animatedHint = false,
): Promise<StickerItem> {
  const dataUrl = await api.readImageDataUrl(path);
  return addFavoriteFromDataUrl(dataUrl, name, source, animatedHint);
}

/** 删除收藏；成功后同步本地列表。 */
export async function removeFavorites(ids: string[]): Promise<void> {
  if (ids.length === 0) return;
  await api.stickerRemove(ids);
  const gone = new Set(ids);
  // 先清缩略图缓存再改列表：列表一改就找不到这些 id 对应的 thumbPath 了。
  for (const item of favorites) {
    if (gone.has(item.id)) thumbCache.delete(item.thumbPath);
  }
  favorites = favorites.filter((it) => !gone.has(it.id));
}

/** 使用后刷新「最近使用」排序（后台失败不影响发送）。 */
async function touchFavorite(item: StickerItem): Promise<void> {
  try {
    await api.stickerTouch(item.id);
    const now = Date.now();
    favorites = favorites
      .map((it) => (it.id === item.id ? { ...it, lastUsedAt: now } : it))
      .sort((a, b) => b.lastUsedAt - a.lastUsedAt);
  } catch {
    // 排序不是关键路径：失败就保持原列表。
  }
}

/** 点收藏：立即按普通图片消息发送。 */
export async function sendFavorite(key: string, item: StickerItem): Promise<void> {
  await chat.sendSticker(key, item.path, item.name);
  await touchFavorite(item);
}

function suggestionKey(result: StickerResult): string {
  return `${result.source}\n${result.imageUrl}`;
}

async function fetchSuggestionFile(result: StickerResult): Promise<SuggestionFile> {
  const fetched = await api.stickerFetch(result.source, result.imageUrl);
  let dataUrl: string;
  try {
    dataUrl = await api.readImageDataUrl(fetched.path);
  } catch (e) {
    throw new Error(e instanceof Error ? e.message : String(e));
  }
  const prepared = await prepareSticker(
    dataUrl,
    fetched.name || result.title || 'sticker',
    result.animated,
    // 联想结果只发送、不收藏，不需要 128px 缩略图；省一次 canvas 编码。
    false,
  );
  const path = await api.savePastedImage(prepared.data, prepared.ext);
  return { path, name: prepared.name, at: Date.now() };
}

/** 拿一条联想结果的发送副本（有缓存直接给；没有就下载+压缩）。 */
/** 缓存里这一条是否还在 TTL 内；过期就顺手删掉（临时文件本来就会被后端清扫）。 */
function hasFreshSuggestion(key: string): boolean {
  const hit = suggestionFiles.get(key);
  if (!hit) return false;
  if (Date.now() - hit.at >= SUGGESTION_FILE_TTL) {
    suggestionFiles.delete(key);
    return false;
  }
  return true;
}

function ensureSuggestionFile(result: StickerResult): Promise<SuggestionFile> {
  const key = suggestionKey(result);
  const hit = suggestionFiles.get(key);
  if (hit && Date.now() - hit.at < SUGGESTION_FILE_TTL) return Promise.resolve(hit);
  if (hit) suggestionFiles.delete(key);
  const running = suggestionJobs.get(key);
  if (running) return running;
  const job = fetchSuggestionFile(result)
    .then((file) => {
      suggestionFiles.set(key, file);
      if (suggestionFiles.size > SUGGESTION_CACHE_MAX) {
        const oldest = suggestionFiles.keys().next().value;
        if (oldest !== undefined) suggestionFiles.delete(oldest);
      }
      return file;
    })
    .finally(() => {
      suggestionJobs.delete(key);
    });
  suggestionJobs.set(key, job);
  return job;
}

/**
 * 预览阶段的后台预取：按结果顺序下载/压缩，最多 2 路并发。
 * 点选走 `ensureSuggestionFile`，不排这条队 —— 已经点的那一张立刻开始。
 */
export function prefetchSuggestions(items: StickerResult[]): void {
  for (const item of items) {
    // 动画超限的结果点了也会被 `prepareSticker` 明确拒绝，不要为它白下载原图。
    if (item.animated && item.bytes > STICKER_MAX_BYTES) continue;
    const key = suggestionKey(item);
    if (
      hasFreshSuggestion(key) ||
      suggestionJobs.has(key) ||
      prefetchQueued.has(key)
    ) {
      continue;
    }
    prefetchQueued.add(key);
    prefetchQueue.push(item);
  }
  pumpPrefetch();
}

function pumpPrefetch(): void {
  while (prefetchActive < PREFETCH_WORKERS && prefetchQueue.length > 0) {
    const item = prefetchQueue.shift()!;
    const key = suggestionKey(item);
    if (hasFreshSuggestion(key)) {
      prefetchQueued.delete(key);
      continue;
    }
    prefetchActive += 1;
    void ensureSuggestionFile(item)
      .catch(() => {
        // 预取失败不打扰用户；点选时 ensure 会再试一次并正常报错。
      })
      .finally(() => {
        prefetchActive -= 1;
        prefetchQueued.delete(key);
        pumpPrefetch();
      });
  }
}

/**
 * 点联想结果：优先用预览阶段已经备好的发送副本；没有就当场下载/压缩。
 *
 * 不写收藏；动画在限制内时保留原字节。下载/压缩失败都抛给调用方去 toast。
 */
export async function sendSuggestion(key: string, result: StickerResult): Promise<void> {
  const file = await ensureSuggestionFile(result);
  await chat.sendSticker(key, file.path, file.name);
}

/** 缩略图 data URL（同一条收藏只读一次盘）。 */
export async function thumbOf(item: StickerItem): Promise<string> {
  const hit = thumbCache.get(item.thumbPath);
  if (hit !== undefined) return hit;
  try {
    const url = await api.readImageDataUrl(item.thumbPath);
    thumbCache.set(item.thumbPath, url);
    return url;
  } catch {
    return '';
  }
}

export function getSuggestions(): StickerResult[] {
  return suggestions;
}

export function suggestionsRevision(): number {
  return suggestionsRev;
}

function bumpSuggestionsRevision(): void {
  suggestionsRevSeq += 1;
  suggestionsRev = suggestionsRevSeq;
}

export function isSearching(): boolean {
  return searching;
}

export function suggestionError(): string {
  return searchError;
}

/** 清空联想条（输入清空、换会话、关开关都调用）。 */
export function clearSuggestions(): void {
  searchSeq += 1;
  if (searchTimer) {
    clearTimeout(searchTimer);
    searchTimer = null;
  }
  suggestions = [];
  bumpSuggestionsRevision();
  searching = false;
  searchError = '';
  lastQuery = '';
  // 还没开始预取的排队项跟着条一起撤；已经开跑的两路就让它跑完（结果进缓存，不浪费）。
  prefetchQueue.length = 0;
  prefetchQueued.clear();
}

/** 本地索引正在首次下载（界面可在本地结果为空时显示"准备中"）。 */
export function isBqbPreparing(): boolean {
  return bqbPreparing;
}

/** 开始一次本地索引同步；完成后若用户已经输入，就用同一 query 补跑本地查询。 */
export function ensureBqbIndex(): void {
  if (bqbSynced || bqbSync || Date.now() < bqbRetryAt) return;
  bqbPreparing = true;
  bqbSync = api
    .stickerBqbSync(false)
    .then(() => {
      bqbSynced = true;
      bqbPreparing = false;
      bqbSync = null;
      // 只有"这次查询在索引就绪前已经跑完且什么也没找到"才补跑一次：
      // 候选层已有内容（本地旧结果或联网结果）时不重复请求，避免同一 query 打两次斗图啦。
      if (lastQuery && !searching && suggestions.length === 0) {
        scheduleSuggest(lastQuery, lastNetwork, 0);
      }
    })
    .catch(() => {
      bqbPreparing = false;
      bqbSync = null;
      // 失败别每个键都重试；5 分钟后再试，期间本地查询直接返回空/旧索引。
      bqbRetryAt = Date.now() + 5 * 60 * 1000;
    });
}

/**
 * 输入变化后的防抖查询：`network=false` 只是不补联网，本地 ChineseBQB 仍然查。
 *
 * 输入法组合期间是否查询由调用方决定：组件只在 `compositionend` / 非组合的 `input`
 * 里调用这里，避免把拼音当 query。
 */
export function scheduleSuggest(query: string, network: boolean, delay = 300): void {
  const q = query.trim();
  if (searchTimer) {
    clearTimeout(searchTimer);
    searchTimer = null;
  }
  lastQuery = q;
  lastNetwork = network;
  // 本地索引是本地查询的前提；即使联网开关关着也要准备它。
  ensureBqbIndex();
  if (!q) {
    clearSuggestions();
    return;
  }
  // 新 query 先把上一轮还没开始的预取撤掉：别让旧结果的图片下载跟这次搜索抢带宽。
  prefetchQueue.length = 0;
  prefetchQueued.clear();
  // 新 query 回到第一张；联网结果后面追加时不递增，滚动位置不被拽回。
  bumpSuggestionsRevision();
  // 防抖窗口里也先报"正在找"，否则第一次查询前结果条会空着或闪一句"没找到"。
  // 同时推进序号：上一条还在飞的查询回来时不能把旧结果盖到新输入上。
  searchSeq += 1;
  searching = true;
  searchError = '';
  searchTimer = setTimeout(() => {
    searchTimer = null;
    void runSearch(q, network);
  }, delay);
}

/** 合并本地与联网结果，按图片 URL 去重；不设上限，由候选条懒加载分批显示。 */
function mergeResults(local: StickerResult[], remote: StickerResult[]): StickerResult[] {
  const out = [...local];
  const seen = new Set(out.map((item) => item.imageUrl));
  for (const item of remote) {
    if (seen.has(item.imageUrl)) continue;
    seen.add(item.imageUrl);
    out.push(item);
  }
  return out;
}

async function runSearch(query: string, network: boolean): Promise<void> {
  const seq = searchSeq;
  searching = true;
  searchError = '';
  let localItems: StickerResult[];
  const indexWasReady = bqbSynced;
  try {
    // 第一段：本地索引，先铺上去，不在这里等斗图啦。
    const local = await api.stickerSearchLocal(query, 0);
    if (seq !== searchSeq) return;
    // 索引在这条本地查询读盘之后才落好：空结果再跑一趟本地，别把第一张吃掉。
    if (!indexWasReady && bqbSynced && local.items.length === 0) {
      scheduleSuggest(query, network, 0);
      return;
    }
    localItems = local.items;
    suggestions = localItems;
  } catch (e) {
    if (seq !== searchSeq) return;
    suggestions = [];
    searching = false;
    searchError = e instanceof Error ? e.message : String(e);
    return;
  }
  // 本地结果已经铺上去了；联网开关关闭就直接结束。没有"满 8 条不补"的上限了。
  if (!network) {
    if (seq === searchSeq) searching = false;
    return;
  }

  // 第二段：联网补足。命中缓存就不发请求；失败也只保留本地结果。
  const hit = remoteCache.get(query);
  if (hit && Date.now() - hit.at < QUERY_TTL) {
    if (seq === searchSeq) {
      suggestions = mergeResults(localItems, hit.items);
      searching = false;
    }
    return;
  }
  try {
    // 先把联网请求发出去，再预取本地结果的原图：别让 2 路图片下载排在搜索请求前面。
    const pending = api.stickerSearchRemote(query, 0);
    const remote = await pending;
    if (seq !== searchSeq) return;
    // 失败（后端带回 warning、没有结果）不进缓存：网络或代理恢复后，同一个 query 还能重试。
    if (remote.warnings.length === 0) {
      remoteCache.set(query, { at: Date.now(), items: remote.items });
    }
    suggestions = mergeResults(localItems, remote.items);
    // 本地本来就没结果、联网也失败：把后端给的原因露在条上；本地有结果时不打扰（§5.1）。
    if (localItems.length === 0 && remote.items.length === 0 && remote.warnings.length > 0) {
      searchError = remote.warnings[0];
    }
  } catch (e) {
    // 联网补足失败：本地结果已经展示了，不把候选条清空；本地为空时才把原因露出来。
    if (seq === searchSeq && localItems.length === 0) {
      searchError = e instanceof Error ? e.message : String(e);
    }
  } finally {
    if (seq === searchSeq) searching = false;
  }
}
