import AVFoundation
import CoreVideo
import Metal
import XCTest
@testable import VVRemote

final class VVDesktopPatchTests: XCTestCase {
    private func layout(_ flags: UInt64, width: UInt64 = 64, height: UInt64 = 64) -> VVDesktopLayout {
        VVDesktopLayout(plan: flags | (width << 16) | (height << 32), fpsX100: 12_000)
    }

    private func words(_ fields: [UInt16]) -> [UInt8] {
        fields.flatMap { [UInt8(truncatingIfNeeded: $0), UInt8($0 >> 8)] }
    }

    private func parse(_ bytes: [UInt8], flags: UInt64 = 0x68, serial: UInt32 = 1) -> VVDesktopPatch? {
        bytes.withUnsafeBytes { VVDesktopPatch($0, serial: serial, layout: layout(flags)) }
    }

    private func packet(_ bytes: [UInt8], in uploads: VVDesktopUploads,
                        serial: UInt32 = 1) -> VVDesktopPacket? {
        uploads.receive(base: 42, layout: layout(0x68)) { pointer, size, id in
            guard bytes.count <= size else { return 0 }
            id = serial
            bytes.withUnsafeBufferPointer { data in
                if let start = data.baseAddress { pointer.update(from: start, count: data.count) }
            }
            return bytes.count
        }
    }

    private func swapBytes() -> [UInt8] {
        // Swap halves, then paint the upper-left quadrant with one BGRA pixel.
        var bytes = words([0, 1, 2, 0, 48, 0, 1, 1, 0, 0, 32768, 32768])
        bytes += words([0, 0, 32768, 65535, 32768, 0, 65535, 65535])
        bytes += words([32768, 0, 65535, 65535, 0, 0, 32768, 65535])
        return bytes + [17, 39, 211, 255]
    }

    func testStandalonePatchAndBatchBounds() throws {
        let rect = words([1, 1, 0, 0, 65535, 65535])
        let pixel: [UInt8] = [7, 8, 9, 255]
        let single = try XCTUnwrap(parse(rect + pixel, flags: 0, serial: 0))
        XCTAssertEqual(single.regions.first?.offset, 12)
        XCTAssertTrue(single.moves.isEmpty)
        XCTAssertNil(parse(rect + pixel, flags: 0, serial: 1))
        XCTAssertNil(parse(rect + pixel, flags: 128, serial: 0))
        XCTAssertNil(parse(rect + pixel + pixel))
        XCTAssertNil(parse(words([1, 1, 65535, 1, 0, 1]) + pixel))
        XCTAssertNil(parse(words([4097, 1, 0, 0, 65535, 65535]) + Array(repeating: 0, count: 4097 * 4)))
        let batch = words([0, 2, 0, 1, 32, 0]) + rect + rect + pixel + pixel
        let update = try XCTUnwrap(parse(batch))
        XCTAssertEqual(update.regions.map(\.offset), [36, 40])
        XCTAssertNil(parse(batch, flags: 8, serial: 0)) // Refine not negotiated.
        XCTAssertNil(parse(batch, flags: 64)) // Multiple rectangles not negotiated.
        for end in 0..<batch.count { XCTAssertNil(parse(Array(batch.prefix(end)))) }
        XCTAssertNil(parse(words([0, 1, 0, 2, 16, 0]) + rect + pixel))
        XCTAssertNil(parse(words([0, 0, 0, 0, 0, 0])))
    }

    func testMoveValidation() throws {
        var data = swapBytes()
        let update = try XCTUnwrap(parse(data))
        XCTAssertEqual(update.moves.count, 2)
        XCTAssertEqual(update.regions.first?.offset, 56)
        XCTAssertNil(parse(data, flags: 8, serial: 0))
        data[6] = 1
        XCTAssertNil(parse(data)) // Refinement may never include a move.
        data = swapBytes()
        data[45] = 127
        XCTAssertNil(parse(data)) // Source and target differ by more than one normalized unit.
        data = swapBytes()
        let firstMove = Array(data[24..<40])
        data.replaceSubrange(40..<56, with: firstMove)
        XCTAssertNil(parse(data)) // Overlapping destinations.
    }

    func testSharedUploadsNeverOverwriteLivePacketsAndRecycleAfterRelease() throws {
        guard let device = MTLCreateSystemDefaultDevice() else { throw XCTSkip("No Metal device") }
        let uploads = try VVDesktopUploads(device: device)
        var packets = [VVDesktopPacket]()
        for id in UInt32(1)...4 {
            var data = swapBytes()
            data[data.count - 4] = UInt8(id)
            packets.append(try XCTUnwrap(packet(data, in: uploads, serial: id)))
        }
        XCTAssertNil(uploads.receive(base: 42, layout: layout(0x68)) { _, _, _ in
            XCTFail("Pool exhaustion must leave the latest patch in Rust")
            return 0
        })
        for live in packets {
            let offset = try XCTUnwrap(live.descriptors()?.regions.first?.offset)
            XCTAssertEqual(live.buffer.contents().load(fromByteOffset: offset, as: UInt8.self), UInt8(live.serial))
        }
        let released = packets[0].buffer
        packets.removeFirst()
        XCTAssertNil(packet([], in: uploads))
        let next = try XCTUnwrap(packet(swapBytes(), in: uploads, serial: 5))
        XCTAssertTrue(next.buffer === released)
        XCTAssertEqual(next.base, 42)
        XCTAssertEqual(next.serial, 5)
        XCTAssertNil(packet(swapBytes(), in: uploads))
        withExtendedLifetime((packets, next)) {}
    }

    @MainActor func testCongestedPresenterCoalescesWithoutBlockingVTOrReader() throws {
        guard MTLCreateSystemDefaultDevice() != nil else { throw XCTSkip("No Metal device") }
        let queue = DispatchQueue(label: "VVRemote.tests.blocked-renderer")
        let layer = AVSampleBufferDisplayLayer()
        let presenter = VVVideoPresenter(renderer: layer.sampleBufferRenderer, queue: queue)
        defer { presenter.stop() }
        let uploads = try XCTUnwrap(presenter.prepareDesktop())
        let image = try stripes(width: 64, height: 64)
        presenter.setPaused(true)
        queue.sync {}
        let release = DispatchSemaphore(value: 0)
        queue.async {
            XCTAssertEqual(release.wait(timeout: .now() + 2), .success,
                           "VT and the reader must not wait for the presenter")
        }
        var discarded = [UInt32]()
        weak var latest: VVDesktopPacket?
        do {
            defer { release.signal() }
            for id in UInt32(1)...64 {
                guard let patch = packet(swapBytes(), in: uploads, serial: id) else {
                    XCTFail("Queued updates retained every upload slot")
                    return
                }
                latest = patch
                // A cumulative patch can beat its matching VT output.
                presenter.offer(patch, ticket: UInt64(id)) { XCTFail("No submission while paused") }
                presenter.show(image, pts: .zero, frameID: 42, serial: UInt64(id), layout: layout(0x68)) {
                    _, phase in
                    if case .discarded = phase { discarded.append(id) }
                }
            }
            if let stale = packet(swapBytes(), in: uploads, serial: 63) {
                presenter.offer(stale, ticket: 64) { XCTFail("Older patch superseded the latest one") }
            }
        }
        queue.sync {}
        XCTAssertEqual(discarded, Array(UInt32(1)...63))
        XCTAssertEqual(latest?.serial, 64)
        presenter.resetForReconnect(through: 64)
        XCTAssertEqual(discarded, Array(UInt32(1)...64))
        XCTAssertNil(latest)
        weak var retired: VVDesktopPacket?
        if let late = packet(swapBytes(), in: uploads, serial: 65) {
            retired = late
            presenter.offer(late, ticket: 64) { XCTFail("Receipt crossed a reconnect") }
        }
        queue.sync {}
        XCTAssertNil(retired)
    }

    func testCompressedEdgeStripHasItsOwnBound() throws {
        let move = words([0, 0, 32768, 65535, 32768, 0, 65535, 65535])
        let area = words([256, 192, 0, 0, 32768, 65535])
        let bytes = Array(repeating: UInt8(7), count: 256 * 192 * 4)
        let batch = words([0, 1, 1, 0, 28, 3]) + area + move + bytes
        XCTAssertNotNil(parse(batch, flags: 32, serial: 0))
        XCTAssertNil(parse(words([0, 1, 0, 0, 12, 3]) + area + bytes))
        XCTAssertNil(parse(Array(repeating: 0, count: VVDesktopPatch.capacity + 4)))
    }

    func testSerialHalfRangeAndBudgetAdmission() {
        XCTAssertTrue(VVDesktopPatch.isNewer(1, than: .max))
        XCTAssertFalse(VVDesktopPatch.isNewer(.max, than: 1))
        XCTAssertFalse(VVDesktopPatch.isNewer(12, than: 12))
        XCTAssertFalse(VVDesktopPatch.isNewer(0x8000_0000, than: 0))
        for fps in [60, 90, 120, 144, 240] {
            let deadline = VVDesktopDeadline(fpsX100: fps * 100, start: 91)
            let last = UInt64(800_000 / fps) * 1_000 + 91
            XCTAssertTrue(deadline.admits(last))
            XCTAssertFalse(deadline.admits(last + 1))
        }
        XCTAssertEqual(VVDesktopDeadline(fpsX100: 5_994).limit, 13_346_000)
    }

    func testReceiptRequiresLatestUpdateOfSameMediaGeneration() throws {
        var base = VVDesktopBase()
        XCTAssertNil(base.expect(serial: 1))
        base.replace(with: 42)
        XCTAssertNil(base.expect(serial: 0))
        let earlier = try XCTUnwrap(base.expect(serial: 1))
        let last = try XCTUnwrap(base.expect(serial: 2))
        XCTAssertFalse(base.consume(earlier))
        base.replace(with: 42)
        let current = try XCTUnwrap(base.expect(serial: 2))
        XCTAssertFalse(base.consume(last))
        XCTAssertTrue(base.consume(current))
        XCTAssertFalse(base.consume(current))
        let late = try XCTUnwrap(base.expect(serial: 3))
        base.replace()
        XCTAssertFalse(base.consume(late))
    }

    func testFixedCenterMatchesHostCubicAtEveryPixel() {
        XCTAssertFalse(layout(128, width: 800, height: 600).valid)
        XCTAssertFalse(layout(128 | 32, width: 1920, height: 1080).valid)
        XCTAssertTrue(layout(128, width: 1280, height: 720).valid)
        for n in [720, 1080, 1280, 1920, 2136, 2732, 4096, 8192] {
            let coded = VVDesktopLayout.coded(n)
            let margin = Double(n - coded)
            let samples = VVDesktopLayout.inverse(n)
            var error = 0.0
            for i in samples.indices {
                let t = Double(samples[i])
                let k = 2 * min(t, Double(coded) - t) / margin
                let edge = margin * k * (1.25 - 0.25 * k * k)
                let outside = t < margin * 0.5 ? edge : Double(n) - edge
                let x = k >= 1 ? t + margin * 0.5 : outside
                error = max(error, abs(x - Double(i) - 0.5))
            }
            XCTAssertLessThan(error, 0.001)
        }
    }

    private func stripes(width: Int, height: Int) throws -> CVPixelBuffer {
        let attrs: [CFString: Any] = [kCVPixelBufferIOSurfacePropertiesKey: [String: Any](),
                                      kCVPixelBufferMetalCompatibilityKey: true]
        var created: CVPixelBuffer?
        XCTAssertEqual(CVPixelBufferCreate(nil, width, height, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
                                           attrs as CFDictionary, &created), kCVReturnSuccess)
        let buffer = try XCTUnwrap(created)
        XCTAssertEqual(CVPixelBufferLockBaseAddress(buffer, []), kCVReturnSuccess)
        defer { CVPixelBufferUnlockBaseAddress(buffer, []) }
        let y = try XCTUnwrap(CVPixelBufferGetBaseAddressOfPlane(buffer, 0))
        let uv = try XCTUnwrap(CVPixelBufferGetBaseAddressOfPlane(buffer, 1))
        for i in 0..<height {
            let row = y.advanced(by: i * CVPixelBufferGetBytesPerRowOfPlane(buffer, 0))
            memset(row, 16, width / 2)
            memset(row.advanced(by: width / 2), 235, width / 2)
        }
        memset(uv, 128, CVPixelBufferGetBytesPerRowOfPlane(buffer, 1) * (height / 2))
        return buffer
    }

    func testMetalMovesReadOriginalThenPixelsReplaceAndCenterExpands() throws {
        try XCTSkipUnless(MTLCreateSystemDefaultDevice() != nil, "No Metal device on this simulator")
        let metal = try VVMetalDesktop()
        let base = try stripes(width: 64, height: 64)
        let update = try XCTUnwrap(packet(swapBytes(), in: metal.uploads))
        func render(_ source: CVPixelBuffer, _ canvas: VVDesktopLayout, _ patch: VVDesktopPacket?) throws -> CVPixelBuffer {
            let completed = expectation(description: "Metal finished")
            var output: CVPixelBuffer?
            // Isolate correctness from the simulator's scheduling speed.
            let accepted = metal.render(source, layout: canvas, patch: patch, deadline: VVDesktopDeadline(fpsX100: 100)) {
                output = $0
                completed.fulfill()
            }
            XCTAssertTrue(accepted)
            if accepted { wait(for: [completed], timeout: 5) }
            return try XCTUnwrap(output)
        }
        func pixel(_ output: CVPixelBuffer, _ x: Int, _ y: Int) throws -> [UInt8] {
            XCTAssertEqual(CVPixelBufferLockBaseAddress(output, .readOnly), kCVReturnSuccess)
            defer { CVPixelBufferUnlockBaseAddress(output, .readOnly) }
            let ptr = try XCTUnwrap(CVPixelBufferGetBaseAddress(output)).assumingMemoryBound(to: UInt8.self)
            let start = ptr.advanced(by: y * CVPixelBufferGetBytesPerRow(output) + x * 4)
            return Array(UnsafeBufferPointer(start: start, count: 4))
        }
        let swapped = try render(base, layout(0x68), update)
        XCTAssertEqual(try pixel(swapped, 10, 10), [17, 39, 211, 255])
        XCTAssertEqual(try pixel(swapped, 10, 45), [255, 255, 255, 255])
        XCTAssertEqual(try pixel(swapped, 45, 45), [0, 0, 0, 255])
        let other = words([1, 1, 0, 0, 32768, 32768]) + [0, 1, 2, 255]
        let replaced = try render(base, layout(0x68), XCTUnwrap(packet(other, in: metal.uploads, serial: 2)))
        XCTAssertEqual(try pixel(replaced, 10, 45), [0, 0, 0, 255])
        XCTAssertEqual(try pixel(replaced, 45, 45), [255, 255, 255, 255])

        let center = layout(128, width: 1280, height: 720)
        let coded = try stripes(width: center.codedWidth, height: center.codedHeight + 8)
        let restored = try render(coded, center, nil)
        XCTAssertEqual(CVPixelBufferGetWidth(restored), 1280)
        XCTAssertEqual(CVPixelBufferGetHeight(restored), 720)
        XCTAssertEqual(try pixel(restored, 639, 360), [0, 0, 0, 255])
        XCTAssertEqual(try pixel(restored, 640, 360), [255, 255, 255, 255])
    }
}
