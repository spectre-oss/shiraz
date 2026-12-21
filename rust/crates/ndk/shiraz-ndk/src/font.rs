// SPDX-License-Identifier: GPL-3.0-only
//! Safe OpenType discovery. Scans standard font directories and an optional
//! Shiraz font directory without loading Fontconfig or CoreText.
use std::{
    collections::BTreeSet,
    env, fs,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

const MAX_FONTS: usize = 4096;
const MAX_ENTRIES: usize = 65536;
const MAX_DATA: u64 = 64 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub struct Axis {
    pub tag: [u8; 4],
    pub value: f32,
    pub minimum: f32,
    pub maximum: f32,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Font {
    pub path: PathBuf,
    pub collection_index: u32,
    pub weight: u16,
    pub italic: bool,
    /// As in Shiraz, no locale is inferred from a font's display name.
    pub locale: String,
    pub axes: Vec<Axis>,
}
impl Font {
    pub fn from_bytes(path: &Path, data: &[u8], index: u32) -> Option<Self> {
        let face = ttf_parser::Face::parse(data, index).ok()?;
        let axes = face
            .variation_axes()
            .into_iter()
            .take(256)
            .map(|axis| Axis {
                tag: axis.tag.to_bytes(),
                value: axis.def_value,
                minimum: axis.min_value,
                maximum: axis.max_value,
            })
            .collect();
        let weight = face.weight().to_number();
        Some(Self {
            path: path.to_owned(),
            collection_index: index,
            weight: if weight == 0 { 400 } else { weight.min(1000) },
            italic: face.is_italic() || face.is_oblique(),
            locale: String::new(),
            axes,
        })
    }
}

fn candidates(dir: &Path, depth: u8, limit: &mut usize, files: &mut BTreeSet<PathBuf>) {
    if depth > 16 || *limit == 0 {
        return;
    }
    let Ok(items) = fs::read_dir(dir) else { return };
    for item in items.flatten() {
        if *limit == 0 {
            return;
        }
        *limit -= 1;
        let Ok(kind) = item.file_type() else { continue };
        let path = item.path();
        if path.as_os_str().len() > 4096 {
            continue;
        }
        if kind.is_dir() {
            candidates(&path, depth + 1, limit, files);
            continue;
        }
        if !(kind.is_file() || kind.is_symlink()) {
            continue;
        }
        if let Some(ext) = path.extension().and_then(|s| s.to_str())
            && ["ttf", "otf", "ttc", "otc"]
                .iter()
                .any(|e| ext.eq_ignore_ascii_case(e))
            && let Ok(p) = fs::canonicalize(path)
            && p.as_os_str().len() <= 4096
            && p.is_file()
        {
            files.insert(p);
        }
    }
}
fn load(path: &Path) -> io::Result<Vec<u8>> {
    let f = fs::File::open(path)?;
    if f.metadata()?.len() > MAX_DATA {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut data = Vec::new();
    f.take(MAX_DATA + 1).read_to_end(&mut data)?;
    if data.len() as u64 > MAX_DATA {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(data)
}

#[derive(Clone, Default)]
pub struct FontIterator {
    fonts: Arc<[Font]>,
    cursor: usize,
}
impl FontIterator {
    pub fn open() -> Self {
        static CATALOG: OnceLock<FontIterator> = OnceLock::new();
        CATALOG
            .get_or_init(|| {
                let mut roots = vec![
                    PathBuf::from("/usr/share/fonts"),
                    PathBuf::from("/usr/local/share/fonts"),
                    PathBuf::from("/System/Library/Fonts"),
                    PathBuf::from("/Library/Fonts"),
                    PathBuf::from("/run/current-system/sw/share/fonts"),
                ];
                if let Some(home) = env::var_os("HOME") {
                    for dir in [".fonts", ".local/share/fonts", "Library/Fonts"] {
                        roots.push(PathBuf::from(&home).join(dir));
                    }
                }
                if let Some(extra) = env::var_os("SHIRAZ_FONT_DIR")
                    .or_else(|| env::var_os("SHIRAZ_ANDROID_FONT_DIR"))
                    && Path::new(&extra).is_absolute()
                {
                    roots.insert(0, extra.into());
                }
                if let Some(xdg) = env::var_os("XDG_DATA_DIRS") {
                    roots.extend(
                        env::split_paths(&xdg)
                            .filter(|p| p.is_absolute())
                            .map(|p| p.join("fonts")),
                    );
                }
                Self::from_directories(roots)
            })
            .clone()
    }
    pub fn from_directories(directories: impl IntoIterator<Item = impl AsRef<Path>>) -> Self {
        let mut files = BTreeSet::new();
        let mut limit = MAX_ENTRIES;
        for dir in directories {
            candidates(dir.as_ref(), 0, &mut limit, &mut files);
        }
        let mut fonts = Vec::new();
        for path in files {
            if fonts.len() == MAX_FONTS {
                break;
            }
            let Ok(data) = load(&path) else { continue };
            let count = ttf_parser::fonts_in_collection(&data).unwrap_or(1);
            for index in 0..count.min((MAX_FONTS - fonts.len()) as u32) {
                if let Some(font) = Font::from_bytes(&path, &data, index) {
                    fonts.push(font);
                }
            }
        }
        Self {
            fonts: fonts.into(),
            cursor: 0,
        }
    }
}
impl Iterator for FontIterator {
    type Item = Font;
    fn next(&mut self) -> Option<Font> {
        let font = self.fonts.get(self.cursor)?.clone();
        self.cursor += 1;
        Some(font)
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        let n = self.fonts.len() - self.cursor;
        (n, Some(n))
    }
}
impl ExactSizeIterator for FontIterator {}
impl std::iter::FusedIterator for FontIterator {}
