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
      const auto text = clipboard::read_text(automatic);
      return cli != 0U && text && !closing_ && (!automatic || requested_) &&
             vibe_client_send_clipboard_utf8(cli, text->c_str()) == 0;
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
            char *text = vibe_client_receive_clipboard(cli, 1);
            if (!text) break;
            if (requested_ && !closing_ && !clipboard::write_text(text, true)) result_ = -2;
            vibe_free_string(text);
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
          char *text = vibe_client_receive_clipboard(cli, 0);
          result_ = text && !closing_ && clipboard::write_text(text, true) ? 2 : -2;
          if (text) vibe_free_string(text);
        }
      });
    }

    bool send_text_async(std::string text) {
      const uint64_t cli = client_.load();
      if (!cli || text.empty() || (manual_.valid() &&
          manual_.wait_for(std::chrono::seconds(0)) != std::future_status::ready)) return false;
      result_ = 0;
      manual_ = std::async(std::launch::async, [this, cli, text = std::move(text)] {
        result_ = !closing_ && vibe_client_send_clipboard_utf8(cli, text.c_str()) == 0 ? 1 : -2;
      });
      return true;
    }
  };
}
