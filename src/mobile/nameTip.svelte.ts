/**
 * 移动端「长名称」浮层状态。
 *
 * 列表里的设备名 / 会话名只能单行省略（保持行高与列对齐）；移动端没有 hover，所以点一下
 * 被截断的名称时，由 `NameTipLayer` 在可视区域内展示完整文本。触发点只登记状态，气泡由
 * 最外层定位，避免被列表滚动容器裁掉。
 */
export type NameTipState = {
  text: string;
  trigger: HTMLElement;
};

let current = $state<NameTipState | null>(null);

export function getNameTip(): NameTipState | null {
  return current;
}

export function showNameTip(text: string, trigger: HTMLElement): void {
  current = { text, trigger };
}

export function hideNameTip(): void {
  current = null;
}

export function isNameTruncated(el: HTMLElement | null): boolean {
  // 单选行按水平溢出判断；浏览设备选项是两行 line-clamp，溢出发生在纵向。
  return !!el && (el.scrollWidth > el.clientWidth + 1 || el.scrollHeight > el.clientHeight + 1);
}

/** 名称被截断时，点名称显示完整文本并阻止它触发所在行的原动作。 */
export function handleNameTipClick(e: MouseEvent, text: string): void {
  const el = e.currentTarget as HTMLElement | null;
  if (!el || !isNameTruncated(el)) return;
  e.preventDefault();
  e.stopPropagation();
  showNameTip(text, el);
}
