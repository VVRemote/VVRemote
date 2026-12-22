package com.limelight.ui.sidebar;

import com.limelight.utils.AppAppearance;

import android.app.Activity;
import android.content.Context;
import android.content.pm.ActivityInfo;
import android.content.res.Configuration;
import android.graphics.Typeface;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.util.DisplayMetrics;
import android.view.Gravity;
import android.view.LayoutInflater;
import android.view.View;
import android.view.ViewGroup;
import android.view.animation.AccelerateInterpolator;
import android.view.animation.DecelerateInterpolator;
import android.view.animation.Interpolator;
import android.view.animation.PathInterpolator;
import android.widget.FrameLayout;
import android.widget.ImageButton;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;
import androidx.core.content.ContextCompat;

import com.limelight.Game;
import com.limelight.R;
import com.limelight.binding.input.GameInputDevice;
import com.limelight.binding.input.KeyboardTranslator;
import com.limelight.utils.ExternalDisplayControlActivity;
import com.limelight.utils.VibeMotionHelper;

/**
 * In-stream slide-out Quick Sidebar Drawer hosting controls, shortcuts, live VSP/1 v1.2 settings
 * (including 1-tap Host Privacy Curtain), and EasyTier/LAN route &amp; RTT badges via
 * {@link SidebarVspControlsHelper}.
 */
public final class QuickSidebarDrawer {
    private static final int TAB_CONTROLS = 0;
    private static final int TAB_NETWORK = 1, TAB_SHORTCUTS = 2;
    private static final long ROUTE_POLL_INTERVAL_MS = 2000L;

    private static final Interpolator SCRIM_INTERPOLATOR = new DecelerateInterpolator();
    private static final Interpolator ENTER_INTERPOLATOR =
            Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP
                    ? new PathInterpolator(0.2f, 0f, 0f, 1f)
                    : new DecelerateInterpolator();
    private static final Interpolator EXIT_INTERPOLATOR =
            Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP
                    ? new PathInterpolator(0.4f, 0f, 1f, 1f)
                    : new AccelerateInterpolator();

    private final Game game;
    private final Context hostContext;
    private Context themeContext;
    private final Handler mainHandler = new Handler(Looper.getMainLooper());
    private final SidebarVspControlsHelper.RouteBadgeState routeBadgeState =
            new SidebarVspControlsHelper.RouteBadgeState();

    private SidebarOverlayRootView overlayRoot;
    private View scrimView;
    private LinearLayout drawerSheet;
    private LinearLayout mainColumn;
    private View headerBar;
    private ScrollView contentScroll;
    private FrameLayout pageContainer;
    private ScrollView outerRailScroll;
    private View outerRail;

    private TextView routeBadgeView;
    private View railBtnNetwork;
    private ImageView railIconNetwork;
    private TextView railTextNetwork;
    private SidebarNetworkPanel networkPanel;
    private View railBtnControls;
    private ImageView railIconControls;
    private TextView railTextControls;
    private View railBtnShortcuts;
    private ImageView railIconShortcuts;
    private TextView railTextShortcuts;

    private boolean open = false;
    private boolean closing = false;
    private boolean notifiedHostOpen = false;
    private boolean dockedRight = true;
    private int sheetWidthPx = 0;
    private int panelWidthPx = 0;
    private int baseRailWidthPx = 0;
    private int activeRailTab = TAB_CONTROLS;
    private int activeInputSegment = SidebarControlsPanel.SEG_SCREEN_TOUCH;
    private int openGeneration = 0;

    private int lastSafeLeft = -1;
    private int lastSafeTop = -1;
    private int lastSafeRight = -1;
    private int lastSafeBottom = -1;

    private Runnable pendingAfterClosed;
    private GameInputDevice currentDevice;
    private SidebarControlsPanel controlsPanel;
    private SidebarShortcutsPanel shortcutsPanel;

    private final Runnable periodicRouteRefresh = new Runnable() {
        @Override
        public void run() {
            if (isOpen()) {
                refreshRouteBadgeAsync();
                mainHandler.postDelayed(this, ROUTE_POLL_INTERVAL_MS);
            }
        }
    };

    public QuickSidebarDrawer(@NonNull Game game, @NonNull Context hostContext) {
        this.game = game;
        this.hostContext = hostContext;
        this.themeContext = SidebarVspControlsHelper.buildThemedDrawerContext(hostContext);
    }

    public boolean isOpen() { return open && !closing; }
    public boolean isBlockingStreamInput() { return open && !closing; }

    public void refreshStateIfOpen() {
        if (isOpen()) refreshRouteBadgeAsync();
        if (open && !closing && controlsPanel != null) {
            controlsPanel.syncState(true);
        }
    }

    private static boolean isActivityDead(@NonNull Activity activity) {
        return activity.isFinishing()
                || (Build.VERSION.SDK_INT >= Build.VERSION_CODES.JELLY_BEAN_MR1 && activity.isDestroyed());
    }

    public void show(@Nullable GameInputDevice device) {
        if (isActivityDead(game)) {
            return;
        }
        ViewGroup hostRoot = resolveHostContentRoot();
        if (hostRoot == null) {
            return;
        }
        boolean targetDockedRight = (hostContext != game) || game.isFloatingBallDockedRight();
        this.currentDevice = (device != null) ? device : game.getPrimaryGamepadDevice();
        this.openGeneration++;
        this.pendingAfterClosed = null;
        this.activeInputSegment = (game.getPrefConfig() == null || !game.getPrefConfig().showVirtualMouse)
                ? SidebarControlsPanel.SEG_SCREEN_TOUCH
                : SidebarControlsPanel.SEG_MOUSE_POINTER;

        if (overlayRoot != null && overlayRoot.getParent() == hostRoot && this.dockedRight == targetDockedRight) {
            closing = false;
            open = true;
            overlayRoot.setClickable(true);
            scrimView.setClickable(true);
            drawerSheet.setClickable(true);
            scrimView.animate().cancel();
            drawerSheet.animate().cancel();
            notifyHostVisibility(true);
            refreshPagesForShow();
            requestInitialDrawerFocus();
            animateIn();
            scheduleRoutePolling();
            return;
        }

        this.themeContext = SidebarVspControlsHelper.buildThemedDrawerContext(hostContext);
        this.dockedRight = targetDockedRight;
        detachOverlayImmediate();
        inflateOverlayHierarchy(hostRoot);
        drawerSheet.setTranslationX(dockedRight ? sheetWidthPx : -sheetWidthPx);
        hostRoot.addView(overlayRoot, new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.KITKAT_WATCH) {
            overlayRoot.requestApplyInsets();
        }

        open = true;
        closing = false;
        notifyHostVisibility(true);
        ensureActivePageAttached();
        requestInitialDrawerFocus();
        animateIn();
        scheduleRoutePolling();
    }

    private void requestInitialDrawerFocus() {
        View preferred = (activeRailTab == TAB_SHORTCUTS && railBtnShortcuts != null)
                ? railBtnShortcuts
                : activeRailTab == TAB_NETWORK ? railBtnNetwork : railBtnControls;
        if ((preferred == null || !preferred.requestFocus()) && overlayRoot != null) {
            overlayRoot.requestFocus();
        }
    }

    public void hide(boolean animate) { hide(animate, null); }

    public void hide(boolean animate, @Nullable final Runnable afterClosed) {
        if (afterClosed != null) {
            pendingAfterClosed = afterClosed;
        }
        if (!open || overlayRoot == null) {
            consumePendingAfterClosed();
            return;
        }
        mainHandler.removeCallbacks(periodicRouteRefresh);
        if (controlsPanel != null) {
            activeInputSegment = controlsPanel.getActiveInputSegment();
        }
        if (!animate) {
            openGeneration++;
            if (scrimView != null) scrimView.animate().cancel();
            if (drawerSheet != null) drawerSheet.animate().cancel();
            closing = false;
            open = false;
            detachOverlayImmediate();
            notifyHostVisibility(false);
            consumePendingAfterClosed();
            return;
        }
        if (closing) {
            consumePendingAfterClosed();
            return;
        }
        closing = true;
        final int gen = ++openGeneration;

        overlayRoot.setClickable(false);
        scrimView.setClickable(false);
        drawerSheet.setClickable(false);
        notifyHostVisibility(false);
        consumePendingAfterClosed();

        float span = Math.max(sheetWidthPx, drawerSheet.getWidth());
        float endTx = dockedRight ? span : -span;

        scrimView.animate().cancel();
        drawerSheet.animate().cancel();
        scrimView.animate().alpha(0f).setDuration(170L).start();
        drawerSheet.animate()
                .alpha(0.65f)
                .translationX(endTx)
                .setDuration(180L)
                .setInterpolator(EXIT_INTERPOLATOR)
                .withLayer()
                .withEndAction(() -> {
                    if (gen != openGeneration) return;
                    closing = false;
                    open = false;
                    detachOverlayImmediate();
                })
                .start();
    }

    public void onConfigurationChanged() {
        if (!open || closing) return;
        if (controlsPanel != null) {
            activeInputSegment = controlsPanel.getActiveInputSegment();
        }
        final ViewGroup hostRoot = resolveHostContentRoot();
        if (hostRoot == null) return;
        hostRoot.post(() -> {
            if (!open || closing || isActivityDead(game)) return;
            ViewGroup refreshedRoot = resolveHostContentRoot();
            if (refreshedRoot == null) return;
            this.themeContext = SidebarVspControlsHelper.buildThemedDrawerContext(hostContext);
            this.dockedRight = (hostContext != game) || game.isFloatingBallDockedRight();
            detachOverlayImmediate();
            inflateOverlayHierarchy(refreshedRoot);
            refreshedRoot.addView(overlayRoot, new FrameLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.KITKAT_WATCH) {
                overlayRoot.requestApplyInsets();
            }
            ensureActivePageAttached();
            scrimView.setAlpha(1f);
            drawerSheet.setTranslationX(0f);
            requestInitialDrawerFocus();
        });
    }

    public void destroy() {
        openGeneration++;
        mainHandler.removeCallbacksAndMessages(null);
        pendingAfterClosed = null;
        closing = false;
        open = false;
        detachOverlayImmediate();
        notifiedHostOpen = false;
    }

    private void notifyHostVisibility(boolean nowOpen) {
        if (this.notifiedHostOpen == nowOpen) {
            return;
        }
        this.notifiedHostOpen = nowOpen;
        game.onSidebarVisibilityChanged(nowOpen);
        if (hostContext instanceof ExternalDisplayControlActivity) {
            ExternalDisplayControlActivity ext = (ExternalDisplayControlActivity) hostContext;
            if (nowOpen) {
                ext.onSidebarOpened();
            } else {
                ext.restoreControllerFocus();
            }
        }
    }

    private void consumePendingAfterClosed() {
        Runnable action = pendingAfterClosed;
        pendingAfterClosed = null;
        if (action != null) {
            action.run();
        }
    }

    private void scheduleRoutePolling() {
        mainHandler.removeCallbacks(periodicRouteRefresh);
        mainHandler.postDelayed(periodicRouteRefresh, ROUTE_POLL_INTERVAL_MS);
    }

    private void animateIn() {
        float currentDist = Math.abs(drawerSheet.getTranslationX());
        float ratio = sheetWidthPx > 0 ? Math.min(1f, currentDist / sheetWidthPx) : 1f;
        long dur = Math.max(110L, Math.round(230L * ratio));

        if (ratio > 0.7f) {
            drawerSheet.setAlpha(0.65f);
        }
        scrimView.animate()
                .alpha(1f)
                .setDuration(Math.max(100L, Math.round(190L * ratio)))
                .setInterpolator(SCRIM_INTERPOLATOR)
                .start();
        drawerSheet.animate()
                .alpha(1f)
                .translationX(0f)
                .setDuration(dur)
                .setInterpolator(ENTER_INTERPOLATOR)
                .withLayer()
                .start();
    }

    private void inflateOverlayHierarchy(@NonNull ViewGroup hostRoot) {
        final Context ctx = themeContext;
        routeBadgeState.reset();
        lastSafeLeft = -1;
        lastSafeTop = -1;
        lastSafeRight = -1;
        lastSafeBottom = -1;

        overlayRoot = (SidebarOverlayRootView) LayoutInflater.from(ctx)
                .inflate(R.layout.sidebar_drawer_overlay, hostRoot, false);
        overlayRoot.setGameContext(game);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP) {
            float z = PillSwitchView.dp(ctx, 48);
            overlayRoot.setElevation(z);
            overlayRoot.setTranslationZ(z);
        }
        overlayRoot.setCallback(new SidebarOverlayRootView.Callback() {
            @Override
            public void onDismissRequested() {
                if (controlsPanel != null && controlsPanel.collapseExitConfirmIfExpanded()) {
                    return;
                }
                hide(true);
            }

            @Override
            public void onUserInteraction() {
                if (hostContext instanceof ExternalDisplayControlActivity) {
                    ((ExternalDisplayControlActivity) hostContext).onSidebarUserInteraction();
                }
            }
        });

        scrimView = overlayRoot.findViewById(R.id.sidebarScrim);
        drawerSheet = overlayRoot.findViewById(R.id.sidebarSheet);
        mainColumn = overlayRoot.findViewById(R.id.sidebarMainColumn);
        headerBar = overlayRoot.findViewById(R.id.sidebarHeaderBar);
        contentScroll = overlayRoot.findViewById(R.id.sidebarContentScroll);
        pageContainer = overlayRoot.findViewById(R.id.sidebarPageContainer);
        outerRailScroll = overlayRoot.findViewById(R.id.sidebarOuterRailScroll);
        outerRail = overlayRoot.findViewById(R.id.sidebarOuterRail);
        routeBadgeView = overlayRoot.findViewById(R.id.sidebarRouteBadge);

        applyDockMirroring();

        TextView hostTitle = overlayRoot.findViewById(R.id.sidebarHostTitle);
        hostTitle.setText(game.getStreamDisplayTitle());

        railBtnControls = overlayRoot.findViewById(R.id.railBtnControls);
        railIconControls = overlayRoot.findViewById(R.id.railIconControls);
        railTextControls = overlayRoot.findViewById(R.id.railTextControls);
        railBtnNetwork = overlayRoot.findViewById(R.id.railBtnNetwork);
        railIconNetwork = overlayRoot.findViewById(R.id.railIconNetwork);
        railTextNetwork = overlayRoot.findViewById(R.id.railTextNetwork);
        railBtnNetwork.setOnClickListener(v -> {
            VibeMotionHelper.bounceMenuIcon(v);
            switchRailTab(TAB_NETWORK);
        });
        railBtnShortcuts = overlayRoot.findViewById(R.id.railBtnShortcuts);
        railIconShortcuts = overlayRoot.findViewById(R.id.railIconShortcuts);
        railTextShortcuts = overlayRoot.findViewById(R.id.railTextShortcuts);

        scrimView.setOnClickListener(v -> hide(true));
        railBtnControls.setOnClickListener(v -> {
            VibeMotionHelper.bounceMenuIcon(v);
            switchRailTab(TAB_CONTROLS);
        });
        railBtnShortcuts.setOnClickListener(v -> {
            VibeMotionHelper.bounceMenuIcon(v);
            switchRailTab(TAB_SHORTCUTS);
        });
        View btnKeyboard = overlayRoot.findViewById(R.id.railBtnKeyboard);
        View btnDesktop = overlayRoot.findViewById(R.id.railBtnDesktop);
        View btnWindows = overlayRoot.findViewById(R.id.railBtnWindows);
        int railSecondaryTint = ContextCompat.getColor(ctx, R.color.sidebar_text_secondary);
        SidebarVspControlsHelper.tintFirstChildImage(btnKeyboard, railSecondaryTint);
        SidebarVspControlsHelper.tintFirstChildImage(btnDesktop, railSecondaryTint);
        SidebarVspControlsHelper.tintFirstChildImage(btnWindows, railSecondaryTint);

        btnKeyboard.setOnClickListener(v -> {
            tickHaptic(v);
            hide(true, game::requestStreamFocusAndShowKeyboard);
        });
        btnDesktop.setOnClickListener(v -> {
            tickHaptic(v);
            hide(true, () -> game.sendKeys(new short[]{KeyboardTranslator.VK_LWIN, KeyboardTranslator.VK_D}));
        });
        btnWindows.setOnClickListener(v -> {
            tickHaptic(v);
            hide(true, () -> game.sendKeys(new short[]{KeyboardTranslator.VK_LWIN, KeyboardTranslator.VK_TAB}));
        });

        View themeBtn = overlayRoot.findViewById(R.id.railBtnThemeToggle);
        AppAppearance.updateButton(themeBtn);
        if (themeBtn instanceof ImageButton) {
            ((ImageButton) themeBtn).setColorFilter(railSecondaryTint);
        }
        if (themeBtn != null) {
            themeBtn.setOnClickListener(v -> {
                tickHaptic(v);
                AppAppearance.showPicker(v, this::refreshDrawerTheme);
            });
        }

        computeResponsiveWidths(ctx, hostRoot);
        attachWindowInsetsAdaptation(ctx);
        updateRailSelectionVisuals();
    }

    private void applyDockMirroring() {
        FrameLayout.LayoutParams lp = (FrameLayout.LayoutParams) drawerSheet.getLayoutParams();
        lp.gravity = dockedRight ? Gravity.RIGHT : Gravity.LEFT;
        drawerSheet.setLayoutParams(lp);

        drawerSheet.removeAllViews();
        if (dockedRight) {
            drawerSheet.addView(mainColumn);
            drawerSheet.addView(outerRailScroll);
        } else {
            drawerSheet.addView(outerRailScroll);
            drawerSheet.addView(mainColumn);
        }
    }

    /** Delegates to {@link FloatingBallSkinHelper#performTickHaptic(View)} (SSOT sidebar haptic helper). */
    static void tickHaptic(@NonNull View v) {
        FloatingBallSkinHelper.performTickHaptic(v);
    }

    private void computeResponsiveWidths(@NonNull Context ctx, @NonNull ViewGroup hostRoot) {
        DisplayMetrics dm = ctx.getResources().getDisplayMetrics();
        Configuration cfg = ctx.getResources().getConfiguration();
        int cfgWidthPx = cfg.screenWidthDp > 0 ? PillSwitchView.dp(ctx, cfg.screenWidthDp) : dm.widthPixels;
        int availW = hostRoot.getWidth() > 0 ? hostRoot.getWidth() : cfgWidthPx;

        baseRailWidthPx = PillSwitchView.dp(ctx, 64);
        int maxPanelW = PillSwitchView.dp(ctx, 314);
        int maxSheetBudget = Math.round(availW * 0.86f);
        panelWidthPx = Math.max(PillSwitchView.dp(ctx, 200),
                Math.min(maxPanelW, maxSheetBudget - baseRailWidthPx));
        sheetWidthPx = panelWidthPx + baseRailWidthPx;

        ViewGroup.LayoutParams mainLp = mainColumn.getLayoutParams();
        mainLp.width = panelWidthPx;
        mainColumn.setLayoutParams(mainLp);

        ViewGroup.LayoutParams sheetLp = drawerSheet.getLayoutParams();
        sheetLp.width = sheetWidthPx;
        drawerSheet.setLayoutParams(sheetLp);
    }

    private void attachWindowInsetsAdaptation(@NonNull final Context ctx) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.M) return;
        final int baseHeaderTop = PillSwitchView.dp(ctx, 10);
        final int baseHeaderH = PillSwitchView.dp(ctx, 14);
        final int baseHeaderBottom = PillSwitchView.dp(ctx, 6);
        final int baseScrollH = PillSwitchView.dp(ctx, 14);
        final int baseScrollTop = PillSwitchView.dp(ctx, 4);
        final int baseScrollBottom = PillSwitchView.dp(ctx, 18);
        final int baseRailPadH = PillSwitchView.dp(ctx, 4);
        final int baseRailPadV = PillSwitchView.dp(ctx, 12);

        overlayRoot.setOnApplyWindowInsetsListener((v, wi) -> {
            if (wi == null || drawerSheet == null) return wi;
            int[] safe = SidebarVspControlsHelper.extractSafeSystemAndCutoutInsets(wi);
            int leftSafe = safe[0];
            int topSafe = safe[1];
            int rightSafe = safe[2];
            int bottomSafe = safe[3];
            if (leftSafe == lastSafeLeft && topSafe == lastSafeTop
                    && rightSafe == lastSafeRight && bottomSafe == lastSafeBottom) {
                return wi;
            }
            lastSafeLeft = leftSafe;
            lastSafeTop = topSafe;
            lastSafeRight = rightSafe;
            lastSafeBottom = bottomSafe;

            int edgeSafe = dockedRight ? rightSafe : leftSafe;
            headerBar.setPadding(baseHeaderH, baseHeaderTop + topSafe, baseHeaderH, baseHeaderBottom);
            contentScroll.setPadding(baseScrollH, baseScrollTop, baseScrollH, baseScrollBottom + bottomSafe);
            if (dockedRight) {
                outerRail.setPadding(baseRailPadH, baseRailPadV + topSafe, baseRailPadH + edgeSafe, baseRailPadV + bottomSafe);
            } else {
                outerRail.setPadding(baseRailPadH + edgeSafe, baseRailPadV + topSafe, baseRailPadH, baseRailPadV + bottomSafe);
            }

            int desiredRailW = baseRailWidthPx + edgeSafe;
            ViewGroup.LayoutParams railLp = outerRailScroll.getLayoutParams();
            if (railLp.width != desiredRailW) {
                railLp.width = desiredRailW;
                outerRailScroll.setLayoutParams(railLp);
            }

            sheetWidthPx = panelWidthPx + desiredRailW;
            ViewGroup.LayoutParams sheetLp = drawerSheet.getLayoutParams();
            if (sheetLp.width != sheetWidthPx) {
                sheetLp.width = sheetWidthPx;
                drawerSheet.setLayoutParams(sheetLp);
            }
            return wi;
        });
    }

    private void switchRailTab(int tab) {
        if (this.activeRailTab == tab) return;
        if (controlsPanel != null) {
            activeInputSegment = controlsPanel.getActiveInputSegment();
        }
        this.activeRailTab = tab;
        updateRailSelectionVisuals();
        if (pageContainer != null) {
            pageContainer.animate().cancel();
            pageContainer.setAlpha(0.35f);
            pageContainer.setTranslationY(PillSwitchView.dp(themeContext, 5));
            ensureActivePageAttached();
            pageContainer.animate()
                    .alpha(1f)
                    .translationY(0f)
                    .setDuration(140L)
                    .setInterpolator(SCRIM_INTERPOLATOR)
                    .start();
        }
    }

    private void updateRailSelectionVisuals() {
        boolean ctrlActive = (activeRailTab == TAB_CONTROLS);
        styleRailTab(themeContext, railBtnControls, railIconControls, railTextControls, ctrlActive);
        styleRailTab(themeContext, railBtnNetwork, railIconNetwork, railTextNetwork, activeRailTab == TAB_NETWORK);
        styleRailTab(themeContext, railBtnShortcuts, railIconShortcuts, railTextShortcuts, activeRailTab == TAB_SHORTCUTS);
    }

    private static void styleRailTab(
            @NonNull Context ctx, View btn, ImageView icon, TextView tv, boolean active) {
        if (btn == null) return;
        btn.setSelected(active);
        int fg = ContextCompat.getColor(ctx,
                active ? R.color.sidebar_accent_blue : R.color.sidebar_text_secondary);
        icon.setAlpha(1f);
        icon.setColorFilter(fg);
        tv.setTextColor(fg);
        tv.setTypeface(active ? Typeface.DEFAULT_BOLD : Typeface.DEFAULT);
    }

    private void refreshPagesForShow() {
        if (controlsPanel != null && activeRailTab != TAB_CONTROLS) {
            controlsPanel.resetTransientUi(activeInputSegment);
        }
        if (shortcutsPanel != null && activeRailTab != TAB_SHORTCUTS) {
            shortcutsPanel.refreshDynamicDeviceOptions(currentDevice);
        }
        ensureActivePageAttached(true);
    }

    private void ensureActivePageAttached() { ensureActivePageAttached(false); }

    private void ensureActivePageAttached(boolean resetControlsTransient) {
        if (pageContainer == null) return;
        pageContainer.removeAllViews();
        if (contentScroll != null) {
            contentScroll.scrollTo(0, 0);
        }
        if (activeRailTab == TAB_NETWORK) {
            if (networkPanel == null) networkPanel = new SidebarNetworkPanel(themeContext, game,
                    pageContainer, this::refreshRouteBadgeAsync);
            pageContainer.addView(networkPanel.root);
        } else if (activeRailTab == TAB_SHORTCUTS) {
            if (shortcutsPanel == null) {
                shortcutsPanel = new SidebarShortcutsPanel(themeContext, game, pageContainer, currentDevice,
                        (closeAfter, action) -> {
                            if (closeAfter) {
                                hide(true, action);
                            } else {
                                action.run();
                            }
                        });
            } else {
                shortcutsPanel.refreshDynamicDeviceOptions(currentDevice);
            }
            pageContainer.addView(shortcutsPanel.getView());
        } else {
            if (controlsPanel == null) {
                controlsPanel = new SidebarControlsPanel(themeContext, game, pageContainer, activeInputSegment,
                        new SidebarControlsPanel.HostCallbacks() {
                            @Override
                            public void closeAndRun(boolean animate, @NonNull Runnable action) {
                                hide(animate, action);
                            }

                            @Override
                            public void closeDrawer(boolean animate) {
                                hide(animate);
                            }

                            @Override
                            public void onRouteRefreshRequested() {
                                refreshRouteBadgeAsync();
                            }

                            @Override
                            public void onRotateRequested() {
                                if (hostContext == game) {
                                    game.rotateScreen();
                                } else if (hostContext instanceof Activity) {
                                    Activity act = (Activity) hostContext;
                                    int cur = act.getResources().getConfiguration().orientation;
                                    act.setRequestedOrientation(cur == Configuration.ORIENTATION_LANDSCAPE
                                            ? ActivityInfo.SCREEN_ORIENTATION_USER_PORTRAIT
                                            : ActivityInfo.SCREEN_ORIENTATION_USER_LANDSCAPE);
                                }
                            }
                        });
            } else if (resetControlsTransient) {
                controlsPanel.resetTransientUi(activeInputSegment);
            } else {
                controlsPanel.syncState(false);
            }
            pageContainer.addView(controlsPanel.getView());
        }
        refreshRouteBadgeAsync();
    }

    private void refreshRouteBadgeAsync() {
        if (activeRailTab == TAB_NETWORK && networkPanel != null) networkPanel.refresh(false);
        final int gen = openGeneration;
        SidebarVspControlsHelper.refreshRouteBadgeAsync(
                themeContext,
                game,
                routeBadgeView,
                routeBadgeState,
                () -> open && !closing && gen == openGeneration && routeBadgeView != null && !isActivityDead(game));
    }

    @Nullable
    private ViewGroup resolveHostContentRoot() {
        if (hostContext instanceof Activity) {
            Activity act = (Activity) hostContext;
            if (isActivityDead(act)) return null;
            View content = act.findViewById(android.R.id.content);
            if (content instanceof ViewGroup) {
                return (ViewGroup) content;
            }
        }
        return null;
    }

    private void detachOverlayImmediate() {
        if (overlayRoot != null) {
            if (scrimView != null) scrimView.animate().cancel();
            if (drawerSheet != null) drawerSheet.animate().cancel();
            ViewGroup parent = (ViewGroup) overlayRoot.getParent();
            if (parent != null) {
                parent.removeView(overlayRoot);
            }
        }
        overlayRoot = null;
        scrimView = null;
        drawerSheet = null;
        mainColumn = null;
        headerBar = null;
        contentScroll = null;
        pageContainer = null;
        outerRailScroll = null;
        outerRail = null;
        routeBadgeView = null;
        controlsPanel = null;
        networkPanel = null;
        shortcutsPanel = null;
        routeBadgeState.reset();
        lastSafeLeft = -1;
        lastSafeTop = -1;
        lastSafeRight = -1;
        lastSafeBottom = -1;
    }

    private void refreshDrawerTheme() {
        if (!open || closing || isActivityDead(game)) return;
        if (controlsPanel != null) {
            activeInputSegment = controlsPanel.getActiveInputSegment();
        }
        this.themeContext = SidebarVspControlsHelper.buildThemedDrawerContext(hostContext);
        ViewGroup hostRoot = resolveHostContentRoot();
        if (hostRoot != null) {
            detachOverlayImmediate();
            inflateOverlayHierarchy(hostRoot);
            drawerSheet.setTranslationX(0f);
            scrimView.setAlpha(1f);
            hostRoot.addView(overlayRoot, new FrameLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.KITKAT_WATCH) {
                overlayRoot.requestApplyInsets();
            }
            ensureActivePageAttached();
            requestInitialDrawerFocus();
        }
    }
}
