#include "stage_clipboard.h"
#include <cstdlib>
#include <iostream>
#include <chrono>
#include <condition_variable>
#include <mutex>
#include <string>
#include <thread>
#include <vector>

#define CHECK(x) do { if (!(x)) { std::cerr << "clipboard check failed, line " << __LINE__ << '\n'; std::abort(); } } while (false)

namespace {
  std::mutex g_mu;
  std::condition_variable g_cv;
  bool g_release = false;
  int g_started = 0;
  int g_return_code = 0;
  std::vector<std::string> g_sent;
}

namespace vibe::clipboard {
  struct Listener::Impl {};
  Listener::Listener(std::function<void()>) : impl_(std::make_unique<Impl>()) {}
  Listener::~Listener() = default;
  bool Listener::ready() const noexcept { return false; }
  std::optional<std::string> read_text(bool) { return std::nullopt; }
  bool write_text(std::string_view, bool) { return false; }
}

extern "C" {
  int vibe_client_send_clipboard_utf8(uint64_t, const char *utf8_text) {
    std::unique_lock<std::mutex> lock(g_mu);
    ++g_started;
    g_sent.emplace_back(utf8_text ? utf8_text : "");
    g_cv.notify_all();
    CHECK(g_cv.wait_for(lock, std::chrono::seconds(3), [] { return g_release; }));
    return g_return_code;
  }

  int32_t vibe_client_clipboard_subscribe(uint64_t, int32_t) { return 0; }
  char *vibe_client_receive_clipboard(uint64_t, int32_t) { return nullptr; }
  void vibe_free_string(char *) {}
}

int main() {
  using namespace std::chrono_literals;
  using Clock = std::chrono::steady_clock;

  {
    vibe::stage::StageClipboard clip(42U);

    // Reject invalid input before dispatching any FFI call.
    CHECK(!clip.send_text_async(""));
    CHECK(!clip.send_text_async(std::string("a\0b", 3)));
    CHECK(!clip.send_text_async(std::string(vibe::clipboard::max_text_bytes + 1, 'x')));

    // Dispatch while vibe_client_send_clipboard_utf8 is blocked (congested link).
    const auto t0 = Clock::now();
    std::string source = "first-payload";
    CHECK(clip.send_text_async(source));
    source.assign("overwritten");
    const auto elapsed = Clock::now() - t0;
    CHECK(elapsed < 100ms && "send_text_async must not block the caller thread");

    // Wait until the worker enters vibe_client_send_clipboard_utf8.
    {
      std::unique_lock<std::mutex> lock(g_mu);
      CHECK(g_cv.wait_for(lock, 2s, [] { return g_started == 1; }));
    }

    // Single-in-flight: a second click while the first upload is blocked returns false immediately.
    const auto t1 = Clock::now();
    CHECK(!clip.send_text_async("dropped-while-busy"));
    clip.transfer(true);
    CHECK(Clock::now() - t1 < 50ms);

    // Unblock the first upload and wait for result == 1.
    {
      std::lock_guard<std::mutex> lock(g_mu);
      g_release = true;
    }
    g_cv.notify_all();

    const auto deadline = Clock::now() + 2s;
    while (clip.result() == 0 && Clock::now() < deadline) {
      std::this_thread::sleep_for(2ms);
    }
    CHECK(clip.result() == 1);

    // Once completed, a subsequent upload is accepted and reports failure (-2) when FFI fails.
    {
      std::lock_guard<std::mutex> lock(g_mu);
      g_return_code = -1;
    }
    CHECK(clip.send_text_async("second-payload"));
    const auto deadline2 = Clock::now() + 2s;
    while (clip.result() == 0 && Clock::now() < deadline2) {
      std::this_thread::sleep_for(2ms);
    }
    CHECK(clip.result() == -2);

    // Rebinding to 0 rejects sends cleanly.
    clip.rebind(0U, false);
    CHECK(!clip.send_text_async("no-client"));
  }

  CHECK(g_sent.size() == 2);
  CHECK(g_sent[0] == "first-payload");
  CHECK(g_sent[1] == "second-payload");
  return 0;
}
