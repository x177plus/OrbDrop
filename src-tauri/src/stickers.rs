//! 表情包：本机收藏 + 表情联想数据源。
//!
//! 两条数据路线（C 方案）：
//! - `ChineseBQB` 开放数据源：下载 `catalog/search.json` 到本机，查询走本地索引；
//! - 斗图啦 `doutula.com`：用户端 Rust 后端直接抓 HTML 搜索页，解析图片 URL。
//!
//! 收藏的文件、缩略图和索引都在 `<数据目录>/stickers/`。压缩由前端 canvas 完成，
//! 这里只负责校验、落盘、去重和索引；远程图片下载到临时目录，交给前端读取后压缩/发送。

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MAX_STICKER_BYTES: usize = 512 * 1024;
const MAX_REMOTE_BYTES: usize = 12 * 1024 * 1024;
const MAX_BQB_INDEX_BYTES: usize = 20 * 1024 * 1024;
const MAX_DOUTULA_HTML_BYTES: usize = 2 * 1024 * 1024;
const BQB_INDEX_URL: &str = "https://zhaoolee.com/ChineseBQB/catalog/search.json";
const BQB_BASE: &str = "https://zhaoolee.com/ChineseBQB/";
const BQB_INDEX_MAX_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const STICKER_EXTS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp"];
const THUMB_EXTS: &[&str] = &["png", "webp"];
const BROWSER_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
     (KHTML, like Gecko) Chrome/120.0 Safari/537.36";

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn stickers_dir() -> PathBuf {
    crate::config::data_dir().join("stickers")
}

fn files_dir() -> PathBuf {
    stickers_dir().join("files")
}

fn thumbs_dir() -> PathBuf {
    stickers_dir().join("thumbs")
}

fn tmp_dir() -> PathBuf {
    stickers_dir().join("tmp")
}

fn index_path() -> PathBuf {
    stickers_dir().join("index.json")
}

fn bqb_index_path() -> PathBuf {
    stickers_dir().join("bqb-index.json")
}

fn ensure_dirs() -> Result<(), String> {
    for dir in [stickers_dir(), files_dir(), thumbs_dir(), tmp_dir()] {
        std::fs::create_dir_all(&dir).map_err(|e| format!("创建表情目录失败：{e}"))?;
    }
    Ok(())
}

fn clean_ext(ext: &str) -> Result<String, String> {
    let ext = ext.trim().trim_start_matches('.').to_ascii_lowercase();
    if STICKER_EXTS.contains(&ext.as_str()) {
        Ok(ext)
    } else {
        Err(format!("不支持的表情格式：{ext}"))
    }
}

fn clean_thumb_ext(ext: &str) -> String {
    let ext = ext.trim().trim_start_matches('.').to_ascii_lowercase();
    if THUMB_EXTS.contains(&ext.as_str()) {
        ext
    } else {
        "webp".to_string()
    }
}

fn clean_name(name: &str, ext: &str) -> String {
    let leaf = name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(name)
        .trim()
        .trim_matches('.');
    let mut out: String = leaf.chars().filter(|c| !c.is_control()).take(80).collect();
    if out.is_empty() {
        out = "表情".to_string();
    }
    let suffix = format!(".{ext}");
    if !out.to_ascii_lowercase().ends_with(&suffix) {
        // 显示名按真正落盘的格式收尾，避免界面上出现“.gif”但盘上是 .webp。
        if let Some(dot) = out.rfind('.') {
            if out[dot + 1..].chars().all(|c| c.is_ascii_alphanumeric()) && out.len() - dot <= 6 {
                out.truncate(dot);
            }
        }
        out.push_str(&suffix);
    }
    out
}

fn hash_bytes(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

// ---------------------------------------------------------------------------
// 收藏
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StickerItem {
    pub id: String,
    pub name: String,
    pub path: String,
    pub thumb_path: String,
    pub ext: String,
    pub width: u32,
    pub height: u32,
    pub bytes: u64,
    pub animated: bool,
    pub source: String,
    pub created_at: u64,
    pub last_used_at: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StickerIndex {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    items: Vec<StickerItem>,
}

impl StickerIndex {
    fn load() -> Result<Self, String> {
        ensure_dirs()?;
        let path = index_path();
        if !path.exists() {
            return Ok(Self {
                version: 1,
                items: Vec::new(),
            });
        }
        let text = std::fs::read_to_string(&path).map_err(|e| format!("读取表情索引失败：{e}"))?;
        let mut index: StickerIndex =
            serde_json::from_str(&text).map_err(|e| format!("解析表情索引失败：{e}"))?;
        if index.version == 0 {
            index.version = 1;
        }
        Ok(index)
    }

    fn save(&self) -> Result<(), String> {
        ensure_dirs()?;
        let text =
            serde_json::to_vec_pretty(self).map_err(|e| format!("序列化表情索引失败：{e}"))?;
        crate::config::write_atomic(&index_path(), &text)
            .map_err(|e| format!("保存表情索引失败：{e}"))?;
        Ok(())
    }
}

fn decode_b64(value: &str) -> Result<Vec<u8>, String> {
    let trimmed = value.trim();
    let payload = trimmed.split_once(',').map(|(_, b)| b).unwrap_or(trimmed);
    base64::engine::general_purpose::STANDARD
        .decode(payload)
        .map_err(|e| format!("图片 base64 解码失败：{e}"))
}

fn save_favorite(
    data: String,
    thumb_data: String,
    ext: String,
    thumb_ext: String,
    name: String,
    source: String,
    width: u32,
    height: u32,
    animated: bool,
) -> Result<StickerItem, String> {
    ensure_dirs()?;
    let ext = clean_ext(&ext)?;
    let thumb_ext = clean_thumb_ext(&thumb_ext);
    let bytes = decode_b64(&data)?;
    if bytes.is_empty() {
        return Err("表情内容为空".into());
    }
    if bytes.len() > MAX_STICKER_BYTES {
        return Err(format!(
            "表情超过 {} KB，无法收藏",
            MAX_STICKER_BYTES / 1024
        ));
    }
    let thumb_bytes = if thumb_data.trim().is_empty() {
        bytes.clone()
    } else {
        decode_b64(&thumb_data)?
    };
    if thumb_bytes.is_empty() {
        return Err("表情缩略图为空".into());
    }
    let id = hash_bytes(&bytes);
    let name = clean_name(&name, &ext);
    let source = source.trim().to_string();
    let source = if source.is_empty() {
        "upload".to_string()
    } else {
        source.chars().take(32).collect()
    };
    let file = files_dir().join(format!("{id}.{ext}"));
    let thumb = thumbs_dir().join(format!("{id}.{thumb_ext}"));
    let mut index = StickerIndex::load()?;
    let now = now_ms();
    if let Some(pos) = index.items.iter().position(|it| it.id == id) {
        let item = {
            let existing = &mut index.items[pos];
            existing.last_used_at = now;
            if !Path::new(&existing.path).exists() {
                crate::config::write_atomic(&file, &bytes)
                    .map_err(|e| format!("保存表情失败：{e}"))?;
                existing.path = path_string(&file);
            }
            if !Path::new(&existing.thumb_path).exists() {
                crate::config::write_atomic(&thumb, &thumb_bytes)
                    .map_err(|e| format!("保存表情缩略图失败：{e}"))?;
                existing.thumb_path = path_string(&thumb);
            }
            existing.clone()
        };
        index.save()?;
        return Ok(item);
    }
    crate::config::write_atomic(&file, &bytes).map_err(|e| format!("保存表情失败：{e}"))?;
    crate::config::write_atomic(&thumb, &thumb_bytes)
        .map_err(|e| format!("保存表情缩略图失败：{e}"))?;
    let item = StickerItem {
        id,
        name,
        path: path_string(&file),
        thumb_path: path_string(&thumb),
        ext,
        width,
        height,
        bytes: bytes.len() as u64,
        animated,
        source,
        created_at: now,
        last_used_at: now,
    };
    index.items.push(item.clone());
    index.save()?;
    Ok(item)
}

fn path_string(path: &Path) -> String {
    path.to_string_lossy().to_string()
}

pub fn list_favorites() -> Result<Vec<StickerItem>, String> {
    ensure_dirs()?;
    sweep_tmp();
    let mut index = StickerIndex::load()?;
    let before = index.items.len();
    index
        .items
        .retain(|it| Path::new(&it.path).exists() && Path::new(&it.thumb_path).exists());
    if index.items.len() != before {
        index.save()?;
    }
    index
        .items
        .sort_by(|a, b| b.last_used_at.cmp(&a.last_used_at));
    Ok(index.items)
}

pub fn remove_favorites(ids: &[String]) -> Result<(), String> {
    ensure_dirs()?;
    let wanted: std::collections::HashSet<&str> = ids.iter().map(String::as_str).collect();
    let mut index = StickerIndex::load()?;
    let (removed, keep): (Vec<_>, Vec<_>) = index
        .items
        .drain(..)
        .partition(|it| wanted.contains(it.id.as_str()));
    for it in &removed {
        let _ = std::fs::remove_file(&it.path);
        let _ = std::fs::remove_file(&it.thumb_path);
    }
    index.items = keep;
    index.save()
}

pub fn touch_favorite(id: &str) -> Result<(), String> {
    let mut index = StickerIndex::load()?;
    if let Some(item) = index.items.iter_mut().find(|it| it.id == id) {
        item.last_used_at = now_ms();
        index.save()?;
    }
    Ok(())
}

fn sweep_tmp() {
    let Ok(entries) = std::fs::read_dir(tmp_dir()) else {
        return;
    };
    let cutoff = SystemTime::now() - Duration::from_secs(24 * 60 * 60);
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        let Ok(modified) = meta.modified() else {
            continue;
        };
        if modified < cutoff {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

// ---------------------------------------------------------------------------
// 数据源
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StickerResult {
    pub id: String,
    pub title: String,
    pub source: String,
    pub thumb_url: String,
    pub image_url: String,
    pub width: u32,
    pub height: u32,
    pub animated: bool,
    pub bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StickerSearch {
    pub items: Vec<StickerResult>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StickerSync {
    pub count: usize,
    pub cached: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StickerFetch {
    pub path: String,
    pub name: String,
    pub bytes: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BqbItem {
    id: String,
    name: String,
    #[serde(default)]
    label: String,
    src: String,
    thumb: String,
    #[serde(default)]
    width: u32,
    #[serde(default)]
    height: u32,
    #[serde(default)]
    animated: bool,
    #[serde(default)]
    bytes: u64,
    #[serde(default)]
    category_title: String,
    #[serde(default)]
    folder: String,
}

static BQB_CACHE: LazyLock<Mutex<Option<(u128, Vec<BqbItem>)>>> =
    LazyLock::new(|| Mutex::new(None));

fn bqb_url(rel: &str) -> String {
    let rel = rel.trim();
    if rel.starts_with("http://") || rel.starts_with("https://") {
        return rel.to_string();
    }
    format!("{BQB_BASE}{}", rel.trim_start_matches('/'))
}

fn bqb_cache_key() -> u128 {
    std::fs::metadata(bqb_index_path())
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn load_bqb_items() -> Result<Vec<BqbItem>, String> {
    let path = bqb_index_path();
    if !path.exists() {
        return Ok(Vec::new());
    }
    let key = bqb_cache_key();
    if let Ok(cache) = BQB_CACHE.lock() {
        if let Some((cached_key, items)) = cache.as_ref() {
            if *cached_key == key {
                return Ok(items.clone());
            }
        }
    }
    let text = std::fs::read_to_string(&path).map_err(|e| format!("读取本地表情索引失败：{e}"))?;
    let items: Vec<BqbItem> =
        serde_json::from_str(&text).map_err(|e| format!("解析本地表情索引失败：{e}"))?;
    if let Ok(mut cache) = BQB_CACHE.lock() {
        *cache = Some((key, items.clone()));
    }
    Ok(items)
}

fn search_bqb(items: &[BqbItem], query: &str, limit: usize) -> Vec<StickerResult> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let tokens: Vec<&str> = q.split_whitespace().filter(|t| !t.is_empty()).collect();
    let mut scored: Vec<(u32, &BqbItem)> = Vec::new();
    for item in items {
        let label = item.label.to_lowercase();
        let name = item.name.to_lowercase();
        let category = item.category_title.to_lowercase();
        let folder = item.folder.to_lowercase();
        let haystacks = [&label, &name, &category, &folder];
        let mut score = 0u32;
        let mut all = true;
        for token in &tokens {
            let mut hit = 0u32;
            if label == *token {
                hit = 100;
            } else if label.contains(token) {
                hit = 30;
            }
            if category.contains(token) {
                hit = hit.max(18);
            }
            if folder.contains(token) {
                hit = hit.max(12);
            }
            if name.contains(token) {
                hit = hit.max(8);
            }
            if hit == 0 {
                all = false;
                break;
            }
            score = score.saturating_add(hit);
        }
        if all && score > 0 {
            // 防止无用变量被优化掉：haystacks 的引用在这里只用于确保字段都被读过。
            let _ = haystacks;
            scored.push((score, item));
        }
    }
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.id.cmp(&b.1.id)));
    scored
        .into_iter()
        .take(limit)
        .map(|(_, item)| StickerResult {
            id: format!("bqb:{}", item.id),
            title: if item.label.trim().is_empty() {
                item.name.clone()
            } else {
                item.label.clone()
            },
            source: "bqb".to_string(),
            thumb_url: bqb_url(&item.thumb),
            image_url: bqb_url(&item.src),
            width: item.width,
            height: item.height,
            animated: item.animated,
            bytes: item.bytes,
        })
        .collect()
}

/// 复用一个客户端：斗图啦每次搜索都新建 Client 会丢掉 TLS/连接池，冷启动能多出 0.5–1s。
static HTTP_CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
static SYSTEM_HTTP_CLIENT: OnceLock<reqwest::Client> = OnceLock::new();

fn http_client() -> Result<reqwest::Client, String> {
    if let Some(client) = HTTP_CLIENT.get() {
        return Ok(client.clone());
    }
    crate::net::install_crypto_provider();
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(60))
        // 表情源都在国内；系统代理经常反而绕远/卡住。这里直连，与局域网请求同一口径。
        .no_proxy()
        .user_agent("Mozilla/5.0 (compatible; OrbDrop sticker source)")
        .build()
        .map_err(|e| format!("表情网络客户端创建失败：{e}"))?;
    let _ = HTTP_CLIENT.set(client.clone());
    Ok(client)
}

fn http_client_system() -> Result<reqwest::Client, String> {
    if let Some(client) = SYSTEM_HTTP_CLIENT.get() {
        return Ok(client.clone());
    }
    crate::net::install_crypto_provider();
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(60))
        // 这里**不**写 `.no_proxy()`：让 reqwest 按 system-proxy 读环境变量 / 系统代理
        // （Windows 读「Internet 选项」的 ProxyEnable + ProxyServer）。
        .user_agent("Mozilla/5.0 (compatible; OrbDrop sticker source)")
        .build()
        .map_err(|e| format!("表情网络客户端创建失败：{e}"))?;
    let _ = SYSTEM_HTTP_CLIENT.set(client.clone());
    Ok(client)
}

/// 是否配置了系统代理（环境变量或 Windows「Internet 选项」）。只有确实有代理时才做兜底
/// 重试，否则只是把同一次超时白等两遍。
fn system_proxy_configured() -> bool {
    const ENV_KEYS: [&str; 6] = [
        "HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy", "HTTP_PROXY", "http_proxy",
    ];
    if ENV_KEYS
        .iter()
        .any(|key| std::env::var_os(key).is_some_and(|value| !value.is_empty()))
    {
        return true;
    }
    #[cfg(windows)]
    {
        use winreg::enums::HKEY_CURRENT_USER;
        use winreg::RegKey;
        if let Ok(key) = RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey("Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings")
        {
            let enabled = key.get_value::<u32, _>("ProxyEnable").unwrap_or(0) != 0;
            let has_server = key
                .get_value::<String, _>("ProxyServer")
                .map(|server| !server.trim().is_empty())
                .unwrap_or(false);
            if enabled && has_server {
                return true;
            }
        }
    }
    false
}

/// 直连刚失败、系统代理刚成功：接下来这段时间先走代理，免得每条新 query 都白等一次
/// 直连超时（4s）；到期后再重新探测直连。
const PREFER_PROXY_TTL_MS: u64 = 5 * 60 * 1000;
static PREFER_PROXY_UNTIL: AtomicU64 = AtomicU64::new(0);

/// 表情远程请求：先直连（国内通常 0.3–0.5s，走系统代理反而可能绕远）；直连失败且本机配置了
/// 系统代理时再用代理重试一次——部分网络直连斗图啦会 TCP 超时，而系统代理可达。
/// 代理刚成功过的 5 分钟内代理优先，避免连续输入时每条 query 都先吃一次 4s 直连超时。
async fn send_sticker_request<F>(build: F) -> Result<reqwest::Response, String>
where
    F: Fn(&reqwest::Client) -> reqwest::RequestBuilder,
{
    let has_proxy = system_proxy_configured();
    let mut proxy_tried = false;
    if has_proxy && now_ms() < PREFER_PROXY_UNTIL.load(Ordering::Relaxed) {
        proxy_tried = true;
        let system = http_client_system()?;
        match build(&system).send().await {
            Ok(resp) if resp.status().is_success() => return Ok(resp),
            // 代理不再可用：清掉偏好，本次和下次都回到直连优先。
            _ => PREFER_PROXY_UNTIL.store(0, Ordering::Relaxed),
        }
    }
    let direct = http_client()?;
    let first_err = match build(&direct).send().await {
        Ok(resp) if resp.status().is_success() => return Ok(resp),
        Ok(resp) => format!("HTTP {}", resp.status()),
        Err(e) => format!("直连失败：{e}"),
    };
    if !has_proxy || proxy_tried {
        return Err(first_err);
    }
    let system = http_client_system()?;
    match build(&system).send().await {
        Ok(resp) if resp.status().is_success() => {
            PREFER_PROXY_UNTIL.store(now_ms().saturating_add(PREFER_PROXY_TTL_MS), Ordering::Relaxed);
            Ok(resp)
        }
        Ok(resp) => Err(format!("{first_err}；系统代理 HTTP {}", resp.status())),
        Err(e) => Err(format!("{first_err}；系统代理失败：{e}")),
    }
}

async fn read_capped(mut resp: reqwest::Response, max: usize) -> Result<Vec<u8>, String> {
    if let Some(len) = resp.content_length() {
        if len > max as u64 {
            return Err(format!("响应太大（{len} 字节，上限 {max}）"));
        }
    }
    let mut out = Vec::with_capacity(resp.content_length().unwrap_or(0).min(max as u64) as usize);
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("读取响应失败：{e}"))?
    {
        if out.len() + chunk.len() > max {
            return Err(format!("响应超过 {max} 字节上限"));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

pub async fn sync_bqb(force: bool) -> Result<StickerSync, String> {
    ensure_dirs()?;
    let path = bqb_index_path();
    if !force && path.exists() {
        if let Ok(meta) = std::fs::metadata(&path) {
            if let Ok(modified) = meta.modified() {
                if SystemTime::now()
                    .duration_since(modified)
                    .unwrap_or_default()
                    < BQB_INDEX_MAX_AGE
                {
                    // 缓存文件在期内也要能读出来；损坏/空文件直接重下，不能把坏索引钉住 7 天。
                    if let Ok(rows) = load_bqb_items() {
                        if !rows.is_empty() {
                            return Ok(StickerSync {
                                count: rows.len(),
                                cached: true,
                            });
                        }
                    }
                }
            }
        }
    }
    let client = http_client()?;
    let resp = client
        .get(BQB_INDEX_URL)
        .send()
        .await
        .map_err(|e| format!("下载 ChineseBQB 索引失败：{e}"))?;
    if !resp.status().is_success() {
        return Err(format!("下载 ChineseBQB 索引失败：HTTP {}", resp.status()));
    }
    let body = read_capped(resp, MAX_BQB_INDEX_BYTES).await?;
    let items: Vec<BqbItem> =
        serde_json::from_slice(&body).map_err(|e| format!("ChineseBQB 索引格式不正确：{e}"))?;
    if items.is_empty() {
        return Err("ChineseBQB 索引为空".into());
    }
    crate::config::write_atomic(&path, &body)
        .map_err(|e| format!("保存 ChineseBQB 索引失败：{e}"))?;
    if let Ok(mut cache) = BQB_CACHE.lock() {
        *cache = None;
    }
    Ok(StickerSync {
        count: items.len(),
        cached: false,
    })
}

fn search_limit(limit: Option<usize>) -> usize {
    // 0 = 不设上限：候选条改为懒加载，由界面按滚动分批显示/预取。
    match limit {
        Some(0) => usize::MAX,
        Some(n) => n,
        None => 8,
    }
}

/// 只查本机 ChineseBQB 索引：不联网、不受「联网补足」开关影响，也不等斗图啦。
pub async fn search_local(query: String, limit: Option<usize>) -> Result<StickerSearch, String> {
    let limit = search_limit(limit);
    let q = query.trim().to_string();
    if q.is_empty() {
        return Ok(StickerSearch {
            items: Vec::new(),
            warnings: Vec::new(),
        });
    }
    let mut warnings = Vec::new();
    let items = match load_bqb_items() {
        Ok(rows) if !rows.is_empty() => search_bqb(&rows, &q, limit),
        Ok(_) => {
            warnings.push("ChineseBQB 索引尚未同步".to_string());
            Vec::new()
        }
        Err(e) => {
            warnings.push(e);
            Vec::new()
        }
    };
    Ok(StickerSearch { items, warnings })
}

/// 只查斗图啦（联网补足）：调用前界面已经展示本地结果；失败只返回 warning，不拖垮本地结果。
pub async fn search_remote(query: String, limit: Option<usize>) -> Result<StickerSearch, String> {
    let limit = search_limit(limit);
    let q = query.trim().to_string();
    if q.is_empty() {
        return Ok(StickerSearch {
            items: Vec::new(),
            warnings: Vec::new(),
        });
    }
    match search_doutula(&q, limit).await {
        Ok(items) => Ok(StickerSearch {
            items,
            warnings: Vec::new(),
        }),
        Err(e) => Ok(StickerSearch {
            items: Vec::new(),
            warnings: vec![format!("斗图啦：{e}")],
        }),
    }
}

async fn search_doutula(query: &str, limit: usize) -> Result<Vec<StickerResult>, String> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let mut url = url::Url::parse("https://www.doutula.com/search")
        .map_err(|e| format!("斗图啦地址错误：{e}"))?;
    url.query_pairs_mut().append_pair("keyword", query);
    let resp = send_sticker_request(|client| {
        client
            .get(url.clone())
            .header(reqwest::header::USER_AGENT, BROWSER_UA)
            .header(reqwest::header::REFERER, "https://www.doutula.com/")
            // 单次 HTML 搜索最多等 4s：站点抽风时不能让候选条一直转，宁可回退已有本地结果。
            .timeout(Duration::from_secs(4))
    })
    .await
    .map_err(|e| format!("请求失败：{e}"))?;
    let body = read_capped(resp, MAX_DOUTULA_HTML_BYTES).await?;
    let html = String::from_utf8_lossy(&body);
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for tag in html.split("<img").skip(1) {
        let Some(end) = tag.find('>') else { continue };
        let tag = &tag[..end];
        let Some(src) = html_attr(tag, "src") else {
            continue;
        };
        let src = src.trim();
        // 只收 HTTPS：前端 `<img>` 会直接挂这些地址，HTTP 在 WebView 里是混合内容；
        // 发送时 `allowed_remote` 也只放行 HTTPS，别把注定失败的地址摆进结果条。
        if !src.starts_with("https://") {
            continue;
        }
        if !src.contains("img.doutupk.com") || !is_image_url(src) {
            continue;
        }
        if !seen.insert(src.to_string()) {
            continue;
        }
        let name = html_attr(tag, "alt").unwrap_or_default();
        let width = html_attr(tag, "width")
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(0);
        let height = html_attr(tag, "height")
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(0);
        let title = if name.trim().is_empty() {
            file_name_from_url(src)
        } else {
            name
        };
        out.push(StickerResult {
            id: format!("doutula:{}", &hash_bytes(src.as_bytes())[..16]),
            title,
            source: "doutula".to_string(),
            thumb_url: src.to_string(),
            image_url: src.to_string(),
            width,
            height,
            animated: src.to_ascii_lowercase().ends_with(".gif"),
            bytes: 0,
        });
        if out.len() >= limit {
            break;
        }
    }
    Ok(out)
}

fn html_attr(tag: &str, name: &str) -> Option<String> {
    let needle = format!("{name}=\"");
    let start = tag.find(&needle)? + needle.len();
    let rest = &tag[start..];
    let end = rest.find('"')?;
    let raw = &rest[..end];
    Some(
        raw.replace("&amp;", "&")
            .replace("&#39;", "'")
            .replace("&quot;", "\""),
    )
}

fn is_image_url(url: &str) -> bool {
    let lower = url.split('?').next().unwrap_or(url).to_ascii_lowercase();
    ["png", "jpg", "jpeg", "gif", "webp"]
        .iter()
        .any(|ext| lower.ends_with(&format!(".{ext}")))
}

fn file_name_from_url(url: &str) -> String {
    url.split('?')
        .next()
        .unwrap_or(url)
        .rsplit('/')
        .next()
        .unwrap_or("表情")
        .to_string()
}

fn allowed_remote(source: &str, url: &url::Url) -> bool {
    if url.scheme() != "https" {
        return false;
    }
    match source {
        "bqb" => url.host_str() == Some("zhaoolee.com") && url.path().starts_with("/ChineseBQB/"),
        "doutula" => {
            url.host_str() == Some("img.doutupk.com")
                && url.path().starts_with("/production/uploads/image/")
        }
        _ => false,
    }
}

pub async fn fetch_remote(source: String, url: String) -> Result<StickerFetch, String> {
    ensure_dirs()?;
    sweep_tmp();
    let parsed = url::Url::parse(&url).map_err(|e| format!("图片地址无效：{e}"))?;
    if !allowed_remote(&source, &parsed) {
        return Err("不受支持的表情图片地址".into());
    }
    let ext = clean_ext(parsed.path().rsplit('.').next().unwrap_or(""))?;
    let resp = send_sticker_request(|client| {
        let mut req = client
            .get(parsed.clone())
            .header(reqwest::header::USER_AGENT, BROWSER_UA);
        if source == "doutula" {
            req = req.header(reqwest::header::REFERER, "https://www.doutula.com/");
        }
        req
    })
    .await
    .map_err(|e| format!("下载表情失败：{e}"))?;
    if let Some(content_type) = resp.headers().get(reqwest::header::CONTENT_TYPE) {
        let ct = content_type.to_str().unwrap_or("").to_ascii_lowercase();
        if !ct.starts_with("image/") && !ct.is_empty() {
            return Err(format!("目标不是图片：{ct}"));
        }
    }
    let body = read_capped(resp, MAX_REMOTE_BYTES).await?;
    if body.is_empty() {
        return Err("表情图片为空".into());
    }
    let name = file_name_from_url(&url);
    let name = if name.is_empty() {
        format!("表情.{ext}")
    } else {
        name
    };
    let path = tmp_dir().join(format!("{}.{}", uuid::Uuid::new_v4(), ext));
    crate::config::write_atomic(&path, &body).map_err(|e| format!("保存临时表情失败：{e}"))?;
    Ok(StickerFetch {
        path: path_string(&path),
        name,
        bytes: body.len() as u64,
    })
}

#[tauri::command]
pub fn sticker_list() -> Result<Vec<StickerItem>, String> {
    list_favorites()
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn sticker_add(
    data: String,
    thumb_data: String,
    ext: String,
    thumb_ext: String,
    name: String,
    source: String,
    width: u32,
    height: u32,
    animated: bool,
) -> Result<StickerItem, String> {
    save_favorite(
        data, thumb_data, ext, thumb_ext, name, source, width, height, animated,
    )
}

#[tauri::command]
pub fn sticker_remove(ids: Vec<String>) -> Result<(), String> {
    remove_favorites(&ids)
}

#[tauri::command]
pub fn sticker_touch(id: String) -> Result<(), String> {
    touch_favorite(&id)
}

#[tauri::command]
pub async fn sticker_bqb_sync(force: Option<bool>) -> Result<StickerSync, String> {
    sync_bqb(force.unwrap_or(false)).await
}

#[tauri::command]
pub async fn sticker_search_local(
    query: String,
    limit: Option<usize>,
) -> Result<StickerSearch, String> {
    search_local(query, limit).await
}

#[tauri::command]
pub async fn sticker_search_remote(
    query: String,
    limit: Option<usize>,
) -> Result<StickerSearch, String> {
    search_remote(query, limit).await
}

#[tauri::command]
pub async fn sticker_fetch(source: String, url: String) -> Result<StickerFetch, String> {
    fetch_remote(source, url).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_attr_reads_double_quoted() {
        let tag = r#" src="https://img.doutupk.com/a.gif" alt="开心" width="200" height="100""#;
        assert_eq!(
            html_attr(tag, "src").as_deref(),
            Some("https://img.doutupk.com/a.gif")
        );
        assert_eq!(html_attr(tag, "alt").as_deref(), Some("开心"));
    }

    #[test]
    fn bqb_item_reads_camel_case_category() {
        let raw = r#"{
            "id": "abc",
            "name": "开心.gif",
            "label": "开心",
            "src": "media/a.gif",
            "thumb": "thumbs/a.webp",
            "width": 100,
            "height": 100,
            "animated": true,
            "bytes": 1234,
            "categoryTitle": "斗图之王",
            "folder": "斗图之王BQB"
        }"#;
        let item: BqbItem = serde_json::from_str(raw).unwrap();
        assert_eq!(item.category_title, "斗图之王");
        assert_eq!(item.label, "开心");
        let hits = search_bqb(&[item], "斗图", 8);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].source, "bqb");
        assert!(hits[0].thumb_url.ends_with("thumbs/a.webp"));
    }

    #[test]
    fn clean_ext_rejects_unknown() {
        assert_eq!(clean_ext("GIF").unwrap(), "gif");
        assert!(clean_ext("svg").is_err());
    }

    #[test]
    fn clean_name_uses_storage_suffix() {
        assert_eq!(clean_name("开心.gif", "webp"), "开心.webp");
        assert_eq!(clean_name("", "webp"), "表情.webp");
    }
}

