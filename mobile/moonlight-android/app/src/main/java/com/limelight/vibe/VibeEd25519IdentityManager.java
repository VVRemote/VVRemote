package com.limelight.vibe;

import android.content.Context;
import android.content.SharedPreferences;
import android.net.Uri;
import android.os.Build;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.google.gson.Gson;
import com.google.gson.annotations.SerializedName;
import com.google.gson.reflect.TypeToken;
import com.limelight.nvstream.StreamPortProfile;
import com.limelight.utils.NetHelper;

import java.lang.reflect.Type;
import java.security.SecureRandom;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.Locale;
import java.util.Map;
import java.util.UUID;

/**
 * Manages RFC 8410 Ed25519 client identity lifecycle, pinned server host public keys,
 * SSH/WireGuard-style {@code authorized_keys} enrollment entries, MITM-immune
 * {@code vsp://pair?host=<addr>&fp=<64-hex>&token=<128b>} out-of-band pairing URIs, and
 * single-attempt short manual PIN PAKE pairing via {@link VibeManualPinPairingGuard}.
 *
 * <h3>Zero-TUN Peer Binding &amp; Single-Port QUIC ({@code 47999}) Endpoint Resolution</h3>
 * <p>When a host is discovered over physical LAN, IPv6, Clash/Mihomo {@code 198.18.0.0/15} Fake-IP
 * TUN, or the EasyTier Route A+ zero-TUN capability pipe, {@link #findPinnedHostForSession} and
 * {@link #resolveVspServerEndpoint} map {@code (host / PeerId / pcUuid, baseHttpPort)} onto the
 * host's pinned 64-hex Ed25519 identity and canonical VSP/1 QUIC UDP endpoint ({@code 47999 +
 * portDelta} via {@link VibeNetworkPolicy#resolveVspQuicEndpoint}). During TLS 1.3 mTLS connection
 * setup, any mismatch between the server's presented Ed25519 key and {@code serverPubKeyHex}
 * returns {@link VibeProtocolConstants#CONNECT_ERR_SECURITY_PIN_REJECTED} ({@code -403L}) and
 * fails closed.</p>
 */
public final class VibeEd25519IdentityManager {

    public static final int MIN_ENROLLMENT_TOKEN_LENGTH = VibeProtocolConstants.MIN_ENROLLMENT_TOKEN_LENGTH;

    private static final String PREF_FILE = "vsp1_ed25519_trust_store";
    private static final String KEY_DEVICE_UUID = "device_uuid";
    private static final String KEY_CLIENT_PUBKEY_HEX = "client_ed25519_pubkey_hex";
    private static final String KEY_CLIENT_PKCS8_HEX = "client_ed25519_pkcs8_hex";
    private static final String KEY_PINNED_HOSTS_JSON = "pinned_hosts_map_json";
    private static final String REJECTED = "pairing_required.";
    // Discovery, the player and the pairing UI use different manager instances.
    private static final Object PIN_LOCK = new Object();
    // The device identity is shared, while handles and cancellation belong to one manager.
    private static final Object IDENTITY_INIT_LOCK = new Object();

    private static final Gson GSON = new Gson();
    private static final Type HOST_MAP_TYPE = new TypeToken<LinkedHashMap<String, PinnedHostRecord>>() {}.getType();

    public static final class ParsedEnrollmentUri {
        @NonNull public final String hostAddress;
        @NonNull public final String pinnedServerPubKeyHex;
        @NonNull public final String secretToken;

        public ParsedEnrollmentUri(
                @NonNull String hostAddress,
                @NonNull String pinnedServerPubKeyHex,
                @NonNull String secretToken
        ) {
            this.hostAddress = hostAddress;
            this.pinnedServerPubKeyHex = pinnedServerPubKeyHex;
            this.secretToken = secretToken;
        }
    }

    public static final class PinnedHostRecord {
        @SerializedName("hostId")
        public String hostId;
        @SerializedName("serverPubKeyHex")
        public String serverPubKeyHex;
        @SerializedName("pinnedAtEpochMs")
        public long pinnedAtEpochMs;
        @SerializedName("grantedPermissionsMask")
        public int grantedPermissionsMask;

        public PinnedHostRecord() {
        }

        public PinnedHostRecord(
                @NonNull String hostId,
                @NonNull String serverPubKeyHex,
                long pinnedAtEpochMs,
                int grantedPermissionsMask
        ) {
            this.hostId = hostId;
            this.serverPubKeyHex = normalizeHex64(serverPubKeyHex);
            this.pinnedAtEpochMs = pinnedAtEpochMs;
            this.grantedPermissionsMask = grantedPermissionsMask;
        }
    }

    private final SharedPreferences prefs;
    private final Context appContext;
    private final Object lock = new Object();
    private final VibeManualPinPairingGuard manualPinPairingGuard = new VibeManualPinPairingGuard();
    @Nullable
    private volatile VibeManualPinPairingGuard.NativePairTransport pairTransportOverrideForTest;
    private long activeNativeHandle = 0L;
    private boolean pinWaitCancelled;
    private String cachedPubKeyHex;

    public VibeEd25519IdentityManager(@NonNull Context context) {
        this.appContext = context.getApplicationContext();
        this.prefs = appContext.getSharedPreferences(PREF_FILE, Context.MODE_PRIVATE);
    }

    @NonNull
    public VibeManualPinPairingGuard getManualPinPairingGuard() {
        return manualPinPairingGuard;
    }

    public void setPairTransportOverrideForTest(
            @Nullable VibeManualPinPairingGuard.NativePairTransport transportOverride
    ) {
        this.pairTransportOverrideForTest = transportOverride;
    }

    /**
     * Enforces {@code [P1-4]} Client Short-PIN Non-Retry Iron Rule: pairs at most once,
     * immediately zero-scrubs {@code credential} on any failure (or completion), and forbids
     * background auto-retry when unpinned with a short PIN ({@code < 16} chars).
     */
    @NonNull
    public String pairWithManualPinOnce(
            @NonNull String serverAddr,
            @Nullable String prePinnedServerPubKeyHex,
            @NonNull VibeManualPinPairingGuard.ShortPinCredential credential,
            int defaultPermissionsMask
    ) {
        return pairWithManualPinOnce(serverAddr, prePinnedServerPubKeyHex, credential, defaultPermissionsMask, 0L);
    }

    @NonNull
    public String pairWithManualPinOnce(
            @NonNull String serverAddr,
            @Nullable String prePinnedServerPubKeyHex,
            @NonNull VibeManualPinPairingGuard.ShortPinCredential credential,
            int defaultPermissionsMask,
            long networkHandle
    ) {
        VibeManualPinPairingGuard.NativePairTransport override = this.pairTransportOverrideForTest;
        VibeManualPinPairingGuard.NativePairTransport transport = override != null
                ? override
                : (addr, idHandle, deviceUuid, secret) -> {
                    if (!VibeQuicNativeBridge.isNativeLoaded() || idHandle <= 0L) {
                        throw new IllegalStateException("VSP/1 native QUIC identity unavailable for PAKE pairing");
                    }
                    return VibeQuicNativeBridge.nativePairWithServer(addr, idHandle, deviceUuid, secret, networkHandle);
                };
        return manualPinPairingGuard.executeSingleAttemptPair(
                this,
                serverAddr,
                prePinnedServerPubKeyHex,
                credential,
                defaultPermissionsMask,
                transport);
    }

    @NonNull
    public static ParsedEnrollmentUri parseEnrollmentUri(@NonNull String rawUri) {
        Uri uri = Uri.parse(rawUri.trim());
        if (!"vsp".equalsIgnoreCase(uri.getScheme())) {
            throw new IllegalArgumentException("Enrollment URI must use vsp:// scheme");
        }
        String hostParam = uri.getQueryParameter("host");
        String fpParam = uri.getQueryParameter("fp");
        String tokenParam = uri.getQueryParameter("token");
        if (hostParam == null || hostParam.trim().isEmpty()) {
            throw new IllegalArgumentException("Enrollment URI missing 'host' query parameter");
        }
        if (fpParam == null || !isValidHex64(fpParam.trim())) {
            throw new IllegalArgumentException("Enrollment URI missing valid 64-hex 'fp' Ed25519 fingerprint");
        }
        if (tokenParam == null || tokenParam.trim().length() < MIN_ENROLLMENT_TOKEN_LENGTH) {
            throw new IllegalArgumentException("Enrollment URI 'token' must be at least 16 characters");
        }
        return new ParsedEnrollmentUri(
                hostParam.trim(),
                fpParam.trim().toLowerCase(Locale.ROOT),
                tokenParam.trim());
    }

    @NonNull
    public ParsedEnrollmentUri pinVerifiedEnrollmentUri(@NonNull String rawUri, int defaultPermissionsMask) {
        ParsedEnrollmentUri parsed = parseEnrollmentUri(rawUri);
        pinHostPublicKey(parsed.hostAddress, parsed.pinnedServerPubKeyHex, defaultPermissionsMask);
        return parsed;
    }

    @NonNull
    public ParsedEnrollmentUri enrollWithUri(@NonNull String rawUri, int defaultPermissionsMask) {
        ParsedEnrollmentUri parsed = parseEnrollmentUri(rawUri);
        if (!VibeQuicNativeBridge.isNativeLoaded()) {
            throw new EnrollmentFailure(com.limelight.R.string.vv_pair_local_error);
        }
        long idHandle = getActiveNativeIdentityHandle();
        if (idHandle <= 0L) throw new EnrollmentFailure(com.limelight.R.string.vv_pair_local_error);
        String result = VibeQuicNativeBridge.nativePairWithEnrollmentUri(
                rawUri.trim(), idHandle, getOrCreateDeviceUuid(),
                LanPairingRoute.forHost(appContext, parsed.hostAddress).handle());
        EnrollmentFailure.requireVerified(result, parsed.pinnedServerPubKeyHex);
        pinHostPublicKey(parsed.hostAddress, parsed.pinnedServerPubKeyHex, defaultPermissionsMask);
        return parsed;
    }

    @NonNull
    public String getOrCreateDeviceUuid() {
        synchronized (IDENTITY_INIT_LOCK) {
            String existing = prefs.getString(KEY_DEVICE_UUID, null);
            if (existing != null && !existing.trim().isEmpty()) {
                return existing;
            }
            String created = UUID.randomUUID().toString();
            prefs.edit().putString(KEY_DEVICE_UUID, created).apply();
            return created;
        }
    }

    @NonNull
    public String ensureIdentityPublicKeyHex() {
        synchronized (lock) {
            if (cachedPubKeyHex != null && cachedPubKeyHex.length() == 64
                    && (!VibeQuicNativeBridge.isNativeLoaded() || activeNativeHandle > 0L)) {
                return cachedPubKeyHex;
            }
            return loadOrCreateIdentity();
        }
    }

    private String loadOrCreateIdentity() {
        synchronized (IDENTITY_INIT_LOCK) {
            if (VibeQuicNativeBridge.isNativeLoaded()) {
                String label = sanitizeToken(Build.MODEL);
                String savedPkcs8 = prefs.getString(KEY_CLIENT_PKCS8_HEX, "");
                String raw = VibeQuicNativeBridge.nativeLoadOrGenerateEd25519Identity(
                        label, savedPkcs8 != null ? savedPkcs8 : "");
                if (raw != null) {
                    String[] parts = raw.split(":", 3);
                    if (parts.length == 3) {
                        try {
                            activeNativeHandle = Long.parseLong(parts[0]);
                            cachedPubKeyHex = normalizeHex64(parts[1]);
                            if (!parts[2].equals(savedPkcs8)
                                    || !cachedPubKeyHex.equals(prefs.getString(KEY_CLIENT_PUBKEY_HEX, null))) {
                                prefs.edit()
                                        .putString(KEY_CLIENT_PUBKEY_HEX, cachedPubKeyHex)
                                        .putString(KEY_CLIENT_PKCS8_HEX, parts[2])
                                        .apply();
                            }
                            return cachedPubKeyHex;
                        } catch (IllegalArgumentException ignored) {
                        }
                    }
                }
            }
            String stored = prefs.getString(KEY_CLIENT_PUBKEY_HEX, null);
            if (isValidHex64(stored)) {
                cachedPubKeyHex = stored.toLowerCase(Locale.ROOT);
                return cachedPubKeyHex;
            }
            byte[] fallbackSeed = new byte[32];
            new SecureRandom().nextBytes(fallbackSeed);
            cachedPubKeyHex = NetHelper.bytesToHex(fallbackSeed, false);
            prefs.edit().putString(KEY_CLIENT_PUBKEY_HEX, cachedPubKeyHex).apply();
            return cachedPubKeyHex;
        }
    }

    /** Discovery only needs the public key. Do not allocate a native identity for every poll. */
    String publicKeyForDiscovery() {
        String stored = prefs.getString(KEY_CLIENT_PUBKEY_HEX, null);
        if (isValidHex64(stored)) return stored.toLowerCase(Locale.ROOT);
        synchronized (lock) {
            boolean alreadyOwned = activeNativeHandle > 0;
            try { return ensureIdentityPublicKeyHex(); }
            finally { if (!alreadyOwned) releaseNativeHandle(); }
        }
    }

    public long getActiveNativeIdentityHandle() {
        synchronized (lock) {
            if (pinWaitCancelled) return 0L;
            ensureIdentityPublicKeyHex();
            return activeNativeHandle;
        }
    }

    @NonNull
    public String exportAuthorizedKeysEntry(@Nullable String aliasOverride) {
        String pubHex = ensureIdentityPublicKeyHex();
        String deviceUuid = getOrCreateDeviceUuid();
        String alias = sanitizeToken(aliasOverride != null && !aliasOverride.trim().isEmpty()
                ? aliasOverride
                : Build.MODEL);
        return String.format(Locale.ROOT, "vibe-ed25519 %s %s@%s", pubHex, alias, deviceUuid);
    }

    public void pinHostPublicKey(
            @NonNull String hostIdentifier,
            @NonNull String serverPubKeyHex,
            int permissionsMask
    ) {
        String normalizedHost = hostIdentifier.trim().toLowerCase(Locale.ROOT);
        if (normalizedHost.isEmpty()) {
            throw new IllegalArgumentException("hostIdentifier must not be empty");
        }
        String cleanHex = normalizeHex64(serverPubKeyHex);
        String bareHost = VibeNetworkPolicy.extractBareHostFromEndpoint(normalizedHost);
        boolean looksLikeUuid = normalizedHost.length() == 36 && normalizedHost.indexOf('.') < 0
                && normalizedHost.indexOf(':') < 0;
        synchronized (PIN_LOCK) {
            Map<String, PinnedHostRecord> map = loadPinnedMapLocked();
            if (!looksLikeUuid && !bareHost.isEmpty()) {
                map.entrySet().removeIf(entry -> {
                    PinnedHostRecord rec = entry.getValue();
                    if (rec == null || cleanHex.equalsIgnoreCase(rec.serverPubKeyHex)) {
                        return false;
                    }
                    String keyBare = VibeNetworkPolicy.extractBareHostFromEndpoint(entry.getKey());
                    String recBare = rec.hostId != null
                            ? VibeNetworkPolicy.extractBareHostFromEndpoint(rec.hostId)
                            : "";
                    return bareHost.equals(keyBare) || bareHost.equals(recBare);
                });
            }
            PinnedHostRecord previous = map.get(normalizedHost);
            long nextStamp = previous == null ? 0 : previous.pinnedAtEpochMs + 1;
            map.put(normalizedHost, new PinnedHostRecord(
                    normalizedHost,
                    cleanHex,
                    Math.max(System.currentTimeMillis(), nextStamp),
                    permissionsMask));
            SharedPreferences.Editor edit = prefs.edit()
                    .putString(KEY_PINNED_HOSTS_JSON, GSON.toJson(map, HOST_MAP_TYPE))
                    .remove(rejectionKey(VibeHostDiscoveryBridge.deriveUuidFromEd25519Hex(cleanHex)));
            if (looksLikeUuid) edit.remove(rejectionKey(normalizedHost));
            edit.apply();
        }
    }

    private static String rejectionKey(String uuid) {
        return REJECTED + uuid.trim().toLowerCase(Locale.ROOT);
    }

    public static boolean requiresPairing(@NonNull Context context, @Nullable String uuid) {
        return uuid != null && !uuid.isEmpty() && context.getApplicationContext()
                .getSharedPreferences(PREF_FILE, Context.MODE_PRIVATE).contains(rejectionKey(uuid));
    }

    /** Suspend exactly the attempted credential. Never revoke a newer pairing
     * because a previous connect or a delayed reconnect just failed. */
    public boolean suspendRejectedPairing(@Nullable String uuid, @Nullable PinnedHostRecord attempt) {
        if (attempt == null || !isValidHex64(attempt.serverPubKeyHex) || attempt.hostId == null) return false;
        synchronized (PIN_LOCK) {
            Map<String, PinnedHostRecord> pins = loadPinnedMapLocked();
            PinnedHostRecord live = pins.get(attempt.hostId.toLowerCase(Locale.ROOT));
            if (!isUsableRecord(live) || live.pinnedAtEpochMs != attempt.pinnedAtEpochMs
                    || !live.serverPubKeyHex.equalsIgnoreCase(attempt.serverPubKeyHex)) return false;
            String canonical = VibeHostDiscoveryBridge.deriveUuidFromEd25519Hex(live.serverPubKeyHex);
            String device = uuid == null || uuid.isEmpty() ? canonical : uuid.trim().toLowerCase(Locale.ROOT);
            PinnedHostRecord byId = pins.get(device);
            if (byId != null && !live.serverPubKeyHex.equalsIgnoreCase(byId.serverPubKeyHex)) return false;
            // Keep the old fingerprint for comparison, but disable all of its
            // endpoint aliases, including file sessions and background probes.
            prefs.edit().putBoolean(rejectionKey(device), true)
                    .putBoolean(rejectionKey(canonical), true).apply();
            return true;
        }
    }

    @Nullable
    public PinnedHostRecord getPinnedHost(@NonNull String hostIdentifier) {
        String normalizedHost = hostIdentifier.trim().toLowerCase(Locale.ROOT);
        synchronized (PIN_LOCK) {
            PinnedHostRecord record = loadPinnedMapLocked().get(normalizedHost);
            return isUsableRecord(record) ? record : null;
        }
    }

    /**
     * Resolves a pinned Ed25519 host identity matching {@code host:vspQuicPort},
     * {@code host:baseHttpPort}, bare {@code host}, {@code pcUuid}, or bare-host prefix match.
     */
    @Nullable
    public PinnedHostRecord findPinnedHostForSession(
            @Nullable String host,
            int baseHttpPort,
            @Nullable String pcUuid
    ) {
        String rawLower = host != null ? host.trim().toLowerCase(Locale.ROOT) : "";
        String cleanHost = VibeNetworkPolicy.extractBareHostFromEndpoint(rawLower);
        String cleanUuid = pcUuid != null ? pcUuid.trim().toLowerCase(Locale.ROOT) : "";
        if (cleanHost.isEmpty() && cleanUuid.isEmpty()) {
            return null;
        }
        int vspPort = StreamPortProfile.deriveVspQuicUdpPort(baseHttpPort);
        synchronized (PIN_LOCK) {
            Map<String, PinnedHostRecord> map = loadPinnedMapLocked();
            if (map.isEmpty()) {
                return null;
            }
            if (!cleanUuid.isEmpty() && prefs.contains(rejectionKey(cleanUuid))) return null;
            PinnedHostRecord byUuid = !cleanUuid.isEmpty() ? map.get(cleanUuid) : null;
            if (isUsableRecord(byUuid)) {
                PinnedHostRecord epMatch = matchHostEndpointForKey(map, rawLower, cleanHost, vspPort, baseHttpPort,
                        byUuid.serverPubKeyHex);
                return epMatch != null ? epMatch : byUuid;
            }
            PinnedHostRecord byEndpoint = matchHostEndpointForKey(map, rawLower, cleanHost, vspPort, baseHttpPort, null);
            if (byEndpoint != null) {
                return byEndpoint;
            }
            if (!cleanHost.isEmpty()) {
                for (PinnedHostRecord rec : map.values()) {
                    if (isUsableRecord(rec) && rec.hostId != null
                            && cleanHost.equals(VibeNetworkPolicy.extractBareHostFromEndpoint(rec.hostId))) {
                        return rec;
                    }
                }
            }
            return null;
        }
    }

    @Nullable
    private PinnedHostRecord matchHostEndpointForKey(
            @NonNull Map<String, PinnedHostRecord> map,
            @NonNull String rawLower,
            @NonNull String cleanHost,
            int vspPort,
            int baseHttpPort,
            @Nullable String requiredPubKeyHex
    ) {
        if (!rawLower.isEmpty()) {
            PinnedHostRecord exactRaw = map.get(rawLower);
            if (matchesRequiredKey(exactRaw, requiredPubKeyHex)) return exactRaw;
        }
        if (!cleanHost.isEmpty()) {
            PinnedHostRecord byVsp = map.get(
                    VibeNetworkPolicy.formatSocketEndpoint(cleanHost, vspPort).toLowerCase(Locale.ROOT));
            if (matchesRequiredKey(byVsp, requiredPubKeyHex)) return byVsp;
            if (baseHttpPort > 0) {
                PinnedHostRecord byHttp = map.get(
                        VibeNetworkPolicy.formatSocketEndpoint(cleanHost, baseHttpPort).toLowerCase(Locale.ROOT));
                if (matchesRequiredKey(byHttp, requiredPubKeyHex)) return byHttp;
            }
            PinnedHostRecord byBare = map.get(cleanHost);
            if (matchesRequiredKey(byBare, requiredPubKeyHex)) return byBare;
        }
        if (requiredPubKeyHex != null && !cleanHost.isEmpty()) {
            for (PinnedHostRecord rec : map.values()) {
                if (matchesRequiredKey(rec, requiredPubKeyHex) && rec.hostId != null
                        && cleanHost.equals(VibeNetworkPolicy.extractBareHostFromEndpoint(rec.hostId))) {
                    return rec;
                }
            }
        }
        return null;
    }

    private boolean matchesRequiredKey(@Nullable PinnedHostRecord rec, @Nullable String requiredPubKeyHex) {
        return isUsableRecord(rec)
                && (requiredPubKeyHex == null || requiredPubKeyHex.equalsIgnoreCase(rec.serverPubKeyHex));
    }

    /**
     * Delegates to {@link VibeNetworkPolicy#resolveVspQuicEndpoint(String, int, String)} to build
     * the canonical {@code host:47999} or {@code [ipv6]:47999} VSP/1 single-port QUIC endpoint.
     */
    @NonNull
    public static String resolveVspServerEndpoint(
            @Nullable String host,
            int baseHttpPort,
            @Nullable PinnedHostRecord record
    ) {
        return VibeNetworkPolicy.resolveVspQuicEndpoint(
                host,
                baseHttpPort,
                record != null ? record.hostId : null);
    }

    private boolean isUsableRecord(@Nullable PinnedHostRecord rec) {
        return rec != null && isValidHex64(rec.serverPubKeyHex)
                && !prefs.contains(rejectionKey(VibeHostDiscoveryBridge.deriveUuidFromEd25519Hex(rec.serverPubKeyHex)));
    }

    @NonNull
    public Map<String, PinnedHostRecord> listPinnedHosts() {
        synchronized (PIN_LOCK) {
            Map<String, PinnedHostRecord> active = new LinkedHashMap<>(loadPinnedMapLocked());
            active.values().removeIf(record -> !isUsableRecord(record));
            return Collections.unmodifiableMap(active);
        }
    }

    public void removePinnedHost(@NonNull String hostIdentifier) {
        String normalizedHost = hostIdentifier.trim().toLowerCase(Locale.ROOT);
        synchronized (PIN_LOCK) {
            Map<String, PinnedHostRecord> map = loadPinnedMapLocked();
            if (map.remove(normalizedHost) != null) {
                prefs.edit().putString(KEY_PINNED_HOSTS_JSON, GSON.toJson(map, HOST_MAP_TYPE)).apply();
            }
        }
    }

    public void removeStaleHostIpPin(@Nullable String rawHost, @Nullable String currentPubKeyHex) {
        String bare = VibeNetworkPolicy.extractBareHostFromEndpoint(rawHost != null ? rawHost.trim().toLowerCase(Locale.ROOT) : "");
        if (bare.isEmpty()) return;
        synchronized (PIN_LOCK) {
            Map<String, PinnedHostRecord> map = loadPinnedMapLocked();
            boolean changed = map.entrySet().removeIf(entry -> {
                PinnedHostRecord rec = entry.getValue();
                if (rec == null) return true;
                if (currentPubKeyHex != null && currentPubKeyHex.equalsIgnoreCase(rec.serverPubKeyHex)) return false;
                String keyBare = VibeNetworkPolicy.extractBareHostFromEndpoint(entry.getKey());
                String recBare = rec.hostId != null ? VibeNetworkPolicy.extractBareHostFromEndpoint(rec.hostId) : "";
                return bare.equals(keyBare) || bare.equals(recBare);
            });
            if (changed) {
                prefs.edit().putString(KEY_PINNED_HOSTS_JSON, GSON.toJson(map, HOST_MAP_TYPE)).apply();
            }
        }
    }

    public void purgePinnedComputer(@Nullable String uuid, @Nullable String... addresses) {
        String cleanUuid = uuid != null ? uuid.trim().toLowerCase(Locale.ROOT) : "";
        String uuidHex32 = cleanUuid.replace("-", "");
        boolean hasHex32Uuid = uuidHex32.length() == 32;
        java.util.Set<String> bareHosts = new java.util.HashSet<>();
        if (addresses != null) {
            for (String addr : addresses) {
                if (addr != null && !addr.trim().isEmpty()) {
                    String bare = VibeNetworkPolicy.extractBareHostFromEndpoint(addr.trim().toLowerCase(Locale.ROOT));
                    if (!bare.isEmpty()) bareHosts.add(bare);
                }
            }
        }
        synchronized (PIN_LOCK) {
            Map<String, PinnedHostRecord> map = loadPinnedMapLocked();
            if (map.isEmpty()) return;
            PinnedHostRecord uuidRec = !cleanUuid.isEmpty() ? map.get(cleanUuid) : null;
            final String targetPubKey = uuidRec != null && isValidHex64(uuidRec.serverPubKeyHex) ? uuidRec.serverPubKeyHex.toLowerCase(Locale.ROOT) : null;
            boolean changed = map.entrySet().removeIf(entry -> {
                String key = entry.getKey() != null ? entry.getKey().toLowerCase(Locale.ROOT) : "";
                PinnedHostRecord rec = entry.getValue();
                if (!cleanUuid.isEmpty() && cleanUuid.equals(key)) return true;
                if (rec == null) return false;
                String recPub = rec.serverPubKeyHex != null ? rec.serverPubKeyHex.toLowerCase(Locale.ROOT) : "";
                if (targetPubKey != null && targetPubKey.equals(recPub)) return true;
                if (hasHex32Uuid && recPub.length() == 64 && recPub.startsWith(uuidHex32)) return true;
                if (!bareHosts.isEmpty()) {
                    String keyBare = VibeNetworkPolicy.extractBareHostFromEndpoint(key);
                    String recBare = rec.hostId != null
                            ? VibeNetworkPolicy.extractBareHostFromEndpoint(rec.hostId.toLowerCase(Locale.ROOT))
                            : "";
                    return bareHosts.contains(keyBare) || bareHosts.contains(recBare);
                }
                return false;
            });
            if (changed) {
                prefs.edit().putString(KEY_PINNED_HOSTS_JSON, GSON.toJson(map, HOST_MAP_TYPE)).apply();
            }
        }
    }

    /** Only the dedicated identity owned by this PIN dialog is cancelled. */
    public void cancelPendingPin() {
        synchronized (lock) {
            pinWaitCancelled = true;
            releaseNativeHandle();
        }
    }

    void acceptManualPin(String endpoint, String publicKey, int permissions) {
        synchronized (lock) {
            if (pinWaitCancelled) throw new java.util.concurrent.CancellationException();
            pinHostPublicKey(endpoint, publicKey, permissions);
        }
    }

    public void releaseNativeHandle() {
        synchronized (lock) {
            if (activeNativeHandle != 0L && VibeQuicNativeBridge.isNativeLoaded()) {
                VibeQuicNativeBridge.nativeDestroyIdentity(activeNativeHandle);
            }
            activeNativeHandle = 0L;
        }
    }

    @NonNull
    private Map<String, PinnedHostRecord> loadPinnedMapLocked() {
        String raw = prefs.getString(KEY_PINNED_HOSTS_JSON, null);
        if (raw == null || raw.trim().isEmpty()) {
            return new LinkedHashMap<>();
        }
        try {
            Map<String, PinnedHostRecord> parsed = GSON.fromJson(raw, HOST_MAP_TYPE);
            return parsed != null ? parsed : new LinkedHashMap<>();
        } catch (RuntimeException e) {
            return new LinkedHashMap<>();
        }
    }

    public static boolean isValidHex64(@Nullable String candidate) {
        if (candidate == null || candidate.length() != 64) {
            return false;
        }
        for (int i = 0; i < 64; i++) {
            char c = candidate.charAt(i);
            boolean hex = (c >= '0' && c <= '9')
                    || (c >= 'a' && c <= 'f')
                    || (c >= 'A' && c <= 'F');
            if (!hex) {
                return false;
            }
        }
        return true;
    }

    @NonNull
    private static String normalizeHex64(@NonNull String hex) {
        String trimmed = hex.trim().toLowerCase(Locale.ROOT);
        if (!isValidHex64(trimmed)) {
            throw new IllegalArgumentException("Expected 64-char Ed25519 hex public key");
        }
        return trimmed;
    }

    @NonNull
    private static String sanitizeToken(@Nullable String input) {
        if (input == null || input.trim().isEmpty()) {
            return "vvremote-android";
        }
        String cleaned = input.trim().replaceAll("[^A-Za-z0-9._-]", "_");
        return cleaned.isEmpty() ? "vvremote-android" : cleaned;
    }
}
