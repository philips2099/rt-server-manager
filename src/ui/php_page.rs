//! PHP 管理页面：版本列表、操作按钮与状态展示。
//!
//! 绘制与命中测试共用同一个 `PhpView`，避免两处坐标计算出现偏差。

use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::{
    DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_TOP, DT_VCENTER,
    HDC,
};

use crate::php::fastcgi::FastCgiInstance;
use crate::php::model::PhpVersion;
use crate::ui::layout::{CARD_RADIUS, Layout};
use crate::ui::pages;
use crate::ui::theme::Theme;
use crate::ui::{FontSet, controls, scale};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhpAction {
    AddDirectory,
    Start,
    Stop,
    SetDefault,
    EditPort,
    EditIni,
    OpenIni,
    Remove,
    Refresh,
}

const BUTTON_DEFS: [(PhpAction, &str, i32); 9] = [
    (PhpAction::AddDirectory, "添加 PHP 目录", 132),
    (PhpAction::Start, "启动", 76),
    (PhpAction::Stop, "停止", 76),
    (PhpAction::SetDefault, "设为默认", 96),
    (PhpAction::EditPort, "修改端口", 96),
    (PhpAction::EditIni, "php.ini 设置", 108),
    (PhpAction::OpenIni, "打开 php.ini", 108),
    (PhpAction::Remove, "移除登记", 96),
    (PhpAction::Refresh, "刷新状态", 96),
];

pub struct PhpButton {
    pub action: PhpAction,
    pub label: &'static str,
    pub rect: RECT,
    pub enabled: bool,
}

pub struct PhpView {
    pub body: RECT,
    pub buttons: Vec<PhpButton>,
    pub rows: Vec<(usize, RECT)>,
    pub message_rect: RECT,
}

pub struct PhpPageData<'a> {
    pub versions: &'a [PhpVersion],
    pub fastcgi: &'a [FastCgiInstance],
    pub selected: Option<&'a str>,
    pub default_php_id: Option<&'a str>,
    pub status_message: &'a str,
    pub load_error: Option<&'a str>,
    pub busy: bool,
}

pub fn build(layout: &Layout, dpi: u32, data: &PhpPageData<'_>) -> PhpView {
    let body = pages::content_body(layout, dpi);
    let button_height = scale(32, dpi);
    let gap = scale(8, dpi);
    let row_height = scale(64, dpi);

    let mut buttons = Vec::with_capacity(BUTTON_DEFS.len());
    let mut x = body.left;
    let mut y = body.top;
    for (action, label, width) in BUTTON_DEFS {
        let width = scale(width, dpi);
        if x + width > body.right && x > body.left {
            x = body.left;
            y += button_height + gap;
        }
        buttons.push(PhpButton {
            action,
            label,
            rect: RECT {
                left: x,
                top: y,
                right: x + width,
                bottom: y + button_height,
            },
            enabled: is_enabled(action, data),
        });
        x += width + gap;
    }

    let message_top = y + button_height + scale(10, dpi);
    let message_rect = RECT {
        left: body.left,
        top: message_top,
        right: body.right,
        bottom: message_top + scale(20, dpi),
    };

    let mut rows = Vec::new();
    let mut row_top = message_rect.bottom + scale(8, dpi);
    for index in 0..data.versions.len() {
        if row_top + row_height > body.bottom {
            break;
        }
        rows.push((
            index,
            RECT {
                left: body.left,
                top: row_top,
                right: body.right,
                bottom: row_top + row_height,
            },
        ));
        row_top += row_height + gap;
    }

    PhpView {
        body,
        buttons,
        rows,
        message_rect,
    }
}

fn is_enabled(action: PhpAction, data: &PhpPageData<'_>) -> bool {
    let has_selection = data.selected.is_some();
    let running = data
        .selected
        .map(|id| {
            data.fastcgi
                .iter()
                .any(|instance| instance.version_id == id)
        })
        .unwrap_or(false);
    let selected = data
        .selected
        .and_then(|id| data.versions.iter().find(|version| version.id == id));
    let has_ini = selected
        .map(|version| !version.php_ini.trim().is_empty())
        .unwrap_or(false);

    match action {
        PhpAction::AddDirectory => !data.busy,
        PhpAction::Start => has_selection && !running && !data.busy,
        PhpAction::Stop => running && !data.busy,
        PhpAction::SetDefault => has_selection && !data.busy,
        PhpAction::EditPort => has_selection && !running && !data.busy,
        PhpAction::EditIni | PhpAction::OpenIni => has_selection && has_ini,
        PhpAction::Remove => has_selection && !running && !data.busy,
        PhpAction::Refresh => !data.busy,
    }
}

pub fn hit_action(view: &PhpView, x: i32, y: i32) -> Option<PhpAction> {
    view.buttons
        .iter()
        .find(|button| button.enabled && point_in(&button.rect, x, y))
        .map(|button| button.action)
}

pub fn hit_row(view: &PhpView, x: i32, y: i32) -> Option<usize> {
    view.rows
        .iter()
        .find(|(_, rect)| point_in(rect, x, y))
        .map(|(index, _)| *index)
}

fn point_in(rect: &RECT, x: i32, y: i32) -> bool {
    x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom
}

pub fn draw(
    hdc: HDC,
    view: &PhpView,
    theme: &Theme,
    fonts: &FontSet,
    dpi: u32,
    data: &PhpPageData<'_>,
    hover_action: Option<PhpAction>,
    hover_row: Option<usize>,
) {
    for button in &view.buttons {
        let hovered = hover_action == Some(button.action) && button.enabled;
        draw_button(hdc, button, theme, fonts, dpi, hovered);
    }

    let message = if data.busy {
        "正在执行后台操作，请稍候…".to_string()
    } else if let Some(error) = data.load_error {
        format!("php_versions.json 读取失败：{error}")
    } else if data.status_message.is_empty() {
        "提示：先选择 PHP 版本，再使用上方按钮启动、停止或修改配置。".to_string()
    } else {
        data.status_message.to_string()
    };
    controls::draw_text(
        hdc,
        &message,
        view.message_rect,
        fonts.small(),
        if data.load_error.is_some() && !data.busy {
            theme.danger
        } else {
            theme.text_secondary
        },
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
    );

    if data.versions.is_empty() {
        let area = RECT {
            left: view.body.left,
            top: view.message_rect.bottom + scale(16, dpi),
            right: view.body.right,
            bottom: view.message_rect.bottom + scale(96, dpi),
        };
        controls::fill_round_rect(hdc, &area, scale(CARD_RADIUS, dpi), theme.card_bg);
        controls::stroke_round_rect(hdc, &area, scale(CARD_RADIUS, dpi), theme.card_border, 1);
        controls::draw_text(
            hdc,
            "尚未登记 PHP 版本。\n点击「添加 PHP 目录」选择包含 php.exe 与 php-cgi.exe 的目录，RT 会检测版本、架构与线程模式。",
            RECT {
                left: area.left + scale(16, dpi),
                top: area.top + scale(16, dpi),
                right: area.right - scale(16, dpi),
                bottom: area.bottom - scale(16, dpi),
            },
            fonts.body(),
            theme.text_secondary,
            DT_LEFT | DT_NOPREFIX,
        );
        return;
    }

    for (index, rect) in &view.rows {
        let Some(version) = data.versions.get(*index) else {
            continue;
        };
        let selected = data.selected == Some(version.id.as_str());
        let hovered = hover_row == Some(*index);
        let fill = if selected {
            theme.nav_item_active
        } else if hovered {
            theme.nav_item_hover
        } else {
            theme.card_bg
        };
        controls::fill_round_rect(hdc, rect, scale(CARD_RADIUS, dpi), fill);
        controls::stroke_round_rect(hdc, rect, scale(CARD_RADIUS, dpi), theme.card_border, 1);

        if selected {
            let bar_width = scale(3, dpi).max(2);
            let bar = RECT {
                left: rect.left,
                top: rect.top + scale(12, dpi),
                right: rect.left + bar_width,
                bottom: rect.bottom - scale(12, dpi),
            };
            controls::fill_round_rect(hdc, &bar, bar_width / 2, theme.accent);
        }

        let padding = scale(16, dpi);
        let name_area = RECT {
            left: rect.left + padding,
            top: rect.top + scale(9, dpi),
            right: rect.right - scale(220, dpi),
            bottom: rect.top + scale(31, dpi),
        };
        controls::draw_text(
            hdc,
            &version.name,
            name_area,
            fonts.card_title(),
            theme.text_primary,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );

        let name_width = controls::text_size(hdc, &version.name, fonts.card_title()).0;
        if data.default_php_id == Some(version.id.as_str()) {
            let badge = RECT {
                left: name_area.left + name_width + scale(8, dpi),
                top: rect.top + scale(12, dpi),
                right: name_area.left + name_width + scale(44, dpi),
                bottom: rect.top + scale(28, dpi),
            };
            if badge.right < rect.right - scale(220, dpi) {
                controls::fill_round_rect(hdc, &badge, scale(4, dpi), theme.accent);
                controls::draw_text(
                    hdc,
                    "默认",
                    badge,
                    fonts.small(),
                    theme.accent_text,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                );
            }
        }

        let detail_area = RECT {
            left: rect.left + padding,
            top: rect.top + scale(31, dpi),
            right: rect.right - scale(220, dpi),
            bottom: rect.bottom - scale(8, dpi),
        };
        let detail = format!(
            "{} · {} · {}",
            version.platform_label(),
            version.listen_address(),
            version.root
        );
        controls::draw_text(
            hdc,
            &detail,
            detail_area,
            fonts.small(),
            theme.text_secondary,
            DT_LEFT | DT_TOP | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
        );

        let running = data
            .fastcgi
            .iter()
            .find(|instance| instance.version_id == version.id);
        let (status_text, status_color) = match running {
            Some(instance) => (
                format!("运行中 · PID {}", instance.identity.pid),
                theme.success,
            ),
            None => ("未启动".to_string(), theme.text_muted),
        };
        let status_area = RECT {
            left: rect.right - scale(212, dpi),
            top: rect.top + scale(9, dpi),
            right: rect.right - padding,
            bottom: rect.top + scale(31, dpi),
        };
        controls::draw_text(
            hdc,
            &status_text,
            status_area,
            fonts.small(),
            status_color,
            DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );

        let meta_area = RECT {
            left: rect.right - scale(212, dpi),
            top: rect.top + scale(31, dpi),
            right: rect.right - padding,
            bottom: rect.bottom - scale(8, dpi),
        };
        let meta = match running {
            Some(instance) => format!("启动于 {}", instance.started_at),
            None => format!("端口 {}（点击可修改）", version.fastcgi_port),
        };
        controls::draw_text(
            hdc,
            &meta,
            meta_area,
            fonts.small(),
            theme.text_muted,
            DT_RIGHT | DT_TOP | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
        );
    }
}

fn draw_button(
    hdc: HDC,
    button: &PhpButton,
    theme: &Theme,
    fonts: &FontSet,
    dpi: u32,
    hovered: bool,
) {
    let primary = matches!(button.action, PhpAction::AddDirectory);
    let radius = scale(6, dpi);

    let (fill, border, text_color) = if !button.enabled {
        (theme.disabled_bg, theme.card_border, theme.text_muted)
    } else if primary {
        (
            if hovered {
                theme.accent_hover
            } else {
                theme.accent
            },
            theme.accent,
            theme.accent_text,
        )
    } else if hovered {
        (theme.nav_item_hover, theme.accent, theme.text_primary)
    } else {
        (theme.card_bg, theme.card_border, theme.text_primary)
    };

    controls::fill_round_rect(hdc, &button.rect, radius, fill);
    controls::stroke_round_rect(hdc, &button.rect, radius, border, 1);
    controls::draw_text(
        hdc,
        button.label,
        button.rect,
        fonts.body(),
        text_color,
        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
    );
}
