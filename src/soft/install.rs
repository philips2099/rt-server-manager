//! zip 安装：按分类决定目标目录，并拒绝越界路径。
//!
//! - Nginx / MySQL：解压到 `tmp\<name>-unpack`，再把自带顶层目录整体改名为 `<cat_dir>\<name>`；
//! - 其他软件：直接解压到 `<cat_dir>\<name>`；
//! - 目标目录已存在时先清理，失败时同样清理，避免留下半成品。

use std::fs::File;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};

use zip::ZipArchive;

/// 解压压缩包，返回安装目录 `<cat_dir>/<name>`。
pub fn extract(zip_path: &Path, cat_dir: &Path, item_name: &str) -> Result<PathBuf, String> {
    let target = cat_dir.join(item_name);
    if target.exists() {
        std::fs::remove_dir_all(&target)
            .map_err(|error| format!("无法清理旧目录 {}：{error}", target.display()))?;
    }
    std::fs::create_dir_all(cat_dir)
        .map_err(|error| format!("无法创建目录 {}：{error}", cat_dir.display()))?;

    let result = match cat_dir.file_name().and_then(|name| name.to_str()) {
        Some(dir) if crate::soft::reshapes_layout(dir) => {
            extract_reshaped(zip_path, cat_dir, &target)
        }
        _ => extract_flat(zip_path, &target),
    };
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&target);
    }
    result.map(|_| target)
}

/// 直接解压到目标目录（PHP、Redis、MongoDB 等）。
fn extract_flat(zip_path: &Path, target: &Path) -> Result<(), String> {
    std::fs::create_dir_all(target)
        .map_err(|error| format!("无法创建目录 {}：{error}", target.display()))?;
    unzip_into(zip_path, target)
}

/// Nginx / MySQL：先解压到临时目录，再把自带目录改名为条目名。
fn extract_reshaped(zip_path: &Path, cat_dir: &Path, target: &Path) -> Result<(), String> {
    let temp = cat_dir
        .parent()
        .unwrap_or(cat_dir)
        .join("tmp")
        .join(format!(
            "{}-unpack",
            target
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_default()
        ));
    let _ = std::fs::remove_dir_all(&temp);
    std::fs::create_dir_all(&temp)
        .map_err(|error| format!("无法创建临时目录 {}：{error}", temp.display()))?;

    let result = unzip_into(zip_path, &temp).and_then(|()| rename_extracted(&temp, target));
    let _ = std::fs::remove_dir_all(&temp);
    result
}

/// 临时目录里的唯一顶层目录改名为目标目录；平铺文件则整个临时目录改名。
fn rename_extracted(temp: &Path, target: &Path) -> Result<(), String> {
    let mut dirs = Vec::new();
    let mut files = 0usize;
    for entry in std::fs::read_dir(temp)
        .map_err(|error| format!("无法读取临时目录：{error}"))?
        .flatten()
    {
        if entry.path().is_dir() {
            dirs.push(entry.path());
        } else {
            files += 1;
        }
    }

    let source = if files == 0 && dirs.len() == 1 {
        dirs.remove(0)
    } else {
        temp.to_path_buf()
    };
    match std::fs::rename(&source, target) {
        Ok(()) => Ok(()),
        Err(_) => move_dir(&source, target),
    }
}

/// 跨卷时 rename 会失败，退化为逐个复制后删除源目录。
fn move_dir(source: &Path, target: &Path) -> Result<(), String> {
    std::fs::create_dir_all(target)
        .map_err(|error| format!("无法创建目录 {}：{error}", target.display()))?;
    for entry in std::fs::read_dir(source)
        .map_err(|error| format!("无法读取目录 {}：{error}", source.display()))?
        .flatten()
    {
        let path = entry.path();
        let dest = target.join(entry.file_name());
        if path.is_dir() {
            move_dir(&path, &dest)?;
        } else {
            std::fs::copy(&path, &dest)
                .map_err(|error| format!("无法复制 {}：{error}", dest.display()))?;
        }
    }
    let _ = std::fs::remove_dir_all(source);
    Ok(())
}

/// 逐条目解压到指定根目录。
fn unzip_into(zip_path: &Path, root: &Path) -> Result<(), String> {
    let file = File::open(zip_path)
        .map_err(|error| format!("无法打开压缩包 {}：{error}", zip_path.display()))?;
    let mut archive = ZipArchive::new(file)
        .map_err(|error| format!("压缩包不可用（{}）：{error}", zip_path.display()))?;
    if archive.is_empty() {
        return Err(format!("压缩包内容为空：{}", zip_path.display()));
    }

    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .map_err(|error| format!("读取压缩包条目失败：{error}"))?;
        let relative = safe_path(&entry)?;
        let dest = root.join(&relative);
        if !dest.starts_with(root) {
            return Err(format!("压缩包包含越界路径：{}", relative.display()));
        }
        if entry.is_dir() {
            std::fs::create_dir_all(&dest)
                .map_err(|error| format!("无法创建目录 {}：{error}", dest.display()))?;
            continue;
        }
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("无法创建目录 {}：{error}", parent.display()))?;
        }
        let mut output = File::create(&dest)
            .map_err(|error| format!("无法写入文件 {}：{error}", dest.display()))?;
        io::copy(&mut entry, &mut output)
            .map_err(|error| format!("解压 {} 失败：{error}", dest.display()))?;
        output
            .flush()
            .map_err(|error| format!("写入 {} 失败：{error}", dest.display()))?;
    }
    Ok(())
}

/// 条目路径必须为相对路径且不含 `..`，避免解压越界。
fn safe_path<R: std::io::Read>(entry: &zip::read::ZipFile<'_, R>) -> Result<PathBuf, String> {
    let path = entry
        .enclosed_name()
        .ok_or_else(|| format!("压缩包包含非法路径：{}", entry.name()))?;
    if path
        .components()
        .any(|component| matches!(component, Component::ParentDir | Component::Prefix(_)))
    {
        return Err(format!("压缩包包含非法路径：{}", entry.name()));
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use zip::write::SimpleFileOptions;

    fn build_zip(path: &Path, entries: &[(&str, &str)]) {
        let file = File::create(path).expect("create zip");
        let mut writer = zip::ZipWriter::new(file);
        for (name, content) in entries {
            writer
                .start_file(*name, SimpleFileOptions::default())
                .expect("start file");
            writer.write_all(content.as_bytes()).expect("write content");
        }
        writer.finish().expect("finish zip");
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rtsm-soft-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn nginx_package_renames_top_directory_to_item_name() {
        let dir = temp_dir("nginx");
        let zip_path = dir.join("nginx.zip");
        build_zip(
            &zip_path,
            &[("nginx-1.30.9/", ""), ("nginx-1.30.9/nginx.exe", "binary")],
        );

        let installed = extract(&zip_path, &dir.join("nginx"), "nginx1.30.9").expect("extract");
        assert_eq!(installed, dir.join("nginx").join("nginx1.30.9"));
        assert!(installed.join("nginx.exe").is_file());
        assert!(!dir.join("nginx").join("nginx-1.30.9").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn nginx_package_without_top_directory_is_placed_directly() {
        let dir = temp_dir("nginx-flat");
        let zip_path = dir.join("nginx.zip");
        build_zip(
            &zip_path,
            &[("nginx.exe", "binary"), ("conf/nginx.conf", "conf")],
        );

        let installed = extract(&zip_path, &dir.join("nginx"), "nginx1.30.9").expect("extract");
        assert_eq!(installed, dir.join("nginx").join("nginx1.30.9"));
        assert!(installed.join("nginx.exe").is_file());
        assert!(installed.join("conf").join("nginx.conf").is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn php_package_is_extracted_into_item_directory() {
        let dir = temp_dir("php");
        let zip_path = dir.join("php.zip");
        build_zip(&zip_path, &[("php.exe", "binary"), ("php.ini", "config")]);

        let installed = extract(&zip_path, &dir.join("php"), "php8.4").expect("extract");
        assert_eq!(installed, dir.join("php").join("php8.4"));
        assert!(installed.join("php.exe").is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn existing_target_is_cleaned_before_extract() {
        let dir = temp_dir("clean");
        let zip_path = dir.join("php.zip");
        build_zip(&zip_path, &[("php.exe", "binary")]);
        let target = dir.join("php").join("php8.4");
        std::fs::create_dir_all(&target).expect("create target");
        std::fs::write(target.join("stale.exe"), "old").expect("write stale");

        let installed = extract(&zip_path, &dir.join("php"), "php8.4").expect("extract");
        assert!(!installed.join("stale.exe").exists());
        assert!(installed.join("php.exe").is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unsafe_entry_is_rejected_and_target_removed() {
        let dir = temp_dir("unsafe");
        let zip_path = dir.join("bad.zip");
        build_zip(&zip_path, &[("../escape.exe", "binary")]);

        assert!(extract(&zip_path, &dir.join("php"), "php8.4").is_err());
        assert!(!dir.join("php").join("php8.4").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
