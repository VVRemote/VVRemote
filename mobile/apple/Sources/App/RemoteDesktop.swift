import SwiftUI

@MainActor private final class StreamConnection: ObservableObject {
    enum Status {
        case connecting, waiting, displaying, failed(String), closed
    }
    @Published private(set) var status: Status = .connecting
    @Published private(set) var size = CGSize.zero
    let session = VVSession()
    let player = VVMediaPlayer()
    private var ended = false
    private var idleDisabled: Bool?

    var ready: Bool {
        if case .displaying = status { return true }
        return false
    }

    func open(_ device: VVDevice, denied: @escaping () -> Void) async {
        guard !ended else { return }
        idleDisabled = UIApplication.shared.isIdleTimerDisabled
        UIApplication.shared.isIdleTimerDisabled = true
        let settings = StreamProfile.read(maxFPS: UIScreen.main.maximumFramesPerSecond,
                                          hevc: VVMediaPlayer.supportsHEVC)
        player.onRepair = { [weak session] in session?.requestRepair() }
        player.onFirstFrame = { [weak self] size in
            guard let self, !self.ended else { return }
            self.size = size
            self.status = .displaying
        }
        do {
            try await session.connect(device, settings: settings, sink: player) { [weak self] error in
                self?.end(.failed(error.localizedDescription))
            }
            guard !ended, !ready else { return }
            // VVPlayback owns the first-frame deadline and any repair requests.
            status = .waiting
        } catch is CancellationError {
            end()
        } catch VVSessionError.authorizationDenied {
            guard !ended else { return }
            end()
            denied()
        } catch {
            end(.failed(error.localizedDescription))
        }
    }

    func end(_ next: Status = .closed) {
        guard !ended else { return }
        ended = true
        status = next
        player.onRepair = nil
        player.onFirstFrame = nil
        session.close()
        player.stop()
        if let idleDisabled { UIApplication.shared.isIdleTimerDisabled = idleDisabled }
    }
}

struct RemoteDesktop: View {
    let device: VVDevice
    let denied: () -> Void
    @State private var attempt = UUID()

    var body: some View {
        StreamContent(device: device, denied: denied, retry: { attempt = UUID() }).id(attempt)
    }
}

@MainActor private struct StreamContent: View {
    let device: VVDevice
    let denied: () -> Void
    let retry: () -> Void
    @Environment(\.dismiss) private var dismiss
    @Environment(\.scenePhase) private var scenePhase
    @StateObject private var connection = StreamConnection()
    @AppStorage("input.trackpad") private var trackpad = false
    @State private var controls = false
    @State private var keyboard = false

    var body: some View {
        ZStack {
            StreamSurface(session: connection.session, player: connection.player, frameSize: connection.size,
                          trackpad: trackpad,
                          active: connection.ready && scenePhase == .active && !controls && !keyboard)
                .ignoresSafeArea()
            switch connection.status {
            case .connecting:
                waiting("stream.connecting")
            case .waiting:
                waiting("stream.waiting")
            case .displaying:
                actions
            case .failed(let message):
                VStack(spacing: 18) {
                    Label("stream.failed", systemImage: "exclamationmark.triangle").font(.title2.bold())
                    Text(verbatim: message).multilineTextAlignment(.center)
                    HStack(spacing: 18) {
                        Button("action.close") { close() }.buttonStyle(.bordered)
                        Button("action.retry", action: retry).buttonStyle(.borderedProminent)
                    }
                }
                .padding(28)
                .frame(maxWidth: 430)
                .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 24))
            case .closed:
                Color.black.ignoresSafeArea()
            }
        }
        .background(Color.black)
        .statusBarHidden()
        .persistentSystemOverlays(.hidden)
        .interactiveDismissDisabled()
        .task {
            await connection.open(device) {
                denied()
                dismiss()
            }
        }
        .onDisappear { connection.end() }
        .onChange(of: scenePhase) {
            if scenePhase == .background { close() }
        }
    }

    private func waiting(_ title: LocalizedStringKey) -> some View {
        VStack(spacing: 18) {
            ProgressView().tint(.white)
            Text(title).font(.headline)
            Text(verbatim: device.name).foregroundStyle(.secondary)
            Button("action.cancel") { close() }.buttonStyle(.bordered)
        }.foregroundStyle(.white).tint(.white)
    }

    @ViewBuilder private var actions: some View {
        if controls || keyboard {
            Color.clear.ignoresSafeArea().contentShape(Rectangle())
                .onTapGesture { controls = false; keyboard = false }
        }
        if keyboard {
            KeyboardBar(session: connection.session) { keyboard = false }
                .frame(maxHeight: .infinity, alignment: .bottom)
        } else {
            VStack(alignment: .trailing, spacing: 12) {
                Button { controls.toggle() } label: {
                    Image(systemName: controls ? "xmark" : "ellipsis")
                        .font(.headline).foregroundStyle(.white).frame(width: 44, height: 44)
                        .background(.black.opacity(0.58), in: Circle())
                }
                .accessibilityLabel("stream.controls")
                if controls {
                    VStack(alignment: .leading, spacing: 18) {
                        Text(verbatim: device.name).font(.headline).lineLimit(1)
                        Divider()
                        Toggle("stream.trackpad", isOn: $trackpad)
                        if trackpad {
                            Text("stream.trackpadHelp").font(.footnote).foregroundStyle(.secondary)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        Button("stream.keyboard", systemImage: "keyboard") {
                            controls = false
                            keyboard = true
                        }
                        Button("stream.disconnect", systemImage: "power", role: .destructive) { close() }
                    }
                    .padding(20)
                    .frame(width: 236)
                    .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 20))
                }
            }
            .padding(14)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topTrailing)
        }
    }

    private func close() {
        connection.end()
        dismiss()
    }
}

private struct KeyboardBar: View {
    let session: VVSession
    let close: () -> Void
    @State private var input = ""
    @FocusState private var focus: Bool

    var body: some View {
        VStack {
            HStack {
                key("Esc", 0x1B)
                key("Tab", 0x09)
                key("⌫", 0x08)
                key("↵", 0x0D)
                Spacer()
                Button("action.done", action: close)
            }
            HStack {
                TextField("stream.text", text: $input)
                    .textFieldStyle(.roundedBorder)
                    .focused($focus)
                    .submitLabel(.send)
                    .onSubmit { send() }
                Button("stream.send") { send() }
                    .buttonStyle(.borderedProminent).disabled(input.isEmpty)
            }
        }
        .padding()
        .frame(maxWidth: 620)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 18))
        .onAppear { focus = true }
    }

    private func key(_ label: String, _ vk: UInt16) -> some View {
        Button {
            session.key(vk, down: true)
            session.key(vk, down: false)
        } label: { Text(verbatim: label) }.buttonStyle(.bordered)
    }

    private func send() {
        guard !input.isEmpty else { return }
        session.text(input)
        input = ""
        focus = true
    }
}
