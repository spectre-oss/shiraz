// SPDX-License-Identifier: GPL-3.0-only
//! Android loaders look for system dependencies in /system/lib64. Expose
//! aliases on the private tmpfs, never on a host mount or in the host's
//! LD_LIBRARY_PATH. Only the already granted ARM64 libraries are visible.
use super::{BTreeMap, Component, Path, PathBuf, Result, stage, symlink};

pub(super) fn aliases(root: &Path, system: &Path, grants: &BTreeMap<PathBuf, bool>) -> Result<()> {
    let guest = system.join("lib64/arm64");
    if !system.is_absolute()
        || system == Path::new("/")
        || system.components().any(|c| c == Component::ParentDir)
        || grants.get(&system.join("bin/arm64/linker64")) != Some(&false)
        || grants.get(&guest.join("libc.so")) != Some(&false)
        || grants.iter().any(|(path, writable)| {
            system.starts_with(path) || (*writable && path.starts_with(system))
        })
    {
        return Err(stage(
            system,
            "expected read-only Digitalis guest support files",
        ));
    }
    let dir = root
        .join(system.strip_prefix("/").expect("absolute system path"))
        .join("lib64");
    for path in grants.keys().filter(|p| p.parent() == Some(&guest)) {
        if path.extension().is_some_and(|ext| ext == "so") {
            let name = path.file_name().expect("library with extension");
            symlink(Path::new("arm64").join(name), dir.join(name))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn only_approved_guest_libraries_appear_in_the_private_system_directory() {
        let root = tempfile::tempdir().unwrap();
        let system = Path::new("/guest/system");
        let lib = root.path().join("guest/system/lib64");
        fs::create_dir_all(lib.join("arm64")).unwrap();
        let mut grants = BTreeMap::from([
            (system.join("bin/arm64/linker64"), false),
            (system.join("lib64/arm64/libc.so"), false),
            (system.join("lib64/arm64/other.txt"), false),
            (system.join("lib64/arm64/sub/lib.so"), false),
        ]);
        aliases(root.path(), system, &grants).unwrap();
        assert_eq!(
            lib.join("libc.so").read_link().unwrap(),
            Path::new("arm64/libc.so")
        );
        assert_eq!(lib.read_dir().unwrap().count(), 2);
        for bad in ["/", "relative", "/guest/../guest/system"] {
            assert!(aliases(root.path(), Path::new(bad), &grants).is_err());
        }
        grants.insert(system.join("lib64/arm64/user.so"), true);
        assert!(aliases(root.path(), system, &grants).is_err());
    }
}
