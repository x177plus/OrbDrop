/**
 * 实况照片发送链路的共用判定与提示（桌面 / 移动 / 输入区 / 文件选择 / 重发 / 重试都走这一份）。
 *
 * 探测结果是四态（`live` / `still` / `not_image` / `unknown`），后端按内容嗅探不依赖扩展名：
 * - 开关开启：`live` 走原文件 `push_paths(live=true)`；`still` / `unknown` / `not_image`
 *   走普通图片/文件逻辑（`live=false`），不得卡死。
 * - 开关关闭：`not_image` 按普通文件照常发送（原路径推送必须带 `staticOnly=true`，由后端
 *   在清单构建、重启恢复与每次实际读字节前重新确认源仍是 `not_image`）；`live` / `still` /
 *   `unknown` 一律经 `live_prepare_static` 原子准备发送字节（不信任草稿缓存的 `liveState`，
 *   也不信任扩展名），reject 或返回原路径即拦截、不调用任何发送接口并保留草稿/给出提示。
 *   `unknown` 即便 prepare 意外成功也不发送（保守拦截）。
 */

import { liveMaterializePaired, livePrepareStatic, liveProbe, type LivePaired, type LivePreparedStatic, type LiveProbeState } from './api';
import { getLocale, t } from './i18n.svelte';

/** 四态探测里拿不到结果（缺项 / 非法 / 旧数据）一律按 `unknown`。 */
export function probeStateOf(state: LiveProbeState | undefined | null): LiveProbeState {
  return state === 'live' || state === 'still' || state === 'not_image' || state === 'unknown'
    ? state
    : 'unknown';
}

/**
 * 批量探测这些路径（调用方只传非目录文件；LocalSend 目标不调）。
 * 命令 reject、短数组、缺项或非法值一律收敛为 `unknown`，永不 reject。
 */
export async function probePaths(paths: readonly string[]): Promise<LiveProbeState[]> {
  if (paths.length === 0) return [];
  try {
    const probes = await liveProbe([...paths]);
    return paths.map((_, i) => probeStateOf(probes[i]?.state));
  } catch {
    return paths.map(() => 'unknown');
  }
}

/** 静态准备失败的可读提示（中文界面带后端原因，非中文只给翻译后的通用提示）。 */
export function livePrepareFailureMessage(e: unknown, name: string): string {
  const raw = e instanceof Error ? e.message : typeof e === 'string' ? e : '';
  const reason = getLocale() === 'zh-CN' ? raw.trim() : '';
  return reason
    ? t('无法安全转为静态图，未发送「{name}」：{reason}', { name, reason })
    : t('无法安全转为静态图，未发送「{name}」', { name });
}

/**
 * 关闭实况发送时原子准备静态发送文件：reject、空路径、非正大小或仍指原文件一律抛错，
 * 调用方据此保留草稿/记录，绝不回退发送原文件。
 */
export async function prepareLiveStaticOrThrow(path: string, name: string): Promise<LivePreparedStatic> {
  let st: LivePreparedStatic;
  try {
    st = await livePrepareStatic(path);
  } catch (e) {
    throw new Error(livePrepareFailureMessage(e, name));
  }
  if (
    !st ||
    typeof st.path !== 'string' ||
    !st.path ||
    st.path === path ||
    typeof st.size !== 'number' ||
    !(st.size > 0)
  ) {
    throw new Error(t('无法安全转为静态图，未发送「{name}」', { name }));
  }
  return st;
}

/** 关闭实况发送时无法确认探测结果（unknown）的拦截提示。 */
export function liveUnknownBlockedMessage(name: string): string {
  return t('无法确认「{name}」是否为实况照片，未发送（可重试或开启「发送实况照片」）', { name });
}

/** 发送链路上可尝试 vivo 双文件配对的条目（本机路径 / 显示名 / 字节数）。 */
export interface PairableLiveEntry {
  path: string;
  name: string;
  size: number;
}

export interface ResolvedLiveEntry<T extends PairableLiveEntry> {
  entry: T;
  state: LiveProbeState;
  /** 命中 vivo 双文件配对合成：`entry.path` 已换成合成后的标准单文件路径，`state` 为 live。 */
  paired: boolean;
}

/**
 * vivo 双文件实况（JPG + 同目录同 stem MP4，尾部 livephoto ID 配对）发送入口共用判定：
 * 只有探测为 `unknown` 时才尝试让后端合成标准单文件 JPEG+MP4 暂存副本；命中则替换路径、
 * 更新总大小并置 `live` 状态（保留原显示名）；非 `unknown`、未配对或任何失败原样返回，
 * 不改变普通图片与其他品牌的行为。不依赖 DOM，桌面/移动/输入区/文件选择/重发/重试共用。
 */
export async function resolvePairedLiveEntry<T extends PairableLiveEntry>(
  entry: T,
  state: LiveProbeState,
): Promise<ResolvedLiveEntry<T>> {
  if (state !== 'unknown') {
    return { entry, state, paired: false };
  }
  const paired: LivePaired | null = await liveMaterializePaired(entry.path);
  if (!paired) {
    return { entry, state, paired: false };
  }
  return {
    entry: {
      ...entry,
      path: paired.path,
      size: paired.size > 0 ? paired.size : entry.size,
    },
    state: 'live',
    paired: true,
  };
}

/**
 * 文件入口的发送计划：
 * - `original`：用原路径发送，`live` 表示是否走 `push_paths(live=true)`，`staticOnly` 表示
 *   是否为关闭实况时的 `not_image` 原路径（必须传 `push_paths(static_only=true)`）；
 * - `prepared`：用 `live_prepare_static` 返回的独立暂存路径与大小发送（图片，绝不带
 *   `staticOnly`）；
 * - `blocked`：不得调用任何发送接口，保留草稿/记录并提示 `error`。
 */
export type LiveSendPlan =
  | { kind: 'original'; live: boolean; staticOnly: boolean }
  | { kind: 'prepared'; path: string; size: number; sourceLive: boolean }
  | { kind: 'blocked'; error: string };

/**
 * 只有整批都是关闭实况时的 `not_image` 原路径、且这一批目标全是 OrbDrop 时才允许传
 * `push_paths(static_only=true)`；混有暂存图片、Live 或目录一律 false。混合 OrbDrop+LocalSend
 * 目标已在发送前按协议拆批（`fileSend.ts` / `batchRetry.ts` / 移动 `sendFilesToConvo`），
 * LocalSend 不再混进 OrbDrop 原路径批，因此不会把 OrbDrop 的 `staticOnly` 降级为 false。
 */
export function allowStaticOnlyBatch(allOrbTargets: boolean, entries: readonly { staticOnly: boolean }[]): boolean {
  return allOrbTargets && entries.length > 0 && entries.every((e) => e.staticOnly);
}

/**
 * 关闭实况时把一个已探测状态转成静态发送计划：
 * - `not_image` → 原样普通文件；
 * - `live` / `still` → 一律 `live_prepare_static`（不看扩展名、不信任缓存状态）；
 * - `unknown` → 仍走一次原子准备（后端必然 reject），无论结果如何都拦截不发送。
 */
export async function resolveStaticForSend(
  path: string,
  name: string,
  state: LiveProbeState,
): Promise<LiveSendPlan> {
  if (state === 'not_image') return { kind: 'original', live: false, staticOnly: true };
  if (state === 'unknown') {
    try {
      await livePrepareStatic(path);
    } catch {
      // 未知内容一律拦截：prepare 的后端原因不覆盖更明确的「无法确认」提示。
    }
    return { kind: 'blocked', error: liveUnknownBlockedMessage(name) };
  }
  try {
    const st = await prepareLiveStaticOrThrow(path, name);
    return { kind: 'prepared', path: st.path, size: st.size, sourceLive: !!st.sourceLive };
  } catch (e) {
    return { kind: 'blocked', error: e instanceof Error ? e.message : String(e) };
  }
}

/** 统一分流（文件入口 / 重发 / 重试）：开关开启与关闭走同一套内容探测结果。 */
export async function planSendFile(
  path: string,
  name: string,
  state: LiveProbeState,
  sendLive: boolean,
): Promise<LiveSendPlan> {
  if (sendLive) {
    // 开启实况时原路径都是普通发送（live / still / not_image / unknown），不带 staticOnly。
    return { kind: 'original', live: state === 'live', staticOnly: false };
  }
  return resolveStaticForSend(path, name, state);
}
