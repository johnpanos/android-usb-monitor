// Between frames the processor cores that handle USB slow down, and the next large frame then takes about three times
// as long to arrive. While the picture moves, this keeps them awake: the small cores and one of the next size.
// The threads have the lowest priority, so real work always goes first.
#pragma once
#include <android/thermal.h>
#include <sched.h>
#include <stdio.h>
#include <sys/resource.h>
#include <sys/syscall.h>
#include <time.h>
#include <unistd.h>
#include <algorithm>
#include <atomic>
#include <condition_variable>
#include <map>
#include <mutex>
#include <thread>
#include <vector>

class Boost {
    static constexpr int64_t HOLD = 150'000'000;   // ns after the last reason to run
    std::atomic<int64_t> until{0}; std::mutex mu; std::condition_variable cv; std::atomic<bool> hot{false};

    static int64_t now() { timespec t; clock_gettime(CLOCK_MONOTONIC, &t); return t.tv_sec * 1000000000LL + t.tv_nsec; }
    static std::vector<int> cores() {
        std::map<long, std::vector<int>> bySpeed;
        for (int c = 0; c < (int)sysconf(_SC_NPROCESSORS_CONF); c++) {
            char p[80]; snprintf(p, sizeof p, "/sys/devices/system/cpu/cpu%d/cpufreq/cpuinfo_max_freq", c);
            long f = 0; if (FILE* s = fopen(p, "r")) { if (fscanf(s, "%ld", &f) != 1) f = 0; fclose(s); }
            if (f) bySpeed[f].push_back(c);
        }
        std::vector<int> v; if (bySpeed.size() < 2) return v;
        auto i = bySpeed.begin(); v.assign(i->second.begin(), i->second.begin() + std::min<size_t>(4, i->second.size()));
        v.push_back((++i)->second[0]); return v;
    }
    void run(int core) {
        cpu_set_t s; CPU_ZERO(&s); CPU_SET(core, &s); sched_setaffinity(0, sizeof s, &s); setpriority(PRIO_PROCESS, (int)syscall(SYS_gettid), 19);
        for (;;) {
            { std::unique_lock<std::mutex> l(mu); cv.wait(l, [&] { return now() < until && !hot; }); }
            while (now() < until && !hot) for (volatile int i = 0; i < 20000; i = i + 1) {}
        }
    }
public:
    void start() {
        for (int c : cores()) std::thread(&Boost::run, this, c).detach();
        std::thread([this] {
            AThermalManager* m = AThermal_acquireManager();
            for (;; sleep(5)) {
                { std::lock_guard<std::mutex> l(mu); hot = m && AThermal_getCurrentThermalStatus(m) >= ATHERMAL_STATUS_MODERATE; }
                cv.notify_all();
            }
        }).detach();
    }
    /// Cheap enough for every frame and touch.
    void poke() {
        int64_t t = now(); bool asleep = until < t;
        if (asleep) { std::lock_guard<std::mutex> l(mu); until = t + HOLD; } else until = t + HOLD;
        if (asleep) cv.notify_all();
    }
};
