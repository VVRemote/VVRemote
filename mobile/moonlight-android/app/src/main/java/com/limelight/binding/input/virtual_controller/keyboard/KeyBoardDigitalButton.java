package com.limelight.binding.input.virtual_controller.keyboard;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.graphics.RectF;
import android.graphics.drawable.Drawable;
import android.view.MotionEvent;

import androidx.core.content.ContextCompat;

import java.util.ArrayList;
import java.util.List;

/**
 * Digital virtual keyboard/mouse button supporting momentary hold, sticky long-press lock,
 * and {@code MR+} ({@code enableSwitchDown}) self-locking toggle with closed-loop drain release.
 */
public class KeyBoardDigitalButton extends keyBoardVirtualControllerElement {

    public interface DigitalButtonListener {
        void onClick();
        void onLongClick();
        void onRelease();
    }

    private final List<DigitalButtonListener> listeners = new ArrayList<>();
    private String text = "";
    private int icon = -1;
    private Drawable cachedIconDrawable;
    private int cachedAlpha = 255;
    private final long timerLongClickTimeout = 300;
    private final Runnable longClickRunnable = new Runnable() {
        @Override
        public void run() {
            onLongClickCallback();
        }
    };

    private final Paint paint = new Paint();
    private final RectF rect = new RectF();

    private final int layer;
    private KeyBoardDigitalButton movingButton = null;
    private boolean sticky = false;
    private boolean switchDown = false;
    private boolean enableSwitchDown = false;
    private boolean pressDispatched = false;

    public KeyBoardDigitalButton(KeyBoardController controller, String elementId, int layer, Context context) {
        super(controller, context, elementId);
        this.layer = layer;
    }

    boolean inRange(float x, float y) {
        return (this.getX() < x && this.getX() + this.getWidth() > x)
                && (this.getY() < y && this.getY() + this.getHeight() > y);
    }

    public boolean checkMovement(float x, float y, KeyBoardDigitalButton movingButton) {
        if (movingButton.layer != this.layer) {
            return false;
        }

        boolean wasPressed = isPressed();
        if ((this.movingButton == null || movingButton == this.movingButton) && this.inRange(x, y)) {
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
        for (keyBoardVirtualControllerElement element : virtualController.getElements()) {
            if (element != this && element instanceof KeyBoardDigitalButton) {
                ((KeyBoardDigitalButton) element).checkMovement(x, y, this);
            }
        }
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
        Drawable d = id != -1 ? ContextCompat.getDrawable(getContext(), id) : null;
        this.cachedIconDrawable = d != null ? d.mutate() : null;
        if (this.cachedIconDrawable != null) {
            this.cachedIconDrawable.setAlpha(cachedAlpha);
        }
        invalidate();
    }

    @Override
    public void setOpacity(int opacity) {
        super.setOpacity(opacity);
        this.cachedAlpha = Math.max(0, Math.min(255, opacity * 255 / 100));
        if (this.cachedIconDrawable != null) {
            this.cachedIconDrawable.setAlpha(cachedAlpha);
        }
    }

    public void cancelPendingCallbacks() {
        releaseLatchedOrPressedState(false);
    }

    /**
     * Releases momentary, sticky-locked, or {@code MR+} ({@code switchDown}) self-locked states
     * and dispatches {@link DigitalButtonListener#onRelease()} when {@code emitRelease} is true.
     */
    public void releaseLatchedOrPressedState(boolean emitRelease) {
        boolean needsRelease = isPressed() || sticky || (enableSwitchDown && switchDown) || pressDispatched;
        virtualController.getHandler().removeCallbacks(longClickRunnable);
        movingButton = null;
        sticky = false;
        switchDown = false;
        pressDispatched = false;
        setPressed(false);
        if (needsRelease && emitRelease) {
            for (DigitalButtonListener listener : listeners) {
                listener.onRelease();
            }
        }
        invalidate();
    }

    public void setSticky(boolean sticky) {
        this.sticky = sticky;
    }

    public boolean isSticky() {
        return this.sticky;
    }

    public boolean isSwitchLatched() {
        return this.enableSwitchDown && this.switchDown;
    }

    public void setEnableSwitchDown(boolean enableSwitchDown) {
        this.enableSwitchDown = enableSwitchDown;
    }

    @Override
    protected void onElementDraw(Canvas canvas) {
        canvas.drawColor(Color.TRANSPARENT);

        paint.setTextSize(getPercent(getWidth(), 25));
        paint.setTextAlign(Paint.Align.CENTER);
        paint.setStrokeWidth(getDefaultStrokeWidth());

        boolean shouldSetPressed = isPressed() || isSticky() || isSwitchLatched();
        paint.setColor(shouldSetPressed ? pressedColor : getDefaultColor());
        paint.setStyle(shouldSetPressed ? Paint.Style.FILL_AND_STROKE : Paint.Style.STROKE);

        rect.left = rect.top = paint.getStrokeWidth();
        rect.right = getWidth() - rect.left;
        rect.bottom = getHeight() - rect.top;

        if (virtualController.isSquareButtons()) {
            canvas.drawRect(rect, paint);
        } else {
            canvas.drawOval(rect, paint);
        }

        if (cachedIconDrawable != null) {
            cachedIconDrawable.setBounds(5, 5, getWidth() - 5, getHeight() - 5);
            cachedIconDrawable.draw(canvas);
        } else {
            paint.setStyle(Paint.Style.FILL_AND_STROKE);
            paint.setStrokeWidth(getDefaultStrokeWidth() / 2);
            canvas.drawText(text, getPercent(getWidth(), 50), getPercent(getHeight(), 63), paint);
        }
    }

    private void onClickCallback() {
        _DBG("clicked");
        pressDispatched = true;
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
        if (!sticky && !isSwitchLatched()) {
            pressDispatched = false;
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
                if (enableSwitchDown) {
                    switchDown = !switchDown;
                    if (switchDown) {
                        onClickCallback();
                    }
                } else {
                    onClickCallback();
                }
                invalidate();
                return true;
            }
            case MotionEvent.ACTION_MOVE: {
                checkMovementForAllButtons(x, y);
                return true;
            }
            case MotionEvent.ACTION_CANCEL:
            case MotionEvent.ACTION_UP: {
                if (enableSwitchDown && switchDown) {
                    invalidate();
                    return true;
                }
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
