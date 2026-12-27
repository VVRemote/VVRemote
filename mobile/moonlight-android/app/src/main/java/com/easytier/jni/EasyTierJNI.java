package com.easytier.jni;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.LimeLog;
import com.limelight.diagnostics.LogSubsystem;

import java.io.File;
import java.io.IOException;
import java.nio.file.Files;
import java.nio.file.StandardCopyOption;

/**
 * JNI bridge for the embedded EasyTier v2.7.2 Route A+ zero-TUN capability-pipe engine packaged
 * inside {@code libeasytier_android_jni.so} (16 KiB ELF {@code PT_LOAD}-aligned, compiled with
 * {@code panic=unwind} + Rust {@code catch_unwind} across every FFI boundary).
 *
 * <p>Operates strictly without Android {@code VpnService} or kernel {@code tun0} creation, avoiding
 * VPN slot contention with Clash/Mihomo Fake-IP TUN proxies while feeding authenticated peer pipes
 * directly into {@code vibe-quic-core} on single UDP port {@code 47999}. Also provides the shared
 * {@link #loadEmbeddedNativeLibrary(String)} loader used by {@code VibeQuicNativeBridge} during
 * multi-classloader Robolectric / JVM host testing.</p>
 */
public final class EasyTierJNI {
    public static final String NATIVE_LIB_NAME = "easytier_android_jni";
    public static final String PROP_HOST_JNI_PATH = "vibe.host.jni.path";

    public static final int DIAG_LEVEL_INFO = 1;

    private static final Object LOAD_LOCK = new Object();
    private static volatile boolean attemptedLoad = false;
    private static volatile boolean nativeLoaded = false;
    private static volatile boolean forceUnavailableForTest = false;
    private static volatile String loadError = null;

    private EasyTierJNI() {
    }

    public static void setForceNativeUnavailableForTest(boolean forceUnavailable) {
        synchronized (LOAD_LOCK) {
            forceUnavailableForTest = forceUnavailable;
            if (forceUnavailable) {
                loadError = "Forced unavailable by unit test hook";
            }
        }
    }

    /**
     * Loads {@code libeasytier_android_jni.so} from the APK native library path, falling back to
     * {@code -Dvibe.host.jni.path} during host {@code x86_64} JUnit / Robolectric execution and
     * staging an isolated temporary copy if another sandboxed Robolectric {@link ClassLoader}
     * already loaded the same file path in the current JVM.
     */
    public static void loadEmbeddedNativeLibrary(@NonNull String isolatedTempPrefix) {
        try {
            System.loadLibrary(NATIVE_LIB_NAME);
        } catch (UnsatisfiedLinkError primaryErr) {
            String hostJniPath = System.getProperty(PROP_HOST_JNI_PATH);
            if (hostJniPath != null && !hostJniPath.trim().isEmpty()) {
                File hostSo = new File(hostJniPath.trim());
                if (hostSo.isFile() && hostSo.exists()) {
                    loadHostFileAcrossClassLoaders(hostSo, isolatedTempPrefix);
                    return;
                }
            }
            throw primaryErr;
        }
    }

    private static void loadHostFileAcrossClassLoaders(
            @NonNull File hostSo,
            @NonNull String isolatedTempPrefix
    ) {
        try {
            System.load(hostSo.getAbsolutePath());
        } catch (UnsatisfiedLinkError err) {
            String msg = err.getMessage();
            if (msg != null && msg.contains("already loaded in another classloader")) {
                try {
                    String suffix = hostSo.getName().endsWith(".dll") ? ".dll" : ".so";
                    File isolated = File.createTempFile(isolatedTempPrefix, suffix);
                    isolated.deleteOnExit();
                    Files.copy(hostSo.toPath(), isolated.toPath(), StandardCopyOption.REPLACE_EXISTING);
                    System.load(isolated.getAbsolutePath());
                    return;
                } catch (IOException ioErr) {
                    UnsatisfiedLinkError wrapped = new UnsatisfiedLinkError(
                            "Failed to stage isolated host JNI copy: " + ioErr.getMessage());
                    wrapped.initCause(err);
                    throw wrapped;
                }
            }
            throw err;
        }
    }

    public static boolean ensureLoaded() {
        if (forceUnavailableForTest) {
            return false;
        }
        if (attemptedLoad) {
            return nativeLoaded;
        }
        synchronized (LOAD_LOCK) {
            if (forceUnavailableForTest) {
                return false;
            }
            if (attemptedLoad) {
                return nativeLoaded;
            }
            try {
                loadEmbeddedNativeLibrary("libeasytier_android_jni_et_");
                nativeLoaded = true;
                loadError = null;
                try {
                    initNativeDiagnostics(DIAG_LEVEL_INFO);
                } catch (Throwable diagErr) {
                    LimeLog.warn(LogSubsystem.EASYTIER, "ET_JNI_DIAG_INIT_WARN",
                            "Native diagnostics init returned warning", diagErr);
                }
                LimeLog.info(LogSubsystem.EASYTIER, "ET_JNI_LOADED",
                        "EasyTier Route A+ native core loaded successfully");
            } catch (Throwable t) {
                nativeLoaded = false;
                loadError = t.getClass().getSimpleName() + ": " + t.getMessage();
                LimeLog.error(LogSubsystem.EASYTIER, "ET_JNI_LOAD_FAILED",
                        "EasyTier native core unavailable: " + loadError, t);
            } finally {
                attemptedLoad = true;
            }
            return nativeLoaded;
        }
    }

    public static boolean isNativeAvailable() {
        return !forceUnavailableForTest && ensureLoaded();
    }

    @Nullable
    public static String getLoadError() {
        if (forceUnavailableForTest) {
            return loadError;
        }
        ensureLoaded();
        return loadError;
    }

    /** Initializes the Rust ring-buffered diagnostic event collector at {@code minLevel}. */
    public static native int initNativeDiagnostics(int minLevel);

    /**
     * Starts or hot-reconciles the Route A+ zero-TUN raw-frame P2P capability pipe from a serialized
     * {@code PeerPipeConfigPayload} JSON document ({@code 0} on success, {@code -1} on failure).
     */
    public static native int startPeerPipeJson(String pipeConfigJson);

    /** Retains only the named EasyTier instances (passing {@code new String[0]} stops all instances). */
    public static native int retainNetworkInstance(@Nullable String[] instanceNames);

    /** Pushes active Android {@code LinkProperties} DNS servers into the Rust async resolver. */
    public static native int setSystemDnsServers(@Nullable String[] dnsServerIps);

    /**
     * Rebinds underlay sockets and refreshes STUN/P2P routes on default-network handover; invoked
     * strictly as Step 1 of {@code NetworkHandoverCoordinator} before VSP/1 QUIC path migration.
     */
    public static native int refreshNetworkRoutes();

    /** Returns the JSON peer/route/STUN snapshot parsed by {@code EasyTierPeerInspector}. */
    @Nullable
    public static native String collectNetworkInfos();

    @Nullable
    public static native String getLastError();

    @Nullable
    public static native String getLastErrorJson();

    @Nullable
    public static native String collectDiagnosticEvents(long sinceSeq, int maxEvents);

    public static native void clearDiagnosticEvents();
}
