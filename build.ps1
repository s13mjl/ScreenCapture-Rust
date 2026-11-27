# 构建并嵌入图标（本机没有 rc.exe，用 Windows API 注入）
$ErrorActionPreference = 'Stop'
cargo build --release
python tools/embed_icon.py target/release/ScreenCapture.exe assets/logo.ico
Write-Host "Built: target/release/ScreenCapture.exe (icon embedded)"
