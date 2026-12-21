/**
 * 收件行图标位的方形缩略图缓存（`FileIcon` 带 `path` 时用）。
 *
 * 不像会话图片那样直接留下 `read_image_data_url` 的整张 data URL：收件页可能列着几百条
 * 图片，每条都留一份原始 base64 会把内存吃满。这里读回来后在画布上居中裁成 96×96 再编码
 * 一次（WebP；老引擎不支持编码就退 PNG），只把这张小图留在缓存里（LRU 128 条），原图的
 * data URL 用完即弃。并发也压到 2：挂载很多行时不会同时把一批大图读进 IPC。
 *
 * 取数不做成响应式：组件由自己的 `$effect` 调 `thumbnailDataUrl`，把结果放进自己的
 * `$state`；缓存淘汰最多让下次挂载重读一次，不会自激（同 `lib/images.ts` 的文件头）。
 */

import { readImageDataUrl } from './api';

/** 图标位最大 42 CSS px，3x 屏约 126px；96px 在 3x 下略软，2x 下正好清晰，够用且小。 */
const THUMB_PX = 96;
const MAX_CACHE = 128;
const MAX_CONCURRENT = 2;

/** `key（路径 + 版本）→ 小缩略图 data URL`。`Map` 的插入顺序就是淘汰顺序（LRU）。 */
const cache = new Map<string, string>();
const inflight = new Map<string, Promise<string>>();
let active = 0;
const waiting: (() => void)[] = [];

/** 排队执行，最多同时 `MAX_CONCURRENT` 个；无论成败都让出下一个槽。 */
function schedule<T>(job: () => Promise<T>): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    const start = () => {
      active += 1;
      void job()
        .then(resolve, reject)
        .finally(() => {
          active -= 1;
          waiting.shift()?.();
        });
    };
    if (active < MAX_CONCURRENT) start();
    else waiting.push(start);
  });
}

/** 整张图 → 居中裁成正方形的 96×96 小图。解码失败直接拒绝（调用方保留文件图标）。 */
function shrink(dataUrl: string): Promise<string> {
  return new Promise((resolve, reject) => {
    const img = new Image();
    img.onload = () => {
      try {
        const w = img.naturalWidth;
        const h = img.naturalHeight;
        if (!w || !h) {
          reject(new Error('图片没有尺寸'));
          return;
        }
        const side = Math.min(w, h);
        const canvas = document.createElement('canvas');
        canvas.width = THUMB_PX;
        canvas.height = THUMB_PX;
        const ctx = canvas.getContext('2d');
        if (!ctx) {
          reject(new Error('没有画布'));
          return;
        }
        ctx.drawImage(img, (w - side) / 2, (h - side) / 2, side, side, 0, 0, THUMB_PX, THUMB_PX);
        const webp = canvas.toDataURL('image/webp', 0.82);
        resolve(webp.startsWith('data:image/webp') ? webp : canvas.toDataURL('image/png'));
      } catch (e) {
        reject(e instanceof Error ? e : new Error('缩略图生成失败'));
      }
    };
    img.onerror = () => reject(new Error('图片解码失败'));
    img.src = dataUrl;
  });
}

/**
 * 拿一张方形缩略图。
 *
 * `version` 变化（大小 / 修改时间变了）会当作不同的缓存键重新读：同名覆盖后不会还画旧图。
 */
export function thumbnailDataUrl(path: string, version: string | number = ''): Promise<string> {
  const key = `${path}\n${version}`;
  const hit = cache.get(key);
  if (hit !== undefined) {
    cache.delete(key);
    cache.set(key, hit);
    return Promise.resolve(hit);
  }
  const running = inflight.get(key);
  if (running) return running;
  const job = schedule(async () => {
    const full = await readImageDataUrl(path);
    const thumb = await shrink(full);
    cache.set(key, thumb);
    while (cache.size > MAX_CACHE) {
      const oldest = cache.keys().next().value;
      if (oldest === undefined) break;
      cache.delete(oldest);
    }
    return thumb;
  }).finally(() => {
    inflight.delete(key);
  });
  inflight.set(key, job);
  return job;
}
