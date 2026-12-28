/**
 * Created by Karim Mreisi.
 */

package com.limelight.binding.input.virtual_controller;

import android.content.Context;
import android.content.res.Configuration;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.view.MotionEvent;
import android.view.View;
import android.widget.FrameLayout;

import com.limelight.R;
import com.limelight.utils.VibeDialogs;

import org.json.JSONException;
import org.json.JSONObject;

/** Layout editing shared by gamepad and keyboard controls. Active input belongs to each control. */
public abstract class VirtualControlView extends View {
    public static final int EID_DPAD = 1;
    public static final int EID_LT = 2;
    public static final int EID_RT = 3;
    public static final int EID_LB = 4;
    public static final int EID_RB = 5;
    public static final int EID_A = 6;
    public static final int EID_B = 7;
    public static final int EID_X = 8;
    public static final int EID_Y = 9;
    public static final int EID_BACK = 10;
    public static final int EID_START = 11;
    public static final int EID_LS = 12;
    public static final int EID_RS = 13;
    public static final int EID_LSB = 14;
    public static final int EID_RSB = 15;

    protected enum Mode { ACTIVE, MOVE, RESIZE, TOGGLE }

    private static final int SELECTED = 0xF000FF00;
    private static final int MIN_SIZE_PX = 20;
    private final Paint outline = new Paint();
    private int cachedStrokeWidthPx = -1;
    private Mode drag = Mode.ACTIVE;
    private int pressedX, pressedY, initialWidth, initialHeight;
    protected int normalColor = 0xF0888888;
    protected int pressedColor;
    public boolean enabled = true;

    protected VirtualControlView(Context context, int pressedColor) {
        super(context);
        this.pressedColor = pressedColor;
        outline.setColor(SELECTED);
        outline.setStyle(Paint.Style.STROKE);
    }

    protected abstract Mode controlMode();
    protected abstract void onElementDraw(Canvas canvas);
    public abstract boolean onElementTouchEvent(MotionEvent event);

    @Override protected void onDraw(Canvas canvas) {
        onElementDraw(canvas);
        if (drag != Mode.ACTIVE) {
            int stroke = getDefaultStrokeWidth();
            outline.setStrokeWidth(stroke);
            canvas.drawRect(stroke, stroke, getWidth() - stroke, getHeight() - stroke, outline);
        }
        super.onDraw(canvas);
    }

    @Override protected void onConfigurationChanged(Configuration newConfig) {
        super.onConfigurationChanged(newConfig);
        cachedStrokeWidthPx = -1;
    }

    protected int getDefaultStrokeWidth() {
        if (cachedStrokeWidthPx < 0) {
            cachedStrokeWidthPx = (int) (getResources().getDisplayMetrics().heightPixels * 0.004f);
        }
        return cachedStrokeWidthPx;
    }

    protected int getDefaultColor() {
        switch (controlMode()) {
            case MOVE: return 0xF0FF0000;
            case RESIZE: return 0xF0FF00FF;
            case TOGGLE: return enabled ? SELECTED : 0xF0AAAAAA;
            default: return normalColor;
        }
    }

    public void setColors(int normalColor, int pressedColor) {
        this.normalColor = normalColor;
        this.pressedColor = pressedColor;
        invalidate();
    }

    public void setOpacity(int opacity) {
        int alpha = (opacity * 255 / 100) << 24;
        setColors(alpha | (normalColor & 0x00FFFFFF), alpha | (pressedColor & 0x00FFFFFF));
    }

    protected final float getPercent(float value, float percent) {
        return value / 100 * percent;
    }

    protected final int getCorrectWidth() {
        return Math.min(getWidth(), getHeight());
    }

    protected void showConfigurationDialog() {
        CharSequence[] actions = {
                getContext().getString(R.string.keyboard_layout_move),
                getContext().getString(R.string.keyboard_layout_resize),
                getContext().getString(android.R.string.cancel)
        };
        VibeDialogs.builder(getContext()).setTitle(R.string.keyboard_layout_edit)
                .setItems(actions, (dialog, which) -> {
                    if (which == 0) drag = Mode.MOVE;
                    else if (which == 1) drag = Mode.RESIZE;
                    else endDrag();
                }).show();
    }

    @Override public boolean onTouchEvent(MotionEvent event) {
        // A touch outside the stream can send a secondary pointer to a held control.
        if (event.getActionIndex() != 0) return true;
        Mode mode = controlMode();
        if (mode == Mode.ACTIVE) return onElementTouchEvent(event);

        switch (event.getActionMasked()) {
            case MotionEvent.ACTION_DOWN:
                pressedX = (int) event.getX();
                pressedY = (int) event.getY();
                initialWidth = getWidth();
                initialHeight = getHeight();
                if (mode == Mode.TOGGLE) toggleEnabled();
                else drag = mode;
                break;
            case MotionEvent.ACTION_MOVE:
                int dx = (int) event.getX() - pressedX;
                int dy = (int) event.getY() - pressedY;
                if (drag == Mode.MOVE) {
                    moveTo((int) getX() + dx, (int) getY() + dy);
                } else if (drag == Mode.RESIZE) {
                    FrameLayout.LayoutParams params = (FrameLayout.LayoutParams) getLayoutParams();
                    params.width = Math.max(MIN_SIZE_PX, initialWidth + dx);
                    params.height = Math.max(MIN_SIZE_PX, initialHeight + dy);
                    requestLayout();
                }
                break;
            case MotionEvent.ACTION_CANCEL:
            case MotionEvent.ACTION_UP:
                if (drag == Mode.MOVE) onMoveFinished();
                endDrag();
                break;
        }
        return true;
    }

    protected void moveTo(int left, int top) {
        FrameLayout.LayoutParams params = (FrameLayout.LayoutParams) getLayoutParams();
        params.setMargins(Math.max(0, left), Math.max(0, top), 0, 0);
        requestLayout();
    }

    protected void onMoveFinished() {
        // Free placement needs no adjustment after release.
    }

    private void endDrag() {
        drag = Mode.ACTIVE;
        invalidate();
    }

    protected void toggleEnabled() {
        enabled = !enabled;
    }

    public JSONObject getConfiguration() throws JSONException {
        FrameLayout.LayoutParams params = (FrameLayout.LayoutParams) getLayoutParams();
        return new JSONObject().put("LEFT", params.leftMargin).put("TOP", params.topMargin)
                .put("WIDTH", params.width).put("HEIGHT", params.height).put("ENABLED", enabled);
    }

    public void loadConfiguration(JSONObject configuration) throws JSONException {
        FrameLayout.LayoutParams params = (FrameLayout.LayoutParams) getLayoutParams();
        params.leftMargin = configuration.getInt("LEFT");
        params.topMargin = configuration.getInt("TOP");
        params.width = configuration.getInt("WIDTH");
        params.height = configuration.getInt("HEIGHT");
        enabled = configuration.getBoolean("ENABLED");
        restoreVisibility(configuration);
        requestLayout();
    }

    protected void restoreVisibility(JSONObject configuration) {
        setVisibility(enabled ? VISIBLE : GONE);
    }

    // Retain the silent debug hook used by existing input elements.
    protected static final void _DBG(String text) {}
}
