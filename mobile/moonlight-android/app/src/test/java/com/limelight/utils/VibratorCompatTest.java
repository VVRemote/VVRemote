package com.limelight.utils;

import android.content.Context;
import android.os.VibrationEffect;
import android.os.Vibrator;
import android.os.VibratorManager;
import android.view.InputDevice;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertSame;
import static org.mockito.Mockito.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33)
public class VibratorCompatTest {
    @Test public void diagnosticsTargetTheSelectedDeviceWhileTouchUsesTheSystemMotor() {
        Context context = mock(Context.class);
        InputDevice input = mock(InputDevice.class);
        Vibrator phone = mock(Vibrator.class);
        Vibrator pad = mock(Vibrator.class);
        VibratorManager phoneManager = mock(VibratorManager.class);
        VibratorManager padManager = mock(VibratorManager.class);
        when(context.getSystemService(VibratorManager.class)).thenReturn(phoneManager);
        when(phoneManager.getDefaultVibrator()).thenReturn(phone);
        when(input.getVibratorManager()).thenReturn(padManager);
        when(padManager.getDefaultVibrator()).thenReturn(pad);

        assertSame(phone, VibratorCompat.systemVibrator(context));
        assertSame(pad, VibratorCompat.inputVibrator(input));
        assertNull(VibratorCompat.inputVibrator(null));
        VibratorCompat.continuousTest(pad, 220);
        verify(pad).vibrate(VibrationEffect.createWaveform(new long[]{1000}, new int[]{220}, 0));
        verifyNoInteractions(phone);
    }

    @Test @Config(sdk = 28)
    public void preManagerSystemServiceStillProvidesTouchFeedback() {
        Context context = mock(Context.class);
        Vibrator phone = mock(Vibrator.class);
        when(context.getSystemService(Vibrator.class)).thenReturn(phone);
        assertSame(phone, VibratorCompat.systemVibrator(context));
        VibratorCompat.pulse(phone, 20, 127);
        verify(phone).vibrate(VibrationEffect.createOneShot(20, 127));
    }

    @Test public void keyboardAndSimpleDiagnosticUseDefaultAmplitude() {
        Vibrator motor = mock(Vibrator.class);
        VibratorCompat.pulse(motor, 100);
        VibratorCompat.pulse(motor, 1000);
        verify(motor).vibrate(VibrationEffect.createOneShot(100, VibrationEffect.DEFAULT_AMPLITUDE));
        verify(motor).vibrate(VibrationEffect.createOneShot(1000, VibrationEffect.DEFAULT_AMPLITUDE));
    }
}
