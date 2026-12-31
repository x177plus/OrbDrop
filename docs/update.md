# F-110 自更新与发行版发布

本文写两件事：**应用怎么更新自己**（桌面端覆盖 exe、安卓端拉起系统安装器），以及**版本怎么发出去**
（只往公开仓放 README / LICENSE / Release 产物与 `update.json`；源码同址公开 —— 见 §2 的口径说明）。

## 1. 为什么不用 `tauri-plugin-updater`

两条硬约束把它排除了：

1. **桌面端是单文件 exe**（`tauri build --no-bundle` 的产物，没有安装器）。官方插件在 Windows 上
   唯一的落地方式是"下载 NSIS/MSI、把它拉起来、自己退出"——我们没有安装包；要的是**用新 exe 覆盖
   当前 exe**。这件事必须自己写（见 §6）。
2. **镜像切换要按"快慢"判，不只是按状态码**。官方插件的 `endpoints` 是"第一个返回 2xx 且能解析的
   赢"，拉不出"连上了但只有几 B/s 就换"这个判断——而这正是本应用的网络现实（国内直连 github.com
   实测 connect 21 秒才失败）。

另外官方插件**不支持移动端**（plugins-workspace v2 的 README 平台表里 Android 是 `x`），安卓那一档
无论如何都得自己写。两端因此共用同一套 Rust 逻辑（`src-tauri/src/update/`），差别只在最后一步落地。

## 2. 发行形态与仓库布局

| 一个仓 | 两件事 |
| --- | --- |
| **源码** | 全部源码，含 `scripts/release.mjs`（发布流程） |
| **发布** | `README.md` / `LICENSE` / `CHANGELOG.md` / `update.json` + 每个 Release 的附件 |

**单仓**：发布与源码是**同一个仓库**（GitHub / Gitee 两个远端同址）。GitHub 的 `master` 是唯一的
开发历史，发布脚本在它上面追加提交、打 tag、push；Gitee 的 `master` 是一条**发布快照链**（见 §19），
不承载逐条开发提交。**新版本客户端（0.4.8 起）只依赖 GitHub**：清单地址是编译期常量里的两条
（GitHub 直连 Release 附件 `releases/latest/download/update.json` → `gh-proxy.com` 代理的同一条地址，
见 §4 / §5）；Gitee 只保留**过渡用的 `update.json`**（Gitee Release 唯一附件 +
`raw/master/update.json` 兜底），给 0.4.7 及更早的老客户端读清单，**不再上传安装包**（见 §21）——
所以**发布必须落在 `master` 分支**，根 `update.json` 是 GitHub 版（GitHub 直链优先），Gitee 快照
分支根的 `update.json` 是 Gitee 过渡版（gh-proxy 优先），两份清单除 mirrors 顺序外完全一致。
tag 分两套：发布的 `vX.Y.Z` 指向那次发布提交、Release 挂在它上面；源码侧的对应关系用
`src-vX.Y.Z`（0.0.1 / 0.0.2 的源码提交是 `0f4a760` / `8b4582a`），两套不撞名。
Gitee 侧只保留 `vX.Y.Z`，`src-vX.Y.Z` 只在 GitHub。

> **口径变更（2026-10-14 / 2026-10-20）**：本节原写「发布仓（公开）+ 源码仓（私有）」与「源码将来要
> 公开时，把源码推同一个仓（`main`）即可」，后来一版写「源码在 `main`、产物与清单在 `master`」。
> 现在只有一个仓：GitHub 的 `master` 是开发历史，Gitee 的 `master` 是发布快照链（§19）；本机不再有
> `../OrbDrop-releases` 这个目录。本文下方发布记录里的「发布仓 / 源码仓（私有）」字样是当时的事实，不回改。

产物三件：`orbdrop.exe`（Windows 单文件）、`app-universal-release.apk`、`app-arm64-release.apk`。
安卓两个包是因为 arm64 单包更小（14.6MB vs 50.7MB），而通用包兜住老机型与模拟器；客户端按本机架构
选（`update::android_key`）。

构建参数有个坑（实测踩过）：**通用包用 `tauri android build --apk`，arm64 包必须用
`--apk --split-per-abi`**。`--target aarch64` 只是限制 Rust 编哪个 ABI，APK 的 flavor 仍是
`universal` —— 那样会把通用包目录里的文件覆盖成 arm64 单包，于是清单里两个条目指向同一份
arm64 包，armv7/x86 的机器装上去只会得到 `INSTALL_FAILED_NO_MATCHING_ABIS`。发布脚本里这两条
命令与注释都写着这件事。

## 3. 信任链

清单（`update.json`）只靠 HTTPS 保护，所以**清单本身不可信**。真正决定"能不能装"的是：

- **桌面端**：产物上的 minisign 签名。私钥只在本机（`~/.tauri/orbdrop.key`），公钥编进二进制
  （`update::UPDATE_PUBKEY`）。清单被改也只能把用户导向一个**签不出名**的包，装不进来。
- **安卓端**：系统在安装那一刻校验包签名（包名相同、证书不同直接拒装），清单里的 sha256 只当
  传输完整性用。

两道都过才装：`sha256`（防传输损坏/换包）+ `sig`（防镜像或账号被拿去改清单）。校验实现在
`update::verify_file` / `verify_signature`，与 `tauri-plugin-updater` 自己那份**同一个 crate、
同一套调用**（`base64 解码 → minisign 文本 → Signature::decode → verify(.., allow_legacy=true)`）——
格式细节有夹具测试钉着（`src-tauri/tests/fixtures/`）。

> 私钥与安卓 keystore 都**不在仓库里**，必须各自离线备份：丢了 = 老用户再也收不到更新。

## 4. 更新清单

```json
{
  "version": "0.4.8", "versionCode": 4008, "notes": "…", "pubDate": "2026-12-31T00:00:00Z",
  "desktop": { "windows-x86_64": { "size": 0, "sha256": "…", "sig": "…",
                                   "mirrors": ["<GitHub 直链>", "<gh-proxy 代理链>"] } },
  "android": { "universal": { "size": 0, "sha256": "…",
                              "mirrors": ["<GitHub 直链>", "<gh-proxy 代理链>"] },
               "arm64-v8a": { "size": 0, "sha256": "…",
                              "mirrors": ["<GitHub 直链>", "<gh-proxy 代理链>"] } }
}
```

- **清单地址是编译期常量**（`update::MANIFEST_ENDPOINTS`），与版本无关（新版本客户端只认两条）：
  1. GitHub 直连：`https://github.com/x177plus/OrbDrop/releases/latest/download/update.json`
  2. gh-proxy 代理：`https://gh-proxy.com/https://github.com/x177plus/OrbDrop/releases/latest/download/update.json`
  - gh-proxy 链接的格式就是**前缀 + 原始 GitHub 直链**；`latest` 是别名，服务器 302 到当前最新
    那一版（`draft`/`prerelease` 不指）。实测 gh-proxy 可访问且支持 Range。
  - **Gitee 已从新客户端常量移除**：发布侧仍为 0.4.7 及更早客户端维护 Gitee 过渡清单
    （`releases/download/latest/update.json` 与 `raw/master/update.json`），客户端不再读它（见 §21）。
- **两份清单**：发布脚本生成两份，**除 mirrors 顺序外逐字段一致**（version / versionCode / notes /
  pubDate / size / sha256 / sig 等）：
  - **GitHub 版**（mirrors = `[GitHub 直链, gh-proxy]`）：写入 `master` 根 `update.json`，并作为
    GitHub Release 附件；GitHub 的 `latest` 别名指向它。
  - **Gitee 过渡版**（mirrors = `[gh-proxy, GitHub 直链]`，不含任何 `gitee.com` 产物链接）：写入
    Gitee 快照分支（`gitee-mirror` → Gitee `master`）根 `update.json`，并作为 Gitee Release 的
    **唯一附件** `update.json`；Gitee 上不再上传安装包。
  - 老客户端（≤0.4.7）的下载 mirrors 没有域名白名单（只要求 https），所以拿到 Gitee 过渡版清单后
    会用 gh-proxy 链接（失败再试 GitHub 直链）下载安装包；新客户端读 GitHub 版清单，以 GitHub 直连
    为先、gh-proxy 为备。
  - 发行版页上 `releases/download/v{ver}/update.json`（GitHub 附件）与 master 根 `update.json`
    是**同一份** GitHub 版文件；Gitee Release 的 `update.json` 附件与 Gitee 快照分支根 `update.json`
    是**同一份** Gitee 过渡版文件。
- **这些地址连的是公网域名，靠 reqwest 内置的公共 CA 列表校验**（`rustls-tls-webpki-roots-no-provider`）。
  到对端那一跳用指纹判身份、用不到信任库，但自更新只能走普通证书校验 —— 别把那条 reqwest 特性
  改回 `rustls-tls-no-provider`（= manual-roots = **空**信任库），出事的样子见 §13。
- **自更新跟随系统代理**：reqwest 开了 `system-proxy` 特性，Windows/macOS 的系统代理会作用于
  清单与安装包下载（国内直连 GitHub 时通时不通，代理是用户已有的兜底）。到对端的局域网 client
  在 `net::client_builder_with_trust` 里显式 `no_proxy()`，不会被系统代理劫走；改这一层时
  必须同时跑局域网配对/传输回归。
- **产物地址由清单给**，且钉住 tag（`releases/download/v0.4.8/...`）：老客户端不会因为新版本发布
  而下错包。两条镜像都指向同一份内容（GitHub 直链与其 gh-proxy 代理链）。
- `versionCode` 是安卓的安装门槛（`major*1000000 + minor*1000 + patch`，Tauri 的算法）。客户端在
  检查阶段就比对它，挡住"版本号涨了、versionCode 没涨"这种发布事故（真装下去系统只会报一句
  `INSTALL_FAILED_VERSION_DOWNGRADE`）。
- 地址策略：只放行 `https` 与**环回** `http`（本机演练台要 http）。清单里的地址是远端可控的字符串，
  这一关松了就等于允许别人把用户导到任意 http 源上。

## 5. 镜像策略：GitHub 直连优先，慢/挂就切 gh-proxy

顺序 = 清单里 `mirrors` 的顺序（GitHub 版清单写的是 GitHub 在前，Gitee 过渡版清单是 gh-proxy 在前）。
下载时逐条试，任一条"连不上 / 太慢 / 挂了"就换下一条：

| 关卡 | 值 | 管什么 |
| --- | --- | --- |
| 连接超时 | 3s | SYN 被吞（国内直连 GitHub 的常态） |
| 响应头超时 | 5s | **连上了但不回数据**（本机演练台上"挂起"那一档） |
| 首字节超时 | 5s | 同上，给 body 流的第一块 |
| 静默超时 | 10s | 传到一半卡住 |
| 速率下限 | 32 KB/s（10s 窗口） | "能下但只有几 B" |

每个清单地址是 8 秒总超时（几百字节的东西）；按 `MANIFEST_ENDPOINTS` 顺序逐条试（GitHub 直连 →
gh-proxy 代理），任一条成功即停。

换镜像时**从零重下**：镜像不保证支持 Range（Gitee 的历史发行版附件实测发 `Range: bytes=…` 回来
的是 `200` + 完整 `Content-Length`，没有 `Content-Range`；gh-proxy 实测支持 Range），跨镜像续传
没有意义 —— 两个地址是两份独立链路。

**镜像记忆**：成功的镜像主机名落盘在 `config.toml` 的 `updateMirror`，24 小时内优先用它。没有这条，
国内用户每次检查都要先白等一遍 GitHub 那条超时路径。每次成功（清单或安装包）都会**续期**——同一个
host 也续期，否则 24h 后清单虽从 gh-proxy 拿到，下载又会先试 GitHub。过期自动作废（挂上代理、
gh-proxy 抽风的场景能自己爬回来）。

清单与下载都会在**演练台**（`scripts/dev-mirror.mjs`）上实测三档：挂起（`--gh-hang`，模拟直连
GitHub 不通）、限速（`--gh-kbps` / `--proxy-kbps`，后者模拟 gh-proxy 慢）、正常。演练台的两个前缀
是本地模拟：`/gh/**` 与 `/proxy/**` 都映射到仓库根，`--local` 生成的本机 mirrors 是
`http://127.0.0.1:8788/gh/assets/...` 与 `/proxy/assets/...`，**不会**误写成真实的 `gh-proxy.com` 地址。

## 6. 桌面端：用新 exe 覆盖当前 exe

Windows 上**运行中的 exe 不能被写**（进程映像还映射着它，是共享冲突而非权限问题）。所以"覆盖自己"
必须由**别的进程**做，且我们不想多发一个更新器（那就不是单文件了）。做法是让**刚下好的新 exe 自己
当 helper**：

1. 旧进程把新 exe 下到 `%TEMP%\orbdrop-update-<版本>\orbdrop.exe`，校验 sha256 + 签名；
2. 旧进程带 `--orbdrop-apply-update --target <当前 exe> --pid <自己> --self <新 exe>` 把**新 exe**
   拉起来（它在临时目录里，与目标不是同一个文件），然后退出；
3. 新 exe 在 `main.rs` 一进门就识别这个参数并返回（**绝不能初始化 Tauri**：那会多一个托盘图标、
   还会和单实例锁打架），等旧进程退出 → 旧 exe 改名 `.old` → 把自己拷到目标路径 → 拉起目标 → 删
   `.old` 与临时目录。

失败也要能退回去：任一步失败就把 `.old` 还原成原路径并拉起**旧版本**——宁可停在旧版，也不能让用户
手里一个 exe 都没有。整个过程写 `<数据目录>/logs/update.log`（helper 阶段没有控制台，日志是唯一出口）。

**落地后依旧只有一个文件**：`.old` 与临时目录都是过渡态。helper 自己删不掉自己（它正跑在临时目录里、
`.old` 也可能还被占着），所以这两样由**下一次启动**的 `update::apply::cleanup_stale` 收掉。

数据不落在 exe 旁边（设置/日志/传输记录都在 `%LOCALAPPDATA%\OrbDrop`），覆盖 exe 不动用户数据；
开机自启注册的是 exe 路径，路径不变就照旧有效。

### 6.1 macOS：替换整个 `.app`

macOS 的更新单位是 `.app` 包（Info.plist、资源与签名都在里面），只换包内二进制会留下新旧混杂的包。
产物是通用包 zip（`ditto -c -k --keepParent`，保留符号链接与资源分叉）：

1. 下载 zip 到 `$TMPDIR/orbdrop-update-<版本>/`，校验 sha256 + minisign；
2. `ditto -x -k` 解压 → 写入 `/bin/sh` helper，参数是 `pid / 旧 .app / 新 .app / 日志`；
3. 父进程退出后，helper 把新包 `ditto` 到同卷 `.new` → `旧 .app` 改名 `.old` → 两次 `mv` 原子替换
   → `open` 新版本 → 删 `.old`；
4. 任何一步失败都把旧包改名回去并重新打开旧版本；日志同样写 `<数据目录>/logs/update.log`。

限制：必须放在可写位置（通常是 `/Applications`）；从 DMG / 下载目录直接运行会被 App Translocation
挡住（报错提示先拖进「应用程序」）。未签名/未公证的包首次运行需要右键「打开」。清单键是
`macos-universal`（客户端先找本机架构键，再退通用包），细节见 [`macos.md`](./macos.md) §5。

### 6.2 Linux：AppImage 原子替换 / deb 手动升级

Linux 的更新产物是 `OrbDrop_<版本>_linux_x86_64.AppImage`（有 minisign 签名，进清单
`desktop.linux-x86_64`）：

1. 下载 AppImage 到 `$TMPDIR/orbdrop-update-<版本>/orbdrop.AppImage`，校验 sha256 + minisign；
2. 写 `/bin/sh` helper（参数 `pid / 目标 / 新包 / 日志`），启动后父进程退出；
3. helper 等旧 pid 退出 → `cp` 到 `${target}.new` → `chmod 755` → `mv -f` 原子替换 →
   切到 `/` 后 `nohup` 拉起新版本 → 清理临时目录；
4. 任一步失败都清理 `.new` 并重新拉起旧版本，日志写 `<数据目录>/logs/update.log`。

目标优先级：`$APPIMAGE`（AppImage 运行时设置的原始文件路径）→ 可写的当前 exe。`.deb` 安装
（`/usr/bin/orbdrop`）没有写权限，会把状态置为错误并提示下载新版 `.deb` 重新安装，不会尝试
用 sudo 覆盖系统目录。细节见 [`linux.md`](./linux.md) §3。

## 7. 安卓端：下载 → 拉起系统安装器

安卓这一段没有静默安装这条路（非系统应用不给），标准姿势是：

1. Rust 侧照同一套逻辑选包、下载到应用私有目录 `updates/orbdrop-<版本>.apk`、校验 sha256；
2. 交给既有的 `FileOpenPlugin`（F-109）：`FileProvider` 的 `content://` + `application/vnd.android.package-archive`
   + `FLAG_GRANT_READ_URI_PERMISSION`，落到系统安装器上，用户确认一次。
   `REQUEST_INSTALL_PACKAGES` 已在清单里（它让 OrbDrop 出现在「安装未知应用」那张列表里），
   `file_paths.xml` 用的是 `root-path`，覆盖得到私有目录。

安装会**杀掉进程**（前台服务随之中断），这是系统行为，不是缺陷。

## 8. 界面

- 桌面端：设置面板的「版本与更新」一格（当前版本 + 检查更新 + 立即更新 + 进度条 + 状态文案）。
- 安卓端：设置页的「版本与更新」一节，同一个共用 store（`src/lib/stores/update.svelte.ts`）。
- 状态归后端、文案归 `types.ts` 的 `updateStatusText`（两端一份），进展靠 `update://state` 事件推
  **整份快照**（进度是高频事件，增量事件会让前端自己攒状态、迟早对不上）。
- 后台检查由后端一个调度循环负责（`update::init` 里的 `supervise`）：
  - 启动后 **8 秒**一次静默检查（跨进程 30 分钟内复用上次成功结论，重启循环不会反复打镜像）；
  - 运行期间每 **6 小时 ± 30 分钟**一次（托盘常驻 / 安卓前台服务可能几周不重启，只靠启动查会晚几天）；
  - 回到前台 / 用户再次拉起（安卓 `WindowEvent::Resumed`、桌面单实例、macOS `Reopen`）时，
    距上次成功 **≥1 小时**才查；
  - 静默检查失败按 **5 分钟 → 30 分钟 → 2 小时 → 6 小时**退避，成功一次归零。
  它失败不打扰用户（没网、被墙都是常态），只有用户手动点的那次才弹错误。后台那趟失败
  **不会**把已经查到的「有新版本」抹掉（气泡/角标/安装按钮都还在）。
- 调度用**墙钟**判定（`update.json` 里的 `lastSuccessMs`），不是 `Instant`：系统休眠/挂起期间
  单调时钟不前进，睡一晚醒来不能被当成"才过了一小时"。
- **它查到新版本时会主动弹一格**（2026-10-12 加的，见 §16；2026-10-19 补了应用内触发，见 §18）：
  桌面是右下角那组通知里的一条气泡 —— **后台检查（启动/周期/回前台）与用户手动检查都算**，
  检测到就自动把那组通知展开（用户之前收着铃铛也一样）。安卓是一张「发现新版本」底板
  （自动弹只限后台那趟），底栏「设置」上另挂一颗数字角标 `1`，按过「稍后」也照挂 ——
  底板不自动弹了，角标仍是指路的那条线索。桌面那条气泡与"等你确认"的通知同一个形状、
  同一个铃铛与角标。点下「立即更新」之后**同一格就地变成进度**，失败也留在那一格里（带「重试」）。
  按掉（「稍后」/关掉）= **这一版**不再自动弹（按版本落盘在 `update.json`，重启之后仍有效），
  手机底栏的角标照挂；更新的一版会重新弹；手动「检查更新」会清掉按掉的记录。
- **更新日志默认折叠**：所有出现说明的地方（桌面通知气泡 / 设置面板、手机底板 / 设置页）
  共用 `src/lib/components/UpdateNotes.svelte`，默认只露两行，点「查看完整更新日志」展开全文
  （短说明不放按钮）。
- **不发系统通知**（Windows toast / 安卓通知栏）：更新不是急事，应用自己那组通知位足够；
  用户没看着应用时，多一条系统级弹窗只是干扰。应用内提示在用户回到界面时才出现。
- 区分"后台自己查到的"与"用户要看的结果"靠快照里的 `silent`（`check(force = false)` 就是
  启动/周期/回前台那几趟）：用户自己点的那次已经有设置面板在显示，再弹一遍就是把同一件事说两次。
- 那一格的标题走 `types.ts` 的 `updateTitleText`（有新版本 / 正在更新到 / 更新失败），正文与状态行
  走 `updateStatusText` —— 与状态机同口径，**两端一份**（各写一份的话，"正在校验"迟早两处叫法不同）。

## 9. 发布流程

先升版本号并**提交**：`npm run bump -- 0.2.0`（同步 `package.json`、`tauri.conf.json`、
`Cargo.toml` 与 `package-lock.json` 根条目），再 `cd src-tauri && cargo check` 让 `Cargo.lock`
跟上；把功能改动、这次 bump 与文档一起提交完再发版。`release.mjs` 只提交 `update.json` +
`CHANGELOG.md` 并给 **HEAD** 打 tag —— 代码还在工作树里没提交时，tag 会指向旧代码，而产物却是
从工作树构建的。

```bash
# 推荐：推完发布准备提交后一条命令，macOS / Linux 产物由 GitHub Actions 构建并下载
node scripts/release.mjs --version 0.2.0 --notes "…" --ci-artifacts
# 可选：指定触发工作流的远端分支/标签（默认当前分支）与等待上限（默认 90 分钟）
node scripts/release.mjs --version 0.2.0 --notes "…" --ci-artifacts --ci-ref master --ci-timeout 90

# 仍支持手动传入产物（本机构建或从 Actions artifact 下载后传路径）
node scripts/release.mjs --version 0.2.0 --notes "…" \
  --macos-zip assets/v0.2.0/OrbDrop_0.2.0_macos_universal.app.zip \
  --macos-dmg assets/v0.2.0/OrbDrop_0.2.0_macos_universal.dmg \
  --linux-appimage assets/v0.2.0/OrbDrop_0.2.0_linux_x86_64.AppImage \
  --linux-deb assets/v0.2.0/OrbDrop_0.2.0_linux_x86_64.deb
# 本机演练：--local --skip-build（不联网、不 push），配套 `scripts/dev-mirror.mjs` 起镜像台
```

`--ci-artifacts` 通过 GitHub REST `workflow_dispatch` 按 `--ci-ref`（默认当前分支）触发
`macos.yml` 与 `linux.yml`，不需要再临时给工作流加 push 触发器、提交、跑完再 revert。它要求
本地 HEAD 已推送到 GitHub 且与 ref 指向同一提交（脚本先核对远端提交 SHA 与本地 HEAD，并核对
HEAD 里 `tauri.conf.json` 的版本与 `--version` 一致；工作流构建的是远端提交，不包含未提交改动）。
`--ci-artifacts` 不能与 `--local`、`--verify-only` 或四个手动产物参数混用。触发后脚本先在本机
构建 Windows exe 与两个 Android APK（`--skip-build` 可跳过），同时等待两个工作流（并行）完成，
再把 `orbdrop-macos` / `orbdrop-linux-x86_64` artifact 下载解压到 `assets/v<版本>/` 并核对
`SHA256SUMS.txt`，后续签名、生成清单、上传 Release 与回读校验和手动路径完全相同。工作流失败、
超时或缺少 artifact 时会给出运行页面 URL 与手动传四个路径的方法；已经推送过 tag 后失败可加
`--republish` 复用 tag / Release 重传。

构建工作流：`macos.yml` 使用 `macos-latest`（Apple Silicon runner，参照 0.4.3 已验证配置）编
universal 包，`linux.yml` 固定 `ubuntu-22.04`（glibc 2.35 基线）；两者都启用
`Swatinem/rust-cache@v2`（`workspaces: src-tauri -> target`、release cache key、
`cache-on-failure: true`）和 `timeout-minutes: 60`。0.4.6 在 `macos-15-intel` 上实测
45m38s、Linux 7m05s；0.4.3 的 `macos-latest` macOS job 为 25m20s（含排队约 5m）。

`ci.yml` 仍覆盖 PR、代码分支 push 与手动 `workflow_dispatch`；仅修改 `update.json` /
`CHANGELOG.md` 的发布提交（`release.mjs` 的 `Released vX` 提交）不再触发完整 Windows CI，
tag 推送也不重复跑（tag 指向的提交已作为分支 push 跑过同一套测试；需要时在 Actions 页面手动
`workflow_dispatch`）。PR 与代码 push 的门禁语义不变。

更新说明只来自 `--notes`（或 `scripts/release.local.json` 的 `notes`），它会进 `update.json`、
两个 Release 页面和 `CHANGELOG.md`。`CHANGELOG.md` 里的 `## 未发布` **不会自动改名**：把那段正文
作为 `--notes` 传入并从文件里删掉，否则发布后会同时留下 `## 未发布` 和 `## vX` 两段。
macOS 包用 `--macos-zip` / `--macos-dmg` 显式传入，Linux 包用 `--linux-appimage` / `--linux-deb`
显式传入；**非 `--ci-artifacts` 的正式发布这四项都必填**，缺任何一个 `release.mjs` 会直接拒绝
并提示可用 `--ci-artifacts` 或手动传入（`--local` 演练可省略）。AppImage 进清单
`desktop.linux-x86_64` 并签名；deb 与 macOS DMG 一样只作为 Release 附件。
别用 `--skip-build` 复用旧产物（APK 有内部版本校验，桌面 exe 没有）。每次发版都必须同时更新
`update.json` 里的 `desktop.windows-x86_64`、`desktop.macos-universal`、`desktop.linux-x86_64`、
`android.universal` 与 `android.arm64-v8a`；发布后的回读校验会核对这五个档位（0.4.2 及更早的
历史版本回读时不强制要求 Linux 档位）。v0.4.3 起 Linux x86_64 随版正式发布：AppImage 进清单
并同步官网 `linuxAppImage`，`.deb` 作为 Release 附件并同步官网 `linuxDeb`。

远端发布并回读校验通过后，`release.mjs` 会顺手把清单里的版本号、发布日期与下载数据（文件名 /
大小 / SHA-256 / GitHub 直链与 gh-proxy 链接）写进官网仓库的 `src/data/release.json`，只提交这一个
文件并推送到官网 `main`，由 Vercel 自动部署；官网的文案、FAQ 与截图不自动改。官网仓库路径默认
`../../_websites/orbdrop`，可在 `scripts/release.local.json` 用 `website.repoPath` / `remote` / `branch`
改，或用环境变量 `ORBDROP_WEBSITE_DIR`；仓库不存在时只提示跳过。补同步单独执行
`npm run sync:website`（`--dry-run` 只检查，`--no-push` 不推送）。首次把官网仓库建好时，可以先用
`npm run sync:website` 写入当前 `update.json` 对应的 `release.json`。

`release.json` 的产物字段契约（0.4.8 起，官网展示代码由官网仓库单独适配）：

```json
{
  "version": "0.4.8",
  "released": "2026-12-31",
  "artifacts": {
    "windowsX64": {
      "name": "OrbDrop_0.4.8_windows_x64.exe",
      "size": 22163968,
      "sha256": "…",
      "github": "https://github.com/x177plus/OrbDrop/releases/download/v0.4.8/OrbDrop_0.4.8_windows_x64.exe",
      "proxy": "https://gh-proxy.com/https://github.com/x177plus/OrbDrop/releases/download/v0.4.8/OrbDrop_0.4.8_windows_x64.exe"
    }
  }
}
```

- 每个产物字段由 `github` + `gitee` 改为 `github` + `proxy`（`proxy` 恒等于 `https://gh-proxy.com/`
  + `github` 链接）；不再写 `gitee` 字段。`androidArm64` / `androidUniversal` / `macosUniversal` /
  `linuxAppImage` 直接取自清单；`macosDmg` / `linuxDeb` 按对应清单镜像换扩展名（`.app.zip` → `.dmg`、
  `.AppImage` → `.deb`）得到同样的 `github` + `proxy` 两条链接，大小与 sha256 取本地文件。
- 清单里缺 GitHub 直链或 gh-proxy 链接、或两者不对应时，同步脚本会直接报错，不写半成品数据。

远端模式要两个 token 调 API：**先读环境变量**（`GITHUB_TOKEN` / `GITEE_TOKEN`），**没有就读
`scripts/release.local.env`**（已 gitignore，一行一个 `KEY=VALUE`，模板里写了去哪申请与要勾的权限；
整体换路径用 `ORBDROP_RELEASE_SECRETS`）。脚本只会 `git add` 清单与 `CHANGELOG.md` 两处 ——
本仓工作树里常年有源码改动，它们不会被卷进 `Released vX` 那个提交；token 只给这一个仓的写权限就够。
`--ci-artifacts` 还要求 `GITHUB_TOKEN` 有触发 Actions 工作流的权限（fine-grained token 需
Actions 读写；classic token 需 `repo`，要改工作流文件另需 `workflow`）；缺权限时 dispatch 返回
HTTP 403 并提示，不会触发任何工作流，可先按手动路径传四个产物。
随时复核某个已发布的版本：`node scripts/release.mjs --verify-only --version 0.4.8`（只读远端，
不构建、不 push、不调 API）。新形态版本会分别核验 GitHub 版清单（GitHub 直连 + gh-proxy 两个清单
地址）、Gitee 过渡清单（Release 附件 + `raw/master/update.json`），校验两份清单除 mirrors 外逐字段
一致、Gitee 过渡版不含 `gitee.com` 产物链接，并检查清单里的全部镜像 URL（GitHub 直链与 gh-proxy，
Range 探测）可访问；不会再校验任何 Gitee 安装包镜像。0.4.7 及更早版本 `--verify-only` 仍按旧形态
（GitHub + Gitee 两条产物镜像）校验。

**同版本重发**（版本号不动、**产物必须换掉**的那种补发 —— 比如发布之后才发现客户端有缺陷）：
`node scripts/release.mjs --version 0.0.1 --republish --notes "…"`。它与普通发布的差别只有两处，
都跟"这一版已经存在"有关：

- **仓库里的 tag 不新建、也不移动**：只往本仓 `master` 上追加一个提交（`update.json` 与 `CHANGELOG.md`
  变了）。于是 tag 指向的那次提交与 Release 的附件不再一致 —— 客户端读的是清单（新客户端读 GitHub
  Release 附件里的 GitHub 版清单，经直连或 gh-proxy；老客户端读 Gitee Release 附件里的 Gitee 过渡
  清单，Gitee 分支上的仓库文件只作兜底），这些地方都是新的；只有"拿 git 去核对 tag 内容"的场合
  要知道这一层。
- **Release 是复用的**：GitHub 先 `DELETE` 掉旧附件再传新的（不删的话同名附件会 422）；Gitee 直接
  删掉整个 Release（连同附件）再建一个同 tag 的，并且只上传 Gitee 过渡版 `update.json`。**这是脚本
  唯一会删远端东西的地方**，只在显式给了 `--republish` 时才发生。

注意它**解决不了"已装的旧客户端"**：客户端拿去和本机版本比的是清单里的版本号，同版本重发之后
0.0.1 的客户端只会说"已是最新版"。重发的作用是"让**新装**的人拿到修好的包"（本机与真机重装、
README/发行版页的下载链接）；要让老客户端自己升上来，只能发一个更高的版本号。

回读校验里 **任何"本机够不着"只报警告、不算失败**：发布是从你本机发起的，而国内直连 github.com
时通时不通（实测同一条命令上一秒 200、下一秒 connect timeout），Gitee raw 的 CDN 也可能被按 SNI
重置——那说明这台机器此刻的网络不通，不是发布发错了。HTTP 层的问题（404、版本对不上）照旧硬失败。
回读校验的清单请求 15s 超时、资产请求 12s 超时并以 4 路并发检查；同一域名第一次网络失败后，
该域后续地址直接跳过并列出待人工确认的 URL，不再每条白等 60s。
GitHub/Gitee 的 GET/PATCH/DELETE API 请求遇到网络失败或 408/425/429/5xx 会自动重试（最多 3 次）；
建 Release 与上传附件（POST）不自动重放，请求失败时会提示先确认远端状态，再用 `--republish`
复用 / 重建 Release 重传。

**Gitee 只保留最新版本且只挂过渡 update.json**：GitHub 保留完整历史与全部安装包附件，Gitee Release
只保留最新一版的 `update.json`（Gitee 过渡版），不再上传安装包。每次远端发布在本次 `update.json`
上传成功后，`scripts/release.mjs` 会自动删除 Gitee 上除本次 Release 以外的所有旧 Release（连同附件，
顺带清掉历史大附件）；清理失败只告警并提示到 Gitee 网页手工删除，不影响本次发布结果。Gitee 的快照
分支与 tag 仍按 §19 保留，分支根 `update.json` 会替换为 Gitee 过渡版，用于 `raw/master/update.json`
兜底与源快照，不占附件配额。Gitee 的单附件 ≤100MB / 仓库总量 ≤1GB 配额检查已随安装包上传一并移除
（现在只传几 KB 的清单；历史残留附件由旧 Release 清理顺带释放）。

脚本反而会拦住几类"发错包"：产物不存在、产物是空的，以及 **APK 里烙的 versionCode/versionName 与清单要写的不一致**（最常见的事故就是忘了 bump）。产物 mtime 只当**提示**不当把关：增量构建在输入没变时本来就不会重写输出（cargo 判定 crate 无事可做、Gradle 判定打包任务 up-to-date，字节相同的产物连 mtime 都不动），拿它当失败条件会误伤 —— 实测撞过一次，那次两个 APK 确实是当前源码编出来的。

Gitee 的公开仓需人工审核，审核期仓库"仅限成员访问"——所以首版发布前先把仓建好过审，GitHub 那条路
同时存在。

## 10. 本机演练记录（2026-10-09）

桌面端在**本机镜像台**上跑通了整条链路，用的是"已装 0.0.1 → 更新到 0.0.2"的真实进程：

| 场景 | 做法 | 结果 |
| --- | --- | --- |
| 基本自替换 | `update.json` 指向本机镜像，0.0.1 实例启动 → 检查 → 下载 → 校验 → helper 覆盖 → 重启 | 1.2s 原进程退出；覆盖后 `orbdrop.exe` 与更新包**逐字节相同**（13692416 → 13692452 字节） |
| GitHub 挂起 | `dev-mirror --gh-hang`（只收请求、永不回数据） | 5 秒判死 → 换代理档（现在的 `/proxy`）→ 8.4s 完成覆盖 |
| GitHub 慢 | `--gh-kbps 5` | 10 秒窗口实测 5.7 KB/s < 32 KB/s → 换代理档 → 14.1s 完成覆盖 |
| 两条都坏 | `--gh-hang --proxy-kbps 5` | "所有镜像都没下成"，**不覆盖**、进程留在旧版本（安装文件哈希未变） |
| 包体篡改（sha256 不符） | 改包体、清单不动 | 拒装：`sha256 对不上（清单 … ≠ 实际 …）` |
| 包体篡改（sha256 对齐、签名过期） | 清单的 sha256/size 改成新值、签名仍是旧包的 | 拒装：`签名校验不过：The signature verification failed` |
| 界面接线 | 桌面设置面板在真实浏览器 + 打桩 IPC（`__TAURI_INTERNALS__`）里跑 | 渲染出「当前 v0.0.1 / 检查更新 / 立即更新 / 有新版 v0.0.2 · 13.1 MB」，点「检查更新」发出 `update_check`、点「立即更新」发出 `update_apply` |
| 单元测试 | `cargo test --lib update::` | 8 项全过（含 `tauri signer sign` 产物能被我们的校验器认下、篡改必拒、地址策略、版本解析） |
| 发布流程 | `node scripts/release.mjs --local --skip-build --version 0.0.1` | 三个产物（exe 13.06MB / 通用包 50.71MB / arm64 14.59MB）与清单一次落盘，清单里的 size/sha256 与磁盘文件逐项一致 |

安卓端（真机，手机乙 / arm64-v8a）：

| 场景 | 做法 | 结果 |
| --- | --- | --- |
| 装新版本 | 先卸载旧的 0.1.0（versionCode 1000），再装 0.0.1 | 卸载前装不上（系统拒降级），卸载后 `versionCode=1 / versionName=0.0.1` ✓ |
| 起来 | `am start` 后看进程与前台服务 | 进程在、`OrbDropService` `isForeground=true` ✓ |

**没能在设备上自动验完的一步**：清单地址是编译期常量，而两个仓库还没建，所以设备上跑不了"检查到
新版本 → 下载 → 拉起系统安装器"这一段；而且 WebView 的内容不进 Android 的无障碍树，脚本也没法替
用户点那颗「下载并安装」。仓库建好之后的第一次真机验证就是：手机上点一次「检查更新 → 下载并安装」，
确认走到系统安装器（见 §11 第 6 条）。

**演练抓到并修掉的真问题**：`--gh-hang` 那一档最初把整个更新**永久卡死**——只在 body 流上加了首字节
超时，而 `send()` 等响应头那一步没人管（对方建好连接、收下请求、什么都不回）。现在等响应头与等第一块
数据共用同一个 5 秒超时（见 §5 的表）。没有这一条，"GitHub 连上了但不回数据"的用户会卡在"正在下载"
上永远不动。

## 11. 验收清单（改更新链路时重跑）

1. `node scripts/release.mjs --local --skip-build --version <版本>`：本机发布一次，拿到镜像台命令；
   根 `update.json` 是 GitHub 版（本机 `/gh` → `/proxy`），`assets/v<版本>/update.gitee.json` 是
   Gitee 过渡版（`/proxy` → `/gh`）。
2. `node scripts/dev-mirror.mjs --port 8788 --gh-hang --proxy-kbps 0`：起镜像台（默认伺服本仓根的 `assets/`）。
3. 桌面：把上一版 exe 放到一个临时目录、按 §10 的方式启动它（`ORBDROP_UPDATE_MANIFEST` 指向
   `/manifest.json`、`ORBDROP_ALLOW_MULTI=1`、`ORBDROP_DATA_DIR` 指到临时目录），点界面上的
   「立即更新」；确认 exe 被换掉、重启后版本变了、`<数据目录>/logs/update.log` 里有 helper 的记录。
4. 重跑 §10 的镜像三档（`--gh-hang` / `--gh-kbps 5` / 两者都坏）：该成功的成功，该失败的一次都不装。
5. `cargo test --lib update::`：签名、地址策略（含 gh-proxy https 链接）、调度、清单端点与 `update.json`
   的回归。**联网的那条另跑**：`cargo test --lib update:: -- --ignored`
   （`manifest_endpoints_really_load_over_https` —— 用客户端自己的 reqwest 拿一遍编译期那两条清单
   地址（GitHub 直连与 gh-proxy），钉住 §13 那个信任库；至少一条通就算过，失败的会打印在输出里）。
   这一条现在还会顺便验证 reqwest 的 `system-proxy`：本机开着系统代理时，失败原因从直连的
   `os error 10054` 变成代理链路上的 `tls handshake eof`。
6. 安卓：`npm run tauri -- android build --apk`（通用包）与 `--apk --split-per-abi`（arm64 包）→ 装到
   设备上确认能起来（旧的 versionCode 更大时要先卸载）；清单地址与仓库建好后，在手机上点一次
   「检查更新 → 下载并安装」，确认走到系统安装器。
7. `node scripts/release.mjs --verify-only --version <版本>`：随时复核已发布的那一版（只读远端）：
   新版本分别校验 GitHub 版清单、gh-proxy 清单、Gitee 过渡清单与清单里全部 GitHub 直链/gh-proxy
   镜像；旧版本（≤0.4.7）按旧形态校验。
8. 主动提示那一格（§16 / §18）：清单版本**高于**本机时，桌面右下角要自己多出一条「有新版本」气泡
   （后台静默检查与手动「检查更新」两条路都要出现；铃铛收着时要自动展开）、悬浮球角标 +1；手机
   前台静默检查弹「发现新版本」底板，底栏「设置」上挂数字角标 `1`（按掉「稍后」后角标仍在）。
   清单版本**等于**本机时一格都不该出现。点「立即更新」之后同一格要变成进度、失败要留在那一格
   里（打桩包的 sha256 必然对不上，正好当失败那一档的反例）。整套流程**不应触发系统通知**
   （Windows toast / 安卓通知栏），也不新增系统通知渠道。
9. 调度（§20）：`ORBDROP_UPDATE_INTERVAL_SECS=15` + 临时数据目录起客户端，日志应每 ~15 秒出现
   「下一次更新检查已排好」、镜像台每次都有 GET；把清单地址指到死端口后第一条退避应为 5 分钟，
   重启后已恢复的 `available` 不被后台失败抹掉（`update.json` 不变）。

## 12. 首次真实发布（2026-10-10）

`node scripts/release.mjs --version 0.0.1`（远端模式）跑通，两个平台都上线：

- GitHub Release `#408765799`（`draft=false` / `prerelease=false`，`latest` 别名可用）与 Gitee
  Release `#1194710`，各 4 个附件：`orbdrop.exe` 13.82MB、通用包 53.17MB、arm64 包 15.30MB、
  `update.json`。
- 发布仓：`master` 上两个提交（骨架 + `Released v0.0.1`），tag `v0.0.1` 推到两个远端。
- **独立核验**（不信脚本自己的输出）：Gitee 侧三个产物下载回来与本地**逐字节相同**（sha256 一致）、
  仓库根的 `update.json` 与本地清单逐字段一致；GitHub 侧用 `api.github.com` 核对 Release 与四个附件体积。
- 这台机器到 github.com 的下载域名时通时不通（Gitee 那几条全 200；GitHub 三条里一条 206、两条超时）
  —— 这正是客户端"GitHub 优先、失败/太慢切 Gitee"存在的理由。

首次真跑远端发布还修掉两个**只有真跑才会暴露**的脚本缺陷（都已修，注释留在代码里）：

1. `githubHeaders` / `ctypeOf` 用 `const` 箭头定义在调用点**之后** —— ESM 里 `const` 不提升，
   `publishGithub()` 一进去就 `ReferenceError`。现在全改成函数声明。
2. 产物守卫拿 mtime 当失败条件：**增量构建在输入没变时本来就不会重写输出**（cargo 判定无事可做、
   Gradle 判定打包任务 up-to-date），于是"包确实是当前源码编的"也被判成旧包。现在 mtime 只当提示，
   真正的把关是 APK 内部 versionCode/versionName 与清单一致。

## 13. https 清单这条路走过一次真机（2026-10-10）

**0.0.1 发出去的两端，检查更新一条地址都拿不到**，界面上只有一句：

```
所有清单地址都拿不到更新信息（https://github.com/x177plus/OrbDrop/releases/latest/download/update.json：
error sending request for url (…)：client error (Connect)：tcp connect error：deadline has elapsed；
https://gitee.com/x177plus/OrbDrop/raw/master/update.json：
error sending request for url (…)：client error (Connect)：invalid peer certificate: UnknownIssuer）
```

两条都失败，但**原因不是同一个**，而且 Gitee 那条根本不是网络问题：

- **Gitee：`invalid peer certificate: UnknownIssuer`**。`reqwest` 是按 `rustls-tls-no-provider`
  （= manual-roots）编的，**信任库是空的**。到对端那一跳（`net::client_builder`）自带 pinning
  校验器、用不到信任库，所以整条内网链路一直是好的；而自更新这两条清单地址连的是**公网域名**，
  只能走普通证书校验 —— 于是每条 https 都在握手这一步死掉。改成 reqwest 的
  `rustls-tls-webpki-roots-no-provider` 后修复（默认 `Client::builder()` 带上内置的公共 CA 列表；
  带 `-no-provider` 的那个变体才不会顺带把 quinn 一族解进 `Cargo.lock`）。同时也挡掉了
  "设备上装个根证书就能 MITM 更新"。
- **GitHub：`tcp connect error … deadline has elapsed`**。3 秒连接超时按设计走完（国内直连
  github.com 的常态），切 Gitee —— 切过去撞上上面那条。

**为什么之前三次演练都没抓到**：本机镜像台是**明文 http**（`http://127.0.0.1:8788/manifest.json`），
§10 那三档镜像行为演练全跑在明文上（明文不碰证书，所以对这条缺陷完全免疫）；发布侧的回读核验用的是
`curl`，走的是系统信任库，不是客户端那条路。结论写进验收清单：**§11 第 6 条那句"点一次检查更新"
是这条路上唯一有效的验证**，别用明文镜像台替代它。

同一趟还修掉了**报错本身**：`reqwest::Error` 的 `Display` 只有一句 `error sending request for url`，
真因全挂在 `source()` 链上，客户端原先直接 `to_string()` —— 所以连 `UnknownIssuer` 都看不见。
现在 `update::err_chain()` 把整条链拼进错误信息（清单与下载两条路都用它）。

**影响面（必须知道）**：**发出去了的** 0.0.1（exe 与两个 APK）都带着这个缺陷，它们**无法从应用内更新** ——
发布 0.0.2 解决不了已装 0.0.1 的用户，README/发行版页手动下一次装上是唯一的路。0.0.1 的清单里
`version` 又正好等于本机版本，所以修好之后的第一台 0.0.1 客户端也只会报"已是最新版"：这条链路
只能用**更高的版本号**验。

**补发记录（2026-10-10，同版本重发）**：用 `--republish` 把修好的 0.0.1 重发了一遍 ——
GitHub Release `#408765799`（复用，四个附件先删后传）、Gitee Release `#1195098`（旧的 `#1194710`
删掉重建），发布仓 `master` 前进一个提交 `2459e41`（**tag `v0.0.1` 不动**，仍指向 `bf6537e`）。
独立核验（不信脚本自己的输出）：

- Gitee 三个附件下载回来与本地构建产物**逐字节相同**，且与清单里的 sha256/大小逐项一致；
- GitHub 侧用 `api.github.com` 读四项附件的体积与**服务端算的 sha256 digest**，与清单逐项一致；
- 仓库根 `update.json`（Gitee raw 那条路）与本地清单**逐字段一致**；
- 两个安卓包与**两台真机上跑的那份 APK**哈希相同（arm64 `0a9f0014…46d947`）—— 真机验过的那一份
  就是发出去的那一份。

于是"新装的人拿到修好的 0.0.1"，而"已经装着旧 0.0.1 的人"仍需手动装一次（同版本号重发不会让
客户端认为自己有更新）。

## 14. 还没被真实验证过的那一格

**安卓端"检查到新版本 → 下载 → 拉起系统安装器"**：需要一台装着**更低版本**的真机。0.0.2 已经发出去
（见 §15），清单地址两端都可读（本机侧核验过），缺的只是设备上那一下：

- 装一个 0.0.1 的 APK（或在 0.0.2 上改清单地址指到本机镜像台重建 APK —— 但那条是明文 http，
  验不了 §13 那个信任库，只能验"下载 → 拉起系统安装器"那一段）；
- 在手机上点一次「检查更新 → 下载并安装」，确认走到系统安装器（§11 第 6 条）。

**桌面端同理**：0.0.1 的桌面端因为 §13 那个缺陷升不上来，所以"0.0.1 应用内升到 0.0.2"这条路
在真机上也没被走过 —— 本机镜像演练（§10）验的是同一套代码，清单地址那条路现在有了 §15 的核验。

## 15. 0.0.2 发布记录（2026-10-12）

产物先手动构建（`tauri build --no-bundle` → `tauri android build --apk` → `--apk --split-per-abi`），
再跑 `node scripts/release.mjs --version 0.0.2 --skip-build --notes "…"`（签名 → 清单 → 落发布仓 →
commit/tag/push → 建 Release 传附件 → 回读校验）。两个平台都上线：

- GitHub Release `#410149067`（`draft=false` / `prerelease=false`，`latest` 可用）、Gitee Release
  `#1199061`，各 4 个附件：`orbdrop.exe` 13.26MB、通用包 23.91MB、arm64 包 7.79MB、`update.json`。
  （0.0.1 那两个包是 53.17MB / 15.30MB —— 这一版安卓原生库改压缩存储，体积约减半。）
- 发布仓 `master` 前进一个提交 `24ee755`，tag `v0.0.2` 推到两个远端；源码仓（私有）同步提交
  `8b4582a` 并打同名 tag —— 这一份就是 0.0.2 各平台二进制的源码。
- 版本号四件套对齐：`package.json` / `package-lock.json` / `tauri.conf.json` / `Cargo.toml` 都是
  0.0.2，`Cargo.lock` 随构建同步；exe 的 `FileVersion` 与两个 APK 的 `versionName`/`versionCode`
  （`0.0.2` / `2`）都在构建产物里核过。

**独立核验（不信脚本自己的输出）**：

- GitHub 侧用 `api.github.com` 读三个附件的体积与**服务端算的 sha256 digest**，与清单逐项一致；
  `update.json` 附件的字节与发布仓根目录那份**逐字段一致**（两条清单地址指向同一份内容）。
- Gitee raw 的 `update.json` 与本地清单逐字段一致；三个附件下载回来与本地构建产物**逐字节相同**。
- 把发出去的 `orbdrop.exe`（从 Gitee 下载）喂给**客户端自己的** `update::verify_file`：sha256 与
  minisign（公钥 `UPDATE_PUBKEY` 编在二进制里）都过 —— 本仓第一次拿真实产物走完整条校验链。
- `cargo test --lib update:: -- --ignored`：Gitee 那条清单地址被**客户端自己的 reqwest** 拿到了
  （GitHub 那条本机连不上，按设计不判失败）—— §13 那个空信任库的缺陷，在这一版上验过是修好的。
- 夹具 `tests/fixtures/release-update.json` 换成 0.0.2 这份**真实发布清单**（原先那份是 `--local`
  演练产物）：接缝测试自此钉的是"发出去的那份清单能被客户端解析、地址策略放行"。

**同版本重发（2026-10-12）**：0.0.2 发出之后又加了"启动时的静默检查查到新版要主动弹一格"（§16），
用 `--republish` 把产物换掉、**版本号不动**：

- **发布仓** `master` 前进一个提交 `ee8b507`（tag `v0.0.2` 不动，仍指向 `24ee755`）；**源码仓**的改动
  是提交 `34e9751`（源仓那个 tag `v0.0.2` 同样不动，仍指向 `8b4582a` —— 源仓 tag 自此不再与发出去的
  二进制一一对应，取舍见 §13）。
- **GitHub 复用** Release `#410149067`（四个附件先 DELETE 再传）；**Gitee 重建** —— 旧的 `#1199061`
  连同附件删掉、换成 `#1199193`。两边的四个附件与仓库根清单都换成新的这一份。
- 三个产物的 sha256：`orbdrop.exe` `54f3b254…`、通用包 `a009e1bf…`、arm64 包 `c0e2a205…`
  （**与第一批不同**：0.0.2 首发那一份是 `5391b24e…` / `42fe51cb…` / `02b93979…`）。
- 独立核验照跑：GitHub 侧 API 报的体积与**服务端算的 digest** 与清单逐项一致（其中两份还把 CDN 上的
  字节拉回来逐字节对过，arm64 那一份这次本机连不上那个 CDN，用 Gitee 侧同内容的产物兜住）；
  GitHub 的 `update.json` 附件与发布仓根目录那份**逐字节相同**；Gitee 三个附件下载回来与本地构建
  产物逐字节相同。
- 把重发后的 `orbdrop.exe`（从 Gitee 下载）喂给客户端自己的 `update::verify_file`：sha256 与 minisign
  都过；夹具 `tests/fixtures/release-update.json` 同步换成这份重发后的清单（`update::` 10 项全过）。

## 16. 启动时的静默检查发现新版会主动弹一格（2026-10-12）

原话是"每次启动静默检测一次版本，要更新就弹通知提示"。§8 那次静默检查本来就在跑，缺的是"查到了
有人告诉用户"——原先它只把阶段推成 `available`，而那个阶段**只有打开设置面板才看得见**。

改法（两端各用自己那套通知位，状态与文案仍是同一份）：

- 后端快照多一个 `silent`（`check(force = false)` 添真，见 `update::UpdateState`）：界面靠它区分
  "后台自己查到的"与"用户要看的结果"——用户自己点的那次已经有设置面板在显示，不该再弹一遍。
- 共用 store（`src/lib/stores/update.svelte.ts`）多三个出口：`updatePrompt()`（该不该主动弹）、
  `updateTask()`（那一格此刻该不该占位：提示，或点过「立即更新」之后的进度/失败）、
  `dismissUpdatePrompt()`（按掉了，本次运行不再自动弹；下次启动是另一个进程，重新查、重新弹）。
- 桌面：那一格就是右下角通知组里的一条气泡（排在"等你确认"那一档，见 `src/App.svelte`），并进
  同一个铃铛与悬浮球角标 —— 面板收着时那颗黄标是当时唯一还看得见的提示（2026-10-19 起手动检查
  也会进这一格、并自动展开通知组，见 §18；仍然不发系统通知）。
- 安卓：启动起就订阅 `update://state`（原先只有设置页挂载才订阅），`updatePrompt()` 一非空就开一张
  「发现新版本」底板（`src/mobile/sheets/UpdateSheet.svelte`）；**只在没有别的底板时弹** ——
  配对邀请只有 60 秒，它优先，等它关掉这张会自己补上。

校验（都不信"看起来对"）：

- `cargo test --lib update::`：9 项全过（含这一改之后的编译）。
- `npm run check`：svelte-check 141 文件 0 错。
- **移动端界面在真实 Chromium 里跑**（`npm run dev:mobile` + 一份 `window.__TAURI_INTERNALS__`
  打桩 IPC，事件由打桩的 `__OD_EMIT__` 按真实回调形状 `{event, id, payload}` 派发）：idle 不弹；
  `silent:true` + `available` → 弹出「有新版本 v0.0.3 / v0.0.3 · 8.0 MB」+ 稍后/下载并安装；
  点「下载并安装」发出 `update_apply`，收到 downloading 快照后**同一张板**变进度
  （"正在从 gitee.com 下载 3.0 MB / 8.0 MB"、进度条 38%），收到 error 快照后变「更新失败 +
  关闭/重试」；按掉之后再来一份 `silent:true` 不再弹；`silent:false`（用户自己点的那次）
  **从不弹**；配对邀请那张板开着时不抢位置、它关掉之后补上。全程 0 报错。
- **真桌面端**（`tauri dev` + `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9222`，
  CDP 挂上真 webview 读 DOM）：`ORBDROP_UPDATE_MANIFEST` 指向本机一份打桩清单（0.0.3）→ 起来 8 秒后
  右下角自己多出「有新版本 v0.0.3 · 20 B · 本机演练…」+ 稍后/立即更新，悬浮球角标 `1`；点「立即更新」
  → **真下载** 20 B → 校验拒装 → **同一格**变「更新失败：sha256 对不上（清单 0000… ≠ 实际 6bc1…）」
  + 知道了/重试；清单换成 0.0.2（等于本机版本）→ 一格都不出现、角标 `0`。两次都是 0 报错。
- 演练抓到一个真问题：失败之后那一格右上角还写着 `100%`（百分比原先只按"有没有 size"画）——
  现在只在 downloading/verifying 两档报百分比，其余报"要下多大"。

## 17. 单仓化与 0.0.3 发布记录（2026-10-19）

**单仓化**（取消 `../OrbDrop-releases`）：发布与源码合到**同一个仓、同一个分支 `master`**，两个远端
（GitHub / Gitee）同址。并入方式是把发布仓的历史**合并**进 master（`git merge --allow-unrelated-histories
releases/master`；冲突只有 `README.md` 与 `.gitignore`，都取本仓版本），所以发布仓那 7 个提交与
`v0.0.1` / `v0.0.2` 两个 tag 都还在、**没有 force push**；源码侧的对应关系统一用 `src-vX.Y.Z`
（`v0.0.2` → `8b4582a`）。构建产物 `dist/`、`dist-mobile/` 与演练缓存 `assets/` 不进库；
`update.json` 与 `CHANGELOG.md` 落在仓库根，后者由发布脚本自己维护。

**发布**：`node scripts/release.mjs --version 0.0.3 --notes "…"` 一次跑完（构建 → 签名 → 清单 → 提交
`7152f1a` + tag `v0.0.3` → 推两个远端 → 建 Release → 回读）。

- GitHub Release `#416841298`（`v0.0.3`）：`orbdrop.exe` 16,179,200 B、通用包 27,830,179 B、
  arm64 包 8,851,243 B、`update.json` 3,749 B。
- Gitee Release `#1217281`：同样四个附件（Gitee 侧累计附件约 174 MB）。
- 三个产物的 sha256：`orbdrop.exe` `143c081a…`、通用包 `205316f9…`、arm64 包 `21f56174…`。
- 核验：Gitee `raw/master/update.json` HTTP 200、`version 0.0.3 / versionCode 3`，清单里的 exe
  sha256 与本机 `target/release/orbdrop.exe` 现算的一致；GitHub 侧走 API 看到的四个附件体积与 Gitee
  那份清单逐项对上。
- **本机网络如实记一条**：这台机器到 `github.com` 的**下载**路径（`releases/latest/download/*` 与附件
  CDN）会 connect timeout，而走 `api.github.com` 的**上传**是通的 —— 所以 `--verify-only` 里 GitHub 那
  几条"够不着"只是本机出口的问题；客户端在这台机器上会按设计退到 Gitee 那条清单。

## 18. 发现新版本时的应用内提示（2026-10-19）

原话是"检测到新版本的时候有通知提示"。§16 的主动提示在**应用界面里**（桌面右下角气泡 /
安卓底板），这一节把触发条件放宽，并补上手机底栏的角标；**刻意不发系统通知** —— 更新不是急事，
Windows toast / 安卓通知栏只会在用户做别的事时多打断一次，应用自己的通知位已经够用。

改法：

- **桌面**：右下角那格（`updateTask()`）不再要求 `silent` —— 启动静默检查与用户手动检查发现的
  `available` 都进通知组；`checkUpdate(force = true)` 会清掉之前的「稍后」（用户明确想看结果），
  `App.svelte` 的 effect 在 `available` 一出现时把铃铛那组通知展开。
- **手机**：底栏「设置」新增数字角标（`updateBadge()`）：只看 `phase === 'available'`，
  **不看 `silent`、也不看 `dismissed`** —— 按过「稍后」只是不再自动弹底板，角标照样指路。
  「发现新版本」底板仍只由启动静默检查自动弹；手动检查的结论就在设置页「版本与更新」里。
- **不做**：不注册 `tauri-plugin-notification`，不在 Kotlin 侧新增更新渠道 / `notifyUpdate`，
  也不在 `update::check` 里发任何系统级通知。原先试用过的那一层已完整撤掉。

验证：

- `cargo check --all-targets`：通过；`cargo test --lib update::`：9 通过 / 1 忽略（联网那条；
  系统通知的正文测试随那一层一起删掉了）。
- `npm run check`：150 文件 0 错；`npm run build` 与 `npm run build:mobile`：通过。
- Android Kotlin：`gradlew :app:compileUniversalDebugKotlin` 通过（渠道/命令撤掉之后）。
- **桌面真 WebView（CDP）**：`ORBDROP_UPDATE_MANIFEST` 指向本机打桩清单（9.9.9 > 本机 0.0.3）→
  启动 8 秒后右下角出现「有新版本 v9.9.9」气泡、铃铛角标 `1`；点「稍后」气泡消失；再点设置里的
  「检查更新」→ 气泡重新出现（`dismissed` 被清掉）。全程没有系统通知。
- **手机界面（真 Chromium + Tauri IPC 打桩）**：`silent:true` + `available` → 底栏「设置」角标
  `1`，同时弹「发现新版本」底板；点「稍后」底板关闭，角标仍为 `1`。没有系统通知渠道。

## 19. Gitee 快照镜像（2026-10-20）

Gitee 的 `master` 不再承载逐条开发提交，只保留**每个发布版本的整树快照**。GitHub 的 `master`
仍是唯一开发历史；两边是两条互不相干的历史，永不 merge、永不互推。

- 本地快照分支：`gitee-mirror`。它的每个提交都是一整棵树：`C1` = v0.0.1 的树、`C2` = v0.0.2、
  `C3` = v0.0.3、`C4` = 当前 `HEAD`。所有提交的 author/committer 都是
  `x177plus <x177plus@users.noreply.github.com>`，不继承本机全局身份。
- Gitee `master` = `gitee-mirror` 的 tip；**0.4.7 及更早的老客户端**优先读本次 Release 的
  `update.json` 附件（Gitee 过渡版），`raw/master/update.json` 作为最后兜底仍由这条分支的树提供，
  所以发布分支必须继续是 `master`。新客户端（0.4.8 起）不再读 Gitee，见 §21。
- Gitee 的 `vX.Y.Z` tag 指向对应的快照提交（`C1`/`C2`/`C3`），Release 附件挂同名 tag；
  `src-vX.Y.Z` 只在 GitHub 保留。
- **Gitee Release 与附件只保留最新版本**：Gitee Release 只挂 `update.json`（Gitee 过渡版），不再
  上传安装包；发布脚本在本次附件上传成功后清理旧 Release（连同附件，顺带清掉历史大附件）；
  快照链与历史 tag 仍保留，用于 `raw/master/update.json` 兜底与源快照，不占附件配额。
- 发布脚本里 Gitee 侧改为：读 `HEAD` 整树到临时 index → 把根 `update.json` 替换成 Gitee 过渡版
  （gh-proxy 优先）→ `write-tree` 得新树 → `commit-tree <tree> -p gitee-mirror` → 推
  `gitee-mirror:master` → 打镜像 tag `gitee-vX.Y.Z` 并推到 Gitee 的 `vX.Y.Z`。GitHub 侧保持
  GitHub 版 `update.json` 不变。（不用 `HEAD^{tree}`：Windows 的发布脚本经 cmd 执行，`^` 会被
  当成转义符吃掉。）

**不要**再往 Gitee 推本仓 `master`。一次 `git push gitee master` 就会把旧历史带回来；建议装
`.git/hooks/pre-push` 拦住（见下）。

一次性建立（只需一次，在 Git Bash 里）：

```bash
C1=$(git -c user.name=x177plus -c user.email=x177plus@users.noreply.github.com \
       commit-tree 'v0.0.1^{tree}' -m 'OrbDrop v0.0.1 snapshot')
C2=$(git -c user.name=x177plus -c user.email=x177plus@users.noreply.github.com \
       commit-tree 'v0.0.2^{tree}' -p "$C1" -m 'OrbDrop v0.0.2 snapshot')
C3=$(git -c user.name=x177plus -c user.email=x177plus@users.noreply.github.com \
       commit-tree 'v0.0.3^{tree}' -p "$C2" -m 'OrbDrop v0.0.3 snapshot')
C4=$(git -c user.name=x177plus -c user.email=x177plus@users.noreply.github.com \
       commit-tree 'HEAD^{tree}' -p "$C3" -m 'OrbDrop v0.0.3 snapshot (docs update)')
git branch gitee-mirror "$C4"
git tag -a gitee-v0.0.1 -m 'OrbDrop v0.0.1 (Gitee mirror)' "$C1"
git tag -a gitee-v0.0.2 -m 'OrbDrop v0.0.2 (Gitee mirror)' "$C2"
git tag -a gitee-v0.0.3 -m 'OrbDrop v0.0.3 (Gitee mirror)' "$C3"
git push --force gitee gitee-mirror:master
git push --force gitee refs/tags/gitee-v0.0.1:refs/tags/v0.0.1
git push --force gitee refs/tags/gitee-v0.0.2:refs/tags/v0.0.2
git push --force gitee refs/tags/gitee-v0.0.3:refs/tags/v0.0.3
```

2026-10-20 的迁移已完成上述历史：旧 Release 的附件先备份、核对 sha256，再按同名 tag 重建，资产逐字节
一致。旧提交在 Gitee 上不再有任何 ref，但平台 GC 前仍可能按完整 SHA 直链访问 —— 这是 Gitee 侧的行为，
不是仓库里还有引用。

防呆 hook（`.git/hooks/pre-push`，`chmod +x`）：

```sh
#!/bin/sh
remote="$1"
while read local_ref local_sha remote_ref remote_sha; do
  case "$remote" in
    gitee|*gitee.com*)
      if [ "$remote_ref" = "refs/heads/master" ] && [ "$local_ref" != "refs/heads/gitee-mirror" ]; then
        echo "blocked: push gitee-mirror → gitee/master, not master → gitee/master" >&2
        exit 1
      fi
      ;;
  esac
done
exit 0
```

日常开发只推 GitHub；发版仍是一条 `node scripts/release.mjs ...`，Gitee 侧由脚本自动生成快照提交。

## 20. 检查节奏与「稍后」的持久化（2026-10-26）

原先只有"启动后 8 秒查一次"：托盘常驻与安卓前台服务可能几周不重启，更新要等到下次启动才被发现；
而且失败一次就本次运行不再重试，启动时正好断网就等于白查。

### 20.1 调度（`src-tauri/src/update/mod.rs`）

一个 supervisor 循环（`init` 里 `spawn(supervise)`）管四档，所有入口都走同一个 `check(force)`：

| 触发 | 条件 | `check` 参数 |
| --- | --- | --- |
| 启动 | 进程起来 8 秒后 | `force = false` |
| 周期 | 每 6 小时 ± 30 分钟（`CHECK_INTERVAL` / `CHECK_JITTER`） | `force = false` |
| 回前台 / 再次拉起 | 距上次**成功** ≥1 小时（`RESUME_MIN_GAP`）；失败退避期间不算 | `force = false` |
| 手动「检查更新」 | 每次都查 | `force = true` |

- 唤醒入口：安卓 `WindowEvent::Resumed`、桌面单实例回调、macOS `RunEvent::Reopen`，统一调
  `update::wake()`（`Notify`，不是"立刻查"——查不查由 `resume_due()` 判）。
- 失败退避：5 分钟 → 30 分钟 → 2 小时 → 6 小时（`retry_delay`），成功一次把 `failures` 归零。
- 睡的分段上限 5 分钟（`MAX_SLEEP`），每次醒来用**墙钟**重算；休眠/挂起期间 `Instant` 不前进，
  不能拿它算"该不该查"。
- 后台那趟**不把 `available` 推回 `checking`**（否则气泡与角标每 6 小时闪一下），失败也只记日志、
  不动界面；只有手动查失败才进 `error`。检查内部的 `?`（版本解析 / 清单缺本机产物 /
  versionCode 没涨）也走同一套 `fail_check`，不会把阶段永远卡在 `checking`。

### 20.2 落盘（`<数据目录>/update.json`）

```json
{
  "lastSuccessMs": 1793000000000,
  "latestVersion": "0.1.2",
  "available": { "version": "0.1.2", "notes": "…", "pubDate": "…", "size": 13000000 },
  "dismissedVersion": "0.1.2"
}
```

- **不塞进 `config.toml`**：它不是用户设置，避免 `update_settings` 那条"整份写回"把未知键抹掉。
- `available` 让重启后的第一帧就有角标/气泡（stale-while-revalidate）；这一版没有内存里的
  `artifact`，点「立即更新」时 `apply()` 会先强制查一次再下载。
- `lastSuccessMs` 决定 30 分钟缓存与周期起点；`dismissedVersion` 按**版本**记，「稍后」只压住
  当前这一版（角标仍然挂着），新版本照弹；手动查会清掉它。
- 文件损坏/字段缺失都按空状态读（`#[serde(default)]`），不会挡住启动。

### 20.3 更新日志折叠

`src/lib/components/UpdateNotes.svelte`（桌面气泡/设置面板、手机底板/设置页共用）：默认只露两行
（`-webkit-line-clamp: 2`），点「查看完整更新日志」展开、再点「收起」；没有换行且不足两行的短说明
不出现按钮。

### 20.4 验证

- `cargo test --lib update::`：含退避序列、`due_after_success`（缓存命中不推迟周期、时钟回拨兜底）、
  抖动范围、`update.json` 往返与缺字段兼容、`restored_available` 只认更高的版本。
- 演练时用 `ORBDROP_UPDATE_INTERVAL_SECS=60` 把周期压到一分钟（配合 `ORBDROP_UPDATE_MANIFEST`
  指向本机镜像台；该变量会把 30 分钟缓存与抖动按比例一起缩小，否则每拍都会被缓存拦掉），
  观察日志里的「下一次更新检查已排好」与镜像台每次都有 GET；断网后确认退避间隔递增，且已经查到的
  「有新版本」气泡/角标/「立即更新」按钮不被后台失败抹掉。
- 折叠交互在桌面通知气泡、桌面设置面板、手机底板、手机设置页各点一次展开/收起。

## 21. Gitee 过渡计划（0.4.7 及更早客户端兼容，2026-12-31 起）

### 21.1 为什么需要过渡

- **0.4.7 及更早客户端**的清单地址是编译期常量，共三条：GitHub `releases/latest/download/update.json`、
  Gitee `releases/download/latest/update.json`、Gitee `raw/master/update.json`，按顺序逐条尝试，
  第一个能解析的清单赢。
- 老客户端下载 mirrors **没有域名白名单**（只要求 https），所以 Gitee 清单里的安装包地址可以直接写
  gh-proxy 链接（`https://gh-proxy.com/https://github.com/...`，实测可访问且支持 Range）。
- **关键顺序**：老客户端读 Gitee 清单时**先读 Gitee Release 的 `latest/update.json`，再读
  `raw/master/update.json`**。如果 Gitee 上留着旧 Release（如 v0.4.7）的 `update.json`，老客户端会
  拿到旧清单直接判定「已是最新」，而不会落到 raw 兜底。因此**每次发布都必须在 Gitee 建一个
  `vX.Y.Z` Release，只上传最新的 Gitee 过渡版 `update.json` 一个附件**（不上传安装包），并继续清理
  旧 Gitee Release；同时把 Gitee 快照分支 `master` 根目录的 `update.json` 替换为同一份过渡版，给
  raw 兜底。

### 21.2 发布脚本每次新版本自动完成的事

- 生成**两份清单**（除 mirrors 顺序外逐字段一致：version / versionCode / notes / pubDate / size /
  sha256 / sig 等）：
  - **GitHub 版**：每个产物 mirrors = `[GitHub 直链, gh-proxy 代理链]`；写入 `master` 根
    `update.json`，并作为 GitHub Release 附件。GitHub Release 继续上传全部产物（exe / zip / dmg /
    AppImage / deb / 两个 APK / `update.json`）。
  - **Gitee 过渡版**：每个产物 mirrors = `[gh-proxy 代理链, GitHub 直链]`（gh-proxy 优先），
    **不含任何 `gitee.com` 产物链接**；写入 Gitee 快照分支根 `update.json`（通过临时 index 改树，
    不改工作区里的 GitHub 版），并作为 Gitee Release 的**唯一附件**（附件名 `update.json`）。
    本地演练时还会在 `assets/<tag>/update.gitee.json` 留一份便于检查。
- Gitee Release 不再上传安装包；`checkGiteeQuota`（100MB 单附件 / 1GB 仓库总量）已移除，现在只传
  几 KB 的清单。旧 Release 清理仍保留（顺带释放历史安装包附件占用的配额）。
- `--verify-only` / 回读校验按版本形态分别核验：新版本核验 GitHub 版清单（GitHub 直连 + gh-proxy
  两个清单地址）、Gitee 过渡清单（Release 附件 + `raw/master/update.json`）、两份清单除 mirrors 外
  字段一致、Gitee 过渡版不含 `gitee.com` 产物链接，以及清单里全部 GitHub 直链与 gh-proxy 镜像
  （Range 探测）；**不再把 Gitee 当安装包镜像校验**。0.4.7 及更早版本仍按旧形态（GitHub + Gitee
  双产物镜像）校验。
- 官网 `src/data/release.json` 同步字段改为 `github` + `proxy`（gh-proxy 链接），不再写 `gitee`；
  官网仓库展示代码由官网会话另行适配。

### 21.3 要维护多久、何时可以停

- **只要还希望 0.4.7 及更早客户端能通过应用内更新升级，Gitee 过渡清单就必须继续维护**。建议至少再
  维护 **2–3 个后续版本**（覆盖更新慢的用户）；实际以新版客户端占比/老客户端升级情况为准，在确认
  老版本占比可忽略前不要停止。
- 新客户端（0.4.8 起，清单只走 GitHub 直连 → gh-proxy）发布后，已升级用户不再依赖 Gitee；但未升级的
  老用户仍会一直读 Gitee，所以不能因为「已经发过一版新客户端」就立刻停掉过渡清单。
- **退出条件与做法**：确认可以放弃 ≤0.4.7 的应用内更新后，停止创建 Gitee Release；同时要处理掉 Gitee
  上旧的过渡 `update.json`（Release 与快照分支根），否则残留旧清单会让老客户端误判为「已是最新」。
  退出前务必确认 `master` 根 `update.json` 不再指向会被老客户端误读的旧版本；快照 `master` 分支本身
  不要删除（`raw/master/update.json` 是老客户端编译期常量）。

### 21.4 风险与兜底

- **gh-proxy 是第三方依赖、单点服务**：可能限速、抽风、改域名或被网络屏蔽。缓解措施：
  - 新客户端清单地址：GitHub 直连第一条、gh-proxy 第二条；GitHub 版产物 mirrors：GitHub 直链第一条、
    gh-proxy 第二条。gh-proxy 不可用时新客户端仍能走 GitHub 直连。
  - 老客户端经 Gitee 过渡清单拿到的 mirrors：gh-proxy 第一条、GitHub 直链第二条，gh-proxy 不可用时
    仍能回退到 GitHub 直链下载。
  - 客户端有 24 小时镜像偏好记忆 + 连接/首字节/速率看门狗，失败会按顺序自动切下一条；清单与下载
    各自独立切换。
  - 每次发布回读校验会用 `Range: bytes=0-0` 探测 gh-proxy 清单与每个 gh-proxy 资产链接；本机网络
    不通只降级为警告并打印待人工确认的 URL，发版机网络正常时应人工确认这些 URL。
- Gitee 仍承载过渡 `update.json` 与快照分支：Gitee 故障时老客户端仍可先尝试 GitHub 清单；新客户端
  完全不依赖 Gitee。
- 若 gh-proxy 长期不可用，可在下一版更换代理前缀：同步修改
  `src-tauri/src/update/mod.rs` 的 `MANIFEST_ENDPOINTS` 与 `scripts/lib/release-common.mjs` 的
  `GH_PROXY_PREFIX`，Gitee 过渡版会随该次发布自动刷新 mirrors；README / 本文档与官网同步字段需一起更新。

### 21.5 验证清单

- `cargo test --lib update::`：`manifest_endpoints_prefer_github_then_gh_proxy`、
  `new_style_manifests_with_gh_proxy_parse`、地址策略（gh-proxy https 链接）、旧夹具解析等。
- `node scripts/test-release-manifest.mjs`：两份清单 mirrors 顺序、除 mirrors 外字段一致、Gitee 过渡版
  无 `gitee.com` 产物链接、`--local` 演练 mirrors 不误用真实 gh-proxy、官网 `github` + `proxy` 契约。
- `node scripts/release.mjs --verify-only --version <新版本>`：按 21.2 的口径分别核验 GitHub 版、
  gh-proxy 代理、Gitee 过渡清单与全部镜像 URL。
- 本机演练（不联网）：`node scripts/release.mjs --local --skip-build --version <版本>` 后起
  `node scripts/dev-mirror.mjs --port 8788 --gh-hang --proxy-kbps 20`，按 §10 / §11 跑三档镜像。
