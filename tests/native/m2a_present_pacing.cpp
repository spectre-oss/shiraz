// SPDX-License-Identifier: GPL-3.0-only
// Regression check: 60 active presented frames must still pace to ~60 Hz when
// SDL reports PRESENTVSYNC on non-blocking software/dummy/offscreen renderers.
#include "shiraz/presentation.hpp"
#include <cassert>
#include <chrono>
#include <cstdint>
#include <iostream>

int main() {
    uint64_t revision = 1;
    int ticks = 0;
    const auto started = std::chrono::steady_clock::now();
    shiraz::present(
        shiraz::Surface(64, 64, 0xff112233u), "m2a-active-pacing", 60,
        [&](shiraz::Surface& frame) {
            frame.pixels[0] ^= 0x00ffffffu;
            ++revision;
            ++ticks;
            return true;
        },
        {}, {}, {}, {}, {}, {}, {}, [&]() { return revision; });
    const double elapsedMs =
        std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - started)
            .count();
    assert(ticks == 60);
    if (elapsedMs < 750.0 || elapsedMs >= 1500.0) {
        std::cerr << "Unexpected 60-frame pacing duration: " << elapsedMs << " ms\n";
        return 1;
    }
    std::cout << "M2A_PRESENT_PACING_OK elapsed_ms=" << elapsedMs << "\n";
    return 0;
}
