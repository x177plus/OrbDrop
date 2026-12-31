<script lang="ts">
  import type { Sheet } from "./store.svelte";
  import PairSheet from "./sheets/PairSheet.svelte";
  import PairInviteSheet from "./sheets/PairInviteSheet.svelte";
  import LinkRequestSheet from "./sheets/LinkRequestSheet.svelte";
  import ClipboardSyncRequestSheet from "./sheets/ClipboardSyncRequestSheet.svelte";
  import ClipboardSyncSheet from "./sheets/ClipboardSyncSheet.svelte";
  import AddDeviceSheet from "./sheets/AddDeviceSheet.svelte";
  import DeviceActionsSheet from "./sheets/DeviceActionsSheet.svelte";
  import RemarkDeviceSheet from "./sheets/RemarkDeviceSheet.svelte";
  import FileActionsSheet from "./sheets/FileActionsSheet.svelte";
  import ChatActionsSheet from "./sheets/ChatActionsSheet.svelte";
  import ChatSearchSheet from "./sheets/ChatSearchSheet.svelte";
  import AppPickerSheet from "./sheets/AppPickerSheet.svelte";
  import BrowsePeerSheet from "./sheets/BrowsePeerSheet.svelte";
  import ConvoSheet from "./sheets/ConvoSheet.svelte";
  import EditRecipientsSheet from "./sheets/EditRecipientsSheet.svelte";
  import KeepAliveSheet from "./sheets/KeepAliveSheet.svelte";
  import BlockedDevicesSheet from "./sheets/BlockedDevicesSheet.svelte";
  import UpdateSheet from "./sheets/UpdateSheet.svelte";
  import SharePathSheet from "./sheets/SharePathSheet.svelte";
  import ShareActionsSheet from "./sheets/ShareActionsSheet.svelte";
  import ShareSettingsSheet from "./sheets/ShareSettingsSheet.svelte";
  import DeviceShareSettingsSheet from "./sheets/DeviceShareSettingsSheet.svelte";
  import ShareEntryActionsSheet from "./sheets/ShareEntryActionsSheet.svelte";
  import ShareHistorySheet from "./sheets/ShareHistorySheet.svelte";
  import ShareTrashSheet from "./sheets/ShareTrashSheet.svelte";
  import BrowseEntryActionsSheet from "./sheets/BrowseEntryActionsSheet.svelte";
  import RenameShareSheet from "./sheets/RenameShareSheet.svelte";
  import LocalAddressSheet from "./sheets/LocalAddressSheet.svelte";
  import ShareTargetSheet from "./sheets/ShareTargetSheet.svelte";
  import ConfirmSheet from "./sheets/ConfirmSheet.svelte";

  // 底板宿主：把 store 里那个槽位翻成具体的 sheet。
  // 这里是唯一"哪张 sheet 对应哪个组件"的地方 —— 各 tab 只 `openSheet({ kind: ... })`。
  let { sheet, onClose }: { sheet: Sheet; onClose: () => void } = $props();
</script>

{#if sheet.kind === "pair"}
  <PairSheet peerId={sheet.peerId} {onClose} />
{:else if sheet.kind === "pairInvite"}
  <PairInviteSheet {onClose} />
{:else if sheet.kind === "linkRequest"}
  <LinkRequestSheet {onClose} />
{:else if sheet.kind === "clipboardSyncRequest"}
  <ClipboardSyncRequestSheet {onClose} />
{:else if sheet.kind === "clipboardSync"}
  <ClipboardSyncSheet {onClose} />
{:else if sheet.kind === "addDevice"}
  <AddDeviceSheet {onClose} />
{:else if sheet.kind === "deviceActions"}
  <DeviceActionsSheet peerId={sheet.peerId} {onClose} />
{:else if sheet.kind === "deviceShareSettings"}
  <DeviceShareSettingsSheet peerId={sheet.peerId} {onClose} />
{:else if sheet.kind === "remarkDevice"}
  <RemarkDeviceSheet peerId={sheet.peerId} {onClose} />
{:else if sheet.kind === "fileActions"}
  <FileActionsSheet entry={sheet.entry} {onClose} />
{:else if sheet.kind === "chatActions"}
  <ChatActionsSheet convoKey={sheet.key} {onClose} />
{:else if sheet.kind === "chatSearch"}
  <ChatSearchSheet convoKey={sheet.key} {onClose} />
{:else if sheet.kind === "appPicker"}
  <AppPickerSheet {onClose} />
{:else if sheet.kind === "browsePeer"}
  <BrowsePeerSheet {onClose} />
{:else if sheet.kind === "convo"}
  <ConvoSheet {onClose} seed={sheet.seed} />
{:else if sheet.kind === "editRecipients"}
  <EditRecipientsSheet convoKey={sheet.key} {onClose} />
{:else if sheet.kind === "keepAlive"}
  <KeepAliveSheet {onClose} />
{:else if sheet.kind === "blockedDevices"}
  <BlockedDevicesSheet {onClose} />
{:else if sheet.kind === "update"}
  <UpdateSheet {onClose} />
{:else if sheet.kind === "sharePath"}
  <SharePathSheet {onClose} />
 {:else if sheet.kind === "shareActions"}
  <ShareActionsSheet shareId={sheet.shareId} {onClose} />
 {:else if sheet.kind === "shareSettings"}
  <ShareSettingsSheet shareId={sheet.shareId} {onClose} />
 {:else if sheet.kind === "shareHistory"}
  <ShareHistorySheet
    peerId={sheet.peerId}
    shareId={sheet.shareId}
    path={sheet.path}
    name={sheet.name}
    isDir={sheet.isDir}
    {onClose}
  />
 {:else if sheet.kind === "shareTrash"}
  <ShareTrashSheet
    shareId={sheet.shareId}
    relPath={sheet.relPath}
    name={sheet.name}
    {onClose}
  />
 {:else if sheet.kind === "localAddresses"}
  <LocalAddressSheet {onClose} />
 {:else if sheet.kind === "shareEntryActions"}
  <ShareEntryActionsSheet
    shareId={sheet.shareId}
    path={sheet.path}
    name={sheet.name}
    isDir={sheet.isDir}
    size={sheet.size}
    {onClose}
  />
{:else if sheet.kind === "browseEntryActions"}
  <BrowseEntryActionsSheet
    peerId={sheet.peerId}
    shareId={sheet.shareId}
    path={sheet.path}
    name={sheet.name}
    isDir={sheet.isDir}
    size={sheet.size}
    writeAllowed={sheet.writeAllowed}
    {onClose}
  />
 {:else if sheet.kind === "renameShare"}
  <RenameShareSheet shareId={sheet.shareId} {onClose} />
{:else if sheet.kind === "shareTarget"}
  <ShareTargetSheet files={sheet.files} {onClose} />
{:else if sheet.kind === "confirm"}
  <ConfirmSheet prompt={sheet.prompt} {onClose} />
{/if}