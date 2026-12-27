#include "stage_appearance.h"

#include "stage_metal_presenter.h"
#include "ui_messages.h"

#if defined(VV_WITH_DESKTOP_SETTINGS)
  #include <gio/gio.h>
#endif

namespace vibe::stage {
  const char *theme_label(HudThemeMode mode) noexcept {
    if (mode == HudThemeMode::Light) {
      return ::vv::ui::theme_light();
    }
    if (mode == HudThemeMode::Dark) {
      return ::vv::ui::theme_dark();
    }
    return ::vv::ui::theme_system();
  }

  HudThemeMode system_palette() noexcept {
#if defined(_WIN32)
    DWORD value = 1, size = sizeof(value);
    if (RegGetValueW(HKEY_CURRENT_USER, L"Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize", L"AppsUseLightTheme", RRF_RT_REG_DWORD, nullptr, &value, &size) == ERROR_SUCCESS) {
      return value ? HudThemeMode::Light : HudThemeMode::Dark;
    }
#elif defined(__APPLE__) && defined(VIBE_HAS_SDL2) && defined(VIBE_HAS_FFMPEG)
    return mac_dark_appearance() ? HudThemeMode::Dark : HudThemeMode::Light;
#elif defined(VV_WITH_DESKTOP_SETTINGS)
    // Respect an explicit GTK override. Minimal X11 sessions may not have
    // the desktop interface schema installed, so look it up before use.
    if (const char *override_name = std::getenv("GTK_THEME"); override_name && *override_name) {
      return std::string_view(override_name).find("dark") != std::string_view::npos ? HudThemeMode::Dark : HudThemeMode::Light;
    }
    auto *source = g_settings_schema_source_get_default();
    auto *schema = source ? g_settings_schema_source_lookup(source, "org.gnome.desktop.interface", TRUE) : nullptr;
    if (schema) {
      GSettings *settings = g_settings_new_full(schema, nullptr, nullptr);
      const auto has = [&](const char *key, const char *needle) {
        if (!g_settings_schema_has_key(schema, key)) {
          return false;
        }
        gchar *s = g_settings_get_string(settings, key);
        gchar *lower = g_ascii_strdown(s, -1);
        const bool found = std::string_view(lower).find(needle) != std::string_view::npos;
        g_free(lower);
        g_free(s);
        return found;
      };
      const bool dark = has("color-scheme", "prefer-dark") ||
                        (!has("color-scheme", "prefer-light") && has("gtk-theme", "dark"));
      g_object_unref(settings);
      g_settings_schema_unref(schema);
      return dark ? HudThemeMode::Dark : HudThemeMode::Light;
    }
#endif
    return HudThemeMode::Light;
  }
}  // namespace vibe::stage
