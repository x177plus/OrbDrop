/**
 * 项目公开信息（桌面端与移动端设置页共用）。
 *
 * 仓库地址与发版脚本、更新清单常量指向同一个仓：
 * - `scripts/lib/release-common.mjs`：`github.owner = x177plus`、`github.repo = OrbDrop`
 * - `src-tauri/src/update/mod.rs`：`MANIFEST_ENDPOINTS` 的 GitHub 地址
 */
import { openUrl } from '@tauri-apps/plugin-opener';

/** 项目 GitHub 仓库地址（设置页那颗 GitHub 图标按钮打开它）。 */
export const PROJECT_GITHUB_URL = 'https://github.com/x177plus/OrbDrop';

/** OrbDrop 官网地址（设置页「官网」按钮打开它）。 */
export const PROJECT_WEBSITE_URL = 'https://app.177.plus/OrbDrop/';

/** 用系统默认浏览器打开项目 GitHub 仓库（桌面端与安卓都走 tauri-plugin-opener）。 */
export async function openProjectGitHub(): Promise<void> {
  await openUrl(PROJECT_GITHUB_URL);
}

/** 用系统默认浏览器打开 OrbDrop 官网（桌面端与安卓都走 tauri-plugin-opener）。 */
export async function openProjectWebsite(): Promise<void> {
  await openUrl(PROJECT_WEBSITE_URL);
}
