<script lang="ts">
  import FileIcon from "$lib/components/FileIcon.svelte";

  let {
    name,
    isDir = false,
    path = "",
    version = "",
  }: {
    name: string;
    isDir?: boolean;
    /** 本机路径：是图片就给图标位画方形缩略图（收件行传）。 */
    path?: string;
    /** 内容版本（大小 / 修改时间）：变了才重读缩略图。 */
    version?: string | number;
  } = $props();
</script>

<span class="ftile material"><FileIcon {name} {isDir} {path} {version} size="calc(21 * var(--u))" /></span>
