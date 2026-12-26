//! 端口占用检测：只查询信息，不结束任何占用端口的进程。

use std::net::TcpListener;

use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, MIB_TCPTABLE_OWNER_PID, TCP_TABLE_OWNER_PID_LISTENER,
};

use crate::process;

/// IPv4 地址族常量，避免额外引入 winsock 模块。
const AF_INET: u32 = 2;
const ERROR_SUCCESS: u32 = 0;
const ERROR_INSUFFICIENT_BUFFER: u32 = 122;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortListener {
    pub pid: u32,
    pub process_name: String,
}

/// 端口当前是否可被 RT 绑定到 127.0.0.1。
pub fn check_available(port: u16) -> Result<(), String> {
    if TcpListener::bind(("127.0.0.1", port)).is_err() {
        return Err(describe_conflict(port));
    }
    if let Some(listener) = listener_on(port) {
        return Err(format!(
            "端口 {port} 已被 {} (PID {}) 占用",
            listener.process_name, listener.pid
        ));
    }
    Ok(())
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
