#pragma once

#include "host_screen_capture.h"
#include "frame_budget.h"
#include "desktop_update.h"

#include <array>
#include <cstdint>
#include <memory>
#include <vector>

namespace vibe::host_daemon {

  // Hold the union of all changes since the last complete encoded image.
  // A missed, reordered or coalesced patch cannot break the next one.
  class DesktopPatch {
  public:
    DesktopPatch();
    ~DesktopPatch();
    DesktopPatch(const DesktopPatch &) = delete;
    DesktopPatch &operator=(const DesktopPatch &) = delete;

    void invalidate() noexcept;
    void commit_base(uint32_t frame_id) noexcept;
    void observe(const CapturedDesktopFrame &frame) noexcept;
    bool prepare(const CapturedDesktopFrame &frame, const StreamViewport &viewport, uint32_t options = 0);
    bool prepare_detail(const CapturedDesktopFrame &frame, const StreamViewport &viewport, uint32_t options);
    [[nodiscard]] bool eligible(uint32_t options = 0) const noexcept;
    [[nodiscard]] bool batch() const noexcept { return !geometry_[0]; }
    [[nodiscard]] bool moved() const noexcept { return batch() && geometry_[2] > 0; }
    [[nodiscard]] bool multiple() const noexcept { return batch() && geometry_[1] > 1; }
    [[nodiscard]] uint32_t base() const noexcept { return base_; }
    [[nodiscard]] const auto &geometry() const noexcept { return geometry_; }
    [[nodiscard]] const auto &bgra() const noexcept { return pixels_; }

  private:
    struct Readback;
    std::unique_ptr<Readback> readback_;
    uint32_t base_ = 0;
    bool oversized_ = false;
    DesktopRect changed_ {};
    DirtyRegions parts_;
    DesktopMoves moves_;
    DirtyRegions detail_;
    [[nodiscard]] bool move_possible(uint32_t options) const noexcept;
    [[nodiscard]] bool multiple_possible(uint32_t options) const noexcept;
    bool prepare_parts(const CapturedDesktopFrame &frame, const StreamViewport &viewport,
                       std::span<const DesktopRect> rects, bool detail,
                       std::span<const DesktopMove> moves = {});
    std::array<uint16_t, 6> geometry_ {};
    std::vector<uint8_t> pixels_;
  };

}  // namespace vibe::host_daemon
