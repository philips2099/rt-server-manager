//! 窗口布局计算，单位均为像素，已按当前 DPI 缩放。

use windows_sys::Win32::Foundation::RECT;

use crate::ui::navigation::{NAV_ITEM_COUNT, NavPage};
use crate::ui::scale;

/// 左侧导航栏基准宽度（96 DPI）。
pub const NAV_WIDTH: i32 = 220;
/// 底部状态栏基准高度。
pub const STATUS_HEIGHT: i32 = 30;
/// 导航栏顶部品牌区基准高度。
pub const BRAND_HEIGHT: i32 = 76;
/// 导航项基准高度。
pub const NAV_ITEM_HEIGHT: i32 = 40;
/// 导航项之间的基准间距。
pub const NAV_ITEM_GAP: i32 = 4;
/// 导航栏左右基准内边距。
pub const NAV_PADDING_X: i32 = 12;
/// 内容区基准内边距。
pub const CONTENT_PADDING: i32 = 24;
/// 卡片基准圆角。
pub const CARD_RADIUS: i32 = 10;

pub struct Layout {
    pub nav: RECT,
    pub content: RECT,
    pub status: RECT,
    pub nav_items: [RECT; NAV_ITEM_COUNT],
}

impl Layout {
    /// 命中测试：返回鼠标所在导航项。
    pub fn nav_page_at(&self, x: i32, y: i32) -> Option<NavPage> {
        NavPage::ALL
            .iter()
            .enumerate()
            .find(|(index, _)| point_in(&self.nav_items[*index], x, y))
            .map(|(_, page)| *page)
    }
}

pub fn compute(width: i32, height: i32, dpi: u32) -> Layout {
    let width = width.max(1);
    let height = height.max(1);

    let nav_width = scale(NAV_WIDTH, dpi);
    let status_height = scale(STATUS_HEIGHT, dpi);

    let nav = RECT {
        left: 0,
        top: 0,
        right: nav_width,
        bottom: height - status_height,
    };
    let content = RECT {
        left: nav_width,
        top: 0,
        right: width,
        bottom: height - status_height,
    };
    let status = RECT {
        left: 0,
        top: height - status_height,
        right: width,
        bottom: height,
    };

    let padding = scale(NAV_PADDING_X, dpi);
    let item_height = scale(NAV_ITEM_HEIGHT, dpi);
    let gap = scale(NAV_ITEM_GAP, dpi);
    let mut nav_items = [RECT::default(); NAV_ITEM_COUNT];
    let first_top = scale(BRAND_HEIGHT, dpi);
    for (index, item) in nav_items.iter_mut().enumerate() {
        let top = first_top + index as i32 * (item_height + gap);
        *item = RECT {
            left: padding,
            top,
            right: nav_width - padding,
            bottom: top + item_height,
        };
    }

    Layout {
        nav,
        content,
        status,
        nav_items,
    }
}

fn point_in(area: &RECT, x: i32, y: i32) -> bool {
    x >= area.left && x < area.right && y >= area.top && y < area.bottom
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_at_96_dpi() {
        let layout = compute(1200, 800, 96);
        assert_eq!(layout.nav.right, NAV_WIDTH);
        assert_eq!(layout.status.top, 800 - STATUS_HEIGHT);
        assert_eq!(layout.content.left, NAV_WIDTH);
        assert_eq!(layout.content.right, 1200);
        assert_eq!(layout.nav_items[0].top, BRAND_HEIGHT);
        assert_eq!(layout.nav_items[0].bottom, BRAND_HEIGHT + NAV_ITEM_HEIGHT);
    }

    #[test]
    fn layout_scales_with_dpi() {
        let layout = compute(2400, 1600, 192);
        assert_eq!(layout.nav.right, NAV_WIDTH * 2);
        assert_eq!(layout.status.bottom, 1600);
        assert_eq!(layout.nav_items[0].top, BRAND_HEIGHT * 2);
    }

    #[test]
    fn hit_test_maps_items() {
        let layout = compute(1200, 800, 96);
        let first = layout.nav_items[0];
        assert_eq!(
            layout.nav_page_at(first.left + 1, first.top + 1),
            Some(NavPage::ALL[0])
        );
        assert_eq!(layout.nav_page_at(5, 5), None);
        assert_eq!(layout.nav_page_at(1199, 799), None);
    }
}
