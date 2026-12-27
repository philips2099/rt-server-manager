//! app.json 的读取、写入与状态判定。
//!
//! 写入策略：先写临时文件，再原子替换原文件；解析失败时绝不覆盖原文件。

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::core::error::{AppError, AppResult};
use crate::core::validation;

pub const SUPPORTED_SCHEMA_VERSION: u32 = 1;

/// RT 主配置，字段与 RT_PROJECT_SPEC.md 第 17.1 节保持一致。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub schema_version: u32,
    pub default_php_version_id: Option<String>,
    pub default_nginx_version_id: Option<String>,
    pub auto_start: bool,
    pub minimize_to_tray: bool,
    pub stop_services_on_exit: bool,
    pub auto_monitor: bool,
    pub log_refresh_interval: u64,
    pub auto_backup: bool,
    pub theme: String,
}

impl Default for AppConfig {
    /// 默认值与 RT_PROJECT_SPEC.md 第 15 节「系统设置」一致。
    fn default() -> Self {
        Self {
            schema_version: SUPPORTED_SCHEMA_VERSION,
            default_php_version_id: None,
            default_nginx_version_id: None,
            auto_start: false,
            minimize_to_tray: true,
            stop_services_on_exit: true,
            auto_monitor: true,
            log_refresh_interval: 1000,
            auto_backup: true,
            theme: "system".to_string(),
        }
    }
}

/// 配置加载结果，用于界面上如实展示配置文件当前状态。
#[derive(Debug, Clone, PartialEq)]
pub enum ConfigLoadOutcome {
    /// 成功读取并校验磁盘上的配置。
    Loaded,
    /// 配置文件不存在，已写入默认配置。
    CreatedDefault,
    /// 配置文件无法解析或校验失败：运行时使用内存默认值，磁盘文件保持原样。
    Damaged { reason: String },
}

impl ConfigLoadOutcome {
    pub fn display_text(&self) -> String {
        match self {
            Self::Loaded => "配置文件：已加载 config/app.json".to_string(),
            Self::CreatedDefault => "配置文件：已创建默认 config/app.json".to_string(),
            Self::Damaged { reason } => {
                format!("配置文件不可用，当前使用内存默认值（原文件未修改）：{reason}")
            }
        }
    }
}

/// 读取配置；文件缺失时创建默认配置。
///
/// 解析或校验失败时返回 `Damaged` 状态而不是错误，以便程序仍可启动并提示用户。
pub fn load_or_create(path: &Path) -> AppResult<(AppConfig, ConfigLoadOutcome)> {
    if !path.exists() {
        let config = AppConfig::default();
        save_atomic(path, &config)?;
        return Ok((config, ConfigLoadOutcome::CreatedDefault));
    }

    let text = std::fs::read_to_string(path)
        .map_err(|error| AppError::io(format!("无法读取配置文件 {}", path.display()), error))?;
    // 兼容 Windows 记事本可能写入的 UTF-8 BOM。
    let text = text.trim_start_matches('\u{feff}');

    let parsed = serde_json::from_str::<AppConfig>(text);
    let config = match parsed {
        Ok(config) => config,
        Err(error) => {
            return Ok((
                AppConfig::default(),
                ConfigLoadOutcome::Damaged {
                    reason: format!("JSON 解析失败（{error}）"),
                },
            ));
        }
    };

    match validation::validate_app_config(&config) {
        Ok(()) => Ok((config, ConfigLoadOutcome::Loaded)),
        Err(reason) => Ok((AppConfig::default(), ConfigLoadOutcome::Damaged { reason })),
    }
}

/// 原子写入配置：写入同目录临时文件后替换目标文件。
pub fn save_atomic(path: &Path, config: &AppConfig) -> AppResult<()> {
    write_json_atomic(path, config)
}

/// 读取任意 JSON 配置。文件缺失或内容损坏都返回带上下文的错误，由调用方决定如何提示。
pub fn read_json<T: serde::de::DeserializeOwned>(path: &Path, context: &str) -> AppResult<T> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| AppError::io(format!("{context}：无法读取 {}", path.display()), error))?;
    let text = text.trim_start_matches('\u{feff}');
    serde_json::from_str(text)
        .map_err(|error| AppError::json(format!("{context}：{} 解析失败", path.display()), error))
}

pub fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> AppResult<()> {
    write_text_atomic(path, &to_json_text(value)?)
}

/// 序列化为带换行的整齐 JSON 文本。
pub fn to_json_text<T: Serialize>(value: &T) -> AppResult<String> {
    let mut text = serde_json::to_string_pretty(value)
        .map_err(|error| AppError::json("无法序列化配置", error))?;
    text.push('\n');
    Ok(text)
}

/// 目标文件内容是否与给定文本不同（文件不存在视为不同）。
pub fn text_changed(path: &Path, text: &str) -> bool {
    match std::fs::read_to_string(path) {
        Ok(existing) => normalize(&existing) != normalize(text),
        Err(_) => true,
    }
}

fn normalize(text: &str) -> &str {
    text.trim_start_matches('\u{feff}').trim_end()
}

/// 内容未变化时不备份、不写盘；发生变化时先备份原文件再原子写入。
///
/// 返回是否实际写入了文件。备份是否产生由 [`crate::core::backup::enabled`] 决定。
pub fn save_json_if_changed<T: Serialize>(
    path: &Path,
    value: &T,
    backup_dir: &Path,
    tag: &str,
) -> AppResult<bool> {
    let text = to_json_text(value)?;
    if !text_changed(path, &text) {
        return Ok(false);
    }
    crate::core::backup::backup_file(path, backup_dir, tag)?;
    write_text_atomic(path, &text)?;
    Ok(true)
}

/// 原子写入文本文件（含 PHP ini 等非 JSON 文件）。
pub fn write_text_atomic(path: &Path, text: &str) -> AppResult<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| AppError::io(format!("无法创建目录 {}", parent.display()), error))?;
    }

    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| AppError::config(format!("配置文件路径不合法：{}", path.display())))?;
    let temp_path = path.with_file_name(format!("{file_name}.tmp"));

    std::fs::write(&temp_path, text.as_bytes()).map_err(|error| {
        AppError::io(format!("无法写入临时文件 {}", temp_path.display()), error)
    })?;

    // Windows 下 fs::rename 使用 MOVEFILE_REPLACE_EXISTING，可原子替换目标文件。
    if let Err(error) = std::fs::rename(&temp_path, path) {
        let _ = std::fs::remove_file(&temp_path);
        return Err(AppError::io(
            format!("无法替换配置文件 {}", path.display()),
            error,
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_test_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let mut dir = std::env::temp_dir();
        dir.push(format!("rt-sm-test-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("创建测试临时目录失败");
        dir
    }

    #[test]
    fn default_config_matches_spec() {
        let config = AppConfig::default();
        assert_eq!(config.schema_version, SUPPORTED_SCHEMA_VERSION);
        assert!(config.default_php_version_id.is_none());
        assert!(config.default_nginx_version_id.is_none());
        assert!(!config.auto_start);
        assert!(config.minimize_to_tray);
        assert!(config.stop_services_on_exit);
        assert!(config.auto_monitor);
        assert_eq!(config.log_refresh_interval, 1000);
        assert!(config.auto_backup);
        assert_eq!(config.theme, "system");
    }

    #[test]
    fn missing_fields_fall_back_to_defaults() {
        let config: AppConfig = serde_json::from_str(r#"{"schema_version": 1}"#).expect("应能解析");
        assert_eq!(config, AppConfig::default());
    }

    #[test]
    fn unknown_fields_are_ignored() {
        let config: AppConfig =
            serde_json::from_str(r#"{"schema_version": 1, "future_field": true}"#)
                .expect("应能解析");
        assert_eq!(config.schema_version, 1);
    }

    #[test]
    fn created_when_missing() {
        let dir = temp_test_dir("create");
        let path = dir.join("config").join("app.json");
        let (config, outcome) = load_or_create(&path).expect("应能创建默认配置");
        assert_eq!(outcome, ConfigLoadOutcome::CreatedDefault);
        assert_eq!(config, AppConfig::default());
        assert!(path.exists());

        let text = std::fs::read_to_string(&path).expect("应能读取配置");
        assert!(text.ends_with('\n'));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn save_json_if_changed_skips_unchanged_and_backs_up_changes() {
        let dir = temp_test_dir("changed");
        let path = dir.join("app.json");
        let backup_dir = dir.join("backup");
        let config = AppConfig::default();

        assert!(save_json_if_changed(&path, &config, &backup_dir, "app").expect("首次写入应成功"));
        let first = std::fs::read_to_string(&path).expect("应能读取配置");
        assert!(!save_json_if_changed(&path, &config, &backup_dir, "app").expect("相同内容应成功"));
        assert_eq!(std::fs::read_to_string(&path).expect("应能读取配置"), first);
        assert!(
            !backup_dir.exists(),
            "内容未变化时不应创建备份目录或备份文件"
        );

        let mut changed = config.clone();
        changed.minimize_to_tray = !changed.minimize_to_tray;
        assert!(
            save_json_if_changed(&path, &changed, &backup_dir, "app").expect("修改后写入应成功")
        );
        let backups = std::fs::read_dir(&backup_dir)
            .expect("应能读取备份目录")
            .count();
        assert_eq!(backups, 1, "内容变化时应先备份原文件");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn save_then_load_roundtrip() {
        let dir = temp_test_dir("roundtrip");
        let path = dir.join("app.json");
        let mut config = AppConfig::default();
        config.theme = "dark".to_string();
        config.log_refresh_interval = 2000;
        config.default_php_version_id = Some("php-83".to_string());

        save_atomic(&path, &config).expect("应能写入配置");
        let (loaded, outcome) = load_or_create(&path).expect("应能读取配置");
        assert_eq!(outcome, ConfigLoadOutcome::Loaded);
        assert_eq!(loaded, config);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn damaged_file_is_kept_untouched() {
        let dir = temp_test_dir("damaged");
        let path = dir.join("app.json");
        let broken = "{ this is not json ";
        std::fs::write(&path, broken).expect("应能写入测试文件");

        let (config, outcome) = load_or_create(&path).expect("解析失败不应返回错误");
        assert_eq!(config, AppConfig::default());
        assert!(matches!(outcome, ConfigLoadOutcome::Damaged { .. }));
        assert_eq!(std::fs::read_to_string(&path).expect("应能读取"), broken);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn invalid_values_are_reported_as_damaged() {
        let dir = temp_test_dir("invalid");
        let path = dir.join("app.json");
        std::fs::write(
            &path,
            r#"{"schema_version": 1, "log_refresh_interval": 5, "theme": "system"}"#,
        )
        .expect("应能写入测试文件");

        let (config, outcome) = load_or_create(&path).expect("校验失败不应返回错误");
        assert_eq!(config, AppConfig::default());
        assert!(matches!(outcome, ConfigLoadOutcome::Damaged { .. }));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn utf8_bom_is_tolerated() {
        let dir = temp_test_dir("bom");
        let path = dir.join("app.json");
        let content = format!(
            "\u{feff}{}",
            serde_json::to_string(&AppConfig::default()).unwrap()
        );
        std::fs::write(&path, content).expect("应能写入测试文件");

        let (_, outcome) = load_or_create(&path).expect("应能读取带 BOM 的配置");
        assert_eq!(outcome, ConfigLoadOutcome::Loaded);
        std::fs::remove_dir_all(&dir).ok();
    }
}
