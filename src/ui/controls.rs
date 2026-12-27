//! GDI 绘制基础封装。所有资源在函数内创建并释放，调用方只关心颜色和矩形。

use windows_sys::Win32::Foundation::{COLORREF, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreatePen, CreateSolidBrush, DT_CALCRECT,
    DT_NOPREFIX, DT_SINGLELINE, DeleteDC, DeleteObject, DrawTextW, Ellipse, FillRect,
    GetStockObject, HDC, HFONT, HGDIOBJ, LineTo, MoveToEx, NULL_BRUSH, NULL_PEN, PS_SOLID, Polygon,
    RoundRect, SRCCOPY, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};

use crate::platform::wide;

pub fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
    RECT {
        left,
        top,
        right,
        bottom,
    }
}

pub fn fill_rect(hdc: HDC, area: &RECT, color: COLORREF) {
    if area.right <= area.left || area.bottom <= area.top {
        return;
    }
    unsafe {
        let brush = CreateSolidBrush(color);
        FillRect(hdc, area, brush);
        DeleteObject(brush as HGDIOBJ);
    }
}

pub fn fill_round_rect(hdc: HDC, area: &RECT, radius: i32, color: COLORREF) {
    if area.right <= area.left || area.bottom <= area.top {
        return;
    }
    unsafe {
        let brush = CreateSolidBrush(color);
        let pen = GetStockObject(NULL_PEN);
        let old_brush = SelectObject(hdc, brush as HGDIOBJ);
        let old_pen = SelectObject(hdc, pen);
        RoundRect(
            hdc,
            area.left,
            area.top,
            area.right,
            area.bottom,
            radius * 2,
            radius * 2,
        );
        SelectObject(hdc, old_pen);
        SelectObject(hdc, old_brush);
        DeleteObject(brush as HGDIOBJ);
    }
}

pub fn stroke_round_rect(hdc: HDC, area: &RECT, radius: i32, color: COLORREF, width: i32) {
    if area.right <= area.left || area.bottom <= area.top {
        return;
    }
    unsafe {
        let pen = CreatePen(PS_SOLID, width.max(1), color);
        let brush = GetStockObject(NULL_BRUSH);
        let old_brush = SelectObject(hdc, brush);
        let old_pen = SelectObject(hdc, pen as HGDIOBJ);
        RoundRect(
            hdc,
            area.left,
            area.top,
            area.right,
            area.bottom,
            radius * 2,
            radius * 2,
        );
        SelectObject(hdc, old_pen);
        SelectObject(hdc, old_brush);
        DeleteObject(pen as HGDIOBJ);
    }
}

/// 绘制实心椭圆（状态圆点等）。
pub fn fill_ellipse(hdc: HDC, area: &RECT, color: COLORREF) {
    if area.right <= area.left || area.bottom <= area.top {
        return;
    }
    unsafe {
        let brush = CreateSolidBrush(color);
        let pen = GetStockObject(NULL_PEN);
        let old_brush = SelectObject(hdc, brush as HGDIOBJ);
        let old_pen = SelectObject(hdc, pen);
        Ellipse(hdc, area.left, area.top, area.right, area.bottom);
        SelectObject(hdc, old_pen);
        SelectObject(hdc, old_brush);
        DeleteObject(brush as HGDIOBJ);
    }
}

pub fn hline(hdc: HDC, left: i32, right: i32, y: i32, color: COLORREF, thickness: i32) {
    let line = rect(left, y, right, y + thickness.max(1));
    fill_rect(hdc, &line, color);
}

/// 绘制实心多边形（波形图线下填充区域）。
pub fn fill_polygon(hdc: HDC, points: &[(i32, i32)], color: COLORREF) {
    if points.len() < 3 {
        return;
    }
    let points: Vec<POINT> = points.iter().map(|(x, y)| POINT { x: *x, y: *y }).collect();
    unsafe {
        let brush = CreateSolidBrush(color);
        let pen = GetStockObject(NULL_PEN);
        let old_brush = SelectObject(hdc, brush as HGDIOBJ);
        let old_pen = SelectObject(hdc, pen);
        Polygon(hdc, points.as_ptr(), points.len() as i32);
        SelectObject(hdc, old_pen);
        SelectObject(hdc, old_brush);
        DeleteObject(brush as HGDIOBJ);
    }
}

/// 绘制折线（波形图），少于两个点时什么也不画。
pub fn polyline(hdc: HDC, points: &[(i32, i32)], color: COLORREF, width: i32) {
    if points.len() < 2 {
        return;
    }
    unsafe {
        let pen = CreatePen(PS_SOLID, width.max(1), color);
        let old_pen = SelectObject(hdc, pen as HGDIOBJ);
        MoveToEx(hdc, points[0].0, points[0].1, std::ptr::null_mut());
        for point in &points[1..] {
            LineTo(hdc, point.0, point.1);
        }
        SelectObject(hdc, old_pen);
        DeleteObject(pen as HGDIOBJ);
    }
}

/// 使用透明背景绘制单行或多行文本。
pub fn draw_text(hdc: HDC, text: &str, mut area: RECT, font: HFONT, color: COLORREF, flags: u32) {
    if text.is_empty() || area.right <= area.left || area.bottom <= area.top {
        return;
    }
    let text = wide(text);
    unsafe {
        let old_font = if font.is_null() {
            std::ptr::null_mut()
        } else {
            SelectObject(hdc, font as HGDIOBJ)
        };
        SetBkMode(hdc, TRANSPARENT as i32);
        SetTextColor(hdc, color);
        DrawTextW(hdc, text.as_ptr(), -1, &mut area, flags);
        if !old_font.is_null() {
            SelectObject(hdc, old_font);
        }
    }
}

/// 测量单行文本尺寸，用于按钮、徽标等自适应布局。
pub fn text_size(hdc: HDC, text: &str, font: HFONT) -> (i32, i32) {
    let mut area = rect(0, 0, 0, 0);
    let text = wide(text);
    unsafe {
        let old_font = if font.is_null() {
            std::ptr::null_mut()
        } else {
            SelectObject(hdc, font as HGDIOBJ)
        };
        DrawTextW(
            hdc,
            text.as_ptr(),
            -1,
            &mut area,
            DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX,
        );
        if !old_font.is_null() {
            SelectObject(hdc, old_font);
        }
    }
    (area.right - area.left, area.bottom - area.top)
}

/// 双缓冲绘制：先在内存 DC 完成整帧，再一次性拷贝到窗口 DC，避免闪烁。
pub fn draw_double_buffered(target: HDC, width: i32, height: i32, draw: impl FnOnce(HDC)) {
    if width <= 0 || height <= 0 {
        return;
    }
    unsafe {
        let memory_dc = CreateCompatibleDC(target);
        if memory_dc.is_null() {
            return;
        }
        let bitmap = CreateCompatibleBitmap(target, width, height);
        if bitmap.is_null() {
            DeleteDC(memory_dc);
            return;
        }
        let old_bitmap = SelectObject(memory_dc, bitmap as HGDIOBJ);
        draw(memory_dc);
        BitBlt(target, 0, 0, width, height, memory_dc, 0, 0, SRCCOPY);
        SelectObject(memory_dc, old_bitmap);
        DeleteObject(bitmap as HGDIOBJ);
        DeleteDC(memory_dc);
    }
}
