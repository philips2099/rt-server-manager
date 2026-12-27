//! 开机启动：维护当前用户 `Run` 注册表项，指向当前 RtServerManager.exe。

use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey,
    RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW,
};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE_NAME: &str = "RT Server Manager";

/// 按设置启用或关闭开机启动；失败只返回错误，由调用方记录日志。
pub fn set_enabled(enabled: bool) -> Result<(), String> {
    if enabled { install() } else { remove() }
}

/// 启动时同步一次注册表，修正程序被移动后残留的旧路径。
pub fn sync(enabled: bool) {
    if let Err(error) = set_enabled(enabled) {
        crate::logs::warn(format!("同步开机启动设置失败：{error}"));
    }
}

fn install() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|error| format!("无法获取程序路径：{error}"))?;
    let command = format!("\"{}\"", exe.display());
    let mut command_wide: Vec<u16> = command.encode_utf16().collect();
    command_wide.push(0);
    let key_path = crate::platform::wide(RUN_KEY);
    let value_name = crate::platform::wide(VALUE_NAME);

    unsafe {
        let mut key: HKEY = std::ptr::null_mut();
        let status = RegCreateKeyExW(
            HKEY_CURRENT_USER,
            key_path.as_ptr(),
            0,
            std::ptr::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            std::ptr::null(),
            &mut key,
            std::ptr::null_mut(),
        );
        if status != 0 {
            return Err(format!("打开开机启动注册表项失败（错误码 {status}）"));
        }
        let status = RegSetValueExW(
            key,
            value_name.as_ptr(),
            0,
            REG_SZ,
            command_wide.as_ptr().cast::<u8>(),
            (command_wide.len() * std::mem::size_of::<u16>()) as u32,
        );
        RegCloseKey(key);
        if status != 0 {
            return Err(format!("写入开机启动项失败（错误码 {status}）"));
        }
    }
    Ok(())
}

fn remove() -> Result<(), String> {
    let key_path = crate::platform::wide(RUN_KEY);
    let value_name = crate::platform::wide(VALUE_NAME);

    unsafe {
        let mut key: HKEY = std::ptr::null_mut();
        let status = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            key_path.as_ptr(),
            0,
            KEY_SET_VALUE,
            &mut key,
        );
        if status != 0 {
            // 注册表项不存在时视为已关闭。
            return Ok(());
        }
        let status = RegDeleteValueW(key, value_name.as_ptr());
        RegCloseKey(key);
        if status != 0 && status != 2 {
            // 2 = ERROR_FILE_NOT_FOUND：值本来就不存在。
            return Err(format!("删除开机启动项失败（错误码 {status}）"));
        }
    }
    Ok(())
}
