//! 端口占用检测：只查询信息，不结束任何占用端口的进程。

use std::thread::sleep;
use std::time::Duration;

use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, MIB_TCPTABLE_OWNER_PID, TCP_TABLE_OWNER_PID_LISTENER,
};

use crate::process;

/// IPv4 地址族常量，避免额外引入 winsock 模块。
const AF_INET: u32 = 2;
const ERROR_SUCCESS: u32 = 0;
const ERROR_INSUFFICIENT_BUFFER: u32 = 122;

/// 监听记录的检测次数与间隔：进程刚被结束时，系统 TCP 表可能短暂保留旧记录。
const LISTEN_CHECK_ATTEMPTS: usize = 10;
const LISTEN_CHECK_INTERVAL: Duration = Duration::from_millis(60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortListener {
    pub pid: u32,
    pub process_name: String,
}

/// 端口当前是否可被 RT 使用。
///
/// 判定依据是「是否已有进程在监听该端口」，而不是一次性独占绑定测试：
/// Windows 上刚结束的进程、已断开的连接会让端口短暂无法独占绑定，但不会阻止
/// 新进程继续监听，直接绑定会误报端口冲突（表现为一键停止后立即启动时某个
/// 步骤失败，再点一次又成功）。短重试用于等待残留监听记录消失。
pub fn check_available(port: u16) -> Result<(), String> {
    for attempt in 0..LISTEN_CHECK_ATTEMPTS {
        if listener_on(port).is_none() {
            return Ok(());
        }
        if attempt + 1 < LISTEN_CHECK_ATTEMPTS {
            sleep(LISTEN_CHECK_INTERVAL);
        }
    }
    Err(describe_conflict(port))
}

/// 查询处于 LISTEN 状态并占用该端口的进程。
pub fn listener_on(port: u16) -> Option<PortListener> {
    unsafe {
        let mut size: u32 = 0;
        let mut result = GetExtendedTcpTable(
            std::ptr::null_mut(),
            &mut size,
            0,
            AF_INET,
            TCP_TABLE_OWNER_PID_LISTENER,
            0,
        );
        if result != ERROR_INSUFFICIENT_BUFFER || size == 0 {
            return None;
        }

        let mut buffer = vec![0u8; size as usize];
        result = GetExtendedTcpTable(
            buffer.as_mut_ptr() as *mut core::ffi::c_void,
            &mut size,
            0,
            AF_INET,
            TCP_TABLE_OWNER_PID_LISTENER,
            0,
        );
        if result != ERROR_SUCCESS {
            return None;
        }

        let table = &*(buffer.as_ptr() as *const MIB_TCPTABLE_OWNER_PID);
        let rows = std::slice::from_raw_parts(table.table.as_ptr(), table.dwNumEntries as usize);

        for row in rows {
            let local_port = ((row.dwLocalPort >> 8) & 0xFF) | ((row.dwLocalPort & 0xFF) << 8);
            if local_port as u16 != port {
                continue;
            }
            let process_name = process::query_identity(row.dwOwningPid)
                .map(|identity| identity.executable_name())
                .unwrap_or_else(|| "未知进程".to_string());
            return Some(PortListener {
                pid: row.dwOwningPid,
                process_name,
            });
        }
    }
    None
}

pub fn describe_conflict(port: u16) -> String {
    match listener_on(port) {
        Some(listener) => format!(
            "端口 {port} 已被 {} (PID {}) 占用，请修改端口或关闭占用程序",
            listener.process_name, listener.pid
        ),
        None => format!("端口 {port} 已被占用，且无法获取占用进程信息"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn free_port_is_available() {
        // 先绑定再释放，获得一个当前较可能空闲的高位端口。
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("绑定临时端口失败");
        let port = listener.local_addr().expect("获取端口失败").port();
        drop(listener);
        assert!(check_available(port).is_ok());
    }

    #[test]
    fn bound_port_is_reported_as_conflict() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("绑定临时端口失败");
        let port = listener.local_addr().expect("获取端口失败").port();
        let result = check_available(port);
        assert!(result.is_err());
        if let Some(found) = listener_on(port) {
            assert_eq!(found.pid, std::process::id());
        }
        drop(listener);
    }
}
