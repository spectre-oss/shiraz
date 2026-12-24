// SPDX-License-Identifier: GPL-3.0-only
use super::*;

fn fixture(root: &Path, level: u16, valid: bool) -> PathBuf {
    let path = root.join("android.jar");
    let mut out = ZipWriter::new(File::create(&path).unwrap());
    let xml = format!(
        r#"<manifest xmlns:android="http://schemas.android.com/apk/res/android" package="android" android:versionCode="{level}"><uses-sdk android:minSdkVersion="{level}" android:targetSdkVersion="{level}"/><application/></manifest>"#
    );
    let mut data = table();
    if !valid {
        data.truncate(18);
    }
    for (name, bytes) in [
        (MANIFEST, xml.as_bytes()),
        (TABLE, data.as_slice()),
        ("res/raw/example", b"resource".as_slice()),
        ("android/os/Build.class", b"class"),
        ("classes.dex", b"dex"),
        ("lib/x86_64/libexample.so", b"library"),
        ("META-INF/MANIFEST.MF", b"jar"),
    ] {
        out.start_file(name, SimpleFileOptions::default()).unwrap();
        out.write_all(bytes).unwrap();
    }
    out.finish().unwrap();
    path
}

// Small table containing one android.R.string.ok slot. The production
// importer also has an ignored integration check against local platform jars.
fn table() -> Vec<u8> {
    let mut data = vec![0; 12 + 288 + 24 + 11 * 4 + 16];
    let len = data.len() as u32;
    let mut put =
        |offset: usize, value: u32| data[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    put(0, (12 << 16) | 0x2);
    put(4, len);
    put(8, 1);
    put(12, (288 << 16) | 0x200);
    put(16, len - 12);
    put(20, 1);
    let start = 12 + 288;
    put(start, (24 << 16) | 0x201);
    put(start + 4, len - start as u32);
    put(start + 8, 4);
    put(start + 12, 11);
    put(start + 16, 24 + 11 * 4);
    put(start + 20, 4);
    for i in 0..10 {
        put(start + 24 + i * 4, u32::MAX);
    }
    let entry = start + 24 + 11 * 4;
    put(entry, 8);
    put(entry + 8, (3 << 24) | 8);
    data
}

fn runtime(root: &Path) -> RuntimeInputs {
    let base = root.join("build/framework-res/framework-res.apk");
    RuntimeInputs {
        vm: root.join("vm"),
        framework: root.join("framework.jar"),
        framework_resources: base.clone(),
        required: vec![base],
        optional: vec![],
    }
}

#[test]
fn import_installs_only_resource_files_for_the_selected_sdk() {
    let work = tempfile::tempdir().unwrap();
    let root = work.path();
    let jar = fixture(root, 32, true);
    let sdk = SdkLevel::default();
    let path = install(root, &jar, sdk).unwrap();
    let mut zip = BoundedZip::open(File::open(&path).unwrap(), true).unwrap();
    assert_eq!(zip.entries().len(), 3);
    assert_eq!(
        zip.read_entry("res/raw/example", None).unwrap(),
        b"resource"
    );
    assert_eq!(zip.read_entry(TABLE, None).unwrap(), table());
    let inputs = runtime(root).for_sdk(root, sdk).unwrap();
    assert_eq!(inputs.framework_resources, path);
    assert_eq!(inputs.required, [path]);
    for sdk in [27, 33] {
        let selected = runtime(root)
            .for_sdk(root, SdkLevel::try_from(sdk).unwrap())
            .unwrap();
        assert_eq!(
            selected.framework_resources,
            runtime(root).framework_resources
        );
    }
}

#[test]
fn rejected_inputs_preserve_existing_resources() {
    let work = tempfile::tempdir().unwrap();
    let root = work.path();
    let sdk = SdkLevel::default();
    let good = fixture(root, 32, true);
    let saved = install(root, &good, sdk).unwrap();
    let before = fs::read(&saved).unwrap();
    for (level, valid) in [(27, true), (33, true), (32, false)] {
        let jar = fixture(root, level, valid);
        assert!(install(root, &jar, sdk).is_err());
        assert_eq!(fs::read(&saved).unwrap(), before);
    }
    assert_eq!(fs::read_dir(saved.parent().unwrap()).unwrap().count(), 1);
}

#[cfg(unix)]
#[test]
fn refuse_resource_symlinks_on_install_and_use() {
    use std::os::unix::fs::symlink;
    let work = tempfile::tempdir().unwrap();
    let root = work.path();
    let jar = fixture(root, 32, true);
    let sdk = SdkLevel::default();
    let path = package(root, sdk);
    let dir = path.parent().unwrap();
    fs::create_dir_all(dir).unwrap();
    let before = fs::read(&jar).unwrap();
    symlink(&jar, &path).unwrap();
    assert!(install(root, &jar, sdk).is_err());
    assert!(runtime(root).for_sdk(root, sdk).is_err());
    assert_eq!(fs::read(&jar).unwrap(), before);
    fs::remove_file(&path).unwrap();
    fs::remove_dir(dir).unwrap();
    symlink(root, dir).unwrap();
    fs::copy(&jar, root.join("sdk-32.apk")).unwrap();
    assert!(install(root, &jar, sdk).is_err());
    assert!(runtime(root).for_sdk(root, sdk).is_err());
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
#[ignore = "requires local Android SDK platforms 27 through 33 under ANDROID_HOME"]
fn import_all_local_platforms() {
    let root = tempfile::tempdir().unwrap();
    let platforms = PathBuf::from(std::env::var_os("ANDROID_HOME").unwrap()).join("platforms");
    for level in 27..=33 {
        let sdk = SdkLevel::try_from(level).unwrap();
        let jar = platforms.join(format!("android-{sdk}/android.jar"));
        let path = install(root.path(), &jar, sdk).unwrap();
        let mut zip = BoundedZip::open(File::open(&path).unwrap(), true).unwrap();
        assert!(
            zip.entries()
                .iter()
                .all(|e| matches!(e.name.as_str(), MANIFEST | TABLE) || e.name.starts_with("res/"))
        );
        assert!(zip.contains(TABLE));
        assert_eq!(
            runtime(root.path())
                .for_sdk(root.path(), sdk)
                .unwrap()
                .framework_resources,
            path
        );
        assert_eq!(
            zip.read_entry(TABLE, None).unwrap(),
            BoundedZip::open(File::open(jar).unwrap(), true)
                .unwrap()
                .read_entry(TABLE, None)
                .unwrap()
        );
    }
}
