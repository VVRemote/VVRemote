package com.limelight.utils;

import android.app.Activity;
import androidx.appcompat.app.AlertDialog;
import android.app.GameManager;
import android.app.GameState;
import android.app.UiModeManager;
import android.content.Context;
import android.content.DialogInterface;
import android.content.SharedPreferences;
import android.content.res.Configuration;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.drawable.BitmapDrawable;
import android.graphics.drawable.Drawable;
import android.os.Build;
import android.text.method.LinkMovementMethod;
import android.util.TypedValue;
import android.view.View;
import android.view.ViewParent;
import android.view.WindowInsets;
import android.view.WindowManager;
import android.widget.TextView;

import androidx.activity.ComponentActivity;
import androidx.annotation.Nullable;
import androidx.core.text.HtmlCompat;
import androidx.appcompat.app.AppCompatDelegate;
import androidx.core.view.WindowCompat;
import androidx.core.graphics.Insets;
import androidx.core.view.WindowInsetsCompat;
import androidx.core.view.WindowInsetsControllerCompat;

import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.preferences.StreamPrefContract;

import java.util.Collections;
import java.util.Map;
import java.util.Set;
import java.util.WeakHashMap;

public class UiHelper {

    private static final int TV_VERTICAL_PADDING_DP = 15;
    private static final int TV_HORIZONTAL_PADDING_DP = 15;

    private static final class InitialPadding {
        final int left;
        final int top;
        final int right;
        final int bottom;

        InitialPadding(View v) {
            this.left = v.getPaddingLeft();
            this.top = v.getPaddingTop();
            this.right = v.getPaddingRight();
            this.bottom = v.getPaddingBottom();
        }
    }

    private static final Map<View, InitialPadding> INITIAL_PADDINGS =
            Collections.synchronizedMap(new WeakHashMap<>());
    private static final Set<View> ROOT_BOTTOM_INSET_OWNERS =
            Collections.synchronizedSet(Collections.newSetFromMap(new WeakHashMap<>()));
    private static final Map<Activity, Integer> ACTIVITY_NIGHT_MASKS =
            Collections.synchronizedMap(new WeakHashMap<>());

    private static InitialPadding getOrCaptureInitialPadding(View v) {
        synchronized (INITIAL_PADDINGS) {
            InitialPadding existing = INITIAL_PADDINGS.get(v);
            if (existing == null) {
                existing = new InitialPadding(v);
                INITIAL_PADDINGS.put(v, existing);
            }
            return existing;
        }
    }

    private static boolean hasAncestorOwningBottomInset(View child) {
        ViewParent p = child.getParent();
        while (p instanceof View) {
            if (ROOT_BOTTOM_INSET_OWNERS.contains(p)) {
                return true;
            }
            p = p.getParent();
        }
        return false;
    }

    public static void applySavedNightMode(Context context) {
        if (context == null) return;
        int saved = AppAppearance.read(context).delegateMode;
        if (AppCompatDelegate.getDefaultNightMode() != saved) {
            AppCompatDelegate.setDefaultNightMode(saved);
        }
    }

    // The streaming drawer does not recreate Game or its decoder. Apply its
    // preference to the regular activities only when they return to the front.
    public static boolean recreateIfNightModeStale(Activity activity) {
        if (activity == null || activity.isFinishing()) return false;
        AppAppearance.updateButton(activity.findViewById(R.id.vibeThemeToggleButton));
        AppAppearance.Mode choice = AppAppearance.read(activity);
        int expected = choice.nightMask(activity);
        int actual = activity.getResources().getConfiguration().uiMode & Configuration.UI_MODE_NIGHT_MASK;
        if (AppCompatDelegate.getDefaultNightMode() != choice.delegateMode) {
            applySavedNightMode(activity);
            // onConfigurationChanged will handle a palette change once.
            return expected != actual;
        }
        if (expected != actual) {
            ACTIVITY_NIGHT_MASKS.put(activity, expected);
            activity.recreate();
            return true;
        }
        return false;
    }

    public static void wireStandardHeaderActions(final ComponentActivity activity) {
        if (activity == null) {
            return;
        }
        View backBtn = activity.findViewById(R.id.vibeBackButton);
        if (backBtn != null) {
            backBtn.setOnClickListener(v -> {
                VibeMotionHelper.tick(v);
                activity.getOnBackPressedDispatcher().onBackPressed();
            });
        }
        View themeBtn = activity.findViewById(R.id.vibeThemeToggleButton);
        if (themeBtn != null) {
            AppAppearance.updateButton(themeBtn);
            themeBtn.setOnClickListener(v -> {
                VibeMotionHelper.tick(v);
                AppAppearance.showPicker(v, () -> applySavedNightMode(activity));
            });
        }
    }

    /**
     * Centers form/settings content on wide landscape phones, foldables, and tablets by clamping
     * horizontal content width to {@code maxWidthDp} while preserving original portrait padding.
     */
    public static void applyResponsiveLandscapeContainer(
            Activity activity,
            @Nullable View container,
            int maxWidthDp
    ) {
        if (activity == null || container == null || maxWidthDp <= 0) {
            return;
        }
        InitialPadding init = getOrCaptureInitialPadding(container);
        int screenWidthDp = activity.getResources().getConfiguration().screenWidthDp;
        int widthPx = screenWidthDp > 0
                ? Math.round(dpToPx(activity, screenWidthDp))
                : activity.getResources().getDisplayMetrics().widthPixels;
        int maxWidthPx = Math.round(dpToPx(activity, maxWidthDp));
        int extraHoriz = widthPx > maxWidthPx ? (widthPx - maxWidthPx) / 2 : 0;
        int targetLeft = Math.max(init.left, extraHoriz);
        int targetRight = Math.max(init.right, extraHoriz);
        if (container.getPaddingLeft() != targetLeft
                || container.getPaddingTop() != init.top
                || container.getPaddingRight() != targetRight
                || container.getPaddingBottom() != init.bottom) {
            container.setPadding(targetLeft, init.top, targetRight, init.bottom);
        }
    }

    public static void applyResponsiveLandscapeContainerRes(
            Activity activity,
            @Nullable View container,
            int maxWidthDimenRes
    ) {
        if (activity == null || container == null || maxWidthDimenRes == 0) {
            return;
        }
        int maxWidthPx = activity.getResources().getDimensionPixelSize(maxWidthDimenRes);
        float density = activity.getResources().getDisplayMetrics().density;
        int maxWidthDp = Math.max(320, Math.round(maxWidthPx / Math.max(0.5f, density)));
        applyResponsiveLandscapeContainer(activity, container, maxWidthDp);
    }

    public static boolean handleConfigurationChangedRes(
            Activity activity,
            Configuration newConfig,
            @Nullable View responsiveContainer,
            int maxWidthDimenRes
    ) {
        if (activity == null || newConfig == null) {
            return false;
        }
        int maxWidthDp = 0;
        if (responsiveContainer != null && maxWidthDimenRes != 0) {
            int maxWidthPx = activity.getResources().getDimensionPixelSize(maxWidthDimenRes);
            float density = activity.getResources().getDisplayMetrics().density;
            maxWidthDp = Math.max(320, Math.round(maxWidthPx / Math.max(0.5f, density)));
        }
        return handleConfigurationChanged(activity, newConfig, responsiveContainer, maxWidthDp);
    }

    /**
     * Handles {@code onConfigurationChanged} for Activities that declare {@code uiMode|orientation|screenSize}
     * in {@code AndroidManifest.xml}: recreates if Day/Night mode changed while on the back stack,
     * otherwise updates responsive landscape padding.
     */
    public static boolean handleConfigurationChanged(
            Activity activity,
            Configuration newConfig,
            @Nullable View responsiveContainer,
            int maxWidthDp
    ) {
        if (activity == null || newConfig == null) {
            return false;
        }
        int newNightMask = newConfig.uiMode & Configuration.UI_MODE_NIGHT_MASK;
        Integer prevNightMask = ACTIVITY_NIGHT_MASKS.get(activity);
        if (prevNightMask != null && prevNightMask != newNightMask) {
            ACTIVITY_NIGHT_MASKS.put(activity, newNightMask);
            activity.recreate();
            return true;
        }
        ACTIVITY_NIGHT_MASKS.put(activity, newNightMask);
        if (responsiveContainer != null && maxWidthDp > 0) {
            applyResponsiveLandscapeContainer(activity, responsiveContainer, maxWidthDp);
        }
        return false;
    }

    private static void setGameModeStatus(Context context, boolean streaming, boolean interruptible) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            GameManager gameManager = context.getSystemService(GameManager.class);

            if (gameManager == null) {
                LimeLog.warning("GameManager is null, maybe your system does not support it?");
                return;
            }

            if (streaming) {
                gameManager.setGameState(new GameState(false, interruptible ? GameState.MODE_GAMEPLAY_INTERRUPTIBLE : GameState.MODE_GAMEPLAY_UNINTERRUPTIBLE));
            }
            else {
                gameManager.setGameState(new GameState(false, GameState.MODE_NONE));
            }
        }
    }

    public static void notifyStreamConnecting(Context context) {
        setGameModeStatus(context, true, true);
    }

    public static void notifyStreamConnected(Context context) {
        setGameModeStatus(context, true, false);
    }

    public static void notifyStreamEnteringPiP(Context context) {
        setGameModeStatus(context, true, true);
    }

    public static void notifyStreamExitingPiP(Context context) {
        setGameModeStatus(context, true, false);
    }

    public static void notifyStreamEnded(Context context) {
        setGameModeStatus(context, false, false);
    }

    public static void setLocale(Activity activity) {
        com.limelight.preferences.LanguagePreference.restore(activity);
    }

    public static Context localizedContext(Context context) {
        if (context == null || Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            return context;
        }
        androidx.core.os.LocaleListCompat locales = AppCompatDelegate.getApplicationLocales();
        if (locales.isEmpty()) {
            return context;
        }
        java.util.Locale chosen = locales.get(0);
        if (chosen == null) {
            return context;
        }
        Configuration cfg = new Configuration(context.getResources().getConfiguration());
        cfg.setLocale(chosen);
        return context.createConfigurationContext(cfg);
    }

    /** Gesture navigation can report zero tappable pixels even with a visible home bar. */
    @androidx.annotation.RequiresApi(Build.VERSION_CODES.Q)
    public static android.graphics.Insets navigationSpace(WindowInsets insets) {
        return navigationSpace(WindowInsetsCompat.toWindowInsetsCompat(insets)).toPlatformInsets();
    }

    @androidx.annotation.RequiresApi(Build.VERSION_CODES.Q)
    public static Insets navigationSpace(WindowInsetsCompat insets) {
        int stable = WindowInsetsCompat.Type.navigationBars();
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) stable |= WindowInsetsCompat.Type.displayCutout();
        Insets bars = insets.getInsetsIgnoringVisibility(stable);
        int gestures = insets.getInsets(WindowInsetsCompat.Type.mandatorySystemGestures()).bottom;
        return Insets.of(bars.left, 0, bars.right, Math.max(bars.bottom, gestures));
    }

    public static void applyStatusBarPadding(View view) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q && view != null) {
            final InitialPadding init = getOrCaptureInitialPadding(view);
            view.setOnApplyWindowInsetsListener((v, windowInsets) -> {
                int extraBottom = hasAncestorOwningBottomInset(v)
                        ? 0
                        : navigationSpace(windowInsets).bottom;
                int desiredBottom = init.bottom + extraBottom;
                if (v.getPaddingLeft() != init.left
                        || v.getPaddingTop() != init.top
                        || v.getPaddingRight() != init.right
                        || v.getPaddingBottom() != desiredBottom) {
                    v.setPadding(init.left, init.top, init.right, desiredBottom);
                }
                return windowInsets;
            });
            view.requestApplyInsets();
        }
    }

    @Nullable
    public static Bitmap drawableToBitmap(@Nullable Drawable drawable) {
        if (drawable == null) {
            return null;
        }
        if (drawable instanceof BitmapDrawable) {
            Bitmap existing = ((BitmapDrawable) drawable).getBitmap();
            if (existing != null) {
                return existing;
            }
        }
        int w = drawable.getIntrinsicWidth() > 0 ? drawable.getIntrinsicWidth() : 96;
        int h = drawable.getIntrinsicHeight() > 0 ? drawable.getIntrinsicHeight() : 96;
        Bitmap bitmap = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888);
        Canvas canvas = new Canvas(bitmap);
        drawable.setBounds(0, 0, canvas.getWidth(), canvas.getHeight());
        drawable.draw(canvas);
        return bitmap;
    }

    public static void notifyNewRootView(final Activity activity)
    {
        int nightMask = activity.getResources().getConfiguration().uiMode & Configuration.UI_MODE_NIGHT_MASK;
        ACTIVITY_NIGHT_MASKS.put(activity, nightMask);
        boolean isLightTheme = (nightMask != Configuration.UI_MODE_NIGHT_YES);
        WindowInsetsControllerCompat insetsCtrl =
                WindowCompat.getInsetsController(activity.getWindow(), activity.getWindow().getDecorView());
        if (insetsCtrl != null) {
            insetsCtrl.setAppearanceLightStatusBars(isLightTheme);
            insetsCtrl.setAppearanceLightNavigationBars(isLightTheme);
        }
        View rootView = activity.findViewById(android.R.id.content);
        UiModeManager modeMgr = (UiModeManager) activity.getSystemService(Context.UI_MODE_SERVICE);

        setGameModeStatus(activity, false, false);

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            activity.getWindow().getAttributes().layoutInDisplayCutoutMode =
                    WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES;
        }

        if (modeMgr != null && modeMgr.getCurrentModeType() == Configuration.UI_MODE_TYPE_TELEVISION) {
            float scale = activity.getResources().getDisplayMetrics().density;
            int verticalPaddingPixels = (int) (TV_VERTICAL_PADDING_DP * scale + 0.5f);
            int horizontalPaddingPixels = (int) (TV_HORIZONTAL_PADDING_DP * scale + 0.5f);

            if (rootView != null) {
                rootView.setPadding(horizontalPaddingPixels, verticalPaddingPixels,
                        horizontalPaddingPixels, verticalPaddingPixels);
            }
        }
        else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q && rootView != null) {
            final InitialPadding initRoot = getOrCaptureInitialPadding(rootView);
            ROOT_BOTTOM_INSET_OWNERS.add(rootView);
            rootView.setOnApplyWindowInsetsListener(new View.OnApplyWindowInsetsListener() {
                @Override
                public WindowInsets onApplyWindowInsets(View view, WindowInsets windowInsets) {
                    WindowInsetsCompat insets = WindowInsetsCompat.toWindowInsetsCompat(windowInsets);
                    Insets tappableInsets = insets.getInsets(WindowInsetsCompat.Type.tappableElement());
                    Insets nav = navigationSpace(insets);
                    int targetL = initRoot.left + Math.max(tappableInsets.left, nav.left);
                    int targetT = initRoot.top + tappableInsets.top;
                    int targetR = initRoot.right + Math.max(tappableInsets.right, nav.right);
                    int targetB = initRoot.bottom + Math.max(tappableInsets.bottom, nav.bottom);
                    if (view.getPaddingLeft() != targetL
                            || view.getPaddingTop() != targetT
                            || view.getPaddingRight() != targetR
                            || view.getPaddingBottom() != targetB) {
                        view.setPadding(targetL, targetT, targetR, targetB);
                    }

                    if (tappableInsets.bottom != 0) {
                        activity.getWindow().addFlags(WindowManager.LayoutParams.FLAG_TRANSLUCENT_NAVIGATION);
                    }
                    else {
                        activity.getWindow().clearFlags(WindowManager.LayoutParams.FLAG_TRANSLUCENT_NAVIGATION);
                    }

                    return windowInsets;
                }
            });

            activity.getWindow().getDecorView().setSystemUiVisibility(View.SYSTEM_UI_FLAG_LAYOUT_STABLE | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION);
            rootView.requestApplyInsets();
        }
    }

    public static void showDecoderCrashDialog(Activity activity) {
        final SharedPreferences prefs = activity.getSharedPreferences(StreamPrefContract.PREFS_DECODER_TOMBSTONE, 0);
        final int crashCount = prefs.getInt(StreamPrefContract.KEY_TOMBSTONE_CRASH_COUNT, 0);
        int lastNotifiedCrashCount = prefs.getInt(StreamPrefContract.KEY_TOMBSTONE_LAST_NOTIFIED, 0);

        if (crashCount != 0 && crashCount != lastNotifiedCrashCount) {
            if (crashCount % 3 == 0) {
                PreferenceConfiguration.resetStreamingSettings(activity);
                Dialog.displayDialog(activity,
                        activity.getResources().getString(R.string.title_decoding_reset),
                        activity.getResources().getString(R.string.message_decoding_reset),
                        new Runnable() {
                            @Override
                            public void run() {
                                prefs.edit().putInt(StreamPrefContract.KEY_TOMBSTONE_LAST_NOTIFIED, crashCount).apply();
                            }
                        });
            }
            else {
                Dialog.displayDialog(activity,
                        activity.getResources().getString(R.string.title_decoding_error),
                        activity.getResources().getString(R.string.message_decoding_error),
                        new Runnable() {
                            @Override
                            public void run() {
                                prefs.edit().putInt(StreamPrefContract.KEY_TOMBSTONE_LAST_NOTIFIED, crashCount).apply();
                            }
                        });
            }
        }
    }

    public static <T> void displayConfirmationDialog(Activity parent, String title, String message, String btnYesText, String btnNoText, final Runnable onYes, final Runnable onNo) {
        DialogInterface.OnClickListener dialogClickListener = (dialog, which) -> {
            switch (which) {
                case DialogInterface.BUTTON_POSITIVE:
                    if (onYes != null) {
                        onYes.run();
                    }
                    break;

                case DialogInterface.BUTTON_NEGATIVE:
                    if (onNo != null) {
                        onNo.run();
                    }
                    break;
            }
        };

        AlertDialog.Builder builder = com.limelight.utils.VibeDialogs.builder(parent);
        builder.setMessage(HtmlCompat.fromHtml(message, HtmlCompat.FROM_HTML_MODE_LEGACY));
        if (title != null) {
            builder.setTitle(title);
        }
        if (btnYesText != null) {
            builder.setPositiveButton(btnYesText, dialogClickListener);
        }
        if (btnNoText != null) {
            builder.setNegativeButton(btnNoText, dialogClickListener);
        }
        AlertDialog dialog = builder.create();
        dialog.show();
        TextView msgView = dialog.findViewById(android.R.id.message);
        if (msgView != null) {
            msgView.setMovementMethod(LinkMovementMethod.getInstance());
        }
    }

    public static void displayVdisplayConfirmationDialog(Activity parent, ComputerDetails computer, final Runnable onYes, final Runnable onNo) {
        String message = computer.vDisplaySupported ?
                parent.getResources().getString(R.string.vdisplay_not_ready) :
                parent.getResources().getString(R.string.vdisplay_not_supported);
        UiHelper.displayConfirmationDialog(
                parent,
                null,
                message,
                parent.getResources().getString(R.string.proceed),
                parent.getResources().getString(R.string.cancel),
                onYes,
                onNo
        );
    }

    public static void displayQuitConfirmationDialog(Activity parent, final Runnable onYes, final Runnable onNo) {
        displayConfirmationDialog(
                parent,
                null,
                parent.getResources().getString(R.string.applist_quit_confirmation),
                parent.getResources().getString(R.string.yes),
                parent.getResources().getString(R.string.no),
                onYes,
                onNo
        );
    }

    public static void displayDeletePcConfirmationDialog(Activity parent, ComputerDetails computer, final Runnable onYes, final Runnable onNo) {
        displayConfirmationDialog(
                parent,
                computer.name,
                parent.getResources().getString(R.string.delete_pc_msg),
                parent.getResources().getString(R.string.yes),
                parent.getResources().getString(R.string.no),
                onYes,
                onNo
        );
    }

    public static float dpToPx(Context context, float dp) {
        return TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_DIP, dp, context.getResources().getDisplayMetrics());
    }
}
