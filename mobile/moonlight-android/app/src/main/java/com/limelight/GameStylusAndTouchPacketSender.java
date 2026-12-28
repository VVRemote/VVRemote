package com.limelight;

import android.view.InputDevice;
import android.view.MotionEvent;
import android.view.View;

import androidx.annotation.Nullable;

import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.vibe.VibeProtocolConstants;
import com.limelight.vibe.VibeSessionCoordinator;
import com.limelight.vibe.VibeTouchPacketEncoder;

/**
 * Zero-allocation native multi-touch &amp; stylus pen wire packet encoder and two-stage
 * {@link com.limelight.utils.PanZoomHandler} coordinate inverse-transformer extracted from
 * {@link GameTouchPointerController}.
 *
 * <p>Prefers {@code vsp.touch.v1} strictly 8-byte-aligned {@code 16 B + 48 B * N} little-endian
 * multi-contact frames (including normalized {@code contact_major_norm} &amp; {@code contact_minor_norm}
 * touch ellipse axes) via {@link VibeSessionCoordinator#dispatchTouchFrame(long, int, byte[])} when an
 * active VSP/1 QUIC handle is bound, falling back seamlessly to {@link com.limelight.nvstream.NvConnection}.</p>
 */
final class GameStylusAndTouchPacketSender {

    static final int SENSITIVITY_POOL_CAPACITY = 10;
    private static final int CURRENT_SAMPLE_INDEX = -1;

    private final Game game;
    private final GameStreamRecovery recovery;
    private final float[] scratchNormXY = new float[2];
    private final float[] scratchContactArea = new float[2];
    private final float[] scratchMajorCart = new float[2];
    private final float[] scratchMinorCart = new float[2];
    private final float[] scratchVspAxes = new float[2];
    private final int[] scratchTiltXY = new int[2];
    private final int[] scratchSamplePointerIndices = new int[VibeProtocolConstants.MAX_TOUCH_CONTACTS_PER_FRAME];
    private final float[] scratchSampleNormX = new float[VibeProtocolConstants.MAX_TOUCH_CONTACTS_PER_FRAME];
    private final float[] scratchSampleNormY = new float[VibeProtocolConstants.MAX_TOUCH_CONTACTS_PER_FRAME];
    private final SensitivityBean[] sensitivityPool = new SensitivityBean[SENSITIVITY_POOL_CAPACITY];
    private final int[] sensitivityPointerIds = new int[SENSITIVITY_POOL_CAPACITY];

    GameStylusAndTouchPacketSender(Game game) {
        this.game = game;
        recovery = new GameStreamRecovery(game);
        for (int i = 0; i < SENSITIVITY_POOL_CAPACITY; i++) {
            sensitivityPool[i] = new SensitivityBean();
            sensitivityPointerIds[i] = -1;
        }
    }

    int getSensitivityPoolCapacity() {
        return SENSITIVITY_POOL_CAPACITY;
    }

    @Nullable
    SensitivityBean acquireSensitivityBean(int pointerId) {
        int freeSlot = -1;
        for (int i = 0; i < SENSITIVITY_POOL_CAPACITY; i++) {
            int id = sensitivityPointerIds[i];
            if (id == pointerId) {
                return sensitivityPool[i];
            }
            if (id == -1 && freeSlot < 0) {
                freeSlot = i;
            }
        }
        if (freeSlot < 0) {
            return null;
        }
        SensitivityBean bean = sensitivityPool[freeSlot];
        bean.reset();
        sensitivityPointerIds[freeSlot] = pointerId;
        return bean;
    }

    @Nullable
    SensitivityBean findPooledSensitivityBean(int pointerId) {
        for (int i = 0; i < SENSITIVITY_POOL_CAPACITY; i++) {
            if (sensitivityPointerIds[i] == pointerId) {
                return sensitivityPool[i];
            }
        }
        return null;
    }

    void releaseSensitivityBean(int pointerId) {
        for (int i = 0; i < SENSITIVITY_POOL_CAPACITY; i++) {
            if (sensitivityPointerIds[i] == pointerId) {
                sensitivityPool[i].reset();
                sensitivityPointerIds[i] = -1;
                return;
            }
        }
    }

    void clearSensitivityState() {
        for (int i = 0; i < SENSITIVITY_POOL_CAPACITY; i++) {
            sensitivityPool[i].reset();
            sensitivityPointerIds[i] = -1;
        }
    }

    int resolveReferenceStreamWidth() {
        if (game.streamContainer == null) {
            return 1;
        }
        View surface = game.streamContainer.getSurfaceView();
        if (surface != null && surface.getWidth() > 0) {
            return surface.getWidth();
        }
        return Math.max(1, game.streamContainer.getWidth());
    }

    int resolveReferenceStreamHeight() {
        if (game.streamContainer == null) {
            return 1;
        }
        View surface = game.streamContainer.getSurfaceView();
        if (surface != null && surface.getHeight() > 0) {
            return surface.getHeight();
        }
        return Math.max(1, game.streamContainer.getHeight());
    }

    /**
     * Authoritative two-stage inverse geometric transform mapping a point {@code (x, y)} reported
     * in {@code touchedView}'s coordinate space onto unclamped normalized stream coordinates
     * (where {@code [0.0f, 1.0f]} spans the unscaled inner {@code SurfaceView}).
     */
    void mapViewPointToStreamUnclampedNormalized(
            @Nullable View touchedView,
            float x,
            float y,
            float[] outNormXY
    ) {
        View container = game.streamContainer;
        if (container == null) {
            outNormXY[0] = 0.0f;
            outNormXY[1] = 0.0f;
            return;
        }
        View surface = game.streamContainer.getSurfaceView();
        int refW = resolveReferenceStreamWidth();
        int refH = resolveReferenceStreamHeight();

        float sx;
        float sy;
        if (surface != null && touchedView == surface) {
            sx = x;
            sy = y;
        } else {
            float cx;
            float cy;
            if (touchedView == container || touchedView == null) {
                cx = x;
                cy = y;
            } else {
                float tpx = touchedView.getPivotX();
                float tpy = touchedView.getPivotY();
                float tsx = touchedView.getScaleX() != 0.0f ? touchedView.getScaleX() : 1.0f;
                float tsy = touchedView.getScaleY() != 0.0f ? touchedView.getScaleY() : 1.0f;
                float parentX = touchedView.getX() + tpx + (x - tpx) * tsx;
                float parentY = touchedView.getY() + tpy + (y - tpy) * tsy;

                float cpx = container.getPivotX();
                float cpy = container.getPivotY();
                float csx = container.getScaleX() != 0.0f ? container.getScaleX() : 1.0f;
                float csy = container.getScaleY() != 0.0f ? container.getScaleY() : 1.0f;
                cx = cpx + (parentX - container.getX() - cpx) / csx;
                cy = cpy + (parentY - container.getY() - cpy) / csy;
            }
            if (surface != null) {
                float spx = surface.getPivotX();
                float spy = surface.getPivotY();
                float ssx = surface.getScaleX() != 0.0f ? surface.getScaleX() : 1.0f;
                float ssy = surface.getScaleY() != 0.0f ? surface.getScaleY() : 1.0f;
                sx = spx + (cx - surface.getX() - spx) / ssx;
                sy = spy + (cy - surface.getY() - spy) / ssy;
            } else {
                sx = cx;
                sy = cy;
            }
        }
        outNormXY[0] = sx / (float) refW;
        outNormXY[1] = sy / (float) refH;
    }

    void mapViewPointToStreamNormalized(@Nullable View touchedView, float x, float y, float[] outNormXY) {
        mapViewPointToStreamUnclampedNormalized(touchedView, x, y, outNormXY);
        outNormXY[0] = clamp01(outNormXY[0]);
        outNormXY[1] = clamp01(outNormXY[1]);
    }

    private static float clamp01(float v) {
        if (Float.isNaN(v) || v <= 0.0f) {
            return 0.0f;
        }
        return Math.min(v, 1.0f);
    }

    float[] getScratchNormXY() {
        return scratchNormXY;
    }

    private static byte getLiTouchTypeFromEvent(MotionEvent event) {
        switch (event.getActionMasked()) {
            case MotionEvent.ACTION_DOWN:
            case MotionEvent.ACTION_POINTER_DOWN:
                return MoonBridge.LI_TOUCH_EVENT_DOWN;
            case MotionEvent.ACTION_UP:
            case MotionEvent.ACTION_POINTER_UP:
                return ((event.getFlags() & MotionEvent.FLAG_CANCELED) != 0)
                        ? MoonBridge.LI_TOUCH_EVENT_CANCEL
                        : MoonBridge.LI_TOUCH_EVENT_UP;
            case MotionEvent.ACTION_MOVE:
                return MoonBridge.LI_TOUCH_EVENT_MOVE;
            case MotionEvent.ACTION_CANCEL:
                return MoonBridge.LI_TOUCH_EVENT_CANCEL_ALL;
            case MotionEvent.ACTION_HOVER_ENTER:
            case MotionEvent.ACTION_HOVER_MOVE:
                return MoonBridge.LI_TOUCH_EVENT_HOVER;
            case MotionEvent.ACTION_HOVER_EXIT:
                return MoonBridge.LI_TOUCH_EVENT_HOVER_LEAVE;
            case MotionEvent.ACTION_BUTTON_PRESS:
            case MotionEvent.ACTION_BUTTON_RELEASE:
                return MoonBridge.LI_TOUCH_EVENT_BUTTON_ONLY;
            default:
                return -1;
        }
    }

    private void applyRelativeSensitivityInStreamSpace(
            MotionEvent event, float streamX, float streamY,
            int streamWidth, int streamHeight, int pointerIndex, float[] outXY
    ) {
        PreferenceConfiguration prefConfig = game.prefConfig;
        outXY[0] = streamX;
        outXY[1] = streamY;

        int pointerId = event.getPointerId(pointerIndex);
        int action = event.getActionMasked();
        if (action == MotionEvent.ACTION_UP
                || action == MotionEvent.ACTION_POINTER_UP
                || action == MotionEvent.ACTION_HOVER_EXIT) {
            if (pointerIndex == event.getActionIndex()) {
                releaseSensitivityBean(pointerId);
            }
            return;
        }
        if (action == MotionEvent.ACTION_CANCEL) {
            clearSensitivityState();
            return;
        }

        if (!prefConfig.touchSensitivityGlobal && streamX < (streamWidth * 0.5f)) {
            releaseSensitivityBean(pointerId);
            return;
        }

        if (action == MotionEvent.ACTION_MOVE || action == MotionEvent.ACTION_HOVER_MOVE) {
            SensitivityBean bean = acquireSensitivityBean(pointerId);
            if (bean == null) {
                return;
            }
            float adjustedX = streamX;
            float adjustedY = streamY;
            if (bean.getLastAbsoluteX() != -1f) {
                float dx = (streamX - bean.getLastAbsoluteX()) * 0.01f * prefConfig.touchSensitivityX;
                float dy = (streamY - bean.getLastAbsoluteY()) * 0.01f * prefConfig.touchSensitivityY;
                adjustedX = bean.getLastRelativelyX() + dx;
                adjustedY = bean.getLastRelativelyY() + dy;
            }
            if (prefConfig.touchSensitivityRotationAuto) {
                if (adjustedX >= streamWidth) {
                    adjustedX = streamWidth * 0.5f;
                }
                if (adjustedY >= streamHeight) {
                    adjustedY = streamHeight * 0.5f;
                }
            }
            bean.setLastAbsoluteX(streamX);
            bean.setLastAbsoluteY(streamY);
            bean.setLastRelativelyX(adjustedX);
            bean.setLastRelativelyY(adjustedY);
            outXY[0] = adjustedX;
            outXY[1] = adjustedY;
        }
    }

    private void populateStreamViewRelativeNormalizedXY(
            @Nullable View view, MotionEvent event, int pointerIndex, int historyIndex, float[] outXY
    ) {
        float sampleX = historyIndex >= 0
                ? event.getHistoricalX(pointerIndex, historyIndex)
                : event.getX(pointerIndex);
        float sampleY = historyIndex >= 0
                ? event.getHistoricalY(pointerIndex, historyIndex)
                : event.getY(pointerIndex);

        PreferenceConfiguration prefConfig = game.prefConfig;
        if (prefConfig != null && prefConfig.enableTouchSensitivity
                && (prefConfig.touchSensitivityX != 100 || prefConfig.touchSensitivityY != 100)) {
            mapViewPointToStreamUnclampedNormalized(view, sampleX, sampleY, outXY);
            int width = resolveReferenceStreamWidth();
            int height = resolveReferenceStreamHeight();
            float streamX = outXY[0] * width;
            float streamY = outXY[1] * height;
            applyRelativeSensitivityInStreamSpace(
                    event, streamX, streamY, width, height, pointerIndex, outXY);
            outXY[0] = clamp01(outXY[0] / width);
            outXY[1] = clamp01(outXY[1] / height);
            return;
        }

        mapViewPointToStreamNormalized(view, sampleX, sampleY, outXY);
    }

    private static float normalizeValueInRange(float value, InputDevice.MotionRange range) {
        return (value - range.getMin()) / range.getRange();
    }

    private static float getPressureOrDistance(MotionEvent event, int pointerIndex, int historyIndex) {
        InputDevice dev = event.getDevice();
        switch (event.getActionMasked()) {
            case MotionEvent.ACTION_HOVER_ENTER:
            case MotionEvent.ACTION_HOVER_MOVE:
            case MotionEvent.ACTION_HOVER_EXIT:
                if (dev != null) {
                    InputDevice.MotionRange distanceRange =
                            dev.getMotionRange(MotionEvent.AXIS_DISTANCE, event.getSource());
                    if (distanceRange != null) {
                        float axisVal = historyIndex >= 0
                                ? event.getHistoricalAxisValue(MotionEvent.AXIS_DISTANCE, pointerIndex, historyIndex)
                                : event.getAxisValue(MotionEvent.AXIS_DISTANCE, pointerIndex);
                        return normalizeValueInRange(axisVal, distanceRange);
                    }
                }
                return 0.0f;
            default:
                return historyIndex >= 0
                        ? event.getHistoricalPressure(pointerIndex, historyIndex)
                        : event.getPressure(pointerIndex);
        }
    }

    private static short getRotationDegrees(MotionEvent event, int pointerIndex, int historyIndex) {
        InputDevice dev = event.getDevice();
        if (dev != null && dev.getMotionRange(MotionEvent.AXIS_ORIENTATION, event.getSource()) != null) {
            float orientRad = historyIndex >= 0
                    ? event.getHistoricalOrientation(pointerIndex, historyIndex)
                    : event.getOrientation(pointerIndex);
            short rotationDegrees = (short) Math.toDegrees(orientRad);
            if (rotationDegrees < 0) {
                rotationDegrees += 360;
            }
            return rotationDegrees;
        }
        return MoonBridge.LI_ROT_UNKNOWN;
    }

    private static long resolveSampleTimestampUs(MotionEvent event, int historyIndex) {
        long ms = historyIndex >= 0 ? event.getHistoricalEventTime(historyIndex) : event.getEventTime();
        return ms * 1000L;
    }

    private static void polarToCartesianInto(float r, float theta, float[] outCart) {
        outCart[0] = (float) (r * Math.cos(theta));
        outCart[1] = (float) (r * Math.sin(theta));
    }

    private static float cartesianToR(float[] point) {
        return (float) Math.hypot(point[0], point[1]);
    }

    private void populateStreamViewNormalizedContactArea(
            MotionEvent event, int pointerIndex, int historyIndex, float[] outArea
    ) {
        float orientation;
        if (event.getDevice() == null
                || event.getDevice().getMotionRange(MotionEvent.AXIS_ORIENTATION, event.getSource()) == null) {
            orientation = (float) (Math.PI / 4);
        } else {
            orientation = historyIndex >= 0
                    ? event.getHistoricalOrientation(pointerIndex, historyIndex)
                    : event.getOrientation(pointerIndex);
        }

        float contactAreaMajor;
        float contactAreaMinor;
        switch (event.getActionMasked()) {
            case MotionEvent.ACTION_HOVER_ENTER:
            case MotionEvent.ACTION_HOVER_MOVE:
            case MotionEvent.ACTION_HOVER_EXIT:
                contactAreaMajor = historyIndex >= 0
                        ? event.getHistoricalToolMajor(pointerIndex, historyIndex)
                        : event.getToolMajor(pointerIndex);
                contactAreaMinor = historyIndex >= 0
                        ? event.getHistoricalToolMinor(pointerIndex, historyIndex)
                        : event.getToolMinor(pointerIndex);
                break;
            default:
                contactAreaMajor = historyIndex >= 0
                        ? event.getHistoricalTouchMajor(pointerIndex, historyIndex)
                        : event.getTouchMajor(pointerIndex);
                contactAreaMinor = historyIndex >= 0
                        ? event.getHistoricalTouchMinor(pointerIndex, historyIndex)
                        : event.getTouchMinor(pointerIndex);
                break;
        }

        polarToCartesianInto(contactAreaMajor, orientation, scratchMajorCart);
        polarToCartesianInto(contactAreaMinor, (float) (orientation + (Math.PI / 2)), scratchMinorCart);

        int w = resolveReferenceStreamWidth();
        int h = resolveReferenceStreamHeight();
        scratchMajorCart[0] = Math.min(Math.abs(scratchMajorCart[0]), w) / w;
        scratchMinorCart[0] = Math.min(Math.abs(scratchMinorCart[0]), w) / w;
        scratchMajorCart[1] = Math.min(Math.abs(scratchMajorCart[1]), h) / h;
        scratchMinorCart[1] = Math.min(Math.abs(scratchMinorCart[1]), h) / h;

        outArea[0] = cartesianToR(scratchMajorCart);
        outArea[1] = cartesianToR(scratchMinorCart);
    }

    private boolean sendLegacyPenWithPrecomputedXY(
            MotionEvent event, byte eventType, byte toolType,
            int pointerIndex, int historyIndex, float normX, float normY
    ) {
        if (game.conn == null) {
            return false;
        }
        byte penButtons = (byte) VibeTouchPacketEncoder.extractBarrelButtons(event);
        byte tiltDegrees = MoonBridge.LI_TILT_UNKNOWN;
        InputDevice dev = event.getDevice();
        if (dev != null && dev.getMotionRange(MotionEvent.AXIS_TILT, event.getSource()) != null) {
            float tiltRad = historyIndex >= 0
                    ? event.getHistoricalAxisValue(MotionEvent.AXIS_TILT, pointerIndex, historyIndex)
                    : event.getAxisValue(MotionEvent.AXIS_TILT, pointerIndex);
            tiltDegrees = (byte) Math.toDegrees(tiltRad);
        }
        populateStreamViewNormalizedContactArea(event, pointerIndex, historyIndex, scratchContactArea);
        boolean sent = game.conn.sendPenEvent(
                eventType, toolType, penButtons, normX, normY,
                getPressureOrDistance(event, pointerIndex, historyIndex),
                scratchContactArea[0], scratchContactArea[1],
                getRotationDegrees(event, pointerIndex, historyIndex), tiltDegrees) != MoonBridge.LI_ERR_UNSUPPORTED;
        if (sent) {
            game.inputDrainCoordinator.recordNativePenEvent(eventType);
        }
        return sent;
    }

    private boolean sendLegacyTouchWithPrecomputedXY(
            MotionEvent event, byte eventType, int pointerIndex, int historyIndex, float normX, float normY
    ) {
        if (game.conn == null) {
            return false;
        }
        int contactPointerIdx = event.getActionIndex() >= 0 ? pointerIndex : 0;
        populateStreamViewNormalizedContactArea(event, contactPointerIdx, historyIndex, scratchContactArea);
        int pointerId = event.getPointerId(pointerIndex);
        boolean sent = game.conn.sendTouchEvent(
                eventType, pointerId, normX, normY,
                getPressureOrDistance(event, pointerIndex, historyIndex),
                scratchContactArea[0], scratchContactArea[1],
                getRotationDegrees(event, pointerIndex, historyIndex)) != MoonBridge.LI_ERR_UNSUPPORTED;
        if (sent) {
            game.inputDrainCoordinator.recordNativeTouchEvent(eventType, pointerId);
        }
        return sent;
    }

    private boolean dispatchStylusSampleSlice(
            @Nullable View view, MotionEvent event, byte eventType,
            int startPtr, int endPtrExclusive, int historyIndex
    ) {
        int count = 0;
        for (int i = startPtr; i < endPtrExclusive && count < VibeProtocolConstants.MAX_TOUCH_CONTACTS_PER_FRAME; i++) {
            byte toolType = convertToolTypeToStylusToolType(event, i);
            if (toolType == MoonBridge.LI_TOOL_TYPE_UNKNOWN) {
                continue;
            }
            populateStreamViewRelativeNormalizedXY(view, event, i, historyIndex, scratchNormXY);
            scratchSamplePointerIndices[count] = i;
            scratchSampleNormX[count] = scratchNormXY[0];
            scratchSampleNormY[count] = scratchNormXY[1];
            count++;
        }
        if (count == 0) {
            return false;
        }
        VibeSessionCoordinator vsp = game.vibeSessionCoordinator;
        int vspPhase = VibeTouchPacketEncoder.mapLiTouchEventToVspPhase(eventType);
        if (vsp != null && vspPhase > 0 && vsp.canDispatchNativeTouchFrames()) {
            byte[] packed = VibeTouchPacketEncoder.acquireThreadLocalBatchBuffer(count);
            int barrelButtons = VibeTouchPacketEncoder.extractBarrelButtons(event);
            int refW = resolveReferenceStreamWidth();
            int refH = resolveReferenceStreamHeight();
            for (int c = 0; c < count; c++) {
                int pIdx = scratchSamplePointerIndices[c];
                VibeTouchPacketEncoder.resolveCartesianTiltDegrees(event, pIdx, historyIndex, scratchTiltXY);
                VibeTouchPacketEncoder.resolveNormalizedTouchAxes(event, pIdx, historyIndex, refW, refH, scratchVspAxes);
                short rot = getRotationDegrees(event, pIdx, historyIndex);
                int twist = (rot == MoonBridge.LI_ROT_UNKNOWN) ? 0 : rot;
                VibeTouchPacketEncoder.packContactLe48(
                        packed, c,
                        event.getPointerId(pIdx),
                        VibeTouchPacketEncoder.mapMotionToolType(event.getToolType(pIdx)),
                        vspPhase,
                        scratchSampleNormX[c], scratchSampleNormY[c],
                        getPressureOrDistance(event, pIdx, historyIndex),
                        scratchTiltXY[0], scratchTiltXY[1], twist, barrelButtons,
                        scratchVspAxes[0], scratchVspAxes[1]);
            }
            if (vsp.dispatchTouchFrame(resolveSampleTimestampUs(event, historyIndex), count, packed)) {
                for (int c = 0; c < count; c++) {
                    game.inputDrainCoordinator.recordNativePenEvent(eventType);
                }
                return true;
            }
        }
        for (int c = 0; c < count; c++) {
            int pIdx = scratchSamplePointerIndices[c];
            byte toolType = convertToolTypeToStylusToolType(event, pIdx);
            if (!sendLegacyPenWithPrecomputedXY(
                    event, eventType, toolType, pIdx, historyIndex, scratchSampleNormX[c], scratchSampleNormY[c])) {
                return false;
            }
        }
        return true;
    }

    private boolean dispatchTouchSampleSlice(
            @Nullable View view, MotionEvent event, byte eventType,
            int startPtr, int endPtrExclusive, int historyIndex
    ) {
        int count = 0;
        for (int i = startPtr; i < endPtrExclusive && count < VibeProtocolConstants.MAX_TOUCH_CONTACTS_PER_FRAME; i++) {
            populateStreamViewRelativeNormalizedXY(view, event, i, historyIndex, scratchNormXY);
            scratchSamplePointerIndices[count] = i;
            scratchSampleNormX[count] = scratchNormXY[0];
            scratchSampleNormY[count] = scratchNormXY[1];
            count++;
        }
        if (count == 0) {
            return false;
        }
        VibeSessionCoordinator vsp = game.vibeSessionCoordinator;
        int vspPhase = VibeTouchPacketEncoder.mapLiTouchEventToVspPhase(eventType);
        if (vsp != null && vspPhase > 0 && vsp.canDispatchNativeTouchFrames()) {
            byte[] packed = VibeTouchPacketEncoder.acquireThreadLocalBatchBuffer(count);
            int refW = resolveReferenceStreamWidth();
            int refH = resolveReferenceStreamHeight();
            for (int c = 0; c < count; c++) {
                int pIdx = scratchSamplePointerIndices[c];
                VibeTouchPacketEncoder.resolveNormalizedTouchAxes(event, pIdx, historyIndex, refW, refH, scratchVspAxes);
                short rot = getRotationDegrees(event, pIdx, historyIndex);
                int twist = (rot == MoonBridge.LI_ROT_UNKNOWN) ? 0 : rot;
                VibeTouchPacketEncoder.packContactLe48(
                        packed, c,
                        event.getPointerId(pIdx),
                        VibeProtocolConstants.TOUCH_TOOL_FINGER,
                        vspPhase,
                        scratchSampleNormX[c], scratchSampleNormY[c],
                        getPressureOrDistance(event, pIdx, historyIndex),
                        0, 0, twist, 0,
                        scratchVspAxes[0], scratchVspAxes[1]);
            }
            if (vsp.dispatchTouchFrame(resolveSampleTimestampUs(event, historyIndex), count, packed)) {
                for (int c = 0; c < count; c++) {
                    int pIdx = scratchSamplePointerIndices[c];
                    game.inputDrainCoordinator.recordNativeTouchEvent(eventType, event.getPointerId(pIdx));
                }
                return true;
            }
        }
        for (int c = 0; c < count; c++) {
            int pIdx = scratchSamplePointerIndices[c];
            if (!sendLegacyTouchWithPrecomputedXY(
                    event, eventType, pIdx, historyIndex, scratchSampleNormX[c], scratchSampleNormY[c])) {
                return false;
            }
        }
        return true;
    }

    private static byte convertToolTypeToStylusToolType(MotionEvent event, int pointerIndex) {
        switch (event.getToolType(pointerIndex)) {
            case MotionEvent.TOOL_TYPE_ERASER:
                return MoonBridge.LI_TOOL_TYPE_ERASER;
            case MotionEvent.TOOL_TYPE_STYLUS:
                return MoonBridge.LI_TOOL_TYPE_PEN;
            default:
                return MoonBridge.LI_TOOL_TYPE_UNKNOWN;
        }
    }

    boolean trySendPenEvent(@Nullable View view, MotionEvent event) {
        VibeSessionCoordinator vsp = game.vibeSessionCoordinator;
        boolean hasVsp = vsp != null && vsp.canDispatchNativeTouchFrames();
        if (event == null || game.streamContainer == null || (game.conn == null && !hasVsp)) {
            return false;
        }
        byte eventType = getLiTouchTypeFromEvent(event);
        if (eventType < 0) {
            return false;
        }
        int action = event.getActionMasked();
        if (action == MotionEvent.ACTION_MOVE || action == MotionEvent.ACTION_HOVER_MOVE) {
            int pointerCount = event.getPointerCount();
            boolean anyStylus = false;
            for (int i = 0; i < pointerCount; i++) {
                if (convertToolTypeToStylusToolType(event, i) != MoonBridge.LI_TOOL_TYPE_UNKNOWN) {
                    anyStylus = true;
                    break;
                }
            }
            if (!anyStylus) {
                return false;
            }
            int historySize = event.getHistorySize();
            for (int h = 0; h < historySize; h++) {
                if (!dispatchStylusSampleSlice(view, event, eventType, 0, pointerCount, h)) {
                    return false;
                }
            }
            return dispatchStylusSampleSlice(view, event, eventType, 0, pointerCount, CURRENT_SAMPLE_INDEX);
        } else if (action == MotionEvent.ACTION_CANCEL) {
            clearSensitivityState();
            if (hasVsp) {
                byte[] packed = VibeTouchPacketEncoder.acquireThreadLocalBatchBuffer(1);
                VibeTouchPacketEncoder.packContactLe48(
                        packed, 0, 0, VibeProtocolConstants.TOUCH_TOOL_PEN_STYLUS,
                        VibeProtocolConstants.TOUCH_PHASE_CANCEL_ALL,
                        0f, 0f, 0f, 0, 0, 0, 0, 0f, 0f);
                if (vsp.dispatchTouchFrame(resolveSampleTimestampUs(event, CURRENT_SAMPLE_INDEX), 1, packed)) {
                    game.inputDrainCoordinator.recordNativePenEvent(MoonBridge.LI_TOUCH_EVENT_CANCEL_ALL);
                    return true;
                }
            }
            if (game.conn == null) {
                return false;
            }
            game.inputDrainCoordinator.recordNativePenEvent(MoonBridge.LI_TOUCH_EVENT_CANCEL_ALL);
            return game.conn.sendPenEvent(
                    MoonBridge.LI_TOUCH_EVENT_CANCEL_ALL, MoonBridge.LI_TOOL_TYPE_UNKNOWN, (byte) 0,
                    0, 0, 0, 0, 0,
                    MoonBridge.LI_ROT_UNKNOWN, MoonBridge.LI_TILT_UNKNOWN) != MoonBridge.LI_ERR_UNSUPPORTED;
        } else {
            int actionIndex = event.getActionIndex();
            if (convertToolTypeToStylusToolType(event, actionIndex) == MoonBridge.LI_TOOL_TYPE_UNKNOWN) {
                return false;
            }
            try {
                return dispatchStylusSampleSlice(
                        view, event, eventType, actionIndex, actionIndex + 1, CURRENT_SAMPLE_INDEX);
            } finally {
                if (action == MotionEvent.ACTION_UP
                        || action == MotionEvent.ACTION_POINTER_UP
                        || action == MotionEvent.ACTION_HOVER_EXIT) {
                    releaseSensitivityBean(event.getPointerId(actionIndex));
                }
            }
        }
    }

    boolean trySendTouchEvent(@Nullable View view, MotionEvent event) {
        VibeSessionCoordinator vsp = game.vibeSessionCoordinator;
        boolean hasVsp = vsp != null && vsp.canDispatchNativeTouchFrames();
        if (event == null || game.streamContainer == null || (game.conn == null && !hasVsp)) {
            return false;
        }
        byte eventType = getLiTouchTypeFromEvent(event);
        if (eventType < 0) {
            return false;
        }
        int action = event.getActionMasked();
        if (hasVsp && game.decoderRenderer != null && game.prefConfig != null
                && (game.prefConfig.enablePerfOverlay || game.prefConfig.enablePerfLogging))
            game.decoderRenderer.noteFingerMotion(action == MotionEvent.ACTION_MOVE && event.getPointerCount() == 1
                    && event.getToolType(0) == MotionEvent.TOOL_TYPE_FINGER);
        if (hasVsp) recovery.note(action);
        if (action == MotionEvent.ACTION_MOVE || action == MotionEvent.ACTION_HOVER_MOVE) {
            int pointerCount = event.getPointerCount();
            int historySize = event.getHistorySize();
            // Android may batch a burst of finger coordinates into one UI
            // dispatch. Use the latest absolute position for direct scrolling
            // instead of synchronously replaying old samples in rapid succession.
            // Keep stylus strokes, multi-touch and relative sensitivity paths.
            if (hasVsp && game.conn == null && pointerCount == 1
                    && action == MotionEvent.ACTION_MOVE
                    && event.getToolType(0) == MotionEvent.TOOL_TYPE_FINGER
                    && (game.prefConfig == null || !game.prefConfig.enableTouchSensitivity
                        || (game.prefConfig.touchSensitivityX == 100 && game.prefConfig.touchSensitivityY == 100))) {
                historySize = 0;
            }
            for (int h = 0; h < historySize; h++) {
                if (!dispatchTouchSampleSlice(view, event, eventType, 0, pointerCount, h)) {
                    return false;
                }
            }
            return dispatchTouchSampleSlice(view, event, eventType, 0, pointerCount, CURRENT_SAMPLE_INDEX);
        } else if (action == MotionEvent.ACTION_CANCEL) {
            clearSensitivityState();
            if (hasVsp) {
                byte[] packed = VibeTouchPacketEncoder.acquireThreadLocalBatchBuffer(1);
                VibeTouchPacketEncoder.packContactLe48(
                        packed, 0, 0, VibeProtocolConstants.TOUCH_TOOL_FINGER,
                        VibeProtocolConstants.TOUCH_PHASE_CANCEL_ALL,
                        0f, 0f, 0f, 0, 0, 0, 0, 0f, 0f);
                if (vsp.dispatchTouchFrame(resolveSampleTimestampUs(event, CURRENT_SAMPLE_INDEX), 1, packed)) {
                    game.inputDrainCoordinator.recordNativeTouchEvent(MoonBridge.LI_TOUCH_EVENT_CANCEL_ALL, 0);
                    return true;
                }
            }
            if (game.conn == null) {
                return false;
            }
            game.inputDrainCoordinator.recordNativeTouchEvent(MoonBridge.LI_TOUCH_EVENT_CANCEL_ALL, 0);
            return game.conn.sendTouchEvent(
                    MoonBridge.LI_TOUCH_EVENT_CANCEL_ALL, 0,
                    0, 0, 0, 0, 0, MoonBridge.LI_ROT_UNKNOWN) != MoonBridge.LI_ERR_UNSUPPORTED;
        } else {
            int actionIndex = event.getActionIndex();
            try {
                return dispatchTouchSampleSlice(
                        view, event, eventType, actionIndex, actionIndex + 1, CURRENT_SAMPLE_INDEX);
            } finally {
                if (action == MotionEvent.ACTION_UP
                        || action == MotionEvent.ACTION_POINTER_UP
                        || action == MotionEvent.ACTION_HOVER_EXIT) {
                    releaseSensitivityBean(event.getPointerId(actionIndex));
                }
            }
        }
    }
}
