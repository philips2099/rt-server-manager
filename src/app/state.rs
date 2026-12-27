//! 全局应用状态。UI 线程与后台任务共享同一份状态，加锁粒度只覆盖单次读写。

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use crate::app::tasks::EnvMode;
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
    /// 软件管理页状态：分类、本地安装检测与下载进度。
    pub soft: SoftState,
    /// 控制中心波形图的历史采样。
    pub monitor: MonitorState,
    /// 页面内最近一次操作结果。
    pub status_message: String,
    /// 页面右下角的轻提示：普通成功结果不再弹模态框。
    pub toast: Option<Toast>,
    /// 一键启动 / 停止 / 重启的实时进度，执行结束后清空。
    pub env: Option<EnvProgress>,
    /// 是否有后台任务正在执行（启动 / 停止服务、配置测试等）。
    pub busy: bool,
    /// 主窗口是否置顶（仅运行期状态，不写入配置）。
    pub topmost: bool,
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
            soft: SoftState::new(),
            monitor: MonitorState::new(),
            status_message: String::new(),
            toast: None,
            env: None,
            busy: false,
            topmost: false,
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

    /// 显示页面内轻提示（默认按成功样式），不阻塞界面。
    pub fn toast(&mut self, message: impl Into<String>) {
        self.show_toast(message, ToastKind::Success);
    }

    pub fn show_toast(&mut self, message: impl Into<String>, kind: ToastKind) {
        let message = message.into();
        let text = message.trim().to_string();
        if text.is_empty() {
            return;
        }
        self.toast = Some(Toast {
            message: text,
            kind,
            shown: Instant::now(),
            expires: Instant::now() + TOAST_DURATION,
        });
    }

    /// 清理已过期的提示，返回是否仍需要绘制。
    pub fn toast_active(&mut self) -> bool {
        match self.toast.as_ref() {
            Some(toast) if toast.expires > Instant::now() => true,
            Some(_) => {
                self.toast = None;
                false
            }
            None => false,
        }
    }

    /// 一键操作开始时记录进度起点。
    pub fn begin_env(&mut self, mode: EnvMode) {
        self.env = Some(EnvProgress {
            mode,
            started: Instant::now(),
            stage: 0,
            failed: false,
            last_step: String::new(),
        });
    }

    /// 进入下一阶段；阶段序号只增不减，避免并行步骤上报乱序。
    pub fn advance_env(&mut self, stage: usize) {
        if let Some(progress) = self.env.as_mut() {
            progress.stage = progress.stage.max(stage);
        }
    }

    /// 记录一个已完成的具体步骤，供进度卡片显示当前动作。
    pub fn record_env_step(&mut self, name: impl Into<String>, ok: bool) {
        if let Some(progress) = self.env.as_mut() {
            progress.last_step = name.into();
            if !ok {
                progress.failed = true;
            }
        }
    }

    pub fn finish_env(&mut self) {
        self.env = None;
    }
}

/// 页面内轻提示的显示时长。
pub const TOAST_DURATION: Duration = Duration::from_millis(2_800);
/// 轻提示最后一段时间的淡出时长。
pub const TOAST_FADE: Duration = Duration::from_millis(420);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Success,
    Error,
}

/// 一条页面内提示：到期后由界面定时器清除。
#[derive(Debug, Clone)]
pub struct Toast {
    pub message: String,
    pub kind: ToastKind,
    pub shown: Instant,
    pub expires: Instant,
}

/// 一次一键操作的实时进度：阶段序号与最近完成的步骤。
#[derive(Debug, Clone)]
pub struct EnvProgress {
    pub mode: EnvMode,
    pub started: Instant,
    /// 当前阶段序号（与界面阶段列表一致）。
    pub stage: usize,
    /// 是否已有步骤失败。
    pub failed: bool,
    /// 最近完成的步骤名称。
    pub last_step: String,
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

/// 软件管理页状态：当前分类、本地安装检测与下载进度。
pub struct SoftState {
    /// 当前选中的分类下标（与内置软件目录一致）。
    pub category: usize,
    /// `分类目录/名称` → 本地安装目录。
    pub installed: HashMap<String, PathBuf>,
    /// `分类目录/名称` → 下载进度。
    pub progress: HashMap<String, crate::soft::SoftProgress>,
    /// 正在下载或卸载的条目，按钮显示为进行中且不可再次点击。
    pub active: HashSet<String>,
}

impl SoftState {
    pub fn new() -> Self {
        Self {
            category: 0,
            installed: HashMap::new(),
            progress: HashMap::new(),
            active: HashSet::new(),
        }
    }

    pub fn is_active(&self, key: &str) -> bool {
        self.active.contains(key)
    }

    /// 开始下载 / 卸载，进度从 0 开始。
    pub fn begin(&mut self, key: &str) {
        self.active.insert(key.to_string());
        self.progress
            .insert(key.to_string(), crate::soft::SoftProgress::default());
    }

    pub fn update(&mut self, key: &str, received: u64, total: u64) {
        if !self.active.contains(key) {
            return;
        }
        self.progress.insert(
            key.to_string(),
            crate::soft::SoftProgress { received, total },
        );
    }

    /// 任务结束（成功或失败）后清空该条目的进行中状态。
    pub fn finish(&mut self, key: &str) {
        self.active.remove(key);
        self.progress.remove(key);
    }
}

impl Default for SoftState {
    fn default() -> Self {
        Self::new()
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::config::AppConfig;

    fn app() -> AppState {
        AppState::new(
            AppPaths::from_base_dir(std::path::PathBuf::from("D:/rt-test")),
            AppConfig::default(),
            ConfigLoadOutcome::Loaded,
        )
    }

    #[test]
    fn toast_is_cleared_after_expiry() {
        let mut state = app();
        state.toast("已保存");
        assert!(state.toast_active());
        assert_eq!(
            state.toast.as_ref().map(|toast| toast.message.as_str()),
            Some("已保存")
        );

        if let Some(toast) = state.toast.as_mut() {
            toast.expires = Instant::now() - Duration::from_millis(1);
        }
        assert!(!state.toast_active());
        assert!(state.toast.is_none());
    }

    #[test]
    fn empty_toast_message_is_ignored() {
        let mut state = app();
        state.toast("   ");
        assert!(state.toast.is_none());
    }

    #[test]
    fn env_progress_tracks_stage_and_failure() {
        let mut state = app();
        assert!(state.env.is_none());

        state.begin_env(EnvMode::Start);
        state.advance_env(2);
        // 阶段序号只增不减，乱序上报不会回退。
        state.advance_env(1);
        let progress = state.env.as_ref().expect("进度应存在");
        assert_eq!(progress.stage, 2);
        assert!(!progress.failed);

        state.record_env_step("启动 Nginx", false);
        let progress = state.env.as_ref().expect("进度应存在");
        assert!(progress.failed);
        assert_eq!(progress.last_step, "启动 Nginx");

        state.finish_env();
        assert!(state.env.is_none());
    }
}
