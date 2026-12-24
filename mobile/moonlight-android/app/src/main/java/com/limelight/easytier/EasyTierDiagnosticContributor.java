package com.limelight.easytier;

import android.content.Context;

import androidx.annotation.NonNull;

import com.easytier.jni.EasyTierJNI;
import com.limelight.R;
import com.limelight.diagnostics.DiagnosticLogManager;
import com.limelight.diagnostics.DiagnosticReportBuilder;
import com.limelight.diagnostics.LogSubsystem;
import com.limelight.diagnostics.StartupCircuitBreaker;

import java.util.EnumSet;
import java.util.Locale;

/**
 * Structured diagnostic report contributor formatting EasyTier Route A+ zero-TUN capability-pipe
 * status, local virtual IPv4, STUN NAT classification, startup circuit-breaker trip state, peer
 * P2P/Relay hop-cost/RTT/loss telemetry, and ring-buffered native log tails.
 */
public final class EasyTierDiagnosticContributor {
    private EasyTierDiagnosticContributor() {
    }

    /** Drains pending native FFI ring events and builds a human-readable peer diagnostics report. */
    @NonNull
    public static String buildPeersDialogReport(
            @NonNull Context context,
            @NonNull EasyTierController controller,
            @NonNull EasyTierPeerInspector.NetworkSnapshot snapshot
    ) {
        EasyTierLogBridge.drainNativeEvents();
        DiagnosticReportBuilder builder = new DiagnosticReportBuilder();
        appendSections(context, controller, snapshot, builder, 25);
        return builder.build();
    }

    /** Appends EasyTier engine health, peer route table, and recent subsystem logs into {@code builder}. */
    public static void appendSections(
            @NonNull Context context,
            @NonNull EasyTierController controller,
            @NonNull EasyTierPeerInspector.NetworkSnapshot snapshot,
            @NonNull DiagnosticReportBuilder builder,
            int maxLogEntries
    ) {
        String loadErr = EasyTierJNI.getLoadError();
        String nativeState = EasyTierJNI.isNativeAvailable()
                ? context.getString(R.string.easytier_diag_native_ok)
                : context.getString(R.string.easytier_diag_native_missing_format,
                        (loadErr != null && !loadErr.isEmpty()) ? loadErr : "JNI");
        String runState = context.getString(!snapshot.running ? R.string.easytier_state_stopped
                : !snapshot.peers.isEmpty() ? R.string.easytier_state_running
                : snapshot.routeSyncStalled ? R.string.mesh_sync_stalled
                : snapshot.routeSyncPending ? R.string.mesh_sync_pending
                : snapshot.bootstrapConnected ? R.string.mesh_no_remote_device : R.string.vibe_mesh_status_connecting);
        String modeState = context.getString(controller.isRelayOnlyOnce()
                ? R.string.easytier_pref_summary_relay_once
                : R.string.easytier_pref_summary_p2p_default);

        DiagnosticReportBuilder.Section overview =
                builder.section(context.getString(R.string.easytier_diag_engine_header));
        overview.addField(context.getString(R.string.easytier_diag_native_loaded), nativeState);
        overview.addField(context.getString(R.string.easytier_diag_instance_state), runState);
        if (snapshot.bootstrapRttMs > 0) {
            overview.addField(context.getString(R.string.mesh_server_role),
                    context.getString(R.string.mesh_server_latency, snapshot.bootstrapRttMs));
        }
        overview.addField(context.getString(R.string.easytier_diag_current_mode), modeState);
        overview.addField(
                context.getString(R.string.easytier_diag_data_plane_label),
                context.getString(R.string.easytier_diag_data_plane_value)
        );
        if (!snapshot.localVirtualIpv4.isEmpty()) {
            overview.addField(context.getString(R.string.easytier_diag_local_vip), snapshot.localVirtualIpv4);
        }
        if (!snapshot.stunNatType.isEmpty()) {
            overview.addField(context.getString(R.string.easytier_diag_nat_type), snapshot.stunNatType);
        }
        if (StartupCircuitBreaker.wasRecentlyTripped(context)) {
            overview.addField(
                    context.getString(R.string.easytier_diag_circuit_breaker),
                    context.getString(R.string.easytier_diag_circuit_tripped_format,
                            StartupCircuitBreaker.getLastTripReason(context))
            );
        }
        String cleanError = EasyTierLogBridge.sanitizeNullableError(snapshot.errorMsg);
        if (cleanError == null) {
            cleanError = EasyTierLogBridge.sanitizeNullableError(controller.getLastError());
        }
        if (cleanError != null) {
            overview.addField(context.getString(R.string.easytier_diag_error_label), cleanError);
        }

        DiagnosticReportBuilder.Section peersSection =
                builder.section(context.getString(R.string.easytier_diag_peers_header));
        if (snapshot.peers.isEmpty()) {
            peersSection.addBullet(context.getString(R.string.easytier_diag_no_peers));
        } else {
            for (EasyTierPeerInspector.PeerSnapshot p : snapshot.peers) {
                String host = p.hostname.isEmpty() ? "peer" : p.hostname;
                String vip = p.virtualIpv4.isEmpty() ? "--" : p.virtualIpv4;
                String basePath = p.directP2p
                        ? context.getString(R.string.easytier_diag_path_p2p)
                        : p.cost > 1 ? context.getString(R.string.easytier_diag_path_relay_format, p.cost)
                        : context.getString(R.string.vibe_route_probing);
                String pathTag = p.tunnelProto.isEmpty() || basePath.equalsIgnoreCase(p.tunnelProto)
                        || p.tunnelProto.equals("relay") ? basePath : (basePath + "/" + p.tunnelProto);
                String rtt = p.latencyMs >= 0.0
                        ? String.format(Locale.US, "%.1f ms", p.latencyMs)
                        : context.getString(R.string.easytier_diag_rtt_na);
                if (p.lossRatePct > 0.0) {
                    rtt = rtt + String.format(Locale.US, " (loss %.1f%%)", p.lossRatePct);
                }
                peersSection.addRawBlock(context.getString(
                        R.string.easytier_diag_peer_line_template,
                        host, vip, pathTag, rtt
                ));
            }
        }

        if (maxLogEntries > 0) {
            builder.appendRecentLogs(
                    context.getString(R.string.easytier_diag_logs_header),
                    DiagnosticLogManager.getInstance(),
                    EnumSet.of(LogSubsystem.EASYTIER),
                    maxLogEntries
            );
        }
    }
}
