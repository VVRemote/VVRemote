import SwiftUI

enum VVPrivacyChange: Equatable {
    case screen(Bool), curtain(Bool), startupRecovery

    func save(to options: VVDeviceOptions) {
        guard options.deviceID != nil else { return }
        switch self {
        case .screen(let enabled): options.savePrivacy(screen: enabled)
        case .curtain(let enabled): options.set(.privacyCurtain, enabled)
        case .startupRecovery: options.savePrivacy(screen: false, curtain: false)
        }
    }
}

@MainActor struct VVStartupPrivacyRecovery: View {
    @ObservedObject var connection: StreamConnection
    let options: VVDeviceOptions
    let client: UInt64
    @State private var asking = false
    @Environment(\.scenePhase) private var scenePhase

    var body: some View {
        VStack(spacing: 8) {
            Text("live.locked").font(.callout)
            Button("live.releaseBoth", role: .destructive) {
                guard scenePhase == .active, connection.recoveryClient == client,
                      connection.session.beginRecovery(client: client, route: connection.capabilities.routeTier)
                else { return }
                asking = true
            }.buttonStyle(.bordered).disabled(connection.applying)
        }
        .alert("live.restoreTitle", isPresented: $asking) {
            Button("live.releaseBoth", role: .destructive) {
                finish()
                guard scenePhase == .active, connection.recoveryClient == client else { return }
                connection.changePrivacy(.startupRecovery, client: client, options: options)
            }
            Button("action.cancel", role: .cancel) { finish() }
        } message: { Text("live.restoreWarning") }
        .onChange(of: asking) { if !asking { finish() } }
        .onDisappear { finish() }
    }

    private func finish() {
        connection.session.finishRecovery(client: client)
    }
}

@MainActor struct VVLiveControls: View {
    @ObservedObject var connection: StreamConnection
    @ObservedObject var options: VVDeviceOptions
    let live: VVLiveState
    @State private var releasing: VVPrivacyChange?
    @Environment(\.scenePhase) private var scenePhase

    private var locked: Bool { live.privacy.locked }
    private var busy: Bool { connection.applying || connection.linkHealth != .healthy }
    private var releaseVisible: Binding<Bool> {
        Binding(get: { releasing != nil }, set: { if !$0 { releasing = nil } })
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            if live.privacy.supported {
                Toggle("stream.privacyScreen", isOn: Binding(get: { locked }, set: { enabled in
                    if enabled { connection.changePrivacy(.screen(true), client: live.client, options: options) }
                    else { releasing = .screen(false) }
                })).disabled(busy)
                Toggle("live.curtain", isOn: Binding(get: { live.wantsCurtain }, set: { enabled in
                    if enabled { connection.changePrivacy(.curtain(true), client: live.client, options: options) }
                    else { releasing = .curtain(false) }
                })).disabled(locked || busy)
                curtainStatus.font(.footnote)
                if locked { Text("live.locked").font(.footnote).foregroundStyle(.secondary) }
            } else {
                Text("live.noPrivacy").font(.footnote).foregroundStyle(.secondary)
            }
            audioRoute
            microphone
            if connection.relayGranted || connection.mayGrantRelay {
                Toggle("live.relay", isOn: Binding(get: { connection.relayGranted }, set: {
                    connection.changeRelay($0, client: live.client)
                })).disabled(connection.applying || (busy && !connection.relayGranted))
                Text("live.relayHelp").font(.footnote).foregroundStyle(.secondary)
            } else if connection.capabilities.routeTier == .relayBlocked {
                Text("live.relayUnavailable").font(.footnote).foregroundStyle(.secondary)
            }
        }
        .alert("live.releaseTitle", isPresented: releaseVisible, presenting: releasing) { change in
            let releaseBoth = change == .screen(false) && !live.curtainPreference
            let title: LocalizedStringKey = releaseBoth ? "live.releaseBoth" : "live.release"
            Button(title, role: .destructive) {
                guard scenePhase == .active else { return }
                connection.changePrivacy(change, client: live.client, options: options)
            }
            Button("action.cancel", role: .cancel) {}
        } message: { change in
            if change == .screen(false) && live.curtainPreference {
                Text("live.keepCurtainWarning")
            } else {
                Text("live.releaseWarning")
            }
        }
    }

    @ViewBuilder private var curtainStatus: some View {
        if let visible = live.privacy.curtainVisible {
            if visible {
                Label("live.curtainVisible", systemImage: "checkmark.circle")
            } else if live.curtainMissing {
                Label("live.curtainMissing", systemImage: "exclamationmark.triangle").foregroundStyle(.orange)
            } else {
                Text("live.curtainOff").foregroundStyle(.secondary)
            }
        } else {
            Text("live.curtainUnknown").foregroundStyle(.secondary)
        }
    }

    private var audioRoute: some View {
        Picker("settings.audioRoute", selection: Binding(get: { locked ? 0 : options.value(.audio, 0) }, set: { value in
            connection.apply {
                guard live.client == connection.session.activeClient,
                      let mode = VVAudioOutputMode(rawValue: value),
                      await connection.session.setAudioOutputMode(mode),
                      live.client == connection.session.activeClient else { return false }
                options.set(.audio, value)
                return true
            }
        })) {
            Text("audio.ipad").tag(0)
            Text("audio.host").tag(1)
            Text("audio.both").tag(2)
        }.pickerStyle(.segmented).disabled(locked || busy)
    }

    private var microphone: some View {
        let title: LocalizedStringKey = live.microphoneNegotiated ? "live.mic" : "live.micNext"
        let saved = options.value(.mic, false)
        let enabled = live.microphoneSwitch(saved: saved)
        return VStack(alignment: .leading, spacing: 5) {
            Toggle(title, isOn: Binding(get: { enabled }, set: {
                connection.changeMicrophone($0, client: live.client, options: options)
            })).disabled(busy && !enabled)
            if let micHelp { Text(micHelp).font(.footnote).foregroundStyle(.secondary) }
            if live.microphoneNegotiated && saved && !enabled {
                Button("live.micCancelNext") {
                    connection.changeMicrophone(false, client: live.client, options: options)
                }.font(.footnote)
            }
        }
    }

    private var micHelp: LocalizedStringKey? {
        switch live.microphone {
        case .unavailable: "live.micUnavailable"
        case .denied: "live.micDenied"
        case .failed: "live.micFailed"
        case .requesting: "live.micRequesting"
        case .suspended: "live.micPaused"
        case .capturing: "live.micCapture"
        case .off: live.microphoneNegotiated ? nil : "live.micRequirement"
        }
    }
}
