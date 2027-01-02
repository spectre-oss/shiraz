// SPDX-License-Identifier: GPL-3.0-only
//! Comprehensive unit & integration tests for `shiraz-apk` covering `test_apk`, `test_manifest`,
//! `test_app_icon`, `test_manifest_flags`, `test_elf`, `test_registry_metadata`,
//! `test_wasm_manifest_parity`, negative/ZIP-bomb bounds, and `<5 ms` `resolve_label`.

use std::collections::{BTreeMap, HashMap};
use std::io::{Cursor, Write};
use std::path::Path;
use std::time::Instant;

use shiraz_apk::dex::inspect_apk_reader_with_limits;
use shiraz_apk::zip_bounds::{TargetedScan, find_target_entries};
use shiraz_apk::{
    ANDROID_ATTRIBUTE_COUNT, ANDROID_NS, ApkError, Dex, FlagValueSource, MetaDataVal,
    ResourceTable, ResourceValue, android_attribute_name, android_attributes_iter,
    application_metadata, application_metadata_properties, extract_icon, extract_icon_from_reader,
    fast_resolve_label_from_reader, inspect_apk_bytes, inspect_apk_path,
    inspect_apk_path_with_cache, inspect_elf, inspect_manifest, normalize_manifest_flags,
    normalize_manifest_flags_from_reader, normalize_manifest_flags_with_cache, parse_plain_xml,
    registry_metadata, resolve_label, resolve_manifest_flag_boolean, select_manifest_flag,
};
use zip::CompressionMethod;
use zip::write::SimpleFileOptions;

fn write_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut cursor);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        for &(name, data) in entries {
            writer.start_file(name, opts).expect("start_file");
            writer.write_all(data).expect("write_all");
        }
        writer.finish().expect("finish zip");
    }
    cursor.into_inner()
}

fn write_zip_stored(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut cursor);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        for &(name, data) in entries {
            writer.start_file(name, opts).expect("start_file");
            writer.write_all(data).expect("write_all");
        }
        writer.finish().expect("finish zip");
    }
    cursor.into_inner()
}

fn elf_fixture(bits: u8) -> Vec<u8> {
    let header = if bits == 64 { 64usize } else { 52usize };
    let stride = if bits == 64 { 64usize } else { 40usize };
    let sections = 4usize;
    let offset = header + sections * stride;
    let strings = b"\0ANativeWindow_lock\0libandroid.so\0";
    let symbol_size = if bits == 64 { 24usize } else { 16usize };
    let dynamic_size = if bits == 64 { 16usize } else { 8usize };
    let symoff = offset + strings.len();
    let dynoff = symoff + 2 * symbol_size;
    let mut blob = vec![0u8; dynoff + dynamic_size * 2];
    blob[..4].copy_from_slice(b"\x7fELF");
    blob[4] = if bits == 64 { 2 } else { 1 };
    blob[5] = 1;
    blob[6] = 1;
    let machine: u16 = if bits == 64 { 62 } else { 3 };
    blob[18..20].copy_from_slice(&machine.to_le_bytes());
    if bits == 64 {
        blob[40..48].copy_from_slice(&(header as u64).to_le_bytes());
        blob[58..60].copy_from_slice(&(stride as u16).to_le_bytes());
        blob[60..62].copy_from_slice(&(sections as u16).to_le_bytes());
    } else {
        blob[32..36].copy_from_slice(&(header as u32).to_le_bytes());
        blob[46..48].copy_from_slice(&(stride as u16).to_le_bytes());
        blob[48..50].copy_from_slice(&(sections as u16).to_le_bytes());
    }

    let write_shdr =
        |buf: &mut [u8], idx: usize, kind: u32, off: usize, size: usize, link: u32, ent: usize| {
            let base = header + idx * stride;
            if bits == 64 {
                buf[base + 4..base + 8].copy_from_slice(&kind.to_le_bytes());
                buf[base + 24..base + 32].copy_from_slice(&(off as u64).to_le_bytes());
                buf[base + 32..base + 40].copy_from_slice(&(size as u64).to_le_bytes());
                buf[base + 40..base + 44].copy_from_slice(&link.to_le_bytes());
                buf[base + 48..base + 56].copy_from_slice(&1u64.to_le_bytes());
                buf[base + 56..base + 64].copy_from_slice(&(ent as u64).to_le_bytes());
            } else {
                buf[base + 4..base + 8].copy_from_slice(&kind.to_le_bytes());
                buf[base + 16..base + 20].copy_from_slice(&(off as u32).to_le_bytes());
                buf[base + 20..base + 24].copy_from_slice(&(size as u32).to_le_bytes());
                buf[base + 24..base + 28].copy_from_slice(&link.to_le_bytes());
                buf[base + 32..base + 36].copy_from_slice(&1u32.to_le_bytes());
                buf[base + 36..base + 40].copy_from_slice(&(ent as u32).to_le_bytes());
            }
        };

    write_shdr(&mut blob, 1, 3, offset, strings.len(), 0, 0);
    write_shdr(&mut blob, 2, 11, symoff, symbol_size * 2, 1, symbol_size);
    write_shdr(&mut blob, 3, 6, dynoff, dynamic_size * 2, 1, dynamic_size);
    blob[offset..offset + strings.len()].copy_from_slice(strings);

    if bits == 64 {
        let s = symoff + symbol_size;
        blob[s..s + 4].copy_from_slice(&1u32.to_le_bytes());
        blob[s + 4] = 0x12;
        blob[dynoff..dynoff + 8].copy_from_slice(&1i64.to_le_bytes());
        blob[dynoff + 8..dynoff + 16].copy_from_slice(&20u64.to_le_bytes());
    } else {
        let s = symoff + symbol_size;
        blob[s..s + 4].copy_from_slice(&1u32.to_le_bytes());
        blob[s + 12] = 0x12;
        blob[dynoff..dynoff + 4].copy_from_slice(&1i32.to_le_bytes());
        blob[dynoff + 4..dynoff + 8].copy_from_slice(&20u32.to_le_bytes());
    }

    blob
}

fn dex_fixture() -> Vec<u8> {
    let strings = [
        "Landroid/app/Activity;",
        "Landroid/os/Bundle;",
        "Lsample/Main;",
        "V",
        "onCreate",
    ];
    let count = strings.len();
    let string_off = 112usize;
    let type_off = string_off + count * 4;
    let proto_off = type_off + 4 * 4;
    let method_off = proto_off + 12;
    let class_off = method_off + 8;
    let params_off = class_off + 32;
    let data_off = params_off + 6;
    let mut data = vec![0u8; data_off];
    let mut string_offsets = Vec::new();
    for text in strings {
        string_offsets.push(data.len() as u32);
        data.push(text.len() as u8);
        data.extend_from_slice(text.as_bytes());
        data.push(0);
    }
    data[..8].copy_from_slice(b"dex\n035\0");
    let total_len = data.len() as u32;
    data[32..36].copy_from_slice(&total_len.to_le_bytes());
    data[36..40].copy_from_slice(&112u32.to_le_bytes());
    data[40..44].copy_from_slice(&0x1234_5678u32.to_le_bytes());

    let set_table = |buf: &mut [u8], hdr: usize, sz: usize, start: usize| {
        buf[hdr..hdr + 4].copy_from_slice(&(sz as u32).to_le_bytes());
        buf[hdr + 4..hdr + 8].copy_from_slice(&(start as u32).to_le_bytes());
    };
    set_table(&mut data, 56, count, string_off);
    set_table(&mut data, 64, 4, type_off);
    set_table(&mut data, 72, 1, proto_off);
    set_table(&mut data, 88, 1, method_off);
    set_table(&mut data, 96, 1, class_off);

    for (i, pos) in string_offsets.iter().enumerate() {
        data[string_off + i * 4..string_off + i * 4 + 4].copy_from_slice(&pos.to_le_bytes());
    }
    for i in 0..4u32 {
        data[type_off + i as usize * 4..type_off + i as usize * 4 + 4]
            .copy_from_slice(&i.to_le_bytes());
    }
    data[proto_off..proto_off + 4].copy_from_slice(&3u32.to_le_bytes());
    data[proto_off + 4..proto_off + 8].copy_from_slice(&3u32.to_le_bytes());
    data[proto_off + 8..proto_off + 12].copy_from_slice(&(params_off as u32).to_le_bytes());
    data[method_off..method_off + 2].copy_from_slice(&0u16.to_le_bytes());
    data[method_off + 2..method_off + 4].copy_from_slice(&0u16.to_le_bytes());
    data[method_off + 4..method_off + 8].copy_from_slice(&4u32.to_le_bytes());
    data[class_off..class_off + 4].copy_from_slice(&2u32.to_le_bytes());
    data[params_off..params_off + 4].copy_from_slice(&1u32.to_le_bytes());
    data[params_off + 4..params_off + 6].copy_from_slice(&1u16.to_le_bytes());
    data
}

fn build_pool(strings: &[&str], utf8: bool) -> Vec<u8> {
    let mut offsets = Vec::with_capacity(strings.len());
    let mut data = Vec::new();
    for &s in strings {
        offsets.push(data.len() as u32);
        if utf8 {
            let char_len = s.encode_utf16().count();
            assert!(char_len < 128 && s.len() < 128);
            data.push(char_len as u8);
            data.push(s.len() as u8);
            data.extend_from_slice(s.as_bytes());
            data.push(0);
        } else {
            let units: Vec<u16> = s.encode_utf16().collect();
            data.extend_from_slice(&(units.len() as u16).to_le_bytes());
            for u in units {
                data.extend_from_slice(&u.to_le_bytes());
            }
            data.extend_from_slice(&0u16.to_le_bytes());
        }
    }
    while !data.len().is_multiple_of(4) {
        data.push(0);
    }
    let header = 28u16;
    let start = u32::from(header) + 4 * strings.len() as u32;
    let mut body = Vec::new();
    for o in offsets {
        body.extend_from_slice(&o.to_le_bytes());
    }
    body.extend_from_slice(&data);
    let total = u32::from(header) + body.len() as u32;
    let flags: u32 = if utf8 { 0x100 } else { 0 };
    let mut out = Vec::new();
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&header.to_le_bytes());
    out.extend_from_slice(&total.to_le_bytes());
    out.extend_from_slice(&(strings.len() as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&start.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&body);
    out
}

fn build_type_chunk(
    type_id: u8,
    entries: &[(u16, u8, u32, bool)],
    density: u16,
    flags: u8,
    language: [u8; 4],
) -> Vec<u8> {
    let mut config = Vec::new();
    config.extend_from_slice(&28u32.to_le_bytes());
    config.extend_from_slice(&0u32.to_le_bytes());
    config.extend_from_slice(&language);
    config.push(0);
    config.push(0);
    config.extend_from_slice(&density.to_le_bytes());
    config.extend_from_slice(&[0u8; 12]);

    let mut blobs = Vec::new();
    let mut offsets = BTreeMap::new();
    for &(idx, dtype, data, compact) in entries {
        offsets.insert(idx, blobs.len() as u32);
        if compact {
            blobs.extend_from_slice(&0u16.to_le_bytes());
            blobs.extend_from_slice(&(0x0008u16 | (u16::from(dtype) << 8)).to_le_bytes());
            blobs.extend_from_slice(&data.to_le_bytes());
        } else {
            blobs.extend_from_slice(&8u16.to_le_bytes());
            blobs.extend_from_slice(&0u16.to_le_bytes());
            blobs.extend_from_slice(&0u32.to_le_bytes());
            blobs.extend_from_slice(&8u16.to_le_bytes());
            blobs.push(0);
            blobs.push(dtype);
            blobs.extend_from_slice(&data.to_le_bytes());
        }
    }

    let count: u32 = if flags & 1 != 0 {
        entries.len() as u32
    } else {
        entries
            .iter()
            .map(|e| u32::from(e.0))
            .max()
            .map_or(0, |m| m + 1)
    };

    let mut table = Vec::new();
    if flags & 1 != 0 {
        for (&idx, &off) in &offsets {
            table.extend_from_slice(&idx.to_le_bytes());
            table.extend_from_slice(&((off / 4) as u16).to_le_bytes());
        }
    } else if flags & 2 != 0 {
        for i in 0..count {
            let v = offsets
                .get(&(i as u16))
                .map_or(0xFFFFu16, |&o| (o / 4) as u16);
            table.extend_from_slice(&v.to_le_bytes());
        }
    } else {
        for i in 0..count {
            let v = offsets.get(&(i as u16)).copied().unwrap_or(0xFFFF_FFFF);
            table.extend_from_slice(&v.to_le_bytes());
        }
    }
    while !table.len().is_multiple_of(4) {
        table.extend_from_slice(&[0xFF, 0xFF]);
    }
    let header = (20 + config.len()) as u16;
    let entries_start = u32::from(header) + table.len() as u32;
    let total = entries_start + blobs.len() as u32;
    let mut out = Vec::new();
    out.extend_from_slice(&0x0201u16.to_le_bytes());
    out.extend_from_slice(&header.to_le_bytes());
    out.extend_from_slice(&total.to_le_bytes());
    out.push(type_id);
    out.push(flags);
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&entries_start.to_le_bytes());
    out.extend_from_slice(&config);
    out.extend_from_slice(&table);
    out.extend_from_slice(&blobs);
    out
}

fn build_arsc_table(strings: &[&str], chunks: &[Vec<u8>], utf8: bool) -> Vec<u8> {
    let package_header = 288u16;
    let mut body = Vec::new();
    for c in chunks {
        body.extend_from_slice(c);
    }
    let mut pkg = Vec::new();
    pkg.extend_from_slice(&0x0200u16.to_le_bytes());
    pkg.extend_from_slice(&package_header.to_le_bytes());
    pkg.extend_from_slice(&(u32::from(package_header) + body.len() as u32).to_le_bytes());
    pkg.extend_from_slice(&0x7Fu32.to_le_bytes());
    let mut name_buf = [0u8; 256];
    for (i, u) in "sample.app".encode_utf16().enumerate() {
        name_buf[i * 2..i * 2 + 2].copy_from_slice(&u.to_le_bytes());
    }
    pkg.extend_from_slice(&name_buf);
    pkg.extend_from_slice(&[0u8; 20]);
    pkg.extend_from_slice(&body);

    let pooled = build_pool(strings, utf8);
    let total = 12 + pooled.len() as u32 + pkg.len() as u32;
    let mut out = Vec::new();
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&12u16.to_le_bytes());
    out.extend_from_slice(&total.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&pooled);
    out.extend_from_slice(&pkg);
    out
}

struct TestXmlElem<'a> {
    tag: &'a str,
    attrs: Vec<(&'a str, u8, u32, Option<&'a str>)>,
    children: Vec<TestXmlElem<'a>>,
}

fn build_binary_xml(elements: &[TestXmlElem<'_>]) -> Vec<u8> {
    let mut strings: Vec<String> = vec![ANDROID_NS.to_owned()];
    let mut intern = |s: &str| -> u32 {
        if let Some(pos) = strings.iter().position(|x| x == s) {
            return pos as u32;
        }
        strings.push(s.to_owned());
        (strings.len() - 1) as u32
    };
    let mut chunks = Vec::new();
    fn emit<'a>(el: &TestXmlElem<'a>, intern: &mut impl FnMut(&str) -> u32, chunks: &mut Vec<u8>) {
        let mut body = Vec::new();
        body.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        let tag_idx = intern(el.tag);
        body.extend_from_slice(&tag_idx.to_le_bytes());
        body.extend_from_slice(&20u16.to_le_bytes());
        body.extend_from_slice(&20u16.to_le_bytes());
        body.extend_from_slice(&(el.attrs.len() as u16).to_le_bytes());
        body.extend_from_slice(&[0u8; 6]);
        for &(name, dtype, data, str_val) in &el.attrs {
            let name_idx = intern(name);
            if let Some(sv) = str_val {
                let sv_idx = intern(sv);
                body.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
                body.extend_from_slice(&name_idx.to_le_bytes());
                body.extend_from_slice(&sv_idx.to_le_bytes());
                body.extend_from_slice(&8u16.to_le_bytes());
                body.push(0);
                body.push(3);
                body.extend_from_slice(&sv_idx.to_le_bytes());
            } else {
                body.extend_from_slice(&0u32.to_le_bytes());
                body.extend_from_slice(&name_idx.to_le_bytes());
                body.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
                body.extend_from_slice(&8u16.to_le_bytes());
                body.push(0);
                body.push(dtype);
                body.extend_from_slice(&data.to_le_bytes());
            }
        }
        chunks.extend_from_slice(&0x0102u16.to_le_bytes());
        chunks.extend_from_slice(&16u16.to_le_bytes());
        chunks.extend_from_slice(&(16 + body.len() as u32).to_le_bytes());
        chunks.extend_from_slice(&1u32.to_le_bytes());
        chunks.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        chunks.extend_from_slice(&body);
        for c in &el.children {
            emit(c, intern, chunks);
        }
        chunks.extend_from_slice(&0x0103u16.to_le_bytes());
        chunks.extend_from_slice(&16u16.to_le_bytes());
        chunks.extend_from_slice(&24u32.to_le_bytes());
        chunks.extend_from_slice(&1u32.to_le_bytes());
        chunks.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        chunks.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        chunks.extend_from_slice(&tag_idx.to_le_bytes());
    }
    for el in elements {
        emit(el, &mut intern, &mut chunks);
    }
    let refs: Vec<&str> = strings.iter().map(String::as_str).collect();
    let pooled = build_pool(&refs, false);
    let total = 8 + pooled.len() as u32 + chunks.len() as u32;
    let mut out = Vec::new();
    out.extend_from_slice(&3u16.to_le_bytes());
    out.extend_from_slice(&8u16.to_le_bytes());
    out.extend_from_slice(&total.to_le_bytes());
    out.extend_from_slice(&pooled);
    out.extend_from_slice(&chunks);
    out
}

#[test]
fn test_attributes_table_exact_count_and_entries() {
    let entries: Vec<_> = android_attributes_iter().collect();
    assert_eq!(entries.len(), ANDROID_ATTRIBUTE_COUNT);
    assert_eq!(ANDROID_ATTRIBUTE_COUNT, 1509);
    assert!(entries.windows(2).all(|pair| pair[0].0 < pair[1].0));
    for (id, name) in entries {
        assert_eq!(android_attribute_name(id), Some(name));
    }
    assert_eq!(
        android_attribute_name(0x0101_064c),
        Some("shouldUseDefaultUnfoldTransition")
    );
    assert_eq!(android_attribute_name(0x0101_0672), Some("backdropColor"));
    assert_eq!(android_attribute_name(0x0101_0000), Some("theme"));
    assert_eq!(
        android_attribute_name(0x0101_0599),
        Some("foregroundServiceType")
    );
    assert_eq!(android_attribute_name(0x0101_0267), None);
}

#[test]
fn host_search_path_reads_both_elf_widths_without_polluting_needed() {
    use shiraz_apk::elf::dynamic_search_path;
    for (bits, stride) in [(32, 8), (64, 16)] {
        let mut bytes = elf_fixture(bits);
        assert_eq!(dynamic_search_path(&bytes).unwrap(), None);
        let offset = bytes.len() - 2 * stride;
        for tag in [15, 29] {
            bytes[offset] = tag;
            assert_eq!(
                dynamic_search_path(&bytes).unwrap().as_deref(),
                Some("libandroid.so")
            );
            assert!(inspect_elf(&bytes).unwrap().needed.is_empty());
        }
        bytes[offset + stride / 2] = 255;
        assert!(dynamic_search_path(&bytes).is_err());
    }
}

#[test]
fn test_elf_32_64_and_rejections() {
    for bits in [32u8, 64u8] {
        let rep = inspect_elf(&elf_fixture(bits)).expect("valid elf");
        assert_eq!(rep.bits, bits);
        assert_eq!(rep.undefined_symbols, vec!["ANativeWindow_lock"]);
        assert_eq!(rep.needed, vec!["libandroid.so"]);
        assert!(rep.has_dynamic_symbol_table);
    }
    for bad in [b"".as_slice(), b"\x7fELF", b"not elf"] {
        assert!(inspect_elf(bad).is_err());
    }
    let mut bad_off = elf_fixture(64);
    bad_off[40..48].copy_from_slice(&0xFFFF_FFFFu64.to_le_bytes());
    assert!(inspect_elf(&bad_off).is_err());

    let mut bad_str = elf_fixture(64);
    let symoff = u64::from_le_bytes(
        bad_str[64 + 2 * 64 + 24..64 + 2 * 64 + 32]
            .try_into()
            .unwrap(),
    ) as usize;
    bad_str[symoff + 24..symoff + 28].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
    assert!(inspect_elf(&bad_str).is_err());
}

fn inspect_for_launch(bytes: &[u8]) -> shiraz_apk::Result<shiraz_apk::ApkReport> {
    use sha2::{Digest, Sha256};
    let zip = shiraz_apk::BoundedZip::open(Cursor::new(bytes), true)?;
    let digest = shiraz_types::Sha256::from_bytes(Sha256::digest(bytes).into());
    shiraz_apk::dex::inspect_staged_apk(zip, &digest, true)
}

#[test]
fn launch_inspection_validates_the_same_dex_references_as_inventory() {
    let apk = |bytes: &[u8]| {
        write_zip(&[
            (
                "AndroidManifest.xml",
                br#"<manifest package="sample.app"/>"#,
            ),
            ("classes.dex", bytes),
        ])
    };
    let dex = dex_fixture();
    let valid = apk(&dex);
    let full = inspect_apk_bytes(&valid, true, None).unwrap();
    let fast = inspect_for_launch(&valid).unwrap();
    assert_eq!(fast.apk_sha256, full.apk_sha256);
    assert_eq!(fast.manifest, full.manifest);
    assert_eq!(fast.dex, full.dex);
    assert!(fast.framework_methods.is_empty());
    assert!(!full.framework_methods.is_empty());
    // Offsets from dex_fixture. Corrupt each referenced table in turn.
    for (name, off) in [
        ("string data", 112),
        ("type descriptor", 132),
        ("return type", 152),
        ("prototype parameters", 156),
        ("method owner", 160),
        ("method prototype", 162),
        ("method name", 164),
        ("class definition", 168),
        ("parameter type", 204),
    ] {
        let mut malformed = dex.clone();
        malformed[off..off + 2].fill(0xff);
        let bytes = apk(&malformed);
        let inventory_error = inspect_apk_bytes(&bytes, true, None).unwrap_err();
        assert_eq!(
            inspect_for_launch(&bytes).unwrap_err().to_string(),
            inventory_error.to_string(),
            "{name}"
        );
    }
}

#[test]
fn dex_string_limit_accepts_debug_checksum_maps() {
    // Repoint the unreferenced-as-type string "onCreate" at a long one.
    let with_string = |size: usize| {
        let mut dex = dex_fixture();
        let offset = dex.len() as u32;
        dex.push(0); // The UTF-16 length is skipped, not trusted.
        dex.resize(dex.len() + size, b'~');
        dex.push(0);
        let total = dex.len() as u32;
        dex[32..36].copy_from_slice(&total.to_le_bytes());
        dex[112 + 4 * 4..112 + 5 * 4].copy_from_slice(&offset.to_le_bytes());
        dex
    };
    let limit = 8 * 1024 * 1024;
    assert!(Dex::parse(&with_string(1_234_491)).is_ok());
    assert!(Dex::parse(&with_string(limit)).is_ok());
    let error = Dex::parse(&with_string(limit + 1)).unwrap_err();
    assert!(error.to_string().contains("oversized DEX string"));

    let mut repeated = with_string(1024);
    let offset: [u8; 4] = repeated[112 + 4 * 4..112 + 5 * 4].try_into().unwrap();
    for index in 0..4 {
        repeated[112 + index * 4..116 + index * 4].copy_from_slice(&offset);
    }
    let error = Dex::parse(&repeated).unwrap_err();
    assert!(error.to_string().contains("overlapping DEX strings"));

    // Many type references to one long string must not multiply its copies.
    let mut shared = with_string(limit);
    let table = shared.len() as u32;
    for _ in 0..17 {
        shared.extend_from_slice(&4u32.to_le_bytes());
    }
    let total = shared.len() as u32;
    shared[32..36].copy_from_slice(&total.to_le_bytes());
    shared[64..68].copy_from_slice(&17u32.to_le_bytes());
    shared[68..72].copy_from_slice(&table.to_le_bytes());
    let error = Dex::parse(&shared).unwrap_err();
    assert!(error.to_string().contains("oversized DEX inventory"));
}

#[test]
fn test_dex_and_apk_inventory_and_bounds() {
    let dex = dex_fixture();
    let parsed = Dex::parse(&dex).expect("dex");
    assert_eq!(parsed.types.len(), 4);
    assert_eq!(
        parsed.methods,
        vec!["Landroid/app/Activity;->onCreate(Landroid/os/Bundle;)V"]
    );

    let apk = write_zip(&[
        (
            "AndroidManifest.xml",
            br#"<manifest package="sample.app"/>"#,
        ),
        ("classes.dex", &dex),
        ("classes2.dex", &dex),
    ]);
    let report = inspect_apk_bytes(&apk, true, Some("x86_64")).expect("inspect");
    assert_eq!(report.dex.len(), 2);
    assert_eq!(
        report.framework_types,
        vec!["Landroid/app/Activity;", "Landroid/os/Bundle;"]
    );
    assert!(report.runnable.is_none());
    assert!(!report.compatibility_verified);

    // Native ABI agreement and host_native_candidate
    let mut arm64_elf = vec![0u8; 64];
    arm64_elf[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
    arm64_elf[18..20].copy_from_slice(&183u16.to_le_bytes());
    let arm_apk = write_zip(&[
        (
            "AndroidManifest.xml",
            br#"<manifest package="sample.app"/>"#,
        ),
        ("classes.dex", &dex),
        ("lib/arm64-v8a/libsample.so", &arm64_elf),
    ]);
    let fast = inspect_for_launch(&arm_apk).unwrap();
    assert_eq!(fast.native_abis, ["arm64-v8a"]);
    assert!(fast.native_libraries.is_empty());
    assert!(
        inspect_for_launch(&write_zip(&[
            (
                "AndroidManifest.xml",
                br#"<manifest package="sample.app"/>"#
            ),
            ("classes.dex", &dex),
            ("lib/x86_64/libsample.so", &arm64_elf),
        ]))
        .is_err()
    );
    assert!(
        inspect_apk_bytes(&arm_apk, true, Some("aarch64"))
            .unwrap()
            .host_native_candidate
    );
    assert!(
        !inspect_apk_bytes(&arm_apk, true, Some("x86_64"))
            .unwrap()
            .host_native_candidate
    );
    let module = write_zip(&[("classes.dex", &dex)]);
    let mixed = write_zip(&[
        (
            "AndroidManifest.xml",
            br#"<manifest package="sample.app"/>"#,
        ),
        ("classes.dex", &dex),
        ("lib/arm64-v8a/libsample.so", &arm64_elf),
        ("lib/arm64-v8a/libmodule.so", &module),
        ("lib/arm64-v8a/libdata.so", b"NBL1\x02\0\0\0data"),
    ]);
    let mixed = inspect_apk_bytes(&mixed, true, Some("x86_64")).unwrap();
    assert_eq!(mixed.native_libraries.len(), 1);
    assert!(!mixed.host_native_candidate);
    assert!(mixed.limitations.last().unwrap().contains("2 non-ELF"));
    assert!(!shiraz_apk::dex::is_native_sidecar(b"PK\x03\x04"));
    assert!(!shiraz_apk::dex::is_native_sidecar(&write_zip(&[(
        "unrelated",
        &dex
    )])));
    let bad_abi_apk = write_zip(&[
        (
            "AndroidManifest.xml",
            br#"<manifest package="sample.app"/>"#,
        ),
        ("classes.dex", &dex),
        ("lib/x86_64/libsample.so", &arm64_elf),
    ]);
    assert!(inspect_apk_bytes(&bad_abi_apk, true, Some("x86_64")).is_err());

    // Traversal, missing manifest, missing dex, native/asset limits
    let traversal = write_zip(&[
        (
            "AndroidManifest.xml",
            br#"<manifest package="sample.app"/>"#,
        ),
        ("classes.dex", &dex),
        ("../escape", b"x"),
    ]);
    assert!(inspect_apk_bytes(&traversal, true, None).is_err());

    let no_manifest = write_zip(&[("classes.dex", &dex)]);
    assert!(inspect_apk_bytes(&no_manifest, true, None).is_err());

    let no_dex = write_zip(&[(
        "AndroidManifest.xml",
        br#"<manifest package="sample.app"/>"#,
    )]);
    assert!(inspect_apk_bytes(&no_dex, true, None).is_err());

    let mut payload = elf_fixture(64);
    payload.resize(payload.len() + 2048, 0);
    let nat_ok = write_zip(&[
        (
            "AndroidManifest.xml",
            br#"<manifest package="sample.app"/>"#,
        ),
        ("classes.dex", &dex),
        ("lib/x86_64/libengine.so", &payload),
    ]);
    assert!(
        inspect_apk_reader_with_limits(
            &mut Cursor::new(&nat_ok),
            true,
            None,
            10_000_000,
            1024,
            4096,
            4096
        )
        .is_ok()
    );
    let raw_over = write_zip(&[
        (
            "AndroidManifest.xml",
            br#"<manifest package="sample.app"/>"#,
        ),
        ("classes.dex", &dex),
        ("assets-other/data.zip", &vec![0u8; 2048]),
    ]);
    assert!(
        inspect_apk_reader_with_limits(
            &mut Cursor::new(&raw_over),
            true,
            None,
            10_000_000,
            1024,
            4096,
            4096
        )
        .is_err()
    );

    // Corrupt DEX bounds & unsupported version
    let mut bad_dex = dex.clone();
    bad_dex[4..7].copy_from_slice(b"042");
    assert!(Dex::parse(&bad_dex).is_err());
    let mut oob_dex = dex;
    oob_dex[60..64].copy_from_slice(&0xFFFF_FFF0u32.to_le_bytes());
    assert!(Dex::parse(&oob_dex).is_err());
}

#[test]
fn intent_filters_preserve_uri_constraints_as_a_set_or_reject_the_whole_set() {
    use shiraz_apk::manifest::UriRule;

    let rules = |data: &str| {
        let xml = format!(
            r#"<manifest xmlns:android="{ANDROID_NS}" package="test.links">
                <application><activity android:name=".Link" android:exported="true">
                    <intent-filter><action android:name="android.intent.action.VIEW"/>
                        <data android:scheme="https"/>{data}
                    </intent-filter>
                </activity></application>
            </manifest>"#
        );
        let m = inspect_manifest(xml.as_bytes()).unwrap();
        let filter = &m.activities[0].filters[0];
        // Legacy readers lack URI matching and must continue to reject this.
        assert!(filter.unsupported_data);
        filter.uri_data.clone()
    };
    assert_eq!(
        rules(
            r#"<data android:pathPrefix="/link"/>
                 <data android:host="*.example.org" android:port="8443"/>
                 <data android:sspPattern="abc.*"/>"#
        ),
        [
            UriRule::Path {
                value: "/link".into(),
                pattern: 1
            },
            UriRule::Authority {
                host: "*.example.org".into(),
                port: Some(8443)
            },
            UriRule::Part {
                value: "abc.*".into(),
                pattern: 2
            },
        ]
    );
    for data in [
        r#"<data android:host="a" android:port="65536"/>"#,
        r#"<data android:host="a" android:port="+12"/>"#,
        r#"<data android:port="80"/>"#,
        r#"<data android:path="/no-host"/>"#,
        r#"<data android:host="@string/host"/>"#,
        r#"<data android:host="a"/><data android:unknown="b"/>"#,
    ] {
        assert!(rules(data).is_empty(), "{data}");
    }
}

#[test]
fn test_manifest_plain_entities_and_components() {
    assert!(
        parse_plain_xml(b"<!DOCTYPE manifest [<!ENTITY a \"x\">]><manifest package=\"&a;\"/>")
            .is_err()
    );
    assert!(parse_plain_xml(b"<!doctype manifest><manifest package=\"a.b\"/>").is_err());
    assert!(inspect_manifest(b"").is_err());
    assert!(inspect_manifest(b"<manifest/>").is_err());

    let xml = format!(
        r#"<manifest xmlns:android="{ANDROID_NS}" package="sample.app"
        android:versionName="1.2 – café" android:versionCode="4294967295" android:versionCodeMajor="2">
        <uses-feature android:glEsVersion="0x00030000"/>
        <application android:label="A &amp; B" android:process=":app" android:permission="sample.PERM" android:directBootAware="true">
            <activity android:name=".Main" android:screenOrientation="portrait" android:configChanges="orientation|screenSize|uiMode">
                <intent-filter android:priority="-100">
                    <action android:name="android.intent.action.MAIN"/>
                    <category android:name="android.intent.category.LAUNCHER"/>
                </intent-filter>
            </activity>
            <service android:name=".Worker" android:foregroundServiceType="location|mediaPlayback"/>
            <receiver android:name=".Recv"/>
        </application></manifest>"#
    );
    let m = inspect_manifest(xml.as_bytes()).expect("manifest");
    assert_eq!(m.application_label.as_deref(), Some("A & B"));
    assert_eq!(m.configurations.len(), 1);
    assert_eq!(m.configurations[0].req_gl_es_version, 0x30000);
    assert!(m.configurations[0].req_touch_screen.is_none());
    assert_eq!(m.activities[0].exported, "true");
    assert_eq!(m.activities[0].direct_boot_aware.as_deref(), Some("true"));
    assert_eq!(m.activities[0].permission.as_deref(), Some("sample.PERM"));
    assert_eq!(m.activities[0].filters[0].priority, "-100");
    assert_eq!(m.services[0].foreground_service_type, 10);
    assert!(m.services[0].direct_boot_aware.is_none());
    assert!(m.receivers[0].exported.is_none());
    assert!(m.receivers[0].permission.is_none());
}

#[test]
fn test_icon_and_label_and_arsc_validation() {
    let png = [b"\x89PNG\r\n\x1a\n".as_slice(), &[0u8; 24]].concat();
    let webp = [
        b"RIFF".as_slice(),
        &[0u8; 4],
        b"WEBPVP8 ".as_slice(),
        &[0u8; 16],
    ]
    .concat();

    let manifest_axml = build_binary_xml(&[TestXmlElem {
        tag: "manifest",
        attrs: vec![("package", 3, 0, Some("sample.app"))],
        children: vec![TestXmlElem {
            tag: "application",
            attrs: vec![
                ("icon", 1, 0x7F01_0000, None),
                ("label", 1, 0x7F03_0001, None),
            ],
            children: vec![],
        }],
    }]);

    let arsc = build_arsc_table(
        &["res/a.png", "res/b.webp", "Bonjour", "Hello"],
        &[
            build_type_chunk(1, &[(0, 3, 0, false)], 240, 0, [0; 4]),
            build_type_chunk(1, &[(0, 3, 1, true)], 640, 2, [0; 4]),
            build_type_chunk(3, &[(0, 3, 2, false)], 0, 0, *b"fr\0\0"),
            build_type_chunk(
                3,
                &[(0, 3, 3, false), (1, 1, 0x7F03_0000, true)],
                0,
                0,
                [0; 4],
            ),
        ],
        true,
    );

    // Test corrupt string pool rejected by ResourceTable::parse
    let mut corrupt = arsc.clone();
    let start = 12 + 28 + 4 * 4;
    corrupt[start] = 0x7F;
    corrupt[start + 1] = 0x7F;
    let err = ResourceTable::parse(corrupt).unwrap_err();
    assert!(err.to_string().contains("string pool"));

    let apk = write_zip_stored(&[
        ("AndroidManifest.xml", &manifest_axml),
        ("resources.arsc", &arsc),
        ("res/a.png", &png),
        ("res/b.webp", &webp),
    ]);

    let label = fast_resolve_label_from_reader(&mut Cursor::new(&apk)).expect("label");
    assert_eq!(label, "Hello");

    let (rec, payloads) = extract_icon_from_reader(&mut Cursor::new(&apk)).expect("icon");
    assert_eq!(rec.kind, "bitmap");
    assert_eq!(rec.image.as_deref(), Some("icon.webp"));
    assert_eq!(payloads[0].1, webp);

    // Vector icon rejection
    let adaptive = build_binary_xml(&[TestXmlElem {
        tag: "adaptive-icon",
        attrs: vec![],
        children: vec![TestXmlElem {
            tag: "foreground",
            attrs: vec![("drawable", 1, 0x7F02_0000, None)],
            children: vec![],
        }],
    }]);
    let vector = build_binary_xml(&[TestXmlElem {
        tag: "vector",
        attrs: vec![],
        children: vec![],
    }]);
    let vec_arsc = build_arsc_table(
        &["res/a.xml", "res/v.xml"],
        &[
            build_type_chunk(1, &[(0, 3, 0, false)], 0, 0, [0; 4]),
            build_type_chunk(2, &[(0, 3, 1, false)], 0, 0, [0; 4]),
        ],
        true,
    );
    let vec_apk = write_zip(&[
        ("AndroidManifest.xml", &manifest_axml),
        ("resources.arsc", &vec_arsc),
        ("res/a.xml", &adaptive),
        ("res/v.xml", &vector),
    ]);
    let vec_err = extract_icon_from_reader(&mut Cursor::new(&vec_apk)).unwrap_err();
    assert!(vec_err.to_string().contains("vector"));
}

struct MockTable(HashMap<u32, Vec<ResourceValue>>);
impl FlagValueSource for MockTable {
    fn flag_values(&self, ident: u32) -> shiraz_apk::Result<Vec<ResourceValue>> {
        Ok(self.0.get(&ident).cloned().unwrap_or_default())
    }
    fn flag_string(&self, _index: u32) -> shiraz_apk::Result<String> {
        Err(ApkError::Format("unused".to_owned()))
    }
}

fn flag_entry(value: u32, sdk: u16, ui: u8, extra: Option<usize>, kind: u8) -> ResourceValue {
    let mut cfg = vec![0u8; 64];
    cfg[..4].copy_from_slice(&64u32.to_le_bytes());
    cfg[24..26].copy_from_slice(&sdk.to_le_bytes());
    cfg[29] = ui;
    if let Some(pos) = extra {
        cfg[pos] = 1;
    }
    ResourceValue {
        density: 0,
        data_type: kind,
        data: value,
        language: 0,
        config: cfg,
    }
}

#[test]
fn test_manifest_flags_selection_and_normalization() {
    let mut map = HashMap::new();
    map.insert(
        1,
        vec![
            flag_entry(0, 0, 0, None, 18),
            flag_entry(1, 33, 0, None, 18),
        ],
    );
    map.insert(
        2,
        vec![flag_entry(1, 0, 0, None, 18), flag_entry(0, 0, 6, None, 18)],
    );
    map.insert(
        3,
        vec![
            flag_entry(0, 27, 0, None, 18),
            flag_entry(1, 21, 1, None, 18),
        ],
    );
    map.insert(
        4,
        vec![
            flag_entry(0, 31, 0, None, 18),
            flag_entry(1, 32, 0, None, 18),
            flag_entry(0, 33, 0, None, 18),
        ],
    );
    let tbl = MockTable(map);
    assert_eq!(resolve_manifest_flag_boolean(&tbl, 4).unwrap(), "true");
    assert_eq!(resolve_manifest_flag_boolean(&tbl, 1).unwrap(), "false");
    assert_eq!(resolve_manifest_flag_boolean(&tbl, 2).unwrap(), "true");
    assert_eq!(select_manifest_flag(&tbl, 1, 33, 1).unwrap(), (18, 1));
    assert_eq!(select_manifest_flag(&tbl, 2, 27, 6).unwrap(), (18, 0));
    assert_eq!(resolve_manifest_flag_boolean(&tbl, 3).unwrap(), "true");

    // Reject cycles, ambiguous, missing, unsupported qualifiers, non-bool
    for bad in [
        vec![(1, vec![flag_entry(1, 0, 0, None, 1)])],
        vec![(
            1,
            vec![flag_entry(0, 0, 0, None, 18), flag_entry(1, 0, 0, None, 18)],
        )],
        vec![(1, vec![flag_entry(1, 33, 0, None, 18)])],
        vec![(1, vec![flag_entry(1, 0, 0, Some(8), 18)])],
        vec![(1, vec![flag_entry(1, 0, 0, None, 16)])],
    ] {
        let m = MockTable(bad.into_iter().collect());
        assert!(resolve_manifest_flag_boolean(&m, 1).is_err());
    }
}

#[test]
fn test_metadata_and_properties_text() {
    let m = inspect_manifest(
        br#"<manifest xmlns:android="http://schemas.android.com/apk/res/android" package="org.example.app" android:versionCode="7" android:versionName="1.0">
        <uses-sdk android:minSdkVersion="21"/>
        <application>
            <activity android:name="org.example.app.Main">
                <intent-filter>
                    <action android:name="android.intent.action.MAIN"/>
                    <category android:name="android.intent.category.LAUNCHER"/>
                </intent-filter>
            </activity>
        </application></manifest>"#,
    )
    .unwrap();
    let app_props = application_metadata(&m, "/app.apk", "/data").unwrap();
    let txt = application_metadata_properties(&app_props);
    assert!(txt.contains("package=org.example.app\n"));
    assert!(txt.contains("versionCode=7\n"));

    let dex = dex_fixture();
    let apk = write_zip(&[
        (
            "AndroidManifest.xml",
            br#"<manifest xmlns:android="http://schemas.android.com/apk/res/android" package="org.example.app" android:versionCode="7" android:versionName="1.0">
            <uses-sdk android:minSdkVersion="21"/>
            <application>
                <activity android:name="org.example.app.Main">
                    <intent-filter>
                        <action android:name="android.intent.action.MAIN"/>
                        <category android:name="android.intent.category.LAUNCHER"/>
                    </intent-filter>
                </activity>
            </application></manifest>"#,
        ),
        ("classes.dex", &dex),
    ]);
    let rep = inspect_apk_bytes(&apk, true, None).unwrap();
    let reg = registry_metadata(
        "/library/apps/org.example.app/app.apk",
        "/data/apps/org.example.app",
        &rep,
        Some("org.fdroid.fdroid"),
        Some("Example"),
    )
    .unwrap();
    let reg_txt = application_metadata_properties(&reg);
    assert!(reg_txt.contains("metadataVersion=2\n"));
    assert!(reg_txt.contains("launchActivity=org.example.app.Main\n"));
    assert!(reg_txt.contains("installer=org.fdroid.fdroid\n"));
    assert!(reg_txt.contains("label=Example\n"));
}

#[test]
fn test_real_apks_resolve_label_and_icon_and_flags() {
    let candidates = [
        (
            Path::new("/home/spectre/shiraz/tmp-shiraz-check/deltachat-gplay-release-2.62.0.apk"),
            "Delta Chat",
        ),
        (Path::new("/home/spectre/net.osmand-5.5.1.apk"), "OsmAnd"),
    ];
    for (path, expected_label) in candidates {
        if !path.is_file() {
            continue;
        }
        // Warm + measure
        let _ = resolve_label(path).expect("warmup resolve_label");
        let t0 = Instant::now();
        let label = resolve_label(path).expect("resolve_label");
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(label, expected_label);
        if !cfg!(debug_assertions) {
            assert!(
                elapsed_ms < 5.0,
                "resolve_label({path:?}) took {elapsed_ms:.3} ms (>= 5.0 ms)"
            );
        }

        let report = inspect_apk_path(path, true).expect("inspect_apk_path");
        let normalized = normalize_manifest_flags(path, &report.manifest).expect("normalize");
        assert_eq!(normalized.package, report.manifest.package);

        let tmp = tempfile::tempdir().expect("tempdir");
        let out_dir = tmp.path().join("icon");
        let icon = extract_icon(path, &out_dir).expect("extract_icon");
        assert!(out_dir.join("icon.json").is_file());
        assert_eq!(icon.schema, 1);
    }
}

#[test]
fn test_zip_bomb_spoofed_uncompressed_size_rejected() {
    // Build a valid deflated ZIP containing a 4096-byte payload, then patch the
    // LFH and CD uncompressed_size fields down to 16 bytes to simulate a ZIP bomb.
    let big = vec![b'A'; 4096];
    let mut zip_bytes = write_zip(&[("AndroidManifest.xml", &big)]);
    // Patch LFH uncompressed_size (offset 22..26) to 16
    assert_eq!(&zip_bytes[0..4], b"PK\x03\x04");
    zip_bytes[22..26].copy_from_slice(&16u32.to_le_bytes());
    // Patch CD uncompressed_size (find PK\x01\x02)
    let cd_pos = zip_bytes
        .windows(4)
        .position(|w| w == b"PK\x01\x02")
        .expect("cd header");
    zip_bytes[cd_pos + 24..cd_pos + 28].copy_from_slice(&16u32.to_le_bytes());

    let mut bzip = shiraz_apk::BoundedZip::open_with_limits(
        Cursor::new(&zip_bytes),
        true,
        1024,
        1024,
        1024,
        1024,
    )
    .expect("header passes limit=1024");
    let err = bzip.read_entry("AndroidManifest.xml", None).unwrap_err();
    assert!(err.to_string().contains("exceeds size limit") || err.to_string().contains("failed"));
}

#[test]
fn test_extract_icon_rejects_symlink_output_dir() {
    let png = [b"\x89PNG\r\n\x1a\n".as_slice(), &[0u8; 24]].concat();
    let manifest_axml = build_binary_xml(&[TestXmlElem {
        tag: "manifest",
        attrs: vec![("package", 3, 0, Some("sample.app"))],
        children: vec![TestXmlElem {
            tag: "application",
            attrs: vec![("icon", 1, 0x7F01_0000, None)],
            children: vec![],
        }],
    }]);
    let arsc = build_arsc_table(
        &["res/a.png"],
        &[build_type_chunk(1, &[(0, 3, 0, false)], 160, 0, [0; 4])],
        true,
    );
    let apk_bytes = write_zip(&[
        ("AndroidManifest.xml", &manifest_axml),
        ("resources.arsc", &arsc),
        ("res/a.png", &png),
    ]);
    let tmp = tempfile::tempdir().expect("tempdir");
    let apk_path = tmp.path().join("app.apk");
    std::fs::write(&apk_path, apk_bytes).expect("write apk");
    let link = tmp.path().join("link");
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(tmp.path(), &link).expect("symlink");
        let err = extract_icon(&apk_path, &link).unwrap_err();
        assert!(err.to_string().contains("real directory"));
    }
    let file_out = tmp.path().join("not_a_dir");
    std::fs::write(&file_out, b"x").expect("write file");
    let err2 = extract_icon(&apk_path, &file_out).unwrap_err();
    assert!(err2.to_string().contains("real directory"));
}

#[test]
fn test_normalize_manifest_flags_process_validation() {
    let manifest_xml = format!(
        r#"<manifest xmlns:android="{ANDROID_NS}" package="sample.app"><application><service android:name=".S" android:process="@0x7f010000"/></application></manifest>"#
    );
    let m = inspect_manifest(manifest_xml.as_bytes()).unwrap();
    for (proc_val, should_ok) in [
        (":worker", true),
        ("sample.app.persistent", true),
        ("", false),
        ("../escape", false),
        ("@unresolved", false),
    ] {
        let arsc = build_arsc_table(
            &[proc_val],
            &[build_type_chunk(1, &[(0, 3, 0, false)], 0, 0, [0; 4])],
            true,
        );
        let apk = write_zip(&[("resources.arsc", &arsc)]);
        let res = shiraz_apk::normalize_manifest_flags_from_reader(&mut Cursor::new(&apk), &m);
        assert_eq!(res.is_ok(), should_ok, "proc_val={proc_val:?}");
    }
}

#[test]
fn test_axml_duplicate_attribute_with_and_without_res_id() {
    // Duplicate attribute without resource ID fails.
    let mut bad = build_binary_xml(&[TestXmlElem {
        tag: "manifest",
        attrs: vec![
            ("package", 3, 0, Some("a.b")),
            ("package", 3, 0, Some("c.d")),
        ],
        children: vec![],
    }]);
    assert!(shiraz_apk::parse_binary_xml(&bad).is_err());

    // Duplicate attribute with framework resource ID (0x01010003 = name) skips duplicate (first wins).
    // Build minimal AXML with 0x0180 resource map mapping string index 1 ("name") -> 0x01010003.
    let strings = [ANDROID_NS, "name", "manifest", "first", "second"];
    let pool = build_pool(&strings, false);
    let res_map_body = [0u32, 0x0101_0003u32];
    let mut res_map = Vec::new();
    res_map.extend_from_slice(&0x0180u16.to_le_bytes());
    res_map.extend_from_slice(&8u16.to_le_bytes());
    res_map.extend_from_slice(&(8 + 8u32).to_le_bytes());
    for id in res_map_body {
        res_map.extend_from_slice(&id.to_le_bytes());
    }
    let mut attrs = Vec::new();
    for val_idx in [3u32, 4u32] {
        attrs.extend_from_slice(&0u32.to_le_bytes());
        attrs.extend_from_slice(&1u32.to_le_bytes()); // "name" -> 0x01010003
        attrs.extend_from_slice(&val_idx.to_le_bytes());
        attrs.extend_from_slice(&8u16.to_le_bytes());
        attrs.push(0);
        attrs.push(3);
        attrs.extend_from_slice(&val_idx.to_le_bytes());
    }
    let mut start = Vec::new();
    start.extend_from_slice(&0x0102u16.to_le_bytes());
    start.extend_from_slice(&16u16.to_le_bytes());
    start.extend_from_slice(&(36 + attrs.len() as u32).to_le_bytes());
    start.extend_from_slice(&1u32.to_le_bytes());
    start.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
    start.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
    start.extend_from_slice(&2u32.to_le_bytes()); // "manifest"
    start.extend_from_slice(&20u16.to_le_bytes());
    start.extend_from_slice(&20u16.to_le_bytes());
    start.extend_from_slice(&2u16.to_le_bytes());
    start.extend_from_slice(&[0u8; 6]);
    start.extend_from_slice(&attrs);
    let mut end = Vec::new();
    end.extend_from_slice(&0x0103u16.to_le_bytes());
    end.extend_from_slice(&16u16.to_le_bytes());
    end.extend_from_slice(&24u32.to_le_bytes());
    end.extend_from_slice(&1u32.to_le_bytes());
    end.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
    end.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
    end.extend_from_slice(&2u32.to_le_bytes());

    let total = 8 + pool.len() + res_map.len() + start.len() + end.len();
    bad.clear();
    bad.extend_from_slice(&3u16.to_le_bytes());
    bad.extend_from_slice(&8u16.to_le_bytes());
    bad.extend_from_slice(&(total as u32).to_le_bytes());
    bad.extend_from_slice(&pool);
    bad.extend_from_slice(&res_map);
    bad.extend_from_slice(&start);
    bad.extend_from_slice(&end);

    let parsed = shiraz_apk::parse_binary_xml(&bad).expect("first-wins duplicate with res id");
    assert_eq!(parsed.android_attr_str("name"), Some("first"));
}

fn patch_exact_name(zip: &mut [u8], from: &[u8], to: &[u8]) {
    assert_eq!(from.len(), to.len());
    let mut hits = 0usize;
    let mut pos = 0usize;
    while pos + from.len() <= zip.len() {
        if &zip[pos..pos + from.len()] == from {
            zip[pos..pos + from.len()].copy_from_slice(to);
            hits += 1;
            pos += from.len();
        } else {
            pos += 1;
        }
    }
    assert!(hits >= 2, "expected LFH+CD hits for {:?}", from);
}

fn find_cd_headers(zip: &[u8]) -> Vec<usize> {
    let mut out = Vec::new();
    let eocd = zip
        .windows(4)
        .rposition(|w| w == b"PK\x05\x06")
        .expect("eocd");
    let count = u16::from_le_bytes([zip[eocd + 10], zip[eocd + 11]]) as usize;
    let mut pos = u32::from_le_bytes([
        zip[eocd + 16],
        zip[eocd + 17],
        zip[eocd + 18],
        zip[eocd + 19],
    ]) as usize;
    for _ in 0..count {
        assert_eq!(&zip[pos..pos + 4], b"PK\x01\x02");
        out.push(pos);
        let nlen = u16::from_le_bytes([zip[pos + 28], zip[pos + 29]]) as usize;
        let elen = u16::from_le_bytes([zip[pos + 30], zip[pos + 31]]) as usize;
        let clen = u16::from_le_bytes([zip[pos + 32], zip[pos + 33]]) as usize;
        pos += 46 + nlen + elen + clen;
    }
    out
}

fn find_cd_entry_by_name(zip: &[u8], target: &[u8]) -> usize {
    for pos in find_cd_headers(zip) {
        let nlen = u16::from_le_bytes([zip[pos + 28], zip[pos + 29]]) as usize;
        if &zip[pos + 46..pos + 46 + nlen] == target {
            return pos;
        }
    }
    panic!("missing CD entry {:?}", target);
}

fn append_cd_extra_to_zip32(zip: &mut Vec<u8>, target: &[u8], extra_chunk: &[u8]) {
    let cd_pos = find_cd_entry_by_name(zip, target);
    let nlen = u16::from_le_bytes([zip[cd_pos + 28], zip[cd_pos + 29]]) as usize;
    let elen = u16::from_le_bytes([zip[cd_pos + 30], zip[cd_pos + 31]]) as usize;
    let insert_at = cd_pos + 46 + nlen + elen;
    let new_elen = u16::try_from(elen + extra_chunk.len()).expect("extra_len");
    zip[cd_pos + 30..cd_pos + 32].copy_from_slice(&new_elen.to_le_bytes());
    zip.splice(insert_at..insert_at, extra_chunk.iter().copied());

    let eocd = zip
        .windows(4)
        .rposition(|w| w == b"PK\x05\x06")
        .expect("eocd");
    let old_cd_size = u32::from_le_bytes([
        zip[eocd + 12],
        zip[eocd + 13],
        zip[eocd + 14],
        zip[eocd + 15],
    ]);
    let new_cd_size = old_cd_size + extra_chunk.len() as u32;
    zip[eocd + 12..eocd + 16].copy_from_slice(&new_cd_size.to_le_bytes());
}

struct NsXmlElem<'a> {
    tag: &'a str,
    // (has_android_ns, name, dtype, data, str_val)
    attrs: Vec<(bool, &'a str, u8, u32, Option<&'a str>)>,
    children: Vec<NsXmlElem<'a>>,
}

fn build_binary_xml_ns(elements: &[NsXmlElem<'_>]) -> Vec<u8> {
    let mut strings: Vec<String> = vec![ANDROID_NS.to_owned()];
    let mut intern = |s: &str| -> u32 {
        if let Some(pos) = strings.iter().position(|x| x == s) {
            return pos as u32;
        }
        strings.push(s.to_owned());
        (strings.len() - 1) as u32
    };
    let mut chunks = Vec::new();
    fn emit<'a>(el: &NsXmlElem<'a>, intern: &mut impl FnMut(&str) -> u32, chunks: &mut Vec<u8>) {
        let mut body = Vec::new();
        body.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        let tag_idx = intern(el.tag);
        body.extend_from_slice(&tag_idx.to_le_bytes());
        body.extend_from_slice(&20u16.to_le_bytes());
        body.extend_from_slice(&20u16.to_le_bytes());
        body.extend_from_slice(&(el.attrs.len() as u16).to_le_bytes());
        body.extend_from_slice(&[0u8; 6]);
        for &(android_ns, name, dtype, data, str_val) in &el.attrs {
            let name_idx = intern(name);
            let ns_idx: u32 = if android_ns { 0 } else { 0xFFFF_FFFF };
            if let Some(sv) = str_val {
                let sv_idx = intern(sv);
                body.extend_from_slice(&ns_idx.to_le_bytes());
                body.extend_from_slice(&name_idx.to_le_bytes());
                body.extend_from_slice(&sv_idx.to_le_bytes());
                body.extend_from_slice(&8u16.to_le_bytes());
                body.push(0);
                body.push(dtype);
                body.extend_from_slice(&sv_idx.to_le_bytes());
            } else {
                body.extend_from_slice(&ns_idx.to_le_bytes());
                body.extend_from_slice(&name_idx.to_le_bytes());
                body.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
                body.extend_from_slice(&8u16.to_le_bytes());
                body.push(0);
                body.push(dtype);
                body.extend_from_slice(&data.to_le_bytes());
            }
        }
        chunks.extend_from_slice(&0x0102u16.to_le_bytes());
        chunks.extend_from_slice(&16u16.to_le_bytes());
        chunks.extend_from_slice(&(16 + body.len() as u32).to_le_bytes());
        chunks.extend_from_slice(&1u32.to_le_bytes());
        chunks.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        chunks.extend_from_slice(&body);
        for c in &el.children {
            emit(c, intern, chunks);
        }
        chunks.extend_from_slice(&0x0103u16.to_le_bytes());
        chunks.extend_from_slice(&16u16.to_le_bytes());
        chunks.extend_from_slice(&24u32.to_le_bytes());
        chunks.extend_from_slice(&1u32.to_le_bytes());
        chunks.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        chunks.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        chunks.extend_from_slice(&tag_idx.to_le_bytes());
    }
    for el in elements {
        emit(el, &mut intern, &mut chunks);
    }
    let refs: Vec<&str> = strings.iter().map(String::as_str).collect();
    let pooled = build_pool(&refs, false);
    let total = 8 + pooled.len() as u32 + chunks.len() as u32;
    let mut out = Vec::new();
    out.extend_from_slice(&3u16.to_le_bytes());
    out.extend_from_slice(&8u16.to_le_bytes());
    out.extend_from_slice(&total.to_le_bytes());
    out.extend_from_slice(&pooled);
    out.extend_from_slice(&chunks);
    out
}

#[test]
fn test_zip_duplicate_entries_rejected_everywhere() {
    let png = [b"\x89PNG\r\n\x1a\n".as_slice(), &[0u8; 24]].concat();
    let dex = dex_fixture();
    let manifest_axml = build_binary_xml_ns(&[NsXmlElem {
        tag: "manifest",
        attrs: vec![(false, "package", 3, 0, Some("sample.app"))],
        children: vec![NsXmlElem {
            tag: "application",
            attrs: vec![
                (true, "icon", 1, 0x7F01_0000, None),
                (true, "label", 1, 0x7F03_0000, None),
            ],
            children: vec![NsXmlElem {
                tag: "service",
                attrs: vec![
                    (true, "name", 3, 0, Some(".Svc")),
                    (true, "enabled", 1, 0x7F02_0000, None),
                ],
                children: vec![],
            }],
        }],
    }]);
    let arsc = build_arsc_table(
        &["res/a.png", "DupApp"],
        &[
            build_type_chunk(1, &[(0, 3, 0, false)], 160, 0, [0; 4]),
            build_type_chunk(2, &[(0, 18, 1, false)], 0, 0, [0; 4]),
            build_type_chunk(3, &[(0, 3, 1, false)], 0, 0, [0; 4]),
        ],
        true,
    );
    let parsed_manifest = inspect_manifest(&manifest_axml).expect("manifest");

    // 1. Duplicate non-target entry (res/a.txt)
    let mut dup_res = write_zip_stored(&[
        ("AndroidManifest.xml", &manifest_axml),
        ("resources.arsc", &arsc),
        ("classes.dex", &dex),
        ("res/a.png", &png),
        ("res/a.txt", b"1"),
        ("res/b.txt", b"2"),
    ]);
    patch_exact_name(&mut dup_res, b"res/b.txt", b"res/a.txt");
    assert!(
        inspect_apk_bytes(&dup_res, true, None)
            .unwrap_err()
            .to_string()
            .contains("duplicate")
    );
    assert!(
        extract_icon_from_reader(&mut Cursor::new(&dup_res))
            .unwrap_err()
            .to_string()
            .contains("duplicate")
    );
    assert!(
        normalize_manifest_flags_from_reader(&mut Cursor::new(&dup_res), &parsed_manifest)
            .unwrap_err()
            .to_string()
            .contains("duplicate")
    );

    // 2. Shadowed encrypted & shadowed oversized first duplicate entry
    for mode in [0u8, 1u8] {
        let mut shadowed = dup_res.clone();
        let headers = find_cd_headers(&shadowed);
        let first_a = headers
            .into_iter()
            .find(|&pos| {
                let nlen = u16::from_le_bytes([shadowed[pos + 28], shadowed[pos + 29]]) as usize;
                &shadowed[pos + 46..pos + 46 + nlen] == b"res/a.txt"
            })
            .expect("first res/a.txt");
        if mode == 0 {
            let flags = u16::from_le_bytes([shadowed[first_a + 8], shadowed[first_a + 9]]) | 1;
            shadowed[first_a + 8..first_a + 10].copy_from_slice(&flags.to_le_bytes());
        } else {
            shadowed[first_a + 24..first_a + 28].copy_from_slice(&500_000_000u32.to_le_bytes());
        }
        assert!(inspect_apk_bytes(&shadowed, true, None).is_err());
        assert!(extract_icon_from_reader(&mut Cursor::new(&shadowed)).is_err());
        assert!(
            normalize_manifest_flags_from_reader(&mut Cursor::new(&shadowed), &parsed_manifest)
                .is_err()
        );
    }

    // 3. Duplicate AndroidManifest.xml
    let mut dup_manifest = write_zip_stored(&[
        ("AndroidManifest.xml", &manifest_axml),
        ("AndroidManifest.xm1", &manifest_axml),
        ("resources.arsc", &arsc),
        ("classes.dex", &dex),
        ("res/a.png", &png),
    ]);
    patch_exact_name(
        &mut dup_manifest,
        b"AndroidManifest.xm1",
        b"AndroidManifest.xml",
    );
    assert!(inspect_apk_bytes(&dup_manifest, true, None).is_err());
    assert!(extract_icon_from_reader(&mut Cursor::new(&dup_manifest)).is_err());
    assert!(
        normalize_manifest_flags_from_reader(&mut Cursor::new(&dup_manifest), &parsed_manifest)
            .is_err()
    );
    assert!(fast_resolve_label_from_reader(&mut Cursor::new(&dup_manifest)).is_err());

    // 4. Duplicate classes.dex
    let mut dup_dex = write_zip_stored(&[
        ("AndroidManifest.xml", &manifest_axml),
        ("resources.arsc", &arsc),
        ("classes.dex", &dex),
        ("classes.de1", &dex),
    ]);
    patch_exact_name(&mut dup_dex, b"classes.de1", b"classes.dex");
    assert!(inspect_apk_bytes(&dup_dex, true, None).is_err());

    // 5. Duplicate resources.arsc
    let mut dup_arsc = write_zip_stored(&[
        ("AndroidManifest.xml", &manifest_axml),
        ("resources.arsc", &arsc),
        ("resources.ars1", &arsc),
        ("classes.dex", &dex),
        ("res/a.png", &png),
    ]);
    patch_exact_name(&mut dup_arsc, b"resources.ars1", b"resources.arsc");
    assert!(inspect_apk_bytes(&dup_arsc, true, None).is_err());
    assert!(extract_icon_from_reader(&mut Cursor::new(&dup_arsc)).is_err());
    assert!(
        normalize_manifest_flags_from_reader(&mut Cursor::new(&dup_arsc), &parsed_manifest)
            .is_err()
    );
    assert!(fast_resolve_label_from_reader(&mut Cursor::new(&dup_arsc)).is_err());

    // 6. Info-ZIP 0x7075 Unicode Path Extra Field alias collision
    let mut alias_7075 = write_zip_stored(&[
        ("AndroidManifest.xml", &manifest_axml),
        ("alias_manifest_name", &manifest_axml),
        ("classes.dex", &dex),
    ]);
    let raw_alias = b"alias_manifest_name";
    let target_name = b"AndroidManifest.xml";
    let mut extra_7075 = Vec::new();
    extra_7075.extend_from_slice(&0x7075u16.to_le_bytes());
    extra_7075.extend_from_slice(&((5 + target_name.len()) as u16).to_le_bytes());
    extra_7075.push(1);
    extra_7075.extend_from_slice(&crc32fast::hash(raw_alias).to_le_bytes());
    extra_7075.extend_from_slice(target_name);
    append_cd_extra_to_zip32(&mut alias_7075, raw_alias, &extra_7075);
    let err_7075 = inspect_apk_bytes(&alias_7075, true, None).unwrap_err();
    assert!(err_7075.to_string().contains("duplicate"));

    // 7. CP437 vs UTF-8 alias collision ("caf\x82" with flags=0 vs "caf\xc3\xa9" with flags=0x800)
    let mut cp437_vs_utf8 = write_zip_stored(&[
        ("AndroidManifest.xml", &manifest_axml),
        ("classes.dex", &dex),
        ("caf1", b"a"),
        ("caf22", b"b"),
    ]);
    patch_exact_name(&mut cp437_vs_utf8, b"caf1", b"caf\x82");
    patch_exact_name(&mut cp437_vs_utf8, b"caf22", b"caf\xc3\xa9");
    let cd1 = find_cd_entry_by_name(&cp437_vs_utf8, b"caf\x82");
    let f1 = u16::from_le_bytes([cp437_vs_utf8[cd1 + 8], cp437_vs_utf8[cd1 + 9]]) & !(1 << 11);
    cp437_vs_utf8[cd1 + 8..cd1 + 10].copy_from_slice(&f1.to_le_bytes());
    let cd2 = find_cd_entry_by_name(&cp437_vs_utf8, b"caf\xc3\xa9");
    let f2 = u16::from_le_bytes([cp437_vs_utf8[cd2 + 8], cp437_vs_utf8[cd2 + 9]]) | (1 << 11);
    cp437_vs_utf8[cd2 + 8..cd2 + 10].copy_from_slice(&f2.to_le_bytes());
    let err_cp437 = inspect_apk_bytes(&cp437_vs_utf8, true, None).unwrap_err();
    assert!(err_cp437.to_string().contains("duplicate"));
}

#[test]
fn test_zip64_needs_fallback_and_duplicate_rejection() {
    let manifest_axml = build_binary_xml(&[TestXmlElem {
        tag: "manifest",
        attrs: vec![("package", 3, 0, Some("sample.zip64"))],
        children: vec![TestXmlElem {
            tag: "application",
            attrs: vec![("label", 1, 0x7F03_0000, None)],
            children: vec![],
        }],
    }]);
    let arsc = build_arsc_table(
        &["Zip64Label"],
        &[build_type_chunk(3, &[(0, 3, 0, false)], 0, 0, [0; 4])],
        true,
    );

    // Fixture A: Compact CD-entry 0xFFFF_FFFF sentinel with 0x0001 Zip64 extra field
    let mut compact = write_zip_stored(&[
        ("AndroidManifest.xml", &manifest_axml),
        ("resources.arsc", &arsc),
        ("res/a.txt", b"1"),
        ("res/b.txt", b"2"),
    ]);
    let cd_arsc = find_cd_entry_by_name(&compact, b"resources.arsc");
    let real_comp = u64::from(u32::from_le_bytes([
        compact[cd_arsc + 20],
        compact[cd_arsc + 21],
        compact[cd_arsc + 22],
        compact[cd_arsc + 23],
    ]));
    let real_uncomp = u64::from(u32::from_le_bytes([
        compact[cd_arsc + 24],
        compact[cd_arsc + 25],
        compact[cd_arsc + 26],
        compact[cd_arsc + 27],
    ]));
    compact[cd_arsc + 20..cd_arsc + 24].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
    compact[cd_arsc + 24..cd_arsc + 28].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
    let mut z64_extra = Vec::new();
    z64_extra.extend_from_slice(&0x0001u16.to_le_bytes());
    z64_extra.extend_from_slice(&16u16.to_le_bytes());
    z64_extra.extend_from_slice(&real_uncomp.to_le_bytes());
    z64_extra.extend_from_slice(&real_comp.to_le_bytes());
    append_cd_extra_to_zip32(&mut compact, b"resources.arsc", &z64_extra);

    let scan = find_target_entries(
        &mut Cursor::new(&compact),
        &[
            (b"AndroidManifest.xml", 4 * 1024 * 1024),
            (b"resources.arsc", 64 * 1024 * 1024),
        ],
    )
    .expect("scan");
    assert!(matches!(scan, TargetedScan::NeedsFallback));
    assert_eq!(
        fast_resolve_label_from_reader(&mut Cursor::new(&compact)).expect("zip64 label"),
        "Zip64Label"
    );

    // Oversized 0x0001 Zip64 extra field rejected
    let mut oversized = compact.clone();
    let cd_over = find_cd_entry_by_name(&oversized, b"resources.arsc");
    let nlen = u16::from_le_bytes([oversized[cd_over + 28], oversized[cd_over + 29]]) as usize;
    let elen = u16::from_le_bytes([oversized[cd_over + 30], oversized[cd_over + 31]]) as usize;
    let extra_start = cd_over + 46 + nlen;
    assert_eq!(
        u16::from_le_bytes([oversized[extra_start], oversized[extra_start + 1]]),
        0x0001
    );
    assert!(elen >= 20);
    oversized[extra_start + 4..extra_start + 12]
        .copy_from_slice(&((64 * 1024 * 1024 + 1) as u64).to_le_bytes());
    assert!(fast_resolve_label_from_reader(&mut Cursor::new(&oversized)).is_err());

    // Duplicate non-target entry inside Zip64 NeedsFallback rejected by resolve_label
    let mut dup_compact = compact.clone();
    patch_exact_name(&mut dup_compact, b"res/b.txt", b"res/a.txt");
    assert!(
        fast_resolve_label_from_reader(&mut Cursor::new(&dup_compact))
            .unwrap_err()
            .to_string()
            .contains("duplicate")
    );

    // Fixture B: Full Zip64 EOCD + Locator (65_537 entries)
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut cursor);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        writer
            .start_file("AndroidManifest.xml", opts)
            .expect("start");
        writer.write_all(&manifest_axml).expect("write");
        writer.start_file("resources.arsc", opts).expect("start");
        writer.write_all(&arsc).expect("write");
        for i in 0..65_535usize {
            writer
                .start_file(format!("d/{i}"), opts)
                .expect("start dummy");
        }
        writer.finish().expect("finish zip64");
    }
    let mut zip64 = cursor.into_inner();
    let scan64 = find_target_entries(
        &mut Cursor::new(&zip64),
        &[
            (b"AndroidManifest.xml", 4 * 1024 * 1024),
            (b"resources.arsc", 64 * 1024 * 1024),
        ],
    )
    .expect("scan64");
    assert!(matches!(scan64, TargetedScan::NeedsFallback));
    assert_eq!(
        fast_resolve_label_from_reader(&mut Cursor::new(&zip64)).expect("zip64 65k label"),
        "Zip64Label"
    );
    let rep64 = inspect_apk_bytes(&zip64, false, None).expect("inspect zip64");
    assert_eq!(rep64.manifest.package, "sample.zip64");

    // Patch d/1 -> d/0 to introduce a duplicate inside the 65,537-entry Zip64 archive
    patch_exact_name(&mut zip64, b"d/1", b"d/0");
    assert!(
        inspect_apk_bytes(&zip64, false, None)
            .unwrap_err()
            .to_string()
            .contains("duplicate")
    );
    assert!(
        fast_resolve_label_from_reader(&mut Cursor::new(&zip64))
            .unwrap_err()
            .to_string()
            .contains("duplicate")
    );
}

#[test]
fn test_manifest_direct_boot_aware_inheritance() {
    let xml_empty_app = format!(
        r#"<manifest xmlns:android="{ANDROID_NS}" package="p.pkg">
        <application android:directBootAware="">
            <activity android:name=".A1"/>
            <activity android:name=".A2" android:directBootAware=""/>
            <service android:name=".S1"/>
            <receiver android:name=".R1"/>
        </application></manifest>"#
    );
    let m1 = inspect_manifest(xml_empty_app.as_bytes()).expect("m1");
    assert_eq!(m1.activities[0].direct_boot_aware.as_deref(), Some(""));
    assert_eq!(m1.activities[1].direct_boot_aware.as_deref(), Some(""));
    assert_eq!(m1.services[0].direct_boot_aware, None);
    assert_eq!(m1.receivers[0].direct_boot_aware, None);

    let xml_true_app = format!(
        r#"<manifest xmlns:android="{ANDROID_NS}" package="p.pkg">
        <application android:directBootAware="true">
            <activity android:name=".A3" android:directBootAware=""/>
        </application></manifest>"#
    );
    let m2 = inspect_manifest(xml_true_app.as_bytes()).expect("m2");
    assert_eq!(m2.activities[0].direct_boot_aware.as_deref(), Some("true"));

    let xml_no_app = format!(
        r#"<manifest xmlns:android="{ANDROID_NS}" package="p.pkg">
        <application>
            <activity android:name=".A4" android:directBootAware=""/>
        </application></manifest>"#
    );
    let m3 = inspect_manifest(xml_no_app.as_bytes()).expect("m3");
    assert_eq!(m3.activities[0].direct_boot_aware, None);
}

#[test]
fn test_axml_metadata_dtype3_no_index_null_and_budget() {
    let manifest_axml = build_binary_xml_ns(&[NsXmlElem {
        tag: "manifest",
        attrs: vec![(false, "package", 3, 0, Some("sample.meta"))],
        children: vec![NsXmlElem {
            tag: "application",
            attrs: vec![],
            children: vec![NsXmlElem {
                tag: "meta-data",
                attrs: vec![
                    (true, "name", 3, 0, Some("k")),
                    (true, "value", 3, 0xFFFF_FFFF, None),
                ],
                children: vec![],
            }],
        }],
    }]);
    let m = inspect_manifest(&manifest_axml).expect("manifest");
    assert_eq!(m.application_metadata.len(), 1);
    assert_eq!(m.application_metadata[0].kind, "string");
    assert_eq!(m.application_metadata[0].value, MetaDataVal::Null);

    let json_val = serde_json::to_value(&m).expect("to_value");
    assert_eq!(
        json_val["application_metadata"][0]["value"],
        serde_json::Value::Null
    );
    let roundtrip: shiraz_apk::Manifest = serde_json::from_value(json_val).expect("roundtrip");
    assert_eq!(roundtrip.application_metadata[0].value, MetaDataVal::Null);

    let props = application_metadata(&m, "/app.apk", "/data").expect("props");
    assert_eq!(props.get("application.metadata.0.value"), Some(&None));
    let txt = application_metadata_properties(&props);
    assert!(txt.contains("application.metadata.0.kind=string\n"));
    assert!(!txt.contains("application.metadata.0.value="));

    // Byte budget accounting: MetaDataVal::Null counts as 4 bytes ("None")
    let big_val = "x".repeat(4096);
    let rem_val = "y".repeat(4095);
    let act_names: Vec<String> = (0..8).map(|i| format!(".A{i}")).collect();
    let build_with_tail = |tail_name: &'static str| -> Vec<u8> {
        let mut acts = Vec::new();
        for (i, name) in act_names.iter().enumerate() {
            let mut mchildren = Vec::new();
            let count = if i < 7 { 128 } else { 127 };
            for j in 0..count {
                let val_str = if i == 7 && j == 126 {
                    rem_val.as_str()
                } else {
                    big_val.as_str()
                };
                mchildren.push(NsXmlElem {
                    tag: "meta-data",
                    attrs: vec![
                        (true, "name", 3, 0, Some("k000")),
                        (true, "value", 3, 0, Some(val_str)),
                    ],
                    children: vec![],
                });
            }
            acts.push(NsXmlElem {
                tag: "activity",
                attrs: vec![(true, "name", 3, 0, Some(name.as_str()))],
                children: mchildren,
            });
        }
        acts.push(NsXmlElem {
            tag: "activity",
            attrs: vec![(true, "name", 3, 0, Some(".ATail"))],
            children: vec![NsXmlElem {
                tag: "meta-data",
                attrs: vec![
                    (true, "name", 3, 0, Some(tail_name)),
                    (true, "value", 3, 0xFFFF_FFFF, None),
                ],
                children: vec![],
            }],
        });
        build_binary_xml_ns(&[NsXmlElem {
            tag: "manifest",
            attrs: vec![(false, "package", 3, 0, Some("sample.budget"))],
            children: vec![NsXmlElem {
                tag: "application",
                attrs: vec![],
                children: acts,
            }],
        }])
    };
    // 7*128 + 126 = 1022 entries * 4100 + 1 * 4099 = 4,194,299 bytes (4 MiB = 4,194,304 -> 5 bytes left)
    // "a" (1) + Null (4) = 5 -> exactly 4,194,304 (fits!)
    // "ab" (2) + Null (4) = 6 -> 4,194,305 (exceeds!)
    assert!(inspect_manifest(&build_with_tail("a")).is_ok());
    assert!(
        inspect_manifest(&build_with_tail("ab"))
            .unwrap_err()
            .to_string()
            .contains("budget")
    );
}

#[test]
fn test_plain_xml_attribute_whitespace_and_xml10_chars() {
    let xml_ws = format!(
        "<manifest xmlns:android=\"{ANDROID_NS}\" package=\"p.ws\">\
        <application android:label=\"a\nb\tc\r\nd\re\" android:name=\"A\n&#10;B\t&#9;C\r\n&#13;&#10;D\r\"/>\
        </manifest>"
    );
    let m = inspect_manifest(xml_ws.as_bytes()).expect("ws manifest");
    assert_eq!(m.application_label.as_deref(), Some("a b c d e"));
    assert_eq!(
        m.application_class.as_deref(),
        Some("p.ws.A \nB \tC \r\nD ")
    );

    // Valid edge XML 1.0 char references
    let xml_ok = format!(
        "<manifest xmlns:android=\"{ANDROID_NS}\" package=\"p.ok\">\
        <application android:label=\"&#x20;&#x9;&#xA;&#xD;&#xFDD0;&#x10FFFF;\"/>\
        </manifest>"
    );
    let m_ok = inspect_manifest(xml_ok.as_bytes()).expect("ok xml10");
    assert_eq!(
        m_ok.application_label.as_deref(),
        Some(" \t\n\r\u{FDD0}\u{10FFFF}")
    );

    // Reject illegal XML 1.0 character references & malformed numeric entities
    for bad_ref in [
        "&#x0;",
        "&#0;",
        "&#x1;",
        "&#11;",
        "&#12;",
        "&#x1F;",
        "&#xD800;",
        "&#xFFFE;",
        "&#xFFFF;",
        "&#x110000;",
        "&#+10;",
        "&#x+A;",
    ] {
        let doc = format!(
            "<manifest xmlns:android=\"{ANDROID_NS}\" package=\"p.bad\">\
            <application android:label=\"a{bad_ref}b\"/></manifest>"
        );
        assert!(
            parse_plain_xml(doc.as_bytes()).is_err(),
            "expected error for {bad_ref}"
        );
    }

    // Reject literal illegal XML 1.0 chars in attribute, text, comment, CDATA, PI
    for bad_ch in ["\x01", "\x0B", "\u{FFFE}"] {
        let samples = [
            format!(
                "<manifest package=\"p\"><application android:label=\"a{bad_ch}b\"/></manifest>"
            ),
            format!("<manifest package=\"p\">a{bad_ch}b</manifest>"),
            format!("<manifest package=\"p\"><!-- a{bad_ch}b --></manifest>"),
            format!("<manifest package=\"p\"><![CDATA[a{bad_ch}b]]></manifest>"),
            format!("<?pi a{bad_ch}b?><manifest package=\"p\"/>"),
        ];
        for s in samples {
            assert!(parse_plain_xml(s.as_bytes()).is_err());
        }
    }
}

#[test]
fn test_fast_inspect_and_flags_cache_with_temp_root() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let cache_root = tmp.path().join("cache");
    let apk_path = tmp.path().join("cached.apk");

    let dex = dex_fixture();
    let arsc = build_arsc_table(
        &[":worker"],
        &[build_type_chunk(
            1,
            &[(0, 18, 1, false), (1, 3, 0, false)],
            0,
            0,
            [0; 4],
        )],
        true,
    );
    let manifest_xml = format!(
        r#"<manifest xmlns:android="{ANDROID_NS}" package="sample.cache">
        <application><service android:name=".Svc" android:enabled="@0x7f010000" android:process="@0x7f010001"/></application>
        </manifest>"#
    );
    let apk1 = write_zip_stored(&[
        ("AndroidManifest.xml", manifest_xml.as_bytes()),
        ("resources.arsc", &arsc),
        ("classes.dex", &dex),
    ]);
    std::fs::write(&apk_path, &apk1).expect("write apk1");

    // 1. inspect_apk_path_with_cache: require_dex=true vs false creates distinct cache keys
    let rep_dex =
        inspect_apk_path_with_cache(&apk_path, true, Some(&cache_root)).expect("rep true");
    let rep_nodex =
        inspect_apk_path_with_cache(&apk_path, false, Some(&cache_root)).expect("rep false");
    assert_eq!(rep_dex.apk_sha256, rep_nodex.apk_sha256);

    let inspect_dir = cache_root.join("shiraz").join("inspect");
    let inspect_files: Vec<_> = std::fs::read_dir(&inspect_dir)
        .expect("read inspect dir")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .collect();
    assert_eq!(inspect_files.len(), 2);
    assert!(
        inspect_files
            .iter()
            .all(|p| !p.file_name().unwrap().to_string_lossy().contains(".tmp."))
    );

    // 2. Verify cache hit actually serves cached JSON, then corrupt JSON recovers cleanly
    for p in &inspect_files {
        let raw = std::fs::read_to_string(p).expect("read cache");
        let mut val: serde_json::Value = serde_json::from_str(&raw).expect("json");
        val["report"]["apk_sha256"] =
            serde_json::json!("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
        std::fs::write(p, serde_json::to_vec(&val).unwrap()).expect("write sentinel");
    }
    let hit = inspect_apk_path_with_cache(&apk_path, true, Some(&cache_root)).expect("cache hit");
    assert_eq!(
        hit.apk_sha256,
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
    );

    for p in &inspect_files {
        std::fs::write(p, b"{corrupt json").expect("corrupt cache");
    }
    let recovered =
        inspect_apk_path_with_cache(&apk_path, true, Some(&cache_root)).expect("recovered");
    assert_eq!(recovered.apk_sha256, rep_dex.apk_sha256);

    // 3. normalize_manifest_flags_with_cache: hit, corrupt fallback, and invalidation
    let parsed_m = inspect_manifest(manifest_xml.as_bytes()).expect("manifest");
    let norm1 = normalize_manifest_flags_with_cache(&apk_path, &parsed_m, Some(&cache_root))
        .expect("norm1");
    assert_eq!(norm1.services[0].enabled.as_deref(), Some("true"));
    assert_eq!(norm1.services[0].process, ":worker");

    let flags_dir = cache_root.join("shiraz").join("manifest_flags");
    let flags_files: Vec<_> = std::fs::read_dir(&flags_dir)
        .expect("read flags dir")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .collect();
    assert_eq!(flags_files.len(), 1);
    assert!(
        !flags_files[0]
            .file_name()
            .unwrap()
            .to_string_lossy()
            .contains(".tmp.")
    );

    // Modify cached value to prove cache hit is served
    let mut fval: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&flags_files[0]).unwrap()).unwrap();
    fval["values"][0][2] = serde_json::json!("false");
    std::fs::write(&flags_files[0], serde_json::to_vec(&fval).unwrap()).unwrap();
    let norm_hit = normalize_manifest_flags_with_cache(&apk_path, &parsed_m, Some(&cache_root))
        .expect("norm hit");
    assert_eq!(norm_hit.services[0].enabled.as_deref(), Some("false"));

    // Corrupt flags cache -> recovers real value
    std::fs::write(&flags_files[0], b"not-json").unwrap();
    let norm_rec = normalize_manifest_flags_with_cache(&apk_path, &parsed_m, Some(&cache_root))
        .expect("norm rec");
    assert_eq!(norm_rec.services[0].enabled.as_deref(), Some("true"));

    // 4. Rewriting APK with new size invalidates both inspect & flags caches
    let arsc2 = build_arsc_table(
        &[":worker2"],
        &[build_type_chunk(
            1,
            &[(0, 18, 0, false), (1, 3, 0, false)],
            0,
            0,
            [0; 4],
        )],
        true,
    );
    let apk2 = write_zip_stored(&[
        ("AndroidManifest.xml", manifest_xml.as_bytes()),
        ("resources.arsc", &arsc2),
        ("classes.dex", &dex),
        ("extra/pad.txt", b"padding"),
    ]);
    std::fs::write(&apk_path, &apk2).expect("rewrite apk2");
    let rep2 = inspect_apk_path_with_cache(&apk_path, true, Some(&cache_root)).expect("rep2");
    assert_ne!(rep2.apk_sha256, rep_dex.apk_sha256);
    let norm2 = normalize_manifest_flags_with_cache(&apk_path, &parsed_m, Some(&cache_root))
        .expect("norm2");
    assert_eq!(norm2.services[0].enabled.as_deref(), Some("false"));
    assert_eq!(norm2.services[0].process, ":worker2");

    // 5. Concurrent multi-thread writes leave zero .tmp. files and zero errors
    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| {
                let r = inspect_apk_path_with_cache(&apk_path, true, Some(&cache_root))
                    .expect("concurrent inspect");
                assert_eq!(r.apk_sha256, rep2.apk_sha256);
                let n =
                    normalize_manifest_flags_with_cache(&apk_path, &parsed_m, Some(&cache_root))
                        .expect("concurrent flags");
                assert_eq!(n.services[0].process, ":worker2");
            });
        }
    });
    for dir in [&inspect_dir, &flags_dir] {
        for entry in std::fs::read_dir(dir).expect("read dir").flatten() {
            assert!(
                !entry.file_name().to_string_lossy().contains(".tmp."),
                "stray tmp file: {:?}",
                entry.path()
            );
        }
    }
}

#[test]
fn test_inspect_mem_cache_detects_same_size_same_mtime_cache_rewrite() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let cache_root = tmp.path().join("cache");
    let apk_path = tmp.path().join("cached.apk");
    let manifest_xml = r#"<manifest xmlns:android="http://schemas.android.com/apk/res/android" package="sample.cache.rewrite"><application/></manifest>"#;
    let apk = write_zip_stored(&[
        ("AndroidManifest.xml", manifest_xml.as_bytes()),
        ("classes.dex", &dex_fixture()),
    ]);
    std::fs::write(&apk_path, &apk).expect("write apk");

    // Populate the on-disk and in-memory inspect caches.
    let first =
        inspect_apk_path_with_cache(&apk_path, true, Some(&cache_root)).expect("first inspect");
    let inspect_dir = cache_root.join("shiraz").join("inspect");
    let cache_files: Vec<_> = std::fs::read_dir(&inspect_dir)
        .expect("read inspect dir")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .collect();
    assert_eq!(cache_files.len(), 1);
    let cache_file = &cache_files[0];

    // Rewrite the cache file in place with a same-length sentinel and restore its
    // original mtime, so size and mtime are identical to the cached entry. This is
    // deterministic and does not depend on the filesystem timestamp resolution.
    let before = std::fs::metadata(cache_file).expect("cache metadata");
    let original_mtime = before.modified().expect("cache mtime");
    let raw = std::fs::read_to_string(cache_file).expect("read cache");
    let mut val: serde_json::Value = serde_json::from_str(&raw).expect("json");
    let sentinel = "b".repeat(64);
    assert_ne!(first.apk_sha256, sentinel);
    val["report"]["apk_sha256"] = serde_json::json!(sentinel);
    let rewritten = serde_json::to_vec(&val).expect("serialize sentinel");
    assert_eq!(rewritten.len() as u64, before.len());
    std::fs::write(cache_file, &rewritten).expect("rewrite cache");
    std::fs::File::options()
        .write(true)
        .open(cache_file)
        .expect("open cache")
        .set_modified(original_mtime)
        .expect("restore mtime");
    let after = std::fs::metadata(cache_file).expect("cache metadata after");
    assert_eq!(after.len(), before.len());
    assert_eq!(after.modified().expect("mtime after"), original_mtime);

    let hit = inspect_apk_path_with_cache(&apk_path, true, Some(&cache_root)).expect("cache hit");
    assert_eq!(hit.apk_sha256, sentinel);

    // Unchanged cache file: the refreshed in-memory entry is still served.
    let again = inspect_apk_path_with_cache(&apk_path, true, Some(&cache_root)).expect("again");
    assert_eq!(again.apk_sha256, sentinel);
}

#[test]
fn test_zip_stub_trailing_and_0x7075_targeted_resolve_label() {
    let png = [b"\x89PNG\r\n\x1a\n".as_slice(), &[0u8; 24]].concat();
    let dex = dex_fixture();
    let manifest_axml = build_binary_xml_ns(&[NsXmlElem {
        tag: "manifest",
        attrs: vec![(false, "package", 3, 0, Some("sample.stub"))],
        children: vec![NsXmlElem {
            tag: "application",
            attrs: vec![
                (true, "icon", 1, 0x7F01_0000, None),
                (true, "label", 1, 0x7F03_0000, None),
            ],
            children: vec![NsXmlElem {
                tag: "service",
                attrs: vec![
                    (true, "name", 3, 0, Some(".Svc")),
                    (true, "enabled", 1, 0x7F02_0000, None),
                ],
                children: vec![],
            }],
        }],
    }]);
    let arsc = build_arsc_table(
        &["res/a.png", "StubLabel"],
        &[
            build_type_chunk(1, &[(0, 3, 0, false)], 160, 0, [0; 4]),
            build_type_chunk(2, &[(0, 18, 1, false)], 0, 0, [0; 4]),
            build_type_chunk(3, &[(0, 3, 1, false)], 0, 0, [0; 4]),
        ],
        true,
    );
    let parsed_manifest = inspect_manifest(&manifest_axml).expect("manifest");

    let stored_apk = write_zip_stored(&[
        ("AndroidManifest.xml", &manifest_axml),
        ("resources.arsc", &arsc),
        ("classes.dex", &dex),
        ("res/a.png", &png),
    ]);
    let deflated_apk = write_zip(&[
        ("AndroidManifest.xml", &manifest_axml),
        ("resources.arsc", &arsc),
        ("classes.dex", &dex),
        ("res/a.png", &png),
    ]);

    let tmp = tempfile::tempdir().expect("tempdir");

    // 1. Prepended stub bytes (archive_offset > 0) for both STORED and DEFLATED Zip32 APKs
    for (kind, base) in [("stored", &stored_apk), ("deflated", &deflated_apk)] {
        for stub in [
            b"#!/bin/sh\necho stub\n".as_slice(),
            b"STUB_BYTES_12345".as_slice(),
        ] {
            let mut stubbed = Vec::with_capacity(stub.len() + base.len());
            stubbed.extend_from_slice(stub);
            stubbed.extend_from_slice(base);

            let apk_path = tmp.path().join(format!("{kind}_stub.apk"));
            std::fs::write(&apk_path, &stubbed).expect("write stubbed");

            assert_eq!(
                fast_resolve_label_from_reader(&mut Cursor::new(&stubbed)).expect("reader label"),
                "StubLabel"
            );
            assert_eq!(resolve_label(&apk_path).expect("path label"), "StubLabel");

            let rep = inspect_apk_bytes(&stubbed, true, None).expect("inspect stubbed");
            assert_eq!(rep.manifest.package, "sample.stub");

            let (rec, _) =
                extract_icon_from_reader(&mut Cursor::new(&stubbed)).expect("extract_icon");
            assert_eq!(rec.image.as_deref(), Some("icon.png"));

            let norm =
                normalize_manifest_flags_from_reader(&mut Cursor::new(&stubbed), &parsed_manifest)
                    .expect("normalize_manifest_flags");
            assert_eq!(norm.services[0].enabled.as_deref(), Some("true"));
        }
    }

    // 2. Trailing bytes after EOCD (<= tail.len()), including fake PK\x05\x06 in trailing junk
    for suffix in [
        b"TRAILING_JUNK_BYTES".as_slice(),
        [b"PK\x05\x06".as_slice(), &[0x11u8; 24]]
            .concat()
            .as_slice(),
    ] {
        let mut trailed = deflated_apk.clone();
        trailed.extend_from_slice(suffix);
        assert_eq!(
            fast_resolve_label_from_reader(&mut Cursor::new(&trailed)).expect("trailed label"),
            "StubLabel"
        );
        let rep = inspect_apk_bytes(&trailed, true, None).expect("inspect trailed");
        assert_eq!(rep.manifest.package, "sample.stub");
    }

    // 3. Combined prepended stub + trailing bytes
    let mut combo = b"STUB_123".to_vec();
    combo.extend_from_slice(&deflated_apk);
    combo.extend_from_slice(b"TRAIL_456");
    assert_eq!(
        fast_resolve_label_from_reader(&mut Cursor::new(&combo)).expect("combo label"),
        "StubLabel"
    );
    assert_eq!(
        inspect_apk_bytes(&combo, true, None)
            .expect("combo inspect")
            .manifest
            .package,
        "sample.stub"
    );

    // 4. 0x7075 Unicode Path Extra Field resolution, duplicate rejection, and bad CRC rejection
    let make_7075_extra = |raw_name: &[u8], utf8_name: &[u8], crc: u32| -> Vec<u8> {
        let mut extra = Vec::new();
        extra.extend_from_slice(&0x7075u16.to_le_bytes());
        extra.extend_from_slice(&((5 + utf8_name.len()) as u16).to_le_bytes());
        extra.push(1);
        extra.extend_from_slice(&crc.to_le_bytes());
        extra.extend_from_slice(utf8_name);
        let _ = raw_name;
        extra
    };

    let mut only_7075 = write_zip_stored(&[
        ("alias_manifest_name", &manifest_axml),
        ("alias_arsc_name", &arsc),
        ("classes.dex", &dex),
    ]);
    append_cd_extra_to_zip32(
        &mut only_7075,
        b"alias_manifest_name",
        &make_7075_extra(
            b"alias_manifest_name",
            b"AndroidManifest.xml",
            crc32fast::hash(b"alias_manifest_name"),
        ),
    );
    append_cd_extra_to_zip32(
        &mut only_7075,
        b"alias_arsc_name",
        &make_7075_extra(
            b"alias_arsc_name",
            b"resources.arsc",
            crc32fast::hash(b"alias_arsc_name"),
        ),
    );
    assert_eq!(
        fast_resolve_label_from_reader(&mut Cursor::new(&only_7075)).expect("only_7075 label"),
        "StubLabel"
    );
    assert_eq!(
        inspect_apk_bytes(&only_7075, true, None)
            .expect("only_7075 inspect")
            .manifest
            .package,
        "sample.stub"
    );

    let mut dup_7075_manifest = write_zip_stored(&[
        ("AndroidManifest.xml", &manifest_axml),
        ("alias_manifest_name", &manifest_axml),
        ("resources.arsc", &arsc),
    ]);
    append_cd_extra_to_zip32(
        &mut dup_7075_manifest,
        b"alias_manifest_name",
        &make_7075_extra(
            b"alias_manifest_name",
            b"AndroidManifest.xml",
            crc32fast::hash(b"alias_manifest_name"),
        ),
    );
    let err_dup_m = fast_resolve_label_from_reader(&mut Cursor::new(&dup_7075_manifest))
        .unwrap_err()
        .to_string();
    assert!(err_dup_m.contains("duplicate"), "err={err_dup_m}");
    assert!(inspect_apk_bytes(&dup_7075_manifest, false, None).is_err());

    let mut dup_7075_arsc = write_zip_stored(&[
        ("AndroidManifest.xml", &manifest_axml),
        ("resources.arsc", &arsc),
        ("alias_arsc_name", &arsc),
    ]);
    append_cd_extra_to_zip32(
        &mut dup_7075_arsc,
        b"alias_arsc_name",
        &make_7075_extra(
            b"alias_arsc_name",
            b"resources.arsc",
            crc32fast::hash(b"alias_arsc_name"),
        ),
    );
    let err_dup_a = fast_resolve_label_from_reader(&mut Cursor::new(&dup_7075_arsc))
        .unwrap_err()
        .to_string();
    assert!(err_dup_a.contains("duplicate"), "err={err_dup_a}");

    let mut bad_crc_7075 = write_zip_stored(&[
        ("alias_manifest_name", &manifest_axml),
        ("resources.arsc", &arsc),
    ]);
    append_cd_extra_to_zip32(
        &mut bad_crc_7075,
        b"alias_manifest_name",
        &make_7075_extra(b"alias_manifest_name", b"AndroidManifest.xml", 0xDEAD_BEEF),
    );
    assert!(fast_resolve_label_from_reader(&mut Cursor::new(&bad_crc_7075)).is_err());
    assert!(inspect_apk_bytes(&bad_crc_7075, false, None).is_err());
}

#[test]
fn test_dex_041_provider_dedup_and_extract_native_libs() {
    let mut dex041 = dex_fixture();
    dex041[..8].copy_from_slice(b"dex\n041\0");
    let parsed_dex = shiraz_apk::Dex::parse(&dex041).expect("dex 041 should parse");
    assert_eq!(parsed_dex.defined.len(), 1);

    let xml = format!(
        r#"<manifest xmlns:android="{ANDROID_NS}" package="org.mozilla.fenix">
            <application android:extractNativeLibs="true">
                <provider android:name="androidx.startup.InitializationProvider" android:authorities="org.mozilla.fenix.androidx-startup">
                    <meta-data android:name="androidx.work.WorkManagerInitializer" android:value="androidx.startup"/>
                </provider>
                <provider android:name="androidx.startup.InitializationProvider" android:authorities="org.mozilla.fenix.androidx-startup"/>
                <provider android:name=".OtherProvider" android:authorities="org.mozilla.fenix.other"/>
            </application>
        </manifest>"#
    );
    let m = inspect_manifest(xml.as_bytes()).expect("manifest");
    assert_eq!(m.application_extract_native_libs.as_deref(), Some("true"));
    assert_eq!(m.providers.len(), 2);
    assert_eq!(
        m.providers[0].name,
        "androidx.startup.InitializationProvider"
    );
    assert_eq!(m.providers[0].metadata.len(), 1);
    assert_eq!(m.providers[1].name, "org.mozilla.fenix.OtherProvider");

    let serialized_present = serde_json::to_value(&m).expect("serialize");
    assert!(
        serialized_present
            .get("application_extract_native_libs")
            .is_none()
    );

    let xml_omit = format!(
        r#"<manifest xmlns:android="{ANDROID_NS}" package="org.mozilla.fenix">
            <application/>
        </manifest>"#
    );
    let m_omit = inspect_manifest(xml_omit.as_bytes()).expect("omit extractNativeLibs");
    assert_eq!(m_omit.application_extract_native_libs, None);
    let serialized = serde_json::to_value(&m_omit).expect("serialize");
    assert!(serialized.get("application_extract_native_libs").is_none());

    let xml_bad = format!(
        r#"<manifest xmlns:android="{ANDROID_NS}" package="org.mozilla.fenix">
            <application android:extractNativeLibs="maybe"/>
        </manifest>"#
    );
    assert!(inspect_manifest(xml_bad.as_bytes()).is_err());
}

#[test]
fn explicit_export_required_for_filtered_android_12_components() {
    for tag in ["activity", "activity-alias", "service", "receiver"] {
        let xml = format!(
            r#"<manifest xmlns:android="http://schemas.android.com/apk/res/android" package="test.exported">
            <uses-sdk android:targetSdkVersion="32"/>
            <application><activity android:name=".Main"/>
            <{tag} android:name=".Filtered" android:targetActivity=".Main">
                <intent-filter><action android:name="test.EVENT"/></intent-filter>
            </{tag}></application></manifest>"#
        );
        let err = inspect_manifest(xml.as_bytes()).unwrap_err();
        assert!(err.to_string().contains("android:exported"));
        inspect_manifest(xml.replace("32", "30").as_bytes()).unwrap();
        inspect_manifest(
            xml.replace(".Filtered\"", ".Filtered\" android:exported=\"false\"")
                .as_bytes(),
        )
        .unwrap();
    }
}

#[test]
fn profile_specific_resource_cache_does_not_leak_between_runs() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("app.apk");
    let xml = format!(
        r#"<manifest xmlns:android="{ANDROID_NS}" package="test.versioned">
        <permission android:name=".permission.LOCAL" android:protectionLevel="signature"/>
        <uses-permission android:name=".permission.LOCAL"/>
        <application><service android:name=".Svc" android:permission=".permission.LOCAL"
            android:enabled="@0x7f010000"/></application></manifest>"#
    );
    let parsed = inspect_manifest(xml.as_bytes()).unwrap();
    let permission = "test.versioned.permission.LOCAL";
    assert_eq!(parsed.permissions, [permission]);
    assert_eq!(
        parsed.defined_permissions[0].name.as_deref(),
        Some(permission)
    );
    assert_eq!(parsed.services[0].permission.as_deref(), Some(permission));
    let chunk = |sdk: u16, value| {
        let mut bytes = build_type_chunk(1, &[(0, 18, value, false)], 0, 0, [0; 4]);
        // ResTable_type header followed by ResTable_config.sdkVersion.
        bytes[44..46].copy_from_slice(&sdk.to_le_bytes());
        bytes
    };
    let arsc = build_arsc_table(&[], &[chunk(0, 0), chunk(32, 1), chunk(33, 0)], true);
    std::fs::write(
        &path,
        write_zip_stored(&[
            ("AndroidManifest.xml", xml.as_bytes()),
            ("resources.arsc", &arsc),
        ]),
    )
    .unwrap();
    for (sdk, expected) in [
        ("27", "false"),
        ("32", "true"),
        ("33", "false"),
        ("32", "true"),
    ] {
        let env = BTreeMap::from([
            ("SHIRAZ_FAST_INSPECT".to_owned(), "1".to_owned()),
            (
                "XDG_CACHE_HOME".to_owned(),
                dir.path().to_str().unwrap().to_owned(),
            ),
            ("SHIRAZ_USE_SDK".to_owned(), sdk.to_owned()),
        ]);
        let m = shiraz_apk::normalize_manifest_flags_with_env(&path, &parsed, &env).unwrap();
        assert_eq!(m.services[0].enabled.as_deref(), Some(expected));
    }
}

#[test]
fn profiling_metadata_is_separate_from_debugging() {
    for (children, enabled, shell) in [
        ("", None, None),
        (
            r#"<profileable android:shell="true"/>"#,
            Some("true"),
            Some("true"),
        ),
        (
            r#"<profileable android:enabled="false"/><profileable android:shell="true"/>"#,
            Some("false"),
            Some("false"),
        ),
        (r#"<profileable/>"#, Some("true"), Some("false")),
    ] {
        let xml = format!(
            r#"<manifest xmlns:android="http://schemas.android.com/apk/res/android" package="test.profile">
        <application android:debuggable="false">{children}</application></manifest>"#
        );
        let manifest = inspect_manifest(xml.as_bytes()).unwrap();
        let data = application_metadata(&manifest, "/app.apk", "/data").unwrap();
        assert_eq!(
            data.get("applicationInfo.profileable")
                .and_then(Option::as_deref),
            enabled
        );
        assert_eq!(
            data.get("applicationInfo.profileableByShell")
                .and_then(Option::as_deref),
            shell
        );
        assert_eq!(data["debuggable"].as_deref(), Some("false"));
    }
}
