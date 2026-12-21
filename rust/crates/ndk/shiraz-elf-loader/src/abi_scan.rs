// SPDX-License-Identifier: GPL-3.0-only
//! Static import inventory. Runtime symbol lookup and Java references cannot
//! be inferred from the dynamic symbol table.
use crate::elf64::{Elf, Symbol};

#[derive(Debug, Clone, Copy)]
pub struct Import<'a> {
    pub symbol: Symbol<'a>,
    pub references: usize,
}

impl<'a> Elf<'a> {
    /// Keep imports with no explicit relocation. A zero count is useful when
    /// distinguishing a symbol declaration from a static call site.
    pub fn imports(&self) -> impl Iterator<Item = Import<'a>> + '_ {
        let mut counts = vec![0; self.symbols.len()];
        for r in &self.relocations {
            if let Some(n) = counts.get_mut(r.symbol as usize) {
                *n += 1;
            }
        }
        self.symbols
            .iter()
            .copied()
            .zip(counts)
            .filter(|(s, _)| s.is_import())
            .map(|(symbol, references)| Import { symbol, references })
    }
}
