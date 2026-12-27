package com.limelight.vibe;

import android.content.Context;
import android.media.AudioManager;
import android.media.MediaCodecInfo;
import android.media.MediaCodecList;
import android.media.MediaFormat;
import android.os.Build;
import android.view.Display;
import android.view.WindowManager;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.google.gson.Gson;
import com.google.gson.annotations.SerializedName;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.Locale;

/**
 * Declarative VSP/1 v1.2 {@code MediaCapabilityCatalog} serialized onto the {@code vsp.ctrl.v1}
 * QUIC control stream during session negotiation ({@code ConnectAndLaunchWithCatalog}).
 *
 * <p>Advertises hardware decoder profiles (AV1/HEVC/H.264 8/10-bit 4:2:0/4:4:4), dynamic
 * {@code maxLtrSlots} ({@code 0..4}, defaulting to {@code 2} ping-pong slots for universal
 * AMD AMF / Intel QSV / VAAPI / NVENC compatibility across dual-track {@code VVF1} 24-byte
 * reliable streams and {@code k <= 64} 24-byte bounded RS-FEC datagrams), sub-frame slice
 * capability metadata, zero-copy GPU upscaling shaders, hardware AEC duplex mic availability, and
 * Opus multichannel beds feeding Android 12L+ {@code Spatializer}.</p>
 */
public final class VibeMediaCapCatalog {

    public static final int CODEC_H264 = 1;
    public static final int CODEC_HEVC = 2;
    public static final int CODEC_AV1 = 3;

    public static final int CHROMA_420 = 1;
    public static final int CHROMA_422 = 2;
    public static final int CHROMA_444 = 3;
    public static final int CHROMA_RGB = 4;

    public static final int TRANSFER_SDR_BT709 = 1;
    public static final int TRANSFER_HDR10_PQ = 2;
    public static final int TRANSFER_HLG = 3;
    public static final int TRANSFER_LINEAR_FP16 = 4;
    public static final int TRANSFER_DOLBY_VISION = 5;

    public static final int DEFAULT_PING_PONG_LTR_SLOTS = 2;

    private static final Gson GSON = new Gson();

    public static final class VideoProfileEntry {
        @SerializedName("codec")
        public final int codec;

        @SerializedName("bitDepth")
        public final int bitDepth;

        @SerializedName("chromaSubsampling")
        public final int chromaSubsampling;

        @SerializedName("colorTransfer")
        public final int colorTransfer;

        @SerializedName("maxWidth")
        public final int maxWidth;

        @SerializedName("maxHeight")
        public final int maxHeight;

        @SerializedName("maxFpsX100")
        public final int maxFpsX100;

        @SerializedName("hardwareAccelerated")
        public final boolean hardwareAccelerated;

        @SerializedName("lowLatencyFeature")
        public final boolean lowLatencyFeature;

        public VideoProfileEntry() {
            this(CODEC_H264, 8, CHROMA_420, TRANSFER_SDR_BT709, 1920, 1080, 6000, true, false);
        }

        public VideoProfileEntry(
                int codec,
                int bitDepth,
                int chromaSubsampling,
                int colorTransfer,
                int maxWidth,
                int maxHeight,
                int maxFpsX100,
                boolean hardwareAccelerated,
                boolean lowLatencyFeature
        ) {
            this.codec = codec;
            this.bitDepth = bitDepth;
            this.chromaSubsampling = chromaSubsampling;
            this.colorTransfer = colorTransfer;
            this.maxWidth = maxWidth;
            this.maxHeight = maxHeight;
            this.maxFpsX100 = maxFpsX100;
            this.hardwareAccelerated = hardwareAccelerated;
            this.lowLatencyFeature = lowLatencyFeature;
        }
    }

    public static final class CatalogSnapshot {
        @SerializedName("videoProfiles")
        public final List<VideoProfileEntry> videoProfiles;

        @SerializedName("maxLtrSlots")
        public final int maxLtrSlots;

        @SerializedName("maxSlicesPerFrame")
        public final int maxSlicesPerFrame;

        @SerializedName("subFrameSliceDelivery")
        public final boolean subFrameSliceDelivery;

        @SerializedName("perSliceMicroHeader")
        public final boolean perSliceMicroHeader;

        @SerializedName("supportsHdr10Static")
        public final boolean supportsHdr10Static;

        @SerializedName("supportsHdr10PlusDynamic")
        public final boolean supportsHdr10PlusDynamic;

        @SerializedName("supportsDolbyVisionRpu")
        public final boolean supportsDolbyVisionRpu;

        @SerializedName("supportsZeroCopyGpuUpscale")
        public final boolean supportsZeroCopyGpuUpscale;

        @SerializedName("supportsExperimentalAuxMv")
        public final boolean supportsExperimentalAuxMv;

        @SerializedName("supportsDuplexMicOpus")
        public final boolean supportsDuplexMicOpus;

        @SerializedName("hasHardwareAec")
        public final boolean hasHardwareAec;

        @SerializedName("supportsMultichannelSpatializerBed")
        public final boolean supportsMultichannelSpatializerBed;

        @SerializedName("supportsSpatialAudioObjects")
        public final boolean supportsSpatialAudioObjects;

        @SerializedName("maxSpatialObjects")
        public final int maxSpatialObjects;

        public CatalogSnapshot() {
            this(Collections.emptyList(), DEFAULT_PING_PONG_LTR_SLOTS, 1,
                    false, false, false, false, false, false, false, true, false, false, false, 0);
        }

        public CatalogSnapshot(
                @NonNull List<VideoProfileEntry> videoProfiles,
                int maxLtrSlots,
                int maxSlicesPerFrame,
                boolean subFrameSliceDelivery,
                boolean perSliceMicroHeader,
                boolean supportsHdr10Static,
                boolean supportsHdr10PlusDynamic,
                boolean supportsDolbyVisionRpu,
                boolean supportsZeroCopyGpuUpscale,
                boolean supportsExperimentalAuxMv,
                boolean supportsDuplexMicOpus,
                boolean hasHardwareAec,
                boolean supportsMultichannelSpatializerBed,
                boolean supportsSpatialAudioObjects,
                int maxSpatialObjects
        ) {
            this.videoProfiles = Collections.unmodifiableList(new ArrayList<>(videoProfiles));
            this.maxLtrSlots = Math.max(0, Math.min(4, maxLtrSlots));
            this.maxSlicesPerFrame = maxSlicesPerFrame;
            this.subFrameSliceDelivery = subFrameSliceDelivery;
            this.perSliceMicroHeader = perSliceMicroHeader;
            this.supportsHdr10Static = supportsHdr10Static;
            this.supportsHdr10PlusDynamic = supportsHdr10PlusDynamic;
            this.supportsDolbyVisionRpu = supportsDolbyVisionRpu;
            this.supportsZeroCopyGpuUpscale = supportsZeroCopyGpuUpscale;
            this.supportsExperimentalAuxMv = supportsExperimentalAuxMv;
            this.supportsDuplexMicOpus = supportsDuplexMicOpus;
            this.hasHardwareAec = hasHardwareAec;
            this.supportsMultichannelSpatializerBed = supportsMultichannelSpatializerBed;
            this.supportsSpatialAudioObjects = supportsSpatialAudioObjects;
            this.maxSpatialObjects = maxSpatialObjects;
        }

        public boolean hasCodec(int codec, int minBitDepth) {
            for (VideoProfileEntry entry : videoProfiles) {
                if (entry.codec == codec && entry.bitDepth >= minBitDepth) {
                    return true;
                }
            }
            return false;
        }

        /** Standalone VSP feeds a single, already configured video/avc MediaCodec. */
        @NonNull
        public CatalogSnapshot forStandaloneAvc() {
            List<VideoProfileEntry> avc = new ArrayList<>();
            for (VideoProfileEntry profile : videoProfiles) {
                if (profile.codec == CODEC_H264 && profile.bitDepth == 8
                        && profile.chromaSubsampling == CHROMA_420
                        && profile.colorTransfer == TRANSFER_SDR_BT709) {
                    avc.add(profile);
                }
            }
            // The inventory only lists hardware codecs. MediaCodec may have
            // successfully configured a software AVC decoder instead.
            if (avc.isEmpty()) avc.add(new VideoProfileEntry());
            return new CatalogSnapshot(avc, maxLtrSlots, 1, false, false,
                    false, false, false, supportsZeroCopyGpuUpscale, false,
                    supportsDuplexMicOpus, hasHardwareAec, supportsMultichannelSpatializerBed,
                    supportsSpatialAudioObjects, maxSpatialObjects);
        }

        @NonNull
        public String forLaunch(com.limelight.preferences.PreferenceConfiguration prefs, boolean patches) {
            return forLaunch(prefs, patches, false);
        }

        public String forLaunch(com.limelight.preferences.PreferenceConfiguration prefs,
                                boolean patches, boolean portrait) {
            com.google.gson.JsonObject json = GSON.toJsonTree(this).getAsJsonObject();
            json.addProperty("supportsDesktopPatches", patches);
            json.addProperty("desktopOptions", patches ? 8 : 0);
            json.addProperty("experimentRequests", prefs.experimentRequests >= 0 && prefs.experimentRequests <= 255
                    ? prefs.experimentRequests : 0);
            json.addProperty("preferLocalCursorChannel", prefs.enableVspLocalHwCursor);
            json.addProperty("requestHdr10", prefs.enableHdr);
            json.addProperty("requestMicUplink", prefs.enableVspDuplexMic);
            json.addProperty("supportsDuplexMicVm", true);
            json.addProperty("privacyScreen", prefs.enableHostPrivacyScreen);
            json.addProperty("privacyCurtain", prefs.enableHostPrivacyCurtain);
            json.addProperty("audioOutputMode",
                    com.limelight.preferences.PreferenceConfiguration.audioOutputModeToString(prefs.audioOutputMode));
            // Send the original mode. The host overlays exclusive privacy and restores this on unlock.
            json.addProperty("requestVirtualDisplay", prefs.useVirtualDisplay || prefs.virtualDisplayAsSecondary);
            json.addProperty("virtualDisplayAsSecondary", prefs.virtualDisplayAsSecondary);
            json.addProperty("adjustPhysicalDisplay", !prefs.virtualDisplayAsSecondary && prefs.adjustPhysicalDisplay);
            json.addProperty("stretchToFit", prefs.stretchToFit);
            json.addProperty("followHostResolution", prefs.followHostResolution);
            json.addProperty("followHostFrameRate", prefs.followHostFrameRate);
            if (prefs.routeProfile != null) {
                prefs.routeProfile.appendCatalogJson(json, portrait);
            }
            return GSON.toJson(json);
        }

        @NonNull
        public String toJson() {
            return GSON.toJson(this);
        }
    }

    public interface CodecInventoryProvider {
        @NonNull
        CatalogSnapshot buildSnapshot();
    }

    @NonNull
    public static CatalogSnapshot probeWithInventory(@NonNull CodecInventoryProvider provider) {
        return provider.buildSnapshot();
    }

    @NonNull
    public static CodecInventoryProvider flagshipSnapdragon8EliteProvider() {
        return () -> {
            List<VideoProfileEntry> list = new ArrayList<>();
            list.add(new VideoProfileEntry(CODEC_AV1, 10, CHROMA_420, TRANSFER_HDR10_PQ, 3840, 2160, 14400, true, true));
            list.add(new VideoProfileEntry(CODEC_HEVC, 10, CHROMA_444, TRANSFER_HDR10_PQ, 3840, 2160, 14400, true, true));
            list.add(new VideoProfileEntry(CODEC_HEVC, 10, CHROMA_420, TRANSFER_HDR10_PQ, 3840, 2160, 14400, true, true));
            list.add(new VideoProfileEntry(CODEC_H264, 8, CHROMA_420, TRANSFER_SDR_BT709, 3840, 2160, 12000, true, true));
            return new CatalogSnapshot(
                    list, DEFAULT_PING_PONG_LTR_SLOTS, 8, true, true,
                    true, true, false, true, false, true, true, true, false, 0);
        };
    }

    @NonNull
    public static CodecInventoryProvider mainstreamHevc10Provider() {
        return () -> {
            List<VideoProfileEntry> list = new ArrayList<>();
            list.add(new VideoProfileEntry(CODEC_HEVC, 10, CHROMA_420, TRANSFER_HDR10_PQ, 3840, 2160, 12000, true, true));
            list.add(new VideoProfileEntry(CODEC_H264, 8, CHROMA_420, TRANSFER_SDR_BT709, 1920, 1080, 12000, true, true));
            return new CatalogSnapshot(
                    list, DEFAULT_PING_PONG_LTR_SLOTS, 4, true, true,
                    true, false, false, true, false, true, true, false, false, 0);
        };
    }

    @NonNull
    public static CodecInventoryProvider legacyAvc8SdrProvider() {
        return () -> {
            List<VideoProfileEntry> list = new ArrayList<>();
            list.add(new VideoProfileEntry(CODEC_H264, 8, CHROMA_420, TRANSFER_SDR_BT709, 1920, 1080, 6000, true, false));
            return new CatalogSnapshot(
                    list, DEFAULT_PING_PONG_LTR_SLOTS, 1, false, false,
                    false, false, false, false, false, true, false, false, false, 0);
        };
    }

    private VibeMediaCapCatalog() {
    }

    @NonNull
    public static CatalogSnapshot probe(@NonNull Context context) {
        List<VideoProfileEntry> profiles = new ArrayList<>();
        boolean anyLowLatencySlice = false;
        boolean hdr10Static = probeDisplayHdrTypes(context, Display.HdrCapabilities.HDR_TYPE_HDR10);
        boolean hdr10Plus = Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q
                && probeDisplayHdrTypes(context, Display.HdrCapabilities.HDR_TYPE_HDR10_PLUS);
        boolean dolbyVision = probeDisplayHdrTypes(context, Display.HdrCapabilities.HDR_TYPE_DOLBY_VISION);

        try {
            MediaCodecList codecList = new MediaCodecList(MediaCodecList.REGULAR_CODECS);
            MediaCodecInfo[] infos = codecList.getCodecInfos();
            if (infos != null) {
                for (MediaCodecInfo info : infos) {
                    if (info.isEncoder() || !isHardwareDecoder(info)) {
                        continue;
                    }
                    for (String mime : info.getSupportedTypes()) {
                        int codecId = mapMimeToCodec(mime);
                        if (codecId == 0) {
                            continue;
                        }
                        MediaCodecInfo.CodecCapabilities caps = info.getCapabilitiesForType(mime);
                        boolean lowLat = Build.VERSION.SDK_INT >= Build.VERSION_CODES.R
                                && caps.isFeatureSupported(MediaCodecInfo.CodecCapabilities.FEATURE_LowLatency);
                        anyLowLatencySlice |= lowLat;

                        int maxW = 3840;
                        int maxH = 2160;
                        int maxFpsX100 = 12000;
                        MediaCodecInfo.VideoCapabilities vcaps = caps.getVideoCapabilities();
                        if (vcaps != null) {
                            maxW = Math.min(8192, vcaps.getSupportedWidths().getUpper());
                            maxH = Math.min(4320, vcaps.getSupportedHeights().getUpper());
                            maxFpsX100 = Math.min(24000, vcaps.getSupportedFrameRates().getUpper() * 100);
                        }

                        profiles.add(new VideoProfileEntry(
                                codecId, 8, CHROMA_420, TRANSFER_SDR_BT709,
                                maxW, maxH, maxFpsX100, true, lowLat));

                        if (supports10BitProfile(codecId, caps.profileLevels)) {
                            profiles.add(new VideoProfileEntry(
                                    codecId, 10, CHROMA_420,
                                    hdr10Static ? TRANSFER_HDR10_PQ : TRANSFER_SDR_BT709,
                                    maxW, maxH, maxFpsX100, true, lowLat));
                        }
                        if (supportsHdr10PlusProfile(codecId, caps.profileLevels)) {
                            hdr10Plus = true;
                        }
                    }
                }
            }
        } catch (Throwable ignored) {
        }

        if (profiles.isEmpty()) {
            profiles.add(new VideoProfileEntry(
                    CODEC_HEVC, 8, CHROMA_420, TRANSFER_SDR_BT709,
                    3840, 2160, 12000, true, true));
            profiles.add(new VideoProfileEntry(
                    CODEC_H264, 8, CHROMA_420, TRANSFER_SDR_BT709,
                    3840, 2160, 12000, true, true));
        }

        boolean spatializerBed = probeSpatializerAvailable(context);
        boolean hwAec = VibeDuplexMicController.isHardwareAecSupported();

        return new CatalogSnapshot(
                profiles,
                DEFAULT_PING_PONG_LTR_SLOTS,
                anyLowLatencySlice ? 8 : 1,
                anyLowLatencySlice,
                anyLowLatencySlice,
                hdr10Static,
                hdr10Plus,
                dolbyVision,
                true,
                false,
                true,
                hwAec,
                spatializerBed,
                false,
                0);
    }

    private static int mapMimeToCodec(@Nullable String mime) {
        if (mime == null) {
            return 0;
        }
        if (MediaFormat.MIMETYPE_VIDEO_AVC.equalsIgnoreCase(mime)) {
            return CODEC_H264;
        }
        if (MediaFormat.MIMETYPE_VIDEO_HEVC.equalsIgnoreCase(mime)) {
            return CODEC_HEVC;
        }
        if ("video/av01".equalsIgnoreCase(mime)) {
            return CODEC_AV1;
        }
        return 0;
    }

    public static boolean isHardwareDecoder(@NonNull MediaCodecInfo info) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            return info.isHardwareAccelerated() && !info.isSoftwareOnly();
        }
        String name = info.getName().toLowerCase(Locale.ROOT);
        return !name.startsWith("omx.google.") && !name.startsWith("c2.android.");
    }

    private static boolean supports10BitProfile(
            int codecId,
            @Nullable MediaCodecInfo.CodecProfileLevel[] levels
    ) {
        if (levels == null) {
            return false;
        }
        for (MediaCodecInfo.CodecProfileLevel pl : levels) {
            if (codecId == CODEC_HEVC && (
                    pl.profile == MediaCodecInfo.CodecProfileLevel.HEVCProfileMain10
                    || pl.profile == MediaCodecInfo.CodecProfileLevel.HEVCProfileMain10HDR10
                    || (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q
                        && pl.profile == MediaCodecInfo.CodecProfileLevel.HEVCProfileMain10HDR10Plus))) {
                return true;
            }
            if (codecId == CODEC_AV1 && Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q && (
                    pl.profile == MediaCodecInfo.CodecProfileLevel.AV1ProfileMain10
                    || pl.profile == MediaCodecInfo.CodecProfileLevel.AV1ProfileMain10HDR10
                    || pl.profile == MediaCodecInfo.CodecProfileLevel.AV1ProfileMain10HDR10Plus)) {
                return true;
            }
        }
        return false;
    }

    private static boolean supportsHdr10PlusProfile(
            int codecId,
            @Nullable MediaCodecInfo.CodecProfileLevel[] levels
    ) {
        if (levels == null || Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) {
            return false;
        }
        for (MediaCodecInfo.CodecProfileLevel pl : levels) {
            if (codecId == CODEC_HEVC
                    && pl.profile == MediaCodecInfo.CodecProfileLevel.HEVCProfileMain10HDR10Plus) {
                return true;
            }
            if (codecId == CODEC_AV1
                    && pl.profile == MediaCodecInfo.CodecProfileLevel.AV1ProfileMain10HDR10Plus) {
                return true;
            }
        }
        return false;
    }

    @SuppressWarnings("deprecation")
    private static boolean probeDisplayHdrTypes(@NonNull Context context, int targetHdrType) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.N) {
            return false;
        }
        try {
            WindowManager wm = (WindowManager) context.getSystemService(Context.WINDOW_SERVICE);
            if (wm == null) {
                return false;
            }
            Display display = wm.getDefaultDisplay();
            if (display == null) {
                return false;
            }
            Display.HdrCapabilities hdrCaps = display.getHdrCapabilities();
            if (hdrCaps == null) {
                return false;
            }
            int[] supported = hdrCaps.getSupportedHdrTypes();
            if (supported != null) {
                for (int t : supported) {
                    if (t == targetHdrType) {
                        return true;
                    }
                }
            }
        } catch (Throwable ignored) {
        }
        return false;
    }

    private static boolean probeSpatializerAvailable(@NonNull Context context) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S_V2) {
            return false;
        }
        try {
            AudioManager am = (AudioManager) context.getSystemService(Context.AUDIO_SERVICE);
            return am != null
                    && am.getSpatializer() != null
                    && am.getSpatializer().isAvailable();
        } catch (Throwable ignored) {
            return false;
        }
    }
}
