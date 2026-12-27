import SwiftUI
import UIKit

/// In-stream diagnostics panel showing live E2E metrics, direct STUN probe results,
/// and dual-end JSONL network diagnostics export (`vibe_client_network_debug_json`).
struct VVDiagnosticsSheet: View {
    @Environment(\.dismiss) private var dismiss
    let session: VVSession
    let metrics: VVStreamMetrics
    let stunProbe: VVStunProbeResult?
    @State private var exporting = false
    @State private var exportedJSONL: String?
    @State private var copied = false
    @State private var failed = false

    var body: some View {
        NavigationStack {
            Form {
                Section("diag.network") {
                    LabeledContent("diag.codec", value: metrics.codec.label)
                    if let rtt = metrics.rttMs {
                        LabeledContent("diag.rtt", value: String(format: "%.1f ms", rtt))
                    }
                    if let jitter = metrics.jitterMs {
                        LabeledContent("diag.jitter", value: String(format: "%.1f ms", jitter))
                    }
                    if metrics.hasDelivery {
                        LabeledContent("diag.totalG2G", value: String(format: "%.1f ms", metrics.totalG2GMs))
                        LabeledContent("diag.drops", value: "\(metrics.receiveDrops) / \(metrics.presentationDrops)")
                    }
                    LabeledContent("diag.compositor",
                                   value: VVStreamSettings.compositorSupportsVDP1 ? "Metal VDP1" : "AVSampleBuffer")
                }
                Section("diag.stun") {
                    if let stunProbe {
                        LabeledContent("diag.stunEndpoint", value: stunProbe.endpoint)
                        LabeledContent("diag.stunMapped", value: stunProbe.mappedEndpoint)
                        LabeledContent("diag.stunLatency", value: String(format: "%.1f ms", stunProbe.latencyMs))
                    } else {
                        Text("diag.stunNone").foregroundStyle(.secondary)
                    }
                }
                Section {
                    Button {
                        exportDiagnostics()
                    } label: {
                        if exporting {
                            HStack(spacing: 8) {
                                ProgressView().controlSize(.small)
                                Text("diag.exporting")
                            }
                        } else {
                            Label("diag.copyReport", systemImage: "doc.on.doc")
                        }
                    }
                    .disabled(exporting)

                    if let exportedJSONL {
                        ShareLink(item: exportedJSONL,
                                  subject: Text("diag.title"),
                                  message: Text("diag.shareMessage")) {
                            Label("diag.shareReport", systemImage: "square.and.arrow.up")
                        }
                    }
                    if copied {
                        Text("diag.copied").font(.footnote).foregroundStyle(.green)
                    }
                    if failed {
                        Text("diag.exportFailed").font(.footnote).foregroundStyle(.red)
                    }
                } header: { Text("diag.exportSection") }
                footer: { Text("diag.exportHelp") }
            }
            .navigationTitle("diag.title")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("action.done") { dismiss() }
                }
            }
        }
    }

    private func exportDiagnostics() {
        exporting = true
        copied = false
        failed = false
        Task {
            let report = await session.networkDebugJSON(full: true)
            exporting = false
            if let report, !report.isEmpty {
                exportedJSONL = report
                UIPasteboard.general.string = report
                copied = true
            } else {
                failed = true
            }
        }
    }
}
