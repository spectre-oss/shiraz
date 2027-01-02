// SPDX-License-Identifier: GPL-3.0-only
// A library that ships its own allocator (Gecko's libmozglue.so), and the libraries
// that depend on it, must keep it even though the process exports bionic_malloc and
// friends for dlsym(RTLD_DEFAULT).
#include <stddef.h>

#if defined(ALLOCATOR_LIBRARY)
static char heap[64];
static int calls;
void* malloc(size_t size) {
    ++calls;
    return size <= sizeof(heap) ? heap : NULL;
}
void* calloc(size_t count, size_t size) {
    return malloc(count * size);
}
void* realloc(void* pointer, size_t size) {
    return pointer == heap ? malloc(size) : NULL;
}
void free(void* pointer) {
    calls += pointer == heap;
}
int library_calls(void) {
    return calls;
}
#elif defined(MIDDLE_LIBRARY)
extern int library_calls(void);
int middle_calls(void) {
    return library_calls();
}
#elif defined(DEPENDENT_LIBRARY)
extern void* malloc(size_t);
extern void* calloc(size_t, size_t);
extern void* realloc(void*, size_t);
extern void free(void*);
extern int middle_calls(void);
int dependent_round_trip(void) {
    free(realloc(malloc(8), 16));
    free(calloc(2, 8));
    return middle_calls();
}
#else
#define _GNU_SOURCE
#include <dlfcn.h>
#include <stdio.h>
extern void* bionic_dlopen(const char*, int);
extern void* bionic_dlsym(void*, const char*);

static int host_calls;
static void* host(void) {
    static char storage[64];
    ++host_calls;
    return storage;
}
void* bionic_malloc(size_t size) {
    (void)size;
    return host();
}
void* bionic_calloc(size_t count, size_t size) {
    (void)count;
    (void)size;
    return host();
}
void* bionic_realloc(void* pointer, size_t size) {
    (void)pointer;
    (void)size;
    return host();
}
void bionic_free(void* pointer) {
    (void)pointer;
    host();
}

int main(int argc, char** argv) {
    void* library = argc == 2 ? bionic_dlopen(argv[1], RTLD_NOW) : NULL;
    if (!library)
        return 2;
    int (*round_trip)(void) = NULL;
    *(void**)&round_trip = bionic_dlsym(library, "dependent_round_trip");
    if (!round_trip || round_trip() != 5 || host_calls != 0) {
        fprintf(stderr, "library allocator was replaced: host calls=%d\n", host_calls);
        return 3;
    }
    void* (*allocate)(size_t) = NULL;
    *(void**)&allocate = bionic_dlsym(library, "malloc");
    if (!allocate || !allocate(8) || host_calls != 0)
        return 4;
    *(void**)&allocate = bionic_dlsym(RTLD_DEFAULT, "malloc");
    if (!allocate || !allocate(8) || host_calls != 1)
        return 5;
    puts("BIONIC_LIBRARY_ALLOCATOR_OK");
    return 0;
}
#endif
