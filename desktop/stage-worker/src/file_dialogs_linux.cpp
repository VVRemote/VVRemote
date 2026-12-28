#include "file_dialogs.h"
#include "ui_messages.h"

#if defined(VV_HAS_GTK3)
  #include <functional>
  #include <gtk/gtk.h>
  #include <thread>

namespace vibe::file_ui {
  namespace {
    // These helpers don't run Tauri's GTK loop. All GTK calls, including
    // initialization, stay on this one thread, independent of SDL and capture.
    struct Dialogs {
      GMainLoop *loop = g_main_loop_new(nullptr, FALSE);
      GtkFileChooserNative *chooser = nullptr;
      Selection active;
      GtkWidget *toast = nullptr;
      guint dismiss = 0;
      bool available = false;
      std::thread worker;

      Dialogs():
          worker([this] {
            gtk_disable_setlocale();
            available = gtk_init_check(nullptr, nullptr);
            g_main_loop_run(loop);
            close_picker();
            close_notice();
          }) {}

      ~Dialogs() {
        post([this] {
          g_main_loop_quit(loop);
        });
        worker.join();
        g_main_loop_unref(loop);
      }

      using Task = std::function<void()>;

      void post(Task task) {
        g_idle_add_full(G_PRIORITY_DEFAULT, [](gpointer data) -> gboolean {
          (*static_cast<Task *>(data))();
          return G_SOURCE_REMOVE;
        },
                        new Task(std::move(task)),
                        [](gpointer data) {
                          delete static_cast<Task *>(data);
                        });
      }

      void close_picker() {
        if (!chooser) {
          return;
        }
        g_signal_handlers_disconnect_by_data(chooser, this);
        gtk_native_dialog_destroy(GTK_NATIVE_DIALOG(chooser));
        g_clear_object(&chooser);
        active.reset();
      }

      static void response(GtkNativeDialog *panel, gint code, gpointer data) {
        auto &self = *static_cast<Dialogs *>(data);
        if (panel != GTK_NATIVE_DIALOG(self.chooser)) {
          return;
        }
        Paths paths;
        if (code == GTK_RESPONSE_ACCEPT) {
          GSList *items = gtk_file_chooser_get_filenames(GTK_FILE_CHOOSER(panel));
          for (auto *item = items; item; item = item->next) {
            auto *path = static_cast<const char *>(item->data);
            if (path && g_path_is_absolute(path) && g_utf8_validate(path, -1, nullptr)) {
              paths.emplace_back(path);
            }
          }
          g_slist_free_full(items, g_free);
        }
        auto request = self.active;
        self.close_picker();
        request->set_value(std::move(paths));
      }

      void open(const Selection &request, bool folder) {
        if (!available || chooser) {
          request->set_value({});
          return;
        }
        chooser = gtk_file_chooser_native_new(folder ? vv::ui::choose_folder() : vv::ui::choose_files(), nullptr, folder ? GTK_FILE_CHOOSER_ACTION_SELECT_FOLDER : GTK_FILE_CHOOSER_ACTION_OPEN, nullptr, nullptr);
        if (!chooser) {
          request->set_value({});
          return;
        }
        active = request;
        gtk_file_chooser_set_local_only(GTK_FILE_CHOOSER(chooser), TRUE);
        gtk_file_chooser_set_select_multiple(GTK_FILE_CHOOSER(chooser), !folder);
        gtk_file_chooser_set_create_folders(GTK_FILE_CHOOSER(chooser), FALSE);
        g_signal_connect(chooser, "response", G_CALLBACK(response), this);
        gtk_native_dialog_show(GTK_NATIVE_DIALOG(chooser));
      }

      void close_notice() {
        if (dismiss) {
          g_source_remove(dismiss);
        }
        dismiss = 0;
        if (toast) {
          gtk_widget_destroy(toast);
        }
        toast = nullptr;
      }

      void notify(const std::string &heading, const std::string &filename) {
        if (!available) {
          return;
        }
        close_notice();
        // A short-lived, non-activating window also works in minimal X11
        // sessions without a notification daemon or a session bus.
        auto *display = gdk_display_get_default();
        if (!display) {
          return;
        }
        auto *monitor = gdk_display_get_primary_monitor(display);
        if (!monitor) {
          monitor = gdk_display_get_monitor(display, 0);
        }
        if (!monitor) {
          return;
        }
        GdkRectangle area {};
        gdk_monitor_get_workarea(monitor, &area);
        toast = gtk_window_new(GTK_WINDOW_POPUP);
        auto *win = GTK_WINDOW(toast);
        gtk_window_set_accept_focus(win, FALSE);
        gtk_window_set_focus_on_map(win, FALSE);
        gtk_window_set_type_hint(win, GDK_WINDOW_TYPE_HINT_NOTIFICATION);
        gtk_window_set_skip_taskbar_hint(win, TRUE);
        gtk_container_set_border_width(GTK_CONTAINER(win), 16);
        auto *box = gtk_box_new(GTK_ORIENTATION_VERTICAL, 6);
        auto *title = gtk_label_new(heading.c_str());
        auto *name = gtk_label_new(filename.c_str());
        gtk_label_set_ellipsize(GTK_LABEL(name), PANGO_ELLIPSIZE_MIDDLE);
        gtk_label_set_max_width_chars(GTK_LABEL(name), 44);
        gtk_style_context_add_class(gtk_widget_get_style_context(title), GTK_STYLE_CLASS_TITLE);
        for (auto *label : {title, name}) {
          gtk_label_set_xalign(GTK_LABEL(label), 0.f);
          gtk_container_add(GTK_CONTAINER(box), label);
        }
        gtk_container_add(GTK_CONTAINER(win), box);
        gtk_widget_show_all(box);
        gint width, height;
        gtk_window_get_size(win, &width, &height);
        gtk_window_move(win, area.x + 16, area.y + area.height - height - 16);
        gtk_widget_show(toast);
        if (auto *surface = gtk_widget_get_window(toast)) {
          gdk_window_set_pass_through(surface, TRUE);
        }
        dismiss = g_timeout_add(5000, [](gpointer data) -> gboolean {
          auto &self = *static_cast<Dialogs *>(data);
          self.dismiss = 0;
          self.close_notice();
          return G_SOURCE_REMOVE;
        },
                                this);
      }
    };

    Dialogs &dialogs() {
      static Dialogs singleton;
      return singleton;
    }
  }  // namespace

  bool choose_paths(const Selection &selection, bool folder) {
    auto &ui = dialogs();
    ui.post([&ui, selection, folder] {
      ui.open(selection, folder);
    });
    return true;
  }

  void cancel_selection(const Selection &selection) {
    auto &ui = dialogs();
    ui.post([&ui, selection] {
      if (ui.active == selection) {
        ui.close_picker();
      }
    });
  }

  void show_completion(std::string heading, std::string filename) {
    auto &ui = dialogs();
    ui.post([&ui, heading = std::move(heading), filename = std::move(filename)] {
      ui.notify(heading, filename);
    });
  }
}  // namespace vibe::file_ui
#else
// Headless developer builds only. Desktop packages link the workbench's GTK3.
namespace vibe::file_ui {
  bool choose_paths(const Selection &, bool) {
    return false;
  }

  void cancel_selection(const Selection &) {}

  void show_completion(std::string, std::string) {}
}  // namespace vibe::file_ui
#endif
