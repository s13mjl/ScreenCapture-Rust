//! 几何类型：与 Qt 的 QRect / QRectF / QPoint 语义保持一致（1:1 移植的关键）。
//!
//! * `Rect`   对应 QRect：`right() == x + w - 1`，`bottom() == y + h - 1`
//! * `RectF`  对应 QRectF：`right() == x + w`，`bottom() == y + h`

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

impl Point {
    pub const fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }
    pub fn add(self, o: Point) -> Point {
        Point::new(self.x + o.x, self.y + o.y)
    }
    pub fn sub(self, o: Point) -> Point {
        Point::new(self.x - o.x, self.y - o.y)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const ZERO: Rect = Rect { x: 0, y: 0, w: 0, h: 0 };

    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    pub fn left(&self) -> i32 {
        self.x
    }
    pub fn top(&self) -> i32 {
        self.y
    }
    /// QRect::right()
    pub fn right(&self) -> i32 {
        self.x + self.w - 1
    }
    /// QRect::bottom()
    pub fn bottom(&self) -> i32 {
        self.y + self.h - 1
    }
    pub fn top_left(&self) -> Point {
        Point::new(self.x, self.y)
    }
    pub fn bottom_right(&self) -> Point {
        Point::new(self.right(), self.bottom())
    }
    pub fn center(&self) -> Point {
        Point::new(
            self.x + (self.w - 1) / 2,
            self.y + (self.h - 1) / 2,
        )
    }

    /// QRect::setCoords()：以左上、右下（闭区间）确定矩形
    pub fn set_coords(&mut self, x1: i32, y1: i32, x2: i32, y2: i32) {
        self.x = x1.min(x2);
        self.y = y1.min(y2);
        self.w = (x2 - x1).abs() + 1;
        self.h = (y2 - y1).abs() + 1;
    }

    /// 用左上+右下（闭区间）构造
    pub fn from_coords(x1: i32, y1: i32, x2: i32, y2: i32) -> Self {
        let mut r = Rect::ZERO;
        r.set_coords(x1, y1, x2, y2);
        r
    }

    pub fn normalized(&self) -> Rect {
        let mut r = *self;
        if r.w < 0 {
            r.x += r.w + 1;
            r.w = -r.w;
        }
        if r.h < 0 {
            r.y += r.h + 1;
            r.h = -r.h;
        }
        r
    }

    pub fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }

    pub fn contains(&self, p: Point) -> bool {
        p.x >= self.x && p.x <= self.right() && p.y >= self.y && p.y <= self.bottom()
    }

    pub fn contains_rect(&self, o: &Rect) -> bool {
        if o.is_empty() {
            return false;
        }
        o.x >= self.x
            && o.y >= self.y
            && o.right() <= self.right()
            && o.bottom() <= self.bottom()
    }

    /// 每边按 (左, 上, 右, 下) 内缩/外扩
    pub fn adjusted(&self, dx1: i32, dy1: i32, dx2: i32, dy2: i32) -> Rect {
        Rect::new(
            self.x + dx1,
            self.y + dy1,
            self.w - dx1 + dx2,
            self.h - dy1 + dy2,
        )
    }

    pub fn translated(&self, dx: i32, dy: i32) -> Rect {
        Rect::new(self.x + dx, self.y + dy, self.w, self.h)
    }

    pub fn move_to(&mut self, p: Point) {
        self.x = p.x;
        self.y = p.y;
    }

    pub fn intersect(&self, o: &Rect) -> Rect {
        let x1 = self.x.max(o.x);
        let y1 = self.y.max(o.y);
        let x2 = self.right().min(o.right());
        let y2 = self.bottom().min(o.bottom());
        if x2 < x1 || y2 < y1 {
            return Rect::ZERO;
        }
        Rect::new(x1, y1, x2 - x1 + 1, y2 - y1 + 1)
    }

    pub fn union(&self, o: &Rect) -> Rect {
        if self.is_empty() {
            return *o;
        }
        if o.is_empty() {
            return *self;
        }
        let x1 = self.x.min(o.x);
        let y1 = self.y.min(o.y);
        let x2 = self.right().max(o.right());
        let y2 = self.bottom().max(o.bottom());
        Rect::new(x1, y1, x2 - x1 + 1, y2 - y1 + 1)
    }

    pub fn intersects(&self, o: &Rect) -> bool {
        !self.intersect(o).is_empty()
    }

    pub fn to_rectf(&self) -> RectF {
        RectF::new(self.x as f32, self.y as f32, self.w as f32, self.h as f32)
    }
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct RectF {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl RectF {
    pub const ZERO: RectF = RectF { x: 0.0, y: 0.0, w: 0.0, h: 0.0 };

    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn left(&self) -> f32 {
        self.x
    }
    pub fn top(&self) -> f32 {
        self.y
    }
    /// QRectF::right()
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    /// QRectF::bottom()
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    pub fn center(&self) -> (f32, f32) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }
    pub fn top_left(&self) -> (f32, f32) {
        (self.x, self.y)
    }
    pub fn is_empty(&self) -> bool {
        self.w <= 0.0 || self.h <= 0.0
    }
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x <= self.right() && y >= self.y && y <= self.bottom()
    }
    pub fn adjusted(&self, dx1: f32, dy1: f32, dx2: f32, dy2: f32) -> RectF {
        RectF::new(
            self.x + dx1,
            self.y + dy1,
            self.w - dx1 + dx2,
            self.h - dy1 + dy2,
        )
    }
    pub fn translated(&self, dx: f32, dy: f32) -> RectF {
        RectF::new(self.x + dx, self.y + dy, self.w, self.h)
    }
    pub fn set_coords(&mut self, x1: f32, y1: f32, x2: f32, y2: f32) {
        self.x = x1.min(x2);
        self.y = y1.min(y2);
        self.w = (x2 - x1).abs();
        self.h = (y2 - y1).abs();
    }
    pub fn to_rect(&self) -> Rect {
        Rect::new(
            self.x.round() as i32,
            self.y.round() as i32,
            self.w.round() as i32,
            self.h.round() as i32,
        )
    }
    pub fn to_aligned_rect(&self) -> Rect {
        // 用于像素级绘制：向外取整，保证覆盖
        let x1 = self.x.floor() as i32;
        let y1 = self.y.floor() as i32;
        let x2 = self.right().ceil() as i32;
        let y2 = self.bottom().ceil() as i32;
        Rect::new(x1, y1, x2 - x1, y2 - y1)
    }
}
