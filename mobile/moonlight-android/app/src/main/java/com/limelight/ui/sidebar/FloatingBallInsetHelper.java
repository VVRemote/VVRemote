package com.limelight.ui.sidebar;

import android.graphics.Insets;
import android.graphics.Rect;
import android.os.Build;
import android.view.DisplayCutout;
import android.view.View;
import android.view.WindowInsets;

import androidx.annotation.NonNull;

/**
 * Pure WindowInsets, DisplayCutout vertical evasion, and Android 10+ system-gesture exclusion
 * geometry helper for FloatingBallController.
 */
final class FloatingBallInsetHelper {

    private FloatingBallInsetHelper() {
    }

    static boolean hasVisibleSystemBarOnDockedEdge(@NonNull View parentView, boolean dockedRight) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.M) {
            return false;
        }
        WindowInsets wi = parentView.getRootWindowInsets();
        if (wi == null) {
            return false;
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            Insets bars = wi.getInsets(WindowInsets.Type.systemBars());
            return dockedRight ? (bars.right > 0) : (bars.left > 0);
        }
        return dockedRight
                ? (wi.getSystemWindowInsetRight() > 0)
                : (wi.getSystemWindowInsetLeft() > 0);
    }

    @NonNull
    static Rect computeSafeOrbBounds(
            @NonNull View parentView,
            int ballSizePx,
            int edgeMarginPx,
            boolean stealthMode
    ) {
        Rect out = new Rect();
        computeSafeOrbBounds(parentView, ballSizePx, edgeMarginPx, stealthMode, out);
        return out;
    }

    static void computeSafeOrbBounds(
            @NonNull View parentView,
            int ballSizePx,
            int edgeMarginPx,
            boolean stealthMode,
            @NonNull Rect outRect
    ) {
        int edgeGap = stealthMode ? 0 : edgeMarginPx;
        int leftInset = edgeGap;
        int rightInset = edgeGap;
        int topInset = PillSwitchView.dp(parentView.getContext(), 14);
        int bottomInset = PillSwitchView.dp(parentView.getContext(), 16);

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            WindowInsets wi = parentView.getRootWindowInsets();
            if (wi != null) {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                    Insets barsAndIme = wi.getInsets(
                            WindowInsets.Type.systemBars() | WindowInsets.Type.ime());
                    Insets cutout = wi.getInsetsIgnoringVisibility(WindowInsets.Type.displayCutout());
                    topInset = Math.max(topInset, Math.max(barsAndIme.top, cutout.top) + edgeMarginPx);
                    bottomInset = Math.max(bottomInset, Math.max(barsAndIme.bottom, cutout.bottom) + edgeMarginPx);
                    leftInset = Math.max(leftInset, barsAndIme.left + edgeGap);
                    rightInset = Math.max(rightInset, barsAndIme.right + edgeGap);
                } else {
                    leftInset = Math.max(leftInset, wi.getSystemWindowInsetLeft() + edgeGap);
                    rightInset = Math.max(rightInset, wi.getSystemWindowInsetRight() + edgeGap);
                    topInset = Math.max(topInset, wi.getSystemWindowInsetTop() + edgeMarginPx);
                    bottomInset = Math.max(bottomInset, wi.getSystemWindowInsetBottom() + edgeMarginPx);
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                        DisplayCutout cutout = wi.getDisplayCutout();
                        if (cutout != null) {
                            topInset = Math.max(topInset, cutout.getSafeInsetTop() + edgeMarginPx);
                            bottomInset = Math.max(bottomInset, cutout.getSafeInsetBottom() + edgeMarginPx);
                        }
                    }
                }
            }
        }
        int right = Math.max(leftInset + ballSizePx, parentView.getWidth() - rightInset);
        int bottom = Math.max(topInset + ballSizePx, parentView.getHeight() - bottomInset);
        outRect.set(leftInset, topInset, right, bottom);
    }

    /**
     * Evades side punch-hole/notch DisplayCutout rects vertically rather than pushing the docked
     * floating ball horizontally into the middle of the video stream.
     */
    static int evadeSideCutoutVertically(
            @NonNull View parentView,
            int orbLeft,
            int candidateOrbTop,
            int minOrbTop,
            int maxOrbTop,
            int ballSizePx,
            int edgeMarginPx
    ) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.P) {
            return candidateOrbTop;
        }
        WindowInsets wi = parentView.getRootWindowInsets();
        if (wi == null) {
            return candidateOrbTop;
        }
        DisplayCutout dc = wi.getDisplayCutout();
        if (dc == null) {
            return candidateOrbTop;
        }
        int orbRight = orbLeft + ballSizePx;
        int adjustedTop = candidateOrbTop;
        for (Rect r : dc.getBoundingRects()) {
            boolean overlapsX = (orbRight + edgeMarginPx) > r.left && (orbLeft - edgeMarginPx) < r.right;
            boolean overlapsY = (adjustedTop + ballSizePx + edgeMarginPx) > r.top
                    && (adjustedTop - edgeMarginPx) < r.bottom;
            if (!overlapsX || !overlapsY) {
                continue;
            }
            int aboveTop = r.top - edgeMarginPx - ballSizePx;
            int belowTop = r.bottom + edgeMarginPx;
            boolean canFitAbove = aboveTop >= minOrbTop;
            boolean canFitBelow = belowTop <= maxOrbTop;
            if (canFitAbove && canFitBelow) {
                adjustedTop = (Math.abs(adjustedTop - aboveTop) <= Math.abs(belowTop - adjustedTop))
                        ? aboveTop
                        : belowTop;
            } else if (canFitBelow) {
                adjustedTop = belowTop;
            } else if (canFitAbove) {
                adjustedTop = aboveTop;
            }
        }
        return Math.max(minOrbTop, Math.min(maxOrbTop, adjustedTop));
    }

    static void computeEdgeExclusionRect(
            @NonNull View parent,
            boolean dockedRight,
            int baseLeftPx,
            int baseTopPx,
            int hitWidthPx,
            int hitHeightPx,
            int maxVerticalQuotaPx,
            @NonNull Rect outRect
    ) {
        int zoneTop = Math.max(0, baseTopPx);
        int zoneBottom = Math.min(parent.getHeight(), baseTopPx + hitHeightPx);
        if (zoneBottom - zoneTop > maxVerticalQuotaPx) {
            zoneBottom = zoneTop + maxVerticalQuotaPx;
        }
        int zoneLeft;
        int zoneRight;
        if (dockedRight) {
            zoneRight = parent.getWidth();
            zoneLeft = Math.max(0, Math.min(baseLeftPx, zoneRight - hitWidthPx));
        } else {
            zoneLeft = 0;
            zoneRight = Math.min(parent.getWidth(), Math.max(baseLeftPx + hitWidthPx, hitWidthPx));
        }
        outRect.set(zoneLeft, zoneTop, zoneRight, zoneBottom);
    }
}
