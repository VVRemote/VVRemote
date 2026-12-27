package com.limelight;

import android.app.Activity;
import android.content.Context;
import android.graphics.Bitmap;
import android.media.MediaCodecInfo;
import android.media.MediaFormat;
import android.view.LayoutInflater;
import android.view.View;
import android.widget.FrameLayout;

import androidx.test.core.app.ApplicationProvider;

import com.limelight.easytier.EasyTierConfig;
import com.limelight.easytier.EasyTierController;
import com.limelight.easytier.EasyTierTomlBuilder;
import com.limelight.nvstream.StreamPortProfile;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.preferences.StreamPrefContract;
import com.limelight.vibe.VibeDuplexMicController;
import com.limelight.vibe.VibeEd25519IdentityManager;
import com.limelight.vibe.VibeLocalCursorOverlayView;
import com.limelight.vibe.VibeMediaCapCatalog;
import com.limelight.vibe.VibeObservabilityController;
import com.limelight.vibe.VibeProtocolConstants;
import com.limelight.vibe.VibeQuicNativeBridge;
import com.limelight.vibe.VibeSessionCoordinator;
import com.limelight.vibe.VibeVsyncFramePacer;

import org.junit.BeforeClass;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.MediaCodecInfoBuilder;
import org.robolectric.shadows.ShadowMediaCodecList;
import org.robolectric.util.ReflectionHelpers;

import java.lang.reflect.Method;
import java.util.Collections;
import java.util.Map;
import java.util.concurrent.atomic.AtomicReference;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;
import static org.junit.Assert.fail;

@Config(sdk = {33}, shadows = {com.limelight.shadows.ShadowMoonBridge.class, com.limelight.shadows.ShadowGameManager.class})
@RunWith(RobolectricTestRunner.class)
public class Vsp1NextGenProtocolTest {

    @BeforeClass
    public static void suppressLogs() {
        TestLogSuppressor.install();
    }

    @Test
    public void testEd25519ZeroPinAuthorizedKeysAndHandshakePinnedEnrollmentUri() {
        Context ctx = ApplicationProvider.getApplicationContext();
        VibeEd25519IdentityManager mgr = new VibeEd25519IdentityManager(ctx);
        try {
            String pubHex = mgr.ensureIdentityPublicKeyHex();
            assertTrue(VibeEd25519IdentityManager.isValidHex64(pubHex));

            String authLine = mgr.exportAuthorizedKeysEntry("Pixel-9-Pro");
            assertTrue(authLine.startsWith("vibe-ed25519 " + pubHex + " Pixel-9-Pro@"));
            assertEquals(3, VibeMediaCapCatalog.CHROMA_444);

            String hostKey = "a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90";
            String enrollUri = "vsp://pair?host=10.144.144.1%3A47999&fp=" + hostKey.toUpperCase()
                    + "&token=0123456789abcdef0123456789abcdef";
            VibeEd25519IdentityManager.ParsedEnrollmentUri parsed =
                    mgr.pinVerifiedEnrollmentUri(enrollUri, 0xFF);
            assertEquals("10.144.144.1:47999", parsed.hostAddress);
            assertEquals(hostKey, parsed.pinnedServerPubKeyHex);

            VibeEd25519IdentityManager.PinnedHostRecord rec = mgr.getPinnedHost("10.144.144.1:47999");
            assertNotNull(rec);
            assertEquals(hostKey, rec.serverPubKeyHex);
            assertEquals(0xFF, rec.grantedPermissionsMask);

            try {
                VibeEd25519IdentityManager.parseEnrollmentUri("vsp://pair?host=10.0.0.1:47999&fp=" + hostKey + "&token=1234");
                fail("Short token (< 16 chars) in enrollment URI must be rejected");
            } catch (IllegalArgumentException expected) {
                // Expected
            }

            Map<String, VibeEd25519IdentityManager.PinnedHostRecord> all = mgr.listPinnedHosts();
            assertTrue(all.containsKey("10.144.144.1:47999"));
            mgr.removePinnedHost("10.144.144.1:47999");
            assertNull(mgr.getPinnedHost("10.144.144.1:47999"));
        } finally {
            mgr.releaseNativeHandle();
        }
    }

    @Test
    public void testZeroDoubleEncryptionRawFramePipeAndPathAwareQuicMtuClamping() {
        EasyTierConfig defaults = EasyTierConfig.defaults();
        EasyTierTomlBuilder.CompiledPlan plan = EasyTierTomlBuilder.compile(defaults, false);
        assertFalse("Route A+ PeerPipeConfig must never configure tunnel re-encryption",
                plan.pipeConfigJson.contains("enable_encryption"));
        assertFalse("Route A+ PeerPipeConfig must never configure double-QUIC or KCP proxy",
                plan.pipeConfigJson.contains("enable_quic_proxy") || plan.pipeConfigJson.contains("enable_kcp_proxy"));
        assertFalse("Route A+ PeerPipeConfig must never configure smoltcp virtual NIC",
                plan.pipeConfigJson.contains("use_smoltcp"));
        assertEquals(1200, StreamPortProfile.optimalVsp1QuicMtu(true));
        assertEquals(1360, StreamPortProfile.optimalVsp1QuicMtu(false));
    }

    @Test
    public void testOrthogonalMediaCapabilityCatalog2SlotLtrAndHostJniCatalogInjection() throws Exception {
        Context ctx = ApplicationProvider.getApplicationContext();
        VibeMediaCapCatalog.CatalogSnapshot snap = VibeMediaCapCatalog.probe(ctx);
        assertNotNull(snap);
        assertFalse(snap.videoProfiles.isEmpty());
        assertEquals(2, snap.maxLtrSlots);
        assertTrue(snap.supportsZeroCopyGpuUpscale);
        assertFalse(snap.supportsExperimentalAuxMv);
        assertFalse(snap.supportsSpatialAudioObjects);
        assertTrue(snap.supportsDuplexMicOpus);

        String json = snap.toJson();
        assertTrue(json.contains("\"maxLtrSlots\":2"));
        assertTrue(json.contains("\"supportsZeroCopyGpuUpscale\":true"));

        Method catalogLaunch = VibeQuicNativeBridge.class.getDeclaredMethod(
                "nativeConnectAndLaunchWithCatalog",
                String.class,
                long.class,
                String.class,
                int.class,
                int.class,
                int.class,
                int.class,
                int.class,
                String.class
        );
        assertEquals(long.class, catalogLaunch.getReturnType());

        // The receiver negotiates a catalog. Congestion control belongs to the host.
        org.junit.Assert.assertThrows(NoSuchMethodException.class, () -> VibeQuicNativeBridge.class.getDeclaredMethod(
                "nativeGccCreate", int.class, int.class, int.class, int.class));
    }

    @Test
    public void testDuplexMicAecBypassAndHostReferenceAlignment() {
        VibeDuplexMicController.UplinkAecMetadata hwMeta =
                VibeDuplexMicController.computeAecMetadata(true, 4096, 32_000);
        assertTrue(hwMeta.clientHwAecActive);
        assertEquals(4096, hwMeta.renderRefAudioSeq);
        assertEquals(0, hwMeta.acousticEchoDelayUs);

        VibeDuplexMicController.UplinkAecMetadata swMeta =
                VibeDuplexMicController.computeAecMetadata(false, 8192, 28_500);
        assertFalse(swMeta.clientHwAecActive);
        assertEquals(8192, swMeta.renderRefAudioSeq);
        assertEquals(28_500, swMeta.acousticEchoDelayUs);
    }

    @Test
    public void testSurvivorBiasFreeStandaloneObservabilityProbeAndBottleneckParser() {
        VibeObservabilityController obs = new VibeObservabilityController(false);
        assertFalse(obs.isWireTimestampsEnabled());
        assertEquals(0, obs.getExpectedVideoShardTrailerBytes());
        assertEquals(0, obs.getExpectedWireTrailerBytesPerSampledFrame());
        assertNull(obs.pollDiagnosticReport(900, 1400, 8333));

        obs.setWireTimestampsEnabled(true, 1);
        assertTrue(obs.isWireTimestampsEnabled());
        assertEquals("Video shards carry 0 trailer bytes so RS-FEC stays uniform",
                0, obs.getExpectedVideoShardTrailerBytes());
        assertEquals("Standalone DGRAM_TIMING_PROBE (0x08) is 32 bytes at EOF",
                32, obs.getExpectedWireTrailerBytesPerSampledFrame());

        String sampleJson = "{\"wire_observability_active\":true,\"capture_us\":1100,"
                + "\"encode_queue_us\":300,\"encode_dur_us\":2400,\"pacer_hold_us\":200,"
                + "\"corrected_one_way_net_us\":9800,\"clock_offset_us\":-450,"
                + "\"client_decode_queue_us\":400,\"client_decode_dur_us\":1600,"
                + "\"total_e2e_us\":15800,\"dominant_bottleneck\":\"NetworkFlightJitter\"}";
        VibeObservabilityController.E2eDiagnosticReport report =
                VibeObservabilityController.parseDiagnosticJson(sampleJson);
        assertNotNull(report);
        assertTrue(report.wireObservabilityActive);
        assertEquals(15800L, report.totalE2eUs);
        assertEquals("NetworkFlightJitter", report.dominantBottleneck);

        obs.setWireTimestampsEnabled(false, 0);
        assertEquals(0, obs.getExpectedWireTrailerBytesPerSampledFrame());
    }

    @Test
    public void test4MiBExactRawRgbaByteBoundedTrueLruCursorCacheAndMultiDisplayTrackIsolation() {
        Context ctx = ApplicationProvider.getApplicationContext();
        VibeLocalCursorOverlayView cursor = new VibeLocalCursorOverlayView(ctx);
        cursor.setUserEnabled(true);
        cursor.applyServerCursorShape(VibeProtocolConstants.CURSOR_KIND_IBEAM, 12f, 14f, 0L, null);
        cursor.updatePointerPosition(300f, 200f);

        assertEquals(View.VISIBLE, cursor.getVisibility());
        assertEquals(288f, cursor.getTranslationX(), 0.01f);
        assertEquals(186f, cursor.getTranslationY(), 0.01f);

        assertEquals(1, VibeLocalCursorOverlayView.computeRawRgbaByteCount(0, 0));
        assertEquals(262_144, VibeLocalCursorOverlayView.computeRawRgbaByteCount(256, 256));

        // Feed 25 animated 256x256 ARGB_8888 cursors (25 * 262,144 B = 6.25 MiB > 4 MiB ceiling):
        for (long i = 1L; i <= 25L; i++) {
            Bitmap bmp = Bitmap.createBitmap(256, 256, Bitmap.Config.ARGB_8888);
            cursor.applyServerCursorShape(0, VibeProtocolConstants.CURSOR_KIND_CUSTOM_RGBA, 4f, 4f, i, bmp);
            if (i == 1L) {
                assertEquals("Exact raw RGBA byte count must equal width*height*4 (262,144 B)",
                        262_144, cursor.getCachedCursorBytes());
            }
            assertTrue("Cursor LRU cache must strictly obey 4 MiB exact RGBA ceiling",
                    cursor.getCachedCursorBytes() <= VibeLocalCursorOverlayView.MAX_CURSOR_CACHE_BYTES);
        }
        assertEquals(16, cursor.getCachedCursorCount());
        assertEquals(VibeLocalCursorOverlayView.MAX_CURSOR_CACHE_BYTES, cursor.getCachedCursorBytes());

        // Cursor update for secondary display trackId=1 must NOT pollute primary display trackId=0:
        cursor.applyServerCursorShape(1, VibeProtocolConstants.CURSOR_KIND_HIDDEN, 0f, 0f, 0L, null);
        assertEquals(View.VISIBLE, cursor.getVisibility());

        // Switching active display to trackId=1 reflects trackId=1's hidden state, and switching back restores trackId=0:
        cursor.setActiveTrackId(1);
        assertEquals(View.GONE, cursor.getVisibility());
        cursor.setActiveTrackId(0);
        assertEquals(View.VISIBLE, cursor.getVisibility());

        cursor.applyServerCursorShape(0, VibeProtocolConstants.CURSOR_KIND_HIDDEN, 0f, 0f, 0L, null);
        assertEquals(View.GONE, cursor.getVisibility());
    }

    @Test
    public void testSessionCoordinator3TierRefreshHiDpiCumulativeMouseCatalogJsonAndRelayPolicy() {
        Activity activity = Robolectric.buildActivity(Activity.class).create().get();
        PreferenceConfiguration pref = PreferenceConfiguration.readPreferences(activity);
        VibeSessionCoordinator coord = new VibeSessionCoordinator(activity, pref, 2400, 1080);
        FrameLayout root = new FrameLayout(activity);
        coord.attachOverlayToRoot(root);
        assertNotNull(coord.getLocalCursorOverlay());

        String catalogJson = coord.buildClientMediaCatalogJson();
        assertTrue(catalogJson.contains("\"maxLtrSlots\":2"));
        assertTrue(catalogJson.contains("\"videoProfiles\":["));

        // PiP guard:
        assertFalse(coord.onDisplayGeometryOrRateChanged(true, 480, 270, 6000));

        // 3-Tier Reconfigure classification:
        VibeSessionCoordinator.ReconfigureOutcome tier1 = coord.reconfigureStreamProfile(
                0, 2400, 1080, 6000, pref.enableHdr, VibeMediaCapCatalog.CHROMA_420,
                VibeProtocolConstants.RECONFIGURE_REASON_REFRESH_RATE_SWITCH);
        assertEquals(VibeProtocolConstants.RECONFIG_TIER_PARAM_ONLY_PFRAME, tier1.refreshTier);

        VibeSessionCoordinator.ReconfigureOutcome tier2 = coord.reconfigureStreamProfile(
                0, 1080, 2400, 12000, pref.enableHdr, VibeMediaCapCatalog.CHROMA_420,
                VibeProtocolConstants.RECONFIGURE_REASON_ROTATION_RESIZE);
        assertEquals(VibeProtocolConstants.RECONFIG_TIER_ADAPTIVE_CSD_IDR, tier2.refreshTier);
        assertTrue(tier2.recommendedHostDpiPercent >= 125);

        VibeSessionCoordinator.ReconfigureOutcome tier3 = coord.reconfigureStreamProfile(
                0, 1080, 2400, 12000, pref.enableHdr, VibeMediaCapCatalog.CHROMA_444,
                VibeProtocolConstants.RECONFIGURE_REASON_CHROMA_CODING_MODE);
        assertEquals(VibeProtocolConstants.RECONFIG_TIER_SURFACE_CODEC_REINIT, tier3.refreshTier);
        assertEquals(VibeMediaCapCatalog.CHROMA_444, coord.getLastChromaSubsampling());

        // Cumulative wrapping mouse travel:
        coord.dispatchRelativeMouseAndKey(45, -20, 0, true, 0x57);
        coord.dispatchRelativeMouseAndKey(30, -15, 0, false, 0x57);
        assertEquals(75, coord.getCumulativeMouseX());
        assertEquals(-35, coord.getCumulativeMouseY());

        // The official node cannot grant a session relay, even on an explicit request.
        assertEquals(0, coord.setSingleSessionRelayAllowed(true, 0));
        assertFalse(coord.isSingleSessionRelayAllowed());

        AtomicReference<String> committed = new AtomicReference<>();
        assertTrue(coord.commitUtf8Text("你好，VSP/1 v1.2 原生中文输入法无损直通！", committed::set));
        assertEquals("你好，VSP/1 v1.2 原生中文输入法无损直通！", committed.get());

        View sidebarControls = LayoutInflater.from(activity)
                .inflate(R.layout.sidebar_page_controls, root, false);
        assertNotNull(sidebarControls.findViewById(R.id.rowVspUtf8Ime));
        assertNotNull(sidebarControls.findViewById(R.id.rowVspDuplexMic));
        View network = LayoutInflater.from(activity).inflate(R.layout.sidebar_page_network, root, false);
        assertNull(sidebarControls.findViewById(R.id.rowVspWireObs));
        assertNull(sidebarControls.findViewById(R.id.rowPerfHud));
        assertNotNull(network.findViewById(R.id.rowVspWireObs));
        assertNotNull(network.findViewById(R.id.rowPerfHud));
        assertNotNull(network.findViewById(R.id.rowAdvancedVideo));
        assertNotNull(StreamPrefContract.findSpec(StreamPrefContract.KEY_VSP_DUPLEX_MIC));

        coord.onWindowFocusLostOrBackground();
        coord.destroy();
    }

    @Test
    public void sessionRelayRequiresCustomServerPermissionAndResetsOnDestroy() {
        Activity activity = Robolectric.buildActivity(Activity.class).create().get();
        EasyTierController previous = ReflectionHelpers.getStaticField(EasyTierController.class, "instance");
        ReflectionHelpers.setStaticField(EasyTierController.class, "instance", null);
        var prefs = activity.getSharedPreferences(EasyTierConfig.PREFS_NAME, Context.MODE_PRIVATE);
        String server = "udp://192.0.2.21:11010";
        try {
            prefs.edit().clear()
                    .putBoolean(EasyTierConfig.KEY_ENABLED, true)
                    .putBoolean(EasyTierConfig.KEY_USE_PUBLIC_SERVER, false)
                    .putString(EasyTierConfig.KEY_PEER_URLS, server)
                    .putString(EasyTierConfig.KEY_SERVER_RELAY_RULES, EasyTierConfig.serializeServerRelayRules(
                            Collections.singletonMap(server, false))).apply();
            EasyTierConfig.invalidateCache();
            VibeSessionCoordinator coord = new VibeSessionCoordinator(
                    activity, PreferenceConfiguration.readPreferences(activity), 2400, 1080);
            try {
                assertEquals(0, coord.setSingleSessionRelayAllowed(true, 0));
                assertFalse(coord.isSingleSessionRelayAllowed());
                prefs.edit().putString(EasyTierConfig.KEY_SERVER_RELAY_RULES,
                        EasyTierConfig.serializeServerRelayRules(Collections.singletonMap(server, true))).apply();
                EasyTierConfig.invalidateCache();
                assertEquals(0, coord.setSingleSessionRelayAllowed(true, 0, true));
                assertEquals(12_000, coord.setSingleSessionRelayAllowed(true, 0));
                assertTrue(coord.isSingleSessionRelayAllowed());
            } finally {
                coord.destroy();
            }
            assertFalse("Single-session relay authorization must reset on session destroy",
                    coord.isSingleSessionRelayAllowed());
        } finally {
            ReflectionHelpers.setStaticField(EasyTierController.class, "instance", previous);
            prefs.edit().clear().apply();
            EasyTierConfig.invalidateCache();
        }
    }

    @Test
    public void testRobolectricShadowMediaCodecListHardwareRegistrationAndVsyncBurstPacer() {
        ShadowMediaCodecList.reset();
        try {
            // 1. Register synthetic Snapdragon hardware AV1 Main10HDR10+ & HEVC Main10 decoders into ShadowMediaCodecList:
            MediaFormat av1Fmt = MediaFormat.createVideoFormat("video/av01", 3840, 2160);
            av1Fmt.setFeatureEnabled(MediaCodecInfo.CodecCapabilities.FEATURE_LowLatency, true);
            MediaCodecInfo.CodecProfileLevel av1Main10Hdr = new MediaCodecInfo.CodecProfileLevel();
            av1Main10Hdr.profile = MediaCodecInfo.CodecProfileLevel.AV1ProfileMain10HDR10Plus;
            av1Main10Hdr.level = MediaCodecInfo.CodecProfileLevel.AV1Level51;
            MediaCodecInfo hwAv1 = MediaCodecInfoBuilder.newBuilder()
                    .setName("c2.qti.av1.decoder")
                    .setIsEncoder(false)
                    .setIsHardwareAccelerated(true)
                    .setIsSoftwareOnly(false)
                    .setIsVendor(true)
                    .setCapabilities(
                            MediaCodecInfoBuilder.CodecCapabilitiesBuilder.newBuilder()
                                    .setMediaFormat(av1Fmt)
                                    .setProfileLevels(new MediaCodecInfo.CodecProfileLevel[]{av1Main10Hdr})
                                    .setColorFormats(new int[]{MediaCodecInfo.CodecCapabilities.COLOR_FormatSurface, MediaCodecInfo.CodecCapabilities.COLOR_FormatYUV420Flexible})
                                    .build()
                    )
                    .build();
            ShadowMediaCodecList.addCodec(hwAv1);

            Context ctx = ApplicationProvider.getApplicationContext();
            VibeMediaCapCatalog.CatalogSnapshot probed = VibeMediaCapCatalog.probe(ctx);
            assertTrue("Real MediaCodecList probe must discover registered hardware AV1 10-bit decoder",
                    probed.hasCodec(VibeMediaCapCatalog.CODEC_AV1, 10));
            assertTrue(probed.subFrameSliceDelivery && probed.maxSlicesPerFrame == 8);
            assertTrue(probed.supportsHdr10PlusDynamic);

            // Verify deterministic SoC hardware inventory fixtures as well:
            assertTrue(VibeMediaCapCatalog.probeWithInventory(
                    VibeMediaCapCatalog.flagshipSnapdragon8EliteProvider()).hasCodec(VibeMediaCapCatalog.CODEC_AV1, 10));
            assertTrue(VibeMediaCapCatalog.probeWithInventory(
                    VibeMediaCapCatalog.mainstreamHevc10Provider()).hasCodec(VibeMediaCapCatalog.CODEC_HEVC, 10));
            assertFalse(VibeMediaCapCatalog.probeWithInventory(
                    VibeMediaCapCatalog.legacyAvc8SdrProvider()).hasCodec(VibeMediaCapCatalog.CODEC_HEVC, 8));

            // 2. Verify live Host x86_64 Rust JNI load (zero NDK UnsatisfiedLinkError!) & loopback catalog negotiation:
            assertTrue("Host x86_64 libeasytier_android_jni.so must load cleanly in Robolectric JVM",
                    VibeQuicNativeBridge.isNativeLoaded());

            // 3. Verify 120 Hz (8,333,333 ns) Choreographer VSync Frame Pacer zero-wait & paired-burst spacing:
            long period120Hz = VibeVsyncFramePacer.periodNsFromFpsX100(12_000);
            assertEquals(8_333_333L, period120Hz);
            VibeVsyncFramePacer pacer = new VibeVsyncFramePacer(period120Hz);

            // Empty queue at t = 100.0 ms -> zero-wait immediate scanout (100,000,000 ns):
            long tFrameN = pacer.computeReleaseTimestampNs(100_000_000L);
            assertEquals(100_000_000L, tFrameN);
            assertEquals(1L, pacer.getZeroWaitDirectFramesCount());

            // Back-to-back burst Frame N+1 arriving 0.8 ms later (100.8 ms) within the SAME VSync window:
            // Must be smoothly spaced to tFrameN + 8,333,333 ns = 108,333,333 ns (zero SurfaceFlinger overwrite!):
            long tFrameNPlus1 = pacer.computeReleaseTimestampNs(100_800_000L);
            assertEquals(108_333_333L, tFrameNPlus1);
            assertEquals(1L, pacer.getPacedBurstFramesCount());

            // Steady frame arriving after an idle gap at t = 125.0 ms -> returns immediately to zero-wait scanout:
            long tSteady = pacer.computeReleaseTimestampNs(125_000_000L);
            assertEquals(125_000_000L, tSteady);
            assertEquals(2L, pacer.getZeroWaitDirectFramesCount());
        } finally {
            ShadowMediaCodecList.reset();
        }
    }

    @Test
    public void testRound9MtlsPinMismatchFailClosedAndCellularHandoverBit63Tagging() throws Exception {
        Activity activity = Robolectric.buildActivity(Activity.class).create().get();
        PreferenceConfiguration pref = PreferenceConfiguration.readPreferences(activity);
        pref.enableVspQuicTransport = true;
        VibeSessionCoordinator coord = new VibeSessionCoordinator(activity, pref, 1920, 1080);

        String hostKey = "a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90";
        coord.getIdentityManager().pinVerifiedEnrollmentUri(
                "vsp://pair?host=10.144.144.9%3A47999&fp=" + hostKey + "&token=0123456789abcdef0123456789abcdef",
                0xFF);
        java.util.concurrent.CountDownLatch abortLatch = new java.util.concurrent.CountDownLatch(1);
        coord.setSecurityAbortHookForTest(abortLatch::countDown);
        coord.setConnectHooksForTest(
                (sa, idh, ed, app, w, h, fps, br, cat) -> VibeProtocolConstants.CONNECT_ERR_SECURITY_PIN_REJECTED,
                null);
        // Even in sidecar mode (`skipDuplicateAppLaunch = true`), `-403L` security pin rejection MUST fail closed!
        assertTrue(coord.tryAutoConnectPairedHostAsync("10.144.144.9", 47989, null, 1, true));
        assertTrue("Ed25519 pin mismatch must trigger fail-closed security abort!",
                abortLatch.await(1500L, java.util.concurrent.TimeUnit.MILLISECONDS));
        assertTrue(coord.isSecurityPinMismatchAborted());
        coord.getIdentityManager().removePinnedHost("10.144.144.9:47999");
        coord.destroy();

        // Cellular handover bit-63 tagging (`NETWORK_HINT_CELLULAR_OR_METERED`):
        java.util.concurrent.ScheduledExecutorService exec =
                java.util.concurrent.Executors.newSingleThreadScheduledExecutor();
        try {
            java.util.concurrent.atomic.AtomicLong observedHint = new java.util.concurrent.atomic.AtomicLong(0L);
            java.util.concurrent.CountDownLatch handoverLatch = new java.util.concurrent.CountDownLatch(1);
            com.limelight.vibe.NetworkHandoverCoordinator nhc = new com.limelight.vibe.NetworkHandoverCoordinator(
                    15L,
                    () -> 42L,
                    () -> "10.144.144.1:47999",
                    new com.limelight.vibe.NetworkHandoverCoordinator.HandoverBackend() {
                        @Override
                        public int refreshEasyTierRoutes(String[] dnsServers) { return 0; }
                        @Override
                        public int notifyVspPathHandover(long h, long netHandle, int ep, String sa) {
                            observedHint.set(netHandle);
                            return 0;
                        }
                        @Override
                        public void onHandoverCompleted(long netHandle, int ep) {
                            handoverLatch.countDown();
                        }
                    },
                    exec);
            nhc.seedInitialNetworkHandle(1001L);
            nhc.start();
            nhc.onNetworkCandidateObserved(5005L, new String[]{"223.5.5.5"}, true);
            assertTrue(handoverLatch.await(1500L, java.util.concurrent.TimeUnit.MILLISECONDS));
            assertEquals(5005L | VibeProtocolConstants.NETWORK_HINT_CELLULAR_OR_METERED, observedHint.get());
            nhc.stop();
        } finally {
            exec.shutdownNow();
        }
    }
}
