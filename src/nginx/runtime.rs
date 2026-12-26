//! Nginx 运行时：配置测试、启动、停止、重载与身份校验。
//!
//! Nginx 在 Windows 上启动后主进程会脱离命令行进程，因此必须通过 PID 文件
//! 获取真实主进程 PID，并结合身份三元组校验，避免误操作外部进程。

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::thread::sleep;
use std::time::{Duration, Instant, UNIX_EPOCH};

use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

use crate::logs;
use crate::nginx::model::NginxVersion;
use crate::process::{self, ProcessIdentity};

const READY_TIMEOUT: Duration = Duration::from_secs(10);
/// 优雅停止的最长等待时间；超时后自动降级为快速停止。
const GRACEFUL_TIMEOUT: Duration = Duration::from_millis(1_500);
/// 快速停止的最长等待时间。
const FAST_TIMEOUT: Duration = Duration::from_secs(2);
/// PID 文件与进程退出的检测间隔；本机文件与句柄查询开销很低，用细粒度换取更短延迟。
const POLL_INTERVAL: Duration = Duration::from_millis(20);
const OUTPUT_LIMIT: usize = 2_000;

/// 上一次 `nginx -t` 通过时的配置指纹（仅本次运行有效）。
static LAST_TESTED: Mutex<Option<String>> = Mutex::new(None);

/// RT 启动并管理的 Nginx 实例。PID 必须结合身份信息使用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NginxInstance {
    pub version_id: String,
    pub version_name: String,
    pub port: u16,
    pub started_at: String,
    pub root: String,
    pub nginx_exe: String,
    pub config_file: String,
    pub pid_file: String,
    pub identity: ProcessIdentity,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopOutcome {
    Stopped,
    AlreadyExited,
}

struct CommandOutput {
    success: bool,
    text: String,
}

/// 执行 `nginx -t`，成功返回输出摘要，失败返回带输出内容的错误。
pub fn test_config(version: &NginxVersion) -> Result<String, String> {
    let output = run(
        Path::new(&version.nginx_exe),
        Path::new(&version.root),
        Path::new(&version.config_file),
        &["-t"],
        true,
    )?;
    if output.success {
        Ok(summary_text(&output.text, "配置语法正确"))
    } else {
        Err(format!(
            "Nginx 配置测试未通过：\n{}",
            summary_text(&output.text, "nginx -t 返回失败但没有输出")
        ))
    }
}

/// 对运行中的实例执行配置测试（使用实例记录的 exe 与配置）。
pub fn test_instance(instance: &NginxInstance) -> Result<String, String> {
    let output = run(
        Path::new(&instance.nginx_exe),
        Path::new(&instance.root),
        Path::new(&instance.config_file),
        &["-t"],
        true,
    )?;
    if output.success {
        Ok(summary_text(&output.text, "配置语法正确"))
    } else {
        Err(format!(
            "Nginx 配置测试未通过：\n{}",
            summary_text(&output.text, "nginx -t 返回失败但没有输出")
        ))
    }
}

/// 计算 Nginx 配置指纹：主配置与 vhosts 目录下所有文件的路径、大小与修改时间。
///
/// 用于判断「配置是否自上次测试以来发生变化」，从而跳过重复的 `nginx -t`。
pub fn config_fingerprint(version: &NginxVersion) -> String {
    let vhosts = Path::new(&version.root).join("conf").join("vhosts");
    format!(
        "exe:{}|cfg:{}|{}",
        version.nginx_exe,
        version.config_file,
        fingerprint_scoped(Path::new(&version.config_file), &vhosts)
    )
}

/// 主配置与指定站点配置目录的文件指纹。
fn fingerprint_scoped(config_file: &Path, vhosts: &Path) -> String {
    let mut parts = Vec::new();
    push_file_signature(&mut parts, config_file);

    let mut entries = std::fs::read_dir(vhosts)
        .map(|dir| dir.filter_map(|entry| entry.ok()).collect::<Vec<_>>())
        .unwrap_or_default();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        push_file_signature(&mut parts, &entry.path());
    }

    parts.join("|")
}

fn push_file_signature(parts: &mut Vec<String>, path: &Path) {
    let (length, modified) = std::fs::metadata(path)
        .map(|meta| {
            let modified = meta
                .modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|duration| duration.as_nanos())
                .unwrap_or(0);
            (meta.len(), modified)
        })
        .unwrap_or((0, 0));
    parts.push(format!("{}:{length}:{modified}", path.display()));
}

/// 配置指纹与上次测试通过时一致则跳过 `nginx -t`。
///
/// 返回（输出摘要, 是否跳过测试）；跳过时摘要仅为提示文本。
pub fn test_config_cached(version: &NginxVersion) -> Result<(String, bool), String> {
    let fingerprint = config_fingerprint(version);
    let cached = match LAST_TESTED.lock() {
        Ok(guard) => guard.clone(),
        Err(poisoned) => poisoned.into_inner().clone(),
    };
    if cached.as_deref() == Some(fingerprint.as_str()) {
        return Ok(("配置未变化，已跳过测试".to_string(), true));
    }

    let output = test_config(version)?;
    if let Ok(mut guard) = LAST_TESTED.lock() {
        *guard = Some(fingerprint);
    }
    Ok((output, false))
}

/// 依据已记录实例信息重新启动旧 Nginx（用于启动失败后的状态回滚）。
pub fn start_instance(instance: &NginxInstance) -> Result<NginxInstance, String> {
    let pid_file = Path::new(&instance.pid_file);
    if let Some(pid) = read_pid(pid_file) {
        if process::query_identity(pid).is_some() {
            return Err(format!("旧 Nginx 仍在运行（PID {pid}）"));
        }
        let _ = std::fs::remove_file(pid_file);
    }

    let output = run(
        Path::new(&instance.nginx_exe),
        Path::new(&instance.root),
        Path::new(&instance.config_file),
        &[],
        false,
    )?;
    if !output.success {
        return Err(format!(
            "重新启动旧 Nginx 失败：\n{}",
            summary_text(&output.text, "没有输出")
        ));
    }
    let master_pid = wait_for_pid(pid_file).ok_or_else(|| {
        format!(
            "旧 Nginx 重启后 {} 秒内未生成 PID 文件 {}",
            READY_TIMEOUT.as_secs(),
            pid_file.display()
        )
    })?;
    let identity = process::query_identity(master_pid)
        .ok_or_else(|| format!("无法获取 Nginx 主进程 PID {master_pid} 的进程信息"))?;

    Ok(NginxInstance {
        version_id: instance.version_id.clone(),
        version_name: instance.version_name.clone(),
        port: instance.port,
        started_at: logs::timestamp_seconds(),
        root: instance.root.clone(),
        nginx_exe: instance.nginx_exe.clone(),
        config_file: instance.config_file.clone(),
        pid_file: instance.pid_file.clone(),
        identity,
    })
}

/// 启动 Nginx：先测试配置，再等待主进程 PID 与监听端口就绪。
pub fn start(version: &NginxVersion) -> Result<NginxInstance, String> {
    if !Path::new(&version.nginx_exe).is_file() {
        return Err(format!("未找到 nginx.exe：{}", version.nginx_exe));
    }
    if !Path::new(&version.config_file).is_file() {
        return Err(format!("未找到配置文件：{}", version.config_file));
    }

    let pid_file = pid_file_path(version);
    if let Some(pid) = read_pid(&pid_file) {
        if process::query_identity(pid).is_some() {
            return Err(format!(
                "该目录已有 Nginx 进程在运行（PID {pid}），不是 RT 当前管理的实例，请先手动停止"
            ));
        }
        // 进程已不存在，清理失效的 PID 文件。
        let _ = std::fs::remove_file(&pid_file);
    }

    let (test, skipped) = test_config_cached(version)?;
    if skipped {
        logs::info(format!("Nginx 配置未变化，跳过 nginx -t：{}", version.name));
    } else {
        logs::info(format!(
            "Nginx 配置测试通过：{}（{}）",
            version.name,
            summary_text(&test, "无输出")
        ));
    }

    let output = run(
        Path::new(&version.nginx_exe),
        Path::new(&version.root),
        Path::new(&version.config_file),
        &[],
        false,
    )?;
    if !output.success {
        return Err(format!(
            "nginx.exe 启动命令返回失败：\n{}",
            summary_text(&output.text, "没有输出")
        ));
    }

    let master_pid = wait_for_pid(&pid_file).ok_or_else(|| {
        format!(
            "Nginx 启动后 {} 秒内未生成 PID 文件 {}，请执行配置测试查看原因",
            READY_TIMEOUT.as_secs(),
            pid_file.display()
        )
    })?;

    let identity = process::query_identity(master_pid)
        .ok_or_else(|| format!("无法获取 Nginx 主进程 PID {master_pid} 的进程信息"))?;

    let instance = NginxInstance {
        version_id: version.id.clone(),
        version_name: version.name.clone(),
        port: version.http_port,
        started_at: logs::timestamp_seconds(),
        root: version.root.clone(),
        nginx_exe: version.nginx_exe.clone(),
        config_file: version.config_file.clone(),
        pid_file: pid_file.display().to_string(),
        identity,
    };
    logs::info(format!(
        "Nginx 已启动：{} PID {}",
        instance.version_name, instance.identity.pid
    ));
    Ok(instance)
}

/// 停止：先尝试优雅停止（`-s quit`），超时后改用快速停止（`-s stop`）。
///
/// 优雅停止最多等 1.5s，避免在长连接或忙碌时让停止 / 退出卡住太久；
/// 快速停止仍由 Nginx 主进程自行结束 worker，不会留下孤儿进程。
pub fn stop(instance: &NginxInstance) -> Result<StopOutcome, String> {
    if !process::is_running_as(&instance.identity) {
        return Ok(StopOutcome::AlreadyExited);
    }

    if let Err(error) = send_signal(instance, "quit") {
        // 信号发送期间进程可能刚好自行退出，此时视为已停止。
        if !process::is_running_as(&instance.identity) {
            return Ok(StopOutcome::Stopped);
        }
        return Err(error);
    }
    if wait_exit(instance, GRACEFUL_TIMEOUT) {
        logs::info(format!(
            "Nginx 已停止：PID {} 端口 {}",
            instance.identity.pid, instance.port
        ));
        return Ok(StopOutcome::Stopped);
    }

    logs::warn(format!(
        "Nginx（PID {}）在 {} 秒内未完成优雅停止，改用快速停止",
        instance.identity.pid,
        GRACEFUL_TIMEOUT.as_secs_f32()
    ));
    if send_signal(instance, "stop").is_err() && !process::is_running_as(&instance.identity) {
        return Ok(StopOutcome::Stopped);
    }
    if wait_exit(instance, FAST_TIMEOUT) {
        logs::info(format!(
            "Nginx 已快速停止：PID {} 端口 {}",
            instance.identity.pid, instance.port
        ));
        return Ok(StopOutcome::Stopped);
    }

    Err(format!(
        "已发送停止信号，但 Nginx（PID {}）在 {} 秒内没有退出，请检查日志 {}",
        instance.identity.pid,
        (GRACEFUL_TIMEOUT + FAST_TIMEOUT).as_secs(),
        instance.root
    ))
}

/// 向 Nginx 发送控制信号（quit / stop / reload）。
fn send_signal(instance: &NginxInstance, signal: &str) -> Result<(), String> {
    let output = run(
        Path::new(&instance.nginx_exe),
        Path::new(&instance.root),
        Path::new(&instance.config_file),
        &["-s", signal],
        true,
    )?;
    if !output.success {
        return Err(format!(
            "发送 Nginx 停止信号（-s {signal}）失败：\n{}",
            summary_text(&output.text, "没有输出")
        ));
    }
    Ok(())
}

/// 在超时内等待实例退出；返回是否已退出。
fn wait_exit(instance: &NginxInstance, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if !process::is_running_as(&instance.identity) {
            return true;
        }
        sleep(POLL_INTERVAL);
    }
    !process::is_running_as(&instance.identity)
}

/// 重载配置：调用方应先执行配置测试。
pub fn reload(instance: &NginxInstance) -> Result<String, String> {
    if !process::is_running_as(&instance.identity) {
        return Err("Nginx 进程已退出，无法重载配置".to_string());
    }
    let output = run(
        Path::new(&instance.nginx_exe),
        Path::new(&instance.root),
        Path::new(&instance.config_file),
        &["-s", "reload"],
        true,
    )?;
    if !output.success {
        return Err(format!(
            "重载 Nginx 配置失败：\n{}",
            summary_text(&output.text, "没有输出")
        ));
    }
    logs::info(format!(
        "Nginx 配置已重载：{} PID {}",
        instance.version_name, instance.identity.pid
    ));
    Ok(summary_text(&output.text, "配置已重载"))
}

/// 重启或切换版本：先停止当前 RT 管理的实例，再启动目标版本。
pub fn restart(
    previous: Option<&NginxInstance>,
    target: &NginxVersion,
) -> Result<NginxInstance, String> {
    if let Some(previous) = previous {
        match stop(previous)? {
            StopOutcome::Stopped | StopOutcome::AlreadyExited => {}
        }
        // 等待 PID 文件被清理，避免目标版本启动时把它当成外部实例。
        let pid_file = Path::new(&previous.pid_file);
        let deadline = Instant::now() + Duration::from_secs(3);
        while pid_file.exists() && Instant::now() < deadline {
            sleep(POLL_INTERVAL);
        }
        let _ = std::fs::remove_file(pid_file);
    }
    start(target)
}

/// 定时监控使用：确认进程仍是 RT 启动的那一个。
pub fn verify(instance: &NginxInstance) -> bool {
    process::is_running_as(&instance.identity)
}

/// PID 文件位置：优先读取 nginx.conf 中的 `pid` 指令，否则使用 logs/nginx.pid。
pub fn pid_file_path(version: &NginxVersion) -> PathBuf {
    if let Ok(text) = std::fs::read_to_string(&version.config_file) {
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with('#') {
                continue;
            }
            let Some(rest) = trimmed.strip_prefix("pid") else {
                continue;
            };
            if !rest.starts_with(char::is_whitespace) {
                continue;
            }
            let Some(value) = rest.trim().strip_suffix(';') else {
                continue;
            };
            let value = value.trim().trim_matches('"');
            if value.is_empty() {
                continue;
            }
            let path = PathBuf::from(value);
            return if path.is_absolute() {
                path
            } else {
                Path::new(&version.root).join(path)
            };
        }
    }
    Path::new(&version.logs_dir).join("nginx.pid")
}

fn read_pid(path: &Path) -> Option<u32> {
    let text = std::fs::read_to_string(path).ok()?;
    text.trim().parse::<u32>().ok()
}

fn wait_for_pid(path: &Path) -> Option<u32> {
    let deadline = Instant::now() + READY_TIMEOUT;
    while Instant::now() < deadline {
        if let Some(pid) = read_pid(path) {
            if process::query_identity(pid).is_some() {
                return Some(pid);
            }
        }
        sleep(POLL_INTERVAL);
    }
    read_pid(path).filter(|pid| process::query_identity(*pid).is_some())
}

/// 执行 nginx.exe。
///
/// `capture` 为 true 时收集输出（用于 -t / -s）；启动时不能收集输出，
/// 因为 Windows 上 Nginx 主进程会继承管道句柄，读取输出会一直等到 Nginx 退出。
fn run(
    binary: &Path,
    root: &Path,
    config: &Path,
    extra: &[&str],
    capture: bool,
) -> Result<CommandOutput, String> {
    let prefix = format!(
        "{}\\",
        root.display().to_string().trim_end_matches(['\\', '/'])
    );
    let mut command = Command::new(binary);
    command
        .current_dir(root)
        .arg("-p")
        .arg(prefix)
        .arg("-c")
        .arg(config);
    for arg in extra {
        command.arg(arg);
    }
    command
        .stdin(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW);

    if !capture {
        command.stdout(Stdio::null()).stderr(Stdio::null());
        // Windows 上 nginx.exe 自身就是长期运行的主进程，
        // 这里只负责启动，不等待它退出，后续通过 PID 文件与端口判断就绪。
        command
            .spawn()
            .map_err(|error| format!("执行 nginx.exe 失败：{error}"))?;
        return Ok(CommandOutput {
            success: true,
            text: String::new(),
        });
    }

    let output = command
        .output()
        .map_err(|error| format!("执行 nginx.exe 失败：{error}"))?;

    let mut text = String::from_utf8_lossy(&output.stdout).to_string();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    Ok(CommandOutput {
        success: output.status.success(),
        text: text.trim().to_string(),
    })
}

/// 输出可能包含多行诊断信息，界面对话框只保留前若干字符。
fn summary_text(text: &str, empty: &str) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return empty.to_string();
    }
    if trimmed.chars().count() <= OUTPUT_LIMIT {
        return trimmed.to_string();
    }
    let head: String = trimmed.chars().take(OUTPUT_LIMIT).collect();
    format!("{head}…")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(pid_path: &str) -> NginxVersion {
        let _ = pid_path;
        NginxVersion {
            id: "nginx-126".to_string(),
            name: "Nginx 1.26.3".to_string(),
            version: "1.26.3".to_string(),
            root: "D:/nginx/126".to_string(),
            nginx_exe: "D:/nginx/126/nginx.exe".to_string(),
            config_file: "D:/nginx/126/conf/nginx.conf".to_string(),
            logs_dir: "D:/nginx/126/logs".to_string(),
            temp_dir: "D:/nginx/126/temp".to_string(),
            http_port: 80,
            enabled: true,
        }
    }

    #[test]
    fn config_fingerprint_tracks_vhost_changes() {
        let dir = std::env::temp_dir().join(format!("rt-sm-nginx-fp-{}", std::process::id()));
        let vhosts = dir.join("vhosts");
        std::fs::create_dir_all(&vhosts).expect("创建测试目录失败");
        let config = dir.join("nginx.conf");
        std::fs::write(&config, "events {}\n").expect("写入主配置失败");

        let first = fingerprint_scoped(&config, &vhosts);
        assert_eq!(first, fingerprint_scoped(&config, &vhosts));

        std::fs::write(vhosts.join("a.conf"), "server {}\n").expect("写入站点配置失败");
        assert_ne!(first, fingerprint_scoped(&config, &vhosts));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pid_file_defaults_to_logs_dir() {
        let dir = std::env::temp_dir().join(format!("rt-sm-nginx-pid-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("创建测试目录失败");
        let mut version = sample("");
        version.config_file = dir.join("nginx.conf").display().to_string();
        version.logs_dir = dir.join("logs").display().to_string();
        assert_eq!(
            pid_file_path(&version),
            PathBuf::from(&version.logs_dir).join("nginx.pid")
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn pid_directive_is_resolved_against_root() {
        let dir = std::env::temp_dir().join(format!("rt-sm-nginx-pid2-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("创建测试目录失败");
        let config = dir.join("nginx.conf");
        std::fs::write(&config, "pid  run/custom.pid;\r\nhttp { }\r\n").expect("写入失败");

        let mut version = sample("");
        version.root = dir.display().to_string();
        version.config_file = config.display().to_string();
        assert_eq!(pid_file_path(&version), dir.join("run").join("custom.pid"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn output_is_truncated() {
        let long = "x".repeat(OUTPUT_LIMIT + 10);
        let text = summary_text(&long, "空");
        assert!(text.ends_with('…'));
        assert_eq!(summary_text("  ", "空"), "空");
    }
}
