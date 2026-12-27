import CoreVideo
import Foundation
import Metal

/// Only the optional desktop paths use a second surface. The unmodified base is
/// sampled for every move, then all BGRA regions are drawn in descriptor order.
final class VVMetalDesktop {
    private struct Pipelines {
        let device: MTLDevice
        let video: MTLRenderPipelineState
        let pixels: MTLRenderPipelineState

        init?() {
            guard let device = MTLCreateSystemDefaultDevice(),
                  let library = try? device.makeLibrary(source: VVDesktopShaders.source, options: nil),
                  let vertex = library.makeFunction(name: "quad") else { return nil }
            func pipeline(_ name: String) -> MTLRenderPipelineState? {
                let descriptor = MTLRenderPipelineDescriptor()
                descriptor.vertexFunction = vertex
                descriptor.fragmentFunction = library.makeFunction(name: name)
                descriptor.colorAttachments[0].pixelFormat = .bgra8Unorm
                return try? device.makeRenderPipelineState(descriptor: descriptor)
            }
            guard let video = pipeline("desktop"), let pixels = pipeline("patch") else { return nil }
            self.device = device
            self.video = video
            self.pixels = pixels
        }
    }

    private static let compiled = Pipelines()
    private let pipelines: Pipelines
    private let commands: MTLCommandQueue
    private let cache: CVMetalTextureCache
    private var pool: CVPixelBufferPool?
    private var dimensions = SIMD2<Int>.zero
    private var axes: MTLBuffer?
    private var axisSize = SIMD2<Int>.zero

    init?() {
        var cache: CVMetalTextureCache?
        guard let pipelines = Self.compiled, let commands = pipelines.device.makeCommandQueue(),
              CVMetalTextureCacheCreate(nil, nil, pipelines.device, nil, &cache) == kCVReturnSuccess,
              let cache else { return nil }
        self.cache = cache
        self.commands = commands
        self.pipelines = pipelines
    }

    private func output(_ size: SIMD2<Int>) -> CVPixelBuffer? {
        if dimensions != size || pool == nil {
            let attrs: [CFString: Any] = [
                kCVPixelBufferWidthKey: size.x,
                kCVPixelBufferHeightKey: size.y,
                kCVPixelBufferPixelFormatTypeKey: kCVPixelFormatType_32BGRA,
                kCVPixelBufferIOSurfacePropertiesKey: [String: Any](),
                kCVPixelBufferMetalCompatibilityKey: true
            ]
            var created: CVPixelBufferPool?
            guard CVPixelBufferPoolCreate(nil, nil, attrs as CFDictionary, &created) == kCVReturnSuccess
            else { return nil }
            pool = created
            dimensions = size
            CVMetalTextureCacheFlush(cache, 0)
        }
        var result: CVPixelBuffer?
        let limits = [kCVPixelBufferPoolAllocationThresholdKey: 3] as CFDictionary
        guard let pool, CVPixelBufferPoolCreatePixelBufferWithAuxAttributes(
            nil, pool, limits, &result) == kCVReturnSuccess else { return nil }
        return result
    }

    private func texture(_ image: CVPixelBuffer, _ index: Int, _ format: MTLPixelFormat) -> CVMetalTexture? {
        let render = format == .bgra8Unorm
        let width = render ? CVPixelBufferGetWidth(image) : CVPixelBufferGetWidthOfPlane(image, index)
        let height = render ? CVPixelBufferGetHeight(image) : CVPixelBufferGetHeightOfPlane(image, index)
        let usage: MTLTextureUsage = render ? .renderTarget : .shaderRead
        let attrs = [kCVMetalTextureUsage: usage.rawValue] as CFDictionary
        var result: CVMetalTexture?
        guard CVMetalTextureCacheCreateTextureFromImage(
            nil, cache, image, attrs, format, width, height, index, &result
        ) == kCVReturnSuccess else { return nil }
        return result
    }

    private func lookupTable(_ size: SIMD2<Int>) -> MTLBuffer? {
        if size != axisSize || axes == nil {
            let values = VVDesktopLayout.inverse(size.x) + VVDesktopLayout.inverse(size.y)
            axes = values.withUnsafeBytes { raw in
                guard let start = raw.baseAddress else { return nil }
                return pipelines.device.makeBuffer(bytes: start, length: raw.count, options: .storageModeShared)
            }
            axisSize = size
        }
        return axes
    }

    /// Returns false before submitting if the input is incompatible or the budget is spent.
    /// A submitted command owns both surfaces and every CVMetalTexture through completion.
    func render(_ source: CVPixelBuffer, layout: VVDesktopLayout, patch: VVDesktopPatch?,
                deadline: VVDesktopDeadline, completion: @escaping (CVPixelBuffer?) -> Void) -> Bool {
        let format = CVPixelBufferGetPixelFormatType(source)
        let full = format == kCVPixelFormatType_420YpCbCr8BiPlanarFullRange
        let size = SIMD2(layout.width, layout.height)
        guard layout.valid, layout.centered == (patch == nil), deadline.admits(),
              full || format == kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
              CVPixelBufferGetPlaneCount(source) == 2, !VVVideoPresenter.carriesPQ(source),
              let y = texture(source, 0, .r8Unorm), let uv = texture(source, 1, .rg8Unorm),
              let luma = CVMetalTextureGetTexture(y), let chroma = CVMetalTextureGetTexture(uv),
              luma.width >= layout.codedWidth, luma.height >= layout.codedHeight,
              luma.width - layout.codedWidth < 128, luma.height - layout.codedHeight < 128,
              let result = output(size), let rgb = texture(result, 0, .bgra8Unorm),
              let target = CVMetalTextureGetTexture(rgb), let command = commands.makeCommandBuffer()
        else { return false }

        var pixels: MTLBuffer?
        if let patch, !patch.regions.isEmpty {
            pixels = patch.bytes.withUnsafeBytes { raw in
                guard let ptr = raw.baseAddress else { return nil }
                return pipelines.device.makeBuffer(bytes: ptr, length: raw.count, options: .storageModeShared)
            }
            guard pixels != nil else { return false }
        }
        let table = layout.centered ? lookupTable(size) : nil
        if layout.centered && table == nil { return false }

        for key in [kCVImageBufferColorPrimariesKey, kCVImageBufferTransferFunctionKey] {
            if let value = CVBufferCopyAttachment(source, key, nil) {
                CVBufferSetAttachment(result, key, value, .shouldPropagate)
            } else {
                CVBufferRemoveAttachment(result, key)
            }
        }
        let pass = MTLRenderPassDescriptor()
        pass.colorAttachments[0].texture = target
        pass.colorAttachments[0].loadAction = .dontCare
        pass.colorAttachments[0].storeAction = .store
        guard let encoder = command.makeRenderCommandEncoder(descriptor: pass) else { return false }
        let all = SIMD4<Float>(0, 0, 1, 1)
        func draw(_ destination: SIMD4<Float>, _ source: SIMD4<Float>) {
            var dst = destination, src = source
            encoder.setVertexBytes(&dst, length: 16, index: 0)
            encoder.setVertexBytes(&src, length: 16, index: 1)
            encoder.drawPrimitives(type: .triangleStrip, vertexStart: 0, vertexCount: 4)
        }

        let matrix = CVBufferCopyAttachment(source, kCVImageBufferYCbCrMatrixKey, nil)
        let is601 = matrix.map { CFEqual($0, kCVImageBufferYCbCrMatrix_ITU_R_601_4) } ?? false
        var canvas = SIMD4<Float>(Float(layout.codedWidth), Float(layout.codedHeight),
                                  layout.centered ? Float(layout.width) : 0, 0)
        var color = SIMD4<Float>(full ? 0 : 16.0 / 255, full ? 1 : 255.0 / 219,
                                 full ? 1 : 255.0 / 224, is601 ? 1 : 0)
        encoder.setRenderPipelineState(pipelines.video)
        encoder.setFragmentTexture(luma, index: 0)
        encoder.setFragmentTexture(chroma, index: 1)
        encoder.setFragmentBytes(&canvas, length: 16, index: 0)
        encoder.setFragmentBytes(&color, length: 16, index: 1)
        if let table { encoder.setFragmentBuffer(table, offset: 0, index: 2) }
        else {
            var unused: Float = 0
            encoder.setFragmentBytes(&unused, length: 4, index: 2)
        }
        draw(all, all)
        if let patch {
            for move in patch.moves { draw(move.destination, move.source) }
            if let pixels {
                encoder.setRenderPipelineState(pipelines.pixels)
                encoder.setFragmentBuffer(pixels, offset: 0, index: 0)
                for region in patch.regions {
                    var info = SIMD4<UInt32>(UInt32(region.width), UInt32(region.height),
                                             UInt32(region.offset / 4), 0)
                    encoder.setFragmentBytes(&info, length: 16, index: 1)
                    draw(region.bounds, all)
                }
            }
        }
        encoder.endEncoding()
        guard deadline.admits() else { return false }
        command.addCompletedHandler { buffer in
            withExtendedLifetime((source, y, uv, rgb)) {
                completion(buffer.status == .completed ? result : nil)
            }
        }
        command.commit()
        return true
    }
}
