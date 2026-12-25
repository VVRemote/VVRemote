package com.limelight.utils;

import android.app.Activity;
import androidx.appcompat.app.AlertDialog;
import android.content.DialogInterface;
import android.os.Build;
import android.widget.Button;

import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.diagnostics.LogSubsystem;

import java.util.ArrayList;

public class Dialog implements Runnable {
    private final String title;
    private final String message;
    private final Activity activity;
    private final Runnable runOnDismiss;

    private AlertDialog alert;

    private static final ArrayList<Dialog> rundownDialogs = new ArrayList<>();

    private Dialog(Activity activity, String title, String message, Runnable runOnDismiss) {
        this.activity = activity;
        this.title = title;
        this.message = message;
        this.runOnDismiss = runOnDismiss;
    }

    private static boolean isActivityDead(Activity activity) {
        if (activity == null || activity.isFinishing()) {
            return true;
        }
        return Build.VERSION.SDK_INT >= Build.VERSION_CODES.JELLY_BEAN_MR1 && activity.isDestroyed();
    }

    private static void safeDismiss(AlertDialog dialog) {
        if (dialog == null) {
            return;
        }
        try {
            if (dialog.isShowing()) {
                dialog.dismiss();
            }
        } catch (Throwable t) {
            LimeLog.warnRateLimited(LogSubsystem.UI, "DIALOG_DISMISS_SKIPPED",
                    "AlertDialog dismiss skipped on detached window", t);
        }
    }

    // Android can stop the device list after the stream has shown its
    // failure dialog. Only dismiss windows owned by the departing Activity.
    public static void closeDialogs(Activity owner) {
        synchronized (rundownDialogs) {
            for (int i = rundownDialogs.size() - 1; i >= 0; --i) {
                Dialog d = rundownDialogs.get(i);
                if (d.activity == owner) {
                    rundownDialogs.remove(i);
                    safeDismiss(d.alert);
                }
            }
        }
    }

    public static void displayDialog(final Activity activity, String title, String message, final boolean endAfterDismiss) {
        if (isActivityDead(activity)) {
            return;
        }
        activity.runOnUiThread(new Dialog(activity, title, message, new Runnable() {
            @Override
            public void run() {
                if (endAfterDismiss && !isActivityDead(activity)) {
                    activity.finish();
                }
            }
        }));
    }

    public static void displayDialog(Activity activity, String title, String message, Runnable runOnDismiss) {
        if (isActivityDead(activity)) {
            return;
        }
        activity.runOnUiThread(new Dialog(activity, title, message, runOnDismiss));
    }

    @Override
    public void run() {
        if (isActivityDead(activity)) {
            return;
        }

        alert = com.limelight.utils.VibeDialogs.builder(activity).create();
        alert.setTitle(title);
        alert.setMessage(message);
        alert.setCancelable(false);
        alert.setCanceledOnTouchOutside(false);

        alert.setButton(AlertDialog.BUTTON_POSITIVE, activity.getResources().getText(android.R.string.ok), new DialogInterface.OnClickListener() {
            public void onClick(DialogInterface dialog, int which) {
                synchronized (rundownDialogs) {
                    rundownDialogs.remove(Dialog.this);
                    safeDismiss(alert);
                }
                if (runOnDismiss != null) {
                    runOnDismiss.run();
                }
            }
        });
        alert.setButton(AlertDialog.BUTTON_NEUTRAL, activity.getResources().getText(R.string.help), new DialogInterface.OnClickListener() {
            public void onClick(DialogInterface dialog, int which) {
                synchronized (rundownDialogs) {
                    rundownDialogs.remove(Dialog.this);
                    safeDismiss(alert);
                }
                if (runOnDismiss != null) {
                    runOnDismiss.run();
                }
                HelpLauncher.launchTroubleshooting(activity);
            }
        });
        alert.setOnShowListener(new DialogInterface.OnShowListener() {
            @Override
            public void onShow(DialogInterface dialog) {
                Button button = alert.getButton(AlertDialog.BUTTON_POSITIVE);
                if (button != null) {
                    button.setFocusable(true);
                    button.setFocusableInTouchMode(true);
                    button.requestFocus();
                }
            }
        });

        synchronized (rundownDialogs) {
            try {
                alert.show();
                rundownDialogs.add(this);
            } catch (Throwable t) {
                LimeLog.warn(LogSubsystem.UI, "DIALOG_SHOW_FAILED",
                        "AlertDialog show skipped due to invalid window token", t);
            }
        }
    }
}
