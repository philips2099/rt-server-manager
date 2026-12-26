//! 统一服务控制编排：一键启动、一键停止、一键重启。
//!
//! 编排逻辑与具体进程操作分离（通过 `EnvActions` 注入），便于单元测试
//! 启动顺序、失败中止与清理行为。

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

    pub fn failed_count(&self) -> usize {
        self.steps.iter().filter(|step| !step.ok).count()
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

/// 具体进程操作，生产实现调用 PHP / Nginx 运行时，测试实现记录调用顺序。
pub trait EnvActions {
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

    /// 切换到不同 Nginx 版本时使用：默认先停止旧实例，再启动 PHP。
    ///
    /// 生产实现可以在启动 PHP 的同时并行停止旧实例，以压缩版本切换的总耗时。
    fn start_php_after_nginx_stop(
        &mut self,
        versions: &[PhpVersion],
        previous: &NginxInstance,
    ) -> (Result<(), String>, Vec<Result<FastCgiInstance, String>>) {
        let stop = self.stop_nginx(previous);
        (stop, self.start_php_many(versions))
    }

    /// 启动失败时尽力恢复被提前停止的旧 Nginx 实例。
    fn restore_nginx(&mut self, _instance: &NginxInstance) -> Option<NginxInstance> {
        None
    }
    fn refresh_site(
        &mut self,
        site: &Site,
        nginx: &NginxVersion,
        php_port: Option<u16>,
    ) -> Result<Site, String>;
    fn start_nginx(&mut self, version: &NginxVersion) -> Result<NginxInstance, String>;
    fn stop_nginx(&mut self, instance: &NginxInstance) -> Result<(), String>;
    /// 启动前清理不属于当前登记的 RT 站点配置，返回删除的文件数。
    fn prune_sites(&mut self, nginx: &NginxVersion, sites: &[Site]) -> usize;
    /// 启动前校验并修复 Nginx 目录布局（conf/vhosts 与主配置 include）。
    fn ensure_nginx_layout(&mut self, nginx: &NginxVersion) -> Result<String, String>;
    /// 启动前把已停用站点残留的 `.conf` 改名为 `.conf.bak`。
    fn deactivate_site(&mut self, site: &Site, nginx: &NginxVersion) -> Result<Site, String>;
    /// 每个步骤完成时回调，用于向界面实时推送进度；默认不做任何事。
    fn progress(&mut self, _step: &Step) {}
}

/// 记录一个步骤并实时上报进度。
fn push_step(steps: &mut Vec<Step>, actions: &mut dyn EnvActions, step: Step) {
    actions.progress(&step);
    steps.push(step);
}

/// 一键启动：PHP（并行）→ 站点配置刷新 → Nginx；任一步失败则回滚本次启动的 PHP 进程。
pub fn start_all(plan: &EnvPlan, actions: &mut dyn EnvActions) -> EnvOutcome {
    let mut steps = Vec::new();
    let mut fastcgi = plan.running_php.clone();
    let mut sites = plan.sites.clone();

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
            fastcgi,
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

    match actions.ensure_nginx_layout(&nginx_version) {
        Ok(summary) => push_step(
            &mut steps,
            actions,
            Step::ok("检查 Nginx 目录布局", summary),
        ),
        Err(error) => {
            push_step(
                &mut steps,
                actions,
                Step::failed("检查 Nginx 目录布局", error),
            );
            return EnvOutcome {
                steps,
                fastcgi,
                nginx: plan.running_nginx.clone(),
                sites,
            };
        }
    }

    let pruned = actions.prune_sites(&nginx_version, &plan.sites);
    if pruned > 0 {
        push_step(
            &mut steps,
            actions,
            Step::ok("清理未登记的站点配置", format!("已删除 {pruned} 个文件")),
        );
    }

    for site in plan.sites.iter().filter(|site| !site.enabled) {
        match actions.deactivate_site(site, &nginx_version) {
            Ok(updated) => {
                if let Some(entry) = sites.iter_mut().find(|entry| entry.id == updated.id) {
                    *entry = updated;
                }
            }
            Err(error) => {
                push_step(
                    &mut steps,
                    actions,
                    Step::failed(format!("停用网站配置 {}", site.name), error),
                );
                return EnvOutcome {
                    steps,
                    fastcgi,
                    nginx: plan.running_nginx.clone(),
                    sites,
                };
            }
        }
    }

    // 切换到不同 Nginx 版本时必须先停止旧实例；它与 PHP 启动互不依赖，可并行执行。
    let switch_from = plan
        .running_nginx
        .clone()
        .filter(|existing| existing.version_id != nginx_version.id);

    // 各版本 FastCGI 互不依赖：并行启动，总耗时从「各版本之和」降为「最慢的一个」。
    let pending: Vec<PhpVersion> = plan
        .php_versions
        .iter()
        .filter(|version| !fastcgi.iter().any(|item| item.version_id == version.id))
        .cloned()
        .collect();
    let mut started: Vec<FastCgiInstance> = Vec::new();
    let mut previous_stopped = false;
    if !pending.is_empty() {
        let (stop_result, results) = match &switch_from {
            Some(previous) => actions.start_php_after_nginx_stop(&pending, previous),
            None => (Ok(()), actions.start_php_many(&pending)),
        };
        if let Err(error) = stop_result {
            let name = switch_from
                .as_ref()
                .map(|instance| instance.version_name.clone())
                .unwrap_or_default();
            push_step(
                &mut steps,
                actions,
                Step::failed(format!("停止 Nginx {name}"), error),
            );
            return EnvOutcome {
                steps,
                fastcgi: plan.running_php.clone(),
                nginx: plan.running_nginx.clone(),
                sites,
            };
        }
        if let Some(previous) = switch_from.as_ref() {
            previous_stopped = true;
            push_step(
                &mut steps,
                actions,
                Step::ok(
                    format!("停止 Nginx {}", previous.version_name),
                    format!("PID {}", previous.identity.pid),
                ),
            );
        }

        let mut failure: Option<(String, String)> = None;
        for (version, result) in pending.iter().zip(results) {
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
            // 旧 Nginx 已被提前停止：尽力恢复，避免启动失败后站点完全不可访问。
            let nginx = if previous_stopped {
                switch_from
                    .as_ref()
                    .and_then(|previous| actions.restore_nginx(previous))
            } else {
                plan.running_nginx.clone()
            };
            if previous_stopped && nginx.is_some() {
                push_step(
                    &mut steps,
                    actions,
                    Step::ok("恢复旧 Nginx", "已重新启动切换前的实例"),
                );
            }
            return EnvOutcome {
                steps,
                fastcgi: plan.running_php.clone(),
                nginx,
                sites,
            };
        }
        fastcgi.extend(started.iter().cloned());
    }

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
            cleanup(&mut started, actions, &mut steps);
            return EnvOutcome {
                steps,
                fastcgi: plan.running_php.clone(),
                nginx: plan.running_nginx.clone(),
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
                cleanup(&mut started, actions, &mut steps);
                return EnvOutcome {
                    steps,
                    fastcgi: plan.running_php.clone(),
                    nginx: plan.running_nginx.clone(),
                    sites,
                };
            }
        }
    }

    // Nginx 单实例：同一版本已在运行时直接复用，避免重复启动被判为外部实例而失败。
    let nginx = match plan.running_nginx.clone() {
        Some(existing) if existing.version_id == nginx_version.id => {
            push_step(
                &mut steps,
                actions,
                Step::ok(
                    "检查 Nginx 运行状态",
                    format!(
                        "{} 已在运行，PID {}",
                        existing.version_name, existing.identity.pid
                    ),
                ),
            );
            Some(existing)
        }
        previous => {
            // 有 PHP 需要启动时，旧实例已在启动 PHP 的同一批操作中并行停止。
            if let Some(existing) = previous.clone().filter(|_| !previous_stopped) {
                match actions.stop_nginx(&existing) {
                    Ok(()) => push_step(
                        &mut steps,
                        actions,
                        Step::ok(
                            format!("停止 Nginx {}", existing.version_name),
                            format!("PID {}", existing.identity.pid),
                        ),
                    ),
                    Err(error) => {
                        push_step(
                            &mut steps,
                            actions,
                            Step::failed(format!("停止 Nginx {}", existing.version_name), error),
                        );
                        return EnvOutcome {
                            steps,
                            fastcgi,
                            nginx: previous,
                            sites,
                        };
                    }
                }
            }
            match actions.start_nginx(&nginx_version) {
                Ok(instance) => {
                    push_step(
                        &mut steps,
                        actions,
                        Step::ok(
                            format!("启动 Nginx {}", nginx_version.name),
                            format!("PID {}", instance.identity.pid),
                        ),
                    );
                    Some(instance)
                }
                Err(error) => {
                    push_step(
                        &mut steps,
                        actions,
                        Step::failed(format!("启动 Nginx {}", nginx_version.name), error),
                    );
                    cleanup(&mut started, actions, &mut steps);
                    return EnvOutcome {
                        steps,
                        fastcgi: plan.running_php.clone(),
                        nginx: plan.running_nginx.clone(),
                        sites,
                    };
                }
            }
        }
    };

    EnvOutcome {
        steps,
        fastcgi,
        nginx,
        sites,
    }
}

/// 一键停止：先优雅停止 Nginx，再停止 RT 管理的 PHP 实例；单步失败继续执行。
pub fn stop_all(plan: &EnvPlan, actions: &mut dyn EnvActions) -> EnvOutcome {
    let mut steps = Vec::new();
    let mut fastcgi = plan.running_php.clone();
    let mut nginx = plan.running_nginx.clone();

    if let Some(instance) = plan.running_nginx.clone() {
        match actions.stop_nginx(&instance) {
            Ok(()) => {
                push_step(
                    &mut steps,
                    actions,
                    Step::ok("停止 Nginx", format!("PID {}", instance.identity.pid)),
                );
                nginx = None;
            }
            Err(error) => push_step(&mut steps, actions, Step::failed("停止 Nginx", error)),
        }
    }

    for instance in plan.running_php.iter().rev() {
        match actions.stop_php(instance) {
            Ok(()) => {
                push_step(
                    &mut steps,
                    actions,
                    Step::ok(
                        format!("停止 PHP {}", instance.version_id),
                        format!("PID {}，端口 {}", instance.identity.pid, instance.port),
                    ),
                );
                fastcgi.retain(|item| item.identity.pid != instance.identity.pid);
            }
            Err(error) => push_step(
                &mut steps,
                actions,
                Step::failed(format!("停止 PHP {}", instance.version_id), error),
            ),
        }
    }

    if steps.is_empty() {
        push_step(
            &mut steps,
            actions,
            Step::ok("停止服务", "当前没有运行中的服务"),
        );
    }

    EnvOutcome {
        steps,
        fastcgi,
        nginx,
        sites: plan.sites.clone(),
    }
}

/// 一键重启：先停止，再按启动流程重新启动。
pub fn restart_all(plan: &EnvPlan, actions: &mut dyn EnvActions) -> EnvOutcome {
    let stopped = stop_all(plan, actions);
    let restart_plan = EnvPlan {
        php_versions: plan.php_versions.clone(),
        running_php: stopped.fastcgi.clone(),
        nginx_version: plan.nginx_version.clone(),
        running_nginx: stopped.nginx.clone(),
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
            Err(error) => push_step(
                steps,
                actions,
                Step::failed(format!("清理 PHP {}", instance.version_id), error),
            ),
        }
    }
    started.clear();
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
        fail_nginx_stop: bool,
        fail_refresh: bool,
        fail_stop_php: Option<String>,
        next_pid: u32,
        progress_count: usize,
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

        fn stop_nginx(&mut self, _instance: &NginxInstance) -> Result<(), String> {
            self.log.push("stop_nginx".to_string());
            if self.fail_nginx_stop {
                return Err("等待退出超时".to_string());
            }
            Ok(())
        }

        fn restore_nginx(&mut self, instance: &NginxInstance) -> Option<NginxInstance> {
            self.log.push("restore_nginx".to_string());
            Some(instance.clone())
        }

        fn prune_sites(&mut self, _nginx: &NginxVersion, _sites: &[Site]) -> usize {
            0
        }

        fn ensure_nginx_layout(&mut self, _nginx: &NginxVersion) -> Result<String, String> {
            self.log.push("ensure_nginx_layout".to_string());
            Ok("布局完整".to_string())
        }

        fn deactivate_site(&mut self, site: &Site, _nginx: &NginxVersion) -> Result<Site, String> {
            self.log.push("deactivate_site".to_string());
            Ok(site.clone())
        }

        fn progress(&mut self, _step: &Step) {
            self.progress_count += 1;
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
    fn switching_nginx_version_stops_previous_before_php_start() {
        let mut p = plan();
        let mut old = nginx_instance(777);
        old.version_id = "nginx-old".to_string();
        old.version_name = "Nginx old".to_string();
        p.running_nginx = Some(old);

        let mut actions = FakeActions::new();
        let outcome = start_all(&p, &mut actions);
        assert!(outcome.succeeded());

        let stop_index = actions
            .log
            .iter()
            .position(|line| line == "stop_nginx")
            .expect("切换版本时应停止旧 Nginx");
        let php_index = actions
            .log
            .iter()
            .position(|line| line == "start_php php-743")
            .expect("应启动 PHP");
        assert!(stop_index < php_index);
        assert!(actions.log.contains(&"start_nginx nginx-116".to_string()));
        assert_eq!(
            outcome.nginx.as_ref().map(|item| item.version_id.clone()),
            Some("nginx-116".to_string())
        );
    }

    #[test]
    fn php_failure_after_switch_restores_previous_nginx() {
        let mut p = plan();
        let mut old = nginx_instance(777);
        old.version_id = "nginx-old".to_string();
        p.running_nginx = Some(old);

        let mut actions = FakeActions::new();
        actions.fail_php = Some("php-743".to_string());
        let outcome = start_all(&p, &mut actions);

        assert!(!outcome.succeeded());
        assert!(actions.log.contains(&"stop_nginx".to_string()));
        assert!(actions.log.contains(&"restore_nginx".to_string()));
        assert_eq!(
            outcome.nginx.as_ref().map(|item| item.version_id.clone()),
            Some("nginx-old".to_string())
        );
        assert!(outcome.steps.iter().any(|step| step.name == "恢复旧 Nginx"));
    }

    #[test]
    fn start_order_is_php_then_sites_then_nginx() {
        let mut actions = FakeActions::new();
        let outcome = start_all(&plan(), &mut actions);
        assert!(outcome.succeeded());
        assert_eq!(
            actions.log,
            vec![
                "ensure_nginx_layout",
                "deactivate_site",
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
    fn already_running_php_is_not_started_twice() {
        let mut p = plan();
        p.running_php = vec![php_instance("php-743", 9002, 777)];
        let mut actions = FakeActions::new();
        let outcome = start_all(&p, &mut actions);
        assert!(outcome.succeeded());
        assert_eq!(
            actions.log.first().map(String::as_str),
            Some("ensure_nginx_layout")
        );
        assert_eq!(outcome.fastcgi.len(), 2);
    }

    #[test]
    fn php_failure_aborts_and_cleans_up() {
        let mut p = plan();
        p.php_versions = vec![php_version("php-743", 9002), php_version("php-743-2", 9003)];
        let mut actions = FakeActions::new();
        actions.fail_php = Some("php-743-2".to_string());
        let outcome = start_all(&p, &mut actions);
        assert!(!outcome.succeeded());
        assert!(
            !actions
                .log
                .iter()
                .any(|item| item == "start_nginx nginx-116")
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
    fn missing_nginx_version_fails_without_starting_php() {
        let mut p = plan();
        p.nginx_version = None;
        let mut actions = FakeActions::new();
        let outcome = start_all(&p, &mut actions);
        assert!(!outcome.succeeded());
        assert!(actions.log.is_empty());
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
    fn stop_order_is_nginx_first_then_php_reversed() {
        let mut p = plan();
        p.running_php = vec![
            php_instance("php-743", 9002, 701),
            php_instance("php-743-2", 9003, 702),
        ];
        p.running_nginx = Some(nginx_instance(900));
        let mut actions = FakeActions::new();
        let outcome = stop_all(&p, &mut actions);
        assert!(outcome.succeeded());
        assert_eq!(
            actions.log,
            vec!["stop_nginx", "stop_php php-743-2", "stop_php php-743"]
        );
        assert!(outcome.fastcgi.is_empty());
        assert!(outcome.nginx.is_none());
    }

    #[test]
    fn stop_failure_keeps_running_instance_and_continues() {
        let mut p = plan();
        p.running_php = vec![
            php_instance("php-743", 9002, 701),
            php_instance("php-743-2", 9003, 702),
        ];
        p.running_nginx = Some(nginx_instance(900));
        let mut actions = FakeActions::new();
        actions.fail_stop_php = Some("php-743-2".to_string());
        let outcome = stop_all(&p, &mut actions);
        assert!(!outcome.succeeded());
        assert_eq!(outcome.fastcgi.len(), 1);
        assert_eq!(outcome.fastcgi[0].version_id, "php-743-2");
        assert!(actions.log.contains(&"stop_php php-743".to_string()));
    }

    #[test]
    fn stop_with_nothing_running_reports_idle() {
        let mut actions = FakeActions::new();
        let outcome = stop_all(&plan(), &mut actions);
        assert!(outcome.succeeded());
        assert!(actions.log.is_empty());
        assert_eq!(outcome.steps.len(), 1);
    }

    #[test]
    fn restart_stops_then_starts() {
        let mut p = plan();
        p.running_php = vec![php_instance("php-743", 9002, 701)];
        p.running_nginx = Some(nginx_instance(900));
        let mut actions = FakeActions::new();
        let outcome = restart_all(&p, &mut actions);
        assert!(outcome.succeeded());
        assert_eq!(actions.log[0], "stop_nginx");
        assert!(actions.log.contains(&"start_nginx nginx-116".to_string()));
        assert!(outcome.nginx.is_some());
    }

    #[test]
    fn already_running_nginx_is_reused_instead_of_started() {
        let mut p = plan();
        p.running_nginx = Some(nginx_instance(900));
        let mut actions = FakeActions::new();
        let outcome = start_all(&p, &mut actions);
        assert!(outcome.succeeded());
        assert!(
            !actions
                .log
                .iter()
                .any(|item| item.starts_with("start_nginx"))
        );
        assert!(!actions.log.contains(&"stop_nginx".to_string()));
        assert_eq!(
            outcome.nginx.as_ref().map(|item| item.identity.pid),
            Some(900)
        );
    }

    #[test]
    fn switching_running_version_stops_previous_first() {
        let mut p = plan();
        let mut running = nginx_instance(901);
        running.version_id = "nginx-old".to_string();
        p.running_nginx = Some(running);
        let mut actions = FakeActions::new();
        let outcome = start_all(&p, &mut actions);
        assert!(outcome.succeeded());
        let stop_index = actions
            .log
            .iter()
            .position(|item| item == "stop_nginx")
            .expect("应先停止旧实例");
        let start_index = actions
            .log
            .iter()
            .position(|item| item == "start_nginx nginx-116")
            .expect("应启动目标版本");
        assert!(stop_index < start_index);
    }

    #[test]
    fn every_step_is_reported_as_progress() {
        let mut actions = FakeActions::new();
        let outcome = start_all(&plan(), &mut actions);
        assert_eq!(actions.progress_count, outcome.steps.len());
    }

    #[test]
    fn summary_lists_each_step() {
        let mut actions = FakeActions::new();
        actions.fail_nginx_start = true;
        let outcome = start_all(&plan(), &mut actions);
        let summary = outcome.summary_text();
        assert!(summary.contains("[失败] 启动 Nginx"));
        assert_eq!(outcome.failed_count(), 1);
    }
}
