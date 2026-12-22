package com.limelight;

import androidx.appcompat.app.AlertDialog;
import android.content.Context;

import com.limelight.binding.input.evdev.EvdevListener;
import com.limelight.binding.input.touch.AbsoluteTouchContext;
import com.limelight.binding.input.touch.TouchContext;
import com.limelight.nvstream.input.MouseButtonPacket;

/**
 * Mouse mode initialization, interactive mode-picker dialog, local cursor toggle,
 * {@link TouchContext} rebuild, and unified {@code NvConnection} / standalone VSP/1 mouse button
 * dispatcher extracted from {@link GameTouchPointerController}.
 */
final class GameMouseModeSwitcher {

    private GameMouseModeSwitcher() {
    }

    static void sendMouseButtonPreferConnOrVsp(Game game, byte buttonIndex, boolean down) {
        if (game.conn != null) {
            if (down) {
                game.conn.sendMouseButtonDown(buttonIndex);
            } else {
                game.conn.sendMouseButtonUp(buttonIndex);
            }
        } else if (game.vibeSessionCoordinator != null && game.vibeSessionCoordinator.getActiveClientHandle() > 0L) {
            game.vibeSessionCoordinator.dispatchMouseButtonTransition(buttonIndex, down);
        }
    }

    static void handleEvdevOrVirtualMouseButton(Game game, int buttonId, boolean down) {
        if (!game.hasActiveInputTransport() || game.keyboardTranslator == null) {
            return;
        }
        byte buttonIndex;
        switch (buttonId) {
            case EvdevListener.BUTTON_LEFT:
                buttonIndex = MouseButtonPacket.BUTTON_LEFT;
                break;
            case EvdevListener.BUTTON_MIDDLE:
                buttonIndex = MouseButtonPacket.BUTTON_MIDDLE;
                break;
            case EvdevListener.BUTTON_RIGHT:
                buttonIndex = MouseButtonPacket.BUTTON_RIGHT;
                break;
            case EvdevListener.BUTTON_X1:
                buttonIndex = MouseButtonPacket.BUTTON_X1;
                break;
            case EvdevListener.BUTTON_X2:
                buttonIndex = MouseButtonPacket.BUTTON_X2;
                break;
            default:
                LimeLog.warning("Unhandled button: " + buttonId);
                return;
        }
        if (down) {
            game.keyboardInputController.notifyCursorBreak();
        }
        game.inputDrainCoordinator.recordVirtualMouseButton(buttonIndex, down);
        sendMouseButtonPreferConnOrVsp(game, buttonIndex, down);
    }

    static void selectMouseMode(Game game, GameTouchPointerController ctrl, Context context) {
        if (context == null || !game.hasActiveInputTransport() || game.prefConfig == null) return;
        String[] labels = {game.getString(R.string.live_touch_title), game.getString(R.string.live_mouse_title),
                game.getString(R.string.toggle_local_mouse_cursor)};
        boolean[] checked = {game.prefConfig.enableMultiTouchScreen, game.prefConfig.showVirtualMouse, game.isLocalCursorVisible()};
        com.limelight.utils.VibeDialogs.builder(context)
                .setTitle(R.string.game_menu_select_mouse_mode)
                .setMultiChoiceItems(labels, checked, (dialog, which, value) -> {
                    if (which == 0) game.toggleDirectTouch();
                    else if (which == 1) game.toggleVirtualMouse();
                    else ctrl.toggleMouseLocalCursor();
                }).setPositiveButton(android.R.string.ok, null).show();
    }

    static void toggleMouseLocalCursor(Game game) {
        if (game.cursorRenderer.toggleIfAvailable()) return;
        if (!game.hasActiveInputTransport() || game.keyboardTranslator == null || game.inputCaptureProvider == null) {
            return;
        }
        if (!game.grabbedInput) {
            game.inputCaptureProvider.enableCapture();
            game.grabbedInput = true;
        }
        game.cursorVisible = !game.cursorVisible;
        if (game.cursorVisible) {
            game.inputCaptureProvider.showCursor();
        } else {
            game.inputCaptureProvider.hideCursor();
        }
    }

    static void configureTouch(Game game, TouchContext[] touchContextMap) {
        for (int i = 0; i < touchContextMap.length; i++) {
            if (touchContextMap[i] != null) touchContextMap[i].cancelActiveGestureAndTimers();
            touchContextMap[i] = !game.prefConfig.isDirectTouchEffective() || game.conn == null
                    ? null : new AbsoluteTouchContext(game.conn, i, game.streamContainer, false);
        }
    }
}
