#include "stage_metal_math.h"
#include "stage_video_projection.h"

#include <array>
#include <cmath>
#include <cstdio>

#define CHECK(cond) do { if (!(cond)) { std::fprintf(stderr, "FAIL: %s\n", #cond); return 1; } } while(false)

int main() {
  using namespace vibe::stage;
  const auto near = [](float a, float b) { return std::abs(a-b) < 0.0001f; };
  for (const bool full : {false,true}) {
    for (const auto space : {metal::ColorSpace::Bt601, metal::ColorSpace::Bt709, metal::ColorSpace::Bt2020}) {
      // 8-bit biplanar ('420v' / '420f')
      const auto m8 = metal::colors(space, full, false);
      CHECK(near((float(full ? 0 : 16)/255-m8.y_offset)*m8.y,0));
      CHECK(near((float(full ? 255 : 235)/255-m8.y_offset)*m8.y,1));
      CHECK(near(m8.c_offset*255,128));
      const float kr = space == metal::ColorSpace::Bt2020 ? .2627f
                                                          : (space == metal::ColorSpace::Bt709 ? .2126f : .299f);
      const float kb = space == metal::ColorSpace::Bt2020 ? .0593f
                                                          : (space == metal::ColorSpace::Bt709 ? .0722f : .114f);
      const float u8 = -kr/(2*(1-kb)) * (full ? 1.f : 224.f/255);
      const float v8 = .5f * (full ? 1.f : 224.f/255);
      CHECK(near(kr + v8*m8.red_v,1));
      CHECK(near(kr + v8*m8.green_v + u8*m8.green_u,0));
      CHECK(near(kr + u8*m8.blue_u,0));

      // 10-bit MSB-aligned P010 ('x420' / 'xf20': S << 6 in R16Unorm / RG16Unorm)
      const auto m10 = metal::colors(space, full, true);
      const float y_black = float((full ? 0 : 64) << 6) / 65535.f;
      const float y_white = float((full ? 1023 : 940) << 6) / 65535.f;
      const float c_neutral = float(512 << 6) / 65535.f;
      CHECK(near((y_black - m10.y_offset) * m10.y, 0.f));
      CHECK(near((y_white - m10.y_offset) * m10.y, 1.f));
      CHECK(near(c_neutral - m10.c_offset, 0.f));
      const float c_span = full ? (65472.f / 65535.f) : (57344.f / 65535.f);
      const float u10 = -kr / (2.f * (1.f - kb)) * c_span;
      const float v10 = .5f * c_span;
      CHECK(near(kr + v10 * m10.red_v, 1.f));
      CHECK(near(kr + v10 * m10.green_v + u10 * m10.green_u, 0.f));
      CHECK(near(kr + u10 * m10.blue_u, 0.f));
    }
  }

  uint32_t w=0, h=0;
  CHECK(metal::stream_size(3456,2234,w,h) && w==3456 && h==2234);
  CHECK(metal::stream_size(5120,2880,w,h) && w==4096 && h==2304);
  CHECK(metal::stream_size(2880,5120,w,h) && w==2304 && h==4096);
  CHECK(!metal::stream_size(1,4320,w,h) && w==2304 && h==4096);

  // Both renderers use these triangles and an identical central 1:1 span.
  using Vertex = std::array<float,4>;
  std::vector<Vertex> points;
  std::vector<uint16_t> indices;
  std::vector<int> sdl_indices;
  const auto vertex = [](InversePoint x, InversePoint y) {
    return Vertex{x.position,y.position,x.texel,y.texel};
  };
  for (const auto logical : {1920U,3200U,3840U,4096U}) {
    const auto line = inverse_grid_axis(logical);
    for (unsigned i=1; i<line.size(); ++i) {
      CHECK(line[i].position > line[i-1].position && line[i].texel > line[i-1].texel);
      CHECK(near(line[i].position + line[line.size()-1-i].position, 1.f));
    }
    const auto left=line[inverse_segments], right=line[inverse_segments+1];
    const auto coded=vibe::video::FixedAxis{logical}.coded();
    CHECK(std::abs((right.position-left.position)*logical-(right.texel-left.texel)*coded)<.001f);
    build_inverse_grid(logical,2136,points,indices,vertex);
    build_inverse_grid(logical,2136,points,sdl_indices,vertex);
    CHECK(points.size()==inverse_points*inverse_points);
    CHECK(indices.size()==6*(inverse_points-1)*(inverse_points-1));
    CHECK(std::equal(indices.begin(),indices.end(),sdl_indices.begin(),sdl_indices.end()));
    CHECK(*std::max_element(indices.begin(),indices.end()) < points.size());
    for (float value : points.front()) CHECK(near(value,0));
    for (float value : points.back()) CHECK(near(value,1));
  }
}
