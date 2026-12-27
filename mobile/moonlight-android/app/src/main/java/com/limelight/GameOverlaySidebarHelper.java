package com.limelight;

import android.annotation.SuppressLint;
import android.content.pm.ActivityInfo;
import android.content.res.Configuration;
import android.os.Build;
import android.text.TextUtils;
import android.view.Gravity;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowInsets;
import android.widget.FrameLayout;
import android.widget.ImageButton;
import android.widget.TextView;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;
import androidx.appcompat.app.AlertDialog;

import com.limelight.binding.input.GameInputDevice;
import com.limelight.utils.VibeConnectionStatus;
import com.limelight.binding.video.VideoPerfHudFormatter;
import com.limelight.preferences.StreamPrefContract;
import com.limelight.profiles.ProfilesManager;
import com.limelight.utils.ExternalDisplayControlActivity;
import com.limelight.utils.UiHelper;

import java.util.concurrent.atomic.AtomicReference;

/**
 * Floating ball, draggable zoom toggle button, sidebar drawer input/PiP suspension,
 * PiP overlay visibility, UI-thread HUD snapshot formatter/updater, and soft-keyboard focus
 * controller for {@link Game}.
 */
final class GameOverlaySidebarHelper {

    private static final int CLICK_ACTION_THRESHOLD = 10;

    private final Game game;
    final SessionNetworkDebug networkDebug;
    private final AtomicReference<String> pendingPerfHudText = new AtomicReference<>();
    private final AtomicReference<VideoPerfHudFormatter.PerfHudSnapshot> pendingPerfSnapshot =
            new AtomicReference<>();
    private final AtomicReference<VideoPerfHudFormatter.PerfHudSnapshot> latestPerfSnapshot =
            new AtomicReference<>();
    private final AtomicReference<String> latestPerfDirectText = new AtomicReference<>();
    private final AtomicReference<String> latestVspObsHudLine = new AtomicReference<>();
    private final Runnable applyPerfHudRunnable;

    private float zoomButtonDX, zoomButtonDY;
    private boolean isZoomButtonMoving = false;
    private float zoomButtonStartX, zoomButtonStartY;
    private boolean overlayToggleZoomButtonShown = false;

    private boolean sidebarInputSuspended = false;
    private boolean sidebarPipSuppressed = false;
    boolean wasInputGrabbedBeforeSidebar = true;
    private boolean wasZoomButtonVisibleBeforeSidebar = false;
    @Nullable private AlertDialog backDisconnectDialog;
    @Nullable private View recoveryBannerView;
    private boolean recoveryBannerActive = false;
    private final Runnable clearQuality = this::hideQualityHint;
    private final Runnable recoveryAutoHideFallback;

    GameOverlaySidebarHelper(Game game) {
        this.game = game;
        networkDebug = new SessionNetworkDebug(game);
        this.recoveryAutoHideFallback = () -> {
            if (game.vibeSessionCoordinator != null && game.vibeSessionCoordinator.isReconnecting()) {
                showStreamRecoveryBanner(R.string.vsp_link_stalled_reconnecting_toast, true);
            } else {
                hideStreamRecoveryBanner();
            }
        };
        this.applyPerfHudRunnable = () -> {
            VideoPerfHudFormatter.PerfHudSnapshot nextSnap = pendingPerfSnapshot.getAndSet(null);
            String directText = pendingPerfHudText.getAndSet(null);
            if (nextSnap != null) {
                latestPerfSnapshot.set(nextSnap);
                latestPerfDirectText.set(null);
            } else if (directText != null) {
                latestPerfDirectText.set(directText);
            }
            if ((nextSnap == null && directText == null)
                    || game.isHidingOverlays
                    || game.streamBackgrounded
                    || game.prefConfig == null
                    || !game.prefConfig.enablePerfOverlay) {
                return;
            }
            String nextText = (nextSnap != null)
                    ? nextSnap.format(game, game.prefConfig.enablePerfOverlayLite)
                    : directText;
            String vspLine = game.isVspWireObservabilityEnabled() ? latestVspObsHudLine.get() : null;
            if (vspLine != null && !vspLine.isEmpty()) {
                nextText = nextText + "\n" + vspLine;
            }
            TextView target = game.prefConfig.enablePerfOverlayLite
                    ? game.performanceOverlayLite
                    : game.performanceOverlayBig;
            if (target != null && !TextUtils.equals(target.getText(), nextText)) {
                target.setText(nextText);
            }
        };
    }

    Runnable getApplyPerfHudRunnable() {
        return applyPerfHudRunnable;
    }

    private void refreshVspObservabilityHudLine(@Nullable VideoPerfHudFormatter.PerfHudSnapshot snapshot) {
        if (game.vibeSessionCoordinator != null && game.vibeSessionCoordinator.isWireObservabilityEnabled()) {
            int avgDecUs = game.decoderRenderer != null ? game.decoderRenderer.getAverageDecodeTimeUsClampedU16() : 0;
            latestVspObsHudLine.set(networkDebug.record(snapshot, game.vibeSessionCoordinator.sampleDiagnostics(0, avgDecUs)));
        } else {
            latestVspObsHudLine.set(null);
        }
    }

    void onPerfUpdate(String text) {
        if (game.isHidingOverlays || game.streamBackgrounded
                || game.prefConfig == null || !game.prefConfig.enablePerfOverlay) {
            return;
        }
        refreshVspObservabilityHudLine(null);
        if (pendingPerfHudText.getAndSet(text) == null && game.timerHandler != null) {
            game.timerHandler.post(applyPerfHudRunnable);
        }
    }

    void onPerfSnapshot(@NonNull VideoPerfHudFormatter.PerfHudSnapshot snapshot) {
        if (game.isHidingOverlays || game.streamBackgrounded
                || game.prefConfig == null || !game.prefConfig.enablePerfOverlay) {
            return;
        }
        refreshVspObservabilityHudLine(snapshot);
        if (pendingPerfSnapshot.getAndSet(snapshot) == null && game.timerHandler != null) {
            game.timerHandler.post(applyPerfHudRunnable);
        }
    }

    @SuppressLint("ClickableViewAccessibility")
    void setupOverlayToggleButton() {
        ImageButton overlayToggleButton = game.overlayToggleButton;
        if (overlayToggleButton == null) {
            return;
        }
        if (game.prefConfig.showOverlayZoomToggleButton) {
            overlayToggleButton.setVisibility(View.VISIBLE);
            updateZoomButtonAppearance();
            overlayToggleButton.setOnTouchListener((view, event) -> {
                switch (event.getAction()) {
                    case MotionEvent.ACTION_DOWN:
                        zoomButtonStartX = event.getRawX();
                        zoomButtonStartY = event.getRawY();
                        zoomButtonDX = view.getX() - event.getRawX();
                        zoomButtonDY = view.getY() - event.getRawY();
                        isZoomButtonMoving = false;
                        return true;
                    case MotionEvent.ACTION_MOVE:
                        float newX = event.getRawX() + zoomButtonDX;
                        float newY = event.getRawY() + zoomButtonDY;
                        if (Math.abs(event.getRawX() - zoomButtonStartX) > CLICK_ACTION_THRESHOLD
                                || Math.abs(event.getRawY() - zoomButtonStartY) > CLICK_ACTION_THRESHOLD) {
                            isZoomButtonMoving = true;
                        }
                        int maxOffsetX = Math.max(0, game.getWindow().getDecorView().getWidth() - view.getWidth());
                        int maxOffsetY = Math.max(0, game.getWindow().getDecorView().getHeight() - view.getHeight());
                        view.setX(Math.max(0f, Math.min(newX, maxOffsetX)));
                        view.setY(Math.max(0f, Math.min(newY, maxOffsetY)));
                        return true;
                    case MotionEvent.ACTION_UP:
                        if (!isZoomButtonMoving) {
                            game.toggleZoomMode();
                            updateZoomButtonAppearance();
                        }
                        isZoomButtonMoving = false;
                        return true;
                    default:
                        return false;
                }
            });
        } else {
            overlayToggleButton.setVisibility(View.GONE);
        }
    }

    void updateZoomButtonAppearance() {
        ImageButton btn = game.overlayToggleButton;
        if (btn != null) {
            btn.setBackgroundResource(game.isPanZoomMode
                    ? R.drawable.floating_menu_button_active
                    : R.drawable.floating_menu_button);
            btn.setAlpha(1.0f);
        }
    }

    void clampOverlayToggleButtonToBounds() {
        ImageButton btn = game.overlayToggleButton;
        if (btn == null || btn.getVisibility() != View.VISIBLE) {
            return;
        }
        final View decor = game.getWindow().getDecorView();
        decor.post(() -> {
            ImageButton target = game.overlayToggleButton;
            if (target == null || decor.getWidth() <= 0 || decor.getHeight() <= 0) {
                return;
            }
            int maxX = Math.max(0, decor.getWidth() - target.getWidth());
            int maxY = Math.max(0, decor.getHeight() - target.getHeight());
            float clampedX = Math.max(0f, Math.min(target.getX(), maxX));
            float clampedY = Math.max(0f, Math.min(target.getY(), maxY));
            if (clampedX != target.getX()) {
                target.setX(clampedX);
            }
            if (clampedY != target.getY()) {
                target.setY(clampedY);
            }
        });
    }

    boolean hasAlternativeMenuTrigger() {
        return game.onExternelDisplay;
    }

    boolean shouldRequireFloatingBallWakeStep() {
        if (game.isVirtualControllerVisible()
                || game.isKeyboardControllerVisible()
                || Boolean.TRUE.equals(game.isKeyboardLayoutVisible())) {
            return true;
        }
        return game.prefConfig == null || !game.prefConfig.showVirtualMouse;
    }

    boolean toggleFloatingButtonVisibility() {
        boolean next;
        if (game.floatingBallController != null) {
            next = game.floatingBallController.toggleUserEnabled();
            if (game.prefConfig != null) {
                game.prefConfig.enableFloatingButton = next;
            }
            if (!game.isOnExternalDisplay()) {
                ProfilesManager.getInstance().writeScopedBoolean(
                        game, StreamPrefContract.KEY_ENABLE_FLOATING_BUTTON, next);
            }
        } else if (game.floatingMenuButton != null) {
            next = game.floatingMenuButton.getVisibility() == View.GONE;
            if (game.prefConfig != null) {
                game.prefConfig.enableFloatingButton = next;
            }
            if (!game.isOnExternalDisplay()) {
                ProfilesManager.getInstance().writeScopedBoolean(
                        game, StreamPrefContract.KEY_ENABLE_FLOATING_BUTTON, next);
            }
            game.floatingMenuButton.setVisibility(next ? View.VISIBLE : View.GONE);
        } else {
            next = false;
        }
        return next;
    }

    void applyPictureInPictureUiState(boolean enteringPip) {
        game.touchPointerController.setMouseInPip(enteringPip);
        if (enteringPip) {
            game.drainAllActiveInputs(true);
            if (game.gameMenuCallbacks != null) {
                game.gameMenuCallbacks.hideMenuImmediate();
            }
            if (ExternalDisplayControlActivity.instance != null) {
                ExternalDisplayControlActivity.instance.hideGameMenuImmediate();
            }
            if (game.floatingBallController != null) {
                game.floatingBallController.setSuppressedByPip(true);
            }
            overlayToggleZoomButtonShown = game.overlayToggleButton != null
                    && game.overlayToggleButton.getVisibility() == View.VISIBLE;
            if (overlayToggleZoomButtonShown) {
                game.overlayToggleButton.setVisibility(View.GONE);
            }
            if (game.keyBoardLayoutController != null && game.keyBoardLayoutController.isKeyboardVisible()) {
                game.keyBoardLayoutController.hide(true);
            }
            game.performanceOverlayView.setVisibility(View.GONE);
            game.notificationOverlayView.setVisibility(View.GONE);
            if (recoveryBannerView != null) {
                recoveryBannerView.setVisibility(View.GONE);
            }
            if (game.controllerHandler != null) {
                game.controllerHandler.disableSensors();
            }
            UiHelper.notifyStreamEnteringPiP(game);
        } else {
            if (game.floatingBallController != null) {
                game.floatingBallController.setSuppressedByPip(false);
            }
            if (overlayToggleZoomButtonShown && game.overlayToggleButton != null) {
                game.overlayToggleButton.setVisibility(View.VISIBLE);
                clampOverlayToggleButtonToBounds();
            }
            if (game.keyBoardLayoutController != null && game.keyBoardLayoutController.shown) {
                game.keyBoardLayoutController.showPreferred();
            }
            if (game.prefConfig != null && game.prefConfig.enablePerfOverlay) {
                game.performanceOverlayView.setVisibility(View.VISIBLE);
            }
            game.notificationOverlayView.setVisibility(game.requestedNotificationOverlayVisibility);
            if (recoveryBannerActive && recoveryBannerView != null) {
                recoveryBannerView.setVisibility(View.VISIBLE);
            }
            if (game.controllerHandler != null) {
                game.controllerHandler.enableSensors();
            }
            UiHelper.notifyStreamExitingPiP(game);
        }
    }

    void onSidebarVisibilityChanged(boolean open) {
        game.touchPointerController.setMouseInDrawer(open);
        if (game.floatingBallController != null) {
            game.floatingBallController.setSuppressedByDrawer(open);
        }
        if (open) {
            if (game.keyBoardLayoutController != null && game.keyBoardLayoutController.isSystemKeyboardOpen()) {
                game.keyBoardLayoutController.hide();
            }
            game.drainAllActiveInputs(true);
            if (!sidebarPipSuppressed) {
                sidebarPipSuppressed = true;
                game.suppressPipRefCount++;
                game.updatePipAutoEnter();
            }
            if (!sidebarInputSuspended) {
                sidebarInputSuspended = true;
                wasInputGrabbedBeforeSidebar = game.grabbedInput;
                wasZoomButtonVisibleBeforeSidebar = game.overlayToggleButton != null
                        && game.overlayToggleButton.getVisibility() == View.VISIBLE;
                if (wasZoomButtonVisibleBeforeSidebar) {
                    game.overlayToggleButton.setVisibility(View.GONE);
                }
                if (game.grabbedInput) {
                    game.setInputGrabState(false);
                }
            }
        } else {
            if (sidebarPipSuppressed) {
                sidebarPipSuppressed = false;
                game.suppressPipRefCount = Math.max(0, game.suppressPipRefCount - 1);
                game.updatePipAutoEnter();
            }
            boolean inPip = Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && game.isInPictureInPictureMode();
            if (game.streamContainer != null && !game.isOnExternalDisplay()) {
                game.streamContainer.requestFocus();
            }
            if (sidebarInputSuspended) {
                sidebarInputSuspended = false;
                if (wasZoomButtonVisibleBeforeSidebar
                        && game.overlayToggleButton != null
                        && !inPip && !game.isHidingOverlays) {
                    game.overlayToggleButton.setVisibility(View.VISIBLE);
                }
                if (wasInputGrabbedBeforeSidebar && !inPip) {
                    game.setInputGrabState(true);
                    if (!game.cursorVisible) {
                        game.inputCaptureProvider.hideCursor();
                    }
                }
            }
            if (!inPip) {
                game.hideSystemUi(100);
            }
        }
    }

    boolean isImeCurrentlyVisible() {
        if (game.keyBoardLayoutController != null && game.keyBoardLayoutController.isSystemKeyboardOpen()) {
            return true;
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            try {
                WindowInsets wi = game.getWindow().getDecorView().getRootWindowInsets();
                if (wi != null && wi.isVisible(WindowInsets.Type.ime())) {
                    return true;
                }
            } catch (Throwable ignored) {
            }
        }
        return false;
    }

    void requestStreamFocusAndShowKeyboard() {
        if (game.isOnExternalDisplay() && ExternalDisplayControlActivity.instance != null) {
            ExternalDisplayControlActivity.instance.requestControllerFocusAndShowKeyboard();
            return;
        }
        game.immersion.cancel();
        if (game.keyBoardLayoutController == null) game.controlFacade.initKeyBoardLayoutController();
        game.keyBoardLayoutController.showPreferred();
    }

    void toggleSoftKeyboard() {
        if (game.isOnExternalDisplay()) {
            ExternalDisplayControlActivity.toggleKeyboard();
        } else if (game.keyBoardLayoutController != null && game.keyBoardLayoutController.isKeyboardVisible()) {
            game.keyBoardLayoutController.hide();
        } else {
            requestStreamFocusAndShowKeyboard();
        }
    }

    void handleBackPressed() {
        if (backDisconnectDialog != null && backDisconnectDialog.isShowing()) {
            backDisconnectDialog.dismiss();
            backDisconnectDialog = null;
            return;
        }
        if (game.isSidebarMenuOpen()) {
            hideGameMenu();
            return;
        }
        if (game.keyBoardLayoutController != null && game.keyBoardLayoutController.isKeyboardVisible()) {
            game.keyBoardLayoutController.hide();
            return;
        }
        if (game.isFinishing() || game.isDestroyed()) {
            return;
        }
        AlertDialog dialog = com.limelight.utils.VibeDialogs.builder(game)
                .setTitle(R.string.sidebar_back_disconnect_title)
                .setMessage(R.string.sidebar_back_disconnect_msg)
                .setNegativeButton(R.string.cancel, (d, which) -> d.dismiss())
                .setPositiveButton(R.string.sidebar_exit_disconnect_only, (d, which) -> {
                    d.dismiss();
                    game.disconnect();
                })
                .create();
        dialog.setOnDismissListener(d -> {
            if (backDisconnectDialog == d) {
                backDisconnectDialog = null;
            }
            if (!game.isFinishing()) {
                game.hideSystemUi(400);
            }
        });
        backDisconnectDialog = dialog;
        dialog.show();
    }

    void showGameMenu(@Nullable GameInputDevice device) {
        GameInputDevice effectiveDevice = (device != null) ? device : game.getPrimaryGamepadDevice();
        if (game.isOnExternalDisplay()) {
            ExternalDisplayControlActivity.toggleGameMenu(effectiveDevice);
        } else if (game.gameMenuCallbacks != null) {
            game.gameMenuCallbacks.showMenu(effectiveDevice);
        }
    }

    void hideGameMenu() {
        if (game.isOnExternalDisplay()) {
            ExternalDisplayControlActivity.hideExternalGameMenu();
        }
        if (game.gameMenuCallbacks != null) {
            game.gameMenuCallbacks.hideMenu();
        }
    }

    void rotateScreen() {
        if (game.currentOrientation == Configuration.ORIENTATION_LANDSCAPE) {
            game.currentOrientation = Configuration.ORIENTATION_PORTRAIT;
            game.setRequestedOrientation(ActivityInfo.SCREEN_ORIENTATION_USER_PORTRAIT);
        } else {
            game.currentOrientation = Configuration.ORIENTATION_LANDSCAPE;
            game.setRequestedOrientation(ActivityInfo.SCREEN_ORIENTATION_USER_LANDSCAPE);
        }
    }

    void openVspUtf8ImeDialog() {
        if (game.vibeSessionCoordinator != null) {
            game.vibeSessionCoordinator.showUtf8ImeCommitDialog(
                    text -> game.keyboardInputController.getImeCommitRouter().commitText(text));
        }
    }

    boolean toggleAudioMuted() {
        if (game.audioRenderer == null) {
            return false;
        }
        boolean next = !game.audioRenderer.isMuted();
        game.audioRenderer.setMuted(next);
        game.lifecycleHelper.syncKeepAliveService();
        return next;
    }

    void toggleHUD() {
        game.prefConfig.enablePerfOverlay = !game.prefConfig.enablePerfOverlay;
        if (!game.prefConfig.enablePerfOverlay) {
            networkDebug.stop();
            latestPerfSnapshot.set(null);
            latestPerfDirectText.set(null);
        }
        latestVspObsHudLine.set(null);
        game.performanceOverlayLite.setText("");
        game.performanceOverlayBig.setText("");
        com.limelight.profiles.DeviceStreamSettings.saveHud(game, game.prefConfig.enablePerfOverlay);
        game.bootstrapHelper.configureInitialPerfOverlay();
    }

    void refreshPerfOverlayConfig() {
        if (game.prefConfig == null) {
            return;
        }
        game.bootstrapHelper.configureInitialPerfOverlay();
        if (!game.prefConfig.enablePerfOverlay || game.isHidingOverlays) {
            return;
        }
        VideoPerfHudFormatter.PerfHudSnapshot snap = latestPerfSnapshot.get();
        String direct = latestPerfDirectText.get();
        if (snap != null) {
            pendingPerfSnapshot.set(snap);
            applyPerfHudRunnable.run();
        } else if (direct != null) {
            pendingPerfHudText.set(direct);
            applyPerfHudRunnable.run();
        }
    }

    void hideQualityHint() {
        if (game.conn != null || game.notificationOverlayView == null) return;
        game.notificationOverlayView.removeCallbacks(clearQuality);
        game.requestedNotificationOverlayVisibility = View.GONE;
        game.notificationOverlayView.setVisibility(View.GONE);
    }

    void onStreamQuality(long handle, int warning) {
        game.runOnUiThread(() -> {
            if (game.vibeSessionCoordinator == null || game.conn != null || handle <= 0
                    || handle != game.vibeSessionCoordinator.getActiveVspClientHandle()) return;
            if (game.connected && !game.sessionTornDown && !game.streamBackgrounded
                    && !game.isFinishing() && !game.vibeSessionCoordinator.isReconnecting()) {
                game.bootstrapHelper.syncActiveRouteProfileIfNeeded();
                if (game.isSidebarMenuOpen() && game.gameMenuCallbacks != null) {
                    game.gameMenuCallbacks.refreshStateIfOpen();
                }
            }
            hideQualityHint();
            if (warning == 0 || game.notificationOverlayView == null || game.prefConfig == null
                    || game.prefConfig.disableWarnings || game.sessionTornDown || !game.connected
                    || game.streamBackgrounded || game.isFinishing() || game.isHidingOverlays
                    || game.isSidebarMenuOpen() || recoveryBannerActive
                    || game.vibeSessionCoordinator.isReconnecting()) return;
            int message;
            switch (warning) {
                case 1: message = R.string.vibe_warn_network; break;
                case 2: message = R.string.vibe_warn_delivery; break;
                case 3: message = R.string.vibe_warn_decoder; break;
                default: return;
            }
            game.notificationOverlayView.setText(message);
            game.requestedNotificationOverlayVisibility = View.VISIBLE;
            game.notificationOverlayView.setVisibility(View.VISIBLE);
            // A still picture or a lost transport may stop the video clock.
            game.notificationOverlayView.postDelayed(clearQuality, 6000);
        });
    }

    void showStreamRecoveryBanner(final int messageResId, final boolean persistentWhileReconnecting) {
        game.runOnUiThread(() -> {
            hideQualityHint();
            if (game.sessionTornDown || game.explicitExitRequested || game.isFinishing()) {
                return;
            }
            if (game.connectionProgress != null) {
                game.connectionProgress.setMessage(game.getString(messageResId));
                return;
            }
            game.displayTransition.clear();
            int title = messageResId == R.string.vibe_host_updating
                    ? R.string.vibe_host_update_title : R.string.vibe_status_resuming;
            if (recoveryBannerView == null) {
                View root = game.findViewById(android.R.id.content);
                if (!(root instanceof ViewGroup)) return;
                recoveryBannerView = VibeConnectionStatus.create(game, game.getText(title),
                        game.getText(messageResId), true);
                FrameLayout.LayoutParams lp = new FrameLayout.LayoutParams(
                        ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT, Gravity.CENTER);
                int margin = Math.round(16f * game.getResources().getDisplayMetrics().density);
                lp.setMargins(margin, 0, margin, 0);
                ((ViewGroup) root).addView(recoveryBannerView, lp);
            } else {
                ((TextView) recoveryBannerView.findViewById(R.id.vibeConnectionTitle)).setText(title);
                VibeConnectionStatus.update(recoveryBannerView, game.getText(messageResId));
            }
            recoveryBannerActive = true;
            if (!game.isHidingOverlays) {
                recoveryBannerView.setVisibility(View.VISIBLE);
            }
            armRecoveryFrameDismissListener();
            if (game.timerHandler != null) {
                game.timerHandler.removeCallbacks(recoveryAutoHideFallback);
                if (!persistentWhileReconnecting) {
                    game.timerHandler.postDelayed(recoveryAutoHideFallback, 2000L);
                }
            }
        });
    }

    private void armRecoveryFrameDismissListener() {
        if (game.decoderRenderer == null) {
            return;
        }
        game.decoderRenderer.setNextFrameRenderedListener(() -> game.runOnUiThread(() -> {
            if (!recoveryBannerActive) {
                return;
            }
            if (game.vibeSessionCoordinator != null && game.vibeSessionCoordinator.isReconnecting()) {
                armRecoveryFrameDismissListener();
                return;
            }
            hideStreamRecoveryBanner();
        }));
    }

    void hideStreamRecoveryBanner() {
        if (recoveryBannerActive && game.connected) game.immersion.restore();
        recoveryBannerActive = false;
        if (game.timerHandler != null) {
            game.timerHandler.removeCallbacks(recoveryAutoHideFallback);
        }
        if (game.decoderRenderer != null) {
            game.decoderRenderer.setNextFrameRenderedListener(null);
        }
        if (recoveryBannerView != null) {
            recoveryBannerView.setVisibility(View.GONE);
        }
        // A reconnect can replace the QUIC handle without recreating Game.
        // Retire the previous cursor waiter and attach to the replacement.
        RouteProfileSync.syncReconnectedSession(game);
        if (game.connected && !game.sessionTornDown && !game.streamBackgrounded &&
                game.vibeSessionCoordinator != null && game.cursorRenderer.start()) {
            game.displayTransition.prepare(game.vibeSessionCoordinator);
            game.displayTransition.begin();
            game.displayScale.onOutputChanging();
        }
    }
}
