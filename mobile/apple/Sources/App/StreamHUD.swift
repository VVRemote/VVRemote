import SwiftUI

struct VVStatsOverlay: View {
    let metrics: VVStreamMetrics
    let size: CGSize

    private var routeLabel: LocalizedStringKey {
        switch metrics.routeTier {
        case .lan: return "route.lan"
        case .relayBlocked: return "route.blocked"
        case .meshP2P: return "route.p2p"
        case .meshRelay: return "route.relay"
        case .unknown: return "route.unknown"
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 6) {
                Text(verbatim: metrics.codec.label).bold()
                if metrics.hdrActive {
                    Text(verbatim: "HDR10").font(.caption2.bold())
                        .padding(.horizontal, 5).padding(.vertical, 1)
                        .background(.orange.opacity(0.85), in: Capsule())
                }
                if metrics.micActive {
                    HStack(spacing: 3) {
                        Image(systemName: "mic.fill")
                        Text(verbatim: "MIC")
                    }
                    .font(.caption2.bold())
                    .padding(.horizontal, 5).padding(.vertical, 1)
                    .background(.red.opacity(0.85), in: Capsule())
                }
                Text(verbatim: "\(Int(size.width))×\(Int(size.height))")
                Text(verbatim: String(format: "%.0f/%d FPS", metrics.presentedFPS, metrics.targetFPS))
                Text(routeLabel).foregroundStyle(.cyan)
            }
            HStack(spacing: 8) {
                if let rtt = metrics.rttMs {
                    Text(verbatim: String(format: "RTT %.1f ms", rtt))
                }
                if let jitter = metrics.jitterMs {
                    Text(verbatim: String(format: "Jit %.1f ms", jitter))
                }
                if metrics.hasDelivery {
                    Text(verbatim: String(format: "Enc %.1f ms", metrics.hostEncodeMs))
                }
                if metrics.clientDecodeMs > 0 {
                    Text(verbatim: String(format: "Dec %.1f / %.2f ms", metrics.clientDecodeMs, metrics.budgetMs))
                        .foregroundStyle(metrics.withinFrameBudget ? Color.green : .orange)
                }
            }
        }
        .font(.caption.monospacedDigit())
        .foregroundStyle(.white)
        .padding(.horizontal, 12).padding(.vertical, 8)
        .background(.black.opacity(0.68), in: RoundedRectangle(cornerRadius: 12))
    }
}

struct VVRecoveryOverlay: View {
    let health: VVLinkHealth
    let waitingForP2P: Bool

    @ViewBuilder var body: some View {
        if waitingForP2P { recoveryPill("route.blocked") } else { details }
    }

    @ViewBuilder private var details: some View {
        switch health {
        case .healthy:
            EmptyView()
        case .stalled:
            recoveryPill("stream.stalled")
        case .reconnecting(let hostUpdating):
            recoveryPill(hostUpdating ? "stream.hostUpdating" : "stream.reconnecting")
        }
    }

    private func recoveryPill(_ key: LocalizedStringKey) -> some View {
        HStack(spacing: 10) {
            ProgressView().controlSize(.small)
            Text(key).font(.subheadline.weight(.medium))
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 10)
        .background(.regularMaterial, in: Capsule())
        .padding(.top, 16)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .allowsHitTesting(false)
    }

}

struct TransferResult: Decodable {
    let kind: Int
    let title: String
    let transfer_id: UInt64
}

struct VVTransferBanner: View {
    let notice: TransferResult

    var body: some View {
        VStack {
            if notice.kind == 2 {
                Text("files.received")
                Text(verbatim: notice.title).lineLimit(1)
            } else {
                Text("files.failed")
            }
        }
        .padding().background(.regularMaterial, in: RoundedRectangle(cornerRadius: 12))
        .frame(maxHeight: .infinity, alignment: .bottom).allowsHitTesting(false)
    }
}

struct VVControlsButton<Sidebar: View>: View {
    @Binding var controls: Bool
    @ViewBuilder let sidebar: () -> Sidebar
    @State private var offset: CGFloat = 0
    @GestureState private var drag: CGFloat = 0

    var body: some View {
        GeometryReader { proxy in
            let limit = max(0, proxy.size.height - 44)
            VStack(alignment: .trailing, spacing: 12) {
                Button { controls.toggle() } label: {
                    Image(systemName: controls ? "xmark" : "ellipsis")
                        .font(.headline).foregroundStyle(.white).frame(width: 44, height: 44)
                        .background(.black.opacity(0.62), in: Circle())
                }
                .accessibilityLabel("stream.controls")
                .offset(y: controls ? 0 : min(limit, max(0, offset + drag)))
                .gesture(DragGesture().updating($drag) { value, state, _ in
                    if !controls { state = value.translation.height }
                }.onEnded { value in
                    if !controls { offset = min(limit, max(0, offset + value.translation.height)) }
                })
                if controls {
                    sidebar()
                        .frame(width: min(proxy.size.width, max(300, min(410, proxy.size.width * 0.38))),
                               height: min(640, max(0, proxy.size.height - 56)))
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topTrailing)
            .onChange(of: limit) { offset = min(limit, offset) }
        }
        .padding(14)
    }
}
