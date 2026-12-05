// SPDX-License-Identifier: GPL-3.0-only
#include "shiraz/darwin/guest/loader.hpp"
#include "shiraz/darwin/guest/memory.hpp"
#include "shiraz/darwin/guest/procfs.hpp"
#include <filesystem>
#include <iostream>
#include <stdexcept>

using namespace shiraz::guest;

static void require(bool cond, const char* msg) {
    if (!cond)
        throw std::runtime_error(msg);
}

int main(int argc, char** argv) {
    try {
        require(argc == 2, "usage: procfs-memfd-probe fixture-directory");
        auto root = std::filesystem::canonical(argv[1]);
        auto providers = native_personality();
        Loader loader({root}, std::move(providers));
        auto* mod = loader.open("libprocfs_memfd.so");
        auto rc =
            invoke(reinterpret_cast<void*>(loader.symbol(mod, "run_procfs_memfd").address), {})
                .result_integers[0];
        if (rc != 0)
            throw std::runtime_error("procfs/memfd guest test failed at line " +
                                     std::to_string(rc));
        char host_exe[512];
        ssize_t n = read_proc_self_exe(host_exe, sizeof(host_exe));
        require(n > 0, "read_proc_self_exe returned empty path");
        std::cout << "M5_PROCFS_MEMFD_PASS exe_len=" << n << '\n';
        return 0;
    } catch (const std::exception& error) {
        std::cerr << "procfs-memfd-probe: " << error.what() << '\n';
        return 1;
    }
}
