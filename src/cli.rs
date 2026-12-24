//! 命令行解析与分发（对应 App/App.cpp）


use windows::Win32::UI::WindowsAndMessaging::*;

use crate::app::{exit_code, Cmd};
use crate::geom::Point;
use crate::lang::Lang;
use crate::win32::gdi;
use crate::win32::window;

// ---------------------------------------------------------------- 控制台输出

static mut CONSOLE_HANDLE: isize = -1;

#[link(name = "kernel32")]
extern "system" {
    fn AttachConsole(dwprocessid: u32) -> i32;
    fn CreateFileW(
        lpfilename: *const u16,
        dwdesiredaccess: u32,
        dwsharemode: u32,
        lpsecurityattributes: *mut core::ffi::c_void,
        dwcreationdisposition: u32,
        dwflagsandattributes: u32,
        htemplatefile: *mut core::ffi::c_void,
    ) -> isize;
    fn WriteFile(
        hfile: isize,
        lpbuffer: *const u8,
        nnumberofbytestowrite: u32,
        lpnumberofbyteswritten: *mut u32,
        lpoverlapped: *mut core::ffi::c_void,
    ) -> i32;
}

fn attach_console() {
    unsafe {
        if AttachConsole(0xFFFF_FFFF) == 0 {
            return;
        }
        let name: Vec<u16> = "CONOUT$".encode_utf16().chain(std::iter::once(0)).collect();
        let h = CreateFileW(
            name.as_ptr(),
            0x4000_0000,
            0x0000_0001 | 0x0000_0002,
            core::ptr::null_mut(),
            3,
            0x80,
            core::ptr::null_mut(),
        );
        if h != -1 {
            CONSOLE_HANDLE = h;
        }
    }
}

pub fn console_print(s: &str) {
    unsafe {
        if CONSOLE_HANDLE < 0 {
            return;
        }
        let mut buf = s.as_bytes().to_vec();
        buf.push(b'\n');
        let mut written = 0u32;
        let _ = WriteFile(
            CONSOLE_HANDLE,
            buf.as_ptr(),
            buf.len() as u32,
            &mut written,
            core::ptr::null_mut(),
        );
    }
}

// ---------------------------------------------------------------- 参数

pub fn parse_args() -> Vec<(String, String)> {
    let mut out = Vec::new();
    let args: Vec<String> = std::env::args().skip(1).collect();
    for raw in args {
        let a = raw.trim().to_string();
        if !a.starts_with("--") {
            continue;
        }
        let a = &a[2..];
        let Some(pos) = a.find(':') else {
            continue;
        };
        let key = a[..pos].to_ascii_lowercase();
        let mut val = a[pos + 1..].to_string();
        if val.starts_with('"') && val.ends_with('"') && val.len() >= 2 {
            val = val[1..val.len() - 1].to_string();
        }
        out.push((key, val));
    }
    out
}

fn int_of(s: &str) -> Option<i32> {
    s.trim().parse::<i32>().ok()
}

// ---------------------------------------------------------------- 入口

pub fn run() -> i32 {
    crate::win32::window::init_dpi_awareness();
    crate::win32::window::compute_scale();
    crate::win32::window::register_class();
    crate::win32::app::init();
    crate::win32::gfx::startup();

    // 渲染自检（开发用）
    if let Ok(dir) = std::env::var("SC_RENDER_TEST") {
        crate::selftest::run(&dir);
        return 0;
    }
    // 长截图端到端测试
    if let Ok(dir) = std::env::var("SC_LONGCAP_TEST") {
        crate::selftest::longcap_e2e(&dir);
        return 0;
    }
    if let Ok(dir) = std::env::var("SC_LONGCAP_LIVE") {
        crate::selftest::longcap_live(&dir);
        return 0;
    }

    let params = parse_args();
    if !params.is_empty() {
        attach_console();
        console_print("Hello ScreenCapture");
    }

    let mut c = Cmd::new();
    let mut do_overlay = true;

    for (k, v) in &params {
        match k.as_str() {
            "lang" => {
                c.lang = if v == "en" { Lang::En } else { Lang::ZhCn };
            }
            "tool" => {
                c.tools = v.split(',').map(|s| s.to_string()).collect();
            }
            "comp" => {
                let parts: Vec<&str> = v.split(',').collect();
                if let Some(q) = parts.first() {
                    match int_of(q) {
                        Some(n) => c.compress_quality = n,
                        None => {
                            console_print("comp param error.");
                            return exit_code::PARAM_ERROR;
                        }
                    }
                }
                if parts.len() >= 2 {
                    match int_of(parts[1]) {
                        Some(n) => c.compress_size = n,
                        None => {
                            console_print("comp param error.");
                            return exit_code::PARAM_ERROR;
                        }
                    }
                }
            }
            "path" => c.save_path = v.clone(),
            _ => {}
        }
    }

    // pin 优先（与 cap 互斥）
    if let Some((_, v)) = params.iter().find(|(k, _)| k == "pin") {
        if v.starts_with("clipboard") {
            let vals: Vec<&str> = v.split(',').collect();
            let (mut x, mut y) = (100, 100);
            if vals.len() == 3 {
                x = match int_of(vals[1]) {
                    Some(n) => n,
                    None => {
                        console_print("pin clipboard param error.");
                        return exit_code::PARAM_ERROR;
                    }
                };
                y = match int_of(vals[2]) {
                    Some(n) => n,
                    None => {
                        console_print("pin clipboard param error.");
                        return exit_code::PARAM_ERROR;
                    }
                };
            }
            crate::app::set_cmd(c);
            return pin_clipboard(x, y);
        } else if v.starts_with("file") {
            let vals: Vec<&str> = v.split(',').collect();
            if vals.len() < 2 {
                console_print("pin file param error.");
                return exit_code::PARAM_ERROR;
            }
            let path = vals[1].trim_matches('"').to_string();
            let img = match gdi::load_image_file(&path) {
                Some(i) => i,
                None => {
                    console_print("Image Path error.");
                    return exit_code::PARAM_ERROR;
                }
            };
            let (mut x, mut y) = (100, 100);
            if vals.len() == 4 {
                x = match int_of(vals[2]) {
                    Some(n) => n,
                    None => {
                        console_print("pin clipboard param error.");
                        return exit_code::PARAM_ERROR;
                    }
                };
                y = match int_of(vals[3]) {
                    Some(n) => n,
                    None => {
                        console_print("pin clipboard param error.");
                        return exit_code::PARAM_ERROR;
                    }
                };
            }
            crate::app::set_cmd(c);
            if crate::pin::create(Point::new(x, y), img).is_none() {
                return exit_code::NONE;
            }
            return message_loop();
        } else if v.starts_with("area") {
            let vals: Vec<&str> = v.split(',').collect();
            if vals.len() < 5 {
                console_print("pin area param error.");
                return exit_code::PARAM_ERROR;
            }
            let mut nums = [0i32; 4];
            for i in 0..4 {
                match int_of(vals[i + 1]) {
                    Some(n) => nums[i] = n,
                    None => {
                        console_print("pin area param error.");
                        return exit_code::PARAM_ERROR;
                    }
                }
            }
            let (mut x1, mut y1) = (100, 100);
            if vals.len() == 7 {
                x1 = match int_of(vals[5]) {
                    Some(n) => n,
                    None => {
                        console_print("pin area param error.");
                        return exit_code::PARAM_ERROR;
                    }
                };
                y1 = match int_of(vals[6]) {
                    Some(n) => n,
                    None => {
                        console_print("pin area param error.");
                        return exit_code::PARAM_ERROR;
                    }
                };
            }
            let img = match gdi::capture_screen(nums[0], nums[1], nums[2], nums[3]) {
                Some(i) => i,
                None => {
                    console_print("pin area param error.");
                    return exit_code::PARAM_ERROR;
                }
            };
            crate::app::set_cmd(c);
            if crate::pin::create(Point::new(x1, y1), img).is_none() {
                return exit_code::NONE;
            }
            return message_loop();
        }
    }

    let mut cap_action: Option<String> = None;
    if let Some((_, v)) = params.iter().find(|(k, _)| k == "cap") {
        cap_action = Some(v.clone());
    }

    if let Some(cap) = cap_action {
        if cap.starts_with("area") {
            let vals: Vec<&str> = cap.split(',').collect();
            if vals.len() < 5 {
                console_print("cap area param error.");
                return exit_code::PARAM_ERROR;
            }
            let mut nums = [0i32; 4];
            for i in 0..4 {
                match int_of(vals[i + 1]) {
                    Some(n) => nums[i] = n,
                    None => {
                        console_print("cap area param error.");
                        return exit_code::PARAM_ERROR;
                    }
                }
            }
            crate::app::set_cmd(c);
            let img = match gdi::capture_screen(nums[0], nums[1], nums[2], nums[3]) {
                Some(i) => i,
                None => return exit_code::PARAM_ERROR,
            };
            if vals.len() == 6 && vals[5] == "clipboard" {
                crate::util::img_to_clipboard(&img);
                return exit_code::CLIPBOARD;
            }
            crate::util::save_to_file(&img, None);
            return exit_code::SAVE_FILE;
        } else if cap.starts_with("fullscreen") {
            let vr = window::virtual_screen();
            crate::app::set_cmd(c);
            let img = match gdi::capture_screen(
                vr.left,
                vr.top,
                vr.right - vr.left,
                vr.bottom - vr.top,
            ) {
                Some(i) => i,
                None => return exit_code::PARAM_ERROR,
            };
            let vals: Vec<&str> = cap.split(',').collect();
            if vals.len() == 2 && vals[1] == "clipboard" {
                crate::util::img_to_clipboard(&img);
                return exit_code::CLIPBOARD;
            }
            crate::util::save_to_file(&img, None);
            return exit_code::SAVE_FILE;
        } else if cap.starts_with("long") {
            crate::app::set_cmd(c);
            if crate::longcap::create().is_none() {
                return exit_code::NONE;
            }
            return message_loop();
        } else if cap.starts_with("custom") {
            let vals: Vec<&str> = cap.split(',').collect();
            c.custom_cap = if vals.len() == 2 && vals[1] == "clipboard" {
                1
            } else {
                0
            };
            do_overlay = true;
        }
    }

    if do_overlay {
        crate::app::set_cmd(c);
        if crate::overlay::create().is_some() {
            return message_loop();
        }
        return exit_code::NONE;
    }
    exit_code::NONE
}

pub fn message_loop() -> i32 {
    let mut msg = MSG::default();
    unsafe {
        loop {
            let r = GetMessageW(&mut msg, None, 0, 0);
            if r.0 == 0 || r.0 == -1 {
                break;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    msg.wParam.0 as i32
}

fn pin_clipboard(x: i32, y: i32) -> i32 {
    // 先尝试位图，再尝试文件名/路径文本
    let mut img = gdi::get_clipboard_image();
    if img.is_none() {
        // 剪贴板里的文件或文本路径
        unsafe {
            if gdi::open_clipboard(None) {
                let handle =
                    windows::Win32::System::DataExchange::GetClipboardData(13).ok(); // CF_UNICODETEXT
                let _ = windows::Win32::System::DataExchange::CloseClipboard();
                if let Some(h) = handle {
                    let p = windows::Win32::System::Memory::GlobalLock(
                        windows::Win32::Foundation::HGLOBAL(h.0),
                    );
                    if !p.is_null() {
                        let s = widestr_to_string(p as *const u16);
                        let _ = windows::Win32::System::Memory::GlobalUnlock(
                            windows::Win32::Foundation::HGLOBAL(h.0),
                        );
                        if gdi::is_image_path(&s) {
                            img = gdi::load_image_file(&s);
                        }
                    }
                }
            }
        }
    }
    match img {
        Some(i) => {
            if crate::pin::create(Point::new(x, y), i).is_none() {
                return exit_code::NONE;
            }
            message_loop()
        }
        None => {
            console_print("No image in clipboard.");
            exit_code::PARAM_ERROR
        }
    }
}

pub fn widestr_to_string(p: *const u16) -> String {
    if p.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    unsafe {
        while *p.add(len) != 0 && len < 32768 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(p, len))
    }
}


