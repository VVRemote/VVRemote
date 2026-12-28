#pragma once
#if defined(VIBE_HAS_DEAR_IMGUI)
#include "stage_panel_widgets.h"
#include "stage_sidebar_widgets.h"
#include "stage_toolbar_hover.h"
#include "stage_quick_keys.h"
#include "stage_relay_consent.h"
#include "stage_controls.h"
#include "stage_viewport.h"
#include <cstdio>
#include <initializer_list>

namespace vibe::stage {
  namespace panel {
    enum class Page { Controls, Network, Shortcuts };
    struct Changes {
      bool fullscreen = false, capture = false, theme = false, mute = false, viewport = false;
      bool screenshot = false, record = false;
    };

    struct CaptureActions {
      bool requested = false, recording = false;
      const char *screenshot_disabled = nullptr, *record_disabled = nullptr;
      bool with_audio = true;
      bool waiting_for_video = false;
    };

    inline void capture_buttons(const VibeHudTheme &theme, const CaptureActions &state,
                                bool toolbar, Changes &change) {
      namespace ui = ::vv::ui;
      const char *record_label = state.recording ? ui::session_record_stop() :
                                 state.requested ? ui::session_record_cancel() : ui::session_record_start();
      const auto &style = ImGui::GetStyle();
      const float half = (ImGui::GetContentRegionAvail().x - style.ItemSpacing.x) * .5f;
      const bool single_row = toolbar || half >= 2 * style.FramePadding.x +
        std::max(ImGui::CalcTextSize(ui::session_local_screenshot()).x, ImGui::CalcTextSize(record_label).x);
      const auto button = [&](Icon icon, const char *text, const char *disabled, bool active = false) {
        ImGui::BeginDisabled(disabled != nullptr);
        const bool pressed = toolbar ? tile(icon, text, 2.4f * ImGui::GetFontSize(), theme, active, true)
                                    : ImGui::Button(text, {single_row ? half : -1.f, 0});
        ImGui::EndDisabled();
        if (disabled && ImGui::IsItemHovered(ImGuiHoveredFlags_AllowWhenDisabled))
          ImGui::SetTooltip("%s", disabled);
        return pressed;
      };
      change.screenshot = button(Icon::Screenshot, ui::session_local_screenshot(), state.screenshot_disabled);
      if (single_row) ImGui::SameLine();
      change.record = button(Icon::Record, record_label, state.record_disabled, state.requested);
      if (!toolbar) {
        if (state.screenshot_disabled) hint(state.screenshot_disabled);
        if (state.record_disabled) {
          if (!state.waiting_for_video) hint(state.record_disabled);
        } else {
          hint(ui::session_record_source());
          hint(state.with_audio ? ui::session_record_audio() : ui::session_record_silent());
        }
      }
    }

    inline Bounds sheet_bounds(float w, float h, float scale) {
      const float budget=std::min(w,std::max(264.f*scale,std::round(w*.86f)));
      const float width=std::min(378.f*scale,budget);
      return {w-width,0,width,h};
    }

    enum class Chroma { Unknown, Yuv420, Yuv444 };

    struct Picture {
      uint32_t width = 0, height = 0, output_width = 0, output_height = 0;
      uint32_t decode_us = 0;
      bool compressed = false;
      Chroma chroma = Chroma::Unknown;

      const char *chroma_label() const {
        if (chroma == Chroma::Unknown) return "—";
        return chroma == Chroma::Yuv444 ? "4:4:4" : "4:2:0";
      }

      const char *chroma_hint(bool requested) const {
        if (chroma == Chroma::Yuv444) return ::vv::ui::session_chroma_experiments();
        if (chroma == Chroma::Yuv420 && requested) return ::vv::ui::session_chroma_fallback();
        return nullptr;
      }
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
      metric(ui::session_chroma(),image.chroma_label());
      if (image.compressed) ImGui::TextWrapped("%s",ui::session_compressed());
      else if (image.width && image.height &&
          (image.output_width > image.width+1 || image.output_height > image.height+1))
        ImGui::TextWrapped("%s",ui::session_scaled());
    }

#if defined(VIBE_WITH_VSP_QUIC_FFI)
    inline void host_privacy(ImGuiStageHud &hud, StageControls &controls, VspStreamTransport &transport,
                             HudTelemetryModel &tm) {
      namespace ui = ::vv::ui;
      if (!controls.display_controls_available()) {
        ImGui::TextWrapped("%s",ui::privacy_unsupported());
        return;
      }
      bool screen=transport.remote_privacy_screen_enabled();
      if (toggle(ui::privacy(), &screen)) {
        controls.save_privacy_screen(screen);
        tm.privacy_curtain_active=transport.remote_privacy_curtain_enabled();
        hud.update_telemetry(tm);
      }
      if (ImGui::IsItemHovered()) ImGui::SetTooltip("%s",ui::privacy_hint());
      const bool locked=transport.remote_privacy_screen_enabled();
      bool curtain=locked || transport.remote_privacy_curtain_enabled();
      ImGui::BeginDisabled(locked);
      if (toggle(ui::curtain(), &curtain)) {
        controls.save_curtain(curtain);
        tm.privacy_curtain_active=transport.remote_privacy_curtain_enabled();
        hud.update_telemetry(tm);
      }
      ImGui::EndDisabled();
      if (ImGui::IsItemHovered(ImGuiHoveredFlags_AllowWhenDisabled))
        ImGui::SetTooltip("%s",locked ? ui::curtain_hint() : ui::curtain_short());
      const uint64_t report = vibe_client_host_display_mode(transport.raw_client_handle());
      const bool requested = report & VSP_HOST_CURTAIN_REQUESTED, visible = report & VSP_HOST_CURTAIN_VISIBLE;
      if (!(report & VSP_HOST_CURTAIN_REPORTED)) ImGui::TextWrapped("%s", ui::curtain_unknown());
      else if (!visible && (locked || requested || controls.base_curtain()))
        ImGui::TextWrapped("%s", ui::curtain_not_visible());
      else if (visible && !requested) ImGui::TextWrapped("%s", ui::curtain_visible());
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

    inline bool control_page(ImGuiStageHud &hud,StageControls &controls,VspStreamTransport &transport,
                             HudTelemetryModel &tm,const Picture &picture,DisplayPixels monitor,
                             bool locked,const std::function<void()> &applied) {
      namespace ui=::vv::ui;
      card("##profile",[&] {
        if (action_heading(ui::session_profile(),ui::session_adjust(),!controls.experiments_busy()))
          ImGui::OpenPopup("##stream_edit");
        char value[64];
        std::snprintf(value,sizeof(value),"%u × %u",tm.width,tm.height);
        metric(ui::resolution(),value);
        std::snprintf(value,sizeof(value),"%g Hz",tm.fps_x100/100.);
        metric(ui::fps(),value);
        std::snprintf(value,sizeof(value),"%g Mbps",tm.bitrate_kbps/1000.);
        metric(ui::session_rate_short(),value);
        if (picture.compressed) hint(ui::session_compressed());
        controls.video_controls(tm,monitor.width,monitor.height,applied);
      });
      controls.scale_menu();
      card("##session",[&] {
        host_privacy(hud,controls,transport,tm);
        ImGui::Separator();
        controls.audio_menu();
      });
      section(ui::input_display());
      bool capture=false;
      card("##input",[&] { capture=controls.input_options(locked); });
      section(ui::session_transfer());
      card("##files",[&] { controls.transfer_options(); });
      return capture;
    }

    inline void network_page(StageControls &controls, VspStreamTransport &transport,
                             StageRelayConsent &choice, const Picture &picture,
                             const HudTelemetryModel &tm, const char *decoder) {
      card("##data",[&] {
        stream_metrics(controls,picture,tm);
        ImGui::Separator();
        image_details(picture,decoder);
        if (const auto *note = picture.chroma_hint(controls.preferences().wants_yuv444(tm.hdr10_active)))
          hint(note);
      });
      card("##diagnostics",[&] {
        controls.network_options();
        choice.draw_setting(transport,controls.preferences().effective_bitrate_for_tier(kRouteTierRelay));
        ImGui::Separator();
        controls.advanced();
      });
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
      panel::card("##pin",[&] { panel::toggle(ui::session_pin_keys(),&keep_open_); });
      panel::section(ui::session_hotkeys());
      const float f = ImGui::GetFontSize();
      const int columns = ImGui::GetContentRegionAvail().x >= f*16 ? 2 : 1;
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
        return panel::tile(icon,label,width,theme,selected,compact,hud.theme_mode(),true);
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
    panel::Bounds toolbar_bounds() const { return bar_; }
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
                 uint32_t width, uint32_t height, bool fullscreen, panel::Changes &change,
                 bool muted, panel::CaptureActions capture = {}) {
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
        const float badge=route.width(window-(wide ? 29.f : 10.f)*f);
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
          ImGui::SameLine();
          panel::capture_buttons(theme,capture,true,change);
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
                        bool available, Send send, Content content, bool muted=false, ViewportState *view=nullptr,
                        panel::CaptureActions capture={}) {
      namespace ui = ::vv::ui;
      const auto theme=hud.calibrated_active_theme();
      panel::Changes change;
      const float f=ImGui::GetFontSize();
      const auto area=ImGui::GetIO().DisplaySize;
      bounds_=panel::sheet_bounds(area.x,area.y,hud.dpi_scale());
      const bool compact=bounds_.w<panel::dp(263) || area.y<panel::dp(335);
      const float rail_w=compact ? 0.f : panel::dp(64);
      const float body_w=bounds_.w-rail_w;
      const bool dark=hud.resolved_theme()==HudThemeMode::Dark;
      auto *background=ImGui::GetBackgroundDrawList();
      background->AddRectFilled({0,0},{bounds_.x,area.y},dark?IM_COL32(3,6,12,84):IM_COL32(0,0,0,64));
      ImGui::SetNextWindowPos({bounds_.x,0});
      ImGui::SetNextWindowSize({bounds_.w,area.y});
      ImGui::PushStyleVar(ImGuiStyleVar_WindowPadding,{0,0});
      ImGui::PushStyleVar(ImGuiStyleVar_WindowRounding,0);
      ImGui::PushStyleVar(ImGuiStyleVar_WindowBorderSize,0);
      ImGui::PushStyleVar(ImGuiStyleVar_FrameBorderSize,1);
      ImGui::PushStyleVar(ImGuiStyleVar_FramePadding,{panel::dp(7),panel::dp(5)});
      ImGui::PushStyleVar(ImGuiStyleVar_ItemSpacing,{panel::dp(6),panel::dp(9)});
      ImGui::PushStyleVar(ImGuiStyleVar_ScrollbarSize,panel::dp(6));
      ImGui::PushStyleVar(ImGuiStyleVar_ChildRounding,0);
      if (ImGui::Begin("##stream_panel",nullptr,flags|ImGuiWindowFlags_NoScrollWithMouse)) {
        if (!compact) {
          ImGui::SetCursorPos({body_w,0});
          ImGui::PushStyleVar(ImGuiStyleVar_WindowPadding,{panel::dp(4),panel::dp(12)});
          ImGui::PushStyleColor(ImGuiCol_ChildBg,to_imvec4(theme.control_bg));
          if (ImGui::BeginChild("##rail",{rail_w,area.y},ImGuiChildFlags_AlwaysUseWindowPadding))
            rail(hud,theme,false,available,send,change);
          ImGui::EndChild();
          ImGui::PopStyleColor();
          ImGui::PopStyleVar();
        }
        const auto heading=page_==Page::Controls?ui::session_actions():page_==Page::Network?ui::session_network():ui::session_shortcuts();
        const float pad=panel::dp(12);
        ImGui::SetCursorPos({pad,panel::dp(6)});
        const auto pos=ImGui::GetCursorScreenPos();
        auto *dl=ImGui::GetWindowDrawList();
        const ImU32 accent=ImGui::GetColorU32(to_imvec4(theme.primary));
        const ImVec2 logo[]={{pos.x,pos.y+.68f*f},{pos.x+.54f*f,pos.y+1.65f*f},{pos.x+1.08f*f,pos.y+.68f*f}};
        dl->AddPolyline(logo,3,accent,0,.22f*f);
        dl->AddText({pos.x+1.68f*f,pos.y+.67f*f},ImGui::GetColorU32(ImGuiCol_Text),heading);
        const float close_x=bounds_.x+body_w-pad*.5f-2.35f*f;
        const float right=close_x-.3f*f;
        const float badge=route.width(right-pos.x-2.f*f-ImGui::CalcTextSize(heading).x);
        if (badge>0.f) {
          ImGui::SetCursorScreenPos({right-badge,pos.y});
          if (route.draw(theme,badge)) page_=Page::Network;
          ImGui::SameLine();
        }
        ImGui::SetCursorScreenPos({close_x,pos.y});
        if (panel::tile(Icon::Close,ui::session_close_hint(),2.35f*f,theme,false,true)) close(hud);
        if (compact) rail(hud,theme,true,available,send,change);
        ImGui::SetCursorPosX(0);
        ImGui::PushID(int(page_));
        ImGui::PushStyleVar(ImGuiStyleVar_WindowPadding,{pad,panel::dp(6)});
        ImGui::PushStyleColor(ImGuiCol_ChildBg,ImVec4(0,0,0,0));
        const bool visible=ImGui::BeginChild("##page",{body_w,0},ImGuiChildFlags_AlwaysUseWindowPadding);
        ImGui::PopStyleColor();
        ImGui::PopStyleVar();
        if (visible) {
          if (page_==Page::Controls) {
            const float gap=ImGui::GetStyle().ItemSpacing.x;
            const bool rows=ImGui::GetContentRegionAvail().x<panel::dp(243);
            const int cols=rows ? 2 : 4;
            const float w=std::max(1.f,(ImGui::GetContentRegionAvail().x-(cols-1)*gap)/cols);
            if (panel::tile(Icon::Disconnect,ui::disconnect(),w,theme)) confirm_exit_=!confirm_exit_;
            ImGui::SameLine();
            change.fullscreen=panel::tile(fullscreen?Icon::Restore:Icon::Expand,
              fullscreen?ui::session_restore():ui::session_full(),w,theme,fullscreen);
            if (!rows) ImGui::SameLine();
#if defined(VIBE_WITH_VSP_QUIC_FFI)
            const bool stretch = view && view->mode == ViewportMode::Stretch;
            const auto mode_name = view && view->mode == ViewportMode::Actual1to1 ? ui::session_actual() :
                view && view->mode == ViewportMode::Custom ? ui::session_custom_zoom() :
                stretch ? ui::session_stretch() : ui::session_fit();
            if (panel::tile(stretch?Icon::Stretch:Icon::Fit,mode_name,w,theme,stretch) && view) {
              view->mode = stretch ? ViewportMode::Fit : ViewportMode::Stretch;
              view->reset_pan();
              change.viewport = true;
            }
            if (ImGui::IsItemHovered()) ImGui::SetTooltip("%s",stretch?ui::session_fit_hint():ui::session_stretch_hint());
            ImGui::SameLine();
            change.mute=panel::tile(muted?Icon::Mute:Icon::Sound,
                muted?ui::session_silenced():ui::session_sound_on(),w,theme,!muted);
            (void)locked;
#else
            (void)muted;
            change.capture=panel::tile(Icon::Controls,locked?ui::session_unlock():ui::session_lock(),w,theme,locked);
#endif
            if (confirm_exit_) {
              if (ImGui::IsWindowAppearing()) ImGui::SetScrollHereY(.5f);
              if (ImGui::Button(ui::cancel())) confirm_exit_=false;
              ImGui::SameLine();
              if (ImGui::Button(ui::disconnect())) (void)hud.handle_hotkey(true,true,true,'Q');
            }
            panel::card("##local_capture", [&] { panel::capture_buttons(theme,capture,false,change); });
            if (view) panel::card("##viewport_zoom", [&] {
              const char *modes[] = {ui::session_fit(), ui::session_actual(), ui::session_stretch(), ui::session_custom_zoom()};
              ImGui::TextUnformatted(ui::session_viewport());
              ImGui::SetNextItemWidth(-1);
              int mode = int(view->mode);
              if (ImGui::Combo("##mode", &mode, modes, 4)) {
                view->mode = ViewportMode(mode);
                view->reset_pan();
                change.viewport = true;
              }
              if (view->mode == ViewportMode::Custom) {
                ImGui::SetNextItemWidth(-1);
                ImGui::SliderInt("##zoom", &view->zoom_percent, 50, 200, "%d%%", ImGuiSliderFlags_AlwaysClamp);
                change.viewport |= ImGui::IsItemDeactivatedAfterEdit();
              }
              if ((view->mode == ViewportMode::Actual1to1 || view->mode == ViewportMode::Custom) &&
                  ImGui::Button(ui::session_reset_pan(), {-1,0})) view->reset_pan();
            });
          } else confirm_exit_=false;
          ImGui::BeginDisabled(!available);
          if (page_==Page::Shortcuts) shortcuts(hud,send);
          content(page_);
          ImGui::EndDisabled();
          ImGui::Dummy({0,panel::dp(6)});
        }
        ImGui::EndChild();
        ImGui::PopID();
        ImGui::BeginDisabled(!available);
        keys_.draw(send,open_keys_);
        ImGui::EndDisabled();
        open_keys_=false;
      }
      ImGui::End();
      ImGui::PopStyleVar(8);
      return change;
    }
  };
}
#endif
