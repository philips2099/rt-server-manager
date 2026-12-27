//! 控制中心页：一键启动 / 停止 / 重启按钮与统一服务状态提示。

use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::{
    DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, HDC,
};

use crate::platform::system_stats::{self, MonitorSample};
use crate::ui::layout::CARD_RADIUS;
use crate::ui::theme::Theme;
use crate::ui::{FontSet, controls, scale};

/// 顶部三张信息卡片的高度（96 DPI）：服务状态 / 版本配置 / 站点统计。
pub const CARDS_HEIGHT: i32 = 170;
/// CPU / 内存 / 网络波形图卡片的最小高度（96 DPI）。
pub const STATS_HEIGHT: i32 = 96;
/// 窗口变高时波形图卡片最多增长到的高度（96 DPI），让网格行数随窗口自适应。
pub const STATS_MAX_HEIGHT: i32 = 150;
/// 波形图下方运行日志至少保留的高度（96 DPI）。
const LOG_MIN_HEIGHT: i32 = 170;
/// 网格单元的目标宽高（96 DPI），单元格越密网格越细。
const GRID_CELL_WIDTH: i32 = 22;
const GRID_CELL_HEIGHT: i32 = 14;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DashboardAction {
    StartAll,
    StopAll,
    RestartAll,
}

const BUTTONS: [(DashboardAction, &str, i32); 3] = [
    (DashboardAction::StartAll, "一键启动", 92),
    (DashboardAction::StopAll, "一键停止", 92),
    (DashboardAction::RestartAll, "一键重启", 92),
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
    let height = scale(26, dpi);
    let gap = scale(6, dpi);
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

/// 一张波形图卡片。
pub struct StatCard {
    pub title: &'static str,
    pub value_text: String,
    pub area: RECT,
    /// 0.0 - 1.0 的归一化采样，用于折线。
    pub values: Vec<f32>,
}

pub struct StatsView {
    pub cards: Vec<StatCard>,
    /// 运行日志卡片的起始 y。
    pub log_top: i32,
}

/// 在顶部信息卡片下方生成 CPU / 内存 / 网络三张波形图卡片，宽度与上方卡片一致。
pub fn build_stats(body: RECT, dpi: u32, cards_top: i32, samples: &[MonitorSample]) -> StatsView {
    let gap = scale(16, dpi);
    let card_width = ((body.right - body.left) - gap * 2) / 3;
    let top = cards_top + scale(CARDS_HEIGHT, dpi) + gap;
    // 窗口更高时卡片跟着长高，网格行数随之增加；最多到 STATS_MAX_HEIGHT。
    let reserved = scale(LOG_MIN_HEIGHT, dpi);
    let available = body.bottom - top - gap * 2 - reserved;
    let height = scale(STATS_HEIGHT, dpi).max(available.min(scale(STATS_MAX_HEIGHT, dpi)));
    let latest = samples.last().copied().unwrap_or_default();
    let peak_net = samples
        .iter()
        .map(|sample| sample.net_bytes)
        .fold(0.0f64, f64::max)
        .max(1.0);

    let specs: [(&'static str, String, Vec<f32>); 3] = [
        (
            "CPU 使用率",
            system_stats::format_percent(latest.cpu),
            samples.iter().map(|sample| sample.cpu).collect(),
        ),
        (
            "内存占用",
            system_stats::format_percent(latest.memory),
            samples.iter().map(|sample| sample.memory).collect(),
        ),
        (
            "网络吞吐",
            system_stats::format_rate(latest.net_bytes),
            samples
                .iter()
                .map(|sample| sample.normalized_net(peak_net))
                .collect(),
        ),
    ];

    let cards = specs
        .into_iter()
        .enumerate()
        .map(|(index, (title, value_text, values))| {
            let left = body.left + index as i32 * (card_width + gap);
            StatCard {
                title,
                value_text,
                area: RECT {
                    left,
                    top,
                    right: left + card_width,
                    bottom: top + height,
                },
                values,
            }
        })
        .collect();

    StatsView {
        cards,
        log_top: top + height + gap,
    }
}

/// 把 0.0 - 1.0 的采样映射到矩形内的折线坐标。
pub fn sparkline_points(area: RECT, values: &[f32]) -> Vec<(i32, i32)> {
    if values.is_empty() || area.right <= area.left || area.bottom <= area.top {
        return Vec::new();
    }
    let width = (area.right - area.left - 1).max(1);
    let height = (area.bottom - area.top - 1).max(1);
    let last = (values.len() - 1).max(1);
    values
        .iter()
        .enumerate()
        .map(|(index, value)| {
            let x = area.left + (index as f32 * width as f32 / last as f32).round() as i32;
            let y = area.bottom - 1 - (value.clamp(0.0, 1.0) * height as f32).round() as i32;
            (x, y)
        })
        .collect()
}

/// 波形图折线闭合到基线的多边形，用于线下填充区域。
pub fn sparkline_area_points(points: &[(i32, i32)], area: RECT) -> Vec<(i32, i32)> {
    if points.len() < 2 {
        return Vec::new();
    }
    let mut polygon = Vec::with_capacity(points.len() + 2);
    polygon.push((points[0].0, area.bottom));
    polygon.extend(points.iter().copied());
    polygon.push((points[points.len() - 1].0, area.bottom));
    polygon
}

pub fn draw_stats(hdc: HDC, view: &StatsView, theme: &Theme, fonts: &FontSet, dpi: u32) {
    for card in &view.cards {
        let radius = scale(CARD_RADIUS, dpi);
        controls::fill_round_rect(hdc, &card.area, radius, theme.card_bg);
        controls::stroke_round_rect(hdc, &card.area, radius, theme.card_border, 1);

        let padding = scale(16, dpi);
        let title_area = RECT {
            left: card.area.left + padding,
            top: card.area.top + scale(10, dpi),
            right: card.area.right - padding,
            bottom: card.area.top + scale(32, dpi),
        };
        controls::draw_text(
            hdc,
            card.title,
            title_area,
            fonts.small(),
            theme.text_secondary,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        controls::draw_text(
            hdc,
            &card.value_text,
            title_area,
            fonts.value(),
            theme.text_primary,
            DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
        );

        let spark_area = RECT {
            left: card.area.left + padding,
            top: card.area.top + scale(36, dpi),
            right: card.area.right - padding,
            bottom: card.area.bottom - scale(14, dpi),
        };
        let points = sparkline_points(spark_area, &card.values);
        let polygon = sparkline_area_points(&points, spark_area);
        // 先填充线下区域，再叠加网格，网格透出来接近半透明效果。
        controls::fill_polygon(hdc, &polygon, theme.chart_fill);
        draw_grid(hdc, spark_area, theme, dpi);
        controls::polyline(hdc, &points, theme.chart_line, scale(2, dpi).max(1));
    }
}

/// 按目标单元格尺寸计算网格列数，宽度越大列越多。
fn grid_columns(width: i32, dpi: u32) -> i32 {
    let cell = scale(GRID_CELL_WIDTH, dpi).max(8);
    (width / cell).clamp(4, 30)
}

/// 按目标单元格尺寸计算网格行数，可用高度越大行越多。
fn grid_rows(height: i32, dpi: u32) -> i32 {
    let cell = scale(GRID_CELL_HEIGHT, dpi).max(6);
    (height / cell).clamp(2, 14)
}

/// 自适应网格：列数随宽度、行数随高度增加，与走势图风格一致。
fn draw_grid(hdc: HDC, area: RECT, theme: &Theme, dpi: u32) {
    if area.right <= area.left || area.bottom <= area.top {
        return;
    }
    let width = area.right - area.left;
    let height = area.bottom - area.top;

    let columns = grid_columns(width, dpi);
    for index in 1..columns {
        let x = area.left + width * index / columns;
        controls::fill_rect(
            hdc,
            &controls::rect(x, area.top, x + 1, area.bottom),
            theme.chart_grid,
        );
    }

    let rows = grid_rows(height, dpi);
    for index in 1..rows {
        let y = area.top + height * index / rows;
        controls::hline(hdc, area.left, area.right, y, theme.chart_grid, 1);
    }
    controls::hline(hdc, area.left, area.right, area.bottom, theme.chart_grid, 1);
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

    #[test]
    fn stats_cards_match_info_card_width_and_sit_above_log() {
        let controls = build(body(), 96, false, true);
        let samples = vec![
            MonitorSample {
                cpu: 0.2,
                memory: 0.5,
                net_bytes: 1_000.0,
            },
            MonitorSample {
                cpu: 0.6,
                memory: 0.5,
                net_bytes: 4_000.0,
            },
        ];
        let stats = build_stats(body(), 96, controls.cards_top, &samples);
        assert_eq!(stats.cards.len(), 3);

        let gap = 16;
        let card_width = ((body().right - body().left) - gap * 2) / 3;
        for card in &stats.cards {
            assert_eq!(card.area.right - card.area.left, card_width);
            assert_eq!(card.area.top, controls.cards_top + CARDS_HEIGHT + gap);
        }
        assert_eq!(stats.cards[1].area.left, stats.cards[0].area.right + gap);
        assert!(stats.log_top > stats.cards[0].area.bottom);
        assert_eq!(stats.cards[0].value_text, "60%");
        assert_eq!(stats.cards[2].values.len(), 2);
        assert_eq!(stats.cards[2].values[1], 1.0);
    }

    #[test]
    fn grid_gets_denser_with_bigger_area() {
        assert!(grid_columns(600, 96) > grid_columns(200, 96));
        assert!(grid_rows(140, 96) > grid_rows(46, 96));
        assert_eq!(grid_columns(0, 96), 4);
        assert_eq!(grid_rows(0, 96), 2);
        // 200 宽时约 9 列，比原来的 4 列明显更密。
        assert!(grid_columns(200, 96) >= 9);
    }

    #[test]
    fn taller_window_grows_stat_cards() {
        let short = RECT {
            bottom: 520,
            ..body()
        };
        let tall = RECT {
            bottom: 900,
            ..body()
        };
        let small = build_stats(short, 96, 174, &[]);
        let large = build_stats(tall, 96, 174, &[]);
        let height = |view: &StatsView| view.cards[0].area.bottom - view.cards[0].area.top;
        assert!(height(&large) > height(&small));
        assert!(large.log_top > small.log_top);
        assert!(large.log_top < tall.bottom);
    }

    #[test]
    fn sparkline_area_closes_on_baseline() {
        let area = RECT {
            left: 10,
            top: 20,
            right: 110,
            bottom: 60,
        };
        let points = sparkline_points(area, &[0.0, 0.5, 1.0]);
        let polygon = sparkline_area_points(&points, area);
        assert_eq!(polygon.len(), points.len() + 2);
        assert_eq!(polygon.first(), Some(&(10, 60)));
        assert_eq!(polygon.last(), Some(&(109, 60)));
        assert!(sparkline_area_points(&points[..1], area).is_empty());
    }

    #[test]
    fn sparkline_points_fit_inside_area() {
        let area = RECT {
            left: 10,
            top: 20,
            right: 110,
            bottom: 60,
        };
        let points = sparkline_points(area, &[0.0, 0.5, 1.0]);
        assert_eq!(points.len(), 3);
        assert_eq!(points[0], (10, 59));
        assert_eq!(points[2], (109, 20));
        assert!(points.iter().all(|(x, y)| *x >= area.left
            && *x < area.right
            && *y >= area.top
            && *y < area.bottom));
        assert!(sparkline_points(area, &[]).is_empty());
    }
}
