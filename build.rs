use std::env;
use std::fs;
use std::path::PathBuf;

/// Writes a minimal, spec-compliant x86-64 COFF object containing `.rsrc`
/// with `RT_ICON` (type 3) entries and an `RT_GROUP_ICON` (type 14, ID 1) entry
/// parsed directly from `assets/icon.ico`. Zero external tools required; works
/// identically on `x86_64-pc-windows-gnu` and `x86_64-pc-windows-msvc`.
fn build_icon_coff(ico: &[u8]) -> Vec<u8> {
    let le16 = |b: &[u8], o: usize| u16::from_le_bytes([b[o], b[o + 1]]);
    let le32 = |b: &[u8], o: usize| u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);

    assert!(ico.len() >= 6 && le16(ico, 0) == 0 && le16(ico, 2) == 1, "invalid .ico");
    let count = le16(ico, 4) as usize;
    assert!(count > 0 && ico.len() >= 6 + 16 * count, "truncated .ico directory");

    let mut icons: Vec<&[u8]> = Vec::with_capacity(count);
    // GRPICONDIR (6 bytes) + GRPICONDIRENTRY (14 bytes each)
    let mut grp: Vec<u8> = Vec::with_capacity(6 + 14 * count);
    grp.extend_from_slice(&0u16.to_le_bytes()); // reserved
    grp.extend_from_slice(&1u16.to_le_bytes()); // type = icon
    grp.extend_from_slice(&(count as u16).to_le_bytes());

    for i in 0..count {
        let e = 6 + 16 * i;
        let bytes_in_res = le32(ico, e + 8) as usize;
        let offset = le32(ico, e + 12) as usize;
        assert!(offset + bytes_in_res <= ico.len(), "truncated .ico image {i}");
        icons.push(&ico[offset..offset + bytes_in_res]);

        // Copy first 12 bytes (w, h, color_count, reserved, planes, bit_count, bytes_in_res) + u16 icon_id
        grp.extend_from_slice(&ico[e..e + 12]);
        grp.extend_from_slice(&((i + 1) as u16).to_le_bytes());
    }

    // Build `.rsrc` section with two resource types sorted by ID: 3 (RT_ICON), 14 (RT_GROUP_ICON)
    let mut rsrc: Vec<u8> = Vec::new();
    let mut relocs: Vec<u32> = Vec::new(); // offsets inside `.rsrc` requiring ADDR32NB to `.rsrc`

    let push_dir_hdr = |buf: &mut Vec<u8>, num_ids: u16| {
        buf.extend_from_slice(&0u32.to_le_bytes()); // Characteristics
        buf.extend_from_slice(&0u32.to_le_bytes()); // TimeDateStamp
        buf.extend_from_slice(&0u16.to_le_bytes()); // MajorVersion
        buf.extend_from_slice(&0u16.to_le_bytes()); // MinorVersion
        buf.extend_from_slice(&0u16.to_le_bytes()); // NumberOfNamedEntries
        buf.extend_from_slice(&num_ids.to_le_bytes()); // NumberOfIdEntries
    };
    let push_entry = |buf: &mut Vec<u8>, id: u32, off: u32, is_dir: bool| {
        buf.extend_from_slice(&id.to_le_bytes());
        let val = if is_dir { 0x8000_0000 | off } else { off };
        buf.extend_from_slice(&val.to_le_bytes());
    };
    let align4 = |buf: &mut Vec<u8>| {
        while buf.len() % 4 != 0 {
            buf.push(0);
        }
    };

    // Layout offsets:
    // 0: Root dir (16 + 2*8 = 32 bytes)
    let root_off = 0usize;
    push_dir_hdr(&mut rsrc, 2);
    let root_e3_pos = rsrc.len();
    push_entry(&mut rsrc, 3, 0, true);
    let root_e14_pos = rsrc.len();
    push_entry(&mut rsrc, 14, 0, true);

    // Type 3 (RT_ICON) name dir: `count` entries
    let t3_dir_off = rsrc.len();
    rsrc[root_e3_pos + 4..root_e3_pos + 8].copy_from_slice(&(0x8000_0000 | t3_dir_off as u32).to_le_bytes());
    push_dir_hdr(&mut rsrc, count as u16);
    let mut t3_entry_pos = Vec::with_capacity(count);
    for i in 0..count {
        t3_entry_pos.push(rsrc.len());
        push_entry(&mut rsrc, (i + 1) as u32, 0, true);
    }

    // Type 14 (RT_GROUP_ICON) name dir: 1 entry (ID 1)
    let t14_dir_off = rsrc.len();
    rsrc[root_e14_pos + 4..root_e14_pos + 8].copy_from_slice(&(0x8000_0000 | t14_dir_off as u32).to_le_bytes());
    push_dir_hdr(&mut rsrc, 1);
    let t14_entry_pos = rsrc.len();
    push_entry(&mut rsrc, 1, 0, true);

    // Language dirs (1 entry each, lang = 0x0409 US English)
    let mut data_entry_pos = Vec::with_capacity(count + 1);
    for i in 0..count {
        let lang_off = rsrc.len();
        let ep = t3_entry_pos[i];
        rsrc[ep + 4..ep + 8].copy_from_slice(&(0x8000_0000 | lang_off as u32).to_le_bytes());
        push_dir_hdr(&mut rsrc, 1);
        data_entry_pos.push(rsrc.len());
        push_entry(&mut rsrc, 0x0409, 0, false);
    }
    let g_lang_off = rsrc.len();
    rsrc[t14_entry_pos + 4..t14_entry_pos + 8].copy_from_slice(&(0x8000_0000 | g_lang_off as u32).to_le_bytes());
    push_dir_hdr(&mut rsrc, 1);
    data_entry_pos.push(rsrc.len());
    push_entry(&mut rsrc, 0x0409, 0, false);

    // IMAGE_RESOURCE_DATA_ENTRY structs (16 bytes each)
    let mut data_rva_pos = Vec::with_capacity(count + 1);
    let mut sizes: Vec<u32> = icons.iter().map(|b| b.len() as u32).collect();
    sizes.push(grp.len() as u32);
    for i in 0..=count {
        let de_off = rsrc.len();
        let lp = data_entry_pos[i];
        rsrc[lp + 4..lp + 8].copy_from_slice(&(de_off as u32).to_le_bytes());
        data_rva_pos.push(rsrc.len());
        relocs.push(rsrc.len() as u32);
        rsrc.extend_from_slice(&0u32.to_le_bytes()); // OffsetToData (patched + ADDR32NB reloc)
        rsrc.extend_from_slice(&sizes[i].to_le_bytes()); // Size
        rsrc.extend_from_slice(&0u32.to_le_bytes()); // CodePage
        rsrc.extend_from_slice(&0u32.to_le_bytes()); // Reserved
    }

    // Raw icon payloads + group icon payload
    for (i, payload) in icons.iter().enumerate() {
        align4(&mut rsrc);
        let p_off = rsrc.len() as u32;
        let rp = data_rva_pos[i];
        rsrc[rp..rp + 4].copy_from_slice(&p_off.to_le_bytes());
        rsrc.extend_from_slice(payload);
    }
    align4(&mut rsrc);
    let gp_off = rsrc.len() as u32;
    let grp_rp = data_rva_pos[count];
    rsrc[grp_rp..grp_rp + 4].copy_from_slice(&gp_off.to_le_bytes());
    rsrc.extend_from_slice(&grp);
    align4(&mut rsrc);

    let _ = root_off;

    // Emit x86-64 COFF object: Header (20) + Section header `.rsrc` (40) + data + relocs (10*N) + 1 sym (18) + strtab (4)
    let raw_off = 20 + 40;
    let reloc_off = raw_off + rsrc.len();
    let sym_off = reloc_off + relocs.len() * 10;

    let mut obj: Vec<u8> = Vec::with_capacity(sym_off + 18 + 4);
    // IMAGE_FILE_HEADER (AMD64 = 0x8664)
    obj.extend_from_slice(&0x8664u16.to_le_bytes()); // Machine
    obj.extend_from_slice(&1u16.to_le_bytes()); // NumberOfSections
    obj.extend_from_slice(&0u32.to_le_bytes()); // TimeDateStamp
    obj.extend_from_slice(&(sym_off as u32).to_le_bytes()); // PointerToSymbolTable
    obj.extend_from_slice(&1u32.to_le_bytes()); // NumberOfSymbols
    obj.extend_from_slice(&0u16.to_le_bytes()); // SizeOfOptionalHeader
    obj.extend_from_slice(&0u16.to_le_bytes()); // Characteristics

    // IMAGE_SECTION_HEADER `.rsrc`
    obj.extend_from_slice(b".rsrc\0\0\0"); // Name
    obj.extend_from_slice(&0u32.to_le_bytes()); // VirtualSize
    obj.extend_from_slice(&0u32.to_le_bytes()); // VirtualAddress
    obj.extend_from_slice(&(rsrc.len() as u32).to_le_bytes()); // SizeOfRawData
    obj.extend_from_slice(&(raw_off as u32).to_le_bytes()); // PointerToRawData
    obj.extend_from_slice(&(reloc_off as u32).to_le_bytes()); // PointerToRelocations
    obj.extend_from_slice(&0u32.to_le_bytes()); // PointerToLinenumbers
    obj.extend_from_slice(&(relocs.len() as u16).to_le_bytes()); // NumberOfRelocations
    obj.extend_from_slice(&0u16.to_le_bytes()); // NumberOfLinenumbers
    obj.extend_from_slice(&0x4030_0040u32.to_le_bytes()); // INITIALIZED_DATA | READ | ALIGN_4BYTES

    // Section bytes
    obj.extend_from_slice(&rsrc);

    // Relocations: IMAGE_REL_AMD64_ADDR32NB = 3 referencing symbol index 0 (`.rsrc`)
    for ro in &relocs {
        obj.extend_from_slice(&ro.to_le_bytes()); // VirtualAddress
        obj.extend_from_slice(&0u32.to_le_bytes()); // SymbolTableIndex = 0
        obj.extend_from_slice(&3u16.to_le_bytes()); // IMAGE_REL_AMD64_ADDR32NB
    }

    // Symbol 0: `.rsrc` section symbol (static)
    obj.extend_from_slice(b".rsrc\0\0\0"); // Name
    obj.extend_from_slice(&0u32.to_le_bytes()); // Value
    obj.extend_from_slice(&1i16.to_le_bytes()); // SectionNumber (1-based)
    obj.extend_from_slice(&0u16.to_le_bytes()); // Type
    obj.push(3); // IMAGE_SYM_CLASS_STATIC
    obj.push(0); // NumberOfAuxSymbols

    // Empty string table (size = 4)
    obj.extend_from_slice(&4u32.to_le_bytes());
    obj
}

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");

    if env::var("CARGO_CFG_TARGET_OS").unwrap_or_default() != "windows" {
        return;
    }
    if env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default() != "x86_64" {
        return;
    }

    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let ico_path = manifest.join("assets").join("icon.ico");
    let ico = fs::read(&ico_path).expect("read assets/icon.ico");
    let coff = build_icon_coff(&ico);

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let obj_path = out_dir.join("app_icon.obj");
    fs::write(&obj_path, coff).expect("write app_icon.obj");
    println!("cargo:rustc-link-arg-bins={}", obj_path.display());
}
