/**
 * 会话里那些图片的 `data:` URL 取数入口。
 *
 * 同一路径同时发起的请求共用一趟 IPC，避免缩略图 / 大图 / 引用预览对同一张图重复读盘。
 *
 * **不做按裸路径的长期缓存**：同路径文件被替换（例如重收、导出覆盖）后，旧缓存会让界面
 * 继续显示旧图 / 旧视频。长期缓存由 Rust 侧按 `path + mtime + size` 版本化负责
 * （`live_still_data_url` / `live_video_data_url` 的小容量缓存）；前端只合并「正在进行的
 * 请求」，请求完成即丢弃结果，下次挂载时重新问后端拿到当前文件内容。
 *
 * `forgetImage(path)` 递增该路径各通道的 generation 并摘掉在途表项：被作废的在途请求即使
 * 晚到也不会被后续调用复用（也不会回填任何缓存）。只在文件真的被替换/清空会话记录时调用；
 * 关闭大图不调用它（大图与缩略图共享同一趟在途请求，作废会把已挂载缩略图一起弄失败）。
 *
 * generation 状态只在存在在途请求（含被作废但尚未收尾的）时保留，最后一个在途请求结束时
 * 立即回收 —— 表大小与并发在途请求数同阶，不会随历史路径无限增长。
 *
 * 通道分五份：列表缩略图（`image_thumb_data_url`，含是否 Live）、大图显示预览
 * （`image_preview_data_url`，最长边 1024）、普通整图（`read_image_data_url`，复制图片等仍用
 * 原字节）、实况静态主图（`live_still_data_url`）、实况追加视频（`live_video_data_url`）。
 */

import {
  imagePreviewDataUrl as readImagePreviewDataUrl,
  imageThumbDataUrl as readImageThumbDataUrl,
  liveStillDataUrl as readLiveStillDataUrl,
  liveVideoDataUrl as readLiveVideoDataUrl,
  readImageDataUrl,
  type ImageThumbResult,
} from './api';

interface PendingRequest {
  generation: number;
  promise: Promise<unknown>;
}

interface GenerationState {
  gen: number;
  active: number;
}

/** 被 `forgetImage` 作废的在途请求会以这个错误收尾（调用方可据它重试而不是判永久失败）。 */
export class ImageRequestSupersededError extends Error {
  constructor() {
    super('image request superseded');
    this.name = 'ImageRequestSupersededError';
  }
}

export function isImageRequestSuperseded(e: unknown): boolean {
  return e instanceof Error && e.name === 'ImageRequestSupersededError';
}

/** 通道 + 路径 → 在途请求。请求完成后由它自己的 finally 摘掉（只摘自己那一项）。 */
const pending = new Map<string, PendingRequest>();
/** 通道 + 路径 → generation（仅在有在途请求时存在；`forgetImage` 递增作废旧请求）。 */
const generations = new Map<string, GenerationState>();

function keyOf(channel: string, path: string): string {
  return `${channel}\u0000${path}`;
}

function requestValue<T>(
  channel: string,
  path: string,
  load: (path: string) => Promise<T>,
): Promise<T> {
  const key = keyOf(channel, path);
  const inflight = pending.get(key);
  if (inflight) return inflight.promise as Promise<T>;
  let state = generations.get(key);
  if (!state) {
    state = { gen: 0, active: 0 };
    generations.set(key, state);
  }
  state.active += 1;
  const ownState = state;
  const entry: PendingRequest = { generation: ownState.gen, promise: Promise.resolve(undefined) };
  pending.set(key, entry);
  entry.promise = (async () => {
    try {
      const value = await load(path);
      // 在途期间被 `forgetImage` 作废：旧结果作废（不让调用方继续显示旧内容），也不回填
      // 任何共享状态；新调用会按新的 generation 重新读盘。
      if (ownState.gen !== entry.generation) {
        throw new ImageRequestSupersededError();
      }
      return value;
    } finally {
      if (pending.get(key) === entry) pending.delete(key);
      ownState.active -= 1;
      if (ownState.active <= 0 && generations.get(key) === ownState) generations.delete(key);
    }
  })();
  return entry.promise as Promise<T>;
}

/** 一条图片消息的大图 URL（同一路径同时在途的请求只读一次盘）。 */
export async function imageDataUrl(path: string): Promise<string> {
  return requestValue('img', path, readImageDataUrl);
}

/**
 * 列表/输入框缩略图：返回小尺寸 data URL 与是否是实况。Live 只提取静态主图并缩小，
 * 普通图片也缩小，避免列表反复解码大图或把 Live 视频一起送进 WebView。
 */
export async function imageThumb(path: string): Promise<ImageThumbResult> {
  return requestValue('thumb', path, readImageThumbDataUrl);
}

/** 看大图用的显示尺寸预览（最长边 1024，Live 只取静态主图；带后端 LRU 缓存）。 */
export async function imagePreview(path: string): Promise<string> {
  return requestValue('preview', path, readImagePreviewDataUrl);
}

/** 实况照片的静态主图（保留 EXIF，去掉追加视频与动态元数据；不受整文件 12MB 预览上限限制）。 */
export async function liveStillDataUrl(path: string): Promise<string> {
  return requestValue('still', path, readLiveStillDataUrl);
}

/** 实况照片追加的 MP4（`data:video/mp4;base64,...`）。 */
export async function liveVideoDataUrl(path: string): Promise<string> {
  return requestValue('video', path, readLiveVideoDataUrl);
}

/**
 * 忘掉这个路径的在途请求：切换 / 关闭 / 替换文件后，新的调用会重新向后端读当前内容，
 * 不会复用旧请求的结果。generation 递增让旧请求彻底失效。
 */
export function forgetImage(path: string): void {
  if (!path) return;
  for (const channel of ['img', 'still', 'video', 'thumb', 'preview']) {
    const key = keyOf(channel, path);
    pending.delete(key);
    const state = generations.get(key);
    if (state) state.gen += 1;
  }
}
