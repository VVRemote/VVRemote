package com.limelight.utils;

import android.content.Context;
import android.media.AudioAttributes;
import android.os.Build;
import android.os.VibrationEffect;
import android.os.Vibrator;
import android.os.VibratorManager;
import android.view.InputDevice;

import androidx.annotation.Nullable;
import androidx.core.content.ContextCompat;

/** Local touch feedback and the device diagnostics screen. */
public final class VibratorCompat {
    private VibratorCompat() {}

    @Nullable
    public static Vibrator systemVibrator(Context context) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            VibratorManager manager = context.getSystemService(VibratorManager.class);
            if (manager != null) return manager.getDefaultVibrator();
        }
        return ContextCompat.getSystemService(context, Vibrator.class);
    }

    @Nullable
    public static Vibrator inputVibrator(@Nullable InputDevice device) {
        if (device == null) return null;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            VibratorManager manager = device.getVibratorManager();
            return manager != null ? manager.getDefaultVibrator() : null;
        }
        return device.getVibrator();
    }

    public static void pulse(@Nullable Vibrator vibrator, long durationMs) {
        pulse(vibrator, durationMs, VibrationEffect.DEFAULT_AMPLITUDE);
    }

    public static void pulse(@Nullable Vibrator vibrator, long durationMs, int amplitude) {
        if (vibrator == null) return;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            vibrator.vibrate(VibrationEffect.createOneShot(durationMs, amplitude));
        } else {
            vibrator.vibrate(durationMs);
        }
    }

    public static void continuousTest(Vibrator vibrator, int amplitude) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            vibrator.vibrate(VibrationEffect.createWaveform(new long[]{1000}, new int[]{amplitude}, 0));
        } else {
            // Android 5–7 can only approximate amplitude with a 20 ms duty cycle.
            long period = 20;
            long onTime = (long) ((amplitude / 255.0) * period);
            AudioAttributes attributes = new AudioAttributes.Builder()
                    .setUsage(AudioAttributes.USAGE_GAME).build();
            vibrator.vibrate(new long[]{0, onTime, period - onTime}, 0, attributes);
        }
    }
}
