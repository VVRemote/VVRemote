#pragma once
#include <algorithm>
#include <chrono>
#include <filesystem>
#include <future>
#include <memory>
#include <string>
#include <string_view>
#include <thread>
#include <vector>

#if defined(_WIN32) && defined(VIBE_HAS_SDL2)
#include <SDL_syswm.h>
#include <shobjidl.h>
#include <wrl/client.h>
#elif (defined(__APPLE__) || defined(__linux__)) && defined(VIBE_HAS_SDL2)
#include <sys/types.h>
#include <sys/wait.h>
#include <unistd.h>
#endif

namespace vibe::stage {
  inline std::vector<std::string> parse_picker_output(std::string_view raw) {
    std::vector<std::string> paths;
    std::size_t start = 0;
    while (start < raw.size()) {
      std::size_t end = raw.find('\n', start);
      if (end == std::string_view::npos) end = raw.size();
      std::string_view line = raw.substr(start, end - start);
      while (!line.empty() && (line.back() == '\r' || line.back() == '\n')) line.remove_suffix(1);
      if (!line.empty()) paths.emplace_back(line);
      start = end + 1;
    }
    return paths;
  }

#if defined(VIBE_HAS_SDL2) && (defined(_WIN32) || defined(__APPLE__) || defined(__linux__))
  // Only the picker runs on its own background thread / STA. The video loop owns
  // the session and checks it is still current before queueing any selected local path.
  class StageFilePicker {
    using Paths = std::vector<std::string>;
    std::future<Paths> pending_;

#if defined(_WIN32)
    static Paths choose(HWND owner, bool folder) {
      using Microsoft::WRL::ComPtr;
      if (!owner || !IsWindow(owner) || FAILED(CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED)))
        return {};
      struct Apartment { ~Apartment() { CoUninitialize(); } } apartment;
      ComPtr<IFileOpenDialog> dialog;
      if (FAILED(CoCreateInstance(__uuidof(FileOpenDialog), nullptr, CLSCTX_INPROC_SERVER,
                                  IID_PPV_ARGS(dialog.GetAddressOf())))) return {};
      DWORD flags = 0;
      if (FAILED(dialog->GetOptions(&flags)) || FAILED(dialog->SetOptions(
          flags | FOS_FORCEFILESYSTEM | FOS_NOCHANGEDIR | FOS_DONTADDTORECENT | FOS_PATHMUSTEXIST |
          (folder ? FOS_PICKFOLDERS : (FOS_FILEMUSTEXIST | FOS_ALLOWMULTISELECT))))) return {};
      if (FAILED(dialog->Show(owner))) return {};
      ComPtr<IShellItemArray> items;
      DWORD count = 0;
      if (FAILED(dialog->GetResults(&items)) || FAILED(items->GetCount(&count))) return {};
      Paths selected;
      for (DWORD i = 0; i < count; ++i) {
        ComPtr<IShellItem> item;
        PWSTR path = nullptr;
        if (FAILED(items->GetItemAt(i, &item)) ||
            FAILED(item->GetDisplayName(SIGDN_FILESYSPATH, &path)) || !path) continue;
        std::unique_ptr<wchar_t, decltype(&CoTaskMemFree)> release(path, &CoTaskMemFree);
        const auto utf8 = std::filesystem::path(path).u8string();
        selected.emplace_back(reinterpret_cast<const char *>(utf8.data()), utf8.size());
      }
      return selected;
    }
#elif defined(__APPLE__) || defined(__linux__)
    static bool run_picker_process(const std::vector<std::string> &argv, std::string &stdout_out) {
      stdout_out.clear();
      if (argv.empty()) return false;
      int pipefd[2]{-1, -1};
      if (::pipe(pipefd) != 0) return false;
      const pid_t pid = ::fork();
      if (pid < 0) {
        ::close(pipefd[0]);
        ::close(pipefd[1]);
        return false;
      }
      if (pid == 0) {
        ::close(pipefd[0]);
        ::dup2(pipefd[1], STDOUT_FILENO);
        ::close(pipefd[1]);
        std::vector<char *> cargs;
        cargs.reserve(argv.size() + 1);
        for (const auto &a : argv) cargs.push_back(const_cast<char *>(a.c_str()));
        cargs.push_back(nullptr);
        ::execvp(cargs[0], cargs.data());
        ::_exit(127);
      }
      ::close(pipefd[1]);
      char buf[1024];
      for (;;) {
        const ssize_t n = ::read(pipefd[0], buf, sizeof(buf));
        if (n <= 0) break;
        stdout_out.append(buf, static_cast<std::size_t>(n));
      }
      ::close(pipefd[0]);
      int status = 0;
      while (::waitpid(pid, &status, 0) < 0) {
        if (errno != EINTR) return false;
      }
      return WIFEXITED(status) && WEXITSTATUS(status) == 0;
    }

    static Paths choose_posix(bool folder) {
      std::string out;
#if defined(__APPLE__)
      const std::string script = folder
          ? "set picked to choose folder with multiple selections allowed\n"
            "set res to \"\"\n"
            "repeat with p in picked\n"
            "  set res to res & (POSIX path of p) & linefeed\n"
            "end repeat\n"
            "return res"
          : "set picked to choose file with multiple selections allowed\n"
            "set res to \"\"\n"
            "repeat with p in picked\n"
            "  set res to res & (POSIX path of p) & linefeed\n"
            "end repeat\n"
            "return res";
      if (!run_picker_process({"/usr/bin/osascript", "-e", script}, out)) return {};
      return parse_picker_output(out);
#else
      // Prefer zenity on GTK/GNOME desktops, falling back to kdialog on KDE/Qt desktops.
      const std::vector<std::string> zenity_args = folder
          ? std::vector<std::string>{"zenity", "--file-selection", "--directory", "--multiple", "--separator=\n"}
          : std::vector<std::string>{"zenity", "--file-selection", "--multiple", "--separator=\n"};
      if (run_picker_process(zenity_args, out)) return parse_picker_output(out);

      const std::vector<std::string> kdialog_args = folder
          ? std::vector<std::string>{"kdialog", "--getexistingdirectory"}
          : std::vector<std::string>{"kdialog", "--getopenfilename", "--multiple", "--separate-output"};
      if (run_picker_process(kdialog_args, out)) return parse_picker_output(out);
      return {};
#endif
    }
#endif

  public:
    bool busy() const { return pending_.valid(); }
    void reset() { pending_ = {}; }

    bool open(bool folder) {
      if (busy()) return false;
#if defined(_WIN32)
      SDL_Window *window = SDL_GetKeyboardFocus();
      SDL_SysWMinfo info{};
      SDL_VERSION(&info.version);
      if (!window || !SDL_GetWindowWMInfo(window, &info) || info.subsystem != SDL_SYSWM_WINDOWS)
        return false;
      try {
        std::packaged_task<Paths()> task([owner = info.info.win.window, folder] { return choose(owner, folder); });
        pending_ = task.get_future();
        std::thread(std::move(task)).detach();
        return true;
      } catch (...) {
        reset();
        return false;
      }
#else
      try {
        std::packaged_task<Paths()> task([folder] { return choose_posix(folder); });
        pending_ = task.get_future();
        std::thread(std::move(task)).detach();
        return true;
      } catch (...) {
        reset();
        return false;
      }
#endif
    }

    Paths take() {
      if (!busy() || pending_.wait_for(std::chrono::seconds(0)) != std::future_status::ready) return {};
      try { return pending_.get(); } catch (...) { return {}; }
    }
  };
#endif
}
