//! 配置写入前的自动备份：把原文件复制到 config/backup，并限制每个标签的备份数量。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::core::error::{AppError, AppResult};

/// 同一标签保留的自动备份上限（RT_PROJECT_SPEC.md 建议 10～20 份）。
pub const MAX_BACKUPS_PER_TAG: usize = 20;

/// 是否允许自动备份，由系统设置「修改前自动备份」控制。
static ENABLED: AtomicBool = AtomicBool::new(true);

/// 设置是否启用自动备份（关闭时所有备份调用直接跳过）。
pub fn set_enabled(enabled: bool) {
    ENABLED.store(enabled, Ordering::Relaxed);
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// 备份单个文件。文件不存在时返回 `Ok(None)`，不视为错误。
///
/// 系统设置关闭「修改前自动备份」时同样返回 `Ok(None)`，不产生任何文件。
pub fn backup_file(path: &Path, backup_dir: &Path, tag: &str) -> AppResult<Option<PathBuf>> {
    if !path.exists() || !enabled() {
        return Ok(None);
    }

    std::fs::create_dir_all(backup_dir).map_err(|error| {
        AppError::io(format!("无法创建备份目录 {}", backup_dir.display()), error)
    })?;

    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| AppError::config(format!("备份目标路径不合法：{}", path.display())))?;

    let destination = backup_dir.join(format!(
        "{tag}-{}-{file_name}",
        crate::logs::timestamp_compact()
    ));

    std::fs::copy(path, &destination).map_err(|error| {
        AppError::io(
            format!("无法备份 {} 到 {}", path.display(), destination.display()),
            error,
        )
    })?;

    prune_backups(backup_dir, tag, MAX_BACKUPS_PER_TAG)?;
    Ok(Some(destination))
}

/// 只清理由 RT 按同一标签生成的备份，按文件名（含时间戳）从旧到新删除。
fn prune_backups(backup_dir: &Path, tag: &str, keep: usize) -> AppResult<()> {
    let prefix = format!("{tag}-");
    let entries = std::fs::read_dir(backup_dir).map_err(|error| {
        AppError::io(format!("无法读取备份目录 {}", backup_dir.display()), error)
    })?;

    let mut backups: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .map(|name| name.starts_with(&prefix))
                .unwrap_or(false)
        })
        .collect();

    if backups.len() <= keep {
        return Ok(());
    }

    backups.sort();
    let remove_count = backups.len() - keep;
    for old in backups.into_iter().take(remove_count) {
        let _ = std::fs::remove_file(old);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_test_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let mut dir = std::env::temp_dir();
        dir.push(format!("rt-sm-backup-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("创建测试临时目录失败");
        dir
    }

    #[test]
    fn missing_file_is_not_an_error() {
        let dir = temp_test_dir("missing");
        let result = backup_file(&dir.join("none.json"), &dir.join("backup"), "app");
        assert!(matches!(result, Ok(None)));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn backup_copies_content() {
        let dir = temp_test_dir("copy");
        let source = dir.join("php_versions.json");
        std::fs::write(&source, "{\"a\":1}").expect("写入测试文件失败");
        let backup_dir = dir.join("backup");

        let created = backup_file(&source, &backup_dir, "php_versions")
            .expect("备份应成功")
            .expect("应返回备份路径");
        assert_eq!(
            std::fs::read_to_string(&created).expect("读取备份失败"),
            "{\"a\":1}"
        );
        assert!(
            created
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("php_versions-")
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn prune_keeps_only_recent_backups() {
        let dir = temp_test_dir("prune");
        let backup_dir = dir.join("backup");
        std::fs::create_dir_all(&backup_dir).expect("创建备份目录失败");
        for index in 0..(MAX_BACKUPS_PER_TAG + 3) {
            std::fs::write(
                backup_dir.join(format!("app-20260101-0000{index:02}-app.json")),
                "{}",
            )
            .expect("写入备份失败");
        }

        let source = dir.join("app.json");
        std::fs::write(&source, "{}").expect("写入源文件失败");
        backup_file(&source, &backup_dir, "app").expect("备份应成功");

        let count = std::fs::read_dir(&backup_dir)
            .expect("读取备份目录失败")
            .filter_map(|entry| entry.ok())
            .count();
        assert_eq!(count, MAX_BACKUPS_PER_TAG);
        std::fs::remove_dir_all(&dir).ok();
    }
}
