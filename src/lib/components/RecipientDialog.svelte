<script lang="ts">
  import * as chat from '$lib/stores/chat.svelte';
  import ModalDialog from '$lib/components/ModalDialog.svelte';
  import { getDevices, deviceInteractionChip, deviceShortName, peerShortName } from '$lib/stores/devices.svelte';
  import Hint from '$lib/components/Hint.svelte';
  import { t } from '$lib/i18n.svelte';
  import { onEnterSubmit } from '$lib/keyboard';
  import type { ConvoMode, PeerDevice } from '$lib/types';

  /**
   * 会话创建 / 编辑框（原型 `#recipDialog`）：**先选模式，再选设备，最后命名**。
   *
   * 只在这一层选人，选完把 `(设备, 模式, 名字)` 交回发起方（`stores/chat` 里那份请求的
   * `onConfirm`）——「新建会话」「添加」「编辑群发」「编辑群聊」共用同一个框，几条路各写一套
   * 的话，标题、说明、按钮文案迟早分叉（原型也正是拿这一个框按模式与台数改写自己）。
   *
   * 编辑已有会话时 `lock` 有值：**模式只读**（换了模式，历史就成了两半），标题变成「编辑…」。
   * 组件由 App 在 `recipientReq` 非空时挂载，所以种子只在挂载那一刻读一次就够。
   *
   * **两张模式卡各自只写名字**：规则（单向 / 共享）收进名字旁边那颗「?」
   * —— 展开在卡片里的话，两张卡就把整个框撑满了（见 `Hint`）。
   *
   * **框高封顶在面板里**（`main.css` 的 `.recip-overlay` / `.recip-dialog`）：内容再多也只让
   * 设备列表自己滚，整只框不会把 overlay 顶出一根滚动条、也不会把底下那颗按钮推到看得见的地方
   * 之外（多台时这个框本来就贴着面板高）。
   */
  const req = chat.getRecipientReq();
  // LocalSend 设备不进会话收件人候选：它只有一对一的文件会话，不能进群发/群聊名册。
  const devices = $derived(getDevices().filter((d) => d.transport !== 'localsend'));

  // 种子只在挂载那一刻读一次（组件由 App 在 `recipientReq` 非空时挂载）：设备已经不在
  // 列表里的那些不算数（原型同款过滤）；LocalSend 同样排除在外。
  let selected = $state<string[]>((req?.seed ?? []).filter((id) => devices.some((d) => d.id === id)));
  let picked = $state<ConvoMode>(req?.lock ?? 'group');
  let name = $state(req?.name ?? '');

  /** 编辑已有会话 = 模式锁死。 */
  const locked = $derived(req?.lock ?? null);
  const mode = $derived<ConvoMode>(locked ?? (selected.length > 1 ? picked : 'direct'));
  const multi = $derived(selected.length > 1 || !!locked);
  const isBc = $derived((locked ?? mode) === 'broadcast');

  /** 标题 / 按钮文案由"模式 + 台数"决定（原型 `syncRecipDialog`）；模式各自的规则在卡片那颗「?」里。 */
  const title = $derived(locked
    ? (isBc ? t('编辑群发') : t('编辑群聊'))
    : multi
      ? (isBc ? t('新建群发') : t('新建群聊'))
      : t('新建会话'));

  const confirmLabel = $derived(multi ? (isBc ? t('进入群发') : t('进入群聊')) : t('进入会话'));

  /** 名字回落到什么：群发是「未命名群发」，群聊是参与者名字（与 `stores/chat` 的标题同一套）。 */
  const namePreview = $derived(
    isBc
      ? t('群发 · {name}', { name: name.trim() || t('未命名群发') })
      : t('群聊 · {name}', {
        name: name.trim() || selected.map((id) => peerShortName(id)).join(t('、')) || t('各设备名称'),
      }),
  );

  function toggle(id: string, on: boolean) {
    if (on) {
      if (!selected.includes(id)) selected = [...selected, id];
    } else {
      selected = selected.filter((x) => x !== id);
    }
  }

  function toggleAll() {
    selected = selected.length === devices.length ? [] : devices.map((d) => d.id);
  }

  function confirm() {
    if (!selected.length) return;
    const done = req?.onConfirm;
    chat.closeRecipients();
    done?.([...selected], mode, name.trim());
  }
</script>

<ModalDialog
  id="recipDialog"
  overlayClass="recip-overlay"
  dialogClass="recip-dialog"
  labelledBy="recipDialogTitle"
  initialFocus={locked ? '#convoName' : '.recip-row input'}
  onClose={() => chat.closeRecipients()}
>
    <h3 id="recipDialogTitle">{title}</h3>
    <p class="d-desc">
      {t('勾选一台设备时为单独会话；勾选两台以上才启用模式。')}
      <Hint>
        <b>{t('单向群发')}</b>
        {t('只显示你发出的消息；每台设备各自收到一条单独的一对一消息 —— 互相看不到，对方的回复也不会回到这里（各自回到它和你的会话里）。每台设备要分别点一次同意（已配对且长连接在线，或已配对且开着「自动接收」的除外）。')}
        <br /><br />
        <b>{t('共享群聊')}</b>
        {t('群里任意一台设备发送的消息，所有参与者都能看到（同一条消息流）。收到邀请的人点「加入」才算这个群的一员；退群只影响自己（本机退出时这份记录也一并删掉，其他成员不受影响）。')}
      </Hint>
    </p>

    <!-- 消息模式：单行分段控件独占整行，选够两台才启用；编辑已有会话时只读。
         两条规则的说明收在副标题末尾那颗「?」里，不再占模式栏的位置。 -->
    <div class="mode-row">
      <div class="mode-seg" data-off={multi ? '0' : '1'} data-locked={locked ? '1' : '0'} role="radiogroup" aria-label={t('消息模式')}>
        <label class="mode-opt" data-mode="broadcast">
          <input
            type="radio"
            name="convoMode"
            value="broadcast"
            checked={multi && picked === 'broadcast'}
            disabled={!!locked || !multi}
            onchange={() => (picked = 'broadcast')}
          />
          <span class="mo-ic" aria-hidden="true">
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M18.5 5.5 6.5 9.5H5a1.5 1.5 0 0 0-1.5 1.5v2A1.5 1.5 0 0 0 5 14.5h1.5l12 4V5.5Z" /><path d="M8 14.8V18a1.6 1.6 0 0 0 1.6 1.6h1.2" /></svg>
          </span>
          <span class="mo-name">{t('群发')}</span>
        </label>
        <label class="mode-opt" data-mode="group">
          <input
            type="radio"
            name="convoMode"
            value="group"
            checked={multi && picked === 'group'}
            disabled={!!locked || !multi}
            onchange={() => (picked = 'group')}
          />
          <span class="mo-ic" aria-hidden="true">
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M16 19v-1a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v1" /><circle cx="9" cy="7" r="3" /><path d="M22 19v-1a4 4 0 0 0-3-3.87" /><path d="M16 4.13a4 4 0 0 1 0 7.75" /></svg>
          </span>
          <span class="mo-name">{t('群聊')}</span>
        </label>
      </div>
    </div>
    {#if locked}
      <p class="mode-note">{t('模式不可更改（改了历史就成了两半），移除到只剩一台时会退回单独会话。')}</p>
    {/if}

    <!-- 名称行固定占位：少于两台时禁用并说明原因，布局不随台数变化。 -->
    <div class="field recip-field">
      <label for="convoName">{multi ? (isBc ? t('群发名称') : t('群聊名称')) : t('会话名称')}</label>
      <input
        id="convoName"
        class="input"
        bind:value={name}
        maxlength="16"
        placeholder={multi
          ? (isBc ? t('例如：发布通知') : t('留空则显示设备名称'))
          : t('选择两台以上后可命名')}
        autocomplete="off"
        disabled={!multi}
        onkeydown={(e) => onEnterSubmit(e, confirm, selected.length > 0)}
      />
      <p class="field-hint" title={multi ? namePreview : undefined}>
        {#if multi}
          {t('会话标题显示为「{title}」', { title: namePreview })}
        {:else}
          {t('单独会话直接使用设备名称')}
        {/if}
      </p>
    </div>

    <div class="recip-tools">
      <button class="btn btn-ghost btn-sm" type="button" onclick={toggleAll}>{t('全选 / 取消全选')}</button>
      <span class="recip-count">{t('已选 {n} 台', { n: selected.length })}</span>
    </div>
    <div class="recip-list" role="group" aria-label={t('局域网设备')}>
      {#each devices as d (d.id)}
        <!-- 在线/离线只置灰头像与名字；胶囊只写本机与这台设备的交互状态，与设备页/会话列表同一套。 -->
        {@const chip = deviceInteractionChip(d)}
        <label class="recip-row" class:is-offline={!d.online}>
          <input type="checkbox" checked={selected.includes(d.id)} onchange={(e) => toggle(d.id, e.currentTarget.checked)} />
          <span class="d-avatar tone-{chip?.tone ?? 'offline'}">{(deviceShortName(d).trim().charAt(0) || '?').toUpperCase()}</span>
          <span class="rr-main">
            <span class="rr-name" title={deviceShortName(d)}>{deviceShortName(d)}</span>
            <span class="rr-ip num">{d.ip}:{d.port}</span>
          </span>
          {#if chip}
            <span class="state-chip {chip.tone}" title={chip.label}>
              <span class="dot {chip.dot} {chip.solid ? 'solid' : ''}" aria-hidden="true"></span>{chip.label}
            </span>
          {/if}
        </label>
      {:else}
        <p class="field-hint">{t('还没有设备：先到「设备」页添加，或等局域网里的设备出现。')}</p>
      {/each}
    </div>
    <div class="d-acts">
      <button class="btn btn-secondary" type="button" onclick={() => chat.closeRecipients()}>{t('取消')}</button>
      <button class="btn btn-primary" type="button" disabled={selected.length === 0} onclick={confirm}>{confirmLabel}</button>
    </div>
</ModalDialog>