import { t } from '$lib/i18n.svelte';

/**
 * 桌面托盘摘要（悬停托盘图标即可看到，不展开面板）。
 *
 * 同一份输入派生两样东西：
 * 1. [`buildTraySummary`]：一行字符串 → 后端 `tray_set_summary`（原生 tooltip；macOS/Linux
 *    以及 Windows 上卡片窗口不可用 / 临时提示期间的回退）；
 * 2. [`buildTrayCard`]：结构化卡片载荷 → 后端 `tray_set_card` → Windows 悬停卡片窗口。
 *
 * 优先级与文案（两处保持一致）：
 * 1. 有未读消息 → 未读总数 / 最多 3 条未读会话（一对一 / 群聊都算）；
 * 2. 没有未读但有群邀请 → `N 个群邀请待处理`（卡片列出邀请）；
 * 3. 没有未读/群邀请但有其他待处理 → 优先 `有新版本 x.y.z`，否则 `N 项待处理`；
 * 4. 都没有 → 单行 `''` / 卡片 `null`（托盘回落在线/离线文案，悬停不弹卡片）。
 *
 * 卡片载荷里的所有显示文案都在这里用 `t()` 生成；卡片窗口只渲染，不带自己的语言状态。
 */

/** 摘要里消息正文的单行长度上限（超长截断后加 `…`）。 */
export const TRAY_SUMMARY_BODY_MAX_CHARS = 30;
/** 卡片最多展示的条目数（与后端 `MAX_CARD_ITEMS` 一致）。 */
export const TRAY_CARD_MAX_ITEMS = 3;

export type TrayUnreadMessageKind = 'text' | 'image' | 'file';

export interface TrayUnreadMessage {
  at: number;
  kind: TrayUnreadMessageKind;
  /** 文本消息正文；图片/文件为空串。 */
  text: string;
  /** 发送者显示名（一对一 = 设备备注/短名，群聊 = 消息里的名字或成员名回落）。 */
  sender: string;
}

export interface TrayUnreadConvo {
  mode: 'direct' | 'group';
  /** 一对一 = 对端短名；群聊 = 群名（没起名时为空串，摘要只写发送者）。 */
  title: string;
  unread: number;
  /** 这条会话里最新一条入站消息；还没拿到具体消息时为 `null`。 */
  latest: TrayUnreadMessage | null;
  /** 点击卡片条目时打开哪条会话（`dev:<id>` / `grp:<id>`，由 chat store 提供）。 */
  key?: string;
  /** 最新一条入站消息的本地时间（如 `12:30`，由 chat store 提供）。 */
  time?: string;
}

/** 待确认群邀请的明细（卡片列出邀请用；`chat.pendingGroups()` 的结构子集）。 */
export interface TrayInviteSummary {
  id: string;
  name: string;
  fromName: string;
  at?: number;
  buffered?: number;
}

export interface TraySummaryInput {
  /** 当前未读消息总数（`chat.unreadTotal()`）。 */
  unreadTotal: number;
  /** 有未读的会话（一对一 / 群聊），每项带最新一条入站消息。 */
  unreadConvos: readonly TrayUnreadConvo[];
  /** 待确认的群邀请数（`chat.pendingGroups().length`）。 */
  pendingGroups: number;
  /** 其他待处理数（通知、粘住的推送卡、防火墙、重要 toast、更新）。 */
  notifCount: number;
  /** 能拿到可用新版本号时传入（如 `0.4.1` / `v0.4.1`）；拿不到传 null/空。 */
  updateVersion?: string | null;
  /** 待确认群邀请的明细；缺省时卡片回退成一条汇总项。 */
  pendingInvites?: readonly TrayInviteSummary[];
}

export type TrayCardItemKind = 'direct' | 'group' | 'invite' | 'notice';

/** 卡片里的一条待办（与后端 `tray_card::CardItem` 一一对应，camelCase）。 */
export interface TrayCardItem {
  kind: TrayCardItemKind;
  /** 点击条目要打开的会话键（仅 direct / group 有）。 */
  convoKey?: string;
  name: string;
  sender?: string;
  preview: string;
  time?: string;
  unread?: number;
  badge?: string;
}

/** 托盘悬停卡片载荷（与后端 `tray_card::CardPayload` 一一对应，camelCase）。 */
export interface TrayCardPayload {
  title: string;
  items: TrayCardItem[];
  /** 头部右侧的可选总数（未读总数 / 群邀请数 / 待处理数）。 */
  count?: number;
  /** 超出 3 条的数量。 */
  more?: number;
  /** 本地化的「还有 N 条」文案。 */
  moreText?: string;
  /** 本地化底部提示。 */
  footer: string;
}

/** 折叠换行/连续空白并 trim（用于正文、名字与群名）。 */
function singleLine(value: string): string {
  return value.replace(/\s+/gu, ' ').trim();
}

/** 单行化正文并按 Unicode 标量截断；只在超长时补 `…`。 */
export function truncateTrayBody(value: string, max = TRAY_SUMMARY_BODY_MAX_CHARS): string {
  const text = singleLine(value);
  const chars = [...text];
  return chars.length > max ? `${chars.slice(0, max).join('')}…` : text;
}

function bodyOf(msg: TrayUnreadMessage): string {
  if (msg.kind === 'image') return t('[图片]');
  if (msg.kind === 'file') return t('[文件]');
  return truncateTrayBody(msg.text) || t('[消息]');
}

function latestUnread(
  convos: readonly TrayUnreadConvo[],
): { convo: TrayUnreadConvo; msg: TrayUnreadMessage } | null {
  let best: { convo: TrayUnreadConvo; msg: TrayUnreadMessage } | null = null;
  for (const convo of convos) {
    if (convo.unread <= 0 || !convo.latest) continue;
    if (!best || convo.latest.at > best.msg.at) best = { convo, msg: convo.latest };
  }
  return best;
}

/** 构造托盘 tooltip 的一行摘要；空串表示没有任何待办，回落到在线/离线文案。 */
export function buildTraySummary(input: TraySummaryInput): string {
  const unreadTotal = Math.max(0, Math.floor(input.unreadTotal));
  const unreadConvos = input.unreadConvos.filter((convo) => convo.unread > 0);

  if (unreadTotal > 0) {
    const convoCount = unreadConvos.length;
    const suffix =
      convoCount > 1
        ? ` · ${t('等 {n} 个会话', { n: convoCount, count: convoCount })}`
        : '';
    const found = latestUnread(unreadConvos);
    if (!found) {
      return `${t('{n} 条未读', { n: unreadTotal, count: unreadTotal })}${suffix}`;
    }
    const { convo, msg } = found;
    const body = bodyOf(msg);
    const sender = singleLine(msg.sender);
    const group = convo.mode === 'group' ? singleLine(convo.title) : '';
    const head = group
      ? sender && sender !== group
        ? t('{n} 条未读 · {convo} · {who}：{body}', {
            n: unreadTotal,
            count: unreadTotal,
            convo: group,
            who: sender,
            body,
          })
        : t('{n} 条未读 · {convo}：{body}', {
            n: unreadTotal,
            count: unreadTotal,
            convo: group,
            body,
          })
      : t('{n} 条未读 · {who}：{body}', {
          n: unreadTotal,
          count: unreadTotal,
          who: sender || singleLine(convo.title) || t('对方'),
          body,
        });
    return `${head}${suffix}`;
  }

  const pendingGroups = Math.max(0, Math.floor(input.pendingGroups));
  if (pendingGroups > 0) {
    return t('{n} 个群邀请待处理', { n: pendingGroups, count: pendingGroups });
  }

  const notifCount = Math.max(0, Math.floor(input.notifCount));
  if (notifCount > 0) {
    const version = (input.updateVersion ?? '').trim().replace(/^v/i, '');
    if (version) return t('有新版本 {version}', { version });
    return t('{n} 项待处理', { n: notifCount, count: notifCount });
  }

  return '';
}

// ── 悬停卡片载荷 ──────────────────────────────────────────────────────

function unreadCardItem(convo: TrayUnreadConvo): TrayCardItem {
  const msg = convo.latest;
  const sender = singleLine(msg?.sender ?? '');
  const groupTitle = singleLine(convo.title);
  const name =
    convo.mode === 'group'
      ? groupTitle || sender || t('群聊')
      : singleLine(convo.title) || sender || t('对方');
  const item: TrayCardItem = {
    kind: convo.mode,
    name,
    preview: msg ? bodyOf(msg) : t('[消息]'),
  };
  if (convo.key) item.convoKey = convo.key;
  if (convo.mode === 'group') {
    if (sender && sender !== name) item.sender = sender;
    item.badge = t('群聊');
  }
  if (convo.unread > 0) item.unread = Math.floor(convo.unread);
  if (convo.time) item.time = convo.time;
  return item;
}

function inviteCardItems(input: TraySummaryInput, pendingGroups: number): TrayCardItem[] {
  const invites = (input.pendingInvites ?? [])
    .slice()
    .sort((a, b) => (b.at ?? 0) - (a.at ?? 0));
  if (invites.length > 0) {
    return invites.map((invite) => {
      const from = singleLine(invite.fromName);
      const name = singleLine(invite.name) || from || t('群聊');
      const buffered = Math.max(0, Math.floor(invite.buffered ?? 0));
      const item: TrayCardItem = {
        kind: 'invite',
        name,
        preview:
          buffered > 0
            ? t('已有 {n} 条消息在等你', { n: buffered, count: buffered })
            : t('邀请你加入群聊'),
        badge: t('邀请'),
      };
      if (from && from !== name) item.sender = from;
      return item;
    });
  }
  // 没有邀请明细（例如只用计数构造的测试 / 旧调用点）时回退成一条汇总项。
  return [
    {
      kind: 'invite',
      name: t('{n} 个群邀请待处理', { n: pendingGroups, count: pendingGroups }),
      preview: t('点击打开 OrbDrop 处理'),
      badge: t('邀请'),
    },
  ];
}

function noticeCardItems(input: TraySummaryInput, notifCount: number): TrayCardItem[] {
  const version = (input.updateVersion ?? '').trim().replace(/^v/i, '');
  const items: TrayCardItem[] = [];
  let remaining = notifCount;
  if (version) {
    items.push({
      kind: 'notice',
      name: t('有新版本 {version}', { version }),
      preview: t('点击打开 OrbDrop 查看并更新'),
    });
    remaining = Math.max(0, remaining - 1);
  }
  if (remaining > 0) {
    items.push({
      kind: 'notice',
      name: t('{n} 项待处理', { n: remaining, count: remaining }),
      preview: t('有待处理的通知或传输'),
    });
  }
  return items;
}

/**
 * 构造托盘悬停卡片载荷；没有任何待办时返回 `null`（后端清空卡片并回落原生 tooltip）。
 *
 * 与 [`buildTraySummary`] 共用同一份输入和优先级：标题是单行摘要的首段（未读时
 * 单行摘要紧跟着最新一条预览，卡片则把每条未读会话摊成条目）。
 */
export function buildTrayCard(input: TraySummaryInput): TrayCardPayload | null {
  const unreadTotal = Math.max(0, Math.floor(input.unreadTotal));
  const pendingGroups = Math.max(0, Math.floor(input.pendingGroups));
  const notifCount = Math.max(0, Math.floor(input.notifCount));

  let title: string;
  let entries: TrayCardItem[];
  let totalEntries: number;
  let count: number;

  if (unreadTotal > 0) {
    title = t('{n} 条未读', { n: unreadTotal, count: unreadTotal });
    const convos = input.unreadConvos
      .filter((convo) => convo.unread > 0)
      .slice()
      .sort((a, b) => (b.latest?.at ?? 0) - (a.latest?.at ?? 0));
    entries = convos.map(unreadCardItem);
    totalEntries = convos.length;
    count = unreadTotal;
  } else if (pendingGroups > 0) {
    title = t('{n} 个群邀请待处理', { n: pendingGroups, count: pendingGroups });
    entries = inviteCardItems(input, pendingGroups);
    totalEntries = Math.max(pendingGroups, entries.length);
    count = pendingGroups;
  } else if (notifCount > 0) {
    const version = (input.updateVersion ?? '').trim().replace(/^v/i, '');
    title = version
      ? t('有新版本 {version}', { version })
      : t('{n} 项待处理', { n: notifCount, count: notifCount });
    entries = noticeCardItems(input, notifCount);
    totalEntries = entries.length;
    count = notifCount;
  } else {
    return null;
  }

  const shown = entries.slice(0, TRAY_CARD_MAX_ITEMS);
  const more = Math.max(0, totalEntries - shown.length);
  const payload: TrayCardPayload = {
    title,
    items: shown,
    count,
    footer: t('点击打开 OrbDrop'),
  };
  if (more > 0) {
    payload.more = more;
    payload.moreText = t('还有 {n} 条', { n: more, count: more });
  }
  return payload;
}
