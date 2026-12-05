// SPDX-License-Identifier: GPL-3.0-only
#include "desktop_backend.hpp"

namespace shiraz::backends::linux_desktop {

// Anchors the Linux desktop backend unit reusing linux_common freedesktop/PipeWire primitives.
const char* activeProfileName() {
    return backendId();
}

} // namespace shiraz::backends::linux_desktop
