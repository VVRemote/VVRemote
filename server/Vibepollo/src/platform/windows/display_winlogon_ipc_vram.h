/**
 * @file src/platform/windows/display_winlogon_ipc_vram.h
 * @brief Zero-copy VRAM `display_vram_t` backend importing read-only `DXGI_SHARED_RESOURCE_READ`
 *        NT texture handles from `vibepollo_winlogon_agent.exe` so the unprivileged (`asInvoker`)
 *        Vibepollo host seamlessly encodes Windows Boot Login, Lock Screen, and UAC Secure Desktop.
 */
#pragma once

#ifdef _WIN32

  #include "display_vram.h"

  #include <atomic>
  #include <chrono>
  #include <memory>
  #include <optional>
  #include <string>

namespace platf::dxgi {

  class display_winlogon_ipc_vram_t final : public display_vram_t {
  public:
    ~display_winlogon_ipc_vram_t() override;

    int init(
      const ::video::config_t &config,
      const std::string &display_name,
      const std::optional<LUID> &required_adapter_luid = std::nullopt
    );

    void request_capture_stop() noexcept override;
    void prepare_for_reinit() override;

  protected:
    capture_e snapshot(
      const pull_free_image_cb_t &pull_free_image_cb,
      std::shared_ptr<platf::img_t> &img_out,
      std::chrono::milliseconds timeout,
      bool cursor_visible
    ) override;

    capture_e release_snapshot() override;

  private:
    std::atomic<bool> stop_requested_ {false};
    uint32_t output_index_ = 0;
  };

}  // namespace platf::dxgi

#endif  // _WIN32
