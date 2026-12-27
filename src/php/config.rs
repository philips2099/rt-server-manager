//! php_versions.json 的读取与写入。写入前自动备份，写入采用原子替换。

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::core::backup;
use crate::core::config as core_config;
use crate::core::error::{AppError, AppResult};
use crate::php::model::PhpVersion;

pub const PHP_VERSIONS_SCHEMA_VERSION: u32 = 1;
pub const BACKUP_TAG: &str = "php_versions";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PhpVersionsFile {
    pub schema_version: u32,
    pub versions: Vec<PhpVersion>,
}

impl Default for PhpVersionsFile {
    fn default() -> Self {
        Self {
            schema_version: PHP_VERSIONS_SCHEMA_VERSION,
            versions: Vec::new(),
        }
    }
}

/// 读取版本登记。文件不存在时返回空登记，不创建文件。
pub fn load(path: &Path) -> AppResult<PhpVersionsFile> {
    if !path.exists() {
        return Ok(PhpVersionsFile::default());
    }
    let file: PhpVersionsFile = core_config::read_json(path, "PHP 版本配置")?;
    if file.schema_version > PHP_VERSIONS_SCHEMA_VERSION {
        return Err(AppError::config(format!(
            "PHP 版本配置版本 {} 高于当前程序支持的版本 {PHP_VERSIONS_SCHEMA_VERSION}",
            file.schema_version
        )));
    }
    Ok(file)
}

/// 保存版本登记：内容未变化时不写盘、不备份；变化时先备份现有文件，再原子写入。
pub fn save(path: &Path, backup_dir: &Path, file: &PhpVersionsFile) -> AppResult<()> {
    let text = core_config::to_json_text(file)?;
    if !core_config::text_changed(path, &text) {
        return Ok(());
    }
    backup::backup_file(path, backup_dir, BACKUP_TAG)?;
    core_config::write_text_atomic(path, &text)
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
        dir.push(format!("rt-sm-phpcfg-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("创建测试临时目录失败");
        dir
    }

    fn sample_version() -> PhpVersion {
        PhpVersion {
            id: "php-836".to_string(),
            name: "PHP 8.3.6".to_string(),
            version: "8.3.6".to_string(),
            root: "D:/RT/runtime/php/8.3".to_string(),
            php_exe: "D:/RT/runtime/php/8.3/php.exe".to_string(),
            php_cgi_exe: "D:/RT/runtime/php/8.3/php-cgi.exe".to_string(),
            php_ini: "D:/RT/runtime/php/8.3/php.ini".to_string(),
            architecture: "x64".to_string(),
            thread_safe: Some(false),
            fastcgi_host: "127.0.0.1".to_string(),
            fastcgi_port: 9001,
            enabled: true,
        }
    }

    #[test]
    fn missing_file_returns_empty_registry() {
        let dir = temp_test_dir("empty");
        let file = load(&dir.join("php_versions.json")).expect("应返回空登记");
        assert!(file.versions.is_empty());
        assert_eq!(file.schema_version, PHP_VERSIONS_SCHEMA_VERSION);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn save_creates_backup_and_roundtrips() {
        let dir = temp_test_dir("roundtrip");
        let path = dir.join("php_versions.json");
        let backup_dir = dir.join("backup");

        let mut file = PhpVersionsFile::default();
        file.versions.push(sample_version());
        save(&path, &backup_dir, &file).expect("首次保存应成功");

        // 第二次保存应先把第一次的内容备份下来。
        file.versions[0].fastcgi_port = 9010;
        save(&path, &backup_dir, &file).expect("再次保存应成功");

        let loaded = load(&path).expect("应能读取");
        assert_eq!(loaded.versions.len(), 1);
        assert_eq!(loaded.versions[0].fastcgi_port, 9010);

        let backups = std::fs::read_dir(&backup_dir)
            .expect("读取备份目录失败")
            .filter_map(|entry| entry.ok())
            .count();
        assert_eq!(backups, 1);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn newer_schema_version_is_rejected() {
        let dir = temp_test_dir("schema");
        let path = dir.join("php_versions.json");
        std::fs::write(&path, r#"{"schema_version": 99, "versions": []}"#).expect("写入失败");
        assert!(load(&path).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }
}
