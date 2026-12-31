//! 实况照片（Live Photo / Motion Photo）识别与静态主图提取。
//!
//! Android 主流实况照片都是「一张完整 JPEG + 末尾追加一段 MP4」，差别只在用什么元数据描述
//! 那段视频：
//! - Google Motion Photo v1：XMP `GCamera:MicroVideo="1"` + `MicroVideoOffset`（从文件末尾算的偏移）；
//! - Google Motion Photo v2：XMP `GCamera:MotionPhoto="1"` + `Container:Directory`（里面对
//!   `video/mp4` / `Semantic="MotionPhoto"` 的描述）；
//! - OPPO MPF 变体：JPEG APP2 里的 MPF 多图索引（第二张是 MP4），或直接追加 MP4；
//! - 华为/荣耀/vivo 常见形态：JPEG + 追加 MP4，XMP / 厂商 APP 段里带 motion / live / microvideo
//!   之类声明，也有只靠 MPF / 追加 MP4 表达的设备。
//!
//! 判据刻意**宽容但保守**：先把 JPEG 的段结构走一遍（拿到精确的 EOI 位置、EXIF、XMP、MPF），
//! 只有 EOI 之后确实跟着一段结构完整、以 `ftyp` + `moov`/`mdat` 组成的 MP4，才认成 Live；
//! 任何一步拿不准（截断、损坏、只有尾部垃圾、多图 JPEG 的第二张是 JPEG）都返回非 Live，
//! 不会破坏普通图片/文件路径。HEIC/HEIF 不是 JPEG SOI 开头，直接返回非 Live。
//!
//! 静态主图提取 = 保留到 EOI 为止的 JPEG、原样保留 EXIF 与其它图像段，只丢掉描述动态内容的
//! 元数据段（带 motion 标记的 XMP / 厂商 APP 段、以及 MPF 索引段）。不重新编码，原图质量不变。

use base64::Engine;
use serde::Serialize;
use std::collections::HashSet;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::UNIX_EPOCH;
use zune_core::bytestream::ZCursor;
use zune_core::colorspace::ColorSpace;
use zune_core::options::{DecoderOptions, JpegScale};
use zune_jpeg::JpegDecoder;

/// 检测时最多读多大的文件（防止把超大视频/镜像整份读进内存）。实况照片远小于这个数。
const MAX_PROBE_BYTES: u64 = 256 * 1024 * 1024;

/// 文件头嗅探只读的前缀长度：足以覆盖所有图片魔数、ISO BMFF `ftyp` 头与 `ODB1` 封装头。
/// 明确不是图片的文件只读这一段就判 `not_image`，不读整份、不受 `MAX_PROBE_BYTES` 限制。
pub(crate) const PROBE_HEADER_BYTES: usize = 16 * 1024;

/// 应用内播放追加视频的大小上限（base64 后约 85 MB 字符串走 IPC）。超过就报错让界面提示。
pub const MAX_VIDEO_BYTES: u64 = 64 * 1024 * 1024;

/// 静态主图（提取后的 JPEG）大小上限。整份实况文件可以 >12 MB，但主图本身仍要有个闸。
pub const MAX_STILL_BYTES: u64 = 32 * 1024 * 1024;

/// `live_prepare_static` 允许的源文件大小上限（64 MiB，与自动转换上限一致）。
///
/// 超过上限明确报错，由前端保留草稿并提示；不把超大文件读进内存。
pub const MAX_PREPARE_STATIC_BYTES: u64 = 64 * 1024 * 1024;

/// data URL 缓存条数：视频 data URL 很大，只留最近两条；静态主图留最近八条。
const VIDEO_CACHE_CAP: usize = 2;
const STILL_CACHE_CAP: usize = 8;
/// 列表缩略图：单条很小，留最近 256 条（另有字节总预算兜底）。
const THUMB_CACHE_CAP: usize = 256;
const THUMB_CACHE_BYTES: usize = 24 * 1024 * 1024;
/// 缩略图最长边（气泡显示上限 168px，2x/3x 屏仍清晰）。
const THUMB_MAX_DIM: u32 = 480;
const THUMB_JPEG_QUALITY: u8 = 82;
/// 缩略图源文件读取上限（Live 原文件可以远大于 12MB 预览上限）。
const MAX_THUMB_SOURCE_BYTES: u64 = 64 * 1024 * 1024;
/// 看大图用的显示尺寸预览（不是原图字节）：最长边 1024，手机/桌面看大图足够清晰，
/// 又不用把整份 Live 主图或 1200 万像素 JPEG 以数 MB base64 塞进 WebView 解码。
const PREVIEW_CACHE_CAP: usize = 12;
const PREVIEW_CACHE_BYTES: usize = 32 * 1024 * 1024;
const PREVIEW_MAX_DIM: u32 = 1024;
const PREVIEW_JPEG_QUALITY: u8 = 86;

/// data URL 缓存总字节预算（按缓存里的 data URL 字符串长度算，不是原文件大小）。
///
/// 64 MB 视频 base64 后约 85 MB，96 MB 只够放一条满尺寸视频；主图 32 MB base64 约 43 MB，
/// 48 MB 只够放一条满尺寸主图。条数上限只是第二道闸，真正兜住内存的是字节预算。
const VIDEO_CACHE_BYTES: usize = 96 * 1024 * 1024;
const STILL_CACHE_BYTES: usize = 48 * 1024 * 1024;

/// JPEG 元数据段的硬上限：单个段最长 65 KB，但堆很多段仍能撑大解析/合并内存。
const MAX_METADATA_SEGMENTS: usize = 256;
const MAX_METADATA_BYTES: usize = 4 * 1024 * 1024;
const MAX_XMP_PACKETS: usize = 16;

/// 严格 MP4 校验的结构预算（防畸形/恶意容器把严格解析拖成二次复杂度或长时间占用并发闸）。
/// 正常实况视频轨道/分片远低于这些上限；超限一律按严格校验失败回退原文件。
const MAX_MP4_TRACKS: usize = 128;
const MAX_MP4_TREX_ENTRIES: usize = 128;
const MAX_MP4_TRAF_PER_MOOF: usize = 256;
const MAX_MP4_TRAF_TOTAL: usize = 65_536;
const MAX_MP4_TRUN_PER_TRAF: usize = 64;
const MAX_MP4_SAMPLES_PER_TRUN: u32 = 1_000_000;
const MAX_MP4_SAMPLES_PER_TRAF: u64 = 4_000_000;

/// 同一文件（path + mtime + size）的 data URL 缓存，避免重播/重新打开时重复读盘与 base64。
///
/// 已知残余（P2）：版本只按 `mtime + size`，若同一路径被替换成**同字节数且 mtime 恰好相同**
/// 的不同内容，可能命中旧缓存。跨平台 `std::fs::Metadata` 没有稳定的 inode 可加，保持现状并在
/// `docs/live-photo-compat.md` 注明；缓存条目有容量/字节双预算且换路径/换 mtime/size 会淘汰。
#[derive(Debug, Clone, PartialEq, Eq)]
struct CacheKey {
    path: PathBuf,
    len: u64,
    mtime_ns: u128,
}

struct UrlCache {
    cap: usize,
    byte_cap: usize,
    bytes: usize,
    /// 队尾 = 最近使用；只留小容量，线性查找足够。
    entries: Vec<(CacheKey, String)>,
}

impl UrlCache {
    const fn new(cap: usize, byte_cap: usize) -> Self {
        Self {
            cap,
            byte_cap,
            bytes: 0,
            entries: Vec::new(),
        }
    }

    fn get(&mut self, key: &CacheKey) -> Option<String> {
        let idx = self.entries.iter().position(|(k, _)| k == key)?;
        let entry = self.entries.remove(idx);
        let out = entry.1.clone();
        self.entries.push(entry);
        Some(out)
    }

    fn insert(&mut self, key: CacheKey, value: String) {
        // 同一个路径换了内容（mtime/size 变了）：旧条目一起淘汰。
        let mut kept = Vec::with_capacity(self.entries.len() + 1);
        let mut bytes = 0usize;
        for (k, v) in self.entries.drain(..) {
            if k.path == key.path {
                continue;
            }
            bytes = bytes.saturating_add(v.len());
            kept.push((k, v));
        }
        self.entries = kept;
        self.bytes = bytes;
        // 单条就超过总预算：不缓存（宁可下次重算，也不让缓存无界）。
        if value.len() > self.byte_cap {
            return;
        }
        self.bytes = self.bytes.saturating_add(value.len());
        self.entries.push((key, value));
        while self.entries.len() > self.cap || self.bytes > self.byte_cap {
            if self.entries.is_empty() {
                break;
            }
            let (_, old) = self.entries.remove(0);
            self.bytes = self.bytes.saturating_sub(old.len());
        }
    }
}

static VIDEO_CACHE: Mutex<UrlCache> = Mutex::new(UrlCache::new(VIDEO_CACHE_CAP, VIDEO_CACHE_BYTES));
static STILL_CACHE: Mutex<UrlCache> = Mutex::new(UrlCache::new(STILL_CACHE_CAP, STILL_CACHE_BYTES));
static PREVIEW_CACHE: Mutex<UrlCache> = Mutex::new(UrlCache::new(PREVIEW_CACHE_CAP, PREVIEW_CACHE_BYTES));

/// 图片缩略图结果：`url` 是缩小的 data URL；`live` 表示源内容识别为实况照片。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageThumb {
    pub url: String,
    pub live: bool,
}

/// 缩略图缓存：按 path + mtime + size 版本化；单条大小按 data URL 长度计。
struct ThumbCache {
    cap: usize,
    byte_cap: usize,
    bytes: usize,
    entries: Vec<(CacheKey, ImageThumb)>,
}

impl ThumbCache {
    const fn new(cap: usize, byte_cap: usize) -> Self {
        Self {
            cap,
            byte_cap,
            bytes: 0,
            entries: Vec::new(),
        }
    }

    fn get(&mut self, key: &CacheKey) -> Option<ImageThumb> {
        let idx = self.entries.iter().position(|(k, _)| k == key)?;
        let entry = self.entries.remove(idx);
        let out = entry.1.clone();
        self.entries.push(entry);
        Some(out)
    }

    fn insert(&mut self, key: CacheKey, value: ImageThumb) {
        let mut kept = Vec::with_capacity(self.entries.len() + 1);
        let mut bytes = 0usize;
        for (k, v) in self.entries.drain(..) {
            if k.path == key.path {
                continue;
            }
            bytes = bytes.saturating_add(thumb_weight(&v));
            kept.push((k, v));
        }
        self.entries = kept;
        self.bytes = bytes;
        let weight = thumb_weight(&value);
        if weight > self.byte_cap {
            return;
        }
        self.bytes = self.bytes.saturating_add(weight);
        self.entries.push((key, value));
        while self.entries.len() > self.cap || self.bytes > self.byte_cap {
            if self.entries.is_empty() {
                break;
            }
            let (_, old) = self.entries.remove(0);
            self.bytes = self.bytes.saturating_sub(thumb_weight(&old));
        }
    }
}

fn thumb_weight(t: &ImageThumb) -> usize {
    t.url.len().saturating_add(16)
}

static THUMB_CACHE: Mutex<ThumbCache> = Mutex::new(ThumbCache::new(THUMB_CACHE_CAP, THUMB_CACHE_BYTES));

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveKind {
    /// Google Motion Photo v1（`GCamera:MicroVideo` / `MicroVideoOffset`）。
    MotionV1,
    /// Google Motion Photo v2（`GCamera:MotionPhoto` / `Container:Directory`）。
    MotionV2,
    /// OPPO 等厂商的 MPF 多图变体（第二张是 MP4）。
    Mpf,
    /// 只有追加 MP4（或只有厂商自定声明）的常见形态。
    AppendedMp4,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveInfo {
    pub kind: LiveKind,
    /// 静态 JPEG 的字节长度（含 EOI）。
    pub static_len: usize,
    /// 追加视频在文件里的起始偏移。
    pub video_offset: usize,
    /// 追加视频的字节长度。
    pub video_len: usize,
}

impl LiveKind {
    /// 线上/JSON 里的稳定枚举名（`live_probe` 的 `kind` 字段）。
    pub fn as_str(self) -> &'static str {
        match self {
            LiveKind::MotionV1 => "motionV1",
            LiveKind::MotionV2 => "motionV2",
            LiveKind::Mpf => "mpf",
            LiveKind::AppendedMp4 => "appendedMp4",
        }
    }
}

/// `live_probe` 的四态结果：确认是 Live 容器 / 确认是普通静态图片 / 明确不是图片 / 无法确认。
///
/// 契约（JSON，字段 camelCase；与 `paths` 逐位对齐）：
/// - `{"state":"live","kind":"motionV1"|"motionV2"|"mpf"|"appendedMp4"}`；
/// - `{"state":"still"}`：完整解析的普通静态图片（JPEG 完整到 EOI 且无追加字节；或结构完整的
///   PNG/GIF/WebP/HEIC/AVIF/BMP/TIFF 静态容器）；
/// - `{"state":"not_image"}`：内容没有图片魔数（PDF/ZIP/DOCX/文本/普通二进制等），直接按普通
///   文件处理，不阻断正常文档传输；
/// - `{"state":"unknown","reason":"<code>"}`：读不到/非文件/超限/空文件/截断或损坏/
///   JPEG 完整但 EOI 后带无法识别的追加数据等。`reason` 是稳定诊断码（`not_found`、`not_file`、
///   `too_large`、`read_failed`、`parse_failed`、`empty`、`invalid_jpeg`、`invalid_image`、
///   `unconfirmed_trailer`）。
///
/// 判定只看实际内容，不看文件名扩展名。前端把命令 reject（IPC 失败）也按 `unknown` 处理；
/// `not_image` 直接当普通文件，只有 `still` 才能当作普通静态图片直接发送，只有 `live` 才能走
/// Live 播放/发送分支。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LiveProbeState {
    Live,
    Still,
    Unknown,
    #[serde(rename = "not_image")]
    NotImage,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveProbe {
    pub state: LiveProbeState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<&'static str>,
}

impl LiveProbe {
    fn live(kind: LiveKind) -> Self {
        Self {
            state: LiveProbeState::Live,
            kind: Some(kind.as_str()),
            reason: None,
        }
    }

    fn still() -> Self {
        Self {
            state: LiveProbeState::Still,
            kind: None,
            reason: None,
        }
    }

    fn not_image() -> Self {
        Self {
            state: LiveProbeState::NotImage,
            kind: None,
            reason: None,
        }
    }

    fn unknown(reason: &'static str) -> Self {
        Self {
            state: LiveProbeState::Unknown,
            kind: None,
            reason: Some(reason),
        }
    }
}

#[derive(Debug, Default)]
struct JpegMeta {
    /// EOI 之后的偏移（静态主图的字节长度）。
    end: usize,
    /// XMP 里出现了 `MicroVideo`（v1）。
    xmp_micro: bool,
    /// XMP 里出现了 `MotionPhoto`（v2）。
    xmp_motion: bool,
    /// `MicroVideoOffset`（相对文件末尾）或同类偏移。
    offset_from_end: Option<usize>,
    /// MPF 索引指向第二张是 MP4 时的绝对偏移（只有完整确认的双项 JPEG+MP4 才会填）。
    mpf_video_at: Option<usize>,
    /// 静态提取时要丢掉的段范围 `[start, end)`（只包含有明确结构标识的动态元数据段）。
    drop_ranges: Vec<(usize, usize)>,
    /// 源 JPEG 里每个 XMP APP1 包的 XML 文本（去掉 header；转换时用于保留非动态 XMP）。
    xmp_packets: Vec<Vec<u8>>,
    /// 每个 XMP APP1 段的 `[start, end)`（转换时要整段替换成合并后的单个 XMP）。
    xmp_ranges: Vec<(usize, usize)>,
    /// 是否出现过 MPF APP2 段（不管是否合法：转换/静态处理都要按结构判断）。
    has_mpf: bool,
    /// 出现过的 MPF APP2 段数（逐段记录校验结果，不再用一个 JPEG 级布尔吞掉后续失败）。
    mpf_segments: usize,
    /// 其中无法完整确认是「双项 JPEG + MP4」的段数（含段间偏移冲突）。
    mpf_unconfirmed: usize,
    /// MPF 是否经过完整校验、明确确认是「唯一且双项 JPEG + MP4」实况结构。
    mpf_confirmed: bool,
    /// 是否出现过扩展 XMP（`http://ns.adobe.com/xmp/extension/`）：结构复杂，转换时保守回退。
    has_extended_xmp: bool,
    /// 是否出现过 Ultra HDR / GainMap 声明（命名空间或 `GainMap` 语义）。
    has_gainmap: bool,
    /// 未知私有 APPn 段里出现了动态关键词：无法确认结构，不能盲删；转换时保守回退。
    has_unconfirmed_dynamic: bool,
}

const XMP_HEADER: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
const XMP_EXTENDED_HEADER: &[u8] = b"http://ns.adobe.com/xmp/extension/\0";

/// Ultra HDR / GainMap 声明（用于非 XMP 段的兜底扫描）。XMP 里走 `live_convert` 的结构化解析，
/// 这里额外容忍 `Semantic = "GainMap"` 这类合法 XML 空白。
fn has_gainmap_marker(bytes: &[u8]) -> bool {
    if find_ci(bytes, b"hdrgm:").is_some()
        || find_ci(bytes, b"http://ns.adobe.com/hdr-gain-map").is_some()
    {
        return true;
    }
    let mut from = 0usize;
    while let Some(pos) = find_ci(&bytes[from..], b"semantic") {
        let abs = from + pos;
        let mut j = abs + b"semantic".len();
        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
            j += 1;
        }
        if bytes.get(j) == Some(&b'=') {
            j += 1;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if matches!(bytes.get(j), Some(b'"') | Some(b'\'')) {
                let quote = bytes[j];
                j += 1;
                let start = j;
                while j < bytes.len() && bytes[j] != quote {
                    j += 1;
                }
                if j < bytes.len() {
                    let norm: Vec<u8> = bytes[start..j]
                        .iter()
                        .filter(|b| !b.is_ascii_whitespace() && **b != b'_' && **b != b'-')
                        .map(|b| b.to_ascii_lowercase())
                        .collect();
                    if norm == b"gainmap" {
                        return true;
                    }
                }
            }
        }
        from = abs + 1;
    }
    false
}

/// 判定这些字节里是否带“这是实况/动态照片”的声明（大小写不敏感）。
fn has_motion_keyword(haystack: &[u8]) -> bool {
    const KEYWORDS: &[&[u8]] = &[
        b"motionphoto",
        b"motion_photo",
        b"microvideo",
        b"livephoto",
        b"live photo",
        b"live_photo",
        b"videooffset",
        b"video_offset",
        b"videostart",
        b"video_start",
        b"container:directory",
        b"oppo:live",
        b"vivo:live",
        b"hwcamera:live",
    ];
    KEYWORDS.iter().any(|kw| find_ci(haystack, kw).is_some())
}

fn find_ci(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|w| w.eq_ignore_ascii_case(needle))
}

/// 把 JPEG 的段结构走一遍，拿到 EOI、结构化动态声明与需要丢弃的元数据段。
///
/// 只有结构明确的段才会进入 `drop_ranges`（XMP / MPF / 扩展 XMP）；COM、IPTC、普通 APP 段
/// 即使包含 `live photo` / `microvideo` 等词也原样保留。未知私有段带动态关键词只记
/// `has_unconfirmed_dynamic`（转换回退），绝不整段删除。
fn parse_jpeg(bytes: &[u8]) -> Option<JpegMeta> {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return None;
    }
    let mut meta = JpegMeta::default();
    let mut pos = 2usize;
    let mut saw_sos = false;
    let mut metadata_segments = 0usize;
    let mut metadata_bytes = 0usize;
    loop {
        if pos >= bytes.len() {
            return None;
        }
        // 段与段之间必须从 FF 开始（熵编码数据已在 SOS 分支里跳过）。
        if bytes[pos] != 0xFF {
            return None;
        }
        let mut m = pos;
        while m < bytes.len() && bytes[m] == 0xFF {
            m += 1;
        }
        if m >= bytes.len() {
            return None;
        }
        let marker = bytes[m];
        let marker_start = pos;
        if marker == 0xD9 {
            if !saw_sos {
                return None;
            }
            meta.end = m + 1;
            // 只有唯一一段 MPF、该段完整确认是双项 JPEG+MP4、且没有别的未确认 MPF 才算确认；
            // 多 MPF（即使都指向同一处）或任一无法确认 → 自动转换回退。
            meta.mpf_confirmed =
                meta.mpf_segments == 1 && meta.mpf_unconfirmed == 0 && meta.mpf_video_at.is_some();
            return Some(meta);
        }
        // 可独立出现的标记：RSTn / TEM。
        if (0xD0..=0xD7).contains(&marker) || marker == 0x01 {
            pos = m + 1;
            continue;
        }
        if marker == 0xD8 {
            return None;
        }
        let len_pos = m + 1;
        if len_pos + 2 > bytes.len() {
            return None;
        }
        let seg_len = u16::from_be_bytes([bytes[len_pos], bytes[len_pos + 1]]) as usize;
        if seg_len < 2 {
            return None;
        }
        let payload_start = len_pos + 2;
        let payload_end = len_pos + seg_len;
        if payload_end > bytes.len() {
            return None;
        }
        if marker == 0xDA {
            saw_sos = true;
            // 跳过熵编码数据直到下一个真正的标记（FF00 是字节填充，FFD0..FFD7 是重启标记）。
            let mut i = payload_end;
            loop {
                while i < bytes.len() && bytes[i] != 0xFF {
                    i += 1;
                }
                if i >= bytes.len() {
                    return None;
                }
                let ff_start = i;
                let mut j = i;
                while j < bytes.len() && bytes[j] == 0xFF {
                    j += 1;
                }
                if j >= bytes.len() {
                    return None;
                }
                let code = bytes[j];
                if code == 0x00 || (0xD0..=0xD7).contains(&code) {
                    i = j + 1;
                    continue;
                }
                pos = ff_start;
                break;
            }
            continue;
        }

        let is_app = (0xE0..=0xEF).contains(&marker);
        if is_app || marker == 0xFE {
            metadata_segments = metadata_segments.checked_add(1)?;
            metadata_bytes = metadata_bytes.checked_add(payload_end - payload_start)?;
            if metadata_segments > MAX_METADATA_SEGMENTS || metadata_bytes > MAX_METADATA_BYTES {
                return None;
            }
        }
        let payload = &bytes[payload_start..payload_end];
        if marker == 0xE1 {
            if payload.starts_with(XMP_HEADER) {
                let text = &payload[XMP_HEADER.len()..];
                if meta.xmp_packets.len() >= MAX_XMP_PACKETS {
                    return None;
                }
                match crate::live_convert::scan_xmp_packet(text) {
                    Ok(scan) => {
                        meta.xmp_micro |= scan.micro;
                        meta.xmp_motion |= scan.motion;
                        meta.has_gainmap |= scan.gainmap;
                        if let Some(off) = scan.offset_from_end {
                            meta.offset_from_end.get_or_insert(off);
                        }
                    }
                    Err(_) => {
                        // 解析不了的 XMP：仅作为保守信号（转换会在重写 XMP 时失败回退）。
                        if has_motion_keyword(text) {
                            meta.has_unconfirmed_dynamic = true;
                        }
                        meta.has_gainmap |= has_gainmap_marker(text);
                    }
                }
                meta.xmp_packets.push(text.to_vec());
                meta.xmp_ranges.push((marker_start, payload_end));
            } else if payload.starts_with(b"Exif\0\0") {
                // EXIF 永远原样保留，不参与动态段丢弃。
                if has_gainmap_marker(payload) {
                    meta.has_gainmap = true;
                }
            } else if payload.starts_with(XMP_EXTENDED_HEADER) {
                // 扩展 XMP 与主包有 GUID 关联，合并/拆块容易把两边的关联写坏：转换与静态提取
                // 都显式回退/报错，绝不只删掉带关键词的那一块造成缺块文件。
                meta.has_extended_xmp = true;
                meta.has_gainmap |= has_gainmap_marker(payload);
            } else {
                // 未知 APP1：普通元数据，不因关键词删除；带动态词时保守标记转换回退。
                meta.has_gainmap |= has_gainmap_marker(payload);
                if has_motion_keyword(payload) {
                    meta.has_unconfirmed_dynamic = true;
                }
            }
        } else if marker == 0xE2 && payload.starts_with(b"MPF\0") {
            meta.has_mpf = true;
            meta.mpf_segments += 1;
            match parse_mpf(bytes, payload_start, payload_end) {
                Some(video_at) => match meta.mpf_video_at {
                    Some(prev) if prev != video_at => {
                        // 多段 MPF 指向不同视频位置：结构无法确认，不保留任何“已确认”结论。
                        meta.mpf_unconfirmed += 1;
                        meta.mpf_video_at = None;
                    }
                    Some(_) => {}
                    None => meta.mpf_video_at = Some(video_at),
                },
                None => meta.mpf_unconfirmed += 1,
            }
            // 实况照片提取静态图时 MPF 索引已经没有意义（第二张被去掉了），一起丢掉。
            meta.drop_ranges.push((marker_start, payload_end));
        } else if marker == 0xE0
            || marker == 0xEE
            || marker == 0xED
            || marker == 0xFE
            || (marker == 0xE2 && payload.starts_with(b"ICC_PROFILE\0"))
        {
            // JFIF / Adobe / Photoshop-IPTC / ICC / COM：已知普通元数据，永远原样保留。
            if has_gainmap_marker(payload) {
                meta.has_gainmap = true;
            }
        } else if is_app {
            // 未知私有 APPn 段：不能确认结构就不删；带动态词时自动转换回退。
            if has_gainmap_marker(payload) {
                meta.has_gainmap = true;
            }
            if has_motion_keyword(payload) {
                meta.has_unconfirmed_dynamic = true;
            }
        }
        pos = payload_end;
    }
}

/// 解析 APP2 里的 MPF（Multi-Picture Format）TIFF 索引：只有明确确认「恰好两张图、第二张是
/// 结构完整的 MP4」才返回第二张的绝对偏移。所有 TIFF 读取都限定在 APP2 payload 切片内，
/// 所有偏移运算都用 checked 运算（输入来自不可信文件）。
fn parse_mpf(bytes: &[u8], payload_start: usize, payload_end: usize) -> Option<usize> {
    let payload = bytes.get(payload_start..payload_end)?;
    if !payload.starts_with(b"MPF\0") {
        return None;
    }
    const TIFF_OFF: usize = 4;
    let tiff = payload.get(TIFF_OFF..)?;
    if tiff.len() < 8 {
        return None;
    }
    let le = match &tiff[..2] {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let tiff_abs = payload_start.checked_add(TIFF_OFF)?;
    let u16_at = |p: usize| -> Option<u16> {
        let end = p.checked_add(2)?;
        let s = tiff.get(p..end)?;
        Some(if le {
            u16::from_le_bytes([s[0], s[1]])
        } else {
            u16::from_be_bytes([s[0], s[1]])
        })
    };
    let u32_at = |p: usize| -> Option<u32> {
        let end = p.checked_add(4)?;
        let s = tiff.get(p..end)?;
        Some(if le {
            u32::from_le_bytes([s[0], s[1], s[2], s[3]])
        } else {
            u32::from_be_bytes([s[0], s[1], s[2], s[3]])
        })
    };
    if u16_at(2)? != 42 {
        return None;
    }
    let ifd = u32_at(4)? as usize;
    let count = u16_at(ifd)? as usize;
    // IFD 不可能有离谱的项数（每项 12 字节，切片本身也得装得下）。
    if count == 0 || count > 256 {
        return None;
    }
    let mut num_images: Option<usize> = None;
    let mut mp_entry: Option<(usize, usize)> = None;
    for i in 0..count {
        let e = ifd
            .checked_add(2)?
            .checked_add(i.checked_mul(12)?)?;
        if e.checked_add(12)? > tiff.len() {
            return None;
        }
        let tag = u16_at(e)?;
        let n = u32_at(e.checked_add(4)?)? as usize;
        match tag {
            0xB001 => num_images = Some(u32_at(e.checked_add(8)?)? as usize),
            0xB002 => {
                // MPEntry：总字节数 <= 4 时直接内联在值字段；否则值字段是相对 TIFF 头的偏移。
                if n <= 4 {
                    mp_entry = Some((e.checked_add(8)?, n));
                } else {
                    let off = u32_at(e.checked_add(8)?)? as usize;
                    mp_entry = Some((off, n));
                }
            }
            _ => {}
        }
    }
    if num_images? != 2 {
        return None;
    }
    let (entries_off, nbytes) = mp_entry?;
    // 恰好两张图 = 两条 16 字节 MPEntry；多于/少于 32 字节说明结构不是明确双项，保守回退。
    if nbytes != 32 {
        return None;
    }
    let entries_end = entries_off.checked_add(32)?;
    if entries_end > tiff.len() {
        return None;
    }
    // 第二张（索引 1）的 MPEntry：attribute(4) + size(4) + offset(4) + 依赖(4)。
    let e1 = entries_off.checked_add(16)?;
    let size1 = u32_at(e1.checked_add(4)?)? as usize;
    let off1 = u32_at(e1.checked_add(8)?)? as usize;
    if size1 == 0 {
        return None;
    }
    // MPF 规范是相对 TIFF 头；个别厂商相对 `MPF\0` 或文件首，几种基准都试一遍。
    for cand in [
        tiff_abs.checked_add(off1),
        payload_start.checked_add(off1),
        Some(off1),
    ]
    .into_iter()
    .flatten()
    {
        if cand >= bytes.len() {
            continue;
        }
        if let Some(end) = mp4_end_at(bytes, cand, Mp4Mode::Probe) {
            // 声明的大小必须覆盖真实 MP4 段且不越过文件末尾。
            match cand.checked_add(size1) {
                Some(declared_end) if declared_end <= bytes.len() && declared_end >= end => {
                    return Some(cand);
                }
                _ => continue,
            }
        }
    }
    None
}

/// 追加视频解析校验强度。
///
/// - `Probe`：播放/预览/静态提取用。要求顶层盒子完整闭合、有 `ftyp` + `moov` + 非空 `mdat`，
///   但 `moov` 内部结构可以宽容（有些老设备写得不规范，浏览器/播放器仍可能播）。
/// - `Strict`：自动转换（接收端保存改写容器）与转换自检用。额外要求 `moov` 内部完整可解析
///   （`mvhd` + 视频轨 `trak/mdia/hdlr=vide`，或分片 MP4 的 `mvex`+`moof`）、没有 `size=0`
///   与厂商尾组合的歧义、也没有无法识别的未知尾部。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mp4Mode {
    Probe,
    Strict,
}

/// MP4 顶层盒子类型白名单：只有明确认识的容器才计入 MP4 长度；未知「可打印类型 + 合法
/// 大小」的字节按厂商尾部看待，不会吞进 `video_len`。
fn known_mp4_box(typ: &[u8]) -> bool {
    matches!(
        typ,
        b"ftyp"
            | b"styp"
            | b"sidx"
            | b"ssix"
            | b"prft"
            | b"moov"
            | b"mdat"
            | b"free"
            | b"skip"
            | b"wide"
            | b"moof"
            | b"mfra"
            | b"meta"
            | b"udta"
            | b"uuid"
            | b"pdin"
            | b"emsg"
    )
}

/// 追加视频是否以一个像模像样的 MP4 顶层盒子开头。
fn is_mp4_start(data: &[u8]) -> bool {
    if data.len() < 8 {
        return false;
    }
    let size = u32::from_be_bytes([data[0], data[1], data[2], data[3]]) as u64;
    let typ = &data[4..8];
    if !known_mp4_box(typ) {
        return false;
    }
    size == 0 || size == 1 || (size >= 8 && size <= data.len() as u64)
}

/// 已知厂商尾部：华为 EMUI / HarmonyOS 4.x 与荣耀 MagicOS 在 MP4 后补的 60 字节尾
/// （前 40 字节是帧/时间标签，最后 20 字节以 `LIVE_<liveSize>` 开头）。
fn is_huawei_live_tail(tail: &[u8]) -> bool {
    tail.len() == 60 && tail[40..].starts_with(b"LIVE_")
}

/// 三星 One UI SEF 尾（`SEFH`/`SEFT` 头 + `MotionPhoto_Data` 标记）。
fn is_samsung_sef_tail(tail: &[u8]) -> bool {
    if tail.is_empty() || tail.len() > 4096 {
        return false;
    }
    if !(tail.starts_with(b"SEFH") || tail.starts_with(b"SEFT")) {
        return false;
    }
    tail.windows(b"MotionPhoto_Data".len())
        .any(|w| w == b"MotionPhoto_Data")
}

/// 文件末尾可明确识别的厂商尾部起点（华为/荣耀 60B `LIVE_` 尾、三星 SEF 尾）。
/// 返回相对 `data` 的起点；没有就 `None`。解析盒子前先按这个边界截断，避免 `size=0`
/// 的最后一个 `mdat` 把尾部吞进视频长度。
fn known_tail_start(data: &[u8]) -> Option<usize> {
    if data.len() >= 60 && is_huawei_live_tail(&data[data.len() - 60..]) {
        return Some(data.len() - 60);
    }
    let lo = data.len().saturating_sub(4096);
    for t in lo..data.len() {
        if (data[t..].starts_with(b"SEFH") || data[t..].starts_with(b"SEFT"))
            && is_samsung_sef_tail(&data[t..])
        {
            return Some(t);
        }
    }
    None
}

/// 顶层 MP4 盒子序列之后剩余字节是否可作为尾部（只在 Probe 宽容模式下使用）。
fn accept_tail(tail: &[u8]) -> bool {
    if is_huawei_live_tail(tail) || is_samsung_sef_tail(tail) {
        return true;
    }
    if tail.len() >= 8 && known_mp4_box(&tail[4..8]) {
        return false;
    }
    true
}

fn mp4_probe_complete(saw_ftyp: bool, saw_moov: bool, saw_mdat_nonempty: bool) -> bool {
    saw_ftyp && saw_moov && saw_mdat_nonempty
}

/// 读取一个盒子头（size 0 = 到容器末尾；size 1 = 64 位 largesize）。`limit` 是容器边界。
fn mp4_box_header(
    data: &[u8],
    pos: usize,
    limit: usize,
) -> Option<(usize, usize, [u8; 4])> {
    let remaining = limit.checked_sub(pos)?;
    if remaining < 8 {
        return None;
    }
    let size32 = u32::from_be_bytes([
        data[pos],
        data[pos + 1],
        data[pos + 2],
        data[pos + 3],
    ]);
    let mut typ = [0u8; 4];
    typ.copy_from_slice(&data[pos + 4..pos + 8]);
    let (header, size) = if size32 == 1 {
        if remaining < 16 {
            return None;
        }
        let s = u64::from_be_bytes([
            data[pos + 8],
            data[pos + 9],
            data[pos + 10],
            data[pos + 11],
            data[pos + 12],
            data[pos + 13],
            data[pos + 14],
            data[pos + 15],
        ]);
        (16usize, s)
    } else if size32 == 0 {
        (8usize, remaining as u64)
    } else {
        (8usize, size32 as u64)
    };
    if size < header as u64 {
        return None;
    }
    let size = usize::try_from(size).ok()?;
    if size > remaining {
        return None;
    }
    Some((header, size, typ))
}

/// 解析严格 `moov` 内部的盒子；返回内部结构摘要（解析不完整 → `None`）。
fn check_moov_children(data: &[u8], mut visit: impl FnMut(&[u8; 4], &[u8])) -> Option<()> {
    let mut pos = 0usize;
    while pos < data.len() {
        let (header, size, typ) = mp4_box_header(data, pos, data.len())?;
        let body_end = pos.checked_add(size)?;
        let body = data.get(pos.checked_add(header)?..body_end)?;
        visit(&typ, body);
        pos = body_end;
    }
    Some(())
}

#[derive(Debug, Default, Clone, Copy)]
struct StblCheck {
    has_stsd: bool,
    sample_count: u64,
}

/// `stsd` 基本结构：版本/标志(4) + entry_count(4) + 至少一个自洽的样本描述项。
fn check_stsd(body: &[u8]) -> bool {
    if body.len() < 8 {
        return false;
    }
    let entries = u32::from_be_bytes([body[4], body[5], body[6], body[7]]) as usize;
    if entries == 0 {
        return false;
    }
    let mut pos = 8usize;
    for _ in 0..entries {
        let Some(rem) = body.len().checked_sub(pos) else {
            return false;
        };
        if rem < 8 {
            return false;
        }
        let size = u32::from_be_bytes([body[pos], body[pos + 1], body[pos + 2], body[pos + 3]])
            as usize;
        if size < 8 || size > rem {
            return false;
        }
        pos += size;
    }
    true
}

/// `stsz` 样本数；`sample_size == 0` 时要求逐样本大小表完整落在盒内。
fn check_stsz(body: &[u8]) -> Option<u64> {
    if body.len() < 12 {
        return None;
    }
    let sample_size = u32::from_be_bytes([body[4], body[5], body[6], body[7]]) as u64;
    let count = u32::from_be_bytes([body[8], body[9], body[10], body[11]]) as u64;
    if sample_size == 0 {
        let entries = usize::try_from(count).ok()?.checked_mul(4)?;
        let need = 12usize.checked_add(entries)?;
        if body.len() < need {
            return None;
        }
    }
    Some(count)
}

/// `stz2` 样本数（4/8/16 位字段压缩表）。
fn check_stz2(body: &[u8]) -> Option<u64> {
    if body.len() < 12 {
        return None;
    }
    let field_size = body[7];
    if !matches!(field_size, 4 | 8 | 16) {
        return None;
    }
    let count = u32::from_be_bytes([body[8], body[9], body[10], body[11]]) as u64;
    let bits = count.checked_mul(field_size as u64)?;
    let bytes = bits.checked_add(7)? / 8;
    let need = 12usize.checked_add(usize::try_from(bytes).ok()?)?;
    if body.len() < need {
        return None;
    }
    Some(count)
}

fn check_stbl(body: &[u8]) -> Option<StblCheck> {
    let mut out = StblCheck::default();
    let mut bad = false;
    check_moov_children(body, |typ, child| match typ {
        b"stsd" => {
            if check_stsd(child) {
                out.has_stsd = true;
            } else {
                bad = true;
            }
        }
        b"stsz" => match check_stsz(child) {
            Some(n) => out.sample_count = out.sample_count.saturating_add(n),
            None => bad = true,
        },
        b"stz2" => match check_stz2(child) {
            Some(n) => out.sample_count = out.sample_count.saturating_add(n),
            None => bad = true,
        },
        _ => {}
    })?;
    if bad {
        None
    } else {
        Some(out)
    }
}

fn check_minf(body: &[u8]) -> Result<Option<StblCheck>, ()> {
    let mut stbl: Option<StblCheck> = None;
    let mut bad = false;
    let ok = check_moov_children(body, |typ, child| {
        if typ == b"stbl" {
            match check_stbl(child) {
                Some(v) => {
                    if stbl.is_none() {
                        stbl = Some(v);
                    }
                }
                None => bad = true,
            }
        }
    })
    .is_some();
    if !ok || bad {
        Err(())
    } else {
        Ok(stbl)
    }
}

#[derive(Debug, Default, Clone, Copy)]
struct TrackCheck {
    /// `tkhd.track_ID`（严格校验要求非零，用于与 `trex`/`tfhd` 关联）。
    track_id: Option<u32>,
    is_video: bool,
    has_stsd: bool,
    sample_count: u64,
}

/// `tkhd` 的 `track_ID`：full box 版本 0 偏移 12、版本 1 偏移 20。
fn parse_tkhd_track_id(body: &[u8]) -> Option<u32> {
    let version = *body.first()?;
    let offset = match version {
        0 => 12usize,
        1 => 20usize,
        _ => return None,
    };
    let end = offset.checked_add(4)?;
    let raw = body.get(offset..end)?;
    let id = u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]);
    (id != 0).then_some(id)
}

/// `trex` 的 `track_ID`（full box：version/flags 4 + track_ID 4 + 默认样本字段）。
fn parse_trex_track_id(body: &[u8]) -> Option<u32> {
    if body.len() < 24 {
        return None;
    }
    let id = u32::from_be_bytes([body[4], body[5], body[6], body[7]]);
    (id != 0).then_some(id)
}

/// `check_moov_children` 的提前终止版：预算超限等确定性拒绝不必继续扫描剩余盒子。
fn visit_moov_children(
    data: &[u8],
    mut visit: impl FnMut(&[u8; 4], &[u8]) -> std::ops::ControlFlow<()>,
) -> Option<()> {
    let mut pos = 0usize;
    while pos < data.len() {
        let (header, size, typ) = mp4_box_header(data, pos, data.len())?;
        let body_end = pos.checked_add(size)?;
        let body = data.get(pos.checked_add(header)?..body_end)?;
        if visit(&typ, body).is_break() {
            break;
        }
        pos = body_end;
    }
    Some(())
}

/// `tfhd` 的 `track_ID`（full box：version/flags 4 + track_ID 4）。
fn parse_tfhd_track_id(body: &[u8]) -> Option<u32> {
    if body.len() < 8 {
        return None;
    }
    let id = u32::from_be_bytes([body[4], body[5], body[6], body[7]]);
    (id != 0).then_some(id)
}

fn check_mdia(body: &[u8]) -> Option<TrackCheck> {
    let mut handler: Option<[u8; 4]> = None;
    let mut stbl: Option<StblCheck> = None;
    let mut saw_minf = false;
    let mut bad = false;
    check_moov_children(body, |typ, child| match typ {
        b"hdlr" => {
            if child.len() >= 12 {
                handler = Some([child[8], child[9], child[10], child[11]]);
            } else {
                bad = true;
            }
        }
        b"minf" => {
            saw_minf = true;
            match check_minf(child) {
                Ok(v) => {
                    if stbl.is_none() {
                        stbl = v;
                    }
                }
                Err(()) => bad = true,
            }
        }
        _ => {}
    })?;
    if bad {
        return None;
    }
    let is_video = handler == Some(*b"vide");
    // 视频轨必须带 minf/stbl 基本样本表（stsd 是否非空由 check_moov 再判）。
    if is_video && (!saw_minf || stbl.is_none()) {
        return None;
    }
    Some(TrackCheck {
        track_id: None,
        is_video,
        has_stsd: stbl.is_some_and(|s| s.has_stsd),
        sample_count: stbl.map_or(0, |s| s.sample_count),
    })
}

fn check_trak(body: &[u8]) -> Option<TrackCheck> {
    let mut out = TrackCheck::default();
    let mut saw_tkhd = false;
    let mut saw_mdia = false;
    let mut bad = false;
    check_moov_children(body, |typ, child| match typ {
        b"tkhd" => {
            if saw_tkhd {
                bad = true;
            } else {
                saw_tkhd = true;
                match parse_tkhd_track_id(child) {
                    Some(id) => out.track_id = Some(id),
                    None => bad = true,
                }
            }
        }
        b"mdia" => {
            saw_mdia = true;
            match check_mdia(child) {
                Some(m) => {
                    if m.is_video {
                        out.is_video = true;
                        out.has_stsd = m.has_stsd;
                        out.sample_count = m.sample_count;
                    }
                }
                None => bad = true,
            }
        }
        _ => {}
    })?;
    if bad || !saw_tkhd || !saw_mdia {
        return None;
    }
    Some(out)
}

#[derive(Debug, Default, Clone)]
struct MoovCheck {
    has_mvhd: bool,
    /// 存在视频轨 `trak/mdia/hdlr=vide` 且带非空 `stsd`。
    has_video_trak: bool,
    /// 视频轨的常规样本表（`stsz`/`stz2`）声明至少一个样本。
    has_video_samples: bool,
    /// 存在合法 `mvex`（含 `trex`）。
    has_mvex: bool,
    /// 所有轨的 `tkhd.track_ID`（无重复）。用 `HashSet` 保持关联查询 O(1)。
    track_ids: HashSet<u32>,
    /// 视频轨的 `tkhd.track_ID`。
    video_track_ids: HashSet<u32>,
    /// `mvex/trex` 声明的轨 ID（无重复）。
    trex_track_ids: HashSet<u32>,
}

fn check_moov(body: &[u8]) -> Option<MoovCheck> {
    use std::ops::ControlFlow;

    let mut check = MoovCheck::default();
    let mut invalid = false;
    let mut trak_count = 0usize;
    // 整个 `moov` 累计的 `trex` 预算：多个 `mvex` 不能各自重置额度绕过上限。
    let mut trex_count = 0usize;
    visit_moov_children(body, |typ, child| {
        if invalid {
            return ControlFlow::Break(());
        }
        match typ {
            b"mvhd" => {
                if child.len() < 16 {
                    invalid = true;
                } else {
                    check.has_mvhd = true;
                }
            }
            b"mvex" => {
                let mut trex_ids: HashSet<u32> = HashSet::new();
                let mut bad = false;
                let ok = visit_moov_children(child, |t, c| {
                    if t != b"trex" {
                        return ControlFlow::Continue(());
                    }
                    trex_count += 1;
                    if trex_count > MAX_MP4_TREX_ENTRIES {
                        bad = true;
                        return ControlFlow::Break(());
                    }
                    match parse_trex_track_id(c) {
                        Some(id) if trex_ids.insert(id) => ControlFlow::Continue(()),
                        _ => {
                            bad = true;
                            ControlFlow::Break(())
                        }
                    }
                })
                .is_some();
                if ok
                    && !bad
                    && !trex_ids.is_empty()
                    && trex_ids.iter().all(|id| !check.trex_track_ids.contains(id))
                {
                    check.has_mvex = true;
                    check.trex_track_ids.extend(trex_ids);
                } else {
                    invalid = true;
                }
            }
            b"trak" => {
                trak_count += 1;
                if trak_count > MAX_MP4_TRACKS {
                    invalid = true;
                } else {
                    match check_trak(child) {
                        Some(t) => {
                            let Some(track_id) = t.track_id else {
                                invalid = true;
                                return ControlFlow::Break(());
                            };
                            if !check.track_ids.insert(track_id) {
                                invalid = true;
                                return ControlFlow::Break(());
                            }
                            if t.is_video {
                                if t.has_stsd {
                                    check.has_video_trak = true;
                                    check.video_track_ids.insert(track_id);
                                    if t.sample_count > 0 {
                                        check.has_video_samples = true;
                                    }
                                } else {
                                    invalid = true;
                                }
                            }
                        }
                        None => invalid = true,
                    }
                }
            }
            _ => {}
        }
        if invalid {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    })?;
    if invalid {
        return None;
    }
    Some(check)
}

/// `trun` 基本结构：sample_count > 0，且按 flags 计算的最短字节数不超过盒体。
/// 返回有效样本数。
fn check_trun(body: &[u8]) -> Option<u64> {
    if body.len() < 8 {
        return None;
    }
    let flags = u32::from_be_bytes([body[0], body[1], body[2], body[3]]);
    let count_u32 = u32::from_be_bytes([body[4], body[5], body[6], body[7]]);
    // 单个 trun 声明的样本数也要有预算：flags 没有逐样本字段时，16 字节盒体就能声明 40 亿个样本。
    if count_u32 == 0 || count_u32 > MAX_MP4_SAMPLES_PER_TRUN {
        return None;
    }
    let count = count_u32 as usize;
    let mut header = 8usize;
    if flags & 0x000001 != 0 {
        header += 4; // data-offset
    }
    if flags & 0x000004 != 0 {
        header += 4; // first-sample-flags
    }
    let mut per = 0usize;
    for bit in [0x000100u32, 0x000200, 0x000400, 0x000800] {
        if flags & bit != 0 {
            per += 4;
        }
    }
    let need = count.checked_mul(per).and_then(|n| n.checked_add(header))?;
    if body.len() < need {
        return None;
    }
    Some(count as u64)
}

#[derive(Debug, Clone, Copy)]
struct TrafCheck {
    track_id: u32,
    sample_count: u64,
}

fn check_traf(body: &[u8]) -> Option<TrafCheck> {
    let mut track_id: Option<u32> = None;
    let mut sample_count = 0u64;
    let mut has_trun = false;
    let mut trun_count = 0usize;
    let mut bad = false;
    let ok = check_moov_children(body, |typ, child| match typ {
        b"tfhd" => match parse_tfhd_track_id(child) {
            Some(id) => {
                if track_id.is_some() && track_id != Some(id) {
                    bad = true;
                } else {
                    track_id = Some(id);
                }
            }
            None => bad = true,
        },
        b"trun" => {
            trun_count += 1;
            if trun_count > MAX_MP4_TRUN_PER_TRAF {
                bad = true;
                return;
            }
            match check_trun(child) {
                Some(n) => match sample_count.checked_add(n) {
                    Some(total) if total <= MAX_MP4_SAMPLES_PER_TRAF => {
                        has_trun = true;
                        sample_count = total;
                    }
                    _ => bad = true,
                },
                None => bad = true,
            }
        }
        _ => {}
    })
    .is_some();
    if !ok || bad || !has_trun || sample_count == 0 {
        return None;
    }
    Some(TrafCheck {
        track_id: track_id?,
        sample_count,
    })
}

fn check_moof(body: &[u8]) -> Option<Vec<TrafCheck>> {
    let mut trafs: Vec<TrafCheck> = Vec::new();
    let mut traf_count = 0usize;
    let mut bad = false;
    let validated = check_moov_children(body, |typ, child| {
        if typ == b"traf" {
            traf_count += 1;
            if traf_count > MAX_MP4_TRAF_PER_MOOF {
                bad = true;
                return;
            }
            match check_traf(child) {
                Some(t) => trafs.push(t),
                None => bad = true,
            }
        }
    })
    .is_some();
    if !validated || bad || trafs.is_empty() {
        return None;
    }
    Some(trafs)
}

/// 解析 `data` 开头的连续顶层 MP4 盒子，返回真实 MP4 段的字节长度（不含尾部）。
///
/// 所有已经认识的顶层盒子都必须完整闭合、不得截断；`Probe` 允许未知尾部，`Strict` 还要
/// 求 `moov` 内部可完整解析、有非空 `mdat`、常规 MP4 有视频轨与样本表、分片 MP4 同样有
/// 视频轨且带合法 `mvex` + `moof/traf/tfhd+trun`，并且没有 `size=0` / 未知尾部的边界歧义。
fn mp4_len(data: &[u8], mode: Mp4Mode) -> Option<usize> {
    if data.len() < 16 {
        return None;
    }
    let tail_start = known_tail_start(data);
    let limit = tail_start.unwrap_or(data.len());
    if limit < 16 {
        return None;
    }
    let mut pos = 0usize;
    let mut boxes = 0usize;
    let mut saw_ftyp = false;
    let mut saw_moov = false;
    let mut saw_mdat_nonempty = false;
    let mut fragment_trafs: Vec<TrafCheck> = Vec::new();
    let mut total_trafs = 0usize;
    let mut moov_check: Option<MoovCheck> = None;
    while pos < limit {
        if limit - pos < 8 {
            // 连盒子头都放不下的残渣：不是可接受尾部（已知尾部已剥离）→ 截断/损坏。
            return None;
        }
        let size32 = u32::from_be_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]);
        let typ = [data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]];
        if !known_mp4_box(&typ) {
            // 未知类型（包括「可打印类型 + 合法大小」的字节）：不计入 MP4 长度。
            if mode == Mp4Mode::Strict {
                return None;
            }
            if mp4_probe_complete(saw_ftyp, saw_moov, saw_mdat_nonempty)
                && accept_tail(&data[pos..])
            {
                break;
            }
            return None;
        }
        let (header, size) = if size32 == 1 {
            if limit - pos < 16 {
                return None;
            }
            let s = u64::from_be_bytes([
                data[pos + 8],
                data[pos + 9],
                data[pos + 10],
                data[pos + 11],
                data[pos + 12],
                data[pos + 13],
                data[pos + 14],
                data[pos + 15],
            ]);
            (16usize, s)
        } else if size32 == 0 {
            if mode == Mp4Mode::Strict {
                // 无显式长度的顶层盒子（尤其末尾 mdat）无法独立确认边界：未知尾部会被吞进
                // mdat；严格转换一律保守回退，探测保持宽容。
                return None;
            }
            (8usize, (limit - pos) as u64)
        } else {
            (8usize, size32 as u64)
        };
        if size < header as u64 || size > (limit - pos) as u64 {
            // 已知顶层盒子声明越界 / 尺寸非法 = 截断/损坏，禁止用尾部掩盖。
            return None;
        }
        if boxes == 0 && !matches!(&typ, b"ftyp" | b"moov" | b"wide" | b"free" | b"skip") {
            return None;
        }
        let size_usize = usize::try_from(size).ok()?;
        let body_start = pos.checked_add(header)?;
        let body_end = pos.checked_add(size_usize)?;
        let body = data.get(body_start..body_end)?;
        if &typ == b"ftyp" {
            // 品牌从实际 header 之后读取：扩展长度 ftyp（header 16）也从 +16 开始。
            if body.len() < 8 {
                return None;
            }
            let brand = &body[..4];
            if !brand.iter().all(|&b| (0x20..=0x7E).contains(&b)) {
                return None;
            }
            // 静图容器（HEIC/AVIF，含序列/多帧品牌与兼容品牌声明）的 ftyp 不能当成追加视频。
            if ftyp_has_brand(body, is_heif_brand) {
                return None;
            }
            saw_ftyp = true;
        } else if &typ == b"moov" {
            saw_moov = true;
            if mode == Mp4Mode::Strict {
                match check_moov(body) {
                    Some(check) => moov_check = Some(check),
                    None => return None,
                }
            }
        } else if &typ == b"mdat" {
            if !body.is_empty() {
                saw_mdat_nonempty = true;
            }
        } else if &typ == b"moof" {
            if mode == Mp4Mode::Strict {
                match check_moof(body) {
                    Some(mut trafs) => {
                        total_trafs = total_trafs.saturating_add(trafs.len());
                        if total_trafs > MAX_MP4_TRAF_TOTAL {
                            return None;
                        }
                        fragment_trafs.append(&mut trafs);
                    }
                    None => return None,
                }
            }
        }
        boxes += 1;
        pos = body_end;
    }
    if !mp4_probe_complete(saw_ftyp, saw_moov, saw_mdat_nonempty) {
        return None;
    }
    if mode == Mp4Mode::Strict {
        let check = moov_check?;
        // 常规 MP4：mvhd + 视频轨（hdlr=vide + 非空 stsd）+ 常规样本表有样本；
        // 分片 MP4：同样必须有视频轨，且每个 `traf` 的 `tfhd.track_ID` 必须能关联到
        // `moov` 的轨与 `mvex/trex`，至少一个含有效样本（sample_count > 0）的 `traf`
        // 明确属于视频轨；初始化/样本表/关联缺失一律回退。
        if !check.has_mvhd || !check.has_video_trak {
            return None;
        }
        let moov_ok = if check.has_mvex {
            if !check
                .trex_track_ids
                .iter()
                .all(|id| check.track_ids.contains(id))
            {
                return None;
            }
            let mut video_samples = false;
            for traf in &fragment_trafs {
                if !check.track_ids.contains(&traf.track_id)
                    || !check.trex_track_ids.contains(&traf.track_id)
                {
                    return None;
                }
                if traf.sample_count > 0 && check.video_track_ids.contains(&traf.track_id) {
                    video_samples = true;
                }
            }
            video_samples
        } else {
            if !fragment_trafs.is_empty() {
                // 有 `moof` 却没有 `mvex` 初始化：样本无法关联到视频轨。
                return None;
            }
            check.has_video_samples
        };
        if !moov_ok || pos != limit {
            return None;
        }
    }
    Some(pos)
}

fn box_type_known(typ: &[u8]) -> bool {
    known_mp4_box(typ)
}

/// 在 `[lo, hi)` 里找第一个结构完整的 MP4 起点；返回 `(起点, 真实结束偏移)`。
fn find_video_in(bytes: &[u8], lo: usize, hi: usize, mode: Mp4Mode) -> Option<(usize, usize)> {
    let hi = hi.min(bytes.len());
    let mut p = lo;
    while p + 8 <= hi {
        if box_type_known(&bytes[p + 4..p + 8]) {
            if let Some(end) = mp4_end_at(bytes, p, mode) {
                return Some((p, end));
            }
        }
        p += 1;
    }
    None
}

/// `bytes[pos..]` 是否是一段结构完整的 MP4？是 → 返回追加视频的结束偏移（不含厂商尾部）。
fn mp4_end_at(bytes: &[u8], pos: usize, mode: Mp4Mode) -> Option<usize> {
    let data = bytes.get(pos..)?;
    if !is_mp4_start(data) {
        return None;
    }
    mp4_len(data, mode).map(|len| pos + len)
}

/// 在 JPEG EOI 之后定位追加视频：返回 `(video_offset, video_end)`（end 不含厂商尾部）。
fn locate_video(
    bytes: &[u8],
    end: usize,
    explicit: Option<usize>,
    mode: Mp4Mode,
) -> Option<(usize, usize)> {
    if bytes.len() <= end {
        return None;
    }
    // 华为/荣耀的 `LIVE_<size>` 尾部直接给出视频段长度；部分机型（实测 Pura/Mate 系列）
    // 还会在 JPEG EOI 与 MP4 之间插入一段元数据/对齐填充（不是全 0，可能超过 1 KiB），
    // 单靠“EOI 后 256 字节内找 ftyp”会漏检。尾部长度与实际 MP4 结构互相校验后才采用。
    if let Some((video_offset, video_end)) = huawei_tail_video(bytes, end, mode) {
        return Some((video_offset, video_end));
    }
    if let Some(c) = explicit {
        if c >= end {
            if let Some(video_end) = mp4_end_at(bytes, c, mode) {
                return Some((c, video_end));
            }
        }
        // 偏移偶有几十字节误差（厂商把 padding/索引/尾部算进去了）：在附近找盒子起点。
        let lo = c.saturating_sub(64).max(end);
        let hi = c.saturating_add(64).min(bytes.len());
        if let Some(found) = find_video_in(bytes, lo, hi, mode) {
            return Some(found);
        }
    }
    // 跳过 EOI 后面的 0 填充（有些设备会补对齐）。
    let mut p = end;
    while p < bytes.len() && bytes[p] == 0 && p - end < 64 {
        p += 1;
    }
    if let Some(video_end) = mp4_end_at(bytes, p, mode) {
        return Some((p, video_end));
    }
    // 尾部可能还有别的填充 / 厂商头：在 EOI 后 256 字节内找第一个盒子起点。
    let hi = (end + 256).min(bytes.len());
    if let Some(found) = find_video_in(bytes, end, hi, mode) {
        return Some(found);
    }
    // 厂商元数据段可能更长：只在有界窗口里找真正的 `ftyp` 盒子起点（不逐个位置做完整
    // MP4 解析，避免畸形输入把解析拖成高开销）。
    let hi = (end + 32 * 1024).min(bytes.len());
    find_ftyp_video_in(bytes, end, hi, mode)
}

/// 有界窗口内找 `ftyp` 开头的完整 MP4（EOI 后可能夹着厂商私有元数据/对齐填充）。
fn find_ftyp_video_in(bytes: &[u8], lo: usize, hi: usize, mode: Mp4Mode) -> Option<(usize, usize)> {
    let hi = hi.min(bytes.len());
    if hi < lo.saturating_add(8) {
        return None;
    }
    let mut p = lo;
    while p + 8 <= hi {
        if &bytes[p + 4..p + 8] == b"ftyp" {
            if let Some(video_end) = mp4_end_at(bytes, p, mode) {
                return Some((p, video_end));
            }
        }
        p += 1;
    }
    None
}

/// 华为/荣耀 `LIVE_<size>` 尾部：最后 20 字节以 `LIVE_` 开头（后面补空格），给出 MP4 段长度。
///
/// 不同机型的 MP4 之后追加的私有尾长度不一样：实测 Pura/Mate 样张是 40 字节尾（前 20 字节
/// 帧/时间元数据 + 后 20 字节 `LIVE_<size>`，`mdat` 的盒子长度到前 20 字节为止），也有实现
/// 在 MP4 后补 60 字节。这里按「尾部候选长度 × 长度字段两种解释」逐一用完整 MP4 结构校验，
/// 只有盒子恰好完整闭合的候选才被采用，不依赖尾部长度写死。
fn huawei_tail_video(bytes: &[u8], end: usize, mode: Mp4Mode) -> Option<(usize, usize)> {
    if bytes.len() < 20 {
        return None;
    }
    let field = &bytes[bytes.len() - 20..];
    let digits = field.strip_prefix(b"LIVE_")?;
    let digits = digits
        .iter()
        .take_while(|b| b.is_ascii_digit())
        .copied()
        .collect::<Vec<u8>>();
    if digits.is_empty() || digits.len() > 18 {
        return None;
    }
    let n = std::str::from_utf8(&digits).ok()?.parse::<u64>().ok()?;
    let mut lengths = Vec::with_capacity(2);
    lengths.push(n);
    if let Some(v) = n.checked_sub(20) {
        if v > 0 && v != n {
            lengths.push(v);
        }
    }
    for tail_len in [40usize, 60, 20] {
        let Some(data_end) = bytes.len().checked_sub(tail_len) else {
            continue;
        };
        if data_end <= end {
            continue;
        }
        for &len in &lengths {
            let Ok(len) = usize::try_from(len) else {
                continue;
            };
            if len == 0 {
                continue;
            }
            let Some(candidate) = data_end.checked_sub(len) else {
                continue;
            };
            if candidate < end {
                continue;
            }
            let slice = &bytes[candidate..data_end];
            if mp4_len(slice, mode) == Some(slice.len()) {
                return Some((candidate, data_end));
            }
        }
    }
    None
}

fn analyze_with(bytes: &[u8], mode: Mp4Mode) -> Option<(JpegMeta, LiveInfo)> {
    let meta = parse_jpeg(bytes)?;
    let static_len = meta.end;
    if bytes.len() <= static_len {
        return None;
    }
    let mpf_offset = if meta.mpf_confirmed {
        meta.mpf_video_at
    } else {
        None
    };
    let (video_offset, video_end) = match (mode, mpf_offset) {
        // 严格模式：确认过的 MPF 必须**精确**指向真实视频起点，不做 ±64 容差或改信 XMP；
        // 否则严格视频偏移会与 MPF 不一致，自动转换必须回退。
        (Mp4Mode::Strict, Some(mpf)) => {
            if mpf < static_len {
                return None;
            }
            let end = mp4_end_at(bytes, mpf, Mp4Mode::Strict)?;
            (mpf, end)
        }
        _ => {
            let mut explicit = meta.offset_from_end.and_then(|off| {
                if off > 0 && off <= bytes.len() {
                    bytes.len().checked_sub(off)
                } else {
                    None
                }
            });
            // MPF 明确指到 MP4（且经过完整校验）时优先信它（OPPO 变体）。
            if let Some(mpf) = meta.mpf_video_at {
                if meta.mpf_confirmed
                    && mpf >= static_len
                    && mp4_end_at(bytes, mpf, mode).is_some()
                {
                    explicit = Some(mpf);
                }
            }
            locate_video(bytes, static_len, explicit, mode)?
        }
    };
    let kind = if meta.xmp_motion {
        LiveKind::MotionV2
    } else if meta.xmp_micro || meta.offset_from_end.is_some() {
        LiveKind::MotionV1
    } else if meta.mpf_confirmed && meta.mpf_video_at == Some(video_offset) {
        LiveKind::Mpf
    } else {
        LiveKind::AppendedMp4
    };
    let info = LiveInfo {
        kind,
        static_len,
        video_offset,
        video_len: video_end.saturating_sub(video_offset),
    };
    Some((meta, info))
}

fn analyze(bytes: &[u8]) -> Option<(JpegMeta, LiveInfo)> {
    analyze_with(bytes, Mp4Mode::Probe)
}

/// 从整份字节里识别实况照片（播放/预览探测，宽容模式）；不是 / 拿不准 → `None`。
pub fn inspect(bytes: &[u8]) -> Option<LiveInfo> {
    analyze(bytes).map(|(_, info)| info)
}

/// 严格校验的识别：自动转换与转换自检用（完整 `moov` + 非空媒体数据 + 无尾部歧义 +
/// 唯一确认的双项 MPF 偏移一致；含未确认/多段 MPF 的输入严格拒绝）。
pub(crate) fn inspect_strict(bytes: &[u8]) -> Option<LiveInfo> {
    let (meta, info) = analyze_with(bytes, Mp4Mode::Strict)?;
    if meta.has_mpf && !meta.mpf_confirmed {
        return None;
    }
    if meta.mpf_confirmed && meta.mpf_video_at != Some(info.video_offset) {
        return None;
    }
    Some(info)
}

pub fn is_live_bytes(bytes: &[u8]) -> bool {
    inspect(bytes).is_some()
}

/// 取出实况照片追加的 MP4 段（只含真实 MP4 盒子，不含厂商尾部）。不是实况 / 解析失败 → `None`。
pub fn extract_video_bytes(bytes: &[u8]) -> Option<&[u8]> {
    let (_meta, info) = analyze(bytes)?;
    let end = info.video_offset.checked_add(info.video_len)?;
    bytes.get(info.video_offset..end)
}

// ── vivo 双文件实况（JPG + 同目录同 stem MP4 + 私有尾 livephoto ID 配对）──────────────

/// vivo 私有配对尾（JPEG EOI 之后 / MP4 真实结束之后的 `cameralbum!` 块 + JSON livephoto ID）
/// 的扫描上限：实测约 435 字节，16 KiB 留足固件差异空间，同时不扫描超大未知尾部。
const MAX_VIVO_TRAILER_BYTES: usize = 16 * 1024;
/// 配对 JPEG 的大小上限（与 `live_prepare_static` 的源上限一致）。
const MAX_VIVO_JPEG_BYTES: u64 = MAX_PREPARE_STATIC_BYTES;
/// 配对 MP4 的大小上限：应用内播放追加视频段的上限（`MAX_VIDEO_BYTES`），超过也无法播放。
const MAX_VIVO_MP4_BYTES: u64 = MAX_VIDEO_BYTES;
/// 合成后整份文件的总大小上限：JPEG 与 MP4 各自 ≤64 MiB 时相加可能超限，而下游静态发送
/// (`MAX_PREPARE_STATIC_BYTES`)、缩略图/预览源读取 (`MAX_THUMB_SOURCE_BYTES`) 与相册转换
/// (`live_convert::MAX_CONVERT_BYTES`) 的上限都是 64 MiB；超限不合成，保持原 `unknown`。
const MAX_VIVO_COMBINED_BYTES: u64 = MAX_PREPARE_STATIC_BYTES;
const _: () = assert!(MAX_VIVO_COMBINED_BYTES <= MAX_THUMB_SOURCE_BYTES);
const _: () = assert!(MAX_VIVO_COMBINED_BYTES <= crate::live_convert::MAX_CONVERT_BYTES as u64);

/// `live_materialize_paired` 的结果：已合成并落盘的标准单文件实况（JPEG + MP4）暂存路径与大小。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LivePaired {
    pub path: String,
    pub size: u64,
}

/// 从 vivo 私有尾里取 JSON 字段 `"com.android.camera.livephoto":"<id>"` 的 ID。
fn parse_vivo_livephoto_id(tail: &[u8]) -> Option<String> {
    const KEY: &[u8] = b"\"com.android.camera.livephoto\"";
    let at = find_ci(tail, KEY)?;
    let skip_ws = |mut p: usize| -> usize {
        while p < tail.len() && tail[p].is_ascii_whitespace() {
            p += 1;
        }
        p
    };
    let mut i = skip_ws(at.checked_add(KEY.len())?);
    if tail.get(i) != Some(&b':') {
        return None;
    }
    i = skip_ws(i + 1);
    if tail.get(i) != Some(&b'"') {
        return None;
    }
    let start = i + 1;
    let mut end = start;
    while end < tail.len() && tail[end] != b'"' {
        let b = tail[end];
        if !(b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
            return None;
        }
        end += 1;
    }
    if end >= tail.len() || end == start || end - start > 128 {
        return None;
    }
    std::str::from_utf8(&tail[start..end]).ok().map(str::to_string)
}

fn vivo_tail_is_bounded(tail: &[u8]) -> bool {
    !tail.is_empty() && tail.len() <= MAX_VIVO_TRAILER_BYTES
}

/// vivo 配对 JPEG 的尾：`cameralbum!` 配对块 + `live_photo` 声明 + JSON livephoto ID。
fn vivo_jpeg_tail_id(tail: &[u8]) -> Option<String> {
    if !vivo_tail_is_bounded(tail) || find_ci(tail, b"cameralbum!").is_none() {
        return None;
    }
    if find_ci(tail, b"live_photo").is_none() {
        return None;
    }
    parse_vivo_livephoto_id(tail)
}

/// vivo 原始 ID 字节匹配（无 JSON 时）：要求 ID 足够长（≥16；实测 28 字符）且出现位置前后
/// 不是 `[A-Za-z0-9_-]`，避免短 ID / 更长 ID 子串误配。Kotlin 侧 `UriStaging.vivoRawIdMatches`
/// 使用同一规则。
fn vivo_raw_id_matches(tail: &[u8], id: &str) -> bool {
    if id.len() < 16 {
        return false;
    }
    let is_token = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'-';
    let needle = id.as_bytes();
    let mut from = 0usize;
    while from + needle.len() <= tail.len() {
        let Some(pos) = find_ci(&tail[from..], needle) else {
            return false;
        };
        let start = from + pos;
        let before_ok = start == 0 || !is_token(tail[start - 1]);
        let after = start + needle.len();
        let after_ok = after == tail.len() || !is_token(tail[after]);
        if before_ok && after_ok {
            return true;
        }
        from = start + 1;
    }
    false
}

/// vivo 配对 MP4 的尾：必须带 `cameralbum!`；有 JSON ID 时要求相等，只有原始 ID 字节时按
/// 精确 token 边界校验（见 `vivo_raw_id_matches`）。
fn vivo_mp4_tail_matches(tail: &[u8], id: &str) -> bool {
    if !vivo_tail_is_bounded(tail) || find_ci(tail, b"cameralbum!").is_none() {
        return false;
    }
    match parse_vivo_livephoto_id(tail) {
        Some(other) => other == id,
        None => vivo_raw_id_matches(tail, id),
    }
}

/// vivo 双文件 JPEG：完整解析到 EOI，EOI 后只有 vivo 私有配对尾 → 返回 `(EOI 结束偏移, ID)`。
/// 普通 JPEG（无尾）、EOI 后追加 MP4（单文件实况）、其他厂商尾/垃圾尾一律 `None`。
fn vivo_jpeg_parts(bytes: &[u8]) -> Option<(usize, String)> {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return None;
    }
    let meta = parse_jpeg(bytes)?;
    if meta.end >= bytes.len() {
        return None;
    }
    let id = vivo_jpeg_tail_id(&bytes[meta.end..])?;
    Some((meta.end, id))
}

/// vivo 双文件 MP4：顺序走完顶层 MP4 盒子，后续字节必须是带同款 ID 的 vivo 私有尾；
/// `[..end]` 必须通过严格 MP4 校验（`ftyp` + 视频轨 `moov` + 非空 `mdat`，无未知尾/无 `size=0`）。
fn vivo_mp4_parts(bytes: &[u8], expected_id: &str) -> Option<usize> {
    let mut pos = 0usize;
    while pos + 8 <= bytes.len() {
        let size32 = u32::from_be_bytes([
            bytes[pos],
            bytes[pos + 1],
            bytes[pos + 2],
            bytes[pos + 3],
        ]);
        let typ = &bytes[pos + 4..pos + 8];
        if !known_mp4_box(typ) {
            break;
        }
        let (header, size) = if size32 == 1 {
            if pos + 16 > bytes.len() {
                return None;
            }
            let s = u64::from_be_bytes([
                bytes[pos + 8],
                bytes[pos + 9],
                bytes[pos + 10],
                bytes[pos + 11],
                bytes[pos + 12],
                bytes[pos + 13],
                bytes[pos + 14],
                bytes[pos + 15],
            ]);
            (16usize, s)
        } else if size32 == 0 {
            // size=0 的盒子边界到文件末尾，无法与私有尾区分；严格校验也拒绝。
            return None;
        } else {
            (8usize, size32 as u64)
        };
        if size < header as u64 {
            return None;
        }
        let size_usize = usize::try_from(size).ok()?;
        let end = pos.checked_add(size_usize)?;
        if end > bytes.len() {
            return None;
        }
        // 部分固件（如 vivo S18）把 `cameralbum!` 配对尾整个包进一个延伸到文件末尾的顶层
        // `uuid` 盒里（size + "uuid" + 16B usertype `vivoMediaExtInfo` + payload），它不是
        // MP4 本体而是带盒头的私有尾：只有「恰好到 EOF 且 tail-match」才剥掉，中间盒子不动。
        if end == bytes.len() && vivo_mp4_tail_matches(&bytes[pos..], expected_id) {
            break;
        }
        pos = end;
    }
    if pos == 0 || pos >= bytes.len() {
        return None;
    }
    if !vivo_mp4_tail_matches(&bytes[pos..], expected_id) {
        return None;
    }
    if mp4_len(&bytes[..pos], Mp4Mode::Strict) != Some(pos) {
        return None;
    }
    Some(pos)
}

/// 只读普通文件（拒绝符号链接/目录/空文件/超限）；一次打开句柄取元数据与内容。
fn read_bounded_regular(path: &Path, max: u64) -> Option<Vec<u8>> {
    let lmeta = std::fs::symlink_metadata(path).ok()?;
    if !lmeta.file_type().is_file() || lmeta.len() == 0 || lmeta.len() > max {
        return None;
    }
    let file = std::fs::File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > max {
        return None;
    }
    let mut out = Vec::with_capacity(usize::try_from(meta.len()).ok()?);
    file.take(max.saturating_add(1))
        .read_to_end(&mut out)
        .ok()?;
    if out.is_empty() || out.len() as u64 > max {
        return None;
    }
    Some(out)
}

/// 同目录、同 stem、扩展名 `.mp4`（大小写不敏感）的普通文件（跳过目录/符号链接）。
fn vivo_sibling_video(jpg_path: &Path) -> Option<PathBuf> {
    let stem = jpg_path.file_stem()?;
    let parent = jpg_path.parent()?;
    let mut ci_match: Option<PathBuf> = None;
    for entry in std::fs::read_dir(parent).ok()?.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if !ft.is_file() {
            continue;
        }
        let path = entry.path();
        let Some(ext) = path.extension() else {
            continue;
        };
        if !ext.eq_ignore_ascii_case("mp4") {
            continue;
        }
        let Some(estem) = path.file_stem() else {
            continue;
        };
        if estem == stem {
            return Some(path);
        }
        if ci_match.is_none() && estem.eq_ignore_ascii_case(stem) {
            ci_match = Some(path);
        }
    }
    ci_match
}

fn fnv1a64(parts: &[&[u8]]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for part in parts {
        for &b in *part {
            h ^= b as u64;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        h ^= 0xff;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// 合成文件名的原图 stem 部分：只留 ASCII 安全字符（防路径穿越），限长 48；空则用 `live`。
fn vivo_cache_stem(jpg_path: &Path) -> String {
    let raw = jpg_path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let safe: String = raw
        .chars()
        .take(48)
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let safe = safe.trim_matches(|c: char| c == '.' || c == '_' || c == '-');
    if safe.is_empty() {
        "live".to_string()
    } else {
        safe.to_string()
    }
}

fn mtime_nanos(meta: &std::fs::Metadata) -> u128 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

/// 配对合成本体（可指定输出目录，测试用）：`JPEG[..=EOI] + MP4[..真实结束]`，剥掉两边 vivo
/// 私有尾，写进暂存目录（按源路径 + 大小/mtime 稳定命名，重复选择复用同一份）。
fn materialize_vivo_pair_to(jpg_path: &Path, out_dir: &Path) -> Option<LivePaired> {
    let jpg_lmeta = match std::fs::symlink_metadata(jpg_path) {
        Ok(meta) => meta,
        Err(_) => return None,
    };
    if !jpg_lmeta.file_type().is_file() || jpg_lmeta.len() == 0 || jpg_lmeta.len() > MAX_VIVO_JPEG_BYTES
    {
        return None;
    }
    // 兄弟 MP4 的存在与大小预检提前到整读之前：两边各自接近 64 MiB 时不要同时读进内存。
    // 私有尾各 ≤16 KiB，粗估时留出余量；精确上限在剥掉两边尾之后校验。
    let mp4_path = vivo_sibling_video(jpg_path)?;
    let mp4_meta = match std::fs::symlink_metadata(&mp4_path) {
        Ok(meta)
            if meta.file_type().is_file()
                && meta.len() > 0
                && meta.len() <= MAX_VIVO_MP4_BYTES =>
        {
            meta
        }
        _ => return None,
    };
    let raw_cap = MAX_VIVO_COMBINED_BYTES.saturating_add(2 * MAX_VIVO_TRAILER_BYTES as u64);
    if jpg_lmeta.len().saturating_add(mp4_meta.len()) > raw_cap {
        return None;
    }
    let jpg = read_bounded_regular(jpg_path, MAX_VIVO_JPEG_BYTES)?;
    // 现有单文件实况（Motion Photo / MPF / 追加 MP4 / 华为三星尾）走原管线，不在这里处理。
    if inspect(&jpg).is_some() {
        return None;
    }
    let (jpg_end, id) = vivo_jpeg_parts(&jpg)?;
    if u64::try_from(jpg_end)
        .ok()?
        .saturating_add(mp4_meta.len())
        > MAX_VIVO_COMBINED_BYTES.saturating_add(MAX_VIVO_TRAILER_BYTES as u64)
    {
        return None;
    }
    let mp4 = read_bounded_regular(&mp4_path, MAX_VIVO_MP4_BYTES)?;
    let mp4_end = vivo_mp4_parts(&mp4, &id)?;
    let total_len = u64::try_from(jpg_end)
        .ok()
        .and_then(|j| u64::try_from(mp4_end).ok().and_then(|m| j.checked_add(m)))?;
    if total_len > MAX_VIVO_COMBINED_BYTES {
        return None;
    }
    let capacity = usize::try_from(total_len).ok()?;
    let mut combined = Vec::with_capacity(capacity);
    combined.extend_from_slice(&jpg[..jpg_end]);
    combined.extend_from_slice(&mp4[..mp4_end]);
    let info = inspect(&combined)?;
    if info.static_len != jpg_end || info.video_offset != jpg_end || info.video_len != mp4_end {
        return None;
    }

    let path_bytes = jpg_path.to_string_lossy();
    let jpg_len_s = jpg.len().to_string();
    let mp4_len_s = mp4.len().to_string();
    let jpg_mtime_s = mtime_nanos(&jpg_lmeta).to_string();
    let mp4_mtime_s = mtime_nanos(&mp4_meta).to_string();
    let hash = fnv1a64(&[
        path_bytes.as_bytes(),
        jpg_len_s.as_bytes(),
        mp4_len_s.as_bytes(),
        jpg_mtime_s.as_bytes(),
        mp4_mtime_s.as_bytes(),
    ]);
    let name = format!("{}-live-{hash:016x}.jpg", vivo_cache_stem(jpg_path));
    let target = out_dir.join(name);
    let total = combined.len() as u64;
    let mut existed_wrong_size = false;
    if let Ok(meta) = std::fs::metadata(&target) {
        if meta.is_file() && meta.len() == total {
            return Some(LivePaired {
                path: target.to_string_lossy().into_owned(),
                size: total,
            });
        }
        existed_wrong_size = true;
    }
    if std::fs::create_dir_all(out_dir).is_err() {
        return None;
    }
    static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp_name = match target.file_name() {
        Some(n) => n.to_string_lossy().into_owned(),
        None => return None,
    };
    let tmp = out_dir.join(format!(
        ".{tmp_name}-{}-{seq}.tmp",
        std::process::id(),
    ));
    if std::fs::write(&tmp, &combined).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return None;
    }
    let mut renamed = std::fs::rename(&tmp, &target).is_ok();
    if !renamed {
        // Windows 上 rename 不覆盖已存在文件；目标存在但大小不符（旧半成品）时替换掉。
        if existed_wrong_size && std::fs::remove_file(&target).is_ok() {
            renamed = std::fs::rename(&tmp, &target).is_ok();
        }
    }
    if !renamed {
        let _ = std::fs::remove_file(&tmp);
        // 并发写入：目标已由另一调用写完整（同源同内容）即视为复用。
        match std::fs::metadata(&target) {
            Ok(meta) if meta.is_file() && meta.len() == total => {}
            Ok(_) | Err(_) => return None,
        }
    }
    Some(LivePaired {
        path: target.to_string_lossy().into_owned(),
        size: total,
    })
}

/// vivo 双文件实况（JPG + 同目录同 stem `.mp4`）→ 合成标准单文件 JPEG+MP4 暂存副本。
///
/// 只有 JPG 的 EOI 后带 vivo 私有配对尾（`cameralbum!` + `live_photo` JSON ID）、同目录存在
/// 同 stem `.mp4`、MP4 通过严格校验且尾部 `cameralbum!`/livephoto ID 与 JPG 一致时才成功；
/// 其余（普通图片/单文件实况/缺 mp4/ID 不一致/损坏/合成后总大小超过 64 MiB/符号链接/
/// 写盘失败）一律 `None`。
/// 合成文件剥掉两边的 vivo 私有尾（`JPEG[..=EOI] + MP4[..真实结束]`），落在
/// `paste::paste_dir()` 暂存目录，文件名按源路径 + 大小/mtime 稳定哈希（重复选择复用同一份），
/// 随既有 7 天龄限清理与离线队列/聊天记录引用保护回收。
pub fn materialize_vivo_pair(jpg_path: &Path) -> Option<LivePaired> {
    materialize_vivo_pair_to(jpg_path, &crate::paste::paste_dir())
}

/// 按替换表重写 `bytes[..end]`：删掉若干段、或把某段换成新字节，得到 SOI..EOI 的 JPEG。
fn rewrite_jpeg(
    bytes: &[u8],
    end: usize,
    mut edits: Vec<(usize, usize, Option<Vec<u8>>)>,
) -> Option<Vec<u8>> {
    edits.sort_unstable_by_key(|(start, _, _)| *start);
    let mut out = Vec::with_capacity(end);
    let mut cur = 0usize;
    for (raw_start, raw_stop, replacement) in edits {
        let start = raw_start.min(end);
        let stop = raw_stop.min(end);
        if stop <= start || start < cur {
            continue;
        }
        out.extend_from_slice(&bytes[cur..start]);
        if let Some(rep) = replacement {
            out.extend_from_slice(&rep);
        }
        cur = stop;
    }
    if cur < end {
        out.extend_from_slice(&bytes[cur..end]);
    }
    if out.len() < 4 || out[0] != 0xFF || out[1] != 0xD8 {
        return None;
    }
    Some(out)
}

/// 按 `ranges` 去掉 `bytes[..end]` 里的若干段，得到一份从 SOI 到 EOI 的 JPEG。
fn build_static(bytes: &[u8], end: usize, ranges: &mut Vec<(usize, usize)>) -> Option<Vec<u8>> {
    let edits = ranges
        .iter()
        .map(|&(s, e)| (s, e, None))
        .collect::<Vec<_>>();
    rewrite_jpeg(bytes, end, edits)
}

/// 提取静态主图（去掉追加视频与动态元数据段，保留 EXIF；混合 XMP 结构化过滤保留其它字段）。
///
/// 显式失败契约：不是可识别的实况、扩展 XMP 无法安全处理、XMP 解析/过滤/重写失败都返回
/// `Err`（调用方绝不回退原 Live 文件路径），不再用 `None` 混淆具体原因。
pub fn extract_static_bytes(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let (meta, _info) = analyze(bytes).ok_or_else(|| "不是可识别的实况照片或文件已损坏".to_string())?;
    extract_static_with_meta(bytes, meta)
}

fn extract_static_with_meta(bytes: &[u8], meta: JpegMeta) -> Result<Vec<u8>, String> {
    if meta.has_extended_xmp {
        // 没有完整重组/安全过滤扩展 XMP 的能力：不能只删带关键词的块而留下缺块文件。
        return Err("源主图带扩展 XMP，无法安全提取静态主图".to_string());
    }
    let end = meta.end;
    let mut edits: Vec<(usize, usize, Option<Vec<u8>>)> = meta
        .drop_ranges
        .iter()
        .map(|&(start, stop)| (start, stop, None))
        .collect();
    for (&(start, stop), packet) in meta.xmp_ranges.iter().zip(meta.xmp_packets.iter()) {
        // 扫描阶段的反转义/结构错误不能忽略：解析不了就显式失败（不把原 XMP 原样留下）。
        let scan = crate::live_convert::scan_xmp_packet(packet)
            .map_err(|e| format!("动态 XMP 解析失败，无法安全提取静态主图：{e}"))?;
        if !scan.dynamic {
            // 没有结构化动态字段：原样保留 XMP 段（普通文本里出现 live photo/microvideo 不算）。
            continue;
        }
        match crate::live_convert::filter_xmp_for_static(packet)? {
            Some(xml) => {
                let seg = crate::live_convert::xmp_segment(&xml)?;
                edits.push((start, stop, Some(seg)));
            }
            None => edits.push((start, stop, None)),
        }
    }
    rewrite_jpeg(bytes, end, edits).ok_or_else(|| "静态主图重写失败".to_string())
}

/// 本地预览用静态主图：普通情况与 [`extract_static_bytes`] 一致（结构化过滤动态 XMP）；
/// 扩展 XMP 无法安全重写时回退为**只读**的 SOI..EOI 主图字节（不改写/不拆分扩展 XMP）。
///
/// 只用于本地显示预览；发送链路仍走 [`extract_static_bytes`]（扩展 XMP 显式 `Err`）。
fn preview_still_bytes(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let (meta, _info) = analyze(bytes).ok_or_else(|| "不是可识别的实况照片或文件已损坏".to_string())?;
    if !meta.has_extended_xmp {
        return extract_static_with_meta(bytes, meta);
    }
    let end = meta.end;
    let main = bytes
        .get(..end)
        .ok_or_else(|| "静态主图重写失败".to_string())?;
    if main.len() < 4 || main[0] != 0xFF || main[1] != 0xD8 || !main.ends_with(&[0xFF, 0xD9]) {
        return Err("静态主图重写失败".to_string());
    }
    Ok(main.to_vec())
}

/// 接收端「保存到相册」转换实况容器需要的源材料（一次解析拿齐，不重复走 JPEG/MP4）。
pub(crate) struct ConversionParts<'a> {
    /// 主图 JPEG：去掉所有 XMP APP1、动态元数据段与 MPF，保留 EXIF/ICC/像素。
    pub jpeg_without_xmp: Vec<u8>,
    /// 追加的真实 MP4 段（不含华为 60B `LIVE_`、三星 SEF 等厂商尾部；直接借用源字节，不复制）。
    pub video: &'a [u8],
    /// 源 JPEG 里每个 XMP APP1 包的 XML 文本（去掉 header）。
    pub xmp_packets: Vec<Vec<u8>>,
    /// 源主图是否带 MPF（实况 MPF 变体可转换，其它多图/GainMap 回退）。
    pub has_mpf: bool,
    /// MPF 是否经完整校验确认是「双项 JPEG + MP4」实况结构。
    pub mpf_confirmed: bool,
    pub has_extended_xmp: bool,
    pub has_gainmap: bool,
    /// 未知私有 APPn 段带动态关键词：结构无法确认，转换保守回退。
    pub has_unconfirmed_dynamic: bool,
}

/// 转换用：一次解析（严格 MP4 校验）拿到主图（去 XMP/动态段/MPF）、追加 MP4、源 XMP 包
/// 与保守回退判据。不是可识别且完整的实况照片 → `None`。
pub(crate) fn conversion_parts(bytes: &[u8]) -> Option<ConversionParts<'_>> {
    let (meta, info) = analyze_with(bytes, Mp4Mode::Strict)?;
    if meta.mpf_confirmed && meta.mpf_video_at != Some(info.video_offset) {
        return None;
    }
    let video_end = info.video_offset.checked_add(info.video_len)?;
    let video = bytes.get(info.video_offset..video_end)?;
    let JpegMeta {
        end,
        mut drop_ranges,
        xmp_packets,
        xmp_ranges,
        has_mpf,
        mpf_confirmed,
        has_extended_xmp,
        has_gainmap,
        has_unconfirmed_dynamic,
        ..
    } = meta;
    drop_ranges.extend_from_slice(&xmp_ranges);
    let jpeg_without_xmp = build_static(bytes, end, &mut drop_ranges)?;
    Some(ConversionParts {
        jpeg_without_xmp,
        video,
        xmp_packets,
        has_mpf,
        mpf_confirmed,
        has_extended_xmp,
        has_gainmap,
        has_unconfirmed_dynamic,
    })
}

/// 文件头嗅探结论（只依据有限前缀，不读完整文件）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HeaderProbe {
    /// 明确不是图片（非空且没有图片魔数 / 非 OrbDrop 图片封装）。
    NotImage,
    /// 图片魔数候选或 OrbDrop 封装：需要按大小上限读完整并解析三态。
    Candidate,
    /// 读不到 / 非文件 / 空文件 / 读失败：直接收敛为 `unknown`。
    Unknown(&'static str),
}

/// 对一段文件前缀做分类（`probe_path` 与 static_only 发送前校验共用同一份魔数判据）。
pub(crate) fn classify_header(prefix: &[u8]) -> HeaderProbe {
    if prefix.is_empty() {
        return HeaderProbe::Unknown("empty");
    }
    if crate::envelope::is_enveloped(prefix) || is_image_magic(prefix) {
        HeaderProbe::Candidate
    } else {
        HeaderProbe::NotImage
    }
}

/// 与 [`probe_bytes`] 相同的图片魔数判据（只看有限前缀）。
fn is_image_magic(prefix: &[u8]) -> bool {
    prefix.starts_with(&[0xFF, 0xD8])
        || prefix.starts_with(b"\x89PNG\r\n\x1a\n")
        || prefix.starts_with(b"GIF87a")
        || prefix.starts_with(b"GIF89a")
        || (prefix.len() >= 12 && &prefix[..4] == b"RIFF" && &prefix[8..12] == b"WEBP")
        || is_heif_ftyp(prefix)
        || prefix.starts_with(b"BM")
        || prefix.starts_with(b"II*\0")
        || prefix.starts_with(b"MM\0*")
}

/// 只读有限文件头，判断是否值得完整解析。明确非图片的文件不读完整、不受 `MAX_PROBE_BYTES`
/// 限制；符号链接/目录/缺失按与完整探测一致的 `unknown` 语义返回。
pub(crate) fn sniff_header_path(path: &Path) -> HeaderProbe {
    let meta = match std::fs::metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return HeaderProbe::Unknown("not_found");
        }
        Err(_) => return HeaderProbe::Unknown("read_failed"),
    };
    if !meta.is_file() {
        return HeaderProbe::Unknown("not_file");
    }
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return HeaderProbe::Unknown("not_found");
        }
        Err(_) => return HeaderProbe::Unknown("read_failed"),
    };
    let mut prefix = Vec::with_capacity(
        usize::try_from(meta.len().min(PROBE_HEADER_BYTES as u64)).unwrap_or(PROBE_HEADER_BYTES),
    );
    if file
        .take(PROBE_HEADER_BYTES as u64)
        .read_to_end(&mut prefix)
        .is_err()
    {
        return HeaderProbe::Unknown("read_failed");
    }
    classify_header(&prefix)
}

/// 图片候选/封装的完整探测：按 `max_bytes` 上限读整份并解析三态（超限不读完整）。
fn probe_candidate_path_with_limit(path: &Path, max_bytes: u64) -> LiveProbe {
    let meta = match std::fs::metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return LiveProbe::unknown("not_found");
        }
        Err(_) => return LiveProbe::unknown("read_failed"),
    };
    if !meta.is_file() {
        return LiveProbe::unknown("not_file");
    }
    if meta.len() > max_bytes.saturating_add(crate::envelope::MAX_OVERHEAD) {
        return LiveProbe::unknown("too_large");
    }
    let raw = match std::fs::read(path) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return LiveProbe::unknown("not_found");
        }
        Err(_) => return LiveProbe::unknown("read_failed"),
    };
    let bytes = match crate::envelope::decode_if(&raw) {
        Ok(Some((_ext, bytes))) => bytes,
        Ok(None) => raw,
        Err(_) => return LiveProbe::unknown("parse_failed"),
    };
    if bytes.len() as u64 > max_bytes {
        return LiveProbe::unknown("too_large");
    }
    probe_bytes(&bytes)
}

/// 本机路径版四态探测。任何读取/解析失败都收敛成 `unknown` 而不是 panic/错误布尔。
///
/// 有界嗅探：先只读文件头（≤ [`PROBE_HEADER_BYTES`]）——明确非图片的文件直接 `not_image`，
/// 不读整份、不受 256 MiB 上限限制；只有图片魔数候选 / OrbDrop 封装才按上限读完整并解析。
pub fn probe_path(path: &Path) -> LiveProbe {
    probe_path_with_limit(path, MAX_PROBE_BYTES)
}

fn probe_path_with_limit(path: &Path, max_bytes: u64) -> LiveProbe {
    match sniff_header_path(path) {
        HeaderProbe::NotImage => LiveProbe::not_image(),
        HeaderProbe::Unknown(reason) => LiveProbe::unknown(reason),
        HeaderProbe::Candidate => probe_candidate_path_with_limit(path, max_bytes),
    }
}

/// `live_probe` 命令的批量实现：先并行前只读文件头（不占解析并发闸）；只有图片候选才在
/// `run_parse` 的并发许可内按上限读完整并解析。普通文档/大型非图片文件不会进解析闸。
pub async fn probe_paths(paths: Vec<String>) -> Result<Vec<LiveProbe>, String> {
    let sniff_paths = paths.clone();
    let prelim = tauri::async_runtime::spawn_blocking(move || {
        sniff_paths
            .iter()
            .map(|p| sniff_header_path(Path::new(p)))
            .collect::<Vec<_>>()
    })
    .await
    .map_err(|e| format!("实况探测任务失败：{e}"))?;

    let mut out: Vec<Option<LiveProbe>> = vec![None; prelim.len()];
    let mut candidates: Vec<usize> = Vec::new();
    for (i, probe) in prelim.into_iter().enumerate() {
        match probe {
            HeaderProbe::NotImage => out[i] = Some(LiveProbe::not_image()),
            HeaderProbe::Unknown(reason) => out[i] = Some(LiveProbe::unknown(reason)),
            HeaderProbe::Candidate => candidates.push(i),
        }
    }
    if !candidates.is_empty() {
        let cand_paths: Vec<String> = candidates
            .iter()
            .map(|&i| paths[i].clone())
            .collect::<Vec<_>>();
        let probed = run_parse(move || {
            cand_paths
                .iter()
                .map(|p| probe_candidate_path_with_limit(Path::new(p), MAX_PROBE_BYTES))
                .collect::<Vec<_>>()
        })
        .await?;
        for (i, probe) in candidates.into_iter().zip(probed) {
            out[i] = Some(probe);
        }
    }
    Ok(out
        .into_iter()
        .map(|p| p.unwrap_or_else(|| LiveProbe::unknown("read_failed")))
        .collect())
}

/// 字节版四态探测（纯函数；损坏/截断/任意二进制输入都不 panic）。
///
/// 只按**内容**判定：图片魔数命中后走完整/损坏校验；非空且没有图片魔数（PDF/ZIP/DOCX/文本/
/// 普通二进制等）归 `not_image`；空内容无法嗅探归 `unknown("empty")`。
pub fn probe_bytes(bytes: &[u8]) -> LiveProbe {
    if let Some(info) = inspect(bytes) {
        return LiveProbe::live(info.kind);
    }
    if bytes.is_empty() {
        return LiveProbe::unknown("empty");
    }
    if bytes.starts_with(&[0xFF, 0xD8]) {
        return match parse_jpeg(bytes) {
            // 完整解析到 EOI 且没有追加字节：确认是普通静态 JPEG。
            Some(meta) if meta.end == bytes.len() => LiveProbe::still(),
            // JPEG 本身完整但 EOI 后还有无法识别的数据（可能是损坏/未知形态的 Live）：无法确认。
            Some(_) => LiveProbe::unknown("unconfirmed_trailer"),
            None => LiveProbe::unknown("invalid_jpeg"),
        };
    }
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return if complete_png(bytes) {
            LiveProbe::still()
        } else {
            LiveProbe::unknown("invalid_image")
        };
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return if bytes.len() >= 14 && bytes.last() == Some(&0x3B) {
            LiveProbe::still()
        } else {
            LiveProbe::unknown("invalid_image")
        };
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        let riff = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
        return if riff.checked_add(8) == Some(bytes.len()) {
            LiveProbe::still()
        } else {
            LiveProbe::unknown("invalid_image")
        };
    }
    if is_heif_ftyp(bytes) {
        return if complete_iso_still_image(bytes) {
            LiveProbe::still()
        } else {
            LiveProbe::unknown("invalid_image")
        };
    }
    if bytes.starts_with(b"BM") {
        return if complete_bmp(bytes) {
            LiveProbe::still()
        } else {
            LiveProbe::unknown("invalid_image")
        };
    }
    if bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*") {
        return if complete_tiff(bytes) {
            LiveProbe::still()
        } else {
            LiveProbe::unknown("invalid_image")
        };
    }
    LiveProbe::not_image()
}

/// BMP 结构完整：声明的文件大小等于实际长度，像素偏移在 DIB 头之后且落在文件内。
fn complete_bmp(bytes: &[u8]) -> bool {
    if bytes.len() < 26 || &bytes[..2] != b"BM" {
        return false;
    }
    let declared = u32::from_le_bytes([bytes[2], bytes[3], bytes[4], bytes[5]]) as usize;
    let offset = u32::from_le_bytes([bytes[10], bytes[11], bytes[12], bytes[13]]) as usize;
    let dib = u32::from_le_bytes([bytes[14], bytes[15], bytes[16], bytes[17]]) as usize;
    if declared != bytes.len() || !matches!(dib, 12 | 16 | 40 | 52 | 56 | 64 | 108 | 124) {
        return false;
    }
    let min_offset = 14usize.saturating_add(dib);
    offset >= min_offset && offset < bytes.len()
}

/// TIFF 结构完整（最小校验）：字节序 + 42 魔数 + 首个 IFD 落在文件内且条目表完整。
fn complete_tiff(bytes: &[u8]) -> bool {
    if bytes.len() < 8 {
        return false;
    }
    let le = match &bytes[..2] {
        b"II" => true,
        b"MM" => false,
        _ => return false,
    };
    let u16_at = |p: usize| -> Option<u16> {
        let end = p.checked_add(2)?;
        let s = bytes.get(p..end)?;
        Some(if le {
            u16::from_le_bytes([s[0], s[1]])
        } else {
            u16::from_be_bytes([s[0], s[1]])
        })
    };
    let u32_at = |p: usize| -> Option<u32> {
        let end = p.checked_add(4)?;
        let s = bytes.get(p..end)?;
        Some(if le {
            u32::from_le_bytes([s[0], s[1], s[2], s[3]])
        } else {
            u32::from_be_bytes([s[0], s[1], s[2], s[3]])
        })
    };
    if u16_at(2) != Some(42) {
        return false;
    }
    let Some(ifd) = u32_at(4).map(|v| v as usize) else {
        return false;
    };
    if ifd < 8 || ifd > bytes.len().saturating_sub(2) {
        return false;
    }
    let Some(count) = u16_at(ifd).map(|v| v as usize) else {
        return false;
    };
    let Some(entries_end) = count
        .checked_mul(12)
        .and_then(|n| ifd.checked_add(2)?.checked_add(n))
        .and_then(|n| n.checked_add(4))
    else {
        return false;
    };
    entries_end <= bytes.len()
}

fn complete_png(bytes: &[u8]) -> bool {
    if bytes.len() < 8 + 4 + 4 + 4 + 12 || bytes.get(12..16) != Some(b"IHDR") {
        return false;
    }
    let end = bytes.len() - 12;
    bytes.get(end..end + 4) == Some(&[0, 0, 0, 0])
        && bytes.get(end + 4..end + 8) == Some(b"IEND")
}

/// HEIF/AVIF 图片品牌（含静图与序列/多帧品牌）：出现在 `ftyp` major 或 compatible 列表里
/// 都归图片候选（`live`/`still`/`unknown`），不能判成普通文件 `not_image`。
fn is_heif_brand(brand: &[u8]) -> bool {
    matches!(
        brand,
        b"heic" | b"heix" | b"hevc" | b"hevx" | b"mif1" | b"msf1" | b"avif" | b"avis"
    )
}

/// 图像序列/多帧品牌（ISO/IEC 23008-12）：当前无法证明是纯静态图，静态白名单拒绝。
fn is_heif_sequence_brand(brand: &[u8]) -> bool {
    matches!(brand, b"avis" | b"msf1" | b"hevc" | b"hevx")
}

/// 静态白名单允许的 HEIF/AVIF major brand。
fn is_heif_still_brand(brand: &[u8]) -> bool {
    matches!(brand, b"heic" | b"heix" | b"mif1" | b"avif")
}

/// 遍历 `ftyp` 盒体里的 major(0..4) 与 compatible_brands(8..，每 4 字节一个)，任一命中 `pred`。
fn ftyp_has_brand(body: &[u8], pred: impl Fn(&[u8]) -> bool) -> bool {
    if body.len() < 4 {
        return false;
    }
    if pred(&body[..4]) {
        return true;
    }
    let mut q = 8usize;
    while q + 4 <= body.len() {
        if pred(&body[q..q + 4]) {
            return true;
        }
        q += 4;
    }
    false
}

/// `ftyp` 盒体（已按 `mp4_box_header` 的头部规则切出 body）。
fn ftyp_body(bytes: &[u8]) -> Option<&[u8]> {
    let (header, size, typ) = mp4_box_header(bytes, 0, bytes.len())?;
    if &typ != b"ftyp" {
        return None;
    }
    bytes.get(header..size)
}

/// 开头 `ftyp` 盒的品牌判定（文件头嗅探与 `probe_bytes`/`still_image_ext` 共用）：
///
/// - 与 `mp4_box_header`/`mp4_len` 同一套头规则：`size32 == 1` 是 16 字节扩展长度头，
///   真实 major/compatible brands 从实际 header 之后读取；
/// - 带任何 HEIF/AVIF 品牌（major 或 compatible）→ 图片候选；
/// - `size32 == 0`、扩展头/声明长度不足或越出已读前缀、盒体结构异常等边界无法确定的可疑
///   `ftyp` 也按图片候选（交给完整探测收敛为 `still` 或 `unknown`，绝不能判 `not_image`
///   后原样发送）；
/// - 明确是 `isom`/`mp42` 等非 HEIF 品牌且完整可判的 `ftyp`（普通 MP4 视频）→ `false`。
fn is_heif_ftyp(bytes: &[u8]) -> bool {
    if bytes.len() < 8 || &bytes[4..8] != b"ftyp" {
        return false;
    }
    let size32 = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    let (header, declared) = match size32 {
        // 到 EOF 的 ftyp 无法独立确认盒子边界：保守按可疑 ISO 容器进候选。
        0 => return true,
        // 扩展长度头（与 mp4_box_header 一致）：16 字节；前缀不足或 largesize 非法都按可疑处理。
        1 => {
            if bytes.len() < 16 {
                return true;
            }
            let largesize = u64::from_be_bytes([
                bytes[8], bytes[9], bytes[10], bytes[11], bytes[12], bytes[13], bytes[14],
                bytes[15],
            ]);
            if largesize < 16 {
                return true;
            }
            (16usize, largesize)
        }
        size if size >= 8 => (8usize, size as u64),
        // size < 8 连盒头都不合法：可疑 ISO 容器。
        _ => return true,
    };
    // 声明长度装不下 major_brand：结构异常，进候选由完整解析拒绝。
    if declared < header as u64 + 4 {
        return true;
    }
    let Ok(declared_end) = usize::try_from(declared) else {
        return true;
    };
    let available_end = declared_end.min(bytes.len());
    let Some(body) = bytes.get(header..available_end) else {
        return true;
    };
    if body.len() < 4 {
        return true;
    }
    if ftyp_has_brand(body, is_heif_brand) {
        return true;
    }
    // 完整 ftyp 盒体还没在已读前缀里出现（前缀截断）：未读的 compatible_brands 可能还有
    // HEIF 品牌，保守进候选。
    if declared_end > bytes.len() {
        return true;
    }
    // 盒体不完整（缺 minor_version 或品牌列表非 4 字节整数倍）：结构异常，保守进候选。
    if body.len() < 8 {
        return true;
    }
    (body.len() - 8) % 4 != 0
}

/// 结构化确认一份静态 HEIC/AVIF（保守白名单，不尝试解码像素）：
///
/// - 顶层盒子只允许 `ftyp`（恰好一个且必须在首位）、`meta`（恰好一个）、非空 `mdat`
///   （恰好一个）与无媒体语义的填充盒 `free` / `skip`；盒子头与 `mp4_box_header` 同一套
///   规则（含 `size32 == 1` 的 16 字节扩展长度头与 64 位 largesize）；
/// - 出现 `mpvd`、`moov`、`moof`、多个 `meta`/`mdat`、`uuid` 或任何未列入白名单的顶层盒子
///   → 无法证明静态性，返回 `false` 由调用方归 `unknown`；
/// - `ftyp` 的 major 必须是明确静态品牌（`heic`/`heix`/`mif1`/`avif`），且 major 或
///   compatible 列表中出现序列/多帧品牌（`avis`/`msf1`/`hevc`/`hevx`）一律拒绝；
/// - 盒子必须完整闭合、恰好铺满文件。
fn complete_iso_still_image(bytes: &[u8]) -> bool {
    let mut pos = 0usize;
    let mut saw_ftyp = false;
    let mut meta_count = 0usize;
    let mut mdat_count = 0usize;
    let mut mdat_nonempty = false;
    while pos < bytes.len() {
        if bytes.len() - pos < 8 {
            return false;
        }
        // 顶层盒必须带显式长度：size=0（到 EOF）无法独立确认边界，保守归 unknown。
        let size32 = u32::from_be_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]]);
        if size32 == 0 {
            return false;
        }
        let Some((header, size, typ)) = mp4_box_header(bytes, pos, bytes.len()) else {
            return false;
        };
        let body_start = pos + header;
        let body_end = pos + size;
        if !saw_ftyp {
            if &typ != b"ftyp" || size <= header {
                return false;
            }
            let Some(body) = bytes.get(body_start..body_end) else {
                return false;
            };
            if body.len() < 8 {
                return false;
            }
            if (body.len() - 8) % 4 != 0 {
                return false;
            }
            let major = &body[..4];
            // 图像序列/多帧品牌（动画 AVIF / HEIF）不是静态图片；major 或兼容品牌里带序列
            // 品牌都保守拒绝（调用方归 unknown）。
            if ftyp_has_brand(body, is_heif_sequence_brand) {
                return false;
            }
            // major 必须是明确的静态 HEIF/AVIF 品牌（isom/mp41 等普通 MP4 不能凭
            // ftyp+meta+mdat 混进静态图片白名单）。
            if !is_heif_still_brand(major) {
                return false;
            }
            saw_ftyp = true;
        } else {
            match &typ {
                b"meta" => {
                    meta_count += 1;
                    if meta_count > 1 {
                        return false;
                    }
                }
                b"mdat" => {
                    mdat_count += 1;
                    if mdat_count > 1 {
                        return false;
                    }
                    if size > header {
                        mdat_nonempty = true;
                    }
                }
                // `free`/`skip` 只是填充，不携带媒体层语义。
                b"free" | b"skip" => {}
                // 任何其他顶层盒子（mpvd/moov/moof/mfra/uuid/未知…）都无法证明是静态图。
                _ => return false,
            }
        }
        pos = body_end;
    }
    saw_ftyp && meta_count == 1 && mdat_count == 1 && mdat_nonempty && pos == bytes.len()
}

/// 本机路径版静态提取：成功返回静态 JPEG 字节；读不了 / 不是实况 / 元数据无法安全重写 → 中文错误。
/// 与 `push_paths` 共用同一套发送源限制（链接 / 系统保留名 / 镜像目录 / 自家数据目录拒绝）。
pub fn extract_static_path(path: &Path) -> Result<Vec<u8>, String> {
    let source = crate::transfer::check_send_source_path(path)?;
    let (name, bytes) = read_source(&source)?;
    if inspect(&bytes).is_none() {
        return Err(format!("「{name}」不是可识别的实况照片或文件已损坏"));
    }
    extract_static_bytes(&bytes)
        .map_err(|e| format!("「{name}」的静态主图提取失败：{e}"))
}

/// `live_prepare_static` 的产出：已确定要发送的字节、是否来自 Live 静态提取、暂存扩展名。
#[derive(Debug)]
pub struct PreparedStaticBytes {
    pub bytes: Vec<u8>,
    pub source_live: bool,
    pub ext: &'static str,
}

enum StaticSendPlan {
    Extracted(Vec<u8>),
    CopySource,
}

/// 一次读取后按真实内容决定静态发送字节（不看扩展名、不看草稿缓存）：
/// - Live → 严格静态提取（扩展 XMP 等无法安全处理 → `Err`）；
/// - 普通静态图 → 原始字节原样（不转码）；
/// - `not_image` / `unknown` → `Err`（中文可读原因）。
fn prepare_static_plan(bytes: &[u8]) -> Result<(StaticSendPlan, &'static str), String> {
    match probe_bytes(bytes) {
        LiveProbe {
            state: LiveProbeState::Live,
            ..
        } => {
            let extracted =
                extract_static_bytes(bytes).map_err(|e| format!("静态主图提取失败：{e}"))?;
            Ok((StaticSendPlan::Extracted(extracted), "jpg"))
        }
        LiveProbe {
            state: LiveProbeState::Still,
            ..
        } => {
            let ext = still_image_ext(bytes).ok_or_else(|| "无法确认静态图片格式".to_string())?;
            Ok((StaticSendPlan::CopySource, ext))
        }
        LiveProbe {
            state: LiveProbeState::NotImage,
            ..
        } => Err("不是图片文件，不能作为图片发送".to_string()),
        LiveProbe {
            state: LiveProbeState::Unknown,
            reason,
            ..
        } => Err(format!(
            "无法确认是否为静态图片（{}），未生成发送文件",
            reason.unwrap_or("unknown")
        )),
    }
}

fn still_image_ext(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0xFF, 0xD8]) {
        Some("jpg")
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("gif")
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("webp")
    } else if bytes.starts_with(b"BM") {
        Some("bmp")
    } else if bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*") {
        Some("tiff")
    } else if is_heif_ftyp(bytes) {
        // 品牌从实际 header 之后读取（扩展长度 ftyp 的 header 是 16 字节），不能写死 +8。
        let is_avif = ftyp_body(bytes)
            .is_some_and(|body| ftyp_has_brand(body, |b| matches!(b, b"avif" | b"avis")));
        if is_avif {
            Some("avif")
        } else {
            Some("heic")
        }
    } else {
        None
    }
}

/// 读取源文件一次并解析：返回即将发送的静态文件字节（绝不返回源路径本身）。
///
/// 源文件上限 [`MAX_PREPARE_STATIC_BYTES`]（64 MiB）；读/解析失败、`unknown`、`not_image`、
/// 扩展 XMP Live 等一律 `Err`。
pub fn prepare_static_path(path: &Path) -> Result<PreparedStaticBytes, String> {
    // 暂存副本同样是可发送文件：生成前必须过与 `push_paths` 相同的发送源限制（含父目录
    // 符号链接/junction 解析后的实际路径归属校验），防止借一次暂存拷贝绕过源校验；
    // 后续读取直接打开校验返回的规范路径，避免「校验一条路径、打开另一条路径」的错位。
    let source = crate::transfer::check_send_source_path(path)?;
    let (name, bytes) =
        read_source_with_limit(&source, MAX_PREPARE_STATIC_BYTES, "生成静态发送文件")?;
    let (plan, ext) = prepare_static_plan(&bytes).map_err(|e| format!("「{name}」{e}"))?;
    let (bytes, source_live) = match plan {
        StaticSendPlan::Extracted(out) => (out, true),
        StaticSendPlan::CopySource => (bytes, false),
    };
    Ok(PreparedStaticBytes {
        bytes,
        source_live,
        ext,
    })
}

fn display_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

/// 读一份可能是实况照片的文件（自动解 `ODB1` 封装；普通文件原样读），限制整份大小。
/// 只用于实况静态主图 / 视频提取，不是通用读文件后门（解析失败一律报不是实况）。
fn read_source(path: &Path) -> Result<(String, Vec<u8>), String> {
    read_source_with_limit(path, MAX_PROBE_BYTES, "解析实况照片")
}

fn read_source_with_limit(
    path: &Path,
    max_bytes: u64,
    purpose: &str,
) -> Result<(String, Vec<u8>), String> {
    let (name, _ext, bytes) = read_source_with_ext(path, max_bytes, purpose)?;
    Ok((name, bytes))
}

/// 与 [`read_source_with_limit`] 相同，但同时返回真实图片扩展名：封装文件取封装头里的
/// `ext`，普通文件取路径扩展名（小写；没有则空串）。
fn read_source_with_ext(
    path: &Path,
    max_bytes: u64,
    purpose: &str,
) -> Result<(String, String, Vec<u8>), String> {
    let name = display_name(path);
    // 打开一次并从同一句柄取元数据与字节：校验方给的是规范路径，这里不再二次解析路径，
    // 避免元数据检查与实际读取之间的路径替换错位（内容原地修改的残余风险见兼容文档）。
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(e) => {
            // Windows 上 open 目录会直接失败：先看 metadata 给出与跨平台一致的「不是文件」。
            if std::fs::metadata(path).is_ok_and(|m| !m.is_file()) {
                return Err(format!("「{name}」不是文件"));
            }
            return Err(format!("读不到「{name}」：{e}"));
        }
    };
    let meta = file
        .metadata()
        .map_err(|e| format!("读不到「{name}」：{e}"))?;
    if !meta.is_file() {
        return Err(format!("「{name}」不是文件"));
    }
    let packed_limit = max_bytes.saturating_add(crate::envelope::MAX_OVERHEAD);
    if meta.len() > packed_limit {
        return Err(format!(
            "「{name}」（{}）太大，无法{purpose}",
            crate::paste::human_size(meta.len())
        ));
    }
    let mut raw = Vec::with_capacity(usize::try_from(meta.len()).unwrap_or(0));
    file.take(packed_limit.saturating_add(1))
        .read_to_end(&mut raw)
        .map_err(|e| format!("读不到「{name}」：{e}"))?;
    if raw.len() as u64 > packed_limit {
        return Err(format!(
            "「{name}」（{}）太大，无法{purpose}",
            crate::paste::human_size(raw.len() as u64)
        ));
    }
    let (ext, bytes) = match crate::envelope::decode_if(&raw) {
        Ok(Some((ext, bytes))) => (ext, bytes),
        Ok(None) => {
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            (ext, raw)
        }
        Err(e) => return Err(format!("「{name}」内容损坏：{e}")),
    };
    if bytes.len() as u64 > max_bytes {
        return Err(format!(
            "「{name}」（{}）太大，无法{purpose}",
            crate::paste::human_size(bytes.len() as u64)
        ));
    }
    Ok((name, ext, bytes))
}

fn cache_key(path: &Path, meta: &std::fs::Metadata) -> CacheKey {
    let mtime_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    CacheKey {
        path: path.to_path_buf(),
        len: meta.len(),
        mtime_ns,
    }
}

/// 按 path + mtime + size 命中缓存；未命中才调用 `build` 计算并写入小容量 LRU。
fn cached_url(
    cache: &Mutex<UrlCache>,
    path: &Path,
    build: impl FnOnce(&str, &Path) -> Result<String, String>,
) -> Result<String, String> {
    let name = display_name(path);
    let meta = std::fs::metadata(path).map_err(|e| format!("读不到「{name}」：{e}"))?;
    if !meta.is_file() {
        return Err(format!("「{name}」不是文件"));
    }
    let key = cache_key(path, &meta);
    if let Ok(mut guard) = cache.lock() {
        if let Some(hit) = guard.get(&key) {
            return Ok(hit);
        }
    }
    let value = build(&name, path)?;
    if let Ok(mut guard) = cache.lock() {
        guard.insert(key, value.clone());
    }
    Ok(value)
}

/// 实况大文件解析/转换的并发闸：移动端更保守（1 个），桌面 2 个，避免多张 Live 图同时读盘 +
/// base64 / 自动转换把内存顶爆。命令层统一经 [`run_parse`]；接收端保存转换（`mobile.rs`）
/// 在进入自己的 `spawn_blocking` 前也经 [`acquire_parse_permit`] 拿同一份许可。
static PARSE_SEM: LazyLock<Arc<tokio::sync::Semaphore>> = LazyLock::new(|| {
    let permits = if cfg!(mobile) { 1 } else { 2 };
    Arc::new(tokio::sync::Semaphore::new(permits))
});

/// 缩略图/大图预览的并发闸（与 Live 解析分开）：多张图片可以并行生成小图，不再在移动端
/// 被 `PARSE_SEM` 排成一条队，也不会挡住 Live 发送/播放。JPEG 走 zune 原生缩放解码；
/// 并发控制在 2–3 个，兼顾列表出图速度与 Live 大文件读取时的峰值内存。
static THUMB_SEM: LazyLock<Arc<tokio::sync::Semaphore>> = LazyLock::new(|| {
    let permits = if cfg!(mobile) {
        2
    } else {
        std::thread::available_parallelism()
            .map(|n| n.get().saturating_sub(1).clamp(2, 3))
            .unwrap_or(3)
    };
    Arc::new(tokio::sync::Semaphore::new(permits))
});

async fn acquire_thumb_permit() -> Result<tokio::sync::OwnedSemaphorePermit, String> {
    let sem = Arc::clone(&THUMB_SEM);
    sem.acquire_owned()
        .await
        .map_err(|_| "缩略图任务已关闭".to_string())
}

/// 把一次图片缩略图/显示预览任务放进阻塞池；与 `run_parse` 分开限流。
pub async fn run_thumb<T: Send + 'static>(
    task: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    let permit = acquire_thumb_permit().await?;
    tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        task()
    })
    .await
    .map_err(|e| format!("缩略图任务失败：{e}"))
}

/// 获取一次实况解析/转换的并发许可（与 [`run_parse`] 共用同一个信号量）。
pub async fn acquire_parse_permit() -> Result<tokio::sync::OwnedSemaphorePermit, String> {
    let sem = Arc::clone(&PARSE_SEM);
    sem.acquire_owned()
        .await
        .map_err(|_| "实况解析器已关闭".to_string())
}

/// 把一次可能读大文件/解析/base64 的任务放到阻塞池，并受并发闸约束。
pub async fn run_parse<T: Send + 'static>(
    task: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    let permit = acquire_parse_permit().await?;
    tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        task()
    })
    .await
    .map_err(|e| format!("实况解析任务失败：{e}"))
}

fn build_video_url(name: &str, path: &Path, max_video: u64) -> Result<String, String> {
    let (_source_name, bytes) = read_source(path)?;
    let (_meta, info) = analyze(&bytes)
        .ok_or_else(|| format!("「{name}」不是实况照片或文件已损坏"))?;
    let end = info
        .video_offset
        .checked_add(info.video_len)
        .ok_or_else(|| format!("「{name}」的实况视频数据不完整"))?;
    let video = bytes
        .get(info.video_offset..end)
        .ok_or_else(|| format!("「{name}」的实况视频数据不完整"))?;
    if video.len() as u64 > max_video {
        return Err(format!(
            "「{name}」的实况视频（{}）超过 {} 上限，无法在应用内播放",
            crate::paste::human_size(video.len() as u64),
            crate::paste::human_size(max_video)
        ));
    }
    let b64 = base64::engine::general_purpose::STANDARD.encode(video);
    Ok(format!("data:video/mp4;base64,{b64}"))
}

fn build_still_url(name: &str, path: &Path, max_still: u64) -> Result<String, String> {
    let (_source_name, bytes) = read_source(path)?;
    let still = preview_still_bytes(&bytes).map_err(|e| {
        if e == "不是可识别的实况照片或文件已损坏" {
            format!("「{name}」不是实况照片或文件已损坏")
        } else {
            format!("「{name}」的静态主图提取失败：{e}")
        }
    })?;
    if still.len() as u64 > max_still {
        return Err(format!(
            "「{name}」的静态主图（{}）超过 {} 上限，无法预览",
            crate::paste::human_size(still.len() as u64),
            crate::paste::human_size(max_still)
        ));
    }
    let b64 = base64::engine::general_purpose::STANDARD.encode(&still);
    Ok(format!("data:image/jpeg;base64,{b64}"))
}

/// 实况照片追加视频 → `data:video/mp4;base64,...`。
///
/// 只对明确识别的 Live 容器生效；视频段超过 [`MAX_VIDEO_BYTES`] 报错。结果按
/// path + mtime + size 缓存在小容量 LRU 里，重播不重复读盘与 base64。
pub fn video_data_url(path: &Path) -> Result<String, String> {
    cached_url(&VIDEO_CACHE, path, |name, p| {
        build_video_url(name, p, MAX_VIDEO_BYTES)
    })
}

/// 实况照片静态主图 → `data:image/jpeg;base64,...`（本地预览）。
///
/// 普通情况复用 [`extract_static_bytes`] 的规则（保留 EXIF，去掉追加 MP4 与动态 XMP/MPF）；
/// 带扩展 XMP 的 Live 无法安全重写时，回退为只读的 SOI..EOI 主图字节（不改写元数据），
/// 保证预览可用。发送链路仍走 [`extract_static_bytes`] / [`prepare_static_path`]（扩展 XMP 报错）。
/// 整份文件可以超过 12 MB 预览上限，只有预览主图受 [`MAX_STILL_BYTES`] 限制。
pub fn still_data_url(path: &Path) -> Result<String, String> {
    cached_url(&STILL_CACHE, path, |name, p| {
        build_still_url(name, p, MAX_STILL_BYTES)
    })
}

/// 图片缩略图（列表气泡 / 输入框芯片用）→ `{ url, live }`。
///
/// - Live 照片：识别后只提取静态主图，再按 [`THUMB_MAX_DIM`] 缩小成小图，避免每个列表缩略图
///   都把整份 Live 文件（含视频）base64 进 IPC 再在 WebView 里解码；
/// - 普通 JPEG/PNG：同样生成小图；GIF/WebP 等浏览器可直接显示的格式保持原字节 data URL；
/// - `live` 字段让图片消息（旧版本发送、没有 `live` 标记）也能在列表显示 LIVE 徽标并走
///   应用内播放。
pub fn thumb_data_url(path: &Path) -> Result<ImageThumb, String> {
    let name = display_name(path);
    let meta = std::fs::metadata(path).map_err(|e| format!("读不到「{name}」：{e}"))?;
    if !meta.is_file() {
        return Err(format!("「{name}」不是文件"));
    }
    let key = cache_key(path, &meta);
    if let Ok(mut guard) = THUMB_CACHE.lock() {
        if let Some(hit) = guard.get(&key) {
            return Ok(hit);
        }
    }
    let value = build_thumb(&name, path)?;
    if let Ok(mut guard) = THUMB_CACHE.lock() {
        guard.insert(key, value.clone());
    }
    Ok(value)
}

/// 看大图用的显示尺寸预览 → `data:image/...;base64,...`（最长边 1024，带 LRU 缓存）。
///
/// 与 `read_image_data_url` 返回原图字节不同：这里对 JPEG/PNG 按需缩放后重新编码，Live 只取
/// 静态主图。打开大图不再把 6MB+ 原图/静态主图整个 base64 进 WebView 再解码。
pub fn preview_data_url(path: &Path) -> Result<String, String> {
    cached_url(&PREVIEW_CACHE, path, |name, p| {
        build_preview_url(name, p)
    })
}

fn data_url_for(mime: &str, bytes: &[u8]) -> String {
    let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
    format!("data:{mime};base64,{b64}")
}

/// 读取一个可预览的图片来源：Live 先提取静态主图，普通图检查格式与大小。
/// 返回 `(显示用字节, MIME, 是否实况)`。
fn previewable_source(
    name: &str,
    path: &Path,
    purpose: &str,
) -> Result<(Vec<u8>, String, bool), String> {
    let (_, ext, bytes) = read_source_with_ext(path, MAX_THUMB_SOURCE_BYTES, purpose)?;
    let live = inspect(&bytes).is_some();
    if live {
        let still = preview_still_bytes(&bytes).map_err(|e| {
            if e == "不是可识别的实况照片或文件已损坏" {
                format!("「{name}」不是实况照片或文件已损坏")
            } else {
                format!("「{name}」的静态主图提取失败：{e}")
            }
        })?;
        if still.len() as u64 > MAX_STILL_BYTES {
            return Err(format!(
                "「{name}」的静态主图（{}）超过 {} 上限，无法预览",
                crate::paste::human_size(still.len() as u64),
                crate::paste::human_size(MAX_STILL_BYTES)
            ));
        }
        return Ok((still, "image/jpeg".to_string(), true));
    }
    let Some(mime) = crate::paste::mime_of(&ext) else {
        return Err(format!("「{name}」不是能预览的图片"));
    };
    // JPEG/PNG 可以走缩放解码，原文件大一点也能看；其它格式只能原字节塞 data URL，沿用 12MB 上限。
    if !matches!(mime, "image/jpeg" | "image/png")
        && bytes.len() as u64 > crate::paste::MAX_PREVIEW_BYTES
    {
        return Err(format!(
            "「{name}」（{}）太大，不在会话里预览；点「用系统程序打开」看",
            crate::paste::human_size(bytes.len() as u64)
        ));
    }
    Ok((bytes, mime.to_string(), false))
}

fn build_thumb(name: &str, path: &Path) -> Result<ImageThumb, String> {
    let (source, mime, live) = previewable_source(name, path, "生成缩略图")?;
    let url = match make_scaled_url(&source, &mime, THUMB_MAX_DIM, THUMB_JPEG_QUALITY) {
        Ok(url) => url,
        Err(_) => data_url_for(&mime, &source),
    };
    Ok(ImageThumb { url, live })
}

fn build_preview_url(name: &str, path: &Path) -> Result<String, String> {
    let (source, mime, _live) = previewable_source(name, path, "生成预览")?;
    match make_scaled_url(&source, &mime, PREVIEW_MAX_DIM, PREVIEW_JPEG_QUALITY) {
        Ok(url) => Ok(url),
        Err(e) => {
            if source.len() as u64 <= crate::paste::MAX_PREVIEW_BYTES {
                Ok(data_url_for(&mime, &source))
            } else {
                Err(format!("「{name}」无法生成预览：{e}"))
            }
        }
    }
}

fn jpeg_orientation(bytes: &[u8]) -> image::metadata::Orientation {
    use image::{ImageDecoder as _, ImageReader};
    ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()
        .and_then(|reader| reader.into_decoder().ok())
        .and_then(|mut decoder| decoder.orientation().ok())
        .unwrap_or(image::metadata::Orientation::NoTransforms)
}

/// 选一个「刚好不小于目标边长」的原生缩放比例：优先最小的解码量，不放大、也不解全尺寸。
fn choose_jpeg_scale(width: usize, height: usize, max_dim: u32) -> Option<JpegScale> {
    let target = max_dim as usize;
    if width.max(height) <= target {
        return None;
    }
    // 从最小输出往大试；第一个 max(宽, 高) >= 目标的档位即可。
    for scale in [
        JpegScale::Eighth,
        JpegScale::Quarter,
        JpegScale::ThreeEighths,
        JpegScale::Half,
        JpegScale::FiveEighths,
        JpegScale::ThreeQuarters,
        JpegScale::SevenEighths,
    ] {
        let sw = (width * scale.numerator()).div_ceil(scale.denominator());
        let sh = (height * scale.numerator()).div_ceil(scale.denominator());
        if sw.max(sh) >= target {
            return Some(scale);
        }
    }
    None
}

/// 用 zune-jpeg 的原生缩放解码生成 JPEG data URL：1200 万像素照片缩到 480/1024 时
/// 不必解码每个像素（dev 构建里差距是秒级），最后再用小图做一次缩略/编码。
fn jpeg_scaled_url(bytes: &[u8], max_dim: u32, quality: u8) -> Result<String, String> {
    let orientation = jpeg_orientation(bytes);
    let options = DecoderOptions::default()
        .jpeg_set_out_colorspace(ColorSpace::RGB)
        .set_strict_mode(false)
        .set_max_width(usize::MAX)
        .set_max_height(usize::MAX);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(bytes), options);
    decoder
        .decode_headers()
        .map_err(|e| format!("图片解码失败：{e}"))?;
    let (width, height) = decoder
        .dimensions()
        .filter(|&(w, h)| w > 0 && h > 0)
        .ok_or_else(|| "图片尺寸无效".to_string())?;
    if width.max(height) <= max_dim as usize && bytes.len() <= 2 * 1024 * 1024 {
        return Ok(data_url_for("image/jpeg", bytes));
    }
    let rgb = match choose_jpeg_scale(width, height, max_dim) {
        Some(scale) => {
            let (sw, sh) = decoder
                .scaled_dimensions(scale)
                .ok_or_else(|| "图片缩放尺寸无效".to_string())?;
            let len = decoder
                .scaled_output_buffer_size(scale)
                .ok_or_else(|| "图片缩放缓冲区无效".to_string())?;
            let mut out = vec![0u8; len];
            decoder
                .decode_scaled_into(scale, &mut out)
                .map_err(|e| format!("图片解码失败：{e}"))?;
            image::RgbImage::from_raw(sw as u32, sh as u32, out)
                .ok_or_else(|| "图片解码结果尺寸不匹配".to_string())?
        }
        None => {
            let out = decoder
                .decode()
                .map_err(|e| format!("图片解码失败：{e}"))?;
            image::RgbImage::from_raw(width as u32, height as u32, out)
                .ok_or_else(|| "图片解码结果尺寸不匹配".to_string())?
        }
    };
    let mut img = image::DynamicImage::ImageRgb8(rgb);
    img.apply_orientation(orientation);
    if img.width() > max_dim || img.height() > max_dim {
        img = img.resize(
            max_dim,
            max_dim,
            image::imageops::FilterType::Triangle,
        );
    }
    let rgb = img.to_rgb8();
    let mut out = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality);
    encoder
        .encode(&rgb, rgb.width(), rgb.height(), image::ExtendedColorType::Rgb8)
        .map_err(|e| format!("缩略图编码失败：{e}"))?;
    Ok(data_url_for("image/jpeg", &out))
}

fn make_scaled_url(
    bytes: &[u8],
    mime: &str,
    max_dim: u32,
    jpeg_quality: u8,
) -> Result<String, String> {
    if mime == "image/jpeg" {
        if let Ok(url) = jpeg_scaled_url(bytes, max_dim, jpeg_quality) {
            return Ok(url);
        }
    }
    use image::metadata::Orientation;
    use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader};
    let reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| format!("图片解码失败：{e}"))?;
    let mut decoder = reader
        .into_decoder()
        .map_err(|e| format!("图片解码失败：{e}"))?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut img = DynamicImage::from_decoder(decoder).map_err(|e| format!("图片解码失败：{e}"))?;
    img.apply_orientation(orientation);
    let (width, height) = (img.width(), img.height());
    if width <= max_dim && height <= max_dim && bytes.len() <= 2 * 1024 * 1024 {
        return Ok(data_url_for(mime, bytes));
    }
    if width > max_dim || height > max_dim {
        img = img.resize(
            max_dim,
            max_dim,
            image::imageops::FilterType::Triangle,
        );
    }
    let mut out = Vec::new();
    if mime == "image/png" {
        img.write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
            .map_err(|e| format!("缩略图编码失败：{e}"))?;
        Ok(data_url_for("image/png", &out))
    } else {
        let rgb = img.to_rgb8();
        let mut encoder =
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, jpeg_quality);
        encoder
            .encode(&rgb, rgb.width(), rgb.height(), image::ExtendedColorType::Rgb8)
            .map_err(|e| format!("缩略图编码失败：{e}"))?;
        Ok(data_url_for("image/jpeg", &out))
    }
}

#[cfg(test)]
fn video_data_url_with_limit(
    path: &Path,
    limit: u64,
    cache: &Mutex<UrlCache>,
) -> Result<String, String> {
    cached_url(cache, path, |name, p| build_video_url(name, p, limit))
}

#[cfg(test)]
fn still_data_url_with_limit(
    path: &Path,
    limit: u64,
    cache: &Mutex<UrlCache>,
) -> Result<String, String> {
    cached_url(cache, path, |name, p| build_still_url(name, p, limit))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn segment(marker: u8, payload: &[u8]) -> Vec<u8> {
        let mut v = vec![0xFF, marker];
        v.extend_from_slice(&((payload.len() + 2) as u16).to_be_bytes());
        v.extend_from_slice(payload);
        v
    }

    /// 造一份最小可解析 JPEG：SOI + APP0 + EXIF + 可选 XMP + SOS + 熵数据 + EOI。
    /// 返回 `(完整 JPEG, 去掉 XMP 后的静态图)`。
    fn jpeg_parts(exif: &[u8], xmp: Option<&str>) -> (Vec<u8>, Vec<u8>) {
        let app0 = segment(0xE0, b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0");
        let mut exif_seg = Vec::new();
        if !exif.is_empty() {
            let mut p = b"Exif\0\0".to_vec();
            p.extend_from_slice(exif);
            exif_seg = segment(0xE1, &p);
        }
        let mut scan = segment(0xDA, &[0x01, 0x01, 0x00, 0x00, 0x3F, 0x00]);
        scan.extend_from_slice(&[0x12, 0x34, 0xFF, 0x00, 0x56, 0x78, 0xFF, 0xD9]);

        let mut static_img = vec![0xFF, 0xD8];
        static_img.extend_from_slice(&app0);
        static_img.extend_from_slice(&exif_seg);
        static_img.extend_from_slice(&scan);

        let mut full = vec![0xFF, 0xD8];
        full.extend_from_slice(&app0);
        full.extend_from_slice(&exif_seg);
        if let Some(x) = xmp {
            let mut p = XMP_HEADER.to_vec();
            p.extend_from_slice(x.as_bytes());
            full.extend_from_slice(&segment(0xE1, &p));
        }
        full.extend_from_slice(&scan);
        (full, static_img)
    }

    fn boxed(typ: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(8 + body.len());
        out.extend_from_slice(&((8 + body.len()) as u32).to_be_bytes());
        out.extend_from_slice(typ);
        out.extend_from_slice(body);
        out
    }

    /// 严格校验能认出来的最小视频轨：`trak/mdia`（`hdlr=vide` + `minf/stbl/stsd` + 一个有样本的 `stsz`）。
    fn video_trak() -> Vec<u8> {
        let mut hdlr_body = vec![0u8; 24];
        hdlr_body[8..12].copy_from_slice(b"vide");
        let mut stsd_body = vec![0u8; 4];
        stsd_body.extend_from_slice(&1u32.to_be_bytes());
        stsd_body.extend_from_slice(&boxed(b"avc1", &[0u8; 16]));
        let mut stsz_body = vec![0u8; 4];
        stsz_body.extend_from_slice(&4u32.to_be_bytes());
        stsz_body.extend_from_slice(&1u32.to_be_bytes());
        let stbl = boxed(
            b"stbl",
            &[
                boxed(b"stsd", &stsd_body),
                boxed(b"stsz", &stsz_body),
            ]
            .concat(),
        );
        let minf = boxed(b"minf", &stbl);
        let mdia = boxed(
            b"mdia",
            &[
                boxed(b"hdlr", &hdlr_body),
                boxed(b"mdhd", &[0u8; 24]),
                minf,
            ]
            .concat(),
        );
        boxed(b"trak", &[tkhd_box(1), mdia].concat())
    }

    fn tkhd_box(track_id: u32) -> Vec<u8> {
        let mut body = vec![0u8; 20];
        body[12..16].copy_from_slice(&track_id.to_be_bytes());
        boxed(b"tkhd", &body)
    }

    fn valid_moov() -> Vec<u8> {
        let mvhd = boxed(b"mvhd", &[0u8; 100]);
        boxed(b"moov", &[mvhd, video_trak()].concat())
    }

    /// 结构完整的迷你 MP4：ftyp + moov（有效视频轨）+ mdat。
    fn mp4(payload_len: usize) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&16u32.to_be_bytes());
        out.extend_from_slice(b"ftyp");
        out.extend_from_slice(b"isom");
        out.extend_from_slice(&0u32.to_be_bytes());
        out.extend_from_slice(&valid_moov());
        out.extend_from_slice(&((8 + payload_len) as u32).to_be_bytes());
        out.extend_from_slice(b"mdat");
        out.extend(std::iter::repeat(0x33).take(payload_len));
        out
    }

    const EXIF: &[u8] = b"\x01\x02\x03\x04EXIF-payload-must-survive\x00\x7f";

    #[test]
    fn detects_and_extracts_motion_photo_v1() {
        let video = mp4(64);
        let xmp = format!(
            r#"<x:xmpmeta><rdf:Description GCamera:MicroVideo="1" GCamera:MicroVideoOffset="{}" GCamera:MicroVideoVersion="1" /></x:xmpmeta>"#,
            video.len()
        );
        let (jpeg, static_img) = jpeg_parts(EXIF, Some(&xmp));
        let mut file = jpeg.clone();
        file.extend_from_slice(&video);

        let info = inspect(&file).expect("v1 应识别为实况照片");
        assert_eq!(info.kind, LiveKind::MotionV1);
        assert_eq!(info.static_len, jpeg.len());
        assert_eq!(info.video_offset, jpeg.len());
        assert_eq!(info.video_len, video.len());
        assert_eq!(extract_video_bytes(&file), Some(video.as_slice()));

        let out = extract_static_bytes(&file).expect("应能提取静态主图");
        assert_eq!(out, static_img, "静态图应只去掉 XMP 与追加视频");
        assert!(out.windows(b"MicroVideo".len()).all(|w| w != b"MicroVideo"));
        assert!(
            out.windows(EXIF.len()).any(|w| w == EXIF),
            "EXIF 必须逐字节保留"
        );
    }

    #[test]
    fn detects_and_extracts_motion_photo_v2() {
        let video = mp4(48);
        let xmp = r#"<x:xmpmeta><rdf:Description GCamera:MotionPhoto="1" GCamera:MotionPhotoVersion="1"><Container:Directory><rdf:Seq><rdf:li><Container:Item Item:Mime="image/jpeg" Item:Semantic="Primary" Item:Length="0" Item:Padding="0" /></rdf:li><rdf:li><Container:Item Item:Mime="video/mp4" Item:Semantic="MotionPhoto" Item:Length="80" Item:Padding="0" /></rdf:li></rdf:Seq></Container:Directory></rdf:Description></x:xmpmeta>"#;
        let (jpeg, static_img) = jpeg_parts(EXIF, Some(xmp));
        let mut file = jpeg.clone();
        file.extend_from_slice(&video);

        let info = inspect(&file).expect("v2 应识别为实况照片");
        assert_eq!(info.kind, LiveKind::MotionV2);
        assert_eq!(info.video_offset, jpeg.len());
        assert_eq!(info.video_len, video.len());
        assert_eq!(extract_video_bytes(&file), Some(video.as_slice()));

        let out = extract_static_bytes(&file).expect("应能提取静态主图");
        assert_eq!(out, static_img);
        assert!(out
            .windows(b"MotionPhoto".len())
            .all(|w| w != b"MotionPhoto"));
        assert!(out.windows(EXIF.len()).any(|w| w == EXIF));
    }

    #[test]
    fn detects_appended_mp4_without_xmp() {
        // 有些 OPPO / 华为 / 荣耀 / vivo 形态只靠追加 MP4（或 MPF/厂商段）表达。
        let video = mp4(40);
        let (mut file, static_img) = jpeg_parts(EXIF, None);
        file.extend_from_slice(&video);
        let info = inspect(&file).expect("完整追加 MP4 应识别为实况");
        assert_eq!(info.kind, LiveKind::AppendedMp4);
        assert_eq!(info.static_len, static_img.len());
        assert_eq!(info.video_offset, static_img.len());
        assert_eq!(extract_video_bytes(&file), Some(video.as_slice()));
        let out = extract_static_bytes(&file).expect("应能提取静态主图");
        assert_eq!(out, static_img, "没有动态元数据段时静态图就是原 JPEG");
    }

    #[test]
    fn plain_jpeg_is_not_live() {
        let (jpeg, _) = jpeg_parts(EXIF, None);
        assert!(inspect(&jpeg).is_none());
        assert!(!is_live_bytes(&jpeg));
        assert!(extract_static_bytes(&jpeg).is_err());

        let (plain_xmp, _) = jpeg_parts(
            EXIF,
            Some(r#"<x:xmpmeta><rdf:Description xmp:CreatorTool="OrbDrop" /></x:xmpmeta>"#),
        );
        assert!(inspect(&plain_xmp).is_none(), "普通 XMP 不是实况");
    }

    #[test]
    fn truncated_and_corrupt_data_are_not_live() {
        // 截断的 JPEG（没有 EOI）。
        let (jpeg, _) = jpeg_parts(EXIF, Some(
            r#"<rdf:Description GCamera:MotionPhoto="1" />"#,
        ));
        assert!(inspect(&jpeg[..jpeg.len() - 3]).is_none());
        assert!(extract_static_bytes(&jpeg[..jpeg.len() - 3]).is_err());

        // 声明了实况但视频被截断（MP4 结构不完整）。
        let video = mp4(64);
        let xmp = format!(
            r#"<rdf:Description GCamera:MicroVideo="1" GCamera:MicroVideoOffset="{}" />"#,
            video.len()
        );
        let (jpeg, _) = jpeg_parts(EXIF, Some(&xmp));
        let mut file = jpeg.clone();
        file.extend_from_slice(&video[..video.len() / 2]);
        assert!(inspect(&file).is_none(), "截断的 MP4 不能认成实况");
        // 偏移声明指向空/垃圾处也一样。
        let mut garbage = jpeg.clone();
        garbage.extend_from_slice(b"definitely-not-an-mp4-file");
        assert!(inspect(&garbage).is_none());
        // 纯垃圾字节不崩。
        assert!(inspect(b"\xFF\xD8").is_none());
        assert!(inspect(b"").is_none());
        assert!(inspect(&[0xFF, 0xD8, 0xFF, 0xE1, 0x00]).is_none());
    }

    #[test]
    fn detects_oppo_mpf_variant_with_mp4_as_second_image() {
        let app0 = segment(0xE0, b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0");
        let mut exif_payload = b"Exif\0\0".to_vec();
        exif_payload.extend_from_slice(EXIF);
        let exif_seg = segment(0xE1, &exif_payload);
        let mut scan = segment(0xDA, &[0x01, 0x01, 0x00, 0x00, 0x3F, 0x00]);
        scan.extend_from_slice(&[0x12, 0x34, 0xFF, 0xD9]);

        // MPF 的 APP2 段：MPF\0 + TIFF II 头 + 两个 IFD 项（NumberOfImages / MPEntry）。
        // 第二张图像的 MPEntry 偏移相对 TIFF 头，稍后回填。
        let mut tiff = Vec::new();
        tiff.extend_from_slice(b"II");
        tiff.extend_from_slice(&42u16.to_le_bytes());
        tiff.extend_from_slice(&8u32.to_le_bytes());
        tiff.extend_from_slice(&2u16.to_le_bytes());
        // tag 0xB001 NumberOfImages = 2
        tiff.extend_from_slice(&0xB001u16.to_le_bytes());
        tiff.extend_from_slice(&4u16.to_le_bytes());
        tiff.extend_from_slice(&1u32.to_le_bytes());
        tiff.extend_from_slice(&2u32.to_le_bytes());
        // tag 0xB002 MPEntry：32 字节，放在 IFD 之后（相对 TIFF 头偏移 8 + 2 + 24 = 34）
        tiff.extend_from_slice(&0xB002u16.to_le_bytes());
        tiff.extend_from_slice(&7u16.to_le_bytes());
        tiff.extend_from_slice(&32u32.to_le_bytes());
        tiff.extend_from_slice(&34u32.to_le_bytes());
        // 第二张（video）的 MPEntry：size / offset 稍后回填（offset 字段在 MPEntry 内 +8）
        let mp_entry_abs = tiff.len(); // 相对 TIFF 头的 MPEntry 起点（34）
        tiff.extend_from_slice(&[0u8; 16]); // 第一张（主 JPEG）
        tiff.extend_from_slice(&0u32.to_le_bytes());
        let size_at = tiff.len();
        tiff.extend_from_slice(&0u32.to_le_bytes());
        let off_at = tiff.len();
        tiff.extend_from_slice(&0u32.to_le_bytes());
        tiff.extend_from_slice(&[0u8; 4]);

        let mut mpf_payload = b"MPF\0".to_vec();
        mpf_payload.extend_from_slice(&tiff);
        let mpf_seg = segment(0xE2, &mpf_payload);

        let mut static_only = vec![0xFF, 0xD8];
        static_only.extend_from_slice(&app0);
        static_only.extend_from_slice(&exif_seg);
        static_only.extend_from_slice(&scan);

        let mut jpeg = vec![0xFF, 0xD8];
        jpeg.extend_from_slice(&app0);
        jpeg.extend_from_slice(&exif_seg);
        let mpf_marker_pos = jpeg.len();
        jpeg.extend_from_slice(&mpf_seg);
        jpeg.extend_from_slice(&scan);

        let video = mp4(44);
        // TIFF 头就在 APP2 的 marker 之后 8 字节（FF E2 + len + "MPF\0"）。
        let tiff_pos = mpf_marker_pos + 8;
        let video_pos = jpeg.len();
        let rel = (video_pos - tiff_pos) as u32;
        let mp_entry_file_pos = tiff_pos + mp_entry_abs;
        // 回填第二张的大小与相对偏移（小端）。
        jpeg[mp_entry_file_pos + 16 + 4..mp_entry_file_pos + 16 + 8]
            .copy_from_slice(&(video.len() as u32).to_le_bytes());
        jpeg[mp_entry_file_pos + 16 + 8..mp_entry_file_pos + 16 + 12]
            .copy_from_slice(&rel.to_le_bytes());
        // 静默未用变量（offset 已算出来回填完成）。
        let _ = (size_at, off_at, video_pos);

        let mut file = jpeg;
        file.extend_from_slice(&video);
        let info = inspect(&file).expect("MPF 第二张为 MP4 应识别为实况");
        assert_eq!(info.kind, LiveKind::Mpf);
        assert_eq!(info.video_offset, video_pos);
        assert_eq!(info.video_len, video.len());
        assert_eq!(extract_video_bytes(&file), Some(video.as_slice()));
        let out = extract_static_bytes(&file).expect("应能提取静态主图");
        assert_eq!(out, static_only, "MPF 索引与追加视频都应去掉，EXIF 保留");
    }

    #[test]
    fn jpeg_with_second_jpeg_trailer_is_not_live() {
        // 多图 / 全景 JPEG 的第二张仍是 JPEG —— 不是实况，必须保持非 Live。
        let (jpeg, _) = jpeg_parts(EXIF, None);
        let (second, _) = jpeg_parts(EXIF, None);
        let mut file = jpeg;
        file.extend_from_slice(&second);
        assert!(inspect(&file).is_none());
    }

    #[test]
    fn micro_video_offset_is_tolerated_when_slightly_off() {
        let video = mp4(32);
        // 偏移多算 16 字节（把 EOI 后的 0 填充算进视频头）也能找到真正的 MP4 起点。
        let xmp = format!(
            r#"<rdf:Description GCamera:MicroVideo="1" GCamera:MicroVideoOffset="{}" />"#,
            video.len() + 16
        );
        let (with_xmp, expected) = jpeg_parts(EXIF, Some(&xmp));
        let full_len = with_xmp.len();
        let mut file = with_xmp;
        file.extend_from_slice(&[0u8; 16]);
        file.extend_from_slice(&video);
        let info = inspect(&file).expect("偏移有小误差时应按附近 MP4 识别");
        assert_eq!(info.kind, LiveKind::MotionV1);
        assert_eq!(info.video_offset, full_len + 16);
        assert_eq!(extract_static_bytes(&file).unwrap(), expected);
    }

    fn temp_file(tag: &str, bytes: &[u8]) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "orbdrop-live-test-{}-{}.jpg",
            std::process::id(),
            tag
        ));
        std::fs::write(&path, bytes).unwrap();
        path
    }

    /// 华为 EMUI / HarmonyOS / 荣耀 MagicOS 的 60 字节尾：前 40 字节帧/时间标签，
    /// 最后 20 字节以 `LIVE_<liveSize>` 开头。
    fn huawei_tail(video_len: usize) -> Vec<u8> {
        let mut tail = vec![0u8; 60];
        let label = b"v6_f12 1234:5678";
        tail[..label.len()].copy_from_slice(label);
        let marker = format!("LIVE_{video_len}");
        tail[40..40 + marker.len()].copy_from_slice(marker.as_bytes());
        assert_eq!(tail.len(), 60);
        tail
    }

    #[test]
    fn detects_huawei_live_tail_and_excludes_it_from_video_len() {
        let video = mp4(48);
        let tail = huawei_tail(video.len());
        assert!(is_huawei_live_tail(&tail));

        // v1 声明偏移只算视频长度（不含 60B 尾）：端点落在尾之前，按附近盒子起点容错。
        let xmp = format!(
            r#"<rdf:Description GCamera:MicroVideo="1" GCamera:MicroVideoOffset="{}" />"#,
            video.len()
        );
        let (jpeg, static_img) = jpeg_parts(EXIF, Some(&xmp));
        let mut file = jpeg.clone();
        file.extend_from_slice(&video);
        file.extend_from_slice(&tail);

        let info = inspect(&file).expect("带 60B LIVE_ 尾的实况应识别");
        assert_eq!(info.kind, LiveKind::MotionV1);
        assert_eq!(info.video_offset, jpeg.len());
        assert_eq!(info.video_len, video.len(), "video_len 不应包含 60B 尾部");
        assert_eq!(extract_video_bytes(&file), Some(video.as_slice()));
        assert_eq!(
            extract_static_bytes(&file).unwrap(),
            static_img,
            "静态主图只去掉动态 XMP 与追加数据"
        );

        // 无 XMP 的追加 MP4 + 尾部也能识别，长度同样不含尾。
        let (mut appended, plain_static) = jpeg_parts(EXIF, None);
        appended.extend_from_slice(&video);
        appended.extend_from_slice(&tail);
        let info = inspect(&appended).expect("追加 MP4 + 60B 尾应识别");
        assert_eq!(info.kind, LiveKind::AppendedMp4);
        assert_eq!(info.video_len, video.len());
        assert_eq!(extract_video_bytes(&appended), Some(video.as_slice()));
        assert_eq!(extract_static_bytes(&appended).unwrap(), plain_static);
    }

    #[test]
    fn accepts_vendor_tails_but_still_rejects_truncated_or_corrupt_mp4() {
        let video = mp4(40);
        let (jpeg, static_img) = jpeg_parts(EXIF, None);

        // 三星 One UI SEF 风格私有尾。
        let mut sef = Vec::new();
        sef.extend_from_slice(b"SEFH");
        sef.extend_from_slice(b"\x00\x01\x00\x00SEFT");
        sef.extend_from_slice(b"MotionPhoto_Data");
        sef.extend_from_slice(&[0xAB; 37]);
        let mut file = jpeg.clone();
        file.extend_from_slice(&video);
        file.extend_from_slice(&sef);
        let info = inspect(&file).expect("SEF 尾实况应识别");
        assert_eq!(info.video_offset, jpeg.len());
        assert_eq!(info.video_len, video.len(), "尾部不计入 video_len");
        assert_eq!(extract_video_bytes(&file), Some(video.as_slice()));
        assert_eq!(extract_static_bytes(&file).unwrap(), static_img);

        // 未知非零尾（厂商 ASCII 标签起头）也接受，仍不含在 video_len 里。
        let mut file2 = jpeg.clone();
        file2.extend_from_slice(&video);
        file2.extend_from_slice(b"vivo-live-meta\0\x01\x02\x03not-a-box");
        let info2 = inspect(&file2).expect("未知非零尾的完整 MP4 应识别");
        assert_eq!(info2.video_len, video.len());

        // 截断的真实 MP4（mdat 声明越界）：拒绝。
        let mut truncated = jpeg.clone();
        truncated.extend_from_slice(&video[..video.len() - 10]);
        assert!(inspect(&truncated).is_none(), "截断的 MP4 不能认成实况");

        // 盒子尺寸损坏（mdat 声明比剩余大很多）后即使有厂商尾也拒绝。
        let mut corrupt = jpeg.clone();
        let mut bad_video = video.clone();
        let mdat_pos = bad_video
            .windows(4)
            .position(|w| w == b"mdat")
            .expect("fixture 里有 mdat");
        bad_video[mdat_pos - 4..mdat_pos].copy_from_slice(&9_999_999u32.to_be_bytes());
        corrupt.extend_from_slice(&bad_video);
        corrupt.extend_from_slice(&huawei_tail(video.len()));
        assert!(inspect(&corrupt).is_none(), "损坏盒子不能被尾部掩盖");

        // 非 Live 普通图取视频/静态 data URL 都报清晰错误。
        assert!(extract_video_bytes(&jpeg).is_none());
    }

    #[test]
    fn still_and_video_data_urls_extract_live_payloads() {
        let video = mp4(56);
        let tail = huawei_tail(video.len());
        let xmp = format!(
            r#"<rdf:Description GCamera:MicroVideo="1" GCamera:MicroVideoOffset="{}" />"#,
            video.len()
        );
        let (jpeg, static_img) = jpeg_parts(EXIF, Some(&xmp));
        let mut file = jpeg;
        file.extend_from_slice(&video);
        file.extend_from_slice(&tail);
        let path = temp_file("data-urls", &file);

        let still = still_data_url(&path).expect("静态主图 data URL");
        let expected_still = format!(
            "data:image/jpeg;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(&static_img)
        );
        assert_eq!(still, expected_still);

        let play = video_data_url(&path).expect("视频 data URL");
        let expected_video = format!(
            "data:video/mp4;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(&video)
        );
        assert_eq!(play, expected_video, "视频 data URL 只含 MP4 段，不含厂商尾部");

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn video_and_still_data_urls_work_on_enveloped_image_blobs() {
        // 旧版本把整份 Live 照片当图片消息发出时，本机存的是 `chat-vault/blobs/<id>.bin`
        // （ODB1 封装）；查看器按路径探测/播放时必须能先解封装再取主图与追加 MP4。
        let video = mp4(56);
        let tail = huawei_tail(video.len());
        let (jpeg, _static_img) = jpeg_parts(EXIF, None);
        let mut file = jpeg;
        file.extend_from_slice(&video);
        file.extend_from_slice(&tail);
        let packed = crate::envelope::encode("jpg", &file);
        let path = temp_file("enveloped-live", &packed);

        let still = still_data_url(&path).expect("封装的 Live 静态主图");
        assert!(still.starts_with("data:image/jpeg;base64,"));
        let play = video_data_url(&path).expect("封装的 Live 视频");
        let expected = format!(
            "data:video/mp4;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(&video)
        );
        assert_eq!(play, expected, "封装只去掉外层，视频仍只含 MP4 段");

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn data_urls_reject_non_live_and_oversized_payloads() {
        let (jpeg, _) = jpeg_parts(EXIF, None);
        let plain = temp_file("plain", &jpeg);
        let err = still_data_url(&plain).unwrap_err();
        assert!(err.contains("不是实况照片"), "非实况静态主图报错：{err}");
        assert!(video_data_url(&plain).unwrap_err().contains("不是实况照片"));
        assert!(still_data_url(&std::env::temp_dir().join("orbdrop-live-missing.jpg")).is_err());

        let video = mp4(48);
        let (jpeg2, _) = jpeg_parts(EXIF, None);
        let mut live = jpeg2;
        live.extend_from_slice(&video);
        let path = temp_file("limits", &live);
        let cache = Mutex::new(UrlCache::new(2, usize::MAX));
        let v_err = video_data_url_with_limit(&path, video.len() as u64 - 1, &cache).unwrap_err();
        assert!(
            v_err.contains("实况视频") && v_err.contains("上限"),
            "超限提示：{v_err}"
        );
        let s_err = still_data_url_with_limit(&path, 8, &cache).unwrap_err();
        assert!(
            s_err.contains("静态主图") && s_err.contains("上限"),
            "主图超限提示：{s_err}"
        );

        let _ = std::fs::remove_file(&plain);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn still_data_url_supports_live_files_over_preview_limit() {
        // 整份 > 12 MB（追加视频大），静态主图很小：旧的整文件预览通道拒绝，主图通道成功。
        let video = mp4(13 * 1024 * 1024);
        let (mut file, static_img) = jpeg_parts(EXIF, None);
        file.extend_from_slice(&video);
        let path = temp_file("over-preview-limit", &file);
        let preview_err = crate::paste::preview_data_url(&path.to_string_lossy()).unwrap_err();
        assert!(preview_err.contains("太大"), "旧通道应按整文件大小拒绝：{preview_err}");

        let still = still_data_url(&path).expect(">12MB 的实况文件仍能取静态主图");
        let expected = format!(
            "data:image/jpeg;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(&static_img)
        );
        assert_eq!(still, expected);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn url_cache_hits_same_file_and_evicts_lru() {
        let (mut file, _) = jpeg_parts(EXIF, None);
        file.extend_from_slice(&mp4(32));
        let path = temp_file("cache", &file);

        let cache = Mutex::new(UrlCache::new(2, usize::MAX));
        let calls = std::cell::Cell::new(0usize);
        let first = cached_url(&cache, &path, |_, _| {
            calls.set(calls.get() + 1);
            Ok("data:video/mp4;base64,AAAA".to_string())
        })
        .unwrap();
        let second = cached_url(&cache, &path, |_, _| {
            calls.set(calls.get() + 1);
            Ok("data:video/mp4;base64,AAAA".to_string())
        })
        .unwrap();
        assert_eq!(first, second);
        assert_eq!(calls.get(), 1, "同一 path+mtime+size 应命中缓存，不重复计算");

        // 文件大小变了：旧键失效并重新计算，旧条目被替换。
        std::fs::write(&path, b"changed-bytes").unwrap();
        let third = cached_url(&cache, &path, |_, _| {
            calls.set(calls.get() + 1);
            Ok("data:video/mp4;base64,BBBB".to_string())
        })
        .unwrap();
        assert_eq!(calls.get(), 2);
        assert_eq!(third, "data:video/mp4;base64,BBBB");
        assert_eq!(
            cache.lock().unwrap().entries.len(),
            1,
            "同一路径旧条目应被替换"
        );

        // LRU 容量 2：访问 a 后再插入 c 应淘汰最久未用的 b。
        let mut lru = UrlCache::new(2, 1024);
        let key = |p: &str| CacheKey {
            path: PathBuf::from(p),
            len: 1,
            mtime_ns: 1,
        };
        lru.insert(key("a"), "A".into());
        lru.insert(key("b"), "B".into());
        assert_eq!(lru.get(&key("a")).as_deref(), Some("A"));
        lru.insert(key("c"), "C".into());
        assert_eq!(lru.entries.len(), 2);
        assert!(lru.get(&key("a")).is_some());
        assert!(lru.get(&key("b")).is_none());
        assert!(lru.get(&key("c")).is_some());

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn url_cache_enforces_byte_budget_and_skips_oversized_values() {
        let key = |p: &str, len: u64| CacheKey {
            path: PathBuf::from(p),
            len,
            mtime_ns: 1,
        };
        let mut cache = UrlCache::new(10, 100);
        cache.insert(key("a", 1), "a".repeat(60));
        assert_eq!(cache.entries.len(), 1);
        assert_eq!(cache.bytes, 60);
        cache.insert(key("b", 1), "b".repeat(60));
        assert_eq!(cache.entries.len(), 1, "超过字节预算时淘汰最久未用条目");
        assert_eq!(cache.bytes, 60);
        assert!(cache.get(&key("a", 1)).is_none());
        assert!(cache.get(&key("b", 1)).is_some());

        // 单条本身就超过总预算：不缓存。
        cache.insert(key("huge", 1), "x".repeat(200));
        assert_eq!(cache.entries.len(), 1);
        assert_eq!(cache.bytes, 60);
        assert!(cache.get(&key("huge", 1)).is_none());

        // 同一路径换内容：旧条目的字节数一并扣掉。
        cache.insert(key("b", 2), "y".repeat(30));
        assert_eq!(cache.entries.len(), 1);
        assert_eq!(cache.bytes, 30);
        assert_eq!(cache.get(&key("b", 2)).unwrap().len(), 30);
    }

    fn mp4_with_moov(moov: &[u8], mdat_payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&16u32.to_be_bytes());
        out.extend_from_slice(b"ftyp");
        out.extend_from_slice(b"isom");
        out.extend_from_slice(&0u32.to_be_bytes());
        out.extend_from_slice(moov);
        if mdat_payload.is_empty() {
            out.extend_from_slice(&8u32.to_be_bytes());
            out.extend_from_slice(b"mdat");
        } else {
            out.extend_from_slice(&((8 + mdat_payload.len()) as u32).to_be_bytes());
            out.extend_from_slice(b"mdat");
            out.extend_from_slice(mdat_payload);
        }
        out
    }

    #[test]
    fn strict_rejects_incomplete_mp4_while_probe_stays_tolerant() {
        let (jpeg, _) = jpeg_parts(EXIF, None);
        let ftyp = {
            let mut v = Vec::new();
            v.extend_from_slice(&16u32.to_be_bytes());
            v.extend_from_slice(b"ftyp");
            v.extend_from_slice(b"isom");
            v.extend_from_slice(&0u32.to_be_bytes());
            v
        };
        let moov = valid_moov();
        let mdat = {
            let mut v = Vec::new();
            v.extend_from_slice(&16u32.to_be_bytes());
            v.extend_from_slice(b"mdat");
            v.extend_from_slice(&[0x33; 8]);
            v
        };

        // 仅 ftyp + moov（无媒体数据）。
        let mut only_meta = jpeg.clone();
        only_meta.extend_from_slice(&ftyp);
        only_meta.extend_from_slice(&moov);
        assert!(inspect(&only_meta).is_none());
        assert!(inspect_strict(&only_meta).is_none());

        // 仅 ftyp + mdat（无 moov）。
        let mut only_media = jpeg.clone();
        only_media.extend_from_slice(&ftyp);
        only_media.extend_from_slice(&mdat);
        assert!(inspect(&only_media).is_none());
        assert!(inspect_strict(&only_media).is_none());

        // 截断的盒子头（只剩 7 字节）。
        let mut truncated_header = jpeg.clone();
        truncated_header.extend_from_slice(&ftyp);
        truncated_header.extend_from_slice(&moov);
        truncated_header.extend_from_slice(&[0u8; 4]);
        truncated_header.extend_from_slice(b"fre");
        assert!(inspect(&truncated_header).is_none());
        assert!(inspect_strict(&truncated_header).is_none());

        // 空 mdat。
        let mut empty_mdat = jpeg.clone();
        empty_mdat.extend_from_slice(&mp4_with_moov(&moov, &[]));
        assert!(inspect(&empty_mdat).is_none());
        assert!(inspect_strict(&empty_mdat).is_none());

        // 旧式/不完整 moov（16 字节占位）：探测宽容放行，自动转换严格拒绝。
        let dummy_moov = boxed(b"moov", &[0u8; 8]);
        let mut dummy = jpeg.clone();
        dummy.extend_from_slice(&mp4_with_moov(&dummy_moov, &[0x33; 16]));
        assert!(inspect(&dummy).is_some(), "播放/预览探测对旧 moov 保持宽容");
        assert!(
            inspect_strict(&dummy).is_none(),
            "自动转换严格校验必须拒绝没有 mvhd/视频轨的 moov"
        );
    }

    #[test]
    fn extended_ftyp_reads_brand_after_16_byte_header() {
        let (jpeg, _) = jpeg_parts(EXIF, None);
        let mut video = Vec::new();
        // size32=1 → 16 字节 header：largesize(8) + type(4) + header 8；随后是 major_brand/minor。
        video.extend_from_slice(&1u32.to_be_bytes());
        video.extend_from_slice(b"ftyp");
        video.extend_from_slice(&24u64.to_be_bytes());
        video.extend_from_slice(b"isom");
        video.extend_from_slice(&0u32.to_be_bytes());
        video.extend_from_slice(&valid_moov());
        video.extend_from_slice(&((8 + 32) as u32).to_be_bytes());
        video.extend_from_slice(b"mdat");
        video.extend_from_slice(&[0x44; 32]);

        let mut file = jpeg.clone();
        file.extend_from_slice(&video);
        let info = inspect(&file).expect("扩展长度 ftyp 应识别");
        assert_eq!(info.video_offset, jpeg.len());
        assert_eq!(info.video_len, video.len());
        assert_eq!(extract_video_bytes(&file), Some(video.as_slice()));
        assert!(inspect_strict(&file).is_some());

        // 扩展 ftyp + HEIC 品牌仍是静图容器，不是追加视频。
        let mut heic = Vec::new();
        heic.extend_from_slice(&1u32.to_be_bytes());
        heic.extend_from_slice(b"ftyp");
        heic.extend_from_slice(&24u64.to_be_bytes());
        heic.extend_from_slice(b"heic");
        heic.extend_from_slice(&0u32.to_be_bytes());
        heic.extend_from_slice(&valid_moov());
        let mut file2 = jpeg;
        file2.extend_from_slice(&heic);
        file2.extend_from_slice(&[0x55; 16]);
        assert!(inspect(&file2).is_none());
    }

    #[test]
    fn size_zero_mdat_with_vendor_tail_stays_out_of_video_len_and_falls_back_to_strict() {
        let (jpeg, _) = jpeg_parts(EXIF, None);
        let mut body = Vec::new();
        body.extend_from_slice(&16u32.to_be_bytes());
        body.extend_from_slice(b"ftyp");
        body.extend_from_slice(b"isom");
        body.extend_from_slice(&0u32.to_be_bytes());
        body.extend_from_slice(&valid_moov());
        body.extend_from_slice(&0u32.to_be_bytes()); // mdat size32=0 = 到边界
        body.extend_from_slice(b"mdat");
        body.extend_from_slice(&[0x66; 40]);
        let tail = huawei_tail(body.len());
        let mut file = jpeg.clone();
        file.extend_from_slice(&body);
        file.extend_from_slice(&tail);

        let info = inspect(&file).expect("size=0 的完整 MP4 + 厂商尾应识别");
        assert_eq!(info.video_offset, jpeg.len());
        assert_eq!(info.video_len, body.len(), "LIVE_ 尾不能计入视频长度");
        assert_eq!(extract_video_bytes(&file), Some(body.as_slice()));
        assert!(
            inspect_strict(&file).is_none(),
            "size=0 与厂商尾组合边界有歧义，自动转换必须回退"
        );

        // 未知「可打印类型 + 合法大小」的尾部不能被计入视频长度；严格模式回退。
        let video = mp4(40);
        let mut unknown_tail = Vec::new();
        unknown_tail.extend_from_slice(&16u32.to_be_bytes());
        unknown_tail.extend_from_slice(b"JUNK");
        unknown_tail.extend_from_slice(&[0x77; 8]);
        let mut file2 = jpeg.clone();
        file2.extend_from_slice(&video);
        file2.extend_from_slice(&unknown_tail);
        let info2 = inspect(&file2).expect("未知尾部 + 完整 MP4 仍可探测");
        assert_eq!(info2.video_len, video.len());
        assert!(inspect_strict(&file2).is_none());

        // 已知三星 SEF 尾：严格校验也接受，且长度不含尾部。
        let mut sef = Vec::new();
        sef.extend_from_slice(b"SEFH");
        sef.extend_from_slice(b"\x00\x01\x00\x00SEFT");
        sef.extend_from_slice(b"MotionPhoto_Data");
        sef.extend_from_slice(&[0xAB; 20]);
        let mut file3 = jpeg;
        file3.extend_from_slice(&video);
        file3.extend_from_slice(&sef);
        let strict = inspect_strict(&file3).expect("已知 SEF 尾不阻塞严格校验");
        assert_eq!(strict.video_len, video.len());
    }

    #[test]
    fn com_and_known_metadata_with_keywords_survive_static_extraction() {
        let video = mp4(40);
        let xmp = r#"<rdf:Description GCamera:MicroVideo="1" />"#;
        let (jpeg, static_img) = jpeg_parts(EXIF, Some(xmp));
        let com = segment(0xFE, b"live photo microvideo motionphoto note");
        let iptc = segment(0xED, b"Photoshop 3.0\0IPTC live photo microvideo");
        let app4 = segment(0xE4, b"vivo:live hwcamera:live private");
        let mut file = vec![0xFF, 0xD8];
        // 在 APP0 之后插入 COM / IPTC / 未知私有 APP4，保持 JPEG 结构合法。
        file.extend_from_slice(&com);
        file.extend_from_slice(&iptc);
        file.extend_from_slice(&app4);
        file.extend_from_slice(&jpeg[2..]);
        file.extend_from_slice(&video);

        let out = extract_static_bytes(&file).expect("应能提取静态主图");
        for seg in [&com, &iptc] {
            assert!(
                out.windows(seg.len()).any(|w| w == seg.as_slice()),
                "COM/IPTC 等已知元数据不能因关键词被删除"
            );
        }
        assert!(
            out.windows(app4.len()).any(|w| w == app4.as_slice()),
            "未知私有 APP 段不能因关键词被删除"
        );
        // 未知私有段带动态关键词：自动转换不确认，交给转换流程保守回退。
        let parts = conversion_parts(&file).expect("MP4 结构完整仍可解析");
        assert!(
            parts.has_unconfirmed_dynamic,
            "未知私有段带动态关键词必须标记为无法确认"
        );
        // 静态提取保留全部普通元数据；去掉的只有动态 XMP。
        assert!(out.len() >= static_img.len());
    }

    #[test]
    fn mixed_xmp_static_extraction_preserves_other_fields() {
        let video = mp4(48);
        let xmp = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmlns:GCamera="http://ns.google.com/photos/1.0/camera/" xmlns:Container="http://ns.google.com/photos/1.0/container/" xmlns:Item="http://ns.google.com/photos/1.0/container/item/" xmp:CreatorTool="OrbDropCam" GCamera:MotionPhoto="1"><Container:Directory><rdf:Seq><rdf:li><Container:Item Item:Mime="video/mp4" Item:Semantic="MotionPhoto"/></rdf:li></rdf:Seq></Container:Directory></rdf:Description></rdf:RDF></x:xmpmeta>"#;
        let (jpeg, _) = jpeg_parts(EXIF, Some(xmp));
        let mut file = jpeg.clone();
        file.extend_from_slice(&video);

        let out = extract_static_bytes(&file).expect("混合 XMP 应能结构化过滤");
        assert!(
            out.windows(b"xmp:CreatorTool=\"OrbDropCam\"".len())
                .any(|w| w == b"xmp:CreatorTool=\"OrbDropCam\""),
            "静态提取必须保留无关 XMP 字段"
        );
        assert!(!out.windows(b"MotionPhoto".len()).any(|w| w == b"MotionPhoto"));
        assert!(!out.windows(b"<Container:Directory>".len()).any(|w| w == b"<Container:Directory>"));
        // 输出 XMP 必须仍是良构 XML。
        let pos = out
            .windows(XMP_HEADER.len())
            .position(|w| w == XMP_HEADER)
            .expect("应保留一个 XMP APP1 段");
        let start = pos + XMP_HEADER.len();
        let seg_len = u16::from_be_bytes([out[pos - 2], out[pos - 1]]) as usize;
        let xml = &out[start..start + seg_len - 2 - XMP_HEADER.len()];
        let mut reader = quick_xml::Reader::from_reader(xml);
        let mut buf = Vec::new();
        loop {
            match reader.read_event_into(&mut buf) {
                Ok(quick_xml::events::Event::Eof) => break,
                Ok(_) => buf.clear(),
                Err(e) => panic!("静态提取产出的 XMP 不是良构 XML：{e}"),
            }
        }
    }

    #[test]
    fn xmp_ordinary_text_keywords_do_not_trigger_dynamic_or_deletion() {
        let video = mp4(40);
        let xmp = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:description>my live photo microvideo notes</dc:description></rdf:Description></rdf:RDF></x:xmpmeta>"#;
        let (jpeg, _) = jpeg_parts(EXIF, Some(xmp));
        let mut file = jpeg;
        file.extend_from_slice(&video);
        let info = inspect(&file).expect("追加了完整 MP4 就是实况");
        assert!(!matches!(
            info.kind,
            LiveKind::MotionV1 | LiveKind::MotionV2 | LiveKind::Mpf
        ));
        let out = extract_static_bytes(&file).expect("应能提取静态主图");
        assert!(
            out.windows(b"my live photo microvideo notes".len())
                .any(|w| w == b"my live photo microvideo notes"),
            "普通 XMP 文本里的关键词不能导致整段元数据被删"
        );
        let parts = conversion_parts(&file).expect("没有结构化动态字段，允许转换");
        assert!(!parts.has_unconfirmed_dynamic);
        assert!(!parts.has_gainmap);
    }

    #[test]
    fn metadata_segment_limits_reject_oversized_jpegs() {
        let video = mp4(32);
        let (jpeg, _) = jpeg_parts(EXIF, None);
        // 段数超限：260 个 COM 段。
        let mut many_segments = vec![0xFF, 0xD8];
        let com = segment(0xFE, b"x");
        for _ in 0..(MAX_METADATA_SEGMENTS + 4) {
            many_segments.extend_from_slice(&com);
        }
        many_segments.extend_from_slice(&jpeg[2..]);
        many_segments.extend_from_slice(&video);
        assert!(
            inspect(&many_segments).is_none(),
            "元数据段数量超限时不能解析"
        );

        // 累计大小超限：65 个 65 KB 段 ≈ 4.25 MB > 4 MB。
        let big = segment(0xFE, &vec![b'a'; 65_000]);
        let mut huge_meta = vec![0xFF, 0xD8];
        for _ in 0..65 {
            huge_meta.extend_from_slice(&big);
        }
        huge_meta.extend_from_slice(&jpeg[2..]);
        huge_meta.extend_from_slice(&video);
        assert!(inspect(&huge_meta).is_none(), "元数据累计大小超限时不能解析");
    }

    #[test]
    fn extract_static_path_success_and_failures_are_explicit_errors() {
        let video = mp4(40);
        let xmp = r#"<rdf:Description GCamera:MicroVideo="1" />"#;
        let (jpeg, static_img) = jpeg_parts(EXIF, Some(xmp));
        let mut live = jpeg.clone();
        live.extend_from_slice(&video);
        let live_path = temp_file("extract-ok", &live);
        let extracted = extract_static_path(&live_path).expect("实况应成功提取");
        assert_eq!(extracted, static_img);

        let plain_path = temp_file("extract-plain", &jpeg);
        let err = extract_static_path(&plain_path).unwrap_err();
        assert!(err.contains("不是可识别的实况照片"), "{err}");

        let missing = std::env::temp_dir().join("orbdrop-live-missing-extract.jpg");
        let err = extract_static_path(&missing).unwrap_err();
        assert!(err.contains("读不到"), "{err}");

        let truncated = temp_file("extract-trunc", &live[..live.len() - 8]);
        let err = extract_static_path(&truncated).unwrap_err();
        assert!(err.contains("不是可识别的实况照片"), "{err}");

        let _ = std::fs::remove_file(&live_path);
        let _ = std::fs::remove_file(&plain_path);
        let _ = std::fs::remove_file(&truncated);
    }

    #[test]
    fn probe_four_states_and_content_sniffing() {
        let video = mp4(32);
        let (jpeg, _) = jpeg_parts(EXIF, None);
        let mut live = jpeg.clone();
        live.extend_from_slice(&video);
        let probe = probe_bytes(&live);
        assert_eq!(probe.state, LiveProbeState::Live);
        assert_eq!(probe.kind, Some("appendedMp4"));
        assert!(probe.reason.is_none());

        let probe = probe_bytes(&jpeg);
        assert_eq!(probe.state, LiveProbeState::Still);
        assert!(probe.kind.is_none() && probe.reason.is_none());

        // PNG：签名 + IHDR + IEND 完整 → still；截断 → unknown。
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend_from_slice(&13u32.to_be_bytes());
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&[0u8; 13]);
        png.extend_from_slice(&[0u8; 4]);
        png.extend_from_slice(&0u32.to_be_bytes());
        png.extend_from_slice(b"IEND");
        png.extend_from_slice(&[0u8; 4]);
        assert_eq!(probe_bytes(&png).state, LiveProbeState::Still);
        assert_eq!(probe_bytes(&png[..png.len() - 1]).reason, Some("invalid_image"));

        // GIF / WebP / HEIC 静态容器完整 → still；截断/尾部不完整 → unknown。
        let mut gif = b"GIF89a".to_vec();
        gif.extend_from_slice(&[0u8; 7]);
        gif.push(0x3B);
        assert_eq!(probe_bytes(&gif).state, LiveProbeState::Still);
        assert_eq!(probe_bytes(&gif[..gif.len() - 1]).reason, Some("invalid_image"));

        let mut webp = b"RIFF".to_vec();
        webp.extend_from_slice(&8u32.to_le_bytes());
        webp.extend_from_slice(b"WEBP");
        webp.extend_from_slice(&[0u8; 4]);
        assert_eq!(probe_bytes(&webp).state, LiveProbeState::Still);
        webp.push(0);
        assert_eq!(probe_bytes(&webp).reason, Some("invalid_image"));

        let mut heif = Vec::new();
        heif.extend_from_slice(&16u32.to_be_bytes());
        heif.extend_from_slice(b"ftyp");
        heif.extend_from_slice(b"heic");
        heif.extend_from_slice(&[0u8; 4]);
        heif.extend_from_slice(&boxed(b"meta", &[]));
        heif.extend_from_slice(&boxed(b"mdat", &[1, 2, 3]));
        assert_eq!(probe_bytes(&heif).state, LiveProbeState::Still);
        assert_eq!(probe_bytes(&heif[..heif.len() - 1]).reason, Some("invalid_image"));

        // BMP / TIFF 静态容器：完整 → still；截断/尾部不完整 → unknown。
        let mut bmp = Vec::new();
        bmp.extend_from_slice(b"BM");
        bmp.extend_from_slice(&58u32.to_le_bytes());
        bmp.extend_from_slice(&0u32.to_le_bytes());
        bmp.extend_from_slice(&54u32.to_le_bytes());
        bmp.extend_from_slice(&40u32.to_le_bytes());
        bmp.resize(58, 0);
        assert_eq!(probe_bytes(&bmp).state, LiveProbeState::Still);
        assert_eq!(probe_bytes(&bmp[..bmp.len() - 1]).reason, Some("invalid_image"));
        bmp.push(0);
        assert_eq!(probe_bytes(&bmp).reason, Some("invalid_image"));

        let mut tiff = b"II".to_vec();
        tiff.extend_from_slice(&42u16.to_le_bytes());
        tiff.extend_from_slice(&8u32.to_le_bytes());
        tiff.extend_from_slice(&0u16.to_le_bytes());
        tiff.extend_from_slice(&0u32.to_le_bytes());
        assert_eq!(probe_bytes(&tiff).state, LiveProbeState::Still);
        assert_eq!(probe_bytes(&tiff[..tiff.len() - 1]).reason, Some("invalid_image"));

        // 损坏/截断 JPEG、完整 JPEG 后带无法识别追加数据 → unknown。
        assert_eq!(
            probe_bytes(&jpeg[..jpeg.len() - 3]).reason,
            Some("invalid_jpeg")
        );
        let mut trailing = jpeg.clone();
        trailing.extend_from_slice(b"TRAILING-DATA");
        assert_eq!(probe_bytes(&trailing).reason, Some("unconfirmed_trailer"));
        // 空文件无法嗅探 → unknown(empty)；非空且无图片魔数的文档/文本 → not_image。
        assert_eq!(probe_bytes(b"").state, LiveProbeState::Unknown);
        assert_eq!(probe_bytes(b"").reason, Some("empty"));
        for doc in [
            b"%PDF-1.7\nfake pdf".as_slice(),
            b"PK\x03\x04zip".as_slice(),
            b"{\\rtf1 hello}".as_slice(),
            b"hello world".as_slice(),
            &[0u8; 16],
        ] {
            let probe = probe_bytes(doc);
            assert_eq!(probe.state, LiveProbeState::NotImage);
            assert!(probe.kind.is_none() && probe.reason.is_none());
        }
        assert_eq!(
            serde_json::to_value(probe_bytes(b"%PDF-1.7")).unwrap()["state"],
            "not_image",
            "not_image 必须按 snake_case 序列化"
        );

        // 路径输入只看内容不看扩展名：`.jfif`/无扩展名 Live 识别；JPEG 内容无扩展名是 still；
        // 文本即使叫 .jpg 也是 not_image；不存在 / 目录 / 空文件 / 超限 → unknown。
        let live_path = temp_file("probe-live", &live);
        let jfif_path = std::env::temp_dir().join(format!(
            "orbdrop-live-test-{}-probe-live.jfif",
            std::process::id()
        ));
        let noext_path = std::env::temp_dir().join(format!(
            "orbdrop-live-test-{}-probe-live-noext",
            std::process::id()
        ));
        let still_path = temp_file("probe-still", &jpeg);
        let fake_image = temp_file("probe-fake-image", b"%PDF-1.7 not an image");
        let empty_path = std::env::temp_dir().join(format!(
            "orbdrop-live-test-{}-probe-empty.bin",
            std::process::id()
        ));
        std::fs::write(&jfif_path, &live).unwrap();
        std::fs::write(&noext_path, &live).unwrap();
        std::fs::write(&empty_path, b"").unwrap();
        let missing = std::env::temp_dir().join(format!(
            "orbdrop-live-probe-missing-{}.jpg",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&missing);
        assert_eq!(probe_path(&live_path).state, LiveProbeState::Live);
        assert_eq!(probe_path(&jfif_path).state, LiveProbeState::Live);
        assert_eq!(probe_path(&noext_path).state, LiveProbeState::Live);
        assert_eq!(probe_path(&still_path).state, LiveProbeState::Still);
        assert_eq!(
            probe_path(&fake_image).state,
            LiveProbeState::NotImage,
            "内容不是图片时不能因为扩展名当图片"
        );
        assert_eq!(probe_path(&empty_path).state, LiveProbeState::Unknown);
        assert_eq!(probe_path(&empty_path).reason, Some("empty"));
        let probe = probe_path(&missing);
        assert_eq!(probe.state, LiveProbeState::Unknown);
        assert_eq!(probe.reason, Some("not_found"));
        let probe = probe_path(&std::env::temp_dir());
        assert_eq!(probe.state, LiveProbeState::Unknown);
        assert_eq!(probe.reason, Some("not_file"));
        let probe = probe_path_with_limit(&live_path, 8);
        assert_eq!(probe.state, LiveProbeState::Unknown);
        assert_eq!(probe.reason, Some("too_large"));

        let _ = std::fs::remove_file(&live_path);
        let _ = std::fs::remove_file(&jfif_path);
        let _ = std::fs::remove_file(&noext_path);
        let _ = std::fs::remove_file(&still_path);
        let _ = std::fs::remove_file(&fake_image);
        let _ = std::fs::remove_file(&empty_path);
    }

    fn heic_container(
        major: &[u8; 4],
        compatible: &[&[u8; 4]],
        boxes: &[Vec<u8>],
    ) -> Vec<u8> {
        let mut ftyp_body = major.to_vec();
        ftyp_body.extend_from_slice(&0u32.to_be_bytes());
        for brand in compatible {
            ftyp_body.extend_from_slice(*brand);
        }
        let mut out = boxed(b"ftyp", &ftyp_body);
        for b in boxes {
            out.extend_from_slice(b);
        }
        out
    }

    fn ext_boxed(typ: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&1u32.to_be_bytes());
        out.extend_from_slice(typ);
        out.extend_from_slice(&((16 + body.len()) as u64).to_be_bytes());
        out.extend_from_slice(body);
        out
    }

    /// 扩展长度（size32==1，16 字节头）`ftyp` 的 HEIC/AVIF 容器。
    fn heic_container_ext_ftyp(
        major: &[u8; 4],
        compatible: &[&[u8; 4]],
        boxes: &[Vec<u8>],
    ) -> Vec<u8> {
        let mut ftyp_body = major.to_vec();
        ftyp_body.extend_from_slice(&0u32.to_be_bytes());
        for brand in compatible {
            ftyp_body.extend_from_slice(*brand);
        }
        let mut out = ext_boxed(b"ftyp", &ftyp_body);
        for b in boxes {
            out.extend_from_slice(b);
        }
        out
    }

    /// P0-NEW-01：静态 HEIC/AVIF（含扩展长度 ftyp）仍判 still；任何带动态媒体容器/多 meta/
    /// 多 mdat/未知顶层盒/序列品牌（hevc/hevx/msf1/avis）的结构都保守归 unknown，
    /// `prepare_static_path` 拒绝生成静态发送副本。
    #[test]
    fn iso_still_whitelist_rejects_dynamic_heic_and_avif_containers() {
        let meta = boxed(b"meta", &[0u8; 8]);
        let mdat = boxed(b"mdat", &[1, 2, 3]);
        let static_heic = heic_container(b"heic", &[], &[meta.clone(), mdat.clone()]);
        assert_eq!(probe_bytes(&static_heic).state, LiveProbeState::Still);
        let static_avif = heic_container(b"avif", &[b"mif1", b"miaf"], &[
            boxed(b"meta", &[0u8; 8]),
            boxed(b"free", &[0u8; 4]),
            boxed(b"mdat", &[1, 2, 3]),
            boxed(b"skip", &[]),
        ]);
        assert_eq!(probe_bytes(&static_avif).state, LiveProbeState::Still);

        let dynamic_cases: Vec<(&str, Vec<u8>)> = vec![
            (
                "ftyp+meta+mdat+mpvd",
                heic_container(
                    b"heic",
                    &[],
                    &[meta.clone(), mdat.clone(), boxed(b"mpvd", &[0u8; 4])],
                ),
            ),
            (
                "额外媒体容器 moov",
                heic_container(
                    b"heic",
                    &[],
                    &[meta.clone(), mdat.clone(), boxed(b"moov", &[0u8; 4])],
                ),
            ),
            (
                "额外媒体分片 moof",
                heic_container(
                    b"heic",
                    &[],
                    &[
                        meta.clone(),
                        boxed(b"moof", &[0u8; 4]),
                        mdat.clone(),
                    ],
                ),
            ),
            (
                "多个 meta",
                heic_container(
                    b"avif",
                    &[],
                    &[meta.clone(), meta.clone(), mdat.clone()],
                ),
            ),
            (
                "多个 mdat",
                heic_container(
                    b"heic",
                    &[],
                    &[meta.clone(), mdat.clone(), boxed(b"mdat", &[4, 5])],
                ),
            ),
            (
                "空 mdat",
                heic_container(b"heic", &[], &[meta.clone(), boxed(b"mdat", &[])]),
            ),
            (
                "未知顶层盒 uuid",
                heic_container(
                    b"heic",
                    &[],
                    &[meta.clone(), mdat.clone(), boxed(b"uuid", &[0u8; 16])],
                ),
            ),
            (
                "序列品牌 avis",
                heic_container(b"avis", &[], &[meta.clone(), mdat.clone()]),
            ),
            (
                "兼容品牌含 avis",
                heic_container(
                    b"heic",
                    &[b"avis"],
                    &[meta.clone(), mdat.clone()],
                ),
            ),
        ];
        for (label, bytes) in dynamic_cases {
            let probe = probe_bytes(&bytes);
            assert_eq!(
                probe.state,
                LiveProbeState::Unknown,
                "{label} 不能判 still，必须是 unknown"
            );
            assert_eq!(probe.reason, Some("invalid_image"), "{label}");
        }

        // P0-NEW-01 五次复核：序列/多帧品牌（major 或 compatible，含 hevc/hevx/msf1/avis）
        // 一律不在静态白名单内；文件头嗅探仍必须把它们归图片候选而不是 not_image。
        let sequence_cases: Vec<(&str, [u8; 4], Vec<[u8; 4]>)> = vec![
            ("hevc major", *b"hevc", vec![]),
            ("hevx major", *b"hevx", vec![]),
            ("msf1 major", *b"msf1", vec![]),
            ("avis major", *b"avis", vec![]),
            ("compatible hevc", *b"heic", vec![*b"hevc"]),
            ("compatible hevx", *b"heic", vec![*b"hevx"]),
            ("compatible msf1", *b"heic", vec![*b"msf1"]),
            ("compatible avis", *b"heic", vec![*b"avis"]),
        ];
        for (label, major, compatible) in &sequence_cases {
            let compat: Vec<&[u8; 4]> = compatible.iter().collect();
            let bytes = heic_container(major, &compat, &[meta.clone(), mdat.clone()]);
            let probe = probe_bytes(&bytes);
            assert_eq!(probe.state, LiveProbeState::Unknown, "{label}");
            assert_eq!(probe.reason, Some("invalid_image"), "{label}");
            assert_eq!(
                classify_header(&bytes),
                HeaderProbe::Candidate,
                "{label} 必须仍是图片候选"
            );
        }

        // 扩展长度 ftyp（size32==1，16 字节头）：静态 HEIC/AVIF（含 free/skip）仍判 still，
        // 暂存扩展名按实际 header 之后的品牌判定。
        let ext_static_heic = heic_container_ext_ftyp(
            b"heic",
            &[],
            &[
                boxed(b"meta", &[0u8; 8]),
                boxed(b"free", &[0u8; 4]),
                boxed(b"mdat", &[1, 2, 3]),
                boxed(b"skip", &[]),
            ],
        );
        assert_eq!(probe_bytes(&ext_static_heic).state, LiveProbeState::Still);
        assert_eq!(classify_header(&ext_static_heic), HeaderProbe::Candidate);
        let ext_static_avif = heic_container_ext_ftyp(
            b"avif",
            &[b"mif1", b"miaf"],
            &[boxed(b"meta", &[0u8; 8]), boxed(b"mdat", &[1, 2, 3])],
        );
        assert_eq!(probe_bytes(&ext_static_avif).state, LiveProbeState::Still);
        assert_eq!(classify_header(&ext_static_avif), HeaderProbe::Candidate);

        // 普通头 + 扩展长度 mpvd / 扩展头 + 普通或扩展 mpvd / 扩展头 + 额外容器：unknown。
        let mixed_dynamic_cases: Vec<(&str, Vec<u8>)> = vec![
            (
                "正常 ftyp + 扩展长度 mpvd",
                heic_container(
                    b"heic",
                    &[],
                    &[
                        meta.clone(),
                        mdat.clone(),
                        ext_boxed(b"mpvd", &[0u8; 4]),
                    ],
                ),
            ),
            (
                "扩展 ftyp + 普通 mpvd",
                heic_container_ext_ftyp(
                    b"heic",
                    &[],
                    &[meta.clone(), mdat.clone(), boxed(b"mpvd", &[0u8; 4])],
                ),
            ),
            (
                "扩展 ftyp + 扩展长度 mpvd",
                heic_container_ext_ftyp(
                    b"heic",
                    &[],
                    &[meta.clone(), mdat.clone(), ext_boxed(b"mpvd", &[0u8; 4])],
                ),
            ),
            (
                "扩展 ftyp + 额外 moov",
                heic_container_ext_ftyp(
                    b"avif",
                    &[b"mif1"],
                    &[meta.clone(), mdat.clone(), boxed(b"moov", &[0u8; 4])],
                ),
            ),
            (
                "扩展 ftyp + 多 mdat",
                heic_container_ext_ftyp(
                    b"heic",
                    &[],
                    &[meta.clone(), mdat.clone(), boxed(b"mdat", &[4, 5])],
                ),
            ),
        ];
        for (label, bytes) in &mixed_dynamic_cases {
            let probe = probe_bytes(bytes);
            assert_eq!(probe.state, LiveProbeState::Unknown, "{label}");
            assert_eq!(probe.reason, Some("invalid_image"), "{label}");
            assert_eq!(classify_header(bytes), HeaderProbe::Candidate, "{label}");
        }

        // 扩展头被截断/边界无法确定：文件头嗅探必须进候选，完整探测归 unknown。
        let truncated_ext_ftyp: &[u8] = &[0, 0, 0, 1, b'f', b't', b'y', b'p', 0, 0, 0, 0];
        assert_eq!(
            classify_header(truncated_ext_ftyp),
            HeaderProbe::Candidate
        );
        assert_eq!(
            probe_bytes(truncated_ext_ftyp).state,
            LiveProbeState::Unknown
        );
        // 普通 MP4（ftyp isom）仍然不是图片候选。
        assert_eq!(probe_bytes(&ftyp_box()).state, LiveProbeState::NotImage);
        assert_eq!(classify_header(&ftyp_box()), HeaderProbe::NotImage);

        // 扩展头静态 HEIC/AVIF prepare 通过且保留原字节/正确扩展名；扩展头动态容器与序列
        // 品牌 prepare 明确拒绝。
        let ext_still_path = temp_file("prepare-heic-ext-still", &ext_static_heic);
        assert_eq!(
            sniff_header_path(&ext_still_path),
            HeaderProbe::Candidate
        );
        let prepared =
            prepare_static_path(&ext_still_path).expect("扩展头静态 HEIC 应可原样拷贝");
        assert_eq!(prepared.ext, "heic");
        assert_eq!(prepared.bytes, ext_static_heic);
        let ext_avif_path = temp_file("prepare-avif-ext-still", &ext_static_avif);
        let prepared =
            prepare_static_path(&ext_avif_path).expect("扩展头静态 AVIF 应可原样拷贝");
        assert_eq!(prepared.ext, "avif");
        assert_eq!(prepared.bytes, ext_static_avif);
        let ext_dyn_path = temp_file(
            "prepare-heic-ext-dynamic",
            &mixed_dynamic_cases[1].1,
        );
        let err = prepare_static_path(&ext_dyn_path).unwrap_err();
        assert!(err.contains("无法确认"), "{err}");
        let seq_path = temp_file(
            "prepare-hevc-sequence",
            &heic_container(b"hevc", &[], &[meta.clone(), mdat.clone()]),
        );
        let err = prepare_static_path(&seq_path).unwrap_err();
        assert!(err.contains("无法确认"), "{err}");
        let _ = std::fs::remove_file(&ext_still_path);
        let _ = std::fs::remove_file(&ext_avif_path);
        let _ = std::fs::remove_file(&ext_dyn_path);
        let _ = std::fs::remove_file(&seq_path);

        // 正常静态 HEIC 生成暂存副本通过；动态容器 prepare 显式拒绝。
        let still_path = temp_file("prepare-heic-still", &static_heic);
        let prepared = prepare_static_path(&still_path).expect("静态 HEIC 应可原样拷贝");
        assert_eq!(prepared.ext, "heic");
        assert_eq!(prepared.bytes, static_heic);
        let dynamic = heic_container(
            b"heic",
            &[],
            &[meta, mdat, boxed(b"mpvd", &[0u8; 4])],
        );
        let dyn_path = temp_file("prepare-heic-dynamic", &dynamic);
        let err = prepare_static_path(&dyn_path).unwrap_err();
        assert!(err.contains("无法确认"), "{err}");
        let _ = std::fs::remove_file(&still_path);
        let _ = std::fs::remove_file(&dyn_path);
    }

    /// P1-NEW-01：文件头嗅探判定非图片不读整份、不受 256MiB 上限限制；图片候选超限仍 too_large；
    /// OrbDrop 封装的图片仍按解封装后的内容探测。
    #[test]
    fn bounded_header_sniff_classifies_large_docs_and_limits_image_candidates() {
        let dir = crate::test_support::TestDir::new("live_header_sniff");

        let huge_doc = dir.join("huge.zip");
        {
            use std::io::Write;
            let mut f = std::fs::File::create(&huge_doc).unwrap();
            f.write_all(b"PK\x03\x04").unwrap();
            f.set_len(MAX_PROBE_BYTES + 1024 * 1024).unwrap();
        }
        assert_eq!(sniff_header_path(&huge_doc), HeaderProbe::NotImage);
        let probe = probe_path(&huge_doc);
        assert_eq!(probe.state, LiveProbeState::NotImage);
        assert!(probe.reason.is_none());

        let huge_img = dir.join("huge.jpg");
        {
            use std::io::Write;
            let mut f = std::fs::File::create(&huge_img).unwrap();
            f.write_all(&[0xFF, 0xD8, 0xFF, 0xE0]).unwrap();
            f.set_len(MAX_PROBE_BYTES + 1024 * 1024).unwrap();
        }
        assert_eq!(sniff_header_path(&huge_img), HeaderProbe::Candidate);
        let probe = probe_path(&huge_img);
        assert_eq!(probe.state, LiveProbeState::Unknown);
        assert_eq!(probe.reason, Some("too_large"));

        // 小文件按魔数分类：文档 not_image、空文件 unknown、封装图片仍能解出 still。
        let doc = dir.join("doc.pdf");
        std::fs::write(&doc, b"%PDF-1.7\n").unwrap();
        assert_eq!(probe_path(&doc).state, LiveProbeState::NotImage);
        let empty = dir.join("empty.bin");
        std::fs::write(&empty, b"").unwrap();
        assert_eq!(sniff_header_path(&empty), HeaderProbe::Unknown("empty"));
        assert_eq!(probe_path(&empty).state, LiveProbeState::Unknown);
        let (jpeg, _) = jpeg_parts(EXIF, None);
        let enveloped = dir.join("enveloped.bin");
        std::fs::write(&enveloped, crate::envelope::encode("jpg", &jpeg)).unwrap();
        assert_eq!(sniff_header_path(&enveloped), HeaderProbe::Candidate);
        assert_eq!(probe_path(&enveloped).state, LiveProbeState::Still);
    }

    fn hdlr_box(handler: &[u8; 4]) -> Vec<u8> {
        let mut body = vec![0u8; 24];
        body[8..12].copy_from_slice(handler);
        boxed(b"hdlr", &body)
    }

    fn sample_track(
        track_id: u32,
        handler: &[u8; 4],
        with_stbl: bool,
        with_stsd: bool,
        samples: u32,
    ) -> Vec<u8> {
        let mut mdia_children = vec![hdlr_box(handler), boxed(b"mdhd", &[0u8; 24])];
        if with_stbl {
            let mut stbl_children = Vec::new();
            if with_stsd {
                let mut stsd_body = vec![0u8; 4];
                stsd_body.extend_from_slice(&1u32.to_be_bytes());
                stsd_body.extend_from_slice(&boxed(b"avc1", &[0u8; 16]));
                stbl_children.push(boxed(b"stsd", &stsd_body));
            }
            let mut stsz_body = vec![0u8; 4];
            stsz_body.extend_from_slice(&4u32.to_be_bytes());
            stsz_body.extend_from_slice(&samples.to_be_bytes());
            stbl_children.push(boxed(b"stsz", &stsz_body));
            mdia_children.push(boxed(b"minf", &boxed(b"stbl", &stbl_children.concat())));
        }
        let mdia = boxed(b"mdia", &mdia_children.concat());
        boxed(b"trak", &[tkhd_box(track_id), mdia].concat())
    }

    fn moov_with_tracks(tracks: &[(u32, Vec<u8>)], mvex: bool) -> Vec<u8> {
        let mut children = vec![boxed(b"mvhd", &[0u8; 100])];
        for (_, trak) in tracks {
            children.push(trak.clone());
        }
        if mvex {
            let mut trex_boxes = Vec::new();
            for (track_id, _) in tracks {
                let mut trex = vec![0u8; 24];
                trex[4..8].copy_from_slice(&track_id.to_be_bytes());
                trex_boxes.push(boxed(b"trex", &trex));
            }
            children.push(boxed(b"mvex", &trex_boxes.concat()));
        }
        boxed(b"moov", &children.concat())
    }

    fn ftyp_box() -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&16u32.to_be_bytes());
        out.extend_from_slice(b"ftyp");
        out.extend_from_slice(b"isom");
        out.extend_from_slice(&0u32.to_be_bytes());
        out
    }

    fn traf_box(track_id: u32, with_samples: bool) -> Vec<u8> {
        let mut tfhd_body = vec![0u8; 8];
        tfhd_body[4..8].copy_from_slice(&track_id.to_be_bytes());
        let tfhd = boxed(b"tfhd", &tfhd_body);
        let count = if with_samples { 1u32 } else { 0u32 };
        let mut trun_body = vec![0x00, 0x00, 0x02, 0x00];
        trun_body.extend_from_slice(&count.to_be_bytes());
        if with_samples {
            trun_body.extend_from_slice(&4u32.to_be_bytes());
        }
        boxed(b"traf", &[tfhd, boxed(b"trun", &trun_body)].concat())
    }

    fn moof_with_trafs(trafs: &[Vec<u8>]) -> Vec<u8> {
        boxed(b"moof", &trafs.concat())
    }

    fn moof_box(track_id: u32, with_samples: bool) -> Vec<u8> {
        moof_with_trafs(&[traf_box(track_id, with_samples)])
    }

    fn mp4_with_trailing(moov: &[u8], extra: &[u8]) -> Vec<u8> {
        let mut out = ftyp_box();
        out.extend_from_slice(moov);
        out.extend_from_slice(&((8 + 16) as u32).to_be_bytes());
        out.extend_from_slice(b"mdat");
        out.extend_from_slice(&[0x33; 16]);
        out.extend_from_slice(extra);
        out
    }

    fn fragmented_mp4(moov: &[u8], moof: &[u8]) -> Vec<u8> {
        let mut out = ftyp_box();
        out.extend_from_slice(moov);
        out.extend_from_slice(moof);
        out.extend_from_slice(&((8 + 16) as u32).to_be_bytes());
        out.extend_from_slice(b"mdat");
        out.extend_from_slice(&[0x33; 16]);
        out
    }

    #[test]
    fn strict_mp4_requires_video_track_and_sample_structure() {
        let (jpeg, _) = jpeg_parts(EXIF, None);
        let wrap = |video: Vec<u8>| {
            let mut f = jpeg.clone();
            f.extend_from_slice(&video);
            f
        };

        // 合法常规 MP4（视频轨 + 非空 stsd + stsz 有样本）。
        let good = wrap(mp4_with_trailing(
            &moov_with_tracks(&[(1, sample_track(1, b"vide", true, true, 1))], false),
            &[],
        ));
        assert!(inspect_strict(&good).is_some());

        // 只有 hdlr=vide，缺 stsd / 缺 minf+stbl：探测仍宽容，严格拒绝。
        let no_stsd = wrap(mp4_with_trailing(
            &moov_with_tracks(&[(1, sample_track(1, b"vide", true, false, 1))], false),
            &[],
        ));
        assert!(inspect(&no_stsd).is_some());
        assert!(inspect_strict(&no_stsd).is_none());

        let no_stbl = wrap(mp4_with_trailing(
            &moov_with_tracks(&[(1, sample_track(1, b"vide", false, false, 0))], false),
            &[],
        ));
        assert!(inspect(&no_stbl).is_some());
        assert!(inspect_strict(&no_stbl).is_none());

        // 常规视频轨但样本表为空（非分片）→ 严格拒绝。
        let zero_samples = wrap(mp4_with_trailing(
            &moov_with_tracks(&[(1, sample_track(1, b"vide", true, true, 0))], false),
            &[],
        ));
        assert!(inspect_strict(&zero_samples).is_none());

        // tkhd.track_ID 为 0（占位/无法关联）→ 严格拒绝。
        let mut bad_tkhd_body = vec![0u8; 20];
        bad_tkhd_body[12..16].copy_from_slice(&0u32.to_be_bytes());
        // 直接构造带 0 track_ID 的视频轨。
        let zero_tkhd_trak = {
            let mut hdlr_body = vec![0u8; 24];
            hdlr_body[8..12].copy_from_slice(b"vide");
            let mut stsd_body = vec![0u8; 4];
            stsd_body.extend_from_slice(&1u32.to_be_bytes());
            stsd_body.extend_from_slice(&boxed(b"avc1", &[0u8; 16]));
            let mut stsz_body = vec![0u8; 4];
            stsz_body.extend_from_slice(&4u32.to_be_bytes());
            stsz_body.extend_from_slice(&1u32.to_be_bytes());
            let stbl = boxed(
                b"stbl",
                &[boxed(b"stsd", &stsd_body), boxed(b"stsz", &stsz_body)].concat(),
            );
            let mdia = boxed(
                b"mdia",
                &[
                    boxed(b"hdlr", &hdlr_body),
                    boxed(b"mdhd", &[0u8; 24]),
                    boxed(b"minf", &stbl),
                ]
                .concat(),
            );
            boxed(
                b"trak",
                &[boxed(b"tkhd", &bad_tkhd_body), mdia].concat(),
            )
        };
        let zero_tkhd = wrap(mp4_with_trailing(
            &moov_with_tracks(&[(0, zero_tkhd_trak)], false),
            &[],
        ));
        assert!(inspect_strict(&zero_tkhd).is_none(), "track_ID=0 不能关联样本");

        // 分片 MP4：音频分片即使有 mvex + moof 也因无 vide 轨被拒绝；无轨分片同样拒绝。
        let audio_frag = wrap(fragmented_mp4(
            &moov_with_tracks(&[(1, sample_track(1, b"soun", true, true, 0))], true),
            &moof_box(1, true),
        ));
        assert!(inspect(&audio_frag).is_some());
        assert!(inspect_strict(&audio_frag).is_none());
        assert!(
            crate::live_convert::convert_bytes(
                &audio_frag,
                crate::live_convert::Target::Google
            )
            .is_err(),
            "音频分片容器不能转换成 Motion Photo"
        );

        let no_track_frag = wrap(fragmented_mp4(
            &moov_with_tracks(&[], true),
            &moof_box(1, true),
        ));
        assert!(inspect_strict(&no_track_frag).is_none());

        // 合法分片：视频轨 ID 与 trex/tfhd 一致 + moof(traf/tfhd+trun 有样本) + mdat。
        let good_frag = wrap(fragmented_mp4(
            &moov_with_tracks(&[(2, sample_track(2, b"vide", true, true, 0))], true),
            &moof_box(2, true),
        ));
        assert!(inspect_strict(&good_frag).is_some());

        // 有 mvex 但无 moof / trun 样本数为 0 → 严格拒绝。
        let no_moof = wrap(mp4_with_trailing(
            &moov_with_tracks(&[(2, sample_track(2, b"vide", true, true, 0))], true),
            &[],
        ));
        assert!(inspect_strict(&no_moof).is_none());
        let empty_trun = wrap(fragmented_mp4(
            &moov_with_tracks(&[(2, sample_track(2, b"vide", true, true, 0))], true),
            &moof_box(2, false),
        ));
        assert!(inspect_strict(&empty_trun).is_none());

        // 音频轨 + 视频轨分片：视频轨（ID 3）带样本即可。
        let av_frag = wrap(fragmented_mp4(
            &moov_with_tracks(
                &[
                    (1, sample_track(1, b"soun", true, true, 0)),
                    (3, sample_track(3, b"vide", true, true, 0)),
                ],
                true,
            ),
            &moof_box(3, true),
        ));
        assert!(inspect_strict(&av_frag).is_some());

        // 音视频混合轨，但 moof 只有音频分片样本：媒体样本没有视频轨 → 严格拒绝。
        let av_audio_only_frag = wrap(fragmented_mp4(
            &moov_with_tracks(
                &[
                    (1, sample_track(1, b"soun", true, true, 0)),
                    (3, sample_track(3, b"vide", true, true, 0)),
                ],
                true,
            ),
            &moof_box(1, true),
        ));
        assert!(inspect(&av_audio_only_frag).is_some());
        assert!(inspect_strict(&av_audio_only_frag).is_none());

        // 音视频混合轨 + 同一 moof 内音频/视频两个 traf：视频 traf 有样本 → 通过。
        let av_both_trafs = wrap(fragmented_mp4(
            &moov_with_tracks(
                &[
                    (1, sample_track(1, b"soun", true, true, 0)),
                    (3, sample_track(3, b"vide", true, true, 0)),
                ],
                true,
            ),
            &moof_with_trafs(&[traf_box(1, true), traf_box(3, true)]),
        ));
        assert!(inspect_strict(&av_both_trafs).is_some());

        // 同一 moof 里音频 traf 有样本、视频 traf sample_count=0 → 严格拒绝。
        let av_video_empty = wrap(fragmented_mp4(
            &moov_with_tracks(
                &[
                    (1, sample_track(1, b"soun", true, true, 0)),
                    (3, sample_track(3, b"vide", true, true, 0)),
                ],
                true,
            ),
            &moof_with_trafs(&[traf_box(1, true), traf_box(3, false)]),
        ));
        assert!(inspect_strict(&av_video_empty).is_none());

        // tfhd.track_ID 关联不到 moov/trex 的轨 → 严格拒绝。
        let unknown_track_frag = wrap(fragmented_mp4(
            &moov_with_tracks(&[(2, sample_track(2, b"vide", true, true, 0))], true),
            &moof_box(9, true),
        ));
        assert!(inspect_strict(&unknown_track_frag).is_none());

        // mvex/trex 只声明了音频轨 ID 1（视频轨 ID 2 无对应 trex）→ 严格拒绝。
        let mut trex_only_audio = ftyp_box();
        let mvhd = boxed(b"mvhd", &[0u8; 100]);
        let mut trex = vec![0u8; 24];
        trex[4..8].copy_from_slice(&1u32.to_be_bytes());
        let moov_m = boxed(
            b"moov",
            &[
                mvhd,
                sample_track(1, b"soun", true, true, 0),
                sample_track(2, b"vide", true, true, 0),
                boxed(b"mvex", &boxed(b"trex", &trex)),
            ]
            .concat(),
        );
        trex_only_audio.extend_from_slice(&moov_m);
        trex_only_audio.extend_from_slice(&moof_box(2, true));
        trex_only_audio.extend_from_slice(&((8 + 16) as u32).to_be_bytes());
        trex_only_audio.extend_from_slice(b"mdat");
        trex_only_audio.extend_from_slice(&[0x33; 16]);
        assert!(inspect_strict(&wrap(trex_only_audio)).is_none());

        // 有 moof 却没有 mvex 初始化段 → 严格拒绝。
        let moof_without_mvex = wrap(fragmented_mp4(
            &moov_with_tracks(&[(2, sample_track(2, b"vide", true, true, 0))], false),
            &moof_box(2, true),
        ));
        assert!(inspect_strict(&moof_without_mvex).is_none());
    }

    /// P1-NEW-05：严格 MP4 解析的轨道/分片/样本预算（海量重复 trex/trak/traf/trun 快速拒绝），
    /// 正常分片文件仍然通过。
    #[test]
    fn strict_mp4_budgets_reject_oversized_track_and_fragment_tables_fast() {
        let (jpeg, _) = jpeg_parts(EXIF, None);
        let wrap = |video: Vec<u8>| {
            let mut f = jpeg.clone();
            f.extend_from_slice(&video);
            f
        };
        let started = std::time::Instant::now();

        // 轨道数超预算（旧 Vec::contains 还是二次复杂度）。
        let tracks: Vec<(u32, Vec<u8>)> = (1..=(MAX_MP4_TRACKS as u32 + 1))
            .map(|id| (id, sample_track(id, b"vide", true, true, 1)))
            .collect();
        let many_tracks = wrap(mp4_with_trailing(
            &moov_with_tracks(&tracks, false),
            &[],
        ));
        assert!(
            inspect(&many_tracks).is_some(),
            "探测模式保持宽容"
        );
        assert!(inspect_strict(&many_tracks).is_none(), "轨道数超预算必须拒绝");

        // 海量重复 trex（旧实现逐一 Vec::contains 会退化成 O(n²)）：预算内快速返回。
        let mut many_trex = Vec::new();
        for _ in 0..5_000 {
            let mut trex = vec![0u8; 24];
            trex[4..8].copy_from_slice(&1u32.to_be_bytes());
            many_trex.extend_from_slice(&boxed(b"trex", &trex));
        }
        let moov_many_trex = boxed(
            b"moov",
            &[
                boxed(b"mvhd", &[0u8; 100]),
                sample_track(1, b"vide", true, true, 0),
                boxed(b"mvex", &many_trex),
            ]
            .concat(),
        );
        let file_many_trex = wrap(fragmented_mp4(&moov_many_trex, &moof_box(1, true)));
        assert!(inspect_strict(&file_many_trex).is_none());

        // P1-NEW-05 五次复核：多个 `mvex` 各自在单 mvex 预算内、但跨 mvex 累计超过
        // `trex` 总额度（track_ID 互不重复）也必须快速拒绝，不能逐个 mvex 重置预算。
        let mut many_mvex = Vec::new();
        for id in 1..=5_000u32 {
            let mut trex = vec![0u8; 24];
            trex[4..8].copy_from_slice(&id.to_be_bytes());
            many_mvex.push(boxed(b"mvex", &boxed(b"trex", &trex)));
        }
        let moov_many_mvex = boxed(
            b"moov",
            &[
                boxed(b"mvhd", &[0u8; 100]),
                sample_track(1, b"vide", true, true, 0),
                many_mvex.concat(),
            ]
            .concat(),
        );
        let file_many_mvex = wrap(fragmented_mp4(&moov_many_mvex, &moof_box(1, true)));
        assert!(
            inspect_strict(&file_many_mvex).is_none(),
            "多个 mvex 累计超 trex 预算必须拒绝"
        );

        // 单个 moof 的 traf 数超预算。
        let moov_good = moov_with_tracks(&[(1, sample_track(1, b"vide", true, true, 0))], true);
        let trafs: Vec<Vec<u8>> = (0..=MAX_MP4_TRAF_PER_MOOF)
            .map(|_| traf_box(1, true))
            .collect();
        let file_many_traf = wrap(fragmented_mp4(
            &moov_good,
            &moof_with_trafs(&trafs),
        ));
        assert!(inspect_strict(&file_many_traf).is_none());

        // 单个 traf 的 trun 数超预算。
        let mut tfhd_body = vec![0u8; 8];
        tfhd_body[4..8].copy_from_slice(&1u32.to_be_bytes());
        let mut trun_body = vec![0u8; 8];
        trun_body[4..8].copy_from_slice(&1u32.to_be_bytes());
        let mut truns = Vec::new();
        for _ in 0..=MAX_MP4_TRUN_PER_TRAF {
            truns.extend_from_slice(&boxed(b"trun", &trun_body));
        }
        let traf = boxed(
            b"traf",
            &[boxed(b"tfhd", &tfhd_body), truns].concat(),
        );
        let file_many_trun = wrap(fragmented_mp4(
            &moov_good,
            &moof_with_trafs(&[traf]),
        ));
        assert!(inspect_strict(&file_many_trun).is_none());

        // 单个 trun 声明 40 亿样本（无逐样本字段，盒体仅 16 字节）也必须拒绝。
        let mut huge_trun_body = vec![0u8; 8];
        huge_trun_body[4..8].copy_from_slice(&u32::MAX.to_be_bytes());
        let huge_traf = boxed(
            b"traf",
            &[
                boxed(b"tfhd", &tfhd_body),
                boxed(b"trun", &huge_trun_body),
            ]
            .concat(),
        );
        let file_huge_samples = wrap(fragmented_mp4(
            &moov_good,
            &moof_with_trafs(&[huge_traf]),
        ));
        assert!(inspect_strict(&file_huge_samples).is_none());

        assert!(
            started.elapsed() < std::time::Duration::from_secs(2),
            "预算拒绝必须快速返回，不能长时间占用解析并发闸"
        );

        // 正常分片 MP4 不受预算影响。
        let good_frag = wrap(fragmented_mp4(
            &moov_with_tracks(&[(2, sample_track(2, b"vide", true, true, 0))], true),
            &moof_box(2, true),
        ));
        assert!(inspect_strict(&good_frag).is_some());
    }

    #[test]
    fn unknown_tail_and_size_zero_mdat_stay_rejected_under_strict() {
        let (jpeg, _) = jpeg_parts(EXIF, None);
        let mut zero = jpeg.clone();
        zero.extend_from_slice(&ftyp_box());
        zero.extend_from_slice(&valid_moov());
        zero.extend_from_slice(&0u32.to_be_bytes());
        zero.extend_from_slice(b"mdat");
        zero.extend_from_slice(&[0x44; 48]);
        assert!(inspect(&zero).is_some(), "探测对 size=0 的 mdat 保持宽容");
        assert!(
            inspect_strict(&zero).is_none(),
            "严格模式拒绝无显式长度的末尾 mdat（边界无法独立确认）"
        );

        // size=0 mdat 把未知尾部一并吞进长度：严格拒绝。
        let mut zero_tail = zero.clone();
        zero_tail.extend_from_slice(b"UNKNOWN-TAIL");
        assert!(inspect(&zero_tail).is_some());
        assert!(inspect_strict(&zero_tail).is_none());

        // 显式长度 mdat + 未知尾部：探测能停在已知尾部前，严格拒绝。
        let mut explicit_tail = jpeg.clone();
        explicit_tail.extend_from_slice(&mp4(40));
        explicit_tail.extend_from_slice(b"UNKNOWN-TAIL");
        assert!(inspect(&explicit_tail).is_some());
        assert!(inspect_strict(&explicit_tail).is_none());
    }

    #[test]
    fn extended_xmp_live_previews_main_image_but_strict_static_send_rejects() {
        let video = mp4(40);
        let mut exif_payload = b"Exif\0\0".to_vec();
        exif_payload.extend_from_slice(EXIF);
        let xmp = br#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:GCamera="http://ns.google.com/photos/1.0/camera/" GCamera:MotionPhoto="1"/></rdf:RDF></x:xmpmeta>"#;
        let mut xmp_payload = XMP_HEADER.to_vec();
        xmp_payload.extend_from_slice(xmp);
        let mut ext_payload = XMP_EXTENDED_HEADER.to_vec();
        ext_payload.extend_from_slice(b"0123456789ABCDEF0123456789ABCDEF");
        ext_payload.extend_from_slice(&0u32.to_be_bytes());
        ext_payload.extend_from_slice(&0u32.to_be_bytes());
        ext_payload.extend_from_slice(b"<x:xmpmeta>MotionPhoto</x:xmpmeta>");
        let mut scan = segment(0xDA, &[0x01, 0x01, 0x00, 0x00, 0x3F, 0x00]);
        scan.extend_from_slice(&[0x12, 0x34, 0xFF, 0xD9]);

        let mut file = vec![0xFF, 0xD8];
        file.extend_from_slice(&segment(0xE0, b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0"));
        file.extend_from_slice(&segment(0xE1, &exif_payload));
        file.extend_from_slice(&segment(0xE1, &xmp_payload));
        file.extend_from_slice(&segment(0xE1, &ext_payload));
        file.extend_from_slice(&scan);
        let mut live = file.clone();
        live.extend_from_slice(&video);
        let info = inspect(&live).expect("扩展 XMP Live 应可识别");
        assert_eq!(info.video_len, video.len());

        let err = extract_static_bytes(&live).unwrap_err();
        assert!(err.contains("扩展 XMP"), "{err}");
        let path = temp_file("extended-xmp", &live);
        let err = extract_static_path(&path).unwrap_err();
        assert!(err.contains("扩展 XMP"), "{err}");
        assert_eq!(probe_path(&path).state, LiveProbeState::Live);

        // 本地预览：只读回退为完整 SOI..EOI 主图（不改写元数据、不拆块），可正常返回 data URL。
        let still = still_data_url(&path).expect("扩展 XMP Live 仍能预览主图");
        let b64 = still
            .strip_prefix("data:image/jpeg;base64,")
            .expect("预览应为 JPEG data URL");
        let preview = base64::engine::general_purpose::STANDARD
            .decode(b64)
            .expect("预览 base64 可解码");
        assert_eq!(preview, file, "预览回退是原 SOI..EOI 主图字节");
        assert_eq!(&preview[..2], &[0xFF, 0xD8]);
        assert_eq!(&preview[preview.len() - 2..], &[0xFF, 0xD9]);
        assert!(preview
            .windows(XMP_EXTENDED_HEADER.len())
            .any(|w| w == XMP_EXTENDED_HEADER));

        // 追加 MP4 仍可取（查看器播放通道不受扩展 XMP 影响）。
        let play = video_data_url(&path).expect("扩展 XMP Live 仍可取追加视频");
        let play_b64 = play
            .strip_prefix("data:video/mp4;base64,")
            .expect("视频 data URL");
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(play_b64)
                .unwrap(),
            video
        );

        // 静态发送提取仍严格 Err（不产缺块文件）。
        let err = prepare_static_path(&path).unwrap_err();
        assert!(err.contains("扩展 XMP"), "{err}");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn prepare_static_copies_still_and_extracts_live_from_one_read() {
        // 普通静态图：原始字节原样拷贝、不转码、source_live=false。
        let (jpeg, _) = jpeg_parts(EXIF, None);
        let still_path = temp_file("prepare-still", &jpeg);
        let prepared = prepare_static_path(&still_path).expect("静态图应直接拷贝");
        assert!(!prepared.source_live);
        assert_eq!(prepared.ext, "jpg");
        assert_eq!(prepared.bytes, jpeg);

        // 静态 PNG：按内容决定扩展名。
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend_from_slice(&13u32.to_be_bytes());
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&[0u8; 13]);
        png.extend_from_slice(&[0u8; 4]);
        png.extend_from_slice(&0u32.to_be_bytes());
        png.extend_from_slice(b"IEND");
        png.extend_from_slice(&[0u8; 4]);
        let png_path = temp_file("prepare-png", &png);
        let prepared = prepare_static_path(&png_path).expect("PNG 应直接拷贝");
        assert!(!prepared.source_live);
        assert_eq!(prepared.ext, "png");
        assert_eq!(prepared.bytes, png);

        // Live：一次读取后按严格规则提取静态主图（无追加 MP4 / 无动态 XMP）。
        let video = mp4(40);
        let xmp = r#"<rdf:Description GCamera:MicroVideo="1" />"#;
        let (jpeg_live, static_img) = jpeg_parts(EXIF, Some(xmp));
        let mut live = jpeg_live.clone();
        live.extend_from_slice(&video);
        let live_path = temp_file("prepare-live", &live);
        let prepared = prepare_static_path(&live_path).expect("Live 应提取静态主图");
        assert!(prepared.source_live);
        assert_eq!(prepared.ext, "jpg");
        assert_eq!(prepared.bytes, static_img);
        assert!(!prepared.bytes.windows(4).any(|w| w == b"ftyp"));
        assert!(!prepared
            .bytes
            .windows(b"MicroVideo".len())
            .any(|w| w == b"MicroVideo"));

        // TOCTOU：同一路径先探测为 still，随后被替换为 Live；prepare 必须重新读盘并提取静态主图，
        // 绝不返回原路径或未经确认的字节。
        let race_path = temp_file("prepare-race", &jpeg);
        let first = prepare_static_path(&race_path).expect("初始 still");
        assert!(!first.source_live);
        std::fs::write(&race_path, &live).unwrap();
        let second = prepare_static_path(&race_path).expect("替换为 Live 后应提取静态主图");
        assert!(second.source_live);
        assert_eq!(second.bytes, static_img);
        assert_ne!(second.bytes, live);

        // 普通文档 / 损坏未知 / 读不到 / 目录 / 空文件 / 扩展 XMP Live → 明确 Err。
        let doc_path = temp_file("prepare-doc", b"%PDF-1.7 document");
        let err = prepare_static_path(&doc_path).unwrap_err();
        assert!(err.contains("不是图片文件"), "{err}");
        let truncated_path = temp_file("prepare-trunc", &live[..live.len() - 8]);
        let err = prepare_static_path(&truncated_path).unwrap_err();
        assert!(err.contains("无法确认"), "{err}");
        let missing = std::env::temp_dir().join(format!(
            "orbdrop-live-missing-prepare-{}.jpg",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&missing);
        let err = prepare_static_path(&missing).unwrap_err();
        assert!(err.contains("读不到"), "{err}");
        let err = prepare_static_path(&std::env::temp_dir()).unwrap_err();
        assert!(err.contains("不是文件"), "{err}");
        let empty_path = temp_file("prepare-empty", b"");
        let err = prepare_static_path(&empty_path).unwrap_err();
        assert!(err.contains("无法确认") && err.contains("empty"), "{err}");

        let _ = std::fs::remove_file(&still_path);
        let _ = std::fs::remove_file(&png_path);
        let _ = std::fs::remove_file(&live_path);
        let _ = std::fs::remove_file(&race_path);
        let _ = std::fs::remove_file(&doc_path);
        let _ = std::fs::remove_file(&truncated_path);
        let _ = std::fs::remove_file(&empty_path);
    }

    /// P1-NEW-03：静态暂存（`live_prepare_static` / `live_extract_static`）共用 push_paths
    /// 的发送源限制：链接、自家数据目录、镜像目录拒绝；正常用户路径通过。
    #[test]
    fn static_staging_shares_push_source_restrictions() {
        let dir = crate::test_support::TestDir::new("live_source_guard");
        let (jpeg, _) = jpeg_parts(EXIF, None);
        let ok = dir.join("ok.jpg");
        std::fs::write(&ok, &jpeg).unwrap();
        assert!(prepare_static_path(&ok).is_ok());

        let link = dir.join("link");
        let target_dir = dir.join("target_dir");
        std::fs::create_dir_all(&target_dir).unwrap();
        #[cfg(unix)]
        {
            let target_file = dir.join("linked.jpg");
            std::fs::write(&target_file, &jpeg).unwrap();
            if std::os::unix::fs::symlink(&target_file, &link).is_ok() {
                let err = prepare_static_path(&link).unwrap_err();
                assert!(err.contains("链接"), "{err}");
                let err = extract_static_path(&link).unwrap_err();
                assert!(err.contains("链接"), "{err}");
            }
        }
        #[cfg(windows)]
        {
            if crate::unsendable::make_link_for_test(&link, &target_dir) {
                let err = prepare_static_path(&link).unwrap_err();
                assert!(err.contains("链接"), "{err}");
                let err = extract_static_path(&link).unwrap_err();
                assert!(err.contains("链接"), "{err}");
            }
        }

        // 数据目录 / 镜像目录：用注入根验证同一判定（生产入口传真实 data_dir/mirror 根）。
        let data_root = dir.join("data");
        let mirror_root = dir.join("mirror");
        let in_data = data_root.join("credentials.dat");
        let in_mirror = mirror_root.join("peer").join("a.jpg");
        std::fs::create_dir_all(in_data.parent().unwrap()).unwrap();
        std::fs::create_dir_all(in_mirror.parent().unwrap()).unwrap();
        std::fs::write(&in_data, b"secret").unwrap();
        std::fs::write(&in_mirror, &jpeg).unwrap();
        let err = crate::transfer::check_send_source_path_with(&in_data, &data_root, &mirror_root)
            .unwrap_err();
        assert!(err.contains("数据目录"), "{err}");
        let err = crate::transfer::check_send_source_path_with(
            &in_mirror,
            &data_root,
            &mirror_root,
        )
        .unwrap_err();
        assert!(err.contains("镜像目录"), "{err}");
        assert!(
            crate::transfer::check_send_source_path_with(&ok, &data_root, &mirror_root).is_ok()
        );

        // P1-NEW-03 五次复核：父目录经符号链接/junction/路径别名指向数据目录或镜像目录时，
        // 源文件本身虽是普通文件、词法路径也不在受限目录下，实际规范路径复检仍必须拒绝。
        let parent_link_data = dir.join("link-to-data");
        let parent_link_mirror = dir.join("link-to-mirror");
        let linked_data = parent_link_data.join("credentials.dat");
        let linked_mirror_target = mirror_root.join("peer").join("b.jpg");
        std::fs::write(&linked_mirror_target, &jpeg).unwrap();
        let linked_mirror = parent_link_mirror.join("peer").join("b.jpg");
        if crate::unsendable::make_link_for_test(&parent_link_data, &data_root) {
            let err = crate::transfer::check_send_source_path_with(
                &linked_data,
                &data_root,
                &mirror_root,
            )
            .unwrap_err();
            assert!(err.contains("数据目录"), "{err}");
        } else {
            eprintln!("这台机器造不出目录链接，跳过父目录指向数据目录用例");
        }
        if crate::unsendable::make_link_for_test(&parent_link_mirror, &mirror_root) {
            let err = crate::transfer::check_send_source_path_with(
                &linked_mirror,
                &data_root,
                &mirror_root,
            )
            .unwrap_err();
            assert!(err.contains("镜像目录"), "{err}");
        } else {
            eprintln!("这台机器造不出目录链接，跳过父目录指向镜像目录用例");
        }

        // 父目录链接指向普通目录（不在受限目录下）：规范化后仍应通过，且后续读取走
        // 校验返回的规范路径。
        let normal_target = dir.join("normal-target");
        std::fs::create_dir_all(&normal_target).unwrap();
        std::fs::write(normal_target.join("good.jpg"), &jpeg).unwrap();
        let normal_link = dir.join("link-to-normal");
        if crate::unsendable::make_link_for_test(&normal_link, &normal_target) {
            let via_link = normal_link.join("good.jpg");
            assert!(
                crate::transfer::check_send_source_path_with(&via_link, &data_root, &mirror_root)
                    .is_ok()
            );
            let prepared = prepare_static_path(&via_link).expect("普通目录链接的源应可通过");
            assert_eq!(prepared.bytes, jpeg);
        }
    }

    /// 华为/荣耀部分机型在 JPEG EOI 与 MP4 之间插入非零私有元数据/对齐填充（不是紧贴 EOI），
    /// 文件末尾再带 60B `LIVE_<video_len+20>` 尾部：必须能正确识别、取出视频、剥离静态主图。
    #[test]
    fn huawei_live_with_metadata_gap_and_tail_is_detected() {
        let (jpeg, static_jpeg) = jpeg_parts(EXIF, None);
        let video = mp4(256);
        let mut file = jpeg.clone();
        // 非零填充，覆盖实际样张里 ~1.2KB 的私有段（不能只靠跳过 0 字节）。
        let gap = (0..1208usize)
            .map(|i| ((i * 37 + 11) % 251) as u8)
            .collect::<Vec<_>>();
        file.extend_from_slice(&gap);
        let video_start = file.len();
        file.extend_from_slice(&video);
        file.extend_from_slice(&huawei_tail(video.len() + 20));

        let info = inspect(&file).expect("华为带间隙与 LIVE_ 尾的实况应被识别");
        assert_eq!(info.video_offset, video_start);
        assert_eq!(info.video_len, video.len());
        assert_eq!(extract_video_bytes(&file).unwrap(), video.as_slice());
        assert_eq!(preview_still_bytes(&file).unwrap(), static_jpeg);
        assert!(inspect_strict(&file).is_some(), "合法 MP4 + 已知厂商尾应通过严格校验");

        // 没有尾部时也能在有界窗口内找到 ftyp 起点（兼容尾部缺失的变体）。
        let mut no_tail = jpeg.clone();
        no_tail.extend_from_slice(&gap);
        no_tail.extend_from_slice(&video);
        let info2 = inspect(&no_tail).expect("带间隙的追加 MP4 应被有界扫描识别");
        assert_eq!(info2.video_offset, video_start);
        assert_eq!(info2.video_len, video.len());

        // 实测华为样张：MP4 之后只有 40 字节（前 20 字节时间标签 + 后 20 字节 `LIVE_<视频长度>`），
        // mdat 到前 20 字节之前就结束；不能按固定 60 字节尾截断，否则会漏检。
        let mut tail40 = b"934:533             ".to_vec();
        let marker = format!("LIVE_{:<15}", video.len());
        tail40.extend_from_slice(&marker.as_bytes()[..20.min(marker.len())]);
        tail40.resize(40, b' ');
        assert_eq!(tail40.len(), 40);
        assert!(tail40[20..].starts_with(b"LIVE_"));
        let mut real_layout = jpeg;
        real_layout.extend_from_slice(&gap);
        real_layout.extend_from_slice(&video);
        real_layout.extend_from_slice(&tail40);
        let info3 = inspect(&real_layout).expect("华为 40 字节尾样张应被识别");
        assert_eq!(info3.video_offset, video_start);
        assert_eq!(info3.video_len, video.len());
        assert_eq!(extract_video_bytes(&real_layout).unwrap(), video.as_slice());
        assert_eq!(preview_still_bytes(&real_layout).unwrap(), static_jpeg);
        assert!(inspect_strict(&real_layout).is_some());
    }

    fn real_jpeg(width: u32, height: u32) -> Vec<u8> {
        let img = image::RgbImage::from_pixel(width, height, image::Rgb([120, 140, 160]));
        let mut out = Vec::new();
        let mut enc =
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 80);
        enc.encode(
            img.as_raw(),
            width,
            height,
            image::ExtendedColorType::Rgb8,
        )
        .unwrap();
        out
    }

    #[test]
    fn thumb_generates_small_live_thumb_and_marks_live() {
        let dir = crate::test_support::TestDir::new("live_thumb");
        let jpeg = real_jpeg(800, 600);
        let video = mp4(512);
        let mut live = jpeg.clone();
        live.extend_from_slice(&[0u8; 168]);
        live.extend_from_slice(&[0xAB; 240]);
        live.extend_from_slice(&video);
        live.extend_from_slice(&huawei_tail(video.len() + 20));

        let live_path = dir.join("live.jpg");
        std::fs::write(&live_path, &live).unwrap();
        let thumb = thumb_data_url(&live_path).expect("应生成实况缩略图");
        assert!(thumb.live);
        assert!(thumb.url.starts_with("data:image/jpeg;base64,"));
        let (_, b64) = thumb.url.split_once(',').unwrap();
        let bytes = base64::engine::general_purpose::STANDARD.decode(b64).unwrap();
        let decoded = image::load_from_memory(&bytes).unwrap();
        assert!(decoded.width() <= THUMB_MAX_DIM && decoded.height() <= THUMB_MAX_DIM);
        assert!(bytes.len() < jpeg.len() / 2, "缩略图应明显小于原 JPEG");

        // 实际会话图片是 ODB1 封装的 `.bin`：同样识别 Live 并生成缩略图。
        let blob_path = dir.join("blob.bin");
        std::fs::write(&blob_path, crate::envelope::encode("jpg", &live)).unwrap();
        let blob_thumb = thumb_data_url(&blob_path).expect("封装 Live 也应生成缩略图");
        assert!(blob_thumb.live);
        assert!(blob_thumb.url.starts_with("data:image/jpeg;base64,"));

        // 普通静态图片：缩略图 live=false，像素缩到 480 以内。
        let static_path = dir.join("static.jpg");
        std::fs::write(&static_path, &jpeg).unwrap();
        let static_thumb = thumb_data_url(&static_path).expect("静态图也应生成缩略图");
        assert!(!static_thumb.live);
        let (_, sb64) = static_thumb.url.split_once(',').unwrap();
        let sbytes = base64::engine::general_purpose::STANDARD.decode(sb64).unwrap();
        let sdecoded = image::load_from_memory(&sbytes).unwrap();
        assert!(sdecoded.width() <= THUMB_MAX_DIM && sdecoded.height() <= THUMB_MAX_DIM);
    }

    #[test]
    fn preview_generates_scaled_display_image_for_live_and_static() {
        let dir = crate::test_support::TestDir::new("live_preview");
        let jpeg = real_jpeg(1600, 1200);
        let video = mp4(512);
        let mut live = jpeg.clone();
        live.extend_from_slice(&[0xAB; 64]);
        live.extend_from_slice(&video);
        live.extend_from_slice(&huawei_tail(video.len() + 20));
        let live_path = dir.join("live.jpg");
        std::fs::write(&live_path, &live).unwrap();
        let live_url = preview_data_url(&live_path).expect("实况应生成显示预览");
        assert!(live_url.starts_with("data:image/jpeg;base64,"));
        let (_, b64) = live_url.split_once(',').unwrap();
        let bytes = base64::engine::general_purpose::STANDARD.decode(b64).unwrap();
        let decoded = image::load_from_memory(&bytes).unwrap();
        assert!(decoded.width() <= PREVIEW_MAX_DIM && decoded.height() <= PREVIEW_MAX_DIM);

        let static_path = dir.join("static.jpg");
        std::fs::write(&static_path, &jpeg).unwrap();
        let static_url = preview_data_url(&static_path).expect("普通大图也应生成显示预览");
        let (_, sb64) = static_url.split_once(',').unwrap();
        let sbytes = base64::engine::general_purpose::STANDARD.decode(sb64).unwrap();
        let sdecoded = image::load_from_memory(&sbytes).unwrap();
        assert!(sdecoded.width() <= PREVIEW_MAX_DIM && sdecoded.height() <= PREVIEW_MAX_DIM);

        // 第二次命中内存缓存，结果一致。
        assert_eq!(preview_data_url(&live_path).unwrap(), live_url);
    }

    /// vivo 双文件实况私有尾：JSON livephoto ID + `cameralbum!` 配对块（实测约 435 字节）。
    fn vivo_trailer(id: &str) -> Vec<u8> {
        let json = format!(
            "{{\"com.android.camera.moduleid\":\"live_photo\",\"com.android.camera.livephoto\":\"{id}\",\"other\":1}}"
        );
        let mut out = json.into_bytes();
        out.extend_from_slice(b"\x00\x00\x01qcameralbum!");
        out.extend_from_slice(id.as_bytes());
        out
    }

    /// 真机（vivo S18）形状的配对尾：整个 `cameralbum!` 尾包在顶层 `uuid` 盒里
    /// （size + "uuid" + 16B usertype `vivoMediaExtInfo` + payload），盒子延伸到文件末尾。
    fn vivo_uuid_tail(id: &str) -> Vec<u8> {
        let mut payload = Vec::new();
        payload.extend_from_slice(b"vivoMediaExtInfo");
        payload.extend_from_slice(b"vivo");
        payload.extend_from_slice(&vivo_trailer(id));
        let mut out = Vec::new();
        out.extend_from_slice(&((8 + payload.len()) as u32).to_be_bytes());
        out.extend_from_slice(b"uuid");
        out.extend_from_slice(&payload);
        out
    }

    /// 真机形状的 MP4 主体：ftyp(mp42) + moov + free + 64 位 largesize 的 mdat。
    fn vivo_real_mp4_body() -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(&16u32.to_be_bytes());
        body.extend_from_slice(b"ftyp");
        body.extend_from_slice(b"mp42");
        body.extend_from_slice(&0u32.to_be_bytes());
        body.extend_from_slice(&valid_moov());
        body.extend_from_slice(&boxed(b"free", &[0u8; 9]));
        let payload = [0x33u8; 64];
        body.extend_from_slice(&1u32.to_be_bytes());
        body.extend_from_slice(b"mdat");
        body.extend_from_slice(&((16 + payload.len()) as u64).to_be_bytes());
        body.extend_from_slice(&payload);
        body
    }

    fn vivo_pair_fixture(id: &str) -> (Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>) {
        let (jpeg, static_img) = jpeg_parts(EXIF, None);
        let video = mp4(64);
        let mut jpg_file = jpeg.clone();
        jpg_file.extend_from_slice(&vivo_trailer(id));
        let mut mp4_file = video.clone();
        mp4_file.extend_from_slice(&vivo_trailer(id));
        (jpg_file, mp4_file, static_img, video)
    }

    #[test]
    fn vivo_paired_files_materialize_into_single_live_container() {
        let dir = crate::test_support::TestDir::new("live_vivo_pair");
        let out_dir = dir.join("out");
        let (jpg_file, mp4_file, static_img, video) = vivo_pair_fixture("1798700052472f6f86b300000000");

        // 原 JPG 的探测语义不变：EOI 后是非 MP4 私有尾 → unknown("unconfirmed_trailer")。
        let original_probe = probe_bytes(&jpg_file);
        assert_eq!(original_probe.state, LiveProbeState::Unknown);
        assert_eq!(original_probe.reason, Some("unconfirmed_trailer"));

        let jpg_path = dir.join("IMG_20261231_145412.jpg");
        let mp4_path = dir.join("IMG_20261231_145412.mp4");
        std::fs::write(&jpg_path, &jpg_file).unwrap();
        std::fs::write(&mp4_path, &mp4_file).unwrap();

        let paired = materialize_vivo_pair_to(&jpg_path, &out_dir)
            .expect("vivo 配对双文件应合成标准单文件实况");
        assert!(paired.path.contains("IMG_20261231_145412-live-"));
        assert_eq!(paired.size, (static_img.len() + video.len()) as u64);
        let combined = std::fs::read(&paired.path).unwrap();
        let mut expected = static_img.clone();
        expected.extend_from_slice(&video);
        assert_eq!(combined, expected, "合成文件应为 JPEG[..=EOI] + 真实 MP4，不含 vivo 私有尾");

        // 合成文件可走现有单文件 Live 管线：探测 live/appendedMp4、严格校验、静态主图、视频段。
        let probe = probe_bytes(&combined);
        assert_eq!(probe.state, LiveProbeState::Live);
        assert_eq!(probe.kind, Some("appendedMp4"));
        let info = inspect_strict(&combined).expect("合成文件应通过严格校验（剥掉 cameralbum 尾）");
        assert_eq!(info.static_len, static_img.len());
        assert_eq!(info.video_offset, static_img.len());
        assert_eq!(info.video_len, video.len());
        assert_eq!(extract_static_bytes(&combined).unwrap(), static_img);
        assert_eq!(extract_video_bytes(&combined), Some(video.as_slice()));
        let prepared = prepare_static_path(Path::new(&paired.path)).expect("应能生成静态主图");
        assert!(prepared.source_live);
        assert_eq!(prepared.bytes, static_img);

        // 重复选择同一张：稳定复用同一路径，不堆积文件。
        let again = materialize_vivo_pair_to(&jpg_path, &out_dir).expect("重复调用应复用");
        assert_eq!(again.path, paired.path);
        let files: Vec<_> = std::fs::read_dir(&out_dir).unwrap().flatten().collect();
        assert_eq!(files.len(), 1, "同一源重复合成不应产生多份文件");
    }

    #[test]
    fn vivo_pair_materializes_uuid_wrapped_trailer() {
        // 真机（vivo S18）形状：MP4 顶层最后一个盒子是 `uuid`（`vivoMediaExtInfo` usertype），
        // 里面包着 `cameralbum!` 配对尾并一直延伸到文件末尾；该盒子属于私有尾，必须剥掉。
        let dir = crate::test_support::TestDir::new("live_vivo_uuid");
        let out_dir = dir.join("out");
        let id = "1798700052472f6f86b300000000";
        let (jpeg, static_img) = jpeg_parts(EXIF, None);
        let body = vivo_real_mp4_body();
        let mut jpg_file = jpeg;
        jpg_file.extend_from_slice(&vivo_trailer(id));
        let mut mp4_file = body.clone();
        mp4_file.extend_from_slice(&vivo_uuid_tail(id));

        let jpg_path = dir.join("IMG_20261231_145412.jpg");
        let mp4_path = dir.join("IMG_20261231_145412.mp4");
        std::fs::write(&jpg_path, &jpg_file).unwrap();
        std::fs::write(&mp4_path, &mp4_file).unwrap();

        let paired = materialize_vivo_pair_to(&jpg_path, &out_dir)
            .expect("uuid 盒包裹的 vivo 私有尾也应配对成功");
        assert_eq!(paired.size, (static_img.len() + body.len()) as u64);
        let combined = std::fs::read(&paired.path).unwrap();
        let mut expected = static_img.clone();
        expected.extend_from_slice(&body);
        assert_eq!(combined, expected, "合成文件应剥掉 uuid 尾盒与 JPG 私有尾");
        assert!(
            combined.windows(b"cameralbum!".len()).all(|w| w != b"cameralbum!"),
            "vivo 私有配对尾不得留在合成文件里"
        );

        let probe = probe_bytes(&combined);
        assert_eq!(probe.state, LiveProbeState::Live);
        assert_eq!(probe.kind, Some("appendedMp4"));
        let info = inspect_strict(&combined).expect("合成文件应通过严格校验");
        assert_eq!(info.static_len, static_img.len());
        assert_eq!(info.video_offset, static_img.len());
        assert_eq!(info.video_len, body.len());
        assert_eq!(extract_static_bytes(&combined).unwrap(), static_img);
        assert_eq!(extract_video_bytes(&combined), Some(body.as_slice()));
        let prepared = prepare_static_path(Path::new(&paired.path)).expect("应能生成静态主图");
        assert!(prepared.source_live);
        assert_eq!(prepared.bytes, static_img);
    }

    #[test]
    fn vivo_uuid_box_is_only_stripped_at_eof_with_matching_id() {
        let dir = crate::test_support::TestDir::new("live_vivo_uuid_edge");
        let id = "1798700052472f6f86b300000000";
        let (jpeg, static_img) = jpeg_parts(EXIF, None);
        let body = vivo_real_mp4_body();
        let mut jpg_file = jpeg.clone();
        jpg_file.extend_from_slice(&vivo_trailer(id));
        let jpg_path = dir.join("edge.jpg");
        std::fs::write(&jpg_path, &jpg_file).unwrap();

        // 1) 中间（非 EOF）的 uuid 盒即使内容像 vivo 尾也不能被剥：后面还有 mdat 与裸尾，
        //    合成结果必须保留这段 uuid 盒，真实视频段延伸到最后一个 mdat 结束。
        let mid_uuid = vivo_uuid_tail(id);
        let tail_mdat = boxed(b"mdat", &[0x44; 32]);
        let mut mp4_mid = body.clone();
        mp4_mid.extend_from_slice(&mid_uuid);
        mp4_mid.extend_from_slice(&tail_mdat);
        mp4_mid.extend_from_slice(&vivo_trailer(id));
        std::fs::write(dir.join("edge.mp4"), &mp4_mid).unwrap();
        let paired = materialize_vivo_pair_to(&jpg_path, &dir.join("out_mid"))
            .expect("中间 uuid 盒不应影响配对");
        let combined = std::fs::read(&paired.path).unwrap();
        let mut expected = static_img.clone();
        expected.extend_from_slice(&body);
        expected.extend_from_slice(&mid_uuid);
        expected.extend_from_slice(&tail_mdat);
        assert_eq!(combined, expected, "中间的 uuid 盒属于 MP4 本体，不得剥离");
        let info = inspect_strict(&combined).expect("保留中间 uuid 盒仍应通过严格校验");
        assert_eq!(info.video_len, body.len() + mid_uuid.len() + tail_mdat.len());

        // 2) EOF 的 uuid 尾里 livephoto ID 与 JPG 不一致：拒绝配对。
        let mut mp4_wrong = body.clone();
        mp4_wrong.extend_from_slice(&vivo_uuid_tail("9999000052472f6f86b300000000"));
        let wrong_out = dir.join("out_wrong");
        std::fs::write(dir.join("edge.mp4"), &mp4_wrong).unwrap();
        assert!(materialize_vivo_pair_to(&jpg_path, &wrong_out).is_none());
        assert!(
            !wrong_out.exists() || std::fs::read_dir(&wrong_out).unwrap().next().is_none(),
            "ID 不一致时不得产出合成文件"
        );

        // 3) EOF 的普通 uuid 盒（不含 cameralbum! 配对尾）：不是 vivo 尾，拒绝配对。
        let mut plain_uuid = body.clone();
        let payload = b"XMP-metadata-not-a-vivo-trailer";
        plain_uuid.extend_from_slice(&((8 + 16 + payload.len()) as u32).to_be_bytes());
        plain_uuid.extend_from_slice(b"uuid");
        plain_uuid.extend_from_slice(&[0xAB; 16]);
        plain_uuid.extend_from_slice(payload);
        std::fs::write(dir.join("edge.mp4"), &plain_uuid).unwrap();
        assert!(materialize_vivo_pair_to(&jpg_path, &dir.join("out_plain")).is_none());
    }

    #[test]
    fn vivo_pair_rejects_mismatch_missing_corrupt_and_non_vivo_inputs() {
        let dir = crate::test_support::TestDir::new("live_vivo_reject");
        let out_dir = dir.join("out");
        let (jpg_file, mp4_file, _, _) = vivo_pair_fixture("1798700052472f6f86b300000000");

        let assert_no_output = |tag: &str| {
            assert!(
                !out_dir.exists() || std::fs::read_dir(&out_dir).unwrap().next().is_none(),
                "{tag}：失败时不得产出合成文件"
            );
        };

        // 1) livephoto ID 不一致。
        let jpg_a = dir.join("pair_a.jpg");
        std::fs::write(&jpg_a, &jpg_file).unwrap();
        std::fs::write(
            dir.join("pair_a.mp4"),
            vivo_pair_fixture("9999000052472f6f86b300000000").1,
        )
        .unwrap();
        assert!(materialize_vivo_pair_to(&jpg_a, &out_dir).is_none());
        assert_no_output("ID 不一致");

        // 2) 缺兄弟 mp4。
        let jpg_missing = dir.join("missing.jpg");
        std::fs::write(&jpg_missing, &jpg_file).unwrap();
        assert!(materialize_vivo_pair_to(&jpg_missing, &out_dir).is_none());
        assert_no_output("缺 mp4");

        // 3) mp4 损坏：截断（盒子越界）与结构非法（moov 不完整）都不配对。
        let jpg_corrupt = dir.join("corrupt.jpg");
        std::fs::write(&jpg_corrupt, &jpg_file).unwrap();
        let good_mp4_tail = {
            let mut v = mp4(64);
            v.extend_from_slice(&vivo_trailer("1798700052472f6f86b300000000"));
            v
        };
        std::fs::write(dir.join("corrupt.mp4"), &good_mp4_tail[..good_mp4_tail.len() / 2]).unwrap();
        assert!(materialize_vivo_pair_to(&jpg_corrupt, &out_dir).is_none());
        let mut bad_mp4 = Vec::new();
        bad_mp4.extend_from_slice(&16u32.to_be_bytes());
        bad_mp4.extend_from_slice(b"ftyp");
        bad_mp4.extend_from_slice(b"isom");
        bad_mp4.extend_from_slice(&0u32.to_be_bytes());
        bad_mp4.extend_from_slice(&boxed(b"moov", &[0u8; 8]));
        bad_mp4.extend_from_slice(&45u32.to_be_bytes());
        bad_mp4.extend_from_slice(b"mdat");
        bad_mp4.extend_from_slice(&[0x33; 37]);
        bad_mp4.extend_from_slice(&vivo_trailer("1798700052472f6f86b300000000"));
        std::fs::write(dir.join("corrupt.mp4"), &bad_mp4).unwrap();
        assert!(materialize_vivo_pair_to(&jpg_corrupt, &out_dir).is_none());
        assert_no_output("mp4 损坏");

        // 4) 普通 JPEG + 尾部垃圾（无 vivo 标记）：不配对。
        let (plain_jpeg, _) = jpeg_parts(EXIF, None);
        let jpg_garbage = dir.join("garbage.jpg");
        let mut garbage = plain_jpeg.clone();
        garbage.extend_from_slice(b"not a vivo trailer at all");
        std::fs::write(&jpg_garbage, &garbage).unwrap();
        std::fs::write(dir.join("garbage.mp4"), &mp4_file).unwrap();
        assert!(materialize_vivo_pair_to(&jpg_garbage, &out_dir).is_none());
        assert_no_output("普通 JPEG 尾垃圾");

        // 5) vivo 尾 JPG + 不带 vivo 尾的普通 MP4、以及单文件实况（追加 MP4 无 XMP）都不配对。
        let jpg_no_mp4_tail = dir.join("plainmp4.jpg");
        std::fs::write(&jpg_no_mp4_tail, &jpg_file).unwrap();
        std::fs::write(dir.join("plainmp4.mp4"), mp4(64)).unwrap();
        assert!(materialize_vivo_pair_to(&jpg_no_mp4_tail, &out_dir).is_none());
        let jpg_single = dir.join("single.jpg");
        let mut single = plain_jpeg.clone();
        single.extend_from_slice(&mp4(64));
        std::fs::write(&jpg_single, &single).unwrap();
        assert!(materialize_vivo_pair_to(&jpg_single, &out_dir).is_none());
        assert_no_output("非配对输入");

        // 6) vivo 尾 JPG + 普通纯 JPEG（无尾）：不是配对。
        let jpg_plain = dir.join("plain.jpg");
        std::fs::write(&jpg_plain, &plain_jpeg).unwrap();
        std::fs::write(dir.join("plain.mp4"), &mp4_file).unwrap();
        assert!(materialize_vivo_pair_to(&jpg_plain, &out_dir).is_none());
        assert_no_output("普通 JPEG");

        // 7) 扩展名大小写不敏感：`PAIR_UPPER.JPG` + `PAIR_UPPER.MP4` 也能配对。
        let jpg_upper = dir.join("PAIR_UPPER.JPG");
        std::fs::write(&jpg_upper, &jpg_file).unwrap();
        std::fs::write(dir.join("PAIR_UPPER.MP4"), &mp4_file).unwrap();
        assert!(materialize_vivo_pair_to(&jpg_upper, &out_dir).is_some());
    }

    #[test]
    fn vivo_raw_id_requires_token_boundary_and_min_length() {
        let tail = |body: &[u8]| -> Vec<u8> {
            let mut t = b"\x00\x00\x01qcameralbum!".to_vec();
            t.extend_from_slice(body);
            t
        };
        let id = "1798700052472f6f86b300000000";
        // 短 ID（<16）即使完整出现也拒绝。
        assert!(!vivo_mp4_tail_matches(&tail(b"abc123"), "abc123"));
        // 更长 ID 的子串（前后都是 token 字符）拒绝。
        let longer = format!("AA{id}BB");
        assert!(!vivo_mp4_tail_matches(&tail(longer.as_bytes()), id));
        // 前置下划线/连字符同样视为 token 延续，拒绝。
        let prefixed = format!("_{id}");
        assert!(!vivo_mp4_tail_matches(&tail(prefixed.as_bytes()), id));
        // 精确 token 边界接受。
        assert!(vivo_mp4_tail_matches(&tail(id.as_bytes()), id));
    }

    #[test]
    fn vivo_tail_accepts_mp4_raw_id_without_json() {
        let id = "1798700052472f6f86b300000000";
        let (jpeg, _) = jpeg_parts(EXIF, None);
        let mut jpg_file = jpeg;
        jpg_file.extend_from_slice(&vivo_trailer(id));
        let mut mp4_file = mp4(32);
        // 有些固件在 MP4 尾只写 cameralbum! 配对块 + 原始 ID 字节，不重复 JSON。
        mp4_file.extend_from_slice(b"\x00\x00\x01qcameralbum!");
        mp4_file.extend_from_slice(id.as_bytes());
        let dir = crate::test_support::TestDir::new("live_vivo_rawid");
        let jpg_path = dir.join("raw.jpg");
        std::fs::write(&jpg_path, &jpg_file).unwrap();
        std::fs::write(dir.join("raw.mp4"), &mp4_file).unwrap();
        let paired = materialize_vivo_pair_to(&jpg_path, &dir.join("out")).expect("原始 ID 尾也应配对");
        let combined = std::fs::read(&paired.path).unwrap();
        assert_eq!(probe_bytes(&combined).state, LiveProbeState::Live);
    }

    #[test]
    fn vivo_pair_respects_combined_size_cap() {
        let id = "1798700052472f6f86b300000000";
        let (base_jpeg, _) = jpeg_parts(EXIF, None);
        let base_mp4 = mp4(64);
        let jpg_end = base_jpeg.len();
        let mp4_end = base_mp4.len();
        let cap = MAX_VIVO_COMBINED_BYTES as usize;
        assert!(jpg_end + mp4_end < cap);

        // 在 EOI 前插入熵数据（0x42 不含 0xFF，不触发 marker 扫描），把 JPG 撑到指定大小。
        let make_jpg = |pad: usize| -> Vec<u8> {
            let mut jpeg = Vec::with_capacity(jpg_end + pad + 256);
            jpeg.extend_from_slice(&base_jpeg[..jpg_end - 2]);
            jpeg.extend(std::iter::repeat(0x42).take(pad));
            jpeg.extend_from_slice(&base_jpeg[jpg_end - 2..]);
            jpeg.extend_from_slice(&vivo_trailer(id));
            jpeg
        };
        let make_mp4 = || -> Vec<u8> {
            let mut mp4_file = base_mp4.clone();
            mp4_file.extend_from_slice(&vivo_trailer(id));
            mp4_file
        };

        let dir = crate::test_support::TestDir::new("live_vivo_cap");
        // 总大小恰好 64 MiB：允许合成，且合成结果就是 cap 字节。
        let exact_pad = cap - jpg_end - mp4_end;
        let jpg_exact = dir.join("exact.jpg");
        std::fs::write(&jpg_exact, make_jpg(exact_pad)).unwrap();
        std::fs::write(dir.join("exact.mp4"), make_mp4()).unwrap();
        let paired = materialize_vivo_pair_to(&jpg_exact, &dir.join("out"))
            .expect("总大小恰好等于上限应允许合成");
        assert_eq!(paired.size, MAX_VIVO_COMBINED_BYTES);

        // 超过上限 1 字节：拒绝合成且不产出文件（保持原 unknown 行为）。
        let over_dir = dir.join("over");
        let jpg_over = dir.join("over.jpg");
        std::fs::write(&jpg_over, make_jpg(exact_pad + 1)).unwrap();
        std::fs::write(dir.join("over.mp4"), make_mp4()).unwrap();
        assert!(materialize_vivo_pair_to(&jpg_over, &over_dir).is_none());
        assert!(
            !over_dir.exists() || std::fs::read_dir(&over_dir).unwrap().next().is_none(),
            "超过总大小上限时不得产出合成文件"
        );
    }

    #[test]
    fn vivo_pair_probe_live_but_strict_conversion_rejects_unconfirmed_mpf() {
        // 主图带无法确认的 MPF（不是双项 JPEG+MP4 实况索引）：合成只做 Probe 级校验，
        // 所以仍能配对并通过 live 探测/播放；但相册保存转换的严格前置条件会拒绝。
        let id = "1798700052472f6f86b300000000";
        let (plain, _) = jpeg_parts(EXIF, None);
        let sos = plain
            .windows(2)
            .position(|w| w == [0xFF, 0xDA])
            .expect("测试 JPEG 应含 SOS");
        let mut jpeg = plain[..sos].to_vec();
        jpeg.extend_from_slice(&segment(0xE2, b"MPF\0not-a-valid-mpf"));
        jpeg.extend_from_slice(&plain[sos..]);
        let mut jpg_file = jpeg;
        jpg_file.extend_from_slice(&vivo_trailer(id));
        let mut mp4_file = mp4(64);
        mp4_file.extend_from_slice(&vivo_trailer(id));

        let dir = crate::test_support::TestDir::new("live_vivo_mpf");
        let jpg_path = dir.join("mpf.jpg");
        std::fs::write(&jpg_path, &jpg_file).unwrap();
        std::fs::write(dir.join("mpf.mp4"), &mp4_file).unwrap();
        let paired = materialize_vivo_pair_to(&jpg_path, &dir.join("out"))
            .expect("合成只做 Probe 级校验：未确认 MPF 不阻止配对");
        let combined = std::fs::read(&paired.path).unwrap();
        assert_eq!(probe_bytes(&combined).state, LiveProbeState::Live);
        assert!(
            inspect_strict(&combined).is_none(),
            "未确认 MPF 应被严格校验拒绝"
        );
        let err = crate::live_convert::convert_bytes(&combined, crate::live_convert::Target::Google)
            .expect_err("未确认 MPF 的源不应通过相册转换");
        assert!(err.contains("MPF"), "错误应说明 MPF 原因：{err}");
    }
}
