#pragma once

#if defined(VIBE_HAS_X11)
#include "host_session_display.h"

#include <algorithm>
#include <cstdint>
#include <vector>
#include <X11/Xlib.h>
#include <X11/extensions/Xrandr.h>

namespace vibe::host_daemon {

  struct X11MonitorRect {
    int x = 0;
    int y = 0;
    int width = 0;
    int height = 0;
    bool primary = false;
  };

  inline std::vector<X11MonitorRect> enumerate_x11_monitors(Display *display) {
    std::vector<X11MonitorRect> monitors;
    if (!display) return monitors;
    const Window root = DefaultRootWindow(display);
    int major = 0, minor = 0;
    if (XRRQueryVersion(display, &major, &minor)) {
      if (major > 1 || (major == 1 && minor >= 5)) {
        int count = 0;
        if (XRRMonitorInfo *info = XRRGetMonitors(display, root, True, &count)) {
          monitors.reserve(static_cast<std::size_t>(std::max(0, count)));
          for (int i = 0; i < count; ++i) {
            if (info[i].width <= 0 || info[i].height <= 0) continue;
            X11MonitorRect rect {info[i].x, info[i].y, info[i].width, info[i].height, info[i].primary != 0};
            if (rect.primary) monitors.insert(monitors.begin(), rect);
            else monitors.push_back(rect);
          }
          XRRFreeMonitors(info);
        }
      }
      if (monitors.empty() && (major > 1 || (major == 1 && minor >= 2))) {
        const RROutput primary = (major > 1 || minor >= 3) ? XRRGetOutputPrimary(display, root) : None;
        XRRScreenResources *res = (major > 1 || minor >= 3)
          ? XRRGetScreenResourcesCurrent(display, root)
          : XRRGetScreenResources(display, root);
        if (res) {
          for (int i = 0; i < res->ncrtc; ++i) {
            XRRCrtcInfo *crtc = XRRGetCrtcInfo(display, res, res->crtcs[i]);
            if (!crtc) continue;
            if (crtc->mode != None && crtc->width > 0 && crtc->height > 0) {
              const bool is_primary = primary != None && crtc->noutput > 0 &&
                std::find(crtc->outputs, crtc->outputs + crtc->noutput, primary) != crtc->outputs + crtc->noutput;
              X11MonitorRect rect {crtc->x, crtc->y, static_cast<int>(crtc->width),
                                   static_cast<int>(crtc->height), is_primary};
              if (is_primary) monitors.insert(monitors.begin(), rect);
              else monitors.push_back(rect);
            }
            XRRFreeCrtcInfo(crtc);
          }
          XRRFreeScreenResources(res);
        }
      }
    }
    if (monitors.empty()) {
      XWindowAttributes attrs {};
      if (XGetWindowAttributes(display, root, &attrs) && attrs.width > 0 && attrs.height > 0) {
        monitors.push_back({0, 0, attrs.width, attrs.height, true});
      } else {
        const int screen = DefaultScreen(display);
        const int w = DisplayWidth(display, screen);
        const int h = DisplayHeight(display, screen);
        if (w > 0 && h > 0) monitors.push_back({0, 0, w, h, true});
      }
    }
    return monitors;
  }

  inline bool resolve_x11_monitor(Display *display, uint32_t display_index, StreamViewport &out) {
    const auto monitors = enumerate_x11_monitors(display);
    if (monitors.empty()) return false;
    const auto &chosen = display_index < monitors.size() ? monitors[display_index] : monitors.front();
    out.x = chosen.x;
    out.y = chosen.y;
    out.width = chosen.width;
    out.height = chosen.height;
    return out.width > 0 && out.height > 0;
  }

}  // namespace vibe::host_daemon
#endif
