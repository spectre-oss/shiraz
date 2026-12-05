// SPDX-License-Identifier: GPL-3.0-only
#pragma once
#include "shiraz/darwin/guest/providers.hpp"
#include <filesystem>

namespace shiraz::guest {
// Load only an explicitly configured absolute ANGLE libGLESv1_CM.dylib and expose
// its typed GLES 1.1 entry points under soname "libGLESv1_CM.so".
Provider guest_gles1_provider(const std::filesystem::path& library_path);
} // namespace shiraz::guest
