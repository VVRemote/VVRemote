package com.limelight.binding.video;

import android.media.MediaCodec;
import android.media.MediaCodecInfo;
import android.media.MediaFormat;
import android.os.Build;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.LimeLog;

import java.util.Arrays;
import java.util.Collections;
import java.util.HashSet;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Locale;
import java.util.Set;
import java.util.concurrent.ConcurrentHashMap;

/**
 * Centralized vendor hardware video decoder low-latency profile registry & probing cache.
 * Extracted from MediaCodecHelper so vendor keys, probing cache, and RFI vendor-option detection
 * stay strictly synchronized from a single source of truth.
 */
public final class VendorCodecLowLatencyProfiles {

    private static final List<String> QUALCOMM_PREFIXES = Collections.unmodifiableList(
            Arrays.asList("omx.qcom", "c2.qti", "c2.qcom"));
    private static final List<String> TEGRA_PREFIXES = Collections.unmodifiableList(
            Arrays.asList("omx.nvidia", "c2.nvidia"));
    private static final List<String> MTK_PREFIXES = Collections.unmodifiableList(
            Arrays.asList("omx.mtk", "c2.mtk"));
    private static final List<String> KIRIN_PREFIXES = Collections.unmodifiableList(
            Arrays.asList("omx.hisi", "c2.hisi"));
    private static final List<String> EXYNOS_PREFIXES = Collections.unmodifiableList(
            Arrays.asList("omx.exynos", "c2.exynos"));
    private static final List<String> AMLOGIC_PREFIXES = Collections.unmodifiableList(
            Arrays.asList("omx.amlogic", "c2.amlogic"));

    // Qualcomm vendor extension keys
    public static final String QTI_LOW_LATENCY = "vendor.qti-ext-dec-low-latency.enable";
    public static final String QTI_PICTURE_ORDER = "vendor.qti-ext-dec-picture-order.enable";
    public static final String QTI_OUTPUT_FENCE_ENABLE = "vendor.qti-ext-output-fence.enable";
    public static final String QTI_OUTPUT_FENCE_TYPE = "vendor.qti-ext-output-fence.fence_type";
    public static final String QTI_OUTPUT_SW_FENCE_VALUE = "vendor.qti-ext-output-sw-fence-enable.value";

    // MediaTek vendor extension keys
    public static final String MTK_LOW_LATENCY_MODE = "vendor.mtk.vdec.low-latency.mode";
    public static final String MTK_CPU_BOOST_MODE = "vendor.mtk.vdec.cpu.boost.mode";

    // Kirin / Exynos / Generic / Tegra vendor keys
    public static final String HISI_LOW_LATENCY_REQ = "vendor.hisi-ext-low-latency-video-dec.video-scene-for-low-latency-req";
    public static final String HISI_LOW_LATENCY_RDY = "vendor.hisi-ext-low-latency-video-dec.video-scene-for-low-latency-rdy";
    public static final String EXYNOS_RTC_LOW_LATENCY = "vendor.rtc-ext-dec-low-latency.enable";
    public static final String VENDOR_GENERIC_LOW_LATENCY = "vendor.low-latency.enable";
    public static final String NVIDIA_DISABLE_OUTPUT_REORDER = "vendor.nvidia.disable-output-reorder";

    // Auto-derived SSOT set of all vendor low-latency keys across Qualcomm, MTK, Kirin, Exynos, Amlogic, and Tegra
    public static final Set<String> KNOWN_VENDOR_LOW_LATENCY_OPTIONS;

    static {
        Set<String> opts = new LinkedHashSet<>();
        for (String key : new String[]{
                QTI_LOW_LATENCY,
                QTI_PICTURE_ORDER,
                QTI_OUTPUT_FENCE_ENABLE,
                QTI_OUTPUT_SW_FENCE_VALUE,
                MTK_LOW_LATENCY_MODE,
                MTK_CPU_BOOST_MODE,
                HISI_LOW_LATENCY_REQ,
                EXYNOS_RTC_LOW_LATENCY,
                VENDOR_GENERIC_LOW_LATENCY,
                NVIDIA_DISABLE_OUTPUT_REORDER
        }) {
            opts.add(key.toLowerCase(Locale.US));
        }
        KNOWN_VENDOR_LOW_LATENCY_OPTIONS = Collections.unmodifiableSet(opts);
    }

    private static final ConcurrentHashMap<String, Set<String>> VENDOR_PARAM_CACHE = new ConcurrentHashMap<>();

    private VendorCodecLowLatencyProfiles() {
    }

    public static boolean isQualcommDecoder(@Nullable String decoderName) {
        return matchesPrefix(QUALCOMM_PREFIXES, decoderName);
    }

    public static boolean isNvidiaDecoder(@Nullable String decoderName) {
        return matchesPrefix(TEGRA_PREFIXES, decoderName);
    }

    private static boolean matchesPrefix(@NonNull List<String> prefixes, @Nullable String decoderName) {
        if (decoderName == null) {
            return false;
        }
        for (String prefix : prefixes) {
            if (decoderName.regionMatches(true, 0, prefix, 0, prefix.length())) {
                return true;
            }
        }
        return false;
    }

    @NonNull
    public static Set<String> querySupportedVendorParams(@Nullable String decoderName) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S || decoderName == null) {
            return Collections.emptySet();
        }
        String cacheKey = decoderName.toLowerCase(Locale.US);
        Set<String> cached = VENDOR_PARAM_CACHE.get(cacheKey);
        if (cached != null) {
            return cached;
        }
        MediaCodec probe = null;
        Set<String> resolved = Collections.emptySet();
        try {
            probe = MediaCodec.createByCodecName(decoderName);
            List<String> raw = probe.getSupportedVendorParameters();
            if (raw != null && !raw.isEmpty()) {
                HashSet<String> set = new HashSet<>(raw.size());
                for (String item : raw) {
                    if (item != null) {
                        set.add(item.toLowerCase(Locale.US));
                    }
                }
                resolved = Collections.unmodifiableSet(set);
            }
        } catch (Throwable ignored) {
        } finally {
            if (probe != null) {
                try {
                    probe.release();
                } catch (Throwable ignored) {
                }
            }
        }
        VENDOR_PARAM_CACHE.put(cacheKey, resolved);
        return resolved;
    }

    public static boolean decoderSupportsKnownVendorLowLatencyOption(@Nullable String decoderName) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S && decoderName != null) {
            Set<String> supported = querySupportedVendorParams(decoderName);
            for (String knownKey : KNOWN_VENDOR_LOW_LATENCY_OPTIONS) {
                if (supported.contains(knownKey)) {
                    LimeLog.info(decoderName + " supports known low latency option: " + knownKey);
                    return true;
                }
            }
        }
        return false;
    }

    public static boolean applyLowLatencyOptions(
            @NonNull MediaFormat videoFormat,
            @NonNull MediaCodecInfo decoderInfo,
            boolean ultraLowLatency,
            int tryNumber,
            boolean supportsAndroidRLowLatency,
            boolean supportsMaxOperatingRate
    ) {
        return applyLowLatencyOptions(
                videoFormat,
                decoderInfo.getName(),
                ultraLowLatency,
                tryNumber,
                supportsAndroidRLowLatency,
                supportsMaxOperatingRate);
    }

    public static boolean applyLowLatencyOptions(
            @NonNull MediaFormat videoFormat,
            @Nullable String name,
            boolean ultraLowLatency,
            int tryNumber,
            boolean supportsAndroidRLowLatency,
            boolean supportsMaxOperatingRate
    ) {
        // Keep baseline low-latency decoding independent of this preference.
        // Realtime codec scheduling is a best-effort, first-attempt request.
        if (ultraLowLatency && tryNumber == 0 && Build.VERSION.SDK_INT >= Build.VERSION_CODES.M &&
                (supportsAndroidRLowLatency || isQualcommDecoder(name))) {
            safeSetInt(videoFormat, MediaFormat.KEY_PRIORITY, 0);
        }
        if (isQualcommDecoder(name)) {
            return applyQualcommLowLatencyOptions(
                    videoFormat,
                    tryNumber,
                    supportsAndroidRLowLatency,
                    supportsMaxOperatingRate,
                    name
            );
        }

        boolean setNewOption = false;

        if (isNvidiaDecoder(name) && tryNumber < 1) {
            safeSetInt(videoFormat, "media.low-latency.enable", 1);
            safeSetInt(videoFormat, VENDOR_GENERIC_LOW_LATENCY, 1);
            safeSetInt(videoFormat, "disable-output-reorder", 1);
            safeSetInt(videoFormat, NVIDIA_DISABLE_OUTPUT_REORDER, 1);
            setNewOption = true;
        }

        if (tryNumber < 1) {
            // MediaFormat.KEY_LOW_LATENCY ("low-latency" = 1) disables multi-frame DPB output buffering on API 30+;
            // for known SoC vendor decoders (MTK/Kirin/Exynos/Amlogic/NVIDIA), also apply vendor zero-reorder keys
            // and max operating rate on try 0, backing off progressively on try >= 1 if configure() rejects them.
            videoFormat.setInteger("low-latency", 1);
            setNewOption = true;
            boolean hasExplicitVendorProfile = isNvidiaDecoder(name)
                    || matchesPrefix(MTK_PREFIXES, name)
                    || matchesPrefix(KIRIN_PREFIXES, name)
                    || matchesPrefix(EXYNOS_PREFIXES, name)
                    || matchesPrefix(AMLOGIC_PREFIXES, name);
            if (!ultraLowLatency && supportsAndroidRLowLatency && !hasExplicitVendorProfile) {
                if (supportsMaxOperatingRate) {
                    videoFormat.setInteger(MediaFormat.KEY_OPERATING_RATE, Short.MAX_VALUE);
                } else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
                    videoFormat.setInteger(MediaFormat.KEY_PRIORITY, 0);
                }
                return true;
            }
        }

        if (tryNumber < 2 && (!Build.MANUFACTURER.equalsIgnoreCase("xiaomi")
                || Build.VERSION.SDK_INT > Build.VERSION_CODES.M)) {
            videoFormat.setInteger("vdec-lowlatency", 1);
            setNewOption = true;
        }

        if (tryNumber < 3) {
            if (supportsMaxOperatingRate) {
                videoFormat.setInteger(MediaFormat.KEY_OPERATING_RATE, Short.MAX_VALUE);
                setNewOption = true;
            } else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
                videoFormat.setInteger(MediaFormat.KEY_PRIORITY, 0);
                setNewOption = true;
            }
        }

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && tryNumber < 4) {
            if (matchesPrefix(MTK_PREFIXES, name)) {
                safeSetInt(videoFormat, "vdec-lowlatency", 1);
                safeSetInt(videoFormat, MTK_CPU_BOOST_MODE, 1);
                safeSetInt(videoFormat, "vendor.mtk.vdec.cpu.boost.mode.value", 1);
                safeSetInt(videoFormat, "vendor.mtk.vdec.dvfs.mode", 1);
                safeSetInt(videoFormat, "vendor.mtk.vdec.dvfs.level", 1);
                safeSetInt(videoFormat, MTK_LOW_LATENCY_MODE, 1);
                if (ultraLowLatency && tryNumber == 0 && Build.VERSION.SDK_INT >= Build.VERSION_CODES.S &&
                        querySupportedVendorParams(name).contains("vendor.mtk.vdec.ultra-low-latency")) {
                    safeSetInt(videoFormat, "vendor.mtk.vdec.ultra-low-latency", 1);
                }
                safeSetInt(videoFormat, "vendor.mtk.vdec.disable-idle", 1);
                safeSetInt(videoFormat, "vendor.mtk.vdec.preload.frame.count", 1);
                safeSetInt(videoFormat, "vendor.mtk.vdec.buffer.fetch.timeout.ms", 4);
                safeSetInt(videoFormat, "vendor.mtk.vdec.bq.guard.interval.time", 4);
                safeSetInt(videoFormat, "vendor.mtk.vdec.input.max.queue.depth", 3);
                safeSetInt(videoFormat, "vendor.mtk.vdec.output.max.queue.depth", 3);
                safeSetInt(videoFormat, "vendor.mtk.vdec.vsync.adjust.enable", 0);
                safeSetInt(videoFormat, "vendor.mtk.vdec.nvop.skip", 1);
                safeSetInt(videoFormat, "vendor.mtk.vdec.skip.mode", 0);
                safeSetInt(videoFormat, "vendor.mtk.vdec.drop.nonref.frame", 0);
                safeSetInt(videoFormat, "vendor.mtk.vdec.frame-drop.policy", 0);
                safeSetInt(videoFormat, MediaFormat.KEY_OPERATING_RATE, Short.MAX_VALUE);
                safeSetInt(videoFormat, MediaFormat.KEY_PRIORITY, 0);
                setNewOption = true;
            } else if (matchesPrefix(KIRIN_PREFIXES, name)) {
                videoFormat.setInteger(HISI_LOW_LATENCY_REQ, 1);
                videoFormat.setInteger(HISI_LOW_LATENCY_RDY, -1);
                setNewOption = true;
            } else if (matchesPrefix(EXYNOS_PREFIXES, name)) {
                videoFormat.setInteger(EXYNOS_RTC_LOW_LATENCY, 1);
                setNewOption = true;
            } else if (matchesPrefix(AMLOGIC_PREFIXES, name)) {
                videoFormat.setInteger(VENDOR_GENERIC_LOW_LATENCY, 1);
                setNewOption = true;
            }
        }

        return setNewOption;
    }

    private static boolean applyQualcommLowLatencyOptions(
            @NonNull MediaFormat videoFormat,
            int tryNumber,
            boolean supportsOfficialLL,
            boolean supportsMaxOperatingRate,
            @Nullable String decoderName
    ) {
        if (tryNumber >= 6) {
            return false;
        }
        boolean changed = false;

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R || supportsOfficialLL) {
            videoFormat.setInteger("low-latency", 1);
            changed = true;
        }

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            if (tryNumber <= 1 && supportsMaxOperatingRate) {
                videoFormat.setInteger(MediaFormat.KEY_OPERATING_RATE, Short.MAX_VALUE);
                changed = true;
            } else if (tryNumber == 2) {
                int targetFps = videoFormat.containsKey(MediaFormat.KEY_FRAME_RATE)
                        ? Math.max(30, videoFormat.getInteger(MediaFormat.KEY_FRAME_RATE))
                        : 60;
                videoFormat.setInteger(MediaFormat.KEY_OPERATING_RATE, targetFps);
                videoFormat.setInteger(MediaFormat.KEY_PRIORITY, 0);
                changed = true;
            }
        }

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            Set<String> supportedVendor = querySupportedVendorParams(decoderName);

            if (tryNumber == 0 && Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                if (applyQtiVendorIntIfSupported(videoFormat, supportedVendor, QTI_OUTPUT_FENCE_ENABLE, 1, false)) {
                    applyQtiVendorIntIfSupported(videoFormat, supportedVendor, QTI_OUTPUT_FENCE_TYPE, 1, false);
                    changed = true;
                }
                if (applyQtiVendorIntIfSupported(videoFormat, supportedVendor, QTI_OUTPUT_SW_FENCE_VALUE, 1, false)) {
                    changed = true;
                }
            }

            if (tryNumber <= 3) {
                if (applyQtiVendorIntIfSupported(videoFormat, supportedVendor, QTI_PICTURE_ORDER, 1, true)) {
                    changed = true;
                }
            }

            if (tryNumber <= 4) {
                if (applyQtiVendorIntIfSupported(videoFormat, supportedVendor, QTI_LOW_LATENCY, 1, true)) {
                    changed = true;
                }
            }
        }

        if (!changed && tryNumber > 0) {
            return false;
        }
        return changed;
    }

    private static boolean applyQtiVendorIntIfSupported(
            @NonNull MediaFormat format,
            @NonNull Set<String> supportedVendor,
            @NonNull String key,
            int value,
            boolean allowPreS
    ) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            if (!supportedVendor.contains(key.toLowerCase(Locale.US))) {
                return false;
            }
        } else if (!allowPreS) {
            return false;
        }
        format.setInteger(key, value);
        return true;
    }

    private static void safeSetInt(@NonNull MediaFormat format, @NonNull String key, int value) {
        try {
            format.setInteger(key, value);
        } catch (Throwable ignored) {
        }
    }
}
