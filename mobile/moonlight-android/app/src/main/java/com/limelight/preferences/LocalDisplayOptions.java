package com.limelight.preferences;

import android.app.Activity;
import android.content.Context;
import android.os.Build;
import android.util.DisplayMetrics;
import android.util.Size;
import android.view.Display;

import com.limelight.R;

/** The controller's physical display, independent of the host desktop and system bar insets. */
public final class LocalDisplayOptions {
    public final Size landscape;
    public final int fpsX100;

    @SuppressWarnings("deprecation")
    public LocalDisplayOptions(Activity activity) {
        Display display = activity.getWindowManager().getDefaultDisplay();
        DisplayMetrics metrics = new DisplayMetrics();
        display.getRealMetrics(metrics);
        int width = metrics.widthPixels;
        int height = metrics.heightPixels;
        float rate = display.getRefreshRate();
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            Display.Mode active = display.getMode();
            width = active.getPhysicalWidth();
            height = active.getPhysicalHeight();
            for (Display.Mode mode : display.getSupportedModes()) {
                if (mode.getPhysicalWidth() == width && mode.getPhysicalHeight() == height) {
                    rate = Math.max(rate, mode.getRefreshRate());
                }
            }
        }
        landscape = new Size(Math.max(width, height), Math.min(width, height));
        fpsX100 = Math.round(rate) * 100;
    }

    public Size orientedSize(boolean portrait) {
        return portrait ? new Size(landscape.getHeight(), landscape.getWidth()) : landscape;
    }

    public boolean matches(int width, int height) {
        return landscape.getWidth() == Math.max(width, height)
                && landscape.getHeight() == Math.min(width, height);
    }

    public String label(Context context, String value, boolean local) {
        return local ? context.getString(R.string.live_local_value, value) : value;
    }
}
