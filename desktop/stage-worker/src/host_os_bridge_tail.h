#pragma once

namespace vibe::host_daemon {

  void HostOsBridge::clear_held_inputs() noexcept {
    {
      std::lock_guard<std::mutex> lock(repeat_mutex_);
      repeat_modcode_ = 0;
      repeat_flags_ = 0;
    }
#if defined(__APPLE__)
    mac_input_.release_all();
#endif
  }

  void HostOsBridge::tick_held_inputs() noexcept {
    if (is_input_paused()) {
      return;
    }
#if defined(_WIN32)
    static std::atomic<int> last_wts_active {-1};
    const int cur_wts_active = win_session::is_current_session_wts_active() ? 1 : 0;
    const int prev_wts_active = last_wts_active.exchange(cur_wts_active, std::memory_order_acq_rel);
    if (prev_wts_active >= 0 && prev_wts_active != cur_wts_active) {
      clear_held_inputs();
      return;
    }
#endif
    const auto now = std::chrono::steady_clock::now();
#if !defined(__APPLE__)
    {
      std::lock_guard<std::mutex> lock(touch_mutex_);
      if (!is_input_paused()) {
        touch_.keep_alive(now, [this](const auto &slots) {
          return emit_touch(slots);
        });
      }
    }
#endif
    // Decide and inject under the same lock as KEY_UP. Never emit a due
    // repeat after another thread has already released its key.
    std::lock_guard<std::mutex> lock(repeat_mutex_);
    if (repeat_modcode_ != 0 && now >= next_repeat_tp_ && !is_input_paused()) {
      next_repeat_tp_ = now + repeat_interval_;
      emit_os_keyboard_key(repeat_modcode_, false, repeat_flags_);
    }
  }

  void HostOsBridge::inject_unicode_utf8(std::string_view utf8_text) noexcept {
    if (is_input_paused() || utf8_text.empty()) {
      return;
    }
    clear_held_inputs();
#if defined(_WIN32)
    (void) platf::win32_input::emit_utf8_unicode_batches(
      utf8_text.data(),
      static_cast<int>(utf8_text.size()),
      [](INPUT *records, uint32_t count) {
        return platf::winlogon_broker::dispatch_inputs_uipi_safe(records, count);
      }
    );
#elif defined(__APPLE__)
    mac_input_.text(utf8_text);
#else
    (void) write_clipboard_utf8(std::string(utf8_text));
#endif
  }

  std::string HostOsBridge::read_clipboard_utf8() {
    return clipboard::read_text(false).value_or(std::string {});
  }

  bool HostOsBridge::write_clipboard_utf8(const std::string &utf8_text) {
    return clipboard::write_text(utf8_text, false);
  }

  bool HostOsBridge::ingest_file_chunk(
    uint64_t transfer_id,
    uint32_t action,
    const std::string &raw_file_name,
    uint64_t total_bytes,
    uint64_t chunk_offset,
    const uint8_t *data,
    std::size_t len
  ) {
    std::lock_guard<std::mutex> lock(mtx_);
    if (action == 2U) {  // Cancel
      active_transfers_.erase(transfer_id);
      return false;
    }
    const auto as_u8_path = [](std::string_view s) {
      return std::filesystem::path(
        std::u8string_view(reinterpret_cast<const char8_t *>(s.data()), s.size())
      );
    };
    const auto u8_name = as_u8_path(raw_file_name).filename().u8string();
    std::string safe_name(reinterpret_cast<const char *>(u8_name.data()), u8_name.size());
    if (safe_name.empty() || safe_name == "." || safe_name == "..") {
      safe_name = "transfer_" + std::to_string(transfer_id) + ".bin";
    }
    std::error_code ec;
    std::filesystem::create_directories(download_dir_, ec);
    const std::filesystem::path target_path = download_dir_ / as_u8_path(safe_name);

    auto &rec = active_transfers_[transfer_id];
    if (rec.transfer_id == 0U) {
      rec.transfer_id = transfer_id;
      rec.file_name = safe_name;
      const auto u8_target = target_path.u8string();
      rec.saved_path.assign(reinterpret_cast<const char *>(u8_target.data()), u8_target.size());
      rec.total_bytes = total_bytes;
    }

    const std::ios::openmode mode = (chunk_offset == 0U) ? (std::ios::binary | std::ios::out | std::ios::trunc) : (std::ios::binary | std::ios::in | std::ios::out);
    std::fstream fs(target_path, mode);
    if (!fs.is_open()) {
      fs.open(target_path, std::ios::binary | std::ios::out | std::ios::app);
    }
    if (!fs.is_open()) {
      return false;
    }
    fs.seekp(static_cast<std::streamoff>(chunk_offset));
    if (len > 0U && data != nullptr) {
      fs.write(reinterpret_cast<const char *>(data), static_cast<std::streamsize>(len));
    }
    fs.flush();

    rec.received_bytes = std::max<uint64_t>(rec.received_bytes, chunk_offset + len);
    if (total_bytes == 0U || rec.received_bytes >= total_bytes) {
      rec.completed = true;
      completed_transfers_.push_back(rec);
      if (completed_transfers_.size() > 32U) {
        completed_transfers_.erase(completed_transfers_.begin());
      }
      active_transfers_.erase(transfer_id);
    }
    return true;
  }

  std::vector<ReceivedFileRecord> HostOsBridge::recent_received_files() const {
    std::lock_guard<std::mutex> lock(mtx_);
    return completed_transfers_;
  }

  bool HostOsBridge::launch_app_command(const std::string &cmd, const std::string &working_dir) {
    if (cmd.empty()) {
      return true;
    }
#if defined(_WIN32)
    const int wcmd_len = MultiByteToWideChar(CP_UTF8, 0, cmd.c_str(), -1, nullptr, 0);
    if (wcmd_len <= 0) {
      return false;
    }
    std::wstring wcmd(static_cast<std::size_t>(wcmd_len), L'\0');
    MultiByteToWideChar(CP_UTF8, 0, cmd.c_str(), -1, wcmd.data(), wcmd_len);

    std::wstring wdir;
    if (!working_dir.empty()) {
      const int wd_len = MultiByteToWideChar(CP_UTF8, 0, working_dir.c_str(), -1, nullptr, 0);
      if (wd_len > 0) {
        wdir.resize(static_cast<std::size_t>(wd_len));
        MultiByteToWideChar(CP_UTF8, 0, working_dir.c_str(), -1, wdir.data(), wd_len);
      }
    }
    HINSTANCE res = ShellExecuteW(
      nullptr,
      L"open",
      wcmd.c_str(),
      nullptr,
      wdir.empty() ? nullptr : wdir.c_str(),
      SW_SHOWNORMAL
    );
    return reinterpret_cast<intptr_t>(res) > 32;
#else
    (void) working_dir;
    const std::string bg = cmd + " >/dev/null 2>&1 &";
    return std::system(bg.c_str()) == 0;
#endif
  }

}  // namespace vibe::host_daemon
