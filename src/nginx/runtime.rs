//! Nginx 运行时：配置测试、启动、停止、重载与身份校验。
//!
//! Nginx 在 Windows 上启动后主进程会脱离命令行进程，因此必须通过 PID 文件
//! 获取真实主进程 PID，并结合身份三元组校验，避免误操作外部进程。

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::thread::sleep;
use std::time::{Duration, Instant, UNIX_EPOCH};

use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

use crate::logs;
use crate::nginx::model::NginxVersion;
use crate::process::{self, ProcessIdentity};

/// Nginx 冷启动在本机（配置初始化阶段）实测可能超过 20 秒，属于系统级开销。
///
/// 因此启动时只等待一个很短的时间：仍未写出 PID 文件就先返回「启动中」实例，
/// 由界面定时确认就绪，避免把冷启动耗时算进一键启动的阻塞时间。
const FAST_READY_TIMEOUT: Duration = Duration::from_millis(1_200);
/// 尚未就绪时直接结束进程的等待上限。
const FORCE_STOP_WAIT_MS: u32 = 5_000;
/// 优雅停止的最长等待时间；超时后自动降级为快速停止。
const GRACEFUL_TIMEOUT: Duration = Duration::from_millis(1_500);
/// 快速停止的最长等待时间。
const FAST_TIMEOUT: Duration = Duration::from_secs(2);
/// PID 文件与进程退出的检测间隔；本机文件与句柄查询开销很低，用细粒度换取更短延迟。
const POLL_INTERVAL: Duration = Duration::from_millis(20);
const OUTPUT_LIMIT: usize = 2_000;

/// 上一次 `nginx -t` 通过时的配置指纹（内存缓存，进程内有效）。
static LAST_TESTED: Mutex<Option<String>> = Mutex::new(None);

/// 跨进程的配置测试缓存：版本 ID → 已测试通过的配置指纹。
///
/// 只读取本地文件，写入时原子替换；解析失败等同于没有缓存，会重新执行 `nginx -t`。
fn test_cache_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    Some(exe.parent()?.join("config").join("nginx_test_cache.json"))
}

fn load_test_cache() -> std::collections::BTreeMap<String, String> {
    test_cache_path()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn cache_matches(
    cache: &std::collections::BTreeMap<String, String>,
    version_id: &str,
    fingerprint: &str,
) -> bool {
    cache
        .get(version_id)
        .map(|cached| cached == fingerprint)
        .unwrap_or(false)
}

fn store_test_cache(version_id: &str, fingerprint: &str) {
    let Some(path) = test_cache_path() else {
        return;
    };
    let mut cache = load_test_cache();
    if cache_matches(&cache, version_id, fingerprint) {
        return;
    }
    cache.insert(version_id.to_string(), fingerprint.to_string());
    let Ok(text) = serde_json::to_string_pretty(&cache) else {
        return;
    };
    if let Some(dir) = path.parent()
        && let Err(error) = std::fs::create_dir_all(dir)
    {
        logs::warn(format!("创建配置测试缓存目录失败：{error}"));
        return;
    }
    if let Err(error) = crate::core::config::write_text_atomic(&path, &text) {
        logs::warn(format!("写入配置测试缓存失败：{error}"));
    }
}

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
    /// 是否已完成启动（写出 PID 文件）。冷启动较慢时为 false，表示「启动中」。
    pub ready: bool,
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

/// 计算 Nginx 配置指纹：nginx.exe、主配置与 conf 目录下所有文件的路径、大小与修改时间。
///
/// 用于判断「配置是否自上次测试以来发生变化」，从而跳过重复的 `nginx -t`。
pub fn config_fingerprint(version: &NginxVersion) -> String {
    let mut parts = Vec::new();
    push_file_signature(&mut parts, Path::new(&version.nginx_exe));
    push_file_signature(&mut parts, Path::new(&version.config_file));
    push_dir_signature(
        &mut parts,
        &Path::new(&version.root).join("conf"),
        FINGERPRINT_DEPTH,
    );
    parts.join("|")
}

/// conf 目录的递归层数上限，防止异常目录结构导致遍历过深。
const FINGERPRINT_DEPTH: u32 = 3;

fn push_dir_signature(parts: &mut Vec<String>, dir: &Path, depth: u32) {
    if depth == 0 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.filter_map(|entry| entry.ok()).collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        if path.is_dir() {
            push_dir_signature(parts, &path, depth - 1);
        } else {
            push_file_signature(parts, &path);
        }
    }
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
/// 缓存同时保存在内存与程序目录的 `config/nginx_test_cache.json`：
/// nginx -t 在本机冷启动可能需要 20 秒以上，跨进程复用缓存能让每次启动
/// 程序后的第一次一键启动也不再重复测试未变化的配置。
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
    if cache_matches(&load_test_cache(), &version.id, &fingerprint) {
        if let Ok(mut guard) = LAST_TESTED.lock() {
            *guard = Some(fingerprint);
        }
        return Ok(("配置未变化（上次已验证），已跳过测试".to_string(), true));
    }

    let output = test_config(version)?;
    if let Ok(mut guard) = LAST_TESTED.lock() {
        *guard = Some(fingerprint.clone());
    }
    store_test_cache(&version.id, &fingerprint);
    Ok((output, false))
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
        if let Some(identity) = process::query_identity(pid)
            && identity.matches_image(&version.nginx_exe)
        {
            return Err(format!(
                "该目录已有 Nginx 进程在运行（PID {pid}），不是 RT 当前管理的实例，请先手动停止"
            ));
        }
        // 进程已不存在或 PID 已被其他程序复用：清理失效的 PID 文件。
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

    // 端口被其他进程监听时 nginx.exe 会启动后立即退出，wait_for_pid 会立即返回失败原因，
    // 这里不做端口预检：NginxVersion.http_port 只是登记信息，站点实际监听端口由站点配置决定。
    let mut child = spawn_detached(
        Path::new(&version.nginx_exe),
        Path::new(&version.root),
        Path::new(&version.config_file),
    )?;

    let master = wait_for_pid(&pid_file, &mut child, &version.nginx_exe)?;
    let (master_pid, ready) = match master {
        Some(pid) => (pid, true),
        // 冷启动仍在初始化：用刚启动的主进程 PID 记录实例，就绪状态由界面定时确认。
        None => (child.id(), false),
    };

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
        ready,
    };
    if ready {
        logs::info(format!(
            "Nginx 已启动：{} PID {}",
            instance.version_name, instance.identity.pid
        ));
    } else {
        logs::info(format!(
            "Nginx 正在启动（冷启动较慢）：{} PID {}，就绪后自动确认",
            instance.version_name, instance.identity.pid
        ));
    }
    Ok(instance)
}

/// 定时监控使用：确认「启动中」的实例已经写出 PID 文件。
///
/// 返回 true 表示实例已就绪（或调用前就已就绪）。
pub fn confirm_ready(instance: &NginxInstance) -> bool {
    if instance.ready {
        return true;
    }
    match read_pid(Path::new(&instance.pid_file)) {
        Some(pid) => pid == instance.identity.pid,
        None => false,
    }
}

/// 停止：先尝试优雅停止（`-s quit`），超时后改用快速停止（`-s stop`）。
///
/// 优雅停止最多等 1.5s，避免在长连接或忙碌时让停止 / 退出卡住太久；
/// 快速停止仍由 Nginx 主进程自行结束 worker，不会留下孤儿进程。
pub fn stop(instance: &NginxInstance) -> Result<StopOutcome, String> {
    if !process::is_running_as(&instance.identity) {
        return Ok(StopOutcome::AlreadyExited);
    }

    // 尚未写出 PID 文件时 `-s quit` 找不到目标，直接结束 RT 自己启动的主进程。
    if !instance.ready {
        if process::terminate_verified(&instance.identity, FORCE_STOP_WAIT_MS)? {
            logs::info(format!(
                "Nginx 已停止（启动中直接结束）：PID {}",
                instance.identity.pid
            ));
            return Ok(StopOutcome::Stopped);
        }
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
    if !instance.ready {
        return Err("Nginx 仍在启动中，请稍后再重载配置".to_string());
    }
    let output = run(
        Path::new(&instance.nginx_exe),
        Path::new(&instance.root),
        Path::new(&instance.config_file),
        &["-s", "reload"],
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

/// 等待 PID 文件：返回 Ok(Some(pid)) 表示已就绪；Ok(None) 表示进程还在运行但尚未写出 PID。
fn wait_for_pid(path: &Path, child: &mut Child, nginx_exe: &str) -> Result<Option<u32>, String> {
    let deadline = Instant::now() + FAST_READY_TIMEOUT;
    loop {
        if let Some(pid) = read_pid(path)
            && let Some(identity) = process::query_identity(pid)
            && identity.matches_image(nginx_exe)
        {
            return Ok(Some(pid));
        }
        // nginx.exe 通常常驻，启动失败时会立即退出：此时无需等到超时。
        match child.try_wait() {
            Ok(Some(status)) => {
                return Err(format!(
                    "nginx.exe 启动后立即退出（退出码 {}），通常是端口被占用或配置无法应用，请执行配置测试查看原因",
                    status
                        .code()
                        .map(|code| code.to_string())
                        .unwrap_or_else(|| "未知".to_string())
                ));
            }
            Ok(None) => {}
            Err(error) => {
                return Err(format!("无法获取 nginx.exe 运行状态：{error}"));
            }
        }
        if Instant::now() >= deadline {
            return Ok(None);
        }
        sleep(POLL_INTERVAL);
    }
}

/// 执行 nginx.exe 并收集输出，用于 `-t` / `-s` 等会自行退出的命令。
fn run(binary: &Path, root: &Path, config: &Path, extra: &[&str]) -> Result<CommandOutput, String> {
    let prefix = prefix_arg(root);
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

/// 启动常驻的 nginx.exe：Windows 上 Nginx 主进程会继承管道句柄，
/// 因此不能收集输出，只负责启动并返回子进程句柄用于检测启动失败。
fn spawn_detached(binary: &Path, root: &Path, config: &Path) -> Result<Child, String> {
    let prefix = prefix_arg(root);
    let mut command = Command::new(binary);
    command
        .current_dir(root)
        .arg("-p")
        .arg(prefix)
        .arg("-c")
        .arg(config)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW);
    command
        .spawn()
        .map_err(|error| format!("执行 nginx.exe 失败：{error}"))
}

fn prefix_arg(root: &Path) -> String {
    format!(
        "{}\\",
        root.display().to_string().trim_end_matches(['\\', '/'])
    )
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
    fn config_fingerprint_tracks_conf_changes() {
        let dir = std::env::temp_dir().join(format!("rt-sm-nginx-fp-{}", std::process::id()));
        let conf = dir.join("conf");
        let vhosts = conf.join("vhosts");
        std::fs::create_dir_all(&vhosts).expect("创建测试目录失败");
        std::fs::write(conf.join("nginx.conf"), "events {}\n").expect("写入主配置失败");

        let fingerprint = |dir: &Path| {
            let mut parts = Vec::new();
            push_dir_signature(&mut parts, dir, FINGERPRINT_DEPTH);
            parts.join("|")
        };

        let first = fingerprint(&conf);
        assert_eq!(first, fingerprint(&conf));

        std::fs::write(vhosts.join("a.conf"), "server {}\n").expect("写入站点配置失败");
        assert_ne!(first, fingerprint(&conf));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_cache_matches_only_same_fingerprint() {
        let mut cache = std::collections::BTreeMap::new();
        cache.insert("nginx-126".to_string(), "abc".to_string());
        assert!(cache_matches(&cache, "nginx-126", "abc"));
        assert!(!cache_matches(&cache, "nginx-126", "def"));
        assert!(!cache_matches(&cache, "nginx-other", "abc"));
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
    fn confirm_ready_checks_pid_file() {
        let dir = std::env::temp_dir().join(format!("rt-sm-nginx-ready-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("创建测试目录失败");
        let pid_file = dir.join("nginx.pid");
        let identity = ProcessIdentity {
            pid: 4_321,
            image_path: "D:/nginx/nginx.exe".to_string(),
            creation_time: 0,
        };
        let mut instance = NginxInstance {
            version_id: "nginx-126".to_string(),
            version_name: "Nginx 1.26.3".to_string(),
            port: 80,
            started_at: String::new(),
            root: "D:/nginx/126".to_string(),
            nginx_exe: "D:/nginx/126/nginx.exe".to_string(),
            config_file: "D:/nginx/126/conf/nginx.conf".to_string(),
            pid_file: pid_file.display().to_string(),
            identity,
            ready: false,
        };

        // 未写出 PID 文件：仍在启动中。
        assert!(!confirm_ready(&instance));
        // PID 文件属于其他进程：不算就绪。
        std::fs::write(&pid_file, "9999\n").expect("写入 PID 文件失败");
        assert!(!confirm_ready(&instance));
        // PID 与实例主进程一致：就绪。
        std::fs::write(&pid_file, "4321\n").expect("写入 PID 文件失败");
        assert!(confirm_ready(&instance));
        // 已就绪的实例直接返回。
        instance.ready = true;
        let _ = std::fs::remove_file(&pid_file);
        assert!(confirm_ready(&instance));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn output_is_truncated() {
        let long = "x".repeat(OUTPUT_LIMIT + 10);
        let text = summary_text(&long, "空");
        assert!(text.ends_with('…'));
        assert_eq!(summary_text("  ", "空"), "空");
    }
}
