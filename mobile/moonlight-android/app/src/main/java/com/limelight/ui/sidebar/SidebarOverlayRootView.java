package com.limelight.ui.sidebar;

import android.content.Context;
import android.util.AttributeSet;
import android.view.FocusFinder;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.widget.FrameLayout;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.Game;
import com.limelight.preferences.PreferenceConfiguration;

public class SidebarOverlayRootView extends FrameLayout {

    public interface Callback {
        void onDismissRequested();
        void onUserInteraction();
    }

    private Callback callback;
    @Nullable
    private Context gameContext;
    private int armedDismissKeyCode = KeyEvent.KEYCODE_UNKNOWN;

    public SidebarOverlayRootView(@NonNull Context context) {
        this(context, null);
    }

    public SidebarOverlayRootView(@NonNull Context context, @Nullable AttributeSet attrs) {
        super(context, attrs);
        setDescendantFocusability(FOCUS_AFTER_DESCENDANTS);
    }

    public void setGameContext(@Nullable Context gameContext) {
        this.gameContext = gameContext;
    }

    public void setCallback(@Nullable Callback callback) {
        this.callback = callback;
        this.armedDismissKeyCode = KeyEvent.KEYCODE_UNKNOWN;
    }

    private boolean isGamepadCancelKey(int keyCode) {
        Context prefCtx = (gameContext != null) ? gameContext : getContext();
        PreferenceConfiguration sharedPrefs = (prefCtx instanceof Game)
                ? ((Game) prefCtx).getPrefConfig()
                : null;
        boolean flipFace = sharedPrefs != null
                ? sharedPrefs.flipFaceButtons
                : PreferenceConfiguration.readPreferences(prefCtx).flipFaceButtons;
        return keyCode == (flipFace ? KeyEvent.KEYCODE_BUTTON_A : KeyEvent.KEYCODE_BUTTON_B);
    }

    @Override
    public boolean dispatchTouchEvent(MotionEvent ev) {
        if (callback != null) {
            callback.onUserInteraction();
        }
        return super.dispatchTouchEvent(ev);
    }

    @Override
    public boolean dispatchKeyEvent(KeyEvent event) {
        if (callback != null) {
            callback.onUserInteraction();
        }
        int code = event.getKeyCode();
        if (code == KeyEvent.KEYCODE_BACK
                || code == KeyEvent.KEYCODE_ESCAPE
                || code == KeyEvent.KEYCODE_BUTTON_START
                || isGamepadCancelKey(code)) {
            int action = event.getAction();
            if (action == KeyEvent.ACTION_DOWN && event.getRepeatCount() == 0) {
                armedDismissKeyCode = code;
            } else if (action == KeyEvent.ACTION_UP) {
                if (armedDismissKeyCode == code && !event.isCanceled() && callback != null) {
                    armedDismissKeyCode = KeyEvent.KEYCODE_UNKNOWN;
                    callback.onDismissRequested();
                } else {
                    armedDismissKeyCode = KeyEvent.KEYCODE_UNKNOWN;
                }
            }
            return true;
        }
        return super.dispatchKeyEvent(event);
    }

    @Override
    public View focusSearch(View focused, int direction) {
        View next = FocusFinder.getInstance().findNextFocus(this, focused, direction);
        return next != null ? next : focused;
    }
}
