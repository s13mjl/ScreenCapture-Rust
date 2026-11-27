fn main() {
    // 图标在链接后由 tools/embed_icon.py 通过 Windows UpdateResource API 注入
    // （见 build.ps1）。本机无 rc.exe，手写 .res 不被 MSVC link.exe 识别。
    println!("cargo:rerun-if-changed=assets/logo.ico");
}
