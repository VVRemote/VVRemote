/**
 * @file src/platform/windows/vsp_dxgi_cursor_bridge.h
 * @brief Legacy DXGI pointer-shape bridge stub. Active cursor delivery uses `vibe_server_cursor_event`
 *        in `desktop/stage-worker/src/host_cursor.cpp`.
 */
#pragma once

#include <cstddef>
#include <cstdint>
#include <optional>

namespace platf::dxgi {

  inline constexpr uint32_t kDxgiPtrTypeMonochrome = 1U;
  inline constexpr uint32_t kDxgiPtrTypeColor = 2U;
  inline constexpr uint32_t kDxgiPtrTypeMaskedColor = 4U;

  [[nodiscard]] inline bool should_forward_dxgi_pointer_update(
    uint32_t pointer_shape_buffer_size,
    bool mouse_updated,
    bool visible,
    const std::optional<bool> &last_forwarded_visible
  ) noexcept {
    if (pointer_shape_buffer_size > 0U) {
      return true;
    }
    if (!mouse_updated) {
      return false;
    }
    return !last_forwarded_visible.has_value() || *last_forwarded_visible != visible;
  }
  inline bool forward_dxgi_pointer_shape_to_vsp(
    uint32_t /*dxgi_type*/,
    uint32_t /*raw_width*/,
    uint32_t /*raw_height*/,
    uint32_t /*pitch*/,
    int32_t /*hotspot_x*/,
    int32_t /*hotspot_y*/,
    const uint8_t * /*buf*/,
    std::size_t /*buf_len*/,
    bool /*visible*/
  ) noexcept {
    return false;
  }

}  // namespace platf::dxgi
