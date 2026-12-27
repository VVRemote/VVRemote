import SwiftUI

@MainActor struct StreamStatsHUD: View {
    @ObservedObject var metricsStore: StreamMetricsStore
    let size: CGSize
    let capturingMic: Bool

    var body: some View {
        VVStatsOverlay(metrics: metricsStore.metrics, size: size, capturingMic: capturingMic)
    }
}

struct VVStatsOverlay: View {
    let metrics: VVStreamMetrics
    let size: CGSize
    let capturingMic: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 6) {
                Text(verbatim: metrics.codec.label).bold()
                if capturingMic {
                    Image(systemName: "mic.fill")
                        .padding(3)
                        .background(.red, in: Circle())
                        .accessibilityLabel("live.micCapture")
                }
                if metrics.hdrActive {
                    Text(verbatim: "HDR10").font(.caption2.bold())
                        .padding(.horizontal, 5).padding(.vertical, 1)
                        .background(.orange.opacity(0.85), in: Capsule())
                }
                Text(verbatim: "\(Int(size.width))×\(Int(size.height))")
                Text(verbatim: String(format: "%.0f/%d FPS", metrics.presentedFPS, metrics.targetFPS))
                Text(metrics.routeTier.label).foregroundStyle(.cyan)
            }
            HStack(spacing: 8) {
                if let rtt = metrics.rttMs {
                    Text(verbatim: String(format: "RTT %.2f ms", rtt))
                }
                if let jitter = metrics.jitterMs {
                    Text(verbatim: String(format: "Jit %.2f ms", jitter))
                }
                if metrics.hasDelivery {
                    Text(verbatim: String(format: "Enc %.1f ms", metrics.hostEncodeMs))
                }
                if metrics.clientDecodeMs > 0 {
                    Text(verbatim: String(format: "Dec %.1f / %.2f ms", metrics.clientDecodeMs, metrics.budgetMs))
                        .foregroundStyle(metrics.withinFrameBudget ? Color.green : .orange)
                }
            }
            if let sample = metrics.networkSample {
                HStack(spacing: 6) {
                    Text("net.hostTx")
                    Text(verbatim: VVNetworkText.mbps(sample.host.tx_kbps))
                    Text("net.padRx")
                    Text(verbatim: VVNetworkText.mbps(sample.controller?.rx_kbps))
                }
            }
        }
        .font(.caption.monospacedDigit())
        .foregroundStyle(.white)
        .padding(.horizontal, 12).padding(.vertical, 8)
        .background(.black.opacity(0.68), in: RoundedRectangle(cornerRadius: 12))
    }
}

enum VVNetworkText {
    static func ms(_ value: Double?) -> String {
        value.map { String(format: "%.2f ms", $0) } ?? "—"
    }
    static func mbps(_ value: UInt32?) -> String {
        value.map { String(format: "%.2f Mbps", Double($0) / 1000) } ?? "—"
    }
    static func count(_ value: UInt32?) -> String { value.map { String($0) } ?? "—" }
}

@MainActor struct VVNetworkControls: View {
    let connection: StreamConnection
    @ObservedObject var metricsStore: StreamMetricsStore
    let showHUD: Bool
    @State private var copiedLog: String?
    @State private var copied: Bool?
    @State private var copying = false

    var body: some View {
        let state = metricsStore.diagnostics
        VStack(alignment: .leading, spacing: 8) {
            if showHUD || state.isOn {
                Toggle("net.diagnostics", isOn: Binding(
                    get: { metricsStore.diagnostics.isOn },
                    set: { connection.setNetworkDebug($0) }
                )).disabled(state.busy)
                Text("net.thisSession").font(.footnote).foregroundStyle(.secondary)
            }
            if state.failed { Text("net.failed").foregroundStyle(.red) }
            if let sample = state.latest {
                VVNetworkGrid(sample: sample)
                VVVideoDiagnostics(metrics: metricsStore.metrics, startup: sample.controller?.p2p_startup)
            } else if state.isOn {
                Text("net.waiting").font(.footnote).foregroundStyle(.secondary)
            }
            if state.hasHistory {
                Button("net.copy", systemImage: "doc.on.doc") {
                    copying = true
                    copiedLog = nil
                    Task {
                        copiedLog = await connection.copyNetworkHistory()
                        copied = copiedLog != nil
                        copying = false
                        try? await Task.sleep(for: .seconds(2))
                        copied = nil
                    }
                }.frame(minHeight: 44).disabled(copying)
                if let copiedLog {
                    ShareLink(item: copiedLog) {
                        Label("net.shareCopied", systemImage: "square.and.arrow.up")
                    }.frame(minHeight: 44)
                }
                if let copied {
                    let message: LocalizedStringKey = copied ? "net.copied" : "net.copyFailed"
                    Text(message).font(.footnote)
                }
            }
        }
    }
}

private struct VVVideoDiagnostics: View {
    let metrics: VVStreamMetrics
    let startup: VVNetworkSample.Startup?

    var body: some View {
        DisclosureGroup("net.details") {
            VStack(spacing: 5) {
                LabeledContent("settings.codec", value: metrics.codec.label)
                if metrics.hasDelivery {
                    LabeledContent("net.captureToSubmit", value: VVNetworkText.ms(metrics.totalG2GMs))
                    LabeledContent("net.receiveDrops", value: String(metrics.receiveDrops))
                }
                LabeledContent("net.compositor", value: metrics.compositorLabel)
                if let startup {
                    Divider()
                    LabeledContent("net.stunWait", value: VVNetworkText.ms(startup.mappingWaitMs))
                    if let source = startup.mapping_source {
                        LabeledContent("net.mappingSource") {
                            switch source {
                            case 1: Text("net.official")
                            case 2: Text("net.public")
                            case 0: Text("net.unmapped")
                            default: Text(verbatim: "—")
                            }
                        }
                    }
                    if startup.warmed == true { Text("net.warmed").foregroundStyle(.secondary) }
                }
            }.font(.caption).monospacedDigit()
        }
    }
}

private struct VVNetworkGrid: View {
    let sample: VVNetworkSample
    private typealias Format = VVNetworkText

    var body: some View {
        let host = sample.host, pad = sample.controller
        Grid(alignment: .trailing, horizontalSpacing: 8, verticalSpacing: 6) {
            GridRow {
                Text(verbatim: "#\(sample.sample)").gridColumnAlignment(.leading)
                Text("net.host")
                Text("net.pad")
            }.fontWeight(.semibold)
            GridRow {
                Text("net.route")
                Text(host.tier.label)
                if let pad { Text(pad.tier.label) } else { Text(verbatim: "—") }
            }
            pair("net.rtt", Format.ms(host.rttMs), Format.ms(pad?.rttMs))
            pair("net.jitter", Format.ms(host.jitterMs), Format.ms(pad?.jitterMs))
            pair("net.tx", Format.mbps(host.tx_kbps), Format.mbps(pad?.tx_kbps))
            pair("net.rx", Format.mbps(host.rx_kbps), Format.mbps(pad?.rx_kbps))
            pair("net.lost", Format.count(host.lost_packets), Format.count(pad?.lost_packets))
        }.monospacedDigit().font(.caption)
        VStack(spacing: 4) {
            LabeledContent("net.datagramGaps", value: pad?.datagramGaps ?? "—")
            LabeledContent("net.frameGaps", value: Format.count(pad?.input_frame_gaps))
            LabeledContent("net.drops", value: Format.count(pad?.presentation_drops))
        }.monospacedDigit().font(.caption)
    }

    private func pair(_ label: LocalizedStringKey, _ host: String, _ pad: String) -> some View {
        GridRow {
            Text(label)
            Text(verbatim: host)
            Text(verbatim: pad)
        }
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
