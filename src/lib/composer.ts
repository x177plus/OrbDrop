/**
 * 会话输入区的**分段模型**：一段文字 / 一张图，按顺序排成一条。
 *
 * 为什么不是"一个字符串 + 一份附件表"：需求要的是**图能夹在文字中间**（图前一段、图后
 * 一段），发送顺序也按它在框里出现的顺序 —— 顺序本身就是数据，只有一条有序的分段表能表达它。
 * 一条分段表 → 依次落成若干条消息（文字一条、图一条），见 `stores/chat.svelte.ts` 的
 * `sendComposer`。
 *
 * 两端（桌面 `ConvoPanel.svelte` / 移动 `ChatScreen.svelte`）共用这一份：输入区是一个
 * `contenteditable`，DOM 是**编辑时的真相**（这个模块负责 DOM ↔ 分段的双向翻译），
 * 而 store 里那份分段表是**切会话不丢**的那一份。
 *
 * 图片在框里显示的是 `blob:` 预览 URL；真要发出去的那一份是 `path`（本机暂存文件）——
 * 推送只认路径（见 `src-tauri/src/paste.rs`），所以**粘贴那一刻就落盘**，框里只留一个句柄。
 */

import { imageThumbDataUrl, savePastedImage, resolveImageUri, liveProbe, type LiveProbeState } from './api';
import { iconSvg } from './icons';
import { probeStateOf, resolvePairedLiveEntry } from './liveSend';
import { getLocale, t } from '$lib/i18n.svelte';

/** 输入区里的一段。`image` 的 `url` 只是框里的预览（blob: 或 data:），发出去用的是 `path`。 */
export type ComposerSeg =
  | { kind: 'text'; text: string }
  | {
      kind: 'image';
      path: string;
      url: string;
      name: string;
      size: number;
      /** 兼容旧调用方：`true` 等价于 `liveState === 'live'`。 */
      live?: boolean;
      /** 四态探测结果（`live` / `still` / `not_image` / `unknown`）；关闭实况时不信任此缓存，发送前仍走 live_prepare_static。 */
      liveState?: LiveProbeState;
      /** 仅 `liveState === 'live'` 有效：是否按原 Live 文件发送。缺省视为 `true`（旧草稿兼容）。 */
      sendLive?: boolean;
    };

/** 图片段的四态：旧数据只有 `live` 布尔时，`true` 读作 live，其余按 unknown（保守拦截）。 */
export function liveStateOf(seg: ComposerSeg & { kind: 'image' }): LiveProbeState {
  if (
    seg.liveState === 'live' ||
    seg.liveState === 'still' ||
    seg.liveState === 'not_image' ||
    seg.liveState === 'unknown'
  ) {
    return seg.liveState;
  }
  return seg.live ? 'live' : 'unknown';
}

/** 图片字节（钉成 `ArrayBuffer` 而不是默认的 `ArrayBufferLike`：`Blob` 只收前者）。 */
type Bytes = Uint8Array<ArrayBuffer>;

/** 会话里能当图片预览的扩展名（与后端 `paste::mime_of` 同一份名单）。 */
const IMAGE_EXTS: Record<string, true> = {
  png: true,
  jpg: true,
  jpeg: true,
  gif: true,
  webp: true,
  bmp: true,
  avif: true,
};

/**
 * 给系统图片选择框的扩展名（不带点，与 `openDialog.filters` 同一口径）。
 * 比后端预览名单多接受 `jfif`/`jpe`（Live JPEG 常见后缀）；是否实况/能否发送只看内容探测。
 */
export const IMAGE_EXTENSIONS: string[] = [...Object.keys(IMAGE_EXTS), 'jfif', 'jpe'];

/** MIME → 扩展名。认不出来 = `null`（那种要先用画布转成 PNG，见 `bytesOfBlob`）。 */
function extOfMime(mime: string): string | null {
  switch (mime.toLowerCase().split(';')[0].trim()) {
    case 'image/png': return 'png';
    case 'image/jpeg': return 'jpg';
    case 'image/gif': return 'gif';
    case 'image/webp': return 'webp';
    case 'image/bmp': return 'bmp';
    case 'image/avif': return 'avif';
    default: return null;
  }
}

/** 这条文件名看着像图片吗（会话里决定画不画缩略图的唯一判据）。 */
export function isImageName(name: string): boolean {
  const dot = name.lastIndexOf('.');
  return dot >= 0 && IMAGE_EXTS[name.slice(dot + 1).toLowerCase()] === true;
}

/**
 * 这条文件消息是不是一张能在会话里摊开看的图：文件名在图片扩展名名单里，**或**后端已经确认
 * 它是实况照片（`live === true`，`.jfif`/无扩展名 Live 也成立）。桌面/移动气泡、引用与
 * 查看器入口共用这一份判据；非 Live 普通文件仍按扩展名与系统打开逻辑走。
 */
export function isImageFileMsg(item: { kind: string; isDir?: boolean; name?: string; live?: boolean }): boolean {
  return (
    item.kind === 'file' &&
    !item.isDir &&
    (item.live === true || (typeof item.name === 'string' && isImageName(item.name)))
  );
}

/**
 * 图片消息的后端上限（`src-tauri/src/blobs.rs::MAX_IMAGE_BYTES`，8 MB）：
 * 字节是内联 base64 走的，超了会当场拒绝 —— 两处必须同一个数。
 */
export const MAX_CHAT_IMAGE_BYTES = 8 * 1024 * 1024;

/**
 * 这份文件能不能作为**图片消息**发送：扩展名在后端认得的名单里，且不超过 8 MB。
 * 系统分享分流用：符合的走图片消息，其余（大图、HEIC/RAW、视频、文档……）走文件推送。
 */
export function canSendAsImageMessage(name: string, size: number): boolean {
  return size > 0 && size <= MAX_CHAT_IMAGE_BYTES && isImageName(name);
}

/** 框里有没有值得发的东西（两段空白文字不算）。 */
export function hasContent(segs: readonly ComposerSeg[]): boolean {
  return segs.some((s) => (s.kind === 'image' ? true : s.text.trim() !== ''));
}

/**
 * 框里有没有实况照片（Live Photo）或无法确认的图片：界面据此显示 LIVE 徽标与「发送实况照片」
 * 开关（unknown 也显示开关，用户才能切换策略后重试）；`not_image` 不是图片候选，不显示开关。
 */
export function hasLiveImages(segs: readonly ComposerSeg[]): boolean {
  return segs.some((s) => {
    if (s.kind !== 'image') return false;
    const state = liveStateOf(s);
    return state === 'live' || state === 'unknown';
  });
}

/** 丢掉这几段里图片的预览 URL（发出去 / 清空草稿 / 从框里删掉时叫）。 */
export function revokeSegs(segs: readonly ComposerSeg[]): void {
  for (const s of segs) {
    if (s.kind === 'image' && s.url.startsWith('blob:')) URL.revokeObjectURL(s.url);
  }
}

/**
 * IME 组合期间外部草稿变更（例如发送失败恢复）先挂起：把待恢复前缀（旧失败分段）记在
 * 输入区一侧，组合期间从 DOM 同步草稿时始终写 `[...prefix, ...DOM]`，组合结束后再把
 * store 的最新草稿整体画回 DOM，既不破坏预编辑文本也不丢旧内容。
 */
export function mergeRestoredDraft(
  prefix: readonly ComposerSeg[] | null | undefined,
  segs: readonly ComposerSeg[],
): ComposerSeg[] {
  return prefix && prefix.length ? [...prefix, ...segs] : [...segs];
}

// ── DOM ↔ 分段 ────────────────────────────────────────────────────────────

function setChipData(el: HTMLElement, seg: ComposerSeg & { kind: 'image' }): void {
  const liveState = liveStateOf(seg);
  el.dataset.path = seg.path;
  el.dataset.name = seg.name;
  el.dataset.size = String(seg.size);
  el.dataset.liveState = liveState;
  if (liveState === 'live') el.dataset.live = '1';
}

function applyLiveButtonState(btn: HTMLButtonElement, active: boolean): void {
  btn.className = active ? 'cx-live' : 'cx-live off';
  btn.setAttribute('aria-pressed', active ? 'true' : 'false');
  const label = active ? t('发送实况照片') : t('仅发送静态图');
  btn.title = label;
  btn.setAttribute('aria-label', label);
}

/** 输入框里 Live 图片上的 Live 图标按钮：点一下切换这张图发实况 / 仅发静态图。 */
export function toggleLiveSendChip(button: Element): boolean | null {
  const chip = (button as HTMLElement).closest?.('.cx-chip') as HTMLElement | null;
  if (!chip || chip.dataset.liveState !== 'live') return null;
  const next = chip.dataset.sendLive === '0';
  chip.dataset.sendLive = next ? '1' : '0';
  applyLiveButtonState(button as HTMLButtonElement, next);
  return next;
}

function chipEl(seg: ComposerSeg & { kind: 'image' }): HTMLElement {
  const liveState = liveStateOf(seg);
  if (liveState !== 'live') {
    const img = document.createElement('img');
    img.className = 'cx-img';
    img.src = seg.url;
    img.alt = '';
    // 这一条不能省：`contenteditable="false"` 让整张图成为一个**原子**（光标跳得过去、
    // 退格一次删掉一整张），不然它会被当成普通节点逐字符编辑。
    img.contentEditable = 'false';
    img.draggable = false;
    setChipData(img, seg);
    return img;
  }
  // Live 图片用一层原子容器包住图片和 LIVE 开关按钮：外层 `contenteditable=false` 让整块
  // 作为一个原子删除/跳过，按钮可单独点击切换该张图片是否发送实况。
  const wrap = document.createElement('span');
  wrap.className = 'cx-chip';
  wrap.contentEditable = 'false';
  wrap.draggable = false;
  wrap.dataset.cxChip = '1';
  wrap.dataset.url = seg.url;
  wrap.dataset.sendLive = seg.sendLive === false ? '0' : '1';
  setChipData(wrap, seg);

  const img = document.createElement('img');
  img.className = 'cx-img';
  img.src = seg.url;
  img.alt = '';
  img.contentEditable = 'false';
  img.draggable = false;
  setChipData(img, seg);

  const btn = document.createElement('button');
  btn.type = 'button';
  btn.contentEditable = 'false';
  btn.innerHTML = iconSvg('livephoto');
  applyLiveButtonState(btn, seg.sendLive !== false);

  wrap.appendChild(img);
  wrap.appendChild(btn);
  return wrap;
}

// ── 退格删除图片芯片 ──────────────────────────────────────────────────────

function hasClass(e: Element, name: string): boolean {
  const cls = (e as HTMLElement).className;
  const text = typeof cls === 'string' ? cls : String(e.getAttribute?.('class') ?? '');
  return text.split(/\s+/).includes(name);
}

/** 芯片根节点：非实况 `<img class="cx-img">`，或实况 `<span class="cx-chip" data-cx-chip="1">`（不把其内部 img 当独立芯片）。 */
function isChipRoot(e: HTMLElement): boolean {
  if (e.dataset?.cxChip === '1' || hasClass(e, 'cx-chip')) return true;
  return e.tagName === 'IMG' && hasClass(e, 'cx-img');
}

function chipRootOf(node: Node | null, el: HTMLElement): HTMLElement | null {
  let cur: Node | null = node;
  let img: HTMLElement | null = null;
  while (cur && cur !== el) {
    if (cur.nodeType === 1) {
      const e = cur as HTMLElement;
      if (e.dataset?.cxChip === '1' || hasClass(e, 'cx-chip')) return e;
      if (!img && e.tagName === 'IMG' && hasClass(e, 'cx-img')) img = e;
    }
    cur = cur.parentNode;
  }
  return img;
}

function childIndex(parent: Node, child: Node): number {
  const kids = parent.childNodes;
  if (!kids) return -1;
  for (let i = 0; i < kids.length; i++) if (kids[i] === child) return i;
  return -1;
}

function prevSiblingOf(node: Node): Node | null {
  const p = node.parentNode;
  if (!p) return null;
  const i = childIndex(p, node);
  return i > 0 ? (p.childNodes[i - 1] ?? null) : null;
}

function nextSiblingOf(node: Node): Node | null {
  const p = node.parentNode;
  if (!p) return null;
  const i = childIndex(p, node);
  return i >= 0 ? (p.childNodes[i + 1] ?? null) : null;
}

/** 块级容器（DIV/P/LI 等）：光标跨越它的边界时交给浏览器默认处理，不越过边界删芯片。 */
const BLOCK_TAGS: Record<string, true> = {
  DIV: true,
  P: true,
  LI: true,
  UL: true,
  OL: true,
  BLOCKQUOTE: true,
  PRE: true,
  SECTION: true,
  ARTICLE: true,
  HEADER: true,
  FOOTER: true,
  H1: true,
  H2: true,
  H3: true,
  H4: true,
  H5: true,
  H6: true,
  TABLE: true,
  TR: true,
  TD: true,
  TH: true,
};

function isBlockNode(node: Node | null): boolean {
  return node?.nodeType === 1 && BLOCK_TAGS[(node as HTMLElement).tagName] === true;
}

function detachNode(node: Node): void {
  const removable = node as ChildNode; // DOM 节点（Element/Text）都实现了 ChildNode.remove
  if (typeof removable.remove === 'function') {
    removable.remove();
    return;
  }
  node.parentNode?.removeChild(node);
}

/** 节点内最深处的"有意义"节点（跳过空文本节点；芯片整体按一个节点算；块级容器边界不可跨越）。 */
function lastMeaningfulInside(node: Node): Node | null {
  if (node.nodeType === 3) return (node.textContent ?? '').length > 0 ? node : null;
  if (node.nodeType !== 1) return null;
  const e = node as HTMLElement;
  if (isChipRoot(e)) return e;
  if (e.tagName === 'BR') return e;
  if (isBlockNode(e)) return null;
  const kids = e.childNodes;
  if (!kids) return null;
  for (let i = kids.length - 1; i >= 0; i--) {
    const found = lastMeaningfulInside(kids[i]!);
    if (found) return found;
  }
  return null;
}

/** 节点内最前面的"有意义"节点（跳过空文本节点；块级容器边界不可跨越）。 */
function firstMeaningfulInside(node: Node): Node | null {
  if (node.nodeType === 3) return (node.textContent ?? '').length > 0 ? node : null;
  if (node.nodeType !== 1) return null;
  const e = node as HTMLElement;
  if (isChipRoot(e)) return e;
  if (e.tagName === 'BR') return e;
  if (isBlockNode(e)) return null;
  const kids = e.childNodes;
  if (!kids) return null;
  for (let i = 0; i < kids.length; i++) {
    const found = firstMeaningfulInside(kids[i]!);
    if (found) return found;
  }
  return null;
}

function previousMeaningful(node: Node, el: HTMLElement): Node | null {
  let cur: Node | null = node;
  while (cur && cur !== el) {
    // 遇到块级容器边界（从块内部/起始处往外走）：不可跨越，交给浏览器默认。
    if (isBlockNode(cur)) return null;
    let prev = prevSiblingOf(cur);
    while (prev) {
      if (isBlockNode(prev)) return null;
      const found = lastMeaningfulInside(prev);
      if (found) return found;
      prev = prevSiblingOf(prev);
    }
    cur = cur.parentNode;
  }
  return null;
}

function nextMeaningful(node: Node, el: HTMLElement): Node | null {
  let cur: Node | null = node;
  while (cur && cur !== el) {
    if (isBlockNode(cur)) return null;
    let next = nextSiblingOf(cur);
    while (next) {
      if (isBlockNode(next)) return null;
      const found = firstMeaningfulInside(next);
      if (found) return found;
      next = nextSiblingOf(next);
    }
    cur = cur.parentNode;
  }
  return null;
}

/** 光标前一个有意义节点（跳过空文本节点）；文本节点里光标前还有字时返回该文本节点本身。 */
function nodeBeforeCaret(el: HTMLElement, container: Node, offset: number): Node | null {
  if (container.nodeType === 3) {
    if (offset > 0) return container;
    return previousMeaningful(container, el);
  }
  if (container.nodeType === 1) {
    for (let i = offset - 1; i >= 0; i--) {
      const child = container.childNodes?.[i];
      if (!child) continue;
      if (isBlockNode(child)) return null;
      const found = lastMeaningfulInside(child);
      if (found) return found;
    }
    return previousMeaningful(container, el);
  }
  return null;
}

/** 光标后一个有意义节点（跳过空文本节点）；文本节点里光标后还有字时返回该文本节点本身。 */
function nodeAfterCaret(el: HTMLElement, container: Node, offset: number): Node | null {
  if (container.nodeType === 3) {
    if (offset < (container.textContent ?? '').length) return container;
    return nextMeaningful(container, el);
  }
  if (container.nodeType === 1) {
    const kids = container.childNodes;
    for (let i = offset; kids && i < kids.length; i++) {
      const child = kids[i];
      if (!child) continue;
      if (isBlockNode(child)) return null;
      const found = firstMeaningfulInside(child);
      if (found) return found;
    }
    return nextMeaningful(container, el);
  }
  return null;
}

function collectChipRoots(el: HTMLElement): HTMLElement[] {
  const out: HTMLElement[] = [];
  const walk = (node: Node) => {
    const kids = node.childNodes;
    if (!kids) return;
    for (let i = 0; i < kids.length; i++) {
      const child = kids[i]!;
      if (child.nodeType !== 1) continue;
      const e = child as HTMLElement;
      if (isChipRoot(e)) {
        out.push(e);
        continue;
      }
      walk(e);
    }
  };
  walk(el);
  return out;
}

function rangeIntersectsChip(range: Range, chip: HTMLElement): boolean {
  if (typeof range.intersectsNode === 'function') return range.intersectsNode(chip);
  return chip.contains(range.startContainer) || chip.contains(range.endContainer);
}

function removeChipAndRestoreCaret(el: HTMLElement, chip: HTMLElement, sel: Selection): void {
  const parent = chip.parentNode;
  if (!parent || !el.contains(chip)) return;
  const prev = prevSiblingOf(chip);
  detachNode(chip);
  let range: Range | null = null;
  try {
    range = document.createRange();
    if (prev && prev.nodeType === 3) {
      range.setStart(prev, (prev.textContent ?? '').length);
      range.collapse(true);
    } else if (prev && typeof range.setStartAfter === 'function') {
      range.setStartAfter(prev);
      range.collapse(true);
    } else {
      range.setStart(parent, prev ? childIndex(parent, prev) + 1 : 0);
      range.collapse(true);
    }
  } catch {
    range = null;
    try {
      range = document.createRange();
      range.selectNodeContents(el);
      range.collapse(false);
    } catch {
      range = null;
    }
  }
  if (range) {
    sel.removeAllRanges();
    sel.addRange(range);
  }
}

/** 非折叠选区含芯片：删掉选区内容与芯片，并把光标落在有效位置（锚点已脱离则回框末兜底）。 */
function deleteSelectedChips(
  el: HTMLElement,
  range: Range,
  sel: Selection,
  chips: HTMLElement[],
): boolean {
  try {
    range.deleteContents();
  } catch {
    // 极简 Range 桩/环境不支持：仍逐个移除芯片，文字部分交给下面的 collapse 位置
  }
  for (const chip of chips) {
    if (el.contains(chip)) detachNode(chip);
  }
  try {
    if (el.contains(range.startContainer)) {
      range.collapse(true);
      sel.removeAllRanges();
      sel.addRange(range);
    } else {
      // deleteContents 之后原锚点已脱离输入区：不把无效锚点 addRange 回去，直接落到框末。
      setCaretEnd(el);
    }
  } catch {
    setCaretEnd(el);
  }
  return true;
}

/**
 * 软键盘/IME 的退格删掉输入区里紧邻光标的图片芯片。
 *
 * Android WebView 的 `deleteContentBackward` 不会删除 `contenteditable="false"` 的原子节点
 * （桌面 Chromium 的 Backspace 可以），所以由 `beforeinput` / `keydown` 拦下来手动删：
 * - 光标折叠且紧邻的前一个有意义节点是芯片（跳过空文本节点）：移除该芯片并把光标放回原位；
 * - 选区非折叠且包含芯片：删除整个选区（文字 + 芯片），光标落到选区起点；
 * - 块级容器边界不可跨越（光标在 `(div, 0)` 或块首时返回 `false` 交给浏览器默认）；
 * - 其余情况返回 `false`，完全交给浏览器默认行为（普通文字照常按字删）。
 *
 * 返回 `true` 表示已自行处理：调用方应 `preventDefault()` 并同步草稿（`draftCtl.syncDraft` 等）。
 */
export function deleteComposerChipBackward(el: HTMLElement): boolean {
  const sel = window.getSelection?.();
  if (!sel || sel.rangeCount === 0) return false;
  const range = sel.getRangeAt(0);
  if (!el.contains(range.startContainer) || !el.contains(range.endContainer)) return false;

  if (!range.collapsed) {
    const chips = collectChipRoots(el).filter((chip) => rangeIntersectsChip(range, chip));
    if (chips.length === 0) return false;
    return deleteSelectedChips(el, range, sel, chips);
  }

  const container = range.startContainer;
  const offset = range.startOffset;
  // 光标落在芯片内部（原子节点理论上不可进入，兼容程序性选区）
  const inside = chipRootOf(container, el);
  if (inside) {
    removeChipAndRestoreCaret(el, inside, sel);
    return true;
  }
  const prev = nodeBeforeCaret(el, container, offset);
  const chip = prev ? chipRootOf(prev, el) : null;
  if (!chip) return false;
  removeChipAndRestoreCaret(el, chip, sel);
  return true;
}

/**
 * 向前删除（`deleteContentForward` / Delete 键）删掉光标后紧邻的图片芯片。
 *
 * 与退格对称：Android WebView 同样删不掉原子节点；块级容器边界不可跨越，其余情况返回
 * `false` 交给浏览器默认（普通文字照常按字向前删）。
 */
export function deleteComposerChipForward(el: HTMLElement): boolean {
  const sel = window.getSelection?.();
  if (!sel || sel.rangeCount === 0) return false;
  const range = sel.getRangeAt(0);
  if (!el.contains(range.startContainer) || !el.contains(range.endContainer)) return false;

  if (!range.collapsed) {
    const chips = collectChipRoots(el).filter((chip) => rangeIntersectsChip(range, chip));
    if (chips.length === 0) return false;
    return deleteSelectedChips(el, range, sel, chips);
  }

  const container = range.startContainer;
  const offset = range.startOffset;
  const inside = chipRootOf(container, el);
  if (inside) {
    removeChipAndRestoreCaret(el, inside, sel);
    return true;
  }
  const next = nodeAfterCaret(el, container, offset);
  const chip = next ? chipRootOf(next, el) : null;
  if (!chip) return false;
  removeChipAndRestoreCaret(el, chip, sel);
  return true;
}

/** 输入区的 DOM → 分段表（每次 `input` 之后叫一次）。 */
export function serializeComposer(el: HTMLElement): ComposerSeg[] {
  const segs: ComposerSeg[] = [];
  let buf = '';
  const flush = () => {
    if (buf !== '') segs.push({ kind: 'text', text: buf });
    buf = '';
  };
  const walk = (node: Node) => {
    for (const child of Array.from(node.childNodes)) {
      if (child.nodeType === Node.TEXT_NODE) {
        buf += child.textContent ?? '';
        continue;
      }
      if (child.nodeType !== Node.ELEMENT_NODE) continue;
      const e = child as HTMLElement;
      const isChipImg = e.tagName === 'IMG' || e.dataset?.cxChip === '1';
      if (isChipImg) {
        // 没有 `data-path` 的图是**还没认领**的（浏览器自己塞进来的，见 `adoptDomImages`）——
        // 这里不丢它（丢了用户刚粘的图就没了），先当作图片段落在原地，等认领那一趟补上路径。
        const innerImg = e.tagName === 'IMG' ? (e as HTMLImageElement) : (e.querySelector?.('img') as HTMLImageElement | null);
        flush();
        const rawState = e.dataset.liveState ?? innerImg?.dataset.liveState;
        const liveState: LiveProbeState =
          rawState === 'live' || rawState === 'still' || rawState === 'not_image' || rawState === 'unknown'
            ? rawState
            : (e.dataset.live === '1' || innerImg?.dataset.live === '1')
              ? 'live'
              : 'unknown';
        const rawSendLive = e.dataset.sendLive ?? innerImg?.dataset.sendLive;
        segs.push({
          kind: 'image',
          path: e.dataset.path ?? innerImg?.dataset.path ?? '',
          url: innerImg?.src || e.dataset.url || (e as HTMLImageElement).src || '',
          name: e.dataset.name ?? innerImg?.dataset.name ?? t('图片'),
          size: Number(e.dataset.size ?? innerImg?.dataset.size ?? 0),
          live: liveState === 'live' || undefined,
          liveState,
          sendLive: liveState === 'live' ? rawSendLive !== '0' : undefined,
        });
        continue;
      }
      if (e.tagName === 'BR') {
        buf += '\n';
        continue;
      }
      // 其余元素（Chromium 偶尔把一次粘贴包进 div/span）：块级的前后补换行，内容按文字收。
      const block = e.tagName === 'DIV' || e.tagName === 'P';
      if (block && buf && !buf.endsWith('\n')) buf += '\n';
      walk(e);
      if (block && !buf.endsWith('\n')) buf += '\n';
    }
  };
  walk(el);
  flush();
  return segs;
}

/** 分段表 → 输入区的 DOM（切会话时重建；平时**不动** DOM，不然光标会被拽走）。 */
export function applyComposer(el: HTMLElement, segs: readonly ComposerSeg[]): void {
  el.textContent = '';
  for (const s of segs) {
    el.appendChild(s.kind === 'text' ? document.createTextNode(s.text) : chipEl(s));
  }
  setCaretEnd(el);
}

/** 输入区异步收尾（发送完成重画 / 选图后同步草稿）用的目标快照。 */
export interface ComposerTarget {
  key: string;
  el: HTMLElement;
  epoch: number;
}

/**
 * 校验当前输入区仍是发起那次异步操作对应的会话 / 元素 / 代际：会话切换、浮层重开或元素
 * 重建后，旧的发送完成/输入回调不得读或写新会话的 DOM 与草稿。
 */
export function composerTargetAlive(
  expected: ComposerTarget,
  currentKey: string,
  currentEl: HTMLElement | null,
  currentEpoch: number,
): boolean {
  return (
    expected.key !== '' &&
    expected.key === currentKey &&
    expected.el === currentEl &&
    expected.epoch === currentEpoch
  );
}

/** 按「会话键 + 输入元素 + 代际」绑定认领/插图状态：跨会话的并发 `input` 互不阻塞。 */
export interface AdoptionGate {
  /** 尝试为这个目标开始一次 DOM 图片认领；同一目标已在认领中返回 false。 */
  begin(target: ComposerTarget): boolean;
  /** 只清理与 target 完全匹配的那一项，不影响其它会话/代际的认领。 */
  end(target: ComposerTarget): void;
  /** 同目标认领期间收到新 input：置「结束后续扫」标记（P1-NEW-08）。 */
  noteInput(target: ComposerTarget): boolean;
  /** 取走并清空「结束后续扫」标记。 */
  takePendingInput(target: ComposerTarget): boolean;
  /** 图片插入（选图/粘贴/系统选择器）也计入忙碌：外部草稿恢复延迟到 DOM 同步后（P1-NEW-07）。 */
  beginWork(target: ComposerTarget): void;
  endWork(target: ComposerTarget): void;
  /** 当前目标是否正在认领或插入图片。 */
  isBusy(target: ComposerTarget): boolean;
}

function sameComposerTarget(a: ComposerTarget, b: ComposerTarget): boolean {
  return a.key === b.key && a.el === b.el && a.epoch === b.epoch;
}

export function createAdoptionGate(): AdoptionGate {
  const active: { target: ComposerTarget; pending: boolean }[] = [];
  const work: { target: ComposerTarget; count: number }[] = [];
  return {
    begin(target: ComposerTarget): boolean {
      if (active.some((a) => sameComposerTarget(a.target, target))) return false;
      active.push({ target, pending: false });
      return true;
    },
    end(target: ComposerTarget): void {
      const idx = active.findIndex((a) => sameComposerTarget(a.target, target));
      if (idx >= 0) active.splice(idx, 1);
    },
    noteInput(target: ComposerTarget): boolean {
      const entry = active.find((a) => sameComposerTarget(a.target, target));
      if (!entry) return false;
      entry.pending = true;
      return true;
    },
    takePendingInput(target: ComposerTarget): boolean {
      const entry = active.find((a) => sameComposerTarget(a.target, target));
      if (!entry?.pending) return false;
      entry.pending = false;
      return true;
    },
    beginWork(target: ComposerTarget): void {
      const entry = work.find((w) => sameComposerTarget(w.target, target));
      if (entry) entry.count += 1;
      else work.push({ target, count: 1 });
    },
    endWork(target: ComposerTarget): void {
      const idx = work.findIndex((w) => sameComposerTarget(w.target, target));
      if (idx < 0) return;
      if (work[idx].count > 1) work[idx].count -= 1;
      else work.splice(idx, 1);
    },
    isBusy(target: ComposerTarget): boolean {
      return (
        active.some((a) => sameComposerTarget(a.target, target)) ||
        work.some((w) => w.count > 0 && sameComposerTarget(w.target, target))
      );
    },
  };
}

/** 光标放到框末（打开会话、插入图片之后都要它）。 */
export function setCaretEnd(el: HTMLElement): void {
  const sel = window.getSelection();
  if (!sel) return;
  const range = document.createRange();
  range.selectNodeContents(el);
  range.collapse(false);
  sel.removeAllRanges();
  sel.addRange(range);
}

/**
 * 记下输入区此刻的光标/选区（打开「＋」菜单那一刻用）。
 *
 * 菜单一开、焦点就可能离开输入区，等系统选择器回来时 `window.getSelection()` 已经不在框里；
 * 不先记一份，选进来的图就只能追加到末尾。选区不在这个框里时返回 `null`。
 */
export function captureCaret(el: HTMLElement): Range | null {
  const sel = window.getSelection();
  if (!sel || sel.rangeCount === 0) return null;
  const range = sel.getRangeAt(0);
  if (!el.contains(range.startContainer) || !el.contains(range.endContainer)) return null;
  return range.cloneRange();
}

/**
 * 把焦点送回输入区，并恢复之前记下的光标。
 *
 * 没有可用的选区时落到框末 —— 调用方是「图片插入」，那时"追加到末尾"正是粘贴那条路在
 * 失焦之后的既有行为。**先 focus 再设选区**：反过来，Chrome 会在获得焦点那一下把光标
 * 重置到框首。
 */
export function restoreCaret(el: HTMLElement, range: Range | null): void {
  el.focus();
  if (!range || !el.contains(range.startContainer) || !el.contains(range.endContainer)) {
    setCaretEnd(el);
    return;
  }
  const sel = window.getSelection();
  if (!sel) return;
  sel.removeAllRanges();
  sel.addRange(range);
}

// ── 输入法组合闸门 ────────────────────────────────────────────────────────

/**
 * 正在输入法组合（`compositionstart` … `compositionend` 之间）的那几个输入区。
 *
 * 组合期间**绝不能**重画输入区的 DOM、也不能挪光标：预编辑串（拼音）此刻就躺在 DOM 里，
 * 重画等于把它当普通文本落下来 —— 用户看到的就是"没选字，拼音却固化进框里了"。
 * 按「会话键 + 输入元素 + 代际」记录组合上下文（P1-NEW-06）：切会话/重置目标后旧上下文
 * 立即失效，旧组合尾部的 `compositionend`/`input` 不得再写新会话 DOM/草稿，也不能延迟
 * 新会话的正常重画。
 */
interface ActiveComposition {
  target: ComposerTarget | null;
}

interface StaleCompositionTail {
  oldTarget: ComposerTarget | null;
  ended: boolean;
  sawInput: boolean;
}

/** 输入事件里与 IME 组合相关的字段（只按需读取，兼容非 InputEvent 环境）。 */
export interface CompositionInputLike {
  isComposing?: boolean;
  inputType?: string;
}

const composingTargets = new WeakMap<HTMLElement, ActiveComposition>();
const staleTails = new WeakMap<HTMLElement, StaleCompositionTail>();

/** 组合期间被推迟的那一次重画（后到的覆盖先到的：界面只认"最新该画成什么样"）。 */
let deferred: { el: HTMLElement; target: ComposerTarget | null; paint: () => void } | null = null;

function scheduleFrame(fn: () => void): void {
  if (typeof requestAnimationFrame === 'function') requestAnimationFrame(() => fn());
  else setTimeout(fn, 0);
}

function clearStaleTail(el: HTMLElement): void {
  staleTails.delete(el);
}

function armStaleTail(el: HTMLElement, oldTarget: ComposerTarget | null, ended: boolean): void {
  // 不按固定超时丢弃：旧组合的尾部事件何时到达由系统 IME 决定。改为由事件本身
  // 判定（组合类 input 一直拒绝；新会话的普通 input 或新的 compositionstart 清掉尾部）。
  const tail: StaleCompositionTail = { oldTarget, ended, sawInput: false };
  staleTails.set(el, tail);
}

/** 这个输入区是否正处在 IME 组合中（组件状态之外的 DOM 侧兜底；可按目标过滤）。 */
export function composerIsComposing(el: HTMLElement, target?: ComposerTarget | null): boolean {
  const active = composingTargets.get(el);
  if (!active) return false;
  if (target && active.target && !sameComposerTarget(active.target, target)) return false;
  return true;
}

/** 切换会话/重置输入区目标时调用：旧组合上下文立即失效，旧 deferred 重画作废。 */
export function resetComposition(el: HTMLElement): void {
  const active = composingTargets.get(el);
  if (deferred?.el === el) deferred = null;
  if (!active) return;
  composingTargets.delete(el);
  armStaleTail(el, active.target, false);
}

/**
 * `compositionstart` / `compositionend` 的落点（组件在输入区上挂同名事件时调）。
 *
 * 返回这次事件是否属于当前目标；旧目标的 `compositionend` 返回 false 并进入旧尾部窗口。
 * 组合结束**不立刻**画：上屏那一下 DOM 还在落字，最后一次 `input` 可能排在
 * `compositionend` 之后 —— 等一帧，让草稿先写完（`applyComposer` 读的就是草稿）。
 */
export function noteComposition(
  el: HTMLElement,
  started: boolean,
  target?: ComposerTarget | null,
): boolean {
  if (started) {
    clearStaleTail(el);
    composingTargets.set(el, { target: target ?? null });
    return true;
  }
  const active = composingTargets.get(el);
  if (!active) {
    const tail = staleTails.get(el);
    if (tail) {
      tail.ended = true;
      if (tail.sawInput) clearStaleTail(el);
    }
    return false;
  }
  composingTargets.delete(el);
  if (target && active.target && !sameComposerTarget(active.target, target)) {
    if (deferred?.el === el) deferred = null;
    armStaleTail(el, active.target, true);
    return false;
  }
  const d = deferred;
  if (d && d.el === el) {
    if (target && d.target && !sameComposerTarget(d.target, target)) {
      deferred = null;
    } else {
      scheduleFrame(() => {
        if (deferred !== d) return;
        if (composerIsComposing(el, target ?? d.target)) return; // 又进了组合 / 已经画过了
        deferred = null;
        d.paint();
      });
    }
  }
  return true;
}

/**
 * 旧组合尾部的 `input`：拒绝写入新会话 DOM/草稿；取走旧尾部后允许后续正常输入。
 *
 * 优先看 InputEvent 自身：带 `isComposing` 或 `inputType` 含 composition 的是旧组合
 * 尾部（无论隔了多久都拒绝）；明确的普通输入（新会话用户打字）立即清掉尾部并放行，
 * 不会被旧尾部误拦。没传事件时保持保守：按旧尾部拒绝直到 ended + 被消费。
 */
export function isStaleCompositionInput(
  el: HTMLElement,
  target?: ComposerTarget | null,
  ev?: CompositionInputLike,
): boolean {
  const active = composingTargets.get(el);
  if (active && target && active.target && !sameComposerTarget(active.target, target)) {
    // 会话/代际已经切走但事件先于 effect 到达：当场作废旧组合上下文并进入旧尾部窗口。
    resetComposition(el);
  }
  const tail = staleTails.get(el);
  if (!tail) return false;
  if (target && tail.oldTarget && sameComposerTarget(tail.oldTarget, target)) {
    clearStaleTail(el);
    return false;
  }
  if (ev) {
    const compositionLike =
      ev.isComposing === true ||
      (typeof ev.inputType === 'string' && /composition/i.test(ev.inputType));
    if (!compositionLike) {
      // 新会话的非组合输入：旧尾部不再适用，放行并清掉尾部。
      clearStaleTail(el);
      return false;
    }
  }
  tail.sawInput = true;
  if (tail.ended) clearStaleTail(el);
  return true;
}

/**
 * 组合中就把这次重画推迟到组合结束；否则当场跑。
 *
 * **推迟的是"重画这件事"，不是某一刻的会话**：到点后 `paint` 自己重读当前会话键 ——
 * 组合结束与点击切会话可能落在同一帧，拿旧键重画会把上一条的草稿盖过来。新目标与旧组合
 * 上下文不匹配时旧上下文当场失效，不会延迟新会话绘制。
 */
export function paintWhenNotComposing(
  el: HTMLElement,
  paint: () => void,
  target?: ComposerTarget | null,
): void {
  const active = composingTargets.get(el);
  if (active && target && active.target && !sameComposerTarget(active.target, target)) {
    resetComposition(el);
  }
  if (composerIsComposing(el, target)) {
    deferred = { el, target: target ?? composingTargets.get(el)?.target ?? null, paint };
    return;
  }
  const d = deferred;
  if (d && d.el === el && (!target || !d.target || sameComposerTarget(d.target, target))) deferred = null;
  paint();
}

/**
 * 把一张图插到**光标处**（不是框末）—— "在图片前后添加文字"这件事全靠它：
 * 光标在中间，图就落在中间；前后各有一段文字时，那两段就是两条消息。
 */
function insertChip(el: HTMLElement, seg: ComposerSeg & { kind: 'image' }): void {
  const chip = chipEl(seg);
  const sel = window.getSelection();
  const inside = sel && sel.rangeCount > 0 && el.contains(sel.getRangeAt(0).startContainer);
  if (!inside) {
    el.appendChild(chip);
    setCaretEnd(el);
    return;
  }
  const range = sel!.getRangeAt(0);
  range.deleteContents();
  range.insertNode(chip);
  // 光标停到图后面：用户接着打的字就落在图的**后面**那一半，顺序自然是对的。
  const after = document.createRange();
  after.setStartAfter(chip);
  after.collapse(true);
  sel!.removeAllRanges();
  sel!.addRange(after);
}

// ── 字节那一层 ────────────────────────────────────────────────────────────

/** 字节 → base64（分块，别拿 `String.fromCharCode(...bytes)` 一次性摊——大图会把栈撑爆）。 */
function bytesToBase64(bytes: Bytes): string {
  let out = '';
  const CHUNK = 0x8000;
  for (let i = 0; i < bytes.length; i += CHUNK) {
    out += String.fromCharCode(...bytes.subarray(i, i + CHUNK));
  }
  return btoa(out);
}

/** `data:image/png;base64,…` → 字节 + 扩展名（浏览器塞进 DOM 的图常常就是这个形状）。 */
function bytesOfDataUrl(src: string): { bytes: Bytes; ext: string; mime: string } | null {
  const comma = src.indexOf(',');
  if (!src.startsWith('data:') || comma < 0) return null;
  const head = src.slice(5, comma);
  if (!head.includes('base64')) return null;
  const mime = head.split(';')[0].trim();
  const ext = extOfMime(mime);
  try {
    const bin = atob(src.slice(comma + 1));
    const bytes = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
    return { bytes, ext: ext ?? 'png', mime };
  } catch {
    return null;
  }
}

/**
 * 认不出来的格式（比如剪贴板给的是 TIFF）用画布转成 PNG —— 浏览器能画出来就说明它有解码器，
 * 转一手比"跟用户说这个格式不支持"有用得多。
 */
async function toPng(blob: Blob): Promise<{ bytes: Bytes; ext: string; mime: string } | null> {
  try {
    const bmp = await createImageBitmap(blob);
    const cv = document.createElement('canvas');
    cv.width = bmp.width;
    cv.height = bmp.height;
    const ctx = cv.getContext('2d');
    if (!ctx) return null;
    ctx.drawImage(bmp, 0, 0);
    bmp.close?.();
    const out = await new Promise<Blob | null>((resolve) => cv.toBlob(resolve, 'image/png'));
    if (!out) return null;
    return { bytes: new Uint8Array(await out.arrayBuffer()), ext: 'png', mime: 'image/png' };
  } catch {
    return null;
  }
}

/** 一个图片 Blob → 落盘要的三样（字节 / 扩展名 / 类型）。转不出来返回 `null`。 */
async function bytesOfBlob(blob: Blob): Promise<{ bytes: Bytes; ext: string; mime: string } | null> {
  const ext = extOfMime(blob.type);
  if (ext && blob.size > 0) {
    return { bytes: new Uint8Array(await blob.arrayBuffer()), ext, mime: blob.type };
  }
  return toPng(blob);
}

/**
 * 一个 Blob → 一张**已在框里、已落盘**的图片段。
 *
 * 预览 URL 用 `blob:`（不是原样的 data URL）：data URL 会把整份字节挂在输入区里，大图在保存
 * 与重画时都要多拷一遍。
 */
async function stageBlob(blob: Blob): Promise<ComposerSeg & { kind: 'image' }> {
  const got = await bytesOfBlob(blob);
  if (!got) throw new Error(t('这个图片格式读不出来'));
  const base64 = bytesToBase64(got.bytes);
  // 粘贴/拖入的图片字节经 `save_pasted_image` 落盘时是随机新名，同目录不会有同 stem MP4：
  // 这条分支（以及 `data:` 分支）没有兄弟文件可配对，探测为 unknown 就保持 unknown。
  const path = await savePastedImage(base64, got.ext);
  const liveState = await detectLiveState(path);
  const live = liveState === 'live';
  // Live 预览走缩略图通道（只取静态主图的小图，不把整份 Live 读进输入区）；普通图保持 blob URL。
  const url = live ? (await imageThumbDataUrl(path)).url : URL.createObjectURL(new Blob([got.bytes], { type: got.mime }));
  return {
    kind: 'image',
    path,
    url,
    name: fileNameOf(path),
    size: got.bytes.length,
    live: live || undefined,
    liveState,
    sendLive: live ? true : undefined,
  };
}

/** 问后端这张图的四态探测结果；任何异常/缺项都按 `unknown`（不把未确认文件当普通静态图）。 */
async function detectLiveState(path: string): Promise<LiveProbeState> {
  try {
    const probes = await liveProbe([path]);
    return probeStateOf(probes[0]?.state);
  } catch {
    return 'unknown';
  }
}

/** 暂存文件的文件名就是这条消息的名字（"图片-20261013-153012.png"）。 */
function fileNameOf(path: string): string {
  const parts = path.split(/[\\/]/);
  return parts[parts.length - 1] || t('图片');
}

// ── 粘贴 ──────────────────────────────────────────────────────────────────

/** 剪贴板里那几张图（没图 = 空表，交给浏览器的默认粘贴去处理文字）。 */
export function imageFiles(dt: DataTransfer | null): File[] {
  if (!dt) return [];
  const out: File[] = [];
  for (const item of Array.from(dt.items)) {
    if (item.kind !== 'file' || !item.type.startsWith('image/')) continue;
    const f = item.getAsFile();
    if (f) out.push(f);
  }
  return out;
}

export interface ComposerInsertOptions {
  /**
   * 每次 DOM 写入前校验目标仍是发起那次异步准备的「会话键 + 输入元素 + 代际」。
   * 返回 false 时丢弃全部已准备结果并回收预览 URL，不碰新会话的 DOM。
   */
  alive?: () => boolean;
  /** 校验通过、真正写入 DOM 之前调用（恢复光标等）；与写入之间不得有 await。 */
  beforeInsert?: () => void;
  /**
   * 是否允许 vivo 双文件实况配对合成（默认 true；只有显式 false 跳过）。
   * LocalSend 会话输入框传 false：对端不支持 Live，保持原 JPG 路径与 unknown 语义。
   */
  allowPairedLive?: boolean;
}

function revokeSegmentUrl(seg: ComposerSeg & { kind: 'image' }): void {
  if (seg.url.startsWith('blob:')) URL.revokeObjectURL(seg.url);
}

/**
 * 把这几张图落盘并插到光标处（`paste` 事件那条路）。
 *
 * 先完成全部异步准备（落盘/探测/预览），再在最后一次目标校验通过后**同步**写入 DOM；
 * 期间会话切换/元素换代就丢弃准备结果并回收 `blob:` URL。一张失败不影响其余几张：
 * 坏的那张报一句原话（`onError`），别的照常进框。
 */
export async function insertImages(
  el: HTMLElement,
  files: readonly File[],
  onError: (msg: string) => void,
  opts?: ComposerInsertOptions,
): Promise<boolean> {
  const alive = opts?.alive ?? (() => true);
  if (!alive()) return false;
  const prepared: (ComposerSeg & { kind: 'image' })[] = [];
  const discard = () => {
    for (const seg of prepared) revokeSegmentUrl(seg);
    prepared.length = 0;
  };
  for (const f of files) {
    try {
      const seg = await stageBlob(f);
      if (!alive()) {
        revokeSegmentUrl(seg);
        discard();
        return false;
      }
      prepared.push(seg);
    } catch (e) {
      if (!alive()) {
        discard();
        return false;
      }
      onError(e instanceof Error ? e.message : String(e));
    }
  }
  if (!prepared.length) return false;
  if (!alive()) {
    discard();
    return false;
  }
  opts?.beforeInsert?.();
  if (!alive()) {
    discard();
    return false;
  }
  for (const seg of prepared) insertChip(el, seg);
  return true;
}

/**
 * 把**系统选择器选中的那几张图**插到光标处（安卓那颗「＋」→「图片」那条路，F-118）。
 *
 * 与粘贴那条路的区别只在"字节从哪来"：粘贴给我们的是 `File` / `content://`，这一条给的是
 * **原生已经拷好的本机路径**（见 `pickFiles`），所以不必再落盘一次 —— 只把预览读出来
 * （`readImageDataUrl`，与草稿重建用的是同一个读法），做出一段与粘贴完全同形的图片段。
 * 之后的事一条都不用改：发送顺序、对端的图、草稿里那张缩略图都走同一份模型。
 *
 * 读不出预览的那一张（超过预览上限的大图、扩展名不在名单里的）报一句原话并跳过 ——
 * 与粘贴那条路的失败口径一致。
 */
export async function insertImagePicks(
  el: HTMLElement,
  picks: readonly { path: string; name: string; size: number; mime?: string }[],
  onError: (msg: string) => void,
  opts?: ComposerInsertOptions,
): Promise<boolean> {
  const alive = opts?.alive ?? (() => true);
  if (!alive()) return false;
  let probeStates: LiveProbeState[] = picks.map(() => 'unknown');
  if (picks.length) {
    try {
      const probes = await liveProbe(picks.map((p) => p.path));
      probeStates = picks.map((_, i) => probeStateOf(probes[i]?.state));
    } catch {
      probeStates = picks.map(() => 'unknown');
    }
  }
  if (!alive()) return false;
  const prepared: (ComposerSeg & { kind: 'image' })[] = [];
  const discard = () => {
    for (const seg of prepared) revokeSegmentUrl(seg);
    prepared.length = 0;
  };
  for (let i = 0; i < picks.length; i++) {
    if (!alive()) {
      discard();
      return false;
    }
    const p = picks[i];
    const probeState = probeStateOf(probeStates[i]);
    // vivo 双文件实况：原 JPG 探测为 unknown("unconfirmed_trailer")，配对成功后改用合成的
    // 标准单文件容器路径并视为 live；未命中保持原路径与 unknown 语义。
    // LocalSend 会话（allowPairedLive: false）完全跳过配对，保持原路径与 unknown。
    const resolved =
      opts?.allowPairedLive === false
        ? { entry: p, state: probeState, paired: false }
        : await resolvePairedLiveEntry(p, probeState);
    if (!alive()) {
      discard();
      return false;
    }
    const state = resolved.state;
    const effectivePath = resolved.entry.path;
    const size = resolved.entry.size;
    const isLive = state === 'live';
    try {
      // 统一取小尺寸缩略图：Live 只取静态主图的小图（不读整份 >12MB 的 Live 容器），
      // 普通图也缩小，输入框芯片不再解码大图。
      const url = (await imageThumbDataUrl(effectivePath)).url;
      const seg: ComposerSeg & { kind: 'image' } = {
        kind: 'image',
        path: effectivePath,
        url,
        name: p.name,
        size,
        live: isLive || undefined,
        liveState: state,
        sendLive: isLive ? true : undefined,
      };
      if (!alive()) {
        revokeSegmentUrl(seg);
        discard();
        return false;
      }
      prepared.push(seg);
    } catch (e) {
      if (!alive()) {
        discard();
        return false;
      }
      const reason = e instanceof Error ? e.message : String(e);
      onError(
        isLive
          ? getLocale() === 'zh-CN' && reason
            ? t('实况照片预览失败：{reason}', { reason })
            : t('实况照片预览失败')
          : reason,
      );
    }
  }
  if (!prepared.length) return false;
  if (!alive()) {
    discard();
    return false;
  }
  opts?.beforeInsert?.();
  if (!alive()) {
    discard();
    return false;
  }
  // 到这一刻起全是同步 DOM 写入，不会在两次 insertChip 之间被切会话打断。
  for (const seg of prepared) insertChip(el, seg);
  return true;
}

export interface AdoptDomImagesOptions {
  /** 每轮认领开始前取走「待重扫」标记（同目标认领期间又有新 input）。 */
  takePendingInput?: () => boolean;
  /** 最多认领轮数（默认 `MAX_ADOPTION_PASSES`），防 DOM 持续新增导致失控。 */
  maxPasses?: number;
  /** 是否允许 vivo 双文件实况配对（默认 true；LocalSend 会话传 false 跳过）。 */
  allowPairedLive?: boolean;
}

/** 一次认领最多连续处理多少轮（连续插入多张 DOM 图片时循环重扫，直到无待认领节点）。 */
export const MAX_ADOPTION_PASSES = 16;

/**
 * 认领浏览器**自己塞进输入区**的图（`input` 事件那条路）。
 *
 * 为什么两套路：桌面端 WebView 的 `paste` 事件一般会连字节一起给我们（上面那条路），但
 * **输入法的剪贴板**（安卓那半就是靠它）不走 `paste`，它是直接往 `contenteditable` 里插一个
 * `<img>`；插进来的 `src` 可能是 `data:`、`blob:`，也可能是一个 `content://`（那时得请
 * 原生那一跳把它拷成文件）。认领 = 把这个 `<img>` 换成我们自己那张有路径的图（`data-path`）。
 *
 * 第一轮认领期间同目标又收到 `input`（浏览器插入第二张图等）时，调用方用闸门置待重扫标记；
 * 每轮结束重新扫描仍未认领的 DOM 图片，继续认领直到清空或达到轮数上限（P1-NEW-08）。
 *
 * 返回"有没有认领到东西"（调用方据此决定要不要再序列化一次）。
 */
export async function adoptDomImages(
  el: HTMLElement,
  onError: (msg: string) => void,
  alive: () => boolean = () => true,
  opts?: AdoptDomImagesOptions,
): Promise<boolean> {
  const maxPasses = Math.max(1, opts?.maxPasses ?? MAX_ADOPTION_PASSES);
  const allowPairedLive = opts?.allowPairedLive !== false;
  const revokedSources = new Set<string>();
  let ok = false;
  for (let pass = 0; pass < maxPasses; pass += 1) {
    if (!alive()) return ok;
    opts?.takePendingInput?.();
    const pending = Array.from(el.querySelectorAll('img:not([data-path])')) as HTMLImageElement[];
    if (pending.length === 0) return ok;
    const revokeSrc = (img: HTMLImageElement) => {
      const src = img.getAttribute('src') ?? '';
      if (src.startsWith('blob:') && !revokedSources.has(src)) {
        revokedSources.add(src);
        URL.revokeObjectURL(src);
      }
    };
    const abortRemaining = (from: number) => {
      for (let j = from; j < pending.length; j += 1) revokeSrc(pending[j]);
    };
    for (let i = 0; i < pending.length; i += 1) {
      const img = pending[i];
      // 异步准备期间会话已切换/输入区已换代：不再触碰 DOM，直接放弃并回收尚未认领的 blob 预览。
      if (!alive()) {
        abortRemaining(i);
        return ok;
      }
      const src = img.getAttribute('src') ?? '';
      try {
        const seg = await stageSrc(src, allowPairedLive);
        if (!alive()) {
          revokeSegmentUrl(seg);
          abortRemaining(i + 1);
          return ok;
        }
        const chip = chipEl(seg);
        img.replaceWith(chip);
        ok = true;
      } catch (e) {
        if (!alive()) {
          abortRemaining(i + 1);
          return ok;
        }
        onError(e instanceof Error ? e.message : String(e));
        img.remove();
      } finally {
        // 认领这一步会给新 chip **另 mint 一条** `blob:` URL（见 `stageSrc`）；原来那个 `<img>`
        // （无论成功被换掉、还是失败被摘掉）此刻已经不在 DOM 里 —— 它那条 `blob:` URL 再没人读，
        // 不 revoke 就是一份永不释放的浏览器内存。放在 `finally`、且在 `replaceWith`/`remove`
        // **之后**才 revoke：这一刻原图确已不在任何 chip/预览里，不会把正在显示的图弄裂。
        // `data:` / `content://` 不是对象 URL，revoke 无意义也不该收。
        revokeSrc(img);
      }
    }
    if (!alive()) return ok;
    // 下一轮重新 querySelectorAll 扫描：本轮期间新插入的未认领图片会在这里被继续认领；
    // 没有剩余节点时下一轮直接返回。
  }
  return ok;
}

/** 一个 `<img src>` → 已在框里、已落盘的图片段。`allowPairedLive=false` 时跳过 vivo 配对。 */
async function stageSrc(src: string, allowPairedLive = true): Promise<ComposerSeg & { kind: 'image' }> {
  const data = bytesOfDataUrl(src);
  if (data) {
    // 剪贴板/拖入的 `data:` 图片同样经随机新名落盘，没有同 stem MP4 可配对；保持原始语义。
    const path = await savePastedImage(bytesToBase64(data.bytes), data.ext);
    const liveState = await detectLiveState(path);
    const live = liveState === 'live';
    const url = live ? (await imageThumbDataUrl(path)).url : URL.createObjectURL(new Blob([data.bytes], { type: data.mime || 'image/png' }));
    return {
      kind: 'image',
      path,
      url,
      name: fileNameOf(path),
      size: data.bytes.length,
      live: live || undefined,
      liveState,
      sendLive: live ? true : undefined,
    };
  }
  if (src.startsWith('blob:')) return stageBlob(await (await fetch(src)).blob());
  if (src.startsWith('http:') || src.startsWith('https:')) return stageBlob(await (await fetch(src)).blob());
  // 剩下的交给原生那一跳（安卓的 `content://` 就在这里）：它把那份 URI 拷成暂存文件，
  // 连字节数一起给回来 —— 路径已经在手上，预览的 URL 再向它要一次（Live 走静态主图通道）。
  // 原生拷贝 JPG 时已尽力把同目录同 stem 配对 MP4 拷到同一 stem（见 `UriStaging.copyPairedVivoVideo`）。
  const picked = await resolveImageUri(src);
  const name = fileNameOf(picked.path);
  const probeState = await detectLiveState(picked.path);
  const entry = { path: picked.path, name, size: picked.size };
  const resolved = allowPairedLive
    ? await resolvePairedLiveEntry(entry, probeState)
    : { entry, state: probeState, paired: false };
  const liveState = resolved.state;
  const live = liveState === 'live';
  const url = (await imageThumbDataUrl(resolved.entry.path)).url;
  return {
    kind: 'image',
    path: resolved.entry.path,
    url,
    name: resolved.entry.name,
    size: resolved.entry.size,
    live: live || undefined,
    liveState,
    sendLive: live ? true : undefined,
  };
}