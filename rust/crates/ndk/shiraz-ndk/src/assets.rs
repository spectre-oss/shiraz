// SPDX-License-Identifier: GPL-3.0-only
//! Read-only assets from a trusted, stable directory or a collection of
//! decoded entries in memory. In-memory assets never touch the filesystem.
use crate::configuration::Configuration;
use std::{
    collections::BTreeMap,
    fmt,
    fs::{self, File},
    io::{self, ErrorKind, Read, Seek, SeekFrom},
    path::{Component, Path, PathBuf},
    sync::Arc,
};

const MAX_ASSET: u64 = 256 * 1024 * 1024;
const MAX_ENTRIES: usize = 100_000;
const MAX_TOTAL: u64 = 768 * 1024 * 1024;
const MAX_NAMES: usize = 64 * 1024 * 1024;

#[derive(Clone)]
enum Root {
    Directory(PathBuf),
    Memory(Arc<BTreeMap<PathBuf, Arc<Vec<u8>>>>),
}
impl fmt::Debug for Root {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Directory(path) => f.debug_tuple("Directory").field(path).finish(),
            Self::Memory(entries) => f
                .debug_struct("Memory")
                .field("count", &entries.len())
                .finish(),
        }
    }
}

fn relative(name: &Path) -> io::Result<PathBuf> {
    let bytes = name.as_os_str().as_encoded_bytes();
    if bytes.len() > 4096 || bytes.contains(&b'\\') || bytes.contains(&0) {
        return Err(ErrorKind::InvalidInput.into());
    }
    let mut path = PathBuf::new();
    for component in name.components() {
        match component {
            Component::CurDir => continue,
            Component::Normal(name) => path.push(name),
            _ => return Err(ErrorKind::PermissionDenied.into()),
        }
    }
    Ok(path)
}

fn file_path(name: &Path) -> io::Result<PathBuf> {
    let path = relative(name)?;
    let bytes = name.as_os_str().as_encoded_bytes();
    if path.as_os_str().is_empty() || bytes.ends_with(b"/") || bytes.ends_with(b"/.") {
        return Err(ErrorKind::InvalidInput.into());
    }
    Ok(path)
}

#[derive(Clone, Debug)]
pub struct AssetManager {
    root: Root,
    pub configuration: Configuration,
}

impl AssetManager {
    pub fn from_dir(root: impl AsRef<Path>) -> io::Result<Self> {
        let root = root.as_ref().canonicalize()?;
        if !root.is_dir() {
            return Err(ErrorKind::NotADirectory.into());
        }
        Ok(Self::with_root(Root::Directory(root)))
    }
    /// Takes ownership of files under the APK's assets directory. Names are
    /// relative to that directory. A host with an archive reader can pass its
    /// validated, decompressed entries directly. Duplicate paths and collisions
    /// between files and directories reject the entire snapshot.
    pub fn from_entries<P: AsRef<Path>>(
        entries: impl IntoIterator<Item = (P, Vec<u8>)>,
    ) -> io::Result<Self> {
        let mut files = BTreeMap::new();
        let mut total = 0;
        let mut names = 0;
        for (name, data) in entries {
            let path = file_path(name.as_ref())?;
            let len = data.len() as u64;
            if len > MAX_ASSET || files.len() == MAX_ENTRIES {
                return Err(ErrorKind::InvalidData.into());
            }
            total += len;
            names += path.as_os_str().len();
            if total > MAX_TOTAL || names > MAX_NAMES {
                return Err(ErrorKind::InvalidData.into());
            }
            if files.insert(path, Arc::new(data)).is_some() {
                return Err(ErrorKind::AlreadyExists.into());
            }
        }
        // Components sort together, so a file that is also a parent
        // directory is immediately followed by one of its descendants.
        if files
            .keys()
            .zip(files.keys().skip(1))
            .any(|(a, b)| b.starts_with(a))
        {
            return Err(ErrorKind::AlreadyExists.into());
        }
        Ok(Self::with_root(Root::Memory(Arc::new(files))))
    }
    fn with_root(root: Root) -> Self {
        Self {
            root,
            configuration: Configuration::from_locale(&std::env::var("LANG").unwrap_or_default()),
        }
    }
    fn resolve(root: &Path, relative: &Path) -> io::Result<PathBuf> {
        let mut path = root.to_owned();
        for part in relative {
            path.push(part);
            if path.symlink_metadata()?.is_symlink() {
                return Err(ErrorKind::PermissionDenied.into());
            }
        }
        Ok(path)
    }
    pub fn open_dir(&self, name: impl AsRef<Path>) -> io::Result<AssetDir> {
        let name = relative(name.as_ref())?;
        let mut entries = Vec::new();
        match &self.root {
            Root::Directory(root) => {
                for item in fs::read_dir(Self::resolve(root, &name)?)? {
                    let entry = item?;
                    if entry.file_type()?.is_file() {
                        if entries.len() == MAX_ENTRIES {
                            return Err(ErrorKind::InvalidData.into());
                        }
                        entries.push(PathBuf::from(entry.file_name()));
                    }
                }
                entries.sort();
            }
            Root::Memory(files) => {
                if files.contains_key(&name) {
                    return Err(ErrorKind::NotADirectory.into());
                }
                let mut exists = name.as_os_str().is_empty();
                for (path, _) in files
                    .range(name.clone()..)
                    .take_while(|(path, _)| path.starts_with(&name))
                {
                    exists = true;
                    if path.parent() == Some(&name)
                        && let Some(file) = path.file_name()
                    {
                        entries.push(PathBuf::from(file));
                    }
                }
                if !exists {
                    return Err(ErrorKind::NotFound.into());
                }
            }
        }
        Ok(AssetDir { entries, index: 0 })
    }
    pub fn open(&self, name: impl AsRef<Path>) -> io::Result<Asset> {
        let name = file_path(name.as_ref())?;
        let path = match &self.root {
            Root::Memory(files) => {
                return Ok(Asset {
                    file: None,
                    data: files.get(&name).ok_or(ErrorKind::NotFound)?.clone(),
                    pos: 0,
                });
            }
            Root::Directory(root) => Self::resolve(root, &name)?,
        };
        if !path.is_file() {
            return Err(ErrorKind::InvalidInput.into());
        }
        let mut file = File::open(path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() || metadata.len() > MAX_ASSET {
            return Err(ErrorKind::InvalidData.into());
        }
        let mut data = Vec::new();
        data.try_reserve_exact(metadata.len() as usize)
            .map_err(|_| ErrorKind::OutOfMemory)?;
        file.by_ref().take(MAX_ASSET + 1).read_to_end(&mut data)?;
        if data.len() as u64 > MAX_ASSET {
            return Err(ErrorKind::InvalidData.into());
        }
        file.rewind()?;
        Ok(Asset {
            file: Some(file),
            data: Arc::new(data),
            pos: 0,
        })
    }
}

#[derive(Debug)]
pub struct AssetDir {
    entries: Vec<PathBuf>,
    index: usize,
}
impl AssetDir {
    pub fn rewind(&mut self) {
        self.index = 0;
    }
}
impl Iterator for AssetDir {
    type Item = PathBuf;
    fn next(&mut self) -> Option<Self::Item> {
        let name = self.entries.get(self.index)?.clone();
        self.index += 1;
        Some(name)
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        let size = self.entries.len() - self.index;
        (size, Some(size))
    }
}
impl ExactSizeIterator for AssetDir {}

#[derive(Debug)]
pub struct Asset {
    file: Option<File>,
    data: Arc<Vec<u8>>,
    pos: usize,
}
impl Asset {
    pub fn as_bytes(&self) -> &[u8] {
        &self.data
    }
    pub fn len(&self) -> usize {
        self.data.len()
    }
    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }
    pub fn remaining(&self) -> usize {
        self.len() - self.pos
    }
    pub fn is_allocated(&self) -> bool {
        true
    }
    /// The file is pinned at open time. Clones share a file cursor, separate
    /// from this asset's in-memory cursor. Use the returned absolute range.
    /// Memory-only entries have no backing file and return Unsupported.
    pub fn file_range(&self) -> io::Result<(File, u64, u64)> {
        Ok((
            self.file
                .as_ref()
                .ok_or(ErrorKind::Unsupported)?
                .try_clone()?,
            0,
            self.len() as u64,
        ))
    }
}
impl Read for Asset {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.remaining().min(buf.len());
        buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}
impl Seek for Asset {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let new = match pos {
            SeekFrom::Start(n) => n as i128,
            SeekFrom::Current(n) => self.pos as i128 + n as i128,
            SeekFrom::End(n) => self.len() as i128 + n as i128,
        };
        if !(0..=self.len() as i128).contains(&new) {
            return Err(ErrorKind::InvalidInput.into());
        }
        self.pos = new as usize;
        Ok(self.pos as u64)
    }
}
