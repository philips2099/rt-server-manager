//! 一键启动 / 停止 / 重启的编排。
//!
//! 启动：检查版本 → 结束所有 Nginx / PHP 进程 → 启动 PHP → 刷新站点配置 → 启动 Nginx。
//! 停止：结束所有 Nginx / PHP 进程。
//!
//! 编排逻辑与具体进程操作分离（通过 `EnvActions` 注入），便于单元测试
//! 执行顺序、失败中止与清理行为。

use std::path::PathBuf;

use crate::nginx::model::NginxVersion;
use crate::nginx::runtime::NginxInstance;
use crate::php::fastcgi::FastCgiInstance;
use crate::php::model::PhpVersion;
use crate::sites::model::Site;

/// 单个步骤的执行结果，用于界面展示失败步骤。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub name: String,
    pub ok: bool,
    pub detail: String,
}

impl Step {
    fn ok(name: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ok: true,
            detail: detail.into(),
        }
    }

    fn failed(name: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ok: false,
            detail: detail.into(),
        }
    }
}

/// 编排所需的配置与当前运行状态快照。
#[derive(Debug, Clone)]
pub struct EnvPlan {
    /// 需要保证运行中的 PHP 版本（默认版本 + 启用网站绑定的版本）。
    pub php_versions: Vec<PhpVersion>,
    pub running_php: Vec<FastCgiInstance>,
    pub nginx_version: Option<NginxVersion>,
    pub running_nginx: Option<NginxInstance>,
    pub sites: Vec<Site>,
    pub backup_dir: PathBuf,
}

/// 编排结果：步骤报告 + 真实的运行状态 + 刷新后的站点登记。
#[derive(Debug, Clone)]
pub struct EnvOutcome {
    pub steps: Vec<Step>,
    pub fastcgi: Vec<FastCgiInstance>,
    pub nginx: Option<NginxInstance>,
    /// 启动流程中刷新过配置的站点（端口 / 配置路径可能已更新）。
    pub sites: Vec<Site>,
}

impl EnvOutcome {
    pub fn succeeded(&self) -> bool {
        self.steps.iter().all(|step| step.ok)
    }

    /// 用于日志与错误对话框的逐步骤文本。
    pub fn summary_text(&self) -> String {
        self.steps
            .iter()
            .map(|step| {
                format!(
                    "{} {}：{}",
                    if step.ok { "[成功]" } else { "[失败]" },
                    step.name,
                    step.detail
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// 编排阶段：界面用它显示「准备 → PHP → 网站配置 → Nginx」的实时进度。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Prepare,
    Php,
    Sites,
    Nginx,
}

/// 具体进程操作，生产实现调用 PHP / Nginx 运行时，测试实现记录调用顺序。
pub trait EnvActions {
    /// 结束系统中所有 Nginx / PHP 进程，返回可写入日志的摘要。
    ///
    /// 启动与停止都以它开头：启动前清空残留实例避免端口占用，
    /// 停止时直接结束全部 Nginx / PHP 进程。
    fn kill_all_services(&mut self) -> Result<String, String>;

    fn start_php(&mut self, version: &PhpVersion) -> Result<FastCgiInstance, String>;

    /// 批量启动 PHP FastCGI，结果顺序与入参一致。
    ///
    /// 默认实现串行调用 [`Self::start_php`]，便于测试；生产实现覆盖为并行启动。
    fn start_php_many(&mut self, versions: &[PhpVersion]) -> Vec<Result<FastCgiInstance, String>> {
        versions
            .iter()
            .map(|version| self.start_php(version))
            .collect()
    }

    fn stop_php(&mut self, instance: &FastCgiInstance) -> Result<(), String>;

    fn refresh_site(
        &mut self,
        site: &Site,
        nginx: &NginxVersion,
        php_port: Option<u16>,
    ) -> Result<Site, String>;

    fn start_nginx(&mut self, version: &NginxVersion) -> Result<NginxInstance, String>;

    /// 每个步骤完成时回调，用于向界面实时推送进度；默认不做任何事。
    fn progress(&mut self, _step: &Step) {}

    /// 进入新阶段时回调，界面据此高亮当前阶段。
    fn stage(&mut self, _stage: Stage) {}
}

/// 记录一个步骤并实时上报进度。
fn push_step(steps: &mut Vec<Step>, actions: &mut dyn EnvActions, step: Step) {
    actions.progress(&step);
    steps.push(step);
}

/// 一键启动：结束残留进程 → PHP（并行）→ 站点配置刷新 → Nginx。
///
/// 任一步失败都会回滚本次启动的 PHP 进程，保证不留下半启动状态。
pub fn start_all(plan: &EnvPlan, actions: &mut dyn EnvActions) -> EnvOutcome {
    let mut steps = Vec::new();
    let mut sites = plan.sites.clone();

    actions.stage(Stage::Prepare);
    let Some(nginx_version) = plan.nginx_version.clone() else {
        push_step(
            &mut steps,
            actions,
            Step::failed(
                "检查 Nginx 版本",
                "没有可用的 Nginx 版本登记，请先在 Nginx 管理页添加并设置默认版本",
            ),
        );
        return EnvOutcome {
            steps,
            fastcgi: plan.running_php.clone(),
            nginx: plan.running_nginx.clone(),
            sites,
        };
    };
    push_step(
        &mut steps,
        actions,
        Step::ok(
            format!("检查 Nginx 版本：{}", nginx_version.name),
            nginx_version.root.clone(),
        ),
    );

    // 启动前先结束所有 Nginx / PHP 进程，避免旧实例与端口占用干扰启动。
    match actions.kill_all_services() {
        Ok(detail) => push_step(
            &mut steps,
            actions,
            Step::ok("结束所有 Nginx / PHP 进程", detail),
        ),
        Err(error) => {
            push_step(
                &mut steps,
                actions,
                Step::failed("结束所有 Nginx / PHP 进程", error),
            );
            return EnvOutcome {
                steps,
                fastcgi: plan.running_php.clone(),
                nginx: plan.running_nginx.clone(),
                sites,
            };
        }
    }

    // 各版本 FastCGI 互不依赖：并行启动，总耗时从「各版本之和」降为「最慢的一个」。
    actions.stage(Stage::Php);
    let results = actions.start_php_many(&plan.php_versions);
    let mut fastcgi: Vec<FastCgiInstance> = Vec::new();
    let mut started: Vec<FastCgiInstance> = Vec::new();
    let mut failure: Option<(String, String)> = None;
    for (version, result) in plan.php_versions.iter().zip(results) {
        match result {
            Ok(instance) => {
                push_step(
                    &mut steps,
                    actions,
                    Step::ok(
                        format!("启动 PHP {}", version.name),
                        format!("PID {}，端口 {}", instance.identity.pid, instance.port),
                    ),
                );
                started.push(instance);
            }
            Err(error) => {
                if failure.is_none() {
                    failure = Some((version.name.clone(), error));
                }
            }
        }
    }
    if let Some((name, error)) = failure {
        push_step(
            &mut steps,
            actions,
            Step::failed(format!("启动 PHP {name}"), error),
        );
        cleanup(&mut started, actions, &mut steps);
        return EnvOutcome {
            steps,
            fastcgi: started,
            nginx: None,
            sites,
        };
    }
    fastcgi.extend(started);

    actions.stage(Stage::Sites);
    for site in plan.sites.iter().filter(|site| site.enabled) {
        let php_port = site.php_version_id.as_deref().and_then(|id| {
            fastcgi
                .iter()
                .find(|instance| instance.version_id == id)
                .map(|instance| instance.port)
        });
        if site.php_version_id.is_some() && php_port.is_none() {
            push_step(
                &mut steps,
                actions,
                Step::failed(
                    format!("更新网站配置 {}", site.name),
                    format!(
                        "绑定的 PHP 版本 {} 未运行",
                        site.php_version_id.clone().unwrap_or_default()
                    ),
                ),
            );
            cleanup(&mut fastcgi, actions, &mut steps);
            return EnvOutcome {
                steps,
                fastcgi,
                nginx: None,
                sites,
            };
        }
        match actions.refresh_site(site, &nginx_version, php_port) {
            Ok(updated) => {
                if let Some(entry) = sites.iter_mut().find(|entry| entry.id == updated.id) {
                    *entry = updated;
                }
                push_step(
                    &mut steps,
                    actions,
                    Step::ok(
                        format!("更新网站配置 {}", site.name),
                        format!(
                            "{} → http://{}:{}/",
                            site.domain, site.domain, site.http_port
                        ),
                    ),
                );
            }
            Err(error) => {
                push_step(
                    &mut steps,
                    actions,
                    Step::failed(format!("更新网站配置 {}", site.name), error),
                );
                cleanup(&mut fastcgi, actions, &mut steps);
                return EnvOutcome {
                    steps,
                    fastcgi,
                    nginx: None,
                    sites,
                };
            }
        }
    }

    actions.stage(Stage::Nginx);
    match actions.start_nginx(&nginx_version) {
        Ok(instance) => {
            push_step(
                &mut steps,
                actions,
                Step::ok(
                    format!("启动 Nginx {}", nginx_version.name),
                    if instance.ready {
                        format!("PID {}", instance.identity.pid)
                    } else {
                        format!("PID {}，正在启动，就绪后自动确认", instance.identity.pid)
                    },
                ),
            );
            EnvOutcome {
                steps,
                fastcgi,
                nginx: Some(instance),
                sites,
            }
        }
        Err(error) => {
            push_step(
                &mut steps,
                actions,
                Step::failed(format!("启动 Nginx {}", nginx_version.name), error),
            );
            cleanup(&mut fastcgi, actions, &mut steps);
            EnvOutcome {
                steps,
                fastcgi,
                nginx: None,
                sites,
            }
        }
    }
}

/// 一键停止：直接结束所有 Nginx / PHP 进程。
pub fn stop_all(plan: &EnvPlan, actions: &mut dyn EnvActions) -> EnvOutcome {
    let mut steps = Vec::new();

    actions.stage(Stage::Prepare);
    match actions.kill_all_services() {
        Ok(detail) => push_step(
            &mut steps,
            actions,
            Step::ok("结束所有 Nginx / PHP 进程", detail),
        ),
        Err(error) => push_step(
            &mut steps,
            actions,
            Step::failed("结束所有 Nginx / PHP 进程", error),
        ),
    }

    if steps.iter().all(|step| step.ok) {
        EnvOutcome {
            steps,
            fastcgi: Vec::new(),
            nginx: None,
            sites: plan.sites.clone(),
        }
    } else {
        // 结束进程失败时无法确认服务状态，保留原状态由界面继续显示。
        EnvOutcome {
            steps,
            fastcgi: plan.running_php.clone(),
            nginx: plan.running_nginx.clone(),
            sites: plan.sites.clone(),
        }
    }
}

/// 一键重启：先停止，再按启动流程重新启动。
pub fn restart_all(plan: &EnvPlan, actions: &mut dyn EnvActions) -> EnvOutcome {
    let stopped = stop_all(plan, actions);
    let restart_plan = EnvPlan {
        php_versions: plan.php_versions.clone(),
        running_php: Vec::new(),
        nginx_version: plan.nginx_version.clone(),
        running_nginx: None,
        sites: plan.sites.clone(),
        backup_dir: plan.backup_dir.clone(),
    };
    let started = start_all(&restart_plan, actions);

    let mut steps = stopped.steps;
    steps.extend(started.steps);
    EnvOutcome {
        steps,
        fastcgi: started.fastcgi,
        nginx: started.nginx,
        sites: started.sites,
    }
}

/// 启动失败时清理本次启动的 PHP 进程，保证不留下半启动状态。
fn cleanup(
    started: &mut Vec<FastCgiInstance>,
    actions: &mut dyn EnvActions,
    steps: &mut Vec<Step>,
) {
    let mut remaining = Vec::new();
    for instance in started.iter().rev() {
        match actions.stop_php(instance) {
            Ok(()) => push_step(
                steps,
                actions,
                Step::ok(
                    format!("清理 PHP {}", instance.version_id),
                    format!("已停止 PID {}", instance.identity.pid),
                ),
            ),
            Err(error) => {
                remaining.push(instance.clone());
                push_step(
                    steps,
                    actions,
                    Step::failed(format!("清理 PHP {}", instance.version_id), error),
                );
            }
        }
    }
    remaining.reverse();
    *started = remaining;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::ProcessIdentity;

    fn php_version(id: &str, port: u16) -> PhpVersion {
        PhpVersion {
            id: id.to_string(),
            name: format!("PHP {id}"),
            version: "7.4.3".to_string(),
            root: format!("D:/php/{id}"),
            php_exe: format!("D:/php/{id}/php.exe"),
            php_cgi_exe: format!("D:/php/{id}/php-cgi.exe"),
            php_ini: format!("D:/php/{id}/php.ini"),
            architecture: "x64".to_string(),
            thread_safe: Some(false),
            fastcgi_host: "127.0.0.1".to_string(),
            fastcgi_port: port,
            enabled: true,
        }
    }

    fn php_instance(id: &str, port: u16, pid: u32) -> FastCgiInstance {
        FastCgiInstance {
            version_id: id.to_string(),
            port,
            started_at: "2026-01-01 00:00:00".to_string(),
            identity: ProcessIdentity {
                pid,
                image_path: format!("D:/php/{id}/php-cgi.exe"),
                creation_time: 0,
            },
        }
    }

    fn nginx_version() -> NginxVersion {
        NginxVersion {
            id: "nginx-116".to_string(),
            name: "Nginx 1.16.1".to_string(),
            version: "1.16.1".to_string(),
            root: "D:/nginx".to_string(),
            nginx_exe: "D:/nginx/nginx.exe".to_string(),
            config_file: "D:/nginx/conf/nginx.conf".to_string(),
            logs_dir: "D:/nginx/logs".to_string(),
            temp_dir: "D:/nginx/temp".to_string(),
            http_port: 8088,
            enabled: true,
        }
    }

    fn nginx_instance(pid: u32) -> NginxInstance {
        NginxInstance {
            version_id: "nginx-116".to_string(),
            version_name: "Nginx 1.16.1".to_string(),
            port: 8088,
            started_at: "2026-01-01 00:00:00".to_string(),
            root: "D:/nginx".to_string(),
            nginx_exe: "D:/nginx/nginx.exe".to_string(),
            config_file: "D:/nginx/conf/nginx.conf".to_string(),
            pid_file: "D:/nginx/logs/nginx.pid".to_string(),
            identity: ProcessIdentity {
                pid,
                image_path: "D:/nginx/nginx.exe".to_string(),
                creation_time: 0,
            },
            ready: true,
        }
    }

    fn site(id: &str, php: Option<&str>, enabled: bool) -> Site {
        Site {
            id: id.to_string(),
            name: format!("站点 {id}"),
            domain: format!("{id}.test"),
            root: format!("D:/www/{id}"),
            php_version_id: php.map(|value| value.to_string()),
            enabled,
            http_port: 8088,
            index_files: Vec::new(),
            access_log: String::new(),
            error_log: String::new(),
            config_file: String::new(),
            lan_enabled: false,
            created_at: String::new(),
            updated_at: String::new(),
            https_enabled: false,
            certificate_path: None,
            private_key_path: None,
        }
    }

    #[derive(Default)]
    struct FakeActions {
        log: Vec<String>,
        fail_php: Option<String>,
        fail_nginx_start: bool,
        fail_refresh: bool,
        fail_kill: bool,
        fail_stop_php: Option<String>,
        next_pid: u32,
        progress_count: usize,
        stages: Vec<Stage>,
    }

    impl FakeActions {
        fn new() -> Self {
            Self {
                next_pid: 1000,
                ..Default::default()
            }
        }
    }

    impl EnvActions for FakeActions {
        fn kill_all_services(&mut self) -> Result<String, String> {
            self.log.push("kill_all".to_string());
            if self.fail_kill {
                return Err("无法枚举进程".to_string());
            }
            Ok("已结束 2 个进程".to_string())
        }

        fn start_php(&mut self, version: &PhpVersion) -> Result<FastCgiInstance, String> {
            self.log.push(format!("start_php {}", version.id));
            if self.fail_php.as_deref() == Some(version.id.as_str()) {
                return Err("端口被占用".to_string());
            }
            self.next_pid += 1;
            Ok(php_instance(
                &version.id,
                version.fastcgi_port,
                self.next_pid,
            ))
        }

        fn stop_php(&mut self, instance: &FastCgiInstance) -> Result<(), String> {
            self.log.push(format!("stop_php {}", instance.version_id));
            if self.fail_stop_php.as_deref() == Some(instance.version_id.as_str()) {
                return Err("等待退出超时".to_string());
            }
            Ok(())
        }

        fn refresh_site(
            &mut self,
            site: &Site,
            _nginx: &NginxVersion,
            _php_port: Option<u16>,
        ) -> Result<Site, String> {
            self.log.push(format!("refresh_site {}", site.id));
            if self.fail_refresh {
                return Err("root 不存在".to_string());
            }
            Ok(site.clone())
        }

        fn start_nginx(&mut self, version: &NginxVersion) -> Result<NginxInstance, String> {
            self.log.push(format!("start_nginx {}", version.id));
            if self.fail_nginx_start {
                return Err("nginx -t 未通过".to_string());
            }
            Ok(nginx_instance(9000))
        }

        fn progress(&mut self, _step: &Step) {
            self.progress_count += 1;
        }

        fn stage(&mut self, stage: Stage) {
            self.stages.push(stage);
        }
    }

    fn plan() -> EnvPlan {
        EnvPlan {
            php_versions: vec![php_version("php-743", 9002), php_version("php-743-2", 9003)],
            running_php: Vec::new(),
            nginx_version: Some(nginx_version()),
            running_nginx: None,
            sites: vec![
                site("site-a", Some("php-743"), true),
                site("site-b", None, false),
            ],
            backup_dir: PathBuf::from("D:/rt/backup"),
        }
    }

    #[test]
    fn start_kills_all_services_before_starting_php() {
        let mut actions = FakeActions::new();
        let outcome = start_all(&plan(), &mut actions);
        assert!(outcome.succeeded());
        assert_eq!(
            actions.log,
            vec![
                "kill_all",
                "start_php php-743",
                "start_php php-743-2",
                "refresh_site site-a",
                "start_nginx nginx-116",
            ]
        );
        assert_eq!(outcome.fastcgi.len(), 2);
        assert!(outcome.nginx.is_some());
    }

    #[test]
    fn start_ignores_previously_running_instances() {
        let mut p = plan();
        p.running_php = vec![php_instance("php-743", 9002, 777)];
        p.running_nginx = Some(nginx_instance(900));

        let mut actions = FakeActions::new();
        let outcome = start_all(&p, &mut actions);
        assert!(outcome.succeeded());
        // 旧实例已被结束，必须重新启动全部 PHP 与 Nginx。
        assert!(actions.log.contains(&"start_php php-743".to_string()));
        assert!(actions.log.contains(&"start_nginx nginx-116".to_string()));
    }

    #[test]
    fn missing_nginx_version_fails_without_killing() {
        let mut p = plan();
        p.nginx_version = None;
        let mut actions = FakeActions::new();
        let outcome = start_all(&p, &mut actions);
        assert!(!outcome.succeeded());
        assert!(actions.log.is_empty());
    }

    #[test]
    fn kill_failure_aborts_start() {
        let mut actions = FakeActions::new();
        actions.fail_kill = true;
        let outcome = start_all(&plan(), &mut actions);
        assert!(!outcome.succeeded());
        assert_eq!(actions.log, vec!["kill_all"]);
    }

    #[test]
    fn php_failure_aborts_and_cleans_up() {
        let mut actions = FakeActions::new();
        actions.fail_php = Some("php-743-2".to_string());
        let outcome = start_all(&plan(), &mut actions);
        assert!(!outcome.succeeded());
        assert!(
            !actions
                .log
                .iter()
                .any(|item| item.starts_with("start_nginx"))
        );
        assert!(actions.log.contains(&"stop_php php-743".to_string()));
        assert!(outcome.nginx.is_none());
        assert!(outcome.fastcgi.is_empty());
    }

    #[test]
    fn nginx_failure_cleans_up_started_php() {
        let mut actions = FakeActions::new();
        actions.fail_nginx_start = true;
        let outcome = start_all(&plan(), &mut actions);
        assert!(!outcome.succeeded());
        assert!(actions.log.contains(&"stop_php php-743".to_string()));
        assert!(actions.log.contains(&"stop_php php-743-2".to_string()));
        assert!(outcome.fastcgi.is_empty());
    }

    #[test]
    fn site_with_stopped_php_blocks_start() {
        let mut p = plan();
        p.sites = vec![site("site-c", Some("php-999"), true)];
        let mut actions = FakeActions::new();
        let outcome = start_all(&p, &mut actions);
        assert!(!outcome.succeeded());
        assert!(
            !actions
                .log
                .iter()
                .any(|item| item.starts_with("start_nginx"))
        );
        assert!(actions.log.contains(&"stop_php php-743".to_string()));
    }

    #[test]
    fn progress_is_reported_for_every_step() {
        let mut actions = FakeActions::new();
        let outcome = start_all(&plan(), &mut actions);
        assert_eq!(actions.progress_count, outcome.steps.len());
    }

    #[test]
    fn start_reports_stages_in_order() {
        let mut actions = FakeActions::new();
        start_all(&plan(), &mut actions);
        assert_eq!(
            actions.stages,
            vec![Stage::Prepare, Stage::Php, Stage::Sites, Stage::Nginx]
        );
    }

    #[test]
    fn stop_reports_only_prepare_stage() {
        let mut actions = FakeActions::new();
        stop_all(&plan(), &mut actions);
        assert_eq!(actions.stages, vec![Stage::Prepare]);
    }

    #[test]
    fn stop_kills_all_and_clears_state() {
        let mut p = plan();
        p.running_php = vec![php_instance("php-743", 9002, 701)];
        p.running_nginx = Some(nginx_instance(900));

        let mut actions = FakeActions::new();
        let outcome = stop_all(&p, &mut actions);
        assert!(outcome.succeeded());
        assert_eq!(actions.log, vec!["kill_all"]);
        assert!(outcome.fastcgi.is_empty());
        assert!(outcome.nginx.is_none());
    }

    #[test]
    fn stop_failure_keeps_state() {
        let mut p = plan();
        p.running_php = vec![php_instance("php-743", 9002, 701)];
        p.running_nginx = Some(nginx_instance(900));
        let mut actions = FakeActions::new();
        actions.fail_kill = true;
        let outcome = stop_all(&p, &mut actions);
        assert!(!outcome.succeeded());
        assert_eq!(outcome.fastcgi.len(), 1);
        assert!(outcome.nginx.is_some());
    }

    #[test]
    fn restart_stops_then_starts() {
        let mut p = plan();
        p.running_php = vec![php_instance("php-743", 9002, 701)];
        p.running_nginx = Some(nginx_instance(900));
        let mut actions = FakeActions::new();
        let outcome = restart_all(&p, &mut actions);
        assert!(outcome.succeeded());
        assert_eq!(actions.log[0], "kill_all");
        assert!(actions.log.contains(&"start_nginx nginx-116".to_string()));
        assert!(outcome.nginx.is_some());
        assert!(outcome.steps.iter().any(|step| step.name.contains("结束")));
    }
}
