#pragma once

#include <cstdint>
#include <string_view>

namespace vibe::host_daemon {
  enum class DdHdrOption : uint8_t { Auto = 0, AlwaysOn = 1, AlwaysOff = 2 };

  constexpr DdHdrOption parse_dd_hdr_option(std::string_view value) noexcept {
    if (value == "on" || value == "always" || value == "force_on" || value == "enabled")
      return DdHdrOption::AlwaysOn;
    if (value == "off" || value == "never" || value == "disabled")
      return DdHdrOption::AlwaysOff;
    return DdHdrOption::Auto;
  }

  struct HostHdrDecision {
    bool stream_hdr10 = false;
    bool request_display_hdr = false;
    bool force_display_sdr = false;
  };

  constexpr HostHdrDecision resolve_host_hdr_policy(
    bool negotiated_hdr10,
    bool host_hdr10_capable,
    uint32_t codec,
    DdHdrOption dd_option,
    bool app_force_hdr10
  ) noexcept {
    const bool codec_ok = codec == 2U || codec == 3U;
    const bool want_stream = negotiated_hdr10 && host_hdr10_capable && codec_ok &&
                             dd_option != DdHdrOption::AlwaysOff;
    const bool want_display =
      dd_option == DdHdrOption::AlwaysOn ||
      (dd_option == DdHdrOption::Auto && (want_stream || app_force_hdr10));
    return {
      want_stream,
      want_display,
      dd_option == DdHdrOption::AlwaysOff,
    };
  }
}  // namespace vibe::host_daemon
