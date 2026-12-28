#pragma once
#if defined(__linux__)
#include "host_linux_rumble.h"
#include <linux/uinput.h>
#include <fcntl.h>
#include <sys/ioctl.h>
#include <unistd.h>
#include <array>
#include <cerrno>
#include <cstdio>
#include <algorithm>

namespace vibe::host_daemon {
  // Use only a device the local user already has access to. No driver or
  // permission changes are made as a side effect of a stream.
  class LinuxGamepad {
    int fd_ = -1;
    bool tried_input_ = false;
    bool tried_feedback_ = false;
    bool feedback_ = false;
    bool stop_pending_ = false;
    LinuxRumble rumble_;
    static constexpr std::array<unsigned short, 11> buttons {
      BTN_START, BTN_SELECT, BTN_THUMBL, BTN_THUMBR, BTN_TL, BTN_TR, BTN_MODE,
      BTN_SOUTH, BTN_EAST, BTN_WEST, BTN_NORTH
    };
    static constexpr std::array<unsigned short, 8> axes {
      ABS_X,ABS_Y,ABS_RX,ABS_RY,ABS_Z,ABS_RZ,ABS_HAT0X,ABS_HAT0Y
    };
    static void destroy(int fd) {
      ioctl(fd, UI_DEV_DESTROY);
      ::close(fd);
    }
    bool start(bool wants_feedback) {
      // uinput capabilities are immutable after creation. For a late opt-in
      // attempt one upgrade, retaining the input device if setup fails.
      if (wants_feedback && !tried_feedback_) {
        tried_feedback_ = true;
        const int old = fd_;
        if (create(true) && old >= 0) destroy(old);
      }
      if (fd_ >= 0) return true;
      if (tried_input_) return false;
      tried_input_ = true;
      // A write-only device or a kernel without FF must still allow input.
      // Use a fresh descriptor to discard partially configured capabilities.
      return create(false);
    }
    bool create(bool feedback) {
      int fd = ::open("/dev/uinput", (feedback ? O_RDWR : O_WRONLY) | O_NONBLOCK | O_CLOEXEC);
      if (fd < 0) return false;
      auto fail = [&] { ::close(fd); return false; };
      if (ioctl(fd,UI_SET_EVBIT,EV_KEY) || ioctl(fd,UI_SET_EVBIT,EV_ABS)) return fail();
      for (auto b:buttons) if (ioctl(fd,UI_SET_KEYBIT,b)) return fail();
      for (auto a:axes) {
        if (ioctl(fd,UI_SET_ABSBIT,a)) return fail();
        uinput_abs_setup abs {};
        abs.code = a;
        const bool hat = a == ABS_HAT0X || a == ABS_HAT0Y;
        const bool trigger = a == ABS_Z || a == ABS_RZ;
        abs.absinfo.minimum = hat ? -1 : trigger ? 0 : -32768;
        abs.absinfo.maximum = hat ? 1 : trigger ? 255 : 32767;
        if (ioctl(fd, UI_ABS_SETUP, &abs)) return fail();
      }
      uinput_setup setup {};
      setup.id = {BUS_VIRTUAL,0x1209,0x5664,1};
      if (feedback) {
        if (ioctl(fd, UI_SET_EVBIT, EV_FF) || ioctl(fd, UI_SET_FFBIT, FF_RUMBLE) ||
            ioctl(fd, UI_SET_FFBIT, FF_GAIN)) return fail();
        setup.ff_effects_max = LinuxRumble::capacity;
      }
      std::snprintf(setup.name,sizeof(setup.name),"VV Remote Gamepad");
      if (ioctl(fd,UI_DEV_SETUP,&setup) || ioctl(fd,UI_DEV_CREATE)) return fail();
      fd_ = fd;
      feedback_ = feedback;
      return true;
    }

    bool request(unsigned long op, void *data) const {
      int result;
      do { result = ioctl(fd_, op, data); } while (result < 0 && errno == EINTR);
      return result == 0;
    }

    void process(const input_event &event, LinuxRumble::Clock::time_point now) {
      if (event.type == EV_FF) {
        if (event.code == FF_GAIN) rumble_.gain(event.value);
        else rumble_.play(event.code, event.value, now);
      } else if (event.type == EV_UINPUT && event.code == UI_FF_UPLOAD) {
        uinput_ff_upload upload {};
        upload.request_id = event.value;
        if (!request(UI_BEGIN_FF_UPLOAD, &upload)) return;
        const auto &e = upload.effect;
        const auto id = static_cast<unsigned>(e.id);
        upload.retval = e.type == FF_RUMBLE && id < LinuxRumble::capacity ? 0 : -EINVAL;
        // Always finish a begun request, even when rejecting an effect. The
        // game is waiting for this acknowledgement in EVIOCSFF.
        if (request(UI_END_FF_UPLOAD, &upload) && !upload.retval) {
          rumble_.upload(id, {e.u.rumble.strong_magnitude, e.u.rumble.weak_magnitude},
                         e.replay.delay, e.replay.length, now);
        }
      } else if (event.type == EV_UINPUT && event.code == UI_FF_ERASE) {
        uinput_ff_erase erase {};
        erase.request_id = event.value;
        if (!request(UI_BEGIN_FF_ERASE, &erase)) return;
        erase.retval = erase.effect_id < LinuxRumble::capacity ? 0 : -EINVAL;
        if (request(UI_END_FF_ERASE, &erase) && !erase.retval) rumble_.erase(erase.effect_id);
      }
    }

  public:
    ~LinuxGamepad() { close(); }
    void close() {
      if (fd_ >= 0) { destroy(fd_); fd_ = -1; }
      tried_input_ = tried_feedback_ = feedback_ = stop_pending_ = false;
      rumble_ = {};
    }
    bool feedback_enabled() const noexcept { return feedback_ || stop_pending_; }
    int feedback_fd() const noexcept { return feedback_ ? fd_ : -1; }
    int feedback_timeout_ms(LinuxRumble::Clock::time_point now) const noexcept {
      return stop_pending_ ? 0 : rumble_.timeout_ms(now);
    }

    std::optional<LinuxRumble::Motors> poll_feedback() {
      if (std::exchange(stop_pending_, false)) return LinuxRumble::Motors {};
      if (!feedback_) return std::nullopt;
      // One bounded nonblocking read per controller per worker iteration.
      std::array<input_event, 32> events;
      const auto bytes = ::read(fd_, events.data(), sizeof(events));
      if (bytes == 0 || (bytes < 0 && errno != EAGAIN && errno != EINTR)) {
        close();
        return LinuxRumble::Motors {};
      }
      const auto now = LinuxRumble::Clock::now();
      if (bytes > 0) {
        const auto count = static_cast<size_t>(bytes) / sizeof(input_event);
        for (size_t i = 0; i < count; ++i) process(events[i], now);
      }
      return rumble_.sample(now);
    }
    template<class Active>
    void update(const VibeCServerGamepadEvent &e, const Active &authorized) {
      const auto b = e.button_flags;
      const bool wants_feedback = (e.reserved & VSP_GAMEPAD_RUMBLE) != 0;
      if (fd_ < 0 && !(wants_feedback || b || e.lx || e.ly || e.rx || e.ry || e.lt || e.rt)) return;
      if (!start(wants_feedback) || !authorized()) return;
      const int values[] {e.lx,std::min(32767,-int(e.ly)),e.rx,std::min(32767,-int(e.ry)),e.lt,e.rt,
                          int((b >> 3) & 1)-int((b >> 2) & 1),int((b >> 1) & 1)-int(b & 1)};
      std::array<input_event,20> batch {};
      size_t n = 0;
      auto add = [&](unsigned short type,unsigned short code,int value) {
        auto &item = batch[n++];
        item.type = type; item.code = code; item.value = value;
      };
      for (unsigned i=0; i<buttons.size(); ++i)
        add(EV_KEY,buttons[i],int((b >> (i<7 ? i+4 : i+5)) & 1));
      for (unsigned i=0; i<axes.size(); ++i) add(EV_ABS,axes[i],values[i]);
      add(EV_SYN,SYN_REPORT,0);
      auto bytes = n*sizeof(input_event);
      if (::write(fd_,batch.data(),bytes) != static_cast<ssize_t>(bytes)) {
        const bool stop = feedback_ || stop_pending_;
        close();
        stop_pending_ = stop;
      }
    }
  };
}
#endif
