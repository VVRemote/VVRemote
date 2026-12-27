/**
 * @file desktop/stage-worker/src/stage_file_bridge.h
 * @brief Non-blocking Desktop Controller file bridge:
 *        1. Polls incoming Host-pushed file/folder offers (`NOTICE_HOST_FILE_OFFER`) into `<Downloads>/VVRemote`
 *           and renders the non-focus-stealing bottom-left `Win32FileTransferToast` progress & open buttons;
 *        2. Enqueues files/folders dropped onto the live `vv-stage-worker` window (`SDL_DROPFILE`).
 */
#pragma once

#if defined(VIBE_WITH_VSP_QUIC_FFI)

  #include "../../../server/Vibepollo/src/vibe_quic/vibe_quic_ffi.h"
  #include "win32_file_transfer_toast.h"

  #include <chrono>
  #include <cstdint>
  #include <string>

namespace vibe::stage {

  class StageFileBridge {
  public:
    StageFileBridge() = default;

    void poll(uint64_t client_handle, const std::string &download_dir) noexcept {
      if (client_handle == 0U) {
        return;
      }
      const auto now = std::chrono::steady_clock::now();
      if (now - last_poll_ < std::chrono::milliseconds(80)) {
        return;
      }
      last_poll_ = now;

      (void) vibe_client_poll_host_offers_into_dir(client_handle, download_dir.c_str());
      while (char *notice_js = vibe_client_pop_file_notice_json(client_handle)) {
  #if defined(_WIN32)
        toast_.notify_from_json(notice_js);
  #endif
        vibe_free_string(notice_js);
      }
    }

    bool enqueue_upload(uint64_t client_handle, const char *utf8_path) noexcept {
      if (client_handle == 0U || utf8_path == nullptr || *utf8_path == '\0') {
        return false;
      }
      return vibe_client_enqueue_upload_path(client_handle, utf8_path) == 0;
    }

  private:
    std::chrono::steady_clock::time_point last_poll_ {};
  #if defined(_WIN32)
    vibe::host_daemon::Win32FileTransferToast toast_ {true};
  #endif
  };

}  // namespace vibe::stage

#endif
