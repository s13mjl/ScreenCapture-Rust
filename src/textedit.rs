//! 文本标注输入框（对应 Shape/ShapeTextContainer + ShapeTextInput）
//!
//! 用原生 EDIT 控件实现：
//! * 完整支持中文输入法（IME）、选区、光标、Ctrl+C/V、撤销
//! * 通过 WS_EX_LAYERED + LWA_COLORKEY 把背景色抠掉，视觉上与"透明输入框"一致
//! * 边框由遮罩层绘制（矢量虚线），不占用额外窗口

use std::ptr;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::geom::{Point, Rect};
use crate::win32::window::scale;

const EM_SETSEL: u32 = 0x00B1;
const EM_GETRECT: u32 = 0x00B2;
const EM_SETRECT: u32 = 0x00B3;
const EM_SETLIMITTEXT: u32 = 0x00C5;
const EM_SETMARGINS: u32 = 0x00D3;

pub const WM_APP_TEXT_DONE: u32 = 0x8000 + 0x21;
pub const WM_APP_TEXT_RESIZE: u32 = 0x8000 + 0x22;

/// 全局单例（同一时刻只有一个文本编辑框）
static mut EDIT_HWND: HWND = HWND(ptr::null_mut());
static mut OWNER_HWND: HWND = HWND(ptr::null_mut());
static mut OLD_PROC: WNDPROC = None;
static mut KEY_COLOR: u32 = 0;
static mut TEXT_COLOR: u32 = 0;
static mut CLOSING: bool = false;

pub struct TextEditor {
    pub hwnd: HWND,
    /// 容器（含 3px 边距）左上角
    pub pos: Point,
    pub w: i32,
    pub h: i32,
    pub font_px: f32,
    pub bold: bool,
    pub italic: bool,
    pub color: u32,
}

impl TextEditor {
    /// owner 用于接收 EN_CHANGE 通知（通常是遮罩窗口）
    pub fn open(
        owner: HWND,
        pos: Point,
        text: &str,
        color: u32,
        font_px: f32,
        bold: bool,
        italic: bool,
        sample_color: u32,
    ) -> Option<TextEditor> {
        unsafe {
            if CLOSING {
                CLOSING = false;
            }
            // 关闭旧实例
            if EDIT_HWND.0 != ptr::null_mut() {
                let _ = DestroyWindow(EDIT_HWND);
                EDIT_HWND = HWND(ptr::null_mut());
            }
            let hinst = windows::Win32::System::LibraryLoader::GetModuleHandleW(None)
                .unwrap_or_default();
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                windows::core::w!("EDIT"),
                &windows::core::HSTRING::from(text),
                WS_POPUP | WS_VISIBLE | WS_CLIPSIBLINGS
                    | WINDOW_STYLE(ES_MULTILINE as u32)
                    | WINDOW_STYLE(ES_NOHIDESEL as u32)
                    | WINDOW_STYLE(ES_AUTOHSCROLL as u32)
                    | WINDOW_STYLE(ES_LEFT as u32),
                0,
                0,
                10,
                10,
                Some(owner),
                None,
                Some(hinst.into()),
                None,
            )
            .ok()?;

            EDIT_HWND = hwnd;
            OWNER_HWND = owner;
            TEXT_COLOR = color;

            // 编辑框本身不上屏（几乎全透明）：文字改由遮罩层用 GDI+ 统一绘制。
            // 原因：色键透明是"全有或全无"，文字抗锯齿边缘会混入键色，斜体时
            // 尤其明显（看起来有淡灰底）；而且 EDIT 用 GDI 渲染、最终图形用
            // GDI+ 渲染，两者抗锯齿不同 → 提交前后颜色会变。
            // 注意：alpha 不能设 0 —— 分层窗口 alpha=0 时鼠标会被穿透
            // （WindowFromPoint 命中不到它），于是无法用鼠标选字/点光标。
            // 用 1（1/255 肉眼不可见）既不可见又能被鼠标命中。
            let key = sample_color & 0x00FF_FFFF;
            KEY_COLOR = key;
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 1, LWA_ALPHA);

            // 字体
            let hfont = create_font(font_px, bold, italic);
            SendMessageW(
                hwnd,
                WM_SETFONT,
                Some(WPARAM(hfont.0 as usize)),
                Some(LPARAM(1)),
            );
            SendMessageW(hwnd, EM_SETMARGINS, Some(WPARAM(0)), Some(LPARAM(0)));
            let rc = RECT {
                left: 0,
                top: 0,
                right: 4000,
                bottom: 4000,
            };
            SendMessageW(
                hwnd,
                EM_SETRECT,
                Some(WPARAM(0)),
                Some(LPARAM(&rc as *const RECT as isize)),
            );
            let _ = SendMessageW(
                hwnd,
                EM_SETSEL,
                Some(WPARAM(-1i32 as usize)),
                Some(LPARAM(-1)),
            );
            SendMessageW(
                hwnd,
                EM_SETLIMITTEXT,
                Some(WPARAM(0x7FFF_FFFF)),
                Some(LPARAM(0)),
            );

            // 子类化
            OLD_PROC = Some(std::mem::transmute::<
                isize,
                unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
            >(SetWindowLongPtrW(
                hwnd,
                GWLP_WNDPROC,
                edit_proc as *const () as usize as isize,
            )));

            let mut ed = TextEditor {
                hwnd,
                pos,
                w: 6,
                h: 6,
                font_px,
                bold,
                italic,
                color,
            };
            ed.reposition(pos);
            ed.remeasure();
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = SetFocus(Some(hwnd));
            Some(ed)
        }
    }

    /// 插入符的位置（编辑框客户区坐标）。用于在遮罩层自绘光标。
    pub fn caret_pos(&self) -> Option<Point> {
        unsafe {
            let mut p = windows::Win32::Foundation::POINT::default();
            if windows::Win32::UI::WindowsAndMessaging::GetCaretPos(&mut p).is_ok() {
                Some(Point::new(p.x, p.y))
            } else {
                None
            }
        }
    }

    pub fn container_rect(&self) -> Rect {
        Rect::new(self.pos.x, self.pos.y, self.w, self.h)
    }

    pub fn text(&self) -> String {
        unsafe {
            let len = GetWindowTextLengthW(self.hwnd);
            if len <= 0 {
                return String::new();
            }
            let mut buf = vec![0u16; (len + 1) as usize];
            let n = GetWindowTextW(self.hwnd, &mut buf);
            String::from_utf16_lossy(&buf[..n as usize])
        }
    }

    /// 重新测量文本 → 调整容器大小
    pub fn remeasure(&mut self) {
        let text = self.text();
        let s = scale();
        let (tw, th, lines) = measure_gdi(&text, self.font_px, self.bold, self.italic);
        let pad = (3.0 * s).round() as i32 * 2;
        let lh = th.max(1);
        // 宽度留余量：这里的 tw 是用 GDI 量的，而最终绘制走 GDI+（更宽）。
        // 不留余量会导致容器偏窄——末尾字符被裁、移动后清背景也不全。
        let slack = (24.0 * s).round() as i32;
        self.w = ((tw as i32).max((2.0 * s) as i32)) + pad + slack;
        self.h = lines * lh + pad;
        self.reposition(self.pos);
    }

    pub fn reposition(&self, pos: Point) {
        unsafe {
            let s = scale();
            let pad = (3.0 * s).round() as i32;
            // 给 IME 组字留足宽度：EDIT 窗口几乎全透明（alpha=1），宽度不影响显示；
            // 但输入法（TSF）的拼音组字是按 EDIT 客户区里的文字布局来画的，客户区
            // 太窄（跟着文本宽度收缩到几十像素）时拼音会按字换行 → 竖着一条。
            let cw = (self.w - pad * 2).max((360.0 * s) as i32);
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                pos.x + pad,
                pos.y + pad,
                cw,
                (self.h - pad * 2).max(1),
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            let _ = InvalidateRect(Some(self.hwnd), None, true);
        }
    }

    pub fn set_font_size(&mut self, px: f32) {
        self.font_px = px.clamp(4.0, 400.0);
        unsafe {
            let hfont = create_font(self.font_px, self.bold, self.italic);
            SendMessageW(
                self.hwnd,
                WM_SETFONT,
                Some(WPARAM(hfont.0 as usize)),
                Some(LPARAM(1)),
            );
        }
        self.remeasure();
    }

    pub fn focus(&self) {
        unsafe {
            let _ = SetFocus(Some(self.hwnd));
        }
    }

    /// 关闭（不提交）
    pub fn destroy(&mut self) {
        unsafe {
            if self.hwnd.0 != ptr::null_mut() {
                CLOSING = true;
                let _ = SetWindowLongPtrW(
                    self.hwnd,
                    GWLP_WNDPROC,
                    OLD_PROC.map(|p| p as usize as isize).unwrap_or(0),
                );
                let _ = DestroyWindow(self.hwnd);
                EDIT_HWND = HWND(ptr::null_mut());
            }
        }
    }
}

fn create_font(px: f32, bold: bool, italic: bool) -> HFONT {
    unsafe {
        let weight = if bold { FW_BOLD } else { FW_NORMAL };
        CreateFontW(
            -(px.round() as i32),
            0,
            0,
            0,
            weight.0 as i32,
            if italic { 1 } else { 0 },
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            ANTIALIASED_QUALITY,
            DEFAULT_PITCH.0 as u32 | FF_DONTCARE.0 as u32,
            windows::core::w!("Microsoft YaHei"),
        )
    }
}

/// 用 GDI 测量（与 EDIT 控件内部度量一致）：返回 (最大行宽, 行高, 行数)
fn measure_gdi(text: &str, px: f32, bold: bool, italic: bool) -> (f32, i32, i32) {
    unsafe {
        let hdc = GetDC(None);
        let hfont = create_font(px, bold, italic);
        let old = SelectObject(hdc, hfont.into());
        let mut tm = TEXTMETRICW::default();
        let _ = GetTextMetricsW(hdc, &mut tm);
        let mut maxw = 0i32;
        let mut lines = 0i32;
        for line in text.split('\n') {
            let line = line.trim_end_matches('\r');
            lines += 1;
            let w = if line.is_empty() {
                0
            } else {
                let wide: Vec<u16> = line.encode_utf16().collect();
                let mut size = SIZE::default();
                let _ = GetTextExtentPoint32W(hdc, &wide, &mut size);
                size.cx
            };
            if w > maxw {
                maxw = w;
            }
        }
        SelectObject(hdc, old);
        let _ = DeleteObject(hfont.into());
        let _ = ReleaseDC(None, hdc);
        (maxw as f32, tm.tmHeight.max(1), lines.max(1))
    }
}

unsafe extern "system" fn edit_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC => {
            let hdc = HDC(wp.0 as *mut _);
            SetBkMode(hdc, TRANSPARENT);
            SetTextColor(hdc, COLORREF(TEXT_COLOR & 0x00FF_FFFF));
            let brush = CreateSolidBrush(COLORREF(KEY_COLOR));
            return LRESULT(brush.0 as isize);
        }
        WM_KEYDOWN => {
            let vk = VIRTUAL_KEY(wp.0 as u16);
            if vk == VK_ESCAPE {
                // 转发给遮罩窗口（ESC 退出）
                if OWNER_HWND.0 != ptr::null_mut() {
                    let _ = PostMessageW(
                        Some(OWNER_HWND),
                        WM_KEYDOWN,
                        WPARAM(VK_ESCAPE.0 as usize),
                        LPARAM(0),
                    );
                }
                return LRESULT(0);
            }
            let r = call_old(hwnd, msg, wp, lp);
            notify_resize();
            return r;
        }
        WM_CHAR | WM_PASTE | WM_CUT | WM_CLEAR | WM_UNDO | WM_IME_CHAR => {
            let r = call_old(hwnd, msg, wp, lp);
            notify_resize();
            return r;
        }
        WM_IME_STARTCOMPOSITION | WM_IME_COMPOSITION | WM_IME_ENDCOMPOSITION => {
            // 输入法组字（拼音）期间也要同步一次：文字可能还没提交，
            // 但容器要跟着组字内容变宽（横向排开）。
            let r = call_old(hwnd, msg, wp, lp);
            notify_resize();
            return r;
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp.0 >> 16) & 0xFFFF) as u16 as i16;
            if OWNER_HWND.0 != ptr::null_mut() {
                let _ = PostMessageW(
                    Some(OWNER_HWND),
                    WM_APP_TEXT_RESIZE,
                    WPARAM(delta as isize as usize),
                    LPARAM(0),
                );
            }
            return LRESULT(0);
        }
        WM_KILLFOCUS => {
            if !CLOSING && OWNER_HWND.0 != ptr::null_mut() {
                let _ = PostMessageW(Some(OWNER_HWND), WM_APP_TEXT_DONE, WPARAM(0), LPARAM(0));
            }
            return LRESULT(0);
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            let _ = SetFocus(Some(hwnd));
            return call_old(hwnd, msg, wp, lp);
        }
        _ => call_old(hwnd, msg, wp, lp),
    }
}

unsafe fn notify_resize() {
    if OWNER_HWND.0 != ptr::null_mut() {
        let _ = PostMessageW(Some(OWNER_HWND), WM_APP_TEXT_RESIZE, WPARAM(0), LPARAM(1));
    }
}

unsafe fn call_old(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match OLD_PROC {
        Some(p) => CallWindowProcW(Some(p), hwnd, msg, wp, lp),
        None => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// 背景抠色键（供 owner 处理 WM_CTLCOLOR* 时使用）
static mut KEY_BRUSH: HBRUSH = HBRUSH(std::ptr::null_mut());

/// owner 处理 WM_CTLCOLOREDIT/WM_CTLCOLORSTATIC：透明背景 + 文本色
pub fn handle_ctl_color(wp: WPARAM) -> LRESULT {
    unsafe {
        let hdc = HDC(wp.0 as *mut _);
        SetBkMode(hdc, TRANSPARENT);
        SetTextColor(hdc, COLORREF(TEXT_COLOR & 0x00FF_FFFF));
        if KEY_BRUSH.0.is_null() {
            KEY_BRUSH = CreateSolidBrush(COLORREF(KEY_COLOR));
        }
        LRESULT(KEY_BRUSH.0 as isize)
    }
}

pub fn key_color() -> u32 {
    unsafe { KEY_COLOR }
}

pub fn text_color() -> u32 {
    unsafe { TEXT_COLOR }
}

pub fn editor_hwnd() -> HWND {
    unsafe { EDIT_HWND }
}

pub fn owner_hwnd() -> HWND {
    unsafe { OWNER_HWND }
}

pub fn set_owner(h: HWND) {
    unsafe {
        OWNER_HWND = h;
    }
}

const _: () = {
    let _ = PCWSTR::null;
};
