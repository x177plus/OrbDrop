import type { ShareItem } from '$lib/types';
import type { ShareAccessState, DeviceShareChange } from '$lib/shareAccess';
import * as api from '$lib/api';

// Svelte 5 rune-based store: reactive at module level.
let items = $state<ShareItem[]>([]);
let loading = $state(false);
let error = $state<string | null>(null);
let serverPort = $state(0);
/** 请求序号：多选添加会并发触发多次 `loadShares`，旧响应不能覆盖新列表。 */
let loadSeq = 0;

export function getShares() { return items; }
export function isSharesLoading() { return loading; }
/** 最近一次 `list_shares` 的失败原因；成功一次就清空。桌面端只是多一种可读的状态。 */
export function getSharesError() { return error; }
export function getServerPort() { return serverPort; }
export function setServerPort(p: number) { serverPort = p; }

export async function loadShares() {
  const seq = ++loadSeq;
  loading = true;
  error = null;
  try {
    const next = await api.listShares();
    if (seq === loadSeq) items = next;
  } catch (e) {
    if (seq === loadSeq) {
      error = e instanceof Error ? e.message : String(e);
      console.error('Failed to load shares:', e);
    }
  } finally {
    if (seq === loadSeq) loading = false;
  }
}

/**
 * 登记一条共享项。返回后端那一份 —— **重复登记同一条路径时返回的是已经存在的那一项**
 * （`add_share` 按路径去重，见其注释）：调用方靠"回来的 id 是不是本来就有的"区分
 * 「已添加」与「已在共享项里」。
 */
export async function addShare(path: string): Promise<ShareItem> {
  const item = await api.addShare(path);
  await loadShares();
  return item;
}

export async function removeShare(id: string) {
  await api.removeShare(id);
  await loadShares();
}

export async function renameShare(id: string, name: string) {
  await api.renameShare(id, name);
  await loadShares();
}

/**
 * 按给定 id 顺序重排共享项（拖拽手柄 / 右键上移下移）。
 *
 * 先乐观更新本地列表（松手即到位），后端失败时重新拉一份真实顺序并抛错给调用方提示。
 * 递增 `loadSeq` 让更早发出的 `loadShares` 响应作废，避免旧顺序晚到把新顺序盖回去。
 */
export async function reorderShares(ids: string[]) {
  const previous = items;
  const byId = new Map(items.map((s) => [s.id, s]));
  const valid = ids.length === items.length
    && new Set(ids).size === ids.length
    && ids.every((id) => byId.has(id));
  if (valid) {
    loadSeq += 1;
    items = ids.map((id) => byId.get(id)!);
  }
  try {
    await api.reorderShares(ids);
  } catch (e) {
    // 失败先把乐观顺序退回去（重拉也失败时界面不至于停在未保存的顺序上），再取后端真实清单。
    if (valid) items = previous;
    await loadShares();
    throw e;
  }
}

export async function toggleBroadcast(id: string, enabled: boolean) {
  await api.toggleBroadcast(id, enabled);
  await loadShares();
}

/** 同一共享项的权限写入串行化：连点 chip 时后一笔不能被前一笔的晚到响应盖回去。 */
const accessQueues = new Map<string, Promise<void>>();

/**
 * 保存共享项的共享范围与权限（含「仅指定设备」的逐台授权）。
 *
 * 先乐观改本地这一份（chip / 勾选立即响应），再按顺序提交给后端；失败时重新拉取真实配置
 * 并把错误抛给调用方提示。未广播时也允许修改（后端照存，下次开启广播才生效）。
 */
export async function setShareAccess(id: string, state: ShareAccessState): Promise<void> {
  items = items.map((s) => (s.id === id ? { ...s, ...state } : s));
  const run = async () => {
    try {
      await api.setShareAccess(id, state.peerAccess, state.allowWriteBack, state.includeHidden);
    } catch (e) {
      await loadShares();
      throw e;
    }
  };
  const previous = accessQueues.get(id) ?? Promise.resolve();
  const tail = previous.catch(() => undefined).then(run);
  accessQueues.set(id, tail);
  try {
    await tail;
  } finally {
    if (accessQueues.get(id) === tail) accessQueues.delete(id);
  }
}

/**
 * 从设备页保存这台设备能看的共享项与权限：后端按当前已配对设备原子提交（必要时把
 * 「所有设备」材料化成「仅指定设备」），成功后重拉共享项，本机共享设置与设备页两处同步。
 */
export async function setDeviceShareAccess(peerId: string, changes: DeviceShareChange[]): Promise<void> {
  if (changes.length === 0) return;
  await api.setDeviceShareAccess(peerId, changes);
  await loadShares();
}
