import Darwin
import Foundation

struct VVLanHost: Identifiable, Equatable {
    let id: String // Ed25519 64-hex public key
    let name: String
    let ip: String
    let quicPort: UInt16
    let virtualDisplayCapable: Bool
    // Elapsed time to the first VSPD1 response in this discovery round. No
    // separate ping or new destination. This includes host response time.
    var responseUs: UInt64?

    var endpoint: String { "\(ip):\(quicPort)" }

    func sameRoute(as other: Self) -> Bool {
        id == other.id && ip == other.ip && quicPort == other.quicPort
    }
}

/// Discovers VSP/1 hosts on the physical LAN via UDP `47998` (`VSPD1_DISCOVER` -> `VSPD1` JSON)
/// and transmits 102-byte IEEE 802.3 Wake-on-LAN magic packets.
enum VVLanDiscovery {
    static let beaconPort: UInt16 = 47998
    static let multicastIPv4 = "239.255.86.83"
    private static let discoverMagic = Array("VSPD1_DISCOVER".utf8)

    private struct Announcement: Decodable {
        let magic: String
        let host_name: String
        let ed25519_pubkey_hex: String
        let quic_port: Int
        let virtual_display_capable: Bool?
        let virtual_display_driver_ready: Bool?
    }

    static func parseAnnouncement(_ data: Data, senderIP: String) -> VVLanHost? {
        guard data.count <= 2048,
              let decoded = try? JSONDecoder().decode(Announcement.self, from: data),
              decoded.magic == "VSPD1",
              (1...65535).contains(decoded.quic_port) else { return nil }
        let fp = decoded.ed25519_pubkey_hex.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard VVEnrollment.validKey(fp), !senderIP.isEmpty else { return nil }
        let label = decoded.host_name.trimmingCharacters(in: .whitespacesAndNewlines)
        let vda = (decoded.virtual_display_capable ?? false) || (decoded.virtual_display_driver_ready ?? false)
        return VVLanHost(
            id: fp,
            name: label.isEmpty ? senderIP : String(label.prefix(128)),
            ip: senderIP,
            quicPort: UInt16(decoded.quic_port),
            virtualDisplayCapable: vda
        )
    }

    // A development signature may not allow multicast. Target only known paired
    // private IPv4 addresses on a directly attached interface, never a subnet range.
    static func pairedTargets(_ endpoints: [String], local: UInt32, mask: UInt32) -> Set<String> {
        guard mask != 0, mask != UInt32.max else { return [] }
        let network = local & mask
        let broadcast = network | ~mask
        var targets = Set<String>()
        for endpoint in endpoints {
            let parts = endpoint.split(separator: ":", omittingEmptySubsequences: false)
            guard parts.count == 1 || (parts.count == 2 && (UInt16(parts[1]) ?? 0) > 0) else { continue }
            let host = String(parts[0])
            let octets = host.split(separator: ".", omittingEmptySubsequences: false)
            guard octets.count == 4 else { continue }
            let bytes = octets.compactMap { UInt8($0) }
            guard bytes.count == 4, bytes.map({ String($0) }).joined(separator: ".") == host,
                  VVStreamSettings.isLikelyLocalAddress(host), bytes[0] != 127 else { continue }
            let ip = bytes.reduce(UInt32(0)) { ($0 << 8) | UInt32($1) }
            if ip & mask == network && ip != network && ip != broadcast && ip != local {
                targets.insert(host)
            }
        }
        return targets
    }

    static func scan(timeoutMs: Int = 650, paired: [String] = []) async -> [VVLanHost] {
        await withCheckedContinuation { cont in
            DispatchQueue.global(qos: .utility).async {
                cont.resume(returning: scanBlocking(timeoutMs: timeoutMs, paired: paired))
            }
        }
    }

    static func scanBlocking(timeoutMs: Int, paired: [String] = []) -> [VVLanHost] {
        let fd = socket(AF_INET, SOCK_DGRAM, Int32(IPPROTO_UDP))
        guard fd >= 0 else { return [] }
        defer { close(fd) }

        var yes: Int32 = 1
        _ = setsockopt(fd, SOL_SOCKET, SO_BROADCAST, &yes, socklen_t(MemoryLayout<Int32>.size))
        _ = setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &yes, socklen_t(MemoryLayout<Int32>.size))

        var bindAddr = sockaddr_in()
        bindAddr.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
        bindAddr.sin_family = sa_family_t(AF_INET)
        bindAddr.sin_port = 0
        bindAddr.sin_addr.s_addr = 0
        let bound = withUnsafePointer(to: &bindAddr) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                bind(fd, $0, socklen_t(MemoryLayout<sockaddr_in>.size))
            }
        }
        guard bound == 0 else { return [] }

        var targets = Set<String>([multicastIPv4, "255.255.255.255"])
        targets.formUnion(interfaceTargets(paired: paired))

        let firstSendNs = DispatchTime.now().uptimeNanoseconds
        var sent = false
        for target in targets {
            if sendUDP(fd: fd, host: target, port: beaconPort, bytes: discoverMagic) { sent = true }
        }
        guard sent else { return [] }

        let startNs = DispatchTime.now().uptimeNanoseconds
        let durationNs = UInt64(min(5000, max(100, timeoutMs))) * 1_000_000
        let deadlineNs = startNs &+ durationNs
        var found: [String: VVLanHost] = [:]
        var buf = [UInt8](repeating: 0, count: 2049)

        while true {
            let now = DispatchTime.now().uptimeNanoseconds
            // Stop once less than 1 ms remains so SO_RCVTIMEO is never {0, 0} (infinite wait on BSD).
            guard now < deadlineNs, deadlineNs - now >= 1_000_000 else { break }
            let remainingNs = deadlineNs - now
            let sec = Int(remainingNs / 1_000_000_000)
            let usec = max(Int32(1_000), Int32((remainingNs % 1_000_000_000) / 1_000))
            var tv = timeval(tv_sec: sec, tv_usec: sec == 0 ? usec : Int32((remainingNs % 1_000_000_000) / 1_000))
            guard setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &tv, socklen_t(MemoryLayout<timeval>.size)) == 0 else { break }

            var peer = sockaddr_in()
            var peerLen = socklen_t(MemoryLayout<sockaddr_in>.size)
            let n = buf.withUnsafeMutableBytes { raw in
                withUnsafeMutablePointer(to: &peer) { ptr in
                    ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { sa in
                        recvfrom(fd, raw.baseAddress, raw.count, 0, sa, &peerLen)
                    }
                }
            }
            if n <= 0 { break }
            let elapsedUs = (DispatchTime.now().uptimeNanoseconds - firstSendNs) / 1000
            var ipBuf = [CChar](repeating: 0, count: Int(INET_ADDRSTRLEN))
            guard inet_ntop(AF_INET, &peer.sin_addr, &ipBuf, socklen_t(INET_ADDRSTRLEN)) != nil else { continue }
            let sender = String(cString: ipBuf)
            if var host = parseAnnouncement(Data(buf[0..<n]), senderIP: sender) {
                // Preserve existing candidate selection when the same computer
                // answers from several interfaces, ignoring duplicate timings.
                if let previous = found[host.id], previous.sameRoute(as: host) {
                    host.responseUs = previous.responseUs
                } else {
                    host.responseUs = elapsedUs
                }
                found[host.id] = host
            }
        }
        return found.values.sorted { $0.name.localizedCaseInsensitiveCompare($1.name) == .orderedAscending }
    }

    static func magicPacket(macAddress: String) -> [UInt8]? {
        let cleaned = macAddress
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .replacingOccurrences(of: "-", with: ":")
        let parts = cleaned.split(separator: ":", omittingEmptySubsequences: false)
        guard parts.count == 6 else { return nil }
        var mac: [UInt8] = []
        mac.reserveCapacity(6)
        for part in parts {
            guard part.utf8.count == 2, part.allSatisfy({ $0.isHexDigit }), let byte = UInt8(part, radix: 16) else { return nil }
            mac.append(byte)
        }
        var packet = [UInt8](repeating: 0xFF, count: 6)
        packet.reserveCapacity(102)
        for _ in 0..<16 { packet.append(contentsOf: mac) }
        return packet
    }

    @discardableResult
    static func sendWakeOnLan(macAddress: String) -> Bool {
        guard let packet = magicPacket(macAddress: macAddress) else { return false }
        let fd = socket(AF_INET, SOCK_DGRAM, Int32(IPPROTO_UDP))
        guard fd >= 0 else { return false }
        defer { close(fd) }
        var yes: Int32 = 1
        _ = setsockopt(fd, SOL_SOCKET, SO_BROADCAST, &yes, socklen_t(MemoryLayout<Int32>.size))
        var targets = Set<String>(["255.255.255.255"])
        targets.formUnion(interfaceTargets(paired: []))
        var sent = false
        for target in targets {
            if sendUDP(fd: fd, host: target, port: 9, bytes: packet) { sent = true }
        }
        return sent
    }

    @discardableResult
    private static func sendUDP(fd: Int32, host: String, port: UInt16, bytes: [UInt8]) -> Bool {
        var dst = sockaddr_in()
        dst.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
        dst.sin_family = sa_family_t(AF_INET)
        dst.sin_port = port.bigEndian
        guard inet_pton(AF_INET, host, &dst.sin_addr) == 1 else { return false }
        let sent = bytes.withUnsafeBytes { raw in
            withUnsafePointer(to: &dst) { ptr in
                ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { sa in
                    sendto(fd, raw.baseAddress, raw.count, 0, sa, socklen_t(MemoryLayout<sockaddr_in>.size))
                }
            }
        }
        return sent == bytes.count
    }

    private static func interfaceTargets(paired: [String]) -> Set<String> {
        var ifaddr: UnsafeMutablePointer<ifaddrs>?
        guard getifaddrs(&ifaddr) == 0, let first = ifaddr else { return [] }
        defer { freeifaddrs(first) }
        var results = Set<String>()
        var cursor: UnsafeMutablePointer<ifaddrs>? = first
        while let current = cursor {
            defer { cursor = current.pointee.ifa_next }
            let flags = Int32(current.pointee.ifa_flags)
            guard (flags & IFF_UP) != 0, (flags & IFF_LOOPBACK) == 0, (flags & IFF_BROADCAST) != 0,
                  let addr = current.pointee.ifa_addr, addr.pointee.sa_family == sa_family_t(AF_INET),
                  let dst = current.pointee.ifa_dstaddr else { continue }
            let name = String(cString: current.pointee.ifa_name)
            if name.hasPrefix("utun") || name.hasPrefix("ipsec") || name.hasPrefix("ppp") { continue }
            if !paired.isEmpty, let mask = current.pointee.ifa_netmask {
                let localIP = addr.withMemoryRebound(to: sockaddr_in.self, capacity: 1) {
                    UInt32(bigEndian: $0.pointee.sin_addr.s_addr)
                }
                let netmask = mask.withMemoryRebound(to: sockaddr_in.self, capacity: 1) {
                    UInt32(bigEndian: $0.pointee.sin_addr.s_addr)
                }
                results.formUnion(pairedTargets(paired, local: localIP, mask: netmask))
            }
            var sin = dst.withMemoryRebound(to: sockaddr_in.self, capacity: 1) { $0.pointee }
            var buf = [CChar](repeating: 0, count: Int(INET_ADDRSTRLEN))
            if inet_ntop(AF_INET, &sin.sin_addr, &buf, socklen_t(INET_ADDRSTRLEN)) != nil {
                let ip = String(cString: buf)
                results.insert(ip)
            }
        }
        return results
    }
}
