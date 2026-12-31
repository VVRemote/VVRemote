// Synthetic-only measurement. No display capture, no installed service and
// no client file access. Video work ends at the host admission gate. Patches
// also travel over a pinned private QUIC loopback, without a display.
#include "bench_loopback.h"
#include "desktop_patch.h"
#include "frame_reuse.h"
#include "performance_features.h"
#include <fstream>
#include <numeric>
#include <random>

namespace {
  namespace xp = video::experiment;
  using Rect = host_daemon::DesktopRect;
  using Meter = video::VideoEngineMeter;
  using Action = video::DesktopCadence::Action;
  constexpr uint32_t exact = xp::parallel_damage | xp::frame_reuse;
  enum class Kind { Idle, Page, Local, Multi, Scroll, ReversePan, Motion, Pointer, Pane, Drag, LanPointer, PaneScroll, FastScroll };
  struct Mode {
    const char *name;
    Kind kind;
    uint32_t options;
    uint32_t codec = 1;
    bool old_policy = false;
  };
  constexpr bool via_lan(Kind kind) {
    return kind == Kind::Multi || kind == Kind::Scroll || kind == Kind::ReversePan || kind == Kind::LanPointer ||
           kind == Kind::PaneScroll || kind == Kind::FastScroll;
  }
  constexpr std::array modes {
      Mode {"idle", Kind::Idle, exact},
      Mode {"page-base", Kind::Page, 0},
      Mode {"page-exact", Kind::Page, exact},
      Mode {"local-base", Kind::Local, 0},
      Mode {"local-exact", Kind::Local, exact},
      Mode {"multi", Kind::Multi, exact | xp::multi_rect | xp::detail_refine},
      Mode {"scroll", Kind::Scroll, exact | xp::move_rect | xp::multi_rect},
      Mode {"scroll-av1", Kind::Scroll, exact | xp::move_rect | xp::multi_rect | xp::codec_auto, 3},
      Mode {"reverse-pan-av1", Kind::ReversePan, exact | xp::move_rect | xp::multi_rect |
            xp::fused_color | xp::codec_auto, 3},
      Mode {"motion-base", Kind::Motion, 0},
      Mode {"motion-exact", Kind::Motion, exact},
      Mode {"motion-fused", Kind::Motion, exact | xp::fused_color},
      Mode {"motion-hevc", Kind::Motion, exact | xp::codec_auto, 2},
      Mode {"motion-av1", Kind::Motion, exact | xp::codec_auto, 3},
      Mode {"center", Kind::Motion, xp::fixed_center},
      Mode {"center-fused", Kind::Motion, exact | xp::fixed_center | xp::fused_color},
      Mode {"center-av1", Kind::Motion, exact | xp::fixed_center | xp::fused_color | xp::codec_auto, 3}};

  // The matched pairs exercise the pre-interaction area threshold and the
  // current classifier with identical textures, bitrates and GPU deadlines.
  // They do not connect to a real desktop or consume user input.
  constexpr std::array interaction_modes {
      Mode {"caret", Kind::Local, 0},
      Mode {"pointer-before", Kind::Pointer, 0, 1, true},
      Mode {"pointer", Kind::Pointer, 0},
      Mode {"pointer-lan", Kind::LanPointer, 0},
      Mode {"pointer-lan-exact", Kind::LanPointer, exact | xp::fused_color},
      Mode {"scroll-video", Kind::PaneScroll, exact | xp::fused_color},
      Mode {"scroll-verified", Kind::PaneScroll, exact | xp::fused_color | xp::move_rect},
      Mode {"scroll-fast", Kind::FastScroll, exact | xp::fused_color | xp::move_rect},
      Mode {"pane-before", Kind::Pane, 0, 1, true},
      Mode {"pane", Kind::Pane, 0},
      Mode {"pane-fused", Kind::Pane, exact | xp::fused_color},
      Mode {"drag-before", Kind::Drag, 0, 1, true},
      Mode {"drag", Kind::Drag, 0},
      Mode {"drag-fused", Kind::Drag, exact | xp::fused_color},
      Mode {"drag-av1", Kind::Drag, exact | xp::fused_color | xp::codec_auto, 3}};

  struct Totals {
    std::array<Meter, 4> meters;
    std::array<std::optional<uint64_t>, 4> first {};
    ULONG64 start_cycles = 0;
    Clock::time_point start;
    uint64_t bytes = 0, copied = 0;
    unsigned attempts = 0, keyframes = 0, sent = 0, patches = 0, misses = 0, repeats = 0, patch_rx = 0;
    unsigned delayed = 0;
    std::vector<unsigned> durations;
    void begin(ID3D11Texture2D *src) {
      for (unsigned i = 0; i < meters.size(); ++i) {
        meters[i].bind(src, static_cast<Meter::Engine>(i));
        first[i] = meters[i].read_us();
      }
      QueryProcessCycleTime(GetCurrentProcess(), &start_cycles);
      start = Clock::now();
    }
    void finish(unsigned pass, Mode mode, unsigned n, const video::FrameBudget &b) {
      const double sec = std::chrono::duration<double>(Clock::now() - start).count();
      ULONG64 cycles = 0;
      QueryProcessCycleTime(GetCurrentProcess(), &cycles);
      std::array<double, 4> gpu {};
      for (unsigned i = 0; i < meters.size(); ++i) {
        const auto end = meters[i].read_us();
        gpu[i] = !end || !first[i] || *end < *first[i] ? -1. : double(*end - *first[i]);
      }
      std::sort(durations.begin(), durations.end());
      const auto q = [&](unsigned p) {
        return durations.empty() ? 0u : durations[(durations.size() * p + 99) / 100 - 1];
      };
      std::printf("%s,%u,%u,%u,%u,%.4f,%u,%u,%u,%u,%u,%u,%u,%.3f,%u,%u,%u,%u,%u,%.4f,%.4f,%.4f,%.4f,%.3f,%."
                  "4f,%.3f,%.2f,%u,%llu,%llu\n",
                  mode.name, pass, mode.options, mode.codec, n, sec, attempts, sent, keyframes, patches,
                  patch_rx, misses, repeats, (sent + patch_rx) / sec, b.metrics().active_fps,
                  b.metrics().peak_accepted_permille, q(50), q(95), q(99),
                  gpu[0] < 0 ? -1 : gpu[0] / (sec * 10000), gpu[1] < 0 ? -1 : gpu[1] / (sec * 10000),
                  gpu[2] < 0 ? -1 : gpu[2] / (sec * 10000), gpu[3] < 0 ? -1 : gpu[3] / (sec * 10000),
                  gpu[0] < 0 || !attempts ? -1 : gpu[0] / attempts, double(cycles - start_cycles) / n / 1e6,
                  bytes * 8. / sec / 1e6, copied / 1048576., delayed,
                  static_cast<unsigned long long>(b.metrics().video_saved_in_slot),
                  static_cast<unsigned long long>(b.metrics().deferred_encodes));
      std::fflush(stdout);
    }
  };

  int run(Scene &scene, Loopback &net, Mode m, unsigned samples, unsigned pass, unsigned kbps) {
    auto *dev = scene.device.Get();
    auto *ctx = scene.context.Get();
    auto *snapshot = scene.snapshot.Get();
    auto &frame = scene.frame;
    // Start each measured mode with a private encoder, like a new session.
    host_daemon::HostVideoEncoder enc;
    host_daemon::EncodedAccessUnit au;
    host_daemon::DesktopPatch patch;
    host_daemon::D3D11Damage damage;
    host_daemon::FrameReuse reuse;
    host_daemon::StreamViewport v {0, 0, width, height};
    v.fit(width, height);
    video::DesktopCadence cadence;
    video::FramePacer pacer;
    video::FrameBudget budget(requested);
    Totals measure;
    struct Outstanding {
      unsigned base;
      video::PatchRect geometry;
      std::vector<uint8_t> body;
    };
    std::vector<Outstanding> missed;
    const auto skip = std::getenv("VIBE_BENCH_SKIP_EVERY");
    const unsigned skip_every = skip ? unsigned(std::max(0, std::atoi(skip))) : 0;
    const bool parallel = m.options & xp::parallel_damage;
    const bool checking = m.options & xp::frame_reuse;
    const bool multi = m.options & xp::multi_rect;
    const bool lan = via_lan(m.kind);
    const bool pointer = m.kind == Kind::Pointer || m.kind == Kind::LanPointer;
    const bool reversing = m.kind == Kind::ReversePan;
    const bool scroll_image = reversing || m.kind == Kind::Scroll;
    const bool pane_scroll = m.kind == Kind::PaneScroll || m.kind == Kind::FastScroll;
    const unsigned step = m.kind == Kind::FastScroll ? 16 : 2;
    const bool infer = pane_scroll && (m.options & xp::move_rect);
    frame.experiments = m.options;
    ctx->CopyResource(snapshot, scene.images[0].Get());
    (void)damage.classify(dev, ctx, scene.images[0].Get(), snapshot, 1000, nullptr, parallel, nullptr, 0, 0,
                          multi ? &frame.regions : nullptr, checking);
    if (!enc.configure(width, height, requested, kbps, false, &frame, m.codec) || !enc.uses_gpu_input())
      return 2;
    for (int i = 0; i < 16; ++i) {
      if (i == 15) enc.request_idr();
      if (!enc.encode_bgra_frame(frame, au)) return 3;
    }
    if (!au.is_keyframe) return 4;
    if ((m.kind == Kind::Multi || m.kind == Kind::LanPointer) && !net.publish_base(au)) return 5;
    if (m.kind == Kind::Multi || m.kind == Kind::LanPointer) {
      patch.commit_base(net.serial);
      for (unsigned i = 0; i < 120 && !vibe_server_desktop_patch_limit(net.srv, net.session); ++i)
        std::this_thread::sleep_for(10ms);
    }
    ComPtr<ID3D11Texture2D> scroll, input;
    const bool region = m.kind == Kind::Pane || m.kind == Kind::Drag || pointer || pane_scroll;
    if (region) {
      D3D11_TEXTURE2D_DESC d {};
      snapshot->GetDesc(&d);
      if (FAILED(dev->CreateTexture2D(&d, nullptr, &input))) return 6;
      ctx->CopyResource(input.Get(), scene.images[0].Get());
    }
    if (pane_scroll) {
      D3D11_TEXTURE2D_DESC d {};
      snapshot->GetDesc(&d);
      d.Width = 768;
      d.Height = 448 + step * std::min(samples, 640u);
      std::vector<uint32_t> page(size_t(d.Width) * d.Height);
      for (unsigned y = 0; y < d.Height; ++y) for (unsigned x = 0; x < d.Width; ++x) {
        const unsigned glyph = (x / 11) * 19 + (y / 17) * 31;
        const bool ink = x % 11 < 9 && y % 17 < 14 && ((x + y + glyph) % 9 < 4);
        page[y * d.Width + x] = x == 0 ? 0xff700000U + y : ink ? 0xff0b2844 : 0xfff4f3eb;
      }
      D3D11_SUBRESOURCE_DATA data {page.data(), d.Width * 4, 0};
      if (FAILED(dev->CreateTexture2D(&d, &data, &scroll))) return 6;
      const D3D11_BOX box {0, 0, 0, 768, 448, 1};
      ctx->CopySubresourceRegion(input.Get(), 0, 256, 256, 0, scroll.Get(), 0, &box);
      ctx->CopyResource(snapshot, input.Get());
      enc.request_idr();
      if (!enc.encode_bgra_frame(frame, au) || !au.is_keyframe || !net.publish_base(au)) return 72;
      patch.commit_base(net.serial);
      if (infer) {
        // Compile outside the timed runs and verify that no metadata is needed.
        D3D11_BOX next {0, step, 0, 768, 448 + step, 1};
        ctx->CopySubresourceRegion(input.Get(), 0, 256, 256, 0, scroll.Get(), 0, &next);
        Rect bounds {0, 0, width, height};
        host_daemon::DesktopMoves test;
        damage.classify(dev, ctx, input.Get(), snapshot, 1000, &bounds, parallel, nullptr,
                        0, 0, nullptr, checking, &test);
        if (!test.count) return 73;
      }
    }
    if (scroll_image) {
      D3D11_TEXTURE2D_DESC d {};
      snapshot->GetDesc(&d);
      if (FAILED(dev->CreateTexture2D(&d, nullptr, &input))) return 6;
      d.Height += reversing ? 16U : samples;
      std::vector<uint32_t> cells(size_t(width) * d.Height);
      for (unsigned y = 0; y < d.Height; ++y)
        for (unsigned x = 0; x < width; ++x)
          cells[y * width + x] = ((x + y * 7) % 73 < 34) ? 0xfff3f3f3 : 0xff293343;
      D3D11_SUBRESOURCE_DATA block {cells.data(), width * 4, 0};
      if (FAILED(dev->CreateTexture2D(&d, &block, &scroll))) return 6;
      D3D11_BOX box {0, 0, 0, width, height, 1};
      ctx->CopySubresourceRegion(snapshot, 0, 0, 0, 0, scroll.Get(), 0, &box);
      enc.request_idr();
      if (!enc.encode_bgra_frame(frame, au) || !au.is_keyframe) return 70;
      if (!net.publish_base(au)) return 71;
      patch.commit_base(net.serial);
    }
    const bool trace = std::getenv("VIBE_BENCH_TRACE") != nullptr;
    if (lan) {
      for (int i = 0; i < 130 && !vibe_server_desktop_patch_limit(net.srv, net.session); ++i)
        std::this_thread::sleep_for(10ms);
    }
    bool need_idr = false;
    budget.select_encoder(m.codec, width, height, (m.options & xp::fixed_center) != 0,
                          (m.options & xp::fused_color) != 0, enc.adapter_luid());
    (void)scene.meter.delta_us();
    cadence.submitted_video(Clock::now(), Action::Refresh, au.annex_b_bytes.size());
    cadence.confirm_detail();
    reuse.committed();
    measure.begin(snapshot);
    pacer.wait_next(requested);
    for (unsigned i = 1; i <= samples; ++i) {
      pacer.wait_next(budget.take_wake_rate(need_idr), cadence.idle() && !need_idr);
      const auto d = budget.begin(Clock::now(), need_idr);
      unsigned which = m.kind == Kind::Motion ? 2 + i % 2
                       : m.kind == Kind::Idle ? 0
                       : m.kind == Kind::Page ? 2 + ((i - 1) / 36) % 2
                                              : i % 2;
      auto *current = scene.images[which].Get();
      frame.moves.clear();
      frame.regions.clear();
      frame.changed_bounds = {0, 0, width, height};
      if (pane_scroll) {
        const unsigned offset = (i % 641) * step;
        const D3D11_BOX box {0, offset, 0, 768, 448 + offset, 1};
        ctx->CopySubresourceRegion(input.Get(), 0, 256, 256, 0, scroll.Get(), 0, &box);
        current = input.Get();
      } else if (region) {
        const bool drag = m.kind == Kind::Drag, tiny = pointer;
        const unsigned w = drag ? 2112 : tiny ? 112 : 768;
        const unsigned h = drag ? 1408 : tiny ? 32 : 448;
        const D3D11_BOX rect {0, 0, 0, w, h, 1};
        // A drag changes more than 15% of all tiles, while the small
        // viewport stays below that threshold even at the same cadence.
        const unsigned source = drag ? 2 * (i % 2) : 2 + i % 2;
        ctx->CopySubresourceRegion(input.Get(), 0, 256, 256, 0, scene.images[source].Get(), 0, &rect);
        if (m.kind == Kind::LanPointer) {
          // Tag the pixels, not the transport. Consecutive updates have
          // distinct content even if a previous read missed its deadline.
          const D3D11_BOX marker {256, 256, 0, 257, 257, 1};
          const uint32_t value = 0xff700000U + i;
          ctx->UpdateSubresource(input.Get(), 0, &marker, &value, 4, 0);
        }
        current = input.Get();
      }
      if (scroll_image) {
        const unsigned rows = reversing ? 16 : 1;
        const unsigned y = reversing ? rows * (i % 2) : i;
        const D3D11_BOX box {0, y, 0, width, height + y, 1};
        ctx->CopySubresourceRegion(input.Get(), 0, 0, 0, 0, scroll.Get(), 0, &box);
        current = input.Get();
        const Rect high {0, 0, width, height - rows}, low {0, rows, width, height};
        if (!frame.moves.add(y ? low : high, y ? high : low, frame.changed_bounds)) return 7;
        frame.moves.pixels.add(y ? Rect{0, height - rows, width, height} : Rect{0, 0, width, rows});
      }
      const auto delta = damage.classify(dev, ctx, current, snapshot, 1000, &frame.changed_bounds, parallel,
                                         nullptr, 0, 0, multi ? &frame.regions : nullptr, checking,
                                         infer && !need_idr ? &frame.moves : nullptr,
                                         !need_idr && cadence.motion() && !frame.moves.count, &frame.damage_time);
      frame.changed_permille = delta;
      if (!delta) ++measure.repeats;
      if (delta) {
        const auto &r = frame.changed_bounds;
        if (checking)
          reuse.before_write(dev, ctx, snapshot, r, width, height,
                             !need_idr && cadence.may_coalesce(d.start));
        auto copy = [&](Rect part) {
          D3D11_BOX b {part.left, part.top, 0, part.right, part.bottom, 1};
          ctx->CopySubresourceRegion(snapshot, 0, part.left, part.top, 0, current, 0, &b);
          measure.copied += 4 * part.area();
        };
        if (checking && frame.regions.complete && frame.regions.count && frame.regions.bounds() == r &&
            frame.regions.area() < r.area()) {
          for (unsigned j = 0; j < frame.regions.count; ++j) copy(frame.regions.rects[j]);
        } else if (r.area() < width * height / 2)
          copy(r);
        else {
          ctx->CopyResource(snapshot, current);
          measure.copied += 4 * width * height;
        }
      }
      const auto area = m.old_policy && delta && delta < video::motion_threshold_permille ? 1U : delta;
      const bool interaction = !m.old_policy && (pointer || pane_scroll || m.kind == Kind::Drag);
      auto action = cadence.select(d.start, area, need_idr, interaction);
      if (lan) patch.observe(frame);
      if (checking && action == Action::Send && !cadence.motion() &&
          reuse.same(damage, dev, ctx, snapshot, parallel)) {
        cadence.discard_duplicate();
        reuse.committed();
        continue;
      }
      const bool candidate = lan && delta && (action == Action::Send || action == Action::Coalesce) &&
                             patch.eligible(m.options);
      const auto limit = candidate ? vibe_server_desktop_patch_limit(net.srv, net.session) : 0;
      const bool prepared = limit && d.admits(Clock::now()) && patch.prepare(frame, v, m.options);
      if (trace && lan && (i <= 18 || i % 30 == 0))
        std::fprintf(stderr,
                     "step=%u delta=%u eligible=%u limit=%zu prepared=%u bytes=%zu moved=%u time=%u\n", i,
                     delta, candidate, limit, prepared, patch.bgra().size(), patch.moved(),
                     d.elapsed_us(Clock::now()));
      if (trace && lan && (i <= 18 || i % 30 == 0)) {
        VibeCAbrDecision abr {};
        (void)vibe_server_poll_abr_decision(net.srv, &abr);
        std::fprintf(stderr, "step%u state=%d loss=%u recommended=%u observed=%u key=%d prev_size=%zu\n", i,
                     abr.state, abr.loss_permille, abr.recommended_encoder_bitrate_kbps,
                     abr.observed_recv_rate_kbps, au.is_keyframe, au.annex_b_bytes.size());
      }
      if (prepared) {
        auto remaining =
            std::chrono::duration_cast<std::chrono::microseconds>(d.expires() - Clock::now()).count();
        const auto len = remaining <= 100
                             ? 0
                             : vibe_server_try_desktop_patch(
                                   net.srv, net.session, patch.base(), patch.geometry().data(),
                                   patch.bgra().data(), patch.bgra().size(), uint32_t(remaining - 100));
        if (len) {
          auto done = Clock::now();
          budget.observe_patch(d, done);
          measure.durations.push_back(d.elapsed_us(done));
          measure.bytes += len;
          ++measure.patches;
          reuse.committed();
          cadence.submitted_patch();
          bool received = false;
          while ((!skip_every || (i % skip_every)) && d.admits(Clock::now())) {
            uint32_t serial = 0;
            const auto rx = vibe_client_pop_desktop_patch(net.cli, patch.base(), net.buffer.data(),
                                                          net.buffer.size(), &serial);
            if (!rx) {
              vibe_client_wait_video(net.cli, 1);
              continue;
            }
            const bool on_time = d.admits(Clock::now());
            const auto matches = [&](const video::PatchRect &geometry, const auto &body) {
              return rx == 12 + body.size() &&
                !std::memcmp(net.buffer.data(), geometry.data(), 12) &&
                !std::memcmp(net.buffer.data() + 12, body.data(), body.size());
            };
            if (!matches(patch.geometry(), patch.bgra())) {
              // All updates since the last full frame use the same base.
              // A late reply must match a previously outstanding payload
              // byte for byte and never counts as a current delivery.
              const auto previous = std::find_if(missed.begin(), missed.end(), [&](const auto &entry) {
                return entry.base == patch.base() && matches(entry.geometry, entry.body);
              });
              if (previous == missed.end()) {
                std::fprintf(stderr, "mismatch step=%u base=%u rx=%zu wanted=%zu pending=%zu\n",
                             i, patch.base(), rx, 12 + patch.bgra().size(), missed.size());
                return 8;
              }
              missed.erase(missed.begin(), previous + 1);
              ++measure.delayed;
              continue;
            }
            received = true;
            missed.clear();
            if (on_time) {
              if (serial) (void)vibe_client_patch_presented(net.cli, patch.base(), serial);
              ++measure.patch_rx;
            } else ++measure.delayed;
            break;
          }
          if (!received) {
            if (missed.size() == 16) missed.erase(missed.begin());
            missed.push_back({patch.base(), patch.geometry(), patch.bgra()});
          }
          continue;
        }
      }
      if (action == Action::Coalesce || action == Action::Unchanged) continue;
      if (action == Action::Refresh) enc.request_idr();
      const auto before = Clock::now();
      if (!d.admits(before)) {
        budget.observe(d, before);
        ++measure.misses;
        continue;
      }
      if (action == Action::Send && cadence.motion() && budget.defer_delta(d, before)) continue;
      if (!enc.encode_bgra_frame(frame, au)) return 9;
      const auto done = Clock::now();
      ++measure.attempts;
      cadence.encoded(d.start, scene.meter.delta_us(), au.encode_dur_us);
      measure.durations.push_back(d.elapsed_us(done));
      need_idr = !budget.can_send_video(d, done, pacer.next_slot(d.fps));
      budget.observe_video(d, before, done, au.is_keyframe, !need_idr, cadence.motion());
      if (need_idr) {
        ++measure.misses;
        continue;
      }
      measure.keyframes += au.is_keyframe;
      measure.bytes += au.annex_b_bytes.size();
      ++measure.sent;
      cadence.submitted_video(d.start, action, au.annex_b_bytes.size(), au.is_keyframe);
      reuse.committed();
      if (lan) {
        const auto id = ++net.serial;
        if (vibe_server_send_video_frame_packetized(net.srv, 0, id,
                                                    au.is_keyframe ? VSP_VIDEO_FLAG_KEYFRAME : 0, 0,
                                                    au.annex_b_bytes.data(), au.annex_b_bytes.size()) < 1)
          return 10;
        uint32_t received = 0;
        for (int j = 0; j < 50 && received != id; ++j) {
          if (vibe_client_pop_video_frame(net.cli, nullptr, &received, nullptr, nullptr, net.buffer.data(),
                                          net.buffer.size()) <= 0)
            vibe_client_wait_video(net.cli, 1);
        }
        if (received != id) {
          std::fprintf(stderr, "missing id=%u received=%u i=%u key=%d size=%zu limit=%zu\n", id, received,
                       i, au.is_keyframe, au.annex_b_bytes.size(),
                       vibe_server_desktop_patch_limit(net.srv, net.session));
          return 11;
        }
        patch.commit_base(id);
        missed.clear();
      }
    }
    measure.finish(pass, m, samples, budget);
    return budget.metrics().peak_accepted_permille > 800 ? 12 : 0;
  }

  int fixture(Scene &scene, const char *path, unsigned codec) {
    auto &frame = scene.frame;
    auto &enc = scene.encoder;
    host_daemon::EncodedAccessUnit au;
    frame.experiments = xp::fixed_center | xp::fused_color;
    scene.context->CopyResource(scene.snapshot.Get(), scene.images[2].Get());
    if (!enc.configure(width, height, requested, rate, false, &frame, codec)) return 15;
    std::ofstream f(path, std::ios::binary);
    const auto number = [&](uint32_t n) { f.write(reinterpret_cast<const char *>(&n), 4); };
    for (auto n : {0x314c4456u, enc.configured_width(), enc.configured_height(), 0u, requested, 48u, 480u})
      number(n);
    for (unsigned i = 0; i < 528; ++i) {
      scene.context->CopyResource(scene.snapshot.Get(), scene.images[2 + i % 2].Get());
      if (!enc.encode_bgra_frame(frame, au) || (!i && !au.is_keyframe)) return 16;
      number(uint32_t(au.annex_b_bytes.size()));
      f.write(reinterpret_cast<const char *>(au.annex_b_bytes.data()), au.annex_b_bytes.size());
    }
    return f ? 0 : 17;
  }
} // namespace

int main(int argc, char **argv) {
  Scene scene;
  if (!scene.create(false)) return 77;
  if (argc > 2 && std::string_view(argv[1]) == "--fixture") return fixture(scene,argv[2],argc>3 ? unsigned(std::atoi(argv[3])) : 1U);
  unsigned n = argc > 1 ? std::clamp(std::atoi(argv[1]), 12, 1440) : 240;
  unsigned rounds = argc > 2 ? std::clamp(std::atoi(argv[2]), 1, 30) : 1;
  std::string filter = argc > 3 ? argv[3] : "";
  const auto mask = host_daemon::HostVideoEncoder::probe_hardware_codecs();
  std::array<uint32_t, 64 * 20> edits {};
  edits.fill(0xff00ad96);
  const D3D11_BOX changed {2812, 1860, 0, 2876, 1880, 1};
  scene.context->UpdateSubresource(scene.images[1].Get(), 0, &changed, edits.data(), 64 * 4, 0);
  const bool interactive = argc > 4 && std::string_view(argv[4]) == "--interaction";
  const auto kbps = interactive ? 100'000U : rate;
  std::vector<Mode> order;
  if (interactive) order.assign(interaction_modes.begin(), interaction_modes.end());
  else order.assign(modes.begin(), modes.end());
  std::mt19937 rng(618);
  std::puts("scene,pass,flags,codec,samples,seconds,encodes,video,idrs,patches,patch_rx,misses,repeats,"
            "delivered_fps,cap_fps,peak_permille,p50_us,p95_us,p99_us,codec_pct,graphics_pct,copy_pct,"
            "processing_pct,engine_us_per_encode,cpu_mcycles_per_tick,mbps,snapshot_mib,delayed_rx,saved_in_slot,deferred");
  for (unsigned pass = 0; pass < rounds; pass++) {
    if (rounds > 1) std::shuffle(order.begin(), order.end(), rng);
    for (auto mode : order) {
      if (!filter.empty() &&
          ("," + filter + ",").find("," + std::string(mode.name) + ",") == std::string::npos)
        continue;
      if (!(mask & (1u << (mode.codec - 1)))) continue;
      Loopback link;
      if (via_lan(mode.kind) && !link.open(mode.options, mode.codec, false, kbps))
        return 1;
      if (auto rc = run(scene, link, mode, n, pass, kbps)) {
        std::fprintf(stderr, "%s failed at %d\n", mode.name, rc);
        return rc;
      }
    }
  }
}
