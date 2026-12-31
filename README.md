<div align="center">

<img src="./src-tauri/icons/icon.png" width="120" height="120" alt="OrbDrop">

<h1>OrbDrop</h1>

<p><b>LAN file relay</b> — drag into the orb and it is visible, send and it lands</p>

<p>
  <a href="./LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0--or--later-blue.svg" alt="License"></a>
  <a href="https://app.177.plus/OrbDrop/"><img src="https://img.shields.io/badge/website-app.177.plus%2FOrbDrop-156FD3.svg" alt="Website"></a>
  <a href="https://github.com/x177plus/OrbDrop/releases/latest"><img src="https://img.shields.io/github/v/release/x177plus/OrbDrop?sort=semver&color=green" alt="Release"></a>
  <img src="https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux%20%7C%20Android-0078d4.svg" alt="Platform">
  <img src="https://img.shields.io/badge/Tauri-2-24C8DB.svg?logo=tauri&logoColor=white" alt="Tauri">
  <img src="https://img.shields.io/badge/SvelteKit-2-FF3E00.svg?logo=svelte&logoColor=white" alt="SvelteKit">
</p>

<p><b>English</b> | <a href="./README.zh-CN.md">简体中文</a></p>

</div>

## What it is

OrbDrop is a LAN file tool whose whole UI is an always-on-top floating orb. The desktop app and in-app UI display **OrbDrop**; on Simplified Chinese Android devices the launcher app name is **OrbDrop 遨桌** (Chinese name 遨桌). Two devices that know each other get **two independent file paths**:

- **Drag-to-share (zero copy)** — drop a folder or file onto the orb and it is registered in place, visible by default to every paired peer with a live link. In Share settings you can narrow it to selected devices and set write-back and hidden-file access per device (hidden files are off by default). Peers browse your real disk, download, compare in Beyond Compare and edit/create/delete — writes land back on the source files. Nothing is copied, the data never leaves the machine that owns it, and a recipient who goes offline loses access.
- **Conversation file messages (real transfer)** — pick files and folders in a conversation and send them; there is no separate “push” entry. Paired devices with a live link receive without asking; paired devices that are not currently linked follow the “Auto-receive from paired devices” switch (off by default, so you tap Receive); anyone else gets a consent bubble. This is the path that actually writes files to the other side's disk.
- **Upload into a share (real write)** — right-click a folder in a peer's shared tree (or drop local files onto it) to write them into that folder on the peer's real disk. When that share is broadcasting, this device is in its scope with write-back enabled, and the two devices have a live link, the files are written immediately with same-name files overwritten — no accept prompt; this is the same authority as the WebDAV surface Beyond Compare uses. The transfer reuses the file-message resumable block engine.
- **Update history** — right-click a shared file or folder and ask the **sharing device** who changed it and when. The history is stored only on the device that owns the share (only it knows the writers: local edits, WebDAV/Beyond Compare writes and OrbDrop write-backs); other devices fetch it over their long-lived link. A file shows a local/peer summary plus a timeline; a folder lists the files that changed with each file's latest entry.
- **Delete shared files/folders** — right-click a file or folder in either a local or peer shared tree and choose “Delete file / Delete folder” (red, in the first menu group): the confirmation really removes that item from the share — files directly, folders recursively (the dialog says “and everything inside it”); share roots are not offered. Local deletions hit the disk directly; peer deletions go through the sharing device's token-authenticated `DELETE /entry`. Both sides' **Update history** records a `deleted` entry with who deleted it and when.
- **Share recycle bin (snapshots)** — a local-only safety net on the sharing device (`share-trash/` in its data directory; never uploaded, synced or visible to peers). Before WebDAV `PUT` overwrite, `DELETE`, `MOVE`/`COPY` overwriting a target, `/push/upload` overwriting an existing file, or share-tree deletion (local and peer `DELETE /entry`), the old content is snapshotted (one entry = one file or a whole directory tree). Open it from a local share's context menu (“Recycle bin…”) or inside the tree (“Version history…”), or from Settings → Share recycle bin (toggle, capacity, max entries, retention days, usage, view all / clear all). Entries can be restored to their original location (with overwrite confirmation and a fresh snapshot of the current target) or saved elsewhere; restores append a `restored` history entry. Defaults: on, 1024 MB on desktop / 256 MB on Android, 200 entries, 7 days; oldest entries are evicted first, an entry larger than the limit skips snapshotting without blocking the operation, and unexpected I/O errors block the delete/overwrite.
- **Open files directly** — double-click a file in either a local or peer shared tree to open it with the system default app (right-click has the same “Open”; peer files also have “Open containing folder”, which opens the folder of the local working copy; “Download to local” stays in the peer context menu); double-click a folder to expand it. If that row is already downloading, double-click pauses/resumes instead. Windows creates an on-demand placeholder (bytes are fetched only when the app reads them); macOS, Linux and Android keep a stable local working copy. Every remote item maps to the **same local path for its lifetime**: saves are written back automatically once the size/mtime has been stable for about 2 s, and peer changes refresh that same path in place (the file is updated in place — Windows updates the same CFAPI placeholder, macOS/Linux/Android write into the same file — so editors see a modification, not a delete/recreate) when you have no local edits (an editor that already has the file open may need to reload). If both sides changed, the app reports a conflict and never overwrites silently; “Force write back” uses the local copy. Requires the peer to be paired and linked. A single-file share root is writable too (the file itself is atomically replaced).

LAN only: no NAT traversal, no relay servers, no cloud, no accounts.

![OrbDrop on desktop and Android: local shares, a peer's shared tree and conversations in one LAN workspace](./docs/images/ui-overview.en.png)

## Download

Pick your platform, then take the file in the “Download this” column; `<version>` is the release
version (for example `0.4.7`). Release pages:
[GitHub latest](https://github.com/x177plus/OrbDrop/releases/latest) ·
[Website](https://app.177.plus/OrbDrop/). (Gitee keeps only a transition `update.json` for
clients ≤0.4.7; installation packages are published on GitHub.)

| Platform | Download this | Notes |
| --- | --- | --- |
| Windows desktop (x86_64) | `OrbDrop_<version>_windows_x64.exe` | Single portable exe, no installer |
| macOS 11+ (universal) | `OrbDrop_<version>_macos_universal.dmg` | **Use this for first install**; unsigned builds need one right-click → **Open** |
| Linux (x86_64) | `OrbDrop_<version>_linux_x86_64.AppImage` | Single-file AppImage with in-app update; requires WebKitGTK 4.1 (Ubuntu 22.04+). Also available as `.deb` |
| Android (arm64) | `OrbDrop_<version>_android_arm64.apk` | Most phones; smaller and lighter |
| Android (universal) | `OrbDrop_<version>_android_universal.apk` | Older devices/emulators; pick this if unsure |

`OrbDrop_<version>_macos_universal.app.zip`, `OrbDrop_<version>_linux_x86_64.AppImage` and `update.json`
are for **in-app auto-update** — you do not need to download them by hand; the app fetches them when an
update is available. The Windows build is a single portable exe (no installer). The macOS build is a
universal `.app` (Apple Silicon + Intel); self-update requires the app to live in a writable location
(normally `/Applications`). The Linux build targets x86_64 AppImage (self-update) and `.deb` (manual
upgrade); X11/XWayland is recommended. See [`docs/macos.md`](./docs/macos.md) and
[`docs/linux.md`](./docs/linux.md) for platform notes and usage details.

If an APK refuses to install, pick by device: almost every phone is arm64
(`OrbDrop_<version>_android_arm64.apk`, smaller and lighter); if unsure, use the universal build.

### Update manifest and verification

The manifest URL is a compile-time constant in the client (0.4.8+), which probes two fixed locations:

- GitHub: the `update.json` release asset — `https://github.com/x177plus/OrbDrop/releases/latest/download/update.json`
- gh-proxy: the same GitHub URL through the `gh-proxy.com` proxy — `https://gh-proxy.com/https://github.com/x177plus/OrbDrop/releases/latest/download/update.json`

Each artifact carries two mirrors: the GitHub direct URL first, then its gh-proxy proxy URL. The Gitee-hosted
transition manifest (for clients ≤0.4.7 only) reverses that order. Gitee keeps only a transition `update.json`
(`releases/download/latest/update.json` and the `raw/master/update.json` fallback); installation packages are
no longer uploaded to Gitee.

Every artifact URL inside the manifest is pinned to a tag (`releases/download/vX.Y.Z/...`), so an old client
never fetches the wrong build after a new release. Each artifact carries `size` and `sha256` (desktop builds
additionally carry a Tauri update signature in `sig`), so a download can be checked by hand:
`sha256sum OrbDrop_<version>_windows_x64.exe` or `shasum -a 256 OrbDrop_<version>_macos_universal.app.zip`.

## Highlights

### 1. Floating orb: drag in, drag out

- Always-on-top, frameless, in one of two shapes — a round orb or a rounded-rect card with per-device pages. It snaps to a screen edge (only a sliver stays visible and slides back on hover), highlights while you drag files over it, and the tray icon flashes with a red dot while something needs you. A second launch raises the running instance instead of starting a second copy. A **global shortcut** (``Alt + ` `` by default; ``Control + Option + ` `` on macOS) expands or collapses the panel from anywhere; when collapsed with something waiting, the first press lands on it exactly like a tray click (unread conversation, group invite, or notification bubbles), and the next press collapses. It can be changed or disabled in Settings.
- Drop a folder onto the orb → it becomes a share (idempotent, deduped by path), visible by default to every paired peer currently holding a long-lived connection. Each share has its own broadcast switch, and a recursive watcher pushes change notifications so the remote tree refreshes itself. Click the “Shared with …” chip on the row (or right-click → **Share settings…**) to switch to **selected devices only** and set **Writable** and **Hidden files** per device (hidden files are off by default). These settings can be changed while broadcasting is off and apply the next time broadcasting is turned on.
- Right-click a share whose broadcast switch is on → **Copy download link** gives a `http://<LAN-IP>:<port>/s/<id>/<file-name>` URL for any device on the LAN, no pairing or token needed. The browser starts downloading immediately, and the last URL segment carries the real file name (folders get `<name>.zip`) so even downloaders that ignore `Content-Disposition` name it correctly. Files stream as-is; folders are zipped **on the fly** (the folder name is kept as the ZIP root, no temp file). The main listener still rejects LAN plaintext for every other path; this public share-link path is the single exception, and the URL itself is the capability. The link is only available in “all devices” mode: turning the switch off, narrowing to selected devices, or removing the share makes the URL return 404 immediately; if hidden files are enabled for all devices, the link exposes them too (the settings dialog warns about this).
- Drag any file or folder **out of the tree and into Explorer / Finder / your Linux file manager — or into any other application**. On Windows, remote items become a Windows Cloud Files placeholder locally (measured **0.22 ms and 0 bytes of disk** per item) and the bytes are pulled from the peer only when the target process actually reads them; macOS and Linux have no public equivalent, so remote items are staged to the mirror directory before the drag starts (see [`docs/macos.md`](./docs/macos.md) and [`docs/linux.md`](./docs/linux.md)). Applications that only accept real paths (WeChat and friends) receive one on all platforms. On Windows there is no pre-download and nothing to wait for at drag start; on macOS and Linux only the staging wait applies.
- Drop files onto an open conversation overlay and they are sent to that conversation immediately.

### 2. Beyond Compare, straight from the tree

- Right-click a local or remote share → open it in Beyond Compare (Windows; `bcomp` on macOS is wired up but unverified).
- OrbDrop provisions Beyond Compare's own `BCProfiles.xml` itself: a WebDAV profile with base URL pointing at a **loopback proxy**, username `OrbDrop`, password = that device's token, encrypted exactly the way BC encrypts it (AES-256-GCM inside the `BCmp|1|` envelope). No manual profile setup, no password prompt to fill in.
- Beyond Compare talks to `http://127.0.0.1:<port>/proxy/<device-id>/`; OrbDrop forwards that to the peer's `/dav/` endpoint over TLS with fingerprint pinning, so BC never has to trust a certificate and never touches the network directly.
- Everything BC saves — `PUT`, `DELETE`, `MKCOL`, `MOVE`, `COPY` — is written back to the **sender's source file in real time**. There is no staging directory and no temporary copy.
- Profiles are pre-written at startup and after each pairing (Beyond Compare only picks up a `BCProfiles.xml` that existed when it started), and pruned when a pairing is removed — only entries carrying our username are ever touched.

### 3. Conversations, broadcast and group chat

Messaging is built in, and it is the single entry point for file transfer rather than an add-on.

![Conversations are the workspace: a chat with a group invite, jump to first unread and file messages; the conversation list on Android](./docs/images/ui-convo.en.png)

- **Three kinds of conversation**: 1:1, one-way broadcast lists (each recipient sees a normal private chat, members never see each other) and shared group chats.
- **Sending files lives in the conversation.** The “+” beside the input opens a send menu: images go into the composer as drafts, while files and folders are sent immediately as file messages. On desktop, files *and* folders are still selected in the same in-app dialog and selections accumulate across directories, with a cart to review or drop items. One manifest is built once and sent to every recipient: each target gets its own invite, consent, progress and cancel, and a single summary card reports per-device status. One unreachable device does not affect the others.
- **Offline peers queue messages** and flush them in order as soon as the device comes back. Read receipts, unread and pending badges on device rows, and a notification when a message arrives. **A conversation stays in the list for as long as it holds messages** — unpaired and offline included: the record is user data, not a property of the current link.
- **Group chats are peer-to-peer about the facts that matter**: a shared roster with last-writer-wins convergence (any member may rename the group or add/remove people), members do not need to be paired, receivers pull the messages they missed, and members relay each other's group messages for up to 3 hops so a group keeps working across subnets.
- **Paste an image into the composer** (`Ctrl+V` on desktop, the keyboard clipboard on Android) and the text/image segments are sent in the order you typed them; file messages can be opened right from the conversation.
- **Unread that lands where you left off.** Opening a conversation with unread lands at the bottom and marks it read, keeping the unread divider; a **Jump to first unread** button at the top of the chat expands earlier history if needed and scrolls there. The timeline is windowed (up to 240 messages) and keeps its scroll anchor, while search and quote jumps can expand older windows.
- **Conversation actions and group invites.** Right-click a conversation on desktop, long-press on Android, or use the chat header menu for Find in chat, remark, pair/re-pair, view this device's files, edit recipients, clear history, and leave group / delete broadcast. Pending group invites share one card in the conversation list and chat detail (group name, inviter, member count, waiting messages, Join / Decline). Clearing a group's history also clears its file records from search and the timeline, without touching other conversations or files on disk.
- **Export a conversation.** Export one conversation (1:1, broadcast or group) to JSON or self-contained HTML — from the desktop conversation menu or chat menu (system save dialog) and the Android action sheet (system save channel). The export includes all locally kept messages and file-transfer metadata, marks local attachments as available or missing, does not embed image/file bytes, never alters the original record, and is not a full backup/restore.

### 4. Works when the Wi-Fi isolates clients, and across subnets

- **AP isolation** (same subnet, devices visible via mDNS, unicast blocked): when a direct dial fails, OrbDrop asks a reachable device that advertises relay (**on by default** since first launch — turn it off in Settings; a config written before this switch existed also reads as on) for an endpoint. The relay copies bytes blindly — end-to-end TLS is untouched, so it cannot read anything — single hop, at most 8 concurrent relays. Device rows show “via X” while the relay is in use.
- **Relay memory**: once a target is really reached through a relay, OrbDrop remembers *“that segment is reached through this segment”* in the address book. The memory persists across restarts, generalizes to the rest of the target segment (one decision covers that entire subnet), fails over to another relay in the pool when the anchor goes offline, and is propagated back to the relayed side over the same link. Direct connections always win, and the relay is dropped the moment they recover.
- **Cross-subnet discovery**: mDNS cannot cross a router, so paired devices exchange their **entire** mDNS view over unicast every 5 seconds. Add and pair **one anchor** per subnet and everything the anchor can see appears — multi-NIC hosts report what each interface sees. Discovery itself stays single-hop; group messages have their own member-to-member relay.
- **Manual add** (IP, or `IP:port`; a blank port scans 3890–3899), multi-NIC address reporting with subnet-aware dialing, and a read-only counter of how many bytes you have relayed for others.
- **Discovery fallback & first-connection help**: when mDNS is unavailable on a network, OrbDrop also answers same-subnet UDP broadcast probes (port 53318) so peers still appear; failed pairing or first connections show the same checklist on desktop and Android (same subnet, AP isolation/relay, firewall, manual `IP:port`).

### 5. Search: one inline field for chats, devices and files

![Inline search on desktop and Android: conversations, messages and files in place, without reflowing the list below](./docs/images/ui-search.en.png)

- **One interaction everywhere.** A search icon sits right beside each section title. Click it and the title row becomes a 32 px search field in place — no animation, no reflow of the list below, and the content keeps its position. Esc clears first, then closes; clicking outside with an empty field closes it. Desktop and Android share the same component.
- **Chats and messages.** Search every conversation kept on this device: session names, message text, file names, senders, quoted text and original device names, with literal, full-pinyin and initials matching. Results are grouped into Conversations / Messages / Files, with a “File transfers only” filter, hit explanations and 60-item paging. Choosing a result jumps to the conversation, scrolls to the message and highlights it; opening a result in the current conversation keeps the unread starting point. `Ctrl+K` (`⌘K`) opens global chat search from anywhere; `Ctrl+F` (`⌘F`) searches the current page — current chat → Find in chat, devices/files → that page's filter, Settings or a list without a search icon → global chat search. Windows disables WebView2's built-in browser shortcuts (native find bar, print, reload, zoom, devtools) while keeping copy/paste/select-all/undo.
- **Devices.** With four or more devices, the icon appears beside “Discovered devices”. Filter in place by name, remark or `IP:port`; the count shows matches, and clearing or Esc restores the full list.
- **Files, recursively.** Inbox, local shares and peer shares all search every nested folder, not just the visible top level. Results are flattened with the name and relative path; folders and files match alike; clearing restores the original tree and its expanded state. Long searches are cancellable, capped, and say so when only part of a tree was covered.
- **Per-conversation find.** “Find chat history” from a conversation menu or the chat header opens a scoped search (desktop dialog, Android sheet) with the same pinyin matching and file-transfer filter.

![Recursive search across all three file tabs — inbox, local shares and peer shares — on desktop and Android](./docs/images/ui-files-search.en.png)

## Everything else

![Devices: online state, live links, share counts and in-place search — desktop and Android](./docs/images/ui-devices.en.png)

**Windows Firewall (N-06)**: on first run OrbDrop checks whether the current program path already has an inbound allow rule (rules created by Windows' own firewall prompt count too). If not, expanding the panel shows a one-time prompt: Allow access asks for UAC elevation once and adds a program-path rule (no port binding, Private/Domain networks); Later remembers the path so it won't ask again, and Settings always shows the state with an add button. Existing rules stay completely silent.

| Area | Behaviour |
|---|---|
| Trust model | Pairing is the trust boundary: paired devices receive file messages without asking, anyone unpaired gets a consent bubble that stays until handled. Pair with a 6-digit code (2-minute TTL, rate limited) or with a no-code invite the peer accepts from a notification. |
| Long-lived connection | Opt-in and consent-based: clicking Connect sends a request and the peer accepts before the WebSocket is dialed. “Disconnect” drops the link and pauses locally — the pause survives restarts and rejects every peer dial-in, including a peer's “Connect” (a `/link/request` must be accepted locally first). |
| Invisible mode | Go offline to deregister mDNS, drop every long-lived connection and answer all inbound requests with 503. Pairing, tokens and shares are untouched; going back online restores everything by itself. |
| Transport security | A self-signed identity generated once, plus peer certificate fingerprint pinning (TOFU — the fingerprint is remembered, not the hostname). Plaintext exists only on loopback, plus the explicitly allowed public share-link path (`GET/HEAD /s/<id>[/<file-name>]`, where the URL itself is the capability); every other LAN path still requires TLS. Tokens and fingerprints share one credentials file in the app data directory; “wipe all credentials” also removes the Beyond Compare profiles. |
| Transfer engine | Block-level resume keyed by file identity (a failed send resumes instead of restarting, and a receiver keeps receiving on its own even after it restarts), per-block SHA-256 verification, `<name>.orbdrop-part` followed by an atomic rename, configurable concurrency (1–8) and block size (1–32 MB). Measured on loopback TLS with a hot cache: 3,000 × 4 KB files in 1.72 s, a single 128 MB file at 101 MB/s. |
| Devices | Per-device remarks stored **only locally** (never sent to the peer), inline search from four devices by name, remark or IP:port, pending badges, unpair at any time — the peer does not need to be online. |
| Blocked devices | Right-click (desktop) or the action sheet (Android) → Block device: unpairs locally, revokes this device's token, drops the live link, removes the row and cancels pending pairing/connection/file invites. The deny list is persistent and independent of credentials (wiping credentials does not clear it) and also keeps the old token hash and certificate fingerprint: later announcements are ignored and requests carrying the old token or certificate are answered as offline (503). Settings → “Blocked devices · N” lists them and unblocks individually; the other side has to pair again. |
| Share permissions | Share settings choose All devices or Selected devices (offline devices can be preselected) and set Writable and Hidden files per device. Hidden items stay out of the remote tree, file/stat, public link, WebDAV, history, upload and ZIP surfaces unless explicitly allowed; a non-writable device can still browse and download, but upload, delete and WebDAV write methods are rejected. |
| Search & shortcuts | Inline title search on Chats, Devices (≥4 devices) and all three Files tabs; chat search covers conversations, messages, file names, senders, quotes and original device names with pinyin/initials, hit explanations, file-transfer-only filter and 60-item paging. Ctrl+F searches the current page; Ctrl+K searches chats globally; Windows native WebView2 shortcuts are disabled. |
| Export | Single-conversation JSON or self-contained HTML export (desktop save dialog / Android system save). Includes locally kept messages and file-transfer metadata, marks missing attachments; no embedded attachment bytes, no encryption, no full backup/restore. |
| Settings | Download folder and mode, per-sender subdirectory for file messages (the settings label still reads “per-sender subdirectory for pushes”), device name, port, autostart, **global show/hide shortcut** (``Alt + ` `` by default, ``Control + Option + ` `` on macOS; record a new combination or restore the default), relay switches, transfer concurrency and block size, optional **LocalSend v2.2 compatibility** (text and image batches are accepted automatically, image writes are budgeted per hour), and **interface language** (the system language is picked on first launch, falling back to English; switch between any of the 11 interface languages — English, Simplified Chinese (简体中文), Traditional Chinese (繁體中文), Japanese (日本語), Korean (한국어), German (Deutsch), French (Français), Spanish (Español), Portuguese (Brasil), Russian (Русский) and Italian (Italiano) — at any time). The choice takes effect immediately and also switches the tray menu and Android notifications. **Every change saves automatically** — switches and radios as soon as you toggle them, text fields on blur or Enter — with a status line showing saving / saved / failed; there is no Save button. Logs rotate daily …
| LocalSend compatibility | Off by default. When enabled and online, OrbDrop joins the LocalSend UDP multicast group (`224.0.0.167:53317`), answers `register`, and can exchange messages and files with LocalSend devices on the same LAN. Text messages and all-image batches are accepted automatically and shown in the conversation (automatic image writes are budgeted per hour; once the budget is used up that batch asks first); ordinary files still need confirmation. LocalSend devices appear with a `LocalSend` badge and open a one-to-one conversation; they never join pairing, long-lived links, groups, share browsing or relaying. Switching to offline stops both protocols. The switch applies immediately; if 53317 is in use it falls back to the main HTTP port, shows the degraded state in Settings, and reclaims 53317 automatically once it is free. WebRTC / `web.localsend.org` is not included. |
| Android | A foreground service keeps the app online in the background, file messages arrive with a notification (on a channel separate from the keepalive notification, so you can mute one without losing the other), files or **whole folders** can be sent from a conversation (the system directory picker hands over one tree, staged into the cache before sending, and the peer receives the same relative paths), an installed app's package can be sent too, received files open with a tap (`.apk` goes straight to the system installer), a received file can also be **saved to the phone** (copied into the gallery / Downloads so other apps can see and use it; no storage permission needed), the Files tab's **This device** section can register files/folders on the phone as share items (on-demand “All files access” on Android 11+; the permission only grants capability, the shared roots are still chosen item by item), after which PCs use the same broadcast / browse / download / WebDAV flow — an empty folder works as a drop box too; and the phone can act as a relay anchor as well. |
| Self-update | The manifest's artifacts carry both `sha256` and a minisign signature; desktop packages update in place (Windows replaces its single-file exe using the freshly downloaded exe as a helper and rolls back on failure; Linux AppImage uses a shell helper to atomically replace the AppImage and relaunch; macOS replaces the `.app` via its helper); downloads try GitHub direct then gh-proxy with speed-based failover and a 24-hour preferred-mirror memory (the manifest itself is fetched from GitHub direct, then the gh-proxy mirror). |

## What it does not do

No internet traversal or relay servers — relaying happens strictly inside the LAN, blind, between devices that can be verified. No cross-VLAN auto-discovery, no virtual drive mounting, no cloud storage or accounts, no directory mirroring or sync. File messages to an offline OrbDrop device enter the Waiting to send queue (cancelled if the source changes, sent automatically when the peer comes online); uploads to a share and LocalSend transfers are not queued, and text messages use their own queue/backfill path.

Conversation export is a manual, single-conversation export of locally kept messages and file-transfer metadata (JSON or self-contained HTML); it does not embed attachment bytes, is not encrypted, and there is no full backup, restore or scheduled archive.

## Tech

Rust core, shared verbatim by the desktop and Android builds: an axum HTTP/WebSocket server on a single port (the listener tells TLS from plaintext by the first byte), self-signed identities and fingerprint pinning via rustls/rcgen, mDNS via `mdns-sd`, WebSocket signalling via tokio-tungstenite, plus hand-written WebDAV, a Windows Cloud Filters (CFAPI) provider for drag-out, and a macOS `NSDraggingSession` / Linux GTK / shared staging path. The shell is Tauri 2; the UI is Svelte 5 + Vite.

## Documentation

Deep documentation lives in [`docs/`](./docs/README.md) (Simplified Chinese): start with the current
[feature status](./docs/feature-status.md) (as-built state), then the original requirements baseline,
the sticker-packs notes, the orb-form design proposal, the main implementation record (§1–§54),
topic notes on the CFAPI drag-out mirror, Beyond Compare, LAN relay, self-update/release, macOS and
Linux, the acceptance matrix (A-01…A-13) and resource baseline, plus the 2026-09-26 audit snapshot.
[`docs/README.md`](./docs/README.md) is the map — what each file is,
what state it is in, and which code it belongs to.

## Build from source

Requirements: Node.js and a Rust toolchain; for Linux desktop builds, WebKitGTK 4.1 and the Tauri Linux dependencies (see [`docs/linux.md`](./docs/linux.md)); for Android, the Android SDK/NDK.

```bash
npm install          # install dependencies
npm run dev          # desktop dev (vite + tauri)
npm run mac:build    # macOS universal .app + .dmg (on macOS)
npm run mac:artifact # macOS .app + DMG + updater zip (on macOS)
npm run linux:artifact # Linux x86_64 AppImage + deb (on Linux; see docs/linux.md)
npm run android:dev  # Android dev
npm run check        # svelte-check type check
npm test             # front-end pure-function tests (snapshot / search / export)
npm run test:smoke   # headless Edge/Chrome mock smoke (desktop 488, mobile 393/360)
npm run android:build:arm64  # Android release APK for arm64 only
```

`npm run android:build` compiles the Rust crate for all four ABIs sequentially, so it is the slow one — use `android:build:arm64` while iterating (one ABI, roughly a quarter of the work) and save the full build for release day. Note that `--target aarch64` only limits which ABIs Rust builds: the Gradle flavor stays `universal`, so the arm64-only APK lands in (and overwrites) `apk/universal/release/`.

Quality gates: `npm run check:i18n`, `npm run tokens:check`, `npm run legacy:check`, `npm run check:compat`, `npm run version:check`, `npm test`, `npm run test:smoke`, and Rust `cargo test -- --test-threads=1`; GitHub Actions runs them on Windows ([`.github/workflows/ci.yml`](./.github/workflows/ci.yml)).

Packaging: `npm run build` (Windows standalone exe, no installer), `npm run mac:build` (macOS .app/.dmg), `npm run linux:artifact` (Linux AppImage + deb), `npm run android:release` (arm64 APK, installed to the device), `npm run release` (build + publish all artifacts to GitHub Release while keeping only the transition `update.json` on Gitee; bump first with `npm run bump -- 0.4.7`; pass `--macos-zip`/`--macos-dmg` and `--linux-appimage`/`--linux-deb` so every desktop platform ships). `npm run mirror` runs the local mirror harness used to test the updater.

Running several instances on one machine (useful for testing against yourself) needs a distinct data directory and port per instance: set `ORBDROP_ALLOW_MULTI=1` and `ORBDROP_DATA_DIR` accordingly. In this mode mDNS is loopback-only by default, so the extra instances are invisible to other machines on the LAN (the release app on the same machine won't see them either). Set `ORBDROP_MDNS_SCOPE=lan` on an instance to expose it deliberately, or `off` to disable mDNS entirely (manual add still works).

Release artifacts and the update manifest live in the [releases](https://github.com/x177plus/OrbDrop/releases/latest) of this repository.

## Community & Acknowledgments

- [LINUX DO](https://linux.do) — a new kind of ideal community. Where possible begins.

## License

**GNU General Public License v3.0 or later** (`GPL-3.0-or-later`) — see [LICENSE](./LICENSE).

Copyright (C) 2026 x177plus

This program is free software: you can redistribute it and/or modify it under the terms of the
GNU General Public License as published by the Free Software Foundation, either version 3 of the
License, or (at your option) any later version. This program is distributed in the hope that it
will be useful, but WITHOUT ANY WARRANTY; without even the implied warranty of MERCHANTABILITY or
FITNESS FOR A PARTICULAR PURPOSE. See the GNU General Public License for more details.

## Star History

[![Star History Chart](https://api.star-history.com/svg?repos=x177plus/OrbDrop&type=Date)](https://star-history.com/#x177plus/OrbDrop&Date)