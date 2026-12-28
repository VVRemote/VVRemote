package com.limelight.preferences;

import static com.limelight.utils.ServerHelper.getActiveDisplay;

import android.content.res.Configuration;
import android.os.Build;
import android.os.Bundle;
import android.view.Display;
import android.view.DisplayCutout;
import android.view.MenuItem;
import android.view.WindowInsets;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;
import androidx.appcompat.app.AppCompatActivity;
import androidx.fragment.app.Fragment;

import com.limelight.R;
import com.limelight.utils.UiHelper;
import com.limelight.utils.VibeMotionHelper;

import java.util.Objects;

public class StreamSettings extends AppCompatActivity {
    private PreferenceConfiguration previousPrefs;
    private int previousDisplayPixelCount;
    private int previousOrientation;

    private StreamSettingsFragment prefsFragment;
    @Nullable
    private VibeStreamSettingsCardsHelper cardsHelper;

    // Android 9 cutout cache before Display.getCutout() was introduced in Android 10
    static DisplayCutout displayCutoutP;

    private void updatePreviousDisplayPixelCount() {
        previousOrientation = getResources().getConfiguration().orientation;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            Display.Mode mode = getActiveDisplay(StreamSettings.this, previousPrefs).getMode();
            previousDisplayPixelCount = mode.getPhysicalWidth() * mode.getPhysicalHeight();
        }
    }

    void onPreferencesInitialized() {
        if (cardsHelper != null) {
            cardsHelper.syncDrawerLinks();
        }
    }

    void reloadSettings() {
        updatePreviousDisplayPixelCount();
        prefsFragment = new StreamSettingsFragment();
        getSupportFragmentManager().beginTransaction().replace(
                R.id.stream_settings, prefsFragment
        ).commitAllowingStateLoss();
        if (cardsHelper != null) {
            cardsHelper.syncAllControlsFromPrefs();
        }
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        String pc = com.limelight.profiles.DeviceStreamSettings.deviceId(this);
        if (pc != null && com.limelight.profiles.DeviceStreamSettings.storage(this, pc) == null) {
            finish();
            return;
        }
        previousPrefs = PreferenceConfiguration.readPreferences(this);
        UiHelper.setLocale(this);
        setContentView(R.layout.activity_stream_settings);
        UiHelper.notifyNewRootView(this);
        UiHelper.wireStandardHeaderActions(this);
        setTitle(R.string.vibe_title_stream_settings);
        com.limelight.profiles.DeviceStreamSettings.bindScope(this);

        UiHelper.applyResponsiveLandscapeContainerRes(
                this,
                findViewById(R.id.vibeStreamSettingsContainer),
                R.dimen.vibe_settings_max_width
        );
        updatePreviousDisplayPixelCount();

        Fragment existing = getSupportFragmentManager().findFragmentById(R.id.stream_settings);
        if (savedInstanceState != null && existing instanceof StreamSettingsFragment) {
            prefsFragment = (StreamSettingsFragment) existing;
        } else {
            reloadSettings();
        }

        cardsHelper = new VibeStreamSettingsCardsHelper(
                this,
                () -> prefsFragment,
                () -> {
                    if (prefsFragment != null && prefsFragment.isAdded()) {
                        prefsFragment.syncFromSharedPreferencesInPlace();
                    }
                }
        );
        cardsHelper.attach();
        if (pc == null) {
            VibeMotionHelper.animateTabArrival(this, R.id.vibeNavTabSettings,
                    findViewById(R.id.vibeStreamSettingsContainer));
        }
    }

    @Override
    protected void onResume() {
        super.onResume();
        if (UiHelper.recreateIfNightModeStale(this)) {
            return;
        }
        if (cardsHelper != null) {
            cardsHelper.syncAllControlsFromPrefs();
        }
    }

    @Override
    protected void onDestroy() {
        if (cardsHelper != null) {
            cardsHelper.detach();
            cardsHelper = null;
        }
        super.onDestroy();
    }

    @Override
    public boolean onOptionsItemSelected(@NonNull MenuItem item) {
        if (item.getItemId() == android.R.id.home) {
            onBackPressed();
            return true;
        }
        return super.onOptionsItemSelected(item);
    }

    @Override
    public void onAttachedToWindow() {
        super.onAttachedToWindow();

        if (Build.VERSION.SDK_INT == Build.VERSION_CODES.P) {
            WindowInsets insets = getWindow().getDecorView().getRootWindowInsets();
            if (insets != null) {
                DisplayCutout cutout = insets.getDisplayCutout();
                if (cutout != null && !Objects.equals(displayCutoutP, cutout)) {
                    displayCutoutP = cutout;
                    reloadSettings();
                }
            }
        }
    }

    @Override
    public void onConfigurationChanged(Configuration newConfig) {
        super.onConfigurationChanged(newConfig);

        if (UiHelper.handleConfigurationChangedRes(
                this,
                newConfig,
                findViewById(R.id.vibeStreamSettingsContainer),
                R.dimen.vibe_settings_max_width
        )) {
            return;
        }

        boolean orientationChanged = newConfig.orientation != previousOrientation;
        boolean modePixelsChanged = false;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            Display.Mode mode = getActiveDisplay(StreamSettings.this, previousPrefs).getMode();
            modePixelsChanged = mode.getPhysicalWidth() * mode.getPhysicalHeight() != previousDisplayPixelCount;
        }
        if (orientationChanged) {
            recreate();
            return;
        }
        if (modePixelsChanged) {
            reloadSettings();
        }
    }

    @Override
    public void onBackPressed() {
        finish();
        if (com.limelight.profiles.DeviceStreamSettings.deviceId(this) == null) {
            VibeMotionHelper.applyTabFinishTransition(this);
        }
    }
}
