//! 全屏遮罩截图窗口（对应 Win/WinFull.cpp + CutMask.cpp + PixelInfo.cpp）
//!
//! 性能要点：
//! * 普通窗口 + 直接 GDI 位块传送（不是分层窗口），4K 全屏重绘 ~1ms
//! * 预生成"变暗图层"，遮罩每次只是一次不透明拷贝，无需像素级 alpha 混合
//! * 只有选区内部才合成图形层；工具条直接矢量绘制在同一窗口内

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::app::{cmd, exit_code};
use crate::canvas::{Canvas, CanvasAction};
use crate::geom::{Point, Rect, RectF};
use crate::shapes::{Kind, Style};
use crate::textedit::{self, TextEditor};
use crate::ui::{self, HoverKind, MainBar, SubBar, Tooltip};
use crate::util;
use crate::win32::gdi::Bitmap;
use crate::win32::gfx::{self, Graphics, Pen};
use crate::win32::window::{self, scale, Cursor, Handler, Window};

pub const ST_START: i32 = 0;
pub const ST_MASK: i32 = 1;
pub const ST_TOOL: i32 = 2;

const TIMER_HOVER: usize = 1;
const TIMER_TOPMOST: usize = 3;
const TIMER_AUTOEXIT: usize = 4;
const TIMER_AUTO: usize = 5;
/// 右键单击"延迟退出"用的定时器：为了能识别双击右键，单击退出必须等过
/// 系统双击间隔，否则第一次按下就退出了、根本收不到 WM_RBUTTONDBLCLK。
const TIMER_RBTN: usize = 6;
/// 显示工具栏后的"再确认"定时器：若那一帧没画上去，稍后再强制重绘一次
const TIMER_BAR_RECHECK: usize = 7;
/// 文本插入光标闪烁定时器
const TIMER_CARET: usize = 8;

pub struct Overlay {
    pub hwnd: HWND,
    /// 虚拟屏幕原点（物理像素）
    pub ox: i32,
    pub oy: i32,
    pub w: i32,
    pub h: i32,
    back: Option<Bitmap>,
    pub canvas: Canvas,
    pub mask: Rect,
    pub win_rects: Vec<Rect>,
    pub win_hwnds: Vec<HWND>,
    pub state: i32,
    pub cursor: Cursor,
    pub bar: Option<MainBar>,
    pub bar_visible: bool,
    pub sub: Option<SubBar>,
    pos_press: Point,
    mouse_state: u32,
    pixel_info: bool,
    pi_rect: Rect,
    pi_cursor: Point,
    pi_dirty: Rect,
    hover_timer_on: bool,
    last_mask: Rect,
    last_text_rect: Rect,
    editor: Option<TextEditor>,
    editor_shape: Option<usize>,
    /// 插入光标当前是否可见（闪烁用）
    caret_on: bool,
    dragging: bool,
    pub custom_cap: i32,
    scale_s: f32,
    first_painted: bool,
    logged_first_frame: bool,
    auto_step: i32,
    auto_dir: String,
    auto_visited: Vec<Rect>,
    trace: Vec<String>,
    /// 右键已按下、等待确认是单击（退出）还是双击（复制到剪贴板）
    rbtn_pending: bool,
    /// 右键双击已复制到剪贴板，等这次右键的 WM_RBUTTONUP 到了再退出
    /// （避免提前退出后 UP 落到下面的窗口，触发对方的右键菜单）
    rbtn_after_copy: bool,
    /// 工具栏显示后还要脉冲重刷的次数（远程桌面/远程控制下画面传输可能丢帧）
    bar_recheck_left: u8,
    /// 各工具二级子栏的选项快照（切走再切回同一工具时恢复上次的选项）
    sub_states: Vec<(i32, ui::SubBarState)>,
    /// 选择模式下正在拖动选区（移动/缩放选区，而不是拖图形）
    mask_dragging: bool,
}

pub fn create() -> Option<HWND> {
    Overlay::create()
}

impl Overlay {
    pub fn create() -> Option<HWND> {
        let vr = window::virtual_screen();
        let w = vr.right - vr.left;
        let h = vr.bottom - vr.top;
        let bg = match crate::win32::gdi::capture_screen(vr.left, vr.top, w, h) {
            Some(b) => b,
            None => {
                window::log("capture_screen 失败");
                return None;
            }
        };

        // 预生成变暗背景（黑色 120/255 覆盖后的不透明图）
        if let Ok(path) = std::env::var("SC_DUMP_BG") {
            let _ = crate::win32::gdi::save_png(&path, &bg, 6);
        }
        let canvas = Canvas::new(bg);

        let ov = Overlay {
            hwnd: HWND::default(),
            ox: vr.left,
            oy: vr.top,
            w,
            h,
            back: None,
            canvas,
            mask: Rect::ZERO,
            win_rects: Vec::new(),
            win_hwnds: Vec::new(),
            state: ST_START,
            cursor: Cursor::Cross,
            bar: None,
            bar_visible: false,
            sub: None,
            pos_press: Point::new(0, 0),
            mouse_state: 0,
            pixel_info: true,
            pi_rect: Rect::ZERO,
            pi_cursor: Point::new(0, 0),
            pi_dirty: Rect::ZERO,
            hover_timer_on: false,
            last_mask: Rect::ZERO,
            last_text_rect: Rect::ZERO,
            editor: None,
            editor_shape: None,
            caret_on: true,
            dragging: false,
            custom_cap: cmd().custom_cap,
            scale_s: scale(),
            first_painted: false,
            logged_first_frame: false,
            auto_step: 0,
            auto_dir: String::new(),
            auto_visited: Vec::new(),
            trace: Vec::new(),
            rbtn_pending: false,
            rbtn_after_copy: false,
            bar_recheck_left: 0,
            sub_states: Vec::new(),
            mask_dragging: false,
        };
        let hwnd = Window::create(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            WS_POPUP,
            RECT {
                left: vr.left,
                top: vr.top,
                right: vr.right,
                bottom: vr.bottom,
            },
            None,
            Box::new(ov),
            windows::core::w!("ScreenCapture"),
        );
        if hwnd.is_invalid() {
            window::log("CreateWindowExW 失败");
            return None;
        }
        window::log(&format!("窗口创建 hwnd={:?}", hwnd.0));
        unsafe {
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), vr.left, vr.top, w, h, SET_WINDOW_POS_FLAGS(0));
            let _ = PostMessageW(Some(hwnd), window::WM_APP_INIT, WPARAM(0), LPARAM(0));
        }
        Some(hwnd)
    }

    // ------------------------------------------------------------ 几何

    fn local(&self, x: i32, y: i32) -> Point {
        Point::new(x - self.ox, y - self.oy)
    }

    /// 把遮罩重新插回置顶组最前（其它置顶窗口/气泡会插到前面）
    fn raise_topmost(&self) {
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }

    fn trace(&mut self, s: String) {
        if window::log_on() {
            self.trace.push(s);
            if self.trace.len() > 40 {
                self.trace.remove(0);
            }
        }
    }

    fn invalidate(&self, r: Rect) {
        if r.is_empty() {
            return;
        }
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

    /// 失效一个"屏幕坐标"矩形（气泡返回的是屏幕坐标）
    fn invalidate_screen(&self, r: Rect) {
        if r.is_empty() {
            return;
        }
        self.invalidate(r.translated(-self.ox, -self.oy));
    }

    fn hide_tip(&self) {
        let r = Tooltip::hide();
        self.invalidate_screen(r);
    }

    fn show_tip(&self, name: &str) {
        let r = ui::tooltip_for(name);
        self.invalidate_screen(r);
    }

    fn show_tip_text(&self, text: &str) {
        let p = window::screen_cursor_pos();
        let r = Tooltip::show(text, p.x, p.y);
        self.invalidate_screen(r);
    }

    fn invalidate_all(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    // ------------------------------------------------------------ 样式

    fn style_for(&self, kind: Kind) -> Style {
        let mut st = Style {
            fill: false,
            color: gfx::rgb(255, 0, 0),
            stroke: 2.0 * self.scale_s,
            bold: false,
            italic: false,
            transparent: false,
        };
        if let Some(sub) = self.sub.as_ref() {
            st.stroke = sub.stroke();
            st.bold = sub.check_state("bold");
            st.italic = sub.check_state("italic");
            st.transparent = sub.check_state("lineTransparent");
            if sub.color.is_some() {
                st.color = sub.color();
            }
            st.fill = match kind {
                Kind::Rect => sub.check_state("rectFill"),
                Kind::Ellipse => sub.check_state("ellipseFill"),
                Kind::Arrow => sub.check_state("arrowFill"),
                Kind::Number => sub.check_state("numberFill"),
                Kind::MosaicRect | Kind::MosaicLine => true,
                _ => false,
            };
            if kind == Kind::Line && st.transparent {
                // 半透明线条：alpha 128
                let (r, g, b) = gfx::rgb_of(st.color);
                st.color = gfx::argb(128, r, g, b);
            }
        }
        st
    }

    fn current_new_kind(&self) -> Option<Kind> {
        match self.state {
            3 => Some(Kind::Rect),
            4 => Some(Kind::Ellipse),
            5 => Some(Kind::Arrow),
            6 => Some(Kind::Number),
            7 => Some(Kind::Line),
            8 => Some(Kind::Text),
            // 马赛克/橡皮擦都有子栏：从子栏读取当前选项
            9 | 10 => self.sub.as_ref().map(|s| s.new_kind()),
            _ => None,
        }
    }

    // ------------------------------------------------------------ 选区

    fn init_win_rects(&mut self) {
        self.win_rects.clear();
        self.win_hwnds.clear();
        collect_windows(self);
    }

    fn mask_press(&mut self, x: i32, y: i32) {
        self.pos_press = Point::new(x, y);
        self.change_rect_mask(x, y);
    }

    fn mask_drag(&mut self, x: i32, y: i32) {
        if self.state == ST_START {
            if x == self.pos_press.x && y == self.pos_press.y {
                return;
            }
            let old = self.mask;
            self.mask
                .set_coords(self.pos_press.x, self.pos_press.y, x, y);
            self.invalidate_mask_change(old);
        } else if self.state == ST_TOOL || self.state == 11 {
            if self.mouse_state == 0 {
                self.move_mask_rect(x, y);
            } else {
                self.change_rect_mask(x, y);
            }
        }
    }

    fn mask_move(&mut self, x: i32, y: i32) {
        if self.state == ST_START {
            for r in &self.win_rects {
                if r.contains(Point::new(x, y)) {
                    if self.mask == *r {
                        return;
                    }
                    let old = self.mask;
                    self.mask = *r;
                    self.invalidate_mask_change(old);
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
        let old = self.mask;
        self.mask.x = tx;
        self.mask.y = ty;
        self.invalidate_mask_change(old);
    }

    fn change_rect_mask(&mut self, x: i32, y: i32) {
        let old = self.mask;
        match self.mouse_state {
            1 => self.mask.set_coords(x, y, self.mask.right(), self.mask.bottom()),
            2 => {
                self.mask.set_coords(self.mask.x, y, self.mask.right(), self.mask.bottom());
            }
            3 => self.mask.set_coords(self.mask.x, y, x, self.mask.bottom()),
            4 => {
                self.mask.set_coords(self.mask.x, self.mask.y, x, self.mask.bottom());
            }
            5 => self.mask.set_coords(self.mask.x, self.mask.y, x, y),
            6 => self.mask.set_coords(self.mask.x, self.mask.y, self.mask.right(), y),
            7 => self.mask.set_coords(x, self.mask.y, self.mask.right(), y),
            8 => self.mask.set_coords(x, self.mask.y, self.mask.right(), self.mask.bottom()),
            _ => {}
        }
        self.invalidate_mask_change(old);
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

    // ------------------------------------------------------------ 保存

    fn target_image(&self) -> Bitmap {
        let m = self.mask;
        self.canvas.target_image(&m)
    }

    fn copy_to_clipboard(&mut self) {
        let img = self.target_image();
        util::img_to_clipboard(&img);
    }

    fn save_to_clipboard(&mut self) {
        self.copy_to_clipboard();
        crate::win32::app::quit(exit_code::CLIPBOARD);
    }

    fn save_to_file(&mut self) {
        let img = self.target_image();
        if util::save_to_file(&img, Some(self.hwnd)) {
            crate::win32::app::quit(exit_code::SAVE_FILE);
        }
    }

    // ------------------------------------------------------------ 工具条

    fn show_bar(&mut self) {
        let was_visible = self.bar_visible;
        if self.bar.is_none() {
            let mut b = MainBar::new(false);
            b.x = 0;
            b.y = 0;
            self.bar = Some(b);
            self.sync_undo_buttons();
        }
        self.bar_visible = true;
        let old = self.bar.as_ref().map(|b| b.rect());
        self.confirm_bar_pos();
        let r = self.bar.as_ref().unwrap().rect();
        // 位置变化时，旧位置也要失效（否则会留下一个"工具条残影"）
        match old {
            Some(o) if o != r => {
                self.invalidate(o.adjusted(-2, -2, 2, 2));
                self.invalidate(r.adjusted(-2, -2, 2, 2));
            }
            _ => {}
        }
        // 无论位置是否变化都重绘工具栏区域。之前只在"位置变了"或"首次可见"
        // 时才 invalidate，若工具栏此前已存在且位置恰好相同、was_visible 又为
        // true，就不会触发任何重绘 —— 表现为"框选后工具栏不出现，直到鼠标移动
        // 触发自愈逻辑才显示"。
        let _ = was_visible;
        self.invalidate(r.adjusted(-2, -2, 2, 2));
    }

    fn confirm_bar_pos(&mut self) {
        let s = self.scale_s;
        let br = self.mask.bottom_right();
        let tr = Point::new(self.mask.right(), self.mask.y);
        let (bw, bh) = {
            let b = self.bar.as_ref().unwrap();
            (b.w, b.h)
        };
        let mut left = br.x + self.ox - bw;
        let mut top = br.y + self.oy + (6.0 * s) as i32;
        let height_span = (6.0 * s) as i32 * 3 + bh * 2;
        let mut pos_state = 0;
        match window::screen_at(br.x + self.ox, br.y + self.oy + height_span) {
            Some(scr) => {
                if window::screen_at(left, top).is_none() {
                    left = scr.left;
                }
            }
            None => match window::screen_at(tr.x + self.ox, tr.y + self.oy - height_span) {
                Some(scr) => {
                    top = tr.y + self.oy - bh - (6.0 * s) as i32;
                    pos_state = 1;
                    if window::screen_at(left, tr.y + self.oy - height_span).is_none() {
                        left = scr.left;
                    }
                }
                None => {
                    top = br.y + self.oy - bh - (6.0 * s) as i32;
                    pos_state = 2;
                    if let Some(scr) = window::screen_at(br.x + self.ox, top) {
                        if window::screen_at(left, top).is_none() {
                            left = scr.left;
                        }
                    }
                }
            },
        }
        if let Some(b) = self.bar.as_mut() {
            b.pos_state = pos_state;
            // 兜底：任何情况下都钳制在窗口内，避免算出界后"工具条不见了"
            let max_x = (self.w - b.w).max(0);
            let max_y = (self.h - b.h).max(0);
            let nx = (left - self.ox).clamp(0, max_x);
            let ny = (top - self.oy).clamp(0, max_y);
            if nx != left - self.ox || ny != top - self.oy {
                window::log(&format!(
                    "工具条位置钳制: 原({},{}) → ({},{})",
                    left - self.ox,
                    top - self.oy,
                    nx,
                    ny
                ));
            }
            b.x = nx;
            b.y = ny;
        }
    }

    fn hide_bar(&mut self) {
        self.bar_visible = false;
        if let Some(b) = self.bar.as_ref() {
            let r = b.rect().adjusted(-2, -2, 2, 2);
            self.invalidate(r);
        }
        self.save_sub_state();
        self.hide_tip();
    }

    fn bar_hit(&self, x: i32, y: i32) -> i32 {
        if !self.bar_visible {
            return -1;
        }
        match self.bar.as_ref() {
            Some(b) => b.item_at(x, y, Point::new(0, 0)),
            None => -1,
        }
    }

    fn in_sub(&self, x: i32, y: i32) -> bool {
        match self.sub.as_ref() {
            Some(sb) => sb.rect().contains(Point::new(x, y)),
            None => false,
        }
    }

    fn on_bar_click(&mut self, idx: i32) {
        let Some(bar) = self.bar.as_ref() else {
            return;
        };
        if idx < 0 || idx as usize >= bar.items.len() {
            return;
        }
        let item = bar.items[idx as usize].clone();
        match item.kind {
            ui::ItemKind::Check => {
                let new_checked = !item.checked;
                // 关闭已有子工具条（先把选项快照存下来，切回来时恢复）
                self.save_sub_state();
                {
                    let b = self.bar.as_mut().unwrap();
                    b.uncheck_all_except(idx as usize);
                    b.items[idx as usize].checked = new_checked;
                }
                if !new_checked {
                    self.state = ST_TOOL;
                    self.cursor = Cursor::Cross;
                    self.invalidate(self.bar.as_ref().unwrap().rect());
                    self.hide_tip();
                    return;
                }
                self.state = item.state;
                self.cursor = match item.state {
                    8 => Cursor::IBeam,   // 文本
                    11 => Cursor::Arrow,  // 选择模式：指针，提示"可点选已有笔画"
                    _ => Cursor::Cross,
                };
                let bar_ref = self.bar.as_ref().unwrap();
                let center = bar_ref.item_center_x(idx, Point::new(0, 0)) - bar_ref.x;
                self.bar.as_mut().unwrap().checked_center_x = center;
                self.open_sub_bar(item.state);
                self.invalidate_all();
                self.hide_tip();
            }
            ui::ItemKind::Action => {
                if !item.enabled {
                    return;
                }
                match item.name {
                    "clipboard" => self.save_to_clipboard(),
                    "save" => self.save_to_file(),
                    "undo" => {
                        self.canvas.undo();
                        self.sync_undo_buttons();
                        self.invalidate_all();
                    }
                    "redo" => {
                        self.canvas.redo();
                        self.sync_undo_buttons();
                        self.invalidate_all();
                    }
                    "pin" => {
                        crate::pin::pin_from_overlay(self);
                    }
                    "close" => {
                        crate::win32::app::quit(exit_code::CLOSE);
                    }
                    _ => {}
                }
            }
        }
    }

    fn sync_undo_buttons(&mut self) {
        // 撤销按钮的可用性必须把"擦除"也算进去：笔画橡皮擦会把图形移出
        // shapes，只看图形的话擦完一次撤销按钮就灰了。
        let has_ready = self.canvas.has_undoable();
        let has_undo = self.canvas.has_undo_item();
        if let Some(b) = self.bar.as_mut() {
            b.set_enabled("undo", has_ready);
            b.set_enabled("redo", has_undo);
        }
    }

    /// 把当前子栏的选项快照按 tool_state 存起来
    fn save_sub_state(&mut self) {
        if let Some(sb) = self.sub.take() {
            let r = sb.rect().adjusted(-2, -2, 2, 2);
            self.invalidate(r);
            let snap = sb.snapshot();
            let ts = sb.tool_state;
            if let Some(e) = self.sub_states.iter_mut().find(|(s, _)| *s == ts) {
                e.1 = snap;
            } else {
                self.sub_states.push((ts, snap));
            }
        }
    }

    fn open_sub_bar(&mut self, tool_state: i32) {
        let s = self.scale_s;
        let Some(mut sb) = SubBar::new(tool_state, None) else {
            return;
        };
        // 恢复该工具上次的二级选项（填充/粗体斜体/笔画橡皮擦/粗细/颜色…）
        if let Some((_, snap)) = self.sub_states.iter().find(|(ts, _)| *ts == tool_state) {
            sb.apply_snapshot(snap);
        }
        let bar = self.bar.as_ref().unwrap();
        let bx = bar.x;
        let by = bar.y + bar.h + (2.0 * s) as i32;
        let center = bar.checked_center_x;
        let mut x = bx;
        if center > sb.w {
            x = bx + center - sb.w / 2;
        }
        sb.x = x;
        sb.y = by;
        // 防出屏：全屏选区 / 选区贴屏幕底时主栏会贴底，子栏按"主栏下方"算
        // 就落到屏幕外点不到了 → 下面放不下就翻到主栏上方
        if sb.y + sb.h > self.h {
            sb.y = bar.y - sb.h - (2.0 * s) as i32;
            sb.above = true;
            if sb.y < 0 {
                sb.y = 0;
            }
        }
        if sb.x + sb.w > self.w {
            sb.x = (self.w - sb.w).max(0);
        }
        if sb.x < 0 {
            sb.x = 0;
        }
        // 三角指针对准被选按钮的中心，并夹在子栏范围内
        let tri = ((bar.x + center) - sb.x).clamp((8.0 * s) as i32, (sb.w - (8.0 * s) as i32).max(1));
        sb.triangle_x = tri;
        self.sub = Some(sb);
    }

    fn sub_click(&mut self, hk: HoverKind, x: i32) {
        let Some(sb) = self.sub.as_mut() else {
            return;
        };
        match hk {
            HoverKind::Check(i) => {
                if let Some(c) = sb.checks.get_mut(i) {
                    c.checked = !c.checked;
                }
            }
            HoverKind::Slider => {
                sb.set_slider_by_x(x, Point::new(0, 0));
                sb.slider.as_mut().unwrap().dragging = true;
            }
            HoverKind::Color(i) => {
                if let Some(c) = sb.color.as_mut() {
                    c.selected = i;
                }
            }
            HoverKind::None => {}
        }
        self.invalidate_all();
    }

    // ------------------------------------------------------------ 文本

    fn open_text_editor(&mut self, shape: Option<usize>, pos: Point, text: String) {
        let (color, font_px, bold, italic) = match shape {
            Some(i) => {
                let s = &self.canvas.shapes[i];
                (s.color, s.stroke, s.bold, s.italic)
            }
            None => {
                let st = self.style_for(Kind::Text);
                (st.color, st.stroke, st.bold, st.italic)
            }
        };
        // 取样局部颜色作为抠色键
        let local = Point::new(pos.x, pos.y);
        let sample = self.sample_color(local.x + 20, local.y + 10);
        // 新建文本时先在画布上放一个文本图形：编辑期间它就在画布层里，
        // 与提交后走同一条渲染/合成路径，不会出现字形或宽度的细微差异。
        let shape = match shape {
            Some(i) => Some(i),
            None => {
                let mut tmp = crate::shapes::Shape::new(Kind::Text, crate::shapes::Style::default());
                tmp.container = crate::geom::Rect::new(pos.x, pos.y, 20, 20);
                tmp.text = text.clone();
                tmp.color = color;
                tmp.stroke = font_px;
                tmp.bold = bold;
                tmp.italic = italic;
                tmp.state = crate::shapes::ST_READY;
                Some(self.canvas.push_shape(tmp))
            }
        };
        match TextEditor::open(
            self.hwnd,
            pos,
            &text,
            color,
            font_px,
            bold,
            italic,
            sample,
        ) {
            Some(mut ed) => {
                ed.remeasure();
                let r = ed.container_rect();
                // 打开编辑器后立刻把内容同步到画布图形：编辑已有的文本时，
                // 它的像素在按下那一刻已被清掉，不重绘会"消失"。
                if let Some(idx) = shape {
                    let (t, fp, b, it) = (ed.display_text(), ed.font_px, ed.bold, ed.italic);
                    self.canvas.update_text_shape(idx, r, t, fp, b, it);
                }
                self.editor = Some(ed);
                self.editor_shape = shape;
                // 插入光标闪烁（同普通文本框：约 530ms 亮/灭切换）
                self.caret_on = true;
                unsafe {
                    let _ = SetTimer(Some(self.hwnd), TIMER_CARET, 530, None);
                }
                self.invalidate(r.adjusted(-4, -4, 4, 4));
            }
            None => {}
        }
    }

    fn sample_color(&self, x: i32, y: i32) -> u32 {
        if x < 0 || y < 0 || x >= self.canvas.bg.w || y >= self.canvas.bg.h {
            return 0xFF80_8080;
        }
        let p = self.canvas.bg.pixels()[(y * self.canvas.bg.w + x) as usize];
        p | 0xFF00_0000
    }

    fn commit_editor(&mut self) {
        let Some(mut ed) = self.editor.take() else {
            return;
        };
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_CARET);
        }
        // 提交前重新测量，避免"重排消息仍在队列里"导致尺寸过小
        ed.remeasure();
        let text = ed.text();
        let rect = ed.container_rect();
        let font_px = ed.font_px;
        let bold = ed.bold;
        let italic = ed.italic;
        ed.destroy();
        let shape_idx = self.editor_shape.take();
        if text.is_empty() {
            self.canvas.cancel_text(shape_idx);
        } else if let Some(i) = shape_idx {
            // 文本在编辑期间就已经是画布上的图形，这里只需同步最终内容，
            // 不要再 commit 一次（那会重复入栈并打乱索引）。
            self.canvas.update_text_shape(i, rect, text, font_px, bold, italic);
        } else {
            self.canvas
                .finish_text(shape_idx, rect, text, font_px, bold, italic);
        }
        self.invalidate(rect.adjusted(-8, -8, 8, 8));
    }

    // ------------------------------------------------------------ 绘制

    fn paint(&mut self, hwnd: HWND) {
        unsafe {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            // 注意：BeginPaint 之后更新区已被验证，必须用 ps.rcPaint
            let upd = ps.rcPaint;
            let dirty = Rect::new(
                upd.left,
                upd.top,
                (upd.right - upd.left).max(1),
                (upd.bottom - upd.top).max(1),
            );
            self.paint_region(hdc, &dirty);
            let _ = EndPaint(hwnd, &ps);
            if !self.logged_first_frame {
                self.logged_first_frame = true;
                window::log(&format!("首帧完成 {}ms", window::elapsed_ms()));
            }
        }
    }

    /// 把 dirty 区域渲染到后缓冲，再一次性拷到目标 DC。
    ///
    /// 双缓冲的意义：直接往窗口 DC 上"先擦后画"会让 DWM 合成出中间状态，
    /// 表现为工具条/选区框闪烁、放大镜留拖影。这里统一离屏合成后单次上屏。
    fn paint_region(&mut self, target: HDC, dirty: &Rect) {
        let dirty = *dirty;
        self.first_painted = true;

        let mut back = self
            .back
            .take()
            .unwrap_or_else(|| Bitmap::new(self.w, self.h));

        // 1) 背景层：选区外压暗（黑色 120/255 覆盖），选区内保持原始亮度
        self.fill_background(&mut back, &dirty);

        // 2) GDI+ 在上面合成图形/边框/工具条
        {
            let g = Graphics::from_bitmap(&back);
            g.set_clip(&dirty);
            let has_inner = !self.mask.is_empty() && self.mask.intersects(&dirty);

            if has_inner {
                let inner = self.mask.intersect(&dirty);
                if !inner.is_empty() {
                    g.set_clip(&inner);
                    // 关键：图形层（含拖动中的文本）必须与画布层用**相同的
                    // 文字抗锯齿方式**。画布层在 board_graphics() 里设的是灰阶，
                    // 而这里是默认的 ClearType —— 同一段文字在"拖动中/输入中"
                    // 和"提交后"会呈现不同粗细，看起来就像提交瞬间字形变了。
                    g.set_text_hint_grayscale();
                    self.canvas.paint(&g);
                    // 恢复 UI 文字用的 ClearType（工具条/尺寸标签等）
                    g.set_text_hint_ui();
                    g.set_clip(&dirty);
                }
            }
            if !self.mask.is_empty() {
                // 边框与尺寸文字始终重画（由 dirty 裁剪）：
                // 否则放大镜等其它元素划过时会把它擦掉且不再恢复
                let pen = Pen::new(0xFF16_76FF, 1.5 * self.scale_s);
                g.draw_rect_i(
                    &pen,
                    &Rect::new(self.mask.x, self.mask.y, self.mask.w, self.mask.h),
                );
                self.paint_size_text(&g);
            }

            // 放大镜
            if self.pixel_info && self.state == ST_START {
                self.paint_pixel_info(&g);
            }
            if window::log_on() && self.pixel_info && self.state == ST_START {
                let pr = self.pi_rect;
                self.trace(format!(
                    "PAINT dirty=({},{},{},{}) pi_rect=({},{})",
                    dirty.x, dirty.y, dirty.w, dirty.h, pr.x, pr.y
                ));
            }

            // 工具条
            if self.bar_visible {
                if let Some(bar) = self.bar.as_ref() {
                    bar.paint(&g, Point::new(0, 0));
                }
            }
            if let Some(sb) = self.sub.as_ref() {
                sb.paint(&g, Point::new(0, 0));
            }
            // 气泡与工具条同处一块后缓冲，一次上屏（不单独建窗口，避免跨窗口闪烁）
            Tooltip::paint(&g, self.ox, self.oy);

            // 文本编辑框：选区高亮 + 插入光标（文字本体已是画布图形，由 canvas.paint 渲染）
            if let Some(ed) = self.editor.as_ref() {
                let r = ed.container_rect();
                let s = self.scale_s;
                let pad = (3.0 * s).round() as i32;
                // 文字绘制原点与 shapes::paint_text 保持一致：
                // 左上 = (container.x + pad, container.y + pad - 1)
                let x0 = (r.x + pad) as f32;
                let y0 = (r.y + pad - 1) as f32;
                let lh = ed.line_height_px();
                // EDIT 控件自己画的选区在 alpha=1 下看不见 —— 用同一套 GDI+ 度量
                // 自己画半透明选区高亮。
                for (x1, x2, line) in ed.selection_runs() {
                    if x2 > x1 {
                        g.fill_rectf(
                            gfx::argb(0x66, 0x33, 0x99, 0xFF),
                            &RectF::new(x0 + x1, y0 + line as f32 * lh, x2 - x1, lh),
                        );
                    }
                }
                // 组字中（拼音还没上屏）：给拼音串画条下划线；光标落在组字光标处
                if let Some((start, len)) = ed.composition_span() {
                    let (l1, xa) = ed.measure_index(start);
                    let (l2, xb) = ed.measure_index(start + len);
                    if l1 == l2 && xb > xa {
                        g.fill_rectf(
                            ed.color,
                            &RectF::new(x0 + xa, y0 + l1 as f32 * lh + lh - 2.0, xb - xa, 1.0),
                        );
                    }
                }
                // 插入光标：x 必须按 GDI+ 前缀宽度算 —— GetCaretPos 的 x 是 EDIT
                // 控件用 GDI 字体排的，和显示的 GDI+ 字体宽度对不上（会不在字缝里）。
                let (s0, s1) = ed.selection();
                let mut caret_idx = if s0 == s1 { s0 } else { s1 };
                if let Some((comp, cur)) = crate::textedit::composition() {
                    let clen = comp.encode_utf16().count();
                    caret_idx = s0.min(s1) + cur.min(clen);
                }
                if self.caret_on {
                    let (line, px) = ed.measure_index(caret_idx);
                    g.fill_rectf(
                        ed.color,
                        &RectF::new(
                            x0 + px,
                            y0 + line as f32 * lh,
                            (1.5 * s).max(1.0),
                            lh,
                        ),
                    );
                }
                let pen = Pen::new(ed.color, 1.0 * self.scale_s).dashed(&[3.0, 3.0]);
                g.draw_rect(
                    &pen,
                    &RectF::new(
                        (r.x + 1) as f32,
                        (r.y + 1) as f32,
                        (r.w - 2) as f32,
                        (r.h - 2) as f32,
                    ),
                );
            }
        }

        // 放大镜的累积脏区若已被本次绘制覆盖，可以清掉
        if !self.pi_dirty.is_empty() && dirty.contains_rect(&self.pi_dirty) {
            self.pi_dirty = Rect::ZERO;
        }

        // 3) 一次性上屏（单次 Blt，不会看到中间状态）
        back.blit_to(target, dirty.x, dirty.y, &dirty);
        self.back = Some(back);
    }

    /// 用背景图重建脏区：矩形外压暗，矩形内原样
    fn fill_background(&self, back: &mut Bitmap, dirty: &Rect) {
        let bg = self.canvas.bg.pixels();
        let dst = back.pixels_mut();
        let w = self.w;
        let m = self.mask;
        let x0 = dirty.x.max(0);
        let y0 = dirty.y.max(0);
        let x1 = (dirty.x + dirty.w).min(self.w);
        let y1 = (dirty.y + dirty.h).min(self.h);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let mx1 = m.x + m.w;
        let my1 = m.y + m.h;
        // 167 ≈ 255-120：等价于在背景上叠 120/255 的黑色
        const KEEP: u32 = 135;
        for y in y0..y1 {
            let row = (y * w) as usize;
            let in_band = y >= m.y && y < my1 && !m.is_empty();
            for x in x0..x1 {
                let i = row + x as usize;
                let c = bg[i];
                let inside = in_band && x >= m.x && x < mx1;
                if inside {
                    dst[i] = c;
                } else {
                    let r = ((c >> 16) & 0xFF) * KEEP / 255;
                    let g = ((c >> 8) & 0xFF) * KEEP / 255;
                    let b = (c & 0xFF) * KEEP / 255;
                    dst[i] = 0xFF00_0000 | (r << 16) | (g << 8) | b;
                }
            }
        }
    }

    fn size_text_rect_of(&self, m: &Rect) -> Rect {
        let s = self.scale_s;
        let text = format!(
            "X:{} Y:{} R:{} B:{} W:{} H:{}",
            m.x,
            m.y,
            m.right(),
            m.bottom(),
            m.w,
            m.h
        );
        let font = gfx::text_font(10.0 * s, false, false);
        let (tw, _) = gfx::measure_text(&text, &font, true);
        let w = tw as i32 + (14.0 * s) as i32;
        let h = (22.0 * s) as i32;
        if m.y - (25.0 * s) as i32 >= 0 {
            Rect::new(m.x, m.y - (25.0 * s) as i32, w, h)
        } else {
            Rect::new(m.x + (2.0 * s) as i32, m.y + (2.0 * s) as i32, w, h)
        }
    }

    fn size_text_rect(&self) -> Rect {
        self.size_text_rect_of(&self.mask)
    }

    /// 选区变化时同时刷新旧/新的选区与尺寸文字
    ///
    /// 选区边框是 1.5px 描边、居中对齐的，会跨出选区矩形约 1px；
    /// 少失效这 1px 就会在拖动时留下一条蓝色残影，所以这里外扩 2px。
    fn invalidate_mask_change(&mut self, old: Rect) {
        let a = old.union(&self.mask).adjusted(-2, -2, 2, 2);
        let b = self.size_text_rect_of(&old)
            .union(&self.size_text_rect_of(&self.mask))
            .adjusted(-2, -2, 2, 2);
        self.invalidate(a);
        self.invalidate(b);
    }

    fn paint_size_text(&self, g: &Graphics) {
        let s = self.scale_s;
        let r = self.size_text_rect();
        let text = format!(
            "X:{} Y:{} R:{} B:{} W:{} H:{}",
            self.mask.x,
            self.mask.y,
            self.mask.right(),
            self.mask.bottom(),
            self.mask.w,
            self.mask.h
        );
        ui::fill_round_rect(g, gfx::argb(120, 0, 0, 0), &r, 3.0 * s);
        let pen = Pen::new(0xFFFF_FFFF, 1.0 * s);
        g.draw_rect_i(&pen, &r);
        let font = gfx::text_font(10.0 * s, false, false);
        g.draw_text(&text, &font, 0xFFFF_FFFF, &r.to_rectf(), 1, 1, true);
    }

    fn pixel_info_rect(&self, cx: i32, cy: i32) -> Rect {
        let s = self.scale_s;
        let w = (180.0 * s) as i32;
        let h = (170.0 * s) as i32;
        let span = (10.0 * s) as i32;
        let in_screen = |x: i32, y: i32| window::pos_in_screen(x + self.ox, y + self.oy);
        if in_screen(cx + w + span, cy + h + span) {
            Rect::new(cx + span, cy + span, w, h)
        } else if in_screen(cx - w - span, cy + h + span) {
            Rect::new(cx - span - w, cy + span, w, h)
        } else if in_screen(cx + w + span, cy - h - span) {
            Rect::new(cx + span, cy - h - span, w, h)
        } else {
            Rect::new(cx - span - w, cy - h - span, w, h)
        }
    }

    fn paint_pixel_info(&self, g: &Graphics) {
        let s = self.scale_s;
        let cx = self.pi_cursor.x;
        let cy = self.pi_cursor.y;
        let r = self.pixel_info_rect(cx, cy);
        // 背景
        g.fill_rect(gfx::argb(168, 0, 0, 0), &r);
        // 放大 5 倍的 36x20 区域 → 180x100
        let src_w = (36.0 * s) as i32;
        let src_h = (20.0 * s) as i32;
        let mut sx = cx - src_w / 2;
        let mut sy = cy - src_h / 2;
        sx = sx.clamp(0, (self.canvas.bg.w - src_w).max(0));
        sy = sy.clamp(0, (self.canvas.bg.h - src_h).max(0));
        g.draw_image(
            &self.canvas.bg,
            &Rect::new(r.x, r.y, (180.0 * s) as i32, (100.0 * s) as i32),
            &Rect::new(sx, sy, src_w, src_h),
        );
        // 十字准星
        let c1 = Rect::new(r.x, r.y + (46.0 * s) as i32, (180.0 * s) as i32, (8.0 * s) as i32);
        let c2 = Rect::new(r.x + (86.0 * s) as i32, r.y, (8.0 * s) as i32, (100.0 * s) as i32);
        g.fill_rect(gfx::argb(110, 22, 119, 255), &c1);
        g.fill_rect(gfx::argb(110, 22, 119, 255), &c2);
        // 文字
        let color = self.sample_color(cx, cy);
        let (rr, gg, bb) = gfx::rgb_of(color);
        let (c, m, y, k) = gfx::cmyk_of(color);
        let font = gfx::text_font(9.33 * s, false, false);
        let lines = [
            format!("HEX (Ctrl+H) : {}", gfx::hex_of(color)),
            format!("RGB (Ctrl+R) : {},{},{}", rr, gg, bb),
            format!("CMYK (Ctrl+K) : {},{},{},{}", c, m, y, k),
            format!(
                "POS (Ctrl+P) : X:{} Y:{}",
                cx + self.ox,
                cy + self.oy
            ),
        ];
        for (i, line) in lines.iter().enumerate() {
            let yy = r.y as f32 + (114.0 + 16.0 * i as f32) * s;
            g.draw_text(
                line,
                &font,
                0xFFFF_FFFF,
                &RectF::new(r.x as f32 + 8.0 * s, yy - 10.0 * s, r.w as f32 - 16.0 * s, 14.0 * s),
                0,
                0,
                true,
            );
        }
        // 边框
        let pen = Pen::new(gfx::argb(168, 0, 0, 0), 1.0 * s);
        g.draw_rect_i(&pen, &r);
    }

    // ------------------------------------------------------------ 事件

    fn on_mouse_move(&mut self, x: i32, y: i32) {
        // 兜底：如果还认为在拖动、但左键其实已经松开（抬起消息丢失），
        // 先补一次松开处理：既恢复工具条，也重置滑块的拖动标志。
        let slider_held = self
            .sub
            .as_ref()
            .and_then(|sb| sb.slider)
            .map(|sl| sl.dragging)
            .unwrap_or(false);
        if (self.dragging || slider_held) && !is_left_down() {
            self.on_mouse_up(x, y);
        }

        // 滑块拖动优先：原版 QSlider 按住左键后即使移出控件也继续更新，
        // 因此这里只看滑块自己的 dragging 标志，不看当前命中的控件。
        let slider_dragging = self
            .sub
            .as_ref()
            .and_then(|sb| sb.slider)
            .map(|sl| sl.dragging)
            .unwrap_or(false);
        if slider_dragging {
            if let Some(sb) = self.sub.as_mut() {
                sb.set_slider_by_x(x, Point::new(0, 0));
            }
            self.show_slider_tip(x);
            if let Some(sb) = self.sub.as_ref() {
                let r = sb.rect().adjusted(-2, -2, 2, 2);
                self.invalidate(r);
            }
            return;
        }

        // 工具条悬停
        if self.bar_visible {
            let idx = self.bar_hit(x, y);
            let mut hovered_name = None;
            let mut rect_to_update = Rect::ZERO;
            if let Some(bar) = self.bar.as_mut() {
                if bar.hover != idx {
                    bar.hover = idx;
                    rect_to_update = bar.rect();
                    if idx >= 0 {
                        hovered_name = Some(bar.items[idx as usize].name);
                    }
                }
            }
            if !rect_to_update.is_empty() {
                self.invalidate(rect_to_update.adjusted(-2, -2, 2, 2));
                match hovered_name {
                    Some(name) => self.show_tip(name),
                    None => self.hide_tip(),
                }
            }
            if idx >= 0 {
                self.cursor = Cursor::Hand;
                return;
            }
        }
        if self.sub.is_some() {
            let hk = self.sub.as_ref().unwrap().hit(x, y, Point::new(0, 0));
            let changed = self.sub.as_ref().unwrap().hover_kind != hk;
            if changed {
                let rect = self.sub.as_ref().unwrap().rect();
                {
                    let sb = self.sub.as_mut().unwrap();
                    sb.hover_kind = hk;
                }
                self.invalidate(rect);
                match hk {
                    HoverKind::Check(i) => {
                        let name = self.sub.as_ref().unwrap().checks[i].name;
                        self.show_tip(name);
                    }
                    HoverKind::Color(i) => {
                        let text = crate::lang::t(crate::app::lang(), ui::COLOR_NAMES[i]);
                        self.show_tip_text(text);
                    }
                    HoverKind::Slider => {
                        self.show_slider_tip(x);
                    }
                    HoverKind::None => self.hide_tip(),
                }
            } else if hk == HoverKind::Slider {
                self.show_slider_tip(x);
            }
            if hk != HoverKind::None {
                self.cursor = Cursor::Hand;
                return;
            }
        }

        // 左键拖动
        if self.dragging {
            if self.state <= ST_TOOL || self.mask_dragging {
                self.mask_drag(x, y);
            } else {
                let old = self.cur_bounds();
                self.canvas.on_mouse_drag(x as f32, y as f32, is_shift_down());
                let mut new = self.cur_bounds();
                // 笔画橡皮擦删除图形时 cur 为空，cur_bounds 覆盖不到被删图形，
                // 必须把画布报告的擦除脏区一起纳入重绘范围，否则屏幕上不刷新。
                if !self.canvas.erase_dirty.is_empty() {
                    new = new.union(&self.canvas.erase_dirty);
                    self.canvas.erase_dirty = crate::geom::Rect::ZERO;
                }
                self.invalidate(old.union(&new));
            }
            return;
        }

        // 自愈：ST_TOOL 下工具条本应始终可见（例如抬起消息丢失导致一直隐藏）
        if self.state == ST_TOOL && !self.bar_visible && !self.dragging {
            self.show_bar();
            self.invalidate_all();
        }
        if self.state <= ST_TOOL {
            if self.state == ST_START {
                // 放大镜跟随：位置记录在 pi_cursor，绘制时只用这份快照，
                // 否则批处理期间光标继续移动会让"失效区域"和"实际绘制位置"错位 → 拖影
                let old = self.pi_rect;
                let p = window::screen_cursor_pos();
                self.pi_cursor = Point::new(p.x - self.ox, p.y - self.oy);
                self.pi_rect = self.pixel_info_rect(self.pi_cursor.x, self.pi_cursor.y);
                // 累积脏区：即使某次移动的重绘被吞掉，下一次也会把整段轨迹一起重画。
                // 外扩 2px 是必须的：放大镜的黑色边框是 1px 居中描边，
                // 有半个像素画在框外，只失效框本身会留下一条黑线（"边框拖影"）。
                self.pi_dirty = self
                    .pi_dirty
                    .union(&old)
                    .union(&self.pi_rect)
                    .adjusted(-2, -2, 2, 2);
                if window::log_on() {
                    self.trace(format!(
                        "MOVE pi: old=({},{}) new=({},{})",
                        old.x, old.y, self.pi_rect.x, self.pi_rect.y
                    ));
                }
                self.invalidate(self.pi_dirty);
                self.pixel_info = true;
            }
            // 工具栏已出现时只要鼠标在动就顺手把工具栏区域补刷一遍：
            // 远程桌面/远程控制的画面刷新偶发丢失这一帧时，鼠标一动马上补上，
            // 不再要求"必须悬停到工具栏所在位置"才触发 hover 重绘。
            if self.state == ST_TOOL && self.bar_visible {
                if let Some(b) = self.bar.as_ref() {
                    self.invalidate(b.rect().adjusted(-2, -2, 2, 2));
                }
            }
            self.mask_move(x, y);
            window::apply_cursor(self.cursor);
        } else {
            let old = self.hover_bounds();
            // state 11 = 选择工具：只有它才允许悬停显示端点/移动光标
            match self.canvas.on_mouse_move(x as f32, y as f32, self.state == 11) {
                Some(c) => {
                    self.cursor = c;
                    window::apply_cursor(c);
                }
                None => {
                    if self.state == 11 {
                        // 选择模式：没有悬停在图形上 → 按选区边界显示缩放/移动光标
                        self.change_mouse_state(x, y);
                        window::apply_cursor(self.cursor);
                    } else {
                        let c = if self.state == 8 {
                            Cursor::IBeam
                        } else {
                            Cursor::Cross
                        };
                        self.cursor = c;
                        window::apply_cursor(c);
                    }
                }
            }
            self.invalidate(old.union(&self.hover_bounds()));
            self.set_hover_timer();
        }
    }

    /// 校验这些矩形区域内是否与"压暗后的背景"一致（返回不一致的采样点数）
    fn check_clean(&self, rects: &[Rect]) -> usize {
        let Some(back) = self.back.as_ref() else {
            return usize::MAX;
        };
        let bg = self.canvas.bg.pixels();
        let px = back.pixels();
        let mut bad = 0usize;
        for r in rects {
            // 在矩形内均匀取 25 个点
            for i in 0..5 {
                for j in 0..5 {
                    let x = r.x + r.w * (2 * i + 1) / 10;
                    let y = r.y + r.h * (2 * j + 1) / 10;
                    if x < 0 || y < 0 || x >= self.w || y >= self.h {
                        continue;
                    }
                    let idx = (y * self.w + x) as usize;
                    let c = bg[idx];
                    // 当前放大镜、工具条、气泡本身是合法内容，跳过
                    if self.pi_rect.contains(Point::new(x, y)) {
                        continue;
                    }
                    if self.bar_visible {
                        if let Some(b) = self.bar.as_ref() {
                            if b.rect().adjusted(-2, -2, 2, 2).contains(Point::new(x, y)) {
                                continue;
                            }
                        }
                    }
                    if let Some(sb) = self.sub.as_ref() {
                        if sb.rect().adjusted(-2, -2, 2, 2).contains(Point::new(x, y)) {
                            continue;
                        }
                    }
                    let m = self.mask;
                    if !m.is_empty() {
                        let near_edge = (x - m.x).abs() <= 3
                            || (x - (m.x + m.w)).abs() <= 3
                            || (y - m.y).abs() <= 3
                            || (y - (m.y + m.h)).abs() <= 3;
                        if near_edge {
                            continue;
                        }
                        let tr = self.size_text_rect_of(&m).adjusted(-3, -3, 3, 3);
                        if tr.contains(Point::new(x, y)) {
                            continue;
                        }
                    }
                    let inside = !m.is_empty()
                        && x >= m.x
                        && x < m.x + m.w
                        && y >= m.y
                        && y < m.y + m.h;
                    let exp = if inside {
                        c
                    } else {
                        0xFF00_0000
                            | ((((c >> 16) & 0xFF) * 135 / 255) << 16)
                            | ((((c >> 8) & 0xFF) * 135 / 255) << 8)
                            | ((c & 0xFF) * 135 / 255)
                    };
                    let got = px[idx];
                    let d = (0..3)
                        .map(|k| {
                            let sh = k * 8;
                            let a = ((exp >> sh) & 0xFF) as i32;
                            let b = ((got >> sh) & 0xFF) as i32;
                            (a - b).abs()
                        })
                        .sum::<i32>();
                    if d > 24 {
                        if bad < 8 {
                            window::log(&format!(
                                "  残留 ({},{}) 期望 {:08X} 实际 {:08X} 在选区内={}",
                                x, y, exp, got, inside
                            ));
                        }
                        bad += 1;
                    }
                }
            }
        }
        bad
    }

    /// 检查每个旧放大镜框"外圈 2/4/6px"是否等于期望背景（专门查边框拖影）
    fn check_rings(&self, rects: &[Rect]) -> (usize, usize) {
        let Some(back) = self.back.as_ref() else {
            return (usize::MAX, 0);
        };
        let bg = self.canvas.bg.pixels();
        let px = back.pixels();
        let m = self.mask;
        let mut bad = 0usize;
        let mut total = 0usize;
        for r in rects {
            // 当前放大镜本身合法，跳过
            if r.intersect(&self.pi_rect).is_empty() == false {
                continue;
            }
            let probe = |x: i32, y: i32, bad: &mut usize, total: &mut usize| {
                if x < 1 || y < 1 || x >= self.w - 1 || y >= self.h - 1 {
                    return;
                }
                if self.bar_visible {
                    if let Some(b) = self.bar.as_ref() {
                        if b.rect().adjusted(-4, -4, 4, 4).contains(Point::new(x, y)) {
                            return;
                        }
                    }
                }
                // 跳过选区边框与尺寸文字（它们是合法内容）
                if !m.is_empty() {
                    let near_edge = (x - m.x).abs() <= 3
                        || (x - (m.x + m.w)).abs() <= 3
                        || (y - m.y).abs() <= 3
                        || (y - (m.y + m.h)).abs() <= 3;
                    if near_edge {
                        return;
                    }
                    if self
                        .size_text_rect_of(&m)
                        .adjusted(-3, -3, 3, 3)
                        .contains(Point::new(x, y))
                    {
                        return;
                    }
                }
                let idx = (y * self.w + x) as usize;
                let c = bg[idx];
                let inside = !m.is_empty()
                    && x >= m.x
                    && x < m.x + m.w
                    && y >= m.y
                    && y < m.y + m.h;
                let exp = if inside {
                    c
                } else {
                    0xFF00_0000
                        | ((((c >> 16) & 0xFF) * 135 / 255) << 16)
                        | ((((c >> 8) & 0xFF) * 135 / 255) << 8)
                        | ((c & 0xFF) * 135 / 255)
                };
                let got = px[idx];
                let d = (0..3)
                    .map(|k| {
                        let sh = k * 8;
                        (((exp >> sh) & 0xFF) as i32 - ((got >> sh) & 0xFF) as i32).abs()
                    })
                    .sum::<i32>();
                *total += 1;
                if d > 24 {
                    if *bad < 8 {
                        window::log(&format!(
                            "  外圈残留 ({},{}) 期望 {:08X} 实际 {:08X}",
                            x, y, exp, got
                        ));
                    }
                    *bad += 1;
                }
            };
            for d in [2, 4, 6] {
                for i in 0..5 {
                    let fx = r.x + r.w * (2 * i + 1) / 10;
                    let y = r.y + r.h * (2 * i + 1) / 10;
                    probe(fx, r.y - d, &mut bad, &mut total); // 上
                    probe(fx, r.y + r.h + d, &mut bad, &mut total); // 下
                    probe(r.x - d, y, &mut bad, &mut total); // 左
                    probe(r.x + r.w + d, y, &mut bad, &mut total); // 右
                }
            }
        }
        (bad, total)
    }

    /// 当前悬停元素的包围盒
    fn hover_bounds(&self) -> Rect {
        match self.canvas.hover.and_then(|i| self.canvas.shapes.get(i)) {
            Some(s) => s.bounds(),
            None => Rect::ZERO,
        }
    }

    fn cur_bounds(&self) -> Rect {
        match self.canvas.cur.as_ref() {
            Some(c) => c.bounds(),
            None => Rect::ZERO,
        }
    }

    fn show_slider_tip(&self, x: i32) {
        let s = self.scale_s;
        if let Some(sb) = self.sub.as_ref() {
            if let Some(sl) = sb.slider {
                let text = format!(
                    "{}{}",
                    crate::lang::t(crate::app::lang(), "strokeCtrl"),
                    sl.value
                );
                let kx = sb.x + sl.knob_x() as i32 - (10.0 * s) as i32;
                let ky = sb.y - (30.0 * s) as i32;
                let _ = x;
                let r = Tooltip::show_at(&text, kx + self.ox, ky + self.oy);
                self.invalidate_screen(r);
            }
        }
    }

    fn set_hover_timer(&mut self) {
        unsafe {
            let _ = SetTimer(Some(self.hwnd), TIMER_HOVER, 800, None);
            self.hover_timer_on = true;
        }
    }

    fn on_mouse_down(&mut self, x: i32, y: i32) {
        if self.editor.is_some() {
            // 点击遮罩 → 提交编辑
            self.commit_editor();
        }
        // 工具条
        if self.bar_visible {
            let idx = self.bar_hit(x, y);
            if idx >= 0 {
                self.on_bar_click(idx);
                return;
            }
        }
        if self.in_sub(x, y) {
            let hk = self.sub.as_ref().unwrap().hit(x, y, Point::new(0, 0));
            if hk != HoverKind::None {
                self.sub_click(hk, x);
                return;
            }
        }

        self.dragging = true;
        if self.state < ST_MASK {
            self.pixel_info = false;
            let old = self.pi_rect.union(&self.pi_dirty);
            self.pi_rect = Rect::ZERO;
            self.pi_dirty = Rect::ZERO;
            self.invalidate(old);
            self.mask_press(x, y);
        } else if self.state <= ST_TOOL {
            // 与原版一致：按下时隐藏工具条（避免挡住框选/拖动），
            // 松开后由 on_mouse_up 重新定位并显示。
            if self.bar_visible {
                self.hide_bar();
            }
            self.hide_tip();
            self.mask_press(x, y);
        } else {
            let new_kind = self.current_new_kind();
            let style = new_kind.map(|k| self.style_for(k)).unwrap_or_default();
            // 橡皮擦模式：子栏勾选"笔画橡皮擦"才走对象擦除，否则是普通橡皮擦
            self.canvas.erase_object = self.state == 10
                && self
                    .sub
                    .as_ref()
                    .map_or(false, |s| s.check_state("eraserObject"));
            let old = self.cur_bounds();
            match self.canvas.on_mouse_press(
                x as f32,
                y as f32,
                is_shift_down(),
                new_kind,
                style,
            ) {
                CanvasAction::None => {}
                CanvasAction::OpenText { shape, pos, text } => {
                    self.open_text_editor(shape, pos, text);
                }
            }
            self.invalidate(old);
            self.invalidate_all();
            if self.state == 11 && self.canvas.cur.is_none() {
                // 选择模式下没有点到图形 → 允许调整所截选区：
                // 边缘/角 = 改大小；内部 = 移动（同 ST_TOOL 的手感）
                self.change_mouse_state(x, y);
                self.mask_dragging = true;
                self.pos_press = Point::new(x, y);
                if self.bar_visible {
                    self.hide_bar();
                }
            }
            self.dragging = true;
        }
    }

    fn on_mouse_up(&mut self, _x: i32, _y: i32) {
        if let Some(sb) = self.sub.as_mut() {
            if let Some(sl) = sb.slider.as_mut() {
                sl.dragging = false;
            }
        }
        if self.dragging {
            self.dragging = false;
            if self.state <= ST_TOOL {
                self.mask = self.mask.normalized();
                if self.state == ST_START {
                    if self.custom_cap == 0 {
                        self.save_to_file();
                        return;
                    } else if self.custom_cap == 1 {
                        self.save_to_clipboard();
                        return;
                    }
                }
                // 与原版一致：每次松开都重新定位并显示工具条
                // （按下时工具条会被隐藏，移动选区后必须重新出现）
                self.state = ST_TOOL;
                self.mouse_state = 0;
                self.show_bar();
                self.sync_undo_buttons();
                self.invalidate_all();
                // 立即同步重绘：只 InvalidateRect 的话要等消息队列空闲才处理 WM_PAINT，
                // 期间若鼠标还在动（WM_MOUSEMOVE 优先级更高）就被推迟，
                // 表现为"框选完工具栏不显示，直到鼠标移到工具栏位置触发 hover 重绘才出现"。
                if window::log_on() {
                    let b = self.bar.as_ref().map(|b| b.rect());
                    window::log(&format!(
                        "SHOWBAR state={} mask=({},{},{},{}) bar_visible={} bar={:?}",
                        self.state, self.mask.x, self.mask.y, self.mask.w, self.mask.h,
                        self.bar_visible, b
                    ));
                }
                unsafe {
                    let _ = windows::Win32::Graphics::Gdi::RedrawWindow(
                        Some(self.hwnd),
                        None,
                        None,
                        windows::Win32::Graphics::Gdi::RDW_INVALIDATE
                            | windows::Win32::Graphics::Gdi::RDW_UPDATENOW,
                    );
                    // 兜底：远程桌面/远程控制下画面传输可能丢掉"工具栏刚出现"的那一帧，
                    // 接下来 1 秒内反复补刷工具栏区域（每 120ms 一次，约 8 次）
                    self.bar_recheck_left = 8;
                    let _ = SetTimer(Some(self.hwnd), TIMER_BAR_RECHECK, 150, None);
                }
            } else if self.mask_dragging {
                self.mask_dragging = false;
                self.mask = self.mask.normalized();
                self.mouse_state = 0;
                // 选区变了 → 工具条跟着重新定位并显示
                self.show_bar();
                self.sync_undo_buttons();
                self.invalidate_all();
            } else {
                let old = self.cur_bounds();
                self.canvas.on_mouse_release();
                self.sync_undo_buttons();
                self.invalidate(old);
                self.invalidate_all();
                self.set_hover_timer();
            }
        }
    }

    fn on_key(&mut self, vk: u16, ctrl: bool) {
        match vk {
            0x1B => {
                crate::win32::app::quit(exit_code::ESC);
            }
            0x25 => self.move_cursor(-1, 0),
            0x26 => self.move_cursor(0, -1),
            0x27 => self.move_cursor(1, 0),
            0x28 => self.move_cursor(0, 1),
            0x2E | 0x08 => {
                // Delete / Backspace
                if self.canvas.remove_hover() {
                    self.sync_undo_buttons();
                    self.invalidate_all();
                }
            }
            0x0D => self.save_to_clipboard(),
            _ => {
                if ctrl {
                    match vk as u8 as char {
                        'Z' => {
                            // Ctrl+Shift+Z 也做重做（与 Ctrl+Y 并列）
                            if is_shift_down() {
                                self.canvas.redo();
                            } else {
                                self.canvas.undo();
                            }
                            self.sync_undo_buttons();
                            self.invalidate_all();
                        }
                        'Y' => {
                            self.canvas.redo();
                            self.sync_undo_buttons();
                            self.invalidate_all();
                        }
                        'S' => self.save_to_file(),
                        'C' => self.save_to_clipboard(),
                        'R' => util::copy_color_and_exit(0),
                        'H' => util::copy_color_and_exit(1),
                        'K' => util::copy_color_and_exit(2),
                        'P' => {
                            let p = window::screen_cursor_pos();
                            crate::win32::gdi::set_clipboard_text(&format!("{},{}", p.x, p.y));
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    fn move_cursor(&self, dx: i32, dy: i32) {
        let p = window::screen_cursor_pos();
        unsafe {
            let _ = SetCursorPos(p.x + dx, p.y + dy);
        }
    }
}

/// 左键当前是否真的按着
fn is_left_down() -> bool {
    unsafe { GetKeyState(VK_LBUTTON.0 as i32) < 0 }
}

fn is_shift_down() -> bool {
    unsafe {
        let s = GetKeyState(VK_SHIFT.0 as i32);
        s < 0
    }
}

fn ctrl_down() -> bool {
    unsafe {
        let s = GetKeyState(VK_CONTROL.0 as i32);
        s < 0
    }
}

// ---------------------------------------------------------------- 窗口枚举

fn collect_windows(ov: &mut Overlay) {
    unsafe extern "system" fn cb(hwnd: HWND, lp: LPARAM) -> windows::core::BOOL {
        unsafe {
            if hwnd.0.is_null() {
                return true.into();
            }
            if !IsWindowVisible(hwnd).as_bool() {
                return true.into();
            }
            if IsIconic(hwnd).as_bool() {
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
            let ov = &mut *(lp.0 as *mut Overlay);
            let mut l = rc.left - ov.ox;
            let mut t = rc.top - ov.oy;
            let mut r = rc.right - ov.ox;
            let mut b = rc.bottom - ov.oy;
            if l < 0 {
                l = 0;
            }
            if t < 0 {
                t = 0;
            }
            if r > ov.w {
                r = ov.w;
            }
            if b > ov.h {
                b = ov.h;
            }
            if r > l && b > t {
                ov.win_rects.push(Rect::new(l, t, r - l, b - t));
                ov.win_hwnds.push(hwnd);
            }
            true.into()
        }
    }
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(ov as *mut Overlay as isize));
    }
}

impl Handler for Overlay {
    fn proc(&mut self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        unsafe {
            match msg {
                WM_NCCREATE => {
                    self.hwnd = hwnd;
                    LRESULT(1)
                }
                WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC => textedit::handle_ctl_color(wp),
                WM_ERASEBKGND => LRESULT(1),
                WM_PAINT => {
                    self.paint(hwnd);
                    LRESULT(0)
                }
                WM_MOUSEMOVE => {
                    let x = (lp.0 & 0xFFFF) as i16 as i32;
                    let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
                    self.on_mouse_move(x, y);
                    LRESULT(0)
                }
                WM_LBUTTONDOWN => {
                    let x = (lp.0 & 0xFFFF) as i16 as i32;
                    let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
                    if window::log_on() {
                        window::log(&format!(
                            "DOWN ({},{}) state={} mouse_state={} mask=({},{},{},{}) bar_vis={}",
                            x, y, self.state, self.mouse_state,
                            self.mask.x, self.mask.y, self.mask.w, self.mask.h, self.bar_visible
                        ));
                    }
                    let _ = SetCapture(hwnd);
                    self.on_mouse_down(x, y);
                    LRESULT(0)
                }
                WM_LBUTTONUP => {
                    let x = (lp.0 & 0xFFFF) as i16 as i32;
                    let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
                    if window::log_on() {
                        window::log(&format!(
                            "UP ({},{}) state={} dragging={} bar_vis={}",
                            x, y, self.state, self.dragging, self.bar_visible
                        ));
                    }
                    let _ = ReleaseCapture();
                    self.on_mouse_up(x, y);
                    if window::log_on() {
                        window::log(&format!(
                            "  UP 之后 bar_vis={} mask=({},{})",
                            self.bar_visible, self.mask.x, self.mask.y
                        ));
                        window::flush_log();
                    }
                    LRESULT(0)
                }
                WM_LBUTTONDBLCLK => {
                    // 快速连点按钮时，Windows 不会为第二次、第三次按下再发
                    // WM_LBUTTONDOWN，而是发 WM_LBUTTONDBLCLK。
                    // 早先这里什么都不做，于是"连点撤销"每两次只有一次生效。
                    // 处理方式：把它当作"第二次按下"，随后的 WM_LBUTTONUP
                    // 会正常完成这次点击。
                    let x = (lp.0 & 0xFFFF) as i16 as i32;
                    let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
                    // 串行消息序列：DOWN, UP, DBLCLK, UP
                    // → 这里补一次按下，即可与后面的 UP 配对成一次完整点击。
                    self.mouse_state = 1;
                    self.on_mouse_down(x, y);
                    LRESULT(0)
                }
                WM_RBUTTONDOWN => {
                    // 右键既要支持"单击退出"又要支持"双击复制到剪贴板"，
                    // 所以不能按下就退：先挂起，等过系统双击间隔。
                    // 若这期间收到 WM_RBUTTONDBLCLK 就取消退出并复制。
                    self.rbtn_pending = true;
                    let dbl = windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime();
                    let _ = SetTimer(Some(hwnd), TIMER_RBTN, dbl.max(200), None);
                    LRESULT(0)
                }
                WM_RBUTTONDBLCLK => {
                    // 双击右键：取消挂起的退出，复制到剪贴板。
                    // 但先别退出：这一次右键的 WM_RBUTTONUP 还没到，现在就退的话
                    // 抬起消息会落到截图工具下面的窗口上，触发对方的右键菜单
                    // （剪切/复制/粘贴/全选）。等 UP 到了（或兜底定时器）再退。
                    self.rbtn_pending = false;
                    self.rbtn_after_copy = true;
                    self.copy_to_clipboard();
                    let _ = SetTimer(Some(hwnd), TIMER_RBTN, 300, None);
                    LRESULT(0)
                }
                WM_RBUTTONUP => {
                    // 右键抬起不交默认处理（DefWindowProc 会据此生成 WM_CONTEXTMENU）
                    if self.rbtn_after_copy {
                        // 双击复制后的那次抬起：吞掉它，然后退出
                        self.rbtn_after_copy = false;
                        let _ = KillTimer(Some(hwnd), TIMER_RBTN);
                        crate::win32::app::quit(exit_code::CLIPBOARD);
                    }
                    LRESULT(0)
                }
                WM_KEYDOWN => {
                    self.on_key(wp.0 as u16, ctrl_down());
                    LRESULT(0)
                }
                WM_SETCURSOR => {
                    if (lp.0 & 0xFFFF) as u32 == HTCLIENT {
                        window::apply_cursor(self.cursor);
                        return LRESULT(1);
                    }
                    DefWindowProcW(hwnd, msg, wp, lp)
                }
                WM_TIMER => {
                    if wp.0 == TIMER_AUTO {
                        self.autopilot_step();
                        return LRESULT(0);
                    }
                    if wp.0 == TIMER_AUTOEXIT {
                        let _ = KillTimer(Some(hwnd), TIMER_AUTOEXIT);
                        window::log(&format!("自动退出 首帧后 {}ms", window::elapsed_ms()));
                        crate::win32::app::quit(0);
                        return LRESULT(0);
                    }
                    if wp.0 == TIMER_BAR_RECHECK {
                        let _ = KillTimer(Some(hwnd), TIMER_BAR_RECHECK);
                        if self.state == ST_TOOL && self.bar_visible {
                            // 只重刷工具栏区域（很小），避免整屏重画
                            if let Some(b) = self.bar.as_ref() {
                                let r = b.rect().adjusted(-2, -2, 2, 2);
                                self.invalidate(r);
                            }
                            let _ = UpdateWindow(hwnd);
                        }
                        if self.bar_recheck_left > 0 {
                            self.bar_recheck_left -= 1;
                            if self.state == ST_TOOL && self.bar_visible {
                                let _ = SetTimer(Some(hwnd), TIMER_BAR_RECHECK, 120, None);
                            }
                        }
                        return LRESULT(0);
                    }
                    if wp.0 == TIMER_RBTN {
                        let _ = KillTimer(Some(hwnd), TIMER_RBTN);
                        if self.rbtn_pending {
                            // 定时间隔内没等到双击 -> 按单击处理：退出
                            self.rbtn_pending = false;
                            crate::win32::app::quit(exit_code::RIGHT_CLICK);
                        }
                        if self.rbtn_after_copy {
                            // 兜底：双击复制后没等到抬起（极少数情况）也要退出
                            self.rbtn_after_copy = false;
                            crate::win32::app::quit(exit_code::CLIPBOARD);
                        }
                        return LRESULT(0);
                    }
                    if wp.0 == TIMER_TOPMOST {
                        // 只在真的被别的置顶窗口盖住时才重新插队，
                        // 无条件周期性 SetWindowPos 会让 DWM 反复重组，看起来像闪动
                        if ui::overlay_is_covered() {
                            ui::raise_owner();
                            // 若正在编辑文本，编辑框也得举回最前，否则刚抬起的遮罩
                            // 会盖住编辑框，鼠标就点不到它（选不了字/调不了光标）
                            let eh = crate::textedit::editor_hwnd();
                            if !eh.0.is_null() {
                                let _ = SetWindowPos(
                                    eh,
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
                    if wp.0 == TIMER_HOVER {
                        let _ = KillTimer(Some(hwnd), TIMER_HOVER);
                        self.hover_timer_on = false;
                        self.canvas.hover = None;
                        self.invalidate_all();
                        return LRESULT(0);
                    }
                    if wp.0 == TIMER_CARET {
                        if self.editor.is_some() {
                            self.caret_on = !self.caret_on;
                            if let Some(ed) = self.editor.as_ref() {
                                let r = ed.container_rect().adjusted(-4, -4, 4, 4);
                                self.invalidate(r);
                            }
                        } else {
                            let _ = KillTimer(Some(hwnd), TIMER_CARET);
                        }
                        return LRESULT(0);
                    }
                    LRESULT(0)
                }
                window::WM_APP_IDLE => {
                    if self.win_rects.is_empty() {
                        self.init_win_rects();
                    }
                    LRESULT(0)
                }
                window::WM_APP_INIT => {
                    self.after_show();
                    if let Ok(dir) = std::env::var("SC_SELFTEST") {
                        self.selftest_script(&dir);
                    }
                    LRESULT(0)
                }
                textedit::WM_APP_TEXT_DONE => {
                    self.commit_editor();
                    LRESULT(0)
                }
                textedit::WM_APP_TEXT_SEL => {
                    // 鼠标划选 / 移动插入点：文字没变，只需重画编辑框（含选区高亮/光标）
                    self.caret_on = true;
                    if let Some(ed) = self.editor.as_ref() {
                        let r = ed.container_rect().adjusted(-4, -4, 4, 4);
                        self.invalidate(r);
                    }
                    LRESULT(0)
                }
                textedit::WM_APP_TEXT_RESIZE => {
                    if lp.0 == 1 {
                        // 文本变化 → 重新测量，并把内容同步到画布上的文本图形
                        // （它已经参与正常渲染，所以显示效果与提交后完全一致）
                        self.caret_on = true;
                        let mut grown = crate::geom::Rect::ZERO;
                        if let Some(ed) = self.editor.as_mut() {
                            let old = ed.container_rect();
                            ed.remeasure();
                            let new = ed.container_rect();
                            grown = old.union(&new);
                            if let Some(idx) = self.editor_shape {
                                let (c, t) = (new, ed.display_text());
                                let (fp, b, it) = (ed.font_px, ed.bold, ed.italic);
                                self.canvas.update_text_shape(idx, c, t, fp, b, it);
                            }
                        }
                        self.invalidate(grown.adjusted(-4, -4, 4, 4));
                        self.invalidate_all();
                    } else {
                        let delta = wp.0 as i16 as i32;
                        if let Some(ed) = self.editor.as_mut() {
                            let old = ed.container_rect();
                            let px = ed.font_px + if delta > 0 { 1.0 } else { -1.0 };
                            ed.set_font_size(px);
                            let new = ed.container_rect();
                            self.invalidate(old.union(&new).adjusted(-4, -4, 4, 4));
                        }
                    }
                    LRESULT(0)
                }
                crate::pin::WM_APP_OVERLAY_DESTROY => {
                    crate::win32::app::destroy_later(hwnd);
                    LRESULT(0)
                }
                WM_CLOSE => {
                    crate::win32::app::quit(exit_code::CLOSE);
                    LRESULT(0)
                }
                _ => DefWindowProcW(hwnd, msg, wp, lp),
            }
        }
    }
}

impl Overlay {
    /// 自检脚本（SC_SELFTEST=<目录>）：用合成事件驱动完整流程并截图，
    /// 用于无人值守验证渲染/交互，不影响正常使用。
    pub fn selftest_script(&mut self, dir: &str) {
        let shot = |name: &str, ov: &mut Overlay| {
            unsafe {
                let _ = UpdateWindow(ov.hwnd);
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
            if let Some(bmp) = crate::win32::gdi::capture_screen(ov.ox, ov.oy, ov.w, ov.h) {
                let path = format!("{}/{}.png", dir, name);
                crate::win32::gdi::save_png(&path, &bmp, 6);
            }
        };

        // ---- 0) 放大镜跟随：连续移动后旧位置不应残留（检查拖影）
        let mut visited: Vec<Rect> = Vec::new();
        for i in 0..12 {
            let (x, y) = match i % 4 {
                0 => (300 + i * 120, 250 + i * 60),
                1 => (1500 - i * 90, 300 + i * 40),
                2 => (400 + i * 70, 800 - i * 40),
                _ => (1200 - i * 60, 700 - i * 30),
            };
            unsafe {
                let _ = SetCursorPos(x, y);
            }
            self.on_mouse_move(x, y);
            unsafe {
                let _ = UpdateWindow(self.hwnd);
            }
            if i + 1 < 12 {
                visited.push(self.pi_rect);
            }
        }
        shot("00_magnifier", self);
        window::log(&format!("放大镜残留像素: {}", self.check_clean(&visited)));

        // ---- 1) 起始状态：全屏变暗 + 放大镜
        self.on_mouse_move(self.w / 2, self.h / 2);
        shot("01_start", self);

        // ---- 2) 拖出选区 → 主工具条
        self.on_mouse_down(300, 240);
        self.on_mouse_move(1100, 760);
        self.on_mouse_up(1100, 760);
        shot("02_mask_and_bar", self);

        // 点击工具条按钮（坐标从工具条自身布局取）
        macro_rules! click_item {
            ($name:literal) => {{
                let pos = self.bar.as_ref().and_then(|b| {
                    b.items
                        .iter()
                        .position(|i| i.name == $name)
                        .map(|i| (b.item_center_x(i as i32, Point::new(0, 0)), b.y + b.h / 2))
                });
                if let Some((cx, cy)) = pos {
                    self.on_mouse_move(cx, cy);
                    self.on_mouse_down(cx, cy);
                    self.on_mouse_up(cx, cy);
                }
            }};
        }
        macro_rules! toggle_sub {
            ($idx:expr) => {{
                if let Some(sb) = self.sub.as_mut() {
                    if let Some(c) = sb.checks.get_mut($idx) {
                        c.checked = !c.checked;
                    }
                }
            }};
        }
        macro_rules! draw {
            ($x1:expr, $y1:expr, $x2:expr, $y2:expr) => {{
                self.on_mouse_down($x1, $y1);
                self.on_mouse_move(($x1 + $x2) / 2, ($y1 + $y2) / 2);
                self.on_mouse_move($x2, $y2);
                self.on_mouse_up($x2, $y2);
            }};
        }

        // ---- 3) 矩形工具 + 子工具条
        click_item!("rect");
        shot("03_sub_bar", self);

        // 未填充矩形
        draw!(340, 290, 600, 420);
        // 填充矩形
        toggle_sub!(0);
        draw!(640, 290, 900, 420);

        // ---- 4) 椭圆（描边）
        click_item!("ellipse");
        draw!(340, 460, 600, 590);

        // ---- 5) 箭头
        click_item!("arrow");
        draw!(680, 460, 940, 590);

        // ---- 6) 标号：单击即落点
        click_item!("number");
        self.on_mouse_down(1010, 660);
        self.on_mouse_up(1010, 660);

        // ---- 7) 自由曲线
        click_item!("line");
        self.on_mouse_down(340, 640);
        for i in 1..28 {
            let x = 340 + i * 9;
            let y = 660 + (((i as f32) * 0.5).sin() * 18.0) as i32;
            self.on_mouse_move(x, y);
        }
        self.on_mouse_up(340 + 27 * 9, 660);

        // ---- 8) 矩形马赛克
        click_item!("mosaic");
        toggle_sub!(0);
        draw!(660, 620, 1000, 730);
        shot("04_all_shapes", self);

        // ---- 9) 矩形橡皮擦（擦掉第一个矩形的左上角）
        click_item!("eraser");
        toggle_sub!(0);
        draw!(340, 290, 430, 360);
        shot("05_eraser", self);

        // ---- 10) 撤销 / 重做
        self.on_key(0x5A, true); // Ctrl+Z
        shot("06_undo", self);
        self.on_key(0x59, true); // Ctrl+Y
        shot("07_redo", self);

        // ---- 11) 文本
        click_item!("text");
        self.on_mouse_down(760, 640);
        self.on_mouse_up(760, 640);
        shot("08_text_editing", self);
        unsafe {
            let ed = crate::textedit::editor_hwnd();
            if ed.0 != std::ptr::null_mut() {
                let txt = crate::win32::gdi::wide("Rust 重写 ScreenCapture");
                let _ = SetWindowTextW(ed, windows::core::PCWSTR(txt.as_ptr()));
                let _ = PostMessageW(Some(self.hwnd), crate::textedit::WM_APP_TEXT_RESIZE, WPARAM(1), LPARAM(1));
            }
        }
        // 模拟输入框失焦提交
        self.commit_editor();
        shot("09_text", self);

        // 取消当前工具选择，回到 ST_TOOL
        click_item!("text");

        // ---- 12) 在工具条上逐个悬停（复现图标渲染问题）
        let bar_pts: Vec<(i32, i32)> = match self.bar.as_ref() {
            Some(bar) => (0..bar.items.len() as i32)
                .map(|i| (bar.item_center_x(i, Point::new(0, 0)), bar.y + bar.h / 2))
                .collect(),
            None => Vec::new(),
        };
        // 每个按钮做多次小步移动，模拟真实鼠标（并触发气泡显示/隐藏）
        for (cx, cy) in bar_pts {
            let mut px = cx - 18;
            while px <= cx + 18 {
                self.on_mouse_move(px, cy);
                unsafe {
                    let _ = UpdateWindow(self.hwnd);
                }
                px += 3;
            }
        }
        shot("10_bar_hover", self);

        // ---- 13) 整体拖动选区（复现"划过泛蓝 + 工具条消失"）
        self.on_mouse_move(700, 500);
        window::log(&format!(
            "移动前: state={} mouse_state={}",
            self.state, self.mouse_state
        ));
        self.on_mouse_down(700, 500);
        for i in 1..12 {
            self.on_mouse_move(700 + i * 6, 500 + i * 3);
            unsafe {
                let _ = UpdateWindow(self.hwnd);
            }
        }
        self.on_mouse_up(700 + 11 * 6, 500 + 11 * 3);
        shot("11_mask_moved", self);
        window::log(&format!(
            "移动后: mask=({},{},{},{}) bar_visible={}",
            self.mask.x, self.mask.y, self.mask.w, self.mask.h, self.bar_visible
        ));
        window::flush_log();

        // ---- 14) 导出目标图
        let img = self.canvas.target_image(&self.mask);
        let _ = crate::win32::gdi::save_png(&format!("{}/09_target.png", dir), &img, 6);
        crate::win32::app::quit(0);
    }
}

impl Overlay {
    pub fn after_show(&mut self) {
        unsafe {
            // 其它程序（如置顶的助手面板）可能也在 topmost 组里，
            // 重新插入一次以确保遮罩位于该组最前。
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
            let _ = SetForegroundWindow(self.hwnd);
            let _ = SetFocus(Some(self.hwnd));
            let _ = SetCapture(self.hwnd);
            let _ = ReleaseCapture();
            // 先把首帧画进窗口表面，再显示 → 只经历一次 DWM 合成
            {
                let mut rc = RECT::default();
                let _ = GetClientRect(self.hwnd, &mut rc);
                let full = Rect::new(0, 0, rc.right.max(1), rc.bottom.max(1));
                let hdc = GetDC(Some(self.hwnd));
                if !hdc.is_invalid() {
                    self.paint_region(hdc, &full);
                    let _ = ReleaseDC(Some(self.hwnd), hdc);
                }
                self.logged_first_frame = true;
                window::log(&format!("首帧绘制完成 {}ms", window::elapsed_ms()));
            }
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
            window::log(&format!("窗口显示完成 {}ms", window::elapsed_ms()));

            // 持续压制：其它置顶窗口（悬浮面板、助手、输入法等）在激活或
            // 显示气泡时可能插到遮罩前面，导致选区/工具条被盖住。
            let _ = SetTimer(Some(self.hwnd), TIMER_TOPMOST, 100, None);
            ui::set_topmost_owner(self.hwnd);
            // 枚举窗口（窗口高亮用）比较慢，放到首帧之后再跑
            let _ = PostMessageW(Some(self.hwnd), window::WM_APP_IDLE, WPARAM(0), LPARAM(0));
            // 自动化测试用：真实鼠标巡航（悬停工具条 / 拖动选区）
            if let Ok(dir) = std::env::var("SC_AUTOPILOT") {
                self.auto_dir = dir;
                self.auto_step = 0;
                let _ = SetTimer(Some(self.hwnd), TIMER_AUTO, 70, None);
            }
            // 自动化测试用：定时自动退出，便于采集内存/日志
            if let Ok(v) = std::env::var("SC_EXIT_AFTER_MS") {
                if let Ok(ms) = v.parse::<u32>() {
                    let _ = SetTimer(Some(self.hwnd), TIMER_AUTOEXIT, ms.max(50), None);
                }
            }
        }
        let p = window::screen_cursor_pos();
        self.pi_cursor = Point::new(p.x - self.ox, p.y - self.oy);
        self.pi_rect = self.pixel_info_rect(self.pi_cursor.x, self.pi_cursor.y);
        self.cursor = Cursor::Cross;
    }
}



// ---------------------------------------------------------------- 自动巡航（开发用）

impl Overlay {
    fn autopilot_shot(&mut self, name: &str) {
        unsafe {
            let _ = UpdateWindow(self.hwnd);
        }
        let dir = self.auto_dir.clone();
        if dir.is_empty() {
            return;
        }
        if let Some(bmp) = crate::win32::gdi::capture_screen(self.ox, self.oy, self.w, self.h) {
            let _ = crate::win32::gdi::save_png(&format!("{}/{}.png", dir, name), &bmp, 6);
        }
    }

    fn autopilot_step(&mut self) {
        let step = self.auto_step;
        self.auto_step += 1;

        // ---- 阶段 0：放大镜真实扫动（0..=SWEEP_STEPS），检查旧位置残留
        const SWEEP_STEPS: i32 = 14;
        if step <= SWEEP_STEPS {
            if step == 0 {
                self.auto_visited.clear();
            }
            let (x, y) = match step % 4 {
                0 => (300 + step * 90, 250 + step * 50),
                1 => (1500 - step * 80, 300 + step * 35),
                2 => (400 + step * 60, 820 - step * 40),
                _ => (1200 - step * 55, 700 - step * 30),
            };
            unsafe {
                let _ = SetCursorPos(x, y);
            }
            if step > 0 {
                self.auto_visited.push(self.pi_rect);
            }
            if step == SWEEP_STEPS {
                // 把光标挪到角落，再校验扫过的旧位置是否干净
                unsafe {
                    let _ = SetCursorPos(self.w - 30 + self.ox, 30 + self.oy);
                }
                self.autopilot_shot("A0_sweep");
                window::log(&format!(
                    "放大镜扫动残留采样点: {}",
                    self.check_clean(&self.auto_visited)
                ));
                let (rb, rt) = self.check_rings(&self.auto_visited);
                window::log(&format!("放大镜边框外圈残留: {}/{}", rb, rt));
                for line in self.trace.iter() {
                    window::log(&format!("  TRACE {}", line));
                }
                window::flush_log();
            }
            return;
        }

        // ---- 阶段 1：建立选区
        if step == SWEEP_STEPS + 1 {
            self.on_mouse_down(300, 240);
            self.on_mouse_move(1100, 760);
            self.on_mouse_up(1100, 760);
            return;
        }

        // ---- 阶段 2：4 轮真实拖动选区，每轮记录工具栏可见性
        let base = SWEEP_STEPS + 2;
        const DIRS: [(i32, i32); 4] = [(1, 0), (0, 1), (-1, 0), (0, -1)];
        let rounds = DIRS.len() as i32;
        let per = 5; // 每轮：按下 + 3 次移动 + 松开
        let idx = step - base;
        if idx < rounds * per {
            let r = idx / per;
            let k = idx % per;
            let (dx, dy) = DIRS[r as usize];
            let cx = 700 + r * 20;
            let cy = 500 + r * 10;
            match k {
                0 => {
                    unsafe {
                        let _ = SetCursorPos(cx + self.ox, cy + self.oy);
                    }
                }
                1 => send_mouse(MOUSEEVENTF_LEFTDOWN),
                2..=3 => {
                    let f = (k - 1) * 6;
                    unsafe {
                        let _ = SetCursorPos(cx + dx * f + self.ox, cy + dy * f + self.oy);
                    }
                }
                _ => {
                    send_mouse(MOUSEEVENTF_LEFTUP);
                    window::log(&format!(
                        "第{}轮拖动后: mask=({},{}) bar_visible={}",
                        r, self.mask.x, self.mask.y, self.bar_visible
                    ));
                    self.autopilot_shot(&format!("A{}_round", r + 1));
                    window::flush_log();
                }
            }
            return;
        }

        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_AUTO);
        }
        crate::win32::app::quit(0);
    }
}

/// 发送鼠标按键（真实输入，落点由光标位置决定）
fn send_mouse(flags: MOUSE_EVENT_FLAGS) {
    unsafe {
        let mut input = INPUT {
            r#type: INPUT_MOUSE,
            ..Default::default()
        };
        input.Anonymous.mi = MOUSEINPUT {
            dx: 0,
            dy: 0,
            mouseData: 0,
            dwFlags: flags,
            time: 0,
            dwExtraInfo: 0,
        };
        let _ = SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
    }
}
