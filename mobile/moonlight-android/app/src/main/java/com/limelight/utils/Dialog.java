package com.limelight.utils;

import android.app.Activity;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.DialogInterface;
import android.os.Build;
import android.text.TextUtils;
import android.view.LayoutInflater;
import android.view.View;
import android.widget.Button;
import android.widget.ImageView;
import android.widget.TextView;
import android.widget.Toast;

import androidx.annotation.Nullable;
import androidx.appcompat.app.AlertDialog;

import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.diagnostics.LogSubsystem;

import java.util.ArrayList;

public class Dialog implements Runnable {
    private final String title;
    private final String message;
    @Nullable
    private final String diagnostics;
    private final Activity activity;
    @Nullable
    private final Runnable runOnDismiss;
    @Nullable
    private final Runnable onReconnect;
    private final boolean recoveryMode;

    private AlertDialog alert;

    private static final ArrayList<Dialog> rundownDialogs = new ArrayList<>();

    private Dialog(Activity activity, String title, String message, @Nullable Runnable runOnDismiss) {
        this(activity, title, message, null, runOnDismiss, null, false);
    }

    private Dialog(
            Activity activity,
            String title,
            String message,
            @Nullable String diagnostics,
            @Nullable Runnable runOnDismiss,
            @Nullable Runnable onReconnect,
            boolean recoveryMode
    ) {
        this.activity = activity;
        this.title = title;
        this.message = message;
        this.diagnostics = diagnostics;
        this.runOnDismiss = runOnDismiss;
        this.onReconnect = onReconnect;
        this.recoveryMode = recoveryMode;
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

    public static void displayRecoveryDialog(
            Activity activity,
            String title,
            String summary,
            @Nullable String diagnostics,
            @Nullable Runnable onReconnect,
            @Nullable Runnable onClose
    ) {
        if (isActivityDead(activity)) {
            return;
        }
        activity.runOnUiThread(new Dialog(
                activity, title, summary, diagnostics, onClose, onReconnect, true));
    }

    private void dismissTracked() {
        synchronized (rundownDialogs) {
            rundownDialogs.remove(Dialog.this);
            safeDismiss(alert);
        }
    }

    private View buildRecoveryContentView() {
        Context themed = VibeDialogs.themed(activity);
        View content = LayoutInflater.from(themed)
                .inflate(R.layout.dialog_stream_recovery, null, false);

        View detailsSection = content.findViewById(R.id.streamRecoveryDetailsSection);
        if (TextUtils.isEmpty(diagnostics)) {
            detailsSection.setVisibility(View.GONE);
        } else {
            View toggle = content.findViewById(R.id.streamRecoveryDetailsToggle);
            ImageView chevron = content.findViewById(R.id.streamRecoveryDetailsChevron);
            View detailsContainer = content.findViewById(R.id.streamRecoveryDetailsContainer);
            TextView diagnosticsText = content.findViewById(R.id.streamRecoveryDiagnosticsText);
            View copyButton = content.findViewById(R.id.streamRecoveryCopyDetailsBtn);

            diagnosticsText.setText(diagnostics);
            detailsContainer.setVisibility(View.GONE);
            toggle.setOnClickListener(v -> {
                boolean expand = detailsContainer.getVisibility() != View.VISIBLE;
                detailsContainer.setVisibility(expand ? View.VISIBLE : View.GONE);
                chevron.setImageResource(expand
                        ? R.drawable.ic_vibe_chevron_up
                        : R.drawable.ic_vibe_chevron_down);
            });
            copyButton.setOnClickListener(v -> {
                ClipboardManager cm = (ClipboardManager) activity.getSystemService(Context.CLIPBOARD_SERVICE);
                if (cm != null) {
                    cm.setPrimaryClip(ClipData.newPlainText(
                            activity.getString(R.string.stream_recovery_technical_details),
                            diagnostics));
                    Toast.makeText(activity, R.string.stream_recovery_details_copied, Toast.LENGTH_SHORT).show();
                }
            });
        }
        return content;
    }

    @Override
    public void run() {
        if (isActivityDead(activity)) {
            return;
        }

        if (recoveryMode) {
            alert = VibeDialogs.builder(activity)
                    .setTitle(title)
                    .setMessage(message)
                    .setView(buildRecoveryContentView())
                    .create();
            alert.setCancelable(false);
            alert.setCanceledOnTouchOutside(false);

            if (onReconnect != null) {
                alert.setButton(AlertDialog.BUTTON_POSITIVE,
                        activity.getResources().getText(R.string.stream_recovery_reconnect),
                        (dialog, which) -> {
                            dismissTracked();
                            onReconnect.run();
                        });
                alert.setButton(AlertDialog.BUTTON_NEGATIVE,
                        activity.getResources().getText(R.string.stream_recovery_close),
                        (dialog, which) -> {
                            dismissTracked();
                            if (runOnDismiss != null) {
                                runOnDismiss.run();
                            }
                        });
            } else {
                alert.setButton(AlertDialog.BUTTON_POSITIVE,
                        activity.getResources().getText(R.string.stream_recovery_close),
                        (dialog, which) -> {
                            dismissTracked();
                            if (runOnDismiss != null) {
                                runOnDismiss.run();
                            }
                        });
            }
            alert.setButton(AlertDialog.BUTTON_NEUTRAL,
                    activity.getResources().getText(R.string.help),
                    (dialog, which) -> {
                        dismissTracked();
                        if (runOnDismiss != null) {
                            runOnDismiss.run();
                        }
                        HelpLauncher.launchTroubleshooting(activity);
                    });
        } else {
            alert = com.limelight.utils.VibeDialogs.builder(activity).create();
            alert.setTitle(title);
            alert.setMessage(message);
            alert.setCancelable(false);
            alert.setCanceledOnTouchOutside(false);

            alert.setButton(AlertDialog.BUTTON_POSITIVE, activity.getResources().getText(android.R.string.ok), new DialogInterface.OnClickListener() {
                public void onClick(DialogInterface dialog, int which) {
                    dismissTracked();
                    if (runOnDismiss != null) {
                        runOnDismiss.run();
                    }
                }
            });
            alert.setButton(AlertDialog.BUTTON_NEUTRAL, activity.getResources().getText(R.string.help), new DialogInterface.OnClickListener() {
                public void onClick(DialogInterface dialog, int which) {
                    dismissTracked();
                    if (runOnDismiss != null) {
                        runOnDismiss.run();
                    }
                    HelpLauncher.launchTroubleshooting(activity);
                }
            });
        }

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
