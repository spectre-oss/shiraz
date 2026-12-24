/*
 * Copyright (C) 2023 The Android Open Source Project
 *
 * Licensed under the Apache License, Version 2.0 (the "License");
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 *
 *      http://www.apache.org/licenses/LICENSE-2.0
 *
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 */

// Shiraz glibc adaptation; additional code is GPL-3.0-only.
// SPDX-License-Identifier: GPL-3.0-only AND Apache-2.0
// Experimental glibc proxy: reject unsupported ABI calls explicitly.
#include <cstdio>
#include <cstdlib>
#include <malloc.h>
#include <unistd.h>
#include <cstring>
#include "berberis/guest_os_primitives/guest_thread.h"
#include "berberis/guest_os_primitives/guest_thread_manager.h"
#include "berberis/guest_os_primitives/scoped_pending_signals.h"
#include "guest_pthread_attributes.h"
#include "guest_resolver.h"
#include "setjmp_thunks.h"
#include <string>
#include <vector>
#include "android_profile_properties.h"
#include <mutex>
#include "berberis/guest_abi/function_wrappers.h"
#include "berberis/proxy_loader/proxy_library_builder.h"
namespace berberis {
static void Unsupported(HostCode name, ThreadState*) {
    std::fprintf(stderr, "Shiraz Digitalis: unsupported libc bridge: %s\n",
                 static_cast<const char*>(name));
    std::abort();
}
// Immutable per-process properties; no Android property daemon is present.
// Preserve Bionic's short-value prop_info prefix for native callers.
struct Property {
    uint32_t serial;
    char value[92];
    char name[128];
};
static std::vector<Property> properties;
static std::once_flag properties_once;
static int PropertiesInit() {
    std::call_once(properties_once, [] {
        const char* display = std::getenv("SHIRAZ_ANDROID_DISPLAY_ID");
        const char* release = std::getenv("SHIRAZ_ANDROID_RELEASE");
        const char* names[] = {"ro.build.version.sdk",    "ro.build.version.release",
                               "ro.build.display.id",     "ro.product.cpu.abi",
                               "ro.product.cpu.abilist",  "ro.product.cpu.abilist64",
                               "ro.product.cpu.abilist32"};
        const char* values[] = {"28",
                                release ? release : "9",
                                display ? display : "Shiraz",
                                "arm64-v8a",
                                "arm64-v8a",
                                "arm64-v8a",
                                ""};
        properties.resize(7);
        for (size_t i = 0; i < properties.size(); ++i) {
            auto& p = properties[i];
            std::snprintf(p.name, sizeof(p.name), "%s", names[i]);
            std::snprintf(p.value, sizeof(p.value), "%s", values[i]);
            p.serial = static_cast<uint32_t>(std::strlen(p.value)) << 24;
        }
        for (const auto& entry : shiraz_profile_properties) {
            const char* value = std::getenv(entry.environment);
            if (!value || std::strlen(value) >= 92)
                continue;
            Property p{};
            std::snprintf(p.name, sizeof(p.name), "%s", entry.name);
            std::snprintf(p.value, sizeof(p.value), "%s", value);
            p.serial = static_cast<uint32_t>(std::strlen(p.value)) << 24;
            properties.push_back(p);
        }
    });
    return 0;
}
static const Property* PropertyFind(const char* name) {
    PropertiesInit();
    if (std::getenv("SHIRAZ_TRACE_PROPERTIES") && name)
        std::fprintf(stderr, "SHIRAZ_PROPERTY_LOOKUP %.128s\n", name);
    if (name)
        for (const auto& p : properties)
            if (std::strcmp(name, p.name) == 0)
                return &p;
    return nullptr;
}
static const Property* PropertyNth(uint32_t index) {
    PropertiesInit();
    return index < properties.size() ? &properties[index] : nullptr;
}
static int PropertyGet(const char* name, char* value) {
    const auto* p = PropertyFind(name);
    if (!value)
        return 0;
    std::strcpy(value, p ? p->value : "");
    return static_cast<int>(std::strlen(value));
}
static int PropertyRead(const Property* p, char* name, char* value) {
    if (!p)
        return 0;
    if (name)
        std::strcpy(name, p->name);
    if (value)
        std::strcpy(value, p->value);
    return static_cast<int>(std::strlen(p->value));
}
static int PropertyForeach(void (*callback)(const Property*, void*), void* cookie) {
    PropertiesInit();
    if (!callback)
        return -1;
    for (const auto& p : properties)
        callback(&p, cookie);
    return 0;
}
static void PropertyReadCallback(const Property* p,
                                 void (*callback)(void*, const char*, const char*, uint32_t),
                                 void* cookie) {
    if (p && callback)
        callback(cookie, p->name, p->value, p->serial);
}
static uint32_t PropertySerial(const Property* p) {
    return p ? p->serial : 0;
}
static uint32_t PropertyAreaSerial() {
    return 0;
}
// Follows AOSP native_bridge_support proxy/unistd_thunks.cc: retain the
// guest thread across host fork, then discard inherited thread-map entries.
void ShirazRefreshGuestThreadIdentity();
int ShirazGuestJoinThread(pthread_t, void**);
int ShirazGuestKillThread(pthread_t, int);
int ShirazGuestDetachThread(pthread_t);
int ShirazGuestSetThreadName(pthread_t, const char*);
int ShirazGuestGetThreadName(pthread_t, char*, size_t);
int ShirazGuestSetSchedParam(pthread_t, int, const int32_t*);
int ShirazGuestGetSchedParam(pthread_t, int*, int32_t*);
int ShirazGuestSetSchedPriority(pthread_t, int);
static pid_t CloneForFork() {
    GuestThread* thread = GetCurrentGuestThread();
    pid_t pid = fork();
    if (pid == 0) {
        ResetCurrentGuestThreadAfterFork(thread);
        ShirazRefreshGuestThreadIdentity();
    }
    return pid;
}
static void ShirazLongJump(void* buffer, int value) {
    DoThunk_siglongjmp(buffer, value ? value : 1);
}
void* ShirazGuestPthread();
// Guest pthread_t and pthread_attr_t are Bionic records, not glibc objects.
// Current-thread queries describe the translated stack, never the host stack.
static int CurrentThreadAttributes(pthread_t handle, ShirazGuestPthreadAttributes* output) {
    if (!output)
        return EINVAL;
    if (handle != reinterpret_cast<pthread_t>(ShirazGuestPthread()) && handle != pthread_self())
        return ENOTSUP;
    auto* thread = GetCurrentGuestThread();
    if (!thread)
        return ESRCH;
    pthread_attr_t host;
    int result = pthread_getattr_np(pthread_self(), &host);
    if (result)
        return result;
    ShirazGuestPthreadAttributes guest{};
    int detached = 0;
    result = pthread_attr_getdetachstate(&host, &detached);
    if (!result)
        result = pthread_attr_getschedpolicy(&host, &guest.sched_policy);
    sched_param parameter{};
    if (!result)
        result = pthread_attr_getschedparam(&host, &parameter);
    pthread_attr_destroy(&host);
    if (result)
        return result;
    guest.flags = detached == PTHREAD_CREATE_DETACHED ? 1u : 0u;
    guest.sched_priority = parameter.sched_priority;
    guest.stack_size = thread->GetStackSize();
    guest.stack_base = reinterpret_cast<void*>(thread->GetStackTop() - guest.stack_size);
    guest.guard_size = thread->GetGuardSize();
    *output = guest;
    return 0;
}
static uintptr_t StackTop() {
    return GetCurrentGuestThread()->GetStackTop();
}
static void ThreadCreate(HostCode, ThreadState* state) {
    using Signature = int(pthread_t*, const ShirazGuestPthreadAttributes*, void* (*)(void*), void*);
    auto [thread, attributes, function, argument] = GuestParamsValues<Signature>(state);
    auto&& [result] = GuestReturnReference<Signature>(state);
    if (!thread || !ToGuestAddr(function)) {
        result = EINVAL;
        return;
    }
    ShirazHostPthreadAttributes translated(attributes);
    if (translated.error) {
        result = translated.error;
        return;
    }
    result =
        CreateNewGuestThread(thread, &translated.host, translated.stack, translated.stack_size,
                             translated.guard_size, ToGuestAddr(function), ToGuestAddr(argument));
}
static void ThreadJoin(HostCode, ThreadState* state) {
    auto [thread, value] = GuestParamsValues<decltype(pthread_join)>(state);
    auto&& [result] = GuestReturnReference<decltype(pthread_join)>(state);
    ScopedPendingSignalsDisabler pending(state->thread);
    result = ShirazGuestJoinThread(thread, value);
}
static void KeyCreate(HostCode, ThreadState* state) {
    auto [key, destructor] = GuestParamsValues<int(pthread_key_t*, void (*)(void*))>(state);
    auto&& [result] = GuestReturnReference<int(pthread_key_t*, void (*)(void*))>(state);
    using Dtor = void (*)(void*);
    Dtor wrapped = ToGuestAddr(destructor)
                       ? AsFuncPtr<Dtor>(WrapGuestFunctionImpl(
                             ToGuestAddr(destructor), kGuestFunctionWrapperSignature<Dtor>,
                             RunGuestPthreadKeyDtor, "shiraz-pthread-destructor"))
                       : nullptr;
    result = pthread_key_create(key, wrapped);
}
static const KnownTrampoline functions[] = {
    {"__clone_for_fork", GetTrampolineFunc<int32_t()>(), reinterpret_cast<void*>(CloneForFork)},
    {"__get_thread_stack_top", GetTrampolineFunc<uintptr_t()>(), reinterpret_cast<void*>(StackTop)},
    {"__pthread_cleanup_pop", Unsupported, const_cast<char*>("__pthread_cleanup_pop")},
    {"__pthread_cleanup_push", Unsupported, const_cast<char*>("__pthread_cleanup_push")},
    {"__system_properties_init", GetTrampolineFunc<int()>(),
     reinterpret_cast<void*>(PropertiesInit)},
    {"__system_property_add", Unsupported, const_cast<char*>("__system_property_add")},
    {"__system_property_area_init", Unsupported, const_cast<char*>("__system_property_area_init")},
    {"__system_property_area_serial", GetTrampolineFunc<uint32_t()>(),
     reinterpret_cast<void*>(PropertyAreaSerial)},
    {"__system_property_find", GetTrampolineFunc<const Property*(const char*)>(),
     reinterpret_cast<void*>(PropertyFind)},
    {"__system_property_find_nth", GetTrampolineFunc<const Property*(uint32_t)>(),
     reinterpret_cast<void*>(PropertyNth)},
    {"__system_property_foreach", GetTrampolineFunc<int(void (*)(const Property*, void*), void*)>(),
     reinterpret_cast<void*>(PropertyForeach)},
    {"__system_property_get", GetTrampolineFunc<int(const char*, char*)>(),
     reinterpret_cast<void*>(PropertyGet)},
    {"__system_property_read", GetTrampolineFunc<int(const Property*, char*, char*)>(),
     reinterpret_cast<void*>(PropertyRead)},
    {"__system_property_read_callback",
     GetTrampolineFunc<void(const Property*, void (*)(void*, const char*, const char*, uint32_t),
                            void*)>(),
     reinterpret_cast<void*>(PropertyReadCallback)},
    {"__system_property_serial", GetTrampolineFunc<uint32_t(const Property*)>(),
     reinterpret_cast<void*>(PropertySerial)},
    {"__system_property_set", Unsupported, const_cast<char*>("__system_property_set")},
    {"__system_property_set_filename", Unsupported,
     const_cast<char*>("__system_property_set_filename")},
    {"__system_property_update", Unsupported, const_cast<char*>("__system_property_update")},
    {"__system_property_wait", Unsupported, const_cast<char*>("__system_property_wait")},
    {"__system_property_wait_any", Unsupported, const_cast<char*>("__system_property_wait_any")},
    {"_longjmp", GetTrampolineFunc<decltype(ShirazLongJump)>(),
     reinterpret_cast<void*>(ShirazLongJump)},
    {"_setjmp", GetTrampolineFunc<decltype(DoThunk__setjmp)>(),
     reinterpret_cast<void*>(DoThunk__setjmp)},
    {"android_crash_detail_register", Unsupported,
     const_cast<char*>("android_crash_detail_register")},
    {"android_crash_detail_replace_data", Unsupported,
     const_cast<char*>("android_crash_detail_replace_data")},
    {"android_crash_detail_replace_name", Unsupported,
     const_cast<char*>("android_crash_detail_replace_name")},
    {"android_crash_detail_unregister", Unsupported,
     const_cast<char*>("android_crash_detail_unregister")},
    {"android_getaddrinfofornet", Unsupported, const_cast<char*>("android_getaddrinfofornet")},
    {"android_getaddrinfofornetcontext", Unsupported,
     const_cast<char*>("android_getaddrinfofornetcontext")},
    {"android_mallopt", Unsupported, const_cast<char*>("android_mallopt")},
    {"android_set_abort_message", Unsupported, const_cast<char*>("android_set_abort_message")},
    {"clock_getres", GetTrampolineFunc<auto(int32_t, void*)->int32_t>(),
     reinterpret_cast<void*>(NULL)},
    {"clock_gettime", GetTrampolineFunc<auto(int32_t, void*)->int32_t>(),
     reinterpret_cast<void*>(NULL)},
    {"freeaddrinfo", GetTrampolineFunc<decltype(ShirazGuestFreeAddrInfo)>(),
     reinterpret_cast<void*>(ShirazGuestFreeAddrInfo)},
    {"gai_strerror", GetTrampolineFunc<decltype(ShirazGuestGaiStrerror)>(),
     reinterpret_cast<void*>(ShirazGuestGaiStrerror)},
    {"getaddrinfo", GetTrampolineFunc<decltype(ShirazGuestGetAddrInfo)>(),
     reinterpret_cast<void*>(ShirazGuestGetAddrInfo)},
    {"gethostbyaddr", Unsupported, const_cast<char*>("gethostbyaddr")},
    {"gethostbyname", Unsupported, const_cast<char*>("gethostbyname")},
    {"getnameinfo", Unsupported, const_cast<char*>("getnameinfo")},
    {"gettimeofday", GetTrampolineFunc<auto(void*, void*)->int32_t>(),
     reinterpret_cast<void*>(NULL)},
    {"longjmp", GetTrampolineFunc<decltype(ShirazLongJump)>(),
     reinterpret_cast<void*>(ShirazLongJump)},
    {"memchr", GetTrampolineFunc<auto(const void*, int, size_t)->void*>(), nullptr},
    {"memcmp", GetTrampolineFunc<auto(const void*, const void*, size_t)->int>(), nullptr},
    {"memcpy", GetTrampolineFunc<auto(void*, const void*, size_t)->void*>(), nullptr},
    {"memset", GetTrampolineFunc<auto(void*, int, size_t)->void*>(), nullptr},
    {"strlen", GetTrampolineFunc<auto(const char*)->size_t>(), nullptr},
    {"native_bridge___cxa_thread_atexit_impl", Unsupported,
     const_cast<char*>("native_bridge___cxa_thread_atexit_impl")},
    {"native_bridge_aligned_alloc", GetTrampolineFunc<auto(size_t, size_t)->void*>(),
     reinterpret_cast<void*>(aligned_alloc)},
    {"native_bridge_calloc", GetTrampolineFunc<auto(size_t, size_t)->void*>(),
     reinterpret_cast<void*>(calloc)},
    {"native_bridge_exit", GetTrampolineFunc<auto(int32_t)->void>(), reinterpret_cast<void*>(exit)},
    {"native_bridge_free", GetTrampolineFunc<auto(void*)->void>(), reinterpret_cast<void*>(free)},
    {"native_bridge_mallinfo", Unsupported, const_cast<char*>("native_bridge_mallinfo")},
    {"native_bridge_malloc", GetTrampolineFunc<auto(size_t)->void*>(),
     reinterpret_cast<void*>(malloc)},
    {"native_bridge_malloc_disable", Unsupported,
     const_cast<char*>("native_bridge_malloc_disable")},
    {"native_bridge_malloc_enable", Unsupported, const_cast<char*>("native_bridge_malloc_enable")},
    {"native_bridge_malloc_info_helper", Unsupported,
     const_cast<char*>("native_bridge_malloc_info_helper")},
    {"native_bridge_malloc_iterate", Unsupported,
     const_cast<char*>("native_bridge_malloc_iterate")},
    {"native_bridge_malloc_usable_size", GetTrampolineFunc<auto(void*)->size_t>(),
     reinterpret_cast<void*>(malloc_usable_size)},
    {"native_bridge_mallopt", GetTrampolineFunc<auto(int32_t, int32_t)->int32_t>(),
     reinterpret_cast<void*>(mallopt)},
    {"native_bridge_memalign", GetTrampolineFunc<auto(size_t, size_t)->void*>(),
     reinterpret_cast<void*>(memalign)},
    {"native_bridge_posix_memalign", GetTrampolineFunc<auto(void*, size_t, size_t)->int32_t>(),
     reinterpret_cast<void*>(posix_memalign)},
    {"native_bridge_realloc", GetTrampolineFunc<auto(void*, size_t)->void*>(),
     reinterpret_cast<void*>(realloc)},
    {"pthread_attr_destroy", GetTrampolineFunc<decltype(shiraz_guest_attr::destroy)>(),
     reinterpret_cast<void*>(shiraz_guest_attr::destroy)},
    {"pthread_attr_getdetachstate",
     GetTrampolineFunc<decltype(shiraz_guest_attr::getdetachstate)>(),
     reinterpret_cast<void*>(shiraz_guest_attr::getdetachstate)},
    {"pthread_attr_getguardsize", GetTrampolineFunc<decltype(shiraz_guest_attr::getguardsize)>(),
     reinterpret_cast<void*>(shiraz_guest_attr::getguardsize)},
    {"pthread_attr_getinheritsched",
     GetTrampolineFunc<decltype(shiraz_guest_attr::getinheritsched)>(),
     reinterpret_cast<void*>(shiraz_guest_attr::getinheritsched)},
    {"pthread_attr_getschedparam", GetTrampolineFunc<decltype(shiraz_guest_attr::getschedparam)>(),
     reinterpret_cast<void*>(shiraz_guest_attr::getschedparam)},
    {"pthread_attr_getschedpolicy",
     GetTrampolineFunc<decltype(shiraz_guest_attr::getschedpolicy)>(),
     reinterpret_cast<void*>(shiraz_guest_attr::getschedpolicy)},
    {"pthread_attr_getscope", GetTrampolineFunc<decltype(shiraz_guest_attr::getscope)>(),
     reinterpret_cast<void*>(shiraz_guest_attr::getscope)},
    {"pthread_attr_getstack", GetTrampolineFunc<decltype(shiraz_guest_attr::getstack)>(),
     reinterpret_cast<void*>(shiraz_guest_attr::getstack)},
    {"pthread_attr_getstacksize", GetTrampolineFunc<decltype(shiraz_guest_attr::getstacksize)>(),
     reinterpret_cast<void*>(shiraz_guest_attr::getstacksize)},
    {"pthread_attr_init", GetTrampolineFunc<decltype(shiraz_guest_attr::init)>(),
     reinterpret_cast<void*>(shiraz_guest_attr::init)},
    {"pthread_attr_setdetachstate",
     GetTrampolineFunc<decltype(shiraz_guest_attr::setdetachstate)>(),
     reinterpret_cast<void*>(shiraz_guest_attr::setdetachstate)},
    {"pthread_attr_setguardsize", GetTrampolineFunc<decltype(shiraz_guest_attr::setguardsize)>(),
     reinterpret_cast<void*>(shiraz_guest_attr::setguardsize)},
    {"pthread_attr_setinheritsched",
     GetTrampolineFunc<decltype(shiraz_guest_attr::setinheritsched)>(),
     reinterpret_cast<void*>(shiraz_guest_attr::setinheritsched)},
    {"pthread_attr_setschedparam", GetTrampolineFunc<decltype(shiraz_guest_attr::setschedparam)>(),
     reinterpret_cast<void*>(shiraz_guest_attr::setschedparam)},
    {"pthread_attr_setschedpolicy",
     GetTrampolineFunc<decltype(shiraz_guest_attr::setschedpolicy)>(),
     reinterpret_cast<void*>(shiraz_guest_attr::setschedpolicy)},
    {"pthread_attr_setscope", GetTrampolineFunc<decltype(shiraz_guest_attr::setscope)>(),
     reinterpret_cast<void*>(shiraz_guest_attr::setscope)},
    {"pthread_attr_setstack", GetTrampolineFunc<decltype(shiraz_guest_attr::setstack)>(),
     reinterpret_cast<void*>(shiraz_guest_attr::setstack)},
    {"pthread_attr_setstacksize", GetTrampolineFunc<decltype(shiraz_guest_attr::setstacksize)>(),
     reinterpret_cast<void*>(shiraz_guest_attr::setstacksize)},
    {"pthread_create", ThreadCreate, nullptr},
    {"pthread_detach", GetTrampolineFunc<int(pthread_t)>(),
     reinterpret_cast<void*>(ShirazGuestDetachThread)},
    {"pthread_exit", GetTrampolineFunc<auto(void*)->void>(), nullptr},
    {"pthread_getattr_np", GetTrampolineFunc<decltype(CurrentThreadAttributes)>(),
     reinterpret_cast<void*>(CurrentThreadAttributes)},
    {"pthread_getcpuclockid", Unsupported, const_cast<char*>("pthread_getcpuclockid")},
    {"pthread_getname_np", GetTrampolineFunc<decltype(ShirazGuestGetThreadName)>(),
     reinterpret_cast<void*>(ShirazGuestGetThreadName)},
    {"pthread_getschedparam", GetTrampolineFunc<decltype(ShirazGuestGetSchedParam)>(),
     reinterpret_cast<void*>(ShirazGuestGetSchedParam)},
    {"pthread_getspecific", GetTrampolineFunc<auto(int32_t)->void*>(),
     reinterpret_cast<void*>(NULL)},
    {"pthread_gettid_np", Unsupported, const_cast<char*>("pthread_gettid_np")},
    {"pthread_join", ThreadJoin, nullptr},
    {"pthread_key_create", KeyCreate, nullptr},
    {"pthread_key_delete", GetTrampolineFunc<auto(int32_t)->int32_t>(),
     reinterpret_cast<void*>(NULL)},
    {"pthread_kill", GetTrampolineFunc<decltype(ShirazGuestKillThread)>(),
     reinterpret_cast<void*>(ShirazGuestKillThread)},
    {"pthread_setname_np", GetTrampolineFunc<decltype(ShirazGuestSetThreadName)>(),
     reinterpret_cast<void*>(ShirazGuestSetThreadName)},
    {"pthread_setschedparam", GetTrampolineFunc<decltype(ShirazGuestSetSchedParam)>(),
     reinterpret_cast<void*>(ShirazGuestSetSchedParam)},
    {"pthread_setschedprio", GetTrampolineFunc<decltype(ShirazGuestSetSchedPriority)>(),
     reinterpret_cast<void*>(ShirazGuestSetSchedPriority)},
    {"pthread_setspecific", GetTrampolineFunc<auto(int32_t, void*)->int32_t>(),
     reinterpret_cast<void*>(NULL)},
    {"pthread_sigqueue", Unsupported, const_cast<char*>("pthread_sigqueue")},
    {"setjmp", GetTrampolineFunc<decltype(DoThunk_setjmp)>(),
     reinterpret_cast<void*>(DoThunk_setjmp)},
    {"siglongjmp", GetTrampolineFunc<decltype(ShirazLongJump)>(),
     reinterpret_cast<void*>(ShirazLongJump)},
    {"sigsetjmp", GetTrampolineFunc<decltype(DoThunk_sigsetjmp)>(),
     reinterpret_cast<void*>(DoThunk_sigsetjmp)},
    {"time", GetTrampolineFunc<auto(void*)->long>(), reinterpret_cast<void*>(NULL)},
};
static const KnownVariable variables[] = {{"environ", sizeof(void*)}};
extern "C" void InitProxyLibrary(ProxyLibraryBuilder* b) {
    b->Build("libc.so.6", sizeof(functions) / sizeof(functions[0]), functions, 1, variables);
}
} // namespace berberis
