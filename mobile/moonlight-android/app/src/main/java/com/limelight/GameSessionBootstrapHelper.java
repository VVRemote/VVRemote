package com.limelight;

import static com.limelight.StartExternalDisplayControlReceiver.requestFocusToExternalDisplayControl;

import android.annotation.SuppressLint;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.pm.ActivityInfo;
import android.content.res.Configuration;
import android.hardware.display.DisplayManager;
import android.hardware.input.InputManager;
import android.media.AudioManager;
import android.net.ConnectivityManager;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.view.Display;
import android.view.Gravity;
import android.view.InputDevice;
import android.view.Surface;
import android.view.SurfaceView;
import android.view.View;
import android.view.ViewGroup;
import android.view.Window;
import android.view.WindowManager;
import android.widget.FrameLayout;
import android.widget.Toast;

import androidx.activity.OnBackPressedCallback;

import com.limelight.binding.PlatformBinding;
import com.limelight.binding.audio.AndroidAudioRenderer;
import com.limelight.binding.input.ControllerHandler;
import com.limelight.binding.input.KeyboardTranslator;
import com.limelight.binding.input.capture.InputCaptureManager;
import com.limelight.binding.video.MediaCodecDecoderRenderer;
import com.limelight.binding.video.MediaCodecHelper;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.StreamConfiguration;
import com.limelight.nvstream.StreamPortProfile;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.http.NvHTTP;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.GlPreferences;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.preferences.StreamPrefContract;
import com.limelight.ui.sidebar.FloatingBallController;
import com.limelight.utils.PanZoomHandler;
import com.limelight.utils.VibeProgressDialog;
import com.limelight.utils.UiHelper;
import com.limelight.vibe.VibeEd25519IdentityManager;
import com.limelight.vibe.VibeNetworkPolicy;
import com.limelight.vibe.VibeQuicNativeBridge;
import com.limelight.vibe.VibeSessionCoordinator;
import com.limelight.vibe.VibeStreamProfile;
import com.limelight.vibe.VspStreamRoute;

import java.io.ByteArrayInputStream;
import java.security.cert.CertificateFactory;
import java.security.cert.X509Certificate;
import java.util.Objects;
import java.util.function.Consumer;

/**
 * Window, display/HDR, view hierarchy, decoder capability, {@link StreamConfiguration},
 * input controller, and VSP/1 v1.2 session bootstrap helper extracted from {@link Game#onCreate}.
 */
final class GameSessionBootstrapHelper {

    private final Game game;
    boolean changingProfile;
    private final RouteProfileSync routeSync = new RouteProfileSync();
    java.util.function.Supplier<MediaCodecDecoderRenderer> decoderFactory;

    GameSessionBootstrapHelper(Game game) {
        this.game = game;
    }

    /**
     * Initializes the {@link Game} activity state and view pipeline.
     *
     * @return {@code true} when ready to bind the surface-available connection launcher;
     *         {@code false} if setup aborted early (invalid app ID or missing H.264 decoder).
     */
    @SuppressLint({"MissingInflatedId", "ClickableViewAccessibility", "deprecation"})
    boolean initializeActivity() {
        Game.setActiveSession(game);
        game.timerHandler = new Handler(Looper.getMainLooper());
        UiHelper.setLocale(game);
        game.requestWindowFeature(Window.FEATURE_NO_TITLE);

        game.prefConfig = PreferenceConfiguration.readPreferences(game);
        game.tombstonePrefs = game.getSharedPreferences(StreamPrefContract.PREFS_DECODER_TOMBSTONE, 0);
        PreferenceConfiguration prefConfig = game.prefConfig;

        game.getWindow().addFlags(WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN);
        game.setVolumeControlStream(AudioManager.STREAM_MUSIC);
        game.setContentView(R.layout.activity_game);
        game.immersion.install(game.findViewById(R.id.backgroundTouchView));

        game.clipboardManager = (ClipboardManager) game.getSystemService(Context.CLIPBOARD_SERVICE);
        game.connectionProgress = VibeProgressDialog.show(
                game, game.getString(R.string.conn_establishing_title),
                game.getString(R.string.conn_establishing_msg), true);
        if (StreamImmersion.fullscreen(game))
            game.connectionProgress.useImmersiveWindow(game.immersion::restore);

        Display currentDisplay = resolveTargetDisplay();
        game.onExternelDisplay = currentDisplay.getDisplayId() != Display.DEFAULT_DISPLAY;
        boolean shouldInvertDecoderResolution = configureDisplayGeometryAndCutout(currentDisplay);

        game.cursorVisible = prefConfig.enableMouseLocalCursor;
        configureStreamViewsAndCapture();

        ConnectivityManager connMgr =
                (ConnectivityManager) game.getSystemService(Context.CONNECTIVITY_SERVICE);
        boolean isMetered = connMgr != null && connMgr.isActiveNetworkMetered();
        if (isMetered) {
            game.displayTransientMessage(game.getResources().getString(R.string.conn_metered));
        }
        game.lifecycleHelper.createAndAcquireWifiLocks();

        boolean appSupportsHdr = populateIntentFieldsAndHttpConn();
        if (game.appId == StreamConfiguration.INVALID_APP_ID || PairingRecovery.returnToDevices(game)) {
            game.finish();
            return false;
        }

        GlPreferences glPrefs = GlPreferences.readPreferences(game);
        MediaCodecHelper.initialize(game, glPrefs.glRenderer);

        boolean willStreamHdr = resolveDisplayHdrSupport(currentDisplay);
        configureInitialPerfOverlay();

        decoderFactory = () -> new MediaCodecDecoderRenderer(
                game,
                prefConfig,
                e -> {
                    game.tombstonePrefs.edit().putInt(
                            StreamPrefContract.KEY_TOMBSTONE_CRASH_COUNT, game.tombstonePrefs.getInt(StreamPrefContract.KEY_TOMBSTONE_CRASH_COUNT, 0) + 1).commit();
                    game.reportedCrash = true;
                },
                game.tombstonePrefs.getInt(StreamPrefContract.KEY_TOMBSTONE_CRASH_COUNT, 0),
                isMetered,
                willStreamHdr,
                shouldInvertDecoderResolution,
                glPrefs.glRenderer,
                game);
        game.decoderRenderer = decoderFactory.get();

        if (!game.decoderRenderer.isAvcSupported()) {
            game.decoderRenderer.cleanup();
            if (game.connectionProgress != null) {
                game.connectionProgress.dismiss();
                game.connectionProgress = null;
            }
            StreamErrorFormatter.FormattedError failure = StreamErrorFormatter.formatNonRecoverableError(
                    game, R.string.conn_error_title, R.string.vv_no_h264, "decoder=avc_unsupported");
            game.lifecycleHelper.releaseAllWifiLocks();
            game.lifecycleHelper.showRecoveryDialog(failure);
            return false;
        }

        configureDecoderLowLatencyAndCheckCodecs(willStreamHdr, isMetered, currentDisplay, appSupportsHdr);
        configureMenusAndVspOverlay(currentDisplay);
        configureSurfaceFixedGeometry();
        return true;
    }

    @SuppressWarnings("deprecation")
    private Display resolveTargetDisplay() {
        Display currentDisplay = null;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            int displayId = game.getIntent().getIntExtra(Game.EXTRA_DISPLAY_ID, Display.DEFAULT_DISPLAY);
            DisplayManager dm = game.getSystemService(DisplayManager.class);
            if (dm != null) {
                currentDisplay = dm.getDisplay(displayId);
            }
        }
        return currentDisplay != null ? currentDisplay : game.getWindowManager().getDefaultDisplay();
    }

    private boolean configureDisplayGeometryAndCutout(Display currentDisplay) {
        PreferenceConfiguration prefConfig = game.prefConfig;
        boolean shouldInvertDecoderResolution = false;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M
                && game.onExternelDisplay && prefConfig.renderMode == 0) {
            Display.Mode currentMode = currentDisplay.getMode();
            game.displayWidth = currentMode.getPhysicalWidth();
            game.displayHeight = currentMode.getPhysicalHeight();
            prefConfig.width = game.displayWidth;
            prefConfig.height = game.displayHeight;
            prefConfig.fps = currentMode.getRefreshRate();
            prefConfig.videoScaleMode = PreferenceConfiguration.ScaleMode.STRETCH;
            prefConfig.enablePip = false;
            game.currentOrientation = Configuration.ORIENTATION_LANDSCAPE;
            game.setRequestedOrientation(ActivityInfo.SCREEN_ORIENTATION_USER_LANDSCAPE);
        } else {
            if (prefConfig.renderMode != 0) {
                prefConfig.videoScaleMode = PreferenceConfiguration.ScaleMode.STRETCH;
            }
            game.currentOrientation = prefConfig.autoOrientation
                    ? game.getResources().getConfiguration().orientation
                    : Configuration.ORIENTATION_LANDSCAPE;
            boolean portraitMode = game.currentOrientation == Configuration.ORIENTATION_PORTRAIT;
            shouldInvertDecoderResolution = portraitMode && prefConfig.autoInvertVideoResolution;
            game.displayWidth = shouldInvertDecoderResolution ? prefConfig.height : prefConfig.width;
            game.displayHeight = shouldInvertDecoderResolution ? prefConfig.width : prefConfig.height;
            game.displayModeHelper.setPreferredOrientationForActivity();
        }

        if (prefConfig.videoScaleMode == PreferenceConfiguration.ScaleMode.STRETCH
                || game.displayModeHelper.shouldIgnoreInsetsForResolution(game.displayWidth, game.displayHeight)) {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                game.getWindow().getAttributes().layoutInDisplayCutoutMode =
                        WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS;
            } else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                game.getWindow().getAttributes().layoutInDisplayCutoutMode =
                        WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES;
            }
        }
        return shouldInvertDecoderResolution;
    }

    @SuppressLint("ClickableViewAccessibility")
    private void configureStreamViewsAndCapture() {
        PreferenceConfiguration prefConfig = game.prefConfig;
        game.streamContainer = game.findViewById(R.id.streamContainer);
        game.streamContainer.init(game, prefConfig);
        game.streamContainer.setOnGenericMotionListener(game);
        game.streamContainer.setOnKeyListener(game);
        game.streamContainer.setInputCallbacks(game);
        game.streamContainer.setCommitTextEnabled(prefConfig.enableCommitText);
        game.rootView = game.streamContainer.getParent();

        if (prefConfig.alignDisplayTopCenter) {
            FrameLayout.LayoutParams params =
                    (FrameLayout.LayoutParams) game.streamContainer.getLayoutParams();
            params.gravity = Gravity.CENTER_HORIZONTAL | Gravity.TOP;
        }

        View backgroundTouchView = game.findViewById(R.id.backgroundTouchView);
        backgroundTouchView.setOnTouchListener(game);

        game.panZoomHandler = new PanZoomHandler(
                game.getApplicationContext(), game,
                game.streamContainer.getSurfaceView(), game.streamContainer, prefConfig);
        if (prefConfig.zoomScale != 1f || prefConfig.panOffsetX != 0f || prefConfig.panOffsetY != 0f) {
            game.streamContainer.post(() -> game.panZoomHandler.setInitialZoomAndPan(
                    prefConfig.zoomScale, prefConfig.panOffsetX, prefConfig.panOffsetY));
        }

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            int unbufferedClasses = InputDevice.SOURCE_CLASS_BUTTON
                    | InputDevice.SOURCE_CLASS_JOYSTICK
                    | InputDevice.SOURCE_CLASS_POINTER
                    | InputDevice.SOURCE_CLASS_POSITION
                    | InputDevice.SOURCE_CLASS_TRACKBALL;
            game.streamContainer.requestUnbufferedDispatch(unbufferedClasses);
            backgroundTouchView.requestUnbufferedDispatch(unbufferedClasses);
        }

        game.notificationOverlayView = game.findViewById(R.id.notificationOverlay);
        game.performanceOverlayView = game.findViewById(R.id.performanceOverlay);
        game.performanceOverlayLite = game.findViewById(R.id.performanceOverlayLite);
        game.performanceOverlayBig = game.findViewById(R.id.performanceOverlayBig);
        game.inputCaptureProvider = InputCaptureManager.getInputCaptureProvider(game, game);

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            game.streamContainer.setOnCapturedPointerListener(game::handleMotionEvent);
        }
    }

    private boolean populateIntentFieldsAndHttpConn() {
        game.appName = game.getIntent().getStringExtra(Game.EXTRA_APP_NAME);
        game.pcName = game.getIntent().getStringExtra(Game.EXTRA_PC_NAME);
        game.pcUuid = game.getIntent().getStringExtra(Game.EXTRA_PC_UUID);
        game.host = game.getIntent().getStringExtra(Game.EXTRA_HOST);
        game.port = game.getIntent().getIntExtra(Game.EXTRA_PORT, NvHTTP.DEFAULT_HTTP_PORT);
        game.httpsPort = game.getIntent().getIntExtra(Game.EXTRA_HTTPS_PORT, 0);
        game.appUUID = game.getIntent().getStringExtra(Game.EXTRA_APP_UUID);
        game.appId = game.getIntent().getIntExtra(Game.EXTRA_APP_ID, StreamConfiguration.INVALID_APP_ID);
        game.uniqueId = game.getIntent().getStringExtra(Game.EXTRA_UNIQUEID);
        game.vDisplay = game.getIntent().getBooleanExtra(Game.EXTRA_VDISPLAY, false);
        game.serverCommands = game.getIntent().getStringArrayListExtra(Game.EXTRA_SERVER_COMMANDS);
        boolean appSupportsHdr = game.getIntent().getBooleanExtra(Game.EXTRA_APP_HDR, false);
        byte[] derCertData = game.getIntent().getByteArrayExtra(Game.EXTRA_SERVER_CERT);

        game.app = new NvApp(
                game.appName != null ? game.appName : "app", game.appUUID, game.appId, appSupportsHdr);
        try {
            if (derCertData != null) {
                game.serverCert = (X509Certificate) CertificateFactory.getInstance("X.509")
                        .generateCertificate(new ByteArrayInputStream(derCertData));
                game.httpConn = new NvHTTP(
                        new ComputerDetails.AddressTuple(game.host, game.port),
                        game.httpsPort, game.uniqueId, game.serverCert,
                        PlatformBinding.getCryptoProvider(game));
            }
        } catch (Exception ignored) {
        }
        return appSupportsHdr;
    }

    private void configureDecoderLowLatencyAndCheckCodecs(
            boolean willStreamHdr,
            boolean isMetered,
            Display currentDisplay,
            boolean ignoredAppSupportsHdr
    ) {
        PreferenceConfiguration prefConfig = game.prefConfig;
        MediaCodecDecoderRenderer decoderRenderer = game.decoderRenderer;

        if (willStreamHdr && !decoderRenderer.isHevcMain10Hdr10Supported()
                && !decoderRenderer.isAv1Main10Supported()) {
            willStreamHdr = false;
            Toast.makeText(game, game.getString(R.string.vv_no_hdr_decoder), Toast.LENGTH_LONG).show();
        }
        if (prefConfig.videoFormat == PreferenceConfiguration.FormatOption.FORCE_HEVC
                && !decoderRenderer.isHevcSupported()) {
            Toast.makeText(game, game.getString(R.string.vv_no_hevc), Toast.LENGTH_LONG).show();
        }
        if (prefConfig.videoFormat == PreferenceConfiguration.FormatOption.FORCE_AV1
                && !decoderRenderer.isAv1Supported()) {
            Toast.makeText(game, game.getString(R.string.vv_no_av1), Toast.LENGTH_LONG).show();
        }

        int supportedVideoFormats = MoonBridge.VIDEO_FORMAT_H264;
        if (decoderRenderer.isHevcSupported()) {
            supportedVideoFormats |= MoonBridge.VIDEO_FORMAT_H265;
            if (willStreamHdr && decoderRenderer.isHevcMain10Hdr10Supported()) {
                supportedVideoFormats |= MoonBridge.VIDEO_FORMAT_H265_MAIN10;
            }
        }
        if (decoderRenderer.isAv1Supported()) {
            supportedVideoFormats |= MoonBridge.VIDEO_FORMAT_AV1_MAIN8;
            if (willStreamHdr && decoderRenderer.isAv1Main10Supported()) {
                supportedVideoFormats |= MoonBridge.VIDEO_FORMAT_AV1_MAIN10;
            }
        }

        int gamepadMask = ControllerHandler.getAttachedControllerMask(game);
        if (!prefConfig.multiController) {
            gamepadMask = 1;
        }
        if (prefConfig.onscreenController) {
            gamepadMask |= 1;
        }

        float displayRefreshRate = game.displayModeHelper.prepareDisplayForRendering(currentDisplay);
        float chosenFrameRate = computeChosenStreamFrameRate(displayRefreshRate);

        StreamConfiguration config = new StreamConfiguration.Builder()
                .setResolution(game.displayWidth, game.displayHeight)
                .setLaunchRefreshRate(prefConfig.fps)
                .setRefreshRate(chosenFrameRate)
                .setVirtualDisplay(game.vDisplay)
                .setResolutionScaleFactor(prefConfig.resolutionScaleFactor)
                .setApp(game.app)
                .setEnableUltraLowLatency(prefConfig.enableUltraLowLatency)
                .setBitrate(prefConfig.bitrate)
                .setEnableSops(prefConfig.enableSops)
                .enableLocalAudioPlayback(prefConfig.playHostAudio)
                .setMaxPacketSize(StreamPortProfile.LAN_IPV4_MAX_PACKET_SIZE)
                .setRemoteConfiguration(StreamConfiguration.STREAM_CFG_AUTO)
                .setSupportedVideoFormats(supportedVideoFormats)
                .setAttachedGamepadMask(gamepadMask)
                .setClientRefreshRateX100(Math.round(displayRefreshRate * 100))
                .setAudioConfiguration(prefConfig.audioConfiguration)
                .setColorSpace(decoderRenderer.getPreferredColorSpace())
                .setColorRange(decoderRenderer.getPreferredColorRange())
                .setPersistGamepadsAfterDisconnect(!prefConfig.multiController)
                .build();

        boolean pureVspStandalone = game.serverCert == null
                && prefConfig.enableVspQuicTransport
                && new VibeEd25519IdentityManager(game)
                .findPinnedHostForSession(game.host, game.port, game.pcUuid) != null;
        if (pureVspStandalone) {
            game.conn = null;
        } else {
            game.conn = new NvConnection(
                    game.getApplicationContext(),
                    new ComputerDetails.AddressTuple(game.host, game.port),
                    game.httpsPort, game.uniqueId, config,
                    PlatformBinding.getCryptoProvider(game), game.serverCert);
        }
        game.controllerHandler = new ControllerHandler(game, game.conn, game, prefConfig);
        game.keyboardTranslator = new KeyboardTranslator(prefConfig) {
            @Override public void onInputDeviceRemoved(int id) {
                super.onInputDeviceRemoved(id);
                game.keyboardInputController.onInputDeviceRemoved(id);
                game.touchPointerController.onInputDeviceRemoved(id);
            }
        };

        InputManager inputManager = (InputManager) game.getSystemService(Context.INPUT_SERVICE);
        if (inputManager != null) {
            inputManager.registerInputDeviceListener(game.keyboardTranslator, null);
        }

        game.touchPointerController.initTrackpadContexts();
        if (Objects.equals(game.appUUID, NvApp.REMOTE_INPUT_UUID)) {
            game.isInputOnly = true;
            game.prefConfig.showVirtualMouse = true;
            game.touchPointerController.initMouseMode();
        } else {
            if (prefConfig.enableFullExDisplay && game.onExternelDisplay) {
                requestFocusToExternalDisplayControl(game);
                game.displayModeHelper.listenForExternalDisplayRemoval();
            }
            game.touchPointerController.initMouseMode();
        }

        if (prefConfig.enableKeyboard && !(prefConfig.onscreenController
                && prefConfig.hideOSCWhenHasGamepad && game.controllerHandler.hasController())) {
            game.controlFacade.initKeyboardController();
        }
    }

    /** Initializes {@link VibeSessionCoordinator}, fail-closed security hooks, and async VSP/1 bootstrap. */
    private void configureMenusAndVspOverlay(Display currentDisplay) {
        PreferenceConfiguration prefConfig = game.prefConfig;
        game.gameMenuCallbacks = new GameMenu(game);
        game.getOnBackPressedDispatcher().addCallback(game, new OnBackPressedCallback(true) {
            @Override
            public void handleOnBackPressed() {
                game.overlaySidebarHelper.handleBackPressed();
            }
        });
        int targetDisplayId = currentDisplay != null ? currentDisplay.getDisplayId() : Display.DEFAULT_DISPLAY;
        game.vibeSessionCoordinator = new VibeSessionCoordinator(
                game, prefConfig, game.displayWidth, game.displayHeight, targetDisplayId);
        if (game.conn == null) game.controllerHandler.attachGamepads(game.vibeSessionCoordinator);
        game.vibeSessionCoordinator.setOnSecurityPinRejectedListener(() -> game.runOnUiThread(() -> {
            if (game.sessionTornDown || game.isFinishing() || game.isDestroyed()) return;
            game.explicitExitRequested = true;
            if (!PairingRecovery.returnToDevices(game)) {
                Toast.makeText(game, R.string.vsp_security_pin_rejected_abort, Toast.LENGTH_LONG).show();
            }
            game.teardownStreamSession(true);
        }));
        game.vibeSessionCoordinator.setOnSelfLoopbackRejectedListener(() -> game.runOnUiThread(() -> {
            game.explicitExitRequested = true;
            Toast.makeText(game, R.string.vsp_self_loopback_rejected_abort, Toast.LENGTH_LONG).show();
            game.teardownStreamSession(true);
        }));
        game.vibeSessionCoordinator.setOnHostActionUnavailable(code -> game.runOnUiThread(() -> {
            if (game.sessionTornDown) return;
            game.explicitExitRequested = true;
            int message = code == com.limelight.vibe.VibeProtocolConstants.ERR_APP_UNAVAILABLE
                    ? R.string.vibe_app_unavailable
                    : code == com.limelight.vibe.VibeProtocolConstants.ERR_DISPLAY_UNAVAILABLE
                    ? R.string.vibe_display_unavailable : R.string.vibe_privacy_unavailable;
            Toast.makeText(game, message, Toast.LENGTH_LONG).show();
            game.teardownStreamSession(true);
        }));
        game.vibeSessionCoordinator.setOnTransportDisconnectedListener(
                () -> game.connectionTerminated(MoonBridge.ML_ERROR_NO_VIDEO_TRAFFIC));
        game.vibeSessionCoordinator.setOnHostDisconnectedListener(
                () -> game.connectionTerminated(MoonBridge.ML_ERROR_GRACEFUL_TERMINATION));
        game.vibeSessionCoordinator.setOnTransportRecoveredListener(() -> game.runOnUiThread(() -> {
            if (!game.sessionTornDown && game.vibeSessionCoordinator != null
                    && !game.vibeSessionCoordinator.isReconnecting()) game.overlaySidebarHelper.hideStreamRecoveryBanner();
        }));
        game.vibeSessionCoordinator.setOnReconnectingNoticeListener(() ->
                game.overlaySidebarHelper.showStreamRecoveryBanner(
                        game.vibeSessionCoordinator != null && game.vibeSessionCoordinator.isHostUpdating()
                                ? R.string.vibe_host_updating : R.string.vsp_link_stalled_reconnecting_toast, true));
        game.vibeSessionCoordinator.setDirectCandidateHints(
                game.getIntent().getStringArrayListExtra(Game.EXTRA_DIRECT_LAN_IPV6_HOSTS),
                game.getIntent().getStringArrayListExtra(Game.EXTRA_DIRECT_WAN_HOSTS));
        game.vibeSessionCoordinator.setMeshEndpoint(game.getIntent().getStringExtra(Game.EXTRA_MESH_ENDPOINT));
        game.inputDrainCoordinator.attachVspSessionCoordinator(game.vibeSessionCoordinator);
        MoonBridge.setPostDrainKeySyncCallback(() -> {
            if (game.vibeSessionCoordinator != null) {
                game.vibeSessionCoordinator.sendKeyAllUpSync();
            }
        });
        if (game.host != null && !game.host.isEmpty()) {
            game.vibeSessionCoordinator.setActiveServerEndpoint(
                    VibeNetworkPolicy.resolveVspQuicEndpoint(game.host, game.port, null));
        }
        game.decoderRenderer.setVsyncFramePacer(game.vibeSessionCoordinator.getVsyncFramePacer());
        View rootDecor = game.findViewById(android.R.id.content);
        if (rootDecor instanceof ViewGroup) {
            game.vibeSessionCoordinator.attachOverlayToRoot((ViewGroup) rootDecor);
        }
        if (game.conn != null) {
            game.vibeSessionCoordinator.tryAutoConnectPairedHostAsync(
                    game.host, game.port, game.pcUuid, game.appId, true);
        }

        game.floatingMenuButton = game.findViewById(R.id.floatingMenuButton);
        if (game.floatingMenuButton != null) {
            game.floatingBallController = new FloatingBallController(
                    game.floatingMenuButton,
                    !game.onExternelDisplay,
                    () -> game.showGameMenu(game.getPrimaryGamepadDevice()),
                    game.overlaySidebarHelper::shouldRequireFloatingBallWakeStep,
                    game.overlaySidebarHelper::hasAlternativeMenuTrigger);
        }

        game.overlayToggleButton = game.findViewById(R.id.overlayToggleZoomButton);
        game.overlaySidebarHelper.setupOverlayToggleButton();
    }

    void onStreamSurfaceAvailable(Surface surface) {
        if (surface == null || !surface.isValid() || game.explicitExitRequested || game.sessionTornDown) {
            return;
        }
        if (!game.attemptedConnection) {
            game.attemptedConnection = true;
            game.connecting = true;
            game.lifecycleHelper.syncKeepAliveService();
            game.decoderRenderer.setRenderTarget(surface);
            game.audioRenderer = new AndroidAudioRenderer(game, game.prefConfig.enableAudioFx);
            if (game.vibeSessionCoordinator != null) {
                game.vibeSessionCoordinator.attachAudioRenderer(game.audioRenderer);
            }
            if (game.conn != null) {
                game.conn.start(game.audioRenderer, game.decoderRenderer, game);
            } else if (game.vibeSessionCoordinator != null) {
                // Only the regular 2D surface can composite VDP1 patches.
                game.vibeSessionCoordinator.setPatchTarget(game.streamContainer.is3DMode()
                        ? null : game.streamContainer.getSurfaceView());
                // Rust keeps the IDR queued until the negotiated codec and size are known.
                if (!game.vibeSessionCoordinator.tryAutoConnectPairedHostAsync(
                        game.host, game.port, game.pcUuid, game.appId, false)) {
                    game.connectionTerminated(MoonBridge.ML_ERROR_UNEXPECTED_EARLY_TERMINATION);
                    return;
                }
                awaitStandaloneVspConnectionAsync();
            }
        } else if (game.decoderRenderer != null && (game.connecting || game.connected)) {
            if (game.connected && !game.explicitExitRequested && !game.isFinishing()) {
                game.overlaySidebarHelper.showStreamRecoveryBanner(R.string.vsp_stream_resuming_toast, false);
            }
            game.decoderRenderer.attachSurface(surface);
        }
    }

    private boolean startStandaloneDecoder(VibeSessionCoordinator coord) {
        if (game.sessionTornDown || game.isFinishing() || coord.isClosed()) return false;
        routeSync.onDecoderReady();
        VibeStreamProfile actual = coord.getStreamProfile();
        game.displayTransition.prepare(coord);
        game.displayWidth = actual.width;
        game.displayHeight = actual.height;
        game.prefConfig.fps = actual.fpsX100 / 100f;
        game.prefConfig.bitrate = actual.bitrateKbps;
        game.prefConfig.followHostResolution = actual.followResolution;
        game.prefConfig.followHostFrameRate = actual.followFrameRate;
        game.displayModeHelper.refreshDisplayRequest();
        configureSurfaceFixedGeometry();
        game.controlFacade.applyVideoScaleMode(game.prefConfig.videoScaleMode);
        int result = coord.videoPlan.setup(game.decoderRenderer, actual, game.streamContainer.getSurface());
        if (result != 0) {
            LimeLog.severe("VSP negotiated decoder setup failed (" + result + ")");
            coord.close();
            game.connectionTerminated(MoonBridge.ML_ERROR_FRAME_CONVERSION);
            return false;
        }
        game.decoderRenderer.start();
        coord.attachStandaloneVideoSink(coord.videoPlan.sink(game.decoderRenderer));
        return true;
    }

    private void awaitStandaloneVspConnectionAsync() {
        Thread waiter = new Thread(() -> {
            GamePrivacyRecovery privacy = new GamePrivacyRecovery(game);
            try { waitForFirstFrame(privacy); } finally { privacy.finish(); }
        }, "Vsp-StandaloneConnWait");
        waiter.setDaemon(true);
        waiter.start();
    }

    private void waitForFirstFrame(GamePrivacyRecovery privacy) {
        VspFirstFrameWatch watch = new VspFirstFrameWatch(android.os.SystemClock.uptimeMillis());
        while (!game.explicitExitRequested && !game.sessionTornDown && !game.isFinishing()) {
            VibeSessionCoordinator coord = game.vibeSessionCoordinator;
            if (coord == null || coord.isClosed()) return;
            long handle = coord.getActiveVspClientHandle();
            boolean relay = game.relayConsent.poll(handle);
            boolean rendered = game.decoderRenderer.hasRenderedFrame();
            if (privacy.poll(coord, handle, rendered, relay) || relay)
                watch.holdForDecision(android.os.SystemClock.uptimeMillis());
            boolean attached = coord.currentSink() != null;
            VspFirstFrameWatch.Action action = watch.poll(android.os.SystemClock.uptimeMillis(),
                    handle, attached, rendered, coord.isReconnecting(),
                    game.displayTransition.pollDisplayWait(handle, attached && !rendered && !relay));
            if (coord.isClosed()) return;
            if (action != VspFirstFrameWatch.Action.START_DECODER && handle != coord.getActiveVspClientHandle()) continue;
            switch (action) {
                case START_DECODER:
                    game.runOnUiThread(() -> startStandaloneDecoder(coord));
                    break;
                case REPAIR:
                    if (!game.decoderRenderer.hasRenderedFrame()) {
                        game.runOnUiThread(() -> {
                            if (game.connectionProgress != null && !coord.isClosed() && !game.displayTransition.creating())
                                game.connectionProgress.setMessage(game.getString(R.string.vibe_status_retry_video));
                        });
                        VibeQuicNativeBridge.nativeRequestVideoRepair(handle);
                    }
                    break;
                case READY:
                    game.connectionStarted();
                    return;
                case CONNECT_TIMEOUT:
                case FIRST_FRAME_TIMEOUT:
                    if (game.connected || game.explicitExitRequested || game.sessionTornDown || game.isFinishing()) return;
                    if (game.decoderRenderer.hasRenderedFrame() && handle > 0) continue;
                    // A failed launch is terminal. Release the host before showing a dialog.
                    VspStreamRoute route = VspStreamRoute.read(handle);
                    int message = handle <= 0 ? R.string.vibe_launch_timeout
                            : !attached ? R.string.vibe_decoder_start_timeout
                            : coord.videoPlan.receivedVideo() ? R.string.vibe_display_timeout
                            : route != null && route.kind == VspStreamRoute.RELAY_BLOCKED ? R.string.mesh_relay_blocked
                            : route != null && route.kind == VspStreamRoute.UNKNOWN ? R.string.mesh_wait_route
                            : R.string.vibe_first_video_timeout;
                    coord.close();
                    game.lifecycleHelper.handleStandaloneStartFailure(message);
                    return;
                default:
                    break;
            }
            try {
                Thread.sleep(35L);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
                return;
            }
        }
    }

    void applyLiveStreamProfile(VibeStreamProfile next, boolean persist, Runnable customPersist, Consumer<Boolean> onComplete) {
        VibeSessionCoordinator coord = game.vibeSessionCoordinator;
        if (changingProfile || !game.connected || game.sessionTornDown || coord == null || coord.isClosed()
                || coord.getLastSessionAttachMode() != VibeSessionCoordinator.SessionAttachMode.VSP_PRIMARY_STANDALONE
                || coord.getActiveVspClientHandle() <= 0 || !next.canApply()) {
            onComplete.accept(false);
            return;
        }
        VibeStreamProfile previous = coord.getStreamProfile();
        boolean resize = !next.sameSize(previous);
        boolean rateChanged = next.fpsX100 != previous.fpsX100;
        if (!resize && !rateChanged && next.bitrateKbps == previous.bitrateKbps) {
            if (customPersist != null) customPersist.run();
            else if (persist) saveStreamProfile(previous, next);
            onComplete.accept(true);
            return;
        }
        changingProfile = true;
        new Thread(() -> {
            // Leave the new IDR queued in Rust until the Surface and decoder
            // know the acknowledged size. Neither the join nor RPC runs on UI.
            if (resize) coord.attachStandaloneVideoSink(null);
            boolean applied = coord.reconfigureStreamProfile(next).applied;
            game.runOnUiThread(() -> {
                changingProfile = false;
                if (game.sessionTornDown || game.isFinishing() || coord.isClosed()
                        || coord != game.vibeSessionCoordinator) return;
                if (applied) {
                    if (customPersist != null) customPersist.run();
                    else if (persist) saveStreamProfile(previous, next);
                    game.prefConfig.bitrate = next.bitrateKbps;
                    game.prefConfig.fps = next.fpsX100 / 100f;
                    if (resize) {
                        game.displayWidth = game.prefConfig.width = next.width;
                        game.displayHeight = game.prefConfig.height = next.height;
                        configureSurfaceFixedGeometry();
                        game.controlFacade.applyVideoScaleMode(game.prefConfig.videoScaleMode);
                    }
                    if (resize || rateChanged) {
                        game.displayModeHelper.refreshDisplayRequest();
                        coord.videoPlan.resize(game.decoderRenderer, next);
                        game.displayScale.onOutputChanging();
                    }
                }
                if (resize) coord.attachStandaloneVideoSink(coord.videoPlan.sink(game.decoderRenderer));
                onComplete.accept(applied);
            });
        }, "Vsp-ChangeProfile").start();
    }

    void syncActiveRouteProfileIfNeeded() {
        if (!changingProfile) routeSync.refresh(game);
    }

    private void saveStreamProfile(VibeStreamProfile previous, VibeStreamProfile next) {
        long handle = game.vibeSessionCoordinator != null ? game.vibeSessionCoordinator.getActiveVspClientHandle() : 0L;
        int activeRouteTier = com.limelight.preferences.StreamRouteProfile.classifyTier(game, handle, game.host);
        routeSync.applied(activeRouteTier);
        com.limelight.preferences.StreamRouteProfile.saveConnectedSessionEdit(
                game, game.pcUuid, activeRouteTier, game.prefConfig, previous, next);
    }

    private void configureSurfaceFixedGeometry() {
        if (game.streamContainer.is3DMode()) return;
        SurfaceView streamSurfaceView = game.streamContainer.getSurfaceView();
        if (streamSurfaceView == null) return;
        try {
            streamSurfaceView.getHolder().setFixedSize(game.displayWidth, game.displayHeight);
            streamSurfaceView.setZOrderOnTop(false);
            streamSurfaceView.setZOrderMediaOverlay(false);
        } catch (Throwable ignored) { }
    }

    @SuppressWarnings("deprecation")
    private boolean resolveDisplayHdrSupport(Display currentDisplay) {
        if (!game.prefConfig.enableHdr) return false;
        if (game.onExternelDisplay) return true;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
            Display.HdrCapabilities hdrCaps = currentDisplay.getHdrCapabilities();
            if (hdrCaps != null) {
                for (int hdrType : hdrCaps.getSupportedHdrTypes()) {
                    if (hdrType == Display.HdrCapabilities.HDR_TYPE_HDR10) return true;
                }
            }
            Toast.makeText(game, game.getString(R.string.vv_no_hdr_display), Toast.LENGTH_LONG).show();
            return false;
        }
        Toast.makeText(game, game.getString(R.string.vv_hdr_minimum), Toast.LENGTH_LONG).show();
        return false;
    }

    void configureInitialPerfOverlay() {
        PreferenceConfiguration prefConfig = game.prefConfig;
        boolean show = prefConfig.enablePerfOverlay && !game.isHidingOverlays;
        boolean lite = prefConfig.enablePerfOverlayLite;
        game.performanceOverlayView.setVisibility(show ? View.VISIBLE : View.GONE);
        game.performanceOverlayLite.setVisibility(show && lite ? View.VISIBLE : View.GONE);
        game.performanceOverlayBig.setVisibility(show && !lite ? View.VISIBLE : View.GONE);
        boolean menu = show && lite && prefConfig.enablePerfOverlayLiteDialog;
        game.performanceOverlayLite.setOnClickListener(menu ? v -> game.showGameMenu(null) : null);
        game.performanceOverlayLite.setClickable(menu);
        FrameLayout.LayoutParams params = (FrameLayout.LayoutParams) game.performanceOverlayView.getLayoutParams();
        params.gravity = ((lite && prefConfig.enablePerfOverlayBottom) ? Gravity.BOTTOM : Gravity.TOP) | Gravity.CENTER_HORIZONTAL;
        game.performanceOverlayView.setLayoutParams(params);
    }

    private float computeChosenStreamFrameRate(float displayRefreshRate) {
        PreferenceConfiguration prefConfig = game.prefConfig;
        int roundedRefreshRate = Math.round(displayRefreshRate);
        float chosenFrameRate = prefConfig.fps;
        if (prefConfig.framePacing == PreferenceConfiguration.FRAME_PACING_CAP_FPS
                && prefConfig.fps >= roundedRefreshRate) {
            if (prefConfig.fps > roundedRefreshRate + 3 || roundedRefreshRate <= 49) {
                prefConfig.framePacing = PreferenceConfiguration.FRAME_PACING_BALANCED;
            } else {
                chosenFrameRate = roundedRefreshRate - 1;
            }
        }
        return chosenFrameRate;
    }
}
