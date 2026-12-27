#include "stage_privacy_recovery.h"
#include <cassert>
#include <cstdio>

int main() {
  using vibe::stage::StagePrivacyRecoveryState;
  StagePrivacyRecoveryState s;

  // Cannot offer when privacy is inactive, already ready, reconnecting, or relay modal is visible.
  assert(!s.can_offer(true, false, false, false, false, true));
  assert(!s.can_offer(true, true, false, false, true, true));
  assert(!s.can_offer(true, false, true, false, true, true));
  assert(!s.can_offer(true, false, false, true, true, true));
  assert(!s.can_offer(true, false, false, false, true, false));
  assert(!s.can_offer(false, false, false, false, true, true));

  // Eligible before first frame when privacy is active and display controls are available.
  assert(s.can_offer(true, false, false, false, true, true));
  // Merely offering recovery MUST NOT hold or extend the connection timeout.
  assert(!s.holding_timeout());

  // Opening confirmation holds timeout; canceling releases hold.
  s.open_confirm();
  assert(s.confirming());
  assert(s.holding_timeout());
  s.cancel_confirm();
  assert(!s.confirming());
  assert(!s.holding_timeout());

  // Confirming starts release; failure allows retry without marking recovered.
  s.open_confirm();
  assert(s.begin_release());
  assert(!s.confirming());
  assert(s.in_flight());
  assert(s.holding_timeout());
  assert(!s.begin_release());  // Duplicate trigger ignored while in-flight.

  assert(!s.finish_release(false));
  assert(!s.in_flight());
  assert(s.failed());
  assert(!s.recovered());
  assert(!s.holding_timeout());
  assert(s.can_offer(true, false, false, false, true, true));

  // Retry succeeds and clears offer.
  s.open_confirm();
  assert(!s.failed());
  assert(s.begin_release());
  assert(s.finish_release(true));
  assert(s.recovered());
  assert(!s.failed());
  assert(!s.holding_timeout());
  assert(!s.can_offer(true, false, false, false, true, true));

  // Reset restores initial state for a subsequent session.
  s.reset();
  assert(!s.recovered());
  assert(!s.holding_timeout());
  assert(s.can_offer(true, false, false, false, true, true));

  std::puts("test_stage_privacy_recovery: ALL PASSED");
  return 0;
}
