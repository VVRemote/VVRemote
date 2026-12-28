std::string HostVideoEncoder::probe_cpu_input(uint32_t codec, const HostEncoderSettings &settings, bool hardware_only) {
  CapturedDesktopFrame frame {};
  frame.width = 640;
  frame.height = 360;
  frame.stride_bytes = frame.width * 4;
  frame.bgra_pixels.resize(frame.stride_bytes * frame.height, 127);
  HostVideoEncoder probe;
  probe.impl_->hardware_only = hardware_only;
  while (probe.configure(frame.width, frame.height, 60, 10000, false, &frame, codec, settings)) {
    EncodedAccessUnit au;
    const auto refresh = [&] {
      probe.request_idr();
      return probe.encode_bgra_frame(frame, au) && au.is_keyframe &&
             independent_refresh(au.annex_b_bytes, codec);
    };
    if (refresh() && probe.encode_bgra_frame(frame, au) && refresh() &&
        (!hardware_only || probe.is_hardware_encoder())) {
      return probe.active_encoder_name();
    }
#if defined(__linux__) && defined(VIBE_HAS_FFMPEG)
    // reject_frame removed just the failed adapter. Try the next one.
    if (probe.impl_->recovering) {
      continue;
    }
#endif
    break;
  }
  return {};
}

HostVideoEncoder::HardwareSupport HostVideoEncoder::probe_support(const HostEncoderSettings &settings) {
  HardwareSupport support {};
#if defined(VIBE_HAS_FFMPEG)
  auto software = settings;
  software.vendor = "sw";
  for (const auto codec : {1U, 2U, 3U}) {
    if (!probe_cpu_input(codec, software, false).empty()) {
      support.software_codecs |= 1U << (codec - 1);
    }
  }
#else
  (void) settings;
#endif
#if defined(_WIN32) && defined(VIBE_HAS_FFMPEG)
  if (settings.vendor == "sw") {
    return support;
  }
  for (const auto codec : {1U, 2U, 3U}) {
    if (!probe_cpu_input(codec, settings, true).empty()) {
      support.cpu_input_codecs |= 1U << (codec - 1);
    }
  }
  Microsoft::WRL::ComPtr<ID3D11Device> device;
  Microsoft::WRL::ComPtr<ID3D11DeviceContext> context;
  if (FAILED(D3D11CreateDevice(nullptr, D3D_DRIVER_TYPE_HARDWARE, nullptr, D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT, nullptr, 0, D3D11_SDK_VERSION, &device, nullptr, &context))) {
    return support;
  }
  D3D11_TEXTURE2D_DESC d {};
  d.Width = 1280;
  d.Height = 720;
  d.MipLevels = d.ArraySize = d.SampleDesc.Count = 1;
  d.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
  d.BindFlags = D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE;
  Microsoft::WRL::ComPtr<ID3D11Texture2D> blank;
  Microsoft::WRL::ComPtr<ID3D11RenderTargetView> view;
  if (FAILED(device->CreateTexture2D(&d, nullptr, &blank)) ||
      FAILED(device->CreateRenderTargetView(blank.Get(), nullptr, &view))) {
    return support;
  }
  constexpr float black[4] {0, 0, 0, 1};
  context->ClearRenderTargetView(view.Get(), black);
  CapturedDesktopFrame frame {};
  frame.width = d.Width;
  frame.height = d.Height;
  frame.gpu_bgra = blank.Get();
  for (uint32_t codec : {1U, 2U, 3U}) {
    HostVideoEncoder probe;
    EncodedAccessUnit au;
    if (probe.configure(d.Width, d.Height, 60, 10000, false, &frame, codec, settings) &&
        probe.uses_gpu_input() && probe.encode_bgra_frame(frame, au) && au.is_keyframe &&
        independent_refresh(au.annex_b_bytes, codec) && probe.encode_bgra_frame(frame, au)) {
      probe.request_idr();
      if (probe.encode_bgra_frame(frame, au) && au.is_keyframe &&
          independent_refresh(au.annex_b_bytes, codec)) {
        support.codecs |= 1U << (codec - 1);
      }
    }
  }
  // Validate each acceleration path independently. Reuse the private
  // probe device and blank texture. This never reads a user display.
  if (support.codecs) {
    namespace xp = video::experiment;
    D3D11Damage damage;
    DesktopRect region {0, 0, 16, 16};
    const bool equal = damage.classify(device.Get(), context.Get(), blank.Get(), blank.Get(), 1, &region, true) == 0;
    if (equal && damage.parallel_active()) {
      support.transforms |= xp::parallel_damage;
    }
    FrameReuse cache;
    cache.committed();
    for (int i = 0; i < 2; ++i) {
      cache.before_write(device.Get(), context.Get(), blank.Get(), {0, 0, 16, 16}, d.Width, d.Height, true);
    }
    if (equal && cache.same(damage, device.Get(), context.Get(), blank.Get(), true)) {
      support.transforms |= xp::frame_reuse;
    }
    FusedColor fusion;
    if (fusion.open(device.Get())) {
      support.transforms |= xp::fused_color;
    }
    SpatialInput projection;
    if (projection.map(frame, 320, 240)) {
      support.transforms |= xp::fixed_center;
    }
  }
#elif defined(__APPLE__) && defined(VIBE_HAS_FFMPEG)
  const auto frame = AppleVideoEncoder::probe_frame();
  if (!frame.apple_pixel) {
    return support;
  }
  for (const auto codec : {1u, 2u}) {
    HostVideoEncoder probe;
    EncodedAccessUnit au;
    if (!probe.configure(frame.width, frame.height, 60, 10000, false, &frame, codec, settings) ||
        !probe.encode_bgra_frame(frame, au) || !au.is_keyframe || !probe.encode_bgra_frame(frame, au)) {
      continue;
    }
    probe.request_idr();
    if (probe.encode_bgra_frame(frame, au) && au.is_keyframe) {
      support.codecs |= 1u << (codec - 1);
    }
  }
#elif defined(__linux__) && defined(VIBE_HAS_FFMPEG)
  if (settings.vendor != "sw") {
    for (const auto codec : {1U, 2U, 3U}) {
      if (!probe_cpu_input(codec, settings, true).empty()) {
        support.codecs |= 1U << (codec - 1);
      }
    }
    support.cpu_input_codecs = support.codecs;
  }
#endif
  return support;
}

std::string HostVideoEncoder::probe_working_encoder_label(bool prefer_hevc, const HostEncoderSettings &settings) {
#if defined(__linux__) && defined(VIBE_HAS_FFMPEG)
  if (prefer_hevc) {
    const auto hevc = probe_cpu_input(2, settings, false);
    if (!hevc.empty()) {
      return hevc;
    }
  }
  const auto avc = probe_cpu_input(1, settings, false);
  return avc.empty() ? "unavailable" : avc;
#else
  HostVideoEncoder probe;
  #if defined(__APPLE__) && defined(VIBE_HAS_FFMPEG)
  const auto frame = AppleVideoEncoder::probe_frame();
  if (frame.apple_pixel && probe.configure(frame.width, frame.height, 60, 10000, prefer_hevc, &frame, 0, settings)) {
    return probe.active_encoder_name();
  }
  #endif
  if (probe.configure(640U, 360U, 60U, 10000U, prefer_hevc, nullptr, 0, settings)) {
    return probe.active_encoder_name();
  }
  return "unavailable";
#endif
}
