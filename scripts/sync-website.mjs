#!/usr/bin/env node
/**
 * 把 `update.json` 的发布数据同步到官网仓库（默认 `../../_websites/orbdrop`）。
 *
 * `scripts/release.mjs` 在远端发布并校验成功后会自动调用同一套逻辑；
 * 这个脚本用于补同步或单独重跑。
 *
 * 用法：
 *   npm run sync:website
 *   npm run sync:website -- --dry-run
 *   npm run sync:website -- --website E:/177plus/_websites/orbdrop --no-push
 */
import fs from "node:fs";
import path from "node:path";
import process from "node:process";
import { ROOT, die, loadConfig, log, note, ok, rel, step } from "./lib/release-common.mjs";
import { syncWebsiteRelease } from "./lib/website-sync.mjs";

const USAGE = `用法：node scripts/sync-website.mjs [选项]

  --manifest <文件>   发布清单路径（默认本仓根目录 update.json）
  --website <目录>    官网仓库本地路径（默认 scripts/release.local.json 的 website.repoPath，
                      再退到 ../../_websites/orbdrop；也可用环境变量 ORBDROP_WEBSITE_DIR）
  --dry-run           只检查将要同步的版本与日期，不写文件、不提交、不推送
  --no-push           写入并提交到官网仓库，但不推送（不触发 Vercel 部署）

  release.mjs 远端发布完成后会自动执行同步；只有单独补同步时才需要手动运行。`;

const argv = process.argv.slice(2);
if (argv.includes("--help") || argv.includes("-h")) {
  log(USAGE);
  process.exit(0);
}
const flag = (name) => argv.includes(name);
const opt = (name) => {
  const i = argv.indexOf(name);
  if (i < 0) return undefined;
  const value = argv[i + 1];
  if (value === undefined || value.startsWith("--")) die(`参数 ${name} 后面要跟一个值`, USAGE);
  return value;
};
const valueIdx = new Set();
for (const name of ["--manifest", "--website"]) {
  const i = argv.indexOf(name);
  if (i >= 0) valueIdx.add(i + 1);
}
const unknown = argv.filter(
  (a, i) =>
    a.startsWith("-") &&
    !["--dry-run", "--no-push", "--help", "-h", "--manifest", "--website"].includes(a) &&
    !valueIdx.has(i),
);
if (unknown.length) die(`无法识别的参数：${unknown.join("、")}`, USAGE);

const manifestPath = path.resolve(ROOT, opt("--manifest") ?? "update.json");
if (!fs.existsSync(manifestPath)) {
  die(`找不到发布清单：${rel(manifestPath)}`, "先完成一次发布（release.mjs 会生成 update.json），或用 --manifest 指定文件。");
}
let manifest;
try {
  manifest = JSON.parse(fs.readFileSync(manifestPath, "utf8"));
} catch (e) {
  die(`发布清单不是合法 JSON：${rel(manifestPath)}`, e.message);
}

const cfg = loadConfig();
const dryRun = flag("--dry-run");
const noPush = flag("--no-push");

step(`同步官网发布数据（来源 ${rel(manifestPath)}）`);
try {
  const result = await syncWebsiteRelease(manifest, cfg, {
    dryRun,
    noPush,
    websiteDir: opt("--website"),
  });
  if (result.status === "skipped") {
    die(result.reason, "设置 ORBDROP_WEBSITE_DIR 或 scripts/release.local.json 的 website.repoPath；官网源文件在 <官网仓库>/src/data/site.ts。");
  } else if (result.status === "unchanged") {
    ok(`官网发布数据已是最新（v${result.version} · ${result.released}）`);
  } else if (result.status === "dry-run") {
    note(`将同步 v${result.version} · ${result.released} → ${result.websiteDir}`);
    note("--dry-run：没有写文件、提交或推送");
  }
  log();
} catch (e) {
  die(`官网同步失败：${e instanceof Error ? e.message : String(e)}`, "主项目发布不受影响；修好后重新执行 npm run sync:website。");
}
