//! 配置变更动作：全部先备份再原子写入，失败时保持内存状态与磁盘一致。

use std::path::{Path, PathBuf};

use crate::app::orchestrator::EnvPlan;
use crate::app::state::AppState;
use crate::backup::{self as backup_center, BackupEntry, BackupSource};
use crate::core::backup;
use crate::core::config as core_config;
use crate::diagnostics::DiagnosticsInput;
use crate::logs;
use crate::logs::center as log_center;
use crate::nginx::config::{self as nginx_config, NginxVersionsFile};
use crate::nginx::detector::NginxDetection;
use crate::nginx::manager as nginx_manager;
use crate::nginx::model::NginxVersion;
use crate::nginx::runtime as nginx_runtime;
use crate::php::config::{self as php_config, PhpVersionsFile};
use crate::php::detector::PhpDetection;
use crate::php::fastcgi;
use crate::php::ini;
use crate::php::manager;
use crate::php::model::PhpVersion;
use crate::sites::config::{self as sites_config, SitesFile};
use crate::sites::manager as sites_manager;
use crate::sites::model::Site;
use crate::ui::navigation::NavPage;

const APP_BACKUP_TAG: &str = "app";

fn persist_versions(state: &AppState, versions: &[PhpVersion]) -> Result<(), String> {
    let file = PhpVersionsFile {
        schema_version: php_config::PHP_VERSIONS_SCHEMA_VERSION,
        versions: versions.to_vec(),
    };
    php_config::save(
        &state.paths.php_versions_file(),
        &state.paths.backup_dir(),
        &file,
    )
    .map_err(|error| error.to_string())
}

/// 登记检测通过的 PHP 目录。
pub fn register_php(state: &mut AppState, detection: &PhpDetection) -> Result<String, String> {
    let record = manager::build_record(detection, &state.php_versions)?;
    let mut versions = state.php_versions.clone();
    versions.push(record.clone());
    persist_versions(state, &versions)?;

    state.php_versions = versions;
    crate::php::model::sort_versions(
        &mut state.php_versions,
        state.config.default_php_version_id.as_deref(),
    );
    state.selected_php = Some(record.id.clone());
    let message = format!(
        "已登记 {}（{}，{}）",
        record.name,
        record.platform_label(),
        record.listen_address()
    );
    state.set_status(message.clone());
    logs::info(format!("登记 PHP 版本：{} → {}", record.name, record.root));
    Ok(message)
}

/// 设置默认 PHP 版本，写回 app.json。
pub fn set_default_php(state: &mut AppState, id: &str) -> Result<String, String> {
    let name = state
        .php_by_id(id)
        .map(|version| version.name.clone())
        .ok_or_else(|| "PHP 版本不存在".to_string())?;

    if state.config.default_php_version_id.as_deref() == Some(id) {
        return Ok(format!("{name} 已经是默认版本"));
    }

    backup::backup_file(
        &state.paths.app_config_file(),
        &state.paths.backup_dir(),
        APP_BACKUP_TAG,
    )
    .map_err(|error| error.to_string())?;

    let mut config = state.config.clone();
    config.default_php_version_id = Some(id.to_string());
    core_config::save_atomic(&state.paths.app_config_file(), &config)
        .map_err(|error| error.to_string())?;

    state.config = config;
    crate::php::model::sort_versions(
        &mut state.php_versions,
        state.config.default_php_version_id.as_deref(),
    );
    let message = format!("已将 {name} 设为默认 PHP 版本");
    state.set_status(message.clone());
    logs::info(message.clone());
    Ok(message)
}

/// 修改某个版本的 FastCGI 端口（运行中禁止修改）。
pub fn update_php_port(state: &mut AppState, id: &str, port: u16) -> Result<String, String> {
    if port == 0 {
        return Err("端口必须是 1～65535 之间的整数".to_string());
    }
    if state.running_instance(id).is_some() {
        return Err("该 PHP 版本正在运行，请先停止再修改端口".to_string());
    }

    let mut versions = state.php_versions.clone();
    let target = versions
        .iter_mut()
        .find(|version| version.id == id)
        .ok_or_else(|| "PHP 版本不存在".to_string())?;
    let old_port = target.fastcgi_port;
    if old_port == port {
        return Ok(format!("端口未变化，仍为 {port}"));
    }
    let name = target.name.clone();
    target.fastcgi_port = port;

    if versions
        .iter()
        .any(|version| version.id != id && version.fastcgi_port == port)
    {
        return Err(format!("端口 {port} 已被其他已登记版本使用"));
    }

    persist_versions(state, &versions)?;
    state.php_versions = versions;
    let message = format!("{name} 的 FastCGI 端口已从 {old_port} 改为 {port}");
    state.set_status(message.clone());
    logs::info(message.clone());
    Ok(message)
}

/// 移除版本登记，不删除磁盘上的 PHP 文件。
pub fn remove_php(state: &mut AppState, id: &str) -> Result<String, String> {
    if state.running_instance(id).is_some() {
        return Err("该 PHP 版本正在运行，请先停止再移除登记".to_string());
    }

    let mut versions = state.php_versions.clone();
    let index = versions
        .iter()
        .position(|version| version.id == id)
        .ok_or_else(|| "PHP 版本不存在".to_string())?;
    let removed = versions.remove(index);
    persist_versions(state, &versions)?;
    state.php_versions = versions;
    crate::php::model::sort_versions(
        &mut state.php_versions,
        state.config.default_php_version_id.as_deref(),
    );

    if state.selected_php.as_deref() == Some(id) {
        state.selected_php = state.php_versions.first().map(|version| version.id.clone());
    }

    // 默认版本被移除时清除引用，避免配置指向不存在的版本。
    if state.config.default_php_version_id.as_deref() == Some(id) {
        backup::backup_file(
            &state.paths.app_config_file(),
            &state.paths.backup_dir(),
            APP_BACKUP_TAG,
        )
        .map_err(|error| error.to_string())?;
        let mut config = state.config.clone();
        config.default_php_version_id = None;
        core_config::save_atomic(&state.paths.app_config_file(), &config)
            .map_err(|error| error.to_string())?;
        state.config = config;
    }

    let message = format!("已移除登记 {}（磁盘文件未删除）", removed.name);
    state.set_status(message.clone());
    logs::info(message.clone());
    Ok(message)
}

/// 保存 php.ini 常用配置：先备份原文件，再原子写入。
pub fn save_php_ini(
    state: &mut AppState,
    php_ini: &Path,
    values: &[(String, String)],
) -> Result<String, String> {
    let mut document = ini::load(php_ini).map_err(|error| error.to_string())?;
    for (key, value) in values {
        document.set_value(key, value);
    }
    ini::save(php_ini, &state.paths.backup_dir(), &document).map_err(|error| error.to_string())?;

    let message = format!("已保存 {}（修改前已备份）", php_ini.display());
    state.set_status(message.clone());
    logs::info(message.clone());
    Ok(message)
}

fn persist_nginx_versions(state: &AppState, versions: &[NginxVersion]) -> Result<(), String> {
    let file = NginxVersionsFile {
        schema_version: nginx_config::NGINX_VERSIONS_SCHEMA_VERSION,
        versions: versions.to_vec(),
    };
    nginx_config::save(
        &state.paths.nginx_versions_file(),
        &state.paths.backup_dir(),
        &file,
    )
    .map_err(|error| error.to_string())
}

/// 登记检测通过的 Nginx 目录。
pub fn register_nginx(state: &mut AppState, detection: &NginxDetection) -> Result<String, String> {
    let record = nginx_manager::build_record(detection, &state.nginx_versions)?;
    let mut versions = state.nginx_versions.clone();
    versions.push(record.clone());
    persist_nginx_versions(state, &versions)?;

    // 登记后立即写入 RT 标准主配置并创建 conf/vhosts，原主配置会先备份。
    let layout_note =
        match crate::sites::apply::ensure_layout(&record, &state.paths.backup_dir(), true) {
            Ok(status) => status.summary(),
            Err(error) => {
                logs::warn(format!("初始化 Nginx 目录布局失败：{error}"));
                format!("布局初始化失败：{error}")
            }
        };

    state.nginx_versions = versions;
    crate::nginx::model::sort_versions(
        &mut state.nginx_versions,
        state.config.default_nginx_version_id.as_deref(),
    );
    state.selected_nginx = Some(record.id.clone());
    let message = format!("已登记 {}（{}）；{layout_note}", record.name, record.root);
    state.set_status(message.clone());
    logs::info(format!(
        "登记 Nginx 版本：{} → {}",
        record.name, record.root
    ));
    Ok(message)
}

/// 启动时扫描程序目录下的 `nginx\*` 与 `php\*`，自动登记可用版本。
///
/// 只补充尚未登记的目录，不修改已有登记；默认版本为空时用第一个版本补上。
pub fn auto_detect_local_versions(state: &mut AppState) -> Vec<String> {
    let base = state.paths.base_dir().to_path_buf();
    let mut messages = Vec::new();

    for path in sub_dirs(&base.join("php")) {
        if state
            .php_versions
            .iter()
            .any(|version| same_dir(&version.root, &path))
        {
            continue;
        }
        let detection = crate::php::detector::detect(&path);
        if !detection.usable() {
            continue;
        }
        match register_php(state, &detection) {
            Ok(message) => messages.push(format!("自动登记 PHP：{message}（{}）", path.display())),
            Err(error) => logs::warn(format!("自动登记 PHP 失败（{}）：{error}", path.display())),
        }
    }

    for path in sub_dirs(&base.join("nginx")) {
        if state
            .nginx_versions
            .iter()
            .any(|version| same_dir(&version.root, &path))
        {
            continue;
        }
        let detection = crate::nginx::detector::detect(&path);
        if !detection.usable() {
            continue;
        }
        match register_nginx(state, &detection) {
            Ok(message) => {
                messages.push(format!("自动登记 Nginx：{message}（{}）", path.display()))
            }
            Err(error) => logs::warn(format!(
                "自动登记 Nginx 失败（{}）：{error}",
                path.display()
            )),
        }
    }

    // 默认版本无效（未设置或登记已删除）时，指向版本号最高的一个。
    let php_default_invalid = state
        .config
        .default_php_version_id
        .as_ref()
        .map(|id| !state.php_versions.iter().any(|version| &version.id == id))
        .unwrap_or(true);
    if php_default_invalid {
        if let Some(id) = state
            .php_versions
            .iter()
            .max_by(|left, right| {
                crate::core::validation::compare_version(&left.version, &right.version)
            })
            .map(|version| version.id.clone())
        {
            if let Err(error) = set_default_php(state, &id) {
                logs::warn(format!("设置默认 PHP 失败：{error}"));
            }
        }
    }
    let nginx_default_invalid = state
        .config
        .default_nginx_version_id
        .as_ref()
        .map(|id| !state.nginx_versions.iter().any(|version| &version.id == id))
        .unwrap_or(true);
    if nginx_default_invalid {
        if let Some(id) = state
            .nginx_versions
            .iter()
            .max_by(|left, right| {
                crate::core::validation::compare_version(&left.version, &right.version)
            })
            .map(|version| version.id.clone())
        {
            if let Err(error) = set_default_nginx(state, &id) {
                logs::warn(format!("设置默认 Nginx 失败：{error}"));
            }
        }
    }

    for message in &messages {
        logs::info(message);
    }
    messages
}

fn sub_dirs(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths: Vec<std::path::PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    paths.sort();
    paths
}

fn same_dir(root: &str, path: &std::path::Path) -> bool {
    let left = std::fs::canonicalize(root).unwrap_or_else(|_| std::path::PathBuf::from(root));
    let right = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    left.to_string_lossy()
        .eq_ignore_ascii_case(&right.to_string_lossy())
}

/// 设置默认 Nginx 版本。只修改配置，不切换正在运行的实例。
pub fn set_default_nginx(state: &mut AppState, id: &str) -> Result<String, String> {
    let name = state
        .nginx_by_id(id)
        .map(|version| version.name.clone())
        .ok_or_else(|| "Nginx 版本不存在".to_string())?;

    if state.config.default_nginx_version_id.as_deref() == Some(id) {
        return Ok(format!("{name} 已经是默认版本"));
    }

    backup::backup_file(
        &state.paths.app_config_file(),
        &state.paths.backup_dir(),
        APP_BACKUP_TAG,
    )
    .map_err(|error| error.to_string())?;

    let mut config = state.config.clone();
    config.default_nginx_version_id = Some(id.to_string());
    core_config::save_atomic(&state.paths.app_config_file(), &config)
        .map_err(|error| error.to_string())?;

    state.config = config;
    crate::nginx::model::sort_versions(
        &mut state.nginx_versions,
        state.config.default_nginx_version_id.as_deref(),
    );
    let message = format!("已将 {name} 设为默认 Nginx 版本");
    state.set_status(message.clone());
    logs::info(message.clone());
    Ok(message)
}

/// 移除版本登记，不删除磁盘上的 Nginx 文件。
pub fn remove_nginx(state: &mut AppState, id: &str) -> Result<String, String> {
    if state.nginx_running(id) {
        return Err("该 Nginx 版本正在运行，请先停止再移除登记".to_string());
    }

    let mut versions = state.nginx_versions.clone();
    let index = versions
        .iter()
        .position(|version| version.id == id)
        .ok_or_else(|| "Nginx 版本不存在".to_string())?;
    let removed = versions.remove(index);
    persist_nginx_versions(state, &versions)?;
    state.nginx_versions = versions;

    if state.selected_nginx.as_deref() == Some(id) {
        state.selected_nginx = state
            .nginx_versions
            .first()
            .map(|version| version.id.clone());
    }

    if state.config.default_nginx_version_id.as_deref() == Some(id) {
        backup::backup_file(
            &state.paths.app_config_file(),
            &state.paths.backup_dir(),
            APP_BACKUP_TAG,
        )
        .map_err(|error| error.to_string())?;
        let mut config = state.config.clone();
        config.default_nginx_version_id = None;
        core_config::save_atomic(&state.paths.app_config_file(), &config)
            .map_err(|error| error.to_string())?;
        state.config = config;
    }

    let message = format!("已移除登记 {}（磁盘文件未删除）", removed.name);
    state.set_status(message.clone());
    logs::info(message.clone());
    Ok(message)
}

fn persist_sites(state: &AppState, sites: &[Site]) -> Result<(), String> {
    let file = SitesFile {
        schema_version: sites_config::SITES_SCHEMA_VERSION,
        sites: sites.to_vec(),
    };
    sites_config::save(&state.paths.sites_file(), &state.paths.backup_dir(), &file)
        .map_err(|error| error.to_string())
}

/// 新增网站登记时使用的 HTTP 端口：优先当前运行的 Nginx，其次默认/首个版本。
fn ensure_php_registered(state: &AppState, php_id: Option<&str>) -> Result<(), String> {
    if let Some(id) = php_id {
        if !id.trim().is_empty() && state.php_by_id(id.trim()).is_none() {
            return Err(format!("PHP 版本未登记：{id}"));
        }
    }
    Ok(())
}

/// 新增网站登记（默认未启用，启用时才生成 Nginx 配置）。
pub fn register_site(
    state: &mut AppState,
    name: &str,
    domain: &str,
    root: &str,
    http_port: u16,
    php_version_id: Option<&str>,
) -> Result<String, String> {
    ensure_php_registered(state, php_version_id)?;
    let site = sites_manager::build(
        &state.sites,
        name,
        domain,
        root,
        php_version_id,
        http_port,
        &logs::timestamp_seconds(),
    )?;

    let mut sites = state.sites.clone();
    sites.push(site.clone());
    persist_sites(state, &sites)?;

    state.sites = sites;
    state.selected_site = Some(site.id.clone());
    let message = format!(
        "已添加网站 {}（{}），启用后生成 Nginx 配置",
        site.name, site.domain
    );
    state.set_status(message.clone());
    logs::info(format!(
        "登记网站：{}（{}）根目录 {}",
        site.name, site.domain, site.root
    ));
    Ok(message)
}

/// 修改网站登记字段；已启用的网站也允许修改，由调用方决定何时重新生成配置。
pub fn update_site(
    state: &mut AppState,
    id: &str,
    name: &str,
    domain: &str,
    root: &str,
    http_port: u16,
    php_version_id: Option<&str>,
) -> Result<String, String> {
    if state.site_by_id(id).is_none() {
        return Err("网站登记不存在".to_string());
    }
    ensure_php_registered(state, php_version_id)?;
    let (name, domain, root, http_port, php) = sites_manager::validate_edit(
        &state.sites,
        id,
        name,
        domain,
        root,
        http_port,
        php_version_id,
    )?;

    let mut sites = state.sites.clone();
    let Some(target) = sites.iter_mut().find(|site| site.id == id) else {
        return Err("网站登记不存在".to_string());
    };
    target.name = name;
    target.domain = domain;
    target.root = root;
    target.http_port = http_port;
    target.php_version_id = php;
    target.updated_at = logs::timestamp_seconds();
    let updated = target.clone();
    persist_sites(state, &sites)?;
    state.sites = sites;

    let message = format!("已更新网站 {}（{}）", updated.name, updated.domain);
    state.set_status(message.clone());
    logs::info(message.clone());
    Ok(message)
}

/// 移除网站登记：不删除网站根目录，也不处理已生成的配置（调用方需先停用）。
pub fn remove_site(state: &mut AppState, id: &str) -> Result<String, String> {
    let current = state
        .site_by_id(id)
        .cloned()
        .ok_or_else(|| "网站登记不存在".to_string())?;
    if current.enabled {
        return Err("网站已启用，请先停用再删除".to_string());
    }

    let mut sites = state.sites.clone();
    sites.retain(|site| site.id != id);
    persist_sites(state, &sites)?;
    state.sites = sites;
    if state.selected_site.as_deref() == Some(id) {
        state.selected_site = state.sites.first().map(|site| site.id.clone());
    }

    let message = format!("已删除网站登记 {}（网站根目录未删除）", current.name);
    state.set_status(message.clone());
    logs::info(message.clone());
    Ok(message)
}

/// 统一服务控制的执行计划：默认 PHP 版本 + 启用网站绑定的 PHP 版本，以及默认 Nginx 版本。
pub fn env_plan(state: &AppState) -> EnvPlan {
    let mut needed: Vec<String> = Vec::new();
    if let Some(id) = state.config.default_php_version_id.clone() {
        needed.push(id);
    }
    for site in state.sites.iter().filter(|site| site.enabled) {
        if let Some(id) = site.php_version_id.clone() {
            if !needed.contains(&id) {
                needed.push(id);
            }
        }
    }

    let php_versions = state
        .php_versions
        .iter()
        .filter(|version| version.enabled && needed.contains(&version.id))
        .cloned()
        .collect();

    let nginx_version = state
        .config
        .default_nginx_version_id
        .as_ref()
        .and_then(|id| {
            state
                .nginx_versions
                .iter()
                .find(|version| &version.id == id)
        })
        .or_else(|| state.nginx_versions.first())
        .cloned();

    EnvPlan {
        php_versions,
        running_php: state.fastcgi.clone(),
        nginx_version,
        running_nginx: state.nginx.clone(),
        sites: state.sites.clone(),
        backup_dir: state.paths.backup_dir(),
    }
}

/// 重建日志来源列表：RT 日志、各 PHP 版本错误日志、各 Nginx 版本日志与已启用网站日志。
pub fn sync_log_sources(state: &mut AppState) {
    let php: Vec<log_center::PhpLogEntry> = state
        .php_versions
        .iter()
        .map(|version| log_center::PhpLogEntry {
            version_id: version.id.clone(),
            version_name: version.name.clone(),
            error_log: php_error_log_path(version),
        })
        .collect();

    let nginx: Vec<log_center::NginxLogEntry> = state
        .nginx_versions
        .iter()
        .map(|version| log_center::NginxLogEntry {
            version_id: version.id.clone(),
            version_name: version.name.clone(),
            root: PathBuf::from(&version.root),
        })
        .collect();

    let nginx_root = state
        .config
        .default_nginx_version_id
        .as_ref()
        .and_then(|id| {
            state
                .nginx_versions
                .iter()
                .find(|version| &version.id == id)
        })
        .or_else(|| state.nginx_versions.first())
        .map(|version| PathBuf::from(&version.root));

    let sites: Vec<log_center::SiteLogEntry> = match &nginx_root {
        Some(root) => state
            .sites
            .iter()
            .filter(|site| site.enabled)
            .map(|site| log_center::SiteLogEntry {
                site_id: site.id.clone(),
                site_name: site.name.clone(),
                nginx_root: root.clone(),
            })
            .collect(),
        None => Vec::new(),
    };

    let rt_log = crate::logs::log_file_path(state.paths.base_dir());
    state.logs.sources = log_center::collect(rt_log, &php, &nginx, &sites);

    let still_exists = state
        .logs
        .selected
        .as_deref()
        .map(|id| state.logs.sources.iter().any(|source| source.id == id))
        .unwrap_or(false);
    if !still_exists {
        state.logs.selected = state.logs.sources.first().map(|source| source.id.clone());
        state.logs.tail = None;
    }
}

/// 选择日志来源并立即读取一次，避免界面空白。
pub fn select_log_source(state: &mut AppState, id: &str) {
    let Some(source) = state
        .logs
        .sources
        .iter()
        .find(|source| source.id == id)
        .cloned()
    else {
        return;
    };

    let mut tail = log_center::LogTail::new(source.path.clone());
    tail.poll(log_center::READ_CHUNK_BYTES);
    state.logs.selected = Some(id.to_string());
    state.logs.tail = Some(tail);
    state.logs.scroll = 0;
}

/// 轮询当前来源的增量内容，返回是否读到新行。
pub fn poll_log(state: &mut AppState) -> bool {
    if state.page != NavPage::Logs || state.logs.paused {
        return false;
    }
    let Some(tail) = state.logs.tail.as_mut() else {
        return false;
    };
    tail.poll(log_center::READ_CHUNK_BYTES)
}

/// 一键启动 / 重启后回写可能更新的站点登记（端口、配置路径、日志路径）。
pub fn save_sites_after_env(state: &mut AppState, sites: Vec<Site>) {
    let changed = sites.len() != state.sites.len()
        || sites.iter().zip(state.sites.iter()).any(|(new, old)| {
            new.id != old.id
                || new.enabled != old.enabled
                || new.http_port != old.http_port
                || new.config_file != old.config_file
                || new.access_log != old.access_log
                || new.error_log != old.error_log
        });

    if changed {
        match persist_sites(state, &sites) {
            Ok(()) => logs::info(format!("已更新站点登记：{} 个", sites.len())),
            Err(error) => logs::warn(format!("保存站点登记失败：{error}")),
        }
    }
    state.sites = sites;
}

/// 退出 RT 前停止给定的 RT 管理实例（不影响外部进程）；单步失败只收集错误，继续处理其余实例。
///
/// Nginx 的停止涉及等待主进程退出，与 PHP 的终止一起并行执行，避免退出时串行等待。
pub fn stop_instances(
    nginx: Option<&crate::nginx::runtime::NginxInstance>,
    php: &[fastcgi::FastCgiInstance],
) -> (usize, Vec<String>) {
    std::thread::scope(|scope| {
        let nginx_job =
            nginx.map(|instance| scope.spawn(move || nginx_runtime::stop(instance).map(|_| ())));

        let mut stopped = 0usize;
        let mut errors = Vec::new();
        for instance in php {
            match fastcgi::stop(instance) {
                Ok(_) => stopped += 1,
                Err(error) => errors.push(format!("停止 {} 失败：{error}", instance.version_id)),
            }
        }

        if let Some(job) = nginx_job {
            match job.join() {
                Ok(Ok(())) => stopped += 1,
                Ok(Err(error)) => errors.push(format!("停止 Nginx 失败：{error}")),
                Err(_) => errors.push("停止 Nginx 的线程异常退出".to_string()),
            }
        }

        (stopped, errors)
    })
}

/// 设置项切换。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingToggle {
    MinimizeToTray,
    StopOnExit,
    AutoBackup,
}

/// 切换设置并立即保存 app.json（保存前自动备份原文件）。
pub fn toggle_setting(state: &mut AppState, toggle: SettingToggle) -> Result<String, String> {
    let mut config = state.config.clone();
    let message = match toggle {
        SettingToggle::MinimizeToTray => {
            config.minimize_to_tray = !config.minimize_to_tray;
            format!(
                "关闭窗口时隐藏到托盘：{}",
                if config.minimize_to_tray {
                    "开启"
                } else {
                    "关闭"
                }
            )
        }
        SettingToggle::StopOnExit => {
            config.stop_services_on_exit = !config.stop_services_on_exit;
            format!(
                "退出 RT 时停止服务：{}",
                if config.stop_services_on_exit {
                    "开启"
                } else {
                    "关闭"
                }
            )
        }
        SettingToggle::AutoBackup => {
            config.auto_backup = !config.auto_backup;
            format!(
                "修改前自动备份：{}",
                if config.auto_backup {
                    "开启"
                } else {
                    "关闭"
                }
            )
        }
    };

    let path = state.paths.app_config_file();
    backup::backup_file(&path, &state.paths.backup_dir(), "app")
        .map_err(|error| format!("备份 app.json 失败：{error}"))?;
    core_config::save_atomic(&path, &config)
        .map_err(|error| format!("保存 app.json 失败：{error}"))?;
    state.config = config;
    state.set_status(message.clone());
    logs::info(message.clone());
    Ok(message)
}

/// 收集配置备份需要包含的文件（规格 14.1）。
pub fn backup_sources(state: &AppState) -> Vec<BackupSource> {
    let mut sources = vec![
        BackupSource {
            label: "app.json".to_string(),
            path: state.paths.app_config_file(),
        },
        BackupSource {
            label: "sites.json".to_string(),
            path: state.paths.sites_file(),
        },
        BackupSource {
            label: "php_versions.json".to_string(),
            path: state.paths.php_versions_file(),
        },
        BackupSource {
            label: "nginx_versions.json".to_string(),
            path: state.paths.nginx_versions_file(),
        },
    ];

    for version in &state.php_versions {
        sources.push(BackupSource {
            label: format!("php.ini（{}）", version.name),
            path: PathBuf::from(&version.php_ini),
        });
    }

    for version in &state.nginx_versions {
        sources.push(BackupSource {
            label: format!("nginx.conf（{}）", version.name),
            path: PathBuf::from(&version.config_file),
        });
        let sites_dir = Path::new(&version.root)
            .join("conf")
            .join("rt")
            .join("sites");
        if let Ok(entries) = std::fs::read_dir(&sites_dir) {
            for entry in entries.filter_map(|entry| entry.ok()) {
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                let name = path
                    .file_name()
                    .and_then(|value| value.to_str())
                    .unwrap_or("site.conf")
                    .to_string();
                sources.push(BackupSource {
                    label: format!("站点配置 {name}"),
                    path,
                });
            }
        }
    }

    sources
}

/// 重新读取备份列表。
pub fn refresh_backups(state: &mut AppState) {
    state.settings.backups = backup_center::list(&state.paths.backup_dir());
    if state.settings.selected >= state.settings.backups.len() {
        state.settings.selected = 0;
    }
}

/// 创建手动备份。
pub fn create_backup(state: &mut AppState) -> Result<String, String> {
    let sources = backup_sources(state);
    let directory = backup_center::create_manual(&sources, &state.paths.backup_dir())?;
    refresh_backups(state);
    state.settings.selected = 0;
    let message = format!("已创建手动备份：{}", directory.display());
    state.set_status(message.clone());
    Ok(message)
}

/// 恢复选中的手动备份（调用方需先二次确认）。
pub fn restore_backup(state: &mut AppState, index: usize) -> Result<String, String> {
    let entry = state
        .settings
        .backups
        .get(index)
        .cloned()
        .ok_or_else(|| "请先选择备份".to_string())?;
    if !entry.path.is_dir() {
        return Err("只能恢复手动备份，自动备份用于单文件回滚".to_string());
    }
    let restored = backup_center::restore(&entry.path, &state.paths.backup_dir())?;
    refresh_backups(state);
    let message = format!("已恢复 {} 个文件，建议重启 RT 以重新加载配置", restored);
    state.set_status(message.clone());
    Ok(message)
}

/// 删除选中的备份。
pub fn delete_backup(state: &mut AppState, index: usize) -> Result<String, String> {
    let entry = state
        .settings
        .backups
        .get(index)
        .cloned()
        .ok_or_else(|| "请先选择备份".to_string())?;
    backup_center::delete(&entry)?;
    refresh_backups(state);
    let message = format!("已删除备份：{}", entry.name);
    state.set_status(message.clone());
    Ok(message)
}

/// 选中的备份项。
pub fn selected_backup(state: &AppState) -> Option<&BackupEntry> {
    state.settings.backups.get(state.settings.selected)
}

/// 从当前状态构造环境诊断输入快照。
pub fn diagnostics_input(state: &AppState) -> DiagnosticsInput {
    DiagnosticsInput {
        php: state.php_versions.clone(),
        fastcgi: state.fastcgi.clone(),
        nginx_versions: state.nginx_versions.clone(),
        nginx: state.nginx.clone(),
        sites: state.sites.clone(),
    }
}

/// 从 php.ini 的 error_log 读取该版本错误日志路径；未配置时返回 None。
fn php_error_log_path(version: &PhpVersion) -> Option<PathBuf> {
    let document = ini::load(Path::new(&version.php_ini)).ok()?;
    let value = document.value("error_log")?.trim().to_string();
    if value.is_empty() || value.eq_ignore_ascii_case("none") {
        return None;
    }
    let path = PathBuf::from(&value);
    if path.is_absolute() {
        Some(path)
    } else {
        Some(Path::new(&version.root).join(path))
    }
}
