import Combine
import SwiftUI
import UIKit

extension VVSessionError {
    var localizedKey: LocalizedStringKey {
        LocalizedStringKey(semanticKey)
    }
}

@MainActor
final class VVAppStore: ObservableObject {
    static let lanRefreshIntervalSeconds: UInt64 = 6

    @Published private(set) var devices: [VVDevice] = []
    @Published private(set) var discovered: [VVLanHost] = []
    @Published private(set) var loading = true
    @Published var lastError: VVSessionError?
    @Published private(set) var localeRevision: UInt = 0

    @Published var appearance: String {
        didSet {
            guard appearance != oldValue else { return }
            defaults.set(appearance, forKey: VVAppLocale.appearanceStorageKey)
            applyWindowInterfaceStyle()
        }
    }

    @Published var language: String {
        didSet {
            guard language != oldValue else { return }
            defaults.set(language, forKey: VVAppLocale.languageStorageKey)
        }
    }

    let session = VVSession()
    private let defaults: UserDefaults
    private var cancellables = Set<AnyCancellable>()
    private var lobbyLoopTask: Task<Void, Never>?
    private var lobbyPollingActive = false

    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        self.appearance = defaults.string(forKey: VVAppLocale.appearanceStorageKey) ?? "system"
        self.language = defaults.string(forKey: VVAppLocale.languageStorageKey) ?? "system"

        NotificationCenter.default.publisher(for: VVKeychain.devicesDidChangeNotification)
            .receive(on: DispatchQueue.main)
            .sink { [weak self] _ in
                guard let self else { return }
                Task { await self.reloadDevices() }
            }
            .store(in: &cancellables)

        NotificationCenter.default.publisher(for: NSLocale.currentLocaleDidChangeNotification)
            .receive(on: DispatchQueue.main)
            .sink { [weak self] _ in
                self?.localeRevision &+= 1
            }
            .store(in: &cancellables)

        applyWindowInterfaceStyle()
    }

    deinit {
        lobbyLoopTask?.cancel()
    }

    var resolvedColorScheme: ColorScheme? {
        switch appearance {
        case "dark": return .dark
        case "light": return .light
        default: return nil
        }
    }

    var resolvedLocale: Locale {
        _ = localeRevision
        return VVAppLocale.locale(for: language)
    }

    func tr(_ key: String, table: String? = nil) -> String {
        _ = localeRevision
        return VVAppLocale.string(key, table: table, preference: language, defaults: defaults)
    }

    func format(_ key: String, _ args: CVarArg...) -> String {
        _ = localeRevision
        return VVAppLocale.format(key, preference: language, defaults: defaults, args)
    }

    static func availableRoute(for device: VVDevice, discovered: [VVLanHost], mesh: VVMeshStatus) -> VVRouteTier {
        guard !device.requiresPairing else { return .unknown }
        if discovered.contains(where: { $0.id == device.id.lowercased() }) { return .lan }
        guard mesh.running else { return .unknown }
        let reachable = mesh.reachableIPv4Set
        for address in [device.meshAddress, device.address].compactMap({ $0 }) {
            guard let ip = address.split(separator: ":").first.map(String.init), reachable.contains(ip),
                  let peer = mesh.reachable_peers.first(where: { $0.virtual_ipv4 == ip })
            else { continue }
            if peer.isRelay { return .meshRelay }
            if peer.isDirect { return .meshP2P }
        }
        return .unknown
    }

    func applyWindowInterfaceStyle() {
        let style: UIUserInterfaceStyle
        switch appearance {
        case "dark": style = .dark
        case "light": style = .light
        default: style = .unspecified
        }
        for scene in UIApplication.shared.connectedScenes {
            guard let windowScene = scene as? UIWindowScene else { continue }
            for window in windowScene.windows where window.overrideUserInterfaceStyle != style {
                window.overrideUserInterfaceStyle = style
            }
        }
    }

    func setLobbyActive(_ active: Bool) {
        guard lobbyPollingActive != active else { return }
        lobbyPollingActive = active
        lobbyLoopTask?.cancel()
        lobbyLoopTask = nil
        guard active else { return }

        // Update checks can take seconds offline and must never delay LAN discovery.
        Task { await VVAppUpdater.shared.precheckIfNeeded() }
        lobbyLoopTask = Task { @MainActor [weak self] in
            await self?.reloadDevices()
            var initial = true
            while !Task.isCancelled, self != nil {
                await self?.refreshLanPresenceOnce(prewarm: initial)
                initial = false
                do {
                    try await Task.sleep(nanoseconds: Self.lanRefreshIntervalSeconds * 1_000_000_000)
                } catch {
                    break
                }
            }
        }
    }

    func reloadDevices() async {
        defer { loading = false }
        do {
            let loaded = try await session.devices()
            if devices != loaded {
                devices = loaded
            }
        } catch is CancellationError {
        } catch let err as VVSessionError {
            lastError = err
        } catch {
            lastError = .keychain
        }
    }

    func manualRefresh() async {
        await reloadDevices()
        await refreshLanPresenceOnce(prewarm: true)
    }

    func forget(_ device: VVDevice) async {
        do {
            try await session.forget(device)
            await reloadDevices()
        } catch let err as VVSessionError {
            lastError = err
        } catch {
            lastError = .keychain
        }
    }

    func edit(_ updated: VVDevice) async {
        do {
            try await session.updateDevice(updated)
            await reloadDevices()
        } catch {
            lastError = error as? VVSessionError ?? .keychain
        }
    }

    private func refreshLanPresenceOnce(prewarm: Bool) async {
        guard lobbyPollingActive, !Task.isCancelled else { return }
        let peers = VVMeshService.shared.status.reachable_peers
        var paired = [String]()
        for device in devices where !device.requiresPairing {
            paired.append(device.address)
            if let address = device.lanAddress { paired.append(address) }
            let addr = device.meshAddress ?? device.address
            if let ip = addr.split(separator: ":").first,
               let peer = peers.first(where: { $0.isDirect && $0.virtual_ipv4 == String(ip) }),
               let lan = peer.underlay_lan_ipv4 { paired.append(lan) }
        }
        let found = await VVLanDiscovery.scan(timeoutMs: 320, paired: paired)
        guard lobbyPollingActive, !Task.isCancelled else { return }
        let changed = discovered != found
        if changed { discovered = found }
        if !devices.isEmpty, !found.isEmpty,
           let updated = await session.syncPairedAddresses(with: found), !Task.isCancelled,
           devices != updated {
            devices = updated
        }
        guard lobbyPollingActive, !Task.isCancelled, prewarm || changed else { return }
        session.prewarm(devices, reachableMeshIPs: VVMeshService.shared.status.reachableIPv4Set)
    }
}

private struct VVAppEnvironmentModifier: ViewModifier {
    @ObservedObject var store: VVAppStore

    func body(content: Content) -> some View {
        content
            .environmentObject(store)
            .environment(\.locale, store.resolvedLocale)
            .preferredColorScheme(store.resolvedColorScheme)
    }
}

extension View {
    func vvAppEnvironment(_ store: VVAppStore) -> some View {
        modifier(VVAppEnvironmentModifier(store: store))
    }
}
