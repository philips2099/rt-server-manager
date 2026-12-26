//! 控制中心页：一键启动 / 停止 / 重启按钮与统一服务状态提示。

use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::{
    DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, HDC,
};

use crate::ui::theme::Theme;
use crate::ui::{FontSet, controls, scale};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DashboardAction {
    StartAll,
    StopAll,
    RestartAll,
}

const BUTTONS: [(DashboardAction, &str, i32); 3] = [
    (DashboardAction::StartAll, "一键启动", 104),
    (DashboardAction::StopAll, "一键停止", 104),
    (DashboardAction::RestartAll, "一键重启", 104),
];

pub struct DashButton {
    pub action: DashboardAction,
    pub label: &'static str,
    pub rect: RECT,
    pub enabled: bool,
}

pub struct DashboardView {
    pub buttons: Vec<DashButton>,
    pub info_rect: RECT,
    /// 卡片区域起始 y，供原卡片绘制复用。
    pub cards_top: i32,
}

pub fn build(body: RECT, dpi: u32, busy: bool, has_running: bool) -> DashboardView {
    let height = scale(32, dpi);
    let gap = scale(8, dpi);
    let mut buttons = Vec::with_capacity(BUTTONS.len());
    let mut x = body.left;
    for (action, label, width) in BUTTONS {
        let width = scale(width, dpi);
        let enabled = !busy
            && match action {
                DashboardAction::StartAll => !has_running,
                DashboardAction::StopAll | DashboardAction::RestartAll => has_running,
            };
        buttons.push(DashButton {
            action,
            label,
            rect: RECT {
                left: x,
                top: body.top,
                right: x + width,
                bottom: body.top + height,
            },
            enabled,
        });
        x += width + gap;
    }

    let info_top = body.top + height + scale(10, dpi);
    let info_rect = RECT {
        left: body.left,
        top: info_top,
        right: body.right,
        bottom: info_top + scale(20, dpi),
    };

    DashboardView {
        buttons,
        cards_top: info_rect.bottom + scale(14, dpi),
        info_rect,
    }
}

pub fn hit_action(view: &DashboardView, x: i32, y: i32) -> Option<DashboardAction> {
    view.buttons
        .iter()
        .find(|button| {
            button.enabled
                && x >= button.rect.left
                && x < button.rect.right
                && y >= button.rect.top
                && y < button.rect.bottom
        })
        .map(|button| button.action)
}

pub fn draw(
    hdc: HDC,
    view: &DashboardView,
    theme: &Theme,
    fonts: &FontSet,
    dpi: u32,
    status_message: &str,
    busy: bool,
    hover: Option<DashboardAction>,
) {
    for button in &view.buttons {
        draw_button(hdc, button, theme, fonts, dpi, hover == Some(button.action));
    }

    let info = if busy {
        "正在执行统一服务操作，请稍候…".to_string()
    } else if status_message.is_empty() {
        "一键启动按「PHP FastCGI → 网站配置 → Nginx」顺序执行，失败时自动清理本次启动的进程；一键停止先停 Nginx，再停 RT 管理的 PHP 实例。".to_string()
    } else {
        status_message.to_string()
    };
    controls::draw_text(
        hdc,
        &info,
        view.info_rect,
        fonts.small(),
        theme.text_secondary,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
    );
}

fn draw_button(
    hdc: HDC,
    button: &DashButton,
    theme: &Theme,
    fonts: &FontSet,
    dpi: u32,
    hovered: bool,
) {
    let primary = button.action == DashboardAction::StartAll;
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

    fn body() -> RECT {
        RECT {
            left: 244,
            top: 104,
            right: 1156,
            bottom: 700,
        }
    }

    #[test]
    fn stop_and_restart_need_running_services() {
        let view = build(body(), 96, false, false);
        let enabled = |action: DashboardAction| {
            view.buttons
                .iter()
                .find(|button| button.action == action)
                .map(|button| button.enabled)
                .unwrap_or(false)
        };
        assert!(enabled(DashboardAction::StartAll));
        assert!(!enabled(DashboardAction::StopAll));
        assert!(!enabled(DashboardAction::RestartAll));
        assert_eq!(
            hit_action(&view, body().left + 1, body().top + 1),
            Some(DashboardAction::StartAll)
        );
    }

    #[test]
    fn start_is_disabled_while_services_run() {
        let view = build(body(), 96, false, true);
        let enabled = |action: DashboardAction| {
            view.buttons
                .iter()
                .find(|button| button.action == action)
                .map(|button| button.enabled)
                .unwrap_or(false)
        };
        assert!(!enabled(DashboardAction::StartAll));
        assert!(enabled(DashboardAction::StopAll));
        assert!(enabled(DashboardAction::RestartAll));
    }

    #[test]
    fn busy_disables_all_buttons() {
        let view = build(body(), 96, true, true);
        assert!(view.buttons.iter().all(|button| !button.enabled));
        assert_eq!(hit_action(&view, body().left + 1, body().top + 1), None);
    }

    #[test]
    fn cards_start_below_buttons() {
        let view = build(body(), 96, false, true);
        assert!(view.cards_top > view.info_rect.bottom);
        assert!(view.cards_top > body().top);
    }
}
