//! 后台任务：耗时操作（目录检测、服务启停、配置测试）在工作线程执行，结果回传 UI 线程。

use std::path::PathBuf;
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

use crate::app::orchestrator::{self as env_orchestrator, EnvActions, EnvOutcome, EnvPlan, Step};
use crate::diagnostics::{self, DiagnosticsInput, Report, Scope};

use crate::nginx::detector::{self as nginx_detector, NginxDetection};
use crate::nginx::model::NginxVersion;
use crate::nginx::runtime::{
    self as nginx_runtime, NginxInstance, StopOutcome as NginxStopOutcome,
};
use crate::php::detector::{self, PhpDetection};
use crate::php::fastcgi::{self, FastCgiInstance, StopOutcome};
use crate::php::model::PhpVersion;
use crate::sites::config::SitesFile;
use crate::sites::model::Site;
use crate::sites::{apply as site_apply, config as sites_config};

/// 站点启用 / 停用的后台任务参数。
pub struct SiteJob {
    pub kind: SiteJobKind,
    pub sites: Vec<Site>,
    pub site_id: String,
    /// 运行中的 Nginx 实例；为空表示离线操作（只改配置，不 test / reload）。
    pub nginx: Option<NginxInstance>,
    /// 离线操作时用于定位 `conf/vhosts` 的 Nginx 版本。
    pub nginx_version: Option<NginxVersion>,
    /// 绑定的 PHP 版本与（在线时）运行中的 FastCGI 实例。
    pub php: Option<(PhpVersion, Option<FastCgiInstance>)>,
    pub sites_file: PathBuf,
    pub backup_dir: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SiteJobKind {
    Enable,
    Disable,
}

impl SiteJobKind {
    pub fn title(self) -> &'static str {
        match self {
            SiteJobKind::Enable => "启用网站",
            SiteJobKind::Disable => "停用网站",
        }
    }
}

/// 后台任务完成后通知 UI 线程的自定义消息。
pub const WM_APP_TASK_DONE: u32 = WM_APP + 1;

pub enum TaskResult {
    Detected {
        directory: PathBuf,
        detection: PhpDetection,
    },
    Started {
        version_id: String,
        version_name: String,
        result: Result<FastCgiInstance, String>,
    },
    Stopped {
        version_id: String,
        result: Result<StopOutcome, String>,
    },
    NginxDetected {
        directory: PathBuf,
        detection: NginxDetection,
    },
    NginxTested {
        version_name: String,
        result: Result<String, String>,
    },
    NginxStarted {
        version_id: String,
        version_name: String,
        result: Result<NginxInstance, String>,
    },
    NginxStopped {
        version_id: String,
        result: Result<NginxStopOutcome, String>,
    },
    NginxReloaded {
        version_name: String,
        result: Result<String, String>,
    },
    SitesSaved {
        kind: SiteJobKind,
        result: Result<(Vec<Site>, String), String>,
    },
    Environment {
        mode: EnvMode,
        outcome: EnvOutcome,
    },
    /// 统一服务控制的单步进度：工作线程边执行边上报，界面实时刷新状态栏。
    EnvProgress {
        name: String,
        ok: bool,
    },
    /// 退出流程：后台停止服务结束，UI 线程据此关闭窗口。
    ExitReady {
        result: Result<String, String>,
    },
    Diagnosis(Report),
}

/// 统一服务控制的三种操作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnvMode {
    Start,
    Stop,
    Restart,
}

impl EnvMode {
    pub fn title(self) -> &'static str {
        match self {
            EnvMode::Start => "一键启动",
            EnvMode::Stop => "一键停止",
            EnvMode::Restart => "一键重启",
        }
    }
}

static TASK_RESULTS: Mutex<Vec<TaskResult>> = Mutex::new(Vec::new());

pub fn take_results() -> Vec<TaskResult> {
    match TASK_RESULTS.lock() {
        Ok(mut results) => std::mem::take(&mut *results),
        Err(_) => Vec::new(),
    }
}

fn post(hwnd: HWND, result: TaskResult) {
    if let Ok(mut results) = TASK_RESULTS.lock() {
        results.push(result);
    }
    unsafe {
        PostMessageW(hwnd, WM_APP_TASK_DONE, 0, 0);
    }
}

pub fn spawn_detection(hwnd: HWND, directory: PathBuf) {
    let hwnd_value = hwnd as isize;
    thread::spawn(move || {
        let detection = detector::detect(&directory);
        post(
            hwnd_value as HWND,
            TaskResult::Detected {
                directory,
                detection,
            },
        );
    });
}

pub fn spawn_start(hwnd: HWND, version: PhpVersion) {
    let hwnd_value = hwnd as isize;
    thread::spawn(move || {
        let result = fastcgi::start(&version);
        post(
            hwnd_value as HWND,
            TaskResult::Started {
                version_id: version.id.clone(),
                version_name: version.name.clone(),
                result,
            },
        );
    });
}

pub fn spawn_stop(hwnd: HWND, instance: FastCgiInstance) {
    let hwnd_value = hwnd as isize;
    thread::spawn(move || {
        let result = fastcgi::stop(&instance);
        post(
            hwnd_value as HWND,
            TaskResult::Stopped {
                version_id: instance.version_id.clone(),
                result,
            },
        );
    });
}

pub fn spawn_nginx_detection(hwnd: HWND, directory: PathBuf) {
    let hwnd_value = hwnd as isize;
    thread::spawn(move || {
        let detection = nginx_detector::detect(&directory);
        post(
            hwnd_value as HWND,
            TaskResult::NginxDetected {
                directory,
                detection,
            },
        );
    });
}

pub fn spawn_nginx_test(hwnd: HWND, version: NginxVersion) {
    let hwnd_value = hwnd as isize;
    thread::spawn(move || {
        let result = nginx_runtime::test_config(&version);
        post(
            hwnd_value as HWND,
            TaskResult::NginxTested {
                version_name: version.name.clone(),
                result,
            },
        );
    });
}

/// 启动 Nginx；`previous` 不为空时先停止该实例（版本切换 / 重启）。
pub fn spawn_nginx_start(hwnd: HWND, previous: Option<NginxInstance>, version: NginxVersion) {
    let hwnd_value = hwnd as isize;
    thread::spawn(move || {
        let result = nginx_runtime::restart(previous.as_ref(), &version);
        post(
            hwnd_value as HWND,
            TaskResult::NginxStarted {
                version_id: version.id.clone(),
                version_name: version.name.clone(),
                result,
            },
        );
    });
}

pub fn spawn_nginx_stop(hwnd: HWND, instance: NginxInstance) {
    let hwnd_value = hwnd as isize;
    thread::spawn(move || {
        let result = nginx_runtime::stop(&instance);
        post(
            hwnd_value as HWND,
            TaskResult::NginxStopped {
                version_id: instance.version_id.clone(),
                result,
            },
        );
    });
}

pub fn spawn_nginx_reload(hwnd: HWND, instance: NginxInstance) {
    let hwnd_value = hwnd as isize;
    thread::spawn(move || {
        let result =
            nginx_runtime::test_instance(&instance).and_then(|_| nginx_runtime::reload(&instance));
        post(
            hwnd_value as HWND,
            TaskResult::NginxReloaded {
                version_name: instance.version_name.clone(),
                result,
            },
        );
    });
}

/// 生产环境的进程操作实现：直接调用 PHP / Nginx 运行时与站点配置生成。
struct RealActions {
    backup_dir: PathBuf,
    /// 进度上报目标窗口。
    hwnd: HWND,
    /// 一键启动期间缓存的 Nginx 主配置（路径 + 文本），避免逐站点重复读盘。
    main_config: Option<(String, String)>,
}

impl RealActions {
    fn main_config_text(&mut self, nginx: &NginxVersion) -> Result<String, String> {
        if let Some((path, text)) = &self.main_config {
            if path == &nginx.config_file {
                return Ok(text.clone());
            }
        }
        let text = site_apply::read_main_config(std::path::Path::new(&nginx.config_file))?;
        self.main_config = Some((nginx.config_file.clone(), text.clone()));
        Ok(text)
    }
}

/// 刚结束的进程可能留下短暂的端口 / 临时目录状态，第二次尝试通常可以成功。
///
/// 只在「进程启动后立即退出」这类瞬态错误上重试一次：配置错误仍会如实失败，
/// 不会因为重试掩盖真实问题。
const RETRY_DELAY: Duration = Duration::from_millis(300);

fn start_php_with_retry(version: &PhpVersion) -> Result<FastCgiInstance, String> {
    match fastcgi::start(version) {
        Ok(instance) => Ok(instance),
        Err(error) if error.contains("立即退出") => {
            crate::logs::warn(format!(
                "PHP {} 启动后立即退出，{} ms 后重试一次：{error}",
                version.name,
                RETRY_DELAY.as_millis()
            ));
            thread::sleep(RETRY_DELAY);
            fastcgi::start(version)
        }
        Err(error) => Err(error),
    }
}

fn start_nginx_with_retry(version: &NginxVersion) -> Result<NginxInstance, String> {
    match nginx_runtime::start(version) {
        Ok(instance) => Ok(instance),
        Err(error) if error.contains("立即退出") => {
            crate::logs::warn(format!(
                "Nginx {} 启动后立即退出，{} ms 后重试一次：{error}",
                version.name,
                RETRY_DELAY.as_millis()
            ));
            thread::sleep(RETRY_DELAY);
            nginx_runtime::start(version)
        }
        Err(error) => Err(error),
    }
}

impl EnvActions for RealActions {
    fn kill_all_services(&mut self) -> Result<String, String> {
        crate::app::actions::kill_all_services()
    }

    fn start_php(&mut self, version: &PhpVersion) -> Result<FastCgiInstance, String> {
        start_php_with_retry(version)
    }

    /// 各版本 FastCGI 相互独立，并行启动以压缩整体耗时；返回顺序与入参一致。
    fn start_php_many(&mut self, versions: &[PhpVersion]) -> Vec<Result<FastCgiInstance, String>> {
        if versions.len() <= 1 {
            return versions
                .iter()
                .map(|version| start_php_with_retry(version))
                .collect();
        }

        let collected: std::sync::Mutex<Vec<(usize, Result<FastCgiInstance, String>)>> =
            std::sync::Mutex::new(Vec::with_capacity(versions.len()));
        thread::scope(|scope| {
            for (index, version) in versions.iter().enumerate() {
                let collected = &collected;
                scope.spawn(move || {
                    let result = start_php_with_retry(version);
                    let mut slots = match collected.lock() {
                        Ok(slots) => slots,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                    slots.push((index, result));
                });
            }
        });

        let mut ordered: Vec<Option<Result<FastCgiInstance, String>>> =
            (0..versions.len()).map(|_| None).collect();
        let slots = collected
            .into_inner()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for (index, result) in slots {
            if let Some(slot) = ordered.get_mut(index) {
                *slot = Some(result);
            }
        }
        ordered
            .into_iter()
            .map(|slot| slot.unwrap_or_else(|| Err("并行启动 PHP 未返回结果".to_string())))
            .collect()
    }

    fn stop_php(&mut self, instance: &FastCgiInstance) -> Result<(), String> {
        fastcgi::stop(instance).map(|_| ())
    }

    fn refresh_site(
        &mut self,
        site: &Site,
        nginx: &NginxVersion,
        php_port: Option<u16>,
    ) -> Result<Site, String> {
        let main_text = self.main_config_text(nginx)?;
        site_apply::refresh_with(site, nginx, &main_text, php_port, &self.backup_dir)
    }

    fn start_nginx(&mut self, version: &NginxVersion) -> Result<NginxInstance, String> {
        start_nginx_with_retry(version)
    }

    fn progress(&mut self, step: &Step) {
        post(
            self.hwnd,
            TaskResult::EnvProgress {
                name: step.name.clone(),
                ok: step.ok,
            },
        );
    }
}

/// 统一服务控制：在工作线程串行执行编排，结果回传 UI 线程。
pub fn spawn_env_job(hwnd: HWND, plan: EnvPlan, mode: EnvMode) {
    let hwnd_value = hwnd as isize;
    thread::spawn(move || {
        let mut actions = RealActions {
            backup_dir: plan.backup_dir.clone(),
            hwnd: hwnd_value as HWND,
            main_config: None,
        };
        let started = Instant::now();
        let outcome = match mode {
            EnvMode::Start => env_orchestrator::start_all(&plan, &mut actions),
            EnvMode::Stop => env_orchestrator::stop_all(&plan, &mut actions),
            EnvMode::Restart => env_orchestrator::restart_all(&plan, &mut actions),
        };
        // 启动 / 重启用时写入运行日志，便于判断优化效果。
        if matches!(mode, EnvMode::Start | EnvMode::Restart) {
            let label = if matches!(mode, EnvMode::Start) {
                "启动"
            } else {
                "重启"
            };
            let elapsed = started.elapsed().as_millis();
            if outcome.succeeded() {
                crate::logs::info(format!("一键{label}完成，用时 {elapsed} ms"));
            } else {
                // 把未完成的步骤名称与详情写入运行日志，便于定位是哪一步失败。
                let failed = outcome
                    .steps
                    .iter()
                    .filter(|step| !step.ok)
                    .map(|step| format!("{}（{}）", step.name, step.detail.replace('\n', " ")))
                    .collect::<Vec<_>>()
                    .join("；");
                crate::logs::warn(format!(
                    "一键{label}失败，用时 {elapsed} ms；未完成步骤：{failed}"
                ));
            }
        }
        post(
            hwnd_value as HWND,
            TaskResult::Environment { mode, outcome },
        );
    });
}

/// 退出 RT 前在工作线程结束所有 Nginx / PHP 进程，完成后通知 UI 线程关闭窗口。
pub fn spawn_exit_stop(hwnd: HWND) {
    let hwnd_value = hwnd as isize;
    thread::spawn(move || {
        let result = crate::app::actions::kill_all_services()
            .map(|summary| format!("{summary}，正在退出 RT"));
        post(hwnd_value as HWND, TaskResult::ExitReady { result });
    });
}

/// 环境诊断：在后台执行文件检查、`nginx -t` 与 HTTP 探测，结果回传 UI 线程。
pub fn spawn_diagnostics(hwnd: HWND, input: DiagnosticsInput, scope: Scope) {
    let hwnd_value = hwnd as isize;
    thread::spawn(move || {
        let report = diagnostics::run(&input, scope);
        post(hwnd_value as HWND, TaskResult::Diagnosis(report));
    });
}

/// 启用或停用站点：生成/删除配置、`nginx -t`、reload，成功后再写回 sites.json。
pub fn spawn_site_job(hwnd: HWND, job: SiteJob) {
    let hwnd_value = hwnd as isize;
    thread::spawn(move || {
        let kind = job.kind;
        let result = (|| -> Result<(Vec<Site>, String), String> {
            let site = job
                .sites
                .iter()
                .find(|site| site.id == job.site_id)
                .cloned()
                .ok_or_else(|| "网站登记不存在".to_string())?;

            let php_pair = job.php.as_ref().and_then(|(version, instance)| {
                instance.as_ref().map(|instance| (version, instance))
            });
            let php_port = job.php.as_ref().map(|(version, _)| version.fastcgi_port);

            let updated = match kind {
                SiteJobKind::Enable => match (&job.nginx, &job.nginx_version) {
                    (Some(instance), _) => {
                        if php_port.is_some() && php_pair.is_none() {
                            return Err(
                                "网站绑定的 PHP 版本尚未启动 FastCGI，无法生成在线站点配置"
                                    .to_string(),
                            );
                        }
                        site_apply::enable(&site, instance, php_pair, &job.backup_dir)?
                    }
                    (None, Some(version)) => {
                        site_apply::enable_offline(&site, version, php_port, &job.backup_dir)?
                    }
                    _ => return Err("没有可用的 Nginx 版本，无法生成站点配置".to_string()),
                },
                SiteJobKind::Disable => match (&job.nginx, &job.nginx_version) {
                    (Some(instance), _) => site_apply::disable(&site, instance, &job.backup_dir)?,
                    (None, Some(version)) => {
                        site_apply::disable_offline(&site, version, &job.backup_dir)?
                    }
                    _ => return Err("没有可用的 Nginx 版本，无法停用站点配置".to_string()),
                },
            };

            let mut sites = job.sites.clone();
            if let Some(slot) = sites.iter_mut().find(|item| item.id == updated.id) {
                *slot = updated.clone();
            }
            let file = SitesFile {
                schema_version: sites_config::SITES_SCHEMA_VERSION,
                sites: sites.clone(),
            };
            sites_config::save(&job.sites_file, &job.backup_dir, &file)
                .map_err(|error| format!("保存 sites.json 失败：{error}"))?;

            let message = match kind {
                SiteJobKind::Enable => {
                    let suffix = if job.nginx.is_none() {
                        "，Nginx 未运行，启动后生效"
                    } else {
                        ""
                    };
                    format!(
                        "已启用 {}（{}，端口 {}{suffix}）",
                        updated.name, updated.domain, updated.http_port
                    )
                }
                SiteJobKind::Disable => format!("已停用 {}", updated.name),
            };
            Ok((sites, message))
        })();

        post(hwnd_value as HWND, TaskResult::SitesSaved { kind, result });
    });
}
