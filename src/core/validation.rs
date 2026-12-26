//! 配置内容校验。校验失败只报告原因，由调用方决定如何处理原文件。

use crate::core::config::{AppConfig, SUPPORTED_SCHEMA_VERSION};

pub const LOG_REFRESH_MIN_MS: u64 = 100;
pub const LOG_REFRESH_MAX_MS: u64 = 60_000;

const ALLOWED_THEMES: [&str; 3] = ["system", "light", "dark"];

pub fn validate_app_config(config: &AppConfig) -> Result<(), String> {
    if config.schema_version > SUPPORTED_SCHEMA_VERSION {
        return Err(format!(
            "配置版本 {} 高于当前程序支持的版本 {}，请使用更新版本的 RT",
            config.schema_version, SUPPORTED_SCHEMA_VERSION
        ));
    }
    if config.schema_version != SUPPORTED_SCHEMA_VERSION {
        return Err(format!("配置版本 {} 无效", config.schema_version));
    }

    if !(LOG_REFRESH_MIN_MS..=LOG_REFRESH_MAX_MS).contains(&config.log_refresh_interval) {
        return Err(format!(
            "日志刷新间隔 {} 毫秒超出允许范围 {LOG_REFRESH_MIN_MS}～{LOG_REFRESH_MAX_MS}",
            config.log_refresh_interval
        ));
    }

    if !ALLOWED_THEMES.contains(&config.theme.as_str()) {
        return Err(format!("软件主题 {:?} 不是有效值", config.theme));
    }

    for (name, value) in [
        ("default_php_version_id", &config.default_php_version_id),
        ("default_nginx_version_id", &config.default_nginx_version_id),
    ] {
        if let Some(value) = value {
            if value.trim().is_empty() {
                return Err(format!("{name} 不能为空字符串"));
            }
        }
    }

    Ok(())
}

/// 按数字分段比较版本号，例如 `8.10.1` 大于 `8.9.9`。
pub fn compare_version(left: &str, right: &str) -> std::cmp::Ordering {
    let mut a = left
        .split(|ch: char| !ch.is_ascii_digit())
        .filter(|part| !part.is_empty());
    let mut b = right
        .split(|ch: char| !ch.is_ascii_digit())
        .filter(|part| !part.is_empty());
    loop {
        match (a.next(), b.next()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (Some(x), Some(y)) => {
                let x: u64 = x.parse().unwrap_or(0);
                let y: u64 = y.parse().unwrap_or(0);
                match x.cmp(&y) {
                    std::cmp::Ordering::Equal => continue,
                    other => return other,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_is_valid() {
        assert!(validate_app_config(&AppConfig::default()).is_ok());
    }

    #[test]
    fn rejects_newer_schema_version() {
        let mut config = AppConfig::default();
        config.schema_version = SUPPORTED_SCHEMA_VERSION + 1;
        assert!(validate_app_config(&config).is_err());
    }

    #[test]
    fn rejects_out_of_range_refresh_interval() {
        let mut config = AppConfig::default();
        config.log_refresh_interval = LOG_REFRESH_MIN_MS - 1;
        assert!(validate_app_config(&config).is_err());

        config.log_refresh_interval = LOG_REFRESH_MAX_MS + 1;
        assert!(validate_app_config(&config).is_err());

        config.log_refresh_interval = LOG_REFRESH_MIN_MS;
        assert!(validate_app_config(&config).is_ok());
    }

    #[test]
    fn rejects_unknown_theme() {
        let mut config = AppConfig::default();
        config.theme = "neon".to_string();
        assert!(validate_app_config(&config).is_err());
    }

    #[test]
    fn rejects_empty_default_ids() {
        let mut config = AppConfig::default();
        config.default_php_version_id = Some("   ".to_string());
        assert!(validate_app_config(&config).is_err());
    }

    #[test]
    fn version_compare_uses_numeric_segments() {
        use std::cmp::Ordering;
        assert_eq!(compare_version("8.10.1", "8.9.9"), Ordering::Greater);
        assert_eq!(compare_version("1.24.0", "1.24"), Ordering::Greater);
        assert_eq!(compare_version("8.2.37", "8.2.37"), Ordering::Equal);
    }
}
