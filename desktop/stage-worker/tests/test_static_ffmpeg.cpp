#include <cstdio>
extern "C" {
#include <libavcodec/avcodec.h>
#include <libavutil/avutil.h>
#include <libavutil/hwcontext.h>
#include <libswscale/swscale.h>
}

int main() {
    if (!avcodec_version() || !swscale_version()) return 1;
    std::printf("Linked FFmpeg %s\n", av_version_info());
    // Validate registration in the actual linked release SDK, independently
    // from runtime probes on machines with/without drivers and render nodes.
    const char *encoders[] = {
        "libx264", "libx265", "libopus",
        "h264_nvenc", "hevc_nvenc", "av1_nvenc",
        "h264_vaapi", "hevc_vaapi", "av1_vaapi",
        "h264_amf", "hevc_amf", "av1_amf",
    };
    for (const char *name : encoders) {
        if (!avcodec_find_encoder_by_name(name)) {
            std::fprintf(stderr, "Missing compiled encoder %s\n", name);
            return 2;
        }
    }
    if (av_hwdevice_find_type_by_name("vaapi") != AV_HWDEVICE_TYPE_VAAPI) return 5;
    const AVCodecID decoders[] = {AV_CODEC_ID_H264, AV_CODEC_ID_HEVC, AV_CODEC_ID_AV1, AV_CODEC_ID_OPUS};
    for (AVCodecID id : decoders) {
        if (!avcodec_find_decoder(id)) return 3;
    }
    return avcodec_find_decoder_by_name("libdav1d") ? 0 : 4;
}
