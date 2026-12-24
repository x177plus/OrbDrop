import { deviceById, deviceInteractionChip } from '$lib/stores/devices.svelte';
import type { DeviceInteractionChip, DeviceInteractionTone } from '$lib/stores/devices.svelte';
import type { ConvoRow } from '$lib/stores/chat.svelte';
import { t } from '$lib/i18n.svelte';

/** 一对一会话（OrbDrop 设备）的交互状态胶囊：状态点 + 文案，与设备列表同一套。 */
export type ConvoStatusChip = DeviceInteractionChip;

/**
 * 一对一会话才需要交互状态；群聊/群发不是某一台设备的交互状态。
 * 在线/离线由设备名与图标置灰表达；交互状态始终显示（长连接 / 已配对 / 未配对 / 重连中 / 需配对 / 免配对）。
 */
export function convoStatusChip(
  row: Pick<ConvoRow, 'key' | 'mode' | 'dot'>,
): ConvoStatusChip | null {
  if (row.mode !== 'direct') return null;
  if (isLocalSendConvo(row)) {
    return { tone: 'localsend', label: t('免配对'), dot: 'online', solid: false };
  }
  const dev = deviceById(row.key.slice(4));
  if (!dev) {
    // 设备表里已经没有这一台（离线且未绑定被设备页过滤，或重启后还没再发现），
    // 会话记录却还在（见 chat.convoRows）。关系已无从得知，按「未配对」显示；
    // 不能把整个胶囊省掉，否则这一行会看不出本机与它是什么关系。
    return { tone: 'unbound', label: t('未配对'), dot: 'offline', solid: false };
  }
  return deviceInteractionChip(dev);
}

/** 会话列表头像的配色档位：与设备列表同一套交互状态色；离线由 `.is-offline` 统一置灰。 */
export function convoAvatarTone(
  row: Pick<ConvoRow, 'key' | 'mode' | 'dot'>,
): DeviceInteractionTone | 'offline' | null {
  if (row.mode !== 'direct') return null;
  const chip = convoStatusChip(row);
  if (chip) return chip.tone;
  return isOfflineConvo(row) ? 'offline' : 'unbound';
}

/** 会话列表里的一对一设备行是否离线（用于图标与设备名置灰）；设备已不在表里时按会话行的点兜底。 */
export function isOfflineConvo(row: Pick<ConvoRow, 'key' | 'mode' | 'dot'>): boolean {
  if (row.mode !== 'direct') return false;
  const dev = deviceById(row.key.slice(4));
  return dev ? !dev.online : row.dot === 'offline';
}

/** LocalSend 是协议徽标，不是状态；协议标仍在预览行。 */
export function isLocalSendConvo(row: Pick<ConvoRow, 'key' | 'mode'>): boolean {
  if (row.mode !== 'direct') return false;
  const peerId = row.key.slice(4);
  return deviceById(peerId)?.transport === 'localsend' || peerId.startsWith('ls-');
}
