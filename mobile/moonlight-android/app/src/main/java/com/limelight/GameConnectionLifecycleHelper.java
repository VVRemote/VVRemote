package com.limelight;

import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.net.wifi.WifiManager;
import android.os.Build;
import android.view.Surface;
import android.view.WindowManager;
import android.widget.Toast;

import com.limelight.binding.input.driver.UsbDriverService;
import com.limelight.easytier.EasyTierController;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.preferences.StreamPrefContract;
import com.limelight.utils.Dialog;
import com.limelight.utils.PerformanceDataTracker;
import com.limelight.utils.ServerHelper;
import com.limelight.utils.ShortcutHelper;
import com.limelight.utils.UiHelper;
import com.limelight.vibe.NetworkHandoverCoordinator;
import com.limelight.vibe.VibeNetworkPolicy;

/**
 * Streaming session connection lifecycle, Wi-Fi locks, foreground keep-alive service,
 * {@code 80 ms} debounced {@link NetworkHandoverCoordinator} path migration, and zero-ANR
 * LAN/EasyTier failure handling extracted from {@link Game}.
 */
final class GameConnectionLifecycleHelper {

    private final Game game;
    private WifiManager.WifiLock highPerfWifiLock;
    private WifiManager.WifiLock lowLatencyWifiLock;
    private NetworkHandoverCoordinator networkHandoverCoordinator;
    private boolean keepAliveServiceStarted = false;

    final Runnable finishSecondScreenRunnable;

    GameConnectionLifecycleHelper(Game game) {
        this.game = game;
        this.finishSecondScreenRunnable = game::finish;
    }

    @SuppressWarnings("deprecation")
    void createAndAcquireWifiLocks() {
        WifiManager wifiMgr =
                (WifiManager) game.getApplicationContext().getSystemService(Context.WIFI_SERVICE);
        if (wifiMgr == null) {
            return;
        }
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            try {
                highPerfWifiLock = wifiMgr.createWifiLock(
                        WifiManager.WIFI_MODE_FULL_HIGH_PERF, "VV Remote High Perf Lock");
                highPerfWifiLock.setReferenceCounted(false);
                highPerfWifiLock.acquire();
            } catch (Throwable ignored) {
            }
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            try {
                lowLatencyWifiLock = wifiMgr.createWifiLock(
                        WifiManager.WIFI_MODE_FULL_LOW_LATENCY, "VV Remote Low Latency Lock");
                lowLatencyWifiLock.setReferenceCounted(false);
                lowLatencyWifiLock.acquire();
            } catch (Throwable ignored) {
            }
        }
    }

    void acquireForegroundWifiLocks() {
        if (game.explicitExitRequested || game.isFinishing()) {
            return;
        }
        if (highPerfWifiLock != null && !highPerfWifiLock.isHeld()) {
            try {
                highPerfWifiLock.acquire();
            } catch (Throwable ignored) {
            }
        }
        if (lowLatencyWifiLock != null && !lowLatencyWifiLock.isHeld()) {
            try {
                lowLatencyWifiLock.acquire();
            } catch (Throwable ignored) {
            }
        }
    }

    void releaseLowLatencyWifiLockOnly() {
        if (lowLatencyWifiLock != null && lowLatencyWifiLock.isHeld()) {
            try {
                lowLatencyWifiLock.release();
            } catch (Throwable ignored) {
            }
        }
    }

    void releaseAllWifiLocks() {
        releaseLowLatencyWifiLockOnly();
        if (highPerfWifiLock != null && highPerfWifiLock.isHeld()) {
            try {
                highPerfWifiLock.release();
            } catch (Throwable ignored) {
            }
        }
    }

    void startNetworkHandoverCoordinator() {
        stopNetworkHandoverCoordinator();
        networkHandoverCoordinator = new NetworkHandoverCoordinator(
                game.getApplicationContext(),
                () -> game.vibeSessionCoordinator != null
                        ? game.vibeSessionCoordinator.getActiveVspClientHandle()
                        : 0L,
                () -> {
                    if (game.vibeSessionCoordinator != null) {
                        if (game.vibeSessionCoordinator.isClosed()) {
                            return "";
                        }
                        String ep = game.vibeSessionCoordinator.resolveEndpointForHandover();
                        if (!ep.isEmpty()) {
                            return ep;
                        }
                    }
                    return VibeNetworkPolicy.resolveVspQuicEndpoint(game.host, game.port, null);
                },
                () -> {
                    if (game.connected && !game.streamBackgrounded) {
                        try {
                            long handle = game.vibeSessionCoordinator == null ? 0L
                                    : game.vibeSessionCoordinator.getActiveVspClientHandle();
                            if (game.conn == null && handle > 0L) {
                                com.limelight.vibe.VibeQuicNativeBridge.nativeRequestVideoRepair(handle);
                                game.runOnUiThread(() -> {
                                    game.bootstrapHelper.syncActiveRouteProfileIfNeeded();
                                    if (game.gameMenuCallbacks != null) game.gameMenuCallbacks.refreshStateIfOpen();
                                });
                            } else if (game.conn != null) MoonBridge.requestIdrFrame();
                        } catch (Throwable ignored) {
                        }
                    }
                }, game.vibeSessionCoordinator);
        networkHandoverCoordinator.start();
        if (game.conn == null && game.timerHandler != null) game.timerHandler.postDelayed(routeSync, 900L);
    }

    // Native P2P can change after startup without an Android network callback.
    // Reading the local route sends no traffic. Pauses completely while backgrounded.
    private final Runnable routeSync = new Runnable() {
        @Override public void run() {
            if (networkHandoverCoordinator == null || game.timerHandler == null || game.sessionTornDown
                    || game.isFinishing() || game.conn != null || game.streamBackgrounded) return;
            if (game.connected && game.vibeSessionCoordinator != null) {
                game.overlaySidebarHelper.networkDebug.poll(game.vibeSessionCoordinator);
                if (!game.relayConsent.poll(game.vibeSessionCoordinator.getActiveVspClientHandle()))
                    game.bootstrapHelper.syncActiveRouteProfileIfNeeded();
            }
            game.timerHandler.postDelayed(this, 1000L);
        }
    };

    void resumeRouteSyncIfNeeded() {
        if (networkHandoverCoordinator != null && game.conn == null && game.timerHandler != null
                && !game.sessionTornDown && !game.isFinishing() && !game.streamBackgrounded) {
            game.timerHandler.removeCallbacks(routeSync);
            game.timerHandler.postDelayed(routeSync, 150L);
        }
    }

    void stopNetworkHandoverCoordinator() {
        if (game.timerHandler != null) game.timerHandler.removeCallbacks(routeSync);
        if (networkHandoverCoordinator != null) {
            networkHandoverCoordinator.stop();
            networkHandoverCoordinator = null;
        }
    }

    void stopKeepAliveServiceIfNeeded() {
        if (keepAliveServiceStarted) {
            keepAliveServiceStarted = false;
            StreamKeepAliveService.stop(game);
        }
    }

    void syncKeepAliveService() {
        if (game.prefConfig != null && game.prefConfig.keepStreamInBackground
                && !game.explicitExitRequested && !game.isFinishing()
                && (game.connecting || game.connected)) {
            if (StreamKeepAliveService.startOrUpdate(
                    game, game.getStreamDisplayTitle(), game.isAudioMuted())) {
                keepAliveServiceStarted = true;
            }
        } else {
            stopKeepAliveServiceIfNeeded();
        }
    }

    void stopConnectionAsync() {
        game.relayConsent.reset();
        stopKeepAliveServiceIfNeeded();
        if (game.connecting || game.connected) {
            game.connecting = false;
            game.connected = false;
            game.updatePipAutoEnter();
            if (game.controllerHandler != null) {
                game.controllerHandler.stop();
            }
            UiHelper.notifyStreamEnded(game);

            new Thread("VVRemote-ConnStop") {
                @Override
                public void run() {
                    if (game.conn != null) {
                        game.conn.stop();
                    }
                    if (game.httpConn != null && game.quitOnStop) {
                        try {
                            sleep(1000);
                            game.httpConn.quitApp();
                            game.runOnUiThread(() -> Toast.makeText(
                                    game,
                                    game.getResources().getString(R.string.applist_quit_success) + " " + game.appName,
                                    Toast.LENGTH_LONG).show());
                        } catch (Exception e) {
                            game.runOnUiThread(() -> Toast.makeText(
                                    game, e.getMessage(), Toast.LENGTH_LONG).show());
                        }
                    }
                }
            }.start();
        }
    }

    private boolean isEasyTierTargetHost() {
        try {
            return EasyTierController.getInstance(game).isActiveManagedTunnelHost(game.host);
        } catch (Throwable ignored) {
            return false;
        }
    }

    boolean handleStageFailed(final String stage, final int portFlags, final int errorCode) {
        final int portTestResult = ServerHelper.runPortConnectivityTestIfPublicWan(
                game, game.host, isEasyTierTargetHost(), portFlags);

        if (errorCode == 0 && portFlags != 0
                && (portTestResult == MoonBridge.ML_TEST_RESULT_INCONCLUSIVE || portTestResult == 0)) {
            game.runOnUiThread(() -> {
                if (game.connectionProgress != null) {
                    game.connectionProgress.setMessage(game.getResources().getString(R.string.unlocking_or_starting));
                }
            });
            return true;
        }

        stopNetworkHandoverCoordinator();
        releaseAllWifiLocks();
        if (game.vibeSessionCoordinator != null) {
            game.vibeSessionCoordinator.onAbruptTransportDrop();
        }

        game.runOnUiThread(() -> {
            if (game.connectionProgress != null) {
                game.connectionProgress.dismiss();
                game.connectionProgress = null;
            }
            game.connecting = false;
            if (!game.displayedFailureDialog) {
                game.displayedFailureDialog = true;
                LimeLog.severe(stage + " failed: " + errorCode);

                Surface currentSurface = game.streamContainer.getSurface();
                if (stage.contains("video") && currentSurface != null && currentSurface.isValid()) {
                    Toast.makeText(game, game.getResources().getText(R.string.video_decoder_init_failed),
                            Toast.LENGTH_LONG).show();
                }

                String dialogText = game.getResources().getString(R.string.conn_error_msg)
                        + " " + stage + " (error " + errorCode + ")";
                if (errorCode == 403) {
                    dialogText += "\n\n" + game.getResources().getString(R.string.error_msg_permission_denied)
                            + " (" + game.getResources().getString(R.string.permission_launch_app) + ")";
                } else if (errorCode == -408) {
                    dialogText += "\n\n" + game.getResources().getString(R.string.error_msg_timeout);
                }

                if (portFlags != 0) {
                    dialogText += "\n\n" + game.getResources().getString(R.string.check_ports_msg) + "\n"
                            + MoonBridge.stringifyPortFlags(portFlags, "\n");
                }
                if (portTestResult != MoonBridge.ML_TEST_RESULT_INCONCLUSIVE && portTestResult != 0) {
                    dialogText += "\n\n" + game.getResources().getString(R.string.nettest_text_blocked);
                }

                stopKeepAliveServiceIfNeeded();
                if (game.streamBackgrounded) {
                    Toast.makeText(game, dialogText, Toast.LENGTH_LONG).show();
                    game.finish();
                } else {
                    Dialog.displayDialog(
                            game, game.getResources().getString(R.string.conn_error_title), dialogText, true);
                    if (game.prefConfig != null && game.prefConfig.enableFullExDisplay) {
                        game.timerHandler.removeCallbacks(finishSecondScreenRunnable);
                        game.timerHandler.postDelayed(finishSecondScreenRunnable, 2000);
                    }
                }
            }
        });
        return false;
    }

    void handleConnectionTerminated(final int errorCode) {
        // A failed VSP launch also reports NO_VIDEO_TRAFFIC. No decoder was
        // started in that case, so do not diagnose it as a video timeout.
        boolean launchFailed = errorCode == MoonBridge.ML_ERROR_NO_VIDEO_TRAFFIC
                && game.conn == null && game.connecting && !game.connected
                && game.vibeSessionCoordinator != null
                && game.vibeSessionCoordinator.getActiveVspClientHandle() == 0L;
        handleConnectionTerminated(errorCode, launchFailed ? R.string.vibe_launch_failed : 0);
    }

    void handleStandaloneStartFailure(int message) {
        handleConnectionTerminated(MoonBridge.ML_ERROR_UNEXPECTED_EARLY_TERMINATION, message);
    }

    private void handleConnectionTerminated(final int errorCode, final int startupMessage) {
        stopNetworkHandoverCoordinator();
        releaseAllWifiLocks();
        stopKeepAliveServiceIfNeeded();
        if (game.vibeSessionCoordinator != null && !game.vibeSessionCoordinator.isClosed()) {
            if (errorCode == MoonBridge.ML_ERROR_GRACEFUL_TERMINATION || game.explicitExitRequested) {
                game.vibeSessionCoordinator.close();
            } else {
                game.vibeSessionCoordinator.onAbruptTransportDrop();
            }
        }

        final int portFlags = startupMessage != 0 || errorCode == MoonBridge.ML_ERROR_GRACEFUL_TERMINATION
                ? 0 : MoonBridge.getPortFlagsFromTerminationErrorCode(errorCode);
        final int portTestResult = portFlags == 0 ? MoonBridge.ML_TEST_RESULT_INCONCLUSIVE : ServerHelper.runPortConnectivityTestIfPublicWan(
                game, game.host, isEasyTierTargetHost(), portFlags);

        game.runOnUiThread(() -> {
            if (game.connectionProgress != null) {
                game.connectionProgress.dismiss();
                game.connectionProgress = null;
            }
            game.getWindow().clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
            if (game.controllerHandler != null) {
                game.controllerHandler.stop();
            }
            game.timerHandler.removeCallbacksAndMessages(null);
            game.setInputGrabState(false);

            if (!game.displayedFailureDialog) {
                game.displayedFailureDialog = true;
                LimeLog.severe("Connection terminated: " + errorCode);
                stopConnectionAsync();

                if (errorCode != MoonBridge.ML_ERROR_GRACEFUL_TERMINATION) {
                    String message;
                    if (startupMessage != 0) {
                        message = game.getString(startupMessage);
                    } else if (portTestResult != MoonBridge.ML_TEST_RESULT_INCONCLUSIVE && portTestResult != 0) {
                        message = game.getResources().getString(R.string.nettest_text_blocked);
                    } else {
                        switch (errorCode) {
                            case MoonBridge.ML_ERROR_NO_VIDEO_TRAFFIC:
                                message = game.getResources().getString(R.string.no_video_received_error);
                                break;
                            case MoonBridge.ML_ERROR_NO_VIDEO_FRAME:
                                message = game.getResources().getString(R.string.no_frame_received_error);
                                break;
                            case MoonBridge.ML_ERROR_UNEXPECTED_EARLY_TERMINATION:
                            case MoonBridge.ML_ERROR_PROTECTED_CONTENT:
                                message = game.getResources().getString(R.string.early_termination_error);
                                break;
                            case MoonBridge.ML_ERROR_FRAME_CONVERSION:
                                message = game.getResources().getString(R.string.frame_conversion_error);
                                break;
                            default:
                                String errorCodeString = (Math.abs(errorCode) > 1000)
                                        ? Integer.toHexString(errorCode)
                                        : Integer.toString(errorCode);
                                message = game.getResources().getString(R.string.conn_terminated_msg) + "\n\n"
                                        + game.getResources().getString(R.string.error_code_prefix) + " " + errorCodeString;
                                break;
                        }
                    }
                    if (portFlags != 0) {
                        message += "\n\n" + game.getResources().getString(R.string.check_ports_msg) + "\n"
                                + MoonBridge.stringifyPortFlags(portFlags, "\n");
                    }
                    if (game.streamBackgrounded) {
                        Toast.makeText(game, message, Toast.LENGTH_LONG).show();
                        game.finish();
                    } else {
                        int title = startupMessage == R.string.vibe_launch_failed
                                ? R.string.conn_error_title : R.string.conn_terminated_title;
                        Dialog.displayDialog(game, game.getString(title), message, true);
                    }
                } else {
                    game.finish();
                }
            }
        });
    }

    void handleConnectionStarted() {
        game.runOnUiThread(() -> {
            if (game.connectionProgress != null) {
                game.connectionProgress.dismiss();
                game.connectionProgress = null;
            }
            game.connected = true;
            game.connecting = false;
            if (game.vibeSessionCoordinator != null && Game.getActiveSession() == game)
                com.limelight.vibe.files.VibeFileTransferManager.watchCurrentStream();
            game.immersion.restore();
            game.clipboardSyncHelper.start();
            game.cursorRenderer.start();
            if (game.vibeSessionCoordinator != null) com.limelight.profiles.DeviceStreamSettings.capabilities(
                    game, game.pcUuid, game.vibeSessionCoordinator.videoPlan.current());
            game.displayTransition.begin();
            game.displayScale.refresh();
            if (game.conn == null && !game.isInputOnly) {
                game.touchPointerController.initMouseMode();
            } else {
                game.touchPointerController.refreshVirtualMouse();
            }
            startNetworkHandoverCoordinator();
            syncKeepAliveService();
            game.updatePipAutoEnter();

            UiHelper.notifyStreamConnected(game);
            game.overlaySidebarHelper.setupOverlayToggleButton();

            if (!game.streamBackgrounded && game.hasWindowFocus()) {
                game.timerHandler.postDelayed(() -> {
                    if (game.connected && !game.streamBackgrounded
                            && game.hasWindowFocus() && !game.isSidebarMenuOpen()) {
                        game.setInputGrabState(true);
                    }
                }, 500);
                game.getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
                game.handleFocusChange(true);
                game.hideSystemUi(50);
            }
        });

        if (game.prefConfig.usbDriver) {
            game.usbDriverServiceBinder.bind(
                    game, new Intent(game, UsbDriverService.class), Service.BIND_AUTO_CREATE);
        }

        ComputerDetails computer = new ComputerDetails();
        computer.name = game.pcName;
        computer.uuid = game.getIntent().getStringExtra(Game.EXTRA_PC_UUID);
        ShortcutHelper shortcutHelper = new ShortcutHelper(game);
        shortcutHelper.reportComputerShortcutUsed(computer);
        if (game.appName != null) {
            shortcutHelper.reportGameLaunched(computer, game.app);
        }
    }

    void recordTeardownLatencyAndPerfStats() {
        int videoFormat = game.decoderRenderer.getActiveVideoFormat();
        game.displayedFailureDialog = true;
        game.decoderRenderer.prepareForStop();
        stopConnectionAsync();

        String message = null;
        int averageEndToEndLat = game.decoderRenderer.getAverageEndToEndLatency();
        int averageDecoderLat = game.decoderRenderer.getAverageDecoderLatency();
        if (averageEndToEndLat > 0) {
            message = game.getResources().getString(R.string.conn_client_latency) + " " + averageEndToEndLat + " ms";
            if (averageDecoderLat > 0) {
                message += " (" + game.getResources().getString(R.string.conn_client_latency_hw)
                        + " " + averageDecoderLat + " ms)";
            }
        } else if (averageDecoderLat > 0) {
            message = game.getResources().getString(R.string.conn_hardware_latency) + " " + averageDecoderLat + " ms";
        }

        String codecLabel;
        if ((videoFormat & MoonBridge.VIDEO_FORMAT_MASK_H264) != 0) codecLabel = "H.264";
        else if ((videoFormat & MoonBridge.VIDEO_FORMAT_MASK_H265) != 0) codecLabel = "HEVC";
        else if ((videoFormat & MoonBridge.VIDEO_FORMAT_MASK_AV1) != 0) codecLabel = "AV1";
        else codecLabel = "UNKNOWN";
        String selectedVideoFormat = " [" + codecLabel
                + ((videoFormat & MoonBridge.VIDEO_FORMAT_MASK_10BIT) != 0 ? " HDR]" : "]");

        if (message != null && game.prefConfig.enableLatencyToast) {
            Toast.makeText(game, message + selectedVideoFormat, Toast.LENGTH_LONG).show();
        }
        if (!game.reportedCrash && game.tombstonePrefs != null
                && game.tombstonePrefs.getInt(StreamPrefContract.KEY_TOMBSTONE_CRASH_COUNT, 0) != 0) {
            game.tombstonePrefs.edit()
                    .putInt(StreamPrefContract.KEY_TOMBSTONE_CRASH_COUNT, 0)
                    .putInt(StreamPrefContract.KEY_TOMBSTONE_LAST_NOTIFIED, 0)
                    .apply();
        }
        if (game.prefConfig.enablePerfLogging && game.decoderRenderer.performanceWasTracked()) {
            new PerformanceDataTracker().savePerformanceStatistics(
                    game.getBaseContext(),
                    Build.MODEL,
                    String.valueOf(Build.VERSION.SDK_INT),
                    BuildConfig.VERSION_NAME,
                    selectedVideoFormat,
                    game.decoderRenderer.getMinDecoderLatency(),
                    game.decoderRenderer.getMinDecoderLatencyFullLog(),
                    String.valueOf(game.prefConfig.bitrate / 1000),
                    game.displayWidth + "x" + game.displayHeight,
                    game.prefConfig.fps + " hz",
                    game.decoderRenderer.getAverageDecoderLatency() + " ms",
                    PreferenceConfiguration.getSelectedFramePacingName(game.getBaseContext()),
                    Game.formatCurrentTime(System.currentTimeMillis()));
        }
    }
}
