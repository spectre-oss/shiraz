// SPDX-License-Identifier: GPL-3.0-only
#include "shiraz/darwin/guest/guestgles1.hpp"
#include "shiraz/darwin/guest/elf.hpp"
#include <dlfcn.h>
#include <map>
#include <mutex>
#include <string>
#define GL_GLES_PROTOTYPES 1
#define GL_GLEXT_PROTOTYPES 1
#include <GLES/gl.h>
#include <GLES/glext.h>

namespace shiraz::guest {
namespace {

static_assert(sizeof(GLboolean) == 1 && sizeof(GLint) == 4 && sizeof(GLenum) == 4 &&
                  sizeof(GLfixed) == 4 && sizeof(GLintptr) == 8 && sizeof(GLsizeiptr) == 8,
              "guest GLES 1.1 scalar widths require audited arm64 Khronos ABI");

void* retain_gles1_library(const std::filesystem::path& library_path) {
    if (!library_path.is_absolute())
        throw ElfError("guest GLESv1_CM requires an absolute path");
    const auto resolved = std::filesystem::canonical(library_path);
    if (resolved.filename() != "libGLESv1_CM.dylib")
        throw ElfError("guest GLESv1_CM requires libGLESv1_CM.dylib");
    static auto* mutex = new std::mutex();
    static auto* handles = new std::map<std::string, void*>();
    std::lock_guard<std::mutex> lock(*mutex);
    const std::string key = resolved.string();
    auto it = handles->find(key);
    if (it != handles->end())
        return it->second;
    void* handle = ::dlopen(key.c_str(), RTLD_NOW | RTLD_LOCAL);
    if (!handle)
        throw ElfError("cannot load configured ANGLE libGLESv1_CM.dylib");
    handles->emplace(key, handle);
    return handle;
}

} // namespace

Provider guest_gles1_provider(const std::filesystem::path& library_path) {
    void* library = retain_gles1_library(library_path);
    Provider gl{"libGLESv1_CM.so", {}, {}, false};
    auto add = [&](const char* name, auto fn) {
        if (!fn)
            return;
        gl.exports.push_back(fixed_export(name, "", fn));
    };

#define GUEST_GLES1(NAME) add(#NAME, reinterpret_cast<decltype(&::NAME)>(::dlsym(library, #NAME)));
#include "shiraz/darwin/guest/guestgles1_symbols.inc"
#undef GUEST_GLES1

    return gl;
}

} // namespace shiraz::guest
