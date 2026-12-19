// SPDX-License-Identifier: GPL-3.0-only
#define _GNU_SOURCE
#include <fcntl.h>
#include <stdarg.h>
#include <sys/types.h>

extern int shiraz_rust_open(const char* path, int flags, mode_t mode);
#if defined(__linux__)
extern int shiraz_rust_open64(const char* path, int flags, mode_t mode);
#endif

static inline int shiraz_needs_mode(int flags) {
#ifdef O_TMPFILE
    return (flags & O_CREAT) != 0 || (flags & O_TMPFILE) == O_TMPFILE;
#else
    return (flags & O_CREAT) != 0;
#endif
}

int shiraz_c_open(const char* path, int flags, ...) {
    mode_t mode = 0;
    if (shiraz_needs_mode(flags)) {
        va_list args;
        va_start(args, flags);
        mode = (mode_t)va_arg(args, int);
        va_end(args);
    }
    return shiraz_rust_open(path, flags, mode);
}

#if defined(__linux__)
int shiraz_c_open64(const char* path, int flags, ...) {
    mode_t mode = 0;
    if (shiraz_needs_mode(flags)) {
        va_list args;
        va_start(args, flags);
        mode = (mode_t)va_arg(args, int);
        va_end(args);
    }
    return shiraz_rust_open64(path, flags, mode);
}
#endif
