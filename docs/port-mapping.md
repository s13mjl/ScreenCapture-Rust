# 移植映射表（C++ / Qt → Rust）

原项目 `ScreenCapture-origin/`：5711 行 C++/Qt（不含文档与资源）。
下表按文件给出对应关系与移植要点，便于逐行对照审查。

## App/

| 原文件 | 行数 | 新位置 | 要点 |
| --- | ---: | --- | --- |
| `App/App.cpp` | 394 | `src/cli.rs` + `src/app.rs` | 参数解析（`--key:value`、去引号、key 小写）、`--cap`/`--pin` 分发、错误码 10、`AttachConsole` + "Hello ScreenCapture" |
| `App/App.h` | 28 | `src/app.rs` | `Cmd`（lang/tools/comp/path/customCap）用 `OnceLock` 全局只读 |
| `App/Lang.cpp` | 119 | `src/lang.rs` | 词条改为 `match`，零分配、无哈希表 |
| `App/Util.cpp` | 196 | `src/util.rs` + `src/win32/gdi.rs` | 抓屏/剪贴板/取色/保存/缩放/PNG |
| `App/Util.h` | 20 | 同上 | — |
| `App/State.h` | 19 | `src/overlay.rs` / `src/shapes.rs` | `State` = 0..12 常量（start/mask/tool/rect…capLong/noState） |
| `App/Res.rc` | — | 无（`assets/logo.ico` + 代码加载） | 图标用 `CreateIconFromResourceEx` 从 ico 直接构造，免资源编译器 |
| `App/Res.h` / `res.qrc` | — | 无 | 图标字体 `assets/iconfont.ttf` 用 `include_bytes!` 内嵌，GDI+ `PrivateFontCollection` 加载 |

## Win/

| 原文件 | 行数 | 新位置 | 要点 |
| --- | ---: | --- | --- |
| `Win/WinBase.cpp` | 100 | `src/overlay.rs`（`save_to_*` / `on_key`） | 快捷键、双击复制、右键退出 |
| `Win/WinFull.cpp` | 155 | `src/overlay.rs` | 全屏遮罩、选区状态机、`confirmPos` 工具条定位 |
| `Win/CutMask.cpp` | 257 | `src/overlay.rs`（`mask_*` / `change_mouse_state`） | 窗口枚举高亮、八向缩放、整体拖动与边界钳制、遮罩绘制 |
| `Win/PixelInfo.cpp` | 99 | `src/overlay.rs`（`paint_pixel_info`） | 放大镜改为遮罩内绘制（不建窗口），5× 放大 + 十字准星 + 四行信息 |
| `Win/Canvas.cpp` | 344 | `src/canvas.rs` | 图形层懒分配、撤销/重做、`removeShapeFromBoard`、`paintShapeOnBoard`、800ms 控制点自动隐藏 |
| `Win/WinPin.cpp` | 195 | `src/pin.rs` | 钉图、滚轮 0.06 步进缩放、拖动、工具条、`Scale:` 提示 |
| `Win/WinPinBtns.cpp` | 96 | `src/pin.rs` | 右上角"重置工具/关闭"两个按钮 |
| `Win/WinLong.cpp` | 287 | `src/longcap.rs` | 分层窗口、选区、滚轮驱动、拼图 |
| `Win/LongCapFuncs.h` | 43 | `src/longcap.rs`（`find_most_similar`） | 灰度 + SSD 模板匹配，`std::thread::scope` 多线程（原版 QtConcurrent） |
| `Win/WinLongTip.cpp` | 54 | `src/longcap.rs`（`tip_visible`） | "开始"圆形提示改为遮罩内绘制 |

## Shape/

| 原文件 | 行数 | 新位置 | 要点 |
| --- | ---: | --- | --- |
| `Shape/ShapeBase.cpp/h` | 28 | `src/shapes.rs`（`Shape` 公共字段） | 控制点数组 `Vec<Rect>` |
| `Shape/ShapeState.h` | 17 | `src/shapes.rs`（`ST_*`） | temp/ready/undo/sizing0-7/moving = 0..11 |
| `Shape/ShapeRectBase.cpp` | 193 | `src/shapes.rs`（rect family 分支） | 8 控制点、8 种 sizing 拖拽、Shift 正方、描边环形命中判定 |
| `Shape/ShapeRect.cpp` | 30 | `src/shapes.rs::paint_rect_family` | 填充/描边 |
| `Shape/ShapeEllipse.cpp` | 56 | `src/shapes.rs::paint_ellipse` + `mouse_on_shape` | 椭圆方程命中判定 |
| `Shape/ShapeArrow.cpp` | 156 | `src/shapes.rs`（arrow 分支） | 原版 `QTransform::rotate(-angle)` → 直接用单位向量 + 法向量构造 7 点多边形 |
| `Shape/ShapeNumber.cpp` | 176 | `src/shapes.rs`（number 分支） | Qt 逆时针角度 → GDI+ 顺时针取负（`arc(-12, -338)`）；标号自增与撤销回退 |
| `Shape/ShapeLineBase.cpp` | 158 | `src/shapes.rs`（line family 分支） | 自由曲线/直线/首端点反向拼接；描边轮廓用 `GdipWidenPath` |
| `Shape/ShapeLine.cpp` | 37 | `src/shapes.rs::paint_line` | 半透明（alpha 128） |
| `Shape/ShapeText.cpp` | 97 | `src/shapes.rs::paint_text` + `src/textedit.rs` | 提交后用 `DrawString`（左对齐、垂直居中、不换行） |
| `Shape/ShapeTextContainer.cpp` | 87 | `src/textedit.rs` | 容器 3px 内边距、随文本自适应尺寸、可拖动 |
| `Shape/ShapeTextInput.cpp` | 81 | `src/textedit.rs` | 原生 EDIT + 分层抠色键（视觉透明）；滚轮改字号；失焦提交 |
| `Shape/ShapeMosaicRect.cpp` | 74 | `src/shapes.rs` + `src/win32/gfx.rs::BlockMap` | 不生成全屏马赛克图，只保留块颜色表 |
| `Shape/ShapeMosaicLine.cpp` | 162 | `src/shapes.rs::paint_mosaic_line` | 用描边轮廓做裁剪区，块填充只覆盖笔迹 |
| `Shape/ShapeEraserRect.cpp` | 49 | `src/shapes.rs`（eraser 分支） | `CompositingModeSourceCopy` + 透明色擦除 |
| `Shape/ShapeEraserLine.cpp` | 38 | `src/shapes.rs`（eraser 分支） | 同上，先 `widened()` 得到笔迹轮廓 |

## Tool/

| 原文件 | 行数 | 新位置 | 要点 |
| --- | ---: | --- | --- |
| `Tool/ToolBase.cpp` | 54 | `src/ui.rs`（`MainBar` 窗口标志） | 不建窗口，改为命中测试 |
| `Tool/ToolMain.cpp` | 279 | `src/ui.rs::MainBar` + `src/overlay.rs::on_bar_click` | 按钮表、分隔线（`4+8*32`/`4+10*32`）、`--tool` 自定义、`confirmPos` 三段落位 |
| `Tool/ToolSub.cpp` | 151 | `src/ui.rs::SubBar` | 8 种工具的子工具条布局（宽度/控件序列与原生一致）、指向按钮的小三角 |
| `Tool/ToolLong.cpp` | 104 | `src/ui.rs::MainBar::new_long` | 长截图的 4 按钮白底工具条 |
| `Tool/BtnBase.cpp` | 39 | `src/ui.rs`（hover + tooltip） | 悬停高亮 + 气泡提示 |
| `Tool/Btn.cpp` | 73 | `src/ui.rs::MainBar::paint` | 白底/悬停 `#E4EEFF`/禁用 `#B4B4B4`、圆角 6 |
| `Tool/BtnCheck.cpp` | 63 | 同上 | 选中 `#0958D9` 图标色 |
| `Tool/StrokeCtrl.cpp` | 102 | `src/ui.rs::Slider` | 84×28、圆头 8px、滚轮 ±1、拖动取值、气泡显示数值 |
| `Tool/ColorCtrl.cpp` | 100 | `src/ui.rs::ColorPicker` | 8 色 `#CF1322 #D48806 #389E0D #13C2C2 #0958D9 #722ED1 #EB2F96 #000000`、26px 单元 |

## 资源

| 原文件 | 新位置 |
| --- | --- |
| `Res/iconfont.ttf` | `assets/iconfont.ttf`（内嵌） |
| `Res/logo.ico` | `assets/logo.ico`（内嵌，代码解析） |

---

## 移植时踩到的坑（供后续维护）

1. **`BeginPaint` 会先验证更新区**，之后 `GetUpdateRect` 返回空；必须用 `ps.rcPaint`。
2. **Rust 的 `match` 对未解析的大写标识符会当作"新变量绑定"**（只给 `non_snake_case` 警告），
   等于静默吞掉所有消息。`WM_MOUSELEAVE` 在 windows-rs 中没有对应常量，必须自定义；
   自定义消息要写全限定路径。
3. **QRect 与 QRectF 的 `right()/bottom()` 语义不同**（闭区间 vs 开区间），
   直接影响取景框尺寸显示与抓屏宽高，必须分别实现。
4. **Qt 的 `rotate(θ)` 与 GDI+ `RotateMatrix(θ)` 方向一致（屏幕顺时针）**，
   但 Qt 的 `arcTo` 角度是数学逆时针，GDI+ `AddPathArc` 是顺时针 → 角度要取负。
5. **GDI+ 的 `GraphicsPath` 没有 MoveTo**：连续折线用 `AddPathLine2` 一次性加入；
   需要"从当前点连线"时用 `GdipGetPathLastPoint`。
6. **png 0.18 的 `write_image_data` 要求整幅图数据**；逐行写要用 `into_stream_writer()`。
7. **`UpdateLayeredWindow` 可以直接用 32bpp DIB section 的 HDC**，不必再分配兼容位图。
8. **`GdipWidenPath` 会原地修改路径**，做"描边轮廓"前必须 `GdipClonePath`。
9. **`0x02A3`（WM_MOUSELEAVE）不在 windows-rs 常量里**，`TrackMouseEvent` + 原始消息号可用。
10. **原生 EDIT 作为顶层窗口时 `WM_CTLCOLOREDIT` 发给 owner**，
    因此遮罩/钉图窗口需要转交 `textedit::handle_ctl_color`；返回的画刷必须长期存活（缓存）。
11. **同一个 DC 上混用 GDI 与 GDI+ 必须先 `GdiFlush()`**。`BitBlt` 是批处理的，
    GDI+ 合成时会读到尚未落盘的旧像素 —— 表现为文字/图标发虚、缺角、偶尔整块不显示。
    正确顺序：先做完全部 `BitBlt` → `GdiFlush()` → 再用 `Graphics::from_hdc` 绘制。
12. **描边是居中对齐的**：1.5px 的选区边框会跨出矩形约 1px。
    失效区域若只取"旧矩形 ∪ 新矩形"，拖动时每个中间位置都会残留一条 1px 蓝色残影 ——
    失效区域必须按描边宽度外扩（本实现外扩 2px）。
13. **置顶窗口之间的顺序不稳**：其它 `WS_EX_TOPMOST` 窗口（悬浮面板、助手、输入法）
    在激活或被插入时会跑到遮罩前面，表现为选区/工具条"被盖住、像没渲染"。
    需要周期性（100ms）`SetWindowPos(HWND_TOPMOST, SWP_NOACTIVATE)` 重新压制，
    并且在每次显示气泡后立刻再压制一次。
14. **Qt 的 `mouseReleaseEvent` 每次都会重新 `confirmPos()` + `show()` 工具条**
    （不是只在首次框选时）；漏掉这一步会导致"移动选区后工具条不再出现"。
15. **自绘窗口必须双缓冲，否则一定闪**。直接往窗口 DC 上"先擦后画"，
    DWM 会在两个步骤之间合成出中间状态：工具条闪、选区框闪、放大镜拖影、
    甚至看起来"图标没渲染出来"（白底已画、字形还没画的那一帧）。
    正确做法：整帧画在离屏 DIB 上，最后一个 `BitBlt` 上屏（本实现 `paint_region`）。
16. **动画元素的位置要"快照"**：放大镜若在绘制时临时读 `GetCursorPos()`，
    批处理期间光标继续移动会让"失效区域"和"实际绘制位置"错位 → 残留拖影。
    应在鼠标事件里记录坐标，绘制时只用这份快照。
17. **被"覆盖型"元素压过的装饰必须无条件重画**：选区边框/尺寸文字若只在
    「脏区与选区相交」时绘制，放大镜划过就会把它们擦掉且永不恢复。
    正确做法是"只要有就画"，靠裁剪控制成本。
18. **周期性 SetWindowPos(HWND_TOPMOST) 会造成 DWM 反复重组**（看起来像闪动）。
    应先 `GetWindow(GW_HWNDPREV)` 判断是否真被置顶窗口压住，只在需要时抬升。
19. **失效区域要能自愈**：只失效「旧∪新」时，一旦某次重绘被吞（消息饿死），
    那段轨迹永久残留。用累加脏区（画完覆盖后才清空）可以自愈。
20. **滑块拖动要看控件自己的 dragging 标志**：本实现有两个"拖动"状态 ——
    遮罩层的 `self.dragging`（框选/整体移动选区）与滑块的 `sb.slider.dragging`。
    鼠标落在滑块上按下时只设置后者，若移动时用前者判断就完全不会滑动。
    判断也不能依赖"当前命中滑块"，否则鼠标拖出滑块区域就中断（原版 QSlider 会继续更新）。
    另外抬起时必须重置 `sl.dragging`，并处理"抬起消息丢失"的兜底。
21. **滑块点击必须用控件自身坐标**：原版 `StrokeCtrl::setPosByMouse` 用 `pos.x()`，
    而本实现的鼠标坐标相对遮罩；若忘了减掉「子工具条位置 + 滑块在工具条内的偏移」，
    点 A 处会算出 B 处的值，表现为「点哪里圆头只往那个方向挪一点」。
    同时「点击→数值」必须与「数值→圆头位置」严格互逆，否则圆头永远追不上光标。
22. **气泡提示根本不要单独建窗口**：普通 popup 用 `SetWindowPos` 移动会经历
    「擦旧位置 → 画新位置」两步，DWM 把中间帧合成出去 → 文字闪烁。
    窗口内双缓冲只解决内部撕裂；换成 `WS_EX_LAYERED` + `UpdateLayeredWindow`
    虽能大幅改善，但仍是跨窗口合成，偶尔还会闪。
    彻底解法：**不建气泡窗口** —— 气泡状态（文本 + 屏幕矩形）存在全局，
    宿主窗口 paint 时把它画进同一块后缓冲，与工具条/放大镜一起一次 BitBlt 上屏；
    show/hide 返回受影响的屏幕矩形供宿主失效。这样从物理上不存在跨窗口中间帧。

23. **长截图手动滚动 vs 原版自动滚动**：原版 `WinLong::timerFunc` 每 360ms 用
    `SendInput(MOUSEEVENTF_WHEEL)` 自动滚；但那要求焦点在目标窗口上。
    本实现的遮罩若 `SetForegroundWindow` 抢焦点，滚轮会发给遮罩自己 → 目标窗口不滚、
    每次比对都"无变化"→ 误判触底。改成用户自己滚动：
    窗口加 `WS_EX_NOACTIVATE` 不抢焦点，用 `WH_MOUSE_LL` 全局钩子监听滚轮
    （只监听不拦截，`CallNextHookEx` 让滚轮继续传给目标窗口），
    且只在光标位于抓取区内才触发抓帧。
24. **分层窗口 alpha=0 区域鼠标穿透**：`WS_EX_LAYERED` + `UpdateLayeredWindow` 时，
    alpha=0 的像素不接收鼠标消息。长截图选区内若设为全透明，用户点选区内的"开始"
    会穿透到下层窗口，导致无法开始抓取。解决：待抓取阶段选区填 `alpha=1`
    （视觉上仍透明，但可命中）；抓取开始后才设为 `alpha=0` 让滚轮落到目标窗口。
    窗口初始也不能全透明，否则刚启动就收不到任何点击。
25. **无 rc.exe 时给 exe 嵌图标**：`build.rs` 直接手工合成 COFF `.res`
    （IMAGE_FILE_HEADER + `.rsrc` 节 + 三层资源目录树 RT_ICON/RT_GROUP_ICON），
    再用 `cargo:rustc-link-arg` 交给 MSVC link.exe，完全不依赖外部工具。

26. **滚轮抓帧要用节流不要用防抖**：连续滚动时每个滚轮消息都做
    `KillTimer + SetTimer(delay)` 会让定时器被无限重置，一帧都抓不到。
    正确做法：`WM_APP_SCROLL` 里若定时器已在等待就不动它，保证固定间隔抓帧。
27. **手动滚动模式必须删掉自动化的全部残留**：触底提示、过长自动停止、
    `SendInput` 都属自动滚动时代，留着会在无新内容时误触发，
    表现为"滚一趟没拼接好/莫名其妙停了"。
28. **自绘工具条的 hover 必须显式更新**：`MainBar::paint` 只会读 `bar.hover`
    画高亮；若某个模式（如长截图抓取阶段）的 `WM_MOUSEMOVE` 没做 `item_at`
    命中并更新 `bar.hover`，按钮就完全没有"触感"（悬停不变色、光标不着手型）。
29. **浮层控件必须钳制在虚拟屏内**：长截图工具条原先用「选区右下角 +4px」
    定位，左侧兜底是「选区左边缘 - 宽度 - 4px」；选区贴边或铺满屏幕时
    两个结果分别是超界和负坐标 → 四按钮完全看不到。
    正解：算出 `[0, 屏宽-控件宽] × [0, 屏高-控件高]` 的合法区间，
    依次尝试右下/左下/屏内角落，最后 `clamp` 兜底。
30. **长图缩略图要按宽高双重限制**：只按宽度等比缩放时，几万像素高的长图
    会得到几千像素高的缩略图，整块画到屏幕外 → 预览看不到。
    应取 `min(最大宽/图宽, 最大高/图高)` 作为缩放系数（高度上限约屏高 45%），
    再把目标矩形钳制在屏幕内；上方空间不足时改放工具条下方。

## 123057e 之后实验得出的结论（方案曾应用又整体回滚，备查）

A. **BitBlt 能抓到分层窗口**：独立 Win32 实验证实 `GetDC(NULL)+BitBlt(SRCCOPY)`
   会抓到 `WS_EX_LAYERED` 窗口内容，加 `WS_EX_TRANSPARENT` 或 `CAPTUREBLT`
   都不例外。所以画在长截图遮罩窗口上的预览缩略图**会进结果图**。

B. **"抓屏前抹除预览+抓完重绘恢复"方案作废**：全屏 UpdateLayeredWindow 与
   DWM 合成存在时序竞态，全屏尺寸下抹除不生效（截出的图仍带预览方框）；
   每帧两次全屏重绘造成预览闪烁；快照方案还引入过"底部黑块"回归。
   123057e~1406ef4 之间的多轮抹除/快照实现已全部回滚，不要再尝试。

C. **WDA_EXCLUDEFROMCAPTURE 只能加在独立小窗口**：把它加在每 90ms
   全屏 UpdateLayeredWindow 的遮罩窗口上会导致长截图卡死（用户实测）。
   微信的做法是加在独立预览窗口上（SetExcludeHwnds + update_preview），
   小窗口低频更新，不卡死 —— 已按此复刻（longcap_preview.rs）。

D. **拼接公式 paint_start + src(img2[start_y..]) 是错的**：数值分析证实
   它每次覆盖 400+ 行旧内容（src 高 H-start_y=500，真正新内容只有 d=60 行），
   覆盖区把固定元素和各段内容反复重贴 → "固定界面重复"的真正根因，
   与匹配 y 准不准无关。微信 `splice_pixmap(pixmap, offset, splice_id)`
   只追加 offset 行、不覆盖旧内容 —— 已按此复刻（wechat_append_rows）。

E. **微信机制的复刻对照**（见 微信滚动截图实现分析.html）：
   GrabWorker/SetExcludeHwnds → 独立预览窗口 + WDA；
   OpenCVWorker/is_same/get_offset → find_most_similar + y==0；
   SpliceWorker/splice_pixmap(offset) → wechat_append_rows 只追加 d 行 +
   逐像素 is_same 去重（位移为0的固定元素只保留一份）；
   max_height → 20000 行封顶。

F. **独立预览窗口必须在抓首帧前彻底隐藏**：start_cap 抓 img1 时若预览
   窗口已显示（或上一轮残留），img1 混入预览、后续帧没有 → 差异检测把
   "预览出现"误判为滚动，first_y 落到底部 → g1 高度不足 160 → y 恒 0 →
   长截图只截第一帧。修复：抓首帧前 hide_now(同步) + 清空 img_result
   （避免 paint 把旧预览显示出来）+ 重置 preview 缓存。
   另外：y==0 时也必须更新 img1，否则基准帧陈旧，后续滚动匹配不出来。

G. **first_check 只能在成功定位差异区后置 false**：若第一帧恰好无差异
   （90ms 定时器抓到滚动未发生的瞬间）就提前置 false，start_x/start_y/
   end_x 永远停在初始值，后续每帧 grayscale_region 失败 → 只截第一帧。

诊断：cap_step 各 return 点加了 window::log，设置环境变量 SC_LOG=<路径>
运行一次即可拿到日志定位卡在哪一步。

H. **覆盖式拼接不能被"只追加 offset 行"替代**：硬证据来自原版 WinLong.cpp：
   `img3 = img2.copy(0, startY, fullWidth, H-startY); drawImage(0, paintStart, img3)`
   —— 每帧用最新帧重画结果图尾部约 (H-y-startY) 行。这不是浪费，
   而是**自愈机制**：y 有小额误差时，下一帧覆盖会把它修正。
   改成"只追加 y 行、不覆盖"后失去自愈，一旦某帧 y 偏一点就永久错位，
   并逐帧累积成上下+左右错位（用户实测截图）。
   固定区域重复要靠**稳健的 start_y**（行差异率，排除固定栏），
   不能靠"不覆盖"来避免 —— 两者是不同的问题。

I. **start_y 用行差异率而非"第一个差异像素"**：固定标题栏里一个动态像素
   （时钟/光标）会把 start_y 拉到顶部，固定栏被当滚动内容重贴 → 重复。
   现在取"整行≥30% 像素变化"的第一行作为滚动起始。

J. **覆盖式拼接必须只贴"差异列区间"，否则固定侧栏重复**（硬证据）：
   对 1917x2350 的用户截图做像素分析（GDI+ 采样 x=50 列）：
   首帧左侧栏图案在 y>=180 处重复出现 10 次，间隔恰好 120px（=每帧滚动量）。
   代码根因：原版 `drawImage(0, paintStart, img3)` 覆盖整幅宽度 img2.w，
   而 start_x/end_x（差异列区间）只用于匹配、没用于粘贴 —— 固定侧栏列
   每帧被重贴一遍。修复：覆盖粘贴只用 [start_x, end_x] 列区间，
   固定列在新增行填页面背景色（不能用 Bitmap::new 的黑色）。
   注意：这与 H 条不矛盾 —— 覆盖式保留(自愈错位)，只是列范围收窄。

K. **固定列填充色必须从内容区取众数，不能用 img1[0]**：硬证据（GDI+ 采样
   1917x2299 截图）：灰色长条 RGB(228,228,229) == 选区左上角(140,50)颜色
   == 代码 bg=img1.pixels()[0]。Bing 页面选区左上角恰好是浏览器灰边框，
   把它铺满新增行固定列 → "灰色边框一长串"。单点采样也不可靠
   （内容区顶部 x=220 是灰222、x=300 才是白255）。
   正解：在差异列区间顶部一行取颜色众数（页面白底必是众数）。


## 按微信机制重写长截图（依据《长截图差距分析-Rust项目对比微信.html》）

L. **放弃 Qt 老算法，改微信流水线**：之前 ce95144/be3417e/c19bf11 三次提交
   修的是同一结构性问题的三个表象：固定区判定用"首帧阈值 + 30%行变化率 +
   峰值1/3"，布局一变就错。微信是"每帧 is_same/get_offset + offset 追加"。
   现在 cap_step 严格按微信：
   ① 持续抓帧（GrabWorker）：60ms 定时器持续抓，滚轮只是加速提示，
      拖动滚动条/键盘/触控板/惯性滚动都能抓到；
   ② is_same：2% 容差判断静止帧（容忍光标/时钟/抗锯齿）；
   ③ get_offset：逐列块匹配(8行特征)求位移 + 列间投票剔除误判，
      位移0的列=固定区（每帧重算，不再首帧固定）；
   ④ splice：offset 追加，固定列不追加（只保留首帧那份），
      滚动列从当前帧拷，不再填纯色；max_height 20000 封顶。
   独立预览窗口+WDA（SetExcludeHwnds）保留不变。

M. **逐列匹配必须用块特征 + 列间投票**：单像素匹配在白底区域会命中 d=1
   （同色行成片），主位移严重低估 → 错位。用连续8行作特征，
   再用众数投票把偏离主位移>2px的列归零。

N. **持续抓帧必须配套停止定时器**：save/close 时 KillTimer，
   否则保存失败后仍每60ms抓屏拼接。

O. **逐列 offset 的两个致命坑（截图像素硬证据）**：
   用户截图 y=560/600 处近白像素 87.6%（首帧正常区仅 38-40%），
   证明信息被大面积填成背景。根因链：
   ① 上一版"逐列8行精确相等块匹配"在 B站 JPEG 封面/抗锯齿上几乎全失败
      → 滚动列被误判为固定列 → 不追加内容；
   ② 固定列的"任意 d 都相似"用 d=1 污染位移众数 → 主位移算错。
   修正：先判固定列(95%像素两帧完全相同)，只对非固定列做灰度SSD求位移众数；
   匹配失败的列一律用主位移，绝不抹掉内容（微信 get_offset 的精神）。
   背景色必须从"滚动列"顶部取众数(白底)，从固定列取会取到浏览器灰边框。

P. **预览窗口句柄异步送达**：WM_APP_SET_PREVIEW 收到句柄后必须重置
   preview_last_h/preview_placed 并强制 paint()，否则首次 paint 因 hwnd 无效
   跳过预览、之后再也不更新 → 预览消失。

Q. **get_offset 的 d 必须从 0 开始搜（硬证据+回归测试）**：
   用户截图下半部分相邻行 100% 相同(同一行被复制几十次)。
   根因：位移搜索 `for d in 1..=limit` 从1起，静止帧(仅时钟/动画微变)
   最佳匹配本应 d=0，却被强制返回误差极大的假 d → 每60ms按假位移
   追加 → 结果图乱掉。修：d 从0开始；滚动判定改为"存在正位移 d
   得到>=3%列一致支持"(不用全幅多数，避免误伤窄栏滚动)。
   3个回归测试：静止帧/全幅滚动/20%窄栏滚动。

R. **get_offset 用整幅模板匹配，不是逐列**：微信用一个条带在上一帧滑动求
   全局 offset（OpenCV）。逐列独立求 offset 再取众数，单列纹理弱时极易误判
   (纯色/文字列相邻行相似) → 位移偏小 → 内容错位。现在：灰度预计算 +
   中部64行条带 + 横向step=3 的整幅 SSD，候选含 d=0。

S. **固定列判定改为"两种对齐谁更匹配"**：对每列比较 err(同位置) 与
   err(位移d后)，后者更小=滚动列。这个判据对时钟/动画鲁棒。
   安全网：固定列占比>60% 视为判据失效，退化为全滚动（宁可重复不丢内容）。

T. **固定列填充色必须取整幅众数**：取 img2 第0行会取到页面顶部深色 banner
   → 黑色横条。整幅众数才是页面背景色。

U. **结果图必须增量写入**：每帧 Bitmap::new + 整图 blit 是 O(n)，长图会
   越来越卡并拖慢抓帧。改为预分配缓冲区(result_cap) + 增量写入(result_h)，
   扩容翻倍摊还 O(1)；保存/预览用 result_cropped() 裁剪。

V. **预览显示**：去掉 WS_EX_TRANSPARENT（该标志会干扰分层窗口内容显示）；
   预览更新加 80px 高度节流（crop+scale 是 O(n)）。

W. **固定列判定必须有绝对阈值**：只比 err_same <= err_shift 不够 ——
   "渐变背景+少量文字"的列两种误差都小，会被误判固定 → 文字被填背景。
   加 abs_ok = err_same < 16*n（平均灰度差<4）双条件。

X. **位移搜索范围不能被采样方式压缩**：采样行若放在画面中下部，
   留给 d 的空间就少(实测 limit 只有161px)，快滚会被截断成假位移。
   正解：采样行从顶部开始（固定栏是常数误差不影响SSD最小值位置），
   间隔自适应 h/40，limit = min(max_shift, h - 8*row_step - 1)。

Y. **禁止粗搜+细搜**：纹理周期性会让粗搜错过真实最小值，细搜范围又不含它。
   用"低分辨率全搜索"(32行条带/稀疏行 + step6) 代替。

Z. **预览不能 clone 整张长图**：result_cropped() 是 O(n)，1万行=76MB，
   每次预览都拷贝会卡。改用 scale_bitmap_region 直接采样前 result_h 行。
