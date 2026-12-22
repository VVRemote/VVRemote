cbuffer Box : register(b0) { int2 lo; int2 hi; };
Texture2D<float4> now : register(t0);
Texture2D<float4> last : register(t1);
RWBuffer<uint> result : register(u0);

int2 shift(uint id) {
  int d = (1 + int(id >> 2)) * ((id & 2) ? -1 : 1);
  return (id & 1) ? int2(d, 0) : int2(0, d);
}

// Four directions, one to 32 pixels. Skip translations whose newly
// exposed edge alone would exceed the negotiated raw payload cap.
[numthreads(64, 1, 1)]
void search(uint3 tid : SV_DispatchThreadID) {
  uint id = tid.x;
  int2 d = shift(id);
  int2 span = hi - lo;
  int2 overlap = span - abs(d);
  if (any(overlap < 8) || abs(d.x)*span.y + abs(d.y)*span.x > 65526) return;
  int2 start = lo + max(-d, 0);
  uint changed = 0;
  [loop] for (uint i = 0; i < 128; ++i) {
    uint2 uv = uint2(379*i + 41, 683*i + 97) & 1023u;
    int2 p = start + int2((uv * uint2(overlap)) >> 10);
    float3 current = now.Load(int3(p,0)).rgb;
    if (any(current != last.Load(int3(p + d,0)).rgb)) return;
    changed += any(current != last.Load(int3(p,0)).rgb) ? 1u : 0u;
  }
  // Prefer shorter displacements on repeating backgrounds.
  if (changed >= 2) InterlockedMax(result[0], (changed << 8) | (128u - id));
}

groupshared uint failed;
[numthreads(16, 16, 1)]
void verify(uint3 tid : SV_DispatchThreadID, uint lane : SV_GroupIndex) {
  uint candidate = result[0] & 255u;
  if (lane == 0) failed = 0;
  GroupMemoryBarrierWithGroupSync();
  if (candidate) {
    int2 p = lo + int2(tid.xy);
    int2 q = p + shift(128u - candidate);
    if (all(p < hi) && all(q >= lo) && all(q < hi) &&
        any(now.Load(int3(p,0)).rgb != last.Load(int3(q,0)).rgb)) InterlockedOr(failed,1);
  }
  GroupMemoryBarrierWithGroupSync();
  if (lane == 0 && candidate && !failed) InterlockedAdd(result[1], 1u);
}
