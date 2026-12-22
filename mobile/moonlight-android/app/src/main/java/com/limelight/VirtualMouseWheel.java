package com.limelight;

import android.animation.ValueAnimator;
import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.RectF;
import android.view.View;
import android.view.animation.DecelerateInterpolator;

/** A transient visual thumb. Only real drag deltas send wheel events. */
final class VirtualMouseWheel extends View {
    private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final RectF box = new RectF();
    private final float density;
    private float offset;
    private ValueAnimator returning;

    VirtualMouseWheel(Context context) {
        super(context);
        density = getResources().getDisplayMetrics().density;
        setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
        setVisibility(INVISIBLE);
        setElevation(dp(7));
        setClickable(false);
        setFocusable(false);
    }

    private float dp(float n) { return density * n; }

    void expand(float centerX, float centerY, float top, float bottom) {
        if (returning != null) returning.cancel();
        float room = Math.max(dp(50), bottom - top);
        float h = getHeight();
        float placed = Math.min(h,room);
        setPivotY(0);
        setScaleY(placed / Math.max(1f,h));
        setX(centerX - getWidth()/2f);
        setY(Math.max(top, Math.min(bottom - placed, centerY - placed/2)));
        offset = 0;
        setAlpha(1f);
        setVisibility(VISIBLE);
        invalidate();
    }

    void move(float dy) {
        float travel = Math.max(1f, getHeight()/2f - dp(26));
        offset = (float)Math.tanh(dy / (travel * .95f)) * travel;
        invalidate();
    }

    void collapse(boolean animate) {
        if (returning != null) returning.cancel();
        if (!animate || getVisibility() != VISIBLE) {
            offset = 0;
            setVisibility(INVISIBLE);
            return;
        }
        float from = offset;
        returning = ValueAnimator.ofFloat(0f,1f);
        returning.setDuration(145);
        returning.setInterpolator(new DecelerateInterpolator());
        returning.addUpdateListener(a -> {
            float p = (float)a.getAnimatedValue();
            offset = from * (1f-p);
            setAlpha(1f - p*p);
            invalidate();
            if (p >= 1f) setVisibility(INVISIBLE);
        });
        returning.start();
    }

    @Override protected void onDraw(Canvas c) {
        float x = getWidth()*.5f, y = getHeight()*.5f;
        paint.setStyle(Paint.Style.FILL);
        box.set(1,1,getWidth()-1,getHeight()-1);
        paint.setColor(0xfa14212f);
        c.drawRoundRect(box,x,x,paint);
        paint.setColor(0xa183b9bc);
        paint.setStyle(Paint.Style.STROKE);
        paint.setStrokeWidth(dp(.8f));
        c.drawRoundRect(box,x,x,paint);
        paint.setStrokeCap(Paint.Cap.ROUND);
        for(int i=-5;i<=5;i++) {
            float mark = y + i*dp(12);
            float width = dp(i == 0 ? 10 : 5);
            paint.setColor(i == 0 ? 0xff7ee9da : 0x82778e9e);
            c.drawLine(x-width,mark,x+width,mark,paint);
        }
        paint.setStyle(Paint.Style.FILL);
        paint.setColor(0xff65e2c8);
        box.set(dp(5),y+offset-dp(16),getWidth()-dp(5),y+offset+dp(16));
        c.drawRoundRect(box,dp(11),dp(11),paint);
        paint.setColor(0xff123b37);
        paint.setStrokeWidth(dp(1.6f));
        for(int i=-1;i<=1;i++) {
            float line=y+offset+i*dp(4);
            c.drawLine(x-dp(6),line,x+dp(6),line,paint);
        }
    }
}
