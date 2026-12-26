//! Windows 系统托盘：图标、提示文本与右键菜单。
//!
//! 托盘只负责界面交互，具体操作由主窗口根据菜单命令执行。

use std::mem::size_of;
use std::ptr;

use windows_sys::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
    Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, HICON, IDI_APPLICATION, LoadIconW,
    MF_SEPARATOR, MF_STRING, PostMessageW, SetForegroundWindow, TPM_BOTTOMALIGN, TPM_LEFTALIGN,
    TPM_RIGHTBUTTON, TrackPopupMenuEx, WM_APP, WM_NULL,
};

use crate::platform::wide;

/// 托盘图标回调消息。
pub const WM_TRAY: u32 = WM_APP + 2;
const WM_LBUTTONDBLCLK: u32 = 0x0203;
const WM_RBUTTONUP: u32 = 0x0205;

pub const CMD_OPEN: usize = 1;
pub const CMD_NGINX_STATUS: usize = 2;
pub const CMD_PHP_STATUS: usize = 3;
pub const CMD_OPEN_SITE: usize = 4;
pub const CMD_START_ALL: usize = 5;
pub const CMD_STOP_ALL: usize = 6;
pub const CMD_RESTART_ALL: usize = 7;
pub const CMD_SETTINGS: usize = 8;
pub const CMD_EXIT: usize = 9;

const TRAY_ICON_ID: u32 = 1;
const TIP_LEN: usize = 128;

/// 注册托盘图标（重复注册会先删除旧图标）。`icon` 为空时回退系统默认图标。
pub fn add(hwnd: HWND, tooltip: &str, icon: HICON) -> Result<(), String> {
    let icon = if icon.is_null() {
        unsafe { LoadIconW(ptr::null_mut(), IDI_APPLICATION) }
    } else {
        icon
    };
    if icon.is_null() {
        return Err("无法加载托盘图标".to_string());
    }

    let mut data = NOTIFYICONDATAW::default();
    data.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    data.hWnd = hwnd;
    data.uID = TRAY_ICON_ID;
    data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    data.uCallbackMessage = WM_TRAY;
    data.hIcon = icon;
    copy_into(data.szTip.as_mut(), tooltip);

    let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &data) };
    if unsafe { Shell_NotifyIconW(NIM_ADD, &data) } == 0 {
        return Err("无法创建托盘图标".to_string());
    }
    Ok(())
}

/// 移除托盘图标。窗口销毁前必须调用，否则会残留图标。
pub fn remove(hwnd: HWND) {
    let mut data = NOTIFYICONDATAW::default();
    data.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    data.hWnd = hwnd;
    data.uID = TRAY_ICON_ID;
    let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &data) };
}

/// 更新托盘提示文本（用于展示服务状态摘要）。
pub fn set_tooltip(hwnd: HWND, tooltip: &str) {
    let mut data = NOTIFYICONDATAW::default();
    data.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    data.hWnd = hwnd;
    data.uID = TRAY_ICON_ID;
    data.uFlags = NIF_TIP;
    copy_into(data.szTip.as_mut(), tooltip);
    let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
}

/// 是否是双击 / 右键抬起事件。
pub fn activation(lparam: LPARAM) -> Option<bool> {
    match lparam as u32 {
        WM_LBUTTONDBLCLK => Some(true),
        WM_RBUTTONUP => Some(false),
        _ => None,
    }
}

/// 弹出托盘菜单。
pub fn show_menu(hwnd: HWND, nginx_state: &str, php_state: &str) {
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }

        append(menu, CMD_OPEN, "打开主界面");
        append(
            menu,
            CMD_NGINX_STATUS,
            &format!("查看 Nginx 状态：{nginx_state}"),
        );
        append(menu, CMD_PHP_STATUS, &format!("查看 PHP 状态：{php_state}"));
        append(menu, CMD_OPEN_SITE, "打开默认网站");
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());
        append(menu, CMD_START_ALL, "一键启动");
        append(menu, CMD_STOP_ALL, "一键停止");
        append(menu, CMD_RESTART_ALL, "一键重启");
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());
        append(menu, CMD_SETTINGS, "设置");
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());
        append(menu, CMD_EXIT, "退出 RT");

        SetForegroundWindow(hwnd);
        let mut point = POINT { x: 0, y: 0 };
        let _ = GetCursorPos(&mut point);
        TrackPopupMenuEx(
            menu,
            TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON,
            point.x,
            point.y,
            hwnd,
            ptr::null(),
        );
        DestroyMenu(menu);
        // 托盘菜单需要一条空消息才能正常关闭。
        PostMessageW(hwnd, WM_NULL, 0 as WPARAM, 0 as LPARAM);
    }
}

fn append(menu: *mut core::ffi::c_void, id: usize, text: &str) {
    let text = wide(text);
    let _ = unsafe { AppendMenuW(menu, MF_STRING, id, text.as_ptr()) };
}

fn copy_into(target: &mut [u16], text: &str) {
    let encoded: Vec<u16> = text.encode_utf16().take(TIP_LEN - 1).collect();
    for (slot, value) in target.iter_mut().zip(encoded) {
        *slot = value;
    }
    if let Some(last) = target.get_mut(TIP_LEN - 1) {
        *last = 0;
    }
}
