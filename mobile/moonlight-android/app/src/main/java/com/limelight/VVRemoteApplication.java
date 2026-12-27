package com.limelight;

import android.app.Application;

import com.limelight.diagnostics.CrashBreadcrumbInstaller;
import com.limelight.diagnostics.LogSubsystem;
import com.limelight.diagnostics.StartupCircuitBreaker;
import com.limelight.easytier.EasyTierController;
import com.limelight.easytier.MeshConnectionService;
import com.limelight.profiles.ProfilesManager;
import com.limelight.utils.UiHelper;

public class VVRemoteApplication extends Application {
    @Override
    public void onCreate() {
        if (getBaseContext() == null) {
            return;
        }
        super.onCreate();
        com.limelight.preferences.LanguagePreference.restore(this);
        UiHelper.applySavedNightMode(this);
        com.limelight.utils.VibeUiLifecycle.install(this);
        CrashBreadcrumbInstaller.install(this);
        StartupCircuitBreaker.checkAndApplyStartupGuard(this);

        if (!ProfilesManager.getInstance().migrateLegacyDefaults(this)) {
            LimeLog.error(LogSubsystem.STORAGE, "STREAM_DEFAULTS_MIGRATION",
                    "Could not import the previously active stream settings", null);
        }
        MeshConnectionService.install(this);
        EasyTierController.getInstance(this).syncAsync(false);
        com.limelight.update.AppUpdatePromptHelper.install(this);
    }
}
