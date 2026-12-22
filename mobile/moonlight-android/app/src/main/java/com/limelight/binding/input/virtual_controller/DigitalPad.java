package com.limelight.binding.input.virtual_controller;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.graphics.RectF;
import android.graphics.drawable.Drawable;
import android.view.MotionEvent;

import androidx.annotation.Nullable;
import androidx.core.content.ContextCompat;

import com.limelight.R;

import java.util.ArrayList;
import java.util.List;

public class DigitalPad extends VirtualControllerElement {
    public static final int DIGITAL_PAD_DIRECTION_NO_DIRECTION = 0;
    int direction = DIGITAL_PAD_DIRECTION_NO_DIRECTION;
    public static final int DIGITAL_PAD_DIRECTION_LEFT = 1;
    public static final int DIGITAL_PAD_DIRECTION_UP = 2;
    public static final int DIGITAL_PAD_DIRECTION_RIGHT = 4;
    public static final int DIGITAL_PAD_DIRECTION_DOWN = 8;
    List<DigitalPadListener> listeners = new ArrayList<>();

    private static final int DPAD_MARGIN = 5;
    private final RectF rect = new RectF();
    private final Paint paint = new Paint();

    @Nullable
    private final Drawable dpadIdleDrawable;
    @Nullable
    private final Drawable dpadCardinalUpDrawable;
    @Nullable
    private final Drawable dpadDiagonalUpLeftDrawable;

    public DigitalPad(VirtualController controller, Context context) {
        super(controller, context, EID_DPAD);
        Drawable idle = ContextCompat.getDrawable(context, R.drawable.facebutton_dpad);
        Drawable cardinal = ContextCompat.getDrawable(context, R.drawable.facebutton_dpad_up);
        Drawable diag = ContextCompat.getDrawable(context, R.drawable.facebutton_dpad_up_right);
        this.dpadIdleDrawable = idle != null ? idle.mutate() : null;
        this.dpadCardinalUpDrawable = cardinal != null ? cardinal.mutate() : null;
        this.dpadDiagonalUpLeftDrawable = diag != null ? diag.mutate() : null;
    }

    public void addDigitalPadListener(DigitalPadListener listener) {
        listeners.add(listener);
    }

    void resetNeutralState() {
        if (direction != DIGITAL_PAD_DIRECTION_NO_DIRECTION) {
            direction = DIGITAL_PAD_DIRECTION_NO_DIRECTION;
            invalidate();
        }
    }

    @Override
    protected void onElementDraw(Canvas canvas) {
        canvas.drawColor(Color.TRANSPARENT);

        paint.setTextSize(getPercent(getCorrectWidth(), 20));
        paint.setTextAlign(Paint.Align.CENTER);
        paint.setStrokeWidth(getDefaultStrokeWidth());

        if (!virtualController.isOfficialStyle()) {
            int alpha = (int) (virtualController.getOscOpacity() * 2.55f);

            paint.setColor(isPressed() ? pressedColor : getDefaultColor());
            rect.left = rect.top = paint.getStrokeWidth();
            rect.right = getWidth() - rect.left;
            rect.bottom = getHeight() - rect.top;

            VirtualController.ControllerMode mode = virtualController.getControllerMode();
            if (mode == VirtualController.ControllerMode.MoveButtons
                    || mode == VirtualController.ControllerMode.ResizeButtons
                    || mode == VirtualController.ControllerMode.DisableEnableButtons) {
                paint.setStyle(Paint.Style.STROKE);
                canvas.drawRect(rect, paint);
            }

            if (direction == DIGITAL_PAD_DIRECTION_NO_DIRECTION) {
                drawRotatedCachedDrawable(canvas, dpadIdleDrawable, 0f, alpha);
            } else if (direction == DIGITAL_PAD_DIRECTION_UP) {
                drawRotatedCachedDrawable(canvas, dpadCardinalUpDrawable, 0f, alpha);
            } else if (direction == DIGITAL_PAD_DIRECTION_RIGHT) {
                drawRotatedCachedDrawable(canvas, dpadCardinalUpDrawable, 90f, alpha);
            } else if (direction == DIGITAL_PAD_DIRECTION_DOWN) {
                drawRotatedCachedDrawable(canvas, dpadCardinalUpDrawable, 180f, alpha);
            } else if (direction == DIGITAL_PAD_DIRECTION_LEFT) {
                drawRotatedCachedDrawable(canvas, dpadCardinalUpDrawable, 270f, alpha);
            } else if ((direction & DIGITAL_PAD_DIRECTION_RIGHT) > 0 && (direction & DIGITAL_PAD_DIRECTION_UP) > 0) {
                drawRotatedCachedDrawable(canvas, dpadDiagonalUpLeftDrawable, 90f, alpha);
            } else if ((direction & DIGITAL_PAD_DIRECTION_LEFT) > 0 && (direction & DIGITAL_PAD_DIRECTION_UP) > 0) {
                drawRotatedCachedDrawable(canvas, dpadDiagonalUpLeftDrawable, 0f, alpha);
            } else if ((direction & DIGITAL_PAD_DIRECTION_RIGHT) > 0 && (direction & DIGITAL_PAD_DIRECTION_DOWN) > 0) {
                drawRotatedCachedDrawable(canvas, dpadDiagonalUpLeftDrawable, 180f, alpha);
            } else if ((direction & DIGITAL_PAD_DIRECTION_LEFT) > 0 && (direction & DIGITAL_PAD_DIRECTION_DOWN) > 0) {
                drawRotatedCachedDrawable(canvas, dpadDiagonalUpLeftDrawable, 270f, alpha);
            }
            return;
        }

        if (direction == DIGITAL_PAD_DIRECTION_NO_DIRECTION) {
            paint.setStyle(Paint.Style.STROKE);
            paint.setColor(getDefaultColor());
            canvas.drawRect(
                    getPercent(getWidth(), 36), getPercent(getHeight(), 36),
                    getPercent(getWidth(), 63), getPercent(getHeight(), 63),
                    paint
            );
        }

        paint.setColor((direction & DIGITAL_PAD_DIRECTION_LEFT) > 0 ? pressedColor : getDefaultColor());
        paint.setStyle(Paint.Style.STROKE);
        canvas.drawRect(
                paint.getStrokeWidth() + DPAD_MARGIN, getPercent(getHeight(), 33),
                getPercent(getWidth(), 33), getPercent(getHeight(), 66),
                paint
        );

        paint.setColor((direction & DIGITAL_PAD_DIRECTION_UP) > 0 ? pressedColor : getDefaultColor());
        paint.setStyle(Paint.Style.STROKE);
        canvas.drawRect(
                getPercent(getWidth(), 33), paint.getStrokeWidth() + DPAD_MARGIN,
                getPercent(getWidth(), 66), getPercent(getHeight(), 33),
                paint
        );

        paint.setColor((direction & DIGITAL_PAD_DIRECTION_RIGHT) > 0 ? pressedColor : getDefaultColor());
        paint.setStyle(Paint.Style.STROKE);
        canvas.drawRect(
                getPercent(getWidth(), 66), getPercent(getHeight(), 33),
                getWidth() - (paint.getStrokeWidth() + DPAD_MARGIN), getPercent(getHeight(), 66),
                paint
        );

        paint.setColor((direction & DIGITAL_PAD_DIRECTION_DOWN) > 0 ? pressedColor : getDefaultColor());
        paint.setStyle(Paint.Style.STROKE);
        canvas.drawRect(
                getPercent(getWidth(), 33), getPercent(getHeight(), 66),
                getPercent(getWidth(), 66), getHeight() - (paint.getStrokeWidth() + DPAD_MARGIN),
                paint
        );

        paint.setColor(((direction & DIGITAL_PAD_DIRECTION_LEFT) > 0
                && (direction & DIGITAL_PAD_DIRECTION_UP) > 0) ? pressedColor : getDefaultColor());
        paint.setStyle(Paint.Style.STROKE);
        canvas.drawLine(
                paint.getStrokeWidth() + DPAD_MARGIN, getPercent(getHeight(), 33),
                getPercent(getWidth(), 33), paint.getStrokeWidth() + DPAD_MARGIN,
                paint
        );

        paint.setColor(((direction & DIGITAL_PAD_DIRECTION_UP) > 0
                && (direction & DIGITAL_PAD_DIRECTION_RIGHT) > 0) ? pressedColor : getDefaultColor());
        paint.setStyle(Paint.Style.STROKE);
        canvas.drawLine(
                getPercent(getWidth(), 66), paint.getStrokeWidth() + DPAD_MARGIN,
                getWidth() - (paint.getStrokeWidth() + DPAD_MARGIN), getPercent(getHeight(), 33),
                paint
        );

        paint.setColor(((direction & DIGITAL_PAD_DIRECTION_RIGHT) > 0
                && (direction & DIGITAL_PAD_DIRECTION_DOWN) > 0) ? pressedColor : getDefaultColor());
        paint.setStyle(Paint.Style.STROKE);
        canvas.drawLine(
                getWidth() - paint.getStrokeWidth(), getPercent(getHeight(), 66),
                getPercent(getWidth(), 66), getHeight() - (paint.getStrokeWidth() + DPAD_MARGIN),
                paint
        );

        paint.setColor(((direction & DIGITAL_PAD_DIRECTION_DOWN) > 0
                && (direction & DIGITAL_PAD_DIRECTION_LEFT) > 0) ? pressedColor : getDefaultColor());
        paint.setStyle(Paint.Style.STROKE);
        canvas.drawLine(
                getPercent(getWidth(), 33), getHeight() - (paint.getStrokeWidth() + DPAD_MARGIN),
                paint.getStrokeWidth() + DPAD_MARGIN, getPercent(getHeight(), 66),
                paint
        );
    }

    private void drawRotatedCachedDrawable(@Nullable Canvas canvas, @Nullable Drawable d, float angleDeg, int alpha) {
        if (canvas == null || d == null) {
            return;
        }
        int w = getWidth();
        int h = getHeight();
        d.setBounds(5, 5, w - 5, h - 5);
        d.setAlpha(alpha);
        if (angleDeg == 0f) {
            d.draw(canvas);
        } else {
            int save = canvas.save();
            canvas.rotate(angleDeg, w * 0.5f, h * 0.5f);
            d.draw(canvas);
            canvas.restoreToCount(save);
        }
    }

    private void newDirectionCallback(int direction) {
        _DBG("direction: " + direction);
        for (DigitalPadListener listener : listeners) {
            listener.onDirectionChange(direction);
        }
    }

    @Override
    public boolean onElementTouchEvent(MotionEvent event) {
        switch (event.getActionMasked()) {
            case MotionEvent.ACTION_DOWN:
            case MotionEvent.ACTION_MOVE: {
                int nextDir = 0;
                if (event.getX() < getPercent(getWidth(), 33)) {
                    nextDir |= DIGITAL_PAD_DIRECTION_LEFT;
                }
                if (event.getX() > getPercent(getWidth(), 66)) {
                    nextDir |= DIGITAL_PAD_DIRECTION_RIGHT;
                }
                if (event.getY() > getPercent(getHeight(), 66)) {
                    nextDir |= DIGITAL_PAD_DIRECTION_DOWN;
                }
                if (event.getY() < getPercent(getHeight(), 33)) {
                    nextDir |= DIGITAL_PAD_DIRECTION_UP;
                }
                if (nextDir != direction) {
                    direction = nextDir;
                    newDirectionCallback(direction);
                    invalidate();
                }
                return true;
            }
            case MotionEvent.ACTION_CANCEL:
            case MotionEvent.ACTION_UP: {
                if (direction != 0) {
                    direction = 0;
                    newDirectionCallback(direction);
                    invalidate();
                }
                return true;
            }
            default:
                return true;
        }
    }

    public interface DigitalPadListener {
        void onDirectionChange(int direction);
    }
}
