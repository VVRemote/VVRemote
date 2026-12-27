#pragma once

namespace vibe::host_daemon {
  // Report one platform identity to both the local workbench and LAN discovery.
#if defined(_WIN32)
  inline constexpr char host_platform[] = "windows";
  inline constexpr bool supports_privacy_curtain = true;
#elif defined(__APPLE__)
  inline constexpr char host_platform[] = "macos";
  inline constexpr bool supports_privacy_curtain = false;
#else
  inline constexpr char host_platform[] = "linux";
  inline constexpr bool supports_privacy_curtain = false;
#endif
}  // namespace vibe::host_daemon
