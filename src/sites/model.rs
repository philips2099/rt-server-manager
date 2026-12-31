//! 网站登记数据结构，字段与 RT_PROJECT_SPEC.md 第 7.2 / 17.4 节保持一致。
//!
//! HTTPS 相关字段仅为未来扩展预留，RT 1.0 不提供证书管理能力。

use serde::{Deserialize, Serialize};

fn default_index_files() -> Vec<String> {
    vec![
        "index.php".to_string(),
        "index.html".to_string(),
        "index.htm".to_string(),
    ]
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Site {
    pub id: String,
    pub name: String,
    pub domain: String,
    pub root: String,
    #[serde(default)]
    pub php_version_id: Option<String>,
    pub enabled: bool,
    pub http_port: u16,
    #[serde(default = "default_index_files")]
    pub index_files: Vec<String>,
    #[serde(default)]
    pub access_log: String,
    #[serde(default)]
    pub error_log: String,
    #[serde(default)]
    pub config_file: String,
    #[serde(default)]
    pub lan_enabled: bool,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
    #[serde(default)]
    pub https_enabled: bool,
    #[serde(default)]
    pub certificate_path: Option<String>,
    #[serde(default)]
    pub private_key_path: Option<String>,
}

impl Site {
    /// 站点 URL，用于「打开网站」。
    pub fn url(&self) -> String {
        format!("http://{}:{}/", self.domain, self.http_port)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Site {
        Site {
            id: "site-a-test".to_string(),
            name: "网站 A".to_string(),
            domain: "site-a.test".to_string(),
            root: "D:/RT/www/site-a".to_string(),
            php_version_id: Some("php-83".to_string()),
            enabled: false,
            http_port: 80,
            index_files: default_index_files(),
            access_log: "logs/rt-site-a-test-access.log".to_string(),
            error_log: "logs/rt-site-a-test-error.log".to_string(),
            config_file: String::new(),
            lan_enabled: false,
            created_at: "2026-01-01 00:00:00".to_string(),
            updated_at: "2026-01-01 00:00:00".to_string(),
            https_enabled: false,
            certificate_path: None,
            private_key_path: None,
        }
    }

    #[test]
    fn url_contains_domain_and_port() {
        assert_eq!(sample().url(), "http://site-a.test:80/");
    }

    #[test]
    fn missing_optional_fields_are_tolerated() {
        let json = r#"{
            "id": "site-a",
            "name": "A",
            "domain": "a.test",
            "root": "D:/www/a",
            "enabled": false,
            "http_port": 80,
            "future_field": true
        }"#;
        let site: Site = serde_json::from_str(json).expect("应能解析");
        assert_eq!(site.index_files.len(), 3);
        assert!(!site.https_enabled);
        assert!(site.php_version_id.is_none());
    }
}
