// SPDX-License-Identifier: GPL-3.0-only
#include "web_backend.hpp"

namespace shiraz::backends::web {

const char* activeProfileName() {
    return backendId();
}

} // namespace shiraz::backends::web
