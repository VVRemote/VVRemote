import Metal

struct VVDesktopPipelines {
    enum Unavailable: Error {
        case device, commandQueue, function(String), textureCache(Int32)
    }

    let device: MTLDevice
    let video: MTLRenderPipelineState
    let pixels: MTLRenderPipelineState

    init() throws {
        guard let gpu = MTLCreateSystemDefaultDevice() else { throw Unavailable.device }
        let library = try gpu.makeLibrary(source: VVDesktopShaders.source, options: nil)
        func function(_ name: String) throws -> MTLFunction {
            guard let function = library.makeFunction(name: name) else { throw Unavailable.function(name) }
            return function
        }
        let vertex = try function("vvDesktopQuad")
        func pipeline(_ name: String) throws -> MTLRenderPipelineState {
            let descriptor = MTLRenderPipelineDescriptor()
            descriptor.label = name
            descriptor.vertexFunction = vertex
            descriptor.fragmentFunction = try function(name)
            descriptor.colorAttachments[0].pixelFormat = .bgra8Unorm
            return try gpu.makeRenderPipelineState(descriptor: descriptor)
        }
        device = gpu
        video = try pipeline("desktop")
        pixels = try pipeline("patch")
    }
}
