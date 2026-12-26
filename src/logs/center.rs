//! 日志中心：日志来源汇总、增量读取与显示过滤。
//!
//! 读取采用偏移量增量方式，不重复读取整个文件；轮转、截断与替换时重置偏移。

use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// 单次轮询最多读取的字节数，避免一次读入过大文件。
pub const READ_CHUNK_BYTES: u64 = 64 * 1024;
/// 内存中保留的最大日志行数，超出后丢弃最旧的行。
pub const MAX_BUFFER_LINES: usize = 2000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    Rt,
    PhpError,
    NginxError,
    NginxAccess,
    SiteAccess,
    SiteError,
}

/// 一个可查看的日志来源。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogSource {
    pub id: String,
    pub label: String,
    pub kind: SourceKind,
    pub path: PathBuf,
}

#[derive(Debug, Clone)]
pub struct PhpLogEntry {
    pub version_id: String,
    pub version_name: String,
    pub error_log: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct NginxLogEntry {
    pub version_id: String,
    pub version_name: String,
    pub root: PathBuf,
}

#[derive(Debug, Clone)]
pub struct SiteLogEntry {
    pub site_id: String,
    pub site_name: String,
    pub nginx_root: PathBuf,
}

/// 汇总日志来源：RT 自身、各 PHP 版本、各 Nginx 版本与各已启用网站。
pub fn collect(
    rt_log: PathBuf,
    php: &[PhpLogEntry],
    nginx: &[NginxLogEntry],
    sites: &[SiteLogEntry],
) -> Vec<LogSource> {
    let mut sources = vec![LogSource {
        id: "rt".to_string(),
        label: "RT 自身日志".to_string(),
        kind: SourceKind::Rt,
        path: rt_log,
    }];

    for entry in php {
        // 未配置 error_log 的版本没有可读取的日志文件，如实不列出。
        let Some(path) = entry.error_log.clone() else {
            continue;
        };
        sources.push(LogSource {
            id: format!("php:{}", entry.version_id),
            label: format!("{} · PHP 错误日志", entry.version_name),
            kind: SourceKind::PhpError,
            path,
        });
    }

    for entry in nginx {
        sources.push(LogSource {
            id: format!("nginx:{}:error", entry.version_id),
            label: format!("{} · 错误日志", entry.version_name),
            kind: SourceKind::NginxError,
            path: entry.root.join("logs").join("error.log"),
        });
        sources.push(LogSource {
            id: format!("nginx:{}:access", entry.version_id),
            label: format!("{} · 访问日志", entry.version_name),
            kind: SourceKind::NginxAccess,
            path: entry.root.join("logs").join("access.log"),
        });
    }

    for entry in sites {
        sources.push(LogSource {
            id: format!("site:{}:access", entry.site_id),
            label: format!("网站 {} · 访问日志", entry.site_name),
            kind: SourceKind::SiteAccess,
            path: entry
                .nginx_root
                .join("logs")
                .join(format!("rt-{}-access.log", entry.site_id)),
        });
        sources.push(LogSource {
            id: format!("site:{}:error", entry.site_id),
            label: format!("网站 {} · 错误日志", entry.site_name),
            kind: SourceKind::SiteError,
            path: entry
                .nginx_root
                .join("logs")
                .join(format!("rt-{}-error.log", entry.site_id)),
        });
    }

    sources
}

/// 日志级别过滤。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LevelFilter {
    All,
    Error,
    Warning,
    Info,
}

impl LevelFilter {
    pub fn label(self) -> &'static str {
        match self {
            LevelFilter::All => "全部",
            LevelFilter::Error => "ERROR",
            LevelFilter::Warning => "WARN",
            LevelFilter::Info => "INFO",
        }
    }

    /// 判断某一行是否属于该级别；未识别的行只在「全部」中显示。
    pub fn matches(self, line: &str) -> bool {
        let level = detect_level(line);
        match self {
            LevelFilter::All => true,
            LevelFilter::Error => level == Some(LevelFilter::Error),
            LevelFilter::Warning => level == Some(LevelFilter::Warning),
            LevelFilter::Info => level == Some(LevelFilter::Info),
        }
    }
}

fn detect_level(line: &str) -> Option<LevelFilter> {
    let lower = line.to_ascii_lowercase();
    if lower.contains("error") || lower.contains("fatal") || lower.contains("[crit]") {
        return Some(LevelFilter::Error);
    }
    if lower.contains("warn") {
        return Some(LevelFilter::Warning);
    }
    if lower.contains("notice") || lower.contains("info") {
        return Some(LevelFilter::Info);
    }
    None
}

/// 关键字 + 级别过滤，返回可显示的行（保持原顺序）。
pub fn filter_lines(lines: &VecDeque<String>, keyword: &str, level: LevelFilter) -> Vec<String> {
    let needle = keyword.trim().to_ascii_lowercase();
    lines
        .iter()
        .filter(|line| level.matches(line))
        .filter(|line| needle.is_empty() || line.to_ascii_lowercase().contains(needle.as_str()))
        .cloned()
        .collect()
}

/// 增量读取状态：记录偏移量、文件标识与已读取的行。
pub struct LogTail {
    path: PathBuf,
    offset: u64,
    created: Option<SystemTime>,
    carry: String,
    lines: VecDeque<String>,
    /// 缓冲区已丢弃过旧行，界面需要提示。
    pub dropped: bool,
    pub size: u64,
    pub error: Option<String>,
}

impl LogTail {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            offset: 0,
            created: None,
            carry: String::new(),
            lines: VecDeque::new(),
            dropped: false,
            size: 0,
            error: None,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn lines(&self) -> &VecDeque<String> {
        &self.lines
    }

    /// 清空界面显示内容，不删除磁盘文件，也不改变读取偏移。
    pub fn clear_display(&mut self) {
        self.lines.clear();
        self.dropped = false;
    }

    /// 执行一次增量读取，返回是否读到新行。
    pub fn poll(&mut self, max_bytes: u64) -> bool {
        let metadata = match fs::metadata(&self.path) {
            Ok(metadata) => metadata,
            Err(error) => {
                self.error = Some(format!("无法读取日志文件：{error}"));
                self.size = 0;
                return false;
            }
        };

        let created = metadata.created().ok();
        let length = metadata.len();
        // 文件被替换 / 轮转 / 截断时从头重新读取。
        if created != self.created || length < self.offset {
            self.offset = 0;
            self.carry.clear();
            self.lines.clear();
            self.dropped = false;
        }
        self.created = created;
        self.size = length;
        self.error = None;

        if length <= self.offset {
            return false;
        }

        let to_read = (length - self.offset).min(max_bytes.max(1));
        let mut buffer = vec![0u8; to_read as usize];
        let read = (|| -> std::io::Result<usize> {
            let mut file = File::open(&self.path)?;
            file.seek(SeekFrom::Start(self.offset))?;
            file.read(&mut buffer)
        })();

        match read {
            Ok(0) => false,
            Ok(count) => {
                self.offset += count as u64;
                let text = String::from_utf8_lossy(&buffer[..count]).to_string();
                self.push_text(&text);
                true
            }
            Err(error) => {
                self.error = Some(format!("读取日志文件失败：{error}"));
                false
            }
        }
    }

    fn push_text(&mut self, text: &str) {
        let combined = format!("{}{}", self.carry, text);
        let mut parts: Vec<&str> = combined.split('\n').collect();
        // 最后一段可能是不完整的行，留到下次拼接。
        self.carry = parts.pop().unwrap_or_default().to_string();
        for part in parts {
            let line = part.trim_end_matches('\r');
            if line.is_empty() {
                continue;
            }
            self.lines.push_back(line.to_string());
        }
        while self.lines.len() > MAX_BUFFER_LINES {
            self.lines.pop_front();
            self.dropped = true;
        }
    }
}

/// 便于测试与界面显示的文件大小文本。
pub fn format_size(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = KB * 1024;
    if bytes >= MB {
        format!("{:.2} MB", bytes as f64 / MB as f64)
    } else if bytes >= KB {
        format!("{:.1} KB", bytes as f64 / KB as f64)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rt-log-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn source_ids(sources: &[LogSource]) -> Vec<&str> {
        sources.iter().map(|source| source.id.as_str()).collect()
    }

    #[test]
    fn collect_lists_rt_php_nginx_and_site_logs() {
        let sources = collect(
            PathBuf::from("D:/RT/logs/rt/rt.log"),
            &[PhpLogEntry {
                version_id: "php-743".to_string(),
                version_name: "PHP 7.4.3".to_string(),
                error_log: Some(PathBuf::from("D:/php/logs/php_errors.log")),
            }],
            &[NginxLogEntry {
                version_id: "nginx-116".to_string(),
                version_name: "Nginx 1.16.1".to_string(),
                root: PathBuf::from("D:/nginx"),
            }],
            &[SiteLogEntry {
                site_id: "site-a".to_string(),
                site_name: "网站 A".to_string(),
                nginx_root: PathBuf::from("D:/nginx"),
            }],
        );
        assert_eq!(
            source_ids(&sources),
            vec![
                "rt",
                "php:php-743",
                "nginx:nginx-116:error",
                "nginx:nginx-116:access",
                "site:site-a:access",
                "site:site-a:error",
            ]
        );
        assert_eq!(
            sources[4].path,
            PathBuf::from("D:/nginx/logs/rt-site-a-access.log")
        );
    }

    #[test]
    fn collect_skips_php_without_error_log() {
        let sources = collect(
            PathBuf::from("D:/RT/logs/rt/rt.log"),
            &[PhpLogEntry {
                version_id: "php-a".to_string(),
                version_name: "PHP A".to_string(),
                error_log: None,
            }],
            &[],
            &[],
        );
        assert_eq!(source_ids(&sources), vec!["rt"]);
    }

    #[test]
    fn tail_reads_incrementally_and_keeps_partial_line() {
        let dir = temp_dir("tail");
        let path = dir.join("app.log");
        fs::write(&path, "line 1\nline 2\npart").unwrap();

        let mut tail = LogTail::new(path.clone());
        assert!(tail.poll(READ_CHUNK_BYTES));
        assert_eq!(tail.lines().len(), 2);

        let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(file, "ial line 3").unwrap();
        assert!(tail.poll(READ_CHUNK_BYTES));
        assert_eq!(tail.lines()[2], "partial line 3");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tail_resets_when_file_truncated() {
        let dir = temp_dir("truncate");
        let path = dir.join("app.log");
        fs::write(&path, "aaa\nbbb\n").unwrap();
        let mut tail = LogTail::new(path.clone());
        tail.poll(READ_CHUNK_BYTES);
        assert_eq!(tail.lines().len(), 2);

        fs::write(&path, "ccc\n").unwrap();
        tail.poll(READ_CHUNK_BYTES);
        assert_eq!(tail.lines().len(), 1);
        assert_eq!(tail.lines()[0], "ccc");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tail_reports_missing_file() {
        let mut tail = LogTail::new(PathBuf::from("D:/not-exists/rt.log"));
        assert!(!tail.poll(READ_CHUNK_BYTES));
        assert!(tail.error.is_some());
    }

    #[test]
    fn tail_respects_max_bytes_per_poll() {
        let dir = temp_dir("chunk");
        let path = dir.join("app.log");
        fs::write(&path, "0123456789\n").unwrap();
        let mut tail = LogTail::new(path.clone());
        assert!(tail.poll(5));
        assert!(tail.poll(5));
        assert_eq!(tail.size, 11);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn level_filter_matches_expected_lines() {
        assert!(LevelFilter::Error.matches("2026 [error] open() failed"));
        assert!(!LevelFilter::Error.matches("[notice] start worker"));
        assert!(LevelFilter::Warning.matches("PHP Warning: something"));
        assert!(LevelFilter::Info.matches("[INFO ] 已加载配置文件"));
        assert!(LevelFilter::All.matches("plain access log line"));
    }

    #[test]
    fn filter_lines_applies_keyword_and_level() {
        let lines: VecDeque<String> = [
            "[INFO ] 已启动 Nginx",
            "[ERROR] 启动失败：端口被占用",
            "[WARN ] 端口不一致",
        ]
        .iter()
        .map(|line| line.to_string())
        .collect();

        let all = filter_lines(&lines, "", LevelFilter::All);
        assert_eq!(all.len(), 3);

        let errors = filter_lines(&lines, "", LevelFilter::Error);
        assert_eq!(errors.len(), 1);

        let nginx = filter_lines(&lines, "nginx", LevelFilter::All);
        assert_eq!(nginx.len(), 1);

        let none = filter_lines(&lines, "nginx", LevelFilter::Error);
        assert!(none.is_empty());
    }

    #[test]
    fn format_size_switches_units() {
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(2048), "2.0 KB");
        assert_eq!(format_size(3 * 1024 * 1024), "3.00 MB");
    }
}
