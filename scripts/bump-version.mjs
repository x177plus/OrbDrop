#!/usr/bin/env node
/**
 * 一处改版本号，四处同步写：`package.json`、`package-lock.json`、`src-tauri/tauri.conf.json`、`src-tauri/Cargo.toml`。
 *
 * 为什么要脚本而不是手改：这四个文件任何一个漏改，产物里的版本号就跟你以为的不一致 ——
 * `tauri.conf.json` 决定 exe / APK 内部烙的版本与安卓 versionCode，`Cargo.toml` 决定 crate 版本。
 * `scripts/release.mjs` 会拿它们跟 `--version` 对账，对不上直接失败（宁可在这一步炸，
 * 也别发一个"清单写 0.0.2、APK 里其实是 0.0.1"的版本出去）。
 *
 * 写入前会先读取并校验全部目标文件、在内存里生成全部新内容；任何一步失败都不落盘。
 * 真写入时若某个文件失败，会把已经写过的文件回滚，并明确报告哪些文件恢复了、哪些没有。
 *
 * Cargo.lock **故意不碰**：里面是 cargo 算出来的依赖图，手改版本行只会让下次 cargo 报
 * 不一致；跑一次 cargo 命令它自己会同步（改完 Cargo.toml 后随手 `cargo check` 一下即可）。
 *
 * 用法：
 *   node scripts/bump-version.mjs 0.0.2
 *   npm run bump -- 0.0.2
 *   node scripts/bump-version.mjs --check
 */
import fs from "node:fs";
import path from "node:path";
import process from "node:process";
import { CARGO_TOML, PACKAGE_JSON, ROOT, TAURI_CONF, die, log, note, ok, parseVersion, rel, step } from "./lib/release-common.mjs";

const USAGE = `用法：
  node scripts/bump-version.mjs <版本号>
  node scripts/bump-version.mjs --check

  版本号要形如 0.0.2 / 1.2.3 / 1.2.3-beta.1（semver，三段数字）。
  会同时写入：
    package.json
    package-lock.json（顶层 version 与 packages[""]，不动依赖树）
    src-tauri/tauri.conf.json
    src-tauri/Cargo.toml
  Cargo.lock 不手改（交给 cargo 自己更新）。

  --check 只校验上述文件里的版本号是否一致，不修改任何文件；不一致时非零退出。`;

const argv = process.argv.slice(2);
if (argv.includes("--help") || argv.includes("-h")) {
  log(USAGE);
  process.exit(0);
}
const checkOnly = argv.includes("--check");
const unknownFlags = argv.filter((a) => a.startsWith("-") && a !== "--check");
if (unknownFlags.length) die(`无法识别的参数：${unknownFlags.join("、")}`, USAGE);
const positional = argv.filter((a) => !a.startsWith("-"));
if (checkOnly) {
  if (positional.length) die("--check 只做校验，不能同时给版本号", USAGE);
} else if (positional.length !== 1) {
  die(positional.length ? "只能给一个版本号" : "没有给版本号", USAGE);
}
const version = checkOnly ? null : parseVersion(positional[0]);

function readText(file) {
  try {
    return fs.readFileSync(file, "utf8");
  } catch (err) {
    die(`读不出 ${rel(file)}`, err?.message ?? String(err));
  }
}

function parseJson(file, text) {
  try {
    return JSON.parse(text);
  } catch (err) {
    die(`${rel(file)} 不是合法 JSON`, err?.message ?? String(err));
  }
}

/** 把 JSON 文件里**第一个** `"version": "<current>"` 换掉（顶层 version 就是第一个）。 */
function replaceJsonVersion(file, text, current, target) {
  const escaped = current.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const re = new RegExp(`("version"\\s*:\\s*")${escaped}(")`);
  const hits = text.match(new RegExp(re, "g")) ?? [];
  if (hits.length === 0) {
    die(`${rel(file)} 里找不到当前版本 "version": "${current}"`,
      "文件被改过格式？先手动确认这个文件里的 version 字段。");
  }
  return text.replace(re, `$1${target}$2`);
}

/**
 * 解析 Cargo.toml 的 `[package]` 段：只认这一段里的 version —— 依赖项里也有一堆
 * `version = "2"`，全文替换会把 `tauri = { version = "2" }` 之类的改坏。
 */
function parseCargoPackage(text) {
  const pkgAt = text.search(/^\[package\]\s*$/m);
  if (pkgAt < 0) die(`${rel(CARGO_TOML)} 里找不到 [package] 段`, "文件结构不是标准 Cargo 清单？");
  const after = text.slice(pkgAt);
  const nextSection = after.slice(1).search(/^\[/m);
  const sectionEnd = nextSection < 0 ? after.length : pkgAt + 1 + nextSection;
  const section = text.slice(pkgAt, sectionEnd);
  const lines = [...section.matchAll(/^version\s*=/gm)];
  if (lines.length === 0) {
    die(`${rel(CARGO_TOML)} 的 [package] 段里找不到 version 字段`, "文件结构不是标准 Cargo 清单？");
  }
  if (lines.length > 1) {
    die(`${rel(CARGO_TOML)} 的 [package] 段里有多个 version 字段`, "文件结构异常，先手动确认。");
  }
  const m = /^(version\s*=\s*")([^"]*)(")/m.exec(section);
  if (!m) {
    die(`${rel(CARGO_TOML)} 的 [package] 段里 version 不是单行字符串`, "文件结构不是标准 Cargo 清单？");
  }
  return { version: m[2], pkgAt, sectionEnd, section, m };
}

function replaceCargoVersion(text, parsed, target) {
  const before = parsed.section.slice(0, parsed.m.index);
  const after = parsed.section.slice(parsed.m.index + parsed.m[0].length);
  const nextSection = `${before}${parsed.m[1]}${target}${parsed.m[3]}${after}`;
  return text.slice(0, parsed.pkgAt) + nextSection + text.slice(parsed.sectionEnd);
}

function readLockfile() {
  const file = path.join(ROOT, "package-lock.json");
  if (!fs.existsSync(file)) return null;
  const text = readText(file);
  const lock = parseJson(file, text);
  if (lock === null || typeof lock !== "object" || Array.isArray(lock)) {
    die(`${rel(file)} 顶层不是对象`, "package-lock.json 结构异常。");
  }
  const hasPackages = Object.hasOwn(lock, "packages");
  if (
    hasPackages &&
    (lock.packages === null || typeof lock.packages !== "object" || Array.isArray(lock.packages))
  ) {
    die(`${rel(file)} 的 packages 不是对象`, "package-lock.json 结构异常。");
  }
  const root = hasPackages ? lock.packages[""] : undefined;
  if (hasPackages && lock.packages[""] !== undefined && (root === null || typeof root !== "object" || Array.isArray(root))) {
    die(`${rel(file)} 的 packages[""] 不是对象`, "package-lock.json 结构异常。");
  }
  if (root && root.version !== undefined && typeof root.version !== "string") {
    die(`${rel(file)} 的 packages[""].version 不是字符串`, "package-lock.json 结构异常。");
  }
  if (lock.version !== undefined && typeof lock.version !== "string") {
    die(`${rel(file)} 的顶层 version 不是字符串`, "package-lock.json 结构异常。");
  }
  return {
    file,
    text,
    lock,
    root,
    topVersion: typeof lock.version === "string" ? lock.version : null,
    rootVersion: typeof root?.version === "string" ? root.version : null,
  };
}

// ── 读取并校验全部目标文件（此阶段绝不写盘）────────────────────────────────
const pkgText = readText(PACKAGE_JSON);
const pkgJson = parseJson(PACKAGE_JSON, pkgText);
if (pkgJson === null || typeof pkgJson !== "object" || Array.isArray(pkgJson) || typeof pkgJson.version !== "string") {
  die(`${rel(PACKAGE_JSON)} 读不出 version`, "顶层 version 字段缺失或不是字符串。");
}

const tauriText = readText(TAURI_CONF);
const tauriJson = parseJson(TAURI_CONF, tauriText);
if (tauriJson === null || typeof tauriJson !== "object" || Array.isArray(tauriJson) || typeof tauriJson.version !== "string") {
  die(`${rel(TAURI_CONF)} 读不出 version`, "顶层 version 字段缺失或不是字符串。");
}

const cargoText = readText(CARGO_TOML);
const cargoParsed = parseCargoPackage(cargoText);

const lockInfo = readLockfile();

if (checkOnly) {
  const entries = [
    { label: rel(PACKAGE_JSON), version: pkgJson.version },
    ...(lockInfo
      ? [
          ...(lockInfo.topVersion !== null
            ? [{ label: `${rel(lockInfo.file)}（version）`, version: lockInfo.topVersion }]
            : []),
          ...(lockInfo.rootVersion !== null
            ? [{ label: `${rel(lockInfo.file)}（packages[""]）`, version: lockInfo.rootVersion }]
            : []),
        ]
      : [{ label: "package-lock.json", version: "（文件不存在，跳过）" }]),
    { label: rel(TAURI_CONF), version: tauriJson.version },
    { label: rel(CARGO_TOML), version: cargoParsed.version },
  ];
  const compare = entries.filter((entry) => !entry.version.startsWith("（"));
  const unique = [...new Set(compare.map((entry) => entry.version))];
  if (unique.length === 1) {
    ok(`版本一致：${unique[0]}（package.json / package-lock.json / src-tauri/tauri.conf.json / src-tauri/Cargo.toml）`);
    if (!lockInfo) note("没有 package-lock.json，已跳过");
    log();
    process.exit(0);
  }
  die(
    "版本号不一致",
    entries.map((entry) => `${entry.label.padEnd(38)} ${entry.version}`).join("\n  "),
  );
}

step(`版本号 ${pkgJson.version} → ${version.raw}`);

// ── 在内存里生成全部修改结果（此阶段仍不写盘）────────────────────────────
const changes = [];

function planChange(file, before, after, summary) {
  if (after === before) return;
  changes.push({ file, before, after, summary });
}

planChange(
  PACKAGE_JSON,
  pkgText,
  pkgJson.version === version.raw ? pkgText : replaceJsonVersion(PACKAGE_JSON, pkgText, pkgJson.version, version.raw),
  `${rel(PACKAGE_JSON).padEnd(28)} ${pkgJson.version} → ${version.raw}`,
);

if (lockInfo) {
  if (!lockInfo.root && lockInfo.topVersion === null) {
    note("package-lock.json 里没有顶层 version 也没有根条目（旧格式？），跳过");
  } else {
    const { file, text, lock, root } = lockInfo;
    const beforeTop = lockInfo.topVersion ?? "(无)";
    const beforeRoot = lockInfo.rootVersion ?? "(无)";
    if (lockInfo.topVersion !== null) lock.version = version.raw;
    if (root) {
      if (lockInfo.rootVersion !== null) root.version = version.raw;
      if (pkgJson.license) root.license = pkgJson.license;
    }
    const next = `${JSON.stringify(lock, null, 2)}\n`;
    planChange(
      file,
      text,
      next,
      `${rel(file).padEnd(28)} version ${beforeTop} → ${version.raw} / packages[""] ${beforeRoot} → ${version.raw}`,
    );
  }
} else {
  note("没有 package-lock.json，跳过");
}

planChange(
  TAURI_CONF,
  tauriText,
  tauriJson.version === version.raw ? tauriText : replaceJsonVersion(TAURI_CONF, tauriText, tauriJson.version, version.raw),
  `${rel(TAURI_CONF).padEnd(28)} ${tauriJson.version} → ${version.raw}`,
);

planChange(CARGO_TOML, cargoText, replaceCargoVersion(cargoText, cargoParsed, version.raw),
  `${rel(CARGO_TOML).padEnd(28)} ${cargoParsed.version} → ${version.raw}`);

if (changes.length === 0) {
  ok("四处已经是这个版本号，没改它们。");
  log();
  process.exit(0);
}

// ── 全部准备成功后才写盘；写入失败回滚已写文件并说明 ─────────────────────
const written = [];
let failure = null;
for (const change of changes) {
  try {
    fs.writeFileSync(change.file, change.after);
    written.push(change);
  } catch (err) {
    failure = { change, err };
    break;
  }
}

if (failure) {
  const rollbackErrors = [];
  for (const change of [...written].reverse()) {
    try {
      fs.writeFileSync(change.file, change.before);
    } catch (err) {
      rollbackErrors.push(`${rel(change.file)}：${err?.message ?? err}`);
    }
  }
  const notWritten = changes
    .filter((change) => change !== failure.change && !written.includes(change))
    .map((change) => rel(change.file));
  const details = [
    `写入失败：${rel(failure.change.file)}（${failure.err?.message ?? failure.err}）`,
    written.length ? `已回滚：${written.map((change) => rel(change.file)).join("、")}` : "尚未写入任何文件",
    rollbackErrors.length
      ? `回滚失败（工作区版本可能不一致，请手动检查）：${rollbackErrors.join("；")}`
      : "已写入的文件均已恢复原内容",
    ...(notWritten.length ? [`未写入：${notWritten.join("、")}`] : []),
  ];
  die("版本更新失败，已中止", details.join("\n  "));
}

for (const change of changes) ok(change.summary);

note(`安卓 versionCode（major*1000000 + minor*1000 + patch，Tauri 的算法）：${version.code}`);
note("Cargo.lock 没动：在 src-tauri/ 下跑一次 cargo check（或 cargo build）它会自己同步。");
log();
