#pragma once
#if !defined(_WIN32)
  #include "host_daemon_backend.h"
  #include "host_display_owner.h"

namespace vibe::host_daemon {
  // The transport supplies an advertised ID and UUID. Resolve both again
  // against the host's local configuration immediately before launching.
  struct HostUnixActions {
    LiveHostDaemonBackend &backend;
    HostDisplayOwner<HostSessionDisplay> &displays;
    uint64_t server = 0;
    bool pending = false;

    static int32_t apply(void *context, uint32_t app_id, const char *uuid, uint32_t width, uint32_t height, uint32_t fps_x100) noexcept {
      auto &action = *static_cast<HostUnixActions *>(context);
      auto &backend = action.backend;
      auto &display = action.displays.output;
      try {
        if (backend.is_self_test() || !backend.is_session_network_owner()) {
          return 0;
        }
        std::string command, directory;
        if (app_id) {
          auto apps = backend.list_apps();
          if (!uuid || !*uuid || app_id > apps.size() || apps[app_id - 1].id != uuid) {
            return 0;
          }
          command = apps[app_id - 1].cmd;
          directory = apps[app_id - 1].working_dir;
        }
        if (width) {
          // A new controller must never inherit an old controller's undo
          // state. A live reconfigure keeps its original disconnect target.
          if (!vibe_server_active_media_session_id(action.server)) {
            action.displays.release();
            display.release();
          }
          display.set_output_name(backend.output_name());
          if (!display.resize_physical(width, height, (fps_x100 + 50U) / 100U)) {
            return -1;
          }
        }
        if (app_id && !HostOsBridge::launch_app_command(command, directory)) {
          if (width) {
            display.release();
          }
          return 0;
        }
        return 1;
      } catch (...) {
        if (width) {
          display.release();
        }
        return 0;
      }
    }

    bool pump(uint64_t handle) {
      server = handle;
      if (!server || !backend.is_session_network_owner()) {
        return false;
      }
      if (vibe_server_pump_host_action(server, this, apply) <= 0) {
        return false;
      }
      pending = true;
      return true;
    }
  };
}  // namespace vibe::host_daemon
#endif
