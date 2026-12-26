// Uses the existing Moonlight Qt vt_renderer.metal shader. Its entry points,
// buffer layouts and texture lifetimes match the VideoToolbox Metal renderer.
#include "stage_metal_presenter.h"
#include "stage_metal_math.h"
#include "stage_video_projection.h"
#include <atomic>
#include <string_view>
#include <SDL_metal.h>
#include <backends/imgui_impl_sdl2.h>
#include <backends/imgui_impl_metal.h>
#import <AppKit/AppKit.h>
#import <CoreText/CoreText.h>
#import <CoreVideo/CoreVideo.h>
#import <Metal/Metal.h>
#import <QuartzCore/CAMetalLayer.h>
#import <simd/simd.h>

namespace vibe::stage {
  namespace {
    struct Vertex {
      simd_float4 position;
      simd_float2 tex_coord;
    };
    struct Params {
      simd_half3x3 matrix;
      simd_half3 offsets;
      simd_half2 chroma_offset;
      simd_half1 scale;
    };
    static_assert(sizeof(Vertex) == 32 && sizeof(Params) == 40);
    static constexpr const char shader[] =
      #include "stage_metal_library.inc"
    ;

    // ScreenCaptureKit/Windows desktop streams contain SDR sRGB values.
    // Apply the YUV matrix once and let ColorSync map sRGB to the display.
    Params parameters(bool bt709, bool full) {
      const auto m = metal::colors(bt709, full);
      return {
        simd_matrix(simd_make_half3(m.y,0,m.red_v),
                    simd_make_half3(m.y,m.green_u,m.green_v),
                    simd_make_half3(m.y,m.blue_u,0)),
        simd_make_half3(m.y_offset,m.c_offset,m.c_offset),
        simd_make_half2(0,0), 1
      };
    }

    struct Planes {
      // Retain the CVMetalTexture *and* the pixel buffer until the GPU
      // finishes. The decoder is free to accept new frames immediately.
      id image = nil, y = nil, uv = nil;
      bool full_range = false;
      bool bind(CVMetalTextureCacheRef cache, CVPixelBufferRef pixel) {
        if (!pixel || CVPixelBufferGetPlaneCount(pixel) != 2) return false;
        const auto format = CVPixelBufferGetPixelFormatType(pixel);
        full_range = format == kCVPixelFormatType_420YpCbCr8BiPlanarFullRange;
        if (!full_range && format != kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange) return false;
        image = (__bridge id)pixel;
        const auto plane = [&](size_t i, MTLPixelFormat fmt) -> id {
          CVMetalTextureRef texture = nullptr;
          const auto rc = CVMetalTextureCacheCreateTextureFromImage(
              nullptr, cache, pixel, nullptr, fmt, CVPixelBufferGetWidthOfPlane(pixel,i),
              CVPixelBufferGetHeightOfPlane(pixel,i), i, &texture);
          if (rc != kCVReturnSuccess || !texture) return nil;
          return CFBridgingRelease(texture);
        };
        y = plane(0, MTLPixelFormatR8Unorm);
        uv = plane(1, MTLPixelFormatRG8Unorm);
        return y && uv;
      }
    };
  }

  void mac_display_pixels(uint32_t display_index, uint32_t &w, uint32_t &h) {
    SDL_Rect bounds {};
    if (SDL_GetDisplayBounds(static_cast<int>(display_index), &bounds) != 0) return;
    CGDirectDisplayID display = 0;
    uint32_t count = 0;
    const CGPoint center = CGPointMake(bounds.x + bounds.w*.5, bounds.y + bounds.h*.5);
    if (CGGetDisplaysWithPoint(center, 1, &display, &count) != kCGErrorSuccess || !count) return;
    auto mode = CGDisplayCopyDisplayMode(display);
    if (!mode) return;
    auto pw = uint32_t(CGDisplayModeGetPixelWidth(mode)), ph = uint32_t(CGDisplayModeGetPixelHeight(mode));
    CGDisplayModeRelease(mode);
    if ((pw > ph) != (bounds.w > bounds.h)) std::swap(pw, ph);
    metal::stream_size(pw,ph,w,h);
  }

  bool mac_dark_appearance() {
    @autoreleasepool {
      NSAppearance *appearance = NSApp.effectiveAppearance;
      if (!appearance) appearance = NSAppearance.currentDrawingAppearance;
      NSString *name = [appearance bestMatchFromAppearancesWithNames:
        @[NSAppearanceNameAqua, NSAppearanceNameDarkAqua]];
      return [name isEqualToString:NSAppearanceNameDarkAqua];
    }
  }

  std::string mac_cjk_font() {
    // On newer macOS versions system fonts may reside in an asset store.
    @autoreleasepool {
      auto font = CTFontCreateWithName(CFSTR("PingFangSC-Regular"),15,nullptr);
      if (!font) return {};
      NSURL *url = CFBridgingRelease(CTFontCopyAttribute(font,kCTFontURLAttribute));
      CFRelease(font);
      if (url.isFileURL && url.fileSystemRepresentation) return url.fileSystemRepresentation;
      return {};
    }
  }

  struct MetalPresenter::Impl {
    SDL_Window *window = nullptr;
    SDL_MetalView view = nullptr;
    CAMetalLayer *layer = nil;
    id<MTLDevice> device = nil;
    id<MTLCommandQueue> queue = nil;
    id<MTLRenderPipelineState> pipeline = nil;
    CVMetalTextureCacheRef cache = nullptr;
    bool hud_ready = false, platform_ready = false, acquired = false;
    std::shared_ptr<std::atomic<bool>> failed = std::make_shared<std::atomic<bool>>(false);
    dispatch_semaphore_t slots = dispatch_semaphore_create(2);
    id<CAMetalDrawable> drawable = nil;
    MTLRenderPassDescriptor *pass = nil;
    id<MTLCommandBuffer> command = nil;
    id<MTLRenderCommandEncoder> encoder = nil;
    Planes planes;
    id<MTLBuffer> grid = nil, indices = nil;
    uint32_t logical_w = 0, logical_h = 0;
    float grid_u = 0, grid_v = 0;

    void end_frame() {
      if (encoder) [encoder endEncoding];
      encoder = nil;
      command = nil;
      pass = nil;
      drawable = nil;
      planes = {};
      if (acquired) dispatch_semaphore_signal(slots);
      acquired = false;
    }

    ~Impl() {
      end_frame();
      if (hud_ready) ImGui_ImplMetal_Shutdown();
      if (platform_ready) ImGui_ImplSDL2_Shutdown();
      if (cache) CFRelease(cache);
      if (view) SDL_Metal_DestroyView(view);
    }

    bool open(SDL_Window *target) {
      const auto *driver = SDL_GetCurrentVideoDriver();
      if (!driver || std::string_view(driver) != "cocoa") return false;
      device = MTLCreateSystemDefaultDevice();
      if (!device || CVMetalTextureCacheCreate(nullptr, nullptr, device, nullptr, &cache) != kCVReturnSuccess)
        return false;
      queue = [device newCommandQueue];
      NSError *error = nil;
      auto library = [device newLibraryWithSource:[NSString stringWithUTF8String:shader] options:nil error:&error];
      if (!library || !queue) {
        SDL_LogError(SDL_LOG_CATEGORY_RENDER,"Metal init: %s", error ? error.localizedDescription.UTF8String : "queue");
        return false;
      }
      auto descriptor = [MTLRenderPipelineDescriptor new];
      descriptor.vertexFunction = [library newFunctionWithName:@"vs_draw"];
      descriptor.fragmentFunction = [library newFunctionWithName:@"ps_draw_biplanar"];
      descriptor.colorAttachments[0].pixelFormat = MTLPixelFormatBGRA8Unorm;
      pipeline = [device newRenderPipelineStateWithDescriptor:descriptor error:&error];
      if (!pipeline) return false;
      window = target;
      view = SDL_Metal_CreateView(window);
      if (!view) return false;
      layer = (__bridge CAMetalLayer *)SDL_Metal_GetLayer(view);
      if (!layer) return false;
      layer.device = device;
      layer.pixelFormat = MTLPixelFormatBGRA8Unorm;
      layer.framebufferOnly = YES;
      layer.displaySyncEnabled = NO;
      layer.maximumDrawableCount = 3;
      auto space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
      layer.colorspace = space;
      if (space) CGColorSpaceRelease(space);
      platform_ready = ImGui_ImplSDL2_InitForMetal(window);
      hud_ready = platform_ready && ImGui_ImplMetal_Init(device);
      return hud_ready && ImGui_ImplMetal_CreateDeviceObjects(device);
    }

    // Reuse the indexed projection for every subsequent frame, including
    // when the window moves between monitors with different backing scales.
    bool draw_projection(const DecodedVideoSurface &surface, float u, float v) {
      if (!grid || !indices || logical_w != surface.logical_width || logical_h != surface.logical_height ||
          grid_u != u || grid_v != v) {
        std::vector<Vertex> vertices;
        std::vector<uint16_t> order;
        build_inverse_grid(surface.logical_width, surface.logical_height, vertices, order,
            [=](InversePoint x, InversePoint y) {
              return Vertex{{2*x.position-1,1-2*y.position,0,1}, {x.texel*u,y.texel*v}};
            });
        grid = [device newBufferWithBytes:vertices.data() length:vertices.size()*sizeof(Vertex)
                                 options:MTLResourceStorageModeShared];
        indices = [device newBufferWithBytes:order.data() length:order.size()*sizeof(uint16_t)
                                    options:MTLResourceStorageModeShared];
        if (!grid || !indices) return false;
        logical_w = surface.logical_width;
        logical_h = surface.logical_height;
        grid_u = u;
        grid_v = v;
      }
      [encoder setVertexBuffer:grid offset:0 atIndex:0];
      [encoder drawIndexedPrimitives:MTLPrimitiveTypeTriangle indexCount:indices.length/sizeof(uint16_t)
                           indexType:MTLIndexTypeUInt16 indexBuffer:indices indexBufferOffset:0];
      return true;
    }

    void quad(float l, float t, float r, float b, float u, float v, float u1, float v1) {
      const Vertex vertices[] = {
        {{l,t,0,1},{u,v}}, {{l,b,0,1},{u,v1}}, {{r,t,0,1},{u1,v}}, {{r,b,0,1},{u1,v1}}
      };
      [encoder setVertexBytes:vertices length:sizeof(vertices) atIndex:0];
      [encoder drawPrimitives:MTLPrimitiveTypeTriangleStrip vertexStart:0 vertexCount:4];
    }

    bool draw_image(const DecodedVideoSurface &surface, std::span<const video::PatchMove> moves) {
      auto pixel = static_cast<CVPixelBufferRef>(surface.pixel_buffer);
      if (!planes.bind(cache, pixel)) return false;
      auto y = CVMetalTextureGetTexture((__bridge CVMetalTextureRef)planes.y);
      auto uv = CVMetalTextureGetTexture((__bridge CVMetalTextureRef)planes.uv);
      if (!y || !uv || !surface.width || !surface.height || y.width < surface.width || y.height < surface.height)
        return false;
      const auto params = parameters(surface.bt709, planes.full_range);
      [encoder setRenderPipelineState:pipeline];
      [encoder setFragmentTexture:y atIndex:0];
      [encoder setFragmentTexture:uv atIndex:1];
      [encoder setFragmentBytes:&params length:sizeof(params) atIndex:0];
      const float u = float(surface.width) / y.width, v = float(surface.height) / y.height;
      if (surface.logical_width && surface.logical_height) return draw_projection(surface,u,v);
      quad(-1,1,1,-1,0,0,u,v);
      // Always sample the original frame so overlapping moves are safe.
      for (const auto &m : moves) {
        quad(2.f*m[4]/65535-1,1-2.f*m[5]/65535,2.f*m[6]/65535-1,1-2.f*m[7]/65535,
             u*m[0]/65535,v*m[1]/65535,u*m[2]/65535,v*m[3]/65535);
      }
      return true;
    }

    Result draw(const DecodedVideoSurface *surface, const SDL_Rect &dst, std::span<const video::PatchMove> moves) {
      if (failed->load(std::memory_order_relaxed)) return Result::Failed;
      if (surface && surface->format != DecodedSurfaceFormat::VideoToolbox) return Result::Failed;
      int w=0, h=0, pw=0, ph=0;
      SDL_GetWindowSize(window,&w,&h);
      SDL_Metal_GetDrawableSize(window,&pw,&ph);
      if (w<=0 || h<=0 || pw<=0 || ph<=0 || dst.w<=0 || dst.h<=0 ||
          (SDL_GetWindowFlags(window) & SDL_WINDOW_MINIMIZED)) return Result::Busy;
      if (dispatch_semaphore_wait(slots, DISPATCH_TIME_NOW) != 0) return Result::Busy;
      acquired = true;
      if (layer.drawableSize.width != pw || layer.drawableSize.height != ph)
        layer.drawableSize = CGSizeMake(pw,ph);
      drawable = [layer nextDrawable];
      if (!drawable) return Result::Busy;
      pass = [MTLRenderPassDescriptor renderPassDescriptor];
      pass.colorAttachments[0].texture = drawable.texture;
      pass.colorAttachments[0].loadAction = MTLLoadActionClear;
      pass.colorAttachments[0].storeAction = MTLStoreActionStore;
      pass.colorAttachments[0].clearColor = MTLClearColorMake(.043,.055,.075,1);
      command = [queue commandBuffer];
      encoder = [command renderCommandEncoderWithDescriptor:pass];
      if (!encoder) return Result::Failed;
      if (surface) {
        const double sx = double(drawable.texture.width)/w, sy = double(drawable.texture.height)/h;
        const MTLViewport viewport = {dst.x*sx, dst.y*sy, dst.w*sx, dst.h*sy, 0, 1};
        [encoder setViewport:viewport];
        if (!draw_image(*surface, moves)) return Result::Failed;
      }
      return Result::Ready;
    }
  };

  MetalPresenter::MetalPresenter() : impl_(std::make_unique<Impl>()) {}
  MetalPresenter::~MetalPresenter() = default;

  bool MetalPresenter::open(SDL_Window *window) {
    @autoreleasepool { return impl_->open(window); }
  }

  MetalPresenter::Result MetalPresenter::draw(const DecodedVideoSurface *surface, const SDL_Rect &dst,
                                               std::span<const video::PatchMove> moves) {
    @autoreleasepool {
      const auto status = impl_->draw(surface,dst,moves);
      if (status != Result::Ready) impl_->end_frame();
      return status;
    }
  }

  void MetalPresenter::new_hud_frame() {
    @autoreleasepool {
      ImGui_ImplMetal_NewFrame(impl_->pass);
      ImGui_ImplSDL2_NewFrame();
      auto &io = ImGui::GetIO();
      if (io.DisplaySize.x > 0 && io.DisplaySize.y > 0) {
        io.DisplayFramebufferScale = {impl_->drawable.texture.width / io.DisplaySize.x,
                                      impl_->drawable.texture.height / io.DisplaySize.y};
      }
    }
  }

  void MetalPresenter::draw_hud() {
    @autoreleasepool {
      ImGui_ImplMetal_RenderDrawData(ImGui::GetDrawData(), impl_->command, impl_->encoder);
    }
  }

  bool MetalPresenter::upload_overlay(std::shared_ptr<void> &out, const uint8_t *bgra, unsigned w, unsigned h) {
    @autoreleasepool {
      // Immutable while a previous GPU command may still be sampling it.
      auto desc = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:MTLPixelFormatBGRA8Unorm
                                                                    width:w height:h mipmapped:NO];
      desc.storageMode = MTLStorageModeShared;
      desc.usage = MTLTextureUsageShaderRead;
      id<MTLTexture> texture = [impl_->device newTextureWithDescriptor:desc];
      if (!texture) return false;
      [texture replaceRegion:MTLRegionMake2D(0,0,w,h) mipmapLevel:0 withBytes:bgra bytesPerRow:w*4];
      out.reset((__bridge_retained void *)texture, [](void *ptr) { (void)(__bridge_transfer id)ptr; });
      return true;
    }
  }

  MetalPresenter::Result MetalPresenter::present(const video::FrameDeadline *deadline,
                                                  video::FrameDeadline::Time &admission) {
    @autoreleasepool {
      auto &state = *impl_;
      [state.encoder endEncoding];
      state.encoder = nil;
      auto slots = state.slots;
      auto failed = state.failed;
      const auto retained = state.planes;
      [state.command addCompletedHandler:^(id<MTLCommandBuffer> completed) {
        (void)retained;
        if (completed.status == MTLCommandBufferStatusError) failed->store(true,std::memory_order_relaxed);
        dispatch_semaphore_signal(slots);
      }];
      admission = video::FrameDeadline::Clock::now();
      if (deadline && !deadline->admits(admission)) {
        state.end_frame();
        return Result::Busy;
      }
      state.acquired = false;  // completion handler now owns the in-flight slot
      [state.command presentDrawable:state.drawable];
      [state.command commit];
      state.end_frame();
      return Result::Ready;
    }
  }
}
