package com.limelight.update;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;

/** Cancels an in-flight background APK update download from the status-bar notification action. */
public final class AppUpdateCancelReceiver extends BroadcastReceiver {
    public static final String ACTION_CANCEL_UPDATE = "com.limelight.update.ACTION_CANCEL_UPDATE";

    @Override
    public void onReceive(Context context, Intent intent) {
        if (intent != null && ACTION_CANCEL_UPDATE.equals(intent.getAction())) {
            AppUpdatePromptHelper.cancelActiveBackgroundDownload(context);
        }
    }
}
