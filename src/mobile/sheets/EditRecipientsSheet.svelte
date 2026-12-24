<script lang="ts">
  import * as api from "$lib/api";
  import * as chat from "$lib/stores/chat.svelte";
  import { deviceInteractionChip, deviceShortName, getDevices } from "$lib/stores/devices.svelte";
  import EmptyState from "$lib/components/EmptyState.svelte";
  import Icon from "$lib/components/Icon.svelte";
  import Sheet from "../components/Sheet.svelte";
  import * as store from "../store.svelte";
  import { t } from "$lib/i18n.svelte";
  import { onEnterSubmit } from "$lib/keyboard";
  import { handleNameTipClick } from "../nameTip.svelte";

  let { convoKey, onClose }: { convoKey: string; onClose: () => void } = $props();

  // 模式从键的前缀判（`bc:` / `grp:`，键的形状由会话 store 定）；名单 id 优先取会话视图里那份，
  // 视图不在时退回键上那半截 —— 两者本来就是同一个 id 的两种写法。
  const mode = $derived(convoKey.startsWith("grp:") ? "group" : "broadcast");
  const thread = $derived.by(() => {
    const th = chat.activeThread();
    return th && th.key === convoKey ? th : null;
  });
  const listId = $derived(thread?.id ?? convoKey.slice(convoKey.indexOf(":") + 1));
  /**
   * 名字要原样带回：`group_edit` / `chat_batch_rename` 都会整份替掉名册与名字。
   * 直接读群记录，与当前开着哪条会话无关（桌面端收件人框同一份初值）。
   */
  function initialName(): string {
    const th = chat.activeThread();
    if (th && th.key === convoKey) return th.name;
    if (convoKey.startsWith("grp:")) return chat.groupOf(convoKey.slice(4))?.name ?? "";
    return "";
  }

  // **不按配对过滤**（与新建会话那张表、桌面端的收件人框同一条规则）：群聊名册里只存
  // `{id, 名字}`，成员本来就不需要配对（见 `group.rs` 的 D6=b）；群发也只是逐台各发一条
  // 一对一的普通消息，未配对的对端同样收得下（长连接优先、HTTP 兜底）。
  // 只列已配对的会让名册里那台未配对的成员在表上**看不见**——标记还留在 `picked` 里，
  // 用户既看不到也改不掉它。
  // LocalSend 设备不进群发/群聊名册（它只有一对一的文件会话）。
  const candidates = $derived(getDevices().filter((d) => d.transport !== 'localsend'));

  // 勾选是**开表那一刻**拍下来的快照，不是跟着视图走的派生值：会话里随时可能来新消息，
  // 视图一重算就把用户刚改的勾选冲掉。保存时再回头看视图要最新的 id 与名字。
  // 只剔除 LocalSend（不在设备表里的旧成员照旧保留，否则一保存就把名册里那台删了）。
  let picked = $state<string[]>(
    initialPicked().filter((id) => getDevices().find((d) => d.id === id)?.transport !== 'localsend'),
  );
  let name = $state(initialName());
  let busy = $state(false);
  const pickedNames = $derived(candidates.filter((d) => picked.includes(d.id)).map((d) => deviceShortName(d)));
  const namePreview = $derived(
    mode === "broadcast"
      ? t("群发 · {name}", { name: name.trim() || t("未命名群发") })
      : t("群聊 · {name}", { name: name.trim() || pickedNames.join(t("、")) || t("各设备名称") }),
  );

  function initialPicked(): string[] {
    const th = chat.activeThread();
    if (th && th.key === convoKey) return [...th.participants];
    // 会话视图不在（键失效、或这条会话刚好被切走）时至少把群的名册读回来：群记录是独立的，
    // 不依赖哪条会话正开着。群发没有这样的旁路（名单只出现在会话视图里）—— 那种情况选择留空，
    // 保存会被"至少两台"挡下，不会把名单写坏。
    if (convoKey.startsWith("grp:")) return (chat.groupOf(convoKey.slice(4))?.members ?? []).map((m) => m.id);
    return [];
  }

  function toggle(id: string, on: boolean): void {
    picked = on ? [...picked, id] : picked.filter((x) => x !== id);
  }

  async function save(): Promise<void> {
    const ids = picked;
    if (busy) return;
    if (ids.length < 2) {
      store.toast(t("至少保留两台设备"));
      return;
    }
    busy = true;
    try {
      if (mode === "group") {
        await api.groupEdit(listId, ids, name.trim());
      } else {
        await api.chatBatchEnsure(ids, listId);
        await api.chatBatchRename(listId, name.trim());
      }
      await chat.refresh();
      onClose();
      store.toast(t("已更新参与设备"), "check");
    } catch (e) {
      store.toast(t("更新参与设备失败：{error}", { error: e instanceof Error ? e.message : String(e) }));
    } finally {
      busy = false;
    }
  }
</script>

<Sheet
  title={mode === "group" ? t("编辑群聊") : t("编辑群发")}
  desc={t("至少保留两台设备。")}
  label={t("编辑收件人")}
  onClose={onClose}
>
  <!-- 与桌面编辑会话框同一份内容：模式只读 + 名称输入 + 参与者。 -->
  <div class="mode-row">
    <div class="mode-seg" data-off="0" data-locked="1" role="radiogroup" aria-label={t("消息模式")}>
      <label class="mode-opt" data-mode="broadcast" class:is-checked={mode === "broadcast"}>
        <input type="radio" name="editMode" value="broadcast" checked={mode === "broadcast"} disabled />
        <span class="mo-ic"><Icon name="bc" /></span>
        <span class="mo-name">{t("群发")}</span>
      </label>
      <label class="mode-opt" data-mode="group" class:is-checked={mode === "group"}>
        <input type="radio" name="editMode" value="group" checked={mode === "group"} disabled />
        <span class="mo-ic"><Icon name="group" /></span>
        <span class="mo-name">{t("群聊")}</span>
      </label>
    </div>
  </div>
  <p class="mode-note">{t("模式不可更改（改了历史就成了两半），移除到只剩一台时会退回单独会话。")}</p>

  <div class="field compact">
    <label for="editConvoName">{mode === "broadcast" ? t("群发名称") : t("群聊名称")}</label>
    <input
      class="input"
      id="editConvoName"
      maxlength="16"
      placeholder={mode === "broadcast" ? t("例如：发布通知") : t("留空则显示设备名称")}
      bind:value={name}
      disabled={busy}
      autocomplete="off"
      enterkeyhint="done"
      onkeydown={(e) => onEnterSubmit(e, () => void save(), !busy)}
    />
    <p class="field-hint" title={namePreview}>{t("会话标题显示为「{title}」", { title: namePreview })}</p>
  </div>

  <!-- 底板里这行不留自己的下边距（`.sheet-body` 的 gap 已经排了），走 `.flush` 这一档。 -->
  <div class="sec-label flush">
    <span>{t("参与设备")}</span><span class="num">{t("已选 {n} 台", { n: picked.length })}</span>
  </div>
  {#if candidates.length === 0}
    <div class="card list">
      <EmptyState
        framed={false}
        icon="devices"
        title={t("还没有设备")}
        sub={t("名册里的设备都不在本机设备表里了。")}
      />
    </div>
  {:else}
    <div class="stack">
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
            <span class="fmeta num">{d.ip}</span>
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
    <button class="btn btn-primary" type="button" disabled={busy} onclick={() => void save()}>
      {mode === "broadcast" ? t("进入群发") : t("进入群聊")}
    </button>
  {/snippet}
</Sheet>