// SPDX-License-Identifier: GPL-3.0-only
//! Golden byte-for-byte parity tests against `scripts/ostree_bundle.py`,
//! XZ/LZMA2 CRC64-XZ round-trip tests, and `SHIRAZFP` validation tests.

use shiraz_ostree::flatpak_header::{
    FLATPAK_BASE_HEADER_LEN, FlatpakBaseIndex, FlatpakDirRef, FlatpakFilesRootIndex,
    FlatpakPart0Index, decode_shirazfp, encode_shirazfp, has_flatpak_magic,
};
use shiraz_ostree::gvariant::{
    gv_array, gv_bool, gv_byte, gv_bytes, gv_dict_entry, gv_string, gv_tuple, gv_u32_be, gv_u32_le,
    gv_u64_be, gv_variant, ostree_varuint64, read_ostree_varuint64,
};
use shiraz_ostree::static_delta::{
    DeltaPartBuilder, S_IFLNK, S_IFREG, build_superblock, crc32_iso_hdlc, crc64_xz,
    ostree_commit_value, ostree_dirmeta_0755, ostree_dirmeta_bytes, ostree_dirtree_bytes,
    ostree_file_checksum, xz_decode, xz_encode_crc64,
};
use shiraz_ostree::{
    DEFAULT_RUNTIME_BRANCH, DEFAULT_RUNTIME_REPO, FLATPAK_BASE_MAGIC, FLATPAK_BASE_VERSION,
    OSTREE_OBJECT_DIR_META, OSTREE_OBJECT_DIR_TREE, OstreeError, base64_decode, base64_encode,
    flatpak_app_id, flatpak_desktop_entry, flatpak_metadata_ini, flatpak_metainfo_xml, hex_decode,
    hex_encode, ostree_checksum_b64, ostree_delta_part_key, sha256_bytes,
};

#[test]
fn app_id_and_metadata_match_python() {
    assert_eq!(
        flatpak_app_id("org.example.app"),
        "io.github.spectre_oss.shiraz.org_example_app"
    );
    assert_eq!(
        flatpak_app_id("123.start"),
        "io.github.spectre_oss.shiraz.p123_start"
    );
    assert_eq!(flatpak_app_id("---"), "io.github.spectre_oss.shiraz.app");

    let long_pkg = format!("{}end", "a.".repeat(150));
    let long_id = flatpak_app_id(&long_pkg);
    assert_eq!(long_id.len(), 255);
    assert!(long_id.ends_with("_1d74231be29b"));

    let app_id = flatpak_app_id("org.example.app");
    assert_eq!(
        flatpak_metadata_ini(&app_id, "x86_64", DEFAULT_RUNTIME_BRANCH, true),
        "[Application]\n\
         name=io.github.spectre_oss.shiraz.org_example_app\n\
         runtime=org.freedesktop.Platform/x86_64/24.08\n\
         command=shiraz-flatpak-run\n\
         \n\
         [Context]\n\
         shared=ipc;network;\n\
         sockets=wayland;fallback-x11;pulseaudio;\n\
         devices=dri;\n\
         filesystems=xdg-run/pipewire-0:ro;\n\
         \n\
         [Session Bus Policy]\n\
         org.freedesktop.Notifications=talk\n\
         org.freedesktop.portal.Desktop=talk\n"
    );
    assert_eq!(
        flatpak_metadata_ini(&app_id, "aarch64", DEFAULT_RUNTIME_BRANCH, false),
        "[Application]\n\
         name=io.github.spectre_oss.shiraz.org_example_app\n\
         runtime=org.freedesktop.Platform/aarch64/24.08\n\
         command=shiraz-flatpak-run\n\
         \n\
         [Context]\n\
         shared=ipc;\n\
         sockets=wayland;fallback-x11;pulseaudio;\n\
         devices=dri;\n\
         filesystems=xdg-run/pipewire-0:ro;\n\
         \n\
         [Session Bus Policy]\n\
         org.freedesktop.Notifications=talk\n\
         org.freedesktop.portal.Desktop=talk\n"
    );
    assert_eq!(
        flatpak_desktop_entry(&app_id, "My\\App\nLine\t2\r"),
        "[Desktop Entry]\n\
         Type=Application\n\
         Version=1.5\n\
         Name=My\\\\App\\nLine\\t2\\r (Shiraz)\n\
         Exec=shiraz-flatpak-run\n\
         Icon=io.github.spectre_oss.shiraz.org_example_app\n\
         Categories=Utility;\n\
         Terminal=false\n\
         X-Purism-FormFactor=Workstation;Mobile;\n"
    );
    assert_eq!(
        flatpak_metainfo_xml(&app_id, "A & B <C> \"D\" 'E'", "org.example.app", "1.2.3"),
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <component type=\"desktop-application\">\n\
         \x20 <id>io.github.spectre_oss.shiraz.org_example_app</id>\n\
         \x20 <metadata_license>CC0-1.0</metadata_license>\n\
         \x20 <project_license>GPL-3.0-only</project_license>\n\
         \x20 <name>A &amp; B &lt;C&gt; &quot;D&quot; &apos;E&apos; (Shiraz)</name>\n\
         \x20 <summary>Android app (org.example.app) packaged with Shiraz</summary>\n\
         \x20 <launchable type=\"desktop-id\">io.github.spectre_oss.shiraz.org_example_app.desktop</launchable>\n\
         \x20 <releases>\n\
         \x20   <release version=\"1.2.3\" />\n\
         \x20 </releases>\n\
         </component>\n"
    );
}

#[test]
fn gvariant_matches_python_golden_bytes() {
    let empty_tuple = gv_tuple(&[], None).expect("empty tuple");
    assert_eq!(hex_encode(&empty_tuple.data), "00");

    let fixed_tuple = gv_tuple(
        &[gv_byte(0x42), gv_u32_be(0x0102_0304), gv_bool(true)],
        None,
    )
    .expect("fixed tuple");
    assert_eq!(hex_encode(&fixed_tuple.data), "420000000102030401000000");

    let var_tuple = gv_tuple(
        &[
            gv_string("hello"),
            gv_u32_le(0xDEAD_BEEF),
            gv_string("world"),
            gv_bytes(&[0xAA, 0xBB]),
        ],
        None,
    )
    .expect("var tuple");
    assert_eq!(
        hex_encode(&var_tuple.data),
        "68656c6c6f000000efbeadde776f726c6400aabb1206"
    );

    let e1 = gv_dict_entry(&gv_string("k1"), &gv_variant(&gv_string("v1"))).expect("e1");
    let e2 = gv_dict_entry(
        &gv_string("k2"),
        &gv_variant(&gv_u64_be(0x0102_0304_0506_0708)),
    )
    .expect("e2");
    let dict_arr = gv_array("{sv}", 8, false, &[e1, e2]).expect("dict arr");
    assert_eq!(
        hex_encode(&dict_arr.data),
        "6b3100000000000076310000730300006b3200000000000001020304050607080074030e23"
    );

    let long_items: Vec<_> = (0..15).map(|_| gv_string(&"x".repeat(20))).collect();
    let long_arr = gv_array("s", 1, false, &long_items).expect("long arr");
    assert_eq!(
        hex_encode(&long_arr.data),
        concat!(
            "787878787878787878787878787878787878787800",
            "787878787878787878787878787878787878787800",
            "787878787878787878787878787878787878787800",
            "787878787878787878787878787878787878787800",
            "787878787878787878787878787878787878787800",
            "787878787878787878787878787878787878787800",
            "787878787878787878787878787878787878787800",
            "787878787878787878787878787878787878787800",
            "787878787878787878787878787878787878787800",
            "787878787878787878787878787878787878787800",
            "787878787878787878787878787878787878787800",
            "787878787878787878787878787878787878787800",
            "787878787878787878787878787878787878787800",
            "787878787878787878787878787878787878787800",
            "787878787878787878787878787878787878787800",
            "15002a003f00540069007e009300a800bd00d200e700fc00110126013b01"
        )
    );
}

#[test]
fn varuint64_matches_python_and_roundtrips() {
    let cases = [
        (0u64, "00"),
        (1, "01"),
        (127, "7f"),
        (128, "8001"),
        (300, "ac02"),
        (16384, "808001"),
        ((1u64 << 63) - 1, "ffffffffffffffff7f"),
    ];
    for (n, expected_hex) in cases {
        let encoded = ostree_varuint64(n);
        assert_eq!(hex_encode(&encoded), expected_hex);
        let (decoded, consumed) = read_ostree_varuint64(&encoded).expect("decode varuint64");
        assert_eq!(decoded, n);
        assert_eq!(consumed, encoded.len());
    }
    assert!(matches!(
        read_ostree_varuint64(&[0x80]),
        Err(OstreeError::Truncated(_))
    ));
}

#[test]
fn ostree_objects_delta_and_superblock_match_python_golden() {
    let app_id = flatpak_app_id("org.example.app");
    let dirmeta = ostree_dirmeta_bytes(0o040755, 0, 0).expect("dirmeta");
    assert_eq!(hex_encode(&dirmeta), "0000000000000000000041ed");
    assert_eq!(dirmeta, ostree_dirmeta_0755().expect("dirmeta 0755"));

    let file_csum =
        ostree_file_checksum(S_IFREG | 0o644, b"hello ostree\n", "", 0, 0).expect("file csum");
    assert_eq!(
        hex_encode(&file_csum),
        "cfffd52f38d14c87cf46e18d5260074421ba5961f0895954e9921f165f9c91db"
    );

    let sym_csum =
        ostree_file_checksum(S_IFLNK | 0o777, &[], "target/bin", 0, 0).expect("sym csum");
    assert_eq!(
        hex_encode(&sym_csum),
        "071ab4b200e39e6eddce2148da8faab41f6318c59ca7aa34b5fb5e7d79eb2e6c"
    );

    let sub_tree =
        ostree_dirtree_bytes(&[("z.txt", file_csum), ("a.txt", sym_csum)], &[]).expect("sub tree");
    assert_eq!(
        hex_encode(&sub_tree),
        "612e74787400071ab4b200e39e6eddce2148da8faab41f6318c59ca7aa34b5fb5e7d79eb2e6c067a2e74787400cfffd52f38d14c87cf46e18d5260074421ba5961f0895954e9921f165f9c91db06274e50"
    );

    let sub_tree_csum = sha256_bytes(&sub_tree);
    let dirmeta_csum = sha256_bytes(&dirmeta);
    assert_eq!(
        hex_encode(&dirmeta_csum),
        "446a0ef11b7cc167f3b603e585c7eeeeb675faa412d5ec73f62988eb0b6c5488"
    );

    let root_tree = ostree_dirtree_bytes(
        &[("README", file_csum)],
        &[
            ("sub", sub_tree_csum, dirmeta_csum),
            ("aaa", sub_tree_csum, dirmeta_csum),
        ],
    )
    .expect("root tree");
    assert_eq!(
        hex_encode(&root_tree),
        "524541444d4500cfffd52f38d14c87cf46e18d5260074421ba5961f0895954e9921f165f9c91db072861616100e48049e9f7f44718fc0d91211843aac3d88373993302c7e3a869bf69500a0a53446a0ef11b7cc167f3b603e585c7eeeeb675faa412d5ec73f62988eb0b6c5488240473756200e48049e9f7f44718fc0d91211843aac3d88373993302c7e3a869bf69500a0a53446a0ef11b7cc167f3b603e585c7eeeeb675faa412d5ec73f62988eb0b6c54882404468c29"
    );

    let mut part = DeltaPartBuilder::new();
    let dm = part.add_meta(OSTREE_OBJECT_DIR_META, &dirmeta);
    let fc = part
        .add_file(S_IFREG | 0o644, b"hello ostree\n", 0, 0)
        .expect("add file");
    let sc = part.add_symlink("target/bin", 0, 0).expect("add symlink");
    let st = part.add_meta(OSTREE_OBJECT_DIR_TREE, &sub_tree);
    let rt = part.add_meta(OSTREE_OBJECT_DIR_TREE, &root_tree);
    assert_eq!(dm, dirmeta_csum);
    assert_eq!(fc, file_csum);
    assert_eq!(sc, sym_csum);
    assert_eq!(st, sub_tree_csum);
    assert_eq!(
        hex_encode(&rt),
        "0afdd345629ee79cebfb990c21596a581cb9ea4077e457ae000c1de4c6851df3"
    );

    // Deduplication: re-adding an identical object must not change part size or objects.
    let size_before = part.uncompressed_size();
    assert_eq!(part.add_meta(OSTREE_OBJECT_DIR_META, &dirmeta), dm);
    assert_eq!(part.uncompressed_size(), size_before);

    let part_info = part.finish(false).expect("finish uncompressed");
    assert_eq!(part_info.part_bytes.len(), 352);
    assert_eq!(part_info.part_bytes[0], 0);
    assert_eq!(
        hex_encode(&part_info.sha256),
        "af704dafda555bbfd027c98568fc406d4ad640d11d01a1474c48e22ace6dfb76"
    );
    assert_eq!(
        hex_encode(&sha256_bytes(&part_info.objects)),
        "a3ee8ed1f56c700b5e99a5c24b4aeb30085097d205bc1966baf39d55b8a1ac3c"
    );

    let ref_name = format!("app/{app_id}/x86_64/stable");
    let meta_ini = flatpak_metadata_ini(&app_id, "x86_64", DEFAULT_RUNTIME_BRANCH, true);
    let commit = ostree_commit_value(
        &rt,
        &dm,
        &ref_name,
        &meta_ini,
        23,
        part_info.compressed_size,
        &format!("Export {app_id}"),
        1_700_000_000,
    )
    .expect("commit");
    let commit_sha = sha256_bytes(&commit.data);
    assert_eq!(
        hex_encode(&commit_sha),
        "ee8bfc1fcf225d406199076447447fd5b82885d56e511215d5be4b9a5d3c2fc0"
    );
    assert_eq!(
        ostree_checksum_b64(&commit_sha),
        "7ov8H88iXUBhmQdkR0R_1bgohdVuURIV1b5Lml08L8A"
    );
    assert_eq!(
        ostree_delta_part_key(&commit_sha, 0),
        "deltas/7o/v8H88iXUBhmQdkR0R_1bgohdVuURIV1b5Lml08L8A/0"
    );

    let sb = build_superblock(
        &ref_name,
        &meta_ini,
        &commit,
        &[part_info],
        1_700_000_000,
        DEFAULT_RUNTIME_REPO,
    )
    .expect("superblock");
    assert_eq!(sb.len(), 2124);
    assert_eq!(
        hex_encode(&sha256_bytes(&sb)),
        "e334c7bb3cd0d48bb947e57c30c002819145a369f2af51bcac2d7be07b099c3c"
    );
    assert_eq!(hex_encode(&sb[..16]), "666c617470616b00010089e500750800");
    assert!(has_flatpak_magic(&sb));
    assert!(!has_flatpak_magic(b"short"));
    assert!(!has_flatpak_magic(b"not-a-flatpak-bundle-at-all"));
}

#[test]
fn crc_and_xz_crc64_roundtrip_and_python_decode() {
    assert_eq!(crc32_iso_hdlc(b"123456789"), 0xCBF4_3926);
    assert_eq!(crc64_xz(b"123456789"), 0x995D_C9BB_DF19_39FA);

    // Decode Python's real LZMA2-compressed CRC64-XZ output
    let py_xz = hex_decode(
        "fd377a585a000004e6d6b4460200210116000000742fe5a3e009c3002d5d00399a09676c082e12b44e5810cd6c51853b7673bdda3e5e12a4b16e31aff0bfe2a368613fb9084c7ac523f75e810000000080894f266f962cf4000149c41300000013393bb5b1c467fb020000000004595a",
    )
    .expect("py xz hex");
    let py_decoded = xz_decode(&py_xz).expect("decode python xz");
    assert_eq!(py_decoded, b"shiraz ostree xz payload ".repeat(100));

    // Round-trip empty, small, and multi-chunk (>64 KiB) payloads through our CRC64-XZ encoder
    for payload in [
        Vec::new(),
        b"short payload".to_vec(),
        (0..140_000usize).map(|i| (i % 251) as u8).collect(),
    ] {
        let encoded = xz_encode_crc64(&payload);
        assert_eq!(&encoded[..6], b"\xfd7zXZ\x00");
        assert_eq!(&encoded[6..8], &[0x00, 0x04]); // CRC64-XZ check type
        assert_eq!(&encoded[encoded.len() - 2..], b"YZ");
        let decoded = xz_decode(&encoded).expect("decode rust xz");
        assert_eq!(decoded, payload);
    }

    // Compressed DeltaPartBuilder round-trips cleanly
    let mut part = DeltaPartBuilder::new();
    let dirmeta = ostree_dirmeta_0755().expect("dirmeta");
    part.add_meta(OSTREE_OBJECT_DIR_META, &dirmeta);
    part.add_file(S_IFREG | 0o755, b"#!/bin/sh\necho hi\n", 0, 0)
        .expect("add file");
    let comp = part.finish(true).expect("finish compressed");
    assert_eq!(comp.part_bytes[0], b'x');
    let raw_part = xz_decode(&comp.part_bytes[1..]).expect("decode compressed delta part");
    assert!(raw_part.windows(b"echo hi".len()).any(|w| w == b"echo hi"));
}

#[test]
fn base64_and_shirazfp_roundtrip_and_malformed_rejection() {
    for raw in [
        &b""[..],
        &b"f"[..],
        &b"fo"[..],
        &b"foo"[..],
        &b"foob"[..],
        &b"fooba"[..],
        &b"foobar"[..],
    ] {
        let enc = base64_encode(raw);
        let dec = base64_decode(&enc).expect("b64 decode");
        assert_eq!(dec, raw);
    }

    let zero_hex = hex_encode(&[0u8; 32]);
    let part0_bytes = b"x\xfd7zXZ\x00fake-part0-bytes".to_vec();
    let part0_sha = hex_encode(&sha256_bytes(&part0_bytes));
    let mut objects = vec![OSTREE_OBJECT_DIR_META];
    objects.extend_from_slice(&[0x11u8; 32]);

    let index = FlatpakBaseIndex {
        version: "0.1.0".to_string(),
        architecture: "x86_64".to_string(),
        digitalis: false,
        runtime_branch: DEFAULT_RUNTIME_BRANCH.to_string(),
        runtime_repo: DEFAULT_RUNTIME_REPO.to_string(),
        dirmeta_0755_sha256: zero_hex.clone(),
        installed_size: 42,
        part0: FlatpakPart0Index {
            compressed_size: part0_bytes.len() as u64,
            uncompressed_size: 100,
            sha256: part0_sha,
            objects_b64: base64_encode(&objects),
        },
        files_root: FlatpakFilesRootIndex {
            bin: FlatpakDirRef {
                tree: zero_hex.clone(),
                meta: zero_hex.clone(),
            },
            usr_bin: FlatpakDirRef {
                tree: zero_hex.clone(),
                meta: zero_hex.clone(),
            },
            usr_lib: FlatpakDirRef {
                tree: zero_hex.clone(),
                meta: zero_hex.clone(),
            },
            usr_art: FlatpakDirRef {
                tree: zero_hex.clone(),
                meta: zero_hex.clone(),
            },
            usr_share_shiraz_static_files: Vec::new(),
            usr_share_shiraz_static_dirs: Vec::new(),
            usr_share_other_dirs: Vec::new(),
        },
    };

    let encoded = encode_shirazfp(&index, &part0_bytes).expect("encode shirazfp");
    assert_eq!(&encoded[..8], FLATPAK_BASE_MAGIC);
    let decoded = decode_shirazfp(&encoded).expect("decode shirazfp");
    assert_eq!(decoded.version, FLATPAK_BASE_VERSION);
    assert_eq!(decoded.index, index);
    assert_eq!(decoded.part0_bytes, part0_bytes);

    // Malformed: truncated header
    assert!(matches!(
        decode_shirazfp(b"SHIRAZFP"),
        Err(OstreeError::Truncated(_))
    ));

    // Malformed: bad magic
    let mut bad_magic = encoded.clone();
    bad_magic[0] = b'X';
    assert!(matches!(
        decode_shirazfp(&bad_magic),
        Err(OstreeError::InvalidMagic)
    ));

    // Malformed: unsupported version
    let mut bad_ver = encoded.clone();
    bad_ver[8..12].copy_from_slice(&99u32.to_le_bytes());
    assert!(matches!(
        decode_shirazfp(&bad_ver),
        Err(OstreeError::UnsupportedVersion(99))
    ));

    // Malformed: index_len overflow/truncation
    let mut huge_len = encoded.clone();
    huge_len[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(decode_shirazfp(&huge_len).is_err());

    // Malformed: invalid JSON
    let mut bad_json = Vec::with_capacity(FLATPAK_BASE_HEADER_LEN + 4);
    bad_json.extend_from_slice(FLATPAK_BASE_MAGIC);
    bad_json.extend_from_slice(&FLATPAK_BASE_VERSION.to_le_bytes());
    bad_json.extend_from_slice(&4u32.to_le_bytes());
    bad_json.extend_from_slice(b"{bad");
    assert!(matches!(
        decode_shirazfp(&bad_json),
        Err(OstreeError::Json(_))
    ));

    // Malformed: truncated Part 0
    let truncated_part0 = &encoded[..encoded.len() - 1];
    assert!(matches!(
        decode_shirazfp(truncated_part0),
        Err(OstreeError::InvalidLength { .. })
    ));

    // Malformed: corrupted Part 0 byte
    let mut bad_sha = encoded.clone();
    let last = bad_sha.len() - 1;
    bad_sha[last] ^= 0xFF;
    assert!(matches!(
        decode_shirazfp(&bad_sha),
        Err(OstreeError::ChecksumMismatch { .. })
    ));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn rust_xz_crc64_decompresses_with_python_liblzma() {
    use std::io::Write;
    use std::process::{Command, Stdio};

    for payload in [
        Vec::new(),
        b"hello from shiraz-ostree xz crc64!\n".to_vec(),
        (0..140_000usize).map(|i| (i % 251) as u8).collect(),
    ] {
        let compressed = xz_encode_crc64(&payload);
        let mut child = Command::new("python3")
            .args([
                "-c",
                "import lzma, sys; sys.stdout.buffer.write(lzma.decompress(sys.stdin.buffer.read(), format=lzma.FORMAT_XZ))",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("spawn python3");
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(&compressed).expect("write xz to python3");
        }
        let output = child.wait_with_output().expect("wait python3");
        assert!(
            output.status.success(),
            "python3 lzma.decompress failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(output.stdout, payload);
    }
}
