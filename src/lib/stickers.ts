import { t } from '$lib/i18n.svelte';

/**
 * 表情包压缩：收藏、发送、API/直取结果都走这一份。
 *
 * 规则（与 `docs/stickers.md` §4 同一套）：
 * - 最长边 512px、单张 512KB；
 * - 静态图用 canvas 重新编码成 WebP（失败退 PNG），透明通道保留；
 * - GIF/WebP 这类可能带帧的格式：已在限制内就保留原字节（动画不丢）；超限直接拒绝，
 *   不静默压成静态；
 * - 同时生成 128px 缩略图，网格用它，不加载原图。
 *
 * 压缩放在前端而不是 Rust：桌面/安卓的 WebView 都有 canvas，不用给后端加一份图像编解码。
 */
export const STICKER_MAX_BYTES = 512 * 1024;
export const STICKER_MAX_DIM = 512;
export const STICKER_THUMB_DIM = 128;

export interface PreparedSticker {
  /** 原图的 base64（不含 data: 前缀）。 */
  data: string;
  ext: string;
  /** 128px 缩略图的 base64。 */
  thumbData: string;
  thumbExt: string;
  width: number;
  height: number;
  bytes: number;
  animated: boolean;
  /** 落盘时使用的显示名（扩展名已经与 `ext` 对齐）。 */
  name: string;
}

function extOfName(name: string): string {
  const dot = name.lastIndexOf('.');
  if (dot < 0) return '';
  return name.slice(dot + 1).toLowerCase();
}

function extOfDataUrl(dataUrl: string): string {
  const mime = /^data:image\/([a-z0-9.+-]+)[;,]/i.exec(dataUrl)?.[1]?.toLowerCase() ?? '';
  if (mime === 'jpeg' || mime === 'jpg') return 'jpg';
  if (mime === 'png' || mime === 'gif' || mime === 'webp') return mime;
  return '';
}

function normalizeExt(ext: string): string {
  const e = ext.trim().toLowerCase();
  return e === 'jpeg' ? 'jpg' : e;
}

function payloadOf(dataUrl: string): string {
  const comma = dataUrl.indexOf(',');
  if (comma < 0) throw new Error(t('图片数据格式不正确'));
  return dataUrl.slice(comma + 1);
}

function base64Bytes(data: string): number {
  const clean = data.replace(/\s+/g, '');
  if (!clean) return 0;
  const padding = clean.endsWith('==') ? 2 : clean.endsWith('=') ? 1 : 0;
  return Math.floor((clean.length * 3) / 4) - padding;
}

/** WebP 是否带 ANIM/ANMF 块（只看头部几 KB；静态 WebP 仍走压缩，不误拒）。 */
function webpIsAnimated(data: string): boolean {
  try {
    const head = atob(data.slice(0, 4096));
    return head.includes('ANIM') || head.includes('ANMF');
  } catch {
    return true; // 解不开就按动画保守处理。
  }
}

function loadImage(dataUrl: string): Promise<HTMLImageElement> {
  return new Promise((resolve, reject) => {
    const img = new Image();
    img.onload = () => resolve(img);
    img.onerror = () => reject(new Error(t('这个图片格式读不出来')));
    img.src = dataUrl;
  });
}

function webpSupported(): boolean {
  try {
    const canvas = document.createElement('canvas');
    canvas.width = 1;
    canvas.height = 1;
    return canvas.toDataURL('image/webp').startsWith('data:image/webp');
  } catch {
    return false;
  }
}

let WEBP_OK: boolean | null = null;
function canWebp(): boolean {
  if (WEBP_OK === null) WEBP_OK = webpSupported();
  return WEBP_OK;
}

function fit(w: number, h: number, max: number): { w: number; h: number } {
  if (w <= max && h <= max) return { w, h };
  const scale = Math.min(max / w, max / h);
  return { w: Math.max(1, Math.round(w * scale)), h: Math.max(1, Math.round(h * scale)) };
}

function drawToCanvas(img: HTMLImageElement, w: number, h: number): HTMLCanvasElement {
  const canvas = document.createElement('canvas');
  canvas.width = w;
  canvas.height = h;
  const ctx = canvas.getContext('2d');
  if (!ctx) throw new Error(t('浏览器不支持图片压缩'));
  ctx.clearRect(0, 0, w, h);
  ctx.drawImage(img, 0, 0, w, h);
  return canvas;
}

function encode(canvas: HTMLCanvasElement, type: 'image/webp' | 'image/png', quality?: number): string {
  const url = canvas.toDataURL(type, quality);
  if (type === 'image/webp' && !url.startsWith('data:image/webp')) {
    return canvas.toDataURL('image/png');
  }
  return url;
}

function thumbOf(img: HTMLImageElement): { data: string; ext: string } {
  const { w, h } = fit(img.naturalWidth || 1, img.naturalHeight || 1, STICKER_THUMB_DIM);
  const canvas = drawToCanvas(img, w, h);
  if (canWebp()) {
    return { data: payloadOf(encode(canvas, 'image/webp', 0.78)), ext: 'webp' };
  }
  return { data: payloadOf(encode(canvas, 'image/png')), ext: 'png' };
}

function displayName(name: string, ext: string): string {
  const leaf = name.split(/[\\/]/).pop()?.trim() || t('表情');
  const dot = leaf.lastIndexOf('.');
  const base = dot > 0 ? leaf.slice(0, dot) : leaf;
  return `${base || t('表情')}.${ext}`;
}

/**
 * 把一张 data URL 压成可收藏/发送的表情。
 *
 * `sourceName` 只用于判断格式与生成显示名；真正落盘格式由压缩结果决定。
 */
export async function prepareSticker(
  dataUrl: string,
  sourceName: string,
  animatedHint = false,
  withThumb = true,
): Promise<PreparedSticker> {
  let ext = normalizeExt(extOfName(sourceName) || extOfDataUrl(dataUrl));
  if (!ext) throw new Error(t('不认识这个图片格式'));
  if (!['png', 'jpg', 'gif', 'webp'].includes(ext)) {
    throw new Error(t('只支持 PNG / JPEG / GIF / WebP 表情'));
  }
  const img = await loadImage(dataUrl);
  const width = img.naturalWidth || 0;
  const height = img.naturalHeight || 0;
  if (!width || !height) throw new Error(t('读不到这张图的尺寸'));

  const raw = payloadOf(dataUrl);
  const animated =
    animatedHint || ext === 'gif' || (ext === 'webp' && webpIsAnimated(raw));
  if (animated) {
    const data = raw;
    const bytes = base64Bytes(data);
    if (bytes > STICKER_MAX_BYTES || width > STICKER_MAX_DIM || height > STICKER_MAX_DIM) {
      throw new Error(
        t('动画表情超过 {kb} KB 或 {px} px，请先压缩/降帧再添加', {
          kb: STICKER_MAX_BYTES / 1024,
          px: STICKER_MAX_DIM,
        }),
      );
    }
    const thumb = withThumb ? thumbOf(img) : { data: '', ext: 'png' };
    return {
      data,
      ext,
      thumbData: thumb.data,
      thumbExt: thumb.ext,
      width,
      height,
      bytes,
      animated: true,
      name: displayName(sourceName, ext),
    };
  }

  // 静态图：按 512px 内缩放，并在 512KB 内逐步降质量/尺寸。
  let dim = STICKER_MAX_DIM;
  let quality = 0.82;
  for (let attempt = 0; attempt < 12; attempt += 1) {
    const size = fit(width, height, Math.min(STICKER_MAX_DIM, dim));
    const canvas = drawToCanvas(img, size.w, size.h);
    const url = canWebp()
      ? encode(canvas, 'image/webp', quality)
      : encode(canvas, 'image/png');
    const outExt = url.startsWith('data:image/webp') ? 'webp' : 'png';
    const data = payloadOf(url);
    const bytes = base64Bytes(data);
    if (bytes <= STICKER_MAX_BYTES) {
      const thumb = withThumb ? thumbOf(img) : { data: '', ext: 'png' };
      return {
        data,
        ext: outExt,
        thumbData: thumb.data,
        thumbExt: thumb.ext,
        width: size.w,
        height: size.h,
        bytes,
        animated: false,
        name: displayName(sourceName, outExt),
      };
    }
    if (quality > 0.42) {
      quality -= 0.12;
    } else {
      dim = Math.round(dim * 0.82);
      quality = 0.72;
    }
  }
  throw new Error(t('压缩后仍超过 {kb} KB，请换一张更小的表情', { kb: STICKER_MAX_BYTES / 1024 }));
}