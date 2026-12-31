#!/usr/bin/env node
// 两份 update.json 生成逻辑 + 官网 release.json 新字段契约（github + proxy）的单元测试。
// 不联网、不读 release.local.json：用固定 cfg 验证 mirrors 顺序、字段一致性与校验规则。
// 跑法：node scripts/test-release-manifest.mjs（`npm test` 自动发现并运行）
import {
  GH_PROXY_PREFIX,
  buildManifestPair,
  ghProxyUrl,
  manifestEndpoints,
  mirrorsFor,
} from "./lib/release-common.mjs";
import { buildWebsiteRelease, mirrorLinks } from "./lib/website-sync.mjs";

let failures = 0;
const check = (name, ok, detail = "") => {
  console.log(`${ok ? "PASS" : "FAIL"}  ${name}${ok || !detail ? "" : ` —— ${detail}`}`);
  if (!ok) failures += 1;
};
const throws = (fn, pattern) => {
  try {
    fn();
    return false;
  } catch (e) {
    return pattern.test(e.message);
  }
};

const CFG = {
  github: { owner: "x177plus", repo: "OrbDrop" },
  gitee: { owner: "x177plus", repo: "OrbDrop", manifestBranch: "master" },
  tagPrefix: "v",
  localMirrorBase: "http://127.0.0.1:8788",
};
const VERSION = "9.9.9";
const CODE = 9009009;
const PRODUCTS = [
  { group: "desktop", key: "windows-x86_64", name: `OrbDrop_${VERSION}_windows_x64.exe`, size: 101, sha256: "a".repeat(64), sig: "sig-exe" },
  { group: "desktop", key: "macos-universal", name: `OrbDrop_${VERSION}_macos_universal.app.zip`, size: 202, sha256: "b".repeat(64), sig: "sig-mac" },
  { group: "desktop", key: "linux-x86_64", name: `OrbDrop_${VERSION}_linux_x86_64.AppImage`, size: 303, sha256: "c".repeat(64), sig: "sig-linux" },
  { group: "android", key: "universal", name: `OrbDrop_${VERSION}_android_universal.apk`, size: 404, sha256: "d".repeat(64) },
  { group: "android", key: "arm64-v8a", name: `OrbDrop_${VERSION}_android_arm64.apk`, size: 505, sha256: "e".repeat(64) },
];
const GH_BASE = `https://github.com/x177plus/OrbDrop/releases/download/v${VERSION}/`;

/* 1) mirrors 顺序：GitHub 版 [GitHub, gh-proxy]；Gitee 过渡版 [gh-proxy, GitHub]，且不含 gitee.com */
{
  const file = `OrbDrop_${VERSION}_windows_x64.exe`;
  const gh = mirrorsFor(CFG, VERSION, file);
  const giteeMirrors = mirrorsFor(CFG, VERSION, file, { variant: "gitee" });
  check(
    "mirrorsFor 远端 GitHub 版：GitHub 直链在前、gh-proxy 在后",
    gh.length === 2 && gh[0] === `${GH_BASE}${file}` && gh[1] === `${GH_PROXY_PREFIX}${gh[0]}`,
    JSON.stringify(gh),
  );
  check(
    "mirrorsFor 远端 Gitee 过渡版：gh-proxy 在前、GitHub 直链在后，无 gitee.com",
    giteeMirrors.length === 2 &&
      giteeMirrors[0] === gh[1] &&
      giteeMirrors[1] === gh[0] &&
      giteeMirrors.every((u) => !u.includes("gitee.com")),
    JSON.stringify(giteeMirrors),
  );
  const localGh = mirrorsFor(CFG, VERSION, file, { local: true });
  const localGitee = mirrorsFor(CFG, VERSION, file, { local: true, variant: "gitee" });
  check(
    "--local 演练 mirrors 指向本机 /gh 与 /proxy，不误用真实 gh-proxy 地址",
    localGh.length === 2 &&
      localGh[0] === `http://127.0.0.1:8788/gh/assets/v${VERSION}/${file}` &&
      localGh[1] === `http://127.0.0.1:8788/proxy/assets/v${VERSION}/${file}` &&
      localGitee[0] === localGh[1] &&
      localGitee[1] === localGh[0] &&
      [...localGh, ...localGitee].every((u) => !u.includes("gh-proxy.com")),
    JSON.stringify({ localGh, localGitee }),
  );
  check("mirrorsFor 拒绝未知清单形态", throws(() => mirrorsFor(CFG, VERSION, file, { variant: "other" }), /未知的清单形式/));

  /* 2) 两份清单：字段一致（除 mirrors）、键顺序/档位完整、签名与哈希一致 */
  const { github, gitee } = buildManifestPair(CFG, {
    version: VERSION,
    versionCode: CODE,
    notes: "测试说明",
    pubDate: "2026-12-31T00:00:00Z",
    products: PRODUCTS,
  });
  const stripMirrors = (m) => JSON.parse(JSON.stringify(m, (key, value) => (key === "mirrors" ? undefined : value)));
  check("两份清单除 mirrors 外字段完全一致", JSON.stringify(stripMirrors(github)) === JSON.stringify(stripMirrors(gitee)));
  check(
    "两份清单顶层字段与档位齐全且键顺序一致",
    github.version === VERSION &&
      github.versionCode === CODE &&
      github.notes === "测试说明" &&
      github.pubDate === "2026-12-31T00:00:00Z" &&
      Object.keys(github.desktop).join(",") === "windows-x86_64,macos-universal,linux-x86_64" &&
      Object.keys(github.android).join(",") === "universal,arm64-v8a" &&
      Object.keys(github.desktop).join(",") === Object.keys(gitee.desktop).join(",") &&
      Object.keys(github.android).join(",") === Object.keys(gitee.android).join(","),
  );
  const allEntries = (m) => [...Object.values(m.desktop), ...Object.values(m.android)];
  const ghOk = allEntries(github).every(
    (a) => a.mirrors[0].startsWith(GH_BASE) && a.mirrors[1] === ghProxyUrl(a.mirrors[0]),
  );
  const giteeOk = allEntries(gitee).every(
    (a) =>
      a.mirrors[0].startsWith(`${GH_PROXY_PREFIX}${GH_BASE}`) &&
      a.mirrors[1] === a.mirrors[0].slice(GH_PROXY_PREFIX.length) &&
      a.mirrors[1].startsWith(GH_BASE) &&
      !a.mirrors.some((u) => /gitee\.com/i.test(u)),
  );
  check("GitHub 版每个产物 mirrors = [GitHub 直链, gh-proxy]", ghOk);
  check("Gitee 过渡版每个产物 mirrors = [gh-proxy, GitHub 直链] 且无 gitee.com 产物链接", giteeOk);
  check(
    "签名只写桌面端、安卓不写 sig",
    allEntries(github).filter((a) => a.sig).length === 3 &&
      Object.values(github.android).every((a) => !("sig" in a)) &&
      Object.values(gitee.android).every((a) => !("sig" in a)),
  );
  check(
    "两份清单的 size/sha256/sig 逐项一致",
    PRODUCTS.every((p) => {
      const a = (p.group === "desktop" ? github.desktop : github.android)[p.key];
      const b = (p.group === "desktop" ? gitee.desktop : gitee.android)[p.key];
      return a.size === b.size && a.sha256 === b.sha256 && a.sig === b.sig && a.size === p.size && a.sha256 === p.sha256;
    }),
  );

  /* 3) 发布侧清单地址与形态 */
  const eps = manifestEndpoints(CFG);
  check(
    "manifestEndpoints：GitHub 直连 + gh-proxy（GitHub 版）→ Gitee Release + raw（Gitee 过渡版）",
    eps.length === 4 &&
      eps[0].url === "https://github.com/x177plus/OrbDrop/releases/latest/download/update.json" &&
      eps[0].variant === "github" &&
      eps[1].url === `${GH_PROXY_PREFIX}${eps[0].url}` &&
      eps[1].variant === "github" &&
      eps[2].url === "https://gitee.com/x177plus/OrbDrop/releases/download/latest/update.json" &&
      eps[2].variant === "gitee" &&
      eps[3].url === "https://gitee.com/x177plus/OrbDrop/raw/master/update.json" &&
      eps[3].variant === "gitee",
  );

  /* 4) 官网 release.json 新契约：github + proxy，无 gitee；两份清单产出一致 */
  const siteFromGithub = buildWebsiteRelease(github);
  const siteFromGitee = buildWebsiteRelease(gitee);
  check(
    "官网 release.json 从 GitHub 版与 Gitee 过渡版清单生成结果一致",
    JSON.stringify(siteFromGithub) === JSON.stringify(siteFromGitee),
  );
  const win = siteFromGithub.artifacts.windowsX64;
  check(
    "官网产物字段为 name/size/sha256/github/proxy（无 gitee）",
    win.name === `OrbDrop_${VERSION}_windows_x64.exe` &&
      win.size === 101 &&
      win.sha256 === "a".repeat(64) &&
      win.github === `${GH_BASE}OrbDrop_${VERSION}_windows_x64.exe` &&
      win.proxy === `${GH_PROXY_PREFIX}${win.github}` &&
      !("gitee" in win) &&
      !("gitee" in siteFromGithub.artifacts.androidArm64) &&
      !("gitee" in siteFromGithub.artifacts.macosUniversal) &&
      !("gitee" in siteFromGithub.artifacts.linuxAppImage),
  );
  check(
    "官网 release.json 保留版本/日期/安卓与桌面档位",
    siteFromGithub.version === VERSION &&
      siteFromGithub.released === "2026-12-31" &&
      siteFromGithub.artifacts.androidArm64.name === `OrbDrop_${VERSION}_android_arm64.apk` &&
      siteFromGithub.artifacts.androidUniversal.size === 404 &&
      siteFromGithub.artifacts.macosUniversal.proxy ===
        `${GH_PROXY_PREFIX}${siteFromGithub.artifacts.macosUniversal.github}` &&
      siteFromGithub.artifacts.linuxAppImage.github === `${GH_BASE}OrbDrop_${VERSION}_linux_x86_64.AppImage`,
  );
  check(
    "mirrorLinks 接受 Gitee 过渡版的反序 mirrors",
    JSON.stringify(mirrorLinks("test", gitee.desktop["windows-x86_64"].mirrors)) ===
      JSON.stringify({
        github: github.desktop["windows-x86_64"].mirrors[0],
        proxy: github.desktop["windows-x86_64"].mirrors[1],
      }),
  );
  check(
    "旧形态（只有 GitHub+Gitee，缺 gh-proxy）必须报错",
    throws(
      () =>
        buildWebsiteRelease({
          ...github,
          desktop: {
            ...github.desktop,
            "windows-x86_64": {
              ...github.desktop["windows-x86_64"],
              mirrors: [
                `https://github.com/x177plus/OrbDrop/releases/download/v${VERSION}/a.exe`,
                `https://gitee.com/x177plus/OrbDrop/releases/download/v${VERSION}/a.exe`,
              ],
            },
          },
        }),
      /缺少 GitHub 或 gh-proxy/,
    ),
  );
  check(
    "gh-proxy 与 GitHub 地址不对应必须报错",
    throws(
      () =>
        mirrorLinks("test", [
          `https://github.com/x177plus/OrbDrop/releases/download/v${VERSION}/a.exe`,
          `https://gh-proxy.com/https://github.com/x177plus/OrbDrop/releases/download/v${VERSION}/b.exe`,
        ]),
      /不对应/,
    ),
  );
  check(
    "macosDmg/linuxDeb 的 github+proxy 直通保留",
    (() => {
      const dmg = {
        name: `OrbDrop_${VERSION}_macos_universal.dmg`,
        size: 1,
        sha256: "f".repeat(64),
        github: `${GH_BASE}OrbDrop_${VERSION}_macos_universal.dmg`,
        proxy: `${GH_PROXY_PREFIX}${GH_BASE}OrbDrop_${VERSION}_macos_universal.dmg`,
      };
      const deb = {
        name: `OrbDrop_${VERSION}_linux_x86_64.deb`,
        size: 2,
        sha256: "1".repeat(64),
        github: `${GH_BASE}OrbDrop_${VERSION}_linux_x86_64.deb`,
        proxy: `${GH_PROXY_PREFIX}${GH_BASE}OrbDrop_${VERSION}_linux_x86_64.deb`,
      };
      const site = buildWebsiteRelease(github, dmg, deb);
      return (
        site.artifacts.macosDmg.proxy === `${GH_PROXY_PREFIX}${site.artifacts.macosDmg.github}` &&
        site.artifacts.linuxDeb.github === deb.github &&
        site.artifacts.linuxDeb.proxy === deb.proxy &&
        !("gitee" in site.artifacts.macosDmg) &&
        !("gitee" in site.artifacts.linuxDeb)
      );
    })(),
  );
}

if (failures > 0) {
  console.error(`\ntest-release-manifest: ${failures} 项失败`);
  process.exit(1);
}
console.log("\ntest-release-manifest: 全部通过");
