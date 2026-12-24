//! 全局配置与退出码（对应 App/App.cpp 的静态状态）
//!
//! 退出码（与原版完全一致）：
//! 0 未定义 / 1 点击关闭 / 2 右键 / 3 ESC / 4 复制RGB / 5 复制HEX / 6 复制CMYK
//! 7 复制坐标 / 8 保存到文件 / 9 保存到剪贴板 / 10 参数错误

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use crate::lang::Lang;

pub struct Cmd {
    pub lang: Lang,
    /// 空表示使用默认工具条
    pub tools: Vec<String>,
    pub compress_quality: i32,
    pub compress_size: i32,
    pub save_path: String,
    /// -1 未指定；0 保存到文件；1 保存到剪贴板
    pub custom_cap: i32,
}

impl Cmd {
    pub const fn new() -> Self {
        Self {
            lang: Lang::ZhCn,
            tools: Vec::new(),
            compress_quality: -1,
            compress_size: 100,
            save_path: String::new(),
            custom_cap: -1,
        }
    }
}

static CMD: OnceLock<Cmd> = OnceLock::new();

pub fn set_cmd(c: Cmd) {
    let _ = CMD.set(c);
}

pub fn cmd() -> &'static Cmd {
    CMD.get_or_init(Cmd::new)
}

pub fn lang() -> Lang {
    cmd().lang
}

static MODAL_DIALOG_OPEN: AtomicBool = AtomicBool::new(false);

/// 是否有本进程打开的模态对话框（如保存路径对话框）正在运行。
/// 开着期间，遮罩/长截图周期性的"置顶加固"定时器必须暂停抬升：
/// 模态对话框自带消息循环，定时器仍会在同一线程上触发，
/// 否则全屏置顶遮罩会被反复抬到对话框上面，把对话框彻底盖住。
pub fn set_modal_dialog_open(on: bool) {
    MODAL_DIALOG_OPEN.store(on, Ordering::Relaxed);
}

pub fn modal_dialog_open() -> bool {
    MODAL_DIALOG_OPEN.load(Ordering::Relaxed)
}

/// 用于在窗口之间传递退出码
pub const WM_APP_QUIT: u32 = 0x8000 + 0x10;

pub mod exit_code {
    pub const NONE: i32 = 0;
    pub const CLOSE: i32 = 1;
    pub const RIGHT_CLICK: i32 = 2;
    pub const ESC: i32 = 3;
    pub const COPY_RGB: i32 = 4;
    pub const COPY_HEX: i32 = 5;
    pub const COPY_CMYK: i32 = 6;
    pub const COPY_POS: i32 = 7;
    pub const SAVE_FILE: i32 = 8;
    pub const CLIPBOARD: i32 = 9;
    pub const PARAM_ERROR: i32 = 10;
}
