// SPDX-License-Identifier: GPL-3.0-only
// Verifies macOS __DATA,__interpose shims in libshiraz-android-fonts.so and
// libshiraz-android-process.so when injected via DYLD_INSERT_LIBRARIES.

#include <assert.h>
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

static void readable_font(FILE* stream) {
    char data[5] = {0};
    assert(stream != NULL);
    assert(fread(data, 1, 4, stream) == 4 && strcmp(data, "FONT") == 0);
    assert(fclose(stream) == 0);
}

static int run_fonts(const char* host_file) {
    readable_font(fopen("/system/etc/fonts.xml", "rb"));
    readable_font(fopen("/system/fonts/Roboto-Regular.ttf", "rb"));
    readable_font(fopen("/system/fonts/NotoSans-Regular.ttf", "rb"));
    readable_font(fopen(host_file, "rb"));

    const char* write_modes[] = {"w", "wb", "a", "r+", "r+b"};
    for (size_t i = 0; i < sizeof(write_modes) / sizeof(write_modes[0]); ++i) {
        errno = 0;
        assert(fopen("/system/fonts/NotoSans-Regular.ttf", write_modes[i]) == NULL &&
               errno == EROFS);
    }

    errno = 0;
    assert(fopen("/system/fonts/../android-fonts.xml", "rb") == NULL && errno == ENOENT);
    errno = 0;
    assert(fopen("/system/fonts/unknown.ttf", "rb") == NULL && errno == ENOENT);
    errno = 0;
    assert(fopen("/system/fonts/NotoSans-Bold.ttf", "rb") == NULL && errno == ELOOP);
    errno = 0;
    assert(fopen("/system/fonts/NotoSansArabic-Regular.ttf", "rb") == NULL && errno == EINVAL);

    puts("MACOS_INTERPOSE_FONTS_OK");
    return 0;
}

static void check_virtual_file(const char* virtual_path, const char* expected_contents) {
    struct stat st;
    memset(&st, 0, sizeof(st));
    assert(stat(virtual_path, &st) == 0);
    assert(st.st_mtimespec.tv_sec == 1700000000);

    struct stat lst;
    memset(&lst, 0, sizeof(lst));
    assert(lstat(virtual_path, &lst) == 0);
    assert(lst.st_mtimespec.tv_sec == 1700000000);

    assert(access(virtual_path, R_OK) == 0);
    errno = 0;
    assert(access(virtual_path, W_OK) == -1 && errno == EROFS);

    int fd = open(virtual_path, O_RDONLY);
    assert(fd >= 0);
    char buf[64] = {0};
    ssize_t n = read(fd, buf, sizeof(buf) - 1);
    assert(n > 0 && strcmp(buf, expected_contents) == 0);
    assert(close(fd) == 0);

    errno = 0;
    assert(open(virtual_path, O_WRONLY) == -1 && errno == EROFS);
    errno = 0;
    assert(open(virtual_path, O_RDWR) == -1 && errno == EROFS);
    errno = 0;
    assert(open(virtual_path, O_RDONLY | O_CREAT, 0600) == -1 && errno == EROFS);
    errno = 0;
    assert(open(virtual_path, O_RDONLY | O_TRUNC) == -1 && errno == EROFS);
    errno = 0;
    assert(open(virtual_path, O_RDONLY | O_APPEND) == -1 && errno == EROFS);
}

static int run_process(const char* host_file) {
    check_virtual_file("/sys/fs/selinux/enforce", "1");
    check_virtual_file("/proc/self/attr/current", "u:r:untrusted_app:s0");

    // Unrelated host file keeps normal POSIX stat/open behavior.
    struct stat host_st;
    assert(stat(host_file, &host_st) == 0);
    int fd = open(host_file, O_RDONLY);
    assert(fd >= 0);
    char buf[8] = {0};
    assert(read(fd, buf, 4) == 4 && strcmp(buf, "HOST") == 0);
    assert(close(fd) == 0);

    int (*prop_get)(const char*, char*) = NULL;
    *(void**)(&prop_get) = dlsym(RTLD_DEFAULT, "__system_property_get");
    assert(prop_get != NULL);
    char val[92] = {0};
    assert(prop_get("ro.build.display.id", val) > 0 && strcmp(val, "shiraz-test-display") == 0);
    assert(prop_get("ro.build.version.release", val) > 0 && strcmp(val, "15") == 0);
    assert(prop_get("ro.build.version.sdk", val) == 2 && strcmp(val, "27") == 0);
    assert(prop_get("ro.product.model", val) > 0 && strcmp(val, "ShirazMac") == 0);

    void* (*b_malloc)(size_t) = NULL;
    *(void**)(&b_malloc) = dlsym(RTLD_DEFAULT, "bionic_malloc");
    void* (*b_calloc)(size_t, size_t) = NULL;
    *(void**)(&b_calloc) = dlsym(RTLD_DEFAULT, "bionic_calloc");
    void* (*b_realloc)(void*, size_t) = NULL;
    *(void**)(&b_realloc) = dlsym(RTLD_DEFAULT, "bionic_realloc");
    void (*b_free)(void*) = NULL;
    *(void**)(&b_free) = dlsym(RTLD_DEFAULT, "bionic_free");
    assert(b_malloc && b_calloc && b_realloc && b_free);

    void* p = b_malloc(32);
    assert(p != NULL);
    p = b_realloc(p, 64);
    assert(p != NULL);
    b_free(p);
    void* z = b_calloc(4, 16);
    assert(z != NULL);
    b_free(z);

    puts("MACOS_INTERPOSE_PROCESS_OK");
    return 0;
}

int main(int argc, char** argv) {
    assert(argc == 3);
    if (strcmp(argv[1], "fonts") == 0)
        return run_fonts(argv[2]);
    if (strcmp(argv[1], "process") == 0)
        return run_process(argv[2]);
    return 1;
}
