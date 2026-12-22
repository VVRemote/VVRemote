package com.limelight;

import android.os.Handler;
import android.view.InputDevice;
import android.view.KeyCharacterMap;
import android.view.KeyEvent;

import com.limelight.binding.input.ControllerHandler;
import com.limelight.binding.input.ImeCommitRouter;
import com.limelight.binding.input.KeyboardModifierStateTracker;
import com.limelight.binding.input.KeyboardTranslator;
import com.limelight.binding.input.StreamInputDrainCoordinator;
import com.limelight.nvstream.input.KeyboardPacket;
import com.limelight.nvstream.input.MouseButtonPacket;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.utils.WindowsVkConstants;
import com.limelight.vibe.VibeProtocolConstants;

/**
 * Keyboard, 8-bit Left/Right hardware modifier tracker, special shortcut combos,
 * and {@link ImeCommitRouter} IME UTF-8 / code-point deletion controller for {@link Game}.
 *
 * <p>When an active VSP/1 QUIC session handle is bound, physical/soft keyboard edges and
 * {@link ImeCommitRouter} fallback key taps ({@code Backspace / Delete / Enter / Tab}) route
 * preferentially over {@code vibeSessionCoordinator.dispatchPointerKeyAndWheel}, eliminating
 * cross-transport ENet/QUIC reordering against {@code vsp.ime.v1} commits without double-sending.</p>
 */
final class GameKeyboardInputController {

    private static final short WIRE_VK_LWIN = KeyboardTranslator.toWireKeyCode(WindowsVkConstants.VK_LWIN);
    // Uses VibeQuicNativeBridge.packEdgeVkCode (SSOT) for VSP edge packing

    private final Game game;
    private final android.util.SparseIntArray physicalKeyDevices = new android.util.SparseIntArray();
    private final android.util.SparseArray<KeyboardTranslator.TranslatedKey> screenKeys =
            new android.util.SparseArray<>();
    final KeyboardModifierStateTracker modifierTracker = new KeyboardModifierStateTracker();
    private final ImeCommitRouter imeCommitRouter;
    private final Runnable toggleGrabRunnable;

    private boolean waitingForAllModifiersUp = false;
    private int specialKeyCode = KeyEvent.KEYCODE_UNKNOWN;

    GameKeyboardInputController(Game game) {
        this.game = game;
        this.toggleGrabRunnable = () -> game.setInputGrabState(!game.grabbedInput);
        this.imeCommitRouter = new ImeCommitRouter(
                utf8 -> game.vibeSessionCoordinator != null
                        && game.vibeSessionCoordinator.trySendImeUtf8Quietly(utf8),
                (utf8, offset, length) -> {
                    if (game.conn != null && !game.sessionTornDown) {
                        game.conn.sendUtf8Bytes(utf8, offset, length);
                    }
                },
                (wireKeyMap, flags) -> {
                    if (!game.sessionTornDown && game.hasActiveInputTransport()) {
                        byte mod = getModifierState();
                        game.dispatchKeyboardInputPreferVsp(wireKeyMap, KeyboardPacket.KEY_DOWN, mod, flags);
                        game.dispatchKeyboardInputPreferVsp(wireKeyMap, KeyboardPacket.KEY_UP, mod, flags);
                    }
                });
    }

    boolean dispatchKeyboardInputPreferVsp(
            short wireKeyMap,
            byte keyDirection,
            byte modifier,
            byte flags
    ) {
        if (game.sessionTornDown) {
            return false;
        }
        int packedEdgeVk = com.limelight.vibe.VibeQuicNativeBridge.packEdgeVkCode(
                wireKeyMap, (flags & MoonBridge.SS_KBE_FLAG_EXTENDED) != 0);
        boolean extendedE0 = (packedEdgeVk & VibeProtocolConstants.KEY_EDGE_EXTENDED_E0) != 0;
        boolean edgeIsDown = (keyDirection == KeyboardPacket.KEY_DOWN);
        if (packedEdgeVk != 0 && game.vibeSessionCoordinator != null
                && game.vibeSessionCoordinator.getActiveClientHandle() > 0L
                && game.vibeSessionCoordinator.dispatchPointerKeyAndWheel(
                        0, 0, 0, 0,
                        game.vibeSessionCoordinator.getLastButtonFlags(),
                        edgeIsDown, packedEdgeVk, extendedE0)) {
            return true;
        }
        short normWireKey = StreamInputDrainCoordinator.normalizeWireVk(wireKeyMap);
        if (normWireKey == 0) {
            return false;
        }
        byte sanitizedFlags = StreamInputDrainCoordinator.sanitizeEffectiveFlags(
                wireKeyMap, normWireKey, flags);
        if (game.conn != null) {
            game.conn.sendKeyboardInput(normWireKey, keyDirection, modifier, sanitizedFlags);
            return true;
        }
        return false;
    }

    ImeCommitRouter getImeCommitRouter() {
        return imeCommitRouter;
    }

    void notifyCursorBreak() {
        imeCommitRouter.invalidateMirrorOnCursorBreak();
    }

    void resetModifiersAndSpecialCombo() {
        physicalKeyDevices.clear();
        screenKeys.clear();
        modifierTracker.clear();
        waitingForAllModifiersUp = false;
        specialKeyCode = KeyEvent.KEYCODE_UNKNOWN;
    }

    void onInputDeviceRemoved(int id) {
        for (int i = physicalKeyDevices.size() - 1; i >= 0; i--) {
            if (physicalKeyDevices.valueAt(i) != id) continue;
            int code = physicalKeyDevices.keyAt(i);
            physicalKeyDevices.removeAt(i);
            int packed = game.inputDrainCoordinator.consumeRecordedVkForUp(code);
            if (packed != StreamInputDrainCoordinator.NO_RECORDED_VK && game.hasActiveInputTransport()) {
                short vk = StreamInputDrainCoordinator.unpackWireVk(packed);
                modifierTracker.updateForVk(vk, false);
                game.dispatchKeyboardInputPreferVsp(vk, KeyboardPacket.KEY_UP,
                        getModifierState(), StreamInputDrainCoordinator.unpackFlags(packed));
            }
        }
    }

    void clearImeMirror() {
        imeCommitRouter.invalidateMirrorOnCursorBreak();
    }

    // These buttons are part of our UI. They must work with synthesized OS events
    // disabled and must never trigger the local Ctrl+Alt+Shift+Q exit shortcut.
    void sendOnScreenKey(int code, boolean down) {
        if (!game.connected || game.sessionTornDown || !game.hasActiveInputTransport()
                || game.keyboardTranslator == null) return;
        KeyboardTranslator.TranslatedKey key = screenKeys.get(code);
        if (down) {
            if (key != null || game.isSidebarMenuOpen()) return;
            key = game.keyboardTranslator.translateDetailed(
                    code, 0, -1, 0, true, modifierTracker.isCtrlHeld());
            if (!key.isValid()) return;
            screenKeys.put(code, key);
        } else {
            if (key == null) return;
            screenKeys.remove(code);
        }
        recordDirectCustomVkEvent(key.keyMap, key.flags, down);
        dispatchKeyboardInputPreferVsp(key.keyMap, down ? KeyboardPacket.KEY_DOWN : KeyboardPacket.KEY_UP,
                getModifierState(), key.flags);
    }

    void recordDirectCustomVkEvent(short wireVk, byte flags, boolean down) {
        if (down) {
            imeCommitRouter.invalidateMirrorOnCursorBreak();
            game.inputDrainCoordinator.recordDirectVkDown(wireVk, flags);
        } else {
            game.inputDrainCoordinator.recordDirectVkUp(wireVk, flags);
        }
        modifierTracker.updateForVk(wireVk, down);
    }

    byte getModifierState() {
        return modifierTracker.getWireModifierFlags();
    }

    byte getModifierState(KeyEvent event) {
        byte modifier = getModifierState();
        if (event == null) {
            return modifier;
        }
        if (event.isShiftPressed()) {
            modifier |= KeyboardPacket.MODIFIER_SHIFT;
        }
        if (event.isCtrlPressed()) {
            modifier |= KeyboardPacket.MODIFIER_CTRL;
        }
        if (event.isAltPressed()) {
            if (game.prefConfig == null
                    || !game.prefConfig.rightAltAsMeta
                    || (event.getMetaState() & KeyEvent.META_ALT_LEFT_ON) != 0) {
                modifier |= KeyboardPacket.MODIFIER_ALT;
            }
        }
        if (event.isMetaPressed()) {
            modifier |= KeyboardPacket.MODIFIER_META;
        }
        return modifier;
    }

    private boolean hasShortcutModifierHeld(byte modifierFlags) {
        return (modifierFlags & (KeyboardPacket.MODIFIER_CTRL
                | KeyboardPacket.MODIFIER_ALT
                | KeyboardPacket.MODIFIER_META)) != 0;
    }

    private boolean handleSpecialKeys(int androidKeyCode, boolean down) {
        int nonModifierKeyCode = KeyEvent.KEYCODE_UNKNOWN;

        switch (androidKeyCode) {
            case KeyEvent.KEYCODE_SHIFT_LEFT:
                modifierTracker.updateForVk((short) WindowsVkConstants.VK_LSHIFT, down);
                break;
            case KeyEvent.KEYCODE_SHIFT_RIGHT:
                modifierTracker.updateForVk((short) WindowsVkConstants.VK_RSHIFT, down);
                break;
            case KeyEvent.KEYCODE_CTRL_LEFT:
                modifierTracker.updateForVk((short) WindowsVkConstants.VK_LCONTROL, down);
                break;
            case KeyEvent.KEYCODE_CTRL_RIGHT:
                modifierTracker.updateForVk((short) WindowsVkConstants.VK_RCONTROL, down);
                break;
            case KeyEvent.KEYCODE_ALT_LEFT:
                modifierTracker.updateForVk((short) WindowsVkConstants.VK_LMENU, down);
                break;
            case KeyEvent.KEYCODE_ALT_RIGHT:
                if (game.prefConfig != null && game.prefConfig.rightAltAsMeta) {
                    modifierTracker.updateRightAltAsMeta(down);
                    byte extFlags = MoonBridge.SS_KBE_FLAG_EXTENDED;
                    if (down) {
                        imeCommitRouter.invalidateMirrorOnCursorBreak();
                        game.inputDrainCoordinator.recordSentVkDown(androidKeyCode, WIRE_VK_LWIN, extFlags);
                    } else {
                        game.inputDrainCoordinator.consumeRecordedVkForUp(androidKeyCode);
                    }
                    game.dispatchKeyboardInputPreferVsp(
                            WIRE_VK_LWIN,
                            down ? KeyboardPacket.KEY_DOWN : KeyboardPacket.KEY_UP,
                            getModifierState(),
                            extFlags);
                    return true;
                }
                modifierTracker.updateForVk((short) WindowsVkConstants.VK_RMENU, down);
                break;
            case KeyEvent.KEYCODE_META_LEFT:
                modifierTracker.updateForVk((short) WindowsVkConstants.VK_LWIN, down);
                break;
            case KeyEvent.KEYCODE_META_RIGHT:
                modifierTracker.updateForVk((short) WindowsVkConstants.VK_RWIN, down);
                break;
            default:
                nonModifierKeyCode = androidKeyCode;
                break;
        }

        byte wireMods = getModifierState();
        if (waitingForAllModifiersUp || specialKeyCode != KeyEvent.KEYCODE_UNKNOWN) {
            if (specialKeyCode == androidKeyCode) {
                return true;
            } else if (wireMods != 0) {
                return down;
            } else {
                switch (specialKeyCode) {
                    case KeyEvent.KEYCODE_Z:
                        Handler h = game.getWindow().getDecorView().getHandler();
                        if (h != null) {
                            h.postDelayed(toggleGrabRunnable, 250);
                        }
                        break;
                    case KeyEvent.KEYCODE_Q:
                        game.explicitExitRequested = true;
                        game.teardownStreamSession(true);
                        break;
                    case KeyEvent.KEYCODE_C:
                        game.touchPointerController.toggleMouseLocalCursor();
                        break;
                    default:
                        break;
                }
                specialKeyCode = KeyEvent.KEYCODE_UNKNOWN;
                waitingForAllModifiersUp = false;
            }
        } else if ((wireMods & (KeyboardPacket.MODIFIER_CTRL | KeyboardPacket.MODIFIER_ALT | KeyboardPacket.MODIFIER_SHIFT))
                == (KeyboardPacket.MODIFIER_CTRL | KeyboardPacket.MODIFIER_ALT | KeyboardPacket.MODIFIER_SHIFT)
                && down && nonModifierKeyCode != KeyEvent.KEYCODE_UNKNOWN) {
            switch (androidKeyCode) {
                case KeyEvent.KEYCODE_Z:
                case KeyEvent.KEYCODE_Q:
                case KeyEvent.KEYCODE_C:
                    specialKeyCode = androidKeyCode;
                    waitingForAllModifiersUp = true;
                    return true;
                default:
                    return false;
            }
        }
        return false;
    }

    static boolean isPhysicalEscapeEvent(KeyEvent event) {
        if (event == null) {
            return false;
        }
        int keyCode = event.getKeyCode();
        return keyCode == KeyEvent.KEYCODE_ESCAPE
                || (keyCode == KeyEvent.KEYCODE_BACK && event.getScanCode() == 1);
    }

    boolean dispatchPhysicalEscapeIfApplicable(KeyEvent event) {
        if (!isPhysicalEscapeEvent(event) || game.isSidebarMenuOpen()) {
            return false;
        }
        int action = event.getAction();
        if (action == KeyEvent.ACTION_DOWN) {
            handleKeyDown(event);
        } else if (action == KeyEvent.ACTION_UP) {
            handleKeyUp(event);
        }
        return true;
    }

    boolean handleKeyDown(KeyEvent event) {
        boolean isEscape = isPhysicalEscapeEvent(event);
        if (event == null || !game.hasActiveInputTransport() || game.keyboardTranslator == null) {
            return isEscape && !game.isSidebarMenuOpen();
        }
        if (game.isSidebarMenuOpen()) {
            return false;
        }
        int kc = isEscape ? KeyEvent.KEYCODE_ESCAPE : event.getKeyCode();
        int eventSource = event.getSource();
        boolean isMouseBack = (eventSource == InputDevice.SOURCE_MOUSE
                || eventSource == InputDevice.SOURCE_MOUSE_RELATIVE) && kc == KeyEvent.KEYCODE_BACK;
        boolean isGamepadBack = kc == KeyEvent.KEYCODE_BACK
                && ControllerHandler.shouldHandleKeyEventAsController(event)
                && (eventSource & InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD;
        boolean isMetaBack = kc == KeyEvent.KEYCODE_BACK
                && game.prefConfig != null && game.prefConfig.backAsMeta;
        if (kc == KeyEvent.KEYCODE_BACK && !isMouseBack && !isGamepadBack && !isMetaBack) {
            return false;
        }
        if ((event.getFlags() & KeyEvent.FLAG_VIRTUAL_HARD_KEY) != 0) {
            return false;
        }

        int deviceId = event.getDeviceId();
        if (game.prefConfig != null && game.prefConfig.ignoreSynthEvents && deviceId <= 0) {
            return false;
        }
        if (kc >= 0) game.inputDrainCoordinator.recordAndroidKeyDown(kc);

        if (isMouseBack) {
            if (game.prefConfig == null || !game.prefConfig.mouseNavButtons) {
                imeCommitRouter.invalidateMirrorOnCursorBreak();
                game.inputDrainCoordinator.recordVirtualMouseButton(MouseButtonPacket.BUTTON_RIGHT, true);
                GameMouseModeSwitcher.sendMouseButtonPreferConnOrVsp(game, MouseButtonPacket.BUTTON_RIGHT, true);
            }
            return true;
        }

        boolean handled = false;
        if (ControllerHandler.shouldHandleKeyEventAsController(event) && game.controllerHandler != null) {
            handled = game.controllerHandler.handleButtonDown(event);
        }

        if (!handled) {
            if (handleSpecialKeys(kc, true)) {
                if (kc == KeyEvent.KEYCODE_ALT_RIGHT && deviceId > 0) physicalKeyDevices.put(kc, deviceId);
                return true;
            }
            if (!game.grabbedInput) {
                return isEscape;
            }

            KeyboardTranslator.TranslatedKey translated =
                    game.keyboardTranslator.translateEvent(event, modifierTracker.isCtrlHeld());
            short wireKeyMap = translated.keyMap;
            byte kbFlags = translated.flags;

            if (wireKeyMap == 0) {
                if (game.prefConfig != null && game.prefConfig.backAsMeta && kc == KeyEvent.KEYCODE_BACK) {
                    wireKeyMap = WIRE_VK_LWIN;
                    kbFlags = MoonBridge.SS_KBE_FLAG_EXTENDED;
                    modifierTracker.updateBackAsMeta(true);
                } else {
                    int unicodeChar = event.getUnicodeChar();
                    if ((unicodeChar & KeyCharacterMap.COMBINING_ACCENT) == 0
                            && (unicodeChar & KeyCharacterMap.COMBINING_ACCENT_MASK) != 0) {
                        int cleanCodePoint = unicodeChar & KeyCharacterMap.COMBINING_ACCENT_MASK;
                        return imeCommitRouter.commitUnicodeCodePoint(cleanCodePoint);
                    }
                    return false;
                }
            }

            byte effectiveModifiers = getModifierState(event);
            if (ImeCommitRouter.isCursorBreakingKeyEvent(event)
                    || ImeCommitRouter.isCursorBreakingVk(wireKeyMap)
                    || hasShortcutModifierHeld(effectiveModifiers)) {
                imeCommitRouter.invalidateMirrorOnCursorBreak();
            }

            if (event.getRepeatCount() > 0) {
                return true;
            }

            modifierTracker.updateForVk(wireKeyMap, true);
            game.inputDrainCoordinator.recordSentVkDown(kc, wireKeyMap, kbFlags);
            if (deviceId > 0) physicalKeyDevices.put(kc, deviceId);
            game.dispatchKeyboardInputPreferVsp(
                    wireKeyMap, KeyboardPacket.KEY_DOWN, getModifierState(event), kbFlags);
        }
        return true;
    }

    boolean handleKeyUp(KeyEvent event) {
        boolean isEscape = isPhysicalEscapeEvent(event);
        if (event == null || !game.hasActiveInputTransport() || game.keyboardTranslator == null) {
            return isEscape && !game.isSidebarMenuOpen();
        }
        int kc = isEscape ? KeyEvent.KEYCODE_ESCAPE : event.getKeyCode();
        boolean wasPressedInStream = game.inputDrainCoordinator.wasPressedInStream(kc);
        int packedRecordedVk = game.inputDrainCoordinator.consumeRecordedVkForUp(kc);
        physicalKeyDevices.delete(kc);
        if (!wasPressedInStream && game.isSidebarMenuOpen()) {
            return false;
        }
        if (!wasPressedInStream && kc != KeyEvent.KEYCODE_UNKNOWN) {
            return isEscape;
        }
        // A cancelled/synthetic terminal event may carry different flags from
        // the physical DOWN. Always release the exact key we already sent.
        if (packedRecordedVk == StreamInputDrainCoordinator.NO_RECORDED_VK
                && (event.getFlags() & KeyEvent.FLAG_VIRTUAL_HARD_KEY) != 0) {
            return false;
        }

        int deviceId = event.getDeviceId();
        if (packedRecordedVk == StreamInputDrainCoordinator.NO_RECORDED_VK
                && game.prefConfig != null && game.prefConfig.ignoreSynthEvents && deviceId <= 0) {
            return false;
        }

        int eventSource = event.getSource();
        if ((eventSource == InputDevice.SOURCE_MOUSE || eventSource == InputDevice.SOURCE_MOUSE_RELATIVE)
                && kc == KeyEvent.KEYCODE_BACK) {
            if (game.prefConfig == null || !game.prefConfig.mouseNavButtons) {
                game.inputDrainCoordinator.recordVirtualMouseButton(MouseButtonPacket.BUTTON_RIGHT, false);
                GameMouseModeSwitcher.sendMouseButtonPreferConnOrVsp(game, MouseButtonPacket.BUTTON_RIGHT, false);
            }
            return true;
        }

        boolean handled = false;
        if (packedRecordedVk == StreamInputDrainCoordinator.NO_RECORDED_VK
                && ControllerHandler.shouldHandleKeyEventAsController(event) && game.controllerHandler != null) {
            handled = game.controllerHandler.handleButtonUp(event);
        }

        if (!handled) {
            if (handleSpecialKeys(kc, false)) {
                return true;
            }

            short recordedVk = StreamInputDrainCoordinator.unpackWireVk(packedRecordedVk);
            if (packedRecordedVk != StreamInputDrainCoordinator.NO_RECORDED_VK && recordedVk != 0) {
                byte sentFlags = StreamInputDrainCoordinator.unpackFlags(packedRecordedVk);
                if (game.prefConfig != null && game.prefConfig.backAsMeta && kc == KeyEvent.KEYCODE_BACK) {
                    modifierTracker.updateBackAsMeta(false);
                } else {
                    modifierTracker.updateForVk(recordedVk, false);
                }
                game.dispatchKeyboardInputPreferVsp(
                        recordedVk, KeyboardPacket.KEY_UP, getModifierState(event), sentFlags);
                return true;
            }

            if (!game.grabbedInput) {
                return isEscape;
            }

            KeyboardTranslator.TranslatedKey translated =
                    game.keyboardTranslator.translateEvent(event, modifierTracker.isCtrlHeld());
            short wireKeyMap = translated.keyMap;
            byte kbFlags = translated.flags;

            if (wireKeyMap == 0) {
                if (game.prefConfig != null && game.prefConfig.backAsMeta && kc == KeyEvent.KEYCODE_BACK) {
                    wireKeyMap = WIRE_VK_LWIN;
                    kbFlags = MoonBridge.SS_KBE_FLAG_EXTENDED;
                    modifierTracker.updateBackAsMeta(false);
                } else {
                    int unicodeChar = event.getUnicodeChar();
                    return (unicodeChar & KeyCharacterMap.COMBINING_ACCENT) == 0
                            && (unicodeChar & KeyCharacterMap.COMBINING_ACCENT_MASK) != 0;
                }
            } else {
                modifierTracker.updateForVk(wireKeyMap, false);
            }

            game.dispatchKeyboardInputPreferVsp(
                    wireKeyMap, KeyboardPacket.KEY_UP, getModifierState(event), kbFlags);
        }
        return true;
    }

    boolean handleKeyMultiple(KeyEvent event) {
        if (game.sessionTornDown || !game.hasActiveInputTransport()) {
            return false;
        }
        return imeCommitRouter.handleActionMultiple(event);
    }

    void handleEvdevKeyboardEvent(boolean buttonDown, short keyCode) {
        if (!game.hasActiveInputTransport() || game.keyboardTranslator == null) {
            return;
        }
        KeyboardTranslator.TranslatedKey translated = game.keyboardTranslator.translateDetailed(
                keyCode, 0, -1, 0, true, modifierTracker.isCtrlHeld());
        if (!translated.isValid()) {
            return;
        }
        if (handleSpecialKeys(keyCode, buttonDown)) {
            return;
        }
        if (buttonDown && (ImeCommitRouter.isCursorBreakingAndroidKeyCode(keyCode)
                || ImeCommitRouter.isCursorBreakingVk(translated.keyMap)
                || hasShortcutModifierHeld(getModifierState()))) {
            imeCommitRouter.invalidateMirrorOnCursorBreak();
        }
        modifierTracker.updateForVk(translated.keyMap, buttonDown);
        if (buttonDown) {
            game.inputDrainCoordinator.recordSentVkDown(keyCode, translated.keyMap, translated.flags);
            game.dispatchKeyboardInputPreferVsp(
                    translated.keyMap, KeyboardPacket.KEY_DOWN, getModifierState(), translated.flags);
        } else {
            game.inputDrainCoordinator.consumeRecordedVkForUp(keyCode);
            game.dispatchKeyboardInputPreferVsp(
                    translated.keyMap, KeyboardPacket.KEY_UP, getModifierState(), translated.flags);
        }
    }

    boolean handleCommitText(CharSequence text) {
        if (text == null || text.length() == 0 || game.sessionTornDown || !game.hasActiveInputTransport()) {
            return false;
        }
        if (game.prefConfig != null
                && !game.prefConfig.enableCommitText
                && !ImeCommitRouter.containsNonAsciiOrSurrogate(text)) {
            return false;
        }
        return imeCommitRouter.commitText(text);
    }

    boolean handleDeleteSurroundingText(int beforeLength, int afterLength) {
        if (game.sessionTornDown || !game.hasActiveInputTransport()) {
            return false;
        }
        if (game.prefConfig != null && !game.prefConfig.enableCommitText
                && imeCommitRouter.getMirrorCodePointCount() == 0) {
            return false;
        }
        return imeCommitRouter.deleteSurroundingText(beforeLength, afterLength);
    }

    boolean handleDeleteSurroundingTextInCodePoints(int beforeCodePoints, int afterCodePoints) {
        if (game.sessionTornDown || !game.hasActiveInputTransport()) {
            return false;
        }
        if (game.prefConfig != null && !game.prefConfig.enableCommitText
                && imeCommitRouter.getMirrorCodePointCount() == 0) {
            return false;
        }
        return imeCommitRouter.deleteSurroundingTextInCodePoints(beforeCodePoints, afterCodePoints);
    }
}
