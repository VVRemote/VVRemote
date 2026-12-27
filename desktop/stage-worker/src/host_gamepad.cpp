#include "host_gamepad.h"

#include "host_linux_gamepad.h"
#if defined(_WIN32)
  #include <array>
  #include <condition_variable>
  #include <deque>
  #include <mutex>
  #include <thread>
  #include <ViGEm/Client.h>
  #include <windows.h>
#endif

namespace vibe::host_daemon {
#if defined(_WIN32)
  struct HostGamepad::Impl {
    using Event = VibeCServerGamepadEvent;
    std::array<PVIGEM_TARGET, 4> devices {};
    PVIGEM_CLIENT client = nullptr;
    std::mutex lock;
    std::condition_variable wake;
    uint64_t session = 0;
    bool quit = false, reset = false, unavailable = false;
    std::deque<Event> queue;
    std::thread worker;

    ~Impl() {
      {
        std::lock_guard guard(lock);
        quit = true;
      }
      wake.notify_one();
      if (worker.joinable()) {
        worker.join();
      }
    }

    void disconnect() {
      if (client) {
        for (auto &d : devices) {
          if (!d) {
            continue;
          }
          vigem_target_x360_update(client, d, XUSB_REPORT {});
          vigem_target_remove(client, d);
          vigem_target_free(d);
          d = nullptr;
        }
        vigem_disconnect(client);
        vigem_free(client);
        client = nullptr;
      }
      unavailable = false;
    }

    void apply(const Event &e) {
      if (unavailable || e.controller_id >= devices.size()) {
        return;
      }
      auto &d = devices[e.controller_id];
      // All-up messages for controllers never used must not spawn devices.
      if (!d && !(e.button_flags || e.lt || e.rt || e.lx || e.ly || e.rx || e.ry)) {
        return;
      }
      if (!client) {
        client = vigem_alloc();
        if (!client || !VIGEM_SUCCESS(vigem_connect(client))) {
          if (client) {
            vigem_free(client);
          }
          client = nullptr;
          unavailable = true;
          return;
        }
      }
      if (!d) {
        d = vigem_target_x360_alloc();
        if (!d || !VIGEM_SUCCESS(vigem_target_add(client, d))) {
          if (d) {
            vigem_target_free(d);
          }
          d = nullptr;
          unavailable = true;
          return;
        }
      }
      XUSB_REPORT report {};
      report.wButtons = static_cast<USHORT>(e.button_flags & 0xf7ffu);
      report.bLeftTrigger = e.lt;
      report.bRightTrigger = e.rt;
      report.sThumbLX = e.lx;
      report.sThumbLY = e.ly;
      report.sThumbRX = e.rx;
      report.sThumbRY = e.ry;
      vigem_target_x360_update(client, d, report);
    }

    void run() {
      for (;;) {
        std::unique_lock guard(lock);
        wake.wait(guard, [this] {
          return quit || reset || !queue.empty();
        });
        if (quit) {
          break;
        }
        if (reset) {
          reset = false;
          guard.unlock();
          disconnect();
          continue;
        }
        Event event = queue.front();
        queue.pop_front();
        guard.unlock();
        apply(event);
      }
      disconnect();
    }

    void push(const Event &e) {
      std::lock_guard guard(lock);
      if (!session || e.track_id || e.controller_id >= devices.size()) {
        return;
      }
      if (!worker.joinable()) {
        worker = std::thread([this] {
          run();
        });
      }
      if (queue.size() >= 128) {
        // Retain the most recent state for each device, particularly key-ups.
        for (auto it = queue.begin(); it != queue.end(); ++it) {
          if (it->controller_id == e.controller_id) {
            queue.erase(it);
            break;
          }
        }
        if (queue.size() >= 128) {
          queue.pop_front();
        }
      }
      queue.push_back(e);
      wake.notify_one();
    }
  };
#elif defined(__linux__)
  struct HostGamepad::Impl {
    std::mutex lock;
    uint64_t session = 0;
    std::array<LinuxGamepad, 4> devices;

    void reset() {
      for (auto &d : devices) {
        d.close();
      }
    }
  };
#else
  struct HostGamepad::Impl {};
#endif
  HostGamepad::HostGamepad():
      impl_(std::make_unique<Impl>()) {}

  HostGamepad::~HostGamepad() = default;

  void HostGamepad::bind(uint64_t session) {
#if defined(_WIN32)
    std::lock_guard guard(impl_->lock);
    if (impl_->session == session) {
      return;
    }
    impl_->session = session;
    impl_->queue.clear();
    impl_->reset = true;
    impl_->wake.notify_one();
#elif defined(__linux__)
    std::lock_guard guard(impl_->lock);
    if (impl_->session != session) {
      impl_->reset();
      impl_->session = session;
    }
#else
    (void) session;
#endif
  }

  void HostGamepad::clear() {
#if defined(_WIN32)
    std::lock_guard guard(impl_->lock);
    impl_->queue.clear();
    impl_->reset = true;
    impl_->wake.notify_one();
#elif defined(__linux__)
    std::lock_guard guard(impl_->lock);
    impl_->reset();
#endif
  }

  void HostGamepad::submit(const VibeCServerGamepadEvent &event) {
#if defined(_WIN32)
    impl_->push(event);
#elif defined(__linux__)
    std::lock_guard guard(impl_->lock);
    if (impl_->session && !event.track_id && event.controller_id < impl_->devices.size()) {
      impl_->devices[event.controller_id].update(event);
    }
#else
    (void) event;
#endif
  }
}  // namespace vibe::host_daemon
