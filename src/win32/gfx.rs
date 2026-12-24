//! GDI+ 封装：抗锯齿 2D 绘制、路径、字体（等价 QPainter 的能力子集）。
//!
//! 全部使用 GDI+ 扁平 API，零依赖、无需 COM。

use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr;
use std::sync::{Mutex, OnceLock};

use windows::core::{w, PWSTR};
use windows::Win32::Graphics::Gdi::HDC;
use windows::Win32::Graphics::GdiPlus::{
    CombineModeIntersect, CombineModeReplace, CompositingModeSourceCopy, CompositingModeSourceOver,
    CompositingQualityHighQuality, DashCapRound, DashStyleCustom, FillModeWinding, GdipAddPathArc,
    GdipAddPathEllipse, GdipAddPathLine, GdipAddPathLine2, GdipAddPathPolygon,
    GdipAddPathRectangle, GdipAddPathRectangleI, GdipCloneFontFamily, GdipClonePath,
    GdipClosePathFigure, GdipCreateFont, GdipCreateFontFamilyFromName, GdipCreateFromHDC,
    GdipCreateMatrix2, GdipCreatePath, GdipCreatePen1, GdipCreateSolidFill, GdipCreateStringFormat,
    GdipDeleteBrush, GdipDeleteGraphics, GdipDeleteMatrix, GdipDeletePath, GdipDeletePen,
    GdipDeletePrivateFontCollection, GdipDrawEllipse, GdipDrawImageI, GdipDrawImageRectRectI,
    GdipDrawLine, GdipDrawPath, GdipDrawRectangle, GdipDrawRectangleI, GdipDrawString,
    GdipFillEllipse, GdipFillPath, GdipFillRectangle, GdipFillRectangleI,
    GdipGetFontCollectionFamilyCount, GdipGetFontCollectionFamilyList,
    GdipGetImageGraphicsContext, GdipGetPathLastPoint, GdipGetPathWorldBounds, GdipGraphicsClear,
    GdipMeasureString, GdipNewPrivateFontCollection, GdipPrivateAddMemoryFont, GdipResetClip,
    GdipResetWorldTransform, GdipRestoreGraphics, GdipRotateMatrix, GdipSaveGraphics, GdipScaleWorldTransform, GdipSetClipPath, GdipSetClipRectI, GdipSetCompositingMode,
    GdipSetCompositingQuality, GdipSetInterpolationMode, GdipSetPenDashArray, GdipSetPenDashStyle,
    GdipSetPenLineCap197819, GdipSetPenLineJoin, GdipSetPixelOffsetMode, GdipSetSmoothingMode,
    GdipSetStringFormatAlign, GdipSetStringFormatFlags, GdipSetStringFormatLineAlign,
    GdipSetTextRenderingHint, GdipStartPathFigure, GdipTransformPath, GdipWidenPath,
    GdiplusStartup, GdiplusStartupInput, GpBrush, GpFont, GpFontCollection, GpFontFamily,
    GpGraphics, GpImage, GpPath, GpPen, GpSolidFill, GpStringFormat,
    InterpolationModeHighQualityBilinear, LineCapRound, LineJoinRound, MatrixOrderAppend, MatrixOrderPrepend,
    PixelOffsetModeHalf, RectF as GpRectF, SmoothingModeAntiAlias, StringAlignmentCenter,
    StringFormatFlagsNoClip, StringFormatFlagsNoWrap, TextRenderingHintAntiAlias,
    TextRenderingHintClearTypeGridFit,
    UnitPixel,
};

use crate::geom::{Rect, RectF};

#[inline]
fn gp_rectf(r: &RectF) -> GpRectF {
    GpRectF {
        X: r.x,
        Y: r.y,
        Width: r.w,
        Height: r.h,
    }
}

pub type GpRect = windows::Win32::Graphics::GdiPlus::Rect;
pub type GpPointF = windows::Win32::Graphics::GdiPlus::PointF;
pub type GpMatrix = windows::Win32::Graphics::GdiPlus::Matrix;

// ---------------------------------------------------------------- 初始化

static mut ICON_FAMILY: *mut GpFontFamily = ptr::null_mut();
static mut TEXT_FAMILY: *mut GpFontFamily = ptr::null_mut();

pub fn startup() {
    unsafe {
        let input = GdiplusStartupInput {
            GdiplusVersion: 1,
            DebugEventCallback: 0,
            SuppressBackgroundThread: false.into(),
            SuppressExternalCodecs: false.into(),
        };
        let mut token = 0usize;
        if GdiplusStartup(&mut token, &input, ptr::null_mut()).0 != 0 {
            return;
        }

        let mut fam: *mut GpFontFamily = ptr::null_mut();
        if GdipCreateFontFamilyFromName(w!("Microsoft YaHei"), ptr::null_mut(), &mut fam).0 == 0 {
            TEXT_FAMILY = fam;
        }

        // 图标字体延迟到首次使用（只截屏不标注时不需要）
    }
}

unsafe fn load_icon_font() -> Option<*mut GpFontFamily> {
    const TTF: &[u8] = include_bytes!("../../assets/iconfont.ttf");
    let mut col: *mut GpFontCollection = ptr::null_mut();
    if GdipNewPrivateFontCollection(&mut col).0 != 0 {
        return None;
    }
    if GdipPrivateAddMemoryFont(col, TTF.as_ptr() as *const c_void, TTF.len() as i32).0 != 0 {
        let mut c = col;
        let _ = GdipDeletePrivateFontCollection(&mut c);
        return None;
    }
    let mut count = 0i32;
    if GdipGetFontCollectionFamilyCount(col, &mut count).0 != 0 || count <= 0 {
        return None;
    }
    let mut fams: Vec<*mut GpFontFamily> = vec![ptr::null_mut(); count as usize];
    let mut found = 0i32;
    if GdipGetFontCollectionFamilyList(col, &mut fams, &mut found).0 != 0 || found <= 0 {
        return None;
    }
    let mut out: *mut GpFontFamily = ptr::null_mut();
    if GdipCloneFontFamily(fams[0], &mut out).0 != 0 {
        return None;
    }
    Some(out)
}

// ---------------------------------------------------------------- 颜色

pub const fn argb(a: u8, r: u8, g: u8, b: u8) -> u32 {
    ((a as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
}

pub const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    argb(255, r, g, b)
}

pub fn color_from_hex(s: &str) -> u32 {
    let s = s.trim_start_matches('#');
    let v = u32::from_str_radix(s, 16).unwrap_or(0);
    argb(
        255,
        ((v >> 16) & 0xFF) as u8,
        ((v >> 8) & 0xFF) as u8,
        (v & 0xFF) as u8,
    )
}

pub fn hex_of(c: u32) -> String {
    format!(
        "#{:02X}{:02X}{:02X}",
        (c >> 16) & 0xFF,
        (c >> 8) & 0xFF,
        c & 0xFF
    )
}

pub fn rgb_of(c: u32) -> (u8, u8, u8) {
    (
        ((c >> 16) & 0xFF) as u8,
        ((c >> 8) & 0xFF) as u8,
        (c & 0xFF) as u8,
    )
}

/// QColor::toCmyk 的等价实现（0-255 整数输出）
pub fn cmyk_of(c: u32) -> (i32, i32, i32, i32) {
    let (r, g, b) = rgb_of(c);
    let rf = r as f32 / 255.0;
    let gf = g as f32 / 255.0;
    let bf = b as f32 / 255.0;
    let k = 1.0 - rf.max(gf).max(bf);
    if k >= 1.0 {
        return (0, 0, 0, 255);
    }
    let f = |v: f32| -> i32 { (((1.0 - v - k) / (1.0 - k)) * 255.0).round() as i32 };
    (f(rf), f(gf), f(bf), (k * 255.0).round() as i32)
}

// ---------------------------------------------------------------- Graphics

pub struct Graphics {
    pub g: *mut GpGraphics,
    pub owns: bool,
}

impl Graphics {
    pub fn from_hdc(hdc: HDC) -> Graphics {
        unsafe {
            let mut g: *mut GpGraphics = ptr::null_mut();
            let _ = GdipCreateFromHDC(hdc, &mut g);
            let gs = Graphics { g, owns: true };
            gs.set_quality();
            gs
        }
    }

    pub fn from_bitmap(bmp: &crate::win32::gdi::Bitmap) -> Graphics {
        unsafe {
            let mut g: *mut GpGraphics = ptr::null_mut();
            let _ = GdipGetImageGraphicsContext(bmp.gp as *mut GpImage, &mut g);
            let gs = Graphics { g, owns: true };
            gs.set_quality();
            gs
        }
    }

    pub fn set_quality(&self) {
        unsafe {
            let _ = GdipSetSmoothingMode(self.g, SmoothingModeAntiAlias);
            // 默认给"正文/UI 文字"用 ClearType 网格拟合：10–12px 的中文只有这样
            // 笔画才均匀、不发虚（等价系统原生 tooltip 的观感）。
            // 矢量图标在 draw_glyph_center 里临时切成 AntiAlias（见该函数）。
            let _ = GdipSetTextRenderingHint(self.g, TextRenderingHintClearTypeGridFit);
            let _ = GdipSetPixelOffsetMode(self.g, PixelOffsetModeHalf);
            let _ = GdipSetCompositingQuality(self.g, CompositingQualityHighQuality);
            let _ = GdipSetInterpolationMode(self.g, InterpolationModeHighQualityBilinear);
        }
    }

    /// 正文/UI 文字：ClearType 网格拟合（锐利、笔画均匀）
    pub fn set_text_hint_ui(&self) {
        unsafe {
            let _ = GdipSetTextRenderingHint(self.g, TextRenderingHintClearTypeGridFit);
        }
    }

    /// 灰阶抗锯齿（画在带 alpha 的图形层上时用，避免 ClearType 彩边）
    pub fn set_text_hint_grayscale(&self) {
        unsafe {
            let _ = GdipSetTextRenderingHint(self.g, TextRenderingHintAntiAlias);
        }
    }

    pub fn set_clip(&self, r: &Rect) {
        unsafe {
            let _ = GdipSetClipRectI(self.g, r.x, r.y, r.w, r.h, CombineModeReplace);
        }
    }

    pub fn reset_clip(&self) {
        unsafe {
            let _ = GdipResetClip(self.g);
        }
    }

    /// 设置缩放世界变换（钉图窗口缩放显示用）
    pub fn set_world_scale(&self, sx: f32, sy: f32) {
        unsafe {
            let _ = GdipResetWorldTransform(self.g);
            let _ = GdipScaleWorldTransform(self.g, sx, sy, MatrixOrderAppend);
        }
    }

    pub fn reset_world(&self) {
        unsafe {
            let _ = GdipResetWorldTransform(self.g);
        }
    }

    pub fn clear(&self, c: u32) {
        unsafe {
            let _ = GdipGraphicsClear(self.g, c);
        }
    }

    pub fn set_source_copy(&self, on: bool) {
        unsafe {
            let _ = GdipSetCompositingMode(
                self.g,
                if on {
                    CompositingModeSourceCopy
                } else {
                    CompositingModeSourceOver
                },
            );
        }
    }

    pub fn fill_rect(&self, c: u32, r: &Rect) {
        unsafe {
            let mut b: *mut GpSolidFill = ptr::null_mut();
            if GdipCreateSolidFill(c, &mut b).0 != 0 {
                return;
            }
            let _ = GdipFillRectangleI(self.g, b as *mut GpBrush, r.x, r.y, r.w, r.h);
            let _ = GdipDeleteBrush(b as *mut GpBrush);
        }
    }

    pub fn fill_rectf(&self, c: u32, r: &RectF) {
        unsafe {
            let mut b: *mut GpSolidFill = ptr::null_mut();
            if GdipCreateSolidFill(c, &mut b).0 != 0 {
                return;
            }
            let _ = GdipFillRectangle(self.g, b as *mut GpBrush, r.x, r.y, r.w, r.h);
            let _ = GdipDeleteBrush(b as *mut GpBrush);
        }
    }

    pub fn draw_rect(&self, pen: &Pen, r: &RectF) {
        unsafe {
            let _ = GdipDrawRectangle(self.g, pen.p, r.x, r.y, r.w, r.h);
        }
    }

    pub fn draw_rect_i(&self, pen: &Pen, r: &Rect) {
        unsafe {
            let _ = GdipDrawRectangleI(self.g, pen.p, r.x, r.y, r.w, r.h);
        }
    }

    pub fn fill_ellipse(&self, c: u32, r: &RectF) {
        unsafe {
            let mut b: *mut GpSolidFill = ptr::null_mut();
            if GdipCreateSolidFill(c, &mut b).0 != 0 {
                return;
            }
            let _ = GdipFillEllipse(self.g, b as *mut GpBrush, r.x, r.y, r.w, r.h);
            let _ = GdipDeleteBrush(b as *mut GpBrush);
        }
    }

    pub fn draw_ellipse(&self, pen: &Pen, r: &RectF) {
        unsafe {
            let _ = GdipDrawEllipse(self.g, pen.p, r.x, r.y, r.w, r.h);
        }
    }

    pub fn fill_path(&self, c: u32, path: &Path) {
        unsafe {
            let mut b: *mut GpSolidFill = ptr::null_mut();
            if GdipCreateSolidFill(c, &mut b).0 != 0 {
                return;
            }
            let _ = GdipFillPath(self.g, b as *mut GpBrush, path.p);
            let _ = GdipDeleteBrush(b as *mut GpBrush);
        }
    }

    pub fn draw_path(&self, pen: &Pen, path: &Path) {
        unsafe {
            let _ = GdipDrawPath(self.g, pen.p, path.p);
        }
    }

    pub fn draw_line(&self, pen: &Pen, x1: f32, y1: f32, x2: f32, y2: f32) {
        unsafe {
            let _ = GdipDrawLine(self.g, pen.p, x1, y1, x2, y2);
        }
    }

    pub fn draw_image(&self, bmp: &crate::win32::gdi::Bitmap, dst: &Rect, src: &Rect) {
        unsafe {
            let _ = GdipDrawImageRectRectI(
                self.g,
                bmp.gp as *mut GpImage,
                dst.x,
                dst.y,
                dst.w,
                dst.h,
                src.x,
                src.y,
                src.w,
                src.h,
                UnitPixel,
                ptr::null(),
                0,
                ptr::null_mut(),
            );
        }
    }

    pub fn draw_image_at(&self, bmp: &crate::win32::gdi::Bitmap, x: i32, y: i32) {
        unsafe {
            let _ = GdipDrawImageI(self.g, bmp.gp as *mut GpImage, x, y);
        }
    }

    /// 文本；`h_align`/`v_align`：0=近端, 1=居中
    pub fn draw_text(
        &self,
        text: &str,
        font: &Font,
        c: u32,
        rect: &RectF,
        h_align: i32,
        v_align: i32,
        nowrap: bool,
    ) {
        if font.p.is_null() {
            return;
        }
        unsafe {
            let fmt = string_format(h_align, v_align, nowrap);
            let utf16: Vec<u16> = text.encode_utf16().collect();
            let mut b: *mut GpSolidFill = ptr::null_mut();
            if GdipCreateSolidFill(c, &mut b).0 != 0 {
                return;
            }
            let r = gp_rectf(rect);
            let _ = GdipDrawString(
                self.g,
                PWSTR(utf16.as_ptr() as *mut u16),
                utf16.len() as i32,
                font.p,
                &r,
                fmt,
                b as *const GpBrush,
            );
            let _ = GdipDeleteBrush(b as *mut GpBrush);
        }
    }

    /// 以整数像素为中心绘制单个字形/图标。
    ///
    /// GDI+ 的 DrawString 在"居中"时会算出小数坐标，半像素偏移会让抗锯齿边缘发虚/发毛。
    /// 这里先量出字形尺寸，再把左上角取整后绘制。
    pub fn draw_glyph_center(&self, text: &str, font: &Font, c: u32, cx: i32, cy: i32) {
        let (w, h) = glyph_size(text, font);
        let x = (cx as f32 - w / 2.0).round();
        let y = (cy as f32 - h / 2.0).round();
        let rect = RectF::new(x, y, w + 3.0, h + 3.0);
        // 矢量图标：不做网格拟合，纯灰阶抗锯齿，斜线/曲线才平滑
        self.set_text_hint_grayscale();
        self.draw_text(text, font, c, &rect, 0, 0, true);
        self.set_text_hint_ui();
    }

    /// 用块图填充区域（马赛克）
    pub fn fill_blocks(&self, blocks: &BlockMap, area: &Rect) {
        let bs = blocks.block;
        if bs <= 0 {
            return;
        }
        let x0 = (area.x.max(0) / bs).min(blocks.cols - 1);
        let y0 = (area.y.max(0) / bs).min(blocks.rows - 1);
        let x1 = ((area.x + area.w - 1).max(0) / bs).min(blocks.cols - 1);
        let y1 = ((area.y + area.h - 1).max(0) / bs).min(blocks.rows - 1);
        for by in y0..=y1 {
            let mut bx = x0;
            while bx <= x1 {
                let c = blocks.get(bx, by);
                let mut ex = bx;
                while ex + 1 <= x1 && blocks.get(ex + 1, by) == c {
                    ex += 1;
                }
                if c >> 24 != 0 {
                    self.fill_rect(c, &Rect::new(bx * bs, by * bs, (ex - bx + 1) * bs, bs));
                }
                bx = ex + 1;
            }
        }
    }

    /// 在当前裁剪区与 `path` 的交集内铺马赛克块，结束后**恢复调用方原来的裁剪区**。
    ///
    /// 之前马赛克笔画直接 `GdipSetClipPath(Replace)` 再 `GdipResetClip`：
    /// 前者会把调用方设的裁剪区（遮罩层"只在选区内绘制"）整个替换掉，
    /// 后者又把裁剪彻底清空 —— 于是笔画一拖出选区，马赛克就画到选区外面
    /// （选区外的压暗层上出现一条原图亮度的马赛克）。必须保存/恢复 Graphics 状态。
    pub fn fill_blocks_clipped(&self, path: &Path, blocks: &BlockMap, area: &Rect) {
        unsafe {
            let mut state = 0u32;
            let saved = GdipSaveGraphics(self.g, &mut state).0 == 0;
            let _ = GdipSetClipPath(self.g, path.p, CombineModeIntersect);
            self.fill_blocks(blocks, area);
            if saved {
                let _ = GdipRestoreGraphics(self.g, state);
            }
        }
    }
}

impl Drop for Graphics {
    fn drop(&mut self) {
        unsafe {
            if self.owns && !self.g.is_null() {
                let _ = GdipDeleteGraphics(self.g);
            }
        }
    }
}

// ---------------------------------------------------------------- 字符串格式缓存

fn string_format(h_align: i32, v_align: i32, nowrap: bool) -> *mut GpStringFormat {
    static mut CACHE: [*mut GpStringFormat; 4] = [ptr::null_mut(); 4];
    unsafe {
        let i = (h_align == 1) as usize * 2 + (v_align == 1) as usize;
        if CACHE[i].is_null() {
            let mut f: *mut GpStringFormat = ptr::null_mut();
            if GdipCreateStringFormat(0, 0, &mut f).0 != 0 {
                return ptr::null_mut();
            }
            if h_align == 1 {
                let _ = GdipSetStringFormatAlign(f, StringAlignmentCenter);
            }
            if v_align == 1 {
                let _ = GdipSetStringFormatLineAlign(f, StringAlignmentCenter);
            }
            if nowrap {
                let flags = StringFormatFlagsNoWrap.0 | StringFormatFlagsNoClip.0;
                let _ = GdipSetStringFormatFlags(f, flags);
            }
            CACHE[i] = f;
        }
        CACHE[i]
    }
}

// ---------------------------------------------------------------- 资源对象

pub struct Pen {
    pub p: *mut GpPen,
}

impl Pen {
    pub fn new(c: u32, width: f32) -> Pen {
        unsafe {
            let mut p: *mut GpPen = ptr::null_mut();
            let _ = GdipCreatePen1(c, width, UnitPixel, &mut p);
            Pen { p }
        }
    }

    pub fn round(self) -> Pen {
        unsafe {
            let _ = GdipSetPenLineCap197819(self.p, LineCapRound, LineCapRound, DashCapRound);
            let _ = GdipSetPenLineJoin(self.p, LineJoinRound);
        }
        self
    }

    pub fn dashed(self, pattern: &[f32]) -> Pen {
        unsafe {
            let _ = GdipSetPenDashStyle(self.p, DashStyleCustom);
            let _ = GdipSetPenDashArray(self.p, pattern.as_ptr(), pattern.len() as i32);
        }
        self
    }
}

impl Drop for Pen {
    fn drop(&mut self) {
        unsafe {
            if !self.p.is_null() {
                let _ = GdipDeletePen(self.p);
            }
        }
    }
}

pub struct Path {
    pub p: *mut GpPath,
}

impl Path {
    pub fn new() -> Path {
        unsafe {
            let mut p: *mut GpPath = ptr::null_mut();
            let _ = GdipCreatePath(FillModeWinding, &mut p);
            Path { p }
        }
    }

    pub fn add_rect(&self, r: &RectF) {
        unsafe {
            let _ = GdipAddPathRectangle(self.p, r.x, r.y, r.w, r.h);
        }
    }

    pub fn add_rect_i(&self, r: &Rect) {
        unsafe {
            let _ = GdipAddPathRectangleI(self.p, r.x, r.y, r.w, r.h);
        }
    }

    pub fn add_ellipse(&self, r: &RectF) {
        unsafe {
            let _ = GdipAddPathEllipse(self.p, r.x, r.y, r.w, r.h);
        }
    }

    pub fn start_figure(&self) {
        unsafe {
            let _ = GdipStartPathFigure(self.p);
        }
    }

    pub fn close_figure(&self) {
        unsafe {
            let _ = GdipClosePathFigure(self.p);
        }
    }

    pub fn add_line(&self, x1: f32, y1: f32, x2: f32, y2: f32) {
        unsafe {
            let _ = GdipAddPathLine(self.p, x1, y1, x2, y2);
        }
    }

    /// 从当前点画到 (x, y)
    pub fn line_to(&self, x: f32, y: f32) {
        unsafe {
            let mut pt = GpPointF::default();
            if GdipGetPathLastPoint(self.p, &mut pt).0 == 0 {
                let _ = GdipAddPathLine(self.p, pt.X, pt.Y, x, y);
            } else {
                let _ = GdipAddPathLine(self.p, x, y, x, y);
            }
        }
    }

    pub fn add_polyline(&self, pts: &[(f32, f32)]) {
        if pts.is_empty() {
            return;
        }
        let v: Vec<GpPointF> = pts.iter().map(|(x, y)| GpPointF { X: *x, Y: *y }).collect();
        if v.len() == 1 {
            unsafe {
                let _ = GdipAddPathLine(self.p, v[0].X, v[0].Y, v[0].X, v[0].Y);
            }
            return;
        }
        unsafe {
            let _ = GdipAddPathLine2(self.p, v.as_ptr(), v.len() as i32);
        }
    }

    pub fn add_polygon(&self, pts: &[(f32, f32)]) {
        if pts.len() < 2 {
            return;
        }
        let v: Vec<GpPointF> = pts.iter().map(|(x, y)| GpPointF { X: *x, Y: *y }).collect();
        unsafe {
            let _ = GdipAddPathPolygon(self.p, v.as_ptr(), v.len() as i32);
        }
    }

    pub fn arc(&self, r: &RectF, start: f32, sweep: f32) {
        unsafe {
            let _ = GdipAddPathArc(self.p, r.x, r.y, r.w, r.h, start, sweep);
        }
    }

    pub fn translate(&self, dx: f32, dy: f32) {
        unsafe {
            let mut m: *mut GpMatrix = ptr::null_mut();
            if GdipCreateMatrix2(1.0, 0.0, 0.0, 1.0, dx, dy, &mut m).0 == 0 {
                let _ = GdipTransformPath(self.p, m);
                let _ = GdipDeleteMatrix(m);
            }
        }
    }

    /// 先绕原点旋转、再平移（等价 Qt 的 translate + rotate 组合）
    ///
    /// GDI+ 行向量约定 `p' = p * M`：`Prepend` 得到 `M = R * T`，
    /// 即先旋转后平移；用 `Append` 会变成"先平移后旋转"，元素会被甩到屏幕外。
    pub fn rotate_translate(&self, cx: f32, cy: f32, angle: f32) {
        unsafe {
            let mut m: *mut GpMatrix = ptr::null_mut();
            if GdipCreateMatrix2(1.0, 0.0, 0.0, 1.0, cx, cy, &mut m).0 == 0 {
                let _ = GdipRotateMatrix(m, angle, MatrixOrderPrepend);
                let _ = GdipTransformPath(self.p, m);
                let _ = GdipDeleteMatrix(m);
            }
        }
    }

    /// 等价 QPainterPathStroker::createStroke：返回描边轮廓路径
    pub fn widened(&self, width: f32) -> Path {
        unsafe {
            let mut c: *mut GpPath = ptr::null_mut();
            if GdipClonePath(self.p, &mut c).0 != 0 {
                return Path::new();
            }
            let pen = Pen::new(0xFFFF_FFFF, width).round();
            let _ = GdipWidenPath(c, pen.p, ptr::null_mut(), 0.25);
            Path { p: c }
        }
    }

    pub fn bounds(&self) -> RectF {
        unsafe {
            let mut r = GpRectF::default();
            let _ = GdipGetPathWorldBounds(self.p, &mut r, ptr::null(), ptr::null());
            RectF::new(r.X, r.Y, r.Width, r.Height)
        }
    }
}

impl Drop for Path {
    fn drop(&mut self) {
        unsafe {
            if !self.p.is_null() {
                let _ = GdipDeletePath(self.p);
            }
        }
    }
}

// ---------------------------------------------------------------- 字体

pub struct Font {
    pub p: *mut GpFont,
}

struct FontCache {
    map: HashMap<(i32, u8, u8), usize>,
    keep: Vec<*mut GpFont>,
    measure: Option<crate::win32::gdi::Bitmap>,
}

unsafe impl Send for FontCache {}

static FONT_CACHE: OnceLock<Mutex<FontCache>> = OnceLock::new();

fn cache() -> &'static Mutex<FontCache> {
    FONT_CACHE.get_or_init(|| {
        Mutex::new(FontCache {
            map: HashMap::new(),
            keep: Vec::new(),
            measure: None,
        })
    })
}

/// 文本字体（Microsoft YaHei），`px` 为像素高度
pub fn text_font(px: f32, bold: bool, italic: bool) -> Font {
    font_impl(0, px, bold, italic)
}

/// 图标字体（首次调用时才加载内嵌字体，避免拖慢启动）
pub fn icon_font(px: f32) -> Font {
    unsafe {
        if ICON_FAMILY.is_null() {
            if let Some(fam) = load_icon_font() {
                ICON_FAMILY = fam;
            }
        }
    }
    font_impl(1, px, false, false)
}

fn font_impl(kind: u8, px: f32, bold: bool, italic: bool) -> Font {
    let key = (
        (px * 100.0).round() as i32,
        kind,
        (bold as u8) | ((italic as u8) << 1),
    );
    let mut c = cache().lock().unwrap();
    if let Some(&p) = c.map.get(&key) {
        return Font { p: p as *mut GpFont };
    }
    unsafe {
        let fam = if kind == 1 { ICON_FAMILY } else { TEXT_FAMILY };
        if fam.is_null() {
            return Font {
                p: ptr::null_mut(),
            };
        }
        let mut style = 0i32;
        if bold {
            style |= 1;
        }
        if italic {
            style |= 2;
        }
        let mut f: *mut GpFont = ptr::null_mut();
        // 字号取整：小数 em 会让笔画宽度忽粗忽细
        let px_i = px.round().max(1.0);
        if GdipCreateFont(fam, px_i, style, UnitPixel, &mut f).0 != 0 {
            return Font {
                p: ptr::null_mut(),
            };
        }
        c.map.insert(key, f as usize);
        c.keep.push(f);
        Font { p: f }
    }
}

pub fn measure_text(text: &str, font: &Font, nowrap: bool) -> (f32, f32) {
    if font.p.is_null() {
        return (0.0, 0.0);
    }
    unsafe {
        let mut c = cache().lock().unwrap();
        if c.measure.is_none() {
            c.measure = Some(crate::win32::gdi::Bitmap::new(1, 1));
        }
        let tmp = c.measure.as_ref().unwrap();
        let mut g: *mut GpGraphics = ptr::null_mut();
        let _ = GdipGetImageGraphicsContext(tmp.gp as *mut GpImage, &mut g);
        let _ = GdipSetTextRenderingHint(g, TextRenderingHintAntiAlias);
        let fmt = string_format(0, 0, nowrap);
        let utf16: Vec<u16> = text.encode_utf16().collect();
        let layout = GpRectF {
            X: 0.0,
            Y: 0.0,
            Width: 100000.0,
            Height: 100000.0,
        };
        let mut bb = GpRectF::default();
        let mut fitted = 0i32;
        let mut lines = 0i32;
        let _ = GdipMeasureString(
            g,
            PWSTR(utf16.as_ptr() as *mut u16),
            utf16.len() as i32,
            font.p,
            &layout,
            fmt,
            &mut bb,
            &mut fitted,
            &mut lines,
        );
        let _ = GdipDeleteGraphics(g);
        (bb.Width, bb.Height)
    }
}

/// 字形尺寸缓存（key: 文本 + 字体指针），避免每帧重复 MeasureString
fn glyph_size(text: &str, font: &Font) -> (f32, f32) {
    static CACHE: OnceLock<Mutex<HashMap<(String, usize), (f32, f32)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let key = (text.to_string(), font.p as usize);
    if let Some(v) = cache.lock().ok().and_then(|c| c.get(&key).copied()) {
        return v;
    }
    let v = measure_text(text, font, true);
    if let Ok(mut c) = cache.lock() {
        c.insert(key, v);
    }
    v
}

/// 单行行高
pub fn line_height(font: &Font) -> f32 {
    measure_text("Ag", font, true).1
}

// ---------------------------------------------------------------- 马赛克块

#[derive(Clone)]
pub struct BlockMap {
    pub block: i32,
    pub cols: i32,
    pub rows: i32,
    pub data: Vec<u32>,
}

impl BlockMap {
    #[inline]
    pub fn get(&self, x: i32, y: i32) -> u32 {
        let i = (y * self.cols + x) as usize;
        self.data.get(i).copied().unwrap_or(0)
    }
}

/// 从图像生成马赛克块（块内均值）
pub fn build_blocks(bmp: &crate::win32::gdi::Bitmap, block: i32) -> BlockMap {
    let cols = (bmp.w / block).max(1);
    let rows = (bmp.h / block).max(1);
    let mut data = vec![0u32; (cols * rows) as usize];
    let px = bmp.pixels();
    for by in 0..rows {
        for bx in 0..cols {
            let mut r = 0u32;
            let mut g = 0u32;
            let mut b = 0u32;
            let mut n = 0u32;
            let y_end = ((by + 1) * block).min(bmp.h);
            let x_end = ((bx + 1) * block).min(bmp.w);
            let mut y = by * block;
            while y < y_end {
                let row = (y * bmp.w) as usize;
                let mut x = bx * block;
                while x < x_end {
                    let p = px[row + x as usize];
                    r += (p >> 16) & 0xFF;
                    g += (p >> 8) & 0xFF;
                    b += p & 0xFF;
                    n += 1;
                    x += 1;
                }
                y += 1;
            }
            let n = n.max(1);
            data[(by * cols + bx) as usize] =
                0xFF00_0000 | ((r / n) << 16) | ((g / n) << 8) | (b / n);
        }
    }
    BlockMap {
        block,
        cols,
        rows,
        data,
    }
}

/// 把块图铺到目标位图的一段区域（用于马赛克 patch，写入预乘 ARGB）
pub fn paint_blocks_into(dst: &mut crate::win32::gdi::Bitmap, blocks: &BlockMap, area: &Rect) {
    let bs = blocks.block;
    if bs <= 0 {
        return;
    }
    let dw = dst.w;
    let dh = dst.h;
    let x0 = (area.x.max(0) / bs).min(blocks.cols - 1);
    let y0 = (area.y.max(0) / bs).min(blocks.rows - 1);
    let x1 = ((area.x + area.w - 1).max(0) / bs).min(blocks.cols - 1);
    let y1 = ((area.y + area.h - 1).max(0) / bs).min(blocks.rows - 1);
    let dp = dst.pixels_mut();
    for by in y0..=y1 {
        for bx in x0..=x1 {
            let c = blocks.get(bx, by);
            let row_start = by * bs;
            let row_end = ((by + 1) * bs).min(dh);
            let col_start = bx * bs;
            let col_end = ((bx + 1) * bs).min(dw);
            for y in row_start..row_end {
                let base = (y * dw) as usize;
                for x in col_start..col_end {
                    dp[base + x as usize] = c;
                }
            }
        }
    }
}

#[allow(dead_code)]
fn _assert_types(_: GpRect) {}
