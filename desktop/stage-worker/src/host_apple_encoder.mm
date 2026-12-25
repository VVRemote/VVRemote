#import <Foundation/Foundation.h>
#import <VideoToolbox/VideoToolbox.h>
#include "host_apple_encoder.h"
#include "host_apple_annex.h"

#include <cstring>

namespace vibe::host_daemon {
  namespace {
    // Owned by one compression submission. Late callbacks cannot populate a
    // later frame or access the encoder after the session has been torn down.
    struct CompressionResult {
      dispatch_semaphore_t ready = dispatch_semaphore_create(0);
      CMSampleBufferRef buffer = nullptr;
      ~CompressionResult() { if (buffer) CFRelease(buffer); }
    };

    bool export_sample(CMSampleBufferRef sample, bool hevc, EncodedAccessUnit &output,
                       std::vector<uint8_t> &scratch) {
      auto format = CMSampleBufferGetFormatDescription(sample);
      auto payload = CMSampleBufferGetDataBuffer(sample);
      if (!format || !payload) return false;
      const auto get_parameter = hevc ? CMVideoFormatDescriptionGetHEVCParameterSetAtIndex
                                      : CMVideoFormatDescriptionGetH264ParameterSetAtIndex;
      size_t count = 0;
      int prefix = 0;
      if (get_parameter(format, 0, nullptr, nullptr, &count, &prefix) != noErr) return false;
      size_t first = 0, length = 0;
      char *data = nullptr;
      if (CMBlockBufferGetDataPointer(payload, 0, &first, &length, &data) != noErr || !data || !length) return false;
      std::span<const uint8_t> bytes;
      if (first == length) {
        bytes = {reinterpret_cast<const uint8_t *>(data), length};
      } else {
        scratch.resize(length);
        if (CMBlockBufferCopyDataBytes(payload, 0, length, scratch.data()) != noErr) return false;
        bytes = scratch;
      }
      const auto access = apple::classify(bytes, prefix, hevc);
      if (access == apple::Access::Invalid) return false;
      auto &dst = output.annex_b_bytes;
      if (access == apple::Access::Anchor) {
        bool vps = !hevc, sps = false, pps = false;
        for (size_t i = 0; i < count; ++i) {
          const uint8_t *nal = nullptr;
          size_t size = 0;
          if (get_parameter(format, i, &nal, &size, nullptr, nullptr) != noErr || !nal || !size) return false;
          const auto kind = hevc ? (nal[0] >> 1) & 63 : nal[0] & 31;
          if (hevc && kind == 32) vps = true;
          if (kind == (hevc ? 33 : 7)) sps = true;
          if (kind == (hevc ? 34 : 8)) pps = true;
          apple::append_nal(dst, {nal, size});
        }
        if (!vps || !sps || !pps) return false;
        output.is_keyframe = true;
      }
      apple::append_validated(dst, bytes, prefix);
      return true;
    }
  }

  struct AppleVideoEncoder::Impl {
    VTCompressionSessionRef session = nullptr;
    uint32_t fps = 0, bitrate = 0;
    bool hevc = false;
    std::vector<uint8_t> scratch;

    ~Impl() {
      if (session) {
        VTCompressionSessionInvalidate(session);
        CFRelease(session);
      }
    }
  };

  AppleVideoEncoder::AppleVideoEncoder() : impl_(std::make_unique<Impl>()) {}
  AppleVideoEncoder::~AppleVideoEncoder() = default;

  bool AppleVideoEncoder::open(uint32_t width, uint32_t height, uint32_t fps, uint32_t kbps, bool hevc) {
    @autoreleasepool {
      if (impl_->session || !fps) return false;
      auto specification = @{
        (__bridge NSString *)kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder: @YES,
        (__bridge NSString *)kVTVideoEncoderSpecification_EnableLowLatencyRateControl: @YES,
      };
      auto attributes = @{
        (__bridge NSString *)kCVPixelBufferPixelFormatTypeKey: @(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange),
        (__bridge NSString *)kCVPixelBufferIOSurfacePropertiesKey: @{},
      };
      auto &s = impl_->session;
      if (VTCompressionSessionCreate(nullptr, width, height, hevc ? kCMVideoCodecType_HEVC : kCMVideoCodecType_H264,
                                     (__bridge CFDictionaryRef)specification, (__bridge CFDictionaryRef)attributes,
                                     nullptr, nullptr, nullptr, &s) != noErr || !s) return false;
      if (VTSessionSetProperty(s, kVTCompressionPropertyKey_RealTime, kCFBooleanTrue) != noErr ||
          VTSessionSetProperty(s, kVTCompressionPropertyKey_AllowFrameReordering, kCFBooleanFalse) != noErr ||
          !set_bitrate(kbps)) return false;
      VTSessionSetProperty(s, kVTCompressionPropertyKey_AllowOpenGOP, kCFBooleanFalse);
      VTSessionSetProperty(s, kVTCompressionPropertyKey_ExpectedFrameRate, (__bridge CFNumberRef)@(fps));
      VTSessionSetProperty(s, kVTCompressionPropertyKey_ColorPrimaries, kCVImageBufferColorPrimaries_ITU_R_709_2);
      VTSessionSetProperty(s, kVTCompressionPropertyKey_TransferFunction, kCVImageBufferTransferFunction_ITU_R_709_2);
      VTSessionSetProperty(s, kVTCompressionPropertyKey_YCbCrMatrix, kCVImageBufferYCbCrMatrix_ITU_R_709_2);
      impl_->hevc = hevc;
      impl_->fps = fps;
      return VTCompressionSessionPrepareToEncodeFrames(s) == noErr;
    }
  }

  bool AppleVideoEncoder::set_bitrate(uint32_t kbps) noexcept {
    @autoreleasepool {
      if (!impl_->session) return false;
      if (kbps == impl_->bitrate) return true;
      const auto bps = kbps * 1000u;
      if (VTSessionSetProperty(impl_->session, kVTCompressionPropertyKey_AverageBitRate,
                               (__bridge CFNumberRef)@(bps)) != noErr) return false;
      // Some hardware only supports the average target in low latency mode.
      VTSessionSetProperty(impl_->session, kVTCompressionPropertyKey_DataRateLimits,
                           (__bridge CFArrayRef)@[@(bps / 8u), @1]);
      impl_->bitrate = kbps;
      return true;
    }
  }

  bool AppleVideoEncoder::encode(const CapturedDesktopFrame &input, EncodedAccessUnit &output,
                                 int64_t pts, bool force_idr) {
    @autoreleasepool {
      const auto image = static_cast<CVPixelBufferRef>(input.apple_pixel.get());
      if (!image || !impl_->session || CVPixelBufferGetWidth(image) != input.width ||
          CVPixelBufferGetHeight(image) != input.height ||
          CVPixelBufferGetPixelFormatType(image) != kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange) return false;
      auto result = std::make_shared<CompressionResult>();
      NSDictionary *options = force_idr ? @{(__bridge NSString *)kVTEncodeFrameOptionKey_ForceKeyFrame: @YES} : nil;
      const auto status = VTCompressionSessionEncodeFrameWithOutputHandler(
        impl_->session, image, CMTimeMake(pts, impl_->fps), CMTimeMake(1, impl_->fps),
        (__bridge CFDictionaryRef)options, nullptr,
        ^(OSStatus error, VTEncodeInfoFlags flags, CMSampleBufferRef sample) {
          if (error == noErr && !(flags & kVTEncodeInfo_FrameDropped) && sample && CMSampleBufferDataIsReady(sample)) {
            CFRetain(sample);
            result->buffer = sample;
          }
          dispatch_semaphore_signal(result->ready);
        });
      // This is a hang guard, not an admission window. The host still applies
      // the per-slot 80% check after compression, including for recovery IDRs.
      if (status != noErr || dispatch_semaphore_wait(result->ready,
          dispatch_time(DISPATCH_TIME_NOW, 150 * NSEC_PER_MSEC)) || !result->buffer) return false;
      return export_sample(result->buffer, impl_->hevc, output, impl_->scratch) &&
             (!force_idr || output.is_keyframe);
    }
  }

  CapturedDesktopFrame AppleVideoEncoder::probe_frame() {
    @autoreleasepool {
      CapturedDesktopFrame frame;
      frame.width = 1280;
      frame.height = 720;
      CVPixelBufferRef pixel = nullptr;
      auto properties = @{(__bridge NSString *)kCVPixelBufferIOSurfacePropertiesKey: @{}};
      if (CVPixelBufferCreate(nullptr, frame.width, frame.height, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
                              (__bridge CFDictionaryRef)properties, &pixel) != kCVReturnSuccess) return {};
      if (CVPixelBufferLockBaseAddress(pixel, 0) != kCVReturnSuccess) {
        CVPixelBufferRelease(pixel);
        return {};
      }
      for (size_t plane = 0; plane < 2; ++plane) {
        std::memset(CVPixelBufferGetBaseAddressOfPlane(pixel, plane), plane ? 128 : 16,
                    CVPixelBufferGetHeightOfPlane(pixel, plane) * CVPixelBufferGetBytesPerRowOfPlane(pixel, plane));
      }
      CVPixelBufferUnlockBaseAddress(pixel, 0);
      frame.apple_pixel = {pixel, [](void *p) { CVPixelBufferRelease(static_cast<CVPixelBufferRef>(p)); }};
      return frame;
    }
  }
}
