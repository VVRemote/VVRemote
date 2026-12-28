package com.limelight.utils;

import android.app.Activity;
import android.app.Application;
import android.content.ComponentCallbacks2;
import android.content.res.Configuration;
import android.os.Bundle;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;
import androidx.core.os.ConfigurationCompat;
import androidx.core.os.LocaleListCompat;

import com.limelight.Game;
import com.limelight.GameMenu;
import com.limelight.PcView;
import com.limelight.easytier.MeshConnectionService;
import com.limelight.preferences.LanguagePreference;
import com.limelight.update.AppUpdatePromptHelper;
import com.limelight.vibe.files.OpenApkActivity;

import java.util.Locale;
import java.util.concurrent.atomic.AtomicInteger;

/**
 * Process-wide UI lifecycle & configuration coordinator installed once in {@link com.limelight.VVRemoteApplication}:
 * - Restores in-app locale and saved night mode automatically for every Activity;
 * - Reconciles night-mode recreations on regular Activities without touching active {@link Game} streams;
 * - Tracks visible Activity count so background pollers pause automatically when no UI is visible;
 * - Refreshes ongoing foreground service notifications and live streaming drawers on locale/theme changes.
 */
public final class VibeUiLifecycle implements Application.ActivityLifecycleCallbacks, ComponentCallbacks2 {
    private static final AtomicInteger VISIBLE_ACTIVITIES = new AtomicInteger(0);
    private static volatile boolean installed = false;

    private final Application app;
    private String lastLocaleTag;
    private int lastNightMask;

    private VibeUiLifecycle(@NonNull Application app) {
        this.app = app;
        Configuration cfg = app.getResources().getConfiguration();
        this.lastLocaleTag = primaryLocaleTag(cfg);
        this.lastNightMask = cfg.uiMode & Configuration.UI_MODE_NIGHT_MASK;
    }

    public static void install(@NonNull Application app) {
        if (installed) return;
        installed = true;
        VibeUiLifecycle coordinator = new VibeUiLifecycle(app);
        app.registerActivityLifecycleCallbacks(coordinator);
        app.registerComponentCallbacks(coordinator);
    }

    public static boolean hasVisibleActivity() {
        return VISIBLE_ACTIVITIES.get() > 0;
    }

    private static boolean skipsLiveNightRecreate(@NonNull Activity activity) {
        return activity instanceof Game
                || activity instanceof ExternalDisplayControlActivity
                || activity instanceof OpenApkActivity;
    }

    @NonNull
    private static String primaryLocaleTag(@Nullable Configuration cfg) {
        if (cfg == null) return "";
        LocaleListCompat locales = ConfigurationCompat.getLocales(cfg);
        Locale loc = locales.isEmpty() ? Locale.getDefault() : locales.get(0);
        return loc != null ? loc.toLanguageTag() : "";
    }

    @Override
    public void onActivityCreated(@NonNull Activity activity, @Nullable Bundle savedInstanceState) {
        LanguagePreference.restore(activity);
        UiHelper.applySavedNightMode(activity);
    }

    @Override
    public void onActivityStarted(@NonNull Activity activity) {
        VISIBLE_ACTIVITIES.incrementAndGet();
    }

    @Override
    public void onActivityResumed(@NonNull Activity activity) {
        if (!skipsLiveNightRecreate(activity) && UiHelper.recreateIfNightModeStale(activity)) {
            return;
        }
        if (activity instanceof PcView) {
            AppUpdatePromptHelper.maybeAutoCheckOnHome(activity);
        }
    }

    @Override
    public void onActivityPaused(@NonNull Activity activity) {}

    @Override
    public void onActivityStopped(@NonNull Activity activity) {
        int cur;
        do {
            cur = VISIBLE_ACTIVITIES.get();
            if (cur <= 0) break;
        } while (!VISIBLE_ACTIVITIES.compareAndSet(cur, cur - 1));
    }

    @Override
    public void onActivitySaveInstanceState(@NonNull Activity activity, @NonNull Bundle outState) {}

    @Override
    public void onActivityDestroyed(@NonNull Activity activity) {}

    @Override
    public void onConfigurationChanged(@NonNull Configuration newConfig) {
        String nextLocale = primaryLocaleTag(newConfig);
        int nextNight = newConfig.uiMode & Configuration.UI_MODE_NIGHT_MASK;
        boolean localeChanged = !nextLocale.equals(lastLocaleTag);
        boolean nightChanged = nextNight != lastNightMask;
        lastLocaleTag = nextLocale;
        lastNightMask = nextNight;
        if (!localeChanged && !nightChanged) return;

        if (localeChanged) {
            MeshConnectionService.refreshNotificationIfRunning(app);
        }
        Game live = Game.getActiveSession();
        if (live != null && !live.isFinishing()) {
            live.runOnUiThread(() -> {
                if (live.gameMenuCallbacks instanceof GameMenu) {
                    ((GameMenu) live.gameMenuCallbacks).onConfigurationChanged();
                }
            });
        }
    }

    @Override
    public void onLowMemory() {}

    @Override
    public void onTrimMemory(int level) {}
}
