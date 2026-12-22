package com.limelight.preferences;

import android.app.Activity;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.net.Uri;
import android.text.InputFilter;
import android.text.InputType;
import android.text.TextUtils;
import android.widget.EditText;
import android.widget.Toast;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;
import androidx.core.content.FileProvider;
import androidx.preference.EditTextPreference;
import androidx.preference.Preference;

import com.google.gson.Gson;
import com.limelight.BuildConfig;
import com.limelight.DebugInfoActivity;
import com.limelight.binding.input.virtual_controller.keyboard.SpecialKeyLibrary;
import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.binding.input.virtual_controller.keyboard.KeyBoardControllerConfigurationLoader;
import com.limelight.diagnostics.DiagnosticDialogHelper;
import com.limelight.diagnostics.LogSubsystem;
import com.limelight.utils.FileUriUtils;

import java.io.File;
import java.util.Locale;
import java.util.Map;
import java.util.function.BiConsumer;
import java.util.function.Consumer;

/**
 * Extracted preference click/input validation and JSON profile import/export helper
 * for {@link StreamSettingsFragment}.
 */
final class StreamSettingsActionBinder {

    static final int READ_REQUEST_CODE = 1001;
    static final int READ_REQUEST_SPECIAL_CODE = 1002;

    private StreamSettingsActionBinder() {
    }

    static void bindActions(
            @NonNull final StreamSettingsFragment fragment,
            @NonNull final BiConsumer<Integer, Integer> onUpsertCustomResolution,
            @NonNull final Consumer<Float> onUpsertCustomFps
    ) {
        Preference importKbPref = fragment.findPreference(StreamPrefContract.KEY_IMPORT_KEYBOARD_FILE);
        if (importKbPref != null) {
            importKbPref.setOnPreferenceClickListener(preference -> {
                Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT);
                intent.addCategory(Intent.CATEGORY_OPENABLE);
                intent.setType("*/*");
                intent.putExtra(Intent.EXTRA_MIME_TYPES, new String[]{"application/json", "application/octet-stream", "text/plain"});
                fragment.startActivityForResult(intent, READ_REQUEST_CODE);
                return false;
            });
        }

        Preference oldImport = fragment.findPreference(StreamPrefContract.KEY_IMPORT_SPECIAL_BUTTON_FILE);
        if (oldImport != null) oldImport.setVisible(false);
        bindLayoutList(fragment);

        Preference shareLogsPref = fragment.findPreference(StreamPrefContract.KEY_SHARE_PERF_LOGS);
        if (shareLogsPref != null) {
            shareLogsPref.setOnPreferenceClickListener(preference -> {
                DiagnosticDialogHelper.shareDiagnosticReportAsync(preference.getContext(), fragment.getActivity());
                return false;
            });
        }

        Preference exportKbPref = fragment.findPreference(StreamPrefContract.KEY_EXPORT_KEYBOARD_FILE);
        if (exportKbPref != null) {
            exportKbPref.setOnPreferenceClickListener(preference -> {
                Activity host = fragment.requireActivity();
                File dir = new File(host.getExternalCacheDir(), "export_settings");
                if (!dir.exists()) {
                    //noinspection ResultOfMethodCallIgnored
                    dir.mkdir();
                }
                File exported = exportOscKeyboardJson(host, fragment.getPrefs(), dir);
                if (exported == null) {
                    Toast.makeText(host, fragment.getString(R.string.pref_error_occurred), Toast.LENGTH_SHORT).show();
                    return false;
                }
                Intent intent = new Intent(Intent.ACTION_SEND);
                intent.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
                String authority = BuildConfig.APPLICATION_ID + ".fileprovider";
                Uri uri = FileProvider.getUriForFile(host, authority, exported);
                intent.putExtra(Intent.EXTRA_STREAM, uri);
                intent.setType("application/json");
                fragment.startActivity(Intent.createChooser(intent, fragment.getString(R.string.pref_save_keyboard_profile)));
                return false;
            });
        }

        Preference debugInfoPref = fragment.findPreference(StreamPrefContract.KEY_DEBUG_INFO);
        if (debugInfoPref != null) {
            debugInfoPref.setOnPreferenceClickListener(preference -> {
                Activity host = fragment.requireActivity();
                host.startActivity(new Intent(host, DebugInfoActivity.class));
                return false;
            });
        }

        EditTextPreference resolutionEditPref = fragment.findPreference(PreferenceConfiguration.CUSTOM_RESOLUTION_PREF_STRING);
        if (resolutionEditPref != null) {
            resolutionEditPref.setOnBindEditTextListener((EditText editText) -> {
                editText.setInputType(InputType.TYPE_CLASS_TEXT);
                editText.setFilters(new InputFilter[]{new InputFilter.LengthFilter(11)});
            });

            resolutionEditPref.setOnPreferenceChangeListener((preference, newValue) -> {
                String value = newValue != null ? newValue.toString().trim().replace('×', 'x').replace('X', 'x') : "";
                if (TextUtils.isEmpty(value)) {
                    Toast.makeText(fragment.getActivity(), fragment.getString(R.string.pref_enter_value_0_9999), Toast.LENGTH_SHORT).show();
                    return false;
                }
                String[] segments = value.split("x");
                if (segments.length != 2) {
                    Toast.makeText(fragment.getActivity(), fragment.getString(R.string.pref_error_occurred), Toast.LENGTH_SHORT).show();
                    return false;
                }
                try {
                    int width = Integer.parseInt(segments[0].trim());
                    int height = Integer.parseInt(segments[1].trim());
                    if (width <= 0 || height <= 0) {
                        Toast.makeText(fragment.getActivity(), fragment.getString(R.string.pref_error_occurred), Toast.LENGTH_SHORT).show();
                        return false;
                    }
                    String canonicalRes = width + "x" + height;
                    ((EditTextPreference) preference).setText(canonicalRes);
                    onUpsertCustomResolution.accept(width, height);
                    Toast.makeText(fragment.getActivity(), fragment.getString(R.string.pref_set_success), Toast.LENGTH_SHORT).show();
                    return false;
                } catch (NumberFormatException e) {
                    Toast.makeText(fragment.getActivity(), fragment.getString(R.string.pref_error_occurred), Toast.LENGTH_SHORT).show();
                    return false;
                }
            });
        }

        EditTextPreference customRefreshRatePref = fragment.findPreference(PreferenceConfiguration.CUSTOM_REFRESH_RATE_PREF_STRING);
        if (customRefreshRatePref != null) {
            customRefreshRatePref.setOnBindEditTextListener((EditText editText) -> {
                editText.setInputType(InputType.TYPE_CLASS_NUMBER | InputType.TYPE_NUMBER_FLAG_DECIMAL);
                editText.setFilters(new InputFilter[]{new InputFilter.LengthFilter(7)});
            });

            customRefreshRatePref.setOnPreferenceChangeListener((preference, newValue) -> {
                String value = newValue != null ? newValue.toString().trim().replace(',', '.') : "";
                if (TextUtils.isEmpty(value)) {
                    Toast.makeText(fragment.getActivity(), fragment.getString(R.string.pref_enter_value_0_9999), Toast.LENGTH_SHORT).show();
                    return false;
                }
                try {
                    float refreshRate = Float.parseFloat(value);
                    if (!Float.isFinite(refreshRate) || refreshRate <= 0f) {
                        Toast.makeText(fragment.getActivity(), fragment.getString(R.string.pref_enter_value_0_9999), Toast.LENGTH_SHORT).show();
                        return false;
                    }
                    String formattedValue = String.format(Locale.US, "%.3f", refreshRate)
                            .replaceAll("0+$", "")
                            .replaceAll("\\.$", "");
                    ((EditTextPreference) preference).setText(formattedValue);
                    onUpsertCustomFps.accept(Float.parseFloat(formattedValue));
                    Toast.makeText(fragment.getActivity(), fragment.getString(R.string.pref_set_success), Toast.LENGTH_SHORT).show();
                    return false;
                } catch (NumberFormatException e) {
                    Toast.makeText(fragment.getActivity(), fragment.getString(R.string.pref_error_occurred), Toast.LENGTH_SHORT).show();
                    return false;
                }
            });
        }
    }

    static void bindLayoutList(StreamSettingsFragment fragment) {
        androidx.preference.ListPreference pref = fragment.findPreference(StreamPrefContract.KEY_KEYBOARD_SCHEME);
        if (pref == null || fragment.getActivity() == null) return;
        SpecialKeyLibrary library = new SpecialKeyLibrary(fragment.requireActivity());
        java.util.LinkedHashMap<String,String> choices = library.layouts();
        pref.setEntries(choices.values().toArray(new String[0]));
        pref.setEntryValues(choices.keySet().toArray(new String[0]));
        if (fragment.getActivity() instanceof StreamSettings
                && com.limelight.profiles.DeviceStreamSettings.deviceId(fragment.requireActivity()) == null) {
            pref.setValue(library.active());
            pref.setOnPreferenceChangeListener((p, value) -> {
                com.limelight.profiles.ProfilesManager.getInstance().writeScopedString(
                        p.getContext(), StreamPrefContract.KEY_KEYBOARD_SCHEME, value.toString());
                return true;
            });
        }
    }

    static void handleImportResult(@NonNull StreamSettingsFragment fragment, int requestCode, @NonNull Uri uri) {
        if (requestCode != READ_REQUEST_CODE && requestCode != READ_REQUEST_SPECIAL_CODE) return;
        Activity act = fragment.requireActivity();
        SpecialKeyLibrary library = new SpecialKeyLibrary(act);
        new Thread(() -> {
            String json;
            try { json = library.read(uri); } catch (Exception e) { json = null; }
            String content = json;
            act.runOnUiThread(() -> {
                if (act.isFinishing() || act.isDestroyed() || !fragment.isAdded()) return;
                try {
                    if (content == null) throw new IllegalArgumentException();
                    String name = act.getString(R.string.keyboard_layout_new) + " " + (library.layouts().size()+1);
                    library.create(name, content);
                    bindLayoutList(fragment);
                    Toast.makeText(act, act.getString(R.string.keyboard_layout_added, name), Toast.LENGTH_SHORT).show();
                } catch (Exception e) {
                    Toast.makeText(act, R.string.keyboard_layout_bad, Toast.LENGTH_LONG).show();
                }
            });
        }, "Vibe-Layout-Import").start();
    }

    @Nullable
    static File exportOscKeyboardJson(@NonNull Context context, @NonNull SharedPreferences rootPrefs, @NonNull File dir) {
        String name = new SpecialKeyLibrary(context).active();
        SharedPreferences pref = context.getSharedPreferences(name, Activity.MODE_PRIVATE);
        Map<String, ?> map = pref.getAll();
        File outFile = new File(dir, name + ".json");
        String jsonStr = new Gson().toJson(map);
        if (!FileUriUtils.writerFileString(outFile, jsonStr)) {
            return null;
        }
        return outFile;
    }
}
