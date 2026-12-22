package com.limelight.binding.video;

import android.media.MediaFormat;
import android.os.Build;

import com.limelight.nvstream.jni.MoonBridge;

import java.util.Arrays;

/**
 * Thread-safe HDR10 static metadata &amp; color aspect applier extracted from
 * {@link MediaCodecDecoderRenderer}.
 */
final class MediaCodecHdrMetadataApplier {

    private final Object hdrStateLock = new Object();
    private volatile boolean hdrModeEnabled = false;
    private byte[] currentHdrMetadata;

    MediaFormat createBaseMediaFormat(
            String mimeType,
            int initialWidth,
            int initialHeight,
            int refreshRate,
            boolean adaptivePlayback,
            int activeVideoFormat,
            int preferredColorRange,
            int preferredColorSpace
    ) {
        MediaFormat format = MediaFormat.createVideoFormat(mimeType, initialWidth, initialHeight);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            format.setInteger(MediaFormat.KEY_FRAME_RATE, refreshRate);
        }
        if (adaptivePlayback) {
            format.setInteger(MediaFormat.KEY_MAX_WIDTH, initialWidth);
            format.setInteger(MediaFormat.KEY_MAX_HEIGHT, initialHeight);
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP && initialWidth * initialHeight >= 1920 * 1080) {
            int minSafeBytes = Math.max(2 * 1024 * 1024, (initialWidth * initialHeight * 3) / 4);
            format.setInteger(MediaFormat.KEY_MAX_INPUT_SIZE, minSafeBytes);
        }
        applyColorAspectsToFormat(format, activeVideoFormat, preferredColorRange, preferredColorSpace);
        return format;
    }

    void applyColorAspectsToFormat(
            MediaFormat format,
            int activeVideoFormat,
            int preferredColorRange,
            int preferredColorSpace
    ) {
        byte[] metaSnapshot;
        boolean activeHdr;
        synchronized (hdrStateLock) {
            activeHdr = ((activeVideoFormat & MoonBridge.VIDEO_FORMAT_MASK_10BIT) != 0) && hdrModeEnabled;
            metaSnapshot = activeHdr ? currentHdrMetadata : null;
        }
        MediaCodecDecoderSelector.applyColorAspectsToFormat(
                format, activeHdr, metaSnapshot, preferredColorRange, preferredColorSpace);
    }

    /**
     * Updates the cached HDR10 static metadata state if running on Android N+ and the values
     * genuinely changed.
     *
     * @return {@code true} when HDR state changed and a decoder restart + IDR should be triggered
     */
    boolean updateHdrMode(boolean enabled, byte[] hdrMetadata) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.N) {
            return false;
        }
        byte[] cleanMeta = (enabled && MediaCodecDecoderSelector.hasValidHdrMetadata(hdrMetadata))
                ? Arrays.copyOf(hdrMetadata, 24) : null;
        synchronized (hdrStateLock) {
            if (this.hdrModeEnabled == enabled && Arrays.equals(this.currentHdrMetadata, cleanMeta)) {
                return false;
            }
            this.hdrModeEnabled = enabled;
            this.currentHdrMetadata = cleanMeta;
            return true;
        }
    }
}
