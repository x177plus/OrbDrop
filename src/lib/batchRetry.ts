/**
 * 「重试失败设备」的拆批与部分成功记账（P1-NEW-09）。
 *
 * 旧实现只在全部子批都成功时删掉旧卡；前面已成功提交的子批（例如关闭实况时先发的暂存
 * 静态图批）仍留在 `sourcePaths` 里，下一次重试会重复发送。这里按目标协议/路径子批逐次
 * 记账：每个目标各自保留尚未成功提交的源路径，子批成功后立即从旧卡移除并回写；部分失败时
 * 旧卡只剩失败路径/目标，全部成功才删卡；并发点击用 batchId 锁挡住。
 */

import { pathPicks, pushPaths } from './api';
import type { LiveProbeState } from './api';
import { allowStaticOnlyBatch, planSendFile, probePaths, resolvePairedLiveEntry } from './liveSend';
import type { LocalPick, PushBatch, PushTarget } from './types';

export interface FailedBatchRetryHost {
  /** 目标是否 LocalSend（缺省按 OrbDrop 处理；transport 来自失败批快照）。 */
  isLocalSend(peerId: string, transport?: PushTarget['transport']): boolean;
  onError(error: string): void;
  /** 部分成功后的旧卡更新（调用方替换 `pushBatches` 中的同 batchId 项）。 */
  updateBatch(batch: PushBatch): void;
  /** 全部重试工作已成功提交：移除旧卡。 */
  dropBatch(batchId: string): void;
}

interface TargetWork {
  target: PushTarget;
  paths: string[];
  names: string[];
}

interface OrbJob {
  sourcePath: string;
  path: string;
  name: string;
  overrideName: boolean;
  live: boolean;
}

interface OrbEntry {
  sourcePath: string;
  path: string;
  name: string;
  overrideName: boolean;
}

function targetKey(t: PushTarget): string {
  return `${t.peerId}\u0000${t.inviteId ?? ''}`;
}

function errorMessage(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

export interface FailedBatchRetrier {
  retry(batch: PushBatch, sendLive: boolean): Promise<void>;
}

export function createFailedBatchRetrier(host: FailedBatchRetryHost): FailedBatchRetrier {
  const locks = new Set<string>();
  const pending = new Map<string, TargetWork[]>();

  function removeFromEntries(entries: TargetWork[], removed: readonly string[]): void {
    if (removed.length === 0) return;
    const set = new Set(removed);
    for (const w of entries) {
      if (!w.paths.some((p) => set.has(p))) continue;
      const nextPaths: string[] = [];
      const nextNames: string[] = [];
      for (let i = 0; i < w.paths.length; i += 1) {
        if (set.has(w.paths[i])) continue;
        nextPaths.push(w.paths[i]);
        nextNames.push(w.names[i] ?? '');
      }
      w.paths = nextPaths;
      w.names = nextNames;
    }
  }

  async function retry(batch: PushBatch, sendLive: boolean): Promise<void> {
    const batchId = batch.batchId;
    if (locks.has(batchId)) return;
    const basePaths = [...(batch.sourcePaths ?? [])];
    let work = pending.get(batchId);
    if (!work) {
      const failedTargets = batch.targets.filter((t) => t.state === 'failed' || t.state === 'rejected');
      if (failedTargets.length === 0 || basePaths.length === 0) return;
      const baseNames = basePaths.map((_, i) =>
        batch.sourceNames && batch.sourceNames.length === basePaths.length
          ? (batch.sourceNames[i] ?? '').trim()
          : '',
      );
      work = failedTargets.map((target) => ({
        target,
        paths: [...basePaths],
        names: [...baseNames],
      }));
      pending.set(batchId, work);
    }
    if (!work.some((w) => w.paths.length > 0)) {
      pending.delete(batchId);
      host.dropBatch(batchId);
      return;
    }

    locks.add(batchId);
    let current = batch;
    const syncBatch = () => {
      const all = pending.get(batchId);
      if (!all) return;
      const active = all.filter((w) => w.paths.length > 0);
      if (active.length === 0) {
        pending.delete(batchId);
        host.dropBatch(batchId);
        return;
      }
      const unionPaths: string[] = [];
      const unionNames: string[] = [];
      for (const w of active) {
        for (let i = 0; i < w.paths.length; i += 1) {
          const p = w.paths[i];
          const idx = unionPaths.indexOf(p);
          if (idx < 0) {
            unionPaths.push(p);
            unionNames.push(w.names[i] ?? '');
          } else if (!unionNames[idx] && w.names[i]) {
            unionNames[idx] = w.names[i];
          }
        }
      }
      const activeByKey = new Map(active.map((w) => [targetKey(w.target), w]));
      const allKeys = new Set(all.map((w) => targetKey(w.target)));
      const targets = current.targets.map((t) => {
        if (t.state !== 'failed' && t.state !== 'rejected') return t;
        const key = targetKey(t);
        if (activeByKey.has(key) || !allKeys.has(key)) return t;
        return { ...t, state: 'done' as const, error: null };
      });
      const failed = targets.filter((t) => t.state === 'failed' || t.state === 'rejected').length;
      if (failed === 0) {
        pending.delete(batchId);
        host.dropBatch(batchId);
        return;
      }
      const next: PushBatch = {
        ...current,
        sourcePaths: unionPaths,
        sourceNames: unionNames.some((n) => n !== '') ? unionNames : undefined,
        count: unionPaths.length,
        targets,
        failed,
        done: targets.filter((t) => t.state === 'done').length,
        waiting: targets.filter(
          (t) => t.state === 'queued' || t.state === 'invited' || t.state === 'sending',
        ).length,
      };
      current = next;
      host.updateBatch(next);
    };

    async function processOrbGroup(targetIds: string[], entries: TargetWork[]): Promise<void> {
      const paths = [...entries[0].paths];
      const names = [...entries[0].names];
      let metas: LocalPick[];
      try {
        metas = await pathPicks(paths);
      } catch (e) {
        host.onError(errorMessage(e));
        return;
      }
      const picks = paths.map((p, i) => {
        const meta = metas[i];
        const pickedName = meta?.name || p.split(/[\\/]/).pop() || p;
        const provided = (names[i] ?? '').trim();
        return {
          path: p,
          name: pickedName,
          displayName: provided || pickedName,
          overrideName: provided !== '',
          isDir: meta?.isDir === true,
          size: meta?.size ?? 0,
        };
      });
      const sourcePaths = picks.map((p) => p.path);
      const states: LiveProbeState[] = picks.map(() => 'still');
      const probeIdx = picks.map((p, i) => (!p.isDir ? i : -1)).filter((i) => i >= 0);
      if (probeIdx.length > 0) {
        const probes = await probePaths(probeIdx.map((i) => picks[i].path));
        for (let j = 0; j < probeIdx.length; j += 1) {
          const idx = probeIdx[j];
          const resolved = await resolvePairedLiveEntry(
            { path: picks[idx].path, name: picks[idx].displayName, size: picks[idx].size },
            probes[j] ?? 'unknown',
          );
          if (resolved.paired) {
            picks[idx] = {
              ...picks[idx],
              path: resolved.entry.path,
              size: resolved.entry.size,
              overrideName: true,
            };
          }
          states[idx] = resolved.state;
        }
      }
      const liveJobs: OrbJob[] = [];
      const normalEntries: OrbEntry[] = [];
      const staticOnlyEntries: (OrbEntry & { staticOnly: boolean })[] = [];
      for (let i = 0; i < picks.length; i += 1) {
        const pick = picks[i];
        const sourcePath = sourcePaths[i];
        if (pick.isDir) {
          normalEntries.push({
            sourcePath,
            path: pick.path,
            name: pick.displayName,
            overrideName: pick.overrideName,
          });
          continue;
        }
        const plan = await planSendFile(pick.path, pick.displayName, states[i], sendLive);
        if (plan.kind === 'blocked') {
          host.onError(plan.error);
          return;
        }
        if (plan.kind === 'prepared') {
          if (states[i] === 'live' || plan.sourceLive) {
            liveJobs.push({
              sourcePath,
              path: plan.path,
              name: pick.displayName,
              overrideName: true,
              live: false,
            });
          } else {
            normalEntries.push({
              sourcePath,
              path: plan.path,
              name: pick.displayName,
              overrideName: true,
            });
          }
          continue;
        }
        if (plan.live) {
          liveJobs.push({
            sourcePath,
            path: pick.path,
            name: pick.displayName,
            overrideName: pick.overrideName,
            live: true,
          });
        } else if (plan.staticOnly) {
          staticOnlyEntries.push({
            sourcePath,
            path: pick.path,
            name: pick.displayName,
            overrideName: pick.overrideName,
            staticOnly: true,
          });
        } else {
          normalEntries.push({
            sourcePath,
            path: pick.path,
            name: pick.displayName,
            overrideName: pick.overrideName,
          });
        }
      }
      for (const job of liveJobs) {
        try {
          await pushPaths(
            [job.path],
            targetIds,
            undefined,
            job.overrideName ? [job.name] : undefined,
            job.live,
            current.groupId,
            current.quote ?? null,
          );
          removeFromEntries(entries, [job.sourcePath]);
          syncBatch();
          if (!pending.has(batchId)) return;
        } catch (e) {
          host.onError(errorMessage(e));
        }
      }
      if (normalEntries.length > 0) {
        const batchNames = normalEntries.map((e) => (e.overrideName ? e.name : ''));
        try {
          await pushPaths(
            normalEntries.map((e) => e.path),
            targetIds,
            undefined,
            batchNames.some((n) => n !== '') ? batchNames : undefined,
            false,
            current.groupId,
            current.quote ?? null,
          );
          removeFromEntries(entries, normalEntries.map((e) => e.sourcePath));
          syncBatch();
          if (!pending.has(batchId)) return;
        } catch (e) {
          host.onError(errorMessage(e));
        }
      }
      if (staticOnlyEntries.length > 0) {
        const batchNames = staticOnlyEntries.map((e) => (e.overrideName ? e.name : ''));
        try {
          await pushPaths(
            staticOnlyEntries.map((e) => e.path),
            targetIds,
            undefined,
            batchNames.some((n) => n !== '') ? batchNames : undefined,
            false,
            current.groupId,
            current.quote ?? null,
            allowStaticOnlyBatch(true, staticOnlyEntries),
          );
          removeFromEntries(entries, staticOnlyEntries.map((e) => e.sourcePath));
          syncBatch();
        } catch (e) {
          host.onError(errorMessage(e));
        }
      }
    }

    async function processLocalSendGroup(targetIds: string[], entries: TargetWork[]): Promise<void> {
      const paths = [...entries[0].paths];
      const names = [...entries[0].names];
      try {
        // LocalSend：保持现有协议路径，不探测/不静态化、不带 staticOnly/live 标记。
        await pushPaths(
          paths,
          targetIds,
          undefined,
          names.some((n) => n !== '') ? names : undefined,
          false,
          current.groupId,
          current.quote ?? null,
        );
        removeFromEntries(entries, paths);
        syncBatch();
      } catch (e) {
        host.onError(errorMessage(e));
      }
    }

    try {
      const groups = new Map<string, { localSend: boolean; entries: TargetWork[] }>();
      for (const w of work) {
        if (w.paths.length === 0) continue;
        const localSend = host.isLocalSend(w.target.peerId, w.target.transport);
        const sig = `${localSend ? 'ls' : 'orb'}|${w.paths.join('\u0000')}`;
        let group = groups.get(sig);
        if (!group) {
          group = { localSend, entries: [] };
          groups.set(sig, group);
        }
        group.entries.push(w);
      }
      for (const group of groups.values()) {
        if (!pending.has(batchId)) return;
        const targetIds = group.entries.map((w) => w.target.peerId);
        if (group.localSend) await processLocalSendGroup(targetIds, group.entries);
        else await processOrbGroup(targetIds, group.entries);
      }
    } finally {
      locks.delete(batchId);
    }
  }

  return {
    retry,
  };
}
