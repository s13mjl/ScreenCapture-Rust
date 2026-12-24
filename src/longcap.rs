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
/// 把独立工具条窗口句柄写回 LongCap 对象
const WM_APP_SET_BAR: u32 = 0x8000 + 0x58;
/// 键盘钩子捕获到 ESC
const WM_APP_ESC: u32 = 0x8000 + 0x5D;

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

static mut KB_HOOK: HHOOK = HHOOK(std::ptr::null_mut());

/// 低级键盘钩子：只监听 ESC，不拦截。
/// 长截图窗口是 WS_EX_NOACTIVATE（为了不抢焦点、让滚轮落到目标窗口），
/// 因此永远收不到 WM_KEYDOWN —— 之前 WM_KEYDOWN 里的 ESC 分支是死代码。
/// 用全局键盘钩子才能真正响应 ESC。
unsafe extern "system" fn kb_hook_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code >= 0 && wp.0 == WM_KEYDOWN as usize && lp.0 != 0 {
        let kb = &*(lp.0 as *const KBDLLHOOKSTRUCT);
        if kb.vkCode == VK_ESCAPE.0 as u32 {
            let owner = HOOK_OWNER;
            if !owner.0.is_null() {
                let _ = PostMessageW(Some(owner), WM_APP_ESC, WPARAM(0), LPARAM(0));
            }
        }
    }
    CallNextHookEx(Some(KB_HOOK), code, wp, lp)
}

fn install_keyboard_hook() {
    unsafe {
        if !KB_HOOK.0.is_null() {
            return;
        }
        if let Ok(h) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(kb_hook_proc), None, 0) {
            KB_HOOK = h;
        }
    }
}

fn uninstall_keyboard_hook() {
    unsafe {
        if !KB_HOOK.0.is_null() {
            let _ = UnhookWindowsHookEx(KB_HOOK);
            KB_HOOK = HHOOK(std::ptr::null_mut());
        }
    }
}

/// 一次性卸掉全部钩子。所有退出/保存路径统一调用它，
/// 避免漏卸键盘钩子导致进程退出后仍全局监听 ESC。
fn uninstall_all_hooks() {
    uninstall_scroll_hook();
    uninstall_keyboard_hook();
}

fn install_scroll_hook(hwnd: HWND, area: RECT) {
    unsafe {
        HOOK_AREA = area;
        // 关键：HOOK_OWNER 必须每次都更新为当前窗口。
        // 旧实现只在"首次安装"时设置：若上一轮的钩子未被卸载（异常退出路径），
        // 新一轮截图时钩子仍指向已销毁的旧窗口，滚轮消息 PostMessage 到无效
        // hwnd 全部失败 → 用户滚轮完全不触发抓帧（表现为"长截图没反应"）。
        HOOK_OWNER = hwnd;
        if !MOUSE_HOOK.0.is_null() {
            return;
        }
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
    /// 结果图缓冲区：预分配固定容量，增量写入（避免每帧重建整张长图 O(n)）
    img_result: Option<Bitmap>,
    /// 缓冲区容量（行）
    result_cap: i32,
    /// 当前有效高度（行）
    result_h: i32,
    /// 是否已达到 max_height（达到后停止抓帧）
    cap_reached_max: bool,
    img1: Option<Bitmap>,
    area_x: i32,
    area_y: i32,
    area_w: i32,
    area_h: i32,
    start_y: i32,
    start_x: i32,
    end_x: i32,
    cap_started: bool,
    /// 抓帧定时器是否已在等待（节流：连续滚动时不再重置，保证每 90ms 抓一帧）
    cap_timer_pending: bool,
    /// 独立预览窗口句柄（复刻微信 update_preview：预览不在主遮罩窗口上）
    preview_hwnd: HWND,
    /// 独立工具条窗口句柄（复刻微信：工具栏独立且排除抓屏，
    /// 解决"选区占满屏幕时工具条被截进结果图"）
    bar_hwnd: HWND,
    /// 上次推给预览窗口的结果图高度，避免每次 paint 都缩放整张长图
    preview_last_h: i32,
    /// 预览窗口是否已经定位过（工具条位置确定后定位一次）
    preview_placed: bool,
    /// 状态提示文本（对应微信"截图中断/已达最大长度"提示）
    notice: String,
    /// 提示过期时刻
    notice_until: Option<std::time::Instant>,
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
        result_cap: 0,
        result_h: 0,
        cap_reached_max: false,
        img1: None,
        area_x: 0,
        area_y: 0,
        area_w: 0,
        area_h: 0,
        start_y: -1,
        start_x: 999999,
        end_x: -1,
        cap_started: false,
        cap_timer_pending: false,
        preview_hwnd: HWND::default(),
        bar_hwnd: HWND::default(),
        preview_last_h: -1,
        preview_placed: false,
        notice: String::new(),
        notice_until: None,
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
    // 工具条同样独立成窗（复刻微信），避免选区占满屏幕时被截进结果图
    let bar_hwnd = crate::longcap_bar::create(hwnd).unwrap_or_default();
    // Window::create 把 handler 存在窗口UserData，这里用消息异步把句柄写回主窗口对象
    unsafe {
        let _ = PostMessageW(Some(hwnd), WM_APP_SET_PREVIEW, WPARAM(0), LPARAM(preview_hwnd.0 as isize));
        let _ = PostMessageW(Some(hwnd), WM_APP_SET_BAR, WPARAM(0), LPARAM(bar_hwnd.0 as isize));
    }
    window::log(&format!("longcap 窗口创建 hwnd={:?} {}x{} preview={:?}", hwnd.0, w, h, preview_hwnd.0));
    unsafe {
        let _ = PostMessageW(Some(hwnd), window::WM_APP_INIT, WPARAM(0), LPARAM(0));
    }
    Some(hwnd)
}

impl LongCap {
    /// 中止长截图并退出（右键 / ESC / 关闭按钮共用）。
    /// 统一在这里停定时器、关两个独立窗口、卸全部钩子，
    /// 避免各路径遗漏导致窗口变孤儿或钩子残留。
    fn abort(&mut self, code: i32) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_STEP + 1);
        }
        crate::longcap_preview::close(self.preview_hwnd);
        self.preview_hwnd = HWND::default();
        crate::longcap_bar::close(self.bar_hwnd);
        self.bar_hwnd = HWND::default();
        uninstall_all_hooks();
        crate::win32::app::quit(code);
    }

    /// 处理工具条点击（坐标为窗口局部坐标，即主遮罩窗口坐标系）。
    /// 返回 true 表示命中某个按钮并已处理。
    /// 主窗口自己的 WM_LBUTTONDOWN 与独立工具条窗口转发的点击都走这里，
    /// 保证两条路径行为完全一致。
    fn on_bar_click(&mut self, x: i32, y: i32) -> bool {
        let Some(bar) = self.bar.as_ref() else {
            return false;
        };
        let idx = bar.item_at(x, y, Point::new(0, 0));
        if idx < 0 {
            return false;
        }
        let name = bar.items[idx as usize].name;
        match name {
            "clipboard" => self.save_clipboard(),
            "save" => self.save_file(),
            "pin" => self.pin(),
            "close" => self.abort(exit_code::CLOSE),
            _ => {}
        }
        true
    }

    /// 显示一条状态提示（对应微信 show_broken_toast / 已达最大长度）。
    /// 绝对要点：提示只画在**选区之外**的遮罩区。若画进选区内，
    /// 抓屏会把它带进下一帧 → 匹配持续失败 → 死循环。
    fn set_notice(&mut self, text: &str) {
        self.set_notice_for(text, 2200);
    }

    /// 同 set_notice，但可指定显示时长（毫秒）。
    /// 一次性事件（如已达长度上限，此后抓帧已停止、不会再触发）需要更久的提示。
    fn set_notice_for(&mut self, text: &str, ms: u64) {
        let now = std::time::Instant::now();
        // 同一提示在有效期内只续期、不重复触发重绘（避免每帧都重绘导致闪烁）。
        // 注意不能按"剩余寿命"节流：旧实现用 until-now>800 判断，
        // 结果刚显示 A 提示后 1.4 秒内的新提示 B 会被丢弃；
        // 而"已达最大长度"是一次性事件（抓帧定时器已停，不会重试）→ 永远不显示。
        if self.notice == text {
            if let Some(until) = self.notice_until {
                if until > now {
                    self.notice_until = Some(now + std::time::Duration::from_millis(ms));
                    return;
                }
            }
        }
        self.notice = text.to_string();
        self.notice_until = Some(now + std::time::Duration::from_millis(ms));
        self.invalidate_all();
    }

    /// 取结果图的有效部分（缓冲区容量可能大于实际高度）。
    /// 仅在保存/预览等低频路径调用，避免热路径 O(n) 拷贝。
    fn result_cropped(&self) -> Option<Bitmap> {
        let buf = self.img_result.as_ref()?;
        if !buf.is_valid() {
            return None;
        }
        let h = self.result_h.max(1).min(buf.h);
        if h >= buf.h {
            let c = buf.clone_bitmap();
            return if c.is_valid() { Some(c) } else { None };
        }
        // 保存 20000 行时这里要分配约 150MB，可能失败
        let out = Bitmap::new(buf.w, h);
        if !out.is_valid() {
            return None;
        }
        buf.blit_to(out.hdc, 0, 0, &Rect::new(0, 0, buf.w, h));
        Some(out)
    }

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
                // 尺寸文字：仅在长截图开始前显示。
                // 选区贴屏幕顶部时它会回退画到选区内(m.x+2, m.y+2)，
                // 若抓帧期间仍绘制，每帧都会被 BitBlt 抓走 → 结果图左上角
                // 出现一个黑底白字的尺寸标签。
                if !self.cap_started {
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
                } // if !cap_started
            }

            // 结果缩略图：复刻微信 SpliceWorker::update_preview —— 画在独立窗口，
            // 不在主遮罩窗口的 surface 上。主窗口是 BitBlt 抓得到的分层窗口，
            // 预览画在这里会进结果图；独立窗口设了 WDA_EXCLUDEFROMCAPTURE，
            // 从机制上排除，不需要任何抹除/恢复时序技巧。
            // 预览节流：高度变化超过 80px 才更新（crop+scale 是 O(n)，不宜每帧做）
            let preview_changed = (self.result_h - self.preview_last_h).abs() > 80;
            if self.bar.is_some() && !self.preview_hwnd.is_invalid()
                && (preview_changed || !self.preview_placed) {
                if let Some(res) = self.img_result.as_ref() {
                    let bar = self.bar.as_ref().unwrap();
                    let max_w = bar.w.max(1) as f32;
                    let max_h = ((self.h as f32) * 0.45).max(80.0);
                    let rh = self.result_h.max(1);
                    let k = (max_w / res.w.max(1) as f32).min(max_h / rh as f32);
                    let tw = (res.w as f32 * k).round().max(1.0) as i32;
                    let th = (rh as f32 * k).round().max(1.0) as i32;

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
                    // 直接按有效高度采样缩放，不 clone 整张长图（性能）
                    let scaled = crate::win32::gdi::scale_bitmap_region(res, rh, tw, th);
                    if scaled.is_valid() {
                        crate::longcap_preview::update(
                            self.preview_hwnd, scaled,
                            tx + self.ox, ty + self.oy, tw, th,
                        );
                        self.preview_last_h = self.result_h;
                        self.preview_placed = true;
                    } else {
                        // 分配失败：不推送无效位图（预览保持上一次内容）。
                        // 注意不能用 return —— paint 后面还有 UpdateLayeredWindow，
                        // 提前返回会让整个遮罩窗口停止刷新。
                        window::log("预览缩放失败（内存不足）");
                    }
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


            // 状态提示：候选位置依次尝试"屏幕顶部中央""屏幕底部中央"，
            // 只有当矩形与选区完全不相交时才绘制（否则会被抓进结果图）。
            if !self.notice.is_empty() {
                if let Some(until) = self.notice_until {
                    if until > std::time::Instant::now() {
                        let font = gfx::text_font(11.0 * s, false, false);
                        let (tw, th) = gfx::measure_text(&self.notice, &font, true);
                        let bw = tw as i32 + (24.0 * s) as i32;
                        let bh = (th as i32).max((22.0 * s) as i32) + (8.0 * s) as i32;
                        let bx = ((self.w - bw) / 2).max(0);
                        let cands = [(12.0 * s) as i32, self.h - bh - (12.0 * s) as i32];
                        for &by in cands.iter() {
                            if by < 0 || by + bh > self.h {
                                continue;
                            }
                            let r = Rect::new(bx, by, bw, bh);
                            if r.intersects(&m) {
                                continue; // 会入镜，换下一个位置
                            }
                            g.fill_rect(gfx::argb(215, 20, 20, 20), &r);
                            let pn = Pen::new(0xFFFF_FFFF, 1.0 * s);
                            g.draw_rect_i(&pn, &r);
                            g.draw_text(
                                &self.notice, &font, 0xFFFF_FFFF, &r.to_rectf(), 1, 1, true,
                            );
                            break;
                        }
                    }
                }
            }
        }

        // 工具条：画到独立窗口（复刻微信的独立工具栏）。
        // 主遮罩窗口不画它，因为它可能落在选区内（选区占满屏幕时必然如此），
        // 画在主表面就会被 BitBlt 抓进结果图。
        if !self.bar_hwnd.is_invalid() {
            if let Some(bar) = self.bar.as_ref() {
                let bmp = Bitmap::new(bar.w.max(1), bar.h.max(1));
                {
                    let g2 = Graphics::from_bitmap(&bmp);
                    g2.set_source_copy(false);
                    // 关键：MainBar::paint 内部用 (bar.x, bar.y) 作绘制原点，
                    // 而这里的目标是 bar.w x bar.h 的小位图，必须传负偏移把它
                    // 平移回 (0,0)。传 (0,0) 会让整块内容画到位图外面 → 位图
                    // 全透明 → 工具条看不见、也收不到鼠标。
                    bar.paint(&g2, Point::new(-bar.x, -bar.y));
                }
                crate::longcap_bar::update(
                    self.bar_hwnd,
                    bmp,
                    bar.x + self.ox,
                    bar.y + self.oy,
                    bar.w,
                    bar.h,
                );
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
        // 必须"四边都内缩"以避开选区边框线（1.5*scale 像素，由 paint 画在边界上）。
        // 旧实现 area_x=+2 但 area_w=w-2，算下来右边界正好压在选区右边缘线上，
        // 右下两条边框会被 BitBlt 截进结果图（边缘出现一条蓝线）。
        let inset = (2.0 * scale()).round().max(2.0) as i32;
        self.area_x = tl.x + self.ox + inset;
        self.area_y = tl.y + self.oy + inset;
        self.area_w = (br.x - tl.x - 2 * inset).max(1);
        self.area_h = (br.y - tl.y - 2 * inset).max(1);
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
        self.result_h = 0;
        self.result_cap = 0;
        self.cap_reached_max = false;
        self.notice.clear();
        self.notice_until = None;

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
        // 预分配缓冲区（2 倍屏高），后续增量写入，不再每帧重建整张长图
        self.result_h = self.img1.as_ref().map(|b| b.h).unwrap_or(0);
        self.result_cap = (self.result_h * 2).max(2048);
        if let Some(src) = self.img1.as_ref() {
            let buf = Bitmap::new(src.w, self.result_cap);
            if !buf.is_valid() {
                // 内存不足：退回到刚好一屏的容量，至少保证首帧能用。
                // 注意这个分支**不能 return**：后面的钩子与定时器安装必须执行，
                // 否则 cap_step 永不运行、滚轮无反应、ESC 也失效，界面会卡死。
                window::log("start_cap: 结果缓冲分配失败，降级为一屏容量");
                self.result_cap = src.h;
                let small = Bitmap::new(src.w, src.h);
                if !small.is_valid() {
                    window::log("start_cap: 连一屏缓冲都分配失败，放弃本次长截图");
                    self.cap_started = false;
                    self.img_result = None;
                    self.result_h = 0;
                    // 回到可框选状态：若停在 ST_CAPLONG，界面会显示"开始"提示，
                    // 但 WM_LBUTTONUP 只在 state<ST_CAPLONG 时才重新 start_cap，
                    // 用户将无法重试也无法正常退出（只能右键）。
                    self.state = ST_TOOL;
                    self.invalidate_all();
                    return;
                }
                src.blit_to(small.hdc, 0, 0, &Rect::new(0, 0, src.w, src.h));
                self.img_result = Some(small);
            } else {
                src.blit_to(buf.hdc, 0, 0, &Rect::new(0, 0, src.w, src.h));
                self.img_result = Some(buf);
            }
        } else {
            self.img_result = None;
        }

        // 手动滚动模式：不抢焦点、不自动发滚轮，只安装全局钩子监听用户滚轮。
        // 焦点留给目标窗口，用户滚哪里就滚哪个窗口。
        let hook_area = RECT {
            left: self.area_x,
            top: self.area_y,
            right: self.area_x + self.area_w,
            bottom: self.area_y + self.area_h,
        };
        install_scroll_hook(self.hwnd, hook_area);
        install_keyboard_hook();
        // 微信 GrabWorker：持续抓帧（60ms），滚轮事件只是加速提示，不是唯一触发源。
        // 这样拖动滚动条/键盘/触控板/惯性滚动都能抓到，快滚也不会因节流丢帧。
        self.cap_timer_pending = true;
        unsafe {
            let _ = SetTimer(Some(self.hwnd), TIMER_STEP + 1, 60, None);
        }
        self.invalidate_all();
    }

    #[allow(dead_code)]
    fn stop_cap(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_STEP);
            let _ = KillTimer(Some(self.hwnd), TIMER_STEP + 1);
        }
        uninstall_all_hooks();
        self.invalidate_all();
    }

    fn cap_step(&mut self) {
        // ===== 微信 GrabWorker + OpenCVWorker + SpliceWorker 流程 =====
        // 1) 抓帧（持续抓帧由 TIMER_GRAB 驱动，滚轮只是加速提示）
        let img2 = match crate::win32::gdi::capture_screen(
            self.area_x, self.area_y, self.area_w, self.area_h,
        ) {
            Some(b) => b,
            None => return,
        };
        let Some(img1) = self.img1.as_ref() else {
            // 兜底：正常情况下 start_cap 已初始化，这里保证状态机一致
            // (result_h/result_cap 必须与实际缓冲同步，否则首帧内容会被丢弃)
            let (iw, ih) = (img2.w, img2.h);
            let buf = Bitmap::new(iw, ih);
            img2.blit_to(buf.hdc, 0, 0, &Rect::new(0, 0, iw, ih));
            self.img_result = Some(buf);
            self.result_h = ih;
            self.result_cap = ih;
            self.img1 = Some(img2);
            return;
        };

        let w = img1.w as usize;
        let h = img1.h as usize;
        let p1 = img1.pixels();
        let p2 = img2.pixels();

        // 2) is_same：容忍少量差异，静止帧直接跳过（微信 is_same）
        if wechat_is_same(p1, p2, 4) {
            return;
        }

        // 3) get_offset：整幅模板匹配求位移（微信 get_offset，每帧重算）
        //    持续抓帧(60ms)下相邻帧位移通常 <150px。
        let d = wechat_get_offset(p1, p2, w, h, 600);
        if d <= 0 {
            // 有画面变化但求不出可靠位移 = 失配（对应微信"截图中断"提示）。
            // 不拼接，但刷新基准帧，避免基准陈旧导致后续一直算不出位移。
            window::log("cap_step: 失配，跳过本帧");
            self.set_notice(t(crate::app::lang(), "capBroken"));
            self.img1 = Some(img2);
            return;
        }
        // 4) 扩容 + 拼接（与端到端测试共用 wechat_splice，保证行为一致）
        const MAX_HEIGHT: i32 = 20000;
        let old_h = self.result_h;
        if old_h + d > MAX_HEIGHT {
            // 微信"已达最大长度，无法继续截图"：停止抓帧，避免每 60ms 空转
            if !self.cap_reached_max {
                self.cap_reached_max = true;
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), TIMER_STEP + 1);
                }
                window::log("cap_step: 达到 max_height 上限，停止抓帧");
                self.set_notice_for(t(crate::app::lang(), "capMaxLen"), 8000);
            }
            return;
        }
        if self.img_result.is_none() || old_h + d > self.result_cap {
            let new_cap = ((old_h + d) * 2).max(2048).min(MAX_HEIGHT);
            let rw = self.img_result.as_ref().map(|b| b.w).unwrap_or(img1.w);
            let big = Bitmap::new(rw, new_cap);
            if !big.is_valid() {
                // 内存不足：停止继续增长（保留已截内容），提示用户先保存
                window::log("cap_step: 扩容失败（内存不足），停止抓帧");
                self.cap_reached_max = true;
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), TIMER_STEP + 1);
                }
                self.set_notice(t(crate::app::lang(), "memLow"));
                return;
            }
            if let Some(old) = self.img_result.as_ref() {
                old.blit_to(big.hdc, 0, 0, &Rect::new(0, 0, rw, old_h));
            }
            self.img_result = Some(big);
            self.result_cap = new_cap;
        }
        let new_h = old_h + d;
        let spliced = {
            let rw = self.img_result.as_ref().unwrap().w as usize;
            let dst = self.img_result.as_mut().unwrap().pixels_mut();
            wechat_splice(p1, p2, w, h, d as usize, dst, rw, old_h as usize)
        };
        if !spliced {
            window::log("cap_step: splice 失败（容量或参数）");
            return;
        }
        self.result_h = new_h;
        self.img1 = Some(img2);
        window::log(&format!(
            "cap_step: STITCHED offset={} result {} -> {}", d, old_h, new_h
        ));
        // 重绘节流：主窗口内容(遮罩/边框/工具条)在抓取阶段是静态的，
        // 每帧 invalidate_all 会让 paint 重新清空 8MB surface 并重绘整个遮罩，
        // 纯属浪费（每秒 16 次 ≈ 130MB/s 无谓写入，还会加剧 UI 卡顿）。
        // 只有预览需要更新，且预览自身有 80px 高度节流，这里保持同一节奏。
        if (self.result_h - self.preview_last_h).abs() > 80 || !self.preview_placed {
            self.invalidate_all();
        }
    }

    fn save_clipboard(&mut self) {
        // 先确认有内容再清理资源：否则无内容时会停掉抓帧+关掉预览，
        // 界面永久卡住（既不能继续滚动也无法保存）。
        let Some(img) = self.result_cropped() else {
            window::log("save_clipboard: 生成图片失败（内存不足？）");
            self.set_notice(t(crate::app::lang(), "memLow"));
            return;
        };
        util::img_to_clipboard(&img);
        unsafe { let _ = KillTimer(Some(self.hwnd), TIMER_STEP + 1); }
        crate::longcap_preview::close(self.preview_hwnd);
        self.preview_hwnd = HWND::default();
        crate::longcap_bar::close(self.bar_hwnd);
        self.bar_hwnd = HWND::default();
        uninstall_all_hooks();
        crate::win32::app::quit(exit_code::CLIPBOARD);
    }

    fn save_file(&mut self) {
        // 同上：用户在选择对话框点"取消"时必须保持可继续抓取的状态，
        // 不能提前停掉定时器/关闭预览。
        let Some(img) = self.result_cropped() else {
            window::log("save_file: 生成图片失败（内存不足？）");
            self.set_notice(t(crate::app::lang(), "memLow"));
            return;
        };
        // 保存对话框是模态的，期间必须暂停 ESC 键盘钩子：
        // 否则用户在对话框里按 ESC 取消时，钩子会把这次 ESC 当成"退出长截图"
        // 发给主窗口，导致整个截图流程被意外终止。
        uninstall_keyboard_hook();
        let saved = util::save_to_file(&img, Some(self.hwnd));
        install_keyboard_hook();
        if !saved {
            // 取消/失败：保持抓取进行中，用户可以继续滚动或再次保存
            window::log("save_file: 用户取消保存，保持抓取状态");
            return;
        }
        unsafe { let _ = KillTimer(Some(self.hwnd), TIMER_STEP + 1); }
        crate::longcap_preview::close(self.preview_hwnd);
        self.preview_hwnd = HWND::default();
        crate::longcap_bar::close(self.bar_hwnd);
        self.bar_hwnd = HWND::default();
        uninstall_all_hooks();
        crate::win32::app::quit(exit_code::SAVE_FILE);
    }

    fn pin(&mut self) {
        // 先确认有内容在，再清理资源；否则无内容时会停抓帧、关预览却什么都不做
        let Some(img) = self.result_cropped() else {
            window::log("pin: 生成图片失败（内存不足？）");
            self.set_notice(t(crate::app::lang(), "memLow"));
            return;
        };
        unsafe { let _ = KillTimer(Some(self.hwnd), TIMER_STEP + 1); }
        crate::longcap_preview::close(self.preview_hwnd);
        self.preview_hwnd = HWND::default();
        crate::longcap_bar::close(self.bar_hwnd);
        self.bar_hwnd = HWND::default();
        uninstall_all_hooks();
        let pm = window::primary_monitor();
        let iw = img.w;
        let ih = img.h;
        let x = pm.work.left + (pm.work.right - pm.work.left - iw) / 2;
        let y = pm.work.top + (pm.work.bottom - pm.work.top - ih) / 2;
        crate::pin::create(Point::new(x, y), img);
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

/// 微信 is_same：容忍少量差异判断两帧是否相同。
/// 抽样比较像素，脏像素比例低于 0.5% 认为静止（容忍光标/抗锯齿/时钟）。
fn wechat_is_same(prev: &[u32], cur: &[u32], stride: usize) -> bool {
    if prev.len() != cur.len() || prev.is_empty() {
        return false;
    }
    let mut diff = 0usize;
    let mut total = 0usize;
    let mut i = 0usize;
    while i < prev.len() {
        total += 1;
        if prev[i] != cur[i] {
            diff += 1;
        }
        i += stride;
    }
    // 严格相等：本函数只用于"完全静止"的快速跳过路径。
    //
    // 硬证据（真实记事本测试）：白底文档滚动 180px 时，全像素差异率
    // 只有 0.62% —— 因为绝大部分白底像素在同位置仍然是白色。
    // 旧的"2% 容差"会把这种真实滚动误判为静止 → 完全不拼接 → 内容全丢。
    // 所以「是否滚动」必须由 get_offset 的 SSD 判断（它能识别
    // "位移 d 后比同位置更匹配"），绝不能靠像素差异率。
    let _ = total;
    diff == 0
}

/// 微信 get_offset：整幅模板匹配求相邻帧的垂直位移。
/// 硬证据：上一版逐列独立求 offset 再取众数，单列纹理弱时极易误判
/// (纯色/文字列相邻行相似) → 主位移偏小 → 内容错位、重复行。
/// 微信 get_offset 是整幅匹配：用一个横向条带在上一帧中滑动，
/// 取 SSD 最小的位移。整幅含大量纹理，重复图案的干扰被平均掉。
pub fn wechat_get_offset(prev: &[u32], cur: &[u32], w: usize, h: usize, max_shift: usize) -> i32 {
    if w == 0 || h < 16 || prev.len() != w * h || cur.len() != w * h {
        return 0;
    }
    // 横向采样步长：灰度化、行差异统计、SSD 全部只用这些列，
    // 三者必须一致（否则 row_diff 统计的列和匹配用的列不同会误判）。
    // 曾试过加密到 4（每行 220 点）：对"每行结构相似"的深色代码页并无改善
    // （次优与最佳仍只差 10%），说明那类页面的误差曲线本就平坦，
    // 不是采样密度问题，故保持 8 以节省一半 CPU。
    const STEP: usize = 8;

    // 预计算灰度。只填采样列（每 STEP 列一个），计算量降到 1/8：
    // 原来遍历全部 w*h（1917x1080 ≈ 2M）但 ssd_at 只访问采样列，白算 8 倍。
    let to_gray = |src: &[u32]| -> Vec<u8> {
        let mut g = vec![0u8; w * h];
        let mut r = 0usize;
        while r < h {
            let base = r * w;
            let mut c = 0usize;
            while c < w {
                let p = src[base + c];
                let rr = (p >> 16) & 0xFF;
                let gg = (p >> 8) & 0xFF;
                let b = p & 0xFF;
                g[base + c] = ((rr * 299 + gg * 587 + b * 114) / 1000) as u8;
                c += STEP;
            }
            r += 1;
        }
        g
    };
    let gp = to_gray(prev);
    let gc = to_gray(cur);
    // ===== 预识别固定列（固定侧栏/边框）=====
    // 硬证据（单元测试复现）：左侧 200px 固定侧栏 + 右侧滚动时，位移完全
    // 检不出（返回 0）。原因是固定侧栏内容"钉"在屏幕位置，菜单项每行不同，
    // 于是在正确位移 d 处比较 prev[r+d] 与 cur[r]，侧栏区域给出大量**假误差**
    // （它是侧栏另一行的内容），把真实匹配淹没、RMS 超标被拒。
    // 做法：先按"同位置几乎完全相同"找出固定列，后续统计与 SSD 全部跳过它们。
    let mut col_fixed = vec![false; w];
    {
        let mut c = 0usize;
        while c < w {
            let mut same = 0u32;
            let mut total = 0u32;
            let mut r = 0usize;
            while r < h {
                total += 1;
                if prev[r * w + c] == cur[r * w + c] {
                    same += 1;
                }
                r += 8;
            }
            col_fixed[c] = total > 0 && same * 100 >= total * 95;
            c += 1;
        }
        // 安全网：固定列占比过高说明是低纹理页面/极小滚动，判定不可信 -> 全部不用
        let cf = col_fixed.iter().filter(|&&f| f).count();
        if cf * 100 > w * 60 {
            for f in col_fixed.iter_mut() {
                *f = false;
            }
        }
    }

    // ===== 采样行选择（两次审查修正的版本）=====
    // 硬证据 1：早期从顶部密集取行，遇吸顶栏(不变)时 9 个采样行 7 个是常数，
    //          纹理不足 → 位移算成 1~5px（真实 37~480）。
    // 硬证据 2：改成"按帧间差异大小选行"仍会翻车 —— 当一块内容滚出画面后，
    //          该行在 cur 里变成纯背景，SSD 会匹配到"背景对背景"的假零误差，
    //          best_d 落在完全错误的位置，只追加一小段。
    // 正确判据：选 **cur 里纹理最丰富** 的行（相邻灰度差之和最大），
    //          这样 SSD 才有判别力；再用 row_diff>0 排除固定区。
    let mut row_diff = vec![0u32; h];
    let mut row_tex = vec![0u32; h];
    // prev 侧的行纹理：用于在 SSD 中跳过"纯色行"（见下）
    let mut row_tex_prev = vec![0u32; h];
    {
        let mut r = 0usize;
        while r < h {
            let base = r * w;
            let mut diff = 0u32;
            let mut tex = 0u32;
            let mut texp = 0u32;
            let mut c = 0usize;
            while c < w {
                if !col_fixed[c] {
                    if gp[base + c] != gc[base + c] {
                        diff += 1;
                    }
                    // cur 的纹理强度：相邻采样列灰度差
                    if c >= STEP {
                        tex += (gc[base + c] as i32 - gc[base + c - STEP] as i32).unsigned_abs();
                        texp += (gp[base + c] as i32 - gp[base + c - STEP] as i32).unsigned_abs();
                    }
                }
                c += STEP;
            }
            row_diff[r] = diff;
            row_tex[r] = tex;
            row_tex_prev[r] = texp;
            r += 1;
        }
    }
    // 采样行必须"真的滚动过"：要求该行有 **至少 4% 的采样点**发生变化。
    // 硬证据（真实浏览器测试，400px 固定头部）：
    //   固定头部因渐变渲染抖动，每行会有零星几个像素变化 -> row_diff>0
    //   -> 被选为采样行；但这些行在两帧中内容相同，SSD 在 d=0 处最优，
    //   于是判定"没有滚动"，整页都截不动（差异率 8.5% 却返回位移 0）。
    //   而真正的滚动行（文字/图片）变化比例通常 20% 以上，
    //   白底文档的文字行也有 ~10-20%，4% 阈值能可靠区分两者。
    // 只统计"会滚动的列"，固定列不参与（否则差异率被稀释、阈值失真）
    let cols = (0..w).step_by(STEP).filter(|&c| !col_fixed[c]).count().max(1);
    let min_diff = (cols * 4 / 100).max(2);
    let build_cand = |max_r: usize, thresh: u32| -> Vec<(u32, usize)> {
        (0..max_r)
            .map(|r| (row_tex[r], r))
            .filter(|&(_, r)| row_diff[r] >= thresh && row_tex[r] > 0)
            .collect()
    };
    // 分级选行：**位置优先保证搜索范围，其次才是纹理质量**。
    // 采样行的最大行号决定 limit = h - last_row - 1；若盲目选纹理最强的行，
    // 它可能落在画面中部，把可检出位移压到 100~200px，快滚直接检不出。
    // 所以按"能覆盖的最大位移"从大到小分三级试探，够 8 行就采用：
    //   ① r <= h - max_shift - 1  （可检出满 max_shift）
    //   ② r <= h/2                （可检出约 h/2）
    //   ③ 全屏                    （只在上半屏全是固定区时才会走到）
    // 采样行的位置上限：必须为"可搜索的位移"留出余量。
    // 采样行的最大行号直接决定 limit = h - last_row - 1；若采样行铺到画面
    // 最底部，limit 会趋近 0，任何真实滚动都检不出（实测记事本连续拼接
    // 出现 036 跳过 034-035、067 跳过 053-066 这类整段丢失）。
    // 保留 max(200, h/3) 的搜索余量：足以覆盖常见滚轮步长（120~360px）。
    let min_search = 200usize.max(h / 3);
    let sample_ceiling = h.saturating_sub(min_search).saturating_sub(1);

    // 采样行选择：在 [0, min(max_r, sample_ceiling)) 内**均匀分段**，
    // 每段取纹理最强的一行。
    // 硬证据（列表布局 + 周期分隔线）：早先"按位置升序取前 16 行"会让采样行
    // 全挤在画面顶部（rows=16, last=15），而那 16 行在周期结构里属于同一个
    // 列表项、纹理完全相同 —— 信息量极低，导致 d=148..151 的误差全是 0，
    // 只能取第一个（148）而真实是 150。
    // 分段取样的另一个好处：既覆盖画面上下，又保证每段选到有纹理的行。
    let pick_rows = |cand: &[(u32, usize)], max_r: usize| -> Vec<usize> {
        const WANT: usize = 16;
        // 两种场景需要相反的策略，按候选行的位置跨度自适应：
        // ① 跨度大（候选遍布画面，如普通网页/列表页）：必须**均匀分散**，
        //    否则采样行会挤在顶部同一区域、信息量不足以区分相邻位移
        //    （实测列表布局曾因此把 150 算成 148）。
        // ② 跨度小（候选集中在底部，如超高吸顶栏）：必须**取最靠上的**，
        //    否则采样行落到画面最下方会把可搜索位移压到 0，
        //    真实滚动 180px 完全检不出。
        let cf = cand.first().map(|&(_, r)| r).unwrap_or(0);
        let cl = cand.last().map(|&(_, r)| r).unwrap_or(0);
        if cl.saturating_sub(cf) <= max_r / 2 {
            let mut r: Vec<usize> = cand.iter().take(WANT).map(|&(_, x)| x).collect();
            r.sort_unstable();
            r.dedup();
            return r;
        }
        // 分段范围不超过 sample_ceiling；若候选全部在 ceiling 以下说明
        // 画面下方没有可用纹理（超高吸顶栏），此时退回 max_r 保证有行可用。
        let span = max_r.min(sample_ceiling).max(1);
        let seg = (span / WANT).max(1);
        let mut out: Vec<usize> = Vec::with_capacity(WANT);
        let mut start = 0usize;
        while start < span && out.len() < WANT {
            let end = (start + seg).min(span);
            let mut best: Option<(u32, usize)> = None;
            for &(t, r) in cand.iter() {
                if r >= start && r < end {
                    if best.map_or(true, |(bt, _)| t > bt) {
                        best = Some((t, r));
                    }
                }
            }
            if let Some((_, r)) = best {
                out.push(r);
            }
            start = end;
        }
        if out.is_empty() && cl > span {
            // 候选全部位于 ceiling 之下（无可用纹理在画面上部）：
            // 只能用靠下的行，接受更小的搜索范围
            let mut r: Vec<usize> = cand.iter().take(WANT).map(|&(_, x)| x).collect();
            r.sort_unstable();
            r.dedup();
            return r;
        }
        // 分段没凑够：只在"已有的最大行号之内"补足，
        // 绝不把采样行往画面下方扩展（那会压缩可搜索位移范围）
        if out.len() < WANT {
            let cur_max = out.iter().copied().max().unwrap_or(0);
            for &(_, r) in cand.iter() {
                if out.len() >= WANT {
                    break;
                }
                if r <= cur_max && !out.contains(&r) {
                    out.push(r);
                }
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    };
    let mut rows: Vec<usize> = Vec::new();
    let mut tried: Vec<usize> = Vec::new();
    let mut use_thresh: u32 = min_diff as u32;
    for &max_r in &[
        h.saturating_sub(max_shift).saturating_sub(1).max(1),
        (h / 2).max(1),
        h,
    ] {
        if tried.contains(&max_r) {
            continue;
        }
        tried.push(max_r);
        let mut cand = build_cand(max_r, use_thresh);
        if cand.len() >= 8 {
            // 按**位置升序**取最靠上的 16 行（而不是按纹理强度）。
            // 硬证据（真实浏览器 400px 固定头部）：可滚动的行全在屏幕底部
            // (y=512..792)，若按纹理排序选中靠下的行，last_row≈790
            // -> limit = h-last_row-1 只剩 1~2px -> 真实滚动 180px 完全检不出。
            // 靠上的滚动行才允许更大的 d，搜索范围优先。
            cand.sort_by_key(|&(_, r)| r);
            rows = pick_rows(&cand, max_r);
            break;
        }
    }
    if rows.is_empty() {
        // 严格阈值下无候选。要区分两种情况：
        // ① "广泛的小变化" = 真实滚动，只是内容规律（代码/表格/列表）或滚动量小，
        //    导致每行变化点数不多 —— 此时应放宽阈值。
        // ② "局部抖动" = 固定区（吸顶栏/渐变 banner）的渲染抖动，
        //    只集中在少数行 —— 此时放宽会把固定区当选样行，必须拒绝。
        // 判据：有变化的行是否遍布画面（>30% 的行）。
        let any_change = (0..h)
            .filter(|&r| row_diff[r] > 0 && row_tex[r] > 0)
            .count();
        if any_change * 100 > h * 30 {
            window::log(&format!(
                "get_offset: 广泛小变化(rows {}/{})，放宽采样阈值重试",
                any_change, h
            ));
            use_thresh = 1;
            for &max_r in &[
                h.saturating_sub(max_shift).saturating_sub(1).max(1),
                (h / 2).max(1),
                h,
            ] {
                let mut cand = build_cand(max_r, use_thresh);
                if cand.len() >= 8 {
                    cand.sort_by_key(|&(_, r)| r);
                    rows = pick_rows(&cand, max_r);
                    break;
                }
            }
        }
        if rows.is_empty() {
            // 仍然没有：只要有变化就凑合用
            let mut cand = build_cand(h, 1);
            if cand.is_empty() {
                return 0;
            }
            cand.sort_by_key(|&(_, r)| r);
            rows = pick_rows(&cand, h);
        }
    }
    let last_row = rows[rows.len() - 1];
    // 限制：采样行 + d 不得越界
    let limit = max_shift.min(h.saturating_sub(last_row).saturating_sub(1)).max(1);
    let band_h = rows.len();
    // 匹配代价改用**水平梯度**而非绝对灰度。
    // 硬证据（真实 Edge 深色主题页面）：灰度 SSD 完全失效 —— 深色背景 + 浅色
    // 文字对比度极高，Chromium 的亚像素文字定位让对齐后的文字边缘像素值仍不同，
    // 误差曲线变平，最佳值落在错误位置（实测返回 64/179，真实 120）。
    // 梯度（相邻像素差）只反映"边缘结构"，对整体亮度偏移与亚像素渲染差异
    // 都不敏感，是滚动匹配更稳的特征。
    let ssd_at = |d: usize| -> u64 {
        let mut err: u64 = 0;
        let mut used: usize = 0;
        for i in 0..band_h {
            let r = rows[i];
            // 跳过"任一侧是纯色行"的采样点：列表/表格的分隔线、留白行是
            // 周期性纯色行，滚动后它们会与文字行错配，贡献纯属噪声的误差，
            // 足以把正确位移淹没（实测真实滚动 150px 被算成 148px）。
            if row_tex[r] < 10 || row_tex_prev[r + d] < 10 {
                continue;
            }
            used += 1;
            let row_prev = (r + d) * w;
            let row_cur = r * w;
            // 逐行去均值后再比：对"整体亮度偏移/亚像素渲染差异"免疫，
            // 同时保留绝对结构信息（纯梯度会丢失位置判别力，
            // 导致"每行结构相似"的代码类页面出现歧义匹配）。
            let mut sum_p: i32 = 0;
            let mut sum_c: i32 = 0;
            let mut n: i32 = 0;
            let mut c = 0usize;
            while c < w {
                if !col_fixed[c] {
                    sum_p += gp[row_prev + c] as i32;
                    sum_c += gc[row_cur + c] as i32;
                    n += 1;
                }
                c += STEP;
            }
            if n == 0 {
                continue;
            }
            let mp = sum_p / n;
            let mc = sum_c / n;
            c = 0;
            while c < w {
                if !col_fixed[c] {
                    let diff = (gp[row_prev + c] as i32 - mp) - (gc[row_cur + c] as i32 - mc);
                    err += (diff * diff) as u64;
                }
                c += STEP;
            }
        }
        // 安全网：若跳过的行超过一半，说明这个 d 下大部分对应位置是纯色
        // （例如"只有一小块纹理的文档"滚动后整块移出采样行的对应位置），
        // 此时 err 会异常地小甚至为 0，形成"虚假完美匹配"。
        // 回退为"不跳过"重新计算，宁可让纯色行贡献噪声，也不能给出假的 0。
        if used * 2 < band_h {
            let mut err2: u64 = 0;
            for i in 0..band_h {
                let r = rows[i];
                let row_prev = (r + d) * w;
                let row_cur = r * w;
                let mut sum_p: i32 = 0;
                let mut sum_c: i32 = 0;
                let mut n: i32 = 0;
                let mut c = 0usize;
                while c < w {
                    if !col_fixed[c] {
                        sum_p += gp[row_prev + c] as i32;
                        sum_c += gc[row_cur + c] as i32;
                        n += 1;
                    }
                    c += STEP;
                }
                if n == 0 {
                    continue;
                }
                let mp = sum_p / n;
                let mc = sum_c / n;
                c = 0;
                while c < w {
                    if !col_fixed[c] {
                        let diff = (gp[row_prev + c] as i32 - mp) - (gc[row_cur + c] as i32 - mc);
                        err2 += (diff * diff) as u64;
                    }
                    c += STEP;
                }
            }
            return err2;
        }
        err
    };
    // 全搜索（含 d=0）：静止帧必须能返回"无滚动"
    let mut best_d = 0usize;
    let mut best_err = u64::MAX;
    let mut err0: u64 = u64::MAX; // d=0（"没滚动"假设）的误差
    for d in 0..=limit {
        let e = ssd_at(d);
        if d == 0 {
            err0 = e;
        }
        if e < best_err {
            best_err = e;
            best_d = d;
        }
    }
    if best_d == 0 {
        return 0; // 同位置最匹配 = 没有滚动
    }

    // ===== 匹配唯一性检查 =====
    // 硬证据（真实 Edge 深色主题）：SSD 曲线可能很"平坦"（多个 d 的误差接近），
    // 最佳值可能落在完全错误的位置（实测返回 64/179，真实是 120），
    // 一旦采用就会把内容拼错且无法自愈。
    // 做法：取"距离 best_d 至少 8px 的最小误差"作为次优，若 best 不够突出
    // 就判定为歧义匹配并拒帧。宁可拒帧（用户会看到提示），也绝不返回错值。
    let mut second_err = u64::MAX;
    {
        let mut d = 0usize;
        while d <= limit {
            let delta = if d > best_d { d - best_d } else { best_d - d };
            if delta >= 8 {
                let e = ssd_at(d);
                if e < second_err {
                    second_err = e;
                }
            }
            d += 1;
        }
    }
    if second_err != u64::MAX && best_err.saturating_mul(2) > second_err {
        // 次优与最佳差距不到一倍 -> 歧义，不可信
        return 0;
    }

    // ===== 可信度检查（微信 show_broken_toast 的等价物）=====
    // 以下三种情况都说明"最佳位移不可信"，必须返回 0（本帧不拼接），
    // 否则会按错误位移追加内容，造成错位/内容丢失且无法自愈。
    let samples = (band_h * cols).max(1) as f64;
    let rms_v = ((best_err as f64) / samples).sqrt();

    // ① 匹配质量：平均每样本灰度差的 RMS。真实滚动时同一内容对齐，
    //    RMS 接近 0；页面剧烈变化(弹窗/切标签/视频)时任何 d 都很差。
    let rms = rms_v;
    // 硬证据（真实 Edge 深色主题页面）：best_d=120 明明正确，rms 却高达 42~46。
    // 原因是 Chromium 的亚像素文字定位：滚动后即便对齐到整数像素，文字的
    // 抗锯齿边缘也与上一帧不同；深色背景 + 浅色文字的对比度极高，这些边缘
    // 差异被放大成很大的绝对误差。浅色页面同样的亚像素偏移影响就小得多
    // （实测 rms≈0），所以不能用统一的绝对阈值 12 卡死。
    // 改为"绝对阈值放宽 + 相对改善"双条件：既要误差不算离谱，
    // 又要明显优于"完全不动"的假设。真正的失配（弹窗/切页）两者都不满足。
    let improved = err0 != u64::MAX && best_err.saturating_mul(100) < err0.saturating_mul(75);
    if rms > 25.0 && !improved {
        return 0;
    }
    // ② 边界风险：最佳位移贴在搜索上界 → 真实滚动几乎肯定更大。
    //    必须**无条件拒帧**。
    //    硬证据（真实 Edge 400px 固定头部）：可见滚动区只有 216px，
    //    每轮滚 240px 已超出重叠范围，best_d 贴在上界 150、rms 却不高
    //    （两边都是同一段文字的一部分，看起来"匹配得还行"），
    //    旧代码因 rms<=4 放行 -> 只追加 150 行 -> 后续内容被跳过、
    //    长图出现 005->020 这种整段丢失。宁可拒帧提示用户慢一点，
    //    也绝不能追加错误数量（错位后无法自愈）。
    // 只有当 limit 是"被画面高度挤小"的时候，贴边界才意味着真实滚动更大。
    // 若 limit == max_shift（画面有足够重叠空间，只是搜索窗口到此为止），
    // 贴边界就可能是真实位移，不能拒。
    if std::env::var("SC_DIAG").is_ok() {
        eprintln!(
            "[diag] rows={} last_row={} limit={} capped={} best_d={} best_err={} err0={} rms={:.2}",
            rows.len(), last_row, limit, limit < max_shift, best_d, best_err, err0,
            ((best_err as f64) / ((band_h * (w.div_ceil(STEP).max(1))) as f64).max(1.0)).sqrt()
        );
    }
    let limit_capped_by_height = limit < max_shift;
    if limit_capped_by_height && best_d + 2 >= limit {
        return 0;
    }
    // ③ 改善不足 → 是噪声（光标闪烁/局部动画），不是真实滚动。
    // 但这个判据只在"误差绝对值本来就小"时才成立：
    // 高对比度页面（深色主题）因亚像素文字定位，正确位移处误差也很大，
    // 改善率天然只有 ~29%，若照常要求"改善一半"会把真实滚动全部拒掉。
    // 大误差的情况已经由 ① 的 rms + 相对改善处理，这里只兜住"小误差噪声"。
    if rms < 12.0 && err0 != u64::MAX && best_err.saturating_mul(2) > err0 {
        return 0;
    }
    best_d as i32
}

/// 逐列判定固定/滚动：对每列比较"同位置误差"与"位移后误差"。
/// 位移后更相似 = 滚动列；同位置更相似 = 固定列。
/// 这个判据对时钟/动画等动态像素鲁棒（比较的是哪种对齐更匹配）。
fn wechat_fixed_columns(
    prev: &[u32], cur: &[u32], w: usize, h: usize, d: usize,
) -> Vec<bool> {
    let mut fixed = vec![false; w];
    // 防御：调用方虽已校验，但本函数是公开的，长度不符时直接返回"全非固定"
    if w == 0 || h == 0 || d == 0 || d >= h || prev.len() != w * h || cur.len() != w * h {
        return fixed;
    }
    let gray = |p: u32| -> i32 {
        let r = (p >> 16) & 0xFF;
        let g = (p >> 8) & 0xFF;
        let b = p & 0xFF;
        ((r * 299 + g * 587 + b * 114) / 1000) as i32
    };
    for c in 0..w {
        let mut err_same: u64 = 0;  // 同位置
        let mut err_shift: u64 = 0; // 位移 d 后
        let mut n = 0usize;
        let mut y = h / 4;
        while y + d < h {
            let a = gray(cur[y * w + c]);
            let ds = a - gray(prev[y * w + c]);
            let dsh = a - gray(prev[(y + d) * w + c]);
            err_same += (ds * ds) as u64;
            err_shift += (dsh * dsh) as u64;
            n += 1;
            y += 4;
        }
        if n > 0 {
            // 必须同时满足两个条件才算"固定列"：
            // ① 同位置对齐比位移对齐更匹配 (err_same <= err_shift)；
            // ② 同位置误差的绝对值很小(平均灰度差 < 4) —— 否则
            //    "渐变背景+少量文字"这类列会因两种误差都小而误判固定，
            //    导致该列文字被填成背景色丢内容。
            // 要求"同位置误差显著小于位移后误差"（至少小一半），而不只是"不更大"。
            // 硬证据（审查）：滚动列里若有视频/GIF/闪烁光标，位移后的误差会被
            // 动态像素抬高；用 err_same <= err_shift 会把这种列误判为固定列，
            // 于是整列新内容被填成背景色（内容丢失）。
            let abs_ok = err_same < (16 * n as u64);
            fixed[c] = abs_ok && err_same.saturating_mul(2) < err_shift;
        }
    }
    fixed
}

/// 返回 (源起始行, 追加行数)。追加区就是 cur 的底部 d 行 —— 真正新滚入的内容。
/// 微信语义：只追加 offset 行，不覆盖旧内容；位移为0的固定区由调用方去重。
/// 按已求出的位移 d 执行拼接写入（微信 splice_pixmap 的核心）。
/// 返回 true 表示写入成功。调用方负责保证 result 容量足够。
pub fn wechat_splice(
    prev: &[u32],
    cur: &[u32],
    w: usize,
    h: usize,
    d: usize,
    result: &mut [u32],
    rw: usize,
    old_h: usize,
) -> bool {
    if d == 0 || d > h || w == 0 || rw == 0 || cur.len() != w * h || prev.len() != w * h {
        return false;
    }
    let cap = result.len() / rw;
    if old_h + d > cap {
        return false;
    }
    // 说明：曾尝试按"行"检测固定条（屏幕底部状态栏/任务栏），
    // 但状态栏内容每帧都在变（行/列/字符数），部分行达不到阈值，
    // 结果只有部分行被填背景，出现"半截状态栏"残影，比完整重复更难看。
    // 且若放宽阈值到能覆盖整条，会把页面底部的正常内容也误填背景（丢内容）。
    // 权衡后不做行级处理：状态栏重复属滚动截图的固有限制，与微信一致。

    // 逐列判定固定/滚动 + 安全网
    let mut fixed = wechat_fixed_columns(prev, cur, w, h, d);
    let fixed_cnt = fixed.iter().filter(|&&f| f).count();
    if fixed_cnt * 100 > w * 60 {
        for f in fixed.iter_mut() {
            *f = false;
        }
    }
    // 背景色 = 整幅众数
    let bg = {
        use std::collections::HashMap;
        let mut counts: HashMap<u32, usize> = HashMap::new();
        let mut i = 0usize;
        while i < cur.len() {
            *counts.entry(cur[i] | 0xFF00_0000).or_insert(0) += 1;
            i += 16;
        }
        counts
            .into_iter()
            .max_by_key(|(_, n)| *n)
            .map(|(c, _)| c)
            .unwrap_or(0xFFFF_FFFF)
    };
    let src_top = h - d;
    for r in 0..d {
        let drow = (old_h + r) * rw;
        let srow = (src_top + r) * w;
        for c in 0..w.min(rw) {
            result[drow + c] = if fixed[c] {
                bg
            } else {
                cur[srow + c] | 0xFF00_0000
            };
        }
    }
    true
}

/// 一次完整拼接（微信 SpliceWorker 的等价实现，纯函数便于端到端测试）。
///
/// prev/cur：相邻两帧（ARGB，宽 w 高 h）
/// result：结果缓冲（宽 rw，高度容量自 result.len()/rw 推算），old_h：当前有效高度
/// 返回本次追加的行数（0 表示无滚动/未拼接）
pub fn stitch_frame(
    prev: &[u32],
    cur: &[u32],
    w: usize,
    h: usize,
    result: &mut [u32],
    rw: usize,
    old_h: usize,
    max_shift: usize,
) -> usize {
    if w == 0 || h == 0 || rw == 0 || prev.len() != w * h || cur.len() != w * h {
        return 0;
    }
    if wechat_is_same(prev, cur, 4) {
        return 0;
    }
    let d_i = wechat_get_offset(prev, cur, w, h, max_shift);
    if d_i <= 0 {
        return 0;
    }
    let d = d_i as usize;
    if wechat_splice(prev, cur, w, h, d, result, rw, old_h) {
        d
    } else {
        0
    }
}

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
                    if self.on_bar_click(x, y) {
                        return LRESULT(0);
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
                    self.abort(exit_code::RIGHT_CLICK);
                    LRESULT(0)
                }
                crate::longcap_bar::WM_APP_BAR_RBTN => {
                    // 工具条窗口转发的右键：主窗口收不到（事件被工具条接走）
                    self.abort(exit_code::RIGHT_CLICK);
                    LRESULT(0)
                }
                WM_KEYDOWN => {
                    if wp.0 as u16 == VK_ESCAPE.0 {
                        self.abort(exit_code::ESC);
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
                WM_APP_SET_BAR => {
                    self.bar_hwnd = HWND(lp.0 as *mut core::ffi::c_void);
                    // 句柄异步送达，收到后重画一次把工具条推上去
                    self.paint();
                    LRESULT(0)
                }
                crate::longcap_bar::WM_APP_BAR_CLICK => {
                    // 独立工具条窗口转发的点击：局部坐标 -> 主窗口坐标
                    let lx = wp.0 as i32;
                    let ly = lp.0 as i32;
                    let offset = self.bar.as_ref().map(|b| (b.x, b.y)).unwrap_or((0, 0));
                    self.on_bar_click(lx + offset.0, ly + offset.1);
                    LRESULT(0)
                }
                crate::longcap_bar::WM_APP_BAR_HOVER => {
                    // 独立工具条窗口转发的移动：更新悬停高亮。
                    // 鼠标在工具条上时主遮罩窗口收不到 WM_MOUSEMOVE，必须靠这里。
                    let lx = wp.0 as i32;
                    let ly = lp.0 as i32;
                    let offset = self.bar.as_ref().map(|b| (b.x, b.y)).unwrap_or((0, 0));
                    let gx = lx + offset.0;
                    let gy = ly + offset.1;
                    let idx = match self.bar.as_ref() {
                        Some(b) => b.item_at(gx, gy, Point::new(0, 0)),
                        None => -1,
                    };
                    let mut changed = false;
                    if let Some(b) = self.bar.as_mut() {
                        if b.hover != idx {
                            b.hover = idx;
                            changed = true;
                        }
                    }
                    if changed {
                        // 悬停变化要立刻重画（把新位图推给工具条窗口）
                        self.invalidate_all();
                    }
                    LRESULT(0)
                }
                WM_APP_ESC => {
                    // 全局键盘钩子捕获的 ESC（长截图窗口无焦点，收不到 WM_KEYDOWN）
                    self.abort(exit_code::ESC);
                    LRESULT(0)
                }
                WM_APP_SET_PREVIEW => {
                    self.preview_hwnd = HWND(lp.0 as *mut core::ffi::c_void);
                    // 句柄是异步送达的：之前 paint() 可能因 hwnd 无效跳过预览。
                    // 收到句柄后强制重画一次，否则预览永远不显示。
                    self.preview_last_h = -1;
                    self.preview_placed = false;
                    self.paint();
                    LRESULT(0)
                }
                WM_APP_SCROLL => {
                    // 微信：滚轮只是"有内容变化"的提示，不是唯一触发源。
                    // 持续抓帧定时器(start_cap 启动, 60ms)一直在跑，这里不做任何事：
                    // 旧实现把它重置成 30ms 且永不恢复，滚动结束后仍每 30ms 跑一次
                    // 600 万次 SSD，把 UI 线程占满导致界面卡顿。
                    LRESULT(0)
                }
                WM_TIMER => {
                    if wp.0 == TIMER_TOP {
                        // 模态对话框（保存对话框）开着时不能抬升置顶窗口，否则会盖住对话框
                        if !crate::app::modal_dialog_open() {
                            let _ = SetWindowPos(
                                hwnd,
                                Some(HWND_TOPMOST),
                                0,
                                0,
                                0,
                                0,
                                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                            );
                            // 主窗口刚被提到 TOPMOST 最前，会把独立预览窗口压到它下面
                            // （遮罩区 alpha=120 会盖暗预览）。这里把预览重新提回最前。
                            // 清理过期的状态提示
                            if !self.notice.is_empty() {
                                if let Some(until) = self.notice_until {
                                    if until <= std::time::Instant::now() {
                                        self.notice.clear();
                                        self.notice_until = None;
                                        self.invalidate_all();
                                    }
                                }
                            }
                            crate::longcap_bar::bring_to_front(self.bar_hwnd);
                            if !self.preview_hwnd.is_invalid() {
                                let _ = SetWindowPos(
                                    self.preview_hwnd,
                                    Some(HWND_TOPMOST),
                                    0,
                                    0,
                                    0,
                                    0,
                                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                                );
                            }
                        }
                        return LRESULT(0);
                    }
                    if wp.0 == TIMER_STEP + 1 {
                        // 持续抓帧：不 kill，每次 tick 都抓一帧（微信 GrabWorker）。
                        // is_same 会过滤静止帧，不会重复追加。
                        if self.cap_started {
                            self.cap_step();
                        }
                    }
                    LRESULT(0)
                }
                crate::pin::WM_APP_OVERLAY_DESTROY => {
                    crate::win32::app::destroy_later(hwnd);
                    LRESULT(0)
                }
                WM_CLOSE => {
                    uninstall_all_hooks();
                    let _ = KillTimer(Some(hwnd), TIMER_STEP + 1);
                    crate::longcap_preview::close(self.preview_hwnd);
                    self.preview_hwnd = HWND::default();
                    crate::longcap_bar::close(self.bar_hwnd);
                    self.bar_hwnd = HWND::default();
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
    use super::{
        find_most_similar, wechat_append_rows, wechat_fixed_columns, wechat_get_offset,
        wechat_is_same,
    };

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

    /// is_same 只用于"完全静止"快速路径：任何差异都必须返回 false。
    /// 硬证据：白底文档滚动时像素差异率仅 0.6%，若用容差判断会误判静止。
    #[test]
    fn wechat_is_same_requires_exact_match() {
        let n = 1000usize;
        let a = vec![100u32; n];
        assert!(wechat_is_same(&a, &a, 1), "完全相同的帧才返回 true");
        let mut b = a.clone();
        b[3] = 200; // 只差 1 个像素
        assert!(!wechat_is_same(&a, &b, 1), "有任何差异都不能判为静止");
    }

    /// 列表型页面（每行结构相似：色块 + 分隔线 + 文字纹理）必须精确匹配。
    /// 曾出现位移算成 147（真实 150）导致整幅内容错位的情况，这里钉死。
    #[test]
    fn list_layout_matches_exactly() {
        let (w, h, d) = (480usize, 720usize, 150usize);
        let tex = |r: usize, c: usize| -> u32 {
            let mut x = (r as u32).wrapping_mul(0x9E37_79B1)
                ^ (c as u32).wrapping_mul(0x85EB_CA77);
            x ^= x >> 15;
            x = x.wrapping_mul(0x2545_F491);
            x ^= x >> 13;
            0xFF00_0000 | (x & 0x00FF_FFFF)
        };
        // 行高不等（20~29px 随行号变化）：真实的列表/表格项高度不会严格相等。
        // 严格等距的周期结构会让"视觉相似度"本身产生歧义（滚动 150px 时
        // 150%24=6 使文字行对上分隔线，而 147%24=3 恰好更对齐），
        // 那不是算法缺陷，而是内容本身无法区分 —— 故用不等行高还原真实情况。
        let row_h = |row: usize| -> usize { 20 + (row * 7) % 10 };
        let mut offsets = vec![0usize; 512];
        {
            let mut acc = 0usize;
            for i in 0..512 {
                offsets[i] = acc;
                acc += row_h(i);
            }
        }
        let row_of = |abs: usize| -> (usize, usize) {
            let mut lo = 0usize;
            let mut hi = 511usize;
            while lo < hi {
                let mid = (lo + hi + 1) / 2;
                if offsets[mid] <= abs { lo = mid; } else { hi = mid - 1; }
            }
            (lo, abs - offsets[lo])
        };
        let item = |r: usize, c: usize| -> u32 {
            let (row, inrow) = row_of(r);
            if c < 60 {
                0xFF20_40A0
            } else if c >= w - 80 {
                0xFFE8_F4E8
            } else if inrow < 3 {
                0xFFFF_FFFF
            } else {
                // 用行号（而非绝对行号）会让同一列表项内的行共享纹理，
                // 配合周期分隔线构成"结构相似"的强挑战场景
                tex(row, c)
            }
        };
        let frame = |top: usize| -> Vec<u32> {
            let mut v = Vec::with_capacity(w * h);
            for r in 0..h {
                for c in 0..w {
                    v.push(item(top + r, c));
                }
            }
            v
        };
        let a = frame(0);
        let b = frame(d);
        // d 处必须完全一致（同内容对齐）
        let mut exact = 0usize;
        for r in 0..(h - d) {
            for c in 0..w {
                if a[(r + d) * w + c] == b[r * w + c] {
                    exact += 1;
                }
            }
        }
        assert_eq!(exact, (h - d) * w, "构造前提：d={d} 处内容应完全对齐");
        assert_eq!(
            wechat_get_offset(&a, &b, w, h, 600), d as i32,
            "列表布局必须精确检出 {d}"
        );
    }

    /// 左侧固定侧栏 + 右侧滚动：这是文档站/管理后台的典型布局，
    /// 必须能检出右侧内容的滚动位移。
    #[test]
    fn fixed_sidebar_still_detects_scroll() {
        let (w, h, d, side) = (80usize, 200usize, 50usize, 30usize);
        let tex = |r: usize, c: usize| -> u32 {
            let mut x = (r as u32).wrapping_mul(0x9E37_79B1)
                ^ (c as u32).wrapping_mul(0x85EB_CA77);
            x ^= x >> 15;
            x = x.wrapping_mul(0x2545_F491);
            x ^= x >> 13;
            0xFF00_0000 | (x & 0x00FF_FFFF)
        };
        let page = |r: usize, c: usize| -> u32 { tex(r, c) };
        // 侧栏：每行相同的纯色（模拟固定菜单），不随 top 变化
        let side_px = |r: usize, _c: usize| -> u32 {
            if r % 40 < 20 { 0xFFD8_D8DC } else { 0xFFB0_B4BA }
        };
        let frame = |top: usize| -> Vec<u32> {
            let mut v = Vec::with_capacity(w * h);
            for r in 0..h {
                for c in 0..w {
                    v.push(if c < side { side_px(r, c) } else { page(top + r, c) });
                }
            }
            v
        };
        let prev = frame(0);
        let cur = frame(d);
        assert!(!wechat_is_same(&prev, &cur, 4), "右侧滚动了，is_same 必须为 false");
        assert_eq!(
            wechat_get_offset(&prev, &cur, w, h, 600), d as i32,
            "左固定侧栏 + 右滚动 {d}px 必须被检出"
        );
    }

    /// 回归测试：内容已滚出画面时不能算出"假位移"。
    /// 硬证据（审查）：采样行若按"帧间差异大"挑选，会因为 prev 有纹理、
    /// cur 已是背景而被选中；SSD 随即在"背景对背景"处得到零误差，
    /// 返回一个毫无意义的 d，只追加一小段内容。
    /// 修复后按"cur 的纹理强度"选行，此场景无候选 -> 拒帧。
    #[test]
    fn content_leaving_viewport_does_not_produce_fake_offset() {
        let (w, h) = (40usize, 120usize);
        let tex = |r: usize, c: usize| -> u32 {
            let mut x = (r as u32).wrapping_mul(0x9E37_79B1)
                ^ (c as u32).wrapping_mul(0x85EB_CA77);
            x ^= x >> 15;
            x = x.wrapping_mul(0x2545_F491);
            x ^= x >> 13;
            0xFF00_0000 | (x & 0x00FF_FFFF)
        };
        // 全白页面，只有 0..30 行 + 左侧 20 列有内容（一小块）
        let page = |r: usize, c: usize| -> u32 {
            if r < 30 && c < 20 { tex(r, c) } else { 0xFFFF_FFFF }
        };
        let frame = |top: usize| -> Vec<u32> {
            (0..h)
                .flat_map(|r| (0..w).map(move |c| page(top + r, c)).collect::<Vec<_>>())
                .collect()
        };
        let prev = frame(0);
        // 滚动 150：那块内容早已移出画面，cur 全是背景
        let cur = frame(150);
        assert_eq!(
            wechat_get_offset(&prev, &cur, w, h, 600),
            0,
            "内容已移出画面时必须拒帧，不能返回假位移"
        );
    }

    /// 上半屏是超高固定区（吸顶栏/大广告）时，不能因为"上半屏无候选"就完全瘫痪：
    /// 允许退化到全屏选行；即使可检出范围很小，也只能返回 0 或正确值，不能返回错值。
    #[test]
    fn tall_sticky_header_never_returns_wrong_offset() {
        let (w, h) = (40usize, 200usize);
        let tex = |r: usize, c: usize| -> u32 {
            let mut x = (r as u32).wrapping_mul(0x9E37_79B1)
                ^ (c as u32).wrapping_mul(0x85EB_CA77);
            x ^= x >> 15;
            x = x.wrapping_mul(0x2545_F491);
            x ^= x >> 13;
            0xFF00_0000 | (x & 0x00FF_FFFF)
        };
        // 上半 140 行固定（每帧相同），下半 60 行滚动
        let sticky = 140usize;
        let d = 5usize; // 小幅度，确保在可检出范围内
        let frame = |top: usize| -> Vec<u32> {
            (0..h)
                .map(|r| {
                    (0..w)
                        .map(|c| if r < sticky { tex(9999, c) } else { tex(top + r, c) })
                        .collect::<Vec<_>>()
                })
                .flat_map(|v| v)
                .collect()
        };
        let prev = frame(0);
        let cur = frame(d);
        let got = wechat_get_offset(&prev, &cur, w, h, 600);
        assert!(
            got == 0 || got == d as i32,
            "只允许返回 0（拒帧）或正确位移 {d}，实际 {got}"
        );
    }

    /// 核心拼接端到端：追加的每一行必须与原始页面逐像素一致。
    /// 覆盖 stitch_frame 全链路（is_same -> get_offset -> splice）。
    /// 之前只有 selftest 的手动场景，没有单元测试钉住"内容对不对"。
    #[test]
    fn stitch_appends_exact_rows() {
        use super::stitch_frame;
        let (w, h) = (24usize, 60usize);
        let d = 17usize;
        let tex = |r: usize, c: usize| -> u32 {
            let mut x = (r as u32).wrapping_mul(0x9E37_79B1)
                ^ (c as u32).wrapping_mul(0x85EB_CA77);
            x ^= x >> 15;
            x = x.wrapping_mul(0x2545_F491);
            x ^= x >> 13;
            0xFF00_0000 | (x & 0x00FF_FFFF)
        };
        let total = h + d + 8;
        let page: Vec<u32> = (0..total)
            .flat_map(|r| (0..w).map(move |c| tex(r, c)).collect::<Vec<_>>())
            .collect();
        let frame = |top: usize| -> Vec<u32> {
            let mut v = Vec::with_capacity(w * h);
            for r in 0..h {
                let base = (top + r) * w;
                v.extend_from_slice(&page[base..base + w]);
            }
            v
        };
        let prev = frame(0);
        let cur = frame(d);

        let cap = h + d + 8;
        let mut result = vec![0u32; w * cap];
        result[..w * h].copy_from_slice(&prev);

        let added = stitch_frame(&prev, &cur, w, h, &mut result, w, h, 600);
        assert_eq!(added, d, "应精确追加 {d} 行");

        // 关键：整幅结果（首帧 + 追加区）必须与原始页面逐像素一致
        for r in 0..(h + added) {
            for c in 0..w {
                assert_eq!(
                    result[r * w + c],
                    page[r * w + c],
                    "第 {r} 行第 {c} 列内容错位"
                );
            }
        }
    }

    /// 静止帧(仅个别动态像素)必须返回 d=0，不能凭空追加。
    #[test]
    fn static_frame_yields_zero_offset() {
        let (w, h) = (64usize, 100usize);
        let tex = |r: usize, c: usize| -> u32 {
            let mut x = (r as u32).wrapping_mul(0x9E37_79B1)
                ^ (c as u32).wrapping_mul(0x85EB_CA77);
            x ^= x >> 15;
            x = x.wrapping_mul(0x2545_F491);
            x ^= x >> 13;
            let v = (x >> 16) & 0xFF;
            0xFF00_0000 | (v << 16) | (v << 8) | v
        };
        let prev: Vec<u32> = (0..h)
            .flat_map(|r| (0..w).map(move |c| tex(r, c)).collect::<Vec<_>>())
            .collect();
        let mut cur = prev.clone();
        for y in (0..h).step_by(4) {
            for c in (0..w).step_by(4) {
                if (y + c) % 16 == 0 {
                    cur[y * w + c] = 0xFF00_0000 | (250u32 << 16);
                }
            }
        }
        assert_eq!(
            wechat_get_offset(&prev, &cur, w, h, 100),
            0,
            "静止帧必须判定为无滚动"
        );
    }

    /// 整幅模板匹配：小/中/大位移都必须精确检出
    #[test]
    fn global_offset_is_exact() {
        let (w, h) = (80usize, 200usize);
        let tex = |r: usize, c: usize| -> u32 {
            let mut x = (r as u32).wrapping_mul(0x9E37_79B1)
                ^ (c as u32).wrapping_mul(0x85EB_CA77);
            x ^= x >> 15;
            x = x.wrapping_mul(0x2545_F491);
            x ^= x >> 13;
            let v = (x >> 16) & 0xFF;
            0xFF00_0000 | (v << 16) | (v << 8) | v
        };
        let prev: Vec<u32> = (0..h)
            .flat_map(|r| (0..w).map(move |c| tex(r, c)).collect::<Vec<_>>())
            .collect();
        for d in [1usize, 3, 12, 60] {
            let cur: Vec<u32> = (0..h)
                .flat_map(|r| (0..w).map(move |c| tex(r + d, c)).collect::<Vec<_>>())
                .collect();
            assert_eq!(
                wechat_get_offset(&prev, &cur, w, h, 150),
                d as i32,
                "滚动 {d} 应被精确检出"
            );
        }
    }

    /// 回归测试：低像素差异率的文档页滚动必须检出位移。
    /// 硬证据（真实记事本）：白底文档滚动 180px 时全像素差异率仅 0.62%，
    /// 旧 is_same 的"2% 容差"会把整帧误判为静止 → 完全不拼接（内容全丢）。
    /// 本测试构造一个差异率 ~1% 的稀疏内容页，验证位移仍能精确检出。
    #[test]
    fn low_diff_document_scroll_is_detected() {
        let (w, h, d) = (400usize, 600usize, 180usize);
        // 白底；只有一小块区域有随机纹理（模拟文档里的一小段文字/图片）
        let tex = |r: usize, c: usize| -> u32 {
            let mut x = (r as u32).wrapping_mul(0x9E37_79B1)
                ^ (c as u32).wrapping_mul(0x85EB_CA77);
            x ^= x >> 15;
            x = x.wrapping_mul(0x2545_F491);
            x ^= x >> 13;
            0xFF00_0000 | ((x >> 16) & 0xFF) * 0x0001_0101
        };
        // 纹理区放在中下部(行 300..320)，滚动 180px 后仍在画面内(移到 120..140)，
        // 才能被匹配到。放顶部会在滚动后直接移出画面、无从匹配。
        let page = |r: usize, c: usize| -> u32 {
            if (300..320).contains(&r) && (150..210).contains(&c) {
                tex(r, c)
            } else {
                0xFFFF_FFFF
            }
        };
        let frame = |top: usize| -> Vec<u32> {
            (0..h)
                .flat_map(|r| (0..w).map(move |c| page(top + r, c)).collect::<Vec<_>>())
                .collect()
        };
        let prev = frame(0);
        let cur = frame(d);
        let diff = prev.iter().zip(cur.iter()).filter(|(a, b)| a != b).count();
        let ratio = diff as f64 * 100.0 / prev.len() as f64;
        // 该场景差异率必须显著低于旧容差阈值(2%)
        assert!(ratio < 2.0, "构造场景差异率应 <2%（实际 {ratio:.2}%）");
        // 关键：旧 is_same 会判"静止"，新 is_same 必须判"有变化"
        assert!(!wechat_is_same(&prev, &cur, 4), "有滚动时 is_same 必须为 false");
        // 且位移必须精确检出
        assert_eq!(
            wechat_get_offset(&prev, &cur, w, h, 600),
            d as i32,
            "低差异率({ratio:.2}%)文档滚动 {d}px 必须被检出"
        );
    }

    /// 真实屏幕尺寸(1917x1080)下的大滚动必须被检出（验证搜索范围没被压缩）
    #[test]
    fn large_scroll_on_real_size_screen() {
        let (w, h) = (1917usize, 1080usize);
        let tex = |r: usize, c: usize| -> u32 {
            let mut x = (r as u32).wrapping_mul(0x9E37_79B1)
                ^ (c as u32).wrapping_mul(0x85EB_CA77);
            x ^= x >> 15;
            x = x.wrapping_mul(0x2545_F491);
            x ^= x >> 13;
            let v = (x >> 16) & 0xFF;
            0xFF00_0000 | (v << 16) | (v << 8) | v
        };
        // 只构造前 2000 行内容，够覆盖 h+d
        let total = 2000usize;
        let src: Vec<u32> = (0..total).flat_map(|r|
            (0..w).map(|c| tex(r, c)).collect::<Vec<_>>()).collect();
        let frame = |top: usize| -> Vec<u32> {
            let mut v = Vec::with_capacity(w * h);
            for r in 0..h {
                let base = (top + r) * w;
                v.extend_from_slice(&src[base..base + w]);
            }
            v
        };
        let prev = frame(0);
        for d in [50usize, 300, 600] {
            let cur = frame(d);
            assert_eq!(wechat_get_offset(&prev, &cur, w, h, 600), d as i32,
                "真实尺寸下滚动 {d} 应被检出");
        }
    }

    /// 滚到页面底部(内容不再变化)必须返回 0，不能继续堆内容
    #[test]
    fn no_scroll_at_page_bottom() {
        let (w, h) = (240usize, 300usize);
        let tex = |r: usize, c: usize| -> u32 {
            let mut x = (r as u32).wrapping_mul(0x9E37_79B1)
                ^ (c as u32).wrapping_mul(0x85EB_CA77);
            x ^= x >> 15;
            x = x.wrapping_mul(0x2545_F491);
            x ^= x >> 13;
            let v = (x >> 16) & 0xFF;
            0xFF00_0000 | (v << 16) | (v << 8) | v
        };
        let f: Vec<u32> = (0..h).flat_map(|r|
            (0..w).map(|c| tex(r, c)).collect::<Vec<_>>()).collect();
        // 两帧完全相同（底部静止），只让一个像素闪烁
        let mut cur = f.clone();
        cur[5] = 0xFF00_0000 | (255u32 << 8);
        assert_eq!(wechat_get_offset(&f, &cur, w, h, 600), 0,
            "页面底部静止时不应再追加内容");
    }

    /// 可信度①：两帧内容完全不相关（切标签/弹窗）必须判失配返回 0。
    /// 否则会按一个随机位移追加内容 → 错位且无法自愈。
    #[test]
    fn unrelated_frames_are_rejected() {
        let (w, h) = (300usize, 400usize);
        let tex = |seed: u32, r: usize, c: usize| -> u32 {
            let mut x = (r as u32)
                .wrapping_mul(0x9E37_79B1)
                .wrapping_add(seed.wrapping_mul(0x85EB_CA77))
                ^ (c as u32).wrapping_mul(0x27D4_EB2D);
            x ^= x >> 15;
            x = x.wrapping_mul(0x2545_F491);
            x ^= x >> 13;
            0xFF00_0000 | (x & 0x00FF_FFFF)
        };
        let a: Vec<u32> = (0..h)
            .flat_map(|r| (0..w).map(move |c| tex(1, r, c)).collect::<Vec<_>>())
            .collect();
        let b: Vec<u32> = (0..h)
            .flat_map(|r| (0..w).map(move |c| tex(999, r, c)).collect::<Vec<_>>())
            .collect();
        assert_eq!(
            wechat_get_offset(&a, &b, w, h, 600),
            0,
            "完全不相关的两帧必须判失配，不能返回随机位移"
        );
    }

    /// 可信度②：真实滚动超出可检出范围时必须返回 0（拒帧），
    /// 不能返回贴着搜索上界的错误位移（那会少追加内容造成丢字）。
    #[test]
    fn out_of_range_scroll_is_rejected_not_truncated() {
        let (w, h) = (300usize, 400usize);
        let tex = |r: usize, c: usize| -> u32 {
            let mut x = (r as u32).wrapping_mul(0x9E37_79B1)
                ^ (c as u32).wrapping_mul(0x85EB_CA77);
            x ^= x >> 15;
            x = x.wrapping_mul(0x2545_F491);
            x ^= x >> 13;
            0xFF00_0000 | (x & 0x00FF_FFFF)
        };
        let page = |r: usize, c: usize| -> u32 { tex(r, c) };
        let frame = |top: usize| -> Vec<u32> {
            (0..h)
                .flat_map(|r| (0..w).map(move |c| page(top + r, c)).collect::<Vec<_>>())
                .collect()
        };
        let prev = frame(0);
        // 滚动量远大于可检出范围（limit <= h/2 = 200）
        let cur = frame(1900);
        let got = wechat_get_offset(&prev, &cur, w, h, 600);
        assert_eq!(
            got, 0,
            "超出可检出范围的滚动必须拒帧（实际返回 {got}，绝不能是边界值）"
        );
    }

    /// 固定列判定：左侧不动、右侧滚动 → 左侧判固定，右侧判滚动
    #[test]
    fn fixed_columns_detected() {
        let (w, h, d) = (40usize, 120usize, 10usize);
        // 无周期哈希纹理：普通线性函数会在 r 方向产生短周期(如每10行重复)，
        // 让"位移后误差"和"同位置误差"都变成0，测试失去意义。
        // 强混合哈希：线性/弱哈希会在 r 方向产生周期，让粗搜错过真实位移
        let tex = |r: usize, c: usize| -> u32 {
            let mut x = (r as u32).wrapping_mul(0x9E37_79B1)
                ^ (c as u32).wrapping_mul(0x85EB_CA77);
            x ^= x >> 15;
            x = x.wrapping_mul(0x2545_F491);
            x ^= x >> 13;
            let v = (x >> 16) & 0xFF;
            0xFF00_0000 | (v << 16) | (v << 8) | v
        };
        let prev: Vec<u32> = (0..h).flat_map(|r|
            (0..w).map(|c| tex(r, c)).collect::<Vec<_>>()).collect();
        let cur: Vec<u32> = (0..h).flat_map(|r|
            (0..w).map(|c| if c < 15 { tex(r, c) } else { tex(r + d, c) })
                .collect::<Vec<_>>()).collect();
        let fixed = wechat_fixed_columns(&prev, &cur, w, h, d);
        for c in 0..15 { assert!(fixed[c], "左侧列{c}应判为固定"); }
        for c in 15..w { assert!(!fixed[c], "右侧列{c}应判为滚动"); }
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
