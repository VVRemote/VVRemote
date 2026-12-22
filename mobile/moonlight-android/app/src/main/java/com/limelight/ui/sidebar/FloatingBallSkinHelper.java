package com.limelight.ui.sidebar;

import android.animation.Animator;
import android.animation.AnimatorListenerAdapter;
import android.animation.ValueAnimator;
import android.content.Context;
import android.graphics.Outline;
import android.graphics.Rect;
import android.os.Build;
import android.view.Gravity;
import android.view.HapticFeedbackConstants;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.ViewOutlineProvider;
import android.view.animation.Interpolator;
import android.widget.FrameLayout;
import android.widget.ImageButton;

import androidx.annotation.NonNull;

import com.limelight.R;

import java.util.Collections;
import java.util.function.BooleanSupplier;

/**
 * Extracted visual skinning, outline provider, multi-pointer raw coordinate helper,
 * edge-snap / idle / wake RenderNode animators, and Android 10+ gesture exclusion rectangle
 * updater for {@link FloatingBallController}.
 */
final class FloatingBallSkinHelper {

    private FloatingBallSkinHelper() {
    }

    static void configureInitialLayoutAndOutline(
            @NonNull ImageButton ballView,
            @NonNull Context ctx,
            final int hitWidthPx,
            final int hitHeightPx,
            final int hitPadHPx,
            final int hitPadVPx,
            final int ballSizePx,
            @NonNull final BooleanSupplier stealthActiveSupplier
    ) {
        ViewGroup.LayoutParams rawLp = ballView.getLayoutParams();
        FrameLayout.LayoutParams lp = (rawLp instanceof FrameLayout.LayoutParams)
                ? (FrameLayout.LayoutParams) rawLp
                : new FrameLayout.LayoutParams(hitWidthPx, hitHeightPx);
        lp.width = hitWidthPx;
        lp.height = hitHeightPx;
        lp.gravity = Gravity.TOP | Gravity.LEFT;
        lp.setMargins(0, 0, 0, 0);
        ballView.setFocusable(false);
        ballView.setFocusableInTouchMode(false);
        ballView.setLayoutParams(lp);

        int iconPadH = hitPadHPx + PillSwitchView.dp(ctx, 9);
        int iconPadV = hitPadVPx + PillSwitchView.dp(ctx, 9);
        ballView.setPadding(iconPadH, iconPadV, iconPadH, iconPadV);

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP) {
            ballView.setClipToOutline(false);
            ballView.setOutlineProvider(new ViewOutlineProvider() {
                @Override
                public void getOutline(View view, Outline outline) {
                    if (stealthActiveSupplier.getAsBoolean()) {
                        outline.setEmpty();
                    } else {
                        outline.setOval(hitPadHPx, hitPadVPx, hitPadHPx + ballSizePx, hitPadVPx + ballSizePx);
                    }
                }
            });
        }
    }

    static void applyVisualSkin(
            @NonNull ImageButton ballView,
            boolean stealth,
            boolean dockedRight
    ) {
        if (stealth) {
            ballView.setImageDrawable(null);
            ballView.setBackgroundResource(dockedRight
                    ? R.drawable.sidebar_bg_stealth_edge_handle_right
                    : R.drawable.sidebar_bg_stealth_edge_handle_left);
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP) {
                ballView.setElevation(PillSwitchView.dp(ballView.getContext(), 2));
                ballView.invalidateOutline();
            }
        } else {
            ballView.setImageResource(R.drawable.ic_quick_sidebar_ball);
            ballView.setBackgroundResource(R.drawable.sidebar_bg_ball_hit_target);
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP) {
                ballView.setElevation(PillSwitchView.dp(ballView.getContext(), 8));
                ballView.invalidateOutline();
            }
        }
    }

    static float getPointerRawX(@NonNull MotionEvent event, int pointerIndex, @NonNull View view) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            return event.getRawX(pointerIndex);
        }
        if (pointerIndex == 0) {
            return event.getRawX();
        }
        return event.getRawX() + (event.getX(pointerIndex) - event.getX(0)) * view.getScaleX();
    }

    static float getPointerRawY(@NonNull MotionEvent event, int pointerIndex, @NonNull View view) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            return event.getRawY(pointerIndex);
        }
        if (pointerIndex == 0) {
            return event.getRawY();
        }
        return event.getRawY() + (event.getY(pointerIndex) - event.getY(0)) * view.getScaleY();
    }

    static void performTickHaptic(@NonNull View v) {
        int constant = Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP
                ? HapticFeedbackConstants.CLOCK_TICK
                : HapticFeedbackConstants.VIRTUAL_KEY;
        v.performHapticFeedback(constant);
    }

    static void clearExclusion(@NonNull ImageButton ballView, @NonNull Rect lastApplied) {
        lastApplied.setEmpty();
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            ballView.setSystemGestureExclusionRects(Collections.emptyList());
        }
    }

    static boolean applyEdgeGestureExclusion(
            @NonNull ImageButton ballView,
            @NonNull View parent,
            boolean dockedRight,
            int hitWidthPx,
            int hitHeightPx,
            int exclusionQuotaMaxPx,
            boolean hadExclusion,
            @NonNull Rect lastAppliedExclusionRect,
            @NonNull Rect scratchExclusionRect
    ) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) {
            return hadExclusion;
        }
        int currentTx = Math.round(ballView.getTranslationX());
        int currentTy = Math.round(ballView.getTranslationY());
        FloatingBallInsetHelper.computeEdgeExclusionRect(
                parent, dockedRight, currentTx, currentTy, hitWidthPx, hitHeightPx,
                exclusionQuotaMaxPx, scratchExclusionRect);
        scratchExclusionRect.offset(-currentTx, -currentTy);
        if (hadExclusion && lastAppliedExclusionRect.equals(scratchExclusionRect)) {
            return true;
        }
        lastAppliedExclusionRect.set(scratchExclusionRect);
        ballView.setSystemGestureExclusionRects(Collections.singletonList(new Rect(lastAppliedExclusionRect)));
        return true;
    }

    @NonNull
    static ValueAnimator startEdgeSnapAnimator(
            @NonNull final ImageButton ballView,
            final int parentWidth,
            final float releasedBaseLeft,
            final float releasedBaseTop,
            final int targetBaseLeft,
            final int targetBaseTop,
            @NonNull final Interpolator snapInterpolator,
            @NonNull final BooleanSupplier shouldAbortOrSkipEnd,
            @NonNull final Runnable onSettledAtBase
    ) {
        final float deltaX = releasedBaseLeft - targetBaseLeft;
        final float deltaY = releasedBaseTop - targetBaseTop;
        ballView.setTranslationX(releasedBaseLeft);
        ballView.setTranslationY(releasedBaseTop);
        float distanceRatio = Math.min(1f, (float) (Math.hypot(deltaX, deltaY) / Math.max(1f, parentWidth * 0.6f)));
        ValueAnimator anim = ValueAnimator.ofFloat(1f, 0f);
        anim.setDuration(Math.round(140L + 100L * distanceRatio));
        anim.setInterpolator(snapInterpolator);
        anim.addUpdateListener(a -> {
            if (shouldAbortOrSkipEnd.getAsBoolean()) {
                return;
            }
            float factor = (Float) a.getAnimatedValue();
            ballView.setTranslationX(targetBaseLeft + deltaX * factor);
            ballView.setTranslationY(targetBaseTop + deltaY * factor);
        });
        anim.addListener(new AnimatorListenerAdapter() {
            @Override
            public void onAnimationEnd(Animator animation) {
                if (!shouldAbortOrSkipEnd.getAsBoolean()) {
                    onSettledAtBase.run();
                }
            }
        });
        anim.start();
        return anim;
    }

    static void animateEnterIdle(
            @NonNull ImageButton ballView,
            boolean stealth,
            int baseLeftPx,
            float tuckOffsetPx,
            float targetAlpha,
            @NonNull Interpolator interpolator,
            @NonNull Runnable onEndExclusionUpdate
    ) {
        if (stealth) {
            ballView.animate()
                    .alpha(targetAlpha)
                    .translationX(baseLeftPx)
                    .setDuration(260L)
                    .setInterpolator(interpolator)
                    .start();
            return;
        }
        ballView.animate()
                .alpha(targetAlpha)
                .translationX(baseLeftPx + tuckOffsetPx)
                .setDuration(280L)
                .setInterpolator(interpolator)
                .withEndAction(onEndExclusionUpdate)
                .start();
    }

    static void animateWakeFromIdle(
            @NonNull ImageButton ballView,
            int baseLeftPx,
            float activeAlpha,
            @NonNull Interpolator interpolator,
            @NonNull Runnable onAwakeEnd
    ) {
        ballView.animate()
                .alpha(activeAlpha)
                .translationX(baseLeftPx)
                .setDuration(150L)
                .setInterpolator(interpolator)
                .withEndAction(onAwakeEnd)
                .start();
    }

    static void animateShowBall(
            @NonNull ImageButton ballView,
            boolean animate,
            boolean wasHidden,
            boolean stealth,
            float targetAlpha,
            @NonNull Interpolator interpolator,
            @NonNull Runnable onShownIdleSchedule
    ) {
        if (animate && wasHidden && !stealth) {
            ballView.setAlpha(0f);
            ballView.setScaleX(0.76f);
            ballView.setScaleY(0.76f);
            ballView.animate()
                    .alpha(targetAlpha)
                    .scaleX(1f)
                    .scaleY(1f)
                    .setDuration(165L)
                    .setInterpolator(interpolator)
                    .withEndAction(onShownIdleSchedule)
                    .start();
        } else {
            ballView.setAlpha(targetAlpha);
            ballView.setScaleX(1f);
            ballView.setScaleY(1f);
            if (!stealth) {
                onShownIdleSchedule.run();
            }
        }
    }

    static void animateHideBall(
            @NonNull ImageButton ballView,
            boolean animate,
            @NonNull Runnable onHiddenFinalize
    ) {
        if (animate && ballView.getVisibility() == View.VISIBLE) {
            ballView.animate()
                    .alpha(0f)
                    .scaleX(0.76f)
                    .scaleY(0.76f)
                    .setDuration(125L)
                    .withEndAction(onHiddenFinalize)
                    .start();
        } else {
            ballView.setVisibility(View.GONE);
        }
    }
}
