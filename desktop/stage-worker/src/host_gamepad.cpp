#include "host_gamepad.h"
#include "host_gamepad_feedback.h"
#include "host_linux_gamepad.h"
#include "host_vigem_gamepad.h"

#include <atomic>
#include <condition_variable>
#include <mutex>
#include <thread>
#if defined(__linux__)
#include <poll.h>
#include <sys/eventfd.h>
#endif

namespace vibe::host_daemon {
#if defined(_WIN32) || defined(__linux__)
  struct HostGamepad::Impl {
    using Motion = std::array<std::array<pad::PendingMotion, 2>, pad::slots>;
    using Outputs = std::array<pad::Output, pad::slots>;
    std::mutex lock;
    uint64_t server = 0, session = 0;
    std::atomic<uint64_t> generation {0};
    bool quit = false, enabled = false, reset = false, sample_pending = false;
    Motion samples {};
    Outputs outputs {};
    std::array<pad::Feedback, pad::slots> feedback {};
    pad::InputQueue queue;
    unsigned in_flight = pad::slots;
    std::thread worker;
#if defined(__linux__)
    std::condition_variable wake;
    int input_fd = -1;
    bool waiting = false;
#else
    HANDLE input_event = nullptr;
#endif

    void signal_locked() {
#if defined(__linux__)
      if (waiting) {
        uint64_t one = 1;
        while (::write(input_fd, &one, sizeof(one)) < 0 && errno == EINTR) {}
        return;
      }
      wake.notify_one();
#else
      if (input_event) SetEvent(input_event);
#endif
    }

    ~Impl() {
      {
        std::lock_guard guard(lock);
        quit = true;
        ++generation;
        signal_locked();
      }
      if (worker.joinable()) worker.join();
#if defined(__linux__)
      if (input_fd >= 0) ::close(input_fd);
#else
      if (input_event) CloseHandle(input_event);
#endif
    }

    void clear_locked() {
      ++generation;
      queue.clear();
      samples = {};
      sample_pending = false;
      outputs = {};
      reset = true;
      signal_locked();
    }

#if defined(__linux__)
    // Only the worker reads or closes the uinput descriptors. An eventfd
    // interrupts poll for input, revocation and shutdown, even when idle.
    void wait_linux(std::unique_lock<std::mutex> &guard,
                    const std::array<LinuxGamepad, pad::slots> &devices) {
      if (input_fd < 0) {
        wake.wait(guard);
        return;
      }
      std::array<pollfd, pad::slots + 1> fds {};
      fds[0] = {input_fd, POLLIN, 0};
      int timeout = -1;
      const auto now = pad::Clock::now();
      for (unsigned i = 0; i < devices.size(); ++i) {
        fds[i+1] = {devices[i].feedback_fd(), POLLIN, 0};
        const int due = devices[i].feedback_timeout_ms(now);
        if (due >= 0 && (timeout < 0 || due < timeout)) timeout = due;
      }
      waiting = true;
      guard.unlock();
      if (::poll(fds.data(), fds.size(), timeout) > 0 && (fds[0].revents & POLLIN)) {
        uint64_t count = 0;
        while (::read(input_fd, &count, sizeof(count)) < 0 && errno == EINTR) {}
      }
      guard.lock();
      waiting = false;
    }
#else
    void wait_windows(std::unique_lock<std::mutex> &guard,
                      const std::array<pad::VigemGamepad, pad::slots> &devices) {
      std::array<HANDLE, pad::slots + 1> handles {input_event};
      DWORD count = 1;
      auto until = pad::Clock::time_point::max();
      for (auto &d : devices) {
        if (auto event = d.notification()) handles[count++] = event;
        until = std::min(until, d.deadline());
      }
      DWORD timeout = INFINITE;
      if (until != pad::Clock::time_point::max()) {
        const auto left = std::chrono::ceil<std::chrono::milliseconds>(until - pad::Clock::now()).count();
        timeout = left <= 0 ? 0 : static_cast<DWORD>(left);
      }
      // Producers set input_event under the same lock. Only this worker
      // issues and retires driver notifications, never during this wait.
      ResetEvent(input_event);
      guard.unlock();
      (void)WaitForMultipleObjects(count, handles.data(), FALSE, timeout);
      guard.lock();
    }
#endif
    void run() {
#if defined(_WIN32)
      std::array<pad::VigemGamepad, pad::slots> devices {};
#else
      std::array<LinuxGamepad, pad::slots> devices {};
#endif
      Outputs current {};
      std::array<uint64_t, pad::slots> revisions {};
      for (;;) {
        std::unique_lock guard(lock);
        if (!quit && !reset && !sample_pending && queue.empty()) {
#if defined(_WIN32)
          wait_windows(guard, devices);
#else
          wait_linux(guard, devices);
#endif
        }
        if (quit) break;
        if (reset) {
          reset = false;
          guard.unlock();
          for (auto &d : devices) d.close();
          current = {};
          continue;
        }
        const auto epoch = generation.load();
        const auto authorized = [this, epoch] { return generation.load() == epoch; };
        const bool has_input = !queue.empty();
        auto e = has_input ? queue.take() : pad::Event {};
        in_flight = has_input ? e.controller_id : pad::slots;
        const Motion motion = std::exchange(samples, Motion {});
        sample_pending = false;
        guard.unlock();

        if (has_input) {
          ++revisions[e.controller_id];
          auto &device = devices[e.controller_id];
          if (e.reserved == VSP_GAMEPAD_REMOVED) {
            device.close();
            current[e.controller_id] = {};
          } else {
            current[e.controller_id].requested = static_cast<uint8_t>(e.reserved);
#if defined(__linux__)
            // Without a wake descriptor, keep input working without offering
            // force feedback that we cannot service.
            if (input_fd < 0) e.reserved &= ~uint32_t(VSP_GAMEPAD_RUMBLE);
#endif
            device.update(e, authorized);
          }
        }
        for (unsigned i = 0; i < devices.size(); ++i) {
          auto &d = devices[i];
          auto &out = current[i];
#if defined(_WIN32)
          out = d.poll(motion[i], authorized);
#else
          (void)motion;
          if (auto motors = d.poll_feedback()) out.motors = *motors;
          out.supported = d.feedback_enabled() ? (out.requested & VSP_GAMEPAD_RUMBLE) : 0;
          if (!out.supported) out.motors = {};
#endif
          out.snapshot = revisions[i];
        }
        guard.lock();
        in_flight = pad::slots;
        // A device can take time to enumerate. Never publish an old target's
        // capabilities or motors after pause, revocation or a new session.
        if (generation == epoch) {
          for (unsigned i = 0; i < current.size(); ++i)
            outputs[i].observe(current[i], queue.pending(i));
        }
      }
    }

    void push(const pad::Event &e) {
      if (!pad::valid(e)) return;
      std::lock_guard guard(lock);
      if (!enabled) return;
      if (!worker.joinable()) {
        if (e.reserved == VSP_GAMEPAD_REMOVED || (!e.reserved && pad::neutral(e))) return;
#if defined(__linux__)
        input_fd = ::eventfd(0, EFD_CLOEXEC | EFD_NONBLOCK);
#else
        input_event = CreateEventW(nullptr, TRUE, FALSE, nullptr);
        if (!input_event) return;
#endif
        worker = std::thread([this] { run(); });
      }
      if (e.reserved == VSP_GAMEPAD_REMOVED || outputs[e.controller_id].requested != e.reserved) {
        samples[e.controller_id] = {};
        outputs[e.controller_id] = {};
      }
      queue.push(e);
      signal_locked();
    }

    void pump(const GamepadChannel &c, bool allowed) {
      std::unique_lock guard(lock);
      const bool active = c.server && c.session && allowed;
      if (server != c.server || session != c.session) {
        clear_locked();
        feedback = {};
        server = c.server;
        session = c.session;
      } else if (!active && enabled) {
        clear_locked();
      }
      enabled = active;
      if (!session || !server || !worker.joinable()) return;
      const auto now = pad::Clock::now();
      bool motion_enabled = false;
      for (uint8_t i = 0; i < pad::slots; ++i) {
        feedback[i].publish(c, i, outputs[i], now, in_flight == i || queue.pending(i));
        motion_enabled |= (feedback[i].allowed() & outputs[i].supported & pad::sensors) != 0;
      }
      if (!active || !motion_enabled) return;
      const auto epoch = generation.load();
      guard.unlock();
      // Bound this drain independently of buttons. Coalesce only samples of
      // the same sensor and slot, retaining monotonic time for each pair.
      for (unsigned i = 0; i < 32; ++i) {
        VibeCGamepadMotion m {};
        if (c.motion(c.server, c.session, &m) != 1) break;
        const auto cap = pad::motion_capability(m.kind);
        if (!cap || m.controller_id >= pad::slots) continue;
        std::lock_guard sample_guard(lock);
        if (generation != epoch) return;
        if (!(outputs[m.controller_id].supported & feedback[m.controller_id].allowed() & cap)) continue;
        auto &pending = samples[m.controller_id][m.kind - 1];
        if (m.timestamp_us > pending.motion.timestamp_us) {
          pending = {m, now};
          sample_pending = true;
        }
      }
      // No wake on an empty drain, even for an enabled but idle sensor.
      guard.lock();
      if (sample_pending) signal_locked();
    }
  };
#else
  struct HostGamepad::Impl {};
#endif

  HostGamepad::HostGamepad() : impl_(std::make_unique<Impl>()) {}
  HostGamepad::~HostGamepad() = default;
  void HostGamepad::pump(const GamepadChannel &channel, bool enabled) {
#if defined(_WIN32) || defined(__linux__)
    impl_->pump(channel, enabled);
#else
    (void)channel;
    (void)enabled;
#endif
  }
  void HostGamepad::clear() {
#if defined(_WIN32) || defined(__linux__)
    std::lock_guard guard(impl_->lock);
    impl_->clear_locked();
#endif
  }
  void HostGamepad::submit(const VibeCServerGamepadEvent &event) {
#if defined(_WIN32) || defined(__linux__)
    impl_->push(event);
#else
    (void)event;
#endif
  }
}
