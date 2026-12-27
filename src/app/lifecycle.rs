//! 程序启动与致命错误处理。

use crate::app::state::{self, AppState};
use crate::core::config::{self, ConfigLoadOutcome};
use crate::core::error::{AppError, AppResult};
use crate::core::paths::AppPaths;
use crate::nginx;
use crate::php;
use crate::sites;
use crate::{logs, platform, ui};

pub fn run() -> AppResult<()> {
    let paths = AppPaths::detect()?;
    paths.ensure_dirs()?;

    logs::init(&paths.rt_log_dir())?;
    logs::info("RT Server Manager 启动");
    logs::info(format!("程序目录：{}", paths.base_dir().display()));
    logs::info(format!(
        "日志文件：{}",
        logs::log_file_path(paths.base_dir()).display()
    ));

    let (config, outcome) = config::load_or_create(&paths.app_config_file())?;
    match &outcome {
        ConfigLoadOutcome::Loaded => logs::info("已加载配置文件 config/app.json"),
        ConfigLoadOutcome::CreatedDefault => logs::info("未找到 config/app.json，已创建默认配置"),
        ConfigLoadOutcome::Damaged { reason } => logs::warn(format!(
            "配置文件不可用（{reason}），本次运行使用内存默认值，原文件保持不变"
        )),
    }

    let mut app_state = AppState::new(paths, config, outcome);
    match php::config::load(&app_state.paths.php_versions_file()) {
        Ok(file) => {
            logs::info(format!("已加载 PHP 版本登记：{} 个", file.versions.len()));
            app_state.php_versions = file.versions;
        }
        Err(error) => {
            logs::error(format!("读取 php_versions.json 失败：{error}"));
            app_state.php_load_error = Some(error.to_string());
        }
    }

    // 列表顺序：默认版本置顶，其余按版本号从新到旧。
    crate::php::model::sort_versions(
        &mut app_state.php_versions,
        app_state.config.default_php_version_id.as_deref(),
    );

    app_state.selected_php = app_state
        .config
        .default_php_version_id
        .clone()
        .filter(|id| {
            app_state
                .php_versions
                .iter()
                .any(|version| &version.id == id)
        })
        .or_else(|| {
            app_state
                .php_versions
                .first()
                .map(|version| version.id.clone())
        });
    match nginx::config::load(&app_state.paths.nginx_versions_file()) {
        Ok(file) => {
            logs::info(format!("已加载 Nginx 版本登记：{} 个", file.versions.len()));
            app_state.nginx_versions = file.versions;
        }
        Err(error) => {
            logs::error(format!("读取 nginx_versions.json 失败：{error}"));
            app_state.nginx_load_error = Some(error.to_string());
        }
    }

    crate::nginx::model::sort_versions(
        &mut app_state.nginx_versions,
        app_state.config.default_nginx_version_id.as_deref(),
    );

    app_state.selected_nginx = app_state
        .config
        .default_nginx_version_id
        .clone()
        .filter(|id| {
            app_state
                .nginx_versions
                .iter()
                .any(|version| &version.id == id)
        })
        .or_else(|| {
            app_state
                .nginx_versions
                .first()
                .map(|version| version.id.clone())
        });

    match sites::config::load(&app_state.paths.sites_file()) {
        Ok(file) => {
            logs::info(format!("已加载网站登记：{} 个", file.sites.len()));
            app_state.sites = file.sites;
        }
        Err(error) => {
            logs::error(format!("读取 sites.json 失败：{error}"));
            app_state.sites_load_error = Some(error.to_string());
        }
    }

    app_state.selected_site = app_state.sites.first().map(|site| site.id.clone());

    startup_preflight(&mut app_state);

    state::init_global(app_state)?;
    ui::window::run()
}

/// 应用启动时执行一次启动前检查：默认 Nginx 版本、目录布局、未登记站点配置、停用站点残留。
///
/// 这些工作原先在一键启动时重复执行，前移到启动阶段后一键启动只需启动进程。
/// 结果全部写入运行日志；失败只记录告警，不阻断 RT 启动。
fn startup_preflight(app_state: &mut AppState) {
    let Some(nginx) = app_state
        .config
        .default_nginx_version_id
        .as_deref()
        .and_then(|id| {
            app_state
                .nginx_versions
                .iter()
                .find(|version| version.id == id)
        })
        .or_else(|| app_state.nginx_versions.first())
        .cloned()
    else {
        logs::warn("启动检查：没有可用的 Nginx 版本登记，跳过目录与站点配置检查");
        return;
    };

    logs::info(format!(
        "启动检查：使用 Nginx {}（{}）",
        nginx.name, nginx.root
    ));

    match sites::apply::ensure_layout(&nginx, &app_state.paths.backup_dir(), true) {
        Ok(status) => logs::info(format!("启动检查：Nginx 目录布局 {}", status.summary())),
        Err(error) => {
            logs::warn(format!("启动检查：Nginx 目录布局异常：{error}"));
            return;
        }
    }

    match sites::apply::prune_orphans(&nginx.root, &app_state.sites) {
        Ok(0) => logs::info("启动检查：没有未登记的站点配置"),
        Ok(count) => logs::info(format!("启动检查：已清理 {count} 个未登记的站点配置")),
        Err(error) => logs::warn(format!("启动检查：清理未登记站点配置失败：{error}")),
    }

    let mut deactivated = 0usize;
    for site in app_state.sites.clone().iter().filter(|site| !site.enabled) {
        match sites::apply::deactivate(site, &nginx) {
            Ok(updated) => {
                deactivated += 1;
                if let Some(entry) = app_state
                    .sites
                    .iter_mut()
                    .find(|entry| entry.id == updated.id)
                {
                    *entry = updated;
                }
            }
            Err(error) => logs::warn(format!(
                "启动检查：停用站点 {} 的配置处理失败：{error}",
                site.name
            )),
        }
    }
    if deactivated > 0 {
        logs::info(format!(
            "启动检查：已确保 {deactivated} 个停用站点不参与加载"
        ));
    }
}

pub fn report_fatal_error(error: &AppError) {
    logs::error(format!("启动失败：{error}"));
    platform::show_error_box("RT Server Manager 启动失败", &error.to_string());
}
