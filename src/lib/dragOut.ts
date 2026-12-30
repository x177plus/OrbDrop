import { prepareDragOut, startDragOut } from './api';
import { t } from '$lib/i18n.svelte';
import type { DragOutSource } from './types';

/**
 * 拖拽下载（F-46）：把共享项里的文件/目录，或会话里已落盘的文件/封装图片，拖到资源管理器
 * （Finder）或其他应用里。
 *
 * 用不了网页的 HTML5 拖拽（`draggable` / `dragstart`）：网页拖拽出不了 webview，跨进程落到
 * 资源管理器必须是 OS 的原生拖放，而原生拖放得由 Rust 侧发起（见 `src-tauri/src/drag.rs`）。
 * 这里只负责**认手势**：主键按下、移动过阈值 → `prepare`（对端项同时开始在后台下到暂存
 * 目录；会话封装图片先解封装落到拖出缓存）→ `start` 起拖（阻塞到用户松手）。
 */

/** 移动多少像素算"要拖出去"。低于它还是普通的按下/点击，不该惊动后端。 */
const DRAG_THRESHOLD_PX = 6;

export interface DragOutParams {
  /** `null` = 这一项此刻不能拖（还没落盘 / 接收中）：手势整套跳过。 */
  source: DragOutSource | null;
  /** 拖拽过程中的提示（"正在准备…"、失败原因），由界面转成浮层提示。 */
  onMessage?: (msg: string) => void;
}

export function dragOut(node: HTMLElement, params: DragOutParams) {
  let current = params;
  let down: { x: number; y: number } | null = null;
  let fired = false;
  /** 按下时抓到指针的那个元素（`target` 本身，而不是外层节点）：见 `onPointerDown`。 */
  let captureEl: Element | null = null;

  function onPointerDown(e: PointerEvent) {
    if (e.button !== 0) return;
    if (!current.source) {
      down = null;
      fired = false;
      return;
    }
    // 行内的按钮/开关/展开箭头有自己的点击语义，别让它们变成拖拽把手。
    // 可聚焦的整行打开按钮标记了 `data-drag-handle`：它同时是拖拽把手，不能当普通按钮跳过。
    if ((e.target as HTMLElement | null)?.closest('button:not([data-drag-handle]), input, label, a, .chev, .ua-rowchev')) return;
    /* **必须抓指针捕获**：拖出的判定（越过 6px 阈值）靠 pointermove 事件，而事件只送给
       "指针底下那个元素"。甩得快的时候第一个 move 就已经落在这一格之外了 —— 那一趟事件
       谁都没收到，这一次拖出**整趟不成立**（用户看到的正是"拖一下没反应，再慢慢拖一次
       就行"）。捕获之后，不管指针甩到哪儿，move 都会先送到捕获元素并冒泡到这一格。

       捕获落在 **`e.target` 本身**而不是外层的 `node`：这样点击里的 pointerup / click
       目标仍是原来的按钮（或按钮里的图），`onclick` 照常触发；抓在外层会把 click 目标
       改成外层节点，把气泡里的「打开 / 看大图」整趟吃掉。 */
    const targetEl = e.target instanceof Element ? e.target : node;
    captureEl = targetEl;
    try {
      targetEl.setPointerCapture(e.pointerId);
    } catch {
      captureEl = null;
    }
    down = { x: e.clientX, y: e.clientY };
    fired = false;
  }

  function onPointerMove(e: PointerEvent) {
    if (!down || fired || e.buttons !== 1 || !current.source) return;
    const dx = e.clientX - down.x;
    const dy = e.clientY - down.y;
    if (dx * dx + dy * dy < DRAG_THRESHOLD_PX * DRAG_THRESHOLD_PX) return;
    fired = true;
    // 交给 OS 之前放掉捕获（与 `RectOrb`/`Orb` 起拖窗口同一条理由）：`start_drag_out` 之后
    // 页面再也收不到 pointerup，捕获就没法释放了 —— 而**留着的捕获 = 留着的 hover**，
    // 指针移开这一格也还亮着。
    if (captureEl?.hasPointerCapture(e.pointerId)) {
      captureEl.releasePointerCapture(e.pointerId);
    }
    captureEl = null;
    void fire(current);
  }

  function onPointerUp(e: PointerEvent) {
    down = null;
    if (captureEl?.hasPointerCapture(e.pointerId)) {
      captureEl.releasePointerCapture(e.pointerId);
    }
    captureEl = null;
  }

  async function fire(p: DragOutParams) {
    const src = p.source;
    if (!src) return;
    try {
      const ticket = await prepareDragOut(src);
      if (!ticket.ready) {
        // 对端项：平台实现不同（Windows 只问一次元数据就建好占位符；macOS 要先把内容暂存到
        // 镜像目录）。无论哪种，起拖都跟着**按住的主键**走 —— 所以这句必须提醒"按住不放"。
        p.onMessage?.(t('正在准备「{name}」…（请按住不放）', { name: ticket.name }));
      }
      await startDragOut(ticket.ticket);
    } catch (err) {
      p.onMessage?.(err instanceof Error ? err.message : String(err));
    }
  }

  node.addEventListener('pointerdown', onPointerDown);
  node.addEventListener('pointermove', onPointerMove);
  node.addEventListener('pointerup', onPointerUp);
  node.addEventListener('pointercancel', onPointerUp);

  return {
    update(next: DragOutParams) {
      current = next;
    },
    destroy() {
      node.removeEventListener('pointerdown', onPointerDown);
      node.removeEventListener('pointermove', onPointerMove);
      node.removeEventListener('pointerup', onPointerUp);
      node.removeEventListener('pointercancel', onPointerUp);
    },
  };
}