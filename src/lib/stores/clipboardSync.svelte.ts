import { listen } from '@tauri-apps/api/event';
import * as api from '$lib/api';

/**
 * 剪贴板同步的**界面状态**（只存开/等同意/申请中，绝不保存剪贴板内容）。
 *
 * 后端每次状态变化发 `clipboard://changed`，这里重新拉一次小快照（数量 = 设备数）。
 * 缺省 = `off`。是否显示图标由设备行/会话行按「已配对 + 长连接在线 + 非 LocalSend」决定。
 */
export type ClipboardSyncUiState = 'off' | 'requesting' | 'incoming' | 'on';

type Entry = { state: 'on' | 'requesting' | 'incoming'; requestId?: string };

let entries = $state<Record<string, Entry>>({});
let loaded = false;
let loading: Promise<void> | null = null;

function apply(list: api.ClipboardSyncPeerState[]): void {
  const next: Record<string, Entry> = {};
  for (const item of list) {
    if (!item.peerId) continue;
    next[item.peerId] = item.requestId
      ? { state: item.state, requestId: item.requestId }
      : { state: item.state };
  }
  entries = next;
}

export async function loadClipboardSync(): Promise<void> {
  if (loading) return loading;
  loading = api
    .clipboardSyncSnapshot()
    .then((list) => {
      apply(list ?? []);
      loaded = true;
    })
    .catch((e) => {
      console.error('clipboard sync snapshot failed:', e);
    })
    .finally(() => {
      loading = null;
    });
  return loading;
}

export function ensureClipboardSyncLoaded(): void {
  if (!loaded && !loading) void loadClipboardSync();
}

export function clipboardSyncState(peerId: string): ClipboardSyncUiState {
  ensureClipboardSyncLoaded();
  return entries[peerId]?.state ?? 'off';
}

export function clipboardSyncRequestId(peerId: string): string | undefined {
  return entries[peerId]?.requestId;
}

export async function requestClipboardSync(peerId: string): Promise<void> {
  await api.clipboardSyncRequest(peerId);
  await loadClipboardSync();
}

export async function cancelClipboardSync(peerId: string): Promise<void> {
  await api.clipboardSyncCancel(peerId);
  await loadClipboardSync();
}

export async function disableClipboardSync(peerId: string): Promise<void> {
  await api.clipboardSyncDisable(peerId);
  await loadClipboardSync();
}

/** 接受当前挂着的申请（调用方给 requestId）。 */
export async function acceptClipboardSyncRequest(requestId: string): Promise<string> {
  const peerName = await api.clipboardSyncAccept(requestId);
  await loadClipboardSync();
  return peerName;
}

export async function rejectClipboardSyncRequest(requestId: string): Promise<void> {
  await api.clipboardSyncReject(requestId);
  await loadClipboardSync();
}

// 模块级登记：整个前端只存一份状态。
void listen('clipboard://changed', () => {
  void loadClipboardSync();
});
