package com.limelight.vibe.files;

import android.content.Context;
import android.text.TextUtils;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.Game;
import com.limelight.computers.ComputerDatabaseManager;
import com.limelight.easytier.EasyTierController;
import com.limelight.nvstream.StreamPortProfile;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.vibe.VibeEd25519IdentityManager;
import com.limelight.vibe.VibeHostDiscoveryBridge;
import com.limelight.vibe.VibeNetworkPolicy;
import com.limelight.vibe.VibeProtocolConstants;
import com.limelight.vibe.VibeQuicNativeBridge;
import com.limelight.vibe.VibeSessionCoordinator;

import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Set;

/**
 * Resolves paired VSP/1 PCs and opens or reuses non-evicting {@code ALPN_VIBE_FILE} / live-stream
 * QUIC connections so file browsing and transfers work both inside and outside a video stream.
 */
public final class VibeFileSessionPool {

    public static final class PairedHostTarget {
        @NonNull public final String pcUuid;
        @NonNull public final String displayName;
        @NonNull public final String pinnedServerHex;
        @NonNull public final List<String> candidateEndpoints;

        public PairedHostTarget(
                @NonNull String pcUuid,
                @NonNull String displayName,
                @NonNull String pinnedServerHex,
                @NonNull List<String> candidateEndpoints
        ) {
            this.pcUuid = pcUuid;
            this.displayName = displayName;
            this.pinnedServerHex = pinnedServerHex.toLowerCase(Locale.ROOT);
            this.candidateEndpoints = candidateEndpoints;
        }

        @NonNull
        public String primaryEndpoint() {
            return candidateEndpoints.isEmpty() ? "" : candidateEndpoints.get(0);
        }
    }

    public static final class BoundFileConnection {
        public final long handle;
        public final boolean isStreamClient;
        public final boolean ownedStandalone;

        public BoundFileConnection(long handle, boolean isStreamClient, boolean ownedStandalone) {
            this.handle = handle;
            this.isStreamClient = isStreamClient;
            this.ownedStandalone = ownedStandalone;
        }

        public void release(@NonNull TransportBackend backend) {
            if (ownedStandalone && handle > 0L) {
                backend.closeStandaloneSession(handle);
            }
        }
    }

    public interface TransportBackend {
        long connectStandaloneSession(@NonNull String endpoint, long identityHandle, @NonNull String pinnedHex);
        void closeStandaloneSession(long sessionHandle);
        @Nullable String listDirJson(long handle, boolean isStreamClient, @Nullable String path);
        @Nullable String walkDirJson(long handle, boolean isStreamClient, @NonNull String spec);
        int mkdir(long handle, boolean isStreamClient, @Nullable String baseDir, @NonNull String relDir);
        @Nullable String openTransfer(long handle, boolean isStreamClient, boolean isUpload,
                @NonNull String specJson, long expectedBytes, @Nullable String expectedFpHex);
        long transferIo(long streamHandle, boolean isUpload, @NonNull byte[] buffer, int length);
        @Nullable String endTransfer(long streamHandle, boolean commit, boolean deleteRemotePart);
        @Nullable String popHostOfferJson(long clientHandle);
    }

    private static final TransportBackend LIVE_JNI_BACKEND = new TransportBackend() {
        @Override
        public long connectStandaloneSession(@NonNull String endpoint, long idHandle, @NonNull String pinnedHex) {
            if (!VibeQuicNativeBridge.isNativeLoaded() || idHandle <= 0L) return 0L;
            return VibeQuicNativeBridge.nativeFileSessionConnect(endpoint, idHandle, pinnedHex);
        }

        @Override
        public void closeStandaloneSession(long sessionHandle) {
            if (sessionHandle > 0L && VibeQuicNativeBridge.isNativeLoaded()) {
                VibeQuicNativeBridge.nativeFileSessionClose(sessionHandle);
            }
        }

        @Override
        public String listDirJson(long handle, boolean isStreamClient, @Nullable String path) {
            if (!VibeQuicNativeBridge.isNativeLoaded()) return null;
            return VibeQuicNativeBridge.nativeFileListDirJson(handle, isStreamClient, path);
        }

        @Override
        public String walkDirJson(long handle, boolean isStreamClient, @NonNull String spec) {
            if (!VibeQuicNativeBridge.isNativeLoaded()) return null;
            return VibeQuicNativeBridge.nativeFileWalkDirJson(handle, isStreamClient, spec);
        }

        @Override
        public int mkdir(long handle, boolean isStreamClient, @Nullable String baseDir, @NonNull String relDir) {
            if (!VibeQuicNativeBridge.isNativeLoaded()) return -1;
            return VibeQuicNativeBridge.nativeFileMkdir(handle, isStreamClient, baseDir, relDir);
        }

        @Override
        public String openTransfer(long handle, boolean isStreamClient, boolean isUpload,
                @NonNull String specJson, long expectedBytes, @Nullable String expectedFpHex) {
            if (!VibeQuicNativeBridge.isNativeLoaded()) return null;
            return VibeQuicNativeBridge.nativeFileTransferOpen(
                    handle, isStreamClient, isUpload, specJson, expectedBytes, expectedFpHex);
        }

        @Override
        public long transferIo(long streamHandle, boolean isUpload, @NonNull byte[] buffer, int length) {
            if (!VibeQuicNativeBridge.isNativeLoaded()) return -1L;
            return VibeQuicNativeBridge.nativeFileTransferIo(streamHandle, isUpload, buffer, length);
        }

        @Override
        public String endTransfer(long streamHandle, boolean commit, boolean deleteRemotePart) {
            if (!VibeQuicNativeBridge.isNativeLoaded()) return null;
            return VibeQuicNativeBridge.nativeFileTransferEnd(streamHandle, commit, deleteRemotePart);
        }

        @Override
        public String popHostOfferJson(long clientHandle) {
            if (!VibeQuicNativeBridge.isNativeLoaded()) return null;
            return VibeQuicNativeBridge.nativePopHostFileOfferJson(clientHandle);
        }
    };

    @Nullable
    private static volatile TransportBackend sTestBackendOverride = null;

    private VibeFileSessionPool() {
    }

    public static void setTransportBackendForTest(@Nullable TransportBackend override) {
        sTestBackendOverride = override;
    }

    @NonNull
    public static TransportBackend backend() {
        TransportBackend over = sTestBackendOverride;
        return over != null ? over : LIVE_JNI_BACKEND;
    }

    @Nullable
    static PairedHostTarget liveTarget(@NonNull Game game) {
        VibeSessionCoordinator session = game.getVibeSessionCoordinator();
        if (session == null || game.isFinishing()) return null;
        long handle = session.getActiveClientHandle();
        String fp = session.serverKeyForHandle(handle);
        if (!VibeEd25519IdentityManager.isValidHex64(fp)) return null;
        String ep = session.getActiveServerEndpoint();
        String name = game.getIntent() == null ? null : game.getIntent().getStringExtra(Game.EXTRA_PC_NAME);
        if (TextUtils.isEmpty(name)) name = TextUtils.isEmpty(game.getStreamHost()) ? "PC" : game.getStreamHost();
        List<String> endpoints = new ArrayList<>();
        if (!ep.isEmpty()) endpoints.add(ep);
        return new PairedHostTarget(VibeHostDiscoveryBridge.deriveUuidFromEd25519Hex(fp), name, fp, endpoints);
    }

    static boolean matchesStream(@NonNull VibeSessionCoordinator session, long handle, String requestedKey) {
        return VibeEd25519IdentityManager.isValidHex64(requestedKey)
                && requestedKey.equalsIgnoreCase(session.serverKeyForHandle(handle));
    }

    @NonNull
    public static List<PairedHostTarget> discoverPairedTargets(@NonNull Context context) {
        Context app = context.getApplicationContext();
        VibeEd25519IdentityManager idMgr = new VibeEd25519IdentityManager(app);
        Map<String, VibeEd25519IdentityManager.PinnedHostRecord> pinnedMap = idMgr.listPinnedHosts();
        Map<String, PairedHostTarget> byPubKey = new LinkedHashMap<>();

        // 1. If a live Game session is active, prioritize it first.
        Game live = Game.getActiveSession();
        PairedHostTarget active = live == null ? null : liveTarget(live);
        if (active != null) byPubKey.put(active.pinnedServerHex, active);

        // 2. Scan saved computers in ComputerDatabaseManager and match against Ed25519 trust store.
        ComputerDatabaseManager db = null;
        try {
            db = new ComputerDatabaseManager(app);
            for (ComputerDetails d : db.getAllComputers()) {
                if (d == null) continue;
                PairedHostTarget target = resolveTargetFromComputer(app, idMgr, d);
                if (target == null) continue;
                PairedHostTarget existing = byPubKey.get(target.pinnedServerHex);
                if (existing == null) {
                    byPubKey.put(target.pinnedServerHex, target);
                } else {
                    Set<String> merged = new LinkedHashSet<>(existing.candidateEndpoints);
                    merged.addAll(target.candidateEndpoints);
                    String name = !TextUtils.isEmpty(d.name) ? d.name : existing.displayName;
                    String uuid = !TextUtils.isEmpty(d.uuid) ? d.uuid : existing.pcUuid;
                    byPubKey.put(target.pinnedServerHex,
                            new PairedHostTarget(uuid, name, target.pinnedServerHex, new ArrayList<>(merged)));
                }
            }
        } catch (Throwable ignored) {
        } finally {
            if (db != null) {
                try { db.close(); } catch (Throwable ignored) { }
            }
        }

        // 3. Include any remaining pinned records not yet in SQLite.
        for (Map.Entry<String, VibeEd25519IdentityManager.PinnedHostRecord> e : pinnedMap.entrySet()) {
            VibeEd25519IdentityManager.PinnedHostRecord rec = e.getValue();
            if (rec == null || !VibeEd25519IdentityManager.isValidHex64(rec.serverPubKeyHex)) continue;
            String fp = rec.serverPubKeyHex.toLowerCase(Locale.ROOT);
            if (byPubKey.containsKey(fp)) continue;
            String rawHost = rec.hostId != null ? rec.hostId : e.getKey();
            if (rawHost == null || (rawHost.length() == 36 && rawHost.indexOf('.') < 0 && rawHost.indexOf(':') < 0)) {
                continue;
            }
            String ep = VibeNetworkPolicy.normalizeSocketEndpoint(
                    rawHost, VibeProtocolConstants.DEFAULT_VSP_QUIC_UDP_PORT);
            if (ep.isEmpty()) continue;
            List<String> eps = new ArrayList<>();
            eps.add(ep);
            String uuid = VibeHostDiscoveryBridge.deriveUuidFromEd25519Hex(fp);
            byPubKey.put(fp, new PairedHostTarget(uuid, rawHost, fp, eps));
        }

        return new ArrayList<>(byPubKey.values());
    }

    @Nullable
    public static PairedHostTarget resolveTargetFromComputer(
            @NonNull Context context,
            @Nullable VibeEd25519IdentityManager idMgrOrNull,
            @NonNull ComputerDetails d
    ) {
        VibeEd25519IdentityManager idMgr = idMgrOrNull != null
                ? idMgrOrNull : new VibeEd25519IdentityManager(context);
        ComputerDetails.AddressTuple[] tuples = new ComputerDetails.AddressTuple[]{
                d.activeAddress, d.localAddress, d.easyTierAddress, d.manualAddress, d.ipv6Address, d.remoteAddress
        };
        VibeEd25519IdentityManager.PinnedHostRecord pinned = null;
        for (ComputerDetails.AddressTuple t : tuples) {
            if (t != null && !TextUtils.isEmpty(t.address)) {
                pinned = idMgr.findPinnedHostForSession(t.address, t.port, d.uuid);
                if (pinned != null && VibeEd25519IdentityManager.isValidHex64(pinned.serverPubKeyHex)) break;
            }
        }
        if (pinned == null && !TextUtils.isEmpty(d.uuid)) {
            pinned = idMgr.findPinnedHostForSession(null, StreamPortProfile.DEFAULT_HTTP_PORT, d.uuid);
        }
        if (pinned == null || !VibeEd25519IdentityManager.isValidHex64(pinned.serverPubKeyHex)) {
            return null;
        }
        Set<String> endpoints = new LinkedHashSet<>();
        for (ComputerDetails.AddressTuple t : tuples) {
            if (t != null && !TextUtils.isEmpty(t.address)) {
                String ep = VibeEd25519IdentityManager.resolveVspServerEndpoint(t.address, t.port, pinned);
                if (!ep.isEmpty()) endpoints.add(ep);
            }
        }
        if (pinned.hostId != null && !(pinned.hostId.length() == 36 && pinned.hostId.indexOf('.') < 0)) {
            String ep = VibeNetworkPolicy.normalizeSocketEndpoint(
                    pinned.hostId, VibeProtocolConstants.DEFAULT_VSP_QUIC_UDP_PORT);
            if (!ep.isEmpty()) endpoints.add(ep);
        }
        if (endpoints.isEmpty()) return null;
        String uuid = !TextUtils.isEmpty(d.uuid)
                ? d.uuid : VibeHostDiscoveryBridge.deriveUuidFromEd25519Hex(pinned.serverPubKeyHex);
        String name = !TextUtils.isEmpty(d.name) ? d.name : endpoints.iterator().next();
        return new PairedHostTarget(uuid, name, pinned.serverPubKeyHex, new ArrayList<>(endpoints));
    }

    @Nullable
    public static BoundFileConnection acquireConnection(
            @NonNull Context context,
            @NonNull String pinnedServerHex,
            @NonNull List<String> candidateEndpoints
    ) {
        if (!VibeEd25519IdentityManager.isValidHex64(pinnedServerHex)) return null;
        TransportBackend backend = backend();

        // 1. Reuse active live-stream QUIC client handle if streaming to this exact Ed25519 host!
        Game live = Game.getActiveSession();
        if (live != null && !live.isFinishing()) {
            VibeSessionCoordinator coord = live.getVibeSessionCoordinator();
            if (coord != null && !coord.isClosed()) {
                long clientH = coord.getActiveClientHandle();
                if (matchesStream(coord, clientH, pinnedServerHex)) {
                    return new BoundFileConnection(clientH, true, false);
                }
            }
        }

        // A managed tunnel can use a custom subnet.
        try {
            EasyTierController et = EasyTierController.getInstance(context.getApplicationContext());
            for (String ep : candidateEndpoints) {
                String bare = VibeNetworkPolicy.extractBareHostFromEndpoint(ep);
                if (et.isActiveManagedTunnelHost(bare) || bare.startsWith("10.144.")) {
                    et.reconcileBlocking(false);
                    break;
                }
            }
        } catch (Throwable ignored) {
        }

        VibeEd25519IdentityManager idMgr = new VibeEd25519IdentityManager(context);
        try {
            long idHandle = idMgr.getActiveNativeIdentityHandle();
            if (sTestBackendOverride != null && idHandle <= 0L) idHandle = 1L;
            if (idHandle <= 0L) return null;
            for (String ep : candidateEndpoints) {
                if (TextUtils.isEmpty(ep)) continue;
                long sessionH = backend.connectStandaloneSession(ep, idHandle, pinnedServerHex);
                if (sessionH > 0L) return new BoundFileConnection(sessionH, false, true);
            }
            return null;
        } finally {
            // The standalone connection owns its QUIC credentials after connect returns.
            idMgr.releaseNativeHandle();
        }
    }
}
