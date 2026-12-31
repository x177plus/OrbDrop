use std::fs;
use std::path::PathBuf;

/// 扫描 `locales-native/*.json`，生成 `NATIVE_LOCALES` 静态映射（`OUT_DIR/native_locales.rs`）。
///
/// 新增一种后端原生文案语言只需要往 `locales-native/` 放一个 `<id>.json`，不用改 `i18n.rs`。
fn generate_native_locales() {
    let manifest_dir =
        PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR 未设置"));
    let dir = manifest_dir.join("locales-native");
    println!("cargo:rerun-if-changed=locales-native");

    let mut files: Vec<String> = fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("读取 {} 失败: {e}", dir.display()))
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
                return None;
            }
            path.file_name().and_then(|name| name.to_str()).map(str::to_string)
        })
        .collect();
    files.sort();

    let mut generated =
        String::from("// 由 build.rs 扫描 locales-native/*.json 自动生成；新增语言只需新增数据文件。\n");
    generated.push_str("pub static NATIVE_LOCALES: &[(&str, &str)] = &[\n");
    for file in &files {
        let id = file.trim_end_matches(".json");
        assert!(!id.is_empty(), "locales-native 文件名不能为空");
        assert!(
            id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'),
            "locales-native 文件名只能包含 ASCII 字母、数字、-、_: {file}"
        );
        let path = dir.join(file);
        let source = fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("读取 {} 失败: {e}", path.display()));
        let body = source.trim_start_matches('\u{feff}').trim();
        assert!(
            !body.is_empty() && body.starts_with('{') && body.ends_with('}'),
            "locales-native/{file} 不是合法的 JSON 对象（必须以 '{{' 开头、'}}' 结尾）"
        );
        println!("cargo:rerun-if-changed=locales-native/{file}");
        generated.push_str(&format!(
            "    (\"{id}\", include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/locales-native/{file}\"))),\n"
        ));
    }
    generated.push_str("];\n");

    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR 未设置"));
    fs::write(out_dir.join("native_locales.rs"), generated).expect("写入 native_locales.rs 失败");
}

fn main() {
    tauri_build::build();
    generate_native_locales();

    // Windows 测试目标需要自备 comctl32 v6 的清单依赖。
    //
    // rfd（tauri-plugin-dialog 的依赖）静态导入 comctl32!TaskDialogIndirect。
    // comctl32 是 KnownDLL：进程没有「Common-Controls v6」清单依赖时，加载器只会
    // 绑定 System32 里的 5.82（没有该导出），于是二进制在加载期就
    // 0xC0000139 STATUS_ENTRYPOINT_NOT_FOUND 退出。app 二进制由 tauri-build 注入
    // 清单所以没事，测试目标没有任何清单 —— 不补这一条，`cargo test` 在本机
    // 一条都跑不起来。
    //
    // 只对测试目标补清单依赖：rfd（tauri-plugin-dialog 的依赖）静态导入
    // comctl32!TaskDialogIndirect，而 comctl32 是 KnownDLL，没有「Common-Controls v6」
    // 清单依赖时加载器只绑 System32 的 5.82（没有该导出）→ 二进制加载期就
    // 0xC0000139 退出。app 二进制由 tauri-build 注入清单，测试目标没有。
    //
    // 注意：别用不带后缀的 rustc-link-arg —— 它连 app/bin 一起改，
    // /MANIFEST:EMBED 会与 tauri-build 的 .res 清单冲突（LNK1123）。
    // 注意：**不能用 `#[cfg(windows)]`** —— build script 是按**宿主**编译的，从 Windows 交叉
    // 编到 Android 时它照样为真，`/DELAYLOAD:...` 与 `delayimp.lib` 会被喂给 NDK 的 clang，
    // 报 `no such file or directory: '/DELAYLOAD:comctl32.dll'`。判目标平台只能看
    // `CARGO_CFG_TARGET_OS`。
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        // comctl32 延迟加载：任何二进制在**加载期**都不再需要解析
        // `comctl32!TaskDialogIndirect`，测试目标因此不必额外补清单。
        // delayimp.lib 是延迟加载的辅助库（随 Windows SDK 提供）。
        println!("cargo:rustc-link-arg=/DELAYLOAD:comctl32.dll");
        println!("cargo:rustc-link-arg=delayimp.lib");
    }
}
