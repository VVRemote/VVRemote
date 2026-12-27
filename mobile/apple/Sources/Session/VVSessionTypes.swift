import CoreGraphics
import Darwin
import Foundation

struct VVDevice: Identifiable, Equatable, Codable {
    // Only the public key returned by a successful VSP pairing identifies a computer.
    let id: String
    var address: String
    var name: String
    var requiresPairing = false
    var lanAddress: String?
    var meshAddress: String?
    var macAddress: String?
    var virtualDisplayCapable = false
    var hdrCapable = false

    init(id: String, address: String, name: String, requiresPairing: Bool = false,
         lanAddress: String? = nil, meshAddress: String? = nil, macAddress: String? = nil,
         virtualDisplayCapable: Bool = false, hdrCapable: Bool = false) {
        self.id = id
        self.address = address
        self.name = name
        self.requiresPairing = requiresPairing
        self.lanAddress = lanAddress
        self.meshAddress = meshAddress
        self.macAddress = macAddress
        self.virtualDisplayCapable = virtualDisplayCapable
        self.hdrCapable = hdrCapable
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        address = try c.decode(String.self, forKey: .address)
        name = try c.decode(String.self, forKey: .name)
        requiresPairing = try c.decodeIfPresent(Bool.self, forKey: .requiresPairing) ?? false
        lanAddress = try c.decodeIfPresent(String.self, forKey: .lanAddress)
        meshAddress = try c.decodeIfPresent(String.self, forKey: .meshAddress)
        macAddress = try c.decodeIfPresent(String.self, forKey: .macAddress)
        virtualDisplayCapable = try c.decodeIfPresent(Bool.self, forKey: .virtualDisplayCapable) ?? false
        hdrCapable = try c.decodeIfPresent(Bool.self, forKey: .hdrCapable) ?? false
    }

    func candidateAddresses(reachableMeshIPs: Set<String> = []) -> [String] {
        var out: [String] = []
        func push(_ raw: String?) {
            guard let raw, let clean = try? VVEnrollment.endpoint(raw), !out.contains(clean) else { return }
            out.append(clean)
        }
        push(lanAddress)
        // A known reachable mesh is preferable to retrying a stale public endpoint.
        if let mesh = meshAddress, let host = mesh.split(separator: ":").first,
           reachableMeshIPs.contains(String(host)) { push(mesh) }
        push(address)
        push(meshAddress)
        return out
    }
}

enum VVCodec: String, CaseIterable {
    case h264, hevc, av1

    var wireCode: Int {
        switch self {
        case .h264: return 1
        case .hevc: return 2
        case .av1: return 3
        }
    }

    var label: String {
        switch self {
        case .h264: return "H.264"
        case .hevc: return "HEVC"
        case .av1: return "AV1"
        }
    }

    init(negotiated code: UInt8) throws {
        switch code {
        case 1: self = .h264
        case 2: self = .hevc
        case 3: self = .av1
        default: throw VVSessionError.unsupportedCodec
        }
    }
}

enum VVVirtualDisplayMode: Int, CaseIterable, Codable {
    case mirror = 0
    case extended = 1
    case exclusive = 2
    case physicalResize = 3
}

enum VVAudioOutputMode: Int, CaseIterable, Codable {
    case controller = 0
    case host = 1
    case both = 2
}

enum VVRouteTier: Int32, Equatable {
    case unknown = -1
    case lan = 0
    case meshP2P = 1
    case meshRelay = 2
    case relayBlocked = 3
}

/// Unpacks Windows DPI scale read-back from `vv_display_scale` (`HostScaleState` bit-exact layout).
struct VVHostScaleState: Equatable {
    static let query: Int32 = 0
    static let follow: Int32 = -1
    static let steps = [100, 125, 150, 175, 200, 225, 250, 300, 350, 400, 450, 500]

    let current: Int
    let original: Int
    let maximum: Int
    let output: UInt32
    let isVirtual: Bool
    let applied: Bool

    static func unpack(_ packed: UInt64) -> VVHostScaleState? {
        let current = Int(packed & 1023)
        let original = Int((packed >> 10) & 1023)
        let maximum = Int((packed >> 20) & 1023)
        let isVirtual = (packed & (1 << 30)) != 0
        let applied = (packed & (1 << 31)) != 0
        let output = UInt32(packed >> 32)
        let state = VVHostScaleState(current: current, original: original, maximum: maximum,
                                     output: output, isVirtual: isVirtual, applied: applied)
        guard output != 0, state.supports(current), state.supports(original), state.supports(maximum) else {
            return nil
        }
        return state
    }

    func supports(_ percent: Int) -> Bool {
        percent <= maximum && Self.steps.contains(percent)
    }

    var availableOptions: [Int] {
        Self.steps.filter { $0 <= maximum }
    }

    func adjacent(_ delta: Int) -> Int {
        guard let idx = Self.steps.firstIndex(of: current) else { return current }
        let next = idx + delta
        guard next >= 0, next < Self.steps.count, Self.steps[next] <= maximum else { return current }
        return Self.steps[next]
    }
}

struct VVStreamMetrics: Equatable {
    var codec: VVCodec = .h264
    var routeTier: VVRouteTier = .unknown
    var targetFPS: Int = 60
    var presentedFPS: Double = 0
    var hdrActive = false
    var hasDelivery = false
    var privacyScreenActive = false
    var virtualDisplayCapable = false
    var micActive = false
    var rttMs: Double?
    var jitterMs: Double?
    var hostEncodeMs: Double = 0
    var netFlightMs: Double = 0
    var clientDecodeMs: Double = 0
    var totalG2GMs: Double = 0
    var frameWorkUs: UInt32 = 0
    var receiveDrops: UInt32 = 0
    var presentationDrops: UInt32 = 0
    var qualityWarning: Int32 = 0
    var performancePlan: UInt64 = 0

    var budgetMs: Double { VVFrameBudget.workBudgetMs(fps: targetFPS) }
    var withinFrameBudget: Bool { VVFrameBudget.withinBudget(workUs: frameWorkUs, fps: targetFPS) }
    var supportedExperimentsMask: UInt32? {
        guard performancePlan & (1 << 56) != 0 else { return nil }
        return UInt32((performancePlan >> 48) & 0xFF) & VVStreamSettings.clientExperiments
    }
    var activeExperimentsMask: UInt32 { UInt32(performancePlan & 0xFF) }
}

struct VVCursorUpdate {
    let kind: Int32
    let visible: Bool
    let normalizedX: CGFloat?
    let normalizedY: CGFloat?
    let hotX: CGFloat
    let hotY: CGFloat
    let width: CGFloat
    let height: CGFloat
    let shapeHash: UInt64
    let image: CGImage?
}

struct VVStreamSettings {
    var width = 1920
    var height = 1080
    var fps = 60
    var bitrateKbps = 30_000
    var remoteBitrateKbps = 15_000
    var relayLimitKbps = 12_000
    var codec: VVCodec?
    var virtualDisplay = false
    var audio = true
    var hdr10 = false
    var localCursor = true
    var micUplink = false
    var displayMode: VVVirtualDisplayMode = .mirror
    var audioMode: VVAudioOutputMode?
    var stretchToFit = false
    var privacyScreen = false
    var privacyCurtain = false
    var p2pProfile: VVRouteTierProfile?
    var relayProfile: VVRouteTierProfile?
    var followHostResolution = false
    var followHostFrameRate = false
    var experimentsMask = 0

    static let baseExperiments: UInt32 = 0x07
    static let metalVDP1Experiments: UInt32 = 0xEF
    // Runtime compositor capability flag: 0x07 without Metal VDP1, 0xEF with Metal VDP1 active.
    static var compositorSupportsVDP1: Bool = VVMediaPlayer.supportsMetalVDP1
    static var clientExperiments: UInt32 {
        compositorSupportsVDP1 ? metalVDP1Experiments : baseExperiments
    }

    static func isLikelyLocalAddress(_ rawAddress: String) -> Bool {
        let trimmed = rawAddress.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let host: String
        if trimmed.hasPrefix("["), let end = trimmed.firstIndex(of: "]") {
            host = String(trimmed[..<end].dropFirst())
        } else if trimmed.filter({ $0 == ":" }).count == 1,
                  let idx = trimmed.firstIndex(of: ":") {
            host = String(trimmed[..<idx])
        } else {
            host = trimmed
        }
        if host == "localhost" || host == "127.0.0.1" || host == "::1" || host.hasSuffix(".local") {
            return true
        }
        if host.hasPrefix("fe80:") {
            return true
        }
        if host.hasPrefix("fd56:5350:") {
            return false
        }
        let octets = host.split(separator: ".").compactMap { UInt8($0) }
        guard octets.count == 4 else { return false }
        if octets[0] == 192 && octets[1] == 168 { return true }
        if octets[0] == 172 && (16...31).contains(octets[1]) { return true }
        if octets[0] == 10 && octets[1] != 144 && octets[1] != 126 { return true }
        return false
    }

    func effectiveBitrateKbps(forAddress address: String, routeCost: Int32 = -1) -> Int {
        if routeCost == 0 { return bitrateKbps }
        if routeCost >= 2 { return min(remoteBitrateKbps, relayLimitKbps, 12_000) }
        if routeCost == 1 { return remoteBitrateKbps }
        return Self.isLikelyLocalAddress(address) ? bitrateKbps : remoteBitrateKbps
    }

    func catalog(supportsHEVC: Bool, supportsAV1: Bool = false) throws -> String {
        guard (320...8192).contains(width), (240...8192).contains(height),
              width.isMultiple(of: 2), height.isMultiple(of: 2),
              (15...144).contains(fps), (1_500...250_000).contains(bitrateKbps),
              (1_500...250_000).contains(remoteBitrateKbps)
        else { throw VVSessionError.invalidSettings }
        if codec == .hevc && !supportsHEVC { throw VVSessionError.unsupportedCodec }
        if codec == .av1 && !supportsAV1 { throw VVSessionError.unsupportedCodec }

        var codecCodes: [Int]
        switch codec {
        case .h264: codecCodes = [1]
        case .hevc: codecCodes = [2, 1]
        case .av1: codecCodes = supportsHEVC ? [3, 2, 1] : [3, 1]
        case nil:
            codecCodes = [1]
            if supportsHEVC { codecCodes.append(2) }
            if supportsAV1 { codecCodes.append(3) }
        }

        // Keep every entry in videoProfiles strictly [String: Int] so Swift [[String: Int]]
        // inspection and Rust MediaCapabilityCatalog::from_client_json_flexible both succeed.
        var profiles: [[String: Int]] = []
        if hdr10 {
            for code in codecCodes where code == 2 || code == 3 {
                profiles.append(["codec": code, "bitDepth": 10])
            }
        }
        for code in codecCodes {
            profiles.append(["codec": code, "bitDepth": 8])
        }

        let effectiveMode: VVVirtualDisplayMode =
            virtualDisplay && displayMode == .mirror ? .exclusive : displayMode
        let requestVirtual = effectiveMode == .exclusive || effectiveMode == .extended
        let asSecondary = effectiveMode == .extended
        let adjustPhysical = effectiveMode == .physicalResize
        let resolvedAudio = audioMode?.rawValue ?? (audio ? 0 : 1)
        // Rust reserves desktopOptions for 8-bit capabilities. Explicit HDR10
        // must omit the SDR offer; user choices are a distinct request mask.
        let requestHDR = hdr10 && codecCodes.contains(where: { $0 == 2 || $0 == 3 })
        let vdp1Enabled = Self.compositorSupportsVDP1 && !requestHDR
        let effectiveExperiments = vdp1Enabled ? Self.clientExperiments : Self.baseExperiments
        let desktopOpts = requestHDR ? 0 : 16

        var caps: [String: Any] = [
            "videoProfiles": profiles,
            "maxWidth": width,
            "maxHeight": height,
            "maxFps": fps,
            "desktopOptions": desktopOpts,
            "experimentRequests": UInt32(truncatingIfNeeded: experimentsMask) & effectiveExperiments,
            "lanProfile": lanTierProfile.catalogDictionary(),
            "p2pProfile": p2pTierProfile.catalogDictionary(),
            "relayProfile": relayTierProfile.catalogDictionary(),
            "preferredCodec": codec?.rawValue ?? "auto",
            "preferLocalCursorChannel": localCursor,
            "requestVirtualDisplay": requestVirtual,
            "audioOutputMode": resolvedAudio,
            "requestMicUplink": micUplink,
            "hasHardwareAec": false, // Report actual voice processing per microphone packet.
            "requestHdr10": requestHDR
        ]
        if vdp1Enabled { caps["supportsDesktopPatches"] = true }
        else if requestHDR { caps["supportsDesktopPatches"] = false }
        if micUplink { caps["supportsDuplexMicVm"] = true }
        if asSecondary { caps["virtualDisplayAsSecondary"] = true }
        if adjustPhysical { caps["adjustPhysicalDisplay"] = true }
        if stretchToFit { caps["stretchToFit"] = true }
        if privacyScreen { caps["privacyScreen"] = true }
        if privacyCurtain { caps["privacyCurtain"] = true }
        if followHostResolution { caps["followHostResolution"] = true }
        if followHostFrameRate { caps["followHostFrameRate"] = true }

        return String(decoding: try JSONSerialization.data(withJSONObject: caps), as: UTF8.self)
    }
}

enum VVVideoStage {
    case decoded(microseconds: UInt32)
    case submitted
    case discarded
}

enum VVLinkHealth: Equatable {
    case healthy
    case stalled
    case reconnecting(hostUpdating: Bool)
}

protocol VVMediaSink: AnyObject {
    // Callbacks run on the decoder or presentation queue. The input buffers
    // may be reused immediately after video/audio returns.
    var onStage: ((UInt32, VVVideoStage) -> Void)? { get set }
    func video(_ bytes: UnsafeRawBufferPointer, codec: VVCodec, frameID: UInt32, keyframe: Bool) -> Bool
    func audio(_ bytes: UnsafeRawBufferPointer, channels: UInt16)
}

enum VVSessionError: String, LocalizedError, Equatable {
    case invalidAddress, invalidPIN, invalidInvitation, invalidSettings, keychain
    case busy, expired, pairDenied, pairFailed, identityMismatch, authorizationDenied
    case unreachable, selfConnection, unavailable, unsupportedCodec, disconnected
    case hostDisconnected, hostUpdating, firstFrame, meshJoinFailed

    var semanticKey: String { "session." + rawValue }

    var errorDescription: String? {
        VVAppLocale.string(semanticKey, table: "Session")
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

    var shouldAutoReconnect: Bool {
        switch self {
        case .disconnected, .unreachable, .hostUpdating:
            return true
        default:
            return false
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
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.utf8.count <= 4096, !trimmed.utf8.contains(0),
              var components = URLComponents(string: trimmed),
              components.scheme?.lowercased() == "vsp", components.host?.lowercased() == "pair",
              components.user == nil, components.password == nil, components.port == nil,
              components.path.isEmpty, components.fragment == nil,
              let params = components.queryItems else { throw VVSessionError.invalidInvitation }
        components.scheme = "vsp"
        components.host = "pair"
        let uri = components.string ?? trimmed
        func field(_ name: String) throws -> String {
            let all = params.filter { $0.name == name }
            guard all.count == 1, let value = all.first?.value, !value.utf8.contains(0)
            else { throw VVSessionError.invalidInvitation }
            return value
        }
        let host = try Self.endpoint(field("host"))
        // Mesh room credentials are handled locally, never forwarded to the host.
        guard !params.contains(where: { ["mesh", "room", "secret", "peers"].contains($0.name.lowercased()) })
        else { throw VVSessionError.invalidInvitation }
        let fingerprint = try field("fp").lowercased()
        let token = try field("token")
        guard Self.validKey(fingerprint), token.utf8.count == 32, token.allSatisfy(\.isHexDigit)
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
