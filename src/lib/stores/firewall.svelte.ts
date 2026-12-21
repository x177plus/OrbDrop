import * as api from '$lib/api';
import type { FirewallStatus } from '$lib/types';

/**
 * Windows 防火墙放行状态（N-06）：桌面端首次运行弹窗与设置页状态行共用同一份。
 *
 * 状态归后端（`src-tauri/src/firewall.rs`）：这里只负责取初值、执行授权/稍后，并把结果
 * 留给两处界面共享。非 Windows 平台后端返回 `supported: false`，两处都不画入口。
 */
let status = $state<FirewallStatus | null>(null);
let busy = $state(false);
let allowPending: Promise<FirewallStatus> | null = null;
let refreshPending: Promise<void> | null = null;

export function getFirewallStatus(): FirewallStatus | null {
  return status;
}

export function isFirewallBusy(): boolean {
  return busy;
}

/**
 * 首次运行提示该不该弹：只认后端算好的 `needsPrompt`（支持平台 && 未放行 &&
 * 检查无错 && 当前 exe 没点过「稍后」），前端不再自己拼条件。
 */
export function firewallPrompt(): FirewallStatus | null {
  const s = status;
  return s && s.supported && s.needsPrompt ? s : null;
}

/** 刷新状态（重复调用合并成一次；检测失败只记日志，不假装已放行）。 */
export function refreshFirewallStatus(): Promise<void> {
  if (refreshPending) return refreshPending;
  refreshPending = (async () => {
    try {
      status = await api.firewallStatus();
    } catch (e) {
      console.error('读取 Windows 防火墙状态失败:', e);
    } finally {
      refreshPending = null;
    }
  })();
  return refreshPending;
}

/**
 * 请求放行（会弹 UAC）。同一时刻只跑一条；成功/失败都用最新状态覆盖本地快照。
 * 用户取消 UAC 时后端 reject，界面把错误显示在弹窗/设置页里。
 */
export function allowFirewall(): Promise<FirewallStatus> {
  if (allowPending) return allowPending;
  busy = true;
  const p = api
    .firewallAllow()
    .then((next) => {
      status = next;
      return next;
    })
    .finally(() => {
      busy = false;
      allowPending = null;
    });
  allowPending = p;
  return p;
}

/** 「稍后」：后端按当前 exe 路径落盘记住，返回 `needsPrompt: false` 的状态。 */
export async function dismissFirewallPrompt(): Promise<FirewallStatus> {
  const next = await api.firewallDismiss();
  status = next;
  return next;
}
