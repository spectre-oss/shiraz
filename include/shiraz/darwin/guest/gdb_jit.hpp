// SPDX-License-Identifier: GPL-3.0-only
#pragma once
#include "shiraz/darwin/guest/elf.hpp"
#include <cstddef>
#include <cstdint>
#include <memory>
#include <string>

// Standard GDB/LLDB JIT compilation interface (llvm.org/docs/DebuggingJITedCode.html).
// Symbols must stay default-visible even when built with -fvisibility=hidden.
extern "C" {
enum jit_actions_t {
    JIT_NOACTION = 0,
    JIT_REGISTER_FN = 1,
    JIT_UNREGISTER_FN = 2,
};

struct jit_code_entry {
    struct jit_code_entry* next_entry;
    struct jit_code_entry* prev_entry;
    const char* symfile_addr;
    uint64_t symfile_size;
};

struct jit_descriptor {
    uint32_t version;
    uint32_t action_flag;
    struct jit_code_entry* relevant_entry;
    struct jit_code_entry* first_entry;
};

extern struct jit_descriptor __jit_debug_descriptor;
void __jit_debug_register_code(void);
}

namespace shiraz::guest {

// RAII registration holding an in-memory relocated ELF64 symfile for LLDB/GDB.
class GdbJitRegistration {
  public:
    explicit GdbJitRegistration(std::string symfile);
    ~GdbJitRegistration();

    GdbJitRegistration(const GdbJitRegistration&) = delete;
    GdbJitRegistration& operator=(const GdbJitRegistration&) = delete;

    const jit_code_entry* entry() const {
        return entry_;
    }

  private:
    std::string symfile_;
    jit_code_entry* entry_ = nullptr;
};

// Build an in-memory relocated ELF64 AArch64 symfile and register it with __jit_debug_descriptor.
std::unique_ptr<GdbJitRegistration> register_gdb_jit_module(const std::string& name, const Elf& elf,
                                                            uint64_t load_bias);

// Number of currently registered guest ELF modules in __jit_debug_descriptor.
size_t gdb_jit_registered_count();

} // namespace shiraz::guest
