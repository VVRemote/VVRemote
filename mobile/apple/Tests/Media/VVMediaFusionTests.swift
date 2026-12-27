import CoreVideo
import XCTest
@testable import VVRemote

final class VVMediaFusionTests: XCTestCase {
    func testEncodedAV1NormalAndReducedSequenceLayouts() throws {
        // libaom-av1, one black 64x64 frame with -still-picture 0 and 1.
        for encoded in ["EgAKDQAAAAKv/5tfMgQEAggyDhAAwAAAAoAAAAoFd2SA",
                        "EgAKCRgVf/2yBAQCCDINGAAAAFAAAAAKBXdkgA=="] {
            let packet = try XCTUnwrap(Data(base64Encoded: encoded))
            let unit = try XCTUnwrap(packet.withUnsafeBytes { VVAccessUnit($0, codec: .av1) })
            let obu = try XCTUnwrap(unit.parameters[0])
            let header = try XCTUnwrap(VVAv1Parser.parseSequenceHeader(obu: obu))
            XCTAssertEqual(header.width, 64)
            XCTAssertEqual(header.height, 64)
            XCTAssertEqual(header.bitDepth, 8)
            XCTAssertEqual(header.matrixCoefficients, 1)
            XCTAssertFalse(header.isHdr10PQ)
            XCTAssertTrue(unit.randomAccess)
            XCTAssertTrue(unit.hasPicture)
            XCTAssertNil(VVAv1Parser.parseSequenceHeader(obu: Data(obu.dropLast())))
            var output = Data(count: unit.byteCount)
            let written = packet.withUnsafeBytes { input in
                output.withUnsafeMutableBytes { unit.write(input, to: $0) }
            }
            XCTAssertTrue(written)
            XCTAssertEqual(output, Data(packet.dropFirst(2)))
        }
    }

    func testRepeatedAV1SequenceHeaderIsNotARepairPicture() throws {
        let packet = try XCTUnwrap(Data(base64Encoded: "EgAKDQAAAAKv/5tfMgQEAggyDhAAwAAAAoAAAAoFd2SA"))
        let unit = try XCTUnwrap(packet.withUnsafeBytes { VVAccessUnit($0, codec: .av1) })
        let obu = try XCTUnwrap(unit.parameters[0])
        let delta = obu + Data([0x32, 0x01, 0x30])
        let repeatHeader = try XCTUnwrap(delta.withUnsafeBytes { VVAccessUnit($0, codec: .av1) })
        XCTAssertTrue(repeatHeader.hasPicture)
        XCTAssertFalse(repeatHeader.randomAccess)
        for bad in [Data([0x32, 0x00]), Data([0x32, 0x81]), Data([0x22, 0x01, 0x80]),
                    Data([0xBA, 0x01, 0x80]), Data([0x32, 0x02, 0x00])] {
            XCTAssertNil(bad.withUnsafeBytes { VVAccessUnit($0, codec: .av1) })
        }
    }

    func testSDRandPQAreDistinguishedByTransferFunction() throws {
        var buffer: CVPixelBuffer?
        XCTAssertEqual(CVPixelBufferCreate(nil, 64, 64, kCVPixelFormatType_32BGRA, nil, &buffer),
                       kCVReturnSuccess)
        let pixel = try XCTUnwrap(buffer)
        XCTAssertFalse(VVVideoPresenter.carriesPQ(pixel))
        CVBufferSetAttachment(pixel, kCVImageBufferTransferFunctionKey,
                              kCVImageBufferTransferFunction_SMPTE_ST_2084_PQ, .shouldPropagate)
        XCTAssertTrue(VVVideoPresenter.carriesPQ(pixel))
        CVBufferSetAttachment(pixel, kCVImageBufferTransferFunctionKey,
                              kCVImageBufferTransferFunction_ITU_R_709_2, .shouldPropagate)
        XCTAssertFalse(VVVideoPresenter.carriesPQ(pixel))
    }

    func testCursorCacheHonoursBoundsAndRecentReferences() {
        let cache = VVCursorShapeCache()
        let pixels: [UInt8] = [200, 100, 50, 128]
        pixels.withUnsafeBufferPointer { data in
            XCTAssertNil(cache.record(hash: 1, width: 257, height: 1, straightRGBA: data))
            for hash in 1...32 {
                _ = cache.record(hash: UInt64(hash), width: 1, height: 1, straightRGBA: data)
            }
            XCTAssertEqual(cache.lookup(hash: 1, width: 0, height: 0)?.premultipliedRGBA[0], 100)
            _ = cache.record(hash: 33, width: 1, height: 1, straightRGBA: data)
            XCTAssertNotNil(cache.lookup(hash: 1, width: 1, height: 1))
            XCTAssertNil(cache.lookup(hash: 1, width: 2, height: 1))
            XCTAssertNil(cache.lookup(hash: 2, width: 1, height: 1))
        }
    }

    @MainActor func testReconnectNeedsANewRandomAccessPoint() {
        let player = VVMediaPlayer()
        defer { player.stop() }
        let delta = Data([0, 0, 1, 0x41, 0x80])
        var dropped = [UInt32]()
        player.onStage = { id, stage in if case .discarded = stage { dropped.append(id) } }
        player.resetForReconnect()
        XCTAssertFalse(delta.withUnsafeBytes { player.video($0, codec: .h264, frameID: 1, keyframe: false) })
        XCTAssertEqual(dropped, [1])
        XCTAssertEqual(player.renderMetrics().fps, 0)
    }
}
