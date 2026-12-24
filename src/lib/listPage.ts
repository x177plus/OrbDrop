import { tick } from 'svelte';

/** 普通列表首批渲染、以及每次「显示更多」追加的条数。 */
export const LIST_PAGE_SIZE = 100;

/** 会话消息首批渲染、以及每次向上加载历史追加的条数。 */
export const CHAT_PAGE_SIZE = 120;

/**
 * 列表「显示更多」后把焦点交给新出现的第一项（仅当触发按钮原先持有焦点）。
 * 调用方先更新列表状态，再调用这里；`scope` 是包含列表行的容器，`selector` 只匹配真实行。
 */
export async function focusAfterMore(
  scope: ParentNode | null,
  selector: string,
  index: number,
): Promise<void> {
  if (!scope) return;
  await tick();
  scope.querySelectorAll<HTMLElement>(selector)[index]?.focus();
}
