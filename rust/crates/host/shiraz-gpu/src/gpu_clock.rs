// SPDX-License-Identifier: GPL-3.0-only
//! Adaptive GPU clock floor (devfreq `min_freq`) for animating apps.
//!
//! Phone GPU governors (Adreno `simple_ondemand` on the Pixel 4a) idle at 180 MHz and ramp
//! slowly under bursty 1-3 ms frames, so touch-driven UI renders at a low clock. While an app is
//! presenting at animation rates we raise the devfreq floor to a mid frequency; a watchdog thread
//! restores the original floor after the app goes idle. Needs write access to
//! `/sys/class/devfreq/*gpu*/min_freq` (group `video` on the Pixel); silently does nothing
//! otherwise. `SHIRAZ_GPU_BOOST_MHZ=0` disables, `=<mhz>` overrides the target.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub fn find_gpu_devfreq() -> Option<PathBuf> {
    for entry in std::fs::read_dir("/sys/class/devfreq").ok()?.flatten() {
        let name = entry.file_name().to_string_lossy().to_lowercase();
        if name.contains("gpu") || name.contains("kgsl") || name.contains("mali") {
            return Some(entry.path());
        }
    }
    None
}

fn read_u64(p: &std::path::Path) -> Option<u64> {
    std::fs::read_to_string(p).ok()?.trim().parse().ok()
}

fn freqs(dir: &std::path::Path) -> Vec<u64> {
    let mut v: Vec<u64> = std::fs::read_to_string(dir.join("available_frequencies"))
        .unwrap_or_default()
        .split_whitespace()
        .filter_map(|s| s.parse().ok())
        .collect();
    v.sort_unstable();
    v
}

/// Sets the devfreq floor; returns the previous value on success.
pub fn set_min_freq(dir: &std::path::Path, hz: u64) -> Option<u64> {
    let path = dir.join("min_freq");
    let old = read_u64(&path)?;
    std::fs::write(&path, hz.to_string()).ok()?;
    Some(old)
}

struct State {
    dir: PathBuf,
    original: u64,
    target: u64,
    active: AtomicBool,
    last_present_ms: AtomicU64,
}

pub struct ClockBoost {
    state: Option<Arc<State>>,
    start: Instant,
    window_start: Instant,
    window_presents: u32,
    watchdog: Mutex<bool>,
}

impl ClockBoost {
    pub fn new() -> Self {
        let mut state = None;
        let disabled = std::env::var("SHIRAZ_GPU_BOOST_MHZ").is_ok_and(|v| v == "0");
        if !disabled && let Some(dir) = find_gpu_devfreq() {
            let list = freqs(&dir);
            let target = std::env::var("SHIRAZ_GPU_BOOST_MHZ")
                .ok()
                .and_then(|v| v.parse::<u64>().ok())
                .map(|mhz| mhz * 1_000_000)
                .or_else(|| list.get(list.len() / 2).copied());
            let original = read_u64(&dir.join("min_freq"));
            let writable = std::fs::OpenOptions::new()
                .write(true)
                .open(dir.join("min_freq"))
                .is_ok();
            if let (Some(target), Some(original), true) = (target, original, writable) {
                state = Some(Arc::new(State {
                    dir,
                    original,
                    target,
                    active: AtomicBool::new(false),
                    last_present_ms: AtomicU64::new(0),
                }));
            }
        }
        let now = Instant::now();
        Self {
            state,
            start: now,
            window_start: now,
            window_presents: 0,
            watchdog: Mutex::new(false),
        }
    }

    /// Call once per presented frame.
    pub fn on_present(&mut self) {
        let Some(st) = self.state.clone() else { return };
        let now = Instant::now();
        st.last_present_ms.store(
            now.duration_since(self.start).as_millis() as u64 + 1,
            Ordering::Relaxed,
        );
        self.window_presents += 1;
        let elapsed = now.duration_since(self.window_start);
        if elapsed < Duration::from_millis(300) {
            return;
        }
        let fps = self.window_presents as f64 / elapsed.as_secs_f64();
        self.window_start = now;
        self.window_presents = 0;
        if fps >= 20.0
            && !st.active.load(Ordering::Relaxed)
            && set_min_freq(&st.dir, st.target).is_some()
        {
            st.active.store(true, Ordering::Relaxed);
            self.ensure_watchdog(st);
        }
    }

    fn ensure_watchdog(&self, st: Arc<State>) {
        let mut started = self.watchdog.lock().unwrap_or_else(|e| e.into_inner());
        if *started {
            return;
        }
        *started = true;
        let start = self.start;
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(Duration::from_millis(250));
                if !st.active.load(Ordering::Relaxed) {
                    continue;
                }
                let last = st.last_present_ms.load(Ordering::Relaxed);
                let now = start.elapsed().as_millis() as u64 + 1;
                if now.saturating_sub(last) > 600 {
                    let _ = set_min_freq(&st.dir, st.original);
                    st.active.store(false, Ordering::Relaxed);
                }
            }
        });
    }

    pub fn restore(&self) {
        if let Some(st) = &self.state
            && st.active.swap(false, Ordering::Relaxed)
        {
            let _ = set_min_freq(&st.dir, st.original);
        }
    }
}
