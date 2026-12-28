import AVFoundation
import SwiftUI
import VisionKit

struct PairComputer: View {
    private enum PairFailure: Equatable {
        case session(VVSessionError)
        case cameraUnavailable
    }

    @Environment(\.dismiss) private var dismiss
    @Environment(\.scenePhase) private var scenePhase
    @EnvironmentObject private var store: VVAppStore
    @ObservedObject private var mesh = VVMeshService.shared
    @State private var session = VVSession()
    @State private var joiningMesh = false
    @State private var address = ""
    @State private var name = ""
    @State private var invitation = ""
    @State private var useInvitation = false
    @State private var scanning = false
    @State private var pending = false
    @State private var code = ""
    @State private var failure: PairFailure?
    @State private var discovered: [VVLanHost] = []
    @State private var operation: Task<Void, Never>?
    let existing: VVDevice?
    let prefillAddress: String
    let prefillName: String
    let onPaired: (VVDevice) -> Void

    private var target: String {
        (useInvitation ? invitation : address).trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private var parsedMeshInvite: VVMeshInvitation? {
        guard useInvitation else { return nil }
        return try? VVMeshInvitation.parse(target)
    }

    private var shouldDiscoverLan: Bool {
        existing == nil && prefillAddress.isEmpty && !useInvitation && !pending && !scanning && scenePhase == .active
    }

    var body: some View {
        NavigationStack {
            Group {
                if pending {
                    VStack(spacing: 24) {
                        if !code.isEmpty {
                            Text("pair.enterPIN").font(.headline)
                            Text(verbatim: code).font(.system(size: 50, weight: .bold, design: .rounded))
                                .monospacedDigit().tracking(6).minimumScaleFactor(0.65).lineLimit(1)
                                .privacySensitive()
                            Text(verbatim: address).foregroundStyle(.secondary)
                        }
                        if joiningMesh {
                            ProgressView("pair.joiningMesh")
                        } else {
                            ProgressView("pair.wait")
                        }
                    }
                    .multilineTextAlignment(.center)
                    .padding(24)
                } else {
                    form
                }
            }
            .navigationTitle("devices.pair")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("action.cancel") { dismiss() }
                }
            }
        }
        .interactiveDismissDisabled(pending)
        .onAppear {
            if address.isEmpty {
                address = existing?.address ?? prefillAddress
                name = existing?.name ?? prefillName
            }
        }
        .task(id: shouldDiscoverLan) {
            guard shouldDiscoverLan else { return }
            while !Task.isCancelled {
                let found = await VVLanDiscovery.scan(timeoutMs: 320)
                if !Task.isCancelled {
                    discovered = found
                }
                do {
                    try await Task.sleep(nanoseconds: 5_000_000_000)
                } catch {
                    break
                }
            }
        }
        .onChange(of: scenePhase) {
            if scenePhase == .background && pending {
                operation?.cancel()
                session.close()
            }
        }
        .onDisappear {
            operation?.cancel()
            session.close()
        }
        .sheet(isPresented: $scanning) {
            NavigationStack {
                Scanner(isActive: scenePhase == .active) { result in
                    scanning = false
                    guard let raw = result else {
                        failure = .cameraUnavailable
                        return
                    }
                    let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
                    if trimmed.lowercased().hasPrefix("vsp://pair?") {
                        invitation = trimmed
                        failure = nil
                    } else {
                        failure = .session(.invalidInvitation)
                    }
                }
                .navigationTitle("pair.scan")
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) {
                        Button("action.cancel") { scanning = false }
                    }
                }
            }
            .vvAppEnvironment(store)
        }
    }

    @ViewBuilder private func failureView(_ item: PairFailure) -> some View {
        switch item {
        case .session(let err):
            Text(err.localizedKey, tableName: "Session").foregroundStyle(.red)
        case .cameraUnavailable:
            Text("pair.cameraUnavailable").foregroundStyle(.red)
        }
    }

    private var form: some View {
        Form {
            Section {
                Picker("pair.method", selection: $useInvitation) {
                    Text("pair.pin").tag(false)
                    Text("pair.invitation").tag(true)
                }
                .pickerStyle(.segmented)
                .onChange(of: useInvitation) { failure = nil }
                if useInvitation {
                    Button("pair.scan", systemImage: "qrcode.viewfinder") {
                        Task { await showCamera() }
                    }
                    SecureField("pair.invitationHint", text: $invitation)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                    switch Self.validateInvitation(target) {
                    case .success(let host):
                        LabeledContent("pair.address") { Text(verbatim: host) }
                        if let invite = parsedMeshInvite {
                            LabeledContent("mesh.room") { Text(verbatim: invite.room) }
                                .privacySensitive()
                        }
                    case .failure(let err) where !target.isEmpty:
                        if let sessionErr = err as? VVSessionError {
                            Text(sessionErr.localizedKey, tableName: "Session").foregroundStyle(.red)
                        } else {
                            Text(VVSessionError.invalidInvitation.localizedKey, tableName: "Session").foregroundStyle(.red)
                        }
                    default:
                        EmptyView()
                    }
                } else {
                    TextField("pair.addressHint", text: $address)
                        .keyboardType(.URL)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                }
                TextField("pair.optionalName", text: $name)
            } footer: {
                if useInvitation { Text("pair.invitationHelp") }
                else { Text("pair.pinHelp") }
            }
            if !useInvitation && !discovered.isEmpty {
                Section("pair.discovered") {
                    ForEach(discovered) { host in
                        Button {
                            address = host.endpoint
                            if name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                                name = host.name
                            }
                            failure = nil
                        } label: {
                            HStack {
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(verbatim: host.name).foregroundStyle(.primary)
                                    Text(verbatim: host.endpoint).font(.caption).foregroundStyle(.secondary)
                                }
                                Spacer()
                                if address == host.endpoint {
                                    Image(systemName: "checkmark.circle.fill").foregroundStyle(.tint)
                                }
                            }
                        }
                    }
                }
            }
            if let failure {
                Section { failureView(failure) }
            }
            Section {
                Button(action: begin) {
                    Group {
                        if useInvitation {
                            if parsedMeshInvite != nil { Text("pair.joinMeshAndPair") }
                            else { Text("pair.confirm") }
                        } else {
                            Text("pair.showPIN")
                        }
                    }
                    .frame(maxWidth: .infinity)
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.large)
                .disabled(target.isEmpty || (useInvitation && Self.invitedHost(target) == nil))
                .listRowBackground(Color.clear)
                .listRowInsets(EdgeInsets())
            }
        }
    }

    static func validateInvitation(_ invitation: String) -> Result<String, Error> {
        Result {
            if VVMeshInvitation.containsMeshParameters(invitation) {
                guard let invite = try VVMeshInvitation.parse(invitation) else {
                    throw VVSessionError.invalidInvitation
                }
                return invite.meshEndpoint
            }
            return try VVEnrollment(uri: invitation).address
        }
    }

    static func invitedHost(_ invitation: String) -> String? {
        try? validateInvitation(invitation).get()
    }

    @MainActor private func showCamera() async {
        guard DataScannerViewController.isSupported,
              await AVCaptureDevice.requestAccess(for: .video),
              DataScannerViewController.isAvailable else {
            failure = .cameraUnavailable
            return
        }
        scanning = true
    }

    private func begin() {
        guard !pending else { return }
        let host = target
        let alias = name.trimmingCharacters(in: .whitespacesAndNewlines)
        let pin = useInvitation ? "" : String(format: "%06d", Int.random(in: 0...999999))
        code = pin
        failure = nil
        pending = true
        operation = Task { @MainActor in
            defer {
                pending = false
                joiningMesh = false
                code = ""
            }
            do {
                let result: VVDevice
                if pin.isEmpty {
                    if VVMeshInvitation.containsMeshParameters(host) {
                        guard let invite = try VVMeshInvitation.parse(host) else {
                            throw VVSessionError.invalidInvitation
                        }
                        joiningMesh = true
                        result = try await mesh.joinAndPair(invitation: invite) { cleanURI in
                            try Task.checkCancellation()
                            joiningMesh = false
                            return try await session.pair(uri: cleanURI, name: alias, meshIP: invite.meshIP,
                                                          replacingId: existing?.id)
                        }
                    } else {
                        result = try await session.pair(uri: host, name: alias, replacingId: existing?.id)
                    }
                } else {
                    result = try await session.pair(address: host, pin: pin, name: alias, replacingId: existing?.id)
                }
                try Task.checkCancellation()
                onPaired(result)
                dismiss()
            } catch is CancellationError {}
            catch let err as VVSessionError {
                self.failure = .session(err)
            } catch {
                self.failure = .session(.pairFailed)
            }
        }
    }
}

private struct Scanner: UIViewControllerRepresentable {
    let isActive: Bool
    let handle: (String?) -> Void

    func makeCoordinator() -> Delegate { Delegate(handle) }
    func makeUIViewController(context: Context) -> DataScannerViewController {
        let scanner = DataScannerViewController(
            recognizedDataTypes: [.barcode(symbologies: [.qr])],
            qualityLevel: .balanced, recognizesMultipleItems: false,
            isHighFrameRateTrackingEnabled: false, isHighlightingEnabled: true
        )
        scanner.delegate = context.coordinator
        return scanner
    }

    func updateUIViewController(_ controller: DataScannerViewController, context: Context) {
        let delegate = context.coordinator
        delegate.active = isActive
        if !isActive {
            if controller.isScanning { controller.stopScanning() }
            return
        }
        DispatchQueue.main.async { [weak controller, weak delegate] in
            guard let controller, let delegate, delegate.active, !delegate.completed,
                  controller.delegate != nil, !controller.isScanning else { return }
            do { try controller.startScanning() }
            catch { delegate.finish(nil) }
        }
    }

    static func dismantleUIViewController(_ controller: DataScannerViewController, coordinator: Delegate) {
        controller.delegate = nil
        controller.stopScanning()
    }

    final class Delegate: NSObject, DataScannerViewControllerDelegate {
        let handle: (String?) -> Void
        var active = false
        private(set) var completed = false
        init(_ handle: @escaping (String?) -> Void) { self.handle = handle }

        func finish(_ payload: String?) {
            guard active, !completed else { return }
            completed = true
            handle(payload)
        }

        func dataScanner(_ scanner: DataScannerViewController, didAdd addedItems: [RecognizedItem],
                         allItems: [RecognizedItem]) {
            for item in addedItems {
                if case let .barcode(code) = item,
                   let payload = code.payloadStringValue {
                    let trimmed = payload.trimmingCharacters(in: .whitespacesAndNewlines)
                    if trimmed.lowercased().hasPrefix("vsp://pair?") {
                        scanner.stopScanning()
                        finish(trimmed)
                        return
                    }
                }
            }
        }
    }
}
