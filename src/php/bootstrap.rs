//! PHP 登记后的 php.ini 初始化。
//!
//! 规则：
//! - 目录里没有 php.ini 时，从 `php.ini-development` / `php.ini-production` 复制一份；
//! - 新建的 php.ini 按默认清单写全，已有 php.ini 只补缺失项，不覆盖用户已有值；
//! - 修改前由 [`ini::save`] 自动备份原文件。

use std::path::{Path, PathBuf};

use crate::php::ini::{self, IniDocument};

/// 默认启用的扩展。
const EXTENSIONS: [&str; 11] = [
    "curl",
    "fileinfo",
    "gd",
    "mbstring",
    "openssl",
    "pdo_mysql",
    "mysqli",
    "sqlite3",
    "pdo_sqlite",
    "sodium",
    "zip",
];

/// 初始化结果。
pub struct Outcome {
    pub php_ini: PathBuf,
    /// php.ini 是否由本次初始化新建。
    pub created: bool,
    /// 实际写入的参数与扩展数量。
    pub applied: usize,
}

/// 初始化某个 PHP 版本的 php.ini，并创建上传 / 会话 / 日志目录。
pub fn initialize(
    root: &Path,
    base: &Path,
    id: &str,
    backup_dir: &Path,
    existing: Option<&Path>,
) -> Result<Outcome, String> {
    let (ini_path, created) = resolve_ini(root, existing)?;
    create_runtime_dirs(base)?;

    let mut document = ini::load(&ini_path).unwrap_or_else(|_| IniDocument::parse(""));
    let mut applied = 0usize;

    // 新建的文件来自官方模板，按清单写全；已有文件只补缺失项。
    for (key, value) in settings(root, base, id) {
        if created || document.value(key).is_none() {
            document.set_value(key, &value);
            applied += 1;
        }
    }
    for extension in EXTENSIONS {
        if document.enable_extension(extension) {
            applied += 1;
        }
    }

    ini::save(&ini_path, backup_dir, &document).map_err(|error| error.to_string())?;
    Ok(Outcome {
        php_ini: ini_path,
        created,
        applied,
    })
}

/// 找到或创建 php.ini，返回（路径，是否新建）。
fn resolve_ini(root: &Path, existing: Option<&Path>) -> Result<(PathBuf, bool), String> {
    if let Some(path) = existing
        && path.is_file()
    {
        return Ok((path.to_path_buf(), false));
    }
    let target = root.join("php.ini");
    if target.is_file() {
        return Ok((target, false));
    }
    for template in ["php.ini-development", "php.ini-production"] {
        let source = root.join(template);
        if source.is_file() {
            let text = std::fs::read(&source)
                .map_err(|error| format!("无法读取 {}：{error}", source.display()))?;
            std::fs::write(&target, text)
                .map_err(|error| format!("无法创建 {}：{error}", target.display()))?;
            return Ok((target, true));
        }
    }
    std::fs::write(&target, b"")
        .map_err(|error| format!("无法创建 {}：{error}", target.display()))?;
    Ok((target, true))
}

/// 初始化清单：路径类参数使用正斜杠，避免 php.ini 中的转义歧义。
fn settings(root: &Path, base: &Path, id: &str) -> Vec<(&'static str, String)> {
    vec![
        ("extension_dir", path_value(&root.join("ext"))),
        ("date.timezone", "Asia/Shanghai".to_string()),
        ("memory_limit", "256M".to_string()),
        ("upload_max_filesize", "64M".to_string()),
        ("post_max_size", "64M".to_string()),
        ("max_execution_time", "120".to_string()),
        ("max_input_time", "120".to_string()),
        ("cgi.fix_pathinfo", "1".to_string()),
        ("cgi.force_redirect", "0".to_string()),
        ("allow_url_fopen", "On".to_string()),
        ("log_errors", "On".to_string()),
        ("display_errors", "On".to_string()),
        (
            "error_log",
            path_value(&base.join("logs").join("php").join(format!("{id}.log"))),
        ),
        (
            "upload_tmp_dir",
            path_value(&base.join("tmp").join("php").join("upload")),
        ),
        (
            "session.save_path",
            path_value(&base.join("tmp").join("php").join("session")),
        ),
    ]
}

fn path_value(path: &Path) -> String {
    format!("\"{}\"", path.display().to_string().replace('\\', "/"))
}

/// 创建上传、会话与 PHP 日志目录；失败时初始化直接报错。
fn create_runtime_dirs(base: &Path) -> Result<(), String> {
    let dirs = [
        base.join("tmp").join("php").join("upload"),
        base.join("tmp").join("php").join("session"),
        base.join("logs").join("php"),
    ];
    for dir in dirs {
        std::fs::create_dir_all(&dir)
            .map_err(|error| format!("无法创建目录 {}：{error}", dir.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rtsm-php-init-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn new_ini_from_template_gets_defaults_and_extensions() {
        let root = temp_dir("template");
        std::fs::create_dir_all(root.join("ext")).expect("ext");
        std::fs::write(
            root.join("php.ini-development"),
            "display_errors = Off\r\n;extension=curl\r\n",
        )
        .expect("template");
        let base = root.join("base");
        let backup = base.join("backup");

        let outcome = initialize(&root, &base, "php-8413", &backup, None).expect("init");
        assert!(outcome.created);
        assert!(outcome.php_ini.is_file());

        let document = ini::load(&outcome.php_ini).expect("load");
        assert_eq!(document.value("memory_limit").as_deref(), Some("256M"));
        assert_eq!(document.value("display_errors").as_deref(), Some("On"));
        assert_eq!(
            document.value("date.timezone").as_deref(),
            Some("Asia/Shanghai")
        );
        assert!(
            document
                .value("session.save_path")
                .unwrap_or_default()
                .contains("/tmp/php/session")
        );
        assert!(base.join("tmp").join("php").join("upload").is_dir());
        assert!(base.join("logs").join("php").is_dir());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn existing_ini_keeps_user_values_and_fills_missing() {
        let root = temp_dir("existing");
        std::fs::create_dir_all(root.join("ext")).expect("ext");
        std::fs::write(
            root.join("php.ini"),
            "memory_limit = 512M\r\ndisplay_errors = Off\r\n",
        )
        .expect("ini");
        let base = root.join("base");
        let backup = base.join("backup");
        let ini_path = root.join("php.ini");

        let outcome = initialize(&root, &base, "php-8413", &backup, Some(&ini_path)).expect("init");
        assert!(!outcome.created);

        let document = ini::load(&outcome.php_ini).expect("load");
        assert_eq!(document.value("memory_limit").as_deref(), Some("512M"));
        assert_eq!(document.value("display_errors").as_deref(), Some("Off"));
        assert_eq!(
            document.value("date.timezone").as_deref(),
            Some("Asia/Shanghai")
        );
        assert!(outcome.applied > 0);
        let _ = std::fs::remove_dir_all(&root);
    }
}
