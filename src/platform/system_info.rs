//! 操作系统信息：读取本机系统版本、架构、处理器、内存、显卡与磁盘空间，只读取，不修改任何配置。

use std::path::Path;
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY, REG_SZ, RegCloseKey, RegOpenKeyExW,
    RegQueryValueExW,
};
use windows_sys::Win32::System::SystemInformation::{
    GetNativeSystemInfo, GlobalMemoryStatusEx, MEMORYSTATUSEX, PROCESSOR_ARCHITECTURE_AMD64,
    PROCESSOR_ARCHITECTURE_ARM64, PROCESSOR_ARCHITECTURE_INTEL, SYSTEM_INFO,
};

const CURRENT_VERSION_KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
const CPU_KEY: &str = r"HARDWARE\DESCRIPTION\System\CentralProcessor\0";
const DISPLAY_CLASS_KEY: &str =
    r"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}";
/// Windows 11 的首个正式版本 Build 号；Win10 的 ProductName 在此之后仍写作 Windows 10。
const WINDOWS_11_MIN_BUILD: u32 = 22_000;

/// 操作系统与硬件概况（标签, 值），供设置页右侧卡片展示；本进程内只读取一次。
pub fn rows() -> Vec<(String, String)> {
    static CACHE: OnceLock<Vec<(String, String)>> = OnceLock::new();
    CACHE.get_or_init(build_rows).clone()
}

fn build_rows() -> Vec<(String, String)> {
    let (arch, _processors) = native_info();
    let (name, version) = os_version();
    vec![
        ("操作系统".to_string(), name),
        ("系统版本".to_string(), version),
        ("系统架构".to_string(), arch),
        ("CPU 型号".to_string(), cpu_name()),
        ("物理内存".to_string(), total_memory()),
        ("显卡".to_string(), display_adapter()),
        ("磁盘可用空间".to_string(), disk_space()),
        ("程序目录".to_string(), program_dir()),
    ]
}

fn os_version() -> (String, String) {
    let product = registry_string(CURRENT_VERSION_KEY, "ProductName")
        .unwrap_or_else(|| "Windows".to_string());
    let build = registry_string(CURRENT_VERSION_KEY, "CurrentBuildNumber")
        .and_then(|text| text.trim().parse::<u32>().ok());
    let display = registry_string(CURRENT_VERSION_KEY, "DisplayVersion")
        .or_else(|| registry_string(CURRENT_VERSION_KEY, "ReleaseId"));
    let ubr = registry_dword(CURRENT_VERSION_KEY, "UBR");

    (
        os_display_name(&product, build),
        os_version_text(display.as_deref(), build, ubr),
    )
}

/// 注册表 ProductName 在 Windows 11 上仍然是 Windows 10，按 Build 号纠正。
fn os_display_name(product: &str, build: Option<u32>) -> String {
    let name = product.trim();
    let name = if name.is_empty() { "Windows" } else { name };
    match build {
        Some(build) if build >= WINDOWS_11_MIN_BUILD && name.contains("Windows 10") => {
            name.replace("Windows 10", "Windows 11")
        }
        _ => name.to_string(),
    }
}

fn os_version_text(display: Option<&str>, build: Option<u32>, ubr: Option<u32>) -> String {
    let build_text = build.map(|build| match ubr {
        Some(ubr) if ubr > 0 => format!("Build {build}.{ubr}"),
        _ => format!("Build {build}"),
    });
    match (
        display.map(str::trim).filter(|text| !text.is_empty()),
        build_text,
    ) {
        (Some(display), Some(build)) => format!("{display} · {build}"),
        (Some(display), None) => display.to_string(),
        (None, Some(build)) => build,
        (None, None) => "未知".to_string(),
    }
}

fn cpu_name() -> String {
    registry_string(CPU_KEY, "ProcessorNameString")
        .map(|text| collapse_spaces(&text))
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| "未知".to_string())
}

/// 显卡型号来自显示适配器类键下的 DriverDesc，取第一个已安装的适配器。
fn display_adapter() -> String {
    for index in 0..4 {
        let key = format!(r"{DISPLAY_CLASS_KEY}\{index:04}");
        let Some(name) = registry_string(&key, "DriverDesc") else {
            continue;
        };
        let name = collapse_spaces(&name);
        if !name.is_empty() {
            return name;
        }
    }
    "未知".to_string()
}

fn disk_space() -> String {
    let directory = program_dir();
    let path = crate::platform::wide(&directory);
    let mut free_to_caller: u64 = 0;
    let mut total: u64 = 0;
    let mut free_total: u64 = 0;
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            path.as_ptr(),
            &mut free_to_caller,
            &mut total,
            &mut free_total,
        )
    };
    if ok == 0 {
        return "未知".to_string();
    }
    disk_text(free_to_caller, total)
}

fn disk_text(free: u64, total: u64) -> String {
    if total == 0 {
        return "未知".to_string();
    }
    format!("可用 {} / 共 {}", gigabytes(free), gigabytes(total))
}

fn gigabytes(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
}

fn collapse_spaces(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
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
    gigabytes(status.ullTotalPhys)
}

fn program_dir() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf))
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| "未知".to_string())
}

fn registry_string(key_path: &str, value_name: &str) -> Option<String> {
    let buffer = query_value(key_path, value_name)?;
    let units: Vec<u16> = buffer
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .take_while(|unit| *unit != 0)
        .collect();
    let text = String::from_utf16_lossy(&units).trim().to_string();
    if text.is_empty() { None } else { Some(text) }
}

fn registry_dword(key_path: &str, value_name: &str) -> Option<u32> {
    let buffer = query_value(key_path, value_name)?;
    let bytes: [u8; 4] = buffer.get(..4)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}

fn query_value(key_path: &str, value_name: &str) -> Option<Vec<u8>> {
    let key_path = crate::platform::wide(key_path);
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
        buffer.truncate(size as usize);
        Some(buffer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_cover_os_basics() {
        let rows = rows();
        let labels: Vec<&str> = rows.iter().map(|(label, _)| label.as_str()).collect();
        for expected in [
            "操作系统",
            "系统版本",
            "系统架构",
            "CPU 型号",
            "物理内存",
            "显卡",
            "磁盘可用空间",
            "程序目录",
        ] {
            assert!(labels.contains(&expected), "缺少系统信息项：{expected}");
        }
        assert!(rows.iter().all(|(_, value)| !value.is_empty()));
    }

    #[test]
    fn windows_11_is_detected_by_build_number() {
        assert_eq!(
            os_display_name("Windows 10 Pro", Some(22_631)),
            "Windows 11 Pro"
        );
        assert_eq!(
            os_display_name("Windows 10 Pro", Some(19_045)),
            "Windows 10 Pro"
        );
        assert_eq!(
            os_display_name("Windows 11 Pro", Some(26_100)),
            "Windows 11 Pro"
        );
    }

    #[test]
    fn version_text_combines_display_and_build() {
        assert_eq!(
            os_version_text(Some("24H2"), Some(22_631), Some(4_317)),
            "24H2 · Build 22631.4317"
        );
        assert_eq!(os_version_text(None, Some(19_045), None), "Build 19045");
        assert_eq!(os_version_text(Some("22H2"), None, None), "22H2");
        assert_eq!(os_version_text(None, None, None), "未知");
    }

    #[test]
    fn processor_name_spaces_are_collapsed() {
        assert_eq!(
            collapse_spaces("  Intel(R) Core(TM) i7-12700H   CPU  @ 2.30GHz "),
            "Intel(R) Core(TM) i7-12700H CPU @ 2.30GHz"
        );
    }

    #[test]
    fn disk_text_shows_free_and_total() {
        let gb = 1024u64 * 1024 * 1024;
        assert_eq!(disk_text(120 * gb, 512 * gb), "可用 120.0 GB / 共 512.0 GB");
        assert_eq!(disk_text(0, 0), "未知");
    }
}
