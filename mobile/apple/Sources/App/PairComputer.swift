import AVFoundation
import SwiftUI
import VisionKit

struct PairComputer: View {
    @Environment(\.dismiss) private var dismiss
    @State private var session = VVSession()
    @State private var address = ""
    @State private var name = ""
    @State private var invitation = ""
    @State private var useInvitation = false
    @State private var scanning = false
    @State private var pending = false
    @State private var code = ""
    @State private var error: String?
    @State private var operation: Task<Void, Never>?
    let existing: VVDevice?
    let onPaired: (VVDevice) -> Void

    private var target: String {
        (useInvitation ? invitation : address).trimmingCharacters(in: .whitespacesAndNewlines)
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
                        ProgressView("pair.wait")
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
            if let existing, address.isEmpty {
                address = existing.address
                name = existing.name
            }
        }
        .onDisappear {
            operation?.cancel()
            session.close()
        }
        .sheet(isPresented: $scanning) {
            NavigationStack {
                Scanner { result in
                    scanning = false
                    if let result, result.hasPrefix("vsp://pair?") {
                        invitation = result
                        error = nil
                    } else {
                        error = String(localized: "pair.cameraUnavailable")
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
                .onChange(of: useInvitation) { error = nil }
                if useInvitation {
                    Button("pair.scan", systemImage: "qrcode.viewfinder") {
                        Task { await showCamera() }
                    }
                    SecureField("pair.invitationHint", text: $invitation)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                    if let host = Self.invitedHost(target) {
                        LabeledContent("pair.address") { Text(verbatim: host) }
                    } else if !target.isEmpty {
                        Text(verbatim: VVSessionError.invalidInvitation.localizedDescription)
                            .foregroundStyle(.red)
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
            if let error {
                Section { Text(verbatim: error).foregroundStyle(.red) }
            }
            Section {
                Button(action: begin) {
                    Group {
                        if useInvitation { Text("pair.confirm") }
                        else { Text("pair.showPIN") }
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

    static func invitedHost(_ invitation: String) -> String? {
        try? VVEnrollment(uri: invitation).address
    }

    @MainActor private func showCamera() async {
        guard DataScannerViewController.isSupported,
              await AVCaptureDevice.requestAccess(for: .video),
              DataScannerViewController.isAvailable else {
            error = String(localized: "pair.cameraUnavailable")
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
        error = nil
        pending = true
        operation = Task { @MainActor in
            defer { pending = false; code = "" }
            do {
                let result: VVDevice
                if pin.isEmpty {
                    result = try await session.pair(uri: host, name: alias)
                } else {
                    result = try await session.pair(address: host, pin: pin, name: alias)
                }
                try Task.checkCancellation()
                onPaired(result)
                dismiss()
            } catch is CancellationError {}
            catch { self.error = error.localizedDescription }
        }
    }
}

private struct Scanner: UIViewControllerRepresentable {
    let handle: (String?) -> Void
    func makeCoordinator() -> Delegate { Delegate(handle) }
    func makeUIViewController(context: Context) -> DataScannerViewController {
        let scanner = DataScannerViewController(
            recognizedDataTypes: [.barcode(symbologies: [.qr])],
            qualityLevel: .balanced, recognizesMultipleItems: false,
            isHighFrameRateTrackingEnabled: false, isHighlightingEnabled: true
        )
        scanner.delegate = context.coordinator
        DispatchQueue.main.async { [weak scanner] in
            guard let scanner, scanner.delegate != nil else { return }
            do { try scanner.startScanning() }
            catch { handle(nil) }
        }
        return scanner
    }
    func updateUIViewController(_ controller: DataScannerViewController, context: Context) {}
    static func dismantleUIViewController(_ controller: DataScannerViewController, coordinator: Delegate) {
        controller.delegate = nil
        controller.stopScanning()
    }

    final class Delegate: NSObject, DataScannerViewControllerDelegate {
        let handle: (String?) -> Void
        init(_ handle: @escaping (String?) -> Void) { self.handle = handle }
        func dataScanner(_ scanner: DataScannerViewController, didAdd addedItems: [RecognizedItem],
                         allItems: [RecognizedItem]) {
            for item in addedItems {
                if case let .barcode(code) = item,
                   let payload = code.payloadStringValue,
                   payload.hasPrefix("vsp://pair?") {
                    scanner.stopScanning()
                    handle(payload)
                    return
                }
            }
        }
    }
}
