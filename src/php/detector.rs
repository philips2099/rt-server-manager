//! PHP 目录检测：只读取目录信息与执行版本查询，不修改用户文件。

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

/// 单个 PHP 目录的检测结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhpDetection {
    pub root: PathBuf,
    pub php_exe: Option<PathBuf>,
    pub php_cgi_exe: Option<PathBuf>,
    pub php_ini: Option<PathBuf>,
    pub ext_dir: Option<PathBuf>,
    pub version: Option<String>,
    pub architecture: Option<String>,
    pub thread_safe: Option<bool>,
    pub notes: Vec<String>,
    /// 存在该值时不允许登记（例如缺少 php-cgi.exe）。
    pub blocker: Option<String>,
}

impl PhpDetection {
    pub fn usable(&self) -> bool {
        self.blocker.is_none()
    }

    /// 供登记确认对话框展示的检测摘要。
    pub fn summary(&self) -> String {
        let mut lines = vec![format!("目录：{}", self.root.display())];
        lines.push(format!("php.exe：{}", presence(self.php_exe.as_ref())));
        lines.push(format!(
            "php-cgi.exe：{}",
            presence(self.php_cgi_exe.as_ref())
        ));
        lines.push(format!("php.ini：{}", presence(self.php_ini.as_ref())));
        lines.push(format!("ext 目录：{}", presence(self.ext_dir.as_ref())));
        lines.push(format!(
            "PHP 版本：{}",
            self.version.clone().unwrap_or_else(|| "未识别".to_string())
        ));
        let architecture = self
            .architecture
            .clone()
            .unwrap_or_else(|| "未知".to_string());
        let thread_mode = match self.thread_safe {
            Some(true) => "TS",
            Some(false) => "NTS",
            None => "未检测",
        };
        lines.push(format!("架构 / 线程模式：{architecture} · {thread_mode}"));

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

pub fn detect(dir: &Path) -> PhpDetection {
    let mut detection = PhpDetection {
        root: dir.to_path_buf(),
        php_exe: file_if_exists(dir.join("php.exe")),
        php_cgi_exe: file_if_exists(dir.join("php-cgi.exe")),
        php_ini: file_if_exists(dir.join("php.ini")),
        ext_dir: dir_if_exists(dir.join("ext")),
        version: None,
        architecture: None,
        thread_safe: None,
        notes: Vec::new(),
        blocker: None,
    };

    if !dir.is_dir() {
        detection.blocker = Some(format!("目录不存在或不可访问：{}", dir.display()));
        return detection;
    }

    match (&detection.php_exe, &detection.php_cgi_exe) {
        (None, None) => {
            detection.blocker =
                Some("目录中没有 php.exe 与 php-cgi.exe，不是有效的 PHP 目录".to_string());
            return detection;
        }
        (_, None) => {
            detection.blocker = Some("目录中没有 php-cgi.exe，无法启动 FastCGI 实例".to_string());
        }
        _ => {}
    }

    if detection.php_ini.is_none() {
        detection
            .notes
            .push("未找到 php.ini，启动时将使用 PHP 内置默认配置".to_string());
    }
    if detection.ext_dir.is_none() {
        detection
            .notes
            .push("未找到 ext 目录，扩展可能无法加载".to_string());
    }

    let version_binary = detection
        .php_exe
        .clone()
        .or_else(|| detection.php_cgi_exe.clone());
    if let Some(binary) = &version_binary {
        match query_version(binary) {
            Some(version) => detection.version = Some(version),
            None => detection
                .notes
                .push("无法通过执行 -v 识别版本号，可能是架构不匹配或文件损坏".to_string()),
        }
    }

    if detection.php_exe.is_none() && detection.php_cgi_exe.is_some() {
        detection
            .notes
            .push("目录中没有 php.exe，命令行版本检测依赖 php-cgi.exe".to_string());
    }

    let arch_binary = detection
        .php_cgi_exe
        .clone()
        .or_else(|| detection.php_exe.clone());
    if let Some(binary) = &arch_binary {
        detection.architecture = pe_machine(binary);
        if detection.architecture.is_none() {
            detection
                .notes
                .push("无法读取可执行文件架构信息".to_string());
        }
    }

    if let Some(binary) = &detection.php_exe {
        detection.thread_safe = query_thread_safety(binary);
        if detection.thread_safe.is_none() {
            detection
                .notes
                .push("无法检测 TS / NTS 线程模式".to_string());
        }
    } else {
        detection
            .notes
            .push("缺少 php.exe，未检测 TS / NTS 线程模式".to_string());
    }

    if detection.blocker.is_none() && detection.version.is_none() {
        detection.blocker = Some("无法识别 PHP 版本号，不能登记该目录".to_string());
    }

    detection
}

fn file_if_exists(path: PathBuf) -> Option<PathBuf> {
    if path.is_file() { Some(path) } else { None }
}

fn dir_if_exists(path: PathBuf) -> Option<PathBuf> {
    if path.is_dir() { Some(path) } else { None }
}

fn query_version(binary: &Path) -> Option<String> {
    let output = Command::new(binary)
        .arg("-v")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_version_output(&stdout)
}

/// 从 `php -v` 输出中解析版本号；PHP 启动警告可能先出现在输出中。
fn parse_version_output(stdout: &str) -> Option<String> {
    for line in stdout.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("PHP ") else {
            continue;
        };
        if let Some(version) = rest.split_whitespace().next() {
            if version.chars().next().map(|ch| ch.is_ascii_digit()) == Some(true) {
                return Some(version.to_string());
            }
        }
    }
    None
}

fn query_thread_safety(binary: &Path) -> Option<bool> {
    let output = Command::new(binary)
        .args(["-r", "echo PHP_ZTS ? 'TS' : 'NTS';"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    // 启动警告会混入 stdout，先判断 NTS（包含 "TS"）再判断 TS。
    if stdout.contains("NTS") {
        Some(false)
    } else if stdout.contains("TS") {
        Some(true)
    } else {
        None
    }
}

/// 读取 PE 头中的 Machine 字段，判断 x86 / x64 / ARM64。
fn pe_machine(path: &Path) -> Option<String> {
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
    fn version_is_parsed_after_startup_warnings() {
        let text = "<br />\n<b>Warning</b>: PHP Startup: Unable to load ...<br />\nPHP 7.4.3 (cgi-fcgi) (built: Feb 18 2020 17:29:51)\nCopyright (c) The PHP Group";
        assert_eq!(parse_version_output(text), Some("7.4.3".to_string()));
        assert_eq!(
            parse_version_output("PHP 8.3.6 (cli)"),
            Some("8.3.6".to_string())
        );
        assert_eq!(parse_version_output("no version here"), None);
    }

    #[test]
    fn missing_directory_is_blocked() {
        let detection = detect(Path::new("Z:\\rt-does-not-exist\\php"));
        assert!(!detection.usable());
        assert!(detection.blocker.is_some());
        assert!(detection.summary().contains("无法登记"));
    }

    #[test]
    fn empty_directory_is_blocked() {
        let mut dir = std::env::temp_dir();
        dir.push(format!("rt-sm-php-empty-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("创建测试目录失败");
        let detection = detect(&dir);
        assert!(!detection.usable());
        std::fs::remove_dir_all(&dir).ok();
    }

    /// 在真实 PHP 目录上验证检测逻辑（含执行 php.exe -v 与读取 PE 架构）。
    ///
    /// 用法：设置环境变量 `RT_TEST_PHP_DIR` 后执行
    /// `cargo test detect_real_php_dir -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn detect_real_php_dir() {
        let Ok(dir) = std::env::var("RT_TEST_PHP_DIR") else {
            return;
        };
        let detection = detect(Path::new(&dir));
        println!("{}", detection.summary());
        assert!(detection.usable(), "检测应通过：{:?}", detection.blocker);
        let version = detection.version.clone().expect("应识别 PHP 版本");
        assert!(!version.is_empty());
        assert!(detection.architecture.is_some(), "应识别可执行文件架构");
        assert!(detection.php_cgi_exe.is_some(), "应找到 php-cgi.exe");
    }

    #[test]
    fn summary_lists_expected_fields() {
        let detection = PhpDetection {
            root: PathBuf::from("D:/php"),
            php_exe: Some(PathBuf::from("D:/php/php.exe")),
            php_cgi_exe: Some(PathBuf::from("D:/php/php-cgi.exe")),
            php_ini: None,
            ext_dir: None,
            version: Some("8.3.6".to_string()),
            architecture: Some("x64".to_string()),
            thread_safe: Some(false),
            notes: vec!["未找到 php.ini".to_string()],
            blocker: None,
        };
        let summary = detection.summary();
        assert!(summary.contains("PHP 版本：8.3.6"));
        assert!(summary.contains("x64 · NTS"));
        assert!(summary.contains("未找到 php.ini"));
    }
}
