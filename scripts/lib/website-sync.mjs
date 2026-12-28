/**
 * 把主仓的发布元数据（`update.json`）同步到独立官网仓库 `OrbDrop-website`。
 *
 * 只同步结构化字段：版本号、发布日期、下载文件名 / 大小 / SHA-256 / 镜像链接。
 * 官网的文案、FAQ、功能截图不在这里改 —— 大版本或界面改版时人工处理。
 *
 * 官网消费的生成文件是 `src/data/release.json`。同步脚本只写这一个文件并只提交它，
 * 官网仓库里其他未提交的改动不会被卷进提交。
 */
import fs from "node:fs";
import path from "node:path";
import process from "node:process";
import { ROOT, assetNames, note, ok, run, sha256File, tagOf } from "./release-common.mjs";

export const WEBSITE_RELEASE_FILE = "src/data/release.json";
export const DEFAULT_WEBSITE_REPO = "../../_websites/orbdrop";

const isObject = (v) => v !== null && typeof v === "object" && !Array.isArray(v);

function artifact(label, entry, name) {
  if (!isObject(entry)) throw new Error(`update.json 缺少 ${label} 产物`);
  if (!Number.isFinite(entry.size) || entry.size <= 0) {
    throw new Error(`update.json 的 ${label} 缺少有效的 size`);
  }
  if (typeof entry.sha256 !== "string" || !/^[a-f0-9]{64}$/i.test(entry.sha256)) {
    throw new Error(`update.json 的 ${label} 缺少有效的 sha256`);
  }
  const mirrors = Array.isArray(entry.mirrors) ? entry.mirrors.filter((u) => typeof u === "string") : [];
  const github = mirrors.find((u) => /^https?:\/\/(?:www\.)?github\.com\//i.test(u));
  const gitee = mirrors.find((u) => /^https?:\/\/(?:www\.)?gitee\.com\//i.test(u));
  if (!github || !gitee) {
    throw new Error(`update.json 的 ${label} 缺少 GitHub 或 Gitee 下载地址（先完成远端发布再同步官网）`);
  }
  return {
    name,
    size: entry.size,
    sha256: entry.sha256.toLowerCase(),
    github,
    gitee,
  };
}

/** 由 update.json 生成官网使用的精简发布数据。 */
export function buildWebsiteRelease(manifest, macosDmg = null, linuxDeb = null) {
  if (!isObject(manifest)) throw new Error("update.json 顶层不是对象");
  const version = typeof manifest.version === "string" ? manifest.version.trim() : "";
  if (!/^\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.-]+)?$/.test(version)) {
    throw new Error(`update.json 的 version 不合法：${JSON.stringify(manifest.version)}`);
  }
  const pubDate = typeof manifest.pubDate === "string" ? manifest.pubDate : "";
  const parsedDate = Date.parse(pubDate);
  if (!pubDate || Number.isNaN(parsedDate)) {
    throw new Error(`update.json 的 pubDate 不合法：${JSON.stringify(manifest.pubDate)}`);
  }
  const names = assetNames(version);
  const desktop = isObject(manifest.desktop) ? manifest.desktop : {};
  const android = isObject(manifest.android) ? manifest.android : {};
  const macosEntry = desktop["macos-universal"];
  const linuxEntry = desktop["linux-x86_64"];

  return {
    version,
    released: pubDate.slice(0, 10),
    artifacts: {
      windowsX64: artifact("Windows x64", desktop["windows-x86_64"], names.exe),
      androidArm64: artifact("Android arm64", android["arm64-v8a"], names.arm64),
      androidUniversal: artifact("Android universal", android.universal, names.universal),
      macosDmg: isObject(macosDmg) ? macosDmg : null,
      macosUniversal: macosEntry ? artifact("macOS universal", macosEntry, names.macos) : null,
      linuxAppImage: linuxEntry ? artifact("Linux AppImage", linuxEntry, names.linux) : null,
      linuxDeb: isObject(linuxDeb) ? linuxDeb : null,
    },
  };
}

export function renderWebsiteRelease(manifest, macosDmg = null, linuxDeb = null) {
  return `${JSON.stringify(buildWebsiteRelease(manifest, macosDmg, linuxDeb), null, 2)}\n`;
}

export function resolveWebsiteDir(cfg, override) {
  const raw =
    override ||
    process.env.ORBDROP_WEBSITE_DIR ||
    cfg?.website?.repoPath ||
    DEFAULT_WEBSITE_REPO;
  return path.resolve(ROOT, raw);
}

function git(dir, args) {
  return run("git", ["-C", dir, ...args], { allowFail: true });
}

function gitOk(dir, args, label) {
  const res = git(dir, args);
  if (res.status !== 0) {
    const tail = `${res.stderr || ""}\n${res.stdout || ""}`.trim().split(/\r?\n/).slice(-6).join("\n");
    throw new Error(`${label} 失败${tail ? `：${tail}` : `（退出码 ${res.status}）`}`);
  }
  return res.stdout.trim();
}

/**
 * 同步官网发布数据：写 `src/data/release.json` → 只提交该文件 → 推送（Vercel 自动部署）。
 * 仓库不存在时返回 `{ status: "skipped" }`，由调用方决定是跳过还是报错。
 */
export async function syncWebsiteRelease(manifest, cfg, options = {}) {
  const { dryRun = false, noPush = false, websiteDir } = options;
  const dir = resolveWebsiteDir(cfg, websiteDir);
  const siteFile = path.join(dir, "src", "data", "site.ts");
  if (!fs.existsSync(siteFile)) {
    return { status: "skipped", reason: `找不到官网仓库：${dir}`, websiteDir: dir };
  }

  const target = path.join(dir, ...WEBSITE_RELEASE_FILE.split("/"));
  const previous = fs.existsSync(target) ? fs.readFileSync(target, "utf8") : null;
  const version = String(manifest?.version ?? "").trim();
  const names = assetNames(version);
  const dmgPath = path.join(ROOT, "assets", tagOf(cfg, version), names.macosDmg);
  let macosDmg = null;
  if (fs.existsSync(dmgPath)) {
    const macosEntry = manifest?.desktop?.["macos-universal"];
    const mirrors = Array.isArray(macosEntry?.mirrors)
      ? macosEntry.mirrors.filter((u) => typeof u === "string")
      : [];
    const swapMirror = (u) => u.replace(/\.app\.zip(?=$|\?)/, ".dmg");
    const github = mirrors.find((u) => /^https?:\/\/(?:www\.)?github\.com\//i.test(u));
    const gitee = mirrors.find((u) => /^https?:\/\/(?:www\.)?gitee\.com\//i.test(u));
    if (github && gitee) {
      macosDmg = {
        name: names.macosDmg,
        size: fs.statSync(dmgPath).size,
        sha256: (await sha256File(dmgPath)).toLowerCase(),
        github: swapMirror(github),
        gitee: swapMirror(gitee),
      };
    }
  }
  if (!macosDmg && previous) {
    try {
      const prevData = JSON.parse(previous);
      if (prevData?.version === version && isObject(prevData?.artifacts?.macosDmg)) {
        macosDmg = prevData.artifacts.macosDmg;
      }
    } catch {
      // 旧文件损坏时忽略，按本次可用数据重建。
    }
  }
  const debPath = path.join(ROOT, "assets", tagOf(cfg, version), names.linuxDeb);
  let linuxDeb = null;
  if (fs.existsSync(debPath)) {
    const linuxEntry = manifest?.desktop?.["linux-x86_64"];
    const mirrors = Array.isArray(linuxEntry?.mirrors)
      ? linuxEntry.mirrors.filter((u) => typeof u === "string")
      : [];
    const swapMirror = (u) => u.replace(/\.AppImage(?=$|\?)/, ".deb");
    const github = mirrors.find((u) => /^https?:\/\/(?:www\.)?github\.com\//i.test(u));
    const gitee = mirrors.find((u) => /^https?:\/\/(?:www\.)?gitee\.com\//i.test(u));
    if (github && gitee) {
      linuxDeb = {
        name: names.linuxDeb,
        size: fs.statSync(debPath).size,
        sha256: (await sha256File(debPath)).toLowerCase(),
        github: swapMirror(github),
        gitee: swapMirror(gitee),
      };
    }
  }
  const next = renderWebsiteRelease(manifest, macosDmg, linuxDeb);
  const data = JSON.parse(next);
  if (previous === next) {
    return {
      status: "unchanged",
      version: data.version,
      released: data.released,
      websiteDir: dir,
    };
  }
  if (dryRun) {
    return {
      status: "dry-run",
      version: data.version,
      released: data.released,
      websiteDir: dir,
    };
  }

  if (!fs.existsSync(path.join(dir, ".git"))) {
    throw new Error(`官网目录不是 git 仓库：${dir}`);
  }
  const branch = gitOk(dir, ["rev-parse", "--abbrev-ref", "HEAD"], "读取官网仓库当前分支");
  const wantBranch = cfg?.website?.branch || "main";
  if (branch !== wantBranch) {
    throw new Error(`官网仓库当前分支是 ${branch}，需要 ${wantBranch}；先切回 ${wantBranch} 再同步`);
  }
  const remote = cfg?.website?.remote || "origin";
  if (!noPush) {
    gitOk(dir, ["remote", "get-url", remote], `读取官网仓库远端 ${remote}`);
  }

  fs.mkdirSync(path.dirname(target), { recursive: true });
  fs.writeFileSync(target, next);
  ok(`已写入官网发布数据：${WEBSITE_RELEASE_FILE} · v${data.version} · ${data.released}`);

  gitOk(dir, ["add", "--", WEBSITE_RELEASE_FILE], "暂存官网发布数据");
  gitOk(
    dir,
    ["commit", "--only", "-m", `chore: sync release v${data.version}`, "--", WEBSITE_RELEASE_FILE],
    "提交官网发布数据",
  );
  const commit = gitOk(dir, ["rev-parse", "--short", "HEAD"], "读取官网提交");
  ok(`已提交官网发布数据 v${data.version}（${commit}）`);

  if (!noPush) {
    gitOk(dir, ["push", remote, wantBranch], `推送官网仓库 ${remote}/${wantBranch}`);
    ok(`已推送官网仓库 ${remote}/${wantBranch}，等待 Vercel 自动部署`);
  } else {
    note("--no-push：只提交，不推送");
  }

  return {
    status: "updated",
    version: data.version,
    released: data.released,
    websiteDir: dir,
    commit,
    pushed: !noPush,
  };
}
