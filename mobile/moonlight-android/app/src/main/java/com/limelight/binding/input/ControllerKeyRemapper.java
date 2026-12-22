package com.limelight.binding.input;

import android.os.Build;
import android.view.KeyEvent;

import com.limelight.binding.input.ControllerDeviceContext.InputDeviceContext;
import com.limelight.nvstream.input.ControllerPacket;
import com.limelight.preferences.PreferenceConfiguration;

/**
 * Vendor-specific gamepad scancode remapper, face-button flipper, and button down/up state machine
 * extracted from {@link ControllerHandler}.
 */
final class ControllerKeyRemapper {

    static final int REMAP_IGNORE = -1;
    static final int REMAP_CONSUME = -2;

    private static final int MAXIMUM_BUMPER_UP_DELAY_MS = 100;
    private static final int START_DOWN_TIME_MOUSE_MODE_MS = 750;
    private static final int MINIMUM_BUTTON_DOWN_TIME_MS = 25;
    private static final int QUICK_MENU_FIRST_STAGE_MS = 200;

    private static final int EMULATING_SPECIAL = 0x1;
    private static final int EMULATING_SELECT = 0x2;
    private static final int EMULATING_TOUCHPAD = 0x4;

    private ControllerKeyRemapper() {
    }

    static int handleRemapping(
            InputDeviceContext context,
            KeyEvent event,
            PreferenceConfiguration prefConfig
    ) {
        if (context.ignoreBack && event.getKeyCode() == KeyEvent.KEYCODE_BACK) {
            return REMAP_IGNORE;
        }
        if (context.hasShare && event.getKeyCode() == KeyEvent.KEYCODE_UNKNOWN && event.getScanCode() == 167) {
            return KeyEvent.KEYCODE_MEDIA_RECORD;
        }
        if (context.vendorId == 0x054c
                && event.getKeyCode() == KeyEvent.KEYCODE_BUTTON_SELECT
                && (event.getScanCode() == 317 || context.isDualShockStandaloneTouchpad)) {
            return KeyEvent.KEYCODE_BUTTON_1;
        }
        if (context.vendorId == 0x2dc8 && event.getScanCode() == 306) {
            return KeyEvent.KEYCODE_BUTTON_MODE;
        }

        if ((context.vendorId == 0x057e && context.productId == 0x2009 && Build.VERSION.SDK_INT < Build.VERSION_CODES.Q)
                || (context.vendorId == 0x0f0d && context.productId == 0x00c1)) {
            switch (event.getScanCode()) {
                case 0x130:
                    return KeyEvent.KEYCODE_BUTTON_A;
                case 0x131:
                    return KeyEvent.KEYCODE_BUTTON_B;
                case 0x132:
                    return KeyEvent.KEYCODE_BUTTON_X;
                case 0x133:
                    return KeyEvent.KEYCODE_BUTTON_Y;
                case 0x134:
                    return KeyEvent.KEYCODE_BUTTON_L1;
                case 0x135:
                    return KeyEvent.KEYCODE_BUTTON_R1;
                case 0x136:
                    return KeyEvent.KEYCODE_BUTTON_L2;
                case 0x137:
                    return KeyEvent.KEYCODE_BUTTON_R2;
                case 0x138:
                    return KeyEvent.KEYCODE_BUTTON_SELECT;
                case 0x139:
                    return KeyEvent.KEYCODE_BUTTON_START;
                case 0x13A:
                    return KeyEvent.KEYCODE_BUTTON_THUMBL;
                case 0x13B:
                    return KeyEvent.KEYCODE_BUTTON_THUMBR;
                case 0x13D:
                    return KeyEvent.KEYCODE_BUTTON_MODE;
                default:
                    break;
            }
        }

        if (prefConfig.enableJoyConFix && context.vendorId == 0x057e && context.productId == 0x2006) {
            switch (event.getScanCode()) {
                case 546:
                    return KeyEvent.KEYCODE_DPAD_LEFT;
                case 547:
                    return KeyEvent.KEYCODE_DPAD_RIGHT;
                case 544:
                    return KeyEvent.KEYCODE_DPAD_UP;
                case 545:
                    return KeyEvent.KEYCODE_DPAD_DOWN;
                case 309:
                    return KeyEvent.KEYCODE_BUTTON_MODE;
                case 310:
                    return KeyEvent.KEYCODE_BUTTON_L1;
                case 312:
                    return KeyEvent.KEYCODE_BUTTON_L2;
                case 314:
                    return KeyEvent.KEYCODE_BUTTON_SELECT;
                case 317:
                    return KeyEvent.KEYCODE_BUTTON_THUMBL;
                default:
                    break;
            }
        }

        if (prefConfig.enableJoyConFix && context.vendorId == 0x057e && context.productId == 0x2007) {
            switch (event.getScanCode()) {
                case 307:
                    return KeyEvent.KEYCODE_BUTTON_Y;
                case 308:
                    return KeyEvent.KEYCODE_BUTTON_X;
                case 304:
                    return KeyEvent.KEYCODE_BUTTON_A;
                case 305:
                    return KeyEvent.KEYCODE_BUTTON_B;
                case 311:
                    return KeyEvent.KEYCODE_BUTTON_R1;
                case 313:
                    return KeyEvent.KEYCODE_BUTTON_R2;
                case 315:
                    return KeyEvent.KEYCODE_BUTTON_START;
                case 316:
                    return KeyEvent.KEYCODE_BUTTON_MODE;
                case 318:
                    return KeyEvent.KEYCODE_BUTTON_THUMBR;
                default:
                    break;
            }
        }

        if (context.usesLinuxGamepadStandardFaceButtons) {
            switch (event.getScanCode()) {
                case 304:
                    return KeyEvent.KEYCODE_BUTTON_A;
                case 305:
                    return KeyEvent.KEYCODE_BUTTON_B;
                case 307:
                    return KeyEvent.KEYCODE_BUTTON_Y;
                case 308:
                    return KeyEvent.KEYCODE_BUTTON_X;
                default:
                    break;
            }
        }

        if (context.isNonStandardDualShock4) {
            switch (event.getScanCode()) {
                case 304:
                    return KeyEvent.KEYCODE_BUTTON_X;
                case 305:
                    return KeyEvent.KEYCODE_BUTTON_A;
                case 306:
                    return KeyEvent.KEYCODE_BUTTON_B;
                case 307:
                    return KeyEvent.KEYCODE_BUTTON_Y;
                case 308:
                    return KeyEvent.KEYCODE_BUTTON_L1;
                case 309:
                    return KeyEvent.KEYCODE_BUTTON_R1;
                case 312:
                    return KeyEvent.KEYCODE_BUTTON_SELECT;
                case 313:
                    return KeyEvent.KEYCODE_BUTTON_START;
                case 314:
                    return KeyEvent.KEYCODE_BUTTON_THUMBL;
                case 315:
                    return KeyEvent.KEYCODE_BUTTON_THUMBR;
                case 316:
                    return KeyEvent.KEYCODE_BUTTON_MODE;
                default:
                    return REMAP_CONSUME;
            }
        } else if (context.isServal && event.getKeyCode() == KeyEvent.KEYCODE_UNKNOWN) {
            switch (event.getScanCode()) {
                case 314:
                    return KeyEvent.KEYCODE_BUTTON_SELECT;
                case 315:
                    return KeyEvent.KEYCODE_BUTTON_START;
                default:
                    break;
            }
        } else if (context.isNonStandardXboxBtController) {
            switch (event.getScanCode()) {
                case 306:
                    return KeyEvent.KEYCODE_BUTTON_X;
                case 307:
                    return KeyEvent.KEYCODE_BUTTON_Y;
                case 308:
                    return KeyEvent.KEYCODE_BUTTON_L1;
                case 309:
                    return KeyEvent.KEYCODE_BUTTON_R1;
                case 310:
                    return KeyEvent.KEYCODE_BUTTON_SELECT;
                case 311:
                    return KeyEvent.KEYCODE_BUTTON_START;
                case 312:
                    return KeyEvent.KEYCODE_BUTTON_THUMBL;
                case 313:
                    return KeyEvent.KEYCODE_BUTTON_THUMBR;
                case 139:
                    return KeyEvent.KEYCODE_BUTTON_MODE;
                default:
                    break;
            }
            if (event.getKeyCode() == KeyEvent.KEYCODE_MENU) {
                return KeyEvent.KEYCODE_BUTTON_MODE;
            }
        } else if (context.vendorId == 0x0b05
                && (context.productId == 0x7900 || context.productId == 0x7902)) {
            switch (event.getScanCode()) {
                case 264:
                case 266:
                    return KeyEvent.KEYCODE_BUTTON_START;
                case 265:
                case 267:
                    return KeyEvent.KEYCODE_BUTTON_SELECT;
                default:
                    break;
            }
        }

        if (context.hatXAxis == -1 && context.hatYAxis == -1 && event.getKeyCode() == KeyEvent.KEYCODE_UNKNOWN) {
            switch (event.getScanCode()) {
                case 704:
                    return KeyEvent.KEYCODE_DPAD_LEFT;
                case 705:
                    return KeyEvent.KEYCODE_DPAD_RIGHT;
                case 706:
                    return KeyEvent.KEYCODE_DPAD_UP;
                case 707:
                    return KeyEvent.KEYCODE_DPAD_DOWN;
                default:
                    break;
            }
        }

        int keyCode = event.getKeyCode();
        if (keyCode == KeyEvent.KEYCODE_BACK
                && !event.hasNoModifiers()
                && (event.getFlags() & KeyEvent.FLAG_SOFT_KEYBOARD) != 0) {
            keyCode = KeyEvent.KEYCODE_BUTTON_B;
        }

        if (keyCode == KeyEvent.KEYCODE_BUTTON_START || keyCode == KeyEvent.KEYCODE_MENU) {
            context.backIsStart = false;
        } else if (keyCode == KeyEvent.KEYCODE_BUTTON_SELECT) {
            context.modeIsSelect = false;
        } else if (context.backIsStart && keyCode == KeyEvent.KEYCODE_BACK) {
            return KeyEvent.KEYCODE_BUTTON_START;
        } else if (context.modeIsSelect && keyCode == KeyEvent.KEYCODE_BUTTON_MODE) {
            return KeyEvent.KEYCODE_BUTTON_SELECT;
        } else if (context.searchIsMode && keyCode == KeyEvent.KEYCODE_SEARCH) {
            return KeyEvent.KEYCODE_BUTTON_MODE;
        }
        return keyCode;
    }

    static int flipFaceButtons(int keyCode) {
        switch (keyCode) {
            case KeyEvent.KEYCODE_BUTTON_A:
                return KeyEvent.KEYCODE_BUTTON_B;
            case KeyEvent.KEYCODE_BUTTON_B:
                return KeyEvent.KEYCODE_BUTTON_A;
            case KeyEvent.KEYCODE_BUTTON_X:
                return KeyEvent.KEYCODE_BUTTON_Y;
            case KeyEvent.KEYCODE_BUTTON_Y:
                return KeyEvent.KEYCODE_BUTTON_X;
            default:
                return keyCode;
        }
    }

    static boolean applyButtonUp(ControllerHandler h, InputDeviceContext context, KeyEvent event) {
        int keyCode = handleRemapping(context, event, h.prefConfig);
        if (keyCode < 0) {
            return keyCode == REMAP_CONSUME;
        }
        if (h.prefConfig.flipFaceButtons) {
            keyCode = flipFaceButtons(keyCode);
        }

        int buttonDownTime = (int) (event.getEventTime() - event.getDownTime());
        if (buttonDownTime >= 0 && buttonDownTime < MINIMUM_BUTTON_DOWN_TIME_MS) {
            try {
                Thread.sleep(MINIMUM_BUTTON_DOWN_TIME_MS - buttonDownTime);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
        }

        switch (keyCode) {
            case KeyEvent.KEYCODE_BUTTON_MODE:
                context.inputMap &= ~ControllerPacket.SPECIAL_BUTTON_FLAG;
                break;
            case KeyEvent.KEYCODE_BUTTON_START:
            case KeyEvent.KEYCODE_MENU:
                context.startUpTime = event.getEventTime();
                if ((context.inputMap & ControllerPacket.PLAY_FLAG) != 0
                        && context.startUpTime - context.startDownTime > START_DOWN_TIME_MOUSE_MODE_MS) {
                    if (h.prefConfig.enableBackMenu && context.backMenuPending) {
                        context.backMenuPending = false;
                        h.gestures.showGameMenu(context);
                    } else if (h.prefConfig.mouseEmulation) {
                        context.toggleMouseEmulation();
                    }
                }
                context.inputMap &= ~ControllerPacket.PLAY_FLAG;
                break;
            case KeyEvent.KEYCODE_BACK:
                if (h.prefConfig.backAsGuide) {
                    context.inputMap &= ~ControllerPacket.SPECIAL_BUTTON_FLAG;
                    break;
                }
                // fall through
            case KeyEvent.KEYCODE_BUTTON_SELECT:
                context.inputMap &= ~ControllerPacket.BACK_FLAG;
                break;
            case KeyEvent.KEYCODE_DPAD_LEFT:
                if (context.hatXAxisUsed) return true;
                context.inputMap &= ~ControllerPacket.LEFT_FLAG;
                break;
            case KeyEvent.KEYCODE_DPAD_RIGHT:
                if (context.hatXAxisUsed) return true;
                context.inputMap &= ~ControllerPacket.RIGHT_FLAG;
                break;
            case KeyEvent.KEYCODE_DPAD_UP:
                if (context.hatYAxisUsed) return true;
                context.inputMap &= ~ControllerPacket.UP_FLAG;
                break;
            case KeyEvent.KEYCODE_DPAD_DOWN:
                if (context.hatYAxisUsed) return true;
                context.inputMap &= ~ControllerPacket.DOWN_FLAG;
                break;
            case KeyEvent.KEYCODE_DPAD_UP_LEFT:
                if (context.hatXAxisUsed && context.hatYAxisUsed) return true;
                context.inputMap &= ~(ControllerPacket.UP_FLAG | ControllerPacket.LEFT_FLAG);
                break;
            case KeyEvent.KEYCODE_DPAD_UP_RIGHT:
                if (context.hatXAxisUsed && context.hatYAxisUsed) return true;
                context.inputMap &= ~(ControllerPacket.UP_FLAG | ControllerPacket.RIGHT_FLAG);
                break;
            case KeyEvent.KEYCODE_DPAD_DOWN_LEFT:
                if (context.hatXAxisUsed && context.hatYAxisUsed) return true;
                context.inputMap &= ~(ControllerPacket.DOWN_FLAG | ControllerPacket.LEFT_FLAG);
                break;
            case KeyEvent.KEYCODE_DPAD_DOWN_RIGHT:
                if (context.hatXAxisUsed && context.hatYAxisUsed) return true;
                context.inputMap &= ~(ControllerPacket.DOWN_FLAG | ControllerPacket.RIGHT_FLAG);
                break;
            case KeyEvent.KEYCODE_BUTTON_B:
                context.inputMap &= ~ControllerPacket.B_FLAG;
                break;
            case KeyEvent.KEYCODE_DPAD_CENTER:
            case KeyEvent.KEYCODE_BUTTON_A:
                context.inputMap &= ~ControllerPacket.A_FLAG;
                break;
            case KeyEvent.KEYCODE_BUTTON_X:
                context.inputMap &= ~ControllerPacket.X_FLAG;
                break;
            case KeyEvent.KEYCODE_BUTTON_Y:
                context.inputMap &= ~ControllerPacket.Y_FLAG;
                break;
            case KeyEvent.KEYCODE_BUTTON_L1:
                context.inputMap &= ~ControllerPacket.LB_FLAG;
                context.lastLbUpTime = event.getEventTime();
                break;
            case KeyEvent.KEYCODE_BUTTON_R1:
                context.inputMap &= ~ControllerPacket.RB_FLAG;
                context.lastRbUpTime = event.getEventTime();
                break;
            case KeyEvent.KEYCODE_BUTTON_THUMBL:
                context.inputMap &= ~ControllerPacket.LS_CLK_FLAG;
                break;
            case KeyEvent.KEYCODE_BUTTON_THUMBR:
                context.inputMap &= ~ControllerPacket.RS_CLK_FLAG;
                break;
            case KeyEvent.KEYCODE_MEDIA_RECORD:
                context.inputMap &= ~ControllerPacket.MISC_FLAG;
                break;
            case KeyEvent.KEYCODE_BUTTON_1:
                context.inputMap &= ~ControllerPacket.TOUCHPAD_FLAG;
                break;
            case KeyEvent.KEYCODE_BUTTON_L2:
                if (context.leftTriggerAxisUsed) return true;
                context.leftTrigger = 0;
                break;
            case KeyEvent.KEYCODE_BUTTON_R2:
                if (context.rightTriggerAxisUsed) return true;
                context.rightTrigger = 0;
                break;
            case KeyEvent.KEYCODE_UNKNOWN:
                if (!applyPaddleFlag(context, event.getScanCode(), false)) {
                    return false;
                }
                break;
            default:
                return false;
        }

        if ((context.emulatingButtonFlags & EMULATING_SELECT) != 0
                && ((context.inputMap & ControllerPacket.PLAY_FLAG) == 0
                || (context.inputMap & ControllerPacket.LB_FLAG) == 0)) {
            context.inputMap &= ~ControllerPacket.BACK_FLAG;
            context.emulatingButtonFlags &= ~EMULATING_SELECT;
        }
        if ((context.emulatingButtonFlags & EMULATING_SPECIAL) != 0
                && ((context.inputMap & ControllerPacket.PLAY_FLAG) == 0
                || ((context.inputMap & ControllerPacket.BACK_FLAG) == 0
                && (context.inputMap & ControllerPacket.RB_FLAG) == 0))) {
            context.inputMap &= ~ControllerPacket.SPECIAL_BUTTON_FLAG;
            context.emulatingButtonFlags &= ~EMULATING_SPECIAL;
        }
        if ((context.emulatingButtonFlags & EMULATING_TOUCHPAD) != 0
                && ((context.inputMap & ControllerPacket.BACK_FLAG) == 0
                || (context.inputMap & ControllerPacket.LB_FLAG) == 0)) {
            context.inputMap &= ~ControllerPacket.TOUCHPAD_FLAG;
            context.emulatingButtonFlags &= ~EMULATING_TOUCHPAD;
        }

        h.sendControllerInputPacket(context);
        if (context.pendingExit && context.inputMap == 0) {
            h.activityContext.finish();
        }
        return true;
    }

    static boolean applyButtonDown(ControllerHandler h, InputDeviceContext context, KeyEvent event) {
        int keyCode = handleRemapping(context, event, h.prefConfig);
        if (keyCode < 0) {
            return keyCode == REMAP_CONSUME;
        }
        if (h.prefConfig.flipFaceButtons) {
            keyCode = flipFaceButtons(keyCode);
        }

        switch (keyCode) {
            case KeyEvent.KEYCODE_BUTTON_MODE:
                context.hasMode = true;
                context.inputMap |= ControllerPacket.SPECIAL_BUTTON_FLAG;
                break;
            case KeyEvent.KEYCODE_BUTTON_START:
            case KeyEvent.KEYCODE_MENU:
                if (event.getRepeatCount() == 0) {
                    context.startDownTime = event.getEventTime();
                    context.backMenuPending =
                            (context.startDownTime - context.startUpTime <= QUICK_MENU_FIRST_STAGE_MS);
                }
                context.inputMap |= ControllerPacket.PLAY_FLAG;
                break;
            case KeyEvent.KEYCODE_BACK:
                if (h.prefConfig.backAsGuide) {
                    context.hasSelect = true;
                    context.inputMap |= ControllerPacket.SPECIAL_BUTTON_FLAG;
                    break;
                }
                // fall through
            case KeyEvent.KEYCODE_BUTTON_SELECT:
                context.hasSelect = true;
                context.inputMap |= ControllerPacket.BACK_FLAG;
                break;
            case KeyEvent.KEYCODE_DPAD_LEFT:
                if (context.hatXAxisUsed) return true;
                context.inputMap |= ControllerPacket.LEFT_FLAG;
                break;
            case KeyEvent.KEYCODE_DPAD_RIGHT:
                if (context.hatXAxisUsed) return true;
                context.inputMap |= ControllerPacket.RIGHT_FLAG;
                break;
            case KeyEvent.KEYCODE_DPAD_UP:
                if (context.hatYAxisUsed) return true;
                context.inputMap |= ControllerPacket.UP_FLAG;
                break;
            case KeyEvent.KEYCODE_DPAD_DOWN:
                if (context.hatYAxisUsed) return true;
                context.inputMap |= ControllerPacket.DOWN_FLAG;
                break;
            case KeyEvent.KEYCODE_DPAD_UP_LEFT:
                if (context.hatXAxisUsed && context.hatYAxisUsed) return true;
                context.inputMap |= ControllerPacket.UP_FLAG | ControllerPacket.LEFT_FLAG;
                break;
            case KeyEvent.KEYCODE_DPAD_UP_RIGHT:
                if (context.hatXAxisUsed && context.hatYAxisUsed) return true;
                context.inputMap |= ControllerPacket.UP_FLAG | ControllerPacket.RIGHT_FLAG;
                break;
            case KeyEvent.KEYCODE_DPAD_DOWN_LEFT:
                if (context.hatXAxisUsed && context.hatYAxisUsed) return true;
                context.inputMap |= ControllerPacket.DOWN_FLAG | ControllerPacket.LEFT_FLAG;
                break;
            case KeyEvent.KEYCODE_DPAD_DOWN_RIGHT:
                if (context.hatXAxisUsed && context.hatYAxisUsed) return true;
                context.inputMap |= ControllerPacket.DOWN_FLAG | ControllerPacket.RIGHT_FLAG;
                break;
            case KeyEvent.KEYCODE_BUTTON_B:
                context.inputMap |= ControllerPacket.B_FLAG;
                break;
            case KeyEvent.KEYCODE_DPAD_CENTER:
            case KeyEvent.KEYCODE_BUTTON_A:
                context.inputMap |= ControllerPacket.A_FLAG;
                break;
            case KeyEvent.KEYCODE_BUTTON_X:
                context.inputMap |= ControllerPacket.X_FLAG;
                break;
            case KeyEvent.KEYCODE_BUTTON_Y:
                context.inputMap |= ControllerPacket.Y_FLAG;
                break;
            case KeyEvent.KEYCODE_BUTTON_L1:
                context.inputMap |= ControllerPacket.LB_FLAG;
                break;
            case KeyEvent.KEYCODE_BUTTON_R1:
                context.inputMap |= ControllerPacket.RB_FLAG;
                break;
            case KeyEvent.KEYCODE_BUTTON_THUMBL:
                context.inputMap |= ControllerPacket.LS_CLK_FLAG;
                break;
            case KeyEvent.KEYCODE_BUTTON_THUMBR:
                context.inputMap |= ControllerPacket.RS_CLK_FLAG;
                break;
            case KeyEvent.KEYCODE_MEDIA_RECORD:
                context.inputMap |= ControllerPacket.MISC_FLAG;
                break;
            case KeyEvent.KEYCODE_BUTTON_1:
                context.inputMap |= ControllerPacket.TOUCHPAD_FLAG;
                break;
            case KeyEvent.KEYCODE_BUTTON_L2:
                if (context.leftTriggerAxisUsed) return true;
                context.leftTrigger = (byte) 0xFF;
                break;
            case KeyEvent.KEYCODE_BUTTON_R2:
                if (context.rightTriggerAxisUsed) return true;
                context.rightTrigger = (byte) 0xFF;
                break;
            case KeyEvent.KEYCODE_UNKNOWN:
                if (!applyPaddleFlag(context, event.getScanCode(), true)) {
                    return false;
                }
                break;
            default:
                return false;
        }

        if (context.inputMap == (ControllerPacket.BACK_FLAG | ControllerPacket.PLAY_FLAG
                | ControllerPacket.LB_FLAG | ControllerPacket.RB_FLAG)) {
            context.pendingExit = true;
        }

        if (!context.hasSelect) {
            if (context.inputMap == (ControllerPacket.PLAY_FLAG | ControllerPacket.LB_FLAG)
                    || (context.inputMap == ControllerPacket.PLAY_FLAG
                    && event.getEventTime() - context.lastLbUpTime <= MAXIMUM_BUMPER_UP_DELAY_MS)) {
                context.inputMap &= ~(ControllerPacket.PLAY_FLAG | ControllerPacket.LB_FLAG);
                context.inputMap |= ControllerPacket.BACK_FLAG;
                context.emulatingButtonFlags |= EMULATING_SELECT;
            }
        } else if (context.needsClickpadEmulation) {
            if (context.inputMap == (ControllerPacket.BACK_FLAG | ControllerPacket.LB_FLAG)
                    || (context.inputMap == ControllerPacket.BACK_FLAG
                    && event.getEventTime() - context.lastLbUpTime <= MAXIMUM_BUMPER_UP_DELAY_MS)) {
                context.inputMap &= ~(ControllerPacket.BACK_FLAG | ControllerPacket.LB_FLAG);
                context.inputMap |= ControllerPacket.TOUCHPAD_FLAG;
                context.emulatingButtonFlags |= EMULATING_TOUCHPAD;
            }
        }

        if (!context.hasMode) {
            if (context.hasSelect) {
                if (context.inputMap == (ControllerPacket.PLAY_FLAG | ControllerPacket.BACK_FLAG)) {
                    context.inputMap &= ~(ControllerPacket.PLAY_FLAG | ControllerPacket.BACK_FLAG);
                    context.inputMap |= ControllerPacket.SPECIAL_BUTTON_FLAG;
                    context.emulatingButtonFlags |= EMULATING_SPECIAL;
                }
            } else if (context.inputMap == (ControllerPacket.PLAY_FLAG | ControllerPacket.RB_FLAG)
                    || (context.inputMap == ControllerPacket.PLAY_FLAG
                    && event.getEventTime() - context.lastRbUpTime <= MAXIMUM_BUMPER_UP_DELAY_MS)) {
                context.inputMap &= ~(ControllerPacket.PLAY_FLAG | ControllerPacket.RB_FLAG);
                context.inputMap |= ControllerPacket.SPECIAL_BUTTON_FLAG;
                context.emulatingButtonFlags |= EMULATING_SPECIAL;
            }
        }

        h.sendControllerInputPacket(context);
        return true;
    }

    private static boolean applyPaddleFlag(InputDeviceContext context, int scanCode, boolean down) {
        if (!context.hasPaddles) {
            return false;
        }
        int flag;
        switch (scanCode) {
            case 0x2c4:
                flag = ControllerPacket.PADDLE1_FLAG;
                break;
            case 0x2c5:
                flag = ControllerPacket.PADDLE2_FLAG;
                break;
            case 0x2c6:
                flag = ControllerPacket.PADDLE3_FLAG;
                break;
            case 0x2c7:
                flag = ControllerPacket.PADDLE4_FLAG;
                break;
            default:
                return false;
        }
        if (down) {
            context.inputMap |= flag;
        } else {
            context.inputMap &= ~flag;
        }
        return true;
    }
}
