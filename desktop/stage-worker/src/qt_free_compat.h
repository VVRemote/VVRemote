/**
 * @file desktop/stage-worker/src/qt_free_compat.h
 * @brief Standard C++23 replacements for legacy QtCore value/container types formerly used in
 *        `moonlight-qt/app/streaming/`, eliminating `Qt6Core / Qt6Gui / Qt6Quick / QML` (`70..100 MB`)
 *        from `vv-stage-worker` (`unified-desktop-ui-fusion-architecture.md` §1 & §3.2).
 */
#pragma once

#include <algorithm>
#include <atomic>
#include <cmath>
#include <condition_variable>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <deque>
#include <filesystem>
#include <map>
#include <mutex>
#include <set>
#include <shared_mutex>
#include <span>
#include <string>
#include <string_view>
#include <thread>
#include <vector>

#if defined(_WIN32)
  #ifndef WIN32_LEAN_AND_MEAN
    #define WIN32_LEAN_AND_MEAN
  #endif
  #ifndef NOMINMAX
    #define NOMINMAX
  #endif
  #include <windows.h>
#endif

namespace vibe::stage {

  struct VideoExtent {
    int width = 0;
    int height = 0;

    [[nodiscard]] constexpr bool is_empty() const noexcept {
      return width <= 0 || height <= 0;
    }
    [[nodiscard]] constexpr bool operator==(const VideoExtent &) const noexcept = default;
  };

  /**
   * @brief Cryptographically wipes sensitive session launch blocks (pairing tokens, PKCS#8 keys)
   *        immediately after `stage_ipc_main` reads the one-shot anonymous pipe (`§4.2`).
   */
  inline void secure_zero_memory(void *ptr, std::size_t len) noexcept {
    if (ptr == nullptr || len == 0U) {
      return;
    }
#if defined(_WIN32)
    SecureZeroMemory(ptr, len);
#elif defined(__GLIBC__) || defined(__FreeBSD__) || defined(__OpenBSD__)
    ::explicit_bzero(ptr, len);
#else
    volatile auto *p = static_cast<volatile uint8_t *>(ptr);
    for (std::size_t i = 0; i < len; ++i) {
      p[i] = 0U;
    }
    std::atomic_signal_fence(std::memory_order_seq_cst);
#endif
  }

  template <typename T>
  class ThreadSafeQueue {
  public:
    void enqueue(T value) {
      {
        std::lock_guard<std::mutex> lock(mu_);
        queue_.push_back(std::move(value));
      }
      cv_.notify_one();
    }

    bool try_dequeue(T &out) {
      std::lock_guard<std::mutex> lock(mu_);
      if (queue_.empty()) {
        return false;
      }
      out = std::move(queue_.front());
      queue_.pop_front();
      return true;
    }

    [[nodiscard]] std::size_t size() const {
      std::lock_guard<std::mutex> lock(mu_);
      return queue_.size();
    }

  private:
    mutable std::mutex mu_;
    std::condition_variable cv_;
    std::deque<T> queue_;
  };

}  // namespace vibe::stage
