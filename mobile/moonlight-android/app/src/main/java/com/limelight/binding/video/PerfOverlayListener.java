package com.limelight.binding.video;

import android.content.Context;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

public interface PerfOverlayListener {
    void onPerfUpdate(final String text);
    default void onStreamQuality(long handle, int warning) {}

    default void onPerfSnapshot(
            @Nullable Context fallbackContext,
            @NonNull VideoPerfHudFormatter.PerfHudSnapshot snapshot
    ) {
        if (fallbackContext != null) {
            onPerfUpdate(snapshot.format(fallbackContext));
        }
    }
}
