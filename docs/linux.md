# Linux 桌面端（x86_64）

> 状态：**已支持 Linux 桌面端（x86_64），v0.4.3 起随正式版本发布**。AppImage / deb 打包与发布链路已落地；Ubuntu 22.04
> 构建（glibc 2.35）、Ubuntu 24.04 WSL2 下的构建/安装/基础运行以及 Windows ↔ Linux 互传已实测。
> GNOME/KDE AppIndicator 托盘、纯 Wayland、真实文件管理器拖放与应用内联网自更新的桌面环境差异
> 见 §3。

## 1. 交付形态

| 产物 | 用途 | 自更新 |
|---|---|---|
| `OrbDrop_<版本>_linux_x86_64.AppImage` | 单文件绿色版，直接运行 | 应用内检查更新后替换 `$APPIMAGE` 并重启 |
| `OrbDrop_<版本>_linux_x86_64.deb` | Debian / Ubuntu 安装包 | 不自动覆盖 `/usr/bin`；需下载新版 `.deb` 重新安装 |

两者都由 `npm run linux:artifact` 在 Linux 上生成，收进 `assets/v<版本>/`；发布时把它们
交给 `release.mjs`（见 §4）。只面向 **x86_64**；arm64 产物尚未加入发布脚本。

## 2. 构建

在 Ubuntu 22.04（或兼容的 Debian 系发行版）上安装依赖：

```bash
sudo apt-get update
sudo apt-get install -y \
  libwebkit2gtk-4.1-dev build-essential curl wget file xdg-utils \
  libxdo-dev libssl-dev libdbus-1-dev libayatana-appindicator3-dev librsvg2-dev \
  patchelf libfuse2
```

> Ubuntu 24.04 上 FUSE 2 的包名是 `libfuse2t64`（22.04 是 `libfuse2`）；从 Tauri 上游下载
> AppImage 打包工具需要能访问 GitHub，受限网络可设
> `TAURI_BUNDLER_TOOLS_GITHUB_MIRROR=<mirror>`；也可预下载 AppImage runtime 后用
> `LDAI_RUNTIME_FILE=<path>` 指定，避免 appimagetool 每次联网下载。
>
> Tauri 2 要求 WebKitGTK 4.1 / JavaScriptCoreGTK 4.1 **>= 2.38**。Ubuntu 22.04 必须启用
> `jammy-updates`（当前提供 2.50.4）；只有 22.04 初始发布仓库的 2.36.0 会在编译阶段报
> `javascriptcoregtk-4.1 >= 2.38` 版本不足。

需要 Node.js 22+、Rust stable。然后：

```bash
npm ci
npm run linux:dev       # 开发运行（tauri dev）
npm run linux:build     # 只构建 AppImage + deb 到 src-tauri/target/release/bundle
npm run linux:artifact  # 构建并收集到 assets/v<版本>/OrbDrop_<版本>_linux_x86_64.*
```

也可以只检查流程而不真正构建（Windows 上可跑）：

```bash
node scripts/linux-artifact.mjs --dry-run
```

GitHub Actions 上的手动工作流 [`.github/workflows/linux.yml`](../.github/workflows/linux.yml)：
在 `ubuntu-22.04` runner 上装依赖、执行 `npm run linux:artifact`，上传
`orbdrop-linux-x86_64` artifact（含 AppImage、deb、SHA256SUMS.txt）。它是 `workflow_dispatch`
触发：发布脚本 `--ci-artifacts` 通过 REST API 按已推送到 GitHub 的当前分支/提交触发并自动
下载，**不再需要临时修改工作流提交再 revert**；也可以在 Actions 页面手动触发。工作流带
`Swatinem/rust-cache@v2` Rust 缓存（`workspaces: src-tauri -> target`、`cache-on-failure: true`）
与 60 分钟超时，runner 仍固定 `ubuntu-22.04`（glibc 2.35 基线）。本地未提交的工作区无法
直接触发，需先推送提交或手动传入本机构建的产物。

## 3. Linux 平台实现说明

| 能力 | 实现 | 备注 |
|---|---|---|
| 窗口 | Tauri 2 / GTK 3 + WebKitGTK 4.1 | 透明无边框、始终置顶、贴边/拖动沿用桌面逻辑；**推荐 X11 或 XWayland** |
| 托盘 | `tray-icon` / AppIndicator（`libayatana-appindicator3`） | 菜单项「打开面板 / 状态 / 复制地址 / 收件目录 / 检查更新 / 退出」可用；AppIndicator 不提供 tooltip 与左键点击事件，悬停摘要卡片仅 Windows，Linux 走不显示摘要的兜底。GNOME 需要启用 AppIndicator 扩展，否则托盘图标不显示（悬浮窗与 X11 全局快捷键仍可用） |
| 自启动 | XDG autostart：`$XDG_CONFIG_HOME/autostart/orbdrop.desktop`（默认 `~/.config/autostart/`） | AppImage 优先写 `$APPIMAGE` 路径，避免写进临时挂载目录 |
| 默认设备名 | `hostname` → `/etc/hostname` → `HOSTNAME`/`HOST` → `OrbDrop-Linux` | 不再落成旧的非 Windows 兜底名 `OrbDrop-Mac` |
| 全局显隐快捷键 | `tauri-plugin-global-shortcut`（X11）；默认 ``Alt + ` `` | XWayland 下可能生效；纯 Wayland 下全局热键受合成器限制，注册失败时设置页会显示未生效，托盘菜单仍可打开面板 |
| 原生拖出 | `drag` crate 的 GTK 实现（`text/uri-list`，真实路径）；对端项先整份暂存到镜像目录 | 与 macOS 同一套 `mirror::peer_stage` 暂存/回收/写回路径；拖出前需等待对端内容下载完成；真实文件管理器拖放差异见 §3 / §5 |
| 打开对端文件/目录 | macOS/Linux 共用 `mirror::peer_stage` 稳定工作副本 + 自动写回 | 目录打开走整份暂存；文件版本变化原地刷新 |
| 系统剪贴板 | 托盘复制地址优先 `wl-copy` → `xclip` → `xsel`；剪贴板同步用 `arboard`（X11） | Linux 长期保留同一个 `arboard::Clipboard` 实例（X11/Wayland 剪贴板内容由持有进程提供，丢弃实例会立刻失去内容）；托盘复制地址需要对应命令行工具，`wl-copy` 依赖 `wl-clipboard`，X11 依赖 `xclip` 或 `xsel` |
| 文件树 | 「主目录」+ `/` 根 + Unix 根目录过滤（`lost+found`、`.Trash` 等） | 不自动枚举 `/etc/fstab` 挂载点；可手动输入路径 |
| 设置页 | 全局显隐快捷键显示「已生效」（X11/XWayland）；「开机自启」开关读写 XDG autostart 文件 | 默认快捷键 `Alt + \``；失败时显示未生效 |
| WebDAV / 共享 / 传输 / 会话 | 与 Windows/macOS 共用同一份 Rust 核心与前端 | 网络端口、TLS、WebSocket、mDNS 逻辑不变 |
| Beyond Compare | 不支持（`slot_writable = false`，状态为空操作） | 菜单不显示 BC 入口 |
| Windows 防火墙 UI | 非 Windows 返回 `supported=false`，不显示入口 | Linux 需要发行版防火墙自行放行端口 |
| 自更新 | Linux `update::apply::spawn_helper` 写 shell helper：等旧进程退出 → `cp` 到 `${target}.new` → `mv -f` 原子替换 → 重新拉起 | 优先 `$APPIMAGE`；否则仅当当前 exe 父目录可写时允许。`.deb` 安装在 `/usr/bin` 时给出明确错误并提示下载新版 `.deb` |
| 更新清单键 | `desktop.linux-x86_64` | Linux 客户端按架构取 `linux-x86_64`（arm64 预留 `linux-aarch64`） |

### 已知限制

- **纯 Wayland**：GTK 3 窗口可运行在 Wayland（Tauri 默认也可能走 XWayland），但合成器通常
  不允许应用任意设置全局窗口位置 / 置顶 / 全局快捷键；悬浮球的贴边定位、拖动和全局热键
  建议用户在 **`GDK_BACKEND=x11`（Xorg 或 XWayland）** 会话中使用。可在启动脚本里测试：
  `GDK_BACKEND=x11 ./OrbDrop_x.y.z_amd64.AppImage`。
- **透明窗口**需要桌面启用合成器（compositor）；没有合成器的窗口管理器可能把透明区域画成
  黑底，建议在启用合成器的桌面会话中使用。
- **AppImage** 需要系统已安装 WebKitGTK 4.1 运行时（`libwebkit2gtk-4.1-0`、GTK 3、AppIndicator
  等）；AppImage 不打包系统 WebView。Ubuntu 22.04+ 默认满足（22.04 需 `jammy-updates` 的
  WebKitGTK 4.1 >= 2.38）；更老的发行版需自行补齐。
- **悬停通知卡片**仅 Windows 有独立卡片窗口；Linux 由 AppIndicator 决定，没有 tooltip/卡片
  时只在菜单/角标/托盘图标闪烁上体现状态。
- **窗口余量点击穿透**只有 Windows 实现（`hit_region.rs` 在非 Windows 是空操作）；Linux 上
  悬浮球/面板四周的透明阴影余量会像 macOS 一样吃掉点击。
- **已在 Ubuntu 24.04 WSL2（Xvfb + openbox + xcompmgr）实测**：AppImage/deb 构建、启动与透明
  渲染、面板展开、设置/设备页、X11 全局快捷键、关闭到托盘、XDG 自启动、剪贴板同步双向、
  与 Windows 测试实例的长连接/消息/Windows→Linux 文件传输；**Ubuntu 22.04 chroot（glibc
  2.35，WebKitGTK 2.50.4）**实测 `linux:artifact` 构建、deb 安装启动、AppImage 内二进制
  GLIBC 符号最高仅 2.34。
- **桌面环境差异**：GNOME/KDE 下的 AppIndicator 托盘、纯 Wayland 窗口定位/全局快捷键、
  原生拖出/拖入真实文件管理器、应用内自更新联网链路；WSL2 的 NAT 场景下对端 `/discover`
  自报地址会使用 NAT 源 IP + 本机监听端口，跨 WSL 访问需在 Windows 侧做同端口转发（或使用
  WSL 镜像网络）。
- `tauri.conf.json` 的 `additionalBrowserArgs` 是 WebView2 参数，Linux 的 WebKitGTK 会忽略，
  不影响启动。

## 4. 发布

`release.mjs` 正式远端发布推荐加 `--ci-artifacts`：先按已推送到 GitHub 的当前提交（或
`--ci-ref`）触发 `macos.yml` 与 `linux.yml`，等待期间本机照常构建 Windows/Android，完成后
把 `orbdrop-macos` / `orbdrop-linux-x86_64` artifact 下载解压到 `assets/v<版本>/` 再发布：

```bash
node scripts/release.mjs --version 0.4.6 --notes "..." --ci-artifacts
```

不带 `--ci-artifacts` 时仍要求显式传入 macOS 与 Linux 四个产物路径（Windows/Android 仍由发布机
本机构建）：

```bash
node scripts/release.mjs --version 0.4.6 --notes "..." \
  --macos-zip assets/v0.4.6/OrbDrop_0.4.6_macos_universal.app.zip \
  --macos-dmg assets/v0.4.6/OrbDrop_0.4.6_macos_universal.dmg \
  --linux-appimage assets/v0.4.6/OrbDrop_0.4.6_linux_x86_64.AppImage \
  --linux-deb assets/v0.4.6/OrbDrop_0.4.6_linux_x86_64.deb
```

- AppImage 会做 minisign 签名并写入 `update.json` 的 `desktop["linux-x86_64"]`；
- `.deb` 只作为 Release 附件上传（和 macOS DMG 一样不进更新清单）；
- `--verify-only` 对 0.4.2 及更早版本不强制要求 Linux 档位（历史版本没有 Linux 产物）。

**构建基线**：Linux 产物必须在发布所支持的最老 Ubuntu（当前为 **22.04 / glibc 2.35**）上构建。
在 Ubuntu 24.04 上构建出的二进制会要求 `GLIBC_2.39`，无法在 22.04 上运行；这也是
`.github/workflows/linux.yml` 固定使用 `ubuntu-22.04` 的原因。

## 5. Linux 桌面环境检查清单

以下项目用于在带桌面会话的 Linux 机器（Ubuntu 22.04/24.04 Xorg 或 XWayland 推荐）上核对；
第 1、6（剪贴板同步与 Windows 测试实例互测部分）、9 已在 WSL/无头 X11 环境验证，其余（尤其
托盘宿主、Wayland、原生拖放与自更新）在对应桌面环境中检查：

1. `npm run linux:artifact` 构建成功；AppImage 可直接双击/`chmod +x` 运行，deb 可 `sudo apt install ./...deb`。
2. 启动窗口：透明圆球、无边框、置顶、点击穿透余量、拖动、展开/收起、多显示器位置恢复。
3. 托盘：图标出现；菜单全部项可用；左键单击（若桌面环境支持）与再次启动应用能唤起面板；退出后进程结束。
4. 全局快捷键默认 ``Alt + ` `` 能展开/收起；设置页可改键/禁用；失败时显示未生效。
5. 设置：语言、设备名（默认不是 `OrbDrop-Mac`）、端口、下载目录、开机自启（重启/注销后出现 autostart）。
6. 发现/配对/群聊/文件发送/文件夹发送/图片粘贴/剪贴板同步：与 Windows 或 Android 真机互测。
7. 文件树：本机共享、浏览 `/`、对端共享树、下载、打开、拖入文件、拖出到文件管理器（本机项与对端项）。
8. 对端项拖出/打开：大文件等待提示、暂存目录回收（24h）、自动写回对端。
9. 托盘「复制地址」：Wayland 上有 `wl-copy` / X11 上有 `xclip` 或 `xsel` 时能粘贴出来。
10. 自更新：AppImage 从同一 release 清单触发更新，重启后版本变化；deb 安装时提示需手动重装。
11. 日志位置：`~/.local/share/OrbDrop/logs/`；更新日志 `~/.local/share/OrbDrop/logs/update.log`。

需要用户提供/操作的只有：**Linux 真机（或 GitHub Actions 触发后的 artifact）**，以及上述
清单的失败现象与日志；无头 Xvfb / WSL2 + chroot 已完成构建、安装、基础交互与跨平台协议层
验证，但无法完全替代真实桌面合成器、托盘宿主和文件管理器。
