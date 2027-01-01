//! Win11 Fluent 风格双缓冲抗锯齿矢量渲染封装（GDI+ 矢量图形与 PNG 品牌徽标 + ClearType 锐利中文字体）。

use std::ptr;

use windows::Win32::Foundation::{COLORREF, RECT};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, DT_CALCRECT, DT_NOPREFIX,
    DT_SINGLELINE, DeleteDC, DeleteObject, DrawTextW, DRAW_TEXT_FORMAT, FONT_CHARSET,
    FONT_CLIP_PRECISION, FONT_OUTPUT_PRECISION, FONT_QUALITY, HBITMAP, HDC, HFONT, HGDIOBJ,
    SRCCOPY, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::Graphics::GdiPlus::{
    CombineModeReplace, FillModeAlternate, GdipAddPathArc, GdipClosePathFigure,
    GdipCreateBitmapFromStream, GdipCreateFromHDC, GdipCreateLineBrush, GdipCreatePath,
    GdipCreatePen1, GdipCreateSolidFill, GdipDeleteBrush, GdipDeleteGraphics, GdipDeletePath,
    GdipDeletePen, GdipDisposeImage, GdipDrawEllipse, GdipDrawImageRect, GdipDrawLine,
    GdipDrawLines, GdipDrawPath, GdipFillEllipse, GdipFillPath, GdipFillRectangle, GdipResetClip,
    GdipSetClipPath, GdipSetInterpolationMode, GdipSetPenEndCap, GdipSetPenLineJoin,
    GdipSetPenStartCap, GdipSetSmoothingMode, GdiplusShutdown, GdiplusStartup,
    GdiplusStartupInput, GpBitmap, GpBrush, GpGraphics, GpImage, GpLineGradient, GpPath, GpPen,
    GpSolidFill, InterpolationModeHighQualityBicubic, LineCapRound, LineJoinRound, PointF,
    SmoothingModeHighQuality, Status, UnitPixel, WrapModeTileFlipXY,
};
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows::core::{BOOL, w};

/// 将 `(a, r, g, b)` 编码为 GDI+ 标准 ARGB 32 位颜色值。
#[inline]
pub const fn argb(a: u8, r: u8, g: u8, b: u8) -> u32 {
    ((a as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
}

/// 将 24 位 RGB 十六进制颜色（如 `0x1D6F42`）转为不透明 GDI+ ARGB 值。
#[inline]
pub const fn rgb_argb(hex: u32) -> u32 {
    0xFF00_0000 | (hex & 0x00FF_FFFF)
}

/// 将 24 位 RGB 十六进制颜色（如 `0x1D6F42`）转为 Win32 GDI `COLORREF`（`0x00BBGGRR`）。
#[inline]
pub const fn rgb_cref(hex: u32) -> COLORREF {
    let r = (hex >> 16) & 0xFF;
    let g = (hex >> 8) & 0xFF;
    let b = hex & 0xFF;
    COLORREF((b << 16) | (g << 8) | r)
}

/// GDI+ 生命周期守卫：启动时初始化，退出作用域时自动释放。
pub struct GdiplusGuard {
    token: usize,
}

impl GdiplusGuard {
    /// 初始化 Windows GDI+ 图形子系统。
    pub fn startup() -> Option<Self> {
        let mut token = 0usize;
        let input = GdiplusStartupInput {
            GdiplusVersion: 1,
            DebugEventCallback: 0,
            SuppressBackgroundThread: BOOL(0),
            SuppressExternalCodecs: BOOL(0),
        };
        let status = unsafe { GdiplusStartup(&mut token, &input, ptr::null_mut()) };
        if status == Status(0) {
            Some(Self { token })
        } else {
            None
        }
    }
}

impl Drop for GdiplusGuard {
    fn drop(&mut self) {
        if self.token != 0 {
            unsafe { GdiplusShutdown(self.token) };
        }
    }
}

/// 内存解码的品牌 PNG 位图句柄（自动释放）。
pub struct LogoBitmap {
    ptr: *mut GpBitmap,
}

impl LogoBitmap {
    /// 从编译期嵌入的 PNG 字节切片直接解码为 GDI+ 位图（无需任何临时文件）。
    pub fn from_png_bytes(bytes: &[u8]) -> Option<Self> {
        unsafe {
            let stream = SHCreateMemStream(Some(bytes))?;
            let mut bmp: *mut GpBitmap = ptr::null_mut();
            let status = GdipCreateBitmapFromStream(&stream, &mut bmp);
            if status == Status(0) && !bmp.is_null() {
                Some(Self { ptr: bmp })
            } else {
                None
            }
        }
    }
}

impl Drop for LogoBitmap {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe {
                let _ = GdipDisposeImage(self.ptr as *mut GpImage);
            }
        }
    }
}

/// 屏幕外双缓冲绘图上下文，确保悬停、点击与进度条动画 100% 零闪烁。
pub struct BackBuffer {
    hdc: HDC,
    bitmap: HBITMAP,
    old_bitmap: HGDIOBJ,
    width: i32,
    height: i32,
}

impl BackBuffer {
    /// 创建与目标窗口 `HDC` 兼容的离屏后备缓冲。
    pub fn new(target_hdc: HDC, width: i32, height: i32) -> Self {
        unsafe {
            let hdc = CreateCompatibleDC(Some(target_hdc));
            let bitmap = CreateCompatibleBitmap(target_hdc, width.max(1), height.max(1));
            let old_bitmap = SelectObject(hdc, bitmap.into());
            Self {
                hdc,
                bitmap,
                old_bitmap,
                width,
                height,
            }
        }
    }

    /// 返回离屏 `HDC`，供 ClearType 文本绘制与 GDI+ 绑定。
    #[inline]
    pub fn hdc(&self) -> HDC {
        self.hdc
    }

    /// 将整帧离屏缓冲一次性高速拷贝到窗口表面。
    pub fn present(&self, target_hdc: HDC) {
        unsafe {
            let _ = BitBlt(
                target_hdc,
                0,
                0,
                self.width,
                self.height,
                Some(self.hdc),
                0,
                0,
                SRCCOPY,
            );
        }
    }
}

impl Drop for BackBuffer {
    fn drop(&mut self) {
        unsafe {
            let _ = SelectObject(self.hdc, self.old_bitmap);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.hdc);
        }
    }
}

/// 高质量抗锯齿 GDI+ 矢量画布封装。
pub struct VectorCanvas {
    gp: *mut GpGraphics,
}

impl VectorCanvas {
    /// 绑定离屏 `HDC` 并开启最高质量抗锯齿与双三次插值。
    pub fn from_hdc(hdc: HDC) -> Option<Self> {
        unsafe {
            let mut gp: *mut GpGraphics = ptr::null_mut();
            if GdipCreateFromHDC(hdc, &mut gp) != Status(0) || gp.is_null() {
                return None;
            }
            let _ = GdipSetSmoothingMode(gp, SmoothingModeHighQuality);
            let _ = GdipSetInterpolationMode(gp, InterpolationModeHighQualityBicubic);
            Some(Self { gp })
        }
    }

    /// 绘制纯色矩形。
    pub fn fill_rect(&self, x: f32, y: f32, w: f32, h: f32, color: u32) {
        unsafe {
            let mut brush: *mut GpSolidFill = ptr::null_mut();
            if GdipCreateSolidFill(color, &mut brush) == Status(0) && !brush.is_null() {
                let _ = GdipFillRectangle(self.gp, brush as *mut GpBrush, x, y, w, h);
                let _ = GdipDeleteBrush(brush as *mut GpBrush);
            }
        }
    }

    /// 绘制双色线性渐变矩形。
    pub fn fill_rect_gradient(
        &self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        p1: (f32, f32),
        p2: (f32, f32),
        c1: u32,
        c2: u32,
    ) {
        unsafe {
            let pt1 = PointF { X: p1.0, Y: p1.1 };
            let pt2 = PointF { X: p2.0, Y: p2.1 };
            let mut brush: *mut GpLineGradient = ptr::null_mut();
            if GdipCreateLineBrush(&pt1, &pt2, c1, c2, WrapModeTileFlipXY, &mut brush) == Status(0)
                && !brush.is_null()
            {
                let _ = GdipFillRectangle(self.gp, brush as *mut GpBrush, x, y, w, h);
                let _ = GdipDeleteBrush(brush as *mut GpBrush);
            }
        }
    }

    /// 绘制抗锯齿圆角填充矩形。
    pub fn fill_round_rect(&self, x: f32, y: f32, w: f32, h: f32, radius: f32, color: u32) {
        if w <= 0.5 || h <= 0.5 {
            return;
        }
        unsafe {
            let Some(path) = create_round_rect_path(x, y, w, h, radius) else {
                return;
            };
            let mut brush: *mut GpSolidFill = ptr::null_mut();
            if GdipCreateSolidFill(color, &mut brush) == Status(0) && !brush.is_null() {
                let _ = GdipFillPath(self.gp, brush as *mut GpBrush, path);
                let _ = GdipDeleteBrush(brush as *mut GpBrush);
            }
            let _ = GdipDeletePath(path);
        }
    }

    /// 绘制抗锯齿圆角渐变矩形。
    pub fn fill_round_rect_gradient(
        &self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        radius: f32,
        p1: (f32, f32),
        p2: (f32, f32),
        c1: u32,
        c2: u32,
    ) {
        if w <= 0.5 || h <= 0.5 {
            return;
        }
        unsafe {
            let Some(path) = create_round_rect_path(x, y, w, h, radius) else {
                return;
            };
            let pt1 = PointF { X: p1.0, Y: p1.1 };
            let pt2 = PointF { X: p2.0, Y: p2.1 };
            let mut brush: *mut GpLineGradient = ptr::null_mut();
            if GdipCreateLineBrush(&pt1, &pt2, c1, c2, WrapModeTileFlipXY, &mut brush) == Status(0)
                && !brush.is_null()
            {
                let _ = GdipFillPath(self.gp, brush as *mut GpBrush, path);
                let _ = GdipDeleteBrush(brush as *mut GpBrush);
            }
            let _ = GdipDeletePath(path);
        }
    }

    /// 绘制抗锯齿圆角描边矩形。
    pub fn stroke_round_rect(
        &self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        radius: f32,
        color: u32,
        stroke_width: f32,
    ) {
        if w <= 0.5 || h <= 0.5 {
            return;
        }
        unsafe {
            let Some(path) = create_round_rect_path(x, y, w, h, radius) else {
                return;
            };
            let mut pen: *mut GpPen = ptr::null_mut();
            if GdipCreatePen1(color, stroke_width, UnitPixel, &mut pen) == Status(0)
                && !pen.is_null()
            {
                let _ = GdipDrawPath(self.gp, pen, path);
                let _ = GdipDeletePen(pen);
            }
            let _ = GdipDeletePath(path);
        }
    }

    /// 绘制实心抗锯齿椭圆/正圆。
    pub fn fill_ellipse(&self, x: f32, y: f32, w: f32, h: f32, color: u32) {
        unsafe {
            let mut brush: *mut GpSolidFill = ptr::null_mut();
            if GdipCreateSolidFill(color, &mut brush) == Status(0) && !brush.is_null() {
                let _ = GdipFillEllipse(self.gp, brush as *mut GpBrush, x, y, w, h);
                let _ = GdipDeleteBrush(brush as *mut GpBrush);
            }
        }
    }

    /// 绘制描边抗锯齿椭圆/正圆。
    #[allow(dead_code)]
    pub fn stroke_ellipse(&self, x: f32, y: f32, w: f32, h: f32, color: u32, stroke_width: f32) {
        unsafe {
            let mut pen: *mut GpPen = ptr::null_mut();
            if GdipCreatePen1(color, stroke_width, UnitPixel, &mut pen) == Status(0)
                && !pen.is_null()
            {
                let _ = GdipDrawEllipse(self.gp, pen, x, y, w, h);
                let _ = GdipDeletePen(pen);
            }
        }
    }

    /// 绘制圆头抗锯齿线段。
    pub fn draw_line_round(&self, x1: f32, y1: f32, x2: f32, y2: f32, color: u32, width: f32) {
        unsafe {
            let mut pen: *mut GpPen = ptr::null_mut();
            if GdipCreatePen1(color, width, UnitPixel, &mut pen) == Status(0) && !pen.is_null() {
                let _ = GdipSetPenStartCap(pen, LineCapRound);
                let _ = GdipSetPenEndCap(pen, LineCapRound);
                let _ = GdipDrawLine(self.gp, pen, x1, y1, x2, y2);
                let _ = GdipDeletePen(pen);
            }
        }
    }

    /// 绘制圆头圆角抗锯齿折线（用于复选框对勾、完成大对勾等精致图标）。
    pub fn draw_polyline_round(&self, pts: &[(f32, f32)], color: u32, width: f32) {
        if pts.len() < 2 {
            return;
        }
        let gpts: Vec<PointF> = pts.iter().map(|&(x, y)| PointF { X: x, Y: y }).collect();
        unsafe {
            let mut pen: *mut GpPen = ptr::null_mut();
            if GdipCreatePen1(color, width, UnitPixel, &mut pen) == Status(0) && !pen.is_null() {
                let _ = GdipSetPenStartCap(pen, LineCapRound);
                let _ = GdipSetPenEndCap(pen, LineCapRound);
                let _ = GdipSetPenLineJoin(pen, LineJoinRound);
                let _ = GdipDrawLines(self.gp, pen, gpts.as_ptr(), gpts.len() as i32);
                let _ = GdipDeletePen(pen);
            }
        }
    }

    /// 绘制高质量双三次插值品牌 Logo PNG。
    pub fn draw_logo(&self, logo: &LogoBitmap, x: f32, y: f32, w: f32, h: f32) {
        if logo.ptr.is_null() {
            return;
        }
        unsafe {
            let _ = GdipDrawImageRect(self.gp, logo.ptr as *mut GpImage, x, y, w, h);
        }
    }

    /// 绘制 Win11 Fluent 风格圆角胶囊进度条（含渐变填充与流光扫光动效）。
    pub fn draw_fluent_progress(
        &self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        progress_01: f32,
        shimmer_phase: f32,
        c_start: u32,
        c_end: u32,
    ) {
        let r = h * 0.5;
        // 轨道底色
        self.fill_round_rect(x, y, w, h, r, rgb_argb(0xE2E8F0));

        let pct = progress_01.clamp(0.0, 1.0);
        let fill_w = (w * pct).max(if pct > 0.001 { h } else { 0.0 }).min(w);
        if fill_w <= 0.5 {
            return;
        }

        // 渐变填充条
        self.fill_round_rect_gradient(x, y, fill_w, h, r, (x, y), (x + w, y), c_start, c_end);

        // 裁剪在进度填充胶囊内部绘制柔和白色扫光动画
        if pct < 0.999 {
            unsafe {
                if let Some(clip_path) = create_round_rect_path(x, y, fill_w, h, r) {
                    let _ = GdipSetClipPath(self.gp, clip_path, CombineModeReplace);
                    let sheen_w = (w * 0.24).max(48.0);
                    let sheen_x = x - sheen_w + (fill_w + sheen_w * 2.0) * shimmer_phase.fract();
                    self.fill_rect_gradient(
                        sheen_x,
                        y,
                        sheen_w * 0.5,
                        h,
                        (sheen_x, y),
                        (sheen_x + sheen_w * 0.5, y),
                        argb(0, 255, 255, 255),
                        argb(75, 255, 255, 255),
                    );
                    self.fill_rect_gradient(
                        sheen_x + sheen_w * 0.5,
                        y,
                        sheen_w * 0.5,
                        h,
                        (sheen_x + sheen_w * 0.5, y),
                        (sheen_x + sheen_w, y),
                        argb(75, 255, 255, 255),
                        argb(0, 255, 255, 255),
                    );
                    let _ = GdipResetClip(self.gp);
                    let _ = GdipDeletePath(clip_path);
                }
            }
        }
    }
}

impl Drop for VectorCanvas {
    fn drop(&mut self) {
        if !self.gp.is_null() {
            unsafe {
                let _ = GdipDeleteGraphics(self.gp);
            }
        }
    }
}

/// 构造精确闭合的圆角矩形 `GpPath`（调用方负责 `GdipDeletePath`）。
unsafe fn create_round_rect_path(x: f32, y: f32, w: f32, h: f32, radius: f32) -> Option<*mut GpPath> {
    let r = radius.min(w * 0.5).min(h * 0.5).max(0.0);
    let d = r * 2.0;
    let mut path: *mut GpPath = ptr::null_mut();
    if unsafe { GdipCreatePath(FillModeAlternate, &mut path) } != Status(0) || path.is_null() {
        return None;
    }
    unsafe {
        if d <= 0.1 {
            let _ = GdipAddPathArc(path, x, y, 0.1, 0.1, 180.0, 90.0);
            let _ = GdipAddPathArc(path, x + w - 0.1, y, 0.1, 0.1, 270.0, 90.0);
            let _ = GdipAddPathArc(path, x + w - 0.1, y + h - 0.1, 0.1, 0.1, 0.0, 90.0);
            let _ = GdipAddPathArc(path, x, y + h - 0.1, 0.1, 0.1, 90.0, 90.0);
        } else {
            let _ = GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
            let _ = GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
            let _ = GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
            let _ = GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
        }
        let _ = GdipClosePathFigure(path);
    }
    Some(path)
}

/// 创建 ClearType 锐利 `Microsoft YaHei UI` 中文 GDI 字体。
pub unsafe fn make_ui_font(pixel_height: i32, weight: i32) -> HFONT {
    unsafe {
        CreateFontW(
            -pixel_height.abs(),
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            FONT_CHARSET(134), // GB2312_CHARSET 中文标准字形
            FONT_OUTPUT_PRECISION(0),
            FONT_CLIP_PRECISION(0),
            FONT_QUALITY(5), // CLEARTYPE_QUALITY
            0,
            w!("Microsoft YaHei UI"),
        )
    }
}

/// 精确测算单行 ClearType 文本在指定字体下的物理像素宽度（用于动态排布版本胶囊，避免不同 DPI 重叠）。
pub unsafe fn measure_text_width(hdc: HDC, text: &str, font: HFONT) -> i32 {
    unsafe {
        let old_font = SelectObject(hdc, font.into());
        let mut r = RECT::default();
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        let _ = DrawTextW(
            hdc,
            &mut wide,
            &mut r,
            DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX,
        );
        let _ = SelectObject(hdc, old_font);
        (r.right - r.left).max(0)
    }
}

/// 在离屏 `HDC` 上绘制 ClearType 锐利中文文本（不含末尾 NUL 以确保 `DT_CENTER` 绝对水平居中）。
pub unsafe fn draw_text(
    hdc: HDC,
    text: &str,
    rect: RECT,
    font: HFONT,
    color_hex: u32,
    flags: DRAW_TEXT_FORMAT,
) {
    unsafe {
        let old_font = SelectObject(hdc, font.into());
        SetBkMode(hdc, TRANSPARENT);
        SetTextColor(hdc, rgb_cref(color_hex));
        let mut r = rect;
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        let _ = DrawTextW(hdc, &mut wide, &mut r, flags);
        let _ = SelectObject(hdc, old_font);
    }
}

