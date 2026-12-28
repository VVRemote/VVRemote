#pragma once
#include <chrono>
#include <cstddef>
#if defined(_WIN32)
  #include <windows.h>
#else
  #include <cerrno>
  #include <poll.h>
  #include <unistd.h>
#endif

namespace vibe::stage {
  // The parent owns this worker's stdin. After the one-line launch block it
  // may ask its own window to come forward or close, with no process lookup.
  class StageSessionControl {
  public:
    enum class Action { None, Focus, Quit };
    using Clock = std::chrono::steady_clock;
#if defined(_WIN32)
    using Input = HANDLE;
    static Input standard_input() noexcept { return GetStdHandle(STD_INPUT_HANDLE); }
#else
    using Input = int;
    static Input standard_input() noexcept { return STDIN_FILENO; }
#endif
    explicit StageSessionControl(bool enabled, Input input = standard_input()) noexcept
        : enabled_(enabled), input_(input) {}

    Action poll(Clock::time_point now) noexcept {
      if (!enabled_ || now < next_) return Action::None;
      // Piggyback on the existing display/event loop. No timer or extra wakeups.
      next_ = now + std::chrono::milliseconds(50);
      char bytes[64];
#if defined(_WIN32)
      DWORD available = 0, received = 0;
      if (!PeekNamedPipe(input_, nullptr, 0, nullptr, &available, nullptr)) return Action::Quit;
      if (!available) return Action::None;
      const auto count = available < sizeof(bytes) ? available : static_cast<DWORD>(sizeof(bytes));
      if (!ReadFile(input_, bytes, count, &received, nullptr) || !received) return Action::Quit;
#else
      pollfd state{input_, POLLIN, 0};
      const auto ready = ::poll(&state, 1, 0);
      if (!ready || (ready < 0 && errno == EINTR)) return Action::None;
      if (ready < 0 || (state.revents & (POLLERR | POLLHUP | POLLNVAL))) return Action::Quit;
      if (!(state.revents & POLLIN)) return Action::None;
      const auto received = ::read(input_, bytes, sizeof(bytes));
      if (received < 0 && (errno == EINTR || errno == EAGAIN)) return Action::None;
      if (received <= 0) return Action::Quit;
#endif
      Action action = Action::None;
      for (std::size_t i = 0; i < static_cast<std::size_t>(received); ++i) {
        if (bytes[i] == 'Q') return Action::Quit;
        if (bytes[i] == 'F') action = Action::Focus;
      }
      return action;
    }

  private:
    bool enabled_;
    Input input_;
    Clock::time_point next_{};
  };
}
