/**
 * 文件入口的按协议拆批（桌面选文件/拖入、重发与移动文件选择/群发/重发共用同一套规则）。
 *
 * OrbDrop 与 LocalSend 混在同一批目标里时，**不能让 LocalSend 目标影响 OrbDrop 的
 * `staticOnly` 保护**（P0-N01-B 遗留）：两套协议分别调用 `push_paths`，目标列表各只含本协议：
 * - OrbDrop：按四态探测与当前开关分类；关闭实况的 `not_image` 原路径单独成批并传
 *   `staticOnly=true`；暂存静态图/普通批 `staticOnly=false`；Live 原文件 `live=true`。
 * - LocalSend：保持现有协议路径（原路径、覆盖名），不探测 live、不 prepare、不带
 *   `staticOnly/live` 标记，也不使用 OrbDrop 的暂存静态路径。
 */

import { pushPaths } from './api';
import type { LiveProbeState } from './api';
import { allowStaticOnlyBatch, planSendFile, probePaths, resolvePairedLiveEntry } from './liveSend';
import type { ChatQuote, LocalPick, PushBatch } from './types';

export interface TransportTarget {
  id: string;
  transport?: string;
}

export interface SplitTargetIds {
  orbIds: string[];
  lsIds: string[];
}

/** 按传输协议拆分目标 id；LocalSend 只有 `transport === 'localsend'` 才算。 */
export function splitTargetIds(targets: readonly TransportTarget[]): SplitTargetIds {
  const orbIds: string[] = [];
  const lsIds: string[] = [];
  for (const t of targets) {
    if (t.transport === 'localsend') lsIds.push(t.id);
    else orbIds.push(t.id);
  }
  return { orbIds, lsIds };
}

export type NoteOutgoingFiles = (
  peerIds: string[],
  items: LocalPick[],
  batch: PushBatch,
  chatBatchId: string,
  groupId: string,
  at: number,
  live: boolean,
  quote?: ChatQuote | null,
) => void;

export interface SendItemsByProtocolOptions {
  orbIds: readonly string[];
  lsIds: readonly string[];
  chatBatchId: string;
  groupId: string;
  sendLive: boolean;
  /** 失败原因逐条追加（调用方决定怎么提示，与旧 sendPickedItems 同一口径）。 */
  errors: string[];
  note: NoteOutgoingFiles;
}

function errorMessage(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

/**
 * 选中/拖入的一批本机项按目标协议分别发送。
 *
 * OrbDrop 目标按既有规则分批，LocalSend 目标单独走原路径普通推送；两边互不影响。
 */
export async function sendItemsByProtocol(
  items: LocalPick[],
  opts: SendItemsByProtocolOptions,
): Promise<void> {
  const { orbIds, lsIds, chatBatchId, groupId, sendLive, errors, note } = opts;
  if (items.length === 0) return;

  if (orbIds.length > 0) {
    const orbItems = [...items];
    const states: LiveProbeState[] = items.map(() => 'still');
    const paired: boolean[] = items.map(() => false);
    const probeIdx = items.map((it, i) => (!it.isDir ? i : -1)).filter((i) => i >= 0);
    if (probeIdx.length > 0) {
      const probes = await probePaths(probeIdx.map((i) => orbItems[i].path));
      for (let j = 0; j < probeIdx.length; j += 1) {
        const idx = probeIdx[j];
        const resolved = await resolvePairedLiveEntry(orbItems[idx], probes[j] ?? 'unknown');
        orbItems[idx] = resolved.entry;
        states[idx] = resolved.state;
        paired[idx] = resolved.paired;
      }
    }
    const orb = [...orbIds];
    const normalBatch: LocalPick[] = [];
    const staticOnlyBatch: (LocalPick & { staticOnly: boolean })[] = [];
    const preparedBatch: { path: string; name: string; item: LocalPick }[] = [];
    for (let i = 0; i < orbItems.length; i += 1) {
      const it = orbItems[i];
      if (it.isDir) {
        normalBatch.push(it);
        continue;
      }
      const plan = await planSendFile(it.path, it.name, states[i], sendLive);
      if (plan.kind === 'blocked') {
        errors.push(plan.error);
        continue;
      }
      if (plan.kind === 'prepared') {
        const prepared: LocalPick = { ...it, path: plan.path, size: plan.size };
        if (states[i] === 'live' || plan.sourceLive) {
          try {
            const batch = await pushPaths([plan.path], orb, undefined, [it.name], false, groupId || undefined);
            note(orb, [prepared], batch, chatBatchId, groupId, 0, false);
          } catch (e) {
            errors.push(errorMessage(e));
          }
        } else {
          preparedBatch.push({ path: plan.path, name: it.name, item: prepared });
        }
        continue;
      }
      if (plan.live) {
        try {
          const batch = await pushPaths(
            [it.path],
            orb,
            undefined,
            paired[i] ? [it.name] : undefined,
            true,
            groupId || undefined,
          );
          note(orb, [it], batch, chatBatchId, groupId, 0, true);
        } catch (e) {
          errors.push(errorMessage(e));
        }
      } else if (plan.staticOnly) {
        staticOnlyBatch.push({ ...it, staticOnly: true });
      } else {
        normalBatch.push(it);
      }
    }
    if (normalBatch.length > 0 || preparedBatch.length > 0) {
      const allItems = [...normalBatch, ...preparedBatch.map((p) => p.item)];
      const names = [...normalBatch.map(() => ''), ...preparedBatch.map((p) => p.name)];
      try {
        const batch = await pushPaths(
          allItems.map((i) => i.path),
          orb,
          undefined,
          names.some((n) => n !== '') ? names : undefined,
          false,
          groupId || undefined,
        );
        note(orb, allItems, batch, chatBatchId, groupId, 0, false);
      } catch (e) {
        errors.push(errorMessage(e));
      }
    }
    if (staticOnlyBatch.length > 0) {
      try {
        const batch = await pushPaths(
          staticOnlyBatch.map((i) => i.path),
          orb,
          undefined,
          undefined,
          false,
          groupId || undefined,
          null,
          allowStaticOnlyBatch(true, staticOnlyBatch),
        );
        note(orb, staticOnlyBatch, batch, chatBatchId, groupId, 0, false);
      } catch (e) {
        errors.push(errorMessage(e));
      }
    }
  }

  if (lsIds.length > 0) {
    // LocalSend：保持现有协议路径——原路径普通文件推送，不探测/不静态化、不带 staticOnly/live。
    const ls = [...lsIds];
    try {
      const batch = await pushPaths(
        items.map((i) => i.path),
        ls,
        undefined,
        undefined,
        false,
        groupId || undefined,
      );
      note(ls, items, batch, chatBatchId, groupId, 0, false);
    } catch (e) {
      errors.push(errorMessage(e));
    }
  }
}

export interface ResendItem {
  path: string;
  name: string;
  quote?: ChatQuote | null;
}

export interface ResendPick {
  path: string;
  name: string;
  size: number;
  isDir?: boolean;
}

export interface ResendByProtocolOptions {
  orbIds: readonly string[];
  lsIds: readonly string[];
  chatBatchId: string;
  groupId: string;
  sendLive: boolean;
  note: NoteOutgoingFiles;
}

/**
 * 手动重发一条文件消息（桌面 `ctxChatResend`）：按目标协议分别发送。
 * 返回第一条错误（`null` = 两套协议都没报错）；某套协议失败不影响另一套协议照常发送。
 */
export async function resendFileByProtocol(
  item: ResendItem,
  pick: ResendPick,
  opts: ResendByProtocolOptions,
): Promise<string | null> {
  const { orbIds, lsIds, chatBatchId, groupId, sendLive, note } = opts;
  const rename = pick.name !== item.name;
  let firstError: string | null = null;

  if (orbIds.length > 0) {
    const orb = [...orbIds];
    try {
      let sendPath = item.path;
      let sendSize = pick.size;
      let liveFlag = false;
      let staticOnly = false;
      let needsName = rename;
      if (!pick.isDir) {
        // 重发不沿用旧记录的 live 标记或扩展名猜测：重新按内容探测并走当前开关策略。
        const probeState = (await probePaths([item.path]))[0] ?? 'unknown';
        const resolvedEntry = await resolvePairedLiveEntry(
          { path: item.path, name: item.name, size: pick.size },
          probeState,
        );
        const state = resolvedEntry.state;
        if (resolvedEntry.paired) {
          sendPath = resolvedEntry.entry.path;
          sendSize = resolvedEntry.entry.size;
          needsName = true;
        }
        const plan = await planSendFile(resolvedEntry.entry.path, item.name, state, sendLive);
        if (plan.kind === 'blocked') throw new Error(plan.error);
        if (plan.kind === 'prepared') {
          sendPath = plan.path;
          sendSize = plan.size;
          needsName = true;
        } else {
          liveFlag = plan.live;
          staticOnly = allowStaticOnlyBatch(true, [{ staticOnly: plan.staticOnly }]);
        }
      }
      const batch = await pushPaths(
        [sendPath],
        orb,
        undefined,
        needsName ? [item.name] : undefined,
        liveFlag,
        groupId || undefined,
        item.quote ?? null,
        staticOnly,
      );
      note(
        orb,
        [{ path: sendPath, name: item.name, isDir: pick.isDir === true, size: sendSize }],
        batch,
        chatBatchId,
        groupId,
        0,
        liveFlag,
        item.quote ?? null,
      );
    } catch (e) {
      firstError ??= errorMessage(e);
    }
  }

  if (lsIds.length > 0) {
    const ls = [...lsIds];
    try {
      const batch = await pushPaths(
        [item.path],
        ls,
        undefined,
        rename ? [item.name] : undefined,
        false,
        groupId || undefined,
        item.quote ?? null,
      );
      note(
        ls,
        [{ path: item.path, name: item.name, isDir: pick.isDir === true, size: pick.size }],
        batch,
        chatBatchId,
        groupId,
        0,
        false,
        item.quote ?? null,
      );
    } catch (e) {
      firstError ??= errorMessage(e);
    }
  }

  return firstError;
}
