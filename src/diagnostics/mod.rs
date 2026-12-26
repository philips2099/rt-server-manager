//! 环境诊断：PHP / Nginx / 网站 / 端口检查与诊断报告。
//!
//! 检查只读取信息，不启动、停止或结束任何进程；端口被外部程序占用时只报告
//! PID 与程序名。

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};

use crate::logs;
use crate::nginx::model::NginxVersion;
use crate::nginx::runtime::{self as nginx_runtime, NginxInstance};
use crate::php::fastcgi::FastCgiInstance;
use crate::php::model::PhpVersion;
use crate::process;
use crate::sites::model::Site;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const COMMON_EXTENSIONS: [&str; 6] = ["curl", "openssl", "mbstring", "pdo_mysql", "fileinfo", "gd"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Ok,
    Warning,
    Error,
    Skipped,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Status::Ok => "正常",
            Status::Warning => "警告",
            Status::Error => "错误",
            Status::Skipped => "未检测",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Php,
    Nginx,
    Site,
    Port,
}

impl Group {
    pub fn label(self) -> &'static str {
        match self {
            Group::Php => "PHP",
            Group::Nginx => "Nginx",
            Group::Site => "网站",
            Group::Port => "端口",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckItem {
    pub group: Group,
    pub target: String,
    pub name: String,
    pub status: Status,
    pub detail: String,
}

impl CheckItem {
    fn new(
        group: Group,
        target: &str,
        name: &str,
        status: Status,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            group,
            target: target.to_string(),
            name: name.to_string(),
            status,
            detail: detail.into(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Report {
    pub generated_at: String,
    pub items: Vec<CheckItem>,
}

impl Report {
    pub fn count(&self, status: Status) -> usize {
        self.items
            .iter()
            .filter(|item| item.status == status)
            .count()
    }

    pub fn summary(&self) -> String {
        format!(
            "正常 {} · 警告 {} · 错误 {} · 未检测 {}",
            self.count(Status::Ok),
            self.count(Status::Warning),
            self.count(Status::Error),
            self.count(Status::Skipped)
        )
    }

    pub fn succeeded(&self) -> bool {
        self.count(Status::Error) == 0
    }

    /// 可复制的纯文本诊断报告。
    pub fn to_text(&self) -> String {
        let mut text = format!(
            "RT Server Manager · 环境诊断报告\n生成时间：{}\n汇总：{}\n",
            self.generated_at,
            self.summary()
        );
        for item in &self.items {
            text.push_str(&format!(
                "\n[{}] {} | {} | {} | {}",
                item.group.label(),
                item.target,
                item.name,
                item.status.label(),
                item.detail
            ));
        }
        text
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    All,
    Php,
    Nginx,
    Sites,
    Ports,
}

#[derive(Debug, Clone)]
pub struct DiagnosticsInput {
    pub php: Vec<PhpVersion>,
    pub fastcgi: Vec<FastCgiInstance>,
    pub nginx_versions: Vec<NginxVersion>,
    pub nginx: Option<NginxInstance>,
    pub sites: Vec<Site>,
}

/// 一次 TCP 监听项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TcpEntry {
    pub local: String,
    pub port: u16,
    pub pid: u32,
}

impl TcpEntry {
    fn find(entries: &[TcpEntry], port: u16) -> Option<&TcpEntry> {
        entries
            .iter()
            .find(|entry| entry.port == port && entry.local.starts_with("127.0.0.1"))
            .or_else(|| entries.iter().find(|entry| entry.port == port))
    }
}

pub fn run(input: &DiagnosticsInput, scope: Scope) -> Report {
    let listeners = tcp_listeners();
    let mut items = Vec::new();

    if matches!(scope, Scope::All | Scope::Php) {
        for version in &input.php {
            items.extend(check_php(version, &input.fastcgi, &listeners));
        }
    }
    if matches!(scope, Scope::All | Scope::Nginx) {
        for version in &input.nginx_versions {
            items.extend(check_nginx(version, input.nginx.as_ref()));
        }
    }
    if matches!(scope, Scope::All | Scope::Sites) {
        for site in input.sites.iter().filter(|site| site.enabled) {
            items.extend(check_site(site, input, &listeners));
        }
    }
    if matches!(scope, Scope::All | Scope::Ports) {
        items.extend(check_ports(input, &listeners));
    }

    let report = Report {
        generated_at: logs::timestamp_seconds(),
        items,
    };
    logs::info(format!("环境诊断完成：{}", report.summary()));
    report
}

fn check_php(
    version: &PhpVersion,
    fastcgi: &[FastCgiInstance],
    listeners: &[TcpEntry],
) -> Vec<CheckItem> {
    let group = Group::Php;
    let target = &version.name;
    let mut items = Vec::new();

    let root = Path::new(&version.root);
    items.push(if root.is_dir() {
        CheckItem::new(group, target, "PHP 目录", Status::Ok, version.root.clone())
    } else {
        CheckItem::new(
            group,
            target,
            "PHP 目录",
            Status::Error,
            format!("目录不存在：{}", version.root),
        )
    });

    for (name, path) in [
        ("php.exe", &version.php_exe),
        ("php-cgi.exe", &version.php_cgi_exe),
        ("php.ini", &version.php_ini),
    ] {
        items.push(if Path::new(path).is_file() {
            CheckItem::new(group, target, name, Status::Ok, path.clone())
        } else {
            CheckItem::new(
                group,
                target,
                name,
                Status::Error,
                format!("文件不存在：{path}"),
            )
        });
    }

    match run_capture(&version.php_exe, &["-v"]) {
        Ok(output) => {
            let first = output.lines().next().unwrap_or_default().trim().to_string();
            let status = if first.to_ascii_lowercase().contains("php") {
                Status::Ok
            } else {
                Status::Warning
            };
            items.push(CheckItem::new(group, target, "可执行性", status, first));
        }
        Err(error) => items.push(CheckItem::new(
            group,
            target,
            "可执行性",
            Status::Error,
            error,
        )),
    }

    let ext_dir = root.join("ext");
    items.push(if ext_dir.is_dir() {
        CheckItem::new(
            group,
            target,
            "ext 目录",
            Status::Ok,
            ext_dir.display().to_string(),
        )
    } else {
        CheckItem::new(
            group,
            target,
            "ext 目录",
            Status::Warning,
            format!("未找到扩展目录：{}", ext_dir.display()),
        )
    });

    match std::fs::read_to_string(&version.php_ini) {
        Ok(text) => {
            let enabled = enabled_extensions(&text);
            let missing: Vec<&str> = COMMON_EXTENSIONS
                .iter()
                .copied()
                .filter(|name| !enabled.iter().any(|value| value == name))
                .collect();
            let status = if missing.is_empty() {
                Status::Ok
            } else {
                Status::Warning
            };
            let detail = if missing.is_empty() {
                "常见扩展均已启用".to_string()
            } else {
                format!("未启用常见扩展：{}", missing.join("、"))
            };
            items.push(CheckItem::new(group, target, "常用扩展", status, detail));
        }
        Err(error) => items.push(CheckItem::new(
            group,
            target,
            "常用扩展",
            Status::Warning,
            format!("无法读取 php.ini：{error}"),
        )),
    }

    let instance = fastcgi
        .iter()
        .find(|instance| instance.version_id == version.id);
    let running_instance = instance.filter(|item| process::is_running_as(&item.identity));
    match running_instance {
        Some(instance) => items.push(CheckItem::new(
            group,
            target,
            "FastCGI 进程",
            Status::Ok,
            format!(
                "PID {}，端口 {}，启动于 {}",
                instance.identity.pid, instance.port, instance.started_at
            ),
        )),
        None if instance.is_some() => items.push(CheckItem::new(
            group,
            target,
            "FastCGI 进程",
            Status::Error,
            format!(
                "记录中的进程已退出（PID {}）",
                instance.map(|item| item.identity.pid).unwrap_or_default()
            ),
        )),
        None => items.push(CheckItem::new(
            group,
            target,
            "FastCGI 进程",
            Status::Skipped,
            "未运行",
        )),
    }

    items.push(port_item(
        Group::Php,
        target,
        &format!("FastCGI 端口 {}", version.fastcgi_port),
        version.fastcgi_port,
        running_instance.map(|item| item.identity.pid),
        running_instance.map(|item| item.identity.image_path.as_str()),
        running_instance.is_some(),
        listeners,
    ));

    items
}

fn check_nginx(version: &NginxVersion, instance: Option<&NginxInstance>) -> Vec<CheckItem> {
    let group = Group::Nginx;
    let target = &version.name;
    let mut items = Vec::new();
    let root = Path::new(&version.root);

    items.push(if root.is_dir() {
        CheckItem::new(
            group,
            target,
            "Nginx 目录",
            Status::Ok,
            version.root.clone(),
        )
    } else {
        CheckItem::new(
            group,
            target,
            "Nginx 目录",
            Status::Error,
            format!("目录不存在：{}", version.root),
        )
    });

    items.push(if Path::new(&version.nginx_exe).is_file() {
        CheckItem::new(
            group,
            target,
            "nginx.exe",
            Status::Ok,
            version.nginx_exe.clone(),
        )
    } else {
        CheckItem::new(
            group,
            target,
            "nginx.exe",
            Status::Error,
            format!("文件不存在：{}", version.nginx_exe),
        )
    });

    match run_capture(&version.nginx_exe, &["-v"]) {
        Ok(output) => {
            let first = output.lines().next().unwrap_or_default().trim().to_string();
            let status = if first.to_ascii_lowercase().contains("nginx") {
                Status::Ok
            } else {
                Status::Warning
            };
            items.push(CheckItem::new(group, target, "可执行性", status, first));
        }
        Err(error) => items.push(CheckItem::new(
            group,
            target,
            "可执行性",
            Status::Error,
            error,
        )),
    }

    match std::fs::read_to_string(&version.config_file) {
        Ok(text) => {
            items.push(CheckItem::new(
                group,
                target,
                "主配置可读",
                Status::Ok,
                format!("{}（{} 行）", version.config_file, text.lines().count()),
            ));
            items.push(if text.contains(crate::sites::generator::INCLUDE_LINE) {
                CheckItem::new(
                    group,
                    target,
                    "虚拟主机挂载",
                    Status::Ok,
                    crate::sites::generator::INCLUDE_LINE.to_string(),
                )
            } else {
                CheckItem::new(
                    group,
                    target,
                    "虚拟主机挂载",
                    Status::Error,
                    "主配置未 include vhosts/*.conf，网站配置不会生效".to_string(),
                )
            });
            if text.contains(crate::sites::generator::LEGACY_INCLUDE_LINE) {
                items.push(CheckItem::new(
                    group,
                    target,
                    "旧版挂载",
                    Status::Warning,
                    "仍存在 include rt/sites/*.conf，请执行一键启动完成迁移".to_string(),
                ));
            }
        }
        Err(error) => items.push(CheckItem::new(
            group,
            target,
            "主配置可读",
            Status::Error,
            format!("无法读取 {}：{error}", version.config_file),
        )),
    }

    let vhosts = crate::sites::generator::vhosts_dir(root);
    items.push(if vhosts.is_dir() {
        CheckItem::new(
            group,
            target,
            "vhosts 目录",
            Status::Ok,
            vhosts.display().to_string(),
        )
    } else {
        CheckItem::new(
            group,
            target,
            "vhosts 目录",
            Status::Warning,
            format!("目录不存在：{}", vhosts.display()),
        )
    });

    for (name, path) in [
        ("日志目录", &version.logs_dir),
        ("临时目录", &version.temp_dir),
    ] {
        items.push(if Path::new(path).is_dir() {
            CheckItem::new(group, target, name, Status::Ok, path.clone())
        } else {
            CheckItem::new(
                group,
                target,
                name,
                Status::Warning,
                format!("目录不存在：{path}"),
            )
        });
    }

    items.push(match nginx_runtime::test_config(version) {
        Ok(output) => CheckItem::new(group, target, "配置语法", Status::Ok, output),
        Err(error) => CheckItem::new(group, target, "配置语法", Status::Error, error),
    });

    let current = instance.filter(|instance| instance.version_id == version.id);
    let running_instance = current.filter(|item| nginx_runtime::verify(item));
    match running_instance {
        Some(instance) => items.push(CheckItem::new(
            group,
            target,
            "进程状态",
            Status::Ok,
            format!(
                "PID {}，端口 {}，启动于 {}",
                instance.identity.pid, instance.port, instance.started_at
            ),
        )),
        None if current.is_some() => items.push(CheckItem::new(
            group,
            target,
            "进程状态",
            Status::Error,
            format!(
                "记录中的进程已退出（PID {}）",
                current.map(|item| item.identity.pid).unwrap_or_default()
            ),
        )),
        None => items.push(CheckItem::new(
            group,
            target,
            "进程状态",
            Status::Skipped,
            "未运行",
        )),
    }

    items
}

fn check_site(site: &Site, input: &DiagnosticsInput, listeners: &[TcpEntry]) -> Vec<CheckItem> {
    let group = Group::Site;
    let target = &site.name;
    let mut items = Vec::new();

    let root = Path::new(&site.root);
    items.push(if root.is_dir() {
        CheckItem::new(group, target, "网站根目录", Status::Ok, site.root.clone())
    } else {
        CheckItem::new(
            group,
            target,
            "网站根目录",
            Status::Error,
            format!("目录不存在：{}", site.root),
        )
    });

    if root.is_dir() {
        let found = site
            .index_files
            .iter()
            .find(|name| root.join(name).is_file())
            .cloned();
        items.push(match found {
            Some(name) => CheckItem::new(group, target, "首页文件", Status::Ok, name),
            None => CheckItem::new(
                group,
                target,
                "首页文件",
                Status::Warning,
                format!("未找到首页文件：{}", site.index_files.join("、")),
            ),
        });
    }

    match site.php_version_id.as_deref() {
        None => items.push(CheckItem::new(
            group,
            target,
            "PHP 版本",
            Status::Ok,
            "纯静态网站",
        )),
        Some(id) => {
            let version_name = input
                .php
                .iter()
                .find(|version| version.id == id)
                .map(|version| version.name.clone())
                .unwrap_or_else(|| id.to_string());
            let running = input
                .fastcgi
                .iter()
                .find(|instance| instance.version_id == id)
                .filter(|instance| process::is_running_as(&instance.identity));
            match running {
                Some(instance) => items.push(CheckItem::new(
                    group,
                    target,
                    "PHP 版本",
                    Status::Ok,
                    format!(
                        "{version_name}（PID {}，端口 {}）",
                        instance.identity.pid, instance.port
                    ),
                )),
                None => items.push(CheckItem::new(
                    group,
                    target,
                    "PHP 版本",
                    Status::Error,
                    format!("{version_name} 的 FastCGI 未运行，网站将返回 502"),
                )),
            }
        }
    }

    let nginx_root = input
        .nginx
        .as_ref()
        .map(|instance| instance.root.clone())
        .or_else(|| {
            input
                .nginx_versions
                .first()
                .map(|version| version.root.clone())
        });
    match nginx_root {
        Some(root) => {
            let root_path = Path::new(&root);
            let active = crate::sites::generator::vhost_file(root_path, &site.domain);
            let disabled = crate::sites::generator::vhost_disabled_file(root_path, &site.domain);
            if active.is_file() {
                match std::fs::read_to_string(&active) {
                    Ok(text) => {
                        items.push(CheckItem::new(
                            group,
                            target,
                            "站点配置",
                            Status::Ok,
                            active.display().to_string(),
                        ));
                        if let Some(id) = site.php_version_id.as_deref() {
                            let expected = input
                                .fastcgi
                                .iter()
                                .find(|instance| instance.version_id == id)
                                .map(|instance| instance.port);
                            match expected {
                                Some(port)
                                    if text
                                        .contains(&format!("fastcgi_pass 127.0.0.1:{port};")) =>
                                {
                                    items.push(CheckItem::new(
                                        group,
                                        target,
                                        "PHP 指向",
                                        Status::Ok,
                                        format!("fastcgi_pass 127.0.0.1:{port}"),
                                    ))
                                }
                                Some(port) => items.push(CheckItem::new(
                                    group,
                                    target,
                                    "PHP 指向",
                                    Status::Error,
                                    format!("配置未指向 PHP 端口 {port}，请重新启用网站"),
                                )),
                                None => items.push(CheckItem::new(
                                    group,
                                    target,
                                    "PHP 指向",
                                    Status::Skipped,
                                    "绑定的 PHP 未运行",
                                )),
                            }
                        }
                    }
                    Err(error) => items.push(CheckItem::new(
                        group,
                        target,
                        "站点配置",
                        Status::Error,
                        format!("无法读取 {}：{error}", active.display()),
                    )),
                }
            } else if disabled.is_file() {
                items.push(CheckItem::new(
                    group,
                    target,
                    "站点配置",
                    Status::Warning,
                    format!("已停用：{}", disabled.display()),
                ));
            } else {
                items.push(CheckItem::new(
                    group,
                    target,
                    "站点配置",
                    Status::Error,
                    format!("未找到 {}", active.display()),
                ));
            }

            // 手工配置与登记站点同名时，Nginx 只会采用先加载的一处。
            if let Ok(entries) = std::fs::read_dir(crate::sites::generator::vhosts_dir(root_path)) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path == active
                        || path.extension().and_then(|value| value.to_str()) != Some("conf")
                    {
                        continue;
                    }
                    let Ok(text) = std::fs::read_to_string(&path) else {
                        continue;
                    };
                    if text.starts_with(crate::sites::generator::GENERATED_MARKER) {
                        continue;
                    }
                    if text.contains("server_name") && text.contains(&site.domain) {
                        items.push(CheckItem::new(
                            group,
                            target,
                            "同名手工配置",
                            Status::Warning,
                            format!(
                                "{} 也声明了 {}，Nginx 可能忽略其中一处",
                                path.display(),
                                site.domain
                            ),
                        ));
                    }
                }
            }
        }
        None => items.push(CheckItem::new(
            group,
            target,
            "站点配置",
            Status::Warning,
            "未登记 Nginx 版本，无法定位 vhosts 目录",
        )),
    }

    let nginx_running = input
        .nginx
        .as_ref()
        .map(nginx_runtime::verify)
        .unwrap_or(false);
    if !nginx_running {
        items.push(CheckItem::new(
            group,
            target,
            "HTTP 可访问性",
            Status::Skipped,
            "Nginx 未运行",
        ));
    } else {
        items.push(match http_probe(site.http_port, &site.domain) {
            Ok(code) if code < 400 => CheckItem::new(
                group,
                target,
                "HTTP 可访问性",
                Status::Ok,
                format!("http://{}:{}/ 返回 {code}", site.domain, site.http_port),
            ),
            Ok(code) => CheckItem::new(
                group,
                target,
                "HTTP 可访问性",
                Status::Warning,
                format!("http://{}:{}/ 返回 {code}", site.domain, site.http_port),
            ),
            Err(error) => CheckItem::new(group, target, "HTTP 可访问性", Status::Error, error),
        });
    }

    // 端口归属信息用于排查 502 / 端口冲突。
    if !listeners.iter().any(|entry| entry.port == site.http_port) {
        items.push(CheckItem::new(
            group,
            target,
            "监听端口",
            Status::Warning,
            format!("127.0.0.1:{} 未监听", site.http_port),
        ));
    }

    items
}

fn check_ports(input: &DiagnosticsInput, listeners: &[TcpEntry]) -> Vec<CheckItem> {
    let mut items = Vec::new();
    let target = "端口诊断";

    // 端口诊断始终检查占用情况，不因服务未运行而跳过。
    for version in &input.php {
        let instance = input
            .fastcgi
            .iter()
            .find(|instance| instance.version_id == version.id);
        items.push(port_item(
            Group::Port,
            &version.name,
            &format!("FastCGI 端口 {}", version.fastcgi_port),
            version.fastcgi_port,
            instance.map(|item| item.identity.pid),
            instance.map(|item| item.identity.image_path.as_str()),
            true,
            listeners,
        ));
    }

    for site in input.sites.iter().filter(|site| site.enabled) {
        let nginx = input.nginx.as_ref();
        items.push(port_item(
            Group::Port,
            &site.name,
            "网站监听端口",
            site.http_port,
            nginx.map(|instance| instance.identity.pid),
            nginx.map(|instance| instance.identity.image_path.as_str()),
            true,
            listeners,
        ));
    }

    if items.is_empty() {
        items.push(CheckItem::new(
            Group::Port,
            target,
            "端口",
            Status::Skipped,
            "没有已登记的端口",
        ));
    }

    items
}

#[allow(clippy::too_many_arguments)]
fn port_item(
    group: Group,
    target: &str,
    name: &str,
    port: u16,
    expected_pid: Option<u32>,
    expected_image: Option<&str>,
    running: bool,
    listeners: &[TcpEntry],
) -> CheckItem {
    let Some(entry) = TcpEntry::find(listeners, port) else {
        return if running {
            CheckItem::new(
                group,
                target,
                name,
                Status::Warning,
                format!("127.0.0.1:{port} 未监听"),
            )
        } else {
            CheckItem::new(
                group,
                target,
                name,
                Status::Skipped,
                format!("服务未运行，127.0.0.1:{port} 未监听"),
            )
        };
    };

    let image = process_image(entry.pid);
    let owner = if entry.pid == 0 {
        "系统进程".to_string()
    } else {
        image
            .as_deref()
            .and_then(|path| path.rsplit('\\').next())
            .unwrap_or("未知程序")
            .to_string()
    };

    if expected_pid == Some(entry.pid) {
        return CheckItem::new(
            group,
            target,
            name,
            Status::Ok,
            format!("{}，由 RT 管理进程占用（PID {}）", entry.local, entry.pid),
        );
    }

    // Nginx 在 Windows 上由主进程 + 工作进程组成，监听端口可能由工作进程持有；
    // 同一可执行文件的进程视为正常情况，不报告为端口冲突。
    if let (Some(expected), Some(actual)) = (expected_image, image.as_deref()) {
        if expected.eq_ignore_ascii_case(actual) {
            return CheckItem::new(
                group,
                target,
                name,
                Status::Ok,
                format!(
                    "{}，由同一程序的其他进程占用（PID {}，{owner}）",
                    entry.local, entry.pid
                ),
            );
        }
    }

    let hint = match expected_pid {
        Some(pid) => format!("，期望 PID {pid}"),
        None => String::new(),
    };
    CheckItem::new(
        group,
        target,
        name,
        Status::Warning,
        format!(
            "{}，被其他程序占用：PID {}（{owner}）{hint}",
            entry.local, entry.pid
        ),
    )
}

/// 读取系统 TCP 监听表（netstat -ano），解析失败时返回空表。
fn tcp_listeners() -> Vec<TcpEntry> {
    let output = Command::new("netstat")
        .args(["-ano", "-p", "tcp"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    match output {
        Ok(output) => parse_netstat(&String::from_utf8_lossy(&output.stdout)),
        Err(error) => {
            logs::warn(format!("读取端口列表失败：{error}"));
            Vec::new()
        }
    }
}

fn parse_netstat(text: &str) -> Vec<TcpEntry> {
    let mut entries = Vec::new();
    for line in text.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 5 || !parts.contains(&"LISTENING") {
            continue;
        }
        let local = parts[1];
        let Some((_, port)) = local.rsplit_once(':') else {
            continue;
        };
        let (Ok(port), Ok(pid)) = (port.parse::<u16>(), parts[4].parse::<u32>()) else {
            continue;
        };
        entries.push(TcpEntry {
            local: local.to_string(),
            port,
            pid,
        });
    }
    entries
}

fn process_image(pid: u32) -> Option<String> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }
        let mut buffer = vec![0u16; 1024];
        let mut size = buffer.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, 0, buffer.as_mut_ptr(), &mut size);
        CloseHandle(handle);
        if ok == 0 {
            return None;
        }
        Some(String::from_utf16_lossy(&buffer[..size as usize]))
    }
}

fn run_capture(exe: &str, args: &[&str]) -> Result<String, String> {
    let output = Command::new(exe)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|error| format!("无法执行 {exe}：{error}"))?;
    let mut text = String::from_utf8_lossy(&output.stdout).to_string();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    let text = text.trim().to_string();
    if text.is_empty() {
        return Err(format!(
            "{exe} 没有输出（退出码 {:?}）",
            output.status.code()
        ));
    }
    Ok(text)
}

/// 读取 php.ini 中启用（未被注释）的扩展名。
fn enabled_extensions(ini_text: &str) -> Vec<String> {
    let mut names = Vec::new();
    for line in ini_text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with(';') || trimmed.starts_with('#') {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        let Some(rest) = lower
            .strip_prefix("extension")
            .or_else(|| lower.strip_prefix("zend_extension"))
        else {
            continue;
        };
        let Some(value) = rest.trim_start().strip_prefix('=') else {
            continue;
        };
        let name = value.trim().trim_matches('"');
        if name.is_empty() {
            continue;
        }
        let file = name.rsplit(['/', '\\']).next().unwrap_or(name);
        let file = file.strip_prefix("php_").unwrap_or(file);
        let file = file.strip_suffix(".dll").unwrap_or(file);
        names.push(file.to_string());
    }
    names
}

fn http_probe(port: u16, host: &str) -> Result<u16, String> {
    let address: SocketAddr = format!("127.0.0.1:{port}")
        .parse()
        .map_err(|error| format!("端口无效：{error}"))?;
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_millis(1500))
        .map_err(|error| format!("连接 127.0.0.1:{port} 失败：{error}"))?;
    stream
        .set_read_timeout(Some(Duration::from_millis(2000)))
        .map_err(|error| format!("设置读取超时失败：{error}"))?;
    let request = format!("GET / HTTP/1.0\r\nHost: {host}\r\nConnection: close\r\n\r\n");
    stream
        .write_all(request.as_bytes())
        .map_err(|error| format!("发送请求失败：{error}"))?;
    let mut buffer = [0u8; 256];
    let read = stream
        .read(&mut buffer)
        .map_err(|error| format!("读取响应失败：{error}"))?;
    let text = String::from_utf8_lossy(&buffer[..read]);
    let status_line = text.lines().next().unwrap_or_default();
    status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| format!("无法解析响应：{status_line}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_netstat_extracts_listeners() {
        let text = "  TCP    0.0.0.0:80             0.0.0.0:0              LISTENING       4\n\
                    TCP    127.0.0.1:9003         0.0.0.0:0              LISTENING       4321\n\
                    TCP    127.0.0.1:8088         127.0.0.1:50000        ESTABLISHED     999\n\
                    UDP    0.0.0.0:500           *:*                                    1234\n";
        let entries = parse_netstat(text);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].port, 80);
        assert_eq!(entries[1].pid, 4321);
        assert_eq!(
            TcpEntry::find(&entries, 9003).map(|entry| entry.pid),
            Some(4321)
        );
        assert_eq!(TcpEntry::find(&entries, 8088), None);
    }

    #[test]
    fn find_prefers_loopback_entry() {
        let entries = vec![
            TcpEntry {
                local: "0.0.0.0:8089".to_string(),
                port: 8089,
                pid: 10,
            },
            TcpEntry {
                local: "127.0.0.1:8089".to_string(),
                port: 8089,
                pid: 20,
            },
        ];
        assert_eq!(
            TcpEntry::find(&entries, 8089).map(|entry| entry.pid),
            Some(20)
        );
    }

    #[test]
    fn enabled_extensions_skips_comments_and_normalizes() {
        let ini = "extension_dir=\"ext\"\n;extension=curl\nextension=php_mbstring.dll\nzend_extension = php_xdebug.dll\nextension=\"php_gd.dll\"\n";
        let names = enabled_extensions(ini);
        assert!(names.contains(&"mbstring".to_string()));
        assert!(names.contains(&"xdebug".to_string()));
        assert!(names.contains(&"gd".to_string()));
        assert!(!names.contains(&"curl".to_string()));
    }

    fn report() -> Report {
        Report {
            generated_at: "2026-12-26 10:00:00".to_string(),
            items: vec![
                CheckItem::new(
                    Group::Php,
                    "PHP 7.4.3",
                    "php.exe",
                    Status::Ok,
                    "D:/php/php.exe",
                ),
                CheckItem::new(
                    Group::Port,
                    "Nginx",
                    "HTTP 端口 8089",
                    Status::Warning,
                    "被其他程序占用",
                ),
                CheckItem::new(
                    Group::Site,
                    "网站 A",
                    "HTTP 可访问性",
                    Status::Error,
                    "连接失败",
                ),
                CheckItem::new(
                    Group::Nginx,
                    "Nginx 1.16.1",
                    "进程状态",
                    Status::Skipped,
                    "未运行",
                ),
            ],
        }
    }

    #[test]
    fn summary_counts_each_status() {
        let report = report();
        assert_eq!(report.count(Status::Ok), 1);
        assert_eq!(report.count(Status::Warning), 1);
        assert_eq!(report.count(Status::Error), 1);
        assert_eq!(report.count(Status::Skipped), 1);
        assert_eq!(report.summary(), "正常 1 · 警告 1 · 错误 1 · 未检测 1");
        assert!(!report.succeeded());
    }

    #[test]
    fn report_text_lists_every_item() {
        let text = report().to_text();
        assert!(text.contains("环境诊断报告"));
        assert!(text.contains("[PHP] PHP 7.4.3 | php.exe | 正常"));
        assert!(text.contains("[端口] Nginx | HTTP 端口 8089 | 警告"));
        assert_eq!(text.lines().filter(|line| line.starts_with('[')).count(), 4);
    }

    #[test]
    fn scope_selects_expected_groups() {
        // 空登记时各范围都不应产生检查项，避免虚构结果。
        let input = DiagnosticsInput {
            php: Vec::new(),
            fastcgi: Vec::new(),
            nginx_versions: Vec::new(),
            nginx: None,
            sites: Vec::new(),
        };
        assert!(run(&input, Scope::Php).items.is_empty());
        assert!(run(&input, Scope::Nginx).items.is_empty());
        assert!(run(&input, Scope::Sites).items.is_empty());
        assert_eq!(run(&input, Scope::Ports).items.len(), 1);
    }
}
