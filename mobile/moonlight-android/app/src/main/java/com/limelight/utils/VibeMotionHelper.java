package com.limelight.utils;

import android.app.Activity;
import android.content.Intent;
import android.transition.AutoTransition;
import android.transition.TransitionManager;
import android.view.HapticFeedbackConstants;
import android.view.View;
import android.view.ViewGroup;
import android.view.ViewParent;
import android.view.animation.Interpolator;
import android.view.animation.OvershootInterpolator;
import android.view.animation.PathInterpolator;
import android.widget.ImageView;

import androidx.activity.ComponentActivity;
import androidx.activity.OnBackPressedCallback;
import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.PcView;
import com.limelight.R;

/**
 * Shared 120Hz RenderNode UI motion helper for bottom navigation menu switching,
 * menu icon spring micro-interactions, collapsible card sections, and inline drawer expansions.
 */
public final class VibeMotionHelper {

    private static final Interpolator EMPHASIZED_DECEL = new PathInterpolator(0.2f, 0f, 0f, 1f);
    private static final Interpolator ICON_SPRING = new OvershootInterpolator(2.0f);

    private VibeMotionHelper() {
    }

    public static void tick(@Nullable View view) {
        if (view != null) {
            view.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK);
        }
    }

    public static void bounceMenuIcon(@Nullable View containerOrIcon) {
        if (containerOrIcon == null) {
            return;
        }
        tick(containerOrIcon);
        View target = findFirstImageChild(containerOrIcon);
        if (target == null) {
            target = containerOrIcon;
        }
        target.animate().cancel();
        target.setScaleX(0.84f);
        target.setScaleY(0.84f);
        target.animate()
                .scaleX(1f)
                .scaleY(1f)
                .setDuration(220L)
                .setInterpolator(ICON_SPRING)
                .start();
    }

    @SuppressWarnings("deprecation")
    public static void switchTopLevelTab(
            @NonNull Activity current,
            @Nullable View clickedTab,
            @NonNull Class<? extends Activity> targetActivity
    ) {
        if (current.getClass() == targetActivity) {
            bounceMenuIcon(clickedTab);
            return;
        }
        tick(clickedTab);
        Intent intent = new Intent(current, targetActivity);
        if (targetActivity == PcView.class) {
            intent.addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP | Intent.FLAG_ACTIVITY_SINGLE_TOP);
            current.startActivity(intent);
            current.finish();
        } else if (current instanceof PcView) {
            intent.addFlags(Intent.FLAG_ACTIVITY_REORDER_TO_FRONT);
            current.startActivity(intent);
        } else {
            current.startActivity(intent);
            current.finish();
        }
        current.overridePendingTransition(R.anim.vibe_tab_fade_in, R.anim.vibe_tab_fade_out);
    }

    @SuppressWarnings("deprecation")
    public static void applyTabFinishTransition(@NonNull Activity activity) {
        activity.overridePendingTransition(R.anim.vibe_tab_fade_in, R.anim.vibe_tab_fade_out);
    }

    public static void bindTabBack(@NonNull ComponentActivity activity) {
        activity.getOnBackPressedDispatcher().addCallback(activity, new OnBackPressedCallback(true) {
            @Override public void handleOnBackPressed() {
                activity.finish();
                applyTabFinishTransition(activity);
            }
        });
    }

    public static void animateTabArrival(
            @NonNull Activity activity,
            int activeTabViewId,
            @Nullable View contentView
    ) {
        View activeTab = activity.findViewById(activeTabViewId);
        if (activeTab != null) {
            View icon = findFirstImageChild(activeTab);
            if (icon != null) {
                icon.animate().cancel();
                icon.setScaleX(0.85f);
                icon.setScaleY(0.85f);
                icon.animate()
                        .scaleX(1f)
                        .scaleY(1f)
                        .setDuration(220L)
                        .setInterpolator(ICON_SPRING)
                        .start();
            }
        }
        if (contentView != null) {
            contentView.animate().cancel();
            contentView.setAlpha(0.32f);
            contentView.setTranslationY(UiHelper.dpToPx(activity, 5f));
            contentView.animate()
                    .alpha(1f)
                    .translationY(0f)
                    .setDuration(185L)
                    .setInterpolator(EMPHASIZED_DECEL)
                    .start();
        }
    }

    public static void prepareCollapsibleChevron(
            @Nullable ImageView chevron,
            boolean initiallyExpanded
    ) {
        if (chevron == null) {
            return;
        }
        chevron.setImageResource(R.drawable.ic_vibe_chevron_down);
        chevron.setRotation(initiallyExpanded ? 180f : 0f);
    }

    public static boolean toggleCollapsibleSection(
            @Nullable View header,
            @NonNull View body,
            @Nullable ImageView chevron
    ) {
        tick(header);
        boolean nextVisible = body.getVisibility() != View.VISIBLE;
        ViewGroup transitionRoot = resolveTransitionRoot(body);
        if (transitionRoot != null) {
            AutoTransition transition = new AutoTransition();
            transition.setDuration(175L);
            transition.setInterpolator(EMPHASIZED_DECEL);
            TransitionManager.beginDelayedTransition(transitionRoot, transition);
        }
        body.setVisibility(nextVisible ? View.VISIBLE : View.GONE);
        if (nextVisible) {
            body.setAlpha(0.35f);
            body.setTranslationY(-UiHelper.dpToPx(body.getContext(), 4f));
            body.animate()
                    .alpha(1f)
                    .translationY(0f)
                    .setDuration(175L)
                    .setInterpolator(EMPHASIZED_DECEL)
                    .start();
        }
        if (chevron != null) {
            chevron.animate().cancel();
            chevron.animate()
                    .rotation(nextVisible ? 180f : 0f)
                    .setDuration(195L)
                    .setInterpolator(EMPHASIZED_DECEL)
                    .start();
        }
        return nextVisible;
    }

    public static void toggleInlineExpand(
            @Nullable ViewGroup rootContainer,
            @NonNull View targetView,
            boolean expand
    ) {
        if (rootContainer != null) {
            AutoTransition transition = new AutoTransition();
            transition.setDuration(165L);
            transition.setInterpolator(EMPHASIZED_DECEL);
            TransitionManager.beginDelayedTransition(rootContainer, transition);
        }
        targetView.setVisibility(expand ? View.VISIBLE : View.GONE);
        if (expand) {
            targetView.setAlpha(0.3f);
            targetView.setTranslationY(-UiHelper.dpToPx(targetView.getContext(), 4f));
            targetView.animate()
                    .alpha(1f)
                    .translationY(0f)
                    .setDuration(165L)
                    .setInterpolator(EMPHASIZED_DECEL)
                    .start();
        }
    }

    public static void animateSegmentSwitch(
            @NonNull View activeIndicator,
            @NonNull View incomingBody
    ) {
        activeIndicator.animate().cancel();
        activeIndicator.setScaleX(0.35f);
        activeIndicator.animate()
                .scaleX(1f)
                .setDuration(190L)
                .setInterpolator(ICON_SPRING)
                .start();

        incomingBody.animate().cancel();
        incomingBody.setAlpha(0.35f);
        incomingBody.setTranslationY(UiHelper.dpToPx(incomingBody.getContext(), 4f));
        incomingBody.animate()
                .alpha(1f)
                .translationY(0f)
                .setDuration(155L)
                .setInterpolator(EMPHASIZED_DECEL)
                .start();
    }

    @Nullable
    private static View findFirstImageChild(@NonNull View root) {
        if (root instanceof ImageView) {
            return root;
        }
        if (root instanceof ViewGroup) {
            ViewGroup vg = (ViewGroup) root;
            for (int i = 0; i < vg.getChildCount(); i++) {
                View child = vg.getChildAt(i);
                if (child instanceof ImageView) {
                    return child;
                }
            }
        }
        return null;
    }

    @Nullable
    private static ViewGroup resolveTransitionRoot(@NonNull View body) {
        ViewParent parent = body.getParent();
        if (parent instanceof ViewGroup) {
            ViewParent grandParent = parent.getParent();
            if (grandParent instanceof ViewGroup) {
                return (ViewGroup) grandParent;
            }
            return (ViewGroup) parent;
        }
        return null;
    }
}
