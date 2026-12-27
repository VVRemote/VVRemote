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
                        : ctx.getString(R.string.vibe_route_easytier);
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
                    routeTv.setText(config.hasRelayServer()
                            ? ctx.getString(R.string.vibe_route_relay) + protoTag
                            : ctx.getString(R.string.mesh_direct_wait));
                    routeTv.setTextColor(ContextCompat.getColor(ctx, R.color.vibe_tertiary));
                } else {
                    routeTv.setText(R.string.vibe_route_probing);
                    routeTv.setTextColor(ContextCompat.getColor(ctx, R.color.vibe_on_surface_variant));
                }
                row.setOnClickListener(v -> onOpenPeersDiagnostics.run());
                container.addView(row);
            }
        }
        List<MeshServerRows.Row> saved = MeshServerRows.load(ctx, config);
        for (String serverUri : configuredServers) {
            if (EasyTierConfig.isOfficialServer(serverUri)) {
                MeshServerRows.Row r=new MeshServerRows.Row();
                r.uri=serverUri;
                saved.add(0,r);
                break;
            }
        }
        for (MeshServerRows.Row server : saved) {
            if (!server.enabled) continue;
            String serverUri=server.uri;
            View row = inflater.inflate(R.layout.item_easytier_peer_node, container, false);
            TextView hostTv = row.findViewById(R.id.etPeerHostname);
            TextView ipRttTv = row.findViewById(R.id.etPeerIpAndRtt);
            TextView routeTv = row.findViewById(R.id.etPeerRouteLabel);
            boolean official = EasyTierConfig.isOfficialServer(serverUri);
            String status = MeshServerRows.describe(ctx, config.enabled ? snap : null, serverUri,
                    true, configuredServers.size() == 1, official);
            if (official) {
                hostTv.setText(R.string.mesh_official_direct);
                hostTv.setCompoundDrawablesRelativeWithIntrinsicBounds(R.drawable.ic_mesh_official, 0, 0, 0);
                hostTv.setCompoundDrawablePadding(Math.round(5 * ctx.getResources().getDisplayMetrics().density));
                hostTv.setContentDescription(ctx.getString(R.string.mesh_official_server));
                ipRttTv.setText(server.display());
                routeTv.setText(status);
            } else {
                hostTv.setText(server.display());
                ipRttTv.setText(status);
                routeTv.setText(R.string.mesh_server_role);
            }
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
        final View addServerBtn = root.findViewById(R.id.etModalAddServerBtn);

        boolean editing = !config.networkName.isEmpty();
        if (editing) {
            ((TextView) root.findViewById(R.id.etModalTitle)).setText(R.string.vibe_mesh_edit);
        }
        nameInput.setText(config.networkName);
        if (!config.networkName.isEmpty()) {
            nameInput.setSelection(config.networkName.length());
        }
        secretInput.setText(config.networkSecret);
        secretInput.bind(root.findViewById(R.id.etModalToggleSecret));

        final PillSwitchView official = root.findViewById(R.id.etOfficialServerToggle);
        ((TextView) root.findViewById(R.id.etOfficialServerAddress)).setText(EasyTierConfig.DEFAULT_PUBLIC_SERVER);
        for (String uri : config.resolvedPeerUrls()) {
            if (EasyTierConfig.isOfficialServer(uri)) official.setChecked(true, false);
        }
        TextView join = root.findViewById(R.id.etModalJoinBtn);
        java.util.function.Consumer<MeshServerRows> updateAction = draft -> {
            boolean noServers = !official.isChecked() && !draft.anyEnabled();
            join.setText(noServers ? R.string.mesh_disable_saved :
                    editing ? R.string.vibe_mesh_save : R.string.vibe_mesh_modal_join);
            join.setEnabled(editing || !noServers || !draft.rows.isEmpty());
            boolean warning = false;
            if (controller.hasActiveMeshSession()) {
                for (String active : config.resolvedPeerUrls()) {
                    if (!config.isRelayAllowedForServer(active)) continue;
                    boolean retained = false;
                    for (MeshServerRows.Row r : draft.rows) {
                        if (r.enabled && r.allowRelay && r.uri.equals(active)) retained = true;
                    }
                    if (!retained) warning = true;
                }
            }
            root.findViewById(R.id.etServerRemovalWarning).setVisibility(warning ? View.VISIBLE : View.GONE);
        };
        MeshServerRows servers = new MeshServerRows(root,config,updateAction);
        root.findViewById(R.id.etOfficialServerRow).setOnClickListener(v->official.performClick());
        addServerBtn.setOnClickListener(v->servers.edit(null));
        updateAction.accept(servers);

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

            for (MeshServerRows.Row row : servers.rows) {
                if (!row.enabled) continue;
                validUris.add(row.uri);
                perServerRelayRules.put(row.uri, row.allowRelay);
            }
            boolean noServers = !official.isChecked() && validUris.isEmpty();
            if (official.isChecked()) perServerRelayRules.put(EasyTierConfig.DEFAULT_PUBLIC_SERVER, false);

            SharedPreferences prefs = activity.getSharedPreferences(
                    EasyTierConfig.PREFS_NAME, Context.MODE_PRIVATE);
            SharedPreferences.Editor changes = prefs.edit()
                    .putString(EasyTierConfig.KEY_NETWORK_NAME, cleanName)
                    .putString(EasyTierConfig.KEY_NETWORK_SECRET, rawSecret.trim())
                    .putBoolean(EasyTierConfig.KEY_USE_PUBLIC_SERVER, official.isChecked())
                    .putString(EasyTierConfig.KEY_PUBLIC_SERVER_URL, EasyTierConfig.DEFAULT_PUBLIC_SERVER)
                    .putString(EasyTierConfig.KEY_PEER_URLS, joinWithNewlines(new ArrayList<>(validUris)))
                    .putString(EasyTierConfig.KEY_SERVER_RELAY_RULES,
                            EasyTierConfig.serializeServerRelayRules(perServerRelayRules));
            if (noServers || !editing) changes.putBoolean(EasyTierConfig.KEY_ENABLED, !noServers);
            servers.save(changes);
            changes.apply();
            EasyTierConfig.invalidateCache();
            boolean enabled = prefs.getBoolean(EasyTierConfig.KEY_ENABLED, false);
            if (enabled) StartupCircuitBreaker.clearTrippedFlag(activity);
            EasyTierConfig next = EasyTierConfig.read(activity);
            if (!perServerRelayRules.containsValue(true)) controller.setRelayOnlyOnce(false);
            if (config.enabled != enabled || !config.networkName.equals(next.networkName)
                    || !config.networkSecret.equals(next.networkSecret)
                    || !config.resolvedPeerUrls().equals(next.resolvedPeerUrls())
                    || !config.serverRelayRules.equals(next.serverRelayRules)) {
                controller.resetDiscoveredPeerCache();
                if (enabled || config.enabled) {
                    boolean serverChange = !config.resolvedPeerUrls().equals(next.resolvedPeerUrls())
                            || !config.serverRelayRules.equals(next.serverRelayRules);
                    controller.syncAsync(serverChange && controller.hasActiveMeshSession());
                }
            }
            Toast.makeText(activity, editing ? activity.getString(R.string.vibe_mesh_saved)
                    : activity.getString(R.string.vibe_mesh_modal_joined_toast, cleanName),
                    Toast.LENGTH_SHORT).show();
            dialog.dismiss();
            if (onJoined != null) {
                onJoined.run();
            }
        });

        dialog.setOnDismissListener(d -> servers.dismiss());
        dialog.show();
        styleStitchModalWindow(dialog, activity, 420);
        return dialog;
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
