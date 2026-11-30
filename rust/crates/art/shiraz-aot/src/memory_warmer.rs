// SPDX-License-Identifier: GPL-3.0-only
//! Read-only mmap page-cache pre-warmer (`MemoryWarmer`) isolated with explicit `unsafe` invariants.

use std::fs::{File, OpenOptions};
use std::path::PathBuf;
use std::sync::Mutex;

#[cfg(unix)]
use memmap2::{Advice, UncheckedAdvice};
use memmap2::{Mmap, MmapOptions};

struct WarmEntry {
    _file: File,
    mmap: Mmap,
    _size: usize,
}

#[derive(Default)]
struct WarmerState {
    handles: Vec<WarmEntry>,
    total_bytes: usize,
}

/// Keeps critical ART, framework, AOT, and native library pages warm via `mmap` + `MADV_WILLNEED`.
pub struct MemoryWarmer {
    state: Mutex<WarmerState>,
}

impl Default for MemoryWarmer {
    fn default() -> Self {
        Self::new()
    }
}

impl MemoryWarmer {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(WarmerState::default()),
        }
    }

    /// Rounded MiB currently pinned in warm `mmap` handles (matches Python `round()`).
    pub fn warm_ram_mb(&self) -> usize {
        let bytes = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .total_bytes;
        (bytes as f64 / (1024.0 * 1024.0)).round_ties_even() as usize
    }

    /// Number of active mapped files.
    pub fn warm_files(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .handles
            .len()
    }

    /// Total mapped bytes currently tracked.
    pub fn warm_bytes(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .total_bytes
    }

    /// Maps `paths` read-only, advises `MADV_WILLNEED`, swaps active handles, and drops prior maps.
    pub fn warm(&self, paths: &[PathBuf]) -> (usize, usize) {
        let mut new_handles = Vec::with_capacity(paths.len());
        let mut total_bytes: usize = 0;

        for path in paths {
            let Ok(file) = OpenOptions::new().read(true).open(path) else {
                continue;
            };
            let Ok(meta) = file.metadata() else {
                continue;
            };
            if !meta.is_file() || meta.len() == 0 {
                continue;
            }
            let Ok(size) = usize::try_from(meta.len()) else {
                continue;
            };
            // SAFETY: The file is opened read-only and verified non-empty; MemoryWarmer never
            // creates or exposes `&[u8]` references to the mapped memory, so concurrent external
            // modification cannot cause Rust aliasing UB, and mappings are only used for madvise.
            let Ok(mmap) = (unsafe { MmapOptions::new().len(size).map(&file) }) else {
                continue;
            };
            #[cfg(unix)]
            {
                let _ = mmap.advise(Advice::WillNeed);
            }
            new_handles.push(WarmEntry {
                _file: file,
                mmap,
                _size: size,
            });
            total_bytes = total_bytes.saturating_add(size);
        }

        let count = new_handles.len();
        let old = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let old = std::mem::replace(&mut guard.handles, new_handles);
            guard.total_bytes = total_bytes;
            old
        };
        drop(old);
        (count, total_bytes)
    }

    /// Advises `MADV_DONTNEED` on all active mappings and closes them outside the mutex.
    pub fn release(&self) {
        let old = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            guard.total_bytes = 0;
            std::mem::take(&mut guard.handles)
        };
        for entry in old {
            #[cfg(unix)]
            {
                // SAFETY: MemoryWarmer never exposes `&[u8]` borrows of `entry.mmap`, no other
                // threads can access `entry` after `std::mem::take`, and `entry` is dropped
                // immediately after issuing `MADV_DONTNEED`.
                let _ = unsafe { entry.mmap.unchecked_advise(UncheckedAdvice::DontNeed) };
            }
            drop(entry);
        }
    }
}

impl Drop for MemoryWarmer {
    fn drop(&mut self) {
        self.release();
    }
}
