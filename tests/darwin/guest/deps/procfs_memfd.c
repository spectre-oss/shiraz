// SPDX-License-Identifier: GPL-3.0-only
#include <errno.h>
#include <fcntl.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <unistd.h>

extern int memfd_create(const char* name, unsigned int flags);
extern long syscall(long number, ...);

static int contains(const char* haystack, size_t len, const char* needle) {
    size_t nlen = strlen(needle);
    if (nlen == 0)
        return 1;
    if (len < nlen)
        return 0;
    for (size_t i = 0; i + nlen <= len; ++i) {
        if (memcmp(haystack + i, needle, nlen) == 0)
            return 1;
    }
    return 0;
}

int run_procfs_memfd(void) {
    // 1. memfd_create via libc export with MFD_CLOEXEC (0x1).
    int fd = memfd_create("shiraz-memfd", 0x1u);
    if (fd < 0)
        return __LINE__;
    if ((fcntl(fd, F_GETFD, 0) & FD_CLOEXEC) == 0) {
        close(fd);
        return __LINE__;
    }
    if (ftruncate(fd, 16384) != 0) {
        close(fd);
        return __LINE__;
    }
    struct stat st;
    if (fstat(fd, &st) != 0 || st.st_size < 16384) {
        close(fd);
        return __LINE__;
    }
    uint8_t* map = (uint8_t*)mmap(NULL, 16384, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    if (map == MAP_FAILED) {
        close(fd);
        return __LINE__;
    }
    map[0] = 0x5A;
    map[4095] = 0xA5;
    if (munmap(map, 16384) != 0) {
        close(fd);
        return __LINE__;
    }
    if (close(fd) != 0)
        return __LINE__;

    // 2. memfd_create via Linux AArch64 syscall 279 with MFD_CLOEXEC | MFD_ALLOW_SEALING (0x3).
    int sfd = (int)syscall(279L, "shiraz-sys", 0x3u);
    if (sfd < 0)
        return __LINE__;
    if ((fcntl(sfd, F_GETFD, 0) & FD_CLOEXEC) == 0) {
        close(sfd);
        return __LINE__;
    }
    if (ftruncate(sfd, 16384) != 0) {
        close(sfd);
        return __LINE__;
    }
    uint8_t* smap = (uint8_t*)mmap(NULL, 16384, PROT_READ | PROT_WRITE, MAP_SHARED, sfd, 0);
    if (smap == MAP_FAILED) {
        close(sfd);
        return __LINE__;
    }
    smap[17] = 0x42;
    if (smap[17] != 0x42 || munmap(smap, 16384) != 0 || close(sfd) != 0)
        return __LINE__;

    // 3. Invalid memfd_create inputs fail with Linux EFAULT/EINVAL.
    errno = 0;
    if (memfd_create(NULL, 0) != -1 || errno != EFAULT)
        return __LINE__;
    errno = 0;
    if (memfd_create("bad-flags", 0x8000u) != -1 || errno != EINVAL)
        return __LINE__;

    // 4. Synthetic /proc/cpuinfo (open, fstat, read, lseek, pread, close).
    int cpu = open("/proc/cpuinfo", O_RDONLY);
    if (cpu < 0)
        return __LINE__;
    struct stat cpust;
    if (fstat(cpu, &cpust) != 0 || !S_ISREG(cpust.st_mode)) {
        close(cpu);
        return __LINE__;
    }
    char cpubuf[2048];
    ssize_t cgot = read(cpu, cpubuf, sizeof(cpubuf));
    if (cgot <= 0 || !contains(cpubuf, (size_t)cgot, "processor") ||
        !contains(cpubuf, (size_t)cgot, "Features")) {
        close(cpu);
        return __LINE__;
    }
    if (lseek(cpu, 0, SEEK_SET) != 0) {
        close(cpu);
        return __LINE__;
    }
    char cpubuf2[128];
    ssize_t pgot = pread(cpu, cpubuf2, sizeof(cpubuf2), 0);
    if (pgot <= 0 || memcmp(cpubuf, cpubuf2, (size_t)pgot) != 0) {
        close(cpu);
        return __LINE__;
    }
    close(cpu);

    // 5. Synthetic /proc/meminfo.
    int mem = open("/proc/meminfo", O_RDONLY);
    if (mem < 0)
        return __LINE__;
    char membuf[1024];
    ssize_t mgot = read(mem, membuf, sizeof(membuf));
    close(mem);
    if (mgot <= 0 || !contains(membuf, (size_t)mgot, "MemTotal:") ||
        !contains(membuf, (size_t)mgot, "MemAvailable:"))
        return __LINE__;

    // 6. Synthetic /proc/self/exe via readlink & readlinkat (including truncation).
    char exe1[512];
    char exe2[512];
    ssize_t e1 = readlink("/proc/self/exe", exe1, sizeof(exe1));
    ssize_t e2 = readlinkat(AT_FDCWD, "/proc/self/exe", exe2, sizeof(exe2));
    if (e1 <= 0 || e1 != e2 || memcmp(exe1, exe2, (size_t)e1) != 0)
        return __LINE__;
    char tiny[4];
    ssize_t etiny = readlink("/proc/self/exe", tiny, sizeof(tiny));
    if (etiny != 4 || memcmp(tiny, exe1, 4) != 0)
        return __LINE__;

    return 0;
}
