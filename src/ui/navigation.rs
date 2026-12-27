//! 左侧导航栏：导航项定义与绘制。

use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::{
    DT_CENTER, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, HDC,
};

use crate::ui::layout::Layout;
use crate::ui::theme::Theme;
use crate::ui::{FontSet, controls, scale};

pub const NAV_ITEM_COUNT: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavPage {
    Dashboard,
    Sites,
    Php,
    Nginx,
    Logs,
    Diagnostics,
    Software,
    Settings,
}

impl NavPage {
    pub const ALL: [NavPage; NAV_ITEM_COUNT] = [
        NavPage::Dashboard,
        NavPage::Sites,
        NavPage::Php,
        NavPage::Nginx,
        NavPage::Diagnostics,
        NavPage::Software,
        NavPage::Settings,
        NavPage::Logs,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Dashboard => "控制中心",
            Self::Sites => "网站管理",
            Self::Php => "PHP 管理",
            Self::Nginx => "Nginx 管理",
            Self::Logs => "日志中心",
            Self::Diagnostics => "环境诊断",
            Self::Software => "软件管理",
            Self::Settings => "系统设置",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            Self::Dashboard => "查看本地环境状态，统一启动与停止服务",
            Self::Sites => "管理本地网站、域名与网站根目录",
            Self::Php => "登记 PHP 版本并管理 FastCGI 实例",
            Self::Nginx => "登记 Nginx 版本并管理配置文件",
            Self::Logs => "查看 RT 运行日志与网站日志",
            Self::Diagnostics => "检查环境、端口与配置问题",
            Self::Software => "下载与管理内置的 Nginx、PHP、MySQL 软件包",
            Self::Settings => "调整 RT 的行为与默认项",
        }
    }
}

pub fn draw(
    hdc: HDC,
    layout: &Layout,
    theme: &Theme,
    fonts: &FontSet,
    active: NavPage,
    hover: Option<NavPage>,
    dpi: u32,
) {
    controls::fill_rect(hdc, &layout.nav, theme.nav_bg);

    let divider_width = scale(1, dpi).max(1);
    let divider = RECT {
        left: layout.nav.right - divider_width,
        top: layout.nav.top,
        right: layout.nav.right,
        bottom: layout.nav.bottom,
    };
    controls::fill_rect(hdc, &divider, theme.nav_border);

    draw_brand(hdc, layout, theme, fonts, dpi);

    for (index, page) in NavPage::ALL.iter().enumerate() {
        let item = layout.nav_items[index];
        let is_active = *page == active;
        let is_hover = hover == Some(*page);
        let radius = scale(8, dpi);

        if is_active {
            controls::fill_round_rect(hdc, &item, radius, theme.nav_item_active);
        } else if is_hover {
            controls::fill_round_rect(hdc, &item, radius, theme.nav_item_hover);
        }

        if is_active {
            let bar_width = scale(3, dpi).max(2);
            let bar_height = scale(18, dpi);
            let center_y = (item.top + item.bottom) / 2;
            let bar = RECT {
                left: item.left + scale(4, dpi),
                top: center_y - bar_height / 2,
                right: item.left + scale(4, dpi) + bar_width,
                bottom: center_y + bar_height / 2,
            };
            controls::fill_round_rect(hdc, &bar, bar_width / 2, theme.accent);
        }

        let text_area = RECT {
            left: item.left + scale(16, dpi),
            top: item.top,
            right: item.right - scale(8, dpi),
            bottom: item.bottom,
        };
        let (font, color) = if is_active {
            (fonts.nav_active(), theme.nav_text_active)
        } else {
            (fonts.nav(), theme.nav_text)
        };
        controls::draw_text(
            hdc,
            page.title(),
            text_area,
            font,
            color,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
    }
}

fn draw_brand(hdc: HDC, layout: &Layout, theme: &Theme, fonts: &FontSet, dpi: u32) {
    let padding = scale(16, dpi);
    let logo_size = scale(34, dpi);
    let logo_top = scale(20, dpi);
    let logo = RECT {
        left: padding,
        top: logo_top,
        right: padding + logo_size,
        bottom: logo_top + logo_size,
    };
    controls::fill_round_rect(hdc, &logo, scale(8, dpi), theme.accent);
    controls::draw_text(
        hdc,
        "RT",
        logo,
        fonts.brand(),
        theme.accent_text,
        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
    );

    let text_left = logo.right + scale(10, dpi);
    let text_right = layout.nav.right - scale(8, dpi);
    let name_area = RECT {
        left: text_left,
        top: logo_top - scale(2, dpi),
        right: text_right,
        bottom: logo_top + scale(18, dpi),
    };
    controls::draw_text(
        hdc,
        "RTSM",
        name_area,
        fonts.brand(),
        theme.text_primary,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
    );

    let subtitle_area = RECT {
        left: text_left,
        top: name_area.bottom,
        right: text_right,
        bottom: name_area.bottom + scale(16, dpi),
    };
    controls::draw_text(
        hdc,
        "本地环境管理",
        subtitle_area,
        fonts.small(),
        theme.text_muted,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
    );
}
