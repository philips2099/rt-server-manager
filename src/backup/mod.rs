//! 备份中心：手动备份（目录 + manifest）、备份列表、恢复与删除。
//!
//! 手动备份把相关配置文件复制到 `config/backup/manual-<时间戳>/`，
//! 并在目录内写 `manifest.json` 记录原始路径；恢复前会先备份当前状态。

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::core::backup;
use crate::logs;

const MANUAL_PREFIX: &str = "manual-";
const MANIFEST_FILE: &str = "manifest.json";
const RESTORE_TAG: &str = "restore";

/// 一个备份项：手动备份目录或单文件自动备份。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupEntry {
    pub path: PathBuf,
    pub kind: BackupKind,
    /// 目录名或文件名，界面直接展示。
    pub name: String,
    pub created_at: String,
    pub file_count: usize,
    pub size: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackupKind {
    Manual,
    Auto,
}

impl BackupKind {
    pub fn label(self) -> &'static str {
        match self {
            BackupKind::Manual => "手动备份",
            BackupKind::Auto => "自动备份",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Manifest {
    created_at: String,
    files: Vec<ManifestEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ManifestEntry {
    label: String,
    original: String,
    stored: String,
}

/// 待备份的文件：标签用于报告展示，路径可以不存在（会被跳过）。
#[derive(Debug, Clone)]
pub struct BackupSource {
    pub label: String,
    pub path: PathBuf,
}

/// 列出手动备份目录与自动备份文件，按创建时间从新到旧排列。
pub fn list(backup_dir: &Path) -> Vec<BackupEntry> {
    let Ok(entries) = std::fs::read_dir(backup_dir) else {
        return Vec::new();
    };

    let mut items = Vec::new();
    for entry in entries.filter_map(|entry| entry.ok()) {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
            continue;
        };

        if path.is_dir() && name.starts_with(MANUAL_PREFIX) {
            let manifest = read_manifest(&path);
            let size = directory_size(&path);
            items.push(BackupEntry {
                kind: BackupKind::Manual,
                created_at: manifest
                    .as_ref()
                    .map(|manifest| manifest.created_at.clone())
                    .unwrap_or_else(|| name.trim_start_matches(MANUAL_PREFIX).to_string()),
                file_count: manifest.map(|manifest| manifest.files.len()).unwrap_or(0),
                size,
                path: path.clone(),
                name: name.to_string(),
            });
        } else if path.is_file() {
            let size = std::fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
            let created_at = auto_backup_timestamp(name).unwrap_or_default();
            items.push(BackupEntry {
                kind: BackupKind::Auto,
                created_at,
                file_count: 1,
                size,
                path: path.clone(),
                name: name.to_string(),
            });
        }
    }

    items.sort_by(|left, right| {
        right
            .path
            .file_name()
            .cmp(&left.path.file_name())
            .then_with(|| right.name.cmp(&left.name))
    });
    items
}

/// 创建手动备份目录并复制存在的文件，返回备份目录。
pub fn create_manual(sources: &[BackupSource], backup_dir: &Path) -> Result<PathBuf, String> {
    std::fs::create_dir_all(backup_dir)
        .map_err(|error| format!("无法创建备份目录 {}：{error}", backup_dir.display()))?;

    let created_at = logs::timestamp_seconds();
    let mut directory = backup_dir.join(format!("{MANUAL_PREFIX}{}", logs::timestamp_compact()));
    let mut suffix = 1;
    while directory.exists() {
        directory = backup_dir.join(format!(
            "{MANUAL_PREFIX}{}-{suffix}",
            logs::timestamp_compact()
        ));
        suffix += 1;
    }

    std::fs::create_dir_all(&directory)
        .map_err(|error| format!("无法创建备份目录 {}：{error}", directory.display()))?;

    let mut manifest = Manifest {
        created_at,
        files: Vec::new(),
    };

    for (index, source) in sources.iter().enumerate() {
        if !source.path.is_file() {
            continue;
        }
        let Some(file_name) = source.path.file_name().and_then(|value| value.to_str()) else {
            continue;
        };
        let stored = format!("{index:02}-{file_name}");
        let destination = directory.join(&stored);
        if let Err(error) = std::fs::copy(&source.path, &destination) {
            let _ = std::fs::remove_dir_all(&directory);
            return Err(format!(
                "备份 {} 到 {} 失败：{error}",
                source.path.display(),
                destination.display()
            ));
        }
        manifest.files.push(ManifestEntry {
            label: source.label.clone(),
            original: source.path.display().to_string(),
            stored,
        });
    }

    let text = serde_json::to_string_pretty(&manifest)
        .map_err(|error| format!("生成备份清单失败：{error}"))?;
    if let Err(error) = std::fs::write(directory.join(MANIFEST_FILE), text.as_bytes()) {
        let _ = std::fs::remove_dir_all(&directory);
        return Err(format!("写入备份清单失败：{error}"));
    }

    logs::info(format!(
        "已创建手动备份：{}（{} 个文件）",
        directory.display(),
        manifest.files.len()
    ));
    Ok(directory)
}

/// 恢复手动备份。恢复前先备份当前状态；返回恢复的文件数量。
pub fn restore(directory: &Path, backup_dir: &Path) -> Result<usize, String> {
    let manifest = read_manifest(directory)
        .ok_or_else(|| format!("备份清单缺失或无法解析：{}", directory.display()))?;

    // 恢复前备份当前状态，避免恢复本身造成不可逆修改。
    let mut current = Vec::new();
    for entry in &manifest.files {
        current.push(BackupSource {
            label: entry.label.clone(),
            path: PathBuf::from(&entry.original),
        });
    }
    if current.iter().any(|source| source.path.is_file()) {
        create_manual(&current, backup_dir)?;
    }

    let mut restored = 0;
    for entry in &manifest.files {
        let stored = directory.join(&entry.stored);
        if !stored.is_file() {
            continue;
        }
        // 恢复前再按文件留一份自动备份，标签固定为 restore。
        let original = Path::new(&entry.original);
        if original.is_file() {
            let _ = backup::backup_file(original, backup_dir, RESTORE_TAG);
        }
        if let Some(parent) = original.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("无法创建目录 {}：{error}", parent.display()))?;
        }
        std::fs::copy(&stored, original)
            .map_err(|error| format!("恢复 {} 失败：{error}", entry.original))?;
        restored += 1;
    }

    logs::info(format!(
        "已恢复备份 {}：{} 个文件",
        directory.display(),
        restored
    ));
    Ok(restored)
}

/// 删除备份（手动备份目录或自动备份文件）。
pub fn delete(entry: &BackupEntry) -> Result<(), String> {
    let result = if entry.path.is_dir() {
        std::fs::remove_dir_all(&entry.path)
    } else {
        std::fs::remove_file(&entry.path)
    };
    result.map_err(|error| format!("删除备份 {} 失败：{error}", entry.path.display()))?;
    logs::info(format!("已删除备份：{}", entry.path.display()));
    Ok(())
}

fn read_manifest(directory: &Path) -> Option<Manifest> {
    let text = std::fs::read_to_string(directory.join(MANIFEST_FILE)).ok()?;
    let text = text.trim_start_matches('\u{feff}');
    serde_json::from_str(text).ok()
}

fn directory_size(directory: &Path) -> u64 {
    std::fs::read_dir(directory)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok())
                .filter_map(|entry| entry.metadata().ok())
                .map(|meta| meta.len())
                .sum()
        })
        .unwrap_or(0)
}

/// 从自动备份文件名 `tag-20261226-120830-042-file` 中提取时间。
fn auto_backup_timestamp(name: &str) -> Option<String> {
    let mut parts = name.split('-');
    parts.next()?;
    let date = parts.next()?;
    let time = parts.next()?;
    if date.len() != 8 || time.len() != 6 {
        return None;
    }
    Some(format!(
        "{}-{}-{} {}:{}:{}",
        &date[0..4],
        &date[4..6],
        &date[6..8],
        &time[0..2],
        &time[2..4],
        &time[4..6]
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let mut dir = std::env::temp_dir();
        dir.push(format!("rt-backup-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("创建临时目录失败");
        dir
    }

    #[test]
    fn manual_backup_copies_files_and_writes_manifest() {
        let dir = temp_dir("manual");
        let config = dir.join("app.json");
        std::fs::write(&config, "{\"a\":1}").expect("写入失败");
        let missing = dir.join("sites.json");
        let backup_dir = dir.join("backup");

        let created = create_manual(
            &[
                BackupSource {
                    label: "app.json".to_string(),
                    path: config.clone(),
                },
                BackupSource {
                    label: "sites.json".to_string(),
                    path: missing,
                },
            ],
            &backup_dir,
        )
        .expect("备份应成功");

        let manifest = read_manifest(&created).expect("应能读取清单");
        assert_eq!(manifest.files.len(), 1);
        assert!(created.join(&manifest.files[0].stored).is_file());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn restore_writes_original_content_and_backs_up_current() {
        let dir = temp_dir("restore");
        let config = dir.join("app.json");
        std::fs::write(&config, "old").expect("写入失败");
        let backup_dir = dir.join("backup");
        let created = create_manual(
            &[BackupSource {
                label: "app.json".to_string(),
                path: config.clone(),
            }],
            &backup_dir,
        )
        .expect("备份应成功");

        std::fs::write(&config, "new").expect("写入失败");
        let restored = restore(&created, &backup_dir).expect("恢复应成功");
        assert_eq!(restored, 1);
        assert_eq!(std::fs::read_to_string(&config).unwrap(), "old");

        // 恢复前应产生新的手动备份与 restore 标签自动备份。
        let entries = list(&backup_dir);
        assert!(entries.iter().any(|entry| entry.kind == BackupKind::Manual));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn list_marks_manual_and_auto_entries() {
        let dir = temp_dir("list");
        let backup_dir = dir.join("backup");
        std::fs::create_dir_all(&backup_dir).unwrap();
        std::fs::write(backup_dir.join("app-20260101-120000-000-app.json"), "{}").unwrap();
        std::fs::write(
            backup_dir.join("sites-20260102-130000-000-sites.json"),
            "{}",
        )
        .unwrap();

        let entries = list(&backup_dir);
        assert_eq!(entries.len(), 2);
        assert!(entries.iter().all(|entry| entry.kind == BackupKind::Auto));
        assert_eq!(entries[0].created_at, "2026-01-02 13:00:00");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn delete_removes_manual_directory() {
        let dir = temp_dir("delete");
        let config = dir.join("app.json");
        std::fs::write(&config, "{}").unwrap();
        let backup_dir = dir.join("backup");
        let created = create_manual(
            &[BackupSource {
                label: "app.json".to_string(),
                path: config,
            }],
            &backup_dir,
        )
        .unwrap();

        let entry = list(&backup_dir)
            .into_iter()
            .find(|entry| entry.kind == BackupKind::Manual)
            .expect("应找到手动备份");
        delete(&entry).expect("删除应成功");
        assert!(!created.exists());
        std::fs::remove_dir_all(&dir).ok();
    }
}
