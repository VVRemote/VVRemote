/**
 * @file src/platform/windows/vsp_dxgi_cursor_bridge.h
 * @brief Legacy DXGI pointer-shape bridge stub. Active cursor delivery uses `vibe_server_cursor_event`
 *        in `desktop/stage-worker/src/host_cursor.cpp`.
 */
#pragma once

#include <cstddef>
#include <cstdint>

namespace platf::dxgi {

  inline constexpr uint32_t kDxgiPtrTypeMonochrome = 1U;
  inline constexpr uint32_t kDxgiPtrTypeColor = 2U;
  inline constexpr uint32_t kDxgiPtrTypeMaskedColor = 4U;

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
