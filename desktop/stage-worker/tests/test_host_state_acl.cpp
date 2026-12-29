// Isolated NTFS regression. No service, user switching, paired host or UAC required.
#include "host_win_session.h"
#include "src/platform/windows/win32_display_recovery.h"
#include "src/vibe_quic/vibe_quic_ffi_loader.h"

#include <cstdio>
#include <fstream>

using namespace vibe::host_storage;
namespace fs = std::filesystem;

#define CHECK(condition) do { \
  if (!(condition)) { \
    std::fprintf(stderr, "Host ACL test failed at %d: %s (win32=%lu)\n", __LINE__, #condition, GetLastError()); \
    return 1; \
  } \
} while (false)

struct Fixture {
  Path root = fs::temp_directory_path() /
    (L"vvremote-acl-" + std::to_wstring(GetCurrentProcessId()) + L"-" + std::to_wstring(GetTickCount64()));
  Fixture() {
    if (!CreateDirectoryW(root.c_str(), nullptr)) throw std::runtime_error("Test directory unavailable");
  }
  ~Fixture() {
    std::error_code ec;
    fs::remove_all(root, ec);
  }
};

// Model a protected legacy object with a broad ACE. Use only invented content.
static bool legacy(const Path &path, const std::string &data = {}) {
  PSECURITY_DESCRIPTOR sd = nullptr;
  if (!ConvertStringSecurityDescriptorToSecurityDescriptorW(
         L"D:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FA;;;OW)(A;;FR;;;AU)", SDDL_REVISION_1, &sd, nullptr))
    return false;
  LocalAllocation release(sd, LocalFree);
  SECURITY_ATTRIBUTES attrs {sizeof(attrs), sd, FALSE};
  if (data.empty()) return CreateDirectoryW(path.c_str(), &attrs) != FALSE;
  Handle h(CreateFileW(path.c_str(), GENERIC_WRITE, 0, &attrs, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, nullptr));
  DWORD written = 0;
  return h && WriteFile(h.value, data.data(), static_cast<DWORD>(data.size()), &written, nullptr) &&
         written == data.size();
}

static bool scoped(const Path &path, bool directory = false) {
  Handle h(CreateFileW(path.c_str(), READ_CONTROL, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                       nullptr, OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT, nullptr));
  if (!h || !Permissions(user_sid(), directory).matches(h.value)) return false;
  PSECURITY_DESCRIPTOR sd = nullptr;
  PACL acl = nullptr;
  if (GetSecurityInfo(h.value, SE_FILE_OBJECT, DACL_SECURITY_INFORMATION, nullptr, nullptr,
                      &acl, nullptr, &sd) != ERROR_SUCCESS) return false;
  LocalAllocation release(sd, LocalFree);
  if (!acl || !acl->AceCount) return false;
  for (DWORD i = 0; i < acl->AceCount; ++i) {
    void *raw = nullptr;
    if (!GetAce(acl, i, &raw)) return false;
    auto &ace = *static_cast<ACCESS_ALLOWED_ACE *>(raw);
    PSID sid = &ace.SidStart;
    if (ace.Header.AceType != ACCESS_ALLOWED_ACE_TYPE || (ace.Header.AceFlags & INHERITED_ACE)) return false;
    if (IsWellKnownSid(sid, WinLocalSystemSid) || IsWellKnownSid(sid, WinBuiltinAdministratorsSid)) continue;
    if (IsWellKnownSid(sid, WinAuthenticatedUserSid) || IsWellKnownSid(sid, WinBuiltinUsersSid) ||
        IsWellKnownSid(sid, WinWorldSid) || (ace.Mask & (WRITE_DAC | WRITE_OWNER | FILE_DELETE_CHILD))) return false;
    if (directory && !(ace.Header.AceFlags & INHERIT_ONLY_ACE) && (ace.Mask & DELETE)) return false;
    if (!directory && (ace.Mask & FILE_EXECUTE)) return false;
  }
  return true;
}

static bool stop_policy(PSECURITY_DESCRIPTOR sd, const std::wstring &sid) {
  BOOL has_acl = FALSE, defaulted = FALSE;
  PACL acl = nullptr;
  if (!GetSecurityDescriptorDacl(sd, &has_acl, &acl, &defaulted) || !has_acl || !acl) return false;
  bool supervisor = sid == L"S-1-5-18", installer = false, daemon = false;
  for (DWORD i = 0; i < acl->AceCount; ++i) {
    void *raw = nullptr;
    if (!GetAce(acl, i, &raw)) return false;
    auto &ace = *static_cast<ACCESS_ALLOWED_ACE *>(raw);
    LPWSTR text = nullptr;
    if (ace.Header.AceType != ACCESS_ALLOWED_ACE_TYPE ||
        !ConvertSidToStringSidW(&ace.SidStart, &text)) return false;
    LocalAllocation release(text, LocalFree);
    const std::wstring_view account(text);
    if (account == sid) {
      daemon = ace.Mask == (SYNCHRONIZE | READ_CONTROL | EVENT_MODIFY_STATE);
    } else if (account == L"S-1-5-18") {
      supervisor = ace.Mask == EVENT_MODIFY_STATE;
    } else if (account == L"S-1-5-32-544") {
      installer = ace.Mask == EVENT_MODIFY_STATE;
    } else if (account != L"S-1-3-4" || ace.Mask != READ_CONTROL) {
      return false;
    }
  }
  return supervisor && installer && daemon;
}

int main() try {
  Fixture fixture;
  const auto dir = fixture.root / L"VVRemote";
  const auto key = dir / L"host_identity.pkcs8";
  const auto state = dir / L"host_daemon_state.json";
  const auto tmp = dir / L"host_daemon_state.json.tmp";
  const auto staging = dir / L"host_daemon_state.json.new";
  const std::string user_state = R"({"clients":[{"display_name":"fixture"}]})";
  CHECK(legacy(dir));
  CHECK(legacy(key, "0123abcd\n"));
  CHECK(legacy(state, user_state));
  CHECK(legacy(tmp, "abandoned"));
  CHECK(legacy(staging, "interrupted"));
  CHECK(!scoped(dir, true) && !scoped(key));
  CHECK(prepare_directory(dir, user_sid()));
  CHECK(prepare_directory(dir, user_sid()));
  CHECK(scoped(dir, true) && scoped(key) && scoped(state) && scoped(tmp) && scoped(staging));
  CHECK(read_file(state) == user_state);
  CHECK(read_file(key) == "0123abcd\n");
  CHECK(read_file(tmp) == "abandoned");
  const auto probe = dir / L"probe";
  {
    // Explicit security must work under the restricted parent from CREATE_NEW.
    const Permissions permissions(user_sid());
    auto attrs = permissions.attributes();
    Handle h(CreateFileW(probe.c_str(), GENERIC_WRITE | DELETE | READ_CONTROL, 0, &attrs,
                         CREATE_NEW, FILE_FLAG_OPEN_REPARSE_POINT, nullptr));
    CHECK(h);
    CHECK(permissions.matches(h.value));
    DWORD written = 0;
    CHECK(WriteFile(h.value, "abc", 3, &written, nullptr));
    CHECK(FlushFileBuffers(h.value));
    CHECK(discard(h.value));
  }
  CHECK(write_atomic(probe, "first", false));
  CHECK(write_atomic(probe, "second"));
  CHECK(scoped(probe) && read_file(probe) == "second");

  using namespace vibe::quic::detail;
  std::string saved;
  CHECK(load_trimmed_hex_file(key, saved) && saved == "0123abcd");
  CHECK(!persist_pkcs8_hex_atomically(key, "cafecafe"));
  CHECK(read_file(key) == "0123abcd\n");
  CHECK(vibe::host_daemon::win_session::save_state(state, "updated"));
  CHECK(!present(staging) && scoped(state) && read_file(state) == "updated");
  {
    Handle reader(CreateFileW(state.c_str(), GENERIC_READ, FILE_SHARE_READ, nullptr,
                              OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr));
    CHECK(reader);
    CHECK(!write_atomic(state, "must not replace a locked file"));
  }
  CHECK(!present(staging) && scoped(state) && read_file(state) == "updated");
  CHECK(_wputenv_s(L"VIBE_HOST_CONFIG_DIR", dir.c_str()) == 0);
  CHECK(vibe::host_daemon::win_session::resolve_shared_host_config_dir({}, false) == dir);
  CHECK(platf::display_recovery::shared_display_state_dir() == dir);
  platf::display_recovery::write_cross_session_display_state(platf::display_recovery::CrossSessionDisplayMode::Clean);
  CHECK(scoped(dir, true) && scoped(key) && scoped(state));
  CHECK(prepare_directory(dir, user_sid()));
  CHECK(scoped(dir / L"privacy_display_state.bin"));

  bool rejected = false;
  try {
    (void) private_directory(fixture.root, true);
  } catch (const std::runtime_error &) {
    rejected = true;
  }
  CHECK(rejected);

  const auto fresh = fixture.root / L"new-host";
  CHECK(prepare_directory(fresh, user_sid()) && scoped(fresh, true));
  CHECK(persist_pkcs8_hex_atomically(fresh / key.filename(), "4567abcd"));
  CHECK(scoped(fresh / key.filename()));
  migrate_profile(fresh, dir);
  CHECK(!present(fresh / state.filename()));
  const auto migrated = fixture.root / L"migrated";
  CHECK(prepare_directory(migrated, user_sid()));
  migrate_profile(migrated, dir);
  CHECK(scoped(migrated / key.filename()) && scoped(migrated / state.filename()));
  CHECK(read_file(migrated / key.filename()) == "0123abcd\n");
  CHECK(read_file(migrated / state.filename()) == "updated");
  CHECK(write_atomic(migrated / state.filename(), "current"));
  migrate_profile(migrated, dir);
  CHECK(read_file(migrated / state.filename()) == "current");

  // A handoff descriptor is rebuilt, never merged with the outgoing grant.
  // Compare in memory so a normal user can run this without changing tokens.
  const auto role = [](const std::wstring &account, const std::wstring &check) {
    Permissions policy(account);
    auto attrs = policy.attributes();
    LPWSTR value = nullptr;
    if (!ConvertSecurityDescriptorToStringSecurityDescriptorW(attrs.lpSecurityDescriptor,
         SDDL_REVISION_1, DACL_SECURITY_INFORMATION, &value, nullptr)) throw std::runtime_error("SDDL");
    LocalAllocation release(value, LocalFree);
    return std::wstring_view(value).find(check) != std::wstring_view::npos;
  };
  const std::wstring first = L"S-1-5-21-111-222-333-1001", second = L"S-1-5-21-111-222-333-1002";
  CHECK(role(first, first) && !role(first, second));
  CHECK(role(second, second) && !role(second, first));
  CHECK(!role(L"S-1-5-18", first) && !role(L"S-1-5-18", second));

  // Exercise pre-login and post-login ACLs in memory, then signal a private
  // fixture event using the same access as the service and the NSIS updater.
  namespace session = vibe::host_daemon::win_session;
  for (const auto &sid : {first, second, std::wstring(L"S-1-5-18")}) {
    const auto permissions = session::stop_event_permissions(sid);
    CHECK(stop_policy(permissions.get(), sid));
  }
  const auto name = L"Local\\VVRemoteAclFixture-" + fixture.root.filename().wstring();
  const auto permissions = session::stop_event_permissions(user_sid());
  Handle waiter(session::create_named_stop_event(name, permissions.get()));
  CHECK(waiter && WaitForSingleObject(waiter.value, 0) == WAIT_TIMEOUT);
  PSECURITY_DESCRIPTOR actual = nullptr;
  CHECK(GetSecurityInfo(waiter.value, SE_KERNEL_OBJECT, DACL_SECURITY_INFORMATION,
                        nullptr, nullptr, nullptr, nullptr, &actual) == ERROR_SUCCESS);
  LocalAllocation release(actual, LocalFree);
  CHECK(stop_policy(actual, user_sid()));
  Handle signal(OpenEventW(EVENT_MODIFY_STATE, FALSE, name.c_str()));
  CHECK(signal && SetEvent(signal.value));
  CHECK(WaitForSingleObject(waiter.value, 0) == WAIT_OBJECT_0);
  return 0;
} catch (const std::exception &error) {
  std::fprintf(stderr, "Host ACL fixture failed: %s\n", error.what());
  return 1;
}
