/**
 * 单会话导出（聊天记录）的前端纯逻辑：会话目标、建议文件名、保存路径归一化与格式推断。
 *
 * 不依赖 Tauri / Svelte，`scripts/test-chat-export.mjs` 直接测这一份；真正的文件内容与写盘
 * 在后端 `chat_export` 命令（`src-tauri/src/chat_export.rs`）。
 */

export type ChatExportFormat = 'json' | 'html';

/** 后端 `chat_export` 要的会话坐标：一对一用对端设备 id，群发用名单 id，群聊用群 id。 */
export interface ChatExportTarget {
  mode: 'direct' | 'broadcast' | 'group';
  id: string;
}

export interface ChatExportPath {
  path: string;
  format: ChatExportFormat;
}

/** 界面上的会话视图 → 后端 `(mode, id)`；空会话或未知模式返回 `null`。 */
export function exportTargetOf(
  thread: { mode: string; id: string; participants: readonly string[] } | null | undefined,
): ChatExportTarget | null {
  if (!thread) return null;
  if (thread.mode === 'direct') {
    const peerId = (thread.participants[0] ?? '').trim();
    return peerId ? { mode: 'direct', id: peerId } : null;
  }
  if (thread.mode === 'broadcast' || thread.mode === 'group') {
    const id = thread.id.trim();
    return id ? { mode: thread.mode, id } : null;
  }
  return null;
}

/** 除路径分隔符与 Windows 保留字符之外，控制字符也不能进文件名。 */
function isIllegalNameChar(ch: string): boolean {
  const code = ch.codePointAt(0) ?? 0;
  if (code <= 0x1f || code === 0x7f) return true;
  return '\\/:*?"<>|'.includes(ch);
}

/**
 * 建议文件名的主干：替换非法字符、去掉首尾空白与点号、最长 60 个字符（按 Unicode 标量，
 * 不切坏代理对）；空标题回落 `chat-history`。
 */
export function exportFileStem(title: string): string {
  const mapped = [...(title ?? '')].map((ch) => (isIllegalNameChar(ch) ? '_' : ch));
  const clipped = mapped.slice(0, 60).join('');
  const trimmed = clipped.replace(/^[\s.]+|[\s.]+$/g, '');
  return trimmed || 'chat-history';
}

function localDateStamp(now: Date): string {
  const y = now.getFullYear();
  const m = String(now.getMonth() + 1).padStart(2, '0');
  const d = String(now.getDate()).padStart(2, '0');
  return `${y}-${m}-${d}`;
}

/** 桌面保存对话框的默认文件名：`OrbDrop-<会话名>-<YYYY-MM-DD>.<json|html>`。 */
export function chatExportFileName(title: string, format: ChatExportFormat, now: Date = new Date()): string {
  const ext: ChatExportFormat = format === 'html' ? 'html' : 'json';
  return `OrbDrop-${exportFileStem(title)}-${localDateStamp(now)}.${ext}`;
}

/**
 * 保存对话框返回的路径 → `{ path, format }`：
 * - `.html` / `.htm`（大小写不敏感）→ HTML；
 * - `.json` → JSON；
 * - 没有扩展名 → 补 `.json`；
 * - 其他扩展名 → 按 JSON 写用户选定的路径（不擅自改名）。
 */
export function normalizeChatExportPath(picked: string): ChatExportPath {
  const raw = (picked ?? '').trim();
  if (!raw) return { path: '', format: 'json' };
  const base = raw.split(/[\\/]/).pop() ?? '';
  const dot = base.lastIndexOf('.');
  const ext = dot > 0 ? base.slice(dot + 1).toLowerCase() : '';
  if (ext === 'html' || ext === 'htm') return { path: raw, format: 'html' };
  if (ext === 'json') return { path: raw, format: 'json' };
  if (!ext) return { path: `${raw}.json`, format: 'json' };
  return { path: raw, format: 'json' };
}
