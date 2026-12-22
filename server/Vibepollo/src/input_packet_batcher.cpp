/**
 * @file src/input_packet_batcher.cpp
 * @brief Standalone compilation unit for input queue packet coalescing (`batch(...)`) (< 160 lines).
 */
#include "input_internal.h"

#include "utility.h"

namespace input {

  namespace {

    batch_result_e batch_pkt(PNV_REL_MOUSE_MOVE_PACKET dest, PNV_REL_MOUSE_MOVE_PACKET src) {
      short deltaX;
      short deltaY;
      if (!__builtin_add_overflow(util::endian::big(dest->deltaX), util::endian::big(src->deltaX), &deltaX)) {
        return batch_result_e::terminate_batch;
      }
      if (!__builtin_add_overflow(util::endian::big(dest->deltaY), util::endian::big(src->deltaY), &deltaY)) {
        return batch_result_e::terminate_batch;
      }
      dest->deltaX = util::endian::big(deltaX);
      dest->deltaY = util::endian::big(deltaY);
      return batch_result_e::batched;
    }

    batch_result_e batch_pkt(PNV_ABS_MOUSE_MOVE_PACKET dest, PNV_ABS_MOUSE_MOVE_PACKET src) {
      if (dest->width != src->width || dest->height != src->height) {
        return batch_result_e::terminate_batch;
      }
      *dest = *src;
      return batch_result_e::batched;
    }

    batch_result_e batch_pkt(PNV_SCROLL_PACKET dest, PNV_SCROLL_PACKET src) {
      short scrollAmt;
      if (!__builtin_add_overflow(util::endian::big(dest->scrollAmt1), util::endian::big(src->scrollAmt1), &scrollAmt)) {
        return batch_result_e::terminate_batch;
      }
      dest->scrollAmt1 = util::endian::big(scrollAmt);
      dest->scrollAmt2 = util::endian::big(scrollAmt);
      return batch_result_e::batched;
    }

    batch_result_e batch_pkt(PSS_HSCROLL_PACKET dest, PSS_HSCROLL_PACKET src) {
      short scrollAmt;
      if (!__builtin_add_overflow(util::endian::big(dest->scrollAmount), util::endian::big(src->scrollAmount), &scrollAmt)) {
        return batch_result_e::terminate_batch;
      }
      dest->scrollAmount = util::endian::big(scrollAmt);
      return batch_result_e::batched;
    }

    batch_result_e batch_pkt(PNV_MULTI_CONTROLLER_PACKET dest, PNV_MULTI_CONTROLLER_PACKET src) {
      if (dest->activeGamepadMask != src->activeGamepadMask) {
        return batch_result_e::terminate_batch;
      }
      if (dest->controllerNumber != src->controllerNumber) {
        return batch_result_e::not_batchable;
      }
      if (dest->buttonFlags != src->buttonFlags || dest->buttonFlags2 != src->buttonFlags2 ||
          (dest->leftTrigger == 0) != (src->leftTrigger == 0) ||
          (dest->rightTrigger == 0) != (src->rightTrigger == 0) ||
          (dest->leftTrigger >= 0xF0) != (src->leftTrigger >= 0xF0) ||
          (dest->rightTrigger >= 0xF0) != (src->rightTrigger >= 0xF0)) {
        return batch_result_e::terminate_batch;
      }
      *dest = *src;
      return batch_result_e::batched;
    }

    batch_result_e batch_pkt(PSS_TOUCH_PACKET dest, PSS_TOUCH_PACKET src) {
      if (dest->eventType != LI_TOUCH_EVENT_MOVE && dest->eventType != LI_TOUCH_EVENT_HOVER) {
        return batch_result_e::terminate_batch;
      }
      if (src->eventType != LI_TOUCH_EVENT_MOVE && src->eventType != LI_TOUCH_EVENT_HOVER) {
        return batch_result_e::terminate_batch;
      }
      if (dest->pointerId != src->pointerId) {
        return batch_result_e::not_batchable;
      }
      if (dest->eventType != src->eventType) {
        return batch_result_e::terminate_batch;
      }
      *dest = *src;
      return batch_result_e::batched;
    }

    batch_result_e batch_pkt(PSS_PEN_PACKET dest, PSS_PEN_PACKET src) {
      if (dest->eventType != LI_TOUCH_EVENT_MOVE && dest->eventType != LI_TOUCH_EVENT_HOVER) {
        return batch_result_e::terminate_batch;
      }
      if (dest->eventType != src->eventType || dest->penButtons != src->penButtons || dest->toolType != src->toolType) {
        return batch_result_e::terminate_batch;
      }
      *dest = *src;
      return batch_result_e::batched;
    }

    batch_result_e batch_pkt(PSS_CONTROLLER_TOUCH_PACKET dest, PSS_CONTROLLER_TOUCH_PACKET src) {
      if (dest->eventType != LI_TOUCH_EVENT_MOVE && dest->eventType != LI_TOUCH_EVENT_HOVER) {
        return batch_result_e::terminate_batch;
      }
      if (dest->controllerNumber != src->controllerNumber) {
        return batch_result_e::not_batchable;
      }
      if (src->eventType != LI_TOUCH_EVENT_MOVE && src->eventType != LI_TOUCH_EVENT_HOVER) {
        return batch_result_e::terminate_batch;
      }
      if (dest->touchpadIndex != src->touchpadIndex || dest->pointerId != src->pointerId) {
        return batch_result_e::not_batchable;
      }
      if (dest->eventType != src->eventType) {
        return batch_result_e::terminate_batch;
      }
      *dest = *src;
      return batch_result_e::batched;
    }

    batch_result_e batch_pkt(PSS_CONTROLLER_MOTION_PACKET dest, PSS_CONTROLLER_MOTION_PACKET src) {
      if (dest->controllerNumber != src->controllerNumber || dest->motionType != src->motionType) {
        return batch_result_e::not_batchable;
      }
      *dest = *src;
      return batch_result_e::batched;
    }

  }  // namespace

  batch_result_e batch(PNV_INPUT_HEADER dest, PNV_INPUT_HEADER src) {
    if (dest->magic != src->magic) {
      return batch_result_e::terminate_batch;
    }
    switch (util::endian::little(dest->magic)) {
      case MOUSE_MOVE_REL_MAGIC_GEN5: return batch_pkt((PNV_REL_MOUSE_MOVE_PACKET) dest, (PNV_REL_MOUSE_MOVE_PACKET) src);
      case MOUSE_MOVE_ABS_MAGIC: return batch_pkt((PNV_ABS_MOUSE_MOVE_PACKET) dest, (PNV_ABS_MOUSE_MOVE_PACKET) src);
      case SCROLL_MAGIC_GEN5: return batch_pkt((PNV_SCROLL_PACKET) dest, (PNV_SCROLL_PACKET) src);
      case SS_HSCROLL_MAGIC: return batch_pkt((PSS_HSCROLL_PACKET) dest, (PSS_HSCROLL_PACKET) src);
      case MULTI_CONTROLLER_MAGIC_GEN5: return batch_pkt((PNV_MULTI_CONTROLLER_PACKET) dest, (PNV_MULTI_CONTROLLER_PACKET) src);
      case SS_TOUCH_MAGIC: return batch_pkt((PSS_TOUCH_PACKET) dest, (PSS_TOUCH_PACKET) src);
      case SS_PEN_MAGIC: return batch_pkt((PSS_PEN_PACKET) dest, (PSS_PEN_PACKET) src);
      case SS_CONTROLLER_TOUCH_MAGIC: return batch_pkt((PSS_CONTROLLER_TOUCH_PACKET) dest, (PSS_CONTROLLER_TOUCH_PACKET) src);
      case SS_CONTROLLER_MOTION_MAGIC: return batch_pkt((PSS_CONTROLLER_MOTION_PACKET) dest, (PSS_CONTROLLER_MOTION_PACKET) src);
      default: return batch_result_e::terminate_batch;
    }
  }

}  // namespace input
