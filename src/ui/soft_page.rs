//! 软件管理页：分类选项卡 + 软件列表（下载 / 卸载 + 行内下载进度）。

use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::{
    DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, HDC,
};

use crate::soft::{SoftSnapshot, item_key};
use crate::ui::layout::{CARD_RADIUS, Layout};
use crate::ui::pages;
use crate::ui::theme::{self, Theme, rgb};
use crate::ui::{FontSet, controls, scale};

/// 列表行右侧按钮的动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoftAction {
    Download,
    Remove,
}

pub struct SoftTab {
    pub index: usize,
    pub rect: RECT,
}

pub struct SoftRow {
    /// 条目在当前分类中的下标。
    pub index: usize,
    pub rect: RECT,
    pub button: RECT,
    /// 已安装时显示的「打开目录」按钮，定位到分类目录。
    pub open: Option<RECT>,
    /// 进度条底槽（仅下载 / 卸载进行中时绘制）。
    pub bar: RECT,
    pub action: SoftAction,
    pub installed: bool,
    pub active: bool,
    pub progress: Option<crate::soft::SoftProgress>,
}

pub struct SoftView {
    pub tabs: Vec<SoftTab>,
    pub card: RECT,
    pub rows: Vec<SoftRow>,
}

impl SoftView {
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
}

pub fn build(layout: &Layout, dpi: u32, data: &SoftSnapshot<'_>) -> SoftView {
    let body = pages::content_body(layout, dpi);
    let padding = scale(16, dpi);
    let tab_height = scale(30, dpi);
    let tab_width = scale(92, dpi);
    let tab_gap = scale(8, dpi);

    let mut tabs = Vec::with_capacity(data.categories.len());
    let mut x = body.left;
    for index in 0..data.categories.len() {
        tabs.push(SoftTab {
            index,
            rect: controls::rect(x, body.top, x + tab_width, body.top + tab_height),
        });
        x += tab_width + tab_gap;
    }

    let card = RECT {
        left: body.left,
        top: body.top + tab_height + scale(14, dpi),
        right: body.right,
        bottom: body.bottom,
    };

    let list_pad = scale(8, dpi);
    let row_height = scale(56, dpi);
    let button_width = scale(88, dpi);
    let open_width = scale(78, dpi);
    let button_gap = scale(8, dpi);
    let button_height = scale(26, dpi);
    let mut rows = Vec::new();
    let mut top = card.top + list_pad;

    if let Some(category) = data.current() {
        for (index, item) in category.items.iter().enumerate() {
            if top + row_height > card.bottom - list_pad {
                break;
            }
            let row = controls::rect(
                card.left + list_pad,
                top,
                card.right - list_pad,
                top + row_height,
            );
            let key = item_key(category, item);
            let installed = data.installed.contains_key(&key);
            let active = data.active.contains(&key);
            // 进度条只用于下载；卸载时保留按钮显示「卸载中…」。
            let progress = if installed {
                None
            } else {
                data.progress.get(&key).copied()
            };
            // 进度条占用行底部，按钮在剩余区域内垂直居中。
            let content_bottom = if progress.is_some() {
                row.bottom - scale(8, dpi)
            } else {
                row.bottom
            };
            let center = (row.top + content_bottom) / 2;
            let button = controls::rect(
                row.right - padding - button_width,
                center - button_height / 2,
                row.right - padding,
                center + button_height / 2,
            );
            // 已安装时在「卸载」左侧增加「打开目录」。
            let open = installed.then(|| {
                controls::rect(
                    button.left - button_gap - open_width,
                    button.top,
                    button.left - button_gap,
                    button.bottom,
                )
            });
            let bar = controls::rect(
                row.left + padding,
                row.bottom - scale(6, dpi),
                row.right - padding,
                row.bottom - scale(3, dpi),
            );
            rows.push(SoftRow {
                index,
                rect: row,
                button,
                open,
                bar,
                action: if installed {
                    SoftAction::Remove
                } else {
                    SoftAction::Download
                },
                installed,
                active,
                progress,
            });
            top += row_height;
        }
    }

    SoftView { tabs, card, rows }
}

pub fn hit_tab(view: &SoftView, x: i32, y: i32) -> Option<usize> {
    view.tabs
        .iter()
        .find(|tab| contains(&tab.rect, x, y))
        .map(|tab| tab.index)
}

/// 命中按钮时返回（条目下标，动作）；进行中的条目不可点击。
pub fn hit_action(view: &SoftView, x: i32, y: i32) -> Option<(usize, SoftAction)> {
    view.rows
        .iter()
        .find(|row| !row.active && contains(&row.button, x, y))
        .map(|row| (row.index, row.action))
}

/// 命中整行，用于悬停高亮。
pub fn hit_row(view: &SoftView, x: i32, y: i32) -> Option<usize> {
    view.rows
        .iter()
        .find(|row| contains(&row.rect, x, y))
        .map(|row| row.index)
}

/// 命中「打开目录」按钮。
pub fn hit_open(view: &SoftView, x: i32, y: i32) -> Option<usize> {
    view.rows
        .iter()
        .find(|row| row.open.map(|area| contains(&area, x, y)).unwrap_or(false))
        .map(|row| row.index)
}

pub fn draw(
    hdc: HDC,
    view: &SoftView,
    theme: &Theme,
    fonts: &FontSet,
    dpi: u32,
    data: &SoftSnapshot<'_>,
    hover_row: Option<usize>,
) {
    draw_tabs(hdc, view, theme, fonts, dpi, data);
    draw_card(hdc, &view.card, theme, dpi);

    if view.is_empty() {
        controls::draw_text(
            hdc,
            "内置软件目录为空或全部条目无效",
            view.card,
            fonts.body(),
            theme.text_muted,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        return;
    }

    let Some(category) = data.current() else {
        return;
    };
    let last_position = view.rows.len().saturating_sub(1);
    for (position, row) in view.rows.iter().enumerate() {
        let Some(item) = category.items.get(row.index) else {
            continue;
        };
        if position != last_position {
            controls::hline(
                hdc,
                row.rect.left + scale(12, dpi),
                row.rect.right - scale(12, dpi),
                row.rect.bottom,
                theme::mix(theme.card_bg, theme.card_border, 0.8),
                scale(1, dpi).max(1),
            );
        }
        if hover_row == Some(row.index) && !row.active {
            let inset = RECT {
                top: row.rect.top + scale(1, dpi),
                bottom: row.rect.bottom - scale(1, dpi),
                ..row.rect
            };
            controls::fill_round_rect(hdc, &inset, scale(8, dpi), theme.nav_item_hover);
        }

        draw_icon(hdc, row, theme, fonts, dpi, &category.cat_dir);

        let text_left = row.rect.left + scale(58, dpi);
        let text_right = row.button.left - scale(12, dpi);
        let name_area = RECT {
            left: text_left,
            top: row.rect.top + scale(10, dpi),
            right: text_right,
            bottom: row.rect.top + scale(32, dpi),
        };
        controls::draw_text(
            hdc,
            &item.name,
            name_area,
            fonts.card_title(),
            theme.text_primary,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
        );
        let desc_area = RECT {
            top: name_area.bottom,
            bottom: name_area.bottom + scale(18, dpi),
            ..name_area
        };
        controls::draw_text(
            hdc,
            &item.desc,
            desc_area,
            fonts.small(),
            theme.text_secondary,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
        );

        if let Some(progress) = row.progress {
            draw_progress(hdc, row, theme, fonts, dpi, progress);
        }
        // 已安装时先画「打开目录」，再画下载 / 卸载按钮。
        if let Some(area) = row.open {
            draw_secondary_button(
                hdc,
                &area,
                "打开目录",
                theme,
                fonts,
                dpi,
                hover_row == Some(row.index),
            );
        }
        // 下载中已有文字进度，隐藏灰色按钮；卸载中仍然显示按钮说明状态。
        if !row.active || row.installed {
            draw_button(hdc, row, theme, fonts, dpi, hover_row == Some(row.index));
        }
    }
}

/// 次要按钮：白底 + 描边，用于「打开目录」这类不改变状态的操作。
fn draw_secondary_button(
    hdc: HDC,
    area: &RECT,
    label: &str,
    theme: &Theme,
    fonts: &FontSet,
    dpi: u32,
    hovered: bool,
) {
    let radius = scale(6, dpi);
    let fill = if hovered {
        theme.nav_item_hover
    } else {
        theme.card_bg
    };
    let border = if hovered {
        theme.accent
    } else {
        theme.card_border
    };
    controls::fill_round_rect(hdc, area, radius, fill);
    controls::stroke_round_rect(hdc, area, radius, border, 1);
    controls::draw_text(
        hdc,
        label,
        *area,
        fonts.body(),
        theme.text_primary,
        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
    );
}

fn draw_tabs(
    hdc: HDC,
    view: &SoftView,
    theme: &Theme,
    fonts: &FontSet,
    dpi: u32,
    data: &SoftSnapshot<'_>,
) {
    let radius = scale(15, dpi);
    for tab in &view.tabs {
        let Some(category) = data.categories.get(tab.index) else {
            continue;
        };
        let active = tab.index == data.category;
        if active {
            controls::fill_round_rect(hdc, &tab.rect, radius, theme.accent);
        } else {
            controls::fill_round_rect(hdc, &tab.rect, radius, theme.card_bg);
            controls::stroke_round_rect(hdc, &tab.rect, radius, theme.card_border, 1);
        }
        controls::draw_text(
            hdc,
            &category.cat_name,
            tab.rect,
            if active {
                fonts.nav_active()
            } else {
                fonts.nav()
            },
            if active {
                theme.accent_text
            } else {
                theme.text_secondary
            },
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
    }
}

fn draw_card(hdc: HDC, area: &RECT, theme: &Theme, dpi: u32) {
    let radius = scale(CARD_RADIUS, dpi);
    controls::fill_round_rect(hdc, area, radius, theme.card_bg);
    controls::stroke_round_rect(hdc, area, radius, theme.card_border, 1);
}

/// 软件图标：圆角方块 + 白色缩写，使用各软件品牌色。
fn draw_icon(hdc: HDC, row: &SoftRow, theme: &Theme, fonts: &FontSet, dpi: u32, cat_dir: &str) {
    let size = scale(36, dpi);
    let top = (row.rect.top + row.rect.bottom - size) / 2;
    let icon = controls::rect(
        row.rect.left + scale(12, dpi),
        top,
        row.rect.left + scale(12, dpi) + size,
        top + size,
    );
    let (color, label) = brand(theme, cat_dir);
    controls::fill_round_rect(hdc, &icon, scale(10, dpi), color);
    controls::draw_text(
        hdc,
        label,
        icon,
        fonts.small(),
        theme.accent_text,
        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
    );
}

fn brand(theme: &Theme, cat_dir: &str) -> (windows_sys::Win32::Foundation::COLORREF, &'static str) {
    match cat_dir {
        "nginx" => (rgb(0, 150, 57), "N"),
        "php" => (rgb(119, 123, 180), "PHP"),
        "mysql" => (rgb(0, 117, 143), "SQL"),
        _ => (theme.accent, "RT"),
    }
}

fn draw_progress(
    hdc: HDC,
    row: &SoftRow,
    theme: &Theme,
    fonts: &FontSet,
    dpi: u32,
    progress: crate::soft::SoftProgress,
) {
    let radius = scale(2, dpi);
    let track = theme::mix(theme.card_bg, theme.success, 0.16);
    controls::fill_round_rect(hdc, &row.bar, radius, track);

    let width = row.bar.right - row.bar.left;
    if progress.total > 0 {
        let filled = ((width as f32) * progress.ratio()).round() as i32;
        if filled > 0 {
            let fill = RECT {
                right: row.bar.left + filled,
                ..row.bar
            };
            controls::fill_round_rect(hdc, &fill, radius, theme.success);
        }
    }

    let label = if progress.total == 0 {
        "下载中…".to_string()
    } else if progress.finished() {
        "正在解压…".to_string()
    } else {
        format!("下载中 {:.0}%", progress.ratio() * 100.0)
    };
    // 按钮在下载时隐藏，进度文字占用按钮所在的右侧区域，避免与描述文字重叠。
    let label_area = RECT {
        left: row.button.left - scale(80, dpi),
        top: row.rect.top,
        right: row.button.right,
        bottom: row.bar.top - scale(2, dpi),
    };
    controls::draw_text(
        hdc,
        &label,
        label_area,
        fonts.small(),
        theme.success,
        DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
    );
}

fn draw_button(hdc: HDC, row: &SoftRow, theme: &Theme, fonts: &FontSet, dpi: u32, hovered: bool) {
    let radius = scale(6, dpi);
    let (label, fill, border, text_color) = if row.active {
        (
            "卸载中…",
            theme.disabled_bg,
            theme.card_border,
            theme.text_muted,
        )
    } else if row.action == SoftAction::Download {
        (
            "下载",
            if hovered {
                theme.accent_hover
            } else {
                theme.accent
            },
            theme.accent,
            theme.accent_text,
        )
    } else {
        (
            "卸载",
            if hovered {
                theme::mix(theme.card_bg, theme.danger, 0.08)
            } else {
                theme.card_bg
            },
            theme.danger,
            theme.danger,
        )
    };
    let label = if row.active && row.installed {
        "卸载中…"
    } else {
        label
    };
    controls::fill_round_rect(hdc, &row.button, radius, fill);
    controls::stroke_round_rect(hdc, &row.button, radius, border, 1);
    controls::draw_text(
        hdc,
        label,
        row.button,
        fonts.body(),
        text_color,
        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
    );
}

fn contains(area: &RECT, x: i32, y: i32) -> bool {
    x >= area.left && x < area.right && y >= area.top && y < area.bottom
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::soft::{SoftCategory, SoftItem, SoftProgress};
    use crate::ui::layout;
    use std::collections::{HashMap, HashSet};
    use std::path::PathBuf;

    fn catalog() -> &'static [SoftCategory] {
        crate::soft::categories()
    }

    fn snapshot<'a>(
        installed: &'a HashMap<String, PathBuf>,
        progress: &'a HashMap<String, SoftProgress>,
        active: &'a HashSet<String>,
    ) -> SoftSnapshot<'a> {
        SoftSnapshot {
            categories: catalog(),
            category: 0,
            installed,
            progress,
            active,
        }
    }

    fn items() -> &'static [SoftItem] {
        &catalog()[0].items
    }

    #[test]
    fn rows_switch_between_download_and_remove() {
        let layout = layout::compute(1180, 760, 96);
        let installed = HashMap::new();
        let progress = HashMap::new();
        let active = HashSet::new();
        let data = snapshot(&installed, &progress, &active);
        let view = build(&layout, 96, &data);
        assert_eq!(view.rows.len(), items().len());
        assert!(
            view.rows
                .iter()
                .all(|row| row.action == SoftAction::Download)
        );
        assert_eq!(view.tabs.len(), catalog().len());

        let key = item_key(&catalog()[0], &items()[0]);
        let mut installed = HashMap::new();
        installed.insert(key, PathBuf::from("D:/RT/nginx/nginx-1.30.9"));
        let data = snapshot(&installed, &progress, &active);
        let view = build(&layout, 96, &data);
        assert_eq!(view.rows[0].action, SoftAction::Remove);
        assert_eq!(view.rows[1].action, SoftAction::Download);
    }

    #[test]
    fn buttons_and_tabs_are_hit_testable() {
        let layout = layout::compute(1180, 760, 96);
        let installed = HashMap::new();
        let progress = HashMap::new();
        let active = HashSet::new();
        let data = snapshot(&installed, &progress, &active);
        let view = build(&layout, 96, &data);

        let button = view.rows[0].button;
        assert_eq!(
            hit_action(&view, button.left + 2, button.top + 2),
            Some((0, SoftAction::Download))
        );
        let tab = &view.tabs[1];
        assert_eq!(hit_tab(&view, tab.rect.left + 2, tab.rect.top + 2), Some(1));

        // 行内其它位置不触发按钮动作。
        assert_eq!(
            hit_action(&view, view.rows[0].rect.left + 4, view.rows[0].rect.top + 4),
            None
        );
    }

    #[test]
    fn active_row_ignores_clicks_and_shows_progress() {
        let layout = layout::compute(1180, 760, 96);
        let key = item_key(&catalog()[0], &items()[0]);
        let installed = HashMap::new();
        let mut progress = HashMap::new();
        progress.insert(
            key.clone(),
            SoftProgress {
                received: 50,
                total: 100,
            },
        );
        let active: HashSet<String> = [key].into_iter().collect();
        let data = snapshot(&installed, &progress, &active);
        let view = build(&layout, 96, &data);

        let row = &view.rows[0];
        assert!(row.active);
        assert!(row.progress.is_some());
        assert_eq!(row.progress.unwrap().ratio(), 0.5);
        let button = row.button;
        assert_eq!(hit_action(&view, button.left + 2, button.top + 2), None);
        // 行高固定，进度条落在行底部。
        assert!(row.bar.bottom <= row.rect.bottom);
        assert!(row.bar.top > row.rect.top);
    }
}
