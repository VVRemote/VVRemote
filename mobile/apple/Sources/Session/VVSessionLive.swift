import Foundation

/// Privacy Screen is a host lock. A curtain command is only a request. In
/// particular, the lock bit alone never attests to a visible curtain.
struct VVHostPrivacy: Equatable {
    let supported: Bool
    let locked: Bool
    let curtainVisible: Bool?
    let curtainRequested: Bool
    let displayMismatch: Bool

    init(_ mode: UInt64) {
        supported = mode != 0 && mode & (1 << 49) == 0
        locked = mode & (1 << 48) != 0
        curtainVisible = mode & (1 << 50) == 0 ? nil : mode & (1 << 51) != 0
        curtainRequested = mode & (1 << 52) != 0
        displayMismatch = mode & (1 << 54) != 0
    }

    func canRecover(awaiting: Bool, route: VVRouteTier) -> Bool {
        supported && locked && awaiting && route != .unknown && route != .relayBlocked
    }

    func accepts(_ settings: VVStreamSettings) -> Bool {
        if settings.privacyScreen { return supported && locked }
        return !settings.privacyCurtain || supported
    }
}

/// Each playback has its own gate. Only time spent in the confirmation
/// dialog can extend the wait indefinitely. Network calls stay bounded.
final class VVPrivacyRecovery {
    private let lock = NSLock()
    private var holding = false
    private var renew = false

    func begin() {
        lock.withLock { holding = true }
    }

    func finish() {
        lock.withLock {
            if holding { renew = true }
            holding = false
        }
    }

    func restartClock() { lock.withLock { renew = true } }

    func holdDeadline() -> Bool {
        lock.withLock {
            if holding { return true }
            defer { renew = false }
            return renew
        }
    }
}

struct VVLiveState: Equatable {
    let client: UInt64
    let privacy: VVHostPrivacy
    let curtainPreference: Bool
    let microphone: VVMicrophoneState
    let microphoneNegotiated: Bool

    var wantsCurtain: Bool { privacy.locked || curtainPreference || privacy.curtainRequested }
    var curtainMissing: Bool { wantsCurtain && privacy.curtainVisible == false }

    func microphoneSwitch(saved: Bool) -> Bool {
        guard microphoneNegotiated else { return saved }
        return microphone == .capturing || microphone == .requesting || microphone == .suspended
    }
}

extension VVMeshConfig {
    func permitsSessionRelay(on route: VVRouteTier, status: VVMeshStatus, busy: Bool) -> Bool {
        // The pipe independently enforces both endpoints' per-server grants.
        !busy && status.running && !status.strict_p2p_only && relayAllowed &&
            (route == .meshP2P || route == .meshRelay || route == .relayBlocked)
    }
}

extension VVSession {
    var liveState: VVLiveState? {
        guard let stream else { return nil }
        return VVLiveState(client: stream.client, privacy: VVHostPrivacy(vv_host_display_mode(stream.client)),
                           curtainPreference: stream.currentSettings.privacyCurtain,
                           microphone: stream.microphone.state,
                           microphoneNegotiated: stream.microphone.negotiated)
    }

    func beginRecovery(client: UInt64, route: VVRouteTier) -> Bool {
        guard let stream, stream.client == client,
              VVHostPrivacy(vv_host_display_mode(client)).canRecover(
                awaiting: stream.awaitingFirstFrame, route: route) else { return false }
        stream.privacyRecovery.begin()
        return true
    }

    func finishRecovery(client: UInt64) {
        guard let stream, stream.client == client else { return }
        stream.privacyRecovery.finish()
    }

    func setPrivacyScreen(_ enabled: Bool, client: UInt64, startupRecovery: Bool) async -> Bool {
        (try? await perform { [self] in
            guard let stream, stream.client == client, stream.allowsLiveChange else { return false }
            let host = VVHostPrivacy(vv_host_display_mode(client))
            guard host.supported, host.locked != enabled else { return false }
            if startupRecovery {
                let route = VVRouteTier(rawValue: vv_route_cost(client)) ?? .unknown
                guard !enabled, host.canRecover(awaiting: stream.awaitingFirstFrame, route: route) else { return false }
                stream.privacyRecovery.restartClock()
            }
            let restore = !startupRecovery && stream.currentSettings.privacyCurtain
            guard activeClient == client,
                  vv_set_privacy_screen(client, enabled ? 1 : 0, restore ? 1 : 0) == 0,
                  activeClient == client, VVHostPrivacy(vv_host_display_mode(client)).locked == enabled
            else { return false }
            stream.rememberPrivacy(screen: enabled, curtain: startupRecovery ? false : nil)
            if startupRecovery { stream.privacyRecovery.restartClock() }
            stream.requestRepair()
            return true
        }) ?? false
    }

    func setPrivacyCurtain(_ enabled: Bool, client: UInt64) async -> Bool {
        (try? await perform { [self] in
            guard let stream, stream.client == client, stream.allowsLiveChange else { return false }
            let host = VVHostPrivacy(vv_host_display_mode(client))
            guard host.supported, !host.locked, activeClient == client,
                  vv_set_privacy_curtain(client, enabled ? 1 : 0) == 0,
                  activeClient == client else { return false }
            stream.rememberPrivacy(curtain: enabled)
            return true
        }) ?? false
    }

    @MainActor func setRelayConsent(_ allowed: Bool, client: UInt64, tier: VVRouteTier) async -> Bool {
        if allowed {
            let mesh = VVMeshService.shared
            guard mesh.config.permitsSessionRelay(on: tier, status: mesh.status, busy: mesh.busy) else { return false }
        }
        return (try? await perform { [self] in
            guard let stream, stream.client == client else { return false }
            if allowed {
                guard stream.allowsLiveChange, vv_route_cost(client) == tier.rawValue else { return false }
            }
            let limit = stream.currentSettings.effectiveBitrateKbps(
                forAddress: "", routeCost: VVRouteTier.meshRelay.rawValue)
            guard vv_set_relay_policy(client, allowed ? 1 : 0, UInt32(clamping: limit), nil) == 0,
                  activeClient == client else { return false }
            if allowed { stream.requestRepair() }
            return true
        }) ?? false
    }
}
