#include "host_linux_encoder.h"

#if defined(__linux__) && defined(VIBE_HAS_FFMPEG)
  #include "desktop_sdr.h"

  #include <algorithm>
  #include <filesystem>
  #include <string_view>

extern "C" {
  #include <libavutil/hwcontext.h>
  #include <libavutil/opt.h>
  #if defined(VV_HAVE_VA_DRM)
    #include <libavutil/hwcontext_vaapi.h>
    #include <va/va_drm.h>
  #endif
}
  #if defined(VV_HAVE_VA_DRM)
    #include <fcntl.h>
    #include <unistd.h>
  #endif

namespace vibe::host_daemon {
  namespace {
    // The static SDK includes VAAPI encoding and uploads, but does not
    // create a DRM display. Supply a real libva display without involving
    // X11 or opening a primary DRM node.
    AVBufferRef *va_device(const char *node) {
      AVBufferRef *ref = nullptr;
  #if defined(VV_HAVE_VA_DRM)
      const int fd = open(node, O_RDWR | O_CLOEXEC | O_NOFOLLOW);
      if (fd < 0) {
        return nullptr;
      }
      VADisplay display = vaGetDisplayDRM(fd);
      int major = 0, minor = 0;
      if (!display || vaInitialize(display, &major, &minor) != VA_STATUS_SUCCESS) {
        if (display) {
          vaTerminate(display);
        }
        close(fd);
        return nullptr;
      }
      ref = av_hwdevice_ctx_alloc(AV_HWDEVICE_TYPE_VAAPI);
      if (!ref) {
        vaTerminate(display);
        close(fd);
        return nullptr;
      }
      auto *device = reinterpret_cast<AVHWDeviceContext *>(ref->data);
      static_cast<AVVAAPIDeviceContext *>(device->hwctx)->display = display;
      device->user_opaque = reinterpret_cast<void *>(static_cast<intptr_t>(fd));
      // The context outlives all outstanding frame references, including
      // those still retained inside the codec at teardown.
      device->free = [](AVHWDeviceContext *ctx) {
        vaTerminate(static_cast<AVVAAPIDeviceContext *>(ctx->hwctx)->display);
        close(static_cast<int>(reinterpret_cast<intptr_t>(ctx->user_opaque)));
      };
      if (av_hwdevice_ctx_init(ref) < 0) {
        av_buffer_unref(&ref);
      }
  #else
      // Distro builds of libavutil can include their own DRM backend.
      if (av_hwdevice_ctx_create(&ref, AV_HWDEVICE_TYPE_VAAPI, node, nullptr, 0) < 0) {
        return nullptr;
      }
  #endif
      return ref;
    }
  }  // namespace

  std::vector<LinuxEncoderDevice> linux_encoder_devices(const char *name) {
    const std::string_view codec(name);
    if (!codec.ends_with("_vaapi") && !codec.ends_with("_qsv")) {
      return {{name, {}}};
    }
    std::vector<LinuxEncoderDevice> devices;
    std::error_code ec;
    namespace fs = std::filesystem;
    for (fs::directory_iterator it("/dev/dri", ec), end; !ec && it != end; it.increment(ec)) {
      const auto file = it->path().filename().string();
      if (file.starts_with("renderD") && file.size() > 7 &&
          file.find_first_not_of("0123456789", 7) == std::string::npos && it->is_character_file(ec)) {
        devices.push_back({name, it->path().string()});
      }
    }
    std::sort(devices.begin(), devices.end(), [](const auto &a, const auto &b) {
      return a.node < b.node;
    });
    return devices;
  }

  bool linux_encoder_open_input(AVCodecContext &codec, std::string_view name, const std::string &node) {
    if (!name.ends_with("_vaapi") && !name.ends_with("_qsv")) {
      return true;  // System-memory input.
    }
    if (node.empty()) {
      return false;
    }
    AVBufferRef *va = va_device(node.c_str());
    if (!va) {
      return false;
    }
    if (name.ends_with("_qsv")) {
      // Deriving from an actual VA display binds QSV to this adapter and
      // excludes the software Media SDK implementation. QSV accepts NV12.
      const int rc = av_hwdevice_ctx_create_derived(&codec.hw_device_ctx, AV_HWDEVICE_TYPE_QSV, va, 0);
      av_buffer_unref(&va);
      codec.pix_fmt = AV_PIX_FMT_NV12;
      return rc >= 0;
    }
    codec.hw_frames_ctx = av_hwframe_ctx_alloc(va);
    av_buffer_unref(&va);
    if (!codec.hw_frames_ctx) {
      return false;
    }
    auto *pool = reinterpret_cast<AVHWFramesContext *>(codec.hw_frames_ctx->data);
    pool->format = codec.pix_fmt = AV_PIX_FMT_VAAPI;
    pool->sw_format = AV_PIX_FMT_NV12;
    pool->width = codec.width;
    pool->height = codec.height;
    pool->initial_pool_size = 4;
    if (av_hwframe_ctx_init(codec.hw_frames_ctx) < 0) {
      return false;
    }
    if (codec.priv_data) {
      (void) av_opt_set(codec.priv_data, "async_depth", "1", 0);
    }
    return true;
  }

  bool linux_encoder_upload(const AVCodecContext &codec, AVFrame *&surface, const AVFrame *nv12) {
    if (!codec.hw_frames_ctx || !nv12 || nv12->format != AV_PIX_FMT_NV12) {
      return false;
    }
    if (surface) {
      av_frame_unref(surface);
    } else if (!(surface = av_frame_alloc())) {
      return false;
    }
    if (av_hwframe_get_buffer(codec.hw_frames_ctx, surface, 0) < 0 ||
        av_hwframe_transfer_data(surface, nv12, 0) < 0) {
      return false;
    }
    set_desktop_sdr(*surface);
    return true;
  }
}  // namespace vibe::host_daemon
#endif
