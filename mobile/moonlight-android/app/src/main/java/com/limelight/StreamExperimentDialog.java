package com.limelight;

import android.app.Activity;
import android.content.SharedPreferences;
import android.graphics.Typeface;
import android.view.Gravity;
import android.view.View;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import android.widget.Toast;
import androidx.appcompat.app.AlertDialog;
import androidx.core.content.ContextCompat;
import com.limelight.preferences.StreamPrefContract;
import com.limelight.profiles.DeviceStreamSettings;
import com.limelight.profiles.ProfilesManager;
import com.limelight.ui.sidebar.PillSwitchView;

/** A single editor for controller defaults, a paired PC and the live drawer. */
public final class StreamExperimentDialog {
    private static final int[] TITLES = {R.string.experiment_parallel, R.string.experiment_reuse,
            R.string.experiment_fused, R.string.experiment_patch,
            R.string.experiment_move, R.string.experiment_detail, R.string.experiment_center};
    private static final int[] TIPS = {R.string.experiment_tip_1, R.string.experiment_tip_2,
            R.string.experiment_tip_3, R.string.experiment_tip_4,
            R.string.experiment_tip_6, R.string.experiment_tip_7, R.string.experiment_tip_8};
    // 0x10 belongs to the regular codec selector. The other wire bits never move.
    private static final int[] BITS = {1, 2, 4, 8, 32, 64, 128};
    private static final int INHERIT = BITS.length;
    static final int RECONNECT = 32 | 128;
    private static final int PATCHES = 8 | 32 | 64;
    private final Activity activity;
    private final Game live;
    private final int fallback, active, capabilities;
    private final LinearLayout content;
    private final PillSwitchView[] toggles = new PillSwitchView[BITS.length + 1];
    private final TextView[] detail = new TextView[BITS.length];
    private final TextView status;
    private final boolean device;
    private int choice;

    public static void open(Activity activity) {
        if (activity instanceof Game && !GameExperimentSwitch.available((Game)activity)) {
            Toast.makeText(activity, R.string.live_stream_failed, Toast.LENGTH_SHORT).show();
            return;
        }
        new StreamExperimentDialog(activity);
    }

    static int updated(int value, int bit, boolean enabled) {
        if (!enabled) return value & ~bit;
        if (bit == 128) value &= ~PATCHES;
        else if ((bit & PATCHES) != 0) value &= ~128;
        return value | bit;
    }

    static String numbers(Activity context, int mask) {
        StringBuilder s = new StringBuilder();
        for (int i = 0; i < BITS.length; i++) if ((mask & BITS[i]) != 0) {
            if (s.length() != 0) s.append(", ");
            s.append(i + 1);
        }
        return s.length() == 0 ? context.getString(R.string.experiment_none) : s.toString();
    }

    private StreamExperimentDialog(Activity activity) {
        this.activity = activity;
        live = activity instanceof Game ? (Game)activity : null;
        String pc = DeviceStreamSettings.deviceId(activity);
        device = pc != null;
        SharedPreferences prefs = DeviceStreamSettings.effective(activity, pc);
        choice = prefs.getInt(StreamPrefContract.KEY_EXPERIMENT_REQUESTS, -1);
        if (choice < 0 || choice > 255) choice = device ? -1 : 0;
        if (choice >= 0) choice &= ~StreamPrefContract.CODEC_NEGOTIATION_BIT;
        long plan = live == null ? 0L : live.vibeSessionCoordinator.videoPlan.current();
        active = (int)plan & 255;
        capabilities = device ? DeviceStreamSettings.capabilities(activity,pc,plan) : -1;
        fallback = device ? DeviceStreamSettings.globalExperiments(activity) : 0;
        AlertDialog.Builder builder = com.limelight.utils.VibeDialogs.builder(activity);
        ScrollView scroll = new ScrollView(builder.getContext());
        content = new LinearLayout(builder.getContext());
        content.setOrientation(LinearLayout.VERTICAL);
        content.setPadding(dp(21),dp(10),dp(21),dp(8));
        scroll.addView(content);
        addText(content, activity.getString(R.string.experiment_default_hint), 12, false);
        addText(content, activity.getString(R.string.experiment_live_hint), 12, false);
        status = addText(content, "", 13, true);
        status.setTextColor(ContextCompat.getColor(builder.getContext(), R.color.vibe_primary));
        status.setVisibility(live != null ? View.VISIBLE : View.GONE);
        if (device) addRow(INHERIT, activity.getString(R.string.experiment_follows));
        for (int i = 0; i < BITS.length; i++) addRow(i, (i+1) + ". " + activity.getString(TITLES[i]) + " · bate");
        refresh();
        builder.setTitle(R.string.advanced_video_experiments).setView(scroll)
                .setNegativeButton(android.R.string.cancel,null)
                .setPositiveButton(live != null ? R.string.experiment_save_restart : R.string.experiment_save,
                        (d,w) -> save(live != null));
        builder.show();
    }

    private int dp(int value) { return Math.round(value * activity.getResources().getDisplayMetrics().density); }
    private TextView addText(LinearLayout parent, String text, int sp, boolean bold) {
        TextView label = new TextView(parent.getContext());
        label.setText(text);
        label.setTextSize(sp);
        label.setTextColor(ContextCompat.getColor(parent.getContext(), bold ? R.color.vibe_on_surface : R.color.vibe_on_surface_variant));
        label.setPadding(0,dp(2),dp(6),dp(2));
        if (bold) label.setTypeface(Typeface.DEFAULT_BOLD);
        parent.addView(label);
        return label;
    }
    private void addRow(int i, String title) {
        LinearLayout row = new LinearLayout(content.getContext());
        row.setGravity(Gravity.CENTER_VERTICAL);
        row.setMinimumHeight(dp(54));
        row.setPadding(0, dp(5), 0, dp(5));
        row.setFocusable(true);
        LinearLayout labels = new LinearLayout(row.getContext());
        labels.setOrientation(LinearLayout.VERTICAL);
        row.addView(labels,new LinearLayout.LayoutParams(0,-2,1));
        addText(labels,title,14,true);
        if (i < BITS.length) {
            addText(labels, activity.getString(TIPS[i]), 12, false);
            detail[i] = addText(labels,"",12,false);
        }
        PillSwitchView sw = toggles[i] = new PillSwitchView(row.getContext());
        sw.setContentDescription(title);
        row.addView(sw,new LinearLayout.LayoutParams(-2,-2));
        boolean supported = i == INHERIT || capabilities < 0 || (capabilities & BITS[i]) != 0;
        row.setOnClickListener(v -> {
            if (i == INHERIT) choice = choice < 0 ? fallback : -1;
            else {
                int bit = BITS[i], old = desired();
                choice = updated(old, bit, (old & bit) == 0);
            }
            refresh();
        });
        if (!supported) {
            row.setAlpha(.5f);
            row.setEnabled(false);
            row.setClickable(false);
            sw.setEnabled(false);
        }
        content.addView(row);
    }
    private int desired() { return choice >= 0 ? choice : fallback; }
    private void refresh() {
        if (device) toggles[INHERIT].setChecked(choice < 0, false);
        int wanted = desired();
        if (live != null) status.setText(activity.getString(R.string.experiment_status,
                numbers(activity, wanted), numbers(activity, active)));
        for (int i = 0; i < BITS.length; ++i) {
            int bit = BITS[i];
            toggles[i].setChecked(toggles[i].isEnabled() && (wanted & bit) != 0, false);
            boolean excluded = ((active & 128) != 0 && (bit & PATCHES) != 0)
                    || ((active & PATCHES) != 0 && bit == 128);
            int note = !toggles[i].isEnabled() ? R.string.exp_unavailable :
                    live != null && (active & bit) != 0 ? R.string.experiment_active :
                    device && capabilities < 0 ? R.string.exp_unknown :
                    live == null ? 0 : excluded ? R.string.exp_exclusive :
                    (wanted & bit) != 0 ? R.string.exp_conditions : R.string.experiment_inactive;
            detail[i].setVisibility(note == 0 ? View.GONE : View.VISIBLE);
            if (note != 0) detail[i].setText(note);
        }
    }
    private void save(boolean restart) {
        if (live != null && !GameExperimentSwitch.available(live)) {
            Toast.makeText(activity, R.string.live_stream_failed, Toast.LENGTH_SHORT).show();
            return;
        }
        ProfilesManager.getInstance().writeScopedInt(activity, StreamPrefContract.KEY_EXPERIMENT_REQUESTS, choice);
        if (live != null) {
            int request = choice < 0 ? DeviceStreamSettings.globalExperiments(activity) : choice;
            new GameExperimentSwitch(live).apply(request, restart);
        }
    }
}
