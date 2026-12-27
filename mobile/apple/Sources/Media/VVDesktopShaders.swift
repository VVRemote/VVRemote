// Loaded and compiled once on the session worker before offering the optional SDR paths.
// The original VideoToolbox IOSurface remains read-only for the entire render pass.
enum VVDesktopShaders {
    static let source = """
    #include <metal_stdlib>
    using namespace metal;
    struct Vertex { float4 position [[position]]; float2 uv; };

    vertex Vertex vvDesktopQuad(uint v [[vertex_id]],
                       constant float4 &dst [[buffer(0)]],
                       constant float4 &src [[buffer(1)]]) {
        float2 corner = float2(v & 1u, v >> 1u);
        float2 p = mix(dst.xy, dst.zw, corner);
        return {float4(p * float2(2,-2) + float2(-1,1), 0, 1), mix(src.xy, src.zw, corner)};
    }

    // The lookup values are coded pixel centers. Clamp against the active picture,
    // never a decoder's padded right or bottom edge.
    fragment float4 desktop(Vertex in [[stage_in]], texture2d<float> luma [[texture(0)]],
                            texture2d<float> chroma [[texture(1)]],
                            constant float4 &canvas [[buffer(0)]],
                            constant float4 &color [[buffer(1)]],
                            const device float *axis [[buffer(2)]]) {
        constexpr sampler linearSampler(coord::normalized, address::clamp_to_edge, filter::linear);
        float2 coded = in.uv * canvas.xy;
        if (canvas.z > 0) {
            coded = float2(axis[uint(in.position.x)], axis[uint(canvas.z) + uint(in.position.y)]);
        }
        float2 size = float2(luma.get_width(), luma.get_height());
        float2 yPos = clamp(coded, float2(.5), canvas.xy - .5) / size;
        float2 uvPos = clamp(coded, float2(1), canvas.xy - 1) / size;
        float y = (luma.sample(linearSampler, yPos).r - color.x) * color.y;
        float2 c = (chroma.sample(linearSampler, uvPos).rg - 128.0 / 255.0) * color.z;
        float3 rgb = (color.w > 0)
            ? float3(y + 1.402*c.y, y - .344136*c.x - .714136*c.y, y + 1.772*c.x)
            : float3(y + 1.5748*c.y, y - .187324*c.x - .468124*c.y, y + 1.8556*c.x);
        return float4(rgb, 1);
    }

    fragment float4 patch(Vertex in [[stage_in]], const device uchar4 *pixels [[buffer(0)]],
                          constant uint4 &region [[buffer(1)]]) {
        uint2 p = min(uint2(saturate(in.uv) * float2(region.xy)), region.xy - 1u);
        uchar4 bgra = pixels[region.z + p.y * region.x + p.x];
        return float4(float3(bgra.bgr) / 255.0, 1);
    }
    """
}
