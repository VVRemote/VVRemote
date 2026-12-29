#pragma once

#include <chrono>
#include <cassert>
#include <condition_variable>
#include <cstdint>
#include <mutex>
#include <thread>
#include <utility>

namespace vibe::host_daemon {
  // One worker per active profile, created only when the first rate change
  // requires a new session. The media thread never opens or frees a driver
  // session while holding the lock, nor waits for an unfinished replacement.
  template<class Context, bool (*Open)(Context *), void (*Release)(Context **)>
  class EncoderReplacement {
    enum class State { Idle, Opening, Ready, Failed, Retiring };
    std::mutex mutex_;
    std::condition_variable wake_;
    State state_ = State::Idle;
    Context *slot_ = nullptr;
    uint32_t rate_ = 0;
    bool stopping_ = false;
    std::thread worker_;

    bool useful(uint32_t applied, uint32_t target) const noexcept {
      // Accept an intermediate increase only below the latest ceiling.
      // A small rebound while opening must not starve a necessary cut.
      // The 90% threshold matches the encoder's normal downshift tolerance.
      if (target > applied) return rate_ > applied && rate_ <= target;
      return target && target * 100 <= applied * 90 && rate_ < applied && rate_ * 100 >= target * 90;
    }

    void run() {
      using namespace std::chrono_literals;
      std::unique_lock lock(mutex_);
      while (!stopping_) {
        wake_.wait(lock, [&] { return stopping_ || state_ == State::Opening; });
        if (stopping_) break;
        lock.unlock();
        const bool ok = Open(slot_);
        lock.lock();
        if (ok) {
          state_ = State::Ready;
          // A desktop can stop changing before the handoff. Don't keep
          // two hardware sessions resident indefinitely on a still image.
          wake_.wait_for(lock, 2s, [&] { return stopping_ || state_ == State::Retiring; });
        }
        if (stopping_) break;
        state_ = State::Retiring;
        lock.unlock();
        Release(&slot_);
        lock.lock();
        state_ = ok ? State::Idle : State::Failed;
      }
      lock.unlock();
      if (slot_) Release(&slot_);
    }

  public:
    EncoderReplacement() : worker_([this] { run(); }) {}
    ~EncoderReplacement() {
      {
        std::lock_guard lock(mutex_);
        stopping_ = true;
      }
      wake_.notify_one();
      worker_.join();
    }

    // Only the media thread submits, and only after poll() returns Idle.
    void submit(Context *fresh, uint32_t rate) {
      std::lock_guard lock(mutex_);
      assert(state_ == State::Idle && fresh);
      slot_ = fresh;
      rate_ = rate;
      state_ = State::Opening;
      wake_.notify_one();
    }

    bool ready_for(uint32_t applied, uint32_t target) {
      std::lock_guard lock(mutex_);
      return state_ == State::Ready && useful(applied, target);
    }

    enum class Result { Idle, Busy, Failed, Announce, Switched };
    Result poll(Context *&active, uint32_t applied, uint32_t target, bool armed, uint32_t &opened) {
      std::lock_guard lock(mutex_);
      if (state_ == State::Idle) return Result::Idle;
      if (state_ == State::Failed) {
        state_ = State::Idle;
        return Result::Failed;
      }
      if (state_ != State::Ready) return Result::Busy;
      const bool accept = useful(applied, target);
      if (accept && !armed) return Result::Announce;
      if (accept) {
        std::swap(active, slot_);
        opened = rate_;
      }
      state_ = State::Retiring;
      wake_.notify_one();
      return accept ? Result::Switched : Result::Busy;
    }
  };
}
