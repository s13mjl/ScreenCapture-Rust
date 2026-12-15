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
    cursor: Cursor,
    back: Option<Bitmap>,
}

pub fn create(pos: Point, img: Bitmap) -> Option<HWND> {
    let w = img.w;
    let h = img.h;
    let pin = Pin {
        hwnd: HWND::default(),
        canvas: Canvas::new(img),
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
        cursor: Cursor::SizeAll,
        back: None,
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
    let img = ov.canvas.target_image(&ov.mask);
    let pos = Point::new(ov.mask.x + ov.ox, ov.mask.y + ov.oy);
    if create(pos, img).is_some() {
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

    fn save_clipboard(&mut self) {
        let img = self.target_image();
        util::img_to_clipboard(&img);
        crate::win32::app::quit(exit_code::CLIPBOARD);
    }

    fn save_file(&mut self) {
        let img = self.target_image();
        if util::save_to_file(&img) {
            crate::win32::app::quit(exit_code::SAVE_FILE);
        }
    }

    fn reset_tool(&mut self) {
        if self.bar.is_some() {
            self.bar = None;
            self.sub = None;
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
            // 默认选中「选择」工具（state 11）：既能满足 `state > ST_TOOL`
            // 进入画布编辑分支，又和第一次截图编辑一样是"选择模式"，
            // 不会一进来就默认为矩形工具。
            self.state = 11;
            self.cursor = Cursor::SizeAll;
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
                if self.sub.is_some() {
                    self.sub = None;
                }
                {
                    let b = self.bar.as_mut().unwrap();
                    b.uncheck_all_except(idx as usize);
                    b.items[idx as usize].checked = new_checked;
                }
                if !new_checked {
                    self.state = ST_TOOL;
                    self.cursor = Cursor::SizeAll;
                    self.resize_window();
                    return;
                }
                self.state = item.state;
                self.cursor = if item.state == 8 {
                    Cursor::IBeam
                } else {
                    Cursor::Cross
                };
                let s = scale();
                let bar_ref = self.bar.as_ref().unwrap();
                let center = bar_ref.item_center_x(idx, Point::new(0, 0)) - bar_ref.x;
                let bar_y = bar_ref.y;
                let bar_h = bar_ref.h;
                let bar_x = bar_ref.x;
                if let Some(mut sb) = SubBar::new(item.state, None) {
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
        let cx = img_pos.x as f32 * self.scale_num;
        let cy = img_pos.y as f32 * self.scale_num;
        let pos = Point::new(ox + cx as i32, oy + cy as i32);
        let sample = self.sample_color(img_pos.x + 20, img_pos.y + 10);
        let font_scaled = font_px * self.scale_num;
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
        }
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
        } else {
            self.canvas
                .finish_text(idx, rect, text, font_px, bold, italic);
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

                        // 右上角两个按钮
                        if self.btns_visible {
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
                        Tooltip::clamp_within(cw, chh);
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
                    // WM_MOUSELEAVE
                    self.btns_visible = false;
                    self.btns_hover = -1;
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
                    let _ = ReleaseCapture();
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
                    }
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
                    if self.bar.is_some() {
                        // 编辑态：右键结束本次编辑（回到浏览态），不关闭钉图；
                        // 只有浏览态右键才是"关掉这张钉图"。
                        self.reset_tool();
                        self.invalidate();
                    } else {
                        crate::win32::app::quit(exit_code::RIGHT_CLICK);
                    }
                    LRESULT(0)
                }
                WM_MOUSEWHEEL => {
                    let delta = ((wp.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
                    if self.bar.is_some() {
                        self.bar = None;
                        self.sub = None;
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
                    let vk = wp.0 as u16;
                    if vk == VK_ESCAPE.0 {
                        crate::win32::app::quit(exit_code::ESC);
                        return LRESULT(0);
                    }
                    let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
                    if ctrl {
                        match vk as u8 as char {
                            'S' => self.save_file(),
                            'C' => self.save_clipboard(),
                            'Z' => {
                                self.canvas.undo();
                                self.sync_undo();
                                self.invalidate();
                            }
                            'Y' => {
                                self.canvas.redo();
                                self.sync_undo();
                                self.invalidate();
                            }
                            _ => {}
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
                textedit::WM_APP_TEXT_RESIZE => {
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

        // 右上角按钮
        if y < (30.0 * s) as i32 && x >= img_w - (66.0 * s) as i32 && x < img_w {
            let half = img_w - (33.0 * s) as i32;
            let idx = if x < half { 0 } else { 1 };
            if self.btns_hover != idx {
                self.btns_hover = idx;
                self.invalidate();
            }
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
            let mut hk = HoverKind::None;
            let mut changed = false;
            if let Some(sub) = self.sub.as_mut() {
                hk = sub.hit(x, y, Point::new(0, 0));
                if sub.hover_kind != hk {
                    sub.hover_kind = hk;
                    changed = true;
                }
            }
            if changed {
                self.invalidate();
            }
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
        } else {
            self.cursor = Cursor::SizeAll;
        }
    }

    fn on_lbutton_down(&mut self, x: i32, y: i32) {
        let s = scale();
        let img_w = self.img_w();
        let img_h = self.img_h();
        if self.editor.is_some() {
            self.commit_editor();
        }
        if y < (30.0 * s) as i32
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
                    if hk == HoverKind::Slider {
                        self.dragging = true;
                    }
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

fn is_shift() -> bool {
    unsafe { GetKeyState(VK_SHIFT.0 as i32) < 0 }
}
