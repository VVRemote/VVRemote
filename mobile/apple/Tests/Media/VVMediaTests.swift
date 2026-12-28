import AVFoundation
import CoreMedia
import QuartzCore
import UIKit
import VideoToolbox
import XCTest
@testable import VVRemote

// One internally generated 64x64 black picture per codec, no encoder SEI.
let avcFixture = "AAAAAWdCwArZBCbARAAAAwAEAAADAeA8SJkgAAAAAWjLg8sgAAAAAWWIhB/JigACa/JycnXXXXXXXXXXXXg="

final class VVMediaTests: XCTestCase {
    private let avc = avcFixture
    private let hevc = "AAAAAUABDAH//wFgAAADAJAAAAMAAAMAHpWYCQAAAAFCAQEBYAAAAwCQAAADAAADAB6gIIEFllZpJMrwFoCAAAADAIAAAB4EAAAAAUQBwXK0IkAAAAABKAGvCmD5ccf/25+4bMA="

    func testHostParameterSetsMakeRealCoreMediaFormats() throws {
        for (codec, fixture) in [(VVCodec.h264, avc), (VVCodec.hevc, hevc)] {
            let packet = try XCTUnwrap(Data(base64Encoded: fixture))
            let unit = try XCTUnwrap(packet.withUnsafeBytes { VVAccessUnit($0, codec: codec) })
            XCTAssertTrue(unit.randomAccess && unit.hasPicture)
            let format = try XCTUnwrap(VVVideoDecoder.makeFormat(codec, parameters: unit.parameters))
            let dimensions = CMVideoFormatDescriptionGetDimensions(format)
            XCTAssertEqual(dimensions.width, 64)
            XCTAssertEqual(dimensions.height, 64)
            XCTAssertEqual(unit.parameters.count, codec == .hevc ? 3 : 2)
        }
        XCTAssertNil(VVVideoDecoder.makeFormat(.hevc, parameters: [1: Data([0x42])]))
    }

    func testMixedAnnexBPrefixesPreserveEscapedBytesAndSliceOrder() throws {
        let au = Data([0, 0, 1, 9, 0xf0, 0, 0, 0, 1, 6, 0, 0, 3, 1, 128,
                       0, 0, 1, 65, 64, 0, 0, 0, 1, 65, 128])
        let result = try au.withUnsafeBytes { input -> Data in
            let unit = try XCTUnwrap(VVAccessUnit(input, codec: .h264))
            XCTAssertTrue(unit.hasPicture)
            XCTAssertFalse(unit.randomAccess)
            var output = Data(count: unit.byteCount)
            XCTAssertTrue(output.withUnsafeMutableBytes { unit.write(input, to: $0) })
            var partial = Data(count: unit.byteCount - 1)
            XCTAssertFalse(partial.withUnsafeMutableBytes { unit.write(input, to: $0) })
            return output
        }
        XCTAssertEqual(result, Data([0, 0, 0, 6, 6, 0, 0, 3, 1, 128,
                                     0, 0, 0, 2, 65, 64, 0, 0, 0, 2, 65, 128]))
    }

    func testMalformedNALsCannotEnterVideoToolbox() {
        let bad: [[UInt8]] = [[], [0, 0, 1], [1, 0, 0, 1, 65], [0, 0, 1, 0xff],
                              [0, 0, 1, 0, 0, 1, 65], [0, 0, 1, 65, 0, 0, 1]]
        for input in bad {
            XCTAssertNil(input.withUnsafeBytes { VVAccessUnit($0, codec: .h264) })
        }
        XCTAssertNil(Data([0, 0, 1, 0x42]).withUnsafeBytes { VVAccessUnit($0, codec: .hevc) })
    }

    @MainActor func testRequiresInitialRandomAccessAndHonorsStop() {
        let player = VVMediaPlayer()
        let delta = Data([0, 0, 1, 0x41, 0x80])
        var discards: [UInt32] = []
        player.onStage = { id, stage in if case .discarded = stage { discards.append(id) } }
        XCTAssertFalse(delta.withUnsafeBytes { player.video($0, codec: .h264, frameID: 7, keyframe: false) })
        player.stop()
        player.stop()
        XCTAssertTrue(delta.withUnsafeBytes { player.video($0, codec: .h264, frameID: 8, keyframe: false) })
        XCTAssertEqual(discards, [7])
    }

    @MainActor func testConfigureDisplayWithoutWindowUsesSceneFallbackAndSafeEDR() {
        let player = VVMediaPlayer()
        defer { player.stop() }
        XCTAssertNil(player.view.window)

        let screen = VVMediaPlayer.activeScreen
        let expectedMax = VVMediaPlayer.clampedDisplayFPS(targetFPS: 120, maxFPS: screen?.maximumFramesPerSecond)
        let expectedEDR = VVMediaPlayer.displaySupportsEDR(on: screen)

        player.configureDisplay(targetFPS: 120, preferEDR: true, stretch: true)
        XCTAssertEqual(player.displayLayer.videoGravity, .resize)
        XCTAssertEqual(player.displayLayer.wantsExtendedDynamicRangeContent, expectedEDR)
        XCTAssertEqual(player.displayLinkFrameRateRange?.minimum, 30)
        XCTAssertEqual(player.displayLinkFrameRateRange?.maximum, expectedMax)
        XCTAssertEqual(player.displayLinkFrameRateRange?.preferred, expectedMax)

        player.configureDisplay(targetFPS: 60, preferEDR: false, stretch: false)
        XCTAssertEqual(player.displayLayer.videoGravity, .resizeAspect)
        XCTAssertFalse(player.displayLayer.wantsExtendedDynamicRangeContent)
        XCTAssertNil(player.displayLinkFrameRateRange)

        player.stop()
        player.configureDisplay(targetFPS: 120, preferEDR: true, stretch: true)
        XCTAssertNil(player.displayLinkFrameRateRange)
    }

    @MainActor func testDisplayFallbacksClampTo60FPSAndDisableEDRWhenScreenIsNil() {
        XCTAssertEqual(VVMediaPlayer.clampedDisplayFPS(targetFPS: 120, maxFPS: nil), 60)
        XCTAssertEqual(VVMediaPlayer.clampedDisplayFPS(targetFPS: 120, maxFPS: 30), 60)
        XCTAssertEqual(VVMediaPlayer.clampedDisplayFPS(targetFPS: 90, maxFPS: 120), 90)
        XCTAssertEqual(VVMediaPlayer.clampedDisplayFPS(targetFPS: 144, maxFPS: 120), 120)
        XCTAssertEqual(VVMediaPlayer.clampedDisplayFPS(targetFPS: 30, maxFPS: 120), 60)
        XCTAssertFalse(VVMediaPlayer.displaySupportsEDR(on: nil))
    }

    @MainActor func testActualHardwareDecodeWhenAvailable() async throws {
        try XCTSkipUnless(VTIsHardwareDecodeSupported(kCMVideoCodecType_H264),
                          "This runner has no H.264 VideoToolbox hardware decoder.")
        let packet = try XCTUnwrap(Data(base64Encoded: avc))
        let player = VVMediaPlayer()
        defer { player.stop() }
        let decoded = expectation(description: "hardware output for frame 42")
        player.onStage = { id, stage in
            if case .decoded = stage {
                XCTAssertEqual(id, 42)
                decoded.fulfill()
            }
        }
        XCTAssertTrue(packet.withUnsafeBytes { player.video($0, codec: .h264, frameID: 42, keyframe: true) })
        await fulfillment(of: [decoded], timeout: 3)
    }

    func testOpusDurationAndPacketLimits() {
        func samples(_ packet: [UInt8]) -> UInt32? { packet.withUnsafeBytes { VVOpusDecoder.samples($0) } }
        XCTAssertEqual(samples([0xf4, 0xff, 0xfe]), 480)
        XCTAssertEqual(samples([0xf8, 0xff, 0xfe]), 960)
        XCTAssertEqual(samples([0x18]), 2880)
        XCTAssertEqual(samples([0x83, 4]), 480)
        XCTAssertNil(samples([]))
        XCTAssertNil(samples([0x83]))
        XCTAssertNil(samples([0x83, 0]))
        XCTAssertNil(samples([0x83, 25]))
        XCTAssertNil(samples([UInt8](repeating: 0x80, count: 4097)))
    }

    func testOpusLeadInPreservesEveryDecodedSample() throws {
        let format = try XCTUnwrap(AVAudioFormat(standardFormatWithSampleRate: 48000, channels: 2))
        let pcm = try XCTUnwrap(AVAudioPCMBuffer(pcmFormat: format, frameCapacity: 480))
        let data = try XCTUnwrap(pcm.floatChannelData)
        for channel in 0..<2 {
            for i in 0..<480 { data[channel][i] = Float(channel * 500 + i + 1) }
        }
        pcm.frameLength = 359
        VVOpusDecoder.restoreOpusLeadIn(pcm)
        XCTAssertEqual(pcm.frameLength, 359)
        pcm.frameLength = 360
        VVOpusDecoder.restoreOpusLeadIn(pcm)
        VVOpusDecoder.restoreOpusLeadIn(pcm)
        XCTAssertEqual(pcm.frameLength, 480)
        for channel in 0..<2 {
            for i in 0..<120 { XCTAssertEqual(data[channel][i], 0) }
            for i in 0..<360 { XCTAssertEqual(data[channel][i + 120], Float(channel * 500 + i + 1)) }
        }
    }

    func testRawStereoOpusToPCM() throws {
        for frames: UInt32 in [480, 960, 480] {
            let decoder = try XCTUnwrap(VVOpusDecoder(frames: frames))
            let output = try XCTUnwrap(AVAudioPCMBuffer(pcmFormat: decoder.pcm, frameCapacity: frames))
            let silent = Data([frames == 480 ? 0xf4 : 0xfc, 0xff, 0xfe])
            for index in 0..<4 {
                XCTAssertEqual(silent.withUnsafeBytes(VVOpusDecoder.samples), frames)
                XCTAssertTrue(silent.withUnsafeBytes { decoder.decode($0, into: output) })
                XCTAssertEqual(output.frameLength, frames, "packet \(index) of \(frames) samples")
                XCTAssertEqual(output.format.channelCount, 2)
                XCTAssertEqual(output.format.sampleRate, 48_000)
            }
        }
    }
}
