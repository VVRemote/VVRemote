package com.limelight.vibe;

import android.content.Context;
import android.os.SystemClock;
import android.text.TextUtils;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.google.gson.Gson;
import com.google.gson.annotations.SerializedName;
import com.limelight.R;
import com.limelight.computers.ComputerManagerService;
import com.limelight.easytier.EasyTierController;
import com.limelight.easytier.MeshProbePolicy;
import com.limelight.nvstream.StreamPortProfile;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.PairingManager;
import com.limelight.utils.NetHelper;

import java.net.DatagramPacket;
import java.net.DatagramSocket;
import java.net.Inet4Address;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.net.NetworkInterface;
import java.nio.charset.StandardCharsets;
import java.security.SecureRandom;
import java.util.ArrayList;
import java.util.Collections;
import java.util.Enumeration;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Objects;
import java.util.UUID;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicLong;
import java.util.function.Consumer;

/**
 * Bridges VSP/1 {@code VSPD1} UDP LAN discovery ({@code 47998/udp}), single-port QUIC {@code 47999/udp}
 * host liveness polling, strict physical-LAN PIN pairing gating, and {@code vsp://pair} QR/key
 * enrollment into {@link ComputerManagerService}.
 */
public final class VibeHostDiscoveryBridge {

    public static final int VSP_LAN_BEACON_PORT = 47998;
    public static final String VSP_LAN_MULTICAST_IPV4 = "239.255.86.83";
    public static final String SYNTHETIC_DESKTOP_APPLIST_XML =
            "<root status_code=\"200\"><App><AppTitle>Desktop</AppTitle><ID>1</ID>"
                    + "<IsHdrSupported>1</IsHdrSupported></App></root>";

    private static final byte[] DISCOVER_MAGIC_BYTES =
            "VSPD1_DISCOVER".getBytes(StandardCharsets.US_ASCII);
    private static final String ANNOUNCE_MAGIC = "VSPD1";
    private static final long MIN_BG_DISCOVERY_INTERVAL_MS = 2500L;

    private static final Gson GSON = new Gson();
    private static final SecureRandom RNG = new SecureRandom();
    private static final AtomicBoolean SCAN_IN_FLIGHT = new AtomicBoolean(false);
    private static final AtomicLong LAST_SCAN_UPTIME_MS = new AtomicLong(0L);
    private static final Map<String, String> KNOWN_HOST_PUBKEYS = new ConcurrentHashMap<>();

    public static final class LanHostAnnouncement {
        @SerializedName("magic")
        public String magic;
        @SerializedName("host_name")
        public String hostName;
        @SerializedName("ed25519_pubkey_hex")
        public String ed25519PubkeyHex;
        @SerializedName("quic_port")
        public int quicPort;
        @SerializedName("virtual_display_capable")
        public Boolean virtualDisplayCapable;
        @SerializedName("virtual_display_driver_ready")
        public Boolean virtualDisplayDriverReady;
    }

    private VibeHostDiscoveryBridge() {
    }

    @NonNull
    public static String generateSixDigitPin() {
        int val = RNG.nextInt(1_000_000);
        return String.format(Locale.ROOT, "%06d", val);
    }

    @NonNull
    public static String formatGroupedSixDigitPin(@NonNull String pin) {
        String clean = pin.trim();
        if (clean.length() == 6) {
            return clean.substring(0, 3) + " " + clean.substring(3);
        }
        return clean;
    }

    @NonNull
    public static String deriveUuidFromEd25519Hex(@NonNull String ed25519Hex) {
        String clean = ed25519Hex.trim().toLowerCase(Locale.ROOT);
        if (VibeEd25519IdentityManager.isValidHex64(clean)) {
            return clean.substring(0, 8) + "-"
                    + clean.substring(8, 12) + "-"
                    + clean.substring(12, 16) + "-"
                    + clean.substring(16, 20) + "-"
                    + clean.substring(20, 32);
        }
        return UUID.nameUUIDFromBytes(clean.getBytes(StandardCharsets.UTF_8)).toString();
    }

    public static boolean isVspNativeOnlyComputer(@Nullable ComputerDetails details) {
        return details != null && details.serverCert == null && details.httpsPort == 0;
    }

    public static boolean isVirtualDisplayReady(@Nullable ComputerDetails details) {
        if (details == null) {
            return false;
        }
        return (details.vDisplaySupported && details.vDisplayDriverReady)
                || isVspNativeOnlyComputer(details);
    }

    public static void applyVspVirtualDisplayCapabilities(
            @NonNull ComputerDetails details,
            @Nullable LanHostAnnouncement ann
    ) {
        details.vDisplaySupported = (ann == null || ann.virtualDisplayCapable == null || ann.virtualDisplayCapable);
        details.vDisplayDriverReady = details.vDisplaySupported
                && (ann == null || ann.virtualDisplayDriverReady == null || ann.virtualDisplayDriverReady);
    }

    /**
     * Strictly checks whether {@code details} is currently reached over a physical local network
     * (excluding EasyTier virtual mesh {@code 10.144.0.0/16}, CGNAT {@code 100.64.0.0/10},
     * Clash Fake-IP {@code 198.18.0.0/15}, and public WAN endpoints).
     */
    public static boolean isStrictPhysicalLanComputer(@Nullable ComputerDetails details) {
        if (details == null) {
            return false;
        }
        if (details.easyTierAddress != null
                && !TextUtils.isEmpty(details.easyTierAddress.address)
                && (details.activeAddress == null
                || TextUtils.equals(details.activeAddress.address, details.easyTierAddress.address))) {
            return false;
        }
        ComputerDetails.AddressTuple candidate = details.activeAddress != null
                ? details.activeAddress
                : details.localAddress;
        if (candidate == null || TextUtils.isEmpty(candidate.address)) {
            return false;
        }
        return isStrictPhysicalLanHost(candidate.address);
    }

    public static boolean isStrictPhysicalLanHost(@Nullable String rawHost) {
        if (rawHost == null) {
            return false;
        }
        String bare = VibeNetworkPolicy.extractBareHostFromEndpoint(rawHost.trim())
                .toLowerCase(Locale.ROOT);
        if (bare.isEmpty()) {
            return false;
        }
        if (bare.startsWith("fe80:") || bare.endsWith(".local")) {
            return true;
        }
        String ipv4 = NetHelper.extractCanonicalIpv4FromHost(bare);
        if (ipv4 == null) {
            return false;
        }
        String[] parts = ipv4.split("\\.");
        if (parts.length != 4) {
            return false;
        }
        try {
            int a = Integer.parseInt(parts[0]);
            int b = Integer.parseInt(parts[1]);
            if (a == 10 && (b == 144 || b == 126)) {
                return false;
            }
            return (a == 192 && b == 168)
                    || (a == 172 && b >= 16 && b <= 31)
                    || a == 10;
        } catch (NumberFormatException e) {
            return false;
        }
    }

    @Nullable
    public static String lookupKnownHostPubKey(@Nullable String hostOrUuid) {
        if (hostOrUuid == null || hostOrUuid.trim().isEmpty()) {
            return null;
        }
        return KNOWN_HOST_PUBKEYS.get(hostOrUuid.trim().toLowerCase(Locale.ROOT));
    }

    public static void rememberKnownHostPubKey(
            @Nullable String host,
            @Nullable String uuid,
            @Nullable String pubkeyHex
    ) {
        if (pubkeyHex == null || !VibeEd25519IdentityManager.isValidHex64(pubkeyHex)) {
            return;
        }
        String cleanFp = pubkeyHex.trim().toLowerCase(Locale.ROOT);
        if (host != null && !host.trim().isEmpty()) {
            String bare = VibeNetworkPolicy.extractBareHostFromEndpoint(host.trim()).toLowerCase(Locale.ROOT);
            if (!bare.isEmpty()) {
                KNOWN_HOST_PUBKEYS.put(bare, cleanFp);
            }
        }
        if (uuid != null && !uuid.trim().isEmpty()) {
            KNOWN_HOST_PUBKEYS.put(uuid.trim().toLowerCase(Locale.ROOT), cleanFp);
        }
    }

    public static void forgetComputer(@NonNull Context context, @Nullable ComputerDetails d) {
        LAST_SCAN_UPTIME_MS.set(0L);
        if (d == null) {
            return;
        }
        List<String> addrs = new ArrayList<>();
        ComputerDetails.AddressTuple[] tuples = new ComputerDetails.AddressTuple[]{
                d.activeAddress, d.localAddress, d.manualAddress, d.easyTierAddress, d.remoteAddress, d.ipv6Address
        };
        for (ComputerDetails.AddressTuple t : tuples) {
            if (t != null && !TextUtils.isEmpty(t.address)) {
                String bare = VibeNetworkPolicy.extractBareHostFromEndpoint(t.address.trim()).toLowerCase(Locale.ROOT);
                if (!bare.isEmpty()) {
                    addrs.add(bare);
                    KNOWN_HOST_PUBKEYS.remove(bare);
                }
            }
        }
        String cleanUuid = d.uuid != null ? d.uuid.trim().toLowerCase(Locale.ROOT) : "";
        String knownFp = !cleanUuid.isEmpty() ? KNOWN_HOST_PUBKEYS.remove(cleanUuid) : null;
        String uuidHex32 = cleanUuid.replace("-", "");
        if (!cleanUuid.isEmpty()) {
            KNOWN_HOST_PUBKEYS.entrySet().removeIf(e -> {
                String v = e.getValue();
                if (v == null) return false;
                if (knownFp != null && knownFp.equalsIgnoreCase(v)) return true;
                return uuidHex32.length() == 32 && v.toLowerCase(Locale.ROOT).startsWith(uuidHex32);
            });
        }
        new VibeEd25519IdentityManager(context).purgePinnedComputer(
                d.uuid, addrs.toArray(new String[0]));
    }

    @Nullable
    public static String probeLiveHostPubKey(@Nullable String vspEndpointOrHost, int timeoutMs) {
        if (vspEndpointOrHost == null || vspEndpointOrHost.trim().isEmpty()) {
            return null;
        }
        int explicit = VibeNetworkPolicy.parseExplicitPort(vspEndpointOrHost.trim());
        int quicPort = explicit > 0 ? explicit : StreamPortProfile.DEFAULT_VSP_QUIC_UDP_PORT;
        return probeLiveHostPubKey(vspEndpointOrHost, quicPort, timeoutMs);
    }

    @Nullable
    public static String probeLiveHostPubKey(@Nullable String rawHost, int quicPort, int timeoutMs) {
        if (rawHost == null || rawHost.trim().isEmpty()) {
            return null;
        }
        String bare = VibeNetworkPolicy.extractBareHostFromEndpoint(rawHost.trim());
        if (bare.isEmpty()) {
            return null;
        }
        int beaconPort = (quicPort <= 0 || quicPort == StreamPortProfile.DEFAULT_VSP_QUIC_UDP_PORT)
                ? VSP_LAN_BEACON_PORT
                : Math.max(1024, quicPort - 1);
        LanHostAnnouncement ann = probeUnicastBeacon(bare, beaconPort, timeoutMs);
        if (ann != null && VibeEd25519IdentityManager.isValidHex64(ann.ed25519PubkeyHex)) {
            return ann.ed25519PubkeyHex.trim().toLowerCase(Locale.ROOT);
        }
        return null;
    }

    @Nullable
    public static String extractPrimaryHostIp(@Nullable ComputerDetails d) {
        if (d == null) {
            return null;
        }
        ComputerDetails.AddressTuple[] candidates = new ComputerDetails.AddressTuple[]{
                d.activeAddress, d.localAddress, d.manualAddress, d.easyTierAddress, d.remoteAddress, d.ipv6Address
        };
        for (ComputerDetails.AddressTuple t : candidates) {
            if (t != null && !TextUtils.isEmpty(t.address)) {
                String bare = VibeNetworkPolicy.extractBareHostFromEndpoint(t.address.trim()).toLowerCase(Locale.ROOT);
                if (!bare.isEmpty()) {
                    return bare;
                }
            }
        }
        return null;
    }

    public static boolean sharesPrimaryHostIp(@Nullable ComputerDetails a, @Nullable ComputerDetails b) {
        if (a == null || b == null) {
            return false;
        }
        String ipA = extractPrimaryHostIp(a);
        String ipB = extractPrimaryHostIp(b);
        return ipA != null && ipA.equals(ipB);
    }

    /** Only fold an address-only record into a device. An IP may be reassigned or shared. */
    public static boolean matchesDiscoveredComputer(@NonNull ComputerDetails a, @NonNull ComputerDetails b) {
        if (a == b || (!TextUtils.isEmpty(a.uuid) && a.uuid.equalsIgnoreCase(b.uuid))) return true;
        String left = lookupKnownHostPubKey(a.uuid), right = lookupKnownHostPubKey(b.uuid);
        if (left != null && right != null) return left.equalsIgnoreCase(right);
        if (a.pairState == PairingManager.PairState.PAIRED && b.pairState == PairingManager.PairState.PAIRED) return false;
        if (isVspNativeOnlyComputer(a) && isVspNativeOnlyComputer(b)
                && !TextUtils.isEmpty(a.uuid) && !TextUtils.isEmpty(b.uuid)) return false;
        return sharesAnyConcreteHostIp(a, b);
    }

    public static boolean sharesAnyConcreteHostIp(@Nullable ComputerDetails a, @Nullable ComputerDetails b) {
        if (a == null || b == null) return false;
        ComputerDetails.AddressTuple[] listA = new ComputerDetails.AddressTuple[]{
                a.activeAddress, a.localAddress, a.easyTierAddress, a.manualAddress, a.remoteAddress, a.ipv6Address};
        ComputerDetails.AddressTuple[] listB = new ComputerDetails.AddressTuple[]{
                b.activeAddress, b.localAddress, b.easyTierAddress, b.manualAddress, b.remoteAddress, b.ipv6Address};
        for (ComputerDetails.AddressTuple ta : listA) {
            if (ta == null || TextUtils.isEmpty(ta.address)) continue;
            String bareA = VibeNetworkPolicy.extractBareHostFromEndpoint(ta.address.trim()).toLowerCase(Locale.ROOT);
            if (bareA.isEmpty()) continue;
            for (ComputerDetails.AddressTuple tb : listB) {
                if (tb == null || TextUtils.isEmpty(tb.address)) continue;
                String bareB = VibeNetworkPolicy.extractBareHostFromEndpoint(tb.address.trim()).toLowerCase(Locale.ROOT);
                if (bareA.equals(bareB) && (ta.port == tb.port || ta.port <= 0 || tb.port <= 0)) return true;
            }
        }
        return false;
    }

    public static boolean isGenericPlaceholderName(@Nullable String name) {
        if (TextUtils.isEmpty(name)) return true;
        String value = name.trim();
        return value.startsWith("VV远程 (") || value.startsWith("VV遠程 (")
                || value.startsWith("VV Remote (") || value.startsWith("VVRemote (");
    }

    private static String fallbackName(Context context, String address) {
        return context.getString(R.string.app_label) + " (" + address + ")";
    }

    public static void mergeExistingComputerIntoDiscovered(
            @NonNull ComputerDetails existing,
            @NonNull ComputerDetails discovered
    ) {
        discovered.vDisplaySupported |= existing.vDisplaySupported;
        discovered.vDisplayDriverReady |= existing.vDisplayDriverReady;
        if (!isGenericPlaceholderName(existing.name) && isGenericPlaceholderName(discovered.name)) {
            discovered.name = existing.name;
        }
        if (existing.pairState == PairingManager.PairState.PAIRED) {
            discovered.pairState = PairingManager.PairState.PAIRED;
        }
        if (existing.state == ComputerDetails.State.ONLINE
                && existing.localAddress != null
                && Objects.equals(existing.activeAddress, existing.localAddress)
                && discovered.localAddress == null) {
            discovered.localAddress = existing.localAddress;
            discovered.activeAddress = existing.localAddress;
        }
    }

    public static boolean isComputerPaired(@NonNull Context context, @Nullable ComputerDetails d) {
        if (d == null) {
            return false;
        }
        if (VibeEd25519IdentityManager.requiresPairing(context, d.uuid)) return false;
        if (d.pairState == PairingManager.PairState.PAIRED || d.serverCert != null) {
            return true;
        }
        VibeEd25519IdentityManager idMgr = new VibeEd25519IdentityManager(context);
        String hostIp = extractPrimaryHostIp(d);
        int basePort = d.activeAddress != null
                ? d.activeAddress.port
                : (d.localAddress != null ? d.localAddress.port : StreamPortProfile.DEFAULT_HTTP_PORT);
        VibeEd25519IdentityManager.PinnedHostRecord pinned =
                idMgr.findPinnedHostForSession(hostIp != null ? hostIp : "", basePort, d.uuid);
        if (pinned == null) {
            return false;
        }
        String liveFp = d.uuid != null ? lookupKnownHostPubKey(d.uuid) : null;
        if (liveFp == null && hostIp != null) {
            liveFp = lookupKnownHostPubKey(hostIp);
        }
        return liveFp == null || liveFp.equalsIgnoreCase(pinned.serverPubKeyHex);
    }

    public static int resolveBaseHttpPortFromInputPort(int port) {
        if (port <= 0) {
            return StreamPortProfile.DEFAULT_HTTP_PORT;
        }
        if (port >= StreamPortProfile.DEFAULT_VSP_QUIC_UDP_PORT) {
            int delta = port - StreamPortProfile.DEFAULT_VSP_QUIC_UDP_PORT;
            int derived = StreamPortProfile.DEFAULT_HTTP_PORT + delta;
            if (derived > 0 && derived <= 65535) {
                return derived;
            }
        }
        return port;
    }

    @Nullable
    public static ComputerDetails tryPollVspHost(
            @NonNull Context context,
            @Nullable ComputerDetails existing,
            @Nullable ComputerDetails.AddressTuple address
    ) {
        if (address == null || TextUtils.isEmpty(address.address)) {
            return null;
        }
        String bareHost = VibeNetworkPolicy.extractBareHostFromEndpoint(address.address);
        if (bareHost.isEmpty() || NetHelper.isLoopbackOrUnspecifiedOrMulticastHost(bareHost)) {
            return null;
        }
        int baseHttpPort = resolveBaseHttpPortFromInputPort(address.port);
        int quicPort = (address.port == StreamPortProfile.DEFAULT_VSP_QUIC_UDP_PORT
                || address.port > 47990)
                ? address.port
                : StreamPortProfile.deriveVspQuicUdpPort(baseHttpPort);
        int beaconPort = (quicPort == StreamPortProfile.DEFAULT_VSP_QUIC_UDP_PORT)
                ? VSP_LAN_BEACON_PORT
                : Math.max(1024, quicPort - 1);

        VibeEd25519IdentityManager idMgr = new VibeEd25519IdentityManager(context);
        String selfFp = idMgr.publicKeyForDiscovery();
        EasyTierController etCtrl = EasyTierController.getInstance(context);
        boolean isEasyTierTarget = bareHost.startsWith("10.144.")
                || (existing != null && address.equals(existing.easyTierAddress))
                || etCtrl.isActiveManagedTunnelHost(bareHost);

        LanHostAnnouncement ann = null;
        if (!isEasyTierTarget) {
            ann = probeUnicastBeacon(bareHost, beaconPort, 110);
            if (ann == null) {
                ann = probeUnicastBeacon(bareHost, beaconPort, 130);
            }
        }
        String probedFpHex = null;
        if (ann != null && VibeEd25519IdentityManager.isValidHex64(ann.ed25519PubkeyHex)) {
            if (ann.ed25519PubkeyHex.trim().equalsIgnoreCase(selfFp)) {
                return null;
            }
            if (ann.quicPort >= 1024 && ann.quicPort <= 65534) {
                quicPort = ann.quicPort;
                baseHttpPort = resolveBaseHttpPortFromInputPort(quicPort);
            }
        } else {
            String vspEp = VibeNetworkPolicy.formatSocketEndpoint(bareHost, quicPort);
            int timeout = 300;
            if (isEasyTierTarget) {
                // A signed Peer RPC reply can establish identity before either direct path is ready.
                timeout = MeshProbePolicy.timeoutMs(etCtrl.currentRoutes(), bareHost);
            }
            String probeRes = VibeQuicNativeBridge.probeHostEndpointIdentity(vspEp, 0, timeout);
            if (probeRes == null) {
                return null;
            }
            int barIdx = probeRes.indexOf('|');
            String rttPart = barIdx >= 0 ? probeRes.substring(0, barIdx).trim() : probeRes.trim();
            try {
                if (Integer.parseInt(rttPart) < 0) return null;
            } catch (NumberFormatException e) {
                return null;
            }
            if (barIdx >= 0 && barIdx + 1 < probeRes.length()) {
                String candFp = probeRes.substring(barIdx + 1).trim().toLowerCase(Locale.ROOT);
                if (VibeEd25519IdentityManager.isValidHex64(candFp)) {
                    if (candFp.equalsIgnoreCase(selfFp)) {
                        return null;
                    }
                    probedFpHex = candFp;
                }
            }
        }

        String liveAnnFp = (ann != null && VibeEd25519IdentityManager.isValidHex64(ann.ed25519PubkeyHex))
                ? ann.ed25519PubkeyHex.trim().toLowerCase(Locale.ROOT)
                : probedFpHex;
        // A mesh VIP can be reassigned. Only a fresh identity reply can move a card.
        if (Thread.currentThread().isInterrupted() || (isEasyTierTarget && liveAnnFp == null)) return null;
        String fpHex = liveAnnFp != null ? liveAnnFp : lookupKnownHostPubKey(bareHost);
        if (fpHex == null && existing != null && !TextUtils.isEmpty(existing.uuid)) {
            fpHex = lookupKnownHostPubKey(existing.uuid);
        }
        if (fpHex == null) {
            VibeEd25519IdentityManager.PinnedHostRecord prePinned =
                    idMgr.findPinnedHostForSession(bareHost, baseHttpPort, existing != null ? existing.uuid : null);
            if (prePinned != null && VibeEd25519IdentityManager.isValidHex64(prePinned.serverPubKeyHex)) {
                fpHex = prePinned.serverPubKeyHex.trim().toLowerCase(Locale.ROOT);
            }
        }
        String resolvedUuid = fpHex != null
                ? deriveUuidFromEd25519Hex(fpHex)
                : (existing != null && !TextUtils.isEmpty(existing.uuid)
                ? existing.uuid
                : UUID.nameUUIDFromBytes((bareHost + ":" + quicPort).getBytes(StandardCharsets.UTF_8)).toString());
        if (existing != null && !TextUtils.isEmpty(existing.uuid) && !existing.uuid.equals(resolvedUuid)) {
            return null;
        }
        VibeEd25519IdentityManager.PinnedHostRecord pinned =
                idMgr.findPinnedHostForSession(bareHost, baseHttpPort, resolvedUuid);
        if (liveAnnFp != null) {
            if (pinned != null && resolvedUuid.equals(deriveUuidFromEd25519Hex(pinned.serverPubKeyHex))
                    && !liveAnnFp.equalsIgnoreCase(pinned.serverPubKeyHex)) return null;
            idMgr.removeStaleHostIpPin(bareHost, liveAnnFp);
        }
        if (fpHex != null) rememberKnownHostPubKey(bareHost, resolvedUuid, fpHex);
        boolean keyMatchesPin = pinned != null
                && (fpHex == null || fpHex.equalsIgnoreCase(pinned.serverPubKeyHex));
        String etHostName = isEasyTierTarget ? etCtrl.lookupPeerHostname(bareHost) : null;
        String cleanExistingName = (existing != null && !isGenericPlaceholderName(existing.name))
                ? existing.name
                : null;
        ComputerDetails out = new ComputerDetails();
        out.state = ComputerDetails.State.ONLINE;
        out.uuid = resolvedUuid;
        out.name = (ann != null && !TextUtils.isEmpty(ann.hostName))
                ? ann.hostName.trim()
                : (cleanExistingName != null
                ? cleanExistingName
                : (!TextUtils.isEmpty(etHostName)
                ? etHostName
                : fallbackName(context, bareHost)));
        out.httpsPort = 0;
        applyVspVirtualDisplayCapabilities(out, ann);
        if (ann == null && existing != null) {
            out.vDisplaySupported |= existing.vDisplaySupported;
            out.vDisplayDriverReady |= existing.vDisplayDriverReady;
        }
        out.pairState = keyMatchesPin
                ? PairingManager.PairState.PAIRED
                : PairingManager.PairState.NOT_PAIRED;
        ComputerDetails.AddressTuple canonicalTuple =
                new ComputerDetails.AddressTuple(bareHost, baseHttpPort);
        out.activeAddress = canonicalTuple;
        if (isEasyTierTarget) {
            out.easyTierAddress = canonicalTuple;
            out.meshRouteCost = etCtrl.peerRouteCost(bareHost);
            if (out.meshRouteCost > 1 && keyMatchesPin && liveAnnFp != null && VibeQuicNativeBridge.isNativeLoaded())
                VibeQuicNativeBridge.nativePrewarmMesh(VibeNetworkPolicy.formatSocketEndpoint(bareHost, quicPort), liveAnnFp);
            if (out.meshRouteCost > 1 && MeshProbePolicy.directOnly(etCtrl.getConfig(), etCtrl.isRelayOnlyOnce()))
                out.meshStage = ComputerDetails.MeshStage.DIRECT;
        } else if (isStrictPhysicalLanHost(bareHost)) {
            out.localAddress = canonicalTuple;
        } else {
            out.manualAddress = canonicalTuple;
        }
        return out;
    }

    public static void triggerAsyncLanDiscovery(
            @NonNull final Context context,
            @NonNull final Consumer<ComputerDetails> onDiscovered
    ) {
        long now = SystemClock.uptimeMillis();
        if (now - LAST_SCAN_UPTIME_MS.get() < MIN_BG_DISCOVERY_INTERVAL_MS) {
            return;
        }
        if (!SCAN_IN_FLIGHT.compareAndSet(false, true)) {
            return;
        }
        LAST_SCAN_UPTIME_MS.set(now);
        Thread worker = new Thread(() -> {
            try {
                for (ComputerDetails found : discoverLanVspComputers(context, 180)) {
                    onDiscovered.accept(found);
                }
            } finally {
                SCAN_IN_FLIGHT.set(false);
            }
        }, "Vsp-LanBeaconScan");
        worker.setDaemon(true);
        worker.start();
    }

    @NonNull
    public static List<ComputerDetails> discoverLanVspComputers(@NonNull Context context, int timeoutMs) {
        VibeEd25519IdentityManager idMgr = new VibeEd25519IdentityManager(context);
        String selfFp = idMgr.publicKeyForDiscovery();
        Map<String, ComputerDetails> byUuid = new LinkedHashMap<>();

        try (DatagramSocket sock = new DatagramSocket()) {
            sock.setBroadcast(true);
            sock.setSoTimeout(Math.max(30, Math.min(80, timeoutMs / 2)));
            List<InetAddress> targets = new ArrayList<>();
            targets.add(InetAddress.getByName(VSP_LAN_MULTICAST_IPV4));
            targets.add(InetAddress.getByName("255.255.255.255"));
            collectLocalSubnetBroadcasts(targets);

            for (InetAddress target : targets) {
                try {
                    DatagramPacket pkt = new DatagramPacket(
                            DISCOVER_MAGIC_BYTES, DISCOVER_MAGIC_BYTES.length, target, VSP_LAN_BEACON_PORT);
                    sock.send(pkt);
                } catch (Exception ignored) {
                }
            }

            long deadline = System.nanoTime() + Math.max(60, timeoutMs) * 1_000_000L;
            int idleReads = (Math.max(60, timeoutMs) + sock.getSoTimeout() - 1) / sock.getSoTimeout();
            byte[] buf = new byte[2048];
            while (System.nanoTime() < deadline && !Thread.currentThread().isInterrupted()) {
                DatagramPacket resp = new DatagramPacket(buf, buf.length);
                try {
                    sock.receive(resp);
                } catch (java.net.SocketTimeoutException timeout) {
                    if (--idleReads <= 0) break;
                    continue;
                }
                String srcHost = resp.getAddress() != null ? resp.getAddress().getHostAddress() : null;
                if (TextUtils.isEmpty(srcHost) || NetHelper.isLoopbackOrUnspecifiedOrMulticastHost(srcHost)) {
                    continue;
                }
                LanHostAnnouncement ann = parseAnnouncement(buf, resp.getLength());
                if (ann == null || ann.ed25519PubkeyHex.equalsIgnoreCase(selfFp)) {
                    continue;
                }
                String fpLower = ann.ed25519PubkeyHex.toLowerCase(Locale.ROOT);
                String uuid = deriveUuidFromEd25519Hex(fpLower);
                int baseHttpPort = resolveBaseHttpPortFromInputPort(ann.quicPort);
                idMgr.removeStaleHostIpPin(srcHost, fpLower);
                KNOWN_HOST_PUBKEYS.put(srcHost.toLowerCase(Locale.ROOT), fpLower);
                KNOWN_HOST_PUBKEYS.put(uuid.toLowerCase(Locale.ROOT), fpLower);

                ComputerDetails details = new ComputerDetails();
                details.state = ComputerDetails.State.ONLINE;
                details.uuid = uuid;
                details.name = !TextUtils.isEmpty(ann.hostName) ? ann.hostName.trim() : fallbackName(context, srcHost);
                details.httpsPort = 0;
                applyVspVirtualDisplayCapabilities(details, ann);
                ComputerDetails.AddressTuple tuple = new ComputerDetails.AddressTuple(srcHost, baseHttpPort);
                details.localAddress = tuple;
                details.activeAddress = tuple;
                VibeEd25519IdentityManager.PinnedHostRecord pinned =
                        idMgr.findPinnedHostForSession(srcHost, baseHttpPort, uuid);
                details.pairState = (pinned != null && fpLower.equalsIgnoreCase(pinned.serverPubKeyHex))
                        ? PairingManager.PairState.PAIRED
                        : PairingManager.PairState.NOT_PAIRED;
                byUuid.put(uuid, details);
            }
        } catch (Exception ignored) {
        }
        return new ArrayList<>(byUuid.values());
    }

    @NonNull
    public static ComputerDetails enrollUriAndBuildComputer(
            @NonNull Context context,
            @NonNull String rawEnrollmentUri
    ) {
        VibeEd25519IdentityManager idMgr = new VibeEd25519IdentityManager(context);
        VibeEd25519IdentityManager.ParsedEnrollmentUri parsed =
                MeshInvitation.enroll(context, rawEnrollmentUri, idMgr);
        String uuid = deriveUuidFromEd25519Hex(parsed.pinnedServerPubKeyHex);
        String bareHost = VibeNetworkPolicy.extractBareHostFromEndpoint(parsed.hostAddress);
        int quicPort = VibePhysicalNicStunProber.parseExplicitPortOrDefault(
                parsed.hostAddress, VibeProtocolConstants.DEFAULT_VSP_QUIC_UDP_PORT);
        int baseHttpPort = resolveBaseHttpPortFromInputPort(quicPort);

        idMgr.pinHostPublicKey(uuid, parsed.pinnedServerPubKeyHex, VibeProtocolConstants.PERM_ALL_DEFAULT);
        idMgr.pinHostPublicKey(bareHost, parsed.pinnedServerPubKeyHex, VibeProtocolConstants.PERM_ALL_DEFAULT);
        KNOWN_HOST_PUBKEYS.put(bareHost.toLowerCase(Locale.ROOT), parsed.pinnedServerPubKeyHex);
        KNOWN_HOST_PUBKEYS.put(uuid.toLowerCase(Locale.ROOT), parsed.pinnedServerPubKeyHex);

        EasyTierController etCtrl = EasyTierController.getInstance(context);
        boolean isEasyTierTarget = bareHost.startsWith("10.144.")
                || etCtrl.isActiveManagedTunnelHost(bareHost);
        LanHostAnnouncement ann = isEasyTierTarget ? null : probeUnicastBeacon(bareHost, VSP_LAN_BEACON_PORT, 120);
        String etHostName = isEasyTierTarget ? etCtrl.lookupPeerHostname(bareHost) : null;
        ComputerDetails details = new ComputerDetails();
        details.state = ComputerDetails.State.ONLINE;
        details.uuid = uuid;
        details.name = (ann != null && !TextUtils.isEmpty(ann.hostName))
                ? ann.hostName.trim()
                : (!TextUtils.isEmpty(etHostName) ? etHostName : fallbackName(context, bareHost));
        details.httpsPort = 0;
        applyVspVirtualDisplayCapabilities(details, ann);
        details.pairState = PairingManager.PairState.PAIRED;
        ComputerDetails.AddressTuple tuple = new ComputerDetails.AddressTuple(bareHost, baseHttpPort);
        details.activeAddress = tuple;
        if (isEasyTierTarget) {
            details.easyTierAddress = tuple;
            etCtrl.bindComputerVirtualIp(uuid, bareHost, baseHttpPort);
        } else {
            details.manualAddress = tuple;
            if (isStrictPhysicalLanHost(bareHost)) {
                details.localAddress = tuple;
            }
        }
        return details;
    }

    @Nullable
    private static LanHostAnnouncement probeUnicastBeacon(@NonNull String host, int port, int timeoutMs) {
        try (DatagramSocket sock = new DatagramSocket()) {
            sock.setSoTimeout(Math.max(50, timeoutMs));
            InetSocketAddress target = new InetSocketAddress(host, port);
            DatagramPacket req = new DatagramPacket(
                    DISCOVER_MAGIC_BYTES, DISCOVER_MAGIC_BYTES.length, target);
            sock.send(req);
            byte[] buf = new byte[2048];
            DatagramPacket resp = new DatagramPacket(buf, buf.length);
            sock.receive(resp);
            return parseAnnouncement(buf, resp.getLength());
        } catch (Exception e) {
            return null;
        }
    }

    @Nullable
    private static LanHostAnnouncement parseAnnouncement(@NonNull byte[] buf, int len) {
        if (len <= 2) {
            return null;
        }
        try {
            String json = new String(buf, 0, len, StandardCharsets.UTF_8);
            LanHostAnnouncement ann = GSON.fromJson(json, LanHostAnnouncement.class);
            if (ann == null || !ANNOUNCE_MAGIC.equals(ann.magic)
                    || !VibeEd25519IdentityManager.isValidHex64(ann.ed25519PubkeyHex)
                    || ann.quicPort < 1024 || ann.quicPort > 65534) {
                return null;
            }
            return ann;
        } catch (Exception e) {
            return null;
        }
    }

    private static void collectLocalSubnetBroadcasts(@NonNull List<InetAddress> out) {
        try {
            Enumeration<NetworkInterface> ifaces = NetworkInterface.getNetworkInterfaces();
            if (ifaces == null) {
                return;
            }
            for (NetworkInterface nif : Collections.list(ifaces)) {
                if (!nif.isUp() || nif.isLoopback() || nif.isVirtual()) {
                    continue;
                }
                for (java.net.InterfaceAddress link : nif.getInterfaceAddresses()) {
                    InetAddress addr = link.getAddress(), broadcast = link.getBroadcast();
                    if (addr instanceof Inet4Address && broadcast instanceof Inet4Address
                            && isStrictPhysicalLanHost(addr.getHostAddress()) && !out.contains(broadcast))
                        out.add(broadcast);
                }
            }
        } catch (Exception ignored) {
        }
    }
}
