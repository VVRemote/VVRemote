package com.limelight.vibe;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import android.graphics.Bitmap;
import android.graphics.Matrix;
import android.graphics.RectF;
import android.view.LayoutInflater;
import android.view.Surface;
import android.view.View;

import androidx.appcompat.view.ContextThemeWrapper;
import androidx.test.core.app.ApplicationProvider;

import com.limelight.R;
import com.limelight.nvstream.av.video.VideoDecoderRenderer;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.PairingManager;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.preferences.StreamPrefContract;
import com.limelight.profiles.ProfilesManager;
import com.limelight.profiles.DeviceStreamSettings;
import com.limelight.shadows.ShadowMoonBridge;

import java.util.ArrayList;
import java.util.List;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

@Config(sdk = 33, shadows = {ShadowMoonBridge.class})
@RunWith(RobolectricTestRunner.class)
public class VibeUnifiedPairingAndQrTest {
    @Test
    public void hostResolutionAndRateFollowIndependentlyAcrossConnections() {
        android.content.Context context = ApplicationProvider.getApplicationContext();
        PreferenceConfiguration defaults = PreferenceConfiguration.readPreferences(context);
        assertFalse(defaults.virtualDisplayAsSecondary);
        assertFalse(defaults.stretchToFit);
        long mode = (3840L << 32) | (2160L << 16) | 12000L;
        VibeStreamProfile base = new VibeStreamProfile(1280, 720, 6000, 10000);
        VibeStreamProfile sizeOnly = base.resolveHostMode(mode, true, false);
        assertEquals(3840, sizeOnly.width);
        assertEquals(2160, sizeOnly.height);
        assertEquals(6000, sizeOnly.fpsX100);
        VibeStreamProfile rateOnly = base.resolveHostMode(mode, false, true);
        assertEquals(1280, rateOnly.width);
        assertEquals(12000, rateOnly.fpsX100);
        DeviceStreamSettings.onPaired(context, "test-1");
        VibeStreamProfile following = base.resolveHostMode(mode, true, true);
        DeviceStreamSettings.saveVideo(context, "test-1", base, following, false);
        PreferenceConfiguration reread = DeviceStreamSettings.read(context, "test-1");
        assertTrue(reread.followHostResolution);
        assertTrue(reread.followHostFrameRate);
        DeviceStreamSettings.saveVideo(context, "test-1", following, base, false);
        reread = DeviceStreamSettings.read(context, "test-1");
        assertFalse(reread.followHostResolution);
        assertFalse(reread.followHostFrameRate);
    }

    @Test
    public void profileSurvivesReconnectAndTouchDefaultsAreIndependent() {
        android.content.Context context = ApplicationProvider.getApplicationContext();
        ProfilesManager profiles = ProfilesManager.getInstance();
        PreferenceConfiguration defaults = PreferenceConfiguration.readPreferences(context);
        assertTrue(defaults.enableMultiTouchScreen);
        assertFalse(defaults.enableMultiTouchGestures);
        profiles.writeScopedBoolean(context, StreamPrefContract.KEY_MULTI_TOUCH_GESTURES, true);
        assertTrue(PreferenceConfiguration.readPreferences(context).enableMultiTouchScreen);
        assertTrue(PreferenceConfiguration.readPreferences(context).enableMultiTouchGestures);
        assertTrue(PreferenceConfiguration.readPreferences(context).enableMultiTouchScreen);
        assertFalse(defaults.showVirtualMouse);
        for (boolean touch : new boolean[]{true, false}) {
            for (boolean mouse : new boolean[]{false, true}) {
                profiles.writeScopedBoolean(context, StreamPrefContract.KEY_DIRECT_TOUCH, touch);
                profiles.writeScopedBoolean(context, StreamPrefContract.KEY_VIRTUAL_MOUSE, mouse);
                PreferenceConfiguration config = PreferenceConfiguration.readPreferences(context);
                assertEquals(touch, config.enableMultiTouchScreen);
                assertEquals(mouse, config.showVirtualMouse);
                assertTrue(config.enableMultiTouchGestures);
            }
        }

        DeviceStreamSettings.onPaired(context, "test-2");
        DeviceStreamSettings.saveVideo(context, "test-2", new VibeStreamProfile(1280, 720, 6000, 10000),
                new VibeStreamProfile(1080, 1920, 5994, 27500), true);
        PreferenceConfiguration.invalidateCache();
        PreferenceConfiguration reconnect = DeviceStreamSettings.read(context, "test-2");
        assertEquals(1920, reconnect.width);
        assertEquals(1080, reconnect.height);
        assertEquals(59.94f, reconnect.fps, 0.001f);
        assertEquals(27500, reconnect.bitrate);
    }


    @Test
    public void testQrBitmapEncodeAndDecodeRoundTripForVspPairingUri() throws Exception {
        String sampleFp = "7f4e9c12a8b03561d4e72890ab12cd34ef560123456789abcdef0123456789ab";
        String uri = "vsp://pair?host=192.168.1.25%3A47999&fp=" + sampleFp
                + "&token=9f8e7d6c5b4a39281706f5e4d3c2b1a0";

        Bitmap qrBmp = VibeQrDecoder.encodeQrBitmap(uri, 320);
        assertNotNull(qrBmp);
        String decoded = VibeQrDecoder.decodeBitmap(qrBmp);
        assertEquals(uri, decoded);

        VibeEd25519IdentityManager.ParsedEnrollmentUri parsed =
                VibeEd25519IdentityManager.parseEnrollmentUri(decoded);
        assertEquals("192.168.1.25:47999", parsed.hostAddress);
        assertEquals(sampleFp, parsed.pinnedServerPubKeyHex);
        assertEquals("9f8e7d6c5b4a39281706f5e4d3c2b1a0", parsed.secretToken);
    }

    @Test
    public void testUnifiedSixDigitPinGeneratorsAndStrictPhysicalLanGate() {
        String pin = VibeHostDiscoveryBridge.generateSixDigitPin();
        assertEquals(6, pin.length());
        assertTrue(pin.matches("\\d{6}"));
        assertEquals(7, VibeHostDiscoveryBridge.formatGroupedSixDigitPin(pin).length());

        String pmPin = PairingManager.generatePinString();
        assertEquals("All PIN generators must produce 6-digit PINs", 6, pmPin.length());
        assertTrue(pmPin.matches("\\d{6}"));

        ComputerDetails lanPc = new ComputerDetails();
        lanPc.activeAddress = new ComputerDetails.AddressTuple("192.168.31.88", 47989);
        assertTrue(VibeHostDiscoveryBridge.isStrictPhysicalLanComputer(lanPc));

        ComputerDetails easyTierPc = new ComputerDetails();
        easyTierPc.easyTierAddress = new ComputerDetails.AddressTuple("10.144.144.2", 47989);
        easyTierPc.activeAddress = easyTierPc.easyTierAddress;
        assertFalse(VibeHostDiscoveryBridge.isStrictPhysicalLanComputer(easyTierPc));

        ComputerDetails cgnatPc = new ComputerDetails();
        cgnatPc.activeAddress = new ComputerDetails.AddressTuple("100.64.12.8", 47989);
        assertFalse(VibeHostDiscoveryBridge.isStrictPhysicalLanComputer(cgnatPc));

        ComputerDetails clashTunPc = new ComputerDetails();
        clashTunPc.activeAddress = new ComputerDetails.AddressTuple("198.18.0.1", 47989);
        assertFalse(VibeHostDiscoveryBridge.isStrictPhysicalLanComputer(clashTunPc));

        ComputerDetails wanPc = new ComputerDetails();
        wanPc.activeAddress = new ComputerDetails.AddressTuple("203.0.113.42", 47989);
        assertFalse(VibeHostDiscoveryBridge.isStrictPhysicalLanComputer(wanPc));
    }

    @Test
    public void sameDeviceUsesTwoRoutesButReassignedIpDoesNotMergePairedDevices() {
        String key = "89".repeat(32);
        String other = "42".repeat(32);
        ComputerDetails lan = new ComputerDetails();
        ComputerDetails overlay = new ComputerDetails();
        lan.uuid = VibeHostDiscoveryBridge.deriveUuidFromEd25519Hex(key);
        overlay.uuid = lan.uuid;
        lan.localAddress = new ComputerDetails.AddressTuple("192.168.3.20", 47989);
        overlay.easyTierAddress = new ComputerDetails.AddressTuple("10.144.8.2", 47989);
        lan.activeAddress = lan.localAddress;
        overlay.activeAddress = overlay.easyTierAddress;
        lan.pairState = overlay.pairState = PairingManager.PairState.PAIRED;
        lan.state = ComputerDetails.State.ONLINE;
        assertTrue(VibeHostDiscoveryBridge.matchesDiscoveredComputer(lan, overlay));
        VibeHostDiscoveryBridge.mergeExistingComputerIntoDiscovered(lan, overlay);
        assertEquals(lan.localAddress, overlay.activeAddress);
        assertEquals("10.144.8.2", overlay.easyTierAddress.address);
        overlay.uuid = VibeHostDiscoveryBridge.deriveUuidFromEd25519Hex(other);
        VibeHostDiscoveryBridge.rememberKnownHostPubKey(null, lan.uuid, key);
        VibeHostDiscoveryBridge.rememberKnownHostPubKey(null, overlay.uuid, other);
        assertFalse(VibeHostDiscoveryBridge.matchesDiscoveredComputer(lan, overlay));
    }

    @Test
    public void testSameIpDuplicateHostMatchingAndUnpairedGhostDetection() {
        ComputerDetails mdnsGhost = new ComputerDetails();
        mdnsGhost.uuid = "legacy-mdns-uuid";
        mdnsGhost.localAddress = new ComputerDetails.AddressTuple("192.168.1.50", 47989);
        mdnsGhost.pairState = PairingManager.PairState.NOT_PAIRED;

        ComputerDetails vspLive = new ComputerDetails();
        vspLive.uuid = "7f4e9c12-a8b0-3561-d4e7-2890ab12cd34";
        vspLive.activeAddress = new ComputerDetails.AddressTuple("192.168.1.50", 47989);
        vspLive.pairState = PairingManager.PairState.NOT_PAIRED;

        assertTrue(VibeHostDiscoveryBridge.sharesPrimaryHostIp(mdnsGhost, vspLive));
        assertFalse(VibeHostDiscoveryBridge.isComputerPaired(
                ApplicationProvider.getApplicationContext(), mdnsGhost));

        ComputerDetails otherHost = new ComputerDetails();
        otherHost.uuid = "other-uuid";
        otherHost.localAddress = new ComputerDetails.AddressTuple("192.168.1.51", 47989);
        assertFalse(VibeHostDiscoveryBridge.sharesPrimaryHostIp(vspLive, otherHost));
    }

    @Test
    public void testQrScannerCameraTransformAxesAndTopLeftSwitchButtonLayout() {
        // Portrait phone (sensor 90/270, 1280x720) held in Landscape ROTATION_90 (2000x1000):
        // Portrait Top-Right (2000, 0) = Earpiece + Power-button -> must map to Landscape Top-Left (x=0, y<=0).
        Matrix mRot90 = VibeCameraTransformHelper.computeTextureMatrix(
                2000, 1000, 1280, 720, 90, Surface.ROTATION_90);
        float[] pts90 = new float[]{
                0f, 0f,       // Portrait TL -> Landscape BL
                2000f, 0f,    // Portrait TR -> Landscape TL
                0f, 1000f,    // Portrait BL -> Landscape BR
                2000f, 1000f  // Portrait BR -> Landscape TR
        };
        mRot90.mapPoints(pts90);
        assertEquals(0f, pts90[2], 0.5f);
        assertEquals(-62.5f, pts90[3], 0.5f);
        assertEquals(2000f, pts90[6], 0.5f);
        assertEquals(-62.5f, pts90[7], 0.5f);
        assertEquals(16f / 9f, (pts90[6] - pts90[2]) / (pts90[1] - pts90[3]), 0.001f);

        // Front camera (sensor 270) in ROTATION_270 (2000x1000):
        Matrix mRot270 = VibeCameraTransformHelper.computeTextureMatrix(
                2000, 1000, 1280, 720, 270, Surface.ROTATION_270);
        RectF bounds270 = new RectF(0, 0, 2000, 1000);
        mRot270.mapRect(bounds270);
        assertTrue(bounds270.left <= 0.5f && bounds270.right >= 1999.5f);
        assertTrue(bounds270.top <= 0.5f && bounds270.bottom >= 999.5f);
        assertEquals(16f / 9f, bounds270.width() / bounds270.height(), 0.001f);

        // Portrait ROTATION_0 (1080x1440): 9:16 isotropic center-crop, upright.
        Matrix mRot0 = VibeCameraTransformHelper.computeTextureMatrix(
                1080, 1440, 1280, 720, 90, Surface.ROTATION_0);
        RectF bounds0 = new RectF(0, 0, 1080, 1440);
        mRot0.mapRect(bounds0);
        assertEquals(9f / 16f, bounds0.width() / bounds0.height(), 0.001f);
        assertTrue(bounds0.left <= 0.5f && bounds0.right >= 1079.5f);
        assertTrue(bounds0.top <= 0.5f && bounds0.bottom >= 1439.5f);

        // Verify top-left camera switch button inflates cleanly in activity_vibe_qr_scanner.xml
        ContextThemeWrapper themed = new ContextThemeWrapper(
                ApplicationProvider.getApplicationContext(), R.style.AppTheme);
        View root = LayoutInflater.from(themed).inflate(R.layout.activity_vibe_qr_scanner, null, false);
        assertNotNull(root.findViewById(R.id.vibeQrSwitchCameraBtn));
    }

    @Test
    public void microphoneNeedsExplicitPreferenceAndNegotiationBeforeCapture() {
        android.content.Context context = ApplicationProvider.getApplicationContext();
        PreferenceConfiguration prefs = PreferenceConfiguration.readPreferences(context);
        VibeMediaCapCatalog.CatalogSnapshot catalog =
                VibeMediaCapCatalog.flagshipSnapdragon8EliteProvider().buildSnapshot().forStandaloneAvc();
        com.google.gson.Gson gson = new com.google.gson.Gson();
        prefs.enableVspDuplexMic = false;
        com.google.gson.JsonObject off = gson.fromJson(catalog.forLaunch(prefs, false), com.google.gson.JsonObject.class);
        assertFalse(off.get("requestMicUplink").getAsBoolean());
        prefs.enableVspDuplexMic = true;
        com.google.gson.JsonObject on = gson.fromJson(catalog.forLaunch(prefs, false), com.google.gson.JsonObject.class);
        assertTrue(on.get("requestMicUplink").getAsBoolean());
        assertTrue(on.get("supportsDuplexMicVm").getAsBoolean());
        VibeDuplexMicController mic = new VibeDuplexMicController(context);
        mic.setSessionBindingQuietly(12345L, null);
        assertFalse(mic.negotiated());
        assertFalse(mic.start());
        assertFalse(mic.isRunning());
    }

    @Test
    public void standaloneCatalogMatchesConfiguredAvcDecoderAndPreservesAudio() {
        VibeMediaCapCatalog.CatalogSnapshot device =
                VibeMediaCapCatalog.flagshipSnapdragon8EliteProvider().buildSnapshot();
        VibeMediaCapCatalog.CatalogSnapshot standalone = device.forStandaloneAvc();
        assertTrue(device.hasCodec(VibeMediaCapCatalog.CODEC_AV1, 10));
        assertEquals(1, standalone.videoProfiles.size());
        VibeMediaCapCatalog.VideoProfileEntry avc = standalone.videoProfiles.get(0);
        assertEquals(VibeMediaCapCatalog.CODEC_H264, avc.codec);
        assertEquals(8, avc.bitDepth);
        assertEquals(VibeMediaCapCatalog.CHROMA_420, avc.chromaSubsampling);
        assertEquals(VibeMediaCapCatalog.TRANSFER_SDR_BT709, avc.colorTransfer);
        assertFalse(standalone.supportsHdr10Static);
        assertFalse(standalone.supportsHdr10PlusDynamic);
        assertEquals(device.supportsDuplexMicOpus, standalone.supportsDuplexMicOpus);
        assertEquals(device.hasHardwareAec, standalone.hasHardwareAec);
    }

    @Test
    public void testAnnexBFrameSplitterExtractsCsdAndVspVirtualDisplayReady() {
        List<Integer> submittedTypes = new ArrayList<>();
        List<Integer> submittedLengths = new ArrayList<>();
        VideoDecoderRenderer fakeRenderer = new VideoDecoderRenderer() {
            @Override public int setup(int format, int width, int height, int redrawRate) { return 0; }
            @Override public void start() {}
            @Override public void stop() {}
            @Override public void cleanup() {}
            @Override public void setHdrMode(boolean enabled, byte[] hdrMetadata) {}
            @Override public int getCapabilities() { return 0; }
            @Override
            public int submitDecodeUnit(byte[] data, int len, int type, int frameNum,
                    int frameType, char hostLat, long rxMs, long enqMs) {
                submittedTypes.add(type);
                submittedLengths.add(len);
                assertTrue(len >= 5);
                return MoonBridge.DR_OK;
            }
        };

        byte[] fusedIdr = new byte[]{
                0, 0, 0, 1, 0x67, 0x64, 0x00, 0x1F,
                0, 0, 0, 1, 0x68, (byte) 0xEB, (byte) 0xE3, (byte) 0xCB,
                0, 0, 0, 1, 0x65, (byte) 0x88, (byte) 0x84, 0x21
        };
        VibeVideoReceiveLoop.FrameSink sink = VibeVideoReceiveLoop.wrapDecoderRenderer(fakeRenderer);
        assertEquals(MoonBridge.DR_NEED_IDR,
                sink.onVideoAccessUnit(1, 1, VibeProtocolConstants.VIDEO_FLAG_KEYFRAME, 0, fusedIdr, fusedIdr.length));
        assertTrue(submittedTypes.isEmpty());
        int rc = sink.onVideoAccessUnit(0, 1, VibeProtocolConstants.VIDEO_FLAG_KEYFRAME, 0, fusedIdr, fusedIdr.length);
        assertEquals(MoonBridge.DR_OK, rc);
        assertEquals(3, submittedTypes.size());
        assertEquals(Integer.valueOf(MoonBridge.BUFFER_TYPE_SPS), submittedTypes.get(0));
        assertEquals(Integer.valueOf(MoonBridge.BUFFER_TYPE_PPS), submittedTypes.get(1));
        assertEquals(Integer.valueOf(MoonBridge.BUFFER_TYPE_PICDATA), submittedTypes.get(2));

        // Native reassembly has already removed the TLV prefix. A matching byte
        // sequence inside the final slice is not a second metadata footer.
        byte[] pFrame = {0, 0, 0, 1, 0x41, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 0, 0, 'V', 'S', 'B', '1'};
        assertEquals(MoonBridge.DR_OK, sink.onVideoAccessUnit(0, 2,
                VibeProtocolConstants.VIDEO_FLAG_HAS_SIDEBAND_EXT, -1, pFrame, pFrame.length));
        assertEquals(Integer.valueOf(pFrame.length), submittedLengths.get(3));

        ComputerDetails vspHost = new ComputerDetails();
        vspHost.httpsPort = 0;
        vspHost.serverCert = null;
        VibeHostDiscoveryBridge.applyVspVirtualDisplayCapabilities(vspHost, null);
        assertTrue(vspHost.vDisplaySupported);
        assertTrue(vspHost.vDisplayDriverReady);
        assertTrue(VibeHostDiscoveryBridge.isVirtualDisplayReady(vspHost));
    }

    @Test
    public void testUuidFirstPinResolutionDeletePurgeAndKeyRotationUnpair() {
        android.content.Context ctx = ApplicationProvider.getApplicationContext();
        VibeEd25519IdentityManager idMgr = new VibeEd25519IdentityManager(ctx);
        String keyA = "1111111122222222333333334444444455555555666666667777777788888888";
        String keyB = "99999999aaaaaaaabbbbbbbbccccccccddddddddeeeeeeeeffffffff00000000";
        String uuidA = VibeHostDiscoveryBridge.deriveUuidFromEd25519Hex(keyA);
        String uuidB = VibeHostDiscoveryBridge.deriveUuidFromEd25519Hex(keyB);

        // 1. Host A is pinned on 192.168.1.77 and Host B is pinned by UUID on 192.168.1.88.
        //    When DHCP swaps Host B onto 192.168.1.77, UUID-first lookup MUST resolve Host B's key!
        idMgr.pinHostPublicKey(uuidA, keyA, VibeProtocolConstants.PERM_ALL_DEFAULT);
        idMgr.pinHostPublicKey("192.168.1.77", keyA, VibeProtocolConstants.PERM_ALL_DEFAULT);
        idMgr.pinHostPublicKey("192.168.1.77:47999", keyA, VibeProtocolConstants.PERM_ALL_DEFAULT);
        idMgr.pinHostPublicKey(uuidB, keyB, VibeProtocolConstants.PERM_ALL_DEFAULT);
        idMgr.pinHostPublicKey("192.168.1.88", keyB, VibeProtocolConstants.PERM_ALL_DEFAULT);

        VibeEd25519IdentityManager.PinnedHostRecord resolvedB =
                idMgr.findPinnedHostForSession("192.168.1.77", 47989, uuidB);
        assertNotNull(resolvedB);
        assertEquals(keyB, resolvedB.serverPubKeyHex);

        // 2. Host key rotation on 192.168.1.77: if live beacon announces keyB while only keyA was pinned
        //    to 192.168.1.77, removeStaleHostIpPin evicts stale IP pins and marks an unpinned key NOT_PAIRED.
        String keyC = "abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789";
        String uuidC = VibeHostDiscoveryBridge.deriveUuidFromEd25519Hex(keyC);
        VibeHostDiscoveryBridge.rememberKnownHostPubKey("192.168.1.77", uuidC, keyC);
        idMgr.removeStaleHostIpPin("192.168.1.77", keyC);
        ComputerDetails rotated = new ComputerDetails();
        rotated.uuid = uuidC;
        rotated.httpsPort = 0;
        rotated.activeAddress = new ComputerDetails.AddressTuple("192.168.1.77", 47989);
        rotated.pairState = PairingManager.PairState.NOT_PAIRED;
        assertFalse("Host with rotated Ed25519 key must not be falsely treated as paired",
                VibeHostDiscoveryBridge.isComputerPaired(ctx, rotated));

        // 3. Deleting / forgetting Host B purges 100% of its UUID + IP + host:port pins & cached pubkeys!
        ComputerDetails hostB = new ComputerDetails();
        hostB.uuid = uuidB;
        hostB.httpsPort = 0;
        hostB.activeAddress = new ComputerDetails.AddressTuple("192.168.1.88", 47989);
        hostB.localAddress = hostB.activeAddress;
        idMgr.pinHostPublicKey("192.168.1.88:47999", keyB, VibeProtocolConstants.PERM_ALL_DEFAULT);
        VibeHostDiscoveryBridge.rememberKnownHostPubKey("192.168.1.88", uuidB, keyB);
        assertTrue(VibeHostDiscoveryBridge.isComputerPaired(ctx, hostB));

        VibeHostDiscoveryBridge.forgetComputer(ctx, hostB);
        hostB.pairState = PairingManager.PairState.NOT_PAIRED;
        assertNull(idMgr.findPinnedHostForSession("192.168.1.88", 47989, uuidB));
        assertNull(VibeHostDiscoveryBridge.lookupKnownHostPubKey(uuidB));
        assertNull(VibeHostDiscoveryBridge.lookupKnownHostPubKey("192.168.1.88"));
        assertFalse("Deleted computer must immediately return unpaired for re-pairing",
                VibeHostDiscoveryBridge.isComputerPaired(ctx, hostB));

        idMgr.purgePinnedComputer(uuidA, "192.168.1.77");
        VibeHostDiscoveryBridge.forgetComputer(ctx, rotated);
    }
}
