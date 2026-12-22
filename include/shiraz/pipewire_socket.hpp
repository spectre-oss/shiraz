// SPDX-License-Identifier: GPL-3.0-only
#pragma once

#include <cstdlib>
#include <filesystem>
#include <string>
#include <sys/stat.h>

namespace shiraz {
// Keep camera, microphone and ALSA playback on the same session selected by
// the host. A portal supplies a pre-connected descriptor and skips this probe.
inline bool hasPipeWireSocket() {
    const char* dir = std::getenv("PIPEWIRE_RUNTIME_DIR");
    if (!dir || !*dir)
        dir = std::getenv("XDG_RUNTIME_DIR");
    if (!dir || *dir != '/')
        return false;
    const char* remote = std::getenv("PIPEWIRE_REMOTE");
    const auto path = std::filesystem::path(dir) / (remote && *remote ? remote : "pipewire-0");
    const auto name = path.filename().string();
    struct stat status{};
    return path == std::filesystem::path(dir) / name && name.rfind("pipewire-", 0) == 0 &&
           name.size() > 9 &&
           name.find_first_not_of(
               "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_.") ==
               std::string::npos &&
           lstat(path.c_str(), &status) == 0 && S_ISSOCK(status.st_mode);
}
} // namespace shiraz
