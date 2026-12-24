package com.limelight.preferences;

import android.app.Activity;
import android.text.InputFilter;
import android.text.InputType;
import android.view.Gravity;
import android.view.View;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.TextView;
import androidx.appcompat.app.AlertDialog;
import androidx.core.content.ContextCompat;
import com.limelight.R;
import com.limelight.profiles.DeviceStreamSettings;
import com.limelight.profiles.ProfilesManager;
import com.limelight.utils.VibeDialogs;
import java.util.function.IntSupplier;
import static com.limelight.preferences.StreamPrefContract.*;

final class StreamValueEditor {
    static void attach(Activity activity, int spinnerId, int action, boolean size,
                       VibeStreamSettingsCardsHelper.FragmentProvider provider,
                       IntSupplier tierSupplier, Runnable refresh) {
        View spinner = activity.findViewById(spinnerId);
        LinearLayout row = (LinearLayout) spinner.getParent();
        TextView button = new TextView(activity);
        button.setId(action);
        button.setFocusable(true);
        button.setText(R.string.bitrate_edit);
        button.setGravity(Gravity.CENTER);
        button.setTextColor(ContextCompat.getColor(activity,R.color.vibe_primary));
        button.setTextSize(android.util.TypedValue.COMPLEX_UNIT_PX,
                activity.getResources().getDimension(R.dimen.stream_settings_summary));
        float dp = activity.getResources().getDisplayMetrics().density;
        int padding = Math.round(9 * dp);
        button.setPadding(padding,0,padding,0);
        button.setMinHeight(Math.round(dp*44));
        row.addView(button,row.indexOfChild(spinner),new LinearLayout.LayoutParams(-2,-2));
        button.setOnClickListener(v -> {
            StreamSettingsFragment fragment = provider.get();
            if (fragment == null || !fragment.isAdded()) return;
            int tier = tierSupplier.getAsInt();
            PreferenceConfiguration before = PreferenceConfiguration.readPreferences(activity);
            StreamRouteProfile rp = before.routeProfile != null
                    ? before.routeProfile
                    : StreamRouteProfile.read(DeviceStreamSettings.effective(
                            activity, DeviceStreamSettings.deviceId(activity)), before.bitrate);
            String effRes = rp.effectiveResolutionChoice(tier);
            String effFps = rp.effectiveFpsChoice(tier);
            String initRes = effRes.contains("x") ? effRes : (before.width + "x" + before.height);
            String initFps = FOLLOW_HOST.equals(effFps)
                    ? StreamSettingsFragment.formatFpsValue(before.fps) : effFps;
            AlertDialog.Builder builder = VibeDialogs.builder(activity);
            int hint = size ? R.string.settings_resolution_hint : R.string.settings_rate_hint;
            EditText field = new EditText(builder.getContext());
            field.setSingleLine();
            field.setInputType(size ? InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
                    : InputType.TYPE_CLASS_NUMBER | InputType.TYPE_NUMBER_FLAG_DECIMAL);
            field.setFilters(new InputFilter[]{new InputFilter.LengthFilter(15)});
            field.setText(size ? initRes : initFps);
            field.setSelectAllOnFocus(true);
            LinearLayout input = new LinearLayout(builder.getContext());
            int inset = Math.round(22*dp);
            input.setPadding(inset,padding,inset,0);
            input.addView(field,new LinearLayout.LayoutParams(-1,-2));
            AlertDialog dialog = builder.setTitle(size ? R.string.title_custom_resolution : R.string.title_custom_refresh_rate)
                    .setMessage(hint).setView(input)
                    .setNegativeButton(android.R.string.cancel,null)
                    .setPositiveButton(android.R.string.ok,null).show();
            field.requestFocus();
            dialog.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener(positive -> {
                String text = field.getText().toString().trim().replace('×','x').replace('X','x').replace(',','.');
                try {
                    String canonical;
                    if (size) {
                        if (!text.matches("\\d{3,4}\\s*x\\s*\\d{3,4}")) throw new IllegalArgumentException();
                        String[] parts = text.split("x");
                        int w = Integer.parseInt(parts[0].trim()), h = Integer.parseInt(parts[1].trim());
                        if (w < 320 || w > 4096 || h < 240 || h > 4096 || ((w|h)&1)!=0) throw new IllegalArgumentException();
                        canonical = w + "x" + h;
                        fragment.upsertCustomResolutionEntries(w,h);
                    } else {
                        if (!text.matches("\\d{1,3}(?:\\.\\d{1,2})?")) throw new IllegalArgumentException();
                        float fps = Float.parseFloat(text);
                        if (fps < 15 || fps > 240) throw new IllegalArgumentException();
                        canonical = StreamSettingsFragment.formatFpsValue(fps);
                        fragment.upsertCustomFrameRateEntry(fps);
                    }
                    ProfilesManager manager = ProfilesManager.getInstance();
                    manager.writeScopedString(activity, size ? KEY_CUSTOM_RESOLUTION : KEY_CUSTOM_REFRESH_RATE, canonical);
                    String targetKey = size
                            ? StreamRouteProfile.resolutionKeyForTier(tier)
                            : StreamRouteProfile.fpsKeyForTier(tier);
                    manager.writeScopedString(activity, targetKey, canonical);
                    refresh.run();
                    dialog.dismiss();
                } catch (IllegalArgumentException bad) {
                    field.setError(activity.getString(hint));
                }
            });
        });
    }
}
