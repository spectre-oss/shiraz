// SPDX-License-Identifier: GPL-3.0-only
use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn pick_compiler(target: &str) -> String {
    if let Ok(cc) = env::var("SHIRAZ_CC")
        && !cc.trim().is_empty()
    {
        return cc;
    }
    let target_env = format!("CC_{}", target.replace('-', "_"));
    if let Ok(cc) = env::var(&target_env)
        && !cc.trim().is_empty()
    {
        return cc;
    }
    if let Ok(cc) = env::var("CC")
        && !cc.trim().is_empty()
    {
        return cc;
    }
    for candidate in ["cc", "gcc"] {
        if Command::new(candidate)
            .arg("--version")
            .output()
            .is_ok_and(|out| out.status.success())
        {
            return candidate.to_string();
        }
    }
    "cc".to_string()
}

fn pick_archiver(target: &str) -> String {
    let target_env = format!("AR_{}", target.replace('-', "_"));
    if let Ok(ar) = env::var(&target_env)
        && !ar.trim().is_empty()
    {
        return ar;
    }
    if let Ok(ar) = env::var("AR")
        && !ar.trim().is_empty()
    {
        return ar;
    }
    "ar".to_string()
}

fn run_checked(cmd: &mut Command, step: &str) {
    let status = cmd
        .status()
        .unwrap_or_else(|e| panic!("failed to spawn {step}: {e}"));
    if !status.success() {
        panic!("{step} failed with status {status}");
    }
}

fn main() {
    let target = env::var("TARGET").unwrap_or_default();
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR must be set by Cargo"));
    let target_cc_env = format!("CC_{}", target.replace('-', "_"));
    let target_ar_env = format!("AR_{}", target.replace('-', "_"));

    println!("cargo:rerun-if-changed=src/variadic_open.c");
    println!("cargo:rerun-if-env-changed=SHIRAZ_CC");
    println!("cargo:rerun-if-env-changed=CC");
    println!("cargo:rerun-if-env-changed={target_cc_env}");
    println!("cargo:rerun-if-env-changed=AR");
    println!("cargo:rerun-if-env-changed={target_ar_env}");

    if target_os != "linux" && target_os != "macos" {
        return;
    }

    let cc = pick_compiler(&target);
    let ar = pick_archiver(&target);
    let src = Path::new("src/variadic_open.c");
    let obj = out_dir.join("variadic_open.o");
    let lib_name = "shiraz_fonts_variadic_open";
    let archive = out_dir.join(format!("lib{lib_name}.a"));

    if archive.exists() {
        let _ = std::fs::remove_file(&archive);
    }

    let mut compile = Command::new(&cc);
    compile
        .arg("-O2")
        .arg("-fPIC")
        .arg("-Wall")
        .arg("-Wextra")
        .arg("-c")
        .arg(src)
        .arg("-o")
        .arg(&obj);
    run_checked(&mut compile, "C compilation of src/variadic_open.c");

    let mut pack = Command::new(&ar);
    pack.arg("rcs").arg(&archive).arg(&obj);
    run_checked(&mut pack, "archiving libshiraz_fonts_variadic_open.a");

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static={lib_name}");
}
