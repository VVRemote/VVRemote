/**
 * @file src/input_packet_printer.cpp
 * @brief Standalone compilation unit for verbose input packet diagnostic logging (< 235 lines).
 */
#include "input_internal.h"

#include <algorithm>
#include <cstdint>
#include <string>

#include <boost/endian/buffers.hpp>

#include "logging.h"
#include "utility.h"

namespace input {

  float from_netfloat(netfloat f) {
    return boost::endian::endian_load<float, sizeof(float), boost::endian::order::little>(f);
  }

  float from_clamped_netfloat(netfloat f, float min, float max) {
    return std::clamp(from_netfloat(f), min, max);
  }

  namespace {

    void print_pkt(PNV_REL_MOUSE_MOVE_PACKET packet) {
      using namespace std::literals;
      BOOST_LOG(verbose)
        << "--begin relative mouse move packet--"sv << std::endl
        << "deltaX ["sv << util::endian::big(packet->deltaX) << ']' << std::endl
        << "deltaY ["sv << util::endian::big(packet->deltaY) << ']' << std::endl
        << "--end relative mouse move packet--"sv;
    }

    void print_pkt(PNV_ABS_MOUSE_MOVE_PACKET packet) {
      using namespace std::literals;
      BOOST_LOG(verbose)
        << "--begin absolute mouse move packet--"sv << std::endl
        << "x      ["sv << util::endian::big(packet->x) << ']' << std::endl
        << "y      ["sv << util::endian::big(packet->y) << ']' << std::endl
        << "width  ["sv << util::endian::big(packet->width) << ']' << std::endl
        << "height ["sv << util::endian::big(packet->height) << ']' << std::endl
        << "--end absolute mouse move packet--"sv;
    }

    void print_pkt(PNV_MOUSE_BUTTON_PACKET packet) {
      using namespace std::literals;
      BOOST_LOG(verbose)
        << "--begin mouse button packet--"sv << std::endl
        << "action ["sv << util::hex(packet->header.magic).to_string_view() << ']' << std::endl
        << "button ["sv << util::hex(packet->button).to_string_view() << ']' << std::endl
        << "--end mouse button packet--"sv;
    }

    void print_pkt(PNV_SCROLL_PACKET packet) {
      using namespace std::literals;
      BOOST_LOG(verbose)
        << "--begin mouse scroll packet--"sv << std::endl
        << "scrollAmt1 ["sv << util::endian::big(packet->scrollAmt1) << ']' << std::endl
        << "--end mouse scroll packet--"sv;
    }

    void print_pkt(PSS_HSCROLL_PACKET packet) {
      using namespace std::literals;
      BOOST_LOG(verbose)
        << "--begin mouse hscroll packet--"sv << std::endl
        << "scrollAmount ["sv << util::endian::big(packet->scrollAmount) << ']' << std::endl
        << "--end mouse hscroll packet--"sv;
    }

    void print_pkt(PNV_KEYBOARD_PACKET packet) {
      using namespace std::literals;
      BOOST_LOG(verbose)
        << "--begin keyboard packet--"sv << std::endl
        << "keyAction ["sv << util::hex(packet->header.magic).to_string_view() << ']' << std::endl
        << "keyCode ["sv << util::hex(packet->keyCode).to_string_view() << ']' << std::endl
        << "modifiers ["sv << util::hex(packet->modifiers).to_string_view() << ']' << std::endl
        << "flags ["sv << util::hex(packet->flags).to_string_view() << ']' << std::endl
        << "--end keyboard packet--"sv;
    }

    void print_pkt(PNV_UNICODE_PACKET packet) {
      using namespace std::literals;
      std::string text(packet->text, util::endian::big(packet->header.size) - sizeof(packet->header.magic));
      BOOST_LOG(verbose)
        << "--begin unicode packet--"sv << std::endl
        << "text ["sv << text << ']' << std::endl
        << "--end unicode packet--"sv;
    }

    void print_pkt(PNV_MULTI_CONTROLLER_PACKET packet) {
      using namespace std::literals;
      BOOST_LOG(verbose)
        << "--begin controller packet--"sv << std::endl
        << "controllerNumber ["sv << packet->controllerNumber << ']' << std::endl
        << "activeGamepadMask ["sv << util::hex(packet->activeGamepadMask).to_string_view() << ']' << std::endl
        << "buttonFlags ["sv << util::hex((uint32_t) packet->buttonFlags | (packet->buttonFlags2 << 16)).to_string_view() << ']' << std::endl
        << "leftTrigger ["sv << util::hex(packet->leftTrigger).to_string_view() << ']' << std::endl
        << "rightTrigger ["sv << util::hex(packet->rightTrigger).to_string_view() << ']' << std::endl
        << "leftStickX ["sv << packet->leftStickX << ']' << std::endl
        << "leftStickY ["sv << packet->leftStickY << ']' << std::endl
        << "rightStickX ["sv << packet->rightStickX << ']' << std::endl
        << "rightStickY ["sv << packet->rightStickY << ']' << std::endl
        << "--end controller packet--"sv;
    }

    void print_pkt(PSS_TOUCH_PACKET packet) {
      using namespace std::literals;
      BOOST_LOG(verbose)
        << "--begin touch packet--"sv << std::endl
        << "eventType ["sv << util::hex(packet->eventType).to_string_view() << ']' << std::endl
        << "pointerId ["sv << util::hex(packet->pointerId).to_string_view() << ']' << std::endl
        << "x ["sv << from_netfloat(packet->x) << ']' << std::endl
        << "y ["sv << from_netfloat(packet->y) << ']' << std::endl
        << "pressureOrDistance ["sv << from_netfloat(packet->pressureOrDistance) << ']' << std::endl
        << "contactAreaMajor ["sv << from_netfloat(packet->contactAreaMajor) << ']' << std::endl
        << "contactAreaMinor ["sv << from_netfloat(packet->contactAreaMinor) << ']' << std::endl
        << "rotation ["sv << (uint32_t) packet->rotation << ']' << std::endl
        << "--end touch packet--"sv;
    }

    void print_pkt(PSS_PEN_PACKET packet) {
      using namespace std::literals;
      BOOST_LOG(verbose)
        << "--begin pen packet--"sv << std::endl
        << "eventType ["sv << util::hex(packet->eventType).to_string_view() << ']' << std::endl
        << "toolType ["sv << util::hex(packet->toolType).to_string_view() << ']' << std::endl
        << "penButtons ["sv << util::hex(packet->penButtons).to_string_view() << ']' << std::endl
        << "x ["sv << from_netfloat(packet->x) << ']' << std::endl
        << "y ["sv << from_netfloat(packet->y) << ']' << std::endl
        << "pressureOrDistance ["sv << from_netfloat(packet->pressureOrDistance) << ']' << std::endl
        << "contactAreaMajor ["sv << from_netfloat(packet->contactAreaMajor) << ']' << std::endl
        << "contactAreaMinor ["sv << from_netfloat(packet->contactAreaMinor) << ']' << std::endl
        << "rotation ["sv << (uint32_t) packet->rotation << ']' << std::endl
        << "tilt ["sv << (uint32_t) packet->tilt << ']' << std::endl
        << "--end pen packet--"sv;
    }

    void print_pkt(PSS_CONTROLLER_ARRIVAL_PACKET packet) {
      using namespace std::literals;
      BOOST_LOG(verbose)
        << "--begin controller arrival packet--"sv << std::endl
        << "controllerNumber ["sv << (uint32_t) packet->controllerNumber << ']' << std::endl
        << "type ["sv << util::hex(packet->type).to_string_view() << ']' << std::endl
        << "capabilities ["sv << util::hex(packet->capabilities).to_string_view() << ']' << std::endl
        << "supportedButtonFlags ["sv << util::hex(packet->supportedButtonFlags).to_string_view() << ']' << std::endl
        << "--end controller arrival packet--"sv;
    }

    void print_pkt(PSS_CONTROLLER_TOUCH_PACKET packet) {
      using namespace std::literals;
      BOOST_LOG(verbose)
        << "--begin controller touch packet--"sv << std::endl
        << "controllerNumber ["sv << (uint32_t) packet->controllerNumber << ']' << std::endl
        << "eventType ["sv << util::hex(packet->eventType).to_string_view() << ']' << std::endl
        << "pointerId ["sv << util::hex(packet->pointerId).to_string_view() << ']' << std::endl
        << "x ["sv << from_netfloat(packet->x) << ']' << std::endl
        << "y ["sv << from_netfloat(packet->y) << ']' << std::endl
        << "pressure ["sv << from_netfloat(packet->pressure) << ']' << std::endl
        << "--end controller touch packet--"sv;
    }

    void print_pkt(PSS_CONTROLLER_MOTION_PACKET packet) {
      using namespace std::literals;
      BOOST_LOG(verbose)
        << "--begin controller motion packet--"sv << std::endl
        << "controllerNumber ["sv << util::hex(packet->controllerNumber).to_string_view() << ']' << std::endl
        << "motionType ["sv << util::hex(packet->motionType).to_string_view() << ']' << std::endl
        << "x ["sv << from_netfloat(packet->x) << ']' << std::endl
        << "y ["sv << from_netfloat(packet->y) << ']' << std::endl
        << "z ["sv << from_netfloat(packet->z) << ']' << std::endl
        << "--end controller motion packet--"sv;
    }

    void print_pkt(PSS_CONTROLLER_BATTERY_PACKET packet) {
      using namespace std::literals;
      BOOST_LOG(verbose)
        << "--begin controller battery packet--"sv << std::endl
        << "controllerNumber ["sv << util::hex(packet->controllerNumber).to_string_view() << ']' << std::endl
        << "batteryState ["sv << util::hex(packet->batteryState).to_string_view() << ']' << std::endl
        << "batteryPercentage ["sv << util::hex(packet->batteryPercentage).to_string_view() << ']' << std::endl
        << "--end controller battery packet--"sv;
    }

    void print_pkt(PSS_STEAM_CONTROLLER_ATTRIBUTES_PACKET packet) {
      using namespace std::literals;
      BOOST_LOG(verbose)
        << "--begin steam controller attributes packet--"sv << std::endl
        << "controllerNumber ["sv << util::hex(packet->controllerNumber).to_string_view() << ']' << std::endl
        << "transport ["sv << util::hex(packet->transport).to_string_view() << ']' << std::endl
        << "validMask ["sv << util::hex(packet->validMask).to_string_view() << ']' << std::endl
        << "firmwareBuildTime ["sv << util::hex(util::endian::little(packet->firmwareBuildTime)).to_string_view() << ']' << std::endl
        << "bootloaderBuildTime ["sv << util::hex(util::endian::little(packet->bootloaderBuildTime)).to_string_view() << ']' << std::endl
        << "boardRevision ["sv << util::hex(util::endian::little(packet->boardRevision)).to_string_view() << ']' << std::endl
        << "capabilities ["sv << util::hex(util::endian::little(packet->capabilities)).to_string_view() << ']' << std::endl
        << "radioFirmwareBuildTime ["sv << util::hex(util::endian::little(packet->radioFirmwareBuildTime)).to_string_view() << ']' << std::endl
        << "dongleFirmwareBuildTime ["sv << util::hex(util::endian::little(packet->dongleFirmwareBuildTime)).to_string_view() << ']' << std::endl
        << "--end steam controller attributes packet--"sv;
    }

  }  // namespace

  void print(void *payload) {
    auto header = static_cast<PNV_INPUT_HEADER>(payload);
    switch (util::endian::little(header->magic)) {
      case MOUSE_MOVE_REL_MAGIC_GEN5:
        print_pkt((PNV_REL_MOUSE_MOVE_PACKET) payload);
        break;
      case MOUSE_MOVE_ABS_MAGIC:
        print_pkt((PNV_ABS_MOUSE_MOVE_PACKET) payload);
        break;
      case MOUSE_BUTTON_DOWN_EVENT_MAGIC_GEN5:
      case MOUSE_BUTTON_UP_EVENT_MAGIC_GEN5:
        print_pkt((PNV_MOUSE_BUTTON_PACKET) payload);
        break;
      case SCROLL_MAGIC_GEN5:
        print_pkt((PNV_SCROLL_PACKET) payload);
        break;
      case SS_HSCROLL_MAGIC:
        print_pkt((PSS_HSCROLL_PACKET) payload);
        break;
      case KEY_DOWN_EVENT_MAGIC:
      case KEY_UP_EVENT_MAGIC:
        print_pkt((PNV_KEYBOARD_PACKET) payload);
        break;
      case UTF8_TEXT_EVENT_MAGIC:
        print_pkt((PNV_UNICODE_PACKET) payload);
        break;
      case MULTI_CONTROLLER_MAGIC_GEN5:
        print_pkt((PNV_MULTI_CONTROLLER_PACKET) payload);
        break;
      case SS_TOUCH_MAGIC:
        print_pkt((PSS_TOUCH_PACKET) payload);
        break;
      case SS_PEN_MAGIC:
        print_pkt((PSS_PEN_PACKET) payload);
        break;
      case SS_CONTROLLER_ARRIVAL_MAGIC:
        print_pkt((PSS_CONTROLLER_ARRIVAL_PACKET) payload);
        break;
      case SS_CONTROLLER_TOUCH_MAGIC:
        print_pkt((PSS_CONTROLLER_TOUCH_PACKET) payload);
        break;
      case SS_CONTROLLER_MOTION_MAGIC:
        print_pkt((PSS_CONTROLLER_MOTION_PACKET) payload);
        break;
      case SS_CONTROLLER_BATTERY_MAGIC:
        print_pkt((PSS_CONTROLLER_BATTERY_PACKET) payload);
        break;
      case SS_STEAM_CONTROLLER_ATTRIBUTES_MAGIC:
        print_pkt((PSS_STEAM_CONTROLLER_ATTRIBUTES_PACKET) payload);
        break;
    }
  }

}  // namespace input
