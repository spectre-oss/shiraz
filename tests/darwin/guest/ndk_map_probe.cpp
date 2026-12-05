// SPDX-License-Identifier: GPL-3.0-only
#include "shiraz/darwin/guest/aaudio.hpp"
#include "shiraz/darwin/guest/call.hpp"
#include "shiraz/darwin/guest/guestegl.hpp"
#include "shiraz/darwin/guest/lifecycle.hpp"
#include "shiraz/darwin/guest/loader.hpp"
#include "shiraz/darwin/guest/mediandk.hpp"
#include "shiraz/darwin/guest/memory.hpp"
#include <filesystem>
#include <iostream>
#include <memory>
#include <stdexcept>

using namespace shiraz::guest;

namespace {
void require(bool cond, const char* message) {
    if (!cond)
        throw std::runtime_error(message);
}
} // namespace

int main(int argc, char** argv) {
    try {
        require(argc == 5,
                "usage: ndk-map-probe deps-dir libEGL_shim.so libaaudio.so libmediandk.so");
        const auto deps_dir = std::filesystem::canonical(argv[1]);
        const auto egl_shim = std::filesystem::canonical(argv[2]);
        const auto aaudio_lib = std::filesystem::canonical(argv[3]);
        const auto mediandk_lib = std::filesystem::canonical(argv[4]);

        Loader* active_loader = nullptr;
        CodeValidator validator = [&active_loader](const void* p) {
            return active_loader && active_loader->code_validator()(p);
        };

        auto lifecycle = std::make_shared<Lifecycle>(validator);
        auto providers = native_personality(validator, lifecycle);

        auto graphics = guest_graphics_providers(egl_shim);
        require(graphics.size() == 4 && graphics[3].soname == "libGLESv1_CM.so",
                "guest_graphics_providers did not expose libGLESv1_CM.so alongside EGL/GLESv2/v3");
        const size_t gles1_exports = graphics[3].exports.size();
        for (auto& g : graphics)
            providers.add(std::move(g));

        std::function<void()> close_aaudio;
        auto aa = guest_aaudio_provider(aaudio_lib, validator, close_aaudio, lifecycle);
        const size_t aaudio_exports = aa.exports.size();
        providers.add(std::move(aa));

        auto md = guest_mediandk_provider(mediandk_lib);
        const size_t mediandk_exports = md.exports.size();
        providers.add(std::move(md));

        Loader loader({deps_dir}, std::move(providers));
        active_loader = &loader;
        loader.add_preunmap_hook(std::move(close_aaudio));
        lifecycle->attach(loader);

        auto* mod = loader.open("libndk_map.so");
        int aaudio_calls = 0;
        int mediandk_rejected = 0;
        int gles1_tested = 0;

        auto res = invoke(
            reinterpret_cast<void*>(loader.symbol(mod, "run_ndk_map").address),
            {Argument::integer(static_cast<int64_t>(reinterpret_cast<uintptr_t>(&aaudio_calls)),
                               ArgumentType::Int64),
             Argument::integer(
                 static_cast<int64_t>(reinterpret_cast<uintptr_t>(&mediandk_rejected)),
                 ArgumentType::Int64),
             Argument::integer(static_cast<int64_t>(reinterpret_cast<uintptr_t>(&gles1_tested)),
                               ArgumentType::Int64)});
        const int line = static_cast<int>(res.result_integers[0]);
        if (line != 0)
            throw std::runtime_error("ndk_map guest test failed at line " + std::to_string(line));

        require(aaudio_calls > 0, "AAudio guest data callback was not invoked");
        require(mediandk_rejected == 1, "MediaNDK non-null listener was not explicitly rejected");
        require(gles1_tested == 1, "GLES 1.1 pbuffer context check did not complete");

        std::cout << "M5_NDK_MAP_PASS aaudio_exports=" << aaudio_exports
                  << " aaudio_callbacks=" << aaudio_calls
                  << " mediandk_exports=" << mediandk_exports << " gles1_exports=" << gles1_exports
                  << '\n';
        return 0;
    } catch (const std::exception& error) {
        std::cerr << "ndk-map-probe: " << error.what() << '\n';
        return 1;
    }
}
