// Offline component test. Uses the production RTP packetizer and the
// standalone VSP sender/encoder policies with deterministic transport edges.
#include "src/stream_protocol.h"
#include "src/vsp_video_adapter.h"

#include <algorithm>
#include <chrono>
#include <cstdint>
#include <iostream>
#include <limits>
#include <stdexcept>

namespace {
  void check(bool ok, const char *what) {
    if (!ok) throw std::runtime_error(what);
  }

  void packetization() {
    std::string bytes(8192, '\0');
    for (std::size_t i = 0; i < bytes.size(); ++i) bytes[i] = static_cast<char>(i);
    std::vector<std::uint8_t> output;
    stream::concat_and_insert(output, 32, 1, {}, bytes);
    const auto *storage = output.data();
    const std::string_view source {bytes};
    for (const std::size_t len : {0, 1, 8, 9, 1375, 1376, 1377, 8192}) {
      for (const std::size_t header : {0, 1, 8, 1376, 8192}) {
        const auto split = std::min(header, len);
        for (const std::size_t slice : {0, 1, 3, 8, 1376, 8192}) {
          for (const std::size_t prefix : {0, 1, 32}) {
            std::fill(output.begin(), output.end(), std::uint8_t {0xff});
            stream::concat_and_insert(output, prefix, slice, source.substr(0, split), source.substr(split, len - split));
            std::vector<std::uint8_t> expected;
            for (std::size_t i = 0; slice && i < len; ++i) {
              if (i % slice == 0) expected.insert(expected.end(), prefix, 0);
              expected.push_back(static_cast<std::uint8_t>(source[i]));
            }
            check(output == expected, "packet bytes or prefix clearing changed");
            if (!output.empty()) check(output.data() == storage, "packet buffer reallocated within capacity");
          }
        }
      }
    }
    const auto max = std::numeric_limits<std::uint64_t>::max();
    check(stream::concat_and_insert(1, max, "a", "b") == std::vector<std::uint8_t> {0, 'a', 'b'},
          "large slice arithmetic wrapped");
    try {
      stream::concat_and_insert(output, max, 1, "a", "b");
      check(false, "overflowing prefix was accepted");
    } catch (const std::length_error &) {
    }
  }

  void sender_recovery() {
    vibe::standalone::VideoSender sender;
    int sends = 0, requests = 0;
    const auto submit = [&](int ms, std::uint64_t session, bool idr, int result) {
      sender.submit(session, idr, std::chrono::steady_clock::time_point {} + std::chrono::milliseconds(ms),
                    [&] { ++sends; return result; }, [&] { ++requests; });
    };
    submit(0, 0, true, 0);
    check(sends == 0 && requests == 0, "idle listener triggered recovery");
    submit(1, 1, true, 3);
    submit(2, 1, false, 2);
    submit(3, 1, false, -1);
    check(sends == 3 && requests == 1, "partial send did not trigger recovery");
    submit(4, 1, false, 2);
    submit(5, 1, true, 0);
    submit(182, 1, false, 2);
    check(sends == 4 && requests == 1, "failed anchor leaked deltas or caused an IDR storm");
    submit(183, 1, false, 2);
    check(sends == 4 && requests == 2, "lost recovery request did not retry");
    submit(184, 1, true, 1);
    submit(185, 1, false, 0);
    submit(186, 1, false, 1);
    check(sends == 6 && requests == 3, "zero-byte delta advanced the reference chain");
    submit(187, 1, true, 1);
    submit(188, 2, false, 1);
    check(sends == 7 && requests == 4, "reconnected session reused the previous reference");
    submit(189, 0, false, 0);
    submit(400, 0, false, 0);
    check(sends == 7 && requests == 4, "disconnect continued requesting recovery");
  }

  void bitrate_reconfiguration() {
    struct Encoder {
      int rate = 60'000, changes = 0, idrs = 0;
      bool live = false;
      bool set_bitrate(int target) {
        ++changes;
        if (live) rate = target;
        return live;
      }
      void request_idr_frame() { ++idrs; }
    } encoder;
    int configured = encoder.rate;
    const auto update = [&](std::uint32_t rate) {
      vibe::abr::EncoderReconfigureDirective directive {};
      directive.update_bitrate = true;
      directive.new_bitrate_kbps = rate;
      return vibe::standalone::requires_encoder_rebuild(encoder, configured, 60'000, directive);
    };
    check(update(12'000) && configured == 12'000 && encoder.rate == 60'000, "rejected cut was lost");
    encoder.rate = configured;  // next encoder is created with the retained rate
    check(!update(12'000) && encoder.changes == 1, "rebuild loop at unchanged target");
    encoder.live = true;
    check(!update(9'000) && encoder.rate == 9'000 && configured == 9'000, "live change lost on reinit");
    check(!update(90'000) && encoder.rate == 60'000, "ramp exceeded negotiated encoder ceiling");
    check(!update(0) && encoder.changes == 3, "applied zero bitrate");
    vibe::abr::EncoderReconfigureDirective recovery {};
    recovery.recovery_kind = vibe::abr::RecoveryDirectiveKind::ColdStartIdr;
    check(!vibe::standalone::requires_encoder_rebuild(encoder, configured, 60'000, recovery) && encoder.idrs == 1,
          "recovery alone must not rebuild");
  }
}  // namespace

int main() {
  try {
    packetization();
    sender_recovery();
    bitrate_reconfiguration();
    std::cout << "PASS: 720 packet layouts, sender recovery and ABR reconfiguration\n";
  } catch (const std::exception &error) {
    std::cerr << error.what() << '\n';
    return 1;
  }
}
