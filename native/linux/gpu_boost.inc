// SPDX-License-Identifier: GPL-3.0-only
// Adaptive GPU clock floor for apps that render with their own GL (Gecko/WebRender, games).
// Phone GPU governors (Adreno on the Pixel 4a idles at 180 MHz) ramp slowly under bursty
// frames; while swaps arrive at animation rates we raise devfreq `min_freq` to a mid step and a
// watchdog restores it after the app idles. Needs write access to min_freq (group `video`);
// silently inert otherwise. SHIRAZ_GPU_BOOST_MHZ=0 disables, =<mhz> overrides the target.
// Included inside egl_shim.cpp's anonymous namespace (Linux only).
namespace gpu_boost {
struct State {
    std::string path;
    unsigned long long original = 0, target = 0;
    bool usable = false;
    std::atomic<bool> active{false}, watchdog{false};
    std::atomic<long long> lastNs{0};
    std::atomic<unsigned> count{0};
    std::atomic<long long> windowNs{0};
    ~State() { restore(); }
    static long long nowNs() {
        return std::chrono::duration_cast<std::chrono::nanoseconds>(
                   std::chrono::steady_clock::now().time_since_epoch())
            .count();
    }
    static bool readU64(const std::string& p, unsigned long long* out) {
        std::ifstream f(p);
        return bool(f >> *out);
    }
    bool write(unsigned long long hz) const {
        std::ofstream f(path);
        if (!f)
            return false;
        f << hz;
        f.flush();
        return bool(f);
    }
    void restore() {
        if (usable && active.exchange(false))
            write(original);
    }
    State() {
        const char* env = std::getenv("SHIRAZ_GPU_BOOST_MHZ");
        if (env && std::strcmp(env, "0") == 0)
            return;
        DIR* dir = opendir("/sys/class/devfreq");
        if (!dir)
            return;
        std::string base;
        while (auto* e = readdir(dir)) {
            std::string n = e->d_name;
            if (n.find("gpu") != std::string::npos || n.find("kgsl") != std::string::npos ||
                n.find("mali") != std::string::npos) {
                base = "/sys/class/devfreq/" + n;
                break;
            }
        }
        closedir(dir);
        if (base.empty())
            return;
        std::vector<unsigned long long> freqs;
        {
            std::ifstream f(base + "/available_frequencies");
            unsigned long long v;
            while (f >> v)
                freqs.push_back(v);
        }
        std::sort(freqs.begin(), freqs.end());
        if (freqs.empty())
            return;
        target = freqs[freqs.size() / 2];
        if (env && *env)
            target = std::strtoull(env, nullptr, 10) * 1000000ull;
        path = base + "/min_freq";
        if (!readU64(path, &original) || target == 0)
            return;
        // Another process may already hold the floor raised: restore to the lowest step then.
        if (original >= target)
            original = freqs.front();
        usable = access(path.c_str(), W_OK) == 0;
    }
};

inline State& state() {
    static State s;
    return s;
}

// Call once per presented frame (any thread).
inline void onSwap() {
    State& s = state();
    if (!s.usable)
        return;
    const long long now = State::nowNs();
    s.lastNs.store(now, std::memory_order_relaxed);
    unsigned c = s.count.fetch_add(1, std::memory_order_relaxed) + 1;
    long long w = s.windowNs.load(std::memory_order_relaxed);
    if (w == 0) {
        s.windowNs.compare_exchange_strong(w, now);
        return;
    }
    if (now - w < 300000000LL)
        return;
    if (!s.windowNs.compare_exchange_strong(w, now))
        return;
    s.count.store(0, std::memory_order_relaxed);
    const double fps = c / ((now - w) / 1e9);
    if (fps >= 15.0 && !s.active.load()) {
        if (s.write(s.target)) {
            s.active.store(true);
            if (!s.watchdog.exchange(true)) {
                std::thread([] {
                    State& st = state();
                    for (;;) {
                        std::this_thread::sleep_for(std::chrono::milliseconds(250));
                        if (!st.active.load())
                            continue;
                        if (State::nowNs() - st.lastNs.load() > 600000000LL)
                            st.restore();
                    }
                }).detach();
            }
        }
    }
}
} // namespace gpu_boost
