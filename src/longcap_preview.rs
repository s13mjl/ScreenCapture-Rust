//! 长截图结果缩略图的独立预览窗口。
//!
//! 复刻微信 SpliceWorker::update_preview(pixmap) + SetExcludeHwnds 的机制：
//! 预览画在**独立窗口**上，而不是主遮罩窗口的 surface 上。主遮罩窗口
//! 是 WS_EX_LAYERED 且被 BitBlt 抓得到，把预览画在它上面会进结果图；
//! 独立窗口用 WDA_EXCLUDEFROMCAPTURE 从所有抓屏中排除，从机制上
//! 保证预览不会入镜，也不需要任何"抓屏前抹除/抓完恢复"的时序技巧。
//!
//! 这个窗口很小（缩略图尺寸），只在结果图变化时更新一次，不做每 90ms
//! 的全屏 UpdateLayeredWindow，因此不会像之前那样把 WDA 加在全屏遮罩上导致卡死。

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{BLENDFUNCTION, AC_SRC_ALPHA, AC_SRC_OVER};
use windows::Win32::UI::WindowsAndMessaging::{
    SetWindowDisplayAffinity, DefWindowProcW, PostMessageW, SetWindowPos,
    UpdateLayeredWindow, WDA_EXCLUDEFROMCAPTURE, WM_NCCREATE, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, SWP_NOACTIVATE,
    SWP_SHOWWINDOW, SWP_HIDEWINDOW, HWND_TOPMOST, ULW_ALPHA,
};
use windows::core::w;

use crate::geom::Rect as GRect;
use crate::win32::gdi::Bitmap;
use crate::win32::gfx::{Graphics, Pen};
use crate::win32::window::{self, Handler, Window};

const WM_APP_UPDATE: u32 = 0x8000 + 0x55;
const WM_APP_CLOSE: u32 = 0x8000 + 0x56;

struct Preview {
    hwnd: HWND,
    /// 窗口尺寸（缩略图的显示尺寸）
    w: i32,
    h: i32,
    /// 当前要显示的缩略图（已缩放好，RGBA）
    img: Option<Bitmap>,
    /// 预乘后的表面，用于 UpdateLayeredWindow
    surface: Option<Bitmap>,
}

impl Preview {
    /// 把 img 缩放/铺到 surface，设置预乘 alpha，然后推送
    fn rebuild_surface(&mut self) {
        let Some(img) = self.img.as_ref() else {
            return;
        };
        // 复用同尺寸的旧表面，避免每次更新都重新分配位图
        let mut surface = match self.surface.take() {
            Some(s) if s.w == self.w && s.h == self.h => s,
            _ => Bitmap::new(self.w, self.h),
        };
        surface.fill(0);
        // 缩略图铺满整个窗口
        {
            let g = Graphics::from_bitmap(&surface);
            g.set_source_copy(false);
            g.draw_image(img, &GRect::new(0, 0, self.w, self.h),
                         &GRect::new(0, 0, img.w, img.h));
            let pen = Pen::new(0xFF16_76FF, 1.0 * window::scale());
            g.draw_rect_i(&pen, &GRect::new(0, 0, self.w, self.h));
        }
        // UpdateLayeredWindow 的 AC_SRC_ALPHA 要求源是预乘 alpha。
        // draw_image 输出的是直通 alpha，这里预乘一遍。
        let px = surface.pixels_mut();
        for p in px.iter_mut() {
            let a = ((*p >> 24) & 0xFF) as u32;
            if a == 0 {
                *p = 0;
                continue;
            }
            let r = (*p >> 16) & 0xFF;
            let g = (*p >> 8) & 0xFF;
            let b = *p & 0xFF;
            *p = (a << 24)
                | ((r * a / 255) << 16)
                | ((g * a / 255) << 8)
                | (b * a / 255);
        }
        self.surface = Some(surface);
    }

    fn push(&self) {
        let Some(surface) = self.surface.as_ref() else {
            return;
        };
        unsafe {
            let mut size = SIZE { cx: self.w, cy: self.h };
            let mut src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let r = UpdateLayeredWindow(
                self.hwnd, None, None, Some(&mut size), Some(surface.hdc), Some(&mut src),
                COLORREF(0), Some(&blend), ULW_ALPHA,
            );
            if r.is_err() {
                crate::win32::window::log(&format!("preview UpdateLayeredWindow 失败: {:?}", r.err()));
            }
        }
    }
}

impl Handler for Preview {
    fn proc(&mut self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        unsafe {
            match msg {
                WM_NCCREATE => {
                    self.hwnd = hwnd;
                    LRESULT(1)
                }
                WM_APP_UPDATE => {
                    // wp 高低 16 位分别是目标窗口的宽/高
                    self.w = ((wp.0 >> 16) & 0xFFFF) as i32;
                    self.h = (wp.0 & 0xFFFF) as i32;
                    // lp 指向 Box<Bitmap>（已缩放好的缩略图）
                    let boxed = Box::from_raw(lp.0 as *mut Bitmap);
                    self.img = Some(*boxed);
                    self.rebuild_surface();
                    self.push();
                    crate::win32::window::log(&format!(
                        "preview WM_APP_UPDATE: size={}x{} surface={}",
                        self.w, self.h, self.surface.is_some()
                    ));
                    LRESULT(0)
                }
                WM_APP_CLOSE => {
                    // 用 destroy_later（投递到控制窗口），避免在处理自身消息时
                    // 同步销毁自己导致 Handler 被 drop 后栈帧仍持有 &mut self。
                    crate::win32::app::destroy_later(hwnd);
                    LRESULT(0)
                }
                _ => DefWindowProcW(hwnd, msg, wp, lp),
            }
        }
    }
}

/// 创建独立预览窗口。返回 HWND。
pub fn create() -> Option<HWND> {
    let p = Preview {
        hwnd: HWND::default(), w: 1, h: 1, img: None, surface: None,
    };
    let hwnd = Window::create(
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_NOACTIVATE,
        WS_POPUP,
        RECT { left: 0, top: 0, right: 1, bottom: 1 },
        None,
        Box::new(p),
        w!("ScreenCaptureLongPreview"),
    );
    if hwnd.is_invalid() {
        return None;
    }
    unsafe {
        // 关键：从所有屏幕抓取中排除（微信 SetExcludeHwnds / DisplayAffinity 机制）。
        // 这是独立小窗口，不做高频全屏更新，不会造成卡死。
        if let Err(e) = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) {
            // 设置失败时预览会出现在结果图里，必须能诊断到
            crate::win32::window::log(&format!("preview: WDA 设置失败 {:?}", e));
        }
        // 创建时全透明，避免闪一下白块
        let mut size = SIZE { cx: 1, cy: 1 };
        let mut src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8, BlendFlags: 0,
            SourceConstantAlpha: 0, AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let blank = Bitmap::new(1, 1);
        let _ = UpdateLayeredWindow(
            hwnd, None, None, Some(&mut size), Some(blank.hdc), Some(&mut src),
            COLORREF(0), Some(&blend), ULW_ALPHA,
        );
    }
    Some(hwnd)
}

/// 更新预览：把缩略图位图交给预览窗口显示。
/// img 会被 Box 后通过消息传递（窗口线程自己负责释放）。
/// pos/size 是屏幕坐标下的目标矩形。
pub fn update(hwnd: HWND, img: Bitmap, x: i32, y: i32, w: i32, h: i32) {
    if hwnd.is_invalid() || w <= 0 || h <= 0 {
        return;
    }
    let boxed = Box::into_raw(Box::new(img));
    unsafe {
        // 用全局句柄存取窗口内的尺寸：直接在消息里带结构体更稳妥，
        // 这里 WM_APP_UPDATE 的 wp 低/高位分别放 w/h。
        let wp = WPARAM(((w as usize) << 16) | (h as usize & 0xFFFF));
        let post_ok = PostMessageW(Some(hwnd), WM_APP_UPDATE, wp, LPARAM(boxed as isize)).is_ok();
        if !post_ok {
            // 投递失败（窗口已销毁/句柄陈旧）必须回收，否则每次泄漏一个位图。
            // 工具条窗口那边已有同样处理，这里补齐保持一致。
            drop(Box::from_raw(boxed));
            return;
        }
        let sp = SetWindowPos(
            hwnd, Some(HWND_TOPMOST), x, y, w, h,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        crate::win32::window::log(&format!(
            "preview update: hwnd={:?} pos=({x},{y}) size={w}x{h} post={} setpos_ok={}",
            hwnd.0, post_ok, sp.is_ok()
        ));
    }
}

/// 同步隐藏预览窗口（跨线程 SetWindowPos 立即生效）。
/// 抓首帧前调用，确保 img1 里没有预览窗口。
pub fn hide_now(hwnd: HWND) {
    if hwnd.is_invalid() {
        return;
    }
    unsafe {
        let _ = SetWindowPos(
            hwnd, None, 0, 0, 1, 1,
            windows::Win32::UI::WindowsAndMessaging::SWP_NOACTIVATE | SWP_HIDEWINDOW,
        );
    }
}

/// 请求关闭预览窗口
pub fn close(hwnd: HWND) {
    if hwnd.is_invalid() {
        return;
    }
    unsafe {
        let _ = PostMessageW(Some(hwnd), WM_APP_CLOSE, WPARAM(0), LPARAM(0));
    }
}
