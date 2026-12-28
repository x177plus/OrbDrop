//! 实况照片在接收端「保存到相册」时的容器转换（Android Google Motion Photo V2 + 小米兼容字段）。
//!
//! 发送链路原样保留任何厂商的 Live 容器（见 [`crate::live`]）；但把一份 OPPO / 华为 / 荣耀 /
//! vivo 的 Live 照片直接塞进 Google / Pixel / 小米 HyperOS 的相册，系统不会把它认成动态照片。
//! 这里在**安全支持范围内**把源容器重写成系统相册可播放的 Google Motion Photo 容器：
//!
//! - 主图 JPEG 原样保留像素、EXIF/ICC 与其它非动态元数据；只把动态 XMP / MPF / 厂商动态段
//!   去掉，并按需合并进一段新的 XMP APP1（不重新编码 JPEG，不改 EXIF）；
//! - 追加视频用 [`crate::live::conversion_parts`] 取出的**真实 MP4 段**（逐字节原样，不含
//!   华为/荣耀 60B `LIVE_` 尾、三星 SEF 尾等厂商尾部），接在主图末尾，视频结束即 EOF；
//! - 输出文件名遵守 Google 的 `...MP.jpg` 约定（由 [`live_photo_file_name`] 规范化）。
//!
//! 安全自动转换范围（其余一律回退保存原文件，不失败、不转码原图）：
//!
//! 1. Google / Pixel / 明显 AOSP-like：输出 Google V2（`GCamera:MotionPhoto` + `Container:Directory`）；
//! 2. 小米 / Redmi / POCO：仅 HyperOS（`ro.miui.ui.version.code >= 816`）且 `com.miui.gallery`
//!    versionCode > 407621 时输出 Google V2 + 旧 `GCamera:MicroVideo*` 兼容字段；MIUI 或无法
//!    确认相册版本时回退原文件。
//!
//! OPPO/一加/realme、三星、vivo/iQOO、华为、荣耀的私有格式未经验证（或要求冲突），只保留
//! [`Vendor`] 分类与日志，不输出任何未验证的厂商私有字段。带 Ultra HDR / GainMap、扩展 XMP
//! 或非实况 MPF 的源主图也一律回退原文件。

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use quick_xml::escape::escape;
use quick_xml::events::{BytesStart, BytesText, Event};
use quick_xml::Reader;
use quick_xml::Writer;
use serde::{Deserialize, Serialize};
use tracing::{debug, info, warn};

/// 自动转换的源/输出字节上限（64 MiB）。
///
/// 转换在内存里同时持有「源文件 + 去 XMP 主图 + 输出容器」，峰值约 3× 源大小（≤ ~192 MiB）；
/// 再叠加已解码图片/系统内存也受控。超过上限一律回退保存原文件（`convert_for_save` 返回 `None`）。
/// 预览/探测仍按 `live::MAX_PROBE_BYTES`（256 MiB），但自动转换走更小的闸。
pub const MAX_CONVERT_BYTES: usize = 64 * 1024 * 1024;

/// MediaStore 写入路径只有 Android 10（API 29）起才有；更低版本走 SAF 原样复制，不转换。
const MIN_CONVERT_SDK: u32 = 29;

const MIUI_GALLERY_PKG: &str = "com.miui.gallery";
/// `ro.miui.ui.version.code >= 816` = HyperOS（MIUI 的 code 更低）。
pub const HYPEROS_UI_CODE_MIN: u32 = 816;
/// `com.miui.gallery` versionCode 必须严格大于这个值。
pub const MIUI_GALLERY_VERSION_MIN: i64 = 407_621;

const XMP_HEADER: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
const NS_RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const NS_GCAMERA: &str = "http://ns.google.com/photos/1.0/camera/";
const NS_CONTAINER: &str = "http://ns.google.com/photos/1.0/container/";
const NS_ITEM: &str = "http://ns.google.com/photos/1.0/container/item/";
const NS_X: &str = "adobe:ns:meta/";
const NS_HDRGM: &str = "http://ns.adobe.com/hdr-gain-map/1.0/";
const NS_HDRGM_BASE: &str = "http://ns.adobe.com/hdr-gain-map";
/// JPEG APP1 段长字段是 u16（含 2 字节长度本身），XMP header 占 29 字节 → XML 最多 65504 字节。
const MAX_XMP_XML_BYTES: usize = 65_504;
const MAX_XMP_PACKETS: usize = 16;
/// XMP 嵌套深度上限（正常 XMP 远小于这个数；挡住深层嵌套的解析/缓冲放大）。
const MAX_XMP_DEPTH: usize = 64;
/// 单包累计命名空间声明条数/字节预算（含前缀与 URI，超限报错回退）。
const MAX_XMP_NS_DECLS: usize = 256;
const MAX_XMP_NS_BYTES: usize = 64 * 1024;

/// 设备 profile（Kotlin `ExportFilePlugin.deviceProfile` 只读返回；字段名 camelCase 对齐）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceProfile {
    #[serde(default)]
    pub manufacturer: String,
    #[serde(default)]
    pub brand: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub sdk_int: u32,
    #[serde(default)]
    pub release: String,
    #[serde(default)]
    pub display: String,
    #[serde(default)]
    pub props: RomProps,
    #[serde(default)]
    pub galleries: HashMap<String, i64>,
}

/// 厂商 ROM 属性（best-effort 反射读取；读不到为空/缺失）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RomProps {
    #[serde(default)]
    pub miui_ui_version_code: Option<String>,
    #[serde(default)]
    pub oplus_rom: Option<String>,
    #[serde(default)]
    pub emui: Option<String>,
    #[serde(default)]
    pub magic: Option<String>,
    #[serde(default)]
    pub vivo_os: Option<String>,
}

/// 设备厂商分类：只用于安全范围判定与日志；除 [`Vendor::Google`] / 满足门槛的
/// [`Vendor::Xiaomi`] 外都不做自动转换。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Vendor {
    Google,
    Xiaomi,
    Oppo,
    Samsung,
    Vivo,
    Huawei,
    Honor,
    Unknown,
}

/// 转换目标容器形态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// Google Motion Photo V2。
    Google,
    /// Google Motion Photo V2 + 小米旧 `GCamera:MicroVideo*` 兼容字段。
    Xiaomi,
}

fn prop_text(value: &Option<String>) -> &str {
    value.as_deref().map(str::trim).unwrap_or("")
}

fn lowercase(value: &str) -> String {
    value.trim().to_ascii_lowercase()
}

fn any_contains(fields: &[&str], needles: &[&str]) -> bool {
    fields.iter().any(|field| {
        let field = field.to_ascii_lowercase();
        needles.iter().any(|needle| field.contains(needle))
    })
}

/// 设备厂商分类：先按明确品牌/ROM 属性判定，只有**没有其它明确品牌**时才把
/// `Google/Pixel/AOSP/Android` 当作 Google-like；厂商字段/ROM 属性互相冲突或缺失时保守回退
/// `Unknown`，不再因为 `display` 里带 `aosp_` 就把未知机型算成 Google。
pub fn vendor_of(profile: &DeviceProfile) -> Vendor {
    let manufacturer = lowercase(&profile.manufacturer);
    let brand = lowercase(&profile.brand);
    let model = lowercase(&profile.model);
    let fields = [manufacturer.as_str(), brand.as_str()];

    let mut hits: Vec<Vendor> = Vec::new();
    let mut push = |vendor: Vendor| {
        if !hits.contains(&vendor) {
            hits.push(vendor);
        }
    };
    if any_contains(&fields, &["honor"]) || !prop_text(&profile.props.magic).is_empty() {
        push(Vendor::Honor);
    }
    if any_contains(&fields, &["huawei"]) || !prop_text(&profile.props.emui).is_empty() {
        push(Vendor::Huawei);
    }
    if any_contains(&fields, &["xiaomi", "redmi", "poco"])
        || !prop_text(&profile.props.miui_ui_version_code).is_empty()
    {
        push(Vendor::Xiaomi);
    }
    if any_contains(&fields, &["oppo", "oneplus", "realme"])
        || !prop_text(&profile.props.oplus_rom).is_empty()
    {
        push(Vendor::Oppo);
    }
    if any_contains(&fields, &["samsung"]) {
        push(Vendor::Samsung);
    }
    if any_contains(&fields, &["vivo", "iqoo"]) || !prop_text(&profile.props.vivo_os).is_empty() {
        push(Vendor::Vivo);
    }
    if manufacturer == "google" || brand == "google" || model.starts_with("pixel") {
        push(Vendor::Google);
    }

    if hits.len() > 1 {
        // 老荣耀机型常报 `manufacturer=HUAWEI` 且带 magic 属性：沿用 Honor 优先。
        let honor_huawei = hits.len() == 2
            && hits.contains(&Vendor::Honor)
            && hits.contains(&Vendor::Huawei);
        if honor_huawei
            && (!prop_text(&profile.props.magic).is_empty() || any_contains(&fields, &["honor"]))
        {
            return Vendor::Honor;
        }
        // 明确品牌彼此冲突（例如 manufacturer=Google / brand=Samsung，或 ROM 属性与品牌不符）：保守回退。
        return Vendor::Unknown;
    }
    if let Some(vendor) = hits.first().copied() {
        return vendor;
    }

    // 没有明确品牌时，才接受 manufacturer/brand 明确写着 AOSP / Android 的通用 Google-like 目标。
    // 不再看 `display`（`aosp_` 只说明构建类型，不能证明品牌）。
    if matches!(manufacturer.as_str(), "aosp" | "android")
        || matches!(brand.as_str(), "aosp" | "android")
    {
        return Vendor::Google;
    }
    Vendor::Unknown
}

fn miui_ui_code(profile: &DeviceProfile) -> Option<u32> {
    prop_text(&profile.props.miui_ui_version_code)
        .parse::<u32>()
        .ok()
}

/// 这台设备是否在安全自动转换范围里；`None` = 回退保存原文件。
pub fn resolve_target(profile: &DeviceProfile) -> Option<Target> {
    match vendor_of(profile) {
        Vendor::Google => Some(Target::Google),
        Vendor::Xiaomi => {
            let code = miui_ui_code(profile)?;
            let gallery = profile
                .galleries
                .get(MIUI_GALLERY_PKG)
                .copied()
                .unwrap_or(0);
            if code >= HYPEROS_UI_CODE_MIN && gallery > MIUI_GALLERY_VERSION_MIN {
                Some(Target::Xiaomi)
            } else {
                None
            }
        }
        _ => None,
    }
}

fn truncate_utf8(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// 转换输出的显示名：`<stem>_MP.jpg`（已有 `_MP` 不重复追加，扩展名统一 `.jpg`）。
///
/// 长名字先给 `_MP.jpg`（7 字节）预留空间，再按 UTF-8 字符边界裁剪原词干；不会因为
/// `sanitize_file_name` 从尾部截断而丢掉整个词干或退化成 `live_MP.jpg`。
pub fn live_photo_file_name(display: &str) -> String {
    let raw = display.trim();
    let leaf = raw.rsplit(['/', '\\']).next().unwrap_or(raw).trim();
    let mut stem = match leaf.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => stem,
        _ => leaf,
    };
    stem = stem.trim().trim_end_matches(['.', ' ']);
    let has_mp = stem.ends_with("_MP");
    let body_raw = if has_mp {
        stem[..stem.len() - "_MP".len()].trim_end_matches(['.', ' '])
    } else {
        stem
    };
    let max_body = crate::transfer::resume::MAX_FILE_NAME_BYTES.saturating_sub("_MP.jpg".len());
    let body_trimmed = truncate_utf8(body_raw, max_body);
    let mut body = crate::transfer::resume::sanitize_file_name(body_trimmed);
    if body.is_empty() && !has_mp {
        body = "live".to_string();
    }
    let name = crate::transfer::resume::sanitize_file_name(&format!("{body}_MP.jpg"));
    if name.ends_with("_MP.jpg") && name.len() <= crate::transfer::resume::MAX_FILE_NAME_BYTES {
        return name;
    }
    // 保底：若净化后仍不合规（例如极端保留名/裁剪后只剩点号），保留尽可能长的词干。
    if body.is_empty() {
        return "_MP.jpg".to_string();
    }
    let mut cut = body.len();
    while cut > 0 {
        cut -= 1;
        if !body.is_char_boundary(cut) {
            continue;
        }
        let candidate = crate::transfer::resume::sanitize_file_name(&format!(
            "{}_MP.jpg",
            &body[..cut]
        ));
        if candidate.ends_with("_MP.jpg")
            && candidate.len() <= crate::transfer::resume::MAX_FILE_NAME_BYTES
        {
            return candidate;
        }
    }
    "live_MP.jpg".to_string()
}

/// 转换后的文件内容与显示名。
pub struct ConvertedLive {
    pub bytes: Vec<u8>,
    pub name: String,
}

/// 「保存到相册」入口：目标设备受支持且源文件是可识别的实况照片时返回转换后的容器；否则 `None`
/// （调用方按原文件保存）。任何失败都只记日志并返回 `None`，保存流程绝不因转换失败而失败。
pub fn convert_for_save(path: &Path, display_name: &str, profile: &DeviceProfile) -> Option<ConvertedLive> {
    convert_for_save_with_limit(path, display_name, profile, MAX_CONVERT_BYTES)
}

fn convert_for_save_with_limit(
    path: &Path,
    display_name: &str,
    profile: &DeviceProfile,
    max_bytes: usize,
) -> Option<ConvertedLive> {
    if profile.sdk_int < MIN_CONVERT_SDK {
        debug!(sdk = profile.sdk_int, "实况接收端转换跳过：Android API < 29，沿用原流程");
        return None;
    }
    let vendor = vendor_of(profile);
    let target = match resolve_target(profile) {
        Some(target) => target,
        None => {
            debug!(?vendor, "设备不在实况自动转换范围，按原文件保存");
            return None;
        }
    };
    let source = match read_jpeg_source_with_limit(path, max_bytes) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return None,
        Err(e) => {
            debug!(error = %e, "实况转换读源文件失败，按原文件保存");
            return None;
        }
    };
    // 普通 JPEG 不是实况：静默走原逻辑（不要在每张普通照片上刷回退日志）。
    if crate::live::inspect(&source).is_none() {
        return None;
    }
    match convert_bytes_with_limit(&source, target, max_bytes) {
        Ok(bytes) => {
            let name = live_photo_file_name(display_name);
            info!(
                ?vendor,
                ?target,
                src_len = source.len(),
                out_len = bytes.len(),
                %name,
                "实况照片已转换为相册可播放的 Motion Photo 容器"
            );
            Some(ConvertedLive { bytes, name })
        }
        Err(e) => {
            warn!(?vendor, ?target, error = %e, "实况照片转换失败，回退保存原文件");
            None
        }
    }
}

/// 读源文件（只对 JPEG 头读全文；非 JPEG 直接跳过，避免为普通文件/视频白读大文件）。
fn read_jpeg_source_with_limit(path: &Path, max_bytes: usize) -> Result<Option<Vec<u8>>, String> {
    use std::io::Read;
    let meta = std::fs::metadata(path).map_err(|e| format!("读不到源文件：{e}"))?;
    if !meta.is_file() {
        return Ok(None);
    }
    if meta.len() > max_bytes as u64 {
        info!(len = meta.len(), limit = max_bytes, "文件超过实况转换上限，按原文件保存");
        return Ok(None);
    }
    let mut file = std::fs::File::open(path).map_err(|e| format!("读不到源文件：{e}"))?;
    let mut head = [0u8; 2];
    match file.read_exact(&mut head) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(format!("读不到源文件：{e}")),
    }
    if head != [0xFF, 0xD8] {
        return Ok(None);
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    bytes.extend_from_slice(&head);
    file.read_to_end(&mut bytes)
        .map_err(|e| format!("读不到源文件：{e}"))?;
    if bytes.len() > max_bytes {
        info!(len = bytes.len(), limit = max_bytes, "文件读入后超过实况转换上限，按原文件保存");
        return Ok(None);
    }
    Ok(Some(bytes))
}

/// 把源实况容器的字节转换成 `target` 对应的 Motion Photo 容器。失败返回错误（调用方回退原文件）。
pub fn convert_bytes(source: &[u8], target: Target) -> Result<Vec<u8>, String> {
    convert_bytes_with_limit(source, target, MAX_CONVERT_BYTES)
}

fn convert_bytes_with_limit(
    source: &[u8],
    target: Target,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    if source.len() > max_bytes {
        return Err(format!(
            "源文件 {} 字节超过转换上限 {} 字节",
            source.len(),
            max_bytes
        ));
    }
    let parts = crate::live::conversion_parts(source).ok_or_else(|| {
        "不是可完整识别的实况照片（需要 JPEG + 结构完整的 MP4 容器）".to_string()
    })?;
    if parts.has_gainmap {
        return Err("源主图带 Ultra HDR / GainMap 声明，跳过转换".into());
    }
    if parts.has_extended_xmp {
        return Err("源主图带扩展 XMP，跳过转换".into());
    }
    if parts.has_mpf && !parts.mpf_confirmed {
        return Err("源主图带非实况或无法确认的 MPF（可能是 GainMap / 多图 JPEG），跳过转换".into());
    }
    if parts.has_unconfirmed_dynamic {
        return Err("源主图带无法确认结构的私有动态元数据，跳过转换".into());
    }
    if parts.video.is_empty() {
        return Err("实况视频段为空".into());
    }

    let timestamp_us = source_timestamp(&parts.xmp_packets, target);
    let xmp = build_xmp(&parts.xmp_packets, target, parts.video.len(), timestamp_us)?;
    let segment = xmp_segment(&xmp)?;
    let insert_at = jpeg_metadata_end(&parts.jpeg_without_xmp)
        .ok_or_else(|| "主图 JPEG 结构异常".to_string())?;
    let jpeg_len = parts
        .jpeg_without_xmp
        .len()
        .checked_add(segment.len())
        .ok_or_else(|| "输出过大".to_string())?;
    let total = jpeg_len
        .checked_add(parts.video.len())
        .ok_or_else(|| "输出过大".to_string())?;
    if total > max_bytes {
        return Err(format!(
            "转换输出 {} 字节超过上限 {} 字节",
            total, max_bytes
        ));
    }

    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&parts.jpeg_without_xmp[..insert_at]);
    out.extend_from_slice(&segment);
    out.extend_from_slice(&parts.jpeg_without_xmp[insert_at..]);
    out.extend_from_slice(&parts.video);

    // 兜底自检：输出必须通过严格校验（完整 moov + 非空媒体数据 + 无尾部歧义），
    // 且主图/视频边界与构造一致。
    match crate::live::inspect_strict(&out) {
        Some(info)
            if info.static_len == jpeg_len
                && info.video_offset == jpeg_len
                && info.video_len == parts.video.len() => {}
        _ => return Err("转换结果未通过实况结构严格校验".into()),
    }
    Ok(out)
}

/// 源 XMP 里的 presentation timestamp（微秒）；取不到返回 0。
fn source_timestamp(packets: &[Vec<u8>], target: Target) -> i64 {
    let mut motion: Option<i64> = None;
    let mut micro: Option<i64> = None;
    for packet in packets {
        if let Ok(scan) = scan_xmp_packet(packet) {
            if motion.is_none() {
                motion = scan.motion_timestamp_us;
            }
            if micro.is_none() {
                micro = scan.micro_timestamp_us;
            }
        }
    }
    match target {
        Target::Google => motion.or(micro).unwrap_or(0),
        Target::Xiaomi => micro.or(motion).unwrap_or(0),
    }
}

/// 新写进去的 `rdf:Description`：Google V2 字段 +（小米目标）旧 MicroVideo 兼容字段。
fn motion_description(target: Target, video_len: usize, timestamp_us: i64) -> String {
    let mut attrs = format!(
        r#"rdf:about="" xmlns:rdf="{NS_RDF}" xmlns:GCamera="{NS_GCAMERA}" xmlns:Container="{NS_CONTAINER}" xmlns:Item="{NS_ITEM}" GCamera:MotionPhoto="1" GCamera:MotionPhotoVersion="1" GCamera:MotionPhotoPresentationTimestampUs="{timestamp_us}""#
    );
    if target == Target::Xiaomi {
        attrs.push_str(&format!(
            r#" GCamera:MicroVideo="1" GCamera:MicroVideoVersion="1" GCamera:MicroVideoOffset="{video_len}" GCamera:MicroVideoPresentationTimestampUs="{timestamp_us}""#
        ));
    }
    format!(
        r#"<rdf:Description {attrs}><Container:Directory><rdf:Seq><rdf:li rdf:parseType="Resource"><Container:Item Item:Mime="image/jpeg" Item:Semantic="Primary" Item:Length="0" Item:Padding="0"/></rdf:li><rdf:li rdf:parseType="Resource"><Container:Item Item:Mime="video/mp4" Item:Semantic="MotionPhoto" Item:Length="{video_len}" Item:Padding="0"/></rdf:li></rdf:Seq></Container:Directory></rdf:Description>"#
    )
}

pub(crate) fn xmp_segment(xml: &[u8]) -> Result<Vec<u8>, String> {
    if xml.is_empty() {
        return Err("XMP 为空".into());
    }
    if xml.len() > MAX_XMP_XML_BYTES {
        return Err(format!("XMP 过大（{} 字节）", xml.len()));
    }
    let segment_len = 2 + XMP_HEADER.len() + xml.len();
    let mut out = Vec::with_capacity(2 + segment_len);
    out.push(0xFF);
    out.push(0xE1);
    out.extend_from_slice(&(segment_len as u16).to_be_bytes());
    out.extend_from_slice(XMP_HEADER);
    out.extend_from_slice(xml);
    Ok(out)
}

/// 主图 JPEG 里前导 APPn / COM 元数据段结束的位置（新 XMP 段插在这里，EXIF/ICC 顺序不变）。
fn jpeg_metadata_end(jpeg: &[u8]) -> Option<usize> {
    if jpeg.len() < 4 || jpeg[0] != 0xFF || jpeg[1] != 0xD8 {
        return None;
    }
    let mut pos = 2usize;
    loop {
        if pos + 4 > jpeg.len() || jpeg[pos] != 0xFF {
            break;
        }
        let marker = jpeg[pos + 1];
        if !((0xE0..=0xEF).contains(&marker) || marker == 0xFE) {
            break;
        }
        let len = u16::from_be_bytes([jpeg[pos + 2], jpeg[pos + 3]]) as usize;
        if len < 2 || pos + 2 + len > jpeg.len() {
            return None;
        }
        pos += 2 + len;
    }
    Some(pos)
}

fn trim_xml_packet(raw: &[u8]) -> &[u8] {
    let mut bytes = raw;
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        bytes = &bytes[3..];
    }
    while let Some((&last, rest)) = bytes.split_last() {
        if last == 0 || last.is_ascii_whitespace() {
            bytes = rest;
        } else {
            break;
        }
    }
    while let Some((&first, rest)) = bytes.split_first() {
        if first == 0 || first.is_ascii_whitespace() {
            bytes = rest;
        } else {
            break;
        }
    }
    bytes
}

fn split_qname(qname: &[u8]) -> (&[u8], &[u8]) {
    match qname.iter().position(|&b| b == b':') {
        Some(i) => (&qname[..i], &qname[i + 1..]),
        None => (&[], qname),
    }
}

fn is_rdf_uri(uri: &str) -> bool {
    uri.eq_ignore_ascii_case(NS_RDF) || uri.eq_ignore_ascii_case(NS_RDF.trim_end_matches('#'))
}

fn is_gcamera_uri(uri: &str) -> bool {
    uri.eq_ignore_ascii_case(NS_GCAMERA) || uri.eq_ignore_ascii_case(NS_GCAMERA.trim_end_matches('/'))
}

fn is_container_uri(uri: &str) -> bool {
    uri.eq_ignore_ascii_case(NS_CONTAINER)
        || uri.eq_ignore_ascii_case(NS_CONTAINER.trim_end_matches('/'))
}

fn is_item_uri(uri: &str) -> bool {
    uri.eq_ignore_ascii_case(NS_ITEM) || uri.eq_ignore_ascii_case(NS_ITEM.trim_end_matches('/'))
}

fn is_hdrgm_uri(uri: &str) -> bool {
    uri.to_ascii_lowercase().starts_with(NS_HDRGM_BASE)
}

fn conventional_ns(prefix: &str) -> Option<&'static str> {
    match prefix.to_ascii_lowercase().as_str() {
        "rdf" => Some(NS_RDF),
        "gcamera" => Some(NS_GCAMERA),
        "container" | "gcontainer" => Some(NS_CONTAINER),
        "item" => Some(NS_ITEM),
        "hdrgm" => Some(NS_HDRGM),
        "x" => Some(NS_X),
        _ => None,
    }
}

/// XMP 命名空间作用域栈：按声明解析前缀 → URI（找不到声明时按常见前缀兜底，兼容老设备
/// 没写 `xmlns:*` 的简化 XMP；最终输出仍要经 `validate_xmp_xml` 严格校验前缀声明）。
///
/// 累计声明条数与字节数有预算，超限直接报错（调用方回退原文件），避免恶意 XMP 通过大量
/// 重复 `xmlns:*` 放大解析内存。解析结果尽量借用栈里的 URI，不在每个事件上复制字符串。
#[derive(Default)]
struct NsScopes {
    stack: Vec<HashMap<String, String>>,
    decls: usize,
    bytes: usize,
}

impl NsScopes {
    fn new() -> Self {
        Self {
            stack: vec![HashMap::new()],
            decls: 0,
            bytes: 0,
        }
    }

    fn push_decls(&mut self, e: &BytesStart<'_>) -> Result<(), String> {
        let mut decls = HashMap::new();
        for attr in e.attributes() {
            let attr = attr.map_err(|err| format!("XMP 属性解析失败：{err}"))?;
            let key = attr.key.as_ref();
            let prefix = if key == b"xmlns" {
                Some(String::new())
            } else if let Some(prefix) = key.strip_prefix(b"xmlns:") {
                Some(
                    std::str::from_utf8(prefix)
                        .map_err(|_| "XMP 命名空间前缀不是 UTF-8".to_string())?
                        .to_string(),
                )
            } else {
                None
            };
            if let Some(prefix) = prefix {
                let value = attr
                    .unescape_value()
                    .map_err(|err| format!("XMP 属性值解析失败：{err}"))?;
                self.decls = self.decls.saturating_add(1);
                self.bytes = self.bytes.saturating_add(prefix.len().saturating_add(value.len()));
                if self.decls > MAX_XMP_NS_DECLS || self.bytes > MAX_XMP_NS_BYTES {
                    return Err(format!(
                        "XMP 命名空间声明超出预算（{} 条 / {} 字节）",
                        self.decls, self.bytes
                    ));
                }
                decls.insert(prefix, value.into_owned());
            }
        }
        self.stack.push(decls);
        Ok(())
    }

    fn pop(&mut self) {
        if self.stack.len() > 1 {
            self.stack.pop();
        }
    }

    fn lookup(&self, prefix: &str) -> Option<&str> {
        for scope in self.stack.iter().rev() {
            if let Some(uri) = scope.get(prefix) {
                return Some(uri.as_str());
            }
        }
        None
    }

    fn resolve<'a>(&'a self, qname: &'a [u8], is_attr: bool) -> (Cow<'a, str>, &'a [u8]) {
        let (prefix, local) = split_qname(qname);
        let uri: Cow<'a, str> = if prefix.is_empty() {
            if is_attr {
                Cow::Borrowed("")
            } else {
                Cow::Borrowed(self.lookup("").unwrap_or(""))
            }
        } else {
            let prefix_str = std::str::from_utf8(prefix).unwrap_or("");
            match self.lookup(prefix_str) {
                Some(found) => Cow::Borrowed(found),
                None => Cow::Borrowed(conventional_ns(prefix_str).unwrap_or("")),
            }
        };
        (uri, local)
    }

    fn all_bindings(&self) -> HashMap<String, String> {
        let mut out = HashMap::new();
        for scope in &self.stack {
            for (k, v) in scope {
                out.insert(k.clone(), v.clone());
            }
        }
        out
    }
}

fn is_dynamic_element(uri: &str, local: &[u8]) -> bool {
    let local_lower = local.to_ascii_lowercase();
    if is_gcamera_uri(uri) && gcamera_dynamic_local(&local_lower) {
        return true;
    }
    (is_container_uri(uri) || is_item_uri(uri))
        && (local_lower == b"directory" || local_lower == b"item")
}

fn is_dynamic_attr(uri: &str, local: &[u8]) -> bool {
    is_dynamic_element(uri, local)
}

fn gcamera_dynamic_local(local_lower: &[u8]) -> bool {
    local_lower.starts_with(b"microvideo")
        || local_lower.starts_with(b"motionphoto")
        || local_lower.starts_with(b"motion_photo")
        || local_lower.starts_with(b"livephoto")
        || local_lower.starts_with(b"live_photo")
        || local_lower == b"live"
        || local_lower == b"videooffset"
        || local_lower == b"video_offset"
        || local_lower == b"videostart"
        || local_lower == b"video_start"
}

fn is_rdf_name(uri: &str, local: &[u8]) -> bool {
    is_rdf_uri(uri) && local.eq_ignore_ascii_case(b"RDF")
}

fn is_description_name(uri: &str, local: &[u8]) -> bool {
    is_rdf_uri(uri) && local.eq_ignore_ascii_case(b"Description")
}

fn normalize_token(value: &str) -> Vec<u8> {
    value
        .bytes()
        .filter(|b| !b.is_ascii_whitespace() && *b != b'_' && *b != b'-')
        .map(|b| b.to_ascii_lowercase())
        .collect()
}

fn is_gainmap_local(local: &[u8]) -> bool {
    normalize_token(&String::from_utf8_lossy(local)) == b"gainmap"
}

/// 扫描单个 XMP 包的结构化动态字段（不靠关键词子串，普通文本/属性值不会误判）。
///
/// 反转义错误不再被忽略；嵌套深度与命名空间声明预算超限同样返回错误（调用方回退/报错）。
pub(crate) fn scan_xmp_packet(packet: &[u8]) -> Result<XmpScan, String> {
    let mut reader = Reader::from_reader(packet);
    reader.config_mut().check_end_names = true;
    let mut buf = Vec::new();
    let mut scopes = NsScopes::new();
    let mut scan = XmpScan::default();
    let mut elem_stack: Vec<(String, Vec<u8>)> = Vec::new();
    let mut roots = 0usize;
    loop {
        let event = match reader.read_event_into(&mut buf) {
            Ok(Event::Eof) => break,
            Ok(event) => event,
            Err(err) => return Err(format!("XMP 解析失败：{err}")),
        };
        match event {
            Event::Start(e) => {
                if elem_stack.is_empty() {
                    roots += 1;
                    if roots > 1 {
                        return Err("XMP 结构异常：存在多个根元素".into());
                    }
                }
                scopes.push_decls(&e)?;
                let name = e.name();
                let (uri, local) = scopes.resolve(name.as_ref(), false);
                scan_element_start(&e, &scopes, uri.as_ref(), local, &mut scan)?;
                elem_stack.push((uri.into_owned(), local.to_vec()));
                if elem_stack.len() > MAX_XMP_DEPTH {
                    return Err(format!("XMP 嵌套过深（超过 {MAX_XMP_DEPTH} 层）"));
                }
            }
            Event::Empty(e) => {
                if elem_stack.is_empty() {
                    roots += 1;
                    if roots > 1 {
                        return Err("XMP 结构异常：存在多个根元素".into());
                    }
                }
                scopes.push_decls(&e)?;
                let name = e.name();
                let (uri, local) = scopes.resolve(name.as_ref(), false);
                scan_element_start(&e, &scopes, uri.as_ref(), local, &mut scan)?;
                scopes.pop();
            }
            Event::End(_) => {
                if elem_stack.pop().is_none() {
                    return Err("XMP 结构异常（多余的结束标签）".into());
                }
                scopes.pop();
            }
            Event::Text(e) => {
                let text = e
                    .unescape()
                    .map_err(|err| format!("XMP 文本实体非法：{err}"))?;
                if let Some((uri, local)) = elem_stack.last() {
                    scan_element_text(uri, local, text.trim(), &mut scan);
                }
            }
            Event::CData(e) => {
                if let Some((uri, local)) = elem_stack.last() {
                    let bytes: std::borrow::Cow<'_, [u8]> = e.into_inner();
                    let text = String::from_utf8_lossy(bytes.as_ref());
                    scan_element_text(uri, local, text.trim(), &mut scan);
                }
            }
            _ => {}
        }
        buf.clear();
    }
    if !elem_stack.is_empty() {
        return Err("XMP 结构异常：存在未闭合的元素".into());
    }
    Ok(scan)
}

fn scan_element_start(
    e: &BytesStart<'_>,
    scopes: &NsScopes,
    uri: &str,
    local: &[u8],
    scan: &mut XmpScan,
) -> Result<(), String> {
    let local_lower = local.to_ascii_lowercase();
    if is_hdrgm_uri(uri) || is_gainmap_local(local) {
        scan.gainmap = true;
    }
    if is_gcamera_uri(uri) && gcamera_dynamic_local(&local_lower) {
        scan.dynamic = true;
        if local_lower.starts_with(b"microvideo") {
            scan.micro = true;
        }
        if local_lower.starts_with(b"motionphoto")
            || local_lower.starts_with(b"motion_photo")
            || local_lower.starts_with(b"livephoto")
            || local_lower.starts_with(b"live_photo")
            || local_lower == b"live"
        {
            scan.motion = true;
        }
    }
    if (is_container_uri(uri) || is_item_uri(uri))
        && (local_lower == b"directory" || local_lower == b"item")
    {
        scan.dynamic = true;
    }
    for attr in e.attributes() {
        let attr = attr.map_err(|err| format!("XMP 属性解析失败：{err}"))?;
        let key = attr.key.as_ref();
        if key == b"xmlns" || key.starts_with(b"xmlns:") {
            continue;
        }
        let (attr_uri, attr_local) = scopes.resolve(key, true);
        let attr_lower = attr_local.to_ascii_lowercase();
        if is_hdrgm_uri(attr_uri.as_ref()) || is_gainmap_local(attr_local) {
            scan.gainmap = true;
        }
        let value = attr
            .unescape_value()
            .map_err(|err| format!("XMP 属性值解析失败：{err}"))?;
        let trimmed = value.trim();
        if attr_local.eq_ignore_ascii_case(b"Semantic") {
            let norm = normalize_token(trimmed);
            if norm == b"gainmap" {
                scan.gainmap = true;
            }
            if norm == b"motionphoto" || norm == b"livephoto" || norm == b"motion" {
                scan.motion = true;
                scan.dynamic = true;
            }
        }
        if is_item_uri(attr_uri.as_ref()) && attr_lower == b"mime" && trimmed.eq_ignore_ascii_case("video/mp4") {
            scan.motion = true;
            scan.dynamic = true;
        }
        if is_gcamera_uri(attr_uri.as_ref()) && gcamera_dynamic_local(&attr_lower) {
            scan.dynamic = true;
            if attr_lower.starts_with(b"microvideo") {
                scan.micro = true;
                if attr_lower == b"microvideopresentationtimestampus" {
                    if let Ok(v) = trimmed.parse::<i64>() {
                        scan.micro_timestamp_us.get_or_insert(v);
                    }
                }
                if attr_lower == b"microvideooffset" {
                    if let Ok(v) = trimmed.parse::<usize>() {
                        if v > 0 {
                            scan.offset_from_end.get_or_insert(v);
                        }
                    }
                }
            }
            if attr_lower.starts_with(b"motionphoto")
                || attr_lower.starts_with(b"motion_photo")
                || attr_lower.starts_with(b"livephoto")
                || attr_lower.starts_with(b"live_photo")
                || attr_lower == b"live"
            {
                scan.motion = true;
                if attr_lower == b"motionphotopresentationtimestampus" {
                    if let Ok(v) = trimmed.parse::<i64>() {
                        scan.motion_timestamp_us.get_or_insert(v);
                    }
                }
                if attr_lower == b"motionphotooffset" {
                    if let Ok(v) = trimmed.parse::<usize>() {
                        if v > 0 {
                            scan.offset_from_end.get_or_insert(v);
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

fn scan_element_text(uri: &str, local: &[u8], text: &str, scan: &mut XmpScan) {
    let local_lower = local.to_ascii_lowercase();
    if is_gcamera_uri(uri) {
        if local_lower == b"microvideooffset" || local_lower == b"motionphotooffset" {
            if let Ok(v) = text.parse::<usize>() {
                if v > 0 {
                    scan.offset_from_end.get_or_insert(v);
                }
            }
        }
        if local_lower == b"microvideopresentationtimestampus" {
            if let Ok(v) = text.parse::<i64>() {
                scan.micro_timestamp_us.get_or_insert(v);
            }
        }
        if local_lower == b"motionphotopresentationtimestampus" {
            if let Ok(v) = text.parse::<i64>() {
                scan.motion_timestamp_us.get_or_insert(v);
            }
        }
    }
    if local_lower == b"semantic" && (is_container_uri(uri) || is_item_uri(uri)) {
        let norm = normalize_token(text);
        if norm == b"gainmap" {
            scan.gainmap = true;
        }
        if norm == b"motionphoto" || norm == b"livephoto" || norm == b"motion" {
            scan.motion = true;
            scan.dynamic = true;
        }
    }
}

#[derive(Debug, Default, Clone)]
pub(crate) struct XmpScan {
    pub micro: bool,
    pub motion: bool,
    pub offset_from_end: Option<usize>,
    pub micro_timestamp_us: Option<i64>,
    pub motion_timestamp_us: Option<i64>,
    pub gainmap: bool,
    pub dynamic: bool,
}

/// 给输出加一个硬上限：生成超过 JPEG APP1 段容量时立刻失败，不会先分配一大块再丢。
struct CappedWriter<'a> {
    buf: &'a mut Vec<u8>,
    limit: usize,
}

impl std::io::Write for CappedWriter<'_> {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        if self.buf.len().saturating_add(data.len()) > self.limit {
            return Err(std::io::Error::new(std::io::ErrorKind::Other, "XMP 过大"));
        }
        self.buf.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct StreamOpts<'a> {
    inner_only: bool,
    inject: Option<&'a [u8]>,
    add_ns: &'a [(String, String)],
    collect_ns: bool,
}

#[derive(Default)]
struct StreamOut {
    saw_rdf: bool,
    has_content: bool,
    used_ns: BTreeMap<String, String>,
}

struct DescBuffer {
    level: usize,
    events: Vec<Event<'static>>,
    useful: bool,
    used_ns: BTreeMap<String, String>,
}

fn merge_ns(into: &mut BTreeMap<String, String>, from: BTreeMap<String, String>) -> Result<(), String> {
    for (prefix, uri) in from {
        if let Some(old) = into.get(&prefix) {
            if *old != uri {
                return Err(format!(
                    "XMP 命名空间前缀冲突：{prefix} 在不同位置绑定到不同 URI，跳过合并"
                ));
            }
        } else {
            into.insert(prefix, uri);
        }
    }
    Ok(())
}

fn record_qname_ns(
    qname: &[u8],
    scopes: &NsScopes,
    used: &mut BTreeMap<String, String>,
    is_attr: bool,
) -> Result<(), String> {
    let (prefix, _) = split_qname(qname);
    if prefix.is_empty() {
        if !is_attr {
            if let Some(default) = scopes.lookup("") {
                if !default.is_empty() {
                    return Err("XMP 合并遇到默认命名空间元素，无法安全提升，跳过合并".into());
                }
            }
        }
        return Ok(());
    }
    let prefix = std::str::from_utf8(prefix)
        .map_err(|_| "XMP 命名空间前缀不是 UTF-8".to_string())?;
    if prefix == "xml" || prefix == "xmlns" {
        return Ok(());
    }
    let uri = scopes
        .lookup(prefix)
        .or_else(|| conventional_ns(prefix));
    if let Some(uri) = uri {
        if !uri.is_empty() {
            if let Some(old) = used.get(prefix) {
                if old != uri {
                    return Err(format!(
                        "XMP 命名空间前缀冲突：{prefix} 绑定到不同 URI，跳过合并"
                    ));
                }
            } else {
                used.insert(prefix.to_string(), uri.to_string());
            }
        }
    }
    Ok(())
}

fn collect_ns_for_start(
    e: &BytesStart<'_>,
    scopes: &NsScopes,
    used: &mut BTreeMap<String, String>,
) -> Result<(), String> {
    record_qname_ns(e.name().as_ref(), scopes, used, false)?;
    for attr in e.attributes() {
        let attr = attr.map_err(|err| format!("XMP 属性解析失败：{err}"))?;
        let key = attr.key.as_ref();
        if key == b"xmlns" || key.starts_with(b"xmlns:") {
            continue;
        }
        record_qname_ns(key, scopes, used, true)?;
    }
    Ok(())
}

/// 统一的属性写出：入参是**已解码**的值，只转义一次，并以字节形式写进标签
/// （`(&[u8], &[u8])` 是 quick-xml 的原始字节构造，不会二次转义）。
fn push_decoded_attr(tag: &mut BytesStart<'static>, key: &[u8], decoded: &str) {
    let escaped = escape(decoded);
    tag.push_attribute((key, escaped.as_bytes()));
}

/// 按命名空间 URI + 局部名过滤一个 start/empty 标签，并把属性值解码后按 XML 规则重新转义
/// （单引号里的双引号、`&`、`<` 都会输出成合法转义，语义保持不变）。
fn filtered_start(
    e: &BytesStart<'_>,
    scopes: &NsScopes,
) -> Result<(BytesStart<'static>, bool), String> {
    let name = std::str::from_utf8(e.name().as_ref())
        .map_err(|_| "XMP 标签名不是 UTF-8".to_string())?
        .to_string();
    let mut filtered: BytesStart<'static> = BytesStart::new(name);
    let mut useful_attr = false;
    for attr in e.attributes() {
        let attr = attr.map_err(|err| format!("XMP 属性解析失败：{err}"))?;
        let key = attr.key.as_ref();
        if key != b"xmlns" && !key.starts_with(b"xmlns:") {
            let (uri, local) = scopes.resolve(key, true);
            if is_dynamic_attr(uri.as_ref(), local) {
                continue;
            }
            if !(is_rdf_uri(uri.as_ref()) && local.eq_ignore_ascii_case(b"about")) {
                useful_attr = true;
            }
        }
        let value = attr
            .unescape_value()
            .map_err(|err| format!("XMP 属性值解析失败：{err}"))?;
        push_decoded_attr(&mut filtered, key, value.as_ref());
    }
    Ok((filtered, useful_attr))
}

/// 把一个 XMP 包过滤后写进 `writer`：去掉动态属性/子树与空的 `rdf:Description`，保留其它
/// 元数据。`inner_only` 只写 RDF 内部内容；`inject` 在第一个 `</rdf:RDF>` 前注入；`add_ns`
/// 追加到 `<rdf:RDF>` 起始标签上（合并额外 XMP 包时需要提升的祖先命名空间）。
fn stream_xmp_packet<W: std::io::Write>(
    packet: &[u8],
    opts: StreamOpts<'_>,
    writer: &mut Writer<W>,
) -> Result<StreamOut, String> {
    let main = !opts.inner_only;
    let mut out = StreamOut::default();
    let mut reader = Reader::from_reader(packet);
    reader.config_mut().check_end_names = true;
    let mut buf = Vec::new();
    let mut scopes = NsScopes::new();
    let mut depth = 0usize;
    let mut rdf_level: Option<usize> = None;
    let mut injected = false;
    let mut skip_until: Option<usize> = None;
    let mut desc: Option<DescBuffer> = None;

    let write_err = |err: std::io::Error| format!("XMP 写出失败：{err}");

    loop {
        let event = match reader.read_event_into(&mut buf) {
            Ok(Event::Eof) => break,
            Ok(event) => event,
            Err(err) => return Err(format!("XMP 解析失败：{err}")),
        };
        let level = depth;
        match event {
            Event::Start(e) => {
                scopes.push_decls(&e)?;
                let name = e.name();
                let (uri, local) = scopes.resolve(name.as_ref(), false);
                if skip_until.is_some() {
                    depth += 1;
                } else if is_dynamic_element(uri.as_ref(), local) {
                    skip_until = Some(level);
                    depth += 1;
                } else {
                    let is_rdf = is_rdf_name(uri.as_ref(), local);
                    if is_rdf && rdf_level.is_none() {
                        rdf_level = Some(level);
                    }
                    let inside_rdf = rdf_level.is_some_and(|rd| level > rd);
                    let visible = main || inside_rdf;
                    // 标准 XMP 的 Description 在 rdf:RDF 下；老设备简化 XMP 可能直接挂在
                    // x:xmpmeta 下（没有 rdf:RDF），同样按描述元素做结构化过滤。
                    let at_top_desc = is_description_name(uri.as_ref(), local)
                        && (rdf_level.is_none()
                            || rdf_level.is_some_and(|rd| level == rd + 1));
                    let (mut filtered, useful_attr) = filtered_start(&e, &scopes)?;
                    if is_rdf && rdf_level == Some(level) && !opts.add_ns.is_empty() {
                        for (prefix, uri) in opts.add_ns {
                            let key = format!("xmlns:{prefix}");
                            push_decoded_attr(&mut filtered, key.as_bytes(), uri);
                        }
                    }
                    if let Some(buffer) = desc.as_mut() {
                        buffer.useful = true;
                        if opts.collect_ns {
                            collect_ns_for_start(&e, &scopes, &mut buffer.used_ns)?;
                        }
                        buffer.events.push(Event::Start(filtered));
                    } else if at_top_desc {
                        let mut used_ns = BTreeMap::new();
                        if opts.collect_ns {
                            collect_ns_for_start(&e, &scopes, &mut used_ns)?;
                        }
                        desc = Some(DescBuffer {
                            level,
                            events: vec![Event::Start(filtered)],
                            useful: useful_attr,
                            used_ns,
                        });
                    } else if visible {
                        if opts.collect_ns {
                            collect_ns_for_start(&e, &scopes, &mut out.used_ns)?;
                        }
                        writer
                            .write_event(Event::Start(filtered))
                            .map_err(write_err)?;
                        if inside_rdf {
                            out.has_content = true;
                        }
                    }
                    depth += 1;
                }
            }
            Event::Empty(e) => {
                scopes.push_decls(&e)?;
                let name = e.name();
                let (uri, local) = scopes.resolve(name.as_ref(), false);
                if skip_until.is_none() && !is_dynamic_element(uri.as_ref(), local) {
                    let inside_rdf = rdf_level.is_some_and(|rd| level > rd);
                    let visible = main || inside_rdf;
                    let (filtered, useful_attr) = filtered_start(&e, &scopes)?;
                    if let Some(buffer) = desc.as_mut() {
                        buffer.useful = true;
                        if opts.collect_ns {
                            collect_ns_for_start(&e, &scopes, &mut buffer.used_ns)?;
                        }
                        buffer.events.push(Event::Empty(filtered));
                    } else if visible {
                        let at_top_desc = is_description_name(uri.as_ref(), local)
                            && (rdf_level.is_none()
                                || rdf_level.is_some_and(|rd| level == rd + 1));
                        if at_top_desc {
                            if useful_attr {
                                if opts.collect_ns {
                                    collect_ns_for_start(&e, &scopes, &mut out.used_ns)?;
                                }
                                writer
                                    .write_event(Event::Empty(filtered))
                                    .map_err(write_err)?;
                                out.has_content = true;
                            }
                        } else {
                            if opts.collect_ns {
                                collect_ns_for_start(&e, &scopes, &mut out.used_ns)?;
                            }
                            writer
                                .write_event(Event::Empty(filtered))
                                .map_err(write_err)?;
                            if inside_rdf {
                                out.has_content = true;
                            }
                        }
                    }
                }
                scopes.pop();
            }
            Event::End(e) => {
                if level == 0 {
                    return Err("XMP 结构异常（多余的结束标签）".into());
                }
                let closed = level - 1;
                depth = closed;
                scopes.pop();
                if let Some(sk) = skip_until {
                    if closed == sk {
                        skip_until = None;
                    }
                } else if let Some(buffer) = desc.as_mut() {
                    if closed == buffer.level {
                        let mut finished = desc.take().expect("desc 缓冲存在");
                        finished.events.push(Event::End(e).into_owned());
                        if finished.useful {
                            merge_ns(&mut out.used_ns, finished.used_ns)?;
                            for event in finished.events {
                                writer.write_event(event).map_err(write_err)?;
                            }
                            out.has_content = true;
                        }
                    } else {
                        buffer.events.push(Event::End(e).into_owned());
                    }
                } else {
                    if main && rdf_level == Some(closed) && !injected {
                        if let Some(inject) = opts.inject {
                            writer.get_mut().write_all(inject).map_err(write_err)?;
                        }
                        injected = true;
                    }
                    let inside_rdf = rdf_level.is_some_and(|rd| closed > rd);
                    if main || inside_rdf {
                        writer.write_event(Event::End(e)).map_err(write_err)?;
                    }
                }
            }
            Event::Text(e) => {
                // 先验证并反转义：非法实体（&bogus; / 裸 &）在过滤阶段直接失败，不把未验证的
                // 原始文本事件写回；即便文本所在子树会被动态过滤丢弃也照样校验。
                let decoded = e
                    .unescape()
                    .map_err(|err| format!("XMP 文本实体非法：{err}"))?;
                if skip_until.is_none() {
                    let inside_rdf = rdf_level.is_some_and(|rd| level > rd);
                    let visible = main || inside_rdf;
                    let normalized = BytesText::new(decoded.as_ref());
                    if let Some(buffer) = desc.as_mut() {
                        if decoded.bytes().any(|b| !b.is_ascii_whitespace()) {
                            buffer.useful = true;
                        }
                        buffer.events.push(Event::Text(normalized.into_owned()));
                    } else if visible {
                        writer
                            .write_event(Event::Text(normalized))
                            .map_err(write_err)?;
                    }
                }
            }
            Event::CData(e) => {
                let raw: &[u8] = &e;
                if raw.windows(3).any(|w| w == b"]]>") {
                    return Err("XMP CDATA 含非法结束序列".into());
                }
                if skip_until.is_none() {
                    let inside_rdf = rdf_level.is_some_and(|rd| level > rd);
                    let visible = main || inside_rdf;
                    if let Some(buffer) = desc.as_mut() {
                        buffer.useful = true;
                        buffer.events.push(Event::CData(e).into_owned());
                    } else if visible {
                        writer.write_event(Event::CData(e)).map_err(write_err)?;
                    }
                }
            }
            Event::Comment(e) => {
                let raw: &[u8] = &e;
                if raw.windows(2).any(|w| w == b"--") || raw.last() == Some(&b'-') {
                    return Err("XMP 注释含非法字符序列".into());
                }
                if skip_until.is_none() {
                    let inside_rdf = rdf_level.is_some_and(|rd| level > rd);
                    let visible = main || inside_rdf;
                    if let Some(buffer) = desc.as_mut() {
                        buffer.events.push(Event::Comment(e).into_owned());
                    } else if visible {
                        writer.write_event(Event::Comment(e)).map_err(write_err)?;
                    }
                }
            }
            Event::Decl(e) => {
                if skip_until.is_none() && desc.is_none() && main {
                    writer.write_event(Event::Decl(e)).map_err(write_err)?;
                }
            }
            Event::PI(e) => {
                if skip_until.is_none() {
                    let inside_rdf = rdf_level.is_some_and(|rd| level > rd);
                    let visible = main || inside_rdf;
                    if let Some(buffer) = desc.as_mut() {
                        buffer.events.push(Event::PI(e).into_owned());
                    } else if visible {
                        writer.write_event(Event::PI(e)).map_err(write_err)?;
                    }
                }
            }
            Event::DocType(_) => {
                return Err("XMP 不允许 DOCTYPE".into());
            }
            Event::Eof => break,
        }
        if depth > MAX_XMP_DEPTH {
            return Err(format!("XMP 嵌套过深（超过 {MAX_XMP_DEPTH} 层）"));
        }
        buf.clear();
    }
    if depth != 0 {
        return Err("XMP 结构异常：存在未闭合的元素".into());
    }
    out.saw_rdf = rdf_level.is_some();
    Ok(out)
}

fn scan_outer_ns(packet: &[u8]) -> Result<HashMap<String, String>, String> {
    let mut reader = Reader::from_reader(packet);
    reader.config_mut().check_end_names = true;
    let mut buf = Vec::new();
    let mut scopes = NsScopes::new();
    let mut depth = 0usize;
    loop {
        let event = match reader.read_event_into(&mut buf) {
            Ok(Event::Eof) => break,
            Ok(event) => event,
            Err(err) => return Err(format!("XMP 解析失败：{err}")),
        };
        match event {
            Event::Start(e) => {
                scopes.push_decls(&e)?;
                let name = e.name();
                let (uri, local) = scopes.resolve(name.as_ref(), false);
                if is_rdf_name(uri.as_ref(), local) {
                    return Ok(scopes.all_bindings());
                }
                depth += 1;
                if depth > MAX_XMP_DEPTH {
                    return Err(format!("XMP 嵌套过深（超过 {MAX_XMP_DEPTH} 层）"));
                }
            }
            Event::Empty(e) => {
                scopes.push_decls(&e)?;
                let name = e.name();
                let (uri, local) = scopes.resolve(name.as_ref(), false);
                if is_rdf_name(uri.as_ref(), local) {
                    return Ok(scopes.all_bindings());
                }
                scopes.pop();
            }
            Event::End(_) => {
                if depth == 0 {
                    return Err("XMP 结构异常（多余的结束标签）".into());
                }
                depth -= 1;
                scopes.pop();
            }
            Event::Text(e) => {
                e.unescape()
                    .map_err(|err| format!("XMP 文本实体非法：{err}"))?;
            }
            Event::DocType(_) => return Err("XMP 不允许 DOCTYPE".into()),
            _ => {}
        }
        buf.clear();
    }
    Err("XMP 缺少 rdf:RDF".into())
}

/// 标签/属性名的命名空间前缀必须有显式声明（`xml` / `xmlns` 内建前缀除外）。
fn validate_qname_prefix(qname: &[u8], scopes: &NsScopes) -> Result<(), String> {
    let (prefix, local) = split_qname(qname);
    if local.is_empty() {
        return Err("XMP 不是良构 XML：标签或属性名为空".into());
    }
    if prefix.is_empty() || prefix == b"xml" || prefix == b"xmlns" {
        return Ok(());
    }
    let prefix = std::str::from_utf8(prefix)
        .map_err(|_| "XMP 不是良构 XML：命名空间前缀不是 UTF-8".to_string())?;
    match scopes.lookup(prefix) {
        Some(uri) if !uri.is_empty() => Ok(()),
        _ => Err(format!(
            "XMP 不是良构 XML：命名空间前缀未声明：{prefix}"
        )),
    }
}

/// 校验 start/empty 标签：名称前缀已声明、属性值实体合法（`&bogus;` / 裸 `&` 报错）、
/// 非 xmlns 属性前缀同样已声明。调用前 `scopes.push_decls(&e)` 已执行。
fn validate_element(e: &BytesStart<'_>, scopes: &NsScopes) -> Result<(), String> {
    validate_qname_prefix(e.name().as_ref(), scopes)?;
    for attr in e.attributes() {
        let attr = attr.map_err(|err| format!("XMP 不是良构 XML：{err}"))?;
        let key = attr.key.as_ref();
        if key == b"xmlns" || key.starts_with(b"xmlns:") {
            continue;
        }
        validate_qname_prefix(key, scopes)?;
        attr.unescape_value()
            .map_err(|err| format!("XMP 不是良构 XML：{err}"))?;
    }
    Ok(())
}

/// 用 quick-xml 独立解析严格校验输出 XML：
/// - 有且只有一个根元素，且完整闭合（根外只能是空白/注释/PI/声明）；
/// - 标签名匹配（`check_end_names`）、嵌套深度受限；
/// - 所有文本与属性值经反转义校验，非法实体（`&bogus;` / 裸 `&`）直接失败；
/// - 元素/属性使用的前缀都在作用域里显式声明（`xml` / `xmlns` 除外）；
/// - 不允许 DOCTYPE、非法注释/CDATA 序列。
fn validate_xmp_xml(xml: &[u8]) -> Result<(), String> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().check_end_names = true;
    let mut buf = Vec::new();
    let mut scopes = NsScopes::new();
    let mut depth = 0usize;
    let mut roots = 0usize;
    let mut root_closed = false;
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Eof) => break,
            Ok(Event::Start(e)) => {
                if depth == 0 {
                    if roots > 0 {
                        return Err("XMP 不是良构 XML：只能有一个根元素".into());
                    }
                    roots += 1;
                }
                scopes.push_decls(&e)?;
                validate_element(&e, &scopes)?;
                depth += 1;
                if depth > MAX_XMP_DEPTH {
                    return Err(format!("XMP 不是良构 XML：嵌套过深（超过 {MAX_XMP_DEPTH} 层）"));
                }
            }
            Ok(Event::Empty(e)) => {
                if depth == 0 {
                    if roots > 0 {
                        return Err("XMP 不是良构 XML：只能有一个根元素".into());
                    }
                    roots += 1;
                    root_closed = true;
                }
                scopes.push_decls(&e)?;
                validate_element(&e, &scopes)?;
                scopes.pop();
            }
            Ok(Event::End(_)) => {
                if depth == 0 {
                    return Err("XMP 不是良构 XML：多余的结束标签".into());
                }
                depth -= 1;
                scopes.pop();
                if depth == 0 {
                    root_closed = true;
                }
            }
            Ok(Event::Text(e)) => {
                let decoded = e
                    .unescape()
                    .map_err(|err| format!("XMP 不是良构 XML：{err}"))?;
                if depth == 0 && decoded.bytes().any(|b| !b.is_ascii_whitespace()) {
                    return Err("XMP 不是良构 XML：根元素外存在文本".into());
                }
            }
            Ok(Event::CData(e)) => {
                let raw: &[u8] = &e;
                if depth == 0 {
                    return Err("XMP 不是良构 XML：根元素外存在 CDATA".into());
                }
                if raw.windows(3).any(|w| w == b"]]>") {
                    return Err("XMP 不是良构 XML：CDATA 含非法结束序列".into());
                }
            }
            Ok(Event::Comment(e)) => {
                let raw: &[u8] = &e;
                if raw.windows(2).any(|w| w == b"--") || raw.last() == Some(&b'-') {
                    return Err("XMP 不是良构 XML：注释含非法字符序列".into());
                }
            }
            Ok(Event::DocType(_)) => {
                return Err("XMP 不是良构 XML：不允许 DOCTYPE".into());
            }
            Ok(_) => {}
            Err(e) => return Err(format!("XMP 不是良构 XML：{e}")),
        }
        buf.clear();
    }
    if roots != 1 || depth != 0 || !root_closed {
        return Err("XMP 不是良构 XML：必须有且只有一个根元素且完整闭合".into());
    }
    Ok(())
}

/// 合并源 XMP 包并写入新的 Motion Photo 描述：输出**单个** XMP 包（一个 APP1 段），
/// 保留源里其它 XMP 元数据（属性、嵌套结构与额外包的命名空间声明），按命名空间 URI +
/// 局部名剔除动态条目；冲突绑定/无法安全提升的输入返回错误（调用方回退原文件）。
fn build_xmp(
    packets: &[Vec<u8>],
    target: Target,
    video_len: usize,
    timestamp_us: i64,
) -> Result<Vec<u8>, String> {
    let description = motion_description(target, video_len, timestamp_us);
    let packets: Vec<&[u8]> = packets
        .iter()
        .map(|packet| trim_xml_packet(packet))
        .filter(|packet| !packet.is_empty())
        .collect();
    if packets.is_empty() {
        let xml = format!(
            r#"<x:xmpmeta xmlns:x="{NS_X}"><rdf:RDF xmlns:rdf="{NS_RDF}">{description}</rdf:RDF></x:xmpmeta>"#
        );
        let xml = xml.into_bytes();
        check_xmp_size(xml.clone())?;
        validate_xmp_xml(&xml)?;
        return Ok(xml);
    }
    if packets.len() > MAX_XMP_PACKETS {
        return Err(format!(
            "源 XMP 包过多（{} 个），超过合并上限 {}",
            packets.len(),
            MAX_XMP_PACKETS
        ));
    }
    let total_in: usize = packets.iter().map(|packet| packet.len()).sum();
    if total_in > MAX_XMP_XML_BYTES.saturating_mul(4) {
        return Err(format!(
            "源 XMP 过大（{total_in} 字节），超过合并前容量预估上限"
        ));
    }

    // 额外包先过滤到缓冲区，并收集它们依赖的命名空间前缀 → URI。
    let mut extra = Vec::new();
    let mut required: BTreeMap<String, String> = BTreeMap::new();
    for packet in &packets[1..] {
        let mut writer = Writer::new(CappedWriter {
            buf: &mut extra,
            limit: MAX_XMP_XML_BYTES,
        });
        let out = stream_xmp_packet(
            packet,
            StreamOpts {
                inner_only: true,
                inject: None,
                add_ns: &[],
                collect_ns: true,
            },
            &mut writer,
        )?;
        if !out.saw_rdf {
            return Err("XMP 缺少 rdf:RDF".into());
        }
        merge_ns(&mut required, out.used_ns)?;
    }

    // 主包外层（x:xmpmeta / rdf:RDF 及以上）已经可见的命名空间：冲突回退，缺少的提升到
    // 主包 rdf:RDF 起始标签上，避免额外包内容丢失祖先绑定。
    let main_outer = scan_outer_ns(packets[0])?;
    let mut add_ns: Vec<(String, String)> = Vec::new();
    for (prefix, uri) in &required {
        match main_outer.get(prefix) {
            Some(existing) if existing != uri => {
                return Err(format!(
                    "XMP 命名空间前缀冲突：{prefix} 在主包与额外包绑定到不同 URI，跳过合并"
                ));
            }
            Some(_) => {}
            None => add_ns.push((prefix.clone(), uri.clone())),
        }
    }

    // 固定插入顺序：先额外包内容、后动态 Description（都在 </rdf:RDF> 前）。这样连续转换两次
    // 时，第二次把旧动态 Description 过滤掉后又在同一位置补回，输出字节保持一致（幂等）。
    let mut injected = extra;
    injected.extend_from_slice(description.as_bytes());
    let mut xml = Vec::new();
    {
        let mut writer = Writer::new(CappedWriter {
            buf: &mut xml,
            limit: MAX_XMP_XML_BYTES,
        });
        let out = stream_xmp_packet(
            packets[0],
            StreamOpts {
                inner_only: false,
                inject: Some(&injected),
                add_ns: &add_ns,
                collect_ns: false,
            },
            &mut writer,
        )?;
        if !out.saw_rdf {
            return Err("XMP 缺少 rdf:RDF".into());
        }
    }
    let xml = check_xmp_size(xml)?;
    validate_xmp_xml(&xml)?;
    Ok(xml)
}

/// 静态主图提取用：结构化过滤单个 XMP 包（保留其它字段）。返回 `None` = 过滤后没有
/// 任何有效元数据（调用方把整个 XMP 段删掉）。解析/容量/良构校验失败 → `Err`。
pub(crate) fn filter_xmp_for_static(packet: &[u8]) -> Result<Option<Vec<u8>>, String> {
    let mut xml = Vec::new();
    let out = {
        let mut writer = Writer::new(CappedWriter {
            buf: &mut xml,
            limit: MAX_XMP_XML_BYTES,
        });
        stream_xmp_packet(
            packet,
            StreamOpts {
                inner_only: false,
                inject: None,
                add_ns: &[],
                collect_ns: false,
            },
            &mut writer,
        )?
    };
    if !out.has_content {
        return Ok(None);
    }
    let xml = check_xmp_size(xml)?;
    validate_xmp_xml(&xml)?;
    Ok(Some(xml))
}

fn check_xmp_size(xml: Vec<u8>) -> Result<Vec<u8>, String> {
    if xml.len() > MAX_XMP_XML_BYTES {
        return Err(format!("合并后的 XMP 过大（{} 字节）", xml.len()));
    }
    Ok(xml)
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

    /// 最小可解析 JPEG：SOI + APP0 + EXIF + 可选 XMP + SOS + 熵数据 + EOI。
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

    /// 严格校验能认出来的最小 `moov`：`mvhd` + 视频轨（`hdlr=vide` + `minf/stbl/stsd` + `stsz` 样本）。
    fn valid_moov() -> Vec<u8> {
        let mvhd = boxed(b"mvhd", &[0u8; 100]);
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
        let mut tkhd = vec![0u8; 20];
        tkhd[12..16].copy_from_slice(&1u32.to_be_bytes());
        let trak = boxed(b"trak", &[boxed(b"tkhd", &tkhd), mdia].concat());
        boxed(b"moov", &[mvhd, trak].concat())
    }

    /// 结构完整（严格校验可通过）的迷你 MP4：ftyp + moov + mdat。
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

    fn jpeg_with_xmp_packets(exif: &[u8], xmps: &[&str]) -> (Vec<u8>, Vec<u8>) {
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
        for x in xmps {
            let mut p = XMP_HEADER.to_vec();
            p.extend_from_slice(x.as_bytes());
            full.extend_from_slice(&segment(0xE1, &p));
        }
        full.extend_from_slice(&scan);
        (full, static_img)
    }

    fn assert_xml_well_formed(xml: &[u8]) {
        let mut reader = quick_xml::Reader::from_reader(xml);
        let mut buf = Vec::new();
        loop {
            match reader.read_event_into(&mut buf) {
                Ok(Event::Eof) => break,
                Ok(_) => buf.clear(),
                Err(e) => panic!("XMP 不是良构 XML：{e}"),
            }
        }
    }

    fn xmp_attr_value(xml: &[u8], key: &[u8]) -> Option<String> {
        let mut reader = quick_xml::Reader::from_reader(xml);
        let mut buf = Vec::new();
        loop {
            match reader.read_event_into(&mut buf) {
                Ok(Event::Eof) => return None,
                Ok(Event::Start(e)) => {
                    for attr in e.attributes() {
                        let attr = attr.expect("XMP 属性可解析");
                        if attr.key.as_ref() == key {
                            return Some(attr.unescape_value().expect("属性值可解码").into_owned());
                        }
                    }
                }
                Ok(Event::Empty(e)) => {
                    for attr in e.attributes() {
                        let attr = attr.expect("XMP 属性可解析");
                        if attr.key.as_ref() == key {
                            return Some(attr.unescape_value().expect("属性值可解码").into_owned());
                        }
                    }
                }
                Ok(_) => {}
                Err(e) => panic!("XMP 不是良构 XML：{e}"),
            }
            buf.clear();
        }
    }

    fn huawei_tail(video_len: usize) -> Vec<u8> {
        let mut tail = vec![0u8; 60];
        let label = b"v6_f12 1234:5678";
        tail[..label.len()].copy_from_slice(label);
        let marker = format!("LIVE_{video_len}");
        tail[40..40 + marker.len()].copy_from_slice(marker.as_bytes());
        assert_eq!(tail.len(), 60);
        tail
    }

    const EXIF: &[u8] = b"\x01\x02\x03\x04EXIF-payload-must-survive\x00\x7f";

    fn count_sub(haystack: &[u8], needle: &[u8]) -> usize {
        if needle.is_empty() || haystack.len() < needle.len() {
            return 0;
        }
        haystack
            .windows(needle.len())
            .filter(|w| *w == needle)
            .count()
    }

    fn contains(haystack: &[u8], needle: &[u8]) -> bool {
        count_sub(haystack, needle) > 0
    }

    fn xmp_text(converted: &[u8]) -> &[u8] {
        let info = crate::live::inspect(converted).expect("输出应被识别为实况");
        let jpeg = &converted[..info.static_len];
        let pos = count_sub(jpeg, XMP_HEADER);
        assert_eq!(pos, 1, "输出主图应只有一个 XMP APP1 段");
        let start = find_bytes(jpeg, XMP_HEADER).expect("应找到 XMP") + XMP_HEADER.len();
        let seg_end = xmp_segment_end(jpeg, start - XMP_HEADER.len()).expect("XMP 段完整");
        &jpeg[start..seg_end]
    }

    fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
        if needle.is_empty() || haystack.len() < needle.len() {
            return None;
        }
        haystack.windows(needle.len()).position(|w| w == needle)
    }

    /// 从 XMP header 起点（APP1 payload 内）找段尾。
    fn xmp_segment_end(jpeg: &[u8], header_pos: usize) -> Option<usize> {
        // header_pos 指向 XMP header 的第一个字节；它前面 4 字节是 FF E1 len_hi len_lo。
        if header_pos < 4 {
            return None;
        }
        let seg_len = u16::from_be_bytes([jpeg[header_pos - 2], jpeg[header_pos - 1]]) as usize;
        let seg_start = header_pos - 4;
        let end = seg_start + 2 + seg_len;
        (end <= jpeg.len()).then_some(end)
    }

    fn google_v1_xmp(video_len: usize, timestamp: Option<i64>) -> String {
        match timestamp {
            Some(ts) => format!(
                r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="{NS_RDF}"><rdf:Description rdf:about="" xmlns:GCamera="{NS_GCAMERA}" GCamera:MicroVideo="1" GCamera:MicroVideoVersion="1" GCamera:MicroVideoOffset="{video_len}" GCamera:MicroVideoPresentationTimestampUs="{ts}" /></rdf:RDF></x:xmpmeta>"#
            ),
            None => format!(
                r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="{NS_RDF}"><rdf:Description rdf:about="" xmlns:GCamera="{NS_GCAMERA}" GCamera:MicroVideo="1" GCamera:MicroVideoVersion="1" GCamera:MicroVideoOffset="{video_len}" /></rdf:RDF></x:xmpmeta>"#
            ),
        }
    }

    #[test]
    fn google_target_from_v1_produces_clean_motion_v2_container() {
        let video = mp4(64);
        let xmp = google_v1_xmp(video.len(), Some(123_456));
        let (jpeg, _static_img) = jpeg_parts(EXIF, Some(&xmp));
        let mut source = jpeg.clone();
        source.extend_from_slice(&video);

        let out = convert_bytes(&source, Target::Google).expect("应能转换到 Google 目标");
        let info = crate::live::inspect(&out).expect("输出应被识别为实况照片");
        assert_eq!(info.kind, crate::live::LiveKind::MotionV2);
        assert_eq!(info.video_offset, info.static_len);
        assert_eq!(info.video_len, video.len());
        assert_eq!(
            out.len(),
            info.static_len + video.len(),
            "视频结束即 EOF，不附加任何尾部"
        );
        assert_eq!(crate::live::extract_video_bytes(&out), Some(video.as_slice()), "MP4 逐字节保留");
        assert_eq!(&out[out.len() - video.len()..], video.as_slice());

        let main = &out[..info.static_len];
        assert!(contains(main, EXIF), "EXIF 必须逐字节保留");
        assert!(
            contains(main, &[0x12, 0x34, 0xFF, 0x00, 0x56, 0x78]),
            "JPEG 像素/扫描段不能被重编码或改写"
        );
        assert!(main.ends_with(&[0xFF, 0xD9]), "主图以 EOI 结束");

        let xmp = xmp_text(&out);
        assert_eq!(count_sub(xmp, b"GCamera:MotionPhoto=\"1\""), 1);
        assert_eq!(count_sub(xmp, b"GCamera:MotionPhotoVersion=\"1\""), 1);
        assert_eq!(
            count_sub(xmp, b"GCamera:MotionPhotoPresentationTimestampUs=\"123456\""),
            1,
            "源时间戳应保留"
        );
        assert_eq!(count_sub(xmp, b"<Container:Directory>"), 1);
        assert_eq!(count_sub(xmp, b"Item:Semantic=\"Primary\""), 1);
        assert_eq!(count_sub(xmp, b"Item:Semantic=\"MotionPhoto\""), 1);
        assert!(contains(
            xmp,
            format!("Item:Length=\"{}\"", video.len()).as_bytes()
        ));
        assert!(!contains(xmp, b"MicroVideo"), "Google 目标不写小米旧兼容字段");
        assert!(!contains(xmp, b"MicroVideoOffset"));
        assert!(
            out.len() <= source.len() + 1024,
            "输出体积应约等于主图 + 视频 + 新 XMP 增量：{} vs {}",
            out.len(),
            source.len()
        );
    }

    #[test]
    fn xiaomi_target_adds_microvideo_compat_fields() {
        let video = mp4(72);
        let xmp = google_v1_xmp(video.len(), Some(987_654));
        let (jpeg, _) = jpeg_parts(EXIF, Some(&xmp));
        let mut source = jpeg;
        source.extend_from_slice(&video);

        let out = convert_bytes(&source, Target::Xiaomi).expect("应能转换到小米目标");
        let info = crate::live::inspect(&out).expect("输出应被识别为实况照片");
        assert_eq!(info.kind, crate::live::LiveKind::MotionV2);
        assert_eq!(info.video_len, video.len());
        assert_eq!(out.len(), info.static_len + video.len());
        assert_eq!(crate::live::extract_video_bytes(&out), Some(video.as_slice()));
        assert!(contains(&out[..info.static_len], EXIF));

        let xmp = xmp_text(&out);
        assert_eq!(count_sub(xmp, b"GCamera:MotionPhoto=\"1\""), 1);
        assert_eq!(count_sub(xmp, b"GCamera:MicroVideo=\"1\""), 1);
        assert_eq!(count_sub(xmp, b"GCamera:MicroVideoVersion=\"1\""), 1);
        assert_eq!(
            count_sub(
                xmp,
                format!("GCamera:MicroVideoOffset=\"{}\"", video.len()).as_bytes()
            ),
            1
        );
        assert_eq!(
            count_sub(
                xmp,
                b"GCamera:MicroVideoPresentationTimestampUs=\"987654\""
            ),
            1
        );
        assert_eq!(
            count_sub(xmp, b"GCamera:MotionPhotoPresentationTimestampUs=\"987654\""),
            1
        );
        assert_eq!(count_sub(xmp, b"<Container:Directory>"), 1);
        // 不写任何未经真机验证的厂商私有字段。
        assert!(!contains(xmp, b"oppo:"));
        assert!(!contains(xmp, b"OPPO:"));
        assert!(!contains(xmp, b"vivo:"));
        assert!(!contains(xmp, b"SEF"));
    }

    #[test]
    fn huawei_60b_live_tail_is_excluded_from_output() {
        let video = mp4(48);
        let tail = huawei_tail(video.len());
        let xmp = google_v1_xmp(video.len(), None);
        let (jpeg, _) = jpeg_parts(EXIF, Some(&xmp));
        let mut source = jpeg;
        source.extend_from_slice(&video);
        source.extend_from_slice(&tail);
        assert!(crate::live::inspect(&source).is_some());

        let out = convert_bytes(&source, Target::Google).expect("带 60B LIVE_ 尾的源也能转换");
        let info = crate::live::inspect(&out).expect("输出应被识别为实况");
        assert_eq!(info.video_len, video.len(), "视频长度不含 60B 尾");
        assert_eq!(crate::live::extract_video_bytes(&out), Some(video.as_slice()));
        assert_eq!(out.len(), info.static_len + video.len(), "输出以视频结束（无 LIVE_ 尾）");
        assert!(!contains(&out, b"LIVE_"), "厂商尾部不应出现在转换产物里");
        let xmp = xmp_text(&out);
        assert!(
            contains(xmp, b"GCamera:MotionPhotoPresentationTimestampUs=\"0\""),
            "源无时间戳时用 0"
        );
    }

    #[test]
    fn re_conversion_is_idempotent_and_preserves_other_xmp() {
        let video = mp4(56);
        let v2 = format!(
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="{NS_RDF}"><rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:GCamera="{NS_GCAMERA}" xmlns:Container="{NS_CONTAINER}" xmlns:Item="{NS_ITEM}" xmp:CreatorTool="OrbDropCam" GCamera:MotionPhoto="1" GCamera:MotionPhotoVersion="1" GCamera:MotionPhotoPresentationTimestampUs="-1"><dc:title><rdf:Alt><rdf:li xml:lang="x-default">Cats &amp; Dogs</rdf:li></rdf:Alt></dc:title><Container:Directory><rdf:Seq><rdf:li rdf:parseType="Resource"><Container:Item Item:Mime="image/jpeg" Item:Semantic="Primary" Item:Length="0" Item:Padding="0"/></rdf:li><rdf:li rdf:parseType="Resource"><Container:Item Item:Mime="video/mp4" Item:Semantic="MotionPhoto" Item:Length="80" Item:Padding="0"/></rdf:li></rdf:Seq></Container:Directory></rdf:Description></rdf:RDF></x:xmpmeta>"#
        );
        let (jpeg, _) = jpeg_parts(EXIF, Some(&v2));
        let mut source = jpeg;
        source.extend_from_slice(&video);

        let first = convert_bytes(&source, Target::Google).expect("首次转换成功");
        let xmp = xmp_text(&first);
        assert!(contains(xmp, b"xmp:CreatorTool=\"OrbDropCam\""), "其它 XMP 属性保留");
        assert!(contains(xmp, b"Cats &amp; Dogs"), "其它 XMP 结构与转义保留");
        assert_eq!(count_sub(xmp, b"GCamera:MotionPhoto=\"1\""), 1);
        assert_eq!(count_sub(xmp, b"<Container:Directory>"), 1);
        assert_eq!(count_sub(xmp, b"GCamera:MotionPhotoPresentationTimestampUs=\"-1\""), 1);

        let second = convert_bytes(&first, Target::Google).expect("再转换成功");
        assert_eq!(second, first, "已符合 Google V2 的输入再转换应字节一致（幂等）");
        assert_eq!(crate::live::extract_video_bytes(&second), Some(video.as_slice()));
        let xmp2 = xmp_text(&second);
        assert_eq!(count_sub(xmp2, b"GCamera:MotionPhoto=\"1\""), 1);
        assert_eq!(count_sub(xmp2, b"<Container:Directory>"), 1);
        assert_eq!(count_sub(xmp2, b"xmp:CreatorTool=\"OrbDropCam\""), 1);
        assert_eq!(count_sub(xmp2, b"Cats &amp; Dogs"), 1);

        // Google 输出再转小米：仍是单个 XMP，两套字段各一份，不累积旧条目。
        let xiaomi = convert_bytes(&first, Target::Xiaomi).expect("Google → 小米转换成功");
        let xmp3 = xmp_text(&xiaomi);
        assert_eq!(count_sub(xmp3, b"GCamera:MotionPhoto=\"1\""), 1);
        assert_eq!(count_sub(xmp3, b"GCamera:MicroVideo=\"1\""), 1);
        assert_eq!(count_sub(xmp3, b"<Container:Directory>"), 1);
        assert_eq!(count_sub(xmp3, b"GCamera:MicroVideoOffset=\""), 1);
        assert!(contains(xmp3, b"xmp:CreatorTool=\"OrbDropCam\""));

        // 小米输出再转回 Google：旧 MicroVideo 字段应被替换干净，不残留厂商兼容声明。
        let back = convert_bytes(&xiaomi, Target::Google).expect("小米 → Google 转换成功");
        let xmp4 = xmp_text(&back);
        assert_eq!(count_sub(xmp4, b"GCamera:MotionPhoto=\"1\""), 1);
        assert_eq!(count_sub(xmp4, b"<Container:Directory>"), 1);
        assert!(!contains(xmp4, b"MicroVideo"), "回 Google 目标不保留 MicroVideo 字段");
        assert!(contains(xmp4, b"xmp:CreatorTool=\"OrbDropCam\""));
    }

    #[test]
    fn live_photo_file_name_normalizes_mp_suffix() {
        assert_eq!(live_photo_file_name("foo.jpg"), "foo_MP.jpg");
        assert_eq!(live_photo_file_name("foo_MP.jpg"), "foo_MP.jpg");
        assert_eq!(live_photo_file_name("foo.jpeg"), "foo_MP.jpg");
        assert_eq!(live_photo_file_name("foo_MP.jpeg"), "foo_MP.jpg");
        assert_eq!(live_photo_file_name("foo.HEIC"), "foo_MP.jpg");
        assert_eq!(live_photo_file_name("foo"), "foo_MP.jpg");
        assert_eq!(live_photo_file_name("dir/foo.png"), "foo_MP.jpg");
        assert_eq!(live_photo_file_name("图片.png"), "图片_MP.jpg");
        assert_eq!(live_photo_file_name("fooMP.jpg"), "fooMP_MP.jpg");
        assert_eq!(live_photo_file_name("   "), "live_MP.jpg");
        assert_eq!(live_photo_file_name("_MP.jpg"), "_MP.jpg");

        let long = format!("{}.jpg", "a".repeat(300));
        let name = live_photo_file_name(&long);
        assert!(name.ends_with("_MP.jpg"), "{name}");
        assert!(name.len() <= 200, "净化后的名字不超过落盘上限：{}", name.len());

        // 超长中文名：为 `_MP.jpg` 预留空间后按 UTF-8 字符边界裁剪，保留词干、不丢成 live_MP.jpg。
        let chinese = format!("{}.jpg", "照片".repeat(120));
        let name = live_photo_file_name(&chinese);
        assert!(name.ends_with("_MP.jpg"), "{name}");
        assert!(name.len() <= 200, "超长中文名超过上限：{}", name.len());
        assert!(name.starts_with("照片照片"), "词干必须保留：{name}");
        assert_ne!(name, "live_MP.jpg");
        assert!(std::str::from_utf8(name.as_bytes()).is_ok());
    }

    fn profile(manufacturer: &str, brand: &str) -> DeviceProfile {
        DeviceProfile {
            manufacturer: manufacturer.to_string(),
            brand: brand.to_string(),
            model: String::new(),
            sdk_int: 35,
            release: "15".into(),
            display: "test".into(),
            props: RomProps::default(),
            galleries: HashMap::new(),
        }
    }

    fn xiaomi_profile(miui_code: &str, gallery: i64) -> DeviceProfile {
        let mut p = profile("Xiaomi", "Redmi");
        p.props.miui_ui_version_code = Some(miui_code.to_string());
        p.galleries.insert(MIUI_GALLERY_PKG.to_string(), gallery);
        p
    }

    #[test]
    fn profile_target_matrix() {
        assert_eq!(
            resolve_target(&profile("Google", "google")),
            Some(Target::Google)
        );
        assert_eq!(
            resolve_target(&profile("AOSP", "aosp")),
            Some(Target::Google),
            "明显 AOSP-like 也算 Google 目标"
        );

        assert_eq!(
            resolve_target(&xiaomi_profile("816", 407_622)),
            Some(Target::Xiaomi),
            "HyperOS >= 816 且 gallery > 407621"
        );
        assert_eq!(
            resolve_target(&xiaomi_profile("816", 407_621)),
            None,
            "gallery 必须严格大于 407621"
        );
        assert_eq!(
            resolve_target(&xiaomi_profile("815", 999_999)),
            None,
            "MIUI / 低于 816 回退原文件"
        );
        assert_eq!(
            resolve_target(&xiaomi_profile("unknown", 407_622)),
            None,
            "ROM 属性无法解析回退"
        );
        let mut missing_gallery = profile("Xiaomi", "Xiaomi");
        missing_gallery.props.miui_ui_version_code = Some("816".into());
        assert_eq!(resolve_target(&missing_gallery), None, "缺相册版本回退");
        let mut missing_code = profile("Redmi", "Redmi");
        missing_code.galleries.insert(MIUI_GALLERY_PKG.into(), 407_700);
        assert_eq!(resolve_target(&missing_code), None, "缺 ROM 属性回退");

        for (m, b) in [
            ("OPPO", "OPPO"),
            ("OnePlus", "OnePlus"),
            ("realme", "realme"),
            ("samsung", "samsung"),
            ("vivo", "vivo"),
            ("iQOO", "iQOO"),
            ("HUAWEI", "HUAWEI"),
            ("HONOR", "HONOR"),
            ("", ""),
            ("Acme", "Acme"),
        ] {
            assert_eq!(resolve_target(&profile(m, b)), None, "{m}/{b} 应回退原文件");
        }
        // 缺失字段（空 profile）也必须安全回退。
        assert_eq!(resolve_target(&DeviceProfile::default()), None);
        assert_eq!(vendor_of(&DeviceProfile::default()), Vendor::Unknown);

        // 品牌字段要优先于泛化的 `manufacturer=Android`（避免把明确的小米/OPPO 误判成 Google-like）。
        let mut hmm = profile("Android", "Xiaomi");
        hmm.props.miui_ui_version_code = Some("816".into());
        hmm.galleries.insert(MIUI_GALLERY_PKG.into(), 407_700);
        assert_eq!(vendor_of(&hmm), Vendor::Xiaomi);
        assert_eq!(resolve_target(&hmm), Some(Target::Xiaomi));

        // 未知品牌不能仅凭 display 里的 aosp_ 开启自动转换。
        let mut aosp = profile("Unknown", "unknown");
        aosp.display = "aosp_arm64-userdebug 14".into();
        assert_eq!(vendor_of(&aosp), Vendor::Unknown);
        assert_eq!(resolve_target(&aosp), None);

        // 厂商信息冲突 / ROM 属性与品牌不符：保守回退。
        assert_eq!(vendor_of(&profile("Google", "samsung")), Vendor::Unknown);
        assert_eq!(resolve_target(&profile("Google", "samsung")), None);
        let mut conflict = profile("Xiaomi", "Xiaomi");
        conflict.props.emui = Some("EMUI 14".into());
        assert_eq!(vendor_of(&conflict), Vendor::Unknown);
        assert_eq!(resolve_target(&conflict), None);
        // 老荣耀机型 manufacturer=HUAWEI + magic 属性仍归 Honor（保留既有优先级）。
        let mut old_honor = profile("HUAWEI", "HONOR");
        old_honor.props.magic = Some("8.0".into());
        assert_eq!(vendor_of(&old_honor), Vendor::Honor);
        // manufacturer=Android + brand=Xiaomi 仍归 Xiaomi（明确品牌优先于泛化 Android）。
        assert_eq!(vendor_of(&profile("Android", "Xiaomi")), Vendor::Xiaomi);
    }

    #[test]
    fn conversion_rejects_corrupt_non_jpeg_and_gainmap_inputs() {
        assert!(convert_bytes(b"not a jpeg", Target::Google).is_err());
        assert!(convert_bytes(b"", Target::Google).is_err());

        let video = mp4(40);
        let xmp = google_v1_xmp(video.len(), None);
        let (jpeg, _) = jpeg_parts(EXIF, Some(&xmp));
        let mut source = jpeg.clone();
        source.extend_from_slice(&video);
        let truncated = &source[..source.len() - 12];
        assert!(
            convert_bytes(truncated, Target::Google).is_err(),
            "截断的 MP4 必须拒绝转换"
        );

        // Ultra HDR / GainMap 声明（hdrgm:Version）→ 保守回退，绝不生成丢 GainMap 的坏文件。
        let hdr_xmp = format!(
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="{NS_RDF}"><rdf:Description rdf:about="" xmlns:GCamera="{NS_GCAMERA}" xmlns:hdrgm="http://ns.adobe.com/hdr-gain-map/1.0/" GCamera:MotionPhoto="1" hdrgm:Version="1.0" /></rdf:RDF></x:xmpmeta>"#
        );
        let (hdr_jpeg, _) = jpeg_parts(EXIF, Some(&hdr_xmp));
        let mut hdr_source = hdr_jpeg;
        hdr_source.extend_from_slice(&video);
        assert!(crate::live::inspect(&hdr_source).is_some());
        let err = convert_bytes(&hdr_source, Target::Google).unwrap_err();
        assert!(err.contains("GainMap") || err.contains("Ultra HDR"), "{err}");

        // 带非实况 MPF（多图 / GainMap 索引）的主图 + 追加 MP4 → 回退。
        let mut mpf_payload = b"MPF\0".to_vec();
        mpf_payload.extend_from_slice(b"II*\0\x08\0\0\0\x00\0");
        let mpf_seg = segment(0xE2, &mpf_payload);
        let app0 = segment(0xE0, b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0");
        let mut exif_payload = b"Exif\0\0".to_vec();
        exif_payload.extend_from_slice(EXIF);
        let exif_seg = segment(0xE1, &exif_payload);
        let mut scan = segment(0xDA, &[0x01, 0x01, 0x00, 0x00, 0x3F, 0x00]);
        scan.extend_from_slice(&[0x12, 0x34, 0xFF, 0xD9]);
        let mut mpf_jpeg = vec![0xFF, 0xD8];
        mpf_jpeg.extend_from_slice(&app0);
        mpf_jpeg.extend_from_slice(&exif_seg);
        mpf_jpeg.extend_from_slice(&mpf_seg);
        mpf_jpeg.extend_from_slice(&scan);
        let mut mpf_source = mpf_jpeg;
        mpf_source.extend_from_slice(&video);
        assert!(crate::live::inspect(&mpf_source).is_some());
        let err = convert_bytes(&mpf_source, Target::Google).unwrap_err();
        assert!(err.contains("MPF"), "{err}");

        // 扩展 XMP → 回退。
        let mut ext_payload = b"http://ns.adobe.com/xmp/extension/\0".to_vec();
        ext_payload.extend_from_slice(b"GUID-extended");
        let ext_seg = segment(0xE1, &ext_payload);
        let mut ext_jpeg = vec![0xFF, 0xD8];
        ext_jpeg.extend_from_slice(&app0);
        ext_jpeg.extend_from_slice(&exif_seg);
        let mut xmp_payload = XMP_HEADER.to_vec();
        xmp_payload.extend_from_slice(xmp.as_bytes());
        ext_jpeg.extend_from_slice(&segment(0xE1, &xmp_payload));
        ext_jpeg.extend_from_slice(&ext_seg);
        ext_jpeg.extend_from_slice(&scan);
        let mut ext_source = ext_jpeg;
        ext_source.extend_from_slice(&video);
        assert!(crate::live::inspect(&ext_source).is_some());
        let err = convert_bytes(&ext_source, Target::Google).unwrap_err();
        assert!(err.contains("扩展 XMP"), "{err}");
    }

    #[test]
    fn convert_for_save_reads_live_files_and_skips_other_cases() {
        let dir = crate::test_support::TestDir::new("live_convert");
        let video = mp4(32);
        let xmp = google_v1_xmp(video.len(), Some(42));
        let (jpeg, _) = jpeg_parts(EXIF, Some(&xmp));
        let mut source = jpeg.clone();
        source.extend_from_slice(&video);
        let live_path = dir.join("received.jpg");
        std::fs::write(&live_path, &source).unwrap();

        let google = profile("Google", "google");
        let converted =
            convert_for_save(&live_path, "相册/图片.jpg", &google).expect("Google 目标应转换");
        assert_eq!(converted.name, "图片_MP.jpg");
        assert!(crate::live::inspect(&converted.bytes).is_some());
        assert_eq!(
            crate::live::extract_video_bytes(&converted.bytes),
            Some(video.as_slice())
        );

        let oppo = profile("OPPO", "OPPO");
        assert!(
            convert_for_save(&live_path, "received.jpg", &oppo).is_none(),
            "OPPO 不在自动转换范围，回退原文件"
        );

        let mut old_sdk = google.clone();
        old_sdk.sdk_int = 28;
        assert!(
            convert_for_save(&live_path, "received.jpg", &old_sdk).is_none(),
            "API < 29 走 SAF 原流程，不转换"
        );

        let plain_path = dir.join("plain.jpg");
        std::fs::write(&plain_path, &jpeg).unwrap();
        assert!(
            convert_for_save(&plain_path, "plain.jpg", &google).is_none(),
            "普通 JPEG 不是实况，不转换"
        );

        let hdr_path = dir.join("hdr.jpg");
        let (hdr_jpeg, _) = jpeg_parts(
            EXIF,
            Some(
                r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:GCamera="http://ns.google.com/photos/1.0/camera/" xmlns:hdrgm="http://ns.adobe.com/hdr-gain-map/1.0/" GCamera:MotionPhoto="1" hdrgm:Version="1.0" /></rdf:RDF></x:xmpmeta>"#,
            ),
        );
        let mut hdr_source = hdr_jpeg;
        hdr_source.extend_from_slice(&video);
        std::fs::write(&hdr_path, &hdr_source).unwrap();
        assert!(
            convert_for_save(&hdr_path, "hdr.jpg", &google).is_none(),
            "Ultra HDR 源回退原文件而不是生成坏容器"
        );

        let missing = dir.join("missing.jpg");
        assert!(convert_for_save(&missing, "x.jpg", &google).is_none());
    }

    /// 无 XMP、只有追加 MP4 的实况（部分 OPPO / 华为 / 荣耀 / vivo 形态）：从零合成干净 XMP。
    #[test]
    fn appended_mp4_without_xmp_gets_synthesized_xmp() {
        let video = mp4(64);
        let (jpeg, static_img) = jpeg_parts(EXIF, None);
        let mut source = jpeg;
        source.extend_from_slice(&video);

        for target in [Target::Google, Target::Xiaomi] {
            let out = convert_bytes(&source, target).expect("无 XMP 的追加 MP4 也应能转换");
            let info = crate::live::inspect(&out).expect("输出应被识别为实况");
            assert_eq!(info.kind, crate::live::LiveKind::MotionV2);
            assert_eq!(info.video_len, video.len());
            assert_eq!(info.video_offset, info.static_len);
            assert_eq!(out.len(), info.static_len + video.len());
            assert_eq!(
                crate::live::extract_video_bytes(&out),
                Some(video.as_slice())
            );
            let main = &out[..info.static_len];
            assert!(contains(main, EXIF));
            assert!(contains(main, &static_img[static_img.len() - 8..]));

            let xmp = xmp_text(&out);
            assert_eq!(count_sub(xmp, b"GCamera:MotionPhoto=\"1\""), 1);
            assert_eq!(count_sub(xmp, b"<Container:Directory>"), 1);
            assert!(contains(
                xmp,
                format!("Item:Length=\"{}\"", video.len()).as_bytes()
            ));
            match target {
                Target::Google => assert!(!contains(xmp, b"MicroVideo")),
                Target::Xiaomi => {
                    assert_eq!(count_sub(xmp, b"GCamera:MicroVideo=\"1\""), 1);
                    assert_eq!(
                        count_sub(
                            xmp,
                            format!("GCamera:MicroVideoOffset=\"{}\"", video.len()).as_bytes()
                        ),
                        1
                    );
                }
            }
            let again = convert_bytes(&out, target).expect("再转换成功");
            assert_eq!(again, out, "无 XMP 路径也应幂等");
        }
    }

    fn mpf_live_source_with(video: &[u8], xmp: Option<&str>, num_images: u16) -> Vec<u8> {
        let app0 = segment(0xE0, b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0");
        let mut exif_payload = b"Exif\0\0".to_vec();
        exif_payload.extend_from_slice(EXIF);
        let exif_seg = segment(0xE1, &exif_payload);
        let mut scan = segment(0xDA, &[0x01, 0x01, 0x00, 0x00, 0x3F, 0x00]);
        scan.extend_from_slice(&[0x12, 0x34, 0xFF, 0xD9]);

        let mut tiff = Vec::new();
        tiff.extend_from_slice(b"II");
        tiff.extend_from_slice(&42u16.to_le_bytes());
        tiff.extend_from_slice(&8u32.to_le_bytes());
        tiff.extend_from_slice(&2u16.to_le_bytes());
        tiff.extend_from_slice(&0xB001u16.to_le_bytes());
        tiff.extend_from_slice(&4u16.to_le_bytes());
        tiff.extend_from_slice(&1u32.to_le_bytes());
        tiff.extend_from_slice(&(num_images as u32).to_le_bytes());
        tiff.extend_from_slice(&0xB002u16.to_le_bytes());
        tiff.extend_from_slice(&7u16.to_le_bytes());
        tiff.extend_from_slice(&32u32.to_le_bytes());
        tiff.extend_from_slice(&34u32.to_le_bytes());
        let mp_entry_abs = tiff.len();
        tiff.extend_from_slice(&[0u8; 16]);
        tiff.extend_from_slice(&0u32.to_le_bytes());
        tiff.extend_from_slice(&0u32.to_le_bytes());
        tiff.extend_from_slice(&0u32.to_le_bytes());
        tiff.extend_from_slice(&[0u8; 4]);
        let mut mpf_payload = b"MPF\0".to_vec();
        mpf_payload.extend_from_slice(&tiff);
        let mpf_seg = segment(0xE2, &mpf_payload);

        let mut jpeg = vec![0xFF, 0xD8];
        jpeg.extend_from_slice(&app0);
        jpeg.extend_from_slice(&exif_seg);
        if let Some(x) = xmp {
            let mut p = XMP_HEADER.to_vec();
            p.extend_from_slice(x.as_bytes());
            jpeg.extend_from_slice(&segment(0xE1, &p));
        }
        let mpf_marker_pos = jpeg.len();
        jpeg.extend_from_slice(&mpf_seg);
        jpeg.extend_from_slice(&scan);
        let tiff_pos = mpf_marker_pos + 8;
        let video_pos = jpeg.len();
        let rel = (video_pos - tiff_pos) as u32;
        let entry_file_pos = tiff_pos + mp_entry_abs;
        jpeg[entry_file_pos + 16 + 4..entry_file_pos + 16 + 8]
            .copy_from_slice(&(video.len() as u32).to_le_bytes());
        jpeg[entry_file_pos + 16 + 8..entry_file_pos + 16 + 12].copy_from_slice(&rel.to_le_bytes());
        jpeg.extend_from_slice(video);
        jpeg
    }

    fn mpf_live_source(video: &[u8]) -> Vec<u8> {
        mpf_live_source_with(video, None, 2)
    }

    /// OPPO 的 MPF 实况变体（第二张是 MP4）：转换后丢掉 MPF、只保留 Google V2 容器。
    #[test]
    fn oppo_mpf_live_variant_converts_to_google_v2() {
        let video = mp4(44);
        let source = mpf_live_source(&video);
        let info = crate::live::inspect(&source).expect("MPF 第二张为 MP4 应识别为实况");
        assert_eq!(info.kind, crate::live::LiveKind::Mpf);

        let out = convert_bytes(&source, Target::Google).expect("MPF 实况应能转换");
        let info = crate::live::inspect(&out).expect("输出应被识别为实况");
        assert_eq!(info.kind, crate::live::LiveKind::MotionV2);
        assert_eq!(info.video_len, video.len());
        assert_eq!(out.len(), info.static_len + video.len());
        assert_eq!(
            crate::live::extract_video_bytes(&out),
            Some(video.as_slice())
        );
        let main = &out[..info.static_len];
        assert!(!contains(main, b"MPF\0"), "旧 MPF 段应被去掉");
        assert!(contains(main, EXIF));
        let xmp = xmp_text(&out);
        assert_eq!(count_sub(xmp, b"GCamera:MotionPhoto=\"1\""), 1);
        assert_eq!(count_sub(xmp, b"<Container:Directory>"), 1);
    }

    #[test]
    fn xmp_attribute_values_are_escaped_and_semantics_preserved() {
        let video = mp4(48);
        let xmp = format!(
            r#"<x:xmpmeta xmlns:x="{NS_X}"><rdf:RDF xmlns:rdf="{NS_RDF}"><rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmlns:GCamera="{NS_GCAMERA}" xmp:CreatorTool='Camera "Pro" &amp; &lt;X&gt;' GCamera:MotionPhoto="1" /></rdf:RDF></x:xmpmeta>"#
        );
        let (jpeg, _) = jpeg_parts(EXIF, Some(&xmp));
        let mut source = jpeg;
        source.extend_from_slice(&video);

        let out = convert_bytes(&source, Target::Google).expect("带引号/实体的属性应能转换");
        let xmp = xmp_text(&out);
        assert_xml_well_formed(xmp);
        assert!(
            contains(xmp, b"&quot;"),
            "双引号必须转义，不能裸输出进双引号属性：{}",
            String::from_utf8_lossy(xmp)
        );
        assert!(contains(xmp, b"&amp;"));
        assert!(contains(xmp, b"&lt;"));
        assert_eq!(
            xmp_attr_value(xmp, b"xmp:CreatorTool").as_deref(),
            Some("Camera \"Pro\" & <X>"),
            "属性值语义必须保持一致"
        );

        // 源 XMP 本身不是良构 XML：转换失败回退（由调用方保存原文件）。
        let bad_xmp = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:CreatorTool="unterminated></rdf:Description></rdf:RDF></x:xmpmeta>"#;
        let (jpeg2, _) = jpeg_parts(EXIF, Some(bad_xmp));
        let mut bad_source = jpeg2;
        bad_source.extend_from_slice(&video);
        assert!(convert_bytes(&bad_source, Target::Google).is_err());
    }

    #[test]
    fn xmp_merge_hoists_ancestor_namespaces_and_removes_aliased_container() {
        let video = mp4(48);
        let main_xmp = format!(
            r#"<x:xmpmeta xmlns:x="{NS_X}"><rdf:RDF xmlns:rdf="{NS_RDF}"><rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmlns:GCamera="{NS_GCAMERA}" xmlns:C="{NS_CONTAINER}" xmp:CreatorTool="Main" GCamera:MotionPhoto="1"><C:Directory><rdf:Seq><rdf:li/></rdf:Seq></C:Directory></rdf:Description></rdf:RDF></x:xmpmeta>"#
        );
        // 额外 XMP 包的 `dc` 命名空间声明在祖先 x:xmpmeta 上（不在 Description 上）。
        let extra_xmp = format!(
            r#"<x:xmpmeta xmlns:x="{NS_X}" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:rdf="{NS_RDF}"><rdf:RDF><rdf:Description rdf:about="" dc:title="Extra"/></rdf:RDF></x:xmpmeta>"#
        );
        let (jpeg, _) = jpeg_with_xmp_packets(EXIF, &[&main_xmp, &extra_xmp]);
        let mut source = jpeg;
        source.extend_from_slice(&video);

        let out = convert_bytes(&source, Target::Google).expect("祖先命名空间应提升到主包");
        let xmp = xmp_text(&out);
        assert_xml_well_formed(xmp);
        assert_eq!(
            xmp_attr_value(xmp, b"dc:title").as_deref(),
            Some("Extra"),
            "额外包的元数据必须保留"
        );
        assert!(
            contains(xmp, b"xmlns:dc=\"http://purl.org/dc/elements/1.1/\""),
            "祖先命名空间声明必须提升到主包 rdf:RDF 上"
        );
        assert_eq!(
            count_sub(xmp, b"<Container:Directory>"),
            1,
            "别名前缀 C: 的旧 Container 目录必须被删掉，输出只保留一套动态目录"
        );
        assert!(!contains(xmp, b"C:Directory"));
        assert_eq!(count_sub(xmp, b"</Container:Directory>"), 1);
        assert_eq!(count_sub(xmp, b"xmp:CreatorTool=\"Main\""), 1);
    }

    #[test]
    fn xmp_conflicting_prefix_bindings_fall_back() {
        let video = mp4(48);
        let main_xmp = format!(
            r#"<x:xmpmeta xmlns:x="{NS_X}"><rdf:RDF xmlns:rdf="{NS_RDF}"><rdf:Description xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:CreatorTool="Main"/></rdf:RDF></x:xmpmeta>"#
        );
        let extra_one = format!(
            r#"<x:xmpmeta xmlns:x="{NS_X}" xmlns:rdf="{NS_RDF}" xmlns:p="urn:one"><rdf:RDF><rdf:Description p:note="A"/></rdf:RDF></x:xmpmeta>"#
        );
        let extra_two = format!(
            r#"<x:xmpmeta xmlns:x="{NS_X}" xmlns:rdf="{NS_RDF}" xmlns:p="urn:two"><rdf:RDF><rdf:Description p:note="B"/></rdf:RDF></x:xmpmeta>"#
        );
        let (jpeg, _) = jpeg_with_xmp_packets(EXIF, &[&main_xmp, &extra_one, &extra_two]);
        let mut source = jpeg;
        source.extend_from_slice(&video);
        let err = convert_bytes(&source, Target::Google).unwrap_err();
        assert!(err.contains("冲突"), "{err}");

        // 主包外层与额外包同前缀不同 URI：同样回退。
        let main_conflict = format!(
            r#"<x:xmpmeta xmlns:x="{NS_X}" xmlns:p="urn:main" xmlns:rdf="{NS_RDF}"><rdf:RDF><rdf:Description xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:CreatorTool="Main"/></rdf:RDF></x:xmpmeta>"#
        );
        let extra_use = format!(
            r#"<x:xmpmeta xmlns:x="{NS_X}" xmlns:rdf="{NS_RDF}" xmlns:p="urn:two"><rdf:RDF><rdf:Description p:note="B"/></rdf:RDF></x:xmpmeta>"#
        );
        let (jpeg2, _) = jpeg_with_xmp_packets(EXIF, &[&main_conflict, &extra_use]);
        let mut source2 = jpeg2;
        source2.extend_from_slice(&video);
        let err = convert_bytes(&source2, Target::Google).unwrap_err();
        assert!(err.contains("冲突"), "{err}");
    }

    #[test]
    fn strict_conversion_rejects_dummy_moov_and_incomplete_containers() {
        let video_good = mp4(40);
        let xmp = google_v1_xmp(video_good.len(), None);
        let (jpeg, _) = jpeg_parts(EXIF, Some(&xmp));

        // 不完整 moov（旧式 16 字节占位）+ mdat：探测仍识别，自动转换严格拒绝。
        let dummy_moov = boxed(b"moov", &[0u8; 8]);
        let mut dummy_video = Vec::new();
        dummy_video.extend_from_slice(&16u32.to_be_bytes());
        dummy_video.extend_from_slice(b"ftyp");
        dummy_video.extend_from_slice(b"isom");
        dummy_video.extend_from_slice(&0u32.to_be_bytes());
        dummy_video.extend_from_slice(&dummy_moov);
        dummy_video.extend_from_slice(&16u32.to_be_bytes());
        dummy_video.extend_from_slice(b"mdat");
        dummy_video.extend_from_slice(&[0x33; 8]);
        let mut source = jpeg.clone();
        source.extend_from_slice(&dummy_video);
        assert!(crate::live::inspect(&source).is_some());
        assert!(convert_bytes(&source, Target::Google).is_err());

        // 仅 ftyp + moov（无 mdat）/ 仅 ftyp + mdat（无 moov）：都不转换。
        let mut only_meta = Vec::new();
        only_meta.extend_from_slice(&16u32.to_be_bytes());
        only_meta.extend_from_slice(b"ftyp");
        only_meta.extend_from_slice(b"isom");
        only_meta.extend_from_slice(&0u32.to_be_bytes());
        only_meta.extend_from_slice(&valid_moov());
        let mut src_only_meta = jpeg.clone();
        src_only_meta.extend_from_slice(&only_meta);
        assert!(convert_bytes(&src_only_meta, Target::Google).is_err());

        let mut only_media = Vec::new();
        only_media.extend_from_slice(&16u32.to_be_bytes());
        only_media.extend_from_slice(b"ftyp");
        only_media.extend_from_slice(b"isom");
        only_media.extend_from_slice(&0u32.to_be_bytes());
        only_media.extend_from_slice(&16u32.to_be_bytes());
        only_media.extend_from_slice(b"mdat");
        only_media.extend_from_slice(&[0x33; 8]);
        let mut src_only_media = jpeg;
        src_only_media.extend_from_slice(&only_media);
        assert!(convert_bytes(&src_only_media, Target::Google).is_err());
    }

    #[test]
    fn vendor_tail_and_size_zero_mdat_boundaries_are_exact() {
        let video = mp4(48);
        let tail = huawei_tail(video.len());
        let xmp = google_v1_xmp(video.len(), None);
        let (jpeg, _) = jpeg_parts(EXIF, Some(&xmp));
        let mut source = jpeg;
        source.extend_from_slice(&video);
        source.extend_from_slice(&tail);

        let out = convert_bytes(&source, Target::Xiaomi).expect("显式长度 mdat + LIVE_ 尾可转换");
        let info = crate::live::inspect(&out).expect("输出应被识别为实况");
        assert_eq!(info.video_len, video.len());
        assert_eq!(out.len(), info.static_len + video.len());
        assert!(!contains(&out, b"LIVE_"));
        let out_xmp = xmp_text(&out);
        assert!(contains(
            out_xmp,
            format!("Item:Length=\"{}\"", video.len()).as_bytes()
        ));
        assert!(contains(
            out_xmp,
            format!("GCamera:MicroVideoOffset=\"{}\"", video.len()).as_bytes()
        ));

        // size=0 mdat + 华为 60B 尾：边界有歧义，自动转换回退。
        let (jpeg2, _) = jpeg_parts(EXIF, None);
        let mut body = Vec::new();
        body.extend_from_slice(&16u32.to_be_bytes());
        body.extend_from_slice(b"ftyp");
        body.extend_from_slice(b"isom");
        body.extend_from_slice(&0u32.to_be_bytes());
        body.extend_from_slice(&valid_moov());
        body.extend_from_slice(&0u32.to_be_bytes());
        body.extend_from_slice(b"mdat");
        body.extend_from_slice(&[0x66; 40]);
        let tail2 = huawei_tail(body.len());
        let mut source2 = jpeg2;
        source2.extend_from_slice(&body);
        source2.extend_from_slice(&tail2);
        assert!(crate::live::inspect(&source2).is_some());
        assert!(convert_bytes(&source2, Target::Google).is_err());
    }

    #[test]
    fn gainmap_semantic_with_xml_whitespace_falls_back() {
        let video = mp4(48);
        let xmp = format!(
            r#"<x:xmpmeta xmlns:x="{NS_X}"><rdf:RDF xmlns:rdf="{NS_RDF}"><rdf:Description rdf:about="" xmlns:GCamera="{NS_GCAMERA}" xmlns:Container="{NS_CONTAINER}" xmlns:Item="{NS_ITEM}" GCamera:MotionPhoto="1"><Container:Directory><rdf:Seq><rdf:li><Container:Item Item:Semantic = "GainMap" /></rdf:li></rdf:Seq></Container:Directory></rdf:Description></rdf:RDF></x:xmpmeta>"#
        );
        let (jpeg, _) = jpeg_parts(EXIF, Some(&xmp));
        let mut source = jpeg;
        source.extend_from_slice(&video);
        let err = convert_bytes(&source, Target::Google).unwrap_err();
        assert!(err.contains("GainMap") || err.contains("Ultra HDR"), "{err}");

        // 单引号 + 空白同样能识别。
        let xmp2 = format!(
            r#"<x:xmpmeta xmlns:x="{NS_X}"><rdf:RDF xmlns:rdf="{NS_RDF}"><rdf:Description rdf:about="" xmlns:GCamera="{NS_GCAMERA}" xmlns:Container="{NS_CONTAINER}" xmlns:Item="{NS_ITEM}" GCamera:MotionPhoto="1"><Container:Directory><rdf:Seq><rdf:li><Container:Item Item:Semantic = 'GainMap' /></rdf:li></rdf:Seq></Container:Directory></rdf:Description></rdf:RDF></x:xmpmeta>"#
        );
        let (jpeg2, _) = jpeg_parts(EXIF, Some(&xmp2));
        let mut source2 = jpeg2;
        source2.extend_from_slice(&video);
        assert!(convert_bytes(&source2, Target::Google).is_err());
    }

    #[test]
    fn mpf_requires_exact_two_item_structure_and_allows_xmp_motion() {
        let video = mp4(48);
        // 合法双项 JPEG+MP4，同时带 MotionPhoto XMP：不能因为 LiveKind 优先 XMP 而拒绝。
        let xmp = google_v1_xmp(video.len(), None);
        let source = mpf_live_source_with(&video, Some(&xmp), 2);
        assert!(crate::live::inspect(&source).is_some());
        let out = convert_bytes(&source, Target::Google).expect("合法 MPF + XMP 应可转换");
        let info = crate::live::inspect(&out).expect("输出应识别为实况");
        assert_eq!(info.video_len, video.len());
        assert!(!contains(&out[..info.static_len], b"MPF\0"));
        assert_eq!(count_sub(xmp_text(&out), b"<Container:Directory>"), 1);

        // 多项 MPF（3 张）即使第二张指向 MP4：无法确认，回退。
        let source3 = mpf_live_source_with(&video, None, 3);
        let err = convert_bytes(&source3, Target::Google).unwrap_err();
        assert!(err.contains("MPF") || err.contains("实况"), "{err}");
    }

    #[test]
    fn com_keyword_is_preserved_through_conversion() {
        let video = mp4(40);
        let xmp = google_v1_xmp(video.len(), None);
        let (jpeg, _) = jpeg_parts(EXIF, Some(&xmp));
        let com = segment(0xFE, b"live photo microvideo motionphoto comment");
        let mut source = vec![0xFF, 0xD8];
        source.extend_from_slice(&com);
        source.extend_from_slice(&jpeg[2..]);
        source.extend_from_slice(&video);

        let out = convert_bytes(&source, Target::Google).expect("COM 含关键词不应阻止转换");
        let info = crate::live::inspect(&out).expect("输出应识别为实况");
        assert!(
            contains(&out[..info.static_len], &com),
            "COM 注释必须原样保留"
        );
    }

    #[test]
    fn hostile_mpf_offsets_do_not_panic_and_fall_back() {
        let video = mp4(32);
        let app0 = segment(0xE0, b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0");
        let mut exif_payload = b"Exif\0\0".to_vec();
        exif_payload.extend_from_slice(EXIF);
        let exif_seg = segment(0xE1, &exif_payload);
        let mut scan = segment(0xDA, &[0x01, 0x01, 0x00, 0x00, 0x3F, 0x00]);
        scan.extend_from_slice(&[0x12, 0x34, 0xFF, 0xD9]);

        // IFD 偏移越界（0xFFFFFFF0）与超大 MPEntry 偏移/计数都不应 panic，按无法确认 MPF 回退。
        for mpf_tiff in [
            b"II*\0\xF0\xFF\xFF\xFF\x01\x00".to_vec(),
            b"II*\0\x08\0\0\0\x02\0\x01\xB0\x04\0\x01\0\0\0\x02\0\0\0".to_vec(),
        ] {
            let mut mpf_payload = b"MPF\0".to_vec();
            mpf_payload.extend_from_slice(&mpf_tiff);
            let mut jpeg = vec![0xFF, 0xD8];
            jpeg.extend_from_slice(&app0);
            jpeg.extend_from_slice(&exif_seg);
            jpeg.extend_from_slice(&segment(0xE2, &mpf_payload));
            jpeg.extend_from_slice(&scan);
            let mut source = jpeg;
            source.extend_from_slice(&video);
            assert!(crate::live::inspect(&source).is_some());
            let err = convert_bytes(&source, Target::Google).unwrap_err();
            assert!(err.contains("MPF"), "{err}");
        }
    }

    /// MPF：一合法一异常、多段合法（不唯一）、以及 MPF 指向与严格视频偏移不一致 → 全部回退。
    fn mpf_segment_at(
        tiff_pos: usize,
        target_pos: usize,
        declared_size: usize,
        num_images: u16,
    ) -> Vec<u8> {
        let mut tiff = Vec::new();
        tiff.extend_from_slice(b"II");
        tiff.extend_from_slice(&42u16.to_le_bytes());
        tiff.extend_from_slice(&8u32.to_le_bytes());
        tiff.extend_from_slice(&2u16.to_le_bytes());
        tiff.extend_from_slice(&0xB001u16.to_le_bytes());
        tiff.extend_from_slice(&4u16.to_le_bytes());
        tiff.extend_from_slice(&1u32.to_le_bytes());
        tiff.extend_from_slice(&(num_images as u32).to_le_bytes());
        tiff.extend_from_slice(&0xB002u16.to_le_bytes());
        tiff.extend_from_slice(&7u16.to_le_bytes());
        tiff.extend_from_slice(&32u32.to_le_bytes());
        tiff.extend_from_slice(&34u32.to_le_bytes());
        let mut entries = vec![0u8; 32];
        let rel = target_pos.saturating_sub(tiff_pos) as u32;
        entries[16 + 4..16 + 8].copy_from_slice(&(declared_size as u32).to_le_bytes());
        entries[16 + 8..16 + 12].copy_from_slice(&rel.to_le_bytes());
        tiff.extend_from_slice(&entries);
        let mut payload = b"MPF\0".to_vec();
        payload.extend_from_slice(&tiff);
        segment(0xE2, &payload)
    }

    fn jpeg_with_mpf_specs(video: &[u8], specs: &[Option<u16>]) -> Vec<u8> {
        let app0 = segment(0xE0, b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0");
        let mut exif_payload = b"Exif\0\0".to_vec();
        exif_payload.extend_from_slice(EXIF);
        let exif_seg = segment(0xE1, &exif_payload);
        let mut scan = segment(0xDA, &[0x01, 0x01, 0x00, 0x00, 0x3F, 0x00]);
        scan.extend_from_slice(&[0x12, 0x34, 0xFF, 0xD9]);
        let bad_mpf = || segment(0xE2, b"MPF\0II*\0\x08\0\0\0\x00\0");
        let seg_len = |spec: &Option<u16>| match spec {
            Some(n) => mpf_segment_at(0, 0, 0, *n).len(),
            None => bad_mpf().len(),
        };
        let prefix = 2 + app0.len() + exif_seg.len();
        let total_mpf: usize = specs.iter().map(seg_len).sum();
        let video_pos = prefix + total_mpf + scan.len();
        let mut out = vec![0xFF, 0xD8];
        out.extend_from_slice(&app0);
        out.extend_from_slice(&exif_seg);
        let mut pos = prefix;
        for spec in specs {
            match spec {
                Some(n) => {
                    let seg = mpf_segment_at(pos + 8, video_pos, video.len(), *n);
                    assert_eq!(seg.len(), seg_len(spec));
                    out.extend_from_slice(&seg);
                }
                None => out.extend_from_slice(&bad_mpf()),
            }
            pos += seg_len(spec);
        }
        out.extend_from_slice(&scan);
        out.extend_from_slice(video);
        out
    }

    #[test]
    fn multiple_or_unconfirmed_mpf_segments_fall_back() {
        let video = mp4(44);
        // 一合法 + 一异常 MPF：不能被前一段成功绕过回退。
        let source = jpeg_with_mpf_specs(&video, &[Some(2), None]);
        assert!(crate::live::inspect(&source).is_some(), "探测仍可识别");
        assert!(crate::live::inspect_strict(&source).is_none());
        let err = convert_bytes(&source, Target::Google).unwrap_err();
        assert!(err.contains("MPF"), "{err}");

        // 两段都合法且指向同一 MP4：多 MPF 结构不确定 → 回退。
        let source = jpeg_with_mpf_specs(&video, &[Some(2), Some(2)]);
        assert!(crate::live::inspect(&source).is_some());
        assert!(crate::live::inspect_strict(&source).is_none());
        let err = convert_bytes(&source, Target::Google).unwrap_err();
        assert!(err.contains("MPF"), "{err}");

        // 多辅助项（NumberOfImages=3/4）同样无法确认 → 回退。
        for n in [3u16, 4u16] {
            let source = jpeg_with_mpf_specs(&video, &[Some(n)]);
            assert!(crate::live::inspect_strict(&source).is_none());
            assert!(convert_bytes(&source, Target::Google).is_err());
        }
    }

    #[test]
    fn confirmed_mpf_must_match_strict_video_offset() {
        let video_a = mp4(44);
        let app0 = segment(0xE0, b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0");
        let mut exif_payload = b"Exif\0\0".to_vec();
        exif_payload.extend_from_slice(EXIF);
        let exif_seg = segment(0xE1, &exif_payload);
        let mut scan = segment(0xDA, &[0x01, 0x01, 0x00, 0x00, 0x3F, 0x00]);
        scan.extend_from_slice(&[0x12, 0x34, 0xFF, 0xD9]);

        // 假 MP4 B：Probe 可识别（moov 占位），Strict 拒绝。
        let mut dummy_b = Vec::new();
        dummy_b.extend_from_slice(&16u32.to_be_bytes());
        dummy_b.extend_from_slice(b"ftyp");
        dummy_b.extend_from_slice(b"isom");
        dummy_b.extend_from_slice(&0u32.to_be_bytes());
        dummy_b.extend_from_slice(&boxed(b"moov", &[0u8; 8]));
        dummy_b.extend_from_slice(&(8u32 + 16).to_be_bytes());
        dummy_b.extend_from_slice(b"mdat");
        dummy_b.extend_from_slice(&[0x55; 16]);

        // XMP 的 MicroVideoOffset 指向真视频 A（从文件末尾算 = video_a.len()）。
        let xmp = google_v1_xmp(video_a.len(), None);
        let mut xmp_payload = XMP_HEADER.to_vec();
        xmp_payload.extend_from_slice(xmp.as_bytes());
        let xmp_seg = segment(0xE1, &xmp_payload);
        let mpf_len = mpf_segment_at(0, 0, 0, 2).len();
        let prefix = 2 + app0.len() + exif_seg.len() + xmp_seg.len();
        let b_pos = prefix + mpf_len + scan.len();
        // B 后面塞一段未知类型字节：Probe 在 B 的 mdat 后把未知尾部当尾部、仍能确认 B；
        // Strict 遇到未知顶层盒立刻拒绝。真视频 A 在未知字节之后，由 XMP 偏移指向。
        let junk = b"TAILTAIL";
        let total_len = b_pos + dummy_b.len() + junk.len() + video_a.len();
        let tiff_pos = prefix + 8;
        let mpf_seg = mpf_segment_at(tiff_pos, b_pos, total_len - b_pos, 2);

        let mut source = vec![0xFF, 0xD8];
        source.extend_from_slice(&app0);
        source.extend_from_slice(&exif_seg);
        source.extend_from_slice(&xmp_seg);
        source.extend_from_slice(&mpf_seg);
        source.extend_from_slice(&scan);
        source.extend_from_slice(&dummy_b);
        source.extend_from_slice(junk);
        source.extend_from_slice(&video_a);

        assert!(crate::live::inspect(&source).is_some(), "探测可识别");
        assert!(
            crate::live::inspect_strict(&source).is_none(),
            "确认的 MPF 指向 Probe-valid 但 Strict-invalid 的 B，严格校验必须拒绝"
        );
        let err = convert_bytes(&source, Target::Google).unwrap_err();
        assert!(err.contains("实况") || err.contains("MPF"), "{err}");
    }

    #[test]
    fn final_xmp_validation_rejects_non_well_formed_outputs() {
        assert!(validate_xmp_xml(
            br#"<a xmlns:x="urn:x"><x:b/></a>"#
        )
        .is_ok());
        for bad in [
            r#"<a/><b/>"#,
            r#"<a><p:b/></a>"#,
            r#"<a p:x="1"/>"#,
            r#"<a xmlns:x="urn:x">&bogus;</a>"#,
            r#"<a xmlns:x="urn:x">x & y</a>"#,
            r#"<a xmlns:x="urn:x" x:v="&bogus;"/>"#,
            r#"<a xmlns:x="urn:x" x:v="1 & 2"/>"#,
            r#"<!DOCTYPE a><a/>"#,
            r#"<a><!-- bad -- comment --></a>"#,
        ] {
            assert!(
                validate_xmp_xml(bad.as_bytes()).is_err(),
                "应拒绝非良构 XML：{bad}"
            );
        }
        let open: String = (0..MAX_XMP_DEPTH + 4).map(|_| "<x:n>").collect();
        let close: String = (0..MAX_XMP_DEPTH + 4).map(|_| "</x:n>").collect();
        let deep = format!(r#"<a xmlns:x="urn:x">{open}{close}</a>"#);
        let err = validate_xmp_xml(deep.as_bytes()).unwrap_err();
        assert!(err.contains("嵌套"), "{err}");
    }

    #[test]
    fn conversion_rejects_malformed_or_undeclared_xmp() {
        let video = mp4(48);
        let bad_xmls = [
            // 双根元素
            format!(
                r#"<x:xmpmeta xmlns:x="{NS_X}"><rdf:RDF xmlns:rdf="{NS_RDF}"><rdf:Description xmlns:GCamera="{NS_GCAMERA}" GCamera:MotionPhoto="1"/></rdf:RDF></x:xmpmeta><x:xmpmeta xmlns:x="{NS_X}"/>"#
            ),
            // 未声明前缀（保留的非动态元数据）
            format!(
                r#"<x:xmpmeta xmlns:x="{NS_X}"><rdf:RDF xmlns:rdf="{NS_RDF}"><rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmlns:GCamera="{NS_GCAMERA}" GCamera:MotionPhoto="1" xmp:CreatorTool="X" bad:note="Y"/></rdf:RDF></x:xmpmeta>"#
            ),
            // 非法属性实体 &bogus;
            format!(
                r#"<x:xmpmeta xmlns:x="{NS_X}"><rdf:RDF xmlns:rdf="{NS_RDF}"><rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmlns:GCamera="{NS_GCAMERA}" GCamera:MotionPhoto="1" xmp:CreatorTool="A &bogus; B"/></rdf:RDF></x:xmpmeta>"#
            ),
            // 裸 &（文本）
            format!(
                r#"<x:xmpmeta xmlns:x="{NS_X}"><rdf:RDF xmlns:rdf="{NS_RDF}"><rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmlns:GCamera="{NS_GCAMERA}" GCamera:MotionPhoto="1"><xmp:CreatorTool>A & B</xmp:CreatorTool></rdf:Description></rdf:RDF></x:xmpmeta>"#
            ),
        ];
        for (i, bad) in bad_xmls.iter().enumerate() {
            let (jpeg, _) = jpeg_parts(EXIF, Some(bad));
            let mut source = jpeg;
            source.extend_from_slice(&video);
            assert!(
                convert_bytes(&source, Target::Google).is_err(),
                "用例 {i} 必须回退原文件"
            );
            assert!(
                crate::live::extract_static_bytes(&source).is_err(),
                "用例 {i} 静态提取也必须显式失败"
            );
        }
    }

    #[test]
    fn xmp_merge_escapes_hoisted_namespaces_once_and_is_idempotent() {
        let video = mp4(48);
        let main_xmp = format!(
            r#"<x:xmpmeta xmlns:x="{NS_X}"><rdf:RDF xmlns:rdf="{NS_RDF}"><rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmlns:GCamera="{NS_GCAMERA}" xmp:CreatorTool="Main" GCamera:MotionPhoto="1" /></rdf:RDF></x:xmpmeta>"#
        );
        let extra_one = format!(
            r#"<x:xmpmeta xmlns:x="{NS_X}" xmlns:rdf="{NS_RDF}" xmlns:weird="http://example.com/a&amp;b"><rdf:RDF><rdf:Description rdf:about="" weird:note="A &amp; B &quot;Q&quot;"/></rdf:RDF></x:xmpmeta>"#
        );
        let extra_two = format!(
            r#"<x:xmpmeta xmlns:x="{NS_X}" xmlns:rdf="{NS_RDF}" xmlns:dc="http://purl.org/dc/elements/1.1/"><rdf:RDF><rdf:Description rdf:about="" dc:title="Second"/></rdf:RDF></x:xmpmeta>"#
        );
        let (jpeg, _) = jpeg_with_xmp_packets(EXIF, &[&main_xmp, &extra_one, &extra_two]);
        let mut source = jpeg;
        source.extend_from_slice(&video);

        for target in [Target::Google, Target::Xiaomi] {
            let first = convert_bytes(&source, target).expect("多包转换成功");
            let xmp = xmp_text(&first);
            assert_xml_well_formed(xmp);
            validate_xmp_xml(xmp).expect("输出必须通过严格 XML 校验");
            assert!(
                contains(xmp, b"xmlns:weird=\"http://example.com/a&amp;b\""),
                "命名空间 URI 特殊字符必须只转义一次：{}",
                String::from_utf8_lossy(xmp)
            );
            assert!(!contains(xmp, b"&amp;amp;"), "不能出现二次转义");
            assert_eq!(
                xmp_attr_value(xmp, b"weird:note").as_deref(),
                Some("A & B \"Q\"")
            );
            assert_eq!(xmp_attr_value(xmp, b"dc:title").as_deref(), Some("Second"));

            let second = convert_bytes(&first, target).expect("二次转换成功");
            assert_eq!(second, first, "多包输入连续转换两次输出字节必须一致");
            let extra_pos = find_bytes(xmp, b"dc:title=\"Second\"").expect("额外包内容存在");
            let motion_pos =
                find_bytes(xmp, b"GCamera:MotionPhoto=\"1\"").expect("动态描述存在");
            assert!(
                extra_pos < motion_pos,
                "固定插入顺序：额外包内容在动态 Description 之前"
            );
        }
    }

    #[test]
    fn xmp_depth_and_namespace_budget_fail_closed() {
        let video = mp4(48);

        // 嵌套深度超限：转换、静态过滤、扫描都报错。
        let open: String = (0..MAX_XMP_DEPTH + 4).map(|_| "<x:n>").collect();
        let close: String = (0..MAX_XMP_DEPTH + 4).map(|_| "</x:n>").collect();
        let deep = format!(
            r#"<x:xmpmeta xmlns:x="{NS_X}"><rdf:RDF xmlns:rdf="{NS_RDF}"><rdf:Description rdf:about="" xmlns:GCamera="{NS_GCAMERA}" GCamera:MotionPhoto="1">{open}{close}</rdf:Description></rdf:RDF></x:xmpmeta>"#
        );
        let (jpeg, _) = jpeg_parts(EXIF, Some(&deep));
        let mut source = jpeg;
        source.extend_from_slice(&video);
        let err = convert_bytes(&source, Target::Google).unwrap_err();
        assert!(
            err.contains("嵌套")
                || err.contains("深度")
                || err.contains("动态"),
            "{err}"
        );
        let err = filter_xmp_for_static(deep.as_bytes()).unwrap_err();
        assert!(err.contains("嵌套") || err.contains("深度"), "{err}");
        let err = scan_xmp_packet(deep.as_bytes()).unwrap_err();
        assert!(err.contains("嵌套") || err.contains("深度"), "{err}");

        // 命名空间声明条数超限：扫描/转换都失败回退。
        let decls: String = (0..=MAX_XMP_NS_DECLS)
            .map(|i| format!(" xmlns:p{i}=\"urn:{i}\""))
            .collect();
        let many = format!(
            r#"<x:xmpmeta xmlns:x="{NS_X}"{decls}><rdf:RDF xmlns:rdf="{NS_RDF}"><rdf:Description rdf:about="" xmlns:GCamera="{NS_GCAMERA}" GCamera:MotionPhoto="1"/></rdf:RDF></x:xmpmeta>"#
        );
        let err = scan_xmp_packet(many.as_bytes()).unwrap_err();
        assert!(err.contains("预算"), "{err}");
        assert!(filter_xmp_for_static(many.as_bytes()).is_err());
        let (jpeg, _) = jpeg_parts(EXIF, Some(&many));
        let mut source = jpeg;
        source.extend_from_slice(&video);
        assert!(convert_bytes(&source, Target::Google).is_err());

        // 累计命名空间字节预算（直接构造超长 URI 声明）。
        let mut e = BytesStart::new("a");
        push_decoded_attr(&mut e, b"xmlns:big", &"u".repeat(MAX_XMP_NS_BYTES + 1));
        let mut scopes = NsScopes::new();
        let err = scopes.push_decls(&e).unwrap_err();
        assert!(err.contains("预算"), "{err}");
    }

    #[test]
    fn conversion_over_size_limit_falls_back_without_converting() {
        let dir = crate::test_support::TestDir::new("live_convert_limit");
        let video = mp4(32);
        let xmp = google_v1_xmp(video.len(), None);
        let (jpeg, _) = jpeg_parts(EXIF, Some(&xmp));
        let mut source = jpeg;
        source.extend_from_slice(&video);
        let path = dir.join("live.jpg");
        std::fs::write(&path, &source).unwrap();
        let google = profile("Google", "google");

        // 限制内可转换；源超过自动转换上限（更小的测试闸）→ 回退原文件 None。
        assert!(convert_for_save_with_limit(&path, "x.jpg", &google, source.len() * 2).is_some());
        assert!(
            convert_for_save_with_limit(&path, "x.jpg", &google, source.len() - 1).is_none(),
            "源文件超过转换上限时回退原文件"
        );
        assert!(
            convert_bytes_with_limit(&source, Target::Google, source.len()).is_err(),
            "输出超过上限时转换失败"
        );
        assert_eq!(MAX_CONVERT_BYTES, 64 * 1024 * 1024);
    }

    #[test]
    fn xmp_merge_respects_capacity_preflight_and_hard_limit() {
        // 单包接近 APP1 上限，注入新描述后超过 65504 字节 → 及时失败。
        let video = mp4(48);
        let huge_value = "a".repeat(65_100);
        let xmp = format!(
            r#"<x:xmpmeta xmlns:x="{NS_X}"><rdf:RDF xmlns:rdf="{NS_RDF}"><rdf:Description xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:CreatorTool="{huge_value}"/></rdf:RDF></x:xmpmeta>"#
        );
        let (jpeg, _) = jpeg_parts(EXIF, Some(&xmp));
        let mut source = jpeg;
        source.extend_from_slice(&video);
        let err = convert_bytes(&source, Target::Google).unwrap_err();
        assert!(err.contains("过大") || err.contains("XMP"), "{err}");

        // 多包累计超过合并前容量预估上限：在分词/写出前直接失败。
        let packets = vec![vec![b'a'; 50_000]; 6];
        let err = build_xmp(&packets, Target::Google, 64, 0).unwrap_err();
        assert!(err.contains("容量预估") || err.contains("过大"), "{err}");
    }
}
