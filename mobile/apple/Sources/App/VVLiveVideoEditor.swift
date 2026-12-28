import SwiftUI
import UIKit

struct VVLiveVideoEditor: View {
    @Environment(\.dismiss) private var dismiss
    @State private var size: String
    @State private var rate: Int
    @State private var mbps: Int
    @State private var saving = false
    @State private var failed = false
    private let tier: VVRouteTier
    private let stale: Bool
    private let apply: (VVLiveVideo) async -> Bool

    init(options: VVDeviceOptions, tier: VVRouteTier, stale: Bool, apply: @escaping (VVLiveVideo) async -> Bool) {
        self.tier = tier
        self.stale = stale
        self.apply = apply
        _size = State(initialValue: options.value(tier.sizeKey, tier.defaultSize))
        _rate = State(initialValue: options.value(tier.rateKey, tier.defaultRate))
        let value = options.value(VVLiveVideo.bitrateKey(tier), tier.defaultMbps)
        _mbps = State(initialValue: value)
    }

    var body: some View {
        NavigationStack {
            Form {
                Section { VVVideoFields(size: $size, rate: $rate, tier: tier) }
                header: { Text(tier.label) }
                Section {
                    VVBitrateField(title: VVLiveVideo.bitrateKey(tier).label, value: $mbps,
                                   maximum: tier == .meshRelay ? 12 : 250)
                } footer: { Text("net.liveHint") }
                if stale { Text("net.routeChanged").foregroundStyle(.orange) }
                else if failed { Text("stream.changeFailed").foregroundStyle(.red) }
            }
            .disabled(saving || stale)
            .navigationTitle("stream.adjust")
            .navigationBarTitleDisplayMode(.inline)
            .interactiveDismissDisabled(saving)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("action.cancel") { dismiss() }.disabled(saving)
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("stream.apply") {
                        let screen = VVMediaPlayer.activeScreen
                        let proposed = VVLiveVideo(tier: tier, size: size, rate: rate, mbps: mbps,
                                native: screen?.nativeBounds.size ?? .zero,
                                maximumFPS: screen?.maximumFramesPerSecond ?? 60)
                        saving = true
                        Task {
                            let accepted = await apply(proposed)
                            saving = false
                            if accepted { dismiss() } else { failed = true }
                        }
                    }.disabled(saving || stale)
                }
            }
        }
    }
}
