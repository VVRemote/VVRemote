#include "encoder_replacement.h"
#include <atomic>
#include <cstdlib>
#include <iostream>
#include <latch>
#include <tuple>

using namespace std::chrono_literals;
#define CHECK(x) do { if (!(x)) { std::cerr << "replacement check failed at " << __LINE__ << '\n'; std::abort(); } } while (false)

namespace {
  struct Session {
    bool valid = true;
    std::latch *open_gate = nullptr, *close_gate = nullptr;
    std::atomic<unsigned> released = 0;
  };
  bool prepare(Session *s) {
    if (s->open_gate) s->open_gate->wait();
    return s->valid;
  }
  void retire(Session **s) {
    if ((*s)->close_gate) (*s)->close_gate->wait();
    ++(*s)->released;
    *s = nullptr;
  }
  using Swap = vibe::host_daemon::EncoderReplacement<Session, prepare, retire>;
  using Result = Swap::Result;

  template<class Predicate>
  void until(Predicate done) {
    const auto limit = std::chrono::steady_clock::now() + 2s;
    while (!done()) {
      CHECK(std::chrono::steady_clock::now() < limit);
      std::this_thread::sleep_for(1ms);
    }
  }
}

int main() {
  std::latch start{1}, finish{1};
  Session original{true, nullptr, &finish}, next{true, &start};
  Session *active = &original;
  uint32_t opened = 0;
  {
    Swap change;
    change.submit(&next, 20000);
    // Neither a slow open nor slow retirement can block the capture path.
    CHECK(change.poll(active, 100000, 20000, false, opened) == Result::Busy);
    CHECK(active == &original && !opened);
    start.count_down();
    until([&] { return change.ready_for(100000, 21000); });
    CHECK(change.poll(active, 100000, 21000, false, opened) == Result::Announce);
    CHECK(!change.ready_for(100000, 90000));
    CHECK(active == &original && !opened);
    CHECK(change.poll(active, 100000, 21000, true, opened) == Result::Switched);
    CHECK(active == &next && opened == 20000);
    CHECK(change.poll(active, 20000, 90000, false, opened) == Result::Busy);
    finish.count_down();
    until([&] { return change.poll(active, 20000, 0, false, opened) == Result::Idle; });
  }
  CHECK(original.released == 1 && !next.released);

  for (const auto [from, to, rebound] : {std::tuple{100000u, 20000u, 100000u},
                                         std::tuple{20000u, 90000u, 40000u}}) {
    Session stale;
    {
      Swap change;
      change.submit(&stale, to);
      until([&] { return change.poll(active, from, to, false, opened) == Result::Announce; });
      CHECK(!change.ready_for(from, rebound));
      CHECK(change.poll(active, from, rebound, true, opened) == Result::Busy);
    }
    CHECK(stale.released == 1 && active == &next && !next.released);
  }

  Session failed{false}, abandoned;
  {
    Swap change;
    change.submit(&failed, 40000);
    until([&] { return change.poll(active, 20000, 40000, false, opened) == Result::Failed; });
    CHECK(failed.released == 1 && active == &next);
    change.submit(&abandoned, 40000);
    // A profile change or disconnect must drain any outstanding job.
  }
  CHECK(abandoned.released == 1 && !next.released);
}
