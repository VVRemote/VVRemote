package com.limelight.preferences;

import android.app.Activity;
import android.content.Intent;
import android.content.SharedPreferences;
import android.os.Build;
import android.view.Display;
import android.view.View;
import android.widget.AdapterView;
import android.widget.ArrayAdapter;
import android.widget.ImageView;
import android.widget.Spinner;
import android.widget.TextView;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;
import androidx.preference.ListPreference;
import androidx.preference.PreferenceManager;

import com.limelight.PcView;
import com.limelight.R;
import com.limelight.easytier.EasyTierSettingsActivity;
import com.limelight.profiles.ProfilesManager;
import com.limelight.profiles.DeviceStreamSettings;
import com.limelight.ui.sidebar.PillSwitchView;
import com.limelight.utils.VibeMotionHelper;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.Locale;

/**
 * Binds the Stitch {@code streamsettings/code.html} collapsible quick-settings cards
 * directly to {@link SharedPreferences} keys governed by {@link StreamPrefContract},
 * keeping them bi-directionally synchronized in-place with {@link StreamSettingsFragment}.
 */
public final class VibeStreamSettingsCardsHelper {

    public interface FragmentProvider {
        @Nullable
        StreamSettingsFragment get();
    }

    private final Activity activity;
    private final SharedPreferences prefs;
    private final FragmentProvider fragmentProvider;
    private final Runnable onQuickPrefMutated;
    private final SharedPreferences.OnSharedPreferenceChangeListener prefListener;
    private boolean syncingUi = false;
    private UnifiedControllerSettings extras;
    private RouteTierSettingsBar routeBar;
    private StreamSettingsSections sectionDrawers;

    public VibeStreamSettingsCardsHelper(
            @NonNull Activity activity,
            @NonNull FragmentProvider fragmentProvider,
            @NonNull Runnable onQuickPrefMutated
    ) {
        this.activity = activity;
        this.prefs = DeviceStreamSettings.effective(activity, DeviceStreamSettings.deviceId(activity));
        this.fragmentProvider = fragmentProvider;
        this.onQuickPrefMutated = onQuickPrefMutated;
        this.prefListener = (sharedPreferences, key) -> {
            if (!syncingUi && key != null) {
                this.activity.runOnUiThread(this::syncAllControlsFromPrefs);
            }
        };
    }

    public void attach() {
        routeBar = new RouteTierSettingsBar(activity, this::syncAllControlsFromPrefs);
        extras = new UnifiedControllerSettings(
                activity, fragmentProvider, this::selectedTier, this::syncAllControlsFromPrefs);
        wireCollapsibleSection(R.id.vibeSecPerfHeader, R.id.vibeSecPerfBody, R.id.vibeSecPerfChevron);
        wireLandscapeNavigationRail();
        wireCollapsibleSection(R.id.vibeSecVideoHeader, R.id.vibeSecVideoBody, R.id.vibeSecVideoChevron);
        wireCollapsibleSection(R.id.vibeSecAudioHeader, R.id.vibeSecAudioBody, R.id.vibeSecAudioChevron);
        wireCollapsibleSection(R.id.vibeSecInputHeader, R.id.vibeSecInputBody, R.id.vibeSecInputChevron);
        wireCollapsibleSection(R.id.vibeSecNetHeader, R.id.vibeSecNetBody, R.id.vibeSecNetChevron);
        wireCollapsibleSection(R.id.vibeSecUpdatesHeader, R.id.vibeSecUpdatesBody, R.id.vibeSecUpdatesChevron);
        sectionDrawers = new StreamSettingsSections(activity, fragmentProvider);
        sectionDrawers.attach();

        bindStringArraySpinner(
                R.id.vibeSpinResolution,
                StreamPrefContract.KEY_RESOLUTION,
                activity.getResources().getStringArray(R.array.resolution_names),
                activity.getResources().getStringArray(R.array.resolution_values),
                PreferenceConfiguration.DEFAULT_RESOLUTION
        );
        bindStringArraySpinner(
                R.id.vibeSpinFps,
                StreamPrefContract.KEY_FPS,
                activity.getResources().getStringArray(R.array.fps_names),
                activity.getResources().getStringArray(R.array.fps_values),
                PreferenceConfiguration.DEFAULT_FPS
        );
        bindBitrateSpinner();
        bindStringArraySpinner(
                R.id.vibeSpinPacing,
                StreamPrefContract.KEY_FRAME_PACING,
                activity.getResources().getStringArray(R.array.video_frame_pacing_names),
                activity.getResources().getStringArray(R.array.video_frame_pacing_values),
                "latency"
        );
        bindStringArraySpinner(
                R.id.vibeSpinCodec,
                StreamPrefContract.KEY_VIDEO_FORMAT,
                activity.getResources().getStringArray(R.array.video_format_names),
                activity.getResources().getStringArray(R.array.video_format_values),
                "auto"
        );
        bindStringArraySpinner(
                R.id.vibeSpinAudioCh,
                StreamPrefContract.KEY_AUDIO_CONFIG,
                activity.getResources().getStringArray(R.array.audio_config_names),
                activity.getResources().getStringArray(R.array.audio_config_values),
                "2"
        );

        applyHdrRowCapabilityVisibility();
        bindBooleanRow(R.id.vibeRowHdr, R.id.vibeSwitchHdr, StreamPrefContract.KEY_ENABLE_HDR, false);
        bindStringArraySpinner(R.id.vibeHostDisplayMode, StreamPrefContract.KEY_HOST_DISPLAY_MODE,
                activity.getResources().getStringArray(R.array.host_display_names),
                activity.getResources().getStringArray(R.array.host_display_values), "virtual");
        bindStringArraySpinner(R.id.vibeVideoFit, StreamPrefContract.KEY_VIDEO_SCALE_MODE,
                new String[]{activity.getString(R.string.settings_fit), activity.getString(R.string.settings_fill),
                        activity.getString(R.string.settings_stretch)},
                activity.getResources().getStringArray(R.array.video_scale_mode_values), "fit");
        bindBooleanRow(R.id.vibeRowSecondaryDisplay, R.id.vibeSwitchSecondaryDisplay,
                StreamPrefContract.KEY_VIRTUAL_DISPLAY_SECONDARY, false);
        bindBooleanRow(R.id.vibeRowMic, R.id.vibeSwitchMic, StreamPrefContract.KEY_VSP_DUPLEX_MIC, false);
        bindBooleanRow(R.id.vibeRowDirectTouch, R.id.vibeSwitchDirectTouch, StreamPrefContract.KEY_DIRECT_TOUCH, false);
        bindBooleanRow(R.id.vibeRowVirtualMouse, R.id.vibeSwitchVirtualMouse, StreamPrefContract.KEY_VIRTUAL_MOUSE, false);
        bindBooleanRow(R.id.vibeRowTouchGestures, R.id.vibeSwitchTouchGestures, StreamPrefContract.KEY_MULTI_TOUCH_GESTURES, false);
        bindBooleanRow(R.id.vibeRowGamepad, R.id.vibeSwitchGamepad, StreamPrefContract.KEY_MULTI_CONTROLLER, false);
        bindBooleanRow(R.id.vibeRowBgKeep, R.id.vibeSwitchBgKeep, StreamPrefContract.KEY_KEEP_STREAM_IN_BACKGROUND, false);
        bindBooleanRow(R.id.vibeRowQuic, R.id.vibeSwitchQuic, StreamPrefContract.KEY_VSP_QUIC_TRANSPORT, false);

        prefs.registerOnSharedPreferenceChangeListener(prefListener);
        syncAllControlsFromPrefs();
    }

    public void detach() {
        prefs.unregisterOnSharedPreferenceChangeListener(prefListener);
    }

    void syncDrawerLinks() {
        if (sectionDrawers != null) {
            sectionDrawers.refresh();
        }
    }

    private SharedPreferences activePrefs() {
        return prefs;
    }

    private void wireLandscapeNavigationRail() {
        if (DeviceStreamSettings.deviceId(activity) != null) return;
        View navDevices = activity.findViewById(R.id.vibeNavTabDevices);
        if (navDevices != null) {
            navDevices.setOnClickListener(v ->
                    VibeMotionHelper.switchTopLevelTab(activity, v, PcView.class));
        }
        View navMesh = activity.findViewById(R.id.vibeNavTabMesh);
        if (navMesh != null) {
            navMesh.setOnClickListener(v ->
                    VibeMotionHelper.switchTopLevelTab(activity, v, EasyTierSettingsActivity.class));
        }
        View navSettings = activity.findViewById(R.id.vibeNavTabSettings);
        if (navSettings != null) {
            navSettings.setOnClickListener(VibeMotionHelper::bounceMenuIcon);
        }
    }

    private void applyHdrRowCapabilityVisibility() {
        View hdrRow = activity.findViewById(R.id.vibeRowHdr);
        if (hdrRow == null) {
            return;
        }
        boolean foundHdr10 = false;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N && activity.getWindowManager() != null) {
            Display display = activity.getWindowManager().getDefaultDisplay();
            Display.HdrCapabilities hdrCaps = display != null ? display.getHdrCapabilities() : null;
            if (hdrCaps != null && hdrCaps.getSupportedHdrTypes() != null) {
                for (int hdrType : hdrCaps.getSupportedHdrTypes()) {
                    if (hdrType == Display.HdrCapabilities.HDR_TYPE_HDR10) {
                        foundHdr10 = true;
                        break;
                    }
                }
            }
        }
        hdrRow.setVisibility(foundHdr10 ? View.VISIBLE : View.GONE);
    }

    private void wireCollapsibleSection(int headerId, int bodyId, int chevronId) {
        View header = activity.findViewById(headerId);
        final View body = activity.findViewById(bodyId);
        final ImageView chevron = activity.findViewById(chevronId);
        if (header == null || body == null) {
            return;
        }
        VibeMotionHelper.prepareCollapsibleChevron(chevron, body.getVisibility() == View.VISIBLE);
        header.setOnClickListener(v -> VibeMotionHelper.toggleCollapsibleSection(v, body, chevron));
    }

    private void bindStringArraySpinner(
            int spinnerId,
            @NonNull final String prefKey,
            @NonNull final String[] baseNames,
            @NonNull final String[] baseValues,
            @NonNull final String fallbackVal
    ) {
        Spinner spinner = activity.findViewById(spinnerId);
        if (spinner == null) {
            return;
        }
        applySpinnerEntries(spinner, baseNames, baseValues);
        spinner.setOnItemSelectedListener(new AdapterView.OnItemSelectedListener() {
            @Override
            public void onItemSelected(AdapterView<?> parent, View view, int position, long id) {
                if (syncingUi || !spinner.isEnabled() || !(spinner.getTag() instanceof String[])) {
                    return;
                }
                String[] activeVals = (String[]) spinner.getTag();
                if (position < 0 || position >= activeVals.length) {
                    return;
                }
                SharedPreferences currentPrefs = activePrefs();
                String activeKey = resolveSpinnerPrefKey(spinnerId, prefKey);
                String activeFallback = resolveSpinnerFallback(spinnerId, fallbackVal);
                String current = currentPrefs.getString(activeKey, activeFallback);
                if (spinnerId == R.id.vibeVideoFit && currentPrefs.getBoolean(StreamPrefContract.KEY_STRETCH_COMPAT,false))
                    current = "stretch";
                if (spinnerId == R.id.vibeHostDisplayMode) {
                    TextView detail = activity.findViewById(R.id.vibeHostDisplayDetail);
                    detail.setText(activity.getResources().getStringArray(R.array.host_display_details)[position]);
                }
                if (!activeVals[position].equals(current)) {
                    syncingUi = true;
                    ProfilesManager.getInstance().writeScopedString(activity, activeKey, activeVals[position]);
                    if (spinnerId == R.id.vibeVideoFit)
                        ProfilesManager.getInstance().writeScopedBoolean(activity, StreamPrefContract.KEY_STRETCH_COMPAT,
                                "stretch".equals(activeVals[position]));
                    syncingUi = false;
                    syncSummaryBadges();
                    onQuickPrefMutated.run();
                }
            }

            @Override
            public void onNothingSelected(AdapterView<?> parent) {
            }
        });
    }

    private void applySpinnerEntries(@NonNull Spinner spinner, @NonNull String[] names, @NonNull String[] values) {
        if (spinner.getTag() instanceof String[] && Arrays.equals((String[]) spinner.getTag(), values)) {
            return;
        }
        ArrayAdapter<String> adapter = new ArrayAdapter<>(
                activity, R.layout.vibe_spinner_item, new ArrayList<>(Arrays.asList(names)));
        adapter.setDropDownViewResource(R.layout.vibe_spinner_dropdown_item);
        spinner.setTag(values);
        spinner.setAdapter(adapter);
    }

    private int selectedTier() {
        return routeBar != null ? routeBar.getSelectedTier() : StreamRouteProfile.TIER_LAN;
    }

    @NonNull
    private String resolveSpinnerPrefKey(int spinnerId, @NonNull String baseKey) {
        int tier = selectedTier();
        if (spinnerId == R.id.vibeSpinResolution) return StreamRouteProfile.resolutionKeyForTier(tier);
        if (spinnerId == R.id.vibeSpinFps) return StreamRouteProfile.fpsKeyForTier(tier);
        return baseKey;
    }

    @NonNull
    private String resolveSpinnerFallback(int spinnerId, @NonNull String baseFallback) {
        if ((spinnerId == R.id.vibeSpinResolution || spinnerId == R.id.vibeSpinFps)
                && selectedTier() != StreamRouteProfile.TIER_LAN) {
            return StreamPrefContract.FOLLOW_LAN;
        }
        return baseFallback;
    }

    private void bindBitrateSpinner() {
        Spinner spinner = activity.findViewById(R.id.vibeSpinBitrate);
        if (spinner == null) {
            return;
        }
        selectBitratePreset(currentRouteProfile());
        spinner.setOnItemSelectedListener(new AdapterView.OnItemSelectedListener() {
            @Override
            public void onItemSelected(AdapterView<?> parent, View view, int position, long id) {
                if (syncingUi || !(spinner.getTag() instanceof int[])) {
                    return;
                }
                int[] activePresets = (int[]) spinner.getTag();
                if (position < 0 || position >= activePresets.length) {
                    return;
                }
                int tier = selectedTier();
                int targetKbps = activePresets[position];
                StreamRouteProfile rp = currentRouteProfile();
                int currentStored = tier == StreamRouteProfile.TIER_LAN ? rp.lanBitrateKbps : rp.rawBitrateKbps(tier);
                if (currentStored != targetKbps) {
                    syncingUi = true;
                    ProfilesManager.getInstance().writeScopedInt(
                            activity, StreamRouteProfile.bitrateKeyForTier(tier), targetKbps);
                    syncingUi = false;
                    if (routeBar != null) routeBar.refresh(currentRouteProfile());
                    syncSummaryBadges();
                    onQuickPrefMutated.run();
                }
            }

            @Override
            public void onNothingSelected(AdapterView<?> parent) {
            }
        });
    }

    private void applyBitrateEntries(@NonNull Spinner spinner, @NonNull String[] labels, @NonNull int[] kbpsValues) {
        if (spinner.getTag() instanceof int[] && Arrays.equals((int[]) spinner.getTag(), kbpsValues)) {
            return;
        }
        ArrayAdapter<String> adapter = new ArrayAdapter<>(
                activity, R.layout.vibe_spinner_item, new ArrayList<>(Arrays.asList(labels)));
        adapter.setDropDownViewResource(R.layout.vibe_spinner_dropdown_item);
        spinner.setTag(kbpsValues);
        spinner.setAdapter(adapter);
    }

    private void bindBooleanRow(
            int rowId,
            int switchId,
            @NonNull final String prefKey,
            final boolean inverted
    ) {
        View row = activity.findViewById(rowId);
        final PillSwitchView sw = activity.findViewById(switchId);
        if (row == null || sw == null) {
            return;
        }
        row.setOnClickListener(v -> {
            if (!sw.isEnabled()) return;
            boolean nextUiState = !sw.isChecked();
            sw.setChecked(nextUiState, true);
            boolean storedVal = inverted ? !nextUiState : nextUiState;
            syncingUi = true;
            ProfilesManager.getInstance().writeScopedBoolean(activity, prefKey, storedVal);
            if (StreamPrefContract.KEY_VIRTUAL_DISPLAY_SECONDARY.equals(prefKey)) {
                activity.findViewById(R.id.vibeRowHostDisplayMode).setVisibility(storedVal ? View.GONE : View.VISIBLE);
            }
            syncingUi = false;
            syncSummaryBadges();
            onQuickPrefMutated.run();
        });
    }

    public void syncAllControlsFromPrefs() {
        syncingUi = true;
        try {
            SharedPreferences prefs = activePrefs();
            StreamRouteProfile rp = currentRouteProfile();
            int tier = selectedTier();
            if (routeBar != null) routeBar.refresh(rp);
            syncDynamicListSpinner(
                    R.id.vibeSpinResolution,
                    StreamPrefContract.KEY_RESOLUTION,
                    R.array.resolution_names,
                    R.array.resolution_values,
                    rp.rawResolutionChoice(tier),
                    tier == StreamRouteProfile.TIER_LAN ? null : formatLanResSummary(rp.lanResolution)
            );
            syncDynamicListSpinner(
                    R.id.vibeSpinFps,
                    StreamPrefContract.KEY_FPS,
                    R.array.fps_names,
                    R.array.fps_values,
                    rp.rawFpsChoice(tier),
                    tier == StreamRouteProfile.TIER_LAN ? null : formatLanFpsSummary(rp.lanFps)
            );
            selectBitratePreset(rp);
            selectSpinnerValue(R.id.vibeSpinPacing, PreferenceConfiguration.framePacingChoice(prefs));
            selectSpinnerValue(R.id.vibeSpinCodec, prefs.getString(StreamPrefContract.KEY_VIDEO_FORMAT, "auto"));
            selectSpinnerValue(R.id.vibeSpinAudioCh, prefs.getString(StreamPrefContract.KEY_AUDIO_CONFIG, "2"));

            setSwitch(R.id.vibeSwitchHdr, prefs.getBoolean(StreamPrefContract.KEY_ENABLE_HDR, false));
            boolean privacy = prefs.getBoolean(StreamPrefContract.KEY_VSP_HOST_PRIVACY_SCREEN, false);
            boolean secondary = !privacy && prefs.getBoolean(StreamPrefContract.KEY_VIRTUAL_DISPLAY_SECONDARY, false);
            View secondaryRow = activity.findViewById(R.id.vibeRowSecondaryDisplay);
            secondaryRow.setEnabled(!privacy);
            secondaryRow.setClickable(!privacy);
            secondaryRow.setAlpha(privacy ? 0.48f : 1f);
            activity.findViewById(R.id.vibeSwitchSecondaryDisplay).setEnabled(!privacy);
            setSwitch(R.id.vibeSwitchSecondaryDisplay, secondary);
            activity.findViewById(R.id.vibeRowHostDisplayMode).setVisibility(secondary ? View.GONE : View.VISIBLE);
            Spinner mode = activity.findViewById(R.id.vibeHostDisplayMode);
            mode.setEnabled(!privacy);
            selectSpinnerValue(R.id.vibeHostDisplayMode, privacy ? "virtual" :
                    prefs.getString(StreamPrefContract.KEY_HOST_DISPLAY_MODE, "virtual"));
            TextView detail = activity.findViewById(R.id.vibeHostDisplayDetail);
            if (privacy) detail.setText(R.string.summary_vsp_host_privacy_screen);
            else detail.setText(activity.getResources().getStringArray(R.array.host_display_details)[Math.max(0, mode.getSelectedItemPosition())]);
            Spinner fit = activity.findViewById(R.id.vibeVideoFit);
            String fitMode = prefs.getBoolean(StreamPrefContract.KEY_STRETCH_COMPAT, false) ? "stretch"
                    : prefs.getString(StreamPrefContract.KEY_VIDEO_SCALE_MODE, "fit");
            int fitIndex = "stretch".equals(fitMode) ? 2 : "fill".equals(fitMode) ? 1 : 0;
            if (fit.getSelectedItemPosition() != fitIndex) fit.setSelection(fitIndex, false);
            setSwitch(R.id.vibeSwitchMic, prefs.getBoolean(StreamPrefContract.KEY_VSP_DUPLEX_MIC, false));
            PreferenceConfiguration input = PreferenceConfiguration.readPreferences(activity, prefs);
            setSwitch(R.id.vibeSwitchDirectTouch, input.enableMultiTouchScreen);
            setSwitch(R.id.vibeSwitchVirtualMouse, input.showVirtualMouse);
            setSwitch(R.id.vibeSwitchTouchGestures, prefs.getBoolean(StreamPrefContract.KEY_MULTI_TOUCH_GESTURES, false));
            setSwitch(R.id.vibeSwitchGamepad, prefs.getBoolean(StreamPrefContract.KEY_MULTI_CONTROLLER, true));
            if (extras != null) extras.refresh(prefs);
            if (sectionDrawers != null) sectionDrawers.refresh();
            setSwitch(R.id.vibeSwitchBgKeep, prefs.getBoolean(StreamPrefContract.KEY_KEEP_STREAM_IN_BACKGROUND, true));
            setSwitch(R.id.vibeSwitchQuic, prefs.getBoolean(StreamPrefContract.KEY_VSP_QUIC_TRANSPORT, true));

            syncSummaryBadges();
        } finally {
            syncingUi = false;
        }
    }

    private void syncDynamicListSpinner(
            int spinnerId,
            @NonNull String prefKey,
            int baseNamesRes,
            int baseValuesRes,
            @Nullable String targetVal,
            @Nullable String followLanTargetDesc
    ) {
        Spinner spinner = activity.findViewById(spinnerId);
        if (spinner == null) {
            return;
        }
        String[] names = null;
        String[] values = null;
        StreamSettingsFragment frag = fragmentProvider.get();
        ListPreference lp = frag != null ? frag.findListPreferenceForCardSync(prefKey) : null;
        if (lp != null && lp.getEntries() != null && lp.getEntryValues() != null
                && lp.getEntries().length == lp.getEntryValues().length
                && lp.getEntries().length > 0) {
            CharSequence[] e = lp.getEntries();
            CharSequence[] v = lp.getEntryValues();
            names = new String[e.length];
            values = new String[v.length];
            for (int i = 0; i < e.length; i++) {
                names[i] = e[i].toString();
                values[i] = v[i].toString();
            }
        }
        if (names == null || values == null) {
            names = activity.getResources().getStringArray(baseNamesRes);
            values = activity.getResources().getStringArray(baseValuesRes);
        }
        LocalDisplayOptions display = new LocalDisplayOptions(activity);
        boolean isFps = StreamPrefContract.KEY_FPS.equals(prefKey);
        String localValue = isFps ? Integer.toString(display.fpsX100 / 100) : display.landscape.toString();
        String localLabel = display.label(activity, isFps ? localValue + " FPS" : localValue, true);
        int index = Arrays.asList(values).indexOf(localValue);
        if (index < 0) {
            index = values.length;
            names = Arrays.copyOf(names, index + 1);
            values = Arrays.copyOf(values, index + 1);
            values[index] = localValue;
        }
        names[index] = localLabel;
        if (!Arrays.asList(values).contains(StreamPrefContract.FOLLOW_HOST)) {
            values = Arrays.copyOf(values, values.length + 1);
            names = Arrays.copyOf(names, names.length + 1);
            values[values.length - 1] = StreamPrefContract.FOLLOW_HOST;
            names[names.length - 1] = activity.getString(R.string.live_follow_host);
        }
        if (followLanTargetDesc != null) {
            String[] extNames = new String[names.length + 1];
            String[] extVals = new String[values.length + 1];
            extNames[0] = activity.getString(R.string.route_follow_lan_fmt, followLanTargetDesc);
            extVals[0] = StreamPrefContract.FOLLOW_LAN;
            System.arraycopy(names, 0, extNames, 1, names.length);
            System.arraycopy(values, 0, extVals, 1, values.length);
            names = extNames;
            values = extVals;
        }
        if (targetVal != null && !targetVal.isEmpty() && !Arrays.asList(values).contains(targetVal)) {
            List<String> extNames = new ArrayList<>(Arrays.asList(names));
            List<String> extVals = new ArrayList<>(Arrays.asList(values));
            extNames.add(targetVal);
            extVals.add(targetVal);
            names = extNames.toArray(new String[0]);
            values = extVals.toArray(new String[0]);
        }
        applySpinnerEntries(spinner, names, values);
        selectSpinnerValue(spinnerId, targetVal);
    }

    private void selectSpinnerValue(int spinnerId, @Nullable String targetVal) {
        Spinner spinner = activity.findViewById(spinnerId);
        if (spinner == null || targetVal == null || !(spinner.getTag() instanceof String[])) {
            return;
        }
        String[] vals = (String[]) spinner.getTag();
        int idx = Arrays.asList(vals).indexOf(targetVal);
        if (idx >= 0 && spinner.getSelectedItemPosition() != idx) {
            spinner.setSelection(idx, false);
        }
    }

    private void selectBitratePreset(@NonNull StreamRouteProfile rp) {
        Spinner spinner = activity.findViewById(R.id.vibeSpinBitrate);
        if (spinner == null) {
            return;
        }
        int tier = selectedTier();
        int effKbps = rp.effectiveBitrateKbps(tier);
        int[] baseValues = StreamBitrate.choices(effKbps);
        int[] values;
        String[] labels;
        int selected;
        if (tier == StreamRouteProfile.TIER_LAN) {
            values = baseValues;
            labels = new String[values.length];
            for (int i = 0; i < values.length; i++) labels[i] = StreamBitrate.mbps(values[i]) + " Mbps";
            selected = Math.max(0, Arrays.binarySearch(values, StreamBitrate.clamp(effKbps)));
        } else {
            values = new int[baseValues.length + 1];
            labels = new String[baseValues.length + 1];
            values[0] = 0;
            labels[0] = activity.getString(R.string.route_follow_lan_bitrate_fmt, StreamBitrate.mbps(rp.lanBitrateKbps));
            for (int i = 0; i < baseValues.length; i++) {
                values[i + 1] = baseValues[i];
                labels[i + 1] = StreamBitrate.mbps(baseValues[i]) + " Mbps";
            }
            selected = rp.followsLanBitrate(tier)
                    ? 0
                    : Math.max(1, Arrays.binarySearch(baseValues, StreamBitrate.clamp(effKbps)) + 1);
        }
        applyBitrateEntries(spinner, labels, values);
        if (spinner.getSelectedItemPosition() != selected) spinner.setSelection(selected, false);
    }

    @NonNull
    private StreamRouteProfile currentRouteProfile() {
        return StreamRouteProfile.read(activePrefs(), resolveEffectiveBitrateKbps());
    }

    @NonNull
    private String formatLanResSummary(@NonNull String lanRes) {
        return StreamPrefContract.FOLLOW_HOST.equals(lanRes)
                ? activity.getString(R.string.live_follow_host) : lanRes;
    }

    @NonNull
    private String formatLanFpsSummary(@NonNull String lanFps) {
        if (StreamPrefContract.FOLLOW_HOST.equals(lanFps)) {
            return activity.getString(R.string.live_follow_host);
        }
        String clean = lanFps.endsWith(".0") ? lanFps.substring(0, lanFps.length() - 2) : lanFps;
        return clean + " FPS";
    }

    private void setSwitch(int switchId, boolean checked) {
        PillSwitchView sw = activity.findViewById(switchId);
        if (sw != null) {
            sw.setChecked(checked, false);
        }
    }

    private int resolveEffectiveBitrateKbps() {
        SharedPreferences prefs = activePrefs();
        String res = prefs.getString(StreamPrefContract.KEY_RESOLUTION, PreferenceConfiguration.DEFAULT_RESOLUTION);
        String fps = prefs.getString(StreamPrefContract.KEY_FPS, PreferenceConfiguration.DEFAULT_FPS);
        int raw = prefs.getInt(StreamPrefContract.KEY_BITRATE_KBPS, 0);
        return raw > 0 ? raw : PreferenceConfiguration.getDefaultBitrate(res, fps);
    }

    private void syncSummaryBadges() {
        SharedPreferences prefs = activePrefs();
        TextView videoSum = activity.findViewById(R.id.vibeSecVideoSummary);
        if (videoSum != null) {
            StreamRouteProfile rp = currentRouteProfile();
            int tier = selectedTier();
            String rate = formatLanFpsSummary(rp.effectiveFpsChoice(tier));
            String brPart = StreamBitrate.mbps(rp.effectiveBitrateKbps(tier)) + "M";
            videoSum.setText(String.format(Locale.US, "%s · %s", rate, brPart));
        }

        TextView audioSum = activity.findViewById(R.id.vibeSecAudioSummary);
        if (audioSum != null) {
            String ch = prefs.getString(StreamPrefContract.KEY_AUDIO_CONFIG, "2");
            String chLabel = "71".equals(ch) ? "7.1" : ("51".equals(ch) ? "5.1" : "2.0");
            boolean micOn = prefs.getBoolean(StreamPrefContract.KEY_VSP_DUPLEX_MIC, false);
            audioSum.setText(activity.getString(
                    R.string.vibe_settings_audio_badge_format,
                    chLabel,
                    activity.getString(micOn ? R.string.vibe_state_on : R.string.vibe_state_off)
            ));
        }

        TextView inputSum = activity.findViewById(R.id.vibeSecInputSummary);
        if (inputSum != null) {
            int enabledCount = 0;
            PreferenceConfiguration input = PreferenceConfiguration.readPreferences(activity, prefs);
            if (input.enableMultiTouchScreen) enabledCount++;
            if (input.showVirtualMouse) enabledCount++;
            if (prefs.getBoolean(StreamPrefContract.KEY_MULTI_TOUCH_GESTURES, false)) enabledCount++;
            if (prefs.getBoolean(StreamPrefContract.KEY_MULTI_CONTROLLER, true)) enabledCount++;
            inputSum.setText(activity.getString(R.string.vibe_settings_enabled_count_format, enabledCount));
        }

        final TextView netSum = activity.findViewById(R.id.vibeSecNetSummary);
        if (netSum != null) {
            int count = (prefs.getBoolean(StreamPrefContract.KEY_KEEP_STREAM_IN_BACKGROUND, true) ? 1 : 0)
                    + (prefs.getBoolean(StreamPrefContract.KEY_VSP_QUIC_TRANSPORT, true) ? 1 : 0);
            netSum.setText(activity.getString(R.string.vibe_settings_enabled_count_format, count));
        }
    }
}
