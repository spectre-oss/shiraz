// SPDX-License-Identifier: GPL-3.0-only
#pragma once

namespace shiraz::backends::darwin {

// Native Darwin implementations live in native/darwin/{capture.mm,audio_output.cpp,
// playback.cpp,location.mm,notifications.mm,video_codec.cpp,opus_codec.cpp}.
inline const char* backendId() {
    return "darwin";
}

} // namespace shiraz::backends::darwin
