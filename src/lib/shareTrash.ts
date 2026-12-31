import type { ShareTrashEntry, ShareTrashItem, ShareTrashList } from './types';

/**
 * 共享项回收站的前端纯函数（桌面端弹窗与移动端底板共用，便于单测覆盖）：
 * 分组、显示名、用量汇总、保留天数 / 操作标签、能否恢复。
 */

export interface TrashGroup {
  shareId: string;
  shareName: string;
  shareExists: boolean;
  entries: ShareTrashItem[];
}

/** 全局回收站按共享项分组（保持条目原有顺序：最新在前）。 */
export function groupTrashEntries(entries: ShareTrashItem[]): TrashGroup[] {
  const map = new Map<string, TrashGroup>();
  for (const entry of entries) {
    let group = map.get(entry.shareId);
    if (!group) {
      group = {
        shareId: entry.shareId,
        shareName: entry.shareName || entry.shareId,
        shareExists: entry.shareExists,
        entries: [],
      };
      map.set(entry.shareId, group);
    }
    if (!entry.shareExists) group.shareExists = false;
    group.entries.push(entry);
  }
  return [...map.values()];
}

/** 条目名：取 relPath 的最后一段；单文件共享项根（空路径）退回共享项显示名。 */
export function trashItemName(entry: ShareTrashEntry, fallbackShare: string): string {
  if (entry.relPath) {
    const base = entry.relPath.slice(entry.relPath.lastIndexOf('/') + 1);
    if (base) return base;
  }
  return entry.shareName || fallbackShare;
}

/** 用量：作用域为单个共享项时取共享项用量（不受 relPath 筛选影响），否则取全局用量。 */
export function trashUsageTotals(
  list: ShareTrashList | null,
  scopeShareId: string | null,
  fallbackEntries: ShareTrashItem[],
): { count: number; bytes: number } {
  const sum = fallbackEntries.reduce((acc, e) => acc + e.size, 0);
  if (scopeShareId) {
    return {
      count: list?.shareCount ?? fallbackEntries.length,
      bytes: list?.shareBytes ?? sum,
    };
  }
  return {
    count: list?.totalCount ?? fallbackEntries.length,
    bytes: list?.totalBytes ?? sum,
  };
}

/** 共享项已移除或路径不可用时只允许另存为，不提供恢复。 */
export function canRestoreTrashItem(entry: Pick<ShareTrashItem, 'shareAvailable'>): boolean {
  return entry.shareAvailable;
}

export function trashRetentionText(
  days: number,
  translate: (key: string, params?: Record<string, string | number | undefined>) => string,
): string {
  return days === 0 ? translate('永久保留') : translate('保留 {days} 天', { days });
}

export function trashOpLabel(
  op: string,
  translate: (key: string) => string,
): string {
  return op === 'delete' ? translate('已删除') : translate('已覆盖');
}
