// SPDX-License-Identifier: GPL-3.0-only

use std::collections::BTreeMap;
use std::fs;
use std::io::Cursor;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;

use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
use shiraz_desktop::{
    DesktopError, DesktopInstallOptions, ExecResolver, PlistValue, badged_icon,
    categories_for_package, cmd_escape, convert_image_bytes_to_png, desktop_escape_string,
    desktop_exec_quote, encode_fallback_png, ensure_mime_apk_handler_with_resolver,
    escape_desktop_value, extract_launcher_icon_png, install_desktop_app, parse_xml_plist,
    prepare_app_bundle, remove_desktop_entry, safe_filename, sanitize_label, serialize_xml_plist,
    sync_autostart_entry_with_resolver, uninstall_desktop_app, validate_desktop_package,
    write_desktop_entry_with_resolver, write_fallback_png,
};
use shiraz_types::HostOs;

const MINIMAL_PNG: &[u8] = &[
    0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, b'I', b'H', b'D', b'R',
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4,
    0x89, 0x00, 0x00, 0x00, 0x0a, b'I', b'D', b'A', b'T', b'x', 0x9c, b'c', 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0d, 0x0a, 0x2d, 0xb4, 0x00, 0x00, 0x00, 0x00, b'I', b'E', b'N', b'D', 0xae,
    b'B', b'`', 0x82,
];

fn test_env(root: &std::path::Path) -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    env.insert(
        "HOME".to_owned(),
        root.join("home").to_string_lossy().into_owned(),
    );
    env.insert(
        "XDG_CONFIG_HOME".to_owned(),
        root.join("config").to_string_lossy().into_owned(),
    );
    env.insert(
        "XDG_DATA_HOME".to_owned(),
        root.join("data").to_string_lossy().into_owned(),
    );
    env.insert(
        "XDG_CACHE_HOME".to_owned(),
        root.join("cache").to_string_lossy().into_owned(),
    );
    env.insert("PATH".to_owned(), String::new());
    env
}

#[test]
fn test_fallback_png_decode_and_image_conversions() {
    let png_bytes = encode_fallback_png("Delta Chat", 64).unwrap();
    assert!(png_bytes.starts_with(b"\x89PNG\r\n\x1a\n"));

    let decoder = png::Decoder::new(Cursor::new(&png_bytes));
    let reader = decoder.read_info().unwrap();
    assert_eq!(reader.info().width, 64);
    assert_eq!(reader.info().height, 64);
    assert_eq!(reader.info().color_type, png::ColorType::Rgba);

    assert!(encode_fallback_png("Bad", 0).is_err());

    // Convert JPEG and WebP to PNG
    let mut img = RgbaImage::new(8, 8);
    for p in img.pixels_mut() {
        *p = Rgba([40, 120, 220, 255]);
    }
    let dyn_img = DynamicImage::ImageRgba8(img);

    let mut webp_buf = Cursor::new(Vec::new());
    dyn_img.write_to(&mut webp_buf, ImageFormat::WebP).unwrap();
    let webp_png = convert_image_bytes_to_png(&webp_buf.into_inner()).unwrap();
    assert!(webp_png.starts_with(b"\x89PNG\r\n\x1a\n"));

    let mut jpg_buf = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(dyn_img.to_rgb8())
        .write_to(&mut jpg_buf, ImageFormat::Jpeg)
        .unwrap();
    let jpg_png = convert_image_bytes_to_png(&jpg_buf.into_inner()).unwrap();
    assert!(jpg_png.starts_with(b"\x89PNG\r\n\x1a\n"));

    // Valid raw PNG is preserved verbatim
    assert_eq!(
        convert_image_bytes_to_png(MINIMAL_PNG).unwrap(),
        MINIMAL_PNG
    );

    // Fallback icon extraction + dangling symlink refusal
    let dir = tempfile::tempdir().unwrap();
    let apk = dir.path().join("noicon.apk");
    fs::write(&apk, b"PK\x05\x06").unwrap();
    let dest = dir.path().join("icons/org.noicon.Shiraz.png");
    let out = extract_launcher_icon_png(&apk, &dest, "NoIcon").unwrap();
    assert_eq!(out, dest);
    assert!(dest.read_bytes_or_empty().starts_with(b"\x89PNG\r\n\x1a\n"));

    let dangling = dir.path().join("dangling.png");
    symlink(dir.path().join("nonexistent"), &dangling).unwrap();
    assert!(matches!(
        write_fallback_png(&dangling, "X", 32),
        Err(DesktopError::SymlinkRefused(_))
    ));
    assert!(matches!(
        extract_launcher_icon_png(&apk, &dangling, "X"),
        Err(DesktopError::SymlinkRefused(_))
    ));
}

trait ReadBytesHelper {
    fn read_bytes_or_empty(&self) -> Vec<u8>;
}

impl ReadBytesHelper for PathBuf {
    fn read_bytes_or_empty(&self) -> Vec<u8> {
        fs::read(self).unwrap_or_default()
    }
}

#[test]
fn standalone_desktop_entries_use_the_copy_outside_the_cache() {
    let dir = tempfile::tempdir().unwrap();
    let mut env = test_env(dir.path());
    let exe = dir.path().join("Shiraz 100%");
    fs::write(&exe, b"test").unwrap();
    fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
    env.insert("SHIRAZ_STANDALONE_EXE".into(), exe.display().to_string());
    let cmd = desktop_exec_quote(exe.to_str().unwrap()).unwrap();
    let resolver = ExecResolver::default();
    let shortcut = write_desktop_entry_with_resolver(
        "org.example.app",
        "Example",
        None,
        false,
        &env,
        &resolver,
    )
    .unwrap();
    let body = fs::read_to_string(shortcut).unwrap();
    assert!(body.contains(&format!("Exec={cmd} launch-app org.example.app\n")));
    assert!(body.contains(&format!("Exec={cmd} ctl stop org.example.app\n")));
    let mime = ensure_mime_apk_handler_with_resolver(&env, &resolver).unwrap();
    assert!(
        fs::read_to_string(mime.installer_desktop)
            .unwrap()
            .contains(&format!("Exec={cmd} install-app %f\n"))
    );
    let auto = sync_autostart_entry_with_resolver(true, &env, &resolver).unwrap();
    assert!(
        fs::read_to_string(auto)
            .unwrap()
            .contains(&format!("Exec={cmd} daemon\n"))
    );
}

#[test]
fn test_xdg_desktop_entry_categories_mime_and_autostart() {
    let dir = tempfile::tempdir().unwrap();
    let env = test_env(dir.path());
    let resolver = ExecResolver {
        shiraz_launch: Some("/usr/bin/shiraz-launch".to_owned()),
        shiraz_ctl: Some("/usr/bin/shiraz-ctl".to_owned()),
        shiraz_install_apk: Some("/usr/bin/shiraz-install-apk".to_owned()),
        shiraz_daemon: Some("/usr/bin/shiraz-daemon".to_owned()),
        spectre_settings: Some("spectre-settings".to_owned()),
    };

    assert_eq!(escape_desktop_value("A\nB\\C\0\t "), "A B\\\\C");
    assert_eq!(
        categories_for_package("com.b44t.messenger", "Delta Chat"),
        "Network;InstantMessaging;"
    );
    assert_eq!(
        categories_for_package("net.osmand.plus", "OsmAnd~"),
        "Utility;Geography;Maps;"
    );
    assert_eq!(
        categories_for_package("org.vlc.player", "Player"),
        "AudioVideo;Audio;"
    );
    assert_eq!(
        categories_for_package("org.mozilla.firefox", "Browser"),
        "Network;WebBrowser;"
    );
    assert_eq!(
        categories_for_package("com.fsck.k9", "K-9 Mail"),
        "Network;Email;"
    );
    assert_eq!(
        categories_for_package("org.example.calc", "Calc"),
        "Utility;"
    );

    let desktop = write_desktop_entry_with_resolver(
        "com.b44t.messenger",
        "Delta Chat",
        Some("2.62"),
        true,
        &env,
        &resolver,
    )
    .unwrap();
    let text = fs::read_to_string(&desktop).unwrap();
    assert!(text.contains("Version=1.5\n"));
    assert!(text.contains("X-Purism-FormFactor=Workstation;Mobile;\n"));
    assert!(text.contains("Actions=force-stop;app-info;\n"));
    assert!(text.contains("Exec=/usr/bin/shiraz-launch com.b44t.messenger\n"));
    assert!(text.contains("Exec=/usr/bin/shiraz-ctl stop com.b44t.messenger\n"));
    assert!(text.contains("X-Shiraz-AOT=true\n"));

    // Dangling symlink at .desktop target is refused
    let symlink_pkg = "org.evil.symlink";
    let symlink_dest = dir
        .path()
        .join("data/applications")
        .join(format!("{symlink_pkg}.Shiraz.desktop"));
    symlink(dir.path().join("evil"), &symlink_dest).unwrap();
    assert!(matches!(
        write_desktop_entry_with_resolver(symlink_pkg, "Evil", None, false, &env, &resolver),
        Err(DesktopError::SymlinkRefused(_))
    ));

    // Existing mimeapps.list sections and entries are preserved and handler prepended
    let mimeapps = dir.path().join("config/mimeapps.list");
    fs::create_dir_all(mimeapps.parent().unwrap()).unwrap();
    fs::write(
        &mimeapps,
        "[Default Applications]\ntext/plain=org.gnome.TextEditor.desktop;\napplication/vnd.android.package-archive=other.desktop;\n\n[Custom Section]\nfoo=bar\n",
    )
    .unwrap();
    let mime_res = ensure_mime_apk_handler_with_resolver(&env, &resolver).unwrap();
    assert!(mime_res.installer_desktop.is_file());
    let mtxt = fs::read_to_string(&mime_res.mimeapps).unwrap();
    assert!(mtxt.contains("[Custom Section]\nfoo=bar\n"));
    assert!(mtxt.contains("text/plain=org.gnome.TextEditor.desktop;\n"));
    assert!(mtxt.contains(
        "application/vnd.android.package-archive=org.spectreos.ShirazInstaller.desktop;other.desktop;\n"
    ));
    assert!(mtxt.contains("[Added Associations]\napplication/vnd.android.package-archive=org.spectreos.ShirazInstaller.desktop;\n"));

    // Autostart on/off
    let auto = sync_autostart_entry_with_resolver(true, &env, &resolver).unwrap();
    assert!(auto.is_file());
    assert!(
        fs::read_to_string(&auto)
            .unwrap()
            .contains("OnlyShowIn=Wisp;SpectreOS;Phosh;")
    );
    sync_autostart_entry_with_resolver(false, &env, &resolver).unwrap();
    assert!(!auto.exists());

    // Remove desktop entry
    let removed = remove_desktop_entry("com.b44t.messenger", &env).unwrap();
    assert_eq!(removed, vec![desktop]);
}

#[test]
fn test_cross_platform_installers_and_validation() {
    let dir = tempfile::tempdir().unwrap();
    let apk = dir.path().join("Sample App.apk");
    fs::write(&apk, b"PK\x05\x06").unwrap();
    let icon = dir.path().join("icon.png");
    fs::write(&icon, MINIMAL_PNG).unwrap();

    // Validation helpers
    assert!(validate_desktop_package("org.example.app-1_2").is_ok());
    assert!(validate_desktop_package("../escape").is_err());
    assert!(validate_desktop_package("org..bad").is_err());
    assert_eq!(sanitize_label("  Hello\x07\nWorld  ", "fb"), "Hello World");
    assert_eq!(safe_filename("..My:App?..", "fb"), "My_App_");
    assert_eq!(
        desktop_exec_quote("/path/with space/$VAR%f").unwrap(),
        "\"/path/with space/\\\\$VAR%%f\""
    );
    assert!(desktop_exec_quote("bad\nline").is_err());
    assert_eq!(desktop_escape_string("a\\b\nc"), "a\\\\b\\nc");
    assert_eq!(cmd_escape("100%").unwrap(), "100%%");
    assert!(cmd_escape("a\"b").is_err());

    // Linux install + uninstall
    let linux_apps = dir.path().join("linux/share/applications");
    let mut linux_opts = DesktopInstallOptions::new(&apk, "org.example.map", "Example Map");
    linux_opts.icon_path = Some(icon.clone());
    linux_opts.allow_network = false;
    linux_opts.applications_dir = Some(linux_apps.clone());
    linux_opts.executable = Some("/usr/bin/python3".to_owned());
    linux_opts.extra_prefix_args = Some(vec![
        "-m".to_owned(),
        "shiraz.cli".to_owned(),
        "run".to_owned(),
    ]);
    linux_opts.system = Some(HostOs::Linux);
    let linux_res = install_desktop_app(&linux_opts).unwrap();
    assert_eq!(linux_res.os, "linux");
    let ltxt = fs::read_to_string(&linux_res.launcher).unwrap();
    assert!(ltxt.contains("X-Shiraz-Package=org.example.map"));
    assert!(ltxt.contains("StartupWMClass=org.example.map.Shiraz"));
    assert!(ltxt.contains("\"--sandbox\" \"--no-network\""));
    let unrelated = linux_apps.join("unrelated.desktop");
    fs::write(&unrelated, "[Desktop Entry]\nName=Other\n").unwrap();
    let removed_linux =
        uninstall_desktop_app("org.example.map", Some(&linux_apps), Some(HostOs::Linux)).unwrap();
    assert!(removed_linux.contains(&linux_res.launcher));
    assert!(unrelated.exists());

    // Darwin install + uninstall (leaves unmanaged Safari.app intact)
    let darwin_apps = dir.path().join("Applications");
    let mut darwin_opts = DesktopInstallOptions::new(&apk, "org.example.notes", "My Notes");
    darwin_opts.icon_path = Some(icon.clone());
    darwin_opts.allow_network = false;
    darwin_opts.applications_dir = Some(darwin_apps.clone());
    darwin_opts.executable = Some("/usr/bin/python3".to_owned());
    darwin_opts.extra_prefix_args = Some(vec![
        "-m".to_owned(),
        "shiraz.cli".to_owned(),
        "run".to_owned(),
    ]);
    darwin_opts.system = Some(HostOs::Darwin);
    darwin_opts.shiraz_version = Some("0.363.2".to_owned());
    let darwin_res = install_desktop_app(&darwin_opts).unwrap();
    assert_eq!(darwin_res.os, "darwin");
    let plist_str = fs::read_to_string(darwin_res.metadata.as_ref().unwrap()).unwrap();
    let parsed = parse_xml_plist(&plist_str);
    assert_eq!(parsed.get("ShirazManaged"), Some(&PlistValue::Bool(true)));
    assert_eq!(
        parsed.get("ShirazPackageName"),
        Some(&PlistValue::String("org.example.notes".to_owned()))
    );
    let launch_script = darwin_res.launcher.join("Contents/MacOS/launch");
    assert_ne!(
        fs::metadata(&launch_script).unwrap().permissions().mode() & 0o100,
        0
    );

    let safari = darwin_apps.join("Safari.app/Contents");
    fs::create_dir_all(&safari).unwrap();
    let mut safari_plist = BTreeMap::new();
    safari_plist.insert(
        "CFBundleIdentifier".to_owned(),
        PlistValue::String("com.apple.Safari".to_owned()),
    );
    fs::write(
        safari.join("Info.plist"),
        serialize_xml_plist(&safari_plist),
    )
    .unwrap();
    let removed_darwin = uninstall_desktop_app(
        "org.example.notes",
        Some(&darwin_apps),
        Some(HostOs::Darwin),
    )
    .unwrap();
    assert_eq!(removed_darwin, vec![darwin_res.launcher]);
    assert!(darwin_apps.join("Safari.app").exists());

    // Windows install + uninstall
    let win_apps = dir.path().join("StartMenu/Shiraz");
    let mut win_opts = DesktopInstallOptions::new(&apk, "org.example.reader", "Book Reader");
    win_opts.icon_path = Some(icon);
    win_opts.applications_dir = Some(win_apps.clone());
    win_opts.executable = Some("C:\\Python312\\python.exe".to_owned());
    win_opts.extra_prefix_args = Some(vec![
        "-m".to_owned(),
        "shiraz.cli".to_owned(),
        "run".to_owned(),
    ]);
    win_opts.system = Some(HostOs::Windows);
    let win_res = install_desktop_app(&win_opts).unwrap();
    assert_eq!(win_res.os, "windows");
    let cmd_raw = fs::read(&win_res.launcher).unwrap();
    assert!(String::from_utf8_lossy(&cmd_raw).contains("@echo off\r\n"));
    let removed_win =
        uninstall_desktop_app("org.example.reader", Some(&win_apps), Some(HostOs::Windows))
            .unwrap();
    assert!(removed_win.contains(&win_res.launcher));
    assert!(removed_win.contains(win_res.metadata.as_ref().unwrap()));

    // allow_network=false without sandbox fails
    let mut bad_opts = DesktopInstallOptions::new(&apk, "org.example.ok", "Ok");
    bad_opts.sandbox = false;
    bad_opts.allow_network = false;
    bad_opts.applications_dir = Some(dir.path().join("bad_apps"));
    assert!(install_desktop_app(&bad_opts).is_err());
}

#[test]
fn test_prepare_app_bundle_and_badged_icon() {
    let dir = tempfile::tempdir().unwrap();
    let host = dir.path().join("art");
    fs::create_dir_all(host.join("lib64")).unwrap();
    let vm = dir.path().join("dalvikvm");
    let mut vm_bytes = b"\xcf\xfa\xed\xfe".to_vec();
    vm_bytes.extend(0u8..=255u8);
    fs::write(&vm, &vm_bytes).unwrap();
    let icns = dir.path().join("shiraz.icns");
    fs::write(&icns, [b"icns".as_slice(), &[0u8; 16]].concat()).unwrap();

    let exe = prepare_app_bundle(
        &dir.path().join("run"),
        &vm,
        &host,
        "org.example.app",
        Some(&icns),
        Some(" Dodge "),
        Some("0.363.2"),
    )
    .unwrap();
    assert_eq!(fs::read(&exe).unwrap(), vm_bytes);
    let contents = exe.parent().unwrap().parent().unwrap();
    assert_eq!(
        fs::canonicalize(contents.join("lib64")).unwrap(),
        fs::canonicalize(host.join("lib64")).unwrap()
    );
    let info = parse_xml_plist(&fs::read_to_string(contents.join("Info.plist")).unwrap());
    assert_eq!(
        info.get("CFBundleName"),
        Some(&PlistValue::String("Dodge".to_owned()))
    );
    assert_eq!(
        info.get("CFBundleIconFile"),
        Some(&PlistValue::String("Shiraz".to_owned()))
    );
    assert!(
        badged_icon(
            &dir.path().join("app.apk"),
            &dir.path().join("run"),
            &dir.path().join("no-icons")
        )
        .is_none()
    );

    // Rejects non-Mach-O VM
    let bad_vm = dir.path().join("bad_vm");
    fs::write(&bad_vm, b"not Mach-O").unwrap();
    assert!(
        prepare_app_bundle(
            &dir.path().join("run2"),
            &bad_vm,
            &host,
            "org.example.app",
            None,
            None,
            None,
        )
        .is_err()
    );

    // Rejects symlinked executable
    fs::remove_file(&exe).unwrap();
    symlink(&vm, &exe).unwrap();
    assert!(
        prepare_app_bundle(
            &dir.path().join("run"),
            &vm,
            &host,
            "org.example.app",
            None,
            None,
            None,
        )
        .is_err()
    );
}
