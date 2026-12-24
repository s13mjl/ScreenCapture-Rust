//! GDI 层：屏幕捕获、DIB 位图、剪贴板、PNG 编码、保存对话框。

use std::ffi::c_void;
use std::ptr;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::GdiPlus::{
    CompositingModeSourceCopy, GdipCreateBitmapFromFile, GdipCreateBitmapFromScan0,
    GdipDeleteGraphics, GdipDisposeImage, GdipDrawImageRectI, GdipGetImageGraphicsContext,
    GdipGetImageHeight, GdipGetImageWidth, GdipGraphicsClear, GdipSetCompositingMode,
    GdipSetInterpolationMode, GpBitmap, GpGraphics, GpImage, InterpolationModeNearestNeighbor,
};
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::UI::Controls::Dialogs::*;
use windows::Win32::UI::Shell::SHGetSpecialFolderPathW;

pub const PIXEL_PARGB: i32 = 0x000E_200B; // PixelFormat32bppPARGB

// 剪贴板格式（避免引入 Win32_System_Ole）
const CF_BITMAP_FMT: u32 = 2;
const CF_DIB_FMT: u32 = 8;
const CF_UNICODETEXT_FMT: u32 = 13;
const GMEM_MOVEABLE_DDESHARE: GLOBAL_ALLOC_FLAGS = GLOBAL_ALLOC_FLAGS(0x0002 | 0x2000);

/// 一个 32bpp top-down DIB section + 关联的内存 DC + GDI+ 包装。
///
/// 直接让 GDI+ 在位图内存上绘制（`GdipCreateBitmapFromScan0` 指向同一块像素），
/// 因此绘制结果可以直接 `BitBlt` / `AlphaBlend` 到窗口，无需额外拷贝。
pub struct Bitmap {
    pub hbitmap: HBITMAP,
    pub hdc: HDC,
    pub bits: *mut u32,
    pub w: i32,
    pub h: i32,
    pub gp: *mut GpBitmap,
}

unsafe impl Send for Bitmap {}

impl Bitmap {
    pub fn new(w: i32, h: i32) -> Bitmap {
        let w = w.max(1);
        let h = h.max(1);
        unsafe {
            let mut bi = BITMAPINFO::default();
            bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bi.bmiHeader.biWidth = w;
            bi.bmiHeader.biHeight = -h; // top-down
            bi.bmiHeader.biPlanes = 1;
            bi.bmiHeader.biBitCount = 32;
            bi.bmiHeader.biCompression = BI_RGB.0;
            bi.bmiHeader.biSizeImage = (w * 4 * h) as u32;

            let mut bits: *mut c_void = ptr::null_mut();
            let hbitmap = CreateDIBSection(None, &bi, DIB_RGB_COLORS, &mut bits, None, 0)
                .unwrap_or_default();
            let hdc = CreateCompatibleDC(None);
            SelectObject(hdc, hbitmap.into());

            let mut gp: *mut GpBitmap = ptr::null_mut();
            let _ = GdipCreateBitmapFromScan0(
                w,
                h,
                w * 4,
                PIXEL_PARGB,
                Some(bits as *const u8),
                &mut gp,
            );

            Bitmap {
                hbitmap,
                hdc,
                bits: bits as *mut u32,
                w,
                h,
                gp,
            }
        }
    }

    #[inline]
    pub fn stride(&self) -> usize {
        (self.w * 4) as usize
    }

    /// 位图是否分配成功。CreateDIBSection 在内存不足时会失败并返回空 bits，
    /// 此时 pixels()/pixels_mut() 若照常构造切片就是未定义行为（直接崩溃）。
    /// 大分配（如长截图 20000 行结果缓冲 ≈150MB）必须先检查这里。
    #[inline]
    pub fn is_valid(&self) -> bool {
        !self.bits.is_null()
    }

    pub fn pixels(&self) -> &[u32] {
        if self.bits.is_null() {
            return &[];
        }
        unsafe { std::slice::from_raw_parts(self.bits, (self.w * self.h) as usize) }
    }

    #[inline]
    pub fn pixels_mut(&mut self) -> &mut [u32] {
        if self.bits.is_null() {
            return &mut [];
        }
        unsafe { std::slice::from_raw_parts_mut(self.bits, (self.w * self.h) as usize) }
    }

    pub fn fill(&mut self, argb: u32) {
        self.pixels_mut().fill(argb);
    }

    /// 32bpp 源 AlphaBlend 到目标 DC（源需为预乘格式）
    pub fn alpha_blend_to(&self, dst: HDC, dx: i32, dy: i32, src: &crate::geom::Rect) {
        unsafe {
            if src.w <= 0 || src.h <= 0 {
                return;
            }
            let bf = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let _ = AlphaBlend(
                dst,
                dx,
                dy,
                src.w,
                src.h,
                self.hdc,
                src.x,
                src.y,
                src.w,
                src.h,
                bf,
            );
        }
    }

    /// 不透明拷贝
    pub fn blit_to(&self, dst: HDC, dx: i32, dy: i32, src: &crate::geom::Rect) {
        unsafe {
            if src.w <= 0 || src.h <= 0 {
                return;
            }
            let _ = BitBlt(dst, dx, dy, src.w, src.h, Some(self.hdc), src.x, src.y, SRCCOPY);
        }
    }

    /// 生成"压暗"副本：单次遍历完成，等价于在上面叠一层黑色 alpha
    pub fn darkened(&self, alpha: u32) -> Bitmap {
        let keep = 255u32.saturating_sub(alpha.min(255));
        let mut b = Bitmap::new(self.w, self.h);
        let src = self.pixels();
        let dst = b.pixels_mut();
        for (d, s) in dst.iter_mut().zip(src.iter()) {
            let r = ((*s >> 16) & 0xFF) * keep / 255;
            let g = ((*s >> 8) & 0xFF) * keep / 255;
            let bl = (*s & 0xFF) * keep / 255;
            *d = 0xFF00_0000 | (r << 16) | (g << 8) | bl;
        }
        b
    }

    pub fn clone_bitmap(&self) -> Bitmap {
        let mut b = Bitmap::new(self.w, self.h);
        // 长度必须校验：目标分配可能失败（空切片），此时 copy_from_slice
        // 会因长度不匹配 panic（release 配置是 panic=abort，直接崩溃）。
        let src = self.pixels();
        let dst = b.pixels_mut();
        if !dst.is_empty() && dst.len() == src.len() {
            dst.copy_from_slice(src);
        }
        b
    }
}

impl Drop for Bitmap {
    fn drop(&mut self) {
        unsafe {
            if !self.gp.is_null() {
                let _ = GdipDisposeImage(self.gp as *mut GpImage);
            }
            let _ = DeleteObject(self.hbitmap.into());
            let _ = DeleteDC(self.hdc);
        }
    }
}

/// 抓屏（物理像素）。等价 Util::printScreen
pub fn capture_screen(x: i32, y: i32, w: i32, h: i32) -> Option<Bitmap> {
    if w <= 0 || h <= 0 {
        return None;
    }
    let mut bmp = Bitmap::new(w, h);
    unsafe {
        let screen = GetDC(None);
        // 测试用：CAPTUREBLT 会把分层窗口一起抓进来（正常截图不需要，与原版一致）
        let rop = if std::env::var("SC_CAPTUREBLT").is_ok() {
            ROP_CODE(SRCCOPY.0 | CAPTUREBLT.0)
        } else {
            SRCCOPY
        };
        let ok = BitBlt(bmp.hdc, 0, 0, w, h, Some(screen), x, y, rop).is_ok();
        let _ = ReleaseDC(None, screen);
        if !ok {
            return None;
        }
    }
    // BitBlt 不写 alpha 通道，统一补成不透明
    let p = bmp.pixels_mut();
    for px in p.iter_mut() {
        *px |= 0xFF00_0000;
    }
    Some(bmp)
}

// ---------------------------------------------------------------- 剪贴板

pub fn open_clipboard(owner: Option<HWND>) -> bool {
    unsafe {
        for _ in 0..10 {
            if OpenClipboard(owner).is_ok() {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        false
    }
}

pub fn set_clipboard_text(text: &str) -> bool {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        if !open_clipboard(None) {
            return false;
        }
        let _ = EmptyClipboard();
        let bytes = wide.len() * 2;
        let h = GlobalAlloc(GMEM_MOVEABLE_DDESHARE, bytes).unwrap_or_default();
        if h.is_invalid() {
            let _ = CloseClipboard();
            return false;
        }
        let p = GlobalLock(h);
        if !p.is_null() {
            ptr::copy_nonoverlapping(wide.as_ptr() as *const u8, p as *mut u8, bytes);
        }
        let _ = GlobalUnlock(h);
        let r = SetClipboardData(CF_UNICODETEXT_FMT, Some(HANDLE(h.0))).is_ok();
        let _ = CloseClipboard();
        r
    }
}

/// 图像放入剪贴板：同时提供 CF_DIB 与 CF_BITMAP（兼容性最好）
pub fn set_clipboard_image(bmp: &Bitmap) -> bool {
    unsafe {
        // ---- CF_DIB（32bpp，bottom-up，BI_RGB）
        let w = bmp.w;
        let h = bmp.h;
        let header = std::mem::size_of::<BITMAPINFOHEADER>();
        let img_bytes = (w * 4 * h) as usize;
        let total = header + img_bytes;
        let hmem = GlobalAlloc(GMEM_MOVEABLE_DDESHARE, total).unwrap_or_default();
        if hmem.is_invalid() {
            return false;
        }
        let base = GlobalLock(hmem) as *mut u8;
        if base.is_null() {
            let _ = GlobalFree(Some(hmem));
            return false;
        }
        let bi = BITMAPINFOHEADER {
            biSize: header as u32,
            biWidth: w,
            biHeight: h, // 正数 = bottom-up
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            biSizeImage: img_bytes as u32,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        };
        ptr::copy_nonoverlapping(&bi as *const _ as *const u8, base, header);
        let dst = base.add(header) as *mut u32;
        let src = bmp.pixels();
        // 翻转 Y，并把 alpha 置 0（BI_RGB 的约定：第 4 字节未使用）
        for row in 0..h {
            let s = &src[((h - 1 - row) * w) as usize..((h - row) * w) as usize];
            let d = std::slice::from_raw_parts_mut(dst.add((row * w) as usize), w as usize);
            for i in 0..w as usize {
                d[i] = s[i] & 0x00FF_FFFF;
            }
        }
        let _ = GlobalUnlock(hmem);

        if !open_clipboard(None) {
            let _ = GlobalFree(Some(hmem));
            return false;
        }
        let _ = EmptyClipboard();
        let ok_dib = SetClipboardData(CF_DIB_FMT, Some(HANDLE(hmem.0))).is_ok();

        // ---- CF_BITMAP（DDB）
        let mut dummy: *mut c_void = ptr::null_mut();
        if let Ok(hbm) = CreateDIBSection(
            None,
            &BITMAPINFO {
                bmiHeader: bi,
                ..Default::default()
            },
            DIB_RGB_COLORS,
            &mut dummy,
            None,
            0,
        ) {
            let dc = CreateCompatibleDC(None);
            SelectObject(dc, hbm.into());
            let _ = SetDIBitsToDevice(
                dc,
                0,
                0,
                w as u32,
                h as u32,
                0,
                0,
                0,
                h as u32,
                bmp.bits as *const c_void,
                &BITMAPINFO {
                    bmiHeader: bi,
                    ..Default::default()
                },
                DIB_RGB_COLORS,
            );
            let _ = DeleteDC(dc);
            let _ = SetClipboardData(CF_BITMAP_FMT, Some(HANDLE(hbm.0)));
        }
        let _ = CloseClipboard();
        ok_dib
    }
}

/// 读取剪贴板中的图像：优先 CF_BITMAP，其次 CF_DIB
pub fn get_clipboard_image() -> Option<Bitmap> {
    unsafe {
        if !open_clipboard(None) {
            return None;
        }
        let mut result: Option<Bitmap> = None;
        if let Ok(handle) = GetClipboardData(CF_BITMAP_FMT) {
            let hbm = HBITMAP(handle.0);
            result = bitmap_from_hbitmap(hbm);
        }
        if result.is_none() {
            if let Ok(handle) = GetClipboardData(CF_DIB_FMT) {
                result = bitmap_from_dib(HGLOBAL(handle.0));
            }
        }
        let _ = CloseClipboard();
        result
    }
}

/// 从 CF_DIB 全局内存解析为位图
unsafe fn bitmap_from_dib(hmem: HGLOBAL) -> Option<Bitmap> {
    let p = GlobalLock(hmem) as *const u8;
    if p.is_null() {
        return None;
    }
    let hdr = &*(p as *const BITMAPINFOHEADER);
    let bi_size = hdr.biSize as usize;
    let w = hdr.biWidth;
    let hgt = hdr.biHeight;
    let bpp = hdr.biBitCount as usize;
    let compression = hdr.biCompression;
    let bottom_up = hgt > 0;
    let h = hgt.abs();
    if w <= 0 || h <= 0 || bi_size < 40 {
        let _ = GlobalUnlock(hmem);
        return None;
    }
    // 只支持未压缩的真彩色（BI_RGB），其余格式交给 CF_BITMAP 分支
    if compression != 0 || (bpp != 32 && bpp != 24) {
        let _ = GlobalUnlock(hmem);
        return None;
    }
    let src_stride = ((w as usize * bpp / 8) + 3) & !3usize;
    let palette = if bpp <= 8 {
        1usize << bpp
    } else {
        0usize
    } * 4;
    let data = p.add(bi_size + palette);
    let mut bmp = Bitmap::new(w, h);
    let dp = bmp.pixels_mut();
    for row in 0..h as usize {
        let src_row = if bottom_up { h as usize - 1 - row } else { row };
        let s = data.add(src_row * src_stride);
        for x in 0..w as usize {
            let (r, g, b) = if bpp == 32 {
                (*s.add(x * 4 + 2), *s.add(x * 4 + 1), *s.add(x * 4))
            } else {
                (*s.add(x * 3 + 2), *s.add(x * 3 + 1), *s.add(x * 3))
            };
            dp[row * w as usize + x] = 0xFF00_0000 | ((r as u32) << 16) | ((g as u32) << 8) | b as u32;
        }
    }
    let _ = GlobalUnlock(hmem);
    Some(bmp)
}

unsafe fn bitmap_from_hbitmap(hbm: HBITMAP) -> Option<Bitmap> {
    let mut bmi = BITMAPINFO::default();
    bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    let dc = GetDC(None);
    if GetDIBits(dc, hbm, 0, 0, None, &mut bmi, DIB_RGB_COLORS) == 0 {
        let _ = ReleaseDC(None, dc);
        return None;
    }
    let w = bmi.bmiHeader.biWidth;
    let h = bmi.bmiHeader.biHeight.abs();
    let mut bmp = Bitmap::new(w, h);
    bmi.bmiHeader.biHeight = -h;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB.0;
    bmi.bmiHeader.biSizeImage = (w * h * 4) as u32;
    let ok = GetDIBits(
        dc,
        hbm,
        0,
        h as u32,
        Some(bmp.bits as *mut c_void),
        &mut bmi,
        DIB_RGB_COLORS,
    );
    let _ = ReleaseDC(None, dc);
    if ok == 0 {
        return None;
    }
    for px in bmp.pixels_mut().iter_mut() {
        *px |= 0xFF00_0000;
    }
    Some(bmp)
}

/// 从文件加载图像（GDI+：png/jpg/bmp/gif/tiff 等）
pub fn load_image_file(path: &str) -> Option<Bitmap> {
    let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let mut gp: *mut GpBitmap = ptr::null_mut();
        let st = GdipCreateBitmapFromFile(PCWSTR(wide.as_ptr()), &mut gp);
        if st.0 != 0 || gp.is_null() {
            return None;
        }
        let mut wu = 0u32;
        let mut hu = 0u32;
        let _ = GdipGetImageWidth(gp as *mut GpImage, &mut wu);
        let _ = GdipGetImageHeight(gp as *mut GpImage, &mut hu);
        let w = wu as i32;
        let h = hu as i32;
        if w <= 0 || h <= 0 {
            let _ = GdipDisposeImage(gp as *mut GpImage);
            return None;
        }
        let mut bmp = Bitmap::new(w, h);
        // 把源图绘制到我们的 DIB 上（GDI+ 会正确转换像素格式/alpha）
        {
            let mut g: *mut GpGraphics = ptr::null_mut();
            let _ = GdipGetImageGraphicsContext(bmp.gp as *mut GpImage, &mut g);
            let _ = GdipGraphicsClear(g, 0x0000_0000);
            let _ = GdipSetInterpolationMode(g, InterpolationModeNearestNeighbor);
            let _ = GdipSetCompositingMode(g, CompositingModeSourceCopy);
            let _ = GdipDrawImageRectI(g, gp as *mut GpImage, 0, 0, w, h);
            let _ = GdipDeleteGraphics(g);
        }
        let _ = GdipDisposeImage(gp as *mut GpImage);
        // 源图可能带 alpha：转成预乘
        premultiply(&mut bmp);
        Some(bmp)
    }
}

fn premultiply(bmp: &mut Bitmap) {
    for px in bmp.pixels_mut().iter_mut() {
        let a = *px >> 24;
        if a == 255 {
            continue;
        }
        if a == 0 {
            *px = 0;
            continue;
        }
        let r = ((*px >> 16) & 0xFF) * a / 255;
        let g = ((*px >> 8) & 0xFF) * a / 255;
        let b = (*px & 0xFF) * a / 255;
        *px = (a << 24) | (r << 16) | (g << 8) | b;
    }
}

// ---------------------------------------------------------------- 缩放

/// 双线性缩放（等价 Qt::SmoothTransformation 的观感）
/// 只缩放 src 的前 `src_h` 行（用于预分配缓冲区的结果图预览）。
/// 与 scale_bitmap 的区别：不要求先裁剪原图，避免 O(n) 的整图拷贝。
pub fn scale_bitmap_region(src: &Bitmap, src_h: i32, nw: i32, nh: i32) -> Bitmap {
    let nw = nw.max(1);
    let nh = nh.max(1);
    let sh = src_h.clamp(1, src.h);
    let mut dst = Bitmap::new(nw, nh);
    if !dst.is_valid() {
        return dst; // 同上：避免空切片索引越界
    }
    let sx = src.w as f32 / nw as f32;
    let sy = sh as f32 / nh as f32;
    let sp = src.pixels();
    let sw = src.w;
    let dp = dst.pixels_mut();
    for y in 0..nh {
        let fy = ((y as f32 + 0.5) * sy - 0.5).max(0.0);
        let y0 = (fy.floor() as i32).clamp(0, sh - 1);
        let y1 = (y0 + 1).min(sh - 1);
        let wy = fy - y0 as f32;
        for x in 0..nw {
            let fx = ((x as f32 + 0.5) * sx - 0.5).max(0.0);
            let x0 = (fx.floor() as i32).clamp(0, sw - 1);
            let x1 = (x0 + 1).min(sw - 1);
            let wx = fx - x0 as f32;
            let p00 = sp[(y0 * sw + x0) as usize];
            let p10 = sp[(y0 * sw + x1) as usize];
            let p01 = sp[(y1 * sw + x0) as usize];
            let p11 = sp[(y1 * sw + x1) as usize];
            let mut out = 0u32;
            for sh2 in [0, 8, 16, 24] {
                let c00 = ((p00 >> sh2) & 0xFF) as f32;
                let c10 = ((p10 >> sh2) & 0xFF) as f32;
                let c01 = ((p01 >> sh2) & 0xFF) as f32;
                let c11 = ((p11 >> sh2) & 0xFF) as f32;
                let c = c00 * (1.0 - wx) * (1.0 - wy)
                    + c10 * wx * (1.0 - wy)
                    + c01 * (1.0 - wx) * wy
                    + c11 * wx * wy;
                out |= ((c.round() as u32) & 0xFF) << sh2;
            }
            dp[(y * nw + x) as usize] = out;
        }
    }
    dst
}

pub fn scale_bitmap(src: &Bitmap, nw: i32, nh: i32) -> Bitmap {
    let nw = nw.max(1);
    let nh = nh.max(1);
    if nw == src.w && nh == src.h {
        return src.clone_bitmap();
    }
    let mut dst = Bitmap::new(nw, nh);
    if !dst.is_valid() {
        // 分配失败：直接返回空位图，调用方用 is_valid 判断。
        // 绝不能继续往下走——dp 是空切片，dp[y*nw+x] 会越界 panic。
        return dst;
    }
    let sx = src.w as f32 / nw as f32;
    let sy = src.h as f32 / nh as f32;
    let sp = src.pixels();
    let dp = dst.pixels_mut();
    for y in 0..nh {
        let fy = ((y as f32 + 0.5) * sy - 0.5).max(0.0);
        let y0 = fy.floor() as i32;
        let y1 = (y0 + 1).min(src.h - 1);
        let wy = fy - y0 as f32;
        for x in 0..nw {
            let fx = ((x as f32 + 0.5) * sx - 0.5).max(0.0);
            let x0 = fx.floor() as i32;
            let x1 = (x0 + 1).min(src.w - 1);
            let wx = fx - x0 as f32;
            let p00 = sp[(y0 * src.w + x0) as usize];
            let p10 = sp[(y0 * src.w + x1) as usize];
            let p01 = sp[(y1 * src.w + x0) as usize];
            let p11 = sp[(y1 * src.w + x1) as usize];
            let mut out = 0u32;
            for sh in [0, 8, 16, 24] {
                let c00 = ((p00 >> sh) & 0xFF) as f32;
                let c10 = ((p10 >> sh) & 0xFF) as f32;
                let c01 = ((p01 >> sh) & 0xFF) as f32;
                let c11 = ((p11 >> sh) & 0xFF) as f32;
                let c = c00 * (1.0 - wx) * (1.0 - wy)
                    + c10 * wx * (1.0 - wy)
                    + c01 * (1.0 - wx) * wy
                    + c11 * wx * wy;
                out |= ((c.round() as u32) & 0xFF) << sh;
            }
            dp[(y * nw + x) as usize] = out;
        }
    }
    dst
}

// ---------------------------------------------------------------- PNG

pub fn save_png(path: &str, bmp: &Bitmap, quality: i32) -> bool {
    use png::{BitDepth, ColorType, Compression, Encoder};
    use std::io::Write as _;

    // 位图无效（分配失败）时不要写出空/损坏的 PNG
    if !bmp.is_valid() {
        return false;
    }

    let file = match std::fs::File::create(path) {
        Ok(f) => f,
        Err(_) => return false,
    };
    let buf = std::io::BufWriter::with_capacity(256 * 1024, file);
    let mut enc = Encoder::new(buf, bmp.w as u32, bmp.h as u32);
    // 全不透明时写 RGB（体积更小），否则写 RGBA（反预乘）
    let has_alpha = bmp.pixels().iter().any(|p| (*p >> 24) != 255);
    if has_alpha {
        enc.set_color(ColorType::Rgba);
    } else {
        enc.set_color(ColorType::Rgb);
    }
    enc.set_depth(BitDepth::Eight);
    enc.set_compression(match quality {
        q if q <= 0 => Compression::NoCompression,
        1..=3 => Compression::Fast,
        4..=6 => Compression::Balanced,
        _ => Compression::High,
    });
    let w = match enc.write_header() {
        Ok(w) => w,
        Err(_) => return false,
    };
    // 流式写入：逐行编码，避免为整幅图再分配一份缓冲
    let mut sw = match w.into_stream_writer() {
        Ok(s) => s,
        Err(_) => return false,
    };
    let px = bmp.pixels();
    let mut line: Vec<u8> = Vec::with_capacity((bmp.w * 4) as usize);
    for row in px.chunks_exact(bmp.w as usize) {
        line.clear();
        if has_alpha {
            for p in row {
                let a = p >> 24;
                let (r, g, b) = if a == 0 || a == 255 {
                    ((p >> 16) & 0xFF, (p >> 8) & 0xFF, p & 0xFF)
                } else {
                    (
                        (((p >> 16) & 0xFF) * 255 / a).min(255),
                        (((p >> 8) & 0xFF) * 255 / a).min(255),
                        ((p & 0xFF) * 255 / a).min(255),
                    )
                };
                line.push(r as u8);
                line.push(g as u8);
                line.push(b as u8);
                line.push(a as u8);
            }
        } else {
            for p in row {
                line.push(((p >> 16) & 0xFF) as u8);
                line.push(((p >> 8) & 0xFF) as u8);
                line.push((p & 0xFF) as u8);
            }
        }
        if sw.write_all(&line).is_err() {
            return false;
        }
    }
    sw.finish().is_ok()
}

// ---------------------------------------------------------------- 保存对话框

/// 等价 QFileDialog（AcceptSave, 默认桌面目录, 过滤 *.png）
pub fn save_file_dialog(owner: Option<HWND>, title: &str, default_name: &str) -> Option<String> {
    unsafe {
        let mut buf = [0u16; 1024];
        let name_wide: Vec<u16> = default_name.encode_utf16().collect();
        let n = name_wide.len().min(buf.len() - 1);
        buf[..n].copy_from_slice(&name_wide[..n]);

        let title_wide: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
        let filter: Vec<u16> = "ScreenCapture (*.png)\0*.png\0\0".encode_utf16().collect();
        let ext: Vec<u16> = "png\0".encode_utf16().collect();
        let dir = desktop_dir();
        let dir_wide: Vec<u16> = dir.encode_utf16().chain(std::iter::once(0)).collect();

        let mut ofn = OPENFILENAMEW {
            lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
            hwndOwner: owner.unwrap_or_default(),
            lpstrFilter: PCWSTR(filter.as_ptr()),
            nFilterIndex: 1,
            lpstrFile: windows::core::PWSTR(buf.as_mut_ptr()),
            nMaxFile: buf.len() as u32,
            lpstrTitle: PCWSTR(title_wide.as_ptr()),
            lpstrDefExt: PCWSTR(ext.as_ptr()),
            lpstrInitialDir: PCWSTR(dir_wide.as_ptr()),
            Flags: OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_EXPLORER | OFN_NOCHANGEDIR,
            ..Default::default()
        };
        if GetSaveFileNameW(&mut ofn).as_bool() {
            let len = buf.iter().position(|&c| c == 0).unwrap_or(0);
            Some(String::from_utf16_lossy(&buf[..len]))
        } else {
            // 0 表示用户点了取消；非 0 说明对话框本身报错（未弹出）。
            let err = CommDlgExtendedError().0;
            if err != 0 {
                crate::win32::window::log(&format!(
                    "GetSaveFileNameW 失败 CommDlgExtendedError={:#x}",
                    err
                ));
            }
            None
        }
    }
}

pub fn desktop_dir() -> String {
    unsafe {
        let mut path = [0u16; 260];
        let csidl = 0x0010i32; // CSIDL_DESKTOPDIRECTORY
        if SHGetSpecialFolderPathW(None, &mut path, csidl, false).as_bool() {
            let len = path.iter().position(|&c| c == 0).unwrap_or(0);
            return String::from_utf16_lossy(&path[..len]);
        }
    }
    String::new()
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn is_image_path(path: &str) -> bool {
    let p = std::path::Path::new(path);
    if !p.is_file() {
        return false;
    }
    match p.extension().and_then(|e| e.to_str()) {
        Some(e) => {
            let e = e.to_ascii_lowercase();
            e == "png" || e == "jpg" || e == "jpeg" || e == "bmp"
        }
        None => false,
    }
}

pub fn message_box(text: &str, caption: &str) {
    unsafe {
        let t = wide(text);
        let c = wide(caption);
        let _ = windows::Win32::UI::WindowsAndMessaging::MessageBoxW(
            None,
            PCWSTR(t.as_ptr()),
            PCWSTR(c.as_ptr()),
            windows::Win32::UI::WindowsAndMessaging::MB_OK
                | windows::Win32::UI::WindowsAndMessaging::MB_ICONERROR,
        );
    }
}

const _: () = {
    let _ = w!("");
    let _: Option<HGLOBAL> = None;
};
