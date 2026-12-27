//! GDI 绘制基础封装。所有资源在函数内创建并释放，调用方只关心颜色和矩形。
//!
//! 圆角矩形与圆点使用 GDI+ 抗锯齿绘制；GDI+ 不可用时退回 GDI 绘制。

use std::ptr;
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::{COLORREF, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreatePen, CreateSolidBrush, DT_CALCRECT,
    DT_NOPREFIX, DT_SINGLELINE, DeleteDC, DeleteObject, DrawTextW, Ellipse, FillRect,
    GetStockObject, HDC, HFONT, HGDIOBJ, LineTo, MoveToEx, NULL_BRUSH, NULL_PEN, PS_SOLID, Polygon,
    RoundRect, SRCCOPY, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows_sys::Win32::Graphics::GdiPlus::{
    FillModeAlternate, GdipAddPathArc, GdipAddPathRectangle, GdipClosePathFigure,
    GdipCreateFromHDC, GdipCreatePath, GdipCreatePen1, GdipCreateSolidFill, GdipDeleteBrush,
    GdipDeleteGraphics, GdipDeletePath, GdipDeletePen, GdipDrawPath, GdipFillPath,
    GdipSetPixelOffsetMode, GdipSetSmoothingMode, GdiplusStartup, GdiplusStartupInput, GpBrush,
    GpGraphics, GpPath, GpPen, GpSolidFill, PixelOffsetModeHalf, SmoothingModeAntiAlias, UnitPixel,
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

/// GDI+ 在首次绘制圆角时初始化一次；失败后一直走 GDI 回退路径。
fn gdiplus_ready() -> bool {
    static READY: OnceLock<bool> = OnceLock::new();
    *READY.get_or_init(|| unsafe {
        let input = GdiplusStartupInput {
            GdiplusVersion: 1,
            DebugEventCallback: 0,
            SuppressBackgroundThread: 0,
            SuppressExternalCodecs: 0,
        };
        let mut token: usize = 0;
        GdiplusStartup(&mut token, &input, ptr::null_mut()) == 0
    })
}

/// COLORREF（0x00BBGGRR）转 GDI+ 的 ARGB（0xAARRGGBB）。
fn to_argb(color: COLORREF) -> u32 {
    let red = color & 0xFF;
    let green = (color >> 8) & 0xFF;
    let blue = (color >> 16) & 0xFF;
    0xFF00_0000 | (red << 16) | (green << 8) | blue
}

/// 构造圆角矩形路径。`inset` 用于描边：1 像素线内缩 0.5 像素后仍然清晰。
fn round_path(area: &RECT, radius: i32, inset: f32) -> Option<*mut GpPath> {
    if !gdiplus_ready() {
        return None;
    }
    let left = area.left as f32 + inset;
    let top = area.top as f32 + inset;
    let width = (area.right - area.left) as f32 - inset * 2.0;
    let height = (area.bottom - area.top) as f32 - inset * 2.0;
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    let radius = (radius.max(0) as f32).min(width.min(height) / 2.0);

    unsafe {
        let mut path: *mut GpPath = ptr::null_mut();
        if GdipCreatePath(FillModeAlternate, &mut path) != 0 || path.is_null() {
            return None;
        }
        let added = if radius <= 0.0 {
            GdipAddPathRectangle(path, left, top, width, height) == 0
        } else {
            let d = radius * 2.0;
            GdipAddPathArc(path, left, top, d, d, 180.0, 90.0) == 0
                && GdipAddPathArc(path, left + width - d, top, d, d, 270.0, 90.0) == 0
                && GdipAddPathArc(path, left + width - d, top + height - d, d, d, 0.0, 90.0) == 0
                && GdipAddPathArc(path, left, top + height - d, d, d, 90.0, 90.0) == 0
                && GdipClosePathFigure(path) == 0
        };
        if !added {
            GdipDeletePath(path);
            return None;
        }
        Some(path)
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

/// 实心圆角矩形：优先 GDI+ 抗锯齿，边缘过渡平滑。
pub fn fill_round_rect(hdc: HDC, area: &RECT, radius: i32, color: COLORREF) {
    if area.right <= area.left || area.bottom <= area.top {
        return;
    }
    if let Some(path) = round_path(area, radius, 0.0) {
        unsafe {
            let mut graphics: *mut GpGraphics = ptr::null_mut();
            if GdipCreateFromHDC(hdc, &mut graphics) == 0 && !graphics.is_null() {
                GdipSetSmoothingMode(graphics, SmoothingModeAntiAlias);
                GdipSetPixelOffsetMode(graphics, PixelOffsetModeHalf);
                let mut brush: *mut GpSolidFill = ptr::null_mut();
                if GdipCreateSolidFill(to_argb(color), &mut brush) == 0 && !brush.is_null() {
                    GdipFillPath(graphics, brush as *mut GpBrush, path);
                    GdipDeleteBrush(brush as *mut GpBrush);
                }
                GdipDeleteGraphics(graphics);
                GdipDeletePath(path);
                return;
            }
            GdipDeletePath(path);
        }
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

/// 圆角矩形描边：同样使用抗锯齿路径，线宽居中并按半线宽内缩。
pub fn stroke_round_rect(hdc: HDC, area: &RECT, radius: i32, color: COLORREF, width: i32) {
    if area.right <= area.left || area.bottom <= area.top {
        return;
    }
    let width = width.max(1);
    if let Some(path) = round_path(area, radius, width as f32 / 2.0) {
        unsafe {
            let mut graphics: *mut GpGraphics = ptr::null_mut();
            if GdipCreateFromHDC(hdc, &mut graphics) == 0 && !graphics.is_null() {
                GdipSetSmoothingMode(graphics, SmoothingModeAntiAlias);
                GdipSetPixelOffsetMode(graphics, PixelOffsetModeHalf);
                let mut pen: *mut GpPen = ptr::null_mut();
                if GdipCreatePen1(to_argb(color), width as f32, UnitPixel, &mut pen) == 0
                    && !pen.is_null()
                {
                    GdipDrawPath(graphics, pen, path);
                    GdipDeletePen(pen);
                }
                GdipDeleteGraphics(graphics);
                GdipDeletePath(path);
                return;
            }
            GdipDeletePath(path);
        }
    }

    unsafe {
        let pen = CreatePen(PS_SOLID, width, color);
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
