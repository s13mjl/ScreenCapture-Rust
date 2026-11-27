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

        // 已有元素
        for i in (0..self.shapes.len()).rev() {
            if self.shapes[i].state == ST_UNDO {
                continue;
            }
            let act = self.shapes[i].mouse_press(x, y, shift);
            if act.hit {
                if act.remove_from_board {
                    self.remove_from_board(i);
                }
                self.cur = Some(self.shapes.remove(i));
                self.hover = None;
                return CanvasAction::None;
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
            let act = self.shapes[i].mouse_move(x, y, true);
            if act.hit {
                self.hover = Some(i);
                return act.cursor;
            }
        }
        self.hover = None;
        None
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
                s.paint_dragger(g);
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
