package com.limelight.utils;

import static com.limelight.StartExternalDisplayControlReceiver.requestFocusToExternalDisplayControl;
import static com.limelight.StartExternalDisplayControlReceiver.requestFocusToGameActivity;
import static com.limelight.utils.ServerHelper.getSecondaryDisplay;

import android.Manifest;
import android.annotation.SuppressLint;
import android.app.ActivityOptions;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.content.res.Configuration;
import android.graphics.Color;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.view.Display;
import android.view.Gravity;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowManager;
import android.widget.FrameLayout;
import android.widget.ImageButton;
import android.widget.LinearLayout;
import android.widget.Toast;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;
import androidx.appcompat.app.AppCompatActivity;
import androidx.core.app.ActivityCompat;
import androidx.core.app.NotificationCompat;
import androidx.core.content.ContextCompat;
import androidx.core.graphics.Insets;
import androidx.core.view.ViewCompat;
import androidx.core.view.WindowCompat;
import androidx.core.view.WindowInsetsCompat;
import androidx.core.view.WindowInsetsControllerCompat;

import com.limelight.Game;
import com.limelight.GameMenu;
import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.StartExternalDisplayControlReceiver;
import com.limelight.binding.input.GameInputDevice;
import com.limelight.binding.input.virtual_controller.keyboard.KeyBoardLayoutController;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.ui.ExternalControllerView;

/**
 * A standalone Activity providing a full-screen touchpad controller for the secondary display.
 * Hosts the QuickSidebarDrawer for secondary-display streaming options with cutout/inset safety.
 */
public class ExternalDisplayControlActivity extends AppCompatActivity implements View.OnKeyListener, KeyBoardLayoutController.ViewCallbacks {

    public static String EXTRA_LAUNCH_INTENT = "launchIntent";

    @SuppressLint("StaticFieldLeak")
    public static ExternalDisplayControlActivity instance;

    private PreferenceConfiguration prefConfig;

    private ExternalControllerView rootLayout;
    private LinearLayout topLeftButtons;
    private LinearLayout topRightButtons;
    private LinearLayout bottomLeftButton;
    private LinearLayout bottomRightButton;
    private ImageButton zoomButton;
    private KeyBoardLayoutController keyBoardLayoutController;

    private boolean isKeyboardVisible = false;

    private final Handler handler = new Handler(Looper.getMainLooper());
    private int failCount = 0;
    private Runnable dimScreenRunnable;
    private float originalBrightness = -1f;
    private static final int INACTIVITY_TIMEOUT_MS = 10_000;

    private static final String NOTIFICATION_CHANNEL_ID = "secondary_screen_active_channel_id";
    public static final int SECONDARY_SCREEN_NOTIFICATION_ID = 1;
    private static final int PERMISSION_REQUEST_CODE = 1001;

    private GameMenu gameMenu;

    public static void closeExternalDisplayControl() {
        if (instance != null) {
            instance.finish();
        }
    }

    public static void toggleKeyboard() {
        if (instance != null) {
            instance._toggleKeyboard();
        }
    }

    public static void toggleFullKeyboard() {
        if (instance != null) {
            instance._toggleFullKeyboard();
        }
    }

    public static void toggleGameMenu() {
        toggleGameMenu(null);
    }

    public static void toggleGameMenu(@Nullable GameInputDevice device) {
        if (instance != null) {
            instance.showGameMenu(device);
        }
    }

    public static void hideExternalGameMenu() {
        if (instance != null) {
            instance.hideGameMenu();
        }
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);

        instance = this;
        Game active = Game.getActiveSession();
        Intent target = getIntent().getParcelableExtra(EXTRA_LAUNCH_INTENT);
        prefConfig = target != null
                ? com.limelight.profiles.DeviceStreamSettings.read(this, target.getStringExtra(Game.EXTRA_PC_UUID))
                : active != null && active.getPrefConfig() != null
                    ? active.getPrefConfig() : PreferenceConfiguration.readPreferences(this);

        if (!forwardGameLaunchIntent(getIntent(), !isGameInstanceAvailable()) && !isGameInstanceAvailable()) {
            finish();
            return;
        }

        initViews();
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
        forwardGameLaunchIntent(intent, false);
    }

    private boolean forwardGameLaunchIntent(Intent wrapperIntent, boolean showDisplayToast) {
        if (wrapperIntent == null) {
            return false;
        }
        Intent gameIntent = wrapperIntent.getParcelableExtra(EXTRA_LAUNCH_INTENT);
        if (gameIntent == null) {
            return false;
        }
        Display secondaryDisplay = getSecondaryDisplay(this);
        if (secondaryDisplay != null && Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            ActivityOptions options = ActivityOptions.makeBasic();
            options.setLaunchDisplayId(secondaryDisplay.getDisplayId());
            if (showDisplayToast) {
                Toast.makeText(this,
                        getString(R.string.external_display_info,
                                secondaryDisplay.getMode().getPhysicalWidth(),
                                secondaryDisplay.getMode().getPhysicalHeight(),
                                secondaryDisplay.getMode().getRefreshRate()),
                        Toast.LENGTH_LONG).show();
            }
            startActivity(gameIntent, options.toBundle());
        } else {
            LimeLog.warning(getString(R.string.no_external_display));
            startActivity(gameIntent);
            finish();
        }
        return true;
    }

    private void initViews() {
        Game active = Game.getActiveSession();
        if (active == null) {
            if (failCount > 10) {
                Toast.makeText(this, getString(R.string.no_game_instance), Toast.LENGTH_LONG).show();
                finish();
            }
            handler.postDelayed(this::initViews, 500);
            failCount++;
            return;
        }
        if (active.getPrefConfig() != null) {
            this.prefConfig = active.getPrefConfig();
        }

        WindowInsetsControllerCompat windowInsetsController = WindowCompat.getInsetsController(getWindow(), getWindow().getDecorView());
        windowInsetsController.setSystemBarsBehavior(
                WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
        );
        windowInsetsController.hide(WindowInsetsCompat.Type.systemBars());
        windowInsetsController.hide(WindowInsetsCompat.Type.navigationBars());

        WindowCompat.setDecorFitsSystemWindows(getWindow(), false);

        initializeComponents(active);
        createProgrammaticUI(active);
        attachCornerSafeInsets();
        checkNotificationPermission();
        initTouchEventHandling();
        setupInactivityTimeoutForBrightness();
        requestFocusToGameActivity(false);
    }

    private void attachCornerSafeInsets() {
        ViewCompat.setOnApplyWindowInsetsListener(getWindow().getDecorView(), (v, insets) -> {
            boolean imeVisible = insets.isVisible(WindowInsetsCompat.Type.ime());
            updateKeyboardVisibility(imeVisible || (keyBoardLayoutController != null && keyBoardLayoutController.isKeyboardVisible()));

            Insets safe = insets.getInsets(
                    WindowInsetsCompat.Type.systemBars() | WindowInsetsCompat.Type.displayCutout());
            int basePad = dpToPx(6);
            applyCornerMargins(topLeftButtons, safe.left + basePad, safe.top + basePad, 0, 0);
            applyCornerMargins(topRightButtons, 0, safe.top + basePad, safe.right + basePad, 0);
            applyCornerMargins(bottomLeftButton, safe.left + basePad, 0, 0, safe.bottom + basePad);
            applyCornerMargins(bottomRightButton, 0, 0, safe.right + basePad, safe.bottom + basePad);
            return ViewCompat.onApplyWindowInsets(v, insets);
        });
    }

    private static void applyCornerMargins(@Nullable View view, int left, int top, int right, int bottom) {
        if (view == null) {
            return;
        }
        ViewGroup.LayoutParams raw = view.getLayoutParams();
        if (raw instanceof FrameLayout.LayoutParams) {
            FrameLayout.LayoutParams lp = (FrameLayout.LayoutParams) raw;
            if (lp.leftMargin != left || lp.topMargin != top || lp.rightMargin != right || lp.bottomMargin != bottom) {
                lp.setMargins(left, top, right, bottom);
                view.setLayoutParams(lp);
            }
        }
    }

    @SuppressLint("ClickableViewAccessibility")
    private void initTouchEventHandling() {
        rootLayout.setOnTouchListener((v, event) -> {
            handleUserActivity();
            Game active = Game.getActiveSession();
            if (active != null) {
                active.handleMotionEvent(v, event);
            }
            return true;
        });
    }

    @Override
    protected void onResume() {
        super.onResume();
        if (!isGameInstanceAvailable() && gameMenu != null) {
            finish();
        }
    }

    @Override
    protected void onPause() {
        if (keyBoardLayoutController != null) keyBoardLayoutController.releaseAllStickyAndPressedKeys(true);
        super.onPause();
        if (!isGameInstanceAvailable()) {
            finish();
        }
    }

    @Override
    protected void onDestroy() {
        handler.removeCallbacksAndMessages(null);
        if (gameMenu != null) {
            gameMenu.destroy();
        }
        super.onDestroy();
        if (instance == this) {
            instance = null;
        }
    }

    @Override
    public void onKeyboardControllerVisibilityChange(boolean visible) {
        updateKeyboardVisibility(visible);
    }

    private void setupInactivityTimeoutForBrightness() {
        WindowManager.LayoutParams layout = getWindow().getAttributes();
        originalBrightness = layout.screenBrightness;

        dimScreenRunnable = () -> {
            if (isMenuOpen()) {
                return;
            }
            WindowManager.LayoutParams l = getWindow().getAttributes();
            l.screenBrightness = 0.0f;
            getWindow().setAttributes(l);
        };

        resetInactivityTimer();
    }

    private void updateKeyboardVisibility(boolean visible) {
        if (isKeyboardVisible != visible) {
            isKeyboardVisible = visible;
            if (isKeyboardVisible) {
                handler.removeCallbacks(dimScreenRunnable);
                restoreBrightnessIfNeeded();
            } else {
                resetInactivityTimer();
            }
        }
    }

    private void restoreBrightnessIfNeeded() {
        WindowManager.LayoutParams l = getWindow().getAttributes();
        if (l.screenBrightness == 0.0f) {
            l.screenBrightness = originalBrightness;
            getWindow().setAttributes(l);
        }
    }

    private void handleUserActivity() {
        restoreBrightnessIfNeeded();
        resetInactivityTimer();
    }

    private void resetInactivityTimer() {
        if (dimScreenRunnable == null) {
            return;
        }
        handler.removeCallbacks(dimScreenRunnable);
        if (!isKeyboardVisible && !isMenuOpen()) {
            handler.postDelayed(dimScreenRunnable, INACTIVITY_TIMEOUT_MS);
        }
    }

    @Override
    public void onWindowFocusChanged(boolean hasFocus) {
        super.onWindowFocusChanged(hasFocus);
        Game active = Game.getActiveSession();
        if (active != null) {
            active.handleFocusChange(hasFocus);
        } else {
            finish();
        }
    }

    @Override
    public void onBackPressed() {
        Game active = Game.getActiveSession();
        if (gameMenu != null && gameMenu.isMenuOpen()) {
            gameMenu.hideMenu();
        } else if (keyBoardLayoutController != null && keyBoardLayoutController.isKeyboardVisible()) {
            keyBoardLayoutController.hide();
        } else if (active != null) {
            active.onBackPressed();
        } else {
            super.onBackPressed();
        }
    }

    private boolean isGameInstanceAvailable() {
        return Game.getActiveSession() != null;
    }

    private void initializeComponents(@NonNull Game active) {
        this.gameMenu = new GameMenu(active, instance);
    }

    @Override
    public void onConfigurationChanged(@NonNull Configuration newConfig) {
        if (gameMenu != null) {
            gameMenu.onConfigurationChanged();
        }
        if (keyBoardLayoutController != null) {
            keyBoardLayoutController.refreshLayout();
        }
        Game active = Game.getActiveSession();
        if (active != null) {
            active.onConfigurationChanged(newConfig);
        }
        super.onConfigurationChanged(newConfig);
    }

    @Override
    public boolean onGenericMotionEvent(MotionEvent event) {
        if (gameMenu != null && gameMenu.isMenuOpen()) {
            return super.onGenericMotionEvent(event);
        }
        Game active = Game.getActiveSession();
        if (active != null) {
            requestFocusToGameActivity(false);
            return active.onGenericMotionEvent(event);
        }
        return false;
    }

    @Override
    public boolean onKey(View view, int keyCode, KeyEvent keyEvent) {
        if (gameMenu != null && gameMenu.isMenuOpen()) {
            return false;
        }
        Game active = Game.getActiveSession();
        if (active != null) {
            if (keyEvent.getDeviceId() >= 0) {
                requestFocusToGameActivity(false);
            }
            switch (keyEvent.getAction()) {
                case KeyEvent.ACTION_DOWN:
                    return active.handleKeyDown(keyEvent);
                case KeyEvent.ACTION_UP:
                    return active.handleKeyUp(keyEvent);
                case KeyEvent.ACTION_MULTIPLE:
                    return active.handleKeyMultiple(keyEvent);
                default:
                    return false;
            }
        }
        return false;
    }

    @Override
    public boolean onKeyDown(int keyCode, KeyEvent event) {
        if (gameMenu != null && gameMenu.isMenuOpen()) {
            return super.onKeyDown(keyCode, event);
        }
        Game active = Game.getActiveSession();
        if (active != null) {
            if (event.getDeviceId() >= 0) {
                requestFocusToGameActivity(false);
            }
            return active.onKeyDown(keyCode, event);
        }
        return false;
    }

    @Override
    public boolean onKeyUp(int keyCode, KeyEvent event) {
        if (gameMenu != null && gameMenu.isMenuOpen()) {
            return super.onKeyUp(keyCode, event);
        }
        Game active = Game.getActiveSession();
        if (active != null) {
            if (event.getDeviceId() >= 0) {
                requestFocusToGameActivity(false);
            }
            return active.onKeyUp(keyCode, event);
        }
        return false;
    }

    public boolean isMenuOpen() {
        return gameMenu != null && gameMenu.isMenuOpen();
    }

    public void onSidebarOpened() {
        handleUserActivity();
        requestFocusToExternalDisplayControl(this);
    }

    public void onSidebarUserInteraction() {
        handleUserActivity();
    }

    public void restoreControllerFocus() {
        if (rootLayout != null) {
            rootLayout.requestFocus();
        }
        resetInactivityTimer();
    }

    public void requestControllerFocusAndShowKeyboard() {
        requestFocusToExternalDisplayControl(this);
        if (rootLayout != null) {
            rootLayout.requestFocus();
            rootLayout.post(this::_toggleKeyboard);
        } else {
            _toggleKeyboard();
        }
    }

    @Override
    public boolean onKeyMultiple(int keyCode, int repeatCount, KeyEvent event) {
        if (isMenuOpen()) {
            return super.onKeyMultiple(keyCode, repeatCount, event);
        }
        Game active = Game.getActiveSession();
        if (active != null) {
            if (event.getDeviceId() >= 0) {
                requestFocusToGameActivity(false);
            }
            return active.onKeyMultiple(keyCode, repeatCount, event);
        }
        return false;
    }

    @SuppressLint("ClickableViewAccessibility")
    private void createProgrammaticUI(@NonNull Game active) {
        rootLayout = new ExternalControllerView(this);
        rootLayout.setLayoutParams(new ViewGroup.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT));
        rootLayout.setFocusable(true);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            rootLayout.setFocusedByDefault(true);
        }

        rootLayout.setInputCallbacks(active);
        rootLayout.setCommitTextEnabled(prefConfig.enableCommitText);

        setContentView(rootLayout);

        topLeftButtons = createButtonContainer(Gravity.TOP | Gravity.START);
        topLeftButtons.setFocusable(false);
        zoomButton = createImageButton(R.drawable.ic_zoom_toggle, v -> toggleZoomMode(true));
        zoomButton.setAlpha(active.isZoomModeEnabled() ? 1.0f : 0.5f);
        topLeftButtons.addView(zoomButton);
        rootLayout.addView(topLeftButtons);

        topRightButtons = createButtonContainer(Gravity.TOP | Gravity.END);
        topRightButtons.setFocusable(false);
        topRightButtons.addView(createImageButton(R.drawable.ic_menu_external, v -> {
            Game cur = Game.getActiveSession();
            GameInputDevice dev = cur != null ? cur.getPrimaryGamepadDevice() : null;
            showGameMenu(dev);
        }));
        topRightButtons.addView(createImageButton(R.drawable.ic_close_external, v -> finish()));
        rootLayout.addView(topRightButtons);

        bottomLeftButton = createButtonContainer(Gravity.BOTTOM | Gravity.START);
        bottomLeftButton.setFocusable(false);
        bottomLeftButton.addView(createImageButton(R.drawable.ic_android_keyboard, v -> _toggleKeyboard()));
        rootLayout.addView(bottomLeftButton);

        bottomRightButton = createButtonContainer(Gravity.BOTTOM | Gravity.END);
        bottomRightButton.setFocusable(false);
        bottomRightButton.addView(createImageButton(R.drawable.ic_fullscreen_keyboard, v -> _toggleFullKeyboard()));
        rootLayout.addView(bottomRightButton);
    }

    private void _toggleKeyboard() {
        if (keyBoardLayoutController == null) initFullKeyboard(prefConfig);
        if (keyBoardLayoutController.isKeyboardVisible()) keyBoardLayoutController.hide();
        else keyBoardLayoutController.showPreferred();
    }

    private void initFullKeyboard(PreferenceConfiguration fallbackConfig) {
        Game active = Game.getActiveSession();
        PreferenceConfiguration sharedPrefs = (active != null && active.getPrefConfig() != null)
                ? active.getPrefConfig()
                : fallbackConfig;
        keyBoardLayoutController = new KeyBoardLayoutController(rootLayout, this, sharedPrefs, active);
        keyBoardLayoutController.setViewCallbacks(this);
    }

    private void _toggleFullKeyboard() {
        if (keyBoardLayoutController == null) {
            initFullKeyboard(prefConfig);
        }
        keyBoardLayoutController.toggleVisibility();
    }

    public void toggleZoomMode(boolean callGame) {
        Game active = Game.getActiveSession();
        if (active != null) {
            if (callGame) {
                active.toggleZoomMode();
            } else if (zoomButton != null) {
                zoomButton.setAlpha(active.isZoomModeEnabled() ? 1.0f : 0.5f);
            }
        }
    }

    public void showGameMenu() {
        Game active = Game.getActiveSession();
        showGameMenu(active != null ? active.getPrimaryGamepadDevice() : null);
    }

    public void showGameMenu(@Nullable GameInputDevice device) {
        if (gameMenu != null) {
            gameMenu.showMenu(device);
        }
    }

    public void hideGameMenu() {
        if (gameMenu != null) {
            gameMenu.hideMenu();
        }
    }

    public void hideGameMenuImmediate() {
        if (gameMenu != null) {
            gameMenu.hideMenuImmediate();
        }
    }

    public void refreshGameMenuIfOpen() {
        if (gameMenu != null) {
            gameMenu.refreshStateIfOpen();
        }
    }

    private LinearLayout createButtonContainer(int gravity) {
        LinearLayout layout = new LinearLayout(this);
        layout.setOrientation(LinearLayout.HORIZONTAL);
        layout.setGravity(gravity);
        FrameLayout.LayoutParams params = new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT, gravity);
        layout.setLayoutParams(params);
        return layout;
    }

    private ImageButton createImageButton(int imageResourceId, View.OnClickListener listener) {
        ImageButton button = new ImageButton(this);
        button.setImageResource(imageResourceId);
        button.setBackgroundColor(Color.TRANSPARENT);
        button.setOnClickListener(listener);
        button.setLayoutParams(new LinearLayout.LayoutParams(dpToPx(56), dpToPx(56)));
        return button;
    }

    private void checkNotificationPermission() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            if (ContextCompat.checkSelfPermission(this, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
                ActivityCompat.requestPermissions(this, new String[]{Manifest.permission.POST_NOTIFICATIONS}, PERMISSION_REQUEST_CODE);
                return;
            }
        }
        showStickyNotification();
    }

    private void showStickyNotification() {
        NotificationManager notificationManager = (NotificationManager) getSystemService(Context.NOTIFICATION_SERVICE);
        if (notificationManager == null) {
            return;
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            NotificationChannel channel = new NotificationChannel(
                    NOTIFICATION_CHANNEL_ID,
                    getString(R.string.notification_channel_name),
                    NotificationManager.IMPORTANCE_LOW);
            channel.setShowBadge(false);
            notificationManager.createNotificationChannel(channel);
        }

        Intent broadcastIntent = new Intent(this, StartExternalDisplayControlReceiver.class);
        PendingIntent pendingIntent = PendingIntent.getBroadcast(
                this, 0, broadcastIntent, PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);

        NotificationCompat.Builder notificationBuilder = new NotificationCompat.Builder(this, NOTIFICATION_CHANNEL_ID)
                .setContentTitle(getString(R.string.notification_title))
                .setContentText(getString(R.string.notification_text))
                .setSmallIcon(R.drawable.ic_vv_mark)
                .setContentIntent(pendingIntent)
                .setPriority(NotificationCompat.PRIORITY_HIGH)
                .setOngoing(true);

        Notification notification = notificationBuilder.build();
        notificationManager.notify(SECONDARY_SCREEN_NOTIFICATION_ID, notification);
    }

    @Override
    public void onRequestPermissionsResult(int requestCode, @NonNull String[] permissions, @NonNull int[] grantResults) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults);
        if (requestCode == PERMISSION_REQUEST_CODE) {
            if (grantResults.length > 0 && grantResults[0] == PackageManager.PERMISSION_GRANTED) {
                showStickyNotification();
            } else {
                Toast.makeText(this, getString(R.string.permission_denied), Toast.LENGTH_SHORT).show();
            }
        }
    }

    private int dpToPx(int dp) {
        return (int) (dp * getResources().getDisplayMetrics().density + 0.5f);
    }
}
