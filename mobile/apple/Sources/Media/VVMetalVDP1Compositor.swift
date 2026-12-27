import CoreVideo
import Foundation
import Metal
import QuartzCore
import UIKit
import simd

/// Metal VDP1 compositor for SDR desktop frames. Composites decoded `CVPixelBuffer`
/// base frames with VDP1 `BGRA` patch rects and move-rect blits on a `CAMetalLayer`,
/// acknowledging presentation via `vv_patch_presented`, while yielding to
/// `AVSampleBufferDisplayLayer` for HDR10/EDR and Picture-in-Picture playback.
final class VVMetalVDP1Compositor {
    static var isSupported: Bool { MTLCreateSystemDefaultDevice() != nil }

    private struct Vertex {
        var position: SIMD4<Float>
        var texCoord: SIMD2<Float>
    }

    private struct YUVParams {
        var matrix: simd_float3x3
        var offsets: SIMD3<Float>
        var pad: Float = 0
    }

    private static let shaderSource = """
    #include <metal_stdlib>
    using namespace metal;
    struct VertexIn { float4 position; float2 texCoord; };
    struct VertexOut { float4 position [[position]]; float2 texCoord; };
    struct YUVParams { float3x3 matrix; float3 offsets; float pad; };

    vertex VertexOut vs_vdp1_quad(const device VertexIn *verts [[buffer(0)]], uint vid [[vertex_id]]) {
        VertexOut out;
        out.position = verts[vid].position;
        out.texCoord = verts[vid].texCoord;
        return out;
    }

    fragment float4 fs_vdp1_nv12(VertexOut in [[stage_in]],
                                 texture2d<float> yTex [[texture(0)]],
                                 texture2d<float> uvTex [[texture(1)]],
                                 constant YUVParams &p [[buffer(0)]]) {
        constexpr sampler s(filter::linear, address::clamp_to_edge);
        float y = yTex.sample(s, in.texCoord).r;
        float2 uv = uvTex.sample(s, in.texCoord).rg;
        float3 rgb = saturate(p.matrix * (float3(y, uv.x, uv.y) - p.offsets));
        return float4(rgb, 1.0);
    }

    fragment float4 fs_vdp1_bgra(VertexOut in [[stage_in]],
                                 texture2d<float> tex [[texture(0)]]) {
        constexpr sampler s(filter::linear, address::clamp_to_edge);
        return float4(tex.sample(s, in.texCoord).rgb, 1.0);
    }
    """

    let layer: CAMetalLayer
    private let device: MTLDevice
    private let commandQueue: MTLCommandQueue
    private let nv12Pipeline: MTLRenderPipelineState
    private let bgraPipeline: MTLRenderPipelineState
    private let textureCache: CVMetalTextureCache
    private let inflight = DispatchSemaphore(value: 2)
    private let stateLock = NSLock()
    private var visible = false

    init?() {
        guard let device = MTLCreateSystemDefaultDevice(),
              let commandQueue = device.makeCommandQueue() else { return nil }
        var cache: CVMetalTextureCache?
        guard CVMetalTextureCacheCreate(nil, nil, device, nil, &cache) == kCVReturnSuccess,
              let textureCache = cache else { return nil }
        guard let library = try? device.makeLibrary(source: Self.shaderSource, options: nil),
              let vs = library.makeFunction(name: "vs_vdp1_quad"),
              let fsNV12 = library.makeFunction(name: "fs_vdp1_nv12"),
              let fsBGRA = library.makeFunction(name: "fs_vdp1_bgra") else { return nil }

        let desc = MTLRenderPipelineDescriptor()
        desc.vertexFunction = vs
        desc.fragmentFunction = fsNV12
        desc.colorAttachments[0].pixelFormat = .bgra8Unorm
        guard let nv12Pipeline = try? device.makeRenderPipelineState(descriptor: desc) else { return nil }

        desc.fragmentFunction = fsBGRA
        guard let bgraPipeline = try? device.makeRenderPipelineState(descriptor: desc) else { return nil }

        let metalLayer = CAMetalLayer()
        metalLayer.device = device
        metalLayer.pixelFormat = .bgra8Unorm
        metalLayer.framebufferOnly = true
        metalLayer.maximumDrawableCount = 3
        metalLayer.isOpaque = true
        metalLayer.isHidden = true
        if let srgb = CGColorSpace(name: CGColorSpace.sRGB) {
            metalLayer.colorspace = srgb
        }

        self.device = device
        self.commandQueue = commandQueue
        self.nv12Pipeline = nv12Pipeline
        self.bgraPipeline = bgraPipeline
        self.textureCache = textureCache
        self.layer = metalLayer
    }

    func setOverlayVisible(_ show: Bool) {
        let changed = stateLock.withLock { () -> Bool in
            guard visible != show else { return false }
            visible = show
            return true
        }
        guard changed else { return }
        DispatchQueue.main.async { [layer] in
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            layer.isHidden = !show
            CATransaction.commit()
        }
    }

    func composite(pixelBuffer: CVPixelBuffer, patch: VVDesktopPatch,
                   stretch: Bool, onPresented: @escaping () -> Void) -> Bool {
        guard CVPixelBufferGetPlaneCount(pixelBuffer) == 2 else { return false }
        let format = CVPixelBufferGetPixelFormatType(pixelBuffer)
        let fullRange: Bool
        switch format {
        case kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange: fullRange = false
        case kCVPixelFormatType_420YpCbCr8BiPlanarFullRange: fullRange = true
        default: return false
        }
        guard inflight.wait(timeout: .now()) == .success else { return false }
        var released = false
        func releaseSlot() {
            if !released {
                released = true
                inflight.signal()
            }
        }

        guard let yCV = makePlaneTexture(pixelBuffer, plane: 0, format: .r8Unorm),
              let uvCV = makePlaneTexture(pixelBuffer, plane: 1, format: .rg8Unorm),
              let yTex = CVMetalTextureGetTexture(yCV),
              let uvTex = CVMetalTextureGetTexture(uvCV) else {
            releaseSlot()
            return false
        }

        var patchTextures: [(VVDesktopPatch.Rect, MTLTexture)] = []
        patchTextures.reserveCapacity(patch.rects.count)
        for rect in patch.rects {
            guard let tex = uploadBGRA(patch.payload, rect: rect) else {
                releaseSlot()
                return false
            }
            patchTextures.append((rect, tex))
        }

        let drawableSize = layer.drawableSize
        guard drawableSize.width >= 2, drawableSize.height >= 2,
              let drawable = layer.nextDrawable(),
              let command = commandQueue.makeCommandBuffer() else {
            releaseSlot()
            return false
        }

        let pass = MTLRenderPassDescriptor()
        pass.colorAttachments[0].texture = drawable.texture
        pass.colorAttachments[0].loadAction = .clear
        pass.colorAttachments[0].storeAction = .store
        pass.colorAttachments[0].clearColor = MTLClearColor(red: 0, green: 0, blue: 0, alpha: 1)

        guard let encoder = command.makeRenderCommandEncoder(descriptor: pass) else {
            releaseSlot()
            return false
        }

        let frameW = Double(CVPixelBufferGetWidth(pixelBuffer))
        let frameH = Double(CVPixelBufferGetHeight(pixelBuffer))
        let dstW = Double(drawable.texture.width)
        let dstH = Double(drawable.texture.height)
        let vp = computeViewport(frameW: frameW, frameH: frameH, dstW: dstW, dstH: dstH, stretch: stretch)
        encoder.setViewport(vp)

        var yuv = makeYUVParams(fullRange: fullRange)
        let uMax = Float(frameW) / Float(max(1, yTex.width))
        let vMax = Float(frameH) / Float(max(1, yTex.height))

        encoder.setRenderPipelineState(nv12Pipeline)
        encoder.setFragmentTexture(yTex, index: 0)
        encoder.setFragmentTexture(uvTex, index: 1)
        encoder.setFragmentBytes(&yuv, length: MemoryLayout<YUVParams>.stride, index: 0)

        // Base decoded frame
        drawQuad(encoder, l: -1, t: 1, r: 1, b: -1, u0: 0, v0: 0, u1: uMax, v1: vMax)

        // Move-rect blits sampled from the original base frame (safe for overlapping moves)
        for move in patch.moves {
            let l = 2.0 * Float(move.dstLeft) / 65535.0 - 1.0
            let t = 1.0 - 2.0 * Float(move.dstTop) / 65535.0
            let r = 2.0 * Float(move.dstRight) / 65535.0 - 1.0
            let b = 1.0 - 2.0 * Float(move.dstBottom) / 65535.0
            let su0 = uMax * Float(move.srcLeft) / 65535.0
            let sv0 = vMax * Float(move.srcTop) / 65535.0
            let su1 = uMax * Float(move.srcRight) / 65535.0
            let sv1 = vMax * Float(move.srcBottom) / 65535.0
            drawQuad(encoder, l: l, t: t, r: r, b: b, u0: su0, v0: sv0, u1: su1, v1: sv1)
        }

        // BGRA dirty-rect overlays
        if !patchTextures.isEmpty {
            encoder.setRenderPipelineState(bgraPipeline)
            for (rect, tex) in patchTextures {
                let l = 2.0 * Float(rect.left) / 65535.0 - 1.0
                let t = 1.0 - 2.0 * Float(rect.top) / 65535.0
                let r = 2.0 * Float(rect.right) / 65535.0 - 1.0
                let b = 1.0 - 2.0 * Float(rect.bottom) / 65535.0
                encoder.setFragmentTexture(tex, index: 0)
                drawQuad(encoder, l: l, t: t, r: r, b: b, u0: 0, v0: 0, u1: 1, v1: 1)
            }
        }

        encoder.endEncoding()
        let retainedY = yCV
        let retainedUV = uvCV
        let retainedBuffer = pixelBuffer
        command.addCompletedHandler { [inflight] _ in
            _ = retainedY
            _ = retainedUV
            _ = retainedBuffer
            inflight.signal()
        }
        released = true
        command.present(drawable)
        command.commit()
        setOverlayVisible(true)
        onPresented()
        return true
    }

    private func makePlaneTexture(_ pixelBuffer: CVPixelBuffer, plane: Int,
                                  format: MTLPixelFormat) -> CVMetalTexture? {
        var texture: CVMetalTexture?
        let status = CVMetalTextureCacheCreateTextureFromImage(
            nil, textureCache, pixelBuffer, nil, format,
            CVPixelBufferGetWidthOfPlane(pixelBuffer, plane),
            CVPixelBufferGetHeightOfPlane(pixelBuffer, plane),
            plane, &texture
        )
        return status == kCVReturnSuccess ? texture : nil
    }

    private func uploadBGRA(_ payload: Data, rect: VVDesktopPatch.Rect) -> MTLTexture? {
        let desc = MTLTextureDescriptor.texture2DDescriptor(
            pixelFormat: .bgra8Unorm, width: rect.width, height: rect.height, mipmapped: false)
        desc.storageMode = .shared
        desc.usage = .shaderRead
        guard let texture = device.makeTexture(descriptor: desc) else { return nil }
        payload.withUnsafeBytes { raw in
            guard let base = raw.baseAddress else { return }
            texture.replace(
                region: MTLRegionMake2D(0, 0, rect.width, rect.height),
                mipmapLevel: 0,
                withBytes: base.advanced(by: rect.pixelOffset),
                bytesPerRow: rect.width * 4
            )
        }
        return texture
    }

    private func drawQuad(_ encoder: MTLRenderCommandEncoder,
                          l: Float, t: Float, r: Float, b: Float,
                          u0: Float, v0: Float, u1: Float, v1: Float) {
        var verts = [
            Vertex(position: SIMD4(l, t, 0, 1), texCoord: SIMD2(u0, v0)),
            Vertex(position: SIMD4(l, b, 0, 1), texCoord: SIMD2(u0, v1)),
            Vertex(position: SIMD4(r, t, 0, 1), texCoord: SIMD2(u1, v0)),
            Vertex(position: SIMD4(r, b, 0, 1), texCoord: SIMD2(u1, v1))
        ]
        encoder.setVertexBytes(&verts, length: MemoryLayout<Vertex>.stride * verts.count, index: 0)
        encoder.drawPrimitives(type: .triangleStrip, vertexStart: 0, vertexCount: 4)
    }

    private func computeViewport(frameW: Double, frameH: Double, dstW: Double, dstH: Double,
                                 stretch: Bool) -> MTLViewport {
        if stretch || frameW <= 0 || frameH <= 0 {
            return MTLViewport(originX: 0, originY: 0, width: dstW, height: dstH, znear: 0, zfar: 1)
        }
        let scale = min(dstW / frameW, dstH / frameH)
        let w = frameW * scale
        let h = frameH * scale
        return MTLViewport(originX: (dstW - w) * 0.5, originY: (dstH - h) * 0.5,
                           width: w, height: h, znear: 0, zfar: 1)
    }

    private func makeYUVParams(fullRange: Bool) -> YUVParams {
        if fullRange {
            // BT.709 full range
            let m = simd_float3x3(columns: (
                SIMD3<Float>(1.0, 1.0, 1.0),
                SIMD3<Float>(0.0, -0.187324, 1.8556),
                SIMD3<Float>(1.5748, -0.468124, 0.0)
            ))
            return YUVParams(matrix: m, offsets: SIMD3<Float>(0.0, 0.5, 0.5))
        } else {
            // BT.709 video range
            let m = simd_float3x3(columns: (
                SIMD3<Float>(1.164384, 1.164384, 1.164384),
                SIMD3<Float>(0.0, -0.213249, 2.112402),
                SIMD3<Float>(1.792741, -0.532909, 0.0)
            ))
            return YUVParams(matrix: m, offsets: SIMD3<Float>(16.0 / 255.0, 0.5, 0.5))
        }
    }
}
