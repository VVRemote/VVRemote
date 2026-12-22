#pragma once

#if defined(VIBE_HAS_DEAR_IMGUI)
#include "ui_messages.h"
#include <imgui.h>
#include <algorithm>
#include <array>
#include <cstdint>

namespace vibe::stage {
  // Sticky modifiers are local until a key is chosen. Dismissing the keyboard
  // cannot leave a key held remotely, even during a reconnect.
  class QuickKeys {
    std::array<bool,4> modifiers_ {};
    bool numbers_ = false;
    struct Key { const char *name; uint16_t vk; };
    static constexpr Key modifiers[] {{"Ctrl",0xa2},{"Alt",0xa4},{"Shift",0xa0},{"Win",0x15b}};
    inline static const Key main_keys[] {
      {"Esc",27},{"F1",112},{"F2",113},{"F3",114},{"F4",115},{"F5",116},{"F6",117},
      {"F7",118},{"F8",119},{"F9",120},{"F10",121},{"F11",122},{"F12",123},
      {"`",0xc0},{"1",49},{"2",50},{"3",51},{"4",52},{"5",53},{"6",54},{"7",55},
      {"8",56},{"9",57},{"0",48},{"-",0xbd},{"=",0xbb},{::vv::ui::backspace(),8},
      {"Tab",9},{"Q",81},{"W",87},{"E",69},{"R",82},{"T",84},{"Y",89},{"U",85},
      {"I",73},{"O",79},{"P",80},{"[",0xdb},{"]",0xdd},{"\\",0xdc},
      {"Caps",20},{"A",65},{"S",83},{"D",68},{"F",70},{"G",71},{"H",72},{"J",74},
      {"K",75},{"L",76},{";",0xba},{"'",0xde},{::vv::ui::enter(),13},
      {"Z",90},{"X",88},{"C",67},{"V",86},{"B",66},{"N",78},{"M",77},
      {",",0xbc},{".",0xbe},{"/",0xbf},{::vv::ui::space(),32},{::vv::ui::menu(),0x15d}
    };
    inline static const Key number_keys[] {
      {"PrtSc",0x12c},{"Scroll",145},{"Pause",0x213},{"Ins",0x12d},{"Home",0x124},
      {"PgUp",0x121},{"Del",0x12e},{"End",0x123},{"PgDn",0x122},
      {::vv::ui::left(),0x125},{::vv::ui::up(),0x126},{::vv::ui::down(),0x128},{::vv::ui::right(),0x127},
      {"Num",0x190},{"/",0x16f},{"*",106},{"-",109},{"7",103},{"8",104},{"9",105},{"+",107},
      {"4",100},{"5",101},{"6",102},{"1",97},{"2",98},{"3",99},{"0",96},{".",110},{::vv::ui::enter(),0x10d},
      {::vv::ui::rctrl(),0x1a3},{::vv::ui::ralt(),0x1a5},{::vv::ui::rshift(),0xa1},{::vv::ui::rwin(),0x15c}
    };
  public:
    template<class Send>
    void draw(Send send) {
      if (ImGui::Button(::vv::ui::keyboard())) {
        modifiers_.fill(false);
        ImGui::OpenPopup(::vv::ui::quick_keys());
      }
      ImGui::SetNextWindowSizeConstraints({0,0},{std::max(240.f,ImGui::GetIO().DisplaySize.x-32),
                                                 std::max(100.f,ImGui::GetIO().DisplaySize.y-32)});
      if (!ImGui::BeginPopup(::vv::ui::quick_keys())) return;
      ImGui::TextDisabled(::vv::ui::modifiers());
      for (int i=0;i<4;++i) {
        if (i) ImGui::SameLine();
        ImGui::Checkbox(modifiers[i].name,&modifiers_[i]);
      }
      if (ImGui::SmallButton(numbers_ ? ::vv::ui::main_keys() : ::vv::ui::numpad())) numbers_=!numbers_;
      ImGui::SameLine();
      if (ImGui::SmallButton(::vv::ui::clear_keys())) modifiers_.fill(false);
      ImGui::SameLine();
      if (ImGui::SmallButton(::vv::ui::close())) ImGui::CloseCurrentPopup();
      const float unit=ImGui::GetFontSize();
      const int cols=std::clamp(int((ImGui::GetIO().DisplaySize.x-60)/(unit*4.4f)),4,numbers_ ? 8:14);
      auto count=numbers_ ? std::size(number_keys) : std::size(main_keys);
      ImGui::BeginChild("##keys", {cols*unit*4.2f,std::min(16*unit,ImGui::GetIO().DisplaySize.y*.55f)});
      for (size_t i=0; i<count; ++i) {
        auto key=numbers_ ? number_keys[i] : main_keys[i];
        if (i%cols) ImGui::SameLine(0,unit*.15f);
        if (ImGui::Button(key.name,{unit*3.9f,unit*1.9f})) {
          for (int j=0;j<4;++j) if (modifiers_[j]) send(modifiers[j].vk,true);
          send(key.vk,true); send(key.vk,false);
          for (int j=3;j>=0;--j) if (modifiers_[j]) send(modifiers[j].vk,false);
          modifiers_.fill(false);
        }
      }
      ImGui::EndChild();
      ImGui::EndPopup();
    }
  };
}
#endif
