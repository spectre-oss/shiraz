// SPDX-License-Identifier: GPL-3.0-only
#include "darwin_backend.hpp"

namespace shiraz::backends::darwin {

const char* activeProfileName() {
    return backendId();
}

} // namespace shiraz::backends::darwin
