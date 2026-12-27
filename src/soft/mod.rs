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

/// Nginx / MySQL 的压缩包会把自带的顶层目录改名为条目名；
/// 其余软件统一解压到 `<cat_dir>/<name>`。
pub fn reshapes_layout(cat_dir: &str) -> bool {
    cat_dir.eq_ignore_ascii_case("nginx") || cat_dir.eq_ignore_ascii_case("mysql")
}

/// 条目的安装目录：`<根目录>/<cat_dir>/<name>`。
pub fn install_dir(base: &Path, category: &SoftCategory, item: &SoftItem) -> PathBuf {
    base.join(&category.cat_dir).join(&item.name)
}

/// 检测某个条目是否已安装：只看 `<cat_dir>/<name>` 目录是否存在（完全匹配）。
pub fn detect_installed(base: &Path, category: &SoftCategory, item: &SoftItem) -> Option<PathBuf> {
    let dir = install_dir(base, category, item);
    dir.is_dir().then_some(dir)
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
    fn installed_requires_exact_directory_name() {
        let base = std::env::temp_dir().join(format!("rtsm-soft-detect-{}", std::process::id()));
        let category = SoftCategory {
            cat_name: "PHP".to_string(),
            cat_dir: "php".to_string(),
            items: Vec::new(),
        };
        let item = SoftItem {
            name: "php8.4".to_string(),
            desc: String::new(),
            url: String::new(),
        };
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("php").join("php8.6.1nts")).expect("create dir");
        assert!(detect_installed(&base, &category, &item).is_none());

        std::fs::create_dir_all(base.join("php").join("php8.4")).expect("create dir");
        assert_eq!(
            detect_installed(&base, &category, &item),
            Some(base.join("php").join("php8.4"))
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn nginx_and_mysql_reshape_layout() {
        assert!(reshapes_layout("nginx"));
        assert!(reshapes_layout("MySQL"));
        assert!(!reshapes_layout("php"));
        assert!(!reshapes_layout("tools"));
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
