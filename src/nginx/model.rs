//! Nginx 版本登记数据结构，字段与 RT_PROJECT_SPEC.md 第 17.3 节保持一致。

use serde::{Deserialize, Serialize};

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NginxVersion {
    pub id: String,
    pub name: String,
    pub version: String,
    pub root: String,
    pub nginx_exe: String,
    pub config_file: String,
    pub logs_dir: String,
    pub temp_dir: String,
    /// RT 登记与检测使用的 HTTP 端口，必须与 nginx.conf 的 listen 保持一致。
    pub http_port: u16,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

/// 列表顺序：默认版本置顶，其余按版本号从新到旧。
pub fn sort_versions(versions: &mut [NginxVersion], default_id: Option<&str>) {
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

    #[test]
    fn unknown_fields_and_missing_defaults_are_tolerated() {
        let json = r#"{
            "id": "nginx-126",
            "name": "Nginx 1.26.3",
            "version": "1.26.3",
            "root": "D:/nginx",
            "nginx_exe": "D:/nginx/nginx.exe",
            "config_file": "D:/nginx/conf/nginx.conf",
            "logs_dir": "D:/nginx/logs",
            "temp_dir": "D:/nginx/temp",
            "http_port": 80,
            "future_field": 1
        }"#;
        let version: NginxVersion = serde_json::from_str(json).expect("应能解析");
        assert!(version.enabled);
        assert_eq!(version.http_port, 80);
    }
}
