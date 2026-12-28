package com.limelight.ui.sidebar;

import android.animation.ValueAnimator;
import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.RectF;
import android.os.Build;
import android.util.AttributeSet;
import android.util.TypedValue;
import android.view.View;
import android.view.accessibility.AccessibilityNodeInfo;
import android.view.animation.DecelerateInterpolator;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;
import androidx.core.content.ContextCompat;
import androidx.core.view.accessibility.AccessibilityNodeInfoCompat;

import com.limelight.R;

public class PillSwitchView extends View {
    public interface OnCheckedChangeListener {
        void onCheckedChanged(@NonNull PillSwitchView view, boolean isChecked);
    }

    private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final RectF trackRect = new RectF();
    private final int widthPx;
    private final int heightPx;
    private final float padPx;
    private final float strokeWidthPx;
    private final int colorOffTrack;
    private final int colorOffStroke;
    private final int colorOffThumb;
    private final int colorOnTrack;
    private final int colorOnStroke;
    private final int colorOnThumb;

    private boolean checked;
    private float progress;
    private ValueAnimator animator;
    @Nullable
    private OnCheckedChangeListener checkedChangeListener;

    public PillSwitchView(@NonNull Context context) {
        this(context, null);
    }

    public PillSwitchView(@NonNull Context context, @Nullable AttributeSet attrs) {
        super(context, attrs);
        float density = context.getResources().getDisplayMetrics().density;
        this.widthPx = Math.round(42f * density);
        this.heightPx = Math.round(24f * density);
        this.padPx = 2.5f * density;
        this.strokeWidthPx = Math.max(1f, 1f * density);
        this.colorOffTrack = ContextCompat.getColor(context, R.color.sidebar_switch_off_track);
        this.colorOffStroke = ContextCompat.getColor(context, R.color.sidebar_switch_off_stroke);
        this.colorOffThumb = ContextCompat.getColor(context, R.color.sidebar_switch_off_thumb);
        this.colorOnTrack = ContextCompat.getColor(context, R.color.sidebar_switch_on_track);
        this.colorOnStroke = ContextCompat.getColor(context, R.color.sidebar_switch_on_stroke);
        this.colorOnThumb = ContextCompat.getColor(context, R.color.sidebar_switch_on_thumb);
        setClickable(false);
        setFocusable(false);
    }

    public void setOnCheckedChangeListener(@Nullable OnCheckedChangeListener listener) {
        this.checkedChangeListener = listener;
        if (listener != null) {
            setClickable(true);
            setFocusable(true);
            setOnClickListener(v -> {
                if (!isEnabled()) return;
                boolean next = !this.checked;
                setChecked(next, true);
                if (this.checkedChangeListener != null) {
                    this.checkedChangeListener.onCheckedChanged(this, next);
                }
            });
        } else {
            setOnClickListener(null);
            setClickable(false);
            setFocusable(false);
        }
    }

    @Override
    public void setEnabled(boolean enabled) {
        if (isEnabled() != enabled) {
            super.setEnabled(enabled);
            invalidate();
        }
    }

    public boolean isChecked() {
        return checked;
    }

    public void setChecked(boolean checked, boolean animate) {
        float target = checked ? 1f : 0f;
        if (this.checked == checked && animator == null && Math.abs(this.progress - target) < 0.001f) {
            return;
        }
        this.checked = checked;
        if (animator != null) {
            animator.cancel();
            animator = null;
        }
        if (!animate || !isAttachedToWindow()) {
            progress = target;
            invalidate();
            return;
        }
        animator = ValueAnimator.ofFloat(progress, target);
        animator.setDuration(140L);
        animator.setInterpolator(new DecelerateInterpolator());
        animator.addUpdateListener(a -> {
            progress = (Float) a.getAnimatedValue();
            invalidate();
        });
        animator.start();
    }

    @Override
    protected void onDetachedFromWindow() {
        if (animator != null) {
            animator.cancel();
            animator = null;
            progress = checked ? 1f : 0f;
        }
        super.onDetachedFromWindow();
    }

    @Override
    protected void onMeasure(int widthMeasureSpec, int heightMeasureSpec) {
        setMeasuredDimension(
                resolveSize(widthPx, widthMeasureSpec),
                resolveSize(heightPx, heightMeasureSpec));
    }

    @Override
    protected void onDraw(Canvas canvas) {
        float w = getWidth();
        float h = getHeight();
        float halfStroke = strokeWidthPx * 0.5f;
        trackRect.set(halfStroke, halfStroke, w - halfStroke, h - halfStroke);
        float radius = trackRect.height() * 0.5f;

        paint.setStyle(Paint.Style.FILL);
        paint.setColor(applyEnabledAlpha(blendArgb(colorOffTrack, colorOnTrack, progress)));
        canvas.drawRoundRect(trackRect, radius, radius, paint);

        paint.setStyle(Paint.Style.STROKE);
        paint.setStrokeWidth(strokeWidthPx);
        paint.setColor(applyEnabledAlpha(blendArgb(colorOffStroke, colorOnStroke, progress)));
        canvas.drawRoundRect(trackRect, radius, radius, paint);

        float thumbRadius = Math.max(2f, (h - padPx * 2f) * 0.5f);
        float minCx = padPx + thumbRadius;
        float maxCx = Math.max(minCx, w - padPx - thumbRadius);
        float cx = minCx + (maxCx - minCx) * progress;

        paint.setStyle(Paint.Style.FILL);
        paint.setColor(applyEnabledAlpha(blendArgb(colorOffThumb, colorOnThumb, progress)));
        canvas.drawCircle(cx, h * 0.5f, thumbRadius, paint);
    }

    private int applyEnabledAlpha(int argb) {
        if (isEnabled()) {
            return argb;
        }
        int mutedAlpha = Math.round(((argb >>> 24) & 0xFF) * 0.45f);
        return (mutedAlpha << 24) | (argb & 0x00FFFFFF);
    }

    @Override
    public void onInitializeAccessibilityNodeInfo(AccessibilityNodeInfo info) {
        super.onInitializeAccessibilityNodeInfo(info);
        info.setCheckable(true);
        if (Build.VERSION.SDK_INT >= 36) {
            info.setChecked(checked ? AccessibilityNodeInfo.CHECKED_STATE_TRUE : AccessibilityNodeInfo.CHECKED_STATE_FALSE);
        } else {
            AccessibilityNodeInfoCompat.wrap(info).setChecked(checked);
        }
        info.setClassName("android.widget.Switch");
    }

    public static int dp(@NonNull Context context, float dpVal) {
        return Math.round(TypedValue.applyDimension(
                TypedValue.COMPLEX_UNIT_DIP, dpVal, context.getResources().getDisplayMetrics()));
    }

    private static int blendArgb(int c0, int c1, float t) {
        float clamped = Math.max(0f, Math.min(1f, t));
        float inv = 1f - clamped;
        int a = Math.round(((c0 >>> 24) & 0xFF) * inv + ((c1 >>> 24) & 0xFF) * clamped);
        int r = Math.round(((c0 >>> 16) & 0xFF) * inv + ((c1 >>> 16) & 0xFF) * clamped);
        int g = Math.round(((c0 >>> 8) & 0xFF) * inv + ((c1 >>> 8) & 0xFF) * clamped);
        int b = Math.round((c0 & 0xFF) * inv + (c1 & 0xFF) * clamped);
        return (a << 24) | (r << 16) | (g << 8) | b;
    }
}
