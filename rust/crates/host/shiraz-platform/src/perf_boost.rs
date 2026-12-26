// SPDX-License-Identifier: GPL-3.0-only
//! big.LITTLE CPU affinity launch boost and GPU devfreq minimum-frequency boost.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

pub const DEFAULT_CPU_SYSFS_ROOT: &str = "/sys/devices/system/cpu";
pub const DEFAULT_DEVFREQ_SYSFS_ROOT: &str = "/sys/class/devfreq";

static BIG_CPUS_CACHE: OnceLock<Vec<usize>> = OnceLock::new();
static GPU_BOOST_STATE: OnceLock<Mutex<HashMap<PathBuf, (String, u64)>>> = OnceLock::new();

/// Returns sorted BIG CPU indices on heterogeneous big.LITTLE Linux SoCs, or empty `Vec`.
pub fn detect_big_cpus(cpu_root: Option<&Path>) -> Vec<usize> {
    let default_root = Path::new(DEFAULT_CPU_SYSFS_ROOT);
    match cpu_root {
        None => BIG_CPUS_CACHE
            .get_or_init(|| scan_big_cpus(default_root))
            .clone(),
        Some(p) if p == default_root => BIG_CPUS_CACHE
            .get_or_init(|| scan_big_cpus(default_root))
            .clone(),
        Some(custom) => scan_big_cpus(custom),
    }
}

/// Choose a brief UI-thread migration target before entering any sandbox.
/// The native presentation loop accepts comma-separated indices. Keep an
/// explicit override, including an empty value used to disable the hint.
pub fn mobile_input_cpus(
    env: &BTreeMap<String, String>,
    cpu_root: Option<&Path>,
) -> Option<String> {
    if env.contains_key("SHIRAZ_INPUT_CPUS")
        || env.get("SHIRAZ_SINGLE_WINDOW").map(String::as_str) != Some("1")
        || env
            .get("SHIRAZ_FORM_FACTOR")
            .is_some_and(|factor| factor != "mobile")
    {
        return None;
    }
    let cpus = detect_big_cpus(cpu_root);
    (!cpus.is_empty()).then(|| {
        cpus.iter()
            .map(usize::to_string)
            .collect::<Vec<_>>()
            .join(",")
    })
}

fn scan_big_cpus(cpu_root: &Path) -> Vec<usize> {
    if !cpu_root.is_dir() {
        return Vec::new();
    }
    let mut freqs: Vec<(usize, u64)> = Vec::new();
    let Ok(entries) = std::fs::read_dir(cpu_root) else {
        return Vec::new();
    };
    for entry in entries.flatten() {
        let name_os = entry.file_name();
        let Some(name) = name_os.to_str() else {
            continue;
        };
        let Some(suffix) = name.strip_prefix("cpu") else {
            continue;
        };
        if suffix.is_empty() || !suffix.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let Ok(cpu_id) = suffix.parse::<usize>() else {
            continue;
        };
        let entry_path = entry.path();
        for fname in ["cpufreq/cpuinfo_max_freq", "cpufreq/scaling_max_freq"] {
            let p = entry_path.join(fname);
            if p.is_file()
                && let Ok(raw) = std::fs::read_to_string(&p)
            {
                let trimmed = raw.trim();
                if !trimmed.is_empty()
                    && trimmed.bytes().all(|b| b.is_ascii_digit())
                    && let Ok(freq) = trimmed.parse::<u64>()
                    && freq > 0
                {
                    freqs.push((cpu_id, freq));
                    break;
                }
            }
        }
    }

    if freqs.len() < 2 {
        return Vec::new();
    }
    let max_f = freqs.iter().map(|&(_, f)| f).max().unwrap_or(0);
    let min_f = freqs.iter().map(|&(_, f)| f).min().unwrap_or(0);
    if max_f <= min_f {
        return Vec::new();
    }
    let threshold = (max_f as f64 * 0.95) as u64;
    let mut big: Vec<usize> = freqs
        .iter()
        .filter(|&&(_, f)| f >= threshold)
        .map(|&(id, _)| id)
        .collect();
    big.sort_unstable();
    if big.is_empty() || big.len() >= freqs.len() {
        Vec::new()
    } else {
        big
    }
}

#[cfg(target_os = "linux")]
fn set_process_threads_affinity(pid: u32, cpus: &rustix::thread::CpuSet) -> bool {
    use rustix::process::Pid;
    use rustix::thread::sched_setaffinity;

    let mut any = false;
    let task_dir = format!("/proc/{pid}/task");
    if let Ok(entries) = std::fs::read_dir(&task_dir) {
        for entry in entries.flatten() {
            if let Some(tid_str) = entry.file_name().to_str()
                && let Ok(tid_raw) = tid_str.parse::<i32>()
                && sched_setaffinity(Pid::from_raw(tid_raw), cpus).is_ok()
            {
                any = true;
            }
        }
    }
    if !any
        && let Ok(raw_pid) = i32::try_from(pid)
        && sched_setaffinity(Pid::from_raw(raw_pid), cpus).is_ok()
    {
        any = true;
    }
    any
}

/// Temporarily pins all threads of `pid` to BIG cores on heterogeneous big.LITTLE Linux SoCs,
/// sweeping newly-spawned startup threads and restoring after `duration`.
pub fn boost_process_big_cores(pid: u32, duration: Duration) -> bool {
    #[cfg(target_os = "linux")]
    {
        use rustix::process::Pid;
        use rustix::thread::{CpuSet, sched_getaffinity};

        let big_cpus = detect_big_cpus(None);
        if big_cpus.is_empty() {
            return false;
        }
        let Ok(raw_pid) = i32::try_from(pid) else {
            return false;
        };
        let target_pid = Pid::from_raw(raw_pid);
        let Ok(orig) = sched_getaffinity(target_pid) else {
            return false;
        };
        let mut target = CpuSet::new();
        for &cpu in &big_cpus {
            if orig.is_set(cpu) {
                target.set(cpu);
            }
        }
        if target.count() == 0 || target == orig {
            return false;
        }
        if !set_process_threads_affinity(pid, &target) {
            return false;
        }
        if !duration.is_zero() {
            let _ = std::thread::Builder::new()
                .name("shiraz-cpu-boost-restore".to_owned())
                .spawn(move || {
                    if duration >= Duration::from_millis(600) {
                        std::thread::sleep(Duration::from_millis(100));
                        let _ = set_process_threads_affinity(pid, &target);
                        std::thread::sleep(Duration::from_millis(250));
                        let _ = set_process_threads_affinity(pid, &target);
                        let rem = duration.saturating_sub(Duration::from_millis(350));
                        if !rem.is_zero() {
                            std::thread::sleep(rem);
                        }
                    } else {
                        std::thread::sleep(duration);
                    }
                    let _ = set_process_threads_affinity(pid, &orig);
                });
        }
        true
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (pid, duration);
        false
    }
}

/// Temporarily raises writable mobile GPU devfreq `min_freq` to `max_freq` for `duration`.
pub fn boost_gpu_freq(duration: Duration) -> bool {
    boost_gpu_freq_in(Path::new(DEFAULT_DEVFREQ_SYSFS_ROOT), duration)
}

/// Testable devfreq GPU boost operating on `devfreq_root` with generation-counter restore guard.
pub fn boost_gpu_freq_in(devfreq_root: &Path, duration: Duration) -> bool {
    if !devfreq_root.is_dir() {
        return false;
    }
    let Ok(entries) = std::fs::read_dir(devfreq_root) else {
        return false;
    };
    let state_lock = GPU_BOOST_STATE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut boosted = false;

    for entry in entries.flatten() {
        let name = entry.file_name();
        if !name.to_string_lossy().to_ascii_lowercase().contains("gpu") {
            continue;
        }
        let entry_path = entry.path();
        let min_p = entry_path.join("min_freq");
        let max_p = entry_path.join("max_freq");
        if !min_p.is_file() || !max_p.is_file() || !is_writable_file(&min_p) {
            continue;
        }
        let Ok(max_raw) = std::fs::read_to_string(&max_p) else {
            continue;
        };
        let Ok(cur_raw) = std::fs::read_to_string(&min_p) else {
            continue;
        };
        let max_val = max_raw.trim().to_owned();
        let cur_val = cur_raw.trim().to_owned();
        if max_val.is_empty()
            || cur_val.is_empty()
            || !max_val.bytes().all(|b| b.is_ascii_digit())
            || !cur_val.bytes().all(|b| b.is_ascii_digit())
        {
            continue;
        }

        let generation = {
            let mut map = match state_lock.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            let (orig_val, next_gen) = match map.get(&min_p) {
                Some((orig, prev_gen)) => (orig.clone(), *prev_gen + 1),
                None => (cur_val.clone(), 1),
            };
            map.insert(min_p.clone(), (orig_val, next_gen));
            next_gen
        };

        if cur_val != max_val && std::fs::write(&min_p, format!("{max_val}\n")).is_err() {
            continue;
        }
        boosted = true;

        let restore_path = min_p.clone();
        let _ = std::thread::Builder::new()
            .name("shiraz-gpu-boost-restore".to_owned())
            .spawn(move || {
                if !duration.is_zero() {
                    std::thread::sleep(duration);
                }
                let orig_freq = {
                    let mut map = match state_lock.lock() {
                        Ok(g) => g,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                    match map.get(&restore_path) {
                        Some((_, current_gen)) if *current_gen == generation => {
                            map.remove(&restore_path).map(|(orig, _)| orig)
                        }
                        _ => None,
                    }
                };
                if let Some(freq) = orig_freq {
                    let _ = std::fs::write(&restore_path, format!("{freq}\n"));
                }
            });
    }
    boosted
}

fn is_writable_file(path: &Path) -> bool {
    #[cfg(unix)]
    {
        rustix::fs::access(path, rustix::fs::Access::WRITE_OK).is_ok()
    }
    #[cfg(not(unix))]
    {
        std::fs::metadata(path)
            .map(|m| !m.permissions().readonly())
            .unwrap_or(false)
    }
}
