// SPDX-License-Identifier: GPL-3.0-only
// A library that ships its own allocator (Gecko's libmozglue.so) must keep it even
// though the process exports bionic_malloc/bionic_free for dlsym(RTLD_DEFAULT).
#include <stddef.h>

#ifdef ALLOCATOR_LIBRARY
static char heap[64];
static int frees;
void* malloc(size_t size) {
    return size <= sizeof(heap) ? heap : NULL;
}
void free(void* pointer) {
    frees += pointer == heap;
}
int library_round_trip(void) {
    free(malloc(8));
    return frees;
}
#else
#define _GNU_SOURCE
#include <dlfcn.h>
#include <stdio.h>
extern void* bionic_dlopen(const char*, int);
extern void* bionic_dlsym(void*, const char*);

static int host_calls;
void* bionic_malloc(size_t size) {
    static char storage[64];
    ++host_calls;
    return size <= sizeof(storage) ? storage : NULL;
}
void bionic_free(void* pointer) {
    (void)pointer;
    ++host_calls;
}

int main(int argc, char** argv) {
    void* library = argc == 2 ? bionic_dlopen(argv[1], RTLD_NOW) : NULL;
    if (!library)
        return 2;
    int (*round_trip)(void) = NULL;
    *(void**)&round_trip = bionic_dlsym(library, "library_round_trip");
    if (!round_trip || round_trip() != 1 || host_calls != 0) {
        fprintf(stderr, "library allocator was replaced: host calls=%d\n", host_calls);
        return 3;
    }
    void* (*process_malloc)(size_t) = NULL;
    *(void**)&process_malloc = bionic_dlsym(RTLD_DEFAULT, "malloc");
    if (!process_malloc || !process_malloc(8) || host_calls != 1)
        return 4;
    puts("BIONIC_LIBRARY_ALLOCATOR_OK");
    return 0;
}
#endif
