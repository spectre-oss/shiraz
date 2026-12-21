// SPDX-License-Identifier: GPL-3.0-only

use super::*;
use flate2::Compression;
use flate2::write::GzEncoder;
use std::io::Write;
use std::os::unix::fs::symlink;
use tar::{Builder, EntryType, Header};

fn archive(kind: EntryType, link: &str) -> Vec<u8> {
    let mut tar = Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
    for (name, body) in [("bin/shiraz-cli", "cli"), ("build/framework.jar", "jar")] {
        let mut h = Header::new_ustar();
        h.set_mode(0o6755);
        h.set_size(body.len() as u64);
        h.set_cksum();
        tar.append_data(&mut h, name, body.as_bytes()).unwrap();
    }
    let mut h = Header::new_ustar();
    h.set_entry_type(kind);
    h.set_size(0);
    h.set_mode(0o755);
    tar.append_link(&mut h, "bin/shiraz", link).unwrap();
    tar.into_inner().unwrap().finish().unwrap()
}

fn package(payload: &[u8]) -> File {
    let mut file = tempfile::tempfile().unwrap();
    file.write_all(b"stub").unwrap();
    file.write_all(payload).unwrap();
    file.write_all(&(payload.len() as u64).to_le_bytes())
        .unwrap();
    file.write_all(&Sha256::digest(payload)).unwrap();
    file.write_all(MAGIC).unwrap();
    file
}

#[test]
fn rejects_missing_footer_bad_length_or_corrupt_payload() {
    assert!(Bundle::open(tempfile::tempfile().unwrap()).is_err());
    let mut bad = package(b"runtime");
    bad.seek(SeekFrom::End(-(FOOTER as i64))).unwrap();
    bad.write_all(&u64::MAX.to_le_bytes()).unwrap();
    assert!(Bundle::open(bad).is_err());
    let mut corrupt = package(&archive(EntryType::Link, "bin/shiraz-cli"));
    corrupt.seek(SeekFrom::Start(4)).unwrap();
    corrupt.write_all(b"x").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let err = Bundle::open(corrupt)
        .unwrap()
        .install(dir.path())
        .unwrap_err();
    assert!(err.to_string().contains("checksum"));
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn rejects_unsafe_paths_links_and_untrusted_directories() {
    for name in [
        "/bin/foo",
        "bin/../../foo",
        "data/apps/x",
        "bin/x\ny",
        ".complete",
    ] {
        assert!(checked_name(Path::new(name)).is_err());
    }
    let dir = tempfile::tempdir().unwrap();
    symlink(dir.path(), dir.path().join("link")).unwrap();
    assert!(private_dir(&dir.path().join("link")).is_err());
    for (kind, link) in [
        (EntryType::Symlink, "bin/shiraz-cli"),
        (EntryType::Link, "../outside"),
        (EntryType::Link, "bin/missing"),
    ] {
        let file = package(&archive(kind, link));
        assert!(Bundle::open(file).unwrap().install(dir.path()).is_err());
    }
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn concurrent_installs_reuse_one_tree_and_repair_missing_libraries() {
    let tmp = tempfile::tempdir().unwrap();
    let payload = archive(EntryType::Link, "bin/shiraz-cli");
    let install = || {
        Bundle::open(package(&payload))
            .unwrap()
            .install(tmp.path())
            .unwrap()
    };
    let root = std::thread::scope(|s| {
        let first = s.spawn(install);
        let second = s.spawn(install);
        let root = first.join().unwrap();
        assert_eq!(root, second.join().unwrap());
        root
    });
    let meta = fs::metadata(root.join("bin/shiraz-cli")).unwrap();
    assert_eq!(meta.mode() & 0o7777, 0o700);
    assert_eq!(
        meta.ino(),
        fs::metadata(root.join("bin/shiraz")).unwrap().ino()
    );
    assert_eq!(install(), root);
    assert_eq!(
        meta.ino(),
        fs::metadata(root.join("bin/shiraz")).unwrap().ino()
    );
    fs::remove_file(root.join("build/framework.jar")).unwrap();
    assert_eq!(install(), root);
    assert_eq!(fs::read(root.join("build/framework.jar")).unwrap(), b"jar");
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
}
