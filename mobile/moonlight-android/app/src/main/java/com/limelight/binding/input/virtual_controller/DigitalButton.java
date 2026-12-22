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

import java.util.ArrayList;
import java.util.List;

/**
 * Digital button on-screen element with zero SharedPreferences lookups or Drawable allocations during onDraw.
 */
public class DigitalButton extends VirtualControllerElement {

    public interface DigitalButtonListener {
        void onClick();
        void onLongClick();
        void onRelease();
    }

    private final List<DigitalButtonListener> listeners = new ArrayList<>();
    private String text = "";
    private int icon = -1;
    private int iconPress = -1;
    @Nullable
    private Drawable cachedIconDrawable;
    @Nullable
    private Drawable cachedIconPressDrawable;
    private final long timerLongClickTimeout = 3000;
    private final Runnable longClickRunnable = new Runnable() {
        @Override
        public void run() {
            onLongClickCallback();
        }
    };

    private final Paint paint = new Paint();
    private final RectF rect = new RectF();

    private final int layer;
    private DigitalButton movingButton = null;

    boolean inRange(float x, float y) {
        return (this.getX() < x && this.getX() + this.getWidth() > x)
                && (this.getY() < y && this.getY() + this.getHeight() > y);
    }

    public boolean checkMovement(float x, float y, DigitalButton movingButton) {
        if (movingButton.layer != this.layer) {
            return false;
        }

        boolean wasPressed = isPressed();

        if ((this.movingButton == null || movingButton == this.movingButton)
                && this.inRange(x, y)) {
            if (this.isPressed() != movingButton.isPressed()) {
                this.setPressed(movingButton.isPressed());
            }
        } else if (movingButton == this.movingButton) {
            this.setPressed(false);
        }

        if (wasPressed != isPressed()) {
            if (isPressed()) {
                this.movingButton = movingButton;
                onClickCallback();
            } else {
                this.movingButton = null;
                onReleaseCallback();
            }
            invalidate();
            return true;
        }

        return false;
    }

    private void checkMovementForAllButtons(float x, float y) {
        for (VirtualControllerElement element : virtualController.getElements()) {
            if (element != this && element instanceof DigitalButton) {
                ((DigitalButton) element).checkMovement(x, y, this);
            }
        }
    }

    public DigitalButton(VirtualController controller, int elementId, int layer, Context context) {
        super(controller, context, elementId);
        this.layer = layer;
    }

    public void addDigitalButtonListener(DigitalButtonListener listener) {
        listeners.add(listener);
    }

    public void setText(String text) {
        this.text = text;
        invalidate();
    }

    public void setIcon(int id) {
        this.icon = id;
        this.cachedIconDrawable = loadMutableDrawable(id);
        invalidate();
    }

    public void setIconPress(int iconPress) {
        this.iconPress = iconPress;
        this.cachedIconPressDrawable = loadMutableDrawable(iconPress);
    }

    @Nullable
    private Drawable loadMutableDrawable(int resId) {
        if (resId == -1) {
            return null;
        }
        Drawable d = ContextCompat.getDrawable(getContext(), resId);
        return d != null ? d.mutate() : null;
    }

    void cancelPendingCallbacks() {
        movingButton = null;
        virtualController.getHandler().removeCallbacks(longClickRunnable);
    }

    @Override
    protected void onElementDraw(Canvas canvas) {
        canvas.drawColor(Color.TRANSPARENT);

        paint.setTextSize(getPercent(getWidth(), 25));
        paint.setTextAlign(Paint.Align.CENTER);
        paint.setStrokeWidth(getDefaultStrokeWidth());
        paint.setColor(isPressed() ? pressedColor : getDefaultColor());

        rect.left = rect.top = paint.getStrokeWidth();
        rect.right = getWidth() - rect.left;
        rect.bottom = getHeight() - rect.top;

        if (virtualController.isOfficialStyle()) {
            paint.setStyle(Paint.Style.STROKE);
            if (virtualController.isSquareButtons()) {
                canvas.drawRect(rect, paint);
            } else {
                canvas.drawOval(rect, paint);
            }
            paint.setStyle(Paint.Style.FILL_AND_STROKE);
            paint.setStrokeWidth(getDefaultStrokeWidth() / 2f);
            canvas.drawText(text, getPercent(getWidth(), 50), getPercent(getHeight(), 63), paint);
            return;
        }

        int oscOpacity = virtualController.getOscOpacity();
        Drawable d = isPressed()
                ? (cachedIconPressDrawable != null ? cachedIconPressDrawable : cachedIconDrawable)
                : cachedIconDrawable;
        if (d != null) {
            d.setBounds(5, 5, getWidth() - 5, getHeight() - 5);
            d.setAlpha((int) (oscOpacity * 2.55f));
            d.draw(canvas);
        } else {
            paint.setStyle(Paint.Style.STROKE);
            paint.setStrokeWidth(getDefaultStrokeWidth() / 2f);
            canvas.drawText(text, getPercent(getWidth(), 50), getPercent(getHeight(), 63), paint);
        }

        VirtualController.ControllerMode mode = virtualController.getControllerMode();
        boolean showFrame = mode == VirtualController.ControllerMode.MoveButtons
                || mode == VirtualController.ControllerMode.ResizeButtons
                || mode == VirtualController.ControllerMode.DisableEnableButtons
                || icon == -1;

        if (showFrame) {
            paint.setStyle(Paint.Style.STROKE);
            canvas.drawRect(rect, paint);
        }
    }

    private void onClickCallback() {
        _DBG("clicked");
        for (DigitalButtonListener listener : listeners) {
            listener.onClick();
        }
        virtualController.getHandler().removeCallbacks(longClickRunnable);
        virtualController.getHandler().postDelayed(longClickRunnable, timerLongClickTimeout);
    }

    private void onLongClickCallback() {
        _DBG("long click");
        for (DigitalButtonListener listener : listeners) {
            listener.onLongClick();
        }
    }

    private void onReleaseCallback() {
        _DBG("released");
        for (DigitalButtonListener listener : listeners) {
            listener.onRelease();
        }
        virtualController.getHandler().removeCallbacks(longClickRunnable);
    }

    @Override
    public boolean onElementTouchEvent(MotionEvent event) {
        float x = getX() + event.getX();
        float y = getY() + event.getY();
        int action = event.getActionMasked();

        switch (action) {
            case MotionEvent.ACTION_DOWN: {
                movingButton = null;
                setPressed(true);
                onClickCallback();
                invalidate();
                return true;
            }
            case MotionEvent.ACTION_MOVE: {
                checkMovementForAllButtons(x, y);
                return true;
            }
            case MotionEvent.ACTION_CANCEL:
            case MotionEvent.ACTION_UP: {
                setPressed(false);
                onReleaseCallback();
                checkMovementForAllButtons(x, y);
                invalidate();
                return true;
            }
            default:
                return true;
        }
    }
}
