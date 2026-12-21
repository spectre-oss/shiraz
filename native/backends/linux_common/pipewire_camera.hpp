// SPDX-License-Identifier: GPL-3.0-only
#pragma once

#include "camera_frame.hpp"
#include <memory>

namespace shiraz::video_capture {
class PipeWireCamera {
  public:
    static bool available();
    // Takes ownership of a portal-supplied remote, if any.
    static std::unique_ptr<PipeWireCamera> open(int remote = -1);
    ~PipeWireCamera();
    PipeWireCamera(const PipeWireCamera&) = delete;
    PipeWireCamera& operator=(const PipeWireCamera&) = delete;

    int width() const;
    int height() const;
    // Wait for the most recent image, discarding superseded frames.
    bool read(CameraFrame& frame);

  private:
    struct Impl;
    std::unique_ptr<Impl> impl_;
    PipeWireCamera();
};

} // namespace shiraz::video_capture
