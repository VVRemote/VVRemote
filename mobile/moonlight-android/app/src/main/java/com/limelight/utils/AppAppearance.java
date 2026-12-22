package com.limelight.utils;

import android.content.Context;
import android.content.res.Configuration;
import android.os.Build;
import android.view.Gravity;
import android.view.Menu;
import android.view.View;
import android.widget.ImageView;

import androidx.annotation.DrawableRes;
import androidx.annotation.StringRes;
import androidx.appcompat.app.AppCompatDelegate;
import androidx.appcompat.widget.PopupMenu;

import com.limelight.R;
import com.limelight.preferences.StreamPrefContract;

/** Persist a choice, never a snapshot of the current day/night palette. */
public final class AppAppearance {
    private AppAppearance() {}

    public enum Mode {
        SYSTEM(AppCompatDelegate.MODE_NIGHT_FOLLOW_SYSTEM, R.string.vv_theme_system, R.drawable.ic_vibe_theme),
        LIGHT(AppCompatDelegate.MODE_NIGHT_NO, R.string.vv_theme_light, R.drawable.ic_vv_theme_light),
        DARK(AppCompatDelegate.MODE_NIGHT_YES, R.string.vv_theme_dark, R.drawable.ic_vv_theme_dark);

        final int delegateMode;
        @StringRes final int label;
        @DrawableRes final int icon;

        Mode(int delegateMode, int label, int icon) {
            this.delegateMode = delegateMode;
            this.label = label;
            this.icon = icon;
        }

        public int nightMask(Context owner) {
            if (this == DARK) return Configuration.UI_MODE_NIGHT_YES;
            if (this == LIGHT) return Configuration.UI_MODE_NIGHT_NO;
            // AppCompat may have overridden the Activity's resources. The
            // application still carries the platform configuration.
            Context app = owner.getApplicationContext();
            int ui = (app != null ? app : owner).getResources().getConfiguration().uiMode;
            return (ui & Configuration.UI_MODE_NIGHT_MASK) == Configuration.UI_MODE_NIGHT_YES
                    ? Configuration.UI_MODE_NIGHT_YES : Configuration.UI_MODE_NIGHT_NO;
        }
    }

    public static Mode read(Context context) {
        int choice = context.getSharedPreferences(StreamPrefContract.PREFS_VIBE_UI, Context.MODE_PRIVATE)
                .getInt(StreamPrefContract.KEY_VIBE_NIGHT_MODE, AppCompatDelegate.MODE_NIGHT_FOLLOW_SYSTEM);
        if (choice == AppCompatDelegate.MODE_NIGHT_NO) return Mode.LIGHT;
        if (choice == AppCompatDelegate.MODE_NIGHT_YES) return Mode.DARK;
        return Mode.SYSTEM;
    }

    static void save(Context owner, Mode mode) {
        owner.getSharedPreferences(StreamPrefContract.PREFS_VIBE_UI, Context.MODE_PRIVATE)
                .edit().putInt(StreamPrefContract.KEY_VIBE_NIGHT_MODE, mode.delegateMode).apply();
    }

    public static void updateButton(View button) {
        if (button == null) return;
        Context context = button.getContext();
        Mode current = read(context);
        if (button instanceof ImageView) ((ImageView) button).setImageResource(current.icon);
        String description = context.getString(R.string.vv_theme_selected, context.getString(current.label));
        button.setContentDescription(description);
        if (Build.VERSION.SDK_INT >= 26) button.setTooltipText(description);
    }

    public static void showPicker(View button, Runnable changed) {
        if (!button.isAttachedToWindow()) return;
        Context owner = button.getContext();
        Mode current = read(owner);
        PopupMenu popup = new PopupMenu(VibeDialogs.themed(owner), button, Gravity.END);
        Menu menu = popup.getMenu();
        for (Mode mode : Mode.values()) {
            menu.add(1, mode.label, Menu.NONE, mode.label)
                    .setIcon(mode.icon).setCheckable(true).setChecked(mode == current)
                    .setOnMenuItemClickListener(item -> {
                        if (read(owner) != mode) {
                            save(owner, mode);
                            updateButton(button);
                            // The streaming drawer can re-inflate independently of the video surface.
                            changed.run();
                        }
                        return true;
                    });
        }
        menu.setGroupCheckable(1, true, true);
        popup.setForceShowIcon(true);
        popup.show();
    }
}
