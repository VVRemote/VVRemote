package com.limelight.binding.input.virtual_controller;

import android.content.Context;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.os.VibrationEffect;
import android.os.Vibrator;
import android.util.DisplayMetrics;
import android.view.View;
import android.widget.Button;
import android.widget.FrameLayout;
import android.widget.Toast;

import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.binding.input.ControllerHandler;
import com.limelight.preferences.PreferenceConfiguration;

import java.util.ArrayList;
import java.util.List;

public class VirtualController {
    public static class ControllerInputContext {
        public int inputMap = 0;
        public byte leftTrigger = 0x00;
        public byte rightTrigger = 0x00;
        public short rightStickX = 0x0000;
        public short rightStickY = 0x0000;
        public short leftStickX = 0x0000;
        public short leftStickY = 0x0000;

        public boolean isNeutral() {
            return inputMap == 0
                    && leftTrigger == 0
                    && rightTrigger == 0
                    && rightStickX == 0
                    && rightStickY == 0
                    && leftStickX == 0
                    && leftStickY == 0;
        }

        public void reset() {
            inputMap = 0;
            leftTrigger = 0;
            rightTrigger = 0;
            rightStickX = 0;
            rightStickY = 0;
            leftStickX = 0;
            leftStickY = 0;
        }
    }

    public enum ControllerMode {
        Active,
        MoveButtons,
        ResizeButtons,
        DisableEnableButtons
    }

    private static final boolean _PRINT_DEBUG_INFORMATION = false;

    private final ControllerHandler controllerHandler;
    private final Context context;
    private final Handler handler;

    private final Runnable delayedRetransmitRunnable = new Runnable() {
        @Override
        public void run() {
            sendControllerInputContextInternal();
        }
    };

    private FrameLayout frame_layout;

    ControllerMode currentMode = ControllerMode.Active;
    ControllerInputContext inputContext = new ControllerInputContext();

    private final Button buttonConfigure;
    private final List<VirtualControllerElement> elements = new ArrayList<>();
    private final Vibrator vibrator;
    private final VibrationEffect defaultVibrationEffect;

    // Pre-resolved render & feedback style snapshot so 120Hz onDraw never touches SharedPreferences
    private boolean officialStyle;
    private boolean squareButtons;
    private int deckInset;
    private int oscOpacity = 90;
    private int freeStickOpacity = 20;
    private boolean oscVibrateEnabled;
    private long lastVibrateElapsedMs = 0L;

    public VirtualController(final ControllerHandler controllerHandler, FrameLayout layout, final Context context) {
        this.controllerHandler = controllerHandler;
        this.frame_layout = layout;
        this.context = context;
        this.handler = new Handler(Looper.getMainLooper());
        reloadRenderPreferences();

        this.vibrator = (Vibrator) context.getSystemService(Context.VIBRATOR_SERVICE);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            defaultVibrationEffect = VibrationEffect.createOneShot(10, VibrationEffect.DEFAULT_AMPLITUDE);
        } else {
            defaultVibrationEffect = null;
        }

        buttonConfigure = new Button(context);
        buttonConfigure.setAlpha(0.25f);
        buttonConfigure.setFocusable(false);
        buttonConfigure.setBackgroundResource(R.drawable.ic_settings);
        buttonConfigure.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                String message;

                if (currentMode == ControllerMode.Active) {
                    currentMode = ControllerMode.DisableEnableButtons;
                    showElements();
                    message = context.getString(R.string.configuration_mode_disable_enable_buttons);
                } else if (currentMode == ControllerMode.DisableEnableButtons) {
                    currentMode = ControllerMode.MoveButtons;
                    showEnabledElements();
                    message = context.getString(R.string.configuration_mode_move_buttons);
                } else if (currentMode == ControllerMode.MoveButtons) {
                    currentMode = ControllerMode.ResizeButtons;
                    message = context.getString(R.string.configuration_mode_resize_buttons);
                } else {
                    currentMode = ControllerMode.Active;
                    VirtualControllerConfigurationLoader.saveProfile(VirtualController.this, context);
                    message = context.getString(R.string.configuration_mode_exiting);
                }

                Toast.makeText(context, message, Toast.LENGTH_SHORT).show();
                buttonConfigure.invalidate();
                for (VirtualControllerElement element : elements) {
                    element.invalidate();
                }
            }
        });
    }

    public void reloadRenderPreferences() {
        PreferenceConfiguration cfg = PreferenceConfiguration.readPreferences(context);
        this.officialStyle = cfg.enableOnScreenStyleOfficial;
        this.squareButtons = cfg.enableKeyboardSquare;
        this.oscOpacity = cfg.oscOpacity;
        this.freeStickOpacity = cfg.enableNewAnalogStickOpacity;
        this.oscVibrateEnabled = cfg.vibrateOsc;
    }

    public boolean isOfficialStyle() {
        return officialStyle;
    }

    public boolean isSquareButtons() {
        return squareButtons;
    }

    public int getOscOpacity() {
        return oscOpacity;
    }

    public int getFreeStickOpacity() {
        return freeStickOpacity;
    }

    Handler getHandler() {
        return handler;
    }

    /**
     * Cancels 25/50/75ms OSC delayed retransmits and flushes a single neutral OSC controller state
     * if any virtual button, trigger, or stick was non-neutral, without touching physical gamepads.
     */
    public void neutralizeAndCancelRetransmits() {
        handler.removeCallbacks(delayedRetransmitRunnable);
        boolean wasNonNeutral = !inputContext.isNeutral();
        inputContext.reset();
        for (VirtualControllerElement element : elements) {
            if (element.isPressed()) {
                element.setPressed(false);
                element.invalidate();
            }
            if (element instanceof DigitalPad) {
                ((DigitalPad) element).resetNeutralState();
            } else if (element instanceof DigitalButton) {
                ((DigitalButton) element).cancelPendingCallbacks();
            } else if (element instanceof AnalogStick) {
                ((AnalogStick) element).resetNeutralState();
            } else if (element instanceof AnalogStickFree) {
                ((AnalogStickFree) element).resetNeutralState();
            }
        }
        if (wasNonNeutral) {
            sendControllerInputContextInternal();
        }
    }

    public void hide() {
        neutralizeAndCancelRetransmits();
        for (VirtualControllerElement element : elements) {
            element.setVisibility(View.GONE);
        }
        buttonConfigure.setVisibility(View.GONE);
    }

    int deckInset() { return deckInset; }

    public void showInLayout(int inset) {
        deckInset = inset;
        refreshLayout();
        show();
        buttonConfigure.setVisibility(View.GONE);
    }

    public void setDeckMode(ControllerMode mode) {
        neutralizeAndCancelRetransmits();
        if (currentMode != ControllerMode.Active) VirtualControllerConfigurationLoader.saveProfile(this, context);
        currentMode = mode;
        if (mode == ControllerMode.DisableEnableButtons) showElements();
        else showEnabledElements();
        buttonConfigure.setVisibility(View.GONE);
        for (VirtualControllerElement e : elements) e.invalidate();
    }

    public void show() {
        reloadRenderPreferences();
        showEnabledElements();
        buttonConfigure.setVisibility(View.VISIBLE);
    }

    public int switchShowHide() {
        if (buttonConfigure.getVisibility() == View.VISIBLE) {
            hide();
            return 0;
        } else {
            show();
            return 1;
        }
    }

    public void showElements() {
        for (VirtualControllerElement element : elements) {
            element.setVisibility(View.VISIBLE);
        }
    }

    public void showEnabledElements() {
        for (VirtualControllerElement element : elements) {
            element.setVisibility(element.enabled ? View.VISIBLE : View.GONE);
        }
    }

    public void removeElements() {
        handler.removeCallbacks(delayedRetransmitRunnable);
        for (VirtualControllerElement element : elements) {
            frame_layout.removeView(element);
        }
        elements.clear();
        frame_layout.removeView(buttonConfigure);
    }

    public void setOpacity(int opacity) {
        this.oscOpacity = opacity;
        for (VirtualControllerElement element : elements) {
            element.setOpacity(opacity);
        }
    }

    public void addElement(VirtualControllerElement element, int x, int y, int width, int height) {
        elements.add(element);
        FrameLayout.LayoutParams layoutParams = new FrameLayout.LayoutParams(width, height);
        layoutParams.setMargins(x, y, 0, 0);
        frame_layout.addView(element, layoutParams);
    }

    public List<VirtualControllerElement> getElements() {
        return elements;
    }

    private static void _DBG(String text) {
        if (_PRINT_DEBUG_INFORMATION) {
            LimeLog.info("VirtualController: " + text);
        }
    }

    public void refreshLayout() {
        reloadRenderPreferences();
        removeElements();

        DisplayMetrics screen = context.getResources().getDisplayMetrics();
        int buttonSize = Math.round(Math.min(42f * screen.density,
                Math.max(32f * screen.density, screen.heightPixels * .055f)));
        FrameLayout.LayoutParams params = new FrameLayout.LayoutParams(buttonSize, buttonSize);
        params.leftMargin = 15;
        params.topMargin = 15;
        frame_layout.addView(buttonConfigure, params);

        VirtualControllerConfigurationLoader.createDefaultLayout(this, context);
        VirtualControllerConfigurationLoader.loadFromPreferences(this, context);
    }

    public ControllerMode getControllerMode() {
        return currentMode;
    }

    public ControllerInputContext getControllerInputContext() {
        return inputContext;
    }

    private void sendControllerInputContextInternal() {
        _DBG("INPUT_MAP + " + inputContext.inputMap);
        _DBG("LEFT_TRIGGER " + inputContext.leftTrigger);
        _DBG("RIGHT_TRIGGER " + inputContext.rightTrigger);
        _DBG("LEFT STICK X: " + inputContext.leftStickX + " Y: " + inputContext.leftStickY);
        _DBG("RIGHT STICK X: " + inputContext.rightStickX + " Y: " + inputContext.rightStickY);

        if (controllerHandler != null) {
            controllerHandler.reportOscState(
                    inputContext.inputMap,
                    inputContext.leftStickX,
                    inputContext.leftStickY,
                    inputContext.rightStickX,
                    inputContext.rightStickY,
                    inputContext.leftTrigger,
                    inputContext.rightTrigger
            );
        }
    }

    public void sendControllerInputContext(long vibrationDuration, int vibrationAmplitude) {
        handler.removeCallbacks(delayedRetransmitRunnable);

        sendControllerInputContextInternal();
        if (frame_layout != null && oscVibrateEnabled && vibrator != null) {
            long nowElapsed = SystemClock.elapsedRealtime();
            if (vibrationDuration > 0 || (nowElapsed - lastVibrateElapsedMs) >= 45L) {
                lastVibrateElapsedMs = nowElapsed;
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                    VibrationEffect effect = (vibrationDuration == 0)
                            ? defaultVibrationEffect
                            : VibrationEffect.createOneShot(vibrationDuration, vibrationAmplitude);
                    vibrator.vibrate(effect);
                } else {
                    vibrator.vibrate(vibrationDuration == 0 ? 10 : vibrationDuration);
                }
            }
        }
        handler.postDelayed(delayedRetransmitRunnable, 25);
        handler.postDelayed(delayedRetransmitRunnable, 50);
        handler.postDelayed(delayedRetransmitRunnable, 75);
    }

    public void sendControllerInputContext() {
        sendControllerInputContext(0, 0);
    }
}
