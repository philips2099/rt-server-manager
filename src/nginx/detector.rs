//! Nginx 目录检测：检查可执行文件、配置、日志目录与可写状态，并识别版本号。
//!
//! 只读取目录信息与执行 `nginx -v`，不修改用户文件。

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

/// 单个 Nginx 目录的检测结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NginxDetection {
    pub root: PathBuf,
    pub nginx_exe: Option<PathBuf>,
    pub config_file: Option<PathBuf>,
    pub logs_dir: Option<PathBuf>,
    pub temp_dir: Option<PathBuf>,
    pub version: Option<String>,
    /// 可执行文件架构（x64 / x86 / ARM64），仅供参考。
    pub architecture: Option<String>,
    pub writable: Option<bool>,
    pub notes: Vec<String>,
    /// 存在该值时不允许登记。
    pub blocker: Option<String>,
}

impl NginxDetection {
    pub fn usable(&self) -> bool {
        self.blocker.is_none()
    }

    /// 供登记确认对话框展示的检测摘要。
    pub fn summary(&self) -> String {
        let mut lines = vec![format!("目录：{}", self.root.display())];
        lines.push(format!("nginx.exe：{}", presence(self.nginx_exe.as_ref())));
        lines.push(format!("配置文件：{}", presence(self.config_file.as_ref())));
        lines.push(format!("logs 目录：{}", presence(self.logs_dir.as_ref())));
        lines.push(format!("temp 目录：{}", presence(self.temp_dir.as_ref())));
        lines.push(format!(
            "目录可写：{}",
            match self.writable {
                Some(true) => "是",
                Some(false) => "否",
                None => "未检测",
            }
        ));
        lines.push(format!(
            "Nginx 版本：{}",
            self.version.clone().unwrap_or_else(|| "未识别".to_string())
        ));
        lines.push(format!(
            "可执行文件架构：{}",
            self.architecture
                .clone()
                .unwrap_or_else(|| "未识别".to_string())
        ));

        if let Some(blocker) = &self.blocker {
            lines.push(String::new());
            lines.push(format!("无法登记：{blocker}"));
        } else if !self.notes.is_empty() {
            lines.push(String::new());
            lines.push("提示：".to_string());
            for note in &self.notes {
                lines.push(format!("· {note}"));
            }
        }
        lines.join("\n")
    }
}

fn presence(path: Option<&PathBuf>) -> String {
    match path {
        Some(path) => format!("存在（{}）", path.display()),
        None => "缺失".to_string(),
    }
}

pub fn detect(dir: &Path) -> NginxDetection {
    let mut detection = NginxDetection {
        root: dir.to_path_buf(),
        nginx_exe: file_if_exists(dir.join("nginx.exe")),
        config_file: file_if_exists(dir.join("conf").join("nginx.conf")),
        logs_dir: dir_if_exists(dir.join("logs")),
        temp_dir: dir_if_exists(dir.join("temp")),
        version: None,
        architecture: None,
        writable: None,
        notes: Vec::new(),
        blocker: None,
    };

    if !dir.is_dir() {
        detection.blocker = Some(format!("目录不存在或不可访问：{}", dir.display()));
        return detection;
    }

    match &detection.nginx_exe {
        None => {
            detection.blocker = Some("目录中没有 nginx.exe，不是有效的 Nginx 目录".to_string());
            return detection;
        }
        Some(binary) => {
            match query_version(binary) {
                Some(version) => detection.version = Some(version),
                None => detection
                    .notes
                    .push("无法通过执行 -v 识别版本号，可能是文件损坏或缺少运行库".to_string()),
            }
            detection.architecture = pe_architecture(binary);
        }
    }

    if detection.config_file.is_none() {
        detection.blocker = Some("目录中没有 conf/nginx.conf，无法启动与管理配置".to_string());
        return detection;
    }
    if detection.logs_dir.is_none() {
        detection
            .notes
            .push("未找到 logs 目录，Nginx 可能无法写入日志".to_string());
    }
    if detection.temp_dir.is_none() {
        detection
            .notes
            .push("未找到 temp 目录，Nginx 启动时会自行创建".to_string());
    }

    detection.writable = Some(check_writable(dir));
    if detection.writable == Some(false) {
        detection.blocker = Some("目录不可写入，Nginx 无法生成日志与 PID 文件".to_string());
        return detection;
    }

    if detection.blocker.is_none() && detection.version.is_none() {
        detection.blocker = Some("无法识别 Nginx 版本号，不能登记该目录".to_string());
    }

    detection
}

fn file_if_exists(path: PathBuf) -> Option<PathBuf> {
    if path.is_file() { Some(path) } else { None }
}

fn dir_if_exists(path: PathBuf) -> Option<PathBuf> {
    if path.is_dir() { Some(path) } else { None }
}

/// 通过创建临时文件判断目录是否可写，检测后立即删除。
fn check_writable(dir: &Path) -> bool {
    let probe = dir.join(".rt-write-test");
    match std::fs::write(&probe, b"rt") {
        Ok(()) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// `nginx -v` 把版本信息输出到标准错误，例如 `nginx version: nginx/1.26.3`。
fn query_version(binary: &Path) -> Option<String> {
    let output = Command::new(binary)
        .arg("-v")
        .stdin(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    parse_version(&stdout).or_else(|| parse_version(&stderr))
}

fn parse_version(text: &str) -> Option<String> {
    for line in text.lines() {
        let Some(index) = line.find("nginx/") else {
            continue;
        };
        let rest = &line[index + "nginx/".len()..];
        let version: String = rest
            .chars()
            .take_while(|ch| ch.is_ascii_digit() || *ch == '.')
            .collect();
        if version.chars().next().map(|ch| ch.is_ascii_digit()) == Some(true) {
            return Some(version);
        }
    }
    None
}

/// 读取 PE 头中的 Machine 字段，用于在界面上提示架构不一致的风险。
pub fn pe_architecture(path: &Path) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let mut dos_header = [0u8; 64];
    file.read_exact(&mut dos_header).ok()?;
    let pe_offset = u32::from_le_bytes([
        dos_header[0x3C],
        dos_header[0x3D],
        dos_header[0x3E],
        dos_header[0x3F],
    ]) as u64;
    file.seek(SeekFrom::Start(pe_offset)).ok()?;
    let mut header = [0u8; 6];
    file.read_exact(&mut header).ok()?;
    if &header[0..4] != b"PE\0\0" {
        return None;
    }
    let machine = u16::from_le_bytes([header[4], header[5]]);
    let label = match machine {
        0x8664 => "x64",
        0x014C => "x86",
        0xAA64 => "ARM64",
        _ => "未知",
    };
    Some(label.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_directory_is_blocked() {
        let detection = detect(Path::new("Z:\\rt-does-not-exist\\nginx"));
        assert!(!detection.usable());
        assert!(detection.blocker.is_some());
        assert!(detection.summary().contains("无法登记"));
    }

    #[test]
    fn empty_directory_is_blocked() {
        let mut dir = std::env::temp_dir();
        dir.push(format!("rt-sm-nginx-empty-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("创建测试目录失败");
        let detection = detect(&dir);
        assert!(!detection.usable());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn version_is_parsed_from_stderr_text() {
        let text = "nginx version: nginx/1.26.3\nbuilt by clang 15.0.0";
        assert_eq!(parse_version(text), Some("1.26.3".to_string()));
        assert_eq!(parse_version("no version here"), None);
    }

    #[test]
    fn summary_lists_expected_fields() {
        let detection = NginxDetection {
            root: PathBuf::from("D:/nginx"),
            nginx_exe: Some(PathBuf::from("D:/nginx/nginx.exe")),
            config_file: Some(PathBuf::from("D:/nginx/conf/nginx.conf")),
            logs_dir: None,
            temp_dir: None,
            version: Some("1.26.3".to_string()),
            architecture: Some("x64".to_string()),
            writable: Some(true),
            notes: vec!["未找到 logs 目录".to_string()],
            blocker: None,
        };
        let summary = detection.summary();
        assert!(summary.contains("Nginx 版本：1.26.3"));
        assert!(summary.contains("目录可写：是"));
        assert!(summary.contains("未找到 logs 目录"));
    }

    /// 在真实 Nginx 目录上验证检测逻辑（执行 nginx -v）。
    ///
    /// 用法：设置环境变量 `RT_TEST_NGINX_DIR` 后执行
    /// `cargo test detect_real_nginx_dir -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn detect_real_nginx_dir() {
        let Ok(dir) = std::env::var("RT_TEST_NGINX_DIR") else {
            return;
        };
        let detection = detect(Path::new(&dir));
        println!("{}", detection.summary());
        assert!(detection.usable(), "检测应通过：{:?}", detection.blocker);
        assert!(detection.version.is_some(), "应识别 Nginx 版本");
        assert!(detection.config_file.is_some(), "应找到 nginx.conf");
    }
}
