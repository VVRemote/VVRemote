#pragma once
#if defined(_WIN32)
#include "host_gamepad_feedback.h"
#include <windows.h>
#include <ViGEm/Client.h>
#if defined(VV_VIGEM_PINNED)
#include <winioctl.h>
#include <ViGEm/km/BusShared.h>
#include <src/Internal.h>
#endif

namespace vibe::host_daemon::pad {
#if defined(VV_VIGEM_PINNED)
  // ViGEmClient 8d71f67 creates this event in alloc, zeroes the entire
  // struct in disconnect and closes the event in free. Restore ownership
  // after the client's own DS4 pump has exited, without closing it twice.
  template<class Disconnect, class Free>
  void release_client(PVIGEM_CLIENT client, Disconnect disconnect, Free free_client) {
    const HANDLE abort = client->hDS4OutputReportPickupThreadAbortEvent;
    disconnect(client);
    client->hDS4OutputReportPickupThreadAbortEvent = abort;
    free_client(client);
  }

  struct VigemIo {
    static bool request(HANDLE bus, DWORD code, void *data, DWORD size, OVERLAPPED &overlap) {
      DWORD bytes = 0;
      if (DeviceIoControl(bus, code, data, size, data, size, &bytes, &overlap)) {
        SetEvent(overlap.hEvent);
        return true;
      }
      return GetLastError() == ERROR_IO_PENDING;
    }
    static bool completed(HANDLE bus, OVERLAPPED &overlap) {
      DWORD bytes = 0;
      return GetOverlappedResult(bus, &overlap, &bytes, FALSE) != FALSE;
    }
    static void cancel(HANDLE bus, OVERLAPPED &overlap) {
      (void)CancelIoEx(bus, &overlap);
    }
  };

  // Each outstanding notification owns all memory the driver can touch.
  // No wait callback refers to a client, controller or streaming session.
  template<class Io = VigemIo>
  class VigemOutput {
    struct Request {
      OVERLAPPED overlap {};
      XUSB_REQUEST_NOTIFICATION xbox {};
      DS4_REQUEST_NOTIFICATION ds4 {};
      PTP_WAIT retire = nullptr;

      Request() {
        overlap.hEvent = CreateEventW(nullptr, TRUE, FALSE, nullptr);
        retire = CreateThreadpoolWait(reap, this, nullptr);
      }
      ~Request() {
        if (retire) CloseThreadpoolWait(retire);
        if (overlap.hEvent) CloseHandle(overlap.hEvent);
      }
      static void CALLBACK reap(PTP_CALLBACK_INSTANCE, void *context, PTP_WAIT, TP_WAIT_RESULT) {
        delete static_cast<Request *>(context);
      }
    };
    std::unique_ptr<Request> request_;
    HANDLE bus_ = INVALID_HANDLE_VALUE;
    ULONG slot_ = 0;
    bool ds4_ = false;
    Motors motors_ {};

    bool issue() {
      auto &r = *request_;
      const HANDLE event = r.overlap.hEvent;
      r.overlap = {};
      r.overlap.hEvent = event;
      ResetEvent(event);
      if (ds4_) {
        DS4_REQUEST_NOTIFICATION_INIT(&r.ds4, slot_);
        return Io::request(bus_, IOCTL_DS4_REQUEST_NOTIFICATION, &r.ds4, r.ds4.Size, r.overlap);
      }
      XUSB_REQUEST_NOTIFICATION_INIT(&r.xbox, slot_);
      return Io::request(bus_, IOCTL_XUSB_REQUEST_NOTIFICATION, &r.xbox, r.xbox.Size, r.overlap);
    }

  public:
    ~VigemOutput() { stop(); }
    HANDLE event() const { return request_ ? request_->overlap.hEvent : nullptr; }
    Motors motors() const { return motors_; }
    void start(PVIGEM_CLIENT client, ULONG slot, bool ds4) {
      if (request_ || !slot || !client || client->hBusDevice == INVALID_HANDLE_VALUE) return;
      bus_ = client->hBusDevice;
      slot_ = slot;
      ds4_ = ds4;
      request_.reset(new (std::nothrow) Request);
      if (!request_ || !event() || !request_->retire || !issue()) request_.reset();
    }
    void poll() {
      // Drain in order, with a bound for a game continuously changing output.
      for (unsigned i = 0; i < 16 && request_; ++i) {
        if (WaitForSingleObject(event(), 0) != WAIT_OBJECT_0) break;
        auto &r = *request_;
        if (!Io::completed(bus_, r.overlap)) {
          motors_ = {};
          request_.reset();
          break;
        }
        motors_ = ds4_ ? Motors {motor(r.ds4.Report.LargeMotor), motor(r.ds4.Report.SmallMotor)}
                       : Motors {motor(r.xbox.LargeMotor), motor(r.xbox.SmallMotor)};
        if (!issue()) {
          motors_ = {};
          request_.reset();
          break;
        }
      }
    }
    void stop() {
      motors_ = {};
      if (!request_) return;
      Io::cancel(bus_, request_->overlap);
      if (WaitForSingleObject(event(), 50) == WAIT_OBJECT_0) {
        request_.reset();
      } else {
        // Cancellation is asynchronous. A late completion must not hold up
        // device removal or access a freed OVERLAPPED. The one-shot wait
        // disposes only the detached request once the kernel signals it.
        auto *pending = request_.release();
        SetThreadpoolWait(pending->retire, pending->overlap.hEvent, nullptr);
      }
    }
  };
#else
  // External client versions keep the public input API only. Their private
  // bus handle layout and event ownership are unknown.
  template<class Io = void>
  struct VigemOutput {
    HANDLE event() const { return nullptr; }
    Motors motors() const { return {}; }
    void start(PVIGEM_CLIENT, ULONG, bool) {}
    void poll() {}
    void stop() {}
  };
#endif
}
#endif
