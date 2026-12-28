import SwiftUI

/// Only changed values are stored per verified paired device. The old application defaults
/// remain the backing store, so unchanged fields immediately follow global choices.
final class VVDeviceOptions: ObservableObject {
    enum Option: String, CaseIterable, Identifiable {
        case size = "video.size", rate = "video.rate", codec = "video.codec"
        case p2pSize = "video.p2pSize", p2pRate = "video.p2pRate"
        case relaySize = "video.relaySize", relayRate = "video.relayRate"
        case localMbps = "video.mbps", remoteMbps = "video.remoteMbps", relayMbps = "video.relayMbps"
        case display = "video.displayMode", stretch = "video.stretch", hdr = "video.hdr10"
        case privacyScreen = "video.privacyScreen", privacyCurtain = "video.privacyCurtain"
        case cursor = "video.localCursor", audio = "audio.mode", mic = "audio.mic"
        case virtualMouse = "input.virtualMouse"
        case gamepad = "input.gamepad", gamepadVibration = "input.gamepadVibration"
        case trackpad = "input.trackpad", relative = "input.relativeMouse", gain = "input.sensitivity"
        case accelerate = "input.accelerate", caps = "input.capsEsc", clipboard = "clipboard.sync"
        case sendClipboard = "clipboard.autoSend"
        case hud = "stream.hud", experiments = "video.experiments", pip = "video.pip"
        var id: String { rawValue }
        var label: LocalizedStringKey {
            switch self {
            case .size: "net.lanSize"
            case .rate: "net.lanRate"
            case .p2pSize: "net.p2pSize"
            case .p2pRate: "net.p2pRate"
            case .relaySize: "net.relaySize"
            case .relayRate: "net.relayRate"
            case .codec: "settings.codec"
            case .localMbps: "net.lanBitrate"
            case .remoteMbps: "settings.remoteBitrate"
            case .relayMbps: "settings.relayLimit"
            case .display: "settings.displayMode"
            case .privacyScreen: "stream.privacyScreen"
            case .privacyCurtain: "live.curtain"
            case .stretch: "settings.stretch"
            case .hdr: "settings.hdr10"
            case .cursor: "settings.localCursor"
            case .audio: "settings.audioRoute"
            case .mic: "settings.micUplink"
            case .virtualMouse: "mouse.virtual"
            case .gamepad: "gamepad.enabled"
            case .gamepadVibration: "gamepad.vibration"
            case .trackpad: "stream.trackpad"
            case .relative: "stream.relativeMouse"
            case .gain: "settings.trackpadSensitivity"
            case .accelerate: "settings.trackpadAccel"
            case .caps: "settings.capsEsc"
            case .clipboard: "transfer.autoReceive"
            case .sendClipboard: "transfer.autoSend"
            case .hud: "stream.hud"
            case .experiments: "exp.title"
            case .pip: "settings.pictureInPicture"
            }
        }
    }

    private let defaults: UserDefaults
    private let key: String?
    private let cacheLock = NSLock()
    private var cachedLocal: [String: Any]?
    private var cacheGeneration: UInt64 = 0
    private var defaultsObserver: NSObjectProtocol?
    let deviceID: String?
    @Published private var revision = 0

    init(_ deviceID: String? = nil, defaults: UserDefaults = .standard) {
        self.deviceID = deviceID?.lowercased()
        self.key = deviceID.map { Self.storageKey($0) }
        self.defaults = defaults
        if self.key != nil {
            self.defaultsObserver = NotificationCenter.default.addObserver(
                forName: UserDefaults.didChangeNotification,
                object: defaults,
                queue: nil
            ) { [weak self] _ in
                guard let self else { return }
                self.cacheLock.withLock {
                    self.cacheGeneration &+= 1
                    self.cachedLocal = nil
                }
            }
        }
    }

    deinit {
        if let defaultsObserver {
            NotificationCenter.default.removeObserver(defaultsObserver)
        }
    }

    private static func storageKey(_ id: String) -> String { "stream.host." + id.lowercased() }

    static func forget(_ id: String, defaults: UserDefaults = .standard) {
        defaults.removeObject(forKey: storageKey(id))
    }

    private var local: [String: Any] {
        guard let key else { return [:] }
        // The session worker may forget a device while the lobby is reading it.
        // Never install a snapshot obtained before a concurrent defaults notification.
        while true {
            let (cached, generation) = cacheLock.withLock { (cachedLocal, cacheGeneration) }
            if let cached { return cached }
            let loaded = defaults.dictionary(forKey: key) ?? [:]
            if cacheLock.withLock({
                guard cacheGeneration == generation else { return false }
                cachedLocal = loaded
                return true
            }) { return loaded }
        }
    }
    var overrides: [Option] {
        let values = local
        return Option.allCases.filter { values[$0.rawValue] != nil }
    }

    func value<T>(_ option: Option, _ fallback: T) -> T {
        if let explicit = local[option.rawValue] as? T { return explicit }
        if let base = defaults.object(forKey: option.rawValue) as? T { return base }
        if option == .display, defaults.bool(forKey: "video.virtual"), let legacy = 2 as? T { return legacy }
        if option == .audio, defaults.object(forKey: "audio.enabled") as? Bool == false,
           let legacy = 1 as? T { return legacy }
        return fallback
    }

    func binding<T>(_ option: Option, _ fallback: T) -> Binding<T> {
        Binding(get: { self.value(option, fallback) }, set: { self.set(option, $0) })
    }

    func set<T>(_ option: Option, _ value: T) {
        if key == nil {
            defaults.set(value, forKey: option.rawValue)
            revision &+= 1
        } else {
            updateLocal { $0[option.rawValue] = value }
        }
    }

    func follow(_ options: [Option]) {
        updateLocal { values in for item in options { values.removeValue(forKey: item.rawValue) } }
    }

    func resetStreamDefaults() {
        guard key == nil else { return }
        // Keep device overrides, pairing, network rules and application preferences intact.
        for item in Option.allCases { defaults.removeObject(forKey: item.rawValue) }
        defaults.removeObject(forKey: "video.virtual")
        defaults.removeObject(forKey: "audio.enabled")
        revision &+= 1
    }

    var experimentMask: UInt32 {
        get { UInt32(truncatingIfNeeded: value(.experiments, 0)) & VVStreamSettings.clientExperiments }
        set { set(.experiments, Int(newValue & VVStreamSettings.clientExperiments)) }
    }

    func savePrivacy(screen: Bool, curtain: Bool? = nil) {
        updateLocal { values in
            values[Option.privacyScreen.rawValue] = screen
            if let curtain { values[Option.privacyCurtain.rawValue] = curtain }
        }
    }

    private func updateLocal(_ edit: (inout [String: Any]) -> Void) {
        guard let key else { return }
        var values = local
        edit(&values)
        if values.isEmpty { defaults.removeObject(forKey: key) }
        else { defaults.set(values, forKey: key) }
        cacheLock.withLock {
            cacheGeneration &+= 1
            cachedLocal = values
        }
        revision &+= 1
    }

    func scale(virtual: Bool) -> Int? { local[virtual ? "dpi.virtual" : "dpi.physical"] as? Int }
    func saveScale(_ value: Int?, virtual: Bool) {
        updateLocal { $0[virtual ? "dpi.virtual" : "dpi.physical"] = value }
    }

    var viewport: VVViewport {
        guard let stored = local["viewport"] as? [Double], stored.count == 3 else { return .init() }
        return VVViewport(zoom: stored[0], center: CGPoint(x: stored[1], y: stored[2]))
    }

    func saveViewport(_ view: VVViewport) {
        updateLocal { values in
            values["viewport"] = view.zoom > 1 ? [Double(view.zoom), Double(view.center.x), Double(view.center.y)] : nil
        }
    }
}

/// Normalized focal point survives rotations, aspect changes and resizes.
struct VVViewport: Equatable {
    var zoom: CGFloat
    var center: CGPoint

    init(zoom: CGFloat = 1, center: CGPoint = CGPoint(x: 0.5, y: 0.5)) {
        self.zoom = zoom.isFinite ? min(8, max(1, zoom)) : 1
        self.center = CGPoint(x: Self.unit(center.x), y: Self.unit(center.y))
    }

    private static func unit(_ v: CGFloat) -> CGFloat { v.isFinite ? max(0, min(1, v)) : 0.5 }

    func rect(frame: CGSize, bounds: CGRect, stretch: Bool) -> CGRect {
        let base = InputMapping.viewport(frame: frame, in: bounds, stretch: stretch)
        guard zoom > 1, !base.isEmpty else { return base }
        let w = base.width * zoom, h = base.height * zoom
        let x = w <= bounds.width ? bounds.midX - w/2 : min(bounds.minX, max(bounds.maxX-w, bounds.midX-center.x*w))
        let y = h <= bounds.height ? bounds.midY - h/2 : min(bounds.minY, max(bounds.maxY-h, bounds.midY-center.y*h))
        return CGRect(x: x, y: y, width: w, height: h)
    }
}
