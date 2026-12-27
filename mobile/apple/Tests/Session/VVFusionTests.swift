import CoreMedia
import XCTest
@testable import VVRemote

final class VVFusionTests: XCTestCase {
    func testAv1SequenceHeaderAndAv1CRecordForSdrAndHdr10() throws {
        var bits: [UInt8] = []
        func push(_ val: Int, _ width: Int) {
            for shift in stride(from: width - 1, through: 0, by: -1) {
                bits.append(UInt8((val >> shift) & 1))
            }
        }
        push(0, 3)   // seq_profile = 0
        push(1, 1)   // still_picture = 1
        push(1, 1)   // reduced_still_picture_header = 1
        push(8, 5)   // seq_level_idx[0] = 8
        push(5, 4)   // w_bits_minus_1 = 5 (6 bits)
        push(5, 4)   // h_bits_minus_1 = 5 (6 bits)
        push(63, 6)  // width = 64
        push(63, 6)  // height = 64
        push(0, 3)   // superblock + intra flags
        push(0, 3)   // enable_superres, enable_cdef, enable_restoration
        push(1, 1)   // high_bitdepth = 1 (10-bit)
        push(0, 1)   // mono_chrome = 0
        push(1, 1)   // color_description_present_flag = 1
        push(9, 8)   // BT.2020 primaries
        push(16, 8)  // SMPTE ST 2084 PQ
        push(9, 8)   // BT.2020 NCL matrix
        push(0, 1)   // limited range
        push(0, 2)   // chroma_sample_position = 0
        push(1, 1)   // separate_uv_delta_q = 1
        push(0, 1)   // film_grain_params_present = 0
        push(1, 1)   // trailing bit

        var payload = Data()
        var idx = 0
        while idx < bits.count {
            var byte: UInt8 = 0
            for b in 0..<8 {
                byte <<= 1
                if idx + b < bits.count { byte |= bits[idx + b] }
            }
            payload.append(byte)
            idx += 8
        }
        var seqObu = Data([0x0A, UInt8(payload.count)])
        seqObu.append(payload)

        let parsed = try XCTUnwrap(VVAv1Parser.parseSequenceHeader(obu: seqObu))
        XCTAssertEqual(parsed.profile, 0)
        XCTAssertEqual(parsed.levelIdx0, 8)
        XCTAssertEqual(parsed.width, 64)
        XCTAssertEqual(parsed.height, 64)
        XCTAssertEqual(parsed.bitDepth, 10)
        XCTAssertTrue(parsed.isHdr10PQ)
        let av1C = parsed.av1CRecord
        XCTAssertEqual(av1C[0], 0x81)
        XCTAssertEqual(av1C[1], 8)
        XCTAssertEqual(av1C[2], 0x4C)

        var tu = Data([0x12, 0x00])
        tu.append(seqObu)
        tu.append(contentsOf: [0x32, 0x02, 0x10, 0x00])
        let unit = try XCTUnwrap(tu.withUnsafeBytes { VVAccessUnit($0, codec: .av1) })
        XCTAssertTrue(unit.randomAccess && unit.hasPicture)
        XCTAssertEqual(unit.byteCount, seqObu.count + 4)
        let desc = try XCTUnwrap(VVVideoDecoder.makeFormat(.av1, parameters: unit.parameters))
        let dims = CMVideoFormatDescriptionGetDimensions(desc)
        XCTAssertEqual(dims.width, 64)
        XCTAssertEqual(dims.height, 64)
    }

    func testMeshInvitationStripsRoomCredentialsFromPairingRPC() throws {
        let fp = String(repeating: "b4", count: 32)
        let token = String(repeating: "c7", count: 16)
        let raw = "vsp://pair?host=198.51.100.8%3A47999&fp=\(fp)&token=\(token)&mesh=10.144.8.12&room=studio-lab&secret=top-secret-42&peers=udp%3A%2F%2Fmesh.example.net%3A11010"
        let invite = try XCTUnwrap(try VVMeshInvitation.parse(raw))
        XCTAssertEqual(invite.meshIP, "10.144.8.12")
        XCTAssertEqual(invite.port, 47999)
        XCTAssertEqual(invite.room, "studio-lab")
        XCTAssertEqual(invite.secret, "top-secret-42")
        XCTAssertEqual(invite.servers, ["udp://mesh.example.net:11010"])
        XCTAssertFalse(invite.cleanRequestURI.contains("secret"))
        XCTAssertFalse(invite.cleanRequestURI.contains("room"))
        XCTAssertFalse(invite.cleanRequestURI.contains("peers"))
        XCTAssertTrue(invite.cleanRequestURI.contains("10.144.8.12"))
        XCTAssertThrowsError(try VVEnrollment(uri: raw))
        XCTAssertEqual(try VVEnrollment(uri: invite.cleanRequestURI).address, "10.144.8.12:47999")

        XCTAssertThrowsError(try VVMeshInvitation.parse(raw.replacingOccurrences(of: "10.144.8.12", with: "192.168.1.9")))
        XCTAssertThrowsError(try VVMeshInvitation.parse(raw.replacingOccurrences(of: "mesh.example.net", with: "127.0.0.1")))
        XCTAssertThrowsError(try VVMeshInvitation.parse(raw.replacingOccurrences(of: "%3A47999", with: "")))
    }

    func testLanDiscoveryVspd1AndWakeOnLanMagicPacket() throws {
        let fp = String(repeating: "e9", count: 32)
        let json = """
        {"magic":"VSPD1","host_name":"Mac Studio","ed25519_pubkey_hex":"\(fp)","quic_port":47999,"virtual_display_capable":true}
        """
        let host = try XCTUnwrap(VVLanDiscovery.parseAnnouncement(Data(json.utf8), senderIP: "192.168.31.88"))
        XCTAssertEqual(host.name, "Mac Studio")
        XCTAssertEqual(host.endpoint, "192.168.31.88:47999")
        XCTAssertTrue(host.virtualDisplayCapable)
        XCTAssertNil(VVLanDiscovery.parseAnnouncement(Data("{\"magic\":\"BAD\"}".utf8), senderIP: "192.168.31.88"))

        let wol = try XCTUnwrap(VVLanDiscovery.magicPacket(macAddress: "AA-BB-CC-11-22-33"))
        XCTAssertEqual(wol.count, 102)
        XCTAssertEqual(Array(wol.prefix(6)), [0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF])
        XCTAssertEqual(Array(wol[6..<12]), [0xAA, 0xBB, 0xCC, 0x11, 0x22, 0x33])
        XCTAssertEqual(Array(wol[96..<102]), [0xAA, 0xBB, 0xCC, 0x11, 0x22, 0x33])
        XCTAssertNil(VVLanDiscovery.magicPacket(macAddress: "AA:BB:CC"))
    }

    func testEightyPercentFrameBudgetAndMicFir47UnityGain() {
        XCTAssertEqual(VVFrameBudget.workBudgetMs(fps: 60), 13.333333, accuracy: 0.001)
        XCTAssertEqual(VVFrameBudget.workBudgetMs(fps: 90), 8.888888, accuracy: 0.001)
        XCTAssertEqual(VVFrameBudget.workBudgetMs(fps: 120), 6.666666, accuracy: 0.001)
        XCTAssertEqual(VVFrameBudget.workBudgetMs(fps: 144), 5.555555, accuracy: 0.001)
        XCTAssertTrue(VVFrameBudget.withinBudget(workUs: 6_600, fps: 120))
        XCTAssertFalse(VVFrameBudget.withinBudget(workUs: 6_800, fps: 120))
        for fps in [60, 90, 120, 144] {
            let ceiling = VVFrameBudget.workBudgetUs(fps: fps)
            XCTAssertTrue(VVFrameBudget.withinBudget(workUs: ceiling, fps: fps))
            XCTAssertFalse(VVFrameBudget.withinBudget(workUs: ceiling + 1, fps: fps))
        }

        XCTAssertEqual(VVMicEncoder.firQ15.count, 47)
        XCTAssertEqual(VVMicEncoder.firQ15.reduce(0, +), 32768)
        var history = [Int16](repeating: 8000, count: 46)
        let dcFrame = [Int16](repeating: 8000, count: 480)
        let (vm, speech) = VVMicEncoder.packVm164(pcm480: dcFrame, history46: &history)
        XCTAssertEqual(vm.count, 164)
        XCTAssertEqual(vm[0], 0x56)
        XCTAssertEqual(vm[1], 0x4D)
        XCTAssertEqual(UInt16(vm[2]) | (UInt16(vm[3]) << 8), 480)
        XCTAssertTrue(speech)
    }

    func testGamepadTwoPassCollisionFreeSlotsPencilTiltAndRemoteParentPath() {
        XCTAssertEqual(VVGamepadSlots.assign(preferredIndices: [-1, 2, 2, 0, -1]), [1, 2, 3, 0, nil])
        let zeroTilt = InputMapping.pencilTiltDegrees(altitude: .pi / 2, azimuth: 0)
        XCTAssertEqual(zeroTilt.tiltX, 0)
        XCTAssertEqual(zeroTilt.tiltY, 0)
        let angled = InputMapping.pencilTiltDegrees(altitude: .pi / 4, azimuth: 0)
        XCTAssertEqual(angled.tiltX, 45)
        XCTAssertEqual(angled.tiltY, 0)

        XCTAssertEqual(InputMapping.viewport(frame: CGSize(width: CGFloat.infinity, height: 1080),
                                             in: CGRect(x: 0, y: 0, width: 1024, height: 768)), .zero)
        XCTAssertEqual(InputMapping.remoteParentPath("/Users/alice/Desktop"), "/Users/alice")
        XCTAssertEqual(InputMapping.remoteParentPath("/Users"), "/")
        XCTAssertEqual(InputMapping.remoteParentPath("/"), "")
        XCTAssertEqual(InputMapping.remoteParentPath(#"C:\Users\Alice\Documents"#), #"C:\Users\Alice"#)
        XCTAssertEqual(InputMapping.remoteParentPath(#"C:\Users"#), #"C:\"#)
        XCTAssertEqual(InputMapping.remoteParentPath(#"C:\"#), "")
        XCTAssertEqual(InputMapping.remoteParentPath(#"\\nas\media\movies"#), #"\\nas\media"#)
        XCTAssertEqual(InputMapping.remoteParentPath(#"\\nas\media"#), "")
    }
}
