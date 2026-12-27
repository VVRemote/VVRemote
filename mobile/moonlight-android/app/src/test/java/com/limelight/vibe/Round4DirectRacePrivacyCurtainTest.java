package com.limelight.vibe;

import android.app.Activity;
import android.media.MediaFormat;

import com.limelight.Phase9ModernizationTest;
import com.limelight.TestLogSuppressor;
import com.limelight.binding.video.H264SpsBitstreamPatcher;
import com.limelight.binding.video.VendorCodecLowLatencyProfiles;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.preferences.StreamPrefContract;
import com.limelight.shadows.ShadowMoonBridge;

import org.jcodec.codecs.h264.H264Utils;
import org.jcodec.codecs.h264.io.model.SeqParameterSet;
import org.jcodec.codecs.h264.io.model.VUIParameters;
import org.jcodec.common.model.ColorSpace;
import org.junit.After;
import org.junit.BeforeClass;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

import java.io.File;
import java.net.DatagramPacket;
import java.net.DatagramSocket;
import java.net.InetAddress;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.stream.Collectors;
import java.util.stream.Stream;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

/**
 * Round 4 verification suite covering:
 * <ul>
 *     <li>1-tap live Windows {@code WDA_EXCLUDEFROMCAPTURE} Host Privacy Curtain quick toggle
 *         ({@code NOTICE_SET_PRIVACY_CURTAIN = 7}) &amp; default-off connect invariant;</li>
 *     <li>Multi-layer self-loopback anti-avalanche guard ({@code CONNECT_ERR_SELF_LOOPBACK = -409L});</li>
 *     <li>Direct-First (Zero-Relay-By-Default) {@code NET_CAPABILITY_NOT_VPN} physical-NIC
 *         20-byte RFC 5389 STUN single-port ({@code 47999}) Happy-Eyeballs racing, CGNAT/Fake-IP
 *         filtering, winning-route LRU cache, and strict relay gate;</li>
 *     <li>MediaCodec {@code KEY_LOW_LATENCY} + vendor zero-reorder profile &amp; H.264 SPS VUI
 *         {@code num_reorder_frames = 0} rewrite;</li>
 *     <li>Strict line-count ceilings across 100% of {@code moonlight-android} files.</li>
 * </ul>
 */
@Config(sdk = 33, shadows = {ShadowMoonBridge.class})
@RunWith(RobolectricTestRunner.class)
public class Round4DirectRacePrivacyCurtainTest {

    private static final String REMOTE_SERVER_HEX =
            "a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90";

    @BeforeClass
    public static void suppressLogs() {
        TestLogSuppressor.install();
    }

    @After
    public void tearDownInterceptors() {
        VibeQuicNativeBridge.setHostPrivacyCurtainInterceptorForTest(null);
        VibeQuicNativeBridge.setHostPrivacyScreenInterceptorForTest(null);
        VibeQuicNativeBridge.setDropSessionAbruptInterceptorForTest(null);
        VibeQuicNativeBridge.setHostAudioOutputModeInterceptorForTest(null);
        VibeQuicNativeBridge.setDirectStunProbeInterceptorForTest(null);
    }

    private static File resolveModuleFile(String moduleRelativePath) {
        File direct = new File("app/" + moduleRelativePath);
        return direct.exists() ? direct : new File(moduleRelativePath);
    }

    @Test
    public void privacyScreenPreservesBaseDisplayAndOnlyCommitsAcceptedChanges() {
        Activity activity = Robolectric.buildActivity(Activity.class).create().get();
        PreferenceConfiguration prefs = PreferenceConfiguration.readPreferences(activity);
        assertFalse(prefs.virtualDisplayAsSecondary);
        prefs.enableHostPrivacyScreen = true;
        prefs.useVirtualDisplay = false;
        prefs.adjustPhysicalDisplay = true;
        VibeMediaCapCatalog.CatalogSnapshot caps = new VibeMediaCapCatalog.CatalogSnapshot();
        com.google.gson.JsonObject offer = new com.google.gson.Gson().fromJson(
                caps.forLaunch(prefs, false), com.google.gson.JsonObject.class);
        assertTrue(offer.get("privacyScreen").getAsBoolean());
        assertTrue(offer.get("adjustPhysicalDisplay").getAsBoolean());
        assertFalse(offer.get("requestVirtualDisplay").getAsBoolean());
        prefs.enableHostPrivacyCurtain = true;
        VibeSessionCoordinator coord = new VibeSessionCoordinator(activity, prefs, 1920, 1080);
        assertTrue(coord.toggleHostPrivacyScreen(false));
        coord.bindActiveTransportHandle(88L, null);
        VibeQuicNativeBridge.setHostPrivacyScreenInterceptorForTest((h, on, restore) -> -1);
        assertTrue(coord.toggleHostPrivacyScreen(false));
        assertTrue(prefs.enableHostPrivacyScreen);
        VibeQuicNativeBridge.setHostPrivacyScreenInterceptorForTest((h, on, restore) -> {
            assertEquals(88L, h);
            assertTrue(restore);
            return 0;
        });
        assertFalse(coord.toggleHostPrivacyScreen(false));
        assertTrue(coord.isHostPrivacyCurtainEnabled());
        assertTrue(coord.toggleHostPrivacyScreen(false));
        assertFalse(coord.toggleHostPrivacyScreen(false));
        assertTrue(prefs.adjustPhysicalDisplay);
        coord.destroy();
    }

    @Test
    public void testLiveAudioOutputThreeWaySelectorAndPrivacyScreenInterlock() throws Exception {
        Activity activity = Robolectric.buildActivity(Activity.class).create().get();
        PreferenceConfiguration prefs = PreferenceConfiguration.readPreferences(activity);
        assertEquals(VibeProtocolConstants.AUDIO_OUTPUT_CONTROLLER, prefs.audioOutputMode);
        assertEquals(2, PreferenceConfiguration.parseAudioOutputMode(null, true));
        assertEquals(1, PreferenceConfiguration.parseAudioOutputMode("host", false));

        prefs.audioOutputMode = VibeProtocolConstants.AUDIO_OUTPUT_BOTH;
        prefs.enableHostPrivacyScreen = true;
        VibeMediaCapCatalog.CatalogSnapshot caps = new VibeMediaCapCatalog.CatalogSnapshot();
        com.google.gson.JsonObject offer = new com.google.gson.Gson().fromJson(
                caps.forLaunch(prefs, false), com.google.gson.JsonObject.class);
        assertEquals("both", offer.get("audioOutputMode").getAsString());

        prefs.enableHostPrivacyScreen = false;
        prefs.audioOutputMode = VibeProtocolConstants.AUDIO_OUTPUT_CONTROLLER;
        VibeSessionCoordinator coord = new VibeSessionCoordinator(activity, prefs, 1920, 1080);
        coord.bindActiveTransportHandle(88L, null);

        List<String> audioCalls = Collections.synchronizedList(new ArrayList<>());
        VibeQuicNativeBridge.setHostAudioOutputModeInterceptorForTest((h, mode) -> {
            audioCalls.add(h + ":" + mode);
            return 0;
        });
        VibeQuicNativeBridge.setHostPrivacyScreenInterceptorForTest((h, on, restore) -> 0);

        assertEquals(VibeProtocolConstants.AUDIO_OUTPUT_HOST,
                coord.setHostAudioOutputMode(VibeProtocolConstants.AUDIO_OUTPUT_HOST, true));
        assertFalse(coord.isLocalAudioPlaybackActive());
        assertEquals(VibeProtocolConstants.AUDIO_OUTPUT_BOTH,
                coord.setHostAudioOutputMode(VibeProtocolConstants.AUDIO_OUTPUT_BOTH, true));
        assertTrue(coord.isLocalAudioPlaybackActive());
        assertEquals(Arrays.asList("88:1", "88:2"), audioCalls);

        // Rejected RPC preserves prior mode
        VibeQuicNativeBridge.setHostAudioOutputModeInterceptorForTest((h, mode) -> -1);
        assertEquals(VibeProtocolConstants.AUDIO_OUTPUT_BOTH,
                coord.setHostAudioOutputMode(VibeProtocolConstants.AUDIO_OUTPUT_CONTROLLER, false));

        // Privacy Screen locks effective audio to controller (0) and restores base mode (2) on unlock
        assertTrue(coord.toggleHostPrivacyScreen(false));
        assertEquals(VibeProtocolConstants.AUDIO_OUTPUT_CONTROLLER, coord.getEffectiveAudioOutputMode());
        assertEquals(VibeProtocolConstants.AUDIO_OUTPUT_BOTH, coord.getBaseAudioOutputMode());
        assertTrue(coord.isLocalAudioPlaybackActive());
        assertEquals(VibeProtocolConstants.AUDIO_OUTPUT_CONTROLLER,
                coord.setHostAudioOutputMode(VibeProtocolConstants.AUDIO_OUTPUT_HOST, false));

        assertFalse(coord.toggleHostPrivacyScreen(false));
        assertEquals(VibeProtocolConstants.AUDIO_OUTPUT_BOTH, coord.getEffectiveAudioOutputMode());
        coord.destroy();

        String sectionXml = new String(
                Files.readAllBytes(resolveModuleFile("src/main/res/layout/vsp_sidebar_section.xml").toPath()),
                StandardCharsets.UTF_8);
        assertTrue(sectionXml.contains("@+id/segAudioController"));
        assertTrue(sectionXml.contains("@+id/segAudioHost"));
        assertTrue(sectionXml.contains("@+id/segAudioBoth"));
    }

    @Test
    public void intentionalHostEndAndHealthyIdleRecoveryAreDistinctFromNetworkFailure() {
        Activity activity = Robolectric.buildActivity(Activity.class).create().get();
        VibeSessionCoordinator coord = new VibeSessionCoordinator(activity,
                PreferenceConfiguration.readPreferences(activity), 1920, 1080);
        VibeSessionReconnectController link = new VibeSessionReconnectController(activity);
        List<String> events = new ArrayList<>();
        link.setOnDisconnectedListener(() -> events.add("network"));
        link.setHostDisconnectedListener(() -> events.add("host"));
        link.setRecoveredListener(() -> events.add("live"));
        VibeQuicNativeBridge.setDropSessionAbruptInterceptorForTest(h -> events.add("drop-" + h));
        coord.bindActiveTransportHandle(55L, null);
        link.onRecovered(coord, 54L);
        link.onHostDisconnected(coord, 54L, true);
        assertEquals(55L, coord.getActiveClientHandle());
        link.onRecovered(coord, 55L);
        link.onHostDisconnected(coord, 55L, true);
        link.onHostDisconnected(coord, 55L, true);
        assertEquals(Arrays.asList("live", "drop-55", "host"), events);
        assertFalse(link.isReconnecting());
        assertEquals(0L, coord.getActiveClientHandle());
        coord.destroy();
    }

    @Test
    public void testLivePrivacyCurtainDefaultOffAndOneTapToggleMidStream() throws Exception {
        assertEquals(7, VibeProtocolConstants.NOTICE_SET_PRIVACY_CURTAIN);
        assertEquals(7, VibeProtocolConstants.NOTICE_SET_PRIVACY_CURTAIN);
        assertEquals(-409L, VibeProtocolConstants.CONNECT_ERR_SELF_LOOPBACK);

        List<String> calls = Collections.synchronizedList(new ArrayList<>());
        VibeQuicNativeBridge.setHostPrivacyCurtainInterceptorForTest((handle, enabled) -> {
            calls.add(handle + ":" + enabled);
            return 0;
        });

        Activity activity = Robolectric.buildActivity(Activity.class).create().get();
        PreferenceConfiguration prefs = PreferenceConfiguration.readPreferences(activity);
        assertFalse("Host privacy curtain must default to false", prefs.enableHostPrivacyCurtain);

        VibeSessionCoordinator coord = new VibeSessionCoordinator(activity, prefs, 1920, 1080);
        assertFalse(coord.isHostPrivacyCurtainEnabled());

        // Connecting while default-off must NOT transmit NOTICE_SET_PRIVACY_CURTAIN
        coord.bindActiveTransportHandle(88L, null);
        assertTrue("Default-off privacy curtain must send 0 notices on connect", calls.isEmpty());

        // Live 1-tap ON mid-stream -> sends (88L, true)
        assertTrue(coord.toggleHostPrivacyCurtain(true));
        assertTrue(coord.isHostPrivacyCurtainEnabled());
        assertEquals(Collections.singletonList("88:true"), calls);

        // Live 1-tap OFF mid-stream -> sends (88L, false) immediately without reconnecting!
        assertFalse(coord.toggleHostPrivacyCurtain(true));
        assertFalse(coord.isHostPrivacyCurtainEnabled());
        assertEquals(Arrays.asList("88:true", "88:false"), calls);
        coord.destroy();

        // When user explicitly enables privacy curtain prior to connect, auto-syncs true on connect
        calls.clear();
        PreferenceConfiguration enabledPrefs = PreferenceConfiguration.readPreferences(activity);
        enabledPrefs.enableHostPrivacyCurtain = true;
        VibeSessionCoordinator coordEnabled = new VibeSessionCoordinator(activity, enabledPrefs, 1920, 1080);
        coordEnabled.bindActiveTransportHandle(99L, null);
        assertEquals(Collections.singletonList("99:true"), calls);
        coordEnabled.destroy();

        // Verify sidebar layout and EN/ZH strings expose the 1-tap toggle
        String sectionXml = new String(
                Files.readAllBytes(resolveModuleFile("src/main/res/layout/vsp_sidebar_section.xml").toPath()),
                StandardCharsets.UTF_8);
        assertTrue(sectionXml.contains("@+id/rowVspPrivacyCurtain"));
        assertTrue(sectionXml.contains("@+id/swVspPrivacyCurtain"));

        String enStrings = new String(
                Files.readAllBytes(resolveModuleFile("src/main/res/values/strings.xml").toPath()),
                StandardCharsets.UTF_8);
        String zhStrings = new String(
                Files.readAllBytes(resolveModuleFile("src/main/res/values-zh-rCN/strings.xml").toPath()),
                StandardCharsets.UTF_8);
        assertTrue(enStrings.contains("<string name=\"sidebar_vsp_privacy_curtain\">Privacy Curtain</string>"));
        assertTrue(zhStrings.contains("<string name=\"sidebar_vsp_privacy_curtain\">隐私幕布</string>"));
        assertNotNull(StreamPrefContract.findSpec(StreamPrefContract.KEY_VSP_HOST_PRIVACY_CURTAIN));
    }

    @Test
    public void testMultiLayerSelfLoopbackAntiAvalancheGuardFailsClosed() throws Exception {
        Activity activity = Robolectric.buildActivity(Activity.class).create().get();
        PreferenceConfiguration prefs = PreferenceConfiguration.readPreferences(activity);
        VibeSessionCoordinator coord = new VibeSessionCoordinator(activity, prefs, 1920, 1080);

        String ownPubHex = coord.getIdentityManager().ensureIdentityPublicKeyHex();
        assertTrue(VibeNetworkPolicy.isSelfEd25519Loopback(ownPubHex, ownPubHex.toUpperCase()));
        assertFalse(VibeNetworkPolicy.isSelfEd25519Loopback(ownPubHex, REMOTE_SERVER_HEX));

        // Layer 1: Client Ed25519 == Server Ed25519 blocked BEFORE native connect
        AtomicInteger nativeConnectCalls = new AtomicInteger(0);
        AtomicBoolean selfLoopbackListenerFired = new AtomicBoolean(false);
        coord.setConnectHooksForTest((addr, id, pin, app, w, h, fps, br, cat) -> {
            nativeConnectCalls.incrementAndGet();
            return 123L;
        }, null);
        coord.setOnSelfLoopbackRejectedListener(() -> selfLoopbackListenerFired.set(true));

        long rc = coord.connectAndLaunchSession("127.0.0.1:47999", ownPubHex.toUpperCase(), 1, null);
        assertEquals(VibeProtocolConstants.CONNECT_ERR_SELF_LOOPBACK, rc);
        assertTrue(coord.isSelfLoopbackAborted());
        assertEquals("Native connect must never be called on local self-Ed25519 match", 0, nativeConnectCalls.get());

        // Auto-connect path must also fail closed immediately without NvConnection fallback
        coord.getIdentityManager().pinHostPublicKey("192.168.1.77:47999", ownPubHex, 0);
        assertTrue(coord.tryAutoConnectPairedHostAsync("192.168.1.77", 47989, null, 1, true));
        assertTrue("Self-loopback listener must fire to tear down Game immediately",
                selfLoopbackListenerFired.get());
        coord.destroy();

        // Layer 2: Native engine returns -409L during sidecar/standalone connect -> fail closed
        VibeSessionCoordinator coord2 = new VibeSessionCoordinator(activity, prefs, 1920, 1080);
        CountDownLatch abortLatch = new CountDownLatch(1);
        coord2.setConnectHooksForTest((addr, id, pin, app, w, h, fps, br, cat) ->
                VibeProtocolConstants.CONNECT_ERR_SELF_LOOPBACK, null);
        coord2.setOnSelfLoopbackRejectedListener(abortLatch::countDown);
        coord2.getIdentityManager().pinHostPublicKey("192.168.1.88:47999", REMOTE_SERVER_HEX, 0);

        assertTrue(coord2.tryAutoConnectPairedHostAsync("192.168.1.88", 47989, null, 1, true));
        assertTrue("Native -409L must trigger immediate fail-closed abort",
                abortLatch.await(2, TimeUnit.SECONDS));
        assertTrue(coord2.isSelfLoopbackAborted());
        assertEquals(0L, coord2.getActiveClientHandle());
        coord2.destroy();
    }

    @Test
    public void testStunPacketCodecCandidateFiltersHappyEyeballsCacheAndZeroRelayGate() throws Exception {
        // 1. Candidate & physical NIC filters
        assertTrue(VibeNetworkPolicy.isTunnelOrVpnInterfaceName("tun0"));
        assertTrue(VibeNetworkPolicy.isTunnelOrVpnInterfaceName("utun4"));
        assertTrue(VibeNetworkPolicy.isTunnelOrVpnInterfaceName("ppp0"));
        assertTrue(VibeNetworkPolicy.isTunnelOrVpnInterfaceName("wg0"));
        assertFalse(VibeNetworkPolicy.isTunnelOrVpnInterfaceName("wlan0"));
        assertFalse(VibeNetworkPolicy.isTunnelOrVpnInterfaceName("rmnet_data1"));

        assertTrue(VibeNetworkPolicy.isGloballyRoutableWanIpv4("1.1.1.1:47999"));
        assertTrue(VibeNetworkPolicy.isGloballyRoutableWanIpv4("45.76.12.99"));
        assertFalse("CGNAT 100.64/10 must be rejected as bogus WAN mapping",
                VibeNetworkPolicy.isGloballyRoutableWanIpv4("100.64.12.34"));
        assertFalse(VibeNetworkPolicy.isGloballyRoutableWanIpv4("100.127.255.254"));
        assertFalse(VibeNetworkPolicy.isGloballyRoutableWanIpv4("192.168.1.1"));
        assertFalse(VibeNetworkPolicy.isGloballyRoutableWanIpv4("10.0.0.5"));
        assertFalse(VibeNetworkPolicy.isGloballyRoutableWanIpv4("172.20.1.1"));
        assertFalse(VibeNetworkPolicy.isGloballyRoutableWanIpv4("198.18.0.10"));
        assertFalse(VibeNetworkPolicy.isGloballyRoutableWanIpv4("198.19.254.1"));
        assertFalse(VibeNetworkPolicy.isGloballyRoutableWanIpv4("203.0.113.5"));
        assertFalse(VibeNetworkPolicy.isGloballyRoutableWanIpv4("127.0.0.1"));
        assertFalse(VibeNetworkPolicy.isGloballyRoutableWanIpv4("224.0.0.251"));

        assertTrue(VibeNetworkPolicy.isGloballyRoutablePublicIpv6("[240e:3b0:1234::88]:47999"));
        assertFalse("Documentation 2001:db8::/32 must not be treated as public WAN IPv6",
                VibeNetworkPolicy.isGloballyRoutablePublicIpv6("2001:db8::1"));
        assertFalse("VSP synthetic ULA fd56:5350:0100::/48 must be rejected on physical sockets",
                VibeNetworkPolicy.isValidLanOrPublicIpv6DirectCandidate("[fd56:5350:0100::1]:47999"));

        // 2. End-to-end 20-byte RFC 5389 STUN UDP probe against local single-port responder
        try (DatagramSocket serverSock = new DatagramSocket(0, InetAddress.getByName("127.0.0.1"))) {
            final int localPort = serverSock.getLocalPort();
            Thread stunEcho = new Thread(() -> {
                try {
                    byte[] buf = new byte[128];
                    DatagramPacket p = new DatagramPacket(buf, buf.length);
                    serverSock.receive(p);
                    if (p.getLength() == VibeProtocolConstants.STUN_VSP_ZERO_AMP_REQUEST_BYTES
                            && buf[0] == 0x00 && buf[1] == 0x01) {
                        byte[] resp = new byte[32];
                        System.arraycopy(buf, 0, resp, 0, 20);
                        resp[0] = 0x01;
                        resp[1] = 0x01; // 0x0101 Binding Success Response
                        resp[2] = 0x00;
                        resp[3] = 12;   // 12-byte RFC 5389 MAPPED-ADDRESS (0x0001) attribute
                        resp[20] = 0x00; resp[21] = 0x01; // MAPPED-ADDRESS
                        resp[22] = 0x00; resp[23] = 0x08; // attr len = 8
                        resp[24] = 0x00; resp[25] = 0x01; // IPv4 family
                        int peerPort = p.getPort();
                        resp[26] = (byte) ((peerPort >>> 8) & 0xFF);
                        resp[27] = (byte) (peerPort & 0xFF);
                        resp[28] = 127; resp[29] = 0; resp[30] = 0; resp[31] = 1;
                        serverSock.send(new DatagramPacket(resp, resp.length, p.getSocketAddress()));
                    }
                } catch (Throwable ignored) {
                }
            }, "Test-StunResponder");
            stunEcho.setDaemon(true);
            stunEcho.start();

            long rttUs = VibePhysicalNicStunProber.probeViaNativeOrPhysicalStunUdp(
                    "127.0.0.1:" + localPort, null, 400);
            assertTrue("Real 20-byte RFC 5389 STUN 0x0001 -> 0x0101 UDP probe must succeed", rttUs >= 1L);
        }

        byte[] txId = new byte[]{1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12};
        byte[] req = VibePhysicalNicStunProber.buildStunBindingRequest20B(txId);
        assertEquals(20, req.length);
        byte[] validResp = Arrays.copyOf(req, 20);
        validResp[0] = 0x01;
        validResp[1] = 0x01;
        assertTrue(VibePhysicalNicStunProber.isValidStunBindingSuccessResponse(validResp, 20, txId));
        byte[] wrongTxResp = Arrays.copyOf(validResp, 20);
        wrongTxResp[19] ^= 0x55;
        assertFalse(VibePhysicalNicStunProber.isValidStunBindingSuccessResponse(wrongTxResp, 20, txId));

        // 3. Staggered 0 ms / 25 ms Happy-Eyeballs direct race & winning-route cache promotion
        VibeDirectRaceCoordinator racer = new VibeDirectRaceCoordinator(null);
        List<VibeDirectRaceCoordinator.DirectCandidate> initialOrder = racer.buildOrderedDirectCandidates(
                REMOTE_SERVER_HEX,
                "lan:192.168.50",
                Arrays.asList("192.168.50.10", "240e:3b0:8888::2", "fd56:5350:0100::9"),
                Arrays.asList("100.64.99.1", "198.18.0.22", "45.76.12.99"),
                47999);
        assertEquals("Synthetic ULA, CGNAT, and Fake-IP must be stripped, leaving 3 direct candidates",
                3, initialOrder.size());
        assertEquals("192.168.50.10:47999", initialOrder.get(0).endpoint);
        assertEquals(0L, initialOrder.get(0).staggerDelayMs);
        assertEquals("[240e:3b0:8888::2]:47999", initialOrder.get(1).endpoint);
        assertEquals(0L, initialOrder.get(1).staggerDelayMs);
        assertEquals("45.76.12.99:47999", initialOrder.get(2).endpoint);
        assertEquals(25L, initialOrder.get(2).staggerDelayMs);

        racer.setCandidateProberForTest((endpoint, nic, timeoutMs) -> {
            if ("45.76.12.99:47999".equals(endpoint)) {
                return 8_400L;
            }
            try {
                Thread.sleep(160L);
            } catch (InterruptedException ignored) {
            }
            return -1L;
        });

        VibeDirectRaceCoordinator.PhysicalNicSnapshot nic =
                new VibeDirectRaceCoordinator.PhysicalNicSnapshot(null, 42L, 3, false, "lan:192.168.50");
        VibeDirectRaceCoordinator.DirectRaceResult win = racer.raceDirectCandidates(
                REMOTE_SERVER_HEX,
                nic,
                Collections.singletonList("192.168.50.10"),
                Collections.singletonList("45.76.12.99"),
                47999,
                200);
        assertTrue(win.directWon);
        assertEquals("45.76.12.99:47999", win.winningEndpoint);
        assertEquals(VibeDirectRaceCoordinator.CandidateTier.TIER_2_GATEWAY_MAPPED_WAN, win.winningTier);

        // Next race on same (serverEd25519, networkSignature) promotes winner to Tier 0 (0 ms)!
        List<VibeDirectRaceCoordinator.DirectCandidate> cachedOrder = racer.buildOrderedDirectCandidates(
                REMOTE_SERVER_HEX,
                "lan:192.168.50",
                Collections.singletonList("192.168.50.10"),
                Collections.singletonList("45.76.12.99"),
                47999);
        assertEquals(2, cachedOrder.size());
        assertEquals(VibeDirectRaceCoordinator.CandidateTier.TIER_0_CACHED_DIRECT, cachedOrder.get(0).tier);
        assertEquals("45.76.12.99:47999", cachedOrder.get(0).endpoint);
        assertEquals(0L, cachedOrder.get(0).staggerDelayMs);
        assertEquals(25L, cachedOrder.get(1).staggerDelayMs);

        // 4. Strict Zero-Relay Gate (cost >= 2 blocked whenever direct/P2P alive OR relay unauthorized)
        assertTrue(VibeNetworkPolicy.isRelayPathPermitted(true, false, VibeProtocolConstants.ROUTE_COST_DIRECT_OR_LAN));
        assertTrue(VibeNetworkPolicy.isRelayPathPermitted(true, false, VibeProtocolConstants.ROUTE_COST_EASYTIER_P2P));
        assertFalse(VibeNetworkPolicy.isRelayPathPermitted(true, true, VibeProtocolConstants.ROUTE_COST_RELAY_MIN));
        assertFalse(VibeNetworkPolicy.isRelayPathPermitted(false, false, VibeProtocolConstants.ROUTE_COST_RELAY_MIN));
        assertTrue(VibeNetworkPolicy.isRelayPathPermitted(false, true, VibeProtocolConstants.ROUTE_COST_RELAY_MIN));
    }

    @Test
    public void testMediaCodecZeroReorderVendorProfileAndH264SpsVuiNumReorderZero() {
        MediaFormat fmt = MediaFormat.createVideoFormat("video/hevc", 1920, 1080);
        boolean applied = VendorCodecLowLatencyProfiles.applyLowLatencyOptions(
                fmt, "c2.exynos.hevc.decoder", false, 0, true, true);
        assertTrue(applied);
        assertEquals(1, fmt.getInteger("low-latency"));
        assertEquals((int) Short.MAX_VALUE, fmt.getInteger(MediaFormat.KEY_OPERATING_RATE));
        assertEquals("Vendor zero-reorder key must be applied on try 0 alongside KEY_LOW_LATENCY",
                1, fmt.getInteger("vendor.rtc-ext-dec-low-latency.enable"));

        // Build an H.264 SPS NALU whose existing VUI bitstreamRestriction has numReorderFrames = 4
        SeqParameterSet origSps = new SeqParameterSet();
        origSps.profileIdc = 100;
        origSps.chromaFormatIdc = ColorSpace.YUV420J;
        origSps.levelIdc = 42;
        origSps.numRefFrames = 4;
        origSps.picWidthInMbsMinus1 = 119;
        origSps.picHeightInMapUnitsMinus1 = 67;
        origSps.frameMbsOnlyFlag = true;
        origSps.vuiParams = new VUIParameters();
        origSps.vuiParams.bitstreamRestriction = new VUIParameters.BitstreamRestriction();
        origSps.vuiParams.bitstreamRestriction.motionVectorsOverPicBoundariesFlag = true;
        origSps.vuiParams.bitstreamRestriction.log2MaxMvLengthHorizontal = 16;
        origSps.vuiParams.bitstreamRestriction.log2MaxMvLengthVertical = 16;
        origSps.vuiParams.bitstreamRestriction.numReorderFrames = 4;
        origSps.vuiParams.bitstreamRestriction.maxDecFrameBuffering = 4;

        ByteBuffer rawEscaped = H264Utils.writeSPS(origSps, 128);
        byte[] annexBSps = new byte[5 + rawEscaped.limit()];
        annexBSps[3] = 0x01;
        annexBSps[4] = 0x67;
        rawEscaped.get(annexBSps, 5, rawEscaped.limit());

        H264SpsBitstreamPatcher.PatchOutcome patched = H264SpsBitstreamPatcher.patchSpsNalu(
                annexBSps, annexBSps.length, 1920, 1080, 60, false, true, true, false, false, false);
        ByteBuffer verifyBuf = ByteBuffer.wrap(patched.patchedSpsNalu, 5, patched.patchedSpsNalu.length - 5);
        SeqParameterSet parsed = H264Utils.readSPS(verifyBuf);
        assertNotNull(parsed.vuiParams);
        assertNotNull(parsed.vuiParams.bitstreamRestriction);
        assertEquals("Existing VUI bitstreamRestriction must still be clamped to num_reorder_frames = 0",
                0, parsed.vuiParams.bitstreamRestriction.numReorderFrames);
        assertEquals(1, parsed.vuiParams.bitstreamRestriction.maxDecFrameBuffering);
    }

    @Test
    public void testStrictRound4LineCeilingsAcrossEntireCodebase() throws Exception {
        File javaMain = resolveModuleFile("src/main/java");
        try (Stream<Path> walk = Files.walk(javaMain.toPath())) {
            List<Path> prodFiles = walk.filter(Files::isRegularFile)
                    .filter(p -> p.toString().endsWith(".java"))
                    .collect(Collectors.toList());
            for (Path p : prodFiles) {
                long lines = Files.lines(p, StandardCharsets.UTF_8).count();
                String rel = javaMain.toPath().relativize(p).toString().replace('\\', '/');
                assertTrue("Prod .java must be < 800 lines: " + rel + " (" + lines + ")", lines < 800L);
                if (rel.endsWith("QuickSidebarDrawer.java")) {
                    assertTrue("QuickSidebarDrawer.java must stay < 755 lines (" + lines + ")", lines < 755L);
                }
                if (rel.endsWith("VibeDirectRaceCoordinator.java")) {
                    assertTrue("VibeDirectRaceCoordinator.java must stay < 320 lines (" + lines + ")", lines < 320L);
                }
            }
        }
        long prefXmlLines = Files.lines(
                resolveModuleFile("src/main/res/xml/preferences.xml").toPath(), StandardCharsets.UTF_8).count();
        assertTrue("preferences.xml must stay < 1000 lines (" + prefXmlLines + ")", prefXmlLines < 1000L);
        new Phase9ModernizationTest().testPreferencesXmlMatchesStreamPrefContractAndRouteAPlusEasyTierPrefs();
    }
}
