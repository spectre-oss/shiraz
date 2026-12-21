// SPDX-License-Identifier: GPL-3.0-only
#pragma once

namespace shiraz::video_capture {
// The host chooses the device. Raw /dev nodes and the session bus stay outside
// the private filesystem. All stream requests follow Android permission checks.
class CameraChannel {
  public:
    CameraChannel();
    bool configured() const {
        return socket_ >= 0;
    }
    // 0 unavailable, 1 approved, 2 requires host approval.
    int status(bool approve) const;
    // Returns a new CLOEXEC descriptor, or -1. A portal supplies a connected
    // PipeWire remote; V4L2 may supply several endpoints for one physical camera.
    int open(int& index, bool& portal) const;

  private:
    int socket_ = -1;
    int request(unsigned char command, int& fd) const;
};
} // namespace shiraz::video_capture
