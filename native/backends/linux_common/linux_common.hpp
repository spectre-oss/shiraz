// SPDX-License-Identifier: GPL-3.0-only
#pragma once

#include "../common/resource_lease.hpp"
#include <string>

namespace shiraz::backends::linux_common {

inline std::string audioCaptureDeviceHint() {
    const char* envDev = std::getenv("SHIRAZ_CAPTURE_AUDIO_DEVICE");
    if (envDev && *envDev)
        return envDev;
    return "default";
}

inline std::string audioOutputDeviceHint() {
    const char* envDev = std::getenv("SHIRAZ_AUDIO_DEVICE");
    if (envDev && *envDev)
        return envDev;
    return "default";
}

} // namespace shiraz::backends::linux_common
