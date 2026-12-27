package com.limelight.nvstream;

import static java.lang.Thread.sleep;

import android.app.ActivityManager;
import android.content.Context;
import android.net.ConnectivityManager;
import android.net.IpPrefix;
import android.net.LinkProperties;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.net.NetworkInfo;
import android.net.RouteInfo;
import android.os.Build;

import java.io.IOException;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.net.Socket;
import java.nio.ByteBuffer;
import java.security.NoSuchAlgorithmException;
import java.security.SecureRandom;
import java.security.cert.X509Certificate;
import java.util.Objects;
import java.util.concurrent.Semaphore;
import java.util.concurrent.atomic.AtomicBoolean;

import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;

import org.xmlpull.v1.XmlPullParserException;

import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.diagnostics.LogSubsystem;
import com.limelight.easytier.EasyTierController;
import com.limelight.easytier.EasyTierLoopbackRegistry;
import com.limelight.nvstream.av.audio.AudioRenderer;
import com.limelight.nvstream.av.video.VideoDecoderRenderer;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.HostHttpResponseException;
import com.limelight.nvstream.http.LimelightCryptoProvider;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.http.NvHTTP;
import com.limelight.nvstream.http.PairingManager;
import com.limelight.nvstream.http.ServerInfoXmlParser;
import com.limelight.nvstream.input.MouseButtonPacket;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.utils.NetHelper;

/**
 * Legacy GameStream / Sunshine / Vibepollo {@code NvHTTP + RTSP + MoonBridge} connection manager.
 *
 * <p>Integrates with {@link EasyTierController} in both {@code 127.26.x.y} loopback-alias mode and
 * Route A+ zero-TUN virtual-IP mode ({@code 10.144.144.x}): caps negotiated RTP payload size to
 * {@link com.limelight.easytier.EasyTierConfig#optimalStreamPacketSize()} ({@code 1312 B} default)
 * to prevent outer tunnel UDP fragmentation, registers active tunnel stream tokens so one-shot
 * relay policy reverts cleanly after teardown, probes local TCP readiness strictly when targeting a
 * loopback listener ({@link EasyTierLoopbackRegistry#isLoopbackAddress(String)}), and rewrites
 * host-returned RTSP session URLs to the active tunnel target.</p>
 */
public class NvConnection {
    private final LimelightCryptoProvider cryptoProvider;
    private final String uniqueId;
    private final ConnectionContext context;
    private static final Semaphore connectionAllowed = new Semaphore(1);
    private final boolean isMonkey;
    private final Context appContext;
    private final boolean isEasyTierTunnel;
    private volatile EasyTierController.StreamSessionHandle easyTierSessionHandle;
    private final AtomicBoolean easyTierSessionCleanupNotified = new AtomicBoolean(false);
    private volatile boolean stopped = false;
    private volatile NvHTTP activeHttp;
    private volatile Thread startWorkerThread;
    private final AtomicBoolean permitHeld = new AtomicBoolean(false);
    private final AtomicBoolean nativeBridgeActive = new AtomicBoolean(false);
    private final AtomicBoolean stopExecuted = new AtomicBoolean(false);

    public NvConnection(Context appContext, ComputerDetails.AddressTuple host, int httpsPort, String uniqueId,
            StreamConfiguration config, LimelightCryptoProvider cryptoProvider, X509Certificate serverCert) {
        this.appContext = appContext;
        this.cryptoProvider = cryptoProvider;
        this.uniqueId = uniqueId;

        this.context = new ConnectionContext();
        this.context.serverAddress = host;
        this.context.httpsPort = httpsPort;
        this.context.streamConfig = config;
        this.context.serverCert = serverCert;

        this.context.riKey = generateRiAesKey();
        this.context.riKeyId = generateRiKeyId();

        this.isMonkey = ActivityManager.isUserAMonkey();
        this.isEasyTierTunnel = appContext != null && host != null
                && EasyTierController.getInstance(appContext).isActiveManagedTunnelHost(host.address);
    }

    private void notifyEasyTierStreamEndedOnce() {
        if (isEasyTierTunnel && appContext != null && easyTierSessionCleanupNotified.compareAndSet(false, true)) {
            EasyTierController.getInstance(appContext).onTunnelStreamEnded(easyTierSessionHandle);
        }
    }

    private static SecretKey generateRiAesKey() {
        try {
            KeyGenerator keyGen = KeyGenerator.getInstance("AES");
            keyGen.init(128);
            return keyGen.generateKey();
        } catch (NoSuchAlgorithmException e) {
            LimeLog.error(LogSubsystem.NVSTREAM, "NV_AES_KEYGEN_FAILED", "AES KeyGenerator unavailable", e);
            throw new RuntimeException(e);
        }
    }

    private static int generateRiKeyId() {
        return new SecureRandom().nextInt();
    }

    public void stop() {
        stopped = true;

        NvHTTP http = activeHttp;
        if (http != null) {
            http.cancelPendingRequests();
        }

        Thread worker = startWorkerThread;
        if (worker != null && worker != Thread.currentThread()) {
            worker.interrupt();
        }

        if (nativeBridgeActive.get() || permitHeld.get()) {
            MoonBridge.interruptConnection();
        }

        if (stopExecuted.compareAndSet(false, true)) {
            synchronized (MoonBridge.class) {
                if (permitHeld.get()) {
                    nativeBridgeActive.set(false);
                    MoonBridge.stopConnection();
                    MoonBridge.cleanupBridge();
                }
                if (permitHeld.compareAndSet(true, false)) {
                    connectionAllowed.release();
                }
            }
        }

        notifyEasyTierStreamEndedOnce();
    }

    private void waitForEasyTierLoopbackReady(long timeoutMs) {
        String host = context.serverAddress != null ? context.serverAddress.address : null;
        if (!isEasyTierTunnel || !EasyTierLoopbackRegistry.isLoopbackAddress(host)) {
            return;
        }
        int probePort = context.httpsPort > 0 ? context.httpsPort
                : (context.serverAddress.port > 0 ? context.serverAddress.port : StreamPortProfile.DEFAULT_HTTP_PORT);
        long startMs = android.os.SystemClock.uptimeMillis();
        long deadline = startMs + timeoutMs;
        while (!stopped && android.os.SystemClock.uptimeMillis() < deadline) {
            try (Socket s = new Socket()) {
                s.connect(new InetSocketAddress(host, probePort), 120);
                return;
            } catch (IOException ignored) {
                try {
                    sleep(60);
                } catch (InterruptedException ie) {
                    Thread.currentThread().interrupt();
                    return;
                }
            }
        }
        if (!stopped) {
            long waited = android.os.SystemClock.uptimeMillis() - startMs;
            LimeLog.warn(LogSubsystem.EASYTIER, "ET_LOOPBACK_WAIT_TIMEOUT",
                    "EasyTier loopback forward " + host + ":" + probePort + " did not accept TCP probe within " + waited + "ms");
        }
    }

    private InetAddress resolveServerAddress() throws IOException {
        if (NetHelper.isNumericIpLiteral(context.serverAddress.address)) {
            return InetAddress.getByName(context.serverAddress.address);
        }
        InetAddress[] addrs = InetAddress.getAllByName(context.serverAddress.address);
        for (InetAddress addr : addrs) {
            try (Socket s = new Socket()) {
                s.setSoLinger(true, 0);
                s.connect(new InetSocketAddress(addr, context.serverAddress.port), 1000);
                return addr;
            } catch (IOException e) {
                LimeLog.warnRateLimited("resolve_addr:" + addr.getHostAddress(), LogSubsystem.NET_HTTP,
                        "NV_RESOLVE_PROBE_FAILED", "Address reachability probe failed for " + addr.getHostAddress(), e);
            }
        }

        if (addrs.length > 0) {
            return addrs[0];
        } else {
            throw new IOException("No addresses found for " + context.serverAddress);
        }
    }

    private int detectServerConnectionType() {
        if (isEasyTierTunnel) {
            return StreamConfiguration.STREAM_CFG_REMOTE;
        }

        ConnectivityManager connMgr = (ConnectivityManager) appContext.getSystemService(Context.CONNECTIVITY_SERVICE);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            Network activeNetwork = connMgr.getActiveNetwork();
            if (activeNetwork != null) {
                NetworkCapabilities netCaps = connMgr.getNetworkCapabilities(activeNetwork);
                if (netCaps != null) {
                    if (netCaps.hasTransport(NetworkCapabilities.TRANSPORT_VPN) ||
                            !netCaps.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN)) {
                        return StreamConfiguration.STREAM_CFG_REMOTE;
                    } else if (netCaps.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR)) {
                        return StreamConfiguration.STREAM_CFG_REMOTE;
                    }
                }

                LinkProperties linkProperties = connMgr.getLinkProperties(activeNetwork);
                if (linkProperties != null) {
                    InetAddress serverAddress;
                    try {
                        serverAddress = resolveServerAddress();
                    } catch (IOException e) {
                        LimeLog.warn(LogSubsystem.NET_HTTP, "NV_ROUTE_RESOLVE_FAILED",
                                "Failed to resolve server address during connection type detection", e);
                        return StreamConfiguration.STREAM_CFG_AUTO;
                    }

                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                        IpPrefix nat64Prefix = linkProperties.getNat64Prefix();
                        if (nat64Prefix != null && nat64Prefix.contains(serverAddress)) {
                            return StreamConfiguration.STREAM_CFG_REMOTE;
                        }
                    }

                    for (RouteInfo route : linkProperties.getRoutes()) {
                        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU && route.getType() != RouteInfo.RTN_UNICAST) {
                            continue;
                        }

                        if (route.matches(serverAddress)) {
                            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                                if (!route.hasGateway()) {
                                    return StreamConfiguration.STREAM_CFG_LOCAL;
                                }
                            } else {
                                InetAddress gateway = route.getGateway();
                                if (gateway == null || gateway.isAnyLocalAddress()) {
                                    return StreamConfiguration.STREAM_CFG_LOCAL;
                                }
                            }
                        }
                    }
                }
            }
        } else {
            NetworkInfo activeNetworkInfo = connMgr.getActiveNetworkInfo();
            if (activeNetworkInfo != null) {
                switch (activeNetworkInfo.getType()) {
                    case ConnectivityManager.TYPE_VPN:
                    case ConnectivityManager.TYPE_MOBILE:
                    case ConnectivityManager.TYPE_MOBILE_DUN:
                    case ConnectivityManager.TYPE_MOBILE_HIPRI:
                    case ConnectivityManager.TYPE_MOBILE_MMS:
                    case ConnectivityManager.TYPE_MOBILE_SUPL:
                    case ConnectivityManager.TYPE_WIMAX:
                        return StreamConfiguration.STREAM_CFG_REMOTE;
                }
            }
        }

        return StreamConfiguration.STREAM_CFG_AUTO;
    }

    private boolean startApp() throws XmlPullParserException, IOException {
        NvHTTP h = new NvHTTP(context.serverAddress, context.httpsPort, uniqueId, context.serverCert, cryptoProvider);
        activeHttp = h;
        if (stopped) {
            h.cancelPendingRequests();
            return false;
        }

        String serverInfo = h.getServerInfo(true);
        ServerInfoXmlParser.Snapshot snap = ServerInfoXmlParser.parse(serverInfo);

        context.serverAppVersion = snap.appVersion;
        if (context.serverAppVersion == null) {
            context.connListener.displayMessage("Server version malformed");
            return false;
        }

        ComputerDetails details = snap.toComputerDetails(
                context.serverAddress != null && context.serverAddress.port > 0
                        ? context.serverAddress.port
                        : StreamPortProfile.DEFAULT_HTTP_PORT
        );
        context.isNvidiaServerSoftware = details.nvidiaServer;
        context.serverGfeVersion = snap.gfeVersion;

        if (details.pairState != PairingManager.PairState.PAIRED) {
            context.connListener.displayMessage("Device not paired with computer");
            return false;
        }

        context.serverCodecModeSupport = (int) snap.serverCodecModeSupport;

        context.negotiatedHdr = (context.streamConfig.getSupportedVideoFormats() & MoonBridge.VIDEO_FORMAT_MASK_10BIT) != 0;
        if ((context.serverCodecModeSupport & 0x20200) == 0 && context.negotiatedHdr) {
            context.connListener.displayTransientMessage(appContext.getString(R.string.vv_host_hdr_unavailable));
            context.negotiatedHdr = false;
        }

        if ((context.streamConfig.getWidth() > 4096 || context.streamConfig.getHeight() > 4096) &&
                (snap.serverCodecModeSupport & 0x200) == 0 && context.isNvidiaServerSoftware) {
            context.connListener.displayMessage("Your host PC does not support streaming at resolutions above 4K.");
            return false;
        } else if ((context.streamConfig.getWidth() > 4096 || context.streamConfig.getHeight() > 4096) &&
                (context.streamConfig.getSupportedVideoFormats() & ~MoonBridge.VIDEO_FORMAT_MASK_H264) == 0) {
            context.connListener.displayMessage("Your streaming device must support HEVC or AV1 to stream at resolutions above 4K.");
            return false;
        } else if (context.streamConfig.getHeight() >= 2160 && !snap.supports4K()) {
            context.connListener.displayTransientMessage(appContext.getString(R.string.vv_host_update_for_4k));
            context.negotiatedWidth = 1920;
            context.negotiatedHeight = 1080;
        } else {
            context.negotiatedWidth = context.streamConfig.getWidth();
            context.negotiatedHeight = context.streamConfig.getHeight();
        }

        if (context.streamConfig.getRemote() == StreamConfiguration.STREAM_CFG_AUTO) {
            context.negotiatedRemoteStreaming = detectServerConnectionType();
            context.negotiatedPacketSize =
                    context.negotiatedRemoteStreaming == StreamConfiguration.STREAM_CFG_REMOTE
                            ? StreamPortProfile.WAN_SAFE_PACKET_SIZE
                            : context.streamConfig.getMaxPacketSize();
        } else {
            context.negotiatedRemoteStreaming = context.streamConfig.getRemote();
            context.negotiatedPacketSize = context.streamConfig.getMaxPacketSize();
        }

        if (isEasyTierTunnel) {
            int optimalPacketSize = EasyTierController.getInstance(appContext).getConfig().optimalStreamPacketSize();
            context.negotiatedRemoteStreaming = StreamConfiguration.STREAM_CFG_REMOTE;
            context.negotiatedPacketSize = Math.min(context.streamConfig.getMaxPacketSize(), optimalPacketSize);
        }

        NvApp app = context.streamConfig.getApp();

        if (!context.streamConfig.getApp().isInitialized()) {
            LimeLog.info("Using deprecated app lookup method - Please specify an app ID in your StreamConfiguration instead");
            app = h.getAppByName(context.streamConfig.getApp().getAppName());
            if (app == null) {
                context.connListener.displayMessage(appContext.getString(R.string.vv_host_app_missing,
                        context.streamConfig.getApp().getAppName()));
                return false;
            }
        }

        int runningGameId = details.runningGameId;
        String runningGameUuid = details.runningGameUUID;
        if (runningGameId != 0 || (runningGameUuid != null && !runningGameUuid.isEmpty())) {
            try {
                if (runningGameId == app.getAppId() || Objects.equals(runningGameUuid, app.getAppUUID())) {
                    if (!h.launchApp(context, "resume", app.getAppUUID(), app.getAppId(), context.negotiatedHdr)) {
                        context.connListener.displayMessage("Failed to resume existing session");
                        return false;
                    }
                } else if (Objects.equals(NvApp.REMOTE_INPUT_UUID, app.getAppUUID())) {
                    return launchNotRunningApp(h, context);
                } else {
                    return quitAndLaunch(h, context);
                }
            } catch (HostHttpResponseException e) {
                if (e.getErrorCode() == 470) {
                    context.connListener.displayMessage("This session wasn't started by this device," +
                            " so it cannot be resumed. End streaming on the original " +
                            "device or the PC itself and try again. (Error code: " + e.getErrorCode() + ")");
                    return false;
                } else if (e.getErrorCode() == 525) {
                    context.connListener.displayMessage("The application is minimized. Resume it on the PC manually or " +
                            "quit the session and start streaming again.");
                    return false;
                } else {
                    throw e;
                }
            }

            LimeLog.info("Resumed existing game session");
            return true;
        } else {
            return launchNotRunningApp(h, context);
        }
    }

    protected boolean quitAndLaunch(NvHTTP h, ConnectionContext context) throws IOException,
            XmlPullParserException {
        try {
            if (!h.quitApp()) {
                context.connListener.displayMessage("Failed to quit previous session! You must quit it manually");
                return false;
            }
        } catch (HostHttpResponseException e) {
            if (e.getErrorCode() == 599) {
                context.connListener.displayMessage("This session wasn't started by this device," +
                        " so it cannot be quit. End streaming on the original " +
                        "device or the PC itself. (Error code: " + e.getErrorCode() + ")");
                return false;
            } else {
                throw e;
            }
        }

        return launchNotRunningApp(h, context);
    }

    private boolean launchNotRunningApp(NvHTTP h, ConnectionContext context)
            throws IOException, XmlPullParserException {
        if (!h.launchApp(context, "launch", context.streamConfig.getApp().getAppUUID(), context.streamConfig.getApp().getAppId(), context.negotiatedHdr)) {
            context.connListener.displayMessage("Failed to launch application");
            return false;
        }

        LimeLog.info("Launched new game session");
        return true;
    }

    public void start(final AudioRenderer audioRenderer, final VideoDecoderRenderer videoDecoderRenderer, final NvConnectionListener connectionListener) {
        new Thread(new Runnable() {
            public void run() {
                startWorkerThread = Thread.currentThread();
                boolean bridgeStarted = false;
                try {
                    if (isEasyTierTunnel && appContext != null) {
                        easyTierSessionHandle = EasyTierController.getInstance(appContext)
                                .onTunnelStreamStarted(context.serverAddress.address);
                        if (EasyTierLoopbackRegistry.isLoopbackAddress(context.serverAddress.address)) {
                            waitForEasyTierLoopbackReady(2400L);
                        }
                    }
                    context.connListener = connectionListener;
                    context.videoCapabilities = videoDecoderRenderer.getCapabilities();

                    String appName = context.streamConfig.getApp().getAppName();

                    context.connListener.stageStarting(appName);

                    int tryCount = 0;

                    do {
                        if (stopped) {
                            return;
                        }
                        boolean retry = false;
                        try {
                            if (!startApp()) {
                                retry = context.connListener.stageFailed(appName, 0, 0);
                                if (!retry) {
                                    return;
                                }
                            }
                            context.connListener.stageComplete(appName);
                        } catch (HostHttpResponseException e) {
                            LimeLog.warn(LogSubsystem.NET_HTTP, "NV_HOST_HTTP_ERROR",
                                    "Host HTTP error during startApp (code=" + e.getErrorCode() + ")", e);
                            context.connListener.displayMessage(e.getErrorCode() == 418
                                    ? appContext.getString(R.string.vv_host_audio_capture_unavailable)
                                    : e.getMessage());
                            retry = context.connListener.stageFailed(appName, 0, e.getErrorCode());
                            if (!retry) {
                                return;
                            }
                        } catch (XmlPullParserException | IOException e) {
                            LimeLog.warn(LogSubsystem.NET_HTTP, "NV_START_APP_IO_ERROR",
                                    "I/O or XML failure during startApp (attempt=" + (tryCount + 1) + ")", e);
                            context.connListener.displayMessage(e.getMessage());
                            retry = context.connListener.stageFailed(appName, MoonBridge.ML_PORT_FLAG_TCP_47984 | MoonBridge.ML_PORT_FLAG_TCP_47989, tryCount < 2 ? 0 : -408);
                            if (!retry) {
                                return;
                            }
                        }

                        if (!retry) break;
                        tryCount += 1;

                        try {
                            sleep(2000);
                        } catch (InterruptedException e) {
                            if (!stopped) {
                                Thread.currentThread().interrupt();
                            }
                            return;
                        }
                    } while (tryCount < 5 && !stopped);

                    if (stopped) {
                        return;
                    }
                    if (tryCount >= 5) {
                        context.connListener.stageFailed(appName, 0, -408);
                        return;
                    }

                    if (isEasyTierTunnel && context.rtspSessionUrl != null) {
                        context.rtspSessionUrl = EasyTierLoopbackRegistry.rewriteRtspUrlHost(
                                context.rtspSessionUrl,
                                context.serverAddress.address,
                                context.serverAddress.port
                        );
                    }

                    ByteBuffer ib = ByteBuffer.allocate(16);
                    ib.putInt(context.riKeyId);

                    if (stopped) {
                        return;
                    }
                    try {
                        connectionAllowed.acquire();
                        permitHeld.set(true);
                    } catch (InterruptedException e) {
                        if (!stopped) {
                            context.connListener.displayMessage(e.getMessage());
                            context.connListener.stageFailed(appName, 0, 0);
                        }
                        return;
                    }

                    synchronized (MoonBridge.class) {
                        if (stopped) {
                            if (permitHeld.compareAndSet(true, false)) {
                                connectionAllowed.release();
                            }
                            return;
                        }
                        nativeBridgeActive.set(true);
                        NvConnectionListener bridgeListener = new NvConnectionListener() {
                            @Override public void stageStarting(String stage) { connectionListener.stageStarting(stage); }
                            @Override public void stageComplete(String stage) { connectionListener.stageComplete(stage); }
                            @Override public boolean stageFailed(String stage, int portFlags, int errorCode) { return connectionListener.stageFailed(stage, portFlags, errorCode); }
                            @Override public void connectionStarted() { connectionListener.connectionStarted(); }
                            @Override public void connectionTerminated(int errorCode) {
                                Thread cleanup = new Thread(NvConnection.this::stop, "NvConn-TermCleanup");
                                cleanup.setDaemon(true);
                                cleanup.start();
                                connectionListener.connectionTerminated(errorCode);
                            }
                            @Override public void connectionStatusUpdate(int connectionStatus) { connectionListener.connectionStatusUpdate(connectionStatus); }
                            @Override public void displayMessage(String message) { connectionListener.displayMessage(message); }
                            @Override public void displayTransientMessage(String message) { connectionListener.displayTransientMessage(message); }
                            @Override public void rumble(short controllerNumber, short lowFreqMotor, short highFreqMotor) { connectionListener.rumble(controllerNumber, lowFreqMotor, highFreqMotor); }
                            @Override public void rumbleTriggers(short controllerNumber, short leftTrigger, short rightTrigger) { connectionListener.rumbleTriggers(controllerNumber, leftTrigger, rightTrigger); }
                            @Override public void setHdrMode(boolean enabled, byte[] hdrMetadata) { connectionListener.setHdrMode(enabled, hdrMetadata); }
                            @Override public void setMotionEventState(short controllerNumber, byte motionType, short reportRateHz) { connectionListener.setMotionEventState(controllerNumber, motionType, reportRateHz); }
                            @Override public void setControllerLED(short controllerNumber, byte r, byte g, byte b) { connectionListener.setControllerLED(controllerNumber, r, g, b); }
                        };
                        MoonBridge.setupBridge(videoDecoderRenderer, audioRenderer, bridgeListener);
                        int ret = MoonBridge.startConnection(context.serverAddress.address,
                                context.serverAppVersion, context.serverGfeVersion, context.rtspSessionUrl,
                                context.serverCodecModeSupport,
                                context.negotiatedWidth, context.negotiatedHeight,
                                context.streamConfig.getRefreshRate(), context.streamConfig.getBitrate(),
                                context.negotiatedPacketSize, context.negotiatedRemoteStreaming,
                                context.streamConfig.getAudioConfiguration().toInt(),
                                context.streamConfig.getSupportedVideoFormats(),
                                context.streamConfig.getClientRefreshRateX100(),
                                context.riKey.getEncoded(), ib.array(),
                                context.videoCapabilities,
                                context.streamConfig.getColorSpace(),
                                context.streamConfig.getColorRange());
                        if (ret != 0) {
                            nativeBridgeActive.set(false);
                            MoonBridge.cleanupBridge();
                            LimeLog.error(LogSubsystem.NVSTREAM, "NV_START_CONN_FAILED",
                                    "LiStartConnection returned error " + ret, null);
                            if (permitHeld.compareAndSet(true, false)) {
                                connectionAllowed.release();
                            }
                            return;
                        }
                        bridgeStarted = true;
                    }
                } finally {
                    startWorkerThread = null;
                    if (!bridgeStarted) {
                        notifyEasyTierStreamEndedOnce();
                    }
                }
            }
        }).start();
    }

    public void sendExecServerCmd(final int cmdId) {
        if (!isMonkey) {
            MoonBridge.sendExecServerCmd(cmdId);
        }
    }

    public void sendMouseMove(final short deltaX, final short deltaY) {
        if (!isMonkey) {
            MoonBridge.sendMouseMove(deltaX, deltaY);
        }
    }

    public void sendMousePosition(short x, short y, short referenceWidth, short referenceHeight) {
        if (!isMonkey) {
            MoonBridge.sendMousePosition(x, y, referenceWidth, referenceHeight);
        }
    }

    public void sendMouseMoveAsMousePosition(short deltaX, short deltaY, short referenceWidth, short referenceHeight) {
        if (!isMonkey) {
            MoonBridge.sendMouseMoveAsMousePosition(deltaX, deltaY, referenceWidth, referenceHeight);
        }
    }

    public void sendMouseButtonDown(final byte mouseButton) {
        if (!isMonkey) {
            MoonBridge.sendMouseButton(MouseButtonPacket.PRESS_EVENT, mouseButton);
        }
    }

    public void sendMouseButtonUp(final byte mouseButton) {
        if (!isMonkey) {
            MoonBridge.sendMouseButton(MouseButtonPacket.RELEASE_EVENT, mouseButton);
        }
    }

    public void sendControllerInput(final short controllerNumber,
                                    final short activeGamepadMask, final int buttonFlags,
                                    final byte leftTrigger, final byte rightTrigger,
                                    final short leftStickX, final short leftStickY,
                                    final short rightStickX, final short rightStickY) {
        if (!isMonkey) {
            MoonBridge.sendMultiControllerInput(controllerNumber, activeGamepadMask, buttonFlags,
                    leftTrigger, rightTrigger, leftStickX, leftStickY, rightStickX, rightStickY);
        }
    }

    public void sendKeyboardInput(final short keyMap, final byte keyDirection, final byte modifier, final byte flags) {
        if (!isMonkey) {
            MoonBridge.sendKeyboardInput(keyMap, keyDirection, modifier, flags);
        }
    }

    public void sendMouseScroll(final byte scrollClicks) {
        if (!isMonkey) {
            MoonBridge.sendMouseHighResScroll((short) (scrollClicks * 120));
        }
    }

    public void sendMouseHScroll(final byte scrollClicks) {
        if (!isMonkey) {
            MoonBridge.sendMouseHighResHScroll((short) (scrollClicks * 120));
        }
    }

    public void sendMouseHighResScroll(final short scrollAmount) {
        if (!isMonkey) {
            MoonBridge.sendMouseHighResScroll(scrollAmount);
        }
    }

    public void sendMouseHighResHScroll(final short scrollAmount) {
        if (!isMonkey) {
            MoonBridge.sendMouseHighResHScroll(scrollAmount);
        }
    }

    public int sendTouchEvent(byte eventType, int pointerId, float x, float y, float pressureOrDistance,
                              float contactAreaMajor, float contactAreaMinor, short rotation) {
        return !isMonkey
                ? MoonBridge.sendTouchEvent(eventType, pointerId, x, y, pressureOrDistance,
                        contactAreaMajor, contactAreaMinor, rotation)
                : MoonBridge.LI_ERR_UNSUPPORTED;
    }

    public int sendPenEvent(byte eventType, byte toolType, byte penButtons, float x, float y,
                            float pressureOrDistance, float contactAreaMajor, float contactAreaMinor,
                            short rotation, byte tilt) {
        return !isMonkey
                ? MoonBridge.sendPenEvent(eventType, toolType, penButtons, x, y, pressureOrDistance,
                        contactAreaMajor, contactAreaMinor, rotation, tilt)
                : MoonBridge.LI_ERR_UNSUPPORTED;
    }

    public int sendControllerArrivalEvent(byte controllerNumber, short activeGamepadMask, byte type,
                                          int supportedButtonFlags, short capabilities) {
        return MoonBridge.sendControllerArrivalEvent(controllerNumber, activeGamepadMask, type, supportedButtonFlags, capabilities);
    }

    public int sendControllerTouchEvent(byte controllerNumber, byte eventType, int pointerId, float x, float y, float pressure) {
        return !isMonkey
                ? MoonBridge.sendControllerTouchEvent(controllerNumber, eventType, pointerId, x, y, pressure)
                : MoonBridge.LI_ERR_UNSUPPORTED;
    }

    public int sendControllerMotionEvent(byte controllerNumber, byte motionType, float x, float y, float z) {
        return !isMonkey
                ? MoonBridge.sendControllerMotionEvent(controllerNumber, motionType, x, y, z)
                : MoonBridge.LI_ERR_UNSUPPORTED;
    }

    public void sendControllerBatteryEvent(byte controllerNumber, byte batteryState, byte batteryPercentage) {
        MoonBridge.sendControllerBatteryEvent(controllerNumber, batteryState, batteryPercentage);
    }

    public void sendUtf8Text(final String text) {
        if (!isMonkey) {
            MoonBridge.sendUtf8Text(text);
        }
    }

    public void sendUtf8Bytes(final byte[] utf8, final int offset, final int length) {
        if (!isMonkey && utf8 != null && length > 0) {
            MoonBridge.sendUtf8Bytes(utf8, offset, length);
        }
    }

    public static String findExternalAddressForMdns(String stunHostname, int stunPort) {
        return MoonBridge.findExternalAddressIP4(stunHostname, stunPort);
    }
}
