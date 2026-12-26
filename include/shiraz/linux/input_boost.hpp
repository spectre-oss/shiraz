// SPDX-License-Identifier: GPL-3.0-only
#pragma once
#include <chrono>
#include <sched.h>

namespace shiraz {
// A short interactive burst can otherwise complete before the scheduler
// moves the SDL/ART main thread off a low-capacity core. Migrate only this
// thread and restore the allowed set before invoking any guest callbacks.
// In particular, workers started by the app should inherit its normal mask.
class InputBoost {
  public:
    using Clock = std::chrono::steady_clock;

    explicit InputBoost(const char* list) : enabled_(parse(list, fast_)) {}

    static bool parse(const char* list, cpu_set_t& cpus) {
        CPU_ZERO(&cpus);
        if (!list || !*list)
            return false;
        size_t length = 0;
        for (;;) {
            unsigned cpu = 0;
            if (*list < '0' || *list > '9')
                return false;
            do {
                cpu = cpu * 10 + unsigned(*list++ - '0');
                if (cpu >= CPU_SETSIZE || ++length > 4096)
                    return false;
            } while (*list >= '0' && *list <= '9');
            CPU_SET(cpu, &cpus);
            if (*list == '\0')
                return true;
            if (*list++ != ',')
                return false;
        }
    }

    void start() {
        if (enabled_) {
            until_ = Clock::now() + std::chrono::milliseconds(400);
            migrate();
        }
    }

    void cancel() {
        until_ = {};
    }

    void tick() {
        if (until_ == Clock::time_point{})
            return;
        if (Clock::now() >= until_)
            cancel();
        else
            migrate();
    }

  private:
    void migrate() {
        const int cpu = sched_getcpu();
        if (cpu < 0 || cpu >= CPU_SETSIZE || CPU_ISSET(cpu, &fast_))
            return;
        cpu_set_t allowed, target;
        if (sched_getaffinity(0, sizeof(allowed), &allowed) != 0)
            return;
        CPU_AND(&target, &allowed, &fast_);
        if (!CPU_COUNT(&target) || sched_setaffinity(0, sizeof(target), &target) != 0)
            return;
        if (sched_setaffinity(0, sizeof(allowed), &allowed) != 0) {
            enabled_ = false;
            cancel();
        }
    }
    cpu_set_t fast_{};
    bool enabled_;
    Clock::time_point until_{};
};
} // namespace shiraz
