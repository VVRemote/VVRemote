import SwiftUI

struct ExperimentsSheet: View {
    @Environment(\.dismiss) private var dismiss
    let session: VVSession
    let supportedMask: UInt32?
    @AppStorage("video.experiments") private var savedMask = 0
    @State private var workingMask: UInt32 = 0
    @State private var saving = false
    @State private var failed = false

    var body: some View {
        NavigationStack {
            Form {
                Section("exp.title") {
                    ForEach(InputMapping.experimentKeys.indices, id: \.self) { index in
                        let item = InputMapping.experimentKeys[index]
                        let supported = ((supportedMask ?? VVStreamSettings.clientExperiments) & item.bit) != 0
                        Toggle(isOn: Binding(
                            get: { (workingMask & item.bit) != 0 },
                            set: { on in
                                if on { workingMask |= item.bit }
                                else { workingMask &= ~item.bit }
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
                if failed { Text(verbatim: VVSessionError.unavailable.localizedDescription).foregroundStyle(.red) }
            }
            .disabled(saving)
            .navigationTitle("exp.title")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("action.done") {
                        saving = true
                        Task {
                            let result = await session.applyExperiments(mask: workingMask)
                            saving = false
                            if result >= 0 { savedMask = Int(workingMask); dismiss() }
                            else { failed = true }
                        }
                    }.disabled(saving)
                }
            }
            .interactiveDismissDisabled(saving)
            .onAppear { workingMask = UInt32(truncatingIfNeeded: savedMask) & VVStreamSettings.clientExperiments }
        }
    }
}
