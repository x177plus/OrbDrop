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
