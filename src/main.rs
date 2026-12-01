#![windows_subsystem = "windows"]
// 底层工具函数（几何换算/位图操作）保留完整 API，供后续扩展使用
#![allow(dead_code)]

mod app;
mod canvas;
mod cli;
mod geom;
mod lang;
mod longcap;
mod longcap_bar;
mod longcap_preview;
mod overlay;
mod pin;
mod selftest;
mod shapes;
mod textedit;
mod ui;
mod util;
mod win32;

fn main() {
    win32::window::mark_start();
    let code = cli::run();
    win32::window::flush_log();
    std::process::exit(code);
}
