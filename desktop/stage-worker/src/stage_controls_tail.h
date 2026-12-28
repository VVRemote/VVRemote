void StageControls::transfer_options() {
  const float width = (ImGui::GetContentRegionAvail().x - ImGui::GetStyle().ItemSpacing.x) * .5f;
  ImGui::BeginDisabled(!client_ || picker_.busy());
  if (ImGui::Button(::vv::ui::send_files(), {width, 0})) {
    ImGui::OpenPopup("##pick_upload");
  }
  if (ImGui::BeginPopup("##pick_upload")) {
    if (ImGui::Selectable(::vv::ui::choose_files()) && !picker_.open(false)) {
      notice_ = ::vv::ui::send_failed();
    }
    if (ImGui::Selectable(::vv::ui::choose_folder()) && !picker_.open(true)) {
      notice_ = ::vv::ui::send_failed();
    }
    ImGui::EndPopup();
  }
  ImGui::EndDisabled();
  ImGui::SameLine();
  remote_files_.show(client_, prefs_.download_dir, width);
  if (panel::toggle(::vv::ui::drag_drop(), &prefs_.file_drop)) {
    publish({{"dragDropTransfer", prefs_.file_drop}});
  }
  if (prefs_.file_drop) {
    panel::hint(::vv::ui::drop_hint());
  }
#if defined(_WIN32) || defined(__APPLE__) || defined(VIBE_HAS_XCB_CLIPBOARD)
  bool active = clipboard_.enabled();
  if (panel::toggle(::vv::ui::clipboard(), &active)) {
    clipboard_pending_ = active;
    clipboard_.enable(active);
    if (!active) {
      publish({{"autoSyncClipboard", false}});
    }
  }
  if (ImGui::Button(::vv::ui::send_text())) {
    clipboard_.transfer(true);
  }
  next_control(::vv::ui::get_text());
  if (ImGui::Button(::vv::ui::get_text())) {
    clipboard_.transfer(false);
  }
  switch (clipboard_.result()) {
    case 1:
      ImGui::TextDisabled(::vv::ui::text_sent());
      break;
    case 2:
      ImGui::TextDisabled(::vv::ui::text_copied());
      break;
    case -1:
      ImGui::TextDisabled(::vv::ui::subscribe_failed());
      break;
    case -2:
      ImGui::TextDisabled(::vv::ui::clipboard_empty());
      break;
  }
#elif !defined(__linux__)
  // Linux requires the XCB metadata checks even for an explicit transfer.
  if (ImGui::Button(::vv::ui::send_clipboard())) {
    if (auto *text = SDL_GetClipboardText()) {
      if (*text) {
        (void) clipboard_.send_text_async(text);
      }
      SDL_free(text);
    }
  }
#endif
}

void StageControls::draw_notice() const {
  if (!notice_.empty()) {
    ImGui::TextWrapped("%s", notice_.c_str());
  }
}

void StageControls::video_controls(HudTelemetryModel &tm, uint32_t w, uint32_t h, const std::function<void()> &applied) {
  const int tier = route_cost_to_tier(route_);
  const char *res_field = tier == kRouteTierRelay ? "relayResolution" : (tier == kRouteTierP2p ? "p2pResolution" : "resolution");
  const char *fps_field = tier == kRouteTierRelay ? "relayFps" : (tier == kRouteTierP2p ? "p2pFps" : "fps");
  const char *br_field = tier == kRouteTierRelay ? "relayBitrateKbps" : (tier == kRouteTierP2p ? "p2pBitrateKbps" : "bitrateKbps");
  const unsigned hw = (host_mode_ >> 32) & 65535, hh = (host_mode_ >> 16) & 65535, rate = host_mode_ & 65535;
  auto resolve_res_dims = [&](const std::string &choice, uint32_t &out_w, uint32_t &out_h) -> bool {
    const std::string &eff = (choice.empty() || choice == "lan") ? prefs_.resolution : choice;
    if (eff == "host") {
      out_w = hw;
      out_h = hh;
    } else if (eff == "native") {
      out_w = w;
      out_h = h;
    } else if (!parse_w_x_h(eff, out_w, out_h)) {
      return false;
    }
    return out_w >= 320 && out_w <= 4096 && out_h >= 240 && out_h <= 4096;
  };
  auto resolve_fps_x100 = [&](int choice) -> uint32_t {
    const int eff = choice < 0 ? prefs_.lan_fps : choice;
    if (eff == 0) {
      return (rate >= 1500 && rate <= 24000) ? rate : tm.fps_x100;
    }
    return static_cast<uint32_t>(std::clamp(eff * 100, 1500, 24000));
  };
  auto change = [&](uint32_t width, uint32_t height, uint32_t fps, uint32_t kbps, const nlohmann::json &patch) {
    if (transport_.reconfigure_live_video(width, height, fps, kbps, tm.hdr10_active) != 0) {
      bitrate_ = int(tm.bitrate_kbps);
      notice_ = ::vv::ui::change_rejected();
      return false;
    }
    if (tm.width != width || tm.height != height) {
      output_changed();
    }
    tm.width = width;
    tm.height = height;
    tm.fps_x100 = fps;
    tm.bitrate_kbps = kbps;
    bitrate_ = int(kbps);
    publish(patch);
    notice_.clear();
    applied();
    return true;
  };

  ImGui::BeginDisabled(experiments_busy());
  const std::string &cur_res_raw = prefs_.raw_resolution_for_tier(tier);
  std::string res_preview = (tier != kRouteTierLan && (cur_res_raw.empty() || cur_res_raw == "lan")) ? ::vv::ui::follow_lan() : (cur_res_raw == "host" ? ::vv::ui::follow_host() : (cur_res_raw == "native" ? ::vv::ui::local() : std::to_string(tm.width) + "Ã—" + std::to_string(tm.height)));
  const auto field_w = std::min(ImGui::GetContentRegionAvail().x * .57f, 14.f * ImGui::GetFontSize());
  auto set_res_choice = [&](const char *key, uint32_t width, uint32_t height) {
    if (!change(width & ~1U, height & ~1U, tm.fps_x100, tm.bitrate_kbps, {{res_field, key}})) {
      return;
    }
    if (tier == kRouteTierRelay) {
      prefs_.relay_resolution = key;
    } else if (tier == kRouteTierP2p) {
      prefs_.p2p_resolution = key;
    } else {
      prefs_.resolution = key;
    }
  };
  // Existing profiles may have an intentional fixed resolution. Let the user
  // opt in for this device/route without rewriting the global preference.
  if (w >= 320 && h >= 240 && w <= 4096 && h <= 4096 && (tm.width != w || tm.height != h)) {
    char match[112];
    std::snprintf(match, sizeof(match), "%s Â· %u Ã— %u", ::vv::ui::match_local(), w, h);
    const auto label = ImGui::CalcTextSize(match).x + ImGui::GetStyle().FramePadding.x * 2.f <= ImGui::GetContentRegionAvail().x ? match : ::vv::ui::match_local();
    if (ImGui::Button(label, {-1, 0})) {
      set_res_choice("native", w, h);
    }
  }
  const auto area = ImGui::GetIO().DisplaySize;
  ImGui::SetNextWindowSizeConstraints({std::min(area.x * .91f, panel::dp(360)), 0}, {area.x * .94f, area.y * .86f});
  if (!ImGui::BeginPopup("##stream_edit")) {
    ImGui::EndDisabled();
    return;
  }
  ImGui::TextUnformatted(::vv::ui::session_profile());
  ImGui::Separator();
  ImGui::SetNextItemWidth(field_w);
  if (ImGui::BeginCombo(::vv::ui::resolution(), res_preview.c_str())) {
    if (tier != kRouteTierLan) {
      uint32_t lw = tm.width, lh = tm.height;
      const bool lan_ok = resolve_res_dims("lan", lw, lh);
      if (lan_ok && ImGui::Selectable(::vv::ui::follow_lan(), cur_res_raw.empty() || cur_res_raw == "lan")) {
        set_res_choice("lan", lw, lh);
      }
    }
    auto size = [&](const char *label, const char *key, uint32_t width, uint32_t height) {
      if (width < 320 || width > 4096 || height < 240 || height > 4096) {
        return;
      }
      if (ImGui::Selectable(label, cur_res_raw == key)) {
        set_res_choice(key, width, height);
      }
    };
    size(::vv::ui::follow_host(), "host", hw, hh);
    size(::vv::ui::match_local(), "native", w, h);
    size("1280 Ã— 720", "1280x720", 1280, 720);
    size("1920 Ã— 1080", "1920x1080", 1920, 1080);
    size("2560 Ã— 1440", "2560x1440", 2560, 1440);
    size("3840 Ã— 2160", "3840x2160", 3840, 2160);
    ImGui::EndCombo();
  }

  ImGui::SetNextItemWidth(field_w);
  const int cur_fps_raw = prefs_.raw_fps_for_tier(tier);
  std::string fps_preview = (tier != kRouteTierLan && cur_fps_raw < 0) ? ::vv::ui::follow_lan() : (cur_fps_raw == 0 ? ::vv::ui::follow_host() : std::to_string(tm.fps_x100 / 100) + " Hz");
  if (ImGui::BeginCombo(::vv::ui::fps(), fps_preview.c_str())) {
    if (tier != kRouteTierLan) {
      if (ImGui::Selectable(::vv::ui::follow_lan(), cur_fps_raw < 0)) {
        const uint32_t lfps = resolve_fps_x100(-1);
        if (change(tm.width, tm.height, lfps, tm.bitrate_kbps, {{fps_field, -1}})) {
          if (tier == kRouteTierRelay) {
            prefs_.relay_fps = -1;
          } else {
            prefs_.p2p_fps = -1;
          }
        }
      }
    }
    for (int hz : {0, 30, 60, 90, 120, 144, 165, 240}) {
      if (!hz && (rate < 1500 || rate > 24000)) {
        continue;
      }
      const std::string lbl = hz ? (std::to_string(hz) + " Hz") : std::string(::vv::ui::follow_host());
      if (ImGui::Selectable(lbl.c_str(), cur_fps_raw == hz)) {
        const uint32_t tfps = hz ? static_cast<uint32_t>(hz * 100) : rate;
        if (change(tm.width, tm.height, tfps, tm.bitrate_kbps, {{fps_field, hz}})) {
          if (tier == kRouteTierRelay) {
            prefs_.relay_fps = hz;
          } else if (tier == kRouteTierP2p) {
            prefs_.p2p_fps = hz;
          } else {
            prefs_.lan_fps = hz;
            prefs_.follow_rate = !hz;
          }
        }
      }
    }
    ImGui::EndCombo();
  }

  const int cur_br_raw = prefs_.raw_bitrate_for_tier(tier);
  const bool has_tier_br = (tier != kRouteTierLan && cur_br_raw >= 1500);
  const char *br_label = tier == kRouteTierLan ? ::vv::ui::bitrate() : (has_tier_br ? (tier == kRouteTierRelay ? ::vv::ui::bitrate_relay() : ::vv::ui::bitrate_p2p()) : ::vv::ui::bitrate_lan_shared());
  ImGui::TextWrapped("%s", br_label);
  ImGui::SetNextItemWidth(field_w);
  float mbps = bitrate_ / 1000.f;
  ImGui::InputFloat("##tier_bitrate", &mbps, 1, 10, "%.2f");
  bool enter = ImGui::IsItemFocused() && ImGui::IsKeyPressed(ImGuiKey_Enter);
  if (std::isfinite(mbps)) {
    bitrate_ = int(std::lround(std::clamp(mbps, 1.5f, 250.f) * 1000.f));
  }
  next_control(::vv::ui::apply_bitrate());
  const bool should_apply_br = (ImGui::Button(::vv::ui::apply_bitrate()) || enter) && (int(tm.bitrate_kbps) != bitrate_ || (tier != kRouteTierLan && !has_tier_br));
  if (should_apply_br && change(tm.width, tm.height, tm.fps_x100, uint32_t(bitrate_), {{br_field, bitrate_}})) {
    if (tier == kRouteTierRelay) {
      prefs_.relay_bitrate_kbps = bitrate_;
    } else if (tier == kRouteTierP2p) {
      prefs_.p2p_bitrate_kbps = bitrate_;
    } else {
      prefs_.lan_bitrate_kbps = bitrate_;
    }
  }
  if (tier != kRouteTierLan && has_tier_br) {
    char follow_btn[64] {};
    std::snprintf(follow_btn, sizeof(follow_btn), ::vv::ui::follow_lan_bitrate(), std::max(1, prefs_.lan_bitrate_kbps / 1000));
    next_control(follow_btn);
    if (ImGui::Button(follow_btn) &&
        change(tm.width, tm.height, tm.fps_x100, uint32_t(prefs_.lan_bitrate_kbps), {{br_field, 0}})) {
      if (tier == kRouteTierRelay) {
        prefs_.relay_bitrate_kbps = 0;
      } else {
        prefs_.p2p_bitrate_kbps = 0;
      }
    }
  }
  if (ImGui::Button(::vv::ui::close(), {-1, 0})) {
    ImGui::CloseCurrentPopup();
  }
  ImGui::EndPopup();
  ImGui::EndDisabled();
}
