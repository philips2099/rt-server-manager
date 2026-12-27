//! 进程识别与安全控制：所有停止操作都必须先验证进程身份，避免 PID 复用导致误杀。

pub mod ports;

use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, INVALID_HANDLE_VALUE, WAIT_OBJECT_0};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
    QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
};

/// 等待进程句柄需要 SYNCHRONIZE 访问权限，否则 WaitForSingleObject 会直接失败。
const SYNCHRONIZE: u32 = 0x0010_0000;

/// 进程身份：PID 只是线索，必须结合可执行文件路径与创建时间才能确认。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessIdentity {
    pub pid: u32,
    pub image_path: String,
    pub creation_time: u64,
}

impl ProcessIdentity {
    pub fn same_process_as(&self, other: &ProcessIdentity) -> bool {
        self.pid == other.pid
            && self.creation_time == other.creation_time
            && paths_equal(&self.image_path, &other.image_path)
    }

    pub fn executable_name(&self) -> String {
        std::path::Path::new(&self.image_path)
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| self.image_path.clone())
    }

    /// 映像路径是否与给定路径一致（忽略大小写与斜杠方向）。
    ///
    /// 用于识别失效的 PID 文件：PID 可能已被其他程序复用，只有映像路径匹配
    /// 才能确认「该目录的 Nginx 仍在运行」。
    pub fn matches_image(&self, path: &str) -> bool {
        paths_equal(&self.image_path, path)
    }
}

pub fn query_identity(pid: u32) -> Option<ProcessIdentity> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }

        let mut buffer = [0u16; 1024];
        let mut size = buffer.len() as u32;
        let query_ok = QueryFullProcessImageNameW(handle, 0, buffer.as_mut_ptr(), &mut size);

        let mut creation = FILETIME::default();
        let mut exit = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        let times_ok = GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user);

        CloseHandle(handle);

        if query_ok == 0 || times_ok == 0 {
            return None;
        }

        Some(ProcessIdentity {
            pid,
            image_path: String::from_utf16_lossy(&buffer[..size as usize]),
            creation_time: filetime_to_u64(&creation),
        })
    }
}

/// 校验目标 PID 是否仍是记录中的那个进程。
pub fn is_running_as(expected: &ProcessIdentity) -> bool {
    match query_identity(expected.pid) {
        Some(current) => current.same_process_as(expected),
        None => false,
    }
}

/// 在确认身份后终止进程，并等待其退出。
///
/// 返回 `true` 表示确实终止了一个身份匹配的进程；`false` 表示进程已退出
/// 或 PID 已被其他进程复用，此时不会执行任何终止操作。
pub fn terminate_verified(expected: &ProcessIdentity, timeout_ms: u32) -> Result<bool, String> {
    if !is_running_as(expected) {
        // 进程已退出，或 PID 已被其他进程复用：不做任何终止操作。
        return Ok(false);
    }

    unsafe {
        let handle = OpenProcess(
            PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE,
            0,
            expected.pid,
        );
        if handle.is_null() {
            // 句柄打开失败时再确认一次：进程可能刚好已经退出。
            if !is_running_as(expected) {
                return Ok(false);
            }
            return Err(format!(
                "无法打开进程 PID {}：权限不足或进程已退出",
                expected.pid
            ));
        }

        let identity_ok = matches!(
            query_identity(expected.pid),
            Some(current) if current.same_process_as(expected)
        );
        if !identity_ok {
            CloseHandle(handle);
            return Err(format!(
                "PID {} 已不是 RT 启动的进程，已取消停止操作",
                expected.pid
            ));
        }

        let terminated = TerminateProcess(handle, 0);
        let wait_result = if terminated != 0 {
            WaitForSingleObject(handle, timeout_ms)
        } else {
            u32::MAX
        };
        CloseHandle(handle);

        if terminated == 0 {
            return Err(format!("终止进程 PID {} 失败", expected.pid));
        }
        if wait_result != WAIT_OBJECT_0 {
            let reason = std::io::Error::last_os_error();
            return Err(format!(
                "等待进程 PID {} 退出失败（等待结果 {wait_result}，{reason}）",
                expected.pid
            ));
        }
        Ok(true)
    }
}

/// 已被结束的进程信息，用于写入运行日志便于追溯。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KilledProcess {
    pub pid: u32,
    pub exe_name: String,
    pub image_path: String,
}

/// 结束所有指定映像名的进程（不区分大小写），返回实际结束的进程。
///
/// 该函数会作用于系统中所有同名进程（包括不是 RT 启动的实例），
/// 因此调用方必须把结果写入日志，记录 PID 与可执行文件路径。
pub fn kill_by_image_names(names: &[&str]) -> Result<Vec<KilledProcess>, String> {
    let mut targets: Vec<(u32, String)> = Vec::new();
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(format!("枚举进程失败：{}", std::io::Error::last_os_error()));
        }

        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut has_entry = Process32FirstW(snapshot, &mut entry) != 0;
        while has_entry {
            let exe_name = wide_to_string(&entry.szExeFile);
            if names
                .iter()
                .any(|target| target.eq_ignore_ascii_case(&exe_name))
            {
                targets.push((entry.th32ProcessID, exe_name));
            }
            entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            has_entry = Process32NextW(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
    }

    let current_pid = std::process::id();
    let mut killed = Vec::new();
    for (pid, exe_name) in targets {
        if pid == current_pid {
            continue;
        }
        let image_path = query_identity(pid)
            .map(|identity| identity.image_path)
            .unwrap_or_default();
        unsafe {
            let handle = OpenProcess(PROCESS_TERMINATE | SYNCHRONIZE, 0, pid);
            if handle.is_null() {
                // 进程可能刚好退出，或无权限（例如受保护进程）：跳过并继续。
                continue;
            }
            let terminated = TerminateProcess(handle, 0);
            if terminated != 0 {
                WaitForSingleObject(handle, 3_000);
            }
            CloseHandle(handle);
            if terminated != 0 {
                killed.push(KilledProcess {
                    pid,
                    exe_name,
                    image_path,
                });
            }
        }
    }

    Ok(killed)
}

fn wide_to_string(buffer: &[u16]) -> String {
    let end = buffer
        .iter()
        .position(|value| *value == 0)
        .unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..end])
}

fn filetime_to_u64(time: &FILETIME) -> u64 {
    ((time.dwHighDateTime as u64) << 32) | time.dwLowDateTime as u64
}

fn paths_equal(left: &str, right: &str) -> bool {
    left.replace('/', "\\")
        .eq_ignore_ascii_case(&right.replace('/', "\\"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_comparison_uses_pid_time_and_path() {
        let base = ProcessIdentity {
            pid: 100,
            image_path: "C:\\php\\php-cgi.exe".to_string(),
            creation_time: 42,
        };
        let same = ProcessIdentity {
            image_path: "c:/php/php-cgi.exe".to_string(),
            ..base.clone()
        };
        assert!(base.same_process_as(&same));

        let reused = ProcessIdentity {
            creation_time: 43,
            ..base.clone()
        };
        assert!(!base.same_process_as(&reused));

        let other = ProcessIdentity {
            pid: 101,
            ..base.clone()
        };
        assert!(!base.same_process_as(&other));
    }

    #[test]
    fn executable_name_is_extracted() {
        let identity = ProcessIdentity {
            pid: 1,
            image_path: "C:\\php\\php-cgi.exe".to_string(),
            creation_time: 0,
        };
        assert_eq!(identity.executable_name(), "php-cgi.exe");
    }
}
