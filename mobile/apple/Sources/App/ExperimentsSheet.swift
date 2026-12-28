import SwiftUI

/// Match the 8-bit desktop offer in VVStreamSettings.catalog and VVVideoReader.
/// An HDR request excludes composition even if the decoder falls back to SDR.
struct VVExperimentLimits {
    private static let patches: UInt32 = 8 | 32 | 64
    private static let center: UInt32 = 128
    let hdr10: Bool
    let available: UInt32
    let active: UInt32?

    init(hdr10: Bool, metrics: VVStreamMetrics? = nil) {
        self.hdr10 = hdr10 || metrics?.hdrActive == true
        let client = metrics?.clientOptions ?? VVStreamSettings.clientExperiments
        let supported = metrics?.supportedExperimentsMask ?? client
        available = supported & (self.hdr10 ? 7 : VVStreamSettings.clientExperiments)
        active = metrics.flatMap { $0.performancePlan == 0 ? nil : $0.activeExperimentsMask }
    }

    func blockedByHDR(_ bit: UInt32) -> Bool {
        hdr10 && bit & (Self.center | Self.patches) != 0
    }

    func updating(_ mask: UInt32, bit: UInt32, enabled: Bool) -> UInt32 {
        guard available & bit != 0 else { return mask }
        guard enabled else { return mask & ~bit }
        // Center rendering and patch composition cannot run together.
        var result = mask | bit
        if bit == Self.center { result &= ~(Self.patches & available) }
        if bit & Self.patches != 0 { result &= ~(Self.center & available) }
        return result
    }
}

struct VVExperimentDraft {
    let client: UInt64?
    var mask: UInt32

    @MainActor func apply(to options: VVDeviceOptions, limits: VVExperimentLimits,
                          currentClient: () -> UInt64?, reconnect: (UInt32) async -> Int64) async -> Bool {
        let request = mask & limits.available
        guard let client, options.deviceID != nil, currentClient() == client,
              await reconnect(request) >= 0, currentClient() == client else { return false }
        // Keep unavailable choices and don't turn an unchanged inherited value into an override.
        let saved = options.experimentMask
        let next = (saved & ~limits.available) | request
        if next != saved { options.experimentMask = next }
        return true
    }
}

/// Use the same controls before and during a session. The live sheet edits
/// a draft until reconnect succeeds. Settings bind directly to preferences.
struct VVExperimentSection: View {
    @Binding var mask: UInt32
    let limits: VVExperimentLimits

    var body: some View {
        Section {
            ForEach(InputMapping.experimentKeys.indices, id: \.self) { index in
                let item = InputMapping.experimentKeys[index]
                let supported = limits.available & item.bit != 0
                Toggle(isOn: Binding(
                    get: { supported && mask & item.bit != 0 },
                    set: { on in
                        let next = limits.updating(mask, bit: item.bit, enabled: on)
                        if next != mask { mask = next }
                    }
                )) {
                    VStack(alignment: .leading) {
                        Text(LocalizedStringKey(item.titleKey))
                        Group {
                            if !supported {
                                if limits.blockedByHDR(item.bit) { Text("exp.needsSDR") }
                                else { Text("exp.unsupported") }
                            } else if let active = limits.active {
                                if active & item.bit != 0 { Text("exp.active") }
                                else { Text("exp.inactive") }
                            }
                        }.font(.caption).foregroundStyle(.secondary)
                    }
                }
                .disabled(!supported)
            }
        } header: { Text("exp.title") }
        footer: {
            if limits.hdr10 { Text("exp.hdrHelp") }
            else { Text("exp.requestHelp") }
        }
    }
}

@MainActor struct ExperimentsSheet: View {
    @Environment(\.dismiss) private var dismiss
    let session: VVSession
    @ObservedObject var metricsStore: StreamMetricsStore
    @ObservedObject var options: VVDeviceOptions
    @State private var draft: VVExperimentDraft
    @State private var confirming = false
    @State private var saving = false
    @State private var failed = false

    init(session: VVSession, metricsStore: StreamMetricsStore, options: VVDeviceOptions) {
        self.session = session
        self.metricsStore = metricsStore
        self.options = options
        _draft = State(initialValue: VVExperimentDraft(client: session.activeClient, mask: options.experimentMask))
    }

    private var limits: VVExperimentLimits {
        VVExperimentLimits(hdr10: session.stream?.currentSettings.hdr10 == true, metrics: metricsStore.metrics)
    }

    private var currentClient: UInt64? {
        guard let peer = options.deviceID, session.stream?.allowsLiveChange == true else { return nil }
        return session.activeClient(for: peer)
    }

    var body: some View {
        NavigationStack {
            Form {
                VVExperimentSection(mask: $draft.mask, limits: limits)
                if failed { Text("stream.changeFailed").foregroundStyle(.red) }
            }
            .disabled(saving)
            .navigationTitle("exp.title")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("action.cancel") { dismiss() }.disabled(saving)
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("stream.applyReconnect") { confirming = true }
                        .disabled(saving || draft.client == nil || draft.client != currentClient)
                        .confirmationDialog("exp.confirmReconnect", isPresented: $confirming, titleVisibility: .visible) {
                            Button("stream.applyReconnect") { apply() }
                            Button("action.cancel", role: .cancel) {}
                        } message: {
                            Text("exp.reconnectHelp")
                        }
                }
            }
            .interactiveDismissDisabled(saving)
        }
    }

    private func apply() {
        guard !saving else { return }
        failed = false
        saving = true
        Task {
            let accepted = await draft.apply(to: options, limits: limits, currentClient: { currentClient }) { request in
                await session.applyExperiments(mask: request, restartVideo: true)
            }
            saving = false
            if accepted { dismiss() }
            else { failed = true }
        }
    }
}
