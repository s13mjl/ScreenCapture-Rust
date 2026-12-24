//! 通用工具（对应 App/Util.cpp）

use crate::app::{cmd, exit_code, lang};
use crate::geom::Rect;
use crate::win32::gdi::{self, Bitmap};
use crate::win32::gfx;
use crate::win32::window::screen_cursor_pos;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::{IsWindow, SetForegroundWindow};

/// 保存到文件；成功返回 true。
/// `owner`：弹出"选择保存路径"对话框时的属主窗口。交互窗口（遮罩/钉图/长截图）
/// 必须传自身 HWND，不能传 None —— 本程序窗口都是 WS_EX_TOPMOST，
/// 没有属主的对话框会落在非置顶带（被置顶窗口压在下面）且不禁用属主窗口。
pub fn save_to_file(img: &Bitmap, owner: Option<HWND>) -> bool {
    let c = cmd();
    let save_path = &c.save_path;
    let quality = c.compress_quality;
    let size = c.compress_size;

    if !img.is_valid() {
        return false; // 源图无效（内存不足），不要写出损坏文件
    }
    let scaled = if size != 100 && size > 0 {
        gdi::scale_bitmap(
            img,
            img.w * size / 100,
            img.h * size / 100,
        )
    } else {
        img.clone_bitmap()
    };
    if !scaled.is_valid() {
        return false; // 缩放/克隆分配失败
    }

    if save_path.to_uppercase().ends_with(".PNG") {
        return gdi::save_png(save_path, &scaled, quality);
    }

    let file_name = format!("Img{}.png", now_stamp());
    let mut file_path;
    if save_path.is_empty() {
        // 对话框开着期间置模态标志（Drop 兜底复位，取消/出错也会复位）：
        // 防止遮罩/长截图的置顶定时器在对话框的消息循环里把对话框盖掉。
        struct ModalGuard;
        impl Drop for ModalGuard {
            fn drop(&mut self) {
                crate::app::set_modal_dialog_open(false);
            }
        }
        crate::app::set_modal_dialog_open(true);
        let _guard = ModalGuard;
        let picked = gdi::save_file_dialog(owner, crate::lang::t(lang(), "saveFile"), &file_name);
        drop(_guard);
        // 对话框关闭后把焦点还给属主（尤其点"取消"时，保证还能继续快捷键操作）
        if let Some(h) = owner {
            unsafe {
                if IsWindow(Some(h)).as_bool() {
                    let _ = SetForegroundWindow(h);
                    let _ = SetFocus(Some(h));
                }
            }
        }
        match picked {
            Some(p) => file_path = p,
            None => return false,
        }
        if !file_path.to_uppercase().ends_with(".PNG") {
            file_path.push_str(".png");
        }
    } else {
        let sep = if save_path.ends_with('\\') || save_path.ends_with('/') {
            ""
        } else {
            "\\"
        };
        file_path = format!("{}{}{}", save_path, sep, file_name);
    }
    let ok = gdi::save_png(&file_path, &scaled, quality);
    if !ok {
        crate::win32::window::log(&format!("save_png 写文件失败: {}", file_path));
    }
    ok
}

fn now_stamp() -> String {
    #[repr(C)]
    struct SystemTime {
        year: u16,
        month: u16,
        day_of_week: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        milliseconds: u16,
    }
    extern "system" {
        fn GetLocalTime(st: *mut SystemTime);
    }
    let mut st = SystemTime {
        year: 0,
        month: 0,
        day_of_week: 0,
        day: 0,
        hour: 0,
        minute: 0,
        second: 0,
        milliseconds: 0,
    };
    unsafe { GetLocalTime(&mut st) };
    format!(
        "{:04}{:02}{:02}{:02}{:02}{:02}{:03}",
        st.year, st.month, st.day, st.hour, st.minute, st.second, st.milliseconds
    )
}

/// 图像放入剪贴板（可选缩放）
pub fn img_to_clipboard(img: &Bitmap) -> bool {
    let c = cmd();
    let size = c.compress_size;
    if size != 100 && size > 0 {
        let scaled = gdi::scale_bitmap(img, img.w * size / 100, img.h * size / 100);
        return gdi::set_clipboard_image(&scaled);
    }
    gdi::set_clipboard_image(img)
}

pub fn copy_color(key: i32) {
    let p = screen_cursor_pos();
    let c = pixel_color(p.x, p.y);
    let text = match key {
        0 => {
            let (r, g, b) = gfx::rgb_of(c);
            format!("{},{},{}", r, g, b)
        }
        1 => gfx::hex_of(c),
        2 => {
            let (cy, m, y, k) = gfx::cmyk_of(c);
            format!("{},{},{},{}", cy, m, y, k)
        }
        _ => {
            format!("{},{}", p.x, p.y)
        }
    };
    gdi::set_clipboard_text(&text);
}

pub fn pixel_color(x: i32, y: i32) -> u32 {
    extern "system" {
        fn GetPixel(
            hdc: windows::Win32::Graphics::Gdi::HDC,
            x: i32,
            y: i32,
        ) -> u32;
        fn GetDC(hwnd: *mut core::ffi::c_void) -> windows::Win32::Graphics::Gdi::HDC;
        fn ReleaseDC(
            hwnd: *mut core::ffi::c_void,
            hdc: windows::Win32::Graphics::Gdi::HDC,
        ) -> i32;
    }
    unsafe {
        let hdc = GetDC(core::ptr::null_mut());
        let v = GetPixel(hdc, x, y);
        ReleaseDC(core::ptr::null_mut(), hdc);
        if v == u32::MAX {
            return 0xFF00_0000;
        }
        // COLORREF: 0x00BBGGRR
        let r = (v & 0xFF) as u8;
        let g = ((v >> 8) & 0xFF) as u8;
        let b = ((v >> 16) & 0xFF) as u8;
        gfx::rgb(r, g, b)
    }
}

/// 请求退出（对应 App::exit + QTimer::singleShot(100)）
pub fn quit(code: i32) {
    crate::win32::app::quit(code);
}

pub fn copy_color_and_exit(key: i32) {
    let p = screen_cursor_pos();
    let c = pixel_color(p.x, p.y);
    let text = match key {
        0 => {
            let (r, g, b) = gfx::rgb_of(c);
            format!("{},{},{}", r, g, b)
        }
        1 => gfx::hex_of(c),
        _ => {
            let (cy, m, y, k) = gfx::cmyk_of(c);
            format!("{},{},{},{}", cy, m, y, k)
        }
    };
    gdi::set_clipboard_text(&text);
    quit(match key {
        0 => exit_code::COPY_RGB,
        1 => exit_code::COPY_HEX,
        _ => exit_code::COPY_CMYK,
    });
}

pub fn rect_from(x: i32, y: i32, w: i32, h: i32) -> Rect {
    Rect::new(x, y, w, h)
}
