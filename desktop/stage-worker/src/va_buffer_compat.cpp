// Mirrors the existing Linux platform shim for a static FFmpeg linked
// against an older system libva. The legacy map provides read/write access.
#include <cstdint>
#include <va/va.h>

extern "C" VAStatus vaMapBuffer2(VADisplay display, VABufferID buffer, void **address, uint32_t) {
  return vaMapBuffer(display, buffer, address);
}
