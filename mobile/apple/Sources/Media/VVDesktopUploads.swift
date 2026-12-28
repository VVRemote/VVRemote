import Foundation
import Metal

/// Rust writes directly into shared Metal storage. One slot each for the GPU,
/// presentation queue, incoming update and receiver. If all are in use, leave
/// the latest cumulative update in Rust and keep checking for base pictures.
final class VVDesktopUploads {
    enum Unavailable: Error { case allocation }
    private let lock = NSLock()
    private var free = [MTLBuffer]()

    init(device: MTLDevice) throws {
        for _ in 0..<4 {
            guard let buffer = device.makeBuffer(length: VVDesktopPatch.capacity, options: .storageModeShared)
            else { throw Unavailable.allocation }
            free.append(buffer)
        }
    }

    func receive(base: UInt32, layout: VVDesktopLayout,
                 read: (UnsafeMutablePointer<UInt8>, Int, inout UInt32) -> Int) -> VVDesktopPacket? {
        guard let buffer = lock.withLock({ free.popLast() }) else { return nil }
        var serial: UInt32 = 0
        let bytes = buffer.contents().bindMemory(to: UInt8.self, capacity: VVDesktopPatch.capacity)
        let count = read(bytes, VVDesktopPatch.capacity, &serial)
        guard count > 0 else {
            recycle(buffer)
            return nil
        }
        return VVDesktopPacket(owner: self, buffer: buffer, count: count, base: base,
                               serial: serial, layout: layout)
    }

    fileprivate func recycle(_ buffer: MTLBuffer) {
        lock.withLock { free.append(buffer) }
    }
}

/// Keep this lease (not just its MTLBuffer) until the GPU finishes reading.
final class VVDesktopPacket {
    private let owner: VVDesktopUploads
    let buffer: MTLBuffer
    let count: Int
    let base: UInt32
    let serial: UInt32
    let layout: VVDesktopLayout

    fileprivate init(owner: VVDesktopUploads, buffer: MTLBuffer, count: Int, base: UInt32,
                     serial: UInt32, layout: VVDesktopLayout) {
        self.owner = owner
        self.buffer = buffer
        self.count = count
        self.base = base
        self.serial = serial
        self.layout = layout
    }

    deinit { owner.recycle(buffer) }

    // Parse only the surviving update, on the presentation queue.
    func descriptors() -> VVDesktopPatch? {
        guard count <= VVDesktopPatch.capacity else { return nil }
        let data = UnsafeRawBufferPointer(start: buffer.contents(), count: count)
        return VVDesktopPatch(data, serial: serial, layout: layout)
    }
}
