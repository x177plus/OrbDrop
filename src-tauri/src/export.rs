//! 把内部文件**变成原样的文件**交给系统：安卓的「保存到手机」与两端的「用系统程序打开」。
//!
//! 收件里推送落盘的是裸字节，原样转发即可；但**会话图片**不是裸图片 —— 它们以封装格式
//! （[`crate::envelope`]）躺在 `chat-vault/blobs/<消息 id>.bin` 里，真正的扩展名在文件头里
//! （见 [`crate::blobs`]）。把这个路径直接交给系统，共享存储里就会出现一个 `<id>.bin`：
//! 二进制、相册不认、双击也打不开 —— 这是真机反馈过的问题。
//!
//! 所以这里分两档：
//!
//! - **封装文件**：解出原始字节，按文件头里的扩展名 + 界面给的显示名落成一份真实文件
//!   （`Pictures/OrbDrop/图片-1.png` 或缓存里的一份 `图片-1.png`），再交出去。
//! - **普通文件**（推送落盘的收件、暂存里选的图、目录）：原样转发，只把显示名净化一遍。
//!
//! 两条出口的寿命不同：`prepare_export`（安卓「保存到手机」）的临时目录随 [`PreparedExport`]
//! 析构删掉；`prepare_open`（两端的「用系统程序打开」）必须把副本留在缓存里 —— 系统程序
//! 可能在我们返回之后才去读它。

#[cfg(any(mobile, test))]
use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// 打开用的缓存副本不是持久数据：超过这个年龄的副本在下一次打开时清掉。
///
/// 正在被别的程序占用的删不掉（Windows 会拒绝），下一次再试 —— 不值得为此报错。
const OPEN_COPY_MAX_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// 交给原生那一跳的东西：一条**真实的、未封装的**文件路径 + 共享存储里该用的显示名。
///
/// `cleanup` = 解封装时建的那个临时目录（析构时删）；原样转发的收件文件没有它。
#[cfg(any(mobile, test))]
pub struct PreparedExport {
    pub path: PathBuf,
    pub name: String,
    cleanup: Option<PathBuf>,
}

#[cfg(any(mobile, test))]
impl Drop for PreparedExport {
    fn drop(&mut self) {
        if let Some(dir) = self.cleanup.take() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

/// 临时文件名必须是不带目录的单一文件名（`replace_bytes` / 转换副本的入参可能来自外部）。
#[cfg(any(mobile, test))]
fn validate_export_file_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name.contains('\0')
        || name.contains('/')
        || name.contains('\\')
        || name.chars().any(|c| c.is_control())
    {
        return Err("临时文件名必须是不带目录的单一文件名".to_string());
    }
    let mut comps = Path::new(name).components();
    match (comps.next(), comps.next()) {
        (Some(std::path::Component::Normal(_)), None) => Ok(()),
        _ => Err("临时文件名必须是不带目录的单一文件名".to_string()),
    }
}

/// 把字节写到 `temp_root` 下独立临时目录的一份 `<name>`，返回 `(路径, 名字, 临时目录)`。
#[cfg(any(mobile, test))]
fn write_export_copy(
    name: &str,
    bytes: &[u8],
    temp_root: &Path,
) -> Result<(PathBuf, String, PathBuf), String> {
    validate_export_file_name(name)?;
    let dir = temp_root.join(format!("orbdrop-export-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).map_err(|e| format!("建临时目录失败：{e}"))?;
    let path = dir.join(name);
    if let Err(e) = std::fs::write(&path, bytes) {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(format!("写临时文件失败：{e}"));
    }
    Ok((path, name.to_string(), dir))
}

#[cfg(any(mobile, test))]
impl PreparedExport {
    /// 把准备结果换成另一份字节（例如接收端实况转换后的 Motion Photo 容器），并改用新显示名。
    ///
    /// 新文件落到 `temp_root` 下独立的临时目录（随本结构析构删除，且仍在 `AppFiles` 认的
    /// `dataDir/OrbDrop` 子树里）；失败时保持原来的路径/名字不动，调用方可以安全回退原文件。
    /// `name` 必须是单一文件名（不带目录分隔符）。
    #[allow(dead_code)]
    pub fn replace_bytes(
        &mut self,
        name: String,
        bytes: &[u8],
        temp_root: &Path,
    ) -> Result<(), String> {
        let (path, name, dir) = write_export_copy(&name, bytes, temp_root)?;
        if let Some(old) = self.cleanup.take() {
            let _ = std::fs::remove_dir_all(old);
        }
        self.path = path;
        self.name = name;
        self.cleanup = Some(dir);
        Ok(())
    }

    /// 生成一份**独立**的转换副本（例如 Live 转换为 `_MP.jpg`），保留原 `PreparedExport`
    /// 的路径/名字/临时目录不动。保存副本失败时可以安全回退保存原文件，不会丢原内容，
    /// 也不会重复发布：两份各自随自身析构清理。
    pub fn with_replaced_bytes(
        &self,
        name: String,
        bytes: &[u8],
        temp_root: &Path,
    ) -> Result<PreparedExport, String> {
        let (path, name, dir) = write_export_copy(&name, bytes, temp_root)?;
        Ok(PreparedExport {
            path,
            name,
            cleanup: Some(dir),
        })
    }
}

/// Rust 侧原始文件归属校验（与 Kotlin `AppFiles.requireOwned` 同口径）：canonical 化后必须
/// 落在应用数据根（Android `<dataDir>/OrbDrop`，即 `config::data_dir()`）或缓存目录之下。
/// 解封装/转换/读取原文件前先过这一道，拒绝任意路径被复制进共享存储。
#[cfg(any(mobile, test))]
pub fn ensure_owned_source(
    source: &Path,
    data_root: &Path,
    cache_root: Option<&Path>,
) -> Result<PathBuf, String> {
    let canonical = std::fs::canonicalize(source)
        .map_err(|e| format!("读不到这份文件：{e}"))?;
    let mut roots: Vec<PathBuf> = Vec::new();
    for root in std::iter::once(Some(data_root)).chain(std::iter::once(cache_root)).flatten() {
        if let Ok(root) = std::fs::canonicalize(root) {
            roots.push(root);
        }
    }
    if roots.iter().any(|root| canonical.starts_with(root)) {
        Ok(canonical)
    } else {
        Err(format!(
            "只能保存应用私有目录里的文件：{}",
            source.display()
        ))
    }
}

/// 转换副本发布状态（Kotlin `Invoke.reject(msg, code)` 的 `code`，经 Tauri `[CODE] - msg` 带回）。
#[cfg(any(mobile, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LivePublishState {
    /// 确定没有已发布条目（未插入 / 占位删除成功 / 保存前校验失败）→ 可安全回退原文件一次。
    NotPublished,
    /// 发布状态未知（删除失败 / 发布后 IPC 异常 / 缺 code 的未知插件错误）→ 不自动重试。
    UnknownState,
}

#[cfg(any(mobile, test))]
pub const ERR_CODE_NOT_PUBLISHED: &str = "NOT_PUBLISHED";
#[cfg(any(mobile, test))]
pub const ERR_CODE_UNKNOWN_STATE: &str = "UNKNOWN_STATE";

/// 一次保存尝试的结构化失败：状态 + 给用户看的原因。
#[cfg(any(mobile, test))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveSaveError {
    pub state: LivePublishState,
    pub message: String,
}

#[cfg(any(mobile, test))]
impl LiveSaveError {
    pub fn not_published(message: impl Into<String>) -> Self {
        Self {
            state: LivePublishState::NotPublished,
            message: message.into(),
        }
    }

    pub fn unknown_state(message: impl Into<String>) -> Self {
        Self {
            state: LivePublishState::UnknownState,
            message: message.into(),
        }
    }

    /// 解析移动插件 reject 文本。Tauri 的 `ErrorResponse::Display` 形如 `[CODE] - message`
    /// （无 code 时只有 message）；只把明确的 `NOT_PUBLISHED` 当作“确定未发布”，其余（含缺
    /// code 的未知错误）保守按“状态未知”处理，宁可如实报错也不重复保存。
    pub fn from_plugin_error(raw: &str) -> Self {
        let strip = |rest: &str| {
            rest.strip_prefix(" - ")
                .or_else(|| rest.strip_prefix("- "))
                .unwrap_or(rest)
                .trim()
                .to_string()
        };
        if let Some(rest) = raw.strip_prefix(&format!("[{ERR_CODE_NOT_PUBLISHED}]")) {
            let message = strip(rest);
            Self::not_published(if message.is_empty() {
                "保存失败".to_string()
            } else {
                message
            })
        } else if let Some(rest) = raw.strip_prefix(&format!("[{ERR_CODE_UNKNOWN_STATE}]")) {
            let message = strip(rest);
            Self::unknown_state(if message.is_empty() {
                "发布状态未知".to_string()
            } else {
                message
            })
        } else {
            Self::unknown_state(if raw.trim().is_empty() {
                "发布状态未知".to_string()
            } else {
                raw.trim().to_string()
            })
        }
    }
}

/// 保存流程：只有转换副本**确定未发布**时才回退原文件再保存一次；状态未知时直接如实报错，
/// 不再自动重试原文件（避免相册里出现重复条目）。没有转换副本时只尝试原文件。
/// `attempt(true)` = 转换副本（live），`attempt(false)` = 原文件。
#[cfg(any(mobile, test))]
pub async fn save_with_live_fallback<T, F, Fut>(
    converted_present: bool,
    mut attempt: F,
) -> Result<T, String>
where
    F: FnMut(bool) -> Fut,
    Fut: Future<Output = Result<T, LiveSaveError>>,
{
    if !converted_present {
        return attempt(false).await.map_err(|e| e.message);
    }
    match attempt(true).await {
        Ok(value) => Ok(value),
        Err(err) if err.state == LivePublishState::UnknownState => Err(format!(
            "转换后的实况照片保存失败，发布状态未知，未自动重试原文件（避免重复保存）：{}",
            err.message
        )),
        Err(err) => match attempt(false).await {
            Ok(value) => Ok(value),
            Err(original) => Err(format!(
                "转换后的实况照片保存失败（{}）；回退保存原文件也失败（{}）",
                err.message, original.message
            )),
        },
    }
}

/// 看一眼这份文件该怎么交出去（见模块注释）。
///
/// `requested` = 界面上的显示名（收件项的文件名 / 会话里那张图的名字）；缺省时退回路径自己的
/// 文件名。`temp_root` 是解封装时的落点（生产上是 `<数据目录>/export`）：必须在原生那一跳
/// 认的那棵子树里（`dataDir` 下的 `OrbDrop`），否则 `AppFiles` 会拒绝。
#[cfg(any(mobile, test))]
pub fn prepare_export(
    source: &Path,
    requested: Option<&str>,
    temp_root: &Path,
) -> Result<PreparedExport, String> {
    if is_enveloped_file(source)? {
        let raw = std::fs::read(source).map_err(|e| format!("读不到这份文件：{e}"))?;
        let (ext, bytes) = crate::envelope::decode_if(&raw)?
            .ok_or_else(|| "这不是一份可保存的图片内容".to_string())?;
        let name = export_name(source, requested, Some(&ext));
        let (path, name, dir) = write_export_copy(&name, &bytes, temp_root)?;
        return Ok(PreparedExport {
            path,
            name,
            cleanup: Some(dir),
        });
    }
    Ok(PreparedExport {
        path: source.to_path_buf(),
        name: export_name(source, requested, None),
        cleanup: None,
    })
}

/// 「用系统程序打开」之前的那一份**真实文件**：会话图片先解封装、按真实扩展名落到
/// `temp_root` 下，返回那份路径；普通文件/目录原样返回，不复制。
///
/// 为什么不能把 `chat-vault/blobs/<id>.bin` 直接交出去：系统按扩展名找程序，`.bin` 没有
/// 对应的查看器；即便找到了，字节也是封装格式。窗口标题里还会写着一个 `<id>.bin`。
///
/// 同一条消息反复打开复用同一个文件名（`<消息 id>-<显示名>`）：外层程序还拿着上一份时
/// 不必换槽；改名失败（被占用）就退回已有的那一份 —— 同一条消息的内容不会变。缓存副本
/// 超过 [`OPEN_COPY_MAX_AGE`] 后，在下一次打开时清掉。
pub fn prepare_open(
    source: &Path,
    requested: Option<&str>,
    temp_root: &Path,
) -> Result<PathBuf, String> {
    // 目录（通知上的「打开目录」）与不存在的路径原样交出去：前者交给文件管理器，后者让
    // 系统那一跳报"文件不存在"，与没有这层封装时一致。
    if !source.is_file() || !is_enveloped_file(source)? {
        return Ok(source.to_path_buf());
    }
    let raw = std::fs::read(source).map_err(|e| format!("读不到这份文件：{e}"))?;
    let (ext, bytes) =
        crate::envelope::decode_if(&raw)?.ok_or_else(|| "这不是一份可打开的文件".to_string())?;
    // 账本（`chat.dat` / `groups.dat`）也是封装文件，但扩展名为空：那不是能交给外部程序的
    // 东西，别把聊天记录解密出来摆进缓存目录。
    if crate::paste::image_ext_of(&format!("x.{ext}")).is_none() {
        return Err("这不是一份可打开的图片内容".to_string());
    }

    let name = export_name(source, requested, Some(&ext));
    std::fs::create_dir_all(temp_root).map_err(|e| format!("建临时目录失败：{e}"))?;
    sweep_open_copies(temp_root);
    let stem = source
        .file_stem()
        .map(|s| crate::transfer::resume::sanitize_file_name(&s.to_string_lossy()))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "open".to_string());
    let path = if name.starts_with(&stem) {
        temp_root.join(&name)
    } else {
        temp_root.join(format!("{stem}-{name}"))
    };

    // 先落 `.part` 再改名：另一个程序看到的永远是完整的一份。
    let part = temp_root.join(format!(".{stem}-{}.part", uuid::Uuid::new_v4().simple()));
    if let Err(e) = std::fs::write(&part, &bytes) {
        let _ = std::fs::remove_file(&part);
        return Err(format!("写临时文件失败：{e}"));
    }
    if let Err(e) = std::fs::rename(&part, &path) {
        let _ = std::fs::remove_file(&part);
        if path.is_file() {
            return Ok(path);
        }
        return Err(format!("写临时文件失败：{e}"));
    }
    Ok(path)
}

/// 会话图片拖到外部应用之前的那一份**真实文件**：封装内容解出原始字节，按界面显示名与
/// 文件头里的真实扩展名落到 `drag_root/<消息 id 那一截>/<显示名>.<真实扩展名>` 并返回它。
///
/// 副本必须留在缓存里：原生拖放交出去的是路径，目标程序可能在 `start_drag_out` 返回之后才
/// 去读它。同一条消息反复拖复用同一份（内容不会变）；外层目录带消息 id，最终文件名仍是
/// 用户可读的显示名（不带 id 前缀）。超过 [`OPEN_COPY_MAX_AGE`] 的旧副本在下一次拖出时清掉。
///
/// 账本（`chat.dat` / `groups.dat`，扩展名为空）不能被当成图片解密后摆进缓存目录；扩展名
/// 不是图片的封装内容也一律拒绝。老版本留下的明文图片按扩展名认，仍会按显示名落一份副本。
pub fn prepare_drag_image(
    source: &Path,
    requested: Option<&str>,
    drag_root: &Path,
) -> Result<PathBuf, String> {
    if !source.is_absolute() {
        return Err("图片路径必须是本机绝对路径".into());
    }
    if !source.is_file() {
        return Err(format!("图片内容已不在本机：{}", source.display()));
    }
    let (ext, bytes) = if is_enveloped_file(source)? {
        let raw = std::fs::read(source).map_err(|e| format!("读不到这份图片：{e}"))?;
        let (ext, bytes) = crate::envelope::decode_if(&raw)?
            .ok_or_else(|| "这不是一份可拖出的图片内容".to_string())?;
        if crate::paste::image_ext_of(&format!("x.{ext}")).is_none() {
            return Err("这不是一份可拖出的图片内容".to_string());
        }
        (ext, bytes)
    } else {
        let ext = source
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(crate::paste::image_ext_of)
            .ok_or_else(|| "这不是一份可拖出的图片内容".to_string())?;
        let raw = std::fs::read(source).map_err(|e| format!("读不到这份图片：{e}"))?;
        (ext, raw)
    };

    let name = export_name(source, requested, Some(&ext));
    let key = source
        .file_stem()
        .map(|s| crate::transfer::resume::sanitize_file_name(&s.to_string_lossy()))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "image".to_string());
    std::fs::create_dir_all(drag_root).map_err(|e| format!("建拖拽缓存目录失败：{e}"))?;
    sweep_drag_copies(drag_root);
    let dir = drag_root.join(&key);
    std::fs::create_dir_all(&dir).map_err(|e| format!("建拖拽缓存目录失败：{e}"))?;
    let path = dir.join(&name);
    // 同一条消息的内容不会变：已有的那份直接复用（目标程序可能正拿着它）。
    if path.is_file() {
        return Ok(path);
    }
    // 先落 `.part` 再改名：另一个程序看到的永远是完整的一份。
    let part = dir.join(format!(".{}.part", uuid::Uuid::new_v4().simple()));
    if let Err(e) = std::fs::write(&part, &bytes) {
        let _ = std::fs::remove_file(&part);
        return Err(format!("写缓存文件失败：{e}"));
    }
    if let Err(e) = std::fs::rename(&part, &path) {
        let _ = std::fs::remove_file(&part);
        if path.is_file() {
            return Ok(path);
        }
        return Err(format!("写缓存文件失败：{e}"));
    }
    Ok(path)
}

/// 清掉过期的拖出缓存（消息目录连同里面的文件一起删；正被别的程序占用的删不掉，下次再说）。
fn sweep_drag_copies(dir: &Path) {
    sweep_drag_copies_at(dir, SystemTime::now());
}

fn sweep_drag_copies_at(dir: &Path, now: SystemTime) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let expired = meta
            .modified()
            .ok()
            .and_then(|at| now.duration_since(at).ok())
            .is_some_and(|age| age > OPEN_COPY_MAX_AGE);
        if !expired {
            continue;
        }
        let path = entry.path();
        if meta.is_dir() {
            let _ = std::fs::remove_dir_all(&path);
        } else {
            let _ = std::fs::remove_file(&path);
        }
    }
}

/// 清掉过期的打开副本（正被别的程序占用的删不掉，下次再说）。
fn sweep_open_copies(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let expired = meta
            .modified()
            .ok()
            .and_then(|at| now.duration_since(at).ok())
            .is_some_and(|age| age > OPEN_COPY_MAX_AGE);
        if expired {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// 只看头 4 个字节（`envelope::MAGIC`）：整份读进来再判会把一个 1 GB 的视频白读一遍。
fn is_enveloped_file(path: &Path) -> Result<bool, String> {
    use std::io::Read as _;
    let mut file = std::fs::File::open(path).map_err(|e| format!("读不到这份文件：{e}"))?;
    let mut magic = [0u8; 4];
    match file.read_exact(&mut magic) {
        Ok(()) => Ok(magic == crate::envelope::MAGIC),
        // 比魔数还短的文件不可能是封装文件（空文件也一样）。
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => Ok(false),
        Err(e) => Err(format!("读不到这份文件：{e}")),
    }
}

/// 共享存储里该用的名字：优先界面给的显示名，退回路径的文件名；只留最后一段（显示名可能来自
/// 对端，`../x` 或 `a/b` 不能变成目录），再过一遍落盘那套净化（`sanitize_file_name`）。
///
/// `ext` 有值 = 这是封装内容，**文件头里的扩展名才是真相**：名字里带的是别的扩展名就换掉
/// （否则会出现 `.png` 的文件里装着 JPEG 字节），名字里没有扩展名就补上。
fn export_name(source: &Path, requested: Option<&str>, ext: Option<&str>) -> String {
    let raw = requested
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            source
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| "文件".to_string());
    let leaf = raw.rsplit(['/', '\\']).next().unwrap_or(&raw);
    let mut name = crate::transfer::resume::sanitize_file_name(leaf);
    if name.is_empty() {
        name = "文件".to_string();
    }
    if let Some(ext) = ext.map(str::trim).filter(|e| !e.is_empty()) {
        let stem = match name.rsplit_once('.') {
            Some((stem, _)) if !stem.is_empty() => stem.to_string(),
            _ => name,
        };
        name = format!("{stem}.{ext}");
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// 每个用例自己的临时根（不碰真实数据目录）。
    fn temp_root(tag: &str) -> crate::test_support::TestDir {
        crate::test_support::TestDir::new(&format!("export_{tag}"))
    }

    fn write_blob(root: &Path, id: &str, ext: &str, bytes: &[u8]) -> PathBuf {
        let path = root.join(format!("{id}.bin"));
        fs::write(&path, crate::envelope::encode(ext, bytes)).unwrap();
        path
    }

    /// 会话图片（封装文件）必须**解出原始字节**、按显示名落成一份临时文件 —— 原样转发的话
    /// 系统相册里就是一个打不开的 `<id>.bin`（真机反馈的那个 bug）。
    #[test]
    fn wrapped_chat_image_is_unwrapped_and_renamed() {
        let root = temp_root("wrapped");
        fs::create_dir_all(&root).unwrap();
        let blob = write_blob(&root, "m1", "png", b"PNG-BYTES");

        let prepared = prepare_export(&blob, Some("图片-1.png"), &root).unwrap();
        assert_eq!(prepared.name, "图片-1.png");
        assert_eq!(fs::read(&prepared.path).unwrap(), b"PNG-BYTES");
        assert_ne!(prepared.path, blob, "不能把封装文件原样交出去");
        assert!(prepared.path.starts_with(&root));

        let dir = prepared.cleanup.clone().expect("封装内容要落一份临时文件");
        drop(prepared);
        assert!(!dir.exists(), "保存完临时目录要清掉");
        fs::remove_dir_all(&root).unwrap();
    }

    /// 文件头里的扩展名才是内容真正的格式：显示名写错了扩展名要换掉。
    #[test]
    fn envelope_ext_wins_over_a_wrong_display_name() {
        let root = temp_root("ext");
        fs::create_dir_all(&root).unwrap();
        let blob = write_blob(&root, "m2", "jpg", b"JPEG-BYTES");

        let prepared = prepare_export(&blob, Some("图片.png"), &root).unwrap();
        assert_eq!(prepared.name, "图片.jpg");
        fs::remove_dir_all(&root).unwrap();
    }

    /// 显示名没有扩展名时补上（否则媒体库会按二进制给它安一个 `.bin`）。
    #[test]
    fn missing_extension_is_filled_from_the_envelope() {
        let root = temp_root("noext");
        fs::create_dir_all(&root).unwrap();
        let blob = write_blob(&root, "m3", "gif", b"GIF-BYTES");

        let prepared = prepare_export(&blob, Some("图片"), &root).unwrap();
        assert_eq!(prepared.name, "图片.gif");
        fs::remove_dir_all(&root).unwrap();
    }

    /// 收件里的普通文件（推送落盘的裸字节）原样转发，不复制、不改名。
    #[test]
    fn plain_inbox_file_is_forwarded_untouched() {
        let root = temp_root("plain");
        fs::create_dir_all(&root).unwrap();
        let raw = root.join("a.jpg");
        fs::write(&raw, b"RAW-JPEG").unwrap();

        let prepared = prepare_export(&raw, Some("a.jpg"), &root).unwrap();
        assert_eq!(prepared.name, "a.jpg");
        assert_eq!(prepared.path, raw);
        assert!(prepared.cleanup.is_none());
        fs::remove_dir_all(&root).unwrap();
    }

    /// 对端给的显示名不能把临时文件带出目录（只留最后一段）。
    #[test]
    fn display_name_cannot_escape_the_temp_dir() {
        let root = temp_root("escape");
        fs::create_dir_all(&root).unwrap();
        let blob = write_blob(&root, "m4", "png", b"X");

        let prepared = prepare_export(&blob, Some("../../evil.png"), &root).unwrap();
        assert_eq!(prepared.name, "evil.png");
        assert_eq!(
            prepared.path.parent(),
            Some(prepared.cleanup.as_deref().unwrap())
        );
        fs::remove_dir_all(&root).unwrap();
    }

    /// 比魔数还短的文件（空文件/小文件）不是封装文件：按普通文件转发。
    #[test]
    fn short_file_is_not_treated_as_enveloped() {
        let root = temp_root("short");
        fs::create_dir_all(&root).unwrap();
        let raw = root.join("tiny");
        fs::write(&raw, b"x").unwrap();

        let prepared = prepare_export(&raw, Some("tiny.bin"), &root).unwrap();
        assert_eq!(prepared.path, raw);
        assert!(prepared.cleanup.is_none());
        fs::remove_dir_all(&root).unwrap();
    }

    /// 「用系统程序打开」会话图片：必须先解封装、按文件头里的真实扩展名落一份 —— 把
    /// `<id>.bin` 直接交给系统就是用户反馈的那个"`.bin` 打不开"。
    #[test]
    fn opening_a_wrapped_chat_image_gets_the_real_extension() {
        let root = temp_root("open");
        fs::create_dir_all(&root).unwrap();
        let blob = write_blob(&root, "m1", "png", b"PNG-BYTES");

        let opened = prepare_open(&blob, Some("图片-1.png"), &root).unwrap();
        assert_ne!(opened, blob, "不能把封装文件原样交给系统");
        assert_eq!(opened.extension().unwrap(), "png");
        assert_eq!(fs::read(&opened).unwrap(), b"PNG-BYTES");
        assert!(opened.starts_with(&root));
        fs::remove_dir_all(&root).unwrap();
    }

    /// 同一条消息再打开一次：复用同一份缓存副本，不在缓存里堆一串新文件。
    #[test]
    fn reopening_a_blob_reuses_the_same_copy() {
        let root = temp_root("reopen");
        fs::create_dir_all(&root).unwrap();
        let blob = write_blob(&root, "m1", "jpg", b"JPEG-BYTES");

        let first = prepare_open(&blob, Some("图片-1.png"), &root).unwrap();
        let second = prepare_open(&blob, Some("图片-1.png"), &root).unwrap();
        assert_eq!(first, second);
        assert_eq!(
            first.extension().unwrap(),
            "jpg",
            "文件头里的扩展名才是真相"
        );
        assert_eq!(fs::read(&second).unwrap(), b"JPEG-BYTES");
        fs::remove_dir_all(&root).unwrap();
    }

    /// 封装账本（`chat.dat` / `groups.dat`，扩展名为空）不能被当成图片解密后交给外部程序。
    #[test]
    fn an_enveloped_ledger_is_not_opened_as_an_image() {
        let root = temp_root("ledger");
        fs::create_dir_all(&root).unwrap();
        let ledger = root.join("chat.dat");
        fs::write(&ledger, crate::envelope::encode("", b"CHAT-DATA")).unwrap();

        let err = prepare_open(&ledger, Some("chat.dat"), &root).unwrap_err();
        assert!(err.contains("图片"), "{err}");
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1, "不能多出一份明文");
        fs::remove_dir_all(&root).unwrap();
    }

    /// 转换结果替换进临时文件：新内容落到 `temp_root` 的新临时目录、旧临时目录被清掉，
    /// 析构时新临时目录也清掉；失败时不破坏原来的准备结果。
    #[test]
    fn replace_bytes_swaps_to_a_cleaned_temp_file() {
        let root = temp_root("replace");
        fs::create_dir_all(&root).unwrap();
        let blob = write_blob(&root, "m1", "jpg", b"ORIGINAL");
        let mut prepared = prepare_export(&blob, Some("a.jpg"), &root).unwrap();
        let old_dir = prepared.cleanup.clone().unwrap();

        prepared
            .replace_bytes("a_MP.jpg".to_string(), b"CONVERTED", &root)
            .unwrap();
        assert_eq!(prepared.name, "a_MP.jpg");
        assert_eq!(fs::read(&prepared.path).unwrap(), b"CONVERTED");
        assert!(prepared.path.starts_with(&root));
        assert!(!old_dir.exists(), "替换后旧临时目录要清掉");
        let new_dir = prepared.cleanup.clone().unwrap();
        assert_ne!(new_dir, old_dir);

        // 写失败（name 带目录分隔符到不存在的子目录）保留原结果。
        let before_path = prepared.path.clone();
        let before_name = prepared.name.clone();
        let err = prepared
            .replace_bytes("nested/x.jpg".to_string(), b"X", &root)
            .unwrap_err();
        assert!(err.contains("单一文件名"), "{err}");
        assert_eq!(prepared.path, before_path);
        assert_eq!(prepared.name, before_name);
        assert_eq!(fs::read(&prepared.path).unwrap(), b"CONVERTED");

        // 其它非单一文件名也一律拒绝（反斜杠、点目录、空名、控制字符）。
        for bad in ["nested/x.jpg", "nested\\x.jpg", "..", "", "a\0b"] {
            let err = prepared
                .replace_bytes(bad.to_string(), b"X", &root)
                .unwrap_err();
            assert!(err.contains("单一文件名"), "{bad:?}: {err}");
        }
        assert_eq!(prepared.path, before_path);
        assert_eq!(prepared.name, before_name);

        drop(prepared);
        assert!(!new_dir.exists(), "析构时新临时目录也要清掉");
    }

    /// 转换副本独立管理：保留原 `PreparedExport` 的路径/名字/原内容；副本析构只清自己的目录。
    #[test]
    fn with_replaced_bytes_keeps_original_prepared_intact() {
        let root = temp_root("converted_copy");
        fs::create_dir_all(&root).unwrap();
        let blob = write_blob(&root, "m1", "jpg", b"ORIGINAL-BYTES");
        let prepared = prepare_export(&blob, Some("a.jpg"), &root).unwrap();
        let original_dir = prepared.cleanup.clone().unwrap();

        let converted = prepared
            .with_replaced_bytes("a_MP.jpg".to_string(), b"CONVERTED-BYTES", &root)
            .unwrap();
        assert_eq!(converted.name, "a_MP.jpg");
        assert_eq!(fs::read(&converted.path).unwrap(), b"CONVERTED-BYTES");
        assert_ne!(converted.path, prepared.path);
        // 原文件仍是可用的原内容，没有被覆盖或清掉。
        assert_eq!(prepared.name, "a.jpg");
        assert_eq!(fs::read(&prepared.path).unwrap(), b"ORIGINAL-BYTES");
        assert!(original_dir.exists());
        let converted_dir = converted.cleanup.clone().unwrap();

        drop(converted);
        assert!(!converted_dir.exists(), "副本析构只清自己的临时目录");
        assert!(original_dir.exists(), "原临时目录必须仍然保留");
        assert_eq!(fs::read(&prepared.path).unwrap(), b"ORIGINAL-BYTES");
        drop(prepared);
        assert!(!original_dir.exists());
        fs::remove_dir_all(&root).unwrap();
    }

    /// 原始文件归属校验：只允许 dataDir/OrbDrop 与 cacheDir 之下（canonical 后比较）。
    #[test]
    fn ensure_owned_source_matches_kotlin_owned_roots() {
        let root = temp_root("owned");
        let data_root = root.join("data/OrbDrop");
        let cache_root = root.join("cache");
        let outside = root.join("outside");
        fs::create_dir_all(data_root.join("received")).unwrap();
        fs::create_dir_all(&cache_root).unwrap();
        fs::create_dir_all(&outside).unwrap();
        let in_data = data_root.join("received/a.jpg");
        let in_cache = cache_root.join("paste/b.jpg");
        let outside_file = outside.join("c.jpg");
        fs::create_dir_all(in_cache.parent().unwrap()).unwrap();
        fs::write(&in_data, b"A").unwrap();
        fs::write(&in_cache, b"B").unwrap();
        fs::write(&outside_file, b"C").unwrap();

        assert!(ensure_owned_source(&in_data, &data_root, Some(&cache_root)).is_ok());
        assert!(ensure_owned_source(&in_cache, &data_root, Some(&cache_root)).is_ok());
        // 没有 cacheRoot 时缓存目录里的文件也应被拒。
        assert!(ensure_owned_source(&in_cache, &data_root, None).is_err());
        let err = ensure_owned_source(&outside_file, &data_root, Some(&cache_root)).unwrap_err();
        assert!(err.contains("应用私有目录"), "{err}");
        // 词法上看起来在 data_root 下、canonical 后跳出到外部：拒绝。
        let sneaky = data_root.join("received/../../../outside/c.jpg");
        assert!(sneaky.exists());
        assert!(ensure_owned_source(&sneaky, &data_root, Some(&cache_root)).is_err());
        // 不存在的文件走读不到错误，同样拒绝。
        assert!(ensure_owned_source(&root.join("missing.jpg"), &data_root, None).is_err());
        fs::remove_dir_all(&root).unwrap();
    }

    /// 转换副本确定未发布（NOT_PUBLISHED）→ 回退原文件一次；发布状态未知（UNKNOWN_STATE）→
    /// 直接如实报错、不重试原件；两次都失败如实合并报错。
    #[test]
    fn save_with_live_fallback_retries_only_when_definitely_not_published() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        // 转换副本成功：不调用原文件。
        let calls = std::cell::RefCell::new(Vec::new());
        let res: Result<&str, String> = runtime.block_on(save_with_live_fallback(true, |use_converted| {
            calls.borrow_mut().push(use_converted);
            async move { Ok("converted-saved") }
        }));
        assert_eq!(res.unwrap(), "converted-saved");
        assert_eq!(*calls.borrow(), vec![true]);

        // 转换副本确定未发布（NOT_PUBLISHED）→ 回退原文件成功。
        let calls = std::cell::RefCell::new(Vec::new());
        let res: Result<&str, String> = runtime.block_on(save_with_live_fallback(true, |use_converted| {
            calls.borrow_mut().push(use_converted);
            async move {
                if use_converted {
                    Err(LiveSaveError::not_published("converted failed"))
                } else {
                    Ok("original-saved")
                }
            }
        }));
        assert_eq!(res.unwrap(), "original-saved");
        assert_eq!(*calls.borrow(), vec![true, false]);

        // 发布状态未知（UNKNOWN_STATE）→ 不重试原件（避免重复保存）。
        let calls = std::cell::RefCell::new(Vec::new());
        let res: Result<&str, String> = runtime.block_on(save_with_live_fallback(true, |use_converted| {
            calls.borrow_mut().push(use_converted);
            async move {
                Err(LiveSaveError::unknown_state("published state uncertain"))
            }
        }));
        let err = res.unwrap_err();
        assert!(err.contains("发布状态未知") && err.contains("published state uncertain"), "{err}");
        assert_eq!(*calls.borrow(), vec![true], "状态未知不能重试原文件");

        // 两次都失败（转换确定未发布 + 原件也失败）：如实合并报错，且只尝试各一次。
        let calls = std::cell::RefCell::new(Vec::new());
        let res: Result<&str, String> = runtime.block_on(save_with_live_fallback(true, |use_converted| {
            calls.borrow_mut().push(use_converted);
            async move {
                if use_converted {
                    Err(LiveSaveError::not_published("converted failed"))
                } else {
                    Err(LiveSaveError::unknown_state("original failed"))
                }
            }
        }));
        let err = res.unwrap_err();
        assert!(err.contains("converted failed") && err.contains("original failed"), "{err}");
        assert_eq!(*calls.borrow(), vec![true, false]);

        // 没有转换副本：只保存原文件一次。
        let calls = std::cell::RefCell::new(Vec::new());
        let res: Result<&str, String> = runtime.block_on(save_with_live_fallback(false, |use_converted| {
            calls.borrow_mut().push(use_converted);
            async move { Ok("original-saved") }
        }));
        assert_eq!(res.unwrap(), "original-saved");
        assert_eq!(*calls.borrow(), vec![false]);
    }

    /// 插件错误文本解析：Tauri `[CODE] - message` → 结构化状态；缺 code 未知错误保守按
    /// UNKNOWN_STATE，只有显式 NOT_PUBLISHED 才允许回退重试。
    #[test]
    fn plugin_save_error_codes_are_parsed_strictly() {
        let np = LiveSaveError::from_plugin_error("[NOT_PUBLISHED] - 保存失败：没有空间");
        assert_eq!(np.state, LivePublishState::NotPublished);
        assert_eq!(np.message, "保存失败：没有空间");

        let unk = LiveSaveError::from_plugin_error("[UNKNOWN_STATE] - 删除占位失败");
        assert_eq!(unk.state, LivePublishState::UnknownState);
        assert_eq!(unk.message, "删除占位失败");

        // 旧插件 / 未分类错误不带 code：不能当作确定未发布去重试。
        let bare = LiveSaveError::from_plugin_error("plugin crashed");
        assert_eq!(bare.state, LivePublishState::UnknownState);
        assert_eq!(bare.message, "plugin crashed");

        let coded_only = LiveSaveError::from_plugin_error("[NOT_PUBLISHED]");
        assert_eq!(coded_only.state, LivePublishState::NotPublished);
        assert_eq!(coded_only.message, "保存失败");
    }

    /// 会话图片拖出：封装内容按显示名与文件头里的真实扩展名落一份留在缓存里的真实文件；
    /// 最终文件名不带消息 id 前缀，同一条消息重复拖复用同一份。
    #[test]
    fn drag_image_unwraps_with_display_name_and_real_extension() {
        let root = temp_root("drag_unwrap");
        let blobs = root.join("blobs");
        fs::create_dir_all(&blobs).unwrap();
        let blob = write_blob(&blobs, "msg-42", "jpg", b"JPEG-BYTES");
        let drag_root = root.join("drag");

        let path = prepare_drag_image(&blob, Some("图片-1.png"), &drag_root).unwrap();
        assert_ne!(path, blob, "不能把封装文件原样交给目标程序");
        assert!(path.starts_with(&drag_root));
        assert_eq!(path.file_name().unwrap(), "图片-1.jpg", "显示名 + 文件头里的真实扩展名");
        assert_eq!(path.parent().unwrap().file_name().unwrap(), "msg-42", "外层目录带消息 id");
        assert_eq!(fs::read(&path).unwrap(), b"JPEG-BYTES");
        assert!(path.is_file(), "缓存副本必须留在盘上供目标程序读取");
        fs::remove_dir_all(&root).unwrap();
    }

    /// 同一条消息反复拖：复用同一份缓存，不在缓存里堆一串新文件。
    #[test]
    fn dragging_the_same_blob_again_reuses_the_cached_copy() {
        let root = temp_root("drag_reuse");
        let blobs = root.join("blobs");
        fs::create_dir_all(&blobs).unwrap();
        let blob = write_blob(&blobs, "m1", "png", b"PNG-BYTES");
        let drag_root = root.join("drag");

        let first = prepare_drag_image(&blob, Some("截图"), &drag_root).unwrap();
        let second = prepare_drag_image(&blob, Some("截图"), &drag_root).unwrap();
        assert_eq!(first, second);
        assert_eq!(first.file_name().unwrap(), "截图.png");
        let names: Vec<_> = fs::read_dir(first.parent().unwrap())
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(names.len(), 1, "同一目录下只有一份缓存文件");
        fs::remove_dir_all(&root).unwrap();
    }

    /// 过期缓存按 7 天清理（目录与文件都删），新鲜的保留。
    #[test]
    fn drag_cache_sweeps_expired_entries_and_keeps_fresh_ones() {
        let root = temp_root("drag_sweep");
        let drag_root = root.join("drag");
        fs::create_dir_all(drag_root.join("old-msg")).unwrap();
        fs::write(drag_root.join("old-msg/old.png"), b"OLD").unwrap();
        fs::write(drag_root.join("stale.png"), b"STALE").unwrap();
        fs::create_dir_all(drag_root.join("fresh-msg")).unwrap();
        fs::write(drag_root.join("fresh-msg/fresh.png"), b"FRESH").unwrap();

        // 把「现在」拨到 8 天后：先确认过期条目（目录与散文件）都会被清掉。
        let future = SystemTime::now() + OPEN_COPY_MAX_AGE + Duration::from_secs(60);
        sweep_drag_copies_at(&drag_root, future);
        assert!(!drag_root.join("old-msg").exists());
        assert!(!drag_root.join("stale.png").exists());
        assert!(!drag_root.join("fresh-msg").exists());

        // 新建一份，按真实 now 扫：刚写入的条目必须保留。
        fs::create_dir_all(drag_root.join("fresh-msg")).unwrap();
        fs::write(drag_root.join("fresh-msg/fresh.png"), b"FRESH").unwrap();
        sweep_drag_copies_at(&drag_root, SystemTime::now());
        assert!(drag_root.join("fresh-msg/fresh.png").exists());
        fs::remove_dir_all(&root).unwrap();
    }

    /// 封装账本 / 非图片封装内容 / 非法路径都不能被解出来摆进缓存目录。
    #[test]
    fn drag_image_rejects_ledgers_non_images_and_bad_paths() {
        let root = temp_root("drag_reject");
        let blobs = root.join("blobs");
        fs::create_dir_all(&blobs).unwrap();
        let drag_root = root.join("drag");

        let ledger = blobs.join("chat.dat");
        fs::write(&ledger, crate::envelope::encode("", b"CHAT-DATA")).unwrap();
        let err = prepare_drag_image(&ledger, Some("chat.dat"), &drag_root).unwrap_err();
        assert!(err.contains("图片"), "{err}");

        let text = blobs.join("m2.bin");
        fs::write(&text, crate::envelope::encode("txt", b"TEXT")).unwrap();
        let err = prepare_drag_image(&text, Some("m2.txt"), &drag_root).unwrap_err();
        assert!(err.contains("图片"), "{err}");

        let plain = blobs.join("notes.txt");
        fs::write(&plain, b"NOT-AN-IMAGE").unwrap();
        let err = prepare_drag_image(&plain, Some("notes.txt"), &drag_root).unwrap_err();
        assert!(err.contains("图片"), "{err}");

        assert!(!drag_root.exists(), "拒绝的路径不能在缓存里留下任何文件");

        let missing = blobs.join("missing.bin");
        let err = prepare_drag_image(&missing, Some("missing.png"), &drag_root).unwrap_err();
        assert!(err.contains("不在本机"), "{err}");

        let relative = Path::new("m1.bin");
        let err = prepare_drag_image(relative, Some("图片.png"), &drag_root).unwrap_err();
        assert!(err.contains("绝对路径"), "{err}");
        fs::remove_dir_all(&root).unwrap();
    }

    /// 老版本留下的明文图片（迁移回退时才有）仍能拖出，并同样按显示名落一份缓存。
    #[test]
    fn drag_image_accepts_legacy_plaintext_image() {
        let root = temp_root("drag_legacy");
        let blobs = root.join("blobs");
        fs::create_dir_all(&blobs).unwrap();
        let legacy = blobs.join("old-1.png");
        fs::write(&legacy, b"PNG-RAW").unwrap();
        let drag_root = root.join("drag");

        let path = prepare_drag_image(&legacy, Some("旧图.png"), &drag_root).unwrap();
        assert_eq!(path.file_name().unwrap(), "旧图.png");
        assert_eq!(fs::read(&path).unwrap(), b"PNG-RAW");
        fs::remove_dir_all(&root).unwrap();
    }

    /// 普通文件（收件里的原样字节）与目录原样交出去：不复制、不改名。
    #[test]
    fn opening_a_plain_file_or_directory_returns_it_untouched() {
        let root = temp_root("plain_open");
        fs::create_dir_all(&root).unwrap();
        let raw = root.join("a.jpg");
        fs::write(&raw, b"RAW-JPEG").unwrap();

        assert_eq!(prepare_open(&raw, Some("a.jpg"), &root).unwrap(), raw);
        assert_eq!(prepare_open(&root, None, &root).unwrap(), root.pathbuf());
        fs::remove_dir_all(&root).unwrap();
    }
}