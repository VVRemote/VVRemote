/**
 * @file src/vibe_quic/vsp_uplink_mic_decoder.h
 * @brief Zero-UB C++23 VSP/1 v1.2 Uplink Microphone Decoder & Bounded Host Audio Sink (< 405 lines):
 *        - Explicit `VSP_MIC_FLAG_CODEC_G711_VM (0x10)` flag discrimination eliminating `0.734%` Opus TOC
 *          `0x56 0x4D` magic-byte collision: routes to `"VM"` `164 B` ITU-T G.711 mu-law ONLY when
 *          `(pkt.info.flags & VSP_MIC_FLAG_CODEC_G711_VM) != 0` and always routes non-flagged payloads to Opus!
 *        - Bit-exact `"VM"` `164 B` ITU-T G.711 mu-law (`16 kHz` -> `48 kHz` 3x upsampled) speech decoder
 *          matching Android `VibeDuplexMicController::packFilteredSpeechEnvelopeZeroAlloc` & `muLawToLinear16`
 *        - RFC 6716 `48 kHz` mono Opus decoder (`libopus` when `VIBE_UPLINK_WITH_LIBOPUS` is active, or callback)
 *        - Host AEC reference metadata tracking + bounded 1-second (`48,000` sample) `48 kHz` s16le ring buffer
 */
#pragma once

#include <algorithm>
#include <array>
#include <bit>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <functional>
#include <mutex>
#include <span>

#include "vibe_quic_runtime.h"

#if defined(VIBE_UPLINK_WITH_LIBOPUS) && __has_include(<opus/opus.h>)
  #include <opus/opus.h>
  #define VIBE_HAS_NATIVE_LIBOPUS_DECODER 1
#endif

namespace vibe::audio {

  inline constexpr std::size_t kVmEnvelopeBytes = 164U;
  inline constexpr std::size_t kVmHeaderBytes = 4U;
  inline constexpr std::size_t kVmMuLawPayloadBytes = 160U;
  inline constexpr uint8_t kVmMagic0 = 0x56U;  // 'V'
  inline constexpr uint8_t kVmMagic1 = 0x4DU;  // 'M'
  inline constexpr uint16_t kVmMax48kSamples = 480U;
  inline constexpr std::size_t kMaxDecoded48kFrameSamples = 2880U;  // 60 ms @ 48 kHz max Opus frame
  inline constexpr std::size_t kDefaultMicRingCapacitySamples = 48000U;  // 1.0 s @ 48 kHz mono

  enum class UplinkCodecKind : uint8_t {
    VmMuLaw16k = 1,
    Opus48k = 2,
  };

  /// Bit-exact ITU-T G.711 mu-law -> 16-bit signed linear PCM matching `VibeDuplexMicController::muLawToLinear16`.
  [[nodiscard]] constexpr int16_t mulaw_to_linear16_exact(uint8_t ulaw_byte) noexcept {
    const uint32_t u = (~static_cast<uint32_t>(ulaw_byte)) & 0xFFU;
    const uint32_t sign = u & 0x80U;
    const uint32_t exponent = (u >> 4U) & 0x07U;
    const uint32_t mantissa = u & 0x0FU;
    const int32_t sample = static_cast<int32_t>((((mantissa << 3U) + 0x84U) << exponent) - 0x84U);
    return static_cast<int16_t>(sign != 0U ? -sample : sample);
  }

  inline constexpr std::array<int16_t, 256> kMuLawToLinear16Lut = []() consteval {
    std::array<int16_t, 256> lut {};
    for (std::size_t i = 0; i < 256U; ++i) {
      lut[i] = mulaw_to_linear16_exact(static_cast<uint8_t>(i));
    }
    return lut;
  }();

  [[nodiscard]] constexpr int16_t mulaw_to_linear16(uint8_t ulaw_byte) noexcept {
    return kMuLawToLinear16Lut[ulaw_byte];
  }

  /// Bit-exact 16-bit signed linear PCM -> ITU-T G.711 mu-law matching `VibeDuplexMicController::linear16ToMuLaw`.
  [[nodiscard]] constexpr uint8_t linear16_to_mulaw(int16_t pcm) noexcept {
    constexpr int32_t kBias = 0x84;
    constexpr int32_t kClip = 32635;
    int32_t s = static_cast<int32_t>(pcm);
    int32_t sign = 0;
    if (s < 0) {
      s = -s;
      sign = 0x80;
    }
    if (s > kClip) {
      s = kClip;
    }
    s += kBias;
    const uint32_t shifted = (static_cast<uint32_t>(s) >> 7U) & 0xFFU;
    const int32_t exponent = (shifted == 0U) ? 0 : (7 - (std::countl_zero(shifted) - 24));
    const int32_t clamped_exp = std::clamp<int32_t>(exponent, 0, 7);
    const int32_t mantissa = (s >> (clamped_exp + 3)) & 0x0F;
    return static_cast<uint8_t>((~(sign | (clamped_exp << 4) | mantissa)) & 0xFF);
  }

  /// Validates the `"VM"` `164 B` wire envelope (`[0x56, 0x4D, u16_le valid_48k <= 480]` + `160 B` G.711 mu-law).
  [[nodiscard]] constexpr bool is_vm_mulaw_envelope(
    std::span<const uint8_t> payload,
    uint16_t *out_valid_48k_samples = nullptr
  ) noexcept {
    if (payload.size() != kVmEnvelopeBytes || payload[0] != kVmMagic0 || payload[1] != kVmMagic1) {
      return false;
    }
    const uint16_t valid_48k = static_cast<uint16_t>(
      static_cast<uint16_t>(payload[2]) | (static_cast<uint16_t>(payload[3]) << 8U)
    );
    if (valid_48k > kVmMax48kSamples) {
      return false;
    }
    if (out_valid_48k_samples != nullptr) {
      *out_valid_48k_samples = valid_48k;
    }
    return true;
  }

  /// Computes Q15 RMS energy (`0..32767`) from interleaved float `[-1.0, 1.0]` host downlink PCM frames.
  [[nodiscard]] inline uint16_t compute_float_pcm_rms_q15(std::span<const float> pcm) noexcept {
    if (pcm.empty()) {
      return 0U;
    }
    double sum_sq = 0.0;
    for (const float sample : pcm) {
      if (std::isfinite(sample)) {
        const double clamped = std::clamp<double>(static_cast<double>(sample), -1.0, 1.0);
        sum_sq += clamped * clamped;
      }
    }
    const double rms = std::sqrt(sum_sq / static_cast<double>(pcm.size()));
    const long scaled = std::lround(rms * 32767.0);
    return static_cast<uint16_t>(std::clamp<long>(scaled, 0L, 32767L));
  }

  /// Computes Q15 RMS energy (`0..32767`) from 16-bit signed linear PCM samples.
  [[nodiscard]] inline uint16_t compute_s16_pcm_rms_q15(std::span<const int16_t> pcm) noexcept {
    if (pcm.empty()) {
      return 0U;
    }
    double sum_sq = 0.0;
    for (const int16_t sample : pcm) {
      const double norm = static_cast<double>(sample) / 32768.0;
      sum_sq += norm * norm;
    }
    const double rms = std::sqrt(sum_sq / static_cast<double>(pcm.size()));
    const long scaled = std::lround(rms * 32767.0);
    return static_cast<uint16_t>(std::clamp<long>(scaled, 0L, 32767L));
  }

  struct DecodedUplinkMicFrame {
    uint64_t session_id = 0;
    uint16_t mic_seq = 0;
    uint8_t wire_flags = 0;
    UplinkCodecKind codec = UplinkCodecKind::Opus48k;
    bool bypass_host_software_aec = true;
    bool has_matched_downlink_ref = false;
    uint32_t matched_downlink_ref_seq = 0;
    uint16_t matched_downlink_rms_q15 = 0;
    uint32_t effective_filter_tail_us = 0;
    uint16_t pcm_16k_count = 0;
    uint16_t pcm_48k_count = 0;
    std::array<int16_t, kVmMuLawPayloadBytes> pcm_16k {};
    std::array<int16_t, kMaxDecoded48kFrameSamples> pcm_48k {};
  };

  struct HostUplinkMicStats {
    uint64_t vm_mulaw_frames_decoded = 0;
    uint64_t opus_frames_decoded = 0;
    uint64_t undecodable_packets_dropped = 0;
    uint64_t total_48k_samples_produced = 0;
    uint64_t ring_overflow_samples_dropped = 0;
    uint64_t host_aec_attenuated_frames = 0;
    uint16_t last_mic_seq = 0;
    uint16_t last_uplink_rms_q15 = 0;
  };

  using OpusDecodeCallback = std::function<int(std::span<const uint8_t> opus_payload, std::span<int16_t> out_pcm_48k)>;
  using UplinkFrameConsumer = std::function<void(const DecodedUplinkMicFrame &)>;

  class HostUplinkMicSink {
  public:
    explicit HostUplinkMicSink(std::size_t ring_capacity_samples = kDefaultMicRingCapacitySamples):
        ring_cap_(std::max<std::size_t>(ring_capacity_samples, kVmMax48kSamples)),
        ring_(ring_cap_, 0) {}

    ~HostUplinkMicSink() {
#if defined(VIBE_HAS_NATIVE_LIBOPUS_DECODER)
      if (opus_decoder_ != nullptr) {
        opus_decoder_destroy(opus_decoder_);
        opus_decoder_ = nullptr;
      }
#endif
    }

    HostUplinkMicSink(const HostUplinkMicSink &) = delete;
    HostUplinkMicSink &operator=(const HostUplinkMicSink &) = delete;

    void set_custom_opus_decoder(OpusDecodeCallback cb) {
      std::lock_guard<std::mutex> lk(mutex_);
      custom_opus_decoder_ = std::move(cb);
    }

    void set_frame_consumer(UplinkFrameConsumer cb) {
      std::lock_guard<std::mutex> lk(mutex_);
      consumer_ = std::move(cb);
    }

    void reset() noexcept {
      std::lock_guard<std::mutex> lk(mutex_);
      bind_locked(0);
      stats_ = {};
    }

    void discard_session(uint64_t session) noexcept {
      std::lock_guard<std::mutex> lk(mutex_);
      if (session_id_ == session) bind_locked(0);
    }

    /// Decodes a VSP/1 `UplinkMicPacket`:
    /// - Routes to `"VM"` `164 B` G.711 mu-law ONLY when `(pkt.info.flags & VSP_MIC_FLAG_CODEC_G711_VM) != 0`.
    /// - Always routes `(pkt.info.flags & VSP_MIC_FLAG_CODEC_G711_VM) == 0` to Opus (zero magic-byte collision).
    bool ingest_packet(const vibe::quic::UplinkMicPacket &pkt, bool host_aec_enabled = true) {
      DecodedUplinkMicFrame frame {};
      UplinkFrameConsumer consumer_copy;

      {
        std::lock_guard<std::mutex> lk(mutex_);
        if (session_id_ != pkt.session_id) bind_locked(pkt.session_id);
        const std::span<const uint8_t> payload(pkt.opus_payload.data(), pkt.opus_payload.size());
        if (payload.empty()) {
          ++stats_.undecodable_packets_dropped;
          return false;
        }

        frame.session_id = pkt.session_id;
        frame.mic_seq = pkt.info.mic_seq;
        frame.wire_flags = pkt.info.flags;
        frame.bypass_host_software_aec = (pkt.info.bypass_host_software_aec != 0U);
        frame.has_matched_downlink_ref = (pkt.info.has_matched_downlink_ref != 0U);
        frame.matched_downlink_ref_seq = pkt.info.matched_downlink_ref_seq;
        frame.matched_downlink_rms_q15 = pkt.info.matched_downlink_rms_q15;
        frame.effective_filter_tail_us = pkt.info.effective_filter_tail_us;

        const bool seq_contiguous =
          has_last_seq_ && (static_cast<uint16_t>(last_seq_ + 1U) == pkt.info.mic_seq);

        if ((pkt.info.flags & VSP_MIC_FLAG_CODEC_G711_VM) != 0U) {
          uint16_t valid_48k = 0;
          if (!is_vm_mulaw_envelope(payload, &valid_48k)) {
            ++stats_.undecodable_packets_dropped;
            return false;
          }
          frame.codec = UplinkCodecKind::VmMuLaw16k;
          const uint16_t valid_16k = static_cast<uint16_t>((valid_48k + 2U) / 3U);
          frame.pcm_16k_count = valid_16k;
          frame.pcm_48k_count = valid_48k;

          for (uint16_t i = 0; i < valid_16k; ++i) {
            frame.pcm_16k[i] = mulaw_to_linear16(payload[kVmHeaderBytes + i]);
          }

          if (valid_16k > 0U && valid_48k > 0U) {
            const int32_t anchor = (seq_contiguous && has_prev_16k_)
                                     ? static_cast<int32_t>(prev_16k_sample_)
                                     : static_cast<int32_t>(frame.pcm_16k[0]);
            std::size_t out_idx = 0;
            int32_t s_prev = anchor;
            for (uint16_t i = 0; i < valid_16k && out_idx < valid_48k; ++i) {
              const int32_t s_curr = static_cast<int32_t>(frame.pcm_16k[i]);
              const int32_t diff = s_curr - s_prev;
              if (out_idx < valid_48k) {
                frame.pcm_48k[out_idx++] = static_cast<int16_t>(s_prev + (diff + (diff >= 0 ? 1 : -1)) / 3);
              }
              if (out_idx < valid_48k) {
                frame.pcm_48k[out_idx++] = static_cast<int16_t>(s_prev + (2 * diff + (diff >= 0 ? 1 : -1)) / 3);
              }
              if (out_idx < valid_48k) {
                frame.pcm_48k[out_idx++] = static_cast<int16_t>(s_curr);
              }
              s_prev = s_curr;
            }
            prev_16k_sample_ = frame.pcm_16k[valid_16k - 1U];
            has_prev_16k_ = true;
          } else {
            has_prev_16k_ = false;
          }
          ++stats_.vm_mulaw_frames_decoded;
        } else {
          const int decoded_samples = decode_opus_locked(payload, frame.pcm_48k);
          if (decoded_samples <= 0) {
            ++stats_.undecodable_packets_dropped;
            return false;
          }
          frame.codec = UplinkCodecKind::Opus48k;
          frame.pcm_48k_count = static_cast<uint16_t>(decoded_samples);
          has_prev_16k_ = false;
          ++stats_.opus_frames_decoded;
        }

        const std::span<int16_t> pcm48_span(frame.pcm_48k.data(), frame.pcm_48k_count);
        uint16_t uplink_rms = compute_s16_pcm_rms_q15(pcm48_span);

        if (host_aec_enabled && !frame.bypass_host_software_aec && frame.has_matched_downlink_ref &&
            frame.matched_downlink_rms_q15 >= 1024U && uplink_rms > 0U &&
            static_cast<uint32_t>(uplink_rms) * 2U < static_cast<uint32_t>(frame.matched_downlink_rms_q15)) {
          for (int16_t &s : pcm48_span) {
            s = static_cast<int16_t>(s / 4);
          }
          uplink_rms = compute_s16_pcm_rms_q15(pcm48_span);
          ++stats_.host_aec_attenuated_frames;
        }

        push_ring_samples_locked(pcm48_span);
        last_seq_ = pkt.info.mic_seq;
        has_last_seq_ = true;
        stats_.last_mic_seq = pkt.info.mic_seq;
        stats_.last_uplink_rms_q15 = uplink_rms;
        stats_.total_48k_samples_produced += frame.pcm_48k_count;
        consumer_copy = consumer_;
      }

      if (consumer_copy) {
        consumer_copy(frame);
      }
      return true;
    }

    std::size_t pop_pcm_48khz(std::span<int16_t> out_pcm_48k, uint64_t session = 0) noexcept {
      std::lock_guard<std::mutex> lk(mutex_);
      if (session != session_id_) return 0;
      // Keep at most 60 ms of live voice after a slow device open.
      if (session && ring_count_ > kMaxDecoded48kFrameSamples) {
        const auto stale = ring_count_ - kMaxDecoded48kFrameSamples;
        ring_head_ = (ring_head_ + stale) % ring_cap_;
        ring_count_ -= stale;
        stats_.ring_overflow_samples_dropped += stale;
      }
      const std::size_t to_read = std::min(out_pcm_48k.size(), ring_count_);
      for (std::size_t i = 0; i < to_read; ++i) {
        out_pcm_48k[i] = ring_[(ring_head_ + i) % ring_cap_];
      }
      ring_head_ = (ring_head_ + to_read) % ring_cap_;
      ring_count_ -= to_read;
      return to_read;
    }

    [[nodiscard]] std::size_t buffered_samples_48khz() const noexcept {
      std::lock_guard<std::mutex> lk(mutex_);
      return ring_count_;
    }

    [[nodiscard]] HostUplinkMicStats stats() const noexcept {
      std::lock_guard<std::mutex> lk(mutex_);
      return stats_;
    }

  private:
    void bind_locked(uint64_t session) noexcept {
      session_id_ = session;
      ring_head_ = 0;
      ring_count_ = 0;
      has_prev_16k_ = false;
      prev_16k_sample_ = 0;
      has_last_seq_ = false;
      last_seq_ = 0;
#if defined(VIBE_HAS_NATIVE_LIBOPUS_DECODER)
      if (opus_decoder_) opus_decoder_ctl(opus_decoder_, OPUS_RESET_STATE);
#endif
    }

    int decode_opus_locked(
      std::span<const uint8_t> opus_payload,
      std::array<int16_t, kMaxDecoded48kFrameSamples> &out_buf
    ) {
      if (custom_opus_decoder_) {
        const int n = custom_opus_decoder_(opus_payload, std::span<int16_t>(out_buf.data(), out_buf.size()));
        return (n > 0 && static_cast<std::size_t>(n) <= out_buf.size()) ? n : -1;
      }
#if defined(VIBE_HAS_NATIVE_LIBOPUS_DECODER)
      if (opus_decoder_ == nullptr) {
        int err = OPUS_OK;
        opus_decoder_ = opus_decoder_create(48000, 1, &err);
        if (err != OPUS_OK || opus_decoder_ == nullptr) {
          opus_decoder_ = nullptr;
          return -1;
        }
      }
      return opus_decode(
        opus_decoder_,
        opus_payload.data(),
        static_cast<opus_int32>(opus_payload.size()),
        out_buf.data(),
        static_cast<int>(out_buf.size()),
        0
      );
#else
      return -1;
#endif
    }

    void push_ring_samples_locked(std::span<const int16_t> samples) noexcept {
      for (const int16_t s : samples) {
        if (ring_count_ == ring_cap_) {
          ring_head_ = (ring_head_ + 1U) % ring_cap_;
          --ring_count_;
          ++stats_.ring_overflow_samples_dropped;
        }
        const std::size_t tail = (ring_head_ + ring_count_) % ring_cap_;
        ring_[tail] = s;
        ++ring_count_;
      }
    }

    mutable std::mutex mutex_;
    uint64_t session_id_ = 0;
    std::size_t ring_cap_ = kDefaultMicRingCapacitySamples;
    std::vector<int16_t> ring_;
    std::size_t ring_head_ = 0;
    std::size_t ring_count_ = 0;
    bool has_prev_16k_ = false;
    int16_t prev_16k_sample_ = 0;
    bool has_last_seq_ = false;
    uint16_t last_seq_ = 0;
    HostUplinkMicStats stats_ {};
    OpusDecodeCallback custom_opus_decoder_ {};
    UplinkFrameConsumer consumer_ {};
#if defined(VIBE_HAS_NATIVE_LIBOPUS_DECODER)
    OpusDecoder *opus_decoder_ = nullptr;
#endif
  };

}  // namespace vibe::audio
