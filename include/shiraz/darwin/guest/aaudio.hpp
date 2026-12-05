// SPDX-License-Identifier: GPL-3.0-only
#pragma once
#include "shiraz/darwin/guest/lifecycle.hpp"
#include "shiraz/darwin/guest/providers.hpp"
#include <filesystem>
#include <functional>
#include <memory>

namespace shiraz::guest {
// Load only an explicitly configured absolute Darwin libaaudio.so shim.
// Validates guest data/error callbacks, enters guest admission/TLS/lifecycle
// around callbacks, translates Linux clockid_t in AAudioStream_getTimestamp, and
// closes/drains active guest streams on shutdown before unmapping guest code.
Provider guest_aaudio_provider(const std::filesystem::path& library_path, CodeValidator validate,
                               std::function<void()>& shutdown,
                               std::shared_ptr<Lifecycle> lifecycle = {});
} // namespace shiraz::guest
