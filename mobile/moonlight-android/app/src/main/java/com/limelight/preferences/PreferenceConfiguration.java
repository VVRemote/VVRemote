package com.limelight.preferences;

import android.content.Context;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.os.Build;
import android.view.Display;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;
import androidx.preference.PreferenceManager;

import com.limelight.nvstream.jni.MoonBridge;

import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicLong;

public class PreferenceConfiguration implements Cloneable {

    public enum ScaleMode {
        FIT,
        FILL,
        STRETCH
    }

    public enum FormatOption {
        AUTO,
        FORCE_AV1,
        FORCE_HEVC,
        FORCE_H264
    }

    public enum AnalogStickForScrolling {
        NONE,
        RIGHT,
        LEFT
    }

    public static final String CUSTOM_REFRESH_RATE_PREF_STRING = StreamPrefContract.KEY_CUSTOM_REFRESH_RATE;
    public static final String CUSTOM_RESOLUTION_PREF_STRING = StreamPrefContract.KEY_CUSTOM_RESOLUTION;

    static final String RESOLUTION_PREF_STRING = StreamPrefContract.KEY_RESOLUTION;
    static final String FPS_PREF_STRING = StreamPrefContract.KEY_FPS;
    static final String BITRATE_PREF_STRING = StreamPrefContract.KEY_BITRATE_KBPS;
    static final String AUDIO_CONFIG_PREF_STRING = StreamPrefContract.KEY_AUDIO_CONFIG;
    static final String UNLOCK_FPS_STRING = StreamPrefContract.KEY_UNLOCK_FPS;
    public static final String CHECKBOX_KEEP_STREAM_IN_BACKGROUND = StreamPrefContract.KEY_KEEP_STREAM_IN_BACKGROUND;

    static final String DEFAULT_RESOLUTION = "1280x720";
    static final String DEFAULT_FPS = "60";
    public static final String DEFAULT_LANGUAGE = "default";
    private static final int DEFAULT_DEADZONE = 5;
    private static final int DEFAULT_OPACITY = 90;

    public static final int FRAME_PACING_MIN_LATENCY = 0;
    public static final int FRAME_PACING_BALANCED = 1;
    public static final int FRAME_PACING_CAP_FPS = 2;
    public static final int FRAME_PACING_MAX_SMOOTHNESS = 3;

    public static final String RES_360P = "640x360";
    public static final String RES_480P = "854x480";
    public static final String RES_720P = "1280x720";
    public static final String RES_1080P = "1920x1080";
    public static final String RES_1440P = "2560x1440";
    public static final String RES_4K = "3840x2160";
    public static final String RES_NATIVE = "Native";

    private static final class CachedSnapshot {
        final long revision;
        final SharedPreferences basePrefs;
        final int smallestScreenWidthDp;
        final PreferenceConfiguration config;

        CachedSnapshot(long revision, SharedPreferences basePrefs, int smallestScreenWidthDp, PreferenceConfiguration config) {
            this.revision = revision;
            this.basePrefs = basePrefs;
            this.smallestScreenWidthDp = smallestScreenWidthDp;
            this.config = config;
        }
    }

    private static final Object CACHE_LOCK = new Object();
    private static final AtomicLong CACHE_REVISION = new AtomicLong(1L);
    private static final AtomicBoolean LEGACY_MIGRATED = new AtomicBoolean(false);
    private static volatile Boolean sIsTelevisionDevice = null;
    private static volatile CachedSnapshot sCachedDefault = null;
    private static SharedPreferences sRegisteredBasePrefs = null;

    // Strong static listener reference so SharedPreferencesImpl WeakHashMap never drops invalidation
    private static final SharedPreferences.OnSharedPreferenceChangeListener BASE_PREF_LISTENER =
            (sharedPreferences, key) -> invalidateCache();

    public static void invalidateCache() {
        CACHE_REVISION.incrementAndGet();
        sCachedDefault = null;
    }

    public int width, height, bitrate;
    public float fps;
    public boolean forceTightThresholds;
    public boolean enableUltraLowLatency;
    public String customResolution;
    public String customRefreshRate;
    public StreamRouteProfile routeProfile;
    public FormatOption videoFormat;
    public int deadzonePercentage;
    public int oscOpacity;
    public int oscKeyboardOpacity;
    public int onscreenKeyboardHeight;
    public boolean onscreenKeyboardAutoFitDisabled;
    public int onscreenKeyboardWidth;
    public String onscreenKeyboardAlignMode;
    public boolean enforceDisplayMode, useVirtualDisplay, enableSops, playHostAudio, disableWarnings, fullScreen;
    public boolean virtualDisplayAsSecondary;
    public boolean adjustPhysicalDisplay, stretchToFit;
    public boolean followHostResolution, followHostFrameRate;
    public ScaleMode videoScaleMode;
    public String language;
    public int renderMode;
    public boolean smallIconMode, multiController, usbDriver, flipFaceButtons;
    public boolean onscreenController;
    public boolean hideOSCWhenHasGamepad;
    public boolean enableBatteryReport;
    public boolean forceQwerty, backAsMeta, rightAltAsMeta, ignoreSynthEvents, backAsGuide;
    public boolean smartClipboardSync, smartClipboardSyncToast, hideClipboardContent, stickyModifierKey;
    public boolean onlyL3R3, showGuideButton, enableHdr, enablePip;

    public float parallax_depth;
    public float convergence_ratio;
    public float balance_shift;
    public volatile boolean enablePerfOverlay, enablePerfLogging, enablePerfOverlayLite, enablePerfOverlayLiteDialog, enablePerfOverlayBottom;
    public boolean enableLatencyToast, enableBackMenu, enableFloatingButton, keepStreamInBackground, showOverlayZoomToggleButton;

    public boolean autoInvertVideoResolution;
    public int resolutionScaleFactor;
    public boolean autoOrientation;
    public boolean enableKeyboard;
    public boolean enableJoyConFix;
    public boolean enableNewAnalogStick;
    public boolean enableFullExDisplay;
    public boolean alignDisplayTopCenter;

    public int touchSensitivityX;
    public int touchSensitivityY;
    public boolean touchSensitivityRotationAuto;
    public boolean touchSensitivityGlobal;
    public boolean enableTouchSensitivity;
    public boolean enableMultiTouchScreen;
    public boolean enableMouseLocalCursor;
    public boolean enableMultiTouchGestures;
    public boolean disableDefaultExtraKeys;
    public boolean enableDeviceRumble;
    public boolean enableCommitText;
    public boolean enableKeyboardVibrate;
    public boolean enableKeyboardSquare;
    public boolean enableOnScreenStyleOfficial;
    public int enableNewAnalogStickOpacity;

    public int trackpadSensitivityX;
    public int trackpadSensitivityY;
    public boolean trackpadDragDropVibration;
    public int trackpadDragDropThreshold;
    public boolean trackpadSwapAxis;

    public boolean bindAllUsb;
    public boolean mouseEmulation;
    public AnalogStickForScrolling analogStickForScrolling;
    public boolean mouseNavButtons;
    public boolean swapVirtualButtons;
    public boolean unlockFps;
    public boolean preferLowerDelays;

    public boolean vibrateOsc;
    public boolean vibrateFallbackToDevice;
    public int vibrateFallbackToDeviceStrength;
    public boolean showVirtualMouse, disableTouchOnVirtualMouse;
    public boolean isDirectTouchEffective() { return enableMultiTouchScreen && !(showVirtualMouse && disableTouchOnVirtualMouse); }
    public MoonBridge.AudioConfiguration audioConfiguration;
    public int framePacing;
    public boolean absoluteMouseMode;
    public boolean enableAudioFx;
    public boolean reduceRefreshRate;
    public boolean fullRange;
    public boolean gamepadMotionSensors;
    public boolean gamepadTouchpadAsMouse;
    public boolean gamepadMotionSensorsFallbackToDevice;
    public boolean forceMotionSensorsFallbackToDevice;
    public boolean enableRumble;
    public boolean enableVspQuicTransport = true;
    public int experimentRequests = 0;
    public boolean enableVspLocalHwCursor = true;
    public boolean enableVspDuplexMic = false;
    public boolean enableHostPrivacyCurtain = false;
    public boolean enableHostPrivacyScreen = false;
    public int audioOutputMode = 0;

    public static int parseAudioOutputMode(@Nullable String raw, boolean legacyPlayHostAudio) {
        if ("host".equalsIgnoreCase(raw)) return 1;
        if ("both".equalsIgnoreCase(raw)) return 2;
        if ("controller".equalsIgnoreCase(raw)) return 0;
        return legacyPlayHostAudio ? 2 : 0;
    }

    @NonNull
    public static String audioOutputModeToString(int mode) {
        return mode == 1 ? "host" : (mode == 2 ? "both" : "controller");
    }

    public boolean rememberZoomPan;
    public float zoomScale;
    public float panOffsetX;
    public float panOffsetY;

    @NonNull
    public PreferenceConfiguration copy() {
        try {
            return (PreferenceConfiguration) super.clone();
        } catch (CloneNotSupportedException e) {
            throw new AssertionError(e);
        }
    }

    public static boolean isNativeResolution(int width, int height) {
        return !((width == 640 && height == 360)
                || (width == 854 && height == 480)
                || (width == 1280 && height == 720)
                || (width == 1920 && height == 1080)
                || (width == 2560 && height == 1440)
                || (width == 3840 && height == 2160));
    }

    public static boolean isSquarishScreen(int width, int height) {
        float longDim = Math.max(width, height);
        float shortDim = Math.min(width, height);
        return longDim / shortDim < 1.3f;
    }

    public static boolean isSquarishScreen(Display display) {
        int width, height;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            width = display.getMode().getPhysicalWidth();
            height = display.getMode().getPhysicalHeight();
        } else {
            width = display.getWidth();
            height = display.getHeight();
        }
        return isSquarishScreen(width, height);
    }

    static String convertFromLegacyResolutionString(String resString) {
        if (resString == null) return RES_720P;
        if (resString.equalsIgnoreCase("360p")) return RES_360P;
        if (resString.equalsIgnoreCase("480p")) return RES_480P;
        if (resString.equalsIgnoreCase("720p")) return RES_720P;
        if (resString.equalsIgnoreCase("1080p")) return RES_1080P;
        if (resString.equalsIgnoreCase("1440p")) return RES_1440P;
        if (resString.equalsIgnoreCase("4K")) return RES_4K;
        return RES_720P;
    }

    static int getWidthFromResolutionString(String resString) {
        int xIdx = resString.indexOf('x');
        return xIdx > 0 ? Integer.parseInt(resString.substring(0, xIdx)) : 1280;
    }

    static int getHeightFromResolutionString(String resString) {
        int xIdx = resString.indexOf('x');
        return xIdx > 0 && xIdx + 1 < resString.length() ? Integer.parseInt(resString.substring(xIdx + 1)) : 720;
    }

    private static String getResolutionString(int width, int height) {
        switch (height) {
            case 360: return RES_360P;
            case 480: return RES_480P;
            case 1080: return RES_1080P;
            case 1440: return RES_1440P;
            case 2160: return RES_4K;
            default: return RES_720P;
        }
    }

    public static int getDefaultBitrate(String resString, String fpsString) {
        int width = getWidthFromResolutionString(resString);
        int height = getHeightFromResolutionString(resString);
        int fps = Math.round(parseFloatOrDefault(fpsString, 60f));

        double frameRateFactor = (fps <= 60 ? fps : (Math.sqrt(fps / 60.f) * 60.f)) / 30.f;
        int[] pixelVals = {640 * 360, 854 * 480, 1280 * 720, 1920 * 1080, 2560 * 1440, 3840 * 2160, -1};
        int[] factorVals = {1, 2, 5, 10, 20, 40, -1};

        float resolutionFactor;
        int pixels = width * height;
        for (int i = 0; ; i++) {
            if (pixels == pixelVals[i]) {
                resolutionFactor = factorVals[i];
                break;
            } else if (pixels < pixelVals[i]) {
                if (i == 0) {
                    resolutionFactor = factorVals[i];
                } else {
                    resolutionFactor = ((float) (pixels - pixelVals[i - 1]) / (pixelVals[i] - pixelVals[i - 1]))
                            * (factorVals[i] - factorVals[i - 1]) + factorVals[i - 1];
                }
                break;
            } else if (pixelVals[i] == -1) {
                resolutionFactor = factorVals[i - 1];
                break;
            }
        }
        return (int) Math.round(resolutionFactor * frameRateFactor) * 1000;
    }

    private static boolean isTelevisionDevice(Context context) {
        Boolean cached = sIsTelevisionDevice;
        if (cached != null) {
            return cached;
        }
        boolean isTv = false;
        PackageManager manager = context.getPackageManager();
        if (manager != null) {
            if (manager.hasSystemFeature(PackageManager.FEATURE_TELEVISION)) {
                isTv = true;
            } else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP_MR1
                    && manager.hasSystemFeature(PackageManager.FEATURE_LEANBACK)) {
                isTv = true;
            }
        }
        sIsTelevisionDevice = isTv;
        return isTv;
    }

    public static boolean getDefaultSmallMode(Context context) {
        if (isTelevisionDevice(context)) {
            return false;
        }
        return context.getResources().getConfiguration().smallestScreenWidthDp < 500;
    }

    public static int getDefaultBitrate(Context context) {
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(context);
        return getDefaultBitrate(prefs);
    }

    private static int getDefaultBitrate(@NonNull SharedPreferences prefs) {
        return getDefaultBitrate(
                prefs.getString(RESOLUTION_PREF_STRING, DEFAULT_RESOLUTION),
                prefs.getString(FPS_PREF_STRING, DEFAULT_FPS));
    }

    private static FormatOption getVideoFormatValue(@NonNull SharedPreferences prefs) {
        String str = prefs.getString(StreamPrefContract.KEY_VIDEO_FORMAT, "auto");
        if ("forceav1".equals(str)) return FormatOption.FORCE_AV1;
        if ("forceh265".equals(str)) return FormatOption.FORCE_HEVC;
        if ("neverh265".equals(str)) return FormatOption.FORCE_H264;
        return FormatOption.AUTO;
    }

    private static ScaleMode getVideoScaleMode(@NonNull SharedPreferences prefs) {
        String str = prefs.getString(StreamPrefContract.KEY_VIDEO_SCALE_MODE, "fit");
        if ("fill".equals(str)) return ScaleMode.FILL;
        if ("stretch".equals(str)) return ScaleMode.STRETCH;
        return ScaleMode.FIT;
    }

    public static String getSelectedFramePacingName(Context context) {
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(context);
        return framePacingChoice(prefs);
    }

    static String framePacingChoice(SharedPreferences prefs) {
        String saved = prefs.getString(StreamPrefContract.KEY_FRAME_PACING, "latency");
        if ("balanced".equals(saved) || "cap-fps".equals(saved) || "smoothness".equals(saved)) return saved;
        return "latency";
    }

    public static boolean getPreferLowerDelays(Context context) {
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(context);
        return getPreferLowerDelays(prefs);
    }

    private static boolean getPreferLowerDelays(@NonNull SharedPreferences prefs) {
        return prefs.getBoolean(StreamPrefContract.KEY_LOW_LATENCY_FRAME_BALANCE, false);
    }

    private static int getFramePacingValue(@NonNull SharedPreferences prefs) {
        String str = framePacingChoice(prefs);
        if ("balanced".equals(str)) return FRAME_PACING_BALANCED;
        if ("cap-fps".equals(str)) return FRAME_PACING_CAP_FPS;
        if ("smoothness".equals(str)) return FRAME_PACING_MAX_SMOOTHNESS;
        return FRAME_PACING_MIN_LATENCY;
    }

    private static AnalogStickForScrolling getAnalogStickForScrollingValue(@NonNull SharedPreferences prefs) {
        String str = prefs.getString(StreamPrefContract.KEY_ANALOG_SCROLLING, "right");
        if ("right".equals(str)) return AnalogStickForScrolling.RIGHT;
        if ("left".equals(str)) return AnalogStickForScrolling.LEFT;
        return AnalogStickForScrolling.NONE;
    }

    public static void resetStreamingSettings(Context context) {
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(context);
        prefs.edit()
                .remove(BITRATE_PREF_STRING)
                .remove(StreamPrefContract.LEGACY_KEY_BITRATE)
                .remove(StreamPrefContract.LEGACY_KEY_METERED_BITRATE)
                .remove(StreamPrefContract.KEY_P2P_RESOLUTION)
                .remove(StreamPrefContract.KEY_P2P_FPS)
                .remove(StreamPrefContract.KEY_P2P_BITRATE_KBPS)
                .remove(StreamPrefContract.KEY_RELAY_RESOLUTION)
                .remove(StreamPrefContract.KEY_RELAY_FPS)
                .remove(StreamPrefContract.KEY_RELAY_BITRATE_KBPS)
                .remove(StreamPrefContract.LEGACY_KEY_RES_FPS)
                .remove(RESOLUTION_PREF_STRING)
                .remove(FPS_PREF_STRING)
                .remove(StreamPrefContract.KEY_VIDEO_FORMAT)
                .remove(StreamPrefContract.KEY_ENABLE_HDR)
                .remove(UNLOCK_FPS_STRING)
                .remove(StreamPrefContract.KEY_FULL_RANGE)
                .apply();
        invalidateCache();
    }

    public static boolean isShieldAtvFirmwareWithBrokenHdr() {
        return Build.MANUFACTURER.equalsIgnoreCase("NVIDIA")
                && Build.FINGERPRINT.contains("PPR1.180610.011/4079208_2235.1395");
    }

    private static void ensureBasePrefsRegisteredAndMigrated(@NonNull Context context, @NonNull SharedPreferences basePrefs) {
        if (sRegisteredBasePrefs != basePrefs) {
            synchronized (CACHE_LOCK) {
                if (sRegisteredBasePrefs != basePrefs) {
                    if (sRegisteredBasePrefs != null) {
                        try {
                            sRegisteredBasePrefs.unregisterOnSharedPreferenceChangeListener(BASE_PREF_LISTENER);
                        } catch (Throwable ignored) {
                        }
                    }
                    sRegisteredBasePrefs = basePrefs;
                    sCachedDefault = null;
                    CACHE_REVISION.incrementAndGet();
                    LEGACY_MIGRATED.set(false);
                    basePrefs.registerOnSharedPreferenceChangeListener(BASE_PREF_LISTENER);
                }
            }
        }
        if (LEGACY_MIGRATED.compareAndSet(false, true)) {
            migrateBasePreferencesOnce(context, basePrefs);
        }
    }

    private static void migrateBasePreferencesOnce(@NonNull Context context, @NonNull SharedPreferences basePrefs) {
        SharedPreferences.Editor editor = null;

        if (basePrefs.contains(StreamPrefContract.LEGACY_KEY_METERED_BITRATE)) {
            editor = basePrefs.edit().remove(StreamPrefContract.LEGACY_KEY_METERED_BITRATE);
        }
        if (basePrefs.contains(StreamPrefContract.LEGACY_KEY_DISABLE_FRAME_DROP)) {
            boolean legacyNeverDrop = basePrefs.getBoolean(StreamPrefContract.LEGACY_KEY_DISABLE_FRAME_DROP, false);
            if (editor == null) editor = basePrefs.edit();
            editor.remove(StreamPrefContract.LEGACY_KEY_DISABLE_FRAME_DROP)
                    .putString(StreamPrefContract.KEY_FRAME_PACING, legacyNeverDrop ? "balanced" : "latency");
        }
        if (basePrefs.contains(StreamPrefContract.LEGACY_KEY_51_SURROUND)) {
            if (editor == null) editor = basePrefs.edit();
            if (basePrefs.getBoolean(StreamPrefContract.LEGACY_KEY_51_SURROUND, false)) {
                editor.putString(AUDIO_CONFIG_PREF_STRING, "51");
            }
            editor.remove(StreamPrefContract.LEGACY_KEY_51_SURROUND);
        }
        String legacyResFps = basePrefs.getString(StreamPrefContract.LEGACY_KEY_RES_FPS, null);
        if (legacyResFps != null) {
            if (editor == null) editor = basePrefs.edit();
            int w = 1280, h = 720, f = 60;
            if (legacyResFps.startsWith("360p")) { w = 640; h = 360; }
            else if (legacyResFps.startsWith("1080p")) { w = 1920; h = 1080; }
            else if (legacyResFps.startsWith("4K")) { w = 3840; h = 2160; }
            if (legacyResFps.endsWith("30")) f = 30;
            editor.remove(StreamPrefContract.LEGACY_KEY_RES_FPS)
                  .putString(RESOLUTION_PREF_STRING, getResolutionString(w, h))
                  .putString(FPS_PREF_STRING, Integer.toString(f));
        } else {
            String resStr = basePrefs.getString(RESOLUTION_PREF_STRING, DEFAULT_RESOLUTION);
            if (resStr != null && !resStr.contains("x") && !StreamPrefContract.FOLLOW_HOST.equals(resStr)) {
                if (editor == null) editor = basePrefs.edit();
                editor.putString(RESOLUTION_PREF_STRING, convertFromLegacyResolutionString(resStr));
            }
        }
        if (basePrefs.contains(StreamPrefContract.LEGACY_KEY_STRETCH_VIDEO)) {
            if (editor == null) editor = basePrefs.edit();
            boolean stretch = basePrefs.getBoolean(StreamPrefContract.LEGACY_KEY_STRETCH_VIDEO, false);
            editor.remove(StreamPrefContract.LEGACY_KEY_STRETCH_VIDEO)
                  .putString(StreamPrefContract.KEY_VIDEO_SCALE_MODE, stretch ? "stretch" : "fit");
        }
        if (basePrefs.contains(StreamPrefContract.LEGACY_KEY_ENFORCE_REFRESH)) {
            if (editor == null) editor = basePrefs.edit();
            boolean enforce = basePrefs.getBoolean(StreamPrefContract.LEGACY_KEY_ENFORCE_REFRESH, false);
            editor.remove(StreamPrefContract.LEGACY_KEY_ENFORCE_REFRESH)
                  .putBoolean(StreamPrefContract.KEY_ENFORCE_DISPLAY_MODE, enforce);
        }
        if (basePrefs.contains(StreamPrefContract.LEGACY_KEY_JOYCON_FIX)
                && !basePrefs.contains(StreamPrefContract.KEY_ENABLE_JOYCON_FIX)) {
            if (editor == null) editor = basePrefs.edit();
            boolean joycon = basePrefs.getBoolean(StreamPrefContract.LEGACY_KEY_JOYCON_FIX, false);
            editor.remove(StreamPrefContract.LEGACY_KEY_JOYCON_FIX)
                  .putBoolean(StreamPrefContract.KEY_ENABLE_JOYCON_FIX, joycon);
        }
        if (!basePrefs.contains(StreamPrefContract.KEY_SMALL_ICON_MODE)) {
            if (editor == null) editor = basePrefs.edit();
            editor.putBoolean(StreamPrefContract.KEY_SMALL_ICON_MODE, getDefaultSmallMode(context));
        }
        if (!basePrefs.contains(StreamPrefContract.KEY_GAMEPAD_MOTION_SENSORS)
                && Build.VERSION.SDK_INT == Build.VERSION_CODES.S) {
            if (editor == null) editor = basePrefs.edit();
            editor.putBoolean(StreamPrefContract.KEY_GAMEPAD_MOTION_SENSORS, false);
        }
        if (editor != null) {
            editor.apply();
        }
    }

    /**
     * Lock-free versioned snapshot reader for read-only 120/144Hz callers (zero copy allocation).
     */
    @NonNull
    public static PreferenceConfiguration readCached(@NonNull Context context) {
        SharedPreferences basePrefs = PreferenceManager.getDefaultSharedPreferences(context);
        ensureBasePrefsRegisteredAndMigrated(context, basePrefs);
        int swDp = context.getResources().getConfiguration().smallestScreenWidthDp;
        long rev = CACHE_REVISION.get();
        CachedSnapshot cached = sCachedDefault;
        if (cached != null && cached.revision == rev
                && cached.basePrefs == basePrefs && cached.smallestScreenWidthDp == swDp) {
            return cached.config;
        }
        synchronized (CACHE_LOCK) {
            rev = CACHE_REVISION.get();
            cached = sCachedDefault;
            if (cached != null && cached.revision == rev
                    && cached.basePrefs == basePrefs && cached.smallestScreenWidthDp == swDp) {
                return cached.config;
            }
            PreferenceConfiguration parsed = parseFromPreferences(context, basePrefs);
            sCachedDefault = new CachedSnapshot(rev, basePrefs, swDp, parsed);
            return parsed;
        }
    }

    public static PreferenceConfiguration readPreferences(Context context) {
        return readPreferences(context, null);
    }

    public static PreferenceConfiguration readPreferences(Context context, @Nullable SharedPreferences explicitPrefs) {
        if (explicitPrefs != null) {
            return parseFromPreferences(context, explicitPrefs);
        }
        String device = com.limelight.profiles.DeviceStreamSettings.deviceId(context);
        if (device != null) return com.limelight.profiles.DeviceStreamSettings.read(context, device);
        return readCached(context).copy();
    }

    @NonNull
    private static PreferenceConfiguration parseFromPreferences(@NonNull Context context, @NonNull SharedPreferences prefs) {
        PreferenceConfiguration config = new PreferenceConfiguration();

        String resStr = prefs.getString(RESOLUTION_PREF_STRING, DEFAULT_RESOLUTION);
        config.followHostResolution = StreamPrefContract.FOLLOW_HOST.equals(resStr);
        config.followHostFrameRate = StreamPrefContract.FOLLOW_HOST.equals(prefs.getString(FPS_PREF_STRING, DEFAULT_FPS));
        if (resStr == null || !resStr.contains("x")) {
            resStr = convertFromLegacyResolutionString(resStr);
        }
        config.width = getWidthFromResolutionString(resStr);
        config.height = getHeightFromResolutionString(resStr);
        config.fps = parseFloatOrDefault(prefs.getString(FPS_PREF_STRING, DEFAULT_FPS), 60f);

        int legacyMbps = prefs.getInt(StreamPrefContract.LEGACY_KEY_BITRATE, 0);
        config.bitrate = prefs.getInt(BITRATE_PREF_STRING, legacyMbps * 1000);
        if (config.bitrate == 0) {
            config.bitrate = getDefaultBitrate(prefs);
        }
        config.routeProfile = StreamRouteProfile.read(prefs, config.bitrate);

        String audioConfig = prefs.getString(AUDIO_CONFIG_PREF_STRING, "2");
        if ("71".equals(audioConfig)) {
            config.audioConfiguration = MoonBridge.AUDIO_CONFIGURATION_71_SURROUND;
        } else if ("51".equals(audioConfig)) {
            config.audioConfiguration = MoonBridge.AUDIO_CONFIGURATION_51_SURROUND;
        } else {
            config.audioConfiguration = MoonBridge.AUDIO_CONFIGURATION_STEREO;
        }

        config.videoScaleMode = getVideoScaleMode(prefs);
        config.videoFormat = getVideoFormatValue(prefs);
        config.framePacing = getFramePacingValue(prefs);
        config.preferLowerDelays = getPreferLowerDelays(prefs);

        config.analogStickForScrolling = getAnalogStickForScrollingValue(prefs);
        config.deadzonePercentage = prefs.getInt(StreamPrefContract.KEY_DEADZONE, DEFAULT_DEADZONE);
        config.oscOpacity = prefs.getInt(StreamPrefContract.KEY_OSC_OPACITY, DEFAULT_OPACITY);
        config.language = prefs.getString(StreamPrefContract.KEY_LANGUAGE, DEFAULT_LANGUAGE);

        config.disableWarnings = prefs.getBoolean(StreamPrefContract.KEY_DISABLE_WARNINGS, false);
        config.enforceDisplayMode = prefs.getBoolean(StreamPrefContract.KEY_ENFORCE_DISPLAY_MODE, false);
        config.virtualDisplayAsSecondary = prefs.getBoolean(StreamPrefContract.KEY_VIRTUAL_DISPLAY_SECONDARY, false);
        String displayMode = prefs.getString(StreamPrefContract.KEY_HOST_DISPLAY_MODE, "virtual");
        config.useVirtualDisplay = config.virtualDisplayAsSecondary || "virtual".equals(displayMode);
        config.adjustPhysicalDisplay = !config.virtualDisplayAsSecondary && "physical".equals(displayMode);
        config.stretchToFit = config.videoScaleMode == ScaleMode.STRETCH || prefs.getBoolean(StreamPrefContract.KEY_STRETCH_COMPAT, false);
        if (config.stretchToFit) config.videoScaleMode = ScaleMode.STRETCH;
        config.enableUltraLowLatency = prefs.getBoolean(StreamPrefContract.KEY_ULTRA_LOW_LATENCY, false);
        config.forceTightThresholds = prefs.getBoolean(StreamPrefContract.KEY_FORCE_TIGHT_THRESHOLDS, false);
        config.enableSops = prefs.getBoolean(StreamPrefContract.KEY_ENABLE_SOPS, true);
        boolean legacyHostAudio = prefs.getBoolean(StreamPrefContract.KEY_HOST_AUDIO, false);
        config.audioOutputMode = prefs.contains(StreamPrefContract.KEY_AUDIO_OUTPUT_MODE)
                ? parseAudioOutputMode(prefs.getString(StreamPrefContract.KEY_AUDIO_OUTPUT_MODE, null), legacyHostAudio)
                : (legacyHostAudio ? 2 : 0);
        config.playHostAudio = config.audioOutputMode != 0;
        config.smallIconMode = prefs.getBoolean(StreamPrefContract.KEY_SMALL_ICON_MODE, getDefaultSmallMode(context));
        config.multiController = prefs.getBoolean(StreamPrefContract.KEY_MULTI_CONTROLLER, true);
        config.usbDriver = prefs.getBoolean(StreamPrefContract.KEY_USB_DRIVER, true);
        config.fullScreen = prefs.getBoolean(StreamPrefContract.KEY_FULL_SCREEN, true);

        config.renderMode = parseIntOrDefault(prefs.getString(StreamPrefContract.KEY_RENDER_MODE, "0"), 0);
        config.enableMultiTouchScreen = prefs.getBoolean(StreamPrefContract.KEY_DIRECT_TOUCH, true);
        config.showVirtualMouse = prefs.getBoolean(StreamPrefContract.KEY_VIRTUAL_MOUSE, false);
        config.disableTouchOnVirtualMouse = prefs.getBoolean(StreamPrefContract.KEY_VIRTUAL_MOUSE_DISABLE_TOUCH, false);
        config.swapVirtualButtons = prefs.getBoolean(StreamPrefContract.KEY_SWAP_VIRTUAL_BUTTONS, false);

        config.onscreenController = false;
        config.hideOSCWhenHasGamepad = prefs.getBoolean(StreamPrefContract.KEY_HIDE_OSC_WHEN_GAMEPAD, true);
        config.onlyL3R3 = prefs.getBoolean(StreamPrefContract.KEY_ONLY_L3_R3, false);
        config.showGuideButton = prefs.getBoolean(StreamPrefContract.KEY_SHOW_GUIDE_BUTTON, true);
        config.enableHdr = prefs.getBoolean(StreamPrefContract.KEY_ENABLE_HDR, false) && !isShieldAtvFirmwareWithBrokenHdr();
        config.enablePip = prefs.getBoolean(StreamPrefContract.KEY_ENABLE_PIP, false);
        config.enablePerfOverlay = prefs.getBoolean(StreamPrefContract.KEY_ENABLE_PERF_OVERLAY, false);
        config.enablePerfLogging = prefs.getBoolean(StreamPrefContract.KEY_ENABLE_PERF_LOGGING, false);
        config.enablePerfOverlayLite = prefs.getBoolean(StreamPrefContract.KEY_ENABLE_PERF_OVERLAY_LITE, true);
        config.enablePerfOverlayBottom = prefs.getBoolean(StreamPrefContract.KEY_ENABLE_PERF_OVERLAY_BOTTOM, true);
        config.bindAllUsb = prefs.getBoolean(StreamPrefContract.KEY_USB_BIND_ALL, false);
        config.mouseEmulation = prefs.getBoolean(StreamPrefContract.KEY_MOUSE_EMULATION, true);
        config.mouseNavButtons = prefs.getBoolean(StreamPrefContract.KEY_MOUSE_NAV_BUTTONS, false);
        config.unlockFps = prefs.getBoolean(UNLOCK_FPS_STRING, false);
        config.vibrateOsc = prefs.getBoolean(StreamPrefContract.KEY_VIBRATE_OSC, true);
        config.vibrateFallbackToDevice = prefs.getBoolean(StreamPrefContract.KEY_VIBRATE_FALLBACK, false);
        config.vibrateFallbackToDeviceStrength = prefs.getInt(StreamPrefContract.KEY_VIBRATE_FALLBACK_STRENGTH, 100);
        config.flipFaceButtons = prefs.getBoolean(StreamPrefContract.KEY_FLIP_FACE_BUTTONS, false);
        config.enableLatencyToast = prefs.getBoolean(StreamPrefContract.KEY_POST_STREAM_TOAST, false);
        config.enableBackMenu = prefs.getBoolean(StreamPrefContract.KEY_ENABLE_QUIT_DIALOG, true);
        config.enableFloatingButton = prefs.getBoolean(StreamPrefContract.KEY_ENABLE_FLOATING_BUTTON, true);
        config.keepStreamInBackground = prefs.getBoolean(CHECKBOX_KEEP_STREAM_IN_BACKGROUND, true);
        config.showOverlayZoomToggleButton = prefs.getBoolean(StreamPrefContract.KEY_SHOW_OVERLAY_ZOOM_BUTTON, false);
        config.autoOrientation = prefs.getBoolean(StreamPrefContract.KEY_AUTO_ORIENTATION, false);
        config.autoInvertVideoResolution = prefs.getBoolean(StreamPrefContract.KEY_AUTO_INVERT_VIDEO_RES, true);
        config.resolutionScaleFactor = prefs.getInt(StreamPrefContract.KEY_RESOLUTION_SCALE_FACTOR, 100);

        config.enableKeyboard = prefs.getBoolean(StreamPrefContract.KEY_ENABLE_KEYBOARD, false) ||
                prefs.getBoolean(StreamPrefContract.KEY_SHOW_OSC, false);
        config.onscreenController = config.enableKeyboard &&
                new com.limelight.binding.input.virtual_controller.keyboard.SpecialKeyLibrary(context).isGamepad();
        config.enableKeyboardVibrate = prefs.getBoolean(StreamPrefContract.KEY_VIBRATE_KEYBOARD, false);
        config.enableJoyConFix = prefs.contains(StreamPrefContract.KEY_ENABLE_JOYCON_FIX)
                ? prefs.getBoolean(StreamPrefContract.KEY_ENABLE_JOYCON_FIX, false)
                : prefs.getBoolean(StreamPrefContract.LEGACY_KEY_JOYCON_FIX, false);
        config.oscKeyboardOpacity = prefs.getInt(StreamPrefContract.KEY_KEYBOARD_OPACITY, DEFAULT_OPACITY);
        config.enableOnScreenStyleOfficial = prefs.getBoolean(StreamPrefContract.KEY_OSC_STYLE_OFFICIAL, false);
        config.enableNewAnalogStickOpacity = prefs.getInt(StreamPrefContract.KEY_FREE_ANALOG_STICK_OPACITY, 20);
        config.onscreenKeyboardHeight = prefs.getInt(StreamPrefContract.KEY_KEYBOARD_HEIGHT, 200);
        config.onscreenKeyboardAutoFitDisabled = prefs.getBoolean(StreamPrefContract.KEY_KEYBOARD_AUTOFIT_DISABLED, false);
        config.onscreenKeyboardWidth = prefs.getInt(StreamPrefContract.KEY_KEYBOARD_WIDTH, 1000);
        config.onscreenKeyboardAlignMode = prefs.getString(StreamPrefContract.KEY_KEYBOARD_ALIGN_MODE, "center");
        config.enableNewAnalogStick = prefs.getBoolean(StreamPrefContract.KEY_FREE_ANALOG_STICK, false);
        config.enableFullExDisplay = prefs.getBoolean(StreamPrefContract.KEY_FULL_EX_DISPLAY, false);
        config.alignDisplayTopCenter = prefs.getBoolean(StreamPrefContract.KEY_ALIGN_DISPLAY_TOP_CENTER, false);

        config.touchSensitivityX = prefs.getInt(StreamPrefContract.KEY_TOUCH_SENSITIVITY_X, 100);
        config.touchSensitivityY = prefs.getInt(StreamPrefContract.KEY_TOUCH_SENSITIVITY_Y, 100);
        config.touchSensitivityRotationAuto = prefs.getBoolean(StreamPrefContract.KEY_AUTO_TOUCH_SENSITIVITY, true);
        config.touchSensitivityGlobal = prefs.getBoolean(StreamPrefContract.KEY_GLOBAL_TOUCH_SENSITIVITY, false);
        config.enableTouchSensitivity = prefs.getBoolean(StreamPrefContract.KEY_ENABLE_TOUCH_SENSITIVITY, false);
        config.enableMouseLocalCursor = prefs.getBoolean(StreamPrefContract.KEY_MOUSE_LOCAL_CURSOR, false);
        config.enableMultiTouchGestures = prefs.getBoolean(StreamPrefContract.KEY_MULTI_TOUCH_GESTURES, false);
        config.enablePerfOverlayLiteDialog = prefs.getBoolean(StreamPrefContract.KEY_ENABLE_PERF_OVERLAY_DIALOG, false);
        config.disableDefaultExtraKeys = prefs.getBoolean(StreamPrefContract.KEY_CLEAR_DEFAULT_EXTRA_KEYS, false);
        config.enableDeviceRumble = prefs.getBoolean(StreamPrefContract.KEY_ENABLE_DEVICE_RUMBLE, false);
        config.enableCommitText = prefs.getBoolean(StreamPrefContract.KEY_ENABLE_COMMIT_TEXT, false);
        config.enableKeyboardSquare = prefs.getBoolean(StreamPrefContract.KEY_KEYBOARD_SQUARE, false);

        config.trackpadSensitivityX = prefs.getInt(StreamPrefContract.KEY_TRACKPAD_SENSITIVITY_X, 100);
        config.trackpadSensitivityY = prefs.getInt(StreamPrefContract.KEY_TRACKPAD_SENSITIVITY_Y, 100);
        config.trackpadDragDropVibration = prefs.getBoolean(StreamPrefContract.KEY_TRACKPAD_DRAG_VIBRATION, false);
        config.trackpadDragDropThreshold = prefs.getInt(StreamPrefContract.KEY_TRACKPAD_DRAG_THRESHOLD, 250);
        config.trackpadSwapAxis = prefs.getBoolean(StreamPrefContract.KEY_TRACKPAD_SWAP_AXIS, false);

        config.absoluteMouseMode = prefs.getBoolean(StreamPrefContract.KEY_ABSOLUTE_MOUSE_MODE, false);
        config.enableBatteryReport = prefs.getBoolean(StreamPrefContract.KEY_GAMEPAD_BATTERY_REPORT, true);
        config.forceQwerty = prefs.getBoolean(StreamPrefContract.KEY_FORCE_QWERTY, true);
        config.backAsMeta = prefs.getBoolean(StreamPrefContract.KEY_BACK_AS_META, false);
        config.rightAltAsMeta = prefs.getBoolean(StreamPrefContract.KEY_RIGHT_ALT_AS_META, false);
        config.ignoreSynthEvents = prefs.getBoolean(StreamPrefContract.KEY_IGNORE_SYNTH_EVENTS, false);
        config.backAsGuide = prefs.getBoolean(StreamPrefContract.KEY_BACK_AS_GUIDE, false);
        config.smartClipboardSync = prefs.getBoolean(StreamPrefContract.KEY_SMART_CLIPBOARD_SYNC, true);
        config.smartClipboardSyncToast = prefs.getBoolean(StreamPrefContract.KEY_SMART_CLIPBOARD_TOAST, true);
        config.hideClipboardContent = prefs.getBoolean(StreamPrefContract.KEY_HIDE_CLIPBOARD_CONTENT, true);
        config.stickyModifierKey = prefs.getBoolean(StreamPrefContract.KEY_STICKY_MODIFIER_KEY, true);
        config.enableAudioFx = prefs.getBoolean(StreamPrefContract.KEY_ENABLE_AUDIO_FX, false);
        config.reduceRefreshRate = prefs.getBoolean(StreamPrefContract.KEY_REDUCE_REFRESH_RATE, false);
        config.fullRange = prefs.getBoolean(StreamPrefContract.KEY_FULL_RANGE, false);
        config.gamepadTouchpadAsMouse = prefs.getBoolean(StreamPrefContract.KEY_GAMEPAD_TOUCHPAD_AS_MOUSE, false);
        boolean defaultMotion = Build.VERSION.SDK_INT != Build.VERSION_CODES.S;
        config.gamepadMotionSensors = prefs.getBoolean(StreamPrefContract.KEY_GAMEPAD_MOTION_SENSORS, defaultMotion);
        config.gamepadMotionSensorsFallbackToDevice = prefs.getBoolean(StreamPrefContract.KEY_GAMEPAD_MOTION_FALLBACK, false);
        config.forceMotionSensorsFallbackToDevice = prefs.getBoolean(StreamPrefContract.KEY_FORCE_DEVICE_MOTION, false);
        config.enableRumble = prefs.getBoolean(StreamPrefContract.KEY_ENABLE_RUMBLE, true);
        config.enableVspQuicTransport = prefs.getBoolean(StreamPrefContract.KEY_VSP_QUIC_TRANSPORT, true);
        config.experimentRequests = com.limelight.profiles.DeviceStreamSettings.experiments(context, prefs);
        config.enableVspLocalHwCursor = prefs.getBoolean(StreamPrefContract.KEY_VSP_LOCAL_HW_CURSOR, true);
        config.enableVspDuplexMic = prefs.getBoolean(StreamPrefContract.KEY_VSP_DUPLEX_MIC, false);
        config.enableHostPrivacyCurtain = prefs.getBoolean(StreamPrefContract.KEY_VSP_HOST_PRIVACY_CURTAIN, false);
        config.enableHostPrivacyScreen = prefs.getBoolean(StreamPrefContract.KEY_VSP_HOST_PRIVACY_SCREEN, false);

        config.customResolution = prefs.getString(CUSTOM_RESOLUTION_PREF_STRING, null);
        config.customRefreshRate = prefs.getString(CUSTOM_REFRESH_RATE_PREF_STRING, null);

        config.rememberZoomPan = prefs.getBoolean(StreamPrefContract.KEY_REMEMBER_ZOOM_PAN, false);
        config.zoomScale = prefs.getFloat(StreamPrefContract.KEY_ZOOM_SCALE, 1.0f);
        config.panOffsetX = prefs.getFloat(StreamPrefContract.KEY_PAN_OFFSET_X, 0.0f);
        config.panOffsetY = prefs.getFloat(StreamPrefContract.KEY_PAN_OFFSET_Y, 0.0f);

        config.parallax_depth = prefs.getInt(StreamPrefContract.KEY_PARALLAX_DEPTH, 50) / 100f;
        config.convergence_ratio = prefs.getInt(StreamPrefContract.KEY_CONVERGENCE_RATIO, 50) / 100f;
        config.balance_shift = prefs.getInt(StreamPrefContract.KEY_BALANCE_SHIFT, 50) / 100f;

        return config;
    }

    private static int parseIntOrDefault(@Nullable String raw, int fallback) {
        if (raw == null) return fallback;
        try {
            return Integer.parseInt(raw.trim());
        } catch (NumberFormatException e) {
            return fallback;
        }
    }

    private static float parseFloatOrDefault(@Nullable String raw, float fallback) {
        if (raw == null) return fallback;
        try {
            return Float.parseFloat(raw.trim());
        } catch (NumberFormatException e) {
            return fallback;
        }
    }
}
