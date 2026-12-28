// Only synthetic files under a fresh per-process temporary directory.
#include "host_win_session.h"
#include "src/vibe_quic/vibe_quic_ffi_loader.h"

#include <fstream>
#include <iterator>
#include <thread>

namespace fs = std::filesystem;
namespace session = vibe::host_daemon::win_session;
using namespace vibe::host_storage;
using namespace vibe::quic::detail;

#define CHECK(condition) do { \
  if (!(condition)) { \
    std::fprintf(stderr, "Host state test failed at %d: %s\n", __LINE__, #condition); \
    return 1; \
  } \
} while (false)

struct Fixture {
  Path root;
  Fixture() {
    auto temp = (fs::temp_directory_path() / "vv-file-test-XXXXXX").string();
    if (!::mkdtemp(temp.data())) throw std::runtime_error("Cannot prepare fixture");
    root = temp;
  }
  ~Fixture() {
    std::error_code ec;
    fs::remove_all(root, ec);
  }
};

static bool owned(const Path &path, mode_t mode = 0600) {
  struct stat st {};
  return ::lstat(path.c_str(), &st) == 0 && st.st_uid == ::geteuid() &&
         (st.st_mode & 07777) == mode && (mode == 0700 ? S_ISDIR(st.st_mode) : S_ISREG(st.st_mode));
}

int main() try {
  Fixture fixture;
  CHECK(::unsetenv("VIBE_HOST_CONFIG_DIR") == 0);
  CHECK(::setenv("TMPDIR", fixture.root.c_str(), 1) == 0);
  ::umask(0);  // Do not rely on a restrictive shell or service umask.
  const auto dir = fixture.root / "vvremote";
  const auto state = dir / "host_daemon_state.json";
  const auto key = dir / "host_identity.pkcs8";
  const Path tmp = state.string() + ".tmp", pending = key.string() + ".new";
  const std::string saved = R"({"host_enabled":false,"clients":[{"display_name":"fixture"}]})";
  const auto fallback = session::resolve_shared_host_config_dir(dir, false);
  CHECK(fallback == fixture.root / ("vvremote-" + std::to_string(::geteuid())) && owned(fallback, 0700));
  CHECK(fs::create_directory(dir));
  std::ofstream(state) << saved;
  std::ofstream(key) << "0123ABCD\n";
  std::ofstream(tmp) << "interrupted";
  std::ofstream(pending) << "unfinished";
  for (const auto &file : {state, key, tmp, pending}) CHECK(::chmod(file.c_str(), 0644) == 0);
  CHECK(::chmod(dir.c_str(), 0755) == 0);
  const auto isolated = session::resolve_shared_host_config_dir(dir, true);
  CHECK(isolated.parent_path() == fixture.root && isolated != dir && owned(isolated, 0700));
  CHECK(owned(state, 0644) && owned(key, 0644));
  CHECK(session::resolve_shared_host_config_dir(dir, false) == dir);
  CHECK(owned(dir, 0700) && owned(state) && owned(key) && owned(tmp) && owned(pending));
  CHECK(read_file(state) == saved && read_file(key) == "0123ABCD\n");
  CHECK(read_file(tmp) == "interrupted" && read_file(pending) == "unfinished");
  std::string hex;
  CHECK(load_trimmed_hex_file(key, hex) && hex == "0123abcd");
  CHECK(!persist_pkcs8_hex_atomically(key, "99998888"));
  CHECK(read_file(key) == "0123ABCD\n");
  CHECK(!session::save_state(state, "") && read_file(state) == saved);
  CHECK(session::save_state(state, "{}") && owned(state) && read_file(state) == "{}");
  CHECK(read_file(tmp) == "interrupted");
  CHECK(::setenv("VIBE_HOST_CONFIG_DIR", dir.c_str(), 1) == 0);
  CHECK(session::resolve_shared_host_config_dir({}, false) == dir);

  const auto fresh = fixture.root / "new host";
  CHECK(::setenv("VIBE_HOST_CONFIG_DIR", fresh.c_str(), 1) == 0);
  CHECK(session::resolve_shared_host_config_dir({}, false) == fresh && owned(fresh, 0700));
  const auto fresh_state = fresh / state.filename(), fresh_key = fresh / key.filename();
  CHECK(!read_file(fresh_state) && !present(fresh_key));
  CHECK(session::save_state(fresh_state, saved) && owned(fresh_state));
  bool first = false;
  std::thread another([&] { first = persist_pkcs8_hex_atomically(fresh_key, "a1b2c3d4"); });
  const bool second = persist_pkcs8_hex_atomically(fresh_key, "abcd1234");
  another.join();
  CHECK(first != second && owned(fresh_key));
  CHECK(load_trimmed_hex_file(fresh_key, hex) && hex == (first ? "a1b2c3d4" : "abcd1234"));
  CHECK(read_file(fresh_state) == saved);
  CHECK(std::distance(fs::directory_iterator(fresh), fs::directory_iterator{}) == 2);

  const auto incomplete = isolated / key.filename();
  std::ofstream(incomplete) << " \n";
  CHECK(!load_trimmed_hex_file(incomplete, hex) && owned(incomplete));
  CHECK(!persist_pkcs8_hex_atomically(incomplete, "22224444") && read_file(incomplete) == " \n");
  return 0;
} catch (const std::exception &error) {
  std::fprintf(stderr, "Host file fixture failed: %s\n", error.what());
  return 1;
}
