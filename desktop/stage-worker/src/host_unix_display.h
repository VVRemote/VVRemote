#pragma once
#include "host_session_display.h"

#include <optional>
#include <vector>

namespace vibe::host_daemon::unix_display {
  struct Mode {
    uint32_t id = 0, width = 0, height = 0, hz_x100 = 0, scale = 0;
    bool operator==(const Mode &) const = default;
  };

  struct Output {
    std::string name;
    uint32_t id = 0, crtc = 0, rotation = 0;
    int x = 0, y = 0;
    Mode mode;
    // Root geometry is part of a RandR transaction. Never restore a stale
    // framebuffer over a local layout change or a different output.
    uint32_t root_w = 0, root_h = 0, mm_w = 0, mm_h = 0;
    std::vector<Mode> choices;
    bool primary = false, scalable = false, single = false;

    bool valid() const {
      return mode.width >= 2 && mode.height >= 2;
    }

    bool same_target(const Output &other) const {
      return valid() && other.valid() && id && name == other.name && id == other.id &&
             crtc == other.crtc && x == other.x && y == other.y && rotation == other.rotation &&
             single == other.single;
    }

    bool matches(const Output &other) const {
      return same_target(other) && mode == other.mode && root_w == other.root_w && root_h == other.root_h;
    }

    StreamViewport viewport() const {
      return {x, y, int(mode.width), int(mode.height)};
    }

    std::optional<Mode> resolution(uint32_t w, uint32_t h, uint32_t fps) const;
    std::optional<Mode> scaled(int percent) const;
    uint32_t limit() const;
  };

  // Native enumeration returns only active outputs, with the primary first.
  std::vector<Output> enumerate(bool include_modes);
  Output read(const std::string &name, bool include_modes = true);
  bool apply(const Output &expected, const Output &desired);

  // Keep the exact original mode, including rotation, refresh and framebuffer
  // size. Re-read on apply and release, including after a driver failure.
  class Override {
  public:
    using Reader = Output (*)(const std::string &, bool);
    using Writer = bool (*)(const Output &, const Output &);

    explicit Override(const Output &initial, Reader reader = read, Writer writer = apply):
        original_(initial),
        applied_(initial),
        reader_(reader),
        writer_(writer) {}

    Override(const Override &) = delete;
    Override &operator=(const Override &) = delete;
    ~Override();

    const Output &original() const {
      return original_;
    }

    bool set(Output &active, const Mode &choice);

    bool owns(const Output &live) const {
      return applied_.matches(live);
    }

  private:
    Output original_, applied_;
    Reader reader_;
    Writer writer_;
    bool changed_ = false;
  };
}  // namespace vibe::host_daemon::unix_display
