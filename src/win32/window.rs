//! 极简 Win32 窗口框架：一个窗口类 + `Handler` trait 派发。
//!
//! 相比 Qt 的元对象系统，这里没有任何运行时反射/信号槽/样式表，
//! 建立窗口只需要一次 `CreateWindowExW`。

use std::ffi::c_void;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, MonitorFromPoint, HMONITOR, MONITORINFO,
    MONITOR_DEFAULTTOPRIMARY, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    GetDpiForSystem, GetDpiForWindow, SetProcessDpiAwareness, SetProcessDpiAwarenessContext,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, PROCESS_PER_MONITOR_DPI_AWARE,
};
use windows::Win32::UI::WindowsAndMessaging::*;

pub const CLASS_NAME: PCWSTR = w!("ScreenCaptureWnd");

/// 窗口创建后、首帧前：用于做"初始化 + 首次绘制"
pub const WM_APP_INIT: u32 = 0x8000 + 0x40;
/// 首帧之后再做慢操作（如枚举窗口）
pub const WM_APP_IDLE: u32 = 0x8000 + 0x41;

static mut T0: Option<std::time::Instant> = None;

pub fn mark_start() {
    unsafe {
        T0 = Some(std::time::Instant::now());
    }
}

/// 从进程启动到现在的毫秒数（用于性能日志）
pub fn elapsed_ms() -> u128 {
    unsafe {
        match T0 {
            Some(t) => t.elapsed().as_millis(),
            None => 0,
        }
    }
}

/// 调试日志（SC_LOG=<文件>）
static mut LOG_BUF: Vec<String> = Vec::new();

/// 缓冲日志（避免每行都做一次文件 I/O，干扰性能测量）
/// 是否开启日志（缓存一次，避免热路径上反复查环境变量）
pub fn log_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("SC_LOG").is_ok())
}

pub fn log(msg: &str) {
    unsafe {
        if log_on() {
            (*std::ptr::addr_of_mut!(LOG_BUF)).push(msg.to_string());
        }
    }
}

/// 退出前把日志一次性写盘
pub fn flush_log() {
    use std::io::Write;
    if let Ok(path) = std::env::var("SC_LOG") {
        unsafe {
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .truncate(true)
                .write(true)
                .open(path)
            {
                for line in (*std::ptr::addr_of!(LOG_BUF)).iter() {
                    let _ = writeln!(f, "{}", line);
                }
            }
        }
    }
}

pub trait Handler {
    fn proc(&mut self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT;
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
) -> LRESULT {
    if msg == WM_NCCREATE {
        let cs = &*(lp.0 as *const CREATESTRUCTW);
        let ptr = cs.lpCreateParams as *mut Box<dyn Handler>;
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
        // 让 handler 收到 WM_NCCREATE
        if !ptr.is_null() {
            return (*ptr).proc(hwnd, msg, wp, lp);
        }
        return DefWindowProcW(hwnd, msg, wp, lp);
    }

    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Box<dyn Handler>;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
    let r = (*ptr).proc(hwnd, msg, wp, lp);
    if msg == WM_NCDESTROY {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        drop(Box::from_raw(ptr));
    }
    r
}

pub fn register_class() {
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst.into(),
            hIcon: load_app_icon(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: Default::default(),
            lpszMenuName: PCWSTR::null(),
            lpszClassName: CLASS_NAME,
        };
        RegisterClassW(&wc);
    }
}

/// 从内嵌 ico 生成窗口/任务栏图标（避免依赖 .rc 资源编译器）
fn load_app_icon() -> HICON {
    const ICO: &[u8] = include_bytes!("../../assets/logo.ico");
    unsafe {
        // ICONDIR: reserved(2) type(2) count(2)，随后是 ICONDIRENTRY(14 bytes) 数组
        if ICO.len() < 6 {
            return HICON::default();
        }
        let count = u16::from_le_bytes([ICO[4], ICO[5]]) as usize;
        let mut best = 0usize;
        let mut best_size = 0i32;
        for i in 0..count {
            let off = 6 + i * 16;
            if off + 16 > ICO.len() {
                break;
            }
            let w = if ICO[off] == 0 { 256 } else { ICO[off] as i32 };
            if w > best_size {
                best_size = w;
                best = i;
            }
        }
        let off = 6 + best * 16;
        if off + 16 > ICO.len() {
            return HICON::default();
        }
        let bytes = u32::from_le_bytes([ICO[off + 8], ICO[off + 9], ICO[off + 10], ICO[off + 11]])
            as usize;
        let image_off =
            u32::from_le_bytes([ICO[off + 12], ICO[off + 13], ICO[off + 14], ICO[off + 15]])
                as usize;
        if image_off + bytes > ICO.len() {
            return HICON::default();
        }
        let data = &ICO[image_off..image_off + bytes];
        CreateIconFromResourceEx(data, true, 0x0003_0000, best_size, best_size, IMAGE_FLAGS(0))
            .unwrap_or_default()
    }
}

pub struct Window;

impl Window {
    /// 创建窗口；`handler` 的所有权移交给窗口（WM_NCDESTROY 时释放）
    pub fn create(
        ex_style: WINDOW_EX_STYLE,
        style: WINDOW_STYLE,
        rect: RECT,
        parent: Option<HWND>,
        handler: Box<dyn Handler>,
        title: PCWSTR,
    ) -> HWND {
        unsafe {
            let raw = Box::into_raw(Box::new(handler));
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let hwnd = CreateWindowExW(
                ex_style,
                CLASS_NAME,
                title,
                style,
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                parent,
                None,
                Some(hinst.into()),
                Some(raw as *const c_void),
            )
            .unwrap_or_default();
            if hwnd.is_invalid() {
                drop(Box::from_raw(raw));
            }
            hwnd
        }
    }
}

// ---------------------------------------------------------------- 光标

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cursor {
    Arrow,
    Cross,
    SizeAll,
    SizeFDiag,
    SizeBDiag,
    SizeVer,
    SizeHor,
    IBeam,
    Hand,
    Blank,
}

pub fn cursor_handle(c: Cursor) -> HCURSOR {
    unsafe {
        match c {
            Cursor::Arrow => LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            Cursor::Cross => LoadCursorW(None, IDC_CROSS).unwrap_or_default(),
            Cursor::SizeAll => LoadCursorW(None, IDC_SIZEALL).unwrap_or_default(),
            Cursor::SizeFDiag => LoadCursorW(None, IDC_SIZENWSE).unwrap_or_default(),
            Cursor::SizeBDiag => LoadCursorW(None, IDC_SIZENESW).unwrap_or_default(),
            Cursor::SizeVer => LoadCursorW(None, IDC_SIZENS).unwrap_or_default(),
            Cursor::SizeHor => LoadCursorW(None, IDC_SIZEWE).unwrap_or_default(),
            Cursor::IBeam => LoadCursorW(None, IDC_IBEAM).unwrap_or_default(),
            Cursor::Hand => LoadCursorW(None, IDC_HAND).unwrap_or_default(),
            Cursor::Blank => HCURSOR::default(),
        }
    }
}

pub fn apply_cursor(c: Cursor) {
    unsafe {
        if c == Cursor::Blank {
            SetCursor(None);
        } else {
            SetCursor(Some(cursor_handle(c)));
        }
    }
}

// ---------------------------------------------------------------- 屏幕信息

/// 虚拟屏幕（所有显示器并集）物理像素矩形
pub fn virtual_screen() -> RECT {
    unsafe {
        RECT {
            left: GetSystemMetrics(SM_XVIRTUALSCREEN),
            top: GetSystemMetrics(SM_YVIRTUALSCREEN),
            right: GetSystemMetrics(SM_XVIRTUALSCREEN) + GetSystemMetrics(SM_CXVIRTUALSCREEN),
            bottom: GetSystemMetrics(SM_YVIRTUALSCREEN) + GetSystemMetrics(SM_CYVIRTUALSCREEN),
        }
    }
}

pub struct MonitorRect {
    pub rc: RECT,
    pub work: RECT,
}

pub fn monitors() -> Vec<MonitorRect> {
    let mut out: Vec<MonitorRect> = Vec::new();
    unsafe {
        let mut hmon: Vec<HMONITOR> = Vec::new();
        // EnumDisplayMonitors 需要闭包，用全局收集
        collect_monitors(&mut hmon);
        for h in hmon {
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(h, &mut mi).as_bool() {
                out.push(MonitorRect {
                    rc: mi.rcMonitor,
                    work: mi.rcWork,
                });
            }
        }
    }
    out
}

fn collect_monitors(out: &mut Vec<HMONITOR>) {
    unsafe extern "system" fn cb(
        hmon: HMONITOR,
        _hdc: windows::Win32::Graphics::Gdi::HDC,
        _rc: *mut RECT,
        data: LPARAM,
    ) -> windows::core::BOOL {
        let v = &mut *(data.0 as *mut Vec<HMONITOR>);
        v.push(hmon);
        true.into()
    }
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(cb), LPARAM(out as *mut _ as isize));
    }
}

/// 判断点是否落在某个显示器上（等价 Util::posInScreen）
pub fn pos_in_screen(x: i32, y: i32) -> bool {
    let mi = unsafe {
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let h = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        if GetMonitorInfoW(h, &mut mi).as_bool() {
            Some(mi.rcMonitor)
        } else {
            None
        }
    };
    match mi {
        Some(rc) => x >= rc.left && x < rc.right && y >= rc.top && y < rc.bottom,
        None => false,
    }
}

/// 返回包含该点的显示器工作区（left/top/right/bottom），无则 None
pub fn screen_at(x: i32, y: i32) -> Option<RECT> {
    unsafe {
        let h = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(h, &mut mi).as_bool() {
            let rc = mi.rcMonitor;
            if x >= rc.left && x < rc.right && y >= rc.top && y < rc.bottom {
                return Some(rc);
            }
        }
    }
    None
}

pub fn primary_monitor() -> MonitorRect {
    unsafe {
        let h = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(h, &mut mi).as_bool() {
            MonitorRect {
                rc: mi.rcMonitor,
                work: mi.rcWork,
            }
        } else {
            MonitorRect {
                rc: RECT { left: 0, top: 0, right: 1920, bottom: 1080 },
                work: RECT { left: 0, top: 0, right: 1920, bottom: 1080 },
            }
        }
    }
}

// ---------------------------------------------------------------- DPI

static mut DPI_SCALE: f32 = 1.0;

pub fn init_dpi_awareness() {
    unsafe {
        // Windows 10 1703+：Per-Monitor V2，截图坐标与物理像素 1:1
        if SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2).is_ok() {
            return;
        }
        if SetProcessDpiAwareness(PROCESS_PER_MONITOR_DPI_AWARE).is_ok() {
            return;
        }
        let _ = SetProcessDPIAware();
    }
}

pub fn compute_scale() {
    unsafe {
        let dpi = GetDpiForSystem();
        DPI_SCALE = if dpi > 0 { dpi as f32 / 96.0 } else { 1.0 };
    }
}

#[inline]
pub fn scale() -> f32 {
    unsafe { DPI_SCALE }
}

/// 逻辑尺寸 → 物理像素（UI 元素用）
#[inline]
pub fn sx(v: f32) -> i32 {
    (v * scale()).round() as i32
}

pub fn monitor_dpi(hwnd: HWND) -> f32 {
    unsafe {
        let d = GetDpiForWindow(hwnd);
        if d > 0 {
            d as f32 / 96.0
        } else {
            1.0
        }
    }
}

pub fn set_topmost(hwnd: HWND) {
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

pub fn screen_cursor_pos() -> POINT {
    let mut p = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    p
}
