//! 通用工具（对应 App/Util.cpp）

use crate::app::{cmd, exit_code, lang};
use crate::geom::Rect;
use crate::win32::gdi::{self, Bitmap};
use crate::win32::gfx;
use crate::win32::window::screen_cursor_pos;

/// 保存到文件；成功返回 true
pub fn save_to_file(img: &Bitmap) -> bool {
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
        match gdi::save_file_dialog(None, crate::lang::t(lang(), "saveFile"), &file_name) {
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
    gdi::save_png(&file_path, &scaled, quality)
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
