package com.limelight.easytier;

import android.content.Context;
import android.content.SharedPreferences;
import android.graphics.Color;
import android.graphics.drawable.ColorDrawable;
import android.view.LayoutInflater;
import android.view.View;
import android.view.ViewGroup;
import android.view.Window;
import android.view.WindowManager;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.TextView;
import android.widget.Toast;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;
import androidx.appcompat.app.AlertDialog;
import androidx.appcompat.app.AppCompatActivity;
import androidx.core.content.ContextCompat;

import com.limelight.R;
import com.limelight.diagnostics.DiagnosticDialogHelper;
import com.limelight.diagnostics.StartupCircuitBreaker;
import com.limelight.ui.sidebar.PillSwitchView;
import com.limelight.utils.UiHelper;

import java.util.ArrayList;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Set;

/**
 * Stitch {@code easytier/code.html} ("添加或加入组网") modal dialog and mesh node list renderer
 * for {@link EasyTierSettingsActivity}.
 */
public final class EasyTierMeshModalHelper {

    private EasyTierMeshModalHelper() {
    }

    static void styleStitchModalWindow(@NonNull AlertDialog dialog, @NonNull Context ctx, int maxWidthDp) {
        Window window = dialog.getWindow();
        if (window == null) {
            return;
        }
        window.setBackgroundDrawable(new ColorDrawable(Color.TRANSPARENT));
        window.clearFlags(WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE
                | WindowManager.LayoutParams.FLAG_ALT_FOCUSABLE_IM);
        int screenWidthPx = ctx.getResources().getDisplayMetrics().widthPixels;
        int marginPx = Math.round(UiHelper.dpToPx(ctx, 28f));
        int maxPx = Math.round(UiHelper.dpToPx(ctx, maxWidthDp));
        int targetWidth = Math.min(Math.max(280, screenWidthPx - marginPx), maxPx);
        window.setLayout(targetWidth, ViewGroup.LayoutParams.WRAP_CONTENT);
    }

    static void populateMeshNodesList(
            @NonNull Context ctx,
            @Nullable LinearLayout container,
            @Nullable TextView countLabel,
            @NonNull EasyTierConfig config,
            @Nullable EasyTierPeerInspector.NetworkSnapshot snap,
            @NonNull Runnable onOpenPeersDiagnostics,
            @NonNull Runnable onOpenAddModal
    ) {
        if (container == null) {
            return;
        }
        container.removeAllViews();
        LayoutInflater inflater = LayoutInflater.from(ctx);

        boolean engineRunning = config.enabled && snap != null && snap.running;
        List<EasyTierPeerInspector.PeerSnapshot> peers =
                (snap != null) ? snap.peers : Collections.emptyList();

        List<String> configuredServers = config.resolvedPeerUrls();
        if (countLabel != null) countLabel.setText(ctx.getString(R.string.mesh_group_count,
                configuredServers.size(), peers.size()));
        if (engineRunning || !peers.isEmpty()) {
            if (engineRunning) {
                View selfRow = inflater.inflate(R.layout.item_easytier_peer_node, container, false);
                TextView selfHostTv = selfRow.findViewById(R.id.etPeerHostname);
                TextView selfIpTv = selfRow.findViewById(R.id.etPeerIpAndRtt);
                TextView selfRouteTv = selfRow.findViewById(R.id.etPeerRouteLabel);

                selfHostTv.setText(config.hostname);
                String localVip = !snap.localVirtualIpv4.isEmpty()
                        ? snap.localVirtualIpv4
                        : "Route A+ Pipe";
                selfIpTv.setText(localVip + " · <1 ms");
                selfRouteTv.setText(R.string.vibe_route_self_node);
                selfRouteTv.setTextColor(ContextCompat.getColor(ctx, R.color.vibe_secondary));
                selfRow.setOnClickListener(v -> onOpenPeersDiagnostics.run());
                container.addView(selfRow);
            }

            for (EasyTierPeerInspector.PeerSnapshot peer : peers) {
                View row = inflater.inflate(R.layout.item_easytier_peer_node, container, false);
                TextView hostTv = row.findViewById(R.id.etPeerHostname);
                TextView ipRttTv = row.findViewById(R.id.etPeerIpAndRtt);
                TextView routeTv = row.findViewById(R.id.etPeerRouteLabel);

                String displayHost = peer.hostname.isEmpty() ? peer.virtualIpv4 : peer.hostname;
                hostTv.setText(displayHost);
                String rttPart = peer.latencyMs >= 0.0
                        ? String.format(Locale.US, "%.0f ms", Math.max(1.0, peer.latencyMs))
                        : ctx.getString(R.string.easytier_diag_rtt_na);
                ipRttTv.setText(peer.virtualIpv4 + " · " + rttPart);

                String protoTag = (!peer.tunnelProto.isEmpty()
                        && !"p2p".equalsIgnoreCase(peer.tunnelProto)
                        && !"relay".equalsIgnoreCase(peer.tunnelProto))
                        ? (" · " + peer.tunnelProto.toUpperCase(Locale.US))
                        : "";
                if (peer.directP2p) {
                    routeTv.setText(ctx.getString(R.string.vibe_route_easytier) + protoTag);
                    routeTv.setTextColor(ContextCompat.getColor(ctx, R.color.vibe_primary));
                } else if (peer.cost > 1) {
                    routeTv.setText(ctx.getString(R.string.vibe_route_relay) + protoTag);
                    routeTv.setTextColor(ContextCompat.getColor(ctx, R.color.vibe_tertiary));
                } else {
                    routeTv.setText(R.string.vibe_route_probing);
                    routeTv.setTextColor(ContextCompat.getColor(ctx, R.color.vibe_on_surface_variant));
                }
                row.setOnClickListener(v -> onOpenPeersDiagnostics.run());
                container.addView(row);
            }
        }
        for (String serverUri : configuredServers) {
            View row = inflater.inflate(R.layout.item_easytier_peer_node, container, false);
            TextView hostTv = row.findViewById(R.id.etPeerHostname);
            TextView ipRttTv = row.findViewById(R.id.etPeerIpAndRtt);
            TextView routeTv = row.findViewById(R.id.etPeerRouteLabel);

            hostTv.setText(EasyTierTextSanitizer.redactUriUserInfo(serverUri));
            boolean singleConnected = engineRunning && snap.bootstrapConnected && configuredServers.size() == 1;
            if (singleConnected && snap.bootstrapRttMs > 0) {
                ipRttTv.setText(ctx.getString(R.string.mesh_server_latency, snap.bootstrapRttMs));
            } else {
                ipRttTv.setText(!config.enabled ? R.string.vibe_mesh_status_disabled
                        : singleConnected ? R.string.mesh_server_active : R.string.mesh_server_configured);
            }
            routeTv.setText(R.string.mesh_server_role);
            routeTv.setTextColor(ContextCompat.getColor(ctx, R.color.vibe_on_surface_variant));
            row.setOnClickListener(v -> onOpenAddModal.run());
            container.addView(row);
        }
    }

    @Nullable
    public static AlertDialog showAddOrJoinMeshModal(
            @NonNull final AppCompatActivity activity,
            @Nullable final Runnable onJoined
    ) {
        if (DiagnosticDialogHelper.isActivityDead(activity)) {
            return null;
        }
        final EasyTierController controller = EasyTierController.getInstance(activity);
        final EasyTierConfig config = controller.getConfig();

        final LayoutInflater inflater = LayoutInflater.from(activity);
        final View root = inflater.inflate(R.layout.dialog_easytier_add_mesh, null, false);
        final EditText nameInput = root.findViewById(R.id.etModalNetworkNameInput);
        final MeshSecretInput secretInput = root.findViewById(R.id.etModalSecretInput);
        final LinearLayout rowsContainer = root.findViewById(R.id.etModalServerRowsContainer);
        final View addServerBtn = root.findViewById(R.id.etModalAddServerBtn);

        boolean editing = !config.networkName.isEmpty();
        if (editing) {
            ((TextView) root.findViewById(R.id.etModalTitle)).setText(R.string.vibe_mesh_edit);
            ((TextView) root.findViewById(R.id.etModalJoinBtn)).setText(R.string.vibe_mesh_save);
        }
        nameInput.setText(config.networkName);
        if (!config.networkName.isEmpty()) {
            nameInput.setSelection(config.networkName.length());
        }
        secretInput.setText(config.networkSecret);
        secretInput.bind(root.findViewById(R.id.etModalToggleSecret));

        List<String> initialServers = config.resolvedPeerUrls();
        if (initialServers.isEmpty()) {
            initialServers.add(config.usePublicServer ? EasyTierConfig.DEFAULT_PUBLIC_SERVER : "");
        }

        for (int i = 0; i < initialServers.size(); i++) {
            String srvUri = initialServers.get(i);
            appendServerRow(inflater, rowsContainer, srvUri, config.isRelayAllowedForServer(srvUri));
        }

        addServerBtn.setOnClickListener(v -> {
            View added = appendServerRow(inflater, rowsContainer, "", true);
            EditText uriField = added.findViewById(R.id.etServerUriInput);
            if (uriField != null) {
                uriField.requestFocus();
            }
        });

        final AlertDialog dialog = new AlertDialog.Builder(activity, R.style.VibeAlertDialogTheme)
                .setView(root)
                .setCancelable(true)
                .create();

        root.findViewById(R.id.etModalCloseBtn).setOnClickListener(v -> dialog.dismiss());
        root.findViewById(R.id.etModalCancelBtn).setOnClickListener(v -> dialog.dismiss());
        root.findViewById(R.id.etModalJoinBtn).setOnClickListener(v -> {
            String cleanName = EasyTierInputNormalizer.stripInvisibleAndFullWidth(
                    nameInput.getText() != null ? nameInput.getText().toString() : "").trim();
            if (cleanName.isEmpty()) {
                Toast.makeText(activity, R.string.vibe_mesh_modal_err_name, Toast.LENGTH_SHORT).show();
                nameInput.requestFocus();
                return;
            }

            String rawSecret = secretInput.getText() != null ? secretInput.getText().toString() : "";
            Set<String> validUris = new LinkedHashSet<>();
            Map<String, Boolean> perServerRelayRules = new LinkedHashMap<>();

            for (int i = 0; i < rowsContainer.getChildCount(); i++) {
                View row = rowsContainer.getChildAt(i);
                EditText uriInput = row.findViewById(R.id.etServerUriInput);
                PillSwitchView relaySwitch = row.findViewById(R.id.etServerAllowRelaySwitch);
                String rawUri = uriInput != null && uriInput.getText() != null
                        ? uriInput.getText().toString().trim()
                        : "";
                if (rawUri.isEmpty()) {
                    continue;
                }
                List<String> normalized = EasyTierInputNormalizer.normalizePeerUriList(
                        rawUri, EasyTierConfig.DEFAULT_PROTOCOL);
                if (normalized.isEmpty()) {
                    Toast.makeText(activity, R.string.vibe_mesh_modal_err_uri, Toast.LENGTH_SHORT).show();
                    if (uriInput != null) {
                        uriInput.requestFocus();
                    }
                    return;
                }
                boolean rowRelay = relaySwitch != null && relaySwitch.isChecked();
                for (String normUri : normalized) {
                    validUris.add(normUri);
                    perServerRelayRules.put(normUri, rowRelay);
                }
            }

            if (validUris.isEmpty()) {
                Toast.makeText(activity, R.string.vibe_mesh_modal_err_uri, Toast.LENGTH_SHORT).show();
                return;
            }

            List<String> orderedUris = new ArrayList<>(validUris);
            SharedPreferences prefs = activity.getSharedPreferences(
                    EasyTierConfig.PREFS_NAME, Context.MODE_PRIVATE);
            SharedPreferences.Editor changes = prefs.edit()
                    .putString(EasyTierConfig.KEY_NETWORK_NAME, cleanName)
                    .putString(EasyTierConfig.KEY_NETWORK_SECRET, rawSecret.trim())
                    .putString(EasyTierConfig.KEY_SERVER_RELAY_RULES,
                            EasyTierConfig.serializeServerRelayRules(perServerRelayRules));
            if (!editing) changes.putBoolean(EasyTierConfig.KEY_ENABLED, true);
            // Keep a previously disabled public server disabled, including when editing private peers.
            if (config.usePublicServer) {
                changes.putString(EasyTierConfig.KEY_PUBLIC_SERVER_URL, orderedUris.remove(0));
            }
            changes.putString(EasyTierConfig.KEY_PEER_URLS, joinWithNewlines(orderedUris)).apply();
            EasyTierConfig.invalidateCache();
            boolean enabled = prefs.getBoolean(EasyTierConfig.KEY_ENABLED, false);
            if (enabled) StartupCircuitBreaker.clearTrippedFlag(activity);
            controller.resetDiscoveredPeerCache();
            if (!perServerRelayRules.containsValue(true) && controller.isRelayOnlyOnce()) {
                controller.setRelayOnlyOnce(false);
            } else if (enabled) {
                controller.syncAsync(true);
            }
            Toast.makeText(activity, editing ? activity.getString(R.string.vibe_mesh_saved)
                    : activity.getString(R.string.vibe_mesh_modal_joined_toast, cleanName),
                    Toast.LENGTH_SHORT).show();
            dialog.dismiss();
            if (onJoined != null) {
                onJoined.run();
            }
        });

        dialog.show();
        styleStitchModalWindow(dialog, activity, 420);
        return dialog;
    }

    private static View appendServerRow(
            @NonNull LayoutInflater inflater,
            @NonNull final LinearLayout parent,
            @NonNull String initialUri,
            boolean allowRelay
    ) {
        final View row = inflater.inflate(R.layout.item_easytier_server_row, parent, false);
        EditText uriInput = row.findViewById(R.id.etServerUriInput);
        View deleteBtn = row.findViewById(R.id.etServerDeleteBtn);
        View relayRow = row.findViewById(R.id.etServerRelayRow);
        final PillSwitchView relaySwitch = row.findViewById(R.id.etServerAllowRelaySwitch);

        uriInput.setText(initialUri);
        relaySwitch.setChecked(allowRelay, false);
        relayRow.setOnClickListener(v -> relaySwitch.setChecked(!relaySwitch.isChecked(), true));
        deleteBtn.setOnClickListener(v -> {
            if (parent.getChildCount() > 1) {
                parent.removeView(row);
            } else {
                uriInput.setText("");
            }
        });
        parent.addView(row);
        return row;
    }

    private static String joinWithNewlines(@NonNull List<String> items) {
        StringBuilder sb = new StringBuilder();
        for (int i = 0; i < items.size(); i++) {
            if (i > 0) {
                sb.append('\n');
            }
            sb.append(items.get(i));
        }
        return sb.toString();
    }
}
