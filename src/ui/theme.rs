//! 浅色主题配色。COLORREF 采用 0x00BBGGRR 排列。

use windows_sys::Win32::Foundation::COLORREF;

pub const fn rgb(red: u32, green: u32, blue: u32) -> COLORREF {
    red | (green << 8) | (blue << 16)
}

/// 在两个颜色之间线性插值：`ratio` 为 0 时取 `from`，为 1 时取 `to`。
///
/// 用于页面内提示的淡入淡出：GDI 不支持真正的 alpha，按比例混入背景色得到同等的视觉效果。
pub fn mix(from: COLORREF, to: COLORREF, ratio: f32) -> COLORREF {
    let ratio = ratio.clamp(0.0, 1.0);
    let channel = |shift: u32| {
        let a = ((from >> shift) & 0xFF) as f32;
        let b = ((to >> shift) & 0xFF) as f32;
        (a + (b - a) * ratio).round().clamp(0.0, 255.0) as u32
    };
    channel(0) | (channel(8) << 8) | (channel(16) << 16)
}

pub struct Theme {
    pub window_bg: COLORREF,
    pub nav_bg: COLORREF,
    pub nav_border: COLORREF,
    pub nav_item_hover: COLORREF,
    pub nav_item_active: COLORREF,
    pub nav_text: COLORREF,
    pub nav_text_active: COLORREF,
    pub accent: COLORREF,
    pub accent_hover: COLORREF,
    pub accent_text: COLORREF,
    pub content_bg: COLORREF,
    pub card_bg: COLORREF,
    pub card_border: COLORREF,
    pub text_primary: COLORREF,
    pub text_secondary: COLORREF,
    pub text_muted: COLORREF,
    pub status_bg: COLORREF,
    pub status_border: COLORREF,
    pub status_text: COLORREF,
    pub success: COLORREF,
    /// 用于状态圆点闪烁的浅绿色。
    pub success_soft: COLORREF,
    pub danger: COLORREF,
    pub disabled_bg: COLORREF,
    /// 波形图网格线。
    pub chart_grid: COLORREF,
    /// 波形图折线（比强调色更浅）。
    pub chart_line: COLORREF,
    /// 波形图折线下方的填充区域（浅蓝，等效半透明）。
    pub chart_fill: COLORREF,
}

impl Theme {
    pub fn light() -> Self {
        Self {
            window_bg: rgb(245, 246, 248),
            nav_bg: rgb(255, 255, 255),
            nav_border: rgb(229, 231, 235),
            nav_item_hover: rgb(243, 244, 246),
            nav_item_active: rgb(238, 242, 255),
            nav_text: rgb(75, 85, 99),
            nav_text_active: rgb(29, 78, 216),
            accent: rgb(37, 99, 235),
            accent_hover: rgb(29, 78, 216),
            accent_text: rgb(255, 255, 255),
            content_bg: rgb(245, 246, 248),
            card_bg: rgb(255, 255, 255),
            card_border: rgb(229, 231, 235),
            text_primary: rgb(17, 24, 39),
            text_secondary: rgb(107, 114, 128),
            text_muted: rgb(156, 163, 175),
            status_bg: rgb(255, 255, 255),
            status_border: rgb(229, 231, 235),
            status_text: rgb(75, 85, 99),
            success: rgb(22, 163, 74),
            success_soft: rgb(134, 239, 172),
            danger: rgb(220, 38, 38),
            disabled_bg: rgb(249, 250, 251),
            chart_grid: rgb(236, 239, 242),
            chart_line: rgb(96, 165, 202),
            chart_fill: rgb(224, 240, 250),
        }
    }

    /// 第一阶段只提供浅色主题；`dark` 等配置值在界面主题实现前按浅色渲染。
    pub fn for_config(_theme_name: &str) -> Self {
        Self::light()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mix_returns_endpoints_and_midpoint() {
        assert_eq!(mix(rgb(0, 0, 0), rgb(255, 255, 255), 0.0), rgb(0, 0, 0));
        assert_eq!(
            mix(rgb(0, 0, 0), rgb(255, 255, 255), 1.0),
            rgb(255, 255, 255)
        );
        assert_eq!(mix(rgb(0, 0, 0), rgb(200, 100, 50), 0.5), rgb(100, 50, 25));
        // 超出范围的比例被截断，不会产生无效颜色。
        assert_eq!(mix(rgb(10, 10, 10), rgb(20, 20, 20), 2.0), rgb(20, 20, 20));
        assert_eq!(mix(rgb(10, 10, 10), rgb(20, 20, 20), -1.0), rgb(10, 10, 10));
    }
}
