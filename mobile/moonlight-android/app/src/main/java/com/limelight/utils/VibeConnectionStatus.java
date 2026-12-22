package com.limelight.utils;

import android.content.Context;
import android.text.TextUtils;
import android.view.LayoutInflater;
import android.view.View;
import android.widget.TextView;
import com.limelight.R;

/** The same status row is used inside a modal and above the video surface. */
public final class VibeConnectionStatus {
    private VibeConnectionStatus() {}

    public static View create(Context context, CharSequence title, CharSequence message, boolean overlay) {
        View row = LayoutInflater.from(VibeDialogs.themed(context)).inflate(R.layout.vibe_connection_status, null, false);
        TextView heading = row.findViewById(R.id.vibeConnectionTitle);
        heading.setText(title);
        heading.setVisibility(TextUtils.isEmpty(title) ? View.GONE : View.VISIBLE);
        update(row, message);
        if (overlay) {
            row.setElevation(8 * row.getResources().getDisplayMetrics().density);
        }
        return row;
    }

    public static void update(View row, CharSequence message) {
        TextView detail = row.findViewById(R.id.vibeConnectionMessage);
        detail.setVisibility(TextUtils.isEmpty(message) ? View.GONE : View.VISIBLE);
        if (!TextUtils.equals(detail.getText(), message)) detail.setText(message);
    }
}
