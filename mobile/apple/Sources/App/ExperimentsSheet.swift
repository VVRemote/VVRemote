import SwiftUI

/// Use the same controls before and during a session. The live sheet edits
/// a draft until reconnect succeeds. Settings bind directly to preferences.
struct VVExperimentSection: View {
    @Binding var mask: UInt32
    var supportedMask: UInt32? = nil

    var body: some View {
        Section("exp.title") {
            ForEach(InputMapping.experimentKeys.indices, id: \.self) { index in
                let item = InputMapping.experimentKeys[index]
                let supported = ((supportedMask ?? VVStreamSettings.clientExperiments) & item.bit) != 0
                Toggle(isOn: Binding(
                    get: { (mask & item.bit) != 0 },
                    set: { on in
                        guard supported else { return }
                        if on { mask |= item.bit }
                        else { mask &= ~item.bit }
                    }
                )) {
                    VStack(alignment: .leading) {
                        Text(LocalizedStringKey(item.titleKey))
                        if !supported { Text("exp.unsupported").font(.caption).foregroundStyle(.secondary) }
                    }
                }
                .disabled(!supported)
            }
        }
    }
}

struct ExperimentsSheet: View {
    @Environment(\.dismiss) private var dismiss
    let session: VVSession
    let supportedMask: UInt32?
    @ObservedObject var options: VVDeviceOptions
    @State private var workingMask: UInt32 = 0
    @State private var saving = false
    @State private var failed = false

    var body: some View {
        NavigationStack {
            Form {
                VVExperimentSection(mask: $workingMask, supportedMask: supportedMask)
                if failed { Text(verbatim: VVSessionError.unavailable.localizedDescription).foregroundStyle(.red) }
            }
            .disabled(saving)
            .navigationTitle("exp.title")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("action.cancel") { dismiss() }.disabled(saving)
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("stream.applyReconnect") {
                        failed = false
                        saving = true
                        Task {
                            let result = await session.applyExperiments(mask: workingMask, restartVideo: true)
                            saving = false
                            if result >= 0 { options.experimentMask = workingMask; dismiss() }
                            else { failed = true }
                        }
                    }.disabled(saving)
                }
            }
            .interactiveDismissDisabled(saving)
            .onAppear { workingMask = options.experimentMask }
        }
    }
}
