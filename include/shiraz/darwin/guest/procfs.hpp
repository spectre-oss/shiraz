// SPDX-License-Identifier: GPL-3.0-only
#pragma once
#include <algorithm>
#include <cerrno>
#include <climits>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <mach-o/dyld.h>
#include <mach/mach.h>
#include <string>
#include <sys/sysctl.h>
#include <sys/types.h>
#include <unistd.h>
#include <vector>

namespace shiraz::guest {

inline bool is_proc_self_exe(const char* path) {
    if (!path || strnlen(path, 64) >= 64)
        return false;
    if (!std::strcmp(path, "/proc/self/exe"))
        return true;
    char pid_path[48];
    int n = std::snprintf(pid_path, sizeof(pid_path), "/proc/%ld/exe", long(::getpid()));
    return n > 0 && size_t(n) < sizeof(pid_path) && !std::strcmp(path, pid_path);
}

inline ssize_t read_proc_self_exe(char* output, size_t size) {
    if (!output && size) {
        errno = EFAULT;
        return -1;
    }
    if (size > (64u << 20)) {
        errno = EINVAL;
        return -1;
    }
    uint32_t cap = PATH_MAX;
    std::vector<char> buf(cap);
    if (::_NSGetExecutablePath(buf.data(), &cap) != 0) {
        if (cap == 0 || cap > 65536) {
            errno = EIO;
            return -1;
        }
        buf.resize(cap);
        if (::_NSGetExecutablePath(buf.data(), &cap) != 0) {
            errno = EIO;
            return -1;
        }
    }
    char resolved[PATH_MAX];
    const char* source = buf.data();
    if (::realpath(buf.data(), resolved))
        source = resolved;
    size_t len = std::strlen(source);
    size_t n = std::min(len, size);
    if (n)
        std::memcpy(output, source, n);
    return ssize_t(n);
}

inline int format_proc_cpuinfo(std::string& out) {
    int ncpu = 1;
    size_t sz = sizeof(ncpu);
    if (::sysctlbyname("hw.ncpu", &ncpu, &sz, nullptr, 0) != 0 || ncpu < 1)
        ncpu = 1;
    ncpu = std::min(ncpu, 256);
    std::string text;
    text.reserve(size_t(ncpu) * 220);
    for (int i = 0; i < ncpu; ++i) {
        text += "processor\t: " + std::to_string(i) + "\n";
        text += "BogoMIPS\t: 48.00\n";
        text += "Features\t: fp asimd evtstrm aes pmull sha1 sha2 crc32 atomics fphp asimdhp\n";
        text += "CPU implementer\t: 0x61\n";
        text += "CPU architecture: 8\n";
        text += "CPU variant\t: 0x0\n";
        text += "CPU part\t: 0x000\n";
        text += "CPU revision\t: 0\n\n";
    }
    out = std::move(text);
    return 0;
}

inline int format_proc_meminfo(std::string& out) {
    uint64_t memsize = 0;
    size_t sz = sizeof(memsize);
    if (::sysctlbyname("hw.memsize", &memsize, &sz, nullptr, 0) != 0 || memsize == 0)
        memsize = 4ULL * 1024 * 1024 * 1024;
    uint64_t total_kb = memsize / 1024ULL;
    vm_statistics64_data_t vm{};
    mach_msg_type_number_t count = HOST_VM_INFO64_COUNT;
    uint64_t free_kb = total_kb / 2;
    uint64_t avail_kb = free_kb;
    uint64_t cached_kb = 0;
    if (::host_statistics64(::mach_host_self(), HOST_VM_INFO64,
                            reinterpret_cast<host_info64_t>(&vm), &count) == KERN_SUCCESS) {
        uint64_t page_kb = std::max<uint64_t>(4096ULL, vm_page_size) / 1024ULL;
        free_kb = std::min(total_kb, uint64_t(vm.free_count) * page_kb);
        cached_kb = std::min(total_kb, uint64_t(vm.inactive_count) * page_kb);
        uint64_t avail_pages =
            uint64_t(vm.free_count) + uint64_t(vm.inactive_count) + uint64_t(vm.speculative_count);
        avail_kb = std::min(total_kb, avail_pages * page_kb);
    }
    char buf[512];
    int n = std::snprintf(
        buf, sizeof(buf),
        "MemTotal:       %8llu kB\n"
        "MemFree:        %8llu kB\n"
        "MemAvailable:   %8llu kB\n"
        "Buffers:               0 kB\n"
        "Cached:         %8llu kB\n",
        static_cast<unsigned long long>(total_kb), static_cast<unsigned long long>(free_kb),
        static_cast<unsigned long long>(avail_kb), static_cast<unsigned long long>(cached_kb));
    if (n < 0 || size_t(n) >= sizeof(buf))
        return EIO;
    out.assign(buf, size_t(n));
    return 0;
}

} // namespace shiraz::guest
