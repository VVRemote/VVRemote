import Combine
import SwiftUI
import UIKit

/// Lives with the stream, even when the controls pane is closed.
@MainActor struct VVClipboardLifecycle: ViewModifier {
    @Environment(\.scenePhase) private var phase
    @ObservedObject var connection: StreamConnection
    @ObservedObject var options: VVDeviceOptions
    let peer: String

    private var mode: VVClipboardConfiguration? {
        guard phase == .active, connection.ready, !connection.observing, connection.linkHealth == .healthy,
              let client = connection.live?.client, connection.session.activeClient(for: peer) == client
        else { return nil }
        return VVClipboardConfiguration(target: .stream(peer: peer, client: client),
                                        receive: options.value(.clipboard, false),
                                        send: options.value(.sendClipboard, false))
    }

    func body(content: Content) -> some View {
        content
            .onChange(of: mode, initial: true) {
                connection.clipboard.configure(mode, session: connection.session)
            }
            .onReceive(NotificationCenter.default.publisher(for: UIPasteboard.changedNotification)
                .merge(with: NotificationCenter.default.publisher(for: UIPasteboard.removedNotification))
                .receive(on: DispatchQueue.main)) { _ in
                connection.clipboard.changed()
            }
            .onReceive(NotificationCenter.default.publisher(for: UIApplication.willResignActiveNotification)) { _ in
                connection.clipboard.suspend()
            }
            .onReceive(NotificationCenter.default.publisher(for: UIApplication.didBecomeActiveNotification)) { _ in
                connection.clipboard.configure(mode, session: connection.session)
            }
    }
}

struct VVClipboardOptions: View {
    @ObservedObject var options: VVDeviceOptions

    var body: some View {
        Toggle("transfer.autoReceive", isOn: options.binding(.clipboard, false))
        Toggle("transfer.autoSend", isOn: options.binding(.sendClipboard, false))
        Text("transfer.clipboardHelp").font(.footnote).foregroundStyle(.secondary)
    }
}

@MainActor struct VVClipboardPanel: View {
    @ObservedObject var clipboard: VVClipboardController
    let options: VVDeviceOptions?

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            if let options { VVClipboardOptions(options: options) }
            Group {
                Button("stream.pushClipboard", systemImage: "doc.on.clipboard") { clipboard.send() }
                Button("transfer.fetch", systemImage: "arrow.down.doc") { clipboard.fetch() }
            }
            .buttonStyle(.borderless)
            .disabled(!clipboard.available || clipboard.busy)
            .frame(minHeight: 44)
            if clipboard.busy { ProgressView() }
            if let message = clipboard.message {
                Text(verbatim: message).font(.footnote).foregroundStyle(.secondary)
            }
        }
    }
}

@MainActor struct VVClipboardSheet: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.scenePhase) private var phase
    @StateObject private var clipboard = VVClipboardController()
    let session: VVSession
    let device: VVDevice

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    VVClipboardPanel(clipboard: clipboard, options: nil)
                } header: {
                    Text(verbatim: device.name)
                } footer: {
                    Text("transfer.oneShot")
                }
            }
            .navigationTitle("transfer.clipboard")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) { Button("action.done") { dismiss() } }
            }
        }
        .onChange(of: phase, initial: true) {
            let config = VVClipboardConfiguration(target: .standalone(peer: device.id), receive: false, send: false)
            clipboard.configure(phase == .active ? config : nil, session: session)
        }
        .onDisappear { clipboard.suspend() }
    }
}
