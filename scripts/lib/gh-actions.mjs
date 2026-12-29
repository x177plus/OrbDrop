/**
 * GitHub Actions workflow_dispatch 触发、运行轮询、artifact 下载与解压。
 *
 * 替代旧的「临时给 macos.yml/linux.yml 加 push 触发器 → 提交 → 跑完再 revert」路径：
 *   - 按指定 ref 通过 REST API 触发工作流（不需要改工作流、不需要临时提交）；
 *   - 轮询运行状态，拿到运行页面 URL 与耗时；
 *   - 下载 `orbdrop-macos` / `orbdrop-linux-x86_64` artifact（zip），解压并核对
 *     SHA256SUMS.txt 后落到 `assets/<tag>/`（release.mjs 期望的路径与文件名）。
 *
 * 所有网络/sleep/时间源都可注入，单元测试见 scripts/test-ci-artifacts.mjs。
 */
import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { pipeline } from "node:stream/promises";
import { Readable } from "node:stream";
import zlib from "node:zlib";
import { fetchWithRetry } from "./http-retry.mjs";

export const GH_API_BASE = "https://api.github.com";

/** 自动模式失败后怎么退回手动路径。所有产物缺失/构建失败错误都带上它。 */
export const MANUAL_ARTIFACT_HINT =
  "也可以不走 --ci-artifacts，手动准备四个产物后传给 release.mjs：" +
  "--macos-zip <...macos_universal.app.zip> --macos-dmg <...macos_universal.dmg> " +
  "--linux-appimage <...linux_x86_64.AppImage> --linux-deb <...linux_x86_64.deb>" +
  "（来自 macos.yml / linux.yml 的 artifact，或在 Mac/Linux 上分别运行 npm run mac:artifact / npm run linux:artifact）。";

function fail(message, hint) {
  const e = new Error(message);
  if (hint) e.hint = hint;
  return e;
}

export function githubApiHeaders(token) {
  return {
    Authorization: `Bearer ${token}`,
    Accept: "application/vnd.github+json",
    "X-GitHub-Api-Version": "2022-11-28",
    "User-Agent": "orbdrop-release",
  };
}

const defaultSleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

function repoUrl(owner, repo, rest) {
  return `${GH_API_BASE}/repos/${owner}/${repo}/${rest}`;
}

/** GET JSON：网络失败/429/5xx 做有限重试并重新创建超时信号。 */
async function getJsonWithRetry({
  url,
  token,
  label,
  attempts = 3,
  timeoutMs = 60_000,
  retryDelayMs = 2000,
  fetchImpl = fetch,
  sleepImpl = defaultSleep,
}) {
  let lastError;
  for (let attempt = 1; attempt <= attempts; attempt++) {
    let res;
    try {
      res = await fetchImpl(url, {
        headers: githubApiHeaders(token),
        redirect: "follow",
        signal: AbortSignal.timeout(timeoutMs),
      });
    } catch (e) {
      lastError = fail(
        `${label} 请求失败：${e?.name === "TimeoutError" ? `超时（${timeoutMs}ms）` : (e?.message ?? String(e))}`,
        e?.cause?.message ? String(e.cause.message) : undefined,
      );
      if (attempt >= attempts) throw lastError;
      await sleepImpl(retryDelayMs * attempt);
      continue;
    }
    const text = await res.text().catch(() => "");
    if (res.ok) {
      try {
        return JSON.parse(text);
      } catch {
        throw fail(`${label} 返回的不是合法 JSON`, text.slice(0, 200));
      }
    }
    const err = fail(`${label} 失败（HTTP ${res.status}）`, text.slice(0, 400) || undefined);
    err.status = res.status;
    if ((res.status === 429 || res.status >= 500) && attempt < attempts) {
      lastError = err;
      await sleepImpl(retryDelayMs * attempt);
      continue;
    }
    throw err;
  }
  throw lastError;
}

/**
 * 解析远端 ref（分支/标签名）指向的提交 SHA。
 * workflow_dispatch 的 ref 只接受分支或标签，不接受裸 SHA；这里同时用于校验 CI 构建的就是本地 HEAD。
 */
export async function resolveRefCommit({ owner, repo, token, ref, fetchImpl = fetch, sleepImpl = defaultSleep, timeoutMs = 30_000 }) {
  let data;
  try {
    data = await getJsonWithRetry({
      url: repoUrl(owner, repo, `commits/${encodeURIComponent(ref)}`),
      token,
      label: `解析 GitHub ref「${ref}」`,
      fetchImpl,
      sleepImpl,
      timeoutMs,
    });
  } catch (e) {
    if (e.status === 404 || e.status === 422) {
      throw fail(`GitHub 上找不到 ref「${ref}」`, "确认分支/标签已经推送到 GitHub（workflow_dispatch 不接受未推送的本地提交 SHA）。");
    }
    throw e;
  }
  const sha = String(data?.sha ?? "").trim();
  if (!/^[0-9a-f]{40}$/i.test(sha)) throw fail(`解析 GitHub ref「${ref}」得到的提交 SHA 不合法：${JSON.stringify(data?.sha)}`);
  return sha;
}

/** 触发 workflow_dispatch。禁止自动重试（POST 重放会重复触发工作流）。 */
export async function dispatchWorkflow({ owner, repo, token, workflow, ref, timeoutMs = 60_000, fetchImpl = fetch }) {
  const url = repoUrl(owner, repo, `actions/workflows/${encodeURIComponent(workflow)}/dispatches`);
  let res;
  try {
    res = await fetchImpl(url, {
      method: "POST",
      headers: { ...githubApiHeaders(token), "Content-Type": "application/json" },
      body: JSON.stringify({ ref }),
      redirect: "follow",
      signal: AbortSignal.timeout(timeoutMs),
    });
  } catch (e) {
    throw fail(
      `触发工作流 ${workflow} 请求失败：${e?.name === "TimeoutError" ? `超时（${timeoutMs}ms）` : (e?.message ?? String(e))}`,
      e?.cause?.message ? String(e.cause.message) : undefined,
    );
  }
  if (res.status >= 200 && res.status < 300) return;
  const snippet = (await res.text().catch(() => "")).slice(0, 400);
  const hints = {
    403: "GITHUB_TOKEN 缺少触发 Actions 工作流的权限（classic token 需 repo + workflow；fine-grained token 需 Actions 读写权限）。",
    404: `工作流 ${workflow} 在 ${owner}/${repo} 不存在或未启用：确认 .github/workflows/${workflow} 已在默认分支上。`,
    422: `ref「${ref}」不是远端可用的分支或标签：先把提交推送到 GitHub，再触发 workflow_dispatch。`,
  };
  throw fail(`触发工作流 ${workflow} 失败（HTTP ${res.status}，ref=${ref}）`, [hints[res.status], snippet].filter(Boolean).join("\n"));
}

/** 列出某个工作流最近的运行（新→旧由 GitHub 返回；找新运行时按 id 兜底排序）。 */
export async function listWorkflowRuns({ owner, repo, token, workflow, perPage = 50, fetchImpl = fetch, sleepImpl = defaultSleep, timeoutMs = 30_000 }) {
  let data;
  try {
    data = await getJsonWithRetry({
      url: repoUrl(owner, repo, `actions/workflows/${encodeURIComponent(workflow)}/runs?per_page=${perPage}`),
      token,
      label: `列出 ${workflow} 的运行`,
      fetchImpl,
      sleepImpl,
      timeoutMs,
    });
  } catch (e) {
    if (e.status === 404) throw fail(`工作流 ${workflow} 不存在：${owner}/${repo}`, e.hint);
    throw e;
  }
  return Array.isArray(data?.workflow_runs) ? data.workflow_runs : [];
}

/**
 * dispatch 之后找出本次新产生的运行：dispatch API 不返回 run id，所以触发前先记下已有 id，
 * 触发后在运行列表里取「不在旧集合里 + 同一 head_sha 的 workflow_dispatch 运行」。
 */
export async function waitForDispatchedRun({
  owner,
  repo,
  token,
  workflow,
  ref,
  headSha,
  beforeIds = new Set(),
  pollMs = 3000,
  timeoutMs = 3 * 60_000,
  fetchImpl = fetch,
  sleepImpl = defaultSleep,
  now = Date.now,
}) {
  const started = now();
  for (;;) {
    const runs = await listWorkflowRuns({ owner, repo, token, workflow, fetchImpl, sleepImpl, timeoutMs: 30_000 });
    const fresh = runs
      .filter(
        (r) =>
          r &&
          r.id != null &&
          !beforeIds.has(r.id) &&
          r.event === "workflow_dispatch" &&
          (!headSha || String(r.head_sha).toLowerCase() === headSha.toLowerCase()),
      )
      .sort((a, b) => Number(b.id) - Number(a.id));
    if (fresh.length) return fresh[0];
    const elapsed = now() - started;
    if (elapsed >= timeoutMs) {
      throw fail(
        `已触发 ${workflow}（ref=${ref}），但 ${Math.round(timeoutMs / 1000)}s 内没找到新的 workflow_dispatch 运行`,
        "确认工作流已在 GitHub 默认分支启用、ref 与 head_sha 正确；到 Actions 页面看是否有运行记录。",
      );
    }
    await sleepImpl(pollMs);
  }
}

function fmtDuration(ms) {
  const totalSec = Math.max(0, Math.round(ms / 1000));
  const m = Math.floor(totalSec / 60);
  const s = totalSec % 60;
  return m > 0 ? `${m}m${String(s).padStart(2, "0")}s` : `${s}s`;
}

/** 轮询一次运行直到 completed；失败/超时抛带运行 URL 与手动路径提示的错误。 */
export async function waitForRun({
  owner,
  repo,
  token,
  run,
  label = "GitHub Actions",
  pollMs = 15_000,
  timeoutMs = 90 * 60_000,
  fetchImpl = fetch,
  sleepImpl = defaultSleep,
  now = Date.now,
  onUpdate,
}) {
  if (!run?.id) throw fail(`${label}：缺少运行 id`);
  const started = now();
  let lastStatus = null;
  for (;;) {
    const current = await getJsonWithRetry({
      url: repoUrl(owner, repo, `actions/runs/${run.id}`),
      token,
      label: `查询 ${label} 运行 #${run.id}`,
      fetchImpl,
      sleepImpl,
      timeoutMs: 30_000,
    });
    const status = current?.status ?? "unknown";
    const elapsedMs = now() - started;
    if (status !== lastStatus) {
      lastStatus = status;
      onUpdate?.({ status, conclusion: current?.conclusion ?? null, elapsedMs, run: current });
    }
    if (status === "completed") {
      if (current?.conclusion === "success") return current;
      throw fail(
        `${label} 工作流运行失败（#${run.id}，结论 ${current?.conclusion ?? "unknown"}）`,
        [
          `查看日志：${current?.html_url ?? run.html_url ?? `https://github.com/${owner}/${repo}/actions/runs/${run.id}`}`,
          "修复后重跑发布。",
          MANUAL_ARTIFACT_HINT,
        ].join("\n"),
      );
    }
    if (elapsedMs >= timeoutMs) {
      throw fail(
        `等待 ${label} 工作流 #${run.id} 超时（${Math.round(timeoutMs / 60_000)} 分钟，状态 ${status}）`,
        [
          `运行页面：${current?.html_url ?? run.html_url ?? `https://github.com/${owner}/${repo}/actions/runs/${run.id}`}`,
          "可在 Actions 页面继续等待，完成后下载 artifact 手动传给 release.mjs；或调大 --ci-timeout。",
          MANUAL_ARTIFACT_HINT,
        ].join("\n"),
      );
    }
    await sleepImpl(pollMs);
  }
}

export async function listRunArtifacts({ owner, repo, token, runId, fetchImpl = fetch, sleepImpl = defaultSleep, timeoutMs = 30_000 }) {
  const data = await getJsonWithRetry({
    url: repoUrl(owner, repo, `actions/runs/${runId}/artifacts?per_page=100`),
    token,
    label: `列出运行 #${runId} 的 artifacts`,
    fetchImpl,
    sleepImpl,
    timeoutMs,
  });
  return Array.isArray(data?.artifacts) ? data.artifacts : [];
}

/** 下载 artifact zip 到本地文件（GET 可安全重试一次；15 分钟单次超时）。 */
export async function downloadArtifactToFile({
  owner,
  repo,
  token,
  artifactId,
  destPath,
  fetchImpl = fetch,
  sleepImpl = defaultSleep,
  timeoutMs = 15 * 60_000,
  onRetry,
}) {
  const url = repoUrl(owner, repo, `actions/artifacts/${artifactId}/zip`);
  let res;
  try {
    res = await fetchWithRetry(
      url,
      { headers: githubApiHeaders(token) },
      {
        attempts: 2,
        timeoutMs,
        retryDelayMs: 3000,
        fetchImpl,
        sleepImpl,
        onRetry: ({ attempt, reason, retryInMs }) => onRetry?.({ attempt, reason, retryInMs }),
      },
    );
  } catch (e) {
    throw fail(
      `下载 GitHub Actions artifact #${artifactId} 失败：${e?.name === "TimeoutError" ? `超时（${Math.round(timeoutMs / 60_000)} 分钟）` : (e?.message ?? String(e))}`,
      e?.cause?.message ? String(e.cause.message) : undefined,
    );
  }
  if (!res.ok) {
    const snippet = (await res.text().catch(() => "")).slice(0, 300);
    const hint =
      res.status === 410
        ? "artifact 已过期：GitHub Actions 默认只保留 90 天，重新触发工作流即可。"
        : MANUAL_ARTIFACT_HINT;
    throw fail(`下载 GitHub Actions artifact #${artifactId} 失败（HTTP ${res.status}）`, [hint, snippet].filter(Boolean).join("\n"));
  }
  if (!res.body) throw fail(`下载 GitHub Actions artifact #${artifactId} 的响应没有内容`, MANUAL_ARTIFACT_HINT);
  fs.mkdirSync(path.dirname(destPath), { recursive: true });
  try {
    await pipeline(Readable.fromWeb(res.body), fs.createWriteStream(destPath));
  } catch (e) {
    fs.rmSync(destPath, { force: true });
    throw fail(`保存 GitHub Actions artifact 失败：${destPath}`, e?.message);
  }
  return fs.statSync(destPath).size;
}

/**
 * 最小 ZIP 解压器（只支持 store / deflate，无加密）：Actions artifact 是普通 zip，
 * 不依赖系统 unzip（Windows 上未必有），也避免引入第三方包。拒绝 `..`/绝对路径/符号链接。
 */
export function extractZip(zipPath, destDir) {
  const buf = fs.readFileSync(zipPath);
  const minEocd = Math.max(0, buf.length - 0xffff - 22);
  let eocd = -1;
  for (let i = buf.length - 22; i >= minEocd; i--) {
    if (buf.readUInt32LE(i) === 0x06054b50) {
      eocd = i;
      break;
    }
  }
  if (eocd < 0) throw fail(`不是合法的 zip 文件（找不到中央目录结束记录）：${path.basename(zipPath)}`);
  const diskNo = buf.readUInt16LE(eocd + 4);
  const cdDisk = buf.readUInt16LE(eocd + 6);
  const entriesDisk = buf.readUInt16LE(eocd + 8);
  const totalEntries = buf.readUInt16LE(eocd + 10);
  const cdSize = buf.readUInt32LE(eocd + 12);
  const cdOffset = buf.readUInt32LE(eocd + 16);
  if (diskNo !== 0 || cdDisk !== 0 || entriesDisk !== totalEntries) throw fail("不支持分卷 zip");
  if (totalEntries === 0xffff || cdSize === 0xffffffff || cdOffset === 0xffffffff) {
    throw fail("不支持 ZIP64 格式的 artifact zip");
  }
  fs.mkdirSync(destDir, { recursive: true });
  const root = path.resolve(destDir);
  const written = [];
  let p = cdOffset;
  for (let i = 0; i < totalEntries; i++) {
    if (p + 46 > buf.length || buf.readUInt32LE(p) !== 0x02014b50) throw fail("zip 中央目录损坏");
    const method = buf.readUInt16LE(p + 10);
    const compSize = buf.readUInt32LE(p + 20);
    const uncompSize = buf.readUInt32LE(p + 24);
    const nameLen = buf.readUInt16LE(p + 28);
    const extraLen = buf.readUInt16LE(p + 30);
    const commentLen = buf.readUInt16LE(p + 32);
    const externalAttrs = buf.readUInt32LE(p + 38);
    const localOffset = buf.readUInt32LE(p + 42);
    const name = buf.subarray(p + 46, p + 46 + nameLen).toString("utf8").replace(/\\/g, "/");
    p += 46 + nameLen + extraLen + commentLen;
    if (name.endsWith("/")) continue;
    const segments = name.split("/").filter((s) => s && s !== ".");
    if (!segments.length) continue;
    if (name.startsWith("/") || /^[A-Za-z]:/.test(name) || segments.includes("..")) {
      throw fail(`zip 内含非法路径，拒绝解压：${name}`);
    }
    if ((externalAttrs & 0o170000) === 0o120000) throw fail(`zip 内含符号链接，拒绝解压：${name}`);
    if (localOffset + 30 > buf.length || buf.readUInt32LE(localOffset) !== 0x04034b50) {
      throw fail(`zip 本地文件头损坏：${name}`);
    }
    const lNameLen = buf.readUInt16LE(localOffset + 26);
    const lExtraLen = buf.readUInt16LE(localOffset + 28);
    const dataStart = localOffset + 30 + lNameLen + lExtraLen;
    const dataEnd = dataStart + compSize;
    if (dataEnd > buf.length) throw fail(`zip 数据越界：${name}`);
    const comp = buf.subarray(dataStart, dataEnd);
    let data;
    if (method === 0) data = comp;
    else if (method === 8) data = zlib.inflateRawSync(comp);
    else throw fail(`不支持的 zip 压缩方法 ${method}：${name}`);
    const target = path.resolve(root, ...segments);
    if (target !== root && !target.startsWith(root + path.sep)) throw fail(`zip 路径越界：${name}`);
    fs.mkdirSync(path.dirname(target), { recursive: true });
    fs.writeFileSync(target, data);
    written.push({ name, path: target, size: data.length });
  }
  return written;
}

/** 解析 `sha256sum` / `shasum -a 256` 的输出（按 basename 索引）。 */
export function parseSha256Sums(text) {
  const map = new Map();
  for (const line of String(text).replace(/\r\n/g, "\n").split("\n")) {
    const m = /^([0-9a-f]{64})\s+\*?(.+?)\s*$/i.exec(line.trim());
    if (!m) continue;
    const name = path.posix.basename(m[2].replace(/\\/g, "/"));
    if (name) map.set(name, m[1].toLowerCase());
  }
  return map;
}

function walkFiles(root, dir = root, acc = []) {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const abs = path.join(dir, entry.name);
    if (entry.isDirectory()) walkFiles(root, abs, acc);
    else if (entry.isFile()) acc.push({ abs, rel: path.relative(root, abs) });
  }
  return acc;
}

async function fileSha256(file) {
  const hash = crypto.createHash("sha256");
  for await (const chunk of fs.createReadStream(file)) hash.update(chunk);
  return hash.digest("hex");
}

/**
 * 下载一个 artifact、解压、核对期望文件（及 SHA256SUMS.txt 里的哈希），再原子挪到 destDir。
 * 先在 destDir 下的临时目录里验证，任何一步失败都不会污染已有的 assets/<tag>/。
 */
export async function downloadAndCollectArtifact({
  owner,
  repo,
  token,
  run,
  artifactName,
  expectedFiles,
  destDir,
  fetchImpl = fetch,
  sleepImpl = defaultSleep,
  pollMs = 15_000,
  timeoutMs = 15 * 60_000,
  log,
}) {
  const artifacts = await listRunArtifacts({ owner, repo, token, runId: run.id, fetchImpl, sleepImpl });
  const artifact = artifacts.find((a) => a?.name === artifactName);
  const runUrl = run?.html_url ?? `https://github.com/${owner}/${repo}/actions/runs/${run?.id}`;
  if (!artifact) {
    throw fail(
      `GitHub Actions 运行 #${run.id} 里没有 artifact「${artifactName}」`,
      [`运行页面：${runUrl}`, "确认工作流最后的 upload-artifact 步骤成功。", MANUAL_ARTIFACT_HINT].join("\n"),
    );
  }
  if (artifact.expired) {
    throw fail(
      `artifact「${artifactName}」（#${artifact.id}）已过期`,
      [`运行页面：${runUrl}`, "重新触发工作流；或手动传入产物。", MANUAL_ARTIFACT_HINT].join("\n"),
    );
  }
  fs.mkdirSync(destDir, { recursive: true });
  const staging = fs.mkdtempSync(path.join(destDir, ".ci-download-"));
  const zipPath = path.join(staging, `${artifactName}.zip`);
  try {
    log?.(`下载 artifact「${artifactName}」（#${artifact.id}）…`);
    const bytes = await downloadArtifactToFile({
      owner,
      repo,
      token,
      artifactId: artifact.id,
      destPath: zipPath,
      fetchImpl,
      sleepImpl,
      timeoutMs,
      onRetry: ({ attempt, reason, retryInMs }) => log?.(`下载失败（${reason}），${Math.round(retryInMs / 1000)}s 后第 ${attempt} 次重试…`),
    });
    log?.(`已下载 ${artifactName}（${(bytes / 1024 / 1024).toFixed(1)} MB），解压校验…`);
    const extractDir = path.join(staging, "extracted");
    extractZip(zipPath, extractDir);
    const allFiles = walkFiles(extractDir);
    const findByName = (name) => {
      const hits = allFiles.filter((f) => path.basename(f.rel) === name);
      if (hits.length > 1) throw fail(`artifact「${artifactName}」里有多个同名文件：${name}`);
      return hits[0] ?? null;
    };
    const sumsFile = findByName("SHA256SUMS.txt");
    const sums = sumsFile ? parseSha256Sums(fs.readFileSync(sumsFile.abs, "utf8")) : new Map();
    const outputs = [];
    for (const name of expectedFiles) {
      const hit = findByName(name);
      if (!hit) {
        throw fail(
          `artifact「${artifactName}」里缺少产物：${name}`,
          [`运行页面：${runUrl}`, "确认 macos.yml / linux.yml 的 Collect artifacts 步骤产出了该文件。", MANUAL_ARTIFACT_HINT].join("\n"),
        );
      }
      const size = fs.statSync(hit.abs).size;
      if (size === 0) throw fail(`artifact「${artifactName}」里的产物是空文件：${name}`);
      if (sums.size > 0) {
        const want = sums.get(name);
        if (!want) throw fail(`artifact「${artifactName}」的 SHA256SUMS.txt 没有列出 ${name}`);
        const got = await fileSha256(hit.abs);
        if (got !== want) throw fail(`artifact「${artifactName}」里 ${name} 的 sha256 与 SHA256SUMS.txt 不符（期望 ${want}，实际 ${got}）`);
      }
      outputs.push({ name, abs: hit.abs, size });
    }
    const moved = [];
    for (const out of outputs) {
      const dest = path.join(destDir, out.name);
      fs.rmSync(dest, { force: true });
      fs.renameSync(out.abs, dest);
      moved.push(dest);
    }
    return moved;
  } finally {
    fs.rmSync(staging, { recursive: true, force: true });
  }
}

/**
 * 完整自动流程：校验 ref 提交 → 触发全部工作流 → 定位新运行 → **回调 onDispatched（本机 Windows/Android 构建）**
 * → 并行等待 → 并行下载/解压 artifact 到 destDir。返回 `{ [workflow.key]: [绝对路径...] }`（顺序同 expectedFiles）。
 */
export async function runCiDesktopArtifacts({
  owner,
  repo,
  token,
  ref,
  headSha,
  destDir,
  workflows,
  timeoutMs = 90 * 60_000,
  discoverTimeoutMs = 3 * 60_000,
  pollMs = 15_000,
  apiPollMs = 3000,
  fetchImpl = fetch,
  sleepImpl = defaultSleep,
  now = Date.now,
  onDispatched = async () => {},
  log = {},
}) {
  if (!owner || !repo || !token) throw fail("GitHub Actions 自动构建缺少 owner/repo/token");
  if (!ref) throw fail("缺少触发工作流的 ref");
  if (!Array.isArray(workflows) || workflows.length === 0) throw fail("没有配置要触发的工作流");
  const lg = {
    step: log.step ?? (() => {}),
    note: log.note ?? (() => {}),
    ok: log.ok ?? (() => {}),
    warn: log.warn ?? (() => {}),
  };

  // 1) 远端 ref 必须与本地 HEAD 是同一个提交：工作流构建远端提交，tag 打在本地 HEAD 上。
  let remoteSha;
  try {
    remoteSha = await resolveRefCommit({ owner, repo, token, ref, fetchImpl, sleepImpl });
  } catch (e) {
    throw fail(e.message, [e.hint, "确认当前提交已推送到 GitHub，或用 --ci-ref 指定远端分支/标签。"].filter(Boolean).join("\n"));
  }
  if (headSha && remoteSha.toLowerCase() !== String(headSha).toLowerCase()) {
    throw fail(
      `GitHub ref「${ref}」指向 ${remoteSha.slice(0, 12)}，与本地 HEAD ${String(headSha).slice(0, 12)} 不一致`,
      "workflow_dispatch 构建的是远端 ref：先把本地 HEAD 推送到 GitHub（git push github <分支>），或改用指向同一提交的 --ci-ref；否则 CI 产物与将要打 tag 的代码不一致。",
    );
  }

  // 2) 记录触发前已有的运行 id；dispatch API 不返回 run id，只能靠「新出现的同一提交运行」定位。
  const beforeIds = new Map();
  for (const wf of workflows) {
    const runs = await listWorkflowRuns({ owner, repo, token, workflow: wf.workflow, fetchImpl, sleepImpl });
    beforeIds.set(wf.key, new Set(runs.map((r) => r.id)));
  }
  for (const wf of workflows) {
    try {
      await dispatchWorkflow({ owner, repo, token, workflow: wf.workflow, ref, fetchImpl });
    } catch (e) {
      throw fail(`触发 ${wf.workflow}（ref=${ref}）失败：${e.message}`, e.hint);
    }
    lg.note(`已触发 ${wf.workflow}（ref=${ref}）`);
  }

  // 3) 定位本次新产生的运行
  const runs = {};
  await Promise.all(
    workflows.map(async (wf) => {
      const run = await waitForDispatchedRun({
        owner,
        repo,
        token,
        workflow: wf.workflow,
        ref,
        headSha: remoteSha,
        beforeIds: beforeIds.get(wf.key),
        pollMs: apiPollMs,
        timeoutMs: discoverTimeoutMs,
        fetchImpl,
        sleepImpl,
        now,
      });
      runs[wf.key] = run;
      lg.ok(`${wf.label} 运行 #${run.id}：${run.html_url ?? "(无页面地址)"}`);
    }),
  );

  // 4) 工作流已经在远端跑：趁等待期间做本机构建（Windows exe + Android APK），两者互不抢目录。
  await onDispatched(runs);

  // 5) 并行等待所有运行完成
  lg.step("等待 GitHub Actions 完成（macOS 与 Linux 并行构建）");
  const lastStatus = new Map();
  const completed = await Promise.all(
    workflows.map(async (wf) => {
      const run = runs[wf.key];
      return waitForRun({
        owner,
        repo,
        token,
        run,
        label: wf.label,
        pollMs,
        timeoutMs,
        fetchImpl,
        sleepImpl,
        now,
        onUpdate: ({ status, elapsedMs }) => {
          if (lastStatus.get(wf.key) === status) return;
          lastStatus.set(wf.key, status);
          lg.note(`${wf.label}：${status}（已等待 ${fmtDuration(elapsedMs)}）`);
        },
      });
    }),
  );

  // 6) 并行下载并解压 artifact 到 destDir（release.mjs 期望的 assets/<tag>/ 路径）
  lg.step(`下载 GitHub Actions artifacts → ${destDir}`);
  const result = {};
  await Promise.all(
    workflows.map(async (wf, i) => {
      const run = completed[i];
      try {
        result[wf.key] = await downloadAndCollectArtifact({
          owner,
          repo,
          token,
          run,
          artifactName: wf.artifact,
          expectedFiles: wf.expectedFiles,
          destDir,
          fetchImpl,
          sleepImpl,
          pollMs: apiPollMs,
          timeoutMs: 15 * 60_000,
          log: (m) => lg.ok(`[${wf.label}] ${m}`),
        });
      } catch (e) {
        throw fail(e.message, e.hint);
      }
    }),
  );
  for (const wf of workflows) {
    for (const f of result[wf.key] ?? []) lg.ok(`[${wf.label}] ${path.basename(f)} 就绪`);
  }
  return result;
}
