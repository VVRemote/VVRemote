#pragma once
#if defined(_WIN32) && defined(VV_VIGEM_PINNED)
#include "host_vigem_output.h"

namespace vibe::host_daemon::pad {
  // Real manual-reset events and threadpool retirement. No driver is opened.
  struct FakeVigemIo {
    static inline bool fail_start = false, fail_completion = false, late = false;
    static inline unsigned cancelled = 0;
    static bool request(HANDLE, DWORD code, void *p, DWORD size, OVERLAPPED &) {
      if (fail_start) return false;
      if (code == IOCTL_XUSB_REQUEST_NOTIFICATION && size == sizeof(XUSB_REQUEST_NOTIFICATION)) {
        auto &r = *static_cast<XUSB_REQUEST_NOTIFICATION *>(p);
        r.LargeMotor = 1;
        r.SmallMotor = 255;
        return r.SerialNo == 4;
      }
      if (code == IOCTL_DS4_REQUEST_NOTIFICATION && size == sizeof(DS4_REQUEST_NOTIFICATION)) {
        auto &r = *static_cast<DS4_REQUEST_NOTIFICATION *>(p);
        r.Report.LargeMotor = 255;
        r.Report.SmallMotor = 2;
        return r.SerialNo == 4;
      }
      return false;
    }
    static bool completed(HANDLE, OVERLAPPED &) { return !fail_completion; }
    static void cancel(HANDLE, OVERLAPPED &o) {
      ++cancelled;
      if (!late) SetEvent(o.hEvent);
    }
  };

  inline bool test_vigem_output() {
    using Fake = FakeVigemIo;
    auto client = std::make_unique<VIGEM_CLIENT>();
    client->hBusDevice = CreateEventW(nullptr, TRUE, FALSE, nullptr);
    client->hDS4OutputReportPickupThreadAbortEvent = CreateEventW(nullptr, TRUE, FALSE, nullptr);
    if (!client->hBusDevice || !client->hDS4OutputReportPickupThreadAbortEvent) return false;
    VigemOutput<Fake> output;
    Fake::fail_start = true;
    output.start(client.get(), 4, false);
    if (output.event()) return false;
    Fake::fail_start = false;
    output.start(client.get(), 4, false);
    if (!output.event() || !SetEvent(output.event())) return false;
    output.poll();
    if (output.motors() != Motors {uint16_t(257), uint16_t(65535)}) return false;
    Fake::fail_completion = true;
    SetEvent(output.event());
    output.poll();
    if (output.event() || output.motors() != Motors {}) return false;
    Fake::fail_completion = false;
    output.start(client.get(), 4, true);
    if (!output.event() || !SetEvent(output.event())) return false;
    output.poll();
    if (output.motors() != Motors {uint16_t(65535), uint16_t(514)}) return false;
    output.stop();
    output.stop();
    if (Fake::cancelled != 1 || output.event() || output.motors() != Motors {}) return false;

    // Repeated failed reads and reconnects cannot leak a per-request event.
    DWORD before = 0, after = 0;
    if (!GetProcessHandleCount(GetCurrentProcess(), &before)) return false;
    for (unsigned i = 0; i < 96; ++i) {
      output.start(client.get(), 4, (i & 1) != 0);
      if (!output.event()) return false;
      if (i % 3) output.stop();
      else {
        Fake::fail_completion = true;
        SetEvent(output.event());
        output.poll();
        Fake::fail_completion = false;
      }
    }
    if (!GetProcessHandleCount(GetCurrentProcess(), &after) || after > before + 2) return false;

    Fake::late = true;
    output.start(client.get(), 4, false);
    const HANDLE old = output.event();
    const auto start = Clock::now();
    output.stop();
    if (output.event() || Clock::now() - start > std::chrono::seconds(2)) return false;
    const HANDLE abort = client->hDS4OutputReportPickupThreadAbortEvent;
    bool released = false;
    release_client(client.get(), [](PVIGEM_CLIENT c) {
      CloseHandle(c->hBusDevice);
      ZeroMemory(c, sizeof(*c));
    }, [&](PVIGEM_CLIENT c) {
      released = c->hDS4OutputReportPickupThreadAbortEvent == abort && CloseHandle(abort);
    });
    client.reset();
    if (!released || !SetEvent(old)) return false;
    for (unsigned i = 0; i < 1000; ++i) {
      DWORD flags = 0;
      if (!GetHandleInformation(old, &flags) && GetLastError() == ERROR_INVALID_HANDLE) return true;
      Sleep(1);
    }
    return false;
  }
}
#endif
