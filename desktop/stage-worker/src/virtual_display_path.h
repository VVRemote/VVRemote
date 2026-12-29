#pragma once

#if defined(_WIN32)
#include <windows.h>
#include <cstdint>

namespace vibe::host_daemon {
  // QDC_ALL_PATHS also returns inactive paths with no mode indices.
  // Only an available target on the exact SudoVDA adapter may be activated.
  struct VirtualTarget {
    LUID adapter;
    UINT id;
    bool matches(const DISPLAYCONFIG_PATH_INFO &path) const noexcept {
      const auto &other = path.targetInfo.adapterId;
      return other.HighPart == adapter.HighPart && other.LowPart == adapter.LowPart &&
             path.targetInfo.id == id;
    }
  };

  inline bool prepare_exclusive_path(DISPLAYCONFIG_PATH_INFO &route, DISPLAYCONFIG_MODE_INFO &source,
                                     VirtualTarget target, uint32_t w, uint32_t h, uint32_t hz) {
    if (!target.matches(route) || !route.targetInfo.targetAvailable || !w || !h || !hz) return false;
    source = {};
    source.infoType = DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE;
    source.id = route.sourceInfo.id;
    source.adapterId = route.sourceInfo.adapterId;
    source.sourceMode.width = w;
    source.sourceMode.height = h;
    source.sourceMode.pixelFormat = DISPLAYCONFIG_PIXELFORMAT_32BPP;
    source.sourceMode.position = {0, 0};
    route.flags = DISPLAYCONFIG_PATH_ACTIVE;
    route.sourceInfo.modeInfoIdx = 0;
    route.targetInfo.modeInfoIdx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
    route.targetInfo.rotation = DISPLAYCONFIG_ROTATION_IDENTITY;
    route.targetInfo.scaling = DISPLAYCONFIG_SCALING_PREFERRED;
    route.targetInfo.refreshRate = {hz, 1};
    route.targetInfo.scanLineOrdering = DISPLAYCONFIG_SCANLINE_ORDERING_PROGRESSIVE;
    return true;
  }
}
#endif
