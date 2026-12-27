//! 原生模态对话框：确认、提示、文本输入与 php.ini 常用配置编辑。
//!
//! 使用 Windows 原生 STATIC / EDIT / BUTTON 控件，不使用任何网页技术。

use std::path::Path;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, COLOR_WINDOW, DEFAULT_GUI_FONT, DT_CALCRECT, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT,
    DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, DrawTextW, EndPaint, GetDC,
    GetStockObject, HBRUSH, HDC, HFONT, HGDIOBJ, InvalidateRect, PAINTSTRUCT, ReleaseDC,
    SelectObject, UpdateWindow,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE, VK_RETURN,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, BS_DEFPUSHBUTTON, BS_PUSHBUTTON, CS_HREDRAW, CS_VREDRAW, CreateWindowExW,
    DefWindowProcW, DestroyWindow, DispatchMessageW, ES_AUTOHSCROLL, GWLP_USERDATA, GetClientRect,
    GetMessageW, GetWindowLongPtrW, GetWindowRect, GetWindowTextW, IDC_ARROW, IsWindow,
    LoadCursorW, MSG, RegisterClassW, SW_SHOW, SendMessageW, SetForegroundWindow,
    SetWindowLongPtrW, ShowWindow, TranslateMessage, WM_CLOSE, WM_COMMAND, WM_DESTROY,
    WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_PAINT, WM_SETFONT, WNDCLASSW,
    WS_BORDER, WS_CAPTION, WS_CHILD, WS_EX_TOOLWINDOW, WS_POPUP, WS_SYSMENU, WS_TABSTOP,
    WS_VISIBLE,
};

use crate::php::ini;
use crate::platform::wide;
use crate::ui::theme::{self, Theme};
use crate::ui::{FontSet, controls, scale};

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
    ask(owner, title, text, ModalKind::Question)
}

/// 停止服务、删除站点 / 版本、恢复备份等不可撤销操作使用的确认框：
/// 主按钮使用警示色，避免与普通确认混淆。
pub fn confirm_danger(owner: HWND, title: &str, text: &str) -> bool {
    ask(owner, title, text, ModalKind::Danger)
}

pub fn info(owner: HWND, title: &str, text: &str) {
    ask(owner, title, text, ModalKind::Info);
}

pub fn error(owner: HWND, title: &str, text: &str) {
    ask(owner, title, text, ModalKind::Error);
}

/// 自绘模态框：圆角卡片 + 标题 + 自动换行正文 + 主 / 次按钮，与主题配色一致。
fn ask(owner: HWND, title: &str, text: &str, kind: ModalKind) -> bool {
    let Some((dialog, state_ptr)) = create_modal(owner, title, text, kind) else {
        return false;
    };
    // 自绘模态框本身持有焦点，回车 / Esc 直接生效。
    run_modal(dialog, owner, dialog);
    // 状态在窗口销毁后取回，随 Box 释放同时释放字体句柄。
    let state = unsafe { Box::from_raw(state_ptr) };
    state.result
}

/// 自绘模态框的语义：决定标题圆点与主按钮配色。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ModalKind {
    Question,
    Danger,
    Info,
    Error,
}

impl ModalKind {
    fn confirm(self) -> bool {
        matches!(self, ModalKind::Question | ModalKind::Danger)
    }
}

struct ModalState {
    owner: HWND,
    title: String,
    text: String,
    kind: ModalKind,
    hover: Option<usize>,
    result: bool,
    dpi: u32,
    fonts: FontSet,
    tracking: bool,
}

impl Drop for ModalState {
    fn drop(&mut self) {
        self.fonts.release();
    }
}

const MODAL_CLASS: &str = "RTModalWindowClass";
/// 自绘对话框的客户区宽度（96 DPI）。
const MODAL_WIDTH: i32 = 420;

fn create_modal(
    owner: HWND,
    title: &str,
    text: &str,
    kind: ModalKind,
) -> Option<(HWND, *mut ModalState)> {
    ensure_modal_class();
    let dpi = dpi_of(owner);
    let fonts = FontSet::create(dpi);
    let padding = scale(22, dpi);
    let width = scale(MODAL_WIDTH, dpi);
    let title_height = scale(26, dpi);
    let text_width = (width - padding * 2).max(scale(120, dpi));

    // 先用 owner 的 DC 量出换行后的正文高度，再按内容创建窗口。
    let text_height = unsafe {
        let hdc = GetDC(owner);
        let height = if hdc.is_null() {
            0
        } else {
            let height = measure_wrapped(hdc, text, fonts.body(), text_width);
            ReleaseDC(owner, hdc);
            height
        };
        height
    }
    .max(scale(20, dpi));

    let button_height = scale(32, dpi);
    let height = padding
        + title_height
        + scale(10, dpi)
        + text_height
        + scale(20, dpi)
        + button_height
        + scale(20, dpi);

    let mut owner_rect = RECT::default();
    unsafe {
        GetWindowRect(owner, &mut owner_rect);
    }
    let x = owner_rect.left + ((owner_rect.right - owner_rect.left) - width) / 2;
    let y = owner_rect.top + ((owner_rect.bottom - owner_rect.top) - height) / 2;

    let class_name = wide(MODAL_CLASS);
    let title_wide = wide(title);
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class_name.as_ptr(),
            title_wide.as_ptr(),
            WS_POPUP,
            x.max(0),
            y.max(0),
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

    let state_ptr = Box::into_raw(Box::new(ModalState {
        owner,
        title: title.to_string(),
        text: text.to_string(),
        kind,
        hover: None,
        result: false,
        dpi,
        fonts,
        tracking: false,
    }));
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
    }
    Some((hwnd, state_ptr))
}

fn measure_wrapped(hdc: HDC, text: &str, font: HFONT, width: i32) -> i32 {
    let text = wide(text);
    let mut area = RECT {
        left: 0,
        top: 0,
        right: width,
        bottom: 0,
    };
    unsafe {
        let old_font = SelectObject(hdc, font as HGDIOBJ);
        DrawTextW(
            hdc,
            text.as_ptr(),
            -1,
            &mut area,
            DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX,
        );
        if !old_font.is_null() {
            SelectObject(hdc, old_font);
        }
    }
    area.bottom - area.top
}

/// 主按钮在右、次按钮在左；单按钮（提示 / 错误）只使用主按钮位置。
fn modal_buttons(width: i32, height: i32, dpi: u32) -> [RECT; 2] {
    let button_width = scale(92, dpi);
    let button_height = scale(32, dpi);
    let padding = scale(22, dpi);
    let gap = scale(10, dpi);
    let bottom = height - scale(20, dpi);
    let right = width - padding;
    let primary = RECT {
        left: right - button_width,
        top: bottom - button_height,
        right,
        bottom,
    };
    let secondary = RECT {
        left: primary.left - gap - button_width,
        top: primary.top,
        right: primary.left - gap,
        bottom: primary.bottom,
    };
    [primary, secondary]
}

fn hit_modal_button(state: &ModalState, width: i32, height: i32, x: i32, y: i32) -> Option<usize> {
    let buttons = modal_buttons(width, height, state.dpi);
    let count = if state.kind.confirm() { 2 } else { 1 };
    buttons
        .iter()
        .take(count)
        .position(|area| x >= area.left && x < area.right && y >= area.top && y < area.bottom)
}

fn draw_modal(hwnd: HWND, target: HDC, state: &ModalState) {
    let mut client = RECT::default();
    unsafe {
        GetClientRect(hwnd, &mut client);
    }
    let width = client.right - client.left;
    let height = client.bottom - client.top;
    if width <= 0 || height <= 0 {
        return;
    }
    let theme = current_theme();
    let dpi = state.dpi;
    let padding = scale(22, dpi);
    let title_height = scale(26, dpi);
    let button_height = scale(32, dpi);

    controls::draw_double_buffered(target, width, height, |hdc| {
        controls::fill_rect(hdc, &client, theme.window_bg);
        let card = RECT {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        };
        let radius = scale(10, dpi);
        controls::fill_round_rect(hdc, &card, radius, theme.card_bg);
        controls::stroke_round_rect(hdc, &card, radius, theme.card_border, 1);

        let accent = match state.kind {
            ModalKind::Danger | ModalKind::Error => theme.danger,
            ModalKind::Question => theme.accent,
            ModalKind::Info => theme.success,
        };
        let dot = scale(8, dpi);
        let title_top = padding;
        let dot_top = title_top + (title_height - dot) / 2;
        controls::fill_ellipse(
            hdc,
            &controls::rect(padding, dot_top, padding + dot, dot_top + dot),
            accent,
        );
        let title_area = RECT {
            left: padding + dot + scale(10, dpi),
            top: title_top,
            right: width - padding,
            bottom: title_top + title_height,
        };
        controls::draw_text(
            hdc,
            &state.title,
            title_area,
            state.fonts.card_title(),
            theme.text_primary,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
        );

        let text_area = RECT {
            left: padding,
            top: title_area.bottom + scale(10, dpi),
            right: width - padding,
            bottom: height - scale(20, dpi) - button_height - scale(10, dpi),
        };
        controls::draw_text(
            hdc,
            &state.text,
            text_area,
            state.fonts.body(),
            theme.text_secondary,
            DT_LEFT | DT_WORDBREAK | DT_NOPREFIX,
        );

        let buttons = modal_buttons(width, height, dpi);
        let primary_hovered = state.hover == Some(0);
        let primary_base = if state.kind == ModalKind::Danger {
            theme.danger
        } else {
            theme.accent
        };
        let primary_fill = if primary_hovered {
            theme::mix(primary_base, theme::rgb(0, 0, 0), 0.12)
        } else {
            primary_base
        };
        draw_modal_button(
            hdc,
            &buttons[0],
            "确定",
            &state.fonts,
            dpi,
            primary_fill,
            primary_base,
            theme.accent_text,
        );

        if state.kind.confirm() {
            let secondary_hovered = state.hover == Some(1);
            draw_modal_button(
                hdc,
                &buttons[1],
                "取消",
                &state.fonts,
                dpi,
                if secondary_hovered {
                    theme.nav_item_hover
                } else {
                    theme.card_bg
                },
                if secondary_hovered {
                    theme.accent
                } else {
                    theme.card_border
                },
                theme.text_primary,
            );
        }
    });
}

fn draw_modal_button(
    hdc: HDC,
    area: &RECT,
    label: &str,
    fonts: &FontSet,
    dpi: u32,
    fill: u32,
    border: u32,
    text_color: u32,
) {
    let radius = scale(6, dpi);
    controls::fill_round_rect(hdc, area, radius, fill);
    controls::stroke_round_rect(hdc, area, radius, border, 1);
    controls::draw_text(
        hdc,
        label,
        *area,
        fonts.body(),
        text_color,
        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
    );
}

fn current_theme() -> Theme {
    crate::app::state::with_state(|state| Theme::for_config(&state.config.theme))
        .unwrap_or_else(Theme::light)
}

fn mouse_xy(lparam: LPARAM) -> (i32, i32) {
    let value = lparam as u32;
    (
        (value & 0xFFFF) as u16 as i16 as i32,
        ((value >> 16) & 0xFFFF) as u16 as i16 as i32,
    )
}

fn client_size(hwnd: HWND) -> (i32, i32) {
    let mut client = RECT::default();
    unsafe {
        GetClientRect(hwnd, &mut client);
    }
    (client.right, client.bottom)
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
        }
    }

    run_modal(dialog, owner, edit);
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

    let mut focus: HWND = ptr::null_mut();
    unsafe {
        if let Some(&first) = (*state_ptr).edits.first() {
            focus = first as HWND;
        }
    }

    run_modal(dialog, owner, focus);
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

    let mut focus: HWND = ptr::null_mut();
    unsafe {
        if let Some(&first) = (*state_ptr).edits.first() {
            focus = first as HWND;
        }
    }

    run_modal(dialog, owner, focus);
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

fn run_modal(dialog: HWND, owner: HWND, focus: HWND) {
    unsafe {
        EnableWindow(owner, 0);
        ShowWindow(dialog, SW_SHOW);
        UpdateWindow(dialog);
        SetForegroundWindow(dialog);
        if !focus.is_null() {
            SetFocus(focus);
        }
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

static MODAL_READY: AtomicBool = AtomicBool::new(false);
const WM_MOUSELEAVE: u32 = 0x02A3;

/// 自绘模态框的窗口类：只做 GDI 绘制，不使用任何子控件。
fn ensure_modal_class() {
    if MODAL_READY.swap(true, Ordering::SeqCst) {
        return;
    }
    let class_name = wide(MODAL_CLASS);
    let class = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(modal_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: unsafe { GetModuleHandleW(ptr::null()) },
        hIcon: ptr::null_mut(),
        hCursor: unsafe { LoadCursorW(ptr::null_mut(), IDC_ARROW) },
        hbrBackground: ptr::null_mut(),
        lpszMenuName: ptr::null(),
        lpszClassName: class_name.as_ptr(),
    };
    unsafe {
        RegisterClassW(&class);
    }
}

unsafe fn modal_state_of(hwnd: HWND) -> *mut ModalState {
    unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut ModalState }
}

/// 记录结果并销毁窗口；调用方在消息循环退出后读取结果。
unsafe fn close_modal(hwnd: HWND, result: bool) {
    let state = unsafe { modal_state_of(hwnd) };
    if !state.is_null() {
        unsafe {
            (*state).result = result;
        }
    }
    unsafe {
        DestroyWindow(hwnd);
    }
}

unsafe extern "system" fn modal_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            let hdc = unsafe { BeginPaint(hwnd, &mut paint) };
            if !hdc.is_null() {
                let state = unsafe { modal_state_of(hwnd) };
                if !state.is_null() {
                    draw_modal(hwnd, hdc, unsafe { &*state });
                }
                unsafe {
                    EndPaint(hwnd, &paint);
                }
            }
            0
        }
        WM_ERASEBKGND => 1,
        WM_MOUSEMOVE => {
            let state = unsafe { modal_state_of(hwnd) };
            if state.is_null() {
                return 0;
            }
            let (x, y) = mouse_xy(lparam);
            let (width, height) = client_size(hwnd);
            let state = unsafe { &mut *state };
            let hover = hit_modal_button(state, width, height, x, y);
            if hover != state.hover {
                state.hover = hover;
                unsafe {
                    InvalidateRect(hwnd, ptr::null(), 0);
                }
            }
            if !state.tracking {
                let mut track = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                unsafe {
                    TrackMouseEvent(&mut track);
                }
                state.tracking = true;
            }
            0
        }
        WM_MOUSELEAVE => {
            let state = unsafe { modal_state_of(hwnd) };
            if !state.is_null() {
                let state = unsafe { &mut *state };
                state.tracking = false;
                if state.hover.take().is_some() {
                    unsafe {
                        InvalidateRect(hwnd, ptr::null(), 0);
                    }
                }
            }
            0
        }
        WM_LBUTTONDOWN => {
            let state = unsafe { modal_state_of(hwnd) };
            if state.is_null() {
                return 0;
            }
            let (x, y) = mouse_xy(lparam);
            let (width, height) = client_size(hwnd);
            let hit = hit_modal_button(unsafe { &*state }, width, height, x, y);
            match hit {
                Some(0) => unsafe { close_modal(hwnd, true) },
                // 提示 / 错误框只有一个按钮，其余点击忽略。
                Some(_) => unsafe { close_modal(hwnd, false) },
                None => {}
            }
            0
        }
        WM_KEYDOWN => {
            match wparam as u32 {
                code if code == VK_RETURN as u32 => unsafe { close_modal(hwnd, true) },
                code if code == VK_ESCAPE as u32 => unsafe { close_modal(hwnd, false) },
                _ => {}
            }
            0
        }
        WM_CLOSE => {
            unsafe { close_modal(hwnd, false) };
            0
        }
        WM_DESTROY => {
            let state = unsafe { modal_state_of(hwnd) };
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
