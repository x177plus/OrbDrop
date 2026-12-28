/**
 * 输入区草稿与外部失败恢复控制器（桌面 `ConvoPanel` / 移动 `ChatScreen` 共用）。
 *
 * 把原先散在组件里的 `draftSeenKey`/`draftSeenVersion`/`pendingRestore`、IME 延迟合入、
 * 图片认领/插入期间的外部草稿恢复延迟（P1-NEW-07）与认领完成后的 DOM→草稿同步收敛到
 * 可单测的控制器，组件只负责提供当前目标与 DOM 写入后的光标/占位刷新。
 */

import {
  applyComposer,
  composerTargetAlive,
  mergeRestoredDraft,
  paintWhenNotComposing,
  serializeComposer,
  type ComposerSeg,
  type ComposerTarget,
} from './composer';

export interface ComposerDraftStoreBinding {
  versionOf(key: string): number;
  segsOf(key: string): ComposerSeg[];
  restoreOf(key: string): { version: number; prefix: ComposerSeg[] } | null;
  setSegs(key: string, segs: ComposerSeg[]): void;
}

export interface ComposerDraftControllerDeps {
  store: ComposerDraftStoreBinding;
  currentKey(): string;
  currentEl(): HTMLElement | null;
  currentEpoch(): number;
  isComposing(target: ComposerTarget): boolean;
  isBusy?(target: ComposerTarget): boolean;
  markEmpty?(): void;
  restoreCaret?(el: HTMLElement): void;
}

export interface PendingRestoreInfo {
  target: ComposerTarget;
  version: number;
  prefix: ComposerSeg[];
}

export interface ComposerDraftController {
  /** 切换会话/重置输入区目标：丢掉旧会话挂起的恢复前缀（不碰新目标）。 */
  resetTarget(): void;
  /** 发送提交后重画/记录当前草稿版本：清掉旧恢复前缀，后续常规输入不被重画。 */
  markApplied(key: string, version: number): void;
  /** 把当前 store 草稿重画进当前输入区（切会话/浮层重开/提交后）。 */
  paintCurrent(): boolean;
  /** 消费一次外部草稿版本（发送失败恢复等）。 */
  applyExternalDraft(target: ComposerTarget, version: number): void;
  /** 把输入区此刻的 DOM 序列化进 store（有挂起恢复前缀时拼在前面）。 */
  syncDraft(expected?: ComposerTarget): void;
  /** 组合结束后的延迟合入（IME）。 */
  finishPendingRestore(): boolean;
  /** 图片认领/插入一轮结束后的收尾：先同步最新 DOM，再合入挂起的失败前缀。 */
  finishAfterWork(target: ComposerTarget): boolean;
  /** 测试/调试：当前挂起的恢复前缀与已消费版本。 */
  pendingRestoreInfo(): PendingRestoreInfo | null;
  seenInfo(): { key: string; version: number };
}

function sameTarget(a: ComposerTarget, b: ComposerTarget): boolean {
  return a.key === b.key && a.el === b.el && a.epoch === b.epoch;
}

export function createComposerDraftController(
  deps: ComposerDraftControllerDeps,
): ComposerDraftController {
  let draftSeenKey = '';
  let draftSeenVersion = 0;
  let pendingRestore: PendingRestoreInfo | null = null;

  function alive(target: ComposerTarget): boolean {
    return composerTargetAlive(target, deps.currentKey(), deps.currentEl(), deps.currentEpoch());
  }

  function currentTarget(): ComposerTarget | null {
    const key = deps.currentKey();
    const el = deps.currentEl();
    if (!key || !el) return null;
    return { key, el, epoch: deps.currentEpoch() };
  }

  function commitPending(p: PendingRestoreInfo): void {
    // 认领/插入/IME 结束：先把最新 DOM（含已认领图片路径 + 期间新输入）写进草稿并合并失败
    // 前缀，再按 store 最新草稿重画，保证 old + new + 图片都在且顺序稳定。
    const domSegs = serializeComposer(p.target.el);
    deps.store.setSegs(p.target.key, mergeRestoredDraft(p.prefix, domSegs));
    deps.markEmpty?.();
    applyComposer(p.target.el, deps.store.segsOf(p.target.key));
    deps.markEmpty?.();
    draftSeenKey = p.target.key;
    draftSeenVersion = deps.store.versionOf(p.target.key);
    deps.restoreCaret?.(p.target.el);
  }

  function finishPendingRestore(): boolean {
    const p = pendingRestore;
    if (!p) return false;
    if (!alive(p.target)) {
      pendingRestore = null;
      return false;
    }
    if (deps.isComposing(p.target) || deps.isBusy?.(p.target)) return false;
    pendingRestore = null;
    commitPending(p);
    return true;
  }

  function syncDraft(expected?: ComposerTarget): void {
    const target = currentTarget();
    if (!target) return;
    if (expected && !alive(expected)) return;
    const segs = serializeComposer(target.el);
    const activePending = pendingRestore && sameTarget(pendingRestore.target, target) ? pendingRestore : null;
    deps.store.setSegs(target.key, mergeRestoredDraft(activePending?.prefix ?? null, segs));
    deps.markEmpty?.();
  }

  function paintCurrent(): boolean {
    const target = currentTarget();
    if (!target) return false;
    const version = deps.store.versionOf(target.key);
    applyComposer(target.el, deps.store.segsOf(target.key));
    deps.markEmpty?.();
    draftSeenKey = target.key;
    draftSeenVersion = version;
    pendingRestore = null;
    return true;
  }

  function applyExternalDraft(target: ComposerTarget, version: number): void {
    if (!alive(target)) return;
    const currentPending = pendingRestore;
    const activePending =
      currentPending !== null && sameTarget(currentPending.target, target) ? currentPending : null;
    if (activePending && activePending.version === version) return;
    if (!activePending && draftSeenKey === target.key && draftSeenVersion === version) return;
    const composing = deps.isComposing(target);
    const busy = deps.isBusy?.(target) ?? false;
    if (composing || busy) {
      const restore = deps.store.restoreOf(target.key);
      const fresh = restore && restore.version === version ? restore.prefix : [];
      const prior = activePending ? activePending.prefix : [];
      pendingRestore = { target, version, prefix: [...fresh, ...prior] };
      if (composing) {
        paintWhenNotComposing(target.el, () => finishPendingRestore(), target);
      }
      return;
    }
    pendingRestore = null;
    applyComposer(target.el, deps.store.segsOf(target.key));
    deps.markEmpty?.();
    draftSeenKey = target.key;
    draftSeenVersion = version;
    deps.restoreCaret?.(target.el);
  }

  function finishAfterWork(target: ComposerTarget): boolean {
    if (!alive(target)) return false;
    const p = pendingRestore && sameTarget(pendingRestore.target, target) ? pendingRestore : null;
    if (!p) {
      syncDraft(target);
      return false;
    }
    if (deps.isComposing(target)) {
      paintWhenNotComposing(target.el, () => finishPendingRestore(), target);
      return false;
    }
    if (deps.isBusy?.(target)) return false;
    pendingRestore = null;
    commitPending(p);
    return true;
  }

  return {
    resetTarget() {
      pendingRestore = null;
    },
    markApplied(key: string, version: number) {
      pendingRestore = null;
      draftSeenKey = key;
      draftSeenVersion = version;
    },
    paintCurrent,
    applyExternalDraft,
    syncDraft,
    finishPendingRestore,
    finishAfterWork,
    pendingRestoreInfo() {
      return pendingRestore ? { ...pendingRestore, prefix: [...pendingRestore.prefix] } : null;
    },
    seenInfo() {
      return { key: draftSeenKey, version: draftSeenVersion };
    },
  };
}
