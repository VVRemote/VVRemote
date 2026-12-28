#pragma once
#include "../src/host_linux_rumble.h"

// No /dev/uinput access required. Exercise real mixer time boundaries on
// every build platform, including hosts without controller drivers.
inline bool test_host_linux_rumble() {
  using namespace std::chrono_literals;
  using Mixer = vibe::host_daemon::LinuxRumble;
  using Motors = Mixer::Motors;
  const Mixer::Clock::time_point start {};
  const Motors off {}, both {65535, 987};
  Mixer r;
  r.play(0, 1, start);
  r.upload(Mixer::capacity, both, 0, 10, start);
  r.play(Mixer::capacity, 1, start);
  r.upload(0, both, 5, 10, start);
  if (r.sample(start) || r.timeout_ms(start) != -1) return false;
  r.play(0, 2, start);
  if (r.sample(start) || r.timeout_ms(start) != 5 || r.timeout_ms(start + 4100us) != 1 ||
      r.timeout_ms(start + 5ms) != 0 || r.timeout_ms(start + 6ms) != 0) return false;
  if (r.sample(start + 4ms) || r.sample(start + 5ms) != both || r.sample(start + 14ms)) return false;
  if (r.timeout_ms(start + 14ms) != 1 || r.sample(start + 15ms) != off ||
      r.timeout_ms(start + 15ms) != 5 || r.sample(start + 20ms) != both) return false;
  if (r.timeout_ms(start + 20ms) != 10 || r.sample(start + 30ms) != off ||
      r.sample(start + 31ms) || r.timeout_ms(start + 31ms) != -1) return false;

  // A zero-length effect waits for explicit stop. Adding another effect
  // saturates each motor separately, removing one leaves the other running.
  r.upload(0, both, 0, 0, start + 32ms);
  if (r.sample(start + 33ms)) return false;
  r.play(0, 1, start + 34ms);
  if (r.sample(start + 1h) != both || r.timeout_ms(start + 1h) != -1) return false;
  r.upload(15, {2, 3000}, 0, 100, start + 1h);
  r.play(15, 1, start + 1h);
  if (r.sample(start + 1h) != Motors {65535, 3987} || r.timeout_ms(start + 1h) != 100) return false;
  r.erase(15);
  if (r.sample(start + 1h) != both || r.timeout_ms(start + 1h) != -1) return false;
  r.gain(32768);
  if (r.sample(start + 1h) != Motors {32768, 493}) return false;
  r.play(0, 0, start + 1h);
  if (r.sample(start + 1h) != off) return false;
  r.erase(0);
  r.play(0, 1, start + 1h);
  if (r.sample(start + 1h)) return false;

  // Replacing a playing effect updates magnitude without an extra play.
  r.gain(65535);
  r.upload(0, both, 0, 20, start + 1h);
  r.play(0, 1, start + 1h);
  if (r.sample(start + 1h) != both) return false;
  r.upload(0, {1, 2}, 0, 10, start + 1h + 5ms);
  if (r.sample(start + 1h + 5ms) != Motors {1, 2} || r.sample(start + 1h + 15ms) != off) return false;

  // Overlapping effects wake for the earliest edge. A late poll skips any
  // missed repeat boundaries and never delays the eventual stop.
  r.upload(0, both, 0, 10, start + 2h);
  r.play(0, 5, start + 2h);
  if (r.sample(start + 2h) != both || r.timeout_ms(start + 2h) != 50) return false;
  r.upload(1, {0, 1}, 4, 3, start + 2h);
  r.play(1, 4, start + 2h);
  if (r.sample(start + 2h) || r.timeout_ms(start + 2h) != 4) return false;
  if (r.sample(start + 2h + 19ms) != Motors {65535, 988} || r.timeout_ms(start + 2h + 19ms) != 2) return false;
  if (r.sample(start + 2h + 32ms) != both || r.timeout_ms(start + 2h + 32ms) != 18) return false;
  return r.sample(start + 2h + 50ms) == off && r.timeout_ms(start + 2h + 50ms) == -1;
}
