package com.limelight.vibe.files;

import android.content.ActivityNotFoundException;
import android.content.ClipData;
import android.content.Intent;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.provider.Settings;
import android.widget.Toast;

import androidx.activity.result.ActivityResultLauncher;
import androidx.activity.result.contract.ActivityResultContracts;
import androidx.appcompat.app.AppCompatActivity;

import com.limelight.R;
import com.limelight.utils.VibeDialogs;

/** Entered only by an explicit Open action on a completed APK download. */
public final class OpenApkActivity extends AppCompatActivity {
    static final String MIME = "application/vnd.android.package-archive";
    private static final String WAITING = "waitingForSourceSettings";
    private boolean waiting;
    private boolean launchedSettingsInThisProcess;
    private final ActivityResultLauncher<Intent> permissionSettings = registerForActivityResult(
            new ActivityResultContracts.StartActivityForResult(), ignored -> {
                // Settings may return RESULT_CANCELED even after the switch was enabled.
                if (waiting && !isFinishing()) {
                    waiting = false;
                    launchedSettingsInThisProcess = false;
                    open(true);
                }
            });

    @Override protected void onCreate(Bundle state) {
        super.onCreate(state);
        waiting = state != null && state.getBoolean(WAITING);
        if (!waiting) open(false);
    }

    @Override protected void onResume() {
        super.onResume();
        // Android 11+ and OEM ROMs (MIUI/HyperOS/ColorOS/OneUI) often kill & recreate the app
        // process when OP_REQUEST_INSTALL_PACKAGES is toggled in System Settings. In the fresh
        // process ActivityResultCallback will not fire, so resume installation here.
        if (waiting && !launchedSettingsInThisProcess && !isFinishing()) {
            waiting = false;
            open(true);
        }
    }

    @Override protected void onSaveInstanceState(Bundle out) {
        out.putBoolean(WAITING, waiting);
        super.onSaveInstanceState(out);
    }

    private void open(boolean returned) {
        Uri file = getIntent().getData();
        if (file == null || !"content".equals(file.getScheme()) || file.getAuthority() == null) {
            fail(R.string.apk_open_failed);
            return;
        }
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && !getPackageManager().canRequestPackageInstalls()) {
                if (returned) {
                    fail(R.string.apk_access_denied);
                } else {
                    VibeDialogs.builder(this).setTitle(R.string.apk_allow_title)
                            .setMessage(R.string.apk_allow_detail)
                            .setNegativeButton(android.R.string.cancel, (d, which) -> finish())
                            .setOnCancelListener(d -> finish())
                            .setPositiveButton(R.string.apk_allow_action, (d, which) -> allowSource())
                            .show();
                }
                return;
            }
            launchSystemPackageInstaller(file);
            finish();
        } catch (ActivityNotFoundException | SecurityException unavailable) {
            fail(R.string.apk_open_failed);
        }
    }

    @SuppressWarnings("deprecation")
    private void launchSystemPackageInstaller(Uri file) {
        ClipData clip = ClipData.newRawUri("apk", file);
        Intent viewIntent = new Intent(Intent.ACTION_VIEW)
                .setDataAndType(file, MIME)
                .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
        viewIntent.setClipData(clip);
        try {
            startActivity(viewIntent);
        } catch (ActivityNotFoundException noViewHandler) {
            // Android TV / Leanback ROMs without an ACTION_VIEW archive receiver handle ACTION_INSTALL_PACKAGE.
            Intent installIntent = new Intent(Intent.ACTION_INSTALL_PACKAGE)
                    .setData(file)
                    .putExtra(Intent.EXTRA_NOT_UNKNOWN_SOURCE, true)
                    .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
            installIntent.setClipData(clip);
            startActivity(installIntent);
        }
    }

    @androidx.annotation.RequiresApi(Build.VERSION_CODES.O)
    private void allowSource() {
        waiting = true;
        launchedSettingsInThisProcess = true;
        try {
            permissionSettings.launch(new Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                    Uri.fromParts("package", getPackageName(), null)));
        } catch (ActivityNotFoundException | SecurityException unavailable) {
            try {
                permissionSettings.launch(new Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES));
            } catch (ActivityNotFoundException | SecurityException blocked) {
                waiting = false;
                launchedSettingsInThisProcess = false;
                fail(R.string.apk_open_failed);
            }
        }
    }

    private void fail(int message) {
        Toast.makeText(this, message, Toast.LENGTH_LONG).show();
        finish();
    }
}
