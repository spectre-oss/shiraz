// SPDX-License-Identifier: GPL-3.0-only
#pragma once

#include "../common/resource_lease.hpp"
#include "../linux_common/linux_common.hpp"
#include <string>

namespace shiraz::backends::linux_desktop {

inline const char* backendId() {
    return "linux_desktop";
}

inline std::string preferredCaptureDevice() {
    return linux_common::audioCaptureDeviceHint();
}

} // namespace shiraz::backends::linux_desktop
