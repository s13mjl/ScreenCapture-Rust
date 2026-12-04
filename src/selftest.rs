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


// ---------------------------------------------------------------- 长截图端到端

/// 长截图端到端测试：构造虚拟滚动页面(固定侧栏+吸顶栏+滚动内容)，
/// 按真实滚动量裁出帧序列，喂给 stitch_frame，逐像素校验结果图。
/// 通过环境变量 SC_LONGCAP_TEST=<输出目录> 触发。
pub fn longcap_e2e(dir: &str) {
    use crate::longcap::stitch_frame;
    use crate::win32::gdi::Bitmap;

    const W: usize = 480;
    const H: usize = 720;
    const TOTAL: usize = 9000;
    const SIDE: usize = 80; // 左侧固定侧栏宽度
    const TOP: usize = 100; // 顶部吸顶栏高度

    let tex = |r: usize, c: usize| -> u32 {
        let mut x = (r as u32).wrapping_mul(0x9E37_79B1)
            ^ (c as u32).wrapping_mul(0x85EB_CA77);
        x ^= x >> 15;
        x = x.wrapping_mul(0x2545_F491);
        x ^= x >> 13;
        // 大部分接近白底(文档页)，少量深色(文字/图片)
        let v = if (x >> 16) & 0xFF < 30 { (x >> 8) & 0x7F } else { 240 + (x & 0x0F) };
        0xFF00_0000 | (v << 16) | (v << 8) | v
    };

    // 内容页：TOTAL 行
    let mut page = vec![0u32; W * TOTAL];
    for r in 0..TOTAL {
        for c in 0..W {
            page[r * W + c] = tex(r, c);
        }
    }
    // 固定侧栏（只依赖屏幕行）与吸顶栏
    let mut side = vec![0u32; SIDE * H];
    for r in 0..H {
        for c in 0..SIDE {
            side[r * SIDE + c] = 0xFF00_0000 | 0x00D0D0D0;
        }
    }
    let mut topbar = vec![0u32; W * TOP];
    for r in 0..TOP {
        for c in 0..W {
            topbar[r * W + c] = 0xFF00_0000 | 0x00303030;
        }
    }
    let frame = |scroll: usize| -> Vec<u32> {
        let mut f = vec![0u32; W * H];
        for r in 0..H {
            for c in 0..W {
                f[r * W + c] = if r < TOP {
                    topbar[r * W + c]
                } else if c < SIDE {
                    side[r * SIDE + c]
                } else {
                    let pr = scroll + r;
                    if pr < TOTAL { page[pr * W + c] } else { 0xFF00_0000 }
                };
            }
        }
        f
    };

    // 结果缓冲 + 首帧
    const CAP: usize = 8192;
    let mut result = vec![0u32; W * CAP];
    let first = frame(0);
    result[..W * H].copy_from_slice(&first);
    let mut rh = H;

    // 真实滚动序列（含小步、大步、连续同向）
    let steps: [usize; 12] = [37, 96, 150, 42, 210, 88, 260, 55, 120, 170, 240, 60];
    let mut prev = first;
    let mut scroll = 0usize;
    let mut accepted = 0usize;
    let mut rejected = 0usize;
    let mut log = String::new();
    for (i, &d) in steps.iter().enumerate() {
        scroll += d;
        if scroll + H >= TOTAL {
            break;
        }
        let cur = frame(scroll);
        let added = stitch_frame(&prev, &cur, W, H, &mut result, W, rh, 600);
        log.push_str(&format!(
            "step{i}: 期望滚动={d} 实际追加={added} result_h={} -> {}
",
            rh,
            rh + added
        ));
        if added == 0 {
            rejected += 1;
        } else {
            accepted += 1;
            rh += added;
        }
        prev = cur;
    }

    // 校验：滚动列内容必须与原始页面逐像素一致
    let mut mismatch = 0usize;
    let mut first_bad: Option<(usize, usize)> = None;
    // 只校验"内容区行"(跳过顶部吸顶栏，那一段本来就是 topbar 内容)
    for r in TOP..rh {
        for c in SIDE..W {
            if result[r * W + c] != page[r * W + c] {
                mismatch += 1;
                if first_bad.is_none() {
                    first_bad = Some((r, c));
                }
            }
        }
    }

    // 固定列检查：追加区(>=H)的固定列应当是单一背景色(不重复侧栏内容)
    let mut fixed_col_repeat = 0usize;
    for r in H..rh {
        for c in 0..SIDE {
            if result[r * W + c] != result[H * W + c] {
                fixed_col_repeat += 1;
            }
        }
    }

    let expected_h = H + steps.iter().take(accepted + rejected).sum::<usize>();
    let mut report = String::new();
    report.push_str(&format!("长截图端到端测试
"));
    report.push_str(&format!("帧: {W}x{H}, 页面高={TOTAL}, 侧栏={SIDE}, 吸顶={TOP}
"));
    report.push_str(&format!("接受帧={accepted} 拒绝帧={rejected}
"));
    report.push_str(&format!("结果有效高度={rh} (期望约 {expected_h})
"));
    report.push_str(&format!(
        "滚动列像素不匹配数={mismatch} 首个不匹配={:?}
",
        first_bad
    ));
    report.push_str(&format!("追加区固定列与首行不一致数={fixed_col_repeat}
"));
    report.push_str(&log);

    // 导出结果图，便于人工目视
    let out_h = rh.min(CAP);
    let mut bmp = Bitmap::new(W as i32, out_h as i32);
    bmp.pixels_mut().copy_from_slice(&result[..W * out_h]);
    let png = format!("{dir}/longcap_result.png");
    let _ = crate::win32::gdi::save_png(&png, &bmp, 8);

    let txt = format!("{dir}/longcap_report.txt");
    let _ = std::fs::write(&txt, &report);
    println!("{report}");
    println!("结果图: {png}");
    println!("报告: {txt}");

    // ---- 附加场景 ----
    let mut extra_report = String::from("
=== 附加场景 ===
");

    // 场景B：小滚动量（触控板精细滚动 1~13px）
    {
        let steps = [1usize, 2, 3, 5, 8, 13, 1, 2];
        let mut res2 = vec![0u32; W * CAP];
        let f0 = frame(0);
        res2[..W * H].copy_from_slice(&f0);
        let mut h2 = H;
        let mut prev = f0;
        let mut sc = 0usize;
        let mut bad = 0usize;
        for &d in steps.iter() {
            sc += d;
            let cur = frame(sc);
            let added = stitch_frame(&prev, &cur, W, H, &mut res2, W, h2, 600);
            if added != d { bad += 1; }
            h2 += added;
            prev = cur;
        }
        let mut mm = 0usize;
        for r in TOP..h2 {
            for c in SIDE..W {
                if res2[r * W + c] != page[r * W + c] { mm += 1; }
            }
        }
        extra_report.push_str(&format!(
            "B 小滚动(1~13px): 位移偏差帧={bad} 像素不匹配={mm} 高度={h2}
"
        ));
    }

    // 场景C：滚到底部静止（内容不再变化，只让一个像素闪）
    {
        let base = frame(1000);
        let mut cur = base.clone();
        let mut res3 = vec![0u32; W * CAP];
        res3[..W * H].copy_from_slice(&base);
        cur[5 * W + 200] ^= 0x0000_FF00;
        let added = stitch_frame(&base, &cur, W, H, &mut res3, W, H, 600);
        extra_report.push_str(&format!(
            "C 底部静止: 追加行数={added} (期望0)
"
        ));
    }

    // 场景D：吸顶栏含动态时钟（固定区里有变化像素）
    {
        let mut wall_top = topbar.clone();
        let f_a = {
            let mut f = frame(0);
            f[..W * TOP].copy_from_slice(&wall_top);
            f
        };
        // 时钟变化
        wall_top[10 * W + 30] ^= 0x0000_00FF;
        wall_top[10 * W + 31] ^= 0x0000_00FF;
        let f_b = {
            let mut f = frame(120);
            f[..W * TOP].copy_from_slice(&wall_top);
            f
        };
        let mut res4 = vec![0u32; W * CAP];
        res4[..W * H].copy_from_slice(&f_a);
        let added = stitch_frame(&f_a, &f_b, W, H, &mut res4, W, H, 600);
        extra_report.push_str(&format!(
            "D 吸顶栏动态时钟: 追加行数={added} (期望120)
"
        ));
    }

    // 场景F：超高吸顶栏（固定区 > 半屏）+ 底部滚动。
    // 真实浏览器实测发现：400px 固定头部时行变化全在屏幕底部，
    // 采样行若按纹理强度挑会落在最下方 -> last_row≈h-2 -> limit 只剩 1~2px
    // -> 真实滚动 180px 完全检不出（差异率 8% 却返回位移 0）。
    // 修复后按位置优先选采样行，本场景必须能检出。
    {
        let sticky = 400usize; // 固定头部高度（超过 h/2=360）
        let dd = 180usize;
        let fr = |top: usize| -> Vec<u32> {
            let mut f = vec![0u32; W * H];
            for r in 0..H {
                for c in 0..W {
                    f[r * W + c] = if r < sticky {
                        // 固定头部：每帧完全相同（模拟渐变 banner）
                        0xFF00_0000 | (((c as u32) * 2 + 40) << 16)
                    } else {
                        page[(top + r) * W + c]
                    };
                }
            }
            f
        };
        let a = fr(0);
        let b = fr(dd);
        let got = crate::longcap::wechat_get_offset(&a, &b, W, H, 600);
        extra_report.push_str(&format!(
            "F 超高吸顶栏(400px固定)+滚动180: 检出位移={got} (期望{dd})
"
        ));
        // 再验证拼接内容正确
        let mut res = vec![0u32; W * CAP];
        res[..W * H].copy_from_slice(&a);
        let added = stitch_frame(&a, &b, W, H, &mut res, W, H, 600);
        let mut mm = 0usize;
        for r in sticky..(H + added).min(H + dd) {
            for c in 0..W {
                if res[r * W + c] != page[r * W + c] { mm += 1; }
            }
        }
        extra_report.push_str(&format!(
            "  stitch 追加={added} 内容不匹配={mm}
"
        ));
    }

    // 场景G：常见网页布局 —— 100px 吸顶导航 + 长内容滚动（最典型的真实场景）
    {
        let nav = 100usize;
        let steps = [60usize, 120, 200, 80];
        let fr = |top: usize| -> Vec<u32> {
            let mut f = vec![0u32; W * H];
            for r in 0..H {
                for c in 0..W {
                    f[r * W + c] = if r < nav {
                        0xFF00_0000 | 0x00202020 // 固定导航条（纯色）
                    } else {
                        page[(top + r) * W + c]
                    };
                }
            }
            f
        };
        let mut res = vec![0u32; W * CAP];
        let f0 = fr(0);
        res[..W * H].copy_from_slice(&f0);
        let mut rh = H;
        let mut prev = f0;
        let mut scroll = 0usize;
        let mut bad = 0usize;
        for &d in steps.iter() {
            scroll += d;
            let cur = fr(scroll);
            let added = stitch_frame(&prev, &cur, W, H, &mut res, W, rh, 600);
            if added != d { bad += 1; }
            rh += added;
            prev = cur;
        }
        // 内容校验（跳过固定导航区）
        let mut mm = 0usize;
        for r in nav..rh {
            if r >= page.len() / W { break; }
            for c in 0..W {
                if res[r * W + c] != page[r * W + c] { mm += 1; }
            }
        }
        extra_report.push_str(&format!(
            "G 常见网页(100px吸顶导航)+滚动60/120/200/80: 位移偏差帧={bad} 内容不匹配={mm} 高度={rh}
"
        ));
    }

    // 场景H：左侧 200px 固定侧栏 + 右侧滚动（文档站/管理后台的典型布局）。
    // 这直接考验逐列固定判定：侧栏必须只出现一次，右侧内容必须连续。
    {
        let side = 200usize;
        let dd = 150usize;
        let fr = |top: usize| -> Vec<u32> {
            let mut f = vec![0u32; W * H];
            for r in 0..H {
                for c in 0..W {
                    f[r * W + c] = if c < side {
                        // 固定侧栏：每帧完全相同，且有明显纹理（模拟菜单项）
                        if r % 40 < 20 {
                            0xFF00_0000 | 0x00D8D8DC
                        } else {
                            0xFF00_0000 | 0x00B0B4BA
                        }
                    } else {
                        page[(top + r) * W + c]
                    }
                }
            }
            f
        };
        let a = fr(0);
        let b = fr(dd);
        let got = crate::longcap::wechat_get_offset(&a, &b, W, H, 600);
        let mut res = vec![0u32; W * CAP];
        res[..W * H].copy_from_slice(&a);
        let added = stitch_frame(&a, &b, W, H, &mut res, W, H, 600);
        // 右侧内容连续性校验
        let mut mm = 0usize;
        for r in 0..(H + added) {
            if r >= page.len() / W { break; }
            for c in side..W {
                if res[r * W + c] != page[r * W + c] { mm += 1; }
            }
        }
        // 侧栏重复校验：追加区的侧栏应当被填成背景（不是又一排菜单）
        let mut side_dup = 0usize;
        for r in H..(H + added) {
            for c in 0..side {
                if res[r * W + c] != res[H * W + c] { side_dup += 1; }
            }
        }
        extra_report.push_str(&format!(
            "H 左固定侧栏200px+滚动150: 位移={got}(期望{dd}) 追加={added} 右侧不匹配={mm} 侧栏重复={side_dup}
"
        ));
    }

    // 场景I：深色主题页面（背景深色、文字浅色）。很多开发者/夜间模式页面如此。
    {
        let dd = 150usize;
        // 注意：不能用 r % 30 这类周期结构 —— 滚动量若正好是周期的整数倍，
        // 两帧内容会完全相同，任何算法都检不出（这不是产品缺陷）。
        let page_dark = |r: usize, c: usize| -> u32 {
            let mut x = (r as u32).wrapping_mul(0x9E37_79B1)
                ^ (c as u32).wrapping_mul(0x85EB_CA77);
            x ^= x >> 15;
            x = x.wrapping_mul(0x2545_F491);
            x ^= x >> 13;
            // 约 25% 像素是浅色"文字"，其余深色背景
            if (x >> 24) < 64 { 0xFFE0_E0E0 } else { 0xFF1E_1E1E }
        };
        let fr = |top: usize| -> Vec<u32> {
            (0..H)
                .flat_map(|r| (0..W).map(move |c| page_dark(top + r, c)).collect::<Vec<_>>())
                .collect()
        };
        let a = fr(0);
        let b = fr(dd);
        let got = crate::longcap::wechat_get_offset(&a, &b, W, H, 600);
        let mut res = vec![0u32; W * CAP];
        res[..W * H].copy_from_slice(&a);
        let added = stitch_frame(&a, &b, W, H, &mut res, W, H, 600);
        let mut mm = 0usize;
        for r in 0..(H + added).min(H + dd) {
            for c in 0..W {
                if res[r * W + c] != page_dark(r, c) { mm += 1; }
            }
        }
        extra_report.push_str(&format!(
            "I 深色主题+滚动150: 位移={got}(期望{dd}) 追加={added} 不匹配={mm}
"
        ));
    }

    // 场景J：快速大滚动（一次滚 800px，超出 max_shift=600 的可检出范围）。
    // 必须拒帧（返回 0），绝不能返回一个错误的位移把内容拼错。
    {
        let fr = |top: usize| -> Vec<u32> {
            let mut v = Vec::with_capacity(W * H);
            for r in 0..H {
                let base = (top + r) * W;
                v.extend_from_slice(&page[base..base + W]);
            }
            v
        };
        let a = fr(0);
        let b = fr(800);
        let got = crate::longcap::wechat_get_offset(&a, &b, W, H, 600);
        extra_report.push_str(&format!(
            "J 快速大滚动800px(超范围): 位移={got} (期望0=拒帧，绝不能拼错)
"
        ));
    }

    // 场景K：列表型页面（每行结构相似：序号 + 标题 + 副标题 + 数值），
    // 这是电商列表/搜索结果/表格的典型形态 —— 结构相似但内容不同。
    // 用来检验"匹配唯一性检查"是否过严（会不会把这类真实页面误拒）。
    {
        let dd = 150usize;
        let tex = |r: usize, c: usize| -> u32 {
            let mut x = (r as u32).wrapping_mul(0x9E37_79B1)
                ^ (c as u32).wrapping_mul(0x85EB_CA77);
            x ^= x >> 15;
            x = x.wrapping_mul(0x2545_F491);
            x ^= x >> 13;
            0xFF00_0000 | (x & 0x00FF_FFFF)
        };
        // 每行：左 60px 序号块、中间标题区、右 80px 数值块，行高固定 24px
        // 注意：行内位置必须用"页面绝对行号"，不能用屏幕行号 ——
        // 用屏幕行号会把分隔线钉死在屏幕上（不随内容滚动），
        // 那样测的就不是真实滚动，会得出错误结论。
        let item = |r: usize, c: usize| -> u32 {
            let row = r / 24;
            let inrow = r % 24;
            if c < 60 {
                0xFF20_40A0 // 序号块底色
            } else if c >= W - 80 {
                0xFFE8_F4E8 // 数值块底色
            } else if inrow < 3 {
                0xFFFF_FFFF // 行间分隔线
            } else {
                // 标题区：随行号变化的类文字纹理
                tex(row, c)
            }
        };
        let fr = |top: usize| -> Vec<u32> {
            (0..H)
                .flat_map(|r| (0..W).map(move |c| item(top + r, c)).collect::<Vec<_>>())
                .collect()
        };
        let a = fr(0);
        let b = fr(dd);
        let got = crate::longcap::wechat_get_offset(&a, &b, W, H, 600);
        let mut res = vec![0u32; W * CAP];
        res[..W * H].copy_from_slice(&a);
        let added = stitch_frame(&a, &b, W, H, &mut res, W, H, 600);
        let mut mm = 0usize;
        for r in 0..(H + added).min(H + dd) {
            for c in 0..W {
                if res[r * W + c] != item(r, c) { mm += 1; }
            }
        }
        extra_report.push_str(&format!(
            "K 列表型页面(每行结构相似)+滚动150: 位移={got}(期望{dd}) 追加={added} 不匹配={mm}
"
        ));
    }

    // 场景E：重复纹理（每行完全相同，位移不可判定；只要求不崩、不追加垃圾）
    {
        let flat = vec![0xFF00_8080u32; W * H];
        let mut res5 = vec![0u32; W * CAP];
        res5[..W * H].copy_from_slice(&flat);
        let added = stitch_frame(&flat, &flat, W, H, &mut res5, W, H, 600);
        extra_report.push_str(&format!(
            "E 纯色画面: 追加行数={added} (期望0，不能凭空追加)
"
        ));
    }

    println!("{extra_report}");
    let _ = std::fs::write(
        format!("{dir}/longcap_extra.txt"),
        &extra_report,
    );
}


/// 真实抓屏链路验证：抓一个真实可滚动窗口两次（中间发送滚轮），
/// 用 stitch_frame 拼接并报告位移。需要 SC_LONGCAP_LIVE=<输出目录>。
/// 目标窗口通过参数指定：SC_LONGCAP_LIVE_TITLE（默认 "记事本"）。
pub fn longcap_live(dir: &str) {
    use crate::longcap::{stitch_frame, wechat_get_offset};
    use crate::win32::gdi::{self, Bitmap};
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_MOUSE, MOUSEEVENTF_WHEEL, MOUSEINPUT,
    };
    use windows::Win32::UI::WindowsAndMessaging::FindWindowW;
    use windows::core::HSTRING;

    let mut report = String::from("=== 真实抓屏链路验证 ===
");
    let title = std::env::var("SC_LONGCAP_LIVE_TITLE").unwrap_or_else(|_| "记事本".to_string());
    let h = unsafe { FindWindowW(None, &HSTRING::from(title.as_str())) };
    let h = match h {
        Ok(v) if !v.is_invalid() => v,
        _ => {
            report.push_str(&format!("找不到窗口 {:?}，跳过
", title));
            let _ = std::fs::write(format!("{dir}/longcap_live.txt"), &report);
            println!("{report}");
            return;
        }
    };
    // 把目标窗口移到已知位置并置前（保证 BitBlt 抓到的是它，不被遮挡）
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::MoveWindow(h, 100, 100, 900, 800, true);
        let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(
            h,
            windows::Win32::UI::WindowsAndMessaging::SW_RESTORE,
        );
        let _ = windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(h);
    }
    std::thread::sleep(std::time::Duration::from_millis(700));
    // 取客户区矩形（屏幕坐标）
    let mut origin = windows::Win32::Foundation::POINT { x: 0, y: 0 };
    let mut client = windows::Win32::Foundation::RECT::default();
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::GetClientRect(h, &mut client);
        let _ = windows::Win32::Graphics::Gdi::ClientToScreen(h, &mut origin);
    }
    let x = origin.x;
    let y = origin.y;
    let w = (client.right - client.left).max(100);
    // 抓取高度避开窗口底部约 34px：记事本/浏览器等应用底部常有状态栏
    // （固定的 UI），若把它包含在抓取区内，追加区就会被状态栏占据，
    // 顶掉本该追加的页面内容 —— 表现为长图里每段之间夹一条状态栏、内容跳行。
    // 真实用户框选时会自然避开这类固定 UI，这里与之对齐。
    let hgt = ((client.bottom - client.top) - 34).max(100);
    report.push_str(&format!("窗口 {:?}: 客户区 ({x},{y}) {w}x{hgt}
", title));

    // 第一次抓屏
    let Some(f1) = gdi::capture_screen(x, y, w, hgt) else {
        report.push_str("第一次抓屏失败
");
        let _ = std::fs::write(format!("{dir}/longcap_live.txt"), &report);
        println!("{report}");
        return;
    };
    // 把鼠标移到窗口内，发送 3 格滚轮（向下）
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::SetCursorPos(
            x + w / 2, y + hgt / 2,
        );
        std::thread::sleep(std::time::Duration::from_millis(120));
        for _ in 0..3 {
            let mut inp = INPUT::default();
            inp.r#type = INPUT_MOUSE;
            inp.Anonymous = windows::Win32::UI::Input::KeyboardAndMouse::INPUT_0 {
                mi: MOUSEINPUT {
                    dx: 0,
                    dy: 0,
                    mouseData: (-120i32) as u32,
                    dwFlags: MOUSEEVENTF_WHEEL,
                    time: 0,
                    dwExtraInfo: 0,
                },
            };
            let _ = SendInput(&[inp], std::mem::size_of::<INPUT>() as i32);
            std::thread::sleep(std::time::Duration::from_millis(80));
        }
        let _ = LPARAM(0);
        let _ = WPARAM(0);
        let _ = HWND::default();
    }
    std::thread::sleep(std::time::Duration::from_millis(500));

    // 第二次抓屏
    let Some(f2) = gdi::capture_screen(x, y, w, hgt) else {
        report.push_str("第二次抓屏失败
");
        let _ = std::fs::write(format!("{dir}/longcap_live.txt"), &report);
        println!("{report}");
        return;
    };

    let wu = w as usize;
    let hu = hgt as usize;
    let d = wechat_get_offset(f1.pixels(), f2.pixels(), wu, hu, 600);
    // 诊断：is_same 判定 + 实际差异率
    let mut diff = 0usize;
    let mut total = 0usize;
    for i in 0..f1.pixels().len() {
        total += 1;
        if f1.pixels()[i] != f2.pixels()[i] { diff += 1; }
    }
    report.push_str(&format!(
        "真实抓屏测得位移 d={d}
全像素差异率={:.2}%
",
        diff as f64 * 100.0 / total as f64
    ));

    // 用真实帧跑一次拼接
    let cap = 4096usize;
    let mut result = vec![0u32; wu * cap];
    result[..wu * hu].copy_from_slice(f1.pixels());
    let added = stitch_frame(f1.pixels(), f2.pixels(), wu, hu, &mut result, wu, hu, 600);
    report.push_str(&format!("stitch_frame 追加行数={added} (应等于 d)
"));

    // 诊断：行级变化分布（每 32 行一组），用于定位"固定区 vs 滚动区"
    {
        let mut diag = String::from("
行变化分布(每32行一组, 值=变化采样点数):
");
        let mut r = 0usize;
        while r < hu {
            let mut diff = 0usize;
            let end = (r + 32).min(hu);
            for rr in r..end {
                let mut c = 0usize;
                while c < wu {
                    if f1.pixels()[rr * wu + c] != f2.pixels()[rr * wu + c] {
                        diff += 1;
                    }
                    c += 8;
                }
            }
            if diff > 0 {
                diag.push_str(&format!("  y={:4}..{:4}: {:5}
", r, end, diff));
            } else {
                diag.push_str(&format!("  y={:4}..{:4}: 0 (固定)
", r, end));
            }
            r += 32;
        }
        report.push_str(&diag);
    }

    // 导出前后两帧便于目视
    let mut b1 = Bitmap::new(w, hgt);
    b1.pixels_mut().copy_from_slice(f1.pixels());
    let _ = gdi::save_png(&format!("{dir}/live_frame1.png"), &b1, 8);
    let mut b2 = Bitmap::new(w, hgt);
    b2.pixels_mut().copy_from_slice(f2.pixels());
    let _ = gdi::save_png(&format!("{dir}/live_frame2.png"), &b2, 8);

    // ---- 多次滚动完整拼接（最接近实际使用）----
    {
        // 先把页面滚回顶部：多次运行测试会把页面滚到底部，
        // 到底后内容不再变化，"位移=0" 是正确行为却会误导判断。
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(h);
            let _ = windows::Win32::UI::WindowsAndMessaging::SetCursorPos(
                x + w / 2, y + hgt / 2,
            );
            std::thread::sleep(std::time::Duration::from_millis(80));
            for _ in 0..40 {
                let mut inp = INPUT::default();
                inp.r#type = INPUT_MOUSE;
                inp.Anonymous = windows::Win32::UI::Input::KeyboardAndMouse::INPUT_0 {
                    mi: MOUSEINPUT {
                        dx: 0,
                        dy: 0,
                        mouseData: 120i32 as u32, // 正值 = 向上
                        dwFlags: MOUSEEVENTF_WHEEL,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                };
                let _ = SendInput(&[inp], std::mem::size_of::<INPUT>() as i32);
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            // 等平滑滚动动画彻底结束再取基准帧（否则首帧位置漂移，
            // 第一轮位移会被算错，表现为长图开头整段缺失）
            std::thread::sleep(std::time::Duration::from_millis(1200));
        }
        let cap = 8192usize;
        let mut acc = vec![0u32; wu * cap];
        // 关键：上面的 3 格滚轮已经把页面滚走了，这里必须**重新取基准帧**，
        // 否则基准是"页面还没滚"的旧帧，首段内容会被整段跳过
        // （表现为长图里 005 之后直接跳到 021）。
        let base = match gdi::capture_screen(x, y, w, hgt) {
            Some(b) => b,
            None => {
                report.push_str("连续拼接：取基准帧失败
");
                let _ = std::fs::write(format!("{dir}/longcap_live.txt"), &report);
                println!("{report}");
                return;
            }
        };
        let mut prev = base.pixels().to_vec();
        acc[..wu * hu].copy_from_slice(&prev);
        let mut acc_h = hu;
        let mut detail = String::from("
--- 连续滚动拼接 ---
");
        for round in 0..8 {
            // 每次滚 1 格：可见滚动区可能很窄（400px 固定头部时只剩约 216px），
            // 滚太多会超出重叠范围，本就无法可靠匹配（此时拒帧是正确行为）。
            unsafe {
                // 每轮都重新确保窗口在前台、鼠标落在窗口内，
                // 否则滚轮可能发给别的窗口（表现为"差异率 0.00%"）。
                let _ = windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(h);
                let _ = windows::Win32::UI::WindowsAndMessaging::SetCursorPos(
                    x + w / 2, y + hgt / 2,
                );
                std::thread::sleep(std::time::Duration::from_millis(60));
                for _ in 0..1 {
                    let mut inp = INPUT::default();
                    inp.r#type = INPUT_MOUSE;
                    inp.Anonymous = windows::Win32::UI::Input::KeyboardAndMouse::INPUT_0 {
                        mi: MOUSEINPUT {
                            dx: 0,
                            dy: 0,
                            mouseData: (-120i32) as u32,
                            dwFlags: MOUSEEVENTF_WHEEL,
                            time: 0,
                            dwExtraInfo: 0,
                        },
                    };
                    let _ = SendInput(&[inp], std::mem::size_of::<INPUT>() as i32);
                    std::thread::sleep(std::time::Duration::from_millis(60));
                }
            }
            // 等平滑滚动动画结束再抓帧（Edge 默认开启平滑滚动，动画约 200-400ms）
            std::thread::sleep(std::time::Duration::from_millis(600));
            let Some(fr) = gdi::capture_screen(x, y, w, hgt) else { break };
            let cur = fr.pixels().to_vec();
            let dd = wechat_get_offset(&prev, &cur, wu, hu, 600);
            let mut nd = 0usize;
            for i in 0..cur.len() {
                if prev[i] != cur[i] { nd += 1; }
            }
            let added = stitch_frame(&prev, &cur, wu, hu, &mut acc, wu, acc_h, 600);
            detail.push_str(&format!(
                "round{round}: 差异率={:.2}% 测得位移={dd} 追加={added} 累计高度={}
",
                nd as f64 * 100.0 / cur.len() as f64,
                acc_h + added
            ));
            acc_h += added;
            prev = cur;
        }
        report.push_str(&detail);
        // 导出长图
        let out_h = acc_h.min(cap);
        let mut outb = Bitmap::new(w, out_h as i32);
        outb.pixels_mut().copy_from_slice(&acc[..wu * out_h]);
        let _ = gdi::save_png(&format!("{dir}/live_long.png"), &outb, 8);
        report.push_str(&format!("长图已导出: {dir}/live_long.png (高 {out_h})
"));
    }

    let _ = std::fs::write(format!("{dir}/longcap_live.txt"), &report);
    println!("{report}");
}
