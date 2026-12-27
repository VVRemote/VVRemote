#pragma once

namespace {
  void run_sidechannels(vibe::host_daemon::LiveHostDaemonBackend &backend) {
    std::vector<uint8_t> file_chunk_buf(256U * 1024U);
    uint64_t streaming_session = 0;
    vibe::host_daemon::HostClipboard clipboard;
    vibe::host_daemon::HostCursor cursor;
    vibe::host_daemon::Win32FileTransferToast file_toast(!backend.is_self_test());
    std::string bound_transfer_dir;
    uint64_t bound_transfer_srv = 0;
    auto &coord = vibe::coordinator::VspHostCoordinator::instance();
#if defined(_WIN32)
    HANDLE active_stream_ev = backend.is_self_test() ? nullptr : vibe::host_daemon::win_session::create_session_active_stream_event(vibe::host_daemon::win_session::current_session_id());
    bool last_stream_signaled = false;
#endif
    vibe::host_daemon::HostAudioStreamer audio_streamer(
      backend.config_dir(),
      [&coord](uint16_t ch_mask, uint16_t rms_q15, uint32_t dur_us, const uint8_t *opus, std::size_t len) {
        (void) coord.on_encoded_audio_packet(ch_mask, rms_q15, dur_us, opus, len);
      }
    );
    auto last_client_sync = std::chrono::steady_clock::now();
    auto last_session_check = std::chrono::steady_clock::now();
    while (!g_daemon_stop.load(std::memory_order_acquire)) {
      const auto now = std::chrono::steady_clock::now();
      if (now - last_session_check >= std::chrono::milliseconds(400)) {
        backend.reconcile_active_session_ownership();
        last_session_check = now;
      }
      if (now - last_client_sync >= std::chrono::seconds(1)) {
#if defined(__linux__)
        if (!backend.is_self_test() && installed_host.replaced()) {
          restart_installed_host = true;
          (void) backend.prepare_update();
          std::this_thread::sleep_for(std::chrono::milliseconds(450));
          g_daemon_stop.store(true, std::memory_order_release);
          break;
        }
#endif
        backend.sync_authorized_clients_periodic();
        last_client_sync = now;
      }
      const auto runtime = coord.current_runtime();
      const uint64_t srv = runtime ? runtime->raw_server_handle() : 0U;
      const uint64_t session = srv && backend.is_session_network_owner() && coord.is_client_connected() ? vibe_server_active_media_session_id(srv) : 0U;
#if defined(_WIN32)
      if (active_stream_ev != nullptr) {
        const bool should_signal = backend.is_session_network_owner() &&
                                   (coord.is_client_connected() || coord.should_retain_session_display());
        if (should_signal != last_stream_signaled) {
          if (should_signal) {
            SetEvent(active_stream_ev);
          } else {
            ResetEvent(active_stream_ev);
          }
          last_stream_signaled = should_signal;
        }
      }
#endif
      audio_streamer.set_target(vibe::host_daemon::resolve_host_audio_routing_target(backend.is_session_network_owner(), backend.stream_audio_enabled(), session, coord.is_privacy_screen_locked(), coord.should_retain_session_display(), session ? vibe_server_audio_output_mode(srv, session) : 0, srv ? vibe_server_retained_audio_output_mode(srv) : 1), session);
      clipboard.attach(srv);
      if (srv != 0U) {
        const std::string cur_dl_dir = backend.os_bridge().download_directory();
        if (srv != bound_transfer_srv || cur_dl_dir != bound_transfer_dir) {
          (void) vibe_server_set_file_transfer_dir(srv, cur_dl_dir.c_str());
          bound_transfer_srv = srv;
          bound_transfer_dir = cur_dl_dir;
        }
        for (int chunk_iter = 0; chunk_iter < 16; ++chunk_iter) {
          uint64_t tid = 0;
          uint32_t act = 0;
          char *fname_ptr = nullptr;
          uint64_t total_b = 0;
          uint64_t offset_b = 0;
          const std::ptrdiff_t n = vibe_server_pop_file_chunk(
            srv,
            &tid,
            &act,
            &fname_ptr,
            &total_b,
            &offset_b,
            file_chunk_buf.data(),
            file_chunk_buf.size()
          );
          if (n < 0) {
            if (fname_ptr != nullptr) {
              vibe_free_string(fname_ptr);
            }
            break;
          }
          std::string fname = fname_ptr != nullptr ? std::string(fname_ptr) : std::string("transfer.bin");
          if (fname_ptr != nullptr) {
            vibe_free_string(fname_ptr);
          }
          if (backend.os_bridge().ingest_file_chunk(
                tid,
                act,
                fname,
                total_b,
                offset_b,
                file_chunk_buf.data(),
                static_cast<std::size_t>(n)
              )) {
            const uint64_t done_b = offset_b + static_cast<uint64_t>(n);
            const bool done = (total_b == 0U || done_b >= total_b);
            if (backend.is_session_network_owner()) {
              const auto as_u8 = [](std::string_view s) {
                return std::filesystem::path(
                  std::u8string_view(reinterpret_cast<const char8_t *>(s.data()), s.size())
                );
              };
              const auto u8_saved = (as_u8(cur_dl_dir) / as_u8(fname).filename()).u8string();
              const std::string saved(reinterpret_cast<const char *>(u8_saved.data()), u8_saved.size());
              file_toast.publish(vibe::host_daemon::FileToastSnapshot {
                .transfer_id = tid,
                .kind = done ? 2U : 1U,
                .is_folder = false,
                .title = fname,
                .saved_path = saved,
                .folder_path = saved,
                .done_bytes = done_b,
                .total_bytes = total_b,
                .done_files = done ? 1U : 0U,
                .total_files = 1U,
              });
            }
          }
        }
        if (backend.is_session_network_owner()) {
          for (int notice_iter = 0; notice_iter < 16; ++notice_iter) {
            char *notice_js = vibe_server_pop_file_notice_json(srv);
            if (notice_js == nullptr) {
              break;
            }
            std::string payload(notice_js);
            vibe_free_string(notice_js);
            file_toast.notify_from_json(payload);
          }
        }
      }
      if (session != streaming_session) {
        backend.os_bridge().bind_gamepad_session(session);
      }
      cursor.attach(srv, session && vibe_server_cursor_mode(srv, session) == 1 ? session : 0, backend.os_bridge().stream_viewport(), backend.os_bridge().take_pointer_update());
      if (!session) {
        if (streaming_session != 0) {
          backend.os_bridge().clear_held_inputs();
        }
        streaming_session = 0;
        std::this_thread::sleep_for(std::chrono::milliseconds(50));
        continue;
      }
      if (streaming_session != session) {
        backend.os_bridge().clear_held_inputs();
        streaming_session = session;
        backend.sync_authorized_clients_periodic();
      }
      backend.os_bridge().tick_held_inputs();
      std::this_thread::sleep_for(std::chrono::milliseconds(8));
    }
    audio_streamer.stop_and_restore();
#if defined(_WIN32)
    if (active_stream_ev != nullptr) {
      ResetEvent(active_stream_ev);
      CloseHandle(active_stream_ev);
    }
#endif
  }

}  // namespace
