<script lang="ts">
  import { onMount } from "svelte";
  import Icon from "$lib/components/Icon.svelte";
  import StateChip from "../components/StateChip.svelte";
  import * as store from "../store.svelte";
  import * as devices from "$lib/stores/devices.svelte";
  import * as settings from "$lib/stores/settings.svelte";
  import * as chat from "$lib/stores/chat.svelte";
  import { t } from "$lib/i18n.svelte";
  import { setOnline } from "$lib/api";
  import type { PeerDevice } from "$lib/types";

  // 哪些行该列、按什么序，交给 `visibleDevices`（离线且未绑定的不列：它没有任何可做的动作；
  // 在线在前、同级按名字）。后端给的是"发现的先后"，不是给人看的顺序，界面自己不排。
  const rows = $derived(devices.visibleDevices(devices.getDevices()));
  const addr = $derived(store.getLocalAddr());
  // 本机刚发出去、还在等对方点头的连接请求（F-16 同意制）：有它就在页面上停一档可取消的等待态。
  const linkWait = $derived(store.pendingLinkRequest());
  // 还没处理的推送邀请（会话 store 里那些 `pending` 的文件消息，见 `store.pendingInvites`）：
  // 行上那颗待处理角标（F-112）的一半，另一半是未读消息。
  const invites = $derived(store.pendingInvites());

  /** 这台设备发来的、等本机接收/拒绝的推送有几条。 */
  function invitesOf(peerId: string): number {
    return invites.filter((p) => p.peerId === peerId).length;
  }

  /**
   * 角标的悬停 / 读屏文案：未读消息与待接收邀请是两个数，合成一个就说不清是哪一类
   * （与桌面端 `DeviceTab` 那颗角标同一套说法）。
   */
  function pendingLabel(unread: number, pending: number): string {
    return [
      unread ? t("{n} 条未读消息", { n: unread }) : '',
      pending ? t("{n} 条待接收推送", { n: pending }) : '',
    ].filter(Boolean).join(" · ");
  }

  // 本机名字与桌面那份「本机名称」是同一份设置。设备页可能是开机后第一个进的页，
  // 那时还没人拉过设置，缺了就补一次；已经拉到就沿用，不重复请求。
  const name = $derived(settings.getSettings()?.deviceName || t("本机"));
  const localOnline = $derived(devices.isLocalOnline());
  onMount(() => {
    if (!settings.getSettings()) void settings.loadSettings();
  });

  /** 本机在线 / 隐身：与桌面设备页那颗开关同一条命令、同一份 store 镜像。 */
  async function toggleLocalOnline(next: boolean): Promise<void> {
    if (next === localOnline) return;
    const previous = localOnline;
    devices.noteLocalOnline(next);
    try {
      const value = await setOnline(next);
      devices.noteLocalOnline(value);
      store.toast(
        value ? t("本机已上线") : t("本机已离线 · 对端看不到你"),
        value ? "check" : undefined,
      );
    } catch (e) {
      devices.noteLocalOnline(previous);
      store.failed(t("切换在线状态"), e);
    }
  }

  // ── 长按整行 = 设备操作 ────────────────────────────────────────────────────
  //
  // 与桌面端"右键设备行"是同一件事（都落到 `DeviceActionsSheet` 那张表上）：行内因此不再放
  // 「⋯」按钮 —— 省下来的 44px 连同头像的 54px 一起给名字与地址（98 → 197px，见 §21）。
  //
  // **自己计时，不用 `contextmenu`**：行里全是文字，WebView 的长按会先走到系统的文本选择 /
  // 长按弹窗上去（`mobile.css` 里那两条 `user-select` / `-webkit-touch-callout` 就是为挡它）。
  // 指针挪动超过 slop 就当成在滑列表，撤销这一次按压。
  const LONG_PRESS_MS = 500;
  const LONG_PRESS_SLOP = 8;

  /** 正在按压的那一行（画一层浅底）：按住要有反应，否则这条手势没人会发现。 */
  let pressing = $state<string | null>(null);
  let pressTimer: ReturnType<typeof setTimeout> | null = null;
  let pressFrom = { x: 0, y: 0 };
  /** 上一次长按触发操作表的时间：长按后的那次 click 不该再打开会话（两个动作叠在一起）。 */
  let longPressAt = 0;

  function pressStart(e: PointerEvent, peerId: string): void {
    // 行动作那两颗按钮自己的按压不算长按（它们在 `.dacts` 里，各有各的动作）。
    if ((e.target as HTMLElement).closest(".dacts")) return;
    pressFrom = { x: e.clientX, y: e.clientY };
    pressing = peerId;
    pressTimer = setTimeout(() => {
      pressTimer = null;
      pressing = null;
      longPressAt = Date.now();
      store.openSheet({ kind: "deviceActions", peerId });
    }, LONG_PRESS_MS);
  }

  function pressMove(e: PointerEvent): void {
    if (!pressTimer) return;
    if (
      Math.abs(e.clientX - pressFrom.x) > LONG_PRESS_SLOP ||
      Math.abs(e.clientY - pressFrom.y) > LONG_PRESS_SLOP
    ) {
      pressEnd();
    }
  }

  function pressEnd(): void {
    if (pressTimer) {
      clearTimeout(pressTimer);
      pressTimer = null;
    }
    pressing = null;
  }

  /**
   * 短按整行 = 打开与这台设备的会话（桌面端整行点击同一套行为）。
   *
   * 两处让路：长按已经开过设备操作表，紧接着那次松手不该再算一次点行；行内那两颗按钮
   * （配对 / 连接 / 断开 / 发消息）各有各的动作，点它们不顺带开会话。
   */
  function openRow(e: Event, peerId: string): void {
    if (Date.now() - longPressAt < 500) return;
    if ((e.target as HTMLElement).closest(".dacts")) return;
    store.openChat(peerId);
  }

  /** 行是 `role="button"`：键盘上的 Enter / 空格与短按同义。 */
  function rowKey(e: KeyboardEvent, peerId: string): void {
    if (e.key !== "Enter" && e.key !== " ") return;
    if ((e.target as HTMLElement).closest(".dacts")) return;
    e.preventDefault();
    store.openChat(peerId);
  }
</script>

<!-- 行上那颗「发消息」（F-59）：打开与这台设备的会话 —— 消息**长连接优先、HTTP 兜底**，
     两条都够不着就排队等对端上线（见 F-95）；未绑定的对端也收得下（名字是它自报的）。
     离线行不给它（同 F-14 的离线行规则），所以只在那两档渲染。
     **不带图标**（桌面端那颗是"纸飞机 + 发消息"）：一行里挤着两颗按钮时，纸飞机要占掉 23px，
     而设备名只有一行可显示 —— 名字比图标重要（底板里那一项仍旧带图标）。
     次要样式（`.btn-ghost`）：同一行里主按钮只该有一颗（配对 / 连接 / 断开）。 -->
{#snippet messageBtn(d: PeerDevice)}
  <button class="btn btn-ghost btn-sm" type="button" onclick={() => store.openChat(d.id)}>{t("发消息")}</button>
{/snippet}

<div class="body">
  <div class="sec">
    <div class="card list">
      <div class="dcard">
        <span class="dav"><Icon name="phone" /></span>
        <span class="dmain">
          <span class="dname">{name}</span>
          <!-- 没有内网地址 = 本机现在谁也找不到（原型写死了一个地址，这里按真实情况说）。 -->
          <span class="dip num">{addr?.ip ? `${addr.ip}:${addr.port}` : t("离线")}</span>
        </span>
        <!-- 原型这里用的是 mock 才有那档 `.state-chip.connected`；真样式表只留五档，
             本机自己那档取 `live`（实心绿点 = 有实时链路，与原型那颗点同形）。 -->
        <span class="state-chip" class:live={localOnline} class:offline={!localOnline}><i class="dot" class:live={localOnline}></i>{t("本机")}</span>
        <label class="switch local-switch">
          <input
            type="checkbox"
            checked={localOnline}
            aria-label={t("本机在线")}
            onchange={(e: Event) =>
              void toggleLocalOnline((e.currentTarget as HTMLInputElement).checked)}
          />
          <span class="track"></span>
        </label>
      </div>
    </div>
  </div>

  <div class="sec btn-row">
    <button class="btn btn-primary" type="button" onclick={() => store.openSheet({ kind: "pair" })}>
      <Icon name="link" />{t("配对设备")}
    </button>
    <button class="btn btn-secondary" type="button" onclick={() => store.openSheet({ kind: "convo" })}>
      <Icon name="plus" />{t("新建会话")}
    </button>
  </div>

  <!-- 本机发出的连接请求还在等对方点头（F-16 同意制）：停在"等谁同意"那一档，可当场取消 ——
       写法与配对表里的「取消邀请」同款（`.opt` + 一颗次级整宽按钮），不另造一套视觉。
       `link://request_result` / `link://request_closed` 回来时这一档自己会收掉。 -->
  {#if linkWait}
    <div class="sec waitbox">
      <div class="opt">
        <span class="oi"><Icon name="link" /></span>
        <span class="om">
          <span class="on">{t("等待「{name}」同意", { name: linkWait.peerName })}</span>
          <span class="od">{t("连接请求已发出，等它在自己的通知里点「接受」。")}</span>
        </span>
      </div>
      <button class="btn btn-secondary btn-block" type="button" onclick={() => void store.cancelPendingLinkRequest()}>
        <Icon name="x" />{t("取消请求")}
      </button>
    </div>
  {/if}

  <div class="sec">
    <div class="sec-label"><span>{t("已发现设备")}</span><span class="num">{t("{n} 台", { n: rows.length })}</span></div>
    {#if rows.length === 0}
      <div class="card list">
        <div class="empty">
          <Icon name="devices" />
          <p>{t("还没有发现设备")}</p>
          <p class="es">{t("确保两台设备在同一局域网，或手动添加 IP:端口。")}</p>
        </div>
      </div>
    {:else}
      <div class="card list">
        {#each rows as d (d.id)}
          <!-- 长按整行 = 设备操作（桌面端是右键那一套）；短按整行 = 打开与这台设备的会话
               （与桌面端整行点击一致，行内那两颗按钮仍各管各的动作）。`is-pressing` 是按住
               500ms 期间的浅底反馈。

               行是 `role="button"`：短按有了动作，键盘上的 Enter / 空格也走同一条路。
               设备操作那条长按手势没有键盘等价物（已知取舍，见 §21 那条记录）。 -->
          <!-- 行上的待处理角标（F-112）：这台设备还有几件等你处理 —— 未读消息（会话 store
               算好的）＋ 还没接收/拒绝的推送邀请。移动端的设备行**没有头像**（§21 把那一格
               还给了名字与地址），所以角标落在名字那一排、状态胶囊的右边：数字紧挨着
               "这台现在怎么样"，读作"它那边还有几件等你"。两行高度不变。 -->
          {@const unread = chat.unreadForPeer(d.id)}
          {@const pending = invitesOf(d.id)}
          <div
            class="drow"
            role="button"
            tabindex="0"
            class:is-pressing={pressing === d.id}
            data-state={d.transport === "localsend" ? "localsend" : undefined}
            onclick={(e) => openRow(e, d.id)}
            onkeydown={(e) => rowKey(e, d.id)}
            onpointerdown={(e) => pressStart(e, d.id)}
            onpointermove={pressMove}
            onpointerup={pressEnd}
            onpointercancel={pressEnd}
            onpointerleave={pressEnd}
            oncontextmenu={(e) => e.preventDefault()}
          >
            <span class="d-av" aria-hidden="true">{devices.deviceDisplayName(d).charAt(0).toUpperCase()}</span>
            <span class="dmain">
              <!-- 名字与状态胶囊**同排**（胶囊跟着名字走）：胶囊原来自己占一整行，还被 grid 拉成
                   整列宽 —— 列一宽就是一条空壳。同排之后行少一行（无中转的行 92 → 71），
                   胶囊也回到自适应宽度；名字长到装不下时先省略号，胶囊**不**被挤掉。 -->
              <span class="dnrow">
                <!-- 名字走**显示名**（F-101：有备注就是「备注(设备名)」）—— 设备列表是"挑哪一台机器"
                     的地方，只写备注认不出是哪台（桌面端 `deviceDisplayName` 只给这一处用）。
                     名字长了这一行省略号截断，`title` 给全（桌面端同款）。 -->
                <span class="dname" title={devices.deviceDisplayName(d)}>{devices.deviceDisplayName(d)}</span>
                <StateChip state={devices.deviceState(d)} />
                {#if unread + pending > 0}
                  <span
                    class="dn-pending num"
                    role="img"
                    aria-label={t("等你处理 {n} 件：{labels}", { n: unread + pending, labels: pendingLabel(unread, pending) })}
                    title={pendingLabel(unread, pending)}
                  >{unread + pending}</span>
                {/if}
              </span>
              <!-- 第二行 = 这台设备的地址（它自己报的那一个）。
                   以前这一格在"此刻经 X 中转"时改写成中转方，用户提出来不要了 —— 中转是
                   本机的选路细节，不摆在设备行上。 -->
              <span class="dip num">{d.ip}:{d.port}</span>
            </span>
            <span class="dacts">
              <!-- 行内只放"这一刻能做的事"，与桌面端设备行的档位逐条同规（F-59 / F-14）：
                   在线三档 = 一颗主按钮（断开 / 配对 / 连接）+「发消息」；
                   离线未绑定 = 「配对」+「发消息」（消息排着队等它上线，见 F-95）；
                   离线已配对 = 一颗不放（F-14 那颗「解除配对」走长按菜单，与其它设备操作同路）。 -->
              {#if d.transport === "localsend"}
                <!-- LocalSend 设备不配对、没有长连接：行内只留"打开会话发消息"（文字在会话输入框，
                     图片/文件走会话里的「＋」）。按钮与其它行同一颗（次要样式、不带边框）。 -->
                {@render messageBtn(d)}
              {:else if d.online}
                {#if d.connected}
                  <button class="btn btn-secondary btn-sm" type="button" onclick={() => void store.toggleConnection(d.id, true)}>{t("断开")}</button>
                {:else if !d.paired || devices.needsRepair(d)}
                  <!-- 按的是哪一行就配哪一台：把 peerId 带进配对表，表里不再列全部候选。 -->
                  <button class="btn btn-primary btn-sm" type="button" onclick={() => store.openSheet({ kind: "pair", peerId: d.id })}>{t("配对")}</button>
                {:else}
                  <button class="btn btn-primary btn-sm" type="button" onclick={() => void store.toggleConnection(d.id, false)}>{t("连接")}</button>
                {/if}
                {@render messageBtn(d)}
              {:else if !d.paired}
                <button class="btn btn-primary btn-sm" type="button" onclick={() => store.openSheet({ kind: "pair", peerId: d.id })}>{t("配对")}</button>
                {@render messageBtn(d)}
              {/if}
            </span>
          </div>
        {/each}
      </div>
    {/if}
  </div>

  <div class="sec">
    <button class="btn btn-secondary btn-block" type="button" onclick={() => store.openSheet({ kind: "addDevice" })}>
      <Icon name="plus" />{t("手动添加设备")}
    </button>
  </div>
</div>