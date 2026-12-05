// SPDX-License-Identifier: GPL-3.0-only
#include "resource_lease.hpp"

#include <cerrno>
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <fcntl.h>
#include <poll.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <unistd.h>
#include <vector>

namespace shiraz::resources {
namespace {

std::string jsonEscape(const std::string& raw) {
    std::string out;
    out.reserve(raw.size() + 8);
    for (unsigned char ch : raw) {
        switch (ch) {
        case '\\':
            out += "\\\\";
            break;
        case '"':
            out += "\\\"";
            break;
        case '\n':
            out += "\\n";
            break;
        case '\r':
            out += "\\r";
            break;
        case '\t':
            out += "\\t";
            break;
        default:
            if (ch < 0x20) {
                char buf[8];
                std::snprintf(buf, sizeof(buf), "\\u%04x", unsigned(ch));
                out += buf;
            } else {
                out.push_back(static_cast<char>(ch));
            }
            break;
        }
    }
    return out;
}

std::string extractJsonString(const std::string& json, const char* key) {
    const std::string pattern = std::string("\"") + key + "\"";
    std::size_t pos = json.find(pattern);
    if (pos == std::string::npos)
        return {};
    pos = json.find(':', pos + pattern.size());
    if (pos == std::string::npos)
        return {};
    ++pos;
    while (pos < json.size() && (json[pos] == ' ' || json[pos] == '\t'))
        ++pos;
    if (pos >= json.size() || json[pos] != '"')
        return {};
    ++pos;
    std::string result;
    while (pos < json.size()) {
        char c = json[pos++];
        if (c == '"')
            return result;
        if (c == '\\' && pos < json.size()) {
            char esc = json[pos++];
            switch (esc) {
            case '"':
            case '\\':
            case '/':
                result.push_back(esc);
                break;
            case 'n':
                result.push_back('\n');
                break;
            case 'r':
                result.push_back('\r');
                break;
            case 't':
                result.push_back('\t');
                break;
            default:
                result.push_back(esc);
                break;
            }
        } else {
            result.push_back(c);
        }
    }
    return {};
}

bool extractJsonBool(const std::string& json, const char* key, bool fallback) {
    const std::string pattern = std::string("\"") + key + "\"";
    std::size_t pos = json.find(pattern);
    if (pos == std::string::npos)
        return fallback;
    pos = json.find(':', pos + pattern.size());
    if (pos == std::string::npos)
        return fallback;
    ++pos;
    while (pos < json.size() && (json[pos] == ' ' || json[pos] == '\t'))
        ++pos;
    if (json.compare(pos, 4, "true") == 0)
        return true;
    if (json.compare(pos, 5, "false") == 0)
        return false;
    return fallback;
}

std::string resolvePackageName() {
    const char* pkg = std::getenv("SHIRAZ_PACKAGE");
    if (pkg && *pkg)
        return pkg;
    const char* desktop = std::getenv("SHIRAZ_DESKTOP_ENTRY");
    if (desktop && *desktop) {
        std::string s(desktop);
        const std::string suffix = ".Shiraz";
        if (s.size() > suffix.size() &&
            s.compare(s.size() - suffix.size(), suffix.size(), suffix) == 0) {
            s.resize(s.size() - suffix.size());
        }
        return s;
    }
    return {};
}

std::string resolveControlSocketPath() {
    const char* disabled = std::getenv("SHIRAZ_RESOURCE_DAEMON");
    if (disabled && std::strcmp(disabled, "0") == 0)
        return {};
    const char* explicitSock = std::getenv("SHIRAZ_CONTROL_SOCKET");
    if (explicitSock && *explicitSock)
        return explicitSock;
    const char* xdgRuntime = std::getenv("XDG_RUNTIME_DIR");
    if (xdgRuntime && xdgRuntime[0] == '/')
        return std::string(xdgRuntime) + "/shiraz/control.sock";
    return "/tmp/shiraz-runtime-" + std::to_string(static_cast<unsigned long>(::getuid())) +
           "/shiraz/control.sock";
}

bool writeAllFd(int fd, const char* data, std::size_t len) {
    std::size_t sent = 0;
    while (sent < len) {
        ssize_t n = ::send(fd, data + sent, len - sent, MSG_NOSIGNAL);
        if (n < 0) {
            if (errno == EINTR)
                continue;
            if (errno == EAGAIN || errno == EWOULDBLOCK) {
                pollfd pfd{fd, POLLOUT, 0};
                if (::poll(&pfd, 1, 500) <= 0)
                    return false;
                continue;
            }
            return false;
        }
        if (n == 0)
            return false;
        sent += static_cast<std::size_t>(n);
    }
    return true;
}

bool readLineWithTimeout(int fd, std::string& line, int timeoutMs) {
    line.clear();
    char ch = 0;
    const auto deadline = std::chrono::steady_clock::now() + std::chrono::milliseconds(timeoutMs);
    while (line.size() < 65536) {
        auto now = std::chrono::steady_clock::now();
        if (now >= deadline)
            return false;
        int rem = static_cast<int>(
            std::chrono::duration_cast<std::chrono::milliseconds>(deadline - now).count());
        if (rem < 1)
            rem = 1;
        pollfd pfd{fd, POLLIN, 0};
        int rc = ::poll(&pfd, 1, rem);
        if (rc < 0) {
            if (errno == EINTR)
                continue;
            return false;
        }
        if (rc == 0)
            return false;
        ssize_t n = ::recv(fd, &ch, 1, 0);
        if (n < 0) {
            if (errno == EINTR)
                continue;
            return false;
        }
        if (n == 0)
            return false;
        if (ch == '\n')
            return true;
        line.push_back(ch);
    }
    return false;
}

} // namespace

std::string defaultBackendName() {
#if defined(__APPLE__)
    return "darwin";
#elif defined(_WIN32)
    return "win32";
#elif defined(__EMSCRIPTEN__) || defined(__wasm__)
    return "web";
#else
    const char* ov = std::getenv("SHIRAZ_RESOURCE_BACKEND");
    if (ov && *ov)
        return ov;
    const char* form = std::getenv("SHIRAZ_FORM_FACTOR");
    if (form && std::strcmp(form, "desktop") == 0)
        return "linux_desktop";
    return "linux_mobile";
#endif
}

ResourceLeaseClient& ResourceLeaseClient::instance() {
    static ResourceLeaseClient client;
    return client;
}

ResourceLeaseClient::~ResourceLeaseClient() {
    std::unique_lock<std::mutex> lock(mutex_);
    disconnectLocked(lock);
}

void ResourceLeaseClient::wakeReaderLocked() {
    if (wakePipe_[1] >= 0) {
        const char b = 1;
        ssize_t ignored = ::write(wakePipe_[1], &b, 1);
        (void)ignored;
    }
}

void ResourceLeaseClient::disconnectLocked(std::unique_lock<std::mutex>& lock) {
    readerStopping_ = true;
    wakeReaderLocked();
    if (sock_ >= 0)
        ::shutdown(sock_, SHUT_RDWR);

    std::thread toJoin;
    if (readerThread_.joinable() && readerThreadId_ != std::this_thread::get_id())
        toJoin = std::move(readerThread_);

    int oldSock = sock_;
    int oldWake0 = wakePipe_[0];
    int oldWake1 = wakePipe_[1];
    if (readerThreadId_ != std::this_thread::get_id()) {
        sock_ = -1;
        wakePipe_[0] = -1;
        wakePipe_[1] = -1;
    }
    pendingRegisterSlots_.clear();
    cv_.notify_all();

    lock.unlock();
    if (toJoin.joinable())
        toJoin.join();
    if (readerThreadId_ != std::this_thread::get_id()) {
        if (oldSock >= 0)
            ::close(oldSock);
        if (oldWake0 >= 0)
            ::close(oldWake0);
        if (oldWake1 >= 0)
            ::close(oldWake1);
    }
    lock.lock();
}

bool ResourceLeaseClient::ensureConnectedLocked(std::unique_lock<std::mutex>& lock) {
    if (sock_ >= 0)
        return true;

    if (readerThread_.joinable() && readerThreadId_ != std::this_thread::get_id()) {
        std::thread oldThread = std::move(readerThread_);
        lock.unlock();
        oldThread.join();
        lock.lock();
    }
    if (sock_ >= 0)
        return true;

    const std::string sockPath = resolveControlSocketPath();
    if (sockPath.empty() || sockPath.size() >= sizeof(sockaddr_un::sun_path))
        return false;
    if (::access(sockPath.c_str(), F_OK) != 0)
        return false;

    int fd = ::socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
    if (fd < 0)
        return false;

    sockaddr_un addr{};
    addr.sun_family = AF_UNIX;
    std::memcpy(addr.sun_path, sockPath.c_str(), sockPath.size() + 1);
    if (::connect(fd, reinterpret_cast<const sockaddr*>(&addr), sizeof(addr)) < 0) {
        ::close(fd);
        return false;
    }

    const std::string pkg = resolvePackageName();
    const std::string attach =
        "{\"cmd\":\"resource_attach\",\"package\":\"" + jsonEscape(pkg) +
        "\",\"pid\":" + std::to_string(static_cast<unsigned long>(::getpid())) + "}\n";
    if (!writeAllFd(fd, attach.data(), attach.size())) {
        ::close(fd);
        return false;
    }

    std::string ack;
    if (!readLineWithTimeout(fd, ack, 500) || !extractJsonBool(ack, "ok", false)) {
        ::close(fd);
        return false;
    }

    int pipes[2]{-1, -1};
#if defined(__linux__)
    if (::pipe2(pipes, O_NONBLOCK | O_CLOEXEC) != 0) {
        ::close(fd);
        return false;
    }
#else
    if (::pipe(pipes) != 0) {
        ::close(fd);
        return false;
    }
    for (int p : pipes) {
        ::fcntl(p, F_SETFD, FD_CLOEXEC);
        ::fcntl(p, F_SETFL, O_NONBLOCK);
    }
#endif

    sock_ = fd;
    wakePipe_[0] = pipes[0];
    wakePipe_[1] = pipes[1];
    readerStopping_ = false;
    readerThread_ = std::thread(&ResourceLeaseClient::readerLoop, this, sock_, wakePipe_[0]);
    readerThreadId_ = readerThread_.get_id();
    return true;
}

void ResourceLeaseClient::sendLine(const std::string& line) {
    int fd = -1;
    {
        std::lock_guard<std::mutex> lock(mutex_);
        fd = sock_;
    }
    if (fd < 0)
        return;
    std::lock_guard<std::mutex> wlock(writeMutex_);
    writeAllFd(fd, line.data(), line.size());
}

uint64_t ResourceLeaseClient::acquire(const std::string& kind, const std::string& backend,
                                      const std::string& device, const std::string& ownerTag,
                                      std::function<void()> stopFn,
                                      std::shared_ptr<std::atomic<bool>>* outRevoked) {
    std::unique_lock<std::mutex> lock(mutex_);
    const uint64_t slotId = nextSlotId_++;
    auto revoked = std::make_shared<std::atomic<bool>>(false);
    if (outRevoked)
        *outRevoked = revoked;

    Slot slot;
    slot.id = slotId;
    slot.kind = kind;
    slot.backend = backend.empty() ? defaultBackendName() : backend;
    slot.device = device.empty() ? "default" : device;
    slot.state = "in_use";
    slot.ownerTag = ownerTag;
    slot.revoked = revoked;
    slot.stopFn = std::move(stopFn);
    slots_.emplace(slotId, std::move(slot));

    const bool connected = ensureConnectedLocked(lock);
    if (connected && sock_ >= 0) {
        pendingRegisterSlots_.push_back(slotId);
        const std::string pkg = resolvePackageName();
        const std::string resolvedBackend = slots_[slotId].backend;
        const std::string resolvedDevice = slots_[slotId].device;
        std::string msg = "{\"op\":\"register\",\"kind\":\"" + jsonEscape(kind) + "\"";
        if (!pkg.empty())
            msg += ",\"package\":\"" + jsonEscape(pkg) + "\"";
        msg += ",\"backend\":\"" + jsonEscape(resolvedBackend) + "\"";
        msg += ",\"device\":\"" + jsonEscape(resolvedDevice) + "\"";
        msg += ",\"state\":\"in_use\"";
        if (!ownerTag.empty())
            msg += ",\"owner_tag\":\"" + jsonEscape(ownerTag) + "\"";
        msg += "}\n";
        int fd = sock_;
        lock.unlock();
        {
            std::lock_guard<std::mutex> wlock(writeMutex_);
            writeAllFd(fd, msg.data(), msg.size());
        }
        lock.lock();
        cv_.wait_for(lock, std::chrono::milliseconds(200), [&]() {
            auto it = slots_.find(slotId);
            return sock_ < 0 || it == slots_.end() || !it->second.connectionId.empty();
        });
    }

    return slotId;
}

void ResourceLeaseClient::updateState(uint64_t slotId, const std::string& state) {
    if (slotId == 0)
        return;
    std::string connId;
    {
        std::lock_guard<std::mutex> lock(mutex_);
        auto it = slots_.find(slotId);
        if (it == slots_.end())
            return;
        it->second.state = state;
        connId = it->second.connectionId;
    }
    if (!connId.empty()) {
        sendLine("{\"op\":\"state\",\"connection_id\":\"" + jsonEscape(connId) + "\",\"state\":\"" +
                 jsonEscape(state) + "\"}\n");
    }
}

void ResourceLeaseClient::release(uint64_t slotId) {
    if (slotId == 0)
        return;
    std::string connId;
    bool emptyAfter = false;
    int fd = -1;
    std::unique_lock<std::mutex> lock(mutex_);
    auto it = slots_.find(slotId);
    if (it != slots_.end()) {
        connId = it->second.connectionId;
        slots_.erase(it);
    }
    emptyAfter = slots_.empty();
    fd = sock_;
    if (!connId.empty() && fd >= 0) {
        lock.unlock();
        {
            std::lock_guard<std::mutex> wlock(writeMutex_);
            const std::string line =
                "{\"op\":\"unregister\",\"connection_id\":\"" + jsonEscape(connId) + "\"}\n";
            writeAllFd(fd, line.data(), line.size());
        }
        lock.lock();
    }
    if (emptyAfter && slots_.empty() && sock_ >= 0) {
        disconnectLocked(lock);
    }
}

bool ResourceLeaseClient::isRevoked(uint64_t slotId) const {
    if (slotId == 0)
        return false;
    std::lock_guard<std::mutex> lock(mutex_);
    auto it = slots_.find(slotId);
    if (it == slots_.end() || !it->second.revoked)
        return false;
    return it->second.revoked->load(std::memory_order_acquire);
}

void ResourceLeaseClient::readerLoop(int sockFd, int wakeReadFd) {
    std::string buffer;
    char chunk[1024];
    for (;;) {
        {
            std::lock_guard<std::mutex> lock(mutex_);
            if (readerStopping_ || sock_ != sockFd)
                break;
        }
        pollfd fds[2]{
            {sockFd, POLLIN, 0},
            {wakeReadFd, POLLIN, 0},
        };
        int rc = ::poll(fds, 2, -1);
        if (rc < 0) {
            if (errno == EINTR)
                continue;
            break;
        }
        if ((fds[1].revents & (POLLIN | POLLHUP)) != 0)
            break;
        if ((fds[0].revents & (POLLERR | POLLNVAL)) != 0)
            break;
        if ((fds[0].revents & POLLIN) != 0) {
            ssize_t n = ::recv(sockFd, chunk, sizeof(chunk), 0);
            if (n <= 0) {
                if (n < 0 && errno == EINTR)
                    continue;
                break;
            }
            buffer.append(chunk, static_cast<std::size_t>(n));
            std::size_t nl = 0;
            while ((nl = buffer.find('\n')) != std::string::npos) {
                std::string line = buffer.substr(0, nl);
                buffer.erase(0, nl + 1);
                if (!line.empty())
                    handleDaemonLine(line);
            }
            if (buffer.size() > 65536)
                buffer.clear();
        } else if ((fds[0].revents & POLLHUP) != 0) {
            break;
        }
    }

    std::lock_guard<std::mutex> lock(mutex_);
    if (sock_ == sockFd) {
        ::close(sockFd);
        sock_ = -1;
        if (wakePipe_[0] == wakeReadFd) {
            if (wakePipe_[0] >= 0)
                ::close(wakePipe_[0]);
            if (wakePipe_[1] >= 0)
                ::close(wakePipe_[1]);
            wakePipe_[0] = -1;
            wakePipe_[1] = -1;
        }
        pendingRegisterSlots_.clear();
        cv_.notify_all();
    }
}

void ResourceLeaseClient::handleDaemonLine(const std::string& line) {
    const std::string op = extractJsonString(line, "op");
    if (op == "registered") {
        const std::string connId = extractJsonString(line, "connection_id");
        std::lock_guard<std::mutex> lock(mutex_);
        if (!pendingRegisterSlots_.empty()) {
            const uint64_t slotId = pendingRegisterSlots_.front();
            pendingRegisterSlots_.pop_front();
            auto it = slots_.find(slotId);
            if (it != slots_.end() && !connId.empty())
                it->second.connectionId = connId;
        }
        cv_.notify_all();
        return;
    }

    if (op == "stop") {
        const std::string connId = extractJsonString(line, "connection_id");
        bool matched = false;
        std::vector<std::function<void()>> callbacks;
        {
            std::lock_guard<std::mutex> lock(mutex_);
            for (auto& kv : slots_) {
                if (connId.empty() || kv.second.connectionId == connId) {
                    matched = true;
                    if (kv.second.revoked)
                        kv.second.revoked->store(true, std::memory_order_release);
                    kv.second.state = "idle";
                    if (kv.second.stopFn)
                        callbacks.push_back(kv.second.stopFn);
                }
            }
        }
        for (auto& cb : callbacks) {
            try {
                cb();
            } catch (...) {
            }
        }
        if (matched && !connId.empty()) {
            sendLine("{\"op\":\"stopped\",\"connection_id\":\"" + jsonEscape(connId) + "\"}\n");
        }
    }
}

} // namespace shiraz::resources
