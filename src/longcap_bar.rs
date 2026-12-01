//! 长截图工具条的独立窗口。
//!
//! 复刻微信：工具栏是独立窗口，并从抓屏中排除。
//!
//! 为什么必须独立：工具条若画在主遮罩窗口的 surface 上，而选区占满整个屏幕时，
//! 工具条位置被钳制进选区内部，它的像素就会被 BitBlt 抓进结果图（右下角一块）。
//! 移到独立窗口并设 WDA_EXCLUDEFROMCAPTURE 后，无论位置如何都不会入镜。
//!
//! 交互：本窗口**自己接收**鼠标事件并转发给主窗口处理
//! （WM_MOUSEMOVE -> WM_APP_BAR_HOVER，WM_LBUTTONUP -> WM_APP_BAR_CLICK）。
//!
//! 不能用 WM_NCHITTEST 返回 HTTRANSPARENT 让事件穿透：选区铺满屏幕时
//! 工具条落在选区内，主遮罩窗口该处 alpha=0 本就鼠标穿透，若本窗口也穿透，
//! 点击会落到底层应用 → 保存按钮完全点不了。因此必须由本窗口接住再转发。
//!
//! 只在 UP 转发一次（DOWN 仅消费），避免一次点击执行两次动作。

use windows::Win32::Foundation::{
    COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Gdi::{BLENDFUNCTION, AC_SRC_ALPHA, AC_SRC_OVER};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, PostMessageW, SetWindowDisplayAffinity, SetWindowPos, UpdateLayeredWindow,
    HWND_TOPMOST, SWP_NOACTIVATE, SWP_SHOWWINDOW, ULW_ALPHA, WDA_EXCLUDEFROMCAPTURE, WM_NCCREATE,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::w;

use crate::win32::gdi::Bitmap;
use crate::win32::window::{Handler, Window};

const WM_APP_UPDATE: u32 = 0x8000 + 0x58;
const WM_APP_CLOSE: u32 = 0x8000 + 0x59;
/// 点击转发给主窗口
pub const WM_APP_BAR_CLICK: u32 = 0x8000 + 0x5A;
/// 鼠标移动转发（用于悬停高亮）
pub const WM_APP_BAR_HOVER: u32 = 0x8000 + 0x5B;
/// 右键转发（退出长截图）
pub const WM_APP_BAR_RBTN: u32 = 0x8000 + 0x5E;

struct BarWin {
    hwnd: HWND,
    owner: HWND,
    w: i32,
    h: i32,
    /// 已画好的工具条位图
    img: Option<Bitmap>,
    /// 预乘后的表面
    surface: Option<Bitmap>,
}

impl BarWin {
    fn rebuild_and_push(&mut self) {
        let Some(img) = self.img.as_ref() else {
            return;
        };
        let (w, h) = (self.w.max(1), self.h.max(1));
        let mut surface = match self.surface.take() {
            Some(s) if s.w == w && s.h == h => s,
            _ => Bitmap::new(w, h),
        };
        surface.fill(0);
        {
            let g = crate::win32::gfx::Graphics::from_bitmap(&surface);
            g.set_source_copy(false);
            g.draw_image(img, &crate::geom::Rect::new(0, 0, w, h),
                         &crate::geom::Rect::new(0, 0, img.w, img.h));
        }
        // AC_SRC_ALPHA 要求预乘
        for p in surface.pixels_mut().iter_mut() {
            let a = ((*p >> 24) & 0xFF) as u32;
            if a == 0 {
                *p = 0;
                continue;
            }
            if a == 255 {
                *p |= 0xFF00_0000;
                continue;
            }
            let r = (*p >> 16) & 0xFF;
            let gg = (*p >> 8) & 0xFF;
            let b = *p & 0xFF;
            *p = (a << 24) | ((r * a / 255) << 16) | ((gg * a / 255) << 8) | (b * a / 255);
        }
        self.surface = Some(surface);
        self.push();
    }

    fn push(&self) {
        let Some(surface) = self.surface.as_ref() else {
            return;
        };
        unsafe {
            let mut size = SIZE {
                cx: self.w.max(1),
                cy: self.h.max(1),
            };
            let mut src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let _ = UpdateLayeredWindow(
                self.hwnd, None, None, Some(&mut size), Some(surface.hdc), Some(&mut src),
                COLORREF(0), Some(&blend), ULW_ALPHA,
            );
        }
    }
}

impl Handler for BarWin {
    fn proc(&mut self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        unsafe {
            match msg {
                WM_NCCREATE => {
                    self.hwnd = hwnd;
                    LRESULT(1)
                }
                WM_APP_UPDATE => {
                    self.w = ((wp.0 >> 16) & 0xFFFF) as i32;
                    self.h = (wp.0 & 0xFFFF) as i32;
                    let boxed = Box::from_raw(lp.0 as *mut Bitmap);
                    self.img = Some(*boxed);
                    self.rebuild_and_push();
                    LRESULT(0)
                }
                // 注意：这里**不能**返回 HTTRANSPARENT。
                // 选区铺满屏幕时工具条落在选区内，主遮罩窗口该处 alpha=0 本就
                // 鼠标穿透，若本窗口也穿透，点击会落到底层应用 → 保存按钮点不了。
                // 所以由本窗口接收并转发（见下面的 MOUSEMOVE/LBUTTONDOWN/UP）。
                windows::Win32::UI::WindowsAndMessaging::WM_MOUSEMOVE => {
                    // 只转发移动：鼠标离开本窗口后主窗口会收到自己的 MOUSEMOVE
                    // 并重算悬停，不需要 WM_MOUSELEAVE。
                    let lx = (lp.0 & 0xFFFF) as i16 as i32;
                    let ly = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
                    if !self.owner.is_invalid() {
                        let _ = PostMessageW(
                            Some(self.owner),
                            WM_APP_BAR_HOVER,
                            WPARAM(lx as usize),
                            LPARAM(ly as isize),
                        );
                    }
                    LRESULT(0)
                }
                // 按下只消费不转发：只在 UP 转发一次，避免同一次点击执行两次
                // （pin() 不退出进程，转发两次会生成两个钉图窗口）。
                windows::Win32::UI::WindowsAndMessaging::WM_LBUTTONDOWN => LRESULT(0),
                windows::Win32::UI::WindowsAndMessaging::WM_RBUTTONDOWN => {
                    // 右键退出长截图：主窗口收不到（事件被本窗口接走），必须转发
                    if !self.owner.is_invalid() {
                        let _ = PostMessageW(
                            Some(self.owner),
                            WM_APP_BAR_RBTN,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                    LRESULT(0)
                }
                windows::Win32::UI::WindowsAndMessaging::WM_LBUTTONUP => {
                    let lx = (lp.0 & 0xFFFF) as i16 as i32;
                    let ly = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
                    if !self.owner.is_invalid() {
                        let _ = PostMessageW(
                            Some(self.owner),
                            WM_APP_BAR_CLICK,
                            WPARAM(lx as usize),
                            LPARAM(ly as isize),
                        );
                    }
                    LRESULT(0)
                }
                WM_APP_CLOSE => {
                    crate::win32::app::destroy_later(hwnd);
                    LRESULT(0)
                }
                _ => DefWindowProcW(hwnd, msg, wp, lp),
            }
        }
    }
}

/// 创建工具条窗口。owner 为主遮罩窗口（用于转发点击）。
pub fn create(owner: HWND) -> Option<HWND> {
    let p = BarWin {
        hwnd: HWND::default(),
        owner,
        w: 1,
        h: 1,
        img: None,
        surface: None,
    };
    let hwnd = Window::create(
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_NOACTIVATE,
        WS_POPUP,
        RECT {
            left: 0,
            top: 0,
            right: 1,
            bottom: 1,
        },
        None,
        Box::new(p),
        w!("ScreenCaptureLongBar"),
    );
    if hwnd.is_invalid() {
        return None;
    }
    unsafe {
        // 从所有抓屏中排除：这是解决"选区占满屏幕时工具条入镜"的关键。
        // 独立小窗口、低频更新，不会造成全屏窗口那样的合成开销。
        if let Err(e) = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) {
            crate::win32::window::log(&format!("bar: WDA 设置失败 {:?}", e));
        }
    }
    Some(hwnd)
}

/// 更新工具条：img 为已绘制好的工具条位图，x/y 为屏幕坐标。
pub fn update(hwnd: HWND, img: Bitmap, x: i32, y: i32, w: i32, h: i32) {
    if hwnd.is_invalid() || w <= 0 || h <= 0 {
        return;
    }
    let boxed = Box::into_raw(Box::new(img));
    unsafe {
        let wp = WPARAM(((w as usize) << 16) | (h as usize & 0xFFFF));
        let ok = PostMessageW(Some(hwnd), WM_APP_UPDATE, wp, LPARAM(boxed as isize)).is_ok();
        if !ok {
            // 投递失败要回收，否则每次更新泄漏一个位图
            drop(Box::from_raw(boxed));
            return;
        }
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            x,
            y,
            w,
            h,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
}

/// 保持工具条在最前（主窗口的置顶时钟会把主窗口提到最前，压住它）。
pub fn bring_to_front(hwnd: HWND) {
    if hwnd.is_invalid() {
        return;
    }
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            windows::Win32::UI::WindowsAndMessaging::SWP_NOMOVE
                | windows::Win32::UI::WindowsAndMessaging::SWP_NOSIZE
                | SWP_NOACTIVATE,
        );
    }
}

/// 请求关闭工具条窗口。
pub fn close(hwnd: HWND) {
    if hwnd.is_invalid() {
        return;
    }
    unsafe {
        let _ = PostMessageW(Some(hwnd), WM_APP_CLOSE, WPARAM(0), LPARAM(0));
    }
}
