<script lang="ts">
  import Sheet from "../components/Sheet.svelte";
  import Icon from "$lib/components/Icon.svelte";
  import EmptyState from "$lib/components/EmptyState.svelte";
  import * as api from "$lib/api";
  import * as store from "../store.svelte";
  import * as shares from "$lib/stores/shares.svelte";
  import { openLocalShareEntry } from "../shareTree";
  import { t } from "$lib/i18n.svelte";
  import { isShareScoped, shareAccessSummary } from "$lib/shareAccess";

  /**
   * 本机共享项的操作表：复制下载链接 / 重命名 / 移除。
   *
   * 读写删本身不在这里 —— 那是已连接设备通过 `/dav` 做的事（桌面端 BC 那条路）；
   * 手机这一侧只管理"共享项"这个登记本身，和桌面端 `LocalTab` 的右键菜单同一套语义。
   */
  let { shareId, onClose }: { shareId: string; onClose: () => void } = $props();

  const share = $derived(shares.getShares().find((s) => s.id === shareId));
  const list = $derived(shares.getShares());
  const index = $derived(share ? list.findIndex((s) => s.id === share.id) : -1);
  /** 与桌面端 `ctxShareBroadcastOn` 同一判据：开播、未限定设备、本机有内网地址才给复制链接。 */
  const canCopyLink = $derived(
    !!share && share.broadcastEnabled && !isShareScoped(share) && !!store.getLocalAddr()?.ip,
  );

  /** 共享项本身就是一个文件（例如 APK）：与行上短按同一个落点，交给系统应用打开。 */
  async function open(): Promise<void> {
    const s = share;
    if (!s || s.isDir) return;
    try {
      await openLocalShareEntry(s, "");
      onClose();
    } catch (e) {
      store.failed(t("打开"), e);
    }
  }

  async function copyLink(): Promise<void> {
    const s = share;
    if (!s) return;
    if (!s.broadcastEnabled) {
      store.toast(t("先打开广播开关，其他设备才能下载"));
      return;
    }
    if (isShareScoped(s)) {
      store.toast(t("仅指定设备模式下不可用：下载链接不认设备，会绕过上面的范围。"));
      return;
    }
    try {
      const url = await api.shareDownloadUrl(s.id, "", s.name, s.isDir);
      await api.copyText(url);
      store.toast(
        s.isDir ? t("已复制下载链接（目录将打包为 ZIP）") : t("已复制下载链接"),
        "link",
      );
    } catch (e) {
      store.failed(t("复制下载链接"), e);
    }
  }

  function rename(): void {
    if (!share) return;
    store.openSheet({ kind: "renameShare", shareId: share.id });
  }

  /** 打开共享设置底板：范围 + 每台设备的写回 / 隐藏文件权限。 */
  function openSettings(): void {
    if (!share) return;
    store.openSheet({ kind: "shareSettings", shareId: share.id });
  }

  /** 复制共享项在手机上的绝对路径（桌面端右键「复制共享路径」同义）。 */
  async function copyPath(): Promise<void> {
    const s = share;
    if (!s) return;
    try {
      await api.copyText(s.path);
      store.toast(t("已复制共享路径"), "copy");
    } catch (e) {
      store.failed(t("复制共享路径"), e);
    }
  }

  function openHistory(): void {
    if (!share) return;
    store.openSheet({
      kind: "shareHistory",
      peerId: null,
      shareId: share.id,
      path: "",
      name: share.name,
      isDir: share.isDir,
    });
  }

  function openTrash(): void {
    const s = share;
    if (!s) return;
    store.openSheet({
      kind: "shareTrash",
      shareId: s.id,
      relPath: null,
      name: s.name,
    });
  }

  async function move(delta: number): Promise<void> {
    const s = share;
    if (!s) return;
    const ids = list.map((x) => x.id);
    const from = ids.indexOf(s.id);
    const to = from + delta;
    if (from < 0 || to < 0 || to >= ids.length) return;
    [ids[from], ids[to]] = [ids[to], ids[from]];
    try {
      await shares.reorderShares(ids);
      onClose();
    } catch (e) {
      store.failed(t("移动共享项"), e);
    }
  }

  async function toggleBroadcast(): Promise<void> {
    const s = share;
    if (!s) return;
    const next = !s.broadcastEnabled;
    try {
      await shares.toggleBroadcast(s.id, next);
      store.toast(next ? t("已开启广播") : t("已停止广播该共享项"), next ? "share" : "lock");
      onClose();
    } catch (e) {
      store.failed(t("切换广播"), e);
    }
  }

  async function remove(): Promise<void> {
    const s = share;
    if (!s) return;
    const ok = await store.confirmAction({
      title: t("移除共享项"),
      desc: t("「{name}」将从共享项中移除；手机上的文件不会被删除。", { name: s.name }),
      confirmLabel: t("移除共享项"),
      danger: true,
    });
    if (!ok) return;
    try {
      await shares.removeShare(s.id);
      store.toast(t("已移除共享项"), "trash");
      onClose();
    } catch (e) {
      store.failed(t("移除共享项"), e);
    }
  }
</script>

<Sheet
  title={share?.name ?? t("共享项操作")}
  desc={share?.path ?? ""}
  label={t("共享项操作")}
  onClose={onClose}
>
  {#if !share}
    <EmptyState icon="folder" title={t("共享项已不存在")} />
  {:else}
    {#if !share.isDir}
      <button class="opt" type="button" onclick={() => void open()}>
        <span class="oi"><Icon name="file" /></span>
        <span class="om">
          <span class="on">{t("打开")}</span>
          <span class="od">{t("用系统应用打开这份文件。")}</span>
        </span>
      </button>
    {/if}

    <button class="opt" type="button" onclick={() => void copyPath()}>
      <span class="oi"><Icon name="copy" /></span>
      <span class="om">
        <span class="on">{t("复制共享路径")}</span>
        <span class="od">{t("复制手机上的完整路径。")}</span>
      </span>
    </button>

    {#if canCopyLink}
      <button class="opt" type="button" onclick={() => void copyLink()}>
        <span class="oi"><Icon name="link" /></span>
        <span class="om">
          <span class="on">{t("复制下载链接")}</span>
          <span class="od">
            {#if share.includeHidden}
              {t("注意：免配对下载链接不认设备，也会带出隐藏文件。")}
            {:else}
              {t("同一局域网里的设备用浏览器打开即可下载，不需要配对。")}
            {/if}
          </span>
        </span>
      </button>
    {/if}

    <button class="opt" type="button" onclick={openSettings}>
      <span class="oi"><Icon name="devices" /></span>
      <span class="om">
        <span class="on">{t("共享设置")}</span>
        <span class="od">{shareAccessSummary(share)}</span>
      </span>
    </button>

    <button class="opt" type="button" onclick={rename}>
      <span class="oi"><Icon name="edit" /></span>
      <span class="om">
        <span class="on">{t("重命名")}</span>
        <span class="od">{t("只改共享项显示名，不改手机上的文件名。")}</span>
      </span>
    </button>

    <button class="opt" type="button" onclick={() => void toggleBroadcast()}>
      <span class="oi"><Icon name="share" /></span>
      <span class="om">
        <span class="on">{share.broadcastEnabled ? t("停止广播") : t("开启广播")}</span>
        <span class="od">{share.broadcastEnabled ? t("停止向长连接设备广播这一项。") : t("打开广播后，长连接设备才能看到并下载。")}</span>
      </span>
    </button>

    <button class="opt" type="button" onclick={openHistory}>
      <span class="oi"><Icon name="refresh" /></span>
      <span class="om">
        <span class="on">{t("更新记录…")}</span>
        <span class="od">{t("查看本机与对端对这项共享内容的修改记录。")}</span>
      </span>
    </button>

    <button class="opt" type="button" onclick={openTrash}>
      <span class="oi"><Icon name="trash" /></span>
      <span class="om">
        <span class="on">{t("回收站…")}</span>
        <span class="od">{t("查看被覆盖或删除内容的快照，可恢复或另存。")}</span>
      </span>
    </button>

    {#if list.length > 1}
      {#if index > 0}
        <button class="opt" type="button" onclick={() => void move(-1)}>
          <span class="oi"><Icon name="chev" cls="up" /></span>
          <span class="om">
            <span class="on">{t("上移")}</span>
            <span class="od">{t("在本机共享列表里往前移一位。")}</span>
          </span>
        </button>
      {/if}
      {#if index >= 0 && index < list.length - 1}
        <button class="opt" type="button" onclick={() => void move(1)}>
          <span class="oi"><Icon name="chev" cls="down" /></span>
          <span class="om">
            <span class="on">{t("下移")}</span>
            <span class="od">{t("在本机共享列表里往后移一位。")}</span>
          </span>
        </button>
      {/if}
    {/if}

    <button class="opt danger" type="button" onclick={() => void remove()}>
      <span class="oi"><Icon name="trash" /></span>
      <span class="om">
        <span class="on">{t("移除共享项")}</span>
        <span class="od">{t("只取消共享，不会删除手机上的文件。")}</span>
      </span>
    </button>
  {/if}

  {#snippet foot()}
    <button class="btn btn-secondary" type="button" onclick={onClose}>{t("取消")}</button>
  {/snippet}
</Sheet>