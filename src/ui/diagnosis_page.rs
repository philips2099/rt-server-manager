//! 环境诊断页面：一键 / 单项诊断按钮、结果列表与选中项详情。

use windows_sys::Win32::Foundation::{COLORREF, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, HDC,
};

use crate::diagnostics::{CheckItem, Status};
use crate::ui::layout::{CARD_RADIUS, Layout};
use crate::ui::pages;
use crate::ui::theme::Theme;
use crate::ui::{FontSet, controls, scale};

/// 警告使用橙色，主题中没有单独字段。
const WARNING_COLOR: COLORREF = 0x0000_8CBF;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagnosisAction {
    RunAll,
    RunPhp,
    RunNginx,
    RunSites,
    RunPorts,
    CopyReport,
}

const BUTTON_DEFS: [(DiagnosisAction, &str, i32); 6] = [
    (DiagnosisAction::RunAll, "一键诊断", 112),
    (DiagnosisAction::RunPhp, "PHP 诊断", 96),
    (DiagnosisAction::RunNginx, "Nginx 诊断", 104),
    (DiagnosisAction::RunSites, "网站诊断", 96),
    (DiagnosisAction::RunPorts, "端口诊断", 96),
    (DiagnosisAction::CopyReport, "复制报告", 96),
];

pub struct DiagnosisButton {
    pub action: DiagnosisAction,
    pub label: &'static str,
    pub rect: RECT,
    pub enabled: bool,
    pub primary: bool,
}

pub struct DiagnosisView {
    pub buttons: Vec<DiagnosisButton>,
    pub info_rect: RECT,
    pub list_rect: RECT,
    pub list_header_rect: RECT,
    pub rows: Vec<(usize, RECT)>,
    pub detail_rect: RECT,
}

pub struct DiagnosisPageData<'a> {
    pub items: &'a [CheckItem],
    pub selected: usize,
    pub running: bool,
    pub scroll: usize,
    pub summary: &'a str,
    pub has_report: bool,
    pub generated_at: &'a str,
}

pub fn build(layout: &Layout, dpi: u32, data: &DiagnosisPageData<'_>) -> DiagnosisView {
    let body = pages::content_body(layout, dpi);
    let button_height = scale(32, dpi);
    let gap = scale(8, dpi);

    let mut buttons = Vec::with_capacity(BUTTON_DEFS.len());
    let mut x = body.left;
    for (action, label, width) in BUTTON_DEFS {
        let width = scale(width, dpi);
        buttons.push(DiagnosisButton {
            action,
            label,
            rect: RECT {
                left: x,
                top: body.top,
                right: x + width,
                bottom: body.top + button_height,
            },
            enabled: !data.running || action == DiagnosisAction::CopyReport,
            primary: action == DiagnosisAction::RunAll,
        });
        x += width + gap;
    }

    let info_top = body.top + button_height + scale(10, dpi);
    let info_rect = RECT {
        left: body.left,
        top: info_top,
        right: body.right,
        bottom: info_top + scale(20, dpi),
    };

    let detail_height = scale(74, dpi);
    let list_top = info_rect.bottom + scale(8, dpi);
    let list_rect = RECT {
        left: body.left,
        top: list_top,
        right: body.right,
        bottom: body.bottom - detail_height - gap,
    };
    let detail_rect = RECT {
        left: body.left,
        top: body.bottom - detail_height,
        right: body.right,
        bottom: body.bottom,
    };

    let padding = scale(12, dpi);
    let list_header_rect = RECT {
        left: list_rect.left + padding,
        top: list_rect.top + scale(8, dpi),
        right: list_rect.right - padding,
        bottom: list_rect.top + scale(8, dpi) + scale(22, dpi),
    };

    let row_height = scale(30, dpi);
    let mut rows = Vec::new();
    let mut top = list_header_rect.bottom + scale(4, dpi);
    for index in data.scroll..data.items.len() {
        if top + row_height > list_rect.bottom - scale(6, dpi) {
            break;
        }
        rows.push((
            index,
            RECT {
                left: list_rect.left + scale(6, dpi),
                top,
                right: list_rect.right - scale(6, dpi),
                bottom: top + row_height,
            },
        ));
        top += row_height;
    }

    DiagnosisView {
        buttons,
        info_rect,
        list_rect,
        list_header_rect,
        rows,
        detail_rect,
    }
}

pub fn hit_action(view: &DiagnosisView, x: i32, y: i32) -> Option<DiagnosisAction> {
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

pub fn hit_row(view: &DiagnosisView, x: i32, y: i32) -> Option<usize> {
    view.rows
        .iter()
        .find(|(_, rect)| x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom)
        .map(|(index, _)| *index)
}

pub fn status_color(status: Status, theme: &Theme) -> COLORREF {
    match status {
        Status::Ok => theme.success,
        Status::Warning => WARNING_COLOR,
        Status::Error => theme.danger,
        Status::Skipped => theme.text_muted,
    }
}

pub fn draw(
    hdc: HDC,
    view: &DiagnosisView,
    theme: &Theme,
    fonts: &FontSet,
    dpi: u32,
    data: &DiagnosisPageData<'_>,
    hover: Option<DiagnosisAction>,
) {
    for button in &view.buttons {
        draw_button(hdc, button, theme, fonts, dpi, hover == Some(button.action));
    }

    let info = if data.running {
        "正在执行诊断：文件检查、nginx -t 与 HTTP 探测可能需要数十秒…".to_string()
    } else if !data.has_report {
        "尚未运行诊断。一键诊断会检查 PHP、Nginx、网站与端口，只读取信息，不会停止任何进程。"
            .to_string()
    } else {
        format!(
            "诊断时间 {} · {} · 点击结果行查看完整详情",
            data.generated_at, data.summary
        )
    };
    controls::draw_text(
        hdc,
        &info,
        view.info_rect,
        fonts.small(),
        if data.running {
            theme.accent
        } else {
            theme.text_muted
        },
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
    );

    draw_list(hdc, view, theme, fonts, data, dpi);
    draw_detail(hdc, view, theme, fonts, data);
}

fn draw_list(
    hdc: HDC,
    view: &DiagnosisView,
    theme: &Theme,
    fonts: &FontSet,
    data: &DiagnosisPageData<'_>,
    dpi: u32,
) {
    let radius = scale(CARD_RADIUS, dpi);
    controls::fill_round_rect(hdc, &view.list_rect, radius, theme.card_bg);
    controls::stroke_round_rect(hdc, &view.list_rect, radius, theme.card_border, 1);

    let header = if data.items.is_empty() {
        "诊断结果".to_string()
    } else {
        format!("诊断结果（{} 项）· {}", data.items.len(), data.summary)
    };
    controls::draw_text(
        hdc,
        &header,
        view.list_header_rect,
        fonts.body(),
        theme.text_primary,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
    );

    if data.items.is_empty() {
        controls::draw_text(
            hdc,
            if data.has_report {
                "本次诊断没有检查项"
            } else {
                "点击「一键诊断」开始检查"
            },
            RECT {
                left: view.list_header_rect.left,
                top: view.list_header_rect.bottom,
                right: view.list_header_rect.right,
                bottom: view.list_rect.bottom,
            },
            fonts.small(),
            theme.text_muted,
            DT_LEFT | DT_SINGLELINE | DT_NOPREFIX,
        );
        return;
    }

    for (index, rect) in &view.rows {
        let Some(item) = data.items.get(*index) else {
            continue;
        };
        if *index == data.selected {
            let inset = RECT {
                left: rect.left,
                top: rect.top + scale(1, dpi),
                right: rect.right,
                bottom: rect.bottom - scale(1, dpi),
            };
            controls::fill_round_rect(hdc, &inset, scale(6, dpi), theme.nav_item_hover);
        }

        let padding = scale(10, dpi);
        let status_width = scale(56, dpi);
        let group_width = scale(56, dpi);
        let name_width = scale(220, dpi);
        let mut left = rect.left + padding;

        let cells: [(i32, String, COLORREF); 4] = [
            (
                status_width,
                item.status.label().to_string(),
                status_color(item.status, theme),
            ),
            (
                group_width,
                item.group.label().to_string(),
                theme.text_muted,
            ),
            (
                name_width,
                format!("{} · {}", item.target, item.name),
                theme.text_primary,
            ),
            (0, item.detail.clone(), theme.text_secondary),
        ];
        for (width, text, color) in cells {
            let cell = RECT {
                left,
                top: rect.top,
                right: match width {
                    0 => rect.right - padding,
                    _ => left + width,
                },
                bottom: rect.bottom,
            };
            controls::draw_text(
                hdc,
                &text,
                cell,
                fonts.small(),
                color,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
            );
            left = cell.right;
        }
    }
}

fn draw_detail(
    hdc: HDC,
    view: &DiagnosisView,
    theme: &Theme,
    fonts: &FontSet,
    data: &DiagnosisPageData<'_>,
) {
    let radius = scale(CARD_RADIUS, 96);
    controls::fill_round_rect(hdc, &view.detail_rect, radius, theme.card_bg);
    controls::stroke_round_rect(hdc, &view.detail_rect, radius, theme.card_border, 1);

    let padding = scale(12, 96);
    let inner = RECT {
        left: view.detail_rect.left + padding,
        top: view.detail_rect.top + scale(8, 96),
        right: view.detail_rect.right - padding,
        bottom: view.detail_rect.bottom - scale(6, 96),
    };

    let (text, color) = match data.items.get(data.selected) {
        Some(item) => (
            format!(
                "[{}] {} · {} · {}\n{}",
                item.group.label(),
                item.target,
                item.name,
                item.status.label(),
                item.detail
            ),
            status_color(item.status, theme),
        ),
        None => ("选择一行查看完整诊断说明。".to_string(), theme.text_muted),
    };

    controls::draw_text(
        hdc,
        &text,
        inner,
        fonts.small(),
        color,
        DT_LEFT | DT_WORDBREAK | DT_NOPREFIX,
    );
}

fn draw_button(
    hdc: HDC,
    button: &DiagnosisButton,
    theme: &Theme,
    fonts: &FontSet,
    dpi: u32,
    hovered: bool,
) {
    let radius = scale(6, dpi);
    let (fill, border, text_color) = if !button.enabled {
        (theme.disabled_bg, theme.card_border, theme.text_muted)
    } else if button.primary {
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
    use crate::diagnostics::{CheckItem, Group};
    use crate::ui::layout;

    fn items(count: usize) -> Vec<CheckItem> {
        (0..count)
            .map(|index| CheckItem {
                group: Group::Php,
                target: "PHP 7.4.3".to_string(),
                name: format!("检查 {index}"),
                status: Status::Ok,
                detail: "正常".to_string(),
            })
            .collect()
    }

    fn data<'a>(items: &'a [CheckItem]) -> DiagnosisPageData<'a> {
        DiagnosisPageData {
            items,
            selected: 0,
            running: false,
            scroll: 0,
            summary: "正常 1 · 警告 0 · 错误 0 · 未检测 0",
            has_report: true,
            generated_at: "2026-12-26 10:00:00",
        }
    }

    #[test]
    fn buttons_disable_while_running() {
        let layout = layout::compute(1180, 760, 96);
        let items = items(1);
        let mut page = data(&items);
        page.running = true;
        let view = build(&layout, 96, &page);

        let run_all = view
            .buttons
            .iter()
            .find(|button| button.action == DiagnosisAction::RunAll)
            .unwrap();
        assert!(!run_all.enabled);
        assert_eq!(
            hit_action(&view, run_all.rect.left + 2, run_all.rect.top + 2),
            None
        );

        let copy = view
            .buttons
            .iter()
            .find(|button| button.action == DiagnosisAction::CopyReport)
            .unwrap();
        assert!(copy.enabled);
    }

    #[test]
    fn rows_are_hit_testable_and_scrollable() {
        let layout = layout::compute(1180, 760, 96);
        let items = items(40);
        let mut page = data(&items);
        page.scroll = 3;
        let view = build(&layout, 96, &page);
        assert_eq!(view.rows.first().map(|(index, _)| *index), Some(3));
        let (index, rect) = &view.rows[1];
        assert_eq!(hit_row(&view, rect.left + 4, rect.top + 4), Some(*index));
        assert_eq!(hit_row(&view, view.rows[0].1.left + 4, 0), None);
    }

    #[test]
    fn status_colors_are_distinct() {
        let theme = Theme::for_config("light");
        assert_ne!(
            status_color(Status::Ok, &theme),
            status_color(Status::Error, &theme)
        );
        assert_ne!(
            status_color(Status::Warning, &theme),
            status_color(Status::Skipped, &theme)
        );
    }
}
