//! 日志中心页面：来源列表、工具按钮与日志内容视图。
//!
//! 绘制与命中测试共用同一个 `LogsView`；日志内容由状态层过滤后传入。

use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::{
    DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, HDC,
};

use crate::logs::center::{LevelFilter, LogSource};
use crate::ui::layout::{CARD_RADIUS, Layout};
use crate::ui::pages;
use crate::ui::theme::Theme;
use crate::ui::{FontSet, controls, scale};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogsAction {
    TogglePause,
    OpenRaw,
    OpenDir,
    Clear,
    Search,
    RefreshSources,
    Level(LevelFilter),
}

const BUTTON_DEFS: [(LogsAction, &str, i32); 6] = [
    (LogsAction::TogglePause, "暂停", 76),
    (LogsAction::Search, "搜索", 66),
    (LogsAction::Clear, "清空显示", 84),
    (LogsAction::OpenRaw, "打开原始日志", 104),
    (LogsAction::OpenDir, "打开日志目录", 104),
    (LogsAction::RefreshSources, "刷新来源", 84),
];

const LEVEL_DEFS: [(LevelFilter, &str, i32); 4] = [
    (LevelFilter::All, "全部", 50),
    (LevelFilter::Error, "ERROR", 60),
    (LevelFilter::Warning, "WARN", 52),
    (LevelFilter::Info, "INFO", 52),
];

pub struct LogsButton {
    pub action: LogsAction,
    pub label: String,
    pub rect: RECT,
    pub enabled: bool,
    pub active: bool,
    pub primary: bool,
    pub danger: bool,
}

pub struct LogsView {
    pub buttons: Vec<LogsButton>,
    pub info_rect: RECT,
    pub list_rect: RECT,
    pub list_header_rect: RECT,
    pub list_rows: Vec<(usize, RECT)>,
    pub text_rect: RECT,
    pub text_header_rect: RECT,
    pub line_height: i32,
    pub visible_lines: usize,
}

pub struct LogsPageData<'a> {
    pub sources: &'a [LogSource],
    pub selected: Option<&'a str>,
    pub source_scroll: usize,
    pub paused: bool,
    pub keyword: &'a str,
    pub level: LevelFilter,
    pub path_text: String,
    pub size_text: String,
    pub error: Option<&'a str>,
    pub dropped: bool,
    pub lines: &'a [String],
    pub scroll: usize,
}

pub fn build(layout: &Layout, dpi: u32, data: &LogsPageData<'_>) -> LogsView {
    let body = pages::content_body(layout, dpi);
    let button_height = scale(26, dpi);
    let gap = scale(6, dpi);

    let mut buttons = Vec::with_capacity(BUTTON_DEFS.len() + LEVEL_DEFS.len() + 1);
    let mut x = body.left;
    let mut y = body.top;

    let has_source = data.selected.is_some();
    for (action, label, width) in BUTTON_DEFS {
        let width = scale(width, dpi);
        if x + width > body.right && x > body.left {
            x = body.left;
            y += button_height + gap;
        }
        let label = match action {
            LogsAction::TogglePause => {
                if data.paused {
                    "继续".to_string()
                } else {
                    "暂停".to_string()
                }
            }
            LogsAction::Search if !data.keyword.is_empty() => {
                format!("搜索：{}", truncate_keyword(data.keyword))
            }
            _ => label.to_string(),
        };
        buttons.push(LogsButton {
            action,
            label,
            rect: RECT {
                left: x,
                top: y,
                right: x + width,
                bottom: y + button_height,
            },
            enabled: !matches!(
                action,
                LogsAction::OpenRaw | LogsAction::OpenDir | LogsAction::Clear | LogsAction::Search
            ) || has_source,
            active: false,
            primary: action == LogsAction::TogglePause && !data.paused,
            danger: action == LogsAction::Clear,
        });
        x += width + gap;
    }

    // 信息行：左侧文件信息，右侧级别过滤分段，避免与操作按钮混排。
    let info_top = y + button_height + scale(12, dpi);
    let info_height = scale(24, dpi);
    let level_gap = scale(4, dpi);
    let mut level_x = body.right;
    let mut level_buttons = Vec::with_capacity(LEVEL_DEFS.len());
    for (level, label, width) in LEVEL_DEFS.iter().rev() {
        let width = scale(*width, dpi);
        level_x -= width;
        level_buttons.push(LogsButton {
            action: LogsAction::Level(*level),
            label: (*label).to_string(),
            rect: RECT {
                left: level_x,
                top: info_top,
                right: level_x + width,
                bottom: info_top + info_height,
            },
            enabled: true,
            active: data.level == *level,
            primary: false,
            danger: false,
        });
        level_x -= level_gap;
    }
    level_buttons.reverse();
    buttons.extend(level_buttons);

    let info_rect = RECT {
        left: body.left,
        top: info_top,
        right: level_x - scale(10, dpi),
        bottom: info_top + info_height,
    };

    let content_top = info_rect.bottom + scale(8, dpi);
    let list_width = scale(230, dpi);
    let list_rect = RECT {
        left: body.left,
        top: content_top,
        right: body.left + list_width,
        bottom: body.bottom,
    };
    let text_rect = RECT {
        left: list_rect.right + scale(12, dpi),
        top: content_top,
        right: body.right,
        bottom: body.bottom,
    };

    let padding = scale(12, dpi);
    let header_height = scale(32, dpi);
    let row_height = scale(28, dpi);
    let list_header_rect = RECT {
        left: list_rect.left + padding,
        top: list_rect.top + scale(10, dpi),
        right: list_rect.right - padding,
        bottom: list_rect.top + scale(10, dpi) + scale(20, dpi),
    };

    // 来源列表：从滚动偏移开始，尽量铺满可见区域。
    let rows_top = list_header_rect.bottom + scale(6, dpi);
    let mut list_rows = Vec::new();
    let mut row_top = rows_top;
    for index in data.source_scroll..data.sources.len() {
        if row_top + row_height > list_rect.bottom - padding {
            break;
        }
        list_rows.push((
            index,
            RECT {
                left: list_rect.left + scale(6, dpi),
                top: row_top,
                right: list_rect.right - scale(6, dpi),
                bottom: row_top + row_height,
            },
        ));
        row_top += row_height;
    }

    let text_header_rect = RECT {
        left: text_rect.left + padding,
        top: text_rect.top,
        right: text_rect.right - padding,
        bottom: text_rect.top + header_height,
    };
    let line_height = scale(18, dpi);
    let text_area_height = text_rect.bottom - text_header_rect.bottom - padding;
    let visible_lines = ((text_area_height / line_height).max(1)) as usize;

    LogsView {
        buttons,
        info_rect,
        list_rect,
        list_header_rect,
        list_rows,
        text_rect,
        text_header_rect,
        line_height,
        visible_lines,
    }
}

pub fn hit_action(view: &LogsView, x: i32, y: i32) -> Option<LogsAction> {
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

pub fn hit_row(view: &LogsView, x: i32, y: i32) -> Option<usize> {
    view.list_rows
        .iter()
        .find(|(_, rect)| x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom)
        .map(|(index, _)| *index)
}

pub fn draw(
    hdc: HDC,
    view: &LogsView,
    theme: &Theme,
    fonts: &FontSet,
    dpi: u32,
    data: &LogsPageData<'_>,
    hover: Option<LogsAction>,
) {
    for button in &view.buttons {
        draw_button(hdc, button, theme, fonts, dpi, hover == Some(button.action));
    }

    // 信息行：文件路径、大小与读取状态。
    let mut info = if data.path_text.is_empty() {
        "未选择日志来源".to_string()
    } else {
        format!("{} · {}", data.path_text, data.size_text)
    };
    if data.paused {
        info.push_str(" · 已暂停刷新");
    }
    if data.dropped {
        info.push_str(" · 仅显示最近的行");
    }
    if let Some(error) = data.error {
        info = format!("{error} · {}", data.path_text);
    }
    let info_color = if data.error.is_some() {
        theme.danger
    } else {
        theme.text_muted
    };
    controls::draw_text(
        hdc,
        &info,
        view.info_rect,
        fonts.small(),
        info_color,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
    );

    draw_list(hdc, view, theme, fonts, data);
    draw_text_panel(hdc, view, theme, fonts, data);
}

fn draw_list(hdc: HDC, view: &LogsView, theme: &Theme, fonts: &FontSet, data: &LogsPageData<'_>) {
    let radius = scale(CARD_RADIUS, 96);
    controls::fill_round_rect(hdc, &view.list_rect, radius, theme.card_bg);
    controls::stroke_round_rect(hdc, &view.list_rect, radius, theme.card_border, 1);

    let header = format!("日志来源（{}）", data.sources.len());
    controls::draw_text(
        hdc,
        &header,
        view.list_header_rect,
        fonts.body(),
        theme.text_primary,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
    );

    if data.sources.is_empty() {
        controls::draw_text(
            hdc,
            "没有可查看的日志来源",
            RECT {
                left: view.list_rect.left + scale(12, 96),
                top: view.list_header_rect.bottom,
                right: view.list_rect.right - scale(12, 96),
                bottom: view.list_rect.bottom,
            },
            fonts.small(),
            theme.text_muted,
            DT_LEFT | DT_SINGLELINE | DT_NOPREFIX,
        );
        return;
    }

    for (index, rect) in &view.list_rows {
        let Some(source) = data.sources.get(*index) else {
            continue;
        };
        let selected = data.selected == Some(source.id.as_str());
        if selected {
            let inset = RECT {
                left: rect.left,
                top: rect.top + scale(2, 96),
                right: rect.right,
                bottom: rect.bottom - scale(2, 96),
            };
            controls::fill_round_rect(hdc, &inset, scale(6, 96), theme.nav_item_active);
        }
        let text_rect = RECT {
            left: rect.left + scale(10, 96),
            top: rect.top,
            right: rect.right - scale(10, 96),
            bottom: rect.bottom,
        };
        controls::draw_text(
            hdc,
            &source.label,
            text_rect,
            fonts.small(),
            if selected {
                theme.nav_text_active
            } else {
                theme.text_secondary
            },
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
        );
    }
}

fn draw_text_panel(
    hdc: HDC,
    view: &LogsView,
    theme: &Theme,
    fonts: &FontSet,
    data: &LogsPageData<'_>,
) {
    let radius = scale(CARD_RADIUS, 96);
    controls::fill_round_rect(hdc, &view.text_rect, radius, theme.card_bg);
    controls::stroke_round_rect(hdc, &view.text_rect, radius, theme.card_border, 1);

    let mut header = format!("日志内容 · {} 行", data.lines.len());
    if !data.keyword.is_empty() {
        header.push_str(&format!(" · 关键字「{}」", data.keyword));
    }
    if data.level != LevelFilter::All {
        header.push_str(&format!(" · {}", data.level.label()));
    }
    controls::draw_text(
        hdc,
        &header,
        view.text_header_rect,
        fonts.body(),
        theme.text_primary,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
    );

    if data.lines.is_empty() {
        controls::draw_text(
            hdc,
            "暂无日志内容",
            RECT {
                left: view.text_header_rect.left,
                top: view.text_header_rect.bottom,
                right: view.text_header_rect.right,
                bottom: view.text_rect.bottom,
            },
            fonts.small(),
            theme.text_muted,
            DT_LEFT | DT_SINGLELINE | DT_NOPREFIX,
        );
        return;
    }

    // scroll 表示向上偏移的行数，0 时贴底显示最新行。
    let total = data.lines.len();
    let count = total.min(view.visible_lines);
    let end = total.saturating_sub(data.scroll.min(total.saturating_sub(1)));
    let start = end.saturating_sub(count);
    let padding = scale(12, 96);

    for (row, line) in data.lines[start..end].iter().enumerate() {
        let top = view.text_header_rect.bottom as i32 + row as i32 * view.line_height;
        let rect = RECT {
            left: view.text_rect.left + padding,
            top,
            right: view.text_rect.right - padding,
            bottom: top + view.line_height,
        };
        let color = line_color(line, theme);
        controls::draw_text(
            hdc,
            line,
            rect,
            fonts.small(),
            color,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
        );
    }
}

/// 搜索按钮上的关键字最多显示 8 个字符，避免按钮被拉宽。
fn truncate_keyword(keyword: &str) -> String {
    let mut chars = keyword.chars();
    let head: String = chars.by_ref().take(8).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

fn line_color(line: &str, theme: &Theme) -> windows_sys::Win32::Foundation::COLORREF {
    if LevelFilter::Error.matches(line) {
        theme.danger
    } else if LevelFilter::Warning.matches(line) {
        theme.text_primary
    } else {
        theme.text_secondary
    }
}

fn draw_button(
    hdc: HDC,
    button: &LogsButton,
    theme: &Theme,
    fonts: &FontSet,
    dpi: u32,
    hovered: bool,
) {
    let radius = scale(6, dpi);
    let (fill, border, text_color) = if !button.enabled {
        (theme.disabled_bg, theme.card_border, theme.text_muted)
    } else if button.danger {
        if hovered {
            (theme.danger, theme.danger, theme.accent_text)
        } else {
            (theme.card_bg, theme.danger, theme.danger)
        }
    } else if button.active || (button.primary && hovered) {
        (theme.accent, theme.accent, theme.accent_text)
    } else if button.primary {
        (theme.accent, theme.accent, theme.accent_text)
    } else if hovered {
        (theme.nav_item_hover, theme.accent, theme.text_primary)
    } else {
        (theme.card_bg, theme.card_border, theme.text_primary)
    };

    controls::fill_round_rect(hdc, &button.rect, radius, fill);
    controls::stroke_round_rect(hdc, &button.rect, radius, border, 1);
    controls::draw_text(
        hdc,
        &button.label,
        button.rect,
        fonts.body(),
        text_color,
        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::logs::center::SourceKind;
    use crate::ui::layout;

    fn sources() -> Vec<LogSource> {
        (0..12)
            .map(|index| LogSource {
                id: format!("src-{index}"),
                label: format!("来源 {index}"),
                kind: SourceKind::SiteAccess,
                path: std::path::PathBuf::from("D:/logs/app.log"),
            })
            .collect()
    }

    fn data<'a>(sources: &'a [LogSource], lines: &'a [String]) -> LogsPageData<'a> {
        LogsPageData {
            sources,
            selected: Some("src-0"),
            source_scroll: 0,
            paused: false,
            keyword: "",
            level: LevelFilter::All,
            path_text: "D:/logs/app.log".to_string(),
            size_text: "1.0 KB".to_string(),
            error: None,
            dropped: false,
            lines,
            scroll: 0,
        }
    }

    #[test]
    fn buttons_and_rows_are_hit_testable() {
        let layout = layout::compute(1180, 760, 96);
        let sources = sources();
        let lines: Vec<String> = (0..40).map(|index| format!("line {index}")).collect();
        let view = build(&layout, 96, &data(&sources, &lines));

        let pause = view
            .buttons
            .iter()
            .find(|button| button.action == LogsAction::TogglePause)
            .unwrap();
        assert_eq!(
            hit_action(&view, pause.rect.left + 2, pause.rect.top + 2),
            Some(LogsAction::TogglePause)
        );
        assert_eq!(
            hit_action(&view, view.list_rect.left + 10, view.list_rows[1].1.top + 2),
            None
        );
        assert_eq!(
            hit_row(
                &view,
                view.list_rows[1].1.left + 2,
                view.list_rows[1].1.top + 2
            ),
            Some(1)
        );
        assert!(view.visible_lines > 0);
    }

    #[test]
    fn list_scrolls_with_source_offset() {
        let layout = layout::compute(1180, 760, 96);
        let sources = sources();
        let lines: Vec<String> = Vec::new();
        let mut page = data(&sources, &lines);
        page.source_scroll = 4;
        let view = build(&layout, 96, &page);
        assert_eq!(view.list_rows.first().map(|(index, _)| *index), Some(4));
    }

    #[test]
    fn active_level_button_is_marked() {
        let layout = layout::compute(1180, 760, 96);
        let sources = sources();
        let lines: Vec<String> = Vec::new();
        let mut page = data(&sources, &lines);
        page.level = LevelFilter::Error;
        let view = build(&layout, 96, &page);
        let error = view
            .buttons
            .iter()
            .find(|button| button.action == LogsAction::Level(LevelFilter::Error))
            .unwrap();
        assert!(error.active);
        let all = view
            .buttons
            .iter()
            .find(|button| button.action == LogsAction::Level(LevelFilter::All))
            .unwrap();
        assert!(!all.active);
    }
}
