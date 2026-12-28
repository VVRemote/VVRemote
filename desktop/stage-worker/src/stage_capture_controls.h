#pragma once
#if defined(VIBE_HAS_SDL2) && defined(VIBE_HAS_DEAR_IMGUI)

#include "stage_local_capture.h"
#include "stage_chroma.h"
#include "stage_session_panel.h"
#include <algorithm>
#include <array>
#include <chrono>
#include <exception>
#include <memory>

namespace vibe::stage {
  // The window and the decoder share a thread. Keep the worker and packet
  // taps dormant until the user actually asks to save media.
  class StageCaptureControls {
    using Clock = std::chrono::steady_clock;
    using Kind = CaptureNotice::Kind;
    enum class Recording { Idle, Waiting, Active, Saving };
    StageFfmpegVideoDecoder &decoder_;
    VspStreamTransport &transport_;
    const StagePreferences &prefs_;
    std::unique_ptr<StageLocalCapture> worker_;
    Recording recording_ = Recording::Idle;
    struct Message { CaptureNotice notice; Clock::time_point until {}; };
    std::array<Message, 2> messages_ {};
    Clock::time_point record_deadline_ {}, screenshot_deadline_ {};
    bool waiting_frame_ = false, saving_png_ = false, with_audio_ = false;
    uint32_t width_ = 0, height_ = 0;
    uint8_t codec_ = 0;

    bool stream_audio() const {
      return prefs_.privacy_screen || prefs_.audio_output_code() != 1U;
    }

    bool requested() const {
      return recording_ == Recording::Waiting || recording_ == Recording::Active;
    }

    void notify(CaptureNotice result) {
      // Stopping a recording while a PNG is still saving must show both results.
      const bool shot = result.kind == Kind::ScreenshotSaved || result.kind == Kind::ScreenshotFailed;
      if (shot) saving_png_ = waiting_frame_ = false;
      messages_[shot ? 0 : 1] = {std::move(result), Clock::now() + std::chrono::seconds(5)};
    }

    void refresh() const {
#if defined(VIBE_WITH_VSP_QUIC_FFI)
      (void)vibe_client_request_video_repair(transport_.raw_client_handle());
#endif
    }

    void stop(bool cancel = false) {
      if (!requested()) return;
      decoder_.set_packet_tap({});
      worker_->stop_recording(cancel);
      recording_ = Recording::Saving;
    }

    void toggle_recording(const DecodedVideoSurface *frame) {
      if (requested()) {
        stop(recording_ == Recording::Waiting);
        return;
      }
      with_audio_ = stream_audio();
      codec_ = decoder_.active_codec_code();
      const auto fps = std::max(1U, (transport_.active_fps_x100() + 50U) / 100U);
      if (!frame || frame->logical_width || !worker_->start_recording(prefs_.download_dir,
          frame->width, frame->height, fps, static_cast<CaptureVideoCodec>(codec_), with_audio_)) {
        notify({Kind::RecordingFailed, {}});
        return;
      }
      width_ = transport_.active_width();
      height_ = transport_.active_height();
      recording_ = Recording::Waiting;
      record_deadline_ = Clock::now() + std::chrono::seconds(5);
      decoder_.set_packet_tap([this, yuv444 = decoder_.active_yuv444()](
          const uint8_t *data, size_t size, uint64_t pts, bool key) {
        // Remux the original samples, keeping a single chroma profile per track.
        if (decoder_.active_codec_code() != codec_ || plan_uses_yuv444(transport_.plan()) != yuv444)
          worker_->stop_recording();
        else worker_->enqueue_video_packet(data, size, pts, key);
      });
      // A static desktop may otherwise never send an independent frame.
      refresh();
    }

    static const char *notice_text(const CaptureNotice &notice) {
      namespace ui = ::vv::ui;
      switch (notice.kind) {
        case Kind::ScreenshotSaved: return ui::session_screenshot_saved();
        case Kind::ScreenshotFailed: return ui::session_screenshot_failed();
        case Kind::RecordingSaved: return ui::session_record_saved();
        case Kind::RecordingFailed:
          return notice.path.empty() ? ui::session_record_failed() : ui::session_record_partial();
        case Kind::RecordingCancelled: return ui::session_record_cancelled();
        default: return nullptr;
      }
    }

  public:
    StageCaptureControls(StageFfmpegVideoDecoder &decoder, VspStreamTransport &transport,
                         const StagePreferences &prefs)
      : decoder_(decoder), transport_(transport), prefs_(prefs) {}

    ~StageCaptureControls() { stop(); }

    void stream_ended() {
      stop();
      if (waiting_frame_) notify({Kind::ScreenshotFailed, {}});
    }

    bool wants_audio() const { return requested() && with_audio_; }

    void audio_packet(const uint8_t *opus, size_t size) {
      const auto now = Clock::now().time_since_epoch();
      const auto pts = std::chrono::duration_cast<std::chrono::microseconds>(now).count();
      worker_->enqueue_audio_packet(opus, size, static_cast<uint64_t>(pts));
    }

    bool tick(Clock::time_point now) {
      bool redraw = false;
      for (auto &message : messages_) {
        if (message.notice.kind != Kind::None && now >= message.until) {
          message = {};
          redraw = true;
        }
      }
      if (!worker_) return redraw;
      if (waiting_frame_ && now >= screenshot_deadline_) {
        notify({Kind::ScreenshotFailed, {}});
        redraw = true;
      }
      const auto before = recording_;
      if (requested()) {
        if (width_ != transport_.active_width() || height_ != transport_.active_height() ||
            !worker_->recording_requested()) stop();
        else if (worker_->is_recording()) recording_ = Recording::Active;
        else if (now >= record_deadline_) stop();
      }
      if (recording_ == Recording::Saving && !worker_->finalizing()) recording_ = Recording::Idle;
      auto result = worker_->take_notice();
      if (result.kind != Kind::None) {
        notify(std::move(result));
        redraw = true;
      }
      return redraw || before != recording_;
    }

    panel::CaptureActions actions(const DecodedVideoSurface *frame, bool ready) const {
      namespace ui = ::vv::ui;
      panel::CaptureActions actions;
      actions.requested = requested();
      actions.recording = recording_ == Recording::Active;
      actions.with_audio = requested() ? with_audio_ : stream_audio();
      if (!ready || !frame) {
        actions.waiting_for_video = true;
        actions.screenshot_disabled = ui::session_capture_wait();
        if (!requested()) actions.record_disabled = actions.screenshot_disabled;
        return actions;
      }
      if (saving_png_ || waiting_frame_) actions.screenshot_disabled = ui::session_screenshot_pending();
      else if (frame->hdr_pq || frame->bt2020) actions.screenshot_disabled = ui::session_screenshot_hdr();
      if (!requested()) {
        static const bool available = StageLocalCapture::recording_available();
        if (recording_ == Recording::Saving) actions.record_disabled = ui::session_record_saving();
        else if (!available) actions.record_disabled = ui::session_record_unavailable();
        else if (frame->logical_width) actions.record_disabled = ui::session_record_compressed();
      }
      return actions;
    }

    // Run after admission/present on the device thread. A desktop patch is
    // drawn separately from the decoder surface. Ask once for a complete
    // picture rather than saving the stale base underneath the patch.
    bool after_present(const panel::Changes &changes, const DecodedVideoSurface *frame,
                       bool fresh, bool patched) {
      if (!changes.screenshot && !changes.record && !(waiting_frame_ && fresh && frame)) return false;
      try {
        if (!worker_) worker_ = std::make_unique<StageLocalCapture>();
        if (changes.record) toggle_recording(frame);
        if (changes.screenshot || (waiting_frame_ && fresh && frame)) {
          if (!frame || patched) {
            waiting_frame_ = true;
            screenshot_deadline_ = Clock::now() + std::chrono::seconds(5);
            refresh();
          } else {
            waiting_frame_ = false;
            DecodedVideoSurface scratch;
            const auto *image = decoder_.screenshot_surface(scratch);
            saving_png_ = image && worker_->enqueue_screenshot(*image, prefs_.download_dir);
            if (!saving_png_) notify({Kind::ScreenshotFailed, {}});
          }
        }
      } catch (const std::exception &) {
        if (changes.record) stop();
        notify({changes.record ? Kind::RecordingFailed : Kind::ScreenshotFailed, {}});
      }
      return true;
    }

    bool visible() const {
      return recording_ != Recording::Idle || waiting_frame_ || saving_png_ ||
             messages_[0].notice.kind != Kind::None || messages_[1].notice.kind != Kind::None;
    }

    void draw(int width, int height) const {
      if (!visible()) return;
      namespace ui = ::vv::ui;
      const float f = ImGui::GetFontSize();
      ImGui::SetNextWindowPos({.7f*f, std::max(f, height - 4.f*f)}, ImGuiCond_Always, {0,1});
      ImGui::SetNextWindowBgAlpha(.94f);
      if (ImGui::Begin("##capture_status", nullptr, ImGuiWindowFlags_NoDecoration |
            ImGuiWindowFlags_AlwaysAutoResize | ImGuiWindowFlags_NoInputs |
            ImGuiWindowFlags_NoFocusOnAppearing | ImGuiWindowFlags_NoSavedSettings)) {
        ImGui::PushTextWrapPos(ImGui::GetCursorPosX() + std::clamp(width - 4.f*f, 6.f*f, 30.f*f));
        if (recording_ == Recording::Active) {
          const auto p = ImGui::GetCursorScreenPos();
          ImGui::GetWindowDrawList()->AddCircleFilled({p.x+.35f*f,p.y+.5f*f}, .28f*f, IM_COL32(225,55,65,255));
          ImGui::Dummy({.7f*f,f});
          ImGui::SameLine();
          ImGui::TextUnformatted(ui::session_recording_badge());
        } else if (recording_ == Recording::Waiting) ImGui::TextUnformatted(ui::session_record_wait());
        else if (recording_ == Recording::Saving) ImGui::TextUnformatted(ui::session_record_saving());
        if (saving_png_ || waiting_frame_) ImGui::TextUnformatted(ui::session_screenshot_pending());
        for (const auto &message : messages_) {
          if (const auto *text = notice_text(message.notice)) {
            ImGui::TextUnformatted(text);
            if (!message.notice.path.empty()) ImGui::TextUnformatted(message.notice.path.c_str());
          }
        }
        ImGui::PopTextWrapPos();
      }
      ImGui::End();
    }
  };
}
#endif
