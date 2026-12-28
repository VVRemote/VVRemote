#pragma once

#if defined(__linux__) && defined(VIBE_HAS_FFMPEG)
  #include <string>
  #include <string_view>
  #include <vector>

struct AVCodecContext;
struct AVFrame;

namespace vibe::host_daemon {
  // Keep the render node with the codec. A device may support VAAPI for
  // decoding alone, while a second adapter can encode the requested format.
  struct LinuxEncoderDevice {
    std::string name;
    std::string node;
    bool operator==(const LinuxEncoderDevice &) const = default;
  };

  std::vector<LinuxEncoderDevice> linux_encoder_devices(const char *name);
  bool linux_encoder_open_input(AVCodecContext &codec, std::string_view name, const std::string &node);
  bool linux_encoder_upload(const AVCodecContext &codec, AVFrame *&surface, const AVFrame *nv12);
}  // namespace vibe::host_daemon
#endif
