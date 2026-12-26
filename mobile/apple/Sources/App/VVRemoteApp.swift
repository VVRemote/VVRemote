import SwiftUI

@main
struct VVRemoteApp: App {
    @AppStorage("appearance") private var appearance = "system"

    var body: some Scene {
        WindowGroup {
            DeviceLobby()
                .preferredColorScheme(appearance == "dark" ? .dark : appearance == "light" ? .light : nil)
        }
    }
}

private struct DeviceLobby: View {
    @State private var library = VVSession()
    @State private var devices: [VVDevice] = []
    @State private var loading = true
    @State private var error: String?
    @State private var forgotten: VVDevice?
    @State private var streaming: VVDevice?
    @State private var repair: VVDevice?
    @State private var rejected = Set<String>()
    @State private var adding = false
    @State private var settings = false

    var body: some View {
        NavigationStack {
            Group {
                if loading {
                    ProgressView()
                } else if devices.isEmpty {
                    ContentUnavailableView {
                        Label("devices.empty", systemImage: "desktopcomputer")
                    } description: {
                        Text("devices.help")
                    } actions: {
                        Button("devices.pair") { adding = true }
                            .buttonStyle(.borderedProminent)
                            .controlSize(.large)
                    }
                } else {
                    ScrollView {
                        LazyVGrid(columns: [GridItem(.adaptive(minimum: 288), spacing: 18)], spacing: 18) {
                            ForEach(devices) { device in
                                card(device)
                            }
                        }
                        .padding(24)
                    }
                    .refreshable { await reload() }
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(Color(uiColor: .systemGroupedBackground))
            .navigationTitle("devices.title")
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    HStack(spacing: 6) {
                        Image("VVMark").resizable().scaledToFit().frame(width: 30, height: 30)
                        Text("app.name").font(.headline)
                    }
                }
                ToolbarItemGroup(placement: .topBarTrailing) {
                    Button("settings.title", systemImage: "gearshape") { settings = true }
                    Button("devices.pair", systemImage: "plus") { adding = true }
                }
            }
        }
        .task { await reload() }
        .sheet(isPresented: $settings) { StreamSettingsView() }
        .sheet(isPresented: $adding, onDismiss: { repair = nil }) {
            PairComputer(existing: repair) { paired in
                rejected.remove(paired.id)
                Task { await reload() }
            }
        }
        .fullScreenCover(item: $streaming, onDismiss: { adding = repair != nil }) { device in
            RemoteDesktop(device: device) {
                rejected.insert(device.id)
                repair = device
            }
        }
        .confirmationDialog("devices.forget", isPresented: .init(
            get: { forgotten != nil }, set: { if !$0 { forgotten = nil } }
        ), presenting: forgotten) { device in
            Button("devices.forget", role: .destructive) {
                Task {
                    do {
                        try await library.forget(device)
                        rejected.remove(device.id)
                        await reload()
                    } catch { self.error = error.localizedDescription }
                }
            }
        } message: { _ in Text("devices.forgetHelp") }
        .alert("error.devices", isPresented: .init(
            get: { error != nil }, set: { if !$0 { error = nil } }
        )) {
            Button("action.retry") { Task { await reload() } }
            Button("action.cancel", role: .cancel) {}
        } message: { Text(verbatim: error ?? "") }
    }

    private func card(_ device: VVDevice) -> some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack {
                Image(systemName: "desktopcomputer")
                    .font(.largeTitle).foregroundStyle(.tint)
                Spacer()
                Menu {
                    Button("devices.repair", systemImage: "link") {
                        repair = device
                        adding = true
                    }
                    Button("devices.forget", systemImage: "trash", role: .destructive) {
                        forgotten = device
                    }
                } label: {
                    Image(systemName: "ellipsis.circle").font(.title2).frame(width: 44, height: 44)
                }
                .accessibilityLabel("devices.actions")
            }
            VStack(alignment: .leading, spacing: 5) {
                Text(verbatim: device.name).font(.title3.bold()).lineLimit(1)
                Text(verbatim: device.address).foregroundStyle(.secondary).lineLimit(1)
            }
            Button {
                if rejected.contains(device.id) {
                    repair = device
                    adding = true
                } else {
                    streaming = device
                }
            } label: {
                Group {
                    if rejected.contains(device.id) {
                        Label("devices.repair", systemImage: "link")
                    } else {
                        Label("devices.connect", systemImage: "play.fill")
                    }
                }.frame(maxWidth: .infinity)
            }
            .buttonStyle(.borderedProminent)
            .controlSize(.large)
        }
        .padding(20)
        .background(Color(uiColor: .secondarySystemGroupedBackground), in: RoundedRectangle(cornerRadius: 22))
    }

    @MainActor private func reload() async {
        defer { loading = false }
        do {
            devices = try await library.devices()
            rejected = Set(devices.filter(\.requiresPairing).map(\.id))
        }
        catch is CancellationError {}
        catch { self.error = error.localizedDescription }
    }
}
