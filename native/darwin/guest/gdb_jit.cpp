// SPDX-License-Identifier: GPL-3.0-only
#include "shiraz/darwin/guest/gdb_jit.hpp"
#include <algorithm>
#include <cstdint>
#include <cstring>
#include <mutex>
#include <utility>
#include <vector>

extern "C" {
__attribute__((visibility("default"), used)) struct jit_descriptor __jit_debug_descriptor = {
    1, JIT_NOACTION, nullptr, nullptr};

__attribute__((visibility("default"), noinline, used)) void __jit_debug_register_code(void) {
    // Compiler barrier so debuggers breakpointing here observe the updated descriptor.
    asm volatile("" ::: "memory");
}
}

namespace shiraz::guest {
namespace {

constexpr uint16_t kEtDyn = 3;
constexpr uint16_t kEmAarch64 = 183;
constexpr uint32_t kPtLoad = 1;
constexpr uint32_t kPfX = 1;
constexpr uint32_t kShtSymtab = 2;
constexpr uint32_t kShtStrtab = 3;
constexpr uint32_t kShtNobits = 8;
constexpr uint64_t kShfAlloc = 0x2;
constexpr uint64_t kShfExecinstr = 0x4;
constexpr uint16_t kShnUndef = 0;
constexpr size_t kMaxPhdrs = 64;
constexpr size_t kMaxSymbols = 65536;
constexpr size_t kMaxSymfileBytes = 8u << 20;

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

static_assert(sizeof(Elf64Ehdr) == 64 && sizeof(Elf64Phdr) == 56 && sizeof(Elf64Shdr) == 64 &&
              sizeof(Elf64Sym) == 24);

// Heap-allocated synchronization primitives avoid static destructor ordering hazards
// with guest loader teardown.
std::mutex& jit_mutex() {
    static auto* mutex = new std::mutex();
    return *mutex;
}

size_t& jit_count() {
    static auto* count = new size_t(0);
    return *count;
}

template <typename T> void append_pod(std::string& out, const T& value) {
    out.append(reinterpret_cast<const char*>(&value), sizeof(T));
}

void align_to(std::string& out, size_t alignment) {
    size_t rem = out.size() % alignment;
    if (rem != 0)
        out.append(alignment - rem, '\0');
}

std::string build_symfile(const Elf& elf, uint64_t load_bias) {
    const size_t phnum = std::min(elf.segments.size(), kMaxPhdrs);
    uint64_t exec_begin = UINT64_MAX;
    uint64_t exec_end = 0;
    uint64_t any_begin = UINT64_MAX;
    uint64_t any_end = 0;

    std::vector<Elf64Phdr> phdrs;
    phdrs.reserve(phnum);
    for (size_t i = 0; i < phnum; ++i) {
        const auto& seg = elf.segments[i];
        const uint64_t vaddr = load_bias + seg.address;
        const uint64_t vend = vaddr + seg.memory_size;
        if (vaddr < any_begin)
            any_begin = vaddr;
        if (vend > any_end)
            any_end = vend;
        if ((seg.flags & kPfX) != 0) {
            if (vaddr < exec_begin)
                exec_begin = vaddr;
            if (vend > exec_end)
                exec_end = vend;
        }
        Elf64Phdr ph{};
        ph.p_type = kPtLoad;
        ph.p_flags = seg.flags;
        ph.p_offset = 0;
        ph.p_vaddr = vaddr;
        ph.p_paddr = vaddr;
        ph.p_filesz = 0;
        ph.p_memsz = seg.memory_size;
        ph.p_align = 16384;
        phdrs.push_back(ph);
    }

    if (exec_begin == UINT64_MAX) {
        exec_begin = (any_begin == UINT64_MAX) ? load_bias : any_begin;
        exec_end = (any_end > exec_begin) ? any_end : exec_begin;
    }

    static const char kShstrtab[] = "\0.text\0.shstrtab\0.strtab\0.symtab\0";
    constexpr uint32_t kShNameText = 1;
    constexpr uint32_t kShNameShstrtab = 7;
    constexpr uint32_t kShNameStrtab = 17;
    constexpr uint32_t kShNameSymtab = 25;

    std::vector<const Symbol*> locals;
    std::vector<const Symbol*> globals;
    locals.reserve(elf.symbols.size());
    globals.reserve(elf.symbols.size());
    for (const auto& sym : elf.symbols) {
        if (sym.name.empty() || sym.section == kShnUndef || sym.address == 0)
            continue;
        if ((sym.info >> 4) == 0)
            locals.push_back(&sym);
        else
            globals.push_back(&sym);
    }

    std::string strtab(1, '\0');
    std::vector<Elf64Sym> symtab(1); // STN_UNDEF at index 0.
    const size_t base_overhead = sizeof(Elf64Ehdr) + phnum * sizeof(Elf64Phdr) + sizeof(kShstrtab) +
                                 5 * sizeof(Elf64Shdr) + 64;

    auto push_symbols = [&](const std::vector<const Symbol*>& group) -> uint32_t {
        uint32_t added = 0;
        for (const Symbol* sym : group) {
            if (symtab.size() >= kMaxSymbols)
                break;
            const size_t need = base_overhead + strtab.size() + sym->name.size() + 1 +
                                (symtab.size() + 1) * sizeof(Elf64Sym);
            if (need > kMaxSymfileBytes)
                break;
            Elf64Sym entry{};
            entry.st_name = static_cast<uint32_t>(strtab.size());
            entry.st_info = sym->info;
            entry.st_other = sym->visibility;
            entry.st_shndx = 1; // .text
            entry.st_value = load_bias + sym->address;
            entry.st_size = sym->size;
            strtab.append(sym->name);
            strtab.push_back('\0');
            symtab.push_back(entry);
            ++added;
        }
        return added;
    };

    const uint32_t local_count = push_symbols(locals);
    push_symbols(globals);

    std::string out;
    out.reserve(sizeof(Elf64Ehdr) + phnum * sizeof(Elf64Phdr) + sizeof(kShstrtab) + strtab.size() +
                symtab.size() * sizeof(Elf64Sym) + 5 * sizeof(Elf64Shdr) + 32);

    Elf64Ehdr ehdr{};
    ehdr.e_ident[0] = 0x7f;
    ehdr.e_ident[1] = 'E';
    ehdr.e_ident[2] = 'L';
    ehdr.e_ident[3] = 'F';
    ehdr.e_ident[4] = 2; // ELFCLASS64
    ehdr.e_ident[5] = 1; // ELFDATA2LSB
    ehdr.e_ident[6] = 1; // EV_CURRENT
    ehdr.e_type = kEtDyn;
    ehdr.e_machine = kEmAarch64;
    ehdr.e_version = 1;
    ehdr.e_phoff = phdrs.empty() ? 0 : sizeof(Elf64Ehdr);
    ehdr.e_ehsize = sizeof(Elf64Ehdr);
    ehdr.e_phentsize = sizeof(Elf64Phdr);
    ehdr.e_phnum = static_cast<uint16_t>(phdrs.size());
    ehdr.e_shentsize = sizeof(Elf64Shdr);
    ehdr.e_shnum = 5;
    ehdr.e_shstrndx = 2;
    append_pod(out, ehdr);

    for (const auto& ph : phdrs)
        append_pod(out, ph);

    const uint64_t text_offset = out.size();
    const uint64_t shstrtab_offset = out.size();
    out.append(kShstrtab, sizeof(kShstrtab) - 1);

    const uint64_t strtab_offset = out.size();
    out.append(strtab);

    align_to(out, 8);
    const uint64_t symtab_offset = out.size();
    for (const auto& s : symtab)
        append_pod(out, s);

    align_to(out, 8);
    const uint64_t shoff = out.size();

    Elf64Shdr sh_null{};
    Elf64Shdr sh_text{};
    sh_text.sh_name = kShNameText;
    sh_text.sh_type = kShtNobits;
    sh_text.sh_flags = kShfAlloc | kShfExecinstr;
    sh_text.sh_addr = exec_begin;
    sh_text.sh_offset = text_offset;
    sh_text.sh_size = exec_end - exec_begin;
    sh_text.sh_addralign = 16;

    Elf64Shdr sh_shstrtab{};
    sh_shstrtab.sh_name = kShNameShstrtab;
    sh_shstrtab.sh_type = kShtStrtab;
    sh_shstrtab.sh_offset = shstrtab_offset;
    sh_shstrtab.sh_size = sizeof(kShstrtab) - 1;
    sh_shstrtab.sh_addralign = 1;

    Elf64Shdr sh_strtab{};
    sh_strtab.sh_name = kShNameStrtab;
    sh_strtab.sh_type = kShtStrtab;
    sh_strtab.sh_offset = strtab_offset;
    sh_strtab.sh_size = strtab.size();
    sh_strtab.sh_addralign = 1;

    Elf64Shdr sh_symtab{};
    sh_symtab.sh_name = kShNameSymtab;
    sh_symtab.sh_type = kShtSymtab;
    sh_symtab.sh_offset = symtab_offset;
    sh_symtab.sh_size = symtab.size() * sizeof(Elf64Sym);
    sh_symtab.sh_link = 3;
    sh_symtab.sh_info = 1 + local_count;
    sh_symtab.sh_addralign = 8;
    sh_symtab.sh_entsize = sizeof(Elf64Sym);

    append_pod(out, sh_null);
    append_pod(out, sh_text);
    append_pod(out, sh_shstrtab);
    append_pod(out, sh_strtab);
    append_pod(out, sh_symtab);

    std::memcpy(&out[offsetof(Elf64Ehdr, e_shoff)], &shoff, sizeof(shoff));
    return out;
}

} // namespace

GdbJitRegistration::GdbJitRegistration(std::string symfile) : symfile_(std::move(symfile)) {
    entry_ = new jit_code_entry{};
    entry_->symfile_addr = symfile_.data();
    entry_->symfile_size = static_cast<uint64_t>(symfile_.size());

    std::lock_guard<std::mutex> lock(jit_mutex());
    entry_->next_entry = __jit_debug_descriptor.first_entry;
    entry_->prev_entry = nullptr;
    if (__jit_debug_descriptor.first_entry)
        __jit_debug_descriptor.first_entry->prev_entry = entry_;
    __jit_debug_descriptor.first_entry = entry_;
    __jit_debug_descriptor.relevant_entry = entry_;
    __jit_debug_descriptor.action_flag = JIT_REGISTER_FN;
    __jit_debug_register_code();
    __jit_debug_descriptor.action_flag = JIT_NOACTION;
    __jit_debug_descriptor.relevant_entry = nullptr;
    ++jit_count();
}

GdbJitRegistration::~GdbJitRegistration() {
    if (!entry_)
        return;
    std::lock_guard<std::mutex> lock(jit_mutex());
    if (entry_->prev_entry)
        entry_->prev_entry->next_entry = entry_->next_entry;
    else if (__jit_debug_descriptor.first_entry == entry_)
        __jit_debug_descriptor.first_entry = entry_->next_entry;
    if (entry_->next_entry)
        entry_->next_entry->prev_entry = entry_->prev_entry;
    entry_->prev_entry = nullptr;
    entry_->next_entry = nullptr;
    __jit_debug_descriptor.relevant_entry = entry_;
    __jit_debug_descriptor.action_flag = JIT_UNREGISTER_FN;
    __jit_debug_register_code();
    __jit_debug_descriptor.action_flag = JIT_NOACTION;
    __jit_debug_descriptor.relevant_entry = nullptr;
    delete entry_;
    entry_ = nullptr;
    --jit_count();
}

std::unique_ptr<GdbJitRegistration> register_gdb_jit_module(const std::string& /*name*/,
                                                            const Elf& elf, uint64_t load_bias) {
    return std::make_unique<GdbJitRegistration>(build_symfile(elf, load_bias));
}

size_t gdb_jit_registered_count() {
    std::lock_guard<std::mutex> lock(jit_mutex());
    return jit_count();
}

} // namespace shiraz::guest
