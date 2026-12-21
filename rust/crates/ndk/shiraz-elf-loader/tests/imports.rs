// SPDX-License-Identifier: GPL-3.0-only
use shiraz_elf_loader::{
    elf64::{Elf, Error, Machine},
    reloc::Kind,
};

fn put<const N: usize>(bytes: &mut [u8], start: usize, value: [u8; N]) {
    bytes[start..start + N].copy_from_slice(&value);
}
fn word(bytes: &mut [u8], offset: usize, value: u64) {
    put(bytes, offset, value.to_le_bytes());
}
fn tag(bytes: &mut [u8], index: usize, key: u64, value: u64) {
    word(bytes, 0x100 + 16 * index, key);
    word(bytes, 0x108 + 16 * index, value);
}

// Deliberately stripped. One import, one RELA slot in zero-initialized memory,
// a GNU version requirement and no section headers.
fn shared_object() -> Vec<u8> {
    let mut b = vec![0; 0x500];
    put(&mut b, 0, *b"\x7fELF\x02\x01\x01");
    put(&mut b, 16, 3u16.to_le_bytes());
    put(&mut b, 18, 183u16.to_le_bytes());
    put(&mut b, 20, 1u32.to_le_bytes());
    word(&mut b, 32, 64);
    put(&mut b, 52, 64u16.to_le_bytes());
    put(&mut b, 54, 56u16.to_le_bytes());
    put(&mut b, 56, 2u16.to_le_bytes());
    for (p, ty, offset, size, mem) in [(64, 1u32, 0, 0x500, 0x580), (120, 2, 0x100, 0x100, 0x100)] {
        put(&mut b, p, ty.to_le_bytes());
        put(&mut b, p + 4, 6u32.to_le_bytes());
        word(&mut b, p + 8, offset);
        word(&mut b, p + 16, 0x1000 + offset);
        word(&mut b, p + 32, size);
        word(&mut b, p + 40, mem);
        word(&mut b, p + 48, 8);
    }
    let names = b"\0libandroid.so\0AAsset_open\0libconsumer.so\0V\0";
    put(&mut b, 0x200, *names);
    for (i, (k, v)) in [
        (1, 1),
        (5, 0x1200),
        (10, names.len() as u64),
        (14, 27),
        (6, 0x1300),
        (11, 24),
        (4, 0x1340),
        (7, 0x1380),
        (8, 24),
        (9, 24),
        (0x6fff_fff0, 0x1400),
        (0x6fff_fffe, 0x1410),
        (0x6fff_ffff, 1),
    ]
    .into_iter()
    .enumerate()
    {
        tag(&mut b, i, k, v);
    }
    put(&mut b, 0x318, 15u32.to_le_bytes());
    b[0x31c] = 0x22;
    put(&mut b, 0x340, 1u32.to_le_bytes());
    put(&mut b, 0x344, 2u32.to_le_bytes());
    word(&mut b, 0x380, 0x1500);
    word(&mut b, 0x388, (1 << 32) | 1026);
    put(&mut b, 0x390, (-24i64).to_le_bytes());
    put(&mut b, 0x402, 2u16.to_le_bytes());
    put(&mut b, 0x410, 1u16.to_le_bytes());
    put(&mut b, 0x412, 1u16.to_le_bytes());
    put(&mut b, 0x414, 1u32.to_le_bytes());
    put(&mut b, 0x418, 16u32.to_le_bytes());
    b[0x420] = b'V';
    put(&mut b, 0x426, 2u16.to_le_bytes());
    put(&mut b, 0x428, 42u32.to_le_bytes());
    b
}

#[test]
fn stripped_imports_include_version_owner_and_references() {
    let b = shared_object();
    let elf = Elf::parse(&b, 4096).unwrap();
    assert_eq!(elf.machine, Machine::Aarch64);
    assert_eq!((elf.first_page, elf.span), (0x1000, 4096));
    assert_eq!(elf.soname, Some("libconsumer.so"));
    assert_eq!(elf.needed, ["libandroid.so"]);
    let mut imports = elf.imports();
    let import = imports.next().unwrap();
    assert_eq!(import.symbol.name, "AAsset_open");
    assert!(import.symbol.is_weak());
    let version = import.symbol.version.unwrap();
    assert_eq!(version.name, "V");
    assert_eq!(version.library, Some("libandroid.so"));
    assert!(!version.hidden);
    assert_eq!(import.references, 1);
    assert!(imports.next().is_none());
    assert_eq!(elf.relocations[0].kind, Kind::JumpSlot);
    assert_eq!(elf.relocations[0].addend, -24);
}

#[test]
fn alternative_gnu_symbol_count_and_x86_64() {
    let mut b = shared_object();
    put(&mut b, 18, 62u16.to_le_bytes());
    word(&mut b, 0x388, (1 << 32) | 7);
    tag(&mut b, 6, 0x6fff_fef5, 0x1340);
    for (i, value) in [1u32, 1, 1, 7, 0, 0, 1, 1].into_iter().enumerate() {
        put(&mut b, 0x340 + i * 4, value.to_le_bytes());
    }
    let elf = Elf::parse(&b, 16384).unwrap();
    assert_eq!(elf.machine, Machine::X86_64);
    assert_eq!(elf.symbols.len(), 2);
    assert_eq!(elf.imports().count(), 1);
    assert_eq!(elf.relocations[0].kind, Kind::JumpSlot);
    put(&mut b, 0x358, u32::MAX.to_le_bytes());
    assert!(Elf::parse(&b, 4096).is_err());
}

#[test]
fn malformed_elf_tables_and_relocations_are_rejected() {
    let b = shared_object();
    for end in 0..b.len() {
        assert!(Elf::parse(&b[..end], 4096).is_err());
    }
    for page in [0, 1, 4095, 6000, 131072, u64::MAX] {
        assert!(Elf::parse(&b, page).is_err());
    }
    for (pos, value) in [
        (32, u64::MAX),
        (80, u64::MAX),
        (96, 0x590),
        (112, 3),
        (128, 0x80),
        (136, 0x1500),
        (0x118, 0x1500),
        (0x148, u64::MAX),
        (0x380, 0x1501),
        (0x380, 0x1580),
        (0x388, (2 << 32) | 1026),
        (0x388, (1 << 32) | 1027),
        (0x388, 37),
    ] {
        let mut bad = b.clone();
        word(&mut bad, pos, value);
        assert!(
            Elf::parse(&bad, 4096).is_err(),
            "offset {pos} value {value}"
        );
    }
    for (pos, value) in [
        (68, 7),
        (0x201, b'/'),
        (0x402, 3),
        (0x41c, 4),
        (0x420, b'W'),
    ] {
        let mut bad = b.clone();
        bad[pos] = value;
        assert!(Elf::parse(&bad, 4096).is_err(), "offset {pos}");
    }
    let mut bad = b.clone();
    tag(&mut bad, 13, 0x6fff_e000, 0);
    assert!(matches!(Elf::parse(&bad, 4096), Err(Error::Unsupported(_))));
    tag(&mut bad, 13, 5, 0x1200);
    assert!(matches!(Elf::parse(&bad, 4096), Err(Error::Invalid(_))));
    tag(&mut bad, 13, 0, 0);
    tag(&mut bad, 8, 8, 48);
    bad.copy_within(0x380..0x398, 0x398);
    assert!(matches!(
        Elf::parse(&bad, 4096),
        Err(Error::Invalid("duplicate relocation"))
    ));
}

#[test]
fn single_byte_changes_never_panic() {
    let mut bytes = shared_object();
    for i in 0..bytes.len() {
        let original = bytes[i];
        for v in [0, 1, 0x7f, 0x80, 0xff] {
            bytes[i] = v;
            let _ = Elf::parse(&bytes, 4096);
        }
        bytes[i] = original;
    }
}

/// Metadata inspection must explain unsupported loader features to the
/// imports example, without treating them as missing Android API names.
#[test]
fn dynamic_capabilities_and_segment_diagnostics() {
    for (key, value, reason) in [
        (15, 1, "library search path"),
        (29, 1, "library search path"),
        (22, 0, "text relocations"),
        (30, 4, "dynamic flags"),
        (0x6fff_fffb, 4, "dynamic flags"),
    ] {
        let mut b = shared_object();
        tag(&mut b, 13, key, value);
        let err = Elf::parse(&b, 4096).err().unwrap();
        assert_eq!(err, Error::Unsupported(reason));
        assert_eq!(err.to_string(), format!("unsupported ELF {reason}"));
    }
    for (flags, reason) in [
        (3u32, "interpreter"),
        (7, "thread-local storage"),
        (0x6474_e551, "executable stack"),
    ] {
        let mut b = shared_object();
        put(&mut b, 56, 3u16.to_le_bytes());
        put(&mut b, 176, flags.to_le_bytes());
        put(&mut b, 180, 1u32.to_le_bytes());
        assert_eq!(Elf::parse(&b, 4096).err(), Some(Error::Unsupported(reason)));
    }
    let mut b = shared_object();
    for index in 13..16 {
        tag(&mut b, index, 1, 1);
    }
    let err = Elf::parse(&b, 4096).err().unwrap();
    assert_eq!(err.to_string(), "invalid ELF unterminated dynamic table");
    assert_eq!(Error::Bounds.to_string(), "ELF range out of bounds");
    assert_eq!(
        Error::Limit("file size").to_string(),
        "ELF file size exceeds limit"
    );
    for ty in [6, 10] {
        let mut b = shared_object();
        b[0x31c] = 0x20 | ty;
        assert_eq!(
            Elf::parse(&b, 4096).err(),
            Some(Error::Unsupported("TLS or indirect function"))
        );
    }
}

#[test]
fn stack_unwind_and_relro_metadata_are_checked_against_the_image() {
    let mut b = shared_object();
    put(&mut b, 56, 3u16.to_le_bytes());
    put(&mut b, 176, 0x6474_e550u32.to_le_bytes());
    word(&mut b, 192, 0x1470);
    word(&mut b, 208, 12);
    Elf::parse(&b, 4096).unwrap();
    word(&mut b, 208, 8);
    assert_eq!(
        Elf::parse(&b, 4096).err(),
        Some(Error::Invalid("unwind header"))
    );
    put(&mut b, 176, 0x6474_e552u32.to_le_bytes());
    word(&mut b, 216, 8);
    Elf::parse(&b, 4096).unwrap();
    word(&mut b, 216, 0x1000);
    assert_eq!(
        Elf::parse(&b, 4096).err(),
        Some(Error::Invalid("RELRO range"))
    );
}
