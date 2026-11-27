//! 应用控制器：唯一负责"退出/销毁窗口"的隐藏窗口。
//!
//! 所有退出请求都投递到它，避免在某个窗口过程中销毁自己（悬垂借用），
//! 同时保证退出码原样返回给进程（对应 QApplication::exit(code)）。

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::win32::window::{Handler, Window};

const WM_APP_QUIT: u32 = 0x8000 + 0x50;
const WM_APP_DESTROY: u32 = 0x8000 + 0x51;

static mut CTL: HWND = HWND(std::ptr::null_mut());

struct Ctl;

impl Handler for Ctl {
    fn proc(&mut self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        unsafe {
            match msg {
                WM_APP_QUIT => {
                    let code = wp.0 as i32;
                    crate::win32::window::flush_log();
                    PostQuitMessage(code);
                    LRESULT(0)
                }
                WM_APP_DESTROY => {
                    let target = HWND(lp.0 as *mut core::ffi::c_void);
                    if target.0 != std::ptr::null_mut() {
                        let _ = DestroyWindow(target);
                    }
                    LRESULT(0)
                }
                _ => DefWindowProcW(hwnd, msg, wp, lp),
            }
        }
    }
}

pub fn init() {
    unsafe {
        if CTL.0 != std::ptr::null_mut() {
            return;
        }
        // 消息专用窗口：不显示、不占焦点
        let hwnd = Window::create(
            Default::default(),
            WS_POPUP,
            windows::Win32::Foundation::RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            },
            Some(HWND_MESSAGE),
            Box::new(Ctl),
            windows::core::w!("ScreenCaptureCtl"),
        );
        CTL = hwnd;
    }
}

/// 请求退出（等价 qApp->exit(code)）
pub fn quit(code: i32) {
    unsafe {
        if CTL.0 == std::ptr::null_mut() {
            PostQuitMessage(code);
            return;
        }
        let _ = PostMessageW(Some(CTL), WM_APP_QUIT, WPARAM(code as isize as usize), LPARAM(0));
    }
}

/// 延迟销毁某个窗口（等价 QWidget::deleteLater）
pub fn destroy_later(hwnd: HWND) {
    unsafe {
        if CTL.0 == std::ptr::null_mut() {
            let _ = DestroyWindow(hwnd);
            return;
        }
        let _ = PostMessageW(
            Some(CTL),
            WM_APP_DESTROY,
            WPARAM(0),
            LPARAM(hwnd.0 as isize),
        );
    }
}
