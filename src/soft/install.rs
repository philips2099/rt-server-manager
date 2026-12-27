//! zip 安装：按压缩包结构决定解压目标目录，并拒绝越界路径。

use std::fs::File;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};

use zip::ZipArchive;

/// 解压压缩包到分类目录，返回实际安装目录。
///
/// - 压缩包只有一个顶层目录（Nginx / MySQL）：直接解压到 `cat_dir`，保留原目录名；
/// - 压缩包内是散落的文件（PHP）：解压到 `cat_dir/item_name`。
pub fn extract(zip_path: &Path, cat_dir: &Path, item_name: &str) -> Result<PathBuf, String> {
    let file = File::open(zip_path)
        .map_err(|error| format!("无法打开压缩包 {}：{error}", zip_path.display()))?;
    let mut archive = ZipArchive::new(file)
        .map_err(|error| format!("压缩包不可用（{}）：{error}", zip_path.display()))?;
    if archive.is_empty() {
        return Err(format!("压缩包内容为空：{}", zip_path.display()));
    }

    let (nested, top_name) = inspect_layout(&mut archive)?;
    let target_root = if nested {
        cat_dir.to_path_buf()
    } else {
        cat_dir.join(item_name)
    };
    std::fs::create_dir_all(&target_root)
        .map_err(|error| format!("无法创建目录 {}：{error}", target_root.display()))?;

    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .map_err(|error| format!("读取压缩包条目失败：{error}"))?;
        let relative = safe_path(&entry)?;
        let dest = target_root.join(&relative);
        if !dest.starts_with(&target_root) {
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

    let installed = match top_name {
        Some(name) if nested => cat_dir.join(name),
        _ => target_root,
    };
    Ok(installed)
}

/// 判断压缩包是否只有唯一顶层目录；返回（是否唯一顶层目录，该目录名）。
fn inspect_layout(archive: &mut ZipArchive<File>) -> Result<(bool, Option<String>), String> {
    let mut top: Option<String> = None;
    for index in 0..archive.len() {
        let entry = archive
            .by_index(index)
            .map_err(|error| format!("读取压缩包条目失败：{error}"))?;
        let path = safe_path(&entry)?;
        let mut components = path.components();
        let Some(Component::Normal(first)) = components.next() else {
            return Err(format!("压缩包包含非法条目：{}", path.display()));
        };
        let first = first.to_string_lossy().to_string();
        // 顶层出现散落文件时按「无统一目录」处理。
        if components.next().is_none() && !entry.is_dir() {
            return Ok((false, None));
        }
        match &top {
            None => top = Some(first),
            Some(existing) if existing.eq_ignore_ascii_case(&first) => {}
            Some(_) => return Ok((false, None)),
        }
    }
    Ok((top.is_some(), top))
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
    fn zip_with_single_top_directory_keeps_its_name() {
        let dir = temp_dir("nested");
        let zip_path = dir.join("nginx.zip");
        build_zip(
            &zip_path,
            &[("nginx-1.30.9/", ""), ("nginx-1.30.9/nginx.exe", "binary")],
        );

        let installed = extract(&zip_path, &dir.join("nginx"), "nginx1.30.9").expect("extract");
        assert_eq!(installed, dir.join("nginx").join("nginx-1.30.9"));
        assert!(installed.join("nginx.exe").is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn flat_zip_is_extracted_into_item_directory() {
        let dir = temp_dir("flat");
        let zip_path = dir.join("php.zip");
        build_zip(&zip_path, &[("php.exe", "binary"), ("php.ini", "config")]);

        let installed = extract(&zip_path, &dir.join("php"), "php8.4").expect("extract");
        assert_eq!(installed, dir.join("php").join("php8.4"));
        assert!(installed.join("php.exe").is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unsafe_entry_is_rejected() {
        let dir = temp_dir("unsafe");
        let zip_path = dir.join("bad.zip");
        build_zip(&zip_path, &[("../escape.exe", "binary")]);

        assert!(extract(&zip_path, &dir.join("php"), "php8.4").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
