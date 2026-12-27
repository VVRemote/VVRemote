package com.limelight.ui.sidebar;

import android.content.Context;
import android.graphics.Insets;
import android.graphics.Typeface;
import android.os.Build;
import android.view.DisplayCutout;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowInsets;
import android.widget.ImageView;
import android.widget.TextView;
import android.widget.Toast;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;
import androidx.core.content.ContextCompat;

import com.limelight.Game;
import com.limelight.R;
import com.limelight.easytier.EasyTierController;
import com.limelight.utils.UiHelper;
import com.limelight.utils.VibeMotionHelper;
import com.limelight.vibe.VibeNetworkPolicy;
import com.limelight.vibe.VibeProtocolConstants;
import com.limelight.vibe.VibeSessionCoordinator;
import com.limelight.vibe.VibeHostDiscoveryBridge;
import com.limelight.vibe.VspStreamRoute;
import com.limelight.vibe.VibeQuicNativeBridge;

import java.util.concurrent.atomic.AtomicBoolean;
import java.util.function.BooleanSupplier;

/**
 * Decoupled VSP/1 v1.2 in-stream Quick Settings binder, DayNight theme context helper, and
 * transport route-badge updater for {@link QuickSidebarDrawer} and {@link SidebarControlsPanel}.
 */
final class SidebarVspControlsHelper {

    static final class RouteBadgeState {
        int labelId;
        long rtt = -1L;
        void reset() { labelId = 0; rtt = -1L; }
    }

    @Nullable private final View rowPrivacyScreen;
    @Nullable private final PillSwitchView swPrivacyScreen;
    @Nullable private final View rowPrivacyCurtain;
    @Nullable private final PillSwitchView swPrivacyCurtain;
    @Nullable private final TextView txtPrivacyCurtainDesc;
    @Nullable private final TextView txtAudioOutputDesc;
    @Nullable private final View segTrackAudioOutput;
    @Nullable private final View segAudioController;
    @Nullable private final TextView segAudioControllerText;
    @Nullable private final View segAudioControllerInd;
    @Nullable private final View segAudioHost;
    @Nullable private final TextView segAudioHostText;
    @Nullable private final View segAudioHostInd;
    @Nullable private final View segAudioBoth;
    @Nullable private final TextView segAudioBothText;
    @Nullable private final View segAudioBothInd;
    @Nullable private final View rowUtf8Ime;
    @Nullable private final View rowDuplexMic;
    @Nullable private final PillSwitchView swDuplexMic;
    private final int colorTextActive;
    private final int colorTextSecondary;
    private final AtomicBoolean rpcInFlight = new AtomicBoolean(false);

    SidebarVspControlsHelper(@NonNull View controlsRoot) {
        Context rootCtx = controlsRoot.getContext();
        this.colorTextActive = ContextCompat.getColor(rootCtx, R.color.sidebar_accent_blue);
        this.colorTextSecondary = ContextCompat.getColor(rootCtx, R.color.sidebar_text_secondary);
        this.rowPrivacyScreen = controlsRoot.findViewById(R.id.rowVspPrivacyScreen);
        this.swPrivacyScreen = controlsRoot.findViewById(R.id.swVspPrivacyScreen);
        this.rowPrivacyCurtain = controlsRoot.findViewById(R.id.rowVspPrivacyCurtain);
        this.swPrivacyCurtain = controlsRoot.findViewById(R.id.swVspPrivacyCurtain);
        this.txtPrivacyCurtainDesc = controlsRoot.findViewById(R.id.txtVspPrivacyCurtainDesc);
        this.txtAudioOutputDesc = controlsRoot.findViewById(R.id.txtVspAudioOutputDesc);
        this.segTrackAudioOutput = controlsRoot.findViewById(R.id.segTrackVspAudioOutput);
        this.segAudioController = controlsRoot.findViewById(R.id.segAudioController);
        this.segAudioControllerText = controlsRoot.findViewById(R.id.segAudioControllerText);
        this.segAudioControllerInd = controlsRoot.findViewById(R.id.segAudioControllerInd);
        this.segAudioHost = controlsRoot.findViewById(R.id.segAudioHost);
        this.segAudioHostText = controlsRoot.findViewById(R.id.segAudioHostText);
        this.segAudioHostInd = controlsRoot.findViewById(R.id.segAudioHostInd);
        this.segAudioBoth = controlsRoot.findViewById(R.id.segAudioBoth);
        this.segAudioBothText = controlsRoot.findViewById(R.id.segAudioBothText);
        this.segAudioBothInd = controlsRoot.findViewById(R.id.segAudioBothInd);
        this.rowUtf8Ime = controlsRoot.findViewById(R.id.rowVspUtf8Ime);
        this.rowDuplexMic = controlsRoot.findViewById(R.id.rowVspDuplexMic);
        this.swDuplexMic = controlsRoot.findViewById(R.id.swVspDuplexMic);
    }

    @NonNull
    static Context buildThemedDrawerContext(@NonNull Context baseHost) {
        return com.limelight.utils.VibeDialogs.themed(baseHost);
    }

    static void tintFirstChildImage(@Nullable View group, int color) {
        if (group instanceof ViewGroup) {
            ViewGroup vg = (ViewGroup) group;
            for (int i = 0; i < vg.getChildCount(); i++) {
                View child = vg.getChildAt(i);
                if (child instanceof ImageView) {
                    child.setAlpha(1f);
                    ((ImageView) child).setColorFilter(color);
                    return;
                }
            }
        }
    }

    @NonNull
    static int[] extractSafeSystemAndCutoutInsets(@NonNull WindowInsets wi) {
        int leftSafe;
        int rightSafe;
        int topSafe;
        int bottomSafe;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            Insets cut = wi.getInsetsIgnoringVisibility(WindowInsets.Type.displayCutout());
            Insets bars = wi.getInsets(WindowInsets.Type.systemBars());
            leftSafe = Math.max(cut.left, bars.left);
            rightSafe = Math.max(cut.right, bars.right);
            topSafe = Math.max(cut.top, bars.top);
            bottomSafe = Math.max(cut.bottom, bars.bottom);
        } else {
            leftSafe = wi.getSystemWindowInsetLeft();
            rightSafe = wi.getSystemWindowInsetRight();
            topSafe = wi.getSystemWindowInsetTop();
            bottomSafe = wi.getSystemWindowInsetBottom();
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                DisplayCutout cutout = wi.getDisplayCutout();
                if (cutout != null) {
                    leftSafe = Math.max(leftSafe, cutout.getSafeInsetLeft());
                    rightSafe = Math.max(rightSafe, cutout.getSafeInsetRight());
                    topSafe = Math.max(topSafe, cutout.getSafeInsetTop());
                    bottomSafe = Math.max(bottomSafe, cutout.getSafeInsetBottom());
                }
            }
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            Insets nav = UiHelper.navigationSpace(wi);
            leftSafe = Math.max(leftSafe, nav.left);
            rightSafe = Math.max(rightSafe, nav.right);
            bottomSafe = Math.max(bottomSafe, nav.bottom);
        }
        return new int[]{leftSafe, topSafe, rightSafe, bottomSafe};
    }

    void bindActions(
            @NonNull Context ctx,
            @NonNull Game game,
            @NonNull SidebarControlsPanel.HostCallbacks host,
            @NonNull Runnable onStateChanged
    ) {
        if (rowPrivacyScreen != null) {
            rowPrivacyScreen.setOnClickListener(v -> {
                if (!rpcInFlight.compareAndSet(false, true)) return;
                QuickSidebarDrawer.tickHaptic(v);
                final boolean before = game.isVspHostPrivacyScreenEnabled();
                runControlRpcAsync(game, () -> {
                    final boolean after = game.toggleVspHostPrivacyScreen();
                    game.runOnUiThread(() -> {
                        rpcInFlight.set(false);
                        if (game.isFinishing() || game.isDestroyed()) return;
                        onStateChanged.run();
                        int msgRes = (after == before)
                                ? R.string.vsp_privacy_screen_failed_toast
                                : (after ? R.string.vsp_privacy_screen_on_toast : R.string.vsp_privacy_screen_off_toast);
                        Toast.makeText(ctx, msgRes, Toast.LENGTH_SHORT).show();
                    });
                });
            });
        }
        if (rowPrivacyCurtain != null) {
            rowPrivacyCurtain.setOnClickListener(v -> {
                if (game.isVspHostPrivacyScreenEnabled() || !rpcInFlight.compareAndSet(false, true)) {
                    return;
                }
                QuickSidebarDrawer.tickHaptic(v);
                final boolean before = game.isVspHostPrivacyCurtainEnabled();
                runControlRpcAsync(game, () -> {
                    final boolean enabled = game.toggleVspHostPrivacyCurtain();
                    game.runOnUiThread(() -> {
                        rpcInFlight.set(false);
                        if (game.isFinishing() || game.isDestroyed()) return;
                        onStateChanged.run();
                        Toast.makeText(
                                ctx,
                                before == enabled ? R.string.vsp_privacy_curtain_failed_toast :
                                        (enabled ? R.string.vsp_privacy_curtain_on_toast : R.string.vsp_privacy_curtain_off_toast),
                                Toast.LENGTH_SHORT
                        ).show();
                    });
                });
            });
        }
        bindAudioSegment(ctx, game, onStateChanged, segAudioController, segAudioControllerInd,
                VibeProtocolConstants.AUDIO_OUTPUT_CONTROLLER);
        bindAudioSegment(ctx, game, onStateChanged, segAudioHost, segAudioHostInd,
                VibeProtocolConstants.AUDIO_OUTPUT_HOST);
        bindAudioSegment(ctx, game, onStateChanged, segAudioBoth, segAudioBothInd,
                VibeProtocolConstants.AUDIO_OUTPUT_BOTH);
        if (rowUtf8Ime != null) {
            rowUtf8Ime.setOnClickListener(v -> {
                QuickSidebarDrawer.tickHaptic(v);
                host.closeAndRun(true, game::openVspUtf8ImeDialog);
            });
        }
        if (rowDuplexMic != null) {
            rowDuplexMic.setOnClickListener(v -> {
                QuickSidebarDrawer.tickHaptic(v);
                game.toggleVspDuplexMic();
                onStateChanged.run();
            });
        }
    }

    void syncSwitches(@NonNull Game game, boolean animateSwitches) {
        VibeSessionCoordinator session = game.getVibeSessionCoordinator();
        boolean supported = session == null || session.isPrivacyAvailable();
        boolean privacyScreenOn = game.isVspHostPrivacyScreenEnabled();
        if (rowPrivacyScreen != null) {
            rowPrivacyScreen.setEnabled(supported);
            rowPrivacyScreen.setClickable(supported);
            rowPrivacyScreen.setAlpha(supported ? 1f : 0.52f);
            TextView desc = rowPrivacyScreen.findViewById(R.id.txtVspPrivacyScreenDesc);
            if (desc != null) desc.setText(supported ? R.string.sidebar_vsp_privacy_screen_desc
                    : R.string.vibe_privacy_unsupported);
        }
        if (swPrivacyScreen != null) {
            swPrivacyScreen.setEnabled(supported);
            swPrivacyScreen.setChecked(privacyScreenOn, animateSwitches);
        }
        if (swPrivacyCurtain != null) {
            swPrivacyCurtain.setChecked(
                    privacyScreenOn || game.isVspHostPrivacyCurtainEnabled(), animateSwitches);
            swPrivacyCurtain.setEnabled(supported && !privacyScreenOn);
        }
        if (rowPrivacyCurtain != null) {
            boolean available = supported && !privacyScreenOn;
            rowPrivacyCurtain.setEnabled(available);
            rowPrivacyCurtain.setClickable(available);
            rowPrivacyCurtain.setAlpha(available ? 1f : 0.52f);
        }
        if (txtPrivacyCurtainDesc != null) {
            txtPrivacyCurtainDesc.setText(!supported ? R.string.vibe_privacy_unsupported : privacyScreenOn
                    ? R.string.sidebar_vsp_privacy_curtain_locked_desc
                    : R.string.sidebar_vsp_privacy_curtain_desc);
        }
        int audioMode = privacyScreenOn
                ? VibeProtocolConstants.AUDIO_OUTPUT_CONTROLLER
                : game.getVspEffectiveAudioOutputMode();
        if (txtAudioOutputDesc != null) {
            txtAudioOutputDesc.setText(privacyScreenOn
                    ? R.string.sidebar_vsp_audio_output_locked_desc
                    : R.string.sidebar_vsp_audio_output_desc);
        }
        syncAudioSegmentTab(segAudioController, segAudioControllerText, segAudioControllerInd,
                audioMode == VibeProtocolConstants.AUDIO_OUTPUT_CONTROLLER, true);
        syncAudioSegmentTab(segAudioHost, segAudioHostText, segAudioHostInd,
                audioMode == VibeProtocolConstants.AUDIO_OUTPUT_HOST, !privacyScreenOn);
        syncAudioSegmentTab(segAudioBoth, segAudioBothText, segAudioBothInd,
                audioMode == VibeProtocolConstants.AUDIO_OUTPUT_BOTH, !privacyScreenOn);
        if (swDuplexMic != null) {
            swDuplexMic.setChecked(game.isVspDuplexMicEnabled(), animateSwitches);
        }
    }

    private void bindAudioSegment(
            @NonNull Context ctx,
            @NonNull Game game,
            @NonNull Runnable onStateChanged,
            @Nullable View tab,
            @Nullable View indicator,
            int targetMode
    ) {
        if (tab == null) {
            return;
        }
        tab.setOnClickListener(v -> {
            if (game.isVspHostPrivacyScreenEnabled()) {
                return;
            }
            int before = game.getVspEffectiveAudioOutputMode();
            if (before == targetMode || !rpcInFlight.compareAndSet(false, true)) {
                return;
            }
            QuickSidebarDrawer.tickHaptic(v);
            runControlRpcAsync(game, () -> {
                final int after = game.setVspAudioOutputMode(targetMode);
                game.runOnUiThread(() -> {
                    rpcInFlight.set(false);
                    if (game.isFinishing() || game.isDestroyed()) return;
                    onStateChanged.run();
                    if (after != targetMode) {
                        Toast.makeText(ctx, R.string.vsp_audio_output_failed_toast, Toast.LENGTH_SHORT).show();
                    } else if (indicator != null && segTrackAudioOutput != null) {
                        VibeMotionHelper.animateSegmentSwitch(indicator, segTrackAudioOutput);
                    }
                });
            });
        });
    }

    private void runControlRpcAsync(@NonNull Game game, @NonNull Runnable task) {
        Thread worker = new Thread(() -> {
            try {
                task.run();
            } catch (Throwable ignored) {
                rpcInFlight.set(false);
            }
        }, "Vsp-SidebarRpc");
        worker.setDaemon(true);
        worker.start();
    }

    private void syncAudioSegmentTab(
            @Nullable View tab,
            @Nullable TextView label,
            @Nullable View indicator,
            boolean active,
            boolean enabled
    ) {
        if (tab != null) {
            tab.setSelected(active);
            tab.setEnabled(enabled);
            tab.setClickable(enabled);
            tab.setAlpha(enabled ? 1.0f : 0.45f);
        }
        if (label != null) {
            label.setTextColor(active ? colorTextActive : colorTextSecondary);
            label.setTypeface(active ? Typeface.DEFAULT_BOLD : Typeface.DEFAULT);
        }
        if (indicator != null) {
            indicator.setVisibility(active ? View.VISIBLE : View.INVISIBLE);
        }
    }

    static int badgeLabel(int route, String host) {
        switch (route) {
            case VspStreamRoute.DIRECT: return VibeHostDiscoveryBridge.isStrictPhysicalLanHost(host)
                    ? R.string.sidebar_route_lan_direct : R.string.vibe_route_wan;
            case VspStreamRoute.P2P: return R.string.sidebar_route_easytier_p2p;
            case VspStreamRoute.RELAY:
            case VspStreamRoute.RELAY_BLOCKED: return R.string.sidebar_route_easytier_relay;
            default: return R.string.mesh_route_unknown;
        }
    }

    static void refreshRouteBadgeAsync(
            @NonNull Context hostContext, @NonNull Game game, @Nullable TextView badge,
            @NonNull RouteBadgeState state, @NonNull BooleanSupplier isCurrent
    ) {
        if (badge == null || !isCurrent.getAsBoolean()) return;
        VibeSessionCoordinator session = game.getVibeSessionCoordinator();
        long handle = session == null ? 0 : session.getActiveVspClientHandle();
        VspStreamRoute path = VspStreamRoute.read(handle);
        String host = path == null ? game.getStreamHost()
                : VibeNetworkPolicy.extractBareHostFromEndpoint(path.endpoint);
        int cost = path == null ? VspStreamRoute.UNKNOWN : path.kind;
        if (path == null && (session == null || !session.isReconnecting())) {
            EasyTierController et = EasyTierController.getInstance(game);
            if (!et.isActiveManagedTunnelHost(host)) cost = VspStreamRoute.DIRECT;
            else {
                int known = et.peerRouteCost(host);
                if (known > 0) cost = known == 1 ? VspStreamRoute.P2P : VspStreamRoute.RELAY;
            }
        }
        int label = badgeLabel(cost, host);
        long timing = path == null ? -1 : VibeQuicNativeBridge.nativeNetworkTiming(handle);
        long rtt = timing < 0 ? -1 : Math.round((timing >>> 32) / 1000.0);
        if (state.labelId == label && state.rtt == rtt) return;
        state.labelId = label;
        state.rtt = rtt;
        String text = game.getString(label);
        if (rtt > 0) text = game.getString(R.string.sidebar_route_with_rtt, text, rtt);
        badge.setText(text);
        boolean lan = label == R.string.sidebar_route_lan_direct;
        boolean relay = cost == VspStreamRoute.RELAY || cost == VspStreamRoute.RELAY_BLOCKED;
        badge.setTextColor(ContextCompat.getColor(badge.getContext(), lan ? R.color.sidebar_badge_lan_fg
                : relay ? R.color.sidebar_badge_relay_fg : R.color.sidebar_badge_p2p_fg));
        badge.setBackgroundResource(lan ? R.drawable.sidebar_bg_badge_lan
                : relay ? R.drawable.sidebar_bg_badge_relay : R.drawable.sidebar_bg_badge_p2p);
    }
}
