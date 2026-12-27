package com.limelight.preferences;

import android.app.Activity;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.media.MediaCodecInfo;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.Vibrator;
import android.util.DisplayMetrics;
import android.util.Range;
import android.util.TypedValue;
import android.view.Display;
import android.view.DisplayCutout;
import android.view.LayoutInflater;
import android.view.View;
import android.view.ViewGroup;
import android.widget.TextView;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;
import androidx.appcompat.app.AppCompatActivity;
import androidx.fragment.app.DialogFragment;
import androidx.preference.CheckBoxPreference;
import androidx.preference.TwoStatePreference;
import androidx.preference.ListPreference;
import androidx.preference.Preference;
import androidx.preference.PreferenceCategory;
import androidx.preference.PreferenceFragmentCompat;
import androidx.preference.PreferenceScreen;
import androidx.recyclerview.widget.RecyclerView;

import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.binding.video.MediaCodecHelper;
import com.limelight.diagnostics.LogSubsystem;
import com.limelight.utils.Dialog;
import com.limelight.utils.PerformanceDataTracker;
import com.limelight.utils.UiHelper;

import java.util.Arrays;

public class StreamSettingsFragment extends PreferenceFragmentCompat {
    private static final int READ_REQUEST_CODE = 1001;
    private static final int READ_REQUEST_SPECIAL_CODE = 1002;

    private int nativeResolutionStartIndex = Integer.MAX_VALUE;
    private boolean nativeFramerateShown = false;
    @Nullable
    private String lastInjectedCustomResNormal = null;
    @Nullable
    private String lastInjectedCustomResFlipped = null;
    @Nullable
    private String lastInjectedCustomFps = null;

    @Nullable
    private PreferenceConfiguration prevPrefConfig;

    public StreamSettingsFragment() {
        // Required public no-arg constructor for Android FragmentManager state restoration
    }

    public StreamSettingsFragment(@Nullable PreferenceConfiguration prefCfg) {
        this.prevPrefConfig = prefCfg;
    }


    @Nullable
    public ListPreference findListPreferenceForCardSync(@NonNull String key) {
        return isAdded() ? findPreference(key) : null;
    }

    public void syncFromSharedPreferencesInPlace() {
        if (!isAdded()) {
            return;
        }
        SharedPreferences sp = getPrefs();
        if (sp == null) {
            return;
        }
        String[] listKeys = new String[]{
                StreamPrefContract.KEY_RESOLUTION,
                StreamPrefContract.KEY_FPS,
                StreamPrefContract.KEY_FRAME_PACING,
                StreamPrefContract.KEY_VIDEO_FORMAT,
                StreamPrefContract.KEY_HOST_DISPLAY_MODE,
                StreamPrefContract.KEY_AUDIO_CONFIG
        };
        for (String key : listKeys) {
            ListPreference lp = findPreference(key);
            if (lp != null) {
                String saved = StreamPrefContract.KEY_FRAME_PACING.equals(key)
                        ? PreferenceConfiguration.framePacingChoice(sp) : sp.getString(key, lp.getValue());
                if (saved != null && !saved.equals(lp.getValue())) {
                    lp.setValue(saved);
                }
            }
        }
        SeekBarPreference brPref = findPreference(StreamPrefContract.KEY_BITRATE_KBPS);
        if (brPref != null) {
            int savedKbps = sp.getInt(StreamPrefContract.KEY_BITRATE_KBPS, brPref.getProgress());
            if (brPref.getProgress() != savedKbps) {
                brPref.setProgress(savedKbps);
            }
        }
        String[] boolKeys = new String[]{
                StreamPrefContract.KEY_ENABLE_HDR,
                StreamPrefContract.KEY_STRETCH_COMPAT,
                StreamPrefContract.KEY_VIRTUAL_DISPLAY_SECONDARY,
                StreamPrefContract.KEY_VSP_DUPLEX_MIC,
                StreamPrefContract.KEY_ABSOLUTE_MOUSE_MODE,
                StreamPrefContract.KEY_MULTI_TOUCH_GESTURES,
                StreamPrefContract.KEY_MULTI_CONTROLLER,
                StreamPrefContract.KEY_ENABLE_PERF_OVERLAY,
                StreamPrefContract.KEY_KEEP_STREAM_IN_BACKGROUND,
                StreamPrefContract.KEY_VSP_QUIC_TRANSPORT
        };
        for (String key : boolKeys) {
            Preference p = findPreference(key);
            if (p instanceof TwoStatePreference) {
                TwoStatePreference tp = (TwoStatePreference) p;
                boolean saved = sp.getBoolean(key, tp.isChecked());
                if (tp.isChecked() != saved) {
                    tp.setChecked(saved);
                }
            }
        }
    }

    private DevicePreferenceStore deviceStore;

    protected SharedPreferences getPrefs() {
        return deviceStore == null ? getPreferenceManager().getSharedPreferences() : deviceStore.values;
    }

    private void setValue(String preferenceKey, String value) {
        ListPreference pref = findPreference(preferenceKey);
        if (pref != null) {
            pref.setValue(value);
        }
    }

    private void appendPreferenceEntry(ListPreference pref, String newEntryName, String newEntryValue) {
        CharSequence[] newEntries = Arrays.copyOf(pref.getEntries(), pref.getEntries().length + 1);
        CharSequence[] newValues = Arrays.copyOf(pref.getEntryValues(), pref.getEntryValues().length + 1);

        newEntries[newEntries.length - 1] = newEntryName;
        newValues[newValues.length - 1] = newEntryValue;

        pref.setEntries(newEntries);
        pref.setEntryValues(newValues);
    }

    private void addNativeResolutionEntry(int nativeWidth, int nativeHeight, boolean insetsRemoved, boolean portrait, boolean isCustom) {
        ListPreference pref = findPreference(PreferenceConfiguration.RESOLUTION_PREF_STRING);
        if (pref == null) {
            return;
        }

        StringBuilder nameBuilder = new StringBuilder(48);
        if (insetsRemoved) {
            nameBuilder.append(getResources().getString(R.string.resolution_prefix_native_fullscreen));
        } else {
            nameBuilder.append(isCustom
                    ? getResources().getString(R.string.resolution_prefix_custom)
                    : getResources().getString(R.string.resolution_prefix_native));
        }

        if (PreferenceConfiguration.isSquarishScreen(nativeWidth, nativeHeight)) {
            nameBuilder.append(' ')
                    .append(getResources().getString(portrait
                            ? R.string.resolution_prefix_native_portrait
                            : R.string.resolution_prefix_native_landscape));
        }

        String newValue = nativeWidth + "x" + nativeHeight;
        nameBuilder.append(" (").append(newValue).append(')');

        for (CharSequence value : pref.getEntryValues()) {
            if (newValue.equals(value.toString())) {
                return;
            }
        }

        if (pref.getEntryValues().length < nativeResolutionStartIndex) {
            nativeResolutionStartIndex = pref.getEntryValues().length;
        }
        appendPreferenceEntry(pref, nameBuilder.toString(), newValue);
        if (isCustom) {
            if (portrait) {
                lastInjectedCustomResFlipped = newValue;
            } else {
                lastInjectedCustomResNormal = newValue;
            }
        }
    }

    private void addNativeResolutionEntries(int nativeWidth, int nativeHeight, boolean insetsRemoved, boolean isCustom) {
        if (PreferenceConfiguration.isSquarishScreen(nativeWidth, nativeHeight)) {
            addNativeResolutionEntry(nativeHeight, nativeWidth, insetsRemoved, true, isCustom);
        }
        addNativeResolutionEntry(nativeWidth, nativeHeight, insetsRemoved, false, isCustom);
    }

    private void addNativeFrameRateEntry(float framerate, boolean isCustom) {
        if (!isCustom) {
            framerate = Math.round(framerate);
            if (framerate == 0) {
                return;
            }
        }

        ListPreference pref = findPreference(PreferenceConfiguration.FPS_PREF_STRING);
        if (pref == null) {
            return;
        }
        String fpsValue = isCustom ? formatFpsValue(framerate) : Integer.toString(Math.round(framerate));
        String fpsName = (isCustom
                ? getResources().getString(R.string.resolution_prefix_custom)
                : getResources().getString(R.string.resolution_prefix_native))
                + " (" + fpsValue + " " + getResources().getString(R.string.fps_suffix_fps) + ")";

        for (CharSequence value : pref.getEntryValues()) {
            if (fpsValue.equals(value.toString())) {
                if (!isCustom) {
                    nativeFramerateShown = false;
                }
                return;
            }
        }

        appendPreferenceEntry(pref, fpsName, fpsValue);
        if (isCustom) {
            lastInjectedCustomFps = fpsValue;
        } else {
            nativeFramerateShown = true;
        }
    }

    void upsertCustomResolutionEntries(int width, int height) {
        String newNormal = width + "x" + height;
        if (lastInjectedCustomResNormal != null && !lastInjectedCustomResNormal.equals(newNormal)) {
            removeValue(PreferenceConfiguration.RESOLUTION_PREF_STRING, lastInjectedCustomResNormal, () -> {});
            lastInjectedCustomResNormal = null;
        }
        if (lastInjectedCustomResFlipped != null) {
            removeValue(PreferenceConfiguration.RESOLUTION_PREF_STRING, lastInjectedCustomResFlipped, () -> {});
            lastInjectedCustomResFlipped = null;
        }
        addNativeResolutionEntries(width, height, false, true);
    }

    static String formatFpsValue(float fps) {
        return (fps == Math.rint(fps))
                ? Integer.toString(Math.round(fps))
                : String.format(java.util.Locale.US, "%.3f", fps)
                        .replaceAll("0+$", "")
                        .replaceAll("\\.$", "");
    }

    void upsertCustomFrameRateEntry(float refreshRate) {
        String nextFpsValue = formatFpsValue(refreshRate);
        if (lastInjectedCustomFps != null && !lastInjectedCustomFps.equals(nextFpsValue)) {
            removeValue(PreferenceConfiguration.FPS_PREF_STRING, lastInjectedCustomFps, () -> {});
            lastInjectedCustomFps = null;
        }
        addNativeFrameRateEntry(refreshRate, true);
    }

    private void removeValue(String preferenceKey, String value, Runnable onMatched) {
        ListPreference pref = findPreference(preferenceKey);
        if (pref == null) {
            return;
        }

        int matchingCount = 0;
        for (CharSequence seq : pref.getEntryValues()) {
            if (seq.toString().equalsIgnoreCase(value)) {
                matchingCount++;
            }
        }
        if (matchingCount == 0) {
            return;
        }

        CharSequence[] entries = new CharSequence[pref.getEntries().length - matchingCount];
        CharSequence[] entryValues = new CharSequence[pref.getEntryValues().length - matchingCount];
        int outIndex = 0;
        for (int i = 0; i < pref.getEntryValues().length; i++) {
            if (pref.getEntryValues()[i].toString().equalsIgnoreCase(value)) {
                continue;
            }
            entries[outIndex] = pref.getEntries()[i];
            entryValues[outIndex] = pref.getEntryValues()[i];
            outIndex++;
        }

        if (pref.getValue() != null && pref.getValue().equalsIgnoreCase(value)) {
            onMatched.run();
        }

        pref.setEntries(entries);
        pref.setEntryValues(entryValues);
    }

    private void resetBitrateToDefault(SharedPreferences prefs, String res, String fps) {
        if (deviceStore != null) return;
        if (res == null) {
            res = prefs.getString(PreferenceConfiguration.RESOLUTION_PREF_STRING, PreferenceConfiguration.DEFAULT_RESOLUTION);
        }
        if (fps == null) {
            fps = prefs.getString(PreferenceConfiguration.FPS_PREF_STRING, PreferenceConfiguration.DEFAULT_FPS);
        }

        int defaultBitrate = PreferenceConfiguration.getDefaultBitrate(res, fps);
        prefs.edit()
                .putInt(PreferenceConfiguration.BITRATE_PREF_STRING, defaultBitrate)
                .apply();
        SeekBarPreference bitrateSeekPref = findPreference(PreferenceConfiguration.BITRATE_PREF_STRING);
        if (bitrateSeekPref != null) {
            bitrateSeekPref.setProgress(defaultBitrate);
        }
    }

    @NonNull
    @Override
    public View onCreateView(@NonNull LayoutInflater inflater, ViewGroup container, Bundle savedInstanceState) {
        View view = super.onCreateView(inflater, container, savedInstanceState);
        UiHelper.applyStatusBarPadding(view);
        // AndroidX preference rows otherwise inherit device-specific type sizes
        // that differ from the quick settings directly above them.
        getListView().addOnChildAttachStateChangeListener(new RecyclerView.OnChildAttachStateChangeListener() {
            @Override public void onChildViewAttachedToWindow(@NonNull View row) {
                setRowSize(row.findViewById(android.R.id.title), R.dimen.stream_settings_option);
                setRowSize(row.findViewById(android.R.id.summary), R.dimen.stream_settings_summary);
            }
            @Override public void onChildViewDetachedFromWindow(@NonNull View row) {}
        });
        return view;
    }

    private static void setRowSize(@Nullable TextView text, int dimension) {
        if (text != null) text.setTextSize(TypedValue.COMPLEX_UNIT_PX, text.getResources().getDimension(dimension));
    }

    public View onCreateView(LayoutInflater inflater, ViewGroup container, Bundle savedInstanceState, boolean unused) {
        return super.onCreateView(inflater, container, savedInstanceState);
    }

    @Override
    public void onCreatePreferences(Bundle bundle, String s) {
        initializePreferences();
    }

    private static void safeRemovePref(@Nullable PreferenceCategory category, @Nullable Preference child) {
        if (category != null && child != null) {
            category.removePreference(child);
        }
    }

    public void initializePreferences() {
        String pc = com.limelight.profiles.DeviceStreamSettings.deviceId(requireActivity());
        if (pc != null) {
            deviceStore = new DevicePreferenceStore(requireActivity(), pc);
            getPreferenceManager().setPreferenceDataStore(deviceStore);
        } else if (getActivity() instanceof StreamSettings)
            com.limelight.profiles.DeviceStreamSettings.migrateGamepadOption(getPreferenceManager().getSharedPreferences());
        addPreferencesFromResource(R.xml.preferences);
        PreferenceScreen screen = getPreferenceScreen();

        AppCompatActivity activity = (AppCompatActivity) requireActivity();
        if (prevPrefConfig == null) {
            prevPrefConfig = PreferenceConfiguration.readPreferences(activity, getPrefs());
        }
        PackageManager pm = activity.getPackageManager();

        if (!pm.hasSystemFeature(PackageManager.FEATURE_TOUCHSCREEN)) {
            PreferenceCategory category = findPreference("category_onscreen_controls");
            if (category != null) {
                screen.removePreference(category);
            }
            category = findPreference("category_special_key_layout");
            if (category != null) {
                screen.removePreference(category);
            }
        }

        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O || pm.hasSystemFeature("com.nvidia.feature.shield")) {
            safeRemovePref(findPreference("category_input_settings"), findPreference(StreamPrefContract.KEY_ABSOLUTE_MOUSE_MODE));
        }

        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S) {
            safeRemovePref(findPreference("category_gamepad_settings"), findPreference(StreamPrefContract.KEY_GAMEPAD_MOTION_SENSORS));
        }

        if (!pm.hasSystemFeature(PackageManager.FEATURE_SENSOR_ACCELEROMETER)
                && !pm.hasSystemFeature(PackageManager.FEATURE_SENSOR_GYROSCOPE)) {
            PreferenceCategory category = findPreference("category_gamepad_settings");
            safeRemovePref(category, findPreference(StreamPrefContract.KEY_FORCE_DEVICE_MOTION));
            safeRemovePref(category, findPreference(StreamPrefContract.KEY_GAMEPAD_MOTION_FALLBACK));
        }

        if (!pm.hasSystemFeature(PackageManager.FEATURE_USB_HOST)) {
            PreferenceCategory category = findPreference("category_gamepad_settings");
            safeRemovePref(category, findPreference(StreamPrefContract.KEY_USB_BIND_ALL));
            safeRemovePref(category, findPreference(StreamPrefContract.KEY_USB_DRIVER));
        }

        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O
                || !pm.hasSystemFeature("android.software.picture_in_picture")
                || pm.hasSystemFeature("com.amazon.software.fireos")) {
            safeRemovePref(findPreference("category_ui_settings"), findPreference(StreamPrefContract.KEY_ENABLE_PIP));
        }

        PreferenceCategory categoryGamepadSettings = findPreference("category_gamepad_settings");
        Vibrator vibrator = (Vibrator) activity.getSystemService(Context.VIBRATOR_SERVICE);
        if (vibrator == null || !vibrator.hasVibrator()) {
            safeRemovePref(categoryGamepadSettings, findPreference(StreamPrefContract.KEY_VIBRATE_FALLBACK));
            safeRemovePref(categoryGamepadSettings, findPreference(StreamPrefContract.KEY_VIBRATE_FALLBACK_STRENGTH));
            safeRemovePref(findPreference("category_onscreen_controls"), findPreference(StreamPrefContract.KEY_VIBRATE_OSC));
            safeRemovePref(findPreference("category_special_key_layout"), findPreference(StreamPrefContract.KEY_VIBRATE_KEYBOARD));
            safeRemovePref(categoryGamepadSettings, findPreference(StreamPrefContract.KEY_ENABLE_DEVICE_RUMBLE));
        } else if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O || !vibrator.hasAmplitudeControl()) {
            safeRemovePref(categoryGamepadSettings, findPreference(StreamPrefContract.KEY_VIBRATE_FALLBACK_STRENGTH));
        }

        String customResStr = prevPrefConfig.customResolution;
        if (customResStr != null && !customResStr.isEmpty()) {
            String[] resolutionSegments = customResStr.split("x");
            if (resolutionSegments.length == 2) {
                try {
                    addNativeResolutionEntries(
                            Integer.parseInt(resolutionSegments[0]),
                            Integer.parseInt(resolutionSegments[1]),
                            false,
                            true
                    );
                } catch (Exception e) {
                    LimeLog.warn(LogSubsystem.UI, "PREF_CUSTOM_RES_INVALID",
                            "Ignoring invalid saved custom resolution: " + customResStr, e);
                }
            }
        }

        String customRefreshRateStr = prevPrefConfig.customRefreshRate;
        if (customRefreshRateStr != null && !customRefreshRateStr.isEmpty()) {
            try {
                float customRefreshRateValue = Float.parseFloat(customRefreshRateStr);
                if (customRefreshRateValue > 0) {
                    addNativeFrameRateEntry(customRefreshRateValue, true);
                }
            } catch (NumberFormatException e) {
                LimeLog.warn(LogSubsystem.UI, "PREF_CUSTOM_FPS_INVALID",
                        "Removing invalid saved custom refresh rate: " + customRefreshRateStr, e);
                if (deviceStore == null) getPrefs().edit().remove(PreferenceConfiguration.CUSTOM_REFRESH_RATE_PREF_STRING).apply();
            }
        }

        Display display = activity.getWindowManager().getDefaultDisplay();
        float maxSupportedFps = display.getRefreshRate();

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            int maxSupportedResW = 0;
            boolean hasInsets = false;
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                DisplayCutout cutout = Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q
                        ? display.getCutout()
                        : StreamSettings.displayCutoutP;
                if (cutout != null) {
                    int widthInsets = cutout.getSafeInsetLeft() + cutout.getSafeInsetRight();
                    int heightInsets = cutout.getSafeInsetBottom() + cutout.getSafeInsetTop();
                    if (widthInsets != 0 || heightInsets != 0) {
                        DisplayMetrics metrics = new DisplayMetrics();
                        display.getRealMetrics(metrics);
                        int width = Math.max(metrics.widthPixels - widthInsets, metrics.heightPixels - heightInsets);
                        int height = Math.min(metrics.widthPixels - widthInsets, metrics.heightPixels - heightInsets);
                        addNativeResolutionEntries(width, height, false, false);
                        hasInsets = true;
                    }
                }
            }

            for (Display.Mode candidate : display.getSupportedModes()) {
                int width = Math.max(candidate.getPhysicalWidth(), candidate.getPhysicalHeight());
                int height = Math.min(candidate.getPhysicalWidth(), candidate.getPhysicalHeight());

                if (!pm.hasSystemFeature(PackageManager.FEATURE_TELEVISION) || (width > 3840 || height > 2160)) {
                    addNativeResolutionEntries(width, height, hasInsets, false);
                }

                if ((width >= 3840 || height >= 2160) && maxSupportedResW < 3840) {
                    maxSupportedResW = 3840;
                } else if ((width >= 2560 || height >= 1440) && maxSupportedResW < 2560) {
                    maxSupportedResW = 2560;
                } else if ((width >= 1920 || height >= 1080) && maxSupportedResW < 1920) {
                    maxSupportedResW = 1920;
                }

                if (candidate.getRefreshRate() > maxSupportedFps) {
                    maxSupportedFps = candidate.getRefreshRate();
                }
            }

            MediaCodecHelper.initialize(getContext(), GlPreferences.readPreferences(requireContext()).glRenderer);
            MediaCodecInfo avcDecoder = MediaCodecHelper.findProbableSafeDecoder("video/avc", -1);
            MediaCodecInfo hevcDecoder = MediaCodecHelper.findProbableSafeDecoder("video/hevc", -1);

            if (avcDecoder != null) {
                Range<Integer> avcWidthRange = avcDecoder.getCapabilitiesForType("video/avc").getVideoCapabilities().getSupportedWidths();
                LimeLog.info("AVC supported width range: " + avcWidthRange.getLower() + " - " + avcWidthRange.getUpper());
                if (avcWidthRange.contains(1280)) {
                    if (avcWidthRange.contains(3840) && maxSupportedResW < 3840) {
                        maxSupportedResW = 3840;
                    } else if (avcWidthRange.contains(1920) && maxSupportedResW < 1920) {
                        maxSupportedResW = 1920;
                    } else if (maxSupportedResW < 1280) {
                        maxSupportedResW = 1280;
                    }
                }
            }

            if (hevcDecoder != null) {
                Range<Integer> hevcWidthRange = hevcDecoder.getCapabilitiesForType("video/hevc").getVideoCapabilities().getSupportedWidths();
                LimeLog.info("HEVC supported width range: " + hevcWidthRange.getLower() + " - " + hevcWidthRange.getUpper());
                if (hevcWidthRange.contains(1280)) {
                    if (hevcWidthRange.contains(3840) && maxSupportedResW < 3840) {
                        maxSupportedResW = 3840;
                    } else if (hevcWidthRange.contains(1920) && maxSupportedResW < 1920) {
                        maxSupportedResW = 1920;
                    } else if (maxSupportedResW < 1280) {
                        maxSupportedResW = 1280;
                    }
                }
            }

            LimeLog.info("Maximum resolution slot: " + maxSupportedResW);
            if (maxSupportedResW != 0) {
                if (maxSupportedResW < 3840) {
                    removeEntryFromListAndSetValue(PreferenceConfiguration.RESOLUTION_PREF_STRING, PreferenceConfiguration.RES_4K, PreferenceConfiguration.RES_1440P);
                }
                if (maxSupportedResW < 2560) {
                    removeEntryFromListAndSetValue(PreferenceConfiguration.RESOLUTION_PREF_STRING, PreferenceConfiguration.RES_1440P, PreferenceConfiguration.RES_1080P);
                }
                if (maxSupportedResW < 1920) {
                    removeEntryFromListAndSetValue(PreferenceConfiguration.RESOLUTION_PREF_STRING, PreferenceConfiguration.RES_1080P, PreferenceConfiguration.RES_720P);
                }
            }
        } else {
            DisplayMetrics metrics = new DisplayMetrics();
            display.getRealMetrics(metrics);
            int width = Math.max(metrics.widthPixels, metrics.heightPixels);
            int height = Math.min(metrics.widthPixels, metrics.heightPixels);
            addNativeResolutionEntries(width, height, false, false);
        }

        if (!PreferenceConfiguration.readPreferences(activity, getPrefs()).unlockFps) {
            if (maxSupportedFps < 118) {
                removeEntryFromListAndSetValue(PreferenceConfiguration.FPS_PREF_STRING, "120", "90");
            }
            if (maxSupportedFps < 88) {
                removeEntryFromListAndSetValue(PreferenceConfiguration.FPS_PREF_STRING, "90", "60");
            }
        }
        addNativeFrameRateEntry(maxSupportedFps, false);
        for (String key : new String[]{StreamPrefContract.KEY_RESOLUTION, StreamPrefContract.KEY_FPS}) {
            ListPreference list = findPreference(key);
            if (list != null && list.findIndexOfValue(StreamPrefContract.FOLLOW_HOST) < 0) {
                appendPreferenceEntry(list, getString(R.string.live_follow_host), StreamPrefContract.FOLLOW_HOST);
            }
        }
        LocalDisplayOptions local = new LocalDisplayOptions(activity);
        markLocalOption(PreferenceConfiguration.RESOLUTION_PREF_STRING, local.landscape.toString(),
                local.label(activity, local.landscape.toString(), true));
        markLocalOption(PreferenceConfiguration.FPS_PREF_STRING, Integer.toString(local.fpsX100 / 100),
                local.label(activity, local.fpsX100 / 100 + " FPS", true));

        Preference unlockFpsPref = findPreference(PreferenceConfiguration.UNLOCK_FPS_STRING);
        if (unlockFpsPref != null) {
            unlockFpsPref.setOnPreferenceChangeListener((preference, newValue) -> {
                reloadSettings();
                return true;
            });
        }

        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.N) {
            LimeLog.info("Excluding HDR toggle based on OS");
            safeRemovePref(findPreference("category_video_settings"), findPreference(StreamPrefContract.KEY_ENABLE_HDR));
        } else {
            Display.HdrCapabilities hdrCaps = display.getHdrCapabilities();
            boolean foundHdr10 = false;
            if (hdrCaps != null) {
                for (int hdrType : hdrCaps.getSupportedHdrTypes()) {
                    if (hdrType == Display.HdrCapabilities.HDR_TYPE_HDR10) {
                        foundHdr10 = true;
                        break;
                    }
                }
            }

            if (!foundHdr10) {
                LimeLog.info("Excluding HDR toggle based on display capabilities");
                safeRemovePref(findPreference("category_video_settings"), findPreference(StreamPrefContract.KEY_ENABLE_HDR));
            } else if (PreferenceConfiguration.isShieldAtvFirmwareWithBrokenHdr()) {
                LimeLog.info("Disabling HDR toggle on old broken SHIELD TV firmware");
                PreferenceCategory category = findPreference("category_video_settings");
                if (category != null) {
                    CheckBoxPreference hdrPref = category.findPreference(StreamPrefContract.KEY_ENABLE_HDR);
                    if (hdrPref != null) {
                        hdrPref.setEnabled(false);
                        hdrPref.setChecked(false);
                        hdrPref.setSummary("Update the firmware on your NVIDIA SHIELD Android TV to enable HDR");
                    }
                }
            }
        }

        Preference resListPref = findPreference(PreferenceConfiguration.RESOLUTION_PREF_STRING);
        if (resListPref != null) {
            resListPref.setOnPreferenceChangeListener((preference, newValue) -> {
                SharedPreferences prefs = getPrefs();
                String valueStr = (String) newValue;
                CharSequence[] values = ((ListPreference) preference).getEntryValues();
                boolean isNativeRes = true;
                for (int i = 0; i < values.length; i++) {
                    if (valueStr.equals(values[i].toString()) && i < nativeResolutionStartIndex) {
                        isNativeRes = false;
                        break;
                    }
                }
                if (StreamPrefContract.FOLLOW_HOST.equals(valueStr)) return true;
                if (isNativeRes) {
                    Dialog.displayDialog(getActivity(),
                            getResources().getString(R.string.title_native_res_dialog),
                            getResources().getString(R.string.text_native_res_dialog),
                            false);
                }
                resetBitrateToDefault(prefs, valueStr, null);
                return true;
            });
        }

        Preference fpsListPref = findPreference(PreferenceConfiguration.FPS_PREF_STRING);
        if (fpsListPref != null) {
            fpsListPref.setOnPreferenceChangeListener((preference, newValue) -> {
                SharedPreferences prefs = getPrefs();
                String valueStr = (String) newValue;
                CharSequence[] values = ((ListPreference) preference).getEntryValues();
                if (StreamPrefContract.FOLLOW_HOST.equals(valueStr)) return true;
                if (nativeFramerateShown && values.length > 1
                        && values[values.length - 2].toString().equals(newValue.toString())) {
                    Dialog.displayDialog(getActivity(),
                            getResources().getString(R.string.title_native_fps_dialog),
                            getResources().getString(R.string.text_native_res_dialog),
                            false);
                }
                resetBitrateToDefault(prefs, null, valueStr);
                return true;
            });
        }

        Preference perfLoggingPref = findPreference(StreamPrefContract.KEY_ENABLE_PERF_LOGGING);
        if (perfLoggingPref != null) {
            perfLoggingPref.setOnPreferenceChangeListener((preference, newValue) -> {
                Boolean loggingEnabled = (Boolean) newValue;
                if (loggingEnabled != null && !loggingEnabled) {
                    new PerformanceDataTracker().clearLogs(preference.getContext());
                }
                return true;
            });
        }

        bindFileAndCustomActionPreferences();
        if (getActivity() instanceof StreamSettings) {
            UnifiedControllerSettings.hideDuplicates(this);
            sections = new StreamSettingsSections.Index(this);
            ((StreamSettings) getActivity()).onPreferencesInitialized();
        }
        if (deviceStore != null) deviceStore.ready = true;
    }

    StreamSettingsSections.Index sections;

    private void bindFileAndCustomActionPreferences() {
        StreamSettingsActionBinder.bindActions(
                this,
                this::upsertCustomResolutionEntries,
                this::upsertCustomFrameRateEntry);
    }

    private void markLocalOption(String key, String value, String label) {
        ListPreference pref = findPreference(key);
        if (pref == null) return;
        int index = pref.findIndexOfValue(value);
        if (index < 0) return;
        CharSequence[] entries = pref.getEntries().clone();
        entries[index] = label;
        pref.setEntries(entries);
    }

    private void removeEntryFromListAndSetValue(String resolutionPrefString, String entryToRemove, String nextDefault) {
        removeValue(resolutionPrefString, entryToRemove, () -> {
            SharedPreferences prefs = getPrefs();
            setValue(resolutionPrefString, nextDefault);
            resetBitrateToDefault(prefs, null, null);
        });
    }

    protected void reloadSettings() {
        final Handler h = new Handler(Looper.getMainLooper());
        h.postDelayed(() -> {
            Activity host = getActivity();
            if (host instanceof StreamSettings && !host.isFinishing()) {
                ((StreamSettings) host).reloadSettings();
            }
        }, 500);
    }

    @Override
    public void onActivityResult(int requestCode, int resultCode, @Nullable Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        if (resultCode != Activity.RESULT_OK || data == null || data.getData() == null) {
            return;
        }
        Activity act = getActivity();
        if (act != null) {
            StreamSettingsActionBinder.handleImportResult(this, requestCode, data.getData());
        }
    }

    @Override
    public void onDisplayPreferenceDialog(@NonNull Preference preference) {
        if (preference instanceof ConfirmDeleteOscPreference) {
            DialogFragment dialogFragment = ConfirmDeleteOscPreference.DialogFragmentCompat.newInstance(preference.getKey());
            dialogFragment.setTargetFragment(this, 0);
            dialogFragment.show(getParentFragmentManager(), null);
        } else if (preference instanceof ConfirmDeleteKeyboardPreference) {
            DialogFragment dialogFragment = ConfirmDeleteKeyboardPreference.DialogFragmentCompat.newInstance(preference.getKey());
            dialogFragment.setTargetFragment(this, 0);
            dialogFragment.show(getParentFragmentManager(), null);
        } else {
            super.onDisplayPreferenceDialog(preference);
        }
    }
}
