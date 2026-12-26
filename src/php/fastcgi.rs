//! PHP FastCGI 实例管理：启动、等待端口就绪、身份校验与停止。

use std::net::{IpAddr, SocketAddr, TcpStream};
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

use crate::logs;
use crate::php::model::PhpVersion;
use crate::process::{self, ProcessIdentity, ports};

const READY_TIMEOUT: Duration = Duration::from_secs(10);
/// 本机 connect 的代价极低，用较细的轮询间隔换取更短的就绪检测延迟。
const POLL_INTERVAL: Duration = Duration::from_millis(10);
const CONNECT_TIMEOUT: Duration = Duration::from_millis(300);
const STOP_TIMEOUT_MS: u32 = 5_000;

/// RT 管理的 FastCGI 实例。PID 必须结合身份信息使用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FastCgiInstance {
    pub version_id: String,
    pub port: u16,
    pub started_at: String,
    pub identity: ProcessIdentity,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopOutcome {
    Stopped,
    AlreadyExited,
}

pub fn start(version: &PhpVersion) -> Result<FastCgiInstance, String> {
    if !Path::new(&version.php_cgi_exe).is_file() {
        return Err(format!("未找到 php-cgi.exe：{}", version.php_cgi_exe));
    }

    let host = if version.fastcgi_host.trim().is_empty() {
        "127.0.0.1"
    } else {
        version.fastcgi_host.trim()
    };
    if host != "127.0.0.1" {
        return Err(format!(
            "PHP FastCGI 只允许监听 127.0.0.1，当前配置为 {host}"
        ));
    }

    ports::check_available(version.fastcgi_port)?;
    let socket = parse_address(host, version.fastcgi_port)?;

    let mut command = Command::new(&version.php_cgi_exe);
    command.current_dir(&version.root);
    command
        .arg("-b")
        .arg(format!("{host}:{}", version.fastcgi_port));
    if !version.php_ini.trim().is_empty() && Path::new(&version.php_ini).is_file() {
        command.arg("-c").arg(&version.php_ini);
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW);

    let mut child = command
        .spawn()
        .map_err(|error| format!("启动 php-cgi.exe 失败：{error}"))?;
    let pid = child.id();

    let deadline = Instant::now() + READY_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                return Err(format!(
                    "php-cgi.exe 启动后立即退出（退出码 {}），请检查 php.ini 与端口 {}",
                    status
                        .code()
                        .map(|code| code.to_string())
                        .unwrap_or_else(|| "未知".to_string()),
                    version.fastcgi_port
                ));
            }
            Ok(None) => {}
            Err(error) => {
                return Err(format!("无法获取 php-cgi.exe 运行状态：{error}"));
            }
        }

        if TcpStream::connect_timeout(&socket, CONNECT_TIMEOUT).is_ok() {
            break;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!(
                "等待 PHP FastCGI 端口 {} 就绪超时（{} 秒）",
                version.fastcgi_port,
                READY_TIMEOUT.as_secs()
            ));
        }
        sleep(POLL_INTERVAL);
    }

    let identity = match process::query_identity(pid) {
        Some(identity) => identity,
        None => {
            let _ = child.kill();
            return Err(format!("无法获取 PID {pid} 的进程信息"));
        }
    };

    // 端口就绪后不再持有 Child，交给 RT 的实例记录管理。
    drop(child);

    let instance = FastCgiInstance {
        version_id: version.id.clone(),
        port: version.fastcgi_port,
        started_at: logs::timestamp_seconds(),
        identity,
    };
    logs::info(format!(
        "PHP FastCGI 已启动：{} PID {} 端口 {}",
        version.name, instance.identity.pid, instance.port
    ));
    Ok(instance)
}

pub fn stop(instance: &FastCgiInstance) -> Result<StopOutcome, String> {
    // 一次身份校验即可区分「已退出」与「已终止」，避免重复打开进程句柄。
    if !process::terminate_verified(&instance.identity, STOP_TIMEOUT_MS)? {
        return Ok(StopOutcome::AlreadyExited);
    }
    logs::info(format!(
        "PHP FastCGI 已停止：PID {} 端口 {}",
        instance.identity.pid, instance.port
    ));
    Ok(StopOutcome::Stopped)
}

/// 定时监控使用：确认进程仍是 RT 启动的那一个。
pub fn verify(instance: &FastCgiInstance) -> bool {
    process::is_running_as(&instance.identity)
}

fn parse_address(host: &str, port: u16) -> Result<SocketAddr, String> {
    let ip: IpAddr = host
        .parse()
        .map_err(|_| format!("FastCGI 监听地址无效：{host}"))?;
    Ok(SocketAddr::new(ip, port))
}
