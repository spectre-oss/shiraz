// SPDX-License-Identifier: GPL-3.0-only
#include "shiraz/darwin/guest/memory.hpp"
#include "shiraz/darwin/guest/proc_maps_provider.hpp"
#include "shiraz/darwin/guest/dynamic.hpp"
#include "shiraz/darwin/guest/bitmap.hpp"
#include "shiraz/darwin/guest/lifecycle.hpp"
#include "shiraz/darwin/guest/signals.hpp"
#include "shiraz/darwin/guest/cleanup.hpp"
#include "shiraz/darwin/guest/guestegl.hpp"
#include "shiraz/darwin/guest/vulkan.hpp"
#include "shiraz/darwin/guest/jni.hpp"
#include "shiraz/darwin/guest/path.hpp"
#include "shiraz/darwin/guest/opensles.hpp"
#if defined(__APPLE__)
#include "shiraz/darwin/guest/aaudio.hpp"
#include "shiraz/darwin/guest/mediandk.hpp"
#endif
#include "shiraz/darwin/guest/admission_domain.hpp"
#include "shiraz/darwin/guest/closure.hpp"
#include "shiraz/darwin/guest/loader.hpp"
#include "shiraz/darwin/guest/binding_evidence.hpp"
#include <cstdio>
#include <climits>
#include <atomic>
#include <cstdlib>
#include <cstring>
#include <dlfcn.h>
#include <filesystem>
#include <fstream>
#include <map>
#include <memory>
#include <mutex>
#include <signal.h>
#ifdef SHIRAZ_ISOLATED_ADMISSION_PROBE
#include <fcntl.h>
#include <netinet/in.h>
#include <sys/socket.h>
#include <unistd.h>
#endif

namespace {
uintptr_t guest_admission_transfer(uintptr_t target, uintptr_t site, uintptr_t stack) noexcept {
    try {
        auto domain = shiraz::guest::AdmissionDomain::current_invocation();
        if (!domain)
            throw shiraz::guest::ElfError("missing admission invocation");
        return domain->route(site, target, stack).target;
    } catch (const std::exception& error) {
        Dl_info image{};
        bool named = ::dladdr(reinterpret_cast<void*>(target), &image) != 0;
        const char* image_name = named && image.dli_fname ? image.dli_fname : "none";
        if (const char* slash = std::strrchr(image_name, '/'))
            image_name = slash + 1;
#ifdef SHIRAZ_ISOLATED_ADMISSION_PROBE
        const char* tag = "SHIRAZ_ISOLATED_ADMISSION_REJECTED";
#else
        const char* tag = "SHIRAZ_GUEST_ADMISSION_REJECTED";
#endif
        std::fprintf(stderr,
                     "%s reason=%s site=0x%llx target=0x%llx "
                     "known_closure=%d image=%s symbol=%s\n",
                     tag, error.what(), static_cast<unsigned long long>(site),
                     static_cast<unsigned long long>(target),
                     shiraz::guest::known_guest_closure(reinterpret_cast<void*>(target)) ? 1 : 0,
                     image_name, named && image.dli_sname ? image.dli_sname : "none");
        std::abort();
    }
}
#ifdef SHIRAZ_ISOLATED_ADMISSION_PROBE
void restrict_probe_process() {
#ifndef SHIRAZ_OUTER_SANDBOX_PROBE
    void* library = ::dlopen("/usr/lib/system/libsystem_sandbox.dylib", RTLD_NOW | RTLD_LOCAL);
    if (!library)
        throw shiraz::guest::ElfError("sandbox library unavailable");
    using Init = int (*)(const char*, uint64_t, char**);
    auto init = reinterpret_cast<Init>(::dlsym(library, "sandbox_init"));
    if (!init)
        throw shiraz::guest::ElfError("sandbox initialization unavailable");
    const char* profile = "(version 1) (allow default) (deny network*) (deny file-write*) "
                          "(deny file-read-data) (deny process-fork) (deny process-exec*) "
                          "(deny signal (target others)) (deny mach-lookup) (deny iokit-open)";
    char* error = nullptr;
    if (init(profile, 0, &error))
        throw shiraz::guest::ElfError("sandbox initialization failed");
    int file = ::open("/etc/hosts", O_RDONLY);
#else
    const char* sentinel = std::getenv("SHIRAZ_SANDBOX_SENTINEL");
    if (!sentinel || !*sentinel)
        throw shiraz::guest::ElfError("sandbox sentinel is missing");
    int file = ::open(sentinel, O_RDONLY);
#endif
    if (file >= 0) {
        ::close(file);
        throw shiraz::guest::ElfError("sandbox file-read check failed");
    }
    if (errno != EPERM && errno != EACCES)
        throw shiraz::guest::ElfError("sandbox file-read check inconclusive");
    file = ::open("/dev/null", O_WRONLY);
    if (file >= 0) {
        ::close(file);
        throw shiraz::guest::ElfError("sandbox file-write check failed");
    }
    int socket = ::socket(AF_INET, SOCK_STREAM, 0);
    if (socket >= 0) {
        sockaddr_in addr{};
        addr.sin_family = AF_INET;
        addr.sin_port = htons(9);
        addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
        int connected = ::connect(socket, reinterpret_cast<sockaddr*>(&addr), sizeof(addr));
        int failure = errno;
        ::close(socket);
        if (!connected || (failure != EPERM && failure != EACCES))
            throw shiraz::guest::ElfError("sandbox network check failed");
    } else if (errno != EPERM && errno != EACCES)
        throw shiraz::guest::ElfError("sandbox network check inconclusive");
    std::fprintf(
        stderr,
        "SHIRAZ_ISOLATED_SANDBOX_ACTIVE protected_read=denied file_write=denied network=denied\n");
}
#endif
thread_local std::string last_error;
// ART can release its dlopen reference before pthread TLS cleanup has run.
// NativeBridge has no namespace-quiescence protocol: registered JNI entries,
// provider closures and thread callbacks therefore have process lifetime.
// Keep their complete owner graph and this DSO resident until OS reclamation.
// Scoped Loader users still finalize/unmap, refusing outstanding callbacks.
struct ProcessNamespace {
    std::shared_ptr<std::recursive_mutex> mutex = std::make_shared<std::recursive_mutex>();
    std::shared_ptr<const shiraz::guest::CodeValidator> code_validation;
    std::shared_ptr<shiraz::guest::Lifecycle> lifecycle;
    std::shared_ptr<shiraz::guest::SignalRuntime> signals;
    std::shared_ptr<shiraz::guest::CleanupRuntime> cleanup;
    std::unique_ptr<shiraz::guest::Loader> loader;
    std::vector<std::string> binding_load_order;
    std::vector<int> binding_load_flags;
    void* bridge_reference = nullptr;
};
auto& process_namespace = *new ProcessNamespace;
auto& mutex = process_namespace.mutex;
auto& code_validation = process_namespace.code_validation;
auto& lifecycle = process_namespace.lifecycle;
auto& signals = process_namespace.signals;
auto& cleanup = process_namespace.cleanup;
auto& loader = process_namespace.loader;
auto& binding_load_order = process_namespace.binding_load_order;
auto& binding_load_flags = process_namespace.binding_load_flags;
bool initialize(const android::NativeBridgeRuntimeCallbacks* callbacks, const char*, const char*) {
    try {
        shiraz::guest::initialize_jni(callbacks);
        return true;
    } catch (const std::exception& error) {
        last_error = error.what();
        return false;
    }
}
bool supported(const char* path) {
    if (!path)
        return false;
    uint8_t header[64];
    FILE* file = std::fopen(path, "rb");
    if (!file)
        return false;
    bool read = std::fread(header, 1, sizeof(header), file) == sizeof(header);
    std::fclose(file);
    return read && std::memcmp(header, "\177ELF\2\1\1", 7) == 0 && header[16] == 3 &&
           header[17] == 0 && header[18] == 183 && header[19] == 0;
}
void* load(const char* path, int flags) {
    try {
        if (!supported(path))
            throw shiraz::guest::ElfError("requires AArch64 guest ELF path");
        int mode = flags & (RTLD_LAZY | RTLD_NOW);
        if ((mode != RTLD_LAZY && mode != RTLD_NOW) ||
            (flags & ~(RTLD_LAZY | RTLD_NOW | RTLD_GLOBAL | RTLD_LOCAL)))
            throw shiraz::guest::ElfError("unsupported Darwin NativeBridge load flags");
        std::lock_guard<std::recursive_mutex> lock(*mutex);
        auto canonical = std::filesystem::canonical(path);
        auto init_loader = [&](bool use_admission) {
            std::function<void()> close_audio, close_looper;
#if defined(__APPLE__)
            std::function<void()> close_aaudio;
#endif
            lifecycle = std::make_shared<shiraz::guest::Lifecycle>(shiraz::guest::is_guest_code);
            if (use_admission) {
                // Signal delivery can enter guest code without an AdmissionDomain
                // invocation. Refuse callback installation for this entire runtime,
                // including registrations from threads outside an active invocation.
                signals = std::make_shared<shiraz::guest::SignalRuntime>(
                    shiraz::guest::is_guest_code,
                    shiraz::guest::SignalRuntime::CallbackPolicy::RejectCallbacks);
            } else {
                signals =
                    std::make_shared<shiraz::guest::SignalRuntime>(shiraz::guest::is_guest_code);
            }
            cleanup = std::make_shared<shiraz::guest::CleanupRuntime>(shiraz::guest::is_guest_code);
            auto providers = shiraz::guest::dynamic_personality(
                [&] {
                    auto memory_snapshot = std::make_shared<shiraz::guest::MemorySnapshot>();
                    shiraz::guest::MapsStream::Factory maps;
                    if (const char* catalog = std::getenv("SHIRAZ_GUEST_CACHE_CATALOG_FD")) {
                        char* end = nullptr;
                        errno = 0;
                        long descriptor = std::strtol(catalog, &end, 10);
                        std::vector<uint8_t> bytes;
                        if (errno || !end || *end || end == catalog || descriptor < 3 ||
                            descriptor > INT_MAX ||
                            !shiraz::guest::read_proc_maps_catalog(int(descriptor), bytes))
                            throw shiraz::guest::ElfError("invalid guest maps cache capability");
                        int fd_flags = ::fcntl(int(descriptor), F_GETFD);
                        if (fd_flags < 0 ||
                            ::fcntl(int(descriptor), F_SETFD, fd_flags | FD_CLOEXEC))
                            throw shiraz::guest::ElfError(
                                "cannot scope guest maps cache capability");
                        maps = shiraz::guest::proc_maps_factory(bytes, [memory_snapshot] {
                            if (!*memory_snapshot)
                                throw shiraz::guest::ElfError("guest memory snapshot unavailable");
                            return (*memory_snapshot)();
                        });
                        if (!maps)
                            throw shiraz::guest::ElfError("guest maps cache metadata mismatch");
                    }
                    const bool maps_configured = bool(maps);
                    auto providers = shiraz::guest::native_personality(
                        shiraz::guest::is_guest_code, lifecycle, signals, cleanup,
                        memory_snapshot.get(), std::move(maps));
                    if (maps_configured)
                        std::fprintf(stderr, "SHIRAZ_PROC_MAPS configured=1 snapshot=per-open\n");
                    const char* shim = std::getenv("SHIRAZ_GUEST_EGL_SHIM");
                    if (shim) {
                        for (auto& provider : shiraz::guest::guest_graphics_providers(shim))
                            providers.add(std::move(provider));
                    }
                    const char* android_directory = std::getenv("SHIRAZ_GUEST_ANDROID_LIB_DIR");
                    if (android_directory || shim) {
                        auto directory = android_directory
                                             ? std::filesystem::path(android_directory)
                                             : std::filesystem::path(shim).parent_path();
                        providers.add(shiraz::guest::android_provider(
                            directory,
                            [](void* env) -> void* {
                                return shiraz::guest::host_env(static_cast<JNIEnv*>(env));
                            },
                            shiraz::guest::is_guest_code, lifecycle, &close_looper));
                        const char* vulkan_env = std::getenv("SHIRAZ_GUEST_VULKAN_LIB");
                        std::filesystem::path vulkan_path = vulkan_env && *vulkan_env
                                                                ? std::filesystem::path(vulkan_env)
                                                                : (directory / "libvulkan.so");
                        std::error_code vk_ec;
                        if (std::filesystem::is_regular_file(vulkan_path, vk_ec))
                            providers.add(shiraz::guest::guest_vulkan_provider(vulkan_path));
                    } else if (const char* vulkan_env = std::getenv("SHIRAZ_GUEST_VULKAN_LIB");
                               vulkan_env && *vulkan_env) {
                        providers.add(shiraz::guest::guest_vulkan_provider(vulkan_env));
                    }
                    providers.add(shiraz::guest::bitmap_provider([](void* env) -> void* {
                        return shiraz::guest::host_env(static_cast<JNIEnv*>(env));
                    }));
                    providers.add(shiraz::guest::opensles_provider(shiraz::guest::is_guest_code,
                                                                   close_audio, lifecycle));
#if defined(__APPLE__)
                    auto resolve_lib = [&](const char* env_name,
                                           const char* leaf) -> std::filesystem::path {
                        if (const char* env = std::getenv(env_name); env && *env)
                            return std::filesystem::path(env);
                        if (android_directory || shim) {
                            auto dir = android_directory
                                           ? std::filesystem::path(android_directory)
                                           : std::filesystem::path(shim).parent_path();
                            return dir / leaf;
                        }
                        return {};
                    };
                    if (auto aa = resolve_lib("SHIRAZ_GUEST_AAUDIO_LIB", "libaaudio.so");
                        !aa.empty()) {
                        std::error_code ec;
                        if (std::filesystem::is_regular_file(aa, ec))
                            providers.add(shiraz::guest::guest_aaudio_provider(
                                aa, shiraz::guest::is_guest_code, close_aaudio, lifecycle));
                    }
                    if (auto md = resolve_lib("SHIRAZ_GUEST_MEDIANDK_LIB", "libmediandk.so");
                        !md.empty()) {
                        std::error_code ec;
                        if (std::filesystem::is_regular_file(md, ec))
                            providers.add(shiraz::guest::guest_mediandk_provider(md));
                    }
#endif
                    return providers;
                }(),
                {[] { return loader.get(); }, mutex,
                 [] {
                     std::atomic_store(&code_validation,
                                       std::make_shared<const shiraz::guest::CodeValidator>(
                                           loader->code_validator()));
                     shiraz::guest::set_path_reader_validator(
                         loader->code_validator("libandroidx.graphics.path.so"));
                 }});
            if (use_admission) {
                loader = std::make_unique<shiraz::guest::Loader>(
                    std::vector<std::filesystem::path>{canonical.parent_path()},
                    std::move(providers), shiraz::guest::Loader::Mode::AdmissionFixture,
                    uintptr_t(&guest_admission_transfer));
            } else {
                loader = std::make_unique<shiraz::guest::Loader>(
                    std::vector<std::filesystem::path>{canonical.parent_path()},
                    std::move(providers));
            }
            loader->add_preunmap_hook(std::move(close_audio));
            if (close_looper)
                loader->add_preunmap_hook(std::move(close_looper));
#if defined(__APPLE__)
            if (close_aaudio)
                loader->add_preunmap_hook(std::move(close_aaudio));
#endif
            lifecycle->attach(*loader);
            signals->attach(*loader);
            cleanup->attach(*loader);
        };
        const char* admission_env = std::getenv("SHIRAZ_GUEST_ADMISSION");
#ifdef SHIRAZ_ISOLATED_ADMISSION_PROBE
        const bool initial_admission = true;
#else
        const bool initial_admission = admission_env && !std::strcmp(admission_env, "1");
#endif
        if (!loader) {
            if (!process_namespace.bridge_reference) {
                Dl_info image{};
                if (!::dladdr(reinterpret_cast<void*>(&supported), &image) || !image.dli_fname)
                    throw shiraz::guest::ElfError("cannot identify resident NativeBridge image");
                process_namespace.bridge_reference =
                    ::dlopen(image.dli_fname, RTLD_NOW | RTLD_LOCAL);
                if (!process_namespace.bridge_reference)
                    throw shiraz::guest::ElfError(
                        "cannot retain process-lifetime NativeBridge image");
                std::fprintf(stderr, "SHIRAZ_GUEST_NAMESPACE_LIFETIME process=1 explicit_unmap=0 "
                                     "bridge_reference=1\n");
            }
            init_loader(initial_admission);
        }
        size_t before = loader->constructor_count(), records = loader->bindings().size();
        try {
            loader->link(canonical, flags & RTLD_GLOBAL);
        } catch (const shiraz::guest::ElfError& err) {
            const bool allow_auto = !admission_env || std::strcmp(admission_env, "0") != 0;
            if (!loader->uses_admission() && loader->image_count() == 0 && allow_auto &&
                std::strstr(err.what(), "ambiguous unreachable TPIDR/SVC/system-control word")) {
                std::fprintf(stderr,
                             "SHIRAZ_GUEST_ADMISSION auto-enabled reason=indirect-cfg module=%s\n",
                             canonical.filename().c_str());
                init_loader(true);
                before = loader->constructor_count();
                records = loader->bindings().size();
                loader->link(canonical, flags & RTLD_GLOBAL);
            } else {
                throw;
            }
        }
        std::atomic_store(&code_validation, std::make_shared<const shiraz::guest::CodeValidator>(
                                                loader->code_validator()));
        shiraz::guest::set_path_reader_validator(
            loader->code_validator("libandroidx.graphics.path.so"));
#ifdef SHIRAZ_ISOLATED_ADMISSION_PROBE
        // This DSO is test-only. Never enter any target code if the process could
        // not be irreversibly confined; run it only in a disposable ART process.
        restrict_probe_process();
#endif
        if (const char* trace = std::getenv("SHIRAZ_GUEST_TRACE_IMAGES");
            trace && std::strcmp(trace, "0")) {
            for (const auto& image : loader->module_info())
                std::fprintf(stderr, "SHIRAZ_GUEST_IMAGE name=%s bias=0x%llx\n", image.name.c_str(),
                             static_cast<unsigned long long>(image.load_bias));
        }
        if (const char* report = std::getenv("SHIRAZ_GUEST_BINDING_REPORT"); report && *report) {
            if (binding_load_order.size() >= 1024)
                throw shiraz::guest::ElfError("binding report load-order limit");
            binding_load_order.push_back(canonical.filename().string());
            binding_load_flags.push_back(flags);
            shiraz::guest::write_binding_evidence(*loader, report, "nativebridge",
                                                  binding_load_order, binding_load_flags);
        }
        auto* handle = loader->open(canonical, flags & RTLD_GLOBAL);
        for (const auto& image : loader->module_info()) {
            const auto& m = image.metrics;
            std::fprintf(stderr,
                         "SHIRAZ_GUEST_PHASE module=%s parse_ns=%llu map_ns=%llu rewrite_ns=%llu "
                         "bind_ns=%llu init_ns=%llu expected_constructors=%zu "
                         "executed_constructors=%zu initialized=%d\n",
                         std::filesystem::path(image.name).filename().c_str(),
                         static_cast<unsigned long long>(m.parse_ns),
                         static_cast<unsigned long long>(m.map_ns),
                         static_cast<unsigned long long>(m.rewrite_ns),
                         static_cast<unsigned long long>(m.bind_ns),
                         static_cast<unsigned long long>(m.init_ns), m.expected_constructors,
                         m.executed_constructors, m.initialized ? 1 : 0);
        }
        if (const char* trace = std::getenv("SHIRAZ_GUEST_TRACE_BINDINGS");
            trace && std::strcmp(trace, "0")) {
            for (size_t i = records; i < loader->bindings().size(); ++i) {
                const auto& record = loader->bindings()[i];
                std::fprintf(stderr,
                             "SHIRAZ_GUEST_BIND module=%s symbol=%s version=%s "
                             "provider=%s abi=%s\n",
                             record.module.c_str(), record.symbol.c_str(), record.version.c_str(),
                             record.binding.provider.c_str(), record.binding.abi.c_str());
            }
        }
        std::fprintf(stderr, "SHIRAZ_GUEST_ELF_LOADED constructors=%zu images=%zu\n",
                     loader->constructor_count() - before, loader->image_count());
        if (loader->uses_admission()) {
            std::fprintf(stderr, "SHIRAZ_GUEST_TPIDR_REWRITTEN dynamic_count=unavailable\n");
        } else {
            std::fprintf(stderr, "SHIRAZ_GUEST_TPIDR_REWRITTEN sites=%zu\n",
                         loader->rewritten_thread_pointers());
        }
        return handle;
    } catch (const std::exception& error) {
        last_error = error.what();
        std::fprintf(stderr, "SHIRAZ_GUEST_LOAD_FAILED reason=%s\n", last_error.c_str());
        return nullptr;
    }
}
void* trampoline(void* handle, const char* name, const char* shorty, uint32_t length) {
    try {
        if (!name)
            throw shiraz::guest::ElfError("null guest symbol name");
        std::lock_guard<std::recursive_mutex> lock(*mutex);
        if (!loader || !loader->valid_handle(handle))
            throw shiraz::guest::ElfError("invalid guest library handle");
        auto binding = loader->symbol(static_cast<shiraz::guest::Loader::Module*>(handle), name);
        void* function = reinterpret_cast<void*>(binding.address);
        if (!loader->contains_code(function))
            throw shiraz::guest::ElfError("guest JNI symbol is not executable");
        auto domain = loader->uses_admission() ? loader->admission_domain()
                                               : std::shared_ptr<shiraz::guest::AdmissionDomain>{};
        if (shorty) {
            // This standalone ART passes length=0 even with a valid shorty.
            size_t actual = strnlen(shorty, 258);
            if (!actual || actual > 257 || (length && length != actual))
                throw shiraz::guest::ElfError("invalid guest native shorty length");
            return shiraz::guest::native_trampoline(function, std::string(shorty, actual), domain);
        }
        if (!std::strcmp(name, "JNI_OnLoad"))
            return shiraz::guest::onload_trampoline(function, false, binding.provider, domain);
        if (!std::strcmp(name, "JNI_OnUnload"))
            return shiraz::guest::onload_trampoline(function, true, {}, domain);
        throw shiraz::guest::ElfError("guest symbol requires an explicit ABI signature");
    } catch (const std::exception& error) {
        last_error = error.what();
        return nullptr;
    }
}
const char* error() {
    return last_error.empty() ? nullptr : last_error.c_str();
}
bool compatible(uint32_t version) {
    return version >= 1 && version <= 3;
}
const android::NativeBridgeRuntimeValues* environment(const char*) {
    return nullptr;
}
// Opt-in ART integration probe only. Normal bridge execution advertises no
// managed signal handlers. Keep the probe process-resident, like the bridge;
// never remove a special handler while ART threads might dispatch through it.
std::atomic<unsigned> signal_probe_deliveries{0}, signal_probe_queries{0};
std::atomic<unsigned> signal_probe_handled{0}, signal_probe_forwarded{0};
std::atomic<bool> signal_probe_claim{true};
static_assert(std::atomic<unsigned>::is_always_lock_free && std::atomic<bool>::is_always_lock_free);
void signal_probe_fallback(int number) {
    if (number == SIGWINCH)
        signal_probe_forwarded.fetch_add(1, std::memory_order_relaxed);
}
bool signal_probe(int number, siginfo_t*, void*) {
    if (number != SIGWINCH)
        return false;
    signal_probe_deliveries.fetch_add(1, std::memory_order_relaxed);
    const bool claim = signal_probe_claim.load(std::memory_order_relaxed);
    if (claim)
        signal_probe_handled.fetch_add(1, std::memory_order_relaxed);
    return claim;
}
android::NativeBridgeSignalHandlerFn signal_handler(int number) {
    static const bool probe = [] {
        const char* value = std::getenv("SHIRAZ_GUEST_SIGNAL_CHAIN_CHECK");
        if (!value || std::strcmp(value, "1"))
            return false;
        struct sigaction previous{}, fallback{};
        if (::sigaction(SIGWINCH, nullptr, &previous) || (previous.sa_flags & SA_SIGINFO) ||
            (previous.sa_handler != SIG_DFL && previous.sa_handler != SIG_IGN)) {
            std::fprintf(stderr, "M5_ART_NATIVEBRIDGE_SIGNAL_FAIL foreign signal owner\n");
            return false;
        }
        // libsigchain retains callback pointers. Keep one reference to this exact
        // already loaded image for process lifetime, even if its owner dlcloses it.
        // NOLOAD forbids loading another image or falling back to a host search.
        Dl_info image{};
        if (!dladdr(reinterpret_cast<const void*>(signal_probe), &image) || !image.dli_fname ||
            !dlopen(image.dli_fname, RTLD_NOLOAD | RTLD_LAZY)) {
            std::fprintf(stderr, "M5_ART_NATIVEBRIDGE_SIGNAL_FAIL callback image retention\n");
            return false;
        }
        fallback.sa_handler = signal_probe_fallback;
        fallback.sa_flags = SA_RESTART;
        sigemptyset(&fallback.sa_mask);
        // Install before ART claims this signal, so it captures this native user
        // action behind the special handler. Refuse unrelated pre-existing owners.
        if (::sigaction(SIGWINCH, &fallback, nullptr)) {
            std::fprintf(stderr, "M5_ART_NATIVEBRIDGE_SIGNAL_FAIL fallback installation\n");
            return false;
        }
        return true;
    }();
    if (!probe)
        return nullptr;
    signal_probe_queries.fetch_add(1, std::memory_order_relaxed);
    // SIGWINCH precedes NSIG-1 on Darwin. At this query ART must already have
    // installed our prior callback. raise() delivers synchronously on this
    // thread; the callback itself uses only a lock-free counter.
    static_assert(SIGWINCH < NSIG - 1);
    if (number == NSIG - 1) {
        const int first = ::raise(SIGWINCH);
        signal_probe_claim.store(false, std::memory_order_relaxed);
        const int second = ::raise(SIGWINCH);
        const auto queries = signal_probe_queries.load(std::memory_order_relaxed);
        const auto deliveries = signal_probe_deliveries.load(std::memory_order_relaxed);
        const auto handled = signal_probe_handled.load(std::memory_order_relaxed);
        const auto forwarded = signal_probe_forwarded.load(std::memory_order_relaxed);
        if (!first && !second && queries == NSIG - 1 && deliveries == 2 && handled == 1 &&
            forwarded == 1)
            std::fprintf(stderr,
                         "M5_ART_NATIVEBRIDGE_SIGNAL_PASS queries=%u signal=%d deliveries=2 "
                         "handled=1 forwarded=1\n",
                         queries, SIGWINCH);
        else
            std::fprintf(stderr,
                         "M5_ART_NATIVEBRIDGE_SIGNAL_FAIL queries=%u signal=%d deliveries=%u "
                         "handled=%u forwarded=%u statuses=%d,%d\n",
                         queries, SIGWINCH, deliveries, handled, forwarded, first, second);
    }
    return number == SIGWINCH ? signal_probe : nullptr;
}
int unload(void* handle) {
    std::lock_guard<std::recursive_mutex> lock(*mutex);
    if (loader && loader->valid_handle(handle))
        return 0;
    last_error = "invalid guest library handle";
    return -1;
} // Code and registered JNI entry points remain pinned until VM exit.
} // namespace
namespace shiraz::guest {
bool is_guest_code(const void* pointer) {
    auto validate = std::atomic_load(&code_validation);
    return validate && (*validate)(pointer);
}
} // namespace shiraz::guest
extern "C" {
// Opt-in probe observation for the standalone reference-drop fixture. It is
// never a guest implementation or an arbitrary asynchronous teardown promise.
__attribute__((visibility("default"))) uint64_t shiraz_guest_signal_probe_snapshot() {
    const uint64_t queries = signal_probe_queries.load(std::memory_order_relaxed);
    const uint64_t deliveries = signal_probe_deliveries.load(std::memory_order_relaxed);
    const uint64_t handled = signal_probe_handled.load(std::memory_order_relaxed);
    const uint64_t forwarded = signal_probe_forwarded.load(std::memory_order_relaxed);
    if ((queries | deliveries | handled | forwarded) > 0xffff)
        return UINT64_MAX;
    return (queries << 48) | (deliveries << 32) | (handled << 16) | forwarded;
}
__attribute__((visibility("default"))) android::NativeBridgeCallbacks NativeBridgeItf = [] {
    android::NativeBridgeCallbacks table{};
    table.version = 3;
    table.initialize = initialize;
    table.loadLibrary = load;
    table.getTrampoline = trampoline;
    table.isSupported = supported;
    table.getAppEnv = environment;
    table.isCompatibleWith = compatible;
    table.getSignalHandler = signal_handler;
    table.unloadLibrary = unload;
    table.getError = error;
    table.isPathSupported = [](const char*) {
        last_error = "guest namespaces are not implemented";
        return false;
    };
    table.createNamespace =
        [](const char*, const char*, const char*, uint64_t, const char*,
           android::native_bridge_namespace_t*) -> android::native_bridge_namespace_t* {
        last_error = "guest namespaces are not implemented";
        return nullptr;
    };
    table.linkNamespaces = [](android::native_bridge_namespace_t*,
                              android::native_bridge_namespace_t*, const char*) {
        last_error = "guest namespaces are not implemented";
        return false;
    };
    table.loadLibraryExt = [](const char*, int, android::native_bridge_namespace_t*) -> void* {
        last_error = "guest namespaces are not implemented";
        return nullptr;
    };
    return table;
}();
}
