# Build ScreenCapture and embed the exe icon.
#
# This machine has no rc.exe / cvtres.exe, so the .ico cannot be linked into
# PE resources at compile time. We inject it after linking via Windows API.
#
# IMPORTANT: every `cargo build` re-links the exe and overwrites the injected
# icon. Always build through this script; a bare `cargo build` ships an
# icon-less exe.
#
# Usage:
#   powershell -ExecutionPolicy Bypass -File build.ps1

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $MyInvocation.MyCommand.Path
Set-Location $root

Write-Host '[1/3] cargo build --release ...' -ForegroundColor Cyan
cargo build --release
if ($LASTEXITCODE -ne 0) { Write-Host 'BUILD FAILED' -ForegroundColor Red; exit 1 }

Write-Host '[2/3] embed icon ...' -ForegroundColor Cyan
python tools/embed_icon.py target/release/ScreenCapture.exe assets/logo.ico
if ($LASTEXITCODE -ne 0) { Write-Host 'ICON EMBED FAILED' -ForegroundColor Red; exit 1 }

Write-Host '[3/3] verify icon ...' -ForegroundColor Cyan
$verifyPath = Join-Path $env:TEMP 'verify_icon.py'
@'
import ctypes, sys
from ctypes import wintypes
p = sys.argv[1]
s = ctypes.WinDLL('shell32')
s.ExtractIconExW.argtypes = [wintypes.LPCWSTR, ctypes.c_int,
    ctypes.POINTER(wintypes.HICON), ctypes.POINTER(wintypes.HICON), wintypes.UINT]
s.ExtractIconExW.restype = wintypes.UINT
a = wintypes.HICON(); b = wintypes.HICON()
n = s.ExtractIconExW(p, 0, ctypes.byref(a), ctypes.byref(b), 1)
if n:
    ctypes.WinDLL('user32').DestroyIcon(a)
    if b.value: ctypes.WinDLL('user32').DestroyIcon(b)
print(n)
sys.exit(0 if n >= 2 else 1)
'@ | Set-Content -Path $verifyPath -Encoding UTF8

$n = python $verifyPath 'target/release/ScreenCapture.exe'
if ($LASTEXITCODE -ne 0) {
    Write-Host "ICON VERIFY FAILED (ExtractIconEx=$n, expected 2)" -ForegroundColor Red
    exit 1
}

Write-Host ''
Write-Host "OK: target/release/ScreenCapture.exe has icon (ExtractIconEx=$n)" -ForegroundColor Green
