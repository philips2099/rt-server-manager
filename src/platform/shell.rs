//! Windows Shell 集成：目录选择与用默认程序打开文件。

use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows_sys::Win32::System::Ole::CF_UNICODETEXT;
use windows_sys::Win32::UI::Shell::{
    BIF_EDITBOX, BIF_NEWDIALOGSTYLE, BIF_RETURNONLYFSDIRS, BROWSEINFOW, SHBrowseForFolderW,
    SHGetPathFromIDListW, ShellExecuteW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use crate::platform::wide;

/// 原生目录选择对话框，取消时返回 `None`。
pub fn pick_folder(owner: HWND, title: &str) -> Option<PathBuf> {
    let title = wide(title);
    let mut display_name = [0u16; 260];
    let browse = BROWSEINFOW {
        hwndOwner: owner,
        pidlRoot: std::ptr::null_mut(),
        pszDisplayName: display_name.as_mut_ptr(),
        lpszTitle: title.as_ptr(),
        ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE | BIF_EDITBOX,
        lpfn: None,
        lParam: 0,
        iImage: 0,
    };

    unsafe {
        let pidl = SHBrowseForFolderW(&browse);
        if pidl.is_null() {
            return None;
        }
        let mut path_buffer = [0u16; 1024];
        let ok = SHGetPathFromIDListW(pidl, path_buffer.as_mut_ptr());
        CoTaskMemFree(pidl as *const core::ffi::c_void);
        if ok == 0 {
            return None;
        }
        let length = path_buffer.iter().position(|&ch| ch == 0).unwrap_or(0);
        if length == 0 {
            return None;
        }
        Some(PathBuf::from(String::from_utf16_lossy(
            &path_buffer[..length],
        )))
    }
}

/// 用系统默认程序打开文件或目录。
pub fn open_path(path: &Path) -> Result<(), String> {
    open_target(&path.display().to_string())
}

/// 用系统默认浏览器打开网址。
pub fn open_url(url: &str) -> Result<(), String> {
    open_target(url)
}

fn open_target(display: &str) -> Result<(), String> {
    let operation = wide("open");
    let target = wide(display);
    unsafe {
        let result = ShellExecuteW(
            std::ptr::null_mut(),
            operation.as_ptr(),
            target.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        );
        if result as isize > 32 {
            Ok(())
        } else {
            Err(format!(
                "无法打开 {display}（ShellExecute 返回 {}）",
                result as isize
            ))
        }
    }
}

/// 将文本写入剪贴板（CF_UNICODETEXT）。
pub fn copy_text(text: &str) -> Result<(), String> {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = wide.len() * std::mem::size_of::<u16>();

    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return Err("无法打开剪贴板".to_string());
        }
        let _ = EmptyClipboard();
        let handle = GlobalAlloc(GMEM_MOVEABLE, bytes);
        if handle.is_null() {
            CloseClipboard();
            return Err("无法分配剪贴板内存".to_string());
        }
        let pointer = GlobalLock(handle) as *mut u16;
        if pointer.is_null() {
            CloseClipboard();
            return Err("无法锁定剪贴板内存".to_string());
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), pointer, wide.len());
        let _ = GlobalUnlock(handle);
        if SetClipboardData(u32::from(CF_UNICODETEXT), handle).is_null() {
            CloseClipboard();
            return Err("写入剪贴板失败".to_string());
        }
        CloseClipboard();
    }

    Ok(())
}
