// SPDX-License-Identifier: GPL-3.0-only
//! Construct a fresh filesystem before exec. All mount operations are in a
//! new, private mount namespace owned by an unprivileged user namespace.
//! Landlock is installed *after* pivot_root so it covers the actual mounts.

#[path = "private_root/digitalis.rs"]
mod digitalis;

#[path = "private_root/fonts.rs"]
mod fonts;

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::os::unix::fs::symlink;
use std::path::{Component, Path, PathBuf};

use rustix::fs::{StatVfsMountFlags as Vfs, statvfs};
use rustix::mount::{
    MountFlags as M, MountPropagationFlags as Propagation, UnmountFlags, mount, mount_bind,
    mount_change, mount_remount, unmount,
};
use rustix::process::pivot_root;
use rustix::thread::{CapabilitySet, CapabilitySets, set_capabilities};
use shiraz_sandbox::linux_namespaces::enter_app_namespaces;
use shiraz_sandbox::{LinuxExecPlan, Result, SandboxError};

fn stage(path: &Path, err: impl std::fmt::Display) -> SandboxError {
    io::Error::other(format!("{}: {err}", path.display())).into()
}

fn grants(plan: &LinuxExecPlan) -> Result<BTreeMap<PathBuf, bool>> {
    let mut paths = BTreeMap::new();
    for (group, writable) in [
        (&plan.read_only_paths, false),
        (&plan.read_write_paths, true),
    ] {
        for raw in group {
            let path = Path::new(raw);
            if !path.is_absolute()
                || path.components().any(|c| c == Component::ParentDir)
                || [
                    "/",
                    "/home",
                    "/root",
                    "/tmp",
                    "/var/tmp",
                    "/dev",
                    "/dev/shm",
                    "/proc",
                    "/sys",
                    "/etc",
                    "/run",
                    "/run/user",
                ]
                .iter()
                .any(|p| path == Path::new(p))
            {
                return Err(stage(path, "invalid private filesystem grant"));
            }
            if !path.try_exists()? {
                if writable {
                    return Err(stage(path, "missing writable path"));
                }
                continue; // Optional system libraries and configuration files.
            }
            if writable && fs::canonicalize(path)? != path {
                return Err(stage(path, "aliased writable grant"));
            }
            paths
                .entry(path.to_owned())
                .and_modify(|v| *v |= writable)
                .or_insert(writable);
        }
    }
    // Never descend into a host mount to create another mount point. Overlap
    // with different access would also make the policy ambiguous.
    let mut outer = BTreeMap::new();
    for (path, writable) in paths {
        if let Some(parent) = path.ancestors().skip(1).find_map(|p| outer.get(p)) {
            if *parent != writable {
                return Err(stage(&path, "overlapping access modes"));
            }
        } else {
            outer.insert(path, writable);
        }
    }
    Ok(outer)
}

fn readonly(target: &Path) -> io::Result<()> {
    // Preserve restrictions inherited from the parent mount namespace.
    let inherited = statvfs(target)?.f_flag;
    let mut flags = M::BIND | M::RDONLY | M::NOSUID;
    for (from, to) in [
        (Vfs::NODEV, M::NODEV),
        (Vfs::NOEXEC, M::NOEXEC),
        (Vfs::NOATIME, M::NOATIME),
        (Vfs::NODIRATIME, M::NODIRATIME),
        (Vfs::RELATIME, M::RELATIME),
    ] {
        if inherited.contains(from) {
            flags |= to;
        }
    }
    mount_remount(target, flags, "")?;
    Ok(())
}

/// Check after the first exec so CLOEXEC descriptors from the launcher
/// have already gone away. Drop the directory iterator before checking its FD.
fn check_descriptors(pass: &[i32]) -> Result<()> {
    let dir = Path::new("/proc/self/fd");
    let entries = dir.read_dir()?.collect::<io::Result<Vec<_>>>()?;
    let numbers: Vec<_> = entries
        .iter()
        .filter_map(|e| e.file_name().to_str()?.parse::<i32>().ok())
        .collect();
    drop(entries);
    for fd in numbers {
        if fd > 2 && !pass.contains(&fd) {
            match fs::read_link(dir.join(fd.to_string())) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                Err(e) => return Err(e.into()),
                Ok(_) => return Err(stage(dir, format!("unexpected inherited descriptor {fd}"))),
            }
        }
    }
    Ok(())
}

pub(super) fn enter(
    root: &Path,
    plan: &mut LinuxExecPlan,
    pass: &[i32],
    digitalis_system: Option<&Path>,
) -> Result<()> {
    check_descriptors(pass)?;
    let cwd = std::env::current_dir()?;
    if !root.is_absolute() || root != fs::canonicalize(root)? || root.read_dir()?.next().is_some() {
        return Err(stage(root, "expected an empty private mount point"));
    }
    let paths = grants(plan)?;
    enter_app_namespaces(plan.seccomp_deny_network)?;
    mount_change("/", Propagation::PRIVATE | Propagation::REC)
        .map_err(|e| stage(Path::new("/"), e))?;
    mount(
        "tmpfs",
        root,
        "tmpfs",
        M::NOSUID | M::NODEV | M::NOEXEC,
        Some(c"size=256m,nr_inodes=16384,mode=0700"),
    )
    .map_err(|e| stage(root, e))?;

    // Build the entire skeleton on the blank tmpfs before attaching any
    // user-controlled directory, socket, device or file.
    for dir in [
        ".old",
        "proc",
        "dev/shm",
        "tmp",
        "etc",
        "run",
        "sys/class/input",
        "sys/class/net",
    ] {
        fs::create_dir_all(root.join(dir))?;
    }
    // No raw host input devices are exported. Offline namespaces likewise
    // have no host interfaces to enumerate.
    plan.read_only_paths
        .extend(["/sys/class/input".into(), "/sys/class/net".into()]);
    // libcore obtains user.name from getpwuid_r() during boot. Supply
    // exactly one synthetic account instead of exposing host accounts.
    let uid = rustix::process::getuid().as_raw();
    let gid = rustix::process::getgid().as_raw();
    fs::write(
        root.join("etc/passwd"),
        format!("android:x:{uid}:{gid}::/:/bin/false\n"),
    )?;
    fs::write(root.join("etc/group"), format!("android:x:{gid}:\n"))?;
    plan.read_only_paths
        .extend(["/etc/passwd".into(), "/etc/group".into()]);
    for source in paths.keys() {
        let target = root.join(source.strip_prefix("/").expect("absolute path checked"));
        if source.is_dir() {
            fs::create_dir_all(&target)?;
        } else {
            fs::create_dir_all(target.parent().expect("non-root path"))?;
            fs::File::create_new(&target)?;
        }
    }
    if paths.contains_key(Path::new("/proc/self")) {
        symlink("self", root.join(format!("proc/{}", std::process::id())))?;
        symlink("self/net", root.join("proc/net"))?;
        symlink("/proc/self/fd", root.join("dev/fd"))?;
    }
    if let Some(system) = digitalis_system {
        digitalis::aliases(root, system, &paths)?;
    }
    if let Some(xml) = fonts::stage(
        root,
        digitalis_system.unwrap_or(Path::new("/system")),
        &paths,
    )? {
        plan.read_only_paths
            .push(xml.to_string_lossy().into_owned());
    }
    for (source, writable) in &paths {
        let target = root.join(source.strip_prefix("/").expect("absolute path checked"));
        mount_bind(source, &target).map_err(|e| stage(source, e))?;
        if !writable {
            readonly(&target).map_err(|e| stage(source, e))?;
        }
    }
    // Alias only files already mounted read-only in this private root. Do
    // not bind the host's whole system tree or resolve this link before pivot.
    if let Some(system) = digitalis_system
        && system != Path::new("/system")
    {
        symlink(system, root.join("system"))?;
    }
    pivot_root(root, root.join(".old")).map_err(|e| stage(root, e))?;
    std::env::set_current_dir("/")?;
    unmount("/.old", UnmountFlags::DETACH).map_err(|e| stage(Path::new("/.old"), e))?;
    fs::remove_dir("/.old")?;
    std::env::set_current_dir(cwd)?;
    set_capabilities(
        None,
        CapabilitySets {
            effective: CapabilitySet::empty(),
            inheritable: CapabilitySet::empty(),
            permitted: CapabilitySet::empty(),
        },
    )
    .map_err(|e| stage(Path::new("/"), e))?;
    // This directory belongs to the new tmpfs. Never grant the host's shm.
    plan.read_write_paths.push("/dev/shm".to_owned());
    // libdrm enumerates the private directory of exported render nodes.
    // These are synthetic parents and contain no other host devices.
    plan.read_only_paths
        .extend(["/dev/dri".into(), "/sys".into()]);
    Ok(())
}
