//! 渲染自检：在一张干净画布上逐个绘制各类元素，用于核对几何/颜色/描边。
//! 通过环境变量 `SC_RENDER_TEST=<目录>` 触发，正常使用不加载。

use crate::canvas::Canvas;
use crate::geom::{Rect, RectF};
use crate::shapes::{Kind, Shape, Style, ST_READY};
use crate::win32::gdi::{self, Bitmap};
use crate::win32::gfx::{self, Graphics, Pen};

const W: i32 = 820;
const H: i32 = 560;

fn style(color: u32, stroke: f32, fill: bool) -> Style {
    Style {
        fill,
        color,
        stroke,
        bold: false,
        italic: false,
        transparent: false,
    }
}

pub fn run(dir: &str) {
    let red = gfx::color_from_hex("#CF1322");
    let blue = gfx::color_from_hex("#0958D9");
    let green = gfx::color_from_hex("#389E0D");

    // 浅灰背景 + 50px 网格，便于判断坐标与尺寸
    let mut bg = Bitmap::new(W, H);
    bg.fill(gfx::rgb(247, 247, 245));
    {
        let g = Graphics::from_bitmap(&bg);
        let grid = Pen::new(gfx::rgb(224, 224, 220), 1.0);
        let mut x = 0;
        while x < W {
            g.draw_line(&grid, x as f32, 0.0, x as f32, H as f32);
            x += 50;
        }
        let mut y = 0;
        while y < H {
            g.draw_line(&grid, 0.0, y as f32, W as f32, y as f32);
            y += 50;
        }
        // 四个角标记
        let mark = Pen::new(gfx::rgb(150, 150, 150), 2.0);
        g.draw_line(&mark, 0.0, 0.0, 20.0, 0.0);
        g.draw_line(&mark, 0.0, 0.0, 0.0, 20.0);
        g.draw_line(&mark, (W - 20) as f32, (H - 1) as f32, (W - 1) as f32, (H - 1) as f32);
        g.draw_line(&mark, (W - 1) as f32, (H - 21) as f32, (W - 1) as f32, (H - 1) as f32);
    }

    let mut canvas = Canvas::new(bg);

    // ---- 通过真实鼠标路径绘制（覆盖状态机）
    let draw = |c: &mut Canvas, kind: Kind, st: Style, x1: i32, y1: i32, x2: i32, y2: i32| {
        c.on_mouse_press(x1 as f32, y1 as f32, false, Some(kind), st);
        c.on_mouse_drag((x1 + x2) as f32 / 2.0, (y1 + y2) as f32 / 2.0, false);
        c.on_mouse_drag(x2 as f32, y2 as f32, false);
        c.on_mouse_release();
    };

    // 1) 描边矩形 / 填充矩形
    draw(&mut canvas, Kind::Rect, style(red, 2.0, false), 40, 40, 240, 140);
    draw(&mut canvas, Kind::Rect, style(red, 2.0, true), 280, 40, 440, 140);

    // 2) 描边椭圆 / 填充椭圆
    draw(&mut canvas, Kind::Ellipse, style(blue, 3.0, false), 40, 180, 240, 300);
    draw(&mut canvas, Kind::Ellipse, style(blue, 3.0, true), 280, 180, 440, 300);

    // 3) 箭头：填充与描边
    draw(&mut canvas, Kind::Arrow, style(green, 26.0, true), 480, 60, 760, 150);
    draw(&mut canvas, Kind::Arrow, style(red, 18.0, false), 480, 180, 700, 300);

    // 4) 折线（自由曲线）
    canvas.on_mouse_press(40.0, 340.0, false, Some(Kind::Line), style(blue, 6.0, false));
    for i in 1..40 {
        let x = 40.0 + i as f32 * 5.0;
        let y = 380.0 + (i as f32 * 0.4).sin() * 30.0;
        canvas.on_mouse_drag(x, y, false);
    }
    canvas.on_mouse_release();

    // 5) 直线（Shift）
    canvas.on_mouse_press(260.0, 340.0, true, Some(Kind::Line), style(red, 4.0, false));
    canvas.on_mouse_drag(320.0, 380.0, true);
    canvas.on_mouse_drag(440.0, 420.0, true);
    canvas.on_mouse_release();

    // 6) 矩形马赛克
    draw(&mut canvas, Kind::MosaicRect, style(red, 26.0, true), 480, 330, 760, 440);

    // 7) 矩形橡皮擦（擦掉第一个矩形右下角一段）
    draw(&mut canvas, Kind::EraserRect, style(red, 12.0, true), 190, 100, 260, 160);

    // 8) 标号：四个朝向
    for (i, angle) in [270.0f32, 0.0, 90.0, 180.0].iter().enumerate() {
        let mut s = Shape::new(Kind::Number, style(red, 22.0, true));
        let cx = 90.0 + i as f32 * 100.0;
        let cy = 480.0;
        s.mouse_press(cx, cy, false);
        s.mouse_release();
        s.angle = *angle;
        canvas.push_shape(s);
    }

    // 9) 文本
    let mut t = Shape::new(
        Kind::Text,
        Style {
            fill: false,
            color: gfx::color_from_hex("#000000"),
            stroke: 20.0,
            bold: true,
            italic: false,
            transparent: false,
        },
    );
    t.container = Rect::new(460, 460, 300, 40);
    t.text = "文本 Text 123".to_string();
    t.state = ST_READY;
    canvas.push_shape(t);

    // 导出
    let img = canvas.target_image(&Rect::new(0, 0, W, H));
    let _ = gdi::save_png(&format!("{}/render.png", dir), &img, 6);
    // 2 倍放大版，便于肉眼看细节
    let big = gdi::scale_bitmap(&img, W * 2, H * 2);
    let _ = gdi::save_png(&format!("{}/render_2x.png", dir), &big, 6);
    let _ = RectF::ZERO;
    let _ = gfx::argb(0, 0, 0, 0);
}
