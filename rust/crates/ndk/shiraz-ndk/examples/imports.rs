// SPDX-License-Identifier: GPL-3.0-only
//! Run with cargo run -p shiraz-ndk --example imports -- path/to/lib.so
//! Output is a static translation aid. A match does not imply binary support.
#![forbid(unsafe_code)]
use shiraz_elf_loader::elf64::{Elf, MAX_FILE};
use std::{collections::BTreeMap, fs::File, io::Read};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args_os()
        .nth(1)
        .ok_or("expected an ELF64 shared object")?;
    let mut bytes = vec![];
    File::open(path)?
        .take(MAX_FILE + 1)
        .read_to_end(&mut bytes)?;
    let elf = Elf::parse(&bytes, 4096)?;
    // The catalog is the single source of names for rustdoc and this example.
    let catalog: BTreeMap<_, _> = include_str!("../src/catalog.rs")
        .lines()
        .filter_map(|line| {
            let (name, row) = line.strip_prefix("//! | `")?.split_once("` | [`")?;
            let (path, rest) = row.split_once("`]")?;
            let boundary = rest.split(" | ").nth(1)?;
            Some((name, (path, boundary)))
        })
        .collect();
    println!("import\trelocations\tboundary\tRust API");
    for import in elf.imports() {
        let name = import.symbol.name;
        let (path, boundary) = catalog.get(name).copied().unwrap_or(("-", "Unmapped"));
        println!(
            "{}\t{}\t{}\t{}",
            name.escape_default(),
            import.references,
            boundary,
            path
        );
    }
    Ok(())
}
