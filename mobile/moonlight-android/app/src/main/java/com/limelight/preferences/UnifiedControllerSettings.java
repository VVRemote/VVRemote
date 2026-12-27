package com.limelight.preferences;

import android.app.Activity;
import android.content.SharedPreferences;
import android.graphics.Typeface;
import android.view.Gravity;
import android.view.LayoutInflater;
import android.view.View;
import android.widget.LinearLayout;
import android.widget.TextView;

import androidx.core.content.ContextCompat;
import androidx.preference.Preference;
import androidx.preference.PreferenceGroup;

import com.limelight.BuildConfig;
import com.limelight.R;
import com.limelight.diagnostics.DiagnosticDialogHelper;
import com.limelight.profiles.ProfilesManager;
import com.limelight.profiles.DeviceStreamSettings;
import com.limelight.ui.sidebar.PillSwitchView;
import com.limelight.update.AppUpdateChecker;
import com.limelight.update.AppUpdatePromptHelper;
import com.limelight.utils.HelpLauncher;
import com.limelight.utils.PerformanceDataTracker;

import java.util.ArrayList;
import java.util.List;
import java.util.function.IntSupplier;

import static com.limelight.preferences.StreamPrefContract.*;

/** The main cards own frequently used controls. Keep the original preference
 * objects for device filtering, custom list entries, dependencies and imports. */
final class UnifiedControllerSettings {
    static final String[] HOME_KEYS = {
            KEY_RESOLUTION, KEY_FPS, KEY_BITRATE_KBPS, KEY_FRAME_PACING, KEY_VIDEO_FORMAT, KEY_ENABLE_HDR,
            KEY_HOST_DISPLAY_MODE, KEY_VIRTUAL_DISPLAY_SECONDARY, KEY_STRETCH_COMPAT,
            KEY_AUDIO_CONFIG, KEY_VSP_DUPLEX_MIC, KEY_MULTI_CONTROLLER, KEY_DIRECT_TOUCH, KEY_VIRTUAL_MOUSE,
            KEY_MULTI_TOUCH_GESTURES, KEY_KEEP_STREAM_IN_BACKGROUND, KEY_VSP_QUIC_TRANSPORT,
            KEY_ENABLE_PERF_OVERLAY, KEY_ENABLE_PERF_OVERLAY_LITE, KEY_ENABLE_PERF_OVERLAY_DIALOG,
            KEY_ENABLE_PERF_OVERLAY_BOTTOM, KEY_ENABLE_PERF_LOGGING, KEY_SHARE_PERF_LOGS,
            KEY_SMART_CLIPBOARD_SYNC, KEY_SMART_CLIPBOARD_TOAST, KEY_HIDE_CLIPBOARD_CONTENT,
            KEY_MOUSE_LOCAL_CURSOR, KEY_VSP_LOCAL_HW_CURSOR,
            KEY_VIDEO_SCALE_MODE, KEY_CUSTOM_RESOLUTION, KEY_CUSTOM_REFRESH_RATE,
            KEY_HOST_AUDIO, KEY_AUDIO_OUTPUT_MODE, KEY_ENABLE_AUDIO_FX,
            KEY_VSP_HOST_PRIVACY_SCREEN, KEY_VSP_HOST_PRIVACY_CURTAIN,
            KEY_SWAP_VIRTUAL_BUTTONS, KEY_IMPORT_SPECIAL_BUTTON_FILE, KEY_VIBRATE_OSC, KEY_VIBRATE_KEYBOARD
    };

    static void hideDuplicates(StreamSettingsFragment fragment) {
        for (String key : HOME_KEYS) {
            Preference pref = fragment.findPreference(key);
            if (pref != null) pref.setVisible(false);
        }
        // AndroidX counts hidden rows while collapsing some nested categories.
        // Show the first remaining advanced setting and suppress empty headings.
        boolean local = DeviceStreamSettings.deviceId(fragment.requireActivity()) != null;
        PreferenceGroup screen = fragment.getPreferenceScreen();
        for (int i = 0; i < screen.getPreferenceCount(); i++) {
            Preference child = screen.getPreference(i);
            if (!(child instanceof PreferenceGroup)) continue;
            PreferenceGroup category = (PreferenceGroup) child;
            boolean visible = false;
            for (int n = 0; n < category.getPreferenceCount(); ++n) {
                Preference pref = category.getPreference(n);
                String key = pref.getKey();
                if (!StreamSettingsSections.Index.isAllowedKey(key, local)
                        || (local && !DeviceStreamSettings.isLocalKey(key))) {
                    pref.setVisible(false);
                }
                visible |= pref.isVisible();
            }
            if (!visible) category.setVisible(false);
        }
    }

    private final Activity activity;
    private final VibeStreamSettingsCardsHelper.FragmentProvider provider;
    private final Runnable refreshAll;
    private final List<Runnable> updates = new ArrayList<>();
    private SharedPreferences prefs;

    UnifiedControllerSettings(Activity activity, VibeStreamSettingsCardsHelper.FragmentProvider provider,
                              IntSupplier tierSupplier, Runnable refreshAll) {
        this.activity = activity;
        this.provider = provider;
        this.refreshAll = refreshAll;
        LinearLayout clip = activity.findViewById(R.id.vibeClipboardCard);
        toggle(clip, R.id.vibeRowAutoClipboard, R.id.vibeSwitchAutoClipboard, R.string.clip_auto,
                R.string.clip_auto_detail, KEY_SMART_CLIPBOARD_SYNC, true);
        toggle(clip, R.id.vibeRowClipNotify, R.id.vibeSwitchClipNotify, R.string.clip_notify,
                0, KEY_SMART_CLIPBOARD_TOAST, true);
        toggle(clip, R.id.vibeRowClipSensitive, R.id.vibeSwitchClipSensitive, R.string.clip_sensitive,
                R.string.clip_sensitive_hint, KEY_HIDE_CLIPBOARD_CONTENT, true);
        toggle(activity.findViewById(R.id.vibeCursorSlot), R.id.vibeRowCursor, R.id.vibeSwitchCursor,
                R.string.controller_cursor_title, R.string.controller_cursor_summary, KEY_VSP_LOCAL_HW_CURSOR, true);

        LinearLayout video = activity.findViewById(R.id.vibeSecVideoBody);
        toggle(video, R.id.vibeHostPrivacyScreen, R.id.vibeSwitchHostPrivacyScreen, R.string.title_vsp_host_privacy_screen,
                R.string.summary_vsp_host_privacy_screen, KEY_VSP_HOST_PRIVACY_SCREEN, false);
        toggle(video, R.id.vibeHostCurtain, R.id.vibeSwitchHostCurtain, R.string.title_vsp_host_privacy_curtain,
                R.string.summary_vsp_host_privacy_curtain, KEY_VSP_HOST_PRIVACY_CURTAIN, false);
        LinearLayout audio = activity.findViewById(R.id.vibeSecAudioBody);
        audioOutputSelector(audio);
        toggle(audio, R.id.vibeEffectiveAudio, R.id.vibeSwitchEffectiveAudio, R.string.title_checkbox_enable_audiofx,
                R.string.summary_checkbox_enable_audiofx, KEY_ENABLE_AUDIO_FX, false);
        toggle(activity.findViewById(R.id.vibeCursorSlot), R.id.vibeSwapVirtual,
                R.id.vibeSwitchSwapVirtual, R.string.settings_swap_mouse, 0, KEY_SWAP_VIRTUAL_BUTTONS, false);
        android.os.Vibrator motor = (android.os.Vibrator)activity.getSystemService(android.content.Context.VIBRATOR_SERVICE);
        if (motor != null && motor.hasVibrator()) action(activity.findViewById(R.id.vibeSecInputBody),
                R.id.vibeKeysVibration, R.string.settings_keys_vibration, this::vibration);
        StreamValueEditor.attach(activity, R.id.vibeSpinResolution, R.id.vibeEditResolution,
                true, provider, tierSupplier, refreshAll);
        StreamValueEditor.attach(activity, R.id.vibeSpinFps, R.id.vibeEditFps,
                false, provider, tierSupplier, refreshAll);

        LinearLayout perf = activity.findViewById(R.id.vibeSecPerfBody);
        toggle(perf, R.id.vibeRowPerf, R.id.vibeSwitchPerf, R.string.perf_master,
                R.string.vibe_settings_perf_sub, KEY_ENABLE_PERF_OVERLAY, false);
        toggle(perf, R.id.vibeRowPerfLite, R.id.vibeSwitchPerfLite, R.string.perf_lite,
                0, KEY_ENABLE_PERF_OVERLAY_LITE, true);
        toggle(perf, R.id.vibeRowPerfTap, R.id.vibeSwitchPerfTap, R.string.perf_lite_action,
                0, KEY_ENABLE_PERF_OVERLAY_DIALOG, false);
        toggle(perf, R.id.vibeRowPerfBottom, R.id.vibeSwitchPerfBottom, R.string.perf_bottom,
                0, KEY_ENABLE_PERF_OVERLAY_BOTTOM, true);
        toggle(perf, R.id.vibeRowPerfLogs, R.id.vibeSwitchPerfLogs, R.string.perf_record,
                R.string.perf_record_desc, KEY_ENABLE_PERF_LOGGING, false);
        action(perf, R.id.vibeExperiments, R.string.advanced_video_experiments,
                () -> com.limelight.StreamExperimentDialog.open(activity));
        action(perf, R.id.vibeRowPerfShare, R.string.perf_share,
                () -> DiagnosticDialogHelper.shareDiagnosticReportAsync(activity, activity));
        if (DeviceStreamSettings.deviceId(activity) == null) {
            View allPrefsHeader = activity.findViewById(R.id.vibeSecAllPrefsHeader);
            if (allPrefsHeader != null && allPrefsHeader.getParent() instanceof LinearLayout) {
                toggle((LinearLayout) allPrefsHeader.getParent(),
                        R.id.vibeRowDeveloperOptions, R.id.vibeSwitchDeveloperOptions,
                        R.string.settings_developer_legacy_title, R.string.settings_developer_legacy_summary,
                        KEY_SHOW_LEGACY_OPTIONS, false);
            }
            activity.findViewById(R.id.vibeUpdatesCard).setVisibility(View.VISIBLE);
            TextView version = activity.findViewById(R.id.vibeSecUpdatesVersion);
            version.setText(activity.getString(R.string.settings_app_version,
                    BuildConfig.VERSION_NAME, Integer.toString(BuildConfig.VERSION_CODE)));
            LinearLayout app = activity.findViewById(R.id.vibeSecUpdatesBody);
            toggle(app, R.id.vibeAutoUpdate, R.id.vibeSwitchAutoUpdate, R.string.update_auto_check,
                    R.string.update_auto_check_hint, KEY_AUTO_CHECK_UPDATES, true);
            toggle(app, R.id.vibePreviewUpdate, R.id.vibeSwitchPreviewUpdate, R.string.update_preview,
                    R.string.update_preview_hint, KEY_UPDATE_PREVIEWS, false);
            action(app, R.id.vibeCheckUpdateNow, R.string.update_check_now,
                    () -> AppUpdatePromptHelper.checkManually(activity));
            action(app, R.id.vibeSoftwareRelease, R.string.title_software_update, R.string.summary_software_update,
                    () -> HelpLauncher.launchUrl(activity, AppUpdateChecker.RELEASES_PAGE));
        }
        activity.findViewById(R.id.vibeBitrateFine).setOnClickListener(v -> {
            int tier = tierSupplier.getAsInt();
            PreferenceConfiguration pc = PreferenceConfiguration.readPreferences(activity);
            int cur = pc.routeProfile != null ? pc.routeProfile.effectiveBitrateKbps(tier) : pc.bitrate;
            StreamBitrate.show(activity, cur, kbps -> {
                ProfilesManager.getInstance().writeScopedInt(
                        activity, StreamRouteProfile.bitrateKeyForTier(tier), kbps);
                refreshAll.run();
            });
        });
    }

    private void vibration() {
        int selected = (prefs.getBoolean(KEY_VIBRATE_KEYBOARD, false) ? 1 : 0) |
                (prefs.getBoolean(KEY_VIBRATE_OSC,true) ? 2 : 0);
        String[] choices = {activity.getString(R.string.vibe_state_off),
                activity.getString(R.string.settings_vibration_buttons),
                activity.getString(R.string.settings_vibration_pad),
                activity.getString(R.string.settings_vibration_all)};
        com.limelight.utils.VibeDialogs.builder(activity).setTitle(R.string.settings_keys_vibration)
                .setSingleChoiceItems(choices,selected,(dialog,which) -> {
                    ProfilesManager manager = ProfilesManager.getInstance();
                    manager.writeScopedBoolean(activity, KEY_VIBRATE_KEYBOARD, (which & 1) != 0);
                    manager.writeScopedBoolean(activity, KEY_VIBRATE_OSC, (which & 2) != 0);
                    dialog.dismiss();
                    refreshAll.run();
                }).setNegativeButton(android.R.string.cancel,null).show();
    }

    private LinearLayout row(LinearLayout parent, int id, int title, int detail) {
        LinearLayout view = (LinearLayout) LayoutInflater.from(activity)
                .inflate(R.layout.vibe_preference_row, parent, false);
        view.setId(id);
        ((TextView) view.findViewById(R.id.quickOptionTitle)).setText(title);
        TextView subtitle = view.findViewById(R.id.quickOptionSummary);
        if (detail == 0) subtitle.setVisibility(View.GONE);
        else subtitle.setText(detail);
        parent.addView(view);
        return view;
    }

    private void toggle(LinearLayout parent, int rowId, int switchId, int title,
                        int detail, String key, boolean fallback) {
        LinearLayout row = row(parent, rowId, title, detail);
        PillSwitchView sw = new PillSwitchView(activity);
        sw.setId(switchId);
        sw.setContentDescription(activity.getText(title));
        row.addView(sw, new LinearLayout.LayoutParams(-2, -2));
        updates.add(() -> sw.setChecked(prefs.getBoolean(key, fallback), false));
        row.setOnClickListener(v -> {
            if (!sw.isEnabled()) return;
            boolean next = !sw.isChecked();
            ProfilesManager.getInstance().writeScopedBoolean(activity, key, next);
            if (key.equals(KEY_UPDATE_PREVIEWS)) {
                prefs.edit().remove(KEY_LAST_UPDATE_CHECK_MS).apply();
                AppUpdatePromptHelper.invalidateCachedCheck(activity);
            }
            if (key.equals(KEY_ENABLE_PERF_LOGGING) && !next) new PerformanceDataTracker().clearLogs(activity);
            sw.setChecked(next, true);
            refreshAll.run();
        });
    }

    private void audioOutputSelector(LinearLayout parent) {
        LinearLayout row = row(parent, R.id.vibeHostAudio, R.string.sidebar_vsp_audio_output,
                R.string.sidebar_vsp_audio_output_desc);
        row.setClickable(false);
        row.setFocusable(false);
        LinearLayout body = (LinearLayout) row.getChildAt(0);
        LinearLayout.LayoutParams bodyLp = (LinearLayout.LayoutParams) body.getLayoutParams();
        bodyLp.setMarginEnd(0);
        body.setLayoutParams(bodyLp);

        float density = activity.getResources().getDisplayMetrics().density;
        int pad2 = Math.round(2f * density);
        int padV = Math.round(6f * density);
        int top8 = Math.round(8f * density);
        int indW = Math.round(16f * density);
        int indH = Math.max(2, Math.round(2f * density));
        int indTop = Math.round(3f * density);

        LinearLayout track = new LinearLayout(activity);
        track.setOrientation(LinearLayout.HORIZONTAL);
        track.setBackgroundResource(R.drawable.sidebar_bg_segment_track);
        track.setPadding(pad2, pad2, pad2, pad2);
        LinearLayout.LayoutParams trackLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        trackLp.topMargin = top8;
        body.addView(track, trackLp);

        int[] segIds = {R.id.vibeAudioSegController, R.id.vibeAudioSegHost, R.id.vibeAudioSegBoth};
        int[] labels = {R.string.vsp_audio_mode_controller, R.string.vsp_audio_mode_host, R.string.vsp_audio_mode_both};
        TextView[] texts = new TextView[3];
        View[] indicators = new View[3];
        LinearLayout[] tabs = new LinearLayout[3];

        for (int i = 0; i < 3; i++) {
            final int mode = i;
            LinearLayout tab = new LinearLayout(activity);
            tab.setId(segIds[i]);
            tab.setOrientation(LinearLayout.VERTICAL);
            tab.setGravity(Gravity.CENTER);
            tab.setBackgroundResource(R.drawable.sidebar_bg_segment_tab);
            tab.setPadding(pad2, padV, pad2, Math.max(pad2, padV - pad2));
            tab.setClickable(true);
            tab.setFocusable(true);

            TextView tv = new TextView(activity);
            tv.setText(labels[i]);
            tv.setTextSize(12f);
            tv.setGravity(Gravity.CENTER);
            tab.addView(tv, new LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT));

            View ind = new View(activity);
            ind.setBackgroundResource(R.drawable.sidebar_bg_indicator);
            LinearLayout.LayoutParams indLp = new LinearLayout.LayoutParams(indW, indH);
            indLp.topMargin = indTop;
            tab.addView(ind, indLp);

            tab.setOnClickListener(v -> {
                if (prefs != null && prefs.getBoolean(KEY_VSP_HOST_PRIVACY_SCREEN, false)) return;
                ProfilesManager pm = ProfilesManager.getInstance();
                pm.writeScopedString(activity, KEY_AUDIO_OUTPUT_MODE,
                        PreferenceConfiguration.audioOutputModeToString(mode));
                pm.writeScopedBoolean(activity, KEY_HOST_AUDIO, mode != 0);
                refreshAll.run();
            });

            tabs[i] = tab;
            texts[i] = tv;
            indicators[i] = ind;
            track.addView(tab, new LinearLayout.LayoutParams(
                    0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
        }

        int activeColor = ContextCompat.getColor(activity, R.color.vibe_primary);
        int inactiveColor = ContextCompat.getColor(activity, R.color.vibe_on_surface_variant);
        TextView subtitle = row.findViewById(R.id.quickOptionSummary);
        updates.add(() -> {
            boolean locked = prefs.getBoolean(KEY_VSP_HOST_PRIVACY_SCREEN, false);
            boolean legacyHost = prefs.getBoolean(KEY_HOST_AUDIO, false);
            int mode = locked ? 0 : (prefs.contains(KEY_AUDIO_OUTPUT_MODE)
                    ? PreferenceConfiguration.parseAudioOutputMode(
                            prefs.getString(KEY_AUDIO_OUTPUT_MODE, null), legacyHost)
                    : (legacyHost ? 2 : 0));
            if (subtitle != null) {
                subtitle.setText(locked
                        ? R.string.sidebar_vsp_audio_output_locked_desc
                        : R.string.sidebar_vsp_audio_output_desc);
            }
            for (int i = 0; i < 3; i++) {
                boolean active = (i == mode);
                boolean enabled = !locked || i == 0;
                tabs[i].setSelected(active);
                tabs[i].setEnabled(enabled);
                tabs[i].setClickable(enabled);
                tabs[i].setAlpha(enabled ? 1.0f : 0.45f);
                texts[i].setTextColor(active ? activeColor : inactiveColor);
                texts[i].setTypeface(active ? Typeface.DEFAULT_BOLD : Typeface.DEFAULT);
                indicators[i].setVisibility(active ? View.VISIBLE : View.INVISIBLE);
            }
        });
    }

    private void action(LinearLayout parent, int id, int title, Runnable action) {
        action(parent, id, title, 0, action);
    }

    private void action(LinearLayout parent, int id, int title, int summary, Runnable action) {
        LinearLayout row = row(parent, id, title, summary);
        TextView caption = row.findViewById(R.id.quickOptionTitle);
        caption.setTextColor(ContextCompat.getColor(activity, R.color.vibe_primary));
        caption.setGravity(Gravity.CENTER_VERTICAL);
        row.setOnClickListener(v -> action.run());
    }

    void refresh(SharedPreferences current) {
        prefs = current;
        for (Runnable update : updates) update.run();
        boolean privacyScreen = prefs.getBoolean(KEY_VSP_HOST_PRIVACY_SCREEN, false);
        View rowCurtain = activity.findViewById(R.id.vibeHostCurtain);
        PillSwitchView swCurtain = activity.findViewById(R.id.vibeSwitchHostCurtain);
        if (rowCurtain != null && swCurtain != null) {
            swCurtain.setChecked(privacyScreen || prefs.getBoolean(KEY_VSP_HOST_PRIVACY_CURTAIN, false), false);
            swCurtain.setEnabled(!privacyScreen);
            rowCurtain.setEnabled(!privacyScreen);
            rowCurtain.setClickable(!privacyScreen);
            rowCurtain.setAlpha(privacyScreen ? 0.48f : 1.0f);
            TextView curtainSub = rowCurtain.findViewById(R.id.quickOptionSummary);
            if (curtainSub != null) {
                curtainSub.setText(privacyScreen
                        ? R.string.sidebar_vsp_privacy_curtain_locked_desc
                        : R.string.summary_vsp_host_privacy_curtain);
            }
        }
        boolean perf = prefs.getBoolean(KEY_ENABLE_PERF_OVERLAY, false);
        boolean lite = prefs.getBoolean(KEY_ENABLE_PERF_OVERLAY_LITE, true);
        boolean shared = DeviceStreamSettings.deviceId(activity) == null;
        boolean logs = shared && prefs.getBoolean(KEY_ENABLE_PERF_LOGGING, false);
        activity.findViewById(R.id.vibeRowPerfLogs).setVisibility(shared ? View.VISIBLE : View.GONE);
        boolean auto = prefs.getBoolean(KEY_SMART_CLIPBOARD_SYNC, true);
        activity.findViewById(R.id.vibeSwapVirtual).setVisibility(
                prefs.getBoolean(KEY_VIRTUAL_MOUSE, false) ? View.VISIBLE : View.GONE);
        activity.findViewById(R.id.vibeRowClipNotify).setVisibility(auto ? View.VISIBLE : View.GONE);
        activity.findViewById(R.id.vibeRowClipSensitive).setVisibility(auto ? View.VISIBLE : View.GONE);
        activity.findViewById(R.id.vibeRowPerfLite).setVisibility(perf ? View.VISIBLE : View.GONE);
        activity.findViewById(R.id.vibeRowPerfBottom).setVisibility(perf && lite ? View.VISIBLE : View.GONE);
        activity.findViewById(R.id.vibeRowPerfTap).setVisibility(perf && lite ? View.VISIBLE : View.GONE);
        activity.findViewById(R.id.vibeRowPerfShare).setVisibility(logs ? View.VISIBLE : View.GONE);
        TextView status = activity.findViewById(R.id.vibeSecPerfSummary);
        status.setText(!perf ? R.string.vibe_state_off : lite ? R.string.perf_lite : R.string.perf_full);
    }
}
