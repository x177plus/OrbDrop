import { pinyin } from 'pinyin-pro';

/** 中文内容的拼音检索：原文、全拼、首字母三种命中方式。 */
function squashed(text: string): string {
  return text.replace(/\s+/g, '').toLowerCase();
}

/**
 * 一个字符串是否命中 `query`。
 *
 * 支持：
 * - 原文包含（中文 / 英文 / 数字）
 * - 全拼包含：`nihao` → 你好
 * - 拼音首字母包含：`nh` → 你好
 *
 * 拼音只在查询里出现拉丁字符时才有意义；中文查询直接走原文即可。
 */
export function matchesSearch(text: string, query: string): boolean {
  const rawQuery = query.trim().toLowerCase();
  if (!rawQuery) return true;
  if (text.toLowerCase().includes(rawQuery)) return true;

  const compactQuery = squashed(rawQuery);
  if (!compactQuery) return true;

  const full = squashed(pinyin(text, { toneType: 'none' }));
  const initials = squashed(pinyin(text, { toneType: 'none', pattern: 'first' }));
  return full.includes(compactQuery) || initials.includes(compactQuery);
}
