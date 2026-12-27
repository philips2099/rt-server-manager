//! Nginx 管理页面：版本列表、操作按钮与单实例运行状态。
//!
//! 绘制与命中测试共用同一个 `NginxView`，避免两处坐标计算出现偏差。

use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::{
    DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_TOP, DT_VCENTER,
    HDC,
};

use crate::nginx::model::NginxVersion;
use crate::nginx::runtime::NginxInstance;
use crate::ui::layout::{CARD_RADIUS, Layout};
use crate::ui::pages;
use crate::ui::theme::Theme;
use crate::ui::{FontSet, controls, scale};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NginxAction {
    AddDirectory,
    Start,
    Stop,
    Restart,
    Reload,
    TestConfig,
    SetDefault,
    OpenConfig,
    OpenLogs,
    OpenRoot,
    Remove,
    Refresh,
}

const BUTTON_DEFS: [(NginxAction, &str, i32); 12] = [
    (NginxAction::AddDirectory, "添加 Nginx 目录", 148),
    (NginxAction::Start, "启动", 64),
    (NginxAction::Stop, "停止", 64),
    (NginxAction::Restart, "重启", 64),
    (NginxAction::Reload, "重载配置", 88),
    (NginxAction::TestConfig, "配置测试", 88),
    (NginxAction::SetDefault, "设为默认", 88),
    (NginxAction::OpenConfig, "打开 nginx.conf", 124),
    (NginxAction::OpenLogs, "打开日志目录", 108),
    (NginxAction::OpenRoot, "打开根目录", 96),
    (NginxAction::Remove, "移除登记", 88),
    (NginxAction::Refresh, "刷新状态", 88),
];

pub struct NginxButton {
    pub action: NginxAction,
    pub label: &'static str,
    pub rect: RECT,
    pub enabled: bool,
}

pub struct NginxView {
    pub body: RECT,
    pub buttons: Vec<NginxButton>,
    pub rows: Vec<(usize, RECT)>,
    pub message_rect: RECT,
}

pub struct NginxPageData<'a> {
    pub versions: &'a [NginxVersion],
    pub instance: Option<&'a NginxInstance>,
    pub selected: Option<&'a str>,
    pub default_nginx_id: Option<&'a str>,
    pub status_message: &'a str,
    pub load_error: Option<&'a str>,
    pub busy: bool,
}

pub fn build(layout: &Layout, dpi: u32, data: &NginxPageData<'_>) -> NginxView {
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
        buttons.push(NginxButton {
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

    NginxView {
        body,
        buttons,
        rows,
        message_rect,
    }
}

fn is_enabled(action: NginxAction, data: &NginxPageData<'_>) -> bool {
    let has_selection = data.selected.is_some();
    let running = data
        .selected
        .map(|id| {
            data.instance
                .map(|instance| instance.version_id == id)
                .unwrap_or(false)
        })
        .unwrap_or(false);
    let selected = data
        .selected
        .and_then(|id| data.versions.iter().find(|version| version.id == id));

    match action {
        NginxAction::AddDirectory => !data.busy,
        NginxAction::Start => has_selection && !running && !data.busy,
        NginxAction::Stop | NginxAction::Restart | NginxAction::Reload => running && !data.busy,
        NginxAction::TestConfig => has_selection && !data.busy,
        NginxAction::SetDefault => has_selection && !data.busy,
        NginxAction::OpenConfig | NginxAction::OpenLogs | NginxAction::OpenRoot => {
            selected.is_some()
        }
        NginxAction::Remove => has_selection && !running && !data.busy,
        NginxAction::Refresh => !data.busy,
    }
}

pub fn hit_action(view: &NginxView, x: i32, y: i32) -> Option<NginxAction> {
    view.buttons
        .iter()
        .find(|button| button.enabled && point_in(&button.rect, x, y))
        .map(|button| button.action)
}

pub fn hit_row(view: &NginxView, x: i32, y: i32) -> Option<usize> {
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
    view: &NginxView,
    theme: &Theme,
    fonts: &FontSet,
    dpi: u32,
    data: &NginxPageData<'_>,
    hover_action: Option<NginxAction>,
    hover_row: Option<usize>,
) {
    for button in &view.buttons {
        let hovered = hover_action == Some(button.action) && button.enabled;
        draw_button(hdc, button, theme, fonts, dpi, hovered);
    }

    let message = if data.busy {
        "正在执行后台操作，请稍候…".to_string()
    } else if let Some(error) = data.load_error {
        format!("nginx_versions.json 读取失败：{error}")
    } else if data.status_message.is_empty() {
        "提示：RT 同一时间只运行一个 Nginx 实例；切换版本会先停止当前实例。".to_string()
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
            "尚未登记 Nginx 版本。\n点击「添加 Nginx 目录」选择包含 nginx.exe 与 conf/nginx.conf 的目录，RT 会检测版本、配置与目录可写状态。",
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
        if data.default_nginx_id == Some(version.id.as_str()) {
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
        let detail = format!("{} · {}", version.version, version.root);
        controls::draw_text(
            hdc,
            &detail,
            detail_area,
            fonts.small(),
            theme.text_secondary,
            DT_LEFT | DT_TOP | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
        );

        let running = data
            .instance
            .filter(|instance| instance.version_id == version.id);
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
            None => "未启动".to_string(),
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
    button: &NginxButton,
    theme: &Theme,
    fonts: &FontSet,
    dpi: u32,
    hovered: bool,
) {
    let primary = matches!(button.action, NginxAction::AddDirectory);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::layout;

    fn version(id: &str, port: u16) -> NginxVersion {
        NginxVersion {
            id: id.to_string(),
            name: format!("Nginx {id}"),
            version: "1.26.3".to_string(),
            root: "D:/nginx".to_string(),
            nginx_exe: "D:/nginx/nginx.exe".to_string(),
            config_file: "D:/nginx/conf/nginx.conf".to_string(),
            logs_dir: "D:/nginx/logs".to_string(),
            temp_dir: "D:/nginx/temp".to_string(),
            http_port: port,
            enabled: true,
        }
    }

    #[test]
    fn stop_and_reload_require_running_selection() {
        let versions = vec![version("nginx-126", 80)];
        let layout = layout::compute(1200, 800, 96);
        let data = NginxPageData {
            versions: &versions,
            instance: None,
            selected: Some("nginx-126"),
            default_nginx_id: None,
            status_message: "",
            load_error: None,
            busy: false,
        };
        let view = build(&layout, 96, &data);
        let enabled = |action: NginxAction| {
            view.buttons
                .iter()
                .find(|button| button.action == action)
                .map(|button| button.enabled)
                .unwrap_or(false)
        };
        assert!(enabled(NginxAction::Start));
        assert!(!enabled(NginxAction::Stop));
        assert!(!enabled(NginxAction::Reload));
        assert!(enabled(NginxAction::TestConfig));
    }

    #[test]
    fn empty_registry_keeps_buttons_but_no_rows() {
        let layout = layout::compute(1200, 800, 96);
        let data = NginxPageData {
            versions: &[],
            instance: None,
            selected: None,
            default_nginx_id: None,
            status_message: "",
            load_error: None,
            busy: false,
        };
        let view = build(&layout, 96, &data);
        assert!(view.rows.is_empty());
        assert!(hit_action(&view, view.body.left + 1, view.body.top + 1).is_some());
    }
}
