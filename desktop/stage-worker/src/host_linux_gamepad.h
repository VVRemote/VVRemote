#pragma once
#if defined(__linux__)
  #include <linux/uinput.h>
  #include <fcntl.h>
  #include <unistd.h>
  #include <array>
  #include <cstdio>
  #include <mutex>
  #include <algorithm>

namespace vibe::host_daemon {
  // Use only a device the local user already has access to. No driver or
  // permission changes are made as a side effect of a stream.
  class LinuxGamepad {
    int fd_ = -1;
    bool tried_ = false;
    static constexpr std::array<unsigned short, 11> buttons {
      BTN_START,
      BTN_SELECT,
      BTN_THUMBL,
      BTN_THUMBR,
      BTN_TL,
      BTN_TR,
      BTN_MODE,
      BTN_SOUTH,
      BTN_EAST,
      BTN_WEST,
      BTN_NORTH
    };
    static constexpr std::array<unsigned short, 8> axes {
      ABS_X,
      ABS_Y,
      ABS_RX,
      ABS_RY,
      ABS_Z,
      ABS_RZ,
      ABS_HAT0X,
      ABS_HAT0Y
    };

    bool start() {
      if (tried_) {
        return false;
      }
      tried_ = true;
      int fd = ::open("/dev/uinput", O_WRONLY | O_NONBLOCK | O_CLOEXEC);
      if (fd < 0) {
        return false;
      }
      auto fail = [&] {
        ::close(fd);
        return false;
      };
      if (ioctl(fd, UI_SET_EVBIT, EV_KEY) || ioctl(fd, UI_SET_EVBIT, EV_ABS)) {
        return fail();
      }
      for (auto b : buttons) {
        if (ioctl(fd, UI_SET_KEYBIT, b)) {
          return fail();
        }
      }
      for (auto a : axes) {
        if (ioctl(fd, UI_SET_ABSBIT, a)) {
          return fail();
        }
        uinput_abs_setup abs {};
        abs.code = a;
        const bool hat = a == ABS_HAT0X || a == ABS_HAT0Y;
        const bool trigger = a == ABS_Z || a == ABS_RZ;
        abs.absinfo.minimum = hat ? -1 : trigger ? 0 :
                                                   -32768;
        abs.absinfo.maximum = hat ? 1 : trigger ? 255 :
                                                  32767;
        if (ioctl(fd, UI_ABS_SETUP, &abs)) {
          return fail();
        }
      }
      uinput_setup setup {};
      setup.id = {BUS_VIRTUAL, 0x1209, 0x5664, 1};
      std::snprintf(setup.name, sizeof(setup.name), "VV Remote Gamepad");
      if (ioctl(fd, UI_DEV_SETUP, &setup) || ioctl(fd, UI_DEV_CREATE)) {
        return fail();
      }
      fd_ = fd;
      return true;
    }

  public:
    ~LinuxGamepad() {
      close();
    }

    void close() {
      if (fd_ >= 0) {
        ioctl(fd_, UI_DEV_DESTROY);
        ::close(fd_);
        fd_ = -1;
      }
      tried_ = false;
    }

    void update(const VibeCServerGamepadEvent &e) {
      const auto b = e.button_flags;
      if (fd_ < 0 && (!(b || e.lx || e.ly || e.rx || e.ry || e.lt || e.rt) || !start())) {
        return;
      }
      const int values[] {e.lx, std::min(32767, -int(e.ly)), e.rx, std::min(32767, -int(e.ry)), e.lt, e.rt, int((b >> 3) & 1) - int((b >> 2) & 1), int((b >> 1) & 1) - int(b & 1)};
      std::array<input_event, 20> batch {};
      size_t n = 0;
      auto add = [&](unsigned short type, unsigned short code, int value) {
        auto &item = batch[n++];
        item.type = type;
        item.code = code;
        item.value = value;
      };
      for (unsigned i = 0; i < buttons.size(); ++i) {
        add(EV_KEY, buttons[i], int((b >> (i < 7 ? i + 4 : i + 5)) & 1));
      }
      for (unsigned i = 0; i < axes.size(); ++i) {
        add(EV_ABS, axes[i], values[i]);
      }
      add(EV_SYN, SYN_REPORT, 0);
      auto bytes = n * sizeof(input_event);
      if (::write(fd_, batch.data(), bytes) != static_cast<ssize_t>(bytes)) {
        close();
      }
    }
  };
}  // namespace vibe::host_daemon
#endif
