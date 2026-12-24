use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling;
use tracing_subscriber::prelude::*;
use tracing_subscriber::{fmt, EnvFilter};

use crate::config::data_dir;

/// 非阻塞文件写入器的 guard 必须活到进程结束（tracing-appender 的要求）：它负责把
/// 队列刷盘，绑成 `_guard` 这种立即丢弃的绑定等于提前结束这个职责。日志文件建了却
/// 长期没有内容时，这里是第一个要看的地方。
///
/// 用 `Mutex<Option<_>>` 而不是 `OnceLock<_>`：退出路径（托盘菜单）要把它**取出来丢掉**
/// 才能刷盘，而 `OnceLock` 里的东西取不出来。
static LOG_GUARD: Mutex<Option<WorkerGuard>> = Mutex::new(None);

/// 启动链路上一旦 panic，必须留下痕迹：**同步**追加一行到 `logs/crash.log`。
///
/// 刻意不走 tracing：它的文件写入是异步刷盘的（队列 + 后台线程），abort 或异常退出
/// 时队列里的内容会直接丢掉 —— release 构建又没有控制台可看，用户侧就只剩
/// "启动一闪就没了、什么提示都没有"。
pub fn record_crash(path: &Path, message: &str) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(f, "{} {message}", chrono::Local::now().to_rfc3339());
    }
}

/// 崩溃记录文件的位置：数据目录不可写时退到系统临时目录，总之要留下东西。
fn crash_log_path() -> PathBuf {
    let dir = data_dir().join("logs");
    if std::fs::create_dir_all(&dir).is_ok() {
        dir.join("crash.log")
    } else {
        std::env::temp_dir().join("orbdrop-crash.log")
    }
}

fn install_panic_recorder() {
    let path = crash_log_path();
    std::panic::set_hook(Box::new(move |info| {
        let message = format!("panic: {info}");
        record_crash(&path, &message);
        eprintln!("OrbDrop {message}");
    }));
}

/// 日志文件**保留几天**。
///
/// 为什么必须有这个数：`rolling::daily` 是两参数便捷函数，它**不带保留策略** ——
/// `tracing_appender` 的 builder 默认 `max_files: None`，而 prune 只在 `Some` 时才跑，
/// 于是每过一天就多一个 `orbdrop.log.<日期>` 且**谁也不删**：一个天天开着的机器就是
/// 一条只涨不落的曲线（实测本机 30 天 72 MB、单日峰值 19 MB）。日志是给人看故障的，
/// 不是给机器攒历史 —— 14 天足够回溯"上周那台设备为什么连不上"。
///
/// 注意 prune 也只在**跨天轮转那一刻**发生（`tracing_appender` 自己的行为）：一个进程
/// 连开 30 天不会中途清文件，但它一天最多留一份新文件，所以上限仍然是 14 份。
const LOG_KEEP_FILES: usize = 14;

/// 日志目录总大小上限（只计 `orbdrop.log*` 滚动文件）。保留 14 天之外再按总量兜底：
/// 单日日志量很大时，不必等 14 天才回收到 100 MB 以内。
const LOG_MAX_BYTES: u64 = 100 * 1024 * 1024;

/// 每写入这么多字节就检查一次总量，不必等跨天轮转。
const LOG_PRUNE_EVERY_BYTES: u64 = 4 * 1024 * 1024;

fn prune_log_files(dir: &Path) {
    prune_log_files_with_limits(dir, LOG_KEEP_FILES, LOG_MAX_BYTES);
}

/// 删除最旧的 `orbdrop.log*`，直到份数与总字节数都不超限。
///
/// 最新一份可能正被 tracing-appender 打开写入（Windows 上删不掉，也不应该删），
/// 所以始终保留它。其它文件（`crash.log` / `update.log`）不动。
fn prune_log_files_with_limits(dir: &Path, keep_files: usize, max_bytes: u64) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(String, PathBuf, u64)> = entries
        .filter_map(|entry| {
            let entry = entry.ok()?;
            if !entry.file_type().ok()?.is_file() {
                return None;
            }
            let name = entry.file_name().into_string().ok()?;
            if name != "orbdrop.log" && !name.starts_with("orbdrop.log.") {
                return None;
            }
            let size = entry.metadata().ok()?.len();
            Some((name, entry.path(), size))
        })
        .collect();
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let keep_files = keep_files.max(1);
    let mut remaining = files.len();
    let mut total: u64 = files.iter().map(|(_, _, size)| *size).sum();
    for (_, path, size) in files.iter().take(files.len().saturating_sub(1)) {
        if remaining <= keep_files && total <= max_bytes {
            break;
        }
        if fs::remove_file(path).is_ok() {
            total = total.saturating_sub(*size);
            remaining -= 1;
        }
    }
}

/// 把 tracing-appender 的文件写入再包一层：每累计写满 4 MiB 检查一次总量，
/// 让长时间不重启的进程也能及时裁掉最旧的日志。
struct PruningFileAppender {
    inner: rolling::RollingFileAppender,
    dir: PathBuf,
    written: u64,
}

impl Write for PruningFileAppender {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let written = self.inner.write(buf)?;
        let before = self.written;
        self.written = before.saturating_add(written as u64);
        if before / LOG_PRUNE_EVERY_BYTES != self.written / LOG_PRUNE_EVERY_BYTES {
            prune_log_files(&self.dir);
        }
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Initialize tracing with daily rolling file appender in the data dir /logs.
pub fn init_log() {
    install_panic_recorder();

    let log_dir = data_dir().join("logs");
    if let Err(e) = std::fs::create_dir_all(&log_dir) {
        eprintln!("Failed to create log directory {log_dir:?}: {e}");
        return;
    }
    prune_log_files(&log_dir);

    let file_appender = match rolling::RollingFileAppender::builder()
        .rotation(rolling::Rotation::DAILY)
        .filename_prefix("orbdrop.log")
        .max_log_files(LOG_KEEP_FILES)
        .build(&log_dir)
    {
        Ok(appender) => appender,
        Err(e) => {
            // 建不出带保留策略的 appender（目录权限之类）时**不降级成无保留策略的那个**
            // ——那正是这次要修的东西。退成只有 stdout：功能照旧，只是没有文件日志。
            eprintln!("Failed to open log file in {log_dir:?}: {e}");
            return;
        }
    };
    let file_appender = PruningFileAppender {
        inner: file_appender,
        dir: log_dir,
        written: 0,
    };
    let (file_writer, guard) = tracing_appender::non_blocking(file_appender);
    if let Ok(mut slot) = LOG_GUARD.lock() {
        *slot = Some(guard);
    }

    tracing_subscriber::registry()
        .with(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .with(fmt::Layer::new().with_writer(file_writer).json())
        .with(fmt::Layer::new().with_writer(std::io::stdout))
        .init();
}

/// 把队列里剩下的日志刷进文件——退出路径（托盘菜单的「退出」）在把进程带走前调用。
///
/// `AppHandle::exit` 最后落到 `std::process::exit`：静态量不会被 drop，`LOG_GUARD`
/// 的刷盘职责就此消失，最后几行（包括"谁把进程关掉的"这条）会连着队列一起没了。
/// 取出即 Drop，而 `WorkerGuard` 的 Drop 正是"关掉后台线程 + 刷盘"。
pub fn flush() {
    let guard = LOG_GUARD.lock().ok().and_then(|mut slot| slot.take());
    drop(guard);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_log_dir(tag: &str) -> crate::test_support::TestDir {
        crate::test_support::TestDir::new(&format!("log_{tag}"))
    }

    fn write_file(dir: &Path, name: &str, bytes: usize) {
        fs::write(dir.join(name), vec![b'x'; bytes]).unwrap();
    }

    fn log_names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn prune_keeps_newest_and_respects_file_count() {
        let dir = temp_log_dir("count");
        write_file(&dir, "orbdrop.log.2026-12-01", 10);
        write_file(&dir, "orbdrop.log.2026-12-02", 10);
        write_file(&dir, "orbdrop.log.2026-12-03", 10);
        write_file(&dir, "orbdrop.log.2026-12-04", 10);
        write_file(&dir, "crash.log", 10);

        prune_log_files_with_limits(&dir, 2, u64::MAX);

        assert_eq!(
            log_names(&dir),
            vec![
                "crash.log",
                "orbdrop.log.2026-12-03",
                "orbdrop.log.2026-12-04",
            ]
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn prune_enforces_total_size_but_keeps_newest() {
        let dir = temp_log_dir("size");
        write_file(&dir, "orbdrop.log.2026-12-01", 40);
        write_file(&dir, "orbdrop.log.2026-12-02", 40);
        write_file(&dir, "orbdrop.log.2026-12-03", 40);

        prune_log_files_with_limits(&dir, 10, 50);

        assert_eq!(log_names(&dir), vec!["orbdrop.log.2026-12-03"]);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn prune_keeps_newest_even_when_it_exceeds_cap() {
        let dir = temp_log_dir("oversize");
        write_file(&dir, "orbdrop.log.2026-12-01", 60);
        write_file(&dir, "orbdrop.log.2026-12-02", 100);

        prune_log_files_with_limits(&dir, 10, 50);

        assert_eq!(log_names(&dir), vec!["orbdrop.log.2026-12-02"]);
        let _ = fs::remove_dir_all(dir);
    }
}
