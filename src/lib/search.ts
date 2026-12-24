import { pinyin } from 'pinyin-pro';

/** 预计算好的检索文本：原文小写 + 全拼 + 拼音首字母。 */
export interface PreparedSearchText {
  lower: string;
  pinyinFull: string;
  pinyinInitials: string;
}

/** 检索文本预处理缓存：按原文复用，避免快照更新 / 重建索引时反复跑拼音库。 */
export type SearchTextCache = Map<string, PreparedSearchText>;

/** 拆开的检索字段：只用于解释结果命中在哪个字段，不改变拼接文本 `text` 的匹配规则。 */
export interface SearchField {
  /** 字段类别：`body` / `who` / `fromName` / `quote` / `name`。 */
  kind: string;
  /** 字段原文。 */
  text: string;
}

/** 建立索引前的一条记录：界面层只负责拼好可搜索文本，拼音在这里统一预计算。 */
export interface SearchRecord<T> {
  /** 结果唯一键（同一个 item id 可能出现在不同会话里）。 */
  id: string;
  /** 供匹配的完整文本（含正文、发言人、文件名、引用文字等）。 */
  text: string;
  /** 时间戳：结果按它倒序排。 */
  at: number;
  /** 是否属于「文件传输记录」筛选。 */
  isFile: boolean;
  /** 界面展示/跳转需要的原始数据。 */
  payload: T;
  /** 拆分后的命中原文字段（用于解释命中原因；缺省 = 不做字段级解释）。 */
  fields?: readonly SearchField[];
}

export interface SearchIndexEntry<T> extends SearchRecord<T>, PreparedSearchText {
  /** 建索引时的顺序：同一毫秒的结果按它倒序（与“最新在前”一致）。 */
  order: number;
  /**
   * 该条的拼音是否已算好。懒索引里含中日韩字符的条目初始为 `false`，只在拉丁字母查询时
   * 分批补算；`true` 或未设置（同步 `buildSearchIndex` 产出的完整条目）= 已准备好。
   */
  pinyinReady?: boolean;
}

export interface SearchFilterOptions {
  filesOnly?: boolean;
}

export interface SearchPage<T> {
  shown: T[];
  total: number;
  remaining: number;
}

/** 搜索结果每批展示数量（桌面与移动共用）。 */
export const SEARCH_PAGE_SIZE = 60;

const CJK_RE = /[\u3400-\u9fff]/;
const LATIN_RE = /[a-z]/i;

function squashed(text: string): string {
  return text.replace(/\s+/g, '').toLowerCase();
}

/**
 * 预计算一个字符串的检索形态。
 *
 * 没有中日韩字符的文本不需要跑拼音库：`pinyinFull` 直接用去空白的小写原文，
 * 首字母留空即可（原文包含已经能命中英文/数字查询）。
 *
 * 含中文时只跑一次拼音库：全拼输出按空白切成音节，取每个音节的首字符即首字母
 * （与 `pattern: 'first'` 的结果一致，含英文单词 / 数字 / 标点 / emoji）。
 * 传入 `cache` 时按原文复用结果，避免内容没变的消息在快照更新后重算。
 */
export function prepareSearchText(text: string, cache?: SearchTextCache): PreparedSearchText {
  const hit = cache?.get(text);
  if (hit) return hit;
  const lower = text.toLowerCase();
  let prepared: PreparedSearchText;
  if (!CJK_RE.test(text)) {
    prepared = { lower, pinyinFull: squashed(lower), pinyinInitials: '' };
  } else {
    const rawFull = pinyin(text, { toneType: 'none' });
    const tokens = rawFull.split(/\s+/).filter(Boolean);
    prepared = {
      lower,
      pinyinFull: squashed(rawFull),
      pinyinInitials: tokens.map((token) => [...token][0] ?? '').join('').toLowerCase(),
    };
  }
  cache?.set(text, prepared);
  return prepared;
}

function matchesPrepared(prepared: PreparedSearchText & { pinyinReady?: boolean }, query: string): boolean {
  const rawQuery = query.trim().toLowerCase();
  if (!rawQuery) return true;
  if (prepared.lower.includes(rawQuery)) return true;
  // 拼音只在查询里出现拉丁字符时有意义；中文查询直接走原文即可。
  if (!LATIN_RE.test(rawQuery)) return false;
  // 懒索引里含中文的条目还没补算拼音：先按原文命中，等补算完成后再过滤。
  if (prepared.pinyinReady === false) return false;
  const compactQuery = squashed(rawQuery);
  if (!compactQuery) return false;
  return prepared.pinyinFull.includes(compactQuery) || prepared.pinyinInitials.includes(compactQuery);
}

/** 查询里是否含拉丁字母（只有这时才需要启用拼音匹配与补算）。 */
export function queryNeedsPinyin(query: string): boolean {
  return LATIN_RE.test(query.trim());
}

/**
 * 拼接检索文本：跳过空片段与完全重复的片段。
 *
 * 正文对文字消息同时是 `body`/`item.text`、文件消息同时是 `body`/`item.name`、
 * 没设备备注时发言人 `who` 可能等于 `fromName` —— 重复拼接只会放大索引与拼音计算量，
 * 对包含匹配没有额外作用。
 */
export function joinSearchText(parts: readonly (string | null | undefined)[]): string {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const part of parts) {
    if (!part || seen.has(part)) continue;
    seen.add(part);
    out.push(part);
  }
  return out.join('\n');
}

/**
 * 一个字符串是否命中 `query`。
 *
 * 支持：
 * - 原文包含（中文 / 英文 / 数字，大小写不敏感）
 * - 全拼包含：`nihao` → 你好
 * - 拼音首字母包含：`nh` → 你好
 *
 * 拼音只在查询里出现拉丁字符时才有意义；中文查询直接走原文即可。
 * 需要按列表连续检索时用 {@link buildSearchIndex} 或 {@link buildLazySearchIndex} 预计算，
 * 不要在每次输入时重复跑拼音。
 */
export function matchesSearch(text: string, query: string): boolean {
  const rawQuery = query.trim().toLowerCase();
  if (!rawQuery) return true;
  if (text.toLowerCase().includes(rawQuery)) return true;
  if (!LATIN_RE.test(rawQuery)) return false;
  return matchesPrepared(prepareSearchText(text), rawQuery);
}

/**
 * 同步预计算完整索引（小数据量 / 离线调用用）：每条记录的原文小写、全拼、首字母只算这一次。
 * 大记录量（例如全局搜索几万条）请用 {@link buildLazySearchIndex} 分批构建，
 * 再在拉丁查询时用 {@link prepareSearchPinyinChunk} 分批补算拼音。
 */
export function buildSearchIndex<T>(
  records: readonly SearchRecord<T>[],
  cache?: SearchTextCache,
): SearchIndexEntry<T>[] {
  return records.map((record, order) => ({
    ...record,
    ...prepareSearchText(record.text, cache),
    order,
    pinyinReady: true,
  }));
}

/**
 * 懒索引（分批）：先只算原文小写，含中文的条目标记 `pinyinReady: false`，不跑拼音库；
 * 只有拉丁字母查询才需要用 {@link prepareSearchPinyinChunk} 补算。
 *
 * `from` / `to` 用于按区间分批构建（`order` 仍保留记录在完整列表里的下标）。
 * 缓存里已有预处理结果的条目（之前查询补算过）直接复用并标为就绪。
 */
export function buildLazySearchIndex<T>(
  records: readonly SearchRecord<T>[],
  cache?: SearchTextCache,
  from = 0,
  to = records.length,
): SearchIndexEntry<T>[] {
  const start = Math.max(0, Math.min(from, records.length));
  const end = Math.max(start, Math.min(to, records.length));
  const out: SearchIndexEntry<T>[] = new Array(end - start);
  for (let i = start; i < end; i += 1) {
    const record = records[i];
    const cached = cache?.get(record.text);
    if (cached) {
      out[i - start] = { ...record, ...cached, order: i, pinyinReady: true };
      continue;
    }
    const lower = record.text.toLowerCase();
    const hasCjk = CJK_RE.test(record.text);
    out[i - start] = {
      ...record,
      lower,
      pinyinFull: hasCjk ? '' : squashed(lower),
      pinyinInitials: '',
      order: i,
      pinyinReady: !hasCjk,
    };
  }
  return out;
}

/**
 * 分批补算懒索引里尚未算拼音的条目（只处理 `pinyinReady === false` 的含中文条目）。
 *
 * 最多处理 `limit` 条；返回下一条待扫描位置与本次实际补算的条数。调用方按时间片循环调用，
 * 中途换查询 / 重建索引时可以直接停掉，已算好的结果留在条目与 `cache` 里。
 */
export function prepareSearchPinyinChunk<T>(
  index: SearchIndexEntry<T>[],
  from: number,
  cache?: SearchTextCache,
  limit = Infinity,
): { next: number; processed: number } {
  let i = Math.max(0, Math.min(from, index.length));
  let processed = 0;
  while (i < index.length && processed < limit) {
    const entry = index[i];
    if (entry.pinyinReady === false) {
      const prepared = prepareSearchText(entry.text, cache);
      entry.lower = prepared.lower;
      entry.pinyinFull = prepared.pinyinFull;
      entry.pinyinInitials = prepared.pinyinInitials;
      entry.pinyinReady = true;
      processed += 1;
    }
    i += 1;
  }
  return { next: i, processed };
}

/**
 * 过滤 + 排序：
 * - 有查询：按原文 / 全拼 / 首字母匹配，结果按时间倒序（同一毫秒按索引倒序）；
 * - 空查询：`filesOnly` 时列出全部文件传输记录（最新在前），否则返回空数组；
 * - `filesOnly` 始终只保留 `isFile === true` 的记录。
 */
export function filterSearchIndex<T>(
  index: readonly SearchIndexEntry<T>[],
  query: string,
  options: SearchFilterOptions = {},
): SearchIndexEntry<T>[] {
  const filesOnly = options.filesOnly === true;
  const rawQuery = query.trim();
  if (!rawQuery) {
    if (!filesOnly) return [];
    return index.filter((entry) => entry.isFile).sort((a, b) => b.at - a.at || b.order - a.order);
  }
  return index
    .filter((entry) => (!filesOnly || entry.isFile) && matchesPrepared(entry, rawQuery))
    .sort((a, b) => b.at - a.at || b.order - a.order);
}

/**
 * 会话匹配：按传入顺序过滤（调用方已按会话列表顺序排好，保持稳定）；`filesOnly` 时不显示
 * 会话分组；空查询不列出全部会话。
 *
 * 与 {@link filterSearchIndex} 共用懒索引 / 缓存（`pinyinReady` 与 `matchesPrepared`），
 * 只是不做按时间重排：会话列表的顺序本身就是最近活跃优先，同一时刻的并列也要保持稳定。
 */
export function filterConvoSearchIndex<T>(
  index: readonly SearchIndexEntry<T>[],
  query: string,
  options: SearchFilterOptions = {},
): SearchIndexEntry<T>[] {
  if (options.filesOnly === true) return [];
  if (!query.trim()) return [];
  return index.filter((entry) => matchesPrepared(entry, query));
}

/** 分批展示结果：不修改输入数组，返回本批、总数和剩余数量。 */
export function paginateSearchResults<T>(items: readonly T[], limit: number): SearchPage<T> {
  const safe = Number.isFinite(limit) ? Math.max(0, Math.floor(limit)) : 0;
  return {
    shown: items.slice(0, safe),
    total: items.length,
    remaining: Math.max(0, items.length - safe),
  };
}

/**
 * 结果解释：找出记录里哪些拆分字段命中了 `query`（与 `text` 同一套原文 / 全拼 / 首字母规则）。
 *
 * **不参与过滤判定** —— 过滤仍按拼接后的 `text` 走，保持原有匹配规则不变；这里只用于在
 * 正文没有命中时告诉用户「关键词其实命中了引用内容 / 原设备名」。
 * 传入 `cache` 时字段的拼音预处理也按原文复用。
 */
export function matchedSearchFields(
  record: Pick<SearchRecord<unknown>, 'fields'>,
  query: string,
  cache?: SearchTextCache,
): string[] {
  const rawQuery = query.trim().toLowerCase();
  if (!rawQuery || !record.fields?.length) return [];
  const needsPinyin = LATIN_RE.test(rawQuery);
  const out: string[] = [];
  const seen = new Set<string>();
  for (const field of record.fields) {
    if (!field.text || seen.has(field.kind)) continue;
    let hit = field.text.toLowerCase().includes(rawQuery);
    if (!hit && needsPinyin) {
      hit = matchesPrepared(prepareSearchText(field.text, cache), rawQuery);
    }
    if (!hit) continue;
    seen.add(field.kind);
    out.push(field.kind);
  }
  return out;
}
