// SPDX-License-Identifier: GPL-3.0-only
#include "shiraz/darwin/guest/gdb_jit.hpp"
#include "shiraz/darwin/guest/call.hpp"
#include "shiraz/darwin/guest/fs.hpp"
#include "shiraz/darwin/guest/io.hpp"
#include "shiraz/darwin/guest/loader.hpp"
#include "shiraz/darwin/guest/memory.hpp"
#include "shiraz/darwin/guest/signals.hpp"
#include "shiraz/darwin/guest/thread.hpp"
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <filesystem>
#include <memory>
#include <string>

namespace {

struct Elf64Ehdr {
    uint8_t e_ident[16];
    uint16_t e_type;
    uint16_t e_machine;
    uint32_t e_version;
    uint64_t e_entry;
    uint64_t e_phoff;
    uint64_t e_shoff;
    uint32_t e_flags;
    uint16_t e_ehsize;
    uint16_t e_phentsize;
    uint16_t e_phnum;
    uint16_t e_shentsize;
    uint16_t e_shnum;
    uint16_t e_shstrndx;
};

struct Elf64Phdr {
    uint32_t p_type;
    uint32_t p_flags;
    uint64_t p_offset;
    uint64_t p_vaddr;
    uint64_t p_paddr;
    uint64_t p_filesz;
    uint64_t p_memsz;
    uint64_t p_align;
};

struct Elf64Shdr {
    uint32_t sh_name;
    uint32_t sh_type;
    uint64_t sh_flags;
    uint64_t sh_addr;
    uint64_t sh_offset;
    uint64_t sh_size;
    uint32_t sh_link;
    uint32_t sh_info;
    uint64_t sh_addralign;
    uint64_t sh_entsize;
};

struct Elf64Sym {
    uint32_t st_name;
    uint8_t st_info;
    uint8_t st_other;
    uint16_t st_shndx;
    uint64_t st_value;
    uint64_t st_size;
};

bool verify_symfile(const jit_code_entry* entry, const char* symbol_name, uint64_t expected_addr) {
    if (!entry || !entry->symfile_addr || entry->symfile_size < sizeof(Elf64Ehdr))
        return false;
    const uint8_t* base = reinterpret_cast<const uint8_t*>(entry->symfile_addr);
    const size_t size = static_cast<size_t>(entry->symfile_size);

    Elf64Ehdr eh{};
    std::memcpy(&eh, base, sizeof(eh));
    if (eh.e_ident[0] != 0x7f || eh.e_ident[1] != 'E' || eh.e_ident[2] != 'L' ||
        eh.e_ident[3] != 'F' || eh.e_ident[4] != 2 || eh.e_ident[5] != 1)
        return false;
    if (eh.e_type != 3 || eh.e_machine != 183)
        return false;
    if (eh.e_phnum == 0 || eh.e_phoff + eh.e_phnum * sizeof(Elf64Phdr) > size)
        return false;
    if (eh.e_shnum != 5 || eh.e_shoff + eh.e_shnum * sizeof(Elf64Shdr) > size)
        return false;

    bool found_load = false;
    for (uint16_t i = 0; i < eh.e_phnum; ++i) {
        Elf64Phdr ph{};
        std::memcpy(&ph, base + eh.e_phoff + i * sizeof(ph), sizeof(ph));
        if (ph.p_type == 1 && ph.p_memsz > 0 && ph.p_vaddr != 0)
            found_load = true;
    }
    if (!found_load)
        return false;

    Elf64Shdr sh_strtab{};
    Elf64Shdr sh_symtab{};
    std::memcpy(&sh_strtab, base + eh.e_shoff + 3 * sizeof(Elf64Shdr), sizeof(sh_strtab));
    std::memcpy(&sh_symtab, base + eh.e_shoff + 4 * sizeof(Elf64Shdr), sizeof(sh_symtab));
    if (sh_strtab.sh_type != 3 || sh_strtab.sh_offset + sh_strtab.sh_size > size)
        return false;
    if (sh_symtab.sh_type != 2 || sh_symtab.sh_entsize != sizeof(Elf64Sym) ||
        sh_symtab.sh_offset + sh_symtab.sh_size > size)
        return false;

    const size_t count = static_cast<size_t>(sh_symtab.sh_size / sizeof(Elf64Sym));
    for (size_t i = 0; i < count; ++i) {
        Elf64Sym sym{};
        std::memcpy(&sym, base + sh_symtab.sh_offset + i * sizeof(Elf64Sym), sizeof(sym));
        if (sym.st_name >= sh_strtab.sh_size)
            continue;
        const char* sname = reinterpret_cast<const char*>(base + sh_strtab.sh_offset + sym.st_name);
        if (std::strcmp(sname, symbol_name) == 0 && sym.st_value == expected_addr)
            return true;
    }
    return false;
}

} // namespace

int main(int argc, char** argv) {
    if (argc != 2) {
        std::fprintf(stderr, "usage: %s <deps-dir>\n", argc > 0 ? argv[0] : "gdb-jit-probe");
        return 2;
    }
    if (__jit_debug_descriptor.version != 1 || __jit_debug_descriptor.first_entry != nullptr ||
        shiraz::guest::gdb_jit_registered_count() != 0) {
        std::fprintf(stderr, "unexpected initial JIT debug descriptor state\n");
        return 1;
    }

    const std::filesystem::path dir(argv[1]);
    {
        auto loader = std::make_unique<shiraz::guest::Loader>(
            std::vector<std::filesystem::path>{dir}, shiraz::guest::native_personality());
        auto* mod = loader->open(dir / "libprocfs_memfd.so");

        const size_t count = shiraz::guest::gdb_jit_registered_count();
        const uintptr_t expected_addr = loader->symbol(mod, "run_procfs_memfd").address;
        if (count == 0 || !__jit_debug_descriptor.first_entry || expected_addr == 0) {
            std::fprintf(stderr, "guest ELF was not registered with JIT descriptor\n");
            return 1;
        }

        bool matched = false;
        size_t walked = 0;
        for (const jit_code_entry* cur = __jit_debug_descriptor.first_entry; cur;
             cur = cur->next_entry) {
            ++walked;
            if (verify_symfile(cur, "run_procfs_memfd", static_cast<uint64_t>(expected_addr)))
                matched = true;
        }
        if (walked != count || !matched) {
            std::fprintf(stderr,
                         "JIT symfile verification failed (walked=%zu count=%zu matched=%d)\n",
                         walked, count, matched ? 1 : 0);
            return 1;
        }
    }

    if (shiraz::guest::gdb_jit_registered_count() != 0 ||
        __jit_debug_descriptor.first_entry != nullptr ||
        __jit_debug_descriptor.action_flag != JIT_NOACTION) {
        std::fprintf(stderr,
                     "JIT debug descriptor was not cleanly unregistered on Loader teardown\n");
        return 1;
    }

    std::printf("M5_GDB_JIT_PASS\n");
    return 0;
}
