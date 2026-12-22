package com.limelight;

import android.accessibilityservice.AccessibilityService;
import android.accessibilityservice.AccessibilityServiceInfo;
import android.view.KeyEvent;
import android.view.accessibility.AccessibilityEvent;

import java.util.Arrays;
import java.util.List;

public class KeyboardAccessibilityService extends AccessibilityService {

    private static final List<Integer> BLACKLIST_KEYS = Arrays.asList(
            KeyEvent.KEYCODE_VOLUME_UP,
            KeyEvent.KEYCODE_VOLUME_DOWN,
            KeyEvent.KEYCODE_POWER
    );

    @Override
    public boolean onKeyEvent(KeyEvent event) {
        int action = event.getAction();
        int keyCode = event.getKeyCode();
        Game active = Game.getActiveSession();
        if (active != null && active.connected && !BLACKLIST_KEYS.contains(keyCode)) {
            if (action == KeyEvent.ACTION_DOWN) {
                if (event.getScanCode() == 1) {
                    active.handleKeyDown(new KeyEvent(
                            event.getDownTime(), event.getEventTime(), KeyEvent.ACTION_DOWN,
                            KeyEvent.KEYCODE_ESCAPE, event.getRepeatCount(), event.getMetaState(),
                            event.getDeviceId(), event.getScanCode(), event.getFlags(), event.getSource()));
                    return true;
                }
                active.handleKeyDown(event);
                return true;
            } else if (action == KeyEvent.ACTION_UP) {
                if (event.getScanCode() == 1) {
                    active.handleKeyUp(new KeyEvent(
                            event.getDownTime(), event.getEventTime(), KeyEvent.ACTION_UP,
                            KeyEvent.KEYCODE_ESCAPE, event.getRepeatCount(), event.getMetaState(),
                            event.getDeviceId(), event.getScanCode(), event.getFlags(), event.getSource()));
                    return true;
                }
                active.handleKeyUp(event);
                return true;
            }
        }
        return super.onKeyEvent(event);
    }

    @Override
    public void onServiceConnected() {
        LimeLog.info("Keyboard service is connected");
        AccessibilityServiceInfo info = new AccessibilityServiceInfo();
        info.packageNames = new String[]{BuildConfig.APPLICATION_ID};
        info.eventTypes = AccessibilityEvent.TYPES_ALL_MASK;
        info.notificationTimeout = 100;
        info.flags = AccessibilityServiceInfo.FLAG_REQUEST_FILTER_KEY_EVENTS;
        info.feedbackType = AccessibilityServiceInfo.FEEDBACK_SPOKEN;
        setServiceInfo(info);
    }

    @Override
    public void onAccessibilityEvent(AccessibilityEvent accessibilityEvent) {
    }

    @Override
    public void onInterrupt() {
    }
}