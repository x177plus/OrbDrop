import type { PeerDevice, ShareItem, SharePeerGrant } from './types';
import { shareWriteAllowed } from './types';
import { t } from './i18n.svelte';

/**
 * 「共享设置」一次提交的完整状态：与后端 `set_share_access` 同形。
 *
 * - `peerAccess === null`：所有长连接设备，统一用 `allowWriteBack` / `includeHidden`；
 * - `peerAccess` 为数组：仅这些设备可见（含选空`[]`），每台用自己的两项权限。
 */
export interface ShareAccessState {
  peerAccess: SharePeerGrant[] | null;
  allowWriteBack: boolean;
  includeHidden: boolean;
}

/** 把共享项当前生效的权限拷贝成一份可独立编辑的草稿（不共享 store 里的代理对象）。 */
export function shareAccessSnapshot(share: ShareItem): ShareAccessState {
  return {
    peerAccess: share.peerAccess ? share.peerAccess.map((grant) => ({ ...grant })) : null,
    allowWriteBack: shareWriteAllowed(share),
    includeHidden: share.includeHidden === true,
  };
}

/** 是否「仅指定设备」模式（`peerAccess` 为数组，含选空）。 */
export function isShareScoped(share: Pick<ShareItem, 'peerAccess'>): boolean {
  return Array.isArray(share.peerAccess);
}

export function shareGrants(share: Pick<ShareItem, 'peerAccess'>): SharePeerGrant[] {
  return share.peerAccess ?? [];
}

export function shareGrantFor(
  share: Pick<ShareItem, 'peerAccess'>,
  peerId: string,
): SharePeerGrant | undefined {
  return shareGrants(share).find((grant) => grant.peerId === peerId);
}

/** 「所有设备」模式下的统一权限（切回该模式时沿用共享项级字段）。 */
export function shareAllAccess(share: Pick<ShareItem, 'allowWriteBack' | 'includeHidden'>): ShareAccessState {
  return {
    peerAccess: null,
    allowWriteBack: shareWriteAllowed(share),
    includeHidden: share.includeHidden === true,
  };
}

/**
 * 「所有设备」→「仅指定设备」：把当前已配对设备按现有统一权限预选上。
 *
 * 切换那一刻谁看得到、能不能写、含不含隐藏都保持不变，之后逐台调整；新勾选的设备
 * 用 [`newGrantFor`]（写回沿用共享项级策略，隐藏文件默认关）。
 */
export function initialScopedGrants(
  devices: PeerDevice[],
  share: Pick<ShareItem, 'allowWriteBack' | 'includeHidden'>,
): SharePeerGrant[] {
  return devices.map((device) => ({
    peerId: device.id,
    allowWriteBack: shareWriteAllowed(share),
    includeHidden: share.includeHidden === true,
  }));
}

/** 新勾选一台设备时的默认授权：写回沿用共享项级策略，隐藏文件始终默认关。 */
export function newGrantFor(share: Pick<ShareItem, 'allowWriteBack'>, peerId: string): SharePeerGrant {
  return {
    peerId,
    allowWriteBack: shareWriteAllowed(share),
    includeHidden: false,
  };
}

/**
 * 列表行的「只读」标签：只在**所有可见设备都只读**时显示。
 *
 * - 「所有设备」模式 = 共享项级 `allowWriteBack` 关闭；
 * - 「仅指定设备」模式 = 已选设备非空且每一台都只读（选空时不显示：没有可见设备）。
 */
export function shareReadOnly(share: ShareItem): boolean {
  if (!isShareScoped(share)) return !shareWriteAllowed(share);
  const grants = share.peerAccess ?? [];
  return grants.length > 0 && grants.every((grant) => !grant.allowWriteBack);
}

/**
 * 列表行范围 pill 的文字：只在「仅指定设备」模式显示（所有设备模式不占行宽），
 * 紧凑显示已选台数或「未选」。完整权限在「共享设置」弹窗 / 右键菜单里改。
 */
export function shareScopePillLabel(share: ShareItem): string {
  const count = share.peerAccess?.length ?? 0;
  return count > 0 ? t('{n} 台', { n: count }) : t('未选');
}

/** 移动端操作表 / 摘要里的一行权限概览。 */
export function shareAccessSummary(share: ShareItem): string {
  if (!isShareScoped(share)) {
    const parts = [t('所有设备')];
    if (!shareWriteAllowed(share)) parts.push(t('只读'));
    if (share.includeHidden) parts.push(t('含隐藏'));
    return parts.join(' · ');
  }
  const grants = share.peerAccess ?? [];
  const parts = [t('仅指定设备 · {n} 台', { n: grants.length })];
  const ro = grants.filter((grant) => !grant.allowWriteBack).length;
  const hid = grants.filter((grant) => grant.includeHidden).length;
  if (ro > 0) parts.push(t('{n} 台只读', { n: ro }));
  if (hid > 0) parts.push(t('{n} 台含隐藏', { n: hid }));
  return parts.join(' · ');
}

/** 此刻广播会实际送达的长连接设备：共享范围允许 + 已建立长连接。 */
export function shareBroadcastRecipients(share: ShareItem, devices: PeerDevice[]): PeerDevice[] {
  const grants = share.peerAccess;
  return devices.filter(
    (device) =>
      device.connected &&
      (!Array.isArray(grants) || grants.some((grant) => grant.peerId === device.id)),
  );
}
