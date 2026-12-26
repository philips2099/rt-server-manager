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

    state::init_global(app_state)?;
    ui::window::run()
}

pub fn report_fatal_error(error: &AppError) {
    logs::error(format!("启动失败：{error}"));
    platform::show_error_box("RT Server Manager 启动失败", &error.to_string());
}
