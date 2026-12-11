//! 画布：背景图 + 图形层（对应 Win/Canvas.cpp）
//!
//! 内存策略：图形层（board）在第一次绘制时才分配；
//! 只截屏不标注时，额外内存为 0。

use crate::geom::{Point, Rect};
use crate::shapes::{Kind, Shape, Style, ST_READY, ST_UNDO};
use crate::win32::gdi::Bitmap;
use crate::win32::gfx::{self, Graphics};
use crate::win32::window::{scale, Cursor};

pub enum CanvasAction {
    None,
    /// 需要打开文本编辑器
    OpenText {
        shape: Option<usize>,
        pos: Point,
        text: String,
    },
}

pub struct Canvas {
    pub bg: Bitmap,
    pub board: Option<Bitmap>,
    pub shapes: Vec<Shape>,
    pub cur: Option<Shape>,
    pub hover: Option<usize>,
}

impl Canvas {
    pub fn new(bg: Bitmap) -> Canvas {
        Canvas {
            bg,
            board: None,
            shapes: Vec::new(),
            cur: None,
            hover: None,
        }
    }

    pub fn ensure_board(&mut self) -> &mut Bitmap {
        if self.board.is_none() {
            let mut b = Bitmap::new(self.bg.w, self.bg.h);
            b.fill(0);
            self.board = Some(b);
        }
        self.board.as_mut().unwrap()
    }

    pub fn board_graphics(&mut self) -> Graphics {
        self.ensure_board();
        let b = self.board.as_ref().unwrap();
        let g = Graphics::from_bitmap(b);
        // 标注画在透明图形层上，用灰阶抗锯齿（ClearType 在这里会出彩边）
        g.set_text_hint_grayscale();
        g
    }

    // ------------------------------------------------------------ 撤销/重做

    pub fn undo(&mut self) {
        if self.shapes.is_empty() {
            return;
        }
        for i in (0..self.shapes.len()).rev() {
            if self.shapes[i].state != ST_UNDO {
                self.shapes[i].state = ST_UNDO;
                if self.shapes[i].kind == Kind::Number {
                    crate::shapes::number_reset_by(-1);
                }
                break;
            }
        }
        self.rebuild_board();
    }

    pub fn redo(&mut self) {
        if self.shapes.is_empty() {
            return;
        }
        for i in 0..self.shapes.len() {
            if self.shapes[i].state == ST_UNDO {
                self.shapes[i].state = ST_READY;
                if self.shapes[i].kind == Kind::Number {
                    crate::shapes::number_reset_by(1);
                }
                break;
            }
        }
        self.rebuild_board();
    }

    pub fn has_ready(&self) -> bool {
        self.shapes.iter().any(|s| s.state != ST_UNDO)
    }

    pub fn has_undo_item(&self) -> bool {
        self.shapes.iter().any(|s| s.state == ST_UNDO)
    }

    pub fn rebuild_board(&mut self) {
        if self.board.is_none() {
            if self.shapes.iter().all(|s| s.state == ST_UNDO) {
                return;
            }
        }
        if let Some(b) = self.board.as_mut() {
            b.fill(0);
        }
        let g = self.board_graphics();
        for s in &self.shapes {
            if s.state == ST_UNDO {
                continue;
            }
            s.paint(&g);
        }
    }

    // ------------------------------------------------------------ 鼠标

    /// `new_kind` 为当前工具新建元素时的类型（已由工具条决定矩形/线条变体）
    pub fn on_mouse_press(
        &mut self,
        x: f32,
        y: f32,
        shift: bool,
        new_kind: Option<Kind>,
        style: Style,
    ) -> CanvasAction {
        // 文本元素：命中即重新编辑
        for i in (0..self.shapes.len()).rev() {
            if self.shapes[i].state == ST_UNDO {
                continue;
            }
            let sh = &self.shapes[i];
            if sh.kind == Kind::Text
                && sh.state == ST_READY
                && sh.container.contains(Point::new(x as i32, y as i32))
            {
                let pos = Point::new(sh.container.x, sh.container.y);
                let text = sh.text.clone();
                self.remove_from_board(i);
                self.hover = None;
                return CanvasAction::OpenText {
                    shape: Some(i),
                    pos,
                    text,
                };
            }
        }

        // 已有元素：**只在"没有选中绘制工具"（选择模式）时**才做命中测试。
        // 硬证据（用户反馈）：选中"线条"工具后，若新线条的起点恰好落在
        // 已有线条的端点上，会误判成"编辑已有图形"——把该图形从画布取出
        // 并进入拖拽端点状态，于是拖出一条诡异的直线；松手时若判定无效，
        // 该图形又被丢弃，直线随之消失。
        // 现在：有绘制工具时按下一律新建，只有选择模式才移动/编辑已有图形。
        if new_kind.is_none() {
            for i in (0..self.shapes.len()).rev() {
                if self.shapes[i].state == ST_UNDO {
                    continue;
                }
                // 橡皮擦痕迹不参与命中：用户要求"擦掉就是擦掉了"，
                // 擦除区域不能再像普通图形那样被选中或被移动。
                if self.shapes[i].is_eraser() {
                    continue;
                }
                let act = self.shapes[i].mouse_press(x, y, shift);
                if act.hit {
                    // 被选中的图形若被橡皮擦擦过，先撤销那些擦除，
                    // 让它恢复成完整笔画后再移动 —— 即"像没有被擦除之前
                    // 一样整体移动"，同时避免擦除痕迹留在原地擦到别处。
                    let dropped = self.drop_erasers_overlapping(i);
                    if act.remove_from_board || dropped {
                        self.remove_from_board(i);
                    }
                    self.cur = Some(self.shapes.remove(i));
                    self.hover = None;
                    return CanvasAction::None;
                }
            }
        }

        // 新建
        if new_kind == Some(Kind::Text) {
            self.cur = Some(Shape::new(Kind::Text, style));
            return CanvasAction::OpenText {
                shape: None,
                pos: Point::new(x as i32 - 10, y as i32 - 10),
                text: String::new(),
            };
        }
        let Some(kind) = new_kind else {
            return CanvasAction::None;
        };
        let mut shape = Shape::new(kind, style);
        if kind == Kind::MosaicRect || kind == Kind::MosaicLine {
            shape.blocks = Some(Box::new(self.build_mosaic()));
        }
        shape.mouse_press(x, y, shift);
        self.cur = Some(shape);
        self.hover = None;
        CanvasAction::None
    }

    pub fn on_mouse_drag(&mut self, x: f32, y: f32, shift: bool) {
        if let Some(c) = self.cur.as_mut() {
            c.mouse_drag(x, y, shift);
        }
    }

    pub fn on_mouse_release(&mut self) {
        let Some(cur) = self.cur.as_mut() else {
            return;
        };
        let kind = cur.kind;
        let ok = cur.mouse_release();
        if kind == Kind::Text {
            return; // 等待编辑器提交
        }
        if ok {
            let shape = self.cur.take().unwrap();
            let idx = self.commit(shape);
            self.hover = Some(idx);
        } else {
            self.cur = None;
            self.hover = None;
        }
    }

    /// 直接加入一个已完成的元素（自检、粘贴等场景）
    pub fn push_shape(&mut self, shape: Shape) -> usize {
        self.commit(shape)
    }

    fn commit(&mut self, shape: Shape) -> usize {
        {
            let g = self.board_graphics();
            shape.paint(&g);
        }
        // undo 之后的元素全部丢弃（与 Qt 版一致）
        while let Some(pos) = self.shapes.iter().position(|s| s.state == ST_UNDO) {
            self.shapes.remove(pos);
        }
        self.shapes.push(shape);
        self.shapes.len() - 1
    }

    pub fn on_mouse_move(&mut self, x: f32, y: f32) -> Option<Cursor> {
        for i in (0..self.shapes.len()).rev() {
            if self.shapes[i].state == ST_UNDO {
                continue;
            }
            // 橡皮擦痕迹不参与悬停：否则鼠标划过时会把它的端点手柄画出来，
            // 让人误以为这块擦痕可以拖拽（它实际已不可选中）。
            if self.shapes[i].is_eraser() {
                continue;
            }
            let act = self.shapes[i].mouse_move(x, y, true);
            if act.hit {
                self.hover = Some(i);
                return act.cursor;
            }
        }
        self.hover = None;
        None
    }

    /// 把"与该图形相交的橡皮擦痕迹"标记为撤销，返回是否有变动。
    /// 目的：笔画被擦除后若仍要移动，应该整体移动（恢复完整），
    /// 而不是带着固定位置的擦除痕迹一起走、把别处也擦掉。
    fn drop_erasers_overlapping(&mut self, idx: usize) -> bool {
        if idx >= self.shapes.len() {
            return false;
        }
        let b = self.shapes[idx].bounds();
        let mut hit: Vec<usize> = Vec::new();
        for (i, s) in self.shapes.iter().enumerate() {
            if i == idx || s.state == ST_UNDO || !s.is_eraser() {
                continue;
            }
            if s.bounds().intersects(&b) {
                hit.push(i);
            }
        }
        if hit.is_empty() {
            return false;
        }
        for i in hit {
            self.shapes[i].state = ST_UNDO;
        }
        true
    }

    pub fn remove_from_board(&mut self, idx: usize) {
        if idx >= self.shapes.len() {
            return;
        }
        if let Some(b) = self.board.as_mut() {
            b.fill(0);
        } else {
            return;
        }
        let g = self.board_graphics();
        for (i, s) in self.shapes.iter().enumerate() {
            if i == idx || s.state == ST_UNDO {
                continue;
            }
            s.paint(&g);
        }
    }

    pub fn remove_hover(&mut self) -> bool {
        let Some(idx) = self.hover else {
            return false;
        };
        if idx >= self.shapes.len() {
            self.hover = None;
            return false;
        }
        self.shapes[idx].state = ST_UNDO;
        self.hover = None;
        self.rebuild_board();
        true
    }

    // ------------------------------------------------------------ 绘制

    pub fn paint(&self, g: &Graphics) {
        if let Some(b) = self.board.as_ref() {
            g.draw_image_at(b, 0, 0);
        }
        if let Some(c) = self.cur.as_ref() {
            c.paint(g);
        }
        if let Some(idx) = self.hover {
            if let Some(s) = self.shapes.get(idx) {
                // 二次保护：橡皮擦痕迹即使因为状态残留被设为 hover，
                // 也绝不绘制端点手柄。
                if !s.is_eraser() {
                    s.paint_dragger(g);
                }
            }
        }
    }

    /// 生成目标图：背景 + 图形层（裁剪到 rect）
    pub fn target_image(&self, rect: &Rect) -> Bitmap {
        let out = Bitmap::new(rect.w.max(1), rect.h.max(1));
        self.bg.blit_to(out.hdc, 0, 0, rect);
        if let Some(b) = self.board.as_ref() {
            let g = Graphics::from_bitmap(&out);
            g.draw_image(b, &Rect::new(0, 0, rect.w, rect.h), rect);
        }
        out
    }

    /// 更新文本元素并提交
    pub fn finish_text(&mut self, idx: Option<usize>, container: Rect, text: String) {
        if let Some(i) = idx {
            if i < self.shapes.len() {
                let mut shape = self.shapes.remove(i);
                shape.container = container;
                shape.text = text;
                shape.state = ST_READY;
                let g = self.board_graphics();
                shape.paint(&g);
                drop(g);
                self.shapes.insert(i, shape);
                self.cur = None;
                self.hover = Some(i);
            }
            return;
        }
        if let Some(mut c) = self.cur.take() {
            c.container = container;
            c.text = text;
            c.state = ST_READY;
            self.commit(c);
        }
    }

    /// 取消正在编辑的文本
    pub fn cancel_text(&mut self, idx: Option<usize>) {
        if let Some(i) = idx {
            if i < self.shapes.len() {
                self.shapes.remove(i);
            }
        }
        self.cur = None;
    }

    fn build_mosaic(&mut self) -> gfx::BlockMap {
        // 背景 + 已有图形 的快照，用于采样
        let snap = Bitmap::new(self.bg.w, self.bg.h);
        self.bg.blit_to(snap.hdc, 0, 0, &Rect::new(0, 0, self.bg.w, self.bg.h));
        if let Some(b) = self.board.as_ref() {
            let g = Graphics::from_bitmap(&snap);
            g.draw_image_at(b, 0, 0);
        }
        let block = (18.0 * scale()).round() as i32;
        gfx::build_blocks(&snap, block.max(2))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shapes::ST_TEMP;

    fn make_ready_line() -> Shape {
        let mut line = Shape::new(Kind::Line, Style::default());
        line.mouse_press(20.0, 20.0, false);
        line.mouse_drag(120.0, 20.0, false);
        let _ = line.mouse_release();
        line.state = ST_READY;
        line
    }

    /// 回归：选中绘制工具时，按在已有图形的端点上不能"抢走"该图形。
    /// 用户实测：画第二条线的起点落在第一条线起点上时，会误进入编辑状态、
    /// 拖出一条诡异直线，松手后消失。
    #[test]
    fn drawing_tool_does_not_steal_existing_shape() {
        // Bitmap 构造不依赖窗口，这里只用到尺寸
        let mut c = Canvas::new(Bitmap::new(200, 200));
        let mut line = make_ready_line();
        // 模拟鼠标悬停在该线条的起点拖拽点上
        line.hover = 0;
        c.shapes.push(line);

        let _ = c.on_mouse_press(21.0, 20.0, false, Some(Kind::Line), Style::default());

        // 已有图形必须留在列表里，而不是被取走
        assert_eq!(c.shapes.len(), 1, "绘制工具下不应取走已有图形");
        assert!(c.cur.is_some(), "应当新建了一个线条");
        // 新建的图形处于"临时/进行中"状态，且起点就是按下点
        let cur = c.cur.as_ref().unwrap();
        assert_eq!(cur.kind, Kind::Line);
        assert!(cur.state == ST_TEMP || cur.state > ST_READY, "新图形应是进行中状态");
    }

    fn make_ready_eraser() -> Shape {
        let mut er = Shape::new(Kind::EraserRect, Style::default());
        er.mouse_press(50.0, 15.0, false);
        er.mouse_drag(70.0, 25.0, false);
        let _ = er.mouse_release();
        er.state = ST_READY;
        er
    }

    /// 橡皮擦痕迹不能被选中/移动（"擦掉就是擦掉了"）。
    #[test]
    fn eraser_shape_is_not_selectable() {
        let mut c = Canvas::new(Bitmap::new(200, 200));
        let mut er = make_ready_eraser();
        er.hover = 0; // 即使鼠标正好悬在它的拖拽点上
        c.shapes.push(er);

        let _ = c.on_mouse_press(51.0, 16.0, false, None, Style::default());
        assert_eq!(c.shapes.len(), 1, "橡皮擦痕迹不应被取出");
        assert!(c.cur.is_none(), "不应进入拖拽状态");
    }

    /// 鼠标悬停在橡皮擦痕迹上不应产生端点手柄（hover 必须为空）。
    #[test]
    fn eraser_shape_has_no_hover() {
        let mut c = Canvas::new(Bitmap::new(200, 200));
        c.shapes.push(make_ready_eraser());
        let _ = c.on_mouse_move(51.0, 16.0);
        assert!(c.hover.is_none(), "橡皮擦不应产生悬停（会画出端点手柄）");
    }

    /// 移动一个被擦除过的笔画时，与它相交的擦除痕迹应被撤销，
    /// 使该笔画能"像没被擦除之前一样整体移动"。
    #[test]
    fn moving_erased_shape_drops_overlapping_erasers() {
        let mut c = Canvas::new(Bitmap::new(200, 200));
        let mut line = make_ready_line(); // (20,20)->(120,20)
        line.hover = 0;
        c.shapes.push(line);
        c.shapes.push(make_ready_eraser()); // 覆盖 (50,15)-(70,25)，与线段相交

        let _ = c.on_mouse_press(21.0, 20.0, false, None, Style::default());

        let undo_cnt = c.shapes.iter().filter(|s| s.state == ST_UNDO).count();
        assert_eq!(undo_cnt, 1, "相交的擦除痕迹应被撤销，让笔画恢复完整");
        assert!(c.cur.is_some(), "笔画应被取出以便整体移动");
        assert!(c.cur.as_ref().unwrap().kind == Kind::Line);
    }

    /// 选择模式（无绘制工具）下仍应能命中并取出已有图形用于移动/编辑。
    #[test]
    fn select_mode_still_grabs_existing_shape() {
        let mut c = Canvas::new(Bitmap::new(200, 200));
        let mut line = make_ready_line();
        line.hover = 0;
        c.shapes.push(line);

        let _ = c.on_mouse_press(21.0, 20.0, false, None, Style::default());
        assert_eq!(c.shapes.len(), 0, "选择模式应取出已有图形");
        assert!(c.cur.is_some());
    }
}
