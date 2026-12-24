//! 图形元素系统（对应 Shape/ 目录）
//!
//! 用单个 `Shape` 结构 + `Kind` 判别代替 C++ 的继承体系：
//! 无虚表跳转、无堆分配碎片，撤销/重绘只是一次遍历。

use crate::geom::{Rect, RectF};
use crate::win32::gfx::{self, BlockMap, Font, Graphics, Path, Pen};
use crate::win32::window::scale;

// ---------------------------------------------------------------- 状态常量

pub const ST_TEMP: i32 = 0;
pub const ST_READY: i32 = 1;
pub const ST_UNDO: i32 = 2;
pub const ST_SIZING0: i32 = 3;
pub const ST_SIZING1: i32 = 4;
pub const ST_SIZING2: i32 = 5;
pub const ST_SIZING3: i32 = 6;
pub const ST_SIZING4: i32 = 7;
pub const ST_SIZING5: i32 = 8;
pub const ST_SIZING6: i32 = 9;
pub const ST_SIZING7: i32 = 10;
pub const ST_MOVING: i32 = 11;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Rect,
    Ellipse,
    Arrow,
    Number,
    Line,
    Text,
    MosaicRect,
    MosaicLine,
    EraserLine,
}

impl Kind {
    pub fn is_rect_family(self) -> bool {
        matches!(
            self,
            Kind::Rect | Kind::Ellipse | Kind::MosaicRect
        )
    }
    pub fn is_line_family(self) -> bool {
        matches!(
            self,
            Kind::Line | Kind::MosaicLine | Kind::EraserLine
        )
    }
}

/// 工具条当前的样式设置（原版从 toolSub 读取）
#[derive(Clone, Copy, Debug)]
pub struct Style {
    pub fill: bool,
    pub color: u32,
    pub stroke: f32,
    pub bold: bool,
    pub italic: bool,
    pub transparent: bool,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            fill: false,
            color: 0xFFFF_0000,
            stroke: 2.0,
            bold: false,
            italic: false,
            transparent: false,
        }
    }
}

/// 鼠标事件对画布产生的额外动作
#[derive(Default, Clone, Copy)]
pub struct ActionResult {
    /// 命中（消费该事件）
    pub hit: bool,
    /// 需要先把本元素从画板上擦掉（开始编辑已完成的元素）
    pub remove_from_board: bool,
    /// 请求设置窗口光标
    pub cursor: Option<crate::win32::window::Cursor>,
}

// ---------------------------------------------------------------- 数字标号自增

static mut NUMBER_VAL: i32 = 0;
static mut NUMBER_DEFAULT_R: f32 = 18.0;

pub fn number_reset_by(v: i32) {
    unsafe {
        NUMBER_VAL += v;
    }
}

// ---------------------------------------------------------------- Shape

#[derive(Clone)]
pub struct Shape {
    pub kind: Kind,
    pub state: i32,
    /// 绘制序号（由 Canvas 分配）：用于判断"擦除"与"画图"谁更晚，
    /// 从而让撤销能正确回退到上一步操作。
    pub born: u64,
    pub hover: i32,
    pub draggers: Vec<Rect>,
    pub dragger_size: i32,

    // 样式
    pub fill: bool,
    pub color: u32,
    pub stroke: f32,
    pub bold: bool,
    pub italic: bool,

    // 矩形族
    pub rect: RectF,
    top_left: (f32, f32),
    right_bottom: (f32, f32),
    press: (f32, f32),

    // 箭头
    pub arrow: Vec<(f32, f32)>,
    start_pos: (f32, f32),
    end_pos: (f32, f32),

    // 标号
    pub center: (f32, f32),
    pub radius: f32,
    pub angle: f32,
    pub value: i32,
    size_pos: (f32, f32),
    arrow_pos: (f32, f32),

    // 线条族
    pub pts: Vec<(f32, f32)>,
    pub start_pts: Vec<(f32, f32)>,
    pub straight: bool,

    // 文本
    pub text: String,
    pub container: Rect,

    // 马赛克
    pub blocks: Option<Box<BlockMap>>,
}

impl Shape {
    pub fn new(kind: Kind, style: Style) -> Shape {
        let s = scale();
        let dragger = (8.0 * s).round() as i32;
        let mut sh = Shape {
            kind,
            state: ST_TEMP,
            born: 0,
            hover: -1,
            draggers: Vec::new(),
            dragger_size: dragger,
            fill: style.fill,
            color: style.color,
            stroke: style.stroke,
            bold: style.bold,
            italic: style.italic,
            rect: RectF::ZERO,
            top_left: (0.0, 0.0),
            right_bottom: (0.0, 0.0),
            press: (0.0, 0.0),
            arrow: Vec::new(),
            start_pos: (0.0, 0.0),
            end_pos: (0.0, 0.0),
            center: (0.0, 0.0),
            radius: 18.0 * s,
            angle: 270.0,
            value: 0,
            size_pos: (0.0, 0.0),
            arrow_pos: (0.0, 0.0),
            pts: Vec::new(),
            start_pts: Vec::new(),
            straight: false,
            text: String::new(),
            container: Rect::ZERO,
            blocks: None,
        };
        match kind {
            Kind::Number => unsafe {
                NUMBER_VAL += 1;
                sh.value = NUMBER_VAL;
                sh.radius = NUMBER_DEFAULT_R * s;
            },
            Kind::Arrow => {}
            Kind::Line | Kind::MosaicLine | Kind::EraserLine => sh.prepare_draggers(2),
            Kind::Text => {}
            _ => sh.prepare_draggers(8),
        }
        sh
    }

    fn prepare_draggers(&mut self, size: usize) {
        if self.draggers.len() != size {
            self.draggers = vec![Rect::ZERO; size];
        }
    }

    pub fn is_empty_rect(&self) -> bool {
        self.rect.is_empty()
    }

    // ------------------------------------------------------------ 绘制

    pub fn paint(&self, g: &Graphics) {
        match self.kind {
            Kind::Rect | Kind::MosaicRect => self.paint_rect_family(g),
            Kind::Ellipse => self.paint_ellipse(g),
            Kind::Arrow => self.paint_arrow(g),
            Kind::Number => self.paint_number(g),
            Kind::Line | Kind::EraserLine => self.paint_line(g),
            Kind::MosaicLine => self.paint_mosaic_line(g),
            Kind::Text => self.paint_text(g),
        }
    }

    fn paint_rect_family(&self, g: &Graphics) {
        match self.kind {
            Kind::Rect => {
                if self.fill {
                    g.fill_rectf(self.color, &self.rect);
                } else {
                    let pen = Pen::new(self.color, self.stroke);
                    g.draw_rect(&pen, &self.rect);
                }
            }
            Kind::MosaicRect => {
                if self.rect.is_empty() {
                    return;
                }
                if let Some(b) = &self.blocks {
                    g.fill_blocks(b, &self.rect.to_aligned_rect());
                }
            }
            _ => {}
        }
    }

    fn paint_ellipse(&self, g: &Graphics) {
        if self.fill {
            g.fill_ellipse(self.color, &self.rect);
        } else {
            let pen = Pen::new(self.color, self.stroke);
            g.draw_ellipse(&pen, &self.rect);
        }
    }

    fn paint_arrow(&self, g: &Graphics) {
        if self.arrow.len() < 3 {
            return;
        }
        let p = Path::new();
        p.add_polygon(&self.arrow);
        if self.fill {
            g.fill_path(self.color, &p);
        } else {
            let pen = Pen::new(self.color, 1.0 * scale());
            g.draw_path(&pen, &p);
        }
    }

    fn number_path(&self) -> Path {
        // 解析几何直接算角度，避开 GDI+ 矩阵乘法顺序的歧义：
        //   * 圆环缺口 + 指针的朝向 = Qt 角度 `angle`（0=3点，逆时针）
        //   * GDI+ 角度 β 顺时针为正，因此 β = -angle
        let r = self.radius;
        let (cx, cy) = self.center;
        let a = self.angle;
        let beta_start = -(a + 12.0);
        let beta_end = beta_start - 338.0;
        let p = Path::new();
        let arc_rect = RectF::new(cx - r, cy - r, 2.0 * r, 2.0 * r);
        p.arc(&arc_rect, beta_start, -338.0);

        let tip_r = r + r / 3.0;
        let b = (-a).to_radians();
        let tip = (cx + tip_r * b.cos(), cy + tip_r * b.sin());
        let e = beta_end.to_radians();
        let arc_end = (cx + r * e.cos(), cy + r * e.sin());
        let s = beta_start.to_radians();
        let arc_start = (cx + r * s.cos(), cy + r * s.sin());

        p.add_line(arc_end.0, arc_end.1, tip.0, tip.1);
        p.add_line(tip.0, tip.1, arc_start.0, arc_start.1);
        p
    }

    fn paint_number(&self, g: &Graphics) {
        let p = self.number_path();
        if self.fill {
            g.fill_path(self.color, &p);
        } else {
            let pen = Pen::new(self.color, 1.0 * scale());
            g.draw_path(&pen, &p);
        }
        let r = self.radius;
        let font = gfx::text_font(r, false, false);
        let tc = if self.fill { 0xFFFF_FFFF } else { self.color };
        let rect = RectF::new(
            self.center.0 - r,
            self.center.1 - r,
            2.0 * r,
            2.0 * r,
        );
        g.draw_text(
            &self.value.to_string(),
            &font,
            tc,
            &rect,
            1,
            1,
            true,
        );
    }

    fn line_path(&self) -> Path {
        let p = Path::new();
        p.add_polyline(&self.pts);
        if self.state == ST_SIZING0 && !self.start_pts.is_empty() {
            let mut all = self.start_pts.clone();
            all.extend_from_slice(&self.pts);
            let p2 = Path::new();
            p2.add_polyline(&all);
            return p2;
        }
        p
    }

    fn paint_line(&self, g: &Graphics) {
        if self.pts.is_empty() {
            return;
        }
        let p = self.line_path();
        if self.kind == Kind::EraserLine {
            if self.state == ST_READY {
                let wide = p.widened(self.stroke);
                g.set_source_copy(true);
                g.fill_path(0x0000_0000, &wide);
                g.set_source_copy(false);
            }
            // 拖动中（非 READY）不画任何东西：擦除已经在拖动时**即时**写入
            // 画布层了（见 Canvas::on_mouse_drag）。若这里再画半透明预览色，
            // 会在屏幕上留下一层绿色，看起来像没擦干净。
            return;
        }
        let pen = Pen::new(self.color, self.stroke).round();
        g.draw_path(&pen, &p);
    }

    fn paint_mosaic_line(&self, g: &Graphics) {
        if self.pts.is_empty() {
            return;
        }
        let Some(blocks) = &self.blocks else {
            return;
        };
        let p = self.line_path();
        let wide = p.widened(self.stroke);
        let b = wide.bounds();
        let area = Rect::new(
            b.x.floor() as i32,
            b.y.floor() as i32,
            b.w.ceil() as i32 + 1,
            b.h.ceil() as i32 + 1,
        );
        // 与调用方原有的裁剪区（遮罩层：只在选区内绘制）取交集，画完恢复原裁剪区。
        // 旧写法 set_clip_path(Replace) + reset_clip 会把选区的裁剪清掉，
        // 导致马赛克笔画从选区内往外拖时整条画到选区外面。
        g.fill_blocks_clipped(&wide, blocks, &area);
    }

    fn paint_text(&self, g: &Graphics) {
        // READY = 已提交；ST_MOVING = 正在被拖动（需要实时预览新位置）。
        // 其他状态（如 ST_TEMP 刚创建）不绘制。
        if self.state != ST_READY && self.state != ST_MOVING {
            return;
        }
        let font = gfx::text_font(self.stroke, self.bold, self.italic);
        // 偏移必须与"输入中"的自绘完全一致（遮罩层用的是 3*scale 的边距），
        // 否则提交前后文字会整体跳几个像素。
        let pad = (3.0 * scale()).round() as i32;
        // 绘制宽度必须留足余量：container.w 是按 GDI 测量出来的，而这里是
        // 用 GDI+ 渲染，后者通常更宽（尤其斜体/抗锯齿）。若严格按 container 宽
        // 裁剪（nowrap），末尾几个字符就会被切掉，看起来像"输入的字丢了"。
        // 左对齐 + 向右放宽不影响排版，只是避免裁剪。
        // 这四个参数必须与"输入中/拖动中"的自绘（overlay::paint）**逐项一致**：
        //   偏移 x+pad / y+pad-1、宽 w-pad*2（+余量防裁剪）、高 h-pad*2、
        //   水平左对齐(0)、垂直顶部对齐(0)、允许换行(false)。
        // 之前这里是"垂直居中 + 不换行 + 高 h+1"，与自绘不同，
        // 导致提交瞬间文字在垂直方向跳一下、多行时行距也不同。
        let r = RectF::new(
            (self.container.x + pad) as f32,
            (self.container.y + pad - 1) as f32,
            ((self.container.w - pad * 2).max(1) + 200) as f32,
            ((self.container.h - pad * 2).max(1)) as f32,
        );
        g.draw_text(&self.text, &font, self.color, &r, 0, 0, false);
    }

    pub fn paint_dragger(&self, g: &Graphics) {
        match self.kind {
            Kind::Text => {
                if self.state != ST_READY {
                    return;
                }
                let pen = Pen::new(self.color, 1.0 * scale()).dashed(&[3.0, 3.0]);
                let r = RectF::new(
                    (self.container.x + 1) as f32,
                    (self.container.y + 1) as f32,
                    (self.container.w - 3).max(1) as f32,
                    (self.container.h - 3).max(1) as f32,
                );
                g.draw_rect(&pen, &r);
            }
            Kind::MosaicRect => {
                if self.state != ST_READY {
                    return;
                }
                self.paint_boxes(g);
                let pen = Pen::new(0xFF00_0000, 1.0 * scale()).dashed(&[3.0, 3.0]);
                g.draw_rect(&pen, &self.rect);
            }
            _ => {
                if self.state != ST_READY {
                    return;
                }
                self.paint_boxes(g);
            }
        }
    }

    fn paint_boxes(&self, g: &Graphics) {
        let pen = Pen::new(0xFF00_0000, 1.0 * scale());
        for d in &self.draggers {
            g.draw_rect_i(&pen, d);
        }
    }

    // ------------------------------------------------------------ 鼠标

    pub fn mouse_move(&mut self, x: f32, y: f32, gcursor: bool) -> ActionResult {
        let mut out = ActionResult::default();
        match self.kind {
            Kind::Rect | Kind::Ellipse | Kind::MosaicRect => {
                if self.state != ST_READY {
                    return out;
                }
                self.hover = -1;
                for i in 0..self.draggers.len() {
                    if self.draggers[i].contains_pt(x, y) {
                        self.hover = i as i32;
                        break;
                    }
                }
                if self.hover == -1 {
                    // mouse_on_shape 会在"落在图形边框/内部"时把 hover 设为 8
                    //（整体移动）。但光标必须在这里再取一次 —— 否则 hover 有了、
                    // 光标却没设置，界面上就看不到"移动"光标。
                    self.mouse_on_shape(x, y);
                }
                if self.hover > -1 {
                    if gcursor {
                        out.cursor = Some(drag_cursor(self.hover));
                    }
                    out.hit = true;
                }
            }
            Kind::Arrow => {
                if self.state != ST_READY {
                    return out;
                }
                self.hover = -1;
                if self.draggers.len() >= 2 {
                    if self.draggers[0].contains_pt(x, y) {
                        self.hover = 0;
                    } else if self.draggers[1].contains_pt(x, y) {
                        self.hover = 1;
                    } else if point_in_polygon(x, y, &self.arrow) {
                        self.hover = 8;
                    }
                }
                if self.hover > -1 {
                    out.hit = true;
                    out.cursor = Some(crate::win32::window::Cursor::SizeAll);
                }
            }
            Kind::Number => {
                if self.state != ST_READY {
                    return out;
                }
                self.hover = -1;
                if self.draggers.len() >= 3 {
                    if self.draggers[0].contains_pt(x, y) {
                        self.hover = 8;
                    } else if self.draggers[1].contains_pt(x, y) {
                        self.hover = 0;
                    } else if self.draggers[2].contains_pt(x, y) {
                        self.hover = 1;
                    }
                }
                if self.hover > -1 {
                    out.hit = true;
                    out.cursor = Some(crate::win32::window::Cursor::SizeAll);
                }
            }
            Kind::Line | Kind::MosaicLine | Kind::EraserLine => {
                if self.state != ST_READY {
                    return out;
                }
                self.hover = -1;
                if self.draggers.len() >= 2 {
                    if self.draggers[0].contains_pt(x, y) {
                        self.hover = 0;
                    } else if self.draggers[1].contains_pt(x, y) {
                        self.hover = 1;
                    } else if dist_to_polyline(x, y, &self.pts) <= self.stroke / 2.0 {
                        self.hover = 8;
                    }
                }
                if self.hover > -1 {
                    out.hit = true;
                    out.cursor = Some(crate::win32::window::Cursor::SizeAll);
                }
            }
            Kind::Text => {
                if self.state != ST_READY {
                    return out;
                }
                if self.container.contains(crate::geom::Point::new(x as i32, y as i32)) {
                    self.hover = 8;
                    out.hit = true;
                    out.cursor = Some(crate::win32::window::Cursor::IBeam);
                } else {
                    self.hover = -1;
                }
            }
        }
        out
    }

    fn mouse_on_shape(&mut self, x: f32, y: f32) {
        let half = self.stroke / 2.0;
        match self.kind {
            Kind::Ellipse => {
                let outer = self.rect.adjusted(-half, -half, half, half);
                let (cx, cy) = outer.center();
                let span_x = x - cx;
                let span_y = y - cy;
                let nx = span_x / (outer.w / 2.0).max(0.0001);
                let ny = span_y / (outer.h / 2.0).max(0.0001);
                if nx * nx + ny * ny <= 1.0 {
                    // 边框与内部都允许整体移动（用户要求：移到椭圆上方
                    // 也要显示移动光标，而不是只有边框才响应）
                    self.hover = 8;
                }
            }
            _ => {
                let outer = self.rect.adjusted(-half, -half, half, half);
                // 边框与内部都允许整体移动（同上：移到矩形上方要显示移动光标）
                if outer.contains(x, y) {
                    self.hover = 8;
                }
            }
        }
    }

    pub fn mouse_press(&mut self, x: f32, y: f32, shift: bool) -> ActionResult {
        let mut out = ActionResult::default();
        match self.kind {
            Kind::Rect | Kind::Ellipse | Kind::MosaicRect => {
                if self.state == ST_TEMP {
                    self.state = ST_SIZING0 + 4;
                    self.press = (x, y);
                    self.top_left = (x, y);
                    self.right_bottom = (x, y);
                    out.hit = true;
                    return out;
                }
                if self.hover >= 0 {
                    if self.state == ST_READY {
                        out.remove_from_board = true;
                    }
                    self.state = ST_SIZING0 + self.hover;
                    self.press = (x, y);
                    self.top_left = (self.rect.x, self.rect.y);
                    self.right_bottom = (self.rect.right(), self.rect.bottom());
                    out.hit = true;
                }
            }
            Kind::Arrow => {
                if self.state == ST_TEMP {
                    self.start_pos = (x, y);
                    self.state = ST_SIZING0 + 1;
                    out.hit = true;
                    return out;
                }
                if self.hover >= 0 {
                    if self.state == ST_READY {
                        out.remove_from_board = true;
                    }
                    self.press = (x, y);
                    self.state = ST_SIZING0 + self.hover;
                    out.hit = true;
                }
            }
            Kind::Number => {
                if self.state == ST_TEMP {
                    self.center = (x, y);
                    self.press = (x, y);
                    self.state = ST_MOVING;
                    self.reset_number_shape();
                    out.hit = true;
                    return out;
                }
                if self.hover >= 0 {
                    if self.state == ST_READY {
                        out.remove_from_board = true;
                    }
                    self.press = (x, y);
                    self.state = ST_SIZING0 + self.hover;
                    out.hit = true;
                }
            }
            Kind::Line | Kind::MosaicLine | Kind::EraserLine => {
                if self.state == ST_TEMP {
                    self.press = (x, y);
                    self.straight = shift;
                    self.state = ST_SIZING0 + 1;
                    self.pts.clear();
                    self.pts.push((x, y));
                    out.hit = true;
                    return out;
                }
                if self.hover >= 0 {
                    if self.state == ST_READY {
                        out.remove_from_board = true;
                    }
                    self.press = (x, y);
                    self.state = ST_SIZING0 + self.hover;
                    if self.hover == 0 {
                        self.start_pts.clear();
                        self.start_pts.push((x, y));
                    }
                    out.hit = true;
                }
            }
            Kind::Text => {
                // 文本的"编辑"由画布在文本工具下处理；这里只负责**整体移动**：
                // 在选择模式下按住文本即可拖动它。
                if self.hover >= 0 {
                    if self.state == ST_READY {
                        out.remove_from_board = true;
                    }
                    self.state = ST_MOVING;
                    self.press = (x, y);
                    out.hit = true;
                }
            }
        }
        out
    }

    pub fn mouse_drag(&mut self, x: f32, y: f32, shift: bool) {
        match self.kind {
            Kind::Rect | Kind::Ellipse | Kind::MosaicRect => {
                if self.state == ST_READY {
                    return;
                }
                match self.state {
                    ST_SIZING0 => self.rect.set_coords(x, y, self.right_bottom.0, self.right_bottom.1),
                    ST_SIZING1 => {
                        self.rect.set_coords(self.top_left.0, y, self.right_bottom.0, self.right_bottom.1)
                    }
                    ST_SIZING2 => {
                        self.rect.set_coords(self.top_left.0, y, x, self.right_bottom.1)
                    }
                    ST_SIZING3 => self.rect.set_coords(self.top_left.0, self.top_left.1, x, self.right_bottom.1),
                    ST_SIZING4 => self.rect.set_coords(self.top_left.0, self.top_left.1, x, y),
                    ST_SIZING5 => {
                        self.rect.set_coords(self.top_left.0, self.top_left.1, self.right_bottom.0, y)
                    }
                    ST_SIZING6 => self.rect.set_coords(x, self.top_left.1, self.right_bottom.0, y),
                    ST_SIZING7 => {
                        self.rect.set_coords(x, self.top_left.1, self.right_bottom.0, self.right_bottom.1)
                    }
                    ST_MOVING => {
                        let (dx, dy) = (x - self.press.0, y - self.press.1);
                        self.rect = self.rect.translated(dx, dy);
                        self.press = (x, y);
                    }
                    _ => {}
                }
                // 按住 Shift：正方形 / 正圆。
                // 旧写法只把 w / h 拉平（保持左上角不动），往左/上拖时"起始落点"
                // 那个顶点会跟着跑。正确做法：
                //   * 角手柄（含新建时的 ST_SIZING4）：锚住对角顶点（新建即按下的那点）
                //     固定不动，边长 = max(|dx|,|dy|)，朝鼠标所在象限展开；
                //   * 边中点手柄（1/3/5/7）：锚住对面那条边 + 另一轴的中线，对称放大。
                if shift {
                    let (tl, rb) = (self.top_left, self.right_bottom);
                    match self.state {
                        ST_SIZING0 | ST_SIZING2 | ST_SIZING4 | ST_SIZING6 => {
                            let (ax, ay) = match self.state {
                                ST_SIZING0 => (rb.0, rb.1),
                                ST_SIZING2 => (tl.0, rb.1),
                                ST_SIZING4 => (tl.0, tl.1),
                                _ => (rb.0, tl.1),
                            };
                            let dx = x - ax;
                            let dy = y - ay;
                            let side = dx.abs().max(dy.abs());
                            let sx = if dx < 0.0 { -1.0 } else { 1.0 };
                            let sy = if dy < 0.0 { -1.0 } else { 1.0 };
                            self.rect
                                .set_coords(ax, ay, ax + sx * side, ay + sy * side);
                        }
                        ST_SIZING1 => {
                            // 上边中点：底边固定、横向以原中线居中
                            let cx = (tl.0 + rb.0) * 0.5;
                            let side = (y - rb.1).abs();
                            let half = side * 0.5;
                            if y <= rb.1 {
                                self.rect.set_coords(cx - half, rb.1 - side, cx + half, rb.1);
                            } else {
                                self.rect.set_coords(cx - half, rb.1, cx + half, rb.1 + side);
                            }
                        }
                        ST_SIZING5 => {
                            // 下边中点：顶边固定、横向以原中线居中
                            let cx = (tl.0 + rb.0) * 0.5;
                            let side = (y - tl.1).abs();
                            let half = side * 0.5;
                            if y >= tl.1 {
                                self.rect.set_coords(cx - half, tl.1, cx + half, tl.1 + side);
                            } else {
                                self.rect.set_coords(cx - half, tl.1 - side, cx + half, tl.1);
                            }
                        }
                        ST_SIZING3 => {
                            // 右边中点：左边固定、纵向以原中线居中
                            let cy = (tl.1 + rb.1) * 0.5;
                            let side = (x - tl.0).abs();
                            let half = side * 0.5;
                            if x >= tl.0 {
                                self.rect.set_coords(tl.0, cy - half, tl.0 + side, cy + half);
                            } else {
                                self.rect.set_coords(tl.0 - side, cy - half, tl.0, cy + half);
                            }
                        }
                        ST_SIZING7 => {
                            // 左边中点：右边固定、纵向以原中线居中
                            let cy = (tl.1 + rb.1) * 0.5;
                            let side = (x - rb.0).abs();
                            let half = side * 0.5;
                            if x <= rb.0 {
                                self.rect.set_coords(rb.0 - side, cy - half, rb.0, cy + half);
                            } else {
                                self.rect.set_coords(rb.0, cy - half, rb.0 + side, cy + half);
                            }
                        }
                        _ => {}
                    }
                }
            }
            Kind::Arrow => {
                if self.state == ST_READY {
                    return;
                }
                match self.state {
                    ST_SIZING0 => {
                        self.start_pos = (x, y);
                        self.reset_arrow();
                    }
                    ST_SIZING1 => {
                        self.end_pos = (x, y);
                        self.reset_arrow();
                    }
                    ST_MOVING => {
                        let (dx, dy) = (x - self.press.0, y - self.press.1);
                        for p in self.arrow.iter_mut() {
                            p.0 += dx;
                            p.1 += dy;
                        }
                        if self.arrow.len() > 3 {
                            self.start_pos = self.arrow[0];
                            self.end_pos = self.arrow[3];
                        }
                        self.press = (x, y);
                    }
                    _ => {}
                }
            }
            Kind::Number => {
                if self.state == ST_READY {
                    return;
                }
                match self.state {
                    ST_SIZING0 => {
                        let (dx, dy) = (x - self.center.0, y - self.center.1);
                        let r = (dx * dx + dy * dy).sqrt();
                        self.radius = r;
                        unsafe {
                            NUMBER_DEFAULT_R = r / scale();
                        }
                        self.reset_number_shape();
                    }
                    ST_SIZING1 => {
                        let dx = x - self.center.0;
                        let dy = y - self.center.1;
                        // QLineF::angle()：逆时针，0 度在 +x
                        let mut a = (-dy).atan2(dx).to_degrees();
                        if a < 0.0 {
                            a += 360.0;
                        }
                        self.angle = a;
                        self.reset_number_shape();
                    }
                    ST_MOVING => {
                        let (dx, dy) = (x - self.press.0, y - self.press.1);
                        self.center.0 += dx;
                        self.center.1 += dy;
                        self.size_pos.0 += dx;
                        self.size_pos.1 += dy;
                        self.arrow_pos.0 += dx;
                        self.arrow_pos.1 += dy;
                        self.press = (x, y);
                    }
                    _ => {}
                }
            }
            Kind::Line | Kind::MosaicLine | Kind::EraserLine => {
                if self.state == ST_READY {
                    return;
                }
                if self.straight {
                    match self.state {
                        ST_SIZING0 => {
                            if let Some(p) = self.pts.first_mut() {
                                p.0 = x;
                                p.1 = y;
                            }
                        }
                        ST_SIZING1 => {
                            if self.pts.len() < 2 {
                                self.pts.push((x, y));
                            } else {
                                self.pts[1] = (x, y);
                            }
                        }
                        ST_MOVING => {
                            let (dx, dy) = (x - self.press.0, y - self.press.1);
                            for p in self.pts.iter_mut() {
                                p.0 += dx;
                                p.1 += dy;
                            }
                            self.press = (x, y);
                        }
                        _ => {}
                    }
                } else {
                    match self.state {
                        ST_SIZING0 => self.start_pts.push((x, y)),
                        ST_SIZING1 => self.pts.push((x, y)),
                        ST_MOVING => {
                            let (dx, dy) = (x - self.press.0, y - self.press.1);
                            for p in self.pts.iter_mut() {
                                p.0 += dx;
                                p.1 += dy;
                            }
                            self.press = (x, y);
                        }
                        _ => {}
                    }
                }
            }
            Kind::Text => {
                if self.state == ST_MOVING {
                    let dx = (x - self.press.0).round() as i32;
                    let dy = (y - self.press.1).round() as i32;
                    self.container = self.container.translated(dx, dy);
                    self.press = (x, y);
                }
            }
        }
    }

    /// 平移整个图形（坐标平移 dx, dy）。用于把遮罩坐标的标注转成钉图坐标。
    pub fn translate(&mut self, dx: f32, dy: f32) {
        self.rect = self.rect.translated(dx, dy);
        self.top_left = (self.top_left.0 + dx, self.top_left.1 + dy);
        self.right_bottom = (self.right_bottom.0 + dx, self.right_bottom.1 + dy);
        self.press = (self.press.0 + dx, self.press.1 + dy);
        for p in self.arrow.iter_mut() {
            *p = (p.0 + dx, p.1 + dy);
        }
        self.start_pos = (self.start_pos.0 + dx, self.start_pos.1 + dy);
        self.end_pos = (self.end_pos.0 + dx, self.end_pos.1 + dy);
        self.center = (self.center.0 + dx, self.center.1 + dy);
        self.size_pos = (self.size_pos.0 + dx, self.size_pos.1 + dy);
        self.arrow_pos = (self.arrow_pos.0 + dx, self.arrow_pos.1 + dy);
        for p in self.pts.iter_mut() {
            *p = (p.0 + dx, p.1 + dy);
        }
        for p in self.start_pts.iter_mut() {
            *p = (p.0 + dx, p.1 + dy);
        }
        self.container = self.container.translated(dx as i32, dy as i32);
        for d in self.draggers.iter_mut() {
            *d = d.translated(dx as i32, dy as i32);
        }
    }

    /// 返回 true 表示元素有效，需要提交到画板
    pub fn mouse_release(&mut self) -> bool {
        match self.kind {
            Kind::Rect | Kind::Ellipse | Kind::MosaicRect => {
                if self.rect.is_empty() {
                    return false;
                }
                if self.state >= ST_SIZING0 {
                    self.reset_dragger();
                    self.state = ST_READY;
                    return true;
                }
                false
            }
            Kind::Arrow => {
                if self.arrow.is_empty() {
                    return false;
                }
                if self.state >= ST_SIZING0 {
                    self.reset_arrow_dragger();
                    self.state = ST_READY;
                    return true;
                }
                false
            }
            Kind::Number => {
                if self.arrow.is_empty() && self.radius <= 0.0 {
                    return false;
                }
                if self.state >= ST_SIZING0 {
                    self.reset_number_draggers();
                    self.state = ST_READY;
                    return true;
                }
                false
            }
            Kind::Line | Kind::MosaicLine | Kind::EraserLine => {
                if self.state < ST_SIZING0 {
                    return false;
                }
                if self.pts.is_empty() {
                    return false;
                }
                if self.state == ST_SIZING0 {
                    // 反向拼接：起点手柄被拖动
                    let mut combined: Vec<(f32, f32)> = self.start_pts.clone();
                    combined.reverse();
                    combined.extend_from_slice(&self.pts);
                    self.pts = combined;
                    self.start_pts.clear();
                }
                self.reset_line_dragger();
                self.state = ST_READY;
                true
            }
            Kind::Text => {
                // 拖动结束后必须把状态恢复成 READY：
                // paint_text 只在 READY 时才绘制，若停留在 ST_MOVING，
                // commit 时什么都不会画 —— 表现就是"点一下文本就没了"。
                self.state = ST_READY;
                true
            }
        }
    }

    // ------------------------------------------------------------ 尺寸/控制点

    fn reset_dragger(&mut self) {
        self.prepare_draggers(8);
        let (x, y, w, h) = (self.rect.x, self.rect.y, self.rect.w, self.rect.h);
        let half = self.dragger_size / 2;
        let ds = self.dragger_size;
        let set = |i: usize, px: i32, py: i32, d: &mut Vec<Rect>| {
            d[i] = Rect::new(px - half, py - half, ds, ds);
        };
        set(0, x as i32, y as i32, &mut self.draggers);
        set(1, x as i32 + w as i32 / 2, y as i32, &mut self.draggers);
        set(2, (x + w) as i32, y as i32, &mut self.draggers);
        set(3, (x + w) as i32, y as i32 + h as i32 / 2, &mut self.draggers);
        set(4, (x + w) as i32, (y + h) as i32, &mut self.draggers);
        set(5, x as i32 + w as i32 / 2, (y + h) as i32, &mut self.draggers);
        set(6, x as i32, (y + h) as i32, &mut self.draggers);
        set(7, x as i32, y as i32 + h as i32 / 2, &mut self.draggers);
    }

    fn reset_arrow(&mut self) {
        let (sx, sy) = self.start_pos;
        let (ex, ey) = self.end_pos;
        let dx = ex - sx;
        let dy = ey - sy;
        let len = (dx * dx + dy * dy).sqrt();
        if len <= 0.01 {
            self.arrow.clear();
            return;
        }
        let arrow_size = self.stroke;
        let ax = dx / len;
        let ay = dy / len;
        let nx = -ay;
        let ny = ax;
        let v1 = arrow_size / 4.0;
        let v2 = arrow_size / 3.0 * 2.0;
        let raw = [
            (0.0, 0.0),
            (len - arrow_size, -v1),
            (len - arrow_size - v1, -v2),
            (len, 0.0),
            (len - arrow_size - v1, v2),
            (len - arrow_size, v1),
            (0.0, 0.0),
        ];
        self.arrow = raw
            .iter()
            .map(|(px, py)| {
                (
                    sx + ax * px + nx * py,
                    sy + ay * px + ny * py,
                )
            })
            .collect();
    }

    fn reset_arrow_dragger(&mut self) {
        self.prepare_draggers(2);
        if self.arrow.len() >= 4 {
            let half = self.dragger_size / 2;
            let ds = self.dragger_size;
            let p0 = self.arrow[0];
            let p3 = self.arrow[3];
            self.draggers[0] = Rect::new(p0.0 as i32 - half, p0.1 as i32 - half, ds, ds);
            self.draggers[1] = Rect::new(p3.0 as i32 - half, p3.1 as i32 - half, ds, ds);
        }
    }

    fn reset_number_shape(&mut self) {
        let r = self.radius;
        self.size_pos = (
            self.center.0 - r * self.angle.to_radians().cos(),
            self.center.1 + r * self.angle.to_radians().sin(),
        );
        let ar = r + r / 3.0;
        self.arrow_pos = (
            self.center.0 + ar * self.angle.to_radians().cos(),
            self.center.1 - ar * self.angle.to_radians().sin(),
        );
        // 用于判断"是否已绘制"
        if self.arrow.is_empty() {
            self.arrow.push((0.0, 0.0));
        }
    }

    fn reset_number_draggers(&mut self) {
        self.prepare_draggers(3);
        let half = self.dragger_size / 2;
        let ds = self.dragger_size;
        self.draggers[0] = Rect::new(
            self.center.0 as i32 - half,
            self.center.1 as i32 - half,
            ds,
            ds,
        );
        self.draggers[1] = Rect::new(
            self.size_pos.0 as i32 - half,
            self.size_pos.1 as i32 - half,
            ds,
            ds,
        );
        self.draggers[2] = Rect::new(
            self.arrow_pos.0 as i32 - half,
            self.arrow_pos.1 as i32 - half,
            ds,
            ds,
        );
    }

    fn reset_line_dragger(&mut self) {
        self.prepare_draggers(2);
        if self.pts.is_empty() {
            return;
        }
        let half = self.dragger_size / 2;
        let ds = self.dragger_size;
        let a = self.pts[0];
        let b = *self.pts.last().unwrap();
        self.draggers[0] = Rect::new(a.0 as i32 - half, a.1 as i32 - half, ds, ds);
        self.draggers[1] = Rect::new(b.0 as i32 - half, b.1 as i32 - half, ds, ds);
    }

    /// 屏幕坐标包围盒（用于局部刷新）
    /// 是否为橡皮擦痕迹。橡皮擦是"擦掉就是擦掉"的操作结果，
    /// 不应像普通图形那样被选中/移动。
    pub fn is_eraser(&self) -> bool {
        matches!(self.kind, Kind::EraserLine)
    }

    /// 鼠标点到"图形可见部分"的最短距离（像素）。
    /// 供笔画橡皮擦做命中判定：不能用包围盒 —— 斜线的包围盒是整块矩形，
    /// 鼠标落在盒内却没碰到线也会被误擦。
    pub fn dist_to_point(&self, x: f32, y: f32) -> f32 {
        let half = self.stroke / 2.0;
        let dist = match self.kind {
            Kind::Line | Kind::MosaicLine | Kind::EraserLine => {
                if self.pts.len() < 2 {
                    self.pts
                        .first()
                        .map(|&(px, py)| ((x - px).powi(2) + (y - py).powi(2)).sqrt())
                        .unwrap_or(f32::MAX)
                } else {
                    let mut best = f32::MAX;
                    for w in self.pts.windows(2) {
                        let d = point_seg_dist(x, y, w[0].0, w[0].1, w[1].0, w[1].1);
                        if d < best {
                            best = d;
                        }
                    }
                    best
                }
            }
            Kind::Arrow => {
                let mut best = f32::MAX;
                if self.arrow.len() >= 2 {
                    for w in self.arrow.windows(2) {
                        let d = point_seg_dist(x, y, w[0].0, w[0].1, w[1].0, w[1].1);
                        if d < best {
                            best = d;
                        }
                    }
                }
                best
            }
            Kind::Rect | Kind::MosaicRect => {
                let r = self.rect;
                let inside = x >= r.x && x <= r.x + r.w && y >= r.y && y <= r.y + r.h;
                if inside {
                    if self.fill {
                        0.0
                    } else {
                        // 空心矩形：只有边框附近才算碰到
                        (x - r.x)
                            .min(r.x + r.w - x)
                            .min(y - r.y)
                            .min(r.y + r.h - y)
                    }
                } else {
                    let cx = x.clamp(r.x, r.x + r.w);
                    let cy = y.clamp(r.y, r.y + r.h);
                    ((x - cx).powi(2) + (y - cy).powi(2)).sqrt()
                }
            }
            Kind::Ellipse => {
                let r = self.rect;
                let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
                let (rx, ry) = ((r.w / 2.0).max(0.0001), (r.h / 2.0).max(0.0001));
                // 椭圆边界用 48 段折线近似，取点到折线的最小距离
                let mut best = f32::MAX;
                let n = 48;
                let mut prev = (cx + rx, cy);
                for i in 1..=n {
                    let a = i as f32 / n as f32 * std::f32::consts::TAU;
                    let p = (cx + rx * a.cos(), cy + ry * a.sin());
                    let d = point_seg_dist(x, y, prev.0, prev.1, p.0, p.1);
                    if d < best {
                        best = d;
                    }
                    prev = p;
                }
                // 填充椭圆：内部也算碰到
                let nx = (x - cx) / rx;
                let ny = (y - cy) / ry;
                if self.fill && nx * nx + ny * ny <= 1.0 {
                    0.0
                } else {
                    best
                }
            }
            // 编号 / 文本：形状不规则，用包围盒近似
            _ => {
                if self.bounds().contains_pt(x, y) {
                    0.0
                } else {
                    f32::MAX
                }
            }
        };
        (dist - half).max(0.0)
    }

    pub fn bounds(&self) -> Rect {
        match self.kind {
            Kind::Rect | Kind::Ellipse | Kind::MosaicRect => {
                self.rect.to_aligned_rect().adjusted(
                    -self.stroke as i32 - 2,
                    -self.stroke as i32 - 2,
                    self.stroke as i32 + 2,
                    self.stroke as i32 + 2,
                )
            }
            Kind::Arrow => {
                let mut r = Rect::ZERO;
                for p in &self.arrow {
                    r = r.union(&Rect::new(p.0 as i32, p.1 as i32, 1, 1));
                }
                r.adjusted(-4, -4, 4, 4)
            }
            Kind::Number => {
                let rad = self.radius + self.radius / 3.0 + 4.0;
                Rect::new(
                    (self.center.0 - rad) as i32,
                    (self.center.1 - rad) as i32,
                    (rad * 2.0) as i32,
                    (rad * 2.0) as i32,
                )
            }
            Kind::Line | Kind::MosaicLine | Kind::EraserLine => {
                let mut r = Rect::ZERO;
                for p in &self.pts {
                    r = r.union(&Rect::new(p.0 as i32, p.1 as i32, 1, 1));
                }
                // 拖动起点手柄时还要算上反向追加的那段
                for p in &self.start_pts {
                    r = r.union(&Rect::new(p.0 as i32, p.1 as i32, 1, 1));
                }
                let pad = self.stroke as i32 + 4;
                r.adjusted(-pad, -pad, pad, pad)
            }
            Kind::Text => self.container.adjusted(-4, -4, 4, 4),
        }
    }
}

// ---------------------------------------------------------------- 几何工具

fn drag_cursor(hover: i32) -> crate::win32::window::Cursor {
    use crate::win32::window::Cursor;
    match hover {
        0 | 4 => Cursor::SizeFDiag,
        2 | 6 => Cursor::SizeBDiag,
        1 | 5 => Cursor::SizeVer,
        3 | 7 => Cursor::SizeHor,
        _ => Cursor::SizeAll,
    }
}

/// 点到线段的最短距离
fn point_seg_dist(px: f32, py: f32, x1: f32, y1: f32, x2: f32, y2: f32) -> f32 {
    let dx = x2 - x1;
    let dy = y2 - y1;
    let len2 = dx * dx + dy * dy;
    if len2 <= f32::EPSILON {
        return ((px - x1).powi(2) + (py - y1).powi(2)).sqrt();
    }
    let t = (((px - x1) * dx + (py - y1) * dy) / len2).clamp(0.0, 1.0);
    let cx = x1 + t * dx;
    let cy = y1 + t * dy;
    ((px - cx).powi(2) + (py - cy).powi(2)).sqrt()
}

fn point_in_polygon(x: f32, y: f32, poly: &[(f32, f32)]) -> bool {
    let mut inside = false;
    let n = poly.len();
    if n < 3 {
        return false;
    }
    let mut j = n - 1;
    for i in 0..n {
        let (xi, yi) = poly[i];
        let (xj, yj) = poly[j];
        if ((yi > y) != (yj > y)) && (x < (xj - xi) * (y - yi) / (yj - yi) + xi) {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn dist_to_polyline(x: f32, y: f32, pts: &[(f32, f32)]) -> f32 {
    if pts.is_empty() {
        return f32::MAX;
    }
    if pts.len() == 1 {
        let dx = x - pts[0].0;
        let dy = y - pts[0].1;
        return (dx * dx + dy * dy).sqrt();
    }
    let mut best = f32::MAX;
    for i in 0..pts.len() - 1 {
        let (x1, y1) = pts[i];
        let (x2, y2) = pts[i + 1];
        let dx = x2 - x1;
        let dy = y2 - y1;
        let len2 = dx * dx + dy * dy;
        let t = if len2 > 0.0 {
            (((x - x1) * dx + (y - y1) * dy) / len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let px = x1 + t * dx;
        let py = y1 + t * dy;
        let d = ((x - px) * (x - px) + (y - py) * (y - py)).sqrt();
        if d < best {
            best = d;
        }
    }
    best
}

impl Rect {
    #[inline]
    pub fn contains_pt(&self, x: f32, y: f32) -> bool {
        x >= self.x as f32
            && x <= self.right() as f32
            && y >= self.y as f32
            && y <= self.bottom() as f32
    }
}

/// 文本元素的字体
pub fn text_shape_font(shape: &Shape) -> Font {
    gfx::text_font(shape.stroke, shape.bold, shape.italic)
}

#[cfg(test)]
mod cursor_tests {
    use super::*;
    use crate::win32::window::Cursor;

    fn ready_rect() -> Shape {
        let mut r = Shape::new(Kind::Rect, Style::default());
        r.mouse_press(20.0, 20.0, false);
        r.mouse_drag(140.0, 100.0, false);
        let _ = r.mouse_release();
        r.state = ST_READY;
        r
    }

    /// 选择模式下鼠标落在矩形"内部"必须给出移动光标（SizeAll），
    /// 而不是只有边框才有反应。
    #[test]
    fn rect_interior_shows_move_cursor() {
        let mut r = ready_rect();
        let act = r.mouse_move(80.0, 60.0, true); // 正中间
        assert!(act.hit, "矩形内部应命中");
        assert_eq!(act.cursor, Some(Cursor::SizeAll), "应给出移动光标");
    }

    /// 椭圆内部同样给出移动光标。
    #[test]
    fn ellipse_interior_shows_move_cursor() {
        let mut e = Shape::new(Kind::Ellipse, Style::default());
        e.mouse_press(20.0, 20.0, false);
        e.mouse_drag(140.0, 100.0, false);
        let _ = e.mouse_release();
        e.state = ST_READY;
        let act = e.mouse_move(80.0, 60.0, true);
        assert!(act.hit, "椭圆内部应命中");
        assert_eq!(act.cursor, Some(Cursor::SizeAll), "应给出移动光标");
    }
}

#[cfg(test)]
mod shift_square_tests {
    use super::*;

    /// 按住 Shift 从右下往左上拖：起始落点(右下顶点)必须固定不动，边长=max(|dx|,|dy|)。
    #[test]
    fn shift_square_keeps_start_corner() {
        let mut r = Shape::new(Kind::Rect, Style::default());
        r.mouse_press(200.0, 200.0, false);
        r.mouse_drag(100.0, 150.0, true); // dx=-100, dy=-50 -> side=100
        assert!((r.rect.right() - 200.0).abs() < 0.01, "right={}", r.rect.right());
        assert!((r.rect.bottom() - 200.0).abs() < 0.01, "bottom={}", r.rect.bottom());
        assert!((r.rect.w - 100.0).abs() < 0.01 && (r.rect.h - 100.0).abs() < 0.01);
    }

    /// 向右下拖：起点(左上)固定，圆/椭圆同样变正圆。
    #[test]
    fn shift_circle_keeps_top_left_and_is_round() {
        let mut e = Shape::new(Kind::Ellipse, Style::default());
        e.mouse_press(50.0, 60.0, false);
        e.mouse_drag(150.0, 80.0, true); // dx=100, dy=20 -> side=100
        assert!((e.rect.x - 50.0).abs() < 0.01 && (e.rect.y - 60.0).abs() < 0.01);
        assert!((e.rect.w - 100.0).abs() < 0.01 && (e.rect.h - 100.0).abs() < 0.01);
    }

    /// 边中手柄 + Shift：对面那条边保持固定（例：拖右边中点，左边固定）。
    #[test]
    fn shift_edge_handle_keeps_opposite_edge() {
        let mut r = Shape::new(Kind::Rect, Style::default());
        r.mouse_press(20.0, 20.0, false);
        r.mouse_drag(120.0, 80.0, false); // rect 20..120 x 20..80
        let _ = r.mouse_release();
        r.state = ST_READY;
        let _ = r.mouse_move(120.0, 50.0, true); // 命中右边中点手柄
        assert_eq!(r.hover, 3, "应命中右边中点");
        r.mouse_press(120.0, 50.0, false);
        r.mouse_drag(150.0, 50.0, true); // 向右拉宽 & Shift
        assert!((r.rect.x - 20.0).abs() < 0.01, "左边应固定: x={}", r.rect.x);
        assert!((r.rect.w - r.rect.h).abs() < 0.01, "应为正方形");
        assert!((r.rect.w - 130.0).abs() < 0.01, "边长 = 150-20 = 130: w={}", r.rect.w);
    }
}
