package com.limelight.vibe;

import com.limelight.preferences.PreferenceConfiguration;

/** One stream request. Keep the protocol units intact when editing just one field. */
public final class VibeStreamProfile {
    public final int width, height, fpsX100, bitrateKbps;
    public final boolean followResolution, followFrameRate;

    public VibeStreamProfile(int width, int height, int fpsX100, int bitrateKbps) {
        this(width, height, fpsX100, bitrateKbps, false, false);
    }

    public VibeStreamProfile(int width, int height, int fpsX100, int bitrateKbps,
                             boolean followResolution, boolean followFrameRate) {
        this.width = width;
        this.height = height;
        this.fpsX100 = fpsX100;
        this.bitrateKbps = bitrateKbps;
        this.followResolution = followResolution;
        this.followFrameRate = followFrameRate;
    }

    VibeStreamProfile resolveHostMode(long handle, PreferenceConfiguration prefs) {
        if (!prefs.followHostResolution && !prefs.followHostFrameRate) return this;
        return resolveHostMode(VibeQuicNativeBridge.nativeHostDisplayMode(handle),
                prefs.followHostResolution, prefs.followHostFrameRate);
    }

    public VibeStreamProfile resolveHostMode(long mode, boolean useSize, boolean useRate) {
        int w = (int) ((mode >>> 32) & 0xffff), h = (int) ((mode >>> 16) & 0xffff);
        int rate = (int) (mode & 0xffff);
        boolean validSize = useSize && w >= 320 && w <= 4096 && h >= 240 && h <= 4096;
        boolean validRate = useRate && rate >= 1500 && rate <= 24000;
        return new VibeStreamProfile(validSize ? w & ~1 : width, validSize ? h & ~1 : height,
                validRate ? rate : fpsX100, bitrateKbps, useSize, useRate);
    }

    public boolean sameSize(VibeStreamProfile other) {
        return width == other.width && height == other.height;
    }

    public int changeReason(VibeStreamProfile previous) {
        if (!sameSize(previous)) return VibeProtocolConstants.RECONFIGURE_REASON_ROTATION_RESIZE;
        if (fpsX100 != previous.fpsX100) return VibeProtocolConstants.RECONFIGURE_REASON_REFRESH_RATE_SWITCH;
        return VibeProtocolConstants.RECONFIGURE_REASON_USER_BITRATE;
    }

    public boolean canApply() {
        return width >= 320 && height >= 240 && width <= 4096 && height <= 4096
                && (width & 1) == 0 && (height & 1) == 0 && fpsX100 >= 1500 && fpsX100 <= 24000
                && bitrateKbps >= 1500 && bitrateKbps <= 250000;
    }

    int submit(long handle, int track, boolean hdr, int chroma, int dpi, int reason) {
        if (handle <= 0 || !VibeQuicNativeBridge.isNativeLoaded()) return -1;
        return VibeQuicNativeBridge.nativeReconfigureSessionEx(handle, track, width, height,
                fpsX100, 0, hdr, chroma, dpi, bitrateKbps, reason);
    }
}
