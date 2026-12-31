#!/usr/bin/env node
/**
 * 一条命令发布一版：
 *   构建 → 签名 → 生成 update.json → 落入本仓根目录（update.json + CHANGELOG.md）→
 *   （远端）commit + tag → GitHub 推 master/tag；Gitee 推 gitee-mirror 快照与镜像 tag
 *   → 建 Release 传附件 → 回读校验 → 同步官网发布数据并推送（Vercel 自动部署）。
 *
 * 两种模式（另加 --ci-artifacts：macOS/Linux 桌面端产物交给 GitHub Actions 构建并下载）：
 *   默认（远端）：上面全走。需要配置里的 owner/repo，以及环境变量 GITHUB_TOKEN / GITEE_TOKEN。
 *               macOS / Linux 产物用 --macos-zip/--macos-dmg/--linux-appimage/--linux-deb 显式传入，
 *               或加 `--ci-artifacts` 用 REST workflow_dispatch 触发 macos.yml + linux.yml，
 *               等待期间本机照常构建 Windows/Android，完成后自动下载 artifact 到 assets/<tag>/。
 *   `--local`：不联网、不 push、不调任何 API，只把产物与清单落到本仓根目录，
 *              清单里的 mirrors 指向本机镜像台（scripts/dev-mirror.mjs），
 *              并在 stdout 打印可直接照抄的客户端启动命令。
 *
 * 几个反直觉的地方，写在这儿免得下次再踩：
 *  1. 桌面端**不要安装器**：`tauri build --no-bundle` 只出 `target/release/orbdrop.exe` 单文件。
 *  2. 安卓必须出**两个** APK：通用包（`--apk`）落在 `apk/universal/release/`，
 *     arm64 包（`--apk --target aarch64`）落在 `apk/arm64/release/` —— 不是同一个目录。
 *  3. `tauri signer sign` 会在**文件旁边**写 `<文件>.sig`。私钥不在仓库里，构建产物在
 *     `src-tauri/` 下（不该多出文件），而清单里的 sig 是**内联字符串**，所以这里先把 exe
 *     拷到临时目录去签，读完 .sig 就地删掉临时文件，磁盘上不留多余文件。
 *  4. update.json 要生成**两份**（除 mirrors 顺序外完全一致）：
 *     - GitHub 版（mirrors = GitHub 直链 → gh-proxy）：写入本仓根目录，并作为 GitHub Release 附件；
 *     - Gitee 过渡版（mirrors = gh-proxy → GitHub 直链，不含 gitee.com 产物链接）：写入 Gitee
 *       快照分支根 update.json（raw 兜底），并作为 Gitee Release **唯一**附件（给 0.4.7 及更早
 *       老客户端读清单用）。
 *     两边的 `latest` 别名都读各自的 Release 附件，所以 Release 绝不能是 draft/prerelease。
 *  5. 本仓**不提交** assets/ —— 那是本机演练用的产物缓存，十几 MB × N 个版本进 git 会把仓库搞爆
 *     （本仓根 `.gitignore` 已经忽略 `/assets/`）。
 *  6. **Gitee 只保留最新版本且不再上传安装包**：Gitee Release 只挂过渡版 update.json（给老客户端
 *     读清单）；本次上传成功后自动删除 Gitee 上除本次 Release 以外的旧 Release（顺带清掉历史
 *     大附件）；GitHub 保留完整历史与全部产物。
 *
 * 用法：
 *   node scripts/release.mjs --local --skip-build --version 0.0.1        # 本机演练（不联网）
 *   node scripts/release.mjs --version 0.0.2 --notes "修了 xxx" --ci-artifacts  # 正式发布（CI 出 macOS/Linux）
 *   node scripts/release.mjs --version 0.0.2 --notes "修了 xxx" --macos-zip ... # 正式发布（手动传四端产物）
 *   npm run release:local -- --version 0.0.1
 */
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import process from "node:process";
import {
  ASSET_NAMES,
  GH_PROXY_PREFIX,
  ROOT,
  assetNames,
  buildManifestPair,
  die,
  fileSize,
  humanSize,
  loadConfig,
  log,
  manifestEndpoints,
  note,
  ok,
  parseVersion,
  readVersions,
  rel,
  requireRemoteConfig,
  requireSigningKey,
  run,
  sha256File,
  sleep,
  step,
  tagOf,
  tauriVersion,
  warn,
} from "./lib/release-common.mjs";
import { ensureRepoFiles, listTracked, upsertChangelog } from "./lib/releases-repo.mjs";
import { syncWebsiteRelease } from "./lib/website-sync.mjs";
import { fetchWithRetry } from "./lib/http-retry.mjs";
import { runCiDesktopArtifacts } from "./lib/gh-actions.mjs";

const USAGE = `用法：node scripts/release.mjs [选项]

  --version <版本号>   要发布的版本（默认取 src-tauri/tauri.conf.json 里的 version）
  --notes "<说明>"     本次更新说明（进 update.json 与 Release 说明；远端模式必填）
  --local              本机演练：不联网、不 push、不调 API，mirrors 指向本机镜像台
  --verify-only        只回读校验某个已发布的版本（GitHub 版清单、gh-proxy 代理清单、Gitee 过渡清单
                       与每个资产 URL），不构建、不 push、不调 API
  --skip-build         不构建，直接发布现有产物（本机演练、或刚手动构建过）
  --ci-artifacts       自动从 GitHub Actions 获取 macOS / Linux 产物（远端模式推荐）：
                       对 --ci-ref 指定的远端分支/标签（默认当前分支）用 REST workflow_dispatch
                       触发 macos.yml 与 linux.yml，等待期间本机照常构建 Windows exe + Android APK
                       （--skip-build 可跳过），完成后下载 artifact、解压到 assets/<tag>/ 再走原有
                       签名 / 清单 / 发布流程。要求本地 HEAD 已推送到 GitHub 且与 ref 是同一提交。
                       不能与 --local、--verify-only 或下面四个手动产物参数同时使用。
  --ci-ref <ref>       配合 --ci-artifacts：触发工作流用的远端分支或标签（默认当前分支）
  --ci-timeout <分钟>  配合 --ci-artifacts：等待工作流完成的最长时间（默认 90 分钟）
  --macos-zip <文件>   macOS 通用 .app zip（在 Mac 上用 npm run mac:artifact 生成）。
                       **正式发布必填**（用 --ci-artifacts 时自动下载，不用传）：清单里必须有 macos-universal。
  --macos-dmg <文件>   macOS 安装 DMG（同一个 mac:artifact 产物）。
                       **正式发布必填**（用 --ci-artifacts 时自动下载）；只上传到 Release 与本地 assets/，
                       **不写进 update.json** —— 自更新只认 --macos-zip，DMG 是给用户首次安装用的。
  --linux-appimage <文件>  Linux x86_64 AppImage（在 Linux 上用 npm run linux:artifact 生成）。
                       **正式发布必填**（用 --ci-artifacts 时自动下载）：清单里必须有 linux-x86_64，
                       客户端用它做应用内自更新。
  --linux-deb <文件>   Linux x86_64 .deb 安装包（同一个 linux:artifact 产物）。
                       **正式发布必填**（用 --ci-artifacts 时自动下载）；只上传到 Release 与本地 assets/，
                       **不写进 update.json** —— 自更新用 AppImage，deb 是给 Debian/Ubuntu 用户首次安装用的。
  --republish          同版本重发：复用已发布的 tag/Release，只把清单与各附件换成这次构建的
                       （给"版本号没变、但产物必须换掉"的补发用，比如发布后才发现的客户端缺陷）。
                       仓库里 tag 不动，所以 tag 指向的提交与 Release 附件会不一致 —— 见 docs/update.md

示例：
  node scripts/release.mjs --local --skip-build --version 0.0.1
  node scripts/release.mjs --version 0.0.2 --notes "新增 xxx" --ci-artifacts
  node scripts/release.mjs --version 0.0.2 --notes "新增 xxx" --ci-artifacts --ci-ref master --ci-timeout 90
  node scripts/release.mjs --version 0.0.2 --notes "新增 xxx" \\
    --macos-zip assets/v0.0.2/OrbDrop_0.0.2_macos_universal.app.zip \\
    --macos-dmg assets/v0.0.2/OrbDrop_0.0.2_macos_universal.dmg \\
    --linux-appimage assets/v0.0.2/OrbDrop_0.0.2_linux_x86_64.AppImage \\
    --linux-deb assets/v0.0.2/OrbDrop_0.0.2_linux_x86_64.deb
  node scripts/release.mjs --version 0.0.1 --republish --notes "修 xxx（同版本重发）"
  node scripts/release.mjs --verify-only --version 0.0.1`;

/** Release 阶段失败时，git 侧（代码 + 清单）已经推上去了：说清这一点，别让人以为什么都没发生。 */
const PUSHED_HINT = "git 侧已经推送完成（本仓的提交与 tag 都在远端了）：修好之后重跑发布；若 tag 已存在，加 --republish 复用 tag/Release 重传（或先删本地和远端的 tag 再按普通发布重来）。";

/**
 * 回读校验的单条超时与并发：放在主流程之前 —— `verifyRemote` / `readManifest` 是在主流程里
 * 调用的，函数声明会提升，但 `const` 在初始化前访问会抛 ReferenceError（同 githubHeaders 的注释）。
 * 网络不通时最多白等一条清单超时 + 一条资产超时，同域后续地址直接跳过，不再每条等 60s。
 */
const VERIFY_MANIFEST_TIMEOUT_MS = 15_000;
const VERIFY_ASSET_TIMEOUT_MS = 12_000;
const VERIFY_ASSET_CONCURRENCY = 4;

const argv = process.argv.slice(2);
const flag = (n) => argv.includes(n);
const opt = (n) => {
  const i = argv.indexOf(n);
  if (i < 0) return undefined;
  const v = argv[i + 1];
  if (v === undefined || v.startsWith("--")) die(`参数 ${n} 后面要跟一个值`, USAGE);
  return v;
};

if (flag("--help") || flag("-h")) {
  log(USAGE);
  process.exit(0);
}
const KNOWN_FLAGS = ["--local", "--skip-build", "--verify-only", "--republish", "--ci-artifacts", "--help", "-h", "--version", "--notes", "--ci-ref", "--ci-timeout", "--macos-zip", "--macos-dmg", "--linux-appimage", "--linux-deb"];
// 跳过带值选项后面的那个值：更新说明/路径里以 `-` 开头也不该被当成未知参数
// （只有这些选项真的出现时才登记下标，否则 indexOf 返回 -1，+1 会误把 argv[0] 排除）
const valueIdx = new Set();
for (const name of ["--version", "--notes", "--ci-ref", "--ci-timeout", "--macos-zip", "--macos-dmg", "--linux-appimage", "--linux-deb"]) {
  const i = argv.indexOf(name);
  if (i >= 0) valueIdx.add(i + 1);
}
const unknown = argv.filter((a, i) => a.startsWith("-") && !KNOWN_FLAGS.includes(a) && !valueIdx.has(i));
if (unknown.length) die(`无法识别的参数：${unknown.join("、")}`, USAGE);

/* ---------- 配置与前置校验（放在构建之前：别等编译半小时才报缺 token） ---------- */

const cfg = loadConfig();
const LOCAL = flag("--local");
const SKIP_BUILD = flag("--skip-build");
const VERIFY_ONLY = flag("--verify-only");
/**
 * 同版本重发：版本号不动、**产物必须换掉**的那种补发（例如发布之后才发现客户端有缺陷）。
 *
 * 与普通远端发布的差别只有两处，都跟"这一版已经存在"有关：
 *  - **tag 不新建、也不移动**（它已经指向那一版最初那次提交）：只往本仓的发布分支上追加一个
 *    提交（清单与 CHANGELOG 变了）。所以远端 Release 的附件与 tag 指向的提交会不一致 ——
 *    客户端读的是清单（GitHub 走 Release 附件、Gitee 走分支上的仓库文件），两边都是新的。
 *  - **Release 是复用的**：GitHub 先删掉旧附件再传（同名附件会 422）；Gitee 直接删掉整个
 *    Release 再建一个同 tag 的（它没有"删单个附件"这一步，而且这样也顺带释放配额）。
 *    Gitee 上其他旧版本 Release 也会在本次上传成功后自动清理（只保留最新）。
 */
const REPUBLISH = flag("--republish");
const CI_ARTIFACTS = flag("--ci-artifacts");
const CI_REF = opt("--ci-ref");
const CI_TIMEOUT_RAW = opt("--ci-timeout");
let ciTimeoutMin = 90;
if (CI_TIMEOUT_RAW !== undefined) {
  if (!/^\d+$/.test(CI_TIMEOUT_RAW) || Number(CI_TIMEOUT_RAW) <= 0) {
    die(`--ci-timeout 要跟正整数（分钟）：${JSON.stringify(CI_TIMEOUT_RAW)}`, USAGE);
  }
  ciTimeoutMin = Number(CI_TIMEOUT_RAW);
}
/** 在 Mac 上构建好的 macOS 通用包 zip（见 `scripts/macos-artifact.mjs`）；正式发布必填（或由 --ci-artifacts 填充）。 */
let MACOS_ZIP = opt("--macos-zip");
/** 同一个 mac:artifact 产出的 DMG；正式发布必填，只随 Release 上传，不进 update.json。 */
let MACOS_DMG = opt("--macos-dmg");
/** 在 Linux 上构建好的 AppImage（见 `scripts/linux-artifact.mjs`）；正式发布必填，进清单。 */
let LINUX_APPIMAGE = opt("--linux-appimage");
/** 同一个 linux:artifact 产出的 .deb；正式发布必填，只随 Release 上传，不进 update.json。 */
let LINUX_DEB = opt("--linux-deb");
if (REPUBLISH && LOCAL) die("--republish 只在远端模式有意义", "本机演练直接覆盖本仓根目录的清单即可，不用它。");
if (CI_REF !== undefined && !CI_ARTIFACTS) {
  die("--ci-ref 只能和 --ci-artifacts 一起用", "不加 --ci-artifacts 时，macOS / Linux 产物来自 --macos-zip/--macos-dmg/--linux-appimage/--linux-deb。");
}
if (CI_TIMEOUT_RAW !== undefined && !CI_ARTIFACTS) {
  die("--ci-timeout 只能和 --ci-artifacts 一起用", USAGE);
}
if (CI_ARTIFACTS) {
  if (LOCAL) die("--ci-artifacts 不能和 --local 一起用", "本机演练不联网、不调 GitHub API；演练直接跑 --local --skip-build。");
  if (VERIFY_ONLY) die("--ci-artifacts 不能和 --verify-only 一起用", "--verify-only 只回读已发布版本，不构建也不触发工作流。");
  const manual = [
    MACOS_ZIP !== undefined && "--macos-zip",
    MACOS_DMG !== undefined && "--macos-dmg",
    LINUX_APPIMAGE !== undefined && "--linux-appimage",
    LINUX_DEB !== undefined && "--linux-deb",
  ].filter(Boolean);
  if (manual.length) {
    die(
      `--ci-artifacts 与手动产物参数不能混用：${manual.join("、")}`,
      "要么只加 --ci-artifacts（四个桌面端产物全部从 GitHub Actions 下载），要么去掉它并显式传齐四个路径。",
    );
  }
} else if (!LOCAL && !VERIFY_ONLY) {
  // 每次正式发版都必须带齐所有桌面端与移动端产物：macOS / Linux 不再允许缺席。
  const missing = [];
  if (!MACOS_ZIP) missing.push("--macos-zip");
  if (!MACOS_DMG) missing.push("--macos-dmg");
  if (!LINUX_APPIMAGE) missing.push("--linux-appimage");
  if (!LINUX_DEB) missing.push("--linux-deb");
  if (missing.length) {
    die(
      `正式发布必须包含全部桌面端产物：缺少 ${missing.join("、")}`,
      "推荐加 --ci-artifacts：按已推送到 GitHub 的当前提交触发 macos.yml + linux.yml 并自动下载四个产物；或手动在 Mac / Linux / Actions 里跑 npm run mac:artifact / npm run linux:artifact，再传 --macos-zip <zip> --macos-dmg <dmg> --linux-appimage <AppImage> --linux-deb <deb>。Windows / macOS / Linux / Android 每个端都要发。",
    );
  }
}
// --verify-only 只读远端（清单 + 资产 URL），不需要 token，也不碰构建与 git。
const tokens = LOCAL || VERIFY_ONLY ? null : requireRemoteConfig(cfg);
const keyPath = requireSigningKey(cfg);
const git = (args, opts = {}) => run("git", ["-C", cfg.repoPath, ...args], opts);

const ver = parseVersion(opt("--version") ?? tauriVersion());
/** 本次发布的统一附件名（`OrbDrop_<版本>_<平台>_<架构>.<扩展名>`）。 */
const NAMES = assetNames(ver.raw);
const tag = tagOf(cfg, ver.raw);
const versions = readVersions();
const drifted = Object.entries(versions).filter(([, v]) => v !== ver.raw);

step(`发布 OrbDrop ${ver.raw}（versionCode ${ver.code}）· ${LOCAL ? "本机演练（--local）" : "远端发布"}`);
note(`配置 ${rel(cfg.__source)} · 本仓 ${cfg.repoPath} · 私钥 ${keyPath}`);
note(`模式 ${VERIFY_ONLY ? "只回读校验（不构建 / 不 push / 不调 API）" : LOCAL ? "不联网 / 不 push / mirrors 指向本机镜像台" : "构建 + push GitHub + Gitee 快照 + 调 API + 回读校验"}${SKIP_BUILD ? " · --skip-build（用现有产物）" : ""}${CI_ARTIFACTS ? " · --ci-artifacts（macOS / Linux 由 GitHub Actions 构建并下载）" : ""}${REPUBLISH ? " · --republish（同版本重发：复用已发布的 tag 与 Release）" : ""}`);

if (drifted.length) {
  const detail = drifted.map(([f, v]) => `${f}=${v}`).join("、");
  if (LOCAL) warn(`版本号没对齐：${detail}（--local 只提示，演练可以拿旧产物）`);
  else die(`版本号没对齐：${detail}，但这次要发布 ${ver.raw}`, `先同步三处版本号：npm run bump -- ${ver.raw}`);
}

const notes =
  opt("--notes") ??
  (cfg.notes && String(cfg.notes).trim()) ??
  (LOCAL ? "本机演练：只用于验证发布链路与镜像切换，不是正式发布说明。" : null);
if (!notes) {
  die("远端发布必须给更新说明：--notes \"...\"", "它会进 update.json 的 notes 和 Release 说明，别让客户端弹一句空话。");
}

/* ---------- 只回读校验（--verify-only）：不构建、不 push、不调 API ---------- */

if (VERIFY_ONLY) {
  step(`只回读校验 v${ver.raw}：GitHub 版清单、gh-proxy 代理清单、Gitee 过渡清单与全部资产 URL`);
  await verifyRemote(cfg, ver);
  log();
  process.exit(0);
}

/* ---------- 构建（本机 Windows / Android；--ci-artifacts 时同时由 GitHub Actions 构建 macOS / Linux） ---------- */

let buildStart = null;
function buildLocal() {
  if (SKIP_BUILD) {
    step("跳过构建（--skip-build）：直接用现有产物");
    return;
  }
  step("构建：桌面端 exe + 两个安卓 APK（时间较长，中途别 Ctrl+C）");
  buildStart = Date.now();
  run("npm", ["run", "tauri", "--", "build", "--no-bundle"], { inherit: true, label: "桌面端构建（tauri build --no-bundle）" });
  ok(`桌面端 exe：${cfg.artifacts.desktopExe}`);
  run("npm", ["run", "tauri", "--", "android", "build", "--apk"], { inherit: true, label: "Android 通用包构建（tauri android build --apk）" });
  ok(`Android 通用包：${cfg.artifacts.androidUniversalApk}`);
  // arm64 这一份**必须用 `--split-per-abi`**，不能用 `--target aarch64`：
  // `--target` 只是限制 Rust 编哪个 ABI，APK 的 flavor 仍然是 `universal` —— 实测那样会把
  // **通用包目录里的那个文件覆盖成 arm64 单包**（53MB → 15MB），于是清单里"通用包"和"arm64"
  // 两个条目指向同一份 arm64 包：armv7/x86 的机器装上去只会得到 INSTALL_FAILED_NO_MATCHING_ABIS。
  // `--split-per-abi` 才是每种 ABI 各出一个包，落在 `apk/<abi>/release/`（arm64 那份在 `apk/arm64/`）。
  // 顺序要紧：先 `--apk` 出通用包，再 `--split-per-abi`（后者不会碰通用包那个目录）。
  run("npm", ["run", "tauri", "--", "android", "build", "--apk", "--split-per-abi"], {
    inherit: true,
    label: "Android 分 ABI 构建（tauri android build --apk --split-per-abi）",
  });
  ok(`Android arm64：${cfg.artifacts.androidArm64Apk}`);
}

if (CI_ARTIFACTS) {
  const branch = branchOfRepo(cfg);
  if (branch !== cfg.gitee.manifestBranch) {
    die(
      `本仓当前分支是 ${branch}，但 Gitee 清单地址固定是 raw/${cfg.gitee.manifestBranch}/update.json`,
      `git -C "${cfg.repoPath}" checkout -B ${cfg.gitee.manifestBranch} 之后再发版（--ci-artifacts 默认按当前分支触发工作流）。`,
    );
  }
  const headSha = git(["rev-parse", "HEAD"]).stdout.trim();
  let headVersion = null;
  try {
    headVersion = JSON.parse(git(["show", "HEAD:src-tauri/tauri.conf.json"]).stdout).version;
  } catch {
    headVersion = null;
  }
  if (headVersion !== ver.raw) {
    die(
      `HEAD 提交里的版本号是 ${headVersion ?? "(读不出)"}，与本次要发布的 ${ver.raw} 不一致`,
      "CI 构建的是远端提交，不包含工作区未提交改动：先把版本号 bump 与代码提交并推送到 GitHub，再发版。",
    );
  }
  const ref = CI_REF ?? branch;
  step(`GitHub Actions：触发 macos.yml + linux.yml（ref=${ref}），等待期间本机构建 Windows / Android`);
  let ciResult;
  try {
    ciResult = await runCiDesktopArtifacts({
      owner: cfg.github.owner,
      repo: cfg.github.repo,
      token: tokens.github,
      ref,
      headSha,
      destDir: path.join(cfg.repoPath, "assets", tag),
      workflows: [
        { key: "macos", label: "macOS", workflow: "macos.yml", artifact: "orbdrop-macos", expectedFiles: [NAMES.macos, NAMES.macosDmg] },
        { key: "linux", label: "Linux", workflow: "linux.yml", artifact: "orbdrop-linux-x86_64", expectedFiles: [NAMES.linux, NAMES.linuxDeb] },
      ],
      timeoutMs: ciTimeoutMin * 60_000,
      onDispatched: async () => {
        // 两个工作流已在远端排队/构建：趁等待期间编本机 Windows exe 与 Android APK。
        // 本机构建只碰本地 dist/ 与 src-tauri/target（Windows / Android 目录），与远端 CI 无共享状态。
        buildLocal();
      },
      log: { step, note, ok, warn },
    });
  } catch (e) {
    die(e.message, e.hint);
  }
  // expectedFiles 的顺序：macOS = [zip, dmg]；Linux = [AppImage, deb]
  [MACOS_ZIP, MACOS_DMG] = ciResult.macos;
  [LINUX_APPIMAGE, LINUX_DEB] = ciResult.linux;
  ok(`macOS 产物：${rel(MACOS_ZIP)}、${rel(MACOS_DMG)}`);
  ok(`Linux 产物：${rel(LINUX_APPIMAGE)}、${rel(LINUX_DEB)}`);
} else {
  buildLocal();
}

/* ---------- 产物定位与核对 ---------- */

const ARTIFACTS = [
  { kind: "exe", label: "Windows 桌面端 exe", src: path.resolve(ROOT, cfg.artifacts.desktopExe), name: NAMES.exe },
  { kind: "universal", label: "Android 通用包 APK", src: path.resolve(ROOT, cfg.artifacts.androidUniversalApk), name: NAMES.universal },
  { kind: "arm64", label: "Android arm64 APK", src: path.resolve(ROOT, cfg.artifacts.androidArm64Apk), name: NAMES.arm64 },
];
if (MACOS_ZIP) {
  ARTIFACTS.push({
    kind: "macos",
    label: "macOS 通用包 zip",
    // 允许相对路径（相对仓库根）与绝对路径；`path.resolve` 对两者都成立。
    src: path.resolve(ROOT, MACOS_ZIP),
    name: NAMES.macos,
  });
}
if (LINUX_APPIMAGE) {
  ARTIFACTS.push({
    kind: "linux",
    label: "Linux x86_64 AppImage",
    src: path.resolve(ROOT, LINUX_APPIMAGE),
    name: NAMES.linux,
  });
}
/**
 * 只进 Release/本地缓存、不进 update.json 的附件。
 *
 * DMG / .deb 是给用户首次安装的；自更新只认 zip / AppImage。客户端清单里没有它们，更新器
 * 也不会去下载，所以不参与 size/sha256/sig 清单，只跟着 Release 上传（Gitee 的附件配额也
 * 会算上它们）。
 */
const EXTRA_ASSETS = [];
if (MACOS_DMG) {
  const src = path.resolve(ROOT, MACOS_DMG);
  // 传进来的本地文件可能还是旧名字；Release 附件统一用 `NAMES.macosDmg`。
  EXTRA_ASSETS.push({ kind: "macos-dmg", label: "macOS 安装 DMG", src, name: NAMES.macosDmg });
}
if (LINUX_DEB) {
  EXTRA_ASSETS.push({
    kind: "linux-deb",
    label: "Linux x86_64 deb",
    src: path.resolve(ROOT, LINUX_DEB),
    name: NAMES.linuxDeb,
  });
}
const UPLOAD_ARTIFACTS = [...ARTIFACTS, ...EXTRA_ASSETS];

step("核对产物");
for (const a of UPLOAD_ARTIFACTS) {
  if (!fs.existsSync(a.src)) {
    die(
      `产物不存在：${rel(a.src)}（${a.label}）`,
      SKIP_BUILD
        ? "--skip-build 只是不构建，文件还是得在：先构建，或把配置里的产物路径改对。"
        : "刚构建完却没有这个文件：多半是构建参数或产物目录变了，核对一下 tauri / apk outputs 布局。",
    );
  }
  a.size = fileSize(a.src);
  if (a.size === 0) die(`产物是空文件：${rel(a.src)}（${a.label}）`);
  // mtime **只当提示，不当把关**：增量构建在"输入没变"时本来就不会重写输出
  // （cargo 判定 crate 无事可做、Gradle 判定打包任务 up-to-date，字节相同的产物连 mtime
  // 都不会动），所以"没被本次构建碰过"并不等于"它是旧的"——实测就撞上过这一次。
  // 真正把关的两条在下面：APK 里烙的 versionCode/versionName 必须等于本次要发的版本；
  // 清单里的 size/sha256 是发布后回读校验的依据。
  const mtime = fs.statSync(a.src).mtimeMs;
  if (buildStart !== null && mtime < buildStart - 2000) {
    warn(
      `${rel(a.src)} 没被本次构建重写（mtime ${new Date(mtime).toLocaleString()}）：` +
        "增量构建在内容没变时就是这样，不一定是旧的 —— 版本是否对得上由下面的 APK 内部核对把关。",
    );
  }
  ok(`${a.label}：${rel(a.src)} · ${humanSize(a.size)}`);
}

/** APK 里实际烙的 versionCode/versionName（gradle 写的 output-metadata.json）。 */
function apkMeta(apkPath) {
  const metaPath = path.join(path.dirname(apkPath), "output-metadata.json");
  if (!fs.existsSync(metaPath)) return null;
  try {
    const el = JSON.parse(fs.readFileSync(metaPath, "utf8")).elements?.[0];
    return el ? { versionCode: el.versionCode, versionName: el.versionName } : null;
  } catch {
    return null;
  }
}

for (const a of ARTIFACTS.filter((x) => x.kind === "universal" || x.kind === "arm64")) {
  const meta = apkMeta(a.src);
  if (!meta) {
    warn(`${rel(a.src)} 旁边没有 output-metadata.json，跳过 APK 内部版本核对`);
    continue;
  }
  if (meta.versionName !== ver.raw || meta.versionCode !== ver.code) {
    const msg = `${a.label} 里烙的是 ${meta.versionName}（versionCode ${meta.versionCode}），清单要写的是 ${ver.raw}（versionCode ${ver.code}）`;
    if (LOCAL) warn(`${msg} —— --local 只提示（演练拿旧产物是正常的）`);
    else die(msg, `对齐版本号后重新构建：npm run bump -- ${ver.raw} && node scripts/release.mjs --version ${ver.raw}`);
  } else {
    ok(`${a.label} 内部版本 ${meta.versionName} / ${meta.versionCode} 与清单一致`);
  }
}

/* ---------- 签名（桌面端产物；客户端用这个 sig 校验更新包） ---------- */

step("签名桌面端产物（Windows exe / macOS app zip / Linux AppImage，tauri signer sign）");
for (const a of ARTIFACTS.filter((x) => x.kind === "exe" || x.kind === "macos" || x.kind === "linux")) {
  a.sig = signFile(a.src, keyPath, cfg.signingKeyPassword);
  ok(`${a.label} 签名 OK：${a.sig.split("\n").length} 行 / ${a.sig.length} 字符（清单里内联）`);
}

/**
 * 在临时目录的副本上签名：signer 会在文件旁边写 `<文件>.sig`，
 * 留在 src-tauri/ 下是多余文件（且那目录本次任务不许碰），留在仓库根 assets/v{ver}/ 里又会让
 * assets/v{ver}/ 多出一个清单并不引用的文件。
 */
function signFile(file, keyPath, password) {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "orbdrop-sign-"));
  try {
    const copy = path.join(tmp, path.basename(file));
    fs.copyFileSync(file, copy);
    run("npm", ["run", "tauri", "--", "signer", "sign", copy], {
      label: "签名（tauri signer sign）",
      env: { TAURI_SIGNING_PRIVATE_KEY_PATH: keyPath, TAURI_SIGNING_PRIVATE_KEY_PASSWORD: password ?? "" },
    });
    const sigPath = `${copy}.sig`;
    if (!fs.existsSync(sigPath)) die(`签名命令跑完了，却没有产物 ${path.basename(sigPath)}`, "signer 的版本行为变了？检查 tauri CLI 版本。");
    const content = fs.readFileSync(sigPath, "utf8").trim();
    if (content.length < 40) die(`签名内容看起来不对（${content.length} 字符）：${sigPath}`);
    return content;
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
}

/* ---------- 生成 update.json ---------- */

const pubDate = new Date().toISOString().replace(/\.\d{3}Z$/, "Z");

step("生成 update.json（size + sha256 + sig + mirrors）");
for (const a of UPLOAD_ARTIFACTS) {
  a.sha256 = await sha256File(a.src);
  ok(`${a.name} · ${a.sha256}${EXTRA_ASSETS.includes(a) ? "（仅上传，不进清单）" : ""}`);
}

const byKind = Object.fromEntries(ARTIFACTS.map((a) => [a.kind, a]));
if (!LOCAL && !byKind.macos) {
  die("正式发布清单缺少 macOS 产物（macos-universal）", "每次发版必须包含 Windows / macOS / Linux / Android 全部端产物。");
}
if (!LOCAL && !byKind.linux) {
  die("正式发布清单缺少 Linux 产物（linux-x86_64）", "每次发版必须包含 Windows / macOS / Linux / Android 全部端产物。");
}
const product = (group, key, a, extra = {}) => ({
  group,
  key,
  name: a.name,
  size: a.size,
  sha256: a.sha256,
  ...extra,
});
// 产物顺序决定清单里的键顺序；macOS 只发通用包（Apple Silicon + Intel 都能跑），客户端先找本机架构键，再退 `macos-universal`。
const products = [product("desktop", "windows-x86_64", byKind.exe, { sig: byKind.exe.sig })];
if (byKind.macos) products.push(product("desktop", "macos-universal", byKind.macos, { sig: byKind.macos.sig }));
if (byKind.linux) products.push(product("desktop", "linux-x86_64", byKind.linux, { sig: byKind.linux.sig }));
products.push(
  product("android", "universal", byKind.universal),
  product("android", "arm64-v8a", byKind.arm64),
);
const { github: manifest, gitee: giteeManifest } = buildManifestPair(cfg, {
  version: ver.raw,
  versionCode: ver.code,
  notes,
  pubDate,
  products,
  local: LOCAL,
});

/* ---------- 落入本仓根目录 ---------- */

step(`落入本仓：${cfg.repoPath}`);
ensureRepoFiles(cfg.repoPath);
const verDir = path.join(cfg.repoPath, "assets", tag);
fs.mkdirSync(verDir, { recursive: true });
for (const a of UPLOAD_ARTIFACTS) {
  const dest = path.join(verDir, a.name);
  // `macos-artifact.mjs` 默认就把 zip/dmg 写进 assets/<tag>/；同一路径不能 copyFile 到自己。
  if (path.resolve(dest) !== path.resolve(a.src)) fs.copyFileSync(a.src, dest);
  ok(`assets/${tag}/${a.name} · ${humanSize(a.size)}`);
}
upsertChangelog(cfg.repoPath, cfg, ver.raw, notes, pubDate.slice(0, 10));
const manifestPath = path.join(cfg.repoPath, ASSET_NAMES.manifest);
fs.writeFileSync(manifestPath, `${JSON.stringify(manifest, null, 2)}\n`);
ok(`${ASSET_NAMES.manifest} · 本仓根目录（GitHub 版：GitHub 直链 → gh-proxy）`);
// Gitee 过渡版：远端发布时写入 Gitee 快照分支根 update.json，并作为 Gitee Release 唯一附件。
const giteeManifestPath = path.join(verDir, "update.gitee.json");
fs.writeFileSync(giteeManifestPath, `${JSON.stringify(giteeManifest, null, 2)}\n`);
ok(`update.gitee.json · ${rel(giteeManifestPath)}（Gitee 过渡版：gh-proxy → GitHub 直链，无 gitee.com 产物链接）`);
for (const f of listTracked(cfg.repoPath)) note(`  跟踪文件 ${f}`);
if (LOCAL) warn("根目录 update.json 现在指向本机镜像台；正式发布要重跑一次远端模式才会换回真实地址。");

const githubUploadFiles = [
  ...UPLOAD_ARTIFACTS.map((a) => ({ name: a.name, src: a.src, size: a.size })),
  { name: ASSET_NAMES.manifest, src: manifestPath, size: fileSize(manifestPath) },
];
/** Gitee Release 唯一附件：附件名必须是 `update.json`（客户端 URL 固定），内容取 Gitee 过渡版。 */
const giteeUploadFile = { name: ASSET_NAMES.manifest, src: giteeManifestPath, size: fileSize(giteeManifestPath) };

/* ---------- 远端：git → Release → 回读校验 ---------- */

let websiteSyncError = null;
if (LOCAL) {
  printLocalRecipe(cfg, manifest, giteeManifest);
} else {
  await publishRemote(cfg, tokens, ver, tag, notes, branchOfRepo(cfg), githubUploadFiles, giteeUploadFile);
  step("同步官网发布数据（OrbDrop-website）");
  try {
    const synced = await syncWebsiteRelease(manifest, cfg);
    if (synced.status === "skipped") {
      warn(`跳过官网同步：${synced.reason}`);
      warn("  官网仓库就位后重新执行：npm run sync:website");
    } else if (synced.status === "unchanged") {
      ok(`官网发布数据已是最新（v${synced.version} · ${synced.released}）`);
    } else {
      ok(`官网发布数据已更新到 v${synced.version} · ${synced.released}`);
    }
  } catch (e) {
    websiteSyncError = e instanceof Error ? e.message : String(e);
    warn(`官网同步失败：${websiteSyncError}`);
  }
}

step("完成");
note(`${LOCAL ? "本机演练" : "远端发布"} · OrbDrop ${ver.raw}（versionCode ${ver.code}）· ${pubDate}`);
note(`本仓 ${cfg.repoPath}/（assets/${tag}/ ${UPLOAD_ARTIFACTS.length} 个产物 + 两份清单）`);
for (const a of UPLOAD_ARTIFACTS) note(`  ${a.name.padEnd(30)} ${humanSize(a.size)}  sha256=${a.sha256.slice(0, 16)}…`);
for (const [label, m] of [["GitHub 版", manifest], ["Gitee 过渡版", giteeManifest]]) {
  note(`${label} mirrors：`);
  for (const [key, art] of Object.entries(m.desktop)) {
    note(`  ${key}:`);
    for (const mirror of art.mirrors) note(`    ${mirror}`);
  }
}
log();
if (websiteSyncError) {
  warn("主项目发布已完成，但官网发布数据没有同步成功。");
  warn("修复后执行：npm run sync:website");
  process.exitCode = 1;
}

/* =======================================================================
 * 下面都是函数定义（上面是主流程，Node 的 ESM 会提升函数声明，所以放在后面没关系）
 * ======================================================================= */

/** 本机演练：打印镜像台 + 客户端启动命令，直接照抄。 */
function printLocalRecipe(cfg, manifest, giteeManifest) {
  const base = String(cfg.localMirrorBase).replace(/\/+$/, "");
  const port = new URL(base).port || "80";
  const tag = tagOf(cfg, manifest.version);
  step("本机演练：让客户端读到这份清单（客户端的清单地址是编译期常量，只能这样覆盖）");
  note("1) 另开一个终端起镜像台（/gh 档挂起、/proxy 档限速）：");
  log(`     node scripts/dev-mirror.mjs --port ${port} --gh-hang --proxy-kbps 20`);
  note("2) 覆盖清单地址后启动客户端：");
  log(`     ORBDROP_UPDATE_MANIFEST=${base}/manifest.json npm run tauri dev`);
  note("   Windows PowerShell 写法：");
  log(`     $env:ORBDROP_UPDATE_MANIFEST="${base}/manifest.json"; npm run tauri dev`);
  note("   安卓端把启动命令换成 npm run tauri -- android dev（设备侧 adb reverse 见项目文档）。");
  note("3) 清单里每个桌面产物的两条镜像就是这个演练要打的地址（/gh 挂起 → 客户端应超时切 /proxy）：");
  for (const [key, art] of Object.entries(manifest.desktop)) {
    note(`   ${key}`);
    for (const m of art.mirrors) log(`     ${m}`);
  }
  note(`4) Gitee 过渡版（assets/${tag}/update.gitee.json，仅用于老客户端兼容演练；/proxy 优先）：`);
  for (const [key, art] of Object.entries(giteeManifest.desktop)) {
    note(`   ${key}`);
    for (const m of art.mirrors) log(`     ${m}`);
  }
  note("   镜像台还会直接吐清单：GET /manifest.json");
}

/** 本仓当前分支。Gitee 的 raw 清单地址是 `raw/<分支>/update.json`，只能发在默认分支上。 */
function branchOfRepo(cfg) {
  const r = git(["rev-parse", "--abbrev-ref", "HEAD"], { allowFail: true });
  if (r.status !== 0) {
    die(`读不出本仓的当前分支：${cfg.repoPath}`, "本仓还不是 git 仓库？先 git init 并提交。");
  }
  return r.stdout.trim();
}

/* ---------- 远端模式 ---------- */

/**
 * Gitee 侧只推“发布快照”，不推开发历史。
 *
 * GitHub 的 master 里是开发提交；Gitee 的 master 必须是一条从零开始的快照链，否则一推就把
 * 旧历史带回 Gitee。这里取 `HEAD` 的整棵树（整棵树 = 本次发布提交），把根目录的
 * `update.json` 换成 **Gitee 过渡版**（mirrors = gh-proxy → GitHub 直链，给 0.4.7 及更早
 * 老客户端读）后，造一个父提交为 `gitee-mirror` 的新提交，推到 Gitee 的 manifestBranch。
 * 发布 tag 也打在这个快照提交上，Release 附件照旧挂同名 tag。一次性建立快照链见
 * docs/update.md §19。
 *
 * 取树用 `HEAD:` 而不是 `HEAD^{tree}`：Windows 下 `run()` 走 cmd，`^` 是转义符，
 * 会把 `HEAD^{tree}` 吃成 `HEAD{tree}`（实测 rev-parse 直接失败）。
 */
function pushGiteeMirror(cfg, tag, giteeManifestPath) {
  const remote = cfg.gitee.remote;
  const mirrorBranch = cfg.gitee.mirrorBranch;
  const parent = git(["rev-parse", "--verify", `refs/heads/${mirrorBranch}`], { allowFail: true });
  if (parent.status !== 0) {
    die(
      `本地没有 Gitee 快照分支 ${mirrorBranch}`,
      "先按 docs/update.md §19 建立快照链（只需一次），再发版。",
    );
  }
  // 用临时 index 把 HEAD 的整棵树读出来，只替换根 update.json 为 Gitee 过渡版，再写回一棵新树。
  // 不能直接改工作区文件：GitHub 的 master 根 update.json 必须保持 GitHub 版。
  const tmpIndex = path.join(os.tmpdir(), `orbdrop-gitee-index-${process.pid}-${Date.now()}`);
  let tree;
  try {
    const env = { GIT_INDEX_FILE: tmpIndex };
    git(["read-tree", "HEAD:"], { env });
    const blob = git(["hash-object", "-w", giteeManifestPath]).stdout.trim();
    if (!blob) die("Gitee 过渡清单写不进 git 对象库", giteeManifestPath);
    git(["update-index", "--add", "--cacheinfo", `100644,${blob},${ASSET_NAMES.manifest}`], { env });
    tree = git(["write-tree"], { env }).stdout.trim();
  } finally {
    fs.rmSync(tmpIndex, { force: true });
  }
  if (!tree) die("Gitee 快照树创建失败", "git write-tree 没有输出 SHA。");
  const mirror = git([
    "-c", `user.name=${cfg.gitee.mirrorAuthorName}`,
    "-c", `user.email=${cfg.gitee.mirrorAuthorEmail}`,
    "commit-tree", tree,
    "-p", parent.stdout.trim(),
    "-m", `OrbDrop ${tag} snapshot`,
  ]).stdout.trim();
  if (!mirror) die("Gitee 快照提交创建失败", "git commit-tree 没有输出 SHA。");
  git(["branch", "-f", mirrorBranch, mirror]);
  git(["push", remote, `refs/heads/${mirrorBranch}:refs/heads/${cfg.gitee.manifestBranch}`], {
    inherit: true,
    label: `git push ${remote} ${mirrorBranch} → ${cfg.gitee.manifestBranch}（快照）`,
  });
  if (!REPUBLISH) {
    const mirrorTag = `gitee-${tag}`;
    if (git(["tag", "-l", mirrorTag]).stdout.trim()) {
      die(`本地镜像 tag ${mirrorTag} 已存在`, "确认这次不是重复发布；重复发布请用 --republish。");
    }
    git([
      "-c", `user.name=${cfg.gitee.mirrorAuthorName}`,
      "-c", `user.email=${cfg.gitee.mirrorAuthorEmail}`,
      "tag", "-a", mirrorTag, "-m", `OrbDrop ${tag} (Gitee mirror)`, mirror,
    ]);
    git(["push", remote, `refs/tags/${mirrorTag}:refs/tags/${tag}`], {
      inherit: true,
      label: `git push ${remote} ${tag}（Gitee 镜像 tag）`,
    });
  }
  return mirror;
}

async function publishRemote(cfg, tokens, ver, tag, notes, branch, githubFiles, giteeFile) {
  /* git：commit + tag + push（先落仓库，再建 Release —— GitHub 建 Release 时 tag 必须已存在） */
  step("本仓：commit + tag + push");
  if (!fs.existsSync(path.join(cfg.repoPath, ".git"))) {
    die(`本仓还不是 git 仓库：${cfg.repoPath}`, "先 git init 并提交。");
  }
  if (branch !== cfg.gitee.manifestBranch) {
    die(
      `本仓当前分支是 ${branch}，但客户端读 Gitee 清单的地址固定是 raw/${cfg.gitee.manifestBranch}/update.json`,
      `git -C "${cfg.repoPath}" checkout -B ${cfg.gitee.manifestBranch} 之后再造提交（raw 只走默认分支）。`,
    );
  }
  if (git(["tag", "-l", tag]).stdout.trim()) {
    if (!REPUBLISH) {
      die(
        `tag ${tag} 已存在（本地）`,
        `同版本重发：加 --republish（复用已发布的 tag 与 Release，只换清单与附件）；或换个版本号。`,
      );
    }
  } else if (REPUBLISH) {
    die(`--republish 要复用的 tag ${tag} 不存在`, "这一版还没发过 —— 去掉 --republish 走普通发布。");
  }
  // 只加发布相关路径：本仓工作树里常年有源码改动，`add -A` 会把它们一起卷进
  // `Released vX（产物与更新清单）` 这个提交里。assets/ 由根 `.gitignore` 忽略，不进 git。
  // 提交也必须带 `--only <路径>`：工作区里可能有**已暂存**的源码改动（用户正在做的事），
  // 裸 `git commit` 会把它们一并卷进发布提交，然后跟着推送出去。
  git(["add", "--", ASSET_NAMES.manifest, "CHANGELOG.md"]);
  if (!git(["status", "--porcelain", "--", ASSET_NAMES.manifest, "CHANGELOG.md"]).stdout.trim()) {
    die("本仓没有任何变更（要发的内容跟已提交的一模一样）", "换个版本号，或确认产物/清单确实更新了。");
  }
  git(["commit", "--only", "-m", `Released ${tag}（产物与更新清单）`, "--", ASSET_NAMES.manifest, "CHANGELOG.md"], {
    inherit: true,
    label: "git commit",
  });
  // 重发不碰 tag：它已经指向这一版最初那次提交，"移动已发布的 tag"会把两条历史打乱。
  if (!REPUBLISH) {
    git(["tag", "-a", tag, "-m", `OrbDrop ${tag}`], { inherit: true, label: "git tag" });
    ok(`已提交并打 tag ${tag}`);
  } else {
    ok(`已提交（--republish：tag ${tag} 保持不动）`);
  }
  for (const [platform, conf] of [["github", cfg.github], ["gitee", cfg.gitee]]) {
    const remote = conf.remote;
    const url = git(["remote", "get-url", remote], { allowFail: true });
    if (url.status !== 0) {
      die(`本仓没有配置远端 ${remote}`,
        `git -C "${cfg.repoPath}" remote add ${remote} git@${platform}.com:${conf.owner}/${conf.repo}.git`);
    }
    if (platform === "gitee" && cfg.gitee.mirrorBranch) {
      const mirror = pushGiteeMirror(cfg, tag, giteeFile.src);
      ok(`已推送 ${remote} → ${url.stdout.trim()}（${cfg.gitee.mirrorBranch} → ${cfg.gitee.manifestBranch} @ ${mirror.slice(0, 12)}）`);
      continue;
    }
    git(["push", remote, branch], { inherit: true, label: `git push ${remote} ${branch}（推送失败：代理/权限/仓库不存在，别忽略）` });
    if (!REPUBLISH) {
      git(["push", remote, `refs/tags/${tag}`], { inherit: true, label: `git push ${remote} ${tag}` });
    }
    ok(`已推送 ${remote} → ${url.stdout.trim()}`);
  }

  // GitHub Release 页面顶部先说清“下哪个”；Gitee 过渡 Release 只挂 update.json，单独写明去哪下安装包。
  const githubBody = `${downloadGuide(ver, githubFiles)}\n---\n\n${notes}`;
  const giteeBody = `${giteeTransitionGuide(cfg, tag)}\n---\n\n${notes}`;
  await publishGithub(cfg, tokens.github, tag, githubBody, githubFiles);
  await publishGitee(cfg, tokens.gitee, tag, giteeBody, branch, giteeFile);
  await verifyRemote(cfg, ver);
}

/** Release 页面顶部的“下载哪个”指引；只列本次真的上传了的附件。 */
function downloadGuide(ver, files) {
  const n = assetNames(ver.raw);
  const have = new Set(files.map((f) => f.name));
  const lines = ["**下载哪个？**", ""];
  if (have.has(n.exe)) lines.push(`- Windows：\`${n.exe}\`（单文件绿色版，无需安装）`);
  if (have.has(n.macosDmg)) {
    lines.push(
      `- macOS 首次安装：\`${n.macosDmg}\`${have.has(n.macos) ? `（\`${n.macos}\` 仅供应用内自动更新）` : ""}`,
    );
  } else if (have.has(n.macos)) {
    lines.push(`- macOS：\`${n.macos}\`（应用内自动更新包）`);
  }
  if (have.has(n.linux)) {
    const deb = have.has(n.linuxDeb) ? `；首次安装也可用 \`${n.linuxDeb}\`（Debian/Ubuntu，需手动升级）` : "";
    lines.push(`- Linux x86_64：\`${n.linux}\`（AppImage，支持应用内自更新）${deb}`);
  }
  const android = [];
  if (have.has(n.arm64)) android.push(`\`${n.arm64}\`（绝大多数手机）`);
  if (have.has(n.universal)) android.push(`\`${n.universal}\`（老机型/模拟器，拿不准选这个）`);
  if (android.length) lines.push(`- Android：${android.join("；")}`);
  lines.push("- `update.json` 供客户端读取，不需要手动下载。", "");
  return lines.join("\n");
}

/** Gitee 过渡 Release 顶部说明：这里只挂 update.json，安装包在 GitHub。 */
function giteeTransitionGuide(cfg, tag) {
  return [
    "> 本页只保留 `update.json`（Gitee 过渡清单：供 0.4.7 及更早的老客户端检查更新）。",
    `> 安装包与新客户端清单一律在 GitHub Release：https://github.com/${cfg.github.owner}/${cfg.github.repo}/releases/tag/${tag}`,
    "> 新客户端从 GitHub 直连或 gh-proxy 读取清单，不再依赖 Gitee。",
    "",
  ].join("\n");
}

/* ---------- GitHub ---------- */

async function publishGithub(cfg, token, tag, releaseBody, files) {
  const gh = cfg.github;
  step(`GitHub：${REPUBLISH ? `复用 Release ${tag}（先删旧附件再传新的）` : "建 Release 并上传附件"}`);
  let release;
  if (REPUBLISH) {
    const got = await fetchOrDie(
      `https://api.github.com/repos/${gh.owner}/${gh.repo}/releases/tags/${tag}`,
      { headers: githubHeaders(token), timeoutMs: 120_000 },
      `GitHub 取 Release ${tag}`,
    );
    if (got.status !== 200) die(`GitHub 上没有 tag ${tag} 的 Release（HTTP ${got.status}）`, [await bodySnippet(got), PUSHED_HINT].join("\n"));
    release = await got.json();
    ok(`Release #${release.id}（复用） · ${release.html_url ?? ""}`);
    // 说明也跟着刷新一次：清单里的 notes 变了，Release 页面上那句不该还是旧的。
    const patched = await fetchOrDie(
      `https://api.github.com/repos/${gh.owner}/${gh.repo}/releases/${release.id}`,
      {
        method: "PATCH",
        headers: { ...githubHeaders(token), "Content-Type": "application/json" },
        body: JSON.stringify({ name: tag, body: releaseBody, draft: false, prerelease: false }),
        timeoutMs: 120_000,
      },
      "GitHub 更新 Release 说明",
    );
    if (patched.status !== 200) warn(`更新 Release 说明失败（HTTP ${patched.status}），附件照旧上传`);
    for (const asset of release.assets ?? []) {
      const del = await fetchOrDie(
        `https://api.github.com/repos/${gh.owner}/${gh.repo}/releases/assets/${asset.id}`,
        { method: "DELETE", headers: githubHeaders(token), timeoutMs: 120_000 },
        `GitHub 删附件 ${asset.name}`,
      );
      // 404 = 已经不在了（重跑发布时正常）；其余非 2xx 要拦住 —— 留着旧附件的话，同名上传会 422。
      if (del.status !== 204 && del.status !== 404) {
        die(`GitHub 删旧附件失败（HTTP ${del.status}）：${asset.name}`, [await bodySnippet(del), PUSHED_HINT].join("\n"));
      }
      ok(`删掉旧附件 ${asset.name}`);
    }
  } else {
    const res = await fetchOrDie(
      `https://api.github.com/repos/${gh.owner}/${gh.repo}/releases`,
      {
        method: "POST",
        headers: { ...githubHeaders(token), "Content-Type": "application/json" },
        body: JSON.stringify({ tag_name: tag, name: tag, body: releaseBody, draft: false, prerelease: false }),
        timeoutMs: 120_000,
      },
      "GitHub 建 Release",
      "POST 不会自动重放（避免重复建 Release）：到 Releases 页面确认该 tag 是否已经建好；若已存在，重跑时加 --republish 复用并重传附件。",
    );
    if (res.status !== 201) die(`GitHub 建 Release 失败（HTTP ${res.status}）`, [await bodySnippet(res), PUSHED_HINT].join("\n"));
    release = await res.json();
    ok(`Release #${release.id} · ${release.html_url ?? ""}`);
  }
  // upload_url 形如 https://uploads.github.com/.../assets{?name,label}，模板段要去掉
  const uploadBase = String(release.upload_url).replace(/\{\?.*\}$/, "");
  for (const file of files) {
    const url = `${uploadBase}?name=${encodeURIComponent(file.name)}`;
    const up = await fetchOrDie(
      url,
      {
        method: "POST",
        headers: { ...githubHeaders(token), "Content-Type": ctypeOf(file.name) },
        body: fs.readFileSync(file.src),
        timeoutMs: 15 * 60 * 1000,
      },
      `GitHub 上传附件 ${file.name}`,
      "上传不会自动重放（大文件重传代价高，且同名附件会 422）：先到 Release 页面确认该附件是否已上传；有残缺就删掉它，或重跑并加 --republish（复用 Release、清掉旧附件后重传全部附件）。",
    );
    if (up.status !== 201) {
      const hint = up.status === 422 ? "同名附件已存在：先在 Release 页面删掉旧附件再重跑。" : undefined;
      die(
        `GitHub 上传附件失败（HTTP ${up.status}）：${file.name} → ${url}`,
        [hint, await bodySnippet(up), PUSHED_HINT].filter(Boolean).join("\n"),
      );
    }
    const info = await up.json();
    ok(`${file.name} · ${humanSize(file.size)} → ${info.browser_download_url ?? "uploaded"}`);
  }
}

/**
 * GitHub API 的请求头。
 *
 * **写成函数声明，不写 `const` 箭头**：调用它的 `publishGithub()` 是在**上面**的主流程里被调用的，
 * 而 `const` 不提升（在初始化之前访问就是 `ReferenceError: Cannot access 'githubHeaders' before
 * initialization`）。这个文件里所有被主流程调用的辅助函数都必须是函数声明 —— 实测踩过这一次，
 * 且只有真跑远端发布才会暴露（本机演练根本不走这条路）。
 */
function githubHeaders(token) {
  return {
    Authorization: `Bearer ${token}`,
    Accept: "application/vnd.github+json",
    "X-GitHub-Api-Version": "2022-11-28",
    "User-Agent": "orbdrop-release",
  };
}

/* ---------- Gitee ---------- */

async function publishGitee(cfg, token, tag, releaseBody, branch, file) {
  const gt = cfg.gitee;
  step(`Gitee：${REPUBLISH ? `重建 Release ${tag}（旧的那个连同附件一起删掉）` : "建 Release 并上传过渡清单 update.json"}（成功后只保留最新版本）`);

  // 重发先删旧的：Gitee 没有"删单个附件"，而且建同 tag 的 Release 要先让位。
  if (REPUBLISH) {
    const old = await findGiteeRelease(gt, token, tag);
    if (!old) die(`Gitee 上找不到 tag ${tag} 的 Release`, "这一版在 Gitee 上还没发过？去掉 --republish 走普通发布。");
    const del = await fetchOrDie(giteeApiUrl(gt, token, `releases/${old.id}`), { method: "DELETE", timeoutMs: 120_000 }, `Gitee 删 Release ${tag}`);
    // 404 = 已经不在了（重跑发布时正常）
    if (del.status !== 204 && del.status !== 200 && del.status !== 404) {
      die(`Gitee 删旧 Release 失败（HTTP ${del.status}）`, [await bodySnippet(del), PUSHED_HINT].join("\n"));
    }
    ok(`已删旧 Release #${old.id}（${tag}，连同它的附件）`);
  }

  // 官方 spec：POST /repos/{o}/{r}/releases 是 x-www-form-urlencoded，
  // 参数 access_token / tag_name / name / body / prerelease / target_commitish（后两个有默认值）
  const res = await fetchOrDie(
    `https://gitee.com/api/v5/repos/${gt.owner}/${gt.repo}/releases`,
    {
      method: "POST",
      headers: { "Content-Type": "application/x-www-form-urlencoded" },
      body: new URLSearchParams({
        access_token: token,
        tag_name: tag,
        name: tag,
        body: releaseBody,
        prerelease: "false",
        target_commitish: branch,
      }),
      timeoutMs: 120_000,
    },
    "Gitee 建 Release",
    "POST 不会自动重放：到 Gitee 发行版页面确认该 tag 是否已经建好；若已存在，重跑时加 --republish 会删掉旧 Release 后重建。",
  );
  if (res.status !== 201 && res.status !== 200) {
    die(`Gitee 建 Release 失败（HTTP ${res.status}）`, [await bodySnippet(res), PUSHED_HINT].join("\n"));
  }
  const release = await res.json();
  if (!release?.id) die("Gitee 建 Release 的响应里没有 id", JSON.stringify(release).slice(0, 400));
  ok(`Release #${release.id} · ${tag}`);

  // Gitee Release 只挂过渡版 update.json（附件名固定 update.json；安装包不再上传 Gitee）。
  // 附件是 multipart/form-data，字段名固定 `file`，access_token 也可以放在表单里。
  const form = new FormData();
  form.append("access_token", token);
  form.append("file", new Blob([fs.readFileSync(file.src)]), file.name);
  const up = await fetchOrDie(
    `https://gitee.com/api/v5/repos/${gt.owner}/${gt.repo}/releases/${release.id}/attach_files`,
    { method: "POST", body: form, timeoutMs: 30 * 60 * 1000 },
    `Gitee 上传附件 ${file.name}`,
    "上传不会自动重放：Gitee 不能删单个附件，重跑时加 --republish 会删除并重建该 tag 的整个 Release 后重传。",
  );
  if (up.status !== 201 && up.status !== 200) {
    die(`Gitee 上传附件失败（HTTP ${up.status}）：${file.name}`, [await bodySnippet(up), PUSHED_HINT].join("\n"));
  }
  const info = await up.json();
  ok(`${file.name} · ${humanSize(file.size)} → ${info.browser_download_url ?? "uploaded"}（Gitee 过渡版清单）`);

  await pruneOldGiteeReleases(gt, token, release.id, tag);
}

/**
 * Gitee 只保留最新版本：本次 Release 上传成功后，删除 Gitee 上其他所有旧 Release（连同附件）。
 *
 * 清理失败只告警、不 die：此时新版本已经发布完成，旧版本删不掉不应该把整次发布判为失败；
 * 但必须把手工清理提示打出来（旧 Release 里可能还挂着历史安装包附件，占着配额）。
 */
async function pruneOldGiteeReleases(gt, token, keepId, keepTag) {
  step(`Gitee：清理旧 Release（只保留 ${keepTag}）`);
  const api = (u) => giteeApiUrl(gt, token, u);
  const all = [];
  try {
    for (let page = 1; page <= 20; page++) {
      const got = await fetchSoft(api(`releases?per_page=100&page=${page}`), { timeoutMs: 60_000 });
      if (got.netError) {
        warn(`列出 Gitee Release 失败（${got.netError}），跳过旧版本清理`);
        return;
      }
      if (!got.res.ok) {
        warn(`列出 Gitee Release 失败（HTTP ${got.res.status}），跳过旧版本清理`);
        return;
      }
      const list = await got.res.json();
      if (!Array.isArray(list) || list.length === 0) break;
      all.push(...list);
      if (list.length < 100) break;
    }
  } catch (e) {
    warn(`列出 Gitee Release 失败（${e.message}），跳过旧版本清理`);
    return;
  }
  const old = all.filter((rel) => rel?.id && rel.id !== keepId);
  if (old.length === 0) {
    note("Gitee 没有需要清理的旧 Release");
    return;
  }
  let failed = 0;
  for (const rel of old) {
    const label = rel.tag_name || rel.name || String(rel.id);
    const got = await fetchSoft(api(`releases/${rel.id}`), { method: "DELETE", timeoutMs: 120_000 });
    if (got.netError) {
      failed++;
      warn(`删旧 Release #${rel.id}（${label}）失败：${got.netError}`);
      continue;
    }
    const del = got.res;
    if (del.status === 204 || del.status === 200 || del.status === 404) {
      ok(`已删旧 Release #${rel.id}（${label}，连同附件）`);
    } else {
      failed++;
      warn(`删旧 Release #${rel.id}（${label}）失败：HTTP ${del.status} ${await bodySnippet(del)}`);
    }
  }
  if (failed > 0) {
    warn(`有 ${failed} 个旧 Release 没删掉；请到 Gitee 发行版页面手工删除（Gitee 只保留最新版本）。`);
  }
}

/** Gitee API 的带 token 地址（v5 的多数接口认查询串里的 `access_token`，不认 Authorization 头）。 */
function giteeApiUrl(gt, token, rest) {
  return `https://gitee.com/api/v5/repos/${gt.owner}/${gt.repo}/${rest}${rest.includes("?") ? "&" : "?"}access_token=${encodeURIComponent(token)}`;
}

/**
 * 按 tag 找 Gitee 上已经发过的 Release（没有就返回 null）。
 *
 * 先试官方的按 tag 取（`releases/tags/<tag>`）；它拿不到时翻列表兜底 —— 这个接口在
 * "tag 名里带 `v` 前缀"这类情况下偶尔认不出来，而重发时必须准确定位到要删的那一个。
 */
async function findGiteeRelease(gt, token, tag) {
  const byTag = await fetchOrDie(giteeApiUrl(gt, token, `releases/tags/${encodeURIComponent(tag)}`), { timeoutMs: 120_000 }, `Gitee 取 Release ${tag}`);
  if (byTag.status === 200) {
    const rel = await byTag.json();
    if (rel?.id) return rel;
  } else if (byTag.status !== 404) {
    warn(`按 tag 取 Release 返回 HTTP ${byTag.status}，改用列表兜底`);
  }
  for (let page = 1; page <= 20; page++) {
    const listRes = await fetchOrDie(giteeApiUrl(gt, token, `releases?per_page=100&page=${page}`), { timeoutMs: 120_000 }, "Gitee 列 Release");
    if (!listRes.ok) {
      warn(`拿不到 Release 列表（HTTP ${listRes.status}）`);
      break;
    }
    const list = await listRes.json();
    if (!Array.isArray(list) || list.length === 0) break;
    const hit = list.find((r) => r.tag_name === tag);
    if (hit) return hit;
    if (list.length < 100) break;
  }
  return null;
}

/* ---------- 回读校验 ---------- */

/**
 * 只读校验用的请求：**网络层失败不当失败**。
 *
 * 发布是从**你本机**发起的，而国内直连 github.com 时通时不通（实测：同一条命令上一秒 200、
 * 下一秒 connect timeout）。那种情况下"回读校验 GitHub 那两条"失败只说明**本机此刻够不着它**，
 * 不是发布出了问题 —— 所以降级成警告并把它要人工确认的 URL 打出来。HTTP 层的问题（404、
 * 版本对不上、资产缺失）照旧**硬失败**：那才是真的发错了。
 */
async function fetchSoft(url, { timeoutMs = 60_000, ...init } = {}) {
  try {
    return { res: await fetch(url, { redirect: "follow", signal: AbortSignal.timeout(timeoutMs), ...init }) };
  } catch (e) {
    const cause = e.cause?.message ? ` / ${e.cause.message}` : "";
    return { netError: `${e.name === "TimeoutError" ? `超时（${timeoutMs}ms）` : e.message}${cause}` };
  }
}

function unreachable(url, why) {
  warn(`本机够不着 ${url}（${why}）`);
  warn(`  这只说明**这台机器**到那条路的网络不通，不代表发布失败 —— 稍后自己打开这个 URL 确认一下。`);
}

/**
 * 0.4.7 及更早的发布是旧形态：所有清单地址指向同一份清单（mirrors = [GitHub, Gitee]），
 * Gitee Release 挂全部安装包。0.4.8 起改为两份清单（GitHub 版 GitHub 直链优先；Gitee 过渡版
 * gh-proxy 优先、不含 gitee.com 产物链接），Gitee Release 只挂 update.json。
 * `--verify-only` 按版本选择校验口径，既能复核旧版本，也能复核新版本。
 */
function usesLegacyMirrorLayout(ver) {
  return ver.major === 0 && (ver.minor < 4 || (ver.minor === 4 && ver.patch <= 7));
}

/** 按清单形态校验每个产物的 mirrors，并把要回读的镜像地址加进 `assetUrls`。 */
function checkManifestMirrors(json, { url, variant, cfg, tag, assetUrls }) {
  const ghPrefix = `https://github.com/${cfg.github.owner}/${cfg.github.repo}/releases/download/${tag}/`;
  const problems = [];
  for (const table of ["desktop", "android"]) {
    for (const [key, art] of Object.entries(json[table] ?? {})) {
      const label = `${table}.${key}`;
      const mirrors = art?.mirrors;
      if (!Array.isArray(mirrors) || mirrors.length !== 2 || mirrors.some((m) => typeof m !== "string")) {
        problems.push(`${label}: mirrors 必须是 2 条地址`);
        continue;
      }
      const [first, second] = mirrors;
      if (variant === "legacy") {
        const hasGithub = mirrors.some((m) => m.startsWith(ghPrefix));
        const hasGitee = mirrors.some((m) => m.startsWith("https://gitee.com/"));
        if (!hasGithub || !hasGitee) {
          problems.push(`${label}: 旧版清单应含 GitHub 直链与 Gitee 两条产物镜像`);
          continue;
        }
      } else if (variant === "github") {
        if (!first.startsWith(ghPrefix) || second !== `${GH_PROXY_PREFIX}${first}`) {
          problems.push(`${label}: GitHub 版应为 [GitHub 直链, gh-proxy]，实际 ${JSON.stringify(mirrors)}`);
          continue;
        }
      } else {
        if (mirrors.some((m) => /gitee\.com/i.test(m))) {
          problems.push(`${label}: Gitee 过渡版不能含 gitee.com 产物链接：${JSON.stringify(mirrors)}`);
          continue;
        }
        if (
          !first.startsWith(`${GH_PROXY_PREFIX}${ghPrefix}`) ||
          second !== first.slice(GH_PROXY_PREFIX.length) ||
          !second.startsWith(ghPrefix)
        ) {
          problems.push(`${label}: Gitee 过渡版应为 [gh-proxy, GitHub 直链]，实际 ${JSON.stringify(mirrors)}`);
          continue;
        }
      }
      for (const m of mirrors) assetUrls.add(m);
    }
  }
  if (problems.length) {
    die(`清单 mirrors 校验失败：${url}`, `${problems.join("\n")}\n${PUSHED_HINT}`);
  }
}

/** 除 mirrors 外两份清单必须逐字段一致（version/versionCode/notes/pubDate 与每个产物的 size/sha256/sig）。 */
function assertManifestsMatch(a, b) {
  for (const field of ["version", "versionCode", "notes", "pubDate"]) {
    if (JSON.stringify(a[field]) !== JSON.stringify(b[field])) {
      die(
        `两份清单字段不一致（${field}）`,
        `GitHub 版=${JSON.stringify(a[field])}\nGitee 过渡版=${JSON.stringify(b[field])}\n${PUSHED_HINT}`,
      );
    }
  }
  for (const table of ["desktop", "android"]) {
    const aKeys = Object.keys(a[table] ?? {}).sort();
    const bKeys = Object.keys(b[table] ?? {}).sort();
    if (JSON.stringify(aKeys) !== JSON.stringify(bKeys)) {
      die(
        `两份清单的 ${table} 档位不一致`,
        `GitHub 版=${aKeys.join(",")}\nGitee 过渡版=${bKeys.join(",")}\n${PUSHED_HINT}`,
      );
    }
    for (const key of aKeys) {
      for (const field of ["size", "sha256", "sig"]) {
        const av = a[table][key]?.[field];
        const bv = b[table][key]?.[field];
        if (JSON.stringify(av) !== JSON.stringify(bv)) {
          die(
            `两份清单的 ${table}.${key}.${field} 不一致`,
            `GitHub 版=${JSON.stringify(av)}\nGitee 过渡版=${JSON.stringify(bv)}\n${PUSHED_HINT}`,
          );
        }
      }
    }
  }
}

async function verifyRemote(cfg, ver) {
  const legacy = usesLegacyMirrorLayout(ver);
  step(
    legacy
      ? "回读校验（旧版清单形态）：全部清单地址 + 每个资产 URL（GitHub 资产 + Gitee 资产）"
      : "回读校验：GitHub 版清单（GitHub 直连 + gh-proxy）、Gitee 过渡清单（Release 附件 + raw）与全部资产 URL（GitHub 直链 + gh-proxy）",
  );
  // 资产 URL 从**清单本身**取：这样 `--verify-only` 也能校验 macOS 等所有已发布的档位，
  // 不依赖本次命令行有没有带 `--macos-zip`。
  const assetUrls = new Set();
  // 同域第一次网络失败后，后续地址不再每条等满超时（国内直连 github.com 经常整域不通）。
  const unreachableHosts = new Map();
  const hostOf = (url) => {
    try {
      return new URL(url).host;
    } catch {
      return url;
    }
  };
  const skipUnreachable = (url, host) => {
    warn(`本机够不着 ${url}（${host} 已判定不可达：${unreachableHosts.get(host)}；跳过重复等待）`);
  };
  const tag = tagOf(cfg, ver.raw);
  const seen = { github: null, gitee: null };
  for (const endpoint of manifestEndpoints(cfg)) {
    const { url, label } = endpoint;
    const variant = legacy ? "legacy" : endpoint.variant;
    const host = hostOf(url);
    if (unreachableHosts.has(host)) {
      skipUnreachable(url, host);
      continue;
    }
    const got = await readManifest(url, 3);
    if (got.netError) {
      unreachableHosts.set(host, got.netError);
      unreachable(url, got.netError);
      continue;
    }
    let json;
    try {
      json = JSON.parse(got.body);
    } catch (e) {
      die(`清单不是合法 JSON：${url}`, `${e.message}\n前 200 字符：${got.body.slice(0, 200)}`);
    }
    if (json.version !== ver.raw) {
      die(
        `清单版本对不上：${url} 里是 ${json.version}，本次发布 ${ver.raw}`,
        `多半是 CDN 缓存，或 GitHub 的 \`latest\` 别名指到了别的 Release。\n${PUSHED_HINT}`,
      );
    }
    // 清单必须包含每一次发版的全部平台档位；缺一个端都不能算发布完成。
    // 0.4.2 及更早版本早于 Linux 支持，回读旧版本时不强制要求 linux-x86_64。
    const requiredPlatforms = [
      ["desktop", "windows-x86_64", "Windows 桌面端"],
      ["desktop", "macos-universal", "macOS 通用包"],
    ];
    if (!(ver.major === 0 && ver.minor === 4 && ver.patch <= 2)) {
      requiredPlatforms.push(["desktop", "linux-x86_64", "Linux x86_64 产物"]);
    }
    requiredPlatforms.push(
      ["android", "universal", "Android 通用包"],
      ["android", "arm64-v8a", "Android arm64 包"],
    );
    for (const [table, key, label] of requiredPlatforms) {
      if (!json[table]?.[key]) {
        die(
          `发布清单缺少 ${label}（${table}.${key}）：${url}`,
          "每次发版必须包含 Windows / macOS / Linux / Android 全部端产物。",
        );
      }
    }
    checkManifestMirrors(json, { url, variant, cfg, tag, assetUrls });
    const bucket = legacy ? "github" : endpoint.variant;
    if (seen[bucket]) assertManifestsMatch(seen[bucket], json);
    else seen[bucket] = json;
    ok(`清单 OK（${label} · version=${json.version}，已收集 ${assetUrls.size} 条资产地址）：${url}`);
  }
  if (!legacy && seen.github && seen.gitee) {
    assertManifestsMatch(seen.github, seen.gitee);
    ok("GitHub 版与 Gitee 过渡清单除 mirrors 外字段一致");
  }
  if (assetUrls.size === 0) {
    die("清单里没有任何资产地址", "所有清单地址都读不到内容？检查 Release 附件与 Gitee 过渡清单。");
  }
  const checkAsset = async (url) => {
    const host = hostOf(url);
    if (unreachableHosts.has(host)) {
      skipUnreachable(url, host);
      return;
    }
    const got = await fetchSoft(url, { headers: { Range: "bytes=0-0" }, timeoutMs: VERIFY_ASSET_TIMEOUT_MS });
    if (got.netError) {
      if (!unreachableHosts.has(host)) unreachableHosts.set(host, got.netError);
      unreachable(url, got.netError);
      return;
    }
    const res = got.res;
    if (res.status !== 200 && res.status !== 206) {
      die(`资产 URL 校验失败（HTTP ${res.status}）：${url}`, [await bodySnippet(res), PUSHED_HINT].join("\n"));
    }
    try {
      await res.body?.cancel();
    } catch {
      /* 只取了一个字节就断开，cancel 报错无所谓 */
    }
    ok(`HTTP ${res.status} ${url}`);
  };
  // 有限并发 + 同域短路：最坏情况只等 1 条清单超时 + 1 条资产超时（约 27s），而不是每条都等 60s。
  const queue = [...assetUrls];
  await Promise.all(
    Array.from({ length: Math.min(VERIFY_ASSET_CONCURRENCY, queue.length) }, async () => {
      while (queue.length) await checkAsset(queue.shift());
    }),
  );
}

/** 读清单：HTTP 层失败重试（GitHub 的 `latest/download` 别名刚建完 Release 有缓存延迟）。 */
async function readManifest(url, attempts) {
  let last = "";
  for (let i = 1; i <= attempts; i++) {
    const got = await fetchSoft(url, { timeoutMs: VERIFY_MANIFEST_TIMEOUT_MS });
    if (got.netError) return { netError: got.netError }; // 网络不通：重试也没有意义，交给调用方降级
    if (got.res.ok) return { body: await got.res.text() };
    last = `HTTP ${got.res.status} ${await bodySnippet(got.res)}`;
    if (i < attempts) {
      warn(`第 ${i}/${attempts} 次读失败（${last}），5s 后重试`);
      await sleep(5000);
    }
  }
  die(`读清单失败：${url}`, `${last}\n确认该 Release 不是 draft/prerelease（否则 latest 别名不指它）；Gitee 那条确认过渡 Release/快照分支已有 update.json。`);
}

/* ---------- HTTP 小工具 ---------- */

async function fetchOrDie(url, { timeoutMs = 60_000, retries, retryDelayMs = 2000, ...init } = {}, label, hint) {
  const method = String(init.method ?? "GET").toUpperCase();
  // 幂等请求（GET/HEAD/PATCH/DELETE）走有限重试（网络失败与 408/425/429/5xx）；
  // POST（建 Release、上传附件）不自动重放 —— 第一次可能已在服务端生效、只是响应丢了，
  // 自动重试会重复建 Release / 传附件；失败时通过 hint 给出明确的确认与恢复路径。
  const attempts = retries ?? (["GET", "HEAD", "PATCH", "DELETE"].includes(method) ? 3 : 1);
  try {
    return await fetchWithRetry(url, init, {
      attempts,
      timeoutMs,
      retryDelayMs,
      onRetry: ({ attempt, attempts: total, reason, retryInMs }) => {
        warn(`${label} 第 ${attempt}/${total} 次失败（${reason}），${Math.round(retryInMs / 1000)}s 后重试…`);
      },
    });
  } catch (e) {
    const cause = e.cause?.message ? ` / ${e.cause.message}` : "";
    die(
      `${label} 请求失败：${url}`,
      `${e.name === "TimeoutError" ? `超时（${timeoutMs}ms）` : e.message}${cause}${
        process.env.HTTPS_PROXY || process.env.https_proxy ? `（当前代理 ${process.env.HTTPS_PROXY ?? process.env.https_proxy}）` : "（github.com 本机连不上时，只有配了代理才能走远端模式）"
      }${hint ? `\n${hint}` : ""}`,
    );
  }
}

async function bodySnippet(res) {
  try {
    return (await res.text()).slice(0, 400);
  } catch {
    return "";
  }
}

/** 附件上传的 Content-Type（同样必须是函数声明：调用点在主流程里，见 `githubHeaders` 的注释）。 */
function ctypeOf(name) {
  return name.endsWith(".json") ? "application/json" : "application/octet-stream";
}