#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <limits>
#include <string>
#include <vector>

#include "host_audio_streamer.h"
#include "stage_audio_output.h"
#include "stage_ffmpeg_decoder.h"
#include "stage_preferences.h"
#if defined(VIBE_WITH_VSP_QUIC_FFI)
  #include "src/vibe_quic/vibe_quic_ffi.h"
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
    require_true(def.audio_channels == "stereo", "default audio_channels must be stereo");
    require_true(launch.at("audioChannelLayout") == "stereo", "default launch catalog must emit stereo");

    const StagePreferences p51 = StagePreferences::parse(nlohmann::json{{"audioChannelLayout", "5.1"}});
    require_true(p51.audio_channels == "5.1", "audioChannelLayout=5.1 must parse");
    nlohmann::json launch51 = nlohmann::json::object();
    p51.apply(launch51, false, false);
    require_true(launch51.at("audioChannelLayout") == "5.1", "launch catalog must carry 5.1");

    const StagePreferences p71 = StagePreferences::parse(nlohmann::json{{"audioChannelLayout", "7.1"}});
    require_true(p71.audio_channels == "7.1", "audioChannelLayout=7.1 must parse");
    const StagePreferences p_bad = StagePreferences::parse(nlohmann::json{{"audioChannelLayout", "7.1.4"}});
    require_true(p_bad.audio_channels == "stereo", "unsupported audioChannelLayout must clamp to stereo");
  }

  void test_audio_layout_helpers_and_sdl_output() {
    using namespace vibe::host_daemon;
    using namespace vibe::stage;

    require_true(normalize_audio_channels_mask(0x0003U) == kAudioMaskStereo, "0x0003 normalizes to stereo");
    require_true(normalize_audio_channels_mask(0x003FU) == kAudioMask51, "0x003F normalizes to 5.1");
    require_true(normalize_audio_channels_mask(0x063FU) == kAudioMask71, "0x063F normalizes to 7.1");
    require_true(normalize_audio_channels_mask(0xFFFFU) == kAudioMaskStereo, "unknown mask clamps to stereo");

    require_true(audio_channels_from_mask(kAudioMaskStereo) == 2U, "stereo mask -> 2ch");
    require_true(audio_channels_from_mask(kAudioMask51) == 6U, "5.1 mask -> 6ch");
    require_true(audio_channels_from_mask(kAudioMask71) == 8U, "7.1 mask -> 8ch");

    require_true(audio_mask_from_vsp_layout(1) == kAudioMaskStereo, "VSP layout 1 -> stereo");
    require_true(audio_mask_from_vsp_layout(2) == kAudioMask51, "VSP layout 2 -> 5.1");
    require_true(audio_mask_from_vsp_layout(4) == kAudioMask71, "VSP layout 4 -> 7.1");
    require_true(audio_mask_from_vsp_layout(99) == kAudioMaskStereo, "unknown VSP layout -> stereo");

    require_true(clamp_host_audio_mask(kAudioMask71, true, "opus_5_1") == kAudioMask51, "host clamp 7.1 to opus_5_1");
    require_true(clamp_host_audio_mask(kAudioMask51, true, "opus_stereo") == kAudioMaskStereo, "host clamp 5.1 to opus_stereo");
    require_true(clamp_host_audio_mask(kAudioMask71, false, "opus_7_1") == kAudioMaskStereo, "spatial=false clamps to stereo");
    require_true(clamp_host_audio_mask(kAudioMask71, true, "opus") == kAudioMask71, "auto opus permits 7.1");

    // 180 ms @ 48 kHz * ch * sizeof(float)
    require_true(stage_audio_backlog_cap_bytes(2U) == 69120U, "2ch 180 ms cap must be 69120 bytes");
    require_true(stage_audio_backlog_cap_bytes(6U) == 207360U, "6ch 180 ms cap must be 207360 bytes");
    require_true(stage_audio_backlog_cap_bytes(8U) == 276480U, "8ch 180 ms cap must be 276480 bytes");

    std::vector<float> src51 = {0.2f, -0.2f, 0.4f, 0.1f, 0.3f, -0.3f};
    std::vector<float> dst2;
    downmix_surround_to_stereo_f32(src51.data(), 1U, 6U, dst2);
    require_true(dst2.size() == 2U, "5.1 -> stereo downmix must emit 2 samples per frame");
    require_true(dst2[0] > 0.6f && dst2[1] < 0.0f, "5.1 downmix must fold C/Ls/Rs into L/R");

    std::vector<float> src71 = {0.1f, 0.2f, 0.3f, 0.4f, 0.1f, 0.1f, 0.5f, -0.5f};
    std::vector<float> dst51;
    downmix_71_to_51_f32(src71.data(), 1U, dst51);
    require_true(dst51.size() == 6U, "7.1 -> 5.1 downmix must emit 6 samples per frame");
    require_true(dst51[4] > 0.4f && dst51[5] < -0.2f, "7.1 -> 5.1 downmix must fold Sl/Sr into Bl/Br");
  }

  void run_multichannel_opus_roundtrip(uint16_t target_mask, uint32_t expected_channels) {
#if defined(VIBE_HAS_FFMPEG)
    vibe::host_daemon::HostOpusAudioEncoder encoder;
    vibe::stage::StageFfmpegAudioDecoder decoder;
    require_true(encoder.configure(target_mask), "HostOpusAudioEncoder::configure must succeed");
    require_true(encoder.channels() == expected_channels, "encoder channel count must match target mask");
    require_true(encoder.channels_mask() == target_mask, "encoder mask must match target mask");

    // 10 ms * 16 frames = 160 ms @ 48 kHz (gives libopus plenty of warmup for all discrete channels).
    constexpr std::size_t kTotalFrames = 480U * 16U;
    std::vector<float> pcm_in(kTotalFrames * expected_channels, 0.0F);
    // Distinct per-channel sine frequencies (LFE channel 3 uses 80 Hz; full-range channels use 260..1450 Hz).
    static constexpr float kFreqs[8] = {300.0F, 440.0F, 580.0F, 80.0F, 720.0F, 880.0F, 1040.0F, 1240.0F};
    for (std::size_t i = 0; i < kTotalFrames; ++i) {
      const float t = static_cast<float>(i) / 48000.0F;
      for (uint32_t ch = 0; ch < expected_channels; ++ch) {
        pcm_in[i * expected_channels + ch] = 0.45F * std::sin(2.0F * 3.14159265F * kFreqs[ch] * t);
      }
    }
    // Inject NaN/Inf on first frame to verify multichannel sanitizer.
    pcm_in[0] = std::numeric_limits<float>::quiet_NaN();
    pcm_in[expected_channels - 1U] = std::numeric_limits<float>::infinity();

    std::size_t packets = 0;
    std::vector<double> ch_energy(expected_channels, 0.0);
    std::size_t decoded_frames = 0;
    const bool ok = encoder.encode_interleaved_f32(
      pcm_in.data(),
      kTotalFrames,
      [&](uint16_t ch_mask, uint16_t rms_q15, uint32_t dur_us, const uint8_t *opus, std::size_t len) {
        require_true(ch_mask == target_mask, "emitted channels_mask must match configured layout");
        require_true(rms_q15 > 0U, "multichannel sine RMS must be > 0");
        require_true(dur_us == 10000U, "lowdelay Opus frame duration must be 10 ms (10000 us)");
        require_true(opus != nullptr && len > 0U, "Opus packet must be non-empty");
        ++packets;
        std::vector<float> out_pcm;
        require_true(
          decoder.decode_opus_packet(opus, len, out_pcm, ch_mask),
          "StageFfmpegAudioDecoder must decode multichannel Opus packet"
        );
        require_true(decoder.active_channels() == expected_channels, "decoder active_channels must match layout");
        require_true(decoder.active_channels_mask() == target_mask, "decoder active_channels_mask must match layout");
        require_true((out_pcm.size() % expected_channels) == 0U, "decoded PCM must be channel-aligned");
        const std::size_t frames = out_pcm.size() / expected_channels;
        decoded_frames += frames;
        for (std::size_t f = 0; f < frames; ++f) {
          for (uint32_t ch = 0; ch < expected_channels; ++ch) {
            const float v = out_pcm[f * expected_channels + ch];
            require_true(std::isfinite(v), "decoded multichannel PCM must be finite");
            ch_energy[ch] += static_cast<double>(v) * static_cast<double>(v);
          }
        }
      }
    );
    require_true(ok, "encode_interleaved_f32 must succeed");
    require_true(packets >= 14U, "160 ms input at 10 ms frame size must emit >= 14 Opus packets");
    require_true(decoded_frames >= 480U * 12U, "decoded frames must cover >= 12 frames");
    for (uint32_t ch = 0; ch < expected_channels; ++ch) {
      const double rms = std::sqrt(ch_energy[ch] / static_cast<double>(decoded_frames));
      require_true(rms > 0.15, "every discrete channel must carry strong decoded RMS energy");
    }
#else
    (void) target_mask;
    (void) expected_channels;
#endif
  }

  void test_midstream_layout_switch() {
#if defined(VIBE_HAS_FFMPEG)
    vibe::host_daemon::HostOpusAudioEncoder encoder;
    vibe::stage::StageFfmpegAudioDecoder decoder;
    const uint16_t sequence[] = {
      vibe::host_daemon::kAudioMask51,
      vibe::host_daemon::kAudioMaskStereo,
      vibe::host_daemon::kAudioMask71,
      vibe::host_daemon::kAudioMaskStereo
    };
    for (uint16_t mask : sequence) {
      const uint32_t ch = vibe::host_daemon::audio_channels_from_mask(mask);
      require_true(encoder.configure(mask), "encoder reconfigure must succeed");
      constexpr std::size_t kFrames = 480U * 6U;
      std::vector<float> pcm(kFrames * ch, 0.0F);
      for (std::size_t i = 0; i < kFrames; ++i) {
        const float s = 0.4F * std::sin(2.0F * 3.14159265F * 380.0F * static_cast<float>(i) / 48000.0F);
        for (uint32_t c = 0; c < ch; ++c) pcm[i * ch + c] = s;
      }
      std::size_t decoded_pkts = 0;
      require_true(
        encoder.encode_interleaved_f32(
          pcm.data(),
          kFrames,
          [&](uint16_t ch_mask, uint16_t, uint32_t, const uint8_t *opus, std::size_t len) {
            std::vector<float> out_pcm;
            require_true(
              decoder.decode_opus_packet(opus, len, out_pcm, ch_mask),
              "decoder must cleanly reopen across mid-stream layout switches"
            );
            require_true(decoder.active_channels() == ch, "decoder channels must track mid-stream layout switch");
            require_true(decoder.active_channels_mask() == mask, "decoder mask must track mid-stream layout switch");
            if (!out_pcm.empty()) ++decoded_pkts;
          }
        ),
        "mid-stream encode must succeed"
      );
      require_true(decoded_pkts >= 4U, "mid-stream layout switch must produce decoded frames");
    }
#endif
  }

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
    const bool ok = encoder.encode_interleaved_stereo_f32(
      pcm_in.data(),
      kTotalFrames,
      [&](uint16_t channels_mask, uint16_t rms_q15, uint32_t dur_us, const uint8_t *opus, std::size_t len) {
        require_true(channels_mask == 0x0003U, "stereo mask must be 0x0003");
        require_true(rms_q15 > 0U, "sine wave RMS energy must be > 0");
        require_true(dur_us >= 10000U && dur_us <= 60000U, "Opus frame duration must be 10..60 ms");
        require_true(opus != nullptr && len > 0U, "Opus packet must be non-empty");
        ++packets;
        std::vector<float> out_pcm;
        require_true(decoder.decode_opus_packet(opus, len, out_pcm), "StageFfmpegAudioDecoder must decode Opus packet");
        decoded_samples += out_pcm.size();
        for (float v : out_pcm) {
          const float av = std::fabs(v);
          if (av > peak_decoded) {
            peak_decoded = av;
          }
        }
      }
    );
    require_true(ok, "HostOpusAudioEncoder must initialize and encode 48 kHz stereo");
    require_true(packets >= 4U, "120 ms input must emit >= 4 Opus packets");
    require_true(decoded_samples >= 960U * 4U * 2U, "decoded stereo samples must cover >= 4 frames");
    require_true(peak_decoded > 0.15F, "decoded sine wave peak amplitude must exceed 0.15");

    // Multistream surround roundtrips + dynamic layout switching
    run_multichannel_opus_roundtrip(vibe::host_daemon::kAudioMaskStereo, 2U);
    run_multichannel_opus_roundtrip(vibe::host_daemon::kAudioMask51, 6U);
    run_multichannel_opus_roundtrip(vibe::host_daemon::kAudioMask71, 8U);
    test_midstream_layout_switch();
#endif
  }

  void run_quic_opus_e2e_layout(const char *layout_str, int expected_vsp_layout, uint16_t expected_mask, uint32_t expected_ch) {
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
    const std::string catalog =
      std::string(R"({"videoProfiles":[{"codec":1}],"audioOutputMode":"both","audioChannelLayout":")") +
      layout_str + R"("})";
    uint32_t init_kbps = 0;
    const uint64_t cli_h = vibe_client_connect_and_launch_with_catalog(
      addr.c_str(), cli_id, srv_pub, 1U, 1280U, 720U, 6000U, 12000U,
      catalog.c_str(),
      &init_kbps
    );
    require_true(cli_h != 0U, "vibe_client_connect_and_launch_with_catalog must connect");
    const uint64_t sid = vibe_server_active_media_session_id(srv_h);
    require_true(vibe_server_audio_output_mode(srv_h, sid) == VSP_AUDIO_OUTPUT_BOTH, "initial mode must be BOTH");
    require_true(
      vibe_server_audio_channel_layout(srv_h, sid) == expected_vsp_layout,
      "vibe_server_audio_channel_layout must match negotiated layout"
    );

    const uint16_t negotiated_mask = vibe::host_daemon::audio_mask_from_vsp_layout(
      static_cast<uint32_t>(vibe_server_audio_channel_layout(srv_h, sid))
    );
    require_true(negotiated_mask == expected_mask, "negotiated mask must match expected mask");

    vibe::host_daemon::HostOpusAudioEncoder encoder;
    vibe::stage::StageFfmpegAudioDecoder decoder;
    require_true(encoder.configure(negotiated_mask), "encoder must configure for negotiated layout");

    constexpr std::size_t kFrames = 480U * 10U;
    std::vector<float> pcm_in(kFrames * expected_ch, 0.0F);
    for (std::size_t i = 0; i < kFrames; ++i) {
      const float s = 0.4F * std::sin(2.0F * 3.14159265F * 440.0F * static_cast<float>(i) / 48000.0F);
      for (uint32_t c = 0; c < expected_ch; ++c) pcm_in[i * expected_ch + c] = s;
    }

    std::size_t sent_packets = 0;
    require_true(
      encoder.encode_interleaved_f32(
        pcm_in.data(),
        kFrames,
        [&](uint16_t ch_mask, uint16_t rms_q15, uint32_t dur_us, const uint8_t *opus, std::size_t len) {
          require_true(ch_mask == expected_mask, "sent ch_mask must match negotiated layout");
          require_true(
            vibe_server_send_audio_spatial(srv_h, ch_mask, rms_q15, dur_us, 0, 0, 0, opus, len) > 0,
            "vibe_server_send_audio_spatial must succeed"
          );
          ++sent_packets;
        }
      ),
      "encode_interleaved_f32 must succeed for QUIC E2E"
    );
    require_true(sent_packets >= 8U, "must broadcast >= 8 Opus frames");

    std::vector<uint8_t> rx_opus(4096U);
    std::size_t rx_packets = 0;
    float peak_rx = 0.0F;
    for (int tries = 0; tries < 10; ++tries) {
      if (vibe_client_wait_audio(cli_h, 120) <= 0) break;
      while (true) {
        uint16_t ch_mask = 0;
        uint32_t seq = 0;
        const std::ptrdiff_t n = vibe_client_pop_audio_frame(cli_h, &ch_mask, &seq, rx_opus.data(), rx_opus.size());
        if (n <= 0) break;
        require_true(ch_mask == expected_mask, "received QUIC AudioFrameHeader channels_mask must match negotiated layout");
        ++rx_packets;
        std::vector<float> pcm_out;
        require_true(
          decoder.decode_opus_packet(rx_opus.data(), static_cast<std::size_t>(n), pcm_out, ch_mask),
          "client must decode QUIC Opus packet"
        );
        require_true(decoder.active_channels() == expected_ch, "decoded QUIC audio channels must match layout");
        for (float v : pcm_out) {
          peak_rx = std::fmax(peak_rx, std::fabs(v));
        }
      }
      if (rx_packets >= sent_packets) break;
    }
    require_true(rx_packets >= 4U, "client must receive Opus frames over QUIC");
    require_true(peak_rx > 0.12F, "decoded QUIC audio waveform must carry non-zero sine energy");

    vibe_client_close(cli_h);
    vibe_server_stop(srv_h);
    vibe_identity_destroy(cli_id);
    vibe_identity_destroy(srv_id);
    vibe_free_string(cli_pub);
    vibe_free_string(srv_pub);
#else
    (void) layout_str;
    (void) expected_vsp_layout;
    (void) expected_mask;
    (void) expected_ch;
#endif
  }

  void test_quic_opus_e2e_over_vsp1() {
#if defined(VIBE_HAS_FFMPEG) && defined(VIBE_WITH_VSP_QUIC_FFI)
    run_quic_opus_e2e_layout("stereo", VSP_AUDIO_LAYOUT_STEREO_2_0, VSP_AUDIO_CHANNEL_MASK_STEREO, 2U);
    run_quic_opus_e2e_layout("5.1", VSP_AUDIO_LAYOUT_SURROUND_5_1, VSP_AUDIO_CHANNEL_MASK_5_1, 6U);
    run_quic_opus_e2e_layout("7.1", VSP_AUDIO_LAYOUT_SURROUND_7_1, VSP_AUDIO_CHANNEL_MASK_7_1, 8U);
#endif
  }

}  // namespace

int main() {
  test_routing_policy();
  test_stage_preferences_audio_mode();
  test_audio_layout_helpers_and_sdl_output();
  test_opus_encode_decode_roundtrip();
  test_quic_opus_e2e_over_vsp1();
  std::puts("test_host_audio_streamer: OK");
  return 0;
}
