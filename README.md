# ScreenCapture（Rust 重写版）

Windows 截图工具 [ScreenCapture](https://github.com/xland/ScreenCapture)（Qt/C++，约 5700 行）的 **1:1 功能重写**，
纯 Rust + Win32/GDI/GDI+ 实现，不依赖 Qt、不依赖任何运行库。

```
单个可执行文件 · 无 DLL 依赖 · 首帧 51–56 ms（1920×1080）
```

> **下载**：直接取 [Releases](https://github.com/s13mjl/ScreenCapture-Rust/releases) 里的
> `ScreenCapture.exe`，双击即用，无需安装。

| 取景遮罩（2×） | 工具条与子工具条（2×） |
| --- | --- |
| ![overlay](docs/screenshots/overlay-2x.png) | ![toolbar](docs/screenshots/toolbar-2x.png) |

| 各类标注的独立渲染 | 实际标注结果（自动自检产出） |
| --- | --- |
| ![shapes](docs/screenshots/shapes-render.png) | ![result](docs/screenshots/annotated-result.png) |

---

## 1. 实测数据（本机 1920×1080 / 100% 缩放 / Windows 11 26200）

| 指标 | 实测值 | 说明 |
| --- | --- | --- |
| 进程启动 → 首帧画面出现 | **51–56 ms** | 5 次：51 / 54 / 56 / 52 / 55；含进程创建、GDI+ 初始化、整屏抓屏、变暗层、首帧绘制、窗口上屏 |
| 全屏重绘一帧 | **约 4.5 ms** | 拖动标注时的逐帧重绘（位块传送 + 标注合成） |
| 空闲内存（仅截图未标注） | **Private 19.5 MB / WorkingSet 44.7 MB** | 其中两张 1080p 位图 16 MB；标注层此时尚未分配 |
| 标注后额外内存 | +8 MB / 1080p | 图形层按需分配 |
| `--cap:area` → 剪贴板 端到端 | 约 88 ms | 含 shell 进程创建开销 |
| `--cap:fullscreen` → PNG | 约 132 ms | PNG 编码占大头 |
| 可执行文件 | **450 KB** | 单文件，无 DLL 依赖 |

> 首帧耗时构成（实测）：进程与基础初始化 4 ms、GDI+ 启动 11 ms（字体族解析占 10 ms）、
> 整屏抓屏 + 变暗层 19 ms、窗口创建 1 ms、首帧绘制 13 ms。
> `ShowWindow` 若在绘制前调用会额外多花 17 ms（DWM 先合成一次未绘制表面），
> 因此改为「先把首帧画进窗口表面再显示」，只经历一次合成。

## 2. 为什么能做到"启动快、内存低"

| 维度 | 原版（Qt 6.8 静态构建） | 本重写版 |
| --- | --- | --- |
| 可执行文件 | 约 8 MB | 约 450 KB |
| 依赖 | Qt Core/Gui/Widgets/Concurrent（静态链接） | 仅 Windows 系统 DLL（gdi32 / gdiplus / user32 / dwmapi） |
| 窗口/控件数量 | 遮罩 + 取景框 + 放大镜 + 主工具条 + 14 个按钮控件 + 子工具条 + 滑块 + 8 个取色格 + …（数十个 HWND） | 遮罩窗口 1 个（工具条/放大镜/选区全部矢量画在遮罩上），钉图/文本编辑按需创建 |
| 每帧重绘 | QPainter 全窗口栅格化 + 3 份全屏 QImage | GDI 位块传送 + 只重绘脏区 + 选区外一次性预生成"变暗层" |
| 内存（1080p，仅截图） | 约 3 份全屏 QImage + Qt backing store | 背景 8 MB + 变暗层 8 MB，图形层**首次标注时才分配** |
| 标注层 | 初始化即复制 3 份全屏图 | `Option<Bitmap>` 懒分配，不标注则为 0 |

关键取舍：

* **不用分层窗口做遮罩**。遮罩本身是不透明的（背景就是截下来的桌面），
  普通窗口 + `BitBlt` 比 `UpdateLayeredWindow` 每次少一次全屏 alpha 合成。
* **预生成"变暗层"**。原版每帧用 `QPainterPath`（奇偶填充）画一个全屏半透明黑 + 挖洞；
  这里在启动时一次性把 `背景 × (135/255)` 烘成不透明位图，之后每帧只是几次不透明拷贝。
* **脏区重绘**。选区变化只失效"旧选区 ∪ 新选区 ∪ 尺寸文字"；绘制标注只失效元素包围盒。
* **图形层懒分配**。只截屏不标注（最高频用法）时不会分配第二张全屏位图。
* **马赛克不生成全屏马赛克图**。原版 `createMosaicImg()` 会复制整屏再逐块填 18×18 方块（两份全屏图）；
  这里只保存 `18×18` 的块颜色表（1080p 约 100 KB），绘制时按块填充并可按矩形裁剪。
* **PNG 流式编码**。逐行喂给编码器，不为输出再分配一份全屏缓冲。
* **无运行时**：没有 async runtime、没有 GC、没有元对象系统；`panic = "abort"`、`lto = "fat"`、`strip = true`。

---

## 3. 构建

```powershell
cd ScreenCapture-Rust
.uild.ps1   # 构建 + 嵌入图标（等价于 cargo build --release + 图标注入）
# 或者：cargo build --release  # 不带 exe 图标
# 产物：target\release\ScreenCapture.exe
```

要求：Rust 1.80+（本机用 1.98 验证），MSVC 工具链（`x86_64-pc-windows-msvc`）。

已内嵌资源（`assets/`）：

* `iconfont.ttf` —— 工具条图标字形（与原版同一份字体）
* `logo.ico` —— 程序图标（从 ico 直接解析并 `CreateIconFromResourceEx`，无需 .rc 资源编译器）

---

## 4. 功能对照（1:1 清单）

| 功能 | 状态 | 说明 |
| --- | --- | --- |
| 跨屏截图（虚拟屏幕并集） | ✅ | `SM_XVIRTUALSCREEN` 等，物理像素 1:1 |
| 窗口区域高亮 / 悬停自动选取 | ✅ | `EnumWindows` + `DwmGetWindowAttribute(DWMWA_EXTENDED_FRAME_BOUNDS)` |
| 取景框八向缩放 / 整体拖动 | ✅ | 含"顶天立地时仍可改高度"的边界判定 |
| 取景框尺寸信息 `X/Y/R/B/W/H` | ✅ | 位置、圆角、字号同原版 |
| 放大镜（5× 放大 + 十字准星） | ✅ | 贴在光标四周，自动避开屏幕边缘 |
| 复制 RGB / HEX / CMYK / 坐标 | ✅ | `Ctrl+R` / `Ctrl+H` / `Ctrl+K` / `Ctrl+P` |
| 矩形 / 椭圆（Shift 正圆正方） | ✅ | 填充与非填充 |
| 箭头（可拖两端、可整体移动） | ✅ | 端点、箭尖双控制点 |
| 序号标号（可缩放 / 旋转 / 移动） | ✅ | 自动递增，撤销重做时回退计数 |
| 曲线 / 直线（Shift 直线） | ✅ | 圆头圆角描边，可拖首尾端点 |
| 半透明直线 | ✅ | alpha 128 |
| 文本标注（粗体 / 斜体 / 滚轮改字号） | ✅ | 原生 EDIT 输入，**完整支持中文输入法**、选区、Ctrl+C/V |
| 马赛克（矩形 / 画笔） | ✅ | 18×18 块，与背景+已有标注合成后采样 |
| 橡皮擦（矩形 / 画笔） | ✅ | `CompositionMode = SourceCopy` 透明擦除 |
| 已绘制元素可再次编辑 / 移动 / 删除 | ✅ | 悬停显示控制点，`Delete`/`Backspace` 删除 |
| 撤销 / 重做 | ✅ | `Ctrl+Z` / `Ctrl+Y`，按钮自动置灰 |
| 钉图窗口（滚轮缩放、拖动、继续标注） | ✅ | 缩放后仍可标注（修正原版缺陷） |
| 保存文件 / 复制到剪贴板 | ✅ | `Ctrl+S` / `Ctrl+C` / 双击左键；可选压缩与缩放 |
| 工具栏按钮顺序 / 显隐自定义 | ✅ | `--tool:"rect,arrow,\|,clipboard,save,close"` |
| 长截图（滚动拼接） | ✅ | 手动滚动 + 160 行灰度 SSD 模板匹配（多线程）；框选后由你滚动目标窗口，程序自动抓帧拼接 |
| 中英文界面 | ✅ | `--lang:zhcn` / `--lang:en` |
| 退出码 0–10 | ✅ | 与集成文档完全一致 |

---

## 5. 命令行（与原版一致）

所有参数**可选**，无参数启动时显示完整取景界面。参数以 `--` 开头，格式 `--key:value`。

```powershell
# 保存路径（目录则自动生成文件名；png 文件名则覆盖保存）
ScreenCapture.exe --path:"D:\doc"
ScreenCapture.exe --path:"D:\doc\test.png"

# 语言 zhcn / en
ScreenCapture.exe --lang:en

# 压缩：图像质量(-1..9), 缩放百分比(1..100)
ScreenCapture.exe --comp:6,60

# 区域截图：x,y,w,h[,clipboard]
ScreenCapture.exe --cap:area,10,10,500,600,clipboard
ScreenCapture.exe --cap:area,10,10,500,600 --path:"D:\doc"

# 全屏截图 / 自定义拖拽 / 长截图
ScreenCapture.exe --cap:fullscreen,clipboard
ScreenCapture.exe --cap:custom,clipboard
ScreenCapture.exe --cap:long --tool:"pin,clipboard,save,close"

# 钉图：剪贴板 / 文件 / 区域
ScreenCapture.exe --pin:clipboard,100,100
ScreenCapture.exe --pin:file,"D:\test.png",100,100
ScreenCapture.exe --pin:area,100,100,500,600,800,10

# 自定义工具条
ScreenCapture.exe --tool:"rect,ellipse,arrow,number,line,text,mosaic,eraser,|,undo,redo,|,pin,clipboard,save,close"
```

### 退出码

| 码 | 含义 |
| --- | --- |
| 0 | 未定义（正常结束） |
| 1 | 点击关闭按钮 |
| 2 | 鼠标右键 |
| 3 | 按 ESC |
| 4 / 5 / 6 | 复制 RGB / HEX / CMYK 后退出 |
| 7 | 复制鼠标坐标 |
| 8 | 保存到文件 |
| 9 | 保存到剪贴板 |
| 10 | 参数错误 |

### 快捷键

| 键 | 功能 |
| --- | --- |
| `Ctrl+C` / 双击左键 | 保存到剪贴板 |
| `Ctrl+S` | 保存到文件 |
| `Ctrl+Z` / `Ctrl+Y` | 撤销 / 重做 |
| `Ctrl+R` / `Ctrl+H` / `Ctrl+K` / `Ctrl+P` | 复制 RGB / HEX / CMYK / 坐标 |
| `Delete` / `Backspace` | 删除悬停的标注 |
| `↑↓←→` | 微调光标位置（1px） |
| `Shift`（拖拽时） | 正方形 / 正圆 / 直线 |
| `ESC` | 退出 |

---

## 6. 代码结构

```
src/
├── main.rs            入口（windows 子系统，无控制台）
├── cli.rs             命令行解析与分发（对应 App/App.cpp）
├── app.rs             全局配置 / 退出码
├── lang.rs            中英文词条（对应 App/Lang.cpp）
├── geom.rs            Point/Rect/RectF（语义对齐 QRect/QRectF）
├── canvas.rs          背景 + 图形层 + 撤销重做（对应 Win/Canvas.cpp）
├── shapes.rs          全部图形元素（对应 Shape/ 目录）
├── ui.rs              立即模式工具条 / 滑块 / 取色器 / 提示气泡（对应 Tool/ 目录）
├── overlay.rs         全屏遮罩 + 取景框 + 放大镜（对应 Win/WinFull + CutMask + PixelInfo）
├── pin.rs             钉图窗口（对应 Win/WinPin + WinPinBtns）
├── longcap.rs         长截图（对应 Win/WinLong + LongCapFuncs + WinLongTip）
├── textedit.rs        文本输入框（对应 Shape/ShapeTextContainer + ShapeTextInput）
├── util.rs            保存 / 剪贴板 / 取色（对应 App/Util.cpp）
└── win32/
    ├── window.rs      极简窗口框架（一个窗口类 + Handler 派发）、DPI、坐标换算
    ├── gdi.rs         DIB 位图、抓屏、剪贴板、PNG 编码、保存对话框
    ├── gfx.rs         GDI+ 封装（路径/画笔/字体/文本/马赛克块）
    └── app.rs         退出控制器（唯一负责销毁窗口/退出进程的地方）
```

逐文件映射见 [`docs/port-mapping.md`](docs/port-mapping.md)。

---

## 7. 与原始版本的有意差异

| 差异 | 原因 |
| --- | --- |
| 工具条/子工具条/放大镜不创建独立窗口，直接画在遮罩窗口上 | 少几十个 HWND、少一层窗口管理开销；视觉与交互等价 |
| 钉图窗口的工具条显示为窗口下方一条白带 | 避免跨窗口同步；拖动/缩放钉图时工具条天然跟随 |
| 钉图窗口缩放后仍可绘制标注 | 原版 `Doc/todo.md` 中记录的缺陷，这里用 GDI+ 世界变换修正 |
| 钉图保存的是原始分辨率 + 标注（而非缩放后的显示尺寸） | 原版 todo 里也提到该点；原分辨率画质更好 |
| 坐标类提示（尺寸文字/放大镜/复制坐标）使用物理像素 | 进程为 Per-Monitor V2 DPI 感知，物理像素才是真实像素；100% 缩放时与原版完全一致 |
| 文本输入使用原生 EDIT 控件 | 原版是 QTextEdit；原生控件自带完整的 IME/Caret/选区/剪贴板行为，且零内存开销 |
| `--comp` 的质量参数映射到现代 PNG 压缩档位（0 不压缩 … 9 最高） | 与文档描述的"0 文件最大 / 9 文件最小"一致 |

---

## 8. 关于 rust-anything

按要求先跑了 `rust-anything analyze`：

```
$ rust-anything analyze ScreenCapture-origin
# => 误判为 C#（.sln/vcxproj）
$ rust-anything analyze ScreenCapture-origin --lang c
# => 40 个文件、39 个解析失败（C++/Qt 语法），只得出 4 个 "caution" 单元
```

该工具 v2.1.0 支持 TS/JS、Python、C、Go、Ruby、Java、Kotlin、PHP、C#，**没有 C++/Qt 解析器**，
因此它的 `analyze → bridge → record → diff → gate` 流水线（依赖可执行探针 + JS 桥接）无法用于本项目。
本项目沿用了它的方法论：先产出迁移计划（本文档 + `docs/port-mapping.md`），
再按"单元"逐个移植，并用可复现的**行为验证**（CLI 退出码 + 截图产物 + `SC_SELFTEST` 脚本截图）代替它的 `diff`。

---

## 9. 开发钩子与自检

全部为**开发/自动化**用途，不设置时不产生任何行为与开销：

| 环境变量 | 作用 |
| --- | --- |
| `SC_SELFTEST=<目录>` | 用合成鼠标事件跑完整交互流程（选区 → 工具条 → 8 类标注 → 橡皮擦 → 撤销/重做 → 文本 → 导出），产出 10 张截图 |
| `SC_RENDER_TEST=<目录>` | 在干净画布上单独渲染各类元素（`render.png` / `render_2x.png`），核对几何与颜色 |
| `SC_LOG=<文件>` | 诊断日志（内存缓冲、退出时一次写盘，不干扰性能测量） |
| `SC_EXIT_AFTER_MS=<ms>` | 遮罩显示后定时自动退出，便于采集内存/耗时 |
| 图标已嵌入 exe（build.rs 合成 COFF 资源，无需 rc.exe）|
| `SC_LONG_SHOT=<文件>` | 导出长截图分层窗口的绘制表面（RGBA），离线核对合成结果 |
| `SC_AUTOPILOT=<目录>` | **真实鼠标**自动巡航：用 `SetCursorPos` 逐个悬停工具条按钮、再用 `SendInput` 拖动选区，产出 `A1_hover_end` / `A2_dragging` / `A3_released` 三张截图（复现悬停与拖动类问题） |
| `SC_CAPTUREBLT=1` | 抓屏时带 `CAPTUREBLT`（注意：DWM 下仍抓不到分层窗口） |

交互流程自检产出的截图：

```
01_start  02_mask_and_bar  03_sub_bar  04_all_shapes  05_eraser
06_undo   07_redo          08_text_editing  09_text   09_target
```

单元测试（长截图拼接的灰度 SSD 模板匹配）：

```
cargo test --release
```

### 已知限制（与原版一致）

* 抓屏用 `BitBlt(SRCCOPY)`，与 Qt 版相同：**不包含分层窗口（WS_EX_LAYERED）**，
  所以钉图窗口、其它应用的半透明悬浮窗不会出现在截图里。
* 长截图依赖目标窗口响应滚轮；目标不滚动时自动停止并提示"已触底"。
* 其它置顶（TOPMOST）程序可能在激活时压到遮罩之上；本实现会在首帧后 160 ms 再抢一次最前，
  但若对方持续抢焦点仍可能被覆盖（Windows 的前台窗口策略限制）。

---

## 10. 授权

与原项目一致：MIT（见 `LICENSE`）。原项目版权归 LiuXiaolun 所有。
