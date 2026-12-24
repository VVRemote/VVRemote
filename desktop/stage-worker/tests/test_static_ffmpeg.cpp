#include <cstdio>
extern "C" {
#include <libavcodec/avcodec.h>
#include <libavutil/avutil.h>
#include <libswscale/swscale.h>
}

int main() {
    if (!avcodec_version() || !swscale_version()) return 1;
    std::printf("Linked FFmpeg %s\n", av_version_info());
    const char *encoders[] = {"libx264", "libx265", "libopus"};
    for (const char *name : encoders) {
        if (!avcodec_find_encoder_by_name(name)) return 2;
    }
    const AVCodecID decoders[] = {AV_CODEC_ID_H264, AV_CODEC_ID_HEVC, AV_CODEC_ID_AV1, AV_CODEC_ID_OPUS};
    for (AVCodecID id : decoders) {
        if (!avcodec_find_decoder(id)) return 3;
    }
    return avcodec_find_decoder_by_name("libdav1d") ? 0 : 4;
}
