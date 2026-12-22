package com.limelight.utils;

import android.content.Context;
import android.content.res.Configuration;
import androidx.appcompat.app.AlertDialog;
import androidx.appcompat.view.ContextThemeWrapper;
import com.google.android.material.dialog.MaterialAlertDialogBuilder;
import com.limelight.R;

/** All alert windows use the same surface and action styles, including live theme overrides. */
public final class VibeDialogs {
    private VibeDialogs() {}

    /** Keep the Activity window token while applying the sidebar's in-session palette. */
    public static Context themed(Context owner) {
        int wanted = AppAppearance.read(owner).nightMask(owner);
        if ((owner.getResources().getConfiguration().uiMode & Configuration.UI_MODE_NIGHT_MASK) == wanted)
            return owner;
        Configuration override = new Configuration();
        override.uiMode = wanted;
        ContextThemeWrapper wrapped = new ContextThemeWrapper(owner, R.style.AppTheme);
        wrapped.applyOverrideConfiguration(override);
        return wrapped;
    }

    public static MaterialAlertDialogBuilder builder(Context context) {
        int mode = AppAppearance.read(context).delegateMode;
        return new MaterialAlertDialogBuilder(themed(context), R.style.VibeAlertDialogTheme) {
            @Override public AlertDialog create() {
                AlertDialog dialog = super.create();
                // AppCompatDialog would reapply the previous global palette on show.
                dialog.getDelegate().setLocalNightMode(mode);
                return dialog;
            }
        };
    }
}
