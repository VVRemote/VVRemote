/**
 * Private Windows host files. Use the token of the actual desktop daemon,
 * including the restricted SYSTEM token used at the logon screen.
 */
#pragma once

#if defined(_WIN32)
  #ifndef NOMINMAX
    #define NOMINMAX
  #endif
  #include <windows.h>
  #include <aclapi.h>
  #include <sddl.h>

  #include <cstring>
  #include <filesystem>
  #include <memory>
  #include <optional>
  #include <stdexcept>
  #include <string>
  #include <string_view>
  #include <vector>

namespace vibe::host_storage {

  using Path = std::filesystem::path;
  using LocalAllocation = std::unique_ptr<void, decltype(&LocalFree)>;

  struct Handle {
    HANDLE value;

    explicit Handle(HANDLE h = nullptr):
        value(h) {}

    Handle(const Handle &) = delete;
    Handle &operator=(const Handle &) = delete;

    ~Handle() {
      if (*this) {
        CloseHandle(value);
      }
    }

    explicit operator bool() const noexcept {
      return value && value != INVALID_HANDLE_VALUE;
    }
  };

  inline std::wstring user_sid(HANDLE token = nullptr) {
    Handle process;
    if (!token) {
      if (!OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &process.value)) {
        throw std::runtime_error("Cannot open host token");
      }
      token = process.value;
    }
    DWORD cb = 0;
    alignas(TOKEN_USER) BYTE buf[sizeof(TOKEN_USER) + SECURITY_MAX_SID_SIZE] {};
    LPWSTR value = nullptr;
    if (!GetTokenInformation(token, TokenUser, buf, sizeof(buf), &cb) ||
        !ConvertSidToStringSidW(reinterpret_cast<TOKEN_USER *>(buf)->User.Sid, &value)) {
      throw std::runtime_error("Cannot identify host user");
    }
    LocalAllocation release(value, LocalFree);
    return value;
  }

  // Directory access permits traversal and creation, without DELETE_CHILD,
  // DELETE, WRITE_DAC or WRITE_OWNER. A file needs DELETE for atomic rename.
  // Apply OWNER RIGHTS to the object itself. Inheriting that restriction
  // prevents standard users from supplying a DACL during CREATE_NEW.
  class Permissions {
  public:
    explicit Permissions(const std::wstring &sid, bool directory = false) {
      std::wstring sddl = directory ? L"D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;;RC;;;OW)" : L"D:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;RC;;;OW)";
      if (sid != L"S-1-5-18") {
        if (directory) {
          sddl += L"(A;CI;0x1200af;;;" + sid + L")(A;OIIO;0x13019f;;;" + sid + L")";
        } else {
          sddl += L"(A;;0x13019f;;;" + sid + L")";
        }
      }
      PSECURITY_DESCRIPTOR sd = nullptr;
      if (!ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.c_str(), SDDL_REVISION_1, &sd, nullptr)) {
        throw std::runtime_error("Cannot build host permissions");
      }
      descriptor_.reset(sd);
      BOOL present = FALSE, defaulted = FALSE;
      if (!GetSecurityDescriptorDacl(sd, &present, &acl_, &defaulted) || !present || !acl_) {
        throw std::runtime_error("Missing host permissions");
      }
    }

    SECURITY_ATTRIBUTES attributes() const noexcept {
      return {sizeof(SECURITY_ATTRIBUTES), descriptor_.get(), FALSE};
    }

    bool matches(HANDLE h, PSID owner = nullptr) const noexcept {
      PSECURITY_DESCRIPTOR sd = nullptr;
      PSID actual_owner = nullptr;
      PACL actual = nullptr;
      if (GetSecurityInfo(h, SE_FILE_OBJECT, OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION, &actual_owner, nullptr, &actual, nullptr, &sd) != ERROR_SUCCESS) {
        return false;
      }
      LocalAllocation release(sd, LocalFree);
      SECURITY_DESCRIPTOR_CONTROL control {};
      DWORD revision = 0;
      if (!GetSecurityDescriptorControl(sd, &control, &revision) || !(control & SE_DACL_PROTECTED) ||
          (owner && (!actual_owner || !EqualSid(owner, actual_owner))) ||
          !actual || actual->AceCount != acl_->AceCount) {
        return false;
      }
      for (DWORD i = 0; i < actual->AceCount; ++i) {
        void *got = nullptr, *want = nullptr;
        if (!GetAce(actual, i, &got) || !GetAce(acl_, i, &want)) {
          return false;
        }
        const auto size = static_cast<ACE_HEADER *>(want)->AceSize;
        if (static_cast<ACE_HEADER *>(got)->AceSize != size || std::memcmp(got, want, size) != 0) {
          return false;
        }
      }
      return true;
    }

    // A normal desktop process may only be able to verify a service-owned
    // object. The supervisor also transfers ownership away from a prior user.
    bool protect(HANDLE h, PSID owner = nullptr) const noexcept {
      if (matches(h, owner)) {
        return true;
      }
      const SECURITY_INFORMATION info = DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION |
                                        (owner ? OWNER_SECURITY_INFORMATION : 0);
      return SetSecurityInfo(h, SE_FILE_OBJECT, info, owner, nullptr, acl_, nullptr) == ERROR_SUCCESS &&
             matches(h, owner);
    }

  private:
    LocalAllocation descriptor_ {nullptr, LocalFree};
    PACL acl_ = nullptr;
  };

  inline bool ordinary_object(HANDLE h, bool directory) noexcept {
    BY_HANDLE_FILE_INFORMATION info {};
    return GetFileType(h) == FILE_TYPE_DISK && GetFileInformationByHandle(h, &info) &&
           !(info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) &&
           bool(info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) == directory &&
           (directory || info.nNumberOfLinks == 1);
  }

  inline bool protect_existing_file(const Path &path, const Permissions &permissions, PSID owner = nullptr) {
    Handle h(CreateFileW(path.c_str(), MAXIMUM_ALLOWED, FILE_SHARE_READ | FILE_SHARE_WRITE, nullptr, OPEN_EXISTING, FILE_FLAG_OPEN_REPARSE_POINT, nullptr));
    if (!h) {
      return GetLastError() == ERROR_FILE_NOT_FOUND;
    }
    return ordinary_object(h.value, false) && permissions.protect(h.value, owner);
  }

  // Only absence means "new installation". Do not replace an inaccessible
  // identity or discard paired devices when a read or an ACL check fails.
  inline std::optional<std::string> read_file(const Path &path) {
    Handle h(CreateFileW(path.c_str(), GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_DELETE, nullptr, OPEN_EXISTING, FILE_FLAG_OPEN_REPARSE_POINT, nullptr));
    if (!h && GetLastError() == ERROR_FILE_NOT_FOUND) {
      return std::nullopt;
    }
    LARGE_INTEGER size {};
    if (!h || !ordinary_object(h.value, false) || !Permissions(user_sid()).matches(h.value) ||
        !GetFileSizeEx(h.value, &size) || size.QuadPart <= 0 || size.QuadPart > 64 * 1024 * 1024) {
      throw std::runtime_error("Cannot open private host file");
    }
    std::string data(static_cast<size_t>(size.QuadPart), '\0');
    DWORD bytes = 0;
    if (!ReadFile(h.value, data.data(), static_cast<DWORD>(data.size()), &bytes, nullptr) ||
        bytes != data.size()) {
      throw std::runtime_error("Cannot read private host file");
    }
    return data;
  }

  inline bool discard(HANDLE h) noexcept {
    FILE_DISPOSITION_INFO info {TRUE};
    return SetFileInformationByHandle(h, FileDispositionInfo, &info, sizeof(info)) != FALSE;
  }

  // Keep the source handle exclusive until the rename. Never truncate an
  // existing staging path, inherit a legacy ACL, copy over or unlink the live
  // file. A crash leaves only a known, protected .new file for the next run.
  inline bool write_atomic(const Path &target, std::string_view data, bool replace = true) {
    if (data.empty() || data.size() > 64 * 1024 * 1024) {
      return false;
    }
    const Permissions permissions(user_sid());
    const Path staging = target.native() + L".new";
    const std::wstring name = std::filesystem::absolute(target).native();
    const DWORD name_bytes = static_cast<DWORD>(name.size() * sizeof(wchar_t));
    std::vector<BYTE> buf(sizeof(FILE_RENAME_INFO) + name_bytes);
    auto *rename = reinterpret_cast<FILE_RENAME_INFO *>(buf.data());
    rename->ReplaceIfExists = replace ? TRUE : FALSE;
    rename->FileNameLength = name_bytes;
    std::memcpy(rename->FileName, name.data(), name_bytes);
    auto attrs = permissions.attributes();
    const auto create = [&] {
      return CreateFileW(staging.c_str(), GENERIC_WRITE | DELETE | READ_CONTROL, 0, &attrs, CREATE_NEW, FILE_FLAG_OPEN_REPARSE_POINT, nullptr);
    };
    Handle h(create());
    if (!h && GetLastError() == ERROR_FILE_EXISTS) {
      {
        Handle abandoned(CreateFileW(staging.c_str(), DELETE | READ_CONTROL | FILE_READ_ATTRIBUTES, 0, nullptr, OPEN_EXISTING, FILE_FLAG_OPEN_REPARSE_POINT, nullptr));
        if (!abandoned || !ordinary_object(abandoned.value, false) ||
            !permissions.matches(abandoned.value) || !discard(abandoned.value)) {
          return false;
        }
      }
      h.value = create();
    }
    if (!h) {
      return false;
    }
    DWORD bytes = 0;
    if (permissions.matches(h.value) &&
        WriteFile(h.value, data.data(), static_cast<DWORD>(data.size()), &bytes, nullptr) &&
        bytes == data.size() && FlushFileBuffers(h.value) &&
        SetFileInformationByHandle(h.value, FileRenameInfo, rename, static_cast<DWORD>(buf.size()))) {
      return true;
    }
    (void) discard(h.value);
    return false;
  }

}  // namespace vibe::host_storage
#endif
