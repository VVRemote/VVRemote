package com.limelight;

import android.annotation.SuppressLint;
import android.annotation.TargetApi;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.res.Configuration;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.SystemClock;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.Surface;
import android.view.SurfaceHolder;
import android.view.View;
import android.view.View.OnGenericMotionListener;
import android.view.View.OnTouchListener;
import android.view.ViewParent;
import android.widget.ImageButton;
import android.widget.TextView;
import android.widget.Toast;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;
import androidx.appcompat.app.AppCompatActivity;

import com.limelight.binding.audio.AndroidAudioRenderer;
import com.limelight.binding.input.ControllerHandler;
import com.limelight.binding.input.GameInputDevice;
import com.limelight.binding.input.KeyboardTranslator;
import com.limelight.binding.input.StreamInputDrainCoordinator;
import com.limelight.binding.input.capture.InputCaptureProvider;
import com.limelight.binding.input.driver.UsbDriverService;
import com.limelight.binding.input.evdev.EvdevListener;
import com.limelight.binding.input.virtual_controller.VirtualController;
import com.limelight.binding.input.virtual_controller.keyboard.KeyBoardController;
import com.limelight.binding.input.virtual_controller.keyboard.KeyBoardLayoutController;
import com.limelight.binding.video.MediaCodecDecoderRenderer;
import com.limelight.binding.video.PerfOverlayListener;
import com.limelight.binding.video.VideoPerfHudFormatter;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.NvConnectionListener;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.http.NvHTTP;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.preferences.StreamPrefContract;
import com.limelight.profiles.ProfilesManager;
import com.limelight.ui.ExternalControllerView;
import com.limelight.ui.GameGestures;
import com.limelight.ui.StreamContainer;
import com.limelight.ui.sidebar.FloatingBallController;
import com.limelight.utils.ExternalDisplayControlActivity;
import com.limelight.utils.PanZoomHandler;
import com.limelight.utils.SafeServiceBinder;
import com.limelight.utils.VibeProgressDialog;
import com.limelight.vibe.VibeSessionCoordinator;

import java.security.cert.X509Certificate;
import java.text.SimpleDateFormat;
import java.util.ArrayList;
import java.util.Date;
import java.util.Locale;
import java.util.concurrent.atomic.AtomicReference;

public class Game extends AppCompatActivity implements SurfaceHolder.Callback,
        OnGenericMotionListener, OnTouchListener, NvConnectionListener, EvdevListener,
        GameGestures, StreamContainer.InputCallbacks,
        ExternalControllerView.InputCallbacks,
        PerfOverlayListener, UsbDriverService.UsbDriverStateListener, View.OnKeyListener {

    private static final AtomicReference<Game> ACTIVE_SESSION = new AtomicReference<>();

    @Nullable public static Game getActiveSession() { return ACTIVE_SESSION.get(); }
    static void setActiveSession(@NonNull Game session) { ACTIVE_SESSION.set(session); }
    static void clearActiveSession(@NonNull Game session) {
        if (ACTIVE_SESSION.compareAndSet(session, null))
            com.limelight.vibe.files.VibeFileTransferManager.watchCurrentStream();
    }

    public static final String EXTRA_HOST = "Host";
    public static final String EXTRA_PORT = "Port";
    public static final String EXTRA_HTTPS_PORT = "HttpsPort";
    public static final String EXTRA_APP_NAME = "AppName";
    public static final String EXTRA_APP_UUID = "AppUUID";
    public static final String EXTRA_APP_ID = "AppId";
    public static final String EXTRA_UNIQUEID = "UniqueId";
    public static final String EXTRA_PC_UUID = "UUID";
    public static final String EXTRA_PC_NAME = "PcName";
    public static final String EXTRA_APP_HDR = "HDR";
    public static final String EXTRA_SERVER_CERT = "ServerCert";
    public static final String EXTRA_VDISPLAY = "VirtualDisplay";
    public static final String EXTRA_SERVER_COMMANDS = "ServerCommands";
    public static final String EXTRA_DISPLAY_ID = "DisplayID";
    public static final String EXTRA_DIRECT_LAN_IPV6_HOSTS = "DirectLanIpv6Hosts";
    public static final String EXTRA_DIRECT_WAN_HOSTS = "DirectWanHosts";
    public static final String EXTRA_MESH_ENDPOINT = "MeshEndpoint";
    public static final String CLIPBOARD_IDENTIFIER = "VVRemoteStreaming";

    public interface GameMenuCallbacks {
        void showMenu(GameInputDevice devic);
        void hideMenu();
        default void hideMenuImmediate() { hideMenu(); }
        default void refreshStateIfOpen() {}
        boolean isMenuOpen();
    }

    public NvConnection conn;
    public volatile boolean connected = false;
    public GameMenuCallbacks gameMenuCallbacks;
    public boolean isInputOnly;
    public boolean allowChangeMouseMode = true;

    Handler timerHandler;
    ControllerHandler controllerHandler;
    KeyboardTranslator keyboardTranslator;
    VirtualController virtualController;
    KeyBoardController keyBoardController;
    KeyBoardLayoutController keyBoardLayoutController;
    PreferenceConfiguration prefConfig;
    SharedPreferences tombstonePrefs;
    PanZoomHandler panZoomHandler;

    int displayWidth;
    int displayHeight;
    int currentOrientation;

    VibeProgressDialog connectionProgress;
    volatile boolean displayedFailureDialog = false;
    volatile boolean connecting = false;
    private volatile boolean autoEnterPip = false;
    volatile boolean surfaceCreated = false;
    volatile boolean attemptedConnection = false;
    int suppressPipRefCount = 0;

    String pcName;
    String appName;
    NvApp app;
    String appUUID;
    String pcUuid;
    String host;
    int port;
    int httpsPort;
    int appId;
    String uniqueId;
    X509Certificate serverCert;
    boolean vDisplay;
    ArrayList<String> serverCommands;

    InputCaptureProvider inputCaptureProvider;
    boolean grabbedInput = true;
    boolean cursorVisible = false;
    boolean isPanZoomMode = false;
    StreamContainer streamContainer;
    ViewParent rootView;
    ClipboardManager clipboardManager;
    NvHTTP httpConn;

    boolean quitOnStop = false;
    boolean isHidingOverlays;
    TextView notificationOverlayView;
    int requestedNotificationOverlayVisibility = View.GONE;
    View performanceOverlayView;
    TextView performanceOverlayLite;
    TextView performanceOverlayBig;
    MediaCodecDecoderRenderer decoderRenderer;
    volatile boolean reportedCrash;

    boolean onExternelDisplay = false;
    ImageButton floatingMenuButton;
    FloatingBallController floatingBallController;
    VibeSessionCoordinator vibeSessionCoordinator;
    private long lastPipExitUptimeMs = 0L;
    AndroidAudioRenderer audioRenderer;
    ImageButton overlayToggleButton;

    final StreamInputDrainCoordinator inputDrainCoordinator = new StreamInputDrainCoordinator();
    final GameDisplayModeHelper displayModeHelper = new GameDisplayModeHelper(this);
    public final GameDisplayScale displayScale = new GameDisplayScale(this);
    final GameDisplayTransition displayTransition = new GameDisplayTransition(this);
    final GameCursorRenderer cursorRenderer = new GameCursorRenderer(this);
    final GameClipboardSyncHelper clipboardSyncHelper = new GameClipboardSyncHelper(this);
    final GameKeyboardInputController keyboardInputController = new GameKeyboardInputController(this);
    final GameTouchPointerController touchPointerController = new GameTouchPointerController(this);
    final GameOverlaySidebarHelper overlaySidebarHelper = new GameOverlaySidebarHelper(this);
    final GameRelayConsent relayConsent = new GameRelayConsent(this);
    final GameConnectionLifecycleHelper lifecycleHelper = new GameConnectionLifecycleHelper(this);
    final GameSessionBootstrapHelper bootstrapHelper = new GameSessionBootstrapHelper(this);
    final GameSessionControlFacade controlFacade = new GameSessionControlFacade(this);

    volatile boolean explicitExitRequested = false;
    public volatile boolean streamBackgrounded = false;
    volatile boolean sessionTornDown = false;
    volatile boolean restartingSession = false;

    final SafeServiceBinder<UsbDriverService.UsbDriverBinder> usbDriverServiceBinder =
            GameSessionControlFacade.createUsbDriverBinder(this);
    final StreamImmersion immersion = new StreamImmersion(this);

    @Nullable
    public PreferenceConfiguration getPrefConfig() { return prefConfig; }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        if (!bootstrapHelper.initializeActivity()) {
            return;
        }
        streamContainer.setOnSurfaceAvailable(
                () -> bootstrapHelper.onStreamSurfaceAvailable(streamContainer.getSurface()));
    }

    public boolean isKeyboardLayoutVisible() { return keyBoardLayoutController != null && keyBoardLayoutController.isKeyboardVisible(); }
    public void toggleFullKeyboard() { controlFacade.toggleFullKeyboard(); }
    public void sendOnScreenKey(int code, boolean down) { keyboardInputController.sendOnScreenKey(code, down); }
    public VirtualController createLayoutGamepad(android.widget.FrameLayout root) {
        return virtualController = new VirtualController(controllerHandler, root, root.getContext());
    }
    public void recordDirectCustomVkEvent(short wireVk, byte flags, boolean down) {
        keyboardInputController.recordDirectCustomVkEvent(wireVk, flags, down);
    }

    @Override
    public void onConfigurationChanged(@NonNull Configuration newConfig) {
        super.onConfigurationChanged(newConfig);
        controlFacade.handleConfigurationChanged(newConfig, lastPipExitUptimeMs);
    }

    @Override
    @TargetApi(Build.VERSION_CODES.O)
    public void onPictureInPictureModeChanged(boolean isInPictureInPictureMode, Configuration newConfig) {
        super.onPictureInPictureModeChanged(isInPictureInPictureMode, newConfig);
        if (!isInPictureInPictureMode) {
            this.lastPipExitUptimeMs = SystemClock.uptimeMillis();
        }
        if (this.isHidingOverlays != isInPictureInPictureMode) {
            this.isHidingOverlays = isInPictureInPictureMode;
            overlaySidebarHelper.applyPictureInPictureUiState(isInPictureInPictureMode);
            if (!isInPictureInPictureMode) immersion.restore();
        }
    }

    public void updatePipAutoEnter() {
        if (prefConfig == null || !prefConfig.enablePip || isOnExternalDisplay()) {
            return;
        }
        boolean autoEnter = connected && suppressPipRefCount == 0;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            setPictureInPictureParams(displayModeHelper.buildPictureInPictureParams(autoEnter));
        } else {
            autoEnterPip = autoEnter;
        }
    }

    public void setMetaKeyCaptureState(boolean enabled) { displayModeHelper.setMetaKeyCaptureState(enabled); }

    @Override
    public void onUserLeaveHint() {
        super.onUserLeaveHint();
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && Build.VERSION_CODES.R > Build.VERSION.SDK_INT
                && autoEnterPip && !isOnExternalDisplay()) {
            try {
                enterPictureInPictureMode(displayModeHelper.buildPictureInPictureParams(false));
            } catch (Exception ignored) {
            }
        }
    }

    @Override
    @TargetApi(Build.VERSION_CODES.R)
    public boolean onPictureInPictureRequested() {
        if (autoEnterPip && Build.VERSION.SDK_INT < Build.VERSION_CODES.S) {
            enterPictureInPictureMode(displayModeHelper.buildPictureInPictureParams(false));
        }
        return true;
    }

    @Override
    public void onWindowFocusChanged(boolean hasFocus) {
        super.onWindowFocusChanged(hasFocus);
        controlFacade.handleWindowFocusChanged(hasFocus);
    }

    public boolean isOnExternalDisplay() { return onExternelDisplay; }

    void hideSystemUi(int delay) {
        immersion.request(delay);
    }

    @Override
    @TargetApi(Build.VERSION_CODES.N)
    public void onMultiWindowModeChanged(boolean isInMultiWindowMode) {
        super.onMultiWindowModeChanged(isInMultiWindowMode);
        hideSystemUi(50);
    }

    @Override protected void onNewIntent(Intent intent) { super.onNewIntent(intent); controlFacade.handleNewIntent(intent); }
    @Override protected void onStart() { super.onStart(); controlFacade.handleOnStart(); }
    @Override protected void onResume() { super.onResume(); controlFacade.handleOnResume(); }

    boolean shouldKeepStreamInBackground() {
        return prefConfig != null
                && (prefConfig.keepStreamInBackground || com.limelight.vibe.files.VibeInStreamFileHelper.isPickingFiles() || (keyBoardLayoutController != null && keyBoardLayoutController.isPickingLayout()))
                && !explicitExitRequested
                && !isFinishing()
                && !displayedFailureDialog
                && (connecting || connected);
    }

    void drainAllActiveInputs(boolean sendReleasePackets) { controlFacade.drainAllActiveInputs(sendReleasePackets); }
    void teardownStreamSession(boolean finishActivity) { controlFacade.teardownStreamSession(finishActivity); }

    @Override
    protected void onDestroy() {
        explicitExitRequested = true;
        teardownStreamSession(false);
        super.onDestroy();
        controlFacade.handleOnDestroyCleanup();
    }

    @Override public void onUserInteraction() { super.onUserInteraction(); displayTransition.clear(); }
    @Override protected void onPause() { controlFacade.handleOnPause(); super.onPause(); }
    @Override protected void onStop() { super.onStop(); controlFacade.handleOnStop(); }

    @Override
    public void onRequestPermissionsResult(int requestCode, @NonNull String[] permissions, @NonNull int[] grantResults) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults);
        controlFacade.handleRequestPermissionsResult(requestCode, grantResults);
    }

    public static String formatCurrentTime(long currentTimeMillis) {
        return new SimpleDateFormat("yyyy-MM-dd HH:mm", Locale.US).format(new Date(currentTimeMillis));
    }

    void setInputGrabState(boolean grab) { controlFacade.setInputGrabState(grab); }

    @Override public boolean dispatchKeyEvent(KeyEvent event) {
        return keyboardInputController.dispatchPhysicalEscapeIfApplicable(event) || super.dispatchKeyEvent(event);
    }
    @Override public boolean onKeyDown(int keyCode, KeyEvent event) { return handleKeyDown(event) || super.onKeyDown(keyCode, event); }
    @Override public boolean handleKeyDown(KeyEvent event) { return keyboardInputController.handleKeyDown(event); }
    @Override public boolean onKeyUp(int keyCode, KeyEvent event) { return handleKeyUp(event) || super.onKeyUp(keyCode, event); }
    @Override public boolean handleKeyUp(KeyEvent event) { return keyboardInputController.handleKeyUp(event); }
    @Override public boolean onKeyMultiple(int keyCode, int repeatCount, KeyEvent event) { return handleKeyMultiple(event) || super.onKeyMultiple(keyCode, repeatCount, event); }
    public boolean handleKeyMultiple(KeyEvent event) { return keyboardInputController.handleKeyMultiple(event); }

    public boolean hasActiveInputTransport() {
        return conn != null || (vibeSessionCoordinator != null && vibeSessionCoordinator.getActiveClientHandle() > 0L);
    }

    public boolean dispatchKeyboardInputPreferVsp(short wireKeyMap, byte keyDirection, byte modifier, byte flags) {
        return keyboardInputController.dispatchKeyboardInputPreferVsp(wireKeyMap, keyDirection, modifier, flags);
    }

    public void sendKeys(short[] keys) {
        if (!sessionTornDown && hasActiveInputTransport()) {
            keyboardInputController.notifyCursorBreak();
            inputDrainCoordinator.sendComboKeys(this::dispatchKeyboardInputPreferVsp, timerHandler, keys, GameMenu.KEY_UP_DELAY);
        }
    }

    @Override public boolean handleFocusChange(boolean hasFocus) { return clipboardSyncHelper.handleFocusChange(hasFocus); }
    public void toggleClipboardSync() { clipboardSyncHelper.toggle(); }

    @Override
    public void toggleKeyboard() { overlaySidebarHelper.toggleSoftKeyboard(); }

    public boolean handleMotionEvent(View view, MotionEvent event) {
        return touchPointerController.handleMotionEvent(view, event);
    }

    @Override
    public boolean onGenericMotionEvent(MotionEvent event) {
        return handleMotionEvent(null, event) || super.onGenericMotionEvent(event);
    }

    @Override
    public boolean onGenericMotion(View view, MotionEvent event) { return handleMotionEvent(view, event); }

    @SuppressLint("ClickableViewAccessibility")
    @Override
    public boolean onTouch(View view, MotionEvent event) {
        if (event != null && event.getAction() == MotionEvent.ACTION_DOWN) {
            view.requestUnbufferedDispatch(event);
        }
        return handleMotionEvent(view, event);
    }

    @Override
    public void stageStarting(final String stage) {
        runOnUiThread(() -> {
            if (connectionProgress != null) {
                connectionProgress.setMessage(getResources().getString(R.string.conn_starting) + " " + stage);
            }
        });
    }

    @Override public void stageComplete(String stage) {}

    @Override
    public boolean stageFailed(final String stage, final int portFlags, final int errorCode) {
        return lifecycleHelper.handleStageFailed(stage, portFlags, errorCode);
    }

    @Override
    public void connectionTerminated(final int errorCode) {
        lifecycleHelper.handleConnectionTerminated(errorCode);
    }

    @Override
    public void connectionStatusUpdate(final int connectionStatus) {
        controlFacade.handleConnectionStatusUpdate(connectionStatus);
    }

    @Override
    public void connectionStarted() { lifecycleHelper.handleConnectionStarted(); }

    @Override
    public void displayMessage(final String message) {
        runOnUiThread(() -> Toast.makeText(Game.this, message, Toast.LENGTH_LONG).show());
    }

    @Override
    public void displayTransientMessage(final String message) {
        if (prefConfig != null && !prefConfig.disableWarnings) {
            runOnUiThread(() -> Toast.makeText(Game.this, message, Toast.LENGTH_LONG).show());
        }
    }

    @Override
    public void rumble(short controllerNumber, short lowFreqMotor, short highFreqMotor) {
        if (!streamBackgrounded && prefConfig != null && prefConfig.enableRumble && controllerHandler != null) {
            controllerHandler.handleRumble(controllerNumber, lowFreqMotor, highFreqMotor);
        }
    }

    @Override
    public void rumbleTriggers(short controllerNumber, short leftTrigger, short rightTrigger) {
        if (!streamBackgrounded && controllerHandler != null) {
            controllerHandler.handleRumbleTriggers(controllerNumber, leftTrigger, rightTrigger);
        }
    }

    @Override
    public void setHdrMode(boolean enabled, byte[] hdrMetadata) {
        if (decoderRenderer != null) {
            decoderRenderer.setHdrMode(enabled, hdrMetadata);
        }
    }

    @Override
    public void setMotionEventState(short controllerNumber, byte motionType, short reportRateHz) {
        if (controllerHandler != null) {
            controllerHandler.handleSetMotionEventState(controllerNumber, motionType, reportRateHz);
        }
    }

    @Override
    public void setControllerLED(short controllerNumber, byte r, byte g, byte b) {
        if (controllerHandler != null) {
            controllerHandler.handleSetControllerLED(controllerNumber, r, g, b);
        }
    }

    @Override
    public void surfaceChanged(SurfaceHolder holder, int format, int width, int height) {
        if (!surfaceCreated) {
            throw new IllegalStateException("Surface changed before creation!");
        }
        if (panZoomHandler != null) {
            panZoomHandler.handleSurfaceChange();
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && !isInPictureInPictureMode()) {
            updatePipAutoEnter();
        }
    }

    @Override
    public void surfaceCreated(SurfaceHolder holder) {
        surfaceCreated = true;
        displayModeHelper.onDisplaySurfaceCreated(holder);
    }

    @Override
    public void surfaceDestroyed(SurfaceHolder holder) {
        controlFacade.handleSurfaceDestroyed(attemptedConnection);
    }

    @Override
    public void mouseMove(int deltaX, int deltaY) {
        if (conn != null) conn.sendMouseMove((short) deltaX, (short) deltaY);
        else if (vibeSessionCoordinator != null && vibeSessionCoordinator.getActiveClientHandle() > 0L)
            vibeSessionCoordinator.dispatchPointerKeyAndWheel(deltaX, deltaY, 0, 0, vibeSessionCoordinator.getLastButtonFlags(), false, 0, false);
    }

    @Override
    public void mouseButtonEvent(int buttonId, boolean down) { touchPointerController.handleEvdevOrVirtualMouseButton(buttonId, down); }

    @Override
    public void mouseVScroll(byte amount) {
        if (conn != null) conn.sendMouseScroll(amount);
        else if (vibeSessionCoordinator != null && vibeSessionCoordinator.getActiveClientHandle() > 0L)
            vibeSessionCoordinator.dispatchPointerKeyAndWheel(0, 0, amount * 120, 0, vibeSessionCoordinator.getLastButtonFlags(), false, 0, false);
    }

    @Override
    public void mouseHScroll(byte amount) {
        if (conn != null) conn.sendMouseHScroll(amount);
        else if (vibeSessionCoordinator != null && vibeSessionCoordinator.getActiveClientHandle() > 0L)
            vibeSessionCoordinator.dispatchPointerKeyAndWheel(0, 0, 0, amount * 120, vibeSessionCoordinator.getLastButtonFlags(), false, 0, false);
    }

    @Override
    public void keyboardEvent(boolean buttonDown, short keyCode) {
        keyboardInputController.handleEvdevKeyboardEvent(buttonDown, keyCode);
    }

    @Override
    public void onStreamQuality(long handle, int warning) {
        overlaySidebarHelper.onStreamQuality(handle, warning);
    }

    @Override
    public void onPerfUpdate(final String text) {
        overlaySidebarHelper.onPerfUpdate(text);
    }

    @Override
    public void onPerfSnapshot(
            @Nullable Context fallbackContext,
            @NonNull VideoPerfHudFormatter.PerfHudSnapshot snapshot
    ) {
        overlaySidebarHelper.onPerfSnapshot(snapshot);
    }

    @Override
    public void onUsbPermissionPromptStarting() {
        suppressPipRefCount++;
        updatePipAutoEnter();
    }

    @Override
    public void onUsbPermissionPromptCompleted() {
        suppressPipRefCount--;
        updatePipAutoEnter();
    }

    @Override
    public boolean onKey(View view, int keyCode, KeyEvent keyEvent) {
        if (keyEvent == null) {
            return false;
        }
        int action = keyEvent.getAction();
        if (action == KeyEvent.ACTION_DOWN) return handleKeyDown(keyEvent);
        if (action == KeyEvent.ACTION_UP) return handleKeyUp(keyEvent);
        return action == KeyEvent.ACTION_MULTIPLE && handleKeyMultiple(keyEvent);
    }

    @SuppressWarnings("deprecation")
    @Override
    public void onBackPressed() {
        overlaySidebarHelper.handleBackPressed();
    }

    public void sendExecServerCmd(int cmdId) {
        if (conn != null) {
            conn.sendExecServerCmd(cmdId);
        }
    }

    public ArrayList<String> getServerCmds() { return serverCommands; }
    public boolean isZoomModeEnabled() { return isPanZoomMode; }
    public void toggleZoomMode() { controlFacade.toggleZoomMode(); }
    public void rotateScreen() { overlaySidebarHelper.rotateScreen(); }
    public void selectMouseMode(Context context) { touchPointerController.selectMouseMode(context); }
    public void toggleHUD() { overlaySidebarHelper.toggleHUD(); }
    public void refreshPerfOverlayConfig() { overlaySidebarHelper.refreshPerfOverlayConfig(); }
    public void showAdvancedStreaming() { StreamExperimentDialog.open(this); }

    public void switchTouchSensitivity() {
        if (prefConfig != null) {
            prefConfig.enableTouchSensitivity = !prefConfig.enableTouchSensitivity;
            ProfilesManager.getInstance().writeScopedBoolean(this,
                    StreamPrefContract.KEY_ENABLE_TOUCH_SENSITIVITY, prefConfig.enableTouchSensitivity);
        }
    }

    public void disconnect() {
        explicitExitRequested = true;
        teardownStreamSession(true);
    }

    public void quit() { controlFacade.showQuitConfirmDialog(); }

    @Override
    public void showGameMenu(GameInputDevice device) { overlaySidebarHelper.showGameMenu(device); }
    public void hideGameMenu() { overlaySidebarHelper.hideGameMenu(); }
    public boolean toggleFloatingButtonVisibility() { return overlaySidebarHelper.toggleFloatingButtonVisibility(); }
    public boolean isFloatingBallVisible() { return floatingBallController != null && floatingBallController.isUserEnabled(); }
    public boolean isFloatingBallStealthHandleActive() { return floatingBallController != null && floatingBallController.isStealthHandleActive(); }
    public boolean isFloatingBallDockedRight() { return floatingBallController == null || floatingBallController.isDockedRight(); }
    public GameInputDevice getPrimaryGamepadDevice() { return controllerHandler != null ? controllerHandler.getPrimaryInputDevice() : null; }

    public boolean isSidebarMenuOpen() {
        return (gameMenuCallbacks != null && gameMenuCallbacks.isMenuOpen())
                || (ExternalDisplayControlActivity.instance != null && ExternalDisplayControlActivity.instance.isMenuOpen());
    }

    public void onSidebarVisibilityChanged(boolean open) { overlaySidebarHelper.onSidebarVisibilityChanged(open); }
    public void requestStreamFocusAndShowKeyboard() { overlaySidebarHelper.requestStreamFocusAndShowKeyboard(); }
    public void toggleDirectTouch() {
        if (prefConfig == null) return;
        drainAllActiveInputs(true);
        prefConfig.enableMultiTouchScreen = !prefConfig.enableMultiTouchScreen;
        ProfilesManager.getInstance().writeScopedBoolean(this, StreamPrefContract.KEY_DIRECT_TOUCH,
                prefConfig.enableMultiTouchScreen);
        touchPointerController.initMouseMode();
    }

    public void toggleVirtualMouse() { setVirtualMouseEnabled(prefConfig != null && !prefConfig.showVirtualMouse); }

    public void setVirtualMouseEnabled(boolean enabled) {
        if (prefConfig == null) return;
        if (prefConfig.showVirtualMouse != enabled) {
            drainAllActiveInputs(true);
            prefConfig.showVirtualMouse = enabled;
            ProfilesManager.getInstance().writeScopedBoolean(this, StreamPrefContract.KEY_VIRTUAL_MOUSE, enabled);
        }
        touchPointerController.initMouseMode();
    }

    public void toggleDisableTouchOnVirtualMouse() {
        if (prefConfig == null) return;
        drainAllActiveInputs(true);
        boolean nextDisable = prefConfig.enableMultiTouchScreen && !prefConfig.disableTouchOnVirtualMouse;
        prefConfig.disableTouchOnVirtualMouse = nextDisable;
        ProfilesManager.getInstance().writeScopedBoolean(this, StreamPrefContract.KEY_VIRTUAL_MOUSE_DISABLE_TOUCH, nextDisable);
        if (!nextDisable && !prefConfig.enableMultiTouchScreen) {
            prefConfig.enableMultiTouchScreen = true;
            ProfilesManager.getInstance().writeScopedBoolean(this, StreamPrefContract.KEY_DIRECT_TOUCH, true);
        }
        touchPointerController.initMouseMode();
    }

    public boolean isLocalCursorVisible() { return cursorRenderer.available() ? prefConfig.enableVspLocalHwCursor : cursorVisible; }
    public void toggleLocalMouseCursor() { controlFacade.toggleLocalMouseCursor(); }
    public void openVspUtf8ImeDialog() { overlaySidebarHelper.openVspUtf8ImeDialog(); }

    public boolean isVspHostPrivacyScreenEnabled() {
        return vibeSessionCoordinator != null ? vibeSessionCoordinator.isHostPrivacyScreenEnabled()
                : (prefConfig != null && prefConfig.enableHostPrivacyScreen);
    }
    public boolean toggleVspHostPrivacyScreen() {
        return vibeSessionCoordinator != null
                && vibeSessionCoordinator.toggleHostPrivacyScreen(!isOnExternalDisplay());
    }
    public boolean isVspHostPrivacyCurtainEnabled() {
        return vibeSessionCoordinator != null ? vibeSessionCoordinator.isHostPrivacyCurtainEnabled()
                : (prefConfig != null && (prefConfig.enableHostPrivacyScreen || prefConfig.enableHostPrivacyCurtain));
    }
    public boolean toggleVspHostPrivacyCurtain() {
        return vibeSessionCoordinator != null && vibeSessionCoordinator.toggleHostPrivacyCurtain(!isOnExternalDisplay());
    }
    public int getVspEffectiveAudioOutputMode() {
        if (vibeSessionCoordinator != null) return vibeSessionCoordinator.getEffectiveAudioOutputMode();
        return (prefConfig == null || prefConfig.enableHostPrivacyScreen) ? 0 : prefConfig.audioOutputMode;
    }
    public int setVspAudioOutputMode(int mode) {
        return vibeSessionCoordinator != null
                ? vibeSessionCoordinator.setHostAudioOutputMode(mode, !isOnExternalDisplay())
                : getVspEffectiveAudioOutputMode();
    }
    public boolean isVspDuplexMicEnabled() {
        return vibeSessionCoordinator != null ? vibeSessionCoordinator.isDuplexMicActive()
                : (prefConfig != null && prefConfig.enableVspDuplexMic);
    }
    public boolean toggleVspDuplexMic() {
        return vibeSessionCoordinator != null && vibeSessionCoordinator.toggleDuplexMic(!isOnExternalDisplay());
    }
    public boolean isVspWireObservabilityEnabled() {
        return overlaySidebarHelper.networkDebug.shared() || (isHudEnabled() && vibeSessionCoordinator != null
                && (overlaySidebarHelper.networkDebug.enabled() || vibeSessionCoordinator.isWireObservabilityEnabled()));
    }
    public boolean hasNetworkDebugLog() { return overlaySidebarHelper.networkDebug.hasRecord(); }
    public void copyNetworkDebugLog() { overlaySidebarHelper.networkDebug.copy(); }
    public void toggleVspWireObservability(Runnable refresh) { overlaySidebarHelper.networkDebug.toggle(refresh); }

    public boolean isVideoScaleAdjustable() { return prefConfig != null && prefConfig.renderMode == 0; }

    public PreferenceConfiguration.ScaleMode getVideoScaleMode() {
        return prefConfig != null ? prefConfig.videoScaleMode : PreferenceConfiguration.ScaleMode.FIT;
    }

    public void setVideoScaleMode(PreferenceConfiguration.ScaleMode mode) { controlFacade.applyVideoScaleMode(mode); }
    public PreferenceConfiguration.ScaleMode cycleVideoScaleMode() { return controlFacade.cycleVideoScaleMode(); }
    public boolean isAudioMuted() { return audioRenderer != null && audioRenderer.isMuted(); }
    public boolean toggleAudioMuted() { return overlaySidebarHelper.toggleAudioMuted(); }
    public boolean isKeepStreamInBackground() { return prefConfig != null && prefConfig.keepStreamInBackground; }
    public boolean toggleKeepStreamInBackground() { return controlFacade.toggleKeepStreamInBackground(); }

    public static boolean hasLiveStreamSession() { return GameSessionControlFacade.hasLiveStreamSession(); }
    public static boolean isLiveSessionMatching(String targetPcUuid, int targetAppId) {
        return GameSessionControlFacade.isLiveSessionMatching(targetPcUuid, targetAppId);
    }
    public static Boolean toggleAudioMutedFromNotification() {
        return GameSessionControlFacade.toggleAudioMutedFromNotification();
    }

    public static void disconnectFromNotification() {
        Game active = getActiveSession();
        if (active != null && !active.isFinishing()) {
            active.runOnUiThread(active::disconnect);
        }
    }

    public boolean isKeyboardControllerVisible() { return keyBoardController != null && keyBoardController.shown; }
    public boolean isVirtualControllerVisible() { return virtualController != null && prefConfig != null && prefConfig.onscreenController; }
    public boolean isHudEnabled() { return prefConfig != null && prefConfig.enablePerfOverlay; }
    public boolean isTouchSensitivityEnabled() { return prefConfig != null && prefConfig.enableTouchSensitivity; }
    public String getStreamHost() { return host; }
    @Nullable public String getStreamPcUuid() { return pcUuid; }
    @Nullable public VibeSessionCoordinator getVibeSessionCoordinator() { return vibeSessionCoordinator; }
    public void applyLiveStreamProfile(com.limelight.vibe.VibeStreamProfile next,
                                       java.util.function.Consumer<Boolean> onComplete) {
        bootstrapHelper.applyLiveStreamProfile(next, true, null, onComplete);
    }
    public void applyLiveStreamProfile(com.limelight.vibe.VibeStreamProfile next,
                                       @Nullable Runnable customPersist,
                                       java.util.function.Consumer<Boolean> onComplete) {
        bootstrapHelper.applyLiveStreamProfile(next, false, customPersist, onComplete);
    }
    public String getStreamDisplayTitle() { return controlFacade.formatStreamDisplayTitle(); }

    public void quitSessionImmediately() {
        quitOnStop = true;
        explicitExitRequested = true;
        teardownStreamSession(true);
    }

    @Override public boolean handleCommitText(CharSequence text) { return keyboardInputController.handleCommitText(text); }

    @Override
    public boolean handleDeleteSurroundingText(int beforeLength, int afterLength) {
        return keyboardInputController.handleDeleteSurroundingText(beforeLength, afterLength);
    }

    @Override
    public boolean handleDeleteSurroundingTextInCodePoints(int beforeLength, int afterLength) {
        return keyboardInputController.handleDeleteSurroundingTextInCodePoints(beforeLength, afterLength);
    }
}
