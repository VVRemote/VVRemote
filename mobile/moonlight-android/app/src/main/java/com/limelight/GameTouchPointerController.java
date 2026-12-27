package com.limelight;

import android.content.Context;
import android.os.Build;
import android.os.VibrationEffect;
import android.os.Vibrator;
import android.view.InputDevice;
import android.view.MotionEvent;
import android.view.View;

import androidx.annotation.Nullable;

import com.limelight.binding.input.touch.TouchContext;
import com.limelight.binding.input.touch.TrackpadContext;
import com.limelight.binding.input.virtual_controller.VirtualController;
import com.limelight.nvstream.input.MouseButtonPacket;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.vibe.VibeMouseButtons;

/**
 * Touch, mouse pointer, trackpad gesture, and mouse-mode router extracted from {@link Game},
 * delegating native multi-touch/stylus packet encoding and two-stage {@link com.limelight.utils.PanZoomHandler}
 * coordinate inverse-transformation to {@link GameStylusAndTouchPacketSender}, and reporting active
 * state closed-loop to {@link com.limelight.binding.input.StreamInputDrainCoordinator}.
 */
final class GameTouchPointerController {

    private static final int STYLUS_DOWN_DEAD_ZONE_DELAY = 100;
    private static final int STYLUS_DOWN_DEAD_ZONE_RADIUS = 20;
    private static final int STYLUS_UP_DEAD_ZONE_DELAY = 150;
    private static final int STYLUS_UP_DEAD_ZONE_RADIUS = 50;
    private static final int THREE_FINGER_TAP_THRESHOLD = 300;
    private static final int FOUR_FINGER_TAP_THRESHOLD = 300;
    private static final int FIVE_FINGER_TAP_THRESHOLD = 300;

    private final Game game;
    private final GameStylusAndTouchPacketSender packetSender;
    private final GameTrackpadInput trackpad;
    private final GameDirectTouchDrag directDrag;
    final TouchContext[] touchContextMap = new TouchContext[2];
    final TouchContext[] trackpadContextMap = new TouchContext[2];

    int lastButtonState = 0;
    boolean isDragging = false;
    private boolean pendingDrag = false;
    private boolean synthClickPending = false;
    private boolean pointerSwiping = false;
    private long synthTouchDownTime = 0;
    private float lastTouchDownX, lastTouchDownY;
    private final Runnable synthHoldPressRunnable = new Runnable() {
        @Override
        public void run() {
            if (synthClickPending && pendingDrag && !isDragging && game.hasActiveInputTransport()) {
                pendingDrag = false;
                isDragging = true;
                if (game.prefConfig != null && game.prefConfig.trackpadDragDropVibration) {
                    Vibrator vibrator = (Vibrator) game.getSystemService(Context.VIBRATOR_SERVICE);
                    if (vibrator != null) {
                        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                            vibrator.vibrate(VibrationEffect.createOneShot(20, 127));
                        } else {
                            vibrator.vibrate(20);
                        }
                    }
                }
                game.keyboardInputController.notifyCursorBreak();
                game.inputDrainCoordinator.recordVirtualMouseButton(MouseButtonPacket.BUTTON_LEFT, true);
                GameMouseModeSwitcher.sendMouseButtonPreferConnOrVsp(game, MouseButtonPacket.BUTTON_LEFT, true);
            }
        }
    };

    private long lastAbsTouchUpTime = 0;
    private long lastAbsTouchDownTime = 0;
    private float lastAbsTouchUpX, lastAbsTouchUpY;
    private float lastAbsTouchDownX, lastAbsTouchDownY;

    private long threeFingerDownTime = 0;
    private long fourFingerDownTime = 0;
    private long fiveFingerDownTime = 0;
    private GameVirtualMouse virtualMouse;
    private boolean mouseInPip, mouseInDrawer;
    private int keyboardTop;

    GameTouchPointerController(Game game) {
        this.game = game;
        this.packetSender = new GameStylusAndTouchPacketSender(game);
        this.trackpad = new GameTrackpadInput(game);
        this.directDrag = new GameDirectTouchDrag(game, packetSender);
    }

    GameStylusAndTouchPacketSender getPacketSenderForTest() { return packetSender; }

    void dispatchUpdateMousePositionForTest(@Nullable View touchedView, MotionEvent event) {
        updateMousePosition(touchedView, event);
    }

    void initTrackpadContexts() {
        if (game.conn == null || game.prefConfig == null) return;
        PreferenceConfiguration prefConfig = game.prefConfig;
        for (int i = 0; i < trackpadContextMap.length; i++) {
            trackpadContextMap[i] = new TrackpadContext(
                    game.conn, i, prefConfig.trackpadSwapAxis,
                    prefConfig.trackpadSensitivityX, prefConfig.trackpadSensitivityY);
        }
    }

    void resetTransientDragAndGestureState() {
        if (game.timerHandler != null) {
            game.timerHandler.removeCallbacks(synthHoldPressRunnable);
        }
        trackpad.cancel();
        directDrag.reset();
        isDragging = false;
        pendingDrag = false;
        synthClickPending = false;
        pointerSwiping = false;
        packetSender.clearSensitivityState();
    }

    void onInputDeviceRemoved(int id) {
        trackpad.onDeviceRemoved(id);
        directDrag.onDeviceRemoved(id);
    }

    private static TouchContext getTouchContext(int actionIndex, TouchContext[] inputContextMap) {
        return (actionIndex >= 0 && actionIndex < inputContextMap.length) ? inputContextMap[actionIndex] : null;
    }

    private boolean hasLiveVspHandle() {
        return game.vibeSessionCoordinator != null && game.vibeSessionCoordinator.getActiveClientHandle() > 0L;
    }

    @SuppressWarnings("deprecation")
    boolean handleMotionEvent(@Nullable View view, MotionEvent event) {
        if (event == null || !game.hasActiveInputTransport() || game.keyboardTranslator == null) return false;
        if (game.isSidebarMenuOpen() || !game.grabbedInput || game.prefConfig == null) return false;
        if (game.prefConfig.ignoreSynthEvents && event.getDeviceId() <= 0) return false;

        int eventSource = event.getSource();
        int deviceSources = event.getDevice() != null ? event.getDevice().getSources() : 0;
        if ((eventSource & InputDevice.SOURCE_CLASS_JOYSTICK) != 0) {
            if (game.controllerHandler != null && game.controllerHandler.handleMotionEvent(event)) return true;
        } else if ((deviceSources & InputDevice.SOURCE_CLASS_JOYSTICK) != 0
                && game.controllerHandler != null
                && game.controllerHandler.tryHandleTouchpadEvent(event)) {
            return true;
        } else if ((eventSource & InputDevice.SOURCE_CLASS_POINTER) != 0
                || (eventSource & InputDevice.SOURCE_CLASS_POSITION) != 0
                || eventSource == InputDevice.SOURCE_MOUSE_RELATIVE) {
            int actionMasked = event.getActionMasked();
            if (actionMasked == MotionEvent.ACTION_DOWN
                    || actionMasked == MotionEvent.ACTION_POINTER_DOWN
                    || actionMasked == MotionEvent.ACTION_BUTTON_PRESS) {
                game.keyboardInputController.notifyCursorBreak();
            }
            // External pads may change source and tool type as Android grants
            // pointer capture. They do not depend on the on-screen input mode.
            if (virtualMouse != null && GameTrackpadInput.isExternalPointer(event)) {
                virtualMouse.useHardwarePointer();
            }
            if (game.conn == null && GameTrackpadInput.accepts(event)) return trackpad.handle(event);
            if (event.isFromSource(InputDevice.SOURCE_TOUCHPAD) && actionMasked == MotionEvent.ACTION_SCROLL)
                return trackpad.scroll(event);
            boolean hasActionButton = Build.VERSION.SDK_INT < Build.VERSION_CODES.M
                    ? event.getButtonState() != 0 : event.getActionButton() != 0;
            if (eventSource == InputDevice.SOURCE_MOUSE
                    || ((eventSource & InputDevice.SOURCE_CLASS_POSITION) != 0 && hasActionButton)
                    || (eventSource == InputDevice.SOURCE_MOUSE_RELATIVE
                    || (event.getPointerCount() >= 1
                    && (event.getToolType(0) == MotionEvent.TOOL_TYPE_MOUSE
                    || event.getToolType(0) == MotionEvent.TOOL_TYPE_STYLUS
                    || event.getToolType(0) == MotionEvent.TOOL_TYPE_ERASER))
                    || eventSource == 12290)) {
                return handlePointerOrMouseDeviceEvent(view, event, eventSource);
            }
            return handleFingerTouchEvent(view, event, eventSource);
        }
        return false;
    }

    @SuppressWarnings("deprecation")
    private boolean handlePointerOrMouseDeviceEvent(@Nullable View view, MotionEvent event, int eventSource) {
        PreferenceConfiguration prefConfig = game.prefConfig;
        final int action = event.getActionMasked();
        final boolean vspMouse = game.conn == null && hasLiveVspHandle()
                && (event.isFromSource(InputDevice.SOURCE_MOUSE)
                    || event.isFromSource(InputDevice.SOURCE_MOUSE_RELATIVE))
                && event.getToolType(0) != MotionEvent.TOOL_TYPE_STYLUS
                && event.getToolType(0) != MotionEvent.TOOL_TYPE_ERASER;
        // A button-only event may have no coordinates (or zeros) and a
        // separate actionButton. Never move the remote cursor to that origin.
        if (vspMouse && (action == MotionEvent.ACTION_BUTTON_PRESS ||
                action == MotionEvent.ACTION_BUTTON_RELEASE || action == MotionEvent.ACTION_CANCEL)) {
            return trackpad.handleMouseButtons(event);
        }
        int buttonState = event.getButtonState();
        int changedButtons = buttonState ^ lastButtonState;

        if ((eventSource & InputDevice.SOURCE_CLASS_POSITION) != 0
                && event.getPointerCount() == 2
                && Build.VERSION.SDK_INT >= Build.VERSION_CODES.M
                && event.getActionButton() == MotionEvent.BUTTON_PRIMARY) {
            if (event.getActionMasked() == MotionEvent.ACTION_BUTTON_PRESS) buttonState |= MotionEvent.BUTTON_SECONDARY;
            else if (event.getActionMasked() == MotionEvent.ACTION_BUTTON_RELEASE) buttonState &= ~MotionEvent.BUTTON_SECONDARY;
            buttonState = (buttonState & ~MotionEvent.BUTTON_PRIMARY) | (lastButtonState & MotionEvent.BUTTON_PRIMARY);
            changedButtons = buttonState ^ lastButtonState;
        }

        if (game.inputCaptureProvider == null || !game.inputCaptureProvider.isCapturingActive()) {
            if (vspMouse && (action == MotionEvent.ACTION_DOWN || action == MotionEvent.ACTION_UP))
                return trackpad.handleMouseButtons(event);
            return true;
        }

        View effectiveView = view != null ? view : game.streamContainer;
        if (game.inputCaptureProvider.eventHasRelativeMouseAxes(event)) {
            short deltaX = (short) game.inputCaptureProvider.getRelativeAxisX(event);
            short deltaY = (short) game.inputCaptureProvider.getRelativeAxisY(event);
            if (deltaX != 0 || deltaY != 0) {
                if (game.conn != null) {
                    if (prefConfig.absoluteMouseMode && game.streamContainer != null) {
                        game.conn.sendMouseMoveAsMousePosition(deltaX, deltaY,
                                (short) packetSender.resolveReferenceStreamWidth(),
                                (short) packetSender.resolveReferenceStreamHeight());
                    } else {
                        game.conn.sendMouseMove(deltaX, deltaY);
                    }
                } else if (hasLiveVspHandle()) {
                    game.vibeSessionCoordinator.dispatchPointerKeyAndWheel(
                            deltaX, deltaY, 0, 0, game.vibeSessionCoordinator.getLastButtonFlags(), false, 0, false);
                }
            }
        } else if ((eventSource & InputDevice.SOURCE_CLASS_POSITION) != 0) {
            InputDevice device = event.getDevice();
            if (device != null && (game.conn != null || hasLiveVspHandle())) {
                InputDevice.MotionRange xRange = device.getMotionRange(MotionEvent.AXIS_X, eventSource);
                InputDevice.MotionRange yRange = device.getMotionRange(MotionEvent.AXIS_Y, eventSource);
                if (xRange != null && yRange != null && xRange.getMin() == 0 && yRange.getMin() == 0) {
                    int xMax = (int) xRange.getMax();
                    int yMax = (int) yRange.getMax();
                    if (game.conn != null) {
                        if (xMax <= Short.MAX_VALUE && yMax <= Short.MAX_VALUE) {
                            game.conn.sendMousePosition((short) event.getX(), (short) event.getY(), (short) xMax, (short) yMax);
                        }
                    } else if (xMax > 0 && yMax > 0) {
                        game.vibeSessionCoordinator.dispatchAbsoluteMouseNormalized(
                                Math.round((event.getX() / (float) xMax) * 65535.0f),
                                Math.round((event.getY() / (float) yMax) * 65535.0f));
                    }
                }
            }
        } else if (packetSender.trySendPenEvent(view != null ? view : game.streamContainer, event)) {
            return true;
        } else if (effectiveView != null) {
            if (event.getToolType(0) == MotionEvent.TOOL_TYPE_FINGER) {
                if (handleDesktopFingerEmulatedPointer(effectiveView, event, eventSource)) return true;
            } else {
                updateMousePosition(view, event);
            }
        }

        if (game.conn == null) {
            if (vspMouse) return trackpad.handleMouseButtons(event);
            if (hasLiveVspHandle()) {
                int wV = event.getActionMasked() == MotionEvent.ACTION_SCROLL
                        ? Math.round(event.getAxisValue(MotionEvent.AXIS_VSCROLL) * 120f) : 0;
                int wH = event.getActionMasked() == MotionEvent.ACTION_SCROLL
                        ? Math.round(event.getAxisValue(MotionEvent.AXIS_HSCROLL) * 120f) : 0;
                int vspBtns = VibeMouseButtons.fromMotionEvent(buttonState, prefConfig.mouseNavButtons);
                if (wV != 0 || wH != 0 || changedButtons != 0) {
                    game.vibeSessionCoordinator.dispatchPointerKeyAndWheel(0, 0, wV, wH, vspBtns, false, 0, false);
                }
                dispatchStylusFallbackButtons(view, event);
            }
            lastButtonState = buttonState;
            return true;
        }

        if (event.getActionMasked() == MotionEvent.ACTION_SCROLL) {
            game.conn.sendMouseHighResScroll((short) (event.getAxisValue(MotionEvent.AXIS_VSCROLL) * 120));
            game.conn.sendMouseHighResHScroll((short) (event.getAxisValue(MotionEvent.AXIS_HSCROLL) * 120));
        }

        dispatchConnButtonTransition(changedButtons, buttonState, MotionEvent.BUTTON_PRIMARY, MouseButtonPacket.BUTTON_LEFT);
        dispatchConnButtonTransition(changedButtons, buttonState,
                MotionEvent.BUTTON_SECONDARY | MotionEvent.BUTTON_STYLUS_PRIMARY, MouseButtonPacket.BUTTON_RIGHT);
        dispatchConnButtonTransition(changedButtons, buttonState,
                MotionEvent.BUTTON_TERTIARY | MotionEvent.BUTTON_STYLUS_SECONDARY, MouseButtonPacket.BUTTON_MIDDLE);
        if (prefConfig.mouseNavButtons) {
            dispatchConnButtonTransition(changedButtons, buttonState, MotionEvent.BUTTON_BACK, MouseButtonPacket.BUTTON_X1);
            dispatchConnButtonTransition(changedButtons, buttonState, MotionEvent.BUTTON_FORWARD, MouseButtonPacket.BUTTON_X2);
        }

        dispatchStylusFallbackButtons(view, event);
        lastButtonState = buttonState;
        return true;
    }

    private void dispatchConnButtonTransition(int changedButtons, int buttonState, int mask, byte mouseButton) {
        if ((changedButtons & mask) == 0) return;
        if ((buttonState & mask) != 0) {
            game.keyboardInputController.notifyCursorBreak();
            game.conn.sendMouseButtonDown(mouseButton);
        } else {
            game.conn.sendMouseButtonUp(mouseButton);
        }
    }

    private void dispatchStylusFallbackButtons(@Nullable View view, MotionEvent event) {
        if (event.getPointerCount() != 1 || event.getActionIndex() != 0) return;
        int toolType = event.getToolType(0);
        if (toolType != MotionEvent.TOOL_TYPE_STYLUS && toolType != MotionEvent.TOOL_TYPE_ERASER) return;
        byte btn = toolType == MotionEvent.TOOL_TYPE_STYLUS
                ? MouseButtonPacket.BUTTON_LEFT : MouseButtonPacket.BUTTON_RIGHT;
        float[] mappedXY = packetSender.getScratchNormXY();
        packetSender.mapViewPointToStreamNormalized(view, event.getX(0), event.getY(0), mappedXY);
        float mappedPxX = mappedXY[0] * packetSender.resolveReferenceStreamWidth();
        float mappedPxY = mappedXY[1] * packetSender.resolveReferenceStreamHeight();
        int action = event.getActionMasked();
        if (action == MotionEvent.ACTION_DOWN) {
            lastAbsTouchDownTime = event.getEventTime();
            lastAbsTouchDownX = mappedPxX;
            lastAbsTouchDownY = mappedPxY;
            game.keyboardInputController.notifyCursorBreak();
            game.inputDrainCoordinator.recordVirtualMouseButton(btn, true);
            GameMouseModeSwitcher.sendMouseButtonPreferConnOrVsp(game, btn, true);
        } else if (action == MotionEvent.ACTION_UP || action == MotionEvent.ACTION_CANCEL) {
            lastAbsTouchUpTime = event.getEventTime();
            lastAbsTouchUpX = mappedPxX;
            lastAbsTouchUpY = mappedPxY;
            game.inputDrainCoordinator.recordVirtualMouseButton(btn, false);
            GameMouseModeSwitcher.sendMouseButtonPreferConnOrVsp(game, btn, false);
        }
    }

    @SuppressWarnings("deprecation")
    private boolean handleDesktopFingerEmulatedPointer(View view, MotionEvent event, int eventSource) {
        PreferenceConfiguration prefConfig = game.prefConfig;
        int eventAction = event.getActionMasked();
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q
                && event.getClassification() == MotionEvent.CLASSIFICATION_TWO_FINGER_SWIPE) {
            if (!pointerSwiping) {
                pointerSwiping = true;
                handleTouchInput(view, event, trackpadContextMap, false, prefConfig.trackpadSwapAxis,
                        MotionEvent.ACTION_POINTER_DOWN, 1, 2);
            }
            return handleTouchInput(view, event, trackpadContextMap, false, prefConfig.trackpadSwapAxis,
                    MotionEvent.ACTION_MOVE, 1, 2);
        } else if (pointerSwiping && eventAction == MotionEvent.ACTION_UP) {
            pointerSwiping = false;
            synthClickPending = false;
            handleTouchInput(view, event, trackpadContextMap, false, prefConfig.trackpadSwapAxis,
                    MotionEvent.ACTION_POINTER_UP, 1, 2);
            return true;
        }

        double positionDelta = Math.hypot(event.getX() - lastTouchDownX, event.getY() - lastTouchDownY);
        if (synthClickPending
                && event.getEventTime() - synthTouchDownTime >= prefConfig.trackpadDragDropThreshold) {
            if (positionDelta > 50) {
                pendingDrag = false;
            } else if (pendingDrag) {
                pendingDrag = false;
                isDragging = true;
                if (prefConfig.trackpadDragDropVibration) {
                    Vibrator vibrator = (Vibrator) game.getSystemService(Context.VIBRATOR_SERVICE);
                    if (vibrator != null) {
                        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                            vibrator.vibrate(VibrationEffect.createOneShot(20, 127));
                        } else {
                            vibrator.vibrate(20);
                        }
                    }
                }
                game.keyboardInputController.notifyCursorBreak();
                game.inputDrainCoordinator.recordVirtualMouseButton(MouseButtonPacket.BUTTON_LEFT, true);
                GameMouseModeSwitcher.sendMouseButtonPreferConnOrVsp(game, MouseButtonPacket.BUTTON_LEFT, true);
                return true;
            }
        }

        switch (eventAction) {
            case MotionEvent.ACTION_HOVER_MOVE:
            case MotionEvent.ACTION_MOVE:
                updateMousePosition(view, event);
                return true;
            case MotionEvent.ACTION_HOVER_EXIT:
            case MotionEvent.ACTION_DOWN:
                pendingDrag = true;
                synthClickPending = true;
                lastTouchDownX = event.getX();
                lastTouchDownY = event.getY();
                synthTouchDownTime = event.getEventTime();
                if (game.timerHandler != null && prefConfig != null) {
                    game.timerHandler.removeCallbacks(synthHoldPressRunnable);
                    game.timerHandler.postDelayed(
                            synthHoldPressRunnable,
                            Math.max(150, prefConfig.trackpadDragDropThreshold));
                }
                return true;
            case MotionEvent.ACTION_HOVER_ENTER:
            case MotionEvent.ACTION_UP:
                if (game.timerHandler != null) {
                    game.timerHandler.removeCallbacks(synthHoldPressRunnable);
                }
                if (synthClickPending) {
                    long timeDiff = event.getEventTime() - synthTouchDownTime;
                    if (game.hasActiveInputTransport()) {
                        if ((eventSource == 12290 && timeDiff < 120) || (eventSource != 12290 && timeDiff < 20)) {
                            game.keyboardInputController.notifyCursorBreak();
                            GameMouseModeSwitcher.sendMouseButtonPreferConnOrVsp(game, MouseButtonPacket.BUTTON_LEFT, true);
                            GameMouseModeSwitcher.sendMouseButtonPreferConnOrVsp(game, MouseButtonPacket.BUTTON_LEFT, false);
                        } else if (eventSource != 12290 && timeDiff < 120) {
                            game.keyboardInputController.notifyCursorBreak();
                            GameMouseModeSwitcher.sendMouseButtonPreferConnOrVsp(game, MouseButtonPacket.BUTTON_RIGHT, true);
                            GameMouseModeSwitcher.sendMouseButtonPreferConnOrVsp(game, MouseButtonPacket.BUTTON_RIGHT, false);
                        }
                        if (isDragging) {
                            game.inputDrainCoordinator.recordVirtualMouseButton(MouseButtonPacket.BUTTON_LEFT, false);
                            GameMouseModeSwitcher.sendMouseButtonPreferConnOrVsp(game, MouseButtonPacket.BUTTON_LEFT, false);
                        }
                    }
                    isDragging = false;
                    pendingDrag = false;
                    synthClickPending = false;
                }
                return true;
            case MotionEvent.ACTION_BUTTON_PRESS:
            case MotionEvent.ACTION_BUTTON_RELEASE:
                synthClickPending = false;
                return false;
            default:
                return false;
        }
    }

    private boolean handleFingerTouchEvent(@Nullable View view, MotionEvent event, int eventSource) {
        if (event.isFromSource(InputDevice.SOURCE_TOUCHPAD)) {
            return handleTouchInput(view, event, trackpadContextMap, false);
        }
        if (game.virtualController != null
                && (game.virtualController.getControllerMode() == VirtualController.ControllerMode.MoveButtons
                || game.virtualController.getControllerMode() == VirtualController.ControllerMode.ResizeButtons)) {
            return true;
        }
        if (game.isPanZoomMode) {
            if (game.panZoomHandler != null) game.panZoomHandler.handleTouchEvent(event);
            return true;
        }
        PreferenceConfiguration prefConfig = game.prefConfig;
        if (prefConfig.enableMultiTouchGestures) {
            int pointerCount = event.getPointerCount();
            if (pointerCount > 2) {
                int eventAction = event.getActionMasked();
                if ((eventAction == MotionEvent.ACTION_POINTER_DOWN
                        || eventAction == MotionEvent.ACTION_POINTER_UP
                        || eventAction == MotionEvent.ACTION_UP)
                        && handleMultiTouchGesture(event, eventAction, pointerCount, view)) {
                    return true;
                }
            }
        }
        if (!prefConfig.isDirectTouchEffective()) return true;
        View target = view != null ? view : game.streamContainer;
        if (directDrag.handle(target, event, virtualMouse)) return true;
        if (packetSender.trySendTouchEvent(target, event)) {
            if (event.getActionMasked() == MotionEvent.ACTION_DOWN) directDrag.onDown(event);
            return true;
        }
        if (touchContextMap[0] == null) return true;
        return handleTouchInput(view, event, touchContextMap, true);
    }

    private int mapTouchCoordX(@Nullable View touchedView, float rawX, float rawY, float[] scratchXY) {
        packetSender.mapViewPointToStreamUnclampedNormalized(touchedView, rawX, rawY, scratchXY);
        int w = game.streamContainer != null ? Math.max(1, game.streamContainer.getWidth()) : 1;
        return Math.round(scratchXY[0] * w);
    }

    private int mapTouchCoordY(float[] scratchXY) {
        int h = game.streamContainer != null ? Math.max(1, game.streamContainer.getHeight()) : 1;
        return Math.round(scratchXY[1] * h);
    }

    private boolean handleTouchInput(
            @Nullable View touchedView, MotionEvent event, TouchContext[] inputContextMap, boolean isTouchScreen
    ) {
        return handleTouchInput(
                touchedView, event, inputContextMap, isTouchScreen, false,
                event.getActionMasked(), event.getActionIndex(), event.getPointerCount());
    }

    private boolean handleTouchInput(
            @Nullable View touchedView, MotionEvent event, TouchContext[] inputContextMap,
            boolean isTouchScreen, boolean invertAxis, int eventAction, int actionIndex, int pointerCount
    ) {
        TouchContext context = getTouchContext(actionIndex, inputContextMap);
        if (context == null) return false;

        int actualActionIndex = event.getActionIndex();
        int actualPointerCount = event.getPointerCount();
        boolean shouldDuplicateMovement = actualPointerCount < pointerCount;
        float[] scratchXY = packetSender.getScratchNormXY();

        if (eventAction == MotionEvent.ACTION_MOVE) {
            for (int i = 0; i < event.getHistorySize(); i++) {
                for (TouchContext ctx : inputContextMap) {
                    if (ctx != null && ctx.getActionIndex() < pointerCount) {
                        int aIdx = shouldDuplicateMovement ? 0 : ctx.getActionIndex();
                        float rawHx = event.getHistoricalX(aIdx, i);
                        float rawHy = event.getHistoricalY(aIdx, i);
                        int hx = isTouchScreen ? mapTouchCoordX(touchedView, rawHx, rawHy, scratchXY) : (int) rawHx;
                        int hy = isTouchScreen ? mapTouchCoordY(scratchXY) : (int) rawHy;
                        if (invertAxis) ctx.touchMoveEvent(hy, hx, event.getHistoricalEventTime(i));
                        else ctx.touchMoveEvent(hx, hy, event.getHistoricalEventTime(i));
                    }
                }
            }
            for (TouchContext ctx : inputContextMap) {
                if (ctx != null && ctx.getActionIndex() < pointerCount) {
                    int aIdx = shouldDuplicateMovement ? 0 : ctx.getActionIndex();
                    float rawCx = event.getX(aIdx);
                    float rawCy = event.getY(aIdx);
                    int cx = isTouchScreen ? mapTouchCoordX(touchedView, rawCx, rawCy, scratchXY) : (int) rawCx;
                    int cy = isTouchScreen ? mapTouchCoordY(scratchXY) : (int) rawCy;
                    if (invertAxis) ctx.touchMoveEvent(cy, cx, event.getEventTime());
                    else ctx.touchMoveEvent(cx, cy, event.getEventTime());
                }
            }
            return true;
        }

        float rawEventX = event.getX(actualActionIndex);
        float rawEventY = event.getY(actualActionIndex);
        int eventX = isTouchScreen ? mapTouchCoordX(touchedView, rawEventX, rawEventY, scratchXY) : (int) rawEventX;
        int eventY = isTouchScreen ? mapTouchCoordY(scratchXY) : (int) rawEventY;

        switch (eventAction) {
            case MotionEvent.ACTION_POINTER_DOWN:
            case MotionEvent.ACTION_DOWN:
                for (TouchContext touchContext : inputContextMap) {
                    if (touchContext != null) touchContext.setPointerCount(pointerCount);
                }
                context.touchDownEvent(eventX, eventY, event.getEventTime(), true);
                break;
            case MotionEvent.ACTION_POINTER_UP:
            case MotionEvent.ACTION_UP:
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU
                        && (event.getFlags() & MotionEvent.FLAG_CANCELED) != 0) {
                    context.cancelTouch();
                } else {
                    context.touchUpEvent(eventX, eventY, event.getEventTime());
                }
                for (TouchContext touchContext : inputContextMap) {
                    if (touchContext != null) touchContext.setPointerCount(pointerCount - 1);
                }
                if (actionIndex == 0 && pointerCount > 1 && !context.isCancelled()) {
                    float rawP1X = event.getX(1);
                    float rawP1Y = event.getY(1);
                    int pointer1X = isTouchScreen ? mapTouchCoordX(touchedView, rawP1X, rawP1Y, scratchXY) : (int) rawP1X;
                    int pointer1Y = isTouchScreen ? mapTouchCoordY(scratchXY) : (int) rawP1Y;
                    context.touchDownEvent(pointer1X, pointer1Y, event.getEventTime(), false);
                }
                break;
            case MotionEvent.ACTION_CANCEL:
                for (TouchContext aTouchContext : inputContextMap) {
                    if (aTouchContext != null) {
                        aTouchContext.cancelTouch();
                        aTouchContext.setPointerCount(0);
                    }
                }
                break;
            default:
                return false;
        }
        return true;
    }

    private boolean handleMultiTouchGesture(MotionEvent event, int eventAction, int pointerCount, @Nullable View view) {
        if (eventAction == MotionEvent.ACTION_POINTER_DOWN) {
            if (pointerCount == 3) {
                threeFingerDownTime = event.getEventTime();
            } else if (pointerCount == 4) {
                threeFingerDownTime = 0;
                fourFingerDownTime = event.getEventTime();
            } else if (pointerCount == 5) {
                threeFingerDownTime = 0;
                fourFingerDownTime = 0;
                fiveFingerDownTime = event.getEventTime();
            }
        }
        switch (eventAction) {
            case MotionEvent.ACTION_POINTER_UP:
            case MotionEvent.ACTION_UP:
                long currentEventTime = event.getEventTime();
                if (pointerCount >= 5 && fiveFingerDownTime > 0
                        && currentEventTime - fiveFingerDownTime < FIVE_FINGER_TAP_THRESHOLD) {
                    if (game.prefConfig.enableBackMenu || !game.isFloatingBallVisible()) {
                        game.showGameMenu(game.getPrimaryGamepadDevice());
                    }
                    fiveFingerDownTime = 0;
                    break;
                } else if (pointerCount == 4 && fourFingerDownTime > 0
                        && currentEventTime - fourFingerDownTime < FOUR_FINGER_TAP_THRESHOLD) {
                    game.toggleFullKeyboard();
                    fourFingerDownTime = 0;
                    break;
                } else if (pointerCount == 3 && threeFingerDownTime > 0
                        && currentEventTime - threeFingerDownTime < THREE_FINGER_TAP_THRESHOLD) {
                    game.toggleKeyboard();
                    threeFingerDownTime = 0;
                    break;
                }
                threeFingerDownTime = 0;
                fourFingerDownTime = 0;
                fiveFingerDownTime = 0;
                cancelStaleTouchState(event, view);
                return false;
            default:
                return false;
        }
        cancelStaleTouchState(event, view);
        return true;
    }

    private void cancelStaleTouchState(MotionEvent event, @Nullable View view) {
        if (view != null) {
            MotionEvent cancelEvent = MotionEvent.obtain(event);
            cancelEvent.setAction(MotionEvent.ACTION_CANCEL);
            view.dispatchTouchEvent(cancelEvent);
            cancelEvent.recycle();
        }
        for (TouchContext aTouchContext : touchContextMap) {
            if (aTouchContext != null) aTouchContext.cancelActiveGestureAndTimers();
        }
    }

    private void updateMousePosition(@Nullable View touchedView, MotionEvent event) {
        boolean vspActive = hasLiveVspHandle();
        if ((game.conn == null && !vspActive) || game.streamContainer == null) return;
        float[] scratchXY = packetSender.getScratchNormXY();
        packetSender.mapViewPointToStreamNormalized(touchedView, event.getX(0), event.getY(0), scratchXY);
        int refWidth = packetSender.resolveReferenceStreamWidth();
        int refHeight = packetSender.resolveReferenceStreamHeight();
        float eventX = scratchXY[0] * refWidth;
        float eventY = scratchXY[1] * refHeight;

        if (event.getPointerCount() == 1 && event.getActionIndex() == 0
                && (event.getToolType(0) == MotionEvent.TOOL_TYPE_ERASER
                || event.getToolType(0) == MotionEvent.TOOL_TYPE_STYLUS)) {
            switch (event.getActionMasked()) {
                case MotionEvent.ACTION_DOWN:
                case MotionEvent.ACTION_HOVER_ENTER:
                case MotionEvent.ACTION_HOVER_EXIT:
                case MotionEvent.ACTION_HOVER_MOVE:
                    if (event.getEventTime() - lastAbsTouchUpTime <= STYLUS_UP_DEAD_ZONE_DELAY
                            && Math.hypot(eventX - lastAbsTouchUpX, eventY - lastAbsTouchUpY) <= STYLUS_UP_DEAD_ZONE_RADIUS) {
                        return;
                    }
                    break;
                case MotionEvent.ACTION_MOVE:
                case MotionEvent.ACTION_UP:
                    if (event.getEventTime() - lastAbsTouchDownTime <= STYLUS_DOWN_DEAD_ZONE_DELAY
                            && Math.hypot(eventX - lastAbsTouchDownX, eventY - lastAbsTouchDownY) <= STYLUS_DOWN_DEAD_ZONE_RADIUS) {
                        return;
                    }
                    break;
                default:
                    break;
            }
        }

        if (game.conn != null) {
            int clampedX = Math.min(Math.max(Math.round(eventX), 0), refWidth);
            int clampedY = Math.min(Math.max(Math.round(eventY), 0), refHeight);
            game.conn.sendMousePosition((short) clampedX, (short) clampedY, (short) refWidth, (short) refHeight);
        } else {
            game.cursorRenderer.predict(scratchXY[0], scratchXY[1]);
            game.vibeSessionCoordinator.dispatchAbsoluteMouseNormalized(
                    Math.round(scratchXY[0] * 65535.0f), Math.round(scratchXY[1] * 65535.0f));
        }
    }

    void handleEvdevOrVirtualMouseButton(int buttonId, boolean down) {
        GameMouseModeSwitcher.handleEvdevOrVirtualMouseButton(game, buttonId, down);
    }

    void initMouseMode() {
        if (!game.hasActiveInputTransport() || game.prefConfig == null) return;
        GameMouseModeSwitcher.configureTouch(game, touchContextMap);
        refreshVirtualMouse();
    }

    void selectMouseMode(Context context) { GameMouseModeSwitcher.selectMouseMode(game, this, context); }
    void toggleMouseLocalCursor() { GameMouseModeSwitcher.toggleMouseLocalCursor(game); }

    void setMouseInPip(boolean value) { mouseInPip = value; refreshVirtualMouse(); }
    void setMouseInDrawer(boolean value) { mouseInDrawer = value; refreshVirtualMouse(); }

    void setKeyboardTop(int top) {
        keyboardTop = top;
        if (virtualMouse != null) virtualMouse.setKeyboardTop(top);
    }

    void refreshVirtualMouse() {
        boolean visible = game.connected && !game.sessionTornDown && !mouseInPip && !mouseInDrawer
                && game.prefConfig != null && game.prefConfig.showVirtualMouse;
        if (visible && virtualMouse == null && game.rootView instanceof android.widget.FrameLayout) {
            virtualMouse = new GameVirtualMouse(game, (android.widget.FrameLayout) game.rootView, packetSender);
            virtualMouse.setKeyboardTop(keyboardTop);
        }
        if (virtualMouse != null) virtualMouse.setShown(visible);
    }

    void cancelVirtualMouse(boolean emit) {
        if (virtualMouse != null) virtualMouse.cancel(emit);
    }
}
