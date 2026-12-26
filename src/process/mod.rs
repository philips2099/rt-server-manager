//! 进程识别与安全控制：所有停止操作都必须先验证进程身份，避免 PID 复用导致误杀。

pub mod ports;

use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, WAIT_OBJECT_0};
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
