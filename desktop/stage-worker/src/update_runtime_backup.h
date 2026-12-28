#pragma once
#include <windows.h>
#include <algorithm>
#include <array>
#include <filesystem>
#include <memory>
#include <string>
#include <vector>

namespace vv::update {
  // Only executable runtime files are replaced by the emergency rollback.
  // Never walk user directories, touch pairing data or run an old executable.
  inline bool runtime_file(std::wstring name) {
    CharLowerBuffW(name.data(), static_cast<DWORD>(name.size()));
    if (name == L"vv-remote.exe" || name == L"vv-host-daemon.exe" || name == L"vv-stage-worker.exe" || name == L"uninstall.exe" || name == L"vvremote.ico" || name == L"sdl2.dll") {
      return true;
    }
    if (!name.ends_with(L".dll")) {
      return false;
    }
    for (auto prefix : {L"msvcp", L"vcruntime", L"vccorlib", L"concrt", L"avcodec-", L"avutil-", L"swscale-", L"swresample-"}) {
      if (name.starts_with(prefix)) {
        return true;
      }
    }
    return false;
  }

  class RuntimeBackup {
    struct File {
      std::wstring path;
      HANDLE copy = INVALID_HANDLE_VALUE;

      ~File() {
        if (copy != INVALID_HANDLE_VALUE) {
          CloseHandle(copy);
        }
      }
    };

    std::vector<std::unique_ptr<File>> files_;

    static bool transfer(HANDLE from, HANDLE to) {
      std::vector<BYTE> buffer(256 * 1024);
      DWORD n = 0, written = 0;
      if (!SetFilePointerEx(from, {}, nullptr, FILE_BEGIN)) {
        return false;
      }
      for (;;) {
        if (!ReadFile(from, buffer.data(), static_cast<DWORD>(buffer.size()), &n, nullptr)) {
          return false;
        }
        if (!n) {
          return true;
        }
        if (!WriteFile(to, buffer.data(), n, &written, nullptr) || written != n) {
          return false;
        }
      }
    }

  public:
    bool save(const std::filesystem::path &root) {
      const auto attr = GetFileAttributesW(root.c_str());
      if (attr == INVALID_FILE_ATTRIBUTES || (attr & FILE_ATTRIBUTE_REPARSE_POINT)) {
        return false;
      }
      for (const auto &entry : std::filesystem::directory_iterator(root)) {
        if (!runtime_file(entry.path().filename().wstring())) {
          continue;
        }
        const auto &p = entry.path();
        if (GetFileAttributesW(p.c_str()) & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY)) {
          return false;
        }
        auto file = std::make_unique<File>();
        file->path = p.wstring();
        auto tmp = file->path + L".vvbackup-" + std::to_wstring(GetCurrentProcessId());
        file->copy = CreateFileW(tmp.c_str(), GENERIC_READ | GENERIC_WRITE, 0, nullptr, CREATE_NEW, FILE_ATTRIBUTE_TEMPORARY | FILE_FLAG_DELETE_ON_CLOSE | FILE_FLAG_SEQUENTIAL_SCAN, nullptr);
        if (file->copy == INVALID_HANDLE_VALUE) {
          return false;
        }
        HANDLE src = CreateFileW(p.c_str(), GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_DELETE, nullptr, OPEN_EXISTING, FILE_FLAG_OPEN_REPARSE_POINT, nullptr);
        if (src == INVALID_HANDLE_VALUE) {
          return false;
        }
        bool ok = transfer(src, file->copy);
        CloseHandle(src);
        if (!ok) {
          return false;
        }
        files_.push_back(std::move(file));
      }
      return !files_.empty();
    }

    bool restore() {
      bool all = true;
      for (auto &f : files_) {
        auto tmp = f->path + L".vvrestore-" + std::to_wstring(GetCurrentProcessId());
        HANDLE out = CreateFileW(tmp.c_str(), GENERIC_WRITE, 0, nullptr, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, nullptr);
        if (out == INVALID_HANDLE_VALUE) {
          all = false;
          continue;
        }
        bool ok = transfer(f->copy, out) && FlushFileBuffers(out);
        CloseHandle(out);
        if (ok && MoveFileExW(tmp.c_str(), f->path.c_str(), MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)) {
          continue;
        }
        DeleteFileW(tmp.c_str());
        all = false;
      }
      return all;
    }
  };
}  // namespace vv::update
