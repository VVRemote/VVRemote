package com.limelight.vibe.files;

import android.app.Activity;
import android.app.Application;
import android.app.NotificationManager;
import android.content.Context;
import android.content.DialogInterface;
import android.content.Intent;
import android.net.Uri;
import android.os.Looper;
import android.provider.Settings;
import androidx.appcompat.app.AlertDialog;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowDialog;
import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;

@RunWith(RobolectricTestRunner.class)
@Config(sdk=33)
public class OpenApkActivityTest {
    private final Application app = RuntimeEnvironment.getApplication();
    private final Uri file = Uri.parse("content://media/external/downloads/239");

    private VibeFileTransferTask download(String name) {
        var task = new VibeFileTransferTask(777, VibeFileTransferTask.Direction.DOWNLOAD,
                false, name, "host", "pc", "", "", "", name, 0, null, 123);
        task.completedLocalUri = file;
        task.completedMimeType = VibeFileStorageHelper.guessMimeType(name);
        task.status = VibeFileTransferTask.Status.COMPLETED;
        return task;
    }

    private void assertInstaller(Intent intent) {
        assertNotNull(intent);
        assertEquals(Intent.ACTION_VIEW, intent.getAction());
        assertEquals(OpenApkActivity.MIME, intent.getType());
        assertEquals(file, intent.getData());
        assertEquals(Intent.FLAG_GRANT_READ_URI_PERMISSION, intent.getFlags() &
                (Intent.FLAG_GRANT_READ_URI_PERMISSION|Intent.FLAG_GRANT_WRITE_URI_PERMISSION));
    }

    @Test public void notificationAndListShareAnExplicitPrivateOpener() {
        var apk = download("build.APK");
        assertEquals(OpenApkActivity.MIME,apk.completedMimeType);
        apk.completedMimeType = "application/octet-stream";
        Intent open = VibeFileStorageHelper.completedFileIntent(app, apk);
        assertEquals(OpenApkActivity.class.getName(), open.getComponent().getClassName());
        NotificationManager manager = (NotificationManager) app.getSystemService(Context.NOTIFICATION_SERVICE);
        shadowOf(manager).setNotificationsEnabled(true);
        VibeDownloadNotice.show(app,apk);
        var notice = manager.getActiveNotifications()[0].getNotification();
        assertTrue(open.filterEquals(shadowOf(notice.actions[0].actionIntent).getSavedIntent()));
        assertNull(shadowOf(app).getNextStartedActivity());
        apk.status = VibeFileTransferTask.Status.PAUSED;
        assertNull(VibeFileStorageHelper.completedFileIntent(app,apk));
        assertEquals(Intent.ACTION_VIEW,VibeFileStorageHelper.completedFileIntent(app,download("build.apk.zip")).getAction());
    }

    @Test public void grantReturnsToTheSameDownloadAndDenialDoesNotLoop() {
        for (boolean allow : new boolean[]{false,true}) {
            shadowOf(app.getPackageManager()).setCanRequestPackageInstalls(false);
            var activity = Robolectric.buildActivity(OpenApkActivity.class,
                    VibeFileStorageHelper.completedFileIntent(app, download("release.apk"))).setup().get();
            AlertDialog prompt = (AlertDialog) ShadowDialog.getLatestDialog();
            assertTrue(prompt.isShowing());
            prompt.getButton(DialogInterface.BUTTON_POSITIVE).performClick();
            shadowOf(Looper.getMainLooper()).idle();
            var request = shadowOf(activity).getNextStartedActivityForResult();
            assertEquals(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, request.intent.getAction());
            assertEquals("package:"+app.getPackageName(), request.intent.getDataString());
            shadowOf(app.getPackageManager()).setCanRequestPackageInstalls(allow);
            shadowOf(activity).receiveResult(request.intent, Activity.RESULT_CANCELED, null);
            shadowOf(Looper.getMainLooper()).idle();
            assertTrue(activity.isFinishing());
            if (allow) assertInstaller(shadowOf(activity).getNextStartedActivityForResult().intent);
            assertNull(shadowOf(activity).getNextStartedActivityForResult());
        }
    }

    @Test public void alreadyAllowedOpensInstallerOnceAndRejectsNonContentUri() {
        shadowOf(app.getPackageManager()).setCanRequestPackageInstalls(true);
        var activity = Robolectric.buildActivity(OpenApkActivity.class,
                VibeFileStorageHelper.completedFileIntent(app,download("release.apk"))).setup().get();
        assertInstaller(shadowOf(activity).getNextStartedActivity());
        assertTrue(activity.isFinishing());
        var invalid = new Intent(app,OpenApkActivity.class).setData(Uri.parse("file:///tmp/package.apk"));
        var rejected = Robolectric.buildActivity(OpenApkActivity.class,invalid).setup().get();
        assertTrue(rejected.isFinishing());
        assertNull(shadowOf(rejected).getNextStartedActivity());
    }
}
