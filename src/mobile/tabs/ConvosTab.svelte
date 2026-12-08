<script lang="ts">
  import * as chat from "$lib/stores/chat.svelte";
  import * as devices from "$lib/stores/devices.svelte";
  import Icon from "$lib/components/Icon.svelte";
  import { t } from "$lib/i18n.svelte";
  import * as store from "../store.svelte";

  // 列表的行、未读数、最近一条的摘要与时刻都在会话 store 里算好了（原型那套 `summary` /
  // `convoLastTime` / `dotState` 是 mock 自己算的，这里一律不再重算一遍）。
  const rows = $derived(chat.convoRows());
  const invites = $derived(chat.pendingGroups());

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
      <div class="sec-label"><span>{t("最近会话")}</span><span class="num">{rows.length}</span></div>
      <div class="stack card list convo-list">
        {#each rows as row (row.key)}
          <button
            class="convo"
            class:bc={row.mode === "broadcast"}
            type="button"
            onclick={() => store.navigateChat(row.key)}
          >
            {#if row.mode === "broadcast"}
              <span class="av bc"><Icon name="bc" /></span>
            {:else if row.mode === "group"}
              <span class="av grp"><Icon name="group" /></span>
            {:else}
              <span class="av dir">{row.initial}</span>
            {/if}
            <span class="cv-main">
              <span class="cv-top">
                <span class="cv-name">{row.label}</span>
                {#if row.mode === "broadcast"}
                  <span class="cv-mode bc"><Icon name="bc" />{t("群发")}</span>
                {:else if row.mode === "group"}
                  <span class="cv-mode grp"><Icon name="group" />{t("群聊")}</span>
                {:else if devices.deviceById(row.key.slice(4))?.transport === "localsend"}
                  <!-- 与设备页/会话头同一枚协议徽标：LocalSend 会话也是一对一，但没有
                       token/已读那套语义，列表里不能长得和 OrbDrop 会话一模一样。 -->
                  <span class="cv-mode ls" title="LocalSend">LS</span>
                {/if}
                <span class="cv-dot {row.dot} {row.trusted ? 'solid' : 'hollow'}"></span>
                <span class="cv-time num">{row.time}</span>
              </span>
              <span class="cv-prev">{row.sub}</span>
            </span>
            {#if row.unread}
              <span class="cv-unread num">{row.unread}</span>
            {/if}
          </button>
        {/each}
      </div>
    </div>
  {:else if !invites.length}
    <!-- 有邀请卡时不画这颗鸡蛋："先在设备页配对或连接一台设备"对着一张已经能点的邀请卡是句废话。 -->
    <div class="empty">
      <Icon name="chat" />
      <p>{t("还没有会话")}</p>
      <!-- 只列**有过消息**的会话（见 `chat.convoRows`）：所以这里不能再说"先去配对" ——
           配对了也不会自己冒出一行，得先开一条会话或等对方先说话。 -->
      <p class="es">{t("点右上「＋」选一台设备开始。")}</p>
    </div>
  {/if}
</div>