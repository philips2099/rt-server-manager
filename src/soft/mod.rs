//! 软件管理：内置软件目录、本地安装检测与 zip 安装。
//!
//! 目录内容来自编译期内置的 `soft.json`（`src/soft/catalog.json`），运行期只读取本地目录判断是否已安装。

pub mod download;
pub mod install;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde::Deserialize;

use crate::logs;

/// 一条可下载的软件条目。
#[derive(Debug, Clone, Deserialize)]
pub struct SoftItem {
    pub name: String,
    pub desc: String,
    pub url: String,
}

/// 一个软件分类（对应根目录下的一个子目录）。
#[derive(Debug, Clone, Deserialize)]
pub struct SoftCategory {
    pub cat_name: String,
    pub cat_dir: String,
    pub items: Vec<SoftItem>,
}

/// 内置的软件目录；解析失败时返回空列表并写入运行日志。
pub fn categories() -> &'static [SoftCategory] {
    static CATALOG: OnceLock<Vec<SoftCategory>> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let mut catalog: Vec<SoftCategory> =
            match serde_json::from_str(include_str!("catalog.json")) {
                Ok(catalog) => catalog,
                Err(error) => {
                    logs::error(format!("内置软件目录解析失败：{error}"));
                    return Vec::new();
                }
            };
        // 目录名会被拼进文件路径，过滤掉任何非法片段（防止配置写错导致越界）。
        catalog.retain(|category| is_safe_component(&category.cat_dir));
        for category in &mut catalog {
            category.items.retain(|item| is_safe_component(&item.name));
        }
        catalog.retain(|category| !category.items.is_empty());
        catalog
    })
}

/// 单个目录名必须是不含分隔符与保留字符的普通片段。
fn is_safe_component(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
}

/// 条目的稳定标识：`分类目录/名称`，用于进度与安装状态。
pub fn item_key(category: &SoftCategory, item: &SoftItem) -> String {
    format!("{}/{}", category.cat_dir, item.name)
}

/// 单个软件的下载分片进度（字节）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SoftProgress {
    pub received: u64,
    pub total: u64,
}

impl SoftProgress {
    /// 0.0 ~ 1.0；总长度未知时按已下载字节做不确定进度显示。
    pub fn ratio(&self) -> f32 {
        if self.total == 0 {
            return 0.0;
        }
        (self.received as f64 / self.total as f64).clamp(0.0, 1.0) as f32
    }

    /// 是否已经下载完成（进入解压阶段）。
    pub fn finished(&self) -> bool {
        self.total > 0 && self.received >= self.total
    }
}

/// 页面渲染所需的软件管理只读视图。
pub struct SoftSnapshot<'a> {
    pub categories: &'a [SoftCategory],
    pub category: usize,
    pub installed: &'a HashMap<String, PathBuf>,
    pub progress: &'a HashMap<String, SoftProgress>,
    pub active: &'a HashSet<String>,
}

impl SoftSnapshot<'_> {
    pub fn current(&self) -> Option<&SoftCategory> {
        self.categories.get(self.category)
    }
}

/// 名称归一化：忽略大小写与 `.` `-` `_` 空格，便于 `nginx1.30.9` 与 `nginx-1.30.9` 互相匹配。
pub fn normalize(name: &str) -> String {
    name.chars()
        .filter(|ch| !matches!(ch, '.' | '-' | '_' | ' ' | '\t'))
        .flat_map(|ch| ch.to_lowercase())
        .collect()
}

/// 目录名后缀允许出现的平台标记，用于兼容 `mysql-8.0.33-winx64` 这类官方目录名。
const PLATFORM_SUFFIXES: [&str; 5] = ["win", "nts", "ts", "vc", "vs"];

/// 目录名是否属于该条目：归一化后完全相同，或仅多出平台后缀。
///
/// 版本号继续延伸的目录（如已安装 `php8.6.1nts`）不算作 `php8.6`，
/// 避免把不同小版本误认为同一个安装。
fn name_matches(item_name: &str, dir_name: &str) -> bool {
    let wanted = normalize(item_name);
    if wanted.is_empty() {
        return false;
    }
    let actual = normalize(dir_name);
    if actual == wanted {
        return true;
    }
    let Some(rest) = actual.strip_prefix(&wanted) else {
        return false;
    };
    PLATFORM_SUFFIXES
        .iter()
        .any(|marker| rest.starts_with(marker))
}

/// 检测某个条目在本地的安装目录：先看 `cat_dir/name`，再扫描分类目录下名称匹配的子目录。
pub fn detect_installed(base: &Path, category: &SoftCategory, item: &SoftItem) -> Option<PathBuf> {
    let root = base.join(&category.cat_dir);
    let exact = root.join(&item.name);
    if exact.is_dir() {
        return Some(exact);
    }

    let mut candidates: Vec<PathBuf> = std::fs::read_dir(&root)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    candidates.sort();
    candidates.into_iter().find(|path| {
        path.file_name()
            .map(|name| name_matches(&item.name, &name.to_string_lossy()))
            .unwrap_or(false)
    })
}

/// 扫描全部条目，返回 `key → 安装目录`。
pub fn scan_installed(base: &Path) -> HashMap<String, PathBuf> {
    let mut installed = HashMap::new();
    for category in categories() {
        for item in &category.items {
            if let Some(path) = detect_installed(base, category, item) {
                installed.insert(item_key(category, item), path);
            }
        }
    }
    installed
}

/// 比较两个路径是否指向同一目录（Windows 下忽略大小写）。
pub fn same_path(left: &Path, right: &Path) -> bool {
    let resolve = |path: &Path| {
        std::fs::canonicalize(path)
            .unwrap_or_else(|_| path.to_path_buf())
            .to_string_lossy()
            .trim_end_matches(['\\', '/'])
            .to_string()
    };
    resolve(left).eq_ignore_ascii_case(&resolve(right))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_ignores_separators_and_case() {
        assert_eq!(normalize("nginx-1.30.9"), "nginx1309");
        assert_eq!(normalize("Nginx_1.30.9"), "nginx1309");
        assert_eq!(normalize("php 8.4"), "php84");
    }

    #[test]
    fn directory_names_match_catalog_names() {
        assert!(name_matches("nginx1.30.9", "nginx-1.30.9"));
        assert!(name_matches("mysql8.0.33", "mysql-8.0.33-winx64"));
        assert!(name_matches("mysql9.7.4", "mysql9.7.4"));
        assert!(name_matches("php8.4", "php8.4"));
        assert!(name_matches("php8.4", "php-8.4-nts-Win32-vs17-x64"));
        // 小版本继续延伸的目录不算同一条目。
        assert!(!name_matches("php8.6", "php8.6.1nts"));
        assert!(!name_matches("php8.4", "php-8.4.13-nts-Win32-vs17-x64"));
        assert!(!name_matches("php8.4", "php8.3"));
        assert!(!name_matches("nginx1.30.9", "php-8.4"));
        assert!(!name_matches("", "php8.4"));
    }

    #[test]
    fn catalog_is_embedded_and_parsable() {
        let catalog = categories();
        assert!(catalog.len() >= 3);
        for expected in ["nginx", "php", "mysql"] {
            assert!(catalog.iter().any(|category| category.cat_dir == expected));
        }
        let nginx = catalog
            .iter()
            .find(|category| category.cat_dir == "nginx")
            .expect("缺少 nginx 分类");
        assert!(!nginx.items.is_empty());
        assert_eq!(
            item_key(nginx, &nginx.items[0]),
            format!("nginx/{}", nginx.items[0].name)
        );
        assert!(catalog.iter().all(|category| !category.items.is_empty()));
    }

    #[test]
    fn progress_ratio_handles_unknown_total() {
        let mut progress = SoftProgress {
            received: 10,
            total: 0,
        };
        assert_eq!(progress.ratio(), 0.0);
        assert!(!progress.finished());
        progress.total = 40;
        assert_eq!(progress.ratio(), 0.25);
        progress.received = 40;
        assert!(progress.finished());
    }
}
