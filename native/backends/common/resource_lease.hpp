// SPDX-License-Identifier: GPL-3.0-only
#pragma once

#include <atomic>
#include <condition_variable>
#include <cstdint>
#include <deque>
#include <functional>
#include <memory>
#include <mutex>
#include <string>
#include <thread>
#include <unordered_map>

namespace shiraz::resources {

std::string defaultBackendName();

class ResourceLeaseClient {
  public:
    static ResourceLeaseClient& instance();

    uint64_t acquire(const std::string& kind, const std::string& backend, const std::string& device,
                     const std::string& ownerTag, std::function<void()> stopFn,
                     std::shared_ptr<std::atomic<bool>>* outRevoked = nullptr);

    void updateState(uint64_t slotId, const std::string& state);
    void release(uint64_t slotId);
    bool isRevoked(uint64_t slotId) const;

    ResourceLeaseClient(const ResourceLeaseClient&) = delete;
    ResourceLeaseClient& operator=(const ResourceLeaseClient&) = delete;

  private:
    struct Slot {
        uint64_t id = 0;
        std::string connectionId;
        std::string kind;
        std::string backend;
        std::string device;
        std::string state;
        std::string ownerTag;
        std::shared_ptr<std::atomic<bool>> revoked;
        std::function<void()> stopFn;
    };

    ResourceLeaseClient() = default;
    ~ResourceLeaseClient();

    bool ensureConnectedLocked(std::unique_lock<std::mutex>& lock);
    void disconnectLocked(std::unique_lock<std::mutex>& lock);
    void sendLine(const std::string& line);
    void readerLoop(int sockFd, int wakeReadFd);
    void handleDaemonLine(const std::string& line);
    void wakeReaderLocked();

    mutable std::mutex mutex_;
    std::mutex writeMutex_;
    std::condition_variable cv_;
    std::unordered_map<uint64_t, Slot> slots_;
    std::deque<uint64_t> pendingRegisterSlots_;
    uint64_t nextSlotId_ = 1;
    int sock_ = -1;
    int wakePipe_[2]{-1, -1};
    bool readerStopping_ = false;
    std::thread readerThread_;
    std::thread::id readerThreadId_{};
};

} // namespace shiraz::resources
