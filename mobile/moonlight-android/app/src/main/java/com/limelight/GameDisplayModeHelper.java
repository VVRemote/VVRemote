package com.limelight;

import static com.limelight.utils.ExternalDisplayControlActivity.SECONDARY_SCREEN_NOTIFICATION_ID;
import static com.limelight.utils.ExternalDisplayControlActivity.closeExternalDisplayControl;
import static com.limelight.utils.ServerHelper.getActiveDisplay;
import static com.limelight.utils.ServerHelper.getSecondaryDisplay;

import android.annotation.TargetApi;
import android.app.PictureInPictureParams;
import android.content.ComponentName;
import android.content.Context;
import android.content.pm.ActivityInfo;
import android.content.pm.PackageManager;
import android.content.res.Configuration;
import android.graphics.Point;
import android.graphics.Rect;
import android.hardware.display.DisplayManager;
import android.os.Build;
import android.util.Rational;
import android.view.Display;
import android.view.Surface;
import android.view.SurfaceHolder;
import android.view.View;
import android.view.WindowManager;

import androidx.core.app.NotificationManagerCompat;

import com.limelight.preferences.PreferenceConfiguration;

import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Method;

/**
 * Display refresh-rate/mode selector, orientation policy, PiP parameters builder,
 * Samsung Meta-key capture helper, and secondary-display removal listener for {@link Game}.
 */
final class GameDisplayModeHelper {

    private final Game game;
    private DisplayManager.DisplayListener externalDisplayListener;
    private Display streamDisplay;
    private StreamDisplayRate.Request request = StreamDisplayRate.Request.NONE;

    GameDisplayModeHelper(Game game) {
        this.game = game;
    }

    void listenForExternalDisplayRemoval() {
        DisplayManager displayManager = (DisplayManager) game.getSystemService(Context.DISPLAY_SERVICE);
        if (displayManager == null || externalDisplayListener != null) {
            return;
        }
        externalDisplayListener = new DisplayManager.DisplayListener() {
            @Override
            public void onDisplayAdded(int displayId) {
            }

            @Override
            public void onDisplayRemoved(int displayId) {
                if (getSecondaryDisplay(game.getBaseContext()) == null) {
                    game.explicitExitRequested = true;
                    handleDisplayRemoved();
                    game.teardownStreamSession(true);
                }
            }

            @Override
            public void onDisplayChanged(int displayId) {
            }
        };
        displayManager.registerDisplayListener(externalDisplayListener, null);
    }

    void unregisterExternalDisplayListener() {
        if (externalDisplayListener != null) {
            DisplayManager displayManager = (DisplayManager) game.getSystemService(Context.DISPLAY_SERVICE);
            if (displayManager != null) {
                displayManager.unregisterDisplayListener(externalDisplayListener);
            }
            externalDisplayListener = null;
        }
    }

    void handleDisplayRemoved() {
        unregisterExternalDisplayListener();
        NotificationManagerCompat.from(game.getBaseContext()).cancel(SECONDARY_SCREEN_NOTIFICATION_ID);
        closeExternalDisplayControl();
    }

    void setPreferredOrientationForActivity() {
        PreferenceConfiguration prefConfig = game.prefConfig;
        Display display = getActiveDisplay(game, prefConfig);

        if (PreferenceConfiguration.isSquarishScreen(display)) {
            int desiredOrientation = Configuration.ORIENTATION_UNDEFINED;
            if (prefConfig.onscreenController) {
                desiredOrientation = Configuration.ORIENTATION_LANDSCAPE;
            }
            if (PreferenceConfiguration.isNativeResolution(prefConfig.width, prefConfig.height)) {
                desiredOrientation = (game.displayWidth > game.displayHeight)
                        ? Configuration.ORIENTATION_LANDSCAPE
                        : Configuration.ORIENTATION_PORTRAIT;
            }
            if (desiredOrientation == Configuration.ORIENTATION_LANDSCAPE) {
                game.setRequestedOrientation(ActivityInfo.SCREEN_ORIENTATION_USER_LANDSCAPE);
            } else if (desiredOrientation == Configuration.ORIENTATION_PORTRAIT) {
                game.setRequestedOrientation(ActivityInfo.SCREEN_ORIENTATION_USER_PORTRAIT);
            } else {
                game.setRequestedOrientation(ActivityInfo.SCREEN_ORIENTATION_FULL_USER);
            }
        } else {
            if (game.currentOrientation == Configuration.ORIENTATION_LANDSCAPE) {
                game.setRequestedOrientation(ActivityInfo.SCREEN_ORIENTATION_USER_LANDSCAPE);
            } else {
                game.setRequestedOrientation(ActivityInfo.SCREEN_ORIENTATION_USER_PORTRAIT);
            }
        }
    }

    @TargetApi(Build.VERSION_CODES.O)
    PictureInPictureParams buildPictureInPictureParams(boolean autoEnter) {
        View view = (game.prefConfig.videoScaleMode == PreferenceConfiguration.ScaleMode.FIT
                && game.streamContainer.getScaleX() == 1f)
                ? game.streamContainer
                : (View) game.rootView;

        int[] viewLocation = new int[2];
        view.getLocationOnScreen(viewLocation);

        int left = viewLocation[0];
        int top = viewLocation[1];
        int width = Math.max(1, view.getWidth());
        int height = Math.max(1, view.getHeight());
        Rational aspectRatio = new Rational(width, height);
        Rect hint = new Rect(left, top, left + width, top + height);

        PictureInPictureParams.Builder builder = new PictureInPictureParams.Builder()
                .setAspectRatio(aspectRatio)
                .setSourceRectHint(hint);

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            builder.setAutoEnterEnabled(autoEnter);
            builder.setSeamlessResizeEnabled(true);
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            if (game.appName != null) {
                builder.setTitle(game.appName);
                if (game.pcName != null) {
                    builder.setSubtitle(game.pcName);
                }
            } else if (game.pcName != null) {
                builder.setTitle(game.pcName);
            }
        }
        return builder.build();
    }

    void setMetaKeyCaptureState(boolean enabled) {
        try {
            Class<?> semWindowManager = Class.forName("com.samsung.android.view.SemWindowManager");
            Method getInstanceMethod = semWindowManager.getMethod("getInstance");
            Object manager = getInstanceMethod.invoke(null);
            if (manager != null) {
                Method requestMetaKeyEventMethod = semWindowManager.getDeclaredMethod(
                        "requestMetaKeyEvent", ComponentName.class, boolean.class);
                requestMetaKeyEventMethod.invoke(manager, game.getComponentName(), enabled);
            }
        } catch (ClassNotFoundException | NoSuchMethodException
                 | InvocationTargetException | IllegalAccessException ignored) {
        }
    }


    boolean shouldIgnoreInsetsForResolution(int width, int height) {
        if (!PreferenceConfiguration.isNativeResolution(width, height)) {
            return false;
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            Display display = getActiveDisplay(game, game.prefConfig);
            for (Display.Mode candidate : display.getSupportedModes()) {
                if ((width == candidate.getPhysicalWidth() && height == candidate.getPhysicalHeight())
                        || (height == candidate.getPhysicalWidth() && width == candidate.getPhysicalHeight())) {
                    return true;
                }
            }
        }
        return false;
    }

    private void selectRefreshRate() {
        if (streamDisplay == null || !streamDisplay.isValid() || game.prefConfig == null) return;
        PreferenceConfiguration prefs = game.prefConfig;
        StreamDisplayRate selection = StreamDisplayRate.select(streamDisplay, prefs.fps, prefs.reduceRefreshRate);
        if (selection.hz() <= 0) return;
        float requestedHz = selection.hz();
        boolean external = game.onExternelDisplay || game.isOnExternalDisplay()
                || game.getPackageManager().hasSystemFeature(PackageManager.FEATURE_LEANBACK)
                || game.getPackageManager().hasSystemFeature(PackageManager.FEATURE_TELEVISION);
        boolean allowModeSwitch = !external || prefs.enforceDisplayMode || Build.VERSION.SDK_INT < Build.VERSION_CODES.S;
        request = new StreamDisplayRate.Request(requestedHz, allowModeSwitch);
        WindowManager.LayoutParams params = game.getWindow().getAttributes();
        int id = allowModeSwitch ? selection.modeId() : 0;
        float windowHz = id == 0 ? requestedHz : 0f;
        boolean changed = params.preferredRefreshRate != windowHz;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M && params.preferredDisplayModeId != id) {
            params.preferredDisplayModeId = id;
            changed = true;
        }
        if (changed) {
            params.preferredRefreshRate = windowHz;
            game.getWindow().setAttributes(params);
        }
        if (game.decoderRenderer != null) game.decoderRenderer.setDisplayRefreshRequest(request);
        LimeLog.info("Stream display request " + requestedHz + " Hz, active "
                + streamDisplay.getRefreshRate() + " Hz, source " + prefs.fps + " fps");
    }

    @SuppressWarnings("deprecation")
    float prepareDisplayForRendering(Display currentDisplay) {
        PreferenceConfiguration prefConfig = game.prefConfig;
        streamDisplay = currentDisplay;
        selectRefreshRate();

        boolean aspectRatioMatch = false;
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.M) {
            Point screenSize = new Point(0, 0);
            currentDisplay.getSize(screenSize);
            double screenAspectRatio = ((double) screenSize.y) / screenSize.x;
            double streamAspectRatio = ((double) game.displayHeight) / game.displayWidth;
            if (Math.abs(screenAspectRatio - streamAspectRatio) < 0.001 || game.isOnExternalDisplay()) {
                aspectRatioMatch = true;
            }
        }

        if (!(prefConfig.videoScaleMode == PreferenceConfiguration.ScaleMode.STRETCH || aspectRatioMatch)) {
            game.streamContainer.setDesiredAspectRatio((double) game.displayWidth / (double) game.displayHeight);
            game.streamContainer.setFillDisplay(prefConfig.videoScaleMode == PreferenceConfiguration.ScaleMode.FILL);
        }

        // Report what Android is delivering. A window request can be declined.
        return currentDisplay.getRefreshRate();
    }

    void refreshDisplayRequest() {
        if (streamDisplay == null || game.sessionTornDown || game.explicitExitRequested) return;
        selectRefreshRate();
        if (game.streamContainer != null) {
            request.apply(game.streamContainer.getDisplaySurface());
        }
    }

    void onDisplaySurfaceCreated(SurfaceHolder holder) {
        request.apply(holder.getSurface());
    }
}
