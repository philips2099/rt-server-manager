//! 构建脚本：把 `assets/rt.ico` 编译为 exe 图标资源（ID 1）。
//!
//! 找不到 Windows SDK 的 rc.exe 时只打印警告并跳过，不影响正常构建；
//! 此时程序会回退到系统默认图标。

use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/rt.ico");

    let Ok(manifest) = std::env::var("CARGO_MANIFEST_DIR") else {
        return;
    };
    let icon = PathBuf::from(&manifest).join("assets").join("rt.ico");
    if !icon.is_file() {
        println!("cargo:warning=缺少 assets/rt.ico，exe 将使用系统默认图标");
        return;
    }
    let Ok(out_dir) = std::env::var("OUT_DIR") else {
        return;
    };
    let out_dir = PathBuf::from(out_dir);
    let script = out_dir.join("rt-icon.rc");
    let resource = out_dir.join("rt-icon.res");

    // RC 脚本中反斜杠会被当作转义字符，统一改用正斜杠书写路径。
    let icon_text = icon.display().to_string().replace('\\', "/");
    if std::fs::write(&script, format!("1 ICON \"{icon_text}\"\n")).is_err() {
        println!("cargo:warning=无法写入图标资源脚本，exe 将使用系统默认图标");
        return;
    }

    let Some(rc) = find_resource_compiler() else {
        println!("cargo:warning=未找到 rc.exe，exe 将使用系统默认图标（设置 RT_RC 可指定路径）");
        return;
    };

    let status = Command::new(&rc)
        .arg("/nologo")
        .arg(format!("/fo{}", resource.display()))
        .arg(&script)
        .status();

    match status {
        Ok(status) if status.success() && resource.is_file() => {
            println!("cargo:rustc-link-arg={}", resource.display());
        }
        _ => println!("cargo:warning=编译图标资源失败，exe 将使用系统默认图标"),
    }
}

/// 依次尝试 `RT_RC` 环境变量与 Windows SDK 安装目录中的 rc.exe（取最高版本）。
fn find_resource_compiler() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("RT_RC") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Some(path);
        }
    }

    let roots = [
        "C:\\Program Files (x86)\\Windows Kits\\10\\bin",
        "C:\\Program Files\\Windows Kits\\10\\bin",
    ];
    let mut best: Option<(Vec<u64>, PathBuf)> = None;
    for root in roots {
        let Ok(entries) = std::fs::read_dir(root) else {
            continue;
        };
        for entry in entries.flatten() {
            let candidate = entry.path().join("x64").join("rc.exe");
            if !candidate.is_file() {
                continue;
            }
            let version: Vec<u64> = entry
                .file_name()
                .to_string_lossy()
                .split('.')
                .filter_map(|part| part.parse().ok())
                .collect();
            let newer = best
                .as_ref()
                .map(|(current, _)| version > *current)
                .unwrap_or(true);
            if newer {
                best = Some((version, candidate));
            }
        }
    }
    best.map(|(_, path)| path)
}
