//! 测试共用的临时目录守卫与状态包装。
//!
//! - `TestDir` / `TestFile`：在系统临时目录下建 `orbdrop_<tag>_<uuid>`，离开作用域时递归删除；
//!   正在 panic（测试失败）或设置 `ORBDROP_KEEP_TEST_DIRS=1` 时保留并打印路径，便于排查。
//!   只清理本次测试自己建的目录，不碰系统临时目录里已有的其他 `orbdrop_*` 目录。
//! - `Held<T>`：把测试目录/文件守卫挂在返回值（例如 `Arc<AppState>`）旁边，随结果一起释放。
//!
//! 同一份文件既被 `tests/*.rs` 当 `mod common;` 用，也被 `src/lib.rs` 在 `#[cfg(test)]` 下
//! 以 `#[path = "../tests/common/mod.rs"] mod test_support;` 引入，避免两套实现。
#![allow(dead_code)]

use std::fs;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, Once};

static FAILED: AtomicBool = AtomicBool::new(false);
static SHARED_DIRS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
static DEFERRED_DIRS: Mutex<Vec<TestDir>> = Mutex::new(Vec::new());
static ATEXIT_ONCE: Once = Once::new();
static HOOK_ONCE: Once = Once::new();

extern "C" {
    fn atexit(callback: extern "C" fn()) -> i32;
}

/// 任何线程 panic（含测试失败、后台任务 panic）都记下来：共享目录/临时目录的保留
/// 不能只看"当前线程是否在 unwind"，否则失败发生在守卫创建前、或守卫最后由另一线程
/// 释放时，目录会被当成功用例静默清掉。
fn install_panic_hook() {
    HOOK_ONCE.call_once(|| {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            FAILED.store(true, Ordering::SeqCst);
            prev(info);
        }));
    });
}

fn register_atexit() {
    ATEXIT_ONCE.call_once(|| unsafe {
        atexit(cleanup_shared_dirs);
    });
}

extern "C" fn cleanup_shared_dirs() {
    if let Ok(mut dirs) = SHARED_DIRS.lock() {
        for path in dirs.drain(..) {
            if !path.exists() {
                continue;
            }
            if FAILED.load(Ordering::SeqCst) || keep_dirs() {
                eprintln!("[orbdrop-test] 保留共享临时目录：{}", path.display());
                continue;
            }
            if let Err(err) = fs::remove_dir_all(&path) {
                if err.kind() != std::io::ErrorKind::NotFound {
                    eprintln!(
                        "[orbdrop-test] 清理共享临时目录失败 {}：{err}",
                        path.display()
                    );
                }
            }
        }
    }
    // 进程退出时后台任务与测试运行时都已结束，这时才清理因副本存活而推迟的目录。
    let deferred = DEFERRED_DIRS
        .lock()
        .map(|mut dirs| std::mem::take(&mut *dirs))
        .unwrap_or_default();
    drop(deferred);
}

/// 把整个测试二进制的 `ORBDROP_DATA_DIR` 指到一个带随机后缀的共享临时目录。
///
/// 凭据库（`credentials.dat`）与本机 TLS 身份（`identity.pem`）都跟随进程级
/// `config::data_dir()`；只在单个 `AppState` 的配置路径上做隔离不够。第一次调用时
/// 设置环境变量（多线程反复 `set_var` 是未定义行为），之后所有用例复用。
pub fn isolate_data_dir() {
    static INIT: LazyLock<()> = LazyLock::new(|| {
        let dir = shared_dir("it_data");
        std::env::set_var("ORBDROP_DATA_DIR", &dir);
    });
    LazyLock::force(&INIT);
}

/// 进程级共享的测试目录（例如 `ORBDROP_DATA_DIR`）：正常退出时由 `atexit` 清理，
/// 有测试 panic 或设置了 `ORBDROP_KEEP_TEST_DIRS` 时保留并打印路径。
pub fn shared_dir(tag: &str) -> PathBuf {
    install_panic_hook();
    let path = std::env::temp_dir().join(format!("orbdrop_{tag}_{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&path).expect("建共享测试目录");
    register_atexit();
    if let Ok(mut dirs) = SHARED_DIRS.lock() {
        dirs.push(path.clone());
    }
    path
}

/// `cfg(test)` 下单元测试共用的根目录：带随机后缀，正常退出时由 `atexit` 清理。
///
/// 身份（`identity.pem`）与凭据（`credentials.dat`）这类进程级文件不归某个 `TestDir`
/// 管，但也不能按 PID/线程 ID 直接写系统临时目录（成功后清理不到，PID 复用还可能读到
/// 上次的残留）。放进这个共享根目录后，仍由各模块按线程分文件名保持隔离。
pub fn unit_root() -> &'static Path {
    static ROOT: LazyLock<PathBuf> = LazyLock::new(|| shared_dir("unit"));
    ROOT.as_path()
}

pub fn keep_dirs() -> bool {
    match std::env::var("ORBDROP_KEEP_TEST_DIRS") {
        Ok(value) => {
            let v = value.trim().to_ascii_lowercase();
            !v.is_empty() && v != "0" && v != "false" && v != "no"
        }
        Err(_) => false,
    }
}

/// 这个临时目录是否应当保留（测试失败 / 任一线程 panic / 显式要求保留）。
pub fn should_keep_dirs() -> bool {
    std::thread::panicking() || FAILED.load(Ordering::SeqCst) || keep_dirs()
}

struct DirInner {
    path: PathBuf,
}

impl Drop for DirInner {
    fn drop(&mut self) {
        if std::thread::panicking() {
            FAILED.store(true, Ordering::SeqCst);
        }
        // 已被测试显式删掉（模拟目录缺失）时不必再打印一条"保留一个不存在的路径"。
        if !self.path.exists() {
            return;
        }
        if should_keep_dirs() {
            eprintln!("[orbdrop-test] 保留临时目录：{}", self.path.display());
            return;
        }
        if let Err(err) = fs::remove_dir_all(&self.path) {
            if err.kind() != std::io::ErrorKind::NotFound {
                eprintln!(
                    "[orbdrop-test] 清理临时目录失败 {}：{err}",
                    self.path.display()
                );
            }
        }
    }
}

/// 测试临时目录守卫：`Deref<Target = Path>`，所以可以直接当 `&Path` / `PathBuf::join` 用。
#[derive(Clone)]
pub struct TestDir {
    inner: Arc<DirInner>,
}

impl TestDir {
    pub fn new(tag: &str) -> Self {
        install_panic_hook();
        let path =
            std::env::temp_dir().join(format!("orbdrop_{tag}_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&path).expect("建测试临时目录");
        Self {
            inner: Arc::new(DirInner { path }),
        }
    }

    pub fn path(&self) -> &Path {
        &self.inner.path
    }

    pub fn pathbuf(&self) -> PathBuf {
        self.inner.path.clone()
    }

    pub fn join(&self, part: impl AsRef<Path>) -> PathBuf {
        self.inner.path.join(part)
    }
}

impl Deref for TestDir {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.inner.path
    }
}

impl AsRef<Path> for TestDir {
    fn as_ref(&self) -> &Path {
        &self.inner.path
    }
}

impl std::fmt::Debug for TestDir {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("TestDir").field(&self.inner.path).finish()
    }
}

/// 临时目录里的一个文件路径。目录归它管，文件本身按测试需要创建（这里只建父目录）。
#[derive(Clone)]
pub struct TestFile {
    dir: TestDir,
    path: PathBuf,
}

impl TestFile {
    pub fn new(tag: &str, name: &str) -> Self {
        let dir = TestDir::new(tag);
        let path = dir.join(name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("建测试临时文件父目录");
        }
        Self { dir, path }
    }

    pub fn pathbuf(&self) -> PathBuf {
        self.path.clone()
    }

    pub fn guard(&self) -> TestDir {
        self.dir.clone()
    }
}

impl Deref for TestFile {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.path
    }
}

impl AsRef<Path> for TestFile {
    fn as_ref(&self) -> &Path {
        &self.path
    }
}

impl std::fmt::Debug for TestFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("TestFile").field(&self.path).finish()
    }
}

/// 把守卫和结果绑在一起；`Deref` 到结果，`clone()` 返回结果的克隆（`Arc` 克隆是廉价的），
/// 守卫留在原值上，直到原值离开作用域才清理目录。
///
/// 若 `clone()` 出去的对象（通常是 `Arc<AppState>`）在守卫释放时还有存活副本
/// （后台任务还没结束），目录清理推迟到进程退出：否则任务可能继续往一个已删掉的目录写。
/// 没有存活副本时仍然在守卫离开作用域时立即清理。
pub trait HeldInner: Clone {
    fn has_live_clones(&self) -> bool;
}

impl<T> HeldInner for Arc<T> {
    fn has_live_clones(&self) -> bool {
        Arc::strong_count(self) > 1
    }
}

pub struct Held<T: HeldInner> {
    inner: T,
    _dirs: Vec<TestDir>,
}

impl<T: HeldInner> Held<T> {
    pub fn new(inner: T, dirs: Vec<TestDir>) -> Self {
        Self { inner, _dirs: dirs }
    }

    pub fn with(inner: T, dir: TestDir) -> Self {
        Self::new(inner, vec![dir])
    }
}

impl<T: HeldInner> Deref for Held<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.inner
    }
}

impl<T: HeldInner> Drop for Held<T> {
    fn drop(&mut self) {
        if self.inner.has_live_clones() && !self._dirs.is_empty() {
            let dirs = std::mem::take(&mut self._dirs);
            install_panic_hook();
            register_atexit();
            match DEFERRED_DIRS.lock() {
                Ok(mut deferred) => deferred.extend(dirs),
                Err(_) => drop(dirs),
            }
        }
    }
}

impl<T: HeldInner> Held<T> {
    #[allow(clippy::should_implement_trait)]
    pub fn clone(&self) -> T {
        self.inner.clone()
    }
}
