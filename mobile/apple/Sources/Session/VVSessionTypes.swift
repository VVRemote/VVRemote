import Foundation
import Darwin

struct VVDevice: Identifiable, Equatable, Codable {
    // Only the public key returned by a successful VSP pairing identifies a computer.
    let id: String
    let address: String
    let name: String
    var requiresPairing = false
}

enum VVCodec: String, CaseIterable {
    case h264, hevc

    init(negotiated code: UInt8) throws {
        switch code {
        case 1: self = .h264
        case 2: self = .hevc
        default: throw VVSessionError.unsupportedCodec
        }
    }
}

struct VVStreamSettings {
    var width = 1920
    var height = 1080
    var fps = 60
    var bitrateKbps = 30_000
    var codec: VVCodec?
    var virtualDisplay = false
    var audio = true

    func catalog(supportsHEVC: Bool) throws -> String {
        guard (320...4096).contains(width), (240...4096).contains(height),
              width.isMultiple(of: 2), height.isMultiple(of: 2),
              (15...120).contains(fps), (1_500...250_000).contains(bitrateKbps)
        else { throw VVSessionError.invalidSettings }
        if codec == .hevc && !supportsHEVC { throw VVSessionError.unsupportedCodec }

        // desktopOptions bit 4 offers two-sided codec selection. The iPad
        // decodes full SDR access units, with the pointer baked into video.
        let profiles = (supportsHEVC && codec != .h264 ? [1, 2] : [1]).map {
            ["codec": $0, "bitDepth": 8]
        }
        let caps: [String: Any] = [
            "videoProfiles": profiles, "maxWidth": width, "maxHeight": height,
            "maxFps": fps, "desktopOptions": 16, "preferredCodec": codec?.rawValue ?? "auto",
            "preferLocalCursorChannel": false, "requestVirtualDisplay": virtualDisplay,
            "audioOutputMode": audio ? 0 : 1, "requestMicUplink": false,
            "hasHardwareAec": false, "requestHdr10": false
        ]
        return String(decoding: try JSONSerialization.data(withJSONObject: caps), as: UTF8.self)
    }
}

enum VVVideoStage {
    case decoded(microseconds: UInt32)
    case submitted
    case discarded
}

protocol VVMediaSink: AnyObject {
    // Callbacks run on the decoder or presentation queue. The input buffers
    // may be reused immediately after video/audio returns.
    var onStage: ((UInt32, VVVideoStage) -> Void)? { get set }
    func video(_ bytes: UnsafeRawBufferPointer, codec: VVCodec, frameID: UInt32, keyframe: Bool) -> Bool
    func audio(_ bytes: UnsafeRawBufferPointer, channels: UInt16)
}

enum VVSessionError: String, LocalizedError {
    case invalidAddress, invalidPIN, invalidInvitation, invalidSettings, keychain
    case busy, expired, pairDenied, pairFailed, identityMismatch, authorizationDenied
    case unreachable, selfConnection, unavailable, unsupportedCodec, disconnected
    case hostDisconnected, hostUpdating, firstFrame

    var errorDescription: String? {
        NSLocalizedString("session." + rawValue, tableName: "Session", comment: "")
    }

    static func pairing(_ status: Int32) -> VVSessionError {
        switch status {
        case -2: return .busy
        case -3: return .expired
        case -4: return .identityMismatch
        case -5: return .unreachable
        case -6: return .pairDenied
        default: return .pairFailed
        }
    }

    static func connection(_ status: Int64) -> VVSessionError {
        switch status {
        case -403: return .authorizationDenied
        case -409: return .selfConnection
        case -410: return .hostDisconnected
        case -411: return .hostUpdating
        case -412: return .unavailable
        case 0, -408: return .unreachable
        default: return .disconnected
        }
    }
}

enum VVEnrollment {
    case pin(address: String, digits: String)
    case invitation(address: String, uri: String, fingerprint: String)

    var address: String {
        switch self {
        case .pin(let address, _), .invitation(let address, _, _): return address
        }
    }

    init(address: String, pin: String) throws {
        guard pin.utf8.count == 6, pin.utf8.allSatisfy({ (48...57).contains($0) })
        else { throw VVSessionError.invalidPIN }
        self = .pin(address: try Self.endpoint(address), digits: pin)
    }

    init(uri raw: String) throws {
        let uri = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard uri.utf8.count <= 4096, !uri.utf8.contains(0),
              let components = URLComponents(string: uri),
              components.scheme == "vsp", components.host == "pair",
              components.user == nil, components.password == nil, components.port == nil,
              components.path.isEmpty, components.fragment == nil,
              let params = components.queryItems else { throw VVSessionError.invalidInvitation }
        func field(_ name: String) throws -> String {
            let all = params.filter { $0.name == name }
            guard all.count == 1, let value = all.first?.value, !value.utf8.contains(0)
            else { throw VVSessionError.invalidInvitation }
            return value
        }
        let host = try Self.endpoint(field("host"))
        let fingerprint = try field("fp").lowercased()
        let token = try field("token")
        guard Self.validKey(fingerprint), token.utf8.count >= 16
        else { throw VVSessionError.invalidInvitation }
        self = .invitation(address: host, uri: uri, fingerprint: fingerprint)
    }

    static func validKey(_ key: String) -> Bool {
        key.utf8.count == 64 && key.allSatisfy(\.isHexDigit)
    }

    static func endpoint(_ input: String) throws -> String {
        let value = input.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !value.isEmpty, value.utf8.count <= 264, !value.utf8.contains(0)
        else { throw VVSessionError.invalidAddress }
        let host: String
        var port: UInt16 = 47999
        func parsePort(_ digits: Substring) throws -> UInt16 {
            guard let number = UInt16(digits), number > 0
            else { throw VVSessionError.invalidAddress }
            return number
        }
        if value.hasPrefix("[") || value.filter({ $0 == ":" }).count > 1 {
            let address: String
            if value.hasPrefix("[") {
                guard let end = value.firstIndex(of: "]") else { throw VVSessionError.invalidAddress }
                address = String(value[..<end].dropFirst())
                let rest = value[value.index(after: end)...]
                if !rest.isEmpty {
                    guard rest.first == ":" else { throw VVSessionError.invalidAddress }
                    port = try parsePort(rest.dropFirst())
                }
            } else { address = value }
            var ipv6 = in6_addr()
            guard inet_pton(AF_INET6, address, &ipv6) == 1 else { throw VVSessionError.invalidAddress }
            host = "[\(address)]"
        } else {
            let parts = value.split(separator: ":", maxSplits: 1, omittingEmptySubsequences: false)
            host = String(parts[0])
            guard !host.isEmpty, host.utf8.count <= 253,
                  host.allSatisfy({ $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "." || $0 == "-") })
            else { throw VVSessionError.invalidAddress }
            if parts.count == 2 { port = try parsePort(parts[1]) }
        }
        return "\(host):\(port)"
    }
}
