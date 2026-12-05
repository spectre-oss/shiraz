// SPDX-License-Identifier: GPL-3.0-only
#pragma once

#include <string>

namespace shiraz::backends::web {

// Web/WASM host resource boundary (WebRTC/MediaDevices, Web Audio, Geolocation,
// Notifications API, Screen Wake Lock API).
inline const char* backendId() {
    return "web";
}

struct WebResourceDescriptor {
    std::string kind;
    std::string browserApi;
    bool supportsStop = true;
};

} // namespace shiraz::backends::web
