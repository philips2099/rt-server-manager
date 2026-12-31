//! sites.json 的读取与写入。写入前自动备份，写入采用原子替换。

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::core::backup;
use crate::core::config as core_config;
use crate::core::error::{AppError, AppResult};
use crate::sites::model::Site;

pub const SITES_SCHEMA_VERSION: u32 = 1;
pub const BACKUP_TAG: &str = "sites";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SitesFile {
    pub schema_version: u32,
    pub sites: Vec<Site>,
}

impl Default for SitesFile {
    fn default() -> Self {
        Self {
            schema_version: SITES_SCHEMA_VERSION,
            sites: Vec::new(),
        }
    }
}

/// 读取网站登记。文件不存在时返回空登记，不创建文件。
pub fn load(path: &Path) -> AppResult<SitesFile> {
    if !path.exists() {
        return Ok(SitesFile::default());
    }
    let file: SitesFile = core_config::read_json(path, "网站配置")?;
    if file.schema_version > SITES_SCHEMA_VERSION {
        return Err(AppError::config(format!(
            "网站配置版本 {} 高于当前程序支持的版本 {SITES_SCHEMA_VERSION}",
            file.schema_version
        )));
    }
    Ok(file)
}

/// 内容未变化时不写盘、不备份；变化时先备份现有文件，再原子写入。
pub fn save(path: &Path, backup_dir: &Path, file: &SitesFile) -> AppResult<()> {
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

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let mut dir = std::env::temp_dir();
        dir.push(format!("rt-sm-sites-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("创建测试目录失败");
        dir
    }

    fn sample_site() -> Site {
        Site {
            id: "site-a".to_string(),
            name: "A".to_string(),
            domain: "a.test".to_string(),
            root: "D:/www/a".to_string(),
            php_version_id: None,
            enabled: false,
            http_port: 80,
            index_files: vec!["index.html".to_string()],
            access_log: String::new(),
            error_log: String::new(),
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
    fn missing_file_returns_empty_registry() {
        let dir = temp_dir("empty");
        let file = load(&dir.join("sites.json")).expect("应返回空登记");
        assert!(file.sites.is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn save_creates_backup_and_roundtrips() {
        let dir = temp_dir("roundtrip");
        let path = dir.join("sites.json");
        let backup_dir = dir.join("backup");

        let mut file = SitesFile::default();
        file.sites.push(sample_site());
        save(&path, &backup_dir, &file).expect("首次保存应成功");

        file.sites[0].enabled = true;
        save(&path, &backup_dir, &file).expect("再次保存应成功");

        let loaded = load(&path).expect("应能读取");
        assert!(loaded.sites[0].enabled);
        let backups = std::fs::read_dir(&backup_dir)
            .expect("读取备份目录失败")
            .filter_map(|entry| entry.ok())
            .count();
        assert_eq!(backups, 1);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn newer_schema_version_is_rejected() {
        let dir = temp_dir("schema");
        let path = dir.join("sites.json");
        std::fs::write(&path, r#"{"schema_version": 9, "sites": []}"#).expect("写入失败");
        assert!(load(&path).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }
}
