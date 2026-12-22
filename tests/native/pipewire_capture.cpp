// SPDX-License-Identifier: GPL-3.0-only
// Only run via scripts/pipewire_smoke.py, against its private generated sources.
#include "../../native/backends/linux_common/pipewire_camera.hpp"
#include "../../native/backends/linux_common/pipewire_capture.hpp"
#include <algorithm>
#include <array>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <stdexcept>

namespace {
void require(bool ok, const char* message) {
    if (!ok)
        throw std::runtime_error(message);
}

void checkCamera() {
    using namespace shiraz::video_capture;
    require(!PipeWireCamera::available(), "screen advertised as a camera");
    unsetenv("SHIRAZ_PIPEWIRE_CAMERA_TARGET");
    require(PipeWireCamera::available(), "no video input");
    auto camera = PipeWireCamera::open();
    require(camera != nullptr, "camera stream failed to open");
    CameraFrame frame;
    require(camera->read(frame), "camera did not produce a frame");
    auto pixels = cameraPixels(frame.format, frame.bytes.data(), frame.bytes.size(), frame.width,
                               frame.height, frame.stride);
    require(pixels.size() == size_t(frame.width * frame.height) + 2, "invalid camera dimensions");
    const auto bright = std::count_if(pixels.begin() + 2, pixels.end(),
                                      [](auto color) { return (color & 0x00ffffff) > 0x00909090; });
    require(bright > frame.width && bright < frame.width * (frame.height - 1), "blank preview");
    std::printf("PIPEWIRE_CAMERA_OK %dx%d\n", frame.width, frame.height);
}

double checkMicrophone(const char* target) {
    using shiraz::audio_capture::PipeWireCaptureStream;
    require(PipeWireCaptureStream::shouldPreferPipeWire(), "named microphone socket ignored");
    PipeWireCaptureStream stream;
    constexpr int rate = 44100;
    require(stream.open(rate, 1, target), "microphone failed to open");
    std::array<int16_t, 4096> pcm{};
    require(stream.readPcm16(nullptr, 0, 0) == 0, "empty read failed");
    require(stream.readPcm16(reinterpret_cast<uint8_t*>(pcm.data()), 1, 0) == 0,
            "partial sample read consumed audio");
    int frames = 0, crossings = 0;
    double energy = 0;
    int16_t prev = 0;
    for (int attempt = 0; attempt < 160 && frames < rate / 2; ++attempt) {
        int n = stream.readPcm16(reinterpret_cast<uint8_t*>(pcm.data()), sizeof(pcm), 200);
        if (n < 0 || n % 2 != 0)
            throw std::runtime_error("invalid microphone block " + std::to_string(n) + " after " +
                                     std::to_string(frames) + " frames");
        for (int i = 0; i < n / 2; ++i) {
            crossings += prev <= 0 && pcm[i] > 0;
            energy += double(pcm[i]) * pcm[i];
            prev = pcm[i];
        }
        frames += n / 2;
    }
    stream.stop();
    require(stream.readPcm16(reinterpret_cast<uint8_t*>(pcm.data()), sizeof(pcm), 0) < 0,
            "stopped microphone returned buffered samples");
    require(frames >= rate / 2, "incomplete microphone recording");
    double hz = double(crossings * rate) / frames;
    require(std::abs(hz - 440) < 12, "missing 440 Hz signal");
    double rms = std::sqrt(energy / frames);
    std::printf("PIPEWIRE_MICROPHONE_OK %s %.1f Hz RMS %.1f\n", *target ? target : "default", hz,
                rms);
    return rms;
}
} // namespace

int main() {
    const char* remote = std::getenv("PIPEWIRE_REMOTE");
    const char* camera = std::getenv("SHIRAZ_PIPEWIRE_CAMERA_TARGET");
    require(remote && std::strcmp(remote, "pipewire-shiraz-test") == 0 && camera &&
                std::strcmp(camera, "shiraz-test-screen") == 0,
            "a private test session is required");
    try {
        checkCamera();
        const double normal = checkMicrophone("");
        const double quiet = checkMicrophone("shiraz-test-quiet");
        require(quiet > 100 && quiet < normal / 2, "microphone selection ignored");
        shiraz::audio_capture::PipeWireCaptureStream missing;
        require(!missing.open(44100, 1, "shiraz-missing"), "unrequested microphone selected");
    } catch (const std::exception& e) {
        std::fprintf(stderr, "Capture test failed: %s\n", e.what());
        return 1;
    }
}
