/**
 * 单行输入框按回车提交。输入法组字中、组合键、Shift+Enter 不触发；
 * 调用方用 enabled 表达“当前主操作是否可用”，避免重复提交或绕过禁用态。
 */
export function onEnterSubmit(event: KeyboardEvent, action: () => void, enabled = true): void {
  if (!enabled || event.isComposing || event.keyCode === 229) return;
  if (event.key !== 'Enter' || event.shiftKey || event.altKey || event.ctrlKey || event.metaKey) return;
  event.preventDefault();
  action();
}

/**
 * 鼠标/触摸产生的 click 带 `detail >= 1`；键盘（Enter / Space）与辅助技术激活按钮的 click 为 0。
 * 列表行里的可聚焦按钮同时保留「双击鼠标执行」的旧行为，只在键盘激活时执行主动作。
 */
export function isKeyboardClick(event: MouseEvent): boolean {
  return event.detail === 0;
}

/**
 * 当前打开的顶层模态层：弹窗（ModalDialog / ConfirmDialog 的 `.overlay.open`）、
 * 文件选择框（`.picker-layer.open`）、大图查看（`.iv-layer`）与贴纸大图（`.spv-layer.modal`）。
 * 全局快捷键用它统一判断是否让路，避免只认某一种弹窗而把搜索叠到别的模态层上。
 */
export function modalLayerState(): { any: boolean; search: HTMLElement | null } {
  const layers = Array.from(
    document.querySelectorAll<HTMLElement>(
      '.overlay.open, .picker-layer.open, .iv-layer, .spv-layer.modal, .sheet-layer.open, .msgpop-layer',
    ),
  );
  const search = layers.find((layer) => layer.querySelector('#chatSearchInput')) ?? null;
  return { any: layers.length > 0, search };
}

/**
 * 应用内搜索快捷键（Ctrl/⌘ + F 搜索当前页面、Ctrl/⌘ + K 搜索会话）的公共按键识别。
 * 已阻止、IME 组合、重复键、Alt/Shift 修饰一律忽略；返回 `'f'` / `'k'` 或 `null`。
 * 调用方负责判断页面状态并 `preventDefault`。
 */
export function searchShortcutKey(event: KeyboardEvent): 'f' | 'k' | null {
  if (event.defaultPrevented || event.isComposing || event.keyCode === 229) return null;
  if (event.repeat || event.altKey || event.shiftKey) return null;
  if (!(event.ctrlKey || event.metaKey)) return null;
  const key = event.key.toLowerCase();
  return key === 'f' || key === 'k' ? key : null;
}
