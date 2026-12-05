// SPDX-License-Identifier: GPL-3.0-only
#pragma once
#include "shiraz/darwin/guest/providers.hpp"
#include <filesystem>

namespace shiraz::guest {
// Load only an explicitly configured absolute Darwin libmediandk.so shim and
// expose its AMedia* / AImage* symbols as guest AAPCS64 thunks while explicitly
// rejecting unbridged asynchronous guest callbacks.
Provider guest_mediandk_provider(const std::filesystem::path& library_path);
} // namespace shiraz::guest
