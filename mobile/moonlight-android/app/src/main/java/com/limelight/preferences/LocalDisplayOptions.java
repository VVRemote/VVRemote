package com.limelight.preferences;

import android.app.Activity;
import android.content.Context;
import android.graphics.Point;
import android.graphics.Rect;
import android.os.Build;
import android.util.DisplayMetrics;
import android.util.Size;
import android.view.Display;

import androidx.core.content.ContextCompat;

import com.limelight.R;

import java.util.ArrayList;
import java.util.List;

/** The controller's physical display, independent of the host desktop and system bar insets. */
public final class LocalDisplayOptions {
    public final Size landscape;
    public final int fpsX100;

    public LocalDisplayOptions(Activity activity) {
        this(ContextCompat.getDisplayOrDefault(activity));
    }

    LocalDisplayOptions(Display display) {
        int width, height;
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
        } else {
            Size size = legacyDisplayArea(display);
            width = size.getWidth();
            height = size.getHeight();
        }
        landscape = new Size(Math.max(width, height), Math.min(width, height));
        fpsX100 = Math.round(rate) * 100;
    }

    // Before API 23 the orientation and aspect-ratio checks use the area
    // available to apps, while the native resolution includes system bars.
    public static Point legacyAppSize(Display display) {
        Point size = new Point();
        display.getSize(size);
        return size;
    }

    private static Size legacyDisplayArea(Display display) {
        DisplayMetrics metrics = new DisplayMetrics();
        display.getRealMetrics(metrics);
        return new Size(metrics.widthPixels, metrics.heightPixels);
    }

    static Size cutoutArea(Activity activity, Display display) {
        // Cutout insets follow the current rotation. A split-screen window
        // must not turn into a new native resolution option.
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            Rect bounds = activity.getWindowManager().getMaximumWindowMetrics().getBounds();
            return new Size(bounds.width(), bounds.height());
        }
        return legacyDisplayArea(display);
    }

    static boolean supportsHdr10(Display display) {
        if (display == null || Build.VERSION.SDK_INT < Build.VERSION_CODES.N) return false;
        int[] types;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            types = display.getMode().getSupportedHdrTypes();
        } else {
            Display.HdrCapabilities caps = display.getHdrCapabilities();
            types = caps == null ? null : caps.getSupportedHdrTypes();
        }
        if (types == null) return false;
        for (int type : types) {
            if (type == Display.HdrCapabilities.HDR_TYPE_HDR10) return true;
        }
        return false;
    }

    public static List<Size> resolutions(Size current) {
        List<Size> sizes = new ArrayList<>();
        boolean portrait = current.getHeight() > current.getWidth();
        for (int[] s : new int[][]{{854, 480}, {1280, 720}, {1280, 800}, {1600, 900},
                {1920, 1080}, {1920, 1200}, {2560, 1440}, {2560, 1600}, {3840, 2160}}) {
            sizes.add(portrait ? new Size(s[1], s[0]) : new Size(s[0], s[1]));
        }
        if (!sizes.contains(current)) sizes.add(0, current);
        return sizes;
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
