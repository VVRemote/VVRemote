/**
 * @file src/platform/windows/input_context_types.h
 * @brief Shared internal context definitions between `input.cpp` (mouse/keyboard/unicode),
 *        `input_pointer.cpp` (synthetic multi-touch & pen), and `input_gamepad.cpp`
 *        (ViGEm / VHF / DualSense USB/IP gamepad backends) using RAII `std::unique_ptr`.
 */
#pragma once

#define WINVER 0x0A00

#include <WinSock2.h>
#include <Windows.h>

#include <array>
#include <atomic>
#include <chrono>
#include <cstdint>
#include <map>
#include <memory>
#include <mutex>
#include <vector>

#include <ViGEm/Client.h>

#include "dualsense_usbip_gamepad.h"
#include "dualsense_usbip_gamepad_policy.h"
#include "misc.h"
#include "src/config.h"
#include "src/globals.h"
#include "src/logging.h"
#include "src/platform/common.h"
#include "src/steam_controller_protocol.h"
#include "vhf_gamepad.h"
#include "vhf_gamepad_policy.h"
#include "vhf_keyboard_mouse_policy.h"
#include "winlogon_broker_client.h"

#ifdef __MINGW32__
WINUSERAPI HSYNTHETICPOINTERDEVICE WINAPI CreateSyntheticPointerDevice(POINTER_INPUT_TYPE pointerType, ULONG maxCount, POINTER_FEEDBACK_MODE mode);
WINUSERAPI BOOL WINAPI InjectSyntheticPointerInput(HSYNTHETICPOINTERDEVICE device, CONST POINTER_TYPE_INFO *pointerInfo, UINT32 count);
WINUSERAPI VOID WINAPI DestroySyntheticPointerDevice(HSYNTHETICPOINTERDEVICE device);
#endif

namespace platf {

  using client_t = util::safe_ptr<_VIGEM_CLIENT_T, vigem_free>;
  using target_t = util::safe_ptr<_VIGEM_TARGET_T, vigem_target_free>;

  struct gamepad_context_t {
    target_t gp;
    feedback_queue_t feedback_queue;

    union {
      XUSB_REPORT x360;
      DS4_REPORT_EX ds4;
    } report;

    std::map<uint32_t, uint8_t> pointer_id_map;
    uint8_t available_pointers {};
    uint8_t client_relative_index {};

    thread_pool_util::ThreadPool::task_id_t repeat_task {};
    std::chrono::steady_clock::time_point last_report_ts;
    std::chrono::steady_clock::time_point last_accel_motion_ts;
    std::chrono::steady_clock::time_point last_gyro_motion_ts;
    std::chrono::steady_clock::time_point last_motion_request_ts;

    gamepad_feedback_msg_t last_rumble {};
    gamepad_feedback_msg_t last_rgb_led {};
  };

  class vigem_t {
  private:
    bool driver_available {false};
    std::array<std::atomic_bool, MAX_GAMEPADS> first_rumble_callback_logged {};

  public:
    bool vhf_gamepad_available {false};

    [[nodiscard]] bool available() const noexcept {
      return driver_available;
    }

    int init();
    int alloc_gamepad_internal(const gamepad_id_t &id, feedback_queue_t &feedback_queue, VIGEM_TARGET_TYPE gp_type);
    void free_target(int nr);
    void rumble(target_t::pointer target, std::uint8_t largeMotor, std::uint8_t smallMotor);
    void set_rgb_led(target_t::pointer target, std::uint8_t r, std::uint8_t g, std::uint8_t b);
    ~vigem_t();

    std::vector<gamepad_context_t> gamepads;
    client_t client;
  };

  enum class gamepad_backend_e {
    none,
    vigem,
    vhf,
    usbip
  };

  struct input_raw_t {
    std::unique_ptr<vigem_t> vigem {};
    std::unique_ptr<vhf_gamepad_t> vhf {};
    std::unique_ptr<usbip_gamepad_t> usbip {};
    bool vhf_keyboard_mouse {false};
    std::uint8_t vhf_held_buttons {0};
    vhf_keyboard_mouse::keyboard_routes vhf_key_routes {};
    std::array<gamepad_backend_e, MAX_GAMEPADS> gamepad_backend {};

    decltype(CreateSyntheticPointerDevice) *fnCreateSyntheticPointerDevice {};
    decltype(InjectSyntheticPointerInput) *fnInjectSyntheticPointerInput {};
    decltype(DestroySyntheticPointerDevice) *fnDestroySyntheticPointerDevice {};
  };

  bool inject_synthetic_pointer_input(
    input_raw_t *input,
    HSYNTHETICPOINTERDEVICE device,
    const POINTER_TYPE_INFO *pointerInfo,
    UINT32 count
  );

}  // namespace platf
