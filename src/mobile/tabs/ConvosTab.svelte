<script lang="ts">
  import * as chat from "$lib/stores/chat.svelte";
  import { convoAvatarTone, convoStatusChip, isLocalSendConvo, isOfflineConvo } from "$lib/convoStatus";
  import Icon from "$lib/components/Icon.svelte";
  import EmptyState from "$lib/components/EmptyState.svelte";
  import { t } from "$lib/i18n.svelte";
  import { matchesSearch } from "$lib/search";
  import * as store from "../store.svelte";
  import { isNameTruncated, showNameTip } from "../nameTip.svelte";

  // 列表的行、未读数、最近一条的摘要与时刻都在会话 store 里算好了（原型那套 `summary` /
  // `convoLastTime` / `dotState` 是 mock 自己算的，这里一律不再重算一遍）。
  const rows = $derived(chat.convoRows());
  const invites = $derived(chat.pendingGroups());
  /** 与桌面端同一套本地筛选：只筛显示（名称 + 最后一条预览），不碰会话数据。 */
  let query = $state("");
  const visibleRows = $derived.by(() => {
    const q = query.trim().toLowerCase();
    if (!q) return rows;
    return rows.filter((row) => matchesSearch(`${row.label} ${row.sub}`, q));
  });
  const countLabel = $derived(
    query.trim()
      ? t("匹配 {matched} / {total}", { matched: visibleRows.length, total: rows.length })
      : t("{n} 个会话", { n: rows.length }),
  );

  /** 接受一条群邀请。 */
  async function join(id: string): Promise<void> {
    try {
      await chat.joinGroup(id);
    } catch (e) {
      store.failed(t("加入群聊"), e);
      return;
    }
    // `joinGroup` 自己会打开这个群，但那次打开没走 hash 路由：不把 hash 跟上去，"返回"就落到
    // 同一个 hash 上（不触发 hashchange 事件），会话子屏会退不出去 —— 路由的真相就是 hash。
    const key = chat.activeThread()?.key;
    if (key) store.navigateChat(key);
  }

  /** 拒绝一条群邀请（后端记下"拒过"，同一份邀请不会再弹）。 */
  async function dismiss(id: string): Promise<void> {
    try {
      await chat.dismissGroup(id);
    } catch (e) {
      store.failed(t("拒绝群邀请"), e);
    }
  }

  /** 名称被截断时，点名称只展示完整名称；没截断时照旧让整行打开会话。 */
  function openConvo(e: MouseEvent, key: string, label: string): void {
    const nameEl = (e.target as HTMLElement).closest(".cv-name") as HTMLElement | null;
    if (nameEl && isNameTruncated(nameEl)) {
      e.preventDefault();
      e.stopPropagation();
      showNameTip(label, nameEl);
      return;
    }
    store.navigateChat(key);
  }
</script>

<div class="body">
  <!-- 原型里没有"待确认的群邀请"这一档（那是 mock 没有的状态）：这里用文件页那张卡的同款类名
       拼出来 —— 一张 `.card.list` 里一行 `.frow`，右侧两颗小按钮。 -->
  {#if invites.length}
    <div class="sec">
      <div class="sec-label"><span>{t("群邀请")}</span><span class="num">{t("{n} 个", { n: invites.length })}</span></div>
      <div class="stack">
        {#each invites as invite (invite.id)}
          {@const extra =
            invite.buffered > 0 ? t(" · 已有 {n} 条消息在等你", { n: invite.buffered }) : ''}
          <div class="card list">
            <div class="frow">
              <span class="av grp"><Icon name="group" /></span>
              <span class="fmain">
                <span class="fname2">{invite.name}</span>
                <span class="fmeta">{t("来自 {from} · {n} 台设备{extra}", { from: invite.fromName, n: invite.members.length, extra })}</span>
              </span>
              <span class="dacts">
                <button class="btn btn-secondary btn-sm" type="button" onclick={() => void dismiss(invite.id)}>
                  {t("拒绝")}
                </button>
                <button class="btn btn-primary btn-sm" type="button" onclick={() => void join(invite.id)}>
                  {t("加入")}
                </button>
              </span>
            </div>
          </div>
        {/each}
      </div>
    </div>
  {/if}

  {#if rows.length}
    <div class="sec">
      <div class="sec-label">
        <span>{t("最近会话")}</span>
        <span class="convo-tools">
          <input
            class="input convo-search"
            type="search"
            bind:value={query}
            placeholder={t("搜索会话")}
            aria-label={t("搜索会话")}
            autocomplete="off"
            autocapitalize="off"
            spellcheck="false"
          />
          <span class="num">{countLabel}</span>
        </span>
      </div>
      {#if visibleRows.length}
        <div class="stack card list convo-list">
          {#each visibleRows as row (row.key)}
            {@const chip = convoStatusChip(row)}
            {@const localSend = isLocalSendConvo(row)}
            {@const offline = isOfflineConvo(row)}
            {@const avatarTone = convoAvatarTone(row)}
            <button
              class="convo"
              class:bc={row.mode === "broadcast"}
              class:is-offline={offline}
              type="button"
              onclick={(e) => openConvo(e, row.key, row.label)}
            >
              {#if row.mode === "broadcast"}
                <span class="av bc"><Icon name="bc" /></span>
              {:else if row.mode === "group"}
                <span class="av grp"><Icon name="group" /></span>
              {:else}
                <span class="av dir tone-{avatarTone ?? 'offline'}">{row.initial}</span>
              {/if}
              <span class="cv-main">
                <span class="cv-top">
                  <span
                    class="cv-name"
                    title={offline ? `${row.label} · ${t("离线")}` : row.label}
                  >{row.label}</span>
                  {#if offline}<span class="sr-only">{t("离线")}</span>{/if}
                </span>
                <span class="cv-bottom">
                  <span class="cv-prev" class:is-draft={row.draft}>{row.sub}</span>
                  {#if localSend}
                    <!-- 与设备页/会话头同一枚协议徽标：LocalSend 会话也是一对一，但没有
                         token/已读那套语义，列表里不能长得和 OrbDrop 会话一模一样。 -->
                    <span class="ls-badge" title="LocalSend">LS</span>
                  {/if}
                  {#if chip}
                    <span class="cv-chip {chip.tone}">
                      <i class="dot {chip.dot} {chip.solid ? 'solid' : ''}" aria-hidden="true"></i>{chip.label}
                    </span>
                  {/if}
                </span>
              </span>
              {#if row.time || row.unread}
                <span class="cv-side">
                  <span class="cv-time num">{row.time}</span>
                  {#if row.unread}
                    <span class="cv-unread num">{row.unread > 99 ? "99+" : row.unread}</span>
                  {/if}
                </span>
              {/if}
            </button>
          {/each}
        </div>
      {:else}
        <div class="card list">
          <EmptyState framed={false} icon="chat" title={t("没有匹配「{query}」的会话", { query: query.trim() })}>
            {#snippet children()}
              <button class="btn btn-secondary btn-sm" type="button" onclick={() => (query = "")}>{t("清除搜索")}</button>
            {/snippet}
          </EmptyState>
        </div>
      {/if}
    </div>
  {:else if !invites.length}
    <!-- 有邀请卡时不画这颗鸡蛋："先在设备页配对或连接一台设备"对着一张已经能点的邀请卡是句废话。 -->
    <EmptyState icon="chat" title={t("还没有会话")} sub={t("点右上「＋」选一台设备开始。")} />
  {/if}
</div>