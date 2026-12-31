//! Win32 主窗口：窗口类注册、窗口过程、绘制调度与消息循环。

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::app::actions;
use crate::app::orchestrator::{EnvOutcome, Stage};
use crate::app::state;
use crate::app::state::ToastKind;
use crate::app::tasks::{self, EnvMode, TaskResult};
use crate::backup::BackupEntry;
use crate::core::config::{AppConfig, ConfigLoadOutcome};
use crate::core::error::{AppError, AppResult};
use crate::diagnostics::{Report, Scope};
use crate::logs;
use crate::logs::center as log_center;
use crate::nginx::detector::NginxDetection;
use crate::nginx::model::NginxVersion;
use crate::nginx::runtime::{self as nginx_runtime, NginxInstance};
use crate::php::detector::PhpDetection;
use crate::php::fastcgi::{self, FastCgiInstance};
use crate::php::model::PhpVersion;
use crate::platform::{self, shell};
use crate::sites::model::Site;
use crate::soft::{SoftCategory, SoftProgress};
use crate::ui::dashboard_page::{self, DashboardAction};
use crate::ui::diagnosis_page::{self, DiagnosisAction};
use crate::ui::dialogs;
use crate::ui::layout::{self, Layout};
use crate::ui::logs_page::{self, LogsAction};
use crate::ui::navigation::NavPage;
use crate::ui::nginx_page::{self, NginxAction};
use crate::ui::pages::{self, PageContext};
use crate::ui::php_page::{self, PhpAction};
use crate::ui::settings_page::{self, SettingsAction};
use crate::ui::sites_page::{self, SiteAction};
use crate::ui::soft_page::{self, SoftAction};
use crate::ui::theme::Theme;
use crate::ui::tray;
use crate::ui::{FontSet, controls, navigation, scale};
use windows_sys::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE,
    DT_VCENTER, EndPaint, HDC, InvalidateRect, PAINTSTRUCT, UpdateWindow,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, BringWindowToTop, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, CreateWindowExW,
    DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowW, GetClientRect, GetMessageW,
    HICON, HWND_NOTOPMOST, HWND_TOPMOST, IDC_ARROW, IDI_APPLICATION, IMAGE_ICON, KillTimer,
    LR_DEFAULTSIZE, LR_SHARED, LoadCursorW, LoadIconW, LoadImageW, MINMAXINFO, MSG,
    PostQuitMessage, RegisterClassW, SPI_GETWORKAREA, SW_HIDE, SW_RESTORE, SW_SHOW, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SendMessageW, SetForegroundWindow, SetTimer,
    SetWindowPos, ShowWindow, SystemParametersInfoW, TranslateMessage, WM_CLOSE, WM_COMMAND,
    WM_DESTROY, WM_DPICHANGED, WM_ERASEBKGND, WM_GETMINMAXINFO, WM_LBUTTONDOWN, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_PAINT, WM_SETICON, WM_SIZE, WM_TIMER, WNDCLASSW, WS_CLIPCHILDREN,
    WS_OVERLAPPEDWINDOW,
};

const WINDOW_CLASS: &str = "RTMainWindowClass";
const WINDOW_TITLE: &str = "RT Server Manager 1.2.2";
const INSTANCE_MUTEX: &str = "RT-Server-Manager-SingleInstance";
const WM_MOUSELEAVE: u32 = 0x02A3;
const TIMER_MONITOR: usize = 1;
const TIMER_LOG: usize = 2;
const TIMER_BLINK: usize = 3;
const TIMER_STATS: usize = 4;
const TIMER_TOAST: usize = 5;
const LOG_REFRESH_MIN_MS: u32 = 300;
const LOG_REFRESH_MAX_MS: u32 = 5_000;
const MONITOR_INTERVAL_MS: u32 = 2_000;
const BLINK_INTERVAL_MS: u32 = 550;
const STATS_INTERVAL_MS: u32 = 1_000;
/// 轻提示的刷新间隔：只用于淡入淡出，提示结束后立即停止。
const TOAST_INTERVAL_MS: u32 = 60;

/// 绿色圆点闪烁状态：true 表示当前处于「显示」相位。
static BLINK_ON: AtomicBool = AtomicBool::new(true);
/// 轻提示定时器是否已启动，避免每次状态更新都重置计时。
static TOAST_TIMER_ON: AtomicBool = AtomicBool::new(false);

const DEFAULT_CLIENT_WIDTH: i32 = 1040;
const DEFAULT_CLIENT_HEIGHT: i32 = 700;
const MIN_CLIENT_WIDTH: i32 = 920;
// 控制中心在顶部三张卡片下还有 CPU / 内存 / 网络波形图，最小高度需保证运行日志仍可见。
const MIN_CLIENT_HEIGHT: i32 = 680;

/// 单帧绘制所需的只读快照，避免在绘制过程中长时间持有全局锁。
struct Snapshot {
    page: NavPage,
    hover: Option<NavPage>,
    hover_action: Option<PhpAction>,
    hover_row: Option<usize>,
    hover_nginx_action: Option<NginxAction>,
    hover_nginx_row: Option<usize>,
    hover_site_action: Option<SiteAction>,
    hover_site_row: Option<usize>,
    hover_dashboard_action: Option<DashboardAction>,
    hover_log_action: Option<LogsAction>,
    log_sources: Vec<crate::logs::center::LogSource>,
    log_selected: Option<String>,
    log_source_scroll: usize,
    log_paused: bool,
    log_keyword: String,
    log_level: log_center::LevelFilter,
    log_path: String,
    log_size: String,
    log_error: Option<String>,
    log_dropped: bool,
    log_lines: Vec<String>,
    log_scroll: usize,
    recent_logs: Vec<String>,
    monitor_samples: Vec<crate::platform::system_stats::MonitorSample>,
    hover_diagnosis_action: Option<DiagnosisAction>,
    diag_items: Vec<crate::diagnostics::CheckItem>,
    diag_selected: usize,
    diag_running: bool,
    diag_scroll: usize,
    diag_summary: String,
    diag_has_report: bool,
    diag_generated_at: String,
    hover_settings_action: Option<SettingsAction>,
    hover_soft_row: Option<usize>,
    topmost: bool,
    hover_topmost: bool,
    soft_categories: &'static [SoftCategory],
    soft_category: usize,
    soft_installed: HashMap<String, PathBuf>,
    soft_progress: HashMap<String, SoftProgress>,
    soft_active: HashSet<String>,
    settings_backups: Vec<BackupEntry>,
    settings_selected: usize,
    settings_scroll: usize,
    settings_backup_dir: String,
    dpi: u32,
    fonts: FontSet,
    config: AppConfig,
    outcome: ConfigLoadOutcome,
    service_text: String,
    running: bool,
    blink_on: bool,
    php_versions: Vec<PhpVersion>,
    fastcgi: Vec<FastCgiInstance>,
    selected_php: Option<String>,
    nginx_versions: Vec<NginxVersion>,
    nginx: Option<NginxInstance>,
    selected_nginx: Option<String>,
    sites: Vec<Site>,
    selected_site: Option<String>,
    sites_load_error: Option<String>,
    status_message: String,
    php_load_error: Option<String>,
    nginx_load_error: Option<String>,
    busy: bool,
    /// 页面内轻提示与一键操作进度。
    toast: Option<crate::app::state::Toast>,
    env_progress: Option<crate::app::state::EnvProgress>,
}

pub fn run() -> AppResult<()> {
    if !acquire_single_instance() {
        return Ok(());
    }

    platform::enable_dpi_awareness();
    platform::init_com();

    let instance = unsafe { GetModuleHandleW(ptr::null()) };
    if instance.is_null() {
        return Err(AppError::win32("无法获取程序实例句柄"));
    }

    let icon = load_app_icon(instance);

    register_window_class(instance, icon)?;
    let hwnd = create_main_window(instance)?;
    if !icon.is_null() {
        unsafe {
            SendMessageW(hwnd, WM_SETICON, 0, icon as isize);
            SendMessageW(hwnd, WM_SETICON, 1, icon as isize);
        }
    }

    let dpi = unsafe { GetDpiForWindow(hwnd) };
    state::with_state(|s| s.ui.set_dpi(dpi));

    // 扫描程序目录下的 nginx\* 与 php\*，自动登记可用版本。
    let detected = state::with_state(actions::auto_detect_local_versions).unwrap_or_default();
    if !detected.is_empty() {
        logs::info(format!("自动检测本地版本：新增 {} 条登记", detected.len()));
    }

    let interval = state::with_state(|s| s.config.log_refresh_interval)
        .unwrap_or(1000)
        .min(u64::from(u32::MAX)) as u32;
    let interval = interval.clamp(LOG_REFRESH_MIN_MS, LOG_REFRESH_MAX_MS);
    let monitor = state::with_state(|s| s.config.auto_monitor).unwrap_or(true);

    unsafe {
        ShowWindow(hwnd, SW_SHOW);
        UpdateWindow(hwnd);
        if monitor {
            SetTimer(hwnd, TIMER_MONITOR, MONITOR_INTERVAL_MS, None);
        }
        SetTimer(hwnd, TIMER_LOG, interval, None);
        SetTimer(hwnd, TIMER_BLINK, BLINK_INTERVAL_MS, None);
        SetTimer(hwnd, TIMER_STATS, STATS_INTERVAL_MS, None);
    }

    // 先采一次样本，控制中心打开时波形图就有基线。
    state::with_state(|state| state.monitor.sample());

    let tooltip =
        state::with_state(|state| format!("RT Server Manager · {}", state.service_status_text()))
            .unwrap_or_else(|| "RT Server Manager".to_string());
    if let Err(error) = tray::add(hwnd, &tooltip, icon) {
        logs::warn(format!("创建托盘图标失败：{error}"));
    }

    message_loop()
}

/// 单实例保护：已有实例在运行时激活其主窗口并返回 false。
fn acquire_single_instance() -> bool {
    let name = platform::wide(INSTANCE_MUTEX);
    let handle = unsafe { CreateMutexW(ptr::null_mut(), 0, name.as_ptr()) };
    if handle.is_null() {
        return true;
    }
    let error = unsafe { GetLastError() };
    if error != ERROR_ALREADY_EXISTS {
        // 句柄有意不调用 CloseHandle：随进程退出由系统回收，用于全程保持单实例。
        return true;
    }

    let class_name = platform::wide(WINDOW_CLASS);
    let existing = unsafe { FindWindowW(class_name.as_ptr(), ptr::null()) };
    if !existing.is_null() {
        unsafe {
            ShowWindow(existing, SW_RESTORE);
            SetForegroundWindow(existing);
        }
    }
    false
}

/// 加载 exe 内嵌的猫头图标（资源 ID 1）；失败时回退到系统默认应用图标。
fn load_app_icon(instance: HINSTANCE) -> HICON {
    let icon = unsafe {
        LoadImageW(
            instance,
            1usize as *const u16,
            IMAGE_ICON,
            0,
            0,
            LR_DEFAULTSIZE | LR_SHARED,
        ) as HICON
    };
    if icon.is_null() {
        unsafe { LoadIconW(ptr::null_mut(), IDI_APPLICATION) as HICON }
    } else {
        icon
    }
}

fn register_window_class(instance: HINSTANCE, icon: HICON) -> AppResult<()> {
    let class_name = platform::wide(WINDOW_CLASS);
    let class = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(window_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: instance,
        hIcon: icon,
        hCursor: unsafe { LoadCursorW(ptr::null_mut(), IDC_ARROW) },
        hbrBackground: ptr::null_mut(),
        lpszMenuName: ptr::null(),
        lpszClassName: class_name.as_ptr(),
    };

    let atom = unsafe { RegisterClassW(&class) };
    if atom == 0 {
        return Err(AppError::win32("注册窗口类失败"));
    }
    Ok(())
}

fn create_main_window(instance: HINSTANCE) -> AppResult<HWND> {
    let class_name = platform::wide(WINDOW_CLASS);
    let title = platform::wide(WINDOW_TITLE);
    let dpi = unsafe { GetDpiForSystem() };

    let mut frame = RECT {
        left: 0,
        top: 0,
        right: scale(DEFAULT_CLIENT_WIDTH, dpi),
        bottom: scale(DEFAULT_CLIENT_HEIGHT, dpi),
    };
    unsafe {
        AdjustWindowRectEx(&mut frame, WS_OVERLAPPEDWINDOW, 0, 0);
    }

    // 首次启动时在屏幕工作区内居中显示。
    let mut work = RECT::default();
    let got_work_area =
        unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut work as *mut RECT as *mut _, 0) };
    let (x, y) = if got_work_area != 0 {
        let width = frame.right - frame.left;
        let height = frame.bottom - frame.top;
        (
            work.left + ((work.right - work.left) - width) / 2,
            work.top + ((work.bottom - work.top) - height) / 2,
        )
    } else {
        (CW_USEDEFAULT, CW_USEDEFAULT)
    };

    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            x,
            y,
            frame.right - frame.left,
            frame.bottom - frame.top,
            ptr::null_mut(),
            ptr::null_mut(),
            instance,
            ptr::null(),
        )
    };

    if hwnd.is_null() {
        return Err(AppError::win32("创建主窗口失败"));
    }
    Ok(hwnd)
}

fn message_loop() -> AppResult<()> {
    let mut message = MSG::default();
    loop {
        let result = unsafe { GetMessageW(&mut message, ptr::null_mut(), 0, 0) };
        if result == -1 {
            return Err(AppError::win32("读取窗口消息失败"));
        }
        if result == 0 {
            return Ok(());
        }
        unsafe {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_PAINT => {
            paint(hwnd);
            0
        }
        WM_ERASEBKGND => 1,
        WM_SIZE => {
            invalidate(hwnd);
            0
        }
        WM_DPICHANGED => {
            let dpi = (wparam & 0xFFFF) as u32;
            state::with_state(|state| state.ui.set_dpi(dpi));
            let suggested = lparam as *const RECT;
            if !suggested.is_null() {
                let bounds = unsafe { *suggested };
                unsafe {
                    SetWindowPos(
                        hwnd,
                        ptr::null_mut(),
                        bounds.left,
                        bounds.top,
                        bounds.right - bounds.left,
                        bounds.bottom - bounds.top,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
            }
            invalidate(hwnd);
            0
        }
        WM_GETMINMAXINFO => {
            let info = lparam as *mut MINMAXINFO;
            if !info.is_null() {
                let dpi = state::with_state(|state| state.ui.dpi()).unwrap_or(96);
                unsafe {
                    (*info).ptMinTrackSize = POINT {
                        x: scale(MIN_CLIENT_WIDTH, dpi),
                        y: scale(MIN_CLIENT_HEIGHT, dpi),
                    };
                }
            }
            0
        }
        WM_MOUSEMOVE => {
            update_hover(hwnd, lparam);
            0
        }
        WM_MOUSELEAVE => {
            state::with_state(|state| {
                state.ui.set_tracking_mouse(false);
                state.ui.set_hover(None);
                state.ui.clear_page_hover();
            });
            invalidate(hwnd);
            0
        }
        WM_TIMER => {
            match wparam {
                TIMER_LOG => on_log_timer(hwnd),
                TIMER_BLINK => on_blink_timer(hwnd),
                TIMER_STATS => on_stats_timer(hwnd),
                TIMER_TOAST => on_toast_timer(hwnd),
                _ => on_monitor_timer(hwnd),
            }
            0
        }
        WM_MOUSEWHEEL => {
            handle_wheel(hwnd, wparam, lparam);
            0
        }
        tray::WM_TRAY => {
            handle_tray_message(hwnd, lparam);
            0
        }
        WM_COMMAND => {
            handle_tray_command(hwnd, wparam & 0xFFFF);
            0
        }
        tasks::WM_APP_TASK_DONE => {
            drain_tasks(hwnd);
            0
        }
        WM_LBUTTONDOWN => {
            handle_click(hwnd, lparam);
            0
        }
        WM_CLOSE => {
            let minimize =
                state::with_state(|state| state.config.minimize_to_tray).unwrap_or(false);
            if minimize {
                unsafe {
                    ShowWindow(hwnd, SW_HIDE);
                }
                state::with_state(|state| {
                    state.set_status("已隐藏到系统托盘，双击托盘图标可恢复".to_string())
                });
            } else {
                request_exit(hwnd);
            }
            0
        }
        WM_DESTROY => {
            tray::remove(hwnd);
            unsafe {
                PostQuitMessage(0);
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

fn paint(hwnd: HWND) {
    let mut paint_struct = PAINTSTRUCT::default();
    unsafe {
        let hdc = BeginPaint(hwnd, &mut paint_struct);
        if !hdc.is_null() {
            render(hwnd, hdc);
            EndPaint(hwnd, &paint_struct);
        }
    }
}

fn render(hwnd: HWND, target: HDC) {
    let mut client = RECT::default();
    unsafe {
        GetClientRect(hwnd, &mut client);
    }
    let width = client.right - client.left;
    let height = client.bottom - client.top;
    if width <= 0 || height <= 0 {
        return;
    }

    let snapshot = match state::with_state(|state| {
        let fonts = state.ui.fonts();
        let (log_lines, log_path, log_size, log_error, log_dropped) = match state.logs.tail.as_ref()
        {
            Some(tail) => (
                log_center::filter_lines(tail.lines(), &state.logs.keyword, state.logs.level),
                tail.path().display().to_string(),
                log_center::format_size(tail.size),
                tail.error.clone(),
                tail.dropped,
            ),
            None => (
                Vec::new(),
                state
                    .logs
                    .selected_source()
                    .map(|source| source.path.display().to_string())
                    .unwrap_or_default(),
                String::new(),
                None,
                false,
            ),
        };
        Snapshot {
            page: state.page,
            hover: state.ui.hover(),
            hover_action: state.ui.hover_action(),
            hover_row: state.ui.hover_row(),
            hover_nginx_action: state.ui.hover_nginx_action(),
            hover_nginx_row: state.ui.hover_nginx_row(),
            hover_site_action: state.ui.hover_site_action(),
            hover_site_row: state.ui.hover_site_row(),
            hover_dashboard_action: state.ui.hover_dashboard_action(),
            hover_log_action: state.ui.hover_log_action(),
            log_sources: state.logs.sources.clone(),
            log_selected: state.logs.selected.clone(),
            log_source_scroll: state.logs.source_scroll,
            log_paused: state.logs.paused,
            log_keyword: state.logs.keyword.clone(),
            log_level: state.logs.level,
            log_path,
            log_size,
            log_error,
            log_dropped,
            log_lines,
            log_scroll: state.logs.scroll,
            recent_logs: {
                // 只保留配置检测、服务启停与异常信息，切换页面等界面日志不展示。
                let mut lines: Vec<String> = logs::tail_lines(state.paths.base_dir(), 60)
                    .into_iter()
                    .filter(|line| !line.contains("切换到页面"))
                    .collect();
                if lines.len() > 8 {
                    lines.drain(..lines.len() - 8);
                }
                lines
            },
            monitor_samples: state.monitor.samples.clone(),
            hover_diagnosis_action: state.ui.hover_diagnosis_action(),
            diag_items: state
                .diagnosis
                .report
                .as_ref()
                .map(|report| report.items.clone())
                .unwrap_or_default(),
            diag_selected: state.diagnosis.selected,
            diag_running: state.diagnosis.running,
            diag_scroll: state.diagnosis.scroll,
            diag_summary: state
                .diagnosis
                .report
                .as_ref()
                .map(|report| report.summary())
                .unwrap_or_default(),
            diag_has_report: state.diagnosis.report.is_some(),
            diag_generated_at: state
                .diagnosis
                .report
                .as_ref()
                .map(|report| report.generated_at.clone())
                .unwrap_or_default(),
            hover_settings_action: state.ui.hover_settings_action(),
            hover_soft_row: state.ui.hover_soft_row(),
            topmost: state.topmost,
            hover_topmost: state.ui.hover_topmost(),
            soft_categories: crate::soft::categories(),
            soft_category: state.soft.category,
            soft_installed: state.soft.installed.clone(),
            soft_progress: state.soft.progress.clone(),
            soft_active: state.soft.active.clone(),
            settings_backups: state.settings.backups.clone(),
            settings_selected: state.settings.selected,
            settings_scroll: state.settings.scroll,
            settings_backup_dir: state.paths.backup_dir().display().to_string(),
            dpi: state.ui.dpi(),
            fonts,
            config: state.config.clone(),
            outcome: state.config_outcome.clone(),
            service_text: state.service_status_text(),
            running: state.nginx.is_some() || !state.fastcgi.is_empty(),
            blink_on: BLINK_ON.load(Ordering::Relaxed),
            php_versions: state.php_versions.clone(),
            fastcgi: state.fastcgi.clone(),
            selected_php: state.selected_php.clone(),
            nginx_versions: state.nginx_versions.clone(),
            nginx: state.nginx.clone(),
            selected_nginx: state.selected_nginx.clone(),
            sites: state.sites.clone(),
            selected_site: state.selected_site.clone(),
            sites_load_error: state.sites_load_error.clone(),
            status_message: state.status_message.clone(),
            php_load_error: state.php_load_error.clone(),
            nginx_load_error: state.nginx_load_error.clone(),
            busy: state.busy,
            toast: state
                .toast
                .clone()
                .filter(|toast| toast.expires > std::time::Instant::now()),
            env_progress: state.env.clone(),
        }
    }) {
        Some(snapshot) => snapshot,
        None => return,
    };

    let theme = Theme::for_config(&snapshot.config.theme);
    let layout = layout::compute(width, height, snapshot.dpi);
    let soft = crate::soft::SoftSnapshot {
        categories: snapshot.soft_categories,
        category: snapshot.soft_category,
        installed: &snapshot.soft_installed,
        progress: &snapshot.soft_progress,
        active: &snapshot.soft_active,
    };

    controls::draw_double_buffered(target, width, height, |memory| {
        controls::fill_rect(memory, &client, theme.window_bg);
        navigation::draw(
            memory,
            &layout,
            &theme,
            &snapshot.fonts,
            snapshot.page,
            snapshot.hover,
            snapshot.dpi,
        );
        pages::draw(
            memory,
            &layout,
            &theme,
            &PageContext {
                page: snapshot.page,
                config: &snapshot.config,
                dpi: snapshot.dpi,
                fonts: snapshot.fonts,
                php_versions: &snapshot.php_versions,
                fastcgi: &snapshot.fastcgi,
                selected_php: snapshot.selected_php.as_deref(),
                nginx_versions: &snapshot.nginx_versions,
                nginx: snapshot.nginx.as_ref(),
                selected_nginx: snapshot.selected_nginx.as_deref(),
                sites: &snapshot.sites,
                selected_site: snapshot.selected_site.as_deref(),
                status_message: &snapshot.status_message,
                env_progress: snapshot.env_progress.as_ref(),
                php_load_error: snapshot.php_load_error.as_deref(),
                nginx_load_error: snapshot.nginx_load_error.as_deref(),
                sites_load_error: snapshot.sites_load_error.as_deref(),
                busy: snapshot.busy,
                hover_action: snapshot.hover_action,
                hover_row: snapshot.hover_row,
                hover_nginx_action: snapshot.hover_nginx_action,
                hover_nginx_row: snapshot.hover_nginx_row,
                hover_site_action: snapshot.hover_site_action,
                hover_site_row: snapshot.hover_site_row,
                hover_dashboard_action: snapshot.hover_dashboard_action,
                hover_log_action: snapshot.hover_log_action,
                log_sources: &snapshot.log_sources,
                log_selected: snapshot.log_selected.as_deref(),
                log_source_scroll: snapshot.log_source_scroll,
                log_paused: snapshot.log_paused,
                log_keyword: &snapshot.log_keyword,
                log_level: snapshot.log_level,
                log_path: &snapshot.log_path,
                log_size: &snapshot.log_size,
                log_error: snapshot.log_error.as_deref(),
                log_dropped: snapshot.log_dropped,
                log_lines: &snapshot.log_lines,
                log_scroll: snapshot.log_scroll,
                recent_logs: &snapshot.recent_logs,
                monitor_samples: &snapshot.monitor_samples,
                diag_items: &snapshot.diag_items,
                diag_selected: snapshot.diag_selected,
                diag_running: snapshot.diag_running,
                diag_scroll: snapshot.diag_scroll,
                diag_summary: &snapshot.diag_summary,
                diag_has_report: snapshot.diag_has_report,
                diag_generated_at: &snapshot.diag_generated_at,
                hover_diagnosis_action: snapshot.hover_diagnosis_action,
                settings_backups: &snapshot.settings_backups,
                settings_selected: snapshot.settings_selected,
                settings_scroll: snapshot.settings_scroll,
                settings_backup_dir: &snapshot.settings_backup_dir,
                hover_settings_action: snapshot.hover_settings_action,
                soft: &soft,
                hover_soft_row: snapshot.hover_soft_row,
            },
        );
        draw_topmost_button(
            memory,
            &layout,
            &theme,
            &snapshot.fonts,
            snapshot.dpi,
            snapshot.topmost,
            snapshot.hover_topmost,
        );
        draw_status_bar(memory, &layout, &theme, &snapshot);
        if let Some(toast) = snapshot.toast.as_ref() {
            pages::draw_toast(
                memory,
                &layout,
                &theme,
                &snapshot.fonts,
                snapshot.dpi,
                toast,
            );
        }
    });
}

fn hit_rect(area: &RECT, x: i32, y: i32) -> bool {
    x >= area.left && x < area.right && y >= area.top && y < area.bottom
}

/// 内容区右上角的「置顶」按钮，绘制与命中测试共用。
fn topmost_rect(layout: &Layout, dpi: u32) -> RECT {
    let padding = scale(layout::CONTENT_PADDING, dpi);
    let width = scale(56, dpi);
    let height = scale(26, dpi);
    let right = layout.content.right - padding;
    let top = layout.content.top + padding + scale(2, dpi);
    controls::rect(right - width, top, right, top + height)
}

/// 置顶按钮：未启用时白底描边，启用后使用主题强调色。
fn draw_topmost_button(
    hdc: HDC,
    layout: &Layout,
    theme: &Theme,
    fonts: &FontSet,
    dpi: u32,
    active: bool,
    hovered: bool,
) {
    let area = topmost_rect(layout, dpi);
    let radius = scale(13, dpi);
    let (fill, border, text) = if active {
        let fill = if hovered {
            crate::ui::theme::mix(theme.accent, crate::ui::theme::rgb(0, 0, 0), 0.08)
        } else {
            theme.accent
        };
        (fill, theme.accent, theme.accent_text)
    } else if hovered {
        (theme.nav_item_hover, theme.accent, theme.text_primary)
    } else {
        (theme.card_bg, theme.card_border, theme.text_secondary)
    };
    controls::fill_round_rect(hdc, &area, radius, fill);
    controls::stroke_round_rect(hdc, &area, radius, border, 1);
    controls::draw_text(
        hdc,
        "置顶",
        area,
        fonts.small(),
        text,
        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
    );
}

/// 切换窗口置顶；置顶后窗口不会再被其他应用盖住。
fn toggle_topmost(hwnd: HWND) {
    let topmost = state::with_state(|state| {
        state.topmost = !state.topmost;
        state.topmost
    })
    .unwrap_or(false);
    unsafe {
        SetWindowPos(
            hwnd,
            if topmost {
                HWND_TOPMOST
            } else {
                HWND_NOTOPMOST
            },
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
        BringWindowToTop(hwnd);
        SetForegroundWindow(hwnd);
    }
    state::with_state(|state| {
        state.set_status(if topmost {
            "窗口已置顶".to_string()
        } else {
            "已取消窗口置顶".to_string()
        })
    });
    invalidate(hwnd);
}

fn draw_status_bar(hdc: HDC, layout: &Layout, theme: &Theme, snapshot: &Snapshot) {
    let status = layout.status;
    controls::fill_rect(hdc, &status, theme.status_bg);
    controls::hline(
        hdc,
        status.left,
        status.right,
        status.top,
        theme.status_border,
        scale(1, snapshot.dpi).max(1),
    );

    let padding = scale(16, snapshot.dpi);
    let width = status.right - status.left;
    let left_right = status.left + width * 42 / 100;
    let middle_right = status.left + width * 76 / 100;

    let left = RECT {
        left: status.left + padding,
        top: status.top,
        right: left_right,
        bottom: status.bottom,
    };
    let status_flags = DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS;

    // 有服务在运行时，把「运行中」之后的内容整体右移，为闪烁圆点留出空间。
    let running_split = snapshot
        .running
        .then(|| snapshot.service_text.find("运行中"))
        .flatten()
        .map(|index| index + "运行中".len());

    match running_split {
        Some(split) => {
            let (prefix, rest) = snapshot.service_text.split_at(split);
            controls::draw_text(
                hdc,
                prefix,
                left,
                snapshot.fonts.small(),
                theme.status_text,
                status_flags,
            );

            let (prefix_width, _) = controls::text_size(hdc, prefix, snapshot.fonts.small());
            let gap = scale(3, snapshot.dpi);
            let diameter = scale(11, snapshot.dpi).max(8);
            let center_x = left.left + prefix_width + gap + diameter / 2;
            let center_y = (status.top + status.bottom) / 2;
            let dot = controls::rect(
                center_x - diameter / 2,
                center_y - diameter / 2,
                center_x - diameter / 2 + diameter,
                center_y - diameter / 2 + diameter,
            );
            if dot.right < left.right {
                let color = if snapshot.blink_on {
                    theme.success
                } else {
                    theme.success_soft
                };
                controls::fill_ellipse(hdc, &dot, color);
            }

            let rest_area = RECT {
                left: dot.right + gap,
                top: status.top,
                right: left_right,
                bottom: status.bottom,
            };
            controls::draw_text(
                hdc,
                rest,
                rest_area,
                snapshot.fonts.small(),
                theme.status_text,
                status_flags,
            );
        }
        None => controls::draw_text(
            hdc,
            &snapshot.service_text,
            left,
            snapshot.fonts.small(),
            theme.status_text,
            status_flags,
        ),
    }

    let config_text = snapshot.outcome.display_text();
    let config_color = if matches!(snapshot.outcome, ConfigLoadOutcome::Damaged { .. }) {
        theme.danger
    } else {
        theme.text_muted
    };
    let middle = RECT {
        left: left_right,
        top: status.top,
        right: middle_right,
        bottom: status.bottom,
    };
    controls::draw_text(
        hdc,
        &config_text,
        middle,
        snapshot.fonts.small(),
        config_color,
        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
    );

    let right = RECT {
        left: middle_right,
        top: status.top,
        right: status.right - padding,
        bottom: status.bottom,
    };
    controls::draw_text(
        hdc,
        WINDOW_TITLE,
        right,
        snapshot.fonts.small(),
        theme.text_muted,
        DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
    );
}

fn update_hover(hwnd: HWND, lparam: LPARAM) {
    let (x, y) = mouse_position(lparam);
    let (width, height) = client_size(hwnd);

    let needs_tracking = state::with_state(|state| !state.ui.is_tracking_mouse()).unwrap_or(false);
    if needs_tracking {
        let mut track = TRACKMOUSEEVENT {
            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE,
            hwndTrack: hwnd,
            dwHoverTime: 0,
        };
        unsafe {
            TrackMouseEvent(&mut track);
        }
        state::with_state(|state| state.ui.set_tracking_mouse(true));
    }

    let changed = state::with_state(|state| {
        let layout = layout::compute(width, height, state.ui.dpi());
        let nav_hover = layout.nav_page_at(x, y);
        let mut changed = state.ui.set_hover(nav_hover);

        let (action, row) = if state.page == NavPage::Php && nav_hover.is_none() {
            let data = php_page_data(state);
            let view = php_page::build(&layout, state.ui.dpi(), &data);
            (
                php_page::hit_action(&view, x, y),
                php_page::hit_row(&view, x, y),
            )
        } else {
            (None, None)
        };
        changed |= state.ui.set_page_hover(action, row);

        let (nginx_action, nginx_row) = if state.page == NavPage::Nginx && nav_hover.is_none() {
            let data = nginx_page_data(state);
            let view = nginx_page::build(&layout, state.ui.dpi(), &data);
            (
                nginx_page::hit_action(&view, x, y),
                nginx_page::hit_row(&view, x, y),
            )
        } else {
            (None, None)
        };
        changed |= state.ui.set_nginx_hover(nginx_action, nginx_row);

        let (site_action, site_row) = if state.page == NavPage::Sites && nav_hover.is_none() {
            let data = sites_page_data(state);
            let view = sites_page::build(&layout, state.ui.dpi(), &data);
            (
                sites_page::hit_action(&view, x, y),
                sites_page::hit_row(&view, x, y),
            )
        } else {
            (None, None)
        };
        changed |= state.ui.set_site_hover(site_action, site_row);

        let dashboard_action = if state.page == NavPage::Dashboard && nav_hover.is_none() {
            let body = pages::content_body(&layout, state.ui.dpi());
            let view = dashboard_page::build(
                body,
                state.ui.dpi(),
                state.busy,
                state.nginx.is_some() || !state.fastcgi.is_empty(),
                state.env.as_ref(),
            );
            dashboard_page::hit_action(&view, x, y)
        } else {
            None
        };
        changed |= state.ui.set_dashboard_hover(dashboard_action);

        let log_action = if state.page == NavPage::Logs && nav_hover.is_none() {
            let view = logs_view(state, &layout);
            logs_page::hit_action(&view, x, y)
        } else {
            None
        };
        changed |= state.ui.set_log_hover(log_action);

        let diagnosis_action = if state.page == NavPage::Diagnostics && nav_hover.is_none() {
            let view = diagnosis_view(state, &layout);
            diagnosis_page::hit_action(&view, x, y)
        } else {
            None
        };
        changed |= state.ui.set_diagnosis_hover(diagnosis_action);

        let settings_action = if state.page == NavPage::Settings && nav_hover.is_none() {
            let view = settings_view(state, &layout);
            settings_page::hit_action(&view, x, y)
        } else {
            None
        };
        changed |= state.ui.set_settings_hover(settings_action);

        let soft_row = if state.page == NavPage::Software && nav_hover.is_none() {
            let data = soft_snapshot(state);
            let view = soft_page::build(&layout, state.ui.dpi(), &data);
            soft_page::hit_row(&view, x, y)
        } else {
            None
        };
        changed |= state.ui.set_soft_hover(soft_row);
        let topmost_hover =
            nav_hover.is_none() && hit_rect(&topmost_rect(&layout, state.ui.dpi()), x, y);
        changed |= state.ui.set_topmost_hover(topmost_hover);
        changed
    })
    .unwrap_or(false);

    if changed {
        invalidate(hwnd);
    }
}

fn handle_click(hwnd: HWND, lparam: LPARAM) {
    let (x, y) = mouse_position(lparam);
    let (width, height) = client_size(hwnd);

    let target = state::with_state(|state| {
        let layout = layout::compute(width, height, state.ui.dpi());
        if let Some(page) = layout.nav_page_at(x, y) {
            return Some(ClickTarget::Nav(page));
        }
        if hit_rect(&topmost_rect(&layout, state.ui.dpi()), x, y) {
            return Some(ClickTarget::ToggleTopmost);
        }
        match state.page {
            NavPage::Php => {
                let data = php_page_data(state);
                let view = php_page::build(&layout, state.ui.dpi(), &data);
                if let Some(action) = php_page::hit_action(&view, x, y) {
                    return Some(ClickTarget::PhpAction(action));
                }
                php_page::hit_row(&view, x, y).map(ClickTarget::PhpRow)
            }
            NavPage::Nginx => {
                let data = nginx_page_data(state);
                let view = nginx_page::build(&layout, state.ui.dpi(), &data);
                if let Some(action) = nginx_page::hit_action(&view, x, y) {
                    return Some(ClickTarget::NginxAction(action));
                }
                nginx_page::hit_row(&view, x, y).map(ClickTarget::NginxRow)
            }
            NavPage::Sites => {
                let data = sites_page_data(state);
                let view = sites_page::build(&layout, state.ui.dpi(), &data);
                if let Some(action) = sites_page::hit_action(&view, x, y) {
                    return Some(ClickTarget::SiteAction(action));
                }
                sites_page::hit_row(&view, x, y).map(ClickTarget::SiteRow)
            }
            NavPage::Dashboard => {
                let body = pages::content_body(&layout, state.ui.dpi());
                let view = dashboard_page::build(
                    body,
                    state.ui.dpi(),
                    state.busy,
                    state.nginx.is_some() || !state.fastcgi.is_empty(),
                    state.env.as_ref(),
                );
                dashboard_page::hit_action(&view, x, y).map(ClickTarget::DashboardAction)
            }
            NavPage::Logs => {
                let view = logs_view(state, &layout);
                if let Some(action) = logs_page::hit_action(&view, x, y) {
                    return Some(ClickTarget::LogAction(action));
                }
                logs_page::hit_row(&view, x, y).map(ClickTarget::LogRow)
            }
            NavPage::Diagnostics => {
                let view = diagnosis_view(state, &layout);
                if let Some(action) = diagnosis_page::hit_action(&view, x, y) {
                    return Some(ClickTarget::DiagAction(action));
                }
                diagnosis_page::hit_row(&view, x, y).map(ClickTarget::DiagRow)
            }
            NavPage::Settings => {
                let view = settings_view(state, &layout);
                if let Some(action) = settings_page::hit_action(&view, x, y) {
                    return Some(ClickTarget::SettingsAction(action));
                }
                settings_page::hit_row(&view, x, y).map(ClickTarget::SettingsRow)
            }
            NavPage::Software => {
                let data = soft_snapshot(state);
                let view = soft_page::build(&layout, state.ui.dpi(), &data);
                if let Some(index) = soft_page::hit_tab(&view, x, y) {
                    return Some(ClickTarget::SoftTab(index));
                }
                if let Some(index) = soft_page::hit_open(&view, x, y) {
                    return Some(ClickTarget::SoftOpen(index));
                }
                soft_page::hit_action(&view, x, y)
                    .map(|(index, action)| ClickTarget::SoftItem(index, action))
            }
        }
    })
    .flatten();

    match target {
        Some(ClickTarget::Nav(page)) => switch_page(hwnd, page),
        Some(ClickTarget::PhpAction(action)) => handle_php_action(hwnd, action),
        Some(ClickTarget::PhpRow(index)) => select_php_row(hwnd, index),
        Some(ClickTarget::NginxAction(action)) => handle_nginx_action(hwnd, action),
        Some(ClickTarget::NginxRow(index)) => select_nginx_row(hwnd, index),
        Some(ClickTarget::SiteAction(action)) => handle_site_action(hwnd, action),
        Some(ClickTarget::SiteRow(index)) => select_site_row(hwnd, index),
        Some(ClickTarget::DashboardAction(action)) => handle_dashboard_action(hwnd, action),
        Some(ClickTarget::LogAction(action)) => handle_log_action(hwnd, action),
        Some(ClickTarget::LogRow(index)) => select_log_row(hwnd, index),
        Some(ClickTarget::DiagAction(action)) => handle_diagnosis_action(hwnd, action),
        Some(ClickTarget::DiagRow(index)) => select_diag_row(hwnd, index),
        Some(ClickTarget::SettingsAction(action)) => handle_settings_action(hwnd, action),
        Some(ClickTarget::SettingsRow(index)) => select_settings_row(hwnd, index),
        Some(ClickTarget::SoftTab(index)) => select_soft_tab(hwnd, index),
        Some(ClickTarget::SoftItem(index, action)) => handle_soft_action(hwnd, index, action),
        Some(ClickTarget::SoftOpen(index)) => open_soft_dir(hwnd, index),
        Some(ClickTarget::ToggleTopmost) => toggle_topmost(hwnd),
        None => {}
    }
}

enum ClickTarget {
    Nav(NavPage),
    PhpAction(PhpAction),
    PhpRow(usize),
    NginxAction(NginxAction),
    NginxRow(usize),
    SiteAction(SiteAction),
    SiteRow(usize),
    DashboardAction(DashboardAction),
    LogAction(LogsAction),
    LogRow(usize),
    DiagAction(DiagnosisAction),
    DiagRow(usize),
    SettingsAction(SettingsAction),
    SettingsRow(usize),
    SoftTab(usize),
    SoftItem(usize, SoftAction),
    SoftOpen(usize),
    ToggleTopmost,
}

fn php_page_data(state: &state::AppState) -> php_page::PhpPageData<'_> {
    php_page::PhpPageData {
        versions: &state.php_versions,
        fastcgi: &state.fastcgi,
        selected: state.selected_php.as_deref(),
        status_message: &state.status_message,
        load_error: state.php_load_error.as_deref(),
        busy: state.busy,
    }
}

fn nginx_page_data(state: &state::AppState) -> nginx_page::NginxPageData<'_> {
    nginx_page::NginxPageData {
        versions: &state.nginx_versions,
        instance: state.nginx.as_ref(),
        selected: state.selected_nginx.as_deref(),
        default_nginx_id: state.config.default_nginx_version_id.as_deref(),
        status_message: &state.status_message,
        load_error: state.nginx_load_error.as_deref(),
        busy: state.busy,
    }
}

fn sites_page_data(state: &state::AppState) -> sites_page::SitesPageData<'_> {
    sites_page::SitesPageData {
        sites: &state.sites,
        php_versions: &state.php_versions,
        selected: state.selected_site.as_deref(),
        nginx_running: state.nginx.is_some(),
        status_message: &state.status_message,
        load_error: state.sites_load_error.as_deref(),
        busy: state.busy,
    }
}

fn switch_page(hwnd: HWND, page: NavPage) {
    state::with_state(|state| {
        state.page = page;
        state.ui.clear_page_hover();
        if page == NavPage::Logs {
            actions::sync_log_sources(state);
            if let Some(id) = state.logs.selected.clone() {
                if state.logs.tail.is_none() {
                    actions::select_log_source(state, &id);
                }
            }
        }
        if page == NavPage::Settings {
            actions::refresh_backups(state);
        }
        // 进入软件管理页时重新扫描安装目录，避免展示过期的安装状态。
        if page == NavPage::Software {
            actions::refresh_soft(state);
        }
    });
    invalidate(hwnd);
}

fn soft_snapshot(state: &state::AppState) -> crate::soft::SoftSnapshot<'_> {
    crate::soft::SoftSnapshot {
        categories: crate::soft::categories(),
        category: state.soft.category,
        installed: &state.soft.installed,
        progress: &state.soft.progress,
        active: &state.soft.active,
    }
}

/// 按「自动检测服务状态」设置启用或停用巡检定时器。
fn apply_monitor_timer(hwnd: HWND) {
    let enabled = state::with_state(|state| state.config.auto_monitor).unwrap_or(true);
    unsafe {
        if enabled {
            SetTimer(hwnd, TIMER_MONITOR, MONITOR_INTERVAL_MS, None);
        } else {
            KillTimer(hwnd, TIMER_MONITOR);
        }
    }
}

/// 闪烁定时器：服务运行中时切换绿点相位并重绘。
fn on_blink_timer(hwnd: HWND) {
    let running = state::with_state(|state| state.nginx.is_some() || !state.fastcgi.is_empty())
        .unwrap_or(false);
    if !running {
        BLINK_ON.store(true, Ordering::Relaxed);
        return;
    }
    BLINK_ON.fetch_xor(true, Ordering::Relaxed);
    invalidate(hwnd);
}

/// 显示页面内提示（成功样式）并启动淡入淡出定时器。
fn show_toast(hwnd: HWND, message: impl Into<String>) {
    state::with_state(|app| app.toast(message));
    ensure_toast_timer(hwnd);
    invalidate(hwnd);
}

/// 显示页面内提示（错误样式）。
fn show_error_toast(hwnd: HWND, message: impl Into<String>) {
    state::with_state(|app| app.show_toast(message, ToastKind::Error));
    ensure_toast_timer(hwnd);
    invalidate(hwnd);
}

fn ensure_toast_timer(hwnd: HWND) {
    if TOAST_TIMER_ON.swap(true, Ordering::Relaxed) {
        return;
    }
    unsafe {
        SetTimer(hwnd, TIMER_TOAST, TOAST_INTERVAL_MS, None);
    }
}

/// 轻提示定时器：提示存在时按固定间隔重绘，结束后立即停止。
fn on_toast_timer(hwnd: HWND) {
    let active = state::with_state(|app| app.toast_active()).unwrap_or(false);
    if active {
        invalidate(hwnd);
        return;
    }
    TOAST_TIMER_ON.store(false, Ordering::Relaxed);
    unsafe {
        KillTimer(hwnd, TIMER_TOAST);
    }
    // 再重绘一帧，清掉淡出后残留的旧画面。
    invalidate(hwnd);
}

/// 日志页的视图（按钮与来源行几何），不读取日志内容。
fn logs_view(state: &state::AppState, layout: &Layout) -> logs_page::LogsView {
    let empty: [String; 0] = [];
    let data = logs_page::LogsPageData {
        sources: &state.logs.sources,
        selected: state.logs.selected.as_deref(),
        source_scroll: state.logs.source_scroll,
        paused: state.logs.paused,
        keyword: &state.logs.keyword,
        level: state.logs.level,
        path_text: String::new(),
        size_text: String::new(),
        error: None,
        dropped: false,
        lines: &empty,
        scroll: 0,
    };
    logs_page::build(layout, state.ui.dpi(), &data)
}

fn on_log_timer(hwnd: HWND) {
    let changed = state::with_state(actions::poll_log).unwrap_or(false);
    if changed {
        invalidate(hwnd);
    }
}

fn handle_wheel(hwnd: HWND, wparam: WPARAM, lparam: LPARAM) {
    let delta = (((wparam >> 16) & 0xFFFF) as u16) as i16;
    if delta == 0 {
        return;
    }

    let mut point = POINT {
        x: (lparam as i32) & 0xFFFF,
        y: ((lparam as i32) >> 16) & 0xFFFF,
    };
    // WM_MOUSEWHEEL 使用屏幕坐标，需要转换为客户区坐标。
    unsafe {
        ScreenToClient(hwnd, &mut point);
    }

    let (width, height) = client_size(hwnd);
    let changed = state::with_state(|state| {
        if state.page == NavPage::Diagnostics {
            let total = state
                .diagnosis
                .report
                .as_ref()
                .map_or(0, |report| report.items.len());
            let max = total.saturating_sub(1);
            let next = if delta > 0 {
                state.diagnosis.scroll.saturating_sub(3)
            } else {
                (state.diagnosis.scroll + 3).min(max)
            };
            if next == state.diagnosis.scroll {
                return false;
            }
            state.diagnosis.scroll = next;
            return true;
        }
        if state.page == NavPage::Settings {
            let max = state.settings.backups.len().saturating_sub(1);
            let next = if delta > 0 {
                state.settings.scroll.saturating_sub(3)
            } else {
                (state.settings.scroll + 3).min(max)
            };
            if next == state.settings.scroll {
                return false;
            }
            state.settings.scroll = next;
            return true;
        }
        if state.page != NavPage::Logs {
            return false;
        }
        let layout = layout::compute(width, height, state.ui.dpi());
        let body = pages::content_body(&layout, state.ui.dpi());
        let list_right = body.left + scale(230, state.ui.dpi());
        let over_list = point.x >= body.left && point.x < list_right;

        if over_list {
            let max = state.logs.sources.len().saturating_sub(1);
            let next = if delta > 0 {
                state.logs.source_scroll.saturating_sub(3)
            } else {
                (state.logs.source_scroll + 3).min(max)
            };
            if next == state.logs.source_scroll {
                return false;
            }
            state.logs.source_scroll = next;
            return true;
        }

        let line_count = state
            .logs
            .tail
            .as_ref()
            .map(|tail| {
                log_center::filter_lines(tail.lines(), &state.logs.keyword, state.logs.level).len()
            })
            .unwrap_or(0);
        let max = line_count.saturating_sub(1);
        let next = if delta > 0 {
            (state.logs.scroll + 3).min(max)
        } else {
            state.logs.scroll.saturating_sub(3)
        };
        if next == state.logs.scroll {
            return false;
        }
        state.logs.scroll = next;
        true
    })
    .unwrap_or(false);

    if changed {
        invalidate(hwnd);
    }
}

/// 诊断页视图（按钮与结果行几何），不构建日志类数据。
fn diagnosis_view(state: &state::AppState, layout: &Layout) -> diagnosis_page::DiagnosisView {
    let empty: [crate::diagnostics::CheckItem; 0] = [];
    let data = diagnosis_page::DiagnosisPageData {
        items: &empty,
        selected: state.diagnosis.selected,
        running: state.diagnosis.running,
        scroll: state.diagnosis.scroll,
        summary: "",
        has_report: state.diagnosis.report.is_some(),
        generated_at: "",
    };
    diagnosis_page::build(layout, state.ui.dpi(), &data)
}

fn select_diag_row(hwnd: HWND, index: usize) {
    state::with_state(|state| {
        if index
            < state
                .diagnosis
                .report
                .as_ref()
                .map_or(0, |report| report.items.len())
        {
            state.diagnosis.selected = index;
        }
    });
    invalidate(hwnd);
}

fn handle_diagnosis_action(hwnd: HWND, action: DiagnosisAction) {
    if action == DiagnosisAction::CopyReport {
        let text = state::with_state(|state| {
            state
                .diagnosis
                .report
                .as_ref()
                .map(|report| report.to_text())
        })
        .flatten();
        match text {
            Some(text) => match shell::copy_text(&text) {
                Ok(()) => {
                    state::with_state(|state| {
                        state.set_status("诊断报告已复制到剪贴板".to_string())
                    });
                    show_toast(hwnd, "诊断报告已复制到剪贴板");
                }
                Err(error) => dialogs::error(hwnd, "复制诊断报告失败", &error),
            },
            None => dialogs::info(hwnd, "复制诊断报告", "请先运行诊断。"),
        }
        invalidate(hwnd);
        return;
    }

    let (scope, label) = match action {
        DiagnosisAction::RunAll => (Scope::All, "一键诊断"),
        DiagnosisAction::RunPhp => (Scope::Php, "PHP 诊断"),
        DiagnosisAction::RunNginx => (Scope::Nginx, "Nginx 诊断"),
        DiagnosisAction::RunSites => (Scope::Sites, "网站诊断"),
        DiagnosisAction::RunPorts => (Scope::Ports, "端口诊断"),
        DiagnosisAction::CopyReport => return,
    };

    let input = state::with_state(|state| {
        if state.diagnosis.running {
            return None;
        }
        state.diagnosis.running = true;
        state.set_status(format!("正在执行{label}…"));
        Some(actions::diagnostics_input(state))
    })
    .flatten();

    let Some(input) = input else {
        return;
    };

    logs::info(format!("{label}：开始执行"));
    tasks::spawn_diagnostics(hwnd, input, scope);
    invalidate(hwnd);
}

/// 诊断结果回填：更新报告、选中项与状态栏。
fn handle_diagnosis(hwnd: HWND, report: Report) {
    let summary = report.summary();
    let succeeded = report.succeeded();
    logs::info(format!(
        "环境诊断结果：{summary}{}",
        if succeeded {
            ""
        } else {
            "（存在错误项）"
        }
    ));
    state::with_state(|state| {
        state.diagnosis.report = Some(report);
        state.diagnosis.running = false;
        state.diagnosis.selected = 0;
        state.diagnosis.scroll = 0;
        state.set_status(if succeeded {
            format!("环境诊断完成：{summary}")
        } else {
            format!("环境诊断完成，存在错误项：{summary}")
        });
    });
    invalidate(hwnd);
}

/// 设置页视图（开关 / 按钮 / 备份行几何）。
fn settings_view(state: &state::AppState, layout: &Layout) -> settings_page::SettingsView {
    let data = settings_page::SettingsPageData {
        config: &state.config,
        default_nginx: "-".to_string(),
        theme_label: pages::theme_label(&state.config.theme),
        os_rows: &[],
        backups: &state.settings.backups,
        selected: state.settings.selected,
        scroll: state.settings.scroll,
        backup_dir: "",
        message: "",
    };
    settings_page::build(layout, state.ui.dpi(), &data)
}

fn select_settings_row(hwnd: HWND, index: usize) {
    state::with_state(|state| {
        if index < state.settings.backups.len() {
            state.settings.selected = index;
        }
    });
    invalidate(hwnd);
}

fn handle_settings_action(hwnd: HWND, action: SettingsAction) {
    use crate::app::actions::SettingToggle;

    let result: Option<Result<String, String>> = match action {
        SettingsAction::ToggleTray => Some(state::with_state(|state| {
            actions::toggle_setting(state, SettingToggle::MinimizeToTray)
        }))
        .flatten(),
        SettingsAction::ToggleAutoBackup => Some(state::with_state(|state| {
            actions::toggle_setting(state, SettingToggle::AutoBackup)
        }))
        .flatten(),
        SettingsAction::ToggleAutoStart => Some(state::with_state(|state| {
            actions::toggle_setting(state, SettingToggle::AutoStart)
        }))
        .flatten(),
        SettingsAction::ToggleAutoMonitor => {
            let result = state::with_state(|state| {
                actions::toggle_setting(state, SettingToggle::AutoMonitor)
            });
            apply_monitor_timer(hwnd);
            result
        }
        SettingsAction::ManualBackup => Some(state::with_state(actions::create_backup)).flatten(),
        SettingsAction::RestoreBackup => {
            let target = state::with_state(|state| {
                actions::selected_backup(state)
                    .map(|entry| (state.settings.selected, entry.name.clone()))
            })
            .flatten();
            match target {
                Some((index, name)) => {
                    if dialogs::confirm_danger(
                        hwnd,
                        "恢复备份",
                        &format!(
                            "将使用备份「{name}」覆盖当前配置。\n恢复前会自动备份当前状态。\n\n确定继续吗？"
                        ),
                    ) {
                        Some(state::with_state(|state| {
                            actions::restore_backup(state, index)
                        }))
                        .flatten()
                    } else {
                        None
                    }
                }
                None => None,
            }
        }
        SettingsAction::DeleteBackup => {
            let target = state::with_state(|state| {
                actions::selected_backup(state)
                    .map(|entry| (state.settings.selected, entry.name.clone()))
            })
            .flatten();
            match target {
                Some((index, name)) => {
                    if dialogs::confirm_danger(
                        hwnd,
                        "删除备份",
                        &format!("确定删除备份「{name}」吗？此操作不可撤销。"),
                    ) {
                        Some(state::with_state(|state| {
                            actions::delete_backup(state, index)
                        }))
                        .flatten()
                    } else {
                        None
                    }
                }
                None => None,
            }
        }
        SettingsAction::OpenBackupDir => {
            let dir = state::with_state(|state| state.paths.backup_dir()).unwrap_or_default();
            if let Err(error) = shell::open_path(&dir) {
                dialogs::error(hwnd, "打开备份目录失败", &error);
            }
            None
        }
        SettingsAction::RefreshBackups => {
            state::with_state(actions::refresh_backups);
            None
        }
        SettingsAction::OpenHomepage => {
            if let Err(error) = shell::open_url(settings_page::HOMEPAGE_URL) {
                dialogs::error(hwnd, "打开项目主页失败", &error);
            }
            None
        }
    };

    match result {
        Some(Ok(message)) => {
            let message = state::with_state(|state| {
                state.set_status(message.clone());
                message
            })
            .unwrap_or_default();
            if !message.is_empty() {
                show_toast(hwnd, message);
            }
        }
        Some(Err(error)) => {
            logs::warn(format!("设置操作失败：{error}"));
            dialogs::error(hwnd, "设置操作失败", &error);
        }
        None => {}
    }
    invalidate(hwnd);
}

fn show_main_window(hwnd: HWND) {
    unsafe {
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
    }
}

/// 软件管理页点击的条目信息，避免在 UI 线程反复查询内置目录。
struct SoftTarget {
    key: String,
    display: String,
    name: String,
    cat_dir: String,
    url: String,
    installed: Option<PathBuf>,
}

/// 条目的 RT 登记归属：PHP / Nginx 版本需要同步移除登记。
enum SoftOwner {
    Php(String),
    Nginx(String),
    None,
}

fn soft_target(state: &state::AppState, index: usize) -> Option<SoftTarget> {
    let category = crate::soft::categories().get(state.soft.category)?;
    let item = category.items.get(index)?;
    let key = crate::soft::item_key(category, item);
    Some(SoftTarget {
        installed: state.soft.installed.get(&key).cloned(),
        key,
        display: item.name.clone(),
        name: item.name.clone(),
        cat_dir: category.cat_dir.clone(),
        url: item.url.clone(),
    })
}

fn select_soft_tab(hwnd: HWND, index: usize) {
    let changed = state::with_state(|state| {
        if state.soft.category == index || index >= crate::soft::categories().len() {
            return false;
        }
        state.soft.category = index;
        state.ui.set_soft_hover(None);
        true
    })
    .unwrap_or(false);
    if changed {
        invalidate(hwnd);
    }
}

/// 打开软件分类目录（如 `<程序目录>\nginx`），用于查看已下载的版本。
fn open_soft_dir(hwnd: HWND, index: usize) {
    let dir = state::with_state(|state| {
        let category = crate::soft::categories().get(state.soft.category)?;
        category.items.get(index)?;
        Some(state.paths.base_dir().join(&category.cat_dir))
    })
    .flatten();
    let Some(dir) = dir else {
        return;
    };
    if !dir.is_dir() {
        show_error_toast(hwnd, format!("目录不存在：{}", dir.display()));
        return;
    }
    if let Err(error) = shell::open_path(&dir) {
        show_error_toast(hwnd, format!("无法打开目录：{error}"));
    }
}

fn handle_soft_action(hwnd: HWND, index: usize, action: SoftAction) {
    let Some(target) = state::with_state(|state| soft_target(state, index)).flatten() else {
        return;
    };
    if state::with_state(|state| state.soft.is_active(&target.key)).unwrap_or(false) {
        return;
    }

    match action {
        SoftAction::Download => {
            let base = state::with_state(|state| {
                state.soft.begin(&target.key);
                state.set_status(format!("开始下载 {}", target.display));
                state.paths.base_dir().to_path_buf()
            });
            let Some(base) = base else {
                return;
            };
            logs::info(format!("开始下载 {}：{}", target.display, target.url));
            tasks::spawn_soft_download(
                hwnd,
                tasks::SoftJob {
                    key: target.key,
                    display: target.display,
                    name: target.name,
                    cat_dir: target.cat_dir,
                    url: target.url,
                    base,
                },
            );
            invalidate(hwnd);
        }
        SoftAction::Remove => remove_soft(hwnd, target),
    }
}

/// 卸载：运行中的版本拒绝删除，随后移除 RT 登记并在后台删除安装目录。
fn remove_soft(hwnd: HWND, target: SoftTarget) {
    let Some(dir) = target.installed.clone() else {
        show_error_toast(hwnd, format!("{} 未检测到安装目录", target.display));
        return;
    };

    let (owner, running) = state::with_state(|state| {
        if let Some(version) = state
            .php_versions
            .iter()
            .find(|version| crate::soft::same_path(std::path::Path::new(&version.root), &dir))
        {
            return (
                SoftOwner::Php(version.id.clone()),
                state.running_instance(&version.id).is_some(),
            );
        }
        if let Some(version) = state
            .nginx_versions
            .iter()
            .find(|version| crate::soft::same_path(std::path::Path::new(&version.root), &dir))
        {
            return (
                SoftOwner::Nginx(version.id.clone()),
                state.nginx_running(&version.id),
            );
        }
        (SoftOwner::None, false)
    })
    .unwrap_or((SoftOwner::None, false));

    if running {
        show_error_toast(hwnd, "该版本正在运行，请先停止服务后再卸载");
        return;
    }

    let text = format!(
        "将删除目录：\n{}\n\n该操作不可恢复，卸载后需要重新下载才能再次使用。",
        dir.display()
    );
    if !dialogs::confirm_danger(hwnd, &format!("卸载 {}", target.display), &text) {
        return;
    }

    let started = state::with_state(|state| -> Result<(), String> {
        match &owner {
            SoftOwner::Php(id) => {
                actions::remove_php(state, id)?;
            }
            SoftOwner::Nginx(id) => {
                actions::remove_nginx(state, id)?;
            }
            SoftOwner::None => {}
        }
        state.soft.begin(&target.key);
        state.set_status(format!("正在卸载 {}", target.display));
        Ok(())
    });
    match started {
        Some(Ok(())) => {}
        Some(Err(error)) => {
            show_error_toast(hwnd, format!("无法卸载：{error}"));
            return;
        }
        None => return,
    }

    logs::info(format!("开始卸载 {}：{}", target.display, dir.display()));
    tasks::spawn_soft_remove(hwnd, target.key, target.display, dir);
    invalidate(hwnd);
}

fn handle_soft_installed(hwnd: HWND, key: &str, result: Result<String, String>) {
    match result {
        Ok(message) => {
            // 下载完成后扫描本地目录，自动登记新安装的 PHP / Nginx 版本。
            let detected =
                state::with_state(actions::auto_detect_local_versions).unwrap_or_default();
            if !detected.is_empty() {
                logs::info(format!("软件安装后新增 {} 条版本登记", detected.len()));
            }
            state::with_state(|state| {
                state.soft.finish(key);
                state.set_status(message.clone());
            });
            state::with_state(actions::refresh_soft);
            logs::info(message.clone());
            show_toast(hwnd, message);
        }
        Err(error) => {
            state::with_state(|state| {
                state.soft.finish(key);
                state.set_status(format!("下载失败：{error}"));
            });
            state::with_state(actions::refresh_soft);
            logs::warn(format!("软件下载失败：{error}"));
            show_error_toast(hwnd, format!("下载失败：{error}"));
        }
    }
    invalidate(hwnd);
}

fn handle_soft_removed(hwnd: HWND, key: &str, result: Result<String, String>) {
    state::with_state(|state| state.soft.finish(key));
    match result {
        Ok(message) => {
            state::with_state(|state| state.set_status(message.clone()));
            state::with_state(actions::refresh_soft);
            logs::info(message.clone());
            show_toast(hwnd, message);
        }
        Err(error) => {
            state::with_state(|state| state.set_status(format!("卸载失败：{error}")));
            // 目录没删掉时重新扫描，保持按钮状态与实际目录一致。
            state::with_state(actions::refresh_soft);
            logs::warn(format!("卸载失败：{error}"));
            show_error_toast(hwnd, format!("卸载失败：{error}"));
        }
    }
    invalidate(hwnd);
}

fn nginx_state_text(state: &state::AppState) -> String {
    match state.nginx.as_ref() {
        Some(instance) if instance.ready => format!("运行中（PID {}）", instance.identity.pid),
        Some(instance) => format!("启动中（PID {}）", instance.identity.pid),
        None => "未运行".to_string(),
    }
}

fn handle_tray_message(hwnd: HWND, lparam: LPARAM) {
    match tray::activation(lparam) {
        Some(true) => show_main_window(hwnd),
        Some(false) => {
            let (nginx, php) = state::with_state(|state| {
                (
                    nginx_state_text(state),
                    format!("{} 个运行中", state.fastcgi.len()),
                )
            })
            .unwrap_or_else(|| ("未知".to_string(), "未知".to_string()));
            tray::show_menu(hwnd, &nginx, &php);
        }
        None => {}
    }
}

fn handle_tray_command(hwnd: HWND, id: usize) {
    match id {
        tray::CMD_OPEN => show_main_window(hwnd),
        tray::CMD_NGINX_STATUS => {
            show_main_window(hwnd);
            switch_page(hwnd, NavPage::Nginx);
        }
        tray::CMD_PHP_STATUS => {
            show_main_window(hwnd);
            switch_page(hwnd, NavPage::Php);
        }
        tray::CMD_OPEN_SITE => open_default_site(hwnd),
        tray::CMD_START_ALL => {
            show_main_window(hwnd);
            handle_dashboard_action(hwnd, DashboardAction::StartAll);
        }
        tray::CMD_STOP_ALL => {
            show_main_window(hwnd);
            handle_dashboard_action(hwnd, DashboardAction::StopAll);
        }
        tray::CMD_RESTART_ALL => {
            show_main_window(hwnd);
            handle_dashboard_action(hwnd, DashboardAction::RestartAll);
        }
        tray::CMD_SETTINGS => {
            show_main_window(hwnd);
            switch_page(hwnd, NavPage::Settings);
        }
        tray::CMD_EXIT => request_exit(hwnd),
        _ => {}
    }
}

/// 打开默认网站：运行中的 Nginx + 第一个已启用网站。
fn open_default_site(hwnd: HWND) {
    let url = state::with_state(|state| {
        state
            .nginx
            .as_ref()
            .and_then(|_| state.sites.iter().find(|site| site.enabled))
            .map(|site| site.url())
    })
    .flatten();

    match url {
        Some(url) => {
            logs::info(format!("从托盘打开网站：{url}"));
            if let Err(error) = shell::open_path(std::path::Path::new(&url)) {
                dialogs::error(hwnd, "打开网站失败", &error);
            }
        }
        None => dialogs::info(
            hwnd,
            "打开默认网站",
            "当前没有运行中的 Nginx 或没有已启用的网站。",
        ),
    }
}

/// 退出流程：确认 → 在后台结束所有 Nginx / PHP 进程 → 移除托盘图标并销毁窗口。
///
/// 退出 RT 固定结束所有服务，不再提供「退出时保留服务」的开关。
fn request_exit(hwnd: HWND) {
    let (busy, running, services) = state::with_state(|state| {
        let mut services = Vec::new();
        if let Some(instance) = state.nginx.as_ref() {
            services.push(format!(
                "Nginx {}（PID {}）",
                instance.version_name, instance.identity.pid
            ));
        }
        for instance in &state.fastcgi {
            let name = state
                .php_by_id(&instance.version_id)
                .map(|version| version.name.clone())
                .unwrap_or_else(|| instance.version_id.clone());
            services.push(format!(
                "PHP {name}（PID {}，端口 {}）",
                instance.identity.pid, instance.port
            ));
        }
        (
            state.busy,
            state.nginx.is_some() || !state.fastcgi.is_empty(),
            services.join("\n"),
        )
    })
    .unwrap_or((false, false, String::new()));

    if busy {
        logs::warn("退出 RT：后台任务仍在执行，已取消退出");
        state::with_state(|state| {
            state.set_status("正在执行服务操作，请等待完成后再退出".to_string())
        });
        invalidate(hwnd);
        dialogs::info(hwnd, "退出 RT", "正在执行服务操作，请等待完成后再退出。");
        return;
    }

    let text = if !running {
        "退出 RT 前将结束系统中所有 nginx.exe 与 php-cgi.exe 进程。\n\n确定退出 RT 吗？".to_string()
    } else {
        format!(
            "退出 RT 前将结束系统中所有 nginx.exe 与 php-cgi.exe 进程（包括不是 RT 启动的实例）：\n\n{services}\n\n确定退出吗？"
        )
    };

    if !dialogs::confirm_danger(hwnd, "退出 RT", &text) {
        logs::info("退出 RT：用户取消");
        return;
    }

    // 确认后立即移除托盘图标，避免图标在等待进程结束时继续停留。
    tray::remove(hwnd);

    logs::info("退出 RT：正在结束所有 Nginx / PHP 进程");
    state::with_state(|state| {
        state.busy = true;
        state.set_status("正在结束 Nginx / PHP 进程并退出…".to_string());
    });
    unsafe {
        ShowWindow(hwnd, SW_HIDE);
    }
    tasks::spawn_exit_stop(hwnd);
}

/// 移除托盘图标并销毁窗口，触发消息循环退出。
fn finish_exit(hwnd: HWND) {
    tray::remove(hwnd);
    unsafe {
        DestroyWindow(hwnd);
    }
}

fn select_log_row(hwnd: HWND, index: usize) {
    state::with_state(|state| {
        let Some(id) = state
            .logs
            .sources
            .get(index)
            .map(|source| source.id.clone())
        else {
            return;
        };
        actions::select_log_source(state, &id);
    });
    invalidate(hwnd);
}

fn handle_log_action(hwnd: HWND, action: LogsAction) {
    match action {
        LogsAction::TogglePause => {
            let paused = state::with_state(|state| {
                state.logs.paused = !state.logs.paused;
                state.logs.paused
            })
            .unwrap_or(false);
            state::with_state(|state| {
                state.set_status(if paused {
                    "日志已暂停刷新".to_string()
                } else {
                    "日志已恢复刷新".to_string()
                });
            });
            if !paused {
                on_log_timer(hwnd);
            }
        }
        LogsAction::OpenRaw => {
            let path = state::with_state(|state| {
                state
                    .logs
                    .selected_source()
                    .map(|source| source.path.clone())
            })
            .flatten();
            match path {
                Some(path) => {
                    if let Err(error) = shell::open_path(&path) {
                        dialogs::error(hwnd, "打开日志文件失败", &error);
                    }
                }
                None => dialogs::info(hwnd, "打开日志文件", "请先选择日志来源。"),
            }
        }
        LogsAction::OpenDir => {
            let dir = state::with_state(|state| {
                state
                    .logs
                    .selected_source()
                    .and_then(|source| source.path.parent().map(PathBuf::from))
            })
            .flatten();
            match dir {
                Some(dir) => {
                    if let Err(error) = shell::open_path(&dir) {
                        dialogs::error(hwnd, "打开日志目录失败", &error);
                    }
                }
                None => dialogs::info(hwnd, "打开日志目录", "请先选择日志来源。"),
            }
        }
        LogsAction::Clear => {
            state::with_state(|state| {
                if let Some(tail) = state.logs.tail.as_mut() {
                    tail.clear_display();
                }
                state.logs.scroll = 0;
                state.set_status("已清空日志显示（磁盘文件未删除）".to_string());
            });
        }
        LogsAction::Search => {
            let current = state::with_state(|state| state.logs.keyword.clone()).unwrap_or_default();
            if let Some(keyword) =
                dialogs::prompt(hwnd, "搜索日志", "关键字（留空表示显示全部行）", &current)
            {
                state::with_state(|state| {
                    state.logs.keyword = keyword.trim().to_string();
                    state.logs.scroll = 0;
                });
            }
        }
        LogsAction::RefreshSources => {
            state::with_state(|state| {
                actions::sync_log_sources(state);
                if let Some(id) = state.logs.sources.first().map(|source| source.id.clone()) {
                    actions::select_log_source(state, &id);
                }
            });
        }
        LogsAction::Level(level) => {
            state::with_state(|state| {
                state.logs.level = level;
                state.logs.scroll = 0;
            });
        }
    }
    invalidate(hwnd);
}

fn select_php_row(hwnd: HWND, index: usize) {
    let changed = state::with_state(|state| {
        let Some(version) = state.php_versions.get(index) else {
            return false;
        };
        if state.selected_php.as_deref() == Some(version.id.as_str()) {
            return false;
        }
        state.selected_php = Some(version.id.clone());
        true
    })
    .unwrap_or(false);

    if changed {
        invalidate(hwnd);
    }
}

fn select_nginx_row(hwnd: HWND, index: usize) {
    let changed = state::with_state(|state| {
        let Some(version) = state.nginx_versions.get(index) else {
            return false;
        };
        if state.selected_nginx.as_deref() == Some(version.id.as_str()) {
            return false;
        }
        state.selected_nginx = Some(version.id.clone());
        true
    })
    .unwrap_or(false);

    if changed {
        invalidate(hwnd);
    }
}

fn select_site_row(hwnd: HWND, index: usize) {
    let changed = state::with_state(|state| {
        let Some(site) = state.sites.get(index) else {
            return false;
        };
        if state.selected_site.as_deref() == Some(site.id.as_str()) {
            return false;
        }
        state.selected_site = Some(site.id.clone());
        true
    })
    .unwrap_or(false);

    if changed {
        invalidate(hwnd);
    }
}

fn handle_site_action(hwnd: HWND, action: SiteAction) {
    match action {
        SiteAction::AddSite => add_site(hwnd),
        SiteAction::Enable => enable_site(hwnd),
        SiteAction::Disable => disable_site(hwnd),
        SiteAction::Edit => edit_site(hwnd),
        SiteAction::OpenRoot => open_site_root(hwnd),
        SiteAction::OpenConfig => open_site_config(hwnd),
        SiteAction::OpenSite => open_site_url(hwnd),
        SiteAction::Delete => delete_site(hwnd),
        SiteAction::Refresh => {
            state::with_state(|state| state.set_status("已刷新网站状态".to_string()));
            invalidate(hwnd);
        }
    }
}

/// PHP 版本下拉选项：第一项为纯静态，其余为已登记版本。
fn php_choice_options() -> Vec<(String, Option<String>)> {
    state::with_state(|state| {
        let mut options = vec![("纯静态（不绑定 PHP）".to_string(), None)];
        for version in &state.php_versions {
            options.push((
                format!("{}（{}）", version.name, version.id),
                Some(version.id.clone()),
            ));
        }
        options
    })
    .unwrap_or_else(|| vec![("纯静态（不绑定 PHP）".to_string(), None)])
}

/// 网站编辑可选的本地域名；需要用户自行在 hosts 中指向 127.0.0.1。
const SITE_DOMAINS: [&str; 20] = [
    "localhost",
    "web.test",
    "app.test",
    "site.test",
    "api.test",
    "dev.test",
    "mgr.test",
    "auth.test",
    "static.test",
    "img.test",
    "admin.test",
    "blog.test",
    "crm.test",
    "erp.test",
    "shop.test",
    "cdn.test",
    "sso.test",
    "pay.test",
    "queue.test",
    "cache.test",
];

/// 域名候选：过滤掉已被其他网站使用的域名，避免重复选择；当前域名始终保留。
fn domain_choices(
    state: &crate::app::state::AppState,
    current: &str,
    exclude_id: Option<&str>,
) -> Vec<String> {
    let used: Vec<&str> = state
        .sites
        .iter()
        .filter(|site| Some(site.id.as_str()) != exclude_id)
        .map(|site| site.domain.as_str())
        .collect();
    SITE_DOMAINS
        .iter()
        .filter(|domain| {
            domain.eq_ignore_ascii_case(current)
                || !used.iter().any(|used| used.eq_ignore_ascii_case(domain))
        })
        .map(|domain| (*domain).to_string())
        .collect()
}

fn add_site(hwnd: HWND) {
    let Some(root) = shell::pick_folder(hwnd, "选择网站根目录") else {
        return;
    };
    let root_text = root.display().to_string();
    let options = php_choice_options();
    let domains = state::with_state(|state| domain_choices(state, "", None)).unwrap_or_default();
    let form = dialogs::SiteForm {
        name_label: "网站名称",
        name: "",
        domain_label: "域名（可选择或输入）",
        domain: "",
        domain_options: &domains,
        root_label: "网站根目录",
        root: &root_text,
        port_label: "监听端口",
        port: "80",
        php_label: "PHP 版本",
        php_options: &options,
        php_selected: None,
        lan_label: "允许局域网访问",
        lan_checked: false,
    };
    let Some((values, php, lan)) = dialogs::edit_site_form(hwnd, "添加网站", &form) else {
        return;
    };

    let port =
        match crate::sites::manager::parse_port(values.get(3).map(String::as_str).unwrap_or("")) {
            Ok(port) => port,
            Err(error) => {
                dialogs::error(hwnd, "端口无效", &error);
                return;
            }
        };
    let result = state::with_state(|state| {
        actions::register_site(
            state,
            values.first().map(String::as_str).unwrap_or(""),
            values.get(1).map(String::as_str).unwrap_or(""),
            values.get(2).map(String::as_str).unwrap_or(""),
            port,
            php.as_deref(),
            lan,
        )
    });
    report_result(hwnd, result, "添加网站失败");
}

fn edit_site(hwnd: HWND) {
    let Some(site) = state::with_state(|state| state.selected_site().cloned()).flatten() else {
        return;
    };
    let options = php_choice_options();
    let port_text = site.http_port.to_string();
    let domains =
        state::with_state(|state| domain_choices(state, &site.domain, Some(site.id.as_str())))
            .unwrap_or_default();
    let form = dialogs::SiteForm {
        name_label: "网站名称",
        name: site.name.as_str(),
        domain_label: "域名（可选择或输入）",
        domain: site.domain.as_str(),
        domain_options: &domains,
        root_label: "网站根目录",
        root: site.root.as_str(),
        port_label: "监听端口",
        port: &port_text,
        php_label: "PHP 版本",
        php_options: &options,
        php_selected: site.php_version_id.as_deref(),
        lan_label: "允许局域网访问",
        lan_checked: site.lan_enabled,
    };
    let Some((values, php, lan)) = dialogs::edit_site_form(hwnd, "编辑网站", &form) else {
        return;
    };

    let port =
        match crate::sites::manager::parse_port(values.get(3).map(String::as_str).unwrap_or("")) {
            Ok(port) => port,
            Err(error) => {
                dialogs::error(hwnd, "端口无效", &error);
                return;
            }
        };
    let result = state::with_state(|state| {
        actions::update_site(
            state,
            &site.id,
            values.first().map(String::as_str).unwrap_or(""),
            values.get(1).map(String::as_str).unwrap_or(""),
            values.get(2).map(String::as_str).unwrap_or(""),
            port,
            php.as_deref(),
            lan,
        )
    });
    let saved = matches!(&result, Some(Ok(_)));
    report_result(hwnd, result, "修改网站失败");
    if !saved || !site.enabled {
        return;
    }

    // 已启用的网站修改后立即重新生成配置：Nginx 未运行时只改配置，运行中则 test + reload。
    let can_apply = state::with_state(|state| {
        let Some(site) = state.selected_site() else {
            return false;
        };
        if state.nginx.is_none() {
            return true;
        }
        match site.php_version_id.as_deref() {
            Some(id) => state.running_instance(id).is_some(),
            None => true,
        }
    })
    .unwrap_or(false);

    if can_apply {
        run_site_job(hwnd, tasks::SiteJobKind::Enable);
    } else {
        state::with_state(|state| {
            state.set_status(
                "网站配置已保存：绑定的 PHP 未运行，启动后会自动应用新配置".to_string(),
            );
        });
        invalidate(hwnd);
    }
}

fn enable_site(hwnd: HWND) {
    run_site_job(hwnd, tasks::SiteJobKind::Enable);
}

fn disable_site(hwnd: HWND) {
    run_site_job(hwnd, tasks::SiteJobKind::Disable);
}

/// 启用 / 停用：Nginx 运行时立即 test + reload；未运行时只改配置文件，启动后生效。
fn run_site_job(hwnd: HWND, kind: tasks::SiteJobKind) {
    let prepared = state::with_state(|state| {
        let site = state.selected_site()?.clone();
        let nginx = state.nginx.clone();
        let nginx_version = state
            .config
            .default_nginx_version_id
            .as_deref()
            .and_then(|id| {
                state
                    .nginx_versions
                    .iter()
                    .find(|item| item.id == id)
                    .cloned()
            })
            .or_else(|| state.nginx_versions.first().cloned());
        let php = site.php_version_id.as_deref().and_then(|id| {
            let version = state.php_by_id(id)?.clone();
            let instance = state.running_instance(id).cloned();
            Some((version, instance))
        });
        Some((site, nginx, nginx_version, php))
    })
    .flatten();

    let Some((site, nginx, nginx_version, php)) = prepared else {
        dialogs::info(hwnd, "无法执行操作", "请先在网站列表中选择一个网站。");
        return;
    };
    if kind == tasks::SiteJobKind::Enable && nginx.is_none() && nginx_version.is_none() {
        dialogs::error(
            hwnd,
            "没有可用的 Nginx",
            "尚未登记 Nginx 版本，无法生成站点配置。\n\n请先在 Nginx 管理页登记版本。",
        );
        return;
    }
    // 在线启用需要绑定 PHP 正在运行；Nginx 未运行时只生成配置，允许先启用。
    let php_not_running = php
        .as_ref()
        .map(|(_, instance)| instance.is_none())
        .unwrap_or(true);
    if kind == tasks::SiteJobKind::Enable
        && nginx.is_some()
        && site.php_version_id.is_some()
        && php_not_running
    {
        dialogs::error(
            hwnd,
            "PHP 版本未运行",
            &format!(
                "网站绑定的 PHP 版本 {} 尚未启动 FastCGI。\n\n请先到 PHP 管理页启动该版本，再启用网站。",
                site.php_version_id.clone().unwrap_or_default()
            ),
        );
        return;
    }

    let job = state::with_state(|state| tasks::SiteJob {
        kind,
        sites: state.sites.clone(),
        site_id: site.id.clone(),
        nginx,
        nginx_version,
        php,
        sites_file: state.paths.sites_file(),
        backup_dir: state.paths.backup_dir(),
    })
    .unwrap();

    state::with_state(|state| {
        state.busy = true;
        state.set_status(format!("正在{}：{}…", kind.title(), site.name));
    });
    tasks::spawn_site_job(hwnd, job);
    invalidate(hwnd);
}

fn open_site_root(hwnd: HWND) {
    let root =
        state::with_state(|state| state.selected_site().map(|site| site.root.clone())).flatten();
    let Some(root) = root else {
        return;
    };
    if let Err(error) = shell::open_path(&PathBuf::from(root)) {
        dialogs::error(hwnd, "无法打开网站根目录", &error);
    }
}

fn open_site_config(hwnd: HWND) {
    let config =
        state::with_state(|state| state.selected_site().map(|site| site.config_file.clone()))
            .flatten();
    let Some(config) = config.filter(|path| !path.is_empty()) else {
        return;
    };
    if let Err(error) = shell::open_path(&PathBuf::from(config)) {
        dialogs::error(hwnd, "无法打开站点配置", &error);
    }
}

fn open_site_url(hwnd: HWND) {
    let url = state::with_state(|state| state.selected_site().map(|site| site.url())).flatten();
    let Some(url) = url else {
        return;
    };
    if let Err(error) = shell::open_path(&PathBuf::from(url)) {
        dialogs::error(hwnd, "无法打开网站", &error);
    }
}

fn delete_site(hwnd: HWND) {
    let Some(site) = state::with_state(|state| state.selected_site().cloned()).flatten() else {
        return;
    };
    if site.enabled {
        dialogs::info(
            hwnd,
            "请先停用网站",
            "已启用的网站需要先停用，才能删除登记。",
        );
        return;
    }
    let confirmed = dialogs::confirm_danger(
        hwnd,
        "删除网站",
        &format!(
            "确定删除网站 {}（{}）吗？\n\n只会删除 RT 的网站登记，不会删除网站根目录内容：\n{}",
            site.name, site.domain, site.root
        ),
    );
    if !confirmed {
        return;
    }
    let result = state::with_state(|state| actions::remove_site(state, &site.id));
    report_result(hwnd, result, "删除网站失败");
}

fn handle_nginx_action(hwnd: HWND, action: NginxAction) {
    match action {
        NginxAction::AddDirectory => begin_nginx_detection(hwnd),
        NginxAction::Start => start_nginx_selected(hwnd),
        NginxAction::Stop => stop_nginx_selected(hwnd),
        NginxAction::Restart => restart_nginx_selected(hwnd),
        NginxAction::Reload => reload_nginx_selected(hwnd),
        NginxAction::TestConfig => test_nginx_selected(hwnd),
        NginxAction::SetDefault => set_default_nginx_selected(hwnd),
        NginxAction::OpenConfig => open_nginx_config(hwnd),
        NginxAction::OpenLogs => open_nginx_logs(hwnd),
        NginxAction::OpenRoot => open_nginx_root(hwnd),
        NginxAction::Remove => remove_nginx_selected(hwnd),
        NginxAction::Refresh => {
            on_monitor_timer(hwnd);
            state::with_state(|state| state.set_status("已刷新 Nginx 运行状态".to_string()));
            invalidate(hwnd);
        }
    }
}

fn begin_nginx_detection(hwnd: HWND) {
    let Some(directory) = shell::pick_folder(
        hwnd,
        "选择 Nginx 目录（应包含 nginx.exe 与 conf/nginx.conf）",
    ) else {
        return;
    };
    state::with_state(|state| {
        state.busy = true;
        state.set_status(format!("正在检测 Nginx 目录：{}", directory.display()));
    });
    tasks::spawn_nginx_detection(hwnd, directory);
    invalidate(hwnd);
}

fn start_nginx_selected(hwnd: HWND) {
    let Some(version) = state::with_state(|state| state.selected_nginx().cloned()).flatten() else {
        return;
    };

    let running_id = state::with_state(|state| state.nginx.clone()).flatten();
    if let Some(current) = &running_id {
        if current.version_id == version.id {
            dialogs::info(hwnd, "提示", &format!("{} 已经在运行。", version.name));
            return;
        }
        let confirmed = dialogs::confirm(
            hwnd,
            "切换 Nginx 版本",
            &format!(
                "RT 同一时间只运行一个 Nginx 实例。\n\n当前运行：{}（PID {}）\n即将启动：{}\n\n继续将先停止当前实例，是否继续？",
                current.version_name, current.identity.pid, version.name
            ),
        );
        if !confirmed {
            state::with_state(|state| state.set_status("已取消切换 Nginx 版本".to_string()));
            invalidate(hwnd);
            return;
        }
    }

    state::with_state(|state| {
        state.busy = true;
        state.set_status(format!("正在启动 {}…", version.name));
    });
    tasks::spawn_nginx_start(hwnd, running_id, version);
    invalidate(hwnd);
}

fn stop_nginx_selected(hwnd: HWND) {
    let instance = state::with_state(|state| state.nginx.clone()).flatten();
    let Some(instance) = instance else {
        return;
    };
    state::with_state(|state| {
        state.busy = true;
        state.set_status("正在停止 Nginx（优雅退出）…".to_string());
    });
    tasks::spawn_nginx_stop(hwnd, instance);
    invalidate(hwnd);
}

fn restart_nginx_selected(hwnd: HWND) {
    let instance = state::with_state(|state| state.nginx.clone()).flatten();
    let Some(instance) = instance else {
        return;
    };
    let version =
        state::with_state(|state| state.nginx_by_id(&instance.version_id).cloned()).flatten();
    let Some(version) = version else {
        dialogs::error(hwnd, "无法重启 Nginx", "该版本的登记记录已不存在。");
        return;
    };
    state::with_state(|state| {
        state.busy = true;
        state.set_status(format!("正在重启 {}…", version.name));
    });
    tasks::spawn_nginx_start(hwnd, Some(instance), version);
    invalidate(hwnd);
}

fn reload_nginx_selected(hwnd: HWND) {
    let instance = state::with_state(|state| state.nginx.clone()).flatten();
    let Some(instance) = instance else {
        return;
    };
    state::with_state(|state| {
        state.busy = true;
        state.set_status("正在测试并重载 Nginx 配置…".to_string());
    });
    tasks::spawn_nginx_reload(hwnd, instance);
    invalidate(hwnd);
}

fn test_nginx_selected(hwnd: HWND) {
    let Some(version) = state::with_state(|state| state.selected_nginx().cloned()).flatten() else {
        return;
    };
    state::with_state(|state| {
        state.busy = true;
        state.set_status(format!("正在执行 {} 的配置测试…", version.name));
    });
    tasks::spawn_nginx_test(hwnd, version);
    invalidate(hwnd);
}

fn set_default_nginx_selected(hwnd: HWND) {
    let Some(id) = state::with_state(|state| state.selected_nginx.clone()).flatten() else {
        return;
    };
    let result = state::with_state(|state| actions::set_default_nginx(state, &id));
    report_result(hwnd, result, "设置默认 Nginx 版本失败");
}
fn open_nginx_root(hwnd: HWND) {
    let root =
        state::with_state(|state| state.selected_nginx().map(|version| version.root.clone()))
            .flatten();
    let Some(root) = root else {
        return;
    };
    if let Err(error) = shell::open_path(&PathBuf::from(root)) {
        dialogs::error(hwnd, "无法打开 Nginx 根目录", &error);
    }
}

fn open_nginx_config(hwnd: HWND) {
    let config = state::with_state(|state| {
        state
            .selected_nginx()
            .map(|version| version.config_file.clone())
    })
    .flatten();
    let Some(config) = config else {
        return;
    };
    if let Err(error) = shell::open_path(&PathBuf::from(config)) {
        dialogs::error(hwnd, "无法打开 nginx.conf", &error);
    }
}

fn open_nginx_logs(hwnd: HWND) {
    let logs_dir = state::with_state(|state| {
        state
            .selected_nginx()
            .map(|version| version.logs_dir.clone())
    })
    .flatten();
    let Some(logs_dir) = logs_dir else {
        return;
    };
    if let Err(error) = shell::open_path(&PathBuf::from(logs_dir)) {
        dialogs::error(hwnd, "无法打开日志目录", &error);
    }
}

fn remove_nginx_selected(hwnd: HWND) {
    let Some(version) = state::with_state(|state| state.selected_nginx().cloned()).flatten() else {
        return;
    };
    let confirmed = dialogs::confirm_danger(
        hwnd,
        "移除 Nginx 版本登记",
        &format!(
            "确定移除 {} 的登记吗？\n\n只会删除 RT 的登记记录与默认版本引用，不会删除磁盘上的 Nginx 文件。",
            version.name
        ),
    );
    if !confirmed {
        return;
    }
    let result = state::with_state(|state| actions::remove_nginx(state, &version.id));
    report_result(hwnd, result, "移除登记失败");
}

fn handle_php_action(hwnd: HWND, action: PhpAction) {
    match action {
        PhpAction::AddDirectory => begin_detection(hwnd),
        PhpAction::Start => start_selected(hwnd),
        PhpAction::Stop => stop_selected(hwnd),
        PhpAction::EditPort => edit_selected_port(hwnd),
        PhpAction::EditIni => edit_selected_ini(hwnd),
        PhpAction::OpenIni => open_selected_ini(hwnd),
        PhpAction::OpenRoot => open_php_root(hwnd),
        PhpAction::Remove => remove_selected(hwnd),
        PhpAction::Refresh => {
            on_monitor_timer(hwnd);
            state::with_state(|state| state.set_status("已刷新 PHP 运行状态".to_string()));
            invalidate(hwnd);
        }
    }
}

fn begin_detection(hwnd: HWND) {
    let Some(directory) =
        shell::pick_folder(hwnd, "选择 PHP 目录（应包含 php.exe 与 php-cgi.exe）")
    else {
        return;
    };
    state::with_state(|state| {
        state.busy = true;
        state.set_status(format!("正在检测 PHP 目录：{}", directory.display()));
    });
    tasks::spawn_detection(hwnd, directory);
    invalidate(hwnd);
}

fn start_selected(hwnd: HWND) {
    let version = state::with_state(|state| state.selected_php().cloned()).flatten();
    let Some(version) = version else {
        return;
    };
    if state::with_state(|state| state.running_instance(&version.id).is_some()).unwrap_or(false) {
        dialogs::info(hwnd, "提示", &format!("{} 已经在运行。", version.name));
        return;
    }
    state::with_state(|state| {
        state.busy = true;
        state.set_status(format!(
            "正在启动 {}（{}）…",
            version.name,
            version.listen_address()
        ));
    });
    tasks::spawn_start(hwnd, version);
    invalidate(hwnd);
}

fn stop_selected(hwnd: HWND) {
    let instance = state::with_state(|state| {
        state
            .selected_php()
            .and_then(|version| state.running_instance(&version.id).cloned())
    })
    .flatten();
    let Some(instance) = instance else {
        return;
    };
    state::with_state(|state| {
        state.busy = true;
        state.set_status("正在停止 PHP FastCGI…".to_string());
    });
    tasks::spawn_stop(hwnd, instance);
    invalidate(hwnd);
}

fn open_php_root(hwnd: HWND) {
    let root = state::with_state(|state| state.selected_php().map(|version| version.root.clone()))
        .flatten();
    let Some(root) = root else {
        return;
    };
    if let Err(error) = shell::open_path(&PathBuf::from(root)) {
        dialogs::error(hwnd, "无法打开 PHP 根目录", &error);
    }
}

fn edit_selected_port(hwnd: HWND) {
    let Some(version) = state::with_state(|state| state.selected_php().cloned()).flatten() else {
        return;
    };
    let label = format!("{} 的 FastCGI 端口（仅监听 127.0.0.1）：", version.name);
    let Some(input) = dialogs::prompt(
        hwnd,
        "修改 FastCGI 端口",
        &label,
        &version.fastcgi_port.to_string(),
    ) else {
        return;
    };
    let port: u16 = match input.trim().parse() {
        Ok(port) => port,
        Err(_) => {
            dialogs::error(hwnd, "端口不合法", "请输入 1～65535 之间的整数端口号。");
            return;
        }
    };
    let result = state::with_state(|state| actions::update_php_port(state, &version.id, port));
    report_result(hwnd, result, "修改端口失败");
}

fn edit_selected_ini(hwnd: HWND) {
    let Some(version) = state::with_state(|state| state.selected_php().cloned()).flatten() else {
        return;
    };
    let path = PathBuf::from(&version.php_ini);
    if version.php_ini.trim().is_empty() || !path.is_file() {
        dialogs::error(
            hwnd,
            "无法编辑 php.ini",
            "该 PHP 版本没有可用的 php.ini 文件。",
        );
        return;
    }

    let Some(values) = dialogs::edit_ini(hwnd, &path) else {
        return;
    };
    if values.is_empty() {
        state::with_state(|state| state.set_status("php.ini 未修改".to_string()));
        invalidate(hwnd);
        return;
    }

    let result = state::with_state(|state| actions::save_php_ini(state, &path, &values));
    report_result(hwnd, result, "保存 php.ini 失败");
}

fn open_selected_ini(hwnd: HWND) {
    let ini =
        state::with_state(|state| state.selected_php().map(|version| version.php_ini.clone()))
            .flatten();
    let Some(ini) = ini else {
        return;
    };
    if ini.trim().is_empty() {
        dialogs::error(
            hwnd,
            "无法打开 php.ini",
            "该 PHP 版本没有记录 php.ini 路径。",
        );
        return;
    }
    if let Err(error) = shell::open_path(&PathBuf::from(&ini)) {
        dialogs::error(hwnd, "无法打开 php.ini", &error);
    }
}

fn remove_selected(hwnd: HWND) {
    let Some(version) = state::with_state(|state| state.selected_php().cloned()).flatten() else {
        return;
    };
    let confirmed = dialogs::confirm_danger(
        hwnd,
        "移除 PHP 版本登记",
        &format!(
            "确定移除 {} 的登记吗？\n\n只会删除 RT 的登记记录与默认版本引用，不会删除磁盘上的 PHP 文件。",
            version.name
        ),
    );
    if !confirmed {
        return;
    }
    let result = state::with_state(|state| actions::remove_php(state, &version.id));
    report_result(hwnd, result, "移除登记失败");
}

fn report_result(hwnd: HWND, result: Option<Result<String, String>>, error_title: &str) {
    if let Some(Err(error)) = result {
        dialogs::error(hwnd, error_title, &error);
    }
    invalidate(hwnd);
}

/// 每秒采样一次 CPU / 内存 / 网络；只有控制中心可见时才重绘。
fn on_stats_timer(hwnd: HWND) {
    let dashboard = state::with_state(|state| {
        state.monitor.sample();
        state.page == NavPage::Dashboard
    })
    .unwrap_or(false);
    if dashboard {
        invalidate(hwnd);
    }
}

fn on_monitor_timer(hwnd: HWND) {
    // 启动 / 停止 / 重启期间进程正在被创建或结束，此时校验身份只会产生误报。
    if state::with_state(|state| state.busy).unwrap_or(false) {
        return;
    }
    let exited = state::with_state(|state| {
        let mut exited = Vec::new();
        state.fastcgi.retain(|instance| {
            if fastcgi::verify(instance) {
                true
            } else {
                exited.push((
                    instance.version_id.clone(),
                    instance.port,
                    instance.identity.pid,
                ));
                false
            }
        });
        if !exited.is_empty() {
            state.set_status(format!("检测到 {} 个 PHP FastCGI 进程已退出", exited.len()));
        }
        exited
    })
    .unwrap_or_default();

    for (version_id, port, pid) in &exited {
        logs::warn(format!(
            "PHP FastCGI 进程已退出或身份不再匹配：版本 {version_id} 端口 {port} PID {pid}"
        ));
    }
    if !exited.is_empty() {
        invalidate(hwnd);
    }

    let became_ready = state::with_state(|state| {
        let instance = state.nginx.as_ref()?;
        if instance.ready || !nginx_runtime::confirm_ready(instance) {
            return None;
        }
        let detail = (instance.version_name.clone(), instance.identity.pid);
        if let Some(instance) = state.nginx.as_mut() {
            instance.ready = true;
        }
        state.set_status(format!("Nginx 已就绪：PID {}", detail.1));
        Some(detail)
    })
    .flatten();

    if let Some((name, pid)) = became_ready {
        logs::info(format!("Nginx 已就绪：{name} PID {pid}"));
        invalidate(hwnd);
    }

    let nginx_exited = state::with_state(|state| {
        let instance = state.nginx.as_ref()?;
        if nginx_runtime::verify(instance) {
            return None;
        }
        let detail = (instance.version_id.clone(), instance.identity.pid);
        state.nginx = None;
        state.set_status("检测到 Nginx 进程已退出".to_string());
        Some(detail)
    })
    .flatten();

    if let Some((version_id, pid)) = nginx_exited {
        logs::warn(format!(
            "Nginx 进程已退出或身份不再匹配：版本 {version_id} PID {pid}"
        ));
        invalidate(hwnd);
    }

    // 托盘提示文本与真实状态保持同步。
    let tooltip =
        state::with_state(|state| format!("RT Server Manager · {}", state.service_status_text()))
            .unwrap_or_else(|| "RT Server Manager".to_string());
    tray::set_tooltip(hwnd, &tooltip);
}

fn drain_tasks(hwnd: HWND) {
    let results = tasks::take_results();
    if results.is_empty() {
        return;
    }
    let mut exit_after = false;
    for result in results {
        match result {
            TaskResult::Detected {
                directory,
                detection,
            } => handle_detection(hwnd, directory, detection),
            TaskResult::Started {
                version_id,
                version_name,
                result,
            } => handle_started(hwnd, version_id, version_name, result),
            TaskResult::Stopped { version_id, result } => handle_stopped(hwnd, version_id, result),
            TaskResult::NginxDetected {
                directory,
                detection,
            } => handle_nginx_detection(hwnd, directory, detection),
            TaskResult::NginxTested {
                version_name,
                result,
            } => handle_nginx_tested(hwnd, version_name, result),
            TaskResult::NginxStarted {
                version_id,
                version_name,
                result,
            } => handle_nginx_started(hwnd, version_id, version_name, result),
            TaskResult::NginxStopped { version_id, result } => {
                handle_nginx_stopped(hwnd, version_id, result)
            }
            TaskResult::NginxReloaded {
                version_name,
                result,
            } => handle_nginx_reloaded(hwnd, version_name, result),
            TaskResult::SitesSaved { kind, result } => handle_sites_saved(hwnd, kind, result),
            TaskResult::Environment { mode, outcome } => handle_env_done(hwnd, mode, outcome),
            TaskResult::EnvProgress { name, ok } => {
                state::with_state(|app| {
                    app.record_env_step(name.clone(), ok);
                    app.set_status(format!(
                        "正在执行：{name}{}",
                        if ok { "" } else { "（失败）" }
                    ));
                });
            }
            TaskResult::EnvStage { stage } => {
                state::with_state(|app| app.advance_env(stage_index(stage)));
            }
            TaskResult::ExitReady { result } => {
                match result {
                    Ok(message) => logs::info(message),
                    Err(error) => logs::warn(format!("退出前停止服务失败：{error}")),
                }
                exit_after = true;
            }
            TaskResult::Diagnosis(report) => handle_diagnosis(hwnd, report),
            TaskResult::SoftProgress {
                key,
                received,
                total,
            } => {
                state::with_state(|app| app.soft.update(&key, received, total));
            }
            TaskResult::SoftInstalled { key, result } => handle_soft_installed(hwnd, &key, result),
            TaskResult::SoftRemoved { key, result } => handle_soft_removed(hwnd, &key, result),
        }
    }
    invalidate(hwnd);
    if exit_after {
        finish_exit(hwnd);
    }
}

/// 编排阶段序号与进度卡片中的阶段列表一一对应。
fn stage_index(stage: Stage) -> usize {
    match stage {
        Stage::Prepare => 0,
        Stage::Php => 1,
        Stage::Sites => 2,
        Stage::Nginx => 3,
    }
}

fn handle_sites_saved(
    hwnd: HWND,
    kind: tasks::SiteJobKind,
    result: Result<(Vec<Site>, String), String>,
) {
    let outcome = state::with_state(|state| {
        state.busy = false;
        match result {
            Ok((sites, message)) => {
                state.sites = sites;
                state.set_status(message.clone());
                Ok(message)
            }
            Err(error) => {
                state.set_status(format!("{}失败", kind.title()));
                Err(error)
            }
        }
    });

    match outcome {
        Some(Ok(message)) => show_toast(hwnd, message),
        Some(Err(error)) => {
            logs::warn(format!("{}失败：{error}", kind.title()));
            dialogs::error(hwnd, &format!("{}失败", kind.title()), &error);
        }
        None => {}
    }
}

fn handle_dashboard_action(hwnd: HWND, action: DashboardAction) {
    let mode = match action {
        DashboardAction::StartAll => EnvMode::Start,
        DashboardAction::StopAll => EnvMode::Stop,
        DashboardAction::RestartAll => EnvMode::Restart,
    };

    if mode != EnvMode::Start {
        let affected = state::with_state(|state| {
            state
                .sites
                .iter()
                .filter(|site| state.site_serving(site))
                .map(|site| site.domain.clone())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
        let affected_text = if affected.is_empty() {
            "当前没有正在提供访问的网站。".to_string()
        } else {
            format!("受影响的网站：{}。", affected.join("、"))
        };

        let text = if mode == EnvMode::Stop {
            format!(
                "一键停止会先优雅停止 Nginx，再停止 RT 管理的 PHP FastCGI 实例。\n外部启动的进程不会被停止。\n{affected_text}\n\n确定继续吗？"
            )
        } else {
            format!(
                "一键重启会先停止 Nginx 与 RT 管理的 PHP 实例，再按「PHP → 网站配置 → Nginx」顺序重新启动。\n{affected_text}\n\n确定继续吗？"
            )
        };
        if !dialogs::confirm_danger(hwnd, mode.title(), &text) {
            return;
        }
    }

    let plan = state::with_state(|state| {
        if state.busy {
            return None;
        }
        state.busy = true;
        state.begin_env(mode);
        state.set_status(format!("正在执行{}…", mode.title()));
        Some(actions::env_plan(state))
    })
    .flatten();

    let Some(plan) = plan else {
        return;
    };

    logs::info(format!("{}：开始执行", mode.title()));
    tasks::spawn_env_job(hwnd, plan, mode);
    invalidate(hwnd);
}

fn handle_env_done(hwnd: HWND, mode: EnvMode, outcome: EnvOutcome) {
    let succeeded = outcome.succeeded();
    let summary = outcome.summary_text();
    // 状态栏直接显示未完成的步骤名称，用户无需再次操作即可知道失败在哪一步。
    let failed_steps = outcome
        .steps
        .iter()
        .filter(|step| !step.ok)
        .map(|step| step.name.clone())
        .collect::<Vec<_>>()
        .join("、");
    logs::info(format!(
        "{}结束：{}",
        mode.title(),
        summary.replace('\n', " | ")
    ));

    state::with_state(|state| {
        state.fastcgi = outcome.fastcgi.clone();
        state.nginx = outcome.nginx.clone();
        actions::save_sites_after_env(state, outcome.sites.clone());
        state.busy = false;
        state.finish_env();
        if succeeded {
            state.set_status(format!("{}完成", mode.title()));
        } else {
            state.set_status(format!("{}失败：{} 未完成", mode.title(), failed_steps));
        }
    });

    if succeeded {
        logs::info(format!("{}完成", mode.title()));
        show_toast(hwnd, format!("{}完成", mode.title()));
    } else {
        logs::warn(format!("{}失败：{summary}", mode.title()));
        show_error_toast(
            hwnd,
            format!("{}失败：{} 未完成", mode.title(), failed_steps),
        );
    }
}

fn handle_detection(hwnd: HWND, directory: PathBuf, detection: PhpDetection) {
    state::with_state(|state| state.busy = false);

    if !detection.usable() {
        dialogs::error(hwnd, "无法登记该 PHP 目录", &detection.summary());
        state::with_state(|state| {
            state.set_status(format!("PHP 目录检测未通过：{}", directory.display()))
        });
        return;
    }

    let text = format!("{}\n\n是否将该 PHP 版本登记到 RT？", detection.summary());
    if !dialogs::confirm(hwnd, "确认登记 PHP 版本", &text) {
        state::with_state(|state| state.set_status("已取消登记 PHP 版本".to_string()));
        return;
    }

    match state::with_state(|state| actions::register_php(state, &detection)) {
        Some(Err(error)) => dialogs::error(hwnd, "登记 PHP 版本失败", &error),
        _ => {}
    }
}

fn handle_started(
    hwnd: HWND,
    version_id: String,
    version_name: String,
    result: Result<FastCgiInstance, String>,
) {
    let outcome = state::with_state(|state| {
        state.busy = false;
        match result {
            Ok(instance) => {
                state.fastcgi.retain(|item| item.version_id != version_id);
                state.fastcgi.push(instance);
                let message = format!("{version_name} 已启动");
                state.set_status(message.clone());
                Ok(message)
            }
            Err(error) => {
                state.set_status(format!("{version_name} 启动失败"));
                Err(error)
            }
        }
    });

    match outcome {
        Some(Ok(message)) => show_toast(hwnd, message),
        Some(Err(error)) => dialogs::error(hwnd, "PHP FastCGI 启动失败", &error),
        None => {}
    }
}

fn handle_stopped(hwnd: HWND, version_id: String, result: Result<fastcgi::StopOutcome, String>) {
    let outcome = state::with_state(|state| {
        state.busy = false;
        match result {
            Ok(_) => {
                state.fastcgi.retain(|item| item.version_id != version_id);
                state.set_status("PHP FastCGI 已停止".to_string());
                Ok("PHP FastCGI 已停止".to_string())
            }
            Err(error) => {
                state.set_status("停止 PHP FastCGI 失败".to_string());
                Err(error)
            }
        }
    });

    match outcome {
        Some(Ok(message)) => show_toast(hwnd, message),
        Some(Err(error)) => dialogs::error(hwnd, "停止 PHP FastCGI 失败", &error),
        None => {}
    }
}

fn handle_nginx_detection(hwnd: HWND, directory: PathBuf, detection: NginxDetection) {
    state::with_state(|state| state.busy = false);

    if !detection.usable() {
        dialogs::error(hwnd, "无法登记该 Nginx 目录", &detection.summary());
        state::with_state(|state| {
            state.set_status(format!("Nginx 目录检测未通过：{}", directory.display()))
        });
        return;
    }

    let text = format!("{}\n\n是否将该 Nginx 版本登记到 RT？", detection.summary());
    if !dialogs::confirm(hwnd, "确认登记 Nginx 版本", &text) {
        state::with_state(|state| state.set_status("已取消登记 Nginx 版本".to_string()));
        return;
    }

    match state::with_state(|state| actions::register_nginx(state, &detection)) {
        Some(Err(error)) => dialogs::error(hwnd, "登记 Nginx 版本失败", &error),
        _ => {}
    }
}

fn handle_nginx_tested(hwnd: HWND, version_name: String, result: Result<String, String>) {
    state::with_state(|state| state.busy = false);
    match result {
        Ok(_) => {
            state::with_state(|state| {
                state.set_status(format!("{version_name} 配置测试通过"));
                logs::info(format!("{version_name} 配置测试通过"));
            });
            show_toast(hwnd, format!("{version_name} 配置测试通过"));
        }
        Err(error) => {
            state::with_state(|state| {
                state.set_status(format!("{version_name} 配置测试未通过"));
                logs::warn(format!("{version_name} 配置测试未通过：{error}"));
            });
            dialogs::error(hwnd, "Nginx 配置测试未通过", &error);
        }
    }
    invalidate(hwnd);
}

fn handle_nginx_started(
    hwnd: HWND,
    version_id: String,
    version_name: String,
    result: Result<NginxInstance, String>,
) {
    let outcome = state::with_state(|state| {
        state.busy = false;
        match result {
            Ok(instance) => {
                state.nginx = Some(instance);
                state.selected_nginx = Some(version_id);
                let message = format!("{version_name} 已启动");
                state.set_status(message.clone());
                Ok(message)
            }
            Err(error) => {
                state.set_status(format!("{version_name} 启动失败"));
                Err(error)
            }
        }
    });

    match outcome {
        Some(Ok(message)) => show_toast(hwnd, message),
        Some(Err(error)) => dialogs::error(hwnd, "Nginx 启动失败", &error),
        None => {}
    }
}

fn handle_nginx_stopped(
    hwnd: HWND,
    version_id: String,
    result: Result<nginx_runtime::StopOutcome, String>,
) {
    let outcome = state::with_state(|state| {
        state.busy = false;
        match result {
            Ok(_) => {
                if state.nginx_running(&version_id) {
                    state.nginx = None;
                }
                state.set_status("Nginx 已停止".to_string());
                Ok("Nginx 已停止".to_string())
            }
            Err(error) => {
                state.set_status("停止 Nginx 失败".to_string());
                Err(error)
            }
        }
    });

    match outcome {
        Some(Ok(message)) => show_toast(hwnd, message),
        Some(Err(error)) => dialogs::error(hwnd, "停止 Nginx 失败", &error),
        None => {}
    }
}

fn handle_nginx_reloaded(hwnd: HWND, version_name: String, result: Result<String, String>) {
    state::with_state(|state| state.busy = false);
    match result {
        Ok(_) => {
            state::with_state(|state| state.set_status(format!("{version_name} 配置已重载")));
            show_toast(hwnd, format!("{version_name} 配置已重载"));
        }
        Err(error) => {
            state::with_state(|state| state.set_status("重载 Nginx 配置失败"));
            dialogs::error(hwnd, "重载 Nginx 配置失败", &error);
        }
    }
    invalidate(hwnd);
}

fn invalidate(hwnd: HWND) {
    unsafe {
        InvalidateRect(hwnd, ptr::null(), 0);
    }
}

fn client_size(hwnd: HWND) -> (i32, i32) {
    let mut client = RECT::default();
    unsafe {
        GetClientRect(hwnd, &mut client);
    }
    (client.right - client.left, client.bottom - client.top)
}

fn mouse_position(lparam: LPARAM) -> (i32, i32) {
    let raw = lparam as usize;
    let x = (raw & 0xFFFF) as u16 as i16 as i32;
    let y = ((raw >> 16) & 0xFFFF) as u16 as i16 as i32;
    (x, y)
}
