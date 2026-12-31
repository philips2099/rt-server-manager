//! 站点配置生成：启用 / 停用 / 一键启动时刷新。
//!
//! 站点配置统一位于 `conf/vhosts/<域名>.conf`：
//! - 启用：写入 `.conf`（若存在 `.conf.bak` 一并清理）；
//! - 停用：把 `.conf` 改名为 `.conf.bak`，Nginx 不再加载；
//! - 启用与停用会执行 `nginx -t` 并 reload，失败时回滚；
//! - 一键启动时的刷新只生成配置，由随后的 Nginx 启动统一做配置测试。

use std::path::{Path, PathBuf};

use crate::core::{backup, config as core_config};
use crate::logs;
use crate::nginx::model::NginxVersion;
use crate::nginx::runtime::{self as nginx_runtime, NginxInstance};
use crate::php::fastcgi::FastCgiInstance;
use crate::php::model::PhpVersion;
use crate::sites::generator;
use crate::sites::model::Site;

const SITE_CONF_BACKUP_TAG: &str = "site_conf";
const NGINX_CONF_BACKUP_TAG: &str = "nginx_conf";

/// 目录布局检查结果。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LayoutStatus {
    /// 新建了 conf/vhosts 目录。
    pub created_dir: bool,
    /// 重写或更新了 Nginx 主配置。
    pub main_config_written: bool,
    /// 从旧的 rt/sites include 迁移到 vhosts include。
    pub migrated: bool,
}

impl LayoutStatus {
    pub fn summary(self) -> String {
        let mut parts = Vec::new();
        if self.created_dir {
            parts.push("创建 conf/vhosts".to_string());
        }
        if self.main_config_written {
            parts.push("重建 Nginx 主配置".to_string());
        }
        if self.migrated {
            parts.push("迁移到 include vhosts/*.conf".to_string());
        }
        if parts.is_empty() {
            "布局完整".to_string()
        } else {
            parts.join("，")
        }
    }
}

/// 确保 Nginx 目录布局：创建 conf/vhosts 并保证主配置挂载 vhosts。
///
/// `force_default` 为 true（登记新版本）时用 RT 标准模板重写主配置（先备份）；
/// 否则只在主配置缺失或无法解析时重建，已有配置只补充 include。
pub fn ensure_layout(
    version: &NginxVersion,
    backup_dir: &Path,
    force_default: bool,
) -> Result<LayoutStatus, String> {
    let root = Path::new(&version.root);
    let vhosts = generator::vhosts_dir(root);
    let mut status = LayoutStatus::default();
    if !vhosts.is_dir() {
        std::fs::create_dir_all(&vhosts)
            .map_err(|error| format!("创建虚拟主机目录失败（{}）：{error}", vhosts.display()))?;
        status.created_dir = true;
    }

    let main_conf = PathBuf::from(&version.config_file);
    let current = std::fs::read_to_string(&main_conf).unwrap_or_default();
    let trimmed = current.trim();

    // 只有登记版本（force_default）时才重写主配置；运行期允许用户自行修改。
    if !force_default {
        if trimmed.is_empty() {
            return Err(format!(
                "Nginx 主配置不存在（{}），请重新登记该 Nginx 版本以生成默认配置。",
                main_conf.display()
            ));
        }
        if current.contains(generator::LEGACY_INCLUDE_LINE) {
            return Err(format!(
                "Nginx 主配置仍在使用旧版 include rt/sites/*.conf（{}），请改为 include vhosts/*.conf; 或重新登记该 Nginx 版本。",
                main_conf.display()
            ));
        }
        if !has_vhosts_include(&current) {
            return Err(format!(
                "Nginx 主配置未挂载 vhosts/*.conf（{}），请在 http 块加入 include vhosts/*.conf; 或重新登记该 Nginx 版本。",
                main_conf.display()
            ));
        }
        return Ok(status);
    }

    let text = generator::default_main_config();
    // 内容已是标准模板时不再重写：避免每次启动程序都改 mtime、产生多余备份，
    // 也让「配置未变化就跳过 nginx -t」的缓存跨进程继续有效。
    if trimmed == text.trim() {
        return Ok(status);
    }
    if !trimmed.is_empty() {
        backup::backup_file(&main_conf, backup_dir, NGINX_CONF_BACKUP_TAG)
            .map_err(|error| format!("备份 Nginx 主配置失败：{error}"))?;
    }
    core_config::write_text_atomic(&main_conf, &text)
        .map_err(|error| format!("写入 Nginx 主配置失败（{}）：{error}", main_conf.display()))?;
    status.main_config_written = true;
    logs::info(format!(
        "已写入 Nginx 主配置：{}（{}）",
        main_conf.display(),
        status.summary()
    ));

    Ok(status)
}

struct Prepared {
    site: Site,
    site_conf: PathBuf,
    site_backup: Option<PathBuf>,
    /// 本次是否真的改写了站点配置；未改写时回滚不得删除既有文件。
    wrote: bool,
}

/// 读取 Nginx 主配置文本（一键启动时只读一次，供所有站点复用）。
pub fn read_main_config(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path)
        .map_err(|error| format!("读取 Nginx 主配置失败（{}）：{error}", path.display()))
}

/// 启用（或重新生成）站点配置。调用方需保证 Nginx 正在运行。
pub fn enable(
    site: &Site,
    nginx: &NginxInstance,
    php: Option<(&PhpVersion, &FastCgiInstance)>,
    backup_dir: &Path,
) -> Result<Site, String> {
    let main_text = read_main_config(Path::new(&nginx.config_file))?;
    let prepared = prepare(
        site,
        &nginx.root,
        &nginx.config_file,
        &main_text,
        php.map(|(_, instance)| instance.port),
        backup_dir,
    )?;

    if let Err(error) = nginx_runtime::test_instance(nginx) {
        rollback(&prepared);
        return Err(format!("{error}\n\n站点配置已回滚，未重载 Nginx。"));
    }

    if let Err(error) = nginx_runtime::reload(nginx) {
        return Err(format!(
            "站点配置已生成且测试通过，但重载 Nginx 失败：{error}"
        ));
    }

    logs::info(format!(
        "网站已启用：{}（{} → http://{}:{}/）",
        prepared.site.name,
        prepared.site_conf.display(),
        prepared.site.domain,
        prepared.site.http_port
    ));
    Ok(prepared.site)
}

/// 一键启动流程使用：只生成 / 更新配置，不测试、不重载。
///
/// 主配置文本由调用方提供（一键启动只读一次），避免逐站点重复读盘。
pub fn refresh_with(
    site: &Site,
    nginx: &NginxVersion,
    main_text: &str,
    php_port: Option<u16>,
    backup_dir: &Path,
) -> Result<Site, String> {
    let prepared = prepare(
        site,
        &nginx.root,
        &nginx.config_file,
        main_text,
        php_port,
        backup_dir,
    )?;
    logs::info(format!(
        "已刷新网站配置：{}（{}）",
        prepared.site.name,
        prepared.site_conf.display()
    ));
    Ok(prepared.site)
}

/// 停用站点：把 `<域名>.conf` 改名为 `<域名>.conf.bak`，测试通过后重载。
pub fn disable(site: &Site, nginx: &NginxInstance, backup_dir: &Path) -> Result<Site, String> {
    let root = Path::new(&nginx.root);
    let active = generator::vhost_file(root, &site.domain);
    let disabled = generator::vhost_disabled_file(root, &site.domain);

    let mut updated = site.clone();
    updated.enabled = false;
    updated.updated_at = logs::timestamp_seconds();
    updated.config_file = active.display().to_string();

    if !active.is_file() {
        return Ok(updated);
    }

    backup::backup_file(&active, backup_dir, SITE_CONF_BACKUP_TAG)
        .map_err(|error| format!("备份站点配置失败：{error}"))?;
    if disabled.exists() {
        std::fs::remove_file(&disabled)
            .map_err(|error| format!("清理旧停用配置失败（{}）：{error}", disabled.display()))?;
    }
    std::fs::rename(&active, &disabled).map_err(|error| {
        format!(
            "重命名站点配置失败（{} → {}）：{error}",
            active.display(),
            disabled.display()
        )
    })?;

    if let Err(error) = nginx_runtime::test_instance(nginx) {
        let _ = std::fs::rename(&disabled, &active);
        return Err(format!("{error}\n\n站点配置已恢复，未重载 Nginx。"));
    }

    if let Err(error) = nginx_runtime::reload(nginx) {
        return Err(format!(
            "站点配置已停用且测试通过，但重载 Nginx 失败：{error}"
        ));
    }

    logs::info(format!(
        "网站已停用：{}（{}）",
        updated.name,
        disabled.display()
    ));
    Ok(updated)
}

/// 无运行 Nginx 时的启用：只写 `<域名>.conf`，不测试、不重载。
pub fn enable_offline(
    site: &Site,
    nginx: &NginxVersion,
    php_port: Option<u16>,
    backup_dir: &Path,
) -> Result<Site, String> {
    let main_text = read_main_config(Path::new(&nginx.config_file))?;
    let prepared = prepare(
        site,
        &nginx.root,
        &nginx.config_file,
        &main_text,
        php_port,
        backup_dir,
    )?;
    logs::info(format!(
        "网站已启用：{}（{}），Nginx 未运行，启动后生效",
        prepared.site.name,
        prepared.site_conf.display()
    ));
    Ok(prepared.site)
}

/// 无运行 Nginx 时的停用：只把 `.conf` 改名为 `.conf.bak`，不测试、不重载。
pub fn disable_offline(
    site: &Site,
    nginx: &NginxVersion,
    backup_dir: &Path,
) -> Result<Site, String> {
    let root = Path::new(&nginx.root);
    let active = generator::vhost_file(root, &site.domain);
    let disabled = generator::vhost_disabled_file(root, &site.domain);
    let mut updated = site.clone();
    updated.enabled = false;
    updated.updated_at = logs::timestamp_seconds();
    updated.config_file = active.display().to_string();
    if !active.is_file() {
        return Ok(updated);
    }
    backup::backup_file(&active, backup_dir, SITE_CONF_BACKUP_TAG)
        .map_err(|error| format!("备份站点配置失败：{error}"))?;
    if disabled.exists() {
        std::fs::remove_file(&disabled)
            .map_err(|error| format!("清理旧停用配置失败（{}）：{error}", disabled.display()))?;
    }
    std::fs::rename(&active, &disabled).map_err(|error| {
        format!(
            "重命名站点配置失败（{} → {}）：{error}",
            active.display(),
            disabled.display()
        )
    })?;
    logs::info(format!(
        "网站已停用：{}（{}），Nginx 未运行，配置已改写为停用状态",
        updated.name,
        disabled.display()
    ));
    Ok(updated)
}

/// 主配置是否已挂载 vhosts（允许不同缩进与注释）。
pub fn has_vhosts_include(text: &str) -> bool {
    text.lines().any(|line| {
        let trimmed = line.trim();
        trimmed.starts_with("include") && trimmed.contains("vhosts/*.conf")
    })
}

/// 一键启动前使用：把已停用站点残留的 `.conf` 改名为 `.conf.bak`。
///
/// 只处理文件状态，不测试、不重载；Nginx 尚未启动时调用。
pub fn deactivate(site: &Site, nginx: &NginxVersion) -> Result<Site, String> {
    let root = Path::new(&nginx.root);
    let active = generator::vhost_file(root, &site.domain);
    let disabled = generator::vhost_disabled_file(root, &site.domain);

    let mut updated = site.clone();
    updated.enabled = false;
    updated.config_file = active.display().to_string();

    if !active.is_file() {
        return Ok(updated);
    }
    if disabled.exists() {
        std::fs::remove_file(&disabled)
            .map_err(|error| format!("清理旧停用配置失败（{}）：{error}", disabled.display()))?;
    }
    std::fs::rename(&active, &disabled).map_err(|error| {
        format!(
            "重命名站点配置失败（{} → {}）：{error}",
            active.display(),
            disabled.display()
        )
    })?;
    logs::info(format!(
        "已停用网站配置：{}（{}）",
        updated.name,
        disabled.display()
    ));
    Ok(updated)
}

/// 清理不属于当前登记域名的 RT 生成配置（`.conf` 与 `.conf.bak`）。
pub fn prune_orphans(nginx_root: &str, sites: &[Site]) -> Result<usize, String> {
    let vhosts = generator::vhosts_dir(Path::new(nginx_root));
    if !vhosts.is_dir() {
        return Ok(0);
    }
    let entries = std::fs::read_dir(&vhosts)
        .map_err(|error| format!("读取虚拟主机目录失败（{}）：{error}", vhosts.display()))?;
    let keep: Vec<String> = sites
        .iter()
        .map(|site| generator::file_stem(&site.domain))
        .collect();
    let mut removed = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
            continue;
        };
        let Some(stem) = name
            .strip_suffix(".conf.bak")
            .or_else(|| name.strip_suffix(".conf"))
        else {
            continue;
        };
        if stem.is_empty() || keep.iter().any(|item| item == stem) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        if !text.starts_with(generator::GENERATED_MARKER) {
            // 手工配置不删除，但与登记站点同名时会导致 Nginx 忽略其中一处。
            if let Some(domain) = server_name_of(&text) {
                if keep
                    .iter()
                    .any(|item| item == &generator::file_stem(&domain))
                {
                    logs::warn(format!(
                        "检测到手工配置与站点同名（server_name 冲突）：{} → {}",
                        path.display(),
                        domain
                    ));
                }
            }
            continue;
        }
        match std::fs::remove_file(&path) {
            Ok(()) => {
                removed += 1;
                logs::info(format!("已清理未登记的站点配置：{}", path.display()));
            }
            Err(error) => {
                logs::warn(format!("清理站点配置失败：{}（{error}）", path.display()));
            }
        }
    }
    Ok(removed)
}

fn server_name_of(text: &str) -> Option<String> {
    for line in text.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix("server_name") else {
            continue;
        };
        let name = rest
            .trim()
            .trim_end_matches(';')
            .split_whitespace()
            .next()?;
        if !name.is_empty() && name != "_" {
            return Some(name.to_string());
        }
    }
    None
}

fn prepare(
    site: &Site,
    nginx_root: &str,
    main_conf: &str,
    main_text: &str,
    php_port: Option<u16>,
    backup_dir: &Path,
) -> Result<Prepared, String> {
    if !Path::new(&site.root).is_dir() {
        return Err(format!("网站根目录不存在或不可访问：{}", site.root));
    }
    if site.php_version_id.is_some() && php_port.is_none() {
        return Err(format!(
            "网站绑定的 PHP 版本未运行或已不存在，请启动该 PHP 或编辑网站重新选择版本：{}",
            site.php_version_id.clone().unwrap_or_default()
        ));
    }

    let root_path = Path::new(nginx_root);
    let vhosts = generator::vhosts_dir(root_path);
    std::fs::create_dir_all(&vhosts)
        .map_err(|error| format!("创建虚拟主机目录失败（{}）：{error}", vhosts.display()))?;

    let site_conf = generator::vhost_file(root_path, &site.domain);
    let disabled_conf = generator::vhost_disabled_file(root_path, &site.domain);
    // 主配置只在登记 Nginx 版本时生成，运行期只做校验，不覆盖用户改动。
    if !has_vhosts_include(main_text) {
        return Err(format!(
            "Nginx 主配置未挂载 vhosts/*.conf（{main_conf}）。\n请在 http 块加入 include vhosts/*.conf; 或重新登记该 Nginx 版本。"
        ));
    }

    // fastcgi_params 位于 Nginx 的 conf 目录，使用绝对路径避免 include 解析差异。
    let params_path = root_path.join("conf").join("fastcgi_params");
    let params_target = if params_path.is_file() {
        generator::to_nginx_path(&params_path.display().to_string())
    } else {
        "conf/fastcgi_params".to_string()
    };

    let mut updated = site.clone();
    updated.enabled = true;
    updated.config_file = site_conf.display().to_string();
    updated.access_log = generator::access_log_name(&site.domain);
    updated.error_log = generator::error_log_name(&site.domain);

    let content = generator::render(&updated, php_port, &params_target);
    // 配置内容未变化时跳过备份与写入：重复一键启动不再产生无意义的磁盘写入，
    // 也不再快速消耗 config/backup 中的自动备份配额。
    let unchanged = std::fs::read_to_string(&site_conf)
        .map(|existing| existing == content)
        .unwrap_or(false);

    let mut site_backup = None;
    if !unchanged {
        updated.updated_at = logs::timestamp_seconds();
        site_backup =
            backup::backup_file(&site_conf, backup_dir, SITE_CONF_BACKUP_TAG).unwrap_or(None);
        if let Err(error) = core_config::write_text_atomic(&site_conf, &content) {
            rollback(&Prepared {
                site: updated.clone(),
                site_conf: site_conf.clone(),
                site_backup: site_backup.clone(),
                wrote: true,
            });
            return Err(format!(
                "写入站点配置失败（{}）：{error}",
                site_conf.display()
            ));
        }
    }

    if disabled_conf.exists() {
        let _ = backup::backup_file(&disabled_conf, backup_dir, SITE_CONF_BACKUP_TAG);
        let _ = std::fs::remove_file(&disabled_conf);
    }

    Ok(Prepared {
        site: updated,
        site_conf,
        site_backup,
        wrote: !unchanged,
    })
}

/// 只回滚本次真正改写过的站点配置；主配置在运行期从不改写，无需回滚。
fn rollback(prepared: &Prepared) {
    if !prepared.wrote {
        return;
    }
    match prepared.site_backup.as_deref() {
        Some(path) => {
            let _ = std::fs::copy(path, &prepared.site_conf);
        }
        None => {
            let _ = std::fs::remove_file(&prepared.site_conf);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site(domain: &str) -> Site {
        Site {
            id: format!("site-{}", generator::file_stem(domain)),
            name: "测试站点".to_string(),
            domain: domain.to_string(),
            root: "D:\\RT\\www".to_string(),
            php_version_id: None,
            enabled: true,
            http_port: 8080,
            index_files: vec!["index.html".to_string()],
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

    fn version(root: &Path, port: u16) -> NginxVersion {
        NginxVersion {
            id: "nginx-test".to_string(),
            name: "测试 Nginx".to_string(),
            version: "1.24.0".to_string(),
            root: root.display().to_string(),
            nginx_exe: root.join("nginx.exe").display().to_string(),
            config_file: root.join("conf").join("nginx.conf").display().to_string(),
            logs_dir: root.join("logs").display().to_string(),
            temp_dir: root.join("temp").display().to_string(),
            http_port: port,
            enabled: true,
        }
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("rt-apply-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("应创建临时目录");
        dir
    }

    #[test]
    fn prune_removes_only_unregistered_rt_configs() {
        let root = temp_dir("prune");
        let dir = generator::vhosts_dir(&root);
        std::fs::create_dir_all(&dir).expect("应创建虚拟主机目录");
        let header = format!("{}，请勿手工修改。\n", generator::GENERATED_MARKER);
        std::fs::write(dir.join("keep.test.conf"), &header).expect("写入");
        std::fs::write(dir.join("orphan.test.conf"), &header).expect("写入");
        std::fs::write(dir.join("orphan.test.conf.bak"), &header).expect("写入");
        std::fs::write(dir.join("manual.conf"), "# 手工配置\n").expect("写入");

        let removed = prune_orphans(root.to_str().unwrap(), &[site("keep.test")]).expect("应成功");
        assert_eq!(removed, 2);
        assert!(dir.join("keep.test.conf").exists());
        assert!(!dir.join("orphan.test.conf").exists());
        assert!(!dir.join("orphan.test.conf.bak").exists());
        assert!(dir.join("manual.conf").exists());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn layout_skips_rewrite_when_main_config_unchanged() {
        let root = temp_dir("layout-same");
        let nginx = version(&root, 8091);
        let backup_dir = root.join("backup");
        std::fs::create_dir_all(&backup_dir).expect("应创建备份目录");

        let first = ensure_layout(&nginx, &backup_dir, true).expect("应成功");
        assert!(first.main_config_written);
        let before = std::fs::metadata(&nginx.config_file)
            .and_then(|meta| meta.modified())
            .expect("应读取主配置时间");

        // 内容已是标准模板：不再重写，mtime 保持不变，避免每次启动都让 nginx -t 缓存失效。
        let second = ensure_layout(&nginx, &backup_dir, true).expect("应成功");
        assert!(!second.main_config_written);
        let after = std::fs::metadata(&nginx.config_file)
            .and_then(|meta| meta.modified())
            .expect("应读取主配置时间");
        assert_eq!(before, after);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn layout_writes_default_config_only_when_registering() {
        let root = temp_dir("layout");
        let nginx = version(&root, 8090);
        let backup_dir = root.join("backup");
        std::fs::create_dir_all(&backup_dir).expect("应创建备份目录");

        let status = ensure_layout(&nginx, &backup_dir, true).expect("应成功");
        assert!(status.created_dir);
        assert!(status.main_config_written);
        let text = std::fs::read_to_string(&nginx.config_file).expect("应写入主配置");
        assert!(text.contains("include vhosts/*.conf;"));
        assert!(text.contains("worker_processes 4;"));

        // 运行期（force_default=false）只校验，不再改写用户修改过的主配置。
        std::fs::write(&nginx.config_file, &format!("{text}\n# 用户自定义\n")).expect("写入");
        let status = ensure_layout(&nginx, &backup_dir, false).expect("应通过校验");
        assert!(!status.main_config_written);
        let text = std::fs::read_to_string(&nginx.config_file).expect("应读取主配置");
        assert!(text.contains("# 用户自定义"));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn layout_rejects_missing_or_legacy_main_config() {
        let root = temp_dir("migrate");
        let nginx = version(&root, 8081);
        let backup_dir = root.join("backup");
        std::fs::create_dir_all(&backup_dir).expect("应创建备份目录");

        let error = ensure_layout(&nginx, &backup_dir, false).expect_err("缺少主配置应失败");
        assert!(error.contains("请重新登记"));

        let conf_dir = root.join("conf");
        std::fs::create_dir_all(&conf_dir).expect("应创建 conf");
        std::fs::write(
            &nginx.config_file,
            "http {\n    include rt/sites/*.conf;\n}\n",
        )
        .expect("写入旧配置");
        let error = ensure_layout(&nginx, &backup_dir, false).expect_err("旧版挂载应失败");
        assert!(error.contains("旧版 include"));
        let text = std::fs::read_to_string(&nginx.config_file).expect("应读取主配置");
        assert!(text.contains("rt/sites/*.conf"), "校验失败时不得改写文件");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn force_default_rewrites_main_config() {
        let root = temp_dir("force");
        let nginx = version(&root, 8082);
        let conf_dir = root.join("conf");
        std::fs::create_dir_all(&conf_dir).expect("应创建 conf");
        std::fs::write(&nginx.config_file, "worker_processes 1;\n").expect("写入");
        let backup_dir = root.join("backup");
        std::fs::create_dir_all(&backup_dir).expect("应创建备份目录");

        let status = ensure_layout(&nginx, &backup_dir, true).expect("应成功");
        assert!(status.main_config_written);
        let text = std::fs::read_to_string(&nginx.config_file).expect("应读取主配置");
        assert!(text.contains("include vhosts/*.conf;"));
        assert!(text.contains("worker_connections 40960;"));
        assert!(!text.contains("worker_processes 1;\n\n"));
        std::fs::remove_dir_all(&root).ok();
    }
}
