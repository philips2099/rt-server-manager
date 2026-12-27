//! 界面层：主题、绘制基础、布局、导航与页面。
//!
//! UI 只负责显示与命中测试，不直接操作进程或配置持久化。

pub mod controls;
pub mod dashboard_page;
pub mod diagnosis_page;
pub mod dialogs;
pub mod layout;
pub mod logs_page;
pub mod navigation;
pub mod nginx_page;
pub mod pages;
pub mod php_page;
pub mod settings_page;
pub mod sites_page;
pub mod soft_page;
pub mod theme;
pub mod tray;
pub mod window;

use windows_sys::Win32::Graphics::Gdi::{
    CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, DEFAULT_CHARSET, DEFAULT_PITCH,
    DeleteObject, FF_DONTCARE, FW_NORMAL, FW_SEMIBOLD, HFONT, HGDIOBJ, OUT_DEFAULT_PRECIS,
};

use crate::platform::wide;
use crate::ui::dashboard_page::DashboardAction;
use crate::ui::diagnosis_page::DiagnosisAction;
use crate::ui::logs_page::LogsAction;
use crate::ui::navigation::NavPage;
use crate::ui::nginx_page::NginxAction;
use crate::ui::php_page::PhpAction;
use crate::ui::settings_page::SettingsAction;
use crate::ui::sites_page::SiteAction;

const FONT_FACE: &str = "Microsoft YaHei UI";

/// 以 96 DPI 为基准换算为当前 DPI 下的像素值。
pub fn scale(value: i32, dpi: u32) -> i32 {
    ((value as i64 * dpi as i64 + 48) / 96) as i32
}

/// 一组字体句柄。句柄以 isize 保存，避免原始指针影响状态结构的线程安全。
#[derive(Debug, Clone, Copy, Default)]
pub struct FontSet {
    pub brand: isize,
    pub nav: isize,
    pub nav_active: isize,
    pub page_title: isize,
    pub card_title: isize,
    pub value: isize,
    pub body: isize,
    pub small: isize,
}

impl FontSet {
    pub(crate) fn create(dpi: u32) -> Self {
        Self {
            brand: create_font(14, FW_SEMIBOLD, dpi),
            nav: create_font(14, FW_NORMAL, dpi),
            nav_active: create_font(14, FW_SEMIBOLD, dpi),
            page_title: create_font(21, FW_SEMIBOLD, dpi),
            card_title: create_font(14, FW_SEMIBOLD, dpi),
            value: create_font(16, FW_SEMIBOLD, dpi),
            body: create_font(13, FW_NORMAL, dpi),
            small: create_font(12, FW_NORMAL, dpi),
        }
    }

    pub(crate) fn release(&self) {
        for handle in [
            self.brand,
            self.nav,
            self.nav_active,
            self.page_title,
            self.card_title,
            self.value,
            self.body,
            self.small,
        ] {
            if handle != 0 {
                unsafe {
                    DeleteObject(handle as HGDIOBJ);
                }
            }
        }
    }

    pub fn brand(&self) -> HFONT {
        self.brand as HFONT
    }

    pub fn nav(&self) -> HFONT {
        self.nav as HFONT
    }

    pub fn nav_active(&self) -> HFONT {
        self.nav_active as HFONT
    }

    pub fn page_title(&self) -> HFONT {
        self.page_title as HFONT
    }

    pub fn card_title(&self) -> HFONT {
        self.card_title as HFONT
    }

    /// 指标卡片的当前数值，比卡片标题略大、比页面标题小。
    pub fn value(&self) -> HFONT {
        self.value as HFONT
    }

    pub fn body(&self) -> HFONT {
        self.body as HFONT
    }

    pub fn small(&self) -> HFONT {
        self.small as HFONT
    }
}

fn create_font(pixel_size: i32, weight: u32, dpi: u32) -> isize {
    let face = wide(FONT_FACE);
    let height = -scale(pixel_size, dpi);
    unsafe {
        CreateFontW(
            height,
            0,
            0,
            0,
            weight as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            CLEARTYPE_QUALITY as u32,
            (DEFAULT_PITCH | FF_DONTCARE) as u32,
            face.as_ptr(),
        ) as isize
    }
}

/// 界面运行期状态：DPI、字体缓存与鼠标悬停项。
pub struct UiRuntime {
    dpi: u32,
    fonts: Option<FontSet>,
    hover: Option<NavPage>,
    hover_action: Option<PhpAction>,
    hover_row: Option<usize>,
    hover_nginx_action: Option<NginxAction>,
    hover_nginx_row: Option<usize>,
    hover_site_action: Option<SiteAction>,
    hover_site_row: Option<usize>,
    hover_dashboard_action: Option<DashboardAction>,
    hover_log_action: Option<LogsAction>,
    hover_diagnosis_action: Option<DiagnosisAction>,
    hover_settings_action: Option<SettingsAction>,
    hover_soft_row: Option<usize>,
    hover_topmost: bool,
    tracking_mouse: bool,
}

impl UiRuntime {
    pub fn new(dpi: u32) -> Self {
        Self {
            dpi: dpi.max(96),
            fonts: None,
            hover: None,
            hover_action: None,
            hover_row: None,
            hover_nginx_action: None,
            hover_nginx_row: None,
            hover_site_action: None,
            hover_site_row: None,
            hover_dashboard_action: None,
            hover_log_action: None,
            hover_diagnosis_action: None,
            hover_settings_action: None,
            hover_soft_row: None,
            hover_topmost: false,
            tracking_mouse: false,
        }
    }

    pub fn dpi(&self) -> u32 {
        self.dpi
    }

    /// DPI 变化时释放旧字体，下次绘制按新 DPI 重建。
    pub fn set_dpi(&mut self, dpi: u32) {
        let dpi = dpi.max(48);
        if dpi == self.dpi {
            return;
        }
        self.dpi = dpi;
        if let Some(fonts) = self.fonts.take() {
            fonts.release();
        }
    }

    pub fn fonts(&mut self) -> FontSet {
        if self.fonts.is_none() {
            self.fonts = Some(FontSet::create(self.dpi));
        }
        self.fonts.unwrap_or_default()
    }

    pub fn hover(&self) -> Option<NavPage> {
        self.hover
    }

    /// 返回悬停项是否发生变化，供调用方决定是否重绘。
    pub fn set_hover(&mut self, hover: Option<NavPage>) -> bool {
        if self.hover == hover {
            return false;
        }
        self.hover = hover;
        true
    }

    pub fn hover_action(&self) -> Option<PhpAction> {
        self.hover_action
    }

    pub fn hover_row(&self) -> Option<usize> {
        self.hover_row
    }

    /// 同时更新按钮与列表行的悬停状态，返回是否有变化。
    pub fn set_page_hover(&mut self, action: Option<PhpAction>, row: Option<usize>) -> bool {
        if self.hover_action == action && self.hover_row == row {
            return false;
        }
        self.hover_action = action;
        self.hover_row = row;
        true
    }

    /// 切换页面时清空页面内悬停状态。
    pub fn clear_page_hover(&mut self) {
        self.hover_action = None;
        self.hover_row = None;
        self.hover_nginx_action = None;
        self.hover_nginx_row = None;
        self.hover_site_action = None;
        self.hover_site_row = None;
        self.hover_dashboard_action = None;
        self.hover_log_action = None;
        self.hover_diagnosis_action = None;
        self.hover_settings_action = None;
        self.hover_soft_row = None;
    }

    pub fn hover_soft_row(&self) -> Option<usize> {
        self.hover_soft_row
    }

    /// 窗口置顶按钮是否处于悬停状态。
    pub fn hover_topmost(&self) -> bool {
        self.hover_topmost
    }

    /// 更新置顶按钮的悬停状态，返回是否有变化。
    pub fn set_topmost_hover(&mut self, hovered: bool) -> bool {
        if self.hover_topmost == hovered {
            return false;
        }
        self.hover_topmost = hovered;
        true
    }

    /// 更新软件管理页列表行的悬停状态，返回是否有变化。
    pub fn set_soft_hover(&mut self, row: Option<usize>) -> bool {
        if self.hover_soft_row == row {
            return false;
        }
        self.hover_soft_row = row;
        true
    }

    pub fn hover_settings_action(&self) -> Option<SettingsAction> {
        self.hover_settings_action
    }

    /// 更新设置页按钮的悬停状态，返回是否有变化。
    pub fn set_settings_hover(&mut self, action: Option<SettingsAction>) -> bool {
        if self.hover_settings_action == action {
            return false;
        }
        self.hover_settings_action = action;
        true
    }

    pub fn hover_diagnosis_action(&self) -> Option<DiagnosisAction> {
        self.hover_diagnosis_action
    }

    /// 更新诊断页按钮的悬停状态，返回是否有变化。
    pub fn set_diagnosis_hover(&mut self, action: Option<DiagnosisAction>) -> bool {
        if self.hover_diagnosis_action == action {
            return false;
        }
        self.hover_diagnosis_action = action;
        true
    }

    pub fn hover_log_action(&self) -> Option<LogsAction> {
        self.hover_log_action
    }

    /// 更新日志页按钮的悬停状态，返回是否有变化。
    pub fn set_log_hover(&mut self, action: Option<LogsAction>) -> bool {
        if self.hover_log_action == action {
            return false;
        }
        self.hover_log_action = action;
        true
    }

    pub fn hover_dashboard_action(&self) -> Option<DashboardAction> {
        self.hover_dashboard_action
    }

    /// 更新控制中心按钮的悬停状态，返回是否有变化。
    pub fn set_dashboard_hover(&mut self, action: Option<DashboardAction>) -> bool {
        if self.hover_dashboard_action == action {
            return false;
        }
        self.hover_dashboard_action = action;
        true
    }

    pub fn hover_site_action(&self) -> Option<SiteAction> {
        self.hover_site_action
    }

    pub fn hover_site_row(&self) -> Option<usize> {
        self.hover_site_row
    }

    /// 更新网站页按钮与行的悬停状态，返回是否有变化。
    pub fn set_site_hover(&mut self, action: Option<SiteAction>, row: Option<usize>) -> bool {
        if self.hover_site_action == action && self.hover_site_row == row {
            return false;
        }
        self.hover_site_action = action;
        self.hover_site_row = row;
        true
    }

    pub fn hover_nginx_action(&self) -> Option<NginxAction> {
        self.hover_nginx_action
    }

    pub fn hover_nginx_row(&self) -> Option<usize> {
        self.hover_nginx_row
    }

    /// 更新 Nginx 页按钮与行的悬停状态，返回到是否有变化。
    pub fn set_nginx_hover(&mut self, action: Option<NginxAction>, row: Option<usize>) -> bool {
        if self.hover_nginx_action == action && self.hover_nginx_row == row {
            return false;
        }
        self.hover_nginx_action = action;
        self.hover_nginx_row = row;
        true
    }

    pub fn is_tracking_mouse(&self) -> bool {
        self.tracking_mouse
    }

    pub fn set_tracking_mouse(&mut self, tracking: bool) {
        self.tracking_mouse = tracking;
    }
}
