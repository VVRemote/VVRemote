import Darwin
import Foundation

struct VVMeshConfig: Equatable {
    var enabled = false
    var networkName = ""
    var networkSecret = ""
    var useOfficialSeed = true
    var customPeers = ""
    var relayGrants = Set<String>()
    var disabledPeers = Set<String>()
    var strictP2POnly = true
    var enableIPv6 = true

    static var officialSeed: String {
        guard let ptr = vv_mesh_default_seed() else { return "" }
        return String(cString: ptr)
    }

    static func load(from defaults: UserDefaults = .standard) throws -> VVMeshConfig {
        var cfg = VVMeshConfig()
        cfg.enabled = defaults.bool(forKey: "mesh.enabled")
        cfg.networkName = defaults.string(forKey: "mesh.room") ?? ""
        cfg.networkSecret = try VVKeychain.meshSecret()
        cfg.useOfficialSeed = defaults.object(forKey: "mesh.officialSeed") as? Bool ?? true
        cfg.customPeers = defaults.string(forKey: "mesh.customPeers") ?? ""
        cfg.disabledPeers = Set(defaults.stringArray(forKey: "mesh.disabledPeers") ?? [])
        cfg.relayGrants = Set(defaults.stringArray(forKey: "mesh.relayGrants") ?? [])
        cfg.strictP2POnly = defaults.object(forKey: "mesh.strictP2P") as? Bool ?? true
        cfg.enableIPv6 = defaults.object(forKey: "mesh.ipv6") as? Bool ?? true
        return cfg
    }

    func save(to defaults: UserDefaults = .standard) throws {
        try VVKeychain.setMeshSecret(networkSecret)
        defaults.set(enabled, forKey: "mesh.enabled")
        defaults.set(networkName, forKey: "mesh.room")
        defaults.set(useOfficialSeed, forKey: "mesh.officialSeed")
        defaults.set(customPeers, forKey: "mesh.customPeers")
        defaults.set(Array(disabledPeers.intersection(customAddresses)), forKey: "mesh.disabledPeers")
        defaults.set(Array(relayGrants.intersection(customAddresses)), forKey: "mesh.relayGrants")
        defaults.set(strictP2POnly, forKey: "mesh.strictP2P")
        defaults.set(enableIPv6, forKey: "mesh.ipv6")
    }

    static func normalizePeerURI(_ raw: String) -> String? {
        let s = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !s.isEmpty, s.utf8.count <= 256,
              !s.contains(where: { $0.isWhitespace || $0 == "@" || $0 == "#" || $0 == "?" || $0 == "\\" || $0 == "\0" }),
              let range = s.range(of: "://") else { return nil }
        let scheme = s[..<range.lowerBound].lowercased()
        guard ["udp", "tcp", "ws", "wss", "http", "https", "txt", "srv"].contains(scheme),
              let url = URLComponents(string: s), let rawHost = url.host, !rawHost.isEmpty,
              url.port.map({ (1...65535).contains($0) }) ?? true,
              url.user == nil, url.password == nil, !s.contains("%") else { return nil }
        let name = rawHost.lowercased().trimmingCharacters(in: CharacterSet(charactersIn: "[]"))
        guard !name.isEmpty, !name.hasPrefix("127."), !name.hasPrefix("198.19.254."),
              name != "localhost", name != "localhost.", !name.hasSuffix(".localhost"),
              name != "::1", name != "::", !name.hasPrefix("fd56:5350:0100:"),
              !name.hasPrefix("fd56:5350:100:") else { return nil }
        let hostname = name.hasSuffix(".") ? String(name.dropLast()) : name
        let authority = hostname.contains(":") ? "[\(hostname)]" : hostname
        var port = url.port
        let transport = scheme == "udp" || scheme == "tcp"
        if transport {
            guard url.path.isEmpty || url.path == "/" else { return nil }
            if port == nil { port = 11010 }
        }
        if let seed = URLComponents(string: officialSeed), seed.host?.lowercased() == hostname {
            // No alias of the official domain may be used as a custom relay.
            return transport && seed.port == port ? officialSeed : nil
        }
        switch (scheme, port) {
        case ("ws", 80), ("http", 80), ("wss", 443), ("https", 443): port = nil
        default: break
        }
        let portText = port.map { ":\($0)" } ?? ""
        let path = url.path == "/" ? "" : url.percentEncodedPath
        return "\(scheme)://\(authority)\(portText)\(path)"
    }

    private var peerFields: [String] {
        customPeers.components(separatedBy: CharacterSet(charactersIn: ",;\n\r"))
            .map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
    }

    var customAddresses: [String] {
        var found = Set<String>()
        return peerFields.compactMap(Self.normalizePeerURI).filter {
            $0 != Self.officialSeed && found.insert($0).inserted
        }
    }

    var relayAllowed: Bool {
        enabled && !strictP2POnly && customAddresses.contains { !disabledPeers.contains($0) && relayGrants.contains($0) }
    }

    func resolvedBootstrapPeers() -> [String] {
        let official = useOfficialSeed && !Self.officialSeed.isEmpty ? [Self.officialSeed] : []
        return official + customAddresses.filter { !disabledPeers.contains($0) }
    }

    mutating func removeMissingRules() {
        let custom = customAddresses
        disabledPeers.formIntersection(custom)
        relayGrants.formIntersection(custom)
    }

    func pipeConfigJSON(hostname: String) throws -> String {
        let room = networkName.trimmingCharacters(in: .whitespacesAndNewlines)
        let peers = resolvedBootstrapPeers()
        guard !room.isEmpty, room.utf8.count <= 128,
              networkSecret.utf8.count <= 512, (1...8).contains(peers.count),
              peerFields.allSatisfy({ Self.normalizePeerURI($0) != nil }) else {
            throw VVSessionError.invalidSettings
        }
        let relayPeers = strictP2POnly ? [] : peers.filter { $0 != Self.officialSeed && relayGrants.contains($0) }
        let payload: [String: Any] = [
            "instance_name": "vvremote-ipad",
            "hostname": hostname.isEmpty ? "iPad" : String(hostname.prefix(64)),
            "network_name": room,
            "network_secret": networkSecret,
            "bootstrap_peers": peers,
            "relay_peers": relayPeers,
            "listen_port": 0,
            "enable_ipv6": enableIPv6,
            "enable_upnp": true,
            "need_p2p": true,
            "sym_hole_punching": true,
            "latency_first": true,
            "strict_p2p_only": relayPeers.isEmpty
        ]
        let data = try JSONSerialization.data(withJSONObject: payload)
        return String(decoding: data, as: UTF8.self)
    }
}

/// Parses encrypted `vsp://pair?...&bundle=vsp-relay://enc1/...` and legacy plaintext
/// `vsp://pair?...&mesh=...&room=...&secret=...&peers=...` invitations without leaking
/// room credentials onto the pairing RPC (`meshInvitation.ts` / `MeshInvitation.java` parity).
struct VVMeshInvitation: Equatable {
    let meshIP: String
    let port: UInt16
    let room: String
    let secret: String
    let servers: [String]
    let serverPins: [VVRelayServerPin]
    let cleanRequestURI: String
    let fingerprint: String

    var meshEndpoint: String { "\(meshIP):\(port)" }

    static func containsMeshParameters(_ raw: String) -> Bool {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.hasPrefix("vsp://"), let comps = URLComponents(string: trimmed),
              let items = comps.queryItems else { return false }
        let names = Set(items.map(\.name))
        return !names.isDisjoint(with: ["bundle", "mesh", "room", "secret", "peers"])
    }

    static func parse(_ raw: String, passphrase: String? = nil) throws -> VVMeshInvitation? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.hasPrefix("vsp://") else { return nil }
        guard trimmed.utf8.count <= 8192, !trimmed.utf8.contains(0),
              // Desktop URLSearchParams writes spaces as +. Decode it before %2B becomes a literal +.
              let comps = URLComponents(string: trimmed.replacingOccurrences(of: "+", with: "%20")),
              comps.scheme == "vsp", comps.host == "pair",
              comps.user == nil, comps.password == nil, comps.port == nil,
              comps.path.isEmpty, comps.fragment == nil,
              let items = comps.queryItems else { throw VVSessionError.invalidInvitation }

        let legacyKeys = ["mesh", "room", "secret", "peers"]
        let hasBundle = items.contains(where: { $0.name == "bundle" })
        let hasLegacy = legacyKeys.contains(where: { key in items.contains(where: { $0.name == key }) })
        guard hasBundle || hasLegacy else { return nil }
        guard !(hasBundle && hasLegacy) else { throw VVSessionError.invalidInvitation }

        func single(_ key: String, maxLen: Int) throws -> String {
            let matches = items.filter { $0.name == key }
            guard matches.count == 1, let value = matches[0].value,
                  value.utf8.count <= maxLen,
                  !value.unicodeScalars.contains(where: { CharacterSet.controlCharacters.contains($0) })
            else { throw VVSessionError.invalidInvitation }
            return value
        }

        let rawHost = try single("host", maxLen: 300)
        // Mesh invitations require an explicit `:port` suffix on `host`.
        guard let colon = rawHost.lastIndex(of: ":"),
              !rawHost[..<colon].contains(":") || rawHost[..<colon].hasSuffix("]"),
              rawHost[rawHost.index(after: colon)...].utf8.allSatisfy({ (48...57).contains($0) }),
              let port = UInt16(rawHost[rawHost.index(after: colon)...]), port > 0,
              (try? VVEnrollment.endpoint(rawHost)) != nil
        else { throw VVSessionError.invalidInvitation }

        let fp = try single("fp", maxLen: 64).lowercased()
        let token = try single("token", maxLen: 32)
        guard VVEnrollment.validKey(fp),
              token.utf8.count == 32, token.allSatisfy(\.isHexDigit)
        else { throw VVSessionError.invalidInvitation }

        let meshIP: String
        let room: String
        let secret: String
        let peerParts: [String]
        let serverPins: [VVRelayServerPin]

        if hasBundle {
            let bundle = try single("bundle", maxLen: 4096)
            guard let pass = passphrase, !pass.isEmpty else { throw VVSessionError.invalidInvitation }
            let decoded: VVRelayBundlePayload
            do {
                decoded = try VVRelayBundleCodec.decode(bundle, passphrase: pass)
            } catch {
                throw VVSessionError.invalidInvitation
            }
            meshIP = decoded.mesh ?? ""
            room = (decoded.room ?? "").trimmingCharacters(in: .whitespaces)
            secret = decoded.secret ?? ""
            peerParts = decoded.peers
            serverPins = decoded.servers ?? []
        } else {
            meshIP = try single("mesh", maxLen: 15)
            room = try single("room", maxLen: 128).trimmingCharacters(in: .whitespaces)
            secret = try single("secret", maxLen: 512)
            let rawPeers = try single("peers", maxLen: 1400)
            peerParts = rawPeers.split(separator: ",", omittingEmptySubsequences: false).map(String.init)
            serverPins = []
        }

        guard Self.isValidEasyTierIPv4(meshIP),
              !room.isEmpty, room.utf8.count <= 128, secret.utf8.count <= 512,
              !room.unicodeScalars.contains(where: { CharacterSet.controlCharacters.contains($0) }),
              !secret.unicodeScalars.contains(where: { CharacterSet.controlCharacters.contains($0) }),
              !peerParts.isEmpty, peerParts.count <= 8
        else { throw VVSessionError.invalidInvitation }

        var servers: [String] = []
        for part in peerParts {
            guard let normalized = VVMeshConfig.normalizePeerURI(part) else {
                throw VVSessionError.invalidInvitation
            }
            if !servers.contains(normalized) { servers.append(normalized) }
        }

        var clean = URLComponents()
        clean.scheme = "vsp"
        clean.host = "pair"
        clean.queryItems = [
            URLQueryItem(name: "host", value: "\(meshIP):\(port)"),
            URLQueryItem(name: "fp", value: fp),
            URLQueryItem(name: "token", value: token)
        ]
        guard let cleanURI = clean.string else { throw VVSessionError.invalidInvitation }
        _ = try VVEnrollment(uri: cleanURI)
        return VVMeshInvitation(meshIP: meshIP, port: port, room: room, secret: secret,
                                servers: servers, serverPins: serverPins,
                                cleanRequestURI: cleanURI, fingerprint: fp)
    }

    static func isValidEasyTierIPv4(_ ip: String) -> Bool {
        guard ip.hasPrefix("10.144.") || ip.hasPrefix("10.126.") else { return false }
        let octets = ip.split(separator: ".", omittingEmptySubsequences: false)
        guard octets.count == 4 else { return false }
        for part in octets {
            guard !part.isEmpty, !(part.count > 1 && part.first == "0"),
                  let val = Int(part), (0...255).contains(val) else { return false }
        }
        var addr = in_addr()
        return inet_pton(AF_INET, ip, &addr) == 1
    }

    func matches(_ config: VVMeshConfig) -> Bool {
        config.enabled &&
        config.networkName.trimmingCharacters(in: .whitespacesAndNewlines) == room &&
        config.networkSecret == secret &&
        Set(config.resolvedBootstrapPeers()) == Set(servers)
    }

    func appliedConfig() -> VVMeshConfig {
        VVMeshConfig(
            enabled: true,
            networkName: room,
            networkSecret: secret,
            useOfficialSeed: servers.contains(VVMeshConfig.officialSeed),
            customPeers: servers.filter { $0 != VVMeshConfig.officialSeed }.joined(separator: "\n"),
            strictP2POnly: true,
            enableIPv6: true
        )
    }
}
