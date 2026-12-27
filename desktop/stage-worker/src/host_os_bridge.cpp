/**
 * @file desktop/stage-worker/src/host_os_bridge.cpp
 * @brief Cross-platform implementation of `HostOsBridge`.
 */
#include "host_os_bridge.h"
#include "clipboard_platform.h"

#include <algorithm>
#include <cstdlib>
#include <cstring>
#include <fstream>

#if defined(_WIN32)
  #include <winsock2.h>
  #include <ws2tcpip.h>
  #include <windows.h>
  #include <iphlpapi.h>
  #include "host_lan_selection.h"
  #include <shellapi.h>
  #include "host_win_session.h"
  #include "src/platform/windows/win32_input_builder.h"
  #include "src/platform/windows/winlogon_broker_client.h"
#else
  #include <arpa/inet.h>
  #include <ifaddrs.h>
  #include <net/if.h>
  #include <netdb.h>
  #include <netinet/in.h>
  #include <sys/socket.h>
  #include <unistd.h>
  #if defined(VIBE_HAS_X11)
    #include <X11/Xlib.h>
    #include <X11/Xutil.h>
    #include <X11/keysym.h>
    #include <X11/extensions/XTest.h>
  #endif
#endif
#include "host_input_x11.h"

#if defined(VIBE_HAS_X11)
void initialize_host_x11() { XInitThreads(); }
#endif

namespace vibe::host_daemon {

  namespace {

#if !defined(_WIN32) && defined(VIBE_HAS_X11)
    KeySym vk_to_x11_keysym(uint16_t modcode) noexcept {
      const auto vk = uint8_t(modcode);
      if (vk >= 'A' && vk <= 'Z') return static_cast<KeySym>(XK_a + (vk - 'A'));
      if (vk >= '0' && vk <= '9') return static_cast<KeySym>(XK_0 + (vk - '0'));
      if (vk >= 0x70 && vk <= 0x7B) return static_cast<KeySym>(XK_F1 + (vk - 0x70));
      if (vk >= 0x60 && vk <= 0x69) return static_cast<KeySym>(XK_KP_0 + (vk - 0x60));
      switch (vk) {
        case 0x08: return XK_BackSpace;
        case 0x09: return XK_Tab;
        case 0x0D: return modcode & 0x100 ? XK_KP_Enter : XK_Return;
        case 0x13: return XK_Pause;
        case 0x14: return XK_Caps_Lock;
        case 0x10:
        case 0xA0: return XK_Shift_L;
        case 0xA1: return XK_Shift_R;
        case 0x11:
        case 0xA2: return XK_Control_L;
        case 0xA3: return XK_Control_R;
        case 0x12:
        case 0xA4: return XK_Alt_L;
        case 0xA5: return XK_Alt_R;
        case 0x1B: return XK_Escape;
        case 0x20: return XK_space;
        case 0x21: return XK_Page_Up;
        case 0x22: return XK_Page_Down;
        case 0x23: return XK_End;
        case 0x24: return XK_Home;
        case 0x25: return XK_Left;
        case 0x26: return XK_Up;
        case 0x27: return XK_Right;
        case 0x28: return XK_Down;
        case 0x2C: return XK_Print;
        case 0x2D: return XK_Insert;
        case 0x2E: return XK_Delete;
        case 0x5B: return XK_Super_L;
        case 0x5C: return XK_Super_R;
        case 0x5D: return XK_Menu;
        case 0x6A: return XK_KP_Multiply;
        case 0x6B: return XK_KP_Add;
        case 0x6D: return XK_KP_Subtract;
        case 0x6E: return XK_KP_Decimal;
        case 0x6F: return XK_KP_Divide;
        case 0x90: return XK_Num_Lock;
        case 0x91: return XK_Scroll_Lock;
        case 0xBA: return XK_semicolon;
        case 0xBB: return XK_equal;
        case 0xBC: return XK_comma;
        case 0xBD: return XK_minus;
        case 0xBE: return XK_period;
        case 0xBF: return XK_slash;
        case 0xC0: return XK_grave;
        case 0xDB: return XK_bracketleft;
        case 0xDC: return XK_backslash;
        case 0xDD: return XK_bracketright;
        case 0xDE: return XK_apostrophe;
        default: return NoSymbol;
      }
    }
#endif

  }  // namespace

  HostOsBridge::HostOsBridge() : download_dir_(default_downloads_dir()) {
#if !defined(__APPLE__)
    // On macOS the receiver creates the target at first transfer. Touching
    // Downloads here would trigger a Files and Folders prompt on startup.
    std::error_code ec;
    std::filesystem::create_directories(download_dir_, ec);
#endif
#if !defined(_WIN32) && defined(VIBE_HAS_X11)
    x_display_ = XOpenDisplay(nullptr);
#endif
  }

  HostOsBridge::~HostOsBridge() {
    cancel_touch();
    clear_held_inputs();
#if !defined(_WIN32) && defined(VIBE_HAS_X11)
    std::lock_guard<std::mutex> x_lock(x_mutex_);
    if (x_display_ != nullptr) {
      XCloseDisplay(static_cast<Display *>(x_display_));
      x_display_ = nullptr;
    }
#endif
  }

  std::filesystem::path HostOsBridge::default_app_config_dir() {
#if defined(_WIN32)
    wchar_t buf[MAX_PATH] = {};
    const DWORD n = GetEnvironmentVariableW(L"APPDATA", buf, MAX_PATH);
    if (n > 0 && n < MAX_PATH) {
      return std::filesystem::path(buf) / "VVRemote";
    }
#elif defined(__APPLE__)
    if (const char *home = std::getenv("HOME"); home != nullptr && home[0] != '\0') {
      return std::filesystem::path(home) / "Library" / "Application Support" / "VVRemote";
    }
#else
    if (const char *xdg = std::getenv("XDG_CONFIG_HOME"); xdg != nullptr && xdg[0] != '\0') {
      return std::filesystem::path(xdg) / "vvremote";
    }
    if (const char *home = std::getenv("HOME"); home != nullptr && home[0] != '\0') {
      return std::filesystem::path(home) / ".config" / "vvremote";
    }
#endif
    return std::filesystem::temp_directory_path() / "vvremote";
  }

  std::filesystem::path HostOsBridge::default_downloads_dir() {
#if defined(_WIN32)
    wchar_t buf[MAX_PATH] = {};
    const DWORD n = GetEnvironmentVariableW(L"USERPROFILE", buf, MAX_PATH);
    if (n > 0 && n < MAX_PATH) {
      std::wstring prof(buf, n);
      std::wstring lower = prof;
      std::transform(lower.begin(), lower.end(), lower.begin(), [](wchar_t ch) {
        return static_cast<wchar_t>(::towlower(ch));
      });
      if (lower.find(L"\\systemprofile") == std::wstring::npos) {
        const auto candidate = std::filesystem::path(prof) / "Downloads" / "VVRemote";
        std::error_code ec;
        if (std::filesystem::exists(candidate, ec) || std::filesystem::create_directories(candidate, ec)) {
          return candidate;
        }
      }
    }
    const DWORD pd = GetEnvironmentVariableW(L"PROGRAMDATA", buf, MAX_PATH);
    if (pd > 0 && pd < MAX_PATH) {
      return std::filesystem::path(std::wstring(buf, pd)) / "VVRemote" / "Downloads";
    }
#else
    if (const char *home = std::getenv("HOME"); home != nullptr && home[0] != '\0') {
      return std::filesystem::path(home) / "Downloads" / "VVRemote";
    }
#endif
    return std::filesystem::temp_directory_path() / "VVRemote-Downloads";
  }

  namespace {

#if !defined(_WIN32)
    int score_candidate_lan_ipv4(uint8_t a, uint8_t b, uint8_t c, uint8_t d) noexcept {
      if (a == 0U || a == 127U || a >= 224U || d == 255U) return 0;
      if (a == 169U && b == 254U) return 0;
      // Reject Clash/Mihomo/Sing-box Fake-IP TUN (`198.18.0.0/15`), EasyTier (`10.144/16`, `10.126/16`), and CGNAT (`100.64/10`).
      if (a == 198U && (b == 18U || b == 19U)) return 0;
      if (a == 10U && (b == 144U || b == 126U)) return 0;
      if (a == 100U && b >= 64U && b <= 127U) return 0;
      if (a == 192U && b == 168U) return c == 56U ? 55 : 100;
      if (a == 172U && b == 20U && c == 10U) return 98;
      if (a == 10U) return 90;
      if (a == 172U && b >= 16U && b <= 31U) return (b >= 17U && b <= 19U) ? 50 : 75;
      return 60;
    }
#endif

  }  // namespace

  std::string HostOsBridge::detect_local_lan_ipv4() {
#if defined(_WIN32)
    // Use connected adapters and their actual local routes. Guessed gateway
    // addresses can lead to a host-only switch, even with a wired LAN.
    MIB_UNICASTIPADDRESS_TABLE *addresses = nullptr;
    if (GetUnicastIpAddressTable(AF_INET, &addresses) != NO_ERROR) return "127.0.0.1";
    MIB_IPFORWARD_TABLE2 *routes = nullptr;
    if (GetIpForwardTable2(AF_INET, &routes) != NO_ERROR) routes = nullptr;
    lan::Selection selection;
    for (ULONG i = 0; i < addresses->NumEntries; ++i) {
      const auto &addr = addresses->Table[i];
      const auto ip = ntohl(addr.Address.Ipv4.sin_addr.s_addr);
      if (!lan::eligible(ip) || addr.SkipAsSource || addr.DadState != IpDadStatePreferred) continue;
      MIB_IF_ROW2 link {};
      link.InterfaceLuid = addr.InterfaceLuid;
      if (GetIfEntry2(&link) != NO_ERROR || link.OperStatus != IfOperStatusUp ||
          link.MediaConnectState == MediaConnectStateDisconnected ||
          link.Type == IF_TYPE_SOFTWARE_LOOPBACK || link.Type == IF_TYPE_TUNNEL) continue;
      MIB_IPINTERFACE_ROW iface {};
      iface.Family = AF_INET;
      iface.InterfaceLuid = addr.InterfaceLuid;
      if (GetIpInterfaceEntry(&iface) != NO_ERROR || !iface.Connected) continue;
      lan::Candidate candidate{ip, link.InterfaceAndOperStatusFlags.HardwareInterface != 0,
                               iface.Metric, addr.OnLinkPrefixLength};
      if (routes && !iface.DisableDefaultRoutes) {
        for (ULONG j = 0; j < routes->NumEntries; ++j) {
          const auto &route = routes->Table[j];
          if (route.InterfaceLuid.Value != addr.InterfaceLuid.Value ||
              route.DestinationPrefix.PrefixLength || route.Loopback || !route.ValidLifetime) continue;
          candidate.consider_gateway(ntohl(route.NextHop.Ipv4.sin_addr.s_addr), route.Metric);
        }
      }
      selection.consider(candidate);
    }
    if (routes) FreeMibTable(routes);
    FreeMibTable(addresses);
    IN_ADDR chosen {};
    chosen.s_addr = htonl(selection.address());
    char text[INET_ADDRSTRLEN] {};
    if (chosen.s_addr && InetNtopA(AF_INET, &chosen, text, sizeof(text))) return text;
    return "127.0.0.1";
#else
    std::string best_ip = "127.0.0.1";
    int best_score = 0;

    auto consider_sin = [&](const sockaddr_in &sin, int bonus) {
      const uint32_t host_u32 = ntohl(sin.sin_addr.s_addr);
      const auto a = static_cast<uint8_t>((host_u32 >> 24U) & 0xFFU);
      const auto b = static_cast<uint8_t>((host_u32 >> 16U) & 0xFFU);
      const auto c = static_cast<uint8_t>((host_u32 >> 8U) & 0xFFU);
      const auto d = static_cast<uint8_t>(host_u32 & 0xFFU);
      const int base = score_candidate_lan_ipv4(a, b, c, d);
      if (base <= 0) return;
      const int total = base + bonus;
      if (total > best_score) {
        char ip_buf[INET_ADDRSTRLEN] = {};
        if (inet_ntop(AF_INET, &sin.sin_addr, ip_buf, sizeof(ip_buf)) != nullptr) {
          best_score = total;
          best_ip = ip_buf;
        }
      }
    };

    ifaddrs *ifa_list = nullptr;
    if (::getifaddrs(&ifa_list) == 0 && ifa_list != nullptr) {
      for (const ifaddrs *ifa = ifa_list; ifa != nullptr; ifa = ifa->ifa_next) {
        if (ifa->ifa_addr == nullptr || ifa->ifa_addr->sa_family != AF_INET) continue;
        if ((ifa->ifa_flags & IFF_UP) == 0 || (ifa->ifa_flags & IFF_LOOPBACK) != 0) continue;
        const std::string ifname = ifa->ifa_name != nullptr ? ifa->ifa_name : "";
        if (ifname == "bridge0" || ifname.rfind("tun", 0) == 0 || ifname.rfind("utun", 0) == 0 ||
            ifname.rfind("docker", 0) == 0 || ifname.rfind("br-", 0) == 0 ||
            ifname.rfind("veth", 0) == 0 || ifname.rfind("virbr", 0) == 0 ||
            ifname.rfind("vboxnet", 0) == 0 || ifname.rfind("vmnet", 0) == 0 ||
            ifname.rfind("awdl", 0) == 0 || ifname.rfind("llw", 0) == 0 ||
            ifname.rfind("anpi", 0) == 0) {
          continue;
        }
        consider_sin(*reinterpret_cast<const sockaddr_in *>(ifa->ifa_addr), 15);
      }
      ::freeifaddrs(ifa_list);
    }
    for (const char *probe_dst : {"192.168.43.1", "172.20.10.1", "192.168.1.1", "10.0.0.1", "223.5.5.5"}) {
      const int s = ::socket(AF_INET, SOCK_DGRAM, 0);
      if (s < 0) continue;
      sockaddr_in dst {};
      dst.sin_family = AF_INET;
      dst.sin_port = htons(53);
      inet_pton(AF_INET, probe_dst, &dst.sin_addr);
      if (::connect(s, reinterpret_cast<const sockaddr *>(&dst), sizeof(dst)) == 0) {
        sockaddr_in local {};
        socklen_t namelen = sizeof(local);
        if (::getsockname(s, reinterpret_cast<sockaddr *>(&local), &namelen) == 0) {
          consider_sin(local, 0);
        }
      }
      ::close(s);
    }
    return best_ip;
#endif
  }

  void HostOsBridge::set_download_directory(const std::string &dir) {
    if (dir.empty()) {
      return;
    }
    std::lock_guard<std::mutex> lock(mtx_);
    download_dir_ = std::filesystem::path(dir);
#if !defined(__APPLE__)
    std::error_code ec;
    std::filesystem::create_directories(download_dir_, ec);
#endif
  }

  std::string HostOsBridge::download_directory() const {
    std::lock_guard<std::mutex> lock(mtx_);
    return download_dir_.string();
  }

  vibe::bridge::VspHostInputSinks HostOsBridge::make_live_input_sinks(
    std::function<void(const VibeCReconfigureEvent &)> on_reconfigure_cb
  ) {
    vibe::bridge::VspHostInputSinks sinks {};
    sinks.on_relative_mouse = [this](uint8_t /*track*/, int32_t dx, int32_t dy) {
      inject_relative_mouse(dx, dy);
      pointer_update_.store(true, std::memory_order_relaxed);
    };
    sinks.on_absolute_mouse = [this](uint8_t /*track*/, int32_t x, int32_t y) {
      inject_absolute_mouse(x, y);
      pointer_update_.store(true, std::memory_order_relaxed);
    };
    sinks.on_mouse_button = [this](uint8_t /*track*/, int btn, bool rel) {
      inject_mouse_button(btn, rel);
      pointer_update_.store(true, std::memory_order_relaxed);
    };
    sinks.on_vertical_scroll = [this](uint8_t /*track*/, int32_t d120) {
      inject_vertical_scroll(d120);
      pointer_update_.store(true, std::memory_order_relaxed);
    };
    sinks.on_horizontal_scroll = [this](uint8_t /*track*/, int32_t d120) {
      inject_horizontal_scroll(d120);
      pointer_update_.store(true, std::memory_order_relaxed);
    };
    sinks.on_keyboard_key = [this](uint8_t /*track*/, uint16_t modcode, bool rel, uint8_t flags) {
      inject_keyboard_key(modcode, rel, flags);
    };
    sinks.on_unicode_utf8 = [this](uint8_t /*track*/, std::string_view utf8) {
      inject_unicode_utf8(utf8);
    };
    sinks.on_touch_frame = [this](const vibe::quic::TouchFramePacket &frame) {
      std::lock_guard<std::mutex> lock(touch_mutex_);
      if (is_input_paused() || frame.info.track_id != 0) return;
      touch_.update(frame.contacts, [this](const auto &slots) { return emit_touch(slots); });
    };
    sinks.on_gamepad = [this](const VibeCServerGamepadEvent &event) {
      std::lock_guard<std::mutex> guard(touch_mutex_);
      if (!is_input_paused()) gamepads_.submit(event);
    };
    sinks.on_cancel_all_pointers = [this]() {
      clear_held_inputs();
      cancel_touch();
      gamepads_.clear();
#if defined(__APPLE__)
      mac_input_.release_all();
#endif
    };
    sinks.on_reconfigure = std::move(on_reconfigure_cb);
    return sinks;
  }

  void HostOsBridge::set_stream_viewport(const StreamViewport &viewport) noexcept {
    std::lock_guard<std::mutex> lock(touch_mutex_);
    if (viewport_ == viewport) return;
    touch_.cancel_all([this](const auto &slots) { return emit_touch(slots); });
    std::lock_guard<std::mutex> viewport_lock(viewport_mutex_);
    viewport_ = viewport;
  }

  void HostOsBridge::cancel_touch() noexcept {
    std::lock_guard<std::mutex> lock(touch_mutex_);
    touch_.cancel_all([this](const auto &slots) { return emit_touch(slots); });
  }

  void HostOsBridge::set_input_paused(bool paused) noexcept {
    if (paused) {
      clear_held_inputs();
    }
    std::lock_guard<std::mutex> lock(touch_mutex_);
    if (paused) gamepads_.clear();
    if (paused) touch_.cancel_all([this](const auto &slots) { return emit_touch(slots); });
#if defined(__APPLE__)
    mac_input_.pause(paused);
#endif
    input_paused_.store(paused, std::memory_order_release);
  }

  bool HostOsBridge::emit_touch(const HostTouchInput::Contacts &contacts) noexcept {
#if defined(_WIN32)
    static const bool ready = InitializeTouchInjection(VSP_MAX_TOUCH_CONTACTS_PER_FRAME, TOUCH_FEEDBACK_NONE) != FALSE;
    if (viewport_.content_w > 0 && viewport_.content_h > 0) {
      std::array<POINTER_TOUCH_INFO, VSP_MAX_TOUCH_CONTACTS_PER_FRAME> points {};
      std::array<POINTER_TYPE_INFO, VSP_MAX_TOUCH_CONTACTS_PER_FRAME> synth_points {};
      UINT32 count = 0;
      for (std::size_t i = 0; i < contacts.size(); ++i) {
        const auto &s = contacts[i];
        if (!s.phase) continue;
        const LONG px = viewport_.pixel_x(s.x);
        const LONG py = viewport_.pixel_y(s.y);
        auto &p = points[count];
        p.pointerInfo.pointerType = PT_TOUCH;
        p.pointerInfo.pointerId = static_cast<UINT32>(i + 1);
        p.pointerInfo.ptPixelLocation.x = px;
        p.pointerInfo.ptPixelLocation.y = py;
        if (s.phase == VSP_TOUCH_PHASE_UP || s.phase == VSP_TOUCH_PHASE_CANCEL) {
          p.pointerInfo.pointerFlags = POINTER_FLAG_UP;
          if (s.phase == VSP_TOUCH_PHASE_CANCEL) p.pointerInfo.pointerFlags |= POINTER_FLAG_CANCELED;
        } else {
          p.pointerInfo.pointerFlags = POINTER_FLAG_INRANGE | POINTER_FLAG_INCONTACT |
              (s.phase == VSP_TOUCH_PHASE_DOWN ? POINTER_FLAG_DOWN : POINTER_FLAG_UPDATE);
          p.touchMask = TOUCH_MASK_PRESSURE | TOUCH_MASK_CONTACTAREA;
          p.rcContact = RECT {px - 2, py - 2, px + 2, py + 2};
          p.pressure = static_cast<UINT32>(s.pressure > 0 ? std::lround(s.pressure * 1024.f) : 512);
        }
        synth_points[count].type = PT_TOUCH;
        synth_points[count].touchInfo = p;
        ++count;
      }
      if (count == 0) return true;

      bool secure_desk = false;
      const bool needs_broker =
        platf::winlogon_broker::WinlogonBrokerClient::instance().has_broker_held_pointers() ||
        platf::winlogon_broker::does_input_target_require_broker(nullptr, &secure_desk);
      if (needs_broker) {
        if (secure_desk &&
            !platf::winlogon_broker::WinlogonBrokerClient::instance().is_winlogon_desktop_input_authorized()) {
          return false;
        }
        return platf::winlogon_broker::dispatch_pointer_uipi_safe(synth_points.data(), count);
      } else if (ready) {
        if (InjectTouchInput(count, points.data())) return true;
        if (GetLastError() == ERROR_NOT_READY) {
          Sleep(1);
          if (InjectTouchInput(count, points.data())) return true;
        }
      }
    }
#endif
    // Single-contact mouse fallback when native touch injection is unavailable.
    const auto &primary = contacts.front();
    if (!primary.phase) return true;
    inject_absolute_mouse(std::lround(primary.x * 65535.f), std::lround(primary.y * 65535.f));
    if (primary.phase == VSP_TOUCH_PHASE_DOWN) inject_mouse_button(1, false);
    if (primary.phase == VSP_TOUCH_PHASE_UP || primary.phase == VSP_TOUCH_PHASE_CANCEL) {
      inject_mouse_button(1, true);
    }
    return true;
  }

  void HostOsBridge::inject_relative_mouse(int32_t dx, int32_t dy) noexcept {
    if (is_input_paused() || (dx == 0 && dy == 0)) return;
#if defined(_WIN32)
    INPUT inp {};
    inp.type = INPUT_MOUSE;
    inp.mi.dx = dx;
    inp.mi.dy = dy;
    inp.mi.dwFlags = MOUSEEVENTF_MOVE;
    (void) platf::winlogon_broker::dispatch_input_uipi_safe(inp);
#elif defined(__APPLE__)
    mac_input_.move(dx, dy, nullptr);
#elif defined(VIBE_HAS_X11)
    std::lock_guard<std::mutex> x_lock(x_mutex_);
    if (x_display_ != nullptr) {
      auto *dpy = static_cast<Display *>(x_display_);
      XTestFakeRelativeMotionEvent(dpy, dx, dy, CurrentTime);
      XFlush(dpy);
    }
#else
    (void) dx;
    (void) dy;
#endif
  }

  void HostOsBridge::inject_absolute_mouse(int32_t norm_x_65535, int32_t norm_y_65535) noexcept {
    if (is_input_paused()) return;
    const int32_t cx = std::clamp(norm_x_65535, 0, 65535);
    const int32_t cy = std::clamp(norm_y_65535, 0, 65535);
#if defined(_WIN32)
    INPUT inp {};
    inp.type = INPUT_MOUSE;
    std::lock_guard<std::mutex> viewport_lock(viewport_mutex_);
    if (viewport_.content_w <= 0 || viewport_.content_h <= 0) return;
    if (!win_session::is_current_session_wts_active()) {
      const int px = viewport_.pixel_x(cx / 65535.f) - viewport_.x;
      const int py = viewport_.pixel_y(cy / 65535.f) - viewport_.y;
      inp.mi.dx = MulDiv(px, 65535, std::max(1, viewport_.width - 1));
      inp.mi.dy = MulDiv(py, 65535, std::max(1, viewport_.height - 1));
      inp.mi.dwFlags = MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE;
    } else {
      const int px = viewport_.pixel_x(cx / 65535.f) - GetSystemMetrics(SM_XVIRTUALSCREEN);
      const int py = viewport_.pixel_y(cy / 65535.f) - GetSystemMetrics(SM_YVIRTUALSCREEN);
      inp.mi.dx = MulDiv(px, 65535, std::max(1, GetSystemMetrics(SM_CXVIRTUALSCREEN) - 1));
      inp.mi.dy = MulDiv(py, 65535, std::max(1, GetSystemMetrics(SM_CYVIRTUALSCREEN) - 1));
      inp.mi.dwFlags = MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK;
    }
    (void) platf::winlogon_broker::dispatch_input_uipi_safe(inp);
#elif defined(__APPLE__)
    const auto view = stream_viewport();
    mac_input_.move(cx, cy, &view);
#elif defined(VIBE_HAS_X11)
    const auto view = stream_viewport();
    std::lock_guard<std::mutex> x_lock(x_mutex_);
    if (x_display_ != nullptr) {
      auto *dpy = static_cast<Display *>(x_display_);
      const int scr = DefaultScreen(dpy);
      const int px = view.content_w > 0 ? view.pixel_x(cx / 65535.f) :
          (cx * std::max(1, DisplayWidth(dpy, scr) - 1)) / 65535;
      const int py = view.content_h > 0 ? view.pixel_y(cy / 65535.f) :
          (cy * std::max(1, DisplayHeight(dpy, scr) - 1)) / 65535;
      XTestFakeMotionEvent(dpy, scr, px, py, CurrentTime);
      XFlush(dpy);
    }
#else
    (void) cx;
    (void) cy;
#endif
  }

  void HostOsBridge::inject_mouse_button(int button_number, bool release) noexcept {
    if (is_input_paused() && !release) return;
#if defined(_WIN32)
    INPUT inp {};
    inp.type = INPUT_MOUSE;
    switch (button_number) {
      case 1: inp.mi.dwFlags = release ? MOUSEEVENTF_LEFTUP : MOUSEEVENTF_LEFTDOWN; break;
      case 2: inp.mi.dwFlags = release ? MOUSEEVENTF_MIDDLEUP : MOUSEEVENTF_MIDDLEDOWN; break;
      case 3: inp.mi.dwFlags = release ? MOUSEEVENTF_RIGHTUP : MOUSEEVENTF_RIGHTDOWN; break;
      case 4:
        inp.mi.dwFlags = release ? MOUSEEVENTF_XUP : MOUSEEVENTF_XDOWN;
        inp.mi.mouseData = XBUTTON1;
        break;
      case 5:
        inp.mi.dwFlags = release ? MOUSEEVENTF_XUP : MOUSEEVENTF_XDOWN;
        inp.mi.mouseData = XBUTTON2;
        break;
      default: return;
    }
    (void) platf::winlogon_broker::dispatch_input_uipi_safe(inp);
#elif defined(__APPLE__)
    mac_input_.button(button_number, release);
#elif defined(VIBE_HAS_X11)
    const unsigned int xbtn = x11_input::map_mouse_button(button_number);
    if (xbtn == 0U) return;
    std::lock_guard<std::mutex> x_lock(x_mutex_);
    if (x_display_ != nullptr) {
      auto *dpy = static_cast<Display *>(x_display_);
      XTestFakeButtonEvent(dpy, xbtn, release ? False : True, CurrentTime);
      if (xbtn < held_x11_buttons_.size()) {
        held_x11_buttons_[xbtn] = !release;
      }
      XFlush(dpy);
    }
#else
    (void) button_number;
    (void) release;
#endif
  }

  void HostOsBridge::inject_vertical_scroll(int32_t wheel_delta_120) noexcept {
    if (is_input_paused() || wheel_delta_120 == 0) return;
#if defined(_WIN32)
    INPUT inp {};
    inp.type = INPUT_MOUSE;
    inp.mi.dwFlags = MOUSEEVENTF_WHEEL;
    inp.mi.mouseData = static_cast<DWORD>(wheel_delta_120);
    (void) platf::winlogon_broker::dispatch_input_uipi_safe(inp);
#elif defined(__APPLE__)
    mac_input_.scroll(wheel_delta_120, 0);
#elif defined(VIBE_HAS_X11)
    std::lock_guard<std::mutex> x_lock(x_mutex_);
    if (x_display_ != nullptr) {
      auto *dpy = static_cast<Display *>(x_display_);
      wheel_y_ += std::clamp(wheel_delta_120,-1920,1920);
      const unsigned int btn = (wheel_y_ > 0) ? 4U : 5U;
      const int clicks = std::abs(wheel_y_) / 120;
      wheel_y_ %= 120;
      if (!clicks) return;
      for (int i = 0; i < clicks; ++i) {
        XTestFakeButtonEvent(dpy, btn, True, CurrentTime);
        XTestFakeButtonEvent(dpy, btn, False, CurrentTime);
      }
      XFlush(dpy);
    }
#else
    (void) wheel_delta_120;
#endif
  }

  void HostOsBridge::inject_horizontal_scroll(int32_t hwheel_delta_120) noexcept {
    if (is_input_paused() || hwheel_delta_120 == 0) return;
#if defined(_WIN32)
    INPUT inp {};
    inp.type = INPUT_MOUSE;
    inp.mi.dwFlags = MOUSEEVENTF_HWHEEL;
    inp.mi.mouseData = static_cast<DWORD>(hwheel_delta_120);
    (void) platf::winlogon_broker::dispatch_input_uipi_safe(inp);
#elif defined(__APPLE__)
    mac_input_.scroll(0, hwheel_delta_120);
#elif defined(VIBE_HAS_X11)
    std::lock_guard<std::mutex> x_lock(x_mutex_);
    if (x_display_ != nullptr) {
      auto *dpy = static_cast<Display *>(x_display_);
      wheel_x_ += std::clamp(hwheel_delta_120,-1920,1920);
      const unsigned int btn = (wheel_x_ > 0) ? 7U : 6U;
      const int clicks = std::abs(wheel_x_) / 120;
      wheel_x_ %= 120;
      if (!clicks) return;
      for (int i = 0; i < clicks; ++i) {
        XTestFakeButtonEvent(dpy, btn, True, CurrentTime);
        XTestFakeButtonEvent(dpy, btn, False, CurrentTime);
      }
      XFlush(dpy);
    }
#else
    (void) hwheel_delta_120;
#endif
  }

  namespace {
    bool is_non_repeatable_vk(uint8_t vk) noexcept {
      switch (vk) {
        case 0x00:
        case 0x10: case 0x11: case 0x12:  // VK_SHIFT, VK_CONTROL, VK_MENU
        case 0x13: case 0x14:             // VK_PAUSE, VK_CAPITAL
        case 0x2C:                        // VK_SNAPSHOT
        case 0x5B: case 0x5C:             // VK_LWIN, VK_RWIN
        case 0x90: case 0x91:             // VK_NUMLOCK, VK_SCROLL
        case 0xA0: case 0xA1:             // VK_LSHIFT, VK_RSHIFT
        case 0xA2: case 0xA3:             // VK_LCONTROL, VK_RCONTROL
        case 0xA4: case 0xA5:             // VK_LMENU, VK_RMENU
          return true;
        default:
          return false;
      }
    }

    std::pair<std::chrono::milliseconds, std::chrono::milliseconds> query_os_typematic_timings() noexcept {
      int delay_ms = 400;
      int interval_ms = 33;
#if defined(_WIN32)
      DWORD delay_idx = 1;
      if (SystemParametersInfoW(SPI_GETKEYBOARDDELAY, 0, &delay_idx, 0)) {
        delay_ms = std::clamp(static_cast<int>(delay_idx + 1U) * 250, 250, 1000);
      }
      DWORD speed_idx = 31;
      if (SystemParametersInfoW(SPI_GETKEYBOARDSPEED, 0, &speed_idx, 0)) {
        const int clamped = std::clamp(static_cast<int>(speed_idx), 0, 31);
        interval_ms = 33 + ((31 - clamped) * 367) / 31;
      }
#endif
      return {std::chrono::milliseconds(delay_ms), std::chrono::milliseconds(interval_ms)};
    }
  }  // namespace

  void HostOsBridge::emit_os_keyboard_key(uint16_t modcode, bool release, uint8_t flags) noexcept {
#if defined(_WIN32)
    INPUT inp = platf::win32_input::build_win32_keyboard_input(modcode, release, flags, true);
    (void) platf::winlogon_broker::dispatch_input_uipi_safe(inp);
#elif defined(__APPLE__)
    (void) flags;  // E0 is already encoded in modcode.
    mac_input_.key(modcode, release, !release && repeat_modcode_ == modcode);
#elif defined(VIBE_HAS_X11)
    (void) flags;
    std::lock_guard<std::mutex> x_lock(x_mutex_);
    if (x_display_ != nullptr) {
      auto *dpy = static_cast<Display *>(x_display_);
      const KeySym ks = vk_to_x11_keysym(modcode);
      if (ks != NoSymbol) {
        const KeyCode kc = XKeysymToKeycode(dpy, ks);
        if (kc != 0) {
          XTestFakeKeyEvent(dpy, kc, release ? False : True, CurrentTime);
          held_x11_keys_[kc] = !release;
          XFlush(dpy);
        }
      }
    }
#else
    (void) modcode;
    (void) release;
    (void) flags;
#endif
  }

  void HostOsBridge::inject_keyboard_key(uint16_t modcode, bool release, uint8_t flags) noexcept {
    if (is_input_paused() && !release) {
      clear_held_inputs();
      return;
    }
    const uint8_t base_vk = static_cast<uint8_t>(modcode & 0xFFU);
    const auto now = std::chrono::steady_clock::now();
    std::lock_guard<std::mutex> lock(repeat_mutex_);
    if (is_input_paused() && !release) return;
    emit_os_keyboard_key(modcode, release, flags);
    if (release) {
      if (repeat_modcode_ == modcode) {
        repeat_modcode_ = 0;
      }
      return;
    }
    if (is_non_repeatable_vk(base_vk)) {
      return;
    }
    if (repeat_modcode_ == modcode) {
      next_repeat_tp_ = now + repeat_interval_;
    } else {
      const auto [initial_delay, interval] = query_os_typematic_timings();
      repeat_modcode_ = modcode;
      repeat_flags_ = flags;
      repeat_interval_ = interval;
      next_repeat_tp_ = now + initial_delay;
    }
  }

  void HostOsBridge::clear_held_inputs() noexcept {
    {
      std::lock_guard<std::mutex> lock(repeat_mutex_);
      repeat_modcode_ = 0;
      repeat_flags_ = 0;
    }
#if defined(__APPLE__)
    mac_input_.release_all();
#elif !defined(_WIN32) && defined(VIBE_HAS_X11)
    std::lock_guard<std::mutex> x_lock(x_mutex_);
    if (x_display_ != nullptr) {
      auto *dpy = static_cast<Display *>(x_display_);
      bool emitted = false;
      for (unsigned int btn = 0; btn < held_x11_buttons_.size(); ++btn) {
        if (held_x11_buttons_[btn]) {
          XTestFakeButtonEvent(dpy, btn, False, CurrentTime);
          held_x11_buttons_[btn] = false;
          emitted = true;
        }
      }
      for (unsigned int kc = 0; kc < held_x11_keys_.size(); ++kc) {
        if (held_x11_keys_[kc]) {
          XTestFakeKeyEvent(dpy, static_cast<KeyCode>(kc), False, CurrentTime);
          held_x11_keys_[kc] = false;
          emitted = true;
        }
      }
      if (emitted) {
        XFlush(dpy);
      }
    } else {
      held_x11_buttons_.fill(false);
      held_x11_keys_.fill(false);
    }
    wheel_x_ = 0;
    wheel_y_ = 0;
#endif
  }

  void HostOsBridge::tick_held_inputs() noexcept {
    if (is_input_paused()) {
      return;
    }
#if defined(_WIN32)
    static std::atomic<int> last_wts_active {-1};
    const int cur_wts_active = win_session::is_current_session_wts_active() ? 1 : 0;
    const int prev_wts_active = last_wts_active.exchange(cur_wts_active, std::memory_order_acq_rel);
    if (prev_wts_active >= 0 && prev_wts_active != cur_wts_active) {
      clear_held_inputs();
      return;
    }
#endif
    const auto now = std::chrono::steady_clock::now();
#if !defined(__APPLE__)
    {
      std::lock_guard<std::mutex> lock(touch_mutex_);
      if (!is_input_paused()) {
        touch_.keep_alive(now, [this](const auto &slots) { return emit_touch(slots); });
      }
    }
#endif
    // Decide and inject under the same lock as KEY_UP. Never emit a due
    // repeat after another thread has already released its key.
    std::lock_guard<std::mutex> lock(repeat_mutex_);
    if (repeat_modcode_ != 0 && now >= next_repeat_tp_ && !is_input_paused()) {
      next_repeat_tp_ = now + repeat_interval_;
      emit_os_keyboard_key(repeat_modcode_, false, repeat_flags_);
    }
  }

  void HostOsBridge::inject_unicode_utf8(std::string_view utf8_text) noexcept {
    if (is_input_paused() || utf8_text.empty()) return;
    clear_held_inputs();
#if defined(_WIN32)
    (void) platf::win32_input::emit_utf8_unicode_batches(
      utf8_text.data(),
      static_cast<int>(utf8_text.size()),
      [](INPUT *records, uint32_t count) {
        return platf::winlogon_broker::dispatch_inputs_uipi_safe(records, count);
      }
    );
#elif defined(__APPLE__)
    mac_input_.text(utf8_text);
#elif defined(VIBE_HAS_X11)
    std::lock_guard<std::mutex> x_lock(x_mutex_);
    x11_input::inject_unicode_utf8_x11(static_cast<Display *>(x_display_), utf8_text, held_x11_keys_);
#else
    (void) write_clipboard_utf8(std::string(utf8_text));
#endif
  }

  std::string HostOsBridge::read_clipboard_utf8() {
    return clipboard::read_text(false).value_or(std::string {});
  }

  bool HostOsBridge::write_clipboard_utf8(const std::string &utf8_text) {
    return clipboard::write_text(utf8_text, false);
  }

  bool HostOsBridge::ingest_file_chunk(
    uint64_t transfer_id,
    uint32_t action,
    const std::string &raw_file_name,
    uint64_t total_bytes,
    uint64_t chunk_offset,
    const uint8_t *data,
    std::size_t len
  ) {
    std::lock_guard<std::mutex> lock(mtx_);
    if (action == 2U) {  // Cancel
      active_transfers_.erase(transfer_id);
      return false;
    }
    const auto as_u8_path = [](std::string_view s) {
      return std::filesystem::path(
        std::u8string_view(reinterpret_cast<const char8_t *>(s.data()), s.size())
      );
    };
    const auto u8_name = as_u8_path(raw_file_name).filename().u8string();
    std::string safe_name(reinterpret_cast<const char *>(u8_name.data()), u8_name.size());
    if (safe_name.empty() || safe_name == "." || safe_name == "..") {
      safe_name = "transfer_" + std::to_string(transfer_id) + ".bin";
    }
    std::error_code ec;
    std::filesystem::create_directories(download_dir_, ec);
    const std::filesystem::path target_path = download_dir_ / as_u8_path(safe_name);

    auto &rec = active_transfers_[transfer_id];
    if (rec.transfer_id == 0U) {
      rec.transfer_id = transfer_id;
      rec.file_name = safe_name;
      const auto u8_target = target_path.u8string();
      rec.saved_path.assign(reinterpret_cast<const char *>(u8_target.data()), u8_target.size());
      rec.total_bytes = total_bytes;
    }

    const std::ios::openmode mode = (chunk_offset == 0U)
      ? (std::ios::binary | std::ios::out | std::ios::trunc)
      : (std::ios::binary | std::ios::in | std::ios::out);
    std::fstream fs(target_path, mode);
    if (!fs.is_open()) {
      fs.open(target_path, std::ios::binary | std::ios::out | std::ios::app);
    }
    if (!fs.is_open()) {
      return false;
    }
    fs.seekp(static_cast<std::streamoff>(chunk_offset));
    if (len > 0U && data != nullptr) {
      fs.write(reinterpret_cast<const char *>(data), static_cast<std::streamsize>(len));
    }
    fs.flush();

    rec.received_bytes = std::max<uint64_t>(rec.received_bytes, chunk_offset + len);
    if (total_bytes == 0U || rec.received_bytes >= total_bytes) {
      rec.completed = true;
      completed_transfers_.push_back(rec);
      if (completed_transfers_.size() > 32U) {
        completed_transfers_.erase(completed_transfers_.begin());
      }
      active_transfers_.erase(transfer_id);
    }
    return true;
  }

  std::vector<ReceivedFileRecord> HostOsBridge::recent_received_files() const {
    std::lock_guard<std::mutex> lock(mtx_);
    return completed_transfers_;
  }

  bool HostOsBridge::launch_app_command(const std::string &cmd, const std::string &working_dir) {
    if (cmd.empty()) {
      return true;
    }
#if defined(_WIN32)
    const int wcmd_len = MultiByteToWideChar(CP_UTF8, 0, cmd.c_str(), -1, nullptr, 0);
    if (wcmd_len <= 0) return false;
    std::wstring wcmd(static_cast<std::size_t>(wcmd_len), L'\0');
    MultiByteToWideChar(CP_UTF8, 0, cmd.c_str(), -1, wcmd.data(), wcmd_len);

    std::wstring wdir;
    if (!working_dir.empty()) {
      const int wd_len = MultiByteToWideChar(CP_UTF8, 0, working_dir.c_str(), -1, nullptr, 0);
      if (wd_len > 0) {
        wdir.resize(static_cast<std::size_t>(wd_len));
        MultiByteToWideChar(CP_UTF8, 0, working_dir.c_str(), -1, wdir.data(), wd_len);
      }
    }
    HINSTANCE res = ShellExecuteW(
      nullptr,
      L"open",
      wcmd.c_str(),
      nullptr,
      wdir.empty() ? nullptr : wdir.c_str(),
      SW_SHOWNORMAL
    );
    return reinterpret_cast<intptr_t>(res) > 32;
#else
    (void) working_dir;
    const std::string bg = cmd + " >/dev/null 2>&1 &";
    return std::system(bg.c_str()) == 0;
#endif
  }

}  // namespace vibe::host_daemon
