//! 把 assets/logo.ico 作为 Win32 图标资源嵌入可执行文件。
//!
//! 本机没有 rc.exe / llvm-rc / windres，所以这里直接手工合成 COFF `.res`
//! （IMAGE_FILE_HEADER + .rsrc 节 + 三层资源目录树），交给 MSVC link.exe。
//! ico 里只有一个 256x256@32bpp 的 PNG 帧，Vista+ 的 RT_ICON 支持直接放 PNG。

use std::path::PathBuf;

fn u16le(v: u16) -> [u8; 2] {
    v.to_le_bytes()
}
fn u32le(v: u32) -> [u8; 4] {
    v.to_le_bytes()
}

fn dir_header(id_entries: u16) -> Vec<u8> {
    let mut v = vec![0u8; 16];
    // [10..12] = NumberOfNamedEntries = 0, [12..14] = NumberOfIdEntries
    v[12..14].copy_from_slice(&u16le(id_entries));
    v
}

fn dir_entry(name: u32, offset: u32, subdirectory: bool) -> Vec<u8> {
    let mut v = Vec::with_capacity(8);
    v.extend_from_slice(&u32le(name));
    let off = if subdirectory { offset | 0x8000_0000 } else { offset };
    v.extend_from_slice(&u32le(off));
    v
}

fn data_entry(offset: u32, size: u32) -> Vec<u8> {
    let mut v = Vec::with_capacity(16);
    v.extend_from_slice(&u32le(offset));
    v.extend_from_slice(&u32le(size));
    v.extend_from_slice(&u32le(0)); // CodePage
    v.extend_from_slice(&u32le(0)); // Reserved
    v
}

fn align4(v: &mut Vec<u8>) {
    while v.len() % 4 != 0 {
        v.push(0);
    }
}

/// 解析 ICO，返回 (宽, 高, 色数, 位图数据)
fn parse_ico(ico: &[u8]) -> Option<(u8, u8, u16, u16, Vec<u8>)> {
    if ico.len() < 22 {
        return None;
    }
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    if count == 0 {
        return None;
    }
    let e = &ico[6..22];
    let w = e[0];
    let h = e[1];
    let planes = u16::from_le_bytes([e[4], e[5]]);
    let bits = u16::from_le_bytes([e[6], e[7]]);
    let size = u32::from_le_bytes([e[8], e[9], e[10], e[11]]) as usize;
    let off = u32::from_le_bytes([e[12], e[13], e[14], e[15]]) as usize;
    if off + size > ico.len() {
        return None;
    }
    Some((w, h, planes, bits, ico[off..off + size].to_vec()))
}

fn build_res(ico: &[u8]) -> Option<Vec<u8>> {
    let (w, h, planes, bits, image) = parse_ico(ico)?;

    // ---- .rsrc 数据布局（所有偏移相对 .rsrc 起始）----
    const ROOT_SIZE: u32 = 16 + 2 * 8; // 根 + 2 个 type 项
    const ICON_NAME: u32 = ROOT_SIZE;
    const ICON_NAME_SIZE: u32 = 16 + 8;
    const ICON_LANG: u32 = ICON_NAME + ICON_NAME_SIZE;
    const ICON_LANG_SIZE: u32 = 16 + 8;
    const ICON_DATAENT: u32 = ICON_LANG + ICON_LANG_SIZE;
    const GROUP_NAME: u32 = ICON_DATAENT + 16;
    const GROUP_NAME_SIZE: u32 = 16 + 8;
    const GROUP_LANG: u32 = GROUP_NAME + GROUP_NAME_SIZE;
    const GROUP_LANG_SIZE: u32 = 16 + 8;
    const GROUP_DATAENT: u32 = GROUP_LANG + GROUP_LANG_SIZE;
    const ICON_DATA: u32 = GROUP_DATAENT + 16;
    let group_data = ICON_DATA + image.len() as u32;

    // RT_GROUP_ICON 的 GRPICONDIR：nID 指向 RT_ICON 的资源 ID = 1
    let mut group = Vec::with_capacity(20);
    group.extend_from_slice(&u16le(0)); // reserved
    group.extend_from_slice(&u16le(1)); // type = ICON
    group.extend_from_slice(&u16le(1)); // count
    group.push(if w == 0 { 0 } else { w });
    group.push(if h == 0 { 0 } else { h });
    group.push(0); // color count
    group.push(0); // reserved
    group.extend_from_slice(&u16le(planes)); // planes
    group.extend_from_slice(&u16le(bits));
    group.extend_from_slice(&u32le(image.len() as u32));
    group.extend_from_slice(&u16le(1)); // nID = 1

    let mut rsrc = Vec::new();

    // 根目录：RT_ICON(3) 与 RT_GROUP_ICON(14)
    rsrc.extend_from_slice(&dir_header(2));
    rsrc.extend_from_slice(&dir_entry(3, ICON_NAME, true));
    rsrc.extend_from_slice(&dir_entry(14, GROUP_NAME, true));
    debug_assert_eq!(rsrc.len() as u32, ROOT_SIZE);

    // RT_ICON → ID 1 → lang 0x409 → data
    rsrc.extend_from_slice(&dir_header(1));
    rsrc.extend_from_slice(&dir_entry(1, ICON_LANG, true));
    rsrc.extend_from_slice(&dir_header(1));
    rsrc.extend_from_slice(&dir_entry(0x0409, ICON_DATAENT, false));
    rsrc.extend_from_slice(&data_entry(ICON_DATA, image.len() as u32));

    // RT_GROUP_ICON → ID 1 → lang 0x409 → data
    rsrc.extend_from_slice(&dir_header(1));
    rsrc.extend_from_slice(&dir_entry(1, GROUP_LANG, true));
    rsrc.extend_from_slice(&dir_header(1));
    rsrc.extend_from_slice(&dir_entry(0x0409, GROUP_DATAENT, false));
    rsrc.extend_from_slice(&data_entry(group_data, group.len() as u32));

    debug_assert_eq!(rsrc.len() as u32, ICON_DATA);
    rsrc.extend_from_slice(&image);
    align4(&mut rsrc);
    debug_assert_eq!(rsrc.len() as u32, group_data);
    rsrc.extend_from_slice(&group);
    align4(&mut rsrc);

    // ---- COFF 文件头 ----
    let mut out = Vec::with_capacity(60 + rsrc.len());
    out.extend_from_slice(&u16le(0x8664)); // Machine: AMD64
    out.extend_from_slice(&u16le(1)); // NumberOfSections
    out.extend_from_slice(&u32le(0)); // TimeDateStamp
    out.extend_from_slice(&u32le(0)); // PointerToSymbolTable
    out.extend_from_slice(&u32le(0)); // NumberOfSymbols
    out.extend_from_slice(&u16le(0)); // SizeOfOptionalHeader
    out.extend_from_slice(&u16le(0)); // Characteristics

    // ---- .rsrc 节头 ----
    let mut name = [0u8; 8];
    name[..6].copy_from_slice(b".rsrc\0");
    out.extend_from_slice(&name);
    out.extend_from_slice(&u32le(0)); // VirtualSize
    out.extend_from_slice(&u32le(0)); // VirtualAddress
    out.extend_from_slice(&u32le(rsrc.len() as u32)); // SizeOfRawData
    out.extend_from_slice(&u32le(60)); // PointerToRawData
    out.extend_from_slice(&u32le(0)); // PointerToRelocations
    out.extend_from_slice(&u32le(0)); // PointerToLinenumbers
    out.extend_from_slice(&u16le(0)); // NumberOfRelocations
    out.extend_from_slice(&u16le(0)); // NumberOfLinenumbers
    out.extend_from_slice(&u32le(0x4000_0040)); // CNT_INITIALIZED_DATA | MEM_READ

    out.extend_from_slice(&rsrc);
    Some(out)
}

fn main() {
    let ico_path = PathBuf::from("assets/logo.ico");
    println!("cargo:rerun-if-changed={}", ico_path.display());

    let ico = match std::fs::read(&ico_path) {
        Ok(v) => v,
        Err(_) => return, // 没有图标资源时静默跳过，不影响构建
    };
    let res = match build_res(&ico) {
        Some(v) => v,
        None => return,
    };

    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    let res_path = out_dir.join("screencapture_icons.res");
    std::fs::write(&res_path, &res).expect("write .res failed");
    println!("cargo:rustc-link-arg={}", res_path.display());
}
