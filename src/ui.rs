//! 立即模式工具条（对应 Tool/ 目录）
//!
//! 原版每个按钮都是一个 QWidget（14 个窗口/控件）；
//! 这里把工具条整体直接画在遮罩层上，命中测试用矩形判断。
//! 主工具条只占一次绘制，无子窗口 → 拖动时不产生任何窗口管理开销。

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{BLENDFUNCTION, AC_SRC_ALPHA, AC_SRC_OVER};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::app::{cmd, lang};
use crate::geom::{Point, Rect, RectF};
use crate::lang::t;
use crate::shapes::Kind;
use crate::win32::gfx::{self, Graphics, Path, Pen};
use crate::win32::window::{scale, Handler, Window};

// ---------------------------------------------------------------- 图标码位

pub const IC_RECT: u32 = 0xe8e8;
pub const IC_ELLIPSE: u32 = 0xe6bc;
pub const IC_ARROW: u32 = 0xe603;
pub const IC_NUMBER: u32 = 0xe776;
pub const IC_LINE: u32 = 0xe601;
pub const IC_TEXT: u32 = 0xe6ec;
pub const IC_MOSAIC: u32 = 0xe82e;
pub const IC_ERASER: u32 = 0xe6be;
pub const IC_UNDO: u32 = 0xed85;
pub const IC_REDO: u32 = 0xed8a;
pub const IC_PIN: u32 = 0xe6a3;
pub const IC_CLIPBOARD: u32 = 0xe87f;
pub const IC_SAVE: u32 = 0xe6c0;
pub const IC_CLOSE: u32 = 0xe6e7;
pub const IC_FILL: u32 = 0xe602;
pub const IC_FILL_ELLIPSE: u32 = 0xe600;
pub const IC_FILL_ARROW: u32 = 0xe604;
pub const IC_FILL_NUMBER: u32 = 0xe605;
pub const IC_TRANSPARENT: u32 = 0xe607;
pub const IC_BOLD: u32 = 0xe634;
pub const IC_ITALIC: u32 = 0xe682;
pub const IC_RADIO_ON: u32 = 0xe721;
pub const IC_RADIO_OFF: u32 = 0xe61d;

pub const COLORS: [u32; 8] = [
    0xFFCF_1322,
    0xFFD4_8806,
    0xFF38_9E0D,
    0xFF13_C2C2,
    0xFF09_58D9,
    0xFF72_2ED1,
    0xFFEB_2F96,
    0xFF00_0000,
];
pub const COLOR_NAMES: [&str; 8] = [
    "red", "yellow", "green", "cyan", "blue", "purple", "pink", "black",
];

const BORDER_BLUE: u32 = 0xFF16_76FF;
const HOVER_BG: u32 = 0xFFE4_EEFF;
const TEXT_DARK: u32 = 0xFF21_2121;
const TEXT_ON: u32 = 0xFF09_58D9;
const TEXT_OFF: u32 = 0xFFB4_B4B4;
const SPLIT_GRAY: u32 = 0xFFBE_BEBE;

// ---------------------------------------------------------------- 工具项

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ItemKind {
    Check,
    Action,
}

#[derive(Clone)]
pub struct ToolItem {
    pub name: &'static str,
    pub icon: u32,
    pub kind: ItemKind,
    /// Check：对应的 State；Action：无意义
    pub state: i32,
    pub checked: bool,
    pub enabled: bool,
    /// 新建元素时的类型（方形/线条变体，mosaic/eraser 用）
    pub variant: Option<Kind>,
}

impl ToolItem {
    pub fn check(name: &'static str, icon: u32, state: i32, variant: Kind) -> Self {
        Self {
            name,
            icon,
            kind: ItemKind::Check,
            state,
            checked: false,
            enabled: true,
            variant: Some(variant),
        }
    }
    pub fn action(name: &'static str, icon: u32) -> Self {
        Self {
            name,
            icon,
            kind: ItemKind::Action,
            state: 0,
            checked: false,
            enabled: true,
            variant: None,
        }
    }
}

fn default_tools() -> Vec<ToolItem> {
    vec![
        ToolItem::check("rect", IC_RECT, 3, Kind::Rect),
        ToolItem::check("ellipse", IC_ELLIPSE, 4, Kind::Ellipse),
        ToolItem::check("arrow", IC_ARROW, 5, Kind::Arrow),
        ToolItem::check("number", IC_NUMBER, 6, Kind::Number),
        ToolItem::check("line", IC_LINE, 7, Kind::Line),
        ToolItem::check("text", IC_TEXT, 8, Kind::Text),
        ToolItem::check("mosaic", IC_MOSAIC, 9, Kind::MosaicRect),
        ToolItem::check("eraser", IC_ERASER, 10, Kind::EraserRect),
        ToolItem::action("undo", IC_UNDO),
        ToolItem::action("redo", IC_REDO),
        ToolItem::action("pin", IC_PIN),
        ToolItem::action("clipboard", IC_CLIPBOARD),
        ToolItem::action("save", IC_SAVE),
        ToolItem::action("close", IC_CLOSE),
    ]
}

fn named_tool(name: &str) -> Option<ToolItem> {
    Some(match name {
        "rect" => ToolItem::check("rect", IC_RECT, 3, Kind::Rect),
        "ellipse" => ToolItem::check("ellipse", IC_ELLIPSE, 4, Kind::Ellipse),
        "arrow" => ToolItem::check("arrow", IC_ARROW, 5, Kind::Arrow),
        "number" => ToolItem::check("number", IC_NUMBER, 6, Kind::Number),
        "line" => ToolItem::check("line", IC_LINE, 7, Kind::Line),
        "text" => ToolItem::check("text", IC_TEXT, 8, Kind::Text),
        "mosaic" => ToolItem::check("mosaic", IC_MOSAIC, 9, Kind::MosaicRect),
        "eraser" => ToolItem::check("eraser", IC_ERASER, 10, Kind::EraserRect),
        "undo" => ToolItem::action("undo", IC_UNDO),
        "redo" => ToolItem::action("redo", IC_REDO),
        "pin" => ToolItem::action("pin", IC_PIN),
        "clipboard" => ToolItem::action("clipboard", IC_CLIPBOARD),
        "save" => ToolItem::action("save", IC_SAVE),
        "close" => ToolItem::action("close", IC_CLOSE),
        _ => return None,
    })
}

// ---------------------------------------------------------------- 主工具条

pub struct MainBar {
    pub items: Vec<ToolItem>,
    pub splitters: Vec<i32>,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub hover: i32,
    /// 0=下方 1=上方 2=区域内
    pub pos_state: i32,
    pub checked_center_x: i32,
    /// WinLong 的简化工具条：纯白底、无边框
    pub plain: bool,
}

impl MainBar {
    pub fn new(new_kind_hint: bool) -> MainBar {
        let s = scale();
        let tools = &cmd().tools;
        let mut items = Vec::new();
        let mut splitters = Vec::new();
        if tools.is_empty() {
            items = default_tools();
            splitters.push(8);
            splitters.push(10);
        } else {
            let mut count = 0i32;
            for raw in tools {
                if raw == "|" {
                    splitters.push(count);
                    continue;
                }
                if let Some(it) = named_tool(raw.trim()) {
                    items.push(it);
                    count += 1;
                }
            }
        }
        let _ = new_kind_hint;
        let n = items.len() as i32;
        MainBar {
            items,
            splitters,
            x: 0,
            y: 0,
            w: (n as f32 * 32.0 * s).round() as i32 + (8.0 * s).round() as i32,
            h: (32.0 * s).round() as i32,
            hover: -1,
            pos_state: -1,
            checked_center_x: 0,
            plain: false,
        }
    }

    /// WinLong 用的 4 按钮工具条
    pub fn new_long() -> MainBar {
        let s = scale();
        let tools = &cmd().tools;
        let mut items = Vec::new();
        if tools.is_empty() {
            items = vec![
                ToolItem::action("pin", IC_PIN),
                ToolItem::action("clipboard", IC_CLIPBOARD),
                ToolItem::action("save", IC_SAVE),
                ToolItem::action("close", IC_CLOSE),
            ];
        } else {
            for raw in tools {
                if raw == "|" {
                    continue;
                }
                if let Some(it) = named_tool(raw.trim()) {
                    if matches!(it.name, "pin" | "clipboard" | "save" | "close") {
                        items.push(it);
                    }
                }
            }
        }
        let n = items.len() as i32;
        MainBar {
            items,
            splitters: Vec::new(),
            x: 0,
            y: 0,
            w: (n as f32 * 32.0 * s).round() as i32 + (8.0 * s).round() as i32,
            h: (32.0 * s).round() as i32,
            hover: -1,
            pos_state: -1,
            checked_center_x: 0,
            plain: true,
        }
    }

    #[inline]
    pub fn rect(&self) -> Rect {
        Rect::new(self.x, self.y, self.w, self.h)
    }

    pub fn item_at(&self, x: i32, y: i32, origin: Point) -> i32 {
        let s = scale();
        let lx = x - self.x - origin.x;
        let ly = y - self.y - origin.y;
        if ly < 0 || ly >= self.h {
            return -1;
        }
        let bw = (32.0 * s).round() as i32;
        let idx = (lx as f32 - 4.0 * s) / bw as f32;
        if idx < 0.0 {
            return -1;
        }
        let idx = idx.floor() as i32;
        if idx < self.items.len() as i32 {
            idx
        } else {
            -1
        }
    }

    pub fn item_center_x(&self, idx: i32, origin: Point) -> i32 {
        let s = scale();
        let bw = (32.0 * s).round() as i32;
        self.x + origin.x + (4.0 * s).round() as i32 + idx * bw + bw / 2
    }

    pub fn set_enabled(&mut self, name: &str, on: bool) {
        for it in self.items.iter_mut() {
            if it.name == name {
                it.enabled = on;
                return;
            }
        }
    }

    pub fn uncheck_all_except(&mut self, idx: usize) {
        for (i, it) in self.items.iter_mut().enumerate() {
            if i != idx && it.kind == ItemKind::Check {
                it.checked = false;
            }
        }
    }

    pub fn uncheck_all(&mut self) {
        for it in self.items.iter_mut() {
            it.checked = false;
        }
    }

    pub fn checked_item(&self) -> Option<&ToolItem> {
        self.items
            .iter()
            .find(|i| i.kind == ItemKind::Check && i.checked)
    }

    pub fn paint(&self, g: &Graphics, origin: Point) {
        let s = scale();
        let r = self.rect().translated(origin.x, origin.y);
        let rf = r.to_rectf();
        if self.plain {
            g.fill_rect(0xFFFF_FFFF, &r);
        } else {
            let border = 0.8 * s;
            let pen = Pen::new(BORDER_BLUE, border);
            let inner = RectF::new(
                rf.x + border,
                rf.y + border,
                rf.w - 2.0 * border,
                rf.h - 2.0 * border,
            );
            g.fill_rect(0xFFFF_FFFF, &r);
            g.draw_rect(&pen, &inner);
            // 分隔线
            let gray = Pen::new(SPLIT_GRAY, 1.0 * s);
            for sp in &self.splitters {
                let x = rf.x + (4.0 * s).round() + (*sp as f32) * (32.0 * s).round() + 0.5 * s;
                g.draw_line(&gray, x, rf.y + 9.0 * s, x, rf.y + rf.h - 9.0 * s);
            }
        }

        let bw = (32.0 * s).round() as i32;
        let bh = (28.0 * s).round() as i32;
        let font = gfx::icon_font(15.0 * s);
        for (i, it) in self.items.iter().enumerate() {
            let bx = r.x + (4.0 * s).round() as i32 + i as i32 * bw;
            let by = r.y + (2.0 * s).round() as i32;
            let br = Rect::new(bx + (2.0 * s).round() as i32, by + (2.0 * s).round() as i32,
                bw - (4.0 * s).round() as i32, bh - (4.0 * s).round() as i32);
            let hovered = self.hover == i as i32;
            let bg = if it.checked || (hovered && it.enabled) {
                HOVER_BG
            } else {
                0xFFFF_FFFF
            };
            fill_round_rect(g, bg, &br, 6.0 * s);
            let color = if !it.enabled {
                TEXT_OFF
            } else if it.checked {
                TEXT_ON
            } else {
                TEXT_DARK
            };
            let ch = char::from_u32(it.icon).unwrap_or(' ');
            g.draw_glyph_center(
                &ch.to_string(),
                &font,
                color,
                br.x + br.w / 2,
                br.y + br.h / 2,
            );
        }
    }
}

pub(crate) fn fill_round_rect(g: &Graphics, color: u32, r: &Rect, radius: f32) {
    // 用四条边+四个角近似圆角矩形（GDI+ 无圆角矩形填充，用路径）
    let p = Path::new();
    let x = r.x as f32;
    let y = r.y as f32;
    let w = r.w as f32;
    let h = r.h as f32;
    let d = (radius * 2.0).min(w).min(h);
    let x2 = x + w;
    let y2 = y + h;
    // 顺时针：上边 → 右上角 → 右边 → 右下 → 下边 → 左下 → 左边 → 左上
    p.add_line(x + d / 2.0, y, x2 - d / 2.0, y);
    p.arc(&RectF::new(x2 - d, y, d, d), -90.0, 90.0);
    p.add_line(x2, y + d / 2.0, x2, y2 - d / 2.0);
    p.arc(&RectF::new(x2 - d, y2 - d, d, d), 0.0, 90.0);
    p.add_line(x2 - d / 2.0, y2, x + d / 2.0, y2);
    p.arc(&RectF::new(x, y2 - d, d, d), 90.0, 90.0);
    p.add_line(x, y2 - d / 2.0, x, y + d / 2.0);
    p.arc(&RectF::new(x, y, d, d), 180.0, 90.0);
    p.close_figure();
    g.fill_path(color, &p);
}

// ---------------------------------------------------------------- 子工具条

pub struct SubBar {
    pub kind: SubKind,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub triangle_x: i32,
    pub checks: Vec<ToolItem>,
    pub slider: Option<Slider>,
    pub color: Option<ColorPicker>,
    pub hover: i32,
    pub hover_kind: HoverKind,
    pub tool_state: i32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum HoverKind {
    None,
    Check(usize),
    Slider,
    Color(usize),
}

#[derive(Clone, Copy)]
pub struct Slider {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub min: i32,
    pub max: i32,
    pub value: i32,
    pub dragging: bool,
}

impl Slider {
    pub fn knob_x(&self) -> f32 {
        let s = scale();
        let min = self.min as f32;
        let max = self.max as f32;
        let val = self.value as f32;
        if (val - min).abs() < f32::EPSILON {
            self.x as f32 + 1.0 * s
        } else {
            (val - min) / (max - min) * (self.w as f32 - 12.0 * s) + 1.0 * s + self.x as f32
        }
    }
}

#[derive(Clone, Copy)]
pub struct ColorPicker {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub selected: usize,
    pub item_w: i32,
}

/// 子工具条的布局类型
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SubKind {
    Rect,
    Ellipse,
    Arrow,
    Number,
    Line,
    Text,
    Mosaic,
    Eraser,
}

impl SubBar {
    pub fn new(tool_state: i32, checked_item: Option<Kind>) -> Option<SubBar> {
        let s = scale();
        let (kind, mut checks, slider, has_color) = match tool_state {
            3 => (
                SubKind::Rect,
                vec![ToolItem {
                    name: "rectFill",
                    icon: IC_FILL,
                    kind: ItemKind::Check,
                    state: 0,
                    checked: false,
                    enabled: true,
                    variant: None,
                }],
                Some((1, 20, 2)),
                true,
            ),
            4 => (
                SubKind::Ellipse,
                vec![ToolItem {
                    name: "ellipseFill",
                    icon: IC_FILL_ELLIPSE,
                    kind: ItemKind::Check,
                    state: 0,
                    checked: false,
                    enabled: true,
                    variant: None,
                }],
                Some((1, 20, 2)),
                true,
            ),
            5 => (
                SubKind::Arrow,
                vec![ToolItem {
                    name: "arrowFill",
                    icon: IC_FILL_ARROW,
                    kind: ItemKind::Check,
                    state: 0,
                    checked: true,
                    enabled: true,
                    variant: None,
                }],
                Some((12, 60, 18)),
                true,
            ),
            6 => (
                SubKind::Number,
                vec![ToolItem {
                    name: "numberFill",
                    icon: IC_FILL_NUMBER,
                    kind: ItemKind::Check,
                    state: 0,
                    checked: true,
                    enabled: true,
                    variant: None,
                }],
                None,
                true,
            ),
            7 => (
                SubKind::Line,
                vec![ToolItem {
                    name: "lineTransparent",
                    icon: IC_TRANSPARENT,
                    kind: ItemKind::Check,
                    state: 0,
                    checked: false,
                    enabled: true,
                    variant: None,
                }],
                Some((1, 160, 6)),
                true,
            ),
            8 => (
                SubKind::Text,
                vec![
                    ToolItem {
                        name: "bold",
                        icon: IC_BOLD,
                        kind: ItemKind::Check,
                        state: 0,
                        checked: false,
                        enabled: true,
                        variant: None,
                    },
                    ToolItem {
                        name: "italic",
                        icon: IC_ITALIC,
                        kind: ItemKind::Check,
                        state: 0,
                        checked: false,
                        enabled: true,
                        variant: None,
                    },
                ],
                Some((12, 160, 22)),
                true,
            ),
            9 => (
                SubKind::Mosaic,
                vec![ToolItem {
                    name: "mosaicFill",
                    icon: IC_FILL,
                    kind: ItemKind::Check,
                    state: 0,
                    checked: false,
                    enabled: true,
                    variant: None,
                }],
                Some((16, 80, 26)),
                false,
            ),
            10 => (
                SubKind::Eraser,
                vec![ToolItem {
                    name: "eraserFill",
                    icon: IC_FILL,
                    kind: ItemKind::Check,
                    state: 0,
                    checked: false,
                    enabled: true,
                    variant: None,
                }],
                Some((12, 60, 16)),
                false,
            ),
            _ => return None,
        };
        let _ = checked_item;
        let n_checks = checks.len() as i32;
        let mut w = (8.0 * s).round() as i32 + n_checks * (32.0 * s).round() as i32;
        if slider.is_some() {
            w += (84.0 * s).round() as i32;
        }
        if has_color {
            w += (208.0 * s).round() as i32;
        }
        let h = (40.0 * s).round() as i32;

        // 控件排布
        let ctl_y = (7.0 * s).round() as i32;
        let ctl_h = (28.0 * s).round() as i32;
        let mut cx = (4.0 * s).round() as i32;
        // 按钮做前缀
        for it in checks.iter_mut() {
            let _ = it;
        }
        let mut slider_obj = None;
        let mut color_obj = None;
        cx += n_checks * (32.0 * s).round() as i32;
        if let Some((min, max, val)) = slider {
            slider_obj = Some(Slider {
                x: cx,
                y: ctl_y,
                w: (84.0 * s).round() as i32,
                h: ctl_h,
                min,
                max,
                value: val,
                dragging: false,
            });
            cx += (84.0 * s).round() as i32;
        }
        if has_color {
            color_obj = Some(ColorPicker {
                x: cx,
                y: ctl_y,
                w: (208.0 * s).round() as i32,
                h: ctl_h,
                selected: 0,
                item_w: (26.0 * s).round() as i32,
            });
        }

        Some(SubBar {
            kind,
            x: 0,
            y: 0,
            w,
            h,
            triangle_x: 0,
            checks,
            slider: slider_obj,
            color: color_obj,
            hover: -1,
            hover_kind: HoverKind::None,
            tool_state,
        })
    }

    #[inline]
    pub fn rect(&self) -> Rect {
        Rect::new(self.x, self.y, self.w, self.h)
    }

    pub fn check_state(&self, name: &str) -> bool {
        self.checks
            .iter()
            .find(|c| c.name == name)
            .map(|c| c.checked)
            .unwrap_or(false)
    }

    pub fn color(&self) -> u32 {
        let idx = self.color.map(|c| c.selected).unwrap_or(0);
        COLORS[idx.min(7)]
    }

    pub fn stroke(&self) -> f32 {
        self.slider.map(|s| s.value as f32).unwrap_or(2.0) * scale()
    }

    /// 新建元素类型（考虑 方形/线条 变体）
    pub fn new_kind(&self) -> Kind {
        match self.kind {
            SubKind::Mosaic => {
                if self.check_state("mosaicFill") {
                    Kind::MosaicRect
                } else {
                    Kind::MosaicLine
                }
            }
            SubKind::Eraser => {
                if self.check_state("eraserFill") {
                    Kind::EraserRect
                } else {
                    Kind::EraserLine
                }
            }
            SubKind::Rect => Kind::Rect,
            SubKind::Ellipse => Kind::Ellipse,
            SubKind::Arrow => Kind::Arrow,
            SubKind::Number => Kind::Number,
            SubKind::Line => Kind::Line,
            SubKind::Text => Kind::Text,
        }
    }

    pub fn hit(&self, x: i32, y: i32, origin: Point) -> HoverKind {
        let lx = x - self.x - origin.x;
        let ly = y - self.y - origin.y;
        if lx < 0 || ly < 0 || lx >= self.w || ly >= self.h {
            return HoverKind::None;
        }
        let s = scale();
        let mut cx = (4.0 * s).round() as i32;
        for (i, _) in self.checks.iter().enumerate() {
            let bw = (32.0 * s).round() as i32;
            if lx >= cx && lx < cx + bw {
                return HoverKind::Check(i);
            }
            cx += bw;
        }
        if let Some(sl) = self.slider {
            if lx >= sl.x && lx < sl.x + sl.w && ly >= sl.y && ly < sl.y + sl.h {
                return HoverKind::Slider;
            }
        }
        if let Some(cp) = self.color {
            if lx >= cp.x && lx < cp.x + cp.w && ly >= cp.y && ly < cp.y + cp.h {
                let i = ((lx - cp.x) / cp.item_w.max(1)).clamp(0, 7) as usize;
                return HoverKind::Color(i);
            }
        }
        HoverKind::None
    }

    pub fn paint(&self, g: &Graphics, origin: Point) {
        let s = scale();
        let r = self.rect().translated(origin.x, origin.y);
        // 白色底 + 蓝边 + 指向按钮的小三角
        let p = Path::new();
        let x = r.x as f32;
        let y = r.y as f32;
        let w = r.w as f32;
        let h = r.h as f32;
        let tx = self.x as f32 + self.triangle_x as f32 + origin.x as f32;
        let tri = 4.0 * s;
        p.add_line(x + 0.5, y + 5.0 * s, tx - tri, y + 5.0 * s);
        p.add_line(tx - tri, y + 5.0 * s, tx, y);
        p.add_line(tx, y, tx + tri, y + 5.0 * s);
        p.add_line(tx + tri, y + 5.0 * s, x + w - 0.5, y + 5.0 * s);
        p.add_line(x + w - 0.5, y + 5.0 * s, x + w - 0.5, y + h - 4.0);
        p.add_line(x + w - 0.5, y + h - 4.0, x + 0.5, y + h - 4.0);
        p.close_figure();
        g.fill_path(0xFFFF_FFFF, &p);
        let pen = Pen::new(BORDER_BLUE, 1.0 * s);
        g.draw_path(&pen, &p);

        // 复选按钮
        let bw = (32.0 * s).round() as i32;
        let bh = (28.0 * s).round() as i32;
        let font = gfx::icon_font(15.0 * s);
        let mut cx = r.x + (4.0 * s).round() as i32;
        for (i, it) in self.checks.iter().enumerate() {
            let by = r.y + (7.0 * s).round() as i32;
            let br = Rect::new(
                cx + (2.0 * s).round() as i32,
                by + (2.0 * s).round() as i32,
                bw - (4.0 * s).round() as i32,
                bh - (4.0 * s).round() as i32,
            );
            let hovered = self.hover_kind == HoverKind::Check(i);
            let bg = if it.checked || hovered {
                HOVER_BG
            } else {
                0xFFFF_FFFF
            };
            fill_round_rect(g, bg, &br, 6.0 * s);
            let color = if it.checked { TEXT_ON } else { TEXT_DARK };
            let ch = char::from_u32(it.icon).unwrap_or(' ');
            g.draw_glyph_center(
                &ch.to_string(),
                &font,
                color,
                br.x + br.w / 2,
                br.y + br.h / 2,
            );
            cx += bw;
        }

        // 滑块
        if let Some(sl) = self.slider {
            let y = (sl.y + sl.h / 2) as f32 + r.y as f32;
            let pen = Pen::new(0xFF80_8080, 1.0 * s);
            g.draw_line(
                &pen,
                (sl.x + r.x) as f32 + 4.0 * s,
                y,
                (sl.x + r.x + sl.w) as f32 - 8.0 * s,
                y,
            );
            let kx = sl.knob_x() + r.x as f32;
            let rad = 4.0 * s;
            fill_round_circle(g, 0xFF78_7878, kx - rad, y - rad, rad * 2.0);
        }

        // 颜色
        if let Some(cp) = self.color {
            let font = gfx::icon_font(15.0 * s);
            for j in 0..8 {
                let cell = Rect::new(
                    r.x + cp.x + j as i32 * cp.item_w,
                    r.y + cp.y,
                    cp.item_w,
                    cp.h,
                );
                if self.hover_kind == HoverKind::Color(j) {
                    let hr = cell.adjusted(0, (2.0 * s) as i32, 0, -((2.0 * s) as i32));
                    fill_round_rect(g, HOVER_BG, &hr, 6.0 * s);
                }
                let icon = if j == cp.selected {
                    IC_RADIO_ON
                } else {
                    IC_RADIO_OFF
                };
                let ch = char::from_u32(icon).unwrap_or(' ');
                g.draw_glyph_center(
                    &ch.to_string(),
                    &font,
                    COLORS[j],
                    cell.x + cell.w / 2,
                    cell.y + cell.h / 2,
                );
            }
        }
    }

    pub fn set_slider_by_x(&mut self, x: i32, origin: Point) {
        if let Some(sl) = self.slider.as_mut() {
            // 原版 StrokeCtrl::setPosByMouse 用 pos.x()（相对滑块控件自身）。
            // 这里 x 是相对遮罩的坐标，必须减掉子工具条位置和滑块在工具条内的偏移 sl.x，
            // 否则点在 A 处会算出 B 处的值（圆头只往那个方向挪一点）。
            let lx = (x - self.x - origin.x - sl.x) as f32;
            let s = scale();
            let span = (sl.w as f32 - 12.0 * s).max(1.0);
            // 与 knob_x() 严格互逆：knob = (val-min)/(max-min)*span + 1*s
            // 于是点哪里圆头就到哪里，拖动时圆头始终贴着光标。
            let t = (lx - 1.0 * s) / span;
            let val = sl.min as f32 + t * (sl.max - sl.min) as f32;
            sl.value = val.clamp(sl.min as f32, sl.max as f32).round() as i32;
        }
    }
}

fn fill_round_circle(g: &Graphics, color: u32, x: f32, y: f32, d: f32) {
    g.fill_ellipse(color, &RectF::new(x, y, d, d));
}

// ---------------------------------------------------------------- 提示气泡

static mut TOOLTIP_HWND: HWND = HWND(std::ptr::null_mut());
static mut TIP_TEXT: Option<String> = None;
/// 需要保持置顶的宿主窗口（遮罩层）
static mut TOPMOST_OWNER: HWND = HWND(std::ptr::null_mut());

pub fn set_topmost_owner(h: HWND) {
    unsafe {
        TOPMOST_OWNER = h;
    }
}

/// 把宿主窗口压回置顶组最前；若气泡正在显示，再把气泡压到宿主之上。
///
/// 顺序很重要：先抬宿主（压过其它程序的置顶窗口），再抬气泡（否则会被宿主盖住）。
/// 是否有别的可见置顶窗口压在我们上面（气泡除外）
pub fn overlay_is_covered() -> bool {
    unsafe {
        if TOPMOST_OWNER.0 == std::ptr::null_mut() {
            return false;
        }
        let mut h = GetWindow(TOPMOST_OWNER, GW_HWNDPREV);
        while let Ok(w) = h {
            if w.0.is_null() {
                break;
            }
            if w != TOOLTIP_HWND && IsWindowVisible(w).as_bool() {
                let ex = GetWindowLongPtrW(w, GWL_EXSTYLE);
                if ex & (WS_EX_TOPMOST.0 as isize) != 0 {
                    return true;
                }
            }
            h = GetWindow(w, GW_HWNDPREV);
        }
        false
    }
}

pub fn raise_owner() {
    unsafe {
        if TOPMOST_OWNER.0 != std::ptr::null_mut() {
            let _ = SetWindowPos(
                TOPMOST_OWNER,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
        let tip = TOOLTIP_HWND;
        if tip.0 != std::ptr::null_mut() && IsWindowVisible(tip).as_bool() {
            let _ = SetWindowPos(
                tip,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }
}

static mut TIP_BACK: Option<crate::win32::gdi::Bitmap> = None;
static mut TIP_VISIBLE: bool = false;

pub struct Tooltip;

impl Tooltip {
    fn ensure() -> HWND {
        unsafe {
            if TOOLTIP_HWND.0 != std::ptr::null_mut() {
                return TOOLTIP_HWND;
            }
            // 分层窗口：位置与像素由 UpdateLayeredWindow 一次原子提交。
            // 普通 popup 用 SetWindowPos 移动时会经历擦旧位置、画新位置两步，
            // DWM 会把中间帧合成出去，表现为拖滑块时气泡里的字闪烁。
            let h = Window::create(
                WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_TRANSPARENT
                    | WS_EX_LAYERED,
                WS_POPUP,
                windows::Win32::Foundation::RECT {
                    left: 0,
                    top: 0,
                    right: 10,
                    bottom: 10,
                },
                None,
                Box::new(TooltipWnd),
                windows::core::w!("tip"),
            );
            TOOLTIP_HWND = h;
            h
        }
    }

    pub fn show(text: &str, sx: i32, sy: i32) {
        if text.is_empty() {
            return;
        }
        let s = scale();
        Self::place(text, sx + (12.0 * s) as i32, sy + (16.0 * s) as i32);
    }

    pub fn show_at(text: &str, sx: i32, sy: i32) {
        if text.is_empty() {
            return;
        }
        Self::place(text, sx, sy);
    }

    /// 把文字画到离屏位图，再用 UpdateLayeredWindow 一次性提交位置和像素。
    fn place(text: &str, x: i32, y: i32) {
        let hwnd = Self::ensure();
        unsafe {
            let changed = (*std::ptr::addr_of!(TIP_TEXT)).as_deref() != Some(text);
            TIP_TEXT = Some(text.to_string());
            let s = scale();
            let font = gfx::text_font(12.0 * s, false, false);
            let (tw, th) = gfx::measure_text(text, &font, true);
            let wpx = (tw + 12.0 * s) as i32;
            let hpx = (th + 6.0 * s).max(16.0 * s) as i32;

            let resized = (*std::ptr::addr_of!(TIP_BACK))
                .as_ref()
                .map(|b| b.w != wpx || b.h != hpx)
                .unwrap_or(true);
            if resized {
                TIP_BACK = Some(crate::win32::gdi::Bitmap::new(wpx, hpx));
            }
            // 文字或尺寸没变就不重画位图（但位置仍会随光标更新）
            if changed || resized {
                let back = (*std::ptr::addr_of_mut!(TIP_BACK)).as_mut().unwrap();
                back.fill(0xFFFF_FFFF);
                {
                    let g = Graphics::from_bitmap(back);
                    let r = Rect::new(0, 0, wpx, hpx);
                    let pen = Pen::new(0xFFA0_A0A0, 1.0);
                    g.draw_rect_i(&pen, &r.adjusted(0, 0, -1, -1));
                    g.draw_text(
                        text,
                        &font,
                        0xFF00_0000,
                        &RectF::new(5.0, 1.0, wpx as f32 - 8.0, hpx as f32 - 2.0),
                        0,
                        1,
                        true,
                    );
                }
            }

            let mut size = SIZE { cx: wpx, cy: hpx };
            let mut pt = POINT { x, y };
            let mut src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let back = (*std::ptr::addr_of!(TIP_BACK)).as_ref().unwrap();
            let _ = UpdateLayeredWindow(
                hwnd,
                None,
                Some(&mut pt),
                Some(&mut size),
                Some(back.hdc),
                Some(&mut src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            if !TIP_VISIBLE {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                TIP_VISIBLE = true;
            }
        }
    }

    pub fn hide() {
        unsafe {
            if TOOLTIP_HWND.0 != std::ptr::null_mut() && TIP_VISIBLE {
                let _ = ShowWindow(TOOLTIP_HWND, SW_HIDE);
                TIP_VISIBLE = false;
            }
        }
    }
}

struct TooltipWnd;

impl Handler for TooltipWnd {
    fn proc(&mut self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        unsafe {
            match msg {
                WM_ERASEBKGND => LRESULT(1),
                WM_NCHITTEST => LRESULT(-1),
                // 分层窗口的内容由 UpdateLayeredWindow 提供，不在这里绘制
                WM_PAINT => LRESULT(0),
                _ => DefWindowProcW(hwnd, msg, wp, lp),
            }
        }
    }
}

pub fn tooltip_for(name: &str) {
    let text = t(lang(), name);
    if text.is_empty() {
        return;
    }
    let p = crate::win32::window::screen_cursor_pos();
    Tooltip::show(text, p.x, p.y);
}
