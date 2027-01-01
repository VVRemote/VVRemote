#include <algorithm>
#include <atomic>
#include <chrono>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <limits>
#include <new>
#include <string_view>
#include <vector>

#include "host_audio_streamer.h"
#include "host_session_display.h"
#include "stage_ffmpeg_decoder.h"
#include "stage_preferences.h"
#if defined(VIBE_WITH_VSP_QUIC_FFI)
  #include "src/vibe_quic/vibe_quic_ffi.h"
#endif

#if defined(VIBE_HAS_FFMPEG)
// This counter observes C++ operator new in the test executable, not FFmpeg's C allocator.
namespace {
  std::atomic<bool> g_track_cpp_allocs {false};
  std::atomic<std::uint64_t> g_cpp_alloc_count {0U};
}  // namespace

void *operator new(std::size_t size) {
  if (g_track_cpp_allocs.load(std::memory_order_relaxed)) {
    g_cpp_alloc_count.fetch_add(1U, std::memory_order_relaxed);
  }
  if (size == 0U) size = 1U;
  void *ptr = std::malloc(size);
  if (ptr == nullptr) throw std::bad_alloc();
  return ptr;
}

void operator delete(void *ptr) noexcept {
  std::free(ptr);
}

void operator delete(void *ptr, std::size_t) noexcept {
  std::free(ptr);
}
#endif

namespace {

  void require_true(bool cond, const char *msg) {
    if (!cond) {
      std::fprintf(stderr, "FAIL: %s\n", msg);
      std::exit(1);
    }
  }

  void test_routing_policy() {
    using vibe::host_daemon::HostAudioRoutingTarget;
    using vibe::host_daemon::resolve_host_audio_routing_target;

    // Non-owner background user yields immediately
    require_true(
      resolve_host_audio_routing_target(false, true, 42, true, true, 0, 0) ==
        HostAudioRoutingTarget::StandbyRestore,
      "non-owner must yield StandbyRestore"
    );

    // Active session: 3-way routing when Privacy Screen is OFF
    require_true(
      resolve_host_audio_routing_target(true, true, 42, false, false, 0, 0) ==
        HostAudioRoutingTarget::ActiveControllerOnly,
      "mode 0 must select ActiveControllerOnly"
    );
    require_true(
      resolve_host_audio_routing_target(true, true, 42, false, false, 1, 1) ==
        HostAudioRoutingTarget::ActiveHostOnly,
      "mode 1 must select ActiveHostOnly"
    );
    require_true(
      resolve_host_audio_routing_target(true, true, 42, false, false, 2, 2) ==
        HostAudioRoutingTarget::ActiveBoth,
      "mode 2 must select ActiveBoth"
    );

    // Privacy Screen ON forces ActiveControllerOnly (and HoldHostMuteOnly if audio TX disabled)
    require_true(
      resolve_host_audio_routing_target(true, true, 42, true, true, 2, 2) ==
        HostAudioRoutingTarget::ActiveControllerOnly,
      "privacy screen must force ActiveControllerOnly over mode 2"
    );
    require_true(
      resolve_host_audio_routing_target(true, false, 42, true, true, 1, 1) ==
        HostAudioRoutingTarget::HoldHostMuteOnly,
      "privacy screen with stream_audio=false must still mute physical host speakers"
    );

    // Disconnect behavior: Privacy Screen lock or controller-only reconnect grace holds physical mute
    require_true(
      resolve_host_audio_routing_target(true, true, 0, true, true, 0, 2) ==
        HostAudioRoutingTarget::HoldHostMuteOnly,
      "privacy screen disconnect must hold host mute"
    );
    require_true(
      resolve_host_audio_routing_target(true, true, 0, false, true, 0, 0) ==
        HostAudioRoutingTarget::HoldHostMuteOnly,
      "controller-only reconnect grace must hold host mute"
    );
    require_true(
      resolve_host_audio_routing_target(true, true, 0, false, true, 0, 1) ==
        HostAudioRoutingTarget::StandbyRestore,
      "host-only reconnect grace must not mute host speakers"
    );
    require_true(
      resolve_host_audio_routing_target(true, true, 0, false, false, 0, 0) ==
        HostAudioRoutingTarget::StandbyRestore,
      "idle session without grace must restore standby"
    );

    // VDD auto-mute hook integration: respect host_speakers_muted while keeping Privacy Screen lock muted
    require_true(
      resolve_host_audio_routing_target(true, true, 42, false, false, 0, 0, false) ==
        HostAudioRoutingTarget::ActiveBoth,
      "auto_mute_host_speakers=false must keep host speakers unmuted (ActiveBoth) during controller-only streaming"
    );
    require_true(
      resolve_host_audio_routing_target(true, true, 42, false, false, 0, 0, true) ==
        HostAudioRoutingTarget::ActiveControllerOnly,
      "auto_mute_host_speakers=true must mute physical speakers (ActiveControllerOnly)"
    );
    require_true(
      resolve_host_audio_routing_target(true, true, 42, true, true, 0, 0, false) ==
        HostAudioRoutingTarget::ActiveControllerOnly,
      "privacy screen lock must still mute host speakers even when host_speakers_muted=false"
    );
    require_true(
      resolve_host_audio_routing_target(true, true, 0, false, true, 0, 0, false) ==
        HostAudioRoutingTarget::StandbyRestore,
      "disconnect with host_speakers_muted=false and no privacy lock must restore speakers via StandbyRestore"
    );
    require_true(
      resolve_host_audio_routing_target(true, true, 0, true, true, 0, 0, false) ==
        HostAudioRoutingTarget::HoldHostMuteOnly,
      "disconnect with privacy screen lock must keep HoldHostMuteOnly even when host_speakers_muted=false"
    );

    // Per-client SudoVDA GUID comparison in HostSessionDisplay::configure
    const std::array<uint8_t, 16> guid_a {1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16};
    const std::array<uint8_t, 16> guid_b {16, 15, 14, 13, 12, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1};
    require_true(
      vibe::host_daemon::virtual_display_guid_matches(guid_a, nullptr),
      "null preferred_guid must match existing virtual display"
    );
    require_true(
      vibe::host_daemon::virtual_display_guid_matches(guid_a, &guid_a),
      "identical client GUID must match for seamless rebind"
    );
    require_true(
      !vibe::host_daemon::virtual_display_guid_matches(guid_a, &guid_b),
      "different client GUID must mismatch to trigger a fresh SudoVDA monitor"
    );
  }

  void test_stage_preferences_audio_mode() {
    using vibe::stage::StagePreferences;

    const StagePreferences def = StagePreferences::parse(nlohmann::json::object());
    require_true(def.audio_output == "controller", "default audio_output must be controller");
    require_true(def.audio_output_code() == 0U, "default audio_output_code must be 0");

    const StagePreferences invalid = StagePreferences::parse(nlohmann::json{{"audioOutputMode", "bogus"}});
    require_true(invalid.audio_output == "controller", "invalid audioOutputMode must clamp to controller");

    const StagePreferences host_p = StagePreferences::parse(nlohmann::json{{"audioOutputMode", "host"}});
    require_true(host_p.audio_output == "host", "audioOutputMode=host must parse");
    require_true(host_p.audio_output_code() == 1U, "host audio_output_code must be 1");
    require_true(std::string(StagePreferences::audio_output_name(1U)) == "host", "code 1 must map to host");

    const StagePreferences both_locked =
      StagePreferences::parse(nlohmann::json{{"audioOutputMode", "both"}, {"privacyScreen", true}});
    require_true(both_locked.audio_output == "both", "base audio_output must remain both");
    require_true(both_locked.audio_output_code() == 2U, "both audio_output_code must be 2");
    require_true(both_locked.privacy_screen, "privacy_screen must be true");

    nlohmann::json launch = nlohmann::json::object();
    both_locked.apply(launch, false, false);
    require_true(launch.at("audioOutputMode") == "both", "launch catalog must preserve base audioOutputMode");
    require_true(launch.at("privacyScreen") == true, "launch catalog must carry privacyScreen=true");
  }

#if defined(VIBE_HAS_FFMPEG)
  uint16_t reference_rms_q15(const float *raw_samples, std::size_t total_floats) noexcept {
    if (raw_samples == nullptr || total_floats == 0U) return 0U;
    double sum_sq = 0.0;
    for (std::size_t i = 0U; i < total_floats; ++i) {
      const float raw = raw_samples[i];
      const float sanitized = std::isfinite(raw) ? std::clamp(raw, -1.0f, 1.0f) : 0.0f;
      const double v = static_cast<double>(sanitized);
      sum_sq += v * v;
    }
    const double rms = std::sqrt(sum_sq / static_cast<double>(total_floats));
    return static_cast<uint16_t>(std::clamp(std::lround(rms * 32767.0), 0L, 32767L));
  }
#endif

  void test_opus_encode_decode_roundtrip() {
#if defined(VIBE_HAS_FFMPEG)
    vibe::host_daemon::HostOpusAudioEncoder encoder;
    vibe::stage::StageFfmpegAudioDecoder decoder;

    constexpr std::size_t kTotalFrames = 960 * 6;  // 120 ms @ 48 kHz
    std::vector<float> pcm_in(kTotalFrames * 2U, 0.0F);
    for (std::size_t i = 0; i < kTotalFrames; ++i) {
      const float s = 0.45F * std::sin(2.0F * 3.14159265F * 440.0F * static_cast<float>(i) / 48000.0F);
      pcm_in[i * 2U] = s;
      pcm_in[i * 2U + 1U] = -s;
    }
    // Inject non-finite outliers to verify NaN/Inf sanitization never poisons libopus filter state.
    pcm_in[10] = std::numeric_limits<float>::quiet_NaN();
    pcm_in[11] = std::numeric_limits<float>::infinity();

    std::size_t packets = 0;
    float peak_decoded = 0.0F;
    std::size_t decoded_samples = 0;
    std::vector<uint16_t> observed_rms;
    const bool ok = encoder.encode_interleaved_stereo_f32(
      pcm_in.data(),
      kTotalFrames,
      [&](uint16_t channels_mask, uint16_t rms_q15, uint32_t dur_us, const uint8_t *opus, std::size_t len) {
        require_true(channels_mask == 0x0003U, "stereo mask must be 0x0003");
        require_true(rms_q15 > 0U, "sine wave RMS energy must be > 0");
        require_true(dur_us >= 10000U && dur_us <= 60000U, "Opus frame duration must be 10..60 ms");
        const auto advertised = vibe::host_daemon::HostOpusAudioEncoder::probe_frame_duration_us();
        require_true(!advertised || advertised == dur_us, "Host must advertise the actual Opus packet duration");
#if defined(_WIN32) || defined(__APPLE__)
        require_true(advertised != 0, "Native stereo capture backend must publish its duration");
#endif
        require_true(opus != nullptr && len > 0U, "Opus packet must be non-empty");
        observed_rms.push_back(rms_q15);
        ++packets;
        std::vector<float> out_pcm;
        require_true(decoder.decode_opus_packet(opus, len, out_pcm), "StageFfmpegAudioDecoder must decode Opus packet");
        decoded_samples += out_pcm.size();
        for (float v : out_pcm) {
          require_true(std::isfinite(v), "decoded PCM sample must be finite");
          const float av = std::fabs(v);
          if (av > peak_decoded) {
            peak_decoded = av;
          }
        }
      }
    );
    require_true(ok, "HostOpusAudioEncoder must initialize and encode 48 kHz stereo");
    const std::size_t chunk_frames = encoder.frame_samples();
    const std::size_t chunk_floats = chunk_frames * 2U;
    require_true(chunk_frames > 0U, "encoder frame_samples() must be > 0");
    require_true(packets == kTotalFrames / chunk_frames, "all complete input frames must be encoded exactly once");
    require_true(packets >= 4U, "120 ms input must emit >= 4 Opus packets");
    require_true(decoded_samples >= 960U * 4U * 2U, "decoded stereo samples must cover >= 4 frames");
    require_true(peak_decoded > 0.15F, "decoded sine wave peak amplitude must exceed 0.15");
    for (std::size_t p = 0U; p < observed_rms.size(); ++p) {
      const uint16_t expected = reference_rms_q15(pcm_in.data() + p * chunk_floats, chunk_floats);
      require_true(observed_rms[p] == expected, "roundtrip rms_q15 must match reference formula exactly");
    }

    // The alternating bursts realign at 960 frames. Consecutive 512-frame
    // bursts retain unread PCM across compactions for both 10 and 20 ms Opus.
    {
      vibe::host_daemon::HostOpusAudioEncoder unaligned_enc;
      vibe::stage::StageFfmpegAudioDecoder unaligned_dec;
      const std::size_t pattern[] = {
        448U, 512U, 448U, 512U, 448U, 512U, 448U, 512U, 448U, 512U, 448U, 512U,
        512U, 512U, 512U, 512U, 512U, 512U, 512U, 512U, 512U, 512U, 512U, 512U, 512U, 512U, 512U
      };
      std::size_t total_unaligned_frames = 0U;
      for (std::size_t n : pattern) total_unaligned_frames += n;

      std::vector<float> stream_pcm(total_unaligned_frames * 2U, 0.0F);
      for (std::size_t i = 0U; i < total_unaligned_frames; ++i) {
        const float s = 0.55F * std::sin(2.0F * 3.14159265F * 660.0F * static_cast<float>(i) / 48000.0F);
        stream_pcm[i * 2U] = s;
        stream_pcm[i * 2U + 1U] = 0.5F * s;
      }

      std::vector<uint16_t> unaligned_rms;
      float unaligned_peak = 0.0F;
      std::size_t feed_offset_frames = 0U;
      for (std::size_t burst : pattern) {
        (void) unaligned_enc.encode_interleaved_stereo_f32(
          stream_pcm.data() + feed_offset_frames * 2U,
          burst,
          [&](uint16_t ch, uint16_t rms_q15, uint32_t, const uint8_t *opus, std::size_t len) {
            require_true(ch == 0x0003U, "unaligned stereo mask must be 0x0003");
            unaligned_rms.push_back(rms_q15);
            std::vector<float> dec_pcm;
            require_true(unaligned_dec.decode_opus_packet(opus, len, dec_pcm), "unaligned Opus packet must decode");
            for (float v : dec_pcm) {
              unaligned_peak = std::fmax(unaligned_peak, std::fabs(v));
            }
          }
        );
        feed_offset_frames += burst;
      }
      const std::size_t u_chunk = unaligned_enc.frame_samples();
      const std::size_t expected_packets = total_unaligned_frames / u_chunk;
      require_true(unaligned_rms.size() == expected_packets, "unaligned stream must emit exact expected packet count");
      require_true(unaligned_peak > 0.15F, "unaligned decoded sine peak must exceed 0.15");
      for (std::size_t p = 0U; p < unaligned_rms.size(); ++p) {
        const uint16_t expected = reference_rms_q15(stream_pcm.data() + p * u_chunk * 2U, u_chunk * 2U);
        require_true(unaligned_rms[p] == expected, "unaligned rms_q15 must match reference formula exactly");
      }
    }

    // Reset must clear both the unread partial samples and the advanced cursor.
    {
      vibe::host_daemon::HostOpusAudioEncoder reset_enc;
      const std::size_t partial_frames = chunk_frames / 2U;
      std::vector<float> loud_partial((chunk_frames + partial_frames) * 2U, 0.9F);
      std::size_t partial_packets = 0U;
      const auto count_packet = [&](uint16_t, uint16_t, uint32_t, const uint8_t *, std::size_t) {
        ++partial_packets;
      };
      (void) reset_enc.encode_interleaved_stereo_f32(loud_partial.data(), partial_frames, count_packet);
      require_true(partial_packets == 0U, "partial chunk < frame_samples() must not emit packet");
      (void) reset_enc.encode_interleaved_stereo_f32(
        loud_partial.data() + partial_frames * 2U, chunk_frames, count_packet
      );
      require_true(partial_packets == 1U, "one complete packet must precede the unread half-frame");

      reset_enc.reset();

      const std::size_t r_chunk = reset_enc.frame_samples();
      std::vector<float> clean_silence(r_chunk * 2U, 0.0F);
      std::vector<uint16_t> post_reset_rms;
      const bool silence_ok = reset_enc.encode_interleaved_stereo_f32(
        clean_silence.data(),
        r_chunk,
        [&](uint16_t, uint16_t rms_q15, uint32_t, const uint8_t *, std::size_t) {
          post_reset_rms.push_back(rms_q15);
        }
      );
      require_true(silence_ok && post_reset_rms.size() == 1U, "post-reset full chunk must emit 1 packet");
      require_true(post_reset_rms[0] == 0U, "post-reset silence chunk must have rms_q15 == 0 (no stale tail)");
    }

    // NaN, +Inf, -Inf, and out-of-range (>1.0 / <-1.0) clamping + exact rms_q15 parity.
    {
      vibe::host_daemon::HostOpusAudioEncoder sanitize_enc;
      vibe::stage::StageFfmpegAudioDecoder sanitize_dec;
      // Prime encoder so frame_samples() reflects actual codec frame size.
      std::vector<float> prime(960U * 2U, 0.0F);
      (void) sanitize_enc.encode_interleaved_stereo_f32(
        prime.data(), 960U, [](uint16_t, uint16_t, uint32_t, const uint8_t *, std::size_t) {}
      );
      sanitize_enc.reset();

      const std::size_t s_chunk = sanitize_enc.frame_samples();
      std::vector<float> dirty(s_chunk * 2U, 0.25F);
      dirty[0] = std::numeric_limits<float>::quiet_NaN();
      dirty[1] = std::numeric_limits<float>::infinity();
      dirty[2] = -std::numeric_limits<float>::infinity();
      dirty[3] = 2.75F;
      dirty[4] = -3.50F;
      dirty[5] = 1.0F;
      dirty[6] = -1.0F;

      const uint16_t expected_dirty_rms = reference_rms_q15(dirty.data(), dirty.size());
      std::size_t dirty_packets = 0U;
      const bool dirty_ok = sanitize_enc.encode_interleaved_stereo_f32(
        dirty.data(),
        s_chunk,
        [&](uint16_t, uint16_t rms_q15, uint32_t, const uint8_t *opus, std::size_t len) {
          require_true(rms_q15 == expected_dirty_rms, "NaN/Inf/clamped rms_q15 must match reference exactly");
          std::vector<float> dec_pcm;
          require_true(sanitize_dec.decode_opus_packet(opus, len, dec_pcm), "sanitized Opus packet must decode");
          for (float v : dec_pcm) {
            require_true(std::isfinite(v), "decoded PCM from sanitized input must be finite");
          }
          ++dirty_packets;
        }
      );
      require_true(dirty_ok && dirty_packets == 1U, "dirty chunk must emit 1 valid packet");
    }
#endif
  }

  void test_opus_encode_benchmark_10k_frames() {
#if defined(VIBE_HAS_FFMPEG)
    vibe::host_daemon::HostOpusAudioEncoder encoder;
    // Warm up 1 call to initialize codec and allocate persistent buffers.
    std::vector<float> warmup(480U * 2U, 0.0F);
    const vibe::host_daemon::EncodedAudioPacketCallback noop_cb =
      [](uint16_t, uint16_t, uint32_t, const uint8_t *, std::size_t) {};
    (void) encoder.encode_interleaved_stereo_f32(warmup.data(), 480U, noop_cb);
    encoder.reset();

    const std::size_t frame_samples = encoder.frame_samples();
    std::vector<float> frame_pcm(frame_samples * 2U, 0.0F);
    for (std::size_t i = 0U; i < frame_samples; ++i) {
      const float s = 0.35F * std::sin(2.0F * 3.14159265F * 440.0F * static_cast<float>(i) / 48000.0F);
      frame_pcm[i * 2U] = s;
      frame_pcm[i * 2U + 1U] = -s;
    }

    constexpr std::size_t kBenchFrames = 10000U;  // 100 s @ 10 ms/frame
    std::size_t emitted_packets = 0U;
    std::uint64_t total_opus_bytes = 0U;
    const vibe::host_daemon::EncodedAudioPacketCallback count_cb =
      [&](uint16_t, uint16_t, uint32_t, const uint8_t *, std::size_t len) {
        ++emitted_packets;
        total_opus_bytes += len;
      };

    g_cpp_alloc_count.store(0U, std::memory_order_relaxed);
    g_track_cpp_allocs.store(true, std::memory_order_release);
    const auto t0 = std::chrono::steady_clock::now();
    for (std::size_t i = 0U; i < kBenchFrames; ++i) {
      (void) encoder.encode_interleaved_stereo_f32(frame_pcm.data(), frame_samples, count_cb);
    }
    const auto t1 = std::chrono::steady_clock::now();
    g_track_cpp_allocs.store(false, std::memory_order_release);
    const std::uint64_t steady_cpp_allocs = g_cpp_alloc_count.load(std::memory_order_relaxed);
    const auto elapsed_us = std::chrono::duration_cast<std::chrono::microseconds>(t1 - t0).count();

    require_true(emitted_packets == kBenchFrames, "10,000 aligned frames must emit 10,000 Opus packets");
    require_true(total_opus_bytes > 0U, "benchmark must produce non-empty Opus payload");
    require_true(steady_cpp_allocs == 0U, "steady-state aligned 10k-frame encode must perform 0 C++ heap allocations");

    // Also verify steady-state unaligned (512-frame) stream performs 0 C++ heap allocations after warmup.
    encoder.reset();
    std::vector<float> unaligned_pcm(512U * 2U, 0.2F);
    (void) encoder.encode_interleaved_stereo_f32(unaligned_pcm.data(), 512U, noop_cb);
    g_cpp_alloc_count.store(0U, std::memory_order_relaxed);
    g_track_cpp_allocs.store(true, std::memory_order_release);
    for (std::size_t i = 0U; i < 1000U; ++i) {
      (void) encoder.encode_interleaved_stereo_f32(unaligned_pcm.data(), 512U, noop_cb);
    }
    g_track_cpp_allocs.store(false, std::memory_order_release);
    const std::uint64_t unaligned_cpp_allocs = g_cpp_alloc_count.load(std::memory_order_relaxed);
    require_true(unaligned_cpp_allocs == 0U, "steady-state unaligned 512-frame encode must perform 0 C++ heap allocations");

    std::printf(
      "benchmark_10k_frames: frames=%zu frame_samples=%zu elapsed_us=%lld us_per_frame=%.2f "
      "opus_bytes=%llu steady_cpp_allocs=%llu unaligned_cpp_allocs=%llu\n",
      kBenchFrames,
      frame_samples,
      static_cast<long long>(elapsed_us),
      static_cast<double>(elapsed_us) / static_cast<double>(kBenchFrames),
      static_cast<unsigned long long>(total_opus_bytes),
      static_cast<unsigned long long>(steady_cpp_allocs),
      static_cast<unsigned long long>(unaligned_cpp_allocs)
    );
#endif
  }

  void test_quic_opus_e2e_over_vsp1() {
#if defined(VIBE_HAS_FFMPEG) && defined(VIBE_WITH_VSP_QUIC_FFI)
    char *srv_pub = nullptr;
    char *cli_pub = nullptr;
    const uint64_t srv_id = vibe_identity_generate("HostAudioE2E", &srv_pub);
    const uint64_t cli_id = vibe_identity_generate("CliAudioE2E", &cli_pub);
    require_true(srv_id != 0U && cli_id != 0U && srv_pub != nullptr && cli_pub != nullptr, "identities must generate");

    uint16_t bound_port = 0;
    const uint64_t srv_h = vibe_server_start("127.0.0.1:0", srv_id, "HostAudioE2E", &bound_port);
    require_true(srv_h != 0U && bound_port != 0U, "vibe_server_start must bind");
    require_true(vibe_server_authorize_ed25519(srv_h, cli_pub, 0U) == 0, "client identity must authorize");

    const std::string addr = "127.0.0.1:" + std::to_string(bound_port);
    uint32_t init_kbps = 0;
    const uint64_t cli_h = vibe_client_connect_and_launch_with_catalog(
      addr.c_str(), cli_id, srv_pub, 1U, 1280U, 720U, 6000U, 12000U,
      R"({"videoProfiles":[{"codec":1}],"audioOutputMode":"both"})",
      &init_kbps
    );
    require_true(cli_h != 0U, "vibe_client_connect_and_launch_with_catalog must connect");
    const uint64_t sid = vibe_server_active_media_session_id(srv_h);
    require_true(vibe_server_audio_output_mode(srv_h, sid) == VSP_AUDIO_OUTPUT_BOTH, "initial mode must be BOTH");

    vibe::host_daemon::HostOpusAudioEncoder encoder;
    vibe::stage::StageFfmpegAudioDecoder decoder;
    constexpr std::size_t kFrames = 960U * 4U;
    std::vector<float> pcm_in(kFrames * 2U, 0.0F);
    for (std::size_t i = 0; i < kFrames; ++i) {
      const float s = 0.4F * std::sin(2.0F * 3.14159265F * 440.0F * static_cast<float>(i) / 48000.0F);
      pcm_in[i * 2U] = s;
      pcm_in[i * 2U + 1U] = s;
    }

    std::size_t sent_packets = 0;
    (void) encoder.encode_interleaved_stereo_f32(
      pcm_in.data(),
      kFrames,
      [&](uint16_t ch_mask, uint16_t rms_q15, uint32_t dur_us, const uint8_t *opus, std::size_t len) {
        require_true(
          vibe_server_send_audio_spatial(srv_h, ch_mask, rms_q15, dur_us, 0, 0, 0, opus, len) > 0,
          "vibe_server_send_audio_spatial must succeed"
        );
        ++sent_packets;
      }
    );
    require_true(sent_packets >= 3U, "must broadcast >= 3 Opus frames");

    std::vector<uint8_t> rx_opus(4096U);
    std::size_t rx_packets = 0;
    float peak_rx = 0.0F;
    for (int tries = 0; tries < 8; ++tries) {
      if (vibe_client_wait_audio(cli_h, 120) <= 0) break;
      while (true) {
        uint16_t ch = 0;
        uint32_t seq = 0;
        const std::ptrdiff_t n = vibe_client_pop_audio_frame(cli_h, &ch, &seq, rx_opus.data(), rx_opus.size());
        if (n <= 0) break;
        ++rx_packets;
        std::vector<float> pcm_out;
        require_true(
          decoder.decode_opus_packet(rx_opus.data(), static_cast<std::size_t>(n), pcm_out),
          "client must decode QUIC Opus packet"
        );
        for (float v : pcm_out) {
          peak_rx = std::fmax(peak_rx, std::fabs(v));
        }
      }
      if (rx_packets >= sent_packets) break;
    }
    require_true(rx_packets >= 2U, "client must receive Opus frames over QUIC");
    require_true(peak_rx > 0.12F, "decoded QUIC audio waveform must carry non-zero sine energy");

    vibe_client_close(cli_h);
    vibe_server_stop(srv_h);
    vibe_identity_destroy(cli_id);
    vibe_identity_destroy(srv_id);
    vibe_free_string(cli_pub);
    vibe_free_string(srv_pub);
#endif
  }

}  // namespace

int main(int argc, char **argv) {
  if (argc > 1 && std::string_view(argv[1]) == "--bench-only") {
    test_opus_encode_benchmark_10k_frames();
    return 0;
  }
  test_routing_policy();
  test_stage_preferences_audio_mode();
  test_opus_encode_decode_roundtrip();
  test_opus_encode_benchmark_10k_frames();
  test_quic_opus_e2e_over_vsp1();
  std::puts("test_host_audio_streamer: OK");
  return 0;
}
