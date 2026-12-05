// SPDX-License-Identifier: GPL-3.0-only
#pragma once

namespace shiraz::backends::win32 {

// Native Win32 implementations live in native/win32/{audio_output.cpp,
// location.cpp,notifications.cpp,video_codec.cpp}.
inline const char* backendId() {
    return "win32";
}

} // namespace shiraz::backends::win32
