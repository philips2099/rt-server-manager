//! 操作系统信息：读取本机系统版本、架构、处理器与内存，只读取，不修改任何配置。

use std::path::Path;
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY, REG_SZ, RegCloseKey, RegOpenKeyExW,
    RegQueryValueExW,
};
use windows_sys::Win32::System::SystemInformation::{
    GetNativeSystemInfo, GlobalMemoryStatusEx, MEMORYSTATUSEX, PROCESSOR_ARCHITECTURE_AMD64,
    PROCESSOR_ARCHITECTURE_ARM64, PROCESSOR_ARCHITECTURE_INTEL, SYSTEM_INFO,
};

const CURRENT_VERSION_KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";

/// 操作系统与硬件概况（标签, 值），供设置页右侧卡片展示；本进程内只读取一次。
pub fn rows() -> Vec<(String, String)> {
    static CACHE: OnceLock<Vec<(String, String)>> = OnceLock::new();
    CACHE.get_or_init(build_rows).clone()
}

fn build_rows() -> Vec<(String, String)> {
    let (arch, processors) = native_info();
    let (name, version) = os_version();
    vec![
        ("操作系统".to_string(), name),
        ("系统版本".to_string(), version),
        ("系统架构".to_string(), arch),
        ("逻辑处理器".to_string(), format!("{processors} 个")),
        ("物理内存".to_string(), total_memory()),
        ("程序目录".to_string(), program_dir()),
    ]
}

fn os_version() -> (String, String) {
    let name = registry_string("ProductName").unwrap_or_else(|| "Windows".to_string());
    let display = registry_string("DisplayVersion");
    let build = registry_string("CurrentBuildNumber");
    let version = match (display, build) {
        (Some(display), Some(build)) => format!("{display} · Build {build}"),
        (None, Some(build)) => format!("Build {build}"),
        (Some(display), None) => display,
        (None, None) => "未知".to_string(),
    };
    (name, version)
}

fn registry_string(value_name: &str) -> Option<String> {
    let key_path = crate::platform::wide(CURRENT_VERSION_KEY);
    let value_name = crate::platform::wide(value_name);

    unsafe {
        let mut key: HKEY = std::ptr::null_mut();
        let status = RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            key_path.as_ptr(),
            0,
            KEY_READ | KEY_WOW64_64KEY,
            &mut key,
        );
        if status != ERROR_SUCCESS {
            return None;
        }

        let mut kind = REG_SZ;
        let mut size: u32 = 0;
        let mut status = RegQueryValueExW(
            key,
            value_name.as_ptr(),
            std::ptr::null(),
            &mut kind,
            std::ptr::null_mut(),
            &mut size,
        );
        if status != ERROR_SUCCESS || size == 0 {
            RegCloseKey(key);
            return None;
        }

        let mut buffer = vec![0u8; size as usize];
        status = RegQueryValueExW(
            key,
            value_name.as_ptr(),
            std::ptr::null(),
            &mut kind,
            buffer.as_mut_ptr(),
            &mut size,
        );
        RegCloseKey(key);
        if status != ERROR_SUCCESS {
            return None;
        }

        let units: Vec<u16> = buffer
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .take_while(|unit| *unit != 0)
            .collect();
        let text = String::from_utf16_lossy(&units).trim().to_string();
        if text.is_empty() { None } else { Some(text) }
    }
}

/// 返回（架构文本, 逻辑处理器数量）。
fn native_info() -> (String, u32) {
    let mut info = SYSTEM_INFO::default();
    unsafe { GetNativeSystemInfo(&mut info) };
    // 联合体的第一个字段就是处理器架构，读取时按 u16 解释。
    let arch = unsafe { info.Anonymous.Anonymous.wProcessorArchitecture };
    let label = match arch {
        PROCESSOR_ARCHITECTURE_AMD64 => "x64",
        PROCESSOR_ARCHITECTURE_ARM64 => "ARM64",
        PROCESSOR_ARCHITECTURE_INTEL => "x86",
        _ => "未知",
    };
    (label.to_string(), info.dwNumberOfProcessors)
}

fn total_memory() -> String {
    let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    if unsafe { GlobalMemoryStatusEx(&mut status) } == 0 {
        return "未知".to_string();
    }
    format!(
        "{:.1} GB",
        status.ullTotalPhys as f64 / (1024.0 * 1024.0 * 1024.0)
    )
}

fn program_dir() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf))
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| "未知".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_cover_os_basics() {
        let rows = rows();
        let labels: Vec<&str> = rows.iter().map(|(label, _)| label.as_str()).collect();
        for expected in ["操作系统", "系统版本", "系统架构", "逻辑处理器", "物理内存"]
        {
            assert!(labels.contains(&expected), "缺少系统信息项：{expected}");
        }
        assert!(rows.iter().all(|(_, value)| !value.is_empty()));
    }
}
