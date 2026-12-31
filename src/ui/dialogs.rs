//! 原生模态对话框：确认、提示、文本输入与 php.ini 常用配置编辑。
//!
//! 使用 Windows 原生 STATIC / EDIT / BUTTON 控件，不使用任何网页技术。

use std::path::Path;
use std::ptr;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DT_CALCRECT, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX,
    DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, DeleteObject, DrawTextW, EndPaint, GetDC, HDC, HFONT,
    HGDIOBJ, InvalidateRect, PAINTSTRUCT, ReleaseDC, SelectObject, SetBkColor, SetTextColor,
    UpdateWindow,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::AttachThreadInput;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetFocus, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE,
    VK_RETURN,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CallWindowProcW, CreateWindowExW, DefWindowProcW, DestroyWindow,
    DispatchMessageW, ES_AUTOHSCROLL, GWL_EXSTYLE, GWLP_USERDATA, GWLP_WNDPROC, GetClientRect,
    GetForegroundWindow, GetMessageW, GetParent, GetWindowLongPtrW, GetWindowRect, GetWindowTextW,
    GetWindowThreadProcessId, HWND_NOTOPMOST, HWND_TOPMOST, IDC_ARROW, IsDialogMessageW,
    IsHungAppWindow, IsWindow, LoadCursorW, MSG, RegisterClassW, SW_SHOW, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SendMessageW, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, TranslateMessage, WM_CLOSE, WM_COMMAND, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_PAINT, WM_SETFONT, WM_SETTEXT, WNDCLASSW, WS_CHILD,
    WS_CLIPCHILDREN, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_TABSTOP, WS_VISIBLE,
};

use crate::php::ini;
use crate::platform::wide;
use crate::ui::theme::{self, Theme};
use crate::ui::{FontSet, controls, scale};

const DIALOG_CLASS: &str = "RTDialogWindowClass";
const WM_CTLCOLOREDIT: u32 = 0x0133;
const WM_CTLCOLORLISTBOX: u32 = 0x0134;

// 组合框（下拉列表）消息与样式。
const CBS_DROPDOWN: u32 = 0x0002;
const CBS_DROPDOWNLIST: u32 = 0x0003;
const CBS_AUTOHSCROLL: u32 = 0x0040;
const WS_VSCROLL: u32 = 0x0020_0000;
const CB_ADDSTRING: u32 = 0x0143;
const CB_SETITEMDATA: u32 = 0x0151;
const CB_SETCURSEL: u32 = 0x014E;
const CB_GETCURSEL: u32 = 0x0147;

static CLASS_READY: AtomicBool = AtomicBool::new(false);

/// 每个编辑框的原始窗口过程，供回车 / Esc 转发后调用。
static EDIT_PROCS: Mutex<Vec<(isize, isize)>> = Mutex::new(Vec::new());

/// 表单对话框的一行：标签 + 输入框 / 下拉列表。
pub struct FormRow<'a> {
    pub label: &'a str,
    pub kind: FormRowKind<'a>,
}

pub enum FormRowKind<'a> {
    /// 单行文本。
    Text { value: &'a str },
    /// 只读下拉列表，值为显示文本本身。
    Domain {
        value: &'a str,
        options: &'a [String],
    },
    /// PHP 版本下拉列表，值为 PHP 版本 id，`None` 表示纯静态。
    Php {
        options: &'a [(String, Option<String>)],
        selected: Option<&'a str>,
    },
    /// 复选框行：无实际输入框，只在表单结果里返回布尔值。
    Checkbox { checked: bool },
}

enum Slot {
    Edit(usize),
    Combo(usize),
    /// 复选框行：返回值存在 `DialogState.checks` 中。
    Check(usize),
}

/// 一个组合框：控件句柄、列表项对应的返回值，以及是否为可输入的下拉。
struct ComboState {
    handle: isize,
    /// 只读下拉（PHP 版本）的返回值，与列表项顺序一致。
    values: Vec<Option<String>>,
    /// 可输入下拉（域名）：提交时读取输入框文本，而不是选中项映射值。
    editable: bool,
}

struct DialogState {
    owner: HWND,
    dpi: u32,
    fonts: FontSet,
    /// 输入框背景画刷，随对话框一起释放。
    field_brush: isize,
    title: String,
    subtitle: Option<String>,
    labels: Vec<(String, RECT)>,
    fields: Vec<RECT>,
    slots: Vec<Slot>,
    edits: Vec<isize>,
    /// 每个下拉列表：只读或多选的可编辑下拉。
    combos: Vec<ComboState>,
    php_combo: Option<usize>,
    /// 复选框行初始状态与切换状态。
    checks: Vec<bool>,
    buttons: [RECT; 2],
    hover: Option<usize>,
    tracking: bool,
    result: Option<Vec<String>>,
    php_result: Option<Option<String>>,
}

impl Drop for DialogState {
    fn drop(&mut self) {
        self.fonts.release();
        if self.field_brush != 0 {
            unsafe {
                DeleteObject(self.field_brush as HGDIOBJ);
            }
        }
    }
}

/// 表单结果：文本 / 域名值按行顺序返回，另带 PHP 版本选择。
pub struct FormResult {
    pub values: Vec<String>,
    pub php: Option<Option<String>>,
    /// 与复选框行一一对应的布尔值。
    pub checks: Vec<bool>,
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
            WS_POPUP | WS_CLIPCHILDREN,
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
/// 单行文本输入框，取消时返回 `None`。
pub fn prompt(owner: HWND, title: &str, label: &str, initial: &str) -> Option<String> {
    let rows = [FormRow {
        label,
        kind: FormRowKind::Text { value: initial },
    }];
    run_form(owner, title, None, &rows, 460)?
        .values
        .into_iter()
        .next()
}

/// 网站表单参数。
pub struct SiteForm<'a> {
    pub name_label: &'a str,
    pub name: &'a str,
    pub domain_label: &'a str,
    pub domain: &'a str,
    pub domain_options: &'a [String],
    pub root_label: &'a str,
    pub root: &'a str,
    pub port_label: &'a str,
    pub port: &'a str,
    pub php_label: &'a str,
    pub php_options: &'a [(String, Option<String>)],
    pub php_selected: Option<&'a str>,
    pub lan_label: &'a str,
    pub lan_checked: bool,
}

/// 网站表单：名称、域名下拉、根目录、端口、PHP 版本下拉、是否允许局域网访问。
///
/// `domain_options` 由调用方过滤掉已被其他网站使用的域名，避免重复选择。
pub fn edit_site_form(
    owner: HWND,
    title: &str,
    form: &SiteForm<'_>,
) -> Option<(Vec<String>, Option<String>, bool)> {
    let rows = [
        FormRow {
            label: form.name_label,
            kind: FormRowKind::Text { value: form.name },
        },
        FormRow {
            label: form.domain_label,
            kind: FormRowKind::Domain {
                value: form.domain,
                options: form.domain_options,
            },
        },
        FormRow {
            label: form.root_label,
            kind: FormRowKind::Text { value: form.root },
        },
        FormRow {
            label: form.port_label,
            kind: FormRowKind::Text { value: form.port },
        },
        FormRow {
            label: form.php_label,
            kind: FormRowKind::Php {
                options: form.php_options,
                selected: form.php_selected,
            },
        },
        FormRow {
            label: form.lan_label,
            kind: FormRowKind::Checkbox {
                checked: form.lan_checked,
            },
        },
    ];
    let subtitle = "可直接输入任意域名，或从下拉中选择；域名需自行在 HOSTS 中指向 127.0.0.1";
    let result = run_form(owner, title, Some(subtitle), &rows, 660)?;
    let lan = result.checks.first().copied().unwrap_or(false);
    Some((result.values, result.php.unwrap_or(None), lan))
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
    let rows: Vec<FormRow<'_>> = entries
        .iter()
        .map(|(_, label, value)| FormRow {
            label,
            kind: FormRowKind::Text { value },
        })
        .collect();
    let subtitle = "只修改下列常用项，其余内容保持原样";
    let result = run_form(owner, "php.ini 常用配置", Some(subtitle), &rows, 720)?;

    let mut changed = Vec::new();
    for (index, value) in result.values.into_iter().enumerate() {
        if let Some((key, _, current)) = entries.get(index) {
            if value.trim() != current.trim() {
                changed.push((key.to_string(), value));
            }
        }
    }
    Some(changed)
}

/// 主题化表单对话框：自绘卡片、标签、输入框底与按钮，输入仍使用原生 EDIT / COMBOBOX。
fn run_form(
    owner: HWND,
    title: &str,
    subtitle: Option<&str>,
    rows: &[FormRow<'_>],
    client_width: i32,
) -> Option<FormResult> {
    if rows.is_empty() {
        return None;
    }
    let dpi = dpi_of(owner);
    let padding = scale(20, dpi);
    let row_height = scale(38, dpi);
    let field_height = scale(26, dpi);
    let title_height = scale(26, dpi);
    let subtitle_height = if subtitle.is_some() {
        scale(20, dpi)
    } else {
        0
    };
    let button_height = scale(30, dpi);
    let client_height = padding
        + title_height
        + subtitle_height
        + scale(10, dpi)
        + rows.len() as i32 * row_height
        + scale(14, dpi)
        + button_height
        + scale(18, dpi);

    let (dialog, state_ptr) = create_dialog(owner, title, subtitle, client_width, client_height)?;
    let width = scale(client_width, dpi);
    let state = unsafe { &mut *state_ptr };

    let label_width = scale(190, dpi);
    let field_left = padding + label_width + scale(10, dpi);
    let field_right = width - padding;
    let fields_top = padding + title_height + subtitle_height + scale(10, dpi);
    let body_font = state.fonts.body();

    for (index, row) in rows.iter().enumerate() {
        let top = fields_top + index as i32 * row_height;
        let field_top = top + (row_height - field_height) / 2;
        state.labels.push((
            row.label.to_string(),
            controls::rect(padding, top, padding + label_width, top + row_height),
        ));
        let field = controls::rect(field_left, field_top, field_right, field_top + field_height);
        state.fields.push(field);

        match &row.kind {
            FormRowKind::Text { value } => {
                let edit_area = controls::rect(
                    field.left + scale(7, dpi),
                    field.top + scale(3, dpi),
                    field.right - scale(7, dpi),
                    field.bottom - scale(3, dpi),
                );
                let edit = create_edit(dialog, value, &edit_area, body_font);
                state.slots.push(Slot::Edit(state.edits.len()));
                state.edits.push(edit as isize);
            }
            FormRowKind::Domain { value, options } => {
                // 可编辑下拉：既能从候选里选，也能直接输入任意域名。
                let combo = create_domain_combo(dialog, &field, options, value, body_font);
                state.slots.push(Slot::Combo(state.combos.len()));
                state.combos.push(ComboState {
                    handle: combo as isize,
                    values: Vec::new(),
                    editable: true,
                });
            }
            FormRowKind::Php { options, selected } => {
                let selected = selected
                    .and_then(|current| {
                        options
                            .iter()
                            .position(|(_, id)| id.as_deref() == Some(current))
                    })
                    .unwrap_or(0);
                let (combo, map) = create_combo(dialog, &field, options, selected, body_font);
                state.slots.push(Slot::Combo(state.combos.len()));
                state.php_combo = Some(state.combos.len());
                state.combos.push(ComboState {
                    handle: combo as isize,
                    values: map,
                    editable: false,
                });
            }
            FormRowKind::Checkbox { checked } => {
                // 复选框不占真实输入框，只在「字段区」画一个自绘小方块。
                state.slots.push(Slot::Check(state.checks.len()));
                state.checks.push(*checked);
            }
        }
    }

    let gap = scale(10, dpi);
    let button_width = scale(92, dpi);
    let button_top = client_height - scale(18, dpi) - button_height;
    let ok = controls::rect(
        width - padding - button_width,
        button_top,
        width - padding,
        button_top + button_height,
    );
    let cancel = controls::rect(
        ok.left - gap - button_width,
        button_top,
        ok.left - gap,
        button_top + button_height,
    );
    state.buttons = [ok, cancel];

    let focus = state.edits.first().copied().unwrap_or(0) as HWND;
    run_modal(dialog, owner, focus);
    let mut state = unsafe { Box::from_raw(state_ptr) };
    let values = state.result.take()?;
    Some(FormResult {
        values,
        php: state.php_result.take(),
        checks: std::mem::take(&mut state.checks),
    })
}

fn dpi_of(owner: HWND) -> u32 {
    let dpi = unsafe { GetDpiForWindow(owner) };
    dpi.max(96)
}

/// 创建无边框、无标题栏的表单窗口：外观全部自绘。
fn create_dialog(
    owner: HWND,
    title: &str,
    subtitle: Option<&str>,
    client_width: i32,
    client_height: i32,
) -> Option<(HWND, *mut DialogState)> {
    ensure_class();
    let dpi = dpi_of(owner);
    let width = scale(client_width, dpi);
    let height = scale(client_height, dpi);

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
            WS_EX_TOOLWINDOW,
            class_name.as_ptr(),
            title_wide.as_ptr(),
            WS_POPUP | WS_CLIPCHILDREN,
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

    let theme = current_theme();
    let field_color = theme::mix(theme.card_bg, theme.card_border, 0.35);
    let brush = unsafe { CreateSolidBrush(field_color) };

    let state_ptr = Box::into_raw(Box::new(DialogState {
        owner,
        dpi,
        fonts: FontSet::create(dpi),
        field_brush: brush as isize,
        title: title.to_string(),
        subtitle: subtitle.map(str::to_string),
        labels: Vec::new(),
        fields: Vec::new(),
        slots: Vec::new(),
        edits: Vec::new(),
        combos: Vec::new(),
        php_combo: None,
        checks: Vec::new(),
        buttons: [RECT::default(); 2],
        hover: None,
        tracking: false,
        result: None,
        php_result: None,
    }));
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
    }
    Some((hwnd, state_ptr))
}

fn create_edit(parent: HWND, text: &str, area: &RECT, font: HFONT) -> HWND {
    let class_name = wide("EDIT");
    let text = wide(text);
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class_name.as_ptr(),
            text.as_ptr(),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | ES_AUTOHSCROLL as u32,
            area.left,
            area.top,
            area.right - area.left,
            area.bottom - area.top,
            parent,
            ptr::null_mut(),
            GetModuleHandleW(ptr::null()),
            ptr::null(),
        )
    };
    if !hwnd.is_null() {
        unsafe {
            SendMessageW(hwnd, WM_SETFONT, font as usize, 1);
            // 输入框持有焦点，回车 / Esc 需要转发给对话框；保存原窗口过程供转发。
            let previous = SetWindowLongPtrW(hwnd, GWLP_WNDPROC, edit_proc as *const () as isize);
            if let Ok(mut procs) = EDIT_PROCS.lock() {
                procs.push((hwnd as isize, previous));
            }
        }
    }
    hwnd
}

/// 编辑框子类化：回车提交、Esc 取消，其余消息交回系统编辑框处理。
unsafe extern "system" fn edit_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_KEYDOWN {
        match wparam as u32 {
            code if code == VK_RETURN as u32 => {
                unsafe {
                    commit_dialog(GetParent(hwnd));
                }
                return 0;
            }
            code if code == VK_ESCAPE as u32 => {
                unsafe {
                    DestroyWindow(GetParent(hwnd));
                }
                return 0;
            }
            _ => {}
        }
    }
    let previous = EDIT_PROCS
        .lock()
        .ok()
        .and_then(|procs| {
            procs
                .iter()
                .find(|(handle, _)| *handle == hwnd as isize)
                .map(|(_, proc)| *proc)
        })
        .unwrap_or(0);
    if previous == 0 {
        return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
    }
    let proc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT =
        unsafe { std::mem::transmute(previous) };
    unsafe { CallWindowProcW(Some(proc), hwnd, message, wparam, lparam) }
}

/// 下拉列表：`items` 为（显示文本，返回值）；返回控件与返回值映射。
fn create_combo(
    parent: HWND,
    field: &RECT,
    items: &[(String, Option<String>)],
    selected: usize,
    font: HFONT,
) -> (HWND, Vec<Option<String>>) {
    let class_name = wide("COMBOBOX");
    let item_height = field.bottom - field.top;
    let height = item_height + items.len().min(8) as i32 * item_height;
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class_name.as_ptr(),
            ptr::null(),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_VSCROLL | CBS_DROPDOWNLIST,
            field.left,
            field.top - 1,
            field.right - field.left,
            height,
            parent,
            ptr::null_mut(),
            GetModuleHandleW(ptr::null()),
            ptr::null(),
        )
    };
    let mut values = Vec::with_capacity(items.len());
    if hwnd.is_null() {
        return (hwnd, values);
    }
    unsafe {
        SendMessageW(hwnd, WM_SETFONT, font as usize, 1);
        for (index, (label, value)) in items.iter().enumerate() {
            let label = wide(label);
            let item = SendMessageW(hwnd, CB_ADDSTRING, 0, label.as_ptr() as isize);
            if item >= 0 {
                SendMessageW(hwnd, CB_SETITEMDATA, item as usize, index as isize);
            }
            values.push(value.clone());
        }
        SendMessageW(hwnd, CB_SETCURSEL, selected, 0);
    }
    (hwnd, values)
}

/// 可输入下拉框：候选可下拉选择，也可直接输入任意文本。
fn create_domain_combo(
    parent: HWND,
    field: &RECT,
    candidates: &[String],
    text: &str,
    font: HFONT,
) -> HWND {
    let class_name = wide("COMBOBOX");
    let item_height = field.bottom - field.top;
    let height = item_height + candidates.len().min(8) as i32 * item_height;
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class_name.as_ptr(),
            ptr::null(),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_VSCROLL | CBS_DROPDOWN | CBS_AUTOHSCROLL,
            field.left,
            field.top - 1,
            field.right - field.left,
            height,
            parent,
            ptr::null_mut(),
            GetModuleHandleW(ptr::null()),
            ptr::null(),
        )
    };
    if hwnd.is_null() {
        return hwnd;
    }
    unsafe {
        SendMessageW(hwnd, WM_SETFONT, font as usize, 1);
        for item in candidates {
            let item = wide(item);
            SendMessageW(hwnd, CB_ADDSTRING, 0, item.as_ptr() as isize);
        }
        let text = wide(text);
        SendMessageW(hwnd, WM_SETTEXT, 0, text.as_ptr() as isize);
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
            if IsDialogMessageW(dialog, &message) != 0 {
                continue;
            }
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    // 对话框此时已完全销毁，再提升主窗口 z 序，否则会被系统的激活转移覆盖。
    restore_owner(owner);
}

/// 模态框关闭后恢复主窗口：重新启用、置到最前并取回前台。
///
/// 仅调用 `SetForegroundWindow` 时，系统可能因前台锁拒绝，主窗口会留在其他应用后面；
/// 先用 `BringWindowToTop` 提升 z 序，再取回前台。
/// 关闭模态框后把主窗口恢复到最前，并尽量取回前台。
///
/// 仅调用 `SetForegroundWindow` 会被系统前台锁拒绝，窗口可能停在别的应用后面，
/// 因此先通过「置顶 → 取消置顶」把 z 序提到最前，再借前台线程输入队列取回前台。
fn restore_owner(owner: HWND) {
    if owner.is_null() || unsafe { IsWindow(owner) } == 0 {
        return;
    }
    unsafe {
        EnableWindow(owner, 1);
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
        let topmost = GetWindowLongPtrW(owner, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST != 0;
        SetWindowPos(owner, HWND_TOPMOST, 0, 0, 0, 0, flags);
        if !topmost {
            SetWindowPos(owner, HWND_NOTOPMOST, 0, 0, 0, 0, flags);
        }

        let foreground = GetForegroundWindow();
        if foreground != owner {
            let owner_thread = GetWindowThreadProcessId(owner, ptr::null_mut());
            let foreground_thread = GetWindowThreadProcessId(foreground, ptr::null_mut());
            let attached = owner_thread != 0
                && foreground_thread != 0
                && owner_thread != foreground_thread
                && IsHungAppWindow(foreground) == 0
                && AttachThreadInput(foreground_thread, owner_thread, 1) != 0;
            SetForegroundWindow(owner);
            if attached {
                AttachThreadInput(foreground_thread, owner_thread, 0);
            }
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
        hbrBackground: ptr::null_mut(),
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

fn control_of_slot(state: &DialogState, index: usize) -> Option<HWND> {
    match state.slots.get(index)? {
        Slot::Edit(position) => state.edits.get(*position).map(|handle| *handle as HWND),
        Slot::Combo(position) => state
            .combos
            .get(*position)
            .map(|combo| combo.handle as HWND),
        Slot::Check(_) => None,
    }
}

/// 行号对应的复选框状态槽位；非复选框行返回 `None`。
fn check_slot(state: &DialogState, index: usize) -> Option<usize> {
    match state.slots.get(index)? {
        Slot::Check(position) => Some(*position),
        _ => None,
    }
}

/// 复选框小方块的绘制区域。
fn check_box_area(field: &RECT, dpi: u32) -> RECT {
    let size = scale(18, dpi);
    let top = field.top + (field.bottom - field.top - size) / 2;
    controls::rect(field.left, top, field.left + size, top + size)
}

/// 表单卡片：标题、标签、输入框底与按钮全部自绘，与主界面风格一致。
fn draw_form(hwnd: HWND, target: HDC) {
    let mut client = RECT::default();
    unsafe {
        GetClientRect(hwnd, &mut client);
    }
    let width = client.right;
    let height = client.bottom;
    if width <= 0 || height <= 0 {
        return;
    }
    let state = unsafe { state_of(hwnd) };
    if state.is_null() {
        return;
    }
    let state = unsafe { &*state };
    let theme = current_theme();
    let dpi = state.dpi;
    let padding = scale(20, dpi);
    let radius = scale(12, dpi);
    let focus = unsafe { GetFocus() };

    controls::draw_double_buffered(target, width, height, |hdc| {
        controls::fill_rect(hdc, &client, theme.window_bg);
        let card = controls::rect(0, 0, width, height);
        controls::fill_round_rect(hdc, &card, radius, theme.card_bg);
        controls::stroke_round_rect(hdc, &card, radius, theme.card_border, 1);

        let title_height = scale(26, dpi);
        let dot = scale(8, dpi);
        let dot_top = padding + (title_height - dot) / 2;
        controls::fill_ellipse(
            hdc,
            &controls::rect(padding, dot_top, padding + dot, dot_top + dot),
            theme.accent,
        );
        let title_area = controls::rect(
            padding + dot + scale(10, dpi),
            padding,
            width - padding,
            padding + title_height,
        );
        controls::draw_text(
            hdc,
            &state.title,
            title_area,
            state.fonts.card_title(),
            theme.text_primary,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
        );
        if let Some(subtitle) = state.subtitle.as_ref() {
            let area = controls::rect(
                padding,
                title_area.bottom,
                width - padding,
                title_area.bottom + scale(20, dpi),
            );
            controls::draw_text(
                hdc,
                subtitle,
                area,
                state.fonts.small(),
                theme.text_secondary,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
            );
        }

        let field_fill = theme::mix(theme.card_bg, theme.card_border, 0.35);
        for (index, field) in state.fields.iter().enumerate() {
            // 复选框行不画输入框，只画一个方形指示区。
            if let Some(position) = check_slot(state, index) {
                let box_area = check_box_area(field, dpi);
                controls::fill_round_rect(hdc, &box_area, scale(3, dpi), field_fill);
                controls::stroke_round_rect(hdc, &box_area, scale(3, dpi), theme.card_border, 1);
                if state.checks.get(position).copied().unwrap_or(false) {
                    let inner = controls::rect(
                        box_area.left + scale(3, dpi),
                        box_area.top + scale(3, dpi),
                        box_area.right - scale(3, dpi),
                        box_area.bottom - scale(3, dpi),
                    );
                    controls::fill_round_rect(hdc, &inner, scale(2, dpi), theme.accent);
                }
                let hint_area = controls::rect(
                    box_area.right + scale(8, dpi),
                    field.top,
                    field.right,
                    field.bottom,
                );
                controls::draw_text(
                    hdc,
                    "勾选后监听 0.0.0.0（需自行在防火墙放行该端口）",
                    hint_area,
                    state.fonts.small(),
                    theme.text_secondary,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
                );
                continue;
            }
            let focused = control_of_slot(state, index)
                .map(|control| control == focus)
                .unwrap_or(false);
            controls::fill_round_rect(hdc, field, scale(6, dpi), field_fill);
            controls::stroke_round_rect(
                hdc,
                field,
                scale(6, dpi),
                if focused {
                    theme.accent
                } else {
                    theme.card_border
                },
                1,
            );
        }

        for (label, area) in &state.labels {
            controls::draw_text(
                hdc,
                label,
                *area,
                state.fonts.body(),
                theme.text_secondary,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
            );
        }

        let primary_hover = state.hover == Some(0);
        draw_modal_button(
            hdc,
            &state.buttons[0],
            "确定",
            &state.fonts,
            dpi,
            if primary_hover {
                theme::mix(theme.accent, theme::rgb(0, 0, 0), 0.10)
            } else {
                theme.accent
            },
            theme.accent,
            theme.accent_text,
        );
        let secondary_hover = state.hover == Some(1);
        draw_modal_button(
            hdc,
            &state.buttons[1],
            "取消",
            &state.fonts,
            dpi,
            if secondary_hover {
                theme.nav_item_hover
            } else {
                theme.card_bg
            },
            if secondary_hover {
                theme.accent
            } else {
                theme.card_border
            },
            theme.text_primary,
        );
    });
}

fn hit_form_button(state: &DialogState, x: i32, y: i32) -> Option<usize> {
    state
        .buttons
        .iter()
        .position(|area| x >= area.left && x < area.right && y >= area.top && y < area.bottom)
}

/// 读取全部字段并关闭对话框。
unsafe fn commit_dialog(hwnd: HWND) {
    let state = unsafe { state_of(hwnd) };
    if state.is_null() {
        return;
    }
    let state = unsafe { &mut *state };
    let mut values = Vec::with_capacity(state.slots.len());
    let mut checks = Vec::with_capacity(state.checks.len());
    for index in 0..state.slots.len() {
        let value = match &state.slots[index] {
            Slot::Edit(position) => read_control_text(state.edits[*position] as HWND),
            Slot::Combo(position) => {
                let combo = &state.combos[*position];
                let handle = combo.handle as HWND;
                if combo.editable {
                    // 可输入下拉以输入框里的文本为准，允许任意自定义域名。
                    read_control_text(handle).trim().to_string()
                } else {
                    let selected = unsafe { SendMessageW(handle, CB_GETCURSEL, 0, 0) };
                    if selected >= 0 {
                        combo
                            .values
                            .get(selected as usize)
                            .cloned()
                            .flatten()
                            .unwrap_or_default()
                    } else {
                        String::new()
                    }
                }
            }
            Slot::Check(position) => {
                checks.push(state.checks.get(*position).copied().unwrap_or(false));
                String::new()
            }
        };
        values.push(value);
    }
    if let Some(position) = state.php_combo {
        let combo = &state.combos[position];
        let selected = unsafe { SendMessageW(combo.handle as HWND, CB_GETCURSEL, 0, 0) };
        state.php_result = Some(if selected >= 0 {
            combo.values.get(selected as usize).cloned().unwrap_or(None)
        } else {
            None
        });
    }
    state.checks = checks;
    state.result = Some(values);
    unsafe {
        DestroyWindow(hwnd);
    }
}

unsafe extern "system" fn dialog_proc(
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
                draw_form(hwnd, hdc);
                unsafe {
                    EndPaint(hwnd, &paint);
                }
            }
            0
        }
        WM_ERASEBKGND => 1,
        WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
            let state = unsafe { state_of(hwnd) };
            if state.is_null() {
                return 0;
            }
            let theme = current_theme();
            unsafe {
                SetBkColor(
                    wparam as HDC,
                    theme::mix(theme.card_bg, theme.card_border, 0.35),
                );
                SetTextColor(wparam as HDC, theme.text_primary);
                (*state).field_brush as LRESULT
            }
        }
        WM_MOUSEMOVE => {
            let state = unsafe { state_of(hwnd) };
            if state.is_null() {
                return 0;
            }
            let (x, y) = mouse_xy(lparam);
            let state = unsafe { &mut *state };
            let hover = hit_form_button(state, x, y);
            if hover != state.hover {
                state.hover = hover;
                unsafe {
                    InvalidateRect(hwnd, ptr::null(), 0);
                }
            }
            if !state.tracking {
                track_leave(hwnd);
                state.tracking = true;
            }
            0
        }
        WM_MOUSELEAVE => {
            let state = unsafe { state_of(hwnd) };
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
            let state = unsafe { state_of(hwnd) };
            if state.is_null() {
                return 0;
            }
            let state = unsafe { &mut *state };
            let (x, y) = mouse_xy(lparam);
            // 命中复选框行（整行可点）时切换状态并重绘。
            let mut clicked_check = false;
            for index in 0..state.slots.len() {
                let Some(position) = check_slot(state, index) else {
                    continue;
                };
                let Some(field) = state.fields.get(index).cloned() else {
                    continue;
                };
                // 标签文字一并纳入点击范围，符合桌面端习惯。
                let left = state
                    .labels
                    .get(index)
                    .map(|(_, area)| area.left.min(field.left))
                    .unwrap_or(field.left);
                if x >= left && x <= field.right && y >= field.top && y <= field.bottom {
                    if let Some(value) = state.checks.get_mut(position) {
                        *value = !*value;
                    }
                    clicked_check = true;
                    break;
                }
            }
            if clicked_check {
                unsafe {
                    InvalidateRect(hwnd, ptr::null(), 0);
                }
                return 0;
            }
            match hit_form_button(state, x, y) {
                Some(0) => unsafe { commit_dialog(hwnd) },
                Some(_) => unsafe {
                    DestroyWindow(hwnd);
                },
                None => {}
            }
            0
        }
        WM_KEYDOWN => {
            match wparam as u32 {
                code if code == VK_RETURN as u32 => unsafe { commit_dialog(hwnd) },
                code if code == VK_ESCAPE as u32 => unsafe {
                    DestroyWindow(hwnd);
                },
                _ => {}
            }
            0
        }
        // 输入框 / 下拉列表的焦点与选择变化都会走到这里，重绘焦点环。
        WM_COMMAND => {
            match (wparam & 0xFFFF) as i32 {
                1 => unsafe { commit_dialog(hwnd) },
                2 => unsafe {
                    DestroyWindow(hwnd);
                },
                _ => unsafe {
                    InvalidateRect(hwnd, ptr::null(), 0);
                },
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
                unsafe { EnableWindow(owner, 1) };
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

fn track_leave(hwnd: HWND) {
    let mut track = TRACKMOUSEEVENT {
        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: TME_LEAVE,
        hwndTrack: hwnd,
        dwHoverTime: 0,
    };
    unsafe {
        TrackMouseEvent(&mut track);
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
                unsafe { EnableWindow(owner, 1) };
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}
