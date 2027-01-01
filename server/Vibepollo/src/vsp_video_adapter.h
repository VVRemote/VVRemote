#pragma once

#include <algorithm>
#include <chrono>
#include <cstdint>

#include "vibe_abr/vibe_target_abr.h"

namespace vibe::standalone {
  // One instance per encoder stream, used only by the video broadcast thread.
  // A VSP admission failure must not suppress the separate RTP delivery.
  class VideoSender {
  public:
    template<class Send, class RequestIdr>
    void submit(std::uint64_t media_session, bool idr, std::chrono::steady_clock::time_point now,
                Send &&send, RequestIdr &&request_idr) {
      if (media_session != media_session_) {
        media_session_ = media_session;
        need_idr_ = true;
        retry_at_ = {};
      }
      if (!media_session) return;

      // Zero includes superseded frames. A negative result can follow a
      // partial send. Neither supplies a reference for subsequent deltas.
      if ((idr || !need_idr_) && send() > 0) {
        need_idr_ = false;
        retry_at_ = {};
        return;
      }
      need_idr_ = true;
      if (now >= retry_at_) {
        request_idr();
        // Coalesce frames already in the encoder queue, but retry a lost IDR.
        retry_at_ = now + std::chrono::milliseconds(180);
      }
    }

  private:
    std::uint64_t media_session_ = 0;
    bool need_idr_ = true;
    std::chrono::steady_clock::time_point retry_at_ {};
  };

  // Keep the negotiated encoder ceiling separate from both the wire budget
  // and the current ABR rate. A rejected live change must reach the next
  // encoder constructor, which always starts with an IDR.
  template<class Encoder>
  [[nodiscard]] bool requires_encoder_rebuild(Encoder &encoder, int &bitrate_kbps, int ceiling_kbps,
                                              const abr::EncoderReconfigureDirective &directive,
                                              std::int64_t frame_nr = 0) {
    if (directive.update_bitrate && directive.new_bitrate_kbps && ceiling_kbps > 0) {
      const auto target = static_cast<int>(std::min<std::uint32_t>(directive.new_bitrate_kbps, ceiling_kbps));
      if (target != bitrate_kbps) {
        bitrate_kbps = target;
        if (!encoder.set_bitrate(target)) return true;
      }
    }
    if (directive.recovery_kind == abr::RecoveryDirectiveKind::LtrDirectedPFrame) {
      if constexpr (requires {
        encoder.request_ltr_repair(
          directive.repair_ltr_slot,
          static_cast<std::int64_t>(directive.repair_ltr_frame_id),
          frame_nr
        );
      }) {
        if (!encoder.request_ltr_repair(
              directive.repair_ltr_slot,
              static_cast<std::int64_t>(directive.repair_ltr_frame_id),
              frame_nr)) {
          encoder.request_idr_frame();
        }
      } else {
        encoder.request_idr_frame();
      }
    } else if (directive.recovery_kind != abr::RecoveryDirectiveKind::None) {
      encoder.request_idr_frame();
    }
    return false;
  }
}  // namespace vibe::standalone
