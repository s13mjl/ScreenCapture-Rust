//! 长截图 / 滚动截图（对应 Win/WinLong.cpp + LongCapFuncs.h + WinLongTip.cpp）
//!
//! 分层窗口（UpdateLayeredWindow）保证选区下方是"实时的桌面"，
//! 目标窗口滚动时用户能实时看到。

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::app::exit_code;
use crate::geom::{Point, Rect, RectF};
use crate::lang::t;
use crate::ui::MainBar;
use crate::util;
use crate::win32::gdi::Bitmap;
use crate::win32::gfx::{self, Graphics, Pen};
use crate::win32::window::{self, scale, Cursor, Handler, Window};

const ST_START: i32 = 0;
const ST_TOOL: i32 = 2;
const ST_CAPLONG: i32 = 11;

const TIMER_STEP: usize = 10;
const TIMER_TOP: usize = 9;

/// 用户自己滚动时，由全局低级鼠标钩子把这个消息投给长截图窗口
const WM_APP_SCROLL: u32 = 0x8000 + 0x42;
/// 把独立预览窗口句柄写回 LongCap 对象
const WM_APP_SET_PREVIEW: u32 = 0x8000 + 0x57;

static mut MOUSE_HOOK: HHOOK = HHOOK(std::ptr::null_mut());
static mut HOOK_OWNER: HWND = HWND(std::ptr::null_mut());
/// 只有光标落在抓取区域内才抓帧（屏幕坐标）；避免选区外滚动也触发
static mut HOOK_AREA: RECT = RECT { left: 0, top: 0, right: 0, bottom: 0 };

/// 低级鼠标钩子：只监听滚轮，不拦截（CallNextHookEx 让滚轮继续传给目标窗口）。
/// 原版是每 360ms 用 SendInput 自动滚，但那样滚轮发给了抢占焦点的遮罩自己，
/// 目标窗口根本不滚。改成用户手动滚，遮罩不抢焦点，滚轮自然落到目标窗口。
unsafe extern "system" fn mouse_hook_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code >= 0 && wp.0 == WM_MOUSEWHEEL as usize {
        let owner = HOOK_OWNER;
        if !owner.0.is_null() && lp.0 != 0 {
            let ms = &*(lp.0 as *const MSLLHOOKSTRUCT);
            let a = HOOK_AREA;
            if ms.pt.x >= a.left && ms.pt.x < a.right && ms.pt.y >= a.top && ms.pt.y < a.bottom {
                let _ = PostMessageW(Some(owner), WM_APP_SCROLL, WPARAM(0), LPARAM(0));
            }
        }
    }
    CallNextHookEx(Some(MOUSE_HOOK), code, wp, lp)
}

fn install_scroll_hook(hwnd: HWND, area: RECT) {
    unsafe {
        HOOK_AREA = area;
    }
    unsafe {
        if !MOUSE_HOOK.0.is_null() {
            return;
        }
        HOOK_OWNER = hwnd;
        if let Ok(h) = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook_proc), None, 0) {
            MOUSE_HOOK = h;
        }
    }
}

fn uninstall_scroll_hook() {
    unsafe {
        if !MOUSE_HOOK.0.is_null() {
            let _ = UnhookWindowsHookEx(MOUSE_HOOK);
            MOUSE_HOOK = HHOOK(std::ptr::null_mut());
            HOOK_OWNER = HWND(std::ptr::null_mut());
        }
    }
}

pub struct LongCap {
    hwnd: HWND,
    ox: i32,
    oy: i32,
    w: i32,
    h: i32,
    /// 推送给分层窗口的 ARGB 缓冲（预乘）
    surface: Bitmap,
    mask: Rect,
    win_rects: Vec<Rect>,
    state: i32,
    bar: Option<MainBar>,
    cursor: Cursor,
    pos_press: Point,
    mouse_state: u32,
    tip_visible: bool,
    dragging: bool,

    // 抓取过程
    img_result: Option<Bitmap>,
    img1: Option<Bitmap>,
    area_x: i32,
    area_y: i32,
    area_w: i32,
    area_h: i32,
    target_hwnd: HWND,
    first_check: bool,
    start_y: i32,
    start_x: i32,
    end_x: i32,
    cap_started: bool,
    /// 抓帧定时器是否已在等待（节流：连续滚动时不再重置，保证每 90ms 抓一帧）
    cap_timer_pending: bool,
    /// 独立预览窗口句柄（复刻微信 update_preview：预览不在主遮罩窗口上）
    preview_hwnd: HWND,
    /// 上次推给预览窗口的结果图高度，避免每次 paint 都缩放整张长图
    preview_last_h: i32,
    /// 预览窗口是否已经定位过（工具条位置确定后定位一次）
    preview_placed: bool,
}

pub fn create() -> Option<HWND> {
    window::log("longcap::create 开始");
    let vr = window::virtual_screen();
    let w = vr.right - vr.left;
    let h = vr.bottom - vr.top;
    let mut surface = Bitmap::new(w, h);
    // 初始必须非全透明：分层窗口 alpha=0 的区域鼠标消息会穿透，
    // 否则窗口刚创建时收不到任何点击（"无法选中区域"）。
    surface.fill(gfx::argb(120, 0, 0, 0));

    let ov = LongCap {
        hwnd: HWND::default(),
        ox: vr.left,
        oy: vr.top,
        w,
        h,
        surface,
        mask: Rect::ZERO,
        win_rects: Vec::new(),
        state: ST_START,
        bar: None,
        cursor: Cursor::Cross,
        pos_press: Point::new(0, 0),
        mouse_state: 0,
        tip_visible: false,
        dragging: false,
        img_result: None,
        img1: None,
        area_x: 0,
        area_y: 0,
        area_w: 0,
        area_h: 0,
        target_hwnd: HWND::default(),
        first_check: true,
        start_y: -1,
        start_x: 999999,
        end_x: -1,
        cap_started: false,
        cap_timer_pending: false,
        preview_hwnd: HWND::default(),
        preview_last_h: -1,
        preview_placed: false,
    };
    let hwnd = Window::create(
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_NOACTIVATE,
        WS_POPUP,
        RECT {
            left: vr.left,
            top: vr.top,
            right: vr.right,
            bottom: vr.bottom,
        },
        None,
        Box::new(ov),
        windows::core::w!("ScreenCaptureLong"),
    );
    if hwnd.is_invalid() {
        return None;
    }
    // 复刻微信 SpliceWorker::update_preview：预览用独立窗口，
    // 该窗口设 WDA_EXCLUDEFROMCAPTURE（排除自身 HWND），不会进结果图
    let preview_hwnd = crate::longcap_preview::create().unwrap_or_default();
    // Window::create 把 handler 存在窗口UserData，这里用消息异步把句柄写回主窗口对象
    unsafe {
        let _ = PostMessageW(Some(hwnd), WM_APP_SET_PREVIEW, WPARAM(0), LPARAM(preview_hwnd.0 as isize));
    }
    window::log(&format!("longcap 窗口创建 hwnd={:?} {}x{} preview={:?}", hwnd.0, w, h, preview_hwnd.0));
    unsafe {
        let _ = PostMessageW(Some(hwnd), window::WM_APP_INIT, WPARAM(0), LPARAM(0));
    }
    Some(hwnd)
}

impl LongCap {
    fn invalidate_all(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn invalidate_rect_screen(&self, r: Rect) {
        if r.is_empty() {
            return;
        }
        // bar 的坐标是窗口局部坐标；分层窗口铺满虚拟屏，ox/oy 即原点
        let _ = (r, self.ox, self.oy);
        unsafe {
            let rc = RECT {
                left: r.x,
                top: r.y,
                right: r.x + r.w,
                bottom: r.y + r.h,
            };
            let _ = InvalidateRect(Some(self.hwnd), Some(&rc), false);
        }
    }

    fn paint(&mut self) {
        let s = scale();
        // 1) 清空
        self.surface.fill(0);
        // 2) 选区外变暗
        let m = self.mask;
        let dark = gfx::argb(120, 0, 0, 0);
        if m.is_empty() {
            self.surface_fill(0, 0, self.w, self.h, dark);
        } else {
            // 上
            self.surface_fill(0, 0, self.w, m.y, dark);
            // 下
            self.surface_fill(0, m.y + m.h, self.w, self.h - (m.y + m.h), dark);
            // 左
            self.surface_fill(0, m.y, m.x, m.h, dark);
            // 右
            self.surface_fill(m.x + m.w, m.y, self.w - (m.x + m.w), m.h, dark);
            // 选区内：
            //  * 尚未开始抓取 → alpha=1（几乎完全透明，但能接收鼠标点击，
            //    否则用户点选区内的"开始"位置会穿透到下层窗口）
            //  * 已经开始抓取 → alpha=0（完全穿透，让滚轮落到目标窗口）
            let inner_alpha = if self.cap_started { 0 } else { 1 };
            self.surface_fill(m.x, m.y, m.w, m.h, gfx::argb(inner_alpha, 0, 0, 0));
        }

        {
            let g = Graphics::from_bitmap(&self.surface);
            g.set_source_copy(false);
            if !m.is_empty() {
                let pen = Pen::new(0xFF16_76FF, 1.5 * s);
                g.draw_rect_i(&pen, &m);
                // 尺寸文字
                let text = format!(
                    "X:{} Y:{} R:{} B:{} W:{} H:{}",
                    m.x, m.y, m.right(), m.bottom(), m.w, m.h
                );
                let font = gfx::text_font(10.0 * s, false, false);
                let (tw, _) = gfx::measure_text(&text, &font, true);
                let r = if m.y - (25.0 * s) as i32 >= 0 {
                    Rect::new(m.x, m.y - (25.0 * s) as i32, tw as i32 + (14.0 * s) as i32, (22.0 * s) as i32)
                } else {
                    Rect::new(m.x + (2.0 * s) as i32, m.y + (2.0 * s) as i32, tw as i32 + (14.0 * s) as i32, (22.0 * s) as i32)
                };
                g.fill_rect(gfx::argb(120, 0, 0, 0), &r);
                let p2 = Pen::new(0xFFFF_FFFF, 1.0 * s);
                g.draw_rect_i(&p2, &r);
                g.draw_text(&text, &font, 0xFFFF_FFFF, &r.to_rectf(), 1, 1, true);
            }

            // 结果缩略图：复刻微信 SpliceWorker::update_preview —— 画在独立窗口，
            // 不在主遮罩窗口的 surface 上。主窗口是 BitBlt 抓得到的分层窗口，
            // 预览画在这里会进结果图；独立窗口设了 WDA_EXCLUDEFROMCAPTURE，
            // 从机制上排除，不需要任何抹除/恢复时序技巧。
            let preview_changed = self.img_result.as_ref()
                .map(|r| r.h != self.preview_last_h).unwrap_or(false);
            if self.bar.is_some() && !self.preview_hwnd.is_invalid()
                && (preview_changed || !self.preview_placed) {
                if let Some(res) = self.img_result.as_ref() {
                    let bar = self.bar.as_ref().unwrap();
                    let max_w = bar.w.max(1) as f32;
                    let max_h = ((self.h as f32) * 0.45).max(80.0);
                    let k = (max_w / res.w.max(1) as f32).min(max_h / res.h.max(1) as f32);
                    let tw = (res.w as f32 * k).round().max(1.0) as i32;
                    let th = (res.h as f32 * k).round().max(1.0) as i32;

                    // 优先放工具条正上方，空间不够放下方，再钳制到屏幕内
                    let gap = (3.0 * s) as i32;
                    let mut tx = bar.x + (bar.w - tw) / 2;
                    let mut ty = bar.y - th - gap;
                    if ty < 0 {
                        ty = bar.y + bar.h + gap;
                    }
                    tx = tx.clamp(0, (self.w - tw).max(0));
                    ty = ty.clamp(0, (self.h - th).max(0));

                    // 缩放好缩略图交给独立预览窗口（窗口自己画边框）
                    let scaled = crate::win32::gdi::scale_bitmap(res, tw, th);
                    crate::longcap_preview::update(
                        self.preview_hwnd, scaled,
                        tx + self.ox, ty + self.oy, tw, th,
                    );
                    self.preview_last_h = res.h;
                    self.preview_placed = true;
                }
            }

            // "开始" 圆形提示
            if self.tip_visible {
                let p = window::screen_cursor_pos();
                let cx = p.x - self.ox;
                let cy = p.y - self.oy;
                let d = (60.0 * s) as i32;
                g.fill_ellipse(
                    gfx::argb(120, 0, 0, 0),
                    &RectF::new((cx - d / 2) as f32, (cy - d / 2) as f32, d as f32, d as f32),
                );
                let font = gfx::text_font(16.0 * s, false, false);
                g.draw_text(
                    t(crate::app::lang(), "start"),
                    &font,
                    0xFFFF_FFFF,
                    &RectF::new(
                        (cx - d / 2) as f32,
                        (cy - d / 2) as f32,
                        d as f32,
                        d as f32,
                    ),
                    1,
                    1,
                    true,
                );
            }

            if let Some(bar) = self.bar.as_ref() {
                bar.paint(&g, Point::new(0, 0));
            }
        }

        // 推送到分层窗口（DIB 直接作为表面，无需再分配兼容位图）
        unsafe {
            let mut size = SIZE {
                cx: self.w,
                cy: self.h,
            };
            let mut src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let r = UpdateLayeredWindow(
                self.hwnd,
                None,
                None,
                Some(&mut size),
                Some(self.surface.hdc),
                Some(&mut src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            if r.is_err() {
                window::log(&format!("UpdateLayeredWindow 失败 {:?}", r.err()));
            }
        }
    }

    fn surface_fill(&mut self, x: i32, y: i32, w: i32, h: i32, color: u32) {
        if w <= 0 || h <= 0 {
            return;
        }
        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = (x + w).min(self.w);
        let y1 = (y + h).min(self.h);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let px = self.surface.pixels_mut();
        for yy in y0..y1 {
            let base = (yy * self.w) as usize;
            for xx in x0..x1 {
                px[base + xx as usize] = color;
            }
        }
    }

    // -------------------------------------------------------- 选区

    fn mask_press(&mut self, x: i32, y: i32) {
        self.pos_press = Point::new(x, y);
        self.change_rect_mask(x, y);
    }

    fn mask_drag(&mut self, x: i32, y: i32) {
        if self.state == ST_START {
            if x == self.pos_press.x && y == self.pos_press.y {
                return;
            }
            self.mask.set_coords(self.pos_press.x, self.pos_press.y, x, y);
            self.invalidate_all();
        } else if self.state == ST_TOOL {
            if self.mouse_state == 0 {
                self.move_mask_rect(x, y);
            } else {
                self.change_rect_mask(x, y);
            }
            self.invalidate_all();
        }
    }

    fn mask_move(&mut self, x: i32, y: i32) {
        if self.state == ST_START {
            for r in &self.win_rects {
                if r.contains(Point::new(x, y)) {
                    if self.mask == *r {
                        return;
                    }
                    self.mask = *r;
                    self.invalidate_all();
                    return;
                }
            }
        } else if self.state <= ST_TOOL {
            self.change_mouse_state(x, y);
        }
    }

    fn move_mask_rect(&mut self, x: i32, y: i32) {
        let span = Point::new(x - self.pos_press.x, y - self.pos_press.y);
        self.pos_press = Point::new(x, y);
        let mut tx = self.mask.x + span.x;
        let mut ty = self.mask.y + span.y;
        if tx < 0 {
            tx = 0;
        }
        if ty < 0 {
            ty = 0;
        }
        if tx + self.mask.w > self.w {
            tx = self.w - self.mask.w;
        }
        if ty + self.mask.h > self.h {
            ty = self.h - self.mask.h;
        }
        self.mask.x = tx;
        self.mask.y = ty;
    }

    fn change_rect_mask(&mut self, x: i32, y: i32) {
        match self.mouse_state {
            1 => self.mask.set_coords(x, y, self.mask.right(), self.mask.bottom()),
            2 => self.mask.set_coords(self.mask.x, y, self.mask.right(), self.mask.bottom()),
            3 => self.mask.set_coords(self.mask.x, y, x, self.mask.bottom()),
            4 => self.mask.set_coords(self.mask.x, self.mask.y, x, self.mask.bottom()),
            5 => self.mask.set_coords(self.mask.x, self.mask.y, x, y),
            6 => self.mask.set_coords(self.mask.x, self.mask.y, self.mask.right(), y),
            7 => self.mask.set_coords(x, self.mask.y, self.mask.right(), y),
            8 => self.mask.set_coords(x, self.mask.y, self.mask.right(), self.mask.bottom()),
            _ => {}
        }
    }

    fn change_mouse_state(&mut self, x: i32, y: i32) {
        let l = self.mask.left();
        let t = self.mask.top();
        let r = self.mask.right();
        let b = self.mask.bottom();
        let (cur, st) = if x > l + 1 && y > t + 1 && x < r - 1 && y < b - 1 {
            (Cursor::SizeAll, 0)
        } else if x <= l && y <= t {
            (Cursor::SizeFDiag, 1)
        } else if x >= l && x <= r && y <= t {
            (Cursor::SizeVer, 2)
        } else if x >= r && y <= t {
            (Cursor::SizeBDiag, 3)
        } else if x >= r && y >= t && y <= b {
            (Cursor::SizeHor, 4)
        } else if x >= r && y >= b {
            (Cursor::SizeFDiag, 5)
        } else if x >= l && x <= r && y >= b {
            (Cursor::SizeVer, 6)
        } else if x <= l && y >= b {
            (Cursor::SizeBDiag, 7)
        } else {
            (Cursor::SizeHor, 8)
        };
        self.mouse_state = st;
        self.cursor = cur;
    }

    fn init_win_rects(&mut self) {
        self.win_rects.clear();
        unsafe extern "system" fn cb(hwnd: HWND, lp: LPARAM) -> windows::core::BOOL {
            unsafe {
                if hwnd.0.is_null() || !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                    return true.into();
                }
                if GetWindowTextLengthW(hwnd) < 1 {
                    return true.into();
                }
                let mut rc = RECT::default();
                let ok = windows::Win32::Graphics::Dwm::DwmGetWindowAttribute(
                    hwnd,
                    windows::Win32::Graphics::Dwm::DWMWA_EXTENDED_FRAME_BOUNDS,
                    &mut rc as *mut _ as *mut core::ffi::c_void,
                    std::mem::size_of::<RECT>() as u32,
                );
                if ok.is_err() {
                    let _ = GetWindowRect(hwnd, &mut rc);
                }
                if rc.right - rc.left <= 6 || rc.bottom - rc.top <= 6 {
                    return true.into();
                }
                let ov = &mut *(lp.0 as *mut LongCap);
                let l = (rc.left - ov.ox).max(0);
                let t = (rc.top - ov.oy).max(0);
                let r = (rc.right - ov.ox).min(ov.w);
                let b = (rc.bottom - ov.oy).min(ov.h);
                if r > l && b > t {
                    ov.win_rects.push(Rect::new(l, t, r - l, b - t));
                }
                true.into()
            }
        }
        unsafe {
            let _ = EnumWindows(Some(cb), LPARAM(self as *mut LongCap as isize));
        }
    }

    // -------------------------------------------------------- 抓取

    fn init_tool(&mut self) {
        if self.bar.is_some() {
            return;
        }
        let mut bar = MainBar::new_long();
        let s = scale();
        let m = self.mask;
        let bw = bar.w;
        let bh = bar.h;
        let gap = (4.0 * s) as i32;

        // 坐标是窗口局部坐标（窗口铺满虚拟屏，原点 ox/oy）
        // 优先放选区右下外侧，其次左下外侧；都放不下就贴屏幕内边缘。
        // 原实现直接用 br.x+4 / mask.left()-bw-4，选区贴边时会算出负坐标或超出屏幕，
        // 导致"工具条看不到"。
        let sw = self.w;
        let sh = self.h;
        let min_x = 0;
        let min_y = 0;
        let max_x = (sw - bw).max(0);
        let max_y = (sh - bh).max(0);

        let mut bx = m.right() + gap;
        let mut by = m.bottom() - bh;
        if bx + bw > sw || by < min_y || by > max_y {
            // 试左下
            bx = m.x - bw - gap;
            by = m.bottom() - bh;
        }
        if bx < min_x || bx > max_x || by < min_y || by > max_y {
            // 选区几乎铺满：贴到虚拟屏右下角内侧
            bx = max_x - gap;
            by = max_y - gap;
        }
        bar.x = bx.clamp(min_x, max_x);
        bar.y = by.clamp(min_y, max_y);
        let _ = s;
        self.bar = Some(bar);
    }

    fn init_area(&mut self) {
        let tl = self.mask.top_left();
        let br = self.mask.bottom_right();
        self.area_x = tl.x + self.ox + 2;
        self.area_y = tl.y + self.oy + 2;
        self.area_w = (br.x - tl.x - 2).max(1);
        self.area_h = (br.y - tl.y - 2).max(1);
    }

    fn start_cap(&mut self) {
        // 先关掉独立预览窗口并重置缓存：抓首帧时画面里绝不能有预览窗口，
        // 否则 img1 里混入预览、后续帧没有 → 差异检测把预览出现当成滚动，
        // first_y 落到底部、g1 高度不足 → y 恒 0 → 只截第一帧。
        crate::longcap_preview::hide_now(self.preview_hwnd);
        self.preview_last_h = -1;
        self.preview_placed = false;
        // 清空上一轮的结果图：否则下面的 paint() 会把旧预览显示出来，
        // 混进即将抓取的 img1 → 首帧污染 → 长截图失效。
        self.img_result = None;

        // 先置标志再重绘：选区变成完全穿透，让滚轮落到目标窗口
        self.cap_started = true;
        self.paint();

        self.init_area();
        self.img1 = crate::win32::gdi::capture_screen(
            self.area_x,
            self.area_y,
            self.area_w,
            self.area_h,
        );
        self.img_result = self.img1.as_ref().map(|b| b.clone_bitmap());

        // 手动滚动模式：不抢焦点、不自动发滚轮，只安装全局钩子监听用户滚轮。
        // 焦点留给目标窗口，用户滚哪里就滚哪个窗口。
        self.first_check = true;
        let hook_area = RECT {
            left: self.area_x,
            top: self.area_y,
            right: self.area_x + self.area_w,
            bottom: self.area_y + self.area_h,
        };
        install_scroll_hook(self.hwnd, hook_area);
        self.invalidate_all();
    }

    #[allow(dead_code)]
    fn stop_cap(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_STEP);
            let _ = KillTimer(Some(self.hwnd), TIMER_STEP + 1);
        }
        uninstall_scroll_hook();
        self.invalidate_all();
    }

    fn cap_step(&mut self) {
        window::log("cap_step: enter");
        let Some(img1) = self.img1.as_ref() else {
            window::log("cap_step: no img1 -> return");
            return;
        };
        let Some(img2) =
            crate::win32::gdi::capture_screen(self.area_x, self.area_y, self.area_w, self.area_h)
        else {
            return;
        };
        if self.first_check {
            // 注意：不能在失败前就把 first_check 置 false。
            // 若这一帧恰好没差异(例如 90ms 定时器抓到滚动尚未发生的瞬间)，
            // 提前置 false 会让 start_x/start_y/end_x 永远停留在初始值，
            // 后续每帧 grayscale_region 都失败 -> 结果永远只有第一帧。
            // 只有成功定位差异区后才置 false。
            let mut first_y = -1;
            let mut min_x = i32::MAX;
            let mut max_x = -1;
            let p1 = img1.pixels();
            let p2 = img2.pixels();
            let w = img1.w;
            // 逐行/逐列差异计数。硬证据：原版用"第一个差异像素"定 start_y，
            // 固定标题栏里只要有一个动态像素(时钟/光标)，start_y 就被拉到
            // 顶部，固定栏被当成滚动内容每帧重贴 → "固定界面重复"。
            let mut row_diff = vec![0usize; img1.h as usize];
            let mut col_diff = vec![0usize; w as usize];
            for y in 0..img1.h as usize {
                let row = y * w as usize;
                for x in 0..w as usize {
                    if p1[row + x] != p2[row + x] {
                        row_diff[y] += 1;
                        col_diff[x] += 1;
                    }
                }
            }
            // start_y: 第一行"大部分像素都变了"的行（滚动内容起始）。
            // 阈值 30% 行宽：正常滚动行几乎整行变化，单个动态像素远达不到。
            let row_th = (w as usize * 30 / 100).max(1);
            for y in 0..img1.h as usize {
                if row_diff[y] >= row_th {
                    first_y = y as i32;
                    break;
                }
            }
            // 差异列区间：差异像素最多的连续列，用于匹配时避开固定列
            let peak = col_diff.iter().copied().max().unwrap_or(0);
            let col_th = (peak / 3).max(1);
            for (x, &c) in col_diff.iter().enumerate() {
                if c >= col_th {
                    if (x as i32) < min_x { min_x = x as i32; }
                    if (x as i32) > max_x { max_x = x as i32; }
                }
            }
            if first_y == -1 || max_x < 0 {
                window::log(&format!("cap_step: first_check no diff (first_y={first_y}, max_x={max_x}) -> return"));
                return;
            }
            window::log(&format!("cap_step: first_check OK start_y={first_y} x=[{min_x},{max_x}]"));
            self.start_y = first_y;
            self.start_x = min_x;
            self.end_x = max_x;
            self.first_check = false; // 成功定位差异区，后续帧沿用
        }
        let sy = self.start_y.max(0) as u32;
        let sx = self.start_x.max(0) as u32;
        let sw = ((self.end_x - self.start_x + 1).max(1)) as u32;
        let strip_h = 160.min(img2.h - self.start_y).max(1) as u32;

        // img11: img1 从 start_y 到底；img22: img2 的 start_y 起 160 行
        let (g1, g2) = match (
            grayscale_region(img1, sx, sy, sw, (img1.h - self.start_y) as u32),
            grayscale_region(&img2, sx, sy, sw, strip_h),
        ) {
            (Some(a), Some(b)) => (a, b),
            _ => return,
        };
        let y = find_most_similar(&g1, sw as i32, &g2, sw as i32, strip_h as i32);
        window::log(&format!("cap_step: match y={y} g1={}x{} g2={}x{}", g1.len()/(sw as usize), sw, g2.len()/(sw as usize), sw));
        if y == 0 {
            // 没有新内容：不拼接，但必须把 img1 更新为当前帧。
            // 否则 img1 永远停在旧帧，后续真实滚动时匹配的是陈旧画面，
            // 可能一直算出 y=0 → 长截图永远只有第一帧。
            self.img1 = Some(img2);
            return;
        }
        // 恢复原版 WinLong.cpp 的覆盖式拼接（硬证据）：
        //   img3 = img2.copy(0, startY, img2.width(), img2.height()-startY)
        //   drawImage(0, paintStart, img3)
        // 覆盖式每帧用最新帧重画结果图尾部约 (H-y-startY) 行，
        // 能自愈 y 的小误差；上一版改成"只追加 y 行不覆盖"后失去自愈能力，
        // 一旦某帧 y 偏一点就永久错位并逐帧累积（用户截图的上下+左右错位）。
        // 固定区域不重复由 start_y（行差异率，已排除固定栏）保证，
        // 不再依赖"不覆盖"这个手段。
        let result = self.img_result.as_ref().unwrap();
        let paint_start = result.h - (img1.h - y - self.start_y);
        if paint_start < 0 || paint_start > result.h {
            return;
        }
        // 微信 max_height 封顶（原版 20000 行）
        const MAX_HEIGHT: i32 = 20000;
        if paint_start + (img2.h - self.start_y) > MAX_HEIGHT {
            return;
        }
        let new_h = paint_start + (img2.h - self.start_y);
        let mut new_img = Bitmap::new(result.w, new_h);
        result.blit_to(new_img.hdc, 0, 0, &Rect::new(0, 0, result.w, result.h));

        // 硬证据1（截图像素分析）：左侧固定栏图案每 120px 重复一次 —— 正是
        // 每次滚动量。硬证据2（代码）：原版 drawImage 覆盖整幅宽度 img2.w，
        // 固定列(start_x 之外)每帧被重贴。start_x/end_x 只用于匹配、没用于粘贴。
        // 修复：覆盖粘贴只贴差异列区间 [start_x, end_x]；固定列保持首帧那份，
        // 新增行的固定列区域用页面背景色填充（不能是 Bitmap::new 的黑色）。
        let sx = self.start_x.max(0) as usize;
        let ex = (self.end_x.max(0) as usize).min(img2.w as usize - 1);
        if sx >= ex {
            return;
        }
        // 背景色：必须从"内容区"(差异列区间内)取样，绝不能用 img1[0]。
        // 硬证据：上一版用 img1[0]=选区左上角，Bing 页面那里恰好是浏览器
        // 灰色边框 RGB(228,228,229)；把它铺满新增行固定列 → 用户看到的
        // "灰色边框一长串"。内容区背景(差异列顶部)才是白底。
        let bg = {
            let p1 = img1.pixels();
            // 在差异列区间顶部一行取"众数"颜色 = 页面背景。
            // 单个采样点可能落在文字/图标上(截图中 x=280 处是灰 229)，
            // 众数才是可靠的白底(255,255,255)。
            use std::collections::HashMap;
            let mut counts: HashMap<u32, usize> = HashMap::new();
            for x in sx..=ex.min(img1.w as usize - 1) {
                *counts.entry(p1[x]).or_insert(0) += 1;
            }
            counts.into_iter().max_by_key(|(_, n)| *n)
                .map(|(c, _)| c)
                .unwrap_or(0xFFFF_FFFF)
                | 0xFF00_0000
        };
        // 新增行(结果图 result.h 以下)的固定列区域填背景色
        {
            let dst = new_img.pixels_mut();
            let w = result.w as usize;
            for row in result.h as usize..new_h as usize {
                let base = row * w;
                for x in 0..w {
                    if x < sx || x > ex {
                        dst[base + x] = bg;
                    }
                }
            }
        }
        // 只贴差异列区间：覆盖式(自愈错位) + 避开固定列(不重复)
        let src = Rect::new(sx as i32, self.start_y, (ex - sx + 1) as i32, img2.h - self.start_y);
        img2.blit_to(new_img.hdc, sx as i32, paint_start, &src);
        self.img1 = Some(img2);
        window::log(&format!("cap_step: STITCHED y={y} paint_start={paint_start} result {} -> {}", result.h, new_h));
        self.img_result = Some(new_img);
        self.invalidate_all();
    }

    fn save_clipboard(&mut self) {
        crate::longcap_preview::close(self.preview_hwnd);
        uninstall_scroll_hook();
        if let Some(img) = self.img_result.as_ref() {
            util::img_to_clipboard(img);
            crate::win32::app::quit(exit_code::CLIPBOARD);
        }
    }

    fn save_file(&mut self) {
        crate::longcap_preview::close(self.preview_hwnd);
        uninstall_scroll_hook();
        if let Some(img) = self.img_result.as_ref() {
            if util::save_to_file(img) {
                crate::win32::app::quit(exit_code::SAVE_FILE);
            }
        }
    }

    fn pin(&mut self) {
        crate::longcap_preview::close(self.preview_hwnd);
        uninstall_scroll_hook();
        let Some(img) = self.img_result.as_ref() else {
            return;
        };
        let pm = window::primary_monitor();
        let iw = img.w;
        let ih = img.h;
        let x = pm.work.left + (pm.work.right - pm.work.left - iw) / 2;
        let y = pm.work.top + (pm.work.bottom - pm.work.top - ih) / 2;
        crate::pin::create(Point::new(x, y), img.clone_bitmap());
        unsafe {
            let _ = PostMessageW(Some(self.hwnd), crate::pin::WM_APP_OVERLAY_DESTROY, WPARAM(0), LPARAM(0));
        }
    }
}

fn grayscale_region(
    bmp: &Bitmap,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
) -> Option<Vec<u8>> {
    if x >= bmp.w as u32 || y >= bmp.h as u32 {
        return None;
    }
    let w = w.min(bmp.w as u32 - x);
    let h = h.min(bmp.h as u32 - y);
    if w == 0 || h == 0 {
        return None;
    }
    let mut out = vec![0u8; (w * h) as usize];
    let px = bmp.pixels();
    for row in 0..h {
        let src = ((y + row) * bmp.w as u32 + x) as usize;
        let dst = (row * w) as usize;
        for col in 0..w as usize {
            let p = px[src + col];
            let r = (p >> 16) & 0xFF;
            let g = (p >> 8) & 0xFF;
            let b = p & 0xFF;
            out[dst + col] = ((r * 299 + g * 587 + b * 114) / 1000) as u8;
        }
    }
    Some(out)
}

/// 复刻微信 splice：计算追加区。
/// prev/cur 是相邻两帧的灰度行数据（宽 w），d 是 get_offset 求得的滚动量。
/// 返回 (源起始行, 追加行数)。追加区就是 cur 的底部 d 行 —— 真正新滚入的内容。
/// 微信语义：只追加 offset 行，不覆盖旧内容；位移为0的固定区由调用方去重。
fn wechat_append_rows(cur_h: i32, offset: i32) -> (i32, i32) {
    let d = offset.max(0).min(cur_h);
    (cur_h - d, d)
}

/// 在 g1 中找出与 g2 最相似的起始行（SSD 最小），多线程
fn find_most_similar(g1: &[u8], w: i32, g2: &[u8], _w2: i32, block_h: i32) -> i32 {
    let h1 = (g1.len() as i32) / w;
    let search = h1 - block_h + 1;
    if search <= 0 {
        return 0;
    }
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .min(16);
    let chunk = (search as usize + threads - 1) / threads;
    let w_usize = w as usize;
    let bh = block_h as usize;

    let mut results: Vec<(i32, u64)> = Vec::new();
    std::thread::scope(|sc| {
        let mut handles = Vec::new();
        for t in 0..threads {
            let start = (t * chunk) as i32;
            if start >= search {
                break;
            }
            let end = ((start as usize + chunk).min(search as usize)) as i32;
            let g1r = &g1;
            let g2r = &g2;
            handles.push(sc.spawn(move || {
                let mut best_y = start;
                let mut best = u64::MAX;
                for y in start..end {
                    let mut err: u64 = 0;
                    let base = y as usize * w_usize;
                    for row in 0..bh {
                        let r1 = base + row * w_usize;
                        let r2 = row * w_usize;
                        let a = &g1r[r1..r1 + w_usize];
                        let b = &g2r[r2..r2 + w_usize];
                        for i in 0..w_usize {
                            let d = a[i] as i32 - b[i] as i32;
                            err += (d * d) as u64;
                        }
                        if err > best {
                            break;
                        }
                    }
                    if err < best {
                        best = err;
                        best_y = y;
                    }
                }
                (best_y, best)
            }));
        }
        for h in handles {
            if let Ok(r) = h.join() {
                results.push(r);
            }
        }
    });
    results
        .into_iter()
        .min_by_key(|(_, e)| *e)
        .map(|(y, _)| y)
        .unwrap_or(0)
}

impl Handler for LongCap {
    fn proc(&mut self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        unsafe {
            match msg {
                WM_NCCREATE => {
                    self.hwnd = hwnd;
                    LRESULT(1)
                }
                WM_ERASEBKGND => LRESULT(1),
                WM_PAINT => {
                    let mut ps = PAINTSTRUCT::default();
                    let _ = BeginPaint(hwnd, &mut ps);
                    let _ = EndPaint(hwnd, &ps);
                    let _ = ValidateRect(Some(hwnd), None);
                    self.paint();
                    LRESULT(0)
                }
                WM_MOUSEMOVE => {
                    let x = (lp.0 & 0xFFFF) as i16 as i32;
                    let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
                    if self.dragging {
                        if self.state <= ST_TOOL {
                            self.mask_drag(x, y);
                        }
                        return LRESULT(0);
                    }
                    // 工具条按钮悬停反馈（与普通截图一致：悬停时底色变 HOVER_BG、光标变手型）
                    if self.bar.is_some() {
                        let idx = self.bar.as_ref().unwrap().item_at(x, y, Point::new(0, 0));
                        let changed = self.bar.as_ref().unwrap().hover != idx;
                        if changed {
                            if let Some(bar) = self.bar.as_mut() {
                                bar.hover = idx;
                            }
                            if let Some(bar) = self.bar.as_ref() {
                                let r = bar.rect().adjusted(-2, -2, 2, 2);
                                self.invalidate_rect_screen(r);
                            }
                        }
                        if idx >= 0 {
                            self.cursor = Cursor::Hand;
                            window::apply_cursor(self.cursor);
                            return LRESULT(0);
                        }
                        if changed {
                            self.cursor = Cursor::Arrow;
                            window::apply_cursor(self.cursor);
                        }
                    }
                    if self.state == ST_CAPLONG && !self.cap_started {
                        // "开始" 提示跟随鼠标
                        let inside = self.mask.contains(Point::new(x, y));
                        if inside != self.tip_visible {
                            self.tip_visible = inside;
                            self.cursor = if inside {
                                Cursor::Blank
                            } else {
                                Cursor::Arrow
                            };
                            self.invalidate_all();
                        }
                        if inside {
                            self.invalidate_all();
                        }
                        return LRESULT(0);
                    }
                    if self.state <= ST_TOOL {
                        self.mask_move(x, y);
                        window::apply_cursor(self.cursor);
                    }
                    LRESULT(0)
                }
                WM_LBUTTONDOWN => {
                    let x = (lp.0 & 0xFFFF) as i16 as i32;
                    let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
                    if self.bar.is_some() {
                        if let Some(idx) = self
                            .bar
                            .as_ref()
                            .map(|b| b.item_at(x, y, Point::new(0, 0)))
                        {
                            if idx >= 0 {
                                let name = self.bar.as_ref().unwrap().items[idx as usize].name;
                                match name {
                                    "clipboard" => self.save_clipboard(),
                                    "save" => self.save_file(),
                                    "pin" => self.pin(),
                                    "close" => {
                                        uninstall_scroll_hook();
                                        crate::win32::app::quit(exit_code::CLOSE)
                                    }
                                    _ => {}
                                }
                                return LRESULT(0);
                            }
                        }
                    }
                    if self.state < ST_CAPLONG {
                        self.dragging = true;
                        let _ = SetCapture(hwnd);
                        self.mask_press(x, y);
                    }
                    LRESULT(0)
                }
                WM_LBUTTONUP => {
                    let _ = ReleaseCapture();
                    self.dragging = false;
                    if self.state < ST_CAPLONG {
                        if self.mask.w < 8 || self.mask.h < 8 {
                            // 太小的选区视为无效，重新框选
                            self.mask = Rect::ZERO;
                            self.invalidate_all();
                            return LRESULT(0);
                        }
                        self.mask = self.mask.normalized();
                        self.state = ST_CAPLONG;
                        // 分层窗口 alpha=0 区域鼠标会穿透，第二次点击容易落到下层窗口；
                        // 因此框选完成后直接进入抓取，不再要求用户点"开始"。
                        // 这样也消除了"隐藏光标 + 点击穿透"导致的卡死。
                        self.tip_visible = false;
                        self.cursor = Cursor::Arrow;
                        self.init_tool();
                        self.start_cap();
                    }
                    LRESULT(0)
                }
                WM_RBUTTONDOWN => {
                    uninstall_scroll_hook();
                    crate::win32::app::quit(exit_code::RIGHT_CLICK);
                    LRESULT(0)
                }
                WM_KEYDOWN => {
                    if wp.0 as u16 == VK_ESCAPE.0 {
                        uninstall_scroll_hook();
                        crate::win32::app::quit(exit_code::ESC);
                    }
                    LRESULT(0)
                }
                WM_SETCURSOR => {
                    if (lp.0 & 0xFFFF) as u32 == HTCLIENT {
                        window::apply_cursor(self.cursor);
                        return LRESULT(1);
                    }
                    DefWindowProcW(hwnd, msg, wp, lp)
                }
                window::WM_APP_INIT => {
                    window::log("longcap WM_APP_INIT");
                    self.init_win_rects();
                    // 分层窗口：先写入内容，再显示
                    self.paint();
                    {
                        let _ = ShowWindow(hwnd, SW_SHOW);
                        let _ = SetWindowPos(
                            hwnd,
                            Some(HWND_TOPMOST),
                            0,
                            0,
                            0,
                            0,
                            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                        );
                        // 不抢焦点：焦点必须留在目标窗口，用户的滚轮才能滚它
                        // 周期性加固置顶（不激活窗口）
                        let _ = SetTimer(Some(hwnd), TIMER_TOP, 500, None);
                    }
                    // 开发用：导出分层表面，便于离线核对合成结果
                    if let Ok(path) = std::env::var("SC_LONG_SHOT") {
                        let _ = crate::win32::gdi::save_png(&path, &self.surface, 6);
                    }
                    window::log("longcap 首次 paint 完成");
                    LRESULT(0)
                }
                WM_APP_SET_PREVIEW => {
                    self.preview_hwnd = HWND(lp.0 as *mut core::ffi::c_void);
                    LRESULT(0)
                }
                WM_APP_SCROLL => {
                    // 用户滚动了滚轮：节流抓帧。
                    // 之前每次滚轮都 KillTimer + SetTimer（防抖），连续滚动时定时器被无限
                    // 重置、一帧都抓不到。现在若已有定时器在等待就不动它，
                    // 保证每 90ms 至少抓一帧（即使滚得很快）。
                    if self.cap_started && !self.cap_timer_pending {
                        self.cap_timer_pending = true;
                        let _ = SetTimer(Some(hwnd), TIMER_STEP + 1, 90, None);
                    }
                    LRESULT(0)
                }
                WM_TIMER => {
                    if wp.0 == TIMER_TOP {
                        let _ = SetWindowPos(
                            hwnd,
                            Some(HWND_TOPMOST),
                            0,
                            0,
                            0,
                            0,
                            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                        );
                        return LRESULT(0);
                    }
                    if wp.0 == TIMER_STEP + 1 {
                        let _ = KillTimer(Some(hwnd), TIMER_STEP + 1);
                        self.cap_timer_pending = false;
                        self.cap_step();
                    }
                    LRESULT(0)
                }
                crate::pin::WM_APP_OVERLAY_DESTROY => {
                    crate::win32::app::destroy_later(hwnd);
                    LRESULT(0)
                }
                WM_CLOSE => {
                    uninstall_scroll_hook();
                    crate::longcap_preview::close(self.preview_hwnd);
                    crate::win32::app::quit(exit_code::CLOSE);
                    LRESULT(0)
                }
                _ => DefWindowProcW(hwnd, msg, wp, lp),
            }
        }
    }
}



#[cfg(test)]
mod tests {
    use super::{find_most_similar, wechat_append_rows};

    /// 生成可复现的花纹，避免相邻行相似导致误匹配
    fn pattern(w: usize, h: usize) -> Vec<u8> {
        let mut v = vec![0u8; w * h];
        for y in 0..h {
            for x in 0..w {
                v[y * w + x] = ((x * 7 + y * 13 + (x * y) % 97 + y * y / 3) % 251) as u8;
            }
        }
        v
    }

    /// 复刻微信 splice：只追加 offset 行，不覆盖旧内容。
    #[test]
    fn wechat_splice_appends_only_offset_rows() {
        let h = 600;
        for off in [0, 1, 60, 300, 600] {
            let (src_top, d) = wechat_append_rows(h, off);
            assert_eq!(d, off, "追加行数应等于 offset");
            assert_eq!(src_top + d, h, "追加区应正好是 cur 底部");
        }
        // 越界钳制
        assert_eq!(wechat_append_rows(100, 150), (0, 100));
        assert_eq!(wechat_append_rows(100, -5), (100, 0));
    }

    #[test]
    fn finds_known_scroll_offset() {
        let (w, h, block) = (64usize, 600usize, 160usize);
        for off in [0usize, 1, 37, 123, 440] {
            let g1 = pattern(w, h);
            let mut g2 = vec![0u8; w * block];
            for r in 0..block {
                g2[r * w..(r + 1) * w].copy_from_slice(&g1[(off + r) * w..(off + r + 1) * w]);
            }
            let got = find_most_similar(&g1, w as i32, &g2, w as i32, block as i32);
            assert_eq!(got, off as i32, "offset {off} 未正确匹配");
        }
    }

    #[test]
    fn identical_block_matches_at_zero() {
        let (w, h, block) = (32usize, 300usize, 160usize);
        let g1 = pattern(w, h);
        let g2 = g1[0..w * block].to_vec();
        assert_eq!(find_most_similar(&g1, w as i32, &g2, w as i32, block as i32), 0);
    }
}
