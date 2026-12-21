import type { BlockedPeer } from '$lib/types';

/** 已拉黑设备的显示名：有备注时「备注(设备名)」，与设备行同一口径。 */
export function blockedDeviceName(b: BlockedPeer): string {
  const remark = b.remark?.trim();
  if (remark) return `${remark}(${b.name || b.id})`;
  return b.name || b.id;
}

/** 已拉黑设备的副信息：地址 / LocalSend；缺地址时用调用方传入的「地址未知」。 */
export function blockedDeviceMeta(b: BlockedPeer, unknown: string): string {
  const addr = b.ip && b.port ? `${b.ip}:${b.port}` : unknown;
  return b.transport === 'localsend' ? `${addr} · LocalSend` : addr;
}
