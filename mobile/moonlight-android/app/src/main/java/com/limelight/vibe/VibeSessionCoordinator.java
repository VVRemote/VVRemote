package com.limelight.vibe;

import android.Manifest;
import android.app.Activity;
import android.os.Looper;
import android.view.ViewGroup;
import android.widget.Toast;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;
import androidx.core.app.ActivityCompat;

import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.binding.audio.AndroidAudioRenderer;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.preferences.StreamPrefContract;
import com.limelight.profiles.ProfilesManager;

import java.util.List;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.function.Consumer;

/** Owns a pinned VSP session. Only standalone sessions drive the decoder. */
public final class VibeSessionCoordinator {
    public static final int REQ_RECORD_AUDIO_PERMISSION = 4799;
    public static final int SIDECAR_ATTACH_APP_ID = 0;

    public enum SessionAttachMode { NONE, VSP_PRIMARY_STANDALONE, NV_PRIMARY_SIDECAR_ENHANCEMENT }

    public interface NativeConnectLauncher {
        long launch(@NonNull String serverAddr, long identityHandle, @NonNull String pinnedEd25519Hex,
                int appId, int width, int height, int fpsX100, int targetMaxBitrateKbps, @NonNull String catalogJson);
    }

    public static final class ReconfigureOutcome {
        public final boolean applied;
        public final int refreshTier, newMediaEpoch, recommendedHostDpiPercent;
        public ReconfigureOutcome(boolean applied, int refreshTier, int newMediaEpoch, int recommendedHostDpiPercent) {
            this.applied = applied; this.refreshTier = refreshTier;
            this.newMediaEpoch = newMediaEpoch; this.recommendedHostDpiPercent = recommendedHostDpiPercent;
        }
    }

    private final Activity activity;
    private final PreferenceConfiguration prefConfig;
    private final VibeEd25519IdentityManager identityManager;
    private final VibeDirectRaceCoordinator directRaceCoordinator;
    private final VibeDirectPathBootstrapper directPathBootstrapper = new VibeDirectPathBootstrapper();
    private final VibeDuplexMicController duplexMicController;
    private final VibeObservabilityController observabilityController;
    private final VibeMediaCapCatalog.CatalogSnapshot mediaCapabilities;
    private final VibeVsyncFramePacer vsyncFramePacer;
    private final VibeVideoReceiveLoop videoReceiveLoop;
    private final VibeAudioReceiveLoop audioReceiveLoop = new VibeAudioReceiveLoop();
    private final VibeSessionReconnectController reconnectController;
    private final VibeInputBridge inputBridge = new VibeInputBridge();

    private final Object lifecycleLock = new Object();
    private final AtomicBoolean autoBootstrapStarted = new AtomicBoolean(false);
    final SessionHandover handovers = new SessionHandover(this, lifecycleLock);

    private VibeLocalCursorOverlayView localCursorOverlay;
    @Nullable private volatile AndroidAudioRenderer attachedAudioRenderer;
    @Nullable private volatile VibeVideoReceiveLoop.FrameSink standaloneVideoSink;
    @Nullable private volatile Thread activeBootstrapThread;
    private volatile long activeVspClientHandle = 0L;
    private String boundServerKey = "";
    private volatile boolean sessionClosed = false;
    private volatile boolean destroyed = false;
    private volatile SessionAttachMode lastSessionAttachMode = SessionAttachMode.NONE;
    private int inFlightConnects = 0;
    private boolean pendingIdentityRelease = false;
    @Nullable private volatile NativeConnectLauncher connectLauncherOverrideForTest;
    @Nullable private volatile Runnable identityReleasedHookForTest;
    @Nullable private volatile Runnable securityAbortHookForTest;
    @Nullable private volatile Runnable onSecurityPinRejectedListener;
    @Nullable private volatile Runnable onSelfLoopbackRejectedListener;
    @Nullable private volatile java.util.function.LongConsumer onHostActionUnavailable;
    private volatile boolean privacyAvailable = true;
    private volatile boolean securityPinMismatchAborted = false;
    @Nullable private volatile Runnable suspendSessionCredential;
    private volatile boolean selfLoopbackAborted = false;
    private volatile boolean hostPrivacyCurtainEnabled;
    private volatile boolean hostPrivacyScreenEnabled;
    private volatile long confirmedPrivacyLock;
    private volatile int hostAudioOutputMode;

    private volatile String activeServerEndpoint = "";
    private volatile int activeTrackId = 0;
    private volatile VibeStreamProfile profile;
    public final VibeVideoPlan videoPlan = new VibeVideoPlan();
    private boolean lastHdrEnabled;
    private int lastChromaSubsampling = VibeMediaCapCatalog.CHROMA_420;

    public VibeSessionCoordinator(@NonNull Activity activity, @NonNull PreferenceConfiguration prefConfig,
            int initialWidth, int initialHeight) {
        this(activity, prefConfig, initialWidth, initialHeight, VibeVsyncFramePacer.resolveContextDisplayId(activity));
    }

    public VibeSessionCoordinator(@NonNull Activity activity, @NonNull PreferenceConfiguration prefConfig,
            int initialWidth, int initialHeight, int targetDisplayId) {
        this.activity = activity;
        this.prefConfig = prefConfig;
        this.identityManager = new VibeEd25519IdentityManager(activity);
        this.directRaceCoordinator = new VibeDirectRaceCoordinator(activity);
        this.duplexMicController = new VibeDuplexMicController(activity);
        this.observabilityController = new VibeObservabilityController(false);
        this.mediaCapabilities = VibeMediaCapCatalog.probe(activity);
        this.profile = new VibeStreamProfile(initialWidth, initialHeight,
                Math.max(3000, Math.round(prefConfig.fps * 100f)), Math.max(1500, prefConfig.bitrate));
        this.vsyncFramePacer = VibeVsyncFramePacer.fromContext(activity, targetDisplayId, profile.fpsX100);
        this.reconnectController = new VibeSessionReconnectController(activity);
        this.videoReceiveLoop = new VibeVideoReceiveLoop();
        this.videoReceiveLoop.setTransportEventsListener(reconnectController.events(this, directPathBootstrapper,
                () -> connectLauncherOverrideForTest != null));
        this.lastHdrEnabled = prefConfig.enableHdr;
        this.hostPrivacyCurtainEnabled = prefConfig.enableHostPrivacyCurtain;
        this.hostPrivacyScreenEnabled = prefConfig.enableHostPrivacyScreen;
        this.hostAudioOutputMode = prefConfig.audioOutputMode;
    }

    public static int computeRecommendedHostDpiScale(int width, int height, float androidDensity) {
        int shortEdge = Math.max(360, Math.min(width, height));
        float densityFactor = Math.max(1.0f, Math.min(4.0f, androidDensity));
        int rawScale = (width < height) ? Math.round(125f + (shortEdge / 1080f) * 50f * (densityFactor / 2.5f))
                : Math.round(100f + (shortEdge / 1440f) * 75f);
        return Math.max(100, Math.min(300, ((rawScale + 12) / 25) * 25));
    }

    public static int classifyClientDecoderRefreshTier(
            boolean geometryChanged, boolean hdrOrBitDepthChanged, boolean chromaChanged, boolean codecChanged) {
        if (codecChanged || hdrOrBitDepthChanged || chromaChanged) return VibeProtocolConstants.RECONFIG_TIER_SURFACE_CODEC_REINIT;
        return geometryChanged ? VibeProtocolConstants.RECONFIG_TIER_ADAPTIVE_CSD_IDR : VibeProtocolConstants.RECONFIG_TIER_PARAM_ONLY_PFRAME;
    }

    public void attachOverlayToRoot(@Nullable ViewGroup rootContainer) {
        if (rootContainer == null || localCursorOverlay != null) return;
        localCursorOverlay = new VibeLocalCursorOverlayView(activity);
        localCursorOverlay.setActiveTrackId(activeTrackId);
        localCursorOverlay.setUserEnabled(prefConfig.enableVspLocalHwCursor);
        rootContainer.addView(localCursorOverlay);
    }
    public void setPatchTarget(@Nullable android.view.View view) { videoReceiveLoop.setPatchTarget(view); }
    public void setGamepadFeedback(VibeVideoReceiveLoop.GamepadFeedback feedback) { videoReceiveLoop.gamepads = feedback; }
    @NonNull public String buildClientMediaCatalogJson() { return catalogFor(profile, null); }
    private String catalogFor(VibeStreamProfile requested, List<VibeMediaCapCatalog.VideoProfileEntry> offer) {
        return lastSessionAttachMode == SessionAttachMode.VSP_PRIMARY_STANDALONE
                ? com.limelight.binding.video.VspDecoderOptions.offer(mediaCapabilities, prefConfig, requested,
                        videoReceiveLoop.hasPatchTarget(), activity, offer) : mediaCapabilities.toJson();
    }

    public void setDirectCandidateHints(@Nullable List<String> lanOrPublicIpv6Hosts, @Nullable List<String> gatewayMappedWanHosts) {
        directPathBootstrapper.setDirectCandidateHints(lanOrPublicIpv6Hosts, gatewayMappedWanHosts);
    }

    public void setMeshEndpoint(@Nullable String ep) { directPathBootstrapper.setMeshEndpoint(ep); }
    @NonNull public String resolveEndpointForHandover() {
        if (isClosed()) return "";
        String resolved = directPathBootstrapper.resolveHandoverEndpoint(activity, directRaceCoordinator, activeServerEndpoint, getActiveVspClientHandle());
        if (isClosed()) return "";
        return resolved.isEmpty() ? activeServerEndpoint : resolved;
    }

    public void setConnectHooksForTest(@Nullable NativeConnectLauncher connectLauncherOverride,
            @Nullable Runnable identityReleasedHook) {
        this.connectLauncherOverrideForTest = connectLauncherOverride;
        this.identityReleasedHookForTest = identityReleasedHook;
    }
    public void setSecurityAbortHookForTest(@Nullable Runnable hook) { this.securityAbortHookForTest = hook; }
    public void setOnSecurityPinRejectedListener(@Nullable Runnable l) { this.onSecurityPinRejectedListener = l; }
    public void setOnSelfLoopbackRejectedListener(@Nullable Runnable l) { this.onSelfLoopbackRejectedListener = l; }
    public void setOnHostActionUnavailable(@Nullable java.util.function.LongConsumer l) { onHostActionUnavailable = l; }
    public void setOnTransportDisconnectedListener(@Nullable Runnable l) { reconnectController.setOnDisconnectedListener(l); }
    public void setOnHostDisconnectedListener(@Nullable Runnable l) { reconnectController.setHostDisconnectedListener(l); }
    public void setOnTransportRecoveredListener(@Nullable Runnable l) { reconnectController.setRecoveredListener(l); }
    public void setOnReconnectingNoticeListener(@Nullable Runnable l) { reconnectController.setOnReconnectingNoticeListener(l); }
    public boolean isReconnecting() { return reconnectController.isReconnecting(); }
    public boolean isHostUpdating() { return reconnectController.isHostUpdating(); }
    public void recoverUnresponsiveSession(long handle) {
        reconnectController.recover(this, handle, videoReceiveLoop, directPathBootstrapper,
                connectLauncherOverrideForTest != null);
    }
    public boolean isSecurityPinMismatchAborted() { return securityPinMismatchAborted; }
    public boolean isSelfLoopbackAborted() { return selfLoopbackAborted; }
    public boolean isClosed() { return sessionClosed || destroyed; }
    public int getInFlightConnectsForTest() { synchronized (lifecycleLock) { return inFlightConnects; } }
    public boolean isPendingIdentityReleaseForTest() { synchronized (lifecycleLock) { return pendingIdentityRelease; } }
    @NonNull public SessionAttachMode getLastSessionAttachMode() { return lastSessionAttachMode; }
    @NonNull public String pairWithManualPinOnce(@NonNull String serverAddr, @Nullable String prePinnedServerPubKeyHex,
            @NonNull VibeManualPinPairingGuard.ShortPinCredential credential, int defaultPermissionsMask) {
        return identityManager.pairWithManualPinOnce(serverAddr, prePinnedServerPubKeyHex, credential, defaultPermissionsMask);
    }
    public boolean tryAutoConnectPairedHostAsync(@Nullable String host, int baseHttpPort, @Nullable String pcUuid, int appId) {
        return tryAutoConnectPairedHostAsync(host, baseHttpPort, pcUuid, appId, false);
    }
    public boolean tryAutoConnectPairedHostAsync(@Nullable final String host, final int baseHttpPort,
            @Nullable final String pcUuid, final int appId, final boolean skipDuplicateAppLaunch) {
        if (isClosed() || !prefConfig.enableVspQuicTransport) return false;
        final VibeEd25519IdentityManager.PinnedHostRecord pinned = identityManager.findPinnedHostForSession(host, baseHttpPort, pcUuid);
        if (pinned == null || !VibeEd25519IdentityManager.isValidHex64(pinned.serverPubKeyHex)) return false;
        final String endpoint = VibeEd25519IdentityManager.resolveVspServerEndpoint(host, baseHttpPort, pinned);
        if (endpoint.isEmpty()) return false;
        this.activeServerEndpoint = endpoint;
        if (VibeNetworkPolicy.isSelfEd25519Loopback(identityManager.ensureIdentityPublicKeyHex(), pinned.serverPubKeyHex)) {
            handleSelfLoopbackRejectedAbort(endpoint);
            return true;
        }
        if (connectLauncherOverrideForTest == null && !VibeQuicNativeBridge.isNativeLoaded()) return false;
        final SessionAttachMode mode = skipDuplicateAppLaunch
                ? SessionAttachMode.NV_PRIMARY_SIDECAR_ENHANCEMENT : SessionAttachMode.VSP_PRIMARY_STANDALONE;
        final int effectiveAppId = skipDuplicateAppLaunch ? SIDECAR_ATTACH_APP_ID : appId;
        this.lastSessionAttachMode = mode;
        if (mode == SessionAttachMode.VSP_PRIMARY_STANDALONE) lastHdrEnabled = false;
        if (!autoBootstrapStarted.compareAndSet(false, true)) return true;
        suspendSessionCredential = skipDuplicateAppLaunch ? null : () -> identityManager.suspendRejectedPairing(pcUuid, pinned);
        Thread bootstrapThread = new Thread(() -> {
            try {
                if (isClosed() || Thread.currentThread().isInterrupted()) return;
                int vspPort = VibePhysicalNicStunProber.parseExplicitPortOrDefault(endpoint, VibeProtocolConstants.DEFAULT_VSP_QUIC_UDP_PORT);
                String launchEndpoint = directPathBootstrapper.resolveBootstrapEndpoint(
                        activity, directRaceCoordinator, endpoint, pinned.serverPubKeyHex, vspPort);
                if (isClosed() || Thread.currentThread().isInterrupted()) return;
                long handle = directPathBootstrapper.launch(this, launchEndpoint, pinned.serverPubKeyHex, effectiveAppId);
                if (handle > 0L) LimeLog.info("VSP/1.2 session bound (mode=" + mode + ", route="
                        + VspStreamRoute.describe(VspStreamRoute.read(handle)) + ")");
                else if (handle < 0L || securityPinMismatchAborted || selfLoopbackAborted) return;
                else if (!skipDuplicateAppLaunch && !isClosed()) reconnectController.notifyDisconnected(this);
                else if (!isClosed()) LimeLog.info("VSP/1.2 sidecar QUIC attach unavailable for " + launchEndpoint);
            } finally {
                synchronized (lifecycleLock) {
                    if (activeBootstrapThread == Thread.currentThread()) activeBootstrapThread = null;
                    if (activeVspClientHandle == 0L) autoBootstrapStarted.set(false);
                }
            }
        }, "Vsp-SessionBootstrap");
        bootstrapThread.setDaemon(true);
        synchronized (lifecycleLock) {
            if (isClosed()) return false;
            this.activeBootstrapThread = bootstrapThread;
        }
        bootstrapThread.start();
        return true;
    }

    private void handleSecurityPinRejectedAbort(@NonNull String endpoint) {
        if (isClosed()) return;
        securityPinMismatchAborted = true;
        Runnable suspend = suspendSessionCredential;
        if (suspend != null) suspend.run();
        bindActiveTransportHandle(0L, null);
        LimeLog.severe("VSP/1.2 Ed25519 mTLS pin/auth rejected for " + endpoint + "; failing closed!");
        dispatchTerminalAbortListener(onSecurityPinRejectedListener);
    }

    private void handleSelfLoopbackRejectedAbort(@NonNull String endpoint) {
        selfLoopbackAborted = true;
        bindActiveTransportHandle(0L, null);
        LimeLog.severe("VSP/1.2 self-loopback (-409) blocked for " + endpoint + "; aborting immediately!");
        dispatchTerminalAbortListener(onSelfLoopbackRejectedListener != null
                ? onSelfLoopbackRejectedListener : onSecurityPinRejectedListener);
    }

    private void dispatchTerminalAbortListener(@Nullable Runnable prodListener) {
        Runnable testAbortHook = securityAbortHookForTest;
        if (testAbortHook != null) testAbortHook.run();
        else if (prodListener != null) prodListener.run();
        else activity.runOnUiThread(activity::finish);
    }

    public long connectAndLaunchSession(@NonNull String serverAddr, @NonNull String pinnedServerEd25519Hex,
            int appId, @Nullable AndroidAudioRenderer audioRenderer) {
        String canonicalAddr = VibeNetworkPolicy.normalizeSocketEndpoint(serverAddr, VibeProtocolConstants.DEFAULT_VSP_QUIC_UDP_PORT);
        if (canonicalAddr.isEmpty()) return 0L;
        synchronized (lifecycleLock) {
            if (sessionClosed || destroyed || pendingIdentityRelease) return 0L;
            inFlightConnects++;
        }
        boolean releaseIdentityNow = false;
        try {
            this.activeServerEndpoint = canonicalAddr;
            reconnectController.recordSessionTarget(pinnedServerEd25519Hex, appId);
            if (VibeNetworkPolicy.isSelfEd25519Loopback(identityManager.ensureIdentityPublicKeyHex(), pinnedServerEd25519Hex)) {
                selfLoopbackAborted = true;
                return VibeProtocolConstants.CONNECT_ERR_SELF_LOOPBACK;
            }
            NativeConnectLauncher testLauncher = connectLauncherOverrideForTest;
            if (testLauncher == null && !VibeQuicNativeBridge.isNativeLoaded()) return 0L;
            VibeStreamProfile initial = (testLauncher == null && prefConfig.routeProfile != null)
                    ? prefConfig.routeProfile.forLaunch(activity, canonicalAddr, profile) : profile;
            List<VibeMediaCapCatalog.VideoProfileEntry> offer = new java.util.ArrayList<>();
            String catalogJson = catalogFor(initial, offer);
            if (testLauncher == null && appId != 0) catalogJson = directPathBootstrapper.prepareLaunch(activity, canonicalAddr, catalogJson);
            long identityHandle = (testLauncher != null) ? Math.max(1L, identityManager.getActiveNativeIdentityHandle())
                    : identityManager.getActiveNativeIdentityHandle();
            if (identityHandle <= 0L) return 0L;
            long handle = (testLauncher != null)
                    ? testLauncher.launch(canonicalAddr, identityHandle, pinnedServerEd25519Hex, appId,
                            initial.width, initial.height, initial.fpsX100, initial.bitrateKbps, catalogJson)
                    : VibeQuicNativeBridge.nativeConnectAndLaunchWithCatalog(canonicalAddr, identityHandle,
                            pinnedServerEd25519Hex, appId, initial.width, initial.height, initial.fpsX100, initial.bitrateKbps, catalogJson);
            if (handle == VibeProtocolConstants.CONNECT_ERR_SECURITY_PIN_REJECTED) { securityPinMismatchAborted = true; return handle; }
            if (handle == VibeProtocolConstants.CONNECT_ERR_SELF_LOOPBACK) { selfLoopbackAborted = true; return handle; }
            if (handle > 0L) {
                if (testLauncher == null) {
                    long hostMode = VibeQuicNativeBridge.nativeHostDisplayMode(handle);
                    profile = prefConfig.routeProfile != null
                            ? prefConfig.routeProfile.resolveConnected(activity, handle, hostMode, initial)
                            : initial.resolveHostMode(hostMode, prefConfig.followHostResolution, prefConfig.followHostFrameRate);
                    videoPlan.bindLaunch(handle, profile, offer);
                    syncHostPrivacyScreenFromPackedMode(hostMode, handle);
                }
                long staleHandleToClose = 0L;
                synchronized (lifecycleLock) {
                    if (sessionClosed || destroyed) { staleHandleToClose = handle; handle = 0L; } else {
                        boundServerKey = pinnedServerEd25519Hex;
                        bindActiveTransportHandle(handle, audioRenderer != null ? audioRenderer : attachedAudioRenderer);
                    }
                }
                if (staleHandleToClose > 0L) VibeQuicNativeBridge.closeSession(staleHandleToClose, testLauncher != null);
            }
            return handle;
        } finally {
            synchronized (lifecycleLock) {
                inFlightConnects = Math.max(0, inFlightConnects - 1);
                if (inFlightConnects == 0 && pendingIdentityRelease) {
                    pendingIdentityRelease = false;
                    releaseIdentityNow = true;
                }
            }
            if (releaseIdentityNow) releaseNativeIdentitySafely();
        }
    }

    @NonNull
    public VibeDirectRaceCoordinator.DirectRaceResult raceAndApplyDirectPath(
            @NonNull String serverEd25519Hex, @Nullable List<String> lanOrPublicIpv6Hosts,
            @Nullable List<String> gatewayMappedWanHosts, int vspQuicPort) {
        return handovers.race(serverEd25519Hex, lanOrPublicIpv6Hosts, gatewayMappedWanHosts, vspQuicPort);
    }

    private void releaseNativeIdentitySafely() {
        identityManager.releaseNativeHandle();
        Runnable hook = identityReleasedHookForTest;
        if (hook != null) hook.run();
    }
    public void setActiveServerEndpoint(@Nullable String ep) { this.activeServerEndpoint = ep != null ? ep : ""; }
    @NonNull public String getActiveServerEndpoint() { return activeServerEndpoint; }
    public long getActiveVspClientHandle() { return activeVspClientHandle; }
    public String serverKeyForHandle(long h) {
        synchronized (lifecycleLock) { return h > 0 && h == activeVspClientHandle && !isClosed() ? boundServerKey : ""; }
    }
    public long getActiveClientHandle() { return activeVspClientHandle; }
    public int getLastButtonFlags() { return inputBridge.getLastButtonFlags(); }
    public void clearButtonFlagsQuietly() { inputBridge.clearButtonFlagsQuietly(); }
    public boolean dispatchMouseButtonTransition(int mouseButtonIndex, boolean down) {
        return inputBridge.dispatchMouseButtonTransition(activeVspClientHandle, activeTrackId, mouseButtonIndex, down);
    }
    public boolean dispatchAbsoluteMouseNormalized(int normX65535, int normY65535) {
        return inputBridge.dispatchAbsoluteMouseNormalized(activeVspClientHandle, activeTrackId, normX65535, normY65535);
    }
    public boolean dispatchAbsoluteDrag(int x, int y, boolean leftDown) {
        return inputBridge.dispatchAbsoluteMouseNormalized(activeVspClientHandle, activeTrackId, x, y, leftDown);
    }
    @Nullable public VibeVideoReceiveLoop.FrameSink currentSink() {
        synchronized (lifecycleLock) { return standaloneVideoSink; }
    }
    public void attachStandaloneVideoSink(@Nullable VibeVideoReceiveLoop.FrameSink sink) {
        long handleToStart = 0L;
        synchronized (lifecycleLock) {
            if (sessionClosed || destroyed) return;
            this.standaloneVideoSink = sink;
            if (sink != null && activeVspClientHandle > 0L
                    && lastSessionAttachMode == SessionAttachMode.VSP_PRIMARY_STANDALONE) {
                handleToStart = activeVspClientHandle;
            }
        }
        if (sink == null) videoReceiveLoop.stop();
        else if (handleToStart > 0L) videoReceiveLoop.start(handleToStart, sink);
    }

    public void attachAudioRenderer(@Nullable AndroidAudioRenderer audioRenderer) {
        boolean shouldStartMic = false;
        long audioHandleToStart = 0L;
        synchronized (lifecycleLock) {
            if (sessionClosed || destroyed) return;
            this.attachedAudioRenderer = audioRenderer;
            this.duplexMicController.setDownlinkRenderer(audioRenderer);
            if (activeVspClientHandle > 0L && prefConfig.enableVspDuplexMic && VibeQuicNativeBridge.isMicUplinkActive(activeVspClientHandle)
                    && duplexMicController.hasRecordAudioPermission() && !duplexMicController.isRunning()) {
                shouldStartMic = true;
            }
            if (audioRenderer != null && activeVspClientHandle > 0L
                    && lastSessionAttachMode == SessionAttachMode.VSP_PRIMARY_STANDALONE) {
                audioHandleToStart = activeVspClientHandle;
            }
        }
        if (audioRenderer == null) audioReceiveLoop.stop();
        else if (audioHandleToStart > 0L) audioReceiveLoop.start(audioHandleToStart, audioRenderer, this::isLocalAudioPlaybackActive);
        if (shouldStartMic) duplexMicController.start();
    }

    public void bindActiveTransportHandle(long vspClientHandle, @Nullable AndroidAudioRenderer audioRenderer) {
        final long normalizedHandle = vspClientHandle > 0L ? vspClientHandle : 0L;
        boolean shouldStartMic = false, shouldStopMic = false, syncPrivacyCurtainOnConnect = false;
        VibeVideoReceiveLoop.FrameSink videoSinkToStart = null;
        AndroidAudioRenderer audioRendererToStart = null;
        synchronized (lifecycleLock) {
            if ((sessionClosed || destroyed) && normalizedHandle != 0L) return;
            if (audioRenderer != null) this.attachedAudioRenderer = audioRenderer;
            shouldStopMic = activeVspClientHandle != normalizedHandle;
            if (shouldStopMic) inputBridge.clearButtonFlagsQuietly();
            this.activeVspClientHandle = normalizedHandle;
            this.duplexMicController.setSessionBindingQuietly(normalizedHandle, this.attachedAudioRenderer);
            this.observabilityController.attachSession(normalizedHandle);
            if (normalizedHandle > 0L) {
                syncPrivacyCurtainOnConnect = !this.hostPrivacyScreenEnabled && this.hostPrivacyCurtainEnabled;
                if (prefConfig.enableVspDuplexMic && VibeQuicNativeBridge.isMicUplinkActive(normalizedHandle) && duplexMicController.hasRecordAudioPermission()) shouldStartMic = true;
                if (lastSessionAttachMode == SessionAttachMode.VSP_PRIMARY_STANDALONE) {
                    videoSinkToStart = standaloneVideoSink;
                    audioRendererToStart = this.attachedAudioRenderer;
                }
            } else {
                shouldStopMic = true;
            }
        }
        if (syncPrivacyCurtainOnConnect) VibeQuicNativeBridge.setHostPrivacyCurtain(normalizedHandle, true);
        if (normalizedHandle == 0L) {
            videoReceiveLoop.stop();
            audioReceiveLoop.stop();
        } else {
            if (videoSinkToStart != null) videoReceiveLoop.start(normalizedHandle, videoSinkToStart);
            if (audioRendererToStart != null) audioReceiveLoop.start(normalizedHandle, audioRendererToStart, this::isLocalAudioPlaybackActive);
        }
        if (shouldStopMic) duplexMicController.stop();
        if (shouldStartMic && !duplexMicController.negotiated()) activity.runOnUiThread(this::micUnavailable);
        else if (shouldStartMic) duplexMicController.start();
    }

    public int getBaseAudioOutputMode() { return hostAudioOutputMode; }
    public int getEffectiveAudioOutputMode() {
        return hostPrivacyScreenEnabled ? VibeProtocolConstants.AUDIO_OUTPUT_CONTROLLER : hostAudioOutputMode;
    }
    public boolean isLocalAudioPlaybackActive() {
        return getEffectiveAudioOutputMode() != VibeProtocolConstants.AUDIO_OUTPUT_HOST;
    }
    public int setHostAudioOutputMode(int mode, boolean persistScoped) {
        if (hostPrivacyScreenEnabled || mode < VibeProtocolConstants.AUDIO_OUTPUT_CONTROLLER
                || mode > VibeProtocolConstants.AUDIO_OUTPUT_BOTH) return getEffectiveAudioOutputMode();
        long handle = activeVspClientHandle;
        if (handle <= 0L || VibeQuicNativeBridge.setHostAudioOutputMode(handle, mode) != 0
                || handle != activeVspClientHandle) return getEffectiveAudioOutputMode();
        this.hostAudioOutputMode = mode;
        this.prefConfig.audioOutputMode = mode;
        this.prefConfig.playHostAudio = (mode != VibeProtocolConstants.AUDIO_OUTPUT_CONTROLLER);
        if (persistScoped) {
            ProfilesManager pm = ProfilesManager.getInstance();
            pm.writeScopedString(activity, StreamPrefContract.KEY_AUDIO_OUTPUT_MODE, PreferenceConfiguration.audioOutputModeToString(mode));
            pm.writeScopedBoolean(activity, StreamPrefContract.KEY_HOST_AUDIO, this.prefConfig.playHostAudio);
        }
        return getEffectiveAudioOutputMode();
    }

    public void syncHostPrivacyScreenFromPackedMode(long hostMode) {
        syncHostPrivacyScreenFromPackedMode(hostMode, activeVspClientHandle);
    }
    private void syncHostPrivacyScreenFromPackedMode(long hostMode, long handle) {
        privacyAvailable = (hostMode & VibeProtocolConstants.HOST_PRIVACY_UNSUPPORTED) == 0L;
        this.hostPrivacyScreenEnabled = (hostMode & VibeProtocolConstants.HOST_PRIVACY_LOCKED) != 0L;
        confirmedPrivacyLock = hostPrivacyScreenEnabled && privacyAvailable ? handle : 0;
    }

    public boolean canReleaseStartupPrivacy(long handle) {
        return handle > 0 && handle == confirmedPrivacyLock && handle == activeVspClientHandle
                && hostPrivacyScreenEnabled && privacyAvailable && !isClosed() && !isReconnecting();
    }

    public boolean releaseStartupPrivacy(long handle) {
        if (!canReleaseStartupPrivacy(handle) || VibeQuicNativeBridge.setHostPrivacyScreen(handle, false, false) != 0) return false;
        synchronized (lifecycleLock) {
            if (!canReleaseStartupPrivacy(handle)) return false;
            confirmedPrivacyLock = 0L;
            prefConfig.enableHostPrivacyScreen = hostPrivacyScreenEnabled = false;
            prefConfig.enableHostPrivacyCurtain = hostPrivacyCurtainEnabled = false;
            return true;
        }
    }
    public boolean isPrivacyAvailable() { return privacyAvailable; }
    public boolean isHostPrivacyScreenEnabled() { return hostPrivacyScreenEnabled; }
    public boolean isHostPrivacyCurtainBaseEnabled() { return hostPrivacyCurtainEnabled; }
    public boolean isHostPrivacyCurtainEnabled() { return hostPrivacyScreenEnabled || hostPrivacyCurtainEnabled; }
    public boolean setHostPrivacyCurtain(boolean enabled) { return setHostPrivacyCurtain(enabled, false); }
    public boolean toggleHostPrivacyCurtain(boolean persistScoped) {
        if (hostPrivacyScreenEnabled) return true;
        return setHostPrivacyCurtain(!hostPrivacyCurtainEnabled, persistScoped);
    }

    public boolean setHostPrivacyCurtain(boolean enabled, boolean persistScoped) {
        if (hostPrivacyScreenEnabled) return true;
        long handle = activeVspClientHandle;
        if (handle <= 0L || VibeQuicNativeBridge.setHostPrivacyCurtain(handle, enabled) != 0
                || handle != activeVspClientHandle) return hostPrivacyCurtainEnabled;
        this.hostPrivacyCurtainEnabled = enabled;
        this.prefConfig.enableHostPrivacyCurtain = enabled;
        if (persistScoped) ProfilesManager.getInstance().writeScopedBoolean(activity, StreamPrefContract.KEY_VSP_HOST_PRIVACY_CURTAIN, enabled);
        return enabled;
    }

    public boolean toggleHostPrivacyScreen(boolean persistScoped) { return setHostPrivacyScreen(!hostPrivacyScreenEnabled, persistScoped); }

    public boolean setHostPrivacyScreen(boolean enabled, boolean persistScoped) {
        long handle = activeVspClientHandle;
        if (handle <= 0L || VibeQuicNativeBridge.setHostPrivacyScreen(handle, enabled, hostPrivacyCurtainEnabled) != 0
                || handle != activeVspClientHandle) {
            return hostPrivacyScreenEnabled;
        }
        this.hostPrivacyScreenEnabled = enabled;
        this.prefConfig.enableHostPrivacyScreen = enabled;
        if (persistScoped) ProfilesManager.getInstance().writeScopedBoolean(activity, StreamPrefContract.KEY_VSP_HOST_PRIVACY_SCREEN, enabled);
        return enabled;
    }

    boolean detachLostHandleForReconnect(long lostHandle) {
        synchronized (lifecycleLock) {
            if (sessionClosed || destroyed || activeVspClientHandle != lostHandle) return false;
            activeVspClientHandle = 0L;
            duplexMicController.setSessionBindingQuietly(0L, null);
            observabilityController.attachSession(0L);
        }
        audioReceiveLoop.stop();
        duplexMicController.stop();
        return true;
    }

    long reconnectWithPinnedIdentity(@NonNull String endpoint, @NonNull String pinnedHex, int appId) {
        long h = connectAndLaunchSession(endpoint, pinnedHex, appId, attachedAudioRenderer);
        if (h == VibeProtocolConstants.CONNECT_ERR_SECURITY_PIN_REJECTED) handleSecurityPinRejectedAbort(endpoint);
        else if (h == VibeProtocolConstants.CONNECT_ERR_SELF_LOOPBACK) handleSelfLoopbackRejectedAbort(endpoint);
        else if (VibeProtocolConstants.hostActionUnavailable(h)) {
            java.util.function.LongConsumer listener = onHostActionUnavailable;
            if (listener != null) dispatchTerminalAbortListener(() -> listener.accept(h));
        }
        return h;
    }

    public int confirmHardwareLtrDecoded(int trackId, int ltrSlot, int frameId) {
        long handle = activeVspClientHandle;
        return handle <= 0L ? -1 : VibeQuicNativeBridge.confirmHardwareLtrDecoded(handle, trackId, ltrSlot, frameId);
    }
    @NonNull public VibeMediaCapCatalog.CatalogSnapshot getMediaCapabilities() { return mediaCapabilities; }
    @NonNull public VibeEd25519IdentityManager getIdentityManager() { return identityManager; }
    @NonNull public VibeDirectRaceCoordinator getDirectRaceCoordinator() { return directRaceCoordinator; }
    @NonNull public VibeObservabilityController getObservabilityController() { return observabilityController; }
    @NonNull public VibeDuplexMicController getDuplexMicController() { return duplexMicController; }
    @NonNull public VibeVsyncFramePacer getVsyncFramePacer() { return vsyncFramePacer; }
    @NonNull public VibeVideoReceiveLoop getVideoReceiveLoop() { return videoReceiveLoop; }
    @Nullable public VibeLocalCursorOverlayView getLocalCursorOverlay() { return localCursorOverlay; }
    public int getLastChromaSubsampling() { return lastChromaSubsampling; }
    public VibeStreamProfile getStreamProfile() { return profile; }
    public boolean isSingleSessionRelayAllowed() { return directPathBootstrapper.relayGranted(); }

    public boolean onDisplayGeometryOrRateChanged(boolean inPictureInPictureMode, int newWidth, int newHeight, int newFpsX100) {
        if (inPictureInPictureMode || newWidth <= 0 || newHeight <= 0) return false;
        VibeStreamProfile old = profile;
        VibeStreamProfile next = new VibeStreamProfile(newWidth, newHeight, newFpsX100 > 0 ? newFpsX100 : old.fpsX100, old.bitrateKbps);
        return (!old.sameSize(next) || old.fpsX100 != next.fpsX100) && reconfigureStreamProfile(next).applied;
    }
    public ReconfigureOutcome reconfigureStreamProfile(@NonNull VibeStreamProfile next) {
        return reconfigure(activeTrackId, next, lastHdrEnabled, lastChromaSubsampling, next.changeReason(profile));
    }
    @NonNull public ReconfigureOutcome reconfigureStreamProfile(
            int trackId, int newWidth, int newHeight, int newFpsX100, boolean enableHdr10, int chromaSubsampling, int reason) {
        VibeStreamProfile old = profile;
        return reconfigure(trackId, new VibeStreamProfile(newWidth, newHeight,
                newFpsX100 > 0 ? newFpsX100 : old.fpsX100, old.bitrateKbps), enableHdr10, chromaSubsampling, reason);
    }

    private synchronized ReconfigureOutcome reconfigure(int trackId, VibeStreamProfile next,
            boolean enableHdr10, int chromaSubsampling, int reason) {
        if (lastSessionAttachMode == SessionAttachMode.VSP_PRIMARY_STANDALONE) {
            enableHdr10 = false; chromaSubsampling = VibeMediaCapCatalog.CHROMA_420;
        }
        boolean geomChanged = !next.sameSize(profile), hdrChanged = enableHdr10 != lastHdrEnabled;
        int targetChroma = chromaSubsampling > 0 ? chromaSubsampling : lastChromaSubsampling;
        int expectedTier = classifyClientDecoderRefreshTier(geomChanged, hdrChanged, targetChroma != lastChromaSubsampling, false);
        int targetDpi = computeRecommendedHostDpiScale(next.width, next.height, activity.getResources().getDisplayMetrics().density);
        long handle = activeVspClientHandle;
        if (isClosed() || !next.canApply() || ((geomChanged || next.fpsX100 != profile.fpsX100) && !videoPlan.canResize(next))) {
            return new ReconfigureOutcome(false, expectedTier, -1, targetDpi);
        }
        int packed = next.submit(handle, Math.max(0, trackId), enableHdr10, targetChroma, 0, reason);
        if (handle == 0 && lastSessionAttachMode == SessionAttachMode.NONE) {
            lastChromaSubsampling = targetChroma;
            return new ReconfigureOutcome(false, expectedTier, 1, targetDpi);
        }
        if (packed <= 0 || handle != activeVspClientHandle || isClosed()) return new ReconfigureOutcome(false, expectedTier, -1, targetDpi);
        activeTrackId = Math.max(0, trackId);
        if (localCursorOverlay != null) activity.runOnUiThread(() -> localCursorOverlay.setActiveTrackId(activeTrackId));
        lastHdrEnabled = enableHdr10; lastChromaSubsampling = targetChroma; profile = next;
        if (connectLauncherOverrideForTest == null) videoPlan.bind(handle, next);
        return new ReconfigureOutcome(true, VibeQuicNativeBridge.unpackRefreshTier(packed), VibeQuicNativeBridge.unpackMediaEpoch(packed), targetDpi);
    }

    public int setSingleSessionRelayAllowed(boolean allowRelay, int maxRelayBitrateKbps) {
        return setSingleSessionRelayAllowed(allowRelay, maxRelayBitrateKbps, false);
    }
    public int setSingleSessionRelayAllowed(boolean allowRelay, int maxRelayBitrateKbps, boolean anyDirectOrEasyTierP2pAlive) {
        boolean permitted = VibeNetworkPolicy.isRelayPathPermitted(anyDirectOrEasyTierP2pAlive,
                allowRelay, VibeProtocolConstants.ROUTE_COST_RELAY_MIN) && VibeDirectPathBootstrapper.relayEligible(activity);
        int cap = maxRelayBitrateKbps > 0 ? maxRelayBitrateKbps : VibeProtocolConstants.DEFAULT_RELAY_MAX_BITRATE_KBPS;
        long handle = activeVspClientHandle;
        int accepted = (handle > 0L && VibeQuicNativeBridge.isNativeLoaded())
                ? VibeQuicNativeBridge.nativeSetRelayPolicy(handle, permitted, cap) : (permitted ? cap : 0);
        if (accepted >= 0 && handle == activeVspClientHandle && !isClosed()) directPathBootstrapper.rememberGrant(permitted);
        return accepted;
    }
    public boolean canDispatchNativeTouchFrames() { return activeVspClientHandle > 0L && VibeQuicNativeBridge.isTouchFrameDispatchAvailable(); }
    public boolean dispatchTouchFrame(long clientTsUs, int contactCount, @NonNull byte[] packedBatch16Plus48N) {
        return inputBridge.dispatchTouchFrame(activeVspClientHandle, activeTrackId, clientTsUs, contactCount, packedBatch16Plus48N);
    }
    public boolean dispatchRelativeMouseAndKey(int dx, int dy, int buttonFlags, boolean edgeIsDown, int vkCode) {
        return dispatchPointerKeyAndWheel(dx, dy, 0, 0, buttonFlags, edgeIsDown, vkCode, com.limelight.utils.WindowsVkConstants.hasValidExtendedE0HighBits(vkCode));
    }
    public boolean dispatchRelativeMouseAndKey(int dx, int dy, int buttonFlags, boolean edgeIsDown, int vkCode, boolean extendedE0) {
        return dispatchPointerKeyAndWheel(dx, dy, 0, 0, buttonFlags, edgeIsDown, vkCode, extendedE0);
    }
    public boolean dispatchPointerKeyAndWheel(int dx, int dy, int wheelV, int wheelH, int buttonFlags,
            boolean edgeIsDown, int vkCode, boolean extendedE0) {
        return inputBridge.dispatchPointerKeyAndWheel(activeVspClientHandle, activeTrackId, dx, dy, wheelV, wheelH, buttonFlags, edgeIsDown, vkCode, extendedE0);
    }
    public int getCumulativeMouseX() { return inputBridge.getCumulativeMouseX(); }
    public int getCumulativeMouseY() { return inputBridge.getCumulativeMouseY(); }
    public boolean sendTouchCancelAllSync() { return inputBridge.sendTouchCancelAllSync(activeVspClientHandle, activeTrackId); }
    public boolean sendKeyAllUpSync() { return inputBridge.sendKeyAllUpSync(activeVspClientHandle, activeTrackId); }

    public void onWindowFocusLostOrBackground() {
        duplexMicController.stop();
        inputBridge.sendFocusLossCancelAndKeyAllUp(activeVspClientHandle, activeTrackId);
    }

    public void onWindowFocusRegainedOrForeground() {
        boolean shouldResumeMic;
        long handleToRepair;
        synchronized (lifecycleLock) {
            handleToRepair = (!sessionClosed && !destroyed) ? activeVspClientHandle : 0L;
            shouldResumeMic = handleToRepair > 0L && prefConfig.enableVspDuplexMic && VibeQuicNativeBridge.isMicUplinkActive(handleToRepair)
                    && duplexMicController.hasRecordAudioPermission() && !duplexMicController.isRunning();
        }
        if (handleToRepair > 0L && VibeQuicNativeBridge.isNativeLoaded()) {
            try { VibeQuicNativeBridge.nativeRequestVideoRepair(handleToRepair); } catch (Throwable ignored) { }
        }
        if (shouldResumeMic) duplexMicController.start();
    }

    public boolean onRecordAudioPermissionResult(boolean granted, boolean persistScoped) {
        if (granted && (isClosed() || !VibeQuicNativeBridge.isMicUplinkActive(activeVspClientHandle) || !duplexMicController.start())) return false;
        if (!granted) duplexMicController.stop();
        prefConfig.enableVspDuplexMic = granted;
        if (persistScoped) ProfilesManager.getInstance().writeScopedBoolean(activity, StreamPrefContract.KEY_VSP_DUPLEX_MIC, granted);
        return granted;
    }

    public void applyWireCursorShape(int trackId, long shapeHash, boolean visible, int standardKind,
            int width, int height, int hotspotX, int hotspotY, @Nullable byte[] pixelsRgba) {
        if (localCursorOverlay == null || isClosed()) return;
        Runnable applyAction = () -> {
            if (!isClosed() && localCursorOverlay != null) {
                localCursorOverlay.applyWireCursorShapeMessage(trackId, shapeHash, visible, standardKind, width, height, hotspotX, hotspotY, pixelsRgba);
            }
        };
        if (Looper.myLooper() == Looper.getMainLooper()) applyAction.run();
        else activity.runOnUiThread(applyAction);
    }

    public void onPointerMotion(float viewX, float viewY) {
        if (localCursorOverlay != null && localCursorOverlay.isUserEnabled()) localCursorOverlay.updatePointerPosition(viewX, viewY);
    }
    public void setLocalCursorOverlayEnabled(boolean enabled) {
        if (localCursorOverlay != null) localCursorOverlay.setUserEnabled(enabled && prefConfig.enableVspLocalHwCursor);
    }
    public boolean isDuplexMicActive() { return activeVspClientHandle > 0L && prefConfig.enableVspDuplexMic && duplexMicController.isRunning(); }

    private void micUnavailable() {
        if (!isClosed()) Toast.makeText(activity, R.string.vsp_mic_unavailable, Toast.LENGTH_LONG).show();
    }
    public boolean toggleDuplexMic(boolean persistScoped) {
        if (isDuplexMicActive()) return onRecordAudioPermissionResult(false, persistScoped);
        if (isClosed() || activeVspClientHandle <= 0L) return false;
        if (!duplexMicController.negotiated() || !VibeQuicNativeBridge.isMicUplinkActive(activeVspClientHandle)) { micUnavailable(); return false; }
        if (!duplexMicController.hasRecordAudioPermission()) {
            ActivityCompat.requestPermissions(activity, new String[]{Manifest.permission.RECORD_AUDIO}, REQ_RECORD_AUDIO_PERMISSION);
            Toast.makeText(activity, R.string.vsp_mic_permission_required, Toast.LENGTH_LONG).show();
            return false;
        }
        return onRecordAudioPermissionResult(true, persistScoped);
    }
    public boolean isWireObservabilityEnabled() { return observabilityController.isWireTimestampsEnabled(); }
    @Nullable public VibeObservabilityController.E2eDiagnosticReport sampleDiagnostics(int qUs, int dUs) {
        if (!observabilityController.isWireTimestampsEnabled()) return null;
        return observabilityController.pollDiagnosticReport(qUs, dUs, Math.max(1_000, Math.round(100_000_000f / Math.max(100, profile.fpsX100))));
    }
    public boolean trySendImeUtf8Quietly(@NonNull String utf8Text) {
        return inputBridge.enqueueImeUtf8Commit(activeVspClientHandle, utf8Text);
    }
    public void showUtf8ImeCommitDialog(@Nullable Consumer<String> fb) {
        VibeImeDialogHelper.showCommitDialog(activity, text -> commitUtf8Text(text, fb));
    }
    public boolean commitUtf8Text(@NonNull String utf8Text, @Nullable Consumer<String> fb) {
        if (utf8Text.isEmpty()) return false;
        if (!trySendImeUtf8Quietly(utf8Text)) { if (fb == null) return false; fb.accept(utf8Text); }
        Toast.makeText(activity, R.string.vsp_ime_committed_toast, Toast.LENGTH_SHORT).show();
        return true;
    }

    public void onAbruptTransportDrop() { stopTransport(false); }
    public void close() { stopTransport(true); }

    private void stopTransport(boolean graceful) {
        final long handle;
        final Thread bootstrapToInterrupt;
        synchronized (lifecycleLock) {
            sessionClosed = true;
            directPathBootstrapper.rememberGrant(false);
            bootstrapToInterrupt = activeBootstrapThread;
            activeBootstrapThread = null;
            handle = activeVspClientHandle;
            activeVspClientHandle = 0L;
            duplexMicController.setSessionBindingQuietly(0L, null);
            observabilityController.attachSession(0L);
        }
        if (bootstrapToInterrupt != null) bootstrapToInterrupt.interrupt();
        reconnectController.cancel();
        directPathBootstrapper.close();
        if (graceful) VibeQuicNativeBridge.closeSession(handle, connectLauncherOverrideForTest != null);
        else VibeQuicNativeBridge.dropSessionAbrupt(handle, connectLauncherOverrideForTest != null);
        directRaceCoordinator.cancelActiveRaces();
        videoReceiveLoop.stop();
        audioReceiveLoop.stop();
        videoPlan.close();
        duplexMicController.stop();
    }

    public void destroy() {
        close();
        audioReceiveLoop.resetRendererBinding();
        final boolean releaseIdentityNow;
        synchronized (lifecycleLock) {
            destroyed = true;
            attachedAudioRenderer = null;
            standaloneVideoSink = null;
            pendingIdentityRelease = inFlightConnects > 0;
            releaseIdentityNow = !pendingIdentityRelease;
        }
        vsyncFramePacer.release();
        if (localCursorOverlay != null) localCursorOverlay.clearCursorCache();
        if (releaseIdentityNow) releaseNativeIdentitySafely();
    }
}
