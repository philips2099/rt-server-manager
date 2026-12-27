//! WinHTTP 下载：支持 https 与自动重定向，按字节回报进度。
//!
//! 只用于获取官方 zip 安装包；失败时不保留半包文件。

use std::ffi::c_void;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{ERROR_SUCCESS, GetLastError};
use windows_sys::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_QUERY_CONTENT_LENGTH,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_FLAG_NUMBER64, WINHTTP_QUERY_STATUS_CODE,
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders,
    WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts,
};

use crate::platform::wide;

/// 进度上报的最小间隔，避免下载时消息队列被进度消息淹没。
const REPORT_INTERVAL: Duration = Duration::from_millis(120);
/// 单次读取的缓冲区大小。
const BUFFER_SIZE: usize = 64 * 1024;

struct Handle(*mut c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                WinHttpCloseHandle(self.0);
            }
        }
    }
}

struct Target {
    secure: bool,
    host: String,
    port: u16,
    path: String,
}

/// 下载 `url` 到 `dest`，每收到一段数据调用一次 `on_progress(已下载, 总长度)`。
///
/// 返回最终写入的字节数；任何失败都会删除未完成的 `dest`。
pub fn fetch(url: &str, dest: &Path, on_progress: &mut dyn FnMut(u64, u64)) -> Result<u64, String> {
    match download(url, dest, on_progress) {
        Ok(size) => Ok(size),
        Err(error) => {
            let _ = std::fs::remove_file(dest);
            Err(error)
        }
    }
}

fn download(url: &str, dest: &Path, on_progress: &mut dyn FnMut(u64, u64)) -> Result<u64, String> {
    let target = parse_url(url)?;

    let agent = wide(concat!("RTSM/", env!("CARGO_PKG_VERSION")));
    let session = Handle(unsafe {
        WinHttpOpen(
            agent.as_ptr(),
            WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
            std::ptr::null(),
            std::ptr::null(),
            0,
        )
    });
    if session.0.is_null() {
        return Err(last_error("无法初始化 WinHTTP 会话"));
    }
    unsafe {
        WinHttpSetTimeouts(session.0, 15_000, 20_000, 30_000, 60_000);
    }

    let host = wide(&target.host);
    let connect = Handle(unsafe { WinHttpConnect(session.0, host.as_ptr(), target.port, 0) });
    if connect.0.is_null() {
        return Err(last_error(&format!("无法连接 {}", target.host)));
    }

    let verb = wide("GET");
    let path = wide(&target.path);
    let flags = if target.secure {
        WINHTTP_FLAG_SECURE
    } else {
        0
    };
    let request = Handle(unsafe {
        WinHttpOpenRequest(
            connect.0,
            verb.as_ptr(),
            path.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            flags,
        )
    });
    if request.0.is_null() {
        return Err(last_error("无法创建下载请求"));
    }

    let sent =
        unsafe { WinHttpSendRequest(request.0, std::ptr::null(), 0, std::ptr::null(), 0, 0, 0) };
    if sent == 0 {
        return Err(last_error("下载请求发送失败"));
    }
    if unsafe { WinHttpReceiveResponse(request.0, std::ptr::null_mut()) } == 0 {
        return Err(last_error("没有收到下载响应"));
    }

    let status = query_status(request.0)?;
    if status != 200 {
        return Err(format!("服务器返回 HTTP {status}：{url}"));
    }
    let total = query_content_length(request.0);

    let file = File::create(dest)
        .map_err(|error| format!("无法创建临时文件 {}：{error}", dest.display()))?;
    let mut writer = BufWriter::new(file);
    let mut buffer = vec![0u8; BUFFER_SIZE];
    let mut received: u64 = 0;
    let mut last_report = Instant::now();
    on_progress(0, total);

    loop {
        let mut read: u32 = 0;
        let ok = unsafe {
            WinHttpReadData(
                request.0,
                buffer.as_mut_ptr() as *mut c_void,
                buffer.len() as u32,
                &mut read,
            )
        };
        if ok == 0 {
            return Err(last_error("读取下载数据失败"));
        }
        if read == 0 {
            break;
        }
        writer
            .write_all(&buffer[..read as usize])
            .map_err(|error| format!("写入临时文件失败：{error}"))?;
        received += u64::from(read);
        if last_report.elapsed() >= REPORT_INTERVAL {
            on_progress(received, total);
            last_report = Instant::now();
        }
    }
    writer
        .flush()
        .map_err(|error| format!("写入临时文件失败：{error}"))?;
    on_progress(received, total);

    if received == 0 {
        return Err(format!("下载内容为空：{url}"));
    }
    Ok(received)
}

fn query_status(request: *mut c_void) -> Result<u32, String> {
    let mut status: u32 = 0;
    let mut length = std::mem::size_of::<u32>() as u32;
    let ok = unsafe {
        WinHttpQueryHeaders(
            request,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            std::ptr::null(),
            &mut status as *mut u32 as *mut c_void,
            &mut length,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(last_error("无法读取 HTTP 状态码"));
    }
    Ok(status)
}

/// 读取 Content-Length；服务器未提供时返回 0，界面按不确定进度显示。
fn query_content_length(request: *mut c_void) -> u64 {
    let mut total: u64 = 0;
    let mut length = std::mem::size_of::<u64>() as u32;
    let ok = unsafe {
        WinHttpQueryHeaders(
            request,
            WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER64,
            std::ptr::null(),
            &mut total as *mut u64 as *mut c_void,
            &mut length,
            std::ptr::null_mut(),
        )
    };
    if ok != 0 {
        return total;
    }

    let mut short: u32 = 0;
    let mut short_length = std::mem::size_of::<u32>() as u32;
    let ok = unsafe {
        WinHttpQueryHeaders(
            request,
            WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER,
            std::ptr::null(),
            &mut short as *mut u32 as *mut c_void,
            &mut short_length,
            std::ptr::null_mut(),
        )
    };
    if ok != 0 { u64::from(short) } else { 0 }
}

fn last_error(context: &str) -> String {
    let code = unsafe { GetLastError() };
    if code == ERROR_SUCCESS {
        context.to_string()
    } else {
        format!("{context}（Win32 错误 {code}）")
    }
}

fn parse_url(url: &str) -> Result<Target, String> {
    let (scheme, rest) = url
        .split_once("://")
        .ok_or_else(|| format!("下载地址缺少协议：{url}"))?;
    let secure = match scheme.to_ascii_lowercase().as_str() {
        "https" => true,
        "http" => false,
        other => return Err(format!("不支持的下载协议：{other}")),
    };

    let (authority, path) = match rest.find('/') {
        Some(index) => (&rest[..index], &rest[index..]),
        None => (rest, "/"),
    };
    // 地址中若包含 user@host，只保留主机部分。
    let authority = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) => {
            let port = port
                .parse::<u16>()
                .map_err(|_| format!("下载地址端口无效：{url}"))?;
            (host, port)
        }
        None => (authority, if secure { 443 } else { 80 }),
    };
    if host.is_empty() {
        return Err(format!("下载地址缺少主机名：{url}"));
    }

    Ok(Target {
        secure,
        host: host.to_string(),
        port,
        path: if path.is_empty() {
            "/".to_string()
        } else {
            path.to_string()
        },
    })
}

/// 从下载地址推断保存文件名，非法字符替换为下划线。
pub fn zip_file_name(url: &str, fallback: &str) -> String {
    let without_query = url.split(['?', '#']).next().unwrap_or(url);
    let name = without_query
        .rsplit('/')
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or(fallback);
    let mut cleaned: String = name
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_') {
                ch
            } else {
                '_'
            }
        })
        .collect();
    if !cleaned.to_ascii_lowercase().ends_with(".zip") {
        cleaned.push_str(".zip");
    }
    if cleaned.starts_with('.') {
        cleaned.insert_str(0, "soft");
    }
    cleaned
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_https_url() {
        let target = parse_url("https://nginx.org/download/nginx-1.30.9.zip").unwrap();
        assert!(target.secure);
        assert_eq!(target.host, "nginx.org");
        assert_eq!(target.port, 443);
        assert_eq!(target.path, "/download/nginx-1.30.9.zip");
    }

    #[test]
    fn parses_http_url_with_port() {
        let target = parse_url("http://127.0.0.1:8080/pkg.zip").unwrap();
        assert!(!target.secure);
        assert_eq!(target.host, "127.0.0.1");
        assert_eq!(target.port, 8080);
        assert_eq!(target.path, "/pkg.zip");
    }

    #[test]
    fn rejects_unknown_scheme() {
        assert!(parse_url("ftp://example.com/a.zip").is_err());
        assert!(parse_url("nginx-1.30.9.zip").is_err());
    }

    #[test]
    fn derives_safe_file_names() {
        assert_eq!(
            zip_file_name("https://nginx.org/download/nginx-1.30.9.zip", "x"),
            "nginx-1.30.9.zip"
        );
        assert_eq!(
            zip_file_name("https://example.com/a.zip?token=1", "x"),
            "a.zip"
        );
        assert_eq!(
            zip_file_name("https://example.com/", "php8.4"),
            "php8.4.zip"
        );
    }

    /// 联网冒烟测试（需要网络）：`cargo test -- --ignored winhttp_download_smoke`。
    #[test]
    #[ignore]
    fn winhttp_download_smoke() {
        let dest = std::env::temp_dir().join("rtsm-soft-download-smoke.zip");
        let _ = std::fs::remove_file(&dest);
        let mut reports = 0;
        let size = fetch(
            "https://nginx.org/download/nginx-1.30.9.zip",
            &dest,
            &mut |_, _| reports += 1,
        )
        .expect("下载失败");
        assert!(size > 1_000_000);
        assert!(reports > 0);
        assert_eq!(
            std::fs::metadata(&dest).map(|meta| meta.len()).unwrap_or(0),
            size
        );

        // 真实 nginx 压缩包内含唯一顶层目录，应解压为 nginx/nginx-1.30.9/nginx.exe。
        let root = std::env::temp_dir().join("rtsm-soft-download-smoke");
        let _ = std::fs::remove_dir_all(&root);
        let installed = crate::soft::install::extract(&dest, &root.join("nginx"), "nginx1.30.9")
            .expect("解压失败");
        assert!(installed.join("nginx.exe").is_file());
        assert_eq!(
            installed
                .file_name()
                .map(|name| name.to_string_lossy().to_string()),
            Some("nginx-1.30.9".to_string())
        );
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_file(&dest);
    }
}
