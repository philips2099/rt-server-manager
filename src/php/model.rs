//! PHP 版本登记数据结构，字段与 RT_PROJECT_SPEC.md 第 17.2 节保持一致。

use serde::{Deserialize, Serialize};

fn default_fastcgi_host() -> String {
    "127.0.0.1".to_string()
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PhpVersion {
    pub id: String,
    pub name: String,
    pub version: String,
    pub root: String,
    pub php_exe: String,
    pub php_cgi_exe: String,
    pub php_ini: String,
    pub architecture: String,
    /// `None` 表示未检测出线程安全模式，界面不能显示为 NTS。
    pub thread_safe: Option<bool>,
    #[serde(default = "default_fastcgi_host")]
    pub fastcgi_host: String,
    pub fastcgi_port: u16,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl PhpVersion {
    /// 例如 `x64 · NTS`，未检测时显示「未检测」。
    pub fn platform_label(&self) -> String {
        let architecture = if self.architecture.trim().is_empty() {
            "未知架构"
        } else {
            self.architecture.trim()
        };
        let thread_mode = match self.thread_safe {
            Some(true) => "TS",
            Some(false) => "NTS",
            None => "线程模式未检测",
        };
        format!("{architecture} · {thread_mode}")
    }

    pub fn listen_address(&self) -> String {
        format!("{}:{}", self.fastcgi_host, self.fastcgi_port)
    }
}

/// 列表顺序：默认版本置顶，其余按版本号从新到旧。
pub fn sort_versions(versions: &mut [PhpVersion], default_id: Option<&str>) {
    versions.sort_by(|left, right| {
        let left_default = Some(left.id.as_str()) == default_id;
        let right_default = Some(right.id.as_str()) == default_id;
        right_default
            .cmp(&left_default)
            .then_with(|| crate::core::validation::compare_version(&right.version, &left.version))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(thread_safe: Option<bool>) -> PhpVersion {
        PhpVersion {
            id: "php-836".to_string(),
            name: "PHP 8.3.6".to_string(),
            version: "8.3.6".to_string(),
            root: "D:/RT/runtime/php/8.3".to_string(),
            php_exe: "D:/RT/runtime/php/8.3/php.exe".to_string(),
            php_cgi_exe: "D:/RT/runtime/php/8.3/php-cgi.exe".to_string(),
            php_ini: "D:/RT/runtime/php/8.3/php.ini".to_string(),
            architecture: "x64".to_string(),
            thread_safe,
            fastcgi_host: "127.0.0.1".to_string(),
            fastcgi_port: 9001,
            enabled: true,
        }
    }

    #[test]
    fn platform_label_reports_known_modes() {
        assert_eq!(sample(Some(false)).platform_label(), "x64 · NTS");
        assert_eq!(sample(Some(true)).platform_label(), "x64 · TS");
        assert_eq!(sample(None).platform_label(), "x64 · 线程模式未检测");
    }

    #[test]
    fn listen_address_uses_host_and_port() {
        assert_eq!(sample(Some(false)).listen_address(), "127.0.0.1:9001");
    }

    #[test]
    fn unknown_fields_and_missing_defaults_are_tolerated() {
        let json = r#"{
            "id": "php-836",
            "name": "PHP 8.3.6",
            "version": "8.3.6",
            "root": "D:/php",
            "php_exe": "D:/php/php.exe",
            "php_cgi_exe": "D:/php/php-cgi.exe",
            "php_ini": "D:/php/php.ini",
            "architecture": "x64",
            "thread_safe": null,
            "fastcgi_port": 9001,
            "future_field": 1
        }"#;
        let version: PhpVersion = serde_json::from_str(json).expect("应能解析");
        assert_eq!(version.fastcgi_host, "127.0.0.1");
        assert!(version.enabled);
    }

    #[test]
    fn sort_puts_default_first_then_newest() {
        let mut older = sample(Some(false));
        older.id = "php-82".to_string();
        older.version = "8.2.37".to_string();
        let mut newer = sample(Some(false));
        newer.id = "php-83".to_string();
        newer.version = "8.3.12".to_string();
        let mut default = sample(Some(false));
        default.id = "php-81".to_string();
        default.version = "8.1.31".to_string();

        let mut versions = vec![older, newer, default];
        sort_versions(&mut versions, Some("php-81"));
        let ids: Vec<&str> = versions.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(ids, vec!["php-81", "php-83", "php-82"]);
    }
}
