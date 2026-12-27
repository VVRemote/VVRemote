// CTest starts an isolated Xvfb. Use the actual GTK chooser without reading
// the user's home directory, settings, recent files or clipboard.
#include "file_dialogs.h"
#include <gtk/gtk.h>
#include <atomic>
#include <chrono>
#include <cstdio>
#include <filesystem>
#include <fstream>
#include <string_view>

namespace {
  using namespace vibe::file_ui;
  using namespace std::chrono_literals;
  std::atomic<bool> saw_notice {false};

  struct Request {
    bool folder;
    std::string path;
  };

  gboolean select_test_item(gpointer data) {
    auto &request = *static_cast<Request *>(data);
    GList *windows = gtk_window_list_toplevels();
    gboolean again = G_SOURCE_CONTINUE;
    for (auto *item = windows; item; item = item->next) {
      auto *win = GTK_WINDOW(item->data);
      if (!gtk_widget_get_visible(GTK_WIDGET(win))) continue;
      if (gtk_window_get_type_hint(win) == GDK_WINDOW_TYPE_HINT_NOTIFICATION &&
          !gtk_window_get_accept_focus(win) && gdk_window_get_pass_through(gtk_widget_get_window(GTK_WIDGET(win))))
        saw_notice = true;
      if (!GTK_IS_FILE_CHOOSER(win)) continue;
      auto *picker = GTK_FILE_CHOOSER(win);
      const bool folder = gtk_file_chooser_get_action(picker) == GTK_FILE_CHOOSER_ACTION_SELECT_FOLDER;
      if (request.folder != folder || bool(gtk_file_chooser_get_select_multiple(picker)) == folder) continue;
      auto *selected = gtk_file_chooser_get_filename(picker);
      const bool ready = selected && request.path == selected;
      g_free(selected);
      if (!ready) {
        gtk_file_chooser_set_filename(picker, request.path.c_str());
      } else {
        // Acceptance can destroy other windows in this list synchronously.
        gtk_dialog_response(GTK_DIALOG(win), GTK_RESPONSE_ACCEPT);
        again = G_SOURCE_REMOVE;
      }
      break;
    }
    g_list_free(windows);
    return again;
  }

  bool exercise_picker(const std::string &path, bool folder) {
    auto selection = std::make_shared<std::promise<Paths>>();
    auto result = selection->get_future();
    if (!choose_paths(selection, folder)) return false;
    g_timeout_add_full(G_PRIORITY_DEFAULT, 120, select_test_item, new Request{folder, path},
                       [](gpointer p) { delete static_cast<Request *>(p); });
    return result.wait_for(15s) == std::future_status::ready && result.get() == Paths{path};
  }
}

int main() {
  const char *enabled = g_getenv("VV_TEST_FILE_DIALOGS");
  if (!enabled || std::string_view(enabled) != "1") return 77;
  auto *dir = g_dir_make_tmp("vv-picker-XXXXXX", nullptr);
  if (!dir) return 1;
  const std::filesystem::path home(dir);
  for (const auto *name : {"HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_RUNTIME_DIR"})
    g_setenv(name, dir, TRUE);
  g_free(dir);
  g_setenv("GSETTINGS_BACKEND", "memory", TRUE);
  g_setenv("GDK_BACKEND", "x11", TRUE);
  g_setenv("GTK_USE_PORTAL", "0", TRUE);
  g_setenv("NO_AT_BRIDGE", "1", TRUE);
  const auto folder = home / "Test folder";
  const auto file = home / "Test file.txt";
  std::filesystem::create_directory(folder);
  std::ofstream(file) << "test";
  vibe::file_ui::show_completion("File received", "<plain text>");
  const bool files = exercise_picker(file.string(), false);
  const bool folders = exercise_picker(folder.string(), true);
  std::error_code error;
  std::filesystem::remove_all(home, error);
  std::printf("Native file chooser=%d folder chooser=%d non-activating notice=%d\n", files, folders, saw_notice.load());
  return files && folders && saw_notice ? 0 : 1;
}
