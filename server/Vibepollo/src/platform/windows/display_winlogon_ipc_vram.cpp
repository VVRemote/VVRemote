/**
 * @file src/platform/windows/display_winlogon_ipc_vram.cpp
 * @brief Zero-copy VRAM `display_vram_t` backend reading `DXGI_SHARED_RESOURCE_READ` shared
 *        textures from `vibepollo_winlogon_agent.exe`, with strict multi-monitor output index matching
 *        (zero silent fallback to monitor 0 preventing resolution-mismatch reinit storms).
 */
#include "display_winlogon_ipc_vram.h"

#ifdef _WIN32

  #include <algorithm>
  #include "ipc/misc_utils.h"
  #include "misc.h"
  #include "src/logging.h"
  #include "winlogon_broker_client.h"

namespace platf::dxgi {

  namespace {
    constexpr uint32_t kBrokerKeyedMutexTimeoutMs = 250;
    constexpr uint32_t kEncoderImageMutexTimeoutMs = 3000;
  }  // namespace

  display_winlogon_ipc_vram_t::~display_winlogon_ipc_vram_t() {
    request_capture_stop();
  }

  int display_winlogon_ipc_vram_t::init(
    const ::video::config_t &config,
    const std::string &display_name,
    const std::optional<LUID> &required_adapter_luid
  ) {
    stop_requested_.store(false, std::memory_order_release);
    if (display_base_t::init(config, display_name, true, required_adapter_luid, true) != 0) {
      return -1;
    }
    if (!device || !device_ctx) {
      return -1;
    }

    auto &broker = winlogon_broker::WinlogonBrokerClient::instance();
    if (!broker.is_broker_reachable()) {
      BOOST_LOG(warning) << "Winlogon secure-desktop broker is not active; unprivileged host cannot capture Winlogon.";
      return -1;
    }

    output_index_ = 0;
    if (output) {
      DXGI_OUTPUT_DESC out_desc {};
      if (FAILED(output->GetDesc(&out_desc)) || !adapter) {
        return -1;
      }
      bool matched_output = false;
      dxgi::output_t probe_out;
      for (UINT idx = 0; adapter->EnumOutputs(idx, &probe_out) != DXGI_ERROR_NOT_FOUND; ++idx) {
        DXGI_OUTPUT_DESC cand {};
        if (probe_out && SUCCEEDED(probe_out->GetDesc(&cand)) && cand.Monitor == out_desc.Monitor) {
          output_index_ = idx;
          matched_output = true;
          probe_out.reset();
          break;
        }
        probe_out.reset();
      }
      if (!matched_output) {
        BOOST_LOG(warning) << "Could not match target DXGI output index on adapter for Winlogon capture; refusing mismatched fallback to monitor 0.";
        return -1;
      }
    }

    auto probe = broker.acquire_shared_frame(device.get(), captured_adapter_luid, output_index_, 250);
    if (probe.status != winlogon_broker::BrokerStatus::Ok &&
        probe.status != winlogon_broker::BrokerStatus::TimeoutNoFrame) {
      return -1;
    }
    capture_format = (probe.status == winlogon_broker::BrokerStatus::Ok)
                       ? probe.format
                       : DXGI_FORMAT_B8G8R8A8_UNORM;
    BOOST_LOG(info) << "Initialized privilege-separated zero-copy Winlogon VRAM capture (UAC / Login / Lock screen ready).";
    return 0;
  }

  void display_winlogon_ipc_vram_t::request_capture_stop() noexcept {
    stop_requested_.store(true, std::memory_order_release);
  }

  void display_winlogon_ipc_vram_t::prepare_for_reinit() {
    request_capture_stop();
    display_base_t::prepare_for_reinit();
  }

  capture_e display_winlogon_ipc_vram_t::snapshot(
    const pull_free_image_cb_t &pull_free_image_cb,
    std::shared_ptr<platf::img_t> &img_out,
    std::chrono::milliseconds timeout,
    bool /*cursor_visible*/
  ) {
    if (stop_requested_.load(std::memory_order_acquire)) {
      return capture_e::interrupted;
    }

    if (!is_secure_desktop_active()) {
      return capture_e::reinit;
    }

    const uint32_t wait_ms = static_cast<uint32_t>(std::clamp<int64_t>(timeout.count(), 1, 100));
    auto shared = winlogon_broker::WinlogonBrokerClient::instance().acquire_shared_frame(
      device.get(),
      captured_adapter_luid,
      output_index_,
      wait_ms
    );

    if (shared.status == winlogon_broker::BrokerStatus::TimeoutNoFrame) {
      return capture_e::timeout;
    }
    if (shared.status != winlogon_broker::BrokerStatus::Ok ||
        !shared.shared_texture || !shared.keyed_mutex) {
      return capture_e::reinit;
    }

    capture_format = shared.format;
    if (!pull_free_image_cb(img_out)) {
      return capture_e::interrupted;
    }
    const auto image = std::static_pointer_cast<img_d3d_t>(img_out);
    if (!image || complete_img(image.get(), false) != 0) {
      return capture_e::error;
    }
    if (!image->capture_mutex || !image->capture_texture ||
        image->width != static_cast<int>(shared.width) ||
        image->height != static_cast<int>(shared.height)) {
      return capture_e::reinit;
    }

    const HRESULT src_lock = shared.keyed_mutex->AcquireSync(0, kBrokerKeyedMutexTimeoutMs);
    if (src_lock != S_OK && src_lock != WAIT_ABANDONED) {
      return capture_e::timeout;
    }
    auto unlock_src = util::fail_guard([&]() {
      shared.keyed_mutex->ReleaseSync(0);
    });

    const HRESULT dst_lock = image->capture_mutex->AcquireSync(0, kEncoderImageMutexTimeoutMs);
    if (dst_lock != S_OK && dst_lock != WAIT_ABANDONED) {
      return capture_e::error;
    }
    auto unlock_dst = util::fail_guard([&]() {
      image->capture_mutex->ReleaseSync(0);
    });

    const auto host_ts = std::chrono::steady_clock::now();
    const auto now_qpc = qpc_counter();
    device_ctx->CopyResource(image->capture_texture.get(), shared.shared_texture.Get());
    device_ctx->Flush();
    if (FAILED(device->GetDeviceRemovedReason())) {
      return capture_e::reinit;
    }

    image->blank = false;
    img_out->frame_timestamp = (shared.acquired_qpc > 0)
                                 ? (host_ts - qpc_time_difference(now_qpc, static_cast<int64_t>(shared.acquired_qpc)))
                                 : host_ts;
    img_out->host_processing_timestamp = host_ts;
    img_out->capture_pacing_timestamp = host_ts;
    return capture_e::ok;
  }

  capture_e display_winlogon_ipc_vram_t::release_snapshot() {
    return capture_e::ok;
  }

}  // namespace platf::dxgi

#endif  // _WIN32
