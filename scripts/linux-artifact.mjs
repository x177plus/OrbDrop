#!/usr/bin/env node
/**
 * 在 Linux 上构建 AppImage + .deb，并把它们收进 `assets/<tag>/`。
 *
 * 用法（必须在 x86_64 Linux 上跑）：
 *   node scripts/linux-artifact.mjs                # 构建 AppImage + deb
 *   node scripts/linux-artifact.mjs --no-build     # 用现有产物重新收集
 *   node scripts/linux-artifact.mjs --dry-run      # 只打印计划（任意平台可跑，便于检查流程）
 *
 * 产物：
 *   `assets/<tag>/OrbDrop_<版本>_linux_x86_64.AppImage`（自更新用）
 *   `assets/<tag>/OrbDrop_<版本>_linux_x86_64.deb`（直接安装用）
 *
 * 发布机统一用 `release.mjs --linux-appimage <...> --linux-deb <...>` 签名、写清单、上传
 * GitHub Release（Gitee 只保留过渡 update.json）；本脚本只负责产出文件与核对大小/哈希。
 */
import fs from "node:fs";
import path from "node:path";
import process from "node:process";

import {
  ROOT,
  assetNames,
  die,
  humanSize,
  ok,
  run,
  sha256File,
  step,
  tauriVersion,
} from "./lib/release-common.mjs";

const USAGE = `用法：node scripts/linux-artifact.mjs [选项]

  --no-build        跳过构建，直接收集现有 bundle 产物
  --dry-run         只打印构建/产物路径，不要求 Linux 平台也不真正构建
  -h, --help        显示本帮助`;

const args = process.argv.slice(2);
const noBuild = args.includes("--no-build");
const dryRun = args.includes("--dry-run");
if (args.includes("--help") || args.includes("-h")) {
  console.log(USAGE);
  process.exit(0);
}
const known = new Set(["--no-build", "--dry-run", "--help", "-h"]);
const unknown = args.filter((a) => a.startsWith("-") && !known.has(a));
if (unknown.length) die(`无法识别的参数：${unknown.join("、")}`, USAGE);

if (!dryRun && process.platform !== "linux") {
  die(
    "Linux 的 AppImage / .deb 只能在 x86_64 Linux 上构建（Tauri 需要 WebKitGTK 与 Linux 打包工具）",
    "在 Linux 机器或 GitHub Actions 的 ubuntu-22.04 runner 上运行本脚本，再把两个产物交给 release.mjs。",
  );
}
if (!dryRun && process.arch !== "x64") {
  die(`当前只支持 x86_64 Linux 产物（本机架构 ${process.arch}）`, "在 x86_64 Linux 上构建。");
}

const version = tauriVersion();
const tag = `v${version}`;
const NAMES = assetNames(version);
const bundleDir = path.join(ROOT, "src-tauri", "target", "release", "bundle");
const appImageSrc = path.join(bundleDir, "appimage", `OrbDrop_${version}_amd64.AppImage`);
const debSrc = path.join(bundleDir, "deb", `OrbDrop_${version}_amd64.deb`);
const outDir = path.join(ROOT, "assets", tag);
const appImageOut = path.join(outDir, NAMES.linux);
const debOut = path.join(outDir, NAMES.linuxDeb);
const buildArgs = ["run", "tauri", "--", "build", "--bundles", "appimage,deb"];

if (dryRun) {
  step(`Linux 产物计划（v${version}，dry-run 不构建）`);
  console.log(`  构建命令：npm ${buildArgs.join(" ")}`);
  console.log(`  AppImage 源：${appImageSrc}`);
  console.log(`  deb 源：${debSrc}`);
  console.log(`  AppImage 输出：${appImageOut}`);
  console.log(`  deb 输出：${debOut}`);
  console.log(`
构建完成后在发布机上执行：
  node scripts/release.mjs --version ${version} --notes "..." \\
    --macos-zip <macOS zip> --macos-dmg <macOS dmg> \\
    --linux-appimage "${appImageOut}" --linux-deb "${debOut}"
`);
  process.exit(0);
}

if (!noBuild) {
  step("构建 Linux 产物（tauri build --bundles appimage,deb）");
  run("npm", buildArgs, {
    inherit: true,
    label: "Linux 构建（tauri build --bundles appimage,deb）",
  });
  ok("构建完成");
} else {
  step("跳过构建（--no-build）");
}

for (const [label, src, out, mode] of [
  ["AppImage", appImageSrc, appImageOut, 0o755],
  ["deb", debSrc, debOut, 0o644],
]) {
  if (!fs.existsSync(src)) {
    die(
      `找不到 ${label} 产物：${src}`,
      "先去掉 --no-build 构建一次；或确认 Tauri 的 Linux bundle 目录没有变（AppImage 在 bundle/appimage，deb 在 bundle/deb）。",
    );
  }
  const size = fs.statSync(src).size;
  if (size === 0) die(`${label} 产物是空文件：${src}`);
  fs.mkdirSync(outDir, { recursive: true });
  fs.copyFileSync(src, out);
  fs.chmodSync(out, mode);
  const sha = await sha256File(out);
  ok(`${label} 产物：${out}`);
  ok(`${label} 大小：${humanSize(size)} · sha256：${sha}`);
}

console.log(`
下一步（在发布机上）：
  node scripts/release.mjs --version ${version} --notes "..." \\
    --macos-zip <macOS zip> --macos-dmg <macOS dmg> \\
    --linux-appimage "${appImageOut}" --linux-deb "${debOut}"
`);
