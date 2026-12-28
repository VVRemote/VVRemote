package com.limelight;

import android.annotation.SuppressLint;
import androidx.appcompat.app.AlertDialog;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.content.res.Configuration;
import android.hardware.input.InputManager;
import android.os.Build;
import android.os.PowerManager;
import android.os.SystemClock;
import android.view.Surface;
import android.view.View;
import android.view.WindowManager;
import android.widget.FrameLayout;
import android.widget.Toast;

import androidx.annotation.NonNull;
import com.limelight.profiles.DeviceStreamSettings;

import com.limelight.binding.input.driver.UsbDriverService;
import com.limelight.binding.input.virtual_controller.VirtualController;
import com.limelight.binding.input.virtual_controller.keyboard.KeyBoardController;
import com.limelight.binding.input.virtual_controller.keyboard.KeyBoardLayoutController;
import com.limelight.nvstream.StreamConfiguration;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.preferences.StreamPrefContract;
import com.limelight.profiles.ProfilesManager;
import com.limelight.utils.Dialog;
import com.limelight.utils.ExternalDisplayControlActivity;
import com.limelight.utils.SafeServiceBinder;
import com.limelight.utils.VibeProgressDialog;

import java.util.Objects;

/**
 * Activity lifecycle transition handler, input drain orchestrator, virtual/keyboard overlay
 * toggler, video scale controller, and notification control facade extracted from {@link Game}.
 */
final class GameSessionControlFacade {

    private final Game game;
    private boolean standaloneDecoderStopped;

    GameSessionControlFacade(Game game) {
        this.game = game;
    }

    static SafeServiceBinder<UsbDriverService.UsbDriverBinder> createUsbDriverBinder(Game game) {
        return new SafeServiceBinder<>(
                UsbDriverService.UsbDriverBinder.class,
                "Game->UsbDriverService",
                new SafeServiceBinder.Listener<UsbDriverService.UsbDriverBinder>() {
                    @Override
                    public void onConnected(@NonNull UsbDriverService.UsbDriverBinder binder) {
                        binder.setListener(game.controllerHandler);
                        binder.setStateListener(game);
                        binder.start();
                    }

                    @Override
                    public void onDisconnected() {
                    }
                });
    }

    void initKeyboardController() {
        if (game.keyBoardLayoutController == null) initKeyBoardLayoutController();
        game.keyBoardLayoutController.switchSpecial();
    }

    void initKeyBoardLayoutController() {
        game.keyBoardLayoutController = new KeyBoardLayoutController(
                (FrameLayout) game.rootView, game, game.prefConfig, game);
        game.keyBoardLayoutController.setInputTarget(game.streamContainer);
        game.keyBoardLayoutController.setSpecialProvider(() -> {
            game.keyBoardController = new KeyBoardController(game.conn, (FrameLayout) game.rootView, game, game.prefConfig, game);
            return game.keyBoardController;
        });
        game.keyBoardLayoutController.setViewCallbacks(new KeyBoardLayoutController.ViewCallbacks() {
            @Override public void onKeyboardControllerVisibilityChange(boolean open) {
                if (!open && !game.sessionTornDown && !game.isSidebarMenuOpen()) game.hideSystemUi(350);
            }
            @Override public void onKeyboardTopChanged(int top) {
                game.touchPointerController.setKeyboardTop(top);
            }
        });
    }

    void toggleFullKeyboard() {
        if (game.isOnExternalDisplay()) {
            ExternalDisplayControlActivity.toggleFullKeyboard();
            return;
        }
        if (game.keyBoardLayoutController == null) {
            initKeyBoardLayoutController();
        }
        game.keyBoardLayoutController.toggleVisibility();
    }

    void handleConfigurationChanged(@NonNull Configuration newConfig, long lastPipExitUptimeMs) {
        game.drainAllActiveInputs(true);
        game.displayModeHelper.setPreferredOrientationForActivity();

        if (game.keyBoardLayoutController != null) {
            game.keyBoardLayoutController.refreshLayout();
        }
        if (game.floatingBallController != null) {
            game.floatingBallController.onConfigurationChanged();
        }
        if (!game.isHidingOverlays && game.gameMenuCallbacks instanceof GameMenu) {
            ((GameMenu) game.gameMenuCallbacks).onConfigurationChanged();
        }
        boolean inPipNow = Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && game.isInPictureInPictureMode();
        boolean withinPipExitCooldown = (SystemClock.uptimeMillis() - lastPipExitUptimeMs) < 1500L;
        if (!inPipNow && !game.isHidingOverlays && !withinPipExitCooldown
                && game.vibeSessionCoordinator != null
                && game.prefConfig != null
                && game.prefConfig.autoInvertVideoResolution && !game.prefConfig.followHostResolution) {
            boolean wantPortrait = newConfig.orientation == Configuration.ORIENTATION_PORTRAIT;
            com.limelight.vibe.VibeStreamProfile cur = game.vibeSessionCoordinator.getStreamProfile();
            int hi = Math.max(cur.width, cur.height);
            int lo = Math.min(cur.width, cur.height);
            if (game.conn == null) {
                game.bootstrapHelper.applyLiveStreamProfile(new com.limelight.vibe.VibeStreamProfile(
                        wantPortrait ? lo : hi, wantPortrait ? hi : lo, cur.fpsX100,
                        cur.bitrateKbps), false, null, ignored -> {});
            } else {
                game.vibeSessionCoordinator.onDisplayGeometryOrRateChanged(
                        false, wantPortrait ? lo : hi, wantPortrait ? hi : lo, cur.fpsX100);
            }
        }
        game.overlaySidebarHelper.clampOverlayToggleButtonToBounds();
    }

    void handleWindowFocusChanged(boolean hasFocus) {
        if (game.controllerHandler != null) game.controllerHandler.onGamepadFocus(hasFocus);
        if (hasFocus) game.immersion.restore();
        else game.immersion.cancel();
        game.clipboardSyncHelper.handleFocusChange(hasFocus);
        game.keyboardInputController.resetModifiersAndSpecialCombo();
        if (!hasFocus && game.connected) {
            game.drainAllActiveInputs(true);
            if (game.vibeSessionCoordinator != null) {
                game.vibeSessionCoordinator.onWindowFocusLostOrBackground();
            }
        } else if (hasFocus && !game.streamBackgrounded && !game.explicitExitRequested && !game.isFinishing()) {
            if (game.vibeSessionCoordinator != null) {
                game.vibeSessionCoordinator.onWindowFocusRegainedOrForeground();
            }
        }
        if (game.inputCaptureProvider != null) {
            game.inputCaptureProvider.onWindowFocusChanged(hasFocus);
        }
    }

    void setInputGrabState(boolean grab) {
        if (game.inputCaptureProvider != null) {
            if (grab) {
                game.inputCaptureProvider.enableCapture();
                if (game.cursorVisible) {
                    game.inputCaptureProvider.showCursor();
                }
            } else {
                game.inputCaptureProvider.disableCapture();
            }
        }
        game.setMetaKeyCaptureState(grab);
        game.grabbedInput = grab;
    }

    void restoreForegroundInteractiveState() {
        game.hideSystemUi(50);
        if (game.streamContainer != null && !game.isSidebarMenuOpen()) {
            game.streamContainer.requestFocus();
        }
        if (game.connected && !game.streamBackgrounded && game.hasWindowFocus()) {
            if (!game.isSidebarMenuOpen() && !game.grabbedInput) {
                game.setInputGrabState(true);
            }
            if (game.decoderRenderer != null && game.streamContainer != null
                    && game.streamContainer.isSurfaceReady()) {
                game.decoderRenderer.notifyVideoForeground(game.streamContainer.getSurface());
            }
            if (game.audioRenderer != null) {
                game.audioRenderer.notifyAudioForeground();
            }
        }
    }

    void handleNewIntent(Intent intent) {
        if (intent == null) {
            return;
        }
        boolean hasAppId = intent.hasExtra(Game.EXTRA_APP_ID);
        String targetAppUuid = intent.getStringExtra(Game.EXTRA_APP_UUID);
        if (!hasAppId && (targetAppUuid == null || targetAppUuid.isEmpty())) {
            restoreForegroundInteractiveState();
            return;
        }
        int targetAppId = intent.getIntExtra(Game.EXTRA_APP_ID, StreamConfiguration.INVALID_APP_ID);
        String targetPcUuid = intent.getStringExtra(Game.EXTRA_PC_UUID);
        String targetHost = intent.getStringExtra(Game.EXTRA_HOST);
        boolean sameHost = (targetPcUuid != null && !targetPcUuid.isEmpty()
                && game.pcUuid != null && !game.pcUuid.isEmpty())
                ? targetPcUuid.equals(game.pcUuid)
                : (Objects.equals(targetHost, game.host) || (targetPcUuid == null && game.pcUuid != null));
        boolean sameApp = (targetAppId > 0 && game.appId > 0 && targetAppId == game.appId)
                || (targetAppUuid != null && !targetAppUuid.isEmpty() && targetAppUuid.equals(game.appUUID))
                || (game.appId <= 0 && (game.connecting || game.connected));
        if ((game.connecting || game.connected) && !game.explicitExitRequested && !game.displayedFailureDialog
                && sameHost && sameApp) {
            if (game.appId <= 0 && targetAppId > 0) {
                game.appId = targetAppId;
            }
            restoreForegroundInteractiveState();
            return;
        }
        game.lifecycleHelper.clearPendingBackgroundFailure();
        game.restartingSession = true;
        game.explicitExitRequested = true;
        teardownStreamSession(false);
        game.setIntent(intent);
        game.recreate();
    }

    void handleOnStart() {
        if (game.displayedFailureDialog) {
            game.streamBackgrounded = false;
            return;
        }
        if (game.prefConfig != null) {
            SharedPreferences activePrefs =
                    DeviceStreamSettings.effective(game, DeviceStreamSettings.deviceId(game));
            if (activePrefs != null) {
                game.prefConfig.keepStreamInBackground = activePrefs.getBoolean(
                        PreferenceConfiguration.CHECKBOX_KEEP_STREAM_IN_BACKGROUND,
                        game.prefConfig.keepStreamInBackground);
            }
        }
        game.lifecycleHelper.acquireForegroundWifiLocks();
        if (game.streamBackgrounded) {
            game.streamBackgrounded = false;
            game.lifecycleHelper.resumeRouteSyncIfNeeded();
            if (game.connected && !game.explicitExitRequested && !game.isFinishing()) {
                game.overlaySidebarHelper.showStreamRecoveryBanner(R.string.vsp_stream_resuming_toast, false);
            }
            if (game.streamContainer != null) {
                game.streamContainer.onStreamResumed();
            }
            if (game.decoderRenderer != null) {
                Surface existingSurface = (game.streamContainer != null && game.streamContainer.isSurfaceReady())
                        ? game.streamContainer.getSurface() : null;
                game.decoderRenderer.notifyVideoForeground(existingSurface);
            }
            if (game.audioRenderer != null) {
                game.audioRenderer.notifyAudioForeground();
            }
            if (game.connected) {
                game.getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
                game.lifecycleHelper.syncKeepAliveService();
                boolean inPip = Build.VERSION.SDK_INT >= Build.VERSION_CODES.O
                        && game.isInPictureInPictureMode();
                if (!inPip) {
                    if (game.controllerHandler != null) {
                        game.controllerHandler.enableSensors();
                    }
                    game.hideSystemUi(300);
                    if (!game.isSidebarMenuOpen()) {
                        game.timerHandler.postDelayed(() -> {
                            if (game.connected && !game.streamBackgrounded && !game.isSidebarMenuOpen()) {
                                game.setInputGrabState(true);
                            }
                        }, 250);
                    }
                }
            }
        }
    }

    void handleOnResume() {
        if (game.lifecycleHelper.presentPendingBackgroundFailureIfNeeded() || game.displayedFailureDialog) {
            return;
        }
        game.immersion.restore();
        game.displayModeHelper.refreshDisplayRequest();
        if (!game.explicitExitRequested && !game.isFinishing() && game.hasWindowFocus()
                && game.vibeSessionCoordinator != null) {
            game.vibeSessionCoordinator.onWindowFocusRegainedOrForeground();
        }
        if (game.connected && !game.explicitExitRequested && !game.isFinishing() && !game.isSidebarMenuOpen()) {
            boolean inPip = Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && game.isInPictureInPictureMode();
            if (!inPip) {
                if (game.controllerHandler != null) {
                    game.controllerHandler.enableSensors();
                }
                game.hideSystemUi(300);
                if (!game.grabbedInput) {
                    game.setInputGrabState(true);
                }
            }
        }
    }

    void handleOnPause() {
        if (game.controllerHandler != null) game.controllerHandler.onGamepadFocus(false);
        game.immersion.cancel();
        game.displayTransition.clear();
        if (game.isFinishing() || game.explicitExitRequested) {
            if (game.controllerHandler != null) {
                game.controllerHandler.stop();
            }
            game.setInputGrabState(false);
        } else {
            game.drainAllActiveInputs(true);
            if (game.grabbedInput && !game.isOnExternalDisplay()) {
                game.setInputGrabState(false);
            }
        }
    }

    void handleOnStop() {
        if (game.vibeSessionCoordinator != null) {
            game.vibeSessionCoordinator.onWindowFocusLostOrBackground();
        }
        // Keep the user's recovery choices, including expanded details, while
        // Android covers this window with Help or another app. The stream has ended.
        if (game.displayedFailureDialog && !game.explicitExitRequested && !game.isFinishing()
                && !game.sessionTornDown && !game.isDestroyed()) {
            game.streamBackgrounded = true;
            return;
        }
        if (game.shouldKeepStreamInBackground()) {
            if (game.gameMenuCallbacks != null) {
                game.gameMenuCallbacks.hideMenuImmediate();
            }
            if (ExternalDisplayControlActivity.instance != null) {
                ExternalDisplayControlActivity.instance.hideGameMenuImmediate();
            }
            game.streamBackgrounded = true;
            game.overlaySidebarHelper.hideQualityHint();
            game.lifecycleHelper.releaseLowLatencyWifiLockOnly();
            game.drainAllActiveInputs(true);
            if (game.controllerHandler != null) {
                game.controllerHandler.disableSensors();
            }
            if (game.streamContainer != null) {
                game.streamContainer.onStreamPaused();
            }
            if (game.decoderRenderer != null) {
                PowerManager pm = (PowerManager) game.getSystemService(Context.POWER_SERVICE);
                boolean screenOff = pm != null && !pm.isInteractive();
                boolean forceDetach = (game.streamContainer != null && game.streamContainer.is3DMode())
                        || screenOff;
                game.decoderRenderer.notifyVideoBackground(forceDetach);
            }
            if (game.audioRenderer != null) {
                game.audioRenderer.notifyAudioBackground();
            }
            game.lifecycleHelper.syncKeepAliveService();
            return;
        }

        VibeProgressDialog.dismissFor(game);
        teardownStreamSession(!game.restartingSession);
    }

    void handleSurfaceDestroyed(boolean attemptedConnection) {
        if (!game.surfaceCreated) {
            return;
        }
        game.surfaceCreated = false;
        if (attemptedConnection && game.decoderRenderer != null) {
            if (game.shouldKeepStreamInBackground()) {
                game.decoderRenderer.detachSurfaceForBackground();
                return;
            }
            game.decoderRenderer.prepareForStop();
            if (game.connecting || game.connected) {
                game.lifecycleHelper.stopConnectionAsync();
            }
        }
    }

    void handleOnDestroyCleanup() {
        Game.clearActiveSession(game);
        if (game.timerHandler != null) {
            game.timerHandler.removeCallbacksAndMessages(null);
        }
        if (game.floatingBallController != null) {
            game.floatingBallController.destroy();
        }
        MoonBridge.setPostDrainKeySyncCallback(null);
        if (game.vibeSessionCoordinator != null) {
            game.vibeSessionCoordinator.destroy();
        }
        if (game.gameMenuCallbacks instanceof GameMenu) {
            ((GameMenu) game.gameMenuCallbacks).destroy();
        }
        if (game.decoderRenderer != null && game.conn == null) {
            stopStandaloneDecoder();
        }

        game.displayModeHelper.unregisterExternalDisplayListener();
        if (game.prefConfig != null && game.prefConfig.enableFullExDisplay) {
            game.displayModeHelper.handleDisplayRemoved();
        }
        if (game.controllerHandler != null) {
            game.controllerHandler.destroy();
        }
        if (game.keyboardTranslator != null) {
            InputManager inputManager = (InputManager) game.getSystemService(Context.INPUT_SERVICE);
            if (inputManager != null) {
                inputManager.unregisterInputDeviceListener(game.keyboardTranslator);
            }
        }
        if (game.panZoomHandler != null && game.panZoomHandler.hasUserChanges()) {
            SharedPreferences local = DeviceStreamSettings.storage(game, DeviceStreamSettings.deviceId(game));
            if (local != null) local.edit()
                    .putFloat(StreamPrefContract.KEY_ZOOM_SCALE, game.panZoomHandler.getScaleFactor())
                    .putFloat(StreamPrefContract.KEY_PAN_OFFSET_X, game.panZoomHandler.getChildX())
                    .putFloat(StreamPrefContract.KEY_PAN_OFFSET_Y, game.panZoomHandler.getChildY())
                    .apply();
        }
        game.usbDriverServiceBinder.unbind(game);
        if (game.inputCaptureProvider != null) {
            game.inputCaptureProvider.destroy();
        }
        if (game.streamContainer != null) {
            game.streamContainer.onDestroy();
        }
    }

    void drainAllActiveInputs(boolean sendReleasePackets) {
        game.touchPointerController.cancelVirtualMouse(sendReleasePackets);
        if (game.keyBoardController != null) {
            game.keyBoardController.drainAndReleaseAllElements(sendReleasePackets);
        }
        if (game.keyBoardLayoutController != null) {
            game.keyBoardLayoutController.releaseAllStickyAndPressedKeys(sendReleasePackets);
        }
        boolean nativeMultiTouchActive =
                (game.prefConfig != null && game.prefConfig.enableMultiTouchScreen)
                        || game.inputDrainCoordinator.hasActiveNativeTouchOrPen();
        game.inputDrainCoordinator.attachVspSessionCoordinator(game.vibeSessionCoordinator);
        game.touchPointerController.lastButtonState = game.inputDrainCoordinator.drainAllActiveInputs(
                game.conn,
                game.timerHandler,
                game.touchPointerController.touchContextMap,
                game.touchPointerController.trackpadContextMap,
                game.touchPointerController.lastButtonState,
                game.touchPointerController.isDragging,
                nativeMultiTouchActive,
                game.virtualController,
                game.controllerHandler,
                sendReleasePackets);
        game.touchPointerController.resetTransientDragAndGestureState();
        game.keyboardInputController.resetModifiersAndSpecialCombo();
    }

    private void stopStandaloneDecoder() {
        if (standaloneDecoderStopped) return;
        standaloneDecoderStopped = true;
        // The VSP renderer has no NvConnection to join its output thread.
        // Releasing a live MediaCodec triggers recovery against the old surface.
        game.decoderRenderer.stop();
        game.decoderRenderer.cleanup();
        if (game.audioRenderer != null) {
            game.audioRenderer.stop();
            game.audioRenderer.cleanup();
        }
    }

    void teardownStreamSession(boolean finishActivity) {
        Dialog.closeDialogs(game);
        game.lifecycleHelper.clearPendingBackgroundFailure();
        game.lifecycleHelper.stopNetworkHandoverCoordinator();
        game.lifecycleHelper.stopKeepAliveServiceIfNeeded();
        if (game.timerHandler != null) {
            game.timerHandler.removeCallbacks(game.overlaySidebarHelper.getApplyPerfHudRunnable());
        }
        game.keyboardInputController.clearImeMirror();
        game.lifecycleHelper.releaseAllWifiLocks();
        if (game.sessionTornDown) {
            if (finishActivity && !game.isFinishing()) {
                game.finish();
            }
            return;
        }
        boolean abruptFailureAlreadyReported = game.displayedFailureDialog && !game.explicitExitRequested;
        drainAllActiveInputs(game.connected);
        game.sessionTornDown = true;
        game.immersion.close();
        game.overlaySidebarHelper.hideStreamRecoveryBanner();
        game.overlaySidebarHelper.networkDebug.stop();
        game.overlaySidebarHelper.hideQualityHint();
        game.cursorRenderer.close();
        game.clipboardSyncHelper.close();
        game.displayTransition.clear();
        game.displayScale.close();
        game.touchPointerController.refreshVirtualMouse();
        if (game.vibeSessionCoordinator != null) {
            if (abruptFailureAlreadyReported) {
                game.vibeSessionCoordinator.onWindowFocusLostOrBackground();
            } else {
                game.vibeSessionCoordinator.close();
            }
        }

        if (game.virtualController != null) {
            game.virtualController.hide();
        }
        if (game.keyBoardController != null) {
            game.keyBoardController.hide();
        }
        if (game.keyBoardLayoutController != null) {
            game.keyBoardLayoutController.hide();
        }

        if (game.conn != null && game.decoderRenderer != null) {
            game.lifecycleHelper.recordTeardownLatencyAndPerfStats();
        } else if (game.decoderRenderer != null) {
            stopStandaloneDecoder();
        }
        if (finishActivity && !game.isFinishing()) {
            game.finish();
        }
    }

    void handleConnectionStatusUpdate(int connectionStatus) {
        game.runOnUiThread(() -> {
            if (game.prefConfig == null || game.prefConfig.disableWarnings) {
                return;
            }
            if (connectionStatus == MoonBridge.CONN_STATUS_POOR) {
                game.notificationOverlayView.setText(game.getResources().getString(
                        game.prefConfig.bitrate > 5000
                                ? R.string.slow_connection_msg
                                : R.string.poor_connection_msg));
                game.requestedNotificationOverlayVisibility = View.VISIBLE;
            } else if (connectionStatus == MoonBridge.CONN_STATUS_OKAY) {
                game.requestedNotificationOverlayVisibility = View.GONE;
            }
            if (!game.isHidingOverlays) {
                game.notificationOverlayView.setVisibility(game.requestedNotificationOverlayVisibility);
            }
        });
    }

    void toggleZoomMode() {
        game.isPanZoomMode = !game.isPanZoomMode;
        Toast.makeText(game, game.getString(game.isPanZoomMode
                ? R.string.pan_zoom_mode_enabled
                : R.string.pan_zoom_mode_disabled), Toast.LENGTH_SHORT).show();
        game.overlaySidebarHelper.updateZoomButtonAppearance();
        if (ExternalDisplayControlActivity.instance != null) {
            ExternalDisplayControlActivity.instance.toggleZoomMode(false);
        }
    }

    void toggleLocalMouseCursor() {
        if (game.cursorRenderer.toggleIfAvailable()) return;
        if (game.isSidebarMenuOpen()) {
            game.cursorVisible = !game.cursorVisible;
            game.overlaySidebarHelper.wasInputGrabbedBeforeSidebar = true;
            if (game.vibeSessionCoordinator != null) {
                game.vibeSessionCoordinator.setLocalCursorOverlayEnabled(game.cursorVisible);
            }
            return;
        }
        game.touchPointerController.toggleMouseLocalCursor();
        if (game.vibeSessionCoordinator != null) {
            game.vibeSessionCoordinator.setLocalCursorOverlayEnabled(game.cursorVisible);
        }
    }

    void showQuitConfirmDialog() {
        Context context = (game.isOnExternalDisplay() && ExternalDisplayControlActivity.instance != null)
                ? ExternalDisplayControlActivity.instance
                : game;
        com.limelight.utils.VibeDialogs.builder(context)
                .setTitle(R.string.game_dialog_title_quit_confirm)
                .setMessage(R.string.game_dialog_message_quit_confirm)
                .setPositiveButton(game.getString(R.string.yes), (dialog, which) -> {
                    game.quitOnStop = true;
                    game.explicitExitRequested = true;
                    dialog.dismiss();
                    teardownStreamSession(true);
                })
                .setNegativeButton(game.getString(R.string.no), (dialog, which) -> dialog.dismiss())
                .create()
                .show();
    }

    void applyVideoScaleMode(PreferenceConfiguration.ScaleMode mode) {
        if (mode == null || game.prefConfig == null || game.prefConfig.renderMode != 0) {
            return;
        }
        game.prefConfig.videoScaleMode = mode;
        if (game.streamContainer != null) {
            if (mode == PreferenceConfiguration.ScaleMode.STRETCH
                    || game.displayHeight <= 0 || game.displayWidth <= 0) {
                game.streamContainer.setFillDisplay(false);
                game.streamContainer.setDesiredAspectRatio(0.0);
            } else {
                game.streamContainer.setFillDisplay(mode == PreferenceConfiguration.ScaleMode.FILL);
                game.streamContainer.setDesiredAspectRatio(
                        (double) game.displayWidth / (double) game.displayHeight);
            }
        }
        game.updatePipAutoEnter();
    }

    PreferenceConfiguration.ScaleMode cycleVideoScaleMode() {
        if (game.prefConfig == null) {
            return PreferenceConfiguration.ScaleMode.FIT;
        }
        PreferenceConfiguration.ScaleMode current = game.prefConfig.videoScaleMode;
        PreferenceConfiguration.ScaleMode next = (current == PreferenceConfiguration.ScaleMode.FIT)
                ? PreferenceConfiguration.ScaleMode.FILL
                : (current == PreferenceConfiguration.ScaleMode.FILL
                ? PreferenceConfiguration.ScaleMode.STRETCH
                : PreferenceConfiguration.ScaleMode.FIT);
        applyVideoScaleMode(next);
        DeviceStreamSettings.saveScaleMode(game, next);
        return next;
    }

    boolean toggleKeepStreamInBackground() {
        if (game.prefConfig == null) {
            return false;
        }
        boolean next = !game.prefConfig.keepStreamInBackground;
        game.prefConfig.keepStreamInBackground = next;
        ProfilesManager.getInstance().writeScopedBoolean(
                game, StreamPrefContract.KEY_KEEP_STREAM_IN_BACKGROUND, next);
        if (next && Build.VERSION.SDK_INT >= 33
                && game.checkSelfPermission("android.permission.POST_NOTIFICATIONS")
                != PackageManager.PERMISSION_GRANTED) {
            game.requestPermissions(new String[]{"android.permission.POST_NOTIFICATIONS"}, 3102);
        }
        game.lifecycleHelper.syncKeepAliveService();
        return next;
    }

    void handleRequestPermissionsResult(int requestCode, @NonNull int[] grantResults) {
        if (requestCode == com.limelight.vibe.VibeSessionCoordinator.REQ_RECORD_AUDIO_PERMISSION
                && game.vibeSessionCoordinator != null) {
            boolean granted = grantResults.length > 0 && grantResults[0] == PackageManager.PERMISSION_GRANTED;
            if (game.vibeSessionCoordinator.onRecordAudioPermissionResult(granted, !game.isOnExternalDisplay())
                    && game.gameMenuCallbacks != null) {
                game.gameMenuCallbacks.refreshStateIfOpen();
            }
        }
    }

    String formatStreamDisplayTitle() {
        if (game.pcName != null && !game.pcName.isEmpty()
                && game.appName != null && !game.appName.isEmpty()) {
            return game.pcName + " · " + game.appName;
        }
        if (game.pcName != null && !game.pcName.isEmpty()) {
            return game.pcName;
        }
        return game.appName != null ? game.appName : "Remote PC";
    }

    static boolean hasLiveStreamSession() {
        Game active = Game.getActiveSession();
        return StreamResume.ownsSession(active) && (active.connecting || active.connected);
    }

    static boolean isLiveSessionMatching(String targetPcUuid, int targetAppId) {
        Game active = Game.getActiveSession();
        if (!StreamResume.ownsSession(active) || (!active.connecting && !active.connected)) {
            return false;
        }
        boolean sameHost = targetPcUuid != null && targetPcUuid.equals(active.pcUuid);
        return sameHost && (targetAppId == 0 || targetAppId == active.appId);
    }

    static Boolean toggleAudioMutedFromNotification() {
        Game active = Game.getActiveSession();
        if (!StreamResume.ownsSession(active) || (!active.connecting && !active.connected)) {
            return null;
        }
        if (active.audioRenderer == null) {
            return Boolean.FALSE;
        }
        boolean next = !active.audioRenderer.isMuted();
        active.audioRenderer.setMuted(next);
        active.runOnUiThread(() -> {
            if (active.gameMenuCallbacks != null) {
                active.gameMenuCallbacks.refreshStateIfOpen();
            }
            if (ExternalDisplayControlActivity.instance != null) {
                ExternalDisplayControlActivity.instance.refreshGameMenuIfOpen();
            }
        });
        return next;
    }
}
