package com.limelight.preferences;

import android.content.Context;
import android.util.AttributeSet;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;
import androidx.preference.Preference;

import com.limelight.utils.HelpLauncher;

public class WebLauncherPreference extends Preference {
    private String url;

    public WebLauncherPreference(@NonNull Context context, @Nullable AttributeSet attrs, int defStyleAttr, int defStyleRes) {
        super(context, attrs, defStyleAttr, defStyleRes);
        initialize(attrs);
    }

    public WebLauncherPreference(@NonNull Context context, @Nullable AttributeSet attrs, int defStyleAttr) {
        super(context, attrs, defStyleAttr);
        initialize(attrs);
    }

    public WebLauncherPreference(@NonNull Context context, @Nullable AttributeSet attrs) {
        super(context, attrs);
        initialize(attrs);
    }

    private void initialize(AttributeSet attrs) {
        if (attrs == null) {
            throw new IllegalStateException("WebLauncherPreference must have attributes!");
        }

        int resource = attrs.getAttributeResourceValue(null, "url", 0);
        url = resource == 0 ? attrs.getAttributeValue(null, "url") : getContext().getString(resource);
        if (url == null) {
            throw new IllegalStateException("WebLauncherPreference must have 'url' attribute!");
        }
    }

    @Override
    public void onClick() {
        if (StreamPrefContract.KEY_SOFTWARE_RELEASE.equals(getKey())
                && getContext() instanceof android.app.Activity) {
            com.limelight.update.AppUpdatePromptHelper.checkManually((android.app.Activity) getContext());
            return;
        }
        HelpLauncher.launchUrl(getContext(), url);
    }
}
