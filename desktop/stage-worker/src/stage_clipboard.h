#pragma once
#include "clipboard_platform.h"
#include "src/vibe_quic/vibe_quic_ffi.h"
#include <atomic>
#include <future>
#include <thread>

namespace vibe::stage {
  // One blocking stream reader plus the OS change listener. The render loop
  // never polls a clipboard and never waits for an upload acknowledgement.
  class StageClipboard {
    std::atomic<uint64_t> client_;
    std::atomic<bool> requested_ {false};
    std::atomic<bool> receiving_ {false};
    std::atomic<bool> closing_ {false};
    std::atomic<int> result_ {0};
    std::thread reader_;
    std::future<void> manual_;

    bool send(bool automatic) {
      const uint64_t cli = client_.load();
      const auto payload = clipboard::read_payload(automatic);
      return cli != 0U && payload && !payload->data.empty() && !closing_ &&
             (!automatic || requested_) &&
             vibe_client_send_clipboard_payload(
               cli, payload->mime_type.c_str(), payload->data.data(), payload->data.size()
             ) == 0;
    }

    static bool apply_remote(const VibeClipboardPayload &raw) {
      if (!raw.mime_type || !raw.data || raw.len == 0) return false;
      clipboard::ClipboardPayload payload;
      payload.mime_type = raw.mime_type;
      payload.data.assign(raw.data, raw.data + raw.len);
      return clipboard::write_payload(payload, true);
    }

    void listen() {
      const uint64_t cli = client_.load();
      bool accepted = cli != 0U && requested_ && vibe_client_clipboard_subscribe(cli, 1) == 0;
      if (accepted && requested_) {
        clipboard::Listener changes([this] {
          if (requested_ && receiving_) (void)send(true);
        });
        if (changes.ready()) {
          receiving_ = true;
          while (requested_) {
            VibeClipboardPayload raw {};
            if (vibe_client_receive_clipboard_payload(cli, 1, &raw) != 0) break;
            if (requested_ && !closing_ && !apply_remote(raw)) result_ = -2;
            vibe_free_clipboard_payload(&raw);
          }
        }
      }
      receiving_ = false;
      if (accepted) (void)vibe_client_clipboard_subscribe(cli, 0);
      if (requested_.exchange(false)) result_ = -1;
    }

  public:
    explicit StageClipboard(uint64_t client): client_(client) {}
    ~StageClipboard() {
      closing_ = true;
      enable(false);
      if (manual_.valid()) manual_.wait();
    }
    bool enabled() const { return requested_; }
    bool ready() const { return receiving_; }
    int result() const { return result_; }
    void enable(bool active) {
      if (active == requested_ && active) return;
      requested_ = false;
      if (reader_.joinable()) {
        if (const uint64_t cli = client_.load(); cli != 0U) {
          (void)vibe_client_clipboard_subscribe(cli, 0);
        }
        reader_.join();
      }
      result_ = 0;
      if (!active || client_.load() == 0U) return;
      requested_ = true;
      reader_ = std::thread([this] { listen(); });
    }

    void rebind(uint64_t next_client, bool active) {
      enable(false);
      client_.store(next_client);
      if (active && next_client != 0U) {
        enable(true);
      }
    }

    void transfer(bool upload) {
      const uint64_t cli = client_.load();
      if (!cli || (manual_.valid() &&
          manual_.wait_for(std::chrono::seconds(0)) != std::future_status::ready)) return;
      result_ = 0;
      manual_ = std::async(std::launch::async, [this, upload, cli] {
        if (upload) {
          result_ = send(false) ? 1 : -2;
        } else {
          VibeClipboardPayload raw {};
          const bool ok = vibe_client_receive_clipboard_payload(cli, 0, &raw) == 0;
          result_ = ok && !closing_ && apply_remote(raw) ? 2 : -2;
          if (ok) vibe_free_clipboard_payload(&raw);
        }
      });
    }
  };
}
