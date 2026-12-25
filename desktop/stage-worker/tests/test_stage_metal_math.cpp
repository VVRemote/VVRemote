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
    for (const bool bt709 : {false,true}) {
      const auto m = metal::colors(bt709, full);
      CHECK(near((float(full ? 0 : 16)/255-m.y_offset)*m.y,0));
      CHECK(near((float(full ? 255 : 235)/255-m.y_offset)*m.y,1));
      CHECK(near(m.c_offset*255,128));
      const float kr = bt709 ? .2126f : .299f;
      const float kb = bt709 ? .0722f : .114f;
      const float u = -kr/(2*(1-kb)) * (full ? 1.f : 224.f/255);
      const float v = .5f * (full ? 1.f : 224.f/255);
      CHECK(near(kr + v*m.red_v,1));
      CHECK(near(kr + v*m.green_v + u*m.green_u,0));
      CHECK(near(kr + u*m.blue_u,0));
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
