package com.limelight;

import android.content.DialogInterface;
import android.hardware.Sensor;
import android.media.AudioAttributes;
import android.os.Build;
import android.os.Bundle;
import android.os.VibrationEffect;
import android.os.Vibrator;
import android.view.InputDevice;
import android.view.MotionEvent;
import android.view.View;
import android.view.WindowManager;
import android.widget.Button;
import android.widget.FrameLayout;
import android.widget.SeekBar;
import android.widget.TextView;
import android.widget.Toast;

import androidx.annotation.Nullable;
import androidx.appcompat.app.AlertDialog;
import androidx.appcompat.app.AppCompatActivity;

import com.limelight.diagnostics.DiagnosticDialogHelper;
import com.limelight.utils.DeviceUtils;
import com.limelight.utils.UiHelper;

import java.util.ArrayList;
import java.util.List;
import java.util.Locale;

public class DebugInfoActivity extends AppCompatActivity implements View.OnClickListener {

    private TextView tx_gamepad_info;
    private Vibrator vibrator;
    private Button bt_vibrator;
    private final List<InputDevice> ids = new ArrayList<>();
    private Vibrator vibratorOnline;
    private Button bt_vibrator_value;
    private int simulatedAmplitude = 220;
    @Nullable
    private AlertDialog activeDialog;

    @Override
    protected void onCreate(@Nullable Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        UiHelper.setLocale(this);
        setContentView(R.layout.activity_axitest);
        UiHelper.notifyNewRootView(this);

        tx_gamepad_info = findViewById(R.id.tx_game_pad_info);
        TextView tx_content = findViewById(R.id.tx_content);
        bt_vibrator = findViewById(R.id.bt_vibrator);
        bt_vibrator_value = findViewById(R.id.bt_vibrator_value);

        vibrator = (Vibrator) this.getSystemService(VIBRATOR_SERVICE);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);

        String kernelVersion = System.getProperty("os.version");
        StringBuilder sb = new StringBuilder();
        sb.append(getString(R.string.debug_info_android_version)).append(DeviceUtils.getSDKVersionName());
        sb.append('\t').append(getString(R.string.debug_info_api_version)).append(Build.VERSION.SDK_INT);
        sb.append('\n').append(getString(R.string.debug_info_kernel_version)).append(kernelVersion);
        sb.append('\n').append(getString(R.string.debug_info_brand_model))
          .append(DeviceUtils.getManufacturer()).append("\t-\t").append(DeviceUtils.getModel());
        tx_content.setText(sb.toString());

        boolean hasVibrator = vibrator != null && vibrator.hasVibrator();
        String content = hasVibrator ? getString(R.string.debug_info_has_vibration_motor) : getString(R.string.debug_info_no_vibration_motor);
        bt_vibrator.setText(getString(R.string.debug_info_test_device_vibration, content));

        showSimlateAmp();
    }

    private void dismissActiveDialog() {
        if (activeDialog != null) {
            if (activeDialog.isShowing()) {
                activeDialog.dismiss();
            }
            activeDialog = null;
        }
    }

    private void showTrackedDialog(@Nullable AlertDialog dialog) {
        if (dialog == null) {
            return;
        }
        dismissActiveDialog();
        activeDialog = dialog;
        if (!dialog.isShowing()) {
            dialog.show();
        }
    }

    private void showSimlateAmp() {
        bt_vibrator_value.setText(getString(R.string.debug_info_vibration_amplitude, simulatedAmplitude));
    }

    private void cancleRumble() {
        if (vibratorOnline != null) {
            vibratorOnline.cancel();
        }
        if (vibrator != null) {
            vibrator.cancel();
        }
    }

    @Override
    public void onClick(View v) {
        if (v.getId() == R.id.bt_vibrator_cancle) {
            cancleRumble();
            return;
        }
        if (v.getId() == R.id.bt_export_diagnostics) {
            showUnifiedDiagnosticsDialog();
            return;
        }
        if (v.getId() == R.id.bt_vibrator) {
            if (vibrator == null || !vibrator.hasVibrator()) {
                Toast.makeText(this, getString(R.string.debug_info_no_vibrator), Toast.LENGTH_SHORT).show();
                return;
            }
            String[] titles = new String[]{getString(R.string.debug_info_simple_vibration), getString(R.string.debug_info_continuous_hd_vibration)};
            showTrackedDialog(com.limelight.utils.VibeDialogs.builder(this).setItems(titles, new DialogInterface.OnClickListener() {
                @Override
                public void onClick(DialogInterface dialog, int which) {
                    dialog.dismiss();
                    switch (which) {
                        case 0:
                            vibrator.vibrate(1000);
                            break;
                        case 1:
                            rumble(vibrator);
                            break;
                    }
                }
            }).setTitle(getString(R.string.debug_info_please_choose)).create());
            return;
        }

        if (v.getId() == R.id.bt_vibrator_gamepad) {
            if (ids.isEmpty()) {
                Toast.makeText(DebugInfoActivity.this, getString(R.string.debug_info_no_gamepad_detected), Toast.LENGTH_LONG).show();
                return;
            }
            String[] strings = new String[ids.size()];
            for (int i = 0; i < ids.size(); i++) {
                strings[i] = ids.get(i).getName();
            }
            showTrackedDialog(com.limelight.utils.VibeDialogs.builder(this).setItems(strings, new DialogInterface.OnClickListener() {
                @Override
                public void onClick(DialogInterface dialog, int which) {
                    dialog.dismiss();
                    if (which < 0 || which >= ids.size()) {
                        return;
                    }
                    final InputDevice targetDev = ids.get(which);
                    if (targetDev != null && targetDev.getVibrator().hasVibrator()) {
                        String[] titles = new String[]{getString(R.string.debug_info_simple_vibration), getString(R.string.debug_info_continuous_hd_vibration)};
                        showTrackedDialog(com.limelight.utils.VibeDialogs.builder(DebugInfoActivity.this).setItems(titles, new DialogInterface.OnClickListener() {
                            @Override
                            public void onClick(DialogInterface dialog, int which2) {
                                dialog.dismiss();
                                switch (which2) {
                                    case 0:
                                        targetDev.getVibrator().vibrate(1000);
                                        break;
                                    case 1:
                                        cancleRumble();
                                        vibratorOnline = targetDev.getVibrator();
                                        rumble(vibratorOnline);
                                        break;
                                }
                            }
                        }).setTitle(getString(R.string.debug_info_please_choose)).create());
                    } else {
                        Toast.makeText(DebugInfoActivity.this, getString(R.string.debug_info_no_vibrator), Toast.LENGTH_SHORT).show();
                    }
                }
            }).setTitle(getString(R.string.debug_info_please_choose)).create());
            return;
        }

        if (v.getId() == R.id.bt_update_gamepad) {
            updateGamePad();
            return;
        }

        if (v.getId() == R.id.bt_vibrator_value) {
            View paddedSeekContainer = createPaddedSeekBarContainer();
            AlertDialog dlg = com.limelight.utils.VibeDialogs.builder(this)
                    .setTitle(getString(R.string.debug_info_set_amplitude))
                    .setView(paddedSeekContainer)
                    .setPositiveButton(android.R.string.ok, null)
                    .create();
            showTrackedDialog(dlg);
        }
    }

    private void showUnifiedDiagnosticsDialog() {
        DiagnosticDialogHelper.showUnifiedReportDialogAsync(
                this,
                getString(R.string.debug_export_diagnostics),
                true,
                dialog -> {
                    dismissActiveDialog();
                    activeDialog = dialog;
                });
    }

    private View createPaddedSeekBarContainer() {
        FrameLayout container = new FrameLayout(this);
        int padH = Math.round(UiHelper.dpToPx(this, 24));
        int padV = Math.round(UiHelper.dpToPx(this, 18));
        container.setPadding(padH, padV, padH, padV);

        SeekBar mSeekBar = new SeekBar(this);
        mSeekBar.setMax(255);
        mSeekBar.setProgress(simulatedAmplitude);
        mSeekBar.setOnSeekBarChangeListener(new SeekBar.OnSeekBarChangeListener() {
            @Override
            public void onProgressChanged(SeekBar seekBar, int progress, boolean fromUser) {
                simulatedAmplitude = progress;
                showSimlateAmp();
            }

            @Override
            public void onStartTrackingTouch(SeekBar seekBar) {}

            @Override
            public void onStopTrackingTouch(SeekBar seekBar) {}
        });
        container.addView(mSeekBar, new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.WRAP_CONTENT));
        return container;
    }

    private void rumble(Vibrator vibrator) {
        if (vibrator == null) {
            return;
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            vibrator.vibrate(VibrationEffect.createWaveform(new long[]{1000}, new int[]{simulatedAmplitude}, 0));
        } else {
            long pwmPeriod = 20;
            long onTime = (long) ((simulatedAmplitude / 255.0) * pwmPeriod);
            long offTime = pwmPeriod - onTime;
            AudioAttributes audioAttributes = new AudioAttributes.Builder()
                    .setUsage(AudioAttributes.USAGE_GAME)
                    .build();
            vibrator.vibrate(new long[]{0, onTime, offTime}, 0, audioAttributes);
        }
    }

    @Override
    protected void onDestroy() {
        dismissActiveDialog();
        cancleRumble();
        super.onDestroy();
    }

    private void updateGamePad() {
        ids.clear();
        StringBuilder sb = new StringBuilder();
        sb.append('\n');
        int[] deviceIds = InputDevice.getDeviceIds();
        for (int deviceId : deviceIds) {
            InputDevice dev = InputDevice.getDevice(deviceId);
            if (dev == null) {
                continue;
            }
            int sources = dev.getSources();
            if (((sources & InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD)
                    || ((sources & InputDevice.SOURCE_JOYSTICK) == InputDevice.SOURCE_JOYSTICK)) {
                if (getMotionRangeForJoystickAxis(dev, MotionEvent.AXIS_X) != null &&
                        getMotionRangeForJoystickAxis(dev, MotionEvent.AXIS_Y) != null) {
                    ids.add(dev);
                    sb.append(getString(R.string.debug_info_name)).append(dev.getName()).append('\n');
                    sb.append(getString(R.string.debug_info_sensors));
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                        StringBuilder sensor = new StringBuilder();
                        if (dev.getSensorManager().getDefaultSensor(Sensor.TYPE_ACCELEROMETER) != null) {
                            sensor.append(getString(R.string.debug_info_accelerometer));
                        }
                        if (dev.getSensorManager().getDefaultSensor(Sensor.TYPE_GYROSCOPE) != null) {
                            sensor.append(getString(R.string.debug_info_gyroscope));
                        }
                        if (sensor.length() == 0) {
                            sb.append(getString(R.string.debug_info_no_relevant_driver));
                        } else {
                            sb.append(sensor);
                        }
                        sb.append('\n');
                    } else {
                        sb.append(getString(R.string.debug_info_no_api_below_android12)).append('\n');
                    }
                    sb.append(getString(R.string.debug_info_vid_pid))
                      .append(dev.getVendorId()).append('_').append(dev.getProductId())
                      .append("\t    [")
                      .append(String.format(Locale.US, "%04x_%04x", dev.getVendorId(), dev.getProductId()))
                      .append("]\n");
                    sb.append(getString(R.string.debug_info_vibration))
                      .append(dev.getVibrator().hasVibrator()
                              ? getString(R.string.debug_info_supported)
                              : getString(R.string.debug_info_not_supported))
                      .append('\n');
                    sb.append(getString(R.string.debug_info_details)).append('\n');
                    sb.append(dev).append('\n');
                }
            }
        }
        tx_gamepad_info.setText(getString(R.string.debug_info_number_of_gamepads) + ids.size() + "\n" + sb);
    }

    private static InputDevice.MotionRange getMotionRangeForJoystickAxis(InputDevice dev, int axis) {
        InputDevice.MotionRange range = dev.getMotionRange(axis, InputDevice.SOURCE_JOYSTICK);
        if (range == null) {
            range = dev.getMotionRange(axis, InputDevice.SOURCE_GAMEPAD);
        }
        return range;
    }
}
