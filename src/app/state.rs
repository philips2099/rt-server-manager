//! 全局应用状态。UI 线程与后台任务共享同一份状态，加锁粒度只覆盖单次读写。

use std::sync::{Mutex, OnceLock};

use crate::backup::BackupEntry;
use crate::core::config::{AppConfig, ConfigLoadOutcome};
use crate::core::error::{AppError, AppResult};
use crate::core::paths::AppPaths;
use crate::diagnostics::Report;
use crate::logs::center::{LevelFilter, LogSource, LogTail};
use crate::nginx::model::NginxVersion;
use crate::nginx::runtime::NginxInstance;
use crate::php::fastcgi::FastCgiInstance;
use crate::php::model::PhpVersion;
use crate::platform::system_stats::{self, MonitorSample};
use crate::sites::model::Site;
use crate::ui::UiRuntime;
use crate::ui::navigation::NavPage;

pub struct AppState {
    pub paths: AppPaths,
    pub config: AppConfig,
    pub config_outcome: ConfigLoadOutcome,
    pub page: NavPage,
    pub ui: UiRuntime,
    pub php_versions: Vec<PhpVersion>,
    /// php_versions.json 读取失败时的原因，界面需要如实提示。
    pub php_load_error: Option<String>,
    pub selected_php: Option<String>,
    pub fastcgi: Vec<FastCgiInstance>,
    pub nginx_versions: Vec<NginxVersion>,
    /// nginx_versions.json 读取失败时的原因。
    pub nginx_load_error: Option<String>,
    pub selected_nginx: Option<String>,
    /// RT 单实例规则：同一时间最多一个由 RT 管理的 Nginx。
    pub nginx: Option<NginxInstance>,
    pub sites: Vec<Site>,
    /// sites.json 读取失败时的原因。
    pub sites_load_error: Option<String>,
    pub selected_site: Option<String>,
    /// 日志中心状态：来源列表、增量读取与显示过滤。
    pub logs: LogViewState,
    /// 环境诊断结果。
    pub diagnosis: DiagnosisState,
    /// 设置页的备份列表状态。
    pub settings: SettingsState,
    /// 控制中心波形图的历史采样。
    pub monitor: MonitorState,
    /// 页面内最近一次操作结果。
    pub status_message: String,
    /// 是否有后台任务正在执行（启动 / 停止服务、配置测试等）。
    pub busy: bool,
}

impl AppState {
    pub fn new(paths: AppPaths, config: AppConfig, config_outcome: ConfigLoadOutcome) -> Self {
        Self {
            paths,
            config,
            config_outcome,
            page: NavPage::Dashboard,
            ui: UiRuntime::new(96),
            php_versions: Vec::new(),
            php_load_error: None,
            selected_php: None,
            fastcgi: Vec::new(),
            nginx_versions: Vec::new(),
            nginx_load_error: None,
            selected_nginx: None,
            nginx: None,
            sites: Vec::new(),
            sites_load_error: None,
            selected_site: None,
            logs: LogViewState::new(),
            diagnosis: DiagnosisState::default(),
            settings: SettingsState::default(),
            monitor: MonitorState::new(),
            status_message: String::new(),
            busy: false,
        }
    }

    pub fn php_by_id(&self, id: &str) -> Option<&PhpVersion> {
        self.php_versions.iter().find(|version| version.id == id)
    }

    pub fn selected_php(&self) -> Option<&PhpVersion> {
        self.selected_php
            .as_deref()
            .and_then(|id| self.php_by_id(id))
    }

    pub fn running_instance(&self, version_id: &str) -> Option<&FastCgiInstance> {
        self.fastcgi
            .iter()
            .find(|instance| instance.version_id == version_id)
    }

    pub fn nginx_by_id(&self, id: &str) -> Option<&NginxVersion> {
        self.nginx_versions.iter().find(|version| version.id == id)
    }

    pub fn selected_nginx(&self) -> Option<&NginxVersion> {
        self.selected_nginx
            .as_deref()
            .and_then(|id| self.nginx_by_id(id))
    }

    /// 指定版本是否是当前正在运行的 Nginx 版本。
    pub fn nginx_running(&self, version_id: &str) -> bool {
        self.nginx
            .as_ref()
            .map(|instance| instance.version_id == version_id)
            .unwrap_or(false)
    }

    pub fn site_by_id(&self, id: &str) -> Option<&Site> {
        self.sites.iter().find(|site| site.id == id)
    }

    pub fn selected_site(&self) -> Option<&Site> {
        self.selected_site
            .as_deref()
            .and_then(|id| self.site_by_id(id))
    }

    /// 当前运行的 Nginx 是否正在提供该站点（用于展示真实状态）。
    /// 端口属于站点，Nginx 版本不再持有端口，因此只判断 Nginx 是否在运行。
    pub fn site_serving(&self, site: &Site) -> bool {
        site.enabled && self.nginx.is_some()
    }

    /// 底部状态栏左侧文本，只反映真实已运行的服务。
    pub fn service_status_text(&self) -> String {
        let php = self.fastcgi.len();
        if let Some(instance) = self.nginx.as_ref()
            && !instance.ready
        {
            return if php == 0 {
                "服务状态：Nginx 启动中".to_string()
            } else {
                format!("服务状态：Nginx 启动中 · PHP {php} 个实例")
            };
        }
        let nginx = self.nginx.is_some();

        match (nginx, php) {
            (false, 0) => "服务状态：未启动".to_string(),
            (true, 0) => "服务状态：运行中 · Nginx".to_string(),
            (false, count) => format!("服务状态：运行中 · PHP {count} 个实例"),
            (true, count) => format!("服务状态：运行中 · Nginx + PHP {count} 个实例"),
        }
    }

    pub fn set_status(&mut self, message: impl Into<String>) {
        self.status_message = message.into();
    }
}

/// 日志中心的界面状态。读取偏移量保存在 `tail` 中，切换来源时重建。
pub struct LogViewState {
    pub sources: Vec<LogSource>,
    pub selected: Option<String>,
    pub tail: Option<LogTail>,
    pub paused: bool,
    pub keyword: String,
    pub level: LevelFilter,
    /// 0 表示跟随最新行，大于 0 表示向上偏移的行数。
    pub scroll: usize,
    /// 来源列表的滚动行偏移。
    pub source_scroll: usize,
}

impl LogViewState {
    pub fn new() -> Self {
        Self {
            sources: Vec::new(),
            selected: None,
            tail: None,
            paused: false,
            keyword: String::new(),
            level: LevelFilter::All,
            scroll: 0,
            source_scroll: 0,
        }
    }

    pub fn selected_source(&self) -> Option<&LogSource> {
        self.selected
            .as_deref()
            .and_then(|id| self.sources.iter().find(|source| source.id == id))
    }
}

impl Default for LogViewState {
    fn default() -> Self {
        Self::new()
    }
}

/// 环境诊断的界面状态。
#[derive(Debug, Clone, Default)]
pub struct DiagnosisState {
    pub report: Option<Report>,
    pub running: bool,
    pub selected: usize,
    pub scroll: usize,
}

/// 设置页的备份列表状态。
#[derive(Debug, Clone, Default)]
pub struct SettingsState {
    pub backups: Vec<BackupEntry>,
    pub selected: usize,
    pub scroll: usize,
}

/// 控制中心波形图状态：定时采样 CPU / 内存 / 网络并保留最近约 3 分钟。
pub struct MonitorState {
    sampler: system_stats::StatsSampler,
    pub samples: Vec<MonitorSample>,
}

impl MonitorState {
    pub fn new() -> Self {
        Self {
            sampler: system_stats::StatsSampler::new(),
            samples: Vec::new(),
        }
    }

    /// 采样一次并追加到历史，超过上限时丢弃最旧的点。
    pub fn sample(&mut self) {
        let sample = self.sampler.sample();
        self.samples.push(sample);
        if self.samples.len() > system_stats::HISTORY {
            self.samples
                .drain(..self.samples.len() - system_stats::HISTORY);
        }
    }
}

impl Default for MonitorState {
    fn default() -> Self {
        Self::new()
    }
}

static STATE: OnceLock<Mutex<AppState>> = OnceLock::new();

pub fn init_global(state: AppState) -> AppResult<()> {
    STATE
        .set(Mutex::new(state))
        .map_err(|_| AppError::config("应用状态已经初始化"))
}

pub fn with_state<R>(f: impl FnOnce(&mut AppState) -> R) -> Option<R> {
    let mutex = STATE.get()?;
    let mut guard = mutex.lock().ok()?;
    Some(f(&mut guard))
}
