package com.limelight.ui.sidebar;

import android.content.Context;
import android.view.LayoutInflater;
import android.view.View;
import android.view.ViewGroup;
import android.widget.TextView;
import android.widget.Toast;
import com.limelight.Game;
import com.limelight.R;
import com.limelight.easytier.EasyTierController;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.preferences.StreamPrefContract;
import com.limelight.profiles.ProfilesManager;
import com.limelight.vibe.VibeQuicNativeBridge;
import com.limelight.vibe.VibeSessionCoordinator;
import com.limelight.vibe.VibeStreamProfile;
import java.util.Locale;

/** Reuses the drawer's visible-only route refresh. No background timer. */
final class SidebarNetworkPanel {
    private final Game game;
    private boolean changingRelay;
    final View root;

    SidebarNetworkPanel(Context context, Game game, ViewGroup parent, Runnable routeRefresh) {
        this.game = game;
        root = LayoutInflater.from(context).inflate(R.layout.sidebar_page_network, parent, false);
        bind(R.id.rowPerfHud, game::toggleHUD);
        bind(R.id.rowPerfHudLite, () -> {
            PreferenceConfiguration prefs = game.getPrefConfig();
            if (prefs == null) return;
            prefs.enablePerfOverlayLite = !prefs.enablePerfOverlayLite;
            ProfilesManager.getInstance().writeScopedBoolean(game,
                    StreamPrefContract.KEY_ENABLE_PERF_OVERLAY_LITE, prefs.enablePerfOverlayLite);
            game.refreshPerfOverlayConfig();
        });
        bind(R.id.rowPerfHudBottom, () -> {
            PreferenceConfiguration prefs = game.getPrefConfig();
            if (prefs == null) return;
            prefs.enablePerfOverlayBottom = !prefs.enablePerfOverlayBottom;
            ProfilesManager.getInstance().writeScopedBoolean(game,
                    StreamPrefContract.KEY_ENABLE_PERF_OVERLAY_BOTTOM, prefs.enablePerfOverlayBottom);
            game.refreshPerfOverlayConfig();
        });
        bind(R.id.rowPerfHudTapMenu, () -> {
            PreferenceConfiguration prefs = game.getPrefConfig();
            if (prefs == null) return;
            prefs.enablePerfOverlayLiteDialog = !prefs.enablePerfOverlayLiteDialog;
            ProfilesManager.getInstance().writeScopedBoolean(game,
                    StreamPrefContract.KEY_ENABLE_PERF_OVERLAY_DIALOG, prefs.enablePerfOverlayLiteDialog);
            game.refreshPerfOverlayConfig();
        });
        bind(R.id.rowKeepBackground, game::toggleKeepStreamInBackground);
        bind(R.id.rowNetworkDebugCopy, game::copyNetworkDebugLog);
        bind(R.id.rowVspWireObs, () -> game.toggleVspWireObservability(() -> refresh(true)));
        bind(R.id.rowAdvancedVideo, game::showAdvancedStreaming);
        bind(R.id.rowEasyTierRelay, () -> {
            EasyTierController et = EasyTierController.getInstance(game);
            VibeSessionCoordinator session = game.getVibeSessionCoordinator();
            if (session == null || changingRelay || session.isClosed() || !et.getConfig().hasRelayServer()) return;
            final long handle = session.getActiveVspClientHandle();
            if (handle <= 0) return;
            boolean enable = !session.isSingleSessionRelayAllowed();
            PreferenceConfiguration prefs = game.getPrefConfig();
            int kbps = prefs.routeProfile == null ? prefs.bitrate : prefs.routeProfile.effectiveBitrateKbps(
                    com.limelight.preferences.StreamRouteProfile.TIER_RELAY);
            changingRelay = true;
            new Thread(() -> {
                int result = session.setSingleSessionRelayAllowed(enable, kbps);
                game.runOnUiThread(() -> {
                    changingRelay = false;
                    if (session != game.getVibeSessionCoordinator() || handle != session.getActiveVspClientHandle()) return;
                    if (result < 0) Toast.makeText(context, R.string.relay_choice_failed, Toast.LENGTH_SHORT).show();
                    refresh(false);
                    routeRefresh.run();
                });
            }, "VV-RelayPreference").start();
        });
    }

    private void bind(int row, Runnable action) {
        root.findViewById(row).setOnClickListener(v -> {
            QuickSidebarDrawer.tickHaptic(v);
            action.run();
            refresh(true);
        });
    }

    private void check(int id, boolean checked, boolean animate) {
        ((PillSwitchView)root.findViewById(id)).setChecked(checked, animate);
    }

    private static String ms(long us) {
        return us < 0 || us == 0xffffffffL ? "—" : String.format(Locale.ROOT, "%.2f ms", us / 1000.0);
    }

    void refresh(boolean animate) {
        VibeSessionCoordinator session = game.getVibeSessionCoordinator();
        long handle = session == null || session.isClosed() ? 0L : session.getActiveVspClientHandle();
        boolean live = handle > 0 && session.getLastSessionAttachMode()
                == VibeSessionCoordinator.SessionAttachMode.VSP_PRIMARY_STANDALONE;
        long timing = live ? VibeQuicNativeBridge.nativeNetworkTiming(handle) : -1L;
        ((TextView)root.findViewById(R.id.sessionNetworkStats)).setText(game.getString(R.string.network_summary,
                ms(timing < 0 ? -1 : timing >>> 32), ms(timing & 0xffffffffL)));
        TextView desc = root.findViewById(R.id.sessionNetworkDetails);
        desc.setVisibility(live ? View.VISIBLE : View.GONE);
        if (live) {
            VibeStreamProfile p = session.getStreamProfile();
            int codec = (int)(session.videoPlan.current() >>> 8) & 255;
            desc.setText(String.format(Locale.ROOT, "VSP · %s · %d × %d\n%s · %s",
                    codec == 3 ? "AV1" : codec == 2 ? "HEVC" : "H.264", p.width, p.height,
                    SidebarStreamControls.fpsLabel(p.fpsX100), SidebarStreamControls.bitrateLabel(p.bitrateKbps)));
        }
        PreferenceConfiguration prefs = game.getPrefConfig();
        boolean hudOn = game.isHudEnabled();
        boolean liteOn = prefs != null && prefs.enablePerfOverlayLite;
        root.findViewById(R.id.rowPerfHudLite).setVisibility(hudOn ? View.VISIBLE : View.GONE);
        root.findViewById(R.id.rowPerfHudBottom).setVisibility(hudOn && liteOn ? View.VISIBLE : View.GONE);
        root.findViewById(R.id.rowPerfHudTapMenu).setVisibility(hudOn && liteOn ? View.VISIBLE : View.GONE);
        root.findViewById(R.id.rowVspWireObs).setVisibility(
                live && (hudOn || game.isVspWireObservabilityEnabled()) ? View.VISIBLE : View.GONE);
        root.findViewById(R.id.rowNetworkDebugCopy).setVisibility(
                game.hasNetworkDebugLog() ? View.VISIBLE : View.GONE);
        root.findViewById(R.id.rowAdvancedVideo).setVisibility(live ? View.VISIBLE : View.GONE);
        check(R.id.swPerfHud, hudOn, animate);
        check(R.id.swPerfHudLite, liteOn, animate);
        check(R.id.swPerfHudBottom, prefs != null && prefs.enablePerfOverlayBottom, animate);
        check(R.id.swPerfHudTapMenu, prefs != null && prefs.enablePerfOverlayLiteDialog, animate);
        check(R.id.swVspWireObs, game.isVspWireObservabilityEnabled(), animate);
        check(R.id.swKeepBackground, game.isKeepStreamInBackground(), animate);
        EasyTierController et = EasyTierController.getInstance(game);
        com.limelight.easytier.EasyTierConfig cfg = et.getConfig();
        boolean offered = live && cfg.enabled && cfg.hasRelayServer()
                && !com.limelight.easytier.MeshProbePolicy.directOnly(cfg, et.isRelayOnlyOnce())
                && cfg.transportPolicy != com.limelight.easytier.EasyTierConfig.POLICY_FORCE_RELAY;
        root.findViewById(R.id.rowEasyTierRelay).setVisibility(offered ? View.VISIBLE : View.GONE);
        check(R.id.swEasyTierRelay, live && session.isSingleSessionRelayAllowed(), animate);
    }
}
