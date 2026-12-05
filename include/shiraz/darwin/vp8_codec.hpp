// SPDX-License-Identifier: GPL-3.0-only
#pragma once

#include <CoreVideo/CoreVideo.h>
#include <cstddef>
#include <cstdint>

extern "C" {

bool shiraz_vp8_available();
void* shiraz_vp8_open(int width, int height);
int shiraz_vp8_decode(void* handle, const uint8_t* data, size_t size, CVPixelBufferRef* out_frames,
                      int max_frames, char* err, size_t err_cap);
int shiraz_vp8_flush(void* handle, char* err, size_t err_cap);
void shiraz_vp8_close(void* handle);

} // extern "C"
