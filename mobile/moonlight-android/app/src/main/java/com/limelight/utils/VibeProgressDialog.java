package com.limelight.utils;

import android.app.Activity;
import android.graphics.Color;
import android.graphics.drawable.ColorDrawable;
import android.util.DisplayMetrics;
import android.view.View;
import android.view.ViewGroup;
import android.view.Window;
import android.view.WindowManager;
import com.limelight.R;

/** One progress window per activity. An old request can only dismiss its own window. */
public final class VibeProgressDialog {
    private final Activity owner;
    private volatile boolean dismissed;
    private android.app.Dialog dialog;
    private View status;
    private Runnable returnBars;

    private VibeProgressDialog(Activity owner) { this.owner = owner; }

    public static VibeProgressDialog show(Activity owner, String title, String message, boolean finishOnCancel) {
        VibeProgressDialog progress = new VibeProgressDialog(owner);
        owner.runOnUiThread(() -> progress.open(title, message, finishOnCancel, null));
        return progress;
    }

    public static VibeProgressDialog showCancelable(
            Activity owner,
            String title,
            String message,
            Runnable onCancel
    ) {
        VibeProgressDialog progress = new VibeProgressDialog(owner);
        owner.runOnUiThread(() -> progress.open(title, message, false, onCancel));
        return progress;
    }

    public static void dismissFor(Activity owner) {
        owner.runOnUiThread(() -> {
            Object active = owner.getWindow().getDecorView().getTag(R.id.vibeConnectionStatus);
            if (active instanceof VibeProgressDialog) ((VibeProgressDialog) active).dismiss();
        });
    }

    private void open(String title, String message, boolean finishOnCancel, Runnable onCancel) {
        if (dismissed || owner.isFinishing() || owner.isDestroyed()) return;
        dismissFor(owner);
        View decor = owner.getWindow().getDecorView();
        dialog = new android.app.Dialog(owner, R.style.VibeProgressDialogTheme);
        status = VibeConnectionStatus.create(owner, title, message, false);
        dialog.setContentView(status);
        boolean allowCancel = finishOnCancel || onCancel != null;
        dialog.setCancelable(allowCancel);
        dialog.setCanceledOnTouchOutside(false);
        if (allowCancel) {
            View cancel = status.findViewById(R.id.vibeConnectionCancel);
            cancel.setVisibility(View.VISIBLE);
            cancel.setOnClickListener(v -> dialog.cancel());
            dialog.setOnCancelListener(d -> {
                if (onCancel != null) {
                    onCancel.run();
                } else if (!dismissed && !owner.isFinishing() && !owner.isDestroyed()) {
                    owner.finish();
                }
            });
        }
        dialog.setOnDismissListener(d -> {
            dismissed = true;
            if (decor.getTag(R.id.vibeConnectionStatus) == this) {
                decor.setTag(R.id.vibeConnectionStatus, null);
                if (returnBars != null) returnBars.run();
            }
            returnBars = null;
        });
        Window window = dialog.getWindow();
        if (window != null) {
            window.setBackgroundDrawable(new ColorDrawable(Color.TRANSPARENT));
            DisplayMetrics metrics = owner.getResources().getDisplayMetrics();
            int width = Math.min(Math.round(360 * metrics.density), metrics.widthPixels - Math.round(32 * metrics.density));
            if (width > 0) window.setLayout(width, ViewGroup.LayoutParams.WRAP_CONTENT);
        }
        try {
            dialog.show();
            decor.setTag(R.id.vibeConnectionStatus, this);
        } catch (WindowManager.BadTokenException closing) {
            dismissed = true;
        }
    }

    public void setMessage(String message) {
        owner.runOnUiThread(() -> {
            if (!dismissed && status != null && !owner.isDestroyed()) VibeConnectionStatus.update(status, message);
        });
    }

    public boolean isShowing() {
        return !dismissed && dialog != null && dialog.isShowing();
    }

    public void setPrivacyRecovery(Runnable action) {
        if (!isShowing()) return;
        View button = status.findViewById(R.id.vibePrivacyRecovery);
        button.setVisibility(action == null ? View.GONE : View.VISIBLE);
        button.setOnClickListener(action == null ? null : v -> action.run());
    }

    /** The connecting dialog has a separate window, including its own inset controls. */
    public void useImmersiveWindow(Runnable onReturn) {
        if (dismissed || dialog == null || dialog.getWindow() == null) return;
        returnBars = onReturn;
        Window window = dialog.getWindow();
        View decor = window.getDecorView();
        decor.postOnAnimation(() -> {
            if (dismissed || !dialog.isShowing()) return;
            var controller = androidx.core.view.WindowCompat.getInsetsController(window,decor);
            controller.setSystemBarsBehavior(
                    androidx.core.view.WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
            controller.hide(androidx.core.view.WindowInsetsCompat.Type.systemBars());
        });
    }

    public void dismiss() {
        dismissed = true;
        owner.runOnUiThread(() -> {
            if (dialog != null && dialog.isShowing()) dialog.dismiss();
        });
    }
}
