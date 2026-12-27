#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <limits>
#include <vector>

#include "host_audio_streamer.h"
#include "host_session_display.h"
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

int main() {
  test_routing_policy();
  test_stage_preferences_audio_mode();
  test_opus_encode_decode_roundtrip();
  test_quic_opus_e2e_over_vsp1();
  std::puts("test_host_audio_streamer: OK");
  return 0;
}
