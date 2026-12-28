#pragma once
#if defined(VIBE_HAS_SDL2)
  #include "file_dialogs.h"
  #if defined(_WIN32)
    #include <SDL_keyboard.h>
    #include <SDL_syswm.h>
    #include <shobjidl.h>
    #include <wrl/client.h>
  #endif
  #include <chrono>
  #include <filesystem>
  #include <future>
  #include <memory>
  #include <string>
  #include <thread>
  #include <vector>

namespace vibe::stage {
  // The video loop owns the session. A reconnect discards the previous
  // result channel before any new client can enqueue the selected files.
  class StageFilePicker {
    using Paths = std::vector<std::string>;
    std::future<Paths> pending_;
  #if defined(_WIN32)
    static Paths choose(HWND owner, bool folder) {
      using Microsoft::WRL::ComPtr;
      if (!owner || !IsWindow(owner) || FAILED(CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED))) {
        return {};
      }

      struct Apartment {
        ~Apartment() {
          CoUninitialize();
        }
      } apartment;

      ComPtr<IFileOpenDialog> dialog;
      if (FAILED(CoCreateInstance(__uuidof(FileOpenDialog), nullptr, CLSCTX_INPROC_SERVER, IID_PPV_ARGS(dialog.GetAddressOf())))) {
        return {};
      }
      DWORD flags = 0;
      if (FAILED(dialog->GetOptions(&flags)) || FAILED(dialog->SetOptions(
                                                  flags | FOS_FORCEFILESYSTEM | FOS_NOCHANGEDIR | FOS_DONTADDTORECENT | FOS_PATHMUSTEXIST |
                                                  (folder ? FOS_PICKFOLDERS : (FOS_FILEMUSTEXIST | FOS_ALLOWMULTISELECT))
                                                ))) {
        return {};
      }
      if (FAILED(dialog->Show(owner))) {
        return {};
      }
      ComPtr<IShellItemArray> items;
      DWORD count = 0;
      if (FAILED(dialog->GetResults(&items)) || FAILED(items->GetCount(&count))) {
        return {};
      }
      Paths selected;
      for (DWORD i = 0; i < count; ++i) {
        ComPtr<IShellItem> item;
        PWSTR path = nullptr;
        if (FAILED(items->GetItemAt(i, &item)) ||
            FAILED(item->GetDisplayName(SIGDN_FILESYSPATH, &path)) || !path) {
          continue;
        }
        std::unique_ptr<wchar_t, decltype(&CoTaskMemFree)> release(path, &CoTaskMemFree);
        const auto utf8 = std::filesystem::path(path).u8string();
        selected.emplace_back(reinterpret_cast<const char *>(utf8.data()), utf8.size());
      }
      return selected;
    }
  #elif defined(__APPLE__) || defined(__linux__)
    file_ui::Selection selection_;
  #endif

  public:
    ~StageFilePicker() {
      reset();
    }

    bool busy() const {
      return pending_.valid();
    }

    void reset() noexcept {
  #if defined(__APPLE__) || defined(__linux__)
      if (selection_) {
        try {
          file_ui::cancel_selection(selection_);
        } catch (...) {}
        selection_.reset();
      }
  #endif
      pending_ = {};
    }

    bool open(bool folder) {
      if (busy()) {
        return false;
      }
  #if defined(_WIN32)
      SDL_Window *window = SDL_GetKeyboardFocus();
      SDL_SysWMinfo info {};
      SDL_VERSION(&info.version);
      if (!window || !SDL_GetWindowWMInfo(window, &info) || info.subsystem != SDL_SYSWM_WINDOWS) {
        return false;
      }
  #endif
      try {
  #if defined(_WIN32)
        std::packaged_task<Paths()> task([owner = info.info.win.window, folder] {
          return choose(owner, folder);
        });
        pending_ = task.get_future();
        std::thread(std::move(task)).detach();
  #elif defined(__APPLE__) || defined(__linux__)
        auto selection = std::make_shared<std::promise<Paths>>();
        auto future = selection->get_future();
        if (!file_ui::choose_paths(selection, folder)) {
          return false;
        }
        pending_ = std::move(future);
        selection_ = std::move(selection);
  #else
        return false;
  #endif
        return true;
      } catch (...) {
        reset();
        return false;
      }
    }

    Paths take() {
      if (!busy() || pending_.wait_for(std::chrono::seconds(0)) != std::future_status::ready) {
        return {};
      }
  #if defined(__APPLE__) || defined(__linux__)
      selection_.reset();
  #endif
      try {
        return pending_.get();
      } catch (...) {
        return {};
      }
    }
  };
}  // namespace vibe::stage
#endif
