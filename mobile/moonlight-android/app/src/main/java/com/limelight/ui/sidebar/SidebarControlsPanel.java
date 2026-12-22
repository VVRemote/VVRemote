package com.limelight.ui.sidebar;

import android.content.Context;
import android.graphics.Typeface;
import android.view.LayoutInflater;
import android.view.View;
import android.view.ViewGroup;
import android.widget.ImageView;
import android.widget.TextView;
import android.widget.Toast;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;
import androidx.core.content.ContextCompat;

import com.limelight.Game;
import com.limelight.R;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.preferences.StreamPrefContract;
import com.limelight.profiles.ProfilesManager;
import com.limelight.utils.VibeMotionHelper;
import com.limelight.vibe.files.VibeInStreamFileHelper;

/**
 * Primary Controls page of {@link QuickSidebarDrawer}, delegating VSP/1 v1.2 quick toggles
 * (including the live 1-tap {@code WDA_EXCLUDEFROMCAPTURE} Host Privacy Curtain switch) to
 * {@link SidebarVspControlsHelper}.
 */
final class SidebarControlsPanel {
    static final int SEG_SCREEN_TOUCH = 0;
    static final int SEG_MOUSE_POINTER = 1;

    interface HostCallbacks {
        void closeAndRun(boolean animate, @NonNull Runnable action);
        void closeDrawer(boolean animate);
        void onRouteRefreshRequested();
        void onRotateRequested();
    }

    private final Context ctx;
    private final Game game;
    private final HostCallbacks host;
    private final View rootView;
    private final SidebarVspControlsHelper vspControlsHelper;
    private final SidebarStreamControls streamControls;
    private final SidebarDisplayScale displayScale;
    private final int colorTextActive;
    private final int colorTextSecondary;

    private int activeInputSegment;
    private boolean exitConfirmExpanded = false;

    private final View tileExit;
    private final TextView tileExitLabel;
    private final View exitConfirmBar;
    private final Runnable autoResetExitConfirmRunnable;
    private final TextView tileScaleLabel;
    private final View tileSound;
    private final ImageView tileSoundIcon;
    private final TextView tileSoundLabel;

    private final View cardTouchMouse;
    private final View segTabTouchWrap;
    private final TextView segTabTouchText;
    private final View segIndicatorTouch;
    private final View segTabMouseWrap;
    private final TextView segTabMouseText;
    private final View segIndicatorMouse;
    private final View segTouchBody;
    private final View segMouseBody;

    private final View rowTabletTouch;
    private final PillSwitchView swTabletTouch;
    private final View rowDisableTouch;
    private final PillSwitchView swDisableTouch;
    private final PillSwitchView swPanZoom;
    private final PillSwitchView swTouchSensitivity;

    private final PillSwitchView swLocalCursor;
    private final View rowSwapMouseButtons;
    private final PillSwitchView swSwapMouseButtons;

    private final TextView btnHideBall;

    SidebarControlsPanel(
            @NonNull Context ctx,
            @NonNull Game game,
            @NonNull ViewGroup parent,
            int initialSegment,
            @NonNull HostCallbacks host
    ) {
        this.ctx = ctx;
        this.game = game;
        this.activeInputSegment = initialSegment;
        this.host = host;
        this.colorTextActive = ContextCompat.getColor(ctx, R.color.sidebar_accent_blue);
        this.colorTextSecondary = ContextCompat.getColor(ctx, R.color.sidebar_text_secondary);

        this.rootView = LayoutInflater.from(ctx).inflate(R.layout.sidebar_page_controls, parent, false);
        this.vspControlsHelper = new SidebarVspControlsHelper(rootView);
        this.streamControls = new SidebarStreamControls(game, rootView);
        this.displayScale = new SidebarDisplayScale(game, rootView);

        this.tileExit = rootView.findViewById(R.id.tileExit);
        this.tileExitLabel = rootView.findViewById(R.id.tileExitLabel);
        this.exitConfirmBar = rootView.findViewById(R.id.exitConfirmBar);
        this.autoResetExitConfirmRunnable = this::resetExitTileAppearance;
        this.tileScaleLabel = rootView.findViewById(R.id.tileScaleLabel);
        this.tileSound = rootView.findViewById(R.id.tileSound);
        this.tileSoundIcon = rootView.findViewById(R.id.tileSoundIcon);
        this.tileSoundLabel = rootView.findViewById(R.id.tileSoundLabel);

        this.cardTouchMouse = rootView.findViewById(R.id.cardTouchMouse);
        this.segTabTouchWrap = rootView.findViewById(R.id.segTabTouchWrap);
        this.segTabTouchText = rootView.findViewById(R.id.segTabTouchText);
        this.segIndicatorTouch = rootView.findViewById(R.id.segIndicatorTouch);
        this.segTabMouseWrap = rootView.findViewById(R.id.segTabMouseWrap);
        this.segTabMouseText = rootView.findViewById(R.id.segTabMouseText);
        this.segIndicatorMouse = rootView.findViewById(R.id.segIndicatorMouse);
        this.segTouchBody = rootView.findViewById(R.id.segTouchBody);
        this.segMouseBody = rootView.findViewById(R.id.segMouseBody);

        this.rowTabletTouch = rootView.findViewById(R.id.rowTabletTouch);
        this.swTabletTouch = rootView.findViewById(R.id.swTabletTouch);
        this.rowDisableTouch = rootView.findViewById(R.id.rowDisableTouch);
        this.swDisableTouch = rootView.findViewById(R.id.swDisableTouch);
        this.swPanZoom = rootView.findViewById(R.id.swPanZoom);
        this.swTouchSensitivity = rootView.findViewById(R.id.swTouchSensitivity);

        this.swLocalCursor = rootView.findViewById(R.id.swLocalCursor);
        this.rowSwapMouseButtons = rootView.findViewById(R.id.rowSwapMouseButtons);
        this.swSwapMouseButtons = rootView.findViewById(R.id.swSwapMouseButtons);

        this.btnHideBall = rootView.findViewById(R.id.btnHideBall);

        bindActions();
        syncState(false);
    }

    @NonNull View getView() { return rootView; }
    int getActiveInputSegment() { return activeInputSegment; }

    private void resetExitTileAppearance() {
        exitConfirmExpanded = false;
        if (tileExit != null) {
            tileExit.removeCallbacks(autoResetExitConfirmRunnable);
            tileExit.setBackgroundResource(R.drawable.sidebar_bg_tile);
        }
        if (tileExitLabel != null) {
            tileExitLabel.setText(R.string.sidebar_tile_exit);
            tileExitLabel.setTypeface(Typeface.DEFAULT);
        }
        if (exitConfirmBar != null) {
            exitConfirmBar.setVisibility(View.GONE);
        }
    }

    boolean collapseExitConfirmIfExpanded() {
        if (!exitConfirmExpanded) {
            return false;
        }
        resetExitTileAppearance();
        return true;
    }

    void resetTransientUi(int segment) {
        this.activeInputSegment = segment;
        resetExitTileAppearance();
        syncState(false);
    }

    private void bindActions() {
        tileExit.setOnClickListener(v -> {
            QuickSidebarDrawer.tickHaptic(v);
            if (!exitConfirmExpanded) {
                exitConfirmExpanded = true;
                tileExit.setBackgroundResource(R.drawable.sidebar_bg_danger_btn);
                if (tileExitLabel != null) {
                    tileExitLabel.setText(R.string.sidebar_tile_exit_confirm);
                    tileExitLabel.setTypeface(Typeface.DEFAULT_BOLD);
                }
                tileExit.removeCallbacks(autoResetExitConfirmRunnable);
                tileExit.postDelayed(autoResetExitConfirmRunnable, 3500L);
            } else {
                resetExitTileAppearance();
                host.closeAndRun(false, game::disconnect);
            }
        });

        rootView.findViewById(R.id.btnExitDisconnect).setOnClickListener(v -> {
            QuickSidebarDrawer.tickHaptic(v);
            host.closeAndRun(false, game::disconnect);
        });
        rootView.findViewById(R.id.btnExitQuitApp).setOnClickListener(v -> {
            QuickSidebarDrawer.tickHaptic(v);
            host.closeAndRun(false, game::quitSessionImmediately);
        });

        rootView.findViewById(R.id.tileRotate).setOnClickListener(v -> {
            QuickSidebarDrawer.tickHaptic(v);
            host.closeAndRun(false, host::onRotateRequested);
        });

        rootView.findViewById(R.id.tileScale).setOnClickListener(v -> {
            VibeMotionHelper.bounceMenuIcon(v);
            if (!game.isVideoScaleAdjustable()) {
                Toast.makeText(ctx, R.string.sidebar_scale_unavailable_3d, Toast.LENGTH_SHORT).show();
                return;
            }
            game.cycleVideoScaleMode();
            syncState(true);
        });

        tileSound.setOnClickListener(v -> {
            VibeMotionHelper.bounceMenuIcon(v);
            game.toggleAudioMuted();
            syncState(true);
        });

        segTabTouchWrap.setOnClickListener(v -> {
            QuickSidebarDrawer.tickHaptic(v);
            PreferenceConfiguration prefs = game.getPrefConfig();
            boolean changed = (activeInputSegment != SEG_SCREEN_TOUCH)
                    || (prefs != null && prefs.showVirtualMouse);
            activeInputSegment = SEG_SCREEN_TOUCH;
            game.setVirtualMouseEnabled(false);
            syncState(true);
            if (changed) {
                VibeMotionHelper.animateSegmentSwitch(segIndicatorTouch, segTouchBody);
            }
        });

        segTabMouseWrap.setOnClickListener(v -> {
            QuickSidebarDrawer.tickHaptic(v);
            PreferenceConfiguration prefs = game.getPrefConfig();
            boolean changed = (activeInputSegment != SEG_MOUSE_POINTER)
                    || (prefs == null || !prefs.showVirtualMouse);
            activeInputSegment = SEG_MOUSE_POINTER;
            game.setVirtualMouseEnabled(true);
            syncState(true);
            if (changed) {
                VibeMotionHelper.animateSegmentSwitch(segIndicatorMouse, segMouseBody);
            }
        });

        rowTabletTouch.setOnClickListener(v -> {
            QuickSidebarDrawer.tickHaptic(v);
            game.toggleDirectTouch();
            syncState(true);
        });

        rootView.findViewById(R.id.rowTouchGestures).setOnClickListener(v -> {
            PreferenceConfiguration prefs = game.getPrefConfig();
            if (prefs == null) return;
            QuickSidebarDrawer.tickHaptic(v);
            prefs.enableMultiTouchGestures = !prefs.enableMultiTouchGestures;
            ProfilesManager.getInstance().writeScopedBoolean(game,
                    StreamPrefContract.KEY_MULTI_TOUCH_GESTURES, prefs.enableMultiTouchGestures);
            syncState(true);
        });

        rowDisableTouch.setOnClickListener(v -> {
            QuickSidebarDrawer.tickHaptic(v);
            game.toggleDisableTouchOnVirtualMouse();
            syncState(true);
        });

        rootView.findViewById(R.id.rowPanZoom).setOnClickListener(v -> {
            QuickSidebarDrawer.tickHaptic(v);
            game.toggleZoomMode();
            syncState(true);
        });

        rootView.findViewById(R.id.rowTouchSensitivity).setOnClickListener(v -> {
            QuickSidebarDrawer.tickHaptic(v);
            game.switchTouchSensitivity();
            syncState(true);
        });

        rootView.findViewById(R.id.rowLocalCursor).setOnClickListener(v -> {
            QuickSidebarDrawer.tickHaptic(v);
            game.toggleLocalMouseCursor();
            syncState(true);
        });

        rowSwapMouseButtons.setOnClickListener(v -> {
            QuickSidebarDrawer.tickHaptic(v);
            PreferenceConfiguration prefs = game.getPrefConfig();
            if (prefs == null) return;
            prefs.swapVirtualButtons = !prefs.swapVirtualButtons;
            ProfilesManager.getInstance().writeScopedBoolean(game,
                    StreamPrefContract.KEY_SWAP_VIRTUAL_BUTTONS, prefs.swapVirtualButtons);
            syncState(true);
        });

        vspControlsHelper.bindActions(ctx, game, host, () -> syncState(true));

        rootView.findViewById(R.id.rowAutoClipboard).setOnClickListener(v -> {
            QuickSidebarDrawer.tickHaptic(v);
            game.toggleClipboardSync();
            syncState(true);
        });
        rootView.findViewById(R.id.btnSendFiles).setOnClickListener(v -> {
            QuickSidebarDrawer.tickHaptic(v);
            host.closeAndRun(false, () -> VibeInStreamFileHelper.showSendToPcChooser(game));
        });
        rootView.findViewById(R.id.btnFetchFiles).setOnClickListener(v -> {
            QuickSidebarDrawer.tickHaptic(v);
            host.closeAndRun(false, () -> VibeInStreamFileHelper.showFloatingFileBrowser(game, false));
        });
        btnHideBall.setOnClickListener(v -> {
            QuickSidebarDrawer.tickHaptic(v);
            boolean nowVisible = game.toggleFloatingButtonVisibility();
            if (nowVisible) {
                Toast.makeText(ctx, R.string.sidebar_ball_shown_hint, Toast.LENGTH_SHORT).show();
            } else if (game.isFloatingBallStealthHandleActive()) {
                Toast.makeText(ctx, R.string.sidebar_ball_stealth_hint, Toast.LENGTH_LONG).show();
            } else {
                Toast.makeText(ctx, R.string.sidebar_ball_hidden_hint, Toast.LENGTH_SHORT).show();
            }
            syncState(true);
            host.closeDrawer(true);
        });
    }

    void syncState(boolean animateSwitches) {
        boolean externalDisplay = game.isOnExternalDisplay();

        PreferenceConfiguration.ScaleMode scaleMode = game.getVideoScaleMode();
        if (scaleMode == PreferenceConfiguration.ScaleMode.FILL) {
            tileScaleLabel.setText(R.string.sidebar_tile_scale_fill);
        } else if (scaleMode == PreferenceConfiguration.ScaleMode.STRETCH) {
            tileScaleLabel.setText(R.string.sidebar_tile_scale_stretch);
        } else {
            tileScaleLabel.setText(R.string.sidebar_tile_scale_fit);
        }
        rootView.findViewById(R.id.tileScale).setAlpha(game.isVideoScaleAdjustable() ? 1f : 0.48f);

        boolean muted = game.isAudioMuted();
        tileSound.setBackgroundResource(muted ? R.drawable.sidebar_bg_tile : R.drawable.sidebar_bg_tile_active);
        tileSoundIcon.setImageResource(muted ? R.drawable.ic_sidebar_sound_off : R.drawable.ic_sidebar_sound_on);
        int soundTint = muted
                ? ContextCompat.getColor(ctx, R.color.sidebar_text_primary)
                : colorTextActive;
        tileSoundIcon.setColorFilter(soundTint);
        tileSoundLabel.setTextColor(soundTint);
        tileSoundLabel.setText(muted ? R.string.sidebar_tile_sound_muted : R.string.sidebar_tile_sound_on);
        tintFirstChildImage(tileExit, ContextCompat.getColor(ctx, R.color.vibe_error));
        tintFirstChildImage(rootView.findViewById(R.id.tileRotate), ContextCompat.getColor(ctx, R.color.sidebar_text_primary));
        tintFirstChildImage(rootView.findViewById(R.id.tileScale), ContextCompat.getColor(ctx, R.color.sidebar_text_primary));


        cardTouchMouse.setVisibility(game.allowChangeMouseMode ? View.VISIBLE : View.GONE);
        if (game.allowChangeMouseMode) {
            PreferenceConfiguration input = game.getPrefConfig();
            if (input != null) {
                activeInputSegment = input.showVirtualMouse ? SEG_MOUSE_POINTER : SEG_SCREEN_TOUCH;
            }
            boolean isTouchTab = (activeInputSegment == SEG_SCREEN_TOUCH);
            segTabTouchWrap.setSelected(isTouchTab);
            segTabMouseWrap.setSelected(!isTouchTab);
            segTabTouchText.setTextColor(isTouchTab ? colorTextActive : colorTextSecondary);
            segTabTouchText.setTypeface(isTouchTab ? Typeface.DEFAULT_BOLD : Typeface.DEFAULT);
            segTabMouseText.setTextColor(!isTouchTab ? colorTextActive : colorTextSecondary);
            segTabMouseText.setTypeface(!isTouchTab ? Typeface.DEFAULT_BOLD : Typeface.DEFAULT);
            segIndicatorTouch.setVisibility(isTouchTab ? View.VISIBLE : View.INVISIBLE);
            segIndicatorMouse.setVisibility(!isTouchTab ? View.VISIBLE : View.INVISIBLE);
            segTouchBody.setVisibility(isTouchTab ? View.VISIBLE : View.GONE);
            segMouseBody.setVisibility(!isTouchTab ? View.VISIBLE : View.GONE);

            rowTabletTouch.setVisibility(externalDisplay ? View.GONE : View.VISIBLE);
            swTabletTouch.setChecked(input != null && input.enableMultiTouchScreen, animateSwitches);
            PillSwitchView gestures = rootView.findViewById(R.id.swTouchGestures);
            gestures.setChecked(input != null && input.enableMultiTouchGestures, animateSwitches);
            swPanZoom.setChecked(game.isZoomModeEnabled(), animateSwitches);
            swTouchSensitivity.setChecked(game.isTouchSensitivityEnabled(), animateSwitches);

            rowDisableTouch.setVisibility(externalDisplay ? View.GONE : View.VISIBLE);
            swDisableTouch.setChecked(input != null
                    && (!input.enableMultiTouchScreen || input.disableTouchOnVirtualMouse), animateSwitches);
            rowSwapMouseButtons.setVisibility(input != null && input.showVirtualMouse ? View.VISIBLE : View.GONE);
            swSwapMouseButtons.setChecked(input != null && input.swapVirtualButtons, animateSwitches);
        }

        swLocalCursor.setChecked(game.isLocalCursorVisible(), animateSwitches);
        ((android.widget.TextView) rootView.findViewById(R.id.cursorModeLabel)).setText(
                game.isLocalCursorVisible() ? R.string.cursor_render_here : R.string.cursor_render_remote);
        PillSwitchView clipboard = rootView.findViewById(R.id.swAutoClipboard);
        clipboard.setChecked(game.getPrefConfig() != null && game.getPrefConfig().smartClipboardSync, animateSwitches);

        vspControlsHelper.syncSwitches(game, animateSwitches);
        streamControls.refresh();
        displayScale.render();

        btnHideBall.setVisibility(externalDisplay ? View.GONE : View.VISIBLE);
        if (!externalDisplay) {
            btnHideBall.setText(game.isFloatingBallVisible()
                    ? R.string.sidebar_action_hide_ball
                    : R.string.sidebar_action_show_ball);
        }
    }

    private static void tintFirstChildImage(@Nullable View group, int color) {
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

}
