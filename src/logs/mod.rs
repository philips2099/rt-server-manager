//! RT 自身日志。写入 logs/rt/rt.log，使用本地时间戳，单文件超过上限时轮转为 rt.log.1。

pub mod center;

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use windows_sys::Win32::Foundation::SYSTEMTIME;
use windows_sys::Win32::System::SystemInformation::GetLocalTime;

use crate::core::error::{AppError, AppResult};

/// 单文件大小上限，超过后轮转一次。
pub const MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;

const LOG_FILE_NAME: &str = "rt.log";

struct Logger {
    file: Mutex<File>,
}

static LOGGER: OnceLock<Logger> = OnceLock::new();

/// 初始化日志。重复调用时保持第一个已打开的句柄。
pub fn init(log_dir: &Path) -> AppResult<()> {
    if LOGGER.get().is_some() {
        return Ok(());
    }

    fs::create_dir_all(log_dir)
        .map_err(|error| AppError::io(format!("无法创建日志目录 {}", log_dir.display()), error))?;

    let path = log_dir.join(LOG_FILE_NAME);
    rotate_if_needed(&path)?;

    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|error| AppError::io(format!("无法打开日志文件 {}", path.display()), error))?;

    // set 失败说明已有其他线程完成初始化，可以忽略。
    let _ = LOGGER.set(Logger {
        file: Mutex::new(file),
    });
    Ok(())
}

pub fn info(message: impl AsRef<str>) {
    write_line("INFO ", message.as_ref());
}

pub fn warn(message: impl AsRef<str>) {
    write_line("WARN ", message.as_ref());
}

pub fn error(message: impl AsRef<str>) {
    write_line("ERROR", message.as_ref());
}

fn write_line(level: &str, message: &str) {
    let Some(logger) = LOGGER.get() else {
        return;
    };
    let line = format!("[{}] [{level}] {message}\n", local_timestamp());
    if let Ok(mut file) = logger.file.lock() {
        let _ = file.write_all(line.as_bytes());
        let _ = file.flush();
    }
}

fn rotate_if_needed(path: &Path) -> AppResult<()> {
    let too_large = fs::metadata(path)
        .map(|metadata| metadata.len() >= MAX_LOG_BYTES)
        .unwrap_or(false);
    if !too_large {
        return Ok(());
    }

    let rotated = path.with_file_name(format!("{LOG_FILE_NAME}.1"));
    let _ = fs::remove_file(&rotated);
    fs::rename(path, &rotated)
        .map_err(|error| AppError::io(format!("无法轮转日志文件 {}", path.display()), error))?;
    Ok(())
}

fn local_timestamp() -> String {
    let mut system_time = SYSTEMTIME::default();
    // GetLocalTime 不会失败，也没有错误码需要处理。
    unsafe { GetLocalTime(&mut system_time) };
    format_system_time(&system_time)
}

/// 备份文件名使用的紧凑本地时间戳，例如 `20261226-120830-042`。
pub fn timestamp_compact() -> String {
    let mut system_time = SYSTEMTIME::default();
    unsafe { GetLocalTime(&mut system_time) };
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}-{:03}",
        system_time.wYear,
        system_time.wMonth,
        system_time.wDay,
        system_time.wHour,
        system_time.wMinute,
        system_time.wSecond,
        system_time.wMilliseconds
    )
}

/// 界面展示使用的本地时间，例如 `2026-12-26 12:08:30`。
pub fn timestamp_seconds() -> String {
    let mut system_time = SYSTEMTIME::default();
    unsafe { GetLocalTime(&mut system_time) };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        system_time.wYear,
        system_time.wMonth,
        system_time.wDay,
        system_time.wHour,
        system_time.wMinute,
        system_time.wSecond
    )
}

fn format_system_time(time: &SYSTEMTIME) -> String {
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
        time.wYear,
        time.wMonth,
        time.wDay,
        time.wHour,
        time.wMinute,
        time.wSecond,
        time.wMilliseconds
    )
}

pub fn log_file_path(base_dir: &Path) -> PathBuf {
    base_dir.join("logs").join("rt").join(LOG_FILE_NAME)
}

/// 读取日志文件末尾若干行，用于控制中心展示最近进度。
pub fn tail_lines(base_dir: &Path, max_lines: usize) -> Vec<String> {
    use std::io::{Read, Seek, SeekFrom};

    let path = log_file_path(base_dir);
    let Ok(mut file) = std::fs::File::open(&path) else {
        return Vec::new();
    };
    let length = file.metadata().map(|value| value.len()).unwrap_or(0);
    let read_from = length.saturating_sub(16 * 1024);
    if file.seek(SeekFrom::Start(read_from)).is_err() {
        return Vec::new();
    }
    let mut buffer = Vec::new();
    if file.read_to_end(&mut buffer).is_err() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&buffer);
    let mut lines: Vec<String> = text
        .lines()
        .map(|line| line.trim_end().to_string())
        .filter(|line| !line.is_empty())
        .collect();
    // 从文件中间开始读取时，首行可能被截断。
    if read_from > 0 && !lines.is_empty() {
        lines.remove(0);
    }
    if lines.len() > max_lines {
        lines = lines.split_off(lines.len() - max_lines);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamp_format_is_stable() {
        let time = SYSTEMTIME {
            wYear: 2026,
            wMonth: 3,
            wDayOfWeek: 0,
            wDay: 7,
            wHour: 9,
            wMinute: 5,
            wSecond: 1,
            wMilliseconds: 42,
        };
        assert_eq!(format_system_time(&time), "2026-03-07 09:05:01.042");
    }

    #[test]
    fn log_file_lives_under_logs_rt() {
        assert_eq!(
            log_file_path(Path::new("D:/RT")),
            PathBuf::from("D:/RT/logs/rt/rt.log")
        );
    }
}
