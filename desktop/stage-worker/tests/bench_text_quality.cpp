// Synthetic fine-detail desktop under controlled IDR pressure. No screen capture.
#include "d3d11_video.h"
#include "host_video_encoder.h"
#include <cmath>
#include <cstdio>
#include <vector>
#include <cstring>
extern "C" {
  #include <libavcodec/avcodec.h>
}
using namespace vibe::host_daemon;
using Microsoft::WRL::ComPtr;

namespace {
  constexpr unsigned w = 3200, h = 2136;
  std::vector<uint32_t> render_page() {
    HDC dc = CreateCompatibleDC(nullptr);
    BITMAPINFO bmi {};
    bmi.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
    bmi.bmiHeader.biWidth = w;
    bmi.bmiHeader.biHeight = -LONG(h);
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;
    void *p = nullptr;
    HBITMAP bitmap = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &p, nullptr, 0);
    const auto old = SelectObject(dc, bitmap);
    auto font = CreateFontW(-16, 0, 0, 0, FW_NORMAL, FALSE, FALSE, FALSE, DEFAULT_CHARSET,
        OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, ANTIALIASED_QUALITY, FIXED_PITCH, L"Consolas");
    auto previous = SelectObject(dc, font);
    SetBkMode(dc, TRANSPARENT);
    std::vector<uint32_t> page(w * h);
    for (unsigned y = 0; y < h; ++y) {
      for (unsigned x = 0; x < w; ++x) {
        auto color = (x < w / 2) ? 0xfff5f5f5U : 0xff161616U;
        if (x < 128 && y < 384) color = (x & 1) ? 0xff202020U : 0xffe0e0e0U;
        page[y * w + x] = color;
      }
    }
    std::memcpy(p, page.data(), w*h*4);
    for (int y = 6; y < int(h) - 20; y += 24) {
      for (int x = 0; x < int(w); x += 800) {
        wchar_t text[96] {};
        swprintf_s(text, L"%05d   CPU/GPU  VVRemote ABCDEF abcdef 0123456789  144 Hz  50 Mbps  [%d]", y * 7 + x, x);
        SetTextColor(dc, x < 1600 ? RGB(28,28,28) : RGB(228,228,228));
        if (x != 0 || y >= 384) TextOutW(dc, x+8, y, text, int(wcslen(text)));
        else TextOutW(dc, x+136, y, text, int(wcslen(text)));
      }
    }
    GdiFlush();
    std::memcpy(page.data(), p, page.size()*4);
    SelectObject(dc, previous);
    SelectObject(dc, old);
    DeleteObject(font);
    DeleteObject(bitmap);
    DeleteDC(dc);
    for(unsigned y = h/2-145; y < h/2+145; ++y) {
      for(unsigned x = w/2-200; x < w/2+200; ++x) page[y*w+x] = 0xff00b597;
    }
    for(auto &px : page) px |= 0xff000000;
    return page;
  }
}

int main() {
  auto page = render_page();
  ComPtr<ID3D11Device> device;
  ComPtr<ID3D11DeviceContext> ctx;
  if (FAILED(D3D11CreateDevice(nullptr, D3D_DRIVER_TYPE_HARDWARE, nullptr,
        D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT, nullptr, 0,
        D3D11_SDK_VERSION, &device, nullptr, &ctx))) return 77;
  D3D11_TEXTURE2D_DESC desc {};
  desc.Width = w;
  desc.Height = h;
  desc.MipLevels = desc.ArraySize = desc.SampleDesc.Count = 1;
  desc.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
  desc.BindFlags = D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET;
  D3D11_SUBRESOURCE_DATA data {page.data(), w * 4, 0};
  ComPtr<ID3D11Texture2D> tex;
  if (FAILED(device->CreateTexture2D(&desc, &data, &tex))) return 77;
  HostVideoEncoder encoder;
  CapturedDesktopFrame src {};
  src.width = w;
  src.height = h;
  src.gpu_bgra = tex.Get();
  if (!encoder.configure(w,h,144,50000,false,&src)) return 77;
  const auto *codec = avcodec_find_decoder(AV_CODEC_ID_H264);
  auto *decoder = avcodec_alloc_context3(codec);
  if (!decoder) return 1;
  decoder->thread_count = 4;
  decoder->thread_type = FF_THREAD_SLICE;
  if (avcodec_open2(decoder,codec,nullptr) < 0) return 2;
  AVFrame *frame = av_frame_alloc();
  AVPacket *pkt = av_packet_alloc();
  EncodedAccessUnit au;
  std::vector<uint8_t> prev(w * h);
  std::puts("tick,key,bytes,encode_us,psnr_text_db,mean_flicker_y,line_contrast,Y,U,V,range,matrix");
  for(int i=0; i<61; ++i) {
    if(i == 20 || i == 40) encoder.request_idr();
    if(!encoder.encode_bgra_frame(src,au)) return 3;
    av_packet_unref(pkt);
    const auto size=au.annex_b_bytes.size();
    au.annex_b_bytes.resize(size + AV_INPUT_BUFFER_PADDING_SIZE, 0);
    pkt->data=au.annex_b_bytes.data();
    pkt->size=int(size);
    if(avcodec_send_packet(decoder,pkt) < 0 || avcodec_receive_frame(decoder,frame) < 0) return 4;
    if(frame->format!=AV_PIX_FMT_YUV420P || frame->width!=w || frame->height!=h) return 5;
    double se=0, diff=0,contrast=0;
    constexpr int count = (780-136)*380;
    for(int y=0; y<380; ++y) {
      const auto *row = frame->data[0]+frame->linesize[0]*y;
      for(int x=136; x<780; ++x) {
        const int grey=page[y*w+x]&255;
        const int expect=16+(grey*219+127)/255;
        se+=(row[x]-expect)*(row[x]-expect);
        if(i) diff+=std::abs(row[x]-prev[y*w+x]);
      }
      for(int x=0; x<128; x+=2) contrast+=(row[x]-row[x+1]);
      std::memcpy(prev.data()+y*w,row,780);
    }
    const int y0=frame->data[0][h/2*frame->linesize[0]+w/2];
    const int u0=frame->data[1][h/4*frame->linesize[1]+w/4];
    const int v0=frame->data[2][h/4*frame->linesize[2]+w/4];
    std::printf("%d,%d,%zu,%u,%.3f,%.4f,%.2f,%d,%d,%d,%d,%d\n", i, au.is_keyframe, size,
      au.encode_dur_us,10*std::log10(255.*255*count/std::max(1.,se)),
      diff/count,contrast/(64*380),y0,u0,v0,frame->color_range,frame->colorspace);
    av_frame_unref(frame);
  }
  av_frame_free(&frame);
  av_packet_free(&pkt);
  avcodec_free_context(&decoder);
  return 0;
}
