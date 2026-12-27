#if defined(VIBE_HAS_DEAR_IMGUI)
  #include "stage_hud_style.h"

namespace vibe::stage {
  namespace {
    // The embedded OFL subset lives for the process lifetime. Filenames and
    // device names can additionally use the system font merged by the caller.
    alignas(4) const unsigned char menu_font[] = {
  #include "vv_ui_font.inc"
    };

    const ImWchar *menu_ranges() {
      static const auto ranges = [] {
        ImFontGlyphRangesBuilder chars;
        chars.AddText("×…—–·←↑→↓−•");
        for (ImWchar c = 32; c < 127; ++c) {
          chars.AddChar(c);
        }
  #define VV_TRANSLATE(id, zh, en) \
    chars.AddText(zh); \
    chars.AddText(en);
  #include "vv_menu_labels.inc"
  #undef VV_TRANSLATE
        ImVector<ImWchar> result;
        chars.BuildRanges(&result);
        return result;
      }();
      return ranges.Data;
    }
  }  // namespace

  ImFont *load_stage_ui_font(ImGuiIO &io, float pixel_size) {
    ImFontConfig cfg;
    cfg.FontDataOwnedByAtlas = false;
    cfg.OversampleH = 2;
    return io.Fonts->AddFontFromMemoryTTF(const_cast<unsigned char *>(menu_font), int(sizeof(menu_font)), pixel_size, &cfg, menu_ranges());
  }

  bool stage_ui_font_complete(ImFont &font) {
    for (const auto *pair = menu_ranges(); *pair; pair += 2) {
      for (unsigned ch = pair[0]; ch <= pair[1]; ++ch) {
        if (!font.FindGlyphNoFallback(ImWchar(ch))) {
          return false;
        }
      }
    }
    return true;
  }
}  // namespace vibe::stage
#endif
