//! 钉图窗口（对应 Win/WinPin.cpp + WinPinBtns.cpp）
//!
//! 与原版差异（有意修正）：
//! * 工具条绘制在钉图窗口下方的一条白带里（不额外创建窗口），
//!   因此拖动/缩放钉图时工具条自动跟随，无跨窗口同步开销。
//! * 缩放后仍可正常绘制标注（原版存在缩放后无法绘制的缺陷），
//!   通过 GDI+ 世界变换让标注与图像保持同一坐标系。

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::app::exit_code;
use crate::canvas::{Canvas, CanvasAction};
use crate::geom::{Point, Rect};
use crate::shapes::{Kind, Style};
use crate::textedit::{self, TextEditor};
use crate::ui::{self, HoverKind, MainBar, SubBar, Tooltip};
use crate::util;
use crate::win32::gdi::Bitmap;
use crate::win32::gfx::{self, Graphics, Pen};
use crate::win32::window::{self, scale, Cursor, Handler, Window};

const ST_START: i32 = 0;
const ST_TOOL: i32 = 2;

pub struct Pin {
    hwnd: HWND,
    canvas: Canvas,
    state: i32,
    scale_num: f32,
    init_w: i32,
    init_h: i32,
    press: Point,
    bar: Option<MainBar>,
    sub: Option<SubBar>,
    btns_hover: i32,
    btns_visible: bool,
    dragging: bool,
    moving: bool,
    editor: Option<TextEditor>,
    editor_shape: Option<usize>,
    /// 插入光标当前是否可见（闪烁用）
    caret_on: bool,
    cursor: Cursor,
    back: Option<Bitmap>,
    /// 悬停超时定时器（同 overlay：画完图 800ms 后清掉 hover 端点手柄）
    hover_timer_on: bool,
    /// 右键挂起（同 overlay：等双击间隔判断单击/双击）
    rbtn_pending: bool,
    /// 右键双击已复制，等这次右键的 WM_RBUTTONUP 到了再退出（同 overlay）
    rbtn_after_copy: bool,
    /// 各工具二级子栏的选项快照（切走再切回同一工具时恢复上次的选项）
    sub_states: Vec<(i32, ui::SubBarState)>,
}

pub fn create(pos: Point, img: Bitmap) -> Option<HWND> {
    create_canvas(pos, Canvas::new(img))
}

/// 用一个现成的 Canvas 创建钉图窗口（继续编辑时可保留标注对象）
pub fn create_canvas(pos: Point, canvas: Canvas) -> Option<HWND> {
    let w = canvas.bg.w;
    let h = canvas.bg.h;
    let pin = Pin {
        hwnd: HWND::default(),
        canvas,
        state: ST_START,
        scale_num: 1.0,
        init_w: w,
        init_h: h,
        press: Point::new(0, 0),
        bar: None,
        sub: None,
        btns_hover: -1,
        btns_visible: false,
        dragging: false,
        moving: false,
        editor: None,
        editor_shape: None,
        caret_on: true,
        cursor: Cursor::SizeAll,
        back: None,
        hover_timer_on: false,
        rbtn_pending: false,
        rbtn_after_copy: false,
        sub_states: Vec::new(),
    };
    let hwnd = Window::create(
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED,
        WS_POPUP,
        RECT {
            left: pos.x,
            top: pos.y,
            right: pos.x + w,
            bottom: pos.y + h,
        },
        None,
        Box::new(pin),
        windows::core::w!("ScreenCapturePin"),
    );
    if hwnd.is_invalid() {
        return None;
    }
    unsafe {
        // 这里不再用 DwmExtendFrameIntoClientArea —— 它会让 DWM 接管合成，
        // 与 WS_EX_LAYERED + UpdateLayeredWindow 的逐像素透明冲突。
        // 圆角改为自绘：paint 末尾把窗口四角的像素 alpha 清 0。
        let policy: i32 = 2; // DWMNCRP_ENABLED
        let _ = windows::Win32::Graphics::Dwm::DwmSetWindowAttribute(
            hwnd,
            windows::Win32::Graphics::Dwm::DWMWA_NCRENDERING_POLICY,
            &policy as *const _ as *const core::ffi::c_void,
            4,
        );
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            pos.x,
            pos.y,
            w,
            h,
            SWP_SHOWWINDOW,
        );
        let _ = PostMessageW(Some(hwnd), window::WM_APP_INIT, WPARAM(0), LPARAM(0));
    }
    Some(hwnd)
}

/// 从遮罩窗口钉住选区
pub fn pin_from_overlay(ov: &mut crate::overlay::Overlay) {
    // 不再只传扁平化图片：把标注对象（shapes）也继承过去，
    // 这样钉图「继续编辑」能选择/擦除/撤销第一次编辑的内容。
    let canvas = ov.canvas.extract_for_pin(&ov.mask);
    let pos = Point::new(ov.mask.x + ov.ox, ov.mask.y + ov.oy);
    if create_canvas(pos, canvas).is_some() {
        unsafe {
            let _ = PostMessageW(
                Some(ov.hwnd),
                WM_APP_OVERLAY_DESTROY,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

pub const WM_APP_OVERLAY_DESTROY: u32 = 0x8000 + 0x31;

/// 与 overlay 的 TIMER_HOVER 一致：画完图后 800ms 清除 hover 手柄
const TIMER_HOVER: usize = 1;
/// 文本插入光标闪烁定时器
const TIMER_CARET: usize = 2;
/// 与 overlay 的 TIMER_RBTN 一致：右键挂起定时器
const TIMER_RBTN: usize = 6;

impl Pin {
    fn img_w(&self) -> i32 {
        (self.init_w as f32 * self.scale_num) as i32
    }

    fn img_h(&self) -> i32 {
        (self.init_h as f32 * self.scale_num) as i32
    }

    /// 窗口所需宽度：至少等于图片宽度，但要能容纳工具栏/子工具栏
    /// （原来直接用 img_w()，图片较窄时工具栏右侧会被窗口裁掉 —— 就是
    /// 用户看到的"显示不完整"，tooltip 同理）。
    fn total_w(&self) -> i32 {
        let mut w = self.img_w();
        if let Some(bar) = self.bar.as_ref() {
            w = w.max(bar.x + bar.w);
        }
        if let Some(sub) = self.sub.as_ref() {
            w = w.max(sub.x + sub.w);
        }
        // tooltip 画在按钮下方、文字较长时会伸出工具栏右边界，留一段余量
        if self.bar.is_some() || self.sub.is_some() {
            w += (120.0 * scale()).round() as i32;
        }
        w.max(1)
    }

    fn total_h(&self) -> i32 {
        let s = scale();
        let mut h = self.img_h();
        if let Some(bar) = self.bar.as_ref() {
            h = h.max(bar.y + bar.h);
            if let Some(sub) = self.sub.as_ref() {
                h += (2.0 * s) as i32 + sub.h;
            }
        }
        h
    }

    fn resize_window(&mut self) {
        unsafe {
            let mut rc = RECT::default();
            let _ = GetWindowRect(self.hwnd, &mut rc);
            let _ = SetWindowPos(
                self.hwnd,
                None,
                rc.left,
                rc.top,
                self.total_w().max(1),
                self.total_h().max(1),
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn client_origin(&self) -> (i32, i32) {
        unsafe {
            let mut rc = RECT::default();
            let _ = GetWindowRect(self.hwnd, &mut rc);
            (rc.left, rc.top)
        }
    }

    fn style_for(&self, kind: Kind) -> Style {
        let s = scale();
        let mut st = Style {
            fill: false,
            color: gfx::rgb(255, 0, 0),
            stroke: 2.0 * s,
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
            9 | 10 => self.sub.as_ref().map(|s| s.new_kind()),
            _ => None,
        }
    }

    fn target_image(&self) -> Bitmap {
        self.canvas
            .target_image(&Rect::new(0, 0, self.init_w, self.init_h))
    }

    fn copy_to_clipboard(&mut self) {
        let img = self.target_image();
        util::img_to_clipboard(&img);
    }

    fn save_clipboard(&mut self) {
        self.copy_to_clipboard();
        crate::win32::app::quit(exit_code::CLIPBOARD);
    }

    fn save_file(&mut self) {
        let img = self.target_image();
        if util::save_to_file(&img, Some(self.hwnd)) {
            crate::win32::app::quit(exit_code::SAVE_FILE);
        }
    }

    fn show_slider_tip(&self, x: i32) {
        let s = scale();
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
                // Tooltip::show_at 用的是屏幕坐标（Tooltip::paint 再减回窗口原点），
                // 这里要加上窗口左上角的屏幕位置，否则提示会跑偏/看不见。
                let (wx, wy) = self.client_origin();
                let _ = Tooltip::show_at(&text, kx + wx, ky + wy);
            }
        }
    }

    fn set_hover_timer(&mut self) {
        unsafe {
            let _ = SetTimer(Some(self.hwnd), TIMER_HOVER, 800, None);
            self.hover_timer_on = true;
        }
    }

    /// 把当前子栏的选项快照按 tool_state 存起来（同 overlay）
    fn save_sub_state(&mut self) {
        if let Some(sb) = self.sub.take() {
            let snap = sb.snapshot();
            let ts = sb.tool_state;
            if let Some(e) = self.sub_states.iter_mut().find(|(s, _)| *s == ts) {
                e.1 = snap;
            } else {
                self.sub_states.push((ts, snap));
            }
        }
    }

    fn reset_tool(&mut self) {
        if self.bar.is_some() {
            self.save_sub_state();
            self.bar = None;
            self.cursor = Cursor::SizeAll;
            self.state = ST_START;
            self.resize_window();
        } else {
            if self.scale_num != 1.0 {
                self.scale_num = 1.0;
            }
            let s = scale();
            let mut b = MainBar::new(false);
            // 与第一次编辑（overlay 的 confirm_bar_pos）对齐：
            // 工具栏右边缘贴着选区（这里是整张图片）的右边缘，下方留 6px 间距。
            b.x = (self.img_w() - b.w).max(0);
            b.y = self.img_h() + (6.0 * s) as i32;
            // 注意：不要禁用 "pin" —— 它正是"结束编辑、回到钉图模式"的入口；
            // undo/redo 也不硬禁用，交给 sync_undo 按画布状态刷新（同 overlay）。
            self.bar = Some(b);
            self.btns_hover = -1;
            // 默认选中「选择」工具（state 11）：既能满足 `state > ST_TOOL`
            // 进入画布编辑分支，又和第一次截图编辑一样是"选择模式"，
            // 不会一进来就默认为矩形工具。
            self.state = 11;
            // 同 overlay：选中「选择」工具时是普通指针（Arrow），不是移动光标
            self.cursor = Cursor::Arrow;
            if let Some(bb) = self.bar.as_mut() {
                if let Some(pos) = bb.items.iter().position(|i| i.state == 11) {
                    bb.uncheck_all_except(pos);
                    bb.items[pos].checked = true;
                }
            }
            self.resize_window();
            self.sync_undo();
        }
    }

    fn invalidate(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn bar_hit(&self, x: i32, y: i32) -> i32 {
        match self.bar.as_ref() {
            Some(b) => b.item_at(x, y, Point::new(0, 0)),
            None => -1,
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
                // 同 overlay：关闭旧子栏前先存下它的选项快照，切回来时恢复
                self.save_sub_state();
                {
                    let b = self.bar.as_mut().unwrap();
                    b.uncheck_all_except(idx as usize);
                    b.items[idx as usize].checked = new_checked;
                }
                if !new_checked {
                    // 同 overlay：取消选中后回到十字光标（不是移动光标）
                    self.state = ST_TOOL;
                    self.cursor = Cursor::Cross;
                    let _ = Tooltip::hide();
                    self.resize_window();
                    return;
                }
                self.state = item.state;
                // 同 overlay：文本=IBeam、选择=Arrow（指针）、其余=Cross
                self.cursor = match item.state {
                    8 => Cursor::IBeam,
                    11 => Cursor::Arrow,
                    _ => Cursor::Cross,
                };
                let _ = Tooltip::hide();
                let s = scale();
                let bar_ref = self.bar.as_ref().unwrap();
                let center = bar_ref.item_center_x(idx, Point::new(0, 0)) - bar_ref.x;
                let bar_y = bar_ref.y;
                let bar_h = bar_ref.h;
                let bar_x = bar_ref.x;
                if let Some(mut sb) = SubBar::new(item.state, None) {
                    // 恢复该工具上次的二级选项（填充/粗体斜体/笔画橡皮擦/粗细/颜色…）
                    if let Some((_, snap)) = self.sub_states.iter().find(|(ts, _)| *ts == item.state) {
                        sb.apply_snapshot(snap);
                    }
                    let mut x = bar_x;
                    if center > sb.w {
                        x = bar_x + center - sb.w / 2;
                        sb.triangle_x = sb.w / 2;
                    } else {
                        sb.triangle_x = center;
                    }
                    sb.x = x;
                    sb.y = bar_y + bar_h + (2.0 * s) as i32;
                    self.sub = Some(sb);
                }
                self.resize_window();
            }
            ui::ItemKind::Action => match item.name {
                "clipboard" => self.save_clipboard(),
                "save" => self.save_file(),
                "undo" => {
                    self.canvas.undo();
                    self.sync_undo();
                    self.invalidate();
                }
                "redo" => {
                    self.canvas.redo();
                    self.sync_undo();
                    self.invalidate();
                }
                "pin" => {
                    // 结束编辑、回到钉图模式（工具栏收起，可拖动图片）
                    self.reset_tool();
                    self.invalidate();
                }
                "close" => crate::win32::app::quit(exit_code::CLOSE),
                _ => {}
            },
        }
    }

    fn sync_undo(&mut self) {
        // 与 overlay 的 sync_undo_buttons 一致：把"擦除"也算进可撤销范围
        let ready = self.canvas.has_undoable();
        let undo = self.canvas.has_undo_item();
        if let Some(b) = self.bar.as_mut() {
            b.set_enabled("undo", ready);
            b.set_enabled("redo", undo);
        }
    }

    fn open_text_editor(&mut self, shape: Option<usize>, img_pos: Point, text: String) {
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
        // 客户区坐标 = 图像坐标 * 缩放
        let (ox, oy) = self.client_origin();
        let sc = self.scale_num.max(0.01);
        let pos = Point::new(
            ox + (img_pos.x as f32 * sc) as i32,
            oy + (img_pos.y as f32 * sc) as i32,
        );
        let sample = self.sample_color(img_pos.x + 20, img_pos.y + 10);
        let font_scaled = font_px * sc;
        // 与 overlay 一致：新建文本先在画布上放一个临时文本图形（图像坐标），
        // 编辑期间由画布统一渲染，提交前后无差异。
        let shape = match shape {
            Some(i) => Some(i),
            None => {
                let mut tmp =
                    crate::shapes::Shape::new(Kind::Text, crate::shapes::Style::default());
                tmp.container = crate::geom::Rect::new(img_pos.x, img_pos.y, 20, 20);
                tmp.text = text.clone();
                tmp.color = color;
                tmp.stroke = font_px;
                tmp.bold = bold;
                tmp.italic = italic;
                tmp.state = crate::shapes::ST_READY;
                Some(self.canvas.push_shape(tmp))
            }
        };
        if let Some(mut ed) = TextEditor::open(
            self.hwnd,
            pos,
            &text,
            color,
            font_scaled,
            bold,
            italic,
            sample,
        ) {
            ed.remeasure();
            self.editor = Some(ed);
            self.editor_shape = shape;
            self.caret_on = true;
            unsafe {
                let _ = SetTimer(Some(self.hwnd), TIMER_CARET, 530, None);
            }
            self.sync_editor_to_canvas();
        }
    }

    /// 把编辑器当前内容同步到画布上的临时文本图形（客户区坐标 → 图像坐标）。
    fn sync_editor_to_canvas(&mut self) {
        let Some(ed) = self.editor.as_ref() else {
            return;
        };
        let Some(idx) = self.editor_shape else {
            return;
        };
        let r0 = ed.container_rect();
        let (ox, oy) = self.client_origin();
        let sc = self.scale_num.max(0.01);
        let rect = Rect::new(
            ((r0.x - ox) as f32 / sc) as i32,
            ((r0.y - oy) as f32 / sc) as i32,
            ((r0.w as f32 / sc) as i32).max(1),
            ((r0.h as f32 / sc) as i32).max(1),
        );
        let (t, fp, b, it) = (
            ed.display_text(),
            ed.font_px / sc,
            ed.bold,
            ed.italic,
        );
        self.canvas.update_text_shape(idx, rect, t, fp, b, it);
    }

    fn sample_color(&self, x: i32, y: i32) -> u32 {
        let b = &self.canvas.bg;
        if x < 0 || y < 0 || x >= b.w || y >= b.h {
            return 0xFF80_8080;
        }
        b.pixels()[(y * b.w + x) as usize] | 0xFF00_0000
    }

    fn commit_editor(&mut self) {
        let Some(mut ed) = self.editor.take() else {
            return;
        };
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_CARET);
        }
        ed.remeasure();
        let r0 = ed.container_rect();
        let text = ed.text();
        let font_px = ed.font_px;
        let bold = ed.bold;
        let italic = ed.italic;
        ed.destroy();
        let (ox, oy) = self.client_origin();
        let sc = self.scale_num.max(0.01);
        let rect = Rect::new(
            ((r0.x - ox) as f32 / sc) as i32,
            ((r0.y - oy) as f32 / sc) as i32,
            (r0.w as f32 / sc) as i32,
            (r0.h as f32 / sc) as i32,
        );
        let idx = self.editor_shape.take();
        if text.is_empty() {
            self.canvas.cancel_text(idx);
        } else if let Some(i) = idx {
            // 文本在编辑期间已经是画布上的真实图形（见 open_text_editor），
            // 这里只同步最终内容，不再重复 commit（否则会重复入栈、索引错乱）。
            self.canvas
                .update_text_shape(i, rect, text, font_px / sc, bold, italic);
        }
        self.invalidate();
    }
}

impl Handler for Pin {
    fn proc(&mut self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        unsafe {
            match msg {
                WM_NCCREATE => {
                    self.hwnd = hwnd;
                    LRESULT(1)
                }
                WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC => textedit::handle_ctl_color(wp),
                window::WM_APP_INIT => {
                    let _ = SetForegroundWindow(hwnd);
                    let _ = SetFocus(Some(hwnd));
                    LRESULT(0)
                }
                WM_ERASEBKGND => LRESULT(1),
                WM_PAINT => {
                    let mut ps = PAINTSTRUCT::default();
                    let _hdc = BeginPaint(hwnd, &mut ps);
                    let mut rc = RECT::default();
                    let _ = GetClientRect(hwnd, &mut rc);
                    let (cw, chh) = ((rc.right - rc.left).max(1), (rc.bottom - rc.top).max(1));
                    let mut wr = RECT::default();
                    let _ = GetWindowRect(hwnd, &mut wr);

                    // 双缓冲：整帧画在离屏位图上，最后一次 Blt 上屏（避免拖动标注时闪烁）
                    let mut back = match self.back.take() {
                        Some(b) if b.w == cw && b.h == chh => b,
                        _ => Bitmap::new(cw, chh),
                    };
                    // 全透明底：图片之外（工具栏周围）不绘制 → 透出桌面
                    back.fill(0x0000_0000);

                    let img_w = self.img_w();
                    let img_h = self.img_h();
                    {
                        let g = Graphics::from_bitmap(&back);
                        // 图像 + 标注：统一世界变换缩放
                        g.set_clip(&Rect::new(0, 0, img_w, img_h));
                        if self.scale_num != 1.0 {
                            g.set_world_scale(self.scale_num, self.scale_num);
                        }
                        g.draw_image_at(&self.canvas.bg, 0, 0);
                        self.canvas.paint(&g);
                        g.reset_world();
                        g.reset_clip();

                        // 文本编辑：选区高亮 + 插入光标（文本本体已是画布图形，
                        // 由 canvas.paint 画出；这里按 GDI+ 度量自绘选区与插入符）
                        if let Some(ed) = self.editor.as_ref() {
                            let s2 = scale();
                            let pad = (3.0 * s2).round() as i32;
                            let sc = self.scale_num.max(0.01);
                            let r0 = ed.container_rect();
                            let (wx, wy) = self.client_origin();
                            // 画布里的文字在 image 坐标 (container + pad, container + pad - 1)
                            // 经 world-scale 放大到设备坐标（同 sync_editor_to_canvas 的逆变换）
                            let x0 = (r0.x - wx) as f32 + pad as f32 * sc;
                            let y0 = (r0.y - wy) as f32 + (pad as f32 - 1.0) * sc;
                            let lh = ed.line_height_px() * sc;
                            for (x1, x2, line) in ed.selection_runs() {
                                if x2 > x1 {
                                    g.fill_rectf(
                                        gfx::argb(0x66, 0x33, 0x99, 0xFF),
                                        &crate::geom::RectF::new(
                                            x0 + x1 * sc,
                                            y0 + line as f32 * lh,
                                            (x2 - x1) * sc,
                                            lh,
                                        ),
                                    );
                                }
                            }
                            // 组字中：给拼音串画下划线；光标落在组字光标处
                            if let Some((start, len)) = ed.composition_span() {
                                let (l1, xa) = ed.measure_index(start);
                                let (l2, xb) = ed.measure_index(start + len);
                                if l1 == l2 && xb > xa {
                                    g.fill_rectf(
                                        ed.color,
                                        &crate::geom::RectF::new(
                                            x0 + xa * sc,
                                            y0 + l1 as f32 * lh + lh - 2.0,
                                            (xb - xa) * sc,
                                            1.0,
                                        ),
                                    );
                                }
                            }
                            if self.caret_on {
                                let (s0, s1) = ed.selection();
                                let mut caret_idx = if s0 == s1 { s0 } else { s1 };
                                if let Some((comp, cur)) = crate::textedit::composition() {
                                    let clen = comp.encode_utf16().count();
                                    caret_idx = s0.min(s1) + cur.min(clen);
                                }
                                let (line, px) = ed.measure_index(caret_idx);
                                g.fill_rectf(
                                    ed.color,
                                    &crate::geom::RectF::new(
                                        x0 + px * sc,
                                        y0 + line as f32 * lh,
                                        (1.5 * s2).max(1.0),
                                        lh,
                                    ),
                                );
                            }
                        }

                        // 缩放比例
                        if self.scale_num != 1.0 {
                            let s = scale();
                            let text = format!("Scale:{:.2}", self.scale_num);
                            let font = gfx::text_font(10.0 * s, false, false);
                            let (tw, _) = gfx::measure_text(&text, &font, true);
                            let r = Rect::new(0, 0, tw as i32 + (14.0 * s) as i32, (30.0 * s) as i32);
                            g.fill_rect(gfx::argb(120, 0, 0, 0), &r);
                            let pen = Pen::new(0xFFFF_FFFF, 1.0 * s);
                            g.draw_rect_i(&pen, &r);
                            g.draw_text(&text, &font, 0xFFFF_FFFF, &r.to_rectf(), 1, 1, true);
                        }

                        // 右上角两个按钮（仅钉图模式显示；编辑态不显示）
                        if self.btns_visible && self.bar.is_none() {
                            let s = scale();
                            let bw = (33.0 * s) as i32;
                            let bh = (30.0 * s) as i32;
                            let r1 = Rect::new(img_w - bw * 2, 0, bw, bh);
                            let r2 = Rect::new(img_w - bw, 0, bw, bh);
                            g.fill_rect(
                                gfx::argb(120, 0, 0, 0),
                                &Rect::new(img_w - bw * 2, 0, bw * 2, bh),
                            );
                            if self.btns_hover == 0 {
                                g.fill_rect(gfx::argb(220, 0, 0, 0), &r1);
                            } else if self.btns_hover == 1 {
                                g.fill_rect(gfx::argb(220, 0, 0, 0), &r2);
                            }
                            let font = gfx::icon_font(13.0 * s);
                            let c1 = if self.btns_hover == 0 {
                                0xFFFF_FFFF
                            } else {
                                gfx::argb(188, 255, 255, 255)
                            };
                            let c2 = if self.btns_hover == 1 {
                                0xFFFF_FFFF
                            } else {
                                gfx::argb(188, 255, 255, 255)
                            };
                            let i1 = char::from_u32(ui::IC_LINE).unwrap_or(' ');
                            let i2 = char::from_u32(ui::IC_CLOSE).unwrap_or(' ');
                            g.draw_glyph_center(
                                &i1.to_string(),
                                &font,
                                c1,
                                r1.x + r1.w / 2,
                                r1.y + r1.h / 2,
                            );
                            g.draw_glyph_center(
                                &i2.to_string(),
                                &font,
                                c2,
                                r2.x + r2.w / 2,
                                r2.y + r2.h / 2,
                            );
                        }

                        // 工具条
                        if let Some(bar) = self.bar.as_ref() {
                            bar.paint(&g, Point::new(0, 0));
                        }
                        if let Some(sb) = self.sub.as_ref() {
                            sb.paint(&g, Point::new(0, 0));
                        }
                        // TIP_RECT 是屏幕坐标：把提示夹在窗口的屏幕矩形内
                        Tooltip::clamp_within_screen(wr.left, wr.top, wr.right, wr.bottom);
                        Tooltip::paint(&g, wr.left, wr.top);
                    }
                    let _ = EndPaint(hwnd, &ps);
                    // 圆角（自绘）+ 预乘 alpha → UpdateLayeredWindow 上屏。
                    // 只有"钉图模式"（没展开工具栏）才保留圆角；
                    // 编辑态是方角（与 overlay 的编辑界面一致）。
                    if self.bar.is_none() {
                        apply_round_corners(&mut back);
                    }
                    premultiply(&mut back);
                    update_layered(hwnd, &back, wr.left, wr.top);
                    self.back = Some(back);
                    LRESULT(0)
                }
                WM_MOUSEMOVE => {
                    let x = (lp.0 & 0xFFFF) as i16 as i32;
                    let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
                    self.on_mouse_move(x, y);
                    LRESULT(0)
                }
                0x02A3u32 => {
                    // WM_MOUSELEAVE：鼠标移出窗口时清掉所有悬停态（同 overlay）
                    self.btns_visible = false;
                    self.btns_hover = -1;
                    if let Some(b) = self.bar.as_mut() {
                        b.hover = -1;
                    }
                    if let Some(sb) = self.sub.as_mut() {
                        sb.hover_kind = HoverKind::None;
                    }
                    let _ = Tooltip::hide();
                    self.invalidate();
                    LRESULT(0)
                }
                WM_LBUTTONDOWN => {
                    let x = (lp.0 & 0xFFFF) as i16 as i32;
                    let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
                    let _ = SetCapture(hwnd);
                    self.on_lbutton_down(x, y);
                    LRESULT(0)
                }
                WM_LBUTTONUP => {
                    self.finish_drag();
                    LRESULT(0)
                }
                WM_LBUTTONDBLCLK => {
                    if self.bar.is_some() {
                        // 编辑态：连点左键应等同于再按一次（继续绘制），
                        // 而不是"复制到剪贴板"——与初次标注时的手感保持一致。
                        let x = (lp.0 & 0xFFFF) as i16 as i32;
                        let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
                        let _ = SetCapture(hwnd);
                        self.on_lbutton_down(x, y);
                    } else {
                        self.save_clipboard();
                    }
                    LRESULT(0)
                }
                WM_RBUTTONDOWN => {
                    // 与 overlay 一致：先挂起，等过系统双击间隔；
                    // 这期间若收到双击右键就改复制到剪贴板，否则按单击退出。
                    self.rbtn_pending = true;
                    let dbl = windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime();
                    let _ = SetTimer(Some(hwnd), TIMER_RBTN, dbl.max(200), None);
                    LRESULT(0)
                }
                WM_RBUTTONDBLCLK => {
                    // 双击右键：取消退出，复制到剪贴板（同 overlay）。
                    // 先别退出：等这次右键的 WM_RBUTTONUP 到了再退，否则抬起
                    // 消息落到下面的窗口上会弹出对方的右键菜单。
                    self.rbtn_pending = false;
                    self.rbtn_after_copy = true;
                    self.copy_to_clipboard();
                    let _ = SetTimer(Some(hwnd), TIMER_RBTN, 300, None);
                    LRESULT(0)
                }
                WM_RBUTTONUP => {
                    // 右键抬起不交默认处理（否则 DefWindowProc 生成 WM_CONTEXTMENU）
                    if self.rbtn_after_copy {
                        self.rbtn_after_copy = false;
                        let _ = KillTimer(Some(hwnd), TIMER_RBTN);
                        crate::win32::app::quit(exit_code::CLIPBOARD);
                    }
                    LRESULT(0)
                }
                WM_MOUSEWHEEL => {
                    let delta = ((wp.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
                    if self.bar.is_some() {
                        self.save_sub_state();
                        self.bar = None;
                        self.state = ST_START;
                        self.cursor = Cursor::SizeAll;
                    }
                    if delta > 0 {
                        self.scale_num += 0.06;
                    } else {
                        self.scale_num -= 0.06;
                    }
                    if self.scale_num < 0.06 {
                        self.scale_num = 0.06;
                    }
                    self.resize_window();
                    LRESULT(0)
                }
                WM_KEYDOWN => {
                    // 与 overlay.on_key 保持同一套快捷键
                    let vk = wp.0 as u16;
                    match vk {
                        0x1B => {
                            crate::win32::app::quit(exit_code::ESC);
                            return LRESULT(0);
                        }
                        0x2E | 0x08 => {
                            // Delete / Backspace：删除当前悬停的图形
                            if self.canvas.remove_hover() {
                                self.sync_undo();
                                self.invalidate();
                            }
                            return LRESULT(0);
                        }
                        0x0D => {
                            // Enter：复制到剪贴板
                            self.save_clipboard();
                            return LRESULT(0);
                        }
                        _ => {}
                    }
                    let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
                    if ctrl {
                        match vk as u8 as char {
                            'Z' => {
                                // Ctrl+Shift+Z 也做重做（与 Ctrl+Y 并列）
                                if is_shift() {
                                    self.canvas.redo();
                                } else {
                                    self.canvas.undo();
                                }
                                self.sync_undo();
                                self.invalidate();
                            }
                            'Y' => {
                                self.canvas.redo();
                                self.sync_undo();
                                self.invalidate();
                            }
                            'S' => self.save_file(),
                            'C' => self.save_clipboard(),
                            'R' => crate::util::copy_color_and_exit(0),
                            'H' => crate::util::copy_color_and_exit(1),
                            'K' => crate::util::copy_color_and_exit(2),
                            'P' => {
                                let p = crate::win32::window::screen_cursor_pos();
                                crate::win32::gdi::set_clipboard_text(&format!(
                                    "{},{}",
                                    p.x, p.y
                                ));
                            }
                            _ => {}
                        }
                    }
                    LRESULT(0)
                }
                WM_TIMER => {
                    if wp.0 == TIMER_CARET {
                        if self.editor.is_some() {
                            self.caret_on = !self.caret_on;
                            self.invalidate();
                        } else {
                            let _ = KillTimer(Some(hwnd), TIMER_CARET);
                        }
                        return LRESULT(0);
                    }
                    if wp.0 == TIMER_HOVER {
                        let _ = KillTimer(Some(hwnd), TIMER_HOVER);
                        self.hover_timer_on = false;
                        self.canvas.hover = None;
                        self.invalidate();
                    }
                    if wp.0 == TIMER_RBTN {
                        let _ = KillTimer(Some(hwnd), TIMER_RBTN);
                        if self.rbtn_pending {
                            // 双击间隔内没等到双击 -> 按单击处理：退出（同 overlay）
                            self.rbtn_pending = false;
                            crate::win32::app::quit(exit_code::RIGHT_CLICK);
                        }
                        if self.rbtn_after_copy {
                            // 兜底：双击复制后没等到抬起也要退出
                            self.rbtn_after_copy = false;
                            crate::win32::app::quit(exit_code::CLIPBOARD);
                        }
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
                textedit::WM_APP_TEXT_DONE => {
                    self.commit_editor();
                    LRESULT(0)
                }
                textedit::WM_APP_TEXT_SEL => {
                    // 鼠标划选 / 移动插入点：文字没变，只需重画（含选区高亮/光标）
                    self.caret_on = true;
                    self.invalidate();
                    LRESULT(0)
                }
                textedit::WM_APP_TEXT_RESIZE => {
                    self.caret_on = true;
                    if lp.0 == 1 {
                        if let Some(ed) = self.editor.as_mut() {
                            ed.remeasure();
                        }
                    } else {
                        let delta = wp.0 as i16 as i32;
                        if let Some(ed) = self.editor.as_mut() {
                            let px = ed.font_px + if delta > 0 { 1.0 } else { -1.0 };
                            ed.set_font_size(px);
                        }
                    }
                    // 同 overlay：内容变化时把最新文本同步到画布图形
                    self.sync_editor_to_canvas();
                    self.invalidate();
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

impl Pin {
    fn on_mouse_move(&mut self, x: i32, y: i32) {
        // 同 overlay：若仍认为在拖动、但左键其实已松开（抬起消息丢失），
        // 先补一次松开处理，避免滑块/拖动状态卡住。
        let slider_held = self
            .sub
            .as_ref()
            .and_then(|sb| sb.slider)
            .map(|sl| sl.dragging)
            .unwrap_or(false);
        if (self.dragging || slider_held) && !is_left_down() {
            self.finish_drag();
        }
        let s = scale();

        // 滑块拖动优先：按住后即使移出滑块也继续更新（原版 QSlider 行为）
        let slider_dragging = self
            .sub
            .as_ref()
            .and_then(|sb| sb.slider)
            .map(|sl| sl.dragging)
            .unwrap_or(false);
        if slider_dragging {
            if let Some(sub) = self.sub.as_mut() {
                sub.set_slider_by_x(x, Point::new(0, 0));
            }
            self.invalidate();
            return;
        }
        if !self.btns_visible {
            self.btns_visible = true;
            unsafe {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: self.hwnd,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut tme);
            }
            self.invalidate();
        }
        let img_w = self.img_w();
        let img_h = self.img_h();

        // 滑块拖动中：实时更新粗细并显示数值提示（overlay 同样处理）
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
            self.invalidate();
            return;
        }

        // 右上角按钮（仅钉图模式；编辑态不显示也不做悬停）
        if self.bar.is_none()
            && y < (30.0 * s) as i32
            && x >= img_w - (66.0 * s) as i32
            && x < img_w
        {
            let half = img_w - (33.0 * s) as i32;
            let idx = if x < half { 0 } else { 1 };
            if self.btns_hover != idx {
                self.btns_hover = idx;
                self.invalidate();
            }
            // 悬停在右上角按钮（继续编辑 / 关闭）上时用普通光标（箭头），
            // 不能沿用"移动图片"的 SizeAll。
            self.cursor = Cursor::Arrow;
            return;
        } else if self.btns_hover != -1 {
            self.btns_hover = -1;
            self.invalidate();
        }

        // 工具条
        if self.bar.is_some() {
            let idx = self.bar_hit(x, y);
            let mut need_repaint = false;
            let mut tip: Option<&'static str> = None;
            if let Some(bar) = self.bar.as_mut() {
                if bar.hover != idx {
                    bar.hover = idx;
                    need_repaint = true;
                    if idx >= 0 {
                        tip = Some(bar.items[idx as usize].name);
                    }
                }
            }
            if need_repaint {
                match tip {
                    Some(name) => {
                        let _ = ui::tooltip_for(name);
                    }
                    None => {
                        let _ = Tooltip::hide();
                    }
                }
                self.invalidate();
            }
            if idx >= 0 {
                self.cursor = Cursor::Hand;
                return;
            }
            let mut changed = false;
            let mut new_hk = HoverKind::None;
            if let Some(sub) = self.sub.as_ref() {
                new_hk = sub.hit(x, y, Point::new(0, 0));
            }
            if let Some(sub) = self.sub.as_mut() {
                if sub.hover_kind != new_hk {
                    sub.hover_kind = new_hk;
                    changed = true;
                }
            }
            if changed {
                // 同 overlay：子栏悬停时按命中类型显示对应提示
                match new_hk {
                    HoverKind::Check(i) => {
                        if let Some(sub) = self.sub.as_ref() {
                            if let Some(c) = sub.checks.get(i) {
                                let _ = ui::tooltip_for(c.name);
                            }
                        }
                    }
                    HoverKind::Color(i) => {
                        let text = crate::lang::t(crate::app::lang(), ui::COLOR_NAMES[i]);
                        let p = crate::win32::window::screen_cursor_pos();
                        let _ = Tooltip::show(text, p.x, p.y);
                    }
                    HoverKind::Slider => {
                        self.show_slider_tip(x);
                    }
                    HoverKind::None => {
                        let _ = Tooltip::hide();
                    }
                }
                self.invalidate();
            } else if new_hk == HoverKind::Slider {
                // 同 overlay：悬停在滑块上时持续跟随显示数值
                self.show_slider_tip(x);
            }
            let hk = new_hk;
            if hk != HoverKind::None {
                self.cursor = Cursor::Hand;
                return;
            }
        }

        if y > img_h {
            return;
        }

        // 设备坐标 → 图像坐标
        let sc = self.scale_num.max(0.01);
        let ix = x as f32 / sc;
        let iy = y as f32 / sc;

        if self.dragging {
            if self.state > ST_TOOL || self.bar.is_some() {
                self.canvas.on_mouse_drag(ix, iy, is_shift());
                self.invalidate();
            } else if self.moving {
                let dx = x - self.press.x;
                let dy = y - self.press.y;
                unsafe {
                    let mut rc = RECT::default();
                    let _ = GetWindowRect(self.hwnd, &mut rc);
                    let _ = SetWindowPos(
                        self.hwnd,
                        None,
                        rc.left + dx,
                        rc.top + dy,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
            }
            return;
        }

        if self.state > ST_TOOL {
            // 与 overlay 一致：只有"选择"工具（11）才允许悬停显示移动光标，
            // 其他绘制工具悬停时不出现移动光标。
            match self.canvas.on_mouse_move(ix, iy, self.state == 11) {
                Some(c) => self.cursor = c,
                None => {
                    self.cursor = if self.state == 8 {
                        Cursor::IBeam
                    } else {
                        Cursor::Cross
                    };
                }
            }
            self.invalidate();
            // 同 overlay：移动鼠标时重置 800ms 悬停定时器
            self.set_hover_timer();
        } else {
            self.cursor = Cursor::SizeAll;
        }
    }

    /// 松开处理（WM_LBUTTONUP 与"消息丢失自愈"共用）
    fn finish_drag(&mut self) {
        let _ = unsafe { ReleaseCapture() };
        self.dragging = false;
        self.moving = false;
        if let Some(sb) = self.sub.as_mut() {
            if let Some(sl) = sb.slider.as_mut() {
                sl.dragging = false;
            }
        }
        if self.state > ST_TOOL || self.bar.is_some() {
            self.canvas.on_mouse_release();
            self.sync_undo();
            self.invalidate();
            // 同 overlay：画完 800ms 后清掉 hover 端点手柄
            self.set_hover_timer();
        }
    }

    fn on_lbutton_down(&mut self, x: i32, y: i32) {
        // 同 overlay：按下时收起提示框，避免旧提示残留在屏幕上
        let _ = Tooltip::hide();
        let s = scale();
        let img_w = self.img_w();
        let img_h = self.img_h();
        if self.editor.is_some() {
            self.commit_editor();
        }
        if self.bar.is_none()
            && y < (30.0 * s) as i32
            && x >= img_w - (66.0 * s) as i32
            && x < img_w
            && self.btns_visible
        {
            if self.btns_hover == 0 {
                self.reset_tool();
            } else if self.btns_hover == 1 {
                crate::win32::app::quit(exit_code::CLOSE);
            }
            return;
        }
        if self.bar.is_some() {
            let idx = self.bar_hit(x, y);
            if idx >= 0 {
                self.on_bar_click(idx);
                return;
            }
            if let Some(sub) = self.sub.as_mut() {
                let hk = sub.hit(x, y, Point::new(0, 0));
                if hk != HoverKind::None {
                    match hk {
                        HoverKind::Check(i) => {
                            if let Some(c) = sub.checks.get_mut(i) {
                                c.checked = !c.checked;
                            }
                        }
                        HoverKind::Slider => {
                            sub.set_slider_by_x(x, Point::new(0, 0));
                            if let Some(sl) = sub.slider.as_mut() {
                                sl.dragging = true;
                            }
                        }
                        HoverKind::Color(i) => {
                            if let Some(c) = sub.color.as_mut() {
                                c.selected = i;
                            }
                        }
                        HoverKind::None => {}
                    }
                    // 同 overlay：滑块按下只置 slider.dragging，不置整体 dragging
                    self.invalidate();
                    return;
                }
                // 点在子栏范围之外：不拦截，继续往下走（画布）
            }
        }
        if y > img_h {
            return;
        }
        let sc = self.scale_num.max(0.01);
        let ix = x as f32 / sc;
        let iy = y as f32 / sc;

        // 编辑态（展开工具栏）时一律交给画布处理：
        //  - 选中了工具 → new_kind = Some(工具) → 新建图形；
        //  - 没选中工具（state <= ST_TOOL）→ new_kind = None → 选择模式
        //    （点已有图形可移动）。
        // 之前只看 `state > ST_TOOL`，一旦取消选中工具（state 回到 ST_TOOL）
        // 就会落进 else 分支、什么都不做，看起来就是"选了工具也画不了"。
        if self.state > ST_TOOL || self.bar.is_some() {
            let new_kind = self.current_new_kind();
            let style = new_kind.map(|k| self.style_for(k)).unwrap_or_default();
            // 与 overlay 一致：勾选子栏"笔画橡皮擦"才走对象擦除，否则是普通橡皮擦
            self.canvas.erase_object = self.state == 10
                && self
                    .sub
                    .as_ref()
                    .map_or(false, |s| s.check_state("eraserObject"));
            match self.canvas.on_mouse_press(ix, iy, is_shift(), new_kind, style) {
                CanvasAction::None => {}
                CanvasAction::OpenText { shape, pos, text } => {
                    self.open_text_editor(shape, pos, text);
                }
            }
            self.invalidate();
            self.dragging = true;
        } else if self.bar.is_none() {
            // 只有在钉图模式（未展开工具栏）下才允许拖动图片；
            // 编辑模式下按住图片不应把整张图拖走。
            self.press = Point::new(x, y);
            self.moving = true;
            self.dragging = true;
        }
    }
}

/// 自绘圆角：把窗口四角在圆外的像素 alpha 清 0。
/// （不用 DwmExtendFrameIntoClientArea —— 它与逐像素透明冲突）
fn apply_round_corners(back: &mut Bitmap) {
    let r = (8.0 * scale()).round() as i32;
    if r <= 0 {
        return;
    }
    let (w, h) = (back.w, back.h);
    let r = r.min(w).min(h);
    if r <= 0 {
        return;
    }
    let px = back.pixels_mut();
    for y in 0..r {
        for x in 0..r {
            let dx = r - x;
            let dy = r - y;
            if dx * dx + dy * dy > r * r {
                px[(y * w + x) as usize] = 0;
                px[(y * w + (w - 1 - x)) as usize] = 0;
                px[((h - 1 - y) * w + x) as usize] = 0;
                px[((h - 1 - y) * w + (w - 1 - x)) as usize] = 0;
            }
        }
    }
}

/// UpdateLayeredWindow 要求预乘 alpha；GDI+ 画出来的是直通 alpha，这里转换。
fn premultiply(back: &mut Bitmap) {
    for p in back.pixels_mut().iter_mut() {
        let a = (*p >> 24) & 0xFF;
        if a == 0 {
            *p = 0;
        } else if a < 255 {
            let r = (*p >> 16) & 0xFF;
            let g = (*p >> 8) & 0xFF;
            let b = *p & 0xFF;
            *p = (a << 24)
                | ((r * a / 255) << 16)
                | ((g * a / 255) << 8)
                | (b * a / 255);
        }
    }
}

/// 用 UpdateLayeredWindow 把带 alpha 的位图上屏（逐像素透明）。
fn update_layered(hwnd: HWND, back: &Bitmap, x: i32, y: i32) {
    unsafe {
        let screen_dc = windows::Win32::Graphics::Gdi::GetDC(None);
        let pt_dst = windows::Win32::Foundation::POINT { x, y };
        let sz = windows::Win32::Foundation::SIZE {
            cx: back.w,
            cy: back.h,
        };
        let pt_src = windows::Win32::Foundation::POINT { x: 0, y: 0 };
        let blend = windows::Win32::Graphics::Gdi::BLENDFUNCTION {
            BlendOp: 0,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: 1, // AC_SRC_ALPHA
        };
        let _ = UpdateLayeredWindow(
            hwnd,
            Some(screen_dc),
            Some(&pt_dst),
            Some(&sz),
            Some(back.hdc),
            Some(&pt_src),
            windows::Win32::Foundation::COLORREF(0),
            Some(&blend),
            windows::Win32::UI::WindowsAndMessaging::ULW_ALPHA,
        );
        let _ = windows::Win32::Graphics::Gdi::ReleaseDC(None, screen_dc);
    }
}

fn is_left_down() -> bool {
    unsafe { GetKeyState(VK_LBUTTON.0 as i32) < 0 }
}

fn is_shift() -> bool {
    unsafe { GetKeyState(VK_SHIFT.0 as i32) < 0 }
}
