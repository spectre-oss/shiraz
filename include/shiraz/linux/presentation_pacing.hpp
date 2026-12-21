// SPDX-License-Identifier: GPL-3.0-only
#pragma once
#include <algorithm>
#include <chrono>

namespace shiraz {
// SDL's software driver and some accelerated Wayland compositors return
// immediately from RenderPresent even with SDL_RENDERER_PRESENTVSYNC set.
// Pace the completed frame, since Android traversal can take a variable time.
class PresentationPacer {
  public:
    using Clock = std::chrono::steady_clock;
    using Duration = std::chrono::nanoseconds;

    void reset() {
        next_ = {};
    }

    Clock::time_point deadline(Clock::time_point now, Duration period, bool resized) {
        if (resized || period != period_ || next_ == Clock::time_point{} || now > next_ + period)
            next_ = now;
        period_ = period;
        return next_;
    }

    void presented(Clock::time_point started, Clock::time_point ended, bool hardwareVsync) {
        // Drivers that actually block at vblank already control the next frame.
        if (hardwareVsync && ended - started >= period_ / 2) {
            reset();
            return;
        }
        // Keep the phase across small overruns but avoid a burst of catch-up
        // frames after a long render or a late wakeup.
        next_ = std::max(next_ + period_, started + period_ * 3 / 4);
    }

  private:
    Clock::time_point next_{};
    Duration period_{};
};
} // namespace shiraz
