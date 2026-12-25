<script lang="ts">
  import * as chat from "$lib/stores/chat.svelte";
  import type { ChatItem } from "$lib/stores/chat.svelte";
  import { convoAvatarTone, convoStatusChip, isLocalSendConvo, isOfflineConvo } from "$lib/convoStatus";
  import Icon from "$lib/components/Icon.svelte";
  import SectionSearchButton from "$lib/components/SectionSearchButton.svelte";
  import SectionSearchRow from "$lib/components/SectionSearchRow.svelte";
  import ChatSearchPanel from "$lib/components/ChatSearchPanel.svelte";
  import EmptyState from "$lib/components/EmptyState.svelte";
  import GroupInviteCard from "$lib/components/GroupInviteCard.svelte";
  import ClipboardSyncButton from "$lib/components/ClipboardSyncButton.svelte";
  import { t } from "$lib/i18n.svelte";
  import { LIST_PAGE_SIZE } from "$lib/listPage";
  import { createSectionSearch } from "$lib/sectionSearch.svelte";
  import * as store from "../store.svelte";
  import { isNameTruncated, showNameTip } from "../nameTip.svelte";
  import { createLongPress } from "../longPress";

  // 列表的行、未读数、最近一条的摘要与时刻都在会话 store 里算好了（原型那套 `summary` /
  // `convoLastTime` / `dotState` 是 mock 自己算的，这里一律不再重算一遍）。
  const rows = $derived(chat.convoRows());
  const invites = $derived(chat.pendingGroups());
  let limit = $state(LIST_PAGE_SIZE);
  const shownRows = $derived(rows.slice(0, limit));
  const remainingRows = $derived(Math.max(0, rows.length - limit));

  // 行内全局搜索：与桌面端/设备页/文件页共用 `createSectionSearch` + `SectionSearchRow`；
  // 结果区嵌入 `ChatSearchPanel`（隐藏自带搜索栏），不再打开 `chatSearch` 底板。
  let panel: ReturnType<typeof ChatSearchPanel> | null = $state(null);
  const search = createSectionSearch({
    count: () => rows.length,
    min: 1,
    onEnter: () => panel?.submitFirst(),
  });
  const searching = $derived(search.query.trim() !== "");

  /** Ctrl+K / Ctrl+F 由 MobileApp 协调：展开并聚焦行内搜索行。 */
  export function openSearch(): Promise<void> {
    return search.openSearch();
  }

  function pickGlobalResult(item: ChatItem, key: string): void {
    search.reset();
    if (chat.activeThread()?.key !== key) store.navigateChat(key);
    chat.requestChatJump(key, item.id);
  }

  function openGlobalConvo(key: string): void {
    search.reset();
    if (chat.activeThread()?.key !== key) store.navigateChat(key);
  }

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

  // ── 长按会话行 = 会话操作（与桌面端右键 / 聊天页右上角「…」同一张表）──
  let pressingKey = $state<string | null>(null);
  /** 这一次按住的会话：长按回调触发时用它开对应的操作表。 */
  let pressedKey: string | null = null;

  const convoPress = createLongPress(() => {
    pressingKey = null;
    const key = pressedKey;
    if (key) store.openSheet({ kind: "chatActions", key });
  });

  function startConvoPress(e: PointerEvent, key: string): void {
    if (e.button !== 0) return;
    pressingKey = key;
    pressedKey = key;
    convoPress.start(e);
  }

  function endConvoPress(): void {
    pressingKey = null;
    convoPress.end();
  }

  /** 名称被截断时，点名称只展示完整名称；没截断时照旧让整行打开会话。 */
  function openConvo(e: MouseEvent, key: string, label: string): void {
    if (convoPress.consumed()) return;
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

<div class="body" class:is-convo-search={searching}>
  {#if invites.length && !searching}
    <div class="sec">
      <div class="sec-label"><span>{t("群邀请")}</span><span class="num">{t("{n} 个", { n: invites.length })}</span></div>
      <div class="invite-list">
        {#each invites as invite (invite.id)}
          <GroupInviteCard
            {invite}
            onDismiss={() => void dismiss(invite.id)}
            onJoin={() => void join(invite.id)}
          />
        {/each}
      </div>
    </div>
  {/if}

  {#if rows.length}
    <div class="sec">
      <div class="sec-label">
        <span class="sec-title">
          <span>{t("最近会话")}</span>
          <SectionSearchButton
            {search}
            label={t("搜索会话或聊天记录")}
            controls="mobileConvoSearchRow"
            mobile
            keyshortcuts="Control+F Control+K"
          />
        </span>
        <span class="num">{t("{n} 个会话", { n: rows.length })}</span>
        <SectionSearchRow
          {search}
          id="mobileConvoSearchRow"
          placeholder={t("搜索会话或聊天记录")}
          label={t("搜索会话或聊天记录")}
          mobile
        />
      </div>
      {#if search.open}
        <div class="convo-search-results" id="mobileConvoSearchResults" hidden={!searching}>
          <ChatSearchPanel
            convoKey={null}
            bind:query={search.query}
            bind:this={panel}
            onPick={pickGlobalResult}
            onOpenConvo={openGlobalConvo}
            embedded
          />
        </div>
      {/if}
      {#if !searching}
      <div class="stack card list convo-list">
        {#each shownRows as row (row.key)}
          {@const chip = convoStatusChip(row)}
          {@const localSend = isLocalSendConvo(row)}
          {@const offline = isOfflineConvo(row)}
          {@const avatarTone = convoAvatarTone(row)}
          <div
            class="convo"
            class:bc={row.mode === "broadcast"}
            class:is-offline={offline}
            class:is-pressing={pressingKey === row.key}
            role="button"
            tabindex="0"
            onpointerdown={(e) => startConvoPress(e, row.key)}
            onpointermove={(e) => convoPress.move(e)}
            onpointerup={endConvoPress}
            onpointercancel={endConvoPress}
            onpointerleave={endConvoPress}
            oncontextmenu={(e) => e.preventDefault()}
            onclick={(e) => openConvo(e, row.key, row.label)}
            onkeydown={(e) => {
              if (e.target !== e.currentTarget) return;
              if (e.key !== "Enter" && e.key !== " ") return;
              e.preventDefault();
              e.stopPropagation();
              store.navigateChat(row.key);
            }}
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
                {#if row.mode === "direct"}
                  <ClipboardSyncButton
                    peerId={row.key.slice(4)}
                    mobile
                    onToast={(msg) => store.toast(msg)}
                  />
                {/if}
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
          </div>
        {/each}
        {#if remainingRows > 0}
          <div class="list-more">
            <button class="btn btn-ghost btn-sm tree-more-btn" type="button" onclick={() => (limit = Math.min(rows.length, limit + LIST_PAGE_SIZE))}>
              {t("显示更多（还有 {n} 项）", { n: remainingRows })}
            </button>
          </div>
        {/if}
      </div>
      {/if}
    </div>
  {:else if !invites.length}
    <!-- 有邀请卡时不画这颗鸡蛋："先在设备页配对或连接一台设备"对着一张已经能点的邀请卡是句废话。 -->
    <EmptyState icon="chat" title={t("还没有会话")} sub={t("点右上「＋」选一台设备开始。")} />
  {/if}
</div>