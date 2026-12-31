<div align="center">

<img src="./src-tauri/icons/icon.png" width="120" height="120" alt="OrbDrop">

<h1>OrbDrop</h1>

<p><b>中文名「遨桌」</b> · 局域网文件中转 —— 悬浮球拖入即可见，发送即落盘</p>

<p>
  <a href="./LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0--or--later-blue.svg" alt="License"></a>
  <a href="https://app.177.plus/OrbDrop/"><img src="https://img.shields.io/badge/%E5%AE%98%E7%BD%91-app.177.plus%2FOrbDrop-156FD3.svg" alt="官网"></a>
  <a href="https://github.com/x177plus/OrbDrop/releases/latest"><img src="https://img.shields.io/github/v/release/x177plus/OrbDrop?sort=semver&color=green" alt="Release"></a>
  <img src="https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux%20%7C%20Android-0078d4.svg" alt="Platform">
  <img src="https://img.shields.io/badge/Tauri-2-24C8DB.svg?logo=tauri&logoColor=white" alt="Tauri">
  <img src="https://img.shields.io/badge/SvelteKit-2-FF3E00.svg?logo=svelte&logoColor=white" alt="SvelteKit">
</p>

<p><a href="./README.md">English</a> | <b>简体中文</b></p>

</div>

## 这是什么

OrbDrop（中文名「遨桌」）是一个局域网文件工具，界面主体是一个始终置顶的悬浮球。桌面端和界面统一显示 OrbDrop，Android 中文系统的桌面应用名保留「OrbDrop 遨桌」。两台已经互认的设备之间有两**条互相独立的文件通路**：

- **拖入可见（零拷贝）** —— 把目录/文件拖进悬浮球，就地登记，默认随即对已建立长连接的已配对设备可见；在「共享设置」里可收窄为仅指定设备，并为每台设备单独设置「可写」「含隐藏」（隐藏文件默认不包含）。对端浏览你**真实磁盘**上的内容、下载、用 Beyond Compare 比较、修改/新建/删除 —— 改动直接写回源文件。整个过程不复制文件，数据始终留在拥有它的那台机器上；对方一掉线，访问也就没了。
- **会话文件消息（真传输）** —— 在会话里选中文件/目录发过去（没有独立的“推送”入口）。已配对且长连接在线的设备**不用问**直接收；已配对但当前没连的看「已配对设备自动接收」开关（默认关，要你点「接收」）；未配对的会收到一张同意气泡。这条路才是真的把文件写进对端磁盘。
- **上传到共享项（真写入）** —— 在对端共享树里的目录上右键「上传到此文件夹…」（或把本机文件拖到那个目录上），文件直接写进对端磁盘上的那个目录。对端共享项开着广播、这台设备在共享范围内且允许写回、且两台设备有长连接时，文件**直接写入（同名覆盖），不再弹接收确认**；写权限与 Beyond Compare 那条 WebDAV 面同一口径。传输复用会话文件消息的断点续传内核。
- **更新记录** —— 在共享项的文件/目录上右键，向**共享项设备**查询谁在什么时候改过。记录只存在共享项设备上（本机编辑、WebDAV/Beyond Compare 写入、OrbDrop 自动写回只有它知道是谁）；其他设备通过长连接向它查询。文件显示「本机/对端最近更新」+ 时间线；目录列出有变化的文件及每个文件的最新一条。
- **删除共享文件/文件夹** —— 本机 / 对端共享树里的文件或目录右键「删除文件 / 删除文件夹」（红色，菜单第一组）：确认后真的删掉共享项里的这一份，文件直接删、目录递归删（确认框写明"及其全部内容"）；共享项根不给。本机删除直接落盘；对端删除走共享项设备带 token 的 `DELETE /entry`，由对端执行。两端「更新记录」都会记一条 `deleted`，写清是谁删的、什么时候。
- **共享项回收站（快照）** —— 共享项设备本机的安全网（数据目录 `share-trash/`，不上传、不同步、对端不可见）：WebDAV `PUT` 覆盖、`DELETE`、`MOVE`/`COPY` 覆盖目标、`/push/upload` 覆盖已有同名文件、共享树删除（本机与对端 `DELETE /entry`）之前，旧内容会留一份快照（一条 = 一个文件或一整棵目录树；目录树内的文件字节计入容量）。本机共享项行右键「回收站…」、共享树内文件/文件夹右键「历史版本…」、设置页「共享项回收站」（开关、容量上限、最大条数、保留天数、占用、查看全部/清空全部）都可查看；可恢复到原位置（冲突确认后覆盖前再快照一次）或另存为（目录打包/选目录，保留条目），恢复后更新记录追加 `restored`。默认开：桌面 1024 MB / Android 256 MB、最多 200 条、保留 7 天；超限按最旧淘汰，单条超限跳过快照并放行原操作（本机删除确认框提前提示），回收站 I/O 异常会阻断本次删除/覆盖。资源管理器里直接改删共享目录、新建文件、移除共享项不留快照。
- **直接打开文件** —— 本机与对端共享树里的文件都**双击**用系统默认程序打开（右键也有「打开」；对端文件右键还有「打开所在文件夹」，打开本机工作副本所在目录；「下载到本地」仍在对端项右键菜单里）；双击目录是展开。正在下载的那一行双击仍是暂停/继续。Windows 用按需水合的占位符（程序读到哪段才拉哪段）；macOS / Linux / 安卓保留一份**稳定本地工作副本**。一个远端项在生命周期内**永远对应同一个本地路径**：保存后大小/mtime 稳定约 2s 自动写回；对端更新时，本地没有修改就**原地刷新同一路径**（Windows 更新同一个 CFAPI 占位符，macOS / Linux / 安卓写入同一个文件，不再删掉重建/rename 替换；编辑器看到的是修改而不是删除；已经打开文件的编辑器可能仍需自行重载）。两侧都改过时会提示冲突，绝不静默覆盖；「强制写回」才用本地副本覆盖。要求对端已配对且有长连接。单文件共享项根也支持写回（整份原子替换那个文件）。

只在局域网内使用：不做公网穿透、不做中继服务器、不依赖云、不需要账号。

![桌面端与安卓端：本机共享、对端共享项与会话列表，一个局域网工作台](./docs/images/ui-overview.zh.png)

## 下载

先选平台，再按“应该下载”那一列拿文件；`<版本>` 是 Release 的版本号（例如 `0.4.7`）。
下载页：[GitHub 最新版](https://github.com/x177plus/OrbDrop/releases/latest) ·
[官网](https://app.177.plus/OrbDrop/)。（Gitee 只保留给 0.4.7 及更早客户端的过渡 `update.json`，安装包发布在 GitHub。）

| 平台 | 应该下载 | 说明 |
| --- | --- | --- |
| Windows 桌面端（x86_64） | `OrbDrop_<版本>_windows_x64.exe` | 单文件绿色版，无需安装 |
| macOS 11+（通用包） | `OrbDrop_<版本>_macos_universal.dmg` | **首次安装用这个**；未签名包首次运行需右键「打开」 |
| Linux（x86_64） | `OrbDrop_<版本>_linux_x86_64.AppImage` | 单文件 AppImage，支持应用内更新；需要 WebKitGTK 4.1（Ubuntu 22.04+），另有 `.deb` 安装包 |
| 安卓（arm64） | `OrbDrop_<版本>_android_arm64.apk` | 绝大多数手机，体积更小、更省内存 |
| 安卓（通用包） | `OrbDrop_<版本>_android_universal.apk` | 老机型/模拟器；拿不准就选这个 |

`OrbDrop_<版本>_macos_universal.app.zip`、`OrbDrop_<版本>_linux_x86_64.AppImage` 与 `update.json`
是**应用内自动更新**用的，不需要手动下载；应用检查到新版本会自己取。Windows 桌面端是单文件绿色版
（不带安装器）。macOS 是通用 `.app`（Apple Silicon + Intel）；自更新要求应用放在可写位置（通常是
`/Applications`）。Linux 版面向 x86_64：AppImage 支持自更新，`.deb` 需手动重装升级；推荐 X11 或
XWayland 会话。平台差异与使用说明见 [`docs/macos.md`](./docs/macos.md) 与
[`docs/linux.md`](./docs/linux.md)。

APK 装不上时按机型选包：手机上绝大多数是 arm64（`OrbDrop_<版本>_android_arm64.apk` 更小、更省内存），
拿不准就用通用包。

### 更新清单与校验

清单地址是客户端的**编译期常量**（0.4.8 起），只探测两个固定位置：

- GitHub：Release 附件 `update.json` —— `https://github.com/x177plus/OrbDrop/releases/latest/download/update.json`
- gh-proxy：同一条 GitHub 地址的 `gh-proxy.com` 代理 —— `https://gh-proxy.com/https://github.com/x177plus/OrbDrop/releases/latest/download/update.json`

每个产物带两条镜像：GitHub 直链在前、gh-proxy 代理链在后；Gitee 上的过渡清单（仅给 0.4.7 及更早客户端）顺序相反。Gitee 只保留过渡用 `update.json`（Release 附件 `releases/download/latest/update.json` 与 `raw/master/update.json` 兜底），**不再上传安装包**。

清单里的下载地址都钉了 tag（`releases/download/vX.Y.Z/...`），老版本客户端不会因为新版本发布而下错包。每个产物都带 `size` 与 `sha256`（Windows / macOS / Linux 版另有 Tauri 更新签名 `sig`），下载后可以自己核对：`sha256sum OrbDrop_<版本>_windows_x64.exe` 或 `shasum -a 256 OrbDrop_<版本>_macos_universal.app.zip`。

## 功能亮点

### 1. 悬浮窗：拖入即共享，拖出即落地

- 始终置顶、无边框，两种形态可选 —— 圆球，或带设备分页的圆角矩形卡片。可贴边（只留一小条，指针移入自动滑回），拖文件过来时高亮预告，有事等你时托盘图标整帧闪动并盖红点；再次启动会唤起已在运行的实例，不会开出第二份。**全局快捷键**默认 ``Alt + ` ``（macOS 为 ``Control + Option + ` ``）随时展开/收起主面板；收起态有提醒时第一次按下和托盘单击一致，直接落到未读会话/群邀请/通知气泡，面板已展开时再按则收起。可在设置里改键或禁用。
- 把目录拖进球 → 登记为一个共享项（按路径幂等去重），默认**当场对每一台长连接设备可见**。每个共享项有自己的广播开关，并有递归文件监听把变更推给对端，对面的目录树自己刷新。点行上的「共享给 …」或右键「共享设置…」可以改成**仅指定设备**，并逐台设置「可写」「含隐藏」（默认关）；未广播时也能改，下次开启广播才生效。
- 右键**开着广播开关**的共享项 →「复制下载链接」：得到一个 `http://<内网IP>:<端口>/s/<id>/<文件名>` 地址，同一局域网里的任何设备用浏览器打开就能下，不需要配对或令牌，也不会弹证书警告。URL 最后一段就是真实文件名（目录是 `<名字>.zip`），连不认 `Content-Disposition` 的下载器也能取对名字。文件原样流式返回；目录**边遍历边压成 ZIP**（顶层保留目录名，不落临时文件）。主端口仍然只对共享链接这一条路径放行明文（其余路径照旧只认 TLS），链接本身就是能力。关掉开关、改成仅指定设备或移除共享项后，这条 URL 立刻 404；「所有设备」模式统一开启「含隐藏」时，链接也会带出隐藏文件（设置弹窗里会警示）。
- 把树里的任意文件/目录**直接拖进资源管理器 / 访达 / Linux 文件管理器，或拖进任意其他应用**。Windows 上对端的东西在本地先建一个云文件（CFAPI）占位符（实测每项 **0.22 ms、占 0 字节磁盘**），字节等目标进程真去读的时候才从对端拉；macOS / Linux 没有公开的等价机制，对端项在起拖前整份暂存到镜像目录（见 [`docs/macos.md`](./docs/macos.md) 与 [`docs/linux.md`](./docs/linux.md)）。只认真实路径的程序（微信这类）都收得到 —— Windows 起拖不用等、不预下载，macOS / Linux 只多出这一段暂存等待。
- 把文件拖到正开着的会话浮层上，直接发到那条会话。

### 2. BeyondCompare 直连比较

- 右键任意本机/对端共享项 → 用 Beyond Compare 打开（Windows；macOS 接的是 `.app` 内的 `bcomp`（也认 `bcompare`）与应用内左侧槽，profile 注入/写回尚未在真机 BC 上验证，见 [`docs/macos.md`](./docs/macos.md) §4）。
- OrbDrop 自己往 Beyond Compare 的 `BCProfiles.xml` 写入一条 WebDAV profile：地址指向**本机回环代理**，用户名 `OrbDrop`，密码是该设备的 token，并且完全按 BC 自己的格式加密（`BCmp|1|` 信封里的 AES-256-GCM）。用户不用配 profile、也不用填密码。
- BC 连的是 `http://127.0.0.1:<端口>/proxy/<设备id>/`，OrbDrop 再把它经 TLS（带指纹校验）转发到对端的 `/dav/` 端点 —— BC 永远不接触证书，也不直接碰网络。
- BC 保存时的 `PUT` / `DELETE` / `MKCOL` / `MOVE` / `COPY` **实时写回发送方的源文件**，没有暂存目录，也不留临时副本。
- profile 在启动时与每次配对成功后**预写**（Beyond Compare 只认它启动那一刻就存在的 `BCProfiles.xml`），解除配对时清理 —— 只删用户名为 `OrbDrop` 的那些条目，用户自己建的 profile 一个都不动。

### 3. 会话、群发与群聊

聊天是内置的，也是文件传输的统一入口，不是一个附加功能。

![会话就是工作区：桌面端聊天（群邀请、跳到第一条未读、文件消息）与安卓端会话列表](./docs/images/ui-convo.zh.png)

- **三档会话**：一对一、单向群发（每个收件人看到的是一条普通私聊，**成员互相看不见**）、共享群聊。
- **发送文件的入口就在会话里**：输入框旁那颗「＋」打开发送方式菜单 —— 图片进输入框当草稿，「文件」「文件夹」立即作为文件消息发出。桌面端的文件与文件夹仍在同一个应用内选择框里混选、选中的项**跨目录累积**，底部购物车可逐项摘掉。清单只建一次，分头发给每一台：每台各自邀请、各自同意、各自进度、各自取消，一张汇总卡逐行显示每台的状态。**一台送不到不影响其余几台。**
- **对端离线时消息会排队**，它一上线就按原顺序自动发出。有已读回执、设备行上的未读/待处理角标，以及收到消息的通知。**只要还有记录，会话那一行就一直在**（解除配对又离线的也在）：记录是用户数据，不是"这条链路此刻通不通"的附属品。
- **群聊在对的地方对等**：名册是共享的、按 LWW 收敛（任何成员都能改名、加减人），成员**不需要配对**，漏掉的消息由接收方主动补拉，成员间还能互相转发群消息（最多 3 跳），所以跨网段的群照样能说话。
- **在输入框里粘一张图**（桌面端 `Ctrl+V`，安卓走输入法剪贴板），图文按你输入的顺序落成消息；会话里的文件消息点一下就能打开。
- **未读默认落底与「跳到第一条未读」**：打开带未读的会话默认落到底部并标已读，保留未读分隔线；聊天区顶部提供「跳到第一条未读」，按需展开更早历史并滚到未读分隔线。消息最多挂 240 条窗口化渲染并保持滚动锚点，搜索与引用跳转可跨窗口展开定位。
- **会话操作与群邀请卡**：桌面右键、安卓长按会话行，或聊天页顶部菜单，都能打开同一套会话操作（查找聊天记录、修改备注、配对/重新配对、查看该设备文件、编辑收件人、清空聊天记录、退出群聊 / 删除群发）。待确认的群邀请在会话列表与聊天详情顶部共用同一张卡（群名、邀请人、群人数、等待消息条数、加入 / 拒绝）；清空群聊天记录会同步清掉该群的群文件记录（时间线与搜索都不再出现），不影响其他会话与磁盘上的文件。
- **导出聊天记录**：把单个会话（一对一 / 群发 / 群聊）导出为 JSON 或自包含 HTML —— 桌面端在会话菜单 / 聊天菜单里经系统保存对话框选择，安卓端走系统保存通道。导出内容包含本机保留的全部消息与文件传输记录元数据，并逐项标明本机附件可用 / 缺失；不内嵌图片或文件本体，不改动原始聊天记录，也不提供完整备份 / 恢复。

### 4. AP 隔离中转 + 跨网段互相发现

- **AP 隔离**（同网段、mDNS 看得见、单播被掐死）：直连拨不通时，OrbDrop 向一台"自报允许中转"的设备（**默认开** —— 首次启动就是开的，不想出这笔上行带宽在设置里关掉）请一条端点。中转方**只盲搬字节** —— 端到端 TLS 不变，它看不到内容 —— 单跳、并发上限 8 条。中转**不上界面**：设备行只按在线 / 离线画，走的是直连还是借来的端点由 OrbDrop 自己决定。
- **中转记忆**：一条目标**真的经中转到达过**之后，OrbDrop 把「那一段要经这一段」记进地址簿。这条记忆**跨重启保留**、按网段泛化（同段的其他设备共用一条决策）、锚点掉线时自动换池内的另一台，并且会顺着已经建立的链路**反向告知**被中转的那一侧。直连恒优先，直连一恢复中转立刻收起。
- **跨网段互相发现**：mDNS 跨不过路由，所以已配对的设备每 5 秒用单播互换**各自完整的 mDNS 视野**。每个网段只需要手动添加并配对**一台锚点**，它看得见的东西就都会出现 —— 多网卡主机会把它每块网卡上看到的都报出来。发现本身只走单跳；跨段的群消息另有成员间转发那条路。
- **手动添加**（填 IP，或 `IP:端口`；端口留空自动扫 3890–3899）、多网卡地址上报与同网段优先选路，以及一个只读的"本机替别人中转了多少"计数。
- **UDP 广播兜底与首次连接排障**：mDNS 不可用时，同网段还会通过 53318 端口的轻量 UDP 广播兜底发现；首次连接或配对失败时，桌面端设备页 / 配对弹窗与安卓端设备页 / 配对与添加底板会给出同一套排查步骤（同网段、AP 隔离与中转、防火墙、手动 `IP:端口`）。

### 5. 一个行内搜索：会话、设备、文件

![桌面端与安卓端的行内搜索：原地搜索会话、消息与文件，下方内容不重排](./docs/images/ui-search.zh.png)

- **处处同一种交互**：搜索图标就在各分组标题右侧。点击后标题行原地变成 32px 搜索框 —— 无动画、下方列表不重排、内容位置不变；Esc 先清空再收起，空搜索失焦自动收起。桌面端与安卓端共用同一套组件。
- **会话与消息**：搜索本机保留的全部会话：会话名、消息文字、文件名、发言人、引用内容与原设备名，支持原文、全拼与首字母匹配。结果分为「会话 / 消息 / 文件」三组，带「只显示文件传输记录」筛选、命中原因提示与每批 60 条分页；点击结果跳到对应会话并滚动高亮，当前会话内点结果不会重置未读起点。`Ctrl+K`（`⌘K`）在任意页面打开全局会话搜索；`Ctrl+F`（`⌘F`）搜索当前页面 —— 聊天中打开当前会话「查找聊天记录」，设备页 / 文件页签展开对应搜索行，设置页或低于搜索阈值的列表回退全局会话搜索。Windows 上关闭 WebView2 自带的浏览器快捷键（原生查找栏、打印、刷新、缩放、开发者工具），保留复制 / 粘贴 / 全选 / 撤销。
- **设备**：已发现设备达到 4 台时，标题右侧出现搜索图标；按名称、备注或 `IP:端口` 原地过滤，计数显示匹配数，清空或 Esc 恢复完整列表。
- **文件递归搜索**：收件、本机共享与对端共享项都会搜索任意层级的子目录，而不只是当前可见的顶层条目。结果扁平展示名称与相对路径，文件夹与文件一视同仁；清空后恢复原树与展开状态。长时间搜索可取消、有上限，只覆盖了部分目录时会明确提示。
- **单会话查找**：会话菜单或聊天页标题里的「查找聊天记录」打开当前会话的限定搜索（桌面弹窗、安卓底板），同样支持拼音与文件传输筛选。

![三个文件页签（收件 / 本机共享 / 对端共享项）的递归搜索，桌面端与安卓端](./docs/images/ui-files-search.zh.png)

## 其他能力

![设备页：在线状态、长连接、共享项摘要与行内搜索 —— 桌面端与安卓端](./docs/images/ui-devices.zh.png)

**Windows 防火墙（N-06）**：首次运行按当前程序路径检测是否已有入站放行规则（Windows 自己弹窗生成的规则也算）。没有时，展开面板会弹一次授权提示：点「允许访问」经 UAC 按程序路径添加规则（不绑端口，仅专用/域网络）；点「稍后」记住当前路径不再自动弹，设置页始终显示状态并可补加。已有规则时完全静默。

| 方面 | 行为 |
|---|---|
| 信任模型 | 配对就是信任边界：已配对设备发来的文件消息免同意直接收，没配对的会收到一张不点就一直留着的同意气泡。配对有 6 位码（2 分钟有效、按来源限流）和**免输码邀请**两条路，后者由对端在通知里点「接收」。 |
| 长连接 | 用户发起且需对方同意：点「连接」先发一条请求，对面「接受」之后才拨号。「断开」会断链并在本机暂停 —— 这个暂停跨重启保留，并拒绝一切对端拨入（包括对端点「连接」；必须先经本机接受 `/link/request` 才恢复）。 |
| 离线隐身 | 切到「离线」即注销 mDNS 广播、断开全部长连接、对一切入站请求回 503。配对关系、token 与共享项一律不动，切回在线会自动恢复。 |
| 传输加密 | 首启生成一次自签身份，加上对端证书**指纹 pinning**（TOFU —— 记住的是指纹，不是主机名）。明文只存在于回环，以及明确放行的公开共享链接路径（`GET/HEAD /s/<id>[/<文件名>]`，URL 本身就是能力）；其余局域网路径仍然只认 TLS。token 与指纹存在数据目录里同一份凭据文件；App 内「清空全部凭据」同时清掉 Beyond Compare 里的 profile。 |
| 传输内核 | 按文件身份记的**块级续传**（传失败重推是接着传；接收端重启后还会自己接着收）、每块 SHA-256 校验、先写 `<名字>.orbdrop-part` 再原子改名，并发数（1–8）与分块大小（1–32 MB）可配。本机回环 TLS、热缓存实测：3000 个 4 KB 小文件 1.72 s，单个 128 MB 文件 101 MB/s。 |
| 设备管理 | 设备备注**只存在本机**（不随任何报文发出去）、4 台起可在标题旁按名称 / 备注 / IP:端口 行内搜索、待处理角标、随时解除配对（不需要对方在线）。 |
| 拉黑设备 | 桌面设备右键 / 安卓端设备操作表「拉黑设备」：解除本机配对、撤销本机凭据、断开长连接、移除设备行并清理待处理的配对/连接/文件邀请。拒绝名单持久化且独立于凭据（清空凭据不会解除），同时保留旧 token 哈希与证书指纹：之后忽略其公告，带旧 token 或证书的探活、发现、WS 与入站请求统一按本机离线返回 503。设置页底部「已拉黑设备 · N 台」可逐台解除，解除后对方需重新配对。 |
| 共享权限 | 「共享设置」可选所有设备或仅指定设备（离线设备可预选），并逐台设置「可写」「含隐藏」。隐藏项默认不进入远程目录树、文件/状态、公开共享链接、WebDAV、更新记录、上传与 ZIP；关闭「可写」后仍可浏览/下载，但上传、删除与 WebDAV 写方法会被拒绝。 |
| 搜索与快捷键 | 会话、设备（≥4 台）与文件三页签都有标题旁行内搜索；聊天搜索覆盖会话、消息、文件名、发言人、引用与原设备名，支持原文 / 全拼 / 首字母、命中提示、只显示文件传输记录与每批 60 条分页。`Ctrl+F` 搜索当前页面，`Ctrl+K` 全局搜会话；Windows 关闭 WebView2 原生快捷键。 |
| 导出 | 单会话导出 JSON / 自包含 HTML（桌面保存对话框 / 安卓系统保存），包含本机保留的消息与文件传输元数据并标注缺失附件；不内嵌附件本体、不加密、不提供完整备份 / 恢复。 |
| 设置 | 下载目录与下载模式、文件消息按发送方分目录（设置项当前文案仍为「推送按发送方分目录」）、本机名称、端口、开机自启、**全局显隐快捷键**（默认 ``Alt + ` ``，macOS 为 ``Control + Option + ` ``；可录制新组合或恢复默认）、中转开关、传输并发与分块、**可选的 LocalSend v2.2 兼容**（文字和图片批次自动接收，图片静默落盘有小时预算），以及**界面语言**（首次启动直接采用系统语言，不支持时回退英语；之后可随时在 English / 简体中文 / 繁體中文 / 日本語 / 한국어 / Deutsch / Français / Español / Português (Brasil) / Русский / Italiano 之间手动切换）。选中即刻生效，并同步切换托盘菜单与安卓通知。**所有改动自动保存**：开关与单选改完立刻落盘，文本输入在失焦或回车时落盘，状态条显示「正在保存 / 已自动保存 / 保存失败」，没有「保存设置」按钮。日志按天轮转，落在数据目录。 |
| LocalSend 兼容 | 默认关闭。开启且本机在线时加入 LocalSend 的 UDP 组播（`224.0.0.167:53317`）、应答 `register`，能与同一局域网的 LocalSend 设备互发消息与文件/文件夹；文本消息和整批图片自动接收并显示在会话里（图片静默落盘有小时预算，超出后那一批改为确认），普通文件仍要你确认。LocalSend 设备在列表里带 `LocalSend` 徽标，点开是一对一会话，不参与配对、长连接、群聊、共享浏览与中转。切到「离线」时两套协议一起停。开关立即生效；53317 被占用时回落主端口并在设置里显示状态，端口空出后自动接管。WebRTC / `web.localsend.org` 不在这一版里。 |
| 安卓端 | 前台服务保活（后台仍在线、仍能收到文件消息），消息通知与保活通知是**两个渠道**（能单独关掉提醒而保住在线），可以在会话里发文件或**整个文件夹**（系统的目录选择器选一棵树，原生先把整棵拷进缓存再发送；对端收到同一棵相对路径），也可以把一个已安装应用的安装包发过去（落盘名带应用名、版本与包名），收件点一下用系统程序打开（`.apk` 直接进系统安装器），收件里还能把一份文件**保存到手机**（复制进相册 / 下载，别的应用因此看得见它；图片/视频进相册，其余进下载，不需要存储权限）；文件页「本机」段还能把手机上的文件/文件夹登记成共享项（首次按需申请「所有文件访问」，Android 11+；权限只控制能力，共享范围仍由用户逐项选择），之后 PC 走同一套广播 / 浏览 / 下载 / WebDAV，空目录也能当投递箱；手机也能当中转方。 |
| 自更新 | 清单里的产物同时带 `sha256` 与 minisign 签名；桌面端就地更新（Windows 单文件 exe 用刚下好的新 exe 当 helper 覆盖自己，失败回滚旧版本；Linux AppImage 用 shell helper 原子替换并重启；macOS 用 helper 替换 `.app`）；清单按 GitHub 直连 → gh-proxy 代理顺序获取，产物下载也按 GitHub 直链 → gh-proxy 顺序测速切换，并记住 24 小时内的优选镜像。 |

## 明确不做

不做公网穿透与中继服务器 —— 中转严格发生在局域网内、盲转、且双方身份可核实。不做跨 VLAN 自动发现、不做虚拟盘符挂载、不做云存储与账号体系、不做目录镜像同步。**文件消息**发给离线的 OrbDrop 设备会进入「等待发送」队列（源文件变化就取消整批，对端上线后自动发送）；上传到共享项与 LocalSend 不排队；文本消息另走自己的排队/补拉路径。

会话导出是单会话手动导出（JSON / 自包含 HTML），只含本机保留的消息与文件传输元数据 —— 不内嵌附件本体、不加密，也不提供完整备份、恢复或定时归档。

## 技术栈

Rust 核心，Windows / macOS / Linux / 安卓共用同一份：单端口上的 axum HTTP/WebSocket 服务（监听口按首字节区分 TLS 与明文）、rustls/rcgen 的自签身份与指纹 pinning、`mdns-sd` 做发现、tokio-tungstenite 做长连接信令，另有手写的 WebDAV 面、用于拖出的 Windows 云文件（CFAPI）provider，以及 macOS 的 `NSDraggingSession` / Linux 的 GTK 拖出与共用的暂存下载。外壳是 Tauri 2，界面是 Svelte 5 + Vite。

## 文档

深度文档在 [`docs/`](./docs/README.md)（简体中文）：**当前实现状态 [feature-status.md](./docs/feature-status.md)（先看这份）**、原始需求基线、表情包实现记录、悬浮球形态提案、实现主记录（§1–§54），以及 CFAPI 拖拽镜像、Beyond Compare 集成、局域网中转、自更新与发行、macOS / Linux 专题、验收矩阵（A-01～A-13）、资源基线和 2026-09-26 审计快照。[`docs/README.md`](./docs/README.md) 是地图 —— 每份文档是什么、什么状态、对应哪些代码。

## 从源码构建

需要 Node.js、Rust 工具链；Linux 桌面端需 WebKitGTK 4.1 与 Tauri Linux 依赖（见 [`docs/linux.md`](./docs/linux.md)）；安卓端另需 Android SDK/NDK；macOS 端需在 Mac 上并装好 Xcode Command Line Tools。

```bash
npm install          # 安装依赖
npm run dev          # 桌面端开发（vite + tauri）
npm run mac:build    # macOS 通用 .app + .dmg（在 Mac 上）
npm run mac:artifact # macOS .app + DMG + 自更新 zip（在 Mac 上）
npm run linux:artifact # Linux x86_64 AppImage + deb（在 Linux 上；见 docs/linux.md）
npm run android:dev  # 安卓端开发
npm run check        # svelte-check 类型检查
npm test             # 前端纯函数测试（快照 / 搜索 / 导出）
npm run test:smoke   # Edge/Chrome mock 真浏览器烟测（桌面 488、移动 393/360）
npm run android:build:arm64  # 只编 arm64 的安卓 release 包
```

`npm run android:build` 会把 Rust crate 按四个 ABI **串行**编一遍（每个 ABI 一次全量重链接），所以它慢；改功能期间用 `android:build:arm64`（只编一个 ABI，工作量约四分之一），通用包留到发布时再出。注意 `--target aarch64` 只是限制 Rust 编哪个 ABI，Gradle 的 flavor 仍是 `universal` —— 这个单 ABI 包落在 `apk/universal/release/`，并会**覆盖**那里的通用包。

质量门禁：`npm run check:i18n`、`npm run tokens:check`、`npm run legacy:check`、`npm run check:compat`、`npm run version:check`、`npm test`、`npm run test:smoke`，以及 Rust 的 `cargo test -- --test-threads=1`；GitHub Actions 在 Windows 上跑这些检查（[`.github/workflows/ci.yml`](./.github/workflows/ci.yml)）。

打包：`npm run build`（Windows 桌面端单文件 exe，无安装包）、`npm run mac:build`（macOS .app/.dmg）、`npm run linux:artifact`（Linux AppImage + deb）、`npm run android:release`（arm64 APK 并安装到设备）、`npm run release`（构建 + 把全部产物发布到 GitHub Release，Gitee 侧只保留过渡用 `update.json`；版本号先用 `npm run bump -- 0.4.7` 升，正式发布需同时传入 `--macos-zip`/`--macos-dmg` 与 `--linux-appimage`/`--linux-deb`，保证每个桌面端都有产物）。`npm run mirror` 启动本机镜像演练台，用来测更新链路。

在一台机器上开多份（拿自己当两台设备测）需要每份各自的数据目录与端口：设 `ORBDROP_ALLOW_MULTI=1` 与对应的 `ORBDROP_DATA_DIR`。这个模式下 mDNS 默认只走回环：局域网上其他机器（包括本机那份正式版）都看不见这些实例。确实需要让调试实例出现在局域网里时，单独给它设 `ORBDROP_MDNS_SCOPE=lan`；完全不广播则设 `off`（手动添加仍然可用）。

发行版产物与更新清单见本仓的[发行版](https://github.com/x177plus/OrbDrop/releases/latest)。

## 社区与致谢

- [LINUX DO](https://linux.do) —— 新的理想型社区，Where possible begins。

## 许可证

**GNU General Public License v3.0 或更高版本**（`GPL-3.0-or-later`），全文见 [LICENSE](./LICENSE)。

Copyright (C) 2026 x177plus

This program is free software: you can redistribute it and/or modify it under the terms of the
GNU General Public License as published by the Free Software Foundation, either version 3 of the
License, or (at your option) any later version. This program is distributed in the hope that it
will be useful, but WITHOUT ANY WARRANTY; without even the implied warranty of MERCHANTABILITY or
FITNESS FOR A PARTICULAR PURPOSE. See the GNU General Public License for more details.

## Star History

[![Star History Chart](https://api.star-history.com/svg?repos=x177plus/OrbDrop&type=Date)](https://star-history.com/#x177plus/OrbDrop&Date)