import SwiftUI

struct MeshSettingsSheet: View {
    @Environment(\.dismiss) private var dismiss
    @ObservedObject var mesh: VVMeshService
    @State private var draft = VVMeshConfig()
    let onSelectPeerIP: ((String) -> Void)?

    var body: some View {
        NavigationStack {
            Form {
                Section("mesh.title") {
                    Toggle("mesh.enable", isOn: $draft.enabled)
                    TextField("mesh.room", text: roomValue(\.networkName))
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                    SecureField("mesh.secret", text: roomValue(\.networkSecret))
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                }

                Section {
                    Toggle("mesh.officialSeed", isOn: $draft.useOfficialSeed)
                    TextField("mesh.customPeers", text: $draft.customPeers, axis: .vertical)
                        .lineLimit(2...4)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .onChange(of: draft.customPeers) { draft.removeMissingRules() }
                    if !draft.customAddresses.isEmpty {
                        Toggle("mesh.strictP2P", isOn: $draft.strictP2POnly)
                        ForEach(draft.customAddresses, id: \.self) { address in
                            customServer(address)
                        }
                    }
                    Toggle("mesh.ipv6", isOn: $draft.enableIPv6)
                } header: {
                    Text("mesh.servers")
                } footer: {
                    serverLabel(VVMeshConfig.officialSeed, enabled: draft.enabled && draft.useOfficialSeed)
                }

                Section("mesh.status") {
                    LabeledContent("mesh.state") {
                        if mesh.busy {
                            ProgressView()
                        } else if !mesh.status.running {
                            Text("mesh.stopped").foregroundStyle(.secondary)
                        } else if mesh.status.bootstrap_connected {
                            Text("mesh.running").foregroundStyle(.green)
                        } else {
                            Text("mesh.connecting").foregroundStyle(.secondary)
                        }
                    }
                    if !mesh.status.local_virtual_ipv4.isEmpty {
                        LabeledContent("mesh.localVIP") {
                            Text(verbatim: mesh.status.local_virtual_ipv4).monospaced()
                        }
                    }
                    if !mesh.status.stun_nat_type.isEmpty {
                        LabeledContent("mesh.natType") {
                            Text(verbatim: mesh.status.stun_nat_type)
                        }
                    }
                    if !mesh.status.error_msg.isEmpty {
                        Text(verbatim: mesh.status.error_msg).foregroundStyle(.red).font(.footnote)
                    }
                }

                if !mesh.status.reachable_peers.isEmpty {
                    Section("mesh.peers") {
                        ForEach(mesh.status.reachable_peers) { peer in
                            HStack {
                                VStack(alignment: .leading, spacing: 4) {
                                    Text(verbatim: peer.hostname.isEmpty ? peer.virtual_ipv4 : peer.hostname)
                                        .font(.body.weight(.medium))
                                    Text(verbatim: peer.virtual_ipv4)
                                        .font(.caption.monospaced()).foregroundStyle(.secondary)
                                }
                                Spacer()
                                VStack(alignment: .trailing, spacing: 4) {
                                    Text(LocalizedStringKey(peer.isRelay ? "route.relay" : peer.isDirect ? "route.p2p" : "route.unknown"))
                                        .font(.caption.bold())
                                        .foregroundStyle(peer.isRelay ? Color.orange : peer.isDirect ? Color.green : Color.secondary)
                                    if let rtt = peer.rttMs {
                                        Text(verbatim: String(format: "%.1f ms", rtt))
                                            .font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                                    }
                                }
                                if let onSelectPeerIP, !peer.virtual_ipv4.isEmpty {
                                    Button("pair.confirm") {
                                        onSelectPeerIP(peer.virtual_ipv4)
                                        dismiss()
                                    }
                                    .buttonStyle(.bordered)
                                }
                            }
                        }
                    }
                }
            }
            .navigationTitle("mesh.title")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("action.close") { dismiss() }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("mesh.apply") { mesh.apply(draft) }
                        .disabled(mesh.busy)
                }
            }
            .task { draft = mesh.config }
        }
    }

    private func roomValue(_ key: WritableKeyPath<VVMeshConfig, String>) -> Binding<String> {
        Binding(get: { draft[keyPath: key] }, set: { text in
            if draft[keyPath: key] != text { draft.relayGrants.removeAll() }
            draft[keyPath: key] = text
        })
    }

    private func serverLabel(_ address: String, enabled: Bool) -> some View {
        HStack {
            Text(verbatim: address).font(.caption).foregroundStyle(.secondary)
            if enabled, let us = mesh.status.server_rtt_us[address] {
                Spacer()
                if us > 0 {
                    Text(verbatim: String(format: "%.1f ms", Double(us) / 1000)).font(.caption.monospacedDigit())
                } else {
                    Text("mesh.running").font(.caption).foregroundStyle(.green)
                }
            }
        }
    }

    private func customServer(_ address: String) -> some View {
        let enabled = !draft.disabledPeers.contains(address)
        return VStack {
            serverLabel(address, enabled: draft.enabled && enabled)
            Toggle("mesh.enabledServer", isOn: Binding(get: { !draft.disabledPeers.contains(address) }, set: { on in
                if on { draft.disabledPeers.remove(address) } else { draft.disabledPeers.insert(address) }
            }))
            if enabled && !draft.strictP2POnly {
                Toggle("mesh.allowRelay", isOn: Binding(get: { draft.relayGrants.contains(address) }, set: { on in
                    if on { draft.relayGrants.insert(address) } else { draft.relayGrants.remove(address) }
                }))
            }
        }
    }
}

struct EditDeviceSheet: View {
    @Environment(\.dismiss) private var dismiss
    @State var device: VVDevice
    @State private var name = ""
    @State private var address = ""
    @State private var meshAddress = ""
    @State private var macAddress = ""
    @State private var error: String?
    @State private var woke = false
    let onSave: (VVDevice) -> Void

    var body: some View {
        NavigationStack {
            Form {
                Section("devices.edit") {
                    TextField("pair.optionalName", text: $name)
                    TextField("pair.addressHint", text: $address)
                        .keyboardType(.URL)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                    TextField("devices.meshAddress", text: $meshAddress)
                        .keyboardType(.URL)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                    TextField("devices.macAddress", text: $macAddress)
                        .textInputAutocapitalization(.characters)
                        .autocorrectionDisabled()
                }
                if !macAddress.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    Section {
                        Button("devices.wake", systemImage: "bolt.horizontal.fill") {
                            if VVLanDiscovery.sendWakeOnLan(macAddress: macAddress) {
                                woke = true
                                error = nil
                            } else {
                                woke = false
                                error = VVLanDiscovery.magicPacket(macAddress: macAddress) == nil
                                    ? VVAppLocale.string("devices.invalidMAC") : VVAppLocale.string("devices.wakeFailed")
                            }
                        }
                        if woke {
                            Text("devices.wakeSent").font(.footnote).foregroundStyle(.green)
                        }
                    }
                }
                if let error {
                    Section { Text(verbatim: error).foregroundStyle(.red) }
                }
            }
            .navigationTitle("devices.edit")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("action.cancel") { dismiss() }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("action.done") { save() }
                }
            }
            .onAppear {
                name = device.name
                address = device.address
                meshAddress = device.meshAddress ?? ""
                macAddress = device.macAddress ?? ""
            }
        }
    }

    private func save() {
        do {
            let primary = try VVEnrollment.endpoint(address)
            let cleanMesh = meshAddress.trimmingCharacters(in: .whitespacesAndNewlines)
            let normalizedMesh = cleanMesh.isEmpty ? nil : try VVEnrollment.endpoint(cleanMesh)
            let cleanMac = macAddress.trimmingCharacters(in: .whitespacesAndNewlines)
            if !cleanMac.isEmpty && VVLanDiscovery.magicPacket(macAddress: cleanMac) == nil {
                error = VVAppLocale.string("devices.invalidMAC")
                return
            }
            var updated = device
            let trimmedName = name.trimmingCharacters(in: .whitespacesAndNewlines)
            updated.name = trimmedName.isEmpty ? primary : String(trimmedName.prefix(128))
            updated.address = primary
            updated.meshAddress = normalizedMesh
            updated.macAddress = cleanMac.isEmpty ? nil : cleanMac
            onSave(updated)
            dismiss()
        } catch {
            self.error = error.localizedDescription
        }
    }
}
