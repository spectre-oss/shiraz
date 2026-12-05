// SPDX-License-Identifier: GPL-3.0-only
#pragma once

#include "../common/resource_lease.hpp"
#include <string>

namespace shiraz::backends::linux_mobile {

inline const char* backendId() {
    return "linux_mobile";
}

inline std::string preferredCaptureDevice() {
    const char* target = std::getenv("SHIRAZ_PIPEWIRE_MIC_TARGET");
    if (target && *target)
        return target;
    return "alsa_input.platform-sound.HiFi__Mic__source";
}

} // namespace shiraz::backends::linux_mobile
