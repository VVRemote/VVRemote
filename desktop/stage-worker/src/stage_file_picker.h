#pragma once
#if defined(_WIN32) && defined(VIBE_HAS_SDL2)
  #include <chrono>
  #include <filesystem>
  #include <future>
  #include <memory>
  #include <SDL_syswm.h>
  #include <shobjidl.h>
  #include <string>
  #include <thread>
  #include <vector>
  #include <wrl/client.h>

namespace vibe::stage {
  // Only the picker runs on the STA. The video loop owns the session and
  // checks it is still current before queueing any selected local path.
  class StageFilePicker {
    using Paths = std::vector<std::string>;
    std::future<Paths> pending_;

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

  public:
    bool busy() const {
      return pending_.valid();
    }

    void reset() {
      pending_ = {};
    }

    bool open(bool folder) {
      if (busy()) {
        return false;
      }
      SDL_Window *window = SDL_GetKeyboardFocus();
      SDL_SysWMinfo info {};
      SDL_VERSION(&info.version);
      if (!window || !SDL_GetWindowWMInfo(window, &info) || info.subsystem != SDL_SYSWM_WINDOWS) {
        return false;
      }
      try {
        std::packaged_task<Paths()> task([owner = info.info.win.window, folder] {
          return choose(owner, folder);
        });
        pending_ = task.get_future();
        std::thread(std::move(task)).detach();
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
      try {
        return pending_.get();
      } catch (...) {
        return {};
      }
    }
  };
}  // namespace vibe::stage
#endif
