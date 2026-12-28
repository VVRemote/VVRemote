#include "host_unix_display.h"
#if !defined(_WIN32)
  #include "host_unix_recovery.h"
#endif

namespace vibe::host_daemon::unix_display {
#if !defined(__APPLE__) && !defined(VIBE_HAS_X11)
  std::vector<Output> enumerate(bool) {
    return {};
  }

  bool apply(const Output &, const Output &) {
    return false;
  }
#endif

  Output read(const std::string &name, bool include_modes) {
    auto outputs = enumerate(include_modes);
    for (auto &out : outputs) {
      if (name.empty() || name == out.name) {
        return std::move(out);
      }
    }
    return {};
  }

  std::optional<Mode> Output::resolution(uint32_t w, uint32_t h, uint32_t fps) const {
    if (!valid() || w < 320 || h < 240 || w > 8192 || h > 8192) {
      return {};
    }
    if (mode.width == w && mode.height == h && (!fps || fps > 1000 || mode.hz_x100 == fps * 100U)) {
      return mode;
    }
    std::optional<Mode> best;
    const auto target = fps >= 1 && fps <= 1000 ? fps * 100 : mode.hz_x100;
    auto score = [&](const Mode &m) {
      const auto diff = target > m.hz_x100 ? target - m.hz_x100 : m.hz_x100 - target;
      // Prefer the same logical scale when both standard and HiDPI exist.
      return diff + (mode.scale == m.scale ? 0 : 100001U);
    };
    for (const auto &candidate : choices) {
      // A new X11 scale on an unchanged scanout is not a physical mode.
      if (root_w && candidate.scale != 100) {
        continue;
      }
      if (candidate.width != w || candidate.height != h) {
        continue;
      }
      if (!best || score(candidate) < score(*best) ||
          (score(candidate) == score(*best) && candidate.hz_x100 > best->hz_x100)) {
        best = candidate;
      }
    }
    if (mode.width == w && mode.height == h &&
        (!best || best->id == mode.id || score(mode) <= score(*best))) {
      return mode;
    }
    return best;
  }

  std::optional<Mode> Output::scaled(int percent) const {
    if (!scalable || !valid() || percent <= 0) {
      return {};
    }
    if (percent == int(mode.scale)) {
      return mode;
    }
    for (const auto &m : choices) {
      // On X11 a transform adjusts the effective framebuffer at a fixed scanout
      // mode. macOS exposes alternate logical sizes at the same backing size.
      if (m.scale == uint32_t(percent) && m.hz_x100 == mode.hz_x100 &&
          (m.id == mode.id || (m.width == mode.width && m.height == mode.height))) {
        return m;
      }
    }
    return {};
  }

  uint32_t Output::limit() const {
    if (!scalable || std::find(DisplayScaleRange::steps.begin(), DisplayScaleRange::steps.end(), int(mode.scale)) == DisplayScaleRange::steps.end()) {
      return 0;
    }
    uint32_t maximum = 0;
    bool alternative = false;
    for (int step : DisplayScaleRange::steps) {
      if (scaled(step)) {
        maximum = uint32_t(step);
        alternative |= maximum != mode.scale;
      }
    }
    return alternative ? maximum : 0;
  }

  bool Override::set(Output &active, const Mode &choice) {
    if (!owns(active)) {
      return false;
    }
    if (active.mode == choice) {
      return true;
    }
    Output desired = active;
    desired.mode = choice;
    if (choice == original_.mode) {
      desired = original_;
    } else if (active.single && active.root_w && active.root_h) {
      desired.root_w = choice.width;
      desired.root_h = choice.height;
    }
#if !defined(_WIN32)
    auto *recovery = Recovery::current();
    if (recovery && !recovery->prepare(active, desired)) {
      return false;
    }
#endif
    const bool written = writer_(active, desired);
    auto observed = reader_(active.name, true);
#if !defined(_WIN32)
    if (recovery) {
      recovery->observe(observed);
    }
#endif
    if (observed.matches(desired)) {
      applied_ = observed;
      changed_ = !original_.matches(observed);
      active = std::move(observed);
      return written;
    }
    // The write may have completed before the monitor became unavailable.
    // Only restore it later if the exact new state can be confirmed then.
    if (!observed.valid() && written) {
      applied_ = std::move(desired);
      changed_ = true;
    }
    active = std::move(observed);
    return false;
  }

  Override::~Override() {
    if (!changed_) {
      return;
    }
    try {
      auto current = reader_(original_.name, true);
      if (owns(current)) {
        (void) set(current, original_.mode);
      }
#if !defined(_WIN32)
      else if (auto *recovery = Recovery::current()) {
        recovery->observe(current);
      }
#endif
    } catch (...) {
      // The session is being released and the display may have disappeared.
    }
  }
}  // namespace vibe::host_daemon::unix_display
