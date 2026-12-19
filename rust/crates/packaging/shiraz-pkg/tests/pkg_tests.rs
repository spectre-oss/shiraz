// SPDX-License-Identifier: GPL-3.0-only
//! Integration tests for `shiraz-pkg`: AppImage (`SHIRAZ01`), Flatpak (`SHIRAZFP`), `.deb`,
//! macOS `.app` plist / sidecar ZIP, and Windows MSIX `AppxManifest.xml`.

use std::collections::BTreeMap;
use std::io::{Cursor, Read, Write};

use flate2::read::GzDecoder;
use shiraz_ostree::flatpak_header::{
    FlatpakBaseIndex, FlatpakDirRef, FlatpakFilesRootIndex, FlatpakPart0Index, encode_shirazfp,
    has_flatpak_magic,
};
use shiraz_ostree::static_delta::{DeltaPartBuilder, ostree_dirmeta_0755, ostree_dirtree_bytes};
use shiraz_ostree::{
    DEFAULT_RUNTIME_BRANCH, DEFAULT_RUNTIME_REPO, OSTREE_OBJECT_DIR_META, OSTREE_OBJECT_DIR_TREE,
    base64_encode, hex_encode,
};
use shiraz_pkg::appimage::{
    AppImageBuildOptions, AppImageMetadata, DigitalisLibEntry, DigitalisMetadata, FOOTER_LEN,
    FOOTER_MAGIC, assemble_appimage_bytes, assemble_appimage_from_apk, build_bundle_json,
    build_files_sha256_json, build_overlay_tar_gz, decode_shiraz01_footer, encode_shiraz01_footer,
    extract_shiraz01_payload, is_guest_liblog_collision, library_scan_order, needs_digitalis,
};
use shiraz_pkg::deb::{
    AR_MAGIC, DebConfig, build_deb_bytes, parse_ar_members, render_shiraz_web_service,
};
use shiraz_pkg::flatpak::{FlatpakBuildOptions, assemble_flatpak_from_base};
use shiraz_pkg::macos_bundle::{
    MacOsBundleConfig, MacOsEntitlements, MacOsSidecarManifest, SIDECAR_FORMAT,
    assemble_macos_sidecar_zip, render_entitlements_plist, render_info_plist, safe_bundle_stem,
};
use shiraz_pkg::sha256_hex;
use shiraz_pkg::windows_msix::{
    WindowsManifestJson, WindowsMsixConfig, is_system_dll, normalize_msix_version,
    render_appx_manifest, render_shiraz_manifest_json,
};
use tar::Archive;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

fn make_synthetic_apk(package: &str, extra_entries: &[(&str, &[u8])]) -> Vec<u8> {
    let manifest_xml = format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<manifest xmlns:android="http://schemas.android.com/apk/res/android" package="{package}" android:versionName="1.2.3">
  <uses-sdk android:minSdkVersion="21" android:targetSdkVersion="27" />
  <application android:name="{package}.MyApp" android:label="Sample App">
    <activity android:name="{package}.MainActivity">
      <intent-filter>
        <action android:name="android.intent.action.MAIN" />
        <category android:name="android.intent.category.LAUNCHER" />
      </intent-filter>
    </activity>
  </application>
</manifest>
"#
    );
    let mut buf = Vec::new();
    {
        let mut writer = ZipWriter::new(Cursor::new(&mut buf));
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        writer
            .start_file("AndroidManifest.xml", opts)
            .expect("start manifest");
        writer
            .write_all(manifest_xml.as_bytes())
            .expect("write manifest");
        for (name, data) in extra_entries {
            writer.start_file(*name, opts).expect("start extra");
            writer.write_all(data).expect("write extra");
        }
        writer.finish().expect("finish apk zip");
    }
    buf
}

fn make_elf_so(machine: u16) -> Vec<u8> {
    let mut bytes = vec![0u8; 64];
    bytes[0..7].copy_from_slice(b"\x7fELF\x02\x01\x01"); // ELF64, LE, EV_CURRENT
    bytes[16..18].copy_from_slice(&3u16.to_le_bytes()); // ET_DYN
    bytes[18..20].copy_from_slice(&machine.to_le_bytes());
    bytes[20..24].copy_from_slice(&1u32.to_le_bytes()); // e_version = EV_CURRENT
    bytes[52..54].copy_from_slice(&64u16.to_le_bytes()); // e_ehsize = 64
    bytes
}

fn make_synthetic_shirazfp(architecture: &str, digitalis: bool) -> Vec<u8> {
    let mut part0 = DeltaPartBuilder::new();
    let dirmeta_bytes = ostree_dirmeta_0755().expect("dirmeta");
    let dirmeta = part0.add_meta(OSTREE_OBJECT_DIR_META, &dirmeta_bytes);
    let empty_tree_bytes = ostree_dirtree_bytes(&[], &[]).expect("empty dirtree");
    let empty_tree = part0.add_meta(OSTREE_OBJECT_DIR_TREE, &empty_tree_bytes);
    let part_built = part0.finish(false).expect("finish part0");

    let empty_ref = || FlatpakDirRef {
        tree: hex_encode(&empty_tree),
        meta: hex_encode(&dirmeta),
    };
    let index = FlatpakBaseIndex {
        version: "0.1.0".to_owned(),
        architecture: architecture.to_owned(),
        digitalis,
        runtime_branch: DEFAULT_RUNTIME_BRANCH.to_owned(),
        runtime_repo: DEFAULT_RUNTIME_REPO.to_owned(),
        dirmeta_0755_sha256: hex_encode(&dirmeta),
        installed_size: 4096,
        part0: FlatpakPart0Index {
            compressed_size: part_built.compressed_size,
            uncompressed_size: part_built.uncompressed_size,
            sha256: hex_encode(&part_built.sha256),
            objects_b64: base64_encode(&part_built.objects),
        },
        files_root: FlatpakFilesRootIndex {
            bin: empty_ref(),
            usr_bin: empty_ref(),
            usr_lib: empty_ref(),
            usr_art: empty_ref(),
            usr_share_shiraz_static_files: Vec::new(),
            usr_share_shiraz_static_dirs: Vec::new(),
            usr_share_other_dirs: Vec::new(),
        },
    };
    encode_shirazfp(&index, &part_built.part_bytes).expect("encode shirazfp")
}

#[test]
fn shiraz01_footer_and_assemble_round_trip() {
    let base = b"\x7fELF-base-runtime-stub";
    let payload = b"synthetic-gzip-overlay-payload";

    let footer_bytes = encode_shiraz01_footer(payload).expect("encode footer");
    assert_eq!(footer_bytes.len(), FOOTER_LEN);
    assert_eq!(&footer_bytes[40..48], FOOTER_MAGIC);

    let image = assemble_appimage_bytes(base, payload).expect("assemble appimage");
    assert_eq!(image.len(), base.len() + payload.len() + FOOTER_LEN);

    let decoded = decode_shiraz01_footer(&image)
        .expect("decode footer")
        .expect("footer present");
    assert_eq!(decoded.payload_size, payload.len() as u64);
    assert_eq!(decoded.payload_offset, base.len() as u64);
    assert_eq!(decoded.file_size, image.len() as u64);
    assert_eq!(decoded.sha256_hex, sha256_hex(payload));

    let (_, extracted) = extract_shiraz01_payload(&image)
        .expect("extract payload")
        .expect("payload present");
    assert_eq!(extracted, payload);

    // Tampered payload byte must fail SHA-256 verification.
    let mut tampered = image.clone();
    tampered[base.len()] ^= 0xFF;
    let err = extract_shiraz01_payload(&tampered).expect_err("tamper must fail");
    assert!(err.to_string().contains("checksum mismatch"));
}

#[test]
fn appimage_liblog_collision_guard_matches_1f4f4fc3() {
    let order = library_scan_order("/art/host/lib64", "/repo/build", "/repo/.local/lib");
    assert_eq!(
        order,
        vec!["/art/host/lib64", "/repo/build", "/repo/.local/lib"]
    );

    assert!(!is_guest_liblog_collision(
        "liblog.so",
        "/art/host/lib64/liblog.so",
        "/art/host/lib64"
    ));
    assert!(is_guest_liblog_collision(
        "liblog.so",
        "/repo/build/liblog.so",
        "/art/host/lib64"
    ));
    assert!(is_guest_liblog_collision(
        "/repo/build/liblog.so.0",
        "/repo/build/liblog.so.0",
        "/art/host/lib64/"
    ));
    assert!(!is_guest_liblog_collision(
        "libfoo.so",
        "/repo/build/libfoo.so",
        "/art/host/lib64"
    ));
}

#[test]
fn appimage_digitalis_metadata_and_apk_assembly() {
    assert!(needs_digitalis(&["arm64-v8a".to_owned()], "x86_64"));
    assert!(!needs_digitalis(
        &["arm64-v8a".to_owned(), "x86_64".to_owned()],
        "x86_64"
    ));
    assert!(!needs_digitalis(&["arm64-v8a".to_owned()], "aarch64"));

    let apk = make_synthetic_apk(
        "com.example.dig",
        &[("lib/arm64-v8a/libnative.so", &make_elf_so(183))],
    );
    let base = b"\x7fELF-base-image";
    let opts = AppImageBuildOptions {
        architecture: "x86_64".to_owned(),
        version: "0.2.0".to_owned(),
        name: Some("DigApp".to_owned()),
        digitalis: true,
    };
    let (image, footer, meta) =
        assemble_appimage_from_apk(base, &apk, &opts).expect("assemble appimage from apk");
    assert!(meta.digitalis);
    assert!(meta.native);
    assert_eq!(meta.native_abi, "arm64-v8a");
    assert_eq!(footer.file_size, image.len() as u64);

    let (_, overlay) = extract_shiraz01_payload(&image)
        .expect("extract")
        .expect("present");
    let gz = GzDecoder::new(Cursor::new(overlay));
    let mut tar = Archive::new(gz);
    let mut seen_paths = BTreeMap::new();
    for entry in tar.entries().expect("tar entries") {
        let mut entry = entry.expect("entry");
        let path = entry.path().expect("path").to_string_lossy().into_owned();
        let mut content = Vec::new();
        entry.read_to_end(&mut content).expect("read");
        seen_paths.insert(path, content);
    }
    assert!(seen_paths.contains_key("usr/share/shiraz/original.apk"));
    assert!(seen_paths.contains_key("usr/share/shiraz/launch.properties"));
    assert!(seen_paths.contains_key("usr/share/shiraz/bundle.json"));
    assert!(seen_paths.contains_key("usr/share/shiraz/files.sha256.json"));
    assert!(seen_paths.contains_key("usr/android-lib-arm64/libnative.so"));

    let bundle_json = String::from_utf8(seen_paths["usr/share/shiraz/bundle.json"].clone())
        .expect("bundle json utf8");
    assert!(bundle_json.contains("\"enabled\": true"));
    assert!(bundle_json.contains("\"guest_abi\": \"arm64-v8a\""));

    let custom_meta = AppImageMetadata {
        package: "com.example.dig".to_owned(),
        application: "com.example.dig.MyApp".to_owned(),
        activity: "com.example.dig.MainActivity".to_owned(),
        version: "0.2.0".to_owned(),
        apk_version: Some("1.0".to_owned()),
        apk_sha256: "deadbeef".to_owned(),
        architecture: "x86_64".to_owned(),
        native: true,
        native_abi: "arm64-v8a".to_owned(),
        digitalis: true,
        aot: false,
        title: "DigApp".to_owned(),
        application_properties: String::new(),
    };
    let dig = DigitalisMetadata::default_arm64(vec![DigitalisLibEntry {
        name: "libberberis_arm64.so".to_owned(),
        path: "usr/lib/digitalis/libberberis_arm64.so".to_owned(),
        sha256: "00".repeat(32),
    }]);
    let json = build_bundle_json(&custom_meta, Some(&dig)).expect("bundle json");
    assert!(json.contains("libberberis_arm64.so"));
    let mut sha_map = BTreeMap::new();
    sha_map.insert("a".to_owned(), "b".to_owned());
    assert!(
        build_files_sha256_json(&sha_map)
            .expect("files json")
            .contains("\"a\": \"b\"")
    );
    assert!(
        !build_overlay_tar_gz(&apk, &custom_meta, Some(&dig), &[])
            .expect("overlay")
            .is_empty()
    );
}

#[test]
fn flatpak_round_trip_and_no_internet_strips_network() {
    let base = make_synthetic_shirazfp("x86_64", false);
    let apk = make_synthetic_apk("com.example.fp", &[]);

    let online = assemble_flatpak_from_base(
        &base,
        &apk,
        &FlatpakBuildOptions {
            allow_network: true,
            allow_digitalis: false,
            app_id: None,
            title: Some("FlatApp".to_owned()),
            version: "0.1.0".to_owned(),
            timestamp: 1_700_000_000,
            runtime_repo: None,
        },
    )
    .expect("online flatpak");
    assert!(has_flatpak_magic(&online.bytes));
    assert!(online.metadata_ini.contains("shared=ipc;network;"));
    assert!(
        online
            .metadata_ini
            .contains("runtime=org.freedesktop.Platform/x86_64/24.08")
    );

    let offline = assemble_flatpak_from_base(
        &base,
        &apk,
        &FlatpakBuildOptions {
            allow_network: false,
            allow_digitalis: false,
            app_id: None,
            title: Some("FlatApp".to_owned()),
            version: "0.1.0".to_owned(),
            timestamp: 1_700_000_000,
            runtime_repo: None,
        },
    )
    .expect("offline flatpak");
    assert!(has_flatpak_magic(&offline.bytes));
    assert!(offline.metadata_ini.contains("shared=ipc;\n"));
    assert!(!offline.metadata_ini.contains("network;"));
    assert_ne!(online.sha256_hex, offline.sha256_hex);
}

#[test]
fn deb_ar_archive_members_and_control_contents() {
    let mut cfg = DebConfig::new(
        "shiraz-web",
        "0.1.0-1",
        "amd64",
        "shiraz-web",
        b"#!/bin/sh\necho ok\n".to_vec(),
    );
    cfg.systemd_unit = Some(render_shiraz_web_service().to_owned());

    let deb_bytes = build_deb_bytes(&cfg).expect("build deb");
    assert!(deb_bytes.starts_with(AR_MAGIC));

    let members = parse_ar_members(&deb_bytes).expect("parse ar");
    let names: Vec<&str> = members.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(
        names,
        vec!["debian-binary", "control.tar.gz", "data.tar.gz"]
    );
    assert_eq!(members[0].1, b"2.0\n");

    let mut control_tar = Archive::new(GzDecoder::new(Cursor::new(&members[1].1)));
    let mut control_text = String::new();
    let mut control_names = Vec::new();
    for entry in control_tar.entries().expect("control entries") {
        let mut entry = entry.expect("entry");
        let name = entry.path().expect("path").to_string_lossy().into_owned();
        if name.ends_with("control") {
            entry
                .read_to_string(&mut control_text)
                .expect("read control");
        }
        control_names.push(name);
    }
    assert!(control_names.iter().any(|n| n.ends_with("control")));
    assert!(control_names.iter().any(|n| n.ends_with("postinst")));
    assert!(control_names.iter().any(|n| n.ends_with("prerm")));
    assert!(control_names.iter().any(|n| n.ends_with("postrm")));
    assert!(control_text.contains("Package: shiraz-web\n"));
    assert!(control_text.contains("Version: 0.1.0-1\n"));
    assert!(control_text.contains("Architecture: amd64\n"));

    let mut data_tar = Archive::new(GzDecoder::new(Cursor::new(&members[2].1)));
    let data_names: Vec<String> = data_tar
        .entries()
        .expect("data entries")
        .map(|e| {
            e.expect("entry")
                .path()
                .expect("path")
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert!(data_names.iter().any(|n| n.ends_with("usr/bin/shiraz-web")));
    assert!(
        data_names
            .iter()
            .any(|n| n.ends_with("lib/systemd/system/shiraz-web.service"))
    );
}

#[test]
fn macos_plist_sidecar_and_windows_msix_manifest() {
    let mut mac_cfg = MacOsBundleConfig::new(
        "Shiraz & Friends",
        "io.github.spectre_oss.shiraz",
        "shiraz-app",
        "0.1.0",
    );
    mac_cfg.icon_file = Some("AppIcon.icns".to_owned());
    let plist = render_info_plist(&mac_cfg).expect("info plist");
    assert!(plist.contains("<string>Shiraz &amp; Friends</string>"));
    assert!(plist.contains("<string>io.github.spectre_oss.shiraz</string>"));
    assert!(plist.contains("<string>AppIcon.icns</string>"));

    let ent = render_entitlements_plist(&MacOsEntitlements {
        app_sandbox: true,
        ..MacOsEntitlements::default()
    });
    assert!(ent.contains("com.apple.security.app-sandbox"));
    assert!(ent.contains("com.apple.security.cs.allow-jit"));
    assert_eq!(safe_bundle_stem("com.example.app"), "com-example-app");

    // Verify macOS sidecar ZIP keeps Shiraz.app untouched and writes manifest.json.
    let mut base_zip = Vec::new();
    {
        let mut zw = ZipWriter::new(Cursor::new(&mut base_zip));
        let opts = SimpleFileOptions::default();
        zw.start_file("Shiraz.app/Contents/Info.plist", opts)
            .expect("start plist");
        zw.write_all(plist.as_bytes()).expect("write plist");
        zw.finish().expect("finish base zip");
    }
    let manifest = MacOsSidecarManifest {
        format: SIDECAR_FORMAT.to_owned(),
        architecture: "arm64".to_owned(),
        app_bundle_untouched: true,
        package: "com.example.mac".to_owned(),
        label: "MacApp".to_owned(),
        activity: "com.example.mac.MainActivity".to_owned(),
        application: "com.example.mac.MyApp".to_owned(),
        version: "0.1.0".to_owned(),
        apk_sha256: "ab".repeat(32),
        native: false,
        native_abi: None,
        allow_network: true,
        sandbox: false,
    };
    let sidecar_bytes = assemble_macos_sidecar_zip(&base_zip, b"PK-apk-bytes", &manifest, "k=v\n")
        .expect("sidecar zip");
    let mut sidecar = ZipArchive::new(Cursor::new(sidecar_bytes)).expect("open sidecar");
    let mut manifest_entry = sidecar
        .by_name("com-example-mac-Shiraz/AppData/manifest.json")
        .expect("manifest entry");
    let mut manifest_text = String::new();
    manifest_entry
        .read_to_string(&mut manifest_text)
        .expect("read manifest");
    assert!(manifest_text.contains(SIDECAR_FORMAT));
    drop(manifest_entry);
    assert!(
        sidecar
            .by_name("com-example-mac-Shiraz/Shiraz.app/Contents/Info.plist")
            .is_ok()
    );

    // Windows MSIX version normalizer and AppxManifest.xml
    assert_eq!(normalize_msix_version("1.2.3").expect("v3"), "1.2.3.0");
    assert_eq!(normalize_msix_version("1.2.3.4").expect("v4"), "1.2.3.4");
    assert_eq!(normalize_msix_version("2.0.1-rc1").expect("rc"), "2.0.1.0");
    assert!(normalize_msix_version("not-a-version").is_err());
    assert!(is_system_dll("KERNEL32.DLL"));
    assert!(is_system_dll("api-ms-win-core-file-l1-1-0.dll"));
    assert!(!is_system_dll("libshiraz-host.dll"));

    let win_cfg = WindowsMsixConfig::new(
        "Shiraz",
        "org.shiraz.host",
        "CN=Shiraz",
        "0.1.0",
        "shiraz-app.exe",
    );
    let appx = render_appx_manifest(&win_cfg).expect("appx manifest");
    assert!(appx.contains("Version=\"0.1.0.0\""));
    assert!(appx.contains("rescap:Capability Name=\"runFullTrust\""));

    let win_manifest = WindowsManifestJson {
        name: "Shiraz".to_owned(),
        identity: "org.shiraz.host".to_owned(),
        version: "0.1.0".to_owned(),
        msix_version: "0.1.0.0".to_owned(),
        architecture: "x64".to_owned(),
        executable: "shiraz-app.exe".to_owned(),
        bundled_dlls: vec!["libshiraz-host.dll".to_owned()],
        unresolved_dlls: Vec::new(),
        files: BTreeMap::new(),
    };
    let win_json = render_shiraz_manifest_json(&win_manifest).expect("win manifest json");
    assert!(win_json.contains("\"msix_version\": \"0.1.0.0\""));
}
