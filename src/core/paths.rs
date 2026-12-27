//! 绿色便携目录约定：所有运行时数据都相对于 RtServerManager.exe 所在目录。

use std::path::{Path, PathBuf};

use crate::core::error::{AppError, AppResult};

#[derive(Debug, Clone)]
pub struct AppPaths {
    base_dir: PathBuf,
}

impl AppPaths {
    /// 以当前可执行文件所在目录作为程序根目录。
    pub fn detect() -> AppResult<Self> {
        let exe =
            std::env::current_exe().map_err(|error| AppError::io("无法获取程序路径", error))?;
        let base_dir = exe
            .parent()
            .ok_or_else(|| AppError::config("无法确定程序所在目录"))?
            .to_path_buf();
        Ok(Self::from_base_dir(base_dir))
    }

    pub fn from_base_dir(base_dir: PathBuf) -> Self {
        Self { base_dir }
    }

    pub fn base_dir(&self) -> &Path {
        &self.base_dir
    }

    pub fn config_dir(&self) -> PathBuf {
        self.base_dir.join("config")
    }

    pub fn app_config_file(&self) -> PathBuf {
        self.config_dir().join("app.json")
    }

    pub fn php_versions_file(&self) -> PathBuf {
        self.config_dir().join("php_versions.json")
    }

    pub fn nginx_versions_file(&self) -> PathBuf {
        self.config_dir().join("nginx_versions.json")
    }

    pub fn sites_file(&self) -> PathBuf {
        self.config_dir().join("sites.json")
    }

    pub fn backup_dir(&self) -> PathBuf {
        self.config_dir().join("backup")
    }

    pub fn rt_log_dir(&self) -> PathBuf {
        self.base_dir.join("logs").join("rt")
    }

    /// 创建程序运行必需目录，已存在时保持原状。
    pub fn ensure_dirs(&self) -> AppResult<()> {
        for dir in [self.config_dir(), self.backup_dir(), self.rt_log_dir()] {
            std::fs::create_dir_all(&dir)
                .map_err(|error| AppError::io(format!("无法创建目录 {}", dir.display()), error))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_relative_to_base_dir() {
        let paths = AppPaths::from_base_dir(PathBuf::from("D:/RT"));
        assert_eq!(
            paths.app_config_file(),
            PathBuf::from("D:/RT/config/app.json")
        );
        assert_eq!(paths.backup_dir(), PathBuf::from("D:/RT/config/backup"));
        assert_eq!(paths.rt_log_dir(), PathBuf::from("D:/RT/logs/rt"));
    }
}
