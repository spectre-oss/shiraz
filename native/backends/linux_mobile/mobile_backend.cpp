// SPDX-License-Identifier: GPL-3.0-only
#include "mobile_backend.hpp"

namespace shiraz::backends::linux_mobile {

// Anchors the Linux mobile backend unit (Wisp Wayland, PipeWire HiFi Mic/UCM2, V4L2, GeoClue2).
const char* activeProfileName() {
    return backendId();
}

} // namespace shiraz::backends::linux_mobile
