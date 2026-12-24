import type { ChatFileMsg } from './types';

/**
 * 与后端 `chat.rs::MAX_PER_PEER` 对齐：每台设备的文件消息最多保留 500 条。
 *
 * 后端按整列表落盘、超限时从头裁剪；前端内存列表也必须在追加时裁到同一上限，否则
 * 重启后后端裁掉的旧记录还会留在内存里（搜索结果能搜到、进度更新和持久化一直带着）。
 */
export const CHAT_FILE_KEEP = 500;

/** 还在进行中的文件传输（发送中 / 等对方同意 / 接收中）：裁剪时优先保留。 */
export function isActiveChatFile(f: Pick<ChatFileMsg, 'sending' | 'inviteState'>): boolean {
  return f.sending || f.inviteState === 'pending' || f.inviteState === 'accepted';
}

/**
 * 把一台设备的文件消息列表裁到上限（与后端同一上限）：
 *
 * - 先进中的传输全部保留（超过上限时保留最新的那些）；
 * - 剩余名额留给最新的已结束记录（从尾部往前取），裁剪的是最旧的已结束记录；
 * - 输出保持原来的时间顺序 —— 后端 `set_files` 按整列表落盘、超限时从头丢，
 *   前端先裁到上限，持久化时就不会再传回已经被裁掉的旧数据。
 *
 * 未超限时原样返回同一个数组（不复制）。
 */
export function trimChatFiles(list: ChatFileMsg[], limit = CHAT_FILE_KEEP): ChatFileMsg[] {
  if (limit <= 0) return [];
  if (list.length <= limit) return list;
  const active: number[] = [];
  const ended: number[] = [];
  for (let i = 0; i < list.length; i += 1) {
    if (isActiveChatFile(list[i])) active.push(i);
    else ended.push(i);
  }
  const keepActive = active.length > limit ? active.slice(active.length - limit) : active;
  const slots = limit - keepActive.length;
  const keepEnded = slots > 0 ? ended.slice(Math.max(0, ended.length - slots)) : [];
  const picked = [...keepActive, ...keepEnded].sort((a, b) => a - b);
  return picked.map((i) => list[i]);
}
