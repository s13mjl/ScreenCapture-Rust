//! 立即模式工具条（对应 Tool/ 目录）
//!
//! 原版每个按钮都是一个 QWidget（14 个窗口/控件）；
//! 这里把工具条整体直接画在遮罩层上，命中测试用矩形判断。
//! 主工具条只占一次绘制，无子窗口 → 拖动时不产生任何窗口管理开销。

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::app::{cmd, lang};
use crate::geom::{Point, Rect, RectF};
use crate::lang::t;
use crate::shapes::Kind;
use crate::win32::gfx::{self, Graphics, Path, Pen};
use crate::win32::window::scale;

// ---------------------------------------------------------------- 图标码位

/// 选择图标：取自内置 iconfont.ttf 中确实存在的码位（打勾 = 选中）。
/// 注意：该字体只有 26 个码位，随便填一个 Segoe 码位会渲染成空白。
pub const IC_SELECT: u32 = 0xe721;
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
        // 选择工具（state 11）：切到选择模式后才能拖动/编辑已有笔画。
        // variant 只是占位，该状态不会新建任何图形。
        ToolItem::check("select", IC_SELECT, 11, Kind::Line),
        ToolItem::check("rect", IC_RECT, 3, Kind::Rect),
        ToolItem::check("ellipse", IC_ELLIPSE, 4, Kind::Ellipse),
        ToolItem::check("arrow", IC_ARROW, 5, Kind::Arrow),
        ToolItem::check("number", IC_NUMBER, 6, Kind::Number),
        ToolItem::check("line", IC_LINE, 7, Kind::Line),
        ToolItem::check("text", IC_TEXT, 8, Kind::Text),
        ToolItem::check("mosaic", IC_MOSAIC, 9, Kind::MosaicRect),
        ToolItem::check("eraser", IC_ERASER, 10, Kind::EraserLine),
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
        "select" => ToolItem::check("select", IC_SELECT, 11, Kind::Line),
        "rect" => ToolItem::check("rect", IC_RECT, 3, Kind::Rect),
        "ellipse" => ToolItem::check("ellipse", IC_ELLIPSE, 4, Kind::Ellipse),
        "arrow" => ToolItem::check("arrow", IC_ARROW, 5, Kind::Arrow),
        "number" => ToolItem::check("number", IC_NUMBER, 6, Kind::Number),
        "line" => ToolItem::check("line", IC_LINE, 7, Kind::Line),
        "text" => ToolItem::check("text", IC_TEXT, 8, Kind::Text),
        "mosaic" => ToolItem::check("mosaic", IC_MOSAIC, 9, Kind::MosaicRect),
        "eraser" => ToolItem::check("eraser", IC_ERASER, 10, Kind::EraserLine),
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
            // 分割线位置：绘图工具组 | undo/redo | 其余动作。
            // 新增了"选择"工具后所有索引后移 1，这里同步调整（9/11）。
            splitters.push(9);
            splitters.push(11);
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
            // 老配置里可能没有 "select"，自动补到最前，保证"选择模式"始终可达
            if !items.iter().any(|i| i.name == "select") {
                items.insert(0, ToolItem::check("select", IC_SELECT, 11, Kind::Line));
                for sp in splitters.iter_mut() {
                    *sp += 1;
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
            // 与普通截图工具条一致：画蓝色细边框（原版 WinLong 是无边框，
            // 但与其它工具条外观统一更清晰，用户要求加边框）
            plain: false,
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
    /// 子栏是否被翻到主栏上方显示（全屏/选区贴底时，避免子栏落到屏幕外）
    pub above: bool,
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
                    name: "eraserObject",
                    icon: IC_ERASER,
                    kind: ItemKind::Check,
                    state: 0,
                    checked: false, // 默认普通橡皮擦；勾选后才是笔画橡皮擦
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
            above: false,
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
            SubKind::Eraser => Kind::EraserLine,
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
        if !self.above {
            p.add_line(x + 0.5, y + 5.0 * s, tx - tri, y + 5.0 * s);
            p.add_line(tx - tri, y + 5.0 * s, tx, y);
            p.add_line(tx, y, tx + tri, y + 5.0 * s);
            p.add_line(tx + tri, y + 5.0 * s, x + w - 0.5, y + 5.0 * s);
            p.add_line(x + w - 0.5, y + 5.0 * s, x + w - 0.5, y + h - 4.0);
            p.add_line(x + w - 0.5, y + h - 4.0, x + 0.5, y + h - 4.0);
        } else {
            // 子栏在主栏上方：三角翻到底边，朝下指向主栏
            let ty = y + h - 5.0 * s;
            p.add_line(x + 0.5, y + 4.0, x + w - 0.5, y + 4.0); // 顶边
            p.add_line(x + w - 0.5, y + 4.0, x + w - 0.5, ty);   // 右边
            p.add_line(x + w - 0.5, ty, tx + tri, ty);           // 底边右段
            p.add_line(tx + tri, ty, tx, y + h);                 // 三角向下
            p.add_line(tx, y + h, tx - tri, ty);                 // 三角向下（回）
            p.add_line(tx - tri, ty, x + 0.5, ty);               // 底边左段
        }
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

static mut TOPMOST_OWNER: HWND = HWND(std::ptr::null_mut());

pub fn set_topmost_owner(h: HWND) {
    unsafe {
        TOPMOST_OWNER = h;
    }
}

/// 是否有别的可见置顶窗口压在我们上面
pub fn overlay_is_covered() -> bool {
    unsafe {
        if TOPMOST_OWNER.0 == std::ptr::null_mut() || crate::app::modal_dialog_open() {
            return false;
        }
        let mut h = GetWindow(TOPMOST_OWNER, GW_HWNDPREV);
        while let Ok(w) = h {
            if w.0.is_null() {
                break;
            }
            // 文本编辑框是自己人（置顶的透明 EDIT）：不能把它当成"别的窗口盖住了"，
            // 否则 raise_owner 会把遮罩重新提到它上面，鼠标就点不到编辑框
            // （表现为无法用鼠标选中文本 / 调整插入光标）。
            if w != crate::textedit::editor_hwnd() && IsWindowVisible(w).as_bool() {
                // 本进程自己的窗口（保存对话框、长截图工具条/预览等）压在遮罩上是正常的，
                // 不能把全屏遮罩抬到它们上面。
                let mut pid = 0u32;
                GetWindowThreadProcessId(w, Some(&mut pid));
                if pid == std::process::id() {
                    h = GetWindow(w, GW_HWNDPREV);
                    continue;
                }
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

/// 把宿主窗口重新插回置顶组最前（仅在确实被盖住时调用）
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
    }
}

static mut TIP_TEXT: Option<String> = None;
static mut TIP_RECT: Rect = Rect::ZERO;

pub struct Tooltip;

impl Tooltip {
    fn tip_size(text: &str) -> (i32, i32) {
        let s = scale();
        let font = gfx::text_font(12.0 * s, false, false);
        let (tw, th) = gfx::measure_text(text, &font, true);
        ((tw + 12.0 * s) as i32, (th + 6.0 * s).max(16.0 * s) as i32)
    }

    fn set(text: &str, x: i32, y: i32) -> Rect {
        unsafe {
            let old = TIP_RECT;
            let same = (*std::ptr::addr_of!(TIP_TEXT)).as_deref() == Some(text)
                && !old.is_empty()
                && old.x == x
                && old.y == y;
            if same {
                return Rect::ZERO;
            }
            let (w, h) = Self::tip_size(text);
            *std::ptr::addr_of_mut!(TIP_TEXT) = Some(text.to_string());
            *std::ptr::addr_of_mut!(TIP_RECT) = Rect::new(x, y, w, h);
            // 返回旧位置与新位置的并集（外扩 2px 供描边使用）
            if old.is_empty() {
                (*std::ptr::addr_of!(TIP_RECT)).adjusted(-2, -2, 2, 2)
            } else {
                old.union(&(*std::ptr::addr_of!(TIP_RECT)))
                    .adjusted(-2, -2, 2, 2)
            }
        }
    }

    pub fn show(text: &str, sx: i32, sy: i32) -> Rect {
        if text.is_empty() {
            return Self::hide();
        }
        let s = scale();
        Self::set(text, sx + (12.0 * s) as i32, sy + (16.0 * s) as i32)
    }

    /// 把提示框限制在给定的**屏幕矩形**内（TIP_RECT 是屏幕坐标）。
    pub fn clamp_within_screen(l: i32, t: i32, r: i32, b: i32) {
        unsafe {
            let rr = *std::ptr::addr_of!(TIP_RECT);
            if rr.is_empty() {
                return;
            }
            let mut nr = rr;
            if nr.x + nr.w > r {
                nr.x = (r - nr.w).max(l);
            }
            if nr.y + nr.h > b {
                nr.y = (b - nr.h).max(t);
            }
            *std::ptr::addr_of_mut!(TIP_RECT) = nr;
        }
    }

    /// 把提示框限制在窗口内：鼠标靠近右/下边缘时，提示会伸出窗口被裁掉。
    pub fn clamp_within(w: i32, h: i32) {
        unsafe {
            let r = *std::ptr::addr_of!(TIP_RECT);
            if r.is_empty() {
                return;
            }
            let mut nr = r;
            if nr.x + nr.w > w {
                nr.x = (w - nr.w).max(0);
            }
            if nr.y + nr.h > h {
                nr.y = (h - nr.h).max(0);
            }
            *std::ptr::addr_of_mut!(TIP_RECT) = nr;
        }
    }

    pub fn show_at(text: &str, sx: i32, sy: i32) -> Rect {
        if text.is_empty() {
            return Self::hide();
        }
        Self::set(text, sx, sy)
    }

    pub fn hide() -> Rect {
        unsafe {
            let old = TIP_RECT;
            if old.is_empty() {
                return Rect::ZERO;
            }
            *std::ptr::addr_of_mut!(TIP_TEXT) = None;
            *std::ptr::addr_of_mut!(TIP_RECT) = Rect::ZERO;
            old.adjusted(-2, -2, 2, 2)
        }
    }

    /// 把气泡画进宿主窗口的后缓冲；ox/oy 是宿主窗口的屏幕原点。
    /// 与工具条/放大镜共用同一块后缓冲，因此不存在跨窗口合成的中间帧。
    pub fn paint(g: &Graphics, ox: i32, oy: i32) {
        unsafe {
            let text = match (*std::ptr::addr_of!(TIP_TEXT)).as_deref() {
                Some(t) if !t.is_empty() => t,
                _ => return,
            };
            let r = (*std::ptr::addr_of!(TIP_RECT)).translated(-ox, -oy);
            if r.is_empty() {
                return;
            }
            g.fill_rect(0xFFFF_FFFF, &r);
            let pen = Pen::new(0xFFA0_A0A0, 1.0);
            g.draw_rect_i(&pen, &r.adjusted(0, 0, -1, -1));
            let s = scale();
            let font = gfx::text_font(12.0 * s, false, false);
            g.draw_text(
                text,
                &font,
                0xFF00_0000,
                &RectF::new(
                    r.x as f32 + 5.0,
                    r.y as f32 + 1.0,
                    r.w as f32 - 8.0,
                    r.h as f32 - 2.0,
                ),
                0,
                1,
                true,
            );
        }
    }
}

pub fn tooltip_for(name: &str) -> Rect {
    let text = t(lang(), name);
    if text.is_empty() {
        return Tooltip::hide();
    }
    let p = crate::win32::window::screen_cursor_pos();
    Tooltip::show(text, p.x, p.y)
}

#[cfg(test)]
mod icon_probe {
    use crate::geom::{Rect, RectF};
    use crate::win32::gdi::Bitmap;
    use crate::win32::gfx;

    /// 临时诊断：把 iconfont 里未使用的码位渲染成一张 PNG，便于人工挑选"选择"图标。
    /// 用 SC_ICON_PROBE=路径 环境变量触发。
    #[test]
    fn render_icon_candidates() {
        let Ok(path) = std::env::var("SC_ICON_PROBE") else {
            return;
        };
        gfx::startup();
        let mut bmp = Bitmap::new(1100, 160);
        bmp.fill(0xFFFF_FFFF);
        let g = gfx::Graphics::from_bitmap(&bmp);
        let f = gfx::icon_font(48.0);
        let codes: [u32; 10] = [
            0xE60A, 0xE61D, 0xE62F, 0xE682, 0xE721, 0xE87D, 0xE603, 0xE604, 0xE6EC, 0xE8E8,
        ];
        for (i, &c) in codes.iter().enumerate() {
            let ch = char::from_u32(c).unwrap_or('?');
            let x = (i as i32) * 108 + 14;
            let rf = RectF::new(x as f32, 10.0, 80.0, 120.0);
            g.draw_text(&ch.to_string(), &f, 0xFF00_0000, &rf, 1, 1, true);
        }
        drop(g);
        let _ = crate::win32::gdi::save_png(&path, &bmp, 100);
    }
}

// ---------------------------------------------------------------- 子工具条状态记忆

/// 子工具条选项快照：切到别的工具再切回来时，恢复上次的勾选/粗细/颜色
/// （填充矩形/椭圆、粗体/斜体、笔画橡皮擦 等）。
#[derive(Clone, Default)]
pub struct SubBarState {
    pub checks: Vec<(&'static str, bool)>,
    pub slider: Option<i32>,
    pub color: Option<usize>,
}

impl SubBar {
    pub fn snapshot(&self) -> SubBarState {
        SubBarState {
            checks: self.checks.iter().map(|c| (c.name, c.checked)).collect(),
            slider: self.slider.map(|s| s.value),
            color: self.color.map(|c| c.selected),
        }
    }

    pub fn apply_snapshot(&mut self, st: &SubBarState) {
        for c in self.checks.iter_mut() {
            if let Some((_, v)) = st.checks.iter().find(|(n, _)| *n == c.name) {
                c.checked = *v;
            }
        }
        if let Some(sl) = self.slider.as_mut() {
            if let Some(v) = st.slider {
                sl.value = v.clamp(sl.min, sl.max);
            }
        }
        if let Some(cp) = self.color.as_mut() {
            if let Some(v) = st.color {
                cp.selected = v.min(7);
            }
        }
    }
}
