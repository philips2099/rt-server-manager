//! 原生模态对话框：确认、提示、文本输入与 php.ini 常用配置编辑。
//!
//! 使用 Windows 原生 STATIC / EDIT / BUTTON 控件，不使用任何网页技术。

use std::path::Path;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{COLOR_WINDOW, DEFAULT_GUI_FONT, GetStockObject, HBRUSH};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, SetFocus};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, BS_DEFPUSHBUTTON, BS_PUSHBUTTON, CS_HREDRAW, CS_VREDRAW, CreateWindowExW,
    DefWindowProcW, DestroyWindow, DispatchMessageW, ES_AUTOHSCROLL, GWLP_USERDATA, GetMessageW,
    GetWindowLongPtrW, GetWindowRect, GetWindowTextW, IDC_ARROW, IDYES, IsWindow, LoadCursorW,
    MB_ICONERROR, MB_ICONINFORMATION, MB_ICONQUESTION, MB_OK, MB_YESNO, MSG, MessageBoxW,
    RegisterClassW, SW_SHOW, SendMessageW, SetForegroundWindow, SetWindowLongPtrW, ShowWindow,
    TranslateMessage, WM_CLOSE, WM_COMMAND, WM_DESTROY, WM_SETFONT, WNDCLASSW, WS_BORDER,
    WS_CAPTION, WS_CHILD, WS_POPUP, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
};

use crate::php::ini;
use crate::platform::wide;
use crate::ui::scale;

const DIALOG_CLASS: &str = "RTDialogWindowClass";
const ID_OK: i32 = 1;
const ID_CANCEL: i32 = 2;
const EDIT_ID_BASE: i32 = 100;
const COMBO_ID: i32 = 120;

// 组合框（下拉列表）消息与样式。
const CBS_DROPDOWNLIST: u32 = 0x0003;
const WS_VSCROLL: u32 = 0x0020_0000;
const CB_ADDSTRING: u32 = 0x0143;
const CB_SETITEMDATA: u32 = 0x0151;
const CB_SETCURSEL: u32 = 0x014E;
const CB_GETCURSEL: u32 = 0x0147;
const CB_GETITEMDATA: u32 = 0x0150;

static CLASS_READY: AtomicBool = AtomicBool::new(false);

struct DialogState {
    owner: HWND,
    edits: Vec<isize>,
    combo: isize,
    combo_values: Vec<Option<String>>,
    result: Option<Vec<String>>,
    combo_result: Option<Option<String>>,
}

pub fn confirm(owner: HWND, title: &str, text: &str) -> bool {
    let title = wide(title);
    let text = wide(text);
    unsafe {
        MessageBoxW(
            owner,
            text.as_ptr(),
            title.as_ptr(),
            MB_YESNO | MB_ICONQUESTION,
        ) == IDYES
    }
}

pub fn info(owner: HWND, title: &str, text: &str) {
    let title = wide(title);
    let text = wide(text);
    unsafe {
        MessageBoxW(
            owner,
            text.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONINFORMATION,
        );
    }
}

pub fn error(owner: HWND, title: &str, text: &str) {
    let title = wide(title);
    let text = wide(text);
    unsafe {
        MessageBoxW(owner, text.as_ptr(), title.as_ptr(), MB_OK | MB_ICONERROR);
    }
}

/// 单行文本输入框，取消时返回 `None`。
pub fn prompt(owner: HWND, title: &str, label: &str, initial: &str) -> Option<String> {
    let dpi = dpi_of(owner);
    let client_width = 460;
    let (dialog, state_ptr) = create_dialog(owner, title, client_width, 176)?;

    let padding = scale(16, dpi);
    let content_width = scale(client_width, dpi) - padding * 2;
    add_control(
        dialog,
        "STATIC",
        label,
        WS_CHILD | WS_VISIBLE,
        padding,
        scale(16, dpi),
        content_width,
        scale(20, dpi),
        0,
    );
    let edit = add_control(
        dialog,
        "EDIT",
        initial,
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | ES_AUTOHSCROLL as u32,
        padding,
        scale(44, dpi),
        content_width,
        scale(28, dpi),
        EDIT_ID_BASE,
    );

    let button_width = scale(88, dpi);
    let button_height = scale(30, dpi);
    let button_top = scale(96, dpi);
    let cancel_left = scale(client_width, dpi) - padding - button_width;
    let ok_left = cancel_left - button_width - scale(8, dpi);
    add_control(
        dialog,
        "BUTTON",
        "确定",
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_DEFPUSHBUTTON as u32,
        ok_left,
        button_top,
        button_width,
        button_height,
        ID_OK,
    );
    add_control(
        dialog,
        "BUTTON",
        "取消",
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON as u32,
        cancel_left,
        button_top,
        button_width,
        button_height,
        ID_CANCEL,
    );

    unsafe {
        if !edit.is_null() {
            (*state_ptr).edits.push(edit as isize);
            SetFocus(edit);
        }
    }

    run_modal(dialog, owner);
    let state = unsafe { Box::from_raw(state_ptr) };
    state.result.and_then(|values| values.into_iter().next())
}

/// 网站表单：文本字段 + PHP 版本下拉列表。
///
/// `php_options` 为（显示文本，PHP 版本 id）列表，id 为 `None` 表示纯静态；
/// 返回文本字段值与选中的 PHP 版本 id。
pub fn edit_site_form(
    owner: HWND,
    title: &str,
    fields: &[(&str, &str)],
    php_label: &str,
    php_options: &[(String, Option<String>)],
    php_selected: Option<&str>,
) -> Option<(Vec<String>, Option<String>)> {
    if fields.is_empty() || php_options.is_empty() {
        return None;
    }
    let dpi = dpi_of(owner);
    let client_width = 660;
    let row_height = 34;
    // 下拉展开的高度单独预留，避免列表盖住确定 / 取消按钮。
    let combo_height = 24 + php_options.len().min(8) as i32 * 24 + 8;
    let client_height = 16 + fields.len() as i32 * row_height + combo_height + 12 + 30 + 16;
    let (dialog, state_ptr) = create_dialog(owner, title, client_width, client_height)?;

    let padding = scale(16, dpi);
    let label_width = scale(190, dpi);
    let edit_left = padding + label_width + scale(8, dpi);
    let edit_width = scale(client_width, dpi) - edit_left - padding;
    let line_height = scale(24, dpi);

    for (index, (label, value)) in fields.iter().enumerate() {
        let top = scale(16 + index as i32 * row_height, dpi);
        add_control(
            dialog,
            "STATIC",
            label,
            WS_CHILD | WS_VISIBLE,
            padding,
            top + scale(4, dpi),
            label_width,
            scale(20, dpi),
            0,
        );
        let edit = add_control(
            dialog,
            "EDIT",
            value,
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | ES_AUTOHSCROLL as u32,
            edit_left,
            top,
            edit_width,
            line_height,
            EDIT_ID_BASE + index as i32,
        );
        unsafe {
            if !edit.is_null() {
                (*state_ptr).edits.push(edit as isize);
            }
        }
    }

    let top = scale(16 + fields.len() as i32 * row_height, dpi);
    add_control(
        dialog,
        "STATIC",
        php_label,
        WS_CHILD | WS_VISIBLE,
        padding,
        top + scale(4, dpi),
        label_width,
        scale(20, dpi),
        0,
    );
    // 组合框高度包含下拉列表展开区域，折叠时只显示当前选项。
    let combo = add_control(
        dialog,
        "COMBOBOX",
        "",
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_VSCROLL | CBS_DROPDOWNLIST,
        edit_left,
        top,
        edit_width,
        scale(combo_height, dpi),
        COMBO_ID,
    );

    let mut selected_index = 0;
    unsafe {
        (*state_ptr).combo = combo as isize;
        (*state_ptr).combo_values = php_options
            .iter()
            .map(|(_, id)| id.clone())
            .collect::<Vec<_>>();
        for (index, (label, _)) in php_options.iter().enumerate() {
            let label = wide(label);
            let item = SendMessageW(combo, CB_ADDSTRING, 0, label.as_ptr() as isize);
            if item >= 0 {
                SendMessageW(combo, CB_SETITEMDATA, item as usize, index as isize);
            }
        }
        if let Some(current) = php_selected {
            if let Some(found) = php_options
                .iter()
                .position(|(_, id)| id.as_deref() == Some(current))
            {
                selected_index = found;
            }
        }
        SendMessageW(combo, CB_SETCURSEL, selected_index, 0);
    }

    let button_width = scale(88, dpi);
    let button_height = scale(30, dpi);
    let button_top = scale(
        16 + fields.len() as i32 * row_height + combo_height + 12,
        dpi,
    );
    let cancel_left = scale(client_width, dpi) - padding - button_width;
    let ok_left = cancel_left - button_width - scale(8, dpi);
    add_control(
        dialog,
        "BUTTON",
        "确定",
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_DEFPUSHBUTTON as u32,
        ok_left,
        button_top,
        button_width,
        button_height,
        ID_OK,
    );
    add_control(
        dialog,
        "BUTTON",
        "取消",
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON as u32,
        cancel_left,
        button_top,
        button_width,
        button_height,
        ID_CANCEL,
    );

    unsafe {
        if let Some(&first) = (*state_ptr).edits.first() {
            SetFocus(first as HWND);
        }
    }

    run_modal(dialog, owner);
    let state = unsafe { Box::from_raw(state_ptr) };
    let values = state.result?;
    let php = state.combo_result.unwrap_or(None);
    Some((values, php))
}

/// php.ini 常用配置编辑。返回发生变化的 (键, 新值)；取消时返回 `None`。
pub fn edit_ini(owner: HWND, path: &Path) -> Option<Vec<(String, String)>> {
    let document = match ini::load(path) {
        Ok(document) => document,
        Err(error) => {
            self::error(owner, "无法读取 php.ini", &error.to_string());
            return None;
        }
    };
    let entries = document.editable_values();

    let dpi = dpi_of(owner);
    let client_width = 700;
    let row_height = 32;
    let rows = entries.len() as i32;
    let client_height = 16 + rows * row_height + 12 + 30 + 16;
    let (dialog, state_ptr) =
        create_dialog(owner, "php.ini 常用配置", client_width, client_height)?;

    let padding = scale(16, dpi);
    let label_width = scale(200, dpi);
    let edit_left = padding + label_width + scale(8, dpi);
    let edit_width = scale(client_width, dpi) - edit_left - padding;
    let line_height = scale(22, dpi);

    for (index, (_, label, value)) in entries.iter().enumerate() {
        let top = scale(16 + index as i32 * row_height, dpi);
        add_control(
            dialog,
            "STATIC",
            label,
            WS_CHILD | WS_VISIBLE,
            padding,
            top + scale(3, dpi),
            label_width,
            scale(20, dpi),
            0,
        );
        let edit = add_control(
            dialog,
            "EDIT",
            value,
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | ES_AUTOHSCROLL as u32,
            edit_left,
            top,
            edit_width,
            line_height,
            EDIT_ID_BASE + index as i32,
        );
        unsafe {
            if !edit.is_null() {
                (*state_ptr).edits.push(edit as isize);
            }
        }
    }

    let button_width = scale(88, dpi);
    let button_height = scale(30, dpi);
    let button_top = scale(16 + rows * row_height + 12, dpi);
    let cancel_left = scale(client_width, dpi) - padding - button_width;
    let ok_left = cancel_left - button_width - scale(8, dpi);
    add_control(
        dialog,
        "BUTTON",
        "确定",
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_DEFPUSHBUTTON as u32,
        ok_left,
        button_top,
        button_width,
        button_height,
        ID_OK,
    );
    add_control(
        dialog,
        "BUTTON",
        "取消",
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON as u32,
        cancel_left,
        button_top,
        button_width,
        button_height,
        ID_CANCEL,
    );

    unsafe {
        if let Some(&first) = (*state_ptr).edits.first() {
            SetFocus(first as HWND);
        }
    }

    run_modal(dialog, owner);
    let state = unsafe { Box::from_raw(state_ptr) };
    let values = state.result?;

    let mut changed = Vec::new();
    for (index, value) in values.into_iter().enumerate() {
        if let Some((key, _, current)) = entries.get(index) {
            if value.trim() != current.trim() {
                changed.push((key.to_string(), value));
            }
        }
    }
    Some(changed)
}

fn dpi_of(owner: HWND) -> u32 {
    let dpi = unsafe { GetDpiForWindow(owner) };
    dpi.max(96)
}

fn create_dialog(
    owner: HWND,
    title: &str,
    client_width: i32,
    client_height: i32,
) -> Option<(HWND, *mut DialogState)> {
    ensure_class();
    let dpi = dpi_of(owner);
    let style = WS_POPUP | WS_CAPTION | WS_SYSMENU;

    let mut frame = RECT {
        left: 0,
        top: 0,
        right: scale(client_width, dpi),
        bottom: scale(client_height, dpi),
    };
    unsafe {
        AdjustWindowRectEx(&mut frame, style, 0, 0);
    }
    let width = frame.right - frame.left;
    let height = frame.bottom - frame.top;

    let mut owner_rect = RECT::default();
    unsafe {
        GetWindowRect(owner, &mut owner_rect);
    }
    let x = owner_rect.left + ((owner_rect.right - owner_rect.left) - width) / 2;
    let y = owner_rect.top + ((owner_rect.bottom - owner_rect.top) - height) / 2;

    let class_name = wide(DIALOG_CLASS);
    let title_wide = wide(title);
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class_name.as_ptr(),
            title_wide.as_ptr(),
            style,
            x,
            y,
            width,
            height,
            owner,
            ptr::null_mut(),
            GetModuleHandleW(ptr::null()),
            ptr::null(),
        )
    };
    if hwnd.is_null() {
        return None;
    }

    let state_ptr = Box::into_raw(Box::new(DialogState {
        owner,
        edits: Vec::new(),
        combo: 0,
        combo_values: Vec::new(),
        result: None,
        combo_result: None,
    }));
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
    }
    Some((hwnd, state_ptr))
}

fn add_control(
    parent: HWND,
    class: &str,
    text: &str,
    style: u32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    id: i32,
) -> HWND {
    let class_name = wide(class);
    let text = wide(text);
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class_name.as_ptr(),
            text.as_ptr(),
            style,
            x,
            y,
            width,
            height,
            parent,
            id as usize as *mut core::ffi::c_void,
            GetModuleHandleW(ptr::null()),
            ptr::null(),
        )
    };
    if !hwnd.is_null() {
        unsafe {
            SendMessageW(
                hwnd,
                WM_SETFONT,
                GetStockObject(DEFAULT_GUI_FONT) as usize,
                1,
            );
        }
    }
    hwnd
}

fn run_modal(dialog: HWND, owner: HWND) {
    unsafe {
        EnableWindow(owner, 0);
        ShowWindow(dialog, SW_SHOW);
        let mut message = MSG::default();
        while IsWindow(dialog) != 0 {
            let result = GetMessageW(&mut message, ptr::null_mut(), 0, 0);
            if result == 0 || result == -1 {
                break;
            }
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

fn ensure_class() {
    if CLASS_READY.swap(true, Ordering::SeqCst) {
        return;
    }
    let class_name = wide(DIALOG_CLASS);
    let class = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(dialog_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: unsafe { GetModuleHandleW(ptr::null()) },
        hIcon: ptr::null_mut(),
        hCursor: unsafe { LoadCursorW(ptr::null_mut(), IDC_ARROW) },
        hbrBackground: (COLOR_WINDOW as usize + 1) as HBRUSH,
        lpszMenuName: ptr::null(),
        lpszClassName: class_name.as_ptr(),
    };
    unsafe {
        RegisterClassW(&class);
    }
}

unsafe fn state_of(hwnd: HWND) -> *mut DialogState {
    unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut DialogState }
}

fn read_control_text(hwnd: HWND) -> String {
    let mut buffer = [0u16; 4096];
    let length = unsafe { GetWindowTextW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32) };
    if length <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buffer[..length as usize])
}

unsafe extern "system" fn dialog_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_COMMAND => {
            let id = (wparam & 0xFFFF) as i32;
            if id == ID_OK {
                let state = unsafe { state_of(hwnd) };
                if !state.is_null() {
                    let mut values = Vec::new();
                    for edit in unsafe { &(*state).edits } {
                        values.push(read_control_text(*edit as HWND));
                    }
                    unsafe {
                        (*state).result = Some(values);
                        if (*state).combo != 0 {
                            let combo = (*state).combo as HWND;
                            let selected = SendMessageW(combo, CB_GETCURSEL, 0, 0);
                            let chosen = if selected >= 0 {
                                let index =
                                    SendMessageW(combo, CB_GETITEMDATA, selected as usize, 0);
                                let options = &(*state).combo_values;
                                options.get(index as usize).cloned().unwrap_or(None)
                            } else {
                                None
                            };
                            (*state).combo_result = Some(chosen);
                        }
                    }
                }
                unsafe {
                    DestroyWindow(hwnd);
                }
            } else if id == ID_CANCEL {
                unsafe {
                    DestroyWindow(hwnd);
                }
            }
            0
        }
        WM_CLOSE => {
            unsafe {
                DestroyWindow(hwnd);
            }
            0
        }
        WM_DESTROY => {
            let state = unsafe { state_of(hwnd) };
            if !state.is_null() {
                let owner = unsafe { (*state).owner };
                unsafe {
                    EnableWindow(owner, 1);
                    SetForegroundWindow(owner);
                }
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}
