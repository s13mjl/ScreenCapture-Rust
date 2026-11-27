# -*- coding: utf-8 -*-
"""用 Windows 官方 UpdateResource API 给 exe 写入图标资源。"""
import ctypes, struct, sys
from ctypes import wintypes

path = sys.argv[1]
ico_path = sys.argv[2] if len(sys.argv) > 2 else 'assets/logo.ico'
k = ctypes.WinDLL('kernel32', use_last_error=True)

k.BeginUpdateResourceW.argtypes = [wintypes.LPCWSTR, wintypes.BOOL]
k.BeginUpdateResourceW.restype = wintypes.HANDLE
k.UpdateResourceW.argtypes = [wintypes.HANDLE, wintypes.LPCWSTR, wintypes.LPCWSTR,
                             wintypes.WORD, ctypes.c_void_p, wintypes.DWORD]
k.UpdateResourceW.restype = wintypes.BOOL
k.EndUpdateResourceW.argtypes = [wintypes.HANDLE, wintypes.BOOL]
k.EndUpdateResourceW.restype = wintypes.BOOL

h = k.BeginUpdateResourceW(path, False)
print('BeginUpdateResource', h, 'err', ctypes.get_last_error())
assert h

RT_ICON = 3
RT_GROUP_ICON = 14
LANG = 0x0409

def R(id): return ctypes.cast(ctypes.c_void_p(id), wintypes.LPCWSTR)

ico = open(ico_path, 'rb').read()
count = struct.unpack_from('<H', ico, 4)[0]
e = ico[6:6+16]
size = struct.unpack_from('<I', e, 8)[0]
off = struct.unpack_from('<I', e, 12)[0]
png = ico[off:off+size]
print('icon png', len(png), png[:4])

# RT_ICON 直接放 PNG 数据（Vista+ 支持 PNG 压缩图标）
buf = ctypes.create_string_buffer(png)
ok = k.UpdateResourceW(h, R(RT_ICON), R(1), LANG, buf, len(png))
print('Update RT_ICON', ok, 'err', ctypes.get_last_error())

# RT_GROUP_ICON: GRPICONDIR, 20 bytes
grp = struct.pack('<HHH', 0, 1, 1)
w = ico[6] or 256
hh = ico[7] or 256
grp += struct.pack('<BBBBHHIH', 0 if w >= 256 else w, 0 if hh >= 256 else hh,
                   0, 0, 1, 32, len(png), 1)
buf2 = ctypes.create_string_buffer(grp)
ok = k.UpdateResourceW(h, R(RT_GROUP_ICON), R(1), LANG, buf2, len(grp))
print('Update RT_GROUP_ICON', ok, 'err', ctypes.get_last_error())

ok = k.EndUpdateResourceW(h, False)
print('EndUpdateResource', ok, 'err', ctypes.get_last_error())

# 验证
k.LoadLibraryW.argtypes = [wintypes.LPCWSTR]; k.LoadLibraryW.restype = wintypes.HMODULE
hm = k.LoadLibraryW(path)
k.FindResourceW.argtypes = [wintypes.HMODULE, wintypes.LPCWSTR, wintypes.LPCWSTR]
k.FindResourceW.restype = wintypes.HRSRC
for t in (RT_ICON, RT_GROUP_ICON):
    r = k.FindResourceW(hm, R(t), R(1))
    print('type', t, 'found', bool(r))
sh = ctypes.WinDLL('shell32', use_last_error=True)
sh.ExtractIconExW.argtypes = [wintypes.LPCWSTR, ctypes.c_int,
    ctypes.POINTER(wintypes.HICON), ctypes.POINTER(wintypes.HICON), wintypes.UINT]
sh.ExtractIconExW.restype = wintypes.UINT
lg = wintypes.HICON(); sm = wintypes.HICON()
n = sh.ExtractIconExW(path, 0, ctypes.byref(lg), ctypes.byref(sm), 1)
print('ExtractIconEx count =', n, 'large', hex(lg.value or 0))
