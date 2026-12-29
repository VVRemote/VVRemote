package com.limelight.vibe;

import android.app.Activity;
import android.content.Intent;
import android.net.Network;

import com.easytier.jni.EasyTierJNI;
import com.limelight.Game;
import com.limelight.TestLogSuppressor;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.input.MouseButtonPacket;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.shadows.ShadowMoonBridge;
import com.limelight.utils.ServerHelper;

import org.junit.After;
import org.junit.BeforeClass;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.mockito.Mockito;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

import java.io.File;
import java.lang.reflect.Method;
import java.lang.reflect.Modifier;
import java.net.DatagramPacket;
import java.net.DatagramSocket;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicReference;
import java.util.stream.Collectors;
import java.util.stream.Stream;
import java.util.zip.CRC32;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

/**
 * Round 5 cross-boundary adversarial audit test suite verifying:
 * <ul>
 *     <li>Exact JNI method descriptors across {@link VibeQuicNativeBridge}
 *         and {@link EasyTierJNI} plus cross-repo Rust/C++ wire constants;</li>
 *     <li>{@code stun_mux.rs} byte-exact RFC 5389 {@code XOR-MAPPED-ADDRESS (0x0020)} IPv4/IPv6
 *         decoding, IEEE CRC-32 {@code FINGERPRINT (0x8028 ^ 0x5354554E)} validation, and
 *         unbracketed IPv6 explicit-port handling;</li>
 *     <li>Active-VPN Android {@code netd} {@code fwmark} {@code notVpnNetwork.bindSocket} priority
 *         over un-fwmarked native {@code IP_UNICAST_IF} and Fake-IP {@code 198.18.0.0/15} DNS blocking;</li>
 *     <li>Live {@link ServerHelper} -> {@link VibeSessionCoordinator} Direct-First startup racing
 *         ({@code 0 ms} single-LAN fast-path + zero-relay promotion) and bidirectional
 *         {@code Wi-Fi <-> 5G} handover promotion/fallback;</li>
 *     <li>{@code KEY_EDGE_PAUSE_E1 (0x0200)} / {@code VK_PAUSE (0x13)} wire packing and standalone
 *         VSP mouse button transition delivery;</li>
 *     <li>100% repository line-ceiling compliance ({@code < 800} prod {@code .java},
 *         {@code < 1,000} {@code .xml} &amp; test {@code .java}).</li>
 * </ul>
 */
@Config(sdk = 33, shadows = {ShadowMoonBridge.class})
@RunWith(RobolectricTestRunner.class)
public class Round5CrossBoundaryAdversarialAuditTest {

    private static final String REMOTE_SERVER_HEX =
            "b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90a1";

    @BeforeClass
    public static void suppressLogs() {
        TestLogSuppressor.install();
    }

    @After
    public void resetInterceptors() {
        VibeQuicNativeBridge.setPointerKeyWheelInterceptorForTest(null);
        VibeQuicNativeBridge.setDirectStunProbeInterceptorForTest(null);
        VibeQuicNativeBridge.setHostEndpointIdentityInterceptorForTest(null);
        VibeQuicNativeBridge.setHostPrivacyCurtainInterceptorForTest(null);
        VibeQuicNativeBridge.setHostPrivacyScreenInterceptorForTest(null);
        VibeQuicNativeBridge.setDropSessionAbruptInterceptorForTest(null);
    }

    private static File resolveModuleFile(String moduleRelativePath) {
        File direct = new File("app/" + moduleRelativePath);
        return direct.exists() ? direct : new File(moduleRelativePath);
    }

    private static Map<String, String> collectNativeSignatures(Class<?> clazz) {
        Map<String, String> map = new HashMap<>();
        for (Method m : clazz.getDeclaredMethods()) {
            if (!Modifier.isNative(m.getModifiers())) {
                continue;
            }
            String params = Arrays.stream(m.getParameterTypes())
                    .map(Class::getSimpleName)
                    .collect(Collectors.joining(","));
            map.put(m.getName(), "(" + params + ")->" + m.getReturnType().getSimpleName());
        }
        return map;
    }

    @Test
    public void testAllNativeJniMethodDescriptorsAndWireConstantsMatchLiveRustAndCpp() {
        Map<String, String> vspNatives = collectNativeSignatures(VibeQuicNativeBridge.class);
        assertEquals("VibeQuicNativeBridge must declare exactly 59 native exports", 59, vspNatives.size());

        Map<String, String> expectedVsp = new HashMap<>();
        expectedVsp.put("nativeLoadOrGenerateEd25519Identity", "(String,String)->String");
        expectedVsp.put("nativeDestroyIdentity", "(long)->void");
        expectedVsp.put("nativePairWithServer", "(String,long,String,String,long)->String");
        expectedVsp.put("nativePairWithEnrollmentUri", "(String,long,String,long)->String");
        expectedVsp.put("nativeConnectAndLaunchWithCatalog", "(String,long,String,int,int,int,int,int,String)->long");
        expectedVsp.put("nativeMicUplinkActive", "(long)->boolean");
        expectedVsp.put("nativePerformancePlan", "(long)->long");
        expectedVsp.put("nativePatchPresented", "(long,int,int)->int");
        expectedVsp.put("nativeHostDisplayMode", "(long)->long");
        expectedVsp.put("nativeNetworkDebugJson", "(long,boolean)->String");
        expectedVsp.put("nativeActiveRoute", "(long)->String");
        expectedVsp.put("nativePrewarmMesh", "(String,String)->int");
        expectedVsp.put("nativeQueryApps", "(String,long,String)->String");
        expectedVsp.put("nativeDisplayScale", "(long,int,int,int[])->long");
        expectedVsp.put("nativeNetworkTiming", "(long)->long");
        expectedVsp.put("nativeMediaLoss", "(long)->long");
        expectedVsp.put("nativeStreamQuality", "(long)->int");
        expectedVsp.put("nativeVideoStage", "(long,int,int,int)->long");
        expectedVsp.put("nativeRequestVideoRepair", "(long)->int");
        expectedVsp.put("nativeApplyExperiments", "(long,int)->long");
        expectedVsp.put("nativeSetCursorMode", "(long,boolean)->int");
        expectedVsp.put("nativeWaitCursor", "(long,int[])->byte[]");
        expectedVsp.put("nativeClipboard", "(long,int,byte[])->byte[]");
        expectedVsp.put("nativeReconfigureSessionEx", "(long,int,int,int,int,int,boolean,int,int,int,int)->int");
        expectedVsp.put("nativeSetRelayPolicy", "(long,boolean,int)->int");
        expectedVsp.put("nativeSetHostPrivacyCurtain", "(long,boolean)->int");
        expectedVsp.put("nativeSetHostPrivacyScreen", "(long,boolean,boolean)->int");
        expectedVsp.put("nativeSetHostAudioOutputMode", "(long,int)->int");
        expectedVsp.put("nativeProbeDirectStunEndpoint", "(String,int,int)->int");
        expectedVsp.put("nativeProbeHostEndpointIdentity", "(String,int,int)->String");
        expectedVsp.put("nativeNotifyPathHandover", "(long,long,int,String)->int");
        expectedVsp.put("nativeConfirmHardwareLtrDecoded", "(long,int,int,int)->int");
        expectedVsp.put("nativePopVideoFrame", "(long,byte[],int[])->int");
        expectedVsp.put("nativeWaitVideo", "(long,int)->int");
        expectedVsp.put("nativePopAudioFrame", "(long,byte[],int[])->int");
        expectedVsp.put("nativeWaitAudio", "(long,int)->int");
        expectedVsp.put("nativeSetWireObservability", "(long,boolean,int)->int");
        expectedVsp.put("nativePollE2eDiagnosticJson", "(long,int,int,int)->String");
        expectedVsp.put("nativeSendUplinkMicWithFlags", "(long,int,int,int,int,byte[])->int");
        expectedVsp.put("nativeSendImeUtf8Commit", "(long,String)->int");
        expectedVsp.put("nativeFileSessionConnect", "(String,long,String)->long");
        expectedVsp.put("nativeFileSessionClose", "(long)->void");
        expectedVsp.put("nativeFileListDirJson", "(long,boolean,String)->String");
        expectedVsp.put("nativeFileWalkDirJson", "(long,boolean,String)->String");
        expectedVsp.put("nativeFileMkdir", "(long,boolean,String,String)->int");
        expectedVsp.put("nativeFileTransferOpen", "(long,boolean,boolean,String,long,String)->String");
        expectedVsp.put("nativeFileTransferIo", "(long,boolean,byte[],int)->long");
        expectedVsp.put("nativeFileTransferEnd", "(long,boolean,boolean)->String");
        expectedVsp.put("nativePopHostFileOfferJson", "(long)->String");
        expectedVsp.put("nativeSendControllerSnapshot", "(long,int,int,int,int,int,short,short,short,short)->int");
        expectedVsp.put("nativeSetGamepadCapabilities", "(long,int,int)->int");
        expectedVsp.put("nativeAllowedGamepadCapabilities", "(long,int)->int");
        expectedVsp.put("nativeSendGamepadMotion", "(long,int,int,long,float,float,float)->int");
        expectedVsp.put("nativePopGamepadRumble", "(long)->long");
        expectedVsp.put("nativeSendPointerKeyAndWheel", "(long,int,int,int,int,int,int,int,int,boolean,boolean,int,int)->int");
        expectedVsp.put("nativeSendTouchFrame", "(long,int,int,long,int,byte[])->int");
        expectedVsp.put("nativeSendKeyAllUpSync", "(long,int,int)->int");
        expectedVsp.put("nativeCloseSession", "(long)->void");
        expectedVsp.put("nativeDropSessionAbrupt", "(long)->void");
        assertEquals(expectedVsp, vspNatives);

        Map<String, String> etNatives = collectNativeSignatures(EasyTierJNI.class);
        assertEquals("EasyTierJNI must declare exactly 9 Route A+ zero-TUN native exports", 9, etNatives.size());
        Map<String, String> expectedEt = new HashMap<>();
        expectedEt.put("initNativeDiagnostics", "(int)->int");
        expectedEt.put("startPeerPipeJson", "(String)->int");
        expectedEt.put("retainNetworkInstance", "(String[])->int");
        expectedEt.put("setSystemDnsServers", "(String[])->int");
        expectedEt.put("refreshNetworkRoutes", "()->int");
        expectedEt.put("collectNetworkInfos", "()->String");
        expectedEt.put("getLastError", "()->String");
        expectedEt.put("getLastErrorJson", "()->String");
        expectedEt.put("collectDiagnosticEvents", "(long,int)->String");
        assertEquals(expectedEt, etNatives);
        assertFalse("Route-A TUN method setTunFd must remain absent under zero-TUN Route A+",
                etNatives.containsKey("setTunFd"));

        // Wire constants cross-check
        assertEquals(-403L, VibeProtocolConstants.CONNECT_ERR_SECURITY_PIN_REJECTED);
        assertEquals(-409L, VibeProtocolConstants.CONNECT_ERR_SELF_LOOPBACK);
        assertEquals(7, VibeProtocolConstants.NOTICE_SET_PRIVACY_CURTAIN);
        assertEquals(11, VibeProtocolConstants.NOTICE_HOST_GAMEPAD_CAPABILITIES);
        assertEquals(0x0B, VibeProtocolConstants.DGRAM_GAMEPAD_MOTION);
        assertEquals(0x0C, VibeProtocolConstants.DGRAM_GAMEPAD_RUMBLE);
        assertEquals(0x10, VibeProtocolConstants.MIC_FLAG_CODEC_G711_VM);
        assertEquals(1L << 63, VibeProtocolConstants.NETWORK_HINT_CELLULAR_OR_METERED);
        assertEquals(1, VibeProtocolConstants.CURSOR_KIND_ARROW);
        assertEquals(11, VibeProtocolConstants.CURSOR_KIND_CUSTOM_RGBA);
        assertEquals(0x0100, VibeProtocolConstants.KEY_EDGE_EXTENDED_E0);
        assertEquals(0x0200, VibeProtocolConstants.KEY_EDGE_PAUSE_E1);
        assertEquals(0x0020, VibeProtocolConstants.STUN_ATTR_XOR_MAPPED_ADDRESS);
        assertEquals(0x8028, VibeProtocolConstants.STUN_ATTR_FINGERPRINT);
        assertEquals(0x5354554E, VibeProtocolConstants.STUN_FINGERPRINT_XOR);
    }

    @Test
    public void gamepadNativeMethodsRejectMissingSessionsAndTruncation() {
        for (long handle : new long[]{0, 0x7FFF_1000L}) {
            assertEquals(-1, VibeQuicNativeBridge.nativeSetGamepadCapabilities(handle, 15, 7));
            assertEquals(-1, VibeQuicNativeBridge.nativeSetGamepadCapabilities(handle, 256, 8));
            assertEquals(-1, VibeQuicNativeBridge.nativeAllowedGamepadCapabilities(handle, 15));
            assertEquals(-1, VibeQuicNativeBridge.nativeSendGamepadMotion(handle, 15, 2,
                    0x1_0000_0000L, -0.25f, 1.0f, 2.25f));
            assertEquals(-1, VibeQuicNativeBridge.nativeSendGamepadMotion(handle, 1, 1, 1, 0, Float.NaN, 0));
            assertEquals(-1L, VibeQuicNativeBridge.nativePopGamepadRumble(handle));
        }
    }

    @Test
    public void testStunMuxParityXorMappedIpv4Ipv6Crc32FingerprintAndUnbracketedIpv6Port() throws Exception {
        assertEquals(47999, VibePhysicalNicStunProber.parseExplicitPortOrDefault("240e:3b0:8888::4799", 47999));
        assertEquals(48999, VibePhysicalNicStunProber.parseExplicitPortOrDefault("[240e:3b0:8888::4799]:48999", 47999));
        assertEquals(48999, VibePhysicalNicStunProber.parseExplicitPortOrDefault("192.168.31.88:48999", 47999));

        byte[] txId = new byte[]{0x10, 0x20, 0x30, 0x40, 0x50, 0x60, 0x70, (byte) 0x80, (byte) 0x90, (byte) 0xA0, (byte) 0xB0, (byte) 0xC0};

        // 1. Build stun_mux.rs-exact IPv4 XOR-MAPPED-ADDRESS (12 B TLV) + FINGERPRINT (8 B TLV) -> msg_len = 20
        ByteBuffer v4Pkt = ByteBuffer.allocate(40);
        v4Pkt.putShort((short) VibeProtocolConstants.STUN_BINDING_SUCCESS_RESPONSE);
        v4Pkt.putShort((short) 20); // 12B XOR-MAPPED-ADDRESS + 8B FINGERPRINT
        v4Pkt.putInt(VibeProtocolConstants.STUN_MAGIC_COOKIE);
        v4Pkt.put(txId);
        v4Pkt.putShort((short) VibeProtocolConstants.STUN_ATTR_XOR_MAPPED_ADDRESS);
        v4Pkt.putShort((short) 8);
        v4Pkt.put((byte) 0);
        v4Pkt.put((byte) VibeProtocolConstants.STUN_FAMILY_IPV4);
        v4Pkt.putShort((short) (47999 ^ VibeProtocolConstants.STUN_MAGIC_COOKIE_HI16));
        int rawIp4 = ((192) << 24) | ((168) << 16) | ((31) << 8) | 88;
        v4Pkt.putInt(rawIp4 ^ VibeProtocolConstants.STUN_MAGIC_COOKIE);
        byte[] v4Bytes = v4Pkt.array();
        CRC32 crc4 = new CRC32();
        crc4.update(v4Bytes, 0, 32);
        int fp4 = ((int) crc4.getValue()) ^ VibeProtocolConstants.STUN_FINGERPRINT_XOR;
        v4Pkt.putShort((short) VibeProtocolConstants.STUN_ATTR_FINGERPRINT);
        v4Pkt.putShort((short) 4);
        v4Pkt.putInt(fp4);

        assertTrue(VibePhysicalNicStunProber.isValidStunBindingSuccessResponse(v4Bytes, 40, txId));
        InetSocketAddress mappedV4 = VibePhysicalNicStunProber.decodeStunMappedEndpoint(v4Bytes, 40, txId);
        assertNotNull(mappedV4);
        assertEquals("192.168.31.88", mappedV4.getAddress().getHostAddress());
        assertEquals(47999, mappedV4.getPort());

        // Flip 1 bit in FINGERPRINT -> must reject!
        byte[] corruptedFp = Arrays.copyOf(v4Bytes, 40);
        corruptedFp[39] ^= 0x01;
        assertFalse(VibePhysicalNicStunProber.isValidStunBindingSuccessResponse(corruptedFp, 40, txId));
        assertNull(VibePhysicalNicStunProber.decodeStunMappedEndpoint(corruptedFp, 40, txId));

        // 2. Build stun_mux.rs-exact IPv6 XOR-MAPPED-ADDRESS (24 B TLV) + FINGERPRINT (8 B TLV) -> msg_len = 32
        byte[] rawV6 = InetAddress.getByName("240e:3b0:1234::88").getAddress();
        ByteBuffer v6Pkt = ByteBuffer.allocate(52);
        v6Pkt.putShort((short) VibeProtocolConstants.STUN_BINDING_SUCCESS_RESPONSE);
        v6Pkt.putShort((short) 32);
        v6Pkt.putInt(VibeProtocolConstants.STUN_MAGIC_COOKIE);
        v6Pkt.put(txId);
        v6Pkt.putShort((short) VibeProtocolConstants.STUN_ATTR_XOR_MAPPED_ADDRESS);
        v6Pkt.putShort((short) 20);
        v6Pkt.put((byte) 0);
        v6Pkt.put((byte) VibeProtocolConstants.STUN_FAMILY_IPV6);
        v6Pkt.putShort((short) (47999 ^ VibeProtocolConstants.STUN_MAGIC_COOKIE_HI16));
        byte[] mask16 = ByteBuffer.allocate(16)
                .putInt(VibeProtocolConstants.STUN_MAGIC_COOKIE)
                .put(txId)
                .array();
        for (int i = 0; i < 16; i++) {
            v6Pkt.put((byte) (rawV6[i] ^ mask16[i]));
        }
        byte[] v6Bytes = v6Pkt.array();
        CRC32 crc6 = new CRC32();
        crc6.update(v6Bytes, 0, 44);
        v6Pkt.putShort((short) VibeProtocolConstants.STUN_ATTR_FINGERPRINT);
        v6Pkt.putShort((short) 4);
        v6Pkt.putInt(((int) crc6.getValue()) ^ VibeProtocolConstants.STUN_FINGERPRINT_XOR);

        InetSocketAddress mappedV6 = VibePhysicalNicStunProber.decodeStunMappedEndpoint(v6Bytes, 52, txId);
        assertNotNull(mappedV6);
        assertEquals(InetAddress.getByName("240e:3b0:1234::88"), mappedV6.getAddress());
        assertEquals(47999, mappedV6.getPort());
    }

    @Test
    public void testActiveVpnPrioritizesAndroidFwmarkSocketAndRejectsFakeIpDns() throws Exception {
        VibeDirectRaceCoordinator.PhysicalNicSnapshot vpnOnlyNoPhysical =
                new VibeDirectRaceCoordinator.PhysicalNicSnapshot(
                        null, 0L, 0, false, true, "vpn:none");
        assertEquals(-1L, VibePhysicalNicStunProber.probeViaAndroidPhysicalSocket(
                "127.0.0.1:47999", vpnOnlyNoPhysical, 100));
        assertNull("Domain resolution without physical Network must be blocked when VPN is active",
                VibePhysicalNicStunProber.resolvePhysicalTargetAddress("host.example.com", vpnOnlyNoPhysical));

        Network fakeIpNet = Mockito.mock(Network.class);
        Mockito.when(fakeIpNet.getByName("poisoned.lan"))
                .thenReturn(InetAddress.getByName("198.18.1.42"));
        VibeDirectRaceCoordinator.PhysicalNicSnapshot snapWithFakeDns =
                new VibeDirectRaceCoordinator.PhysicalNicSnapshot(
                        fakeIpNet, 77L, 4, false, true, "lan:192.168.1");
        assertNull("Post-DNS Clash Fake-IP 198.18.0.0/15 must be rejected",
                VibePhysicalNicStunProber.resolvePhysicalTargetAddress("poisoned.lan", snapWithFakeDns));

        try (DatagramSocket responder = new DatagramSocket(0, InetAddress.getByName("127.0.0.1"))) {
            int port = responder.getLocalPort();
            Thread server = new Thread(() -> {
                try {
                    byte[] buf = new byte[128];
                    DatagramPacket p = new DatagramPacket(buf, buf.length);
                    responder.receive(p);
                    if (p.getLength() != VibeProtocolConstants.STUN_VSP_ZERO_AMP_REQUEST_BYTES) {
                        return;
                    }
                    byte[] resp = Arrays.copyOf(buf, 20);
                    resp[0] = 0x01;
                    resp[1] = 0x01;
                    resp[2] = 0x00;
                    resp[3] = 0x00;
                    responder.send(new DatagramPacket(resp, resp.length, p.getSocketAddress()));
                } catch (Throwable ignored) {
                }
            }, "Test-FwmarkStunServer");
            server.setDaemon(true);
            server.start();

            Network physNet = Mockito.mock(Network.class);
            AtomicInteger bindSocketCalls = new AtomicInteger(0);
            Mockito.doAnswer(inv -> {
                bindSocketCalls.incrementAndGet();
                return null;
            }).when(physNet).bindSocket(Mockito.any(DatagramSocket.class));
            Mockito.when(physNet.getByName("127.0.0.1"))
                    .thenReturn(InetAddress.getByName("127.0.0.1"));

            VibeDirectRaceCoordinator.PhysicalNicSnapshot activeVpnWithWifiNic =
                    new VibeDirectRaceCoordinator.PhysicalNicSnapshot(
                            physNet, 88L, 5, false, true, "lan:192.168.1");
            long rttUs = VibePhysicalNicStunProber.probeViaNativeOrPhysicalStunUdp(
                    "127.0.0.1:" + port, activeVpnWithWifiNic, 400);
            assertTrue("Physical non-VPN fwmark STUN probe must succeed", rttUs >= 1L);
            assertEquals("notVpnNetwork.bindSocket(DatagramSocket) must be invoked", 1, bindSocketCalls.get());
        }
    }

    @Test
    public void testLiveStartupAndHandoverDirectFirstPromotionZeroSingleLanDelayAndZeroRelay() throws Exception {
        Activity activity = Robolectric.buildActivity(Activity.class).create().get();

        ComputerDetails pc = new ComputerDetails();
        pc.uuid = "pc-uuid-r5";
        pc.name = "Workstation-R5";
        pc.easyTierAddress = new ComputerDetails.AddressTuple("10.144.144.2", 47989);
        pc.activeAddress = pc.easyTierAddress;
        pc.localAddress = new ComputerDetails.AddressTuple("192.168.1.50", 47989);
        pc.ipv6Address = new ComputerDetails.AddressTuple("240e:3b0:1::9", 47989);
        pc.manualAddress = new ComputerDetails.AddressTuple("100.64.10.5", 47989);
        pc.remoteAddress = new ComputerDetails.AddressTuple("45.76.12.99", 48989);

        Intent gameIntent = new Intent(activity, Game.class);
        ServerHelper.populateDirectCandidateExtras(activity, pc, gameIntent);
        ArrayList<String> lanExtras = gameIntent.getStringArrayListExtra(Game.EXTRA_DIRECT_LAN_IPV6_HOSTS);
        ArrayList<String> wanExtras = gameIntent.getStringArrayListExtra(Game.EXTRA_DIRECT_WAN_HOSTS);
        assertEquals(Arrays.asList("192.168.1.50:47999", "[240e:3b0:1::9]:47999"), lanExtras);
        assertEquals(Collections.singletonList("45.76.12.99:48999"), wanExtras);

        PreferenceConfiguration prefs = PreferenceConfiguration.readPreferences(activity);
        VibeSessionCoordinator singleLanCoord = new VibeSessionCoordinator(activity, prefs, 1920, 1080);
        AtomicInteger singleLanProbes = new AtomicInteger(0);
        singleLanCoord.getDirectRaceCoordinator().setCandidateProberForTest((ep, nic, t) -> {
            singleLanProbes.incrementAndGet();
            return 1_000L;
        });
        CountDownLatch singleLanConnected = new CountDownLatch(1);
        AtomicReference<String> singleLanLaunchedEp = new AtomicReference<>("");
        singleLanCoord.setConnectHooksForTest((addr, id, pin, app, w, h, fps, br, cat) -> {
            singleLanLaunchedEp.set(addr);
            singleLanConnected.countDown();
            return 301L;
        }, null);
        singleLanCoord.getIdentityManager().pinHostPublicKey("192.168.1.50:47999", REMOTE_SERVER_HEX, 0);
        singleLanCoord.setDirectCandidateHints(Collections.singletonList("192.168.1.50:47999"), null);

        assertTrue(singleLanCoord.tryAutoConnectPairedHostAsync("192.168.1.50", 47989, null, 1, false));
        assertTrue(singleLanConnected.await(2, TimeUnit.SECONDS));
        assertEquals("192.168.1.50:47999", singleLanLaunchedEp.get());
        assertEquals("Single-LAN target with no competing candidate must send 0 STUN probes (0 ms overhead)",
                0, singleLanProbes.get());
        singleLanCoord.destroy();

        VibeSessionCoordinator raceCoord = new VibeSessionCoordinator(activity, prefs, 1920, 1080);
        AtomicReference<Boolean> lanReachable = new AtomicReference<>(true);
        raceCoord.getDirectRaceCoordinator().setCandidateProberForTest((ep, nic, t) ->
                (lanReachable.get() && "192.168.1.50:47999".equals(ep)) ? 950L : -1L);

        CountDownLatch promotedLatch = new CountDownLatch(1);
        AtomicReference<String> promotedLaunchEp = new AtomicReference<>("");
        raceCoord.setConnectHooksForTest((addr, id, pin, app, w, h, fps, br, cat) -> {
            promotedLaunchEp.set(addr);
            promotedLatch.countDown();
            return 302L;
        }, null);
        raceCoord.getIdentityManager().pinHostPublicKey("10.144.144.2:47999", REMOTE_SERVER_HEX, 0);
        raceCoord.setDirectCandidateHints(
                Arrays.asList("192.168.1.50:47999", "[240e:3b0:1::9]:47999"),
                Collections.singletonList("45.76.12.99:48999"));

        assertTrue(raceCoord.tryAutoConnectPairedHostAsync("10.144.144.2", 47989, null, 1, false));
        assertTrue(promotedLatch.await(2, TimeUnit.SECONDS));
        assertEquals("Direct physical LAN winner must bypass EasyTier tunnel at startup",
                "192.168.1.50:47999", promotedLaunchEp.get());
        assertEquals("192.168.1.50:47999", raceCoord.getActiveServerEndpoint());

        lanReachable.set(false);
        assertEquals("10.144.144.2:47999", raceCoord.resolveEndpointForHandover());

        lanReachable.set(true);
        assertEquals("192.168.1.50:47999", raceCoord.resolveEndpointForHandover());
        raceCoord.destroy();
    }

    @Test public void launchFromLanCanReturnToMeshAndBackWithoutNewActivity() throws Exception {
        Activity activity = Robolectric.buildActivity(Activity.class).create().get();
        PreferenceConfiguration prefs = PreferenceConfiguration.readPreferences(activity);
        VibeSessionCoordinator c = new VibeSessionCoordinator(activity, prefs, 1920, 1080);
        String local = "192.168.1.50:47999", mesh = "10.144.144.2:47999";
        c.setMeshEndpoint(mesh);
        c.setDirectCandidateHints(Collections.singletonList(local), null);
        AtomicReference<Boolean> reachable = new AtomicReference<>(true);
        c.getDirectRaceCoordinator().setCandidateProberForTest((ep, nic, ms) -> reachable.get() ? 510 : -1);
        CountDownLatch connected = new CountDownLatch(1);
        List<String> attempts = Collections.synchronizedList(new ArrayList<>());
        c.setConnectHooksForTest((addr, id, pin, app, w, h, fps, br, cat) -> {
            assertEquals(REMOTE_SERVER_HEX, pin);
            attempts.add(addr);
            if (addr.equals(local)) return 0L;
            connected.countDown();
            return 317L;
        }, null);
        c.getIdentityManager().pinHostPublicKey(local, REMOTE_SERVER_HEX, 0);
        try {
            assertTrue(c.tryAutoConnectPairedHostAsync("192.168.1.50", 47989, null, 1, false));
            assertTrue(connected.await(2, TimeUnit.SECONDS));
            assertEquals(Arrays.asList(local, mesh), attempts);
            reachable.set(false);
            assertEquals(mesh, c.resolveEndpointForHandover());
            reachable.set(true);
            assertEquals(local, c.resolveEndpointForHandover());
        } finally { c.destroy(); }
    }

    @Test
    public void testPauseE1KeyEdgePackingAndStandaloneVspMouseButtons() {
        assertEquals(0x0213, VibeQuicNativeBridge.packEdgeVkCode(0x13, false));
        assertEquals(0x0213, VibeQuicNativeBridge.packEdgeVkCode(0x0200, false));
        assertEquals("VK_PAUSE must never carry KEY_EDGE_EXTENDED_E0",
                0x0213, VibeQuicNativeBridge.packEdgeVkCode(0x0213, true));
        assertEquals(0x0125, VibeQuicNativeBridge.packEdgeVkCode(0x25, true));
        assertEquals(0x0125, VibeQuicNativeBridge.packEdgeVkCode(0x0125, false));
        assertEquals(0, VibeQuicNativeBridge.packEdgeVkCode(0, true));

        List<String> capturedInput = Collections.synchronizedList(new ArrayList<>());
        VibeQuicNativeBridge.setPointerKeyWheelInterceptorForTest(
                (handle, trackId, seq, x, y, mode, wv, wh, btns, hasEdge, isDown, gen, vk) -> {
                    capturedInput.add("btns=" + btns + ",edge=" + hasEdge + ",down=" + isDown + ",vk=0x" + Integer.toHexString(vk));
                    return 0;
                });

        Activity activity = Robolectric.buildActivity(Activity.class).create().get();
        PreferenceConfiguration prefs = PreferenceConfiguration.readPreferences(activity);
        VibeSessionCoordinator coord = new VibeSessionCoordinator(activity, prefs, 1920, 1080);
        coord.bindActiveTransportHandle(501L, null);

        assertTrue(coord.dispatchPointerKeyAndWheel(0, 0, 0, 0, 0, true, 0x13, false));
        assertTrue(coord.dispatchMouseButtonTransition(MouseButtonPacket.BUTTON_RIGHT, true));
        assertTrue(coord.dispatchMouseButtonTransition(MouseButtonPacket.BUTTON_RIGHT, false));

        assertEquals(3, capturedInput.size());
        assertEquals("btns=0,edge=true,down=true,vk=0x213", capturedInput.get(0));
        assertEquals("btns=2,edge=false,down=false,vk=0x0", capturedInput.get(1));
        assertEquals("btns=0,edge=false,down=false,vk=0x0", capturedInput.get(2));
        coord.destroy();
    }

    @Test
    public void testRound5StrictLineCeilingsAcross100PercentOfRepoFiles() throws Exception {
        File javaMain = resolveModuleFile("src/main/java");
        try (Stream<Path> walk = Files.walk(javaMain.toPath())) {
            for (Path p : walk.filter(Files::isRegularFile).filter(f -> f.toString().endsWith(".java")).collect(Collectors.toList())) {
                long lines = Files.lines(p, StandardCharsets.UTF_8).count();
                String rel = javaMain.toPath().relativize(p).toString().replace('\\', '/');
                assertTrue("Prod .java must be < 800 lines: " + rel + " (" + lines + ")", lines < 800L);
                if (rel.endsWith("QuickSidebarDrawer.java")) {
                    assertTrue("QuickSidebarDrawer.java must be < 755 lines (" + lines + ")", lines < 755L);
                } else if (rel.endsWith("VibeDirectRaceCoordinator.java")) {
                    assertTrue("VibeDirectRaceCoordinator.java must be < 320 lines (" + lines + ")", lines < 320L);
                } else if (rel.endsWith("Game.java") || rel.endsWith("GameTouchPointerController.java")
                        || rel.endsWith("VibeSessionCoordinator.java")) {
                    assertTrue(rel + " must stay < 760 lines (" + lines + ")", lines < 760L);
                }
            }
        }
        for (String sub : new String[]{"src/test/java", "src/main/res"}) {
            File root = resolveModuleFile(sub);
            try (Stream<Path> walk = Files.walk(root.toPath())) {
                for (Path p : walk.filter(Files::isRegularFile)
                        .filter(f -> f.toString().endsWith(".java") || f.toString().endsWith(".xml"))
                        .collect(Collectors.toList())) {
                    long lines = Files.lines(p, StandardCharsets.UTF_8).count();
                    String rel = root.toPath().relativize(p).toString().replace('\\', '/');
                    assertTrue(sub + "/" + rel + " must stay < 1000 lines (" + lines + ")", lines < 1000L);
                }
            }
        }
    }
}
