package com.limelight.ui.sidebar;

import android.animation.ValueAnimator;
import android.annotation.SuppressLint;
import android.content.Context;
import android.content.SharedPreferences;
import android.content.res.Configuration;
import android.graphics.Rect;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.view.MotionEvent;
import android.view.VelocityTracker;
import android.view.View;
import android.view.ViewConfiguration;
import android.view.animation.DecelerateInterpolator;
import android.view.animation.Interpolator;
import android.view.animation.PathInterpolator;
import android.widget.ImageButton;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

/**
 * UU-Remote-inspired floating quick-sidebar trigger with:
 * - Real 56x64dp ViewGroup touch target wrapping a 40x40dp visual smoked-glass orb (zero parent TouchDelegate)
 * - Zero-relayout GPU RenderNode translation during 120Hz drag and edge snap animations
 * - Active pointer ID lock preventing multi-finger game touch cross-talk
 * - Vertical DisplayCutout evasion keeping the orb flush with the screen edge
 * - Anti-lockout Stealth Edge Handle fallback when both floating ball and Back-key menu triggers are disabled
 */
public final class FloatingBallController {

    public interface PeekTapPolicy {
        boolean shouldRequireWakeStepInPeek();
    }

    public interface FallbackExitPolicy {
        boolean hasAlternativeMenuTrigger();
    }

    private static final String PREFS_NAME = "vvremote_sidebar_ball";
    private static final String KEY_DOCKED_RIGHT = "docked_right";
    private static final String KEY_Y_FRACTION = "y_fraction";

    private static final float ACTIVE_ALPHA = 0.88f;
    private static final float IDLE_ALPHA = 0.50f;
    private static final float DRAG_ALPHA = 0.96f;
    private static final float STEALTH_IDLE_ALPHA = 0.22f;
    private static final float STEALTH_AWAKE_ALPHA = 0.72f;
    private static final float EDGE_TUCK_RATIO = 0.44f;
    private static final long IDLE_DELAY_MS = 3200L;
    private static final float FLING_VELOCITY_THRESHOLD_DP = 550f;
    private static final float INWARD_PULL_MAX_DIST_DP = 76f;
    private static final float INWARD_PULL_VELOCITY_DP = 320f;

    private static final Interpolator DECEL_INTERPOLATOR = new DecelerateInterpolator();
    private static final Interpolator SNAP_INTERPOLATOR =
            Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP
                    ? new PathInterpolator(0.22f, 1f, 0.36f, 1f)
                    : new DecelerateInterpolator();

    private final ImageButton ballView;
    private final Runnable onTapCallback;
    @Nullable private final PeekTapPolicy peekTapPolicy;
    @Nullable private final FallbackExitPolicy fallbackExitPolicy;
    private final SharedPreferences prefs;
    private final Handler handler = new Handler(Looper.getMainLooper());

    private final int touchSlop;
    private final int ballSizePx;
    private final int hitPadHPx;
    private final int hitPadVPx;
    private final int hitWidthPx;
    private final int hitHeightPx;
    private final int edgeMarginPx;
    private final int exclusionQuotaMaxPx;
    private final float flingThresholdPx;
    private final float inwardPullMaxDistPx;
    private final float inwardPullVelocityPx;

    private boolean userEnabled;
    private boolean suppressedByDrawer = false;
    private boolean suppressedByPip = false;
    private int lastPipWidthPx = 0;
    private int lastPipHeightPx = 0;
    private boolean awaitingPostPipExpand = false;
    private boolean destroyed = false;

    private boolean dockedRight;
    private boolean hasSavedYFraction;
    private float yFraction;
    private boolean initialPositionApplied = false;
    private boolean idleTucked = false;
    private boolean stealthAwake = false;
    private boolean appliedStealthVisuals = false;
    private boolean appliedStealthDockedRight = true;

    private int baseLeftPx = 0;
    private int baseTopPx = 0;

    private int activePointerId = MotionEvent.INVALID_POINTER_ID;
    private float downRawX;
    private float downRawY;
    private int dragStartOrbLeftPx;
    private int dragStartOrbTopPx;
    private int liveDragOrbLeftPx;
    private int liveDragOrbTopPx;
    private boolean dragging = false;
    private VelocityTracker velocityTracker;

    private ValueAnimator snapAnimator;
    private final Rect lastAppliedExclusionRect = new Rect();
    private final Rect scratchExclusionRect = new Rect();
    private final Rect scratchSafeBounds = new Rect();
    private boolean hasAppliedExclusionRect = false;

    private final Runnable idleRunnable = this::enterIdleState;

    private final View.OnLayoutChangeListener parentLayoutListener =
            (v, l, t, r, b, ol, ot, or, ob) -> {
                if (destroyed || suppressedByPip) {
                    return;
                }
                int w = r - l;
                int h = b - t;
                if (w <= 0 || h <= 0) {
                    return;
                }
                if (awaitingPostPipExpand) {
                    if (w <= lastPipWidthPx && h <= lastPipHeightPx) {
                        return;
                    }
                    awaitingPostPipExpand = false;
                }
                if (w != (or - ol) || h != (ob - ot) || !initialPositionApplied) {
                    applyNormalizedPosition(w, h);
                }
            };

    public FloatingBallController(@NonNull ImageButton ballView, boolean initiallyEnabled,
            @NonNull Runnable onTapCallback) {
        this(ballView, initiallyEnabled, onTapCallback, null, null);
    }

    public FloatingBallController(@NonNull ImageButton ballView, boolean initiallyEnabled,
            @NonNull Runnable onTapCallback, @Nullable PeekTapPolicy peekTapPolicy) {
        this(ballView, initiallyEnabled, onTapCallback, peekTapPolicy, null);
    }

    public FloatingBallController(
            @NonNull ImageButton ballView,
            boolean initiallyEnabled,
            @NonNull Runnable onTapCallback,
            @Nullable PeekTapPolicy peekTapPolicy,
            @Nullable FallbackExitPolicy fallbackExitPolicy
    ) {
        this.ballView = ballView;
        this.userEnabled = initiallyEnabled;
        this.onTapCallback = onTapCallback;
        this.peekTapPolicy = peekTapPolicy;
        this.fallbackExitPolicy = fallbackExitPolicy;

        Context ctx = ballView.getContext();
        this.prefs = ctx.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE);
        this.dockedRight = prefs.getBoolean(KEY_DOCKED_RIGHT, true);
        this.hasSavedYFraction = prefs.contains(KEY_Y_FRACTION);
        this.yFraction = clamp(prefs.getFloat(KEY_Y_FRACTION, resolveDefaultYFraction(ctx)), 0.02f, 0.98f);
        this.touchSlop = ViewConfiguration.get(ctx).getScaledTouchSlop();
        this.ballSizePx = PillSwitchView.dp(ctx, 40);
        this.hitPadHPx = PillSwitchView.dp(ctx, 8);
        this.hitPadVPx = PillSwitchView.dp(ctx, 12);
        this.hitWidthPx = ballSizePx + hitPadHPx * 2;
        this.hitHeightPx = ballSizePx + hitPadVPx * 2;
        this.edgeMarginPx = PillSwitchView.dp(ctx, 4);
        this.exclusionQuotaMaxPx = PillSwitchView.dp(ctx, 120);
        this.flingThresholdPx = PillSwitchView.dp(ctx, FLING_VELOCITY_THRESHOLD_DP);
        this.inwardPullMaxDistPx = PillSwitchView.dp(ctx, INWARD_PULL_MAX_DIST_DP);
        this.inwardPullVelocityPx = PillSwitchView.dp(ctx, INWARD_PULL_VELOCITY_DP);

        FloatingBallSkinHelper.configureInitialLayoutAndOutline(
                ballView, ctx, hitWidthPx, hitHeightPx, hitPadHPx, hitPadVPx, ballSizePx,
                this::isStealthHandleActive);
        applyModeVisualSkin(true);
        attachTouchAndInsetHandlers();
        syncVisibility(false);
    }

    public boolean isDockedRight() {
        return dockedRight;
    }

    public boolean isStealthHandleActive() {
        return !destroyed && !userEnabled
                && fallbackExitPolicy != null
                && !fallbackExitPolicy.hasAlternativeMenuTrigger();
    }

    private void applyModeVisualSkin(boolean force) {
        boolean stealth = isStealthHandleActive();
        if (!force && stealth == appliedStealthVisuals
                && (!stealth || dockedRight == appliedStealthDockedRight)) {
            return;
        }
        appliedStealthVisuals = stealth;
        appliedStealthDockedRight = dockedRight;
        if (!stealth) {
            stealthAwake = false;
        }
        FloatingBallSkinHelper.applyVisualSkin(ballView, stealth, dockedRight);
    }

    @SuppressLint("ClickableViewAccessibility")
    private void attachTouchAndInsetHandlers() {
        View parent = getParentView();
        if (parent != null) {
            parent.addOnLayoutChangeListener(parentLayoutListener);
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.KITKAT_WATCH) {
            ballView.setOnApplyWindowInsetsListener((v, insets) -> {
                if (!destroyed) {
                    View p = getParentView();
                    if (p != null && p.getWidth() > 0 && p.getHeight() > 0 && !dragging) {
                        applyNormalizedPosition(p.getWidth(), p.getHeight());
                    }
                }
                return insets;
            });
        }
        ballView.setOnTouchListener(this::handleBallTouch);
    }

    private boolean handleBallTouch(View view, MotionEvent event) {
        if (!shouldBeVisible()) {
            return false;
        }
        View parentView = getParentView();
        if (parentView == null || parentView.getWidth() <= 0 || parentView.getHeight() <= 0) {
            return false;
        }
        switch (event.getActionMasked()) {
            case MotionEvent.ACTION_DOWN: {
                cancelSnapAnimator();
                handler.removeCallbacks(idleRunnable);
                recycleVelocityTracker();
                velocityTracker = VelocityTracker.obtain();
                velocityTracker.addMovement(event);

                activePointerId = event.getPointerId(0);
                downRawX = FloatingBallSkinHelper.getPointerRawX(event, 0, view);
                downRawY = FloatingBallSkinHelper.getPointerRawY(event, 0, view);
                dragStartOrbLeftPx = baseLeftPx + hitPadHPx;
                dragStartOrbTopPx = baseTopPx + hitPadVPx;
                liveDragOrbLeftPx = dragStartOrbLeftPx;
                liveDragOrbTopPx = dragStartOrbTopPx;
                dragging = false;

                if (!isStealthHandleActive()) {
                    view.setPressed(true);
                    view.animate().scaleX(0.92f).scaleY(0.92f).setDuration(85L).start();
                }
                return true;
            }
            case MotionEvent.ACTION_MOVE: {
                int ptrIdx = event.findPointerIndex(activePointerId);
                if (ptrIdx < 0) {
                    return true;
                }
                if (velocityTracker != null) {
                    velocityTracker.addMovement(event);
                }
                float dx = FloatingBallSkinHelper.getPointerRawX(event, ptrIdx, view) - downRawX;
                float dy = FloatingBallSkinHelper.getPointerRawY(event, ptrIdx, view) - downRawY;

                if (!dragging && Math.hypot(dx, dy) > touchSlop) {
                    dragging = true;
                    idleTucked = false;
                    view.setPressed(false);
                    view.animate().cancel();
                    view.setAlpha(isStealthHandleActive() ? STEALTH_AWAKE_ALPHA : DRAG_ALPHA);
                    if (!isStealthHandleActive()) {
                        view.setScaleX(1.05f);
                        view.setScaleY(1.05f);
                    }
                }
                if (dragging) {
                    FloatingBallInsetHelper.computeSafeOrbBounds(
                            parentView, ballSizePx, edgeMarginPx, isStealthHandleActive(), scratchSafeBounds);
                    liveDragOrbLeftPx = Math.round(clamp(
                            dragStartOrbLeftPx + dx, scratchSafeBounds.left, scratchSafeBounds.right - ballSizePx));
                    liveDragOrbTopPx = Math.round(clamp(
                            dragStartOrbTopPx + dy, scratchSafeBounds.top, scratchSafeBounds.bottom - ballSizePx));
                    ballView.setTranslationX(liveDragOrbLeftPx - hitPadHPx);
                    ballView.setTranslationY(liveDragOrbTopPx - hitPadVPx);
                }
                return true;
            }
            case MotionEvent.ACTION_POINTER_DOWN:
                return true;
            case MotionEvent.ACTION_POINTER_UP: {
                int actionIdx = event.getActionIndex();
                if (event.getPointerId(actionIdx) == activePointerId) {
                    int newIdx = (actionIdx == 0) ? 1 : 0;
                    if (newIdx < event.getPointerCount()) {
                        activePointerId = event.getPointerId(newIdx);
                        downRawX = FloatingBallSkinHelper.getPointerRawX(event, newIdx, view);
                        downRawY = FloatingBallSkinHelper.getPointerRawY(event, newIdx, view);
                        dragStartOrbLeftPx = liveDragOrbLeftPx;
                        dragStartOrbTopPx = liveDragOrbTopPx;
                    }
                }
                return true;
            }
            case MotionEvent.ACTION_CANCEL: {
                activePointerId = MotionEvent.INVALID_POINTER_ID;
                view.setPressed(false);
                recycleVelocityTracker();
                view.animate().scaleX(1f).scaleY(1f).setDuration(120L).start();
                dragging = false;
                ballView.setTranslationY(baseTopPx);
                ballView.setTranslationX(baseLeftPx + (idleTucked ? computeTuckOffsetPx(parentView) : 0f));
                ballView.setAlpha(resolveRestAlpha());
                updateGestureExclusion();
                if (!idleTucked) {
                    scheduleIdle();
                }
                return true;
            }
            case MotionEvent.ACTION_UP:
                return handleActionUp(view, parentView, event);
            default:
                return false;
        }
    }

    private boolean handleActionUp(@NonNull View view, @NonNull View parentView, @NonNull MotionEvent event) {
        int ptrIdx = event.findPointerIndex(activePointerId);
        float upRawX = ptrIdx >= 0 ? FloatingBallSkinHelper.getPointerRawX(event, ptrIdx, view) : event.getRawX();
        float upRawY = ptrIdx >= 0 ? FloatingBallSkinHelper.getPointerRawY(event, ptrIdx, view) : event.getRawY();

        view.setPressed(false);
        float vx = 0f;
        if (velocityTracker != null) {
            velocityTracker.addMovement(event);
            velocityTracker.computeCurrentVelocity(1000);
            vx = velocityTracker.getXVelocity(activePointerId);
            recycleVelocityTracker();
        }
        activePointerId = MotionEvent.INVALID_POINTER_ID;
        view.animate().scaleX(1f).scaleY(1f).setDuration(120L).start();

        float totalDx = upRawX - downRawX;
        float totalDy = upRawY - downRawY;
        float inwardDx = dockedRight ? -totalDx : totalDx;
        float inwardVx = dockedRight ? -vx : vx;
        boolean stealth = isStealthHandleActive();

        boolean isQuickInwardPull = inwardDx >= touchSlop
                && inwardDx <= inwardPullMaxDistPx
                && Math.abs(totalDy) <= Math.max(touchSlop, inwardDx * 0.72f)
                && (inwardVx >= inwardPullVelocityPx || (stealth && inwardDx >= touchSlop * 2));

        if (isQuickInwardPull) {
            dragging = false;
            idleTucked = false;
            stealthAwake = false;
            ballView.setTranslationX(baseLeftPx);
            ballView.setTranslationY(baseTopPx);
            ballView.setAlpha(stealth ? STEALTH_AWAKE_ALPHA : ACTIVE_ALPHA);
            FloatingBallSkinHelper.performTickHaptic(view);
            scheduleIdle();
            onTapCallback.run();
            return true;
        }

        if (!dragging) {
            if (stealth) {
                if (!stealthAwake) {
                    stealthAwake = true;
                    FloatingBallSkinHelper.performTickHaptic(view);
                    ballView.animate().alpha(STEALTH_AWAKE_ALPHA).setDuration(140L).start();
                    scheduleIdle();
                } else {
                    stealthAwake = false;
                    FloatingBallSkinHelper.performTickHaptic(view);
                    scheduleIdle();
                    onTapCallback.run();
                }
                return true;
            }
            boolean requireWake = peekTapPolicy != null && peekTapPolicy.shouldRequireWakeStepInPeek();
            if (idleTucked && requireWake) {
                FloatingBallSkinHelper.performTickHaptic(view);
                wakeFromIdleAnimated();
            } else {
                idleTucked = false;
                ballView.setTranslationX(baseLeftPx);
                ballView.setTranslationY(baseTopPx);
                ballView.setAlpha(ACTIVE_ALPHA);
                FloatingBallSkinHelper.performTickHaptic(view);
                scheduleIdle();
                onTapCallback.run();
            }
        } else {
            dragging = false;
            snapToEdge(parentView, liveDragOrbLeftPx, liveDragOrbTopPx, vx, true);
        }
        return true;
    }

    private float resolveRestAlpha() {
        if (isStealthHandleActive()) {
            return stealthAwake ? STEALTH_AWAKE_ALPHA : STEALTH_IDLE_ALPHA;
        }
        return idleTucked ? IDLE_ALPHA : ACTIVE_ALPHA;
    }

    private void snapToEdge(
            @NonNull View parentView, int releasedOrbLeftPx, int releasedOrbTopPx,
            float velocityX, boolean animate
    ) {
        dockedRight = Math.abs(velocityX) >= flingThresholdPx
                ? (velocityX > 0f)
                : ((releasedOrbLeftPx + ballSizePx * 0.5f) >= (parentView.getWidth() * 0.5f));
        applyModeVisualSkin(false);

        Rect safe = FloatingBallInsetHelper.computeSafeOrbBounds(
                parentView, ballSizePx, edgeMarginPx, isStealthHandleActive());
        int targetOrbLeft = dockedRight ? Math.max(safe.left, safe.right - ballSizePx) : safe.left;
        int minOrbTop = safe.top;
        int maxOrbTop = Math.max(minOrbTop, safe.bottom - ballSizePx);
        int clampedOrbTop = FloatingBallInsetHelper.evadeSideCutoutVertically(
                parentView, targetOrbLeft, Math.round(clamp(releasedOrbTopPx, minOrbTop, maxOrbTop)),
                minOrbTop, maxOrbTop, ballSizePx, edgeMarginPx);

        yFraction = clamp((clampedOrbTop - minOrbTop) / Math.max(1f, maxOrbTop - minOrbTop), 0.02f, 0.98f);
        hasSavedYFraction = true;
        prefs.edit().putBoolean(KEY_DOCKED_RIGHT, dockedRight).putFloat(KEY_Y_FRACTION, yFraction).apply();

        int targetBaseLeft = targetOrbLeft - hitPadHPx;
        int targetBaseTop = clampedOrbTop - hitPadVPx;
        cancelSnapAnimator();
        idleTucked = false;
        stealthAwake = isStealthHandleActive();
        baseLeftPx = targetBaseLeft;
        baseTopPx = targetBaseTop;
        ballView.setAlpha(isStealthHandleActive() ? STEALTH_AWAKE_ALPHA : ACTIVE_ALPHA);
        updateGestureExclusion();

        float releasedBaseLeft = releasedOrbLeftPx - hitPadHPx;
        float releasedBaseTop = releasedOrbTopPx - hitPadVPx;
        if (!animate || (Math.abs(releasedBaseLeft - targetBaseLeft) < 1f
                && Math.abs(releasedBaseTop - targetBaseTop) < 1f)) {
            ballView.setTranslationX(targetBaseLeft);
            ballView.setTranslationY(targetBaseTop);
            scheduleIdle();
            return;
        }
        snapAnimator = FloatingBallSkinHelper.startEdgeSnapAnimator(
                ballView, parentView.getWidth(), releasedBaseLeft, releasedBaseTop,
                targetBaseLeft, targetBaseTop, SNAP_INTERPOLATOR,
                () -> destroyed || dragging,
                () -> {
                    ballView.setTranslationX(baseLeftPx);
                    ballView.setTranslationY(baseTopPx);
                });
        scheduleIdle();
    }

    private void applyNormalizedPosition(int parentW, int parentH) {
        if (destroyed) {
            return;
        }
        View parentView = getParentView();
        if (parentView == null || parentW <= 0 || parentH <= 0) {
            return;
        }
        if (!hasSavedYFraction) {
            yFraction = (parentW > parentH) ? 0.78f : resolveDefaultYFraction(ballView.getContext());
        }
        applyModeVisualSkin(false);

        Rect safe = FloatingBallInsetHelper.computeSafeOrbBounds(
                parentView, ballSizePx, edgeMarginPx, isStealthHandleActive());
        int minOrbTop = safe.top;
        int maxOrbTop = Math.max(minOrbTop, safe.bottom - ballSizePx);
        int targetOrbTop = Math.round(minOrbTop + yFraction * (maxOrbTop - minOrbTop));
        int targetOrbLeft = dockedRight ? Math.max(safe.left, safe.right - ballSizePx) : safe.left;
        targetOrbTop = FloatingBallInsetHelper.evadeSideCutoutVertically(
                parentView, targetOrbLeft, targetOrbTop, minOrbTop, maxOrbTop, ballSizePx, edgeMarginPx);

        cancelSnapAnimator();
        baseLeftPx = targetOrbLeft - hitPadHPx;
        baseTopPx = targetOrbTop - hitPadVPx;
        ballView.setTranslationY(baseTopPx);
        ballView.setTranslationX(baseLeftPx + (idleTucked ? computeTuckOffsetPx(parentView) : 0f));
        initialPositionApplied = true;
        updateGestureExclusion();
        if (!idleTucked) {
            scheduleIdle();
        }
    }

    private float computeTuckOffsetPx(@Nullable View parentView) {
        if (isStealthHandleActive()) {
            return 0f;
        }
        if (parentView != null && FloatingBallInsetHelper.hasVisibleSystemBarOnDockedEdge(parentView, dockedRight)) {
            return 0f;
        }
        return (dockedRight ? 1f : -1f) * (ballSizePx * EDGE_TUCK_RATIO);
    }

    private void scheduleIdle() {
        handler.removeCallbacks(idleRunnable);
        if (shouldBeVisible()) {
            handler.postDelayed(idleRunnable, IDLE_DELAY_MS);
        }
    }

    private void enterIdleState() {
        if (!shouldBeVisible() || dragging) {
            return;
        }
        boolean stealth = isStealthHandleActive();
        stealthAwake = false;
        idleTucked = !stealth;
        FloatingBallSkinHelper.animateEnterIdle(
                ballView, stealth, baseLeftPx, computeTuckOffsetPx(getParentView()),
                stealth ? STEALTH_IDLE_ALPHA : IDLE_ALPHA, DECEL_INTERPOLATOR,
                this::updateGestureExclusion);
    }

    private void wakeFromIdleAnimated() {
        if (destroyed) {
            return;
        }
        idleTucked = false;
        FloatingBallSkinHelper.animateWakeFromIdle(
                ballView, baseLeftPx, ACTIVE_ALPHA, DECEL_INTERPOLATOR, () -> {
                    if (!destroyed) {
                        updateGestureExclusion();
                        scheduleIdle();
                    }
                });
    }

    private void clearSystemGestureExclusion() {
        if (!hasAppliedExclusionRect) {
            return;
        }
        hasAppliedExclusionRect = false;
        FloatingBallSkinHelper.clearExclusion(ballView, lastAppliedExclusionRect);
    }

    private void updateGestureExclusion() {
        if (destroyed) {
            return;
        }
        View parent = getParentView();
        if (parent == null || parent.getWidth() <= 0 || parent.getHeight() <= 0) {
            return;
        }
        if (!shouldBeVisible() || ballView.getVisibility() != View.VISIBLE) {
            clearSystemGestureExclusion();
            return;
        }
        hasAppliedExclusionRect = FloatingBallSkinHelper.applyEdgeGestureExclusion(
                ballView, parent, dockedRight, hitWidthPx, hitHeightPx, exclusionQuotaMaxPx,
                hasAppliedExclusionRect, lastAppliedExclusionRect, scratchExclusionRect);
    }

    private boolean shouldBeVisible() {
        return !destroyed && !suppressedByDrawer && !suppressedByPip
                && (userEnabled || isStealthHandleActive());
    }

    public boolean isUserEnabled() { return userEnabled; }

    public void setUserEnabled(boolean enabled) {
        this.userEnabled = enabled;
        syncVisibility(true);
    }

    public boolean toggleUserEnabled() {
        setUserEnabled(!userEnabled);
        return userEnabled;
    }

    public void refreshPolicyState() { syncVisibility(false); }

    public void setSuppressedByDrawer(boolean drawerOpen) {
        if (this.suppressedByDrawer != drawerOpen) {
            this.suppressedByDrawer = drawerOpen;
            syncVisibility(true);
        }
    }

    public void setSuppressedByPip(boolean inPip) {
        if (this.suppressedByPip == inPip) {
            return;
        }
        this.suppressedByPip = inPip;
        View parent = getParentView();
        if (inPip) {
            if (parent != null) {
                lastPipWidthPx = parent.getWidth();
                lastPipHeightPx = parent.getHeight();
            }
            awaitingPostPipExpand = false;
        } else if (parent != null && lastPipWidthPx > 0
                && parent.getWidth() <= lastPipWidthPx && parent.getHeight() <= lastPipHeightPx) {
            awaitingPostPipExpand = true;
        }
        syncVisibility(false);
    }

    public void onConfigurationChanged() {
        if (destroyed || suppressedByPip || awaitingPostPipExpand) {
            return;
        }
        View parent = getParentView();
        if (parent != null) {
            parent.post(() -> {
                if (!destroyed && parent.getWidth() > 0 && parent.getHeight() > 0) {
                    applyNormalizedPosition(parent.getWidth(), parent.getHeight());
                }
            });
        }
    }

    private void syncVisibility(boolean animate) {
        if (destroyed) {
            return;
        }
        handler.removeCallbacks(idleRunnable);
        ballView.animate().cancel();
        applyModeVisualSkin(false);

        if (shouldBeVisible()) {
            boolean stealth = isStealthHandleActive();
            float targetAlpha = stealth ? STEALTH_IDLE_ALPHA : ACTIVE_ALPHA;
            stealthAwake = false;
            idleTucked = false;

            View parent = getParentView();
            if (!awaitingPostPipExpand && parent != null && parent.getWidth() > 0 && parent.getHeight() > 0) {
                applyNormalizedPosition(parent.getWidth(), parent.getHeight());
            }
            boolean wasHidden = ballView.getVisibility() != View.VISIBLE || ballView.getAlpha() < 0.15f;
            ballView.setVisibility(View.VISIBLE);
            ballView.setTranslationX(baseLeftPx);
            ballView.setTranslationY(baseTopPx);
            updateGestureExclusion();
            FloatingBallSkinHelper.animateShowBall(
                    ballView, animate, wasHidden, stealth, targetAlpha, DECEL_INTERPOLATOR, this::scheduleIdle);
        } else {
            clearSystemGestureExclusion();
            FloatingBallSkinHelper.animateHideBall(ballView, animate, () -> {
                if (!shouldBeVisible()) {
                    ballView.setVisibility(View.GONE);
                    clearSystemGestureExclusion();
                }
            });
        }
    }

    private void cancelSnapAnimator() {
        if (snapAnimator != null) {
            snapAnimator.cancel();
            snapAnimator = null;
        }
    }

    private void recycleVelocityTracker() {
        if (velocityTracker != null) {
            velocityTracker.recycle();
            velocityTracker = null;
        }
    }

    @Nullable
    private View getParentView() {
        return (ballView.getParent() instanceof View) ? (View) ballView.getParent() : null;
    }

    @SuppressLint("ClickableViewAccessibility")
    public void destroy() {
        destroyed = true;
        handler.removeCallbacksAndMessages(null);
        cancelSnapAnimator();
        recycleVelocityTracker();
        ballView.animate().cancel();
        ballView.setOnTouchListener(null);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.KITKAT_WATCH) {
            ballView.setOnApplyWindowInsetsListener(null);
        }
        View parent = getParentView();
        if (parent != null) {
            parent.removeOnLayoutChangeListener(parentLayoutListener);
            clearSystemGestureExclusion();
        }
    }

    private static float resolveDefaultYFraction(@NonNull Context ctx) {
        return ctx.getResources().getConfiguration().orientation == Configuration.ORIENTATION_LANDSCAPE
                ? 0.78f
                : 0.34f;
    }

    private static float clamp(float val, float min, float max) {
        return Math.max(min, Math.min(max, val));
    }
}
