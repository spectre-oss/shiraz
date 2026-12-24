// SPDX-License-Identifier: GPL-3.0-only
//! Native Android font managers (including bundled Skia) look for a family
//! list under /system, even when the managed framework uses fontconfig.
//! Create it on the private tmpfs, using only existing read-only grants.
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

const DIR: &str = "/usr/share/fonts";
// Use fixed, XML-safe filenames and never copy or scan arbitrary user fonts.
const FAMILIES: &[(&str, &[&str])] = &[
    (
        "sans-serif",
        &[
            "truetype/dejavu/DejaVuSans.ttf",
            "dejavu/DejaVuSans.ttf",
            "TTF/DejaVuSans.ttf",
            "dejavu-sans-fonts/DejaVuSans.ttf",
            "truetype/noto/NotoSans-Regular.ttf",
            "noto/NotoSans-Regular.ttf",
            "google-noto/NotoSans-Regular.ttf",
            "truetype/liberation/LiberationSans-Regular.ttf",
            "truetype/liberation2/LiberationSans-Regular.ttf",
        ],
    ),
    (
        "serif",
        &[
            "truetype/dejavu/DejaVuSerif.ttf",
            "dejavu/DejaVuSerif.ttf",
            "TTF/DejaVuSerif.ttf",
            "truetype/noto/NotoSerif-Regular.ttf",
            "noto/NotoSerif-Regular.ttf",
            "truetype/liberation/LiberationSerif-Regular.ttf",
            "truetype/liberation2/LiberationSerif-Regular.ttf",
        ],
    ),
    (
        "monospace",
        &[
            "truetype/dejavu/DejaVuSansMono.ttf",
            "dejavu/DejaVuSansMono.ttf",
            "TTF/DejaVuSansMono.ttf",
            "truetype/noto/NotoSansMono-Regular.ttf",
            "noto/NotoSansMono-Regular.ttf",
            "truetype/liberation/LiberationMono-Regular.ttf",
            "truetype/liberation2/LiberationMono-Regular.ttf",
        ],
    ),
    (
        "",
        &[
            "truetype/noto/NotoColorEmoji.ttf",
            "noto/NotoColorEmoji.ttf",
        ],
    ),
];

pub(super) fn stage(
    root: &Path,
    system: &Path,
    grants: &BTreeMap<PathBuf, bool>,
) -> io::Result<Option<PathBuf>> {
    if grants.get(Path::new(DIR)) != Some(&false)
        || !system.is_absolute()
        || system == Path::new("/")
        || system
            .components()
            .any(|c| c == std::path::Component::ParentDir)
    {
        return Ok(None);
    }
    let xml = system.join("etc/fonts.xml");
    let dir = system.join("fonts");
    if grants.keys().any(|p| {
        xml.starts_with(p) || p.starts_with(&xml) || dir.starts_with(p) || p.starts_with(&dir)
    }) {
        return Ok(None);
    }
    let relative = system.strip_prefix("/").expect("absolute system path");
    let guest = root.join(relative);
    let mut families = String::new();
    for &(family, paths) in FAMILIES {
        let Some(font) = paths
            .iter()
            .map(|name| Path::new(DIR).join(name))
            .find(|file| file.is_file() && file.canonicalize().is_ok_and(|path| path == *file))
        else {
            if family == "sans-serif" {
                return Ok(None);
            }
            continue;
        };
        let name = font.file_name().unwrap().to_str().unwrap();
        fs::create_dir_all(guest.join("fonts"))?;
        symlink(&font, guest.join("fonts").join(name))?;
        let attr = if family.is_empty() {
            String::new()
        } else {
            format!(r#" name="{family}""#)
        };
        families.push_str(&format!(
            r#"<family{attr}><font weight="400" style="normal">{name}</font></family>"#
        ));
    }
    fs::create_dir_all(guest.join("etc"))?;
    let mut file = fs::File::create_new(guest.join("etc/fonts.xml"))?;
    write!(file, r#"<familyset version="22">{families}</familyset>"#)?;
    // Older Android Skia builds use ANDROID_ROOT/fonts as the base
    // directory even when they read the XML from /system/etc.
    if let Some(art) = std::env::var_os("ANDROID_ROOT").map(PathBuf::from)
        && art.is_absolute()
        && !art
            .components()
            .any(|c| c == std::path::Component::ParentDir)
        && art != system
        && art != Path::new("/system")
        && grants.get(&art.join("framework")) == Some(&false)
        && grants.get(&art.join("bin")) == Some(&false)
        && !grants
            .keys()
            .any(|path| path.starts_with(art.join("fonts")))
    {
        let target = art.strip_prefix("/").map_err(io::Error::other)?;
        symlink("/system/fonts", root.join(target).join("fonts"))?;
    }
    Ok(Some(xml))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn font_files_require_a_read_only_grant_and_a_private_destination() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let system = Path::new("/guest/system");
        let grant = PathBuf::from(DIR);
        for grants in [
            BTreeMap::new(),
            BTreeMap::from([(grant.clone(), true)]),
            BTreeMap::from([(grant.clone(), false), (system.to_owned(), false)]),
            BTreeMap::from([
                (grant.clone(), false),
                (system.join("etc/fonts.xml"), false),
            ]),
            BTreeMap::from([(grant.clone(), false), (system.join("fonts/data"), true)]),
        ] {
            assert_eq!(stage(root, system, &grants).unwrap(), None);
        }
        let grants = BTreeMap::from([(grant, false)]);
        for invalid in ["/", "relative", "/guest/../outside"] {
            assert_eq!(stage(root, Path::new(invalid), &grants).unwrap(), None);
        }
        assert_eq!(root.read_dir().unwrap().count(), 0);
    }

    #[test]
    fn only_known_font_files_can_be_reached_from_the_legacy_family_list() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let grants = BTreeMap::from([(PathBuf::from(DIR), false)]);
        let Some(path) = stage(root, Path::new("/system"), &grants).unwrap() else {
            // Minimal CI images without an installed sans font.
            assert!(!FAMILIES[0].1.iter().any(|name| {
                let font = Path::new(DIR).join(name);
                font.is_file() && font.canonicalize().is_ok_and(|p| p == font)
            }));
            return;
        };
        assert_eq!(path, Path::new("/system/etc/fonts.xml"));
        let list = fs::read_to_string(root.join("system/etc/fonts.xml")).unwrap();
        assert!(list.contains(r#"name="sans-serif""#));
        for file in root.join("system/fonts").read_dir().unwrap() {
            let path = file.unwrap().path();
            let target = path.read_link().unwrap();
            let relative = target.strip_prefix(DIR).unwrap().to_str().unwrap();
            assert!(FAMILIES.iter().any(|(_, names)| names.contains(&relative)));
            assert!(list.contains(path.file_name().unwrap().to_str().unwrap()));
        }
    }
}
