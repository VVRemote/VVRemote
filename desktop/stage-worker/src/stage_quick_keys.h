#pragma once

#if defined(VIBE_HAS_DEAR_IMGUI)
  #include "ui_messages.h"

  #include <algorithm>
  #include <array>
  #include <cstdint>
  #include <imgui.h>
  #include <string>

namespace vibe::stage {
  // Sticky modifiers are local until a key is chosen. Dismissing the keyboard
  // cannot leave a key held remotely, even during a reconnect.
  class QuickKeys {
    std::array<bool, 4> modifiers_ {};
    bool numbers_ = false;

    struct Key {
      const char *literal;
      const char *(*localized)() noexcept;
      uint16_t vk;

      const char *label() const noexcept {
        return localized ? localized() : literal;
      }
    };

    static constexpr Key modifiers[] {
      {"Ctrl", nullptr, 0xa2},
      {"Alt", nullptr, 0xa4},
      {"Shift", nullptr, 0xa0},
      {"Win", nullptr, 0x15b}
    };
    static constexpr Key main_keys[] {
      {"Esc", nullptr, 27},
      {"F1", nullptr, 112},
      {"F2", nullptr, 113},
      {"F3", nullptr, 114},
      {"F4", nullptr, 115},
      {"F5", nullptr, 116},
      {"F6", nullptr, 117},
      {"F7", nullptr, 118},
      {"F8", nullptr, 119},
      {"F9", nullptr, 120},
      {"F10", nullptr, 121},
      {"F11", nullptr, 122},
      {"F12", nullptr, 123},
      {"`", nullptr, 0xc0},
      {"1", nullptr, 49},
      {"2", nullptr, 50},
      {"3", nullptr, 51},
      {"4", nullptr, 52},
      {"5", nullptr, 53},
      {"6", nullptr, 54},
      {"7", nullptr, 55},
      {"8", nullptr, 56},
      {"9", nullptr, 57},
      {"0", nullptr, 48},
      {"-", nullptr, 0xbd},
      {"=", nullptr, 0xbb},
      {nullptr, &::vv::ui::backspace, 8},
      {"Tab", nullptr, 9},
      {"Q", nullptr, 81},
      {"W", nullptr, 87},
      {"E", nullptr, 69},
      {"R", nullptr, 82},
      {"T", nullptr, 84},
      {"Y", nullptr, 89},
      {"U", nullptr, 85},
      {"I", nullptr, 73},
      {"O", nullptr, 79},
      {"P", nullptr, 80},
      {"[", nullptr, 0xdb},
      {"]", nullptr, 0xdd},
      {"\\", nullptr, 0xdc},
      {"Caps", nullptr, 20},
      {"A", nullptr, 65},
      {"S", nullptr, 83},
      {"D", nullptr, 68},
      {"F", nullptr, 70},
      {"G", nullptr, 71},
      {"H", nullptr, 72},
      {"J", nullptr, 74},
      {"K", nullptr, 75},
      {"L", nullptr, 76},
      {";", nullptr, 0xba},
      {"'", nullptr, 0xde},
      {nullptr, &::vv::ui::enter, 13},
      {"Z", nullptr, 90},
      {"X", nullptr, 88},
      {"C", nullptr, 67},
      {"V", nullptr, 86},
      {"B", nullptr, 66},
      {"N", nullptr, 78},
      {"M", nullptr, 77},
      {",", nullptr, 0xbc},
      {".", nullptr, 0xbe},
      {"/", nullptr, 0xbf},
      {nullptr, &::vv::ui::space, 32},
      {nullptr, &::vv::ui::menu, 0x15d}
    };
    static constexpr Key number_keys[] {
      {"PrtSc", nullptr, 0x12c},
      {"Scroll", nullptr, 145},
      {"Pause", nullptr, 0x213},
      {"Ins", nullptr, 0x12d},
      {"Home", nullptr, 0x124},
      {"PgUp", nullptr, 0x121},
      {"Del", nullptr, 0x12e},
      {"End", nullptr, 0x123},
      {"PgDn", nullptr, 0x122},
      {nullptr, &::vv::ui::left, 0x125},
      {nullptr, &::vv::ui::up, 0x126},
      {nullptr, &::vv::ui::down, 0x128},
      {nullptr, &::vv::ui::right, 0x127},
      {"Num", nullptr, 0x190},
      {"/", nullptr, 0x16f},
      {"*", nullptr, 106},
      {"-", nullptr, 109},
      {"7", nullptr, 103},
      {"8", nullptr, 104},
      {"9", nullptr, 105},
      {"+", nullptr, 107},
      {"4", nullptr, 100},
      {"5", nullptr, 101},
      {"6", nullptr, 102},
      {"1", nullptr, 97},
      {"2", nullptr, 98},
      {"3", nullptr, 99},
      {"0", nullptr, 96},
      {".", nullptr, 110},
      {nullptr, &::vv::ui::enter, 0x10d},
      {nullptr, &::vv::ui::rctrl, 0x1a3},
      {nullptr, &::vv::ui::ralt, 0x1a5},
      {nullptr, &::vv::ui::rshift, 0xa1},
      {nullptr, &::vv::ui::rwin, 0x15c}
    };

  public:
    template<class Send>
    void draw(Send send, bool open_keyboard) {
      if (open_keyboard) {
        modifiers_.fill(false);
        ImGui::OpenPopup("###quick_keys");
      }
      ImGui::SetNextWindowSizeConstraints({0, 0}, {std::max(240.f, ImGui::GetIO().DisplaySize.x - 32), std::max(100.f, ImGui::GetIO().DisplaySize.y - 32)});
      const std::string popup_title = std::string(::vv::ui::quick_keys()) + "###quick_keys";
      if (!ImGui::BeginPopup(popup_title.c_str())) {
        return;
      }
      ImGui::TextDisabled(::vv::ui::modifiers());
      for (int i = 0; i < 4; ++i) {
        if (i) {
          ImGui::SameLine();
        }
        ImGui::Checkbox(modifiers[i].label(), &modifiers_[i]);
      }
      if (ImGui::SmallButton(numbers_ ? ::vv::ui::main_keys() : ::vv::ui::numpad())) {
        numbers_ = !numbers_;
      }
      ImGui::SameLine();
      if (ImGui::SmallButton(::vv::ui::clear_keys())) {
        modifiers_.fill(false);
      }
      ImGui::SameLine();
      if (ImGui::SmallButton(::vv::ui::close())) {
        ImGui::CloseCurrentPopup();
      }
      const float unit = ImGui::GetFontSize();
      const int cols = std::clamp(int((ImGui::GetIO().DisplaySize.x - 60) / (unit * 4.4f)), 4, numbers_ ? 8 : 14);
      auto count = numbers_ ? std::size(number_keys) : std::size(main_keys);
      ImGui::BeginChild("##keys", {cols * unit * 4.2f, std::min(16 * unit, ImGui::GetIO().DisplaySize.y * .55f)});
      for (size_t i = 0; i < count; ++i) {
        auto key = numbers_ ? number_keys[i] : main_keys[i];
        if (i % cols) {
          ImGui::SameLine(0, unit * .15f);
        }
        ImGui::PushID(static_cast<int>(i));
        if (ImGui::Button(key.label(), {unit * 3.9f, unit * 1.9f})) {
          for (int j = 0; j < 4; ++j) {
            if (modifiers_[j]) {
              send(modifiers[j].vk, true);
            }
          }
          send(key.vk, true);
          send(key.vk, false);
          for (int j = 3; j >= 0; --j) {
            if (modifiers_[j]) {
              send(modifiers[j].vk, false);
            }
          }
          modifiers_.fill(false);
        }
        ImGui::PopID();
      }
      ImGui::EndChild();
      ImGui::EndPopup();
    }
  };
}  // namespace vibe::stage
#endif
