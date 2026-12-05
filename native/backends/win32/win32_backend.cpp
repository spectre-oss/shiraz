// SPDX-License-Identifier: GPL-3.0-only
#include "win32_backend.hpp"

namespace shiraz::backends::win32 {

const char* activeProfileName() {
    return backendId();
}

} // namespace shiraz::backends::win32
