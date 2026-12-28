/**
 * @file desktop/stage-worker/src/secure_memory.h
 * @brief Minimal cross-platform secure memory zeroing helper for `vv-stage-worker` and `vv-host-daemon`.
 */
#pragma once

#include <cstddef>

#if defined(_WIN32)
  #ifndef WIN32_LEAN_AND_MEAN
    #define WIN32_LEAN_AND_MEAN
  #endif
  #ifndef NOMINMAX
    #define NOMINMAX
  #endif
  #include <windows.h>
#elif defined(__GLIBC__) || defined(__FreeBSD__) || defined(__OpenBSD__)
  #include <cstring>
#else
  #include <atomic>
  #include <cstdint>
#endif

namespace vibe::stage {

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

}  // namespace vibe::stage
