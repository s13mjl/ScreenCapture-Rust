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
use windows::Win32::UI::Input::Ime::{
    ImmGetCompositionStringW, ImmGetContext, ImmReleaseContext, GCS_COMPSTR, GCS_CURSORPOS,
    GCS_RESULTSTR,
};

const EM_SETSEL: u32 = 0x00B1;
const EM_GETRECT: u32 = 0x00B2;
const EM_SETRECT: u32 = 0x00B3;
const EM_SETLIMITTEXT: u32 = 0x00C5;
const EM_SETMARGINS: u32 = 0x00D3;
const EM_REPLACESEL: u32 = 0x00C2;
const EM_GETSEL: u32 = 0x00B0;

pub const WM_APP_TEXT_DONE: u32 = 0x8000 + 0x21;
pub const WM_APP_TEXT_RESIZE: u32 = 0x8000 + 0x22;
/// 选区/插入点变了（文字没变）→ 只需重画编辑框（自绘选区高亮/光标）
pub const WM_APP_TEXT_SEL: u32 = 0x8000 + 0x23;

/// 全局单例（同一时刻只有一个文本编辑框）
static mut EDIT_HWND: HWND = HWND(ptr::null_mut());
static mut OWNER_HWND: HWND = HWND(ptr::null_mut());
static mut OLD_PROC: WNDPROC = None;
static mut KEY_COLOR: u32 = 0;
static mut TEXT_COLOR: u32 = 0;
static mut CLOSING: bool = false;

/// 输入法组字（拼音）状态：组字串 + 组字光标（UTF-16 单元）。
/// EDIT 自己的文本里暂时没有组字串，显示时由我们插到插入点处（透明底、把后面文字顶开）。
#[derive(Clone)]
struct CompState {
    text: String,
    cursor: usize,
}

static COMP: std::sync::Mutex<Option<CompState>> = std::sync::Mutex::new(None);

/// 当前组字内容（组字串、组字光标）；无组字时返回 None
pub fn composition() -> Option<(String, usize)> {
    COMP.lock()
        .ok()
        .and_then(|g| g.as_ref().map(|c| (c.text.clone(), c.cursor)))
}

fn set_comp(text: String, cursor: usize) {
    if let Ok(mut g) = COMP.lock() {
        *g = Some(CompState { text, cursor });
    }
}

fn clear_comp() {
    if let Ok(mut g) = COMP.lock() {
        *g = None;
    }
}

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
            clear_comp();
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

    /// 插入符的位置（编辑框客户区坐标）。
    /// 注意：x 是 EDIT 控件用 GDI 字体排的，和显示用的 GDI+ 字体宽度对不上，
    /// 自绘光标不要直接用它的 x —— 用 selection() + measure_index()。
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

    /// 当前选区（UTF-16 下标，保证 start <= end）。无选区时 start == end == 插入点。
    pub fn selection(&self) -> (usize, usize) {
        unsafe {
            let mut s: u32 = 0;
            let mut e: u32 = 0;
            SendMessageW(
                self.hwnd,
                EM_GETSEL,
                Some(WPARAM(&mut s as *mut u32 as usize)),
                Some(LPARAM(&mut e as *mut u32 as isize)),
            );
            let (a, b) = (s as usize, e as usize);
            if a <= b {
                (a, b)
            } else {
                (b, a)
            }
        }
    }

    /// 显示用的 GDI+ 字体（与画布绘制文字完全同一个字体/字号）
    fn display_font(&self) -> crate::win32::gfx::Font {
        crate::win32::gfx::text_font(self.font_px, self.bold, self.italic)
    }

    /// 一行文字的高度（GDI+ 度量，自绘光标/选区按这个行高走）
    pub fn line_height_px(&self) -> f32 {
        let f = self.display_font();
        crate::win32::gfx::measure_text("Ag", &f, true).1.max(1.0)
    }

    /// 某一行前 k 个 UTF-16 单元在 GDI+ 下的显示位置（相对文字排版原点）
    ///
    /// GDI+ 的 DrawString/MeasureString 左右各带约 0.2*字号 的内边距（leading）：
    /// measure(prefix) = 2*lead + 字符推进宽度；而文字实际从 x0+lead 开始画。
    /// 所以边界 x = x0 + (measure(prefix) - lead)；k=0 时落在排版起点 lead。
    fn prefix_width(&self, line: &str, k_utf16: usize) -> f32 {
        let lead = self.font_px * 0.2;
        if line.is_empty() || k_utf16 == 0 {
            return lead;
        }
        let mut out = String::new();
        let mut n = 0usize;
        for ch in line.chars() {
            let c = ch.len_utf16();
            if n + c > k_utf16 {
                break;
            }
            out.push(ch);
            n += c;
        }
        if out.is_empty() {
            return lead;
        }
        let f = self.display_font();
        let w = crate::win32::gfx::measure_text(&out, &f, true).0;
        (w - lead).max(lead)
    }

    /// UTF-16 下标 → (行号, 该行内显示前缀宽度)，用于自绘插入光标
    pub fn measure_index(&self, idx: usize) -> (usize, f32) {
        let text = self.display_text();
        let mut cur = 0usize;
        let mut line_no = 0usize;
        let mut last_w = 0.0f32;
        for line in text.split('\n') {
            let n = line.encode_utf16().count();
            if idx <= cur + n {
                return (line_no, self.prefix_width(line, idx - cur));
            }
            last_w = self.prefix_width(line, n);
            cur += n + 1;
            line_no += 1;
        }
        (line_no.saturating_sub(1), last_w)
    }

    /// 选区高亮（逐行）：(x1, x2, 行号)，偏移相对文本绘制原点（左上）
    pub fn selection_runs(&self) -> Vec<(f32, f32, usize)> {
        let (s, e) = self.selection();
        let mut out = Vec::new();
        if s >= e {
            return out;
        }
        let text = self.display_text();
        let mut cur = 0usize;
        for (line_no, line) in text.split('\n').enumerate() {
            let n = line.encode_utf16().count();
            let a = s.max(cur);
            let b = e.min(cur + n);
            if a < b {
                let x1 = self.prefix_width(line, a - cur);
                let x2 = self.prefix_width(line, b - cur);
                out.push((x1, x2, line_no));
            }
            cur += n + 1;
        }
        out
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

    /// 显示用文本：把输入法正在组字的拼音串插到插入点处
    /// （EDIT 的文本里暂时还没有组字串；不插进去的话，画布上的文字不会给它让位）
    pub fn display_text(&self) -> String {
        let base = self.text();
        let Some((comp, _)) = composition() else {
            return base;
        };
        if comp.is_empty() {
            return base;
        }
        let (s, e) = self.selection();
        let caret_u16 = s.min(e).min(base.encode_utf16().count());
        // UTF-16 下标 → 字节边界
        let mut u = 0usize;
        let mut byte_idx = base.len();
        for (bi, ch) in base.char_indices() {
            if u >= caret_u16 {
                byte_idx = bi;
                break;
            }
            u += ch.len_utf16();
        }
        let mut out = String::with_capacity(base.len() + comp.len());
        out.push_str(&base[..byte_idx]);
        out.push_str(&comp);
        out.push_str(&base[byte_idx..]);
        out
    }

    /// 组字串在显示文本中的 (起始 UTF-16 下标, UTF-16 长度)
    pub fn composition_span(&self) -> Option<(usize, usize)> {
        let (comp, _) = composition()?;
        if comp.is_empty() {
            return None;
        }
        let (s, e) = self.selection();
        Some((s.min(e), comp.encode_utf16().count()))
    }

    /// 重新测量文本 → 调整容器大小
    pub fn remeasure(&mut self) {
        let text = self.display_text();
        let s = scale();
        let (_tw_gdi, th, lines) = measure_gdi(&text, self.font_px, self.bold, self.italic);
        let pad = (3.0 * s).round() as i32 * 2;
        let lh = th.max(1);
        // 宽度改用与显示文字一致的 GDI+ 度量：
        //   GDI+ 的左右各有约 0.2*字号 的 leading，measure = 2*lead + 字符推进；
        //   文字实际画在 x0+lead 起、到 x0+lead+advance 止 → 可见文字宽 = measure - lead。
        // 旧实现用 GDI 测量（与 GDI+ 显示宽度不一致）再加 24px slack 兜底，
        // 容器右边因此多出一截空白。
        let f = self.display_font();
        let lead = self.font_px * 0.2;
        let mut tw = 0.0f32;
        for line in text.split('\n') {
            let l = line.trim_end_matches('\r');
            if !l.is_empty() {
                let (w, _) = crate::win32::gfx::measure_text(l, &f, true);
                tw = tw.max((w - lead).max(0.0));
            }
        }
        self.w = (tw.ceil() as i32).max((2.0 * s) as i32) + pad;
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
        clear_comp();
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
        WM_IME_STARTCOMPOSITION => {
            // 开始拼音组字：若有选区，先删掉选中的文本 —— 让第一个拼音字母
            // 直接顶替选区（同普通打字会替换选区），而不是拼在选区后头。
            clear_selection_if_any(hwnd);
            // 注意：组字消息不再交回默认处理 —— 默认处理会弹出系统那层
            // “白底拼音组合窗”。组字串由我们读出来并入画布文字（透明底、
            // 把后面的字自然顶开），最终提交串自己写入 EDIT 文本。
            set_comp(String::new(), 0);
            notify_resize();
            return LRESULT(0);
        }
        WM_IME_COMPOSITION => {
            // 部分输入法在组字更新时才带着选区状态，这里再兜一次
            if (lp.0 & 0x0008) != 0 {
                clear_selection_if_any(hwnd);
            }
            commit_result_str(hwnd, lp.0);
            read_comp_from_ime(hwnd);
            notify_resize();
            return LRESULT(0);
        }
        WM_IME_ENDCOMPOSITION => {
            clear_comp();
            notify_resize();
            return LRESULT(0);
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
            let r = call_old(hwnd, msg, wp, lp);
            notify_sel();
            return r;
        }
        WM_LBUTTONUP => {
            let r = call_old(hwnd, msg, wp, lp);
            notify_sel();
            return r;
        }
        WM_MOUSEMOVE => {
            let r = call_old(hwnd, msg, wp, lp);
            // 左键按着拖选 → 通知 owner 重画选区高亮（EDIT 本体是全透明的）
            if (wp.0 & 0x0001) != 0 {
                notify_sel();
            }
            return r;
        }
        _ => call_old(hwnd, msg, wp, lp),
    }
}

/// 最终提交串（GCS_RESULTSTR）：自己写进 EDIT 文本
/// （因为组字消息不再交回默认处理，默认的“把结果串插入文本”也由这里代劳）
unsafe fn commit_result_str(hwnd: HWND, lparam: isize) {
    if ((lparam as u32) & GCS_RESULTSTR.0) == 0 {
        return;
    }
    let himc = ImmGetContext(hwnd);
    if himc.0.is_null() {
        return;
    }
    let bytes = ImmGetCompositionStringW(himc, GCS_RESULTSTR, None, 0);
    if bytes > 0 {
        let mut buf: Vec<u16> = vec![0u16; (bytes as usize) / 2];
        let got = ImmGetCompositionStringW(
            himc,
            GCS_RESULTSTR,
            Some(buf.as_mut_ptr() as *mut core::ffi::c_void),
            bytes as u32,
        );
        if got > 0 {
            let s = String::from_utf16_lossy(&buf[..(got as usize) / 2]);
            let mut w: Vec<u16> = s.encode_utf16().collect();
            w.push(0);
            let _ = SendMessageW(
                hwnd,
                EM_REPLACESEL,
                Some(WPARAM(1)),
                Some(LPARAM(w.as_ptr() as isize)),
            );
        }
    }
    let _ = ImmReleaseContext(hwnd, himc);
}

/// 从 IMM 上下文读当前组字串与组字光标（WM_IME_COMPOSITION 之后调用）
unsafe fn read_comp_from_ime(hwnd: HWND) {
    let himc = ImmGetContext(hwnd);
    if himc.0.is_null() {
        return;
    }
    let bytes = ImmGetCompositionStringW(himc, GCS_COMPSTR, None, 0);
    if bytes < 0 {
        clear_comp();
        let _ = ImmReleaseContext(hwnd, himc);
        return;
    }
    let n = (bytes as usize) / 2;
    let mut buf: Vec<u16> = vec![0u16; n];
    let got = if n > 0 {
        ImmGetCompositionStringW(
            himc,
            GCS_COMPSTR,
            Some(buf.as_mut_ptr() as *mut core::ffi::c_void),
            bytes as u32,
        )
    } else {
        0
    };
    let text = if got > 0 {
        String::from_utf16_lossy(&buf[..(got as usize) / 2])
    } else {
        String::new()
    };
    let cur = ImmGetCompositionStringW(himc, GCS_CURSORPOS, None, 0);
    let clen = text.encode_utf16().count();
    let mut cursor = if cur > 0 { (cur as u32 & 0xFFFF) as usize } else { clen };
    if cursor > clen {
        cursor = clen;
    }
    set_comp(text, cursor);
    let _ = ImmReleaseContext(hwnd, himc);
}

/// 若有选区，删除选中文本（让输入/组字直接顶替选区）
unsafe fn clear_selection_if_any(hwnd: HWND) {
    let mut s: u32 = 0;
    let mut e: u32 = 0;
    SendMessageW(
        hwnd,
        EM_GETSEL,
        Some(WPARAM(&mut s as *mut u32 as usize)),
        Some(LPARAM(&mut e as *mut u32 as isize)),
    );
    if e > s {
        let _ = SendMessageW(hwnd, WM_CLEAR, Some(WPARAM(0)), Some(LPARAM(0)));
    }
}

unsafe fn notify_resize() {
    if OWNER_HWND.0 != ptr::null_mut() {
        let _ = PostMessageW(Some(OWNER_HWND), WM_APP_TEXT_RESIZE, WPARAM(0), LPARAM(1));
    }
}

unsafe fn notify_sel() {
    if OWNER_HWND.0 != ptr::null_mut() {
        let _ = PostMessageW(Some(OWNER_HWND), WM_APP_TEXT_SEL, WPARAM(0), LPARAM(0));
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
