//! 画布：背景图 + 图形层（对应 Win/Canvas.cpp）
//!
//! 内存策略：图形层（board）在第一次绘制时才分配；
//! 只截屏不标注时，额外内存为 0。

use crate::geom::{Point, Rect};
use crate::shapes::{Kind, Shape, Style, ST_READY, ST_TEMP, ST_UNDO};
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
    /// 正在用"笔画橡皮擦"拖动中
    erasing: bool,
    /// 当前是否处于选择模式（只有选择模式才显示端点手柄与移动光标）
    select_mode: bool,
    /// 橡皮擦是否处于"笔画橡皮擦"（对象擦除）模式；false = 普通像素擦除
    pub erase_object: bool,
    /// 操作序号发生器（画图与擦除共用，用于判断撤销顺序）
    op_seq: u64,
    /// 每次笔画橡皮擦删除的图形副本（含操作序号），供撤销使用
    erase_undo: Vec<(u64, Vec<Shape>)>,
    /// 当前这一次擦除中已删除的图形
    erasing_deleted: Vec<Shape>,
    /// 本次擦除产生、需要界面重绘的屏幕区域（由 Overlay 取走并 invalidate）
    pub erase_dirty: Rect,
}

impl Canvas {
    pub fn new(bg: Bitmap) -> Canvas {
        Canvas {
            bg,
            board: None,
            shapes: Vec::new(),
            cur: None,
            hover: None,
            erasing: false,
            select_mode: false,
            erase_object: false,
            op_seq: 0,
            erase_undo: Vec::new(),
            erasing_deleted: Vec::new(),
            erase_dirty: Rect::ZERO,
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
        // 先判断"最近一次擦除"是否比"最近一次画图"更晚；晚于则撤销擦除。
        // 擦除不在 shapes 里（被移除），所以必须靠操作序号来排序。
        let last_erase = self.erase_undo.last().map(|(t, _)| *t);
        let last_shape = self
            .shapes
            .iter()
            .filter(|s| s.state != ST_UNDO)
            .map(|s| s.born)
            .max();
        let undo_erase = match (last_erase, last_shape) {
            (Some(e), Some(s)) => e > s,
            (Some(_), None) => true,
            _ => false,
        };
        if undo_erase {
            if let Some((_, deleted)) = self.erase_undo.pop() {
                for sh in deleted {
                    // 必须按绘制序号插回**原来的位置**，不能 push 到末尾：
                    // 绘制顺序 = 列表顺序，若恢复的图形被排到最后，它会盖在
                    // 后面那些"橡皮擦痕迹"之上，把擦除效果整个抹掉 ——
                    // 看上去就成了"两次擦除一起被撤回了"。
                    let pos = self
                        .shapes
                        .iter()
                        .position(|s| s.born > sh.born)
                        .unwrap_or(self.shapes.len());
                    self.shapes.insert(pos, sh);
                }
                self.rebuild_board();
            }
            return;
        }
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

    /// 是否有可撤销的操作：既包括可见图形，也包括"擦除"记录。
    /// 笔画橡皮擦会把图形移出 shapes，若只看图形，擦除后撤销按钮会变灰，
    /// 用户就完全没法撤销擦除了。
    pub fn has_undoable(&self) -> bool {
        self.has_ready() || !self.erase_undo.is_empty()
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
        // 文本元素：只有在"文本"工具下才重新编辑。
        // 选择模式下点文本应该是移动它（交给后面"已有元素"的命中逻辑）。
        if new_kind == Some(Kind::Text) {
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
                    if act.remove_from_board {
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
            // 不再创建 cur：文本图形由 open_text_editor 直接放进画布，
            // 编辑期间就以真实图形的身份参与渲染（与提交后完全同路径）。
            return CanvasAction::OpenText {
                shape: None,
                pos: Point::new(x as i32 - 10, y as i32 - 10),
                text: String::new(),
            };
        }
        let Some(kind) = new_kind else {
            return CanvasAction::None;
        };
        // 笔画橡皮擦：不创建图形，直接删除"碰到"的整个图形
        //（用户要求：一碰到笔画/矩形等，就把那一次画的整个删掉）
        if kind == Kind::EraserLine && self.erase_object {
            self.erasing = true;
            self.erasing_deleted.clear();
            self.erase_dirty = Rect::ZERO;
            self.hover = None;
            self.erase_shapes_at(x, y);
            return CanvasAction::None;
        }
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
        if self.erasing {
            // 笔画橡皮擦：删到图形时由 erase_shapes_at 内部做**局部**重绘，
            // 并把脏区记到 erase_dirty 供 Overlay 刷新界面。
            // 早先这里每次都 repaint_all()，全画面重绘导致明显卡顿。
            self.erase_shapes_at(x, y);
            return;
        }
        let mut is_pixel_erasing = false;
        if let Some(c) = self.cur.as_mut() {
            c.mouse_drag(x, y, shift);
            is_pixel_erasing = c.kind == Kind::EraserLine;
        }
        // 普通橡皮擦：把当前路径**即时**擦到画布层，而不是等松手才生效
        if is_pixel_erasing {
            // 关键：拖动中的 cur 状态是 ST_TEMP，而 paint_line 只在
            // ST_READY 时才真正执行"擦除"，否则什么都不画 —— 之前正是
            // 因为没处理这一点，橡皮擦看上去要等松手才生效。
            // 这里临时切到 ST_READY 擦一次，再恢复原状态。
            let saved = if let Some(c) = self.cur.as_mut() {
                let st = c.state;
                c.state = ST_READY;
                Some(st)
            } else {
                None
            };
            let g = self.board_graphics();
            if let Some(c) = self.cur.as_ref() {
                c.paint(&g);
            }
            if let (Some(st), Some(c)) = (saved, self.cur.as_mut()) {
                c.state = st;
            }
        }
    }

    pub fn on_mouse_release(&mut self) {
        if self.erasing {
            self.erasing = false;
            if !self.erasing_deleted.is_empty() {
                // 记录这次擦除操作，让它可以被撤销
                let seq = self.op_seq;
                self.op_seq += 1;
                let deleted = std::mem::take(&mut self.erasing_deleted);
                self.erase_undo.push((seq, deleted));
            }
            self.repaint_all();
            return;
        }
        let Some(cur) = self.cur.as_mut() else {
            return;
        };
        let kind = cur.kind;
        // 只有"新建文本"（还没进过编辑器，state 仍是 ST_TEMP）才需要等待
        // 编辑器提交；而"拖动已有文本"（ST_MOVING）必须正常走提交流程，
        // 否则它会从 shapes 里被取出后永远不回去 —— 表现就是文本被删掉。
        let awaiting_editor = kind == Kind::Text && cur.state == ST_TEMP;
        let ok = cur.mouse_release();
        if awaiting_editor {
            return;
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

    fn commit(&mut self, mut shape: Shape) -> usize {
        {
            let g = self.board_graphics();
            shape.paint(&g);
        }
        // undo 之后的元素全部丢弃（与 Qt 版一致）
        while let Some(pos) = self.shapes.iter().position(|s| s.state == ST_UNDO) {
            self.shapes.remove(pos);
        }
        shape.born = self.op_seq;
        self.op_seq += 1;
        self.shapes.push(shape);
        self.shapes.len() - 1
    }

    pub fn on_mouse_move(&mut self, x: f32, y: f32, select_mode: bool) -> Option<Cursor> {
        self.select_mode = select_mode;
        // 非选择模式（选中了线条/矩形等绘制工具）时不做悬停检测：
        // 鼠标划过已有图形既不显示端点手柄、也不显示移动光标，
        // 否则用户会误以为当前工具能直接拖动图形。
        if !select_mode {
            self.hover = None;
            return None;
        }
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
                // 选择模式下鼠标压在文本上时是"移动"而不是编辑，
                // 光标必须相应显示为移动光标（SizeAll）；文本工具下仍是 I 形。
                if select_mode && self.shapes[i].kind == Kind::Text {
                    return Some(Cursor::SizeAll);
                }
                return act.cursor;
            }
        }
        self.hover = None;
        None
    }

    /// 笔画橡皮擦：删除"碰到"点 (x,y) 的整个图形（那一次画的全部）。
    /// 用包围盒+少量容差判定，符合"擦到图形就整块删掉"的直觉。
    fn erase_shapes_at(&mut self, x: f32, y: f32) -> bool {
        let mut hit: Vec<usize> = Vec::new();
        for (i, s) in self.shapes.iter().enumerate() {
            if s.state == ST_UNDO {
                continue;
            }
            // 不删"橡皮擦痕迹"本身：它是已经擦除的结果，不是可被对象擦除的图形。
            // 否则普通橡皮擦+笔画橡皮擦混用时，笔画橡皮擦会顺手删掉普通橡皮擦
            // 的痕迹记录，撤销时两者被绑在一起、一次撤销掉两个效果。
            if s.is_eraser() {
                continue;
            }
            // 用"点到图形实际形状"的距离判定，而不是包围盒：
            // 斜线的包围盒是整块矩形，鼠标落在盒内却没碰到线也会被误擦。
            // 容差 6px 便于擦到细线，与笔画粗细无关。
            if s.dist_to_point(x, y) <= 6.0 {
                hit.push(i);
            }
        }
        if hit.is_empty() {
            return false;
        }
        // 从后往前移除（移除会改变索引），并把副本暂存起来供撤销
        let mut dirty = Rect::ZERO;
        for &i in hit.iter().rev() {
            let mut sh = self.shapes.remove(i);
            dirty = dirty.union(&sh.bounds());
            sh.state = ST_READY;
            self.erasing_deleted.push(sh);
        }
        // 只重绘被删图形所在的区域（全量重绘会让拖动明显卡顿）
        self.erase_repaint_region(dirty);
        // 把脏区报给 Overlay，否则屏幕不会刷新、看起来"没擦"
        self.erase_dirty = self.erase_dirty.union(&dirty);
        true
    }

    /// 只清除并重绘指定区域的画布内容（其他区域不动）。
    fn erase_repaint_region(&mut self, r: Rect) {
        if self.board.is_none() || r.is_empty() {
            return;
        }
        let g = self.board_graphics();
        g.set_clip(&r);
        g.set_source_copy(true);
        g.fill_rectf(0x0000_0000, &r.to_rectf());
        g.set_source_copy(false);
        for s in self.shapes.iter() {
            if s.state == ST_UNDO {
                continue;
            }
            s.paint(&g);
        }
        g.reset_clip();
    }


    /// 全量重绘图形层（背景不参与）
    fn repaint_all(&mut self) {
        if self.board.is_none() {
            return;
        }
        if let Some(b) = self.board.as_mut() {
            b.fill(0);
        }
        let g = self.board_graphics();
        for s in self.shapes.iter() {
            if s.state == ST_UNDO {
                continue;
            }
            s.paint(&g);
        }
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
        if let (true, Some(idx)) = (self.select_mode, self.hover) {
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
    /// 把当前画布内容转成一份独立的 Canvas（用于钉图继续编辑）：
    /// bg 按 mask 裁剪，仿真图形按 mask 平移，并重建马赛克块映射。
    /// 这样钉图的继续编辑就能像第一次编辑那样选中/擦除/撤销这些标注。
    pub fn extract_for_pin(&self, mask: &Rect) -> Canvas {
        let bg = Bitmap::new(mask.w.max(1), mask.h.max(1));
        self.bg.blit_to(bg.hdc, 0, 0, mask);
        let mut out = Canvas::new(bg);
        out.op_seq = self.op_seq;
        out.shapes = self
            .shapes
            .iter()
            .filter(|s| s.state != ST_UNDO)
            .map(|s| {
                let mut c = s.clone();
                c.translate(-(mask.x as f32), -(mask.y as f32));
                c
            })
            .collect();
        // 马赛克：blocks 是按原画布坐标采样的，平移后需要在新 bg 上重建
        let idxs: Vec<usize> = out
            .shapes
            .iter()
            .enumerate()
            .filter(|(_, s)| s.kind == Kind::MosaicRect || s.kind == Kind::MosaicLine)
            .map(|(i, _)| i)
            .collect();
        for i in idxs {
            let b = out.build_mosaic();
            out.shapes[i].blocks = Some(Box::new(b));
        }
        out.rebuild_board();
        out
    }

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
    /// 提交文本。font_px/bold/italic 由编辑器提供 —— 用户可能在编辑时用
    /// 滚轮改过字号，若不同步回来，提交后的文字会与输入中看起来不一样
    /// （粗细/大小变化）。
    #[allow(clippy::too_many_arguments)]
    pub fn finish_text(
        &mut self,
        idx: Option<usize>,
        container: Rect,
        text: String,
        font_px: f32,
        bold: bool,
        italic: bool,
    ) {
        if let Some(i) = idx {
            if i < self.shapes.len() {
                let mut shape = self.shapes.remove(i);
                shape.container = container;
                shape.text = text;
                shape.stroke = font_px;
                shape.bold = bold;
                shape.italic = italic;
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
            c.stroke = font_px;
            c.bold = bold;
            c.italic = italic;
            c.state = ST_READY;
            self.commit(c);
        }
    }

    /// 取消正在编辑的文本
    /// 编辑期间实时更新文本图形。
    /// 关键：文本在编辑期间就是画布上的一个**真实图形**，走的是与提交后
    /// 完全相同的绘制与合成路径（画到透明画布层 → 合成到屏幕），
    /// 因此不会出现"输入中"与"提交后"的字形/宽度/粗细差异。
    pub fn update_text_shape(
        &mut self,
        idx: usize,
        container: Rect,
        text: String,
        font_px: f32,
        bold: bool,
        italic: bool,
    ) {
        if idx >= self.shapes.len() {
            return;
        }
        {
            let s = &mut self.shapes[idx];
            s.container = container;
            s.text = text;
            s.stroke = font_px;
            s.bold = bold;
            s.italic = italic;
            s.state = ST_READY;
        }
        self.rebuild_board();
    }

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

    /// 笔画橡皮擦：碰到图形就把"那一次画的整个图形"删掉。
    #[test]
    fn eraser_removes_whole_shape() {
        let mut c = Canvas::new(Bitmap::new(200, 200));
        c.erase_object = true; // 笔画橡皮擦（对象擦除）
        let mut line = make_ready_line(); // (20,20)->(120,20)
        line.state = ST_READY;
        c.shapes.push(line);

        // 用橡皮擦按在线段中部
        let _ = c.on_mouse_press(60.0, 20.0, false, Some(Kind::EraserLine), Style::default());
        c.on_mouse_release();

        assert_eq!(c.shapes.len(), 0, "碰到的图形应被整个删除");
        assert!(c.cur.is_none(), "橡皮擦不应产生图形");
    }

    /// 默认橡皮擦是"普通橡皮擦"（像素擦除）：按下应产生一个擦除图形，
    /// 而不是像笔画橡皮擦那样直接删除已有图形。
    #[test]
    fn default_eraser_is_pixel_eraser() {
        let mut c = Canvas::new(Bitmap::new(200, 200));
        let mut line = make_ready_line();
        line.state = ST_READY;
        c.shapes.push(line);
        // 不设置 erase_object（默认 false = 普通橡皮擦）

        let _ = c.on_mouse_press(60.0, 20.0, false, Some(Kind::EraserLine), Style::default());
        assert_eq!(c.shapes.len(), 1, "普通橡皮擦不应删除已有图形");
        assert!(c.cur.is_some(), "普通橡皮擦应产生一个擦除图形");
        assert_eq!(c.cur.as_ref().unwrap().kind, Kind::EraserLine);
    }

    /// 笔画橡皮擦不应误删"落在包围盒内、但实际没碰到图形"的元素。
    #[test]
    fn eraser_ignores_point_inside_bounding_box_but_far_from_shape() {
        let mut c = Canvas::new(Bitmap::new(200, 200));
        c.erase_object = true;
        // 斜线 (20,20)->(120,120)：包围盒是 100x100 的大矩形
        let mut line = Shape::new(Kind::Line, Style::default());
        line.mouse_press(20.0, 20.0, false);
        line.mouse_drag(120.0, 120.0, false);
        let _ = line.mouse_release();
        line.state = ST_READY;
        c.shapes.push(line);

        // 该点在包围盒内，但离线段约 56px
        let _ = c.on_mouse_press(110.0, 30.0, false, Some(Kind::EraserLine), Style::default());
        c.on_mouse_release();

        assert_eq!(c.shapes.len(), 1, "没碰到线段，不应被擦除");
    }

    /// 两种橡皮擦混用时，撤销必须是两个独立步骤。
    #[test]
    fn mixed_erasers_undo_independently() {
        crate::win32::gfx::startup();
        let mut c = Canvas::new(Bitmap::new(300, 300));
        // A：上面的线（会被笔画橡皮擦整块删掉）
        let mut a = make_ready_line(); // (20,20)-(120,20)
        a.state = ST_READY;
        let _ = c.commit(a);
        // B：下面的线（会被普通橡皮擦擦掉一部分）
        let mut b = Shape::new(Kind::Line, Style::default());
        b.mouse_press(20.0, 150.0, false);
        b.mouse_drag(120.0, 150.0, false);
        let _ = b.mouse_release();
        b.state = ST_READY;
        let _ = c.commit(b);

        // 步骤1：笔画橡皮擦删掉 A
        c.erase_object = true;
        let _ = c.on_mouse_press(60.0, 20.0, false, Some(Kind::EraserLine), Style::default());
        c.on_mouse_release();
        assert_eq!(c.shapes.len(), 1, "A 应被整块删除");

        // 步骤2：普通橡皮擦擦掉 B 的一部分（产生擦痕图形）
        c.erase_object = false;
        let _ = c.on_mouse_press(60.0, 150.0, false, Some(Kind::EraserLine), Style::default());
        c.on_mouse_drag(80.0, 150.0, false);
        c.on_mouse_release();
        assert_eq!(c.shapes.len(), 2, "应多出一个擦痕图形");

        // 撤销一次：只应撤销"步骤2"（擦痕），A 依然是被擦除的状态
        c.undo();
        let visible: Vec<&Shape> = c.shapes.iter().filter(|s| s.state != ST_UNDO).collect();
        assert_eq!(visible.len(), 1, "应只剩 B，擦痕被撤销");
        assert!(!visible[0].is_eraser(), "留下的应是 B 而不是擦痕");
        assert_eq!(c.erase_undo.len(), 1, "笔画擦除的记录必须仍然保留");

        // 再撤销一次：这时才恢复 A
        c.undo();
        assert_eq!(c.erase_undo.len(), 0, "笔画擦除记录应被消费");
        let visible2 = c.shapes.iter().filter(|s| s.state != ST_UNDO).count();
        assert_eq!(visible2, 2, "A 恢复后应有两个可见图形");
    }

    /// 相反顺序：先普通橡皮擦、后笔画橡皮擦，撤销同样要分两步。
    #[test]
    fn mixed_erasers_undo_independently_reverse_order() {
        crate::win32::gfx::startup();
        let mut c = Canvas::new(Bitmap::new(300, 300));
        let mut a = make_ready_line();
        a.state = ST_READY;
        let _ = c.commit(a);
        let mut b = Shape::new(Kind::Line, Style::default());
        b.mouse_press(20.0, 150.0, false);
        b.mouse_drag(120.0, 150.0, false);
        let _ = b.mouse_release();
        b.state = ST_READY;
        let _ = c.commit(b);

        // 步骤1：普通橡皮擦擦 B
        c.erase_object = false;
        let _ = c.on_mouse_press(60.0, 150.0, false, Some(Kind::EraserLine), Style::default());
        c.on_mouse_drag(80.0, 150.0, false);
        c.on_mouse_release();
        // 步骤2：笔画橡皮擦删 A
        c.erase_object = true;
        let _ = c.on_mouse_press(60.0, 20.0, false, Some(Kind::EraserLine), Style::default());
        c.on_mouse_release();
        assert_eq!(c.shapes.len(), 2, "B + 擦痕");

        // 撤销：应先恢复 A（笔画擦除更晚），擦痕保持
        c.undo();
        assert_eq!(c.erase_undo.len(), 0, "笔画擦除记录应被消费");
        let visible = c.shapes.iter().filter(|s| s.state != ST_UNDO).count();
        assert_eq!(visible, 3, "A 已恢复，B 与擦痕仍在");
        // 再撤销：撤销擦痕
        c.undo();
        let visible2 = c.shapes.iter().filter(|s| s.state != ST_UNDO).count();
        assert_eq!(visible2, 2, "擦痕被撤销，剩 A 与 B");
    }

    /// 笔画橡皮擦不能删除"普通橡皮擦的痕迹"，否则两种橡皮擦混用时，
    /// 撤销会把两次擦除绑在一起（一次撤回掉两个效果）。
    #[test]
    fn object_eraser_ignores_pixel_eraser_stroke() {
        let mut c = Canvas::new(Bitmap::new(200, 200));
        c.erase_object = true;
        // 一条线
        let mut line = make_ready_line();
        line.state = ST_READY;
        c.shapes.push(line);
        // 一条普通橡皮擦痕迹（就在同一位置）
        let mut stroke = Shape::new(Kind::EraserLine, Style::default());
        stroke.mouse_press(40.0, 20.0, false);
        stroke.mouse_drag(80.0, 20.0, false);
        let _ = stroke.mouse_release();
        stroke.state = ST_READY;
        c.shapes.push(stroke);

        // 笔画橡皮擦擦在两者重叠处
        let _ = c.on_mouse_press(60.0, 20.0, false, Some(Kind::EraserLine), Style::default());
        c.on_mouse_release();

        assert_eq!(c.shapes.len(), 1, "只应删掉真正的图形，擦痕要留着");
        assert!(c.shapes[0].is_eraser(), "留下的应当是擦痕");
    }

    /// 笔画橡皮擦不应误删未碰到的图形。
    #[test]
    fn eraser_leaves_untouched_shapes() {
        let mut c = Canvas::new(Bitmap::new(200, 200));
        c.erase_object = true;
        let mut a = make_ready_line();
        a.state = ST_READY;
        c.shapes.push(a);
        let mut b = Shape::new(Kind::Line, Style::default());
        b.mouse_press(20.0, 150.0, false);
        b.mouse_drag(120.0, 150.0, false);
        let _ = b.mouse_release();
        b.state = ST_READY;
        c.shapes.push(b);

        // 只擦上面那条
        let _ = c.on_mouse_press(60.0, 20.0, false, Some(Kind::EraserLine), Style::default());
        c.on_mouse_release();

        assert_eq!(c.shapes.len(), 1, "只应删掉被碰到的那个");
        assert!(c.shapes[0].bounds().y > 100, "留下的是下面那条");
    }

    /// 普通橡皮擦必须"划到哪里，哪里就消失" —— 拖动过程中就擦掉画布像素，
    /// 而不是等松手。
    #[test]
    fn pixel_eraser_erases_during_drag() {
        crate::win32::gfx::startup();
        let mut c = Canvas::new(Bitmap::new(200, 200));
        let mut line = make_ready_line(); // (20,20)->(120,20)
        line.state = ST_READY;
        let _ = c.commit(line); // 画到画布层

        c.erase_object = false; // 普通橡皮擦
        let _ = c.on_mouse_press(60.0, 20.0, false, Some(Kind::EraserLine), Style::default());
        // 只拖动、不松手
        c.on_mouse_drag(100.0, 20.0, false);

        let board = c.board.as_ref().expect("画布层应已分配");
        let px = board.pixels()[20 * 200 + 90];
        assert_eq!(px & 0xFF00_0000, 0, "拖动经过处应已被擦成透明（无需松手）");
    }

    /// 笔画橡皮擦拖动删除图形时，必须报告脏区（否则界面不会刷新，看着像没擦）。
    #[test]
    fn erase_reports_dirty_region() {
        crate::win32::gfx::startup();
        let mut c = Canvas::new(Bitmap::new(200, 200));
        c.erase_object = true;
        let mut line = make_ready_line();
        line.state = ST_READY;
        let _ = c.commit(line);

        let _ = c.on_mouse_press(60.0, 20.0, false, Some(Kind::EraserLine), Style::default());
        c.on_mouse_drag(70.0, 20.0, false); // 只拖动，不松手

        assert!(!c.erase_dirty.is_empty(), "擦除后必须报告脏区供界面重绘");
        assert_eq!(c.shapes.len(), 0, "拖动中图形就应被移除");
    }

    /// 擦除后撤销按钮必须仍然可用（此时图形已被移出 shapes）。
    #[test]
    fn undo_stays_enabled_after_erase() {
        crate::win32::gfx::startup();
        let mut c = Canvas::new(Bitmap::new(200, 200));
        c.erase_object = true;
        let mut line = make_ready_line();
        line.state = ST_READY;
        let _ = c.commit(line);

        let _ = c.on_mouse_press(60.0, 20.0, false, Some(Kind::EraserLine), Style::default());
        c.on_mouse_release();

        assert_eq!(c.shapes.len(), 0);
        assert!(c.has_undoable(), "擦除后撤销必须仍可用");
    }

    /// 笔画橡皮擦的擦除必须可以撤销（恢复被删的图形）。
    #[test]
    fn erase_can_be_undone() {
        crate::win32::gfx::startup(); // undo 会重绘画布，需要 GDI+
        let mut c = Canvas::new(Bitmap::new(200, 200));
        c.erase_object = true;
        let mut line = make_ready_line();
        line.state = ST_READY;
        line.born = 0;
        c.shapes.push(line);
        c.op_seq = 1;

        let _ = c.on_mouse_press(60.0, 20.0, false, Some(Kind::EraserLine), Style::default());
        c.on_mouse_release();
        assert_eq!(c.shapes.len(), 0, "擦除后图形应被删除");

        c.undo();
        assert_eq!(c.shapes.len(), 1, "撤销应恢复被擦除的图形");
    }

    /// 擦除之后又画了新图形：撤销应先撤销新图形，而不是恢复擦除。
    #[test]
    fn undo_prefers_latest_operation() {
        crate::win32::gfx::startup();
        let mut c = Canvas::new(Bitmap::new(200, 200));
        c.erase_object = true;
        let mut line = make_ready_line();
        line.state = ST_READY;
        line.born = 0;
        c.shapes.push(line);
        c.op_seq = 1;

        // 擦除
        let _ = c.on_mouse_press(60.0, 20.0, false, Some(Kind::EraserLine), Style::default());
        c.on_mouse_release();
        // 再画一条（序号更晚）
        let mut b = Shape::new(Kind::Line, Style::default());
        b.mouse_press(20.0, 150.0, false);
        b.mouse_drag(120.0, 150.0, false);
        let _ = b.mouse_release();
        b.state = ST_READY;
        b.born = 2; // 比擦除操作（seq=1）更晚
        c.shapes.push(b);
        c.op_seq = 5;

        c.undo(); // 最近的操作是"画第二条线"，应先撤销它，而不是恢复擦除
        let visible = c.shapes.iter().filter(|s| s.state != ST_UNDO).count();
        assert_eq!(visible, 0, "应撤销新画的那条；被擦除的仍保持擦除状态");
        assert_eq!(c.erase_undo.len(), 1, "擦除记录应仍然保留，等待下一次撤销");
    }

    fn ready_text() -> Shape {
        let mut t = Shape::new(Kind::Text, Style::default());
        t.container = Rect::new(50, 50, 120, 30);
        t.text = "hello".to_string();
        t.state = ST_READY;
        t.hover = 8;
        t
    }

    /// 选择模式下点文本应当是"移动"，而不是打开文本编辑器。
    #[test]
    fn select_mode_moves_text_instead_of_editing() {
        let mut c = Canvas::new(Bitmap::new(300, 300));
        c.shapes.push(ready_text());

        let act = c.on_mouse_press(60.0, 60.0, false, None, Style::default());
        assert!(
            matches!(act, CanvasAction::None),
            "选择模式不应打开文本编辑器"
        );
        assert!(c.cur.is_some(), "应取出文本以便拖动");
        assert_eq!(c.cur.as_ref().unwrap().kind, Kind::Text);
    }

    /// 选中"文本"工具时，点已有文本仍然是编辑。
    #[test]
    fn text_tool_edits_existing_text() {
        let mut c = Canvas::new(Bitmap::new(300, 300));
        c.shapes.push(ready_text());

        let act = c.on_mouse_press(60.0, 60.0, false, Some(Kind::Text), Style::default());
        match act {
            CanvasAction::OpenText { shape, text, .. } => {
                assert!(shape.is_some(), "应针对已有文本打开编辑器");
                assert_eq!(text, "hello");
            }
            CanvasAction::None => panic!("文本工具下点已有文本应打开编辑器"),
        }
    }

    /// 选择模式下鼠标压在文本上应显示"移动"光标（而不是文本 I 形光标）。
    #[test]
    fn text_hover_uses_move_cursor_in_select_mode() {
        let mut c = Canvas::new(Bitmap::new(300, 300));
        c.shapes.push(ready_text());

        let cur = c.on_mouse_move(60.0, 60.0, true);
        assert_eq!(
            cur,
            Some(crate::win32::window::Cursor::SizeAll),
            "选择模式文本应显示移动光标"
        );
        // 非选择模式（文本工具）仍是 I 形
        let cur2 = c.on_mouse_move(60.0, 60.0, false);
        assert!(cur2.is_none(), "非选择模式不做悬停");
    }

    /// 回归：选择模式拖动文本后，文本不能消失（曾因 state 停在 ST_MOVING、
    /// paint_text 直接 return 而被"删掉"）。
    #[test]
    fn dragging_text_keeps_it() {
        crate::win32::gfx::startup();
        let mut c = Canvas::new(Bitmap::new(300, 300));
        c.shapes.push(ready_text());

        let _ = c.on_mouse_press(60.0, 60.0, false, None, Style::default());
        assert!(c.cur.is_some(), "应取出文本");
        c.on_mouse_drag(90.0, 80.0, false);
        c.on_mouse_release();

        assert_eq!(c.shapes.len(), 1, "拖动后文本必须仍在");
        assert_eq!(c.shapes[0].state, ST_READY, "提交后状态应为 READY");
        assert!(c.shapes[0].container.x > 50, "位置应当被移动过");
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
