package com.limelight.binding.input.virtual_controller.keyboard;

import android.annotation.SuppressLint;
import androidx.appcompat.app.AlertDialog;
import android.content.Context;
import android.graphics.Color;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.os.Vibrator;
import android.util.DisplayMetrics;
import android.view.HapticFeedbackConstants;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.widget.Button;
import android.widget.FrameLayout;
import android.widget.Toast;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.Game;
import com.limelight.R;
import com.limelight.nvstream.NvConnection;
import com.limelight.preferences.PreferenceConfiguration;

import java.util.ArrayList;
import java.util.List;

public class KeyBoardController {

    public enum ControllerMode {
        Active,
        MoveButtons,
        ResizeButtons,
        DisableEnableButtons
    }

    public boolean shown = false;

    private final NvConnection conn;
    private final Context context;
    @NonNull
    private final PreferenceConfiguration prefConfig;
    @Nullable
    private final Game gameHost;
    private final Handler handler;
    private final FrameLayout frame_layout;

    ControllerMode currentMode = ControllerMode.Active;

    private final Button buttonConfigure;
    private final Button buttonClearAll;
    private final Button buttonAddKeys;

    private final Vibrator vibrator;
    private boolean squareButtons;
    private boolean keyboardVibrateEnabled;
    private boolean stickyModifierKey = true;

    private final List<keyBoardVirtualControllerElement> elements = new ArrayList<>();

    public KeyBoardController(final NvConnection conn, FrameLayout layout, final Context context) {
        this(
                conn,
                layout,
                context,
                (context instanceof Game && ((Game) context).getPrefConfig() != null)
                        ? ((Game) context).getPrefConfig()
                        : PreferenceConfiguration.readPreferences(context),
                (context instanceof Game) ? (Game) context : null
        );
    }

    @SuppressLint("ClickableViewAccessibility")
    public KeyBoardController(
            final NvConnection conn,
            FrameLayout layout,
            final Context context,
            @Nullable final PreferenceConfiguration prefConfig,
            @Nullable final Game gameHost
    ) {
        this.conn = conn;
        this.frame_layout = layout;
        this.context = context;
        this.gameHost = gameHost;
        this.prefConfig = prefConfig != null
                ? prefConfig
                : ((gameHost != null && gameHost.getPrefConfig() != null)
                ? gameHost.getPrefConfig()
                : PreferenceConfiguration.readPreferences(context));
        this.handler = new Handler(Looper.getMainLooper());
        this.vibrator = (Vibrator) context.getSystemService(Context.VIBRATOR_SERVICE);
        reloadRenderPreferences();

        buttonConfigure = new Button(context);
        buttonConfigure.setAlpha(0.5f);
        buttonConfigure.setFocusable(false);
        buttonConfigure.setBackgroundResource(R.drawable.ic_keyboard_setting);

        buttonConfigure.setOnLongClickListener(v -> {
            Toast.makeText(context, context.getString(R.string.keyboard_configure_movable), Toast.LENGTH_SHORT).show();
            buttonConfigure.setTag("movable");
            if (vibrator != null) {
                vibrator.vibrate(100);
            }
            return true;
        });

        buttonConfigure.setOnTouchListener(new View.OnTouchListener() {
            private float dX;
            private float dY;
            private float lastTouchX;
            private float lastTouchY;
            private boolean isMoving = false;

            @Override
            public boolean onTouch(View view, MotionEvent event) {
                if ("movable".equals(view.getTag())) {
                    switch (event.getAction()) {
                        case MotionEvent.ACTION_DOWN:
                            dX = view.getX() - event.getRawX();
                            dY = view.getY() - event.getRawY();
                            lastTouchX = event.getRawX();
                            lastTouchY = event.getRawY();
                            isMoving = false;
                            break;
                        case MotionEvent.ACTION_MOVE:
                            float newX = event.getRawX() + dX;
                            float newY = event.getRawY() + dY;
                            if (Math.abs(event.getRawX() - lastTouchX) > 5
                                    || Math.abs(event.getRawY() - lastTouchY) > 5) {
                                isMoving = true;
                            }
                            if (isMoving) {
                                newX = Math.max(0, Math.min(newX, frame_layout.getWidth() - view.getWidth()));
                                newY = Math.max(0, Math.min(newY, frame_layout.getHeight() - view.getHeight()));
                                view.setX(newX);
                                view.setY(newY);
                            }
                            break;
                        case MotionEvent.ACTION_UP:
                            view.setTag(null);
                            if (!isMoving) {
                                view.performClick();
                            }
                            break;
                    }
                    return true;
                }
                return false;
            }
        });

        buttonConfigure.setOnClickListener(v -> {
            String message;
            if (currentMode == ControllerMode.Active) {
                drainAndReleaseAllElements(true);
                currentMode = ControllerMode.DisableEnableButtons;
                showElements();
                showControlButtons(true);
                message = context.getString(R.string.configuration_mode_disable_enable_buttons);
            } else if (currentMode == ControllerMode.DisableEnableButtons) {
                currentMode = ControllerMode.MoveButtons;
                showEnabledElements();
                showControlButtons(false);
                message = context.getString(R.string.configuration_mode_move_buttons);
            } else if (currentMode == ControllerMode.MoveButtons) {
                currentMode = ControllerMode.ResizeButtons;
                message = context.getString(R.string.configuration_mode_resize_buttons);
            } else {
                currentMode = ControllerMode.Active;
                KeyBoardControllerConfigurationLoader.saveProfile(KeyBoardController.this, context);
                message = context.getString(R.string.configuration_mode_exiting);
            }
            Toast.makeText(context, message, Toast.LENGTH_SHORT).show();
            buttonConfigure.invalidate();
            for (keyBoardVirtualControllerElement element : elements) {
                element.invalidate();
            }
        });

        buttonClearAll = new Button(context);
        buttonClearAll.setBackgroundColor(Color.DKGRAY);
        buttonClearAll.setText(context.getString(R.string.keyboard_clear_all));
        buttonClearAll.setAlpha(0.7f);
        buttonClearAll.setVisibility(View.GONE);
        buttonClearAll.setOnClickListener(v -> {
            AlertDialog.Builder builder = com.limelight.utils.VibeDialogs.builder(context);
            builder.setTitle(context.getString(R.string.keyboard_clear_all_confirm_title));
            builder.setMessage(context.getString(R.string.keyboard_clear_all_confirm_message));
            builder.setPositiveButton(context.getString(R.string.yes), (dialog, which) -> {
                drainAndReleaseAllElements(true);
                for (keyBoardVirtualControllerElement element : elements) {
                    element.hidden = true;
                    element.setVisibility(View.GONE);
                }
                KeyBoardControllerConfigurationLoader.saveProfile(KeyBoardController.this, context);
                vibrate(KeyEvent.ACTION_DOWN);
            });
            builder.setNegativeButton(context.getString(R.string.no), null);
            builder.show();
        });

        buttonAddKeys = new Button(context);
        buttonAddKeys.setBackgroundColor(Color.DKGRAY);
        buttonAddKeys.setText(context.getString(R.string.keyboard_add_keys));
        buttonAddKeys.setAlpha(0.7f);
        buttonAddKeys.setVisibility(View.GONE);
        buttonAddKeys.setOnClickListener(v -> KeyBoardAddKeysDialogHelper.showKeySelectionDialog(
                KeyBoardController.this, context, conn, stickyModifierKey));

        refreshLayout();
    }

    @NonNull
    public PreferenceConfiguration getPrefConfig() {
        return prefConfig;
    }

    @Nullable
    public Game getGameHost() {
        return gameHost;
    }

    public void reloadRenderPreferences() {
        this.squareButtons = prefConfig.enableKeyboardSquare;
        this.keyboardVibrateEnabled = prefConfig.enableKeyboardVibrate;
        this.stickyModifierKey = prefConfig.stickyModifierKey;
    }

    public boolean isSquareButtons() {
        return squareButtons;
    }

    Handler getHandler() {
        return handler;
    }

    void recordDirectCustomVkEvent(short wireVk, byte flags, boolean down) {
        if (gameHost != null) {
            gameHost.recordDirectCustomVkEvent(wireVk, flags, down);
        }
    }

    /**
     * Releases all active, sticky-locked, or {@code MR+} self-locked virtual keyboard/mouse
     * elements during Sidebar open, PiP entry, rotation, hide, backgrounding, or teardown.
     */
    public void drainAndReleaseAllElements(boolean emitRelease) {
        for (keyBoardVirtualControllerElement element : elements) {
            if (element instanceof KeyBoardDigitalButton) {
                ((KeyBoardDigitalButton) element).releaseLatchedOrPressedState(emitRelease);
            } else if (element != null) {
                element.setPressed(false);
            }
        }
    }

    public void hide(boolean temporary) {
        drainAndReleaseAllElements(true);
        for (keyBoardVirtualControllerElement element : elements) {
            element.setVisibility(View.GONE);
        }
        showControlButtons(false);
        currentMode = ControllerMode.Active;
        buttonConfigure.setVisibility(View.GONE);
        if (!temporary) {
            shown = false;
        }
    }

    public void hide() {
        hide(false);
    }

    public void show() {
        reloadRenderPreferences();
        showEnabledElements();
        buttonConfigure.setVisibility(View.VISIBLE);
        shown = true;
    }

    void setDeckMode(ControllerMode mode) {
        drainAndReleaseAllElements(true);
        if (currentMode != ControllerMode.Active) KeyBoardControllerConfigurationLoader.saveProfile(this, context);
        currentMode = mode;
        showControlButtons(false);
        buttonConfigure.setVisibility(View.GONE);
        showEnabledElements();
        for (keyBoardVirtualControllerElement e : elements) e.invalidate();
    }

    void addKeys() {
        drainAndReleaseAllElements(true);
        KeyBoardAddKeysDialogHelper.showKeySelectionDialog(this, context, conn, stickyModifierKey);
    }

    public void showElements() {
        for (keyBoardVirtualControllerElement element : elements) {
            if (currentMode == ControllerMode.DisableEnableButtons) {
                element.setVisibility(element.hidden ? View.GONE : View.VISIBLE);
            } else {
                element.setVisibility((element.hidden || !element.enabled) ? View.GONE : View.VISIBLE);
            }
        }
    }

    public void showEnabledElements() {
        for (keyBoardVirtualControllerElement element : elements) {
            if (currentMode == ControllerMode.DisableEnableButtons) {
                element.setVisibility(element.hidden ? View.GONE : View.VISIBLE);
            } else {
                element.setVisibility((!element.hidden && element.enabled) ? View.VISIBLE : View.GONE);
            }
        }
    }

    public void toggleVisibility() {
        if (buttonConfigure.getVisibility() == View.VISIBLE) {
            hide();
        } else {
            show();
        }
    }

    public void removeElements() {
        drainAndReleaseAllElements(false);
        for (keyBoardVirtualControllerElement element : elements) {
            frame_layout.removeView(element);
        }
        elements.clear();

        frame_layout.removeView(buttonConfigure);
        frame_layout.removeView(buttonClearAll);
        frame_layout.removeView(buttonAddKeys);
    }

    public void setOpacity(int opacity) {
        for (keyBoardVirtualControllerElement element : elements) {
            element.setOpacity(opacity);
        }
    }

    public void addElement(keyBoardVirtualControllerElement element, int x, int y, int width, int height) {
        elements.add(element);
        FrameLayout.LayoutParams layoutParams = new FrameLayout.LayoutParams(width, height);
        layoutParams.setMargins(x, y, 0, 0);
        frame_layout.addView(element, layoutParams);
    }

    public List<keyBoardVirtualControllerElement> getElements() {
        return elements;
    }

    public void refreshLayout() {
        drainAndReleaseAllElements(true);
        reloadRenderPreferences();
        removeElements();

        DisplayMetrics screen = context.getResources().getDisplayMetrics();
        int buttonSize = (int) (screen.heightPixels * 0.06f);

        FrameLayout.LayoutParams configParams = new FrameLayout.LayoutParams(buttonSize, buttonSize);
        configParams.leftMargin = 20 + buttonSize;
        configParams.topMargin = 15;
        frame_layout.addView(buttonConfigure, configParams);

        buttonClearAll.measure(View.MeasureSpec.UNSPECIFIED, View.MeasureSpec.UNSPECIFIED);
        buttonAddKeys.measure(View.MeasureSpec.UNSPECIFIED, View.MeasureSpec.UNSPECIFIED);
        int clearAllWidth = buttonClearAll.getMeasuredWidth();
        int addKeysWidth = buttonAddKeys.getMeasuredWidth();

        int totalWidth = clearAllWidth + addKeysWidth + 3;
        int screenCenter = screen.widthPixels / 2;
        int startX = screenCenter - (totalWidth / 2);

        FrameLayout.LayoutParams clearParams = new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.WRAP_CONTENT,
                FrameLayout.LayoutParams.WRAP_CONTENT);
        clearParams.leftMargin = startX;
        clearParams.topMargin = 15;
        frame_layout.addView(buttonClearAll, clearParams);

        FrameLayout.LayoutParams addParams = new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.WRAP_CONTENT,
                FrameLayout.LayoutParams.WRAP_CONTENT);
        addParams.leftMargin = startX + clearAllWidth + 3;
        addParams.topMargin = 15;
        frame_layout.addView(buttonAddKeys, addParams);

        KeyBoardControllerConfigurationLoader.createDefaultLayout(this, context, conn);
        KeyBoardControllerConfigurationLoader.loadFromPreferences(this, context);
        if (!shown) {
            hide(true);
        }
    }

    public ControllerMode getControllerMode() {
        return currentMode;
    }

    public void sendKeyEvent(KeyEvent keyEvent) {
        if (gameHost == null || !gameHost.connected) {
            return;
        }
        if (keyEvent.getSource() == 1) {
            gameHost.mouseButtonEvent(keyEvent.getKeyCode(), KeyEvent.ACTION_DOWN == keyEvent.getAction());
        } else {
            gameHost.sendOnScreenKey(keyEvent.getKeyCode(), KeyEvent.ACTION_DOWN == keyEvent.getAction());
        }

        if (keyEvent.getSource() != 2) {
            vibrate(keyEvent.getAction());
        }
    }

    public void sendMouseMove(int x, int y) {
        if (gameHost == null || !gameHost.connected) {
            return;
        }
        gameHost.mouseMove(x, y);
    }

    public void vibrate(int action) {
        if (keyboardVibrateEnabled && vibrator != null && vibrator.hasVibrator()) {
            switch (action) {
                case KeyEvent.ACTION_DOWN:
                    frame_layout.performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY);
                    break;
                case KeyEvent.ACTION_UP:
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O_MR1) {
                        frame_layout.performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY_RELEASE);
                    } else {
                        frame_layout.performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY);
                    }
                    break;
                default:
                    frame_layout.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP);
                    break;
            }
        }
    }

    private void showControlButtons(boolean show) {
        int visibility = show ? View.VISIBLE : View.GONE;
        buttonClearAll.setVisibility(visibility);
        buttonAddKeys.setVisibility(visibility);
    }
}
