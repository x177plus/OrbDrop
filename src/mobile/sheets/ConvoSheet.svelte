<script lang="ts">
  import * as api from "$lib/api";
  import * as chat from "$lib/stores/chat.svelte";
  import { deviceInteractionChip, deviceShortName, getDevices } from "$lib/stores/devices.svelte";
  import Icon from "$lib/components/Icon.svelte";
  import EmptyState from "$lib/components/EmptyState.svelte";
  import Hint from "$lib/components/Hint.svelte";
  import Sheet from "../components/Sheet.svelte";
  import * as store from "../store.svelte";
  import { t } from "$lib/i18n.svelte";
  import { handleNameTipClick } from "../nameTip.svelte";
  import { onEnterSubmit } from "$lib/keyboard";
  import { untrack } from "svelte";

  let { onClose, seed = [] }: { onClose: () => void; seed?: string[] } = $props();

  // **不按配对过滤**（桌面端的收件人框同样列全部设备）：未配对的对端也收得下消息 —— 一对一走
  // "长连接优先、HTTP 兜底"（对方名字是它自报的），群聊的名册里本来就只存 `{id, 名字}`。
  // 以前这里只列已配对的，于是"设备页没有发消息入口 + 新建会话里看不见这台"叠在一起，
  // 未配对的设备在移动端一条会话也开不出来。
  // LocalSend 设备不进收件人候选：它只有一对一的文件会话，不能进群发/群聊。
  const candidates = $derived(getDevices().filter((d) => d.transport !== 'localsend'));

  // 「再加几台」从一对一会话进来时预选当前这台；设备已经不在了就不算数。
  // 只取开表那一刻的种子，之后勾选变化归用户，不再跟着 prop 走。
  let picked = $state<string[]>(untrack(() => [...new Set(seed)].filter((id) => candidates.some((d) => d.id === id))));
  // 原型两张卡初始都不勾、但语义回落到"群聊"，于是按钮写「进入群聊」而高亮的却是空 —— 这里预选群聊，
  // 让卡片、按钮、预览三处说同一件事。
  let mode = $state<"broadcast" | "group">("group");
  let name = $state("");
  let busy = $state(false);

  const many = $derived(picked.length > 1);
  const sheetTitle = $derived(
    many ? (mode === "broadcast" ? t("新建群发") : t("新建群聊")) : t("新建会话"),
  );
  /** 标题预览里那串设备名（原型 `ids.map(devName).join('、')`）——**短名**（F-101：有备注就是备注本身）。 */
  const pickedNames = $derived(candidates.filter((d) => picked.includes(d.id)).map((d) => deviceShortName(d)));
  const preview = $derived(
    mode === "broadcast"
      ? t("群发 · {name}", { name: name.trim() || t("未命名群发") })
      : t("群聊 · {name}", { name: name.trim() || pickedNames.join(t("、")) || t("各设备名称") }),
  );
  const actionLabel = $derived(many ? (mode === "broadcast" ? t("进入群发") : t("进入群聊")) : t("进入会话"));

  function toggle(id: string, on: boolean): void {
    picked = on ? [...picked, id] : picked.filter((x) => x !== id);
  }

  function toggleAll(): void {
    picked = picked.length === candidates.length ? [] : candidates.map((d) => d.id);
  }

  /**
   * 建会话：一对一是后端已有的那条记录；多台按模式各走一条真命令（原型只在内存里造了个 thread）。
   * 名字留空时不写 —— 群聊由后端按成员名兜底，群发保留"未命名群发"那份默认。
   */
  async function enter(): Promise<void> {
    const ids = picked;
    if (!ids.length || busy) return;
    const nm = name.trim();
    busy = true;
    try {
      if (ids.length === 1) {
        const id = ids[0];
        onClose();
        store.openChat(id);
        return;
      }
      if (mode === "broadcast") {
        const { id } = await api.chatBatchEnsure(ids);
        if (nm) await api.chatBatchRename(id, nm);
        await chat.refresh();
        onClose();
        store.navigateChat(`bc:${id}`);
      } else {
        const { id } = await api.groupCreate(ids, nm);
        await chat.refresh();
        onClose();
        store.navigateChat(`grp:${id}`);
      }
    } catch (e) {
      // 失败就把底板留着：名单还在，用户可以改完再试。
      store.failed(t("新建会话"), e);
    } finally {
      busy = false;
    }
  }
</script>

{#snippet sheetDesc()}
  {t("勾选一台设备时为单独会话；勾选两台以上才启用模式。")}
  <Hint>
    <b>{t("单向群发")}</b>
    {t("只显示你发出的消息；每台设备各自收到一条单独的一对一消息 —— 互相看不到，对方的回复也不会回到这里（各自回到它和你的会话里）。每台设备要分别点一次同意（已配对且长连接在线，或已配对且开着「自动接收」的除外）。")}
    <br /><br />
    <b>{t("共享群聊")}</b>
    {t("群里任意一台设备发送的消息，所有参与者都能看到（同一条消息流）。收到邀请的人点「加入」才算这个群的一员；退群只影响自己（本机退出时这份记录也一并删掉，其他成员不受影响）。")}
  </Hint>
{/snippet}

<Sheet
  title={sheetTitle}
  desc={sheetDesc}
  onClose={onClose}
  tall
  bodyClass="convo-body"
>
  <!-- 模式改为单行分段控件独占整行：说明收进副标题末尾「?」，把高度留给设备列表。 -->
  <div class="mode-row">
    <div class="mode-seg" data-off={many ? "0" : "1"} role="radiogroup" aria-label={t("消息模式")}>
      <label class="mode-opt" data-mode="broadcast" class:is-checked={many && mode === "broadcast"}>
        <input
          type="radio"
          name="convoMode"
          value="broadcast"
          checked={many && mode === "broadcast"}
          disabled={!many}
          onchange={() => (mode = "broadcast")}
        />
        <span class="mo-ic"><Icon name="bc" /></span>
        <span class="mo-name">{t("群发")}</span>
      </label>
      <label class="mode-opt" data-mode="group" class:is-checked={many && mode === "group"}>
        <input
          type="radio"
          name="convoMode"
          value="group"
          checked={many && mode === "group"}
          disabled={!many}
          onchange={() => (mode = "group")}
        />
        <span class="mo-ic"><Icon name="group" /></span>
        <span class="mo-name">{t("群聊")}</span>
      </label>
    </div>
  </div>

  <!-- 名称行固定占位：少于两台时禁用并说明原因，选设备台数变化时布局不跳。 -->
  <div class="field compact">
    <label for="convoName">{many ? (mode === "broadcast" ? t("群发名称") : t("群聊名称")) : t("会话名称")}</label>
    <input
      class="input"
      id="convoName"
      maxlength="16"
      placeholder={many
        ? (mode === "broadcast" ? t("例如：发布通知") : t("留空则显示设备名称"))
        : t("选择两台以上后可命名")}
      bind:value={name}
      disabled={!many}
      autocomplete="off"
      enterkeyhint="done"
      onkeydown={(e) => onEnterSubmit(e, () => void enter(), many && !busy)}
    />
    <p class="field-hint" title={many ? preview : undefined}>
      {#if many}
        {t("会话标题显示为「{title}」", { title: preview })}
      {:else}
        {t("单独会话直接使用设备名称")}
      {/if}
    </p>
  </div>

  <!-- 与桌面 `.recip-tools` 同一行：左侧「全选 / 取消全选」小按钮，右侧已选台数。 -->
  <div class="sec-label flush convo-pick-tools">
    <button
      class="btn btn-ghost btn-sm"
      type="button"
      disabled={!candidates.length}
      onclick={toggleAll}
    >{t("全选 / 取消全选")}</button>
    <span class="num">{t("已选 {n} 台", { n: picked.length })}</span>
  </div>
  {#if candidates.length === 0}
    <div class="card list">
      <EmptyState
        framed={false}
        icon="devices"
        title={t("还没有设备")}
        sub={t("还没有设备：先到「设备」页添加，或等局域网里的设备出现。")}
      />
    </div>
  {:else}
    <div class="stack pick-list">
      {#each candidates as d (d.id)}
        {@const chip = deviceInteractionChip(d)}
        <label class="pick" class:is-checked={picked.includes(d.id)} class:is-offline={!d.online}>
          <input
            type="checkbox"
            checked={picked.includes(d.id)}
            onchange={(e: Event) => toggle(d.id, (e.currentTarget as HTMLInputElement).checked)}
          />
          <span class="pav tone-{chip?.tone ?? 'offline'}">{chat.peerInitial(d.id)}</span>
          <span class="fmain">
            <!-- svelte-ignore a11y_click_events_have_key_events -->
            <!-- svelte-ignore a11y_no_static_element_interactions -->
            <span class="fname2" title={deviceShortName(d)} onclick={(e) => handleNameTipClick(e, deviceShortName(d))}>{deviceShortName(d)}</span>
            <span class="fmeta num">{d.ip}:{d.port}</span>
          </span>
          {#if chip}
            <span class="state-chip {chip.tone}" title={chip.label}>
              <i class="dot {chip.dot} {chip.solid ? 'solid' : ''}" aria-hidden="true"></i>{chip.label}
            </span>
          {/if}
        </label>
      {/each}
    </div>
  {/if}

  {#snippet foot()}
    <button class="btn btn-secondary" type="button" onclick={onClose}>{t("取消")}</button>
    <button class="btn btn-primary" type="button" disabled={picked.length === 0 || busy} onclick={() => void enter()}>
      {actionLabel}
    </button>
  {/snippet}
</Sheet>