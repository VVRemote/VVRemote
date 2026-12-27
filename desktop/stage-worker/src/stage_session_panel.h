#pragma once
#if defined(VIBE_HAS_DEAR_IMGUI)
#include "stage_panel_widgets.h"
#include "stage_toolbar_hover.h"
#include "stage_quick_keys.h"
#include "stage_relay_consent.h"
#include "stage_controls.h"
#include <cstdio>
#include <initializer_list>

namespace vibe::stage {
  namespace panel {
    enum class Page { Controls, Network, Shortcuts };
    struct Changes { bool fullscreen = false, capture = false, theme = false, mute = false; };

    inline Bounds sheet_bounds(float w, float h, float unit) {
      const float pad = std::min({unit, w*.025f, h*.025f});
      const float width = std::min(34.f*unit, w-2*pad);
      const float height = std::min(47.f*unit, h-2*pad);
      return {w-pad-width,(h-height)*.5f,width,height};
    }

    struct Picture {
      uint32_t width = 0, height = 0, output_width = 0, output_height = 0;
      uint32_t decode_us = 0;
      bool compressed = false;
    };

    inline void image_details(const Picture &image, const char *decoder) {
      namespace ui = ::vv::ui;
      char value[64];
      if (image.width && image.height) {
        std::snprintf(value,sizeof(value),"%u × %u",image.width,image.height);
        metric(ui::session_stream(),value);
        std::snprintf(value,sizeof(value),"%u × %u",image.output_width,image.output_height);
        metric(ui::session_output(),value);
      }
      metric(ui::session_decode(),decoder);
      if (image.compressed) ImGui::TextWrapped("%s",ui::session_compressed());
      else if (image.width && image.height &&
          (image.output_width > image.width+1 || image.output_height > image.height+1))
        ImGui::TextWrapped("%s",ui::session_scaled());
    }

#if defined(VIBE_WITH_VSP_QUIC_FFI)
    inline void host_privacy(ImGuiStageHud &hud, StageControls &controls, VspStreamTransport &transport,
                             HudTelemetryModel &tm) {
      namespace ui = ::vv::ui;
      section(ui::session_protect());
      if (!controls.display_controls_available()) {
        ImGui::TextWrapped("%s",ui::privacy_unsupported());
        return;
      }
      bool screen=transport.remote_privacy_screen_enabled();
      if (ImGui::Checkbox(ui::privacy(), &screen)) {
        controls.save_privacy_screen(screen);
        tm.privacy_curtain_active=transport.remote_privacy_curtain_enabled();
        hud.update_telemetry(tm);
      }
      if (ImGui::IsItemHovered()) ImGui::SetTooltip("%s",ui::privacy_hint());
      next_checkbox(ui::curtain());
      const bool locked=transport.remote_privacy_screen_enabled();
      bool curtain=locked || transport.remote_privacy_curtain_enabled();
      ImGui::BeginDisabled(locked);
      if (ImGui::Checkbox(ui::curtain(), &curtain)) {
        controls.save_curtain(curtain);
        tm.privacy_curtain_active=transport.remote_privacy_curtain_enabled();
        hud.update_telemetry(tm);
      }
      ImGui::EndDisabled();
      if (ImGui::IsItemHovered(ImGuiHoveredFlags_AllowWhenDisabled))
        ImGui::SetTooltip("%s",locked ? ui::curtain_hint() : ui::curtain_short());
    }

    inline void stream_metrics(const StageControls &controls, const Picture &image, const HudTelemetryModel &tm) {
      namespace ui = ::vv::ui;
      char text[48];
      auto sample=[&](const char *label, double value, const char *format) {
        if (value >= 0) std::snprintf(text,sizeof(text),format,value);
        metric(label,value < 0 ? "—" : text);
      };
      const auto net=controls.network_sample();
      sample(ui::session_rtt(),net < 0 ? -1. : double(uint64_t(net)>>32)/1000., "%.2f ms");
      sample(ui::session_jitter(),net < 0 || uint32_t(net)==UINT32_MAX ? -1. : uint32_t(net)/1000., "%.2f ms");
      sample(ui::session_live_fps(),controls.presented_fps(), "%.1f FPS");
      sample(ui::session_target(),tm.fps_x100/100., "%.2f Hz");
      sample(ui::session_rate(),tm.bitrate_kbps/1000., "%.2f Mbps");
      sample(ui::session_decode(),image.decode_us ? image.decode_us/1000. : -1., "%.2f ms");
    }
#endif

    template<class Send>
    void chord(Send send, std::initializer_list<uint16_t> keys) {
      for (auto key : keys) send(key,true);
      for (auto it=keys.end();it!=keys.begin();) send(*--it,false);
    }
  }

  class StageSessionPanel {
    using Icon = panel::Icon;
    using Page = panel::Page;
    Page page_ = Page::Controls;
    panel::Bounds bounds_;
    panel::Bounds bar_;
    panel::ToolbarHover hover_;
    QuickKeys keys_;
    bool keep_open_ = false;
    bool confirm_exit_ = false;
    bool open_keys_ = false;

    static constexpr auto flags = ImGuiWindowFlags_NoDecoration | ImGuiWindowFlags_NoMove |
        ImGuiWindowFlags_NoSavedSettings | ImGuiWindowFlags_NoFocusOnAppearing;

    template<class Send>
    void shortcuts(ImGuiStageHud &hud, Send send) {
      namespace ui = ::vv::ui;
      ImGui::TextDisabled("%s",ui::session_shortcuts_hint());
      ImGui::Checkbox(ui::session_pin_keys(),&keep_open_);
      const float f = ImGui::GetFontSize();
      const int columns = ImGui::GetContentRegionAvail().x >= f*20 ? 2 : 1;
      if (!ImGui::BeginTable("##shortcuts",columns,ImGuiTableFlags_SizingStretchSame)) return;
      auto key = [&](const char *name, const char *combination, std::initializer_list<uint16_t> codes) {
        ImGui::TableNextColumn();
        ImGui::PushID(combination);
        const auto p = ImGui::GetCursorScreenPos();
        if (ImGui::Button("##send",{-1,3.65f*f})) {
          panel::chord(send,codes);
          if (!keep_open_) hud.set_expanded(false,false);
        }
        auto &dl=*ImGui::GetWindowDrawList();
        const float width = ImGui::GetItemRectSize().x;
        const float size = std::clamp((width-f)*f/std::max(1.f,ImGui::CalcTextSize(name).x),.72f*f,f);
        dl.AddText(ImGui::GetFont(),size,{p.x+f*.65f,p.y+f*.53f},ImGui::GetColorU32(ImGuiCol_Text),name);
        dl.AddText({p.x+f*.65f,p.y+f*2.04f},ImGui::GetColorU32(ImGuiCol_TextDisabled),combination);
        ImGui::PopID();
        ImGui::Dummy({0,.12f*f});
      };
      key(ui::session_desktop_view(),"Win + D",{0x15b,'D'});
      key(ui::session_tasks(),"Win + Tab",{0x15b,9});
      key(ui::session_switch(),"Alt + Tab",{0xa4,9});
      key(ui::session_explorer(),"Win + E",{0x15b,'E'});
      key(ui::session_copy(),"Ctrl + C",{0xa2,'C'});
      key(ui::session_paste(),"Ctrl + V",{0xa2,'V'});
      key(ui::session_undo(),"Ctrl + Z",{0xa2,'Z'});
      key(ui::session_select_all(),"Ctrl + A",{0xa2,'A'});
      key(ui::session_screenshot(),"Win + Shift + S",{0x15b,0xa0,'S'});
      key(ui::session_task_manager(),"Ctrl + Shift + Esc",{0xa2,0xa0,27});
      key(ui::refresh(),"F5",{116});
      key(ui::session_full(),"F11",{122});
      ImGui::EndTable();
    }

    template<class Send>
    void rail(ImGuiStageHud &hud, const VibeHudTheme &theme, bool compact,
              bool available, Send send, panel::Changes &change) {
      namespace ui = ::vv::ui;
      const float gap=ImGui::GetStyle().ItemSpacing.x;
      const float width=compact ? std::max(1.f,(ImGui::GetContentRegionAvail().x-6*gap)/7)
                                : ImGui::GetContentRegionAvail().x;
      int n=0;
      auto tool=[&](Icon icon,const char *label,bool selected=false) {
        if (compact && n++) ImGui::SameLine();
        return panel::tile(icon,label,width,theme,selected,compact,hud.theme_mode());
      };
      if (tool(Icon::Controls,ui::session_actions(),page_==Page::Controls)) page_=Page::Controls;
      if (tool(Icon::Signal,ui::session_network(),page_==Page::Network)) page_=Page::Network;
      if (tool(Icon::Keys,ui::session_shortcuts(),page_==Page::Shortcuts)) page_=Page::Shortcuts;
      if (!compact) ImGui::Separator();
      ImGui::BeginDisabled(!available);
      open_keys_=tool(Icon::Keyboard,ui::session_keyboard());
      if (tool(Icon::Desktop,ui::session_desktop())) {
        panel::chord(send,{0x15b,'D'});
        hud.set_expanded(false,false);
      }
      if (tool(Icon::Windows,ui::session_windows())) {
        panel::chord(send,{0x15b,9});
        hud.set_expanded(false,false);
      }
      ImGui::EndDisabled();
      if (!compact) ImGui::Separator();
      change.theme=draw_theme_menu(hud,tool(Icon::Theme,theme_label(hud.theme_mode())));
    }

  public:
    bool contains(int x, int y) const { return bounds_.contains(x,y); }
    bool toolbar_visible() const { return hover_.shown(); }
    bool capture_pointer(const SDL_Event &ev, const ImGuiStageHud &hud, int width,
                         bool allowed, bool remote_drag) {
      return hover_.handle(ev,bar_,width,hud.dpi_scale(),allowed,hud.is_expanded(),remote_drag);
    }
    void close(ImGuiStageHud &hud) {
      confirm_exit_=false;
      bounds_={};
      hud.set_expanded(false,false);
    }

    void toolbar(ImGuiStageHud &hud, const HudPassOutput &pass, panel::RouteBadge route,
                 uint32_t width, uint32_t height, bool fullscreen, panel::Changes &change, bool muted) {
      namespace ui = ::vv::ui;
      const auto &theme=pass.calibrated_theme;
      const float f=ImGui::GetFontSize();
      const float window=ImGui::GetIO().DisplaySize.x;
      ImGui::SetNextWindowPos({window*.5f,f*.45f},ImGuiCond_Always,{.5f,0});
      ImGui::PushStyleVar(ImGuiStyleVar_WindowPadding,{.5f*f,.28f*f});
      ImGui::PushStyleVar(ImGuiStyleVar_ItemSpacing,{.35f*f,.35f*f});
      if (ImGui::Begin("##stream_tools",nullptr,flags | ImGuiWindowFlags_AlwaysAutoResize)) {
        const auto at=ImGui::GetWindowPos(), size=ImGui::GetWindowSize();
        bar_={at.x,at.y,size.x,size.y};
        const bool wide=window>=30*f;
        if (panel::tile(Icon::Controls,ui::controls(),2.4f*f,theme,false,true)) {
          page_=Page::Controls;hud.set_expanded(true,false);
        }
        const float badge=route.width(window-(wide ? 23.f : 10.f)*f);
        if (wide && width && height) {
          char size_label[48];
          std::snprintf(size_label,sizeof(size_label),"%u × %u",width,height);
          const auto p=ImGui::GetItemRectMax();
          const auto label_size=ImGui::CalcTextSize(size_label);
          ImGui::SameLine();
          const auto start=ImGui::GetCursorScreenPos();
          if (ImGui::InvisibleButton("##resolution",{label_size.x+.6f*f,2.35f*f})) {
            page_=Page::Controls;hud.set_expanded(true,false);
          }
          auto *dl=ImGui::GetWindowDrawList();
          dl->AddText({start.x+.1f*f,p.y-1.675f*f},ImGui::GetColorU32(
              ImGui::IsItemHovered() ? ImGuiCol_CheckMark : ImGuiCol_Text),size_label);
          dl->AddLine({start.x+label_size.x+.6f*f,start.y+.58f*f},
                      {start.x+label_size.x+.6f*f,p.y-.58f*f},ImGui::GetColorU32(ImGuiCol_Separator));
        }
        if (wide) {
          ImGui::SameLine();
          if (panel::tile(Icon::Keys,ui::session_shortcuts(),2.4f*f,theme,false,true)) {
            page_=Page::Shortcuts;hud.set_expanded(true,false);
          }
#if defined(VIBE_WITH_VSP_QUIC_FFI)
          ImGui::SameLine();
          change.mute=panel::tile(muted ? Icon::Mute : Icon::Sound,
              muted ? ui::session_unmute() : ui::session_mute(),2.4f*f,theme,muted,true);
#else
          (void)muted;
#endif
        }
        if (badge>0.f) {
          ImGui::SameLine();
          if (route.draw(theme,badge)) {
            page_=Page::Network;hud.set_expanded(true,false);
          }
        }
        ImGui::SameLine();
        change.fullscreen=panel::tile(fullscreen ? Icon::Restore : Icon::Expand,
                           fullscreen ? ui::exit_fullscreen() : ui::fullscreen(),2.4f*f,theme,false,true);
        ImGui::SameLine();
        if (panel::tile(Icon::Disconnect,ui::disconnect(),2.4f*f,theme,false,true)) {
          page_=Page::Controls;
          confirm_exit_=true;
          hud.set_expanded(true,false);
        }
        if (pass.alert_badge_visible) ImGui::TextColored(to_imvec4(theme.tertiary),"%s",pass.alert_badge_text.c_str());
      }
      ImGui::End();
      ImGui::PopStyleVar(2);
    }

    template<class Send, class Content>
    panel::Changes draw(ImGuiStageHud &hud, panel::RouteBadge route, bool fullscreen, bool locked,
                        bool available, Send send, Content content, bool muted=false) {
      namespace ui = ::vv::ui;
      const auto theme=hud.calibrated_active_theme();
      panel::Changes change;
      const float f=ImGui::GetFontSize();
      const auto area=ImGui::GetIO().DisplaySize;
      bounds_=panel::sheet_bounds(area.x,area.y,f);
      const bool compact=bounds_.w < 29*f || bounds_.h < 36*f;
      ImGui::SetNextWindowPos({bounds_.x,bounds_.y});
      ImGui::SetNextWindowSize({bounds_.w,bounds_.h});
      ImGui::PushStyleVar(ImGuiStyleVar_WindowPadding,{.8f*f,.7f*f});
      ImGui::PushStyleVar(ImGuiStyleVar_ItemSpacing,{.45f*f,.5f*f});
      if (ImGui::Begin("##stream_panel",nullptr,flags)) {
        const auto heading=page_==Page::Controls?ui::session_actions():page_==Page::Network?ui::session_network():ui::session_shortcuts();
        const auto pos=ImGui::GetCursorScreenPos();
        auto *dl=ImGui::GetWindowDrawList();
        const ImU32 accent=ImGui::GetColorU32(to_imvec4(theme.primary));
        dl->AddLine({pos.x+.15f*f,pos.y+.67f*f},{pos.x+.7f*f,pos.y+1.72f*f},accent,.24f*f);
        dl->AddLine({pos.x+.7f*f,pos.y+1.72f*f},{pos.x+1.25f*f,pos.y+.67f*f},accent,.24f*f);
        dl->AddText({pos.x+1.95f*f,pos.y+.65f*f},
                    ImGui::GetColorU32(ImGuiCol_Text),heading);
        const float close_x=pos.x+ImGui::GetContentRegionAvail().x-2.35f*f;
        const float right=close_x-.45f*f;
        const float badge=route.width(right-pos.x-2.6f*f-ImGui::CalcTextSize(heading).x);
        if (badge>0.f) {
          ImGui::SetCursorScreenPos({right-badge,pos.y});
          if (route.draw(theme,badge)) page_=Page::Network;
          ImGui::SameLine();
        }
        ImGui::SetCursorScreenPos({close_x,pos.y});
        if (panel::tile(Icon::Close,ui::session_close_hint(),2.35f*f,theme,false,true)) close(hud);
        ImGui::Separator();
        if (compact) rail(hud,theme,true,available,send,change);
        const float rail_w=5.5f*f;
        const float body_w=ImGui::GetContentRegionAvail().x-(compact ? 0 : rail_w+ImGui::GetStyle().ItemSpacing.x);
        if (!compact) {
          const auto start=ImGui::GetCursorScreenPos();
          ImGui::SetCursorScreenPos({start.x+body_w+ImGui::GetStyle().ItemSpacing.x,start.y});
          if (ImGui::BeginChild("##rail",{rail_w,0},ImGuiChildFlags_None))
            rail(hud,theme,false,available,send,change);
          ImGui::EndChild();
          ImGui::SetCursorScreenPos(start);
        }
        ImGui::PushID(int(page_));
        if (ImGui::BeginChild("##page",{std::max(1.f,body_w),0},ImGuiChildFlags_AlwaysUseWindowPadding)) {
          if (page_==Page::Controls) {
            const float gap=ImGui::GetStyle().ItemSpacing.x;
            const bool two_rows=ImGui::GetContentRegionAvail().x<19*f;
#if defined(VIBE_WITH_VSP_QUIC_FFI)
            const int cols=two_rows ? 2 : 4;
#else
            const int cols=3;
            (void)muted;
#endif
            const float w=std::max(1.f,(ImGui::GetContentRegionAvail().x-(cols-1)*gap)/cols);
            change.fullscreen=panel::tile(fullscreen?Icon::Restore:Icon::Expand,
                fullscreen?ui::session_restore():ui::session_full(),w,theme,fullscreen);
            ImGui::SameLine();
            change.capture=panel::tile(locked?Icon::Unlock:Icon::Mouse,
                locked?ui::session_unlock():ui::session_lock(),w,theme,locked);
#if defined(VIBE_WITH_VSP_QUIC_FFI)
            if (!two_rows) ImGui::SameLine();
            change.mute=panel::tile(muted?Icon::Mute:Icon::Sound,
                muted?ui::session_unmute():ui::session_mute(),w,theme,muted);
#endif
            ImGui::SameLine();
            if (panel::tile(Icon::Disconnect,ui::disconnect(),w,theme)) confirm_exit_=true;
            if (confirm_exit_) {
              if (ImGui::IsWindowAppearing()) ImGui::SetScrollHereY(.5f);
              if (ImGui::Button(ui::cancel())) confirm_exit_=false;
              ImGui::SameLine();
              if (ImGui::Button(ui::disconnect())) (void)hud.handle_hotkey(true,true,true,'Q');
            }
          } else confirm_exit_=false;
          ImGui::BeginDisabled(!available);
          if (page_==Page::Shortcuts) shortcuts(hud,send);
          content(page_);
          ImGui::EndDisabled();
        }
        ImGui::EndChild();
        ImGui::PopID();
        ImGui::BeginDisabled(!available);
        keys_.draw(send,open_keys_);
        ImGui::EndDisabled();
        open_keys_=false;
      }
      ImGui::End();
      ImGui::PopStyleVar(2);
      return change;
    }
  };
}
#endif
