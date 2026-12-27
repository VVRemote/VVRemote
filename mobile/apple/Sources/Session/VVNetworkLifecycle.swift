import Combine
import Foundation
import Network

/// Tracks iPadOS network interface transitions (`NWPathMonitor`: Wi-Fi <-> Cellular <-> Ethernet)
/// and foreground wakeups so EasyTier v2.7.2 refreshes P2P routes and active QUIC streams migrate smoothly.
@MainActor
final class VVNetworkLifecycle: ObservableObject {
    static let shared = VVNetworkLifecycle()

    @Published private(set) var isConnected = true
    @Published private(set) var isExpensive = false
    @Published private(set) var generation: UInt64 = 1

    private let monitor = NWPathMonitor()
    private let queue = DispatchQueue(label: "vv.ipad.netmonitor", qos: .utility)
    private var lastSignature = ""
    private var epoch: UInt32 = 0
    private var handlers: [UUID: (UInt64, UInt32) -> Void] = [:]

    private init() {
        monitor.pathUpdateHandler = { [weak self] path in
            let sig = Self.signature(for: path)
            let connected = path.status == .satisfied
            let expensive = path.isExpensive || path.isConstrained || path.usesInterfaceType(.cellular)
            Task { @MainActor [weak self] in
                self?.handlePath(signature: sig, connected: connected, expensive: expensive)
            }
        }
        monitor.start(queue: queue)
    }

    func observeHandover(_ handler: @escaping (UInt64, UInt32) -> Void) -> UUID {
        let id = UUID()
        handlers[id] = handler
        return id
    }

    func removeObserver(_ id: UUID) {
        handlers.removeValue(forKey: id)
    }

    func notifyForegroundResume() {
        // A scene activation alone is not a path change. Do not rotate a live socket.
        let mesh = VVMeshService.shared
        if mesh.config.enabled { Task { _ = await mesh.pollOnce() } }
    }

    private func handlePath(signature: String, connected: Bool, expensive: Bool) {
        isConnected = connected
        isExpensive = expensive
        guard !lastSignature.isEmpty else {
            lastSignature = signature
            return
        }
        guard signature != lastSignature, connected else {
            lastSignature = signature
            return
        }
        lastSignature = signature
        epoch &+= 1
        if epoch == 0 { epoch = 1 }
        generation = VVNetworkMonitor.generationHint(epoch: epoch, metered: expensive)
        VVMeshService.shared.refreshRoutes()
        for handler in Array(handlers.values) {
            handler(generation, epoch)
        }
    }

    private nonisolated static func signature(for path: NWPath) -> String {
        let used = path.availableInterfaces.filter { path.usesInterfaceType($0.type) }
        let ifaces = used.map { "\($0.name):\($0.type)" }
        let sig = VVNetworkMonitor.signature(status: path.status, interfaces: ifaces,
                                             expensive: path.isExpensive, constrained: path.isConstrained)
        return "\(sig)|\(path.supportsIPv4)|\(path.supportsIPv6)"
    }
}
