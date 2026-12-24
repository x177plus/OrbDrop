<script lang="ts">
  import Sheet from "../components/Sheet.svelte";
  import Icon from "$lib/components/Icon.svelte";
  import * as store from "../store.svelte";
  import { formatFileSize, shareWriteAllowed } from "$lib/types";
  import { t } from "$lib/i18n.svelte";

  // 长按对端共享项树里的一项（不是共享项根时才有删除）：下载 / 上传 / 删除。
  // 根共享项没有删除项（那是对方的整项共享，不是这一层里的一个条目）。
  let {
    peerId,
    shareId,
    path,
    name,
    isDir,
    size,
    writeAllowed,
    onClose,
  }: {
    peerId: string;
    shareId: string;
    path: string;
    name: string;
    isDir: boolean;
    size: number;
    writeAllowed: boolean;
    onClose: () => void;
  } = $props();

  const share = $derived(store.browseSharesOf().find((s) => s.id === shareId));
  const shareName = $derived(share?.name ?? "");
  const writable = $derived(share ? shareWriteAllowed(share) : writeAllowed);
  const meta = $derived(isDir ? t("文件夹") : formatFileSize(size));

  /** 每个动作先抄下跨 await/换底板要用的值：确认框会换掉这张表，组件随即卸载。 */
  function snapshot() {
    return { peerId, shareId, path, label: name, dir: isDir, bytes: size, shareName, close: onClose };
  }

  async function download(): Promise<void> {
    const s = snapshot();
    s.close();
    await store.activateBrowseEntry(s.shareId, s.path, s.label, s.dir ? undefined : s.bytes);
  }

  function upload(kind: "file" | "folder"): void {
    const s = snapshot();
    s.close();
    void store.pickAndUploadToBrowse(s.peerId, s.shareId, s.shareName, s.path, kind);
  }

  function openHistory(): void {
    const s = snapshot();
    store.openSheet({
      kind: "shareHistory",
      peerId: s.peerId,
      shareId: s.shareId,
      path: s.path,
      name: s.label,
      isDir: s.dir,
    });
  }

  async function remove(): Promise<void> {
    const s = snapshot();
    const ok = await store.confirmAction({
      title: s.dir ? t("删除对端文件夹") : t("删除对端文件"),
      desc: s.dir
        ? t("将从对方设备的共享目录中删除文件夹「{name}」及其全部内容，无法恢复。", { name: s.label })
        : t("将从对方设备的共享目录中删除「{name}」，无法恢复。", { name: s.label }),
      confirmLabel: t("删除"),
      danger: true,
    });
    if (!ok) return;
    s.close();
    try {
      await store.deleteBrowseEntry(s.peerId, s.shareId, s.path);
      store.toast(t("已删除「{name}」", { name: s.label }), "trash");
    } catch (e) {
      store.failed(t("删除"), e);
    }
  }
</script>

<Sheet title={name} desc={meta} label={t("对端文件操作")} onClose={onClose}>
  {#if !isDir}
    <button class="opt" type="button" onclick={() => void download()}>
      <span class="oi"><Icon name="download" /></span>
      <span class="om">
        <span class="on">{t("下载到本机")}</span>
        <span class="od">{t("保存到本机；已经下载过时打开那一份。")}</span>
      </span>
    </button>
  {/if}

  {#if isDir && writable}
    <button class="opt" type="button" onclick={() => upload("file")}>
      <span class="oi"><Icon name="file" /></span>
      <span class="om">
        <span class="on">{t("上传文件到此文件夹…")}</span>
        <span class="od">{t("从手机选择文件，写入对方的这个目录。")}</span>
      </span>
    </button>
    <button class="opt" type="button" onclick={() => upload("folder")}>
      <span class="oi"><Icon name="folder" /></span>
      <span class="om">
        <span class="on">{t("上传文件夹到此文件夹…")}</span>
        <span class="od">{t("从手机选择文件夹，整棵写入对方的这个目录。")}</span>
      </span>
    </button>
  {/if}

  {#if !writable}
    <p class="field-hint path-hint">
      {t("对方已关闭这个共享项的写回，只能浏览和下载。")}
    </p>
  {/if}

  <button class="opt" type="button" onclick={openHistory}>
    <span class="oi"><Icon name="refresh" /></span>
    <span class="om">
      <span class="on">{t("更新记录…")}</span>
      <span class="od">{t("查看这一项的修改记录。")}</span>
    </span>
  </button>

  {#if writable && path}
    <button class="opt danger" type="button" onclick={() => void remove()}>
      <span class="oi"><Icon name="trash" /></span>
      <span class="om">
        <span class="on">{isDir ? t("删除对端文件夹") : t("删除对端文件")}</span>
        <span class="od">{t("从对方设备的共享目录中删除这一项，无法恢复。")}</span>
      </span>
    </button>
  {/if}

  {#snippet foot()}
    <button class="btn btn-secondary" type="button" onclick={onClose}>{t("取消")}</button>
  {/snippet}
</Sheet>
