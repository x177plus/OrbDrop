//! Windows 防火墙放行（N-06）。
//!
//! 发行形态是**单文件 exe**（`tauri build --no-bundle`，没有安装器），所以放行规则在
//! **首次运行**时按**当前程序路径**引导用户添加：
//! - 先查系统里是否已有「入站、允许、启用、覆盖专用/域网络」且 `Program` 就是当前 exe 的规则
//!   （Windows 自己弹窗点「允许」生成的规则也算，不只看我们自己的规则名）；
//! - 没有就返回 `needsPrompt`，由界面弹窗说明并让用户点「允许访问」；
//! - 点允许后用 UAC 提权执行 `New-NetFirewallRule`，规则只绑程序路径、不绑端口 ——
//!   端口从 3890 漂到 3891–3899 或用户改了端口都不需要重设；
//! - 「稍后」把当前 exe 路径记进配置（`firewall_prompted_exe`），下次启动不再自动弹，
//!   设置页里仍可随时查看状态并补加。
//!
//! 非 Windows 平台全部是空操作（`supported: false`）：防火墙放行只针对 Windows。

use serde::Serialize;

/// 给界面看的防火墙状态。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FirewallStatus {
    /// 当前平台是否需要/支持这套防火墙管理（仅 Windows 为 true）。
    pub supported: bool,
    /// 已经存在覆盖当前程序路径的入站放行规则。
    pub allowed: bool,
    /// 当前 exe 路径已经点过「稍后」（配置里记过）。
    pub prompted: bool,
    /// 首次运行提示还该不该弹（支持平台 && 未放行 && 检查无错 && 没点过稍后）。
    pub needs_prompt: bool,
    /// 当前可执行文件路径（规则按它匹配）。
    pub exe_path: String,
    /// 我们创建的规则显示名（按 exe 路径哈希，同一路径覆盖更新、不同便携副本互不覆盖）。
    pub rule_name: String,
    /// 检测/添加时的错误（非空时界面显示错误而不是假装「未放行」）。
    pub error: Option<String>,
}

/// 当前平台是否支持这套 Windows 防火墙管理。
pub fn is_supported() -> bool {
    cfg!(target_os = "windows")
}

/// 当前可执行文件路径（失败返回 None）。
pub fn current_exe_path() -> Option<String> {
    std::env::current_exe()
        .ok()
        .map(|p| p.to_string_lossy().into_owned())
}

/// 同一可执行文件路径归一化比较：Windows 路径不区分大小写，也接受 `/` 与 `\` 混写。
fn same_exe_path(a: &str, b: &str) -> bool {
    fn norm(value: &str) -> String {
        value.replace('/', "\\").to_lowercase()
    }
    norm(a) == norm(b)
}

fn build_status(
    supported: bool,
    allowed: bool,
    error: Option<String>,
    exe_path: String,
    rule_name: String,
    dismissed_exe: Option<&str>,
) -> FirewallStatus {
    let prompted =
        !exe_path.is_empty() && dismissed_exe.is_some_and(|d| same_exe_path(d, &exe_path));
    let needs_prompt = supported && !allowed && error.is_none() && !prompted;
    FirewallStatus {
        supported,
        allowed,
        prompted,
        needs_prompt,
        exe_path,
        rule_name,
        error,
    }
}

/// 非 Windows 平台的空状态。
pub fn unsupported_status() -> FirewallStatus {
    build_status(false, false, None, String::new(), String::new(), None)
}

/// 后台任务失败时的错误状态（不把检测失败误报成「未放行」去弹窗）。
pub fn error_status(error: String) -> FirewallStatus {
    let exe_path = current_exe_path().unwrap_or_default();
    let rule_name = if exe_path.is_empty() {
        String::new()
    } else {
        rule_name_for(&exe_path)
    };
    build_status(
        is_supported(),
        false,
        Some(error),
        exe_path,
        rule_name,
        None,
    )
}

fn path_hash(exe: &str) -> String {
    use sha2::{Digest, Sha256};
    let normalized = exe.replace('/', "\\").to_lowercase();
    let digest = Sha256::digest(normalized.as_bytes());
    digest[..4]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>()
}

/// 规则内部名（不含空格/括号，给 `Get-NetFirewallRule -Name` 精确删除用）。
pub fn rule_id_for(exe: &str) -> String {
    format!("OrbDrop-{}", path_hash(exe))
}

/// 规则显示名（Windows 防火墙高级设置里给人看的名字）。
pub fn rule_name_for(exe: &str) -> String {
    format!("OrbDrop ({})", path_hash(exe))
}

/// 查询当前 exe 的防火墙放行状态。
#[cfg(target_os = "windows")]
pub fn status(dismissed_exe: Option<&str>) -> FirewallStatus {
    let Some(exe_path) = current_exe_path() else {
        return build_status(
            true,
            false,
            Some("读取当前程序路径失败".into()),
            String::new(),
            String::new(),
            dismissed_exe,
        );
    };
    let rule_name = rule_name_for(&exe_path);
    match win::probe(&exe_path) {
        Ok(allowed) => build_status(true, allowed, None, exe_path, rule_name, dismissed_exe),
        Err(error) => build_status(true, false, Some(error), exe_path, rule_name, dismissed_exe),
    }
}

/// 查询状态（非 Windows：永远不支持）。
#[cfg(not(target_os = "windows"))]
pub fn status(_dismissed_exe: Option<&str>) -> FirewallStatus {
    unsupported_status()
}

/// 添加按程序路径的入站放行规则（需要用户确认 UAC 提权），返回更新后的状态。
#[cfg(target_os = "windows")]
pub fn allow(dismissed_exe: Option<&str>) -> Result<FirewallStatus, String> {
    let before = status(dismissed_exe);
    if let Some(error) = before.error.clone() {
        return Err(format!("无法检查 Windows 防火墙状态：{error}"));
    }
    if before.allowed {
        return Ok(before);
    }
    if before.exe_path.is_empty() {
        return Err("读取当前程序路径失败".into());
    }
    win::add_rule(&before.exe_path)?;
    let after = status(dismissed_exe);
    if after.allowed {
        Ok(after)
    } else {
        Err(after
            .error
            .unwrap_or_else(|| "防火墙规则已提交，但尚未检测到放行状态".into()))
    }
}

/// 添加规则（非 Windows：直接报错，界面正常不会显示入口）。
#[cfg(not(target_os = "windows"))]
pub fn allow(_dismissed_exe: Option<&str>) -> Result<FirewallStatus, String> {
    Err("当前平台不需要配置 Windows 防火墙".into())
}

#[cfg(target_os = "windows")]
mod win {
    use super::*;
    use base64::Engine as _;
    use std::io::Read;
    use std::os::windows::process::CommandExt;
    use std::path::PathBuf;
    use std::process::{Child, Command, Output, Stdio};
    use std::time::{Duration, Instant};

    /// 别在每次检测时闪一个控制台窗口。
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const PROBE_TIMEOUT: Duration = Duration::from_secs(15);

    fn powershell_exe() -> PathBuf {
        if let Some(root) = std::env::var_os("SystemRoot") {
            let path = PathBuf::from(root)
                .join("System32")
                .join("WindowsPowerShell")
                .join("v1.0")
                .join("powershell.exe");
            if path.exists() {
                return path;
            }
        }
        PathBuf::from("powershell.exe")
    }

    /// PowerShell 单引号字符串字面量：内部单引号写两遍，路径里的 `$` / 反引号不会被展开。
    fn ps_quote(value: &str) -> String {
        format!("'{}'", value.replace('\'', "''"))
    }

    /// PowerShell `-EncodedCommand` 要 UTF-16LE 的 base64。
    fn encode_ps(script: &str) -> String {
        let mut bytes = Vec::with_capacity(script.len() * 2);
        for unit in script.encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    fn detect_script() -> &'static str {
        r#"$ErrorActionPreference = 'Stop'
$exe = $env:ORBDROP_FW_EXE
if ([string]::IsNullOrWhiteSpace($exe)) { [Console]::Error.WriteLine('OrbDrop firewall detection: empty exe path'); exit 2 }
$rules = @(Get-NetFirewallApplicationFilter -ErrorAction Stop |
  Where-Object { $_.Program -and [string]::Equals($_.Program, $exe, [System.StringComparison]::OrdinalIgnoreCase) } |
  Get-NetFirewallRule -ErrorAction Stop |
  Where-Object { $_.Direction -eq 'Inbound' -and $_.Action -eq 'Allow' -and $_.Enabled -eq 'True' -and ($_.Profile -match 'Any|Domain|Private') })
if ($rules.Count -gt 0) { Write-Output 'allowed' } else { Write-Output 'missing' }
"#
    }

    pub(super) fn add_script(exe: &str, rule_id: &str, rule_name: &str) -> String {
        format!(
            r#"$ErrorActionPreference = 'Stop'
$exe = {exe}
$ruleId = {rule_id}
$name = {rule_name}
try {{
  Get-NetFirewallRule -Name $ruleId -ErrorAction SilentlyContinue | Remove-NetFirewallRule -Confirm:$false -ErrorAction SilentlyContinue
  New-NetFirewallRule -Name $ruleId -DisplayName $name -Description 'OrbDrop LAN file sharing (program path)' -Direction Inbound -Action Allow -Program $exe -Profile Domain,Private -Enabled True | Out-Null
  Write-Output 'added'
}} catch {{
  [Console]::Error.WriteLine($_.Exception.Message)
  exit 1
}}
"#,
            exe = ps_quote(exe),
            rule_id = ps_quote(rule_id),
            rule_name = ps_quote(rule_name),
        )
    }

    fn spawn_ps(script: &str, exe_env: Option<&str>) -> Result<Child, String> {
        let encoded = encode_ps(script);
        let mut cmd = Command::new(powershell_exe());
        cmd.args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-EncodedCommand",
            &encoded,
        ]);
        if let Some(exe) = exe_env {
            cmd.env("ORBDROP_FW_EXE", exe);
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW);
        cmd.spawn()
            .map_err(|e| format!("启动 PowerShell 失败: {e}"))
    }

    fn clip(text: &str, max_chars: usize) -> String {
        let mut out: String = text.chars().take(max_chars).collect();
        if text.chars().count() > max_chars {
            out.push('…');
        }
        out
    }

    fn finish_output(out: Output) -> Result<String, String> {
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if out.status.success() {
            return Ok(stdout);
        }
        let raw = if !stderr.is_empty() {
            stderr
        } else if !stdout.is_empty() {
            stdout
        } else {
            format!("退出码 {}", out.status.code().unwrap_or(-1))
        };
        Err(clip(&raw, 300))
    }

    fn run_ps_with_timeout(
        script: &str,
        exe_env: Option<&str>,
        timeout: Duration,
    ) -> Result<String, String> {
        let mut child = spawn_ps(script, exe_env)?;
        let started = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(_)) => {
                    let out = child
                        .wait_with_output()
                        .map_err(|e| format!("读取 PowerShell 输出失败: {e}"))?;
                    return finish_output(out);
                }
                Ok(None) => {
                    if started.elapsed() >= timeout {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err("检查 Windows 防火墙状态超时".into());
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(e) => return Err(format!("等待 PowerShell 失败: {e}")),
            }
        }
    }

    /// 提权运行一段 PowerShell（会弹 UAC）。用户取消 UAC 会走到包装脚本的 catch，
    /// 错误信息里带 `canceled` / `取消`，这里翻成明确的中文原因。
    fn run_elevated(script: &str) -> Result<(), String> {
        let child_encoded = encode_ps(script);
        let ps = powershell_exe();
        let wrapper = format!(
            r#"$ErrorActionPreference = 'Stop'
try {{
  $p = Start-Process -FilePath {ps} -Verb RunAs -WindowStyle Hidden -Wait -PassThru -ArgumentList @('-NoProfile','-NonInteractive','-ExecutionPolicy','Bypass','-EncodedCommand','{child_encoded}')
  exit $p.ExitCode
}} catch {{
  [Console]::Error.WriteLine($_.Exception.Message)
  exit 1
}}
"#,
            ps = ps_quote(&ps.to_string_lossy()),
            child_encoded = child_encoded,
        );
        let mut child = spawn_ps(&wrapper, None)?;
        // UAC 可能要等用户读一会儿，不加总超时；但一定要把两个管道读空，避免子进程写满管道卡住。
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        if let Some(mut out) = child.stdout.take() {
            let _ = out.read_to_end(&mut stdout);
        }
        if let Some(mut err) = child.stderr.take() {
            let _ = err.read_to_end(&mut stderr);
        }
        let status = child
            .wait()
            .map_err(|e| format!("等待管理员授权进程失败: {e}"))?;
        let stdout = String::from_utf8_lossy(&stdout).trim().to_string();
        let stderr = String::from_utf8_lossy(&stderr).trim().to_string();
        if status.success() {
            return Ok(());
        }
        let raw = if !stderr.is_empty() {
            stderr
        } else if !stdout.is_empty() {
            stdout
        } else {
            format!("退出码 {}", status.code().unwrap_or(-1))
        };
        let lower = raw.to_lowercase();
        if lower.contains("canceled") || lower.contains("cancelled") || raw.contains("取消") {
            Err("已取消管理员授权，未添加防火墙规则".into())
        } else {
            Err(format!("添加防火墙规则失败：{}", clip(&raw, 300)))
        }
    }

    pub fn probe(exe: &str) -> Result<bool, String> {
        let out = run_ps_with_timeout(detect_script(), Some(exe), PROBE_TIMEOUT)?;
        match out.trim() {
            "allowed" => Ok(true),
            "missing" => Ok(false),
            other => Err(format!(
                "无法解析防火墙检查结果：{}",
                clip(other.trim(), 120)
            )),
        }
    }

    pub fn add_rule(exe: &str) -> Result<(), String> {
        let rule_id = rule_id_for(exe);
        let rule_name = rule_name_for(exe);
        run_elevated(&add_script(exe, &rule_id, &rule_name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rule_names_are_stable_and_path_sensitive() {
        let a = r"C:\Apps\OrbDrop\OrbDrop.exe";
        let b = r"c:/apps/orbdrop/orbdrop.exe";
        let c = r"D:\Apps\OrbDrop\OrbDrop.exe";
        assert_eq!(rule_id_for(a), rule_id_for(b));
        assert_eq!(rule_name_for(a), rule_name_for(b));
        assert_ne!(rule_id_for(a), rule_id_for(c));
        assert_ne!(rule_name_for(a), rule_name_for(c));
        assert!(rule_name_for(a).starts_with("OrbDrop ("));
        assert!(rule_id_for(a).starts_with("OrbDrop-"));
    }

    #[test]
    fn prompt_respects_dismissal_and_detection_errors() {
        let exe = r"C:\Apps\OrbDrop.exe".to_string();
        let rule = rule_name_for(&exe);

        let missing = build_status(true, false, None, exe.clone(), rule.clone(), None);
        assert!(missing.needs_prompt, "首次运行、未放行、无错误 → 该弹窗");
        assert!(!missing.prompted);

        let allowed = build_status(true, true, None, exe.clone(), rule.clone(), None);
        assert!(!allowed.needs_prompt, "已放行就不再弹");

        let dismissed = build_status(
            true,
            false,
            None,
            exe.clone(),
            rule.clone(),
            Some(r"c:/apps/orbdrop.exe"),
        );
        assert!(
            dismissed.prompted,
            "点过稍后按路径（忽略大小写/斜杠）认得出来"
        );
        assert!(!dismissed.needs_prompt);

        let errored = build_status(
            true,
            false,
            Some("probe failed".into()),
            exe.clone(),
            rule.clone(),
            None,
        );
        assert!(!errored.needs_prompt, "检查失败不能误报成未放行去弹窗");

        let unsupported = build_status(false, false, None, exe, rule, None);
        assert!(!unsupported.needs_prompt);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn probe_runs_encoded_script_and_returns_bool() {
        let exe = current_exe_path().expect("current exe path");
        // 不假设这台机器的防火墙规则状态：只验证检测脚本能跑通、输出被解析成 bool。
        let allowed = win::probe(&exe).expect("防火墙检测脚本应能正常执行并给出结果");
        let _ = allowed;
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn add_script_escapes_path_and_uses_path_only_rule() {
        let script = win::add_script(
            r"C:\Users\O'Brien\OrbDrop.exe",
            "OrbDrop-abcd1234",
            "OrbDrop (abcd1234)",
        );
        assert!(
            script.contains(r#"$exe = 'C:\Users\O''Brien\OrbDrop.exe'"#),
            "{script}"
        );
        assert!(script.contains("$ruleId = 'OrbDrop-abcd1234'"), "{script}");
        assert!(script.contains("$name = 'OrbDrop (abcd1234)'"), "{script}");
        assert!(script.contains("-Profile Domain,Private"), "{script}");
        assert!(
            script.contains("-Program $exe"),
            "规则必须绑定程序路径而不是端口: {script}"
        );
        assert!(!script.contains("-LocalPort"), "{script}");
    }
}
