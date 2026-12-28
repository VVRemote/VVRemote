#include "host_audio_streamer.h"
#include "host_display_owner.h"
#include "stage_privacy_recovery.h"
#include <cstdio>

// No windows, display driver, audio devices, connections or timers are used.
#define CHECK(cond) do { if (!(cond)) { std::fprintf(stderr, "line %d: %s\n", __LINE__, #cond); return 1; } } while (0)

namespace {
  struct Display {
    using Guid = std::array<uint8_t, 16>;
    Guid current {};
    bool attached = false;
    int created = 0, released = 0;
    bool configure(bool supported, const Guid *guid) {
      if (!supported || !guid || attached) return false;
      ++created;
      current = *guid;
      return attached = true;
    }
    bool is_virtual() const { return attached; }
    void release() {
      if (attached) ++released;
      attached = false;
    }
  };
}

int main() {
  using namespace vibe::vdd;
  using namespace vibe::host_daemon;
  using Phase = VddSessionPhase;
  using Result = VddConnectOutcome;
  const std::string host(64, 'c'), first(64, 'a'), second(64, 'b');
  VspVirtualDisplayLifecycleManager lifecycle;
  HostDisplayOwner<Display> worker(lifecycle);
  auto &display = worker.output;
  const auto join = [&](const auto &key, uint64_t now) { return lifecycle.on_client_connected(key, host, now); };
  CHECK(join(host, 1) == Result::RejectedSelfLoopback);
  CHECK(!lifecycle.display_lease());
  CHECK(join(first, 2) == Result::AcquiredFreshVirtualDisplay);
  CHECK(!lifecycle.snapshot().host_speakers_muted && !lifecycle.snapshot().virtual_display_allocated);
  CHECK(!worker.configure(false));
  lifecycle.on_client_disconnected(false, 3);
  worker.sync();
  CHECK(lifecycle.snapshot().phase == Phase::Idle && !lifecycle.display_lease());
  CHECK(display.created == 0 && display.released == 0);

  // A monitor created without a single submitted frame must not linger.
  CHECK(join(first, 4) == Result::AcquiredFreshVirtualDisplay);
  CHECK(worker.configure(true));
  CHECK(lifecycle.snapshot().virtual_display_allocated);
  lifecycle.on_client_disconnected(false, 5);
  worker.sync();
  CHECK(lifecycle.snapshot().phase == Phase::Idle && display.released == 1);

  CHECK(join(first, 6) == Result::AcquiredFreshVirtualDisplay);
  CHECK(worker.configure(true));
  worker.submitted();
  const auto prior = lifecycle.display_lease();
  const auto guid = display.current;
  lifecycle.on_client_disconnected(false, 10);
  worker.sync();
  CHECK(lifecycle.snapshot().phase == Phase::UnexpectedDisconnectGraceHold);
  CHECK(lifecycle.snapshot().grace_deadline_us == 300'000'010);
  CHECK(!lifecycle.tick(300'000'009));
  CHECK(join(first, 300'000'009) == Result::ReboundGraceHeldVirtualDisplay);
  CHECK(!worker.configure(true));
  CHECK(lifecycle.display_lease() == prior && display.created == 2 && display.released == 1);

  // Handoff to a different key with identical geometry cannot reuse the target.
  lifecycle.on_client_disconnected(false, 300'000'022);
  CHECK(join(second, 300'000'030) == Result::AcquiredFreshVirtualDisplay);
  CHECK(!lifecycle.report_display(*prior, true, true));
  CHECK(worker.configure(true));
  CHECK(display.created == 3 && display.released == 2 && display.current != guid);
  worker.submitted();
  lifecycle.on_client_disconnected(false, 300'000'040);
  CHECK(lifecycle.tick(600'000'040));
  CHECK(!lifecycle.tick(600'000'041));
  // A reconnect after expiry can immediately overtake an idle media tick.
  CHECK(join(second, 600'000'042) == Result::AcquiredFreshVirtualDisplay);
  CHECK(worker.configure(true));
  CHECK(display.created == 4 && display.released == 3);
  worker.submitted();
  lifecycle.on_client_disconnected(true, 600'000'044);
  worker.sync();
  CHECK(display.released == 4 && lifecycle.snapshot().graceful_instant_releases == 1);

  CHECK(join(first, 600'000'045) == Result::AcquiredFreshVirtualDisplay);
  CHECK(worker.configure(true));
  worker.submitted();
  lifecycle.on_client_disconnected(false, 600'000'050);
  lifecycle.configure_policy(1, false);
  CHECK(!lifecycle.tick(601'000'049));
  CHECK(lifecycle.tick(601'000'050));
  worker.sync();
  CHECK(display.released == 5);
  CHECK(join(first, 602'000'000) == Result::AcquiredFreshVirtualDisplay);
  CHECK(worker.configure(true));
  worker.submitted();
  lifecycle.configure_policy(0, false);
  lifecycle.on_client_disconnected(false, 602'000'010);
  worker.sync();
  CHECK(display.released == 6 && lifecycle.snapshot().phase == Phase::Idle);

  CHECK(join(first, 602'000'020) == Result::AcquiredFreshVirtualDisplay);
  CHECK(worker.configure(true));
  worker.submitted();
  lifecycle.set_privacy_screen_locked(true);
  lifecycle.on_client_disconnected(true, 602'000'030);
  CHECK(!lifecycle.tick(999'000'000));
  worker.sync();
  CHECK(display.released == 6 && display.attached);
  lifecycle.set_privacy_screen_locked(false);
  worker.sync();
  CHECK(display.released == 7);
  CHECK(join(first, 1'000'000'000) == Result::AcquiredFreshVirtualDisplay);
  CHECK(worker.configure(true));
  lifecycle.force_teardown_all();
  worker.sync();
  worker.release();
  CHECK(display.released == 8 && display.created == 8);

  using Target = HostAudioRoutingTarget;
  const auto route = [](bool owner, bool stream_audio, uint64_t session, bool locked,
                        bool retain, int active_mode, int retained_mode) noexcept {
    return resolve_host_audio_routing_target(
      owner, stream_audio, session, locked, retain, active_mode, retained_mode
    );
  };
  // The async desktop driver never pretends to mute a physical endpoint.
  // Audio policy still owns controller-only playback, including during grace.
  lifecycle.configure_policy(60, false);
  CHECK(join(first, 1'000'000'100) == Result::AcquiredFreshVirtualDisplay);
  CHECK(worker.configure(true));
  worker.submitted();
  CHECK(!lifecycle.snapshot().host_speakers_muted);
  CHECK(route(true, true, 44, false, false, 0, 2) == Target::ActiveControllerOnly);
  lifecycle.on_client_disconnected(false, 1'000'000'200);
  const auto grace = lifecycle.snapshot();
  CHECK(route(true, true, 0, false, grace.virtual_display_allocated, 2, 0) == Target::HoldHostMuteOnly);
  CHECK(lifecycle.tick(grace.grace_deadline_us));
  worker.sync();
  CHECK(route(true, true, 0, false, lifecycle.snapshot().virtual_display_allocated, 2, 0) == Target::StandbyRestore);
  CHECK(display.released == 9);
  CHECK(route(true, true, 44, false, true, -1, 0) == Target::StandbyRestore);
  CHECK(route(true, false, 0, false, true, 0, 0) == Target::StandbyRestore);
  CHECK(route(true, true, 0, false, true, 0, 1) == Target::StandbyRestore);
  CHECK(route(true, true, 0, false, true, 0, 2) == Target::StandbyRestore);
  CHECK(route(true, true, 0, false, true, 0, 0) == Target::HoldHostMuteOnly);
  CHECK(route(true, false, 0, true, true, 0, 2) == Target::HoldHostMuteOnly);
  CHECK(route(false, true, 44, true, true, 0, 0) == Target::StandbyRestore);
  CHECK(route(true, true, 0, false, false, 0, 0) == Target::StandbyRestore);

  vibe::stage::StartupPrivacyConsent consent;
  constexpr auto lock = VSP_HOST_PRIVACY_LOCKED;
  CHECK(!consent.update(0, lock, true, false));
  CHECK(!consent.update(1, lock | VSP_HOST_PRIVACY_UNSUPPORTED, true, false));
  CHECK(!consent.update(1, VSP_HOST_CURTAIN_VISIBLE | VSP_HOST_CURTAIN_REPORTED, true, false));
  CHECK(consent.update(1, lock, true, false) && !consent.confirm(1));
  consent.ask();
  consent.cancel();
  CHECK(!consent.confirm(1));
  consent.ask();
  CHECK(consent.update(1, lock, false, false) && !consent.confirm(1));
  CHECK(consent.update(1, lock, true, false));
  consent.ask();
  CHECK(consent.update(1, lock, true, true) && !consent.confirm(1));
  CHECK(consent.update(1, lock, true, false));
  consent.ask();
  CHECK(consent.update(2, lock, true, false));
  CHECK(!consent.confirm(1) && !consent.confirm(2));
  consent.ask();
  CHECK(consent.confirm(2) && !consent.confirm(2));
  return 0;
}
