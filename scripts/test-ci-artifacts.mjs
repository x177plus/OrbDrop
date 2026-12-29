#!/usr/bin/env node
// GitHub Actions 触发 / 轮询 / artifact 下载解压的单元测试（mock fetch，可重复、不联网），
// 外加 release.mjs 的参数解析 / 缺失产物错误提示 / 手动路径兼容性检查。
// 跑法：node scripts/test-ci-artifacts.mjs（`npm test` 自动发现并运行）
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import zlib from "node:zlib";
import { fileURLToPath } from "node:url";
import { fetchWithRetry } from "./lib/http-retry.mjs";
import {
  extractZip,
  parseSha256Sums,
  runCiDesktopArtifacts,
  waitForRun,
} from "./lib/gh-actions.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
let failures = 0;
const check = (name, ok, detail = "") => {
  console.log(`${ok ? "PASS" : "FAIL"}  ${name}${ok || !detail ? "" : ` —— ${detail}`}`);
  if (!ok) failures += 1;
};
const sha256 = (data) => crypto.createHash("sha256").update(data).digest("hex");

function makeZip(entries) {
  const locals = [];
  const centrals = [];
  let offset = 0;
  for (const e of entries) {
    const name = Buffer.from(e.name, "utf8");
    const raw = Buffer.isBuffer(e.data) ? e.data : Buffer.from(e.data);
    const method = e.method ?? 8;
    const comp = method === 8 ? zlib.deflateRawSync(raw) : raw;
    const crc = typeof zlib.crc32 === "function" ? zlib.crc32(raw) : 0;
    const local = Buffer.alloc(30 + name.length);
    local.writeUInt32LE(0x04034b50, 0);
    local.writeUInt16LE(20, 4);
    local.writeUInt16LE(0x0800, 6);
    local.writeUInt16LE(method, 8);
    local.writeUInt32LE(crc, 14);
    local.writeUInt32LE(comp.length, 18);
    local.writeUInt32LE(raw.length, 22);
    local.writeUInt16LE(name.length, 26);
    name.copy(local, 30);
    const central = Buffer.alloc(46 + name.length);
    central.writeUInt32LE(0x02014b50, 0);
    central.writeUInt16LE(20, 4);
    central.writeUInt16LE(20, 6);
    central.writeUInt16LE(0x0800, 8);
    central.writeUInt16LE(method, 10);
    central.writeUInt32LE(crc, 16);
    central.writeUInt32LE(comp.length, 20);
    central.writeUInt32LE(raw.length, 24);
    central.writeUInt16LE(name.length, 28);
    central.writeUInt32LE(offset, 42);
    name.copy(central, 46);
    locals.push(local, comp);
    centrals.push(central);
    offset += local.length + comp.length;
  }
  const cd = Buffer.concat(centrals);
  const eocd = Buffer.alloc(22);
  eocd.writeUInt32LE(0x06054b50, 0);
  eocd.writeUInt16LE(entries.length, 8);
  eocd.writeUInt16LE(entries.length, 10);
  eocd.writeUInt32LE(cd.length, 12);
  eocd.writeUInt32LE(offset, 16);
  return Buffer.concat([...locals, cd, eocd]);
}

const VERSION = "9.9.9";
const SHA = "a".repeat(40);
const NAMES = {
  macos: `OrbDrop_${VERSION}_macos_universal.app.zip`,
  macosDmg: `OrbDrop_${VERSION}_macos_universal.dmg`,
  linux: `OrbDrop_${VERSION}_linux_x86_64.AppImage`,
  linuxDeb: `OrbDrop_${VERSION}_linux_x86_64.deb`,
};

const CONTENT = {
  [NAMES.macos]: Buffer.from("macos-app-zip-bytes"),
  [NAMES.macosDmg]: Buffer.from("macos-dmg-".repeat(100)),
  [NAMES.linux]: Buffer.from("linux-appimage-".repeat(100)),
  [NAMES.linuxDeb]: Buffer.from("linux-deb-bytes"),
};

function sumsFor(files) {
  return files.map((n) => `${sha256(CONTENT[n])}  out/${n}`).join("\n") + "\n";
}

const MAC_ZIP = makeZip([
  { name: NAMES.macos, data: CONTENT[NAMES.macos], method: 8 },
  { name: NAMES.macosDmg, data: CONTENT[NAMES.macosDmg], method: 0 },
  { name: "SHA256SUMS.txt", data: sumsFor([NAMES.macos, NAMES.macosDmg]), method: 8 },
]);
const LINUX_ZIP = makeZip([
  { name: NAMES.linux, data: CONTENT[NAMES.linux], method: 8 },
  { name: NAMES.linuxDeb, data: CONTENT[NAMES.linuxDeb], method: 8 },
  { name: "SHA256SUMS.txt", data: sumsFor([NAMES.linux, NAMES.linuxDeb]), method: 8 },
]);

/** 模拟 GitHub Actions REST API（只覆盖 release.mjs 用到的端点）。 */
function makeMockGithub({ refSha = SHA, failConclusions = false, missingArtifacts = false } = {}) {
  const calls = { dispatches: [], artifacts: [] };
  const events = [];
  let nextId = 100;
  const runs = {
    "macos.yml": [{ id: 1, event: "workflow_dispatch", head_sha: refSha, status: "completed", conclusion: "success" }],
    "linux.yml": [{ id: 2, event: "workflow_dispatch", head_sha: refSha, status: "completed", conclusion: "success" }],
  };
  const artifacts = new Map();
  const pollCount = new Map();
  const dispatchedId = new Map();

  const json = (obj, status = 200) => new Response(JSON.stringify(obj), { status, headers: { "content-type": "application/json" } });

  const fetchImpl = async (url, init = {}) => {
    const u = new URL(url);
    const p = u.pathname;
    const method = (init.method ?? "GET").toUpperCase();

    if (p === "/repos/o/r/commits/master" && method === "GET") return json({ sha: refSha });
    let m = /^\/repos\/o\/r\/actions\/workflows\/([^/]+)\/dispatches$/.exec(p);
    if (m && method === "POST") {
      const wf = decodeURIComponent(m[1]);
      const body = JSON.parse(init.body);
      calls.dispatches.push({ wf, ref: body.ref });
      events.push(`dispatch:${wf}`);
      const id = ++nextId;
      dispatchedId.set(wf, id);
      runs[wf].unshift({
        id,
        event: "workflow_dispatch",
        head_sha: refSha,
        status: "queued",
        conclusion: null,
        html_url: `https://github.com/o/r/actions/runs/${id}`,
      });
      if (!missingArtifacts) {
        artifacts.set(id, wf === "macos.yml" ? { id: 501, name: "orbdrop-macos", expired: false } : { id: 601, name: "orbdrop-linux-x86_64", expired: false });
      }
      return new Response(null, { status: 204 });
    }
    m = /^\/repos\/o\/r\/actions\/workflows\/([^/]+)\/runs$/.exec(p);
    if (m && method === "GET") {
      const wf = decodeURIComponent(m[1]);
      return json({ workflow_runs: runs[wf] });
    }
    m = /^\/repos\/o\/r\/actions\/runs\/(\d+)$/.exec(p);
    if (m && method === "GET") {
      const id = Number(m[1]);
      const run = Object.values(runs).flat().find((r) => r.id === id);
      if (!run) return json({ message: "Not Found" }, 404);
      const n = (pollCount.get(id) ?? 0) + 1;
      pollCount.set(id, n);
      const done = n >= 2;
      return json({
        ...run,
        status: done ? "completed" : "in_progress",
        conclusion: done ? (failConclusions ? "failure" : "success") : null,
      });
    }
    m = /^\/repos\/o\/r\/actions\/runs\/(\d+)\/artifacts$/.exec(p);
    if (m && method === "GET") {
      const id = Number(m[1]);
      const art = artifacts.get(id);
      return json({ total_count: art ? 1 : 0, artifacts: art ? [art] : [] });
    }
    m = /^\/repos\/o\/r\/actions\/artifacts\/(\d+)\/zip$/.exec(p);
    if (m && method === "GET") {
      const id = Number(m[1]);
      calls.artifacts.push(id);
      events.push(`download:${id}`);
      const zip = id === 501 ? MAC_ZIP : LINUX_ZIP;
      return new Response(zip, { status: 200, headers: { "content-type": "application/zip" } });
    }
    return json({ message: `unhandled mock route ${method} ${p}` }, 404);
  };
  return { fetchImpl, calls, events, dispatchedId };
}

const noSleep = async () => {};
const tmpRoot = fs.mkdtempSync(path.join(os.tmpdir(), "orbdrop-ci-test-"));

try {
  /* 1) fetchWithRetry：网络错误 + 503 有限重试后成功；404 不重试；attempts=1 不重试 */
  {
    let calls = 0;
    const reasons = [];
    const res = await fetchWithRetry(
      "https://example.test/x",
      {},
      {
        attempts: 3,
        timeoutMs: 1000,
        retryDelayMs: 1,
        sleepImpl: noSleep,
        onRetry: (e) => reasons.push(e.reason),
        fetchImpl: async () => {
          calls++;
          if (calls === 1) throw new Error("ECONNRESET");
          if (calls === 2) return new Response("busy", { status: 503 });
          return new Response("ok", { status: 200 });
        },
      },
    );
    check("fetchWithRetry 网络错误+503 重试后成功", res.status === 200 && calls === 3 && reasons.join(",") === "ECONNRESET,HTTP 503", `calls=${calls} reasons=${reasons}`);

    let calls404 = 0;
    const res404 = await fetchWithRetry(
      "https://example.test/404",
      {},
      { attempts: 3, retryDelayMs: 1, sleepImpl: noSleep, fetchImpl: async () => { calls404++; return new Response("no", { status: 404 }); } },
    );
    check("fetchWithRetry 404 直接返回不重试", res404.status === 404 && calls404 === 1, `calls=${calls404}`);

    let callsPost = 0;
    let threw = false;
    try {
      await fetchWithRetry(
        "https://example.test/post",
        { method: "POST" },
        { attempts: 1, retryDelayMs: 1, sleepImpl: noSleep, fetchImpl: async () => { callsPost++; throw new TypeError("fetch failed"); } },
      );
    } catch {
      threw = true;
    }
    check("fetchWithRetry attempts=1 不重放", threw && callsPost === 1, `calls=${callsPost}`);
  }

  /* 2) zip 解压：store + deflate + 嵌套目录；拒绝路径穿越 */
  {
    const dir = path.join(tmpRoot, "zip");
    fs.mkdirSync(dir, { recursive: true });
    const zipPath = path.join(tmpRoot, "sample.zip");
    fs.writeFileSync(zipPath, makeZip([
      { name: "a.txt", data: "hello", method: 0 },
      { name: "nested/b.txt", data: "world-".repeat(50), method: 8 },
    ]));
    const written = extractZip(zipPath, dir);
    const okFiles = written.length === 2 && fs.readFileSync(path.join(dir, "a.txt"), "utf8") === "hello" && fs.readFileSync(path.join(dir, "nested/b.txt"), "utf8") === "world-".repeat(50);
    check("extractZip 解压 store + deflate + 子目录", okFiles);

    const evilZip = path.join(tmpRoot, "evil.zip");
    fs.writeFileSync(evilZip, makeZip([{ name: "../evil.txt", data: "x", method: 0 }]));
    let evilRejected = false;
    try { extractZip(evilZip, path.join(tmpRoot, "evil-out")); } catch (e) { evilRejected = /非法路径/.test(e.message); }
    check("extractZip 拒绝 .. 路径穿越", evilRejected);
  }

  /* 3) SHA256SUMS 解析 */
  {
    const sums = parseSha256Sums(`${"A".repeat(64)}  out/foo.zip\n${"b".repeat(64)} *bar.dmg\nbad line\n`);
    check("parseSha256Sums 按 basename 解析", sums.get("foo.zip") === "a".repeat(64) && sums.get("bar.dmg") === "b".repeat(64) && sums.size === 2);
  }

  /* 4) 完整编排（mock）：触发两个工作流 → onDispatched（本机构建）→ 等待 → 下载解压校验 */
  {
    const mock = makeMockGithub();
    const destDir = path.join(tmpRoot, "dest-ok");
    let dispatchedHook = null;
    const result = await runCiDesktopArtifacts({
      owner: "o",
      repo: "r",
      token: "tok",
      ref: "master",
      headSha: SHA,
      destDir,
      workflows: [
        { key: "macos", label: "macOS", workflow: "macos.yml", artifact: "orbdrop-macos", expectedFiles: [NAMES.macos, NAMES.macosDmg] },
        { key: "linux", label: "Linux", workflow: "linux.yml", artifact: "orbdrop-linux-x86_64", expectedFiles: [NAMES.linux, NAMES.linuxDeb] },
      ],
      timeoutMs: 60_000,
      pollMs: 1,
      apiPollMs: 1,
      fetchImpl: mock.fetchImpl,
      sleepImpl: noSleep,
      now: () => 0,
      onDispatched: async (runs) => {
        dispatchedHook = {
          dispatches: mock.calls.dispatches.length,
          artifacts: mock.calls.artifacts.length,
          runIds: Object.values(runs).map((r) => r.id),
        };
      },
    });
    const ev = mock.events;
    const allDispatchesBeforeHook = mock.calls.dispatches.map((d) => d.wf).sort().join(",") === "linux.yml,macos.yml";
    const hookBeforeDownloads = dispatchedHook?.dispatches === 2 && dispatchedHook?.artifacts === 0 && ev.indexOf("dispatch:macos.yml") < ev.indexOf("download:501") && ev.indexOf("dispatch:linux.yml") < ev.indexOf("download:601");
    const filesOk =
      result.macos.length === 2 &&
      result.linux.length === 2 &&
      fs.readFileSync(result.macos[0]).equals(CONTENT[NAMES.macos]) &&
      fs.readFileSync(result.macos[1]).equals(CONTENT[NAMES.macosDmg]) &&
      fs.readFileSync(result.linux[0]).equals(CONTENT[NAMES.linux]) &&
      fs.readFileSync(result.linux[1]).equals(CONTENT[NAMES.linuxDeb]);
    const leftover = fs.readdirSync(destDir).filter((n) => n.startsWith(".ci-download-"));
    check(
      "runCiDesktopArtifacts 触发/回调/等待/下载解压全链路",
      allDispatchesBeforeHook && hookBeforeDownloads && filesOk && leftover.length === 0,
      JSON.stringify({ dispatchedHook, filesOk, leftover, events: ev }),
    );
  }

  /* 5) 远端 ref 与本地 HEAD 不一致：不触发工作流，提示先推送 */
  {
    const mock = makeMockGithub({ refSha: "b".repeat(40) });
    let err = null;
    try {
      await runCiDesktopArtifacts({
        owner: "o", repo: "r", token: "tok", ref: "master", headSha: SHA,
        destDir: path.join(tmpRoot, "dest-mismatch"),
        workflows: [{ key: "macos", label: "macOS", workflow: "macos.yml", artifact: "orbdrop-macos", expectedFiles: [NAMES.macos, NAMES.macosDmg] }],
        fetchImpl: mock.fetchImpl, sleepImpl: noSleep, now: () => 0,
      });
    } catch (e) { err = e; }
    check("ref 与本地 HEAD 不一致时提前拒绝且不 dispatch", !!err && /不一致/.test(err.message) && /推送/.test(err.hint ?? "") && mock.calls.dispatches.length === 0, err?.message);
  }

  /* 6) 工作流失败：错误带运行 URL 与手动路径提示 */
  {
    const mock = makeMockGithub({ failConclusions: true });
    let err = null;
    try {
      await runCiDesktopArtifacts({
        owner: "o", repo: "r", token: "tok", ref: "master", headSha: SHA,
        destDir: path.join(tmpRoot, "dest-fail"),
        workflows: [
          { key: "macos", label: "macOS", workflow: "macos.yml", artifact: "orbdrop-macos", expectedFiles: [NAMES.macos, NAMES.macosDmg] },
          { key: "linux", label: "Linux", workflow: "linux.yml", artifact: "orbdrop-linux-x86_64", expectedFiles: [NAMES.linux, NAMES.linuxDeb] },
        ],
        timeoutMs: 60_000, pollMs: 1, apiPollMs: 1,
        fetchImpl: mock.fetchImpl, sleepImpl: noSleep, now: () => 0,
      });
    } catch (e) { err = e; }
    check(
      "工作流失败错误包含运行 URL 与手动四路径提示",
      !!err && /工作流运行失败/.test(err.message) && /actions\/runs\//.test(err.hint ?? "") && /--macos-zip/.test(err.hint ?? "") && /--linux-deb/.test(err.hint ?? ""),
      `${err?.message} | ${err?.hint}`,
    );
  }

  /* 7) artifact 缺失：清晰报错并说明如何手动传入 */
  {
    const mock = makeMockGithub({ missingArtifacts: true });
    let err = null;
    try {
      await runCiDesktopArtifacts({
        owner: "o", repo: "r", token: "tok", ref: "master", headSha: SHA,
        destDir: path.join(tmpRoot, "dest-missing"),
        workflows: [
          { key: "macos", label: "macOS", workflow: "macos.yml", artifact: "orbdrop-macos", expectedFiles: [NAMES.macos, NAMES.macosDmg] },
          { key: "linux", label: "Linux", workflow: "linux.yml", artifact: "orbdrop-linux-x86_64", expectedFiles: [NAMES.linux, NAMES.linuxDeb] },
        ],
        timeoutMs: 60_000, pollMs: 1, apiPollMs: 1,
        fetchImpl: mock.fetchImpl, sleepImpl: noSleep, now: () => 0,
      });
    } catch (e) { err = e; }
    check(
      "缺少 artifact 错误提示手动传参方法",
      !!err && /没有 artifact/.test(err.message) && /--macos-zip/.test(err.hint ?? "") && /http/.test(err.hint ?? ""),
      `${err?.message} | ${err?.hint}`,
    );
  }

  /* 8) waitForRun 超时（不真的等） */
  {
    let err = null;
    try {
      await waitForRun({
        owner: "o", repo: "r", token: "tok",
        run: { id: 9, html_url: "https://github.com/o/r/actions/runs/9" },
        label: "macOS", pollMs: 0, timeoutMs: 0,
        fetchImpl: async () => new Response(JSON.stringify({ id: 9, status: "in_progress", html_url: "https://github.com/o/r/actions/runs/9" }), { status: 200 }),
        sleepImpl: noSleep,
        now: () => 0,
      });
    } catch (e) { err = e; }
    check("waitForRun 超时错误包含运行页面与手动路径提示", !!err && /超时/.test(err.message) && /--linux-appimage/.test(err.hint ?? ""), err?.message);
  }
} finally {
  fs.rmSync(tmpRoot, { recursive: true, force: true });
}

/* 9) release.mjs 帮助 / 参数解析 / 错误提示（只跑会提前失败的路径，不触发 API 与文件改动） */
{
  const tauriVersion = JSON.parse(fs.readFileSync(path.join(ROOT, "src-tauri/tauri.conf.json"), "utf8")).version;
  const runRelease = (args) => {
    const r = spawnSync(process.execPath, ["scripts/release.mjs", ...args], {
      cwd: ROOT,
      encoding: "utf8",
      env: { ...process.env, GITHUB_TOKEN: "__unused__", GITEE_TOKEN: "__unused__", ORBDROP_RELEASE_SECRETS: path.join(ROOT, "scripts/.no-such-secrets") },
    });
    return { status: r.status, out: `${r.stdout}\n${r.stderr}` };
  };

  const help = runRelease(["--help"]);
  check(
    "release.mjs --help 包含新参数与原有参数",
    help.status === 0 &&
      ["--ci-artifacts", "--ci-ref", "--ci-timeout", "--macos-zip", "--macos-dmg", "--linux-appimage", "--linux-deb", "--republish", "--verify-only", "--local", "--skip-build"].every((f) => help.out.includes(f)),
    `status=${help.status}`,
  );

  const missing = runRelease(["--version", tauriVersion, "--notes", "test"]);
  check(
    "缺少手动产物参数时报错并提示手动传法与 --ci-artifacts",
    missing.status === 1 && /缺少 --macos-zip、--macos-dmg、--linux-appimage、--linux-deb/.test(missing.out) && /--ci-artifacts/.test(missing.out),
    missing.out.slice(-300),
  );

  const ciLocal = runRelease(["--ci-artifacts", "--local"]);
  check("--ci-artifacts 与 --local 互斥", ciLocal.status === 1 && /不能和 --local 一起用/.test(ciLocal.out), ciLocal.out.slice(-200));

  const ciVerify = runRelease(["--ci-artifacts", "--verify-only"]);
  check("--ci-artifacts 与 --verify-only 互斥", ciVerify.status === 1 && /不能和 --verify-only 一起用/.test(ciVerify.out), ciVerify.out.slice(-200));

  const ciMix = runRelease(["--ci-artifacts", "--macos-zip", "x.zip", "--version", tauriVersion, "--notes", "t"]);
  check("--ci-artifacts 与手动路径不能混用", ciMix.status === 1 && /不能混用.*--macos-zip/.test(ciMix.out), ciMix.out.slice(-200));

  const orphanRef = runRelease(["--ci-ref", "master", "--version", tauriVersion, "--notes", "t"]);
  check("--ci-ref 必须配合 --ci-artifacts", orphanRef.status === 1 && /--ci-ref 只能和 --ci-artifacts 一起用/.test(orphanRef.out), orphanRef.out.slice(-200));

  const badTimeout = runRelease(["--ci-artifacts", "--ci-timeout", "abc", "--version", tauriVersion, "--notes", "t"]);
  check("--ci-timeout 非正整数报错", badTimeout.status === 1 && /--ci-timeout 要跟正整数/.test(badTimeout.out), badTimeout.out.slice(-200));

  const unknown = runRelease(["--bogus"]);
  check("未知参数仍然报错", unknown.status === 1 && /无法识别的参数/.test(unknown.out), unknown.out.slice(-200));

  const missingVal = runRelease(["--ci-ref"]);
  check("带值参数缺值仍然报错", missingVal.status === 1 && /--ci-ref 后面要跟一个值/.test(missingVal.out), missingVal.out.slice(-200));

  // 四个手动路径 + 原有 --local/--republish 解析路径未被新参数破坏：走到既有语义校验而不是「无法识别」
  const manual = runRelease([
    "--local", "--republish", "--version", tauriVersion, "--notes", "t",
    "--macos-zip", "a.zip", "--macos-dmg", "b.dmg", "--linux-appimage", "c.AppImage", "--linux-deb", "d.deb",
  ]);
  check(
    "原有手动路径参数仍被识别且既有语义校验不变",
    manual.status === 1 && /--republish 只在远端模式有意义/.test(manual.out) && !/无法识别/.test(manual.out),
    manual.out.slice(-200),
  );
}

if (failures > 0) {
  console.error(`\ntest-ci-artifacts: ${failures} 项失败`);
  process.exit(1);
}
console.log("\ntest-ci-artifacts: 全部通过");
