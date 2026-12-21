/**
 * 把一张落盘图片写进系统剪贴板（桌面端消息右键的「复制图片」）。
 *
 * 走浏览器 Async Clipboard API（桌面端 `navigator.clipboard` 与复制文字同一套）：
 * 剪贴板只收 PNG，所以 PNG 原样写，其它格式先经画布转成 PNG。读盘复用 `images.ts`
 * 的 data URL 缓存 —— 会话里正显示着的那张图不会再多读一次盘。
 */

import { imageDataUrl } from './images';
import { t } from '$lib/i18n.svelte';

/** `data:image/png;base64,…` → Blob。后端返回的总是 base64，非 base64 的分支只是收个口。 */
function dataUrlToBlob(url: string): Blob {
  const comma = url.indexOf(',');
  if (!url.startsWith('data:') || comma < 0) throw new Error(t('图片数据读不出来'));
  const head = url.slice(5, comma);
  const semi = head.indexOf(';');
  const mime = (semi < 0 ? head : head.slice(0, semi)).trim() || 'application/octet-stream';
  const payload = url.slice(comma + 1);
  if (!head.toLowerCase().split(';').includes('base64')) {
    return new Blob([decodeURIComponent(payload)], { type: mime });
  }
  let bin: string;
  try {
    bin = atob(payload);
  } catch {
    throw new Error(t('图片数据读不出来'));
  }
  const bytes = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
  return new Blob([bytes], { type: mime });
}

/** 非 PNG 的图转一份 PNG（剪贴板写入只认 `image/png`）。 */
async function pngBlob(blob: Blob): Promise<Blob> {
  if (blob.type.toLowerCase() === 'image/png') return blob;
  let bmp: ImageBitmap;
  try {
    bmp = await createImageBitmap(blob);
  } catch {
    throw new Error(t('这张图片转不成可复制的格式'));
  }
  try {
    const cv = document.createElement('canvas');
    cv.width = bmp.width;
    cv.height = bmp.height;
    const ctx = cv.getContext('2d');
    if (!ctx) throw new Error(t('这张图片转不成可复制的格式'));
    ctx.drawImage(bmp, 0, 0);
    const out = await new Promise<Blob | null>((resolve) => cv.toBlob(resolve, 'image/png'));
    if (!out) throw new Error(t('这张图片转不成可复制的格式'));
    return out;
  } finally {
    bmp.close?.();
  }
}

/**
 * 把 `path` 那张图片写进剪贴板；失败时抛出可直接展示给用户的错误。
 *
 * 剪贴板写入必须在用户手势的同步调用栈里发起（WKWebView 会检查 `write()` 那一刻的
 * 激活状态），所以把"读盘 → 转 PNG"整条链做成 Promise 直接交给 `ClipboardItem`，
 * 而不是先 await 完再 `write()`。
 */
export async function copyImageToClipboard(path: string): Promise<void> {
  if (typeof ClipboardItem === 'undefined' || !navigator.clipboard || typeof navigator.clipboard.write !== 'function') {
    throw new Error(t('当前环境不支持复制图片'));
  }
  const png = imageDataUrl(path).then(dataUrlToBlob).then(pngBlob);
  await navigator.clipboard.write([new ClipboardItem({ 'image/png': png })]);
}
